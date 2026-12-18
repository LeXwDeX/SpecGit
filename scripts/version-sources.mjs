import { readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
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
// CHANGELOG.md is checked for a "# <version>" heading and rewritten by merging the
// change fragments under a new heading, so it is not a pattern rule.
export const changelogFile = 'CHANGELOG.md';
// Each PR records its changes in changes/<Issue>.md; the bump merges them into CHANGELOG.md.
export const fragmentDirectory = 'changes';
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

// Locates the single "# Unreleased" section; new entries are written as fragments, so it stays empty.
function unreleasedSection(text) {
  const unreleased = [...text.matchAll(/^# Unreleased\n/gm)];
  if (unreleased.length !== 1) throw new Error(`${changelogFile}: "# Unreleased" must appear exactly once, found ${unreleased.length}`);
  const bodyStart = unreleased[0].index + unreleased[0][0].length;
  const next = text.slice(bodyStart).search(/^# /m);
  const bodyEnd = next === -1 ? text.length : bodyStart + next;
  if (text.slice(bodyStart, bodyEnd).trim()) {
    throw new Error(`${changelogFile}: "# Unreleased" must be empty; write new entries to ${fragmentDirectory}/<Issue>.md`);
  }
  return { bodyStart, bodyEnd };
}

// A fragment is the CHANGELOG list text of one Issue: top-level "- " items with
// indented sub-items, no headings or blank lines, citing its own Issue as "(#<number>)".
function fragmentProblem(number, text) {
  const body = text.replace(/\r\n/g, '\n').trim();
  if (!body) return 'is empty';
  const lines = body.split('\n');
  if (lines.some(line => /^ {0,3}#{1,6}(?:\s|$)/.test(line))) return 'must not contain a "#" heading';
  if (lines.some(line => !line.trim())) return 'must not contain blank lines; they would split the release list';
  if (!lines[0].startsWith('- ')) return 'must start with a top-level "- " list item';
  if (lines.some(line => !line.startsWith('- ') && !/^\s/.test(line))) return 'must hold only "- " list items and indented sub-items';
  if (!body.includes(`(#${number})`)) return `must cite its Issue as "(#${number})"`;
  return null;
}

// Reads changes/: returns the valid fragments in ascending Issue order and one
// failure per file that is misnamed or malformed. A missing directory has no fragments;
// dot files (.DS_Store, editor swap files) are local clutter, never fragments.
export function readChangeFragments(root) {
  let names;
  try {
    names = readdirSync(path.join(root, fragmentDirectory), { withFileTypes: true });
  } catch (error) {
    if (error.code === 'ENOENT') return { fragments: [], failures: [] };
    throw error;
  }
  const fragments = [];
  const failures = [];
  for (const entry of names) {
    const file = `${fragmentDirectory}/${entry.name}`;
    if ((entry.name === 'README.md' && entry.isFile()) || entry.name.startsWith('.')) continue;
    const match = entry.name.match(/^([1-9]\d*)\.md$/);
    if (!match || !entry.isFile()) {
      failures.push(`${file}: a change fragment must be a file named <Issue number>.md`);
      continue;
    }
    const text = readFileSync(path.join(root, file), 'utf8');
    const problem = fragmentProblem(match[1], text);
    if (problem) failures.push(`${file}: ${problem}`);
    else fragments.push({ file, number: Number(match[1]), text: text.replace(/\r\n/g, '\n').trim() });
  }
  fragments.sort((a, b) => a.number - b.number);
  return { fragments, failures };
}

// Throws one error naming every malformed fragment and a non-empty "# Unreleased".
export function checkChangeFragments(root) {
  const { fragments, failures } = readChangeFragments(root);
  try {
    unreleasedSection(readFileSync(path.join(root, changelogFile), 'utf8'));
  } catch (error) {
    failures.push(error.code === 'ENOENT' ? `${changelogFile}: missing file` : error.message);
  }
  if (failures.length) throw new Error(`Change fragments are invalid (see ${fragmentDirectory}/README.md):\n${failures.join('\n')}`);
  return fragments.length;
}

// Merges the fragments, in ascending Issue order, under a new "# <version>" heading
// after the empty "# Unreleased". An existing heading for the current version leaves the
// file unchanged; one for a new version is refused while fragments remain, which the
// release would otherwise leave out.
export function releaseChangelog(text, version, fragments, current = version) {
  if (headingPattern(version).test(text)) {
    if (version !== current && fragments.length) {
      throw new Error(`${changelogFile}: "# ${version}" already exists while ${fragmentDirectory}/ still holds ${fragments.map(fragment => fragment.file).join(', ')}; merge them under it first`);
    }
    return text;
  }
  const { bodyStart, bodyEnd } = unreleasedSection(text);
  if (!fragments.length) throw new Error(`${fragmentDirectory}/: no change fragments to release as ${version}`);
  const rest = text.slice(bodyEnd);
  return `${text.slice(0, bodyStart)}\n# ${version}\n\n${fragments.map(fragment => fragment.text).join('\n')}\n${rest ? `\n${rest}` : ''}`;
}

// Computes every rewrite before anything is written; throws if any location fails.
// Returns the changed files and their new contents, then the released fragments to remove.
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
  const { fragments, failures: fragmentFailures } = readChangeFragments(root);
  failures.push(...fragmentFailures);
  let released = [];
  try {
    const changelog = read(changelogFile);
    const text = releaseChangelog(changelog, version, fragments, current);
    next.set(changelogFile, text);
    if (text !== changelog) released = fragments;
  } catch (error) {
    failures.push(error.code === 'ENOENT' ? `${changelogFile}: missing file` : error.message);
  }
  if (failures.length) throw new Error(`Version bump to ${version} aborted; no file was written:\n${failures.join('\n')}`);
  return [
    ...[...next].filter(([file, text]) => text !== read(file)).map(([file, text]) => ({ file, text })),
    ...released.map(({ file }) => ({ file, remove: true })),
  ];
}

export function writeVersionBump(root, changes) {
  for (const { file, text, remove } of changes) {
    if (remove) rmSync(path.join(root, file));
    else writeFileSync(path.join(root, file), text);
  }
}
