# CI scope

The repository builds and tests the Rust 2 CLI. The v1 TypeScript implementation,
Vitest suite, npm package checks and custom acceptance/completion controllers
are retired. Historical v1 documents are not active development instructions.

## Documentation short path

The short path only shortens verification. Documentation changes still need a
selected Issue and a PR. For README, Wiki, ordinary docs and manual project
guidance, review the relevant content and run `node scripts/ci-metadata-check.mjs`. Install locked Node tooling
with `pnpm install --frozen-lockfile --ignore-scripts` if needed. No Rust rebuild
is required for a documentation-only change.

Change fragments `changes/<Issue>.md` and `changes/README.md` take the short path too.

The static GitHub Pages sources under `site/` also take the short path: they are
neither compiled nor shipped with the runtime. Their contract tests in
`scripts/tests/site.test.mjs` run in `Native repository contracts`, which runs on
every change, so locally run `node --test scripts/tests/site.test.mjs` as well.
The site tests and `.github/workflows/pages.yml` themselves remain product inputs.

Executable workflows, shipped
runtime references, schemas, templates and scripts are product inputs even when
they use Markdown. Preserve unrelated dirty files.

## Product verification

The change classifier examines the complete Git diff, retains both sides of a
rename, and fails closed on missing range evidence. `.gitignore` never grants
verification exemptions. Unknown paths require product verification.
CI and security classification execute the classifier from the event's base commit,
not the pull request checkout. Missing base evidence fails closed.

Pull request CI and security checks do not run automatically on open, push or reopen.
On a PR they run only when it is marked ready for review. Open every PR as a draft,
push new commits while it is a draft, and run `gh pr ready <N>` once when the task
is complete. To re-run CI on a PR that is already ready, toggle it:
`gh pr ready <N> --undo`, then `gh pr ready <N>`.

A manual `workflow_dispatch` run on the PR branch does not satisfy the PR's
required `SpecGit Acceptance` check. It runs on the same commit, but GitHub does
not include its results in the PR's status check rollup, so the PR stays `BLOCKED`
even when every manual job passes. A manual run also always performs the full
two-platform build, whatever the diff. Use it for full verification of main or a
branch, not for PR acceptance. The PR is done only when
`gh pr view <N> --json mergeStateStatus` reports `CLEAN`, or only human review is
missing; a green run or a missing failure notification is not completion.

On `pull_request` events the Rust matrix runs Linux only; macOS does not run.
Pushes to main, merge groups, manual runs and release builds keep both platform
jobs: Linux x64 and macOS arm64. CI and release builds no longer run on Windows,
and no Windows package is published. The source keeps its Windows compatibility
code, but it receives no Windows integration testing.

To keep that code compiling, local product verification (`pnpm verify` or
`pnpm verify --quick`) also runs a Windows cross-target lint before pushing:
`cargo clippy --locked --all-targets --features test-fixtures --target x86_64-pc-windows-msvc -- -D warnings`
(install the target once with `rustup target add x86_64-pc-windows-msvc`; without it
`pnpm verify` skips this step with a notice). It type-checks
and lints only, without linking or running. This check is local only; GitHub Actions does not run it.

Host load probes are local only. `runtime/scripts/host-load-probe.py` starts real
installed hosts against an isolated temporary project and reports `pass`, `fail` or
`not-installed` per host. Run it before a release that changes setup, host registration,
Skill or guidance assets, and read it as optional release evidence rather than a CI gate;
a missing host is not a pass. See the [release checklist](../runtime/distribution/README.md#host-load-verification).

All CI jobs (PRs, pushes to main, merge groups, and manual runs) and release
builds use GitHub-hosted runners: `ubuntu-24.04` for Linux x64 and `macos-15`
for macOS ARM64. This retires the earlier self-hosted Linux runner routing
(including the owner-runner-only decision in #528) and avoids executing
third-party `build.rs` code from Dependabot or PR branches on owner-managed
machines. GitHub-managed CodeQL default setup is configured separately in
security settings.
The full native matrix covers Linux x64 and macOS arm64; PR runs
execute only the Linux entry. Each platform job checks Rust formatting and lint,
compiles and runs every source test, verifies native distribution tooling,
compiles and installs the release executable, then repeats the public regression
inventory through that installed executable. Verified phase
outputs stay in the current job's temporary runner directory; a new job starts
clean. Qualification evidence is retained as Actions artifacts. Neither path treats
an incomplete phase as passed.

Repository contract tests check workflow permissions, exact native runner
routing, signed publication identity, the required dependency chain and metadata
classification.
`Required verification` succeeds only when classification and repository contracts
pass and every applicable Rust matrix job succeeds. On PRs only the Linux matrix
job can apply, so a product-changing PR needs only that result; on main pushes
both platform jobs must succeed. Documentation-only changes must have the
Rust job skipped. `SpecGit Acceptance` depends on that result and
requires a ready PR targeting main; it inherits the same PR scope. The existing
protected status name is retained.
GitHub owns merge eligibility and protection; there is no v1 `finish` verdict.

Dependency Review runs on every PR and fails on high-severity dependency findings.
Administrator action is required: bind trusted `ci.yml` and `security.yml` workflows
in the repository ruleset, retain `SpecGit Acceptance`, and require the
`Dependency Review` check from GitHub Actions. Confirm the platform's required
workflow binding enforces the trusted base workflow and works with merge queues
before enabling it. Verify the ruleset and a failing high-severity test PR after
configuration. Repository workflow changes alone do not enforce the ruleset.
Scheduled audit examines the native
Cargo dependency lockfile; private Node verification tooling is audited separately.
Missing tools or unavailable runner capacity leave verification pending or failed.

## Delivery and release

Use native SpecGit 2 Issue and PR operations with the installed schema and existing
user authorization. Verify current PR head checks before an authorized merge and
read back the merged request, its native closing set and every associated Issue. A
successful observation is not delivery completion; `completed` also requires each
selected Issue to appear in that request's native closing set and every associated
Issue to be closed.

Merging does not authorize publication. The explicitly dispatched Release workflow
builds both platforms from main, requires successful `Required verification` and
`SpecGit Acceptance` checks on that exact source SHA before signing and again before
publication. Those checks come from the main push run, which still exercises the full
native matrix (Linux x64 and macOS arm64). The release then signs SHA256SUMS with
the trusted workflow identity, verifies the signature and uploaded bytes, and
preserves immutable releases. The signature covers only `SHA256SUMS`, and therefore the ZIP bytes; the
source commit, version, build run and internal `native-release.json` are not in the
signed payload, so cross-check the tag commit and the native build workflow run
separately. See the [native release procedure](../runtime/distribution/README.md).

Local CLI installation or init/setup refresh needs no product delivery when no
shared tracked changes are intended. Inspect the resulting diff before sharing it.
