#!/usr/bin/env node
// One local entry for the repository and native product checks. Each step runs
// in order and the first failure ends the run with that step's exit code.
import { spawnSync } from 'node:child_process';
import { existsSync, readFileSync, readdirSync, realpathSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

const root = fileURLToPath(new URL('../', import.meta.url));
const runtime = path.join(root, 'runtime');
export const windowsTarget = 'x86_64-pc-windows-msvc';

// Same arguments as the lint phase of runtime/scripts/native-resume.mjs;
// scripts/tests/verify-local.test.mjs keeps the two in step.
export const fmtArgs = ['fmt', '--check'];
export const clippyArgs = ['clippy', '--locked', '--all-targets', '--features', 'test-fixtures', '--', '-D', 'warnings'];
export const defaultClippyArgs = ['clippy', '--locked', '--lib', '--bins', '--', '-D', 'warnings'];
// Local only: CI does not run Windows, so this keeps the compatibility code compiling.
export const windowsClippyArgs = ['clippy', '--locked', '--all-targets', '--features', 'test-fixtures', '--target', windowsTarget, '--', '-D', 'warnings'];
export const testArgs = ['test', '--locked', '--all-targets', '--features', 'test-fixtures'];
export const namedTestArgs = name => ['test', '--locked', '--features', 'test-fixtures', '--test', name];

export const usage = `Usage: pnpm verify [options]
       node scripts/verify-local.mjs [options]

Runs local verification in order and stops at the first failing step.

  (no options)    Full product verification: the --quick steps, then
                  cargo test --locked --all-targets --features test-fixtures.
  --quick         Everything except the full cargo test run:
                  pnpm install (skipped when node_modules is complete), Node
                  repository tests, metadata check, cargo fmt, both CI clippy
                  runs and the local Windows cross-target clippy.
  --test <name>   Run cargo test --locked --features test-fixtures --test <name>
                  (a file in runtime/tests/). Repeatable. Alone, only the named
                  test suites run; with --quick they run after the quick steps.
  -h, --help      Show this help.

Pinned toolchain: runtime/rust-toolchain.toml. The Windows cross-target clippy
runs only when ${windowsTarget} is installed for that toolchain; otherwise it
is skipped with a notice. Install it once with:
  rustup target add ${windowsTarget}`;

// Ready only when every declared dependency is installed at its exact pinned version;
// a range or a mismatch (for example after a lockfile bump) re-runs the install.
function dependenciesReady() {
  const workspace = JSON.parse(readFileSync(path.join(root, 'package.json'), 'utf8'));
  const declared = Object.entries({ ...workspace.dependencies, ...workspace.devDependencies });
  return declared.every(([name, version]) => {
    const manifest = path.join(root, 'node_modules', name, 'package.json');
    return existsSync(manifest) && JSON.parse(readFileSync(manifest, 'utf8')).version === version;
  });
}

function windowsTargetInstalled() {
  const result = spawnSync('rustup', ['target', 'list', '--installed'], { cwd: runtime, encoding: 'utf8' });
  return result.status === 0 && result.stdout.split(/\r?\n/).some(line => line.trim() === windowsTarget);
}

/**
 * @param {{ quick?: boolean, tests?: string[] }} options
 * @param {{ dependenciesReady: boolean, windowsTargetInstalled: boolean }} environment
 */
export function plan({ quick = false, tests = [] }, environment) {
  /** @type {({ name: string, cwd: string, executable: string, args: string[] } | { name: string, skip: string })[]} */
  const steps = [];
  const node = (name, args) => steps.push({ name, cwd: root, executable: process.execPath, args });
  const cargo = (name, args) => steps.push({ name, cwd: runtime, executable: 'cargo', args });
  if (tests.length && !quick) {
    for (const name of tests) cargo(`cargo test --test ${name}`, namedTestArgs(name));
    return steps;
  }
  if (quick && environment.dependenciesReady) steps.push({ name: 'pnpm install', skip: 'node_modules already provides every dependency at its pinned version.' });
  else steps.push({ name: 'pnpm install', cwd: root, executable: 'pnpm', args: ['install', '--frozen-lockfile', '--ignore-scripts'] });
  const nodeTests = readdirSync(path.join(root, 'scripts', 'tests')).filter(name => name.endsWith('.test.mjs')).sort()
    .map(name => `scripts/tests/${name}`);
  node('node repository tests', ['--test', ...nodeTests]);
  node('metadata check', ['scripts/ci-metadata-check.mjs']);
  cargo('cargo fmt', fmtArgs);
  cargo('cargo clippy (test-fixtures)', clippyArgs);
  cargo('cargo clippy (default features)', defaultClippyArgs);
  if (environment.windowsTargetInstalled) cargo('cargo clippy (Windows cross-target)', windowsClippyArgs);
  else steps.push({ name: 'cargo clippy (Windows cross-target)', skip: `target ${windowsTarget} is not installed for the pinned toolchain; run: rustup target add ${windowsTarget}` });
  if (quick) for (const name of tests) cargo(`cargo test --test ${name}`, namedTestArgs(name));
  else cargo('cargo test', testArgs);
  return steps;
}

const seconds = ms => `${(ms / 1000).toFixed(1)}s`;

// Like the CI source-tests phase, verify the source build: an inherited
// SPECGIT_TEST_BINARY would point the Rust tests at a separately installed executable.
export function stepEnvironment(environment = process.env) {
  const env = { ...environment };
  delete env.SPECGIT_TEST_BINARY;
  return env;
}

/** @param {string[]} args @returns {number} exit code */
export function main(args, write = line => process.stdout.write(line + '\n')) {
  let values;
  try {
    ({ values } = parseArgs({ args, options: {
      quick: { type: 'boolean' }, test: { type: 'string', multiple: true }, help: { type: 'boolean', short: 'h' },
    } }));
  } catch (error) {
    process.stderr.write(`${error.message}\n\n${usage}\n`);
    return 2;
  }
  if (values.help) { write(usage); return 0; }
  const tests = values.test ?? [];
  const steps = plan({ quick: values.quick, tests }, {
    dependenciesReady: values.quick ? dependenciesReady() : false,
    windowsTargetInstalled: tests.length && !values.quick ? false : windowsTargetInstalled(),
  });
  const began = Date.now();
  const skipped = [];
  const env = stepEnvironment();
  for (const [index, step] of steps.entries()) {
    const label = `[${index + 1}/${steps.length}] ${step.name}`;
    if ('skip' in step) {
      write(`${label}: skipped: ${step.skip}`);
      // A ready install is not a check; any other skip leaves a check unrun and is named in the summary.
      if (step.name !== 'pnpm install') skipped.push(step.name);
      continue;
    }
    const shown = step.executable === process.execPath ? 'node' : step.executable;
    write(`${label}: ${shown} ${step.args.join(' ')}  (cwd: ${path.relative(root, step.cwd) || '.'})`);
    const start = Date.now();
    const result = spawnSync(step.executable, step.args, { cwd: step.cwd, env, stdio: 'inherit' });
    const elapsed = seconds(Date.now() - start);
    if (result.error || result.status !== 0) {
      const reason = result.error ? result.error.message : result.signal ? `signal ${result.signal}` : `exit ${result.status}`;
      write(`${label}: FAILED (${reason}) after ${elapsed}`);
      return typeof result.status === 'number' && result.status !== 0 ? result.status : 1;
    }
    write(`${label}: ok in ${elapsed}`);
  }
  const elapsed = seconds(Date.now() - began);
  if (skipped.length) write(`verify: steps run passed in ${elapsed}; SKIPPED: ${skipped.join(', ')}`);
  else write(`verify: all steps passed in ${elapsed}`);
  return 0;
}

// Compare real paths: Node resolves import.meta.url through symlinks but leaves argv[1] as typed.
if (process.argv[1] && realpathSync(process.argv[1]) === realpathSync(fileURLToPath(import.meta.url))) {
  process.exitCode = main(process.argv.slice(2));
}
