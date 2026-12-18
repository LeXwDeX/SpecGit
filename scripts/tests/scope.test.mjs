import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { classifyPaths, classifyEntries, inspectChanges } from '../ci-change-scope.mjs';
test('ordinary documentation uses metadata while shipped references and unknown files need native tests', () => {
  assert.equal(classifyPaths(['README.md', 'docs/ci-scope.md']).metadata, true);
  for (const file of ['runtime/REFERENCE.md', 'runtime/src/main.rs', 'runtime/tests/watch.rs', '.github/workflows/ci.yml', 'scripts/tests/scope.test.mjs', 'unknown.txt', 'docs/../runtime/src/main.rs']) assert.equal(classifyPaths([file]).build, true, file);
});
test('static Pages sources use metadata while their tests, workflow and escapes need native tests', () => {
  const site = classifyPaths(['site/index.html', 'site/zh/index.html', 'site/assets/style.css']);
  assert.equal(site.metadata, true);
  assert.equal(site.build, false);
  assert.equal(site.dependencies, false);
  assert.equal(classifyPaths(['site/index.html', 'docs/ci-scope.md']).metadata, true);
  for (const file of ['site', 'site/', 'site//index.html', 'site/../runtime/src/main.rs', 'site/./index.html', 'site\\index.html', '/site/index.html', '.github/workflows/pages.yml', 'scripts/tests/site.test.mjs', 'website/index.html']) assert.equal(classifyPaths([file]).build, true, file);
  assert.equal(classifyPaths(['site/index.html', 'runtime/src/main.rs']).build, true);
  assert.equal(classifyEntries([{ status: 'D', path: 'runtime/src/main.rs' }, { status: 'A', path: 'site/main.rs' }]).build, true);
});
test('a site-only commit range skips the Rust build', () => {
  const root = realpathSync(mkdtempSync(path.join(tmpdir(), 'specgit-site-scope-')));
  const git = (...args) => execFileSync('git', args, { cwd: root, encoding: 'utf8' }).trim();
  const cwd = process.cwd();
  try {
    git('init', '-q');
    git('config', 'user.name', 'CI test');
    git('config', 'user.email', 'ci@example.invalid');
    mkdirSync(path.join(root, 'site/assets'), { recursive: true });
    writeFileSync(path.join(root, 'site/index.html'), '<p>old</p>\n');
    git('add', '.'); git('commit', '-qm', 'base');
    const base = git('rev-parse', 'HEAD');
    writeFileSync(path.join(root, 'site/index.html'), '<p>new</p>\n');
    writeFileSync(path.join(root, 'site/assets/style.css'), 'p{}\n');
    git('add', '.'); git('commit', '-qm', 'site');
    process.chdir(root);
    const result = inspectChanges({ base, head: git('rev-parse', 'HEAD') });
    assert.deepEqual([result.build, result.metadata, result.dependencies], [false, true, false]);
    assert.deepEqual(result.paths.sort(), ['site/assets/style.css', 'site/index.html']);
  } finally {
    process.chdir(cwd);
    rmSync(root, { recursive: true, force: true });
  }
});
test('change fragments and their README use metadata while other changes/ paths need native tests', () => {
  const fragments = classifyPaths(['changes/1071.md', 'changes/README.md', 'CHANGELOG.md']);
  assert.deepEqual([fragments.build, fragments.metadata, fragments.dependencies], [false, true, false]);
  for (const file of ['changes/0.md', 'changes/01.md', 'changes/1071.txt', 'changes/notes.md', 'changes/1/2.md', 'changes/../runtime/src/main.rs', 'changes//1.md', 'changes']) assert.equal(classifyPaths([file]).build, true, file);
});
test('native and private dependency changes request security checks', () => {
  for (const file of ['runtime/Cargo.toml', 'runtime/Cargo.lock', 'package.json', 'pnpm-lock.yaml']) assert.equal(classifyPaths([file]).dependencies, true, file);
});
test('moving source into docs cannot hide the source deletion', () => {
  assert.equal(classifyEntries([{ status: 'D', path: 'runtime/src/main.rs' }, { status: 'A', path: 'docs/main.md' }]).build, true);
});
test('local output cannot be introduced as tracked evidence, removal is allowed', () => {
  assert.throws(() => classifyEntries([{ status: 'A', path: '.local/evidence.json' }]));
  assert.equal(classifyEntries([{ status: 'D', path: '.local/evidence.json' }]).metadata, true);
});
test('missing committed range evidence fails closed', () => {
  assert.throws(() => inspectChanges({ base: 'HEAD' }), /both/);
});
