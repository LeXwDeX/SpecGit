# Native GitHub releases

GitHub Release is the permanent publication channel. npm publication, promotion,
registry checks and npm-specific recovery have been removed. Interrupted GitHub
publication still has the recovery procedure below.

## Release

After the intended changes are merged, dispatch the workflow on `main`:

```sh
gh workflow run release-prepare.yml --ref main -f release_version=2.29.0
```

The version must match Cargo and the private development workspace. Before dispatch,
merge a change made with `node scripts/bump-version.mjs <version>` (`--dry-run` lists the files):
it updates every version location listed in `scripts/version-sources.mjs`, merges the
[change fragments](../../changes/README.md) `changes/<Issue>.md` in ascending Issue order
into [CHANGELOG.md](../../CHANGELOG.md) under a new `# <version>` section, which must hold
the user-facing changes and compatibility notes, and removes the merged fragments. The publisher
renders the Release body from
[the Release template](../../.github/RELEASE_TEMPLATE.md) and that section, with tag-pinned
installation, maintenance and migration links. The version check in each build job renders
the notes first: a missing or empty section, a missing previous version or a malformed or
unknown template placeholder stops the run before building or signing, and the publisher
checks again before the tag is created. Fix such a failure with a new main commit; recovery
cannot change the notes of a source commit. To change the Release layout, edit the
template and its tests.

The workflow
builds on GitHub-hosted standard runners: Linux x64 glibc on `ubuntu-24.04` and
macOS arm64 on `macos-15`, with pinned Rust.
The macOS job verifies the hosted environment, ARM64 architecture and the image-provided
compiler without changing system Xcode selection. Missing tools fail the job.
Each compiled binary runs three simple smoke checks:
`--human --version`, `--help` and `--schema`. Release does not repeat full source,
installed native CLI regression suites; those remain in CI.

When both builds and smoke checks succeed, the final job verifies the source,
architecture and SHA-256, packages the tested executables using Python 3.13 ZIP
support, and signs the checksum manifest with Cosign 3.1.3 using GitHub Actions
OIDC. It publishes exactly these assets:

- `specgit-<version>-darwin-arm64.zip`
- `specgit-<version>-linux-x64-gnu.zip`
- `SHA256SUMS`
- `SHA256SUMS.sigstore.json`

Only the final job has repository write and OIDC token permissions, and only its publisher step
and the read-only source check step receive the workflow's `GH_TOKEN`. The publishing runner needs GitHub CLI 2.99 or newer (including `gh api --slurp`).
No custom release credential is needed. The
publisher checks current `main` and the two successful build jobs before writing.
Before signing and again before publication, the source check gate reads all check-run
pages and requires exactly one successful `Required verification` and `SpecGit Acceptance`
from GitHub Actions for the exact source SHA. Missing, pending, failed, ambiguous or
incomplete checks stop the release. The main CI run supplies both checks. It then
verifies the signature against the exact main Release workflow identity, creates a
draft, uploads missing assets, verifies downloaded bytes, then makes the Release
stable/latest. Checksums, the source commit and the build run appear in the rendered Release notes.
The Sigstore signature covers only `SHA256SUMS`, and therefore the two ZIP bytes
listed there. The source commit, version, build run and internal
`native-release.json` are outside the signed payload; cross-check the tag commit
and the build run separately. Re-signing creates different signature bytes and
cannot overwrite an existing immutable signature asset. The internal
`native-release.json` and smoke reports remain Actions artifacts, not Release
attachments. The four published assets are unchanged. A branch dispatch cannot
publish.

## Host load verification

Host load probes are an optional release-readiness check, not a CI job. Run them
before a release that changes setup, host registration, the generated Skill,
project guidance or hook context, and repeat them on a machine that has the real
hosts installed:

```sh
python3 runtime/scripts/host-load-probe.py \
  --binary /absolute/path/to/installed/specgit --host all
```

The probe creates a temporary project, runs the installed CLI's `setup`, starts
one bounded non-interactive session per host and checks what that host actually
loaded: Skill discovery, project guidance, a SessionStart hook that injects no
rules (on Codex, a seeded recovery hint) and PreToolUse recovery context. Model
traffic goes to loopback-only synthetic servers; no user credentials or remote
model are used. Host configuration and state stay under
the temporary directory, and the temporary project is removed afterwards. Use
`--keep` to inspect the evidence directory.

Each host reports `pass`, `fail` or `not-installed`, plus one status per check:

- `pass` — the installed host itself exposed or delivered the asset.
- `fail` — the host is installed but a check failed or could not be observed.
- `not-installed` — the host CLI was not found. This is never a pass; install the
  host or point at it with `--claude`, `--codex` or `--opencode`.
- `not-supported` — the host has no supported hook surface for that check. It is
  not evidence of hook delivery.
- `not-checked` — the host is installed but the probe could not observe the
  check without human trust or interaction.

The process exits zero only when every requested host reports `pass`. Codex
requires the host's own `/hooks` trust review for project hooks; the probe does
not automate, assume or bypass that trust, so Codex hook checks normally report
`not-checked` and make the run non-passing. Written registration alone is never
treated as load evidence. A release that claims host support should include a
`pass` report for each host it claims, or state the limitation explicitly.

## Resume an interrupted publication

For failed publication, reuse the retained signed bundle from the original attempt.
Re-signing creates different signature bytes and cannot overwrite an existing
immutable signature asset. Do not rerun the assembly job: it signs again. Retry
only the publisher with the original retained signed bundle, even after a partial upload.
For a failed run, manual recovery requires both native build jobs and every
assembly step before publication, including signing, to have succeeded. A build
or signing failure is not recoverable publication evidence. The retained signature
and archive hashes are verified again before any write.
Matching tags/assets are reused; different immutable bytes or a foreign tag stop
the run. Do not rebuild and overwrite an already published version.

The Actions artifact `specgit-release-<source SHA>-<attempt>` also supports explicit recovery
through the existing authenticated `gh` session:

```sh
node runtime/distribution/publish.mjs \
  --directory /absolute/native-bundle \
  --version 2.29.0 --source <current-main-sha> --build-run <qualified-run-id> \
  --github
```

Run recovery from a checkout of the release source commit so the notes use its template
and CHANGELOG. The recovery runner needs Python 3.13, Node.js and Cosign 3.1.3 (or compatible).
Without `--github`, archive/checksum verification is offline and read-only and does
not claim signature verification. With `--preflight`,
the publisher verifies provenance and current main but performs no publication.
Retired `--npm` and npm recovery flags are rejected. Existing public npm versions
are historical; this workflow does not change or delete them.

See [agent installation](../../docs/agent-install.md) and
[v2 migration](../../docs/migration-v2.md).

## Private engineering compatibility

The public npm wrapper, platform-package staging and npm-installed qualification
have been removed. CI installs a copy of the compiled native executable and runs
the full Rust test inventory against it. The private root Node workspace only checks repository contracts. The v1
TypeScript implementation and package fixtures are retired. Historical v1 guides
are archived and do not provide another supported workflow.
