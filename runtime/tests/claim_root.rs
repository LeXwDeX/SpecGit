#![cfg(feature = "test-fixtures")]
//! Real-scenario regression for an explicit receipt-root claim (issue 999):
//! a fully initialized repository is copied, with its `.git`, to another
//! directory. The copy must keep refusing by default, and may only be claimed
//! through a previewed, digest-bound, rollbackable transaction.
#[path = "support/executable.rs"]
mod executable;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

struct Pair {
    _temp: tempfile::TempDir,
    original: PathBuf,
    copy: PathBuf,
    state: PathBuf,
    bin: PathBuf,
}

fn git(dir: &Path, args: &[&str]) {
    assert!(
        Command::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap()
            .status
            .success(),
        "git {args:?}"
    );
}

fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).unwrap();
        }
    }
}

impl Pair {
    /// Directory A completes `init`; the whole repository is then copied to B.
    fn new() -> Self {
        Self::with_copy_name("copy")
    }

    fn with_copy_name(copy: &str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let original = base.join("original");
        fs::create_dir_all(&original).unwrap();
        for args in [
            vec!["init", "-b", "feature"],
            vec!["config", "user.name", "Fixture"],
            vec!["config", "user.email", "fixture@example.invalid"],
            vec!["commit", "--allow-empty", "-m", "fixture"],
            vec![
                "remote",
                "add",
                "origin",
                "https://forge.example/fixture/repo.git",
            ],
        ] {
            git(&original, &args);
        }
        let state = base.join("api.json");
        fs::write(&state,json!({"calls":[],"project":{"id":7,"full_name":"fixture/repo","path_with_namespace":"fixture/repo","default_branch":"preview","delete_branch_on_merge":false,"remove_source_branch_after_merge":false,"autoclose_referenced_issues":true,"unrelated":"keep"}}).to_string()).unwrap();
        let bin = base.join("bin");
        fs::create_dir(&bin).unwrap();
        for name in ["gh", "glab"] {
            fs::copy(
                env!("CARGO_BIN_EXE_specgit-process-fixture"),
                bin.join(if cfg!(windows) {
                    format!("{name}.exe")
                } else {
                    name.into()
                }),
            )
            .unwrap();
        }
        let pair = Self {
            _temp: temp,
            copy: base.join(copy),
            original,
            state,
            bin,
        };
        let init = pair.run(
            &pair.original,
            &["init", "--provider", "github", "--mirror-claude"],
        );
        assert_eq!(init["ok"], true, "{init}");
        // Register hooks, the Git guard and read-only permission rules so the
        // claim has every kind of recorded state to verify.
        let hooks = pair.run(
            &pair.original,
            &[
                "setup",
                "--agent",
                "generic",
                "--agent",
                "claude",
                "--agent",
                "codex",
                "--hook-purpose",
                "guard",
                "--hook-purpose",
                "context",
            ],
        );
        assert_eq!(hooks["ok"], true, "{hooks}");
        let permissions = pair.run(
            &pair.original,
            &["setup", "--agent", "claude", "--readonly-permissions"],
        );
        assert_eq!(permissions["ok"], true, "{permissions}");
        // A manual edit outside the managed block must survive every step.
        let guidance = pair.original.join("AGENTS.md");
        let text = fs::read_to_string(&guidance).unwrap();
        fs::write(&guidance, format!("# Team rules\nkeep me\n\n{text}")).unwrap();
        copy_tree(&pair.original, &pair.copy);
        pair
    }

    fn command(&self, dir: &Path, args: &[&str]) -> Command {
        self.configured(executable::command(), dir, args)
    }

    /// The binary this build was compiled with `test-fixtures`, never the one
    /// `SPECGIT_TEST_BINARY` selects for installed-executable runs. Only it
    /// has the `SPECGIT_FIXTURE_ASSET_PAUSE` hooks, so a test that pauses a
    /// claim must spawn through here or the claim would never pause.
    fn fixture_command(&self, dir: &Path, args: &[&str]) -> Command {
        self.configured(Command::new(env!("CARGO_BIN_EXE_specgit")), dir, args)
    }

    fn configured(&self, mut command: Command, dir: &Path, args: &[&str]) -> Command {
        let mut selected = args.to_vec();
        if args.first() == Some(&"init") {
            selected.push("--manual-observe");
        }
        let mut paths = vec![self.bin.clone()];
        paths.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        command
            .current_dir(dir)
            .env("PATH", std::env::join_paths(paths).unwrap())
            .env("SPECGIT_FIXTURE_API_FILE", &self.state)
            .env(
                "SPECGIT_FIXTURE_FORWARD_GIT",
                specgit::process::resolve_executable("git").unwrap(),
            )
            .args(selected)
            .arg("--json");
        command
    }

    fn run(&self, dir: &Path, args: &[&str]) -> Value {
        let out = self.command(dir, args).output().unwrap();
        let value: Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|_| panic!("stdout={:?}, stderr={:?}", out.stdout, out.stderr));
        assert_eq!(value["exit"].as_i64(), out.status.code().map(i64::from));
        value
    }

    fn copy_run(&self, args: &[&str]) -> Value {
        self.run(&self.copy, args)
    }

    fn preview(&self) -> String {
        let report = self.copy_run(&["setup", "--claim-root", "--dry-run"]);
        assert_eq!(report["ok"], true, "{report}");
        assert_eq!(report["status"], "dry_run");
        report["evidence"]["preview_sha256"]
            .as_str()
            .unwrap()
            .to_owned()
    }
}

/// Every regular file under the checkout (including Git metadata), by content.
fn tree(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                walk(base, &path, out);
            } else {
                // A symbolic link is recorded by its target, never followed.
                let bytes = if kind.is_symlink() {
                    fs::read_link(&path)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned()
                        .into_bytes()
                } else {
                    fs::read(&path).unwrap()
                };
                out.insert(path.strip_prefix(base).unwrap().to_owned(), bytes);
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

fn first_code(report: &Value) -> &str {
    report["diagnostics"][0]["code"].as_str().unwrap_or("")
}

fn assert_refused_unchanged(pair: &Pair, args: &[&str]) {
    assert_refused_unchanged_as(pair, args, "ownership_conflict");
}

/// A recorded Git hook that fails the shared hook evidence check (shebang, the
/// owner's execute bit, recorded block) is `evidence_rejected`, as in `doctor`.
fn assert_hook_evidence_refused(pair: &Pair, args: &[&str]) {
    assert_refused_unchanged_as(pair, args, "evidence_rejected");
}

fn assert_refused_unchanged_as(pair: &Pair, args: &[&str], code: &str) {
    let before = tree(&pair.copy);
    let report = pair.copy_run(args);
    assert_eq!(report["ok"], false, "{report}");
    assert_eq!(first_code(&report), code, "{report}");
    assert_eq!(before, tree(&pair.copy), "refusal must write nothing");
}

#[test]
fn default_commands_keep_refusing_and_name_both_roots_and_the_next_step() {
    let pair = Pair::new();
    let recorded = pair.original.to_string_lossy().into_owned();
    let current = pair.copy.to_string_lossy().into_owned();
    let before = tree(&pair.copy);
    for args in [
        vec!["init", "--provider", "github", "--mirror-claude"],
        vec!["setup", "--dry-run"],
        vec!["doctor", "--offline"],
    ] {
        let report = pair.copy_run(&args);
        assert_eq!(report["ok"], false, "{args:?}: {report}");
        let diagnostics = report["diagnostics"].as_array().unwrap();
        let conflict = diagnostics
            .iter()
            .find(|d| d["code"] == "ownership_conflict")
            .unwrap_or_else(|| panic!("{args:?}: {report}"));
        let text = format!("{} {}", conflict["message"], conflict["remedy"]);
        let escape = |p: &str| serde_json::to_string(p).unwrap();
        assert!(
            conflict["message"]
                .as_str()
                .unwrap()
                .contains(&escape(&recorded)),
            "{text}"
        );
        assert!(
            conflict["message"]
                .as_str()
                .unwrap()
                .contains(&escape(&current)),
            "{text}"
        );
        assert!(
            conflict["remedy"]
                .as_str()
                .unwrap()
                .contains("specgit setup --claim-root --dry-run"),
            "{text}"
        );
    }
    assert_eq!(
        before,
        tree(&pair.copy),
        "default refusal must write nothing"
    );
}

#[test]
fn chinese_diagnostic_carries_both_roots_and_the_next_step() {
    let pair = Pair::new();
    let report = pair.copy_run(&[
        "init",
        "--provider",
        "github",
        "--mirror-claude",
        "--language",
        "zh",
    ]);
    assert_eq!(report["ok"], false, "{report}");
    let conflict = report["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["code"] == "ownership_conflict")
        .unwrap();
    let message = conflict["message"].as_str().unwrap();
    assert!(message.contains("收据"), "{message}");
    assert!(
        message.contains(&serde_json::to_string(&*pair.original.to_string_lossy()).unwrap())
            && message.contains(&serde_json::to_string(&*pair.copy.to_string_lossy()).unwrap()),
        "{message}"
    );
    let remedy = conflict["remedy"].as_str().unwrap();
    assert!(
        remedy.contains("specgit setup --claim-root --dry-run"),
        "{remedy}"
    );
    assert!(remedy.contains("--expect"), "{remedy}");
}

#[test]
fn claim_requires_preview_and_exact_digest_then_init_and_doctor_succeed() {
    let pair = Pair::new();
    let before = tree(&pair.copy);

    let bare = pair.copy_run(&["setup", "--claim-root"]);
    assert_eq!(bare["ok"], false, "{bare}");
    assert_eq!(before, tree(&pair.copy));

    let sha = pair.preview();
    assert_eq!(before, tree(&pair.copy), "dry-run must write nothing");
    assert_eq!(sha, pair.preview(), "the preview is deterministic");

    let wrong = pair.copy_run(&["setup", "--claim-root", "--expect", &"0".repeat(64)]);
    assert_eq!(wrong["ok"], false, "{wrong}");
    assert_eq!(first_code(&wrong), "concurrent_edit", "{wrong}");
    assert_eq!(
        before,
        tree(&pair.copy),
        "a stale digest must write nothing"
    );

    let claimed = pair.copy_run(&["setup", "--claim-root", "--expect", &sha]);
    assert_eq!(claimed["ok"], true, "{claimed}");
    assert_eq!(claimed["status"], "claimed");
    assert_eq!(
        claimed["evidence"]["recorded_root"].as_str().unwrap(),
        pair.original.to_str().unwrap()
    );
    assert_eq!(
        claimed["evidence"]["current_root"].as_str().unwrap(),
        pair.copy.to_str().unwrap()
    );

    // The original checkout was never touched, and still passes.
    let original_doctor = pair.run(&pair.original, &["doctor", "--offline"]);
    assert_eq!(original_doctor["ok"], true, "{original_doctor}");

    let doctor = pair.copy_run(&["doctor", "--offline"]);
    assert_eq!(doctor["ok"], true, "{doctor}");
    let setup = pair.copy_run(&["setup", "--dry-run"]);
    assert_eq!(setup["ok"], true, "{setup}");
    let init = pair.copy_run(&["init", "--provider", "github", "--mirror-claude"]);
    assert_eq!(init["ok"], true, "{init}");

    // Manual edits outside the managed block are preserved.
    let guidance = fs::read_to_string(pair.copy.join("AGENTS.md")).unwrap();
    assert!(
        guidance.starts_with("# Team rules\nkeep me\n"),
        "{guidance}"
    );

    // Nothing in the receipt, guard custody or journals names the old root.
    let old = pair.original.to_string_lossy().into_owned();
    for (path, bytes) in tree(&pair.copy.join(".git/specgit-v2")) {
        if path.components().any(|c| c.as_os_str() == "transactions")
            && path.file_name().is_some_and(|n| n != "journal.json")
        {
            continue; // backups preserve earlier bytes on purpose
        }
        let text = String::from_utf8_lossy(&bytes);
        assert!(
            !text.contains(&old),
            "{} still names the old root",
            path.display()
        );
    }
}

#[test]
fn a_copy_whose_name_extends_the_original_is_claimed_by_whole_components() {
    // `original-2` starts with the recorded root's spelling: the claim must
    // re-anchor whole path components, and current-root paths are not stale.
    let pair = Pair::with_copy_name("original-2");
    let sha = pair.preview();
    let claimed = pair.copy_run(&["setup", "--claim-root", "--expect", &sha]);
    assert_eq!(claimed["ok"], true, "{claimed}");
    assert_eq!(
        claimed["evidence"]["current_root"].as_str().unwrap(),
        pair.copy.to_str().unwrap()
    );
    let doctor = pair.copy_run(&["doctor", "--offline"]);
    assert_eq!(doctor["ok"], true, "{doctor}");
    let original_doctor = pair.run(&pair.original, &["doctor", "--offline"]);
    assert_eq!(original_doctor["ok"], true, "{original_doctor}");
    let init = pair.copy_run(&["init", "--provider", "github", "--mirror-claude"]);
    assert_eq!(init["ok"], true, "{init}");

    let old = pair.original.to_string_lossy().into_owned();
    let new = pair.copy.to_string_lossy().into_owned();
    for (path, bytes) in tree(&pair.copy.join(".git/specgit-v2")) {
        if path.components().any(|c| c.as_os_str() == "transactions")
            && path.file_name().is_some_and(|n| n != "journal.json")
        {
            continue; // backups preserve earlier bytes on purpose
        }
        let text = String::from_utf8_lossy(&bytes).replace(&new, "");
        assert!(
            !text.contains(&old),
            "{} still names the old root",
            path.display()
        );
    }
}

#[test]
fn rollback_restores_the_unclaimed_state() {
    let pair = Pair::new();
    let before = tree(&pair.copy);
    let sha = pair.preview();
    let claimed = pair.copy_run(&["setup", "--claim-root", "--expect", &sha]);
    assert_eq!(claimed["ok"], true, "{claimed}");
    let transaction = claimed["evidence"]["transaction"]["transaction"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_ne!(before, tree(&pair.copy));

    let rolled = pair.copy_run(&["setup", "--claim-root", "--rollback", &transaction]);
    assert_eq!(rolled["ok"], true, "{rolled}");
    assert_eq!(rolled["status"], "rolled_back");

    // Every record returns to its pre-claim bytes; only the retired
    // transaction directory remains as history.
    let after = tree(&pair.copy);
    for (path, bytes) in &before {
        assert_eq!(
            after.get(path),
            Some(bytes),
            "{} was not restored",
            path.display()
        );
    }
    let default = pair.copy_run(&["doctor", "--offline"]);
    assert_eq!(default["ok"], false, "{default}");
    assert!(
        default["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["code"] == "ownership_conflict")
    );
    // The same claim can be applied again.
    let again = pair.copy_run(&["setup", "--claim-root", "--expect", &pair.preview()]);
    assert_eq!(again["ok"], true, "{again}");
}

#[test]
fn rollback_refuses_after_a_later_transaction_in_the_claimed_root() {
    let pair = Pair::new();
    let sha = pair.preview();
    let claimed = pair.copy_run(&["setup", "--claim-root", "--expect", &sha]);
    assert_eq!(claimed["ok"], true, "{claimed}");
    let transaction = claimed["evidence"]["transaction"]["transaction"]
        .as_str()
        .unwrap()
        .to_owned();
    let journals = pair.copy.join(".git/specgit-v2/assets/transactions");
    let count = || fs::read_dir(&journals).unwrap().count();
    let before = count();
    // A later commit in the claimed root records current-root paths.
    let skill = pair.copy.join(".agents/skills/specgit-native/SKILL.md");
    fs::remove_file(&skill).unwrap();
    let init = pair.copy_run(&["init", "--provider", "github", "--mirror-claude"]);
    assert_eq!(init["ok"], true, "{init}");
    assert!(skill.exists());
    assert!(count() > before, "init must commit a later transaction");
    let snapshot = tree(&pair.copy);

    let rolled = pair.copy_run(&["setup", "--claim-root", "--rollback", &transaction]);
    assert_eq!(rolled["ok"], false, "{rolled}");
    assert_eq!(first_code(&rolled), "rollback_conflict", "{rolled}");
    assert_eq!(
        snapshot,
        tree(&pair.copy),
        "a refused rollback writes nothing"
    );
    let doctor = pair.copy_run(&["doctor", "--offline"]);
    assert_eq!(doctor["ok"], true, "{doctor}");
}

#[test]
fn rollback_rejects_a_transaction_that_is_not_a_claim() {
    let pair = Pair::new();
    let journals = pair.copy.join(".git/specgit-v2/assets/transactions");
    let id = fs::read_dir(journals)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .file_name()
        .to_string_lossy()
        .into_owned();
    let report = pair.copy_run(&["setup", "--claim-root", "--rollback", &id]);
    assert_eq!(report["ok"], false, "{report}");
}

#[test]
fn unclaimed_receipt_that_matches_nothing_to_claim_is_refused() {
    let pair = Pair::new();
    let report = pair.run(&pair.original, &["setup", "--claim-root", "--dry-run"]);
    assert_eq!(report["ok"], false, "{report}");
    assert!(
        report["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("nothing to claim"),
        "{report}"
    );
}

#[test]
fn edited_managed_assets_are_refused_with_zero_writes() {
    type Mutate = fn(&Path);
    let cases: Vec<(&str, Mutate)> = vec![
        ("skill", |root| {
            let path = root.join(".agents/skills/specgit-native/SKILL.md");
            let mut text = fs::read_to_string(&path).unwrap();
            text.push_str("\nedited\n");
            fs::write(path, text).unwrap();
        }),
        ("instruction block", |root| {
            let path = root.join("AGENTS.md");
            let text = fs::read_to_string(&path).unwrap();
            fs::write(path, text.replace("## SpecGit 2", "## SpecGit 2 edited")).unwrap();
        }),
        ("host settings hook", |root| {
            let path = root.join(".claude/settings.json");
            let text = fs::read_to_string(&path).unwrap();
            fs::write(path, text.replace("PreToolUse", "PreToolUseX")).unwrap();
        }),
        ("read-only permission rule", |root| {
            let path = root.join(".claude/settings.json");
            let text = fs::read_to_string(&path).unwrap();
            assert!(text.contains("specgit setup --dry-run"), "{text}");
            fs::write(
                path,
                text.replace("specgit setup --dry-run", "specgit setup --dry-runx"),
            )
            .unwrap();
        }),
        ("git guard hook", |root| {
            let path = root.join(".git/hooks/pre-commit");
            let text = fs::read_to_string(&path).unwrap();
            fs::write(path, text.replace("guard --stage", "guard --stagex")).unwrap();
        }),
        ("removed skill", |root| {
            fs::remove_file(root.join(".claude/skills/specgit-native/SKILL.md")).unwrap();
        }),
        ("unrecognized state naming the old root", |root| {
            let recorded =
                fs::read_to_string(root.join(".git/specgit-v2/agent-assets/ownership.json"))
                    .unwrap();
            let old: Value = serde_json::from_str(&recorded).unwrap();
            fs::write(
                root.join(".git/specgit-v2/unknown-state.json"),
                json!({"root": old["root"]}).to_string(),
            )
            .unwrap();
        }),
    ];
    for (name, mutate) in cases {
        let pair = Pair::new();
        let sha = pair.preview();
        mutate(&pair.copy);
        let before = tree(&pair.copy);
        let preview = pair.copy_run(&["setup", "--claim-root", "--dry-run"]);
        assert_eq!(preview["ok"], false, "{name}: {preview}");
        // The recorded Git hook is judged as hook evidence, as `doctor` judges it.
        let code = if name == "git guard hook" {
            "evidence_rejected"
        } else {
            "ownership_conflict"
        };
        assert_eq!(first_code(&preview), code, "{name}: {preview}");
        let apply = pair.copy_run(&["setup", "--claim-root", "--expect", &sha]);
        assert_eq!(apply["ok"], false, "{name}: {apply}");
        assert_eq!(
            before,
            tree(&pair.copy),
            "{name}: refusal must write nothing"
        );
        // Default refusal is unchanged too.
        let doctor = pair.copy_run(&["doctor", "--offline"]);
        assert_eq!(doctor["ok"], false, "{name}");
    }
}

#[test]
fn an_interrupted_transaction_blocks_the_claim() {
    let pair = Pair::new();
    let transactions = pair.copy.join(".git/specgit-v2/assets/transactions");
    let journal = fs::read_dir(&transactions)
        .unwrap()
        .map(|e| e.unwrap().path().join("journal.json"))
        .next()
        .unwrap();
    let text = fs::read_to_string(&journal).unwrap();
    let mut value: Value = serde_json::from_str(&text).unwrap();
    value["state"] = json!("prepared");
    fs::write(&journal, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
    assert_refused_unchanged(&pair, &["setup", "--claim-root", "--dry-run"]);
}

#[test]
fn a_hooks_path_that_still_points_into_the_recorded_root_blocks_the_claim() {
    let pair = Pair::new();
    // The copied Git configuration keeps an absolute hooks path into the
    // original checkout, so Git would keep running the original's hooks.
    let hooks = pair.original.join(".git/hooks");
    git(
        &pair.copy,
        &["config", "core.hooksPath", hooks.to_str().unwrap()],
    );
    assert_refused_unchanged(&pair, &["setup", "--claim-root", "--dry-run"]);
    let report = pair.copy_run(&["setup", "--claim-root", "--dry-run"]);
    assert!(
        report["diagnostics"][0]["message"]
            .as_str()
            .is_some_and(|message| message.contains("effective hooks path of this checkout")),
        "{report}"
    );
}

#[test]
fn a_linked_worktree_is_not_claimable() {
    let pair = Pair::new();
    let linked = pair.copy.parent().unwrap().join("linked");
    git(
        &pair.copy,
        &["worktree", "add", "-b", "other", linked.to_str().unwrap()],
    );
    let report = pair.run(&linked, &["setup", "--claim-root", "--dry-run"]);
    assert_eq!(report["ok"], false, "{report}");
}

#[test]
fn claim_flags_do_not_combine_with_other_modes() {
    let pair = Pair::new();
    let before = tree(&pair.copy);
    for args in [
        vec!["setup", "--claim-root", "--uninstall"],
        vec!["setup", "--claim-root", "--agent", "claude"],
        vec!["setup", "--claim-root", "--dry-run", "--expect", "abc"],
        vec!["setup", "--expect", "abc"],
        vec![
            "setup",
            "--claim-root",
            "--expect",
            "abc",
            "--rollback",
            "tx-x",
        ],
    ] {
        let out = executable::command()
            .current_dir(&pair.copy)
            .args(&args)
            .arg("--json")
            .output()
            .unwrap();
        assert!(!out.status.success(), "{args:?}");
    }
    assert_eq!(before, tree(&pair.copy));
}

#[cfg(unix)]
#[test]
fn a_git_hook_without_execute_permission_blocks_the_claim_until_restored() {
    use std::os::unix::fs::PermissionsExt;
    for stage in ["pre-commit", "pre-push"] {
        let pair = Pair::new();
        let sha = pair.preview();
        let hook = pair.copy.join(".git/hooks").join(stage);
        let mode = fs::metadata(&hook).unwrap().permissions().mode();
        assert_ne!(mode & 0o111, 0, "{stage} starts executable");
        fs::set_permissions(&hook, fs::Permissions::from_mode(mode & !0o111)).unwrap();

        // Preview and write both refuse, naming the hook and the fix, with
        // zero writes; the preview digest reviewed earlier grants nothing.
        for args in [
            vec!["setup", "--claim-root", "--dry-run"],
            vec!["setup", "--claim-root", "--expect", sha.as_str()],
        ] {
            assert_hook_evidence_refused(&pair, &args);
            let report = pair.copy_run(&args);
            let diagnostic = &report["diagnostics"][0];
            let message = diagnostic["message"].as_str().unwrap();
            assert!(
                message.contains(stage) && message.contains("not executable by its owner"),
                "{stage}: {report}"
            );
            let remedy = diagnostic["remedy"].as_str().unwrap();
            assert!(remedy.contains("chmod u+x"), "{stage}: {report}");
            assert!(
                remedy.contains(pair.copy.to_str().unwrap()) && remedy.contains(stage),
                "the remedy names the owner worktree and the hook: {stage}: {report}"
            );
            // The copy is where this hook is repaired, as the step below does.
            assert!(
                remedy.contains("that copy is the worktree named above")
                    && remedy.contains("then preview the claim again"),
                "{stage}: {report}"
            );
        }

        fs::set_permissions(&hook, fs::Permissions::from_mode(mode)).unwrap();
        let claimed = pair.copy_run(&["setup", "--claim-root", "--expect", &pair.preview()]);
        assert_eq!(claimed["ok"], true, "{stage}: {claimed}");
        let doctor = pair.copy_run(&["doctor", "--offline"]);
        assert_eq!(doctor["ok"], true, "{stage}: {doctor}");
    }
}

#[cfg(unix)]
#[test]
fn a_git_hook_only_other_users_can_execute_blocks_the_claim_until_the_owner_can() {
    use std::os::unix::fs::PermissionsExt;
    let pair = Pair::new();
    let sha = pair.preview();
    let hook = pair.copy.join(".git/hooks/pre-push");
    let mode = fs::metadata(&hook).unwrap().permissions().mode();
    // Git run by the owner checks only the owner's bit: a group or other bit alone does not
    // make the hook runnable, so the claim refuses it like a missing bit.
    for drifted in [0o654, 0o645, 0o655] {
        fs::set_permissions(&hook, fs::Permissions::from_mode(drifted)).unwrap();
        for args in [
            vec!["setup", "--claim-root", "--dry-run"],
            vec!["setup", "--claim-root", "--expect", sha.as_str()],
        ] {
            assert_hook_evidence_refused(&pair, &args);
            let report = pair.copy_run(&args);
            let diagnostic = &report["diagnostics"][0];
            let message = diagnostic["message"].as_str().unwrap();
            assert!(
                message.contains("pre-push")
                    && message.contains("group or other users")
                    && message.contains("Git run by the file owner"),
                "{drifted:o}: {report}"
            );
            assert!(
                diagnostic["remedy"].as_str().unwrap().contains("chmod u+x"),
                "{drifted:o}: {report}"
            );
        }
    }
    fs::set_permissions(&hook, fs::Permissions::from_mode(mode)).unwrap();
    let claimed = pair.copy_run(&["setup", "--claim-root", "--expect", &pair.preview()]);
    assert_eq!(claimed["ok"], true, "{claimed}");
}

/// Every proof-bearing journal under the checkout's private state.
#[cfg(unix)]
fn journals(root: &Path) -> Vec<PathBuf> {
    tree(&root.join(".git/specgit-v2"))
        .into_keys()
        .filter(|path| path.file_name().is_some_and(|name| name == "journal.json"))
        .map(|path| root.join(".git/specgit-v2").join(path))
        .collect()
}

/// Rewrite the mode the history recorded for a hook, as an earlier SpecGit
/// version or a hook saved without an execute bit leaves it. Returns how many
/// journal entries were edited. The hook file itself is not touched.
#[cfg(unix)]
fn record_hook_mode(root: &Path, stage: &str, mode: u32) -> usize {
    let mut edited = 0;
    for journal in journals(root) {
        let mut value: Value = serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
        let mut touched = false;
        for entry in value["entries"].as_array_mut().unwrap() {
            let is_hook = entry["path"]
                .as_str()
                .is_some_and(|path| path.ends_with(&format!(".git/hooks/{stage}")));
            if is_hook && entry["after_permissions"]["unix_mode"].is_u64() {
                entry["after_permissions"]["unix_mode"] = json!(mode);
                touched = true;
                edited += 1;
            }
        }
        if touched {
            fs::write(&journal, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
        }
    }
    edited
}

/// The modes every journal currently records after writing the hook.
#[cfg(unix)]
fn recorded_hook_modes(root: &Path, stage: &str) -> Vec<u64> {
    let mut modes = Vec::new();
    for journal in journals(root) {
        let value: Value = serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
        for entry in value["entries"].as_array().unwrap() {
            if entry["path"]
                .as_str()
                .is_some_and(|path| path.ends_with(&format!(".git/hooks/{stage}")))
                && let Some(mode) = entry["after_permissions"]["unix_mode"].as_u64()
            {
                modes.push(mode);
            }
        }
    }
    modes
}

#[cfg(unix)]
#[test]
fn a_hook_recorded_without_execute_permission_is_re_recorded_by_the_confirmed_claim() {
    use std::os::unix::fs::PermissionsExt;
    for stage in ["pre-commit", "pre-push"] {
        let pair = Pair::new();
        let hook = pair.copy.join(".git/hooks").join(stage);
        let on_disk = fs::metadata(&hook).unwrap().permissions().mode() & 0o7777;
        assert_eq!(on_disk & 0o111, 0o111, "{stage} starts executable");
        // The history recorded this hook as 0644; the file is executable now.
        assert!(record_hook_mode(&pair.copy, stage, 0o644) > 0);

        // The preview succeeds, lists the permission change as reviewed evidence
        // and writes nothing.
        let before = tree(&pair.copy);
        let preview = pair.copy_run(&["setup", "--claim-root", "--dry-run"]);
        assert_eq!(preview["ok"], true, "{stage}: {preview}");
        assert_eq!(before, tree(&pair.copy), "the preview must write nothing");
        assert_eq!(
            fs::metadata(&hook).unwrap().permissions().mode() & 0o7777,
            on_disk,
            "the claim never chmods"
        );
        let changes = preview["evidence"]["permission_changes"]
            .as_array()
            .unwrap();
        assert!(!changes.is_empty(), "{stage}: {preview}");
        for change in changes {
            assert!(
                change["path"]
                    .as_str()
                    .unwrap()
                    .ends_with(&format!(".git/hooks/{stage}")),
                "{change}"
            );
            assert_eq!(change["change"], "record_executable", "{change}");
            assert!(
                change["recorded"]
                    .as_str()
                    .unwrap()
                    .contains("unix_mode=0644"),
                "{change}"
            );
            assert!(
                change["observed"]
                    .as_str()
                    .unwrap()
                    .contains(&format!("unix_mode={on_disk:04o}")),
                "{change}"
            );
        }
        let sha = preview["evidence"]["preview_sha256"]
            .as_str()
            .unwrap()
            .to_owned();

        // A digest that is not the reviewed one writes nothing.
        let stale = pair.copy_run(&["setup", "--claim-root", "--expect", &"0".repeat(64)]);
        assert_eq!(first_code(&stale), "concurrent_edit", "{stale}");
        assert_eq!(before, tree(&pair.copy));

        let claimed = pair.copy_run(&["setup", "--claim-root", "--expect", &sha]);
        assert_eq!(claimed["ok"], true, "{stage}: {claimed}");
        assert_eq!(claimed["status"], "claimed");
        assert_eq!(
            claimed["evidence"]["permission_changes"],
            preview["evidence"]["permission_changes"]
        );
        assert_eq!(
            fs::metadata(&hook).unwrap().permissions().mode() & 0o7777,
            on_disk,
            "the claim never chmods"
        );
        // The record now says what the file is, and every later command agrees.
        assert!(
            recorded_hook_modes(&pair.copy, stage)
                .iter()
                .all(|mode| *mode == u64::from(on_disk)),
            "{:?}",
            recorded_hook_modes(&pair.copy, stage)
        );
        for args in [
            vec!["doctor", "--offline"],
            vec!["setup", "--dry-run"],
            vec!["init", "--provider", "github", "--mirror-claude"],
        ] {
            let report = pair.copy_run(&args);
            assert_eq!(report["ok"], true, "{stage} {args:?}: {report}");
        }

        // Rolling the claim back restores the previous record and root.
        let transaction = claimed["evidence"]["transaction"]["transaction"]
            .as_str()
            .unwrap()
            .to_owned();
        let rolled = pair.copy_run(&["setup", "--claim-root", "--rollback", &transaction]);
        assert_eq!(rolled["ok"], true, "{stage}: {rolled}");
        assert!(
            recorded_hook_modes(&pair.copy, stage)
                .iter()
                .all(|mode| *mode == 0o644),
            "{:?}",
            recorded_hook_modes(&pair.copy, stage)
        );
    }
}

#[cfg(unix)]
#[test]
fn both_hooks_recorded_without_execute_permission_are_re_recorded_in_one_claim() {
    use std::os::unix::fs::PermissionsExt;
    let pair = Pair::new();
    let mut on_disk = Vec::new();
    for stage in ["pre-commit", "pre-push"] {
        let hook = pair.copy.join(".git/hooks").join(stage);
        on_disk.push(fs::metadata(&hook).unwrap().permissions().mode() & 0o7777);
        assert!(record_hook_mode(&pair.copy, stage, 0o644) > 0);
    }
    let preview = pair.copy_run(&["setup", "--claim-root", "--dry-run"]);
    assert_eq!(preview["ok"], true, "{preview}");
    let changes = preview["evidence"]["permission_changes"]
        .as_array()
        .unwrap();
    for stage in ["pre-commit", "pre-push"] {
        assert!(
            changes.iter().any(|change| change["path"]
                .as_str()
                .unwrap()
                .ends_with(&format!(".git/hooks/{stage}"))),
            "{stage}: {preview}"
        );
    }
    let sha = preview["evidence"]["preview_sha256"]
        .as_str()
        .unwrap()
        .to_owned();
    let claimed = pair.copy_run(&["setup", "--claim-root", "--expect", &sha]);
    assert_eq!(claimed["ok"], true, "{claimed}");
    // A journal holding both hooks keeps both re-recorded modes.
    for (stage, mode) in ["pre-commit", "pre-push"].into_iter().zip(on_disk) {
        let modes = recorded_hook_modes(&pair.copy, stage);
        assert!(
            !modes.is_empty() && modes.iter().all(|recorded| *recorded == u64::from(mode)),
            "{stage}: {modes:?}"
        );
    }
    let report = pair.copy_run(&["doctor", "--offline"]);
    assert_eq!(report["ok"], true, "{report}");
}

#[cfg(unix)]
#[test]
fn any_other_permission_difference_on_a_recorded_hook_still_blocks_the_claim() {
    use std::os::unix::fs::PermissionsExt;
    // (mode the history recorded, mode the hook has now)
    let cases: [(&str, u32, u32); 6] = [
        // another bit changed besides the execute bit
        ("group write gained", 0o644, 0o775),
        // only the group may execute it, so Git run by the owner skips it; the
        // runnable check refuses it first, naming the owner's missing bit
        ("group execute only", 0o644, 0o654),
        ("read-only state differs", 0o444, 0o755),
        ("setuid gained", 0o644, 0o4755),
        // the record is executable already: the existing exact comparison
        ("execute bits differ", 0o755, 0o744),
        ("recorded executable, now narrower", 0o775, 0o755),
    ];
    for (label, recorded, observed) in cases {
        let pair = Pair::new();
        let stage = "pre-commit";
        let hook = pair.copy.join(".git/hooks").join(stage);
        assert!(record_hook_mode(&pair.copy, stage, recorded) > 0);
        fs::set_permissions(&hook, fs::Permissions::from_mode(observed)).unwrap();
        let bytes = fs::read(&hook).unwrap();
        // A refusal has no preview digest; use a well-formed stale one.
        let sha = "0".repeat(64);
        for args in [
            vec!["setup", "--claim-root", "--dry-run"],
            vec!["setup", "--claim-root", "--expect", sha.as_str()],
        ] {
            // A hook Git would skip is hook evidence; every other difference is
            // the ownership proof of the recorded history.
            if label == "group execute only" {
                assert_hook_evidence_refused(&pair, &args);
            } else {
                assert_refused_unchanged(&pair, &args);
            }
            let report = pair.copy_run(&args);
            let message = report["diagnostics"][0]["message"].as_str().unwrap();
            let expected = if label == "group execute only" {
                "group or other users"
            } else {
                "Recorded permissions do not match"
            };
            assert!(message.contains(expected), "{label}: {report}");
            assert!(
                report["evidence"]["permission_changes"].is_null(),
                "{label}"
            );
        }
        assert_eq!(fs::read(&hook).unwrap(), bytes, "{label}");
        assert_eq!(
            fs::metadata(&hook).unwrap().permissions().mode() & 0o7777,
            observed,
            "{label}: the hook permissions are untouched"
        );
    }
}

#[test]
fn a_git_hook_with_a_non_shell_shebang_blocks_the_claim_until_restored() {
    for stage in ["pre-commit", "pre-push"] {
        let pair = Pair::new();
        let sha = pair.preview();
        let hook = pair.copy.join(".git/hooks").join(stage);
        let original = fs::read_to_string(&hook).unwrap();
        let first = original.lines().next().unwrap();
        assert!(first.starts_with("#!") && first.ends_with("sh"), "{first}");
        // The managed block and the execute bit stay intact; only the
        // interpreter changes, so Git would run the shell guard with Python.
        let edited = original.replacen(first, "#!/usr/bin/python3", 1);
        fs::write(&hook, &edited).unwrap();

        for args in [
            vec!["setup", "--claim-root", "--dry-run"],
            vec!["setup", "--claim-root", "--expect", sha.as_str()],
        ] {
            assert_hook_evidence_refused(&pair, &args);
            let report = pair.copy_run(&args);
            let diagnostic = &report["diagnostics"][0];
            let message = diagnostic["message"].as_str().unwrap();
            assert!(
                message.contains(stage) && message.contains("not a supported shell script"),
                "{stage}: {report}"
            );
            let remedy = diagnostic["remedy"].as_str().unwrap();
            assert!(remedy.contains("#!/bin/sh"), "{stage}: {report}");
            assert!(
                remedy.contains(pair.copy.to_str().unwrap()) && remedy.contains(stage),
                "the remedy names the owner worktree and the hook: {stage}: {report}"
            );
        }

        fs::write(&hook, &original).unwrap();
        let claimed = pair.copy_run(&["setup", "--claim-root", "--expect", &pair.preview()]);
        assert_eq!(claimed["ok"], true, "{stage}: {claimed}");
        let doctor = pair.copy_run(&["doctor", "--offline"]);
        assert_eq!(doctor["ok"], true, "{stage}: {doctor}");
    }
}

#[test]
fn a_guard_receipt_missing_one_of_its_two_hooks_blocks_the_claim_until_restored() {
    for stage in ["pre-push", "pre-commit"] {
        let pair = Pair::new();
        let sha = pair.preview();
        let path = pair.copy.join(".git/specgit-v2/setup-guard-hooks.json");
        let original = fs::read(&path).unwrap();
        // Version and generation stay valid; only one hook entry is gone.
        let mut value: Value = serde_json::from_slice(&original).unwrap();
        value["hooks"].as_object_mut().unwrap().remove(stage);
        fs::write(&path, serde_json::to_vec_pretty(&value).unwrap()).unwrap();

        for args in [
            vec!["setup", "--claim-root", "--dry-run"],
            vec!["setup", "--claim-root", "--expect", sha.as_str()],
        ] {
            assert_refused_unchanged(&pair, &args);
            let report = pair.copy_run(&args);
            assert!(
                report["diagnostics"][0]["message"]
                    .as_str()
                    .unwrap()
                    .contains("exactly the pre-commit and pre-push"),
                "{stage}: {report}"
            );
        }

        fs::write(&path, &original).unwrap();
        let claimed = pair.copy_run(&["setup", "--claim-root", "--expect", &pair.preview()]);
        assert_eq!(claimed["ok"], true, "{stage}: {claimed}");
        let doctor = pair.copy_run(&["doctor", "--offline"]);
        assert_eq!(doctor["ok"], true, "{stage}: {doctor}");
    }
}

#[test]
fn a_setup_guard_receipt_with_an_edited_generation_blocks_the_claim_until_restored() {
    let pair = Pair::new();
    let sha = pair.preview();
    let path = pair.copy.join(".git/specgit-v2/setup-guard-hooks.json");
    let original = fs::read(&path).unwrap();
    // Still a well-formed receipt, but no recorded transaction wrote it.
    let mut value: Value = serde_json::from_slice(&original).unwrap();
    assert!(value["generation"].is_string(), "{value}");
    value["generation"] = Value::String("ab".repeat(32));
    fs::write(&path, serde_json::to_vec_pretty(&value).unwrap()).unwrap();

    for args in [
        vec!["setup", "--claim-root", "--dry-run"],
        vec!["setup", "--claim-root", "--expect", sha.as_str()],
    ] {
        assert_refused_unchanged(&pair, &args);
        let report = pair.copy_run(&args);
        assert!(
            report["diagnostics"][0]["message"]
                .as_str()
                .unwrap()
                .contains("cannot be proved from the recorded history"),
            "{report}"
        );
    }

    fs::write(&path, &original).unwrap();
    let claimed = pair.copy_run(&["setup", "--claim-root", "--expect", &pair.preview()]);
    assert_eq!(claimed["ok"], true, "{claimed}");
    let doctor = pair.copy_run(&["doctor", "--offline"]);
    assert_eq!(doctor["ok"], true, "{doctor}");
}

#[test]
fn an_invalid_guard_receipt_block_is_refused_before_any_hook_is_judged() {
    let pair = Pair::new();
    let sha = pair.preview();
    let path = pair.copy.join(".git/specgit-v2/setup-guard-hooks.json");
    let original = fs::read(&path).unwrap();
    let mut value: Value = serde_json::from_slice(&original).unwrap();
    value["hooks"]["pre-push"]["block"] = Value::String("not a guard block\n".into());
    fs::write(&path, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
    // The hook judged first is damaged too; the invalid receipt still wins.
    let hook = pair.copy.join(".git/hooks/pre-commit");
    let aside = pair.copy.join(".git/hooks/pre-commit.aside");
    fs::rename(&hook, &aside).unwrap();

    for args in [
        vec!["setup", "--claim-root", "--dry-run"],
        vec!["setup", "--claim-root", "--expect", sha.as_str()],
    ] {
        assert_refused_unchanged(&pair, &args);
        let report = pair.copy_run(&args);
        assert_eq!(report["exit"], 3, "{report}");
        assert!(
            report["diagnostics"][0]["message"]
                .as_str()
                .unwrap()
                .contains("invalid format"),
            "{report}"
        );
    }

    fs::rename(&aside, &hook).unwrap();
    fs::write(&path, &original).unwrap();
    let claimed = pair.copy_run(&["setup", "--claim-root", "--expect", &pair.preview()]);
    assert_eq!(claimed["ok"], true, "{claimed}");
}

#[test]
fn guard_hooks_without_any_guard_receipt_block_the_claim_until_the_receipt_returns() {
    let pair = Pair::new();
    let sha = pair.preview();
    let path = pair.copy.join(".git/specgit-v2/setup-guard-hooks.json");
    let original = fs::read(&path).unwrap();
    let mode_source = pair
        .copy
        .join(".git/specgit-v2/agent-assets/ownership.json");
    // The checkout lost the receipt but kept the hooks that carry the marker.
    fs::remove_file(&path).unwrap();

    for args in [
        vec!["setup", "--claim-root", "--dry-run"],
        vec!["setup", "--claim-root", "--expect", sha.as_str()],
    ] {
        assert_refused_unchanged(&pair, &args);
        let report = pair.copy_run(&args);
        assert!(
            report["diagnostics"][0]["message"]
                .as_str()
                .unwrap()
                .contains("no Git guard ownership receipt exists"),
            "{report}"
        );
    }

    let mode = fs::metadata(&mode_source).unwrap().permissions();
    fs::write(&path, &original).unwrap();
    fs::set_permissions(&path, mode).unwrap();
    let claimed = pair.copy_run(&["setup", "--claim-root", "--expect", &pair.preview()]);
    assert_eq!(claimed["ok"], true, "{claimed}");
    let doctor = pair.copy_run(&["doctor", "--offline"]);
    assert_eq!(doctor["ok"], true, "{doctor}");
}

#[test]
fn independent_and_setup_guard_receipts_together_block_the_claim_until_one_is_removed() {
    let pair = Pair::new();
    let sha = pair.preview();
    let state = pair.copy.join(".git/specgit-v2");
    // Doctor refuses a worktree that both guard sources claim; so must the claim.
    fs::copy(
        state.join("setup-guard-hooks.json"),
        state.join("guard-hooks.json"),
    )
    .unwrap();
    for args in [
        vec!["setup", "--claim-root", "--dry-run"],
        vec!["setup", "--claim-root", "--expect", sha.as_str()],
    ] {
        assert_refused_unchanged(&pair, &args);
        let report = pair.copy_run(&args);
        assert!(
            report["diagnostics"][0]["message"]
                .as_str()
                .unwrap()
                .contains("both claim this worktree"),
            "{report}"
        );
    }
    fs::remove_file(state.join("guard-hooks.json")).unwrap();
    let claimed = pair.copy_run(&["setup", "--claim-root", "--expect", &pair.preview()]);
    assert_eq!(claimed["ok"], true, "{claimed}");
    let doctor = pair.copy_run(&["doctor", "--offline"]);
    assert_eq!(doctor["ok"], true, "{doctor}");
}

#[test]
fn a_codex_override_that_shadows_the_shared_guidance_blocks_the_claim() {
    let pair = Pair::new();
    let sha = pair.preview();
    let override_path = pair.copy.join("AGENTS.override.md");
    fs::write(&override_path, "# Local Codex rules\n").unwrap();

    for args in [
        vec!["setup", "--claim-root", "--dry-run"],
        vec!["setup", "--claim-root", "--expect", sha.as_str()],
    ] {
        assert_refused_unchanged(&pair, &args);
        let report = pair.copy_run(&args);
        assert_eq!(first_code(&report), "ownership_conflict", "{report}");
        assert!(
            report["diagnostics"][0]["message"]
                .as_str()
                .unwrap()
                .contains("Codex override shadows"),
            "{report}"
        );
    }

    // A blank override hides nothing, exactly as doctor judges it.
    fs::write(&override_path, "\n  \n").unwrap();
    let claimed = pair.copy_run(&["setup", "--claim-root", "--expect", &pair.preview()]);
    assert_eq!(claimed["ok"], true, "{claimed}");
    // Removing the override never matters to the claim; a real one added later
    // is doctor's finding and still is.
    fs::remove_file(&override_path).unwrap();
    let doctor = pair.copy_run(&["doctor", "--offline"]);
    assert_eq!(doctor["ok"], true, "{doctor}");
}

/// Everything the claim may rewrite or must keep, except the transaction
/// directories, which legitimately gain a rolled-back journal on failure.
fn without_transactions(mut files: BTreeMap<PathBuf, Vec<u8>>) -> BTreeMap<PathBuf, Vec<u8>> {
    files.retain(|path, _| {
        !path
            .components()
            .any(|part| part.as_os_str() == "transactions")
    });
    files
}

#[test]
fn an_asset_changed_after_the_claim_was_planned_fails_the_claim_with_the_receipt_intact() {
    type Mutate = fn(&Path);
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut cases: Vec<(&str, Mutate)> = vec![
        ("skill", |root| {
            let path = root.join(".agents/skills/specgit-native/SKILL.md");
            let mut text = fs::read_to_string(&path).unwrap();
            text.push_str("\nedited while claiming\n");
            fs::write(path, text).unwrap();
        }),
        ("instruction file", |root| {
            let path = root.join("AGENTS.md");
            let mut text = fs::read_to_string(&path).unwrap();
            text.push_str("\nedited while claiming\n");
            fs::write(path, text).unwrap();
        }),
        ("host settings", |root| {
            let path = root.join(".claude/settings.json");
            let mut text = fs::read_to_string(&path).unwrap();
            text.push('\n');
            fs::write(path, text).unwrap();
        }),
        ("codex override", |root| {
            fs::write(root.join("AGENTS.override.md"), "# Local override\n").unwrap();
        }),
        ("git guard hook", |root| {
            let path = root.join(".git/hooks/pre-commit");
            let mut text = fs::read_to_string(&path).unwrap();
            text.push_str("\n# edited while claiming\n");
            fs::write(path, text).unwrap();
        }),
    ];
    #[cfg(unix)]
    cases.push(("git guard hook permissions", |root| {
        use std::os::unix::fs::PermissionsExt;
        let path = root.join(".git/hooks/pre-push");
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode & !0o111)).unwrap();
    }));
    for (name, mutate) in cases {
        let pair = Pair::new();
        let sha = pair.preview();
        let pause = tempfile::tempdir().unwrap();
        // The pause point exists only in the fixture build. It holds the claim
        // inside its lock, after planning and before the first record write.
        let child = pair
            .fixture_command(&pair.copy, &["setup", "--claim-root", "--expect", &sha])
            .env("SPECGIT_FIXTURE_ASSET_PAUSE", "before-write:0")
            .env("SPECGIT_FIXTURE_ASSET_PAUSE_DIR", pause.path())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !pause.path().join("ready").exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "{name}: the claim never paused"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        mutate(&pair.copy);
        let edited = without_transactions(tree(&pair.copy));
        fs::write(pause.path().join("go"), b"go").unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(!output.status.success(), "{name}: {output:?}");
        let report: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(report["ok"], false, "{name}: {report}");
        assert_eq!(first_code(&report), "concurrent_edit", "{name}: {report}");
        assert_eq!(
            edited,
            without_transactions(tree(&pair.copy)),
            "{name}: a failed claim must leave every record and asset as found"
        );
        let receipt = fs::read_to_string(
            pair.copy
                .join(".git/specgit-v2/agent-assets/ownership.json"),
        )
        .unwrap();
        assert!(
            receipt.contains(&serde_json::to_string(&*pair.original.to_string_lossy()).unwrap()),
            "{name}: the receipt must still record the original root"
        );
    }
}

#[test]
fn a_claim_that_leaves_doctor_failing_is_rolled_back_with_the_receipt_intact() {
    let pair = Pair::new();
    let sha = pair.preview();
    let pause = tempfile::tempdir().unwrap();
    let child = pair
        .fixture_command(&pair.copy, &["setup", "--claim-root", "--expect", &sha])
        .env("SPECGIT_FIXTURE_ASSET_PAUSE", "before-write:0")
        .env("SPECGIT_FIXTURE_ASSET_PAUSE_DIR", pause.path())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !pause.path().join("ready").exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "the claim never paused"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    // Git's hooks path is an input doctor reads but the claim pins no snapshot
    // of, so it changes between planning and the write without any dependency
    // noticing. Only the post-write health check can see it.
    let elsewhere = pair.copy.join(".git/elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    git(&pair.copy, &["config", "core.hooksPath", ".git/elsewhere"]);
    let edited = without_transactions(tree(&pair.copy));
    fs::write(pause.path().join("go"), b"go").unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["ok"], false, "{report}");
    assert_eq!(first_code(&report), "ownership_conflict", "{report}");
    let message = report["diagnostics"][0]["message"].as_str().unwrap();
    assert!(
        message.contains("rolled back") && message.contains("(setup check)"),
        "{report}"
    );
    assert_eq!(
        edited,
        without_transactions(tree(&pair.copy)),
        "a rolled-back claim must leave every record and asset as found"
    );
    let receipt = fs::read_to_string(
        pair.copy
            .join(".git/specgit-v2/agent-assets/ownership.json"),
    )
    .unwrap();
    assert!(
        receipt.contains(&serde_json::to_string(&*pair.original.to_string_lossy()).unwrap()),
        "the receipt must still record the original root"
    );
}

/// A backup in the exact format `specgit migrate` writes before it retires v1
/// assets (`migration/<preview_sha256>.json` with `version`, `root`, `git_dir`,
/// `preview_sha256` and `entries[{path, sha256, base64, readonly}]`). It is
/// built here only to damage it in controlled ways; that the claim keeps a
/// backup `migrate` really wrote is covered by the contract test in
/// `tests/migrate.rs`, which runs `migrate --apply` on a v1 project.
/// `edit` may damage the document; the returned path is the file in the copy.
fn write_migration_backup(pair: &Pair, name: &str, edit: impl FnOnce(&mut Value)) -> PathBuf {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let retired = b"scope: old\n";
    let mut backup = json!({
        "version": 2,
        "root": pair.original,
        "git_dir": pair.original.join(".git"),
        "preview_sha256": name,
        "entries": [{
            "path": pair.original.join("spec_git/scopes/old.yaml"),
            "sha256": specgit::assets::hash(retired),
            "base64": STANDARD.encode(retired),
            "readonly": false,
        }],
    });
    edit(&mut backup);
    let directory = pair.copy.join(".git/specgit-v2/migration");
    fs::create_dir_all(&directory).unwrap();
    let path = directory.join(format!("{name}.json"));
    fs::write(&path, serde_json::to_vec(&backup).unwrap()).unwrap();
    path
}

fn backup_name(seed: &str) -> String {
    specgit::assets::hash(seed.as_bytes())
}

#[test]
fn a_migration_backup_naming_the_recorded_root_is_kept_and_the_claim_succeeds() {
    let pair = Pair::new();
    let plain = pair.preview();
    let name = backup_name("first");
    let backup = write_migration_backup(&pair, &name, |_| {});
    let kept = fs::read(&backup).unwrap();
    let before = tree(&pair.copy);

    let report = pair.copy_run(&["setup", "--claim-root", "--dry-run"]);
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(before, tree(&pair.copy), "dry-run must write nothing");
    let retained = report["evidence"]["retained_migration_backups"]
        .as_array()
        .unwrap();
    assert_eq!(retained.len(), 1, "{report}");
    assert_eq!(retained[0]["path"], json!(backup), "{report}");
    assert_eq!(retained[0]["sha256"], json!(specgit::assets::hash(&kept)));
    let note = retained[0]["note"].as_str().unwrap();
    assert!(
        note.contains("previous root") && note.contains("manual recovery only"),
        "{note}"
    );
    let sha = report["evidence"]["preview_sha256"].as_str().unwrap();
    assert_ne!(sha, plain, "the retained backup is part of the preview");
    assert!(
        !report["evidence"]["records"]
            .as_array()
            .unwrap()
            .iter()
            .any(|record| record["path"] == json!(backup)),
        "a retained backup is never rewritten: {report}"
    );

    let claimed = pair.copy_run(&["setup", "--claim-root", "--expect", sha]);
    assert_eq!(claimed["ok"], true, "{claimed}");
    assert_eq!(claimed["status"], "claimed");
    assert_eq!(
        claimed["evidence"]["retained_migration_backups"][0]["path"],
        json!(backup)
    );
    assert_eq!(
        fs::read(&backup).unwrap(),
        kept,
        "the backup bytes are kept as found"
    );
    let doctor = pair.copy_run(&["doctor", "--offline"]);
    assert_eq!(doctor["ok"], true, "{doctor}");
    // Rolling the claim back also leaves the backup alone.
    let rolled = pair.copy_run(&[
        "setup",
        "--claim-root",
        "--rollback",
        claimed["evidence"]["transaction"]["transaction"]
            .as_str()
            .unwrap(),
    ]);
    assert_eq!(rolled["ok"], true, "{rolled}");
    assert_eq!(fs::read(&backup).unwrap(), kept);
}

/// `migrate` writes `null` for an asset that was absent (no digest, no bytes) or
/// whose permissions were not read, and may write no entries at all. Those are
/// still its backups and are kept.
#[test]
fn a_migration_backup_with_absent_values_or_no_entries_is_kept() {
    type Edit = fn(&mut Value);
    let cases: Vec<(&str, &str, Edit)> = vec![
        ("an entry records absent values", "absent", |backup| {
            let entry = &mut backup["entries"][0];
            entry["sha256"] = Value::Null;
            entry["base64"] = Value::Null;
            entry["readonly"] = Value::Null;
        }),
        ("the backup has no entries", "empty", |backup| {
            backup["entries"] = json!([]);
        }),
    ];
    for (what, seed, edit) in cases {
        let pair = Pair::new();
        let backup = write_migration_backup(&pair, &backup_name(seed), edit);
        let report = pair.copy_run(&["setup", "--claim-root", "--dry-run"]);
        assert_eq!(report["ok"], true, "{what}: {report}");
        let retained = report["evidence"]["retained_migration_backups"]
            .as_array()
            .unwrap();
        assert_eq!(retained.len(), 1, "{what}: {report}");
        assert_eq!(retained[0]["path"], json!(backup), "{what}: {report}");
    }
}

#[test]
fn a_migration_backup_added_or_changed_after_the_preview_invalidates_it() {
    let pair = Pair::new();
    write_migration_backup(&pair, &backup_name("first"), |_| {});
    let sha = pair.preview();

    // A second backup that appears after the preview.
    write_migration_backup(&pair, &backup_name("second"), |_| {});
    let before = tree(&pair.copy);
    let added = pair.copy_run(&["setup", "--claim-root", "--expect", &sha]);
    assert_eq!(added["ok"], false, "{added}");
    assert_eq!(first_code(&added), "concurrent_edit", "{added}");
    assert_eq!(before, tree(&pair.copy), "a stale preview writes nothing");

    // A reviewed backup whose bytes change after the preview.
    let pair = Pair::new();
    let backup = write_migration_backup(&pair, &backup_name("first"), |_| {});
    let sha = pair.preview();
    let mut text = fs::read(&backup).unwrap();
    text.push(b'\n');
    fs::write(&backup, text).unwrap();
    let before = tree(&pair.copy);
    let changed = pair.copy_run(&["setup", "--claim-root", "--expect", &sha]);
    assert_eq!(changed["ok"], false, "{changed}");
    assert_eq!(first_code(&changed), "concurrent_edit", "{changed}");
    assert_eq!(before, tree(&pair.copy), "a stale preview writes nothing");
}

#[test]
fn a_migration_backup_changed_while_the_claim_holds_its_lock_fails_the_claim() {
    let pair = Pair::new();
    let backup = write_migration_backup(&pair, &backup_name("first"), |_| {});
    let sha = pair.preview();
    let pause = tempfile::tempdir().unwrap();
    let child = pair
        .fixture_command(&pair.copy, &["setup", "--claim-root", "--expect", &sha])
        .env("SPECGIT_FIXTURE_ASSET_PAUSE", "before-write:0")
        .env("SPECGIT_FIXTURE_ASSET_PAUSE_DIR", pause.path())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !pause.path().join("ready").exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "the claim never paused"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let mut text = fs::read(&backup).unwrap();
    text.push(b'\n');
    fs::write(&backup, text).unwrap();
    let edited = without_transactions(tree(&pair.copy));
    fs::write(pause.path().join("go"), b"go").unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(first_code(&report), "concurrent_edit", "{report}");
    assert_eq!(edited, without_transactions(tree(&pair.copy)));
}

#[test]
fn a_migration_file_that_is_not_an_authentic_backup_still_blocks_the_claim() {
    type Edit = fn(&mut Value);
    let cases: Vec<(&str, &str, Edit)> = vec![
        ("digest differs from the name", "a", |backup| {
            backup["preview_sha256"] = json!("f".repeat(64));
        }),
        ("root is another path", "b", |backup| {
            backup["root"] = json!("/somewhere/else");
        }),
        ("root is missing", "c", |backup| {
            backup.as_object_mut().unwrap().remove("root");
        }),
        ("unknown version", "d", |backup| {
            backup["version"] = json!(1);
        }),
        ("entries are not a list", "e", |backup| {
            backup["entries"] = json!("none");
        }),
        ("an entry is not a record", "f", |backup| {
            backup["entries"] = json!(["none"]);
        }),
        ("an entry lacks a field", "g", |backup| {
            backup["entries"][0]
                .as_object_mut()
                .unwrap()
                .remove("readonly");
        }),
        ("git_dir is missing", "h", |backup| {
            backup.as_object_mut().unwrap().remove("git_dir");
        }),
        ("the backup is a positional list", "i", |backup| {
            let fields = ["version", "root", "git_dir", "preview_sha256", "entries"];
            let positional: Vec<Value> = fields.iter().map(|key| backup[key].clone()).collect();
            *backup = Value::Array(positional);
        }),
        ("an entry is a positional list", "j", |backup| {
            let entry = backup["entries"][0].clone();
            let fields = ["path", "sha256", "base64", "readonly"];
            let positional: Vec<Value> = fields.iter().map(|key| entry[key].clone()).collect();
            backup["entries"] = json!([positional]);
        }),
    ];
    for (what, seed, edit) in cases {
        let pair = Pair::new();
        let sha = pair.preview();
        write_migration_backup(&pair, &backup_name(seed), edit);
        assert_refused_unchanged(&pair, &["setup", "--claim-root", "--dry-run"]);
        let before = tree(&pair.copy);
        let apply = pair.copy_run(&["setup", "--claim-root", "--expect", &sha]);
        assert_eq!(apply["ok"], false, "{what}: {apply}");
        assert_eq!(first_code(&apply), "ownership_conflict", "{what}: {apply}");
        assert_eq!(
            before,
            tree(&pair.copy),
            "{what}: refusal must write nothing"
        );
    }
}

#[test]
fn a_damaged_or_misplaced_migration_file_still_blocks_the_claim() {
    let name = backup_name("shape");
    type Install = fn(&Pair, &str);
    let layouts: Vec<(&str, Install)> = vec![
        ("truncated JSON", |pair: &Pair, name: &str| {
            let path = write_migration_backup(pair, name, |_| {});
            let bytes = fs::read(&path).unwrap();
            fs::write(&path, &bytes[..bytes.len() - 20]).unwrap();
        }),
        ("not hexadecimal in the name", |pair: &Pair, name: &str| {
            let path = write_migration_backup(pair, name, |_| {});
            fs::rename(
                &path,
                path.with_file_name(format!("{}.json", "z".repeat(64))),
            )
            .unwrap();
        }),
        ("uppercase digest in the name", |pair: &Pair, name: &str| {
            let upper = name.to_ascii_uppercase();
            let path = write_migration_backup(pair, &upper, |_| {});
            assert!(path.ends_with(format!("{upper}.json")));
        }),
        ("name is not a full digest", |pair: &Pair, name: &str| {
            let path = write_migration_backup(pair, name, |_| {});
            fs::rename(&path, path.with_file_name("backup.json")).unwrap();
        }),
        ("wrong extension", |pair: &Pair, name: &str| {
            let path = write_migration_backup(pair, name, |_| {});
            fs::rename(&path, path.with_file_name(format!("{name}.json.bak"))).unwrap();
        }),
        (
            "outside the migration directory",
            |pair: &Pair, name: &str| {
                let path = write_migration_backup(pair, name, |_| {});
                fs::rename(
                    &path,
                    pair.copy.join(format!(".git/specgit-v2/{name}.json")),
                )
                .unwrap();
            },
        ),
        (
            "nested below the migration directory",
            |pair: &Pair, name: &str| {
                let path = write_migration_backup(pair, name, |_| {});
                let nested = path.parent().unwrap().join("nested");
                fs::create_dir(&nested).unwrap();
                fs::rename(&path, nested.join(format!("{name}.json"))).unwrap();
            },
        ),
    ];
    for (what, install) in layouts {
        let pair = Pair::new();
        let sha = pair.preview();
        install(&pair, &name);
        assert_refused_unchanged(&pair, &["setup", "--claim-root", "--dry-run"]);
        let before = tree(&pair.copy);
        let apply = pair.copy_run(&["setup", "--claim-root", "--expect", &sha]);
        assert_eq!(apply["ok"], false, "{what}: {apply}");
        assert_eq!(first_code(&apply), "ownership_conflict", "{what}: {apply}");
        assert_eq!(
            before,
            tree(&pair.copy),
            "{what}: refusal must write nothing"
        );
    }
}

#[test]
fn a_valid_backup_beside_a_tampered_one_still_blocks_the_claim() {
    let pair = Pair::new();
    let sha = pair.preview();
    let good = write_migration_backup(&pair, &backup_name("good"), |_| {});
    write_migration_backup(&pair, &backup_name("bad"), |backup| {
        backup["version"] = json!(3);
    });
    let kept = fs::read(&good).unwrap();
    assert_refused_unchanged(&pair, &["setup", "--claim-root", "--dry-run"]);
    assert_refused_unchanged(&pair, &["setup", "--claim-root", "--expect", &sha]);
    assert_eq!(fs::read(&good).unwrap(), kept);
}

/// A real `specgit watch` subscription made in the original checkout, carried to
/// the copy as the copy carried the rest of `.git`. Returns the state file in
/// the copy, `subscriptions/<64 hex>/state.json`.
fn watch_subscription(pair: &Pair) -> PathBuf {
    let watched = pair.run(
        &pair.original,
        &[
            "watch",
            "--request",
            "41",
            "--session",
            "session-a",
            "--goal",
            "lifecycle",
            "--once",
        ],
    );
    // The fixture forge does not know request 41: the watch still records the
    // subscription and its event, which is what the claim meets.
    assert_eq!(watched["status"], "unknown", "{watched}");
    let subscriptions = pair.original.join(".git/specgit-v2/subscriptions");
    let target = pair.copy.join(".git/specgit-v2/subscriptions");
    fs::remove_dir_all(&target).ok();
    copy_tree(&subscriptions, &target);
    let states: Vec<PathBuf> = fs::read_dir(&target)
        .unwrap()
        .map(|entry| entry.unwrap().path().join("state.json"))
        .filter(|path| path.exists())
        .collect();
    assert_eq!(states.len(), 1, "one subscription is expected");
    let state = states.into_iter().next().unwrap();
    let key = state
        .parent()
        .unwrap()
        .file_name()
        .unwrap()
        .to_str()
        .unwrap();
    assert_eq!(key.len(), 64);
    let text = fs::read_to_string(&state).unwrap();
    assert!(
        text.contains(&serde_json::to_string(&*pair.original.to_string_lossy()).unwrap()),
        "the subscription must record the original root: {text}"
    );
    state
}

#[test]
fn a_watch_subscription_naming_the_recorded_root_is_kept_and_the_claim_succeeds() {
    let pair = Pair::new();
    let plain = pair.preview();
    let state = watch_subscription(&pair);
    let kept = fs::read(&state).unwrap();
    let before = tree(&pair.copy);

    let report = pair.copy_run(&["setup", "--claim-root", "--dry-run"]);
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(before, tree(&pair.copy), "dry-run must write nothing");
    let retained = report["evidence"]["retained_subscriptions"]
        .as_array()
        .unwrap();
    assert_eq!(retained.len(), 1, "{report}");
    assert_eq!(retained[0]["path"], json!(state), "{report}");
    assert_eq!(retained[0]["sha256"], json!(specgit::assets::hash(&kept)));
    let note = retained[0]["note"].as_str().unwrap();
    assert!(
        note.contains("previous root") && note.contains("neither rewrites nor deletes"),
        "{note}"
    );
    assert_eq!(
        report["evidence"]["retained_migration_backups"],
        json!([]),
        "{report}"
    );
    let sha = report["evidence"]["preview_sha256"].as_str().unwrap();
    assert_ne!(
        sha, plain,
        "the retained subscription is part of the preview"
    );
    assert!(
        !report["evidence"]["records"]
            .as_array()
            .unwrap()
            .iter()
            .any(|record| record["path"] == json!(state)),
        "a retained subscription is never rewritten: {report}"
    );

    let claimed = pair.copy_run(&["setup", "--claim-root", "--expect", sha]);
    assert_eq!(claimed["ok"], true, "{claimed}");
    assert_eq!(claimed["status"], "claimed");
    assert_eq!(
        claimed["evidence"]["retained_subscriptions"][0]["path"],
        json!(state)
    );
    assert_eq!(
        fs::read(&state).unwrap(),
        kept,
        "the subscription bytes are kept as found"
    );
    let doctor = pair.copy_run(&["doctor", "--offline"]);
    assert_eq!(doctor["ok"], true, "{doctor}");
    let rolled = pair.copy_run(&[
        "setup",
        "--claim-root",
        "--rollback",
        claimed["evidence"]["transaction"]["transaction"]
            .as_str()
            .unwrap(),
    ]);
    assert_eq!(rolled["ok"], true, "{rolled}");
    assert_eq!(fs::read(&state).unwrap(), kept);
    // After the rollback the same claim is still available and unchanged.
    assert_eq!(pair.preview(), sha);
}

#[test]
fn a_watch_subscription_changed_after_the_preview_invalidates_it() {
    let pair = Pair::new();
    let state = watch_subscription(&pair);
    let sha = pair.preview();
    let mut text = fs::read(&state).unwrap();
    text.push(b'\n');
    fs::write(&state, text).unwrap();
    let before = tree(&pair.copy);
    let changed = pair.copy_run(&["setup", "--claim-root", "--expect", &sha]);
    assert_eq!(changed["ok"], false, "{changed}");
    assert_eq!(first_code(&changed), "concurrent_edit", "{changed}");
    assert_eq!(before, tree(&pair.copy), "a stale preview writes nothing");

    // A subscription that appears after a preview made without it.
    let pair = Pair::new();
    let sha = pair.preview();
    watch_subscription(&pair);
    let before = tree(&pair.copy);
    let added = pair.copy_run(&["setup", "--claim-root", "--expect", &sha]);
    assert_eq!(added["ok"], false, "{added}");
    assert_eq!(first_code(&added), "concurrent_edit", "{added}");
    assert_eq!(before, tree(&pair.copy), "a stale preview writes nothing");
}

#[test]
fn a_watch_subscription_changed_while_the_claim_holds_its_lock_fails_the_claim() {
    let pair = Pair::new();
    let state = watch_subscription(&pair);
    let sha = pair.preview();
    let pause = tempfile::tempdir().unwrap();
    let child = pair
        .fixture_command(&pair.copy, &["setup", "--claim-root", "--expect", &sha])
        .env("SPECGIT_FIXTURE_ASSET_PAUSE", "before-write:0")
        .env("SPECGIT_FIXTURE_ASSET_PAUSE_DIR", pause.path())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !pause.path().join("ready").exists() {
        assert!(
            std::time::Instant::now() < deadline,
            "the claim never paused"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let mut text = fs::read(&state).unwrap();
    text.push(b'\n');
    fs::write(&state, text).unwrap();
    let edited = without_transactions(tree(&pair.copy));
    fs::write(pause.path().join("go"), b"go").unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success(), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(first_code(&report), "concurrent_edit", "{report}");
    assert_eq!(edited, without_transactions(tree(&pair.copy)));
}

#[test]
fn an_unrecognized_subscription_layout_still_blocks_the_claim() {
    fn edit_state(state: &Path, edit: impl FnOnce(&mut Value)) {
        let mut value: Value = serde_json::from_slice(&fs::read(state).unwrap()).unwrap();
        edit(&mut value);
        fs::write(state, serde_json::to_vec(&value).unwrap()).unwrap();
    }
    type Install = fn(&Path);
    let layouts: Vec<(&str, Install)> = vec![
        ("truncated JSON", |state| {
            let bytes = fs::read(state).unwrap();
            fs::write(state, &bytes[..bytes.len() - 20]).unwrap();
        }),
        ("unknown version", |state| {
            edit_state(state, |value| value["version"] = json!(3));
        }),
        ("identity no longer matches the directory key", |state| {
            edit_state(state, |value| value["identity"]["request"] = json!(99));
        }),
        ("identity is another worktree", |state| {
            edit_state(state, |value| {
                value["identity"]["worktree"] = json!("/somewhere/else");
            });
            // Rename the directory to the edited identity's key, so only the
            // worktree condition can refuse it.
            let value: Value = serde_json::from_slice(&fs::read(state).unwrap()).unwrap();
            let identity: specgit::watch_store::Identity =
                serde_json::from_value(value["identity"].clone()).unwrap();
            let held = state.parent().unwrap();
            fs::rename(held, held.with_file_name(identity.key())).unwrap();
        }),
        ("unknown top-level field", |state| {
            edit_state(state, |value| value["extra"] = json!(1));
        }),
        ("events are not a list", |state| {
            edit_state(state, |value| value["events"] = json!("none"));
        }),
        ("typed but outside the bounds watch reads", |state| {
            edit_state(state, |value| {
                value["acknowledged_feedback"] = json!("short");
            });
        }),
        ("unknown identity field", |state| {
            edit_state(state, |value| value["identity"]["extra"] = json!(1));
        }),
        ("directory name is not hexadecimal", |state| {
            let held = state.parent().unwrap();
            fs::rename(held, held.with_file_name("z".repeat(64))).unwrap();
        }),
        ("directory name is uppercase", |state| {
            let held = state.parent().unwrap();
            let upper = held.file_name().unwrap().to_ascii_uppercase();
            fs::rename(held, held.with_file_name(upper)).unwrap();
        }),
        ("directory name is not a full digest", |state| {
            let held = state.parent().unwrap();
            fs::rename(held, held.with_file_name("session-a")).unwrap();
        }),
        ("other file name", |state| {
            fs::rename(state, state.with_file_name("state.json.bak")).unwrap();
        }),
        ("nested below the subscription directory", |state| {
            let nested = state.parent().unwrap().join("nested");
            fs::create_dir(&nested).unwrap();
            fs::rename(state, nested.join("state.json")).unwrap();
        }),
        ("outside a subscription directory", |state| {
            let root = state.parent().unwrap().parent().unwrap();
            fs::rename(state, root.join("state.json")).unwrap();
        }),
        ("another unrecognized file in the directory", |state| {
            let other = state.with_file_name("notes.json");
            fs::copy(state, other).unwrap();
        }),
    ];
    for (what, install) in layouts {
        let pair = Pair::new();
        let sha = pair.preview();
        let state = watch_subscription(&pair);
        install(&state);
        assert_refused_unchanged(&pair, &["setup", "--claim-root", "--dry-run"]);
        let before = tree(&pair.copy);
        let apply = pair.copy_run(&["setup", "--claim-root", "--expect", &sha]);
        assert_eq!(apply["ok"], false, "{what}: {apply}");
        assert_eq!(first_code(&apply), "ownership_conflict", "{what}: {apply}");
        assert_eq!(
            before,
            tree(&pair.copy),
            "{what}: refusal must write nothing"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_symbolic_link_in_the_subscription_state_still_blocks_the_claim() {
    use std::os::unix::fs::symlink;
    for what in ["state file", "subscription directory"] {
        let pair = Pair::new();
        let state = watch_subscription(&pair);
        let held = state.parent().unwrap().to_owned();
        let target = tempfile::tempdir().unwrap();
        if what == "state file" {
            let real = target.path().join("state.json");
            fs::rename(&state, &real).unwrap();
            symlink(&real, &state).unwrap();
        } else {
            let moved = target.path().join("held");
            copy_tree(&held, &moved);
            fs::remove_dir_all(&held).unwrap();
            symlink(&moved, &held).unwrap();
        }
        let before = tree(&pair.copy);
        let report = pair.copy_run(&["setup", "--claim-root", "--dry-run"]);
        assert_eq!(report["ok"], false, "{what}: {report}");
        assert_eq!(
            first_code(&report),
            "ownership_conflict",
            "{what}: {report}"
        );
        assert_eq!(
            before,
            tree(&pair.copy),
            "{what}: refusal must write nothing"
        );
    }
}

#[test]
fn a_valid_subscription_beside_a_tampered_backup_still_blocks_the_claim() {
    let pair = Pair::new();
    let sha = pair.preview();
    let state = watch_subscription(&pair);
    write_migration_backup(&pair, &backup_name("bad"), |backup| {
        backup["version"] = json!(3);
    });
    let kept = fs::read(&state).unwrap();
    assert_refused_unchanged(&pair, &["setup", "--claim-root", "--dry-run"]);
    assert_refused_unchanged(&pair, &["setup", "--claim-root", "--expect", &sha]);
    assert_eq!(fs::read(&state).unwrap(), kept);
}

/// Damage a recorded hook the same way (bytes and mode) in any checkout: replace
/// the shebang, drop the owner's execute bit, or cut out the managed block.
#[cfg(unix)]
fn damage_hook(root: &Path, stage: &str, shebang: bool, drop_bit: bool, block: bool) {
    use std::os::unix::fs::PermissionsExt;
    let hook = root.join(".git/hooks").join(stage);
    let text = fs::read_to_string(&hook).unwrap();
    let mut lines: Vec<&str> = text.lines().collect();
    if block {
        let find = |what: &str| {
            lines
                .iter()
                .position(|line| line.contains(&format!("specgit-v2:{stage}:{what}")))
                .unwrap()
        };
        let (start, end) = (find("start"), find("end"));
        lines.drain(start..=end);
    }
    if shebang {
        lines[0] = "#!/usr/bin/python3";
    }
    fs::write(&hook, format!("{}\n", lines.join("\n"))).unwrap();
    let mode = if drop_bit { 0o644 } else { 0o755 };
    fs::set_permissions(&hook, fs::Permissions::from_mode(mode)).unwrap();
}

/// The guard finding of a `doctor` report.
#[cfg(unix)]
fn doctor_guard_diagnostic(report: &Value) -> Value {
    let check = report["evidence"]["health"]["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["id"] == "guard")
        .unwrap();
    assert_eq!(check["status"], "unknown", "{report}");
    check["diagnostic"].clone()
}

/// The same damaged hook is rejected identically by `setup --claim-root`, by
/// `doctor` in the owner's worktree and in a worktree that borrows its guard,
/// and by a borrower's `setup`: one code, one finding order (shebang, then the
/// owner's execute bit, then the managed block), one remedy naming the owner
/// worktree and the hook. Every refusal writes nothing.
#[cfg(unix)]
#[test]
fn claim_doctor_and_setup_reject_the_same_hook_evidence_identically() {
    // (label, shebang broken, owner bit lost, block cut, what the finding says)
    let cases = [
        (
            "shebang alone",
            true,
            false,
            false,
            "not a supported shell script",
        ),
        (
            "shebang before the bit",
            true,
            true,
            false,
            "not a supported shell script",
        ),
        (
            "shebang before the block",
            true,
            false,
            true,
            "not a supported shell script",
        ),
        (
            "shebang before both",
            true,
            true,
            true,
            "not a supported shell script",
        ),
        (
            "bit alone",
            false,
            true,
            false,
            "not executable by its owner",
        ),
        (
            "bit before the block",
            false,
            true,
            true,
            "not executable by its owner",
        ),
        (
            "block alone",
            false,
            false,
            true,
            "managed block exactly once",
        ),
    ];
    let stage = "pre-commit";
    for (label, shebang, lost_bit, cut_block, finding) in cases {
        let pair = Pair::new();
        let linked = pair.original.parent().unwrap().join("linked");
        git(
            &pair.original,
            &["worktree", "add", "-b", "linked", linked.to_str().unwrap()],
        );
        let linked = linked.canonicalize().unwrap();
        damage_hook(&pair.original, stage, shebang, lost_bit, cut_block);
        damage_hook(&pair.copy, stage, shebang, lost_bit, cut_block);
        let original_before = tree(&pair.original);
        let copy_before = tree(&pair.copy);

        let original = pair.original.to_str().unwrap();
        let hook = pair.original.join(".git/hooks").join(stage);
        let borrow = ["setup", "--agent", "generic", "--hook-purpose", "guard"];
        let claim = pair.copy_run(&["setup", "--claim-root", "--dry-run"]);
        let owner = pair.run(&pair.original, &["doctor", "--offline"]);
        let borrower = pair.run(&linked, &["doctor", "--offline"]);
        // With the block cut the hook is no longer a shared guard, so a setup there
        // installs a guard of its own rather than borrowing: nothing to compare.
        let setup = (!cut_block).then(|| pair.run(&linked, &borrow));
        assert_eq!(tree(&pair.original), original_before, "{label}: wrote");
        assert_eq!(tree(&pair.copy), copy_before, "{label}: the claim wrote");

        // The claim names the claimed checkout as the worktree that owns the guard.
        let normalize = |value: &Value| {
            value
                .to_string()
                .replace(pair.copy.to_str().unwrap(), original)
        };
        let expected = doctor_guard_diagnostic(&owner);
        assert_eq!(expected["code"], "evidence_rejected", "{label}: {owner}");
        let message = expected["message"].as_str().unwrap();
        let remedy = expected["remedy"].as_str().unwrap();
        assert!(message.contains(finding), "{label}: {message}");
        assert!(message.contains(stage), "{label}: {message}");
        assert!(
            message.contains(hook.to_str().unwrap()),
            "{label}: {message}"
        );
        assert!(remedy.contains(original), "{label}: {remedy}");
        assert!(remedy.contains(hook.to_str().unwrap()), "{label}: {remedy}");
        assert_eq!(
            doctor_guard_diagnostic(&borrower),
            expected,
            "{label}: the borrower"
        );
        let mut reports = vec![("claim", &claim)];
        reports.extend(setup.as_ref().map(|report| ("borrower setup", report)));
        for (entry, report) in reports {
            assert_eq!(report["ok"], false, "{label} {entry}: {report}");
            assert_eq!(report["exit"], 1, "{label} {entry}: {report}");
            let diagnostic = &report["diagnostics"][0];
            assert_eq!(
                normalize(&json!({
                    "code": diagnostic["code"],
                    "message": diagnostic["message"],
                    "remedy": diagnostic["remedy"],
                })),
                json!({
                    "code": expected["code"],
                    "message": expected["message"],
                    "remedy": expected["remedy"],
                })
                .to_string(),
                "{label}: {entry} reports what doctor reports"
            );
        }
    }
}

/// A backup of about `mebibytes` MiB in the migrate format: the one recorded
/// entry carries a large payload, as a retired v1 project with big assets does.
fn write_large_migration_backup(pair: &Pair, seed: &str, mebibytes: usize) -> PathBuf {
    write_migration_backup(pair, &backup_name(seed), |backup| {
        backup["entries"][0]["base64"] = json!("A".repeat(mebibytes * 1_048_576));
    })
}

/// Start a claim that pauses inside its lock before the write `point`, run
/// `mutate` while it is paused, release it, and return its report together with
/// every file in the checkout as it was before the claim started.
fn claim_edited_while_paused(
    pair: &Pair,
    sha: &str,
    point: &str,
    mutate: impl FnOnce(),
) -> (Value, BTreeMap<PathBuf, Vec<u8>>) {
    let before = without_transactions(tree(&pair.copy));
    let pause = tempfile::tempdir().unwrap();
    let mut child = pair
        .fixture_command(&pair.copy, &["setup", "--claim-root", "--expect", sha])
        .env("SPECGIT_FIXTURE_ASSET_PAUSE", point)
        .env("SPECGIT_FIXTURE_ASSET_PAUSE_DIR", pause.path())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !pause.path().join("ready").exists() {
        if std::time::Instant::now() >= deadline {
            // Do not leave a paused claim holding the project lock behind.
            let _ = child.kill();
            let _ = child.wait();
            panic!("the claim never paused at {point}");
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    mutate();
    fs::write(pause.path().join("go"), b"go").unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success(), "{point}: {output:?}");
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    (report, before)
}

/// Everything but `skip`, so a failed claim can be compared with the checkout
/// as found while the test's own edit of one file is judged separately.
fn without_file(
    mut files: BTreeMap<PathBuf, Vec<u8>>,
    root: &Path,
    skip: &Path,
) -> BTreeMap<PathBuf, Vec<u8>> {
    files.remove(skip.strip_prefix(root).unwrap());
    files
}

#[test]
fn a_backup_edited_replaced_or_deleted_during_the_claim_fails_it_at_any_write() {
    type Mutate = fn(&Path);
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut cases: Vec<(&str, Mutate)> = vec![
        ("appended", |path| {
            let mut bytes = fs::read(path).unwrap();
            bytes.push(b'\n');
            fs::write(path, bytes).unwrap();
        }),
        ("edited in place at the same length", |path| {
            let mut bytes = fs::read(path).unwrap();
            let at = bytes.len() / 2;
            bytes[at] = if bytes[at] == b'B' { b'C' } else { b'B' };
            fs::write(path, bytes).unwrap();
        }),
        ("replaced by another file of the same length", |path| {
            let mut bytes = fs::read(path).unwrap();
            let at = bytes.len() / 2;
            bytes[at] = if bytes[at] == b'B' { b'C' } else { b'B' };
            let sibling = path.with_extension("swap");
            fs::write(&sibling, bytes).unwrap();
            fs::rename(&sibling, path).unwrap();
        }),
        ("deleted", |path| fs::remove_file(path).unwrap()),
    ];
    #[cfg(unix)]
    cases.push(("made read-only", |path| {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o400)).unwrap();
    }));
    // Write 0 is the first record; write 1 is after a record was rewritten, so
    // the check there must roll that write back.
    for point in ["before-write:0", "before-write:1"] {
        for (name, mutate) in &cases {
            let pair = Pair::new();
            let backup = write_migration_backup(&pair, &backup_name("first"), |backup| {
                backup["entries"][0]["base64"] = json!("A".repeat(4096));
            });
            let sha = pair.preview();
            let (report, before) =
                claim_edited_while_paused(&pair, &sha, point, || mutate(&backup));
            let case = format!("{name} at {point}");
            assert_eq!(report["ok"], false, "{case}: {report}");
            assert_eq!(first_code(&report), "concurrent_edit", "{case}: {report}");
            let after = without_transactions(tree(&pair.copy));
            assert_eq!(
                without_file(before, &pair.copy, &backup),
                without_file(after, &pair.copy, &backup),
                "{case}: a failed claim must leave every record as found"
            );
            let receipt = fs::read_to_string(
                pair.copy
                    .join(".git/specgit-v2/agent-assets/ownership.json"),
            )
            .unwrap();
            assert!(
                receipt
                    .contains(&serde_json::to_string(&*pair.original.to_string_lossy()).unwrap()),
                "{case}: the receipt must still record the original root"
            );
        }
    }
}

#[test]
fn a_claim_streams_each_large_backup_a_fixed_number_of_times_however_many_records_it_writes() {
    let pair = Pair::new();
    let backups = [
        write_large_migration_backup(&pair, "first", 40),
        write_large_migration_backup(&pair, "second", 40),
    ];
    let sha = pair.preview();
    let events = pair.copy.parent().unwrap().join("content-passes.log");
    let output = pair
        .fixture_command(&pair.copy, &["setup", "--claim-root", "--expect", &sha])
        .env("SPECGIT_FIXTURE_ASSET_EVENTS", &events)
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["ok"], true, "{report}");
    let writes = report["evidence"]["transaction"]["changes"]
        .as_u64()
        .unwrap();
    assert!(
        writes >= 3,
        "the claim must rewrite several records: {report}"
    );
    let log = fs::read_to_string(&events).unwrap_or_default();
    for backup in &backups {
        let passes = log
            .lines()
            .filter(|line| *line == format!("content-pass:{}", backup.display()))
            .count();
        // Fingerprint passes only: before the first write and after the last;
        // a pass before every write would be `writes + 1`. The re-plan's
        // snapshot read, the third full read the reference counts, records no
        // event.
        assert_eq!(
            passes,
            2,
            "{} with {writes} writes: {log}",
            backup.display()
        );
    }
    let doctor = pair.copy_run(&["doctor", "--offline"]);
    assert_eq!(doctor["ok"], true, "{doctor}");
}

/// A backup of exactly `size` bytes in the migrate format.
fn write_migration_backup_of_size(pair: &Pair, seed: &str, size: usize) -> PathBuf {
    let path = write_migration_backup(pair, &backup_name(seed), |_| {});
    let base = fs::metadata(&path).unwrap().len() as usize;
    write_migration_backup(pair, &backup_name(seed), |backup| {
        let padded = backup["entries"][0]["base64"].as_str().unwrap().len() + (size - base);
        backup["entries"][0]["base64"] = json!("A".repeat(padded));
    })
}

/// Issue 1057: `migrate` refuses to write a backup above 48 MiB and the claim
/// reads backups up to exactly that size. Both sides share one definition
/// (`migration_assets::backup::FILE_LIMIT`, covered by its own unit test); this
/// pins the value the claim applies to the files in `migration/`.
#[test]
fn the_claim_reads_a_backup_of_exactly_the_size_migrate_may_write_and_refuses_one_byte_more() {
    const LIMIT: usize = 48 * 1_048_576;
    let pair = Pair::new();
    let backup = write_migration_backup_of_size(&pair, "limit", LIMIT);
    assert_eq!(fs::metadata(&backup).unwrap().len() as usize, LIMIT);

    let preview = pair.copy_run(&["setup", "--claim-root", "--dry-run"]);
    assert_eq!(preview["ok"], true, "{preview}");
    let retained = preview["evidence"]["retained_migration_backups"]
        .as_array()
        .unwrap();
    assert_eq!(retained.len(), 1, "{preview}");
    assert_eq!(retained[0]["path"], json!(backup), "{preview}");

    write_migration_backup_of_size(&pair, "limit", LIMIT + 1);
    let before = tree(&pair.copy);
    let refused = pair.copy_run(&["setup", "--claim-root", "--dry-run"]);
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(first_code(&refused), "ownership_conflict", "{refused}");
    assert!(
        refused["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("larger than the claim can verify"),
        "{refused}"
    );
    assert_eq!(before, tree(&pair.copy), "a refused preview writes nothing");
}

#[test]
fn backups_beyond_the_total_limit_refuse_the_claim_with_a_reason_and_no_write() {
    let pair = Pair::new();
    write_large_migration_backup(&pair, "first", 44);
    write_large_migration_backup(&pair, "second", 44);
    let sha = pair.preview();
    // Two backups are 88 MiB and fit; a third makes 132 MiB, above the 128 MiB limit.
    let third = write_large_migration_backup(&pair, "third", 44);
    let before = tree(&pair.copy);

    let preview = pair.copy_run(&["setup", "--claim-root", "--dry-run"]);
    assert_eq!(preview["ok"], false, "{preview}");
    assert_eq!(first_code(&preview), "ownership_conflict", "{preview}");
    let diagnostic = &preview["diagnostics"][0];
    let message = diagnostic["message"].as_str().unwrap();
    assert!(
        message.contains("3 migration backups") && message.contains("134217728"),
        "{message}"
    );
    let remedy = diagnostic["remedy"].as_str().unwrap();
    assert!(
        remedy.contains("Nothing was changed") && remedy.contains("128 MiB"),
        "{remedy}"
    );
    assert_eq!(before, tree(&pair.copy), "a refused preview writes nothing");

    // Applying the earlier preview is refused the same way, with no write.
    let applied = pair.copy_run(&["setup", "--claim-root", "--expect", &sha]);
    assert_eq!(applied["ok"], false, "{applied}");
    assert_eq!(first_code(&applied), "ownership_conflict", "{applied}");
    assert_eq!(before, tree(&pair.copy), "a refused claim writes nothing");

    // Moving one backup away brings the total back under the limit.
    let moved = pair.copy.parent().unwrap().join("moved-backup.json");
    fs::rename(&third, &moved).unwrap();
    let fresh = pair.preview();
    let claimed = pair.copy_run(&["setup", "--claim-root", "--expect", &fresh]);
    assert_eq!(claimed["ok"], true, "{claimed}");
    assert_eq!(
        claimed["evidence"]["retained_migration_backups"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}
