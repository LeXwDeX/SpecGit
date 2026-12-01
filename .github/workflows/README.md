# Workflows

- CI: repository contracts, two native Rust platforms (Linux x64 and macOS arm64),
  installed regressions, Required verification and the protected SpecGit
  Acceptance status.
- Security: dependency review, Cargo audit and private Node tooling audit.
- Release: explicit main dispatch, two native builds, signed ZIP publication.
- Pages: main-only deployment of the static bilingual site in `site/`; no build
  step, Node.js or third-party assets.
- CodeQL: GitHub-managed default setup; its repository setting selects the standard
  GitHub runner independently of these tracked workflow files.

Runner routing uses GitHub-hosted runners across all events: `ubuntu-24.04` for
Linux x64 and `macos-15` for macOS ARM64. On pull requests the Rust matrix runs
Linux only; pushes to main, merge groups and manual runs execute both platforms.
Other CI jobs and release builds also use GitHub-hosted runners. CodeQL routing
is selected by its native repository setting, independently of these tracked
workflow files. No v1 verifier or completion controller remains. GitHub owns
native auto-merge and Issue closure. [CI scope](../../docs/ci-scope.md) is the
only source for routing details.
