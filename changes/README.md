# Change fragments

Each PR records its user-facing changes in `changes/<Issue>.md`, named after the
selected Issue number (for example `changes/1071.md`). Further PRs for the same Issue
append to the same file. Do not edit the `# Unreleased` section of
[CHANGELOG.md](../CHANGELOG.md); it stays empty.

A fragment holds only the list text the release section will carry: top-level `- `
items, optionally `- **Compatibility changes.**` with indented sub-items, no headings
and no blank lines. It must cite its Issue as `(#<Issue>)`. Links resolve from the
repository root, as in CHANGELOG.md.

```md
- Make `doctor` report a missing guard hook with the stage and path. (#1071)
```

`node scripts/ci-metadata-check.mjs` validates the fragments. During a release,
`node scripts/bump-version.mjs <version>` merges them in ascending Issue order under the
new `# <version>` heading and removes them; see the
[release procedure](../runtime/distribution/README.md#release).
