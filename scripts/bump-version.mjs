#!/usr/bin/env node
// Rewrites every version location listed in version-sources.mjs and releases the
// CHANGELOG "# Unreleased" entries. Nothing is written unless every location matches.
import { realpathSync } from 'node:fs';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { parseArgs } from 'node:util';
import { planVersionBump, writeVersionBump } from './version-sources.mjs';

const usage = 'Usage: node scripts/bump-version.mjs <x.y.z> [--dry-run]';

function main() {
  let parsed;
  try {
    parsed = parseArgs({ allowPositionals: true, options: { 'dry-run': { type: 'boolean' } } });
  } catch (error) {
    process.stderr.write(`${error.message}\n${usage}\n`);
    process.exitCode = 2;
    return;
  }
  const { values, positionals } = parsed;
  if (positionals.length !== 1) {
    process.stderr.write(`${usage}\n`);
    process.exitCode = 2;
    return;
  }
  const [version] = positionals;
  const root = fileURLToPath(new URL('../', import.meta.url));
  let changes;
  try {
    changes = planVersionBump(root, version);
  } catch (error) {
    process.stderr.write(`${error.message}\n`);
    process.exitCode = 1;
    return;
  }
  if (!changes.length) {
    process.stdout.write(`All version sources already at ${version}; no changes.\n`);
    return;
  }
  const dryRun = values['dry-run'] === true;
  if (!dryRun) writeVersionBump(root, changes);
  process.stdout.write(`${dryRun ? 'Would update' : 'Updated'} ${changes.length} files to ${version}:\n${changes.map(change => `  ${change.file}`).join('\n')}\n`);
}

const entry = process.argv[1] && realpathSync(process.argv[1]);
const module = realpathSync(fileURLToPath(import.meta.url));
if (entry && pathToFileURL(entry).href === pathToFileURL(module).href) main();
