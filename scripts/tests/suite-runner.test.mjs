import { spawnSync } from 'node:child_process';
import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, mkdtempSync, readFileSync, rmSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { runSuites } from '../../runtime/scripts/suite-runner.mjs';

// Fake "test executables" are Node one-liners; no cargo is involved.
function fixture(t) {
  const directory = mkdtempSync(path.join(tmpdir(), 'specgit-suites-'));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const suite = (name, script) => ({ name, executable: process.execPath, args: ['-e', script], env: process.env,
    log: path.join(directory, `${name.replace(/\W/g, '_')}.log`) });
  const lines = [];
  return { directory, suite, lines, write: line => lines.push(line) };
}

test('a suite that hangs is named with its elapsed time and collected output, and later suites are not run', async t => {
  const { suite, lines, write } = fixture(t);
  const suites = [
    suite('tests/fast.rs', 'console.log("fast done")'),
    suite('tests/stuck.rs', 'console.log("stuck-marker line"); console.error("stuck-stderr"); setTimeout(() => {}, 120000)'),
    suite('tests/never.rs', 'console.log("must not run")'),
  ];
  const began = Date.now();
  const { rows, failures } = await runSuites(suites, { cwd: process.cwd(), budgetMs: 5000, write });
  assert(Date.now() - began < 30000, 'the hung suite must be stopped by the budget');
  assert.equal(failures.length, 1);
  assert.match(failures[0], /tests\/stuck\.rs: timed out after \d+ ms/);
  assert.match(failures[0], /stuck-marker line/);
  assert.match(failures[0], /stuck-stderr/);
  assert.match(failures[0], /retained log: /);
  assert.deepEqual(rows.map(row => [row.name, row.status]).sort(),
    [['tests/fast.rs', 'ok'], ['tests/never.rs', 'not started'], ['tests/stuck.rs', 'timeout']]);
  assert(!existsSync(suites[2].log), 'a suite after the timeout must not start');
  assert(lines.includes('suite tests/stuck.rs: start'));
  assert(lines.some(line => /^suite tests\/stuck\.rs: timeout after \d+ ms$/.test(line)));
  assert(lines.includes('Suite timings, slowest first:'));
});

test('a successful run prints start and end lines per suite and timings sorted slowest first', async t => {
  const { suite, lines, write } = fixture(t);
  const suites = [
    suite('tests/quick.rs', 'console.log("quick")'),
    suite('tests/slow.rs', 'setTimeout(() => console.log("slow"), 1000)'),
    suite('src/lib.rs', 'console.log("lib")'),
  ];
  const { rows, failures } = await runSuites(suites, { cwd: process.cwd(), budgetMs: 60000, write });
  assert.deepEqual(failures, []);
  assert(rows.every(row => row.status === 'ok'));
  for (const { name } of suites) {
    assert(lines.includes(`suite ${name}: start`), `${name} start line`);
    assert(lines.some(line => new RegExp(`^suite ${name.replace('.', '\\.')}: ok after \\d+ ms$`).test(line)), `${name} end line`);
  }
  const start = lines.indexOf('Suite timings, slowest first:');
  assert(start >= 0);
  const table = lines.slice(start + 1).map(line => /^\s+(\d+) ms  (\S+)  (\S+)$/.exec(line)).filter(Boolean);
  assert.deepEqual(table.map(match => match[2]).sort(), ['src/lib.rs', 'tests/quick.rs', 'tests/slow.rs']);
  const durations = table.map(match => Number(match[1]));
  assert.deepEqual(durations, [...durations].sort((a, b) => b - a));
  assert.equal(table[0][2], 'tests/slow.rs');
  assert(lines.some(line => /^\s+\d+ ms  total \(3 suites\)$/.test(line)));
  assert.match(readFileSync(suites[1].log, 'utf8'), /slow/, 'suite output still lands in its log file');
});

test('a failing suite reports its name, exit status and output tail without stopping the others', async t => {
  const { suite, write } = fixture(t);
  const suites = [
    suite('tests/bad.rs', 'console.log("assertion output"); process.exit(3)'),
    suite('tests/good.rs', 'console.log("good")'),
  ];
  const { rows, failures } = await runSuites(suites, { cwd: process.cwd(), budgetMs: 60000, write });
  assert.equal(failures.length, 1);
  assert.match(failures[0], /tests\/bad\.rs: exit 3 after \d+ ms/);
  assert.match(failures[0], /assertion output/);
  assert.deepEqual(rows.map(row => row.status), ['exit 3', 'ok']);
});

test('a failing suite with a large log reports only the output tail', async t => {
  const { suite, write } = fixture(t);
  const noisy = suite('tests/noisy.rs', 'process.stdout.write("head-marker\\n" + "x".repeat(200000) + "\\ntail-marker\\n", () => process.exit(1))');
  const { failures } = await runSuites([noisy], { cwd: process.cwd(), budgetMs: 60000, write });
  assert.equal(failures.length, 1);
  assert.match(failures[0], /\[earlier output omitted\]/);
  assert.match(failures[0], /tail-marker/);
  assert.doesNotMatch(failures[0], /head-marker/);
  assert(failures[0].length < 70 * 1024);
});

test('an output tail cut inside a multi-byte character starts at the next whole character', async t => {
  const { suite, write } = fixture(t);
  // 40000 two-byte characters plus one trailing byte put the 64 KiB cut inside a character.
  const wide = suite('tests/wide.rs', 'process.stdout.write("\\u00e9".repeat(40000) + "\\n", () => process.exit(1))');
  const { failures } = await runSuites([wide], { cwd: process.cwd(), budgetMs: 60000, write });
  assert.equal(failures.length, 1);
  assert.match(failures[0], /\[earlier output omitted\]\né/);
  assert.doesNotMatch(failures[0], /�/);
});

test('skipped suites are counted by position, and a final timeout does not claim later suites were skipped', async t => {
  const { suite, lines, write } = fixture(t);
  const hang = 'setTimeout(() => {}, 120000)';
  const twins = [suite('tests/same.rs', hang), { ...suite('tests/same.rs', 'console.log("twin")'), log: suite('tests/twin.rs', '').log }];
  const first = await runSuites(twins, { cwd: process.cwd(), budgetMs: 300, write });
  assert.deepEqual(first.rows.map(row => row.status), ['timeout', 'not started']);
  assert.match(first.failures[0], /; later suites were not run;/);
  assert(lines.some(line => /^\s+\d+ ms  total \(2 suites\)$/.test(line)));
  const last = await runSuites([suite('tests/last.rs', hang)], { cwd: process.cwd(), budgetMs: 300, write });
  assert.match(last.failures[0], /tests\/last\.rs: timed out after \d+ ms \(phase budget 300 ms\); retained log: /);
});

// A killed process that its parent has not reaped yet (a zombie, common when PID 1 in a container does not
// reap orphans) still answers kill(pid, 0). It has stopped executing, so only count a process that is runnable.
function alive(pid) {
  try { process.kill(pid, 0); } catch (error) { return error.code !== 'ESRCH'; }
  const state = spawnSync('ps', ['-o', 'stat=', '-p', String(pid)], { encoding: 'utf8' });
  return state.status !== 0 || !state.stdout.trim().startsWith('Z');
}

test('a timed-out suite takes the processes it started down with it', { skip: process.platform === 'win32' }, async t => {
  const { directory, suite, write } = fixture(t);
  const pidFile = path.join(directory, 'grandchild.pid');
  const script = `const child = require('node:child_process').spawn(process.execPath, ['-e', 'setTimeout(() => {}, 120000)'], { stdio: 'ignore' });
    require('node:fs').writeFileSync(${JSON.stringify(pidFile)}, String(child.pid));
    setTimeout(() => {}, 120000)`;
  const { rows } = await runSuites([suite('tests/tree.rs', script)], { cwd: process.cwd(), budgetMs: 1500, write });
  assert.equal(rows[0].status, 'timeout');
  const pid = Number(readFileSync(pidFile, 'utf8'));
  for (let attempt = 0; attempt < 50 && alive(pid); attempt += 1) await new Promise(resolve => setTimeout(resolve, 100));
  assert(!alive(pid), 'the grandchild must not outlive its timed-out suite');
});

test('a suite that leaves a background process behind does not keep it after it exits', { skip: process.platform === 'win32' }, async t => {
  const { directory, suite, write } = fixture(t);
  const pidFile = path.join(directory, 'leftover.pid');
  const script = `const child = require('node:child_process').spawn(process.execPath, ['-e', 'setTimeout(() => {}, 120000)'], { stdio: 'ignore' });
    require('node:fs').writeFileSync(${JSON.stringify(pidFile)}, String(child.pid)); process.exit(0)`;
  const { rows } = await runSuites([suite('tests/leftover.rs', script)], { cwd: process.cwd(), budgetMs: 30000, write });
  assert.equal(rows[0].status, 'ok');
  const pid = Number(readFileSync(pidFile, 'utf8'));
  for (let attempt = 0; attempt < 50 && alive(pid); attempt += 1) await new Promise(resolve => setTimeout(resolve, 100));
  assert(!alive(pid), 'a process left behind by a finished suite must be reaped');
});

test('a suite that writes past the log limit is stopped and later suites are not run', async t => {
  const { suite, lines, write } = fixture(t);
  const noisy = suite('tests/noisy-loop.rs', 'const chunk = "x".repeat(65536); setInterval(() => process.stdout.write(chunk), 1)');
  const after = suite('tests/after.rs', 'console.log("must not run")');
  const { rows, failures } = await runSuites([noisy, after], { cwd: process.cwd(), budgetMs: 60000, maxLogBytes: 1024 * 1024, write });
  assert.deepEqual(rows.map(row => [row.name, row.status]), [['tests/noisy-loop.rs', 'output limit'], ['tests/after.rs', 'not started']]);
  assert.equal(failures.length, 1);
  assert.match(failures[0], /tests\/noisy-loop\.rs: wrote more than 1048576 bytes of output and was stopped; later suites were not run; retained log: /);
  assert(statSync(noisy.log).size < 256 * 1024 * 1024, 'the log must stop growing once the suite is stopped');
  assert(!existsSync(after.log));
  assert(lines.some(line => /^suite tests\/noisy-loop\.rs: output limit after \d+ ms$/.test(line)));
});

test('the source-tests phase runs its suites through the budgeted runner', () => {
  const text = readFileSync(new URL('../../runtime/scripts/native-resume.mjs', import.meta.url), 'utf8');
  assert.match(text, /import \{ runSuites \} from '\.\/suite-runner\.mjs'/);
  assert.match(text, /await runSuites\(suites, \{ cwd: runtime, budgetMs: sourceTestsBudgetMs \}\)/);
  assert.match(text, /sourceTestsBudgetMs = 23 \* 60 \* 1000/);
});
