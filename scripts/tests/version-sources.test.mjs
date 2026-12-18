import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { checkChangeFragments, checkVersionSources, readVersionSources, versionFiles, versionSources } from '../version-sources.mjs';

const repositoryRoot = fileURLToPath(new URL('../../', import.meta.url));
// Pending change fragments are left out: each test owns changes/ in its copy and replaces them.
const trackedFiles = [...new Set(execFileSync('git', ['ls-files', '--cached', '--others', '--exclude-standard', '-z'], { cwd: repositoryRoot, encoding: 'utf8' })
  .split('\0').filter(Boolean))].filter(file => existsSync(path.join(repositoryRoot, file)) && !/^changes\/(?!README\.md$)/.test(file));
const currentVersion = checkVersionSources(repositoryRoot);
const entry = '- Test entry released by the version bump. (#7)';
const laterEntry = '- Later entry. (#12)\n- **Compatibility changes.**\n  - Later compatibility note. (#12)';
// Files that may still name the previous version after a bump. Any other file that
// does must be added to version-sources.mjs (or here, if the mention is historical).
const historicalMentions = new Set(['CHANGELOG.md']);
// Lockfiles also pin dependency versions that can equal the product version (Cargo.lock
// holds 3.0.10, 3.1.0, 3.27.0, ...). The specgit-runtime lock entry is checked line by line below.
const lockfiles = new Set(['runtime/Cargo.lock', 'pnpm-lock.yaml']);

// A copy of the working tree, so the real bump entry point runs against real files.
function repositoryCopy(t) {
  const root = mkdtempSync(path.join(os.tmpdir(), 'specgit-version-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  for (const file of trackedFiles) cpSync(path.join(repositoryRoot, file), path.join(root, file));
  return root;
}
const snapshot = root => new Map(trackedFiles.map(file => [file, readFileSync(path.join(root, file), 'utf8')]));
const changedFiles = (before, root) => trackedFiles.filter(file => readFileSync(path.join(root, file), 'utf8') !== before.get(file)).sort();
const bump = (root, ...args) => spawnSync(process.execPath, [path.join(root, 'scripts/bump-version.mjs'), ...args], { cwd: root, encoding: 'utf8' });
// Pending fragments of the working tree are replaced, so the test owns the whole directory.
function writeFragments(root, fragments) {
  const directory = path.join(root, 'changes');
  rmSync(directory, { recursive: true, force: true });
  mkdirSync(directory);
  writeFileSync(path.join(directory, 'README.md'), '# Change fragments\n');
  for (const [name, text] of Object.entries(fragments)) writeFileSync(path.join(directory, name), text);
}
const addFragment = root => writeFragments(root, { '7.md': `${entry}\n` });
const bumpLines = (stdout, heading) => {
  const lines = stdout.split('\n');
  const start = lines.findIndex(line => line.startsWith(heading));
  if (start === -1) return [];
  const end = lines.findIndex((line, index) => index > start && !line.startsWith('  '));
  return lines.slice(start + 1, end).map(line => line.trim()).sort();
};
function replaceVersion(root, source, version) {
  const file = path.join(root, source.file);
  const text = readFileSync(file, 'utf8');
  const [start, end] = text.match(source.pattern).indices[1];
  writeFileSync(file, text.slice(0, start) + version + text.slice(end));
}

test('the repository passes and every listed location reads the Cargo version', () => {
  assert.equal(currentVersion, readFileSync(path.join(repositoryRoot, 'runtime/Cargo.toml'), 'utf8').match(/^version = "([^"]+)"/m)[1]);
  for (const source of readVersionSources(repositoryRoot)) assert.equal(source.version, currentVersion, `${source.file}: ${source.label}`);
});

test('bump rewrites exactly the listed files, merges the fragments by Issue and removes them', t => {
  const root = repositoryCopy(t);
  // Written out of order: 12 sorts after 7 by number, before it as text.
  writeFragments(root, { '12.md': `${laterEntry}\n`, '7.md': `${entry}\n` });
  const before = snapshot(root);
  const result = bump(root, '9.9.9');
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(changedFiles(before, root), versionFiles);
  assert.deepEqual(bumpLines(result.stdout, 'Removed 2 released change fragments:'), ['changes/12.md', 'changes/7.md']);
  assert(!existsSync(path.join(root, 'changes/7.md')) && !existsSync(path.join(root, 'changes/12.md')), 'released fragments are removed');
  assert(existsSync(path.join(root, 'changes/README.md')));
  assert.equal(checkChangeFragments(root), 0);
  const previous = new RegExp(`(?<![\\d.])${currentVersion.replaceAll('.', '\\.')}(?!\\.?\\d)`);
  assert.deepEqual(trackedFiles.filter(file => !historicalMentions.has(file) && !lockfiles.has(file) && previous.test(readFileSync(path.join(root, file), 'utf8'))), [],
    `files still naming ${currentVersion} are missing from version-sources.mjs`);
  for (const source of readVersionSources(root)) assert.equal(source.version, '9.9.9', `${source.file}: ${source.label}`);
  assert.equal(checkVersionSources(root), '9.9.9');
  const changelog = readFileSync(path.join(root, 'CHANGELOG.md'), 'utf8');
  assert(changelog.includes(`\n# Unreleased\n\n# 9.9.9\n\n${entry}\n${laterEntry}\n\n# ${currentVersion}\n`), 'fragments merge under the new heading by Issue number');
  assert.equal(changelog.match(/^# Unreleased$/gm).length, 1);
  assert.equal(changelog.replace(`# 9.9.9\n\n${entry}\n${laterEntry}\n\n`, ''), before.get('CHANGELOG.md'),
    'CHANGELOG changes only by inserting the new section');
  // Cargo.lock changes only the specgit-runtime version line.
  const lockBefore = before.get('runtime/Cargo.lock').split('\n');
  const lockAfter = readFileSync(path.join(root, 'runtime/Cargo.lock'), 'utf8').split('\n');
  const lockChanges = lockAfter.flatMap((line, index) => line === lockBefore[index] ? [] : [[lockBefore[index], line]]);
  assert.deepEqual(lockChanges, [[`version = "${currentVersion}"`, 'version = "9.9.9"']]);
  for (const manifest of ['package.json', 'plugin/.claude-plugin/plugin.json', 'plugin/plugin.json']) {
    assert.equal(JSON.parse(readFileSync(path.join(root, manifest), 'utf8')).version, '9.9.9', manifest);
  }
});

test('dry-run lists the listed files and fragments without writing or removing, and the current version is a no-op', t => {
  const root = repositoryCopy(t);
  addFragment(root);
  const before = snapshot(root);
  const dryRun = bump(root, '9.9.9', '--dry-run');
  assert.equal(dryRun.status, 0, dryRun.stderr);
  assert.deepEqual(bumpLines(dryRun.stdout, 'Would update'), versionFiles);
  assert.deepEqual(bumpLines(dryRun.stdout, 'Would remove 1 released change fragments:'), ['changes/7.md']);
  const same = bump(root, currentVersion);
  assert.equal(same.status, 0, same.stderr);
  assert.match(same.stdout, /no changes/);
  assert.deepEqual(changedFiles(before, root), []);
  assert.equal(readFileSync(path.join(root, 'changes/7.md'), 'utf8'), `${entry}\n`, 'dry-run and no-op keep the fragment');
});

test('a location that does not match, a bad version or an empty release writes nothing', t => {
  const root = repositoryCopy(t);
  addFragment(root);
  for (const source of versionSources) {
    const file = path.join(root, source.file);
    const original = readFileSync(file, 'utf8');
    const [start, end] = original.match(source.pattern).indices[0];
    writeFileSync(file, original.slice(0, start) + original.slice(end));
    const before = snapshot(root);
    const result = bump(root, '9.9.9');
    assert.equal(result.status, 1, source.file);
    assert(result.stderr.includes(`${source.file}: ${source.label} must match exactly once, found 0`), result.stderr);
    assert.deepEqual(changedFiles(before, root), [], `${source.file}: nothing may be written`);
    writeFileSync(file, original);
  }
  const before = snapshot(root);
  for (const version of ['9.9', '09.9.9', '9.9.9-rc.1', 'v9.9.9', '0.0.1']) {
    assert.equal(bump(root, version).status, 1, version);
  }
  // A section already written for the new version must not leave the fragments out.
  writeFileSync(path.join(root, 'CHANGELOG.md'), before.get('CHANGELOG.md').replace(`# ${currentVersion}\n`, `# 9.9.9\n\n- Manual entry.\n\n# ${currentVersion}\n`));
  const prepared = snapshot(root);
  const stranded = bump(root, '9.9.9');
  assert.equal(stranded.status, 1);
  assert.match(stranded.stderr, /"# 9\.9\.9" already exists while changes\/ still holds changes\/7\.md/);
  assert.deepEqual(changedFiles(prepared, root), []);
  assert(existsSync(path.join(root, 'changes/7.md')));
  writeFileSync(path.join(root, 'CHANGELOG.md'), before.get('CHANGELOG.md'));
  // Entries written to "# Unreleased" instead of a fragment are refused, not released.
  writeFileSync(path.join(root, 'CHANGELOG.md'), before.get('CHANGELOG.md').replace('# Unreleased\n', `# Unreleased\n\n- Stray entry. (#3)\n`));
  const stray = bump(root, '9.9.9');
  assert.equal(stray.status, 1);
  assert.match(stray.stderr, /"# Unreleased" must be empty; write new entries to changes\/<Issue>\.md/);
  writeFileSync(path.join(root, 'CHANGELOG.md'), before.get('CHANGELOG.md'));
  // A malformed fragment stops the bump before the valid one is merged or removed.
  writeFragments(root, { '7.md': `${entry}\n`, '8.md': '- Missing its reference.\n' });
  const malformed = bump(root, '9.9.9');
  assert.equal(malformed.status, 1);
  assert.match(malformed.stderr, /changes\/8\.md: must cite its Issue as "\(#8\)"/);
  assert(existsSync(path.join(root, 'changes/7.md')));
  writeFragments(root, {});
  const empty = bump(root, '9.9.9');
  assert.equal(empty.status, 1);
  assert.match(empty.stderr, /changes\/: no change fragments to release as 9\.9\.9/);
  addFragment(root);
  assert.deepEqual(changedFiles(before, root), []);
});

test('the check names each misnamed or malformed fragment and a non-empty Unreleased section', t => {
  const root = repositoryCopy(t);
  writeFragments(root, { '7.md': `${entry}\n`, '12.md': `${laterEntry}\n` });
  assert.equal(checkChangeFragments(root), 2);
  const bad = {
    'notes.md': [`${entry}\n`, /changes\/notes\.md: a change fragment must be a file named <Issue number>\.md/],
    '07.md': [`${entry}\n`, /changes\/07\.md: a change fragment must be a file named/],
    '9.txt': ['- Text. (#9)\n', /changes\/9\.txt: a change fragment must be a file named/],
    '9.md': ['## 9.9.9\n- Entry. (#9)\n', /changes\/9\.md: must not contain a "#" heading/],
    '10.md': ['- Entry without its reference. (#1)\n', /changes\/10\.md: must cite its Issue as "\(#10\)"/],
    '11.md': [' \n\n', /changes\/11\.md: is empty/],
    '13.md': ['Prose. (#13)\n', /changes\/13\.md: must start with a top-level "- " list item/],
    '14.md': ['- One. (#14)\n\n- Two. (#14)\n', /changes\/14\.md: must not contain blank lines/],
    '15.md': ['- One. (#15)\nContinuation.\n', /changes\/15\.md: must hold only "- " list items and indented sub-items/],
  };
  for (const [name, [text, pattern]] of Object.entries(bad)) {
    writeFragments(root, { '7.md': `${entry}\n`, [name]: text });
    assert.throws(() => checkChangeFragments(root), pattern, name);
  }
  writeFragments(root, { '7.md': `${entry}\n`, '.DS_Store': 'x', '.7.md.swp': 'x' });
  assert.equal(checkChangeFragments(root), 1, 'dot files are ignored');
  mkdirSync(path.join(root, 'changes/16.md'));
  assert.throws(() => checkChangeFragments(root), /changes\/16\.md: a change fragment must be a file named/);
  writeFragments(root, {});
  const changelog = readFileSync(path.join(root, 'CHANGELOG.md'), 'utf8');
  writeFileSync(path.join(root, 'CHANGELOG.md'), changelog.replace('# Unreleased\n', `# Unreleased\n\n${entry}\n`));
  assert.throws(() => checkChangeFragments(root), /CHANGELOG\.md: "# Unreleased" must be empty/);
  writeFileSync(path.join(root, 'CHANGELOG.md'), changelog);
  assert.equal(checkChangeFragments(root), 0);
});

test('the check names each drifted location and a missing changelog heading', t => {
  const root = repositoryCopy(t);
  for (const source of versionSources) {
    const original = readFileSync(path.join(root, source.file), 'utf8');
    replaceVersion(root, source, '0.0.1');
    if (source.file === 'runtime/Cargo.toml') {
      // The reference itself drifting makes every other location disagree.
      assert.throws(() => checkVersionSources(root), /Version drift from runtime\/Cargo\.toml 0\.0\.1/);
    } else {
      assert.throws(() => checkVersionSources(root), error => error.message.endsWith(`${source.file}: ${source.label} is 0.0.1`));
    }
    writeFileSync(path.join(root, source.file), original);
  }
  const changelog = readFileSync(path.join(root, 'CHANGELOG.md'), 'utf8');
  writeFileSync(path.join(root, 'CHANGELOG.md'), changelog.replace(`# ${currentVersion}\n`, ''));
  assert.throws(() => checkVersionSources(root), /CHANGELOG\.md: "# [\d.]+" heading is missing/);
  writeFileSync(path.join(root, 'CHANGELOG.md'), changelog);
  assert.equal(checkVersionSources(root), currentVersion);
});
