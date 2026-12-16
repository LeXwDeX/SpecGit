import { spawn, spawnSync } from 'node:child_process';
import { closeSync, fstatSync, openSync, readSync } from 'node:fs';
import { performance } from 'node:perf_hooks';

const tailBytes = 64 * 1024;
// The former pipe-based runner allowed 64 MiB each on stdout and stderr; keep the
// same combined ceiling now that both streams go to one log file.
const defaultMaxLogBytes = 128 * 1024 * 1024;
const logPollMs = 200;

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

// Stop a suite and every process it started. POSIX suites run as their own
// process group leader, so one signal reaches the whole group (also after the
// leader exited and left grandchildren behind); Windows has no groups and
// walks the tree instead.
function killTree(pid) {
  if (pid === undefined) return;
  if (process.platform === 'win32') {
    spawnSync('taskkill', ['/pid', String(pid), '/T', '/F'], { stdio: 'ignore', windowsHide: true });
    return;
  }
  try { process.kill(-pid, 'SIGKILL'); } catch (error) { if (error.code !== 'ESRCH') throw error; }
}

const logSize = fd => { try { return fstatSync(fd).size; } catch { return 0; } };

// Run one suite with its output going straight to the log file. Resolves with
// { status, timedOut, overflow } once the suite and its descendants are gone.
function runOne(suite, { cwd, timeoutMs, maxLogBytes }) {
  return new Promise(resolve => {
    const fd = openSync(suite.log, 'w');
    let child;
    let timedOut = false;
    let overflow = false;
    let settled = false;
    let timer;
    let poll;
    const stop = () => killTree(child?.pid);
    const onSignal = signal => { stop(); process.exit(signal === 'SIGINT' ? 130 : 143); };
    const onExit = () => stop();
    const finish = (status, extra = {}) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      clearInterval(poll);
      process.off('exit', onExit);
      process.off('SIGINT', onSignal);
      process.off('SIGTERM', onSignal);
      // Reap anything the suite left behind, whatever the outcome.
      stop();
      if (!overflow && logSize(fd) > maxLogBytes) overflow = true;
      closeSync(fd);
      resolve({ status, timedOut, overflow, ...extra });
    };
    try {
      child = spawn(suite.executable, suite.args, { cwd, env: suite.env, stdio: ['ignore', fd, fd],
        detached: process.platform !== 'win32', windowsHide: true });
    } catch (error) { finish(`error ${error.code ?? error.message}`); return; }
    process.once('exit', onExit);
    process.once('SIGINT', onSignal);
    process.once('SIGTERM', onSignal);
    timer = setTimeout(() => { timedOut = true; stop(); }, timeoutMs);
    poll = setInterval(() => { if (logSize(fd) > maxLogBytes) { overflow = true; stop(); } }, logPollMs);
    child.once('error', error => finish(`error ${error.code ?? error.message}`));
    child.once('close', (code, signal) => {
      if (timedOut) finish('timeout');
      else if (overflow || logSize(fd) > maxLogBytes) { overflow = true; finish('output limit'); }
      else if (code === 0) finish('ok');
      else finish(signal ? `signal ${signal}` : `exit ${code}`);
    });
  });
}

// Run native test executables one after another inside a shared time budget.
// Output goes straight to each suite's log file (no pipe, so a killed suite
// cannot leave the runner waiting on grandchildren holding a pipe open), the
// log is capped, a stuck or runaway suite is stopped together with the
// processes it started, and one console line is printed when a suite starts
// and when it ends. Timings only reach the console: they never enter the log
// directory or phase receipt.
// suites: [{ name, executable, args, env, log }]
export async function runSuites(suites, { cwd, budgetMs, maxLogBytes = defaultMaxLogBytes, now = () => performance.now(),
  write = line => process.stdout.write(line + '\n') }) {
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
    const { status, timedOut, overflow } = await runOne(suite, { cwd, timeoutMs: Math.max(1, Math.floor(remaining)), maxLogBytes });
    const milliseconds = now() - start;
    rows.push({ name: suite.name, milliseconds, status });
    write(`suite ${suite.name}: ${status} after ${ms(milliseconds)}`);
    if (status === 'ok') continue;
    const later = index < suites.length - 1 ? '; later suites were not run' : '';
    let detail = `${status} after ${ms(milliseconds)}`;
    if (timedOut) detail = `timed out after ${ms(milliseconds)} (phase budget ${ms(budgetMs)})${later}`;
    else if (overflow) detail = `wrote more than ${maxLogBytes} bytes of output and was stopped${later}`;
    failures.push(`${suite.name}: ${detail}; retained log: ${suite.log}\n${readTail(suite.log)}`);
    if (timedOut || overflow) break;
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
