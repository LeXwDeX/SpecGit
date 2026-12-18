# Repository verification

`ci-change-scope.mjs` classifies complete committed diffs for native CI.
`ci-metadata-check.mjs` checks metadata, retired entry points and all repository Markdown through
`documentation-check.mjs`: local/main-branch links, heading anchors, Wiki navigation,
current version references and complete specification templates. Immutable external
historical links are retained as citations; this offline check does not claim their
remote availability.
`version-sources.mjs` lists every version location; the metadata check requires them to
match `runtime/Cargo.toml`, and `bump-version.mjs <x.y.z> [--dry-run]` rewrites them all and
merges the `changes/<Issue>.md` fragments into CHANGELOG.md. The metadata check also validates
the fragments and requires an empty `# Unreleased` section.
`tests/` covers repository workflow security and fail-closed scope selection.

Run `pnpm install --frozen-lockfile --ignore-scripts`, then `pnpm test` and
`node scripts/ci-metadata-check.mjs`. `verify-local.mjs` (`pnpm verify`, see `--help`) runs
these and the native fmt, clippy and test checks in order as one local entry; its
test keeps the lint arguments identical to the CI lint phase. Native product scripts live in
`runtime/scripts/` and release tooling in `runtime/distribution/`.
