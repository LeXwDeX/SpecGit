#![cfg(feature = "test-fixtures")]
//! Real-scenario regression for `setup --forget-missing` (issue 1021): a
//! project whose receipt records hooks, a Git guard and a CLAUDE.md block that
//! were later cleaned by hand may abandon exactly those records, through a
//! previewed, digest-bound, rollbackable transaction, and nothing else.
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
        Self::build("copy", false)
    }

    /// The same project with a manual root CLAUDE.md, so Claude's guidance
    /// entry is that file instead of the shared AGENTS.md block.
    fn with_claude_md() -> Self {
        Self::build("copy", true)
    }

    fn build(copy: &str, claude_md: bool) -> Self {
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
        if claude_md {
            fs::write(pair.original.join("CLAUDE.md"), "# Claude notes\nkeep me\n").unwrap();
        }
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

    fn forget_preview(&self, dir: &Path) -> Value {
        self.run(dir, &["setup", "--forget-missing", "--dry-run"])
    }

    fn forget(&self, dir: &Path) -> Value {
        let preview = self.forget_preview(dir);
        assert_eq!(preview["ok"], true, "{preview}");
        let sha = preview["evidence"]["preview_sha256"]
            .as_str()
            .unwrap()
            .to_owned();
        self.run(dir, &["setup", "--forget-missing", "--expect", &sha])
    }
}

/// Every regular file under the checkout (including Git metadata), by content.
fn tree(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                walk(base, &path, out);
            } else {
                out.insert(
                    path.strip_prefix(base).unwrap().to_owned(),
                    fs::read(&path).unwrap_or_default(),
                );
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

const USER_HOOK: &str = "#!/bin/sh\necho user hook\n";

/// Clean the project the way a person would: every recorded host registration,
/// both Git guard hooks and (when present) CLAUDE.md are gone, user content stays.
fn clean_by_hand(dir: &Path, claude_md: bool) {
    fs::write(dir.join(".claude/settings.json"), "{\"theme\": \"dark\"}\n").unwrap();
    fs::write(dir.join(".codex/hooks.json"), "{\"hooks\": {}}\n").unwrap();
    fs::remove_file(dir.join(".git/hooks/pre-commit")).unwrap();
    fs::write(dir.join(".git/hooks/pre-push"), USER_HOOK).unwrap();
    if claude_md {
        fs::remove_file(dir.join("CLAUDE.md")).unwrap();
    }
}

struct Originals {
    claude: String,
    pre_commit: Vec<u8>,
}

fn originals(dir: &Path) -> Originals {
    Originals {
        claude: fs::read_to_string(dir.join(".claude/settings.json")).unwrap(),
        pre_commit: fs::read(dir.join(".git/hooks/pre-commit")).unwrap(),
    }
}

fn read_json(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

fn receipt(dir: &Path) -> Value {
    read_json(&dir.join(".git/specgit-v2/agent-assets/ownership.json"))
}

fn transaction(report: &Value) -> String {
    report["evidence"]["transaction"]["transaction"]
        .as_str()
        .unwrap_or_else(|| panic!("{report}"))
        .to_owned()
}

/// What the whole feature must never touch: every file a person may own.
const USER_FILES: [&str; 5] = [
    ".claude/settings.json",
    ".codex/hooks.json",
    ".git/hooks/pre-push",
    "AGENTS.md",
    ".agents/skills/specgit-native/SKILL.md",
];

fn user_files(dir: &Path) -> Vec<Vec<u8>> {
    USER_FILES
        .iter()
        .map(|name| fs::read(dir.join(name)).unwrap())
        .collect()
}

#[test]
fn a_cleaned_project_forgets_exactly_the_missing_records_and_stays_healthy() {
    let pair = Pair::with_claude_md();
    let dir = pair.original.clone();
    let before_receipt = receipt(&dir);
    // The fixture really records everything the cleaning removes.
    assert!(before_receipt["hooks"]["claude"].is_object());
    assert!(before_receipt["hooks"]["codex"].is_object());
    assert!(before_receipt["readonly_permissions"]["claude"].is_object());
    assert!(before_receipt["instructions"]["claude"].is_object());
    assert!(
        before_receipt["purposes"]["generic"]
            .as_array()
            .unwrap()
            .contains(&json!("guard")),
        "generic carries the guard purpose without a hook registration"
    );
    clean_by_hand(&dir, true);
    let cleaned_user_files = user_files(&dir);

    // Without the new command the cleaned project keeps being refused.
    let refused = pair.run(&dir, &["doctor", "--offline"]);
    assert_eq!(refused["ok"], false, "{refused}");

    let before = tree(&dir);
    let preview = pair.forget_preview(&dir);
    assert_eq!(preview["ok"], true, "{preview}");
    assert_eq!(preview["status"], "dry_run");
    assert_eq!(before, tree(&dir), "a preview writes nothing");
    let forgotten = preview["evidence"]["forgotten"].as_array().unwrap();
    let reasons: Vec<_> = forgotten
        .iter()
        .map(|unit| {
            (
                unit["kind"].as_str().unwrap(),
                unit["host"].as_str().unwrap_or(""),
                unit["reason"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        reasons,
        [
            ("host_registration", "claude", "no_registration_left"),
            ("host_registration", "codex", "no_registration_left"),
            (
                "claude_instructions",
                "claude",
                "file_missing_and_shared_agents_block_recorded"
            ),
            ("git_guard", "", "both_hooks_gone"),
        ],
        "{preview}"
    );
    let stages: Vec<_> = forgotten[3]["hooks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|hook| {
            (
                hook["stage"].as_str().unwrap(),
                hook["state"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        stages,
        [("pre-commit", "missing"), ("pre-push", "no_guard_content")]
    );
    assert!(
        preview["evidence"]["note"]
            .as_str()
            .unwrap()
            .contains("becomes an orphan without a receipt")
    );

    let sha = preview["evidence"]["preview_sha256"].as_str().unwrap();
    // Apply needs the reviewed digest.
    let bare = pair.run(&dir, &["setup", "--forget-missing"]);
    assert_eq!(bare["ok"], false, "{bare}");
    assert_eq!(before, tree(&dir));
    let done = pair.run(&dir, &["setup", "--forget-missing", "--expect", sha]);
    assert_eq!(done["ok"], true, "{done}");
    assert_eq!(done["status"], "forgotten");
    assert_eq!(
        user_files(&dir),
        cleaned_user_files,
        "manual content and user hooks stay byte for byte"
    );
    assert!(!dir.join(".git/specgit-v2/setup-guard-hooks.json").exists());
    assert!(
        !dir.join("CLAUDE.md").exists(),
        "no project file is written"
    );
    assert!(!dir.join(".git/hooks/pre-commit").exists());

    let after = receipt(&dir);
    assert_eq!(after["version"], 4);
    assert!(
        after["hooks"]
            .as_object()
            .is_none_or(|hooks| hooks.is_empty())
    );
    assert!(
        after["readonly_permissions"]
            .as_object()
            .is_none_or(|rules| rules.is_empty())
    );
    assert!(after["instructions"].get("claude").is_none());
    for host in ["generic", "claude", "codex"] {
        assert_eq!(after["purposes"][host], json!([]), "{host}: {after}");
    }
    assert_eq!(after["root"], before_receipt["root"]);
    assert_eq!(after["skills"], before_receipt["skills"]);

    let doctor = pair.run(&dir, &["doctor", "--offline"]);
    assert_eq!(doctor["ok"], true, "{doctor}");
    assert_eq!(
        doctor["evidence"]["health"]["status"], "healthy",
        "{doctor}"
    );
    // Nothing plans to put a hook, the guard or CLAUDE.md back.
    let setup = pair.run(&dir, &["setup", "--dry-run"]);
    assert_eq!(setup["ok"], true, "{setup}");
    assert_eq!(
        setup["evidence"]["native_guard"]["selected"], false,
        "{setup}"
    );
    for asset in setup["evidence"]["assets"].as_array().unwrap() {
        assert_eq!(asset["state"], "unchanged", "{setup}");
    }
    assert_eq!(
        setup["evidence"]["claude_instructions"]["entry"],
        "AGENTS.md"
    );
    for host in ["generic", "claude", "codex"] {
        assert_eq!(
            setup["evidence"]["hook_purposes"][host]["installed"],
            json!([]),
            "{setup}"
        );
    }
    let init = pair.run(&dir, &["init", "--provider", "github", "--mirror-claude"]);
    assert_eq!(init["ok"], true, "{init}");
    assert_eq!(user_files(&dir), cleaned_user_files);
    assert!(!dir.join("CLAUDE.md").exists());
    assert!(!dir.join(".git/hooks/pre-commit").exists());
    assert!(!dir.join(".git/specgit-v2/setup-guard-hooks.json").exists());
}

#[test]
fn rollback_restores_both_receipts_and_is_refused_after_a_later_transaction() {
    let pair = Pair::with_claude_md();
    let dir = pair.original.clone();
    clean_by_hand(&dir, true);
    let records = |dir: &Path| {
        [
            fs::read(dir.join(".git/specgit-v2/agent-assets/ownership.json")).unwrap(),
            fs::read(dir.join(".git/specgit-v2/setup-guard-hooks.json")).unwrap(),
        ]
    };
    let recorded = records(&dir);
    let done = pair.forget(&dir);
    assert_eq!(done["ok"], true, "{done}");
    let id = transaction(&done);
    assert_eq!(
        done["evidence"]["rollback"],
        format!("specgit setup --rollback {id}")
    );

    // The generic rollback restores a same-root transaction.
    let rolled = pair.run(&dir, &["setup", "--rollback", &id]);
    assert_eq!(rolled["ok"], true, "{rolled}");
    assert_eq!(
        records(&dir),
        recorded,
        "both receipts return byte for byte"
    );
    let again = pair.forget_preview(&dir);
    assert_eq!(
        again["ok"], true,
        "the forget can be previewed again: {again}"
    );

    // A later transaction that proves ownership blocks the rollback.
    let done = pair.forget(&dir);
    assert_eq!(done["ok"], true, "{done}");
    let id = transaction(&done);
    let later = pair.run(
        &dir,
        &["setup", "--agent", "claude", "--hook-purpose", "context"],
    );
    assert_eq!(later["ok"], true, "{later}");
    let settled = tree(&dir);
    let refused = pair.run(&dir, &["setup", "--rollback", &id]);
    assert_eq!(refused["ok"], false, "{refused}");
    assert_eq!(first_code(&refused), "rollback_conflict", "{refused}");
    assert_eq!(settled, tree(&dir), "a refused rollback writes nothing");
}

/// A cleaned project plus one blocking condition: the request is refused as
/// `ownership_conflict` and neither the project nor the private state changes.
fn assert_refused(name: &str, mutate: impl FnOnce(&Path, &Originals)) {
    let pair = Pair::with_claude_md();
    let dir = pair.original.clone();
    let saved = originals(&dir);
    clean_by_hand(&dir, true);
    mutate(&dir, &saved);
    let before = tree(&dir);
    let preview = pair.forget_preview(&dir);
    assert_eq!(preview["ok"], false, "{name}: {preview}");
    assert_eq!(
        first_code(&preview),
        "ownership_conflict",
        "{name}: {preview}"
    );
    assert_eq!(before, tree(&dir), "{name}: a refusal writes nothing");
    let applied = pair.run(
        &dir,
        &["setup", "--forget-missing", "--expect", &"0".repeat(64)],
    );
    assert_eq!(applied["ok"], false, "{name}: {applied}");
    assert_eq!(before, tree(&dir), "{name}: a refusal writes nothing");
}

fn edit_settings(dir: &Path, saved: &Originals, edit: impl FnOnce(&mut Value)) {
    let mut value: Value = serde_json::from_str(&saved.claude).unwrap();
    edit(&mut value);
    fs::write(
        dir.join(".claude/settings.json"),
        serde_json::to_vec_pretty(&value).unwrap(),
    )
    .unwrap();
}

#[test]
fn an_edited_or_partly_removed_registration_is_refused() {
    assert_refused("timeout changed", |dir, saved| {
        edit_settings(dir, saved, |v| {
            v["hooks"]["SessionStart"][0]["hooks"][0]["timeout"] = json!(6)
        });
    });
    assert_refused("matcher changed", |dir, saved| {
        edit_settings(dir, saved, |v| {
            v["hooks"]["PreToolUse"][0]["matcher"] = json!("Bash")
        });
    });
    assert_refused("one event removed", |dir, saved| {
        edit_settings(dir, saved, |v| {
            v["hooks"].as_object_mut().unwrap().remove("PreToolUse");
        });
    });
    assert_refused("one permission rule removed", |dir, saved| {
        edit_settings(dir, saved, |v| {
            v["permissions"]["allow"].as_array_mut().unwrap().remove(0);
        });
    });
    assert_refused(
        "hooks gone but the permission rules remain",
        |dir, saved| {
            edit_settings(dir, saved, |v| {
                v.as_object_mut().unwrap().remove("hooks");
            });
        },
    );
    assert_refused(
        "permission rules gone but the hooks remain",
        |dir, saved| {
            edit_settings(dir, saved, |v| {
                v.as_object_mut().unwrap().remove("permissions");
            });
        },
    );
    assert_refused("a hook callback in an unrecorded event", |dir, _| {
        fs::write(
            dir.join(".claude/settings.json"),
            json!({"hooks": {"Notification": [{"hooks": [{
                "type": "command", "command": "/opt/x/specgit", "args": ["hook", "--event", "Notification"]
            }]}]}})
            .to_string(),
        )
        .unwrap();
    });
    assert_refused("a callback moved under a user key", |dir, _| {
        fs::write(
            dir.join(".codex/hooks.json"),
            json!({"hooks": {}, "mine": {"command": "'/x/specgit' hook --event SessionStart"}})
                .to_string(),
        )
        .unwrap();
    });
}

#[test]
fn a_user_hook_added_to_a_recorded_group_never_loses_the_registration() {
    let pair = Pair::with_claude_md();
    let dir = pair.original.clone();
    let saved = originals(&dir);
    clean_by_hand(&dir, true);
    edit_settings(&dir, &saved, |v| {
        v["hooks"]["SessionStart"][0]["hooks"]
            .as_array_mut()
            .unwrap()
            .push(json!({"type": "command", "command": "echo mine"}));
    });
    let edited = fs::read(dir.join(".claude/settings.json")).unwrap();
    let before = tree(&dir);
    // A hook callback is still in the file, so the registration is not gone:
    // the whole request is refused and nothing is written.
    let preview = pair.forget_preview(&dir);
    assert_eq!(preview["ok"], false, "{preview}");
    assert_eq!(first_code(&preview), "ownership_conflict", "{preview}");
    assert_eq!(before, tree(&dir));
    assert_eq!(fs::read(dir.join(".claude/settings.json")).unwrap(), edited);
}

#[test]
fn guard_hooks_that_are_not_both_gone_at_the_effective_path_are_refused() {
    assert_refused("only one stage is gone", |dir, saved| {
        fs::write(dir.join(".git/hooks/pre-commit"), &saved.pre_commit).unwrap();
    });
    assert_refused("marker removed but the guard call kept", |dir, _| {
        fs::write(
            dir.join(".git/hooks/pre-commit"),
            "#!/bin/sh\n'/opt/x/specgit' guard --stage pre-commit || exit $?\n",
        )
        .unwrap();
    });
    assert_refused(
        "guard call kept without a stage argument shape",
        |dir, _| {
            fs::write(
                dir.join(".git/hooks/pre-push"),
                "#!/bin/sh\n# >>> specgit-v2:pre-push:start >>>\necho hi\n",
            )
            .unwrap();
        },
    );
    assert_refused("hooks path points elsewhere", |dir, _| {
        fs::create_dir(dir.join(".git/elsewhere")).unwrap();
        git(dir, &["config", "core.hooksPath", ".git/elsewhere"]);
    });
    assert_refused("guard receipt tampered", |dir, _| {
        let path = dir.join(".git/specgit-v2/setup-guard-hooks.json");
        let mut value = read_json(&path);
        value["hooks"].as_object_mut().unwrap().remove("pre-push");
        fs::write(path, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
    });
    assert_refused("an independent guard receipt exists as well", |dir, _| {
        fs::write(dir.join(".git/specgit-v2/guard-hooks.json"), "{}").unwrap();
    });
}

#[test]
fn unreadable_or_unusual_files_are_never_treated_as_missing() {
    assert_refused("settings is a directory", |dir, _| {
        fs::remove_file(dir.join(".claude/settings.json")).unwrap();
        fs::create_dir(dir.join(".claude/settings.json")).unwrap();
    });
    assert_refused("settings is not JSON", |dir, _| {
        fs::write(dir.join(".claude/settings.json"), "not json").unwrap();
    });
    assert_refused("settings is not an object", |dir, _| {
        fs::write(dir.join(".codex/hooks.json"), "[]").unwrap();
    });
    assert_refused("settings is not UTF-8", |dir, _| {
        fs::write(dir.join(".claude/settings.json"), [0xff, 0xfe, 0x00]).unwrap();
    });
    assert_refused("a guard hook is a directory", |dir, _| {
        fs::remove_file(dir.join(".git/hooks/pre-push")).unwrap();
        fs::create_dir(dir.join(".git/hooks/pre-push")).unwrap();
    });
    assert_refused("a guard hook is not UTF-8", |dir, _| {
        fs::write(dir.join(".git/hooks/pre-push"), [0xff, 0xfe, 0x00]).unwrap();
    });
    assert_refused("a recorded Skill is gone", |dir, _| {
        fs::remove_file(dir.join(".agents/skills/specgit-native/SKILL.md")).unwrap();
    });
    assert_refused("a recorded guidance file is gone", |dir, _| {
        fs::remove_file(dir.join("AGENTS.md")).unwrap();
    });
}

#[cfg(unix)]
#[test]
fn symlinks_and_unreadable_files_are_refused() {
    assert_refused("settings is a symbolic link", |dir, _| {
        let target = dir.join("elsewhere.json");
        fs::write(&target, "{}").unwrap();
        fs::remove_file(dir.join(".claude/settings.json")).unwrap();
        std::os::unix::fs::symlink(&target, dir.join(".claude/settings.json")).unwrap();
    });
    assert_refused("a guard hook is a symbolic link", |dir, _| {
        let target = dir.join("elsewhere.sh");
        fs::write(&target, USER_HOOK).unwrap();
        fs::remove_file(dir.join(".git/hooks/pre-push")).unwrap();
        std::os::unix::fs::symlink(&target, dir.join(".git/hooks/pre-push")).unwrap();
    });
    assert_refused("settings is unreadable", |dir, _| {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(".claude/settings.json");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        // Running as a user that can still read it would make this a no-op.
        if fs::read(&path).is_ok() {
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
            // Fall back to a case that is refused for every user.
            fs::write(&path, "not json").unwrap();
        }
    });
}

#[test]
fn a_foreign_root_an_unfinished_transaction_and_other_checkouts_are_refused() {
    // Another recorded root keeps the ordinary refusal and its claim remedy.
    let pair = Pair::new();
    clean_by_hand(&pair.copy, false);
    let before = tree(&pair.copy);
    let report = pair.run(&pair.copy, &["setup", "--forget-missing", "--dry-run"]);
    assert_eq!(report["ok"], false, "{report}");
    assert_eq!(first_code(&report), "ownership_conflict");
    assert!(
        report["diagnostics"][0]["remedy"]
            .as_str()
            .unwrap()
            .contains("--claim-root"),
        "{report}"
    );
    assert_eq!(before, tree(&pair.copy));

    // An interrupted transaction needs recovery first.
    assert_refused("interrupted transaction", |dir, _| {
        let journal = fs::read_dir(dir.join(".git/specgit-v2/assets/transactions"))
            .unwrap()
            .map(|entry| entry.unwrap().path().join("journal.json"))
            .next()
            .unwrap();
        let mut value = read_json(&journal);
        value["state"] = json!("prepared");
        fs::write(journal, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
    });

    // A linked worktree shares custody and is not a standalone checkout.
    let pair = Pair::new();
    clean_by_hand(&pair.original, false);
    let linked = pair.original.parent().unwrap().join("linked");
    git(
        &pair.original,
        &["worktree", "add", "-b", "other", linked.to_str().unwrap()],
    );
    let before = tree(&pair.original);
    let report = pair.run(&linked, &["setup", "--forget-missing", "--dry-run"]);
    assert_eq!(report["ok"], false, "{report}");
    assert_eq!(before, tree(&pair.original));
}

#[test]
fn nothing_to_forget_and_a_stale_digest_write_nothing() {
    let pair = Pair::new();
    let before = tree(&pair.original);
    let report = pair.forget_preview(&pair.original);
    assert_eq!(report["ok"], false, "{report}");
    assert_ne!(first_code(&report), "ownership_conflict", "{report}");
    assert!(
        report["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("nothing to forget"),
        "{report}"
    );
    assert_eq!(before, tree(&pair.original));

    // A digest that does not match the current preview is concurrent_edit.
    clean_by_hand(&pair.original, false);
    let before = tree(&pair.original);
    let stale = pair.run(
        &pair.original,
        &["setup", "--forget-missing", "--expect", &"0".repeat(64)],
    );
    assert_eq!(stale["ok"], false, "{stale}");
    assert_eq!(first_code(&stale), "concurrent_edit", "{stale}");
    assert_eq!(before, tree(&pair.original));

    // A preview becomes stale when an inspected file changes afterwards.
    let sha = pair.forget_preview(&pair.original)["evidence"]["preview_sha256"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut settings = fs::read_to_string(pair.original.join(".claude/settings.json")).unwrap();
    settings.push('\n');
    fs::write(pair.original.join(".claude/settings.json"), settings).unwrap();
    let before = tree(&pair.original);
    let stale = pair.run(
        &pair.original,
        &["setup", "--forget-missing", "--expect", &sha],
    );
    assert_eq!(stale["ok"], false, "{stale}");
    assert_eq!(first_code(&stale), "concurrent_edit", "{stale}");
    assert_eq!(before, tree(&pair.original));
}

fn without_transactions(mut files: BTreeMap<PathBuf, Vec<u8>>) -> BTreeMap<PathBuf, Vec<u8>> {
    files.retain(|path, _| {
        !path
            .components()
            .any(|part| part.as_os_str() == "transactions")
    });
    files
}

/// Run the apply, hold it inside its locks after planning, let `mutate` change
/// the project, then release it. Returns the report and the state it left.
fn paused_forget(
    pair: &Pair,
    mutate: impl FnOnce(&Path, &Originals),
    saved: &Originals,
) -> (Value, BTreeMap<PathBuf, Vec<u8>>) {
    let dir = &pair.original;
    let sha = pair.forget_preview(dir)["evidence"]["preview_sha256"]
        .as_str()
        .unwrap()
        .to_owned();
    let pause = tempfile::tempdir().unwrap();
    let child = pair
        .fixture_command(dir, &["setup", "--forget-missing", "--expect", &sha])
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
            "the forget never paused"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    mutate(dir, saved);
    let edited = without_transactions(tree(dir));
    fs::write(pause.path().join("go"), b"go").unwrap();
    let output = child.wait_with_output().unwrap();
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    (report, edited)
}

#[test]
fn a_record_restored_after_the_preview_fails_the_forget_with_the_receipts_intact() {
    type Mutate = fn(&Path, &Originals);
    let cases: Vec<(&str, Mutate)> = vec![
        ("host settings restored", |dir, saved| {
            fs::write(dir.join(".claude/settings.json"), &saved.claude).unwrap();
        }),
        ("guard block restored", |dir, saved| {
            fs::write(dir.join(".git/hooks/pre-commit"), &saved.pre_commit).unwrap();
        }),
        ("CLAUDE.md recreated", |dir, _| {
            fs::write(dir.join("CLAUDE.md"), "# back again\n").unwrap();
        }),
        ("guard hook edited", |dir, _| {
            fs::write(dir.join(".git/hooks/pre-push"), "#!/bin/sh\necho changed\n").unwrap();
        }),
    ];
    for (name, mutate) in cases {
        let pair = Pair::with_claude_md();
        let saved = originals(&pair.original);
        clean_by_hand(&pair.original, true);
        let (report, edited) = paused_forget(&pair, mutate, &saved);
        assert_eq!(report["ok"], false, "{name}: {report}");
        assert_eq!(first_code(&report), "concurrent_edit", "{name}: {report}");
        assert_eq!(
            edited,
            without_transactions(tree(&pair.original)),
            "{name}: a failed forget leaves every record as found"
        );
        assert!(
            pair.original
                .join(".git/specgit-v2/setup-guard-hooks.json")
                .exists(),
            "{name}"
        );
    }
}

#[test]
fn a_forget_that_leaves_doctor_failing_is_rolled_back_with_the_receipts_intact() {
    let pair = Pair::with_claude_md();
    let saved = originals(&pair.original);
    clean_by_hand(&pair.original, true);
    // Another process leaving an unfinished transaction behind is not an input
    // the forget pins, so only the post-write health check sees it.
    let (report, edited) = paused_forget(
        &pair,
        |dir, _| {
            let transactions = dir.join(".git/specgit-v2/assets/transactions");
            let journal = fs::read_dir(&transactions)
                .unwrap()
                .map(|entry| entry.unwrap().path().join("journal.json"))
                .next()
                .unwrap();
            let mut value = read_json(&journal);
            value["state"] = json!("prepared");
            let other = transactions.join("tx-interrupted");
            fs::create_dir(&other).unwrap();
            fs::write(
                other.join("journal.json"),
                serde_json::to_vec_pretty(&value).unwrap(),
            )
            .unwrap();
        },
        &saved,
    );
    assert_eq!(report["ok"], false, "{report}");
    assert_eq!(first_code(&report), "ownership_conflict", "{report}");
    let message = report["diagnostics"][0]["message"].as_str().unwrap();
    assert!(message.contains("rolled back"), "{report}");
    assert_eq!(
        edited,
        without_transactions(tree(&pair.original)),
        "a rolled-back forget leaves every record as found"
    );
}

#[test]
fn the_remaining_receipt_matches_removing_the_purposes_from_intact_entries() {
    let forgotten = Pair::new();
    clean_by_hand(&forgotten.original, false);
    let done = forgotten.forget(&forgotten.original);
    assert_eq!(done["ok"], true, "{done}");

    let intact = Pair::new();
    let removed = intact.run(
        &intact.original,
        &[
            "setup",
            "--remove-hook-purpose",
            "guard",
            "--remove-hook-purpose",
            "context",
        ],
    );
    assert_eq!(removed["ok"], true, "{removed}");

    let (a, b) = (receipt(&forgotten.original), receipt(&intact.original));
    assert_eq!(a["purposes"], b["purposes"], "{a} {b}");
    let hooks = |value: &Value| value["hooks"].as_object().cloned().unwrap_or_default();
    assert_eq!(hooks(&a), hooks(&b));
    assert_eq!(
        forgotten
            .original
            .join(".git/specgit-v2/setup-guard-hooks.json")
            .exists(),
        intact
            .original
            .join(".git/specgit-v2/setup-guard-hooks.json")
            .exists()
    );
    // The intact path keeps the read-only rules; the forget drops them with the
    // registration because the file that held them is gone.
    assert!(b["readonly_permissions"]["claude"].is_object());
    assert!(
        a["readonly_permissions"]
            .as_object()
            .is_none_or(|rules| rules.is_empty())
    );
}

#[test]
fn older_receipts_decode_after_forgetting_and_the_guard_is_not_installed_again() {
    for version in [3, 2] {
        let pair = Pair::with_claude_md();
        let dir = pair.original.clone();
        downgrade_receipt(&pair, &dir, version);
        clean_by_hand(&dir, true);
        let done = pair.forget(&dir);
        assert_eq!(done["ok"], true, "v{version}: {done}");
        let after = receipt(&dir);
        assert_eq!(after["version"], 4, "v{version}");
        assert!(after["generation"].is_string(), "v{version}");
        let doctor = pair.run(&dir, &["doctor", "--offline"]);
        assert_eq!(doctor["ok"], true, "v{version}: {doctor}");
        let setup = pair.run(&dir, &["setup", "--dry-run"]);
        assert_eq!(
            setup["evidence"]["native_guard"]["selected"], false,
            "v{version}"
        );
        let again = pair.forget_preview(&dir);
        assert_eq!(again["ok"], false, "v{version}: nothing is left to forget");
    }
}

#[test]
fn forgetting_older_host_hooks_keeps_the_guard_purpose_of_an_intact_git_guard() {
    for version in [3, 2] {
        let pair = Pair::with_claude_md();
        let dir = pair.original.clone();
        downgrade_receipt(&pair, &dir, version);
        // Only the host registrations are gone; both Git guard hooks stay intact.
        fs::write(dir.join(".claude/settings.json"), "{\"theme\": \"dark\"}\n").unwrap();
        fs::write(dir.join(".codex/hooks.json"), "{\"hooks\": {}}\n").unwrap();
        let done = pair.forget(&dir);
        assert_eq!(done["ok"], true, "v{version}: {done}");
        assert!(
            done["evidence"]["kept"]
                .as_array()
                .unwrap()
                .iter()
                .any(|kept| kept["kind"] == "git_guard"),
            "v{version}: {done}"
        );
        let after = receipt(&dir);
        assert!(
            after["purposes"]
                .as_object()
                .unwrap()
                .values()
                .any(|purposes| purposes.as_array().unwrap().contains(&json!("guard"))),
            "v{version}: the kept guard keeps its purpose: {after}"
        );
        let setup = pair.run(&dir, &["setup", "--dry-run"]);
        assert_eq!(
            setup["evidence"]["native_guard"]["selected"], true,
            "v{version}: {setup}"
        );
        let doctor = pair.run(&dir, &["doctor", "--offline"]);
        assert_eq!(doctor["ok"], true, "v{version}: {doctor}");
    }
}

/// Recreate the shape an older writer left: hooks only, purposes derived from
/// their events, no read-only registration before version 5 and no
/// installation identity before version 3. Before version 4 Claude records its
/// own CLAUDE.md block, so callers use `Pair::with_claude_md`. The receipt is
/// written through a real ownership transaction, as doctor verifies the
/// journal as well as the receipt bytes, and the result must be healthy.
fn downgrade_receipt(pair: &Pair, dir: &Path, version: u64) {
    downgrade_receipt_with(pair, dir, version, |_| {});
}

/// `downgrade_receipt` that lets the caller reshape the older record before it
/// is written, for states only an older writer could leave behind.
fn downgrade_receipt_with(pair: &Pair, dir: &Path, version: u64, edit: impl FnOnce(&mut Value)) {
    let private = dir.join(".git/specgit-v2/agent-assets");
    let path = private.join("ownership.json");
    let mut value = read_json(&path);
    value["version"] = json!(version);
    let object = value.as_object_mut().unwrap();
    object.remove("purposes");
    object.remove("readonly_permissions");
    if version < 3 {
        object.remove("generation");
    }
    edit(&mut value);
    specgit::assets::AssetStore::lock(
        &private,
        &[dir.to_path_buf(), private.clone()],
        std::time::Duration::from_secs(2),
    )
    .unwrap()
    .apply(vec![
        specgit::assets::Change::new(path, Some(serde_json::to_vec_pretty(&value).unwrap()))
            .unwrap(),
    ])
    .unwrap();
    let healthy = pair.run(dir, &["doctor", "--offline"]);
    assert_eq!(healthy["ok"], true, "v{version}: {healthy}");
}

/// Leave the Codex registration with only the named events, in the receipt and
/// in its settings file, the way an older writer left a host that never asked
/// for session context. `observe` events carry the `--observe` marker.
fn trim_codex(value: &mut Value, dir: &Path, keep: &[(&str, bool)]) {
    let entries = &mut value["hooks"]["codex"]["entries"];
    let mut kept = serde_json::Map::new();
    let mut file = serde_json::Map::new();
    for (event, observe) in keep {
        let suffix = if *observe { " --observe" } else { "" };
        let command = format!("'/opt/specgit/specgit' hook --event {event}{suffix}");
        let entry = json!({"matcher": "*", "hooks": [{"type": "command", "command": command, "timeout": 5}]});
        kept.insert((*event).to_owned(), entry.clone());
        file.insert((*event).to_owned(), json!([entry]));
    }
    *entries = Value::Object(kept);
    value["hooks"]["codex"]["created_event_keys"] =
        json!(keep.iter().map(|k| k.0).collect::<Vec<_>>());
    fs::write(
        dir.join(".codex/hooks.json"),
        serde_json::to_vec_pretty(&json!({"hooks": file})).unwrap(),
    )
    .unwrap();
}

#[test]
fn an_older_receipt_whose_kept_host_lacks_session_context_is_refused_in_the_preview() {
    for (version, keep, purpose) in [
        (3, vec![("PreToolUse", false)], "guard"),
        (2, vec![("PreToolUse", false)], "guard"),
        (3, vec![("Stop", true)], "observe"),
        (
            3,
            vec![("PreToolUse", false), ("Stop", true)],
            "guard, observe",
        ),
    ] {
        let name = format!("v{version} {keep:?}");
        let pair = Pair::with_claude_md();
        let dir = pair.original.clone();
        downgrade_receipt_with(&pair, &dir, version, |value| {
            trim_codex(value, &dir, &keep);
        });
        // Claude's registration is cleaned by hand; Codex stays registered.
        fs::write(dir.join(".claude/settings.json"), "{\"theme\": \"dark\"}\n").unwrap();
        let before = tree(&dir);
        let preview = pair.forget_preview(&dir);
        assert_eq!(preview["ok"], false, "{name}: {preview}");
        assert_eq!(
            first_code(&preview),
            "ownership_conflict",
            "{name}: {preview}"
        );
        let diagnostic = &preview["diagnostics"][0];
        let message = diagnostic["message"].as_str().unwrap();
        assert!(
            message.contains("codex: the hooks in"),
            "{name}: names the host: {message}"
        );
        assert!(
            !message.contains("claude: the hooks in"),
            "{name}: names only the kept host: {message}"
        );
        assert!(
            message.contains(&format!("(kept purposes: {purpose})")),
            "{name}: names the purposes: {message}"
        );
        assert!(
            message.contains(
                "Validation: The project receipt lacks required selected-agent ownership."
            ),
            "{name}: keeps the validator's cause: {message}"
        );
        assert!(
            diagnostic["remedy"]
                .as_str()
                .unwrap()
                .contains(".codex/hooks.json"),
            "{name}: names the file to clean: {diagnostic}"
        );
        assert_eq!(before, tree(&dir), "{name}: the preview writes nothing");
        let applied = pair.run(
            &dir,
            &["setup", "--forget-missing", "--expect", &"0".repeat(64)],
        );
        assert_eq!(applied["ok"], false, "{name}: {applied}");
        // The apply refuses with the same diagnostic before any digest check.
        assert_eq!(
            first_code(&applied),
            "ownership_conflict",
            "{name}: {applied}"
        );
        assert_eq!(
            applied["diagnostics"][0]["message"], diagnostic["message"],
            "{name}: {applied}"
        );
        assert_eq!(before, tree(&dir), "{name}: a refusal writes nothing");

        // The remedy works: with the Codex hooks removed by hand as well, both
        // registrations are gone and abandoned together.
        fs::write(dir.join(".codex/hooks.json"), "{\"hooks\": {}}\n").unwrap();
        let done = pair.forget(&dir);
        assert_eq!(done["ok"], true, "{name}: {done}");
        let doctor = pair.run(&dir, &["doctor", "--offline"]);
        assert_eq!(doctor["ok"], true, "{name}: {doctor}");
    }
}

#[test]
fn an_older_receipt_whose_kept_host_has_session_context_still_forgets_the_rest() {
    let pair = Pair::with_claude_md();
    let dir = pair.original.clone();
    downgrade_receipt(&pair, &dir, 3);
    fs::write(dir.join(".claude/settings.json"), "{\"theme\": \"dark\"}\n").unwrap();
    let done = pair.forget(&dir);
    assert_eq!(done["ok"], true, "{done}");
    let after = receipt(&dir);
    assert_eq!(after["version"], 4);
    assert_eq!(after["purposes"]["codex"], json!(["guard", "context"]));
    let doctor = pair.run(&dir, &["doctor", "--offline"]);
    assert_eq!(doctor["ok"], true, "{doctor}");
}

#[test]
fn a_reinstalled_hook_in_a_file_that_became_the_users_is_never_deleted_by_uninstall() {
    let pair = Pair::new();
    let dir = pair.original.clone();
    // setup created this settings file, so the receipt says it may be removed.
    assert_eq!(receipt(&dir)["hooks"]["claude"]["created_file"], true);
    clean_by_hand(&dir, false);
    fs::write(dir.join(".claude/settings.json"), "{\"theme\": \"dark\"}\n").unwrap();
    let done = pair.forget(&dir);
    assert_eq!(done["ok"], true, "{done}");
    let reinstall = pair.run(
        &dir,
        &["setup", "--agent", "claude", "--hook-purpose", "context"],
    );
    assert_eq!(reinstall["ok"], true, "{reinstall}");
    assert_eq!(
        receipt(&dir)["hooks"]["claude"]["created_file"],
        false,
        "the file already held user content"
    );
    let uninstall = pair.run(&dir, &["setup", "--uninstall"]);
    assert_eq!(uninstall["ok"], true, "{uninstall}");
    let text = fs::read_to_string(dir.join(".claude/settings.json")).unwrap();
    assert!(text.contains("\"theme\""), "{text}");
}

#[test]
fn the_command_line_contract_names_the_option_and_its_conflicts() {
    let pair = Pair::new();
    let before = tree(&pair.original);
    for args in [
        vec!["setup", "--forget-missing", "--claim-root"],
        vec!["setup", "--forget-missing", "--uninstall"],
        vec!["setup", "--forget-missing", "--agent", "claude"],
        vec!["setup", "--forget-missing", "--catalog"],
        vec!["setup", "--forget-missing", "--hook-purpose", "guard"],
        vec![
            "setup",
            "--forget-missing",
            "--remove-hook-purpose",
            "guard",
        ],
        vec!["setup", "--forget-missing", "--readonly-permissions"],
        vec!["setup", "--forget-missing", "--rollback", "tx-x"],
        vec!["setup", "--forget-missing", "--dry-run", "--expect", "abc"],
        vec![
            "setup",
            "--forget-missing",
            "--expect",
            "abc",
            "--rollback",
            "tx-x",
        ],
        vec!["setup", "--expect", "abc"],
    ] {
        let out = executable::command()
            .current_dir(&pair.original)
            .args(&args)
            .arg("--json")
            .output()
            .unwrap();
        assert!(!out.status.success(), "{args:?}");
    }
    assert_eq!(before, tree(&pair.original));

    let help = executable::command()
        .args(["setup", "--help"])
        .output()
        .unwrap();
    let help = String::from_utf8_lossy(&help.stdout);
    assert!(help.contains("--forget-missing"), "{help}");
    let schema = executable::command()
        .args(["setup", "--schema"])
        .output()
        .unwrap();
    let schema: Value = serde_json::from_slice(&schema.stdout).unwrap();
    let text = schema.to_string();
    assert!(
        text.contains("forget_missing") || text.contains("forget-missing"),
        "{text}"
    );
    assert!(
        text.contains("forget_missing_dry_run_has_no_writes"),
        "{text}"
    );
}
