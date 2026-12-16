import { spawnSync } from 'node:child_process';
import { closeSync, openSync, readFileSync } from 'node:fs';
import { performance } from 'node:perf_hooks';

const tailBytes = 64 * 1024;

function readTail(file) {
  try {
    const text = readFileSync(file, 'utf8');
    return text.length > tailBytes ? '[earlier output omitted]\n' + text.slice(-tailBytes) : text;
  } catch { return ''; }
}

const ms = value => `${Math.round(value)} ms`;

// Run native test executables one after another inside a shared time budget.
// Output goes straight to each suite's log file (no pipe, so a killed suite
// cannot leave the runner waiting on grandchildren holding a pipe open), and
// one console line is printed when a suite starts and when it ends. Timings
// only reach the console: they never enter the log directory or phase receipt.
// suites: [{ name, executable, args, env, log }]
export function runSuites(suites, { cwd, budgetMs, now = () => performance.now(), write = line => process.stdout.write(line + '\n') }) {
  const phaseStart = now();
  const rows = [];
  const failures = [];
  for (const [index, suite] of suites.entries()) {
    const remaining = budgetMs - (now() - phaseStart);
    if (remaining <= 0) {
      rows.push({ name: suite.name, milliseconds: 0, status: 'not started' });
      failures.push(`${suite.name}: not started; the ${ms(budgetMs)} phase budget was already spent`);
      write(`suite ${suite.name}: not started (phase budget spent)`);
      continue;
    }
    write(`suite ${suite.name}: start`);
    const start = now();
    const fd = openSync(suite.log, 'w');
    let result;
    try {
      result = spawnSync(suite.executable, suite.args, { cwd, env: suite.env, stdio: ['ignore', fd, fd],
        timeout: Math.max(1, Math.floor(remaining)), killSignal: 'SIGKILL' });
    } finally { closeSync(fd); }
    const milliseconds = now() - start;
    const timedOut = result.error?.code === 'ETIMEDOUT';
    let status = 'ok';
    if (timedOut) status = 'timeout';
    else if (result.error) status = `error ${result.error.code ?? result.error.message}`;
    else if (result.status !== 0) status = result.signal ? `signal ${result.signal}` : `exit ${result.status}`;
    rows.push({ name: suite.name, milliseconds, status });
    write(`suite ${suite.name}: ${status} after ${ms(milliseconds)}`);
    if (status === 'ok') continue;
    const detail = timedOut
      ? `timed out after ${ms(milliseconds)} (phase budget ${ms(budgetMs)})${index < suites.length - 1 ? '; later suites were not run' : ''}`
      : `${status} after ${ms(milliseconds)}`;
    failures.push(`${suite.name}: ${detail}; retained log: ${suite.log}\n${readTail(suite.log)}`);
    if (timedOut) break;
  }
  // rows holds one entry per suite visited, in order; the rest were never reached.
  for (const suite of suites.slice(rows.length)) rows.push({ name: suite.name, milliseconds: 0, status: 'not started' });
  write('Suite timings, slowest first:');
  for (const row of [...rows].sort((a, b) => b.milliseconds - a.milliseconds)) {
    write(`  ${ms(row.milliseconds).padStart(10)}  ${row.name}  ${row.status}`);
  }
  write(`  ${ms(now() - phaseStart).padStart(10)}  total (${rows.length} suites)`);
  return { rows, failures };
}
