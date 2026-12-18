# Changelog

Entries describe their named versions. Historical commands, packaging and runner
choices are not current instructions; see the [native reference](runtime/REFERENCE.md)
and [release procedure](runtime/distribution/README.md). New entries are written as
[change fragments](changes/README.md) and merged here when a version is released.

# Unreleased

# 2.29.0

- Make the shared Git hook findings of `setup` and `doctor` agree in the cases the 2.28.0 hook-evidence change left to a generic diagnostic, and make the owner they name deterministic. `setup --hook-purpose guard` in a linked worktree that would borrow a guard whose shared hook file or guard block is gone, while the owner's record still names it, now returns the finding `doctor` reports there for either hook (it already did for a damaged `pre-push` hook, but answered `ownership_conflict` for a damaged `pre-commit` hook while `pre-push` still carried the guard block). `setup` in the worktree that owns the guard now reports a recorded hook that is not valid UTF-8, or that no longer holds its recorded block exactly once, with the same finding and remedy as `doctor`. When several legacy sibling records name the same shared hook, the owner reported is now the worktree with the first checkout path (then the first receipt file name) instead of the first one in `git worktree list` order, which Git does not guarantee. The guard check of `doctor` in a worktree without a guard receipt of its own also enumerates the sibling worktrees once instead of once per hook. The ownership proof and the JSON fields are unchanged, and no diagnostic code is added. (#1056)
- **Compatibility changes.**
  - `setup --hook-purpose guard` in a linked worktree that would borrow a guard whose shared hook file or guard block is missing now exits `1` with an `evidence_rejected` diagnostic (operation `git_guard`) naming the stage, the hook path and the owner worktree, as `doctor` reports it for either hook, and writes nothing. A damaged `pre-commit` hook used to give `ownership_conflict` (exit `3`) there while `pre-push` still carried the guard block; with both hooks damaged, setup used to succeed and install a guard of its own over the hooks the owner's record still names. As the remedy says, repair the hooks in the owner worktree, then rerun setup. Setup and `doctor` still differ where a shared hook carries a guard block that no record proves: `doctor` reports `ownership_conflict`, while setup keeps exiting `1` with `evidence_rejected`, the generic "An unowned SpecGit Git-hook marker already exists." text when that hook is `pre-commit`, otherwise the finding for the first hook that fails the owner's record.
  - `setup` in the worktree that owns the guard now returns that `evidence_rejected` finding, instead of the generic "The existing Git hook is not UTF-8 and was preserved." or "An owned SpecGit Git-hook block was edited, removed, or duplicated." text with the Issue-selection remedy, for a recorded hook that is not valid UTF-8 or no longer holds its block exactly once. The code stays `evidence_rejected` and nothing is written. `guard --install` refreshing the guard its own record names returns the same finding there. `guard --uninstall` keeps its existing text.
- Make `specgit migrate` and `setup --claim-root` share one size limit for the migration backup. The claim reads a backup of at most 48 MiB, but `migrate` wrote one of any size: 32 MiB of retired assets are about 42.7 MiB once base64 encoded, so a project whose entries have extremely long paths could get a backup that `migrate` wrote and the claim then refused. The limit now lives once, in the module that defines the backup format, and `migrate` encodes the backup before it takes the asset lock or writes anything; a preview or apply whose backup would exceed it fails with `input_limit` (exit `2`), names the size and the limit, still lists the inventory in its evidence, and leaves no lock file, backup, transaction or retirement behind. No backup format, version, command, flag or JSON field changes, and no backup written by an earlier version is affected (real backups are far below the limit). See [receipt root claim](runtime/REFERENCE.md#receipt-root-claim). (#1057)
- **Compatibility changes.**
  - `migrate` (preview and `--apply`) now fails with `input_limit` for a project whose backup would be larger than 48 MiB; it used to preview and apply it and leave a backup that `setup --claim-root` refused. The size refusal comes first: a preview that is also blocked now fails with `input_limit` (exit `2`) instead of `preview_blocked` (exit `3`), and an apply fails with it before its digest is compared; the blocking diagnostic still follows `input_limit`. Retired assets of ordinary size and path length are unaffected.

# 2.28.0

- Make `setup --claim-root` recognize a `specgit migrate` backup through the same definition `migrate` writes it with (the `migration/` directory, the file name, version 2 and the `version`, `root`, `git_dir`, `preview_sha256` and `entries` fields now live in one module both use), and cover it with a contract test that migrates a v1 project with forge evidence, copies the repository and claims the copy, so a change to the backup format that the claim would no longer recognize now fails a test instead of silently turning into a refusal. The claim now also requires the backup's `git_dir` and each of its `entries` to have the `path`, `sha256`, `base64` and `readonly` fields `migrate` writes (it used to accept any list and ignore `git_dir`; every backup `migrate` has written has all of them), and a new backup lists its keys in field order (`version`, `root`, `git_dir`, `preview_sha256`, `entries`; `path`, `sha256`, `base64`, `readonly` in each entry) instead of alphabetical order, which no reader depends on. No command, flag, JSON output field or diagnostic changes. See [receipt root claim](runtime/REFERENCE.md#receipt-root-claim). (#1012)
- **Compatibility changes.**
  - `setup --claim-root` now refuses with `ownership_conflict` (exit `3`) a file in `migration/` that names the recorded root but lacks `git_dir`, whose `entries` holds anything other than JSON objects with the `path`, `sha256`, `base64` and `readonly` fields `migrate` writes (a positional list, a string or an entry missing a field, for example), whose fields have types `migrate` does not write, or that nests deeper than a backup does; it used to keep such a file as a backup. No backup written by `migrate` is affected; to claim a state directory holding such a hand-made file, move it out of `migration/` and preview again.
- Make `setup --claim-root` hold a kept migration backup as a read dependency by its length, permissions and SHA-256 instead of two copies of its bytes, and bound what it reads under the project lock. A backup can be up to 48 MiB, and the claim used to keep its bytes twice in memory and read every backup again, in full, before each record it rewrote (up to 100), so 45 MiB backups with 30 records meant about 1.3 GiB of reads under the lock. Under the lock it now reads each backup in full three times, once to re-plan the claim, once before the first write and once after the last, and between writes compares only the length, timestamps and file identity (judging any difference by content), so memory stays flat and the reads no longer grow with the number of records. The dependency is as strict as before: a backup edited, replaced with other bytes, made read-only or deleted before or during the writes still fails the claim with `concurrent_edit`, and a change found after the last write rolls the claim back; a file rewritten with the same bytes and permissions is still not a change. The kept backups may now total at most 128 MiB (a single backup is still limited to 48 MiB); above that the claim, its `--dry-run` preview included, is refused with `ownership_conflict` and writes nothing, and the diagnostic states the count, the total and the remedy (save a copy elsewhere, move the older backups out of `migration/`, preview again). See [receipt root claim](runtime/REFERENCE.md#receipt-root-claim). (#1013)
- **Compatibility changes.**
  - `setup --claim-root` now refuses with `ownership_conflict` (exit `3`) a state directory whose recognized migration backups total more than 128 MiB, which it used to claim without a bound. The preview of a claim that stays within the limit is unchanged, and no command, flag, JSON field or other diagnostic changes.
- Make the native `source-tests` CI phase report where it is stuck. Each Rust test executable now runs inside a 23-minute phase budget (below the CI step limit) with its output written straight to its log; a suite that exceeds the budget fails with its name, elapsed time and output tail, and later suites are not run. A timed-out or runaway suite is stopped together with every process it started (and processes left behind by a finished suite are reaped), and each suite log is capped at 128 MiB, the combined size of the former 64 MiB stdout and stderr limits; a suite that writes more is stopped and fails with its name. The console shows one line when each suite starts and ends, and a per-suite timing summary, slowest first. Test content, exit codes on success, the one-log-per-suite layout and phase receipts are unchanged; a suite's stdout and stderr now appear in its log in the order they were written instead of stdout first. (#1049)
- Make `setup --claim-root`, `setup` (when it borrows a guard) and `doctor` judge the shared Git hook evidence with one implementation, so the same damaged hook gets the same finding from each entry. The order is fixed: a missing hook file, valid UTF-8, the supported shell shebang, the owner's execute bit, then the recorded managed block exactly once. Every failure is an `evidence_rejected` diagnostic (operation `git_guard`) whose message names the stage and the hook path and whose remedy names the worktree that owns the guard and the hook path; the unsupported-shebang message used by the guard refresh and install now also carries the stage and path; installing over the user's own hook now gets a remedy that names no owner and does not ask to rewrite that hook's first line (it used to get the generic Issue-selection remedy). `doctor` in a linked worktree that borrows another worktree's guard now also reports a shared hook whose file or guard block is gone while a sibling's record still names it, as the owner worktree's `doctor` does. The ownership proof is unchanged and no check is relaxed: a hook that still carries a guard block the owner's record does not match stays `ownership_conflict`, and `doctor` still writes nothing. (#1047)
- **Compatibility changes.**
  - `setup --claim-root` now refuses a recorded Git hook that is missing, is not valid UTF-8, has an unsupported shebang, lacks the owner's execute bit, or no longer holds its recorded block with `evidence_rejected` (exit `1`); it used to report `ownership_conflict` (exit `3`) for all of them. A guard receipt whose recorded block has an invalid format stays `ownership_conflict` (exit `3`) and is now checked for both hooks before either hook file is judged. Scripts that match on that code or on exit `3` for these hook defects must accept `evidence_rejected` and exit `1`. Mode differences other than the owner's execute bit stay `ownership_conflict`.
  - When a hook has several defects, the claim now reports the shebang, then the owner's execute bit, then the block (it used to report a missing block first, then the execute bit, then the shebang). The message and remedy text of these findings changed: the remedy names the checkout and the hook path and recommends `chmod u+x` (it said `chmod +x` for a hook without any execute bit).
  - `setup --hook-purpose guard` in a linked worktree that would borrow a bad shared hook now returns the same finding `doctor` reports (the shebang, execute-bit or block message) instead of the generic "The borrowed guard is changed or incomplete." or "The borrowed guard is not executable." text; the code stays `evidence_rejected`.
  - `doctor` in a borrowing linked worktree can newly report an `unknown` guard check with an `evidence_rejected` diagnostic when the shared hook file or its guard block is missing while the owner worktree's record still names it. The same hook already produced this report in the owner worktree. Because the guard check is then `unknown`, `doctor` there exits `1` and `doctor --fix` applies no repair until the owner restores the hook. This also applies to sibling worktrees that share the hooks without selecting the guard. Output is unchanged while the shared hook is intact.
  - The owner worktree's remedy for a bad hook now always names the worktree and the hook path, and a hook file that does not exist is reported as "does not exist" instead of "has no shell shebang". `setup` in the worktree that owns the guard still adds a missing owner execute bit itself and reports only the missing-file and shebang findings as `doctor` does; a recorded hook there that is not valid UTF-8 or no longer holds its block exactly once keeps the earlier generic text.
- Give the native CI headroom on slow macOS runners: the `source-tests` step limit rises from 15 to 25 minutes, the installed-executable `profile` step limit from 15 to 20 minutes and the Rust job limit from 45 to 60 minutes, and the non-Windows deadline in `runtime/scripts/profile-tests.mjs` moves from 15 to 18 minutes so it stays below its step limit and the profile evidence is still written before the runner cancels the step. A test enumeration that fails after that deadline is now recorded as a failed suite instead of aborting the profile. The limits apply to every CI platform; no test, assertion or skip rule changes, and Windows keeps its 90-minute deadline. (#1046)

# 2.27.2

- Make `doctor` in a linked worktree that borrows another worktree's Git guard also validate the shebang of the shared hooks. The borrowing worktree has no receipt of its own, so after the owning sibling worktree's record proved the hook it checked only the owner's execute bit; a shared hook whose first line is not a supported shell shebang (a missing shebang, `python3`, `node`, or one of the shebang forms the guard cannot wrap) was reported as healthy there while the owner worktree's `doctor` rejected it. `doctor` now applies the same shebang validation as the owner worktree, before the execute-bit check and in the same order, and reports the same `unknown` guard check with the same `evidence_rejected` diagnostic and message; its remedy additionally names the owner worktree, where the hook is repaired. Once the owner repairs the hook, the borrower's `doctor` returns to its previous output. The ownership proof is unchanged and still comes first (an unproved hook still reports `ownership_conflict`), `doctor` still writes nothing, and no command, flag, JSON field or diagnostic code changes. (#1036)
- **Compatibility changes.**
  - `doctor` in a borrowing linked worktree can newly report an `unknown` guard check with an `evidence_rejected` diagnostic when the shared hook's shebang is not supported. The same hook already produced this report in the owner worktree. Output is unchanged while the shared hook's shebang is supported and runnable, and in worktrees that borrow no guard.
  - Because the guard check is then `unknown`, `doctor` in that borrowing worktree now exits non-zero (`1`, was `0`), and `doctor --fix` there applies no repair (including its own setup and guidance assets) until the owner repairs the hook, as already happens in the owner worktree.
  - `setup --hook-purpose guard` in a linked worktree now judges the shebang of the guard it would borrow with the same validation, so it refuses (with the existing `evidence_rejected` "changed or incomplete" diagnostic) a shared hook whose first line only resembled a supported shell, such as `#!/bin/dash`, `#!/usr/bin/fish` or `#!/bin/sh -- x`, which it used to borrow although `doctor` there would then reject it.
- Document the recovery for `setup --claim-root` when a `watch`, a refreshing `inbox` or an `inbox --ack` is still writing a kept subscription state of the recorded root (`concurrent_edit`: stop it and preview again) and when a killed `watch` or `inbox` left a temporary state file naming that root (`ownership_conflict`: delete the named file by hand and preview again). No behavior changes. (#1040)

# 2.27.1

- Make `doctor` in a linked worktree that borrows another worktree's Git guard check the shared hooks for the owner's execute bit. The borrowing worktree has no receipt of its own, so `doctor` returned no guard problem even when Git skips the shared hook in that worktree (a hook with no owner execute bit, such as `0644`, `0654` or `0645`) and the guard did not run. `doctor` now resolves the owning sibling worktree's record for the hook, applies the same runnable check as in the owner worktree, and reports the same `unknown` guard check with the same `evidence_rejected` diagnostic; its remedy additionally names the owner worktree, where `specgit setup --hook-purpose guard` repairs the hook (or `chmod u+x` / `specgit guard --install` for a guard installed with `guard --install`). Once the owner repairs the hook, the borrower's `doctor` returns to its previous output. `doctor` still writes nothing, and no ownership proof is relaxed. Owner, shared custody and rollback behavior, commands, flags, JSON fields and diagnostic codes are unchanged. (#1028)
- **Compatibility changes.**
  - `doctor` in a borrowing linked worktree can newly report an `unknown` guard check with an `error` diagnostic when the shared hook lacks the owner's execute bit. The same hook already produced this report in the owner worktree. Output is unchanged while the hooks are runnable and in worktrees that borrow no guard.
  - Because the guard check is then `unknown`, `doctor` in that borrowing worktree now exits non-zero (`1`, for `evidence_rejected`), and `doctor --fix` there applies no repair (including its own setup and guidance assets) until the owner repairs the hook, as already happens in the owner worktree.
- Let `specgit setup --claim-root` keep the `specgit watch` subscription state of the recorded root instead of refusing the whole claim. A checkout that ran `watch` holds `subscriptions/<key>/state.json` whose identity names its worktree, so after the repository was copied or renamed the claim treated it as unrecognized state naming the recorded root, and the only way out was deleting the file by hand. It is now recognized when the directory name is the 64-digit key of the identity it records, the file is a regular version 2 state that `watch` itself would read, and its worktree is the recorded or the current root; it is kept byte for byte, never rewritten or deleted, and the subscription itself is unchanged. A kept state still counts toward the 128 subscriptions of the state directory, so a new `watch` subscription fails with `output_limit` once they are taken; delete its `subscriptions/<key>` directory by hand when it is no longer needed. The preview lists each kept state in the new `retained_subscriptions` array and binds its exact bytes to `preview_sha256` and to the pre-write recheck, so a state added or changed afterwards fails the claim with `concurrent_edit`; rolling the claim back leaves it alone. A damaged or edited state, a misnamed or nested one, a symbolic link, a non-regular file, and any other unrecognized file that names the recorded root are still refused with `ownership_conflict` and no write. No command, flag or diagnostic code changes; `evidence` gains `retained_subscriptions`, which makes the preview digest of a claim differ from earlier versions. (#1026)
- Make `specgit setup --forget-missing --dry-run` explain a refusal caused by an older receipt. A receipt older than version 4 records no per-host purposes; they are derived from each host's hook events. When abandoning other records would leave a host registered with only `PreToolUse` or `Stop` guard hooks, or observe hooks (no session context hook), the receipt that would remain is not a valid version 4 receipt. The preview and apply used to refuse with the generic "not a valid project receipt" message; the same `ownership_conflict` refusal, with no write, now names each such host, its settings file and the kept purposes, and says to remove that host's SpecGit hook entries by hand (so it is abandoned in the same request) or to leave the receipt as it is. Receipts of version 4 and newer, and older receipts that can be forgotten, keep their behavior and preview summary. No command, flag, JSON field or diagnostic code changes. (#1032)

# 2.27.0

- Add an explicit, previewed way to abandon receipt records whose managed assets are provably gone. `specgit setup --forget-missing --dry-run` previews, `specgit setup --forget-missing --expect <preview_sha256>` applies exactly that preview as one native transaction, and the generic `specgit setup --rollback <transaction>` undoes it. Only three kinds of record can be forgotten, and only when this root owns the receipt: a host registration (hooks and read-only permission rules) whose settings file is missing or holds none of them, the setup Git guard receipt when both hooks are missing or hold no SpecGit guard content at the effective hooks path, and Claude's `CLAUDE.md` registration when the file is missing and the shared `AGENTS.md` block is recorded. Anything edited, partly present, unreadable, a symbolic link or not valid refuses with zero writes, listing every finding. It writes only the ownership records, never a project file, removes the matching `context` and `guard` purposes so a later `init`, `setup` or `doctor` does not install them again, and applies the claim's preview, locks, native transaction and doctor rollback. See [forget missing](runtime/REFERENCE.md#forget-missing).
- **Compatibility changes.**
  - `setup` gains the optional `--forget-missing`; `--expect` now needs `--claim-root` or `--forget-missing`. `--forget-missing` conflicts with the agent, hook, permission, uninstall, rollback and claim selectors. Default `init`, `setup`, `doctor` and `remove`, and `--claim-root` without the new flag, are unchanged.
  - A receipt for another root still reports `ownership_conflict`; `--forget-missing` does not combine with `--claim-root`.
- Let `specgit setup --hook-purpose guard` repair a recorded Git guard hook that lacks the owner's execute bit in one step. Setup now adds the owner's execute bit to an already recorded hook that only its group or other users may execute (`0654`, `0645` and `0655` become `0754`, `0745` and `0755`; a hook with no execute bit still becomes `0755`) and records the new mode in the same transaction. Because a mode change alone left the receipt bytes unchanged, the ownership proof kept pairing with the transaction that recorded the old mode and `doctor` and setup reported `ownership_conflict`; setup now moves the setup guard receipt to a new generation derived from the previous one and the mode change, so the proof follows the new record. This replaces the 2.26.2 rule that an already recorded hook keeps its mode, and it also fixes a recorded hook without any execute bit (for example `0644`), which setup already made `0755` but whose ownership proof did not follow. It works in a single worktree, with linked worktrees, and for guards retained in shared custody, a repeated setup writes nothing, and `setup --rollback` restores the earlier mode and record together. Setup never relaxes the proof: any other difference between the record and the file, including a hand-made `chmod u+x` on a hook recorded without the owner's bit, is still refused with `ownership_conflict` and no write, and a chmod between planning and writing fails with `concurrent_edit`. An installation that an earlier setup already moved from a recorded `0644` to `0755` still reports `ownership_conflict` naming both modes: put the hook back at its recorded mode, then run the same setup. The repair advice is now one step: put the hook back at its recorded mode (for example undo an earlier `chmod u+x` with `chmod u-x`), then run `specgit setup --hook-purpose guard` in the worktree that owns the guard (once the guard is in shared custody, in any worktree that uses it); the detour through `--remove-hook-purpose guard`, which moved the record into shared custody while other worktrees used it, and the advice to remove other worktrees first are gone. For a guard installed with `guard --install`, `chmod u+x` on the hook or `guard --install` is enough. No command, flag, JSON field or diagnostic code changes, and `doctor` still changes nothing.

# 2.26.2

- Treat a Git guard hook as runnable only when its owner has the execute bit. Git checks execute permission for the user who runs it, and for the hook's owner only the owner's bit counts, so Git run by the owner skips a hook that only its group or other users may execute (for example `0654` or `0645`), so the guard did not run while `doctor` still judged the hook ready. On Unix, `doctor` now reports such a recorded hook as an `unknown` guard check with an `error` diagnostic that names the hook and says Git run by the file owner will skip it (a hook with no execute bit gets the same check); before, a hook whose recorded mode matched the file was reported healthy. `0744`, `0755` and `0775` stay runnable. A linked worktree borrowing a guard owner's hooks and `setup --claim-root` refuse a hook without the owner's execute bit with the same explanation. When setup or `guard --install` records a hook that it has not recorded before and that only its group or other users may execute, it adds the owner's execute bit alone (`0654` becomes `0754`); a hook with no execute bit still becomes `0755`, and an already recorded hook that only its group or other users may execute keeps its mode, so the record and the file stay equal. The explicit shared CLI executable check, non-Unix platforms and the `--claim-root` rules for recording a gained execute bit (#1016) are unchanged. (#1020)
- **Compatibility changes.**
  - A hook that only its group or other users may execute was judged ready and is now reported as needing a fix, so `doctor` can newly report an error for a project that was healthy before. Nothing is changed for you. Repair by cause: if the hook was changed after SpecGit recorded it (the record holds the owner's execute bit), restore the recorded mode on the named hook, for example `chmod u+x` when only the owner's execute bit was removed. If the record itself lacks the owner's execute bit (an installation left by an earlier version, so `chmod u+x` alone ends in `ownership_conflict` because the record no longer equals the file), keep the file at its recorded mode (undo an earlier `chmod u+x` with `chmod u-x`), run `specgit setup --remove-hook-purpose guard`, then `chmod u+x` on each named hook, then `specgit setup --hook-purpose guard`; for a guard installed with `specgit guard --install`, run `specgit guard --uninstall`, `chmod u+x`, then `specgit guard --install`. While another worktree of the repository still uses the shared guard hooks (SpecGit is initialized there or the guard is set up there), setup keeps those hooks and their record, so remove those worktrees before the setup steps.
  - No command, flag, JSON field or diagnostic code changes.

# 2.26.1

- Let `specgit setup --claim-root` accept a Git hook that the transaction history recorded without an execute bit but that is executable now, instead of leaving the copied repository in a dead end (a non-executable hook was refused with `chmod +x`, and the executable one was refused because its recorded `0644` differed from the observed `0755`). The preview lists the change in a new `permission_changes` array (`path`, `journal`, `recorded`, `observed`, `change: "record_executable"`), `preview_sha256` covers it, and `--expect` confirms exactly that change; the apply re-records the observed mode for that hook in the same native transaction (the journal entry the claim already re-anchors), so `doctor`, `init` and `setup` no longer conflict on the same difference, and `--claim-root --rollback` restores the earlier record. It applies on Unix, to setup guard hooks only, and only when the single difference is the execute bit, which must include the owner's (a group- or other-only execute bit is refused, as Git run by the owner skips such a hook): the read-only state, group and other write, setuid, setgid, sticky and every other mode bit must equal the record. A lost execute bit and any other permission difference still fail with `ownership_conflict` and no write. The claim never changes file permissions, the preview writes nothing, and `refresh`, `doctor`, `remove` and every other command keep their permission checks. (#1016)

# 2.26.0

- Add an explicit, previewed claim for a project integration whose receipt records another root, such as a repository copied together with its `.git` to a new directory. `specgit setup --claim-root --dry-run` verifies and previews; `specgit setup --claim-root --expect <preview_sha256>` applies exactly that preview as one native transaction; `specgit setup --claim-root --rollback <transaction>` restores the previous records. The claim first proves the rest of the receipt against the disk (managed Skill digests, recorded guidance blocks, host hook and read-only permission registrations, Git guard hooks at the hooks path Git now uses, and the ownership history in the transaction journals) and refuses without writing on any difference (including a recorded Git hook without its execute bit on Unix or without a supported shell shebang, a guard receipt that does not list exactly the pre-commit and pre-push hooks or coexists with the other guard receipt, a non-empty `AGENTS.override.md` that hides the shared Codex guidance, a setup guard receipt whose digest no recorded transaction wrote, and Git guard hooks that carry a SpecGit marker without any guard receipt), a pending transaction, a linked worktree, shared guard custody, or unrecognized state that still names the recorded root. It rewrites only the private receipt, the Git guard receipts and the proof-bearing transaction journals, so edits outside managed blocks, other hooks and unrelated directories are untouched. The inspected Skills, guidance files, `AGENTS.override.md`, host settings and Git hooks are rechecked before the writes; an edit made in between fails the claim with `concurrent_edit`, and after the writes the claim runs the same health planners as `doctor` and rolls itself back, naming the failing check, if any of them returns an error. `init`, `setup` and `doctor` still refuse a receipt of another root by default; the `ownership_conflict` diagnostic now names both the recorded and the current root (in English and, for `init --language zh`, in Chinese) and the exact next commands. `same_root` equality is unchanged and no ownership is inferred from path suffixes. (#999)
- Let `specgit setup --claim-root` keep a `specgit migrate` backup instead of refusing the whole claim. `migration/<preview_sha256>.json` in the private state directory records the root `migrate` ran in, so the claim treated it as unrecognized state naming the recorded root. It is now recognized when its name is the 64-digit `preview_sha256` it records, it is a version 2 backup whose `root` is the recorded or the current root and whose `entries` is a list, and it is within 48 MiB; it is kept byte for byte, never rewritten, and still describes the previous root for manual recovery only. The preview lists each kept backup in `retained_migration_backups` and binds its exact bytes to `preview_sha256` and to the pre-write recheck, so a backup added or changed afterwards fails the claim with `concurrent_edit`. A migration file that names the recorded root but has a different digest or root, damaged content, another name or location is still refused with `ownership_conflict` and no write. `migrate` and its backup format are unchanged. (#1010)
- **Compatibility changes.**
  - `setup` gains `--claim-root` and `--expect`; no existing flag, input or output changes. `--claim-root` conflicts with the agent, hook, permission and uninstall selectors, and `--expect` needs `--claim-root` and conflicts with `--dry-run` and `--rollback`.
  - The message of the root-mismatch `ownership_conflict` is no longer a fixed sentence: it embeds the two roots as JSON strings.
  - A claim transaction must be undone with `setup --claim-root --rollback <transaction>`; the generic `setup --rollback` refuses it because the restored receipt belongs to another root. A claim cannot be rolled back (`rollback_conflict`, no write) once any later transaction in the claimed root still proves ownership (committed, or rolled back while retaining entries); roll those back first, newest first.

# 2.25.3

- Stop reporting `ownership_conflict` for managed project assets that Git rewrote with other mode bits. Git records only the executable bit, so a checkout or pull turned files that SpecGit had created as owner-only (0600) into 0644 and the next `init`, `setup`, `doctor` or `remove` asked for manual alignment, again and again, although the content was unchanged. For an asset Git tracks, permissions are now compared only on what Git can express: the executable bit and the read-only state, and the observed mode may not gain other-write or change its setuid, setgid or sticky bits (a file rewritten as 0644 or 0664 is accepted, one made world-writable is not). A file Git does not track, a tracking lookup that fails, and private state (receipts, journals, locks, selection) are still compared bit for bit, and content digests, ownership proof, the re-check after locking, atomic replacement and transaction recovery are unchanged. (#1004)
- **Compatibility changes.**
  - Newly created guidance, Skill, declaration and host hook or settings files are no longer owner-only (0600). They get the mode an ordinary new file gets under the process umask (usually 0644), and the transaction journal records that mode. Private state files stay 0600. Existing files are never chmod'ed, and journals written by earlier versions stay readable: a recorded 0600 still matches an observed 0600 and, for a tracked file, 0644.
  - A deleted managed asset is recreated even when the umask changed since it was recorded, as long as the recorded mode is an ordinary writable, non-executable file mode (owner read-write, nothing beyond 0666).
  - Permission drift on a file Git tracks, limited to bits other than the executable bit, read-only state, other-write and the setuid, setgid and sticky bits, no longer blocks `init`, `setup`, `doctor` or `remove`. Rollback of a transaction still checks the exact recorded mode.

# 2.25.2

- Ignore a Git worktree registry entry that has no `gitdir` marker when checking whether the shared CLI lives inside a linked checkout. Such an entry names no checkout and Git itself ignores it; only private SpecGit state can remain there, and it is preserved. Previously every command that validates the shared executable (`init`, `setup`, hook checks) failed with "Git worktree metadata cannot be read." A stray file in the registry, or a link that does not resolve to a directory (dangling, looping or through a file), is ignored the same way. A `gitdir` marker that exists but is empty or unreadable is still rejected. (#1000)

# 2.25.1

- Resolve a relative `--config-file` (`init`, `migrate`) and `--body-file` (`issue`, `pr`) against the working directory (`--cwd`, or the invocation directory), dropping `.` and folding `..` lexically; this also applies to absolute paths, and a `..` that would step back out of a symbolic link, a regular file or a missing directory is not folded, so the path is still rejected as `unsafe_path`. Before, `specgit init --config-file .specgit.yaml` failed with an `unsafe_path` diagnostic that did not name the path, while the same command with an absolute path succeeded ([#954](https://github.com/LeXwDeX/SpecGit/issues/954)). The `unsafe_path` diagnostic for a non-absolute or traversing asset path now includes the rejected path; for a selected input file its remedy points at the path instead of an asset transaction, and a missing input file is named.

# 2.25.0

- Replace the YAML library. `serde_yaml_ng` and its `unsafe-libyaml` dependency (RUSTSEC-2024-0449, unmaintained, no fix available) are removed in favor of `serde-saphyr`, so `cargo audit` no longer reports that warning and `unsafe-libyaml` is not in the dependency tree. The library reads untrusted input: `.specgit.yaml`, issue template front matter and remote CI configuration. All parsing and serialization now go through one small pure module, `yaml`, whose options are set explicitly instead of relying on library defaults: booleans are strict (`yes`, `no`, `on` and `off` are still not booleans), duplicate keys are errors, `<<` is an ordinary key, and null spellings such as `~` read into text fields as that text. Untyped values use `serde_json::Value`. No command, JSON output or schema changes.
- Close resource-exhaustion paths of the previous parser. Measured on adversarial samples, quadratic alias expansion used about 1.18 GB of memory, 100,000 nested flow collections took more than 13 seconds, and a 100 MB scalar was accepted. The new parser has explicit limits on input size, events, nodes, aliases and their replay, anchors, nesting depth, total scalar bytes, merge keys and documents (one per file), and rejects the same samples in milliseconds with an invalid-input error. Ordinary CI files with anchors, `<<: *defaults`, `!reference` and several includes stay within these limits.
- Keep a `.specgit.yaml` that an earlier `init` wrote byte for byte while its declaration is unchanged. `init` re-serializes the declaration, and the new serializer writes different but equivalent text, so `init` now compares the parsed existing file with the final declaration and keeps the original bytes only when the init ownership journal proves those exact bytes and the content is equal; it writes the new format when the content really changes. A hand-written declaration that no init journal records is rewritten and recorded as before, which keeps `remove` able to prove ownership of it. `setup`, `refresh` and `doctor` never wrote this file.
- **Compatibility changes.**
  - Newly generated `.specgit.yaml` files (`init`, `migrate`, and `init` when the declaration changes) use a different quoting style: plain text stays unquoted, strings that could read as another type (`off`, `yes`, `null`, numeric literals) are always double-quoted, and long or multi-line text uses block scalars. Values read back unchanged.
  - As before, explicit null for a collection or section is not accepted: `tags: ~` and `validation: ~` (and likewise `agent: ~` or a `null` notify list) are rejected. Omit the field or write `[]` or `{}`. An empty value after the key still works for sections that take defaults, and `~`, `null` or an empty value still reads as absent for optional text fields such as `remote`.
  - Duplicate keys are rejected at every level, including inside values that SpecGit otherwise ignores, such as CI include `rules` or unrelated jobs in a GitLab pipeline. A pipeline that relied on the old tolerance is now reported as a malformed response during `migrate` remote scanning.
  - A sequence or mapping used as a mapping key is rejected (a bare `~` key reads as the text `~`), and an explicit tag such as `!!int` on a value that SpecGit reads into a text field is rejected. Unknown tags such as `!reference` inside ignored CI values stay accepted.
  - A file that exceeds the new limits is an invalid input. A file with more than one YAML document stays invalid, as before.
- For library callers, `config::Declaration` now derives `PartialEq` and `Eq` and gains `bytes_over`, which returns the existing bytes when the parsed content is equal.

# 2.24.1

- Update locked dependencies to clear the failing native dependency audit. `serde_json` moves from 1.0.154 to 1.0.157, which fixes RUSTSEC-2026-0650 (stack overflow when parsing untrusted input), RUSTSEC-2026-0649 (`RawValue` deserialized from a map skipped JSON validation) and RUSTSEC-2026-0659 (non-UTF-8 error message for a `bool` map key). `serde`, `serde_core` and `serde_derive` move to 1.0.230, `pin-project-lite` to 0.2.19 and `rustix` to 1.1.6, replacing yanked or unsound versions. Windows-only consumers of `windows-sys` (`anstyle-query`, `anstyle-wincon`, `errno`, `rustix`, `tempfile`, `zip`) now resolve to 0.60.2 within their declared ranges. Apart from the version bump, only `runtime/Cargo.lock` changes; no command, input, output or behavior changes. `unsafe-libyaml` (RUSTSEC-2024-0449, unmaintained, reached through `serde_yaml_ng`) remains as a reported warning, not a vulnerability.

# 2.24.0

- Stop injecting rules at session start. The host `context` hook's `SessionStart` no longer adds standing rules (Issue binding, trailers, label mode, branch and selected Issues) to every session and no longer asks the Agent to read the project Skill; hosts discover the Skill themselves and load the `AGENTS.md` entry. **Behavior change:** `SessionStart` and `PreToolUse` now emit context only when there is something to recover, namely an uncertain native write or pending unverified event receipts, and emit nothing otherwise. Recovery hints, per-session de-duplication and the `PreToolUse` behavior are unchanged. Recorded hook configuration needs no change, because the hook command and its registrations are the same.

- Make hooks optional at initialization. `init` no longer installs the native Git guard on a new project and installs no hooks of any kind; its dry-run lists no hook paths. Add the guard explicitly with `setup --hook-purpose guard` (or `guard --install`); host `context` hooks were already opt-in. **Behavior change:** a new project's commits are no longer bound to an Issue until the guard is added. A recorded installation keeps its purposes, so projects that already have the guard keep it, and `doctor` reports guard `not_selected` (info, no `agent_guidance` task, health unaffected) for a project that never selected the guard, including a new project, and `not_installed` (health `attention`) only when setup recorded the guard but the effective hooks lack it. **Behavior change:** a project whose guard was explicitly removed now reports `not_selected` instead of `not_installed`. The `setup` interface is unchanged. Library callers: `guard::default_eligible` is removed and `setup::project::initialization_changes` loses its `default_guard` argument.

# 2.23.0

- Observe unresolved review threads of an open pull or merge request as a platform-neutral fact, so an Agent no longer overlooks a reviewer (a person or a bot) that comments without issuing a review decision. `evidence.review` (`unresolved`, `total`; absent when unknown) counts resolvable threads that another account started: GitLab reads the merge request discussions, and GitHub, whose REST API shows no resolution state, reads one new fixed read-only GraphQL `reviewThreads` query. `watch` and `inbox` report the new attention event `review_feedback` for the lifecycle goal only, ranked after `identity_changed`, `cancelled` and `failed` and before every other state, with the new typed action `address_review`; the checks goal keeps waiting for checks (use `--goal checks` to wait for CI), so threads that a review bot leaves unresolved cannot make it return early, and the counts stay in `evidence.review` and the event reason. A failed, partial or contradictory read is unknown: the evidence is absent, no diagnostic is added and the event reason carries `native_review_threads_unknown`. The count never enters completion or merge eligibility, and SpecGit still resolves, answers and merges nothing. Both reads are repeated at readback, so a thread list that changes during one observation reports `concurrent_edit`. Compatibility: `pr --status` evidence gains the optional `review` field and each observation of an open request makes one more read (one GraphQL query on GitHub, one discussions list on GitLab, more for long lists); a stored watch state that holds a `review_feedback` event or `address_review` action is rejected as a malformed subscription by an older CLI, so update the shared CLI first; after the upgrade, an open request's first poll publishes one fresh event because the event revision now includes the review counts. A successful `pr` create, adoption or `--ready` also adds the guidance-only `next_actions` kind `observe_request_lifecycle`, so an Agent that opens a request is pointed at the review observation: for a ready request `command` is the bounded `watch --goal lifecycle` command; for a draft `command` is `null` (a bounded watch on a draft does not return when checks pass) and the `remedy` says to run `pr --ready` first and then spells out that command. (#973)
- Stop review threads from making `watch` misbehave in two ways. First, an acknowledged `review_feedback` event no longer ends a `--goal lifecycle` watch: the Agent acknowledges the event with `inbox --ack`, and a later lifecycle `watch` that observes the same state (same request head and state, thread counts and checks outcome; an unrelated change such as the auto-merge registration does not count, but a failed checks read counts as a changed checks outcome and reports once when it fails and once when it recovers) records it as already acknowledged and keeps polling until the counts, head or checks change, another state is reached or the deadline expires. A first appearance and any changed count, head or checks result is a new unacknowledged event and still returns, and an unacknowledged event is offered as before. The acknowledged state survives the `timed_out` event of a bounded watch, so the next bounded `watch` does not return at once for threads that still nobody resolved; a receipt for a superseded event does not replace it, and a `review_feedback` observation of other counts, head or checks, no unresolved thread or a merged or closed request forgets it (any other observation keeps it, such as a `failed` event while threads stay unresolved), so threads that come back after they were resolved, and a request reopened after a watch saw it closed, report again; `watch --once` and `inbox` keep reporting the `review_feedback` status with no pending event. The acknowledgement is still only a transport receipt, and the `address_review` message now tells the Agent to give it. Second, a flaky review read no longer floods the event outbox: when the thread list fails to read after an earlier successful read of the same open request head, `watch` reuses that last successful count for at most 600 seconds, so the event reason and evidence digest stop flipping between `native_review_threads_unknown` and `native_review_threads_unresolved: N of M` (the action message says the counts come from an earlier read), which used to publish a new event per flip and, once 64 unacknowledged events had piled up, fail every `watch` with `output_limit`. A longer failure reports unknown again, a new head or a settled request forgets the count, nothing is invented without an earlier success, unknown is never zero, and `pr --status` never reuses a count. Compatibility: the watch state file keeps version 2 and gains two optional fields, `known_review` (written by every poll that reads the threads) and `acknowledged_feedback`, and a `review_feedback` event gains an optional `feedback_key`; a state that holds any of them is rejected as a malformed subscription by an older CLI, so update the shared CLI first, and a state written by an older CLI reads unchanged, and a `review_feedback` event it left without the key gets one on the next unchanged observation, together with any acknowledgement it already holds. For library callers, `watch_store::State` and `watch_store::Event` gain these public fields and `Store::publish_next_action` takes a new `Remembered` argument. The read-only evidence rule is unchanged: SpecGit still resolves, answers and merges nothing, and the count never enters completion or merge eligibility. The `auto_merge` unknown that main already shows is not changed. (#975)

# 2.22.0

- Fix four correctness defects found by a full-repository audit, and stop the site hero chips from being covered by the terminal panel. `info/exclude` is parsed as bytes in all three places, so a legal non-UTF-8 user rule outside the managed block no longer fails `init`, `migrate`, `setup` or `remove` with `ownership_conflict` before any asset is written. The Claude hook manifest validates the executable path as UTF-8 and returns `invalid_input` instead of panicking when the shared executable lives under a non-UTF-8 directory, as the Codex and OpenCode paths already did. A retired GitLab router that restores a business document no longer classifies that user document as a SpecGit writer, so a business pipeline that merely mentions `specgit` no longer blocks the migration forever. A Codex entry choice that read `AGENTS.override.md` during planning now records that file as an apply-time dependency, so an override created after planning stops with `concurrent_edit` instead of writing the managed block into the shadowed `AGENTS.md`. The site hero chips get an explicit stacking level so the terminal panel no longer covers them. (#944)
- Let the Claude host use `AGENTS.md` as its guidance entry when the project has no `CLAUDE.md`. `setup` and `init --mirror-claude` now choose the entry from the project, with no new option: an existing root `CLAUDE.md` keeps the managed block as before; otherwise Claude shares the managed `AGENTS.md` block with generic and Codex, creating `AGENTS.md` when it is missing, and no `CLAUDE.md` is created. **Behavior change:** a new `setup --agent claude` no longer creates `CLAUDE.md`. Whether and when Claude Code loads the chosen file depends on its version and settings; the support matrix in `docs/supported-tools.md` holds the details. Recorded entries are kept: an entry on `CLAUDE.md` stays while the file exists, and an entry on `AGENTS.md` stays if a `CLAUDE.md` appears later. The choice is checked again under the project lock, so a `CLAUDE.md` that appears or disappears after planning stops with `concurrent_edit`. A recorded `CLAUDE.md` that was deleted no longer leaves the project at `setup: unknown` with `ownership_conflict` and only a choice between restoring the file and removing the host. `doctor` reports a recoverable `migration_required` diagnostic that names `setup --dry-run`, after it has checked the recorded hooks, settings and executable; `setup` and `init` refresh move Claude to the shared `AGENTS.md` block (new `claude_instructions` setup evidence, no new receipt field or version), after which `doctor` reports `setup` as `current`. The move itself adds, removes or rewrites no Skill, hook or Git guard asset and no byte outside the block; a routine refresh that is due in the same transaction still runs and shows in the preview. A damaged or duplicated `AGENTS.md` block, or a marker block that is neither recorded as owned nor SpecGit's exact stable entry, stays an `ownership_conflict`, and a symbolic-link `CLAUDE.md` is still refused with `unsafe_path`. A 2.21.0 or earlier CLI rejects a receipt that selects Claude without a Claude guidance entry as an `ownership_conflict`; update the shared CLI first. (#940)
- Stop building, testing and publishing Windows packages. GitHub Releases now ship only Linux x64 (glibc) and macOS arm64, and main-push, merge-group, manual and release builds no longer run Windows. The source keeps its Windows compatibility code and the local Windows cross-target lint, without Windows integration testing. Windows users should install WSL themselves and use the Linux x64 package and installation steps inside WSL. (#938)
- Package the `specgit-native` Skill as a host-neutral plugin with self-hosted marketplace entries for Claude Code and Codex, plugin artwork, and CI checks that keep the manifest version and bundled Skill aligned with the release metadata. The plugin remains a thin wrapper with no native binary, hooks or global state; the `specgit` CLI binary is still distributed only through GitHub Releases. (#924)

# 2.21.0

- Search GitLab duplicate candidates by the title summary instead of the whole title. GitLab issue search is full-text and requires every term, so `feat: x` never matched a `fix: x` or `feat(dag): x` Issue with the same summary, and `feat(dag): x` never matched `feat: x`; duplicate Issues stayed hidden. A recognized `type[(scope)][!]: summary` header is now stripped from the open, closed-history and recovery queries, while a title without a recognized header is still searched whole. GitHub query bytes are unchanged. (#907)
- Accept conventional title headers with an optional scope and breaking marker: `type[(scope)][!]: summary`, ending at the first `": "`. The old parser compared everything before that separator with the catalog, so valid titles such as `feat(dag): x`, `feat!: x` and `feat(dag)!: x` were rejected with exit 2 as an unknown type or empty summary; that blocked new Issues in every label mode and kind-mode requests whose default title came from such an Issue. The type must still match the catalog exactly and case-sensitively; a scope must be nonempty after trimming and cannot contain `(`, `)` or `:`; at most one `!` may immediately follow the type or scope. Scope and `!` derive no labels, and the four title diagnostics now separate a missing header, unknown type, invalid scope or breaking marker, and missing summary, with a remedy that names the grammar and every catalog type. GitHub duplicate search strips the whole header and queries the summary, so any title that 2.20.2 accepted produces the same query bytes. (#906)
- Add `setup --readonly-permissions` and `--remove-readonly-permissions` for explicitly named `--agent` hosts. Claude Code is the only supported host and receives a managed `permissions.allow` allowlist in the project `.claude/settings.json`; OpenCode, Codex and generic are reported as declined and keep per-invocation approval because their defaults or experimental approval models do not support a portable read-only allowlist. The 17-rule set is a compile-time security asset, not user configuration, so a receipt or refresh cannot widen write authority: installation appends only missing `Bash(specgit <argv> *)` rules, preserves user rules and order, records an existing same-named rule as preexisting without claiming it, keeps unchanged bytes on refresh, and removes only managed rules plus empty containers this tool created. Missing, duplicated or edited managed rules, a non-object `permissions` value, or a non-array `allow` value or non-string entries fail as `ownership_conflict` (exit 3) without overwriting. `pr --status` stays excluded because a verified merged request writes a local `delivered_request` checkpoint; `watch`, `inbox`, `migrate`, `setup --rollback`, `remove --apply` and every write command are also excluded. `doctor --offline` is not allowlisted in any mode because `--offline` does not conflict with the writing `--fix`, so a prefix rule would authorize repairs. Setup receipts use version 5 exactly while managed read-only permissions are recorded and return to version 4 after the last rule is removed; a receipt above version 5 is an actionable conflict whose downgrade requires removing the permissions with the newer CLI first. The installation catalog gains a ninth capability, `readonly_permissions`, and setup evidence reports requested, installed, preexisting, removal and declined hosts. Hooks and read-only permissions share one settings file and one asset transaction, so install, refresh, removal, uninstall and rollback change them together. The allowlist reduces prompts; it is not a sandbox or an authorization boundary, and file writes do not prove host loading or prompt behavior. (#890)

# 2.20.2

- Keep `watch` and `inbox` within their bounds for requests with many native closing Issues. Each observation read every associated Issue on its own twice (collection and readback), about 206 native reads for 100 Issues, which on a real network exceeded the 90-second `inbox` refresh and left only a `TimedOut` event. The closing read now returns each closing Issue's facts and close reason, so a native closing Issue costs no read of its own (6 reads per GitHub poll regardless of the Issue count); the readback closing read compares those facts, not only the Issue IDs, so a concurrent edit is still detected. Undecodable embedded facts fail the observation; body-reference and selection-only Issues are still read one by one. The GitHub closing query now also requires `Issue.stateReason`; a GitHub Enterprise Server without it reports the closing set as unsupported instead of complete. (#901)

# 2.20.1

- Let `remove` preview and apply in projects set up through the real CLI. `init` and `setup` share one transaction store, so one committed journal can prove assets on both sides and both removal plans recheck it unchanged; the merge of the project-agent plan treated every overlap as shared guidance and failed with `ownership_conflict` (`Unexpected overlapping asset.`) on any project that had run both `init` and `setup`. An overlap that is an unchanged proof on both sides is now kept once; any real write on either side still takes the guidance merge and the disjoint-ownership check. (#887)
- Add a local-only Windows cross-target lint (`cargo clippy --target x86_64-pc-windows-msvc`) to the documented product verification, so Windows-only `cfg`, platform API and type errors are caught before pushing; GitHub Actions is unchanged. (#883)
- Align the repository's Issue/PR writing conventions with the `language: zh` declaration. (#885)

# 2.20.0

- Let `remove` retire the delivery checkpoint of a `closed_unmerged` request, whose selected Issues may still be open. The checkpoint must still be complete, have no pending write, match the recorded project and target, and carry no observation diagnostics; `open` requests stay rejected, `completed` and `merged` still require every selected Issue closed, and `lifecycle.state` reports the observed status. (#863)
- Reject delivery checkpoints recorded on their own target branch: a push of the target has no new commits against itself, so the `Issue: #N` trailer check passed vacuously. `issue` without `--branch` on the delivery target now fails with `invalid_input` (operation `issue_target_branch`) while `--inspect` and `--dry-run` stay read-only, and the pre-commit and pre-push guards reject an existing checkpoint whose recorded branch is the target (`evidence_rejected`, operation `git_guard`). Start the delivery with `issue <spec> --branch <name>`. (#865)
- Reject a `pr` mutation on a checkpoint that already records `delivered_request` (`invalid_input`, operation `pr`) and leave the checkpoint unchanged; `--inspect` and `--dry-run` stay read-only. The remedy points to the updated target branch and `issue <spec> --branch <name>`. Previously an explicit `pr --request` succeeded and left a checkpoint that the Git guard and `remove` both rejected. (#868)
- Let `remove` retire a checkpoint that never recorded a native request, reported as `no_request`, including a requestless checkpoint recorded on the delivery target. A `request_intent` without a started write no longer blocks removal; a pending write, an unresolved Issue-creation intent, a project or target mismatch and a delivered/request mismatch still do. (#868)
- Report an applied `record_delivered_checkpoint` effect when `watch` or a refreshing `inbox` retires a checkpoint after a verified merge; failed records keep `not_applied` or `unknown`. The `doctor` current-checkpoint summary and report schema now include `delivered_request`, and the `--schema` `local_writes` entries for `pr`, `watch` and `inbox` describe observation lease, event and outbox writes, inbox receipts and checkpoint retirement. (#868)
- Give `pr --status` terminal `next_actions` for the states where `watch` advises running it: `reopen_or_choose_followup` for `closed_unmerged` and `verify_issue_closure` for `merged`, both with `command: null`. `inspect_open_issues` is now a complete typed action, `pr --status` reports validate against `report.schema.json`, and human output prints the action `message`. (#868)
- Keep `setup --uninstall` successful when a transaction directory has no `journal.json`. The post-commit prune now skips and retains such a `tx-*` directory, which never wrote an asset or directory claim, instead of turning an uninstall that had already committed into an unknown outcome (`ok:false`, exit code 3, no evidence). I/O errors and corrupt journals still fail, and `setup --rollback <id>` still requires an exact journal. (#872)
- Skip the CI step that retains native-qualification artifacts when `native-resume` never exported the artifact paths, so a failure before the native phases (for example a Windows runner setup failure) is no longer masked by an upload `EPERM` from paths that expanded to `/`. The step keeps `always()`, so failures after the export still upload partial diagnostics. (#874)
- Separate pre-push rejections by cause. Commits with no `Issue:` trailer keep the amend/rebase guidance; commits whose trailers name only Issues outside the checkpoint now list those Issues (up to 20, with the total when there are more) and name the additive selection `specgit issue <ID> <ID>`, because `issue` on the same branch appends to the checkpoint. The remedy also says to correct a mistyped trailer or move stray commits to their own delivery, never to rebind a commit only to pass the guard, and omits the selection command when the checkpoint has an unconfirmed Issue creation or the selection would exceed 100 Issues in one delivery. The rule is unchanged: every new non-merge commit still needs a trailer naming a selected Issue. (#877)
- Describe in the cross-branch `ownership_conflict` remedy how to combine several branches into one delivery: create the combining branch in its own worktree (`git worktree add -b`), run `specgit init --config-file` there, select every Issue with `specgit issue <ID> <ID>...`, then cherry-pick, without deleting or renaming the recorded branch. `REFERENCE.md` and the distributed Skill now state that `issue` on the same branch appends. (#877)
- Update dependencies: zip 9.1.3 and jsonschema 0.60.2, pin a newer `actions/setup-python`, and gate pull-request CI on Linux while main keeps the three-platform matrix. (#832, #833, #834, #867)

### Compatibility

- Whole-project `remove` now also accepts a `closed_unmerged` request, whose selected Issues may stay open, and a checkpoint with no recorded request; the reported `lifecycle.state` is `closed_unmerged` or `no_request`. `no_request` is a local fact with no native observation and uses ownership `local_checkpoint_without_request`. `open` requests and pending writes are still rejected. (#863, #868)
- A delivery checkpoint can no longer be recorded on its target branch. `issue` without `--branch` on the target fails with `invalid_input` (operation `issue_target_branch`; `--inspect` and `--dry-run` stay read-only), and the pre-commit and pre-push guards reject an existing checkpoint recorded there (`evidence_rejected`, operation `git_guard`). Whole-project `remove` retires a requestless checkpoint on the target; alternatively leave it in place and start the delivery with `issue <spec> --branch <name>` in a separate clean worktree. (#865, #868)
- A `pr` mutation on a checkpoint that records `delivered_request` now fails with `invalid_input` (operation `pr`) instead of succeeding and leaving an unusable checkpoint; start the next delivery with `issue <spec> --branch <name>` on the updated target branch. (#868)
- `pr --status` `next_actions` gain `reopen_or_choose_followup` and `verify_issue_closure`, both with `command: null`. The `inspect_open_issues` action now carries the typed action fields: `message` replaces `remedy` and `close_issues_after_merge` replaces `agent_close_preference`. (#868)
- `watch` and refreshing `inbox` reports include an applied `record_delivered_checkpoint` effect when they retire a checkpoint, and the `doctor` current-checkpoint summary adds `delivered_request`. (#868)

# 2.19.0

- Recover delivery checkpoints after deterministic native-create failures: roll back `write_started` only when the platform proves no object was created, allow removing a delivered checkpoint with no pending write, and add explicit `--discard-uncertain` recovery for `issue` and `pr`. (#842)
- Make native Git guard installation executable and shell-safe: preserve unsupported existing hooks, reject unsupported shebang interpreters, set the executable bit for managed hooks, and fail closed when the guard cannot read pre-push input. (#843)
- Use one deterministic precedence for `--help`, `--version`, `--schema` and `--input-file`; select schema commands from positional tokens, stop option scans at `--`, honor `--human` on input errors, and strip exactly one line ending from Git paths. (#844)
- Bind verification to the trusted base classifier and align runner gates; `SpecGit Acceptance` remains the required merge gate. (#845)
- Preserve platform limits and terminal semantics in delivery observation: bound unknown check-state retries, report unpushed source branches as `pending_request`, report merged or closed requests as terminal instead of `bound`, expire stale leases during a refreshing `inbox`, and retain published events when lease release fails. (#846)
- Harden local asset updates and user Skill ownership: recognize CRLF-owned files, use symlink-safe lock handling, preserve the baseline during self-update, report `not_applied` for backup collisions, and align the schema contract with init/setup local writes. (#847)
- Remove fixed timing and self-referential assumptions from native tests: synchronize on observed poll progress and verify the GitHub closing-query fixture against an independent protocol string. (#848)
- Align per-attempt release artifact directories with the release assembler, give the Windows hook suite one libtest worker, and restore 2.19.0 release metadata. (#855)
- Apply the source-test Windows libtest concurrency limits to the installed-binary profile stage (one worker for `hooks.rs`, two for other suites) and raise the Windows job and step budgets to 120 minutes and the profile deadline to 90 minutes, so the 22 `hook_boundaries` cases no longer run at default parallelism on a runner that was 1.5–4.8 times slower and `specgit hook` subprocesses stay within the documented 2.5-second context deadline instead of writing forced notices to stderr; the 2-second input deadline, 2.5-second context deadline and full three-platform installed-binary regression list are unchanged. Main-push CI now completes on the slowed shared runner and 2.19.0 Required verification and SpecGit Acceptance can be produced consistently. (#859)
- Close Git guard bypasses: resolve the interpreter after an `env -S` shebang, reject inline commands, stdin scripts and ambiguous quoting, and require both the local and the remote branch of every pre-push ref update to match the selected checkpoint branch. (#857; PR #858)
- Tighten verified completion to the request's own native closing set: require an available, non-empty `native_closing` set, every associated Issue closed, every locally selected Issue present in that set, no association discrepancies, and no GitHub `state_reason` other than `completed` for an Issue in that set. Body-only `Closes` references and local selections alone no longer produce `completed`; `not_planned`, `duplicate` and other non-`completed` GitHub close reasons keep the result `merged`, and GitLab relies on its native `closes_issues` set. The additive `evidence.issue_state_reasons` list exposes provider close reasons without changing the public six-field `Issue` contract. (#861)
- Let `remove` accept a verified `merged` or `completed` request while still requiring every selected Issue closed, the recorded target match and no observation diagnostics; `lifecycle.state` now reports the observed status. (#861)
- Keep `watch` Failed action messages within the 1024-byte event-store limit by previewing whole check names and counting omitted entries; structured `failed_checks` retains every name, and a large failed-check set no longer fails publication as an ownership conflict. (#861)
- Reject additional unsafe Git hook shebangs before guard installation: positional script operands, `--` or any token after it, execution-suppressing options (`-n`, `-D`, `-t`, `--help`, `--version`, `--dump-strings`, `--dump-po-strings`, `--pretty-print`), trailing-argument options (`--rcfile`, `--init-file` including their `=` forms, `-o` and `-O`), ambiguous quoting and short or combined short options containing `n`, `D`, `t`, `o` or `O`. The check is conservative: `-euo pipefail` and `-O extglob` are also rejected; simplify the shebang or move `set -o` after the managed block. (#861)

### Compatibility

- `completed` now means native closing coverage, not merely a merged request with closed Issues. A merged request reports `merged` rather than `completed` when its native closing set is unavailable or empty, when a locally selected Issue is not natively closed by that request, when association discrepancies remain, or when GitHub reports a non-`completed` close reason for an Issue in the native closing set; an open associated Issue remains `merged_issues_open`. A body-only `Closes` reference does not complete a delivery by itself. `watch` and refreshing `inbox` can therefore report `unknown` with `verify_issue_closure` where they previously reported `completed`, and `pr --status` reports `merged`.
- `remove` accepts a verified `merged` or `completed` request but still requires every selected Issue closed, the recorded target and no observation diagnostics; the reported `lifecycle.state` reflects the observed status.
- `--help`, `--version`, `--schema` and `--input-file` use one deterministic precedence; option scans stop at `--`, input errors honor `--human`, and exactly one line ending is stripped from Git paths. (#844)
- Delivery observation reports unpushed source branches as `pending_request`, merged or closed requests as terminal instead of `bound`, and enforces GitHub's 65,536-character body limit. (#846)
- Local asset updates recognize CRLF-owned files, report `not_applied` for backup collisions, and align init/setup local writes with the schema contract. (#847)
- An external `core.hooksPath` remains unsupported, and guard installation rejects it before writing hooks. Init installs the default guard only when hooks are inside the common Git directory; when an existing hook cannot be safely wrapped, the default guard fails closed and init writes no files.
- The guard's shebang check is conservative: accepted forms remain `#!/bin/sh`, `#!/bin/bash -e`, `#!/usr/bin/env bash` and `#!/usr/bin/env -S bash -eu`. Combined options such as `-euo pipefail` and `-O extglob` are rejected; use a simpler shebang or put `set -o` inside the managed block.
- Provenance limit: the Sigstore signature covers only `SHA256SUMS`, and therefore the ZIP bytes listed there. The source commit, version, build run and internal `native-release.json` are not in the signed payload; cross-check the tag commit and the native build workflow run separately.

# 2.18.0

- The native pre-commit guard now rejects staged additions and modifications of `.specgit.yaml` and generated `specgit-native` Skill files. A generated Skill is identified by the managed `info/exclude` block or the init/setup ownership receipt; damaged evidence fails closed, staged deletions stay allowed for `git rm --cached`, and a same-named manual file does not gain protection. The project Skill, init/setup human output and `specgit update` now tell agents to keep these files untracked. (#837)

# 2.17.1

- Report a checkpoint on another branch whose recorded request merged, with no pending write, as `delivered` instead of `branch_mismatch`. `status` and `doctor` no longer return `checkpoint_branch_mismatch` or advise returning to a deleted branch; the checkpoint summary adds `delivered_request` and the next action is `select_next_issues` (`issue <spec> --branch <name>`). Undelivered or pending checkpoints keep the existing mismatch report. Offline reads still never rewrite or discard the checkpoint. Supersedes 2.17.0, which reported delivered checkpoints as mismatched. (#828)
- In kind mode, reject an explicit `kind::<type>` that differs from the title type on `issue --tags` and `pr --tags`; the error names the expected kind. Matching kinds and derived kinds are unchanged. A previously selected Issue that no longer validates is now named in the error, with the remedy to fix it natively or start new work with `issue <spec> --branch <name>`. (#794)
- Update Rust dependencies: libc 0.2.191, tokio 1.54.1, jsonschema 0.60.1, zip 9.0.5. (#821, #822, #823, #824)

# 2.17.0

- Rewrite the distributed `specgit-native` Skill in Chinese. The description now states that SpecGit is the user-level `specgit` CLI and covers branch, worktree, checkpoint and project-review triggers. A new opening defines SpecGit and checkpoints and tells agents to run the CLI instead of exploring it; a command map and a read-only state-review path follow. Environment discovery is marked conditional and the integration section setup/upgrade only. Every previous rule is kept; projects with `language: en` also receive the Chinese Skill after refresh. (#825)
- Ignore local `.opencode/` and `.serena/` agent state in the repository. (#826)

# 2.16.0

- Record native-validated adoption proof for additional valid `Closes` references in a request body, and reuse checkpoint structure validation before reads and saves. A successful request no longer leaves an incomplete checkpoint that the installed guard rejects. Association limits, native reference rules and pending-write recovery are unchanged. (#797)
- Keep verified merged and closed native lifecycle facts visible across local divergence. Watch and inbox no longer advise pushing through a delivered checkpoint; unresolved Issues and additional local work are reported separately. Open-request local-ahead and dirty handling is unchanged. (#798)
- Recheck sibling consumer evidence during shared asset rollback: declarations, private markers, permissions, checkout identity and active Git operations. A consumer that appears after discovery keeps its shared hooks and exclusions. Consumers with different `hooksPath` values can delay cleanup; retry the same transaction after the last demand disappears. (#799)
- Reject `GIT_DIR`, `GIT_WORK_TREE` and `GIT_COMMON_DIR` overrides before guard install, uninstall, preview, health planning and doctor repair take a lock, so an explicit guard operation cannot write hooks or receipts into another repository. Real hook-stage execution keeps Git's environment and staged-index behavior. (#800)
- Allow retire-only migration preview and apply with Git alone; `gh` and `glab` are no longer required. Provider evidence is reported as `not_checked`, and normal migration still requires verified remote evidence. `remote_retirement: null` does not prove that remote writers stopped. (#801)
- Treat a nullable GitHub workflow `head_branch` as optional context and key such a workflow run by its run id, so independently verified current-head checks are not discarded. Missing, empty or non-string values remain malformed, and existing workflow, App and attempt protections are unchanged. (#802)
- Accept GitLab's transient `locked` merge-request state without inferring merged or closed. Locked requests report `unknown` with `unsupported_operation` for `request_lifecycle`, keep verified identity visible, block create, ready, update and checkpoint retirement, and can settle to open or merged. (#803)
- Report a delivered-checkpoint persistence failure as `ok:false` with a nonzero exit while keeping verified native request and Issue facts. Effects distinguish `not_applied` from `unknown`; watch keeps the completed event and adds a retry diagnostic. A later writable retry records delivery once, under the existing exit precedence. (#804)
- Bound watch action previews to the 1024-byte persistence limit by listing whole Issue IDs with an omitted count, while keeping the complete deduplicated `issue_ids`. Large association sets can publish and reread without truncating identifiers or splitting UTF-8. (#805)
- Serialize updater installation with a persistent installation-directory lock and recheck the captured target baseline. Backups are created exclusively, and competing or partial files are preserved. A failed or cancelled update no longer restores automatically; target and backup evidence remain for verified manual recovery, and `.specgit-update.lock` must not be removed while active. Windows publishes from a unique backup directory without overwriting a recreated target. (#806)
- Align the maintenance write callback index with the changed-only `pending` prefix. Legal plans with retained observations can no longer slice past `pending` or compare a dependency against an unwritten postimage. This is an internal module repair; no live CLI panic was reproduced. Reachability details are in `docs/history/audits/maintenance-observation-index.md`. (#807)

# 2.15.1

- Write the owned-asset lock marker only under the held lock. A concurrent SpecGit process that opens a just-created lock no longer fails with an ownership conflict, and an empty lock left by an interrupted creator is initialized instead of blocking later operations. Foreign non-empty lock content is still preserved and rejected. (#786)
- Explain label selection by `validation.labels` mode. `issue --tags` and `pr --tags` now have help and schema text; the Skill and SessionStart context state when to pass `--tags`: `kind` derives one `kind::<type>` from the title, `project` requires declared tags, and `off` passes tags only when the user or project asks. Label validation and writes are unchanged. (#790)
- Update dependencies: tokio 1.53.3, jsonschema 0.59.0, serde_json 1.0.154, sha2 0.11.1 and syn 3.0.9, and pin a newer `actions/setup-python` in CI and release workflows. (#773–#778)

# 2.15.0

- Make every commit bind an Issue. `init` on a new project installs the native Git guard in its main worktree when Git uses hooks inside the common Git directory, and its dry-run lists the hook paths. Husky or other tracked hook directories, external `core.hooksPath` locations and linked worktrees keep the previous behavior and need explicit `setup --hook-purpose guard`; recorded installations keep their purposes, including an explicit guard removal. `doctor` reports guard `not_installed` with attention when an initialized project has no effective guard. This changes the 2.13/2.14 init default for the Git guard only; host hooks still require explicit selection. (#779)
- Require each new non-merge commit in a push to carry an `Issue: #N` trailer for a selected Issue, so the binding survives in history. Existing guards enforce this after the CLI update; add trailers with `git commit --trailer "Issue: #N"` (Git 2.32+) or a final `Issue: #N` message line, or amend/rebase before pushing. (#780)
- Retire a checkpoint once `pr --status` or `watch` (best effort) verifies its recorded request merged. The guard then rejects new commits on that branch; switch to the updated target branch and run `issue <spec> --branch <name>` to replace the delivered checkpoint in the same worktree. The local record grants nothing; `pr --status` reports it as the `record_delivered_checkpoint` effect. Library users constructing `selection::Selection` add `delivered_request`; delivered checkpoints require CLI 2.15 or newer. (#781)
- Guide the minimal Issue plus PR/MR unit: forbid `--no-verify`, size requests by reviewability and split Issues instead of spreading them, create Milestones for named versions or cross-version changes, follow declared Issue granularity, read Issue history when it matters, and record decisions before closure. Documentation changes still need an Issue and a PR. (#782)

# 2.14.0

- Require explicit `setup --hook-purpose guard|context` for new hosts. Naming `--agent` only selects guidance and Skill assets; existing receipts keep their purposes. Agents that relied on implicit hooks must now select them explicitly. The catalog lists native preview/apply commands, and `--remove-hook-purpose guard|context` removes one selected purpose while preserving user entries and shared guard consumers. (#740–#742)
- Ignore empty and relative executable search paths. Git guards in Git metadata pin the shared executable and use `TMPDIR`; guards in worktree hook directories remain portable PATH lookups. Refresh existing owned blocks with the current CLI. Unix process cleanup retains the group leader until its group is signalled; descendants that create a new session remain outside the process-group boundary. (#746–#748)
- Resolve reused branches against open or matching-head requests, exclude GitLab fork candidates, and keep observing queued checks. Escape GitHub title searches and verify their repository identity; handle fenced comments, GitLab closing keywords, native label casing and unknown GitLab role evidence. (#749–#756)
- Support submodule guard installation, reject repository environment overrides before project writes, remove exclusions after the final consumer, check pending transactions under the lock, and preserve CRLF instruction files. Remove only proven-created empty directories during recovery and uninstall. New directory-tracking journals require CLI 2.14 or newer for recovery. (#757–#761)
- Publish visible long-option aliases in schema, enforce architecture documentation against source dependencies, and direct installation guidance and release notes to the agent workflow. (#743–#745, #762–#763)
- Require successful verification and acceptance checks on the exact main source before signing and publication. Scheduled Node audits now fail on high-severity advisories. (#764–#765)
- Fix a Windows atomic-replacement race discovered before release: retain the initially authorized destination snapshot and preserve concurrent content or permission edits detected during sharing-conflict retries. This is an additional pre-release fix beyond the 26 audit findings. (#767)

# 2.13.0

- Discover offline installation capabilities with `setup --catalog`, use a shared project Skill/entry by default, and preview independent Git guard changes. Agents select supported integrations and verify loading and effects separately. (#737)
- Guide Agents through the delegated task with complete Issues and Milestones for larger goals. Treat TDD and PR CI as strong recommendations while respecting each project's required checks. (#735)
- Limit host callbacks to SessionStart and PreToolUse. Keep checkpoint enforcement at native Git commit/push, migrate owned integrations, and retire Stop/PostToolUse reminders and idle wake. (#734)
- Give actionable delivery advice without imposing installed-runtime acceptance on every project or requesting repeated approval for delegated steps. (#736)
- Preserve initialization markers during legacy migration, recognize CRLF guidance in new clones, distinguish shared hook and exclusion consumers, and check owned local exclusions in doctor. Retained rollback assets keep their ownership evidence. (#734)
- Validate complete project receipts before retiring guards, coordinate doctor repairs, keep rollback lock order consistent, and deliver retryable context to concurrent host sessions. Support Windows Git/library path spellings without widening ownership. (#734)
- Keep shared setup-guard ownership and recovery evidence after its worktree retires and is pruned, so the last setup consumer can clean up; a moved `core.hooksPath` or unfinished shared transaction is reported as a conflict. Recheck the worktree inventory inside setup, init and rollback transactions, deliver each distinct uncertain-write recovery (including from another branch's checkpoint), report receiptless 2.12 PostToolUse/Stop registrations without panicking, and remove owned empty host settings during legacy guard migration. (#734)
- `--schema` lists each option's required options and the groups they name. Guard health requires recovery whenever a shared custody transaction is unfinished, and the catalog watch command sets a poll interval that fits its deadline. (#737)

# 2.12.0

- Keep one stable project Skill entry in agent instruction files. Runtime upgrades and declaration changes no longer rewrite versions, rules or content hashes in tracked guidance; manual project instructions stay intact.
- Initialize a local project Skill in each clone/worktree and refresh selected host integrations through the same ownership lifecycle. Migrate proven legacy init/setup blocks, retain permission and rollback protections, and diagnose missing or foreign assets.
- Exclude only the declaration and generated SpecGit Skill files through Git-local rules. Preserve other Skills and shared worktree rules; report tracked generated files without changing the index.

Scope: [#732](https://github.com/LeXwDeX/SpecGit/issues/732).

# 2.11.1

- Give project receipts a unique install generation so older ownership history cannot cancel newer permission evidence. Migrate only consistent v1/v2 records; ambiguous evidence remains an ownership conflict. Refreshing v3 receipts requires a supporting published CLI version.
- Verify paired receipt ownership and recorded permissions before every project setup refresh or uninstall, including unchanged assets, and during whole-project `remove` preview/apply. Removal apply requires the reviewed preview digest; edited managed content rejects the full plan, and rollback protections remain in force.
- Report the recorded and observed permissions in ownership conflicts. A newer permission record cannot be bypassed by an older matching mode in the same receipt chain; automatic permission restoration and ownership adoption remain unsupported.

Scope: [#730](https://github.com/LeXwDeX/SpecGit/issues/730).

# 2.11.0

- Scope automatic Stop observation and pending-notice reads to the current branch checkpoint. A valid checkpoint for another branch in the same repository is skipped without changing it; PreToolUse, Git guards and ordinary synchronous Stop protection remain in place.
- Preserve specific hook errors and recommend `specgit doctor` for diagnosis. Add a read-only stable-release check to `doctor`; offline checks do not access the network, and check failures do not affect health or exit status. Doctor only reminds the user or Agent that an update is available and never updates automatically.

Scope: [#726](https://github.com/LeXwDeX/SpecGit/issues/726), [#727](https://github.com/LeXwDeX/SpecGit/pull/727).

# 2.10.0

- Add project health checks, offline inspection, repair previews and ownership-checked repairs to `doctor`. Inspect selected Skills, guidance, host hooks, Git guard and interrupted transactions, and report bounded Agent guidance with explicit unknown and unverified states.
- Preserve manual content and worktree boundaries during repair. Recheck ownership before writes, restore only recoverable assets, retain partial-failure evidence and keep existing account-only and report contracts compatible.
- Generate complete Codex hook command strings with literal executable-path quoting. Preserve the separate Claude/custom OpenCode contracts and verify generated hook commands through the supported lifecycle.
- Update Rust dependencies and pinned CI actions. Support zip 9 archive names and reject invalid names before installing an update.

Scope: [#711](https://github.com/LeXwDeX/SpecGit/issues/711), [#717](https://github.com/LeXwDeX/SpecGit/issues/717), [#718](https://github.com/LeXwDeX/SpecGit/issues/718), [#725](https://github.com/LeXwDeX/SpecGit/issues/725).

# 2.9.2

- Include offline project identity, declaration state and Issue checkpoint evidence in `doctor`. Report branch/checkpoint mismatches and invalid local configuration as diagnostics, while a dirty worktree or missing checkpoint alone remains informational. Account-only diagnostics skip the local project inspection.
- Preserve local evidence when native probes fail and support SHA-256 Git object IDs and project paths containing newlines. Doctor JSON now requires its local evidence section and validates the complete project context.

Scope: [#712](https://github.com/LeXwDeX/SpecGit/issues/712), [#714](https://github.com/LeXwDeX/SpecGit/issues/714).

# 2.9.1

- Read the active GitHub Rulesets that apply to the target branch with bounded pagination. A complete, valid nonempty response reports readable effective protection; an empty response falls back to classic branch protection. Failed, malformed or incomplete reads remain unknown. This does not assess every ruleset, queue or approval condition, promise request eligibility, or change native settings.

Scope: [#707](https://github.com/LeXwDeX/SpecGit/issues/707), [#709](https://github.com/LeXwDeX/SpecGit/issues/709).

# 2.9.0

- Refresh recorded project Skills and complete, uniquely marked SpecGit guidance with the current CLI templates, including edited generated text. Preserve manual content outside the blocks, configuration, checkpoints and other tools’ hooks. Unowned or ambiguous assets remain protected; uninstall and rollback still preserve later edits.
- Make the Agent maintenance path use canonical CLI generation without hand-written prompt patches, old-template relocation or extra manual backups. Keep atomic transactions and recovery in the runtime.
- Guide GitHub and GitLab adoption across free, community and commercial environments. Keep edition, plan, repository visibility/ownership and actual capabilities separate; an inaccessible optional endpoint does not establish a plan or repository-wide permission failure. No new plan-discovery API is introduced.
- Require a final read-only verification after all project updates: actual status and doctor calls, guidance/Skill readback, and another preview. Report host behavior separately and verify it before claiming hooks work.

Scope: [#704](https://github.com/LeXwDeX/SpecGit/issues/704), [#705](https://github.com/LeXwDeX/SpecGit/issues/705).

# 2.8.0

- Clarify optional Milestone goals, Issue specifications, PR/MR integration and separately authorized releases. Keep TDD and current-head CI as evidence, not automatic acceptance or write permission.
- Add optional read-only GitLab environment diagnostics and native Issue Milestone context. Keep unknown facts explicit, preserve public Issue types, validate GitLab milestone URLs by project IID, and prevent optional metadata timeouts from invalidating completed core inspection reads.
- Add `setup --hook-purpose guard|context|observe|none` for Agent-selected project integration. Preserve existing hooks and manually edited assets; `none` adds no new hooks, and ordinary refresh does not enable new purposes.
- Add explicit `--opencode-async-rewake` for custom OpenCode hosts whose callback protocol has been checked. Bounded Stop observation can offer pending notices to the original session without acknowledging them or granting permission. Cancellation received by the adapter, timeout and repeated Stop callbacks stay silent; host user-stop suppression requires separate qualification. Configuration alone does not verify host delivery; unsupported hosts retain bounded polling or manual continuation.
- Keep the existing setup Rust options and entrypoints. Older CLI versions may reject new selective no-hook receipts; preserve assets and use the current CLI's managed uninstall or recorded rollback rather than force-overwriting them.

Scope: [#693](https://github.com/LeXwDeX/SpecGit/issues/693), [#694](https://github.com/LeXwDeX/SpecGit/issues/694), [#695](https://github.com/LeXwDeX/SpecGit/issues/695), [#698](https://github.com/LeXwDeX/SpecGit/issues/698), [#697](https://github.com/LeXwDeX/SpecGit/issues/697), [#699](https://github.com/LeXwDeX/SpecGit/issues/699).

# 2.7.0

- Hooks classify shell input per segment, allow common read-only `gh`/`glab`/`specgit` reads and descriptor or `/dev/null` redirects, and catch writes after `&&`, assignments and wrappers. Allowed PreToolUse calls emit no context; PostToolUse emits only pending notices. Git identity resolution uses fewer processes.
- `issue --inspect` adds a bounded closed-history list per title, outside `review_digest`. GitLab candidates no longer re-read each row.
- `init`, `doctor` and the account probe derive Issue and request write permission from the existing read-only project response; no write probe or extra request.
- Polling `watch` skips the same-cycle verification reads when collected evidence matches the previous verified cycle. Changed, terminal and one-shot observations still verify fully.
- New explicit `specgit skill --user` installs, refreshes or removes one managed user-level Skill file. `update` refreshes it only when it is already managed. Project integration stays project-only; no global hooks, state or receipts.
- Shorten generated init and setup guidance and remove repetition from the shipped Skill.

Scope: [#685](https://github.com/LeXwDeX/SpecGit/issues/685), [#686](https://github.com/LeXwDeX/SpecGit/issues/686), [#687](https://github.com/LeXwDeX/SpecGit/issues/687), [#688](https://github.com/LeXwDeX/SpecGit/issues/688), [#689](https://github.com/LeXwDeX/SpecGit/issues/689), [#691](https://github.com/LeXwDeX/SpecGit/issues/691).

# 2.6.2

- Expand the shipped specification Skill to cover new tasks, existing PR/MR CI and review repair, waiting, and scope-specific completion. Keep project integration and authorization boundaries unchanged.
- Display next-action remedies in human output. After a verified executable replacement, suggest previewing project Skill refresh without inspecting or changing project assets.
- Serialize shared forge-fixture snapshots and make linked-worktree Issue creation regression ordering explicit.
- Accept supported v2 OpenCode project hooks in repository metadata checks while retaining detection of retired v1 integration commands.
- Verify repeated pending watch observations after real local Git commits with calibrated, capped progress bounds. Simulated platform head, merge and Issue updates complete the same live subscription; this regression does not perform a real Git push.

Scope: [#674](https://github.com/LeXwDeX/SpecGit/issues/674), [#675](https://github.com/LeXwDeX/SpecGit/issues/675), [#676](https://github.com/LeXwDeX/SpecGit/issues/676), [#677](https://github.com/LeXwDeX/SpecGit/issues/677), [#681](https://github.com/LeXwDeX/SpecGit/issues/681), [#682](https://github.com/LeXwDeX/SpecGit/issues/682), [#683](https://github.com/LeXwDeX/SpecGit/issues/683).

# 2.6.1

- Update the `libc` runtime dependency to 0.2.190.
- Update the `jsonschema` and `syn` test dependencies, and the release workflow's pinned `sigstore/cosign-installer` action. Cosign 3.1.3 and the signing identity are unchanged.
- No command, schema or behavior changes.

Scope: [#672](https://github.com/LeXwDeX/SpecGit/issues/672).

# 2.6.0

- Add `specgit update`: discover GitHub Releases through the authenticated `gh` API, require Cosign verification of `SHA256SUMS` and the exact archive hash, smoke-check the extracted version, and replace the running executable with a restorable backup. `--check` is read-only; `--dry-run` verifies without replacement.
- Fail closed when `.specgit.yaml` is missing but SpecGit-owned worktree state remains, instead of silently skipping Git guard and host checkpoint checks. `init --check` reports tracked and exclusion state, and the untracking remedy warns that other checkouts lose their local declaration when they cross that commit.
- Keep the shared `info/exclude` block and Git hooks during rollback and guard uninstall while another linked worktree still uses them.
- Make generated guidance blocks self-certifying with an embedded digest, and recognize unmodified blocks from every released v2 version without a local receipt.

Scope: [#667](https://github.com/LeXwDeX/SpecGit/issues/667), [#668](https://github.com/LeXwDeX/SpecGit/issues/668), [#669](https://github.com/LeXwDeX/SpecGit/issues/669), [#670](https://github.com/LeXwDeX/SpecGit/issues/670).

# 2.5.0

- Separate pure declaration, identity, specification vocabulary and observation models from file, Git and forge operations. Preserve public library paths through aliases.
- Remove runtime component cycles and enforce dependency layers with a Rust syntax-tree test over every production source file, including all platform branches and macro expressions.
- Split CLI framing, Issue/PR preparation and write recovery, initialization checks and bounded observation into modules with clear responsibilities.
- Share Issue/PR identity revalidation and separate read-only forge transport from platform decoding and explicit writes.
- Embed short bilingual project guidance and host entry points. Keep the complete operational workflow in the shipped skill, with explicit program-check and agent-judgment boundaries.
- Preserve native CLI/schema/JSON contracts, local asset receipts, write journals, checkpoint ownership and publication protections.

Architecture and acceptance scope: [runtime architecture](docs/architecture.md).

# 2.4.0

- Make agent integration permanently project-only; remove global setup, host-root overrides and global registration aliases rather than retaining dormant installation paths.
- Invoke the separately installed shared CLI directly from project hooks, and keep integration receipts, transactions and observation state in project Git metadata. Project setup never installs an executable or requires a global runtime root.
- Refresh, remove and recover existing 2.3 project integrations without accessing their former global root; preserve legacy global data and foreign content.
- Add explicit custom OpenCode Claude-compatible command hooks in project `.opencode/hooks.json`, while keeping official OpenCode on Skill and guidance only.
- Resolve native `patchText`, supported patch-tool aliases and rename destinations to their actual repositories before checkpoint decisions.
- Serialize Issue creation across linked worktrees using common Git metadata; independent clones no longer share a user-global creation lock.

Scope and pending delivery/publication gates: [2.4 preparation ledger](docs/history/releases/release-2.4.md),
[#660](https://github.com/LeXwDeX/SpecGit/issues/660).

# 2.3.0

- Add explicit agent selection and project-scoped integration assets with private ownership receipts, while keeping one shared user-level executable.
- Add reversible whole-project removal with a read-only preview, digest-bound apply and offline rollback; preserve user assets, sibling-worktree shared hooks and remote data.
- Bound native inspection time, account for partial reads and process descendants, and reject unverified prewrite evidence.
- Report setup ownership-conflict host, event and path context without exposing secrets; include bounded self-hosted recovery in the shipped skill and bilingual guidance.
- Keep checkpoint inspection read-only, including Git index stat drift, and cover project setup/removal through native source and installed regression journeys.
- Update installation, upgrade and release guidance for the 2.3 command contract.

Scope and delivery evidence: [2.3 preparation ledger](docs/history/releases/release-2.3.md).
Signed publication and final readback are tracked separately in
[#651](https://github.com/LeXwDeX/SpecGit/issues/651).

# 2.2.1

- Reconcile AGENTS, terminology, installation, command examples and release guidance with the native 2.2 contract.
- Keep generated project guidance visible under repository review; distinguish it from the excluded local declaration and global host assets.
- Bring all 17 English/Chinese Wiki pages under repository review, including existing-project upgrades; remove unsupported manual host-hook installation advice.
- Mark historical plans and evidence as dated archives, disambiguate the later F43 addendum, and check documentation links, anchors and version references.

# 2.2.0

- Preserve adopted Issue snapshots and validate deletion/type-change edits against checkpoints.
- Serialize same-project Issue creation on the same host/user data root and recheck repository/declaration identity before writes.
- Reject unconditional existing PR/MR body replacement; retain previews and native editing recovery.
- Revalidate observation snapshots; distinguish replacement GitHub workflow runs and validate GitLab merged-results pipeline ancestry.
- Deliver actionable asynchronous check notices without losing resumable subscriptions.
- Exclude only the local declaration so one worktree cannot hide another worktree's guidance.
- Validate source and installed native regressions on standard GitHub-hosted Linux, macOS ARM64 and Windows runners.

Implementation and acceptance: [PR #643](https://github.com/LeXwDeX/SpecGit/pull/643),
[2.2 audit ledger](docs/history/releases/release-2.2.md).

# 2.1.2

- Report typed initialization checks, project-specific requirements, scoped diagnostics and independent availability layers.
- Preserve initialization failure evidence; distinguish verified native identity from local context and failed request reads from confirmed absence.
- Keep independent same-named GitHub check suites separate while selecting the latest retry within each suite.
- Allow direct Issue lifecycle commands to establish their first checkpoint without a PreToolUse deadlock.
- Recognize supported GitHub-managed dynamic workflows during v1 migration and improve workflow-read failure diagnostics.
- Remove retired v1 documentation and cover asset crash recovery and cross-platform initialization failures.

# 2.1.1

- Apply configured polling, wait budgets and notification filters consistently across watch, inbox and Hook delivery.
- Preserve readable native observation evidence when closing references cannot be parsed; support explicit same repository cross branch request reads.
- Align embedded guidance and current v2 documentation with the existing authorization and delivery contract.
- Add typed, read only next step guidance for draft requests, checks, merge state and Issue closure.
- Correct the Hook summary so event evidence appears before the suggested next steps.

# 2.1.0

- Require a matching project, branch and Issue checkpoint before Codex or Claude tracked edits, including direct file tools, `apply_patch` and confidently mutating shell commands.
- Resolve file targets to their actual Git repository, reject cross-repository tool calls, and limit Stop recovery to one bounded turn.
- Add installable `pre-commit` and `pre-push` guards that preserve existing native hooks, Husky scripts and custom `core.hooksPath` content while validating staged changes and every pushed branch ref.
- Register owned Codex `hooks.json` entries without replacing foreign hooks, retain Claude compatibility, and keep OpenCode on skill and guidance integration until it exposes an equivalent blocking hook protocol.

# 2.0.4

- Keep offline status useful after switching away from a branch with a delivery checkpoint: report both branches and preserve the original checkpoint.
- Allow read-only Issue discovery across branch checkpoints while explicitly marking writes as blocked; retain strict ownership checks for mutations.
- Cover branch switching, pending writes, malformed checkpoints and worktree isolation with native regression tests.

# 2.0.3

- Use GitHub-hosted macOS ARM64 runners for verification and releases; retain self-hosted Linux and Windows runners.
- Preserve SHA-256 hexadecimal output with sha2 0.11 and add standard digest regression vectors.
- Update regex, base64, yaml and pnpm/action-setup dependencies.
- Validate release runner routing against the selected platform policy.

# 2.0.2

- Select standalone macOS Command Line Tools in CI and release jobs so an unrelated Xcode setup state does not block native builds.

- Make delivery actions independently reviewable with existing authorization, exact targets and verification context in the installed Agent skill.
- Distinguish deployment from cross-environment credential authorization; preserve explicit approval rejections and continue independent authorized work.
- Clarify that disabling platform auto-merge does not revoke authorized Agent delivery. Approval outcomes remain controlled by the host.

# 2.0.1

- Move public distribution to signed native ZIPs on GitHub Releases and retire npm packaging and the v1 runtime.
- Maintain a Git-local exclusion block for configuration and wholly generated guidance (the guidance exclusion is superseded in 2.2.0).
- Align English/Chinese guidance with specification selection, draft/ready requests and native completion evidence.
- Record migrated guidance ownership; preserve edited content and permit receipt-free upgrades only for pristine 2.0.0 templates.

Sources: [Release 2.0.1](https://github.com/LeXwDeX/SpecGit/releases/tag/v2.0.1),
[distribution PR #566](https://github.com/LeXwDeX/SpecGit/pull/566),
[guidance PR #576](https://github.com/LeXwDeX/SpecGit/pull/576).

# 2.0.0

- Replace the public TypeScript runtime with the lightweight Rust CLI and thin npm launcher.
- Support macOS arm64, Linux x64 glibc and Windows x64 with independently installed native artifacts.
- Manage Issue specifications and many-Issue PR/MR aggregation while leaving merge and ordinary closure to the native forge and authorized Agent.
- Add explicit project migration, truthful observation, bounded watch/host delivery, and immutable multi-package release recovery.

# specgit

## 1.15.1

### Patch Changes

- [#483](https://github.com/LeXwDeX/SpecGit/pull/483) [`a8453b3`](https://github.com/LeXwDeX/SpecGit/commit/a8453b3f39698dc45bedd450565eaf7fda3d290f) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Recover configured issue closure after squash, rebase and fast-forward merges using provider-backed target history and immutable Git evidence. Reject missing, mismatched or changed policy history, including changes later reverted, while preserving original-parent authorization for merge commits.

  Preserve concurrent user edits to authoritative policy and local hooks during harness refresh. Align automation references and completed-delivery guidance with the actual CLI, and avoid stale source-head warnings on verified merged targets.

## 1.15.0

### Minor Changes

- [#480](https://github.com/LeXwDeX/SpecGit/pull/480) [`6236d2f`](https://github.com/LeXwDeX/SpecGit/commit/6236d2f8f3c8e0a0ee74b131c7e824aa238011c9) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Support automatic issue closure after manual PR/MR merges into a configured branch, independently of automatic merge. Generate target-aware acceptance and lightweight merge signals with trusted default-branch completion for GitHub and GitLab. Retain approved-policy, current-head CI, merge confirmation, and issue readback checks. Historical authorization currently requires a two-parent merge commit; squash, rebase, and fast-forward recovery remain fail-closed pending explicit historical evidence.

  Reduce dependency installation and duplicate packaging builds for metadata-only deliveries and classified CI jobs.

## 1.14.0

### Minor Changes

- [#456](https://github.com/LeXwDeX/SpecGit/pull/456) [`64f2320`](https://github.com/LeXwDeX/SpecGit/commit/64f23205bd94b9dadabf3ba96e3b8c8e1443d48c) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Refresh and reconcile the canonical documentation and bilingual Wiki ([#454](https://github.com/LeXwDeX/SpecGit/issues/454), [#455](https://github.com/LeXwDeX/SpecGit/issues/455)), and add the guided `specgit init` upgrade path for proven managed-asset drift ([#457](https://github.com/LeXwDeX/SpecGit/issues/457)). Harden repository writes against symbolic-link escapes and stale ownership plans ([#458](https://github.com/LeXwDeX/SpecGit/issues/458), [#460](https://github.com/LeXwDeX/SpecGit/issues/460)), make provider persistence and platform selection fail closed before mutation, and require remote-default-branch evidence before workflow or protection writes ([#459](https://github.com/LeXwDeX/SpecGit/issues/459), [#461](https://github.com/LeXwDeX/SpecGit/issues/461), [#464](https://github.com/LeXwDeX/SpecGit/issues/464)). Validate every metadata-only CI input rather than trusting its path ([#462](https://github.com/LeXwDeX/SpecGit/issues/462)), and refuse to resume or replace a closed-unmerged delivery until its PR/MR binding is repaired ([#463](https://github.com/LeXwDeX/SpecGit/issues/463)).

  Remove the legacy default-branch fallback from fresh delivery bootstrap and make local push guards resolve the repository's real default branch. Restore E2E remote-HEAD setup and Windows metadata/guard compatibility without reducing verification requirements.

## 1.13.1

### Patch Changes

- [#450](https://github.com/LeXwDeX/SpecGit/pull/450) [`fc7766d`](https://github.com/LeXwDeX/SpecGit/commit/fc7766dc79beb9a51347be540fd0bcd06a5dfb25) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Exclude the repository's generated version proposal from bound-delivery completion, and wait through bounded npm registry propagation before creating release tags and GitHub Release metadata. Give real acceptance e2e subprocess scenarios an explicit bounded Windows budget while retaining the stricter unit-test default, and make generated-workflow parity checks independent of Git's platform newline conversion.

## 1.13.0

### Minor Changes

- [#424](https://github.com/LeXwDeX/SpecGit/pull/424) [`3676a83`](https://github.com/LeXwDeX/SpecGit/commit/3676a83fe088d0ce9b797c39c3e6217fc2fdebc1) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Separate configuration validation from product compilation, preserve project choices and repository-local integrations during refresh, and evaluate deliveries against approved target rules. Add selected content templates, issue history and occupancy checks, remote completion, and repair issue tracking for terminal failures.

- [#443](https://github.com/LeXwDeX/SpecGit/pull/443) [`c836890`](https://github.com/LeXwDeX/SpecGit/commit/c8368905b093945d1287ee3282b906d3d85d3ec7) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Expose separate evidence, delivery-write and administration-write provider capabilities while retaining compatible legacy port interfaces. Share branch/worktree identity, platform input classification and GitHub Actions ownership rules across their callers. Plan all issue selections before remote creation, preserve incremental recovery and remove unused bootstrap metadata. Preserve forbidden GitHub API evidence during repair issue recovery instead of misreporting every HTTP 403 as missing authentication. Use the configured release actor consistently for checkout-backed git pushes and version PR operations, removing competing credentials from the remote URL.

### Patch Changes

- [#436](https://github.com/LeXwDeX/SpecGit/pull/436) [`941a211`](https://github.com/LeXwDeX/SpecGit/commit/941a211157109d8569cd534a1764f405a8b22d33) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Wait for current-head CI to settle before finalizing automatic failure or repair issues, exclude superseded workflow jobs from current evidence, preserve the original PR change scope when resuming completion after a merge, and give acceptance enough bounded time for supported sibling CI. Final non-success checks remain blocking, and metadata-only completion never falls back to product compilation.

## 1.12.0

### Minor Changes

- [#388](https://github.com/LeXwDeX/SpecGit/pull/388) [`5fe3cca`](https://github.com/LeXwDeX/SpecGit/commit/5fe3cca707fe122071cc7decf2067317fb06999a) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Add explicitly selected project title and issue-label rules, configured through interactive choices or script flags. Validate real forge titles and labels during acceptance and reject invalid choices before bootstrap writes.

  Repair delivery recovery and reference validation, GitLab scaffolds and CI detection, generic agent setup, portable generated workflows, preservation of user hooks and symlink rollback, git path handling, diagnostic redaction, branch protection preservation, and partial release recovery.

### Patch Changes

- [#420](https://github.com/LeXwDeX/SpecGit/pull/420) [`4f34b02`](https://github.com/LeXwDeX/SpecGit/commit/4f34b02cfce20fc5321c40bc7e287be566ac3636) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Support npm 12 JSON metadata in package verification and release recovery while retaining compatibility with older npm versions. Reject ambiguous package results and keep exact version, source commit, and publication-absence checks intact.

## 1.11.0

### Minor Changes

- [#383](https://github.com/LeXwDeX/SpecGit/pull/383) [`546a43f`](https://github.com/LeXwDeX/SpecGit/commit/546a43fb660f4982b2b539d54ba1ba02e673700c) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Add opt-in automated delivery merging and issue closure, with an explicit yes/no
  choice at initialization (default no), re-selection through `init --force`, a
  configured target branch, and complete current-head CI/CD evidence before any merge.

  Preserve repository identity in closing references, select authoritative GitLab
  pipeline attempts and merged result anchors, preserve completed records on failed
  replacement, report only evaluated acceptance gates as complete, reconcile bootstrap
  comments across retries, and remove a native ESM command import cycle. Align the
  generated agent workflow with the user's existing authorization and the new opt-in gate.

## 1.10.1

### Patch Changes

- [#373](https://github.com/LeXwDeX/SpecGit/pull/373) [`e68ce59`](https://github.com/LeXwDeX/SpecGit/commit/e68ce5915daf28894d793588547f7e1bd4d75ef8) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Align generated agent guidance and config contracts ([#371](https://github.com/LeXwDeX/SpecGit/pull/371)).

## 1.10.0

### Minor Changes

- [#364](https://github.com/LeXwDeX/SpecGit/pull/364) [`edc60c6`](https://github.com/LeXwDeX/SpecGit/commit/edc60c6e7ed6bea254eed8b617d43154e7620643) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Batch 2 of the product-flow review: hand-offs, diagnostics, state layers ([#360](https://github.com/LeXwDeX/SpecGit/issues/360), [#361](https://github.com/LeXwDeX/SpecGit/issues/361), [#362](https://github.com/LeXwDeX/SpecGit/issues/362), [#363](https://github.com/LeXwDeX/SpecGit/issues/363)). `nextActions {code, command, reason}` is the shared success hand-off across commands with one human `Next:` renderer (codes/commands stable, reasons localized). `specgit issue` success now carries `urls` (issue and draft-PR web links) and the steps to review-ready (`issue_bodies`, `pr_brief`, `pr_ready` — platform dialect `gh`/`glab`); an accepted `specgit finish` carries `delivery_merge` (auto-merge per policy) or, on completed history, `next_delivery` — never `unbind`. Human diagnostics render exactly once ([#362](https://github.com/LeXwDeX/SpecGit/issues/362)): warnings print their fix as `Next:`, and `finish` failure output no longer duplicates every gate fix between the summary and the diagnostics block. `status --json` answers its three questions separately ([#363](https://github.com/LeXwDeX/SpecGit/issues/363)) — `recordState` (missing/partial/complete), `localContext` (matching/mismatch/unknown), `lifecycle` (active/historical-candidate) — with `state` kept as the compat rollup and the verdict layer staying finish-only.

### Patch Changes

- [#358](https://github.com/LeXwDeX/SpecGit/pull/358) [`2c2a1c8`](https://github.com/LeXwDeX/SpecGit/commit/2c2a1c8fff0458fc4d09e79b57640fa36b0539d9) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Docs: release-bot approval and auto-merge policy ([#356](https://github.com/LeXwDeX/SpecGit/issues/356), [#357](https://github.com/LeXwDeX/SpecGit/issues/357)). The README release section names the version PR's bot-pushed head, the approval its workflow runs need, and the `RELEASE_BOT_TOKEN` remedy. The binding workflows make "enable auto-merge (`gh pr merge --auto --merge`) right after `gh pr ready`" the documented merge policy, with the safety rationale: the SpecGit Acceptance verdict is a required check, so auto-merge fires only when the machine verdict is green — it cannot merge a delivery `finish` would reject.

## 1.9.0

### Minor Changes

- [#354](https://github.com/LeXwDeX/SpecGit/pull/354) [`b55531f`](https://github.com/LeXwDeX/SpecGit/commit/b55531f1abd5735bfb7cc43be23a0b03d0f8f07f) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Completed lifecycle state for merged delivery records ([#351](https://github.com/LeXwDeX/SpecGit/issues/351)). `specgit finish` on a trunk that already merged the delivery now reports `state: "completed"` (exit 0 unchanged) instead of `accepted`, and the `record_of_merged_delivery` warning points at the next delivery — `specgit issue "<type>: <title>"` atomically replaces the record — instead of advising `unbind`. `specgit status` reports `state: "historical-candidate"` with the warning `record_historical_candidate` when the record is tracked on a branch other than its recorded context (the local signature of merged history), never `bound` + silent `branch_mismatch` contradiction. `unbind` is repositioned in docs and copy as the abandon/reset/uninstall tool, not the post-merge step; the workflow guides' merge step is now "merge → next `specgit issue`".

- [#354](https://github.com/LeXwDeX/SpecGit/pull/354) [`4e9a424`](https://github.com/LeXwDeX/SpecGit/commit/4e9a42466a1b2d193838339172c743e492083d0d) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Safe branch-protection default and adoption hand-off on fresh init ([#352](https://github.com/LeXwDeX/SpecGit/issues/352)). The interactive protection confirm now defaults to NO on a fresh adoption — the acceptance harness is not on the default branch yet, and requiring a check no PR can pass locks out non-admin merges; the default flips to YES only once the acceptance workflow is tracked (the adoption PR landed). A fresh init also emits structured `nextActions` in the JSON envelope (`adoption_branch` → `adoption_commit` with `git add -f spec_git/policy.yaml` (the policy is gitignored by default; a plain add silently skips it) → `adoption_pr` → `adoption_protect` (`specgit init --force --protect`) → optional `adoption_setup`), rendered in short form in the human summary, so `init` succeeding hands off how to complete the adoption.

### Patch Changes

- [#354](https://github.com/LeXwDeX/SpecGit/pull/354) [`26072bf`](https://github.com/LeXwDeX/SpecGit/commit/26072bf8ed370294ab27bda87236ffe806c2a158) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Executable doc examples enforced by a contract test ([#353](https://github.com/LeXwDeX/SpecGit/issues/353)). The Quick Start multi-issue example in README.md, docs/cli.md, and docs/workflow-guide.md ("Harden the session model", "Extend the harness") lacked the required `<type>:` prefix and exited 2 when copy-pasted; they now read `security: harden the session model` / `refactor: extend the harness`. A new docs-consistency test extracts every concrete `specgit issue "…"` example from code contexts (fenced blocks and inline code spans; placeholders skipped) across README, CONTRIBUTING, docs/, and workflows/, and runs it through the production `validateIssueTitles` — future doc rot of this class fails CI.

## 1.8.0

### Minor Changes

- [#349](https://github.com/LeXwDeX/SpecGit/pull/349) [`b1627d5`](https://github.com/LeXwDeX/SpecGit/commit/b1627d5ab32a4afd0d13ba176e197cb0948785dd) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - The closing loop is now harnessed at both ends. A new bootstrap on top of a MERGED delivery refuses with `issues_not_closed` (exit 2, before the record is deleted) when any of its bound issues is still open on the forge — the closing reference never fired, and the next delivery may not start on unproven closure. And `specgit doctor` warns `issue_stray` about open specgit-scaffolded issues bound to no delivery (born outside the pipeline, no closing reference will ever fire); the fix is mechanical: sweep them in with `specgit bind --issue <n>`.

## 1.7.1

### Patch Changes

- [#344](https://github.com/LeXwDeX/SpecGit/pull/344) [`1b81e4e`](https://github.com/LeXwDeX/SpecGit/commit/1b81e4e507c47d917efb38ae215d42c9457f4d99) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - The git pre-push guard no longer blocks post-release mirror sync: a push of a commit that is already contained by `origin/main` (PR-merged, CI-green, released history) is allowed through, while a direct push of an unmerged tip to `main` stays blocked. Legacy unmarked pre-push guards from any earlier generation are now upgraded by signature line instead of byte-equality with one frozen body, so `init --force` converges them instead of double-guarding.

## 1.7.0

### Minor Changes

- [#337](https://github.com/LeXwDeX/SpecGit/pull/337) [`b4e4084`](https://github.com/LeXwDeX/SpecGit/commit/b4e4084406175e3cdb56483a278f6b246a0a07ad) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - `specgit issue` now refuses to bind a new delivery under a stale harness: before any forge contact, a fast local probe compares the repository's generated assets against what the running CLI would generate, and proven drift (stale, conflicting, or partially present) exits 2 with `harness_stale` naming `specgit init --force`. Fresh adopts (no assets yet) and uninspectable environments proceed unchanged.

- [#337](https://github.com/LeXwDeX/SpecGit/pull/337) [`b4e4084`](https://github.com/LeXwDeX/SpecGit/commit/b4e4084406175e3cdb56483a278f6b246a0a07ad) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - init's opencode guard hook now also gates file-mutation tool calls: the hooks.json matcher grows from `Bash` to `Bash|Edit|Write`, and the guard script blocks `edit`/`write` calls on a branch with no delivery binding (`.specgit.yaml` recording that branch) — the start gate. Re-running `specgit init --force` upgrades an existing install's matcher in place instead of appending a second guard entry; the generated agent guidance and the `specgit-issue` entry points now bind the issue-first trigger to the decision to start and order bootstrap-time issue-body fill from the conversation before implementation.

### Patch Changes

- [#341](https://github.com/LeXwDeX/SpecGit/pull/341) [`2bbee8b`](https://github.com/LeXwDeX/SpecGit/commit/2bbee8bf1ad9208db45bcba2edd096800664c107) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Multi-title bootstraps now tag each issue with its OWN title's `kind::<type>` instead of stamping the first title's kind on every bound issue: the record carries `issueKinds` (issue → kind) written durably per issue, reused numeric issues and title-less issues carry no kind rather than inheriting one, and explicit `--tags` behaviour is unchanged.

## 1.6.0

### Minor Changes

- [#333](https://github.com/LeXwDeX/SpecGit/pull/333) [`0b7e33e`](https://github.com/LeXwDeX/SpecGit/commit/0b7e33ee1fbb4bdb66160912cdd10b56a6d7b2d5) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Delivery tags ([#330](https://github.com/LeXwDeX/SpecGit/issues/330)): pool-first issue tagging for `specgit issue` — explicit `--tags <a,b>` validated against the repository's label pool before any issue is created, an inferred `kind::<type>` applied best-effort otherwise, and missing labels seeded from the built-in `kind::` catalog or new `policy.yaml` `tags:` declarations. The grammar is the dual-forge compatibility boundary (kebab segments, one `::` axis, ASCII-safe on GitHub and GitLab).

## 1.5.3

### Patch Changes

- [#324](https://github.com/LeXwDeX/SpecGit/pull/324) [`2363c4a`](https://github.com/LeXwDeX/SpecGit/commit/2363c4a4a90dbeb6b41ffe132e4ce31c26b4a6d7) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Fix `specgit issue` bootstrap ordering: the binding record is committed and the head pushed WITH that commit before PR creation, so fresh deliveries no longer die at "No commits between main and <branch>" on real GitHub ([#323](https://github.com/LeXwDeX/SpecGit/issues/323)).

## 1.5.2

### Patch Changes

- [#321](https://github.com/LeXwDeX/SpecGit/pull/321) [`1d9eec2`](https://github.com/LeXwDeX/SpecGit/commit/1d9eec222505b6ed4fbbf3800ad0d6e953622b81) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - The generated acceptance workflows cancel superseded runs via a concurrency group: a newer trigger event on the same pull request no longer leaves older acceptance copies burning parallel wait budgets ([#319](https://github.com/LeXwDeX/SpecGit/issues/319)).

## 1.5.1

### Patch Changes

- [#317](https://github.com/LeXwDeX/SpecGit/pull/317) [`d3dfb1d`](https://github.com/LeXwDeX/SpecGit/commit/d3dfb1d2d007ffc320412a5e168ba1fdd3b04f6f) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Enforce fresh check evidence: the verdict and the generated wait step anchor at the ready-for-review transition — a truth run that started before the delivery became reviewable is not acceptance evidence ([#315](https://github.com/LeXwDeX/SpecGit/issues/315), [#316](https://github.com/LeXwDeX/SpecGit/issues/316)). The product CI re-verdicts on the transition.

## 1.5.0

### Minor Changes

- [#293](https://github.com/LeXwDeX/SpecGit/pull/293) [`f429c86`](https://github.com/LeXwDeX/SpecGit/commit/f429c862cc625bcbe799eb6c8190b2228e216abd) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Shield the local delivery assets from git by default: `specgit init` now appends a managed, idempotent block to the root `.gitignore` covering `/.specgit.yaml` and `/spec_git/`, so record rewrites and policy regens never leak into unrelated commits ([#292](https://github.com/LeXwDeX/SpecGit/issues/292)). `.gitignore` only hides untracked files, so the bootstrap's own binding commit force-stages the authoritative delivery files (record always; policy and providers when present) onto the delivery branch — the CI verdict still reads them there. Pass `--no-ignore` to keep the classic committed model.

- [#303](https://github.com/LeXwDeX/SpecGit/pull/303) [`d993b56`](https://github.com/LeXwDeX/SpecGit/commit/d993b56896d575b7ed9451a7160d21aae62a92a4) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Close the local/CI verdict fork on record repairs ([#299](https://github.com/LeXwDeX/SpecGit/issues/299)): `specgit pr` and `specgit bind` now carry the rewritten record into git on the delivery branch — the same force-staged, pathspec-limited binding commit the bootstrap uses, followed by `git push -u` — so the CI verdict on the PR head reads the same record the local verdict does. A local commit failure exits 3; a push failure downgrades to `record_carry_push_failed` (offline/sandboxed environments stay usable, the warning names the stale-verdict consequence); an off-branch repair skips the carry with `record_carry_skipped` instead of silently forking.

- [#306](https://github.com/LeXwDeX/SpecGit/pull/306) [`edf6595`](https://github.com/LeXwDeX/SpecGit/commit/edf65954f06dfb0a67767b61f3b9f5604516c710) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Make `specgit init --force` the supported version-upgrade operation: it now converges an adopting repository to the running version's complete desired init-owned asset state ([#305](https://github.com/LeXwDeX/SpecGit/issues/305)). The managed `.gitignore` region is delimited by start/end markers and reconciled to the current entry set (a later version's new entries appear inside an existing region; a legacy or damaged region is migrated by consuming only the marker and the entry lines SpecGit knows it wrote, so adjacent user rules keep their bytes and position), an obsolete SpecGit-owned GitHub acceptance workflow is safely removed when a refresh declares GitLab (only with proven content ownership — anything else is preserved and reported), and the harness, policy, ignore, and providers mutations run inside one reversible transaction, so a failed upgrade restores the exact pre-run tree — bytes, modes, and directories created by the run — instead of leaving a mixed-version state. The init envelope gains `reconciled: { created, updated, removed, preserved }`.

  `specgit setup` joins the same upgrade story ([#307](https://github.com/LeXwDeX/SpecGit/issues/307)): re-running it after a CLI upgrade converges the selected agent surface (`--tool opencode | generic | all`) inside the same reversible transaction. Every generated command and skill now carries a `specgit-managed-entry-point` ownership marker (the released skills' `metadata.author: specgit` line is equivalent evidence), so a later version that retires an entry point removes it only when the bytes prove SpecGit ownership — an unmarked `specgit-*` file is user content, preserved byte-for-byte and reported as `unowned_asset_preserved`, never deleted — while discovery stays bounded to the selected surface's root and the unselected surface is never touched. A failed run restores the exact pre-run tree, and a second successful run is a filesystem no-op. The setup envelope's `assets` gains `reconciled: { created, updated, removed, preserved }` additively.

  `specgit status` becomes the deterministic local upgrade check ([#308](https://github.com/LeXwDeX/SpecGit/issues/308)): its `assets` area gains `generated`, a read-only drift report over the same desired states the writers converge (one shared inspector — no parallel checklist). Every managed asset is `current`, `stale`, `missing`, or `conflict` (unproven ownership — a human decision), grouped by the surface that repairs it with the exact fix command (`specgit init --force` / `specgit setup --tool opencode` / `specgit setup --tool generic`), with stable machine codes (`asset_stale`, `asset_missing`, `asset_conflict`) that never localize. An optional setup surface nothing was installed on is `absent` — clean, no missing-file list; each installed surface is diagnosed independently. The verdict is fail-closed about its own coverage: `complete` is true only when every desired part was claimed or proven skipped, and `clean` requires `complete` plus no stale/missing/conflict surface — "no detected drift" is never "proven clean". `uninspected` codes name every unknown that makes a report incomplete (undecided platform — including an invalid `spec_git/providers.yaml`, whose platform is never guessed from the origin — unresolved default branch, unmergeable hooks.json, a failed tracked probe, an unreadable `.gitignore`), while `skipped` names the intentional, proven opt-out (the committed-authoritative `.gitignore` model), which never spoils an otherwise current report; human output distinguishes current, drifted, and incomplete and never says current for an incomplete report. Drift never changes the exit code, the inspection never writes/prompts/calls the forge, and fail-closed snapshots carry no drift claim. The documented upgrade sequence — upgrade CLI → `init --force` → `setup --tool …` → `status` clean → review/commit — is pinned by a product-journey test that proves `git status --porcelain` stays empty after the upgrade commit.

  The managed agent guidance makes issue-first delivery explicit ([#309](https://github.com/LeXwDeX/SpecGit/issues/309)): the `AGENTS.md`/`CLAUDE.md` block generated by `specgit init` (both `en` and `zh`) now opens its agent-contract essentials with the rule that any non-trivial mutation — a feature, a fix, a refactor, a docs change — becomes tracker issues via `specgit issue <type>: <title>...` before development starts, that mid-conversation inventories become issues rather than chat artifacts or private checklists, and that trivial replies and read-only questions are exempt. The existing duplicate-search and one-WHY-per-issue guidance stays intact, `docs/agent-contract.md` gains the matching normative section, and a seeded old-version fixture test proves `init --force` rebuilds a pre-rule block byte-exactly while the user text around the markers survives untouched.

  Required-check selection on `init --force` becomes preserve-on-upgrade ([#310](https://github.com/LeXwDeX/SpecGit/issues/310)): a no-argument `init --force` is a version upgrade of the generated assets, not a policy re-birth — a valid existing policy's `required_checks` and `language` are preserved exactly (names and order, zero-check no-CI policies included), detection never replaces a working policy, and the run says so (`checks_preserved` warning; the human summary names the replacement path). Explicit repeated `--required-check` remains the one intentional replacement path and fully replaces the list; `--no-detect` refuses guessing, not preserving (it keeps demanding explicit names only when there is no policy to preserve). Fresh-init detection is held to the same truth boundary as the [#121](https://github.com/LeXwDeX/SpecGit/issues/121) trigger filter: a matrix job (placeholder name or not — the job id is not the expanded check-run name) and a reusable-workflow call have no statically provable check-run name, so they are never armed as required checks — they are reported in the new `detected.ambiguousJobs` envelope field with a `checks_name_ambiguous` warning naming the legitimate repairs (explicit `--required-check` with the real expanded names, or a flat-named aggregator job); a workflow with no provable names yields the fail-closed zero-check fallback policy with that warning, never a guessed name. Exact repeated display names across jobs de-duplicate to one entry, and detection now reads the discovered repository root instead of the invocation cwd.

  The documentation and diagnostic vocabulary converges on the [#63](https://github.com/LeXwDeX/SpecGit/issues/63) schema truth ([#312](https://github.com/LeXwDeX/SpecGit/issues/312)): `required_checks` is an array of non-empty strings and the array itself may be empty — the no-CI policy, where the generated SpecGit Acceptance job enforced through branch protection remains the gate. The customization, team-workflow, concepts, and troubleshooting pages that still claimed an empty list is invalid (or that the list must be non-empty) now state the empty/no-CI semantics — stale claims pushed users toward invented check names that never report and permanently trigger `checks_missing` — and `policy_invalid`'s fix stays generic to every invalid-policy cause (malformed YAML, unknown keys, wrong types, empty names) instead of falsely demanding at least one check. An anti-drift docs-consistency test pins the unified wording over the canonical pages and the diagnostic registry.

  The last bare-`specgit bind` repair recommendations converge on the issue-first story ([#313](https://github.com/LeXwDeX/SpecGit/issues/313)): the `record_missing` fix defined once in the kernel now drives both the record reader's evidence (surfaced by `specgit status` as the unbound state's `warnings[].fix`, which the managed status skill documents as naming `specgit issue`) and the acceptance code registry (`CODE_INFO.record_missing`, the fallback for finish/accept diagnostics). The shared wording leads with a concrete bootstrap — `specgit issue <title-or-number>...` — and mentions `specgit bind` only after the primary path, described as the lower-level scripting alias that writes or updates the delivery binding record from explicit inputs (not an equivalent bootstrap: `specgit issue` also creates the issues, branch, draft PR, and carrying commit/push); exit codes and machine shapes are untouched (`status` stays unbound with exit 0, finish/accept stay unknown with exit 3), and a focused test pins the reader evidence and the registry fix to the one shared string so the two sources cannot drift apart again.

  The whole upgrade journey is now cross-platform ([#314](https://github.com/LeXwDeX/SpecGit/issues/314)): the managed-asset reconciler compares and repairs mode drift only to the extent the filesystem can enforce it — full POSIX permission bits on Linux/macOS, the read-only attribute (the owner-write bit) on Windows, where Node can neither observe nor produce `0o644`/`0o755`. One shared equivalence rule serves the writer's plan, the `status` inspector, commit, and rollback, so a converged repository stays converged on every supported OS: a second `init --force` or `setup` run is a filesystem no-op and `status --json` can prove `assets.generated.clean` on Windows, while enforceable drift (including mode-only drift on POSIX and a read-only file a writable step desires on Windows) is still detected and repaired. A managed target that drifted write-protected no longer crashes the repair: the reconciler adds exactly the owner-write bit before it rewrites, unlinks, or rollback-restores such a target (EPERM on Windows, EACCES on POSIX before), and the final chmod puts the intended protection back — so retiring or refreshing a read-only SpecGit-owned asset works on every platform and a failed run still restores the pre-run protection byte-and-mode-exact.

- [#304](https://github.com/LeXwDeX/SpecGit/pull/304) [`ca73c23`](https://github.com/LeXwDeX/SpecGit/commit/ca73c23326baa674b3b40ddca35643fe31e18fe2) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Converge the three forked copies of the sibling-check wait step into one shared generator ([#300](https://github.com/LeXwDeX/SpecGit/issues/300)): `src/cli/wait-step.ts` now renders the step for both workflow templates (REST for the self template, `gh api` for the external one) and — through the byte-exactness pin — this repository's own live workflow, so transport, retry, and [#119](https://github.com/LeXwDeX/SpecGit/issues/119) truth-run semantics can never diverge again. The wait step also pages the check-runs listing to exhaustion (`per_page=100` until a short page): on a head with more than 100 check-runs the required names were invisible before and the gate timed out after 15 minutes. The dead `retryAfterHeader` variable is gone.

### Patch Changes

- [#296](https://github.com/LeXwDeX/SpecGit/pull/296) [`cff970e`](https://github.com/LeXwDeX/SpecGit/commit/cff970e01c49b15b3e1f760cbef1af50009b1ccf) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Fix the adoption cold-start ordering: the acceptance wait step now diagnoses an absent `spec_git/policy.yaml` at the PR head with an actionable message instead of an ENOENT crash (all three template copies), the interactive protection prompt warns that a fresh adoption must merge its adoption PR before the acceptance check becomes required, and README/existing-projects agree on the ordering — protect after the adoption merge, never before ([#297](https://github.com/LeXwDeX/SpecGit/issues/297)).

- [#302](https://github.com/LeXwDeX/SpecGit/pull/302) [`dd15929`](https://github.com/LeXwDeX/SpecGit/commit/dd1592977de3958edcf29325188af2c82f722fa9) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Merged-delivery lifecycle honesty ([#298](https://github.com/LeXwDeX/SpecGit/issues/298)): `specgit unbind` on a tracked record now warns `record_deletion_tracked` (the working-tree deletion needs a commit — the next delivery's binding commit absorbs it) and `specgit init --force` on a tracked policy warns `policy_rewrite_tracked`, both instead of leaving silent working-tree residue after a delivery merges. Backed by a new read-only `GitPort.trackedFiles` member (`git ls-files` intersection, fail-closed as `tracked_probe_failed`, advisory at every call site) documented in the port-compatibility policy.

## 1.4.3

### Patch Changes

- [#290](https://github.com/LeXwDeX/SpecGit/pull/290) [`b801ffd`](https://github.com/LeXwDeX/SpecGit/commit/b801ffd0797f386234ef6589ce4c28ba8cf37f37) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Fix the release watchdog's evidence source and make GitLab diagnostics honest: the version-PR watchdog now polls workflow runs instead of the per-commit check-run list (approval-waiting runs never create check-runs, so the alarm could not fire — [#265](https://github.com/LeXwDeX/SpecGit/issues/265)), and init on a declared GitLab origin no longer claims to create the GitHub Actions workflow it skips, with checks diagnostics GitLab-shaped there ([#269](https://github.com/LeXwDeX/SpecGit/issues/269)).

## 1.4.2

### Patch Changes

- [#272](https://github.com/LeXwDeX/SpecGit/pull/272) [`24c0c36`](https://github.com/LeXwDeX/SpecGit/commit/24c0c364346759244cb3837fcd57e8f9456c2222) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Document the `gitlab-mirror` remote as the GitLab live-test and release-sync target in AGENTS.md: GitLab live testing and release syncing go through `git@forge.example.com:example-team/specgit.git` (glab-authenticated), and a release counts as done only after `main` and every version tag are pushed to it and verified ([#271](https://github.com/LeXwDeX/SpecGit/issues/271)).

## 1.4.1

### Patch Changes

- [#267](https://github.com/LeXwDeX/SpecGit/pull/267) [`75d2ece`](https://github.com/LeXwDeX/SpecGit/commit/75d2ece43989554ac34c3f0b58a99e6dec01d5c4) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Align the contract docs with the shipped delivery-name behaviour: the
  product-contract bullet in AGENTS.md, the language section of
  `docs/cli.md` (which contradicted its own updated command section), and
  the v1 baseline now all state that a title yielding no ASCII slug never
  falls back to `issue<N>` — bootstrap asks for a kebab-case delivery
  name, and scripted sessions pass `--delivery <slug>`
  ([#263](https://github.com/LeXwDeX/SpecGit/issues/263)). Documentation
  only — no behaviour or machine-contract change.

## 1.4.0

### Minor Changes

- [#261](https://github.com/LeXwDeX/SpecGit/pull/261) [`50b55ac`](https://github.com/LeXwDeX/SpecGit/commit/50b55ac68eaf48eb7b4c61cc10ef5cf9b59843ca) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ## `specgit issue` never invents a delivery name

  - When a title yields no ASCII slug, bootstrap no longer falls back to
    `issue<N>`: an interactive session is asked for a kebab-case delivery
    name (up to three attempts), and a scripted session fails closed with
    `issue_delivery_name_required` pointing at the explicit flag
    ([#246](https://github.com/LeXwDeX/SpecGit/issues/246)).
  - New `--delivery <slug>` flag names the delivery explicitly and wins
    over the derived slug; an invalid value fails with
    `issue_delivery_name_invalid` before any side effect.
  - Resume never asks again: the recorded name is reused as-is. Branch
    syntax is unchanged (`<type>/<issue>-<slug>`), and the machine
    contract (exit codes, `--json` fields) is untouched.

### Patch Changes

- [#261](https://github.com/LeXwDeX/SpecGit/pull/261) [`50b55ac`](https://github.com/LeXwDeX/SpecGit/commit/50b55ac68eaf48eb7b4c61cc10ef5cf9b59843ca) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Land the quality-loop workflow spec at `workflows/quality-loop.md` and
  wire it into the agent guidance: AGENTS.md now cites it under working
  discipline, and the dev loop references its pre-merge REVIEW+FIX rounds
  ([#257](https://github.com/LeXwDeX/SpecGit/issues/257)). Documentation
  only — no behaviour or machine-contract change.

## 1.3.2

### Patch Changes

- [#255](https://github.com/LeXwDeX/SpecGit/pull/255) [`9109351`](https://github.com/LeXwDeX/SpecGit/commit/91093514ba8d5266715709b3feaf18840b3b1a39) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Fix `specgit issue` adoption on GitLab CE: CE issue notes carry no
  `web_url`, and the adapter rejected exactly that normal payload
  ([#252](https://github.com/LeXwDeX/SpecGit/issues/252)). The note deep-link is now derived deterministically from the
  returned id; only a payload carrying neither `web_url` nor an id fails
  closed. Found and verified against a live 19.3.0 CE instance.

## 1.3.1

### Patch Changes

- [#250](https://github.com/LeXwDeX/SpecGit/pull/250) [`5830e56`](https://github.com/LeXwDeX/SpecGit/commit/5830e5610a3f4a0355a9a302a015f1f3f06ed9dd) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Extract the preflight fact into a named, platform-neutral `PreflightFact`
  on the forge port and rename the advisory flag to `versionUnverified`
  ([#247](https://github.com/LeXwDeX/SpecGit/issues/247)). No behaviour or machine-contract change: exit codes, `--json`
  fields, and the `gitlab_version_unverified` diagnostic code are
  untouched. Also untracks review scratch files and hardens `.gitignore`
  so `git add -A` never sweeps local scratch into a delivery.

## 1.3.0

### Minor Changes

- [#244](https://github.com/LeXwDeX/SpecGit/pull/244) [`868f646`](https://github.com/LeXwDeX/SpecGit/commit/868f64683dc0d2c8dc3ed3994c396a8c74eff664) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ## GitLab version window becomes advisory

  - The self-managed GitLab version window (`>= 19.2.4 < 19.4.0`) is no
    longer a hard gate: a version outside it now warns
    (`gitlab_version_unverified`) and evaluation proceeds against the live
    APIs ([#241](https://github.com/LeXwDeX/SpecGit/issues/241)). The fail-closed guarantee moves to behaviour — any API
    that fails or returns unparsable shapes still yields `unknown`
    (exit 3), exactly as before.
  - The retired `gitlab_version_unsupported` diagnostic (exit 3) is
    removed; nothing emits it anymore. The Rebaseline SOP stays and now
    moves the _verified_ marker (retiring the warning) rather than
    unblocking users — see docs/gitlab-support.md.

## 1.2.0

### Minor Changes

- [#239](https://github.com/LeXwDeX/SpecGit/pull/239) [`45cc10b`](https://github.com/LeXwDeX/SpecGit/commit/45cc10b8862673fc382d9e3f0f07b1761fe18147) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ## GitLab 19.3 rebaseline

  - Widen the self-managed GitLab support window from `>= 19.2.4 < 19.3.0`
    to `>= 19.2.4 < 19.4.0` ([#236](https://github.com/LeXwDeX/SpecGit/issues/236)): 19.3 instances such as `forge.example.com`
    (19.3.0 CE, probed live) no longer fail closed with
    `gitlab_version_unsupported` (exit 3) at preflight
  - Evidence chain: release tag anchor `v19.3.0-ee` @ `8f83039b` (tagged
    2026-08-20, protected), Metadata API shape unchanged at the pinned tag,
    fixtures verified unchanged on the live instance, and one real dogfood
    delivery whose `specgit finish` exited 0 on 19.3.0 — see
    [docs/evidence/gitlab-19.3.md](https://github.com/LeXwDeX/SpecGit/blob/d22b8cdbf8d05d0bc7e2ffdbacf0f676beeaf907/docs/evidence/gitlab-19.3.md)
  - Fake-glab test double now enforces GitLab method routing ([#234](https://github.com/LeXwDeX/SpecGit/issues/234)): known
    paths with unrouted verbs return a GitLab-shaped 404, guarding against
    regressions like the [#229](https://github.com/LeXwDeX/SpecGit/issues/229) PATCH-vs-PUT bug

## 1.1.1

### Patch Changes

- [#232](https://github.com/LeXwDeX/SpecGit/pull/232) [`d1b9227`](https://github.com/LeXwDeX/SpecGit/commit/d1b92275f45fffa9ae96e284eeaeeb2c4d098267) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ## GitLab provider

  - Fix `setPipelineGate` to edit the project with `PUT` instead of `PATCH`:
    GitLab's edit-project endpoint is routed for `PUT` only, so every
    pipeline-gate call returned HTTP 404 and `specgit init` could never enable
    branch protection / auto-merge on a declared GitLab origin ([#229](https://github.com/LeXwDeX/SpecGit/issues/229), [#230](https://github.com/LeXwDeX/SpecGit/pull/230))

## 1.1.0

### Minor Changes

- [#223](https://github.com/LeXwDeX/SpecGit/pull/223) [`b4421b4`](https://github.com/LeXwDeX/SpecGit/commit/b4421b42a328f3a0c0e486b2a430af4b8c4bcd56) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ## Agent harness & delivery experience

  - `specgit setup` installs 5 entry points per tool (issue, finish, doctor, pr, status) with new skills for doctor/pr/status diagnostics ([#164](https://github.com/LeXwDeX/SpecGit/issues/164), [#165](https://github.com/LeXwDeX/SpecGit/issues/165))
  - Doctor output now includes actionable fix guidance for each diagnostic code ([#166](https://github.com/LeXwDeX/SpecGit/issues/166))
  - `specgit issue` posts a traceability comment on each bound issue ([#160](https://github.com/LeXwDeX/SpecGit/issues/160), [#161](https://github.com/LeXwDeX/SpecGit/pull/161))
  - Issue help and skill list all 14 conventional title types ([#174](https://github.com/LeXwDeX/SpecGit/issues/174))
  - Managed AGENTS/CLAUDE block now includes agent contract essentials and draft→ready guidance ([#163](https://github.com/LeXwDeX/SpecGit/issues/163), [#176](https://github.com/LeXwDeX/SpecGit/issues/176), [#183](https://github.com/LeXwDeX/SpecGit/issues/183))

  ## JSON envelope

  - All `--json` envelopes carry a top-level `exit` field matching the process exit code ([#167](https://github.com/LeXwDeX/SpecGit/issues/167))
  - `specgit setup --json` reports `assets` (installed entry points) ([#168](https://github.com/LeXwDeX/SpecGit/issues/168))

  ## Behavioral changes

  - `specgit status` without a record now exits 0 with `state: "unbound"` instead of exit 3 ([#175](https://github.com/LeXwDeX/SpecGit/issues/175)). Scripts should branch on the `state` field or `gates.record` failure rather than exit code alone.
  - GitLab: more than 10 pipelines on the same head SHA causes `finish` to fail-closed with `evidence_truncated` (exit 3) instead of fetching unbounded pages ([#187](https://github.com/LeXwDeX/SpecGit/issues/187))

  ## TypeScript API

  - `ForgeProvider` is the canonical port name; `GitHubProvider` remains as a deprecated alias ([#169](https://github.com/LeXwDeX/SpecGit/issues/169))
  - `ForgeReadPort` / `ForgeAdminPort` split for capability-scoped consumers ([#180](https://github.com/LeXwDeX/SpecGit/issues/180))
  - `RepoRef.platform` is now a required `'github' | 'gitlab'` union ([#186](https://github.com/LeXwDeX/SpecGit/issues/186))
  - Custom `ForgeProvider` implementations must include `addIssueComment` ([#160](https://github.com/LeXwDeX/SpecGit/issues/160))
  - `CommandOutcome` union types split per command for narrower narrowing ([#179](https://github.com/LeXwDeX/SpecGit/issues/179))
  - Unified kernel `SpawnContract` replaces per-module duplicates ([#185](https://github.com/LeXwDeX/SpecGit/issues/185))

  ## Internal quality

  - init.ts decomposed into 5 focused sub-modules (849→173 lines orchestrator) ([#171](https://github.com/LeXwDeX/SpecGit/issues/171))
  - ESLint `no-explicit-any` restored to warn, `no-unused-vars` to error ([#172](https://github.com/LeXwDeX/SpecGit/issues/172))
  - Gate identifiers renamed from g1-g9 to semantic names ([#173](https://github.com/LeXwDeX/SpecGit/issues/173))
  - Test doubles renamed to platform-neutral MockForgeProvider ([#219](https://github.com/LeXwDeX/SpecGit/issues/219))
  - Evidence-cast sweep guard + human anti-drift byte locks + init unit tests added ([#213](https://github.com/LeXwDeX/SpecGit/issues/213), [#214](https://github.com/LeXwDeX/SpecGit/issues/214), [#220](https://github.com/LeXwDeX/SpecGit/issues/220))

## 1.0.1

### Patch Changes

- [#153](https://github.com/LeXwDeX/SpecGit/pull/153) [`a48997a`](https://github.com/LeXwDeX/SpecGit/commit/a48997a3ad6571b457ea3c82f38ba4ad059f8327) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Docs: refresh the README for the 1.0 dual-platform release — full English, a Platforms section (GitHub out of the box; self-managed GitLab CE >= 19.2.4 < 19.3.0 via --gitlab-host and glab), npm badge, corrected stale facts (CLI is published; specgit setup shipped with [#7](https://github.com/LeXwDeX/SpecGit/issues/7)), and the glab surface in prerequisites, command table, env vars, and security. Align the linked docs with the shipped dual-platform contract: baseline-v1 non-goals, overview, concepts, glossary, FAQ, agent contract, installation, reference, getting-started, existing-projects, and the skills index.

- [#157](https://github.com/LeXwDeX/SpecGit/pull/157) [`a6e7ab1`](https://github.com/LeXwDeX/SpecGit/commit/a6e7ab16c6454550ec84aa400503d82e1c313d5b) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Fix: scaffolded issue headings no longer carry (required)/(optional) markers — the template meta-information leaked verbatim into created issues (observed on [#152](https://github.com/LeXwDeX/SpecGit/issues/152)) and was copied downstream by LLM authors. Headings are now `## Why` / `## Scope` / `## Acceptance` in both locales (zh: 为什么/范围/验收); a regression test pins every locale marker-free. The deterministic-scaffold boundary ([#77](https://github.com/LeXwDeX/SpecGit/issues/77) adoption) and the PR scaffold are unchanged in shape.

## 1.0.0

### Major Changes

- [#90](https://github.com/LeXwDeX/SpecGit/pull/90) [`b550dc1`](https://github.com/LeXwDeX/SpecGit/commit/b550dc1c09e0f2a9eceb5d8364e9bd24fb9fd5f6) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - # Public Launch v1.0 ([#73](https://github.com/LeXwDeX/SpecGit/issues/73))

  Promote SpecGit to 1.0.0: the ten-command surface with `setup` public and
  `bind`/`unbind`/`accept` as automation aliases, the exit-code contract,
  `--json` single-document envelope, and fail-closed acceptance evaluator are
  declared stable. The 0.x line closes with 0.7.2; every blocking launch issue
  ([#62](https://github.com/LeXwDeX/SpecGit/issues/62)–[#72](https://github.com/LeXwDeX/SpecGit/issues/72)) is merged and dispositioned, security alert queues are empty, and
  the release-candidate certification path ([#71](https://github.com/LeXwDeX/SpecGit/issues/71)) has exercised build, tarball
  shape, registry reachability, and provenance dry-runs without publishing.

### Minor Changes

- [#82](https://github.com/LeXwDeX/SpecGit/pull/82) [`92fc99a`](https://github.com/LeXwDeX/SpecGit/commit/92fc99a7a21fd89784e358d288cbfe1fcb189e6f) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Establish the coherent public CLI and state contract ([#69](https://github.com/LeXwDeX/SpecGit/issues/69)).

  - The command registry is pinned at exactly ten commands with `setup` public and `bind`/`unbind`/`accept` presented as automation aliases in help; the registry is exported (`COMMAND_NAMES`) and contract-tested against help output and the generated agent surface.
  - `specgit --help` documents the `SPECGIT_GH` and `SPECGIT_GH_TIMEOUT_MS` seams and the full exit-code contract, including the Ctrl-C 130 interruption exception: 130 sits outside the JSON envelope — stdout stays empty (exactly zero documents even under `--json`) and `Interrupted.` goes to stderr. The behavior is centralized in `EXIT_INTERRUPTED` + `emitInterrupted` and pinned by tests.
  - `specgit status` failure exits now match the normative table: exit 3 when the policy is missing/invalid or git cannot be spawned (previously exit 0), while factual mismatches (branch, origin, completeness) remain reported-through-gates with exit 0.
  - Gate-count truth is fixed at eleven (including `sequence`): `GATE_ORDER` is exported, and the finish/accept docstrings and the generated `specgit-finish` skill name all eleven gates.
  - State is classified through a three-tier taxonomy exported from `src/cli/state-taxonomy.ts` (authoritative committed files, derived committed harness, local integration assets) and surfaced in `status --json` as `assets`.
  - The managed AGENTS.md block generated by `init` now covers the whole ten-command surface.

- [#81](https://github.com/LeXwDeX/SpecGit/pull/81) [`00bff6b`](https://github.com/LeXwDeX/SpecGit/commit/00bff6bf01997525c57513f8ee44127296e6c433) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Make `specgit init` non-destructive and governance-preserving ([#62](https://github.com/LeXwDeX/SpecGit/issues/62)).

  - All validation — flag checks, `--gitlab-host` validation, `policy_exists`, and a root-writability preflight — now happens before any filesystem or remote mutation. A rejected init leaves the repository byte-identical.
  - The harness write is error-atomic: mid-sequence failures roll every target back to its pre-write bytes and modes.
  - Existing hooks are merged, never overwritten: `.opencode/hooks.json` user entries and unknown keys are preserved (unparseable files left untouched with a warning), and a user git `pre-push` hook keeps its content with the specgit guard appended inside managed markers. The git hook installs via `git rev-parse --git-path hooks`, so linked worktrees and `core.hooksPath` (husky/lefthook) are respected.
  - `--protect` is now read-modify-write: existing required checks, reviews (including dismissal rules), push restrictions, admin enforcement, and rule booleans are read and preserved, with `SpecGit Acceptance` the only addition. The warned-path fix guidance no longer prints a command that would clear reviews/restrictions.
  - Re-init contract change: `init` with an existing policy exits 2 having written and probed nothing; `--force` rebuilds the policy and refreshes the harness (managed-block drift repair now happens on `--force`).

- [#147](https://github.com/LeXwDeX/SpecGit/pull/147) [`9626786`](https://github.com/LeXwDeX/SpecGit/commit/9626786da3650af77ff8e118862fa0a493913321) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### Language configuration for generated text ([#118](https://github.com/LeXwDeX/SpecGit/issues/118))

  `spec_git/policy.yaml` gains an optional `language` key (`en` default, `zh`
  supported; set with `specgit init --language zh`) that selects the language of
  generated text: the issue-body and draft-PR body scaffolds written by
  `specgit issue`, the managed guidance block injected by `specgit init`, and
  success-path human prose on stderr. `init --force` inherits the existing
  policy's language unless `--language` overrides; unsupported values fail
  closed (`policy_invalid` / `language_invalid`) with the supported set named.

  Branch-slug derivation is now defined for non-ASCII titles under every
  language: any title containing non-ASCII characters derives the numeric
  fallback — issue `#123` bootstraps branch `feat/123-issue123` (delivery
  `issue123`); the former `issue_title_not_english` rejection is gone. ASCII
  titles keep the first-three-words kebab slug.

  The machine contract is never localized, pinned by tests: exit codes,
  `--json` envelope field names, and diagnostic `code` values stay
  English/ASCII in every configuration (and, in 1.0.0, so does diagnostic
  prose — message/fix/warnings, gate and doctor probe lines); closing-reference
  keywords (`Closes #n`), the acceptance workflow YAML, and the guard scripts
  are untouched by the language key. Documented in README, docs/cli.md,
  docs/reference.md, and docs/baseline-v1.md.

  Rides along (docs): release-gates §2 evidence backfill for [#119](https://github.com/LeXwDeX/SpecGit/issues/119)/[#120](https://github.com/LeXwDeX/SpecGit/issues/120)/[#122](https://github.com/LeXwDeX/SpecGit/issues/122)
  and the §1 I3b status cell (E-1), and the §5 defer ruling for the bootstrap
  chain-order hardening (E-3, post-1.0.0 evergreen probe).

- [#81](https://github.com/LeXwDeX/SpecGit/pull/81) [`00bff6b`](https://github.com/LeXwDeX/SpecGit/commit/00bff6bf01997525c57513f8ee44127296e6c433) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Generate a portable acceptance harness for external repositories ([#63](https://github.com/LeXwDeX/SpecGit/issues/63)).

  - `specgit init` now selects the workflow template by repository: the SpecGit repository itself (root package name `specgit`) keeps the local-build template; every other (adopting) repository gets a portable template that installs the published CLI at the exact running version (`specgit@<version>`, no ranges), sets up only Node at the engine floor, parameterizes the adopting repo's remote default branch, and never assumes or invokes the adopting project's toolchain, lockfile, layout, or build. The `--json` envelope reports the choice as `harness.template`.
  - No-CI repositories: init's detection fallback now writes an empty `required_checks` list instead of the unsatisfiable aggregate name "All checks passed" (never a check-run name — it deadlocked the generated wait step and made the verdict impossible). The policy schema accepts the empty list as the no-CI policy; the SpecGit Acceptance job, enforced through branch protection, is the gate. This is a schema widening with rationale documented in `schemas/specgit/schema.yaml`.
  - An unresolvable remote default branch falls back to `main` with a `default_branch_unresolved` warning (same fallback the protection probe already uses).

- [#89](https://github.com/LeXwDeX/SpecGit/pull/89) [`ec2dd29`](https://github.com/LeXwDeX/SpecGit/commit/ec2dd291238199e1d9b18d497d5d2280d324f82e) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### Deterministic draft PR scaffold

  `specgit issue` now opens the draft pull request with a deterministic
  scaffold body instead of a bare closing-keyword list: the `Closes #n`
  line for every bound issue comes first, followed by Why / What changed /
  Evidence / Checklist sections. The renderer is a pure function of the
  bound issues — the same binding always renders the identical body — and
  its placeholders are advisory: closing references remain the only body
  gate, and the section text adds no closing-shaped content of its own.

  The body is written exactly once, at draft creation. Resume and
  `specgit pr` repair bind or adopt the existing PR without touching its
  body, so user edits survive every re-run. The renderer reads none of the
  adopting repository's files: repositories keep full ownership of their
  own pull-request templates (`PULL_REQUEST_TEMPLATE.md` in `.github/`,
  the root, or `docs/`), which GitHub skips anyway when a body is passed
  explicitly.

### Patch Changes

- [#139](https://github.com/LeXwDeX/SpecGit/pull/139) [`7650217`](https://github.com/LeXwDeX/SpecGit/commit/765021722ac5cde0054a29beac75f622dff100ac) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### CI dispositions recorded; auto-merge re-arm re-scoped to after 1.0.0

  Adds the "Known CI dispositions" section to `docs/release-gates.md` — the
  gate-3 record for checks that live outside a delivery PR's own gates: the
  self-hosted-linux leg ([#105](https://github.com/LeXwDeX/SpecGit/issues/105), retirement line), the version-PR auto-merge
  arm-off ([#107](https://github.com/LeXwDeX/SpecGit/issues/107)), the GHAS dynamic-workflow exemption ([#109](https://github.com/LeXwDeX/SpecGit/issues/109)), and Validate
  Release Tracking's event-gate semantics ([#110](https://github.com/LeXwDeX/SpecGit/issues/110): runs only on `pull_request`
  and `merge_group`, skipped on main-push runs by design; its green predicate
  is read on the PR or merge-group run at the threshold). The re-arm comment
  in `release-prepare.yml` now names the actual decision — re-evaluated after
  1.0.0 ships (user ruling 2026-08-20) — replacing the satisfied-but-unmet
  rc.1 condition. Both changes are pinned red-first in
  `test/specgit/release-gates.test.ts` and `test/docs-consistency.test.ts`.

- [#133](https://github.com/LeXwDeX/SpecGit/pull/133) [`7d83c7e`](https://github.com/LeXwDeX/SpecGit/commit/7d83c7eaff76b461f6f7bfb81da6049884fbd461) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### Evidence-completeness rule I3b: fail closed on silently truncated evidence lists ([#120](https://github.com/LeXwDeX/SpecGit/issues/120))

  Closes [#120](https://github.com/LeXwDeX/SpecGit/issues/120). The fail-closed promise had one branch implemented — errors
  (ungatherable evidence ⇒ exit 3) — and one unwritten: silent
  incompleteness. `getOpenIssueNumbers` fetched a single search page of 100
  while the same provider paginated `getCheckRuns`: with `ordered_issues:
true` and more than 100 open issues, an earlier open issue on page 2 was
  invisible to the sequence gate and a delivery could exit 0 over a
  violated policy; same-title adoption missed adoptable issues beyond
  page 1.

  - The rule is now contract, written as the second fail-closed branch in
    [docs/baseline-v1.md](https://github.com/LeXwDeX/SpecGit/blob/d22b8cdbf8d05d0bc7e2ffdbacf0f676beeaf907/docs/baseline-v1.md): every list-shaped
    evidence input is paginated to exhaustion or signals truncation, and a
    truncation signal degrades the verdict to `unknown`
    (`evidence_truncated`, exit 3) — never a complete-evidence exit 1.
  - `getOpenIssueNumbers` pages the issue search to exhaustion
    (per_page=100, deduplicated across page-boundary shifts);
    `incomplete_results: true` and the 1000-result search cap (10 full
    pages) fail `evidence_truncated`. `getCheckRuns` now signals
    truncation at its 10-page cap instead of returning a possibly partial
    list. The sequence gate and issue adoption consume the complete list
    through the same seam; the provider port documents the completeness
    contract (`ok` means exhausted).
  - `specgit pr` discovery stays as-is, disclosed: its bounded probe
    refuses on zero/several matches, so truncation cannot flip an outcome
    (≥2 always refuses with the candidate list).
  - The GitLab provider plan's `rel="next"` continuation
    ([docs/gitlab-support.md](https://github.com/LeXwDeX/SpecGit/blob/d22b8cdbf8d05d0bc7e2ffdbacf0f676beeaf907/docs/gitlab-support.md)) is confirmed to
    carry the same rule from day one: continuation to exhaustion, full
    page without a usable link ⇒ `evidence_truncated`, exit 3.
  - TDD: a >100-issues scripted-provider fixture pins the sequence gate's
    false pass before the fix (red: 5 failed / 115 passed) and the correct
    complete-evidence rejection after; revert-verified (src/ reverted ⇒
    the same 5 reds return). Gates table, sequence semantics, provider
    seam rules, and `issue` diagnostics updated in docs.

- [#144](https://github.com/LeXwDeX/SpecGit/pull/144) [`0eff38c`](https://github.com/LeXwDeX/SpecGit/commit/0eff38cb7516eee8637b28cf6414ebbcf4def216) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### GitLab checks-gate semantics: allow_failure truth and the Free-tier requiredChecks ([#116](https://github.com/LeXwDeX/SpecGit/issues/116))

  Decided per D-4″ (job-level truth + pipeline-level verdict) and pinned by
  new ledger rows 25/26 (`docs/evidence/gitlab-19.2.md`, anchored at
  `v19.2.4-ee`):

  - `CheckRunInfo.allowFailure?` (provider port): a GitLab `allow_failure`
    job reports its truthful `conclusion: 'failure'` with the platform
    boolean, and the checks gate passes the run per pipeline semantics —
    a failed `allow_failure` job keeps the pipeline green (ledger row 17).
    Failure only: every other conclusion (cancelled, …) still fails,
    allowed or not. The GitHub adapter never sets the flag, so GitHub
    verdicts are byte-for-byte unchanged.
  - `GlabProvider#getCheckRuns` maps the full job-status vocabulary
    (pinned "Job status values" list): final states complete the run
    (`success`/'success', `failed`/'failure', `canceled`/'cancelled'),
    `skipped` jobs contribute no check-run at all (intentionally not run —
    a required name reads `checks_missing`), `manual` and every other
    non-final status stay pending (fail-closed). Retried jobs stay omitted
    (`include_retried` never passed, row 16).
  - `GlabProvider` gains a `requiredChecks` constructor option (the
    policy's list): `getBranchProtection`/`enableBranchProtection` now
    report the **verified pipeline-gate intersection** — the policy names
    that exist as CI job names of the branch's latest pipeline
    (`?ref=` filter, `order_by` id `desc` default — row 25) when
    `only_allow_merge_if_pipeline_succeeds` is on; off ⇒ `[]`. The
    Ultimate-only status-checks primitive is never touched (row 22), and
    without the policy injected the list stays honestly empty.
  - Open sub-mappings resolved in the ledger: `manual`⇒pending,
    `skipped`⇒absent (rationale recorded); the `WIP:`-prefix deferral is
    re-affirmed.
  - Unit tests pin the whole mapping table (allow_failure / retry /
    locked / skipped) and the intersection (gate on/off, no pipeline,
    slash-ref encoding, rename fail-closed, witness pagination I3b);
    existing GitHub checks-gate tests are unchanged and green.

  Not routed: evaluation still runs the gh path (`gitlab_unsupported`
  guard) until [#117](https://github.com/LeXwDeX/SpecGit/issues/117).

- [#146](https://github.com/LeXwDeX/SpecGit/pull/146) [`8f89a63`](https://github.com/LeXwDeX/SpecGit/commit/8f89a630343a8058feee5a1c815a1163a0e1b664) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### GitLab evaluation routing, e2e variant, and the nested-group dogfood ([#117](https://github.com/LeXwDeX/SpecGit/issues/117))

  The Phase-2 routing slice: a declared GitLab origin is now SERVED, not
  just recognized.

  - New `PlatformRoutingProvider` (`src/providers/routing.ts`) at the
    production composition (`src/cli/wiring.ts`): one provider for the
    commands, dispatching every call on the ref's platform marker ([#112](https://github.com/LeXwDeX/SpecGit/issues/112))
    — GitLab-declared refs to `GlabProvider` (constructed lazily with the
    declared hostname and the policy's `required_checks`, per [#116](https://github.com/LeXwDeX/SpecGit/issues/116)),
    everything else to the gh adapter. `preflight()` follows the delivery
    origin's resolved platform. The [#112](https://github.com/LeXwDeX/SpecGit/issues/112) invariant "no gh call ever sees
    a group/subgroup ref" moves from the retired `requireGithubRoute`
    guard into the dispatch (pinned by
    `test/specgit/routing-provider.test.ts` and the offline e2e's
    git-and-glab-only PATH).
  - `specgit finish` on a declared GitLab origin evaluates all eleven
    gates through glab (the origin gate passes the platform-marked ref;
    the closing gate already parses the GitLab dialect since [#115](https://github.com/LeXwDeX/SpecGit/issues/115)).
    Undeclared `gitlab`-looking hosts and too-deep paths still fail
    `gitlab_unsupported` at parse level.
  - `specgit init` on gitlab mode writes every platform-neutral harness
    asset but NO GitHub Actions workflow (`gitlab_harness_pending`
    warning; `harness: { template: 'gitlab-pending' }`) — the repo
    carries its own `.gitlab-ci.yml`, whose top-level job keys init
    detects as required checks.
  - `specgit doctor`'s provider probes follow the platform (envelope keys
    `gh_present`/`gh_authenticated` stay; `glab_missing` /
    `glab_unauthenticated` map onto them).
  - e2e: `external-repo-fixture.ts` gains the GitLab variant
    (`makeGitlabExternalRepo` — nested-group origin, pushable bare
    remote, own `.gitlab-ci.yml`); `gitlab-delivery.e2e.test.ts` proves
    the full delivery story offline on recorded payload shapes from
    `test/specgit-e2e/fixtures/gitlab/` (init → issue/MR bootstrap with
    the `Draft: ` prefix and the deterministic scaffold → finish exit 0,
    all gates green, zero gh reachable).
  - Dogfood evidence (GA gate 4): a real nested-group delivery on
    forge.example.com 19.2.4 CE with `specgit finish` exit 0 — archived in
    [docs/release-gates.md](https://github.com/LeXwDeX/SpecGit/blob/d22b8cdbf8d05d0bc7e2ffdbacf0f676beeaf907/docs/release-gates.md) GA-4 and
    [docs/evidence/gitlab-19.2.md](https://github.com/LeXwDeX/SpecGit/blob/d22b8cdbf8d05d0bc7e2ffdbacf0f676beeaf907/docs/evidence/gitlab-19.2.md);
    FU-5 (read-only project access token) applied as the CI-side glab
    credential.
  - GitHub-side zero regression: the GitHub paths are byte-unaffected
    (router dispatch is a no-op for github refs; gh tests unchanged).

- [#101](https://github.com/LeXwDeX/SpecGit/pull/101) [`3f937b1`](https://github.com/LeXwDeX/SpecGit/commit/3f937b13b766f35f0ddb51bd2f6fb45145ecd2a1) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### GitLab evidence gates: committed ledger, version-qualified policy, nested-origin diagnostic accuracy

  Closes the GitLab evidence-gate delivery ([#93](https://github.com/LeXwDeX/SpecGit/issues/93)–[#100](https://github.com/LeXwDeX/SpecGit/issues/100)). No provider code — the
  only production change is a bounded diagnostic fix; everything else is
  committed evidence and version-qualified documentation.

  - Nested-group GitLab origins (`group/subgroup/project`, depth ≥ 2) on a
    declared host or a `*gitlab*` host now report `gitlab_unsupported` with
    platform-neutral fix text instead of `origin_unresolvable` with
    GitHub-pointing advice ([#95](https://github.com/LeXwDeX/SpecGit/issues/95)). GitHub parsing, suffix-spoof hardening, and
    the explicit-port fail-closed rejection are unchanged.
  - New committed evidence ledger `docs/evidence/gitlab-19.2.md`: every GitLab/
    glab behavioral claim pinned to an official anchor (docs.gitlab.com,
    gitlab-org/gitlab @ `v19.2.4-ee`, gitlab-org/cli @ `v1.113.0`) with CE
    applicability, confidence, and status; the unprobed CI-job-token live cell
    is recorded as BLOCKED-live-cell, never invented ([#94](https://github.com/LeXwDeX/SpecGit/issues/94), [#96](https://github.com/LeXwDeX/SpecGit/issues/96), [#97](https://github.com/LeXwDeX/SpecGit/issues/97), [#99](https://github.com/LeXwDeX/SpecGit/issues/99)).
  - `docs/gitlab-support.md` rewritten version-qualified: self-managed support
    exactly `>= 19.2.4 < 19.3.0` CE/Free (fail-closed outside; GitLab.com by
    capability probing), the `-ee` channel-marker comparison rule, glab floor
    1.113.0, planned `SPECGIT_GLAB`/`SPECGIT_GLAB_TIMEOUT_MS`, the full
    12-method provider map including `getOpenIssueNumbers`, and the Phase-2
    selection rule — only a `providers.yaml` declaration grants GitLab;
    `classifyPlatform` never grants capability ([#100](https://github.com/LeXwDeX/SpecGit/issues/100)).
  - `docs/reference.md` (`gitlab.insecure_ssl` per-host semantics, nested-group
    classification) and `docs/troubleshooting.md` (`gitlab_unsupported`)
    version-qualified against the ledger.
  - Redacted GitLab 19.2.4 CE API payload fixtures committed under
    `test/specgit-e2e/fixtures/gitlab/` (data only; two-pass redaction, no
    tokens, no PII) for the future adapter's contract tests ([#96](https://github.com/LeXwDeX/SpecGit/issues/96)).

- [#143](https://github.com/LeXwDeX/SpecGit/pull/143) [`0124770`](https://github.com/LeXwDeX/SpecGit/commit/0124770d319fe846541f497cd631cbbb56ee843b) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### GlabProvider: the 12-method GitLab mirror ([#114](https://github.com/LeXwDeX/SpecGit/issues/114))

  Implements `GlabProvider` (`src/providers/gitlab/glab-cli.ts`) — the
  second `GitHubProvider` adapter, mirroring the gh adapter method-for-method
  through the `glab` CLI: per-host auth (`glab auth status --hostname`), every
  api call host-scoped, `SPECGIT_GLAB`/`SPECGIT_GLAB_TIMEOUT_MS` honored
  (timeout ⇒ `glab_transport`, exit 3), version discovery via
  `glab api /metadata` with the `>= 19.2.4 < 19.3.0` self-managed window
  (`gitlab_version_unsupported` outside; GitLab.com never version-pinned),
  offset pagination to exhaustion with the I3b completeness guard
  (`evidence_truncated` at the cap), `createDraftPr` via the REST create with
  the `Draft: ` title prefix and `iid`/`web_url` JSON mapping (zero stdout
  scraping), `listOpenPrsByHead` via the MR-list `source_branch` filter
  (pinned FU-4, ledger row 24 — all 12 map cells now anchored), project
  identity verified by `path_with_namespace` against rename redirects (row 5),
  and tokens never read, stored, or logged. Read endpoints plus exactly the
  four documented write endpoints (issues, merge_requests,
  protected_branches, project PATCH). The shared CLI transport (spawn seam,
  shebang resolution, sanitization) moved to
  `src/providers/cli-spawn.ts`; the GitHub adapter re-exports it unchanged.
  Scripted-glab contract tests mirror `gh-provider.test.ts` across all
  methods (success / unauthenticated / timeout / bad JSON / pagination >100),
  and the provider contract test pins the adapter to
  `GITHUB_PROVIDER_MEMBERS`. Not routed: evaluation stays gh-only until the
  Phase-2 routing slices ([#115](https://github.com/LeXwDeX/SpecGit/issues/115)/[#116](https://github.com/LeXwDeX/SpecGit/issues/116)) — the `gitlab_unsupported` guard holds.

- [#130](https://github.com/LeXwDeX/SpecGit/pull/130) [`824d5f8`](https://github.com/LeXwDeX/SpecGit/commit/824d5f8afd01ef168272c5eb9ac64f454bebe6a7) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### init detection trust boundary: only PR-triggered workflows become required checks ([#121](https://github.com/LeXwDeX/SpecGit/issues/121))

  Closes [#121](https://github.com/LeXwDeX/SpecGit/issues/121). The required-checks detection predicate classified any
  non-`workflow_dispatch` workflow as PR-running, so push-triggered deploy
  workflows with branch filters and scheduled jobs landed in
  `policy.required_checks` at `specgit init`. Those checks never report on a
  PR head — permanent `checks_missing`, every delivery exits 1 forever — and
  the "never weaken the policy" iron rule made the only correct repair a
  forbidden act. Stillborn harness for affected repo classes.

  - `src/cli/detect-checks.ts`: classification is trigger-inclusion now — a
    workflow contributes required-check candidates only when its triggers
    include `pull_request` or `pull_request_target` (both report check runs
    on a PR head). An omitted `on` key keeps GitHub's default triggers
    (push and pull_request) and still qualifies. Push (filtered or not),
    schedule, dispatch, and every other trigger never qualify.
  - `specgit init` warns (`checks_not_pr_visible`) when workflows with jobs
    but no PR trigger exist, lists them in `detected.nonPrWorkflows`, and
    the fix text names the legitimate repairs: explicit `--required-check`
    for a job that genuinely reports on PR heads, and `init --force`
    re-detection after CI changes.
  - Iron rule re-worded in the docs to distinguish **weakening a true
    policy** (forbidden) from **correcting a wrong-at-birth one**
    (required): docs/cli.md (detection trust boundary), docs/reference.md
    (wrong at birth vs weakening), docs/troubleshooting.md (`checks_missing`
    structural cause), docs/baseline-v1.md (non-goal wording).
  - TDD: init fixture with push-filtered + schedule + `pull_request`
    workflows pins the classification, the warning, and the envelope;
    `pull_request_target` and trigger-less workflows pinned as qualifying;
    dispatch-only workflows now surface in `nonPrWorkflows` too.

- [#60](https://github.com/LeXwDeX/SpecGit/pull/60) [`22b5bbd`](https://github.com/LeXwDeX/SpecGit/commit/22b5bbd1759819ad48e5222064b080f5041b0222) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### Attributed timeout diagnostics (`gh_timeout`)

  A `gh` call that exceeds its time budget (default 15 s) now fails with the
  dedicated `gh_timeout` code instead of the generic `gh_transport`, and the
  fix names the three likely causes in order — network reachability
  (`curl -sI https://api.github.com`), a GitHub incident (githubstatus.com),
  or a genuinely slow call — plus the knob: `SPECGIT_GH_TIMEOUT_MS`
  (milliseconds) raises the per-call budget for every `gh` invocation SpecGit
  spawns.

- [#145](https://github.com/LeXwDeX/SpecGit/pull/145) [`e5d6233`](https://github.com/LeXwDeX/SpecGit/commit/e5d6233258a65bf06daec895c6a5b66c8912550c) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### Matrix results snapshot re-pinned to an actual run ([#88](https://github.com/LeXwDeX/SpecGit/issues/88) finding 1, 88-1)

  `test/specgit-e2e/MATRIX.md` 'Results' is now the snapshot of record:
  every count is an actual suite run pinned to one platform and one
  commit — Local (darwin arm64, Node v26.7.0) at `0eff38c`: `Tests 797
passed | 1 skipped (798)` across `43` files, matrix-layer files
  `external-matrix` 3 passed and `install-smoke` 6 passed | 1 opt-in
  skip. This retires the drifted 502/599/600 counts that coexisted in
  docs and delivery prose since Wave 4A; the refresh rule is re-run and
  re-pin all three facts (count, platform, commit). The CI note now
  records the workflow facts since `4df0ae0`: 20-minute test-job timeout
  (was 15) and windows-pwsh `VITEST_MAX_WORKERS=1` (was 2; linux/macos
  run 4). Findings 4 and 6 of [#88](https://github.com/LeXwDeX/SpecGit/issues/88) shipped earlier ([#137](https://github.com/LeXwDeX/SpecGit/pull/137), [#134](https://github.com/LeXwDeX/SpecGit/pull/134)).

- [#142](https://github.com/LeXwDeX/SpecGit/pull/142) [`d8a5fb3`](https://github.com/LeXwDeX/SpecGit/commit/d8a5fb3ba95f91baa2e06fe6aada0d12ed314ef8) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### Merged-lineage anchor validation ([#76](https://github.com/LeXwDeX/SpecGit/issues/76))

  Closes [#76](https://github.com/LeXwDeX/SpecGit/issues/76). The merged-delivery lineage gate passed the provider's
  `merge_commit_sha` to `git merge-base --is-ancestor` as any non-empty
  string. GitHub normally reports a hex object id, but nothing enforced
  that: a malformed value rode git's opaque exit-128 path to fail closed
  with an unclassified error, and a ref-like value (`origin/main`) was
  resolved by git as a ref — silently accepted as a lineage anchor.

  - `GitPort.headContains` now validates the anchor as a full hex object
    id (40 hex chars for sha1 repositories, 64 for sha256) before any git
    invocation. A non-hex anchor — empty, whitespace, padded,
    ref-like, abbreviated, wrong length — fails closed as
    `merged_lineage_unavailable` without invoking git, so the diagnostic
    is classified at the port, not recovered from a git error.
  - Containment behavior is unchanged for valid anchors: exit 0 remains
    contained, exit 1 remains a decisive not-contained, unknown objects
    still fail closed.
  - Port-level tests pin both directions: 40- and 64-hex anchors reach
    git unchanged (spawn-spy asserts the exact `merge-base` argv), and
    the malformed matrix (empty, whitespace, ref-like, abbreviated,
    39/41/63/65-length) is rejected with zero git invocations; a
    real-repository regression proves `origin/main` is never resolved as
    a ref.

- [#136](https://github.com/LeXwDeX/SpecGit/pull/136) [`e75739a`](https://github.com/LeXwDeX/SpecGit/commit/e75739ac35571e1d595254d41e391bf4269ba0c3) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### Nested-group origins on declared hosts resolve; platform routing reads providers.yaml ([#112](https://github.com/LeXwDeX/SpecGit/issues/112))

  Closes [#112](https://github.com/LeXwDeX/SpecGit/issues/112). rc.1 correctly classified nested-group GitLab origins as
  `gitlab_unsupported` ([#95](https://github.com/LeXwDeX/SpecGit/issues/95)) — a diagnostic, not capability. The GA gate
  needs `specgit finish` exit 0 on a real nested-group GitLab delivery,
  which starts with the origin grammar accepting depth-2-plus paths on
  declared hosts and platform selection routing through the committed
  `spec_git/providers.yaml` declaration.

  - `src/gitfacts/origin.ts`: on a **declared** host (and only there —
    the `*gitlab*` substring heuristic never resolves a ref, so no
    substring match grants capability), `parseRepoRef` now accepts
    `group[/subgroup…]/project` paths at depth 2–5, URL-encoded `%2F`
    separators included (both letter cases; any other percent-escape
    fails closed), on all three origin forms (https, ssh URL, scp-like).
    The resolved ref carries the full group path as its owner plus a
    `gitlab` platform marker — reachable solely through the declaration.
    A well-formed path deeper than 5 segments fails closed as
    `gitlab_unsupported` naming the bound; malformed paths, depth-1
    paths, and the scp port-intent shape keep `origin_unresolvable`.
    The GitHub three-form truth table is pinned unchanged (no nested
    paths, no `%2F` decoding on `github.com`).
  - Platform routing ([#100](https://github.com/LeXwDeX/SpecGit/issues/100) selection rule, seam implemented): the new
    `requireGithubRoute` guard is the one seam decision — a ref marked
    `gitlab` fails closed `gitlab_unsupported` with declaration-aware
    text (factual, exit 1: the declaration and grammar are accepted, the
    glab provider is not implemented yet). The evaluator's origin gate
    (G5) and the production CLI wiring (every gh-backed command: `issue`,
    `pr`, `finish`, `status`, `doctor`, `init`) route through it, so no
    `gh` call ever sees a group/subgroup ref; `classifyPlatform` stays
    diagnostics-only.
  - Docs: `docs/reference.md` G5 paragraph documents the accepted forms
    and the routing rule; `docs/gitlab-support.md` current-behavior and
    Phase-2 selection-rule sections updated; `docs/cli.md` platform-mode
    paragraph aligned; evidence ledger row 4 updated from live-cell-only
    to grammar-implemented (API-side `%2F` addressing stays with the
    glab adapter slice).
  - TDD: origin grammar truth table (depth 2–5 × three forms, `%2F`
    decode, depth bound, escape rejection, heuristic/undeclared/github
    pins, spoof corpus) and evaluator routing pins (origin gate failure,
    provider never invoked) — red-first with mutation revert-checks
    recorded (decode removal and depth-bound removal re-redden the
    origin suite; routing removal re-reddens the evaluator suite).

- [#127](https://github.com/LeXwDeX/SpecGit/pull/127) [`99d5e73`](https://github.com/LeXwDeX/SpecGit/commit/99d5e7300514eee96d6c9441612ace42ac382479) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### CI: drop the deprecated magic-nix-cache step from Nix Flake Validation

  Removes the pinned `DeterminateSystems/magic-nix-cache-action@…# v14` step
  from the `nix-flake-validate` job in `.github/workflows/ci.yml` ([#85](https://github.com/LeXwDeX/SpecGit/issues/85), W0′
  decision: repair option). magic-nix-cache is deprecated upstream and its
  FlakeHub registration path fails intermittently from external decay,
  red-noising Nix-touching runs without any product regression (observed on
  main run [32313535281](https://github.com/LeXwDeX/SpecGit/actions/runs/32313535281);
  green again by luck on run 32349155015). The job now builds cold on the
  ephemeral runner store — `nix build`'s sandboxed pnpm fetch needs no cache
  backend, and `spec_git/policy.yaml` is untouched.

  `test/ci-workflows.test.ts` pins the repair: no workflow may reference
  magic-nix-cache again (red-first: the pin failed on the pre-change tree).

- [#134](https://github.com/LeXwDeX/SpecGit/pull/134) [`efe3b72`](https://github.com/LeXwDeX/SpecGit/commit/efe3b7225e7d73cde96d74f3342cb83d6069597c) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### Explicit-port origin classification: default ports in, non-default declared ([#78](https://github.com/LeXwDeX/SpecGit/issues/78))

  Closes [#78](https://github.com/LeXwDeX/SpecGit/issues/78) (absorbing facets 2 and 6 of [#88](https://github.com/LeXwDeX/SpecGit/issues/88) per the W1′ wave anchor).
  Legitimate remotes such as `ssh://git@github.com:22/owner/repo.git` failed
  with `origin_unresolvable`; explicit ports equal to the scheme default now
  classify identically to the portless form, without reopening the spoofing
  surface (userinfo, path, query, host-suffix).

  - `src/gitfacts/origin.ts`: the port rule is one seam decision — a shape's
    effective port (explicit digits, else the scheme default: 443 https,
    22 ssh; scp is implicitly ssh:22) classifies when it equals the scheme
    default, or exactly the port a GitLab declaration names. github.com and
    the `*gitlab*` heuristic never accept non-default ports; a declaration
    may (`--gitlab-host host:port`, persisted as `gitlab.port`), and then
    only that exact host:port classifies. Leading-zero ports normalize with
    WHATWG URL semantics (`:022` is 22); ports 0/65536+/non-digit never
    classify. `extractOriginHost` mirrors the same normalization so the
    whole seam answers one port question one way.
  - 88-6 (g5 folding): the evaluator's origin gate now reports
    `gitlab_unsupported` under its own code (factual, exit 1 — complete
    evidence saying the platform is GitLab) instead of folding every
    failure into `origin_unresolvable` with GitHub-pointing advice;
    `docs/troubleshooting.md`'s stale "(exit 3)" claim aligned to the
    implemented contract.
  - 88-2 (init seam): `specgit init`'s regex host extractor is replaced by
    the structural `extractOriginHost` seam — the host never carries
    userinfo or port digits, the explicit port is captured separately — so
    `ssh://git@github.com:22/...` platform-resolves to github and
    `--gitlab-host` validates host and port against the origin endpoint
    (both directions, with the fix naming the `host:port` grammar). The
    TTY-question path persists the port for non-default-port origins.
  - TDD: port truth table + spoof corpus in `test/specgit/origin.test.ts`
    (default ports in, `:8443` undeclared still rejected, declared
    host:port exact-match, malformed declarations fail closed), evaluator
    case `gitlab_unsupported` in `test/specgit/acceptance.test.ts`, init
    tests for the seam and declaration grammar; every slice red-first with
    a mutation revert-check recorded in the PR.

- [#135](https://github.com/LeXwDeX/SpecGit/pull/135) [`15ce8ef`](https://github.com/LeXwDeX/SpecGit/commit/15ce8efc41c48f828a09fd481f853420db886b3d) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### Provider adapter home: src/providers/github (zero-behavior move)

  Translates the GitHub adapter to the neutral per-platform home ([#113](https://github.com/LeXwDeX/SpecGit/issues/113),
  Phase-2 entry of the GitLab roadmap). `src/github/gh-cli.ts` and
  `src/github/protection-merge.ts` move verbatim to
  `src/providers/github/` (the only edit inside the moved files is three
  relative import specifiers); `src/github/port.ts` — the `GitHubProvider`
  port and its fact types — stays where the [#80](https://github.com/LeXwDeX/SpecGit/issues/80) compatibility policy pins
  it.

  - **Zero regression by construction:** the legacy `src/github/gh-cli.ts`
    and `src/github/protection-merge.ts` paths remain as stable alias
    modules (`export *` from the canonical home), so the existing GitHub
    suite passes **without editing a single test file** — verified as
    identical counts before and after (651 passed | 1 skipped).
  - **Production imports repointed:** `src/index.ts` and `src/cli/wiring.ts`
    now import `GhCliGitHubProvider` from the canonical home; the public
    API surface is unchanged (same exported names, same types).
  - **Contract tests extended ([#80](https://github.com/LeXwDeX/SpecGit/issues/80)):** the provider-port contract test now
    pins the canonical home — `GhCliGitHubProvider` implements
    `GITHUB_PROVIDER_MEMBERS` from `src/providers/github/gh-cli.ts`, the
    legacy alias modules re-export the _same_ class and functions (identity,
    never copies), and the public API re-exports the canonical
    implementation.

- [#129](https://github.com/LeXwDeX/SpecGit/pull/129) [`d99b09a`](https://github.com/LeXwDeX/SpecGit/commit/d99b09a522ee8b3a6603046a00eb9d36be6b05ec) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### Provider port-compatibility contract committed: policy, inventories, contract tests, full port vocabulary

  Keeps the provider ports compatible as the seams evolve ([#80](https://github.com/LeXwDeX/SpecGit/issues/80)). The two TS
  seams behind the provider contract — `GitPort` (`src/gitfacts/port.ts`) and
  `GitHubProvider` (`src/github/port.ts`) — now carry a written compatibility
  policy (`docs/providers.md`): required-versus-optional member rules (ports
  have only required members; optional members exist only on evidence facts
  and must define their fallback — `IssueFact.title`'s adoption fallback is
  pinned), a three-step deprecation path, and tracking obligations for the
  future glab adapter and every test double.

  - **Member inventories live beside the ports** (`GIT_PORT_MEMBERS`,
    `GITHUB_PROVIDER_MEMBERS`) and are compile-checked with
    `satisfies Record<keyof <Port>, true>`: port and inventory cannot drift
    in either direction under `tsc`.
  - **Contract tests** (`test/specgit/provider-port-contract.test.ts`) hold
    every in-tree implementation to the same port shape —
    `GhCliGitHubProvider`, `LocalGitAdapter`, `MockGitHubProvider`,
    `makeGhProvider`, `makeGitPort` — one assertion per implementer for full
    red attribution, plus a doc-sync test pinning `docs/providers.md`'s
    inventory tables to the exported lists member-for-member.
  - **Deliberate proof (recorded in PR [#129](https://github.com/LeXwDeX/SpecGit/pull/129))**: temporarily adding the
    required member `__contractProbe()` to both ports went red everywhere it
    must — `tsc` at every src implementer and both inventory checks (6
    errors); after propagating the probe into the inventories, the contract
    test went red naming all five implementers plus its own fixture and the
    doc-sync (7/9). Reverted; all green.
  - **Real drift found and fixed on first run**: `makeGhProvider`
    (`test/specgit-cli/helpers.ts`) was missing `getOpenIssueNumbers` —
    invisible until now because no gate typechecks `test/`. The double now
    implements it (scriptable via `openIssueNumbers`, default `ok([])`,
    matching `MockGitHubProvider`).
  - **Export completion**: the public API (`src/index.ts`) now carries the
    full port vocabulary — the stable port names `GitPort`/`GitHubProvider`
    plus `GitWritePort`, `BranchCheckout`, `BranchProtectionFact`,
    `RepoAutomergeFact`, and both member inventories — so an alternate
    provider can be written against the public API alone.

- [#123](https://github.com/LeXwDeX/SpecGit/pull/123) [`f484b76`](https://github.com/LeXwDeX/SpecGit/commit/f484b76b7ae9f731fa27c81a4bd3641a338f87f5) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### Release gates committed: invariant core, red-line closure list, GA completion vocabulary

  Documents the 1.0.0 definition of done in `docs/release-gates.md` ([#108](https://github.com/LeXwDeX/SpecGit/issues/108)),
  superseding the session-local release-order plan. The document carries the
  provider-neutral, falsifiable invariant core I0–I5 (I3a implemented; I3b in
  flight via [#120](https://github.com/LeXwDeX/SpecGit/issues/120)), the red-line closure checklist for the four 1.0 blockers
  ([#119](https://github.com/LeXwDeX/SpecGit/issues/119) duplicate check-run semantics, [#120](https://github.com/LeXwDeX/SpecGit/issues/120) evidence completeness, [#121](https://github.com/LeXwDeX/SpecGit/issues/121) detection
  trust boundary, [#122](https://github.com/LeXwDeX/SpecGit/issues/122) draft verdict dimension) with evidence slots, the GA five
  gates as the only authoritative completion vocabulary (G-FINAL subsumed), the
  gate-7 protocol (`workflow_dispatch` acceptance run on the release tag, run
  URL archived), and the growth discipline (every ticket cites an invariant or a
  seam; otherwise an explicit accept-or-defer — first exercised by [#118](https://github.com/LeXwDeX/SpecGit/issues/118),
  deferred-to-last).

  Riding the same slice, per the wave brief:

  - **F-1 micro docs fix**: `AGENTS.md` and `docs/baseline-v1.md` no longer
    assert a GitHub-only v1 scope; both now carry the incremental dual-platform
    narrative ratified in `docs/gitlab-support.md` (D-1=A).
  - **PR template time bomb defused**: `.github/PULL_REQUEST_TEMPLATE.md` no
    longer carries the literal `Closes #123` — the placeholder is now
    `Closes #<issue-number>`, so an unedited template can never auto-close a
    real issue.
  - `test/docs-consistency.test.ts` pins all of the above (red-first: all four
    assertions failed on the pre-change tree).

- [#140](https://github.com/LeXwDeX/SpecGit/pull/140) [`61833f4`](https://github.com/LeXwDeX/SpecGit/commit/61833f4ccb93f87925bdb79afb634d7d0212ce90) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### Same-title adoption: title-carrying scan, scaffold disambiguation, bounded probe cost ([#77](https://github.com/LeXwDeX/SpecGit/issues/77))

  Closes [#77](https://github.com/LeXwDeX/SpecGit/issues/77). The bootstrap adoption probe — the remotely discoverable
  idempotency marker that lets `specgit issue` adopt an issue a previous
  run created but failed to record — had three defects in one mechanism:
  **trust** (an unrelated pre-existing open issue with the same title was
  silently adopted and bound), **coverage** (adoption read titles through
  a per-issue `getIssue` fan-out over the open list), and **cost** (every
  bootstrap with a pending title argument cost O(open issues) provider
  calls). The completeness face (paginate-or-exit-3 across all list
  consumers) landed with [#120](https://github.com/LeXwDeX/SpecGit/issues/120); this delivery closes the adoption face.

  - New required port member `getOpenIssues` (`OpenIssueFact`: number,
    optional title/body): one paginated title-carrying search — complete
    to exhaustion under the [#120](https://github.com/LeXwDeX/SpecGit/issues/120) I3b contract, `evidence_truncated` on
    `incomplete_results` or the 1000-result cap — replaces the per-issue
    fan-out. `getOpenIssueNumbers` derives from the same scan: one
    pagination implementation, one completeness contract. Probe cost is
    bounded by pages, not open-issue count; a provider-level call-budget
    test pins it (250 open issues ⇒ 3 search calls, zero per-issue GETs).
  - Same-title collisions are disambiguated, never silently adopted: a
    single exact-title open match is adopted; multiple matches resolve to
    a sole candidate carrying the deterministic scaffold body this tool
    writes (the boundary an unrelated human issue does not carry); an
    unresolvable collision is the new usage diagnostic
    `issue_title_ambiguous` (exit 2) listing every candidate, with the fix
    to adopt explicitly by number — zero side effects, never a guess.
  - Fail-closed behavior is unchanged and pinned: probe failures pass
    through (exit 3), numeric-only arguments skip the probe, closed
    issues are invisible by construction (the search pins
    `is:issue+is:open`).
  - TDD: red first — disambiguation, >100-open-issues adoption beyond the
    first page, and budget pins failed against the silent-`.shift()`
    probe (12 red), then green via the seam change; the existing
    exactly-once fault-injection suite (lost durability, title drift,
    PR adoption, zero-side-effect drift refusals) migrated to the new
    seam and passes unchanged in behavior.

- [#138](https://github.com/LeXwDeX/SpecGit/pull/138) [`a61780e`](https://github.com/LeXwDeX/SpecGit/commit/a61780ed08df13d3c2255f896bff9c9729617b76) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### CI: retire the never-green self-hosted-linux test leg ([#105](https://github.com/LeXwDeX/SpecGit/issues/105))

  Removes the experimental `test_selfhosted` shadow job
  (`continue-on-error: true`) from `.github/workflows/ci.yml`. The leg was
  never green: every execution since introduction crashed at job
  initialization with zero steps run — the runner container cannot create
  its tool-cache directory (`/home/runner/work/_tool`, permission denied) —
  an infrastructure-side failure no repository change can influence
  ([W1 diagnosis](https://github.com/LeXwDeX/SpecGit/issues/105#issuecomment-5356816362)).
  The GA-1 retirement line (end of W2, user ruling 2026-08-20) was reached
  with the last five consecutive `main` runs red on the leg (through
  `15ce8ef`), so self-hosted coverage leaves the release matrix with the
  rationale recorded on the issue and referenced from
  [docs/release-gates.md](https://github.com/LeXwDeX/SpecGit/blob/d22b8cdbf8d05d0bc7e2ffdbacf0f676beeaf907/docs/release-gates.md) §3. Required checks are
  untouched — hosted `linux-bash`/`macos-bash`/`windows-pwsh` legs stay,
  `spec_git/policy.yaml` unchanged.

  `test/specgit-cli/workflow-security.test.ts` pins the retirement
  red-first: no job may run on the self-hosted pool and no matrix entry may
  carry the self-hosted label or runner (the pin failed on the pre-change
  tree).

- [#126](https://github.com/LeXwDeX/SpecGit/pull/126) [`97056da`](https://github.com/LeXwDeX/SpecGit/commit/97056da796a56f0eb696b47aabf123f4f524c8af) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### Test tree under typecheck; pre-push upgrade keeps trailing user content

  - `tsconfig.test.json` brings the test tree under `tsc` with the same
    strictness as `src/` ([#79](https://github.com/LeXwDeX/SpecGit/issues/79)): `pnpm run typecheck:test` visits every test
    file, the CI "Lint & Type Check" job runs it alongside
    `tsc --noEmit`, and the pre-existing backlog (mock `Evidence` widening,
    a missing `getOpenIssueNumbers` fake, two e2e fixture signatures) is
    fixed in the same change — zero product-semantics changes.
  - Fixing 88-3 of [#88](https://github.com/LeXwDeX/SpecGit/issues/88): `mergeGitPrePush` no longer deletes user content
    that follows `# <<< specgit:end <<<` when upgrading the marker-first
    pre-push layout to the spawnable layout — the rebuild keeps everything
    after the managed region and stays byte-stable on re-merge
    (adversarially reproduced on main by W0′; repro landed beside the
    existing coverage in `test/specgit-cli/harness-merge.test.ts`).

## 1.0.0-rc.1

### Patch Changes

- [#101](https://github.com/LeXwDeX/SpecGit/pull/101) [`3f937b1`](https://github.com/LeXwDeX/SpecGit/commit/3f937b13b766f35f0ddb51bd2f6fb45145ecd2a1) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### GitLab evidence gates: committed ledger, version-qualified policy, nested-origin diagnostic accuracy

  Closes the GitLab evidence-gate delivery ([#93](https://github.com/LeXwDeX/SpecGit/issues/93)–[#100](https://github.com/LeXwDeX/SpecGit/issues/100)). No provider code — the
  only production change is a bounded diagnostic fix; everything else is
  committed evidence and version-qualified documentation.

  - Nested-group GitLab origins (`group/subgroup/project`, depth ≥ 2) on a
    declared host or a `*gitlab*` host now report `gitlab_unsupported` with
    platform-neutral fix text instead of `origin_unresolvable` with
    GitHub-pointing advice ([#95](https://github.com/LeXwDeX/SpecGit/issues/95)). GitHub parsing, suffix-spoof hardening, and
    the explicit-port fail-closed rejection are unchanged.
  - New committed evidence ledger `docs/evidence/gitlab-19.2.md`: every GitLab/
    glab behavioral claim pinned to an official anchor (docs.gitlab.com,
    gitlab-org/gitlab @ `v19.2.4-ee`, gitlab-org/cli @ `v1.113.0`) with CE
    applicability, confidence, and status; the unprobed CI-job-token live cell
    is recorded as BLOCKED-live-cell, never invented ([#94](https://github.com/LeXwDeX/SpecGit/issues/94), [#96](https://github.com/LeXwDeX/SpecGit/issues/96), [#97](https://github.com/LeXwDeX/SpecGit/issues/97), [#99](https://github.com/LeXwDeX/SpecGit/issues/99)).
  - `docs/gitlab-support.md` rewritten version-qualified: self-managed support
    exactly `>= 19.2.4 < 19.3.0` CE/Free (fail-closed outside; GitLab.com by
    capability probing), the `-ee` channel-marker comparison rule, glab floor
    1.113.0, planned `SPECGIT_GLAB`/`SPECGIT_GLAB_TIMEOUT_MS`, the full
    12-method provider map including `getOpenIssueNumbers`, and the Phase-2
    selection rule — only a `providers.yaml` declaration grants GitLab;
    `classifyPlatform` never grants capability ([#100](https://github.com/LeXwDeX/SpecGit/issues/100)).
  - `docs/reference.md` (`gitlab.insecure_ssl` per-host semantics, nested-group
    classification) and `docs/troubleshooting.md` (`gitlab_unsupported`)
    version-qualified against the ledger.
  - Redacted GitLab 19.2.4 CE API payload fixtures committed under
    `test/specgit-e2e/fixtures/gitlab/` (data only; two-pass redaction, no
    tokens, no PII) for the future adapter's contract tests ([#96](https://github.com/LeXwDeX/SpecGit/issues/96)).

## 1.0.0-rc.0

### Major Changes

- # Public Launch v1.0 ([#73](https://github.com/LeXwDeX/SpecGit/issues/73))

  Promote SpecGit to 1.0.0: the ten-command surface with `setup` public and
  `bind`/`unbind`/`accept` as automation aliases, the exit-code contract,
  `--json` single-document envelope, and fail-closed acceptance evaluator are
  declared stable. The 0.x line closes with 0.7.2; every blocking launch issue
  ([#62](https://github.com/LeXwDeX/SpecGit/issues/62)–[#72](https://github.com/LeXwDeX/SpecGit/issues/72)) is merged and dispositioned, security alert queues are empty, and
  the release-candidate certification path ([#71](https://github.com/LeXwDeX/SpecGit/issues/71)) has exercised build, tarball
  shape, registry reachability, and provenance dry-runs without publishing.

### Minor Changes

- [#82](https://github.com/LeXwDeX/SpecGit/pull/82) [`92fc99a`](https://github.com/LeXwDeX/SpecGit/commit/92fc99a7a21fd89784e358d288cbfe1fcb189e6f) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Establish the coherent public CLI and state contract ([#69](https://github.com/LeXwDeX/SpecGit/issues/69)).

  - The command registry is pinned at exactly ten commands with `setup` public and `bind`/`unbind`/`accept` presented as automation aliases in help; the registry is exported (`COMMAND_NAMES`) and contract-tested against help output and the generated agent surface.
  - `specgit --help` documents the `SPECGIT_GH` and `SPECGIT_GH_TIMEOUT_MS` seams and the full exit-code contract, including the Ctrl-C 130 interruption exception: 130 sits outside the JSON envelope — stdout stays empty (exactly zero documents even under `--json`) and `Interrupted.` goes to stderr. The behavior is centralized in `EXIT_INTERRUPTED` + `emitInterrupted` and pinned by tests.
  - `specgit status` failure exits now match the normative table: exit 3 when the policy is missing/invalid or git cannot be spawned (previously exit 0), while factual mismatches (branch, origin, completeness) remain reported-through-gates with exit 0.
  - Gate-count truth is fixed at eleven (including `sequence`): `GATE_ORDER` is exported, and the finish/accept docstrings and the generated `specgit-finish` skill name all eleven gates.
  - State is classified through a three-tier taxonomy exported from `src/cli/state-taxonomy.ts` (authoritative committed files, derived committed harness, local integration assets) and surfaced in `status --json` as `assets`.
  - The managed AGENTS.md block generated by `init` now covers the whole ten-command surface.

- [#81](https://github.com/LeXwDeX/SpecGit/pull/81) [`00bff6b`](https://github.com/LeXwDeX/SpecGit/commit/00bff6bf01997525c57513f8ee44127296e6c433) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Make `specgit init` non-destructive and governance-preserving ([#62](https://github.com/LeXwDeX/SpecGit/issues/62)).

  - All validation — flag checks, `--gitlab-host` validation, `policy_exists`, and a root-writability preflight — now happens before any filesystem or remote mutation. A rejected init leaves the repository byte-identical.
  - The harness write is error-atomic: mid-sequence failures roll every target back to its pre-write bytes and modes.
  - Existing hooks are merged, never overwritten: `.opencode/hooks.json` user entries and unknown keys are preserved (unparseable files left untouched with a warning), and a user git `pre-push` hook keeps its content with the specgit guard appended inside managed markers. The git hook installs via `git rev-parse --git-path hooks`, so linked worktrees and `core.hooksPath` (husky/lefthook) are respected.
  - `--protect` is now read-modify-write: existing required checks, reviews (including dismissal rules), push restrictions, admin enforcement, and rule booleans are read and preserved, with `SpecGit Acceptance` the only addition. The warned-path fix guidance no longer prints a command that would clear reviews/restrictions.
  - Re-init contract change: `init` with an existing policy exits 2 having written and probed nothing; `--force` rebuilds the policy and refreshes the harness (managed-block drift repair now happens on `--force`).

- [#81](https://github.com/LeXwDeX/SpecGit/pull/81) [`00bff6b`](https://github.com/LeXwDeX/SpecGit/commit/00bff6bf01997525c57513f8ee44127296e6c433) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - Generate a portable acceptance harness for external repositories ([#63](https://github.com/LeXwDeX/SpecGit/issues/63)).

  - `specgit init` now selects the workflow template by repository: the SpecGit repository itself (root package name `specgit`) keeps the local-build template; every other (adopting) repository gets a portable template that installs the published CLI at the exact running version (`specgit@<version>`, no ranges), sets up only Node at the engine floor, parameterizes the adopting repo's remote default branch, and never assumes or invokes the adopting project's toolchain, lockfile, layout, or build. The `--json` envelope reports the choice as `harness.template`.
  - No-CI repositories: init's detection fallback now writes an empty `required_checks` list instead of the unsatisfiable aggregate name "All checks passed" (never a check-run name — it deadlocked the generated wait step and made the verdict impossible). The policy schema accepts the empty list as the no-CI policy; the SpecGit Acceptance job, enforced through branch protection, is the gate. This is a schema widening with rationale documented in `schemas/specgit/schema.yaml`.
  - An unresolvable remote default branch falls back to `main` with a `default_branch_unresolved` warning (same fallback the protection probe already uses).

- [#89](https://github.com/LeXwDeX/SpecGit/pull/89) [`ec2dd29`](https://github.com/LeXwDeX/SpecGit/commit/ec2dd291238199e1d9b18d497d5d2280d324f82e) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### Deterministic draft PR scaffold

  `specgit issue` now opens the draft pull request with a deterministic
  scaffold body instead of a bare closing-keyword list: the `Closes #n`
  line for every bound issue comes first, followed by Why / What changed /
  Evidence / Checklist sections. The renderer is a pure function of the
  bound issues — the same binding always renders the identical body — and
  its placeholders are advisory: closing references remain the only body
  gate, and the section text adds no closing-shaped content of its own.

  The body is written exactly once, at draft creation. Resume and
  `specgit pr` repair bind or adopt the existing PR without touching its
  body, so user edits survive every re-run. The renderer reads none of the
  adopting repository's files: repositories keep full ownership of their
  own pull-request templates (`PULL_REQUEST_TEMPLATE.md` in `.github/`,
  the root, or `docs/`), which GitHub skips anyway when a body is passed
  explicitly.

### Patch Changes

- [#60](https://github.com/LeXwDeX/SpecGit/pull/60) [`22b5bbd`](https://github.com/LeXwDeX/SpecGit/commit/22b5bbd1759819ad48e5222064b080f5041b0222) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### Attributed timeout diagnostics (`gh_timeout`)

  A `gh` call that exceeds its time budget (default 15 s) now fails with the
  dedicated `gh_timeout` code instead of the generic `gh_transport`, and the
  fix names the three likely causes in order — network reachability
  (`curl -sI https://api.github.com`), a GitHub incident (githubstatus.com),
  or a genuinely slow call — plus the knob: `SPECGIT_GH_TIMEOUT_MS`
  (milliseconds) raises the per-call budget for every `gh` invocation SpecGit
  spawns.

## 0.7.2

### Patch Changes

- [#56](https://github.com/LeXwDeX/SpecGit/pull/56) [`38d43ee`](https://github.com/LeXwDeX/SpecGit/commit/38d43ee9674ba47e354c89f055db2c83810b966d) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### Harness template sync + retry hardening

  - The acceptance-workflow template source now matches the repository's own
    evolved `specgit-accept.yml` (workflow_dispatch trigger, WAIT_SHA fallback
    to `github.sha`, hosted-pool rationale): re-running `specgit init` no
    longer regresses these fixes. An anti-drift test locks the template to
    the repo file byte-for-byte.
  - The wait-for-sibling-checks script retries transient check-runs API
    failures (5xx, 429, network errors) with bounded exponential backoff
    (5 attempts, 2s→30s ladder) — a platform blip no longer fails the
    acceptance gate.

## 0.7.1

### Patch Changes

- [#51](https://github.com/LeXwDeX/SpecGit/pull/51) [`1e524f1`](https://github.com/LeXwDeX/SpecGit/commit/1e524f1aeadf3fd94d473ba8e379bbfa86ef930b) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### Release idempotence decided by tag existence

  The release workflow treated a MERGED version PR as "already shipped" — but
  the `changeset-release/main` branch keeps the previous version's merged PR,
  so the next release was silently skipped. The check now decides by tag:
  `v<version>` already on the remote means shipped (exit 0); otherwise the
  version PR is created (or recreated after an older merge), regardless of
  the stale PR state.

- [#49](https://github.com/LeXwDeX/SpecGit/pull/49) [`197a757`](https://github.com/LeXwDeX/SpecGit/commit/197a757339ea0afda231a546e7b6b2b04353bb0b) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### Review findings addressed

  - `specgit init` interactive prompts (platform select, protection confirm)
    render to stderr, keeping the `--json` stdout contract (exactly one JSON
    document) intact on interactive terminals.
  - `--gitlab-host` on a github.com origin is rejected (`gitlab_host_invalid`)
    instead of silently writing a nonsensical declaration.
  - The wiring evaluate wrapper no longer clobbers a caller-supplied
    `gitlabHost`; provider discovery only fills the gap.
  - Docs updated for the platform-mode model: `--gitlab-host` in the init flag
    table, the `platform` envelope section, and the `spec_git/providers.yaml`
    schema in the reference.
  - Acceptance workflow: `workflow_dispatch` runs now work (the sibling-wait
    SHA falls back to `github.sha`); the dead bootstrap step on the hosted job
    is removed; the CI bootstrap condition keys on the stable
    `matrix.label == 'self-hosted-linux'` instead of the runner machine name.
  - Tests pin the github.com-rejection branch and suffix-host spoof immunity.

## 0.7.0

### Minor Changes

- [#42](https://github.com/LeXwDeX/SpecGit/pull/42) [`6bb6033`](https://github.com/LeXwDeX/SpecGit/commit/6bb6033c44b6abf225e2c087744f37faec151ed2) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### Platform-mode model for GitHub and GitLab

  Self-hosted GitLab origins (forge.example.com, git.corp.example, …) are no
  longer misclassified as generic `origin_unresolvable`:

  - `specgit init` resolves a platform mode: a `github.com` origin defaults
    to GitHub; any other origin asks on an interactive terminal (GitHub or
    GitLab) or is declared explicitly with `--gitlab-host <hostname>` (bare
    hostname, validated against the origin host).
  - The declaration persists in `spec_git/providers.yaml`
    (`gitlab.host`, `gitlab.insecure_ssl` for self-signed certificates) —
    committed to the repository, shared by the whole team.
  - `parseRepoRef`, the acceptance evaluator, `doctor`, and `status` all
    consult the declared host: matching origins report the dedicated
    `gitlab_unsupported` diagnostic (the glab-provider roadmap stays in
    docs/gitlab-support.md); everything else keeps `origin_unresolvable`.
  - Evidence providers remain the official CLIs only — `gh` for GitHub,
    `glab` for GitLab (once implemented); no third-party API clients.
  - The `--json` envelope gains a `platform` section
    (`{ mode: github | gitlab | undecided, gitlabHost? }`), and an undeclared
    non-github origin warns `platform_undecided`.

- [#34](https://github.com/LeXwDeX/SpecGit/pull/34) [`9f9e114`](https://github.com/LeXwDeX/SpecGit/commit/9f9e1148107b199d03dcbe7e3861dc0507d53eb2) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### Prompt-guided duplicate check before issue creation

  The managed prompt block injected by `specgit init` into `AGENTS.md` /
  `CLAUDE.md` now instructs agents to search the tracker for similar open
  issues before creating one (`gh issue list` / `gh search issues`), read
  every plausible candidate (`gh issue view`), compare the WHY, and let the
  requester decide between continuing the existing issue and creating a
  duplicate — one line of work per WHY, never two. Existing installations
  pick the guidance up on the next `specgit init`.

### Patch Changes

- [#40](https://github.com/LeXwDeX/SpecGit/pull/40) [`8358d76`](https://github.com/LeXwDeX/SpecGit/commit/8358d767149c5ed7580633fb32c85abb1c814639) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### init detection hardening

  - Job names containing matrix placeholders (e.g.
    `Unit Tests (${{ matrix.settings.name }})`) never appear in real
    check-runs; detection now falls back to the stable job id instead of
    writing an unmatchable name into `spec_git/policy.yaml`.
  - `workflow_dispatch`-only workflows never run on a PR head, so their jobs
    are excluded from detection (a workflow counts when any trigger other
    than `workflow_dispatch` is present; YAML 1.1's boolean-`true` parsing of
    the `on` key is handled).
  - Release workflow: when the bot cannot create the version PR, the
    fallback edit only reuses a PR that is still open — a closed one is now
    a hard error instead of silently masking the failure.

## 0.6.0

### Minor Changes

- [#37](https://github.com/LeXwDeX/SpecGit/pull/37) [`a0ecb70`](https://github.com/LeXwDeX/SpecGit/commit/a0ecb70031ce3ff4b8954cfc9811e21251a1d41d) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### Ordered issue merging (`ordered_issues`)

  `spec_git/policy.yaml` gains an optional `ordered_issues: true` switch. When
  on, `specgit finish` enforces ascending merge order across deliveries: any
  open issue with a number smaller than this delivery's smallest bound issue
  rejects the verdict (`issue_out_of_order`, exit 1) naming the earlier open
  issues. The rule lives in the gate — every CI acceptance run and every local
  `finish` enforces it identically, so new agent sessions cannot merge out of
  order even by accident. Off (the default), nothing changes and no extra
  provider call is made.

## 0.5.0

### Minor Changes

- [#20](https://github.com/LeXwDeX/SpecGit/pull/20) [`07f749e`](https://github.com/LeXwDeX/SpecGit/commit/07f749e35f749d8201f2180cc38611a6bdddd43e) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### Strict issue input spec for `specgit issue`

  - Issue titles must match `<type>: <english title>`; the type is validated
    against a fixed 14-entry whitelist (`feat`, `fix`, `refactor`, `perf`,
    `docs`, `test`, `chore`, `style`, `build`, `ci`, `revert`, `security`,
    `deprecate`, `dogfood`), and the title body must be printable ASCII.
    Missing/unknown types and non-English titles are usage errors (exit 2)
    that list the valid types; every title is validated before any issue is
    created.
  - Created issue bodies follow a required/optional section template
    (`## Why (required)`, `## Scope (optional)`, `## Acceptance (required)`).

  ### Acceptance-bypass guard at `specgit init`

  - After writing the policy and harness, `init` probes the default branch:
    when the `SpecGit Acceptance` check is not a required status check there,
    it warns that the acceptance gate can be bypassed, asks for confirmation
    on an interactive terminal, and (when confirmed, or with `--protect`)
    enables branch protection and repository auto-merge. `--no-protect` skips
    the probe. Provider or permission failures never fail `init`
    (fail-open); the `--json` envelope gains a `protection` section.

  ### GitLab origins recognized with a dedicated diagnostic

  - `gitlab.com` and self-hosted `*gitlab*` origins now fail with
    `gitlab_unsupported` (instead of the generic `origin_unresolvable`),
    naming the actual gap and pointing at the published GitLab/glab support
    roadmap (`docs/gitlab-support.md`). `specgit doctor` surfaces the same
    code on its `origin` probe.

## 0.4.0

### Minor Changes

- [#18](https://github.com/LeXwDeX/SpecGit/pull/18) [`1432789`](https://github.com/LeXwDeX/SpecGit/commit/1432789fc52cf4b5aaa4044c31755cffe7523bdb) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### Init detection: platforms, GitLab CI, --force, --no-detect

  - `specgit init` now reports a `detected` JSON section: platform classified from the origin URL (github / gitlab / unknown, no network), the CI files the checks came from, and gh/glab presence on PATH (reported only)
  - Required-check discovery extends to `.gitlab-ci.yml` top-level job keys (reserved keys excluded) when no GitHub workflows exist
  - `--force` rebuilds `spec_git/policy.yaml` even when it exists (default stays the `policy_exists` usage error)
  - `--no-detect` keeps the strict legacy path: without explicit `--required-check` it exits 2 instead of detecting

## 0.3.0

### Minor Changes

- [#17](https://github.com/LeXwDeX/SpecGit/pull/17) [`c1649da`](https://github.com/LeXwDeX/SpecGit/commit/c1649da4f4feb372da72e05ea0fbbce8799dfbda) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### Merged-delivery lifecycle

  - `specgit finish` on a merged delivery's record (e.g. on main after the PR merged) now returns **accepted** with a `record_of_merged_delivery` warning suggesting `specgit unbind --yes` — previously it mis-reported `branch_mismatch`. The merge is verified against PR evidence; a provider failure keeps the fail-closed mismatch.
  - `specgit issue` replaces a merged-delivery record automatically instead of failing with `issue_resume_drift` until a manual unbind — the merge is verified the same fail-closed way.

## 0.2.0

### Minor Changes

- [#11](https://github.com/LeXwDeX/SpecGit/pull/11) [`d290d0b`](https://github.com/LeXwDeX/SpecGit/commit/d290d0b0f96e633999a94ad26ad8acda86126213) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### Automated npm releases

  Merging a PR to `main` with pending changesets now publishes automatically: the Release workflow consumes the changesets, bumps the version, builds, publishes to npm (automation token in the `NPM` environment), pushes the `v<version>` tag, and creates the GitHub Release. Direct pushes to `main` remain blocked by the pre-push guard, so every release traces to a merged PR. The beta-dispatch and GitHub-App/OIDC machinery from the inherited workflow is removed.

- [`48a1a00`](https://github.com/LeXwDeX/SpecGit/commit/48a1a00e77aa06384090abcdcf8c7b65076a9e63) Thanks [@LeXwDeX](https://github.com/LeXwDeX)! - ### SpecGit 0.1.0 — the strict delivery harness

  The delivery story becomes physical: one command to start, one to finish, and a CI gate that makes the verdict the only path to merge.

  - **`specgit issue <title-or-number>...`** — one-command bootstrap: creates or reuses N issues (one issue = one independently verifiable WHY), branches, opens the draft pull request that closes every bound issue, writes `.specgit.yaml`, and pushes. Re-running resumes; it is idempotent.
  - **`specgit finish`** — the evidence verdict (pure delegation to the acceptance evaluator; `accept` remains as a machine alias). Exit 0 is the only "done".
  - **`specgit pr`** — repairs the pull-request binding: auto-discovers the PR by head branch, errors with a fix when none is found, refuses with a list when several match.
  - **`specgit init` generates the harness**: `.github/workflows/specgit-accept.yml` (job _SpecGit Acceptance_ runs the verdict on every PR, waits for sibling required checks by name, and stays out of `policy.required_checks` to avoid self-deadlock) plus a managed prompt block injected between exact markers in AGENTS.md (created when missing) and CLAUDE.md (only when present). Re-init overwrites the block only.
  - **Agent surface simplified**: `skills/` and `.opencode/command/` are removed — the AGENTS.md block plus `docs/agent-contract.md` are the behavior source. `bind`/`unbind`/`accept` remain as machine aliases.
  - Dogfooded: the acceptance gate ran on its own delivery PR and caught four real harness defects (truncated action SHA, detached-HEAD checkout, empty check-runs race, status-vs-conclusion vocabulary) before release.

## 0.1.0

### Minor Changes

- **`specgit issue <title-or-number>...`** — one-command bootstrap: creates or reuses N issues (one issue = one independently verifiable WHY), branches, opens the draft pull request that closes every bound issue, writes `.specgit.yaml`, and pushes. Re-running resumes; it is idempotent.
- **`specgit finish`** — the evidence verdict (pure delegation to the acceptance evaluator; `accept` remains as a machine alias). Exit 0 is the only "done".
- **`specgit pr`** — repairs the pull-request binding: auto-discovers the PR by head branch, errors with a fix when none is found, refuses with a list when several match.
- **`specgit init` generates the harness**: `.github/workflows/specgit-accept.yml` (job _SpecGit Acceptance_ runs the verdict on every PR, waits for sibling required checks by name, stays out of `policy.required_checks` to avoid self-deadlock) plus a managed prompt block injected between exact markers in AGENTS.md (created when missing) and CLAUDE.md (only when present). Re-init overwrites the block only.
- **Agent surface simplified**: `skills/` and `.opencode/command/` removed — the AGENTS.md block plus `docs/agent-contract.md` are the behavior source. `bind`/`unbind`/`accept` remain as machine aliases.
- Dogfooded: the acceptance gate ran on its own delivery PR and caught four real harness defects before release.

## 0.0.1

### Initial release

SpecGit is a delivery binding and acceptance harness. This is the first
release of a new product; it replaces OpenSpec with no compatibility or
migration path.

- **Product identity.** Package `specgit`, CLI `specgit`, project data root
  `spec_git/`, delivery record `.specgit.yaml`. Canonical repository:
  https://github.com/LeXwDeX/SpecGit.
- **Delivery model.** A change binds one git branch or one git worktree to
  `issues[]` and one pull request; one PR may bind and close N issues.
- **Evidence-derived acceptance.** `specgit accept` derives its verdict
  fail-closed from real git, PR, and check evidence through mockable provider
  adapters (`git` locally, `gh` as the GitHub seam; `SPECGIT_GH` overrides the
  gh command). Spec artifacts, task files, or any other file contents can
  never change acceptance. Exit contract: 0 accepted · 1 rejected · 2 usage ·
  3 fail-closed unknown.
- **Command surface.** `specgit init` (write `spec_git/policy.yaml`), `bind`,
  `unbind`, `status`, `accept`, `doctor`. Non-interactive; exactly one JSON
  document on stdout with `--json`.
- **Agent surface.** Skills (`specgit-setup-policy`, `specgit-bind-delivery`,
  `specgit-accept-delivery`), the agent contract (`docs/agent-contract.md`),
  and the workflow guide (`docs/workflow-guide.md`).

History note: this project superseded
[Fission-AI/OpenSpec](https://github.com/Fission-AI/OpenSpec); its changelog
applies to the retired product and is not reproduced here.
