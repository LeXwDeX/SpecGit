# Contributing to SpecGit

Create or select an Issue with Why, Scope, Approach and Acceptance before tracked
implementation. Preserve its native closing reference in the PR, target main and
use Conventional Commit prefixes. Record user-facing changes in a
[change fragment](changes/README.md) `changes/<Issue>.md`, not in CHANGELOG.md.

For documentation follow the [documentation short path](docs/ci-scope.md#documentation-short-path).
For product changes follow [runtime development](runtime/README.md),
[repository guidance](AGENTS.md) and [CI scope](docs/ci-scope.md).
The native contract lives in [runtime/REFERENCE.md](runtime/REFERENCE.md).

Current-head verification precedes an authorized merge. Completion requires the
confirmed merge and associated Issue closures. Publication needs separate explicit
release intent and follows the [native release procedure](runtime/distribution/README.md).
