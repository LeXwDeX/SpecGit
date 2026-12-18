import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  clippyArgs, defaultClippyArgs, fmtArgs, namedTestArgs, plan, stepEnvironment, testArgs, windowsClippyArgs, windowsTarget,
} from '../verify-local.mjs';

// The local entry must lint with exactly the cargo arguments of the CI lint phase.
function ciLintCommands() {
  const text = readFileSync(new URL('../../runtime/scripts/native-resume.mjs', import.meta.url), 'utf8');
  const phase = text.match(/case 'lint':([\s\S]*?)\n\s*break;/);
  assert(phase, 'native-resume.mjs must keep a lint phase');
  const commands = [...phase[1].matchAll(/command\('cargo', (\[[^\]]*\])/g)]
    .map(match => JSON.parse(match[1].replaceAll("'", '"')));
  assert(commands.length > 0, 'the lint phase must run cargo');
  return commands;
}

test('local lint commands match the CI lint phase of native-resume.mjs', () => {
  assert.deepEqual(ciLintCommands(), [fmtArgs, clippyArgs, defaultClippyArgs]);
});

test('the Windows cross-target clippy is the CI clippy with only the target added', () => {
  const index = windowsClippyArgs.indexOf('--target');
  assert.equal(windowsClippyArgs[index + 1], windowsTarget);
  assert.deepEqual([...windowsClippyArgs.slice(0, index), ...windowsClippyArgs.slice(index + 2)], clippyArgs);
});

const ready = { dependenciesReady: true, windowsTargetInstalled: true };
const cargoArgs = steps => steps.filter(step => step.executable === 'cargo').map(step => step.args);

test('full verification installs dependencies, runs every lint and the complete cargo test', () => {
  const steps = plan({}, ready);
  assert.deepEqual(steps[0].args, ['install', '--frozen-lockfile', '--ignore-scripts']);
  const node = steps.filter(step => step.executable === process.execPath).map(step => step.args);
  assert.equal(node[0][0], '--test');
  assert(node[0].includes('scripts/tests/verify-local.test.mjs'));
  assert.deepEqual(node[1], ['scripts/ci-metadata-check.mjs']);
  assert.deepEqual(cargoArgs(steps), [fmtArgs, clippyArgs, defaultClippyArgs, windowsClippyArgs, testArgs]);
  assert(steps.filter(step => step.executable === 'cargo').every(step => step.cwd.endsWith('runtime')));
});

test('quick verification skips a ready install and the complete cargo test', () => {
  const steps = plan({ quick: true }, ready);
  assert.equal(steps[0].name, 'pnpm install');
  assert.match(steps[0].skip, /node_modules/);
  assert.deepEqual(cargoArgs(steps), [fmtArgs, clippyArgs, defaultClippyArgs, windowsClippyArgs]);
  assert.equal(plan({ quick: true }, { ...ready, dependenciesReady: false })[0].executable, 'pnpm');
});

test('a missing Windows target is skipped with the install command, never silently', () => {
  const steps = plan({ quick: true }, { ...ready, windowsTargetInstalled: false });
  assert(!cargoArgs(steps).some(args => args.includes('--target')));
  const skipped = steps.find(step => step.name.includes('Windows'));
  assert.match(skipped.skip, new RegExp(`rustup target add ${windowsTarget}`));
});

test('--test runs only the named suites alone and appends them to --quick', () => {
  assert.deepEqual(plan({ tests: ['hooks', 'architecture'] }, ready).map(step => step.args),
    [namedTestArgs('hooks'), namedTestArgs('architecture')]);
  assert.deepEqual(namedTestArgs('hooks'), ['test', '--locked', '--features', 'test-fixtures', '--test', 'hooks']);
  const quick = cargoArgs(plan({ quick: true, tests: ['hooks'] }, ready));
  assert.deepEqual(quick, [fmtArgs, clippyArgs, defaultClippyArgs, windowsClippyArgs, namedTestArgs('hooks')]);
});

test('steps verify the source build, not an inherited installed binary', () => {
  const env = stepEnvironment({ PATH: '/bin', SPECGIT_TEST_BINARY: '/installed/specgit' });
  assert.deepEqual(env, { PATH: '/bin' });
});
