import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { cpSync, existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';
import { checkVersionSources, readVersionSources, versionFiles, versionSources } from '../version-sources.mjs';

const repositoryRoot = fileURLToPath(new URL('../../', import.meta.url));
const trackedFiles = [...new Set(execFileSync('git', ['ls-files', '--cached', '--others', '--exclude-standard', '-z'], { cwd: repositoryRoot, encoding: 'utf8' })
  .split('\0').filter(Boolean))].filter(file => existsSync(path.join(repositoryRoot, file)));
const currentVersion = checkVersionSources(repositoryRoot);
const entry = '- Test entry released by the version bump.';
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
// Pending entries of the working tree are replaced, so the test owns the whole section.
function addUnreleasedEntry(root) {
  const file = path.join(root, 'CHANGELOG.md');
  writeFileSync(file, readFileSync(file, 'utf8').replace(/^# Unreleased\n[\s\S]*?(?=^# )/m, `# Unreleased\n\n${entry}\n\n`));
}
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

test('bump rewrites exactly the listed files and releases the Unreleased entries', t => {
  const root = repositoryCopy(t);
  addUnreleasedEntry(root);
  const before = snapshot(root);
  const result = bump(root, '9.9.9');
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(changedFiles(before, root), versionFiles);
  const previous = new RegExp(`(?<![\\d.])${currentVersion.replaceAll('.', '\\.')}(?!\\.?\\d)`);
  assert.deepEqual(trackedFiles.filter(file => !historicalMentions.has(file) && !lockfiles.has(file) && previous.test(readFileSync(path.join(root, file), 'utf8'))), [],
    `files still naming ${currentVersion} are missing from version-sources.mjs`);
  for (const source of readVersionSources(root)) assert.equal(source.version, '9.9.9', `${source.file}: ${source.label}`);
  assert.equal(checkVersionSources(root), '9.9.9');
  const changelog = readFileSync(path.join(root, 'CHANGELOG.md'), 'utf8');
  assert(changelog.includes(`\n# Unreleased\n\n# 9.9.9\n\n${entry}\n\n# ${currentVersion}\n`), 'entries move under the new heading');
  assert.equal(changelog.match(/^# Unreleased$/gm).length, 1);
  assert.equal(changelog.replace(`# 9.9.9\n\n${entry}\n\n`, '').replace(`# Unreleased\n\n`, `# Unreleased\n\n${entry}\n\n`), before.get('CHANGELOG.md'),
    'CHANGELOG changes only by moving the entries');
  // Cargo.lock changes only the specgit-runtime version line.
  const lockBefore = before.get('runtime/Cargo.lock').split('\n');
  const lockAfter = readFileSync(path.join(root, 'runtime/Cargo.lock'), 'utf8').split('\n');
  const lockChanges = lockAfter.flatMap((line, index) => line === lockBefore[index] ? [] : [[lockBefore[index], line]]);
  assert.deepEqual(lockChanges, [[`version = "${currentVersion}"`, 'version = "9.9.9"']]);
  for (const manifest of ['package.json', 'plugin/.claude-plugin/plugin.json', 'plugin/plugin.json']) {
    assert.equal(JSON.parse(readFileSync(path.join(root, manifest), 'utf8')).version, '9.9.9', manifest);
  }
});

test('dry-run lists the listed files without writing, and the current version is a no-op', t => {
  const root = repositoryCopy(t);
  addUnreleasedEntry(root);
  const before = snapshot(root);
  const dryRun = bump(root, '9.9.9', '--dry-run');
  assert.equal(dryRun.status, 0, dryRun.stderr);
  assert.deepEqual(dryRun.stdout.split('\n').filter(line => line.startsWith('  ')).map(line => line.trim()).sort(), versionFiles);
  const same = bump(root, currentVersion);
  assert.equal(same.status, 0, same.stderr);
  assert.match(same.stdout, /no changes/);
  assert.deepEqual(changedFiles(before, root), []);
});

test('a location that does not match, a bad version or an empty release writes nothing', t => {
  const root = repositoryCopy(t);
  addUnreleasedEntry(root);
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
  // A section already written for the new version must not leave the Unreleased entries out.
  writeFileSync(path.join(root, 'CHANGELOG.md'), before.get('CHANGELOG.md').replace(`# ${currentVersion}\n`, `# 9.9.9\n\n- Manual entry.\n\n# ${currentVersion}\n`));
  const prepared = snapshot(root);
  const stranded = bump(root, '9.9.9');
  assert.equal(stranded.status, 1);
  assert.match(stranded.stderr, /"# 9\.9\.9" already exists while "# Unreleased" still has entries/);
  assert.deepEqual(changedFiles(prepared, root), []);
  writeFileSync(path.join(root, 'CHANGELOG.md'), before.get('CHANGELOG.md').replace(`${entry}\n`, ''));
  const empty = bump(root, '9.9.9');
  assert.equal(empty.status, 1);
  assert.match(empty.stderr, /"# Unreleased" has no entries/);
  writeFileSync(path.join(root, 'CHANGELOG.md'), before.get('CHANGELOG.md'));
  assert.deepEqual(changedFiles(before, root), []);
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
