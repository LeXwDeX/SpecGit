import { readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';

// Single list of every tracked location that carries the current product version.
// Each pattern must match exactly once; its first capture group is the version.
// The reference is runtime/Cargo.toml, which defines the product version.
const VERSION = String.raw`(\d+\.\d+\.\d+)`;
const rule = (file, label, source) => ({ file, label, pattern: new RegExp(source.replace('VERSION', VERSION), 'dm') });
const manifestVersion = file => rule(file, 'top-level "version"', String.raw`^  "version": "VERSION",$`);

export const referenceSource = 'runtime/Cargo.toml';
export const versionSources = [
  rule('runtime/Cargo.toml', '[package] version', String.raw`^\[package\]\nname = "specgit-runtime"\nversion = "VERSION"$`),
  rule('runtime/Cargo.lock', 'specgit-runtime package version', String.raw`^\[\[package\]\]\nname = "specgit-runtime"\nversion = "VERSION"$`),
  manifestVersion('package.json'),
  manifestVersion('plugin/.claude-plugin/plugin.json'),
  manifestVersion('plugin/plugin.json'),
  rule('plugin/skills/specgit-native/SKILL.md', 'Contract version', String.raw`^Contract version: VERSION\.$`),
  rule('.github/workflows/release-prepare.yml', 'release_version default', String.raw`^      release_version:\n(?:        .*\n)*?        default: VERSION$`),
  rule('README.md', 'current runtime sentence', String.raw`The current runtime is VERSION\.`),
  rule('docs/supported-tools.md', 'opening sentence', String.raw`^SpecGit VERSION provides a native CLI`),
  rule('runtime/distribution/README.md', 'release dispatch command', String.raw`^gh workflow run release-prepare\.yml --ref main -f release_version=VERSION$`),
  rule('runtime/distribution/README.md', 'publish recovery command', String.raw`^  --version VERSION --source <current-main-sha>`),
  rule('site/index.html', 'release pill', String.raw`^ *vVERSION · Signed native release$`),
  rule('site/zh/index.html', 'release pill', String.raw`^ *vVERSION · 签名原生发行版$`),
];
// CHANGELOG.md is checked for a "# <version>" heading and rewritten by moving the
// "# Unreleased" entries under a new heading, so it is not a pattern rule.
export const changelogFile = 'CHANGELOG.md';
export const versionFiles = [...new Set([...versionSources.map(source => source.file), changelogFile])].sort();

export const isStableVersion = value => /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/.test(value);
// Negative when a is lower than b, zero when equal, positive when higher.
const compareVersions = (a, b) => {
  const [left, right] = [a, b].map(value => value.split('.').map(Number));
  return left.map((part, index) => part - right[index]).find(difference => difference !== 0) ?? 0;
};

function locate(text, source) {
  const matches = [...text.matchAll(new RegExp(source.pattern.source, 'gdm'))];
  if (matches.length !== 1) {
    throw new Error(`${source.file}: ${source.label} must match exactly once, found ${matches.length}`);
  }
  const [start, end] = matches[0].indices[1];
  return { version: matches[0][1], start, end };
}

const headingPattern = version => new RegExp(`^# ${version.replaceAll('.', '\\.')}$`, 'm');

// Reads every rule; returns one entry per rule with either a version or an error.
export function readVersionSources(root) {
  const cache = new Map();
  const read = file => {
    if (!cache.has(file)) cache.set(file, readFileSync(path.join(root, file), 'utf8'));
    return cache.get(file);
  };
  return versionSources.map(source => {
    try {
      return { file: source.file, label: source.label, version: locate(read(source.file), source).version };
    } catch (error) {
      return { file: source.file, label: source.label, error: error.code === 'ENOENT' ? `${source.file}: missing file` : error.message };
    }
  });
}

// Throws one error naming every file that disagrees with runtime/Cargo.toml.
export function checkVersionSources(root) {
  const entries = readVersionSources(root);
  const reference = entries.find(entry => entry.file === referenceSource);
  if (reference.error) throw new Error(`Version sources: ${reference.error}`);
  const version = reference.version;
  const failures = entries.flatMap(entry => {
    if (entry.error) return [entry.error];
    if (entry.version !== version) return [`${entry.file}: ${entry.label} is ${entry.version}`];
    return [];
  });
  let changelog = '';
  try { changelog = readFileSync(path.join(root, changelogFile), 'utf8'); } catch { /* reported below */ }
  if (!headingPattern(version).test(changelog)) failures.push(`${changelogFile}: "# ${version}" heading is missing`);
  if (failures.length) {
    throw new Error(`Version drift from ${referenceSource} ${version} (run node scripts/bump-version.mjs <version>):\n${failures.join('\n')}`);
  }
  return version;
}

// Moves the entries under "# Unreleased" to a new "# <version>" heading and keeps
// an empty "# Unreleased". An existing heading for the current version leaves the file
// unchanged; one for a new version is refused while "# Unreleased" still has entries,
// which the release would otherwise leave out.
export function releaseChangelog(text, version, current = version) {
  const unreleased = [...text.matchAll(/^# Unreleased\n/gm)];
  const body = () => {
    const bodyStart = unreleased[0].index + unreleased[0][0].length;
    const next = text.slice(bodyStart).search(/^# /m);
    const bodyEnd = next === -1 ? text.length : bodyStart + next;
    return { bodyStart, bodyEnd, entries: text.slice(bodyStart, bodyEnd).trim() };
  };
  if (headingPattern(version).test(text)) {
    if (version !== current && unreleased.length === 1 && body().entries) {
      throw new Error(`${changelogFile}: "# ${version}" already exists while "# Unreleased" still has entries; move them under it first`);
    }
    return text;
  }
  if (unreleased.length !== 1) throw new Error(`${changelogFile}: "# Unreleased" must appear exactly once, found ${unreleased.length}`);
  const { bodyStart, bodyEnd, entries } = body();
  if (!entries) throw new Error(`${changelogFile}: "# Unreleased" has no entries to release as ${version}`);
  const rest = text.slice(bodyEnd);
  return `${text.slice(0, bodyStart)}\n# ${version}\n\n${entries}\n${rest ? `\n${rest}` : ''}`;
}

// Computes every rewrite before anything is written; throws if any location fails.
// Returns the changed files and their new contents.
export function planVersionBump(root, version) {
  if (!isStableVersion(version)) throw new Error(`Not a stable x.y.z version: ${version}`);
  const contents = new Map();
  const read = file => {
    if (!contents.has(file)) contents.set(file, readFileSync(path.join(root, file), 'utf8'));
    return contents.get(file);
  };
  const failures = [];
  const next = new Map();
  let current;
  for (const source of versionSources) {
    try {
      const text = next.get(source.file) ?? read(source.file);
      const { version: found, start, end } = locate(text, source);
      if (source.file === referenceSource) {
        current = found;
        // A lower version would release behind an existing section or reuse a published one.
        if (compareVersions(version, current) < 0) {
          failures.push(`${referenceSource}: ${version} is lower than the current version ${current}`);
        }
      }
      next.set(source.file, text.slice(0, start) + version + text.slice(end));
    } catch (error) {
      failures.push(error.code === 'ENOENT' ? `${source.file}: missing file` : error.message);
    }
  }
  try {
    next.set(changelogFile, releaseChangelog(read(changelogFile), version, current));
  } catch (error) {
    failures.push(error.code === 'ENOENT' ? `${changelogFile}: missing file` : error.message);
  }
  if (failures.length) throw new Error(`Version bump to ${version} aborted; no file was written:\n${failures.join('\n')}`);
  return [...next].filter(([file, text]) => text !== read(file)).map(([file, text]) => ({ file, text }));
}

export function writeVersionBump(root, changes) {
  for (const { file, text } of changes) writeFileSync(path.join(root, file), text);
}
