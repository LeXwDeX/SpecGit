import test from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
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

test('a suite that hangs is named with its elapsed time and collected output, and later suites are not run', t => {
  const { suite, lines, write } = fixture(t);
  const suites = [
    suite('tests/fast.rs', 'console.log("fast done")'),
    suite('tests/stuck.rs', 'console.log("stuck-marker line"); console.error("stuck-stderr"); setTimeout(() => {}, 120000)'),
    suite('tests/never.rs', 'console.log("must not run")'),
  ];
  const began = Date.now();
  const { rows, failures } = runSuites(suites, { cwd: process.cwd(), budgetMs: 5000, write });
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

test('a successful run prints start and end lines per suite and timings sorted slowest first', t => {
  const { suite, lines, write } = fixture(t);
  const suites = [
    suite('tests/quick.rs', 'console.log("quick")'),
    suite('tests/slow.rs', 'setTimeout(() => console.log("slow"), 1000)'),
    suite('src/lib.rs', 'console.log("lib")'),
  ];
  const { rows, failures } = runSuites(suites, { cwd: process.cwd(), budgetMs: 60000, write });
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

test('a failing suite reports its name, exit status and output tail without stopping the others', t => {
  const { suite, write } = fixture(t);
  const suites = [
    suite('tests/bad.rs', 'console.log("assertion output"); process.exit(3)'),
    suite('tests/good.rs', 'console.log("good")'),
  ];
  const { rows, failures } = runSuites(suites, { cwd: process.cwd(), budgetMs: 60000, write });
  assert.equal(failures.length, 1);
  assert.match(failures[0], /tests\/bad\.rs: exit 3 after \d+ ms/);
  assert.match(failures[0], /assertion output/);
  assert.deepEqual(rows.map(row => row.status), ['exit 3', 'ok']);
});

test('a failing suite with a large log reports only the output tail', t => {
  const { suite, write } = fixture(t);
  const noisy = suite('tests/noisy.rs', 'process.stdout.write("head-marker\\n" + "x".repeat(200000) + "\\ntail-marker\\n", () => process.exit(1))');
  const { failures } = runSuites([noisy], { cwd: process.cwd(), budgetMs: 60000, write });
  assert.equal(failures.length, 1);
  assert.match(failures[0], /\[earlier output omitted\]/);
  assert.match(failures[0], /tail-marker/);
  assert.doesNotMatch(failures[0], /head-marker/);
  assert(failures[0].length < 70 * 1024);
});

test('an output tail cut inside a multi-byte character starts at the next whole character', t => {
  const { suite, write } = fixture(t);
  // 40000 two-byte characters plus one trailing byte put the 64 KiB cut inside a character.
  const wide = suite('tests/wide.rs', 'process.stdout.write("\\u00e9".repeat(40000) + "\\n", () => process.exit(1))');
  const { failures } = runSuites([wide], { cwd: process.cwd(), budgetMs: 60000, write });
  assert.equal(failures.length, 1);
  assert.match(failures[0], /\[earlier output omitted\]\né/);
  assert.doesNotMatch(failures[0], /�/);
});

test('skipped suites are counted by position, and a final timeout does not claim later suites were skipped', t => {
  const { suite, lines, write } = fixture(t);
  const hang = 'setTimeout(() => {}, 120000)';
  const twins = [suite('tests/same.rs', hang), { ...suite('tests/same.rs', 'console.log("twin")'), log: suite('tests/twin.rs', '').log }];
  const first = runSuites(twins, { cwd: process.cwd(), budgetMs: 300, write });
  assert.deepEqual(first.rows.map(row => row.status), ['timeout', 'not started']);
  assert.match(first.failures[0], /; later suites were not run;/);
  assert(lines.some(line => /^\s+\d+ ms  total \(2 suites\)$/.test(line)));
  const last = runSuites([suite('tests/last.rs', hang)], { cwd: process.cwd(), budgetMs: 300, write });
  assert.match(last.failures[0], /tests\/last\.rs: timed out after \d+ ms \(phase budget 300 ms\); retained log: /);
});

test('the source-tests phase runs its suites through the budgeted runner', () => {
  const text = readFileSync(new URL('../../runtime/scripts/native-resume.mjs', import.meta.url), 'utf8');
  assert.match(text, /import \{ runSuites \} from '\.\/suite-runner\.mjs'/);
  assert.match(text, /runSuites\(suites, \{ cwd: runtime, budgetMs: sourceTestsBudgetMs \}\)/);
  assert.match(text, /sourceTestsBudgetMs = 23 \* 60 \* 1000/);
});
