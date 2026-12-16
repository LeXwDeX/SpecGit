import { spawnSync } from 'node:child_process';
import { closeSync, fstatSync, openSync, readSync } from 'node:fs';
import { performance } from 'node:perf_hooks';

const tailBytes = 64 * 1024;

// Read only the last tailBytes of the log: a runaway suite can write far more
// output than fits in memory or in one JavaScript string.
function readTail(file) {
  let fd;
  try {
    fd = openSync(file, 'r');
    const size = fstatSync(fd).size;
    const length = Math.min(size, tailBytes);
    const buffer = Buffer.alloc(length);
    const read = readSync(fd, buffer, 0, length, size - length);
    // A cut tail can begin inside a multi-byte UTF-8 character; skip its
    // continuation bytes so the text does not start with a replacement mark.
    let offset = 0;
    if (size > length) while (offset < read && (buffer[offset] & 0xc0) === 0x80) offset += 1;
    const text = buffer.subarray(offset, read).toString('utf8');
    return size > length ? '[earlier output omitted]\n' + text : text;
  } catch (error) { return `[log unavailable: ${error.code ?? error.message}]`; }
  finally { if (fd !== undefined) closeSync(fd); }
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
