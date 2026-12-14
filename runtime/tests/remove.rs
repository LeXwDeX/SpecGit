use serde_json::{Value, json};
use specgit::{
    assets::{self, AssetStore, Change},
    guidance, local_exclude,
};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
#[cfg(feature = "test-fixtures")]
#[path = "support/acceptance.rs"]
mod acceptance;
#[cfg(feature = "test-fixtures")]
#[path = "support/delivery.rs"]
mod delivery;
#[cfg(feature = "test-fixtures")]
use delivery::executable;
#[cfg(not(feature = "test-fixtures"))]
#[path = "support/executable.rs"]
mod executable;

fn git(root: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().into()
}
fn inventory(root: &Path) -> BTreeMap<PathBuf, Value> {
    let mut files = BTreeMap::new();
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files.extend(inventory(&path));
        } else if path.file_name().unwrap() != ".specgit-lock" {
            #[cfg(unix)]
            let mode = {
                use std::os::unix::fs::PermissionsExt;
                Some(fs::metadata(&path).unwrap().permissions().mode() & 0o7777)
            };
            #[cfg(not(unix))]
            let mode: Option<u32> = None;
            files.insert(
                path.clone(),
                json!({"hash":assets::hash(&fs::read(&path).unwrap()),"mode":mode}),
            );
        }
    }
    files
}
#[cfg(feature = "test-fixtures")]
fn checkpoint_path(f: &delivery::Fixture) -> PathBuf {
    PathBuf::from(git(&f.root, &["rev-parse", "--absolute-git-dir"]))
        .join("specgit-v2/selection.json")
}
#[cfg(feature = "test-fixtures")]
fn edit_checkpoint(f: &delivery::Fixture, edit: impl FnOnce(&mut Value)) -> PathBuf {
    let checkpoint = checkpoint_path(f);
    let mut saved: Value = serde_json::from_slice(&fs::read(&checkpoint).unwrap()).unwrap();
    edit(&mut saved);
    fs::write(&checkpoint, serde_json::to_vec(&saved).unwrap()).unwrap();
    checkpoint
}
#[cfg(feature = "test-fixtures")]
fn requestless_checkpoint(f: &delivery::Fixture) -> PathBuf {
    edit_checkpoint(f, |saved| {
        saved["request"] = json!(null);
        saved["request_write_started"] = json!(false);
        saved["request_intent"] = json!(null);
    })
}
fn initialize(root: &Path) {
    let private = PathBuf::from(git(root, &["rev-parse", "--absolute-git-dir"])).join("specgit-v2");
    let exclude = PathBuf::from(git(
        root,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "info/exclude",
        ],
    ));
    let declaration = specgit::config::read(root).unwrap().unwrap_or_default();
    let mut bytes = declaration.bytes().unwrap();
    bytes.push(b'\n');
    let mut changes = guidance::changes(root, &private, &declaration, &declaration, true).unwrap();
    changes.push(Change::new(root.join(".specgit.yaml"), Some(bytes)).unwrap());
    changes.push(local_exclude::change(&exclude, &[".specgit.yaml"]).unwrap());
    AssetStore::lock(
        &private.join("assets"),
        &[
            root.into(),
            private.clone(),
            exclude.parent().unwrap().into(),
        ],
        Duration::from_secs(2),
    )
    .unwrap()
    .apply(changes)
    .unwrap();
}
struct Fixture {
    _temp: tempfile::TempDir,
    base: PathBuf,
    root: PathBuf,
    private: PathBuf,
}
impl Fixture {
    fn new(initialized: bool) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let root = base.join("checkout");
        fs::create_dir(&root).unwrap();
        git(&root, &["init", "-b", "feature"]);
        git(
            &root,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "commit",
                "--allow-empty",
                "-m",
                "fixture",
            ],
        );
        let root = PathBuf::from(git(&root, &["rev-parse", "--show-toplevel"]));
        let private =
            PathBuf::from(git(&root, &["rev-parse", "--absolute-git-dir"])).join("specgit-v2");
        if initialized {
            initialize(&root);
        }
        Self {
            _temp: temp,
            base,
            root,
            private,
        }
    }
    fn run(&self, args: &[&str]) -> Value {
        let out = executable::command()
            .current_dir(&self.root)
            .args(args)
            .arg("--json")
            .output()
            .unwrap();
        let value: Value =
            serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("{:?}", out));
        assert_eq!(out.status.code(), value["exit"].as_i64().map(|n| n as i32));
        value
    }
    fn apply(&self, preview: &Value) -> Value {
        self.run(&[
            "remove",
            "--apply",
            "--expect",
            preview["evidence"]["preview_sha256"].as_str().unwrap(),
        ])
    }
    fn agents(&self) {
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(specgit::setup::project::install_with_context(
                &specgit::setup::project::Options {
                    agents: vec![specgit::setup::Agent::Claude, specgit::setup::Agent::Codex],
                    opencode_claude_hooks: false,
                    uninstall: false,
                    dry_run: false,
                    rollback: None,
                    readonly_permissions: false,
                    remove_readonly_permissions: false,
                },
                &specgit::setup::HookOptions {
                    purposes: vec![
                        specgit::setup::HookPurpose::Guard,
                        specgit::setup::HookPurpose::Context,
                    ],
                    opencode_async_rewake: false,
                },
                &self.root,
                &self.private.join("agent-assets"),
                &executable::binary().canonicalize().unwrap(),
                &specgit::process::Process::default(),
            ))
            .unwrap();
    }

    fn claude_with_readonly_permissions(&self) {
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(specgit::setup::project::install_with_context(
                &specgit::setup::project::Options {
                    agents: vec![specgit::setup::Agent::Claude],
                    opencode_claude_hooks: false,
                    uninstall: false,
                    dry_run: false,
                    rollback: None,
                    readonly_permissions: true,
                    remove_readonly_permissions: false,
                },
                &specgit::setup::HookOptions {
                    purposes: vec![specgit::setup::HookPurpose::Context],
                    opencode_async_rewake: false,
                },
                &self.root,
                &self.private.join("agent-assets"),
                &executable::binary().canonicalize().unwrap(),
                &specgit::process::Process::default(),
            ))
            .unwrap();
    }
}

#[test]
fn default_preview_is_read_only_and_removal_rollback_preserve_mixed_owned_assets() {
    let f = Fixture::new(false);
    fs::write(f.root.join("AGENTS.md"), "user rules\n\n").unwrap();
    fs::write(f.root.join("CLAUDE.md"), "claude rules\n\n").unwrap();
    initialize(&f.root);
    let hook = PathBuf::from(git(
        &f.root,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "hooks/pre-commit",
        ],
    ));
    let user_hook = b"#!/bin/sh\nprintf 'user hook'\n";
    fs::write(&hook, user_hook).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o751)).unwrap();
    }
    assert!(
        Command::new(executable::binary())
            .current_dir(&f.root)
            .args(["guard", "--install"])
            .output()
            .unwrap()
            .status
            .success()
    );
    f.agents();
    let before = inventory(&f.base);
    let preview = f.run(&["remove"]);
    assert_eq!(preview["status"], "prepared", "{preview}");
    assert_eq!(inventory(&f.base), before);
    assert_eq!(
        f.run(&["remove", "--dry-run"])["evidence"]["preview_sha256"],
        preview["evidence"]["preview_sha256"]
    );
    assert!(!f.private.join("removal").exists());
    let applied = f.apply(&preview);
    assert_eq!(applied["status"], "removed", "{applied}");
    assert!(!f.root.join(".specgit.yaml").exists());
    assert_eq!(
        fs::read(f.root.join("AGENTS.md")).unwrap(),
        b"user rules\n\n"
    );
    assert_eq!(
        fs::read(f.root.join("CLAUDE.md")).unwrap(),
        b"claude rules\n\n"
    );
    assert_eq!(fs::read(&hook).unwrap(), user_hook);
    assert!(!f.private.join("guard-hooks.json").exists());
    assert!(
        !f.root
            .join(".agents/skills/specgit-native/SKILL.md")
            .exists()
    );
    assert_eq!(f.run(&["remove"])["status"], "prepared");
    let id = applied["evidence"]["transaction"]["transaction"]
        .as_str()
        .unwrap();
    assert_eq!(
        f.run(&["remove", "--rollback", id])["status"],
        "rolled_back"
    );
    for (path, value) in &before {
        assert_eq!(
            inventory(&f.base).get(path),
            Some(value),
            "{}",
            path.display()
        );
    }
}

/// The mode an ordinary new file gets under this process's umask.
#[cfg(unix)]
fn umask_file_mode() -> u32 {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let directory = tempfile::tempdir().unwrap();
    let file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o666)
        .open(directory.path().join("probe"))
        .unwrap();
    file.metadata().unwrap().permissions().mode() & 0o666
}

#[cfg(unix)]
#[test]
fn whole_project_removal_rejects_permission_drift_before_any_write() {
    use std::os::unix::fs::PermissionsExt;
    for relative in [
        "AGENTS.md",
        ".codex/hooks.json",
        ".claude/settings.json",
        ".git/specgit-v2/agent-assets/ownership.json",
    ] {
        // Keep init guidance absent so its separate proof cannot mask a missing
        // project-agent permission check in the whole-project removal path.
        let f = Fixture::new(false);
        f.agents();
        assert_eq!(f.run(&["remove"])["status"], "prepared");
        let path = f.root.join(relative);
        // Committable assets follow the umask; private state stays owner-only.
        let created = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        let expected_mode = if relative.contains("specgit-v2") {
            0o600
        } else {
            umask_file_mode()
        };
        assert_eq!(created, expected_mode, "{relative}");
        // These files are untracked, so any mode change is drift.
        let drifted = created ^ 0o040;
        let (recorded_text, observed_text) = (
            format!("recorded unix_mode={created:04o}"),
            format!("observed unix_mode={drifted:04o}"),
        );
        fs::set_permissions(&path, fs::Permissions::from_mode(drifted)).unwrap();
        let before = inventory(&f.base);
        for args in [vec!["remove"], vec!["remove", "--dry-run"]] {
            let preview = f.run(&args);
            assert_eq!(preview["exit"], 3, "{relative}: {preview}");
            let diagnostics = preview["diagnostics"].to_string();
            for expected in [
                "ownership_conflict",
                recorded_text.as_str(),
                observed_text.as_str(),
            ] {
                assert!(diagnostics.contains(expected), "{relative}: {preview}");
            }
            assert_eq!(inventory(&f.base), before);
            let applied = f.apply(&preview);
            assert_eq!(applied["exit"], 3, "{relative}: {applied}");
            assert!(
                applied["diagnostics"]
                    .to_string()
                    .contains("ownership_conflict")
            );
            assert_eq!(inventory(&f.base), before);
            assert!(!f.private.join("removal").exists());
        }
    }
}

#[test]
fn whole_project_removal_preserves_readonly_host_settings() {
    let f = Fixture::new(false);
    f.agents();
    let path = f.root.join(".codex/hooks.json");
    let original = fs::metadata(&path).unwrap().permissions();
    let mut changed = original.clone();
    changed.set_readonly(true);
    fs::set_permissions(&path, changed).unwrap();
    let before = inventory(&f.base);
    let preview = f.run(&["remove", "--dry-run"]);
    let after = inventory(&f.base);
    let readonly = fs::metadata(&path).unwrap().permissions().readonly();
    // Restore only this disposable fixture so Windows can remove its directory.
    fs::set_permissions(&path, original).unwrap();
    assert_eq!(preview["exit"], 3, "{preview}");
    let diagnostic = preview["diagnostics"].to_string();
    assert!(diagnostic.contains("ownership_conflict"), "{preview}");
    assert!(diagnostic.contains("readonly=false"), "{preview}");
    assert!(diagnostic.contains("readonly=true"), "{preview}");
    assert_eq!(after, before);
    assert!(readonly);
}

#[cfg(unix)]
#[test]
fn whole_project_removal_cannot_use_an_older_matching_permission() {
    use std::os::unix::fs::PermissionsExt;
    for relative in [
        ".agents/skills/specgit-native/SKILL.md",
        ".codex/hooks.json",
    ] {
        let f = Fixture::new(false);
        f.agents();
        let private = f.private.join("agent-assets");
        let receipt_path = private.join("ownership.json");
        let receipt: Value = serde_json::from_slice(&fs::read(&receipt_path).unwrap()).unwrap();
        let path = f.root.join(relative);
        let mut change = Change::new(path.clone(), Some(fs::read(&path).unwrap())).unwrap();
        change.permissions = Some(fs::Permissions::from_mode(0o640));
        AssetStore::lock(
            &private,
            &[f.root.clone(), private.clone()],
            Duration::from_secs(2),
        )
        .unwrap()
        .apply(vec![
            change,
            Change::new(receipt_path, Some(serde_json::to_vec(&receipt).unwrap())).unwrap(),
        ])
        .unwrap();
        // This matches an old transaction but contradicts the asset write in
        // the current receipt's chain. Digest-gated apply must reject it too.
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let before = inventory(&f.base);
        let preview = f.run(&["remove"]);
        assert_eq!(preview["exit"], 3, "{relative}: {preview}");
        let diagnostics = preview["diagnostics"].to_string();
        assert!(diagnostics.contains("recorded unix_mode=0640"), "{preview}");
        assert!(diagnostics.contains("observed unix_mode=0600"), "{preview}");
        assert_eq!(inventory(&f.base), before);
        let applied = f.apply(&preview);
        assert_eq!(applied["exit"], 3, "{applied}");
        assert!(
            applied["diagnostics"]
                .to_string()
                .contains("ownership_conflict")
        );
        assert_eq!(inventory(&f.base), before);
        assert!(!f.private.join("removal").exists());
    }
}

#[test]
fn a_user_only_repository_is_not_adopted_and_preview_never_creates_private_state() {
    let f = Fixture::new(false);
    let tracked = f.root.join("notes.txt");
    fs::write(&tracked, "unchanged user content").unwrap();
    git(&f.root, &["add", "notes.txt"]);
    git(
        &f.root,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-m",
            "user content",
        ],
    );
    fs::File::options()
        .write(true)
        .open(tracked)
        .unwrap()
        .set_times(
            fs::FileTimes::new().set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1)),
        )
        .unwrap();
    fs::write(f.root.join("AGENTS.md"), b"unmanaged rules").unwrap();
    let hooks = PathBuf::from(git(
        &f.root,
        &["rev-parse", "--path-format=absolute", "--git-path", "hooks"],
    ));
    fs::write(hooks.join("pre-push"), b"not a shell hook").unwrap();
    let before = inventory(&f.base);
    let preview = f.run(&["remove", "--dry-run"]);
    assert_eq!(preview["exit"], 0, "{preview}");
    assert_eq!(inventory(&f.base), before);
    assert!(!f.private.exists());
    assert_eq!(f.apply(&preview)["evidence"]["transaction"]["changes"], 0);
    assert_eq!(inventory(&f.base), before);
}

#[test]
fn edited_unowned_or_tracked_assets_are_conflicts_and_stale_previews_never_write() {
    for fault in [
        "declaration",
        "guidance",
        "skill",
        "tracked",
        "unowned",
        "malformed config",
        "malformed checkpoint",
    ] {
        let f = Fixture::new(true);
        match fault {
            "declaration" => {
                let mut bytes = fs::read(f.root.join(".specgit.yaml")).unwrap();
                bytes.extend(b"# user edit\n");
                fs::write(f.root.join(".specgit.yaml"), bytes).unwrap();
            }
            "guidance" => {
                let path = f.root.join("AGENTS.md");
                let text = fs::read_to_string(&path).unwrap();
                fs::write(path, text.replace("specgit init", "user changed:")).unwrap();
            }
            "skill" => {
                f.agents();
                fs::write(
                    f.root.join(".agents/skills/specgit-native/SKILL.md"),
                    "edited private skill",
                )
                .unwrap();
            }
            "tracked" => {
                git(&f.root, &["add", "-f", ".specgit.yaml"]);
            }
            "malformed config" => {
                fs::write(f.root.join(".specgit.yaml"), "version: invalid\n").unwrap()
            }
            "malformed checkpoint" => {
                fs::write(f.private.join("selection.json"), "not-json").unwrap()
            }
            _ => {
                fs::remove_dir_all(f.private.join("assets")).unwrap();
            }
        }
        let before = inventory(&f.base);
        let rejected = f.run(&["remove"]);
        assert_ne!(rejected["exit"], 0, "{fault}: {rejected}");
        assert!(
            rejected["evidence"]["assets"]
                .as_array()
                .unwrap()
                .iter()
                .any(|a| a["state"] == "conflict"),
            "{fault}: {rejected}"
        );
        assert_eq!(inventory(&f.base), before, "{fault}");
        assert!(!f.private.join("removal").exists());
    }
    let f = Fixture::new(true);
    let preview = f.run(&["remove"]);
    let path = f.root.join("AGENTS.md");
    let text = fs::read_to_string(&path).unwrap();
    fs::write(&path, format!("{text}later user rules")).unwrap();
    let before = inventory(&f.base);
    let rejected = f.apply(&preview);
    assert_eq!(
        rejected["diagnostics"][0]["code"], "concurrent_edit",
        "{rejected}"
    );
    assert_eq!(inventory(&f.base), before);
    assert!(!f.private.join("removal").exists());
}

#[test]
fn receiptless_worktree_removes_only_unmodified_earlier_release_guidance() {
    let old = include_str!("fixtures/guidance-2.4.0-en.txt");
    for block in [old.to_owned(), old.replacen("SpecGit", "Spec Git", 2)] {
        let f = Fixture::new(true);
        for name in ["AGENTS.md", "CLAUDE.md"] {
            fs::write(f.root.join(name), format!("user rules\n\n{block}\n")).unwrap();
        }
        // A fresh clone or linked worktree has the committed block but no receipt.
        fs::remove_file(f.private.join("guidance.json")).unwrap();
        let before = inventory(&f.base);
        let preview = f.run(&["remove"]);
        if block != old {
            assert_ne!(preview["exit"], 0, "{preview}");
            assert!(
                preview["evidence"]["assets"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|a| a["state"] == "conflict"),
                "{preview}"
            );
            assert_eq!(inventory(&f.base), before);
            continue;
        }
        assert_eq!(preview["status"], "prepared", "{preview}");
        let applied = f.apply(&preview);
        assert_eq!(applied["status"], "removed", "{applied}");
        for name in ["AGENTS.md", "CLAUDE.md"] {
            assert_eq!(fs::read(f.root.join(name)).unwrap(), b"user rules\n\n");
        }
    }
}

#[test]
fn linked_worktrees_keep_shared_exclusions_hooks_and_private_agent_assets() {
    for husky in [false, true] {
        let f = Fixture::new(true);
        if husky {
            fs::create_dir_all(f.root.join(".husky/_")).unwrap();
            git(
                &f.root,
                &[
                    "config",
                    "core.hooksPath",
                    f.root.join(".husky/_").to_str().unwrap(),
                ],
            );
        }
        f.agents();
        assert!(
            executable::command()
                .current_dir(&f.root)
                .args(["guard", "--install"])
                .output()
                .unwrap()
                .status
                .success()
        );
        git(
            &f.root,
            &["worktree", "add", "-b", "sibling", "../linked", "HEAD"],
        );
        let sibling = f.root.parent().unwrap().join("linked");
        initialize(&sibling);
        let sibling_private = PathBuf::from(git(&sibling, &["rev-parse", "--absolute-git-dir"]))
            .join("specgit-v2/agent-assets");
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(specgit::setup::project::install_with_context(
                &specgit::setup::project::Options {
                    agents: vec![specgit::setup::Agent::Opencode],
                    opencode_claude_hooks: false,
                    uninstall: false,
                    dry_run: false,
                    rollback: None,
                    readonly_permissions: false,
                    remove_readonly_permissions: false,
                },
                &specgit::setup::HookOptions::default(),
                &sibling,
                &sibling_private,
                &executable::binary().canonicalize().unwrap(),
                &specgit::process::Process::default(),
            ))
            .unwrap();
        let sibling_before = inventory(&sibling);
        let exclude = PathBuf::from(git(
            &f.root,
            &[
                "rev-parse",
                "--path-format=absolute",
                "--git-path",
                "info/exclude",
            ],
        ));
        let exclude_before = fs::read(&exclude).unwrap();
        let hook = if husky {
            f.root.join(".husky/pre-push")
        } else {
            PathBuf::from(git(
                &f.root,
                &[
                    "rev-parse",
                    "--path-format=absolute",
                    "--git-path",
                    "hooks/pre-push",
                ],
            ))
        };
        let hook_before = fs::read(&hook).unwrap();
        let preview = f.run(&["remove"]);
        assert_eq!(preview["status"], "prepared", "{preview}");
        assert_eq!(
            preview["evidence"]["shared_consumers"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(f.apply(&preview)["status"], "removed");
        assert_eq!(inventory(&sibling), sibling_before);
        assert_eq!(fs::read(exclude).unwrap(), exclude_before);
        assert_eq!(fs::read(hook).unwrap(), hook_before);
        assert!(f.private.join("guard-hooks.json").exists());
    }
}

#[test]
fn a_sibling_with_private_state_but_no_declaration_still_consumes_shared_assets() {
    let f = Fixture::new(true);
    assert!(
        executable::command()
            .current_dir(&f.root)
            .args(["guard", "--install"])
            .output()
            .unwrap()
            .status
            .success()
    );
    git(
        &f.root,
        &["worktree", "add", "-b", "sibling", "../linked", "HEAD"],
    );
    let sibling = f.root.parent().unwrap().join("linked");
    initialize(&sibling);
    // The sibling crossed a commit that untracked its declaration.
    fs::remove_file(sibling.join(".specgit.yaml")).unwrap();
    let exclude = PathBuf::from(git(
        &f.root,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "info/exclude",
        ],
    ));
    let hook = PathBuf::from(git(
        &f.root,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "hooks/pre-commit",
        ],
    ));
    let exclude_before = fs::read(&exclude).unwrap();
    let hook_before = fs::read(&hook).unwrap();
    let preview = f.run(&["remove"]);
    assert_eq!(preview["status"], "prepared", "{preview}");
    let consumers = preview["evidence"]["shared_consumers"].as_array().unwrap();
    assert_eq!(consumers.len(), 1, "{preview}");
    assert_eq!(consumers[0]["declaration_sha256"], Value::Null);
    assert_eq!(consumers[0]["private_state"], json!(["guidance.json"]));
    assert_eq!(consumers[0]["shares_hooks"], true);
    assert_eq!(f.apply(&preview)["status"], "removed");
    assert_eq!(fs::read(&exclude).unwrap(), exclude_before);
    assert_eq!(fs::read(&hook).unwrap(), hook_before);
    assert!(!f.root.join(".specgit.yaml").exists());
}

#[test]
fn rollback_does_not_overwrite_later_user_edits_and_invalid_modes_are_zero_write() {
    let f = Fixture::new(true);
    for args in [
        vec!["remove", "--apply"],
        vec!["remove", "--expect", "invalid"],
        vec!["remove", "--apply", "--expect", "bad", "--dry-run"],
        vec!["remove", "--rollback", "bad", "--dry-run"],
    ] {
        let before = inventory(&f.base);
        assert_eq!(f.run(&args)["exit"], 2);
        assert_eq!(inventory(&f.base), before);
    }
    let applied = f.apply(&f.run(&["remove"]));
    assert_eq!(applied["status"], "removed", "{applied}");
    fs::write(f.root.join("AGENTS.md"), "later user edit").unwrap();
    let before = inventory(&f.base);
    let id = applied["evidence"]["transaction"]["transaction"]
        .as_str()
        .unwrap();
    assert_eq!(
        f.run(&["remove", "--rollback", id])["diagnostics"][0]["code"],
        "rollback_conflict"
    );
    assert_eq!(inventory(&f.base), before);
}

#[cfg(feature = "test-fixtures")]
#[test]
fn only_native_completed_checkpoints_can_be_removed_without_remote_writes() {
    for provider in ["github", "gitlab"] {
        let f = acceptance::fixture(provider);
        let tracked = f.root.join("notes.txt");
        fs::write(&tracked, "unchanged user content").unwrap();
        git(&f.root, &["add", "notes.txt"]);
        git(&f.root, &["commit", "-m", "user content"]);
        git(&f.root, &["rm", "--cached", ".specgit.yaml"]);
        initialize(&f.root);
        let inspect = || {
            let out = f
                .command(&["remove", "--dry-run"])
                .env_remove("GIT_OPTIONAL_LOCKS")
                .output()
                .unwrap();
            serde_json::from_slice::<Value>(&out.stdout).unwrap()
        };
        fs::File::options()
            .write(true)
            .open(&tracked)
            .unwrap()
            .set_times(
                fs::FileTimes::new().set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1)),
            )
            .unwrap();
        let before = inventory(&f.root);
        let writes = f.writes();
        let rejected = inspect();
        assert_ne!(rejected["exit"], 0, "{provider}: {rejected}");
        assert_eq!(inventory(&f.root), before);
        f.edit(|s| s["issues"][0]["state"] = json!("closed"));
        let unmerged = inspect();
        assert_ne!(unmerged["exit"], 0, "{provider}: {unmerged}");
        assert_eq!(inventory(&f.root), before);
        f.edit(|s| s["issues"][0]["state"] = json!("open"));
        f.edit(|s| {
            s["requests"][0]["state"] = json!(if provider == "github" {
                "closed"
            } else {
                "merged"
            });
            s["requests"][0]["merged"] = json!(true);
        });
        assert_ne!(f.run(&["remove"])["exit"], 0);
        f.edit(|s| s["issues"][0]["state"] = json!("closed"));
        let status = f.run(&["pr", "--status"]);
        assert_eq!(status["exit"], 0, "{provider}: {status}");
        let checkpoint = PathBuf::from(git(&f.root, &["rev-parse", "--absolute-git-dir"]))
            .join("specgit-v2/selection.json");
        let saved: Value = serde_json::from_slice(&fs::read(&checkpoint).unwrap()).unwrap();
        assert_eq!(saved["delivered_request"], 41, "{provider}: {saved}");
        git(&f.root, &["switch", "-c", "next-work"]);
        let foreign = inspect();
        assert_ne!(foreign["exit"], 0, "{provider}: {foreign}");
        assert!(foreign.to_string().contains("feature"), "{foreign}");
        assert!(
            foreign.to_string().contains("issue <spec> --branch <name>"),
            "{foreign}"
        );
        git(&f.root, &["switch", "feature"]);
        let mut pending = saved.clone();
        pending["intents"].as_array_mut().unwrap().push(json!({
            "title": "fix: pending", "body": "body", "labels": [],
            "issue": null, "write_started": true
        }));
        fs::write(&checkpoint, serde_json::to_vec(&pending).unwrap()).unwrap();
        assert_ne!(inspect()["exit"], 0, "{provider}: pending write");
        fs::write(&checkpoint, serde_json::to_vec(&saved).unwrap()).unwrap();
        fs::File::options()
            .write(true)
            .open(&tracked)
            .unwrap()
            .set_times(
                fs::FileTimes::new().set_modified(std::time::UNIX_EPOCH + Duration::from_secs(2)),
            )
            .unwrap();
        let before = inventory(&f.root);
        let preview = inspect();
        assert_eq!(preview["status"], "prepared", "{provider}: {preview}");
        assert_eq!(inventory(&f.root), before);
        let digest = preview["evidence"]["preview_sha256"].as_str().unwrap();
        f.edit(|s| s["issues"][0]["state"] = json!("open"));
        let local = inventory(&f.root);
        assert_ne!(f.run(&["remove", "--apply", "--expect", digest])["exit"], 0);
        assert_eq!(inventory(&f.root), local);
        f.edit(|s| s["issues"][0]["state"] = json!("closed"));
        let applied = f.run(&["remove", "--apply", "--expect", digest]);
        assert_eq!(applied["status"], "removed", "{provider}: {applied}");
        let private =
            PathBuf::from(git(&f.root, &["rev-parse", "--absolute-git-dir"])).join("specgit-v2");
        assert!(!private.join("selection.json").exists());
        assert!(!f.root.join(".specgit.yaml").exists());
        assert_eq!(f.writes(), writes);
        let id = applied["evidence"]["transaction"]["transaction"]
            .as_str()
            .unwrap();
        // The rollback entrypoint requires neither the removed declaration nor native access.
        assert_eq!(
            f.run(&["remove", "--rollback", id])["status"],
            "rolled_back"
        );
        assert!(private.join("selection.json").exists());
    }
}

#[cfg(feature = "test-fixtures")]
#[test]
fn closed_unmerged_checkpoint_can_be_removed_without_issue_closure() {
    for provider in ["github", "gitlab"] {
        let f = acceptance::fixture(provider);
        let tracked = f.root.join("notes.txt");
        fs::write(&tracked, "unchanged user content").unwrap();
        git(&f.root, &["add", "notes.txt"]);
        git(&f.root, &["commit", "-m", "user content"]);
        git(&f.root, &["rm", "--cached", ".specgit.yaml"]);
        initialize(&f.root);
        f.edit(|s| {
            s["requests"][0]["state"] = json!("closed");
            s["requests"][0]["merged"] = json!(false);
        });
        let preview = f.run(&["remove", "--dry-run"]);
        assert_eq!(preview["status"], "prepared", "{provider}: {preview}");
        assert_eq!(
            preview["evidence"]["checkpoint"]["state"], "closed_unmerged",
            "{provider}: {preview}"
        );
        let digest = preview["evidence"]["preview_sha256"].as_str().unwrap();
        let applied = f.run(&["remove", "--apply", "--expect", digest]);
        assert_eq!(applied["status"], "removed", "{provider}: {applied}");
        assert_eq!(
            applied["evidence"]["checkpoint"]["state"], "closed_unmerged",
            "{provider}: {applied}"
        );
    }
}

#[cfg(feature = "test-fixtures")]
#[test]
fn requestless_checkpoint_can_be_removed() {
    for provider in ["github", "gitlab"] {
        let f = acceptance::fixture(provider);
        let tracked = f.root.join("notes.txt");
        fs::write(&tracked, "unchanged user content").unwrap();
        git(&f.root, &["add", "notes.txt"]);
        git(&f.root, &["commit", "-m", "user content"]);
        git(&f.root, &["rm", "--cached", ".specgit.yaml"]);
        initialize(&f.root);
        let checkpoint = requestless_checkpoint(&f);
        let before = fs::read(&checkpoint).unwrap();
        let calls = f.state()["calls"].as_array().unwrap().clone();
        let writes = f.writes();
        let preview = f.run(&["remove", "--dry-run"]);
        assert_eq!(preview["status"], "prepared", "{provider}: {preview}");
        assert_eq!(
            preview["evidence"]["checkpoint"]["state"], "no_request",
            "{provider}: {preview}"
        );
        assert_eq!(
            fs::read(&checkpoint).unwrap(),
            before,
            "{provider}: dry-run wrote"
        );
        assert_eq!(f.writes(), writes, "{provider}: preview must not write");
        let calls_after = f.state()["calls"].as_array().unwrap().clone();
        let new_calls = &calls_after[calls.len()..];
        assert!(
            new_calls.iter().all(|call| {
                let endpoint = call["endpoint"].as_str().unwrap_or_default();
                !endpoint.contains("/pulls/") && !endpoint.contains("merge_requests/")
            }),
            "{provider}: requestless preview read request evidence: {new_calls:?}"
        );
        let digest = preview["evidence"]["preview_sha256"].as_str().unwrap();
        let applied = f.run(&["remove", "--apply", "--expect", digest]);
        assert_eq!(applied["status"], "removed", "{provider}: {applied}");
        assert_eq!(
            applied["evidence"]["checkpoint"]["state"], "no_request",
            "{provider}: {applied}"
        );
        let item = applied["evidence"]["assets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| {
                item["path"]
                    .as_str()
                    .is_some_and(|path| path.ends_with("selection.json"))
            })
            .unwrap();
        assert_eq!(
            item["ownership"], "local_checkpoint_without_request",
            "{provider}: {applied}"
        );
        assert_eq!(item["state"], "removed", "{provider}: {applied}");
        assert!(!checkpoint.exists(), "{provider}");
    }
}

#[cfg(feature = "test-fixtures")]
#[test]
fn requestless_checkpoint_with_a_regenerable_intent_can_be_removed() {
    for provider in ["github", "gitlab"] {
        let f = acceptance::fixture(provider);
        let tracked = f.root.join("notes.txt");
        fs::write(&tracked, "unchanged user content").unwrap();
        git(&f.root, &["add", "notes.txt"]);
        git(&f.root, &["commit", "-m", "user content"]);
        git(&f.root, &["rm", "--cached", ".specgit.yaml"]);
        initialize(&f.root);
        let head = "a".repeat(40);
        let checkpoint = edit_checkpoint(&f, |saved| {
            saved["request"] = json!(null);
            saved["request_write_started"] = json!(false);
            saved["request_intent"] = json!({
                "head": head,
                "title": "feat: first spec",
                "body": "regenerable request proposal",
                "labels": []
            });
        });
        let saved: Value = serde_json::from_slice(&fs::read(&checkpoint).unwrap()).unwrap();
        assert!(
            saved["request_intent"].is_object(),
            "{provider}: fixture precondition: {saved}"
        );
        let preview = f.run(&["remove", "--dry-run"]);
        assert_eq!(preview["status"], "prepared", "{provider}: {preview}");
        let digest = preview["evidence"]["preview_sha256"].as_str().unwrap();
        let applied = f.run(&["remove", "--apply", "--expect", digest]);
        assert_eq!(applied["status"], "removed", "{provider}: {applied}");
        assert!(!checkpoint.exists(), "{provider}");
    }
}

#[cfg(feature = "test-fixtures")]
#[test]
fn requestless_target_branch_checkpoint_can_be_removed() {
    for provider in ["github", "gitlab"] {
        let f = acceptance::fixture(provider);
        let tracked = f.root.join("notes.txt");
        fs::write(&tracked, "unchanged user content").unwrap();
        git(&f.root, &["add", "notes.txt"]);
        git(&f.root, &["commit", "-m", "user content"]);
        git(&f.root, &["rm", "--cached", ".specgit.yaml"]);
        initialize(&f.root);
        git(&f.root, &["switch", "-q", "-C", "main"]);
        let checkpoint = requestless_checkpoint(&f);
        edit_checkpoint(&f, |saved| {
            saved["branch"] = json!("main");
            saved["target"] = json!("main");
        });
        let preview = f.run(&["remove", "--dry-run"]);
        assert_eq!(preview["status"], "prepared", "{provider}: {preview}");
        assert_eq!(
            preview["evidence"]["checkpoint"]["state"], "no_request",
            "{provider}: {preview}"
        );
        let digest = preview["evidence"]["preview_sha256"].as_str().unwrap();
        let applied = f.run(&["remove", "--apply", "--expect", digest]);
        assert_eq!(applied["status"], "removed", "{provider}: {applied}");
        assert!(!checkpoint.exists(), "{provider}");
    }
}

#[cfg(feature = "test-fixtures")]
#[test]
fn requestless_removal_keeps_the_existing_safety_guards() {
    type CheckpointMutation = fn(&mut Value);
    let cases: [(&str, CheckpointMutation); 5] = [
        ("pending request write", |saved| {
            saved["request_write_started"] = json!(true);
        }),
        ("unresolved issue intent", |saved| {
            saved["intents"][0]["issue"] = json!(null);
            saved["intents"][0]["write_started"] = json!(false);
        }),
        ("project mismatch", |saved| {
            saved["project_id"] = json!(999);
        }),
        ("target mismatch", |saved| {
            saved["target"] = json!("other");
        }),
        ("delivered request mismatch", |saved| {
            saved["delivered_request"] = json!(41);
            saved["request"] = json!(null);
        }),
    ];
    for provider in ["github", "gitlab"] {
        for (case, mutate) in cases {
            let f = acceptance::fixture(provider);
            let tracked = f.root.join("notes.txt");
            fs::write(&tracked, "unchanged user content").unwrap();
            git(&f.root, &["add", "notes.txt"]);
            git(&f.root, &["commit", "-m", "user content"]);
            git(&f.root, &["rm", "--cached", ".specgit.yaml"]);
            initialize(&f.root);
            let checkpoint = requestless_checkpoint(&f);
            edit_checkpoint(&f, mutate);
            let before = fs::read(&checkpoint).unwrap();
            let inventory_before = inventory(&f.root);
            let preview = f.run(&["remove", "--dry-run"]);
            assert_ne!(preview["exit"], 0, "{provider} {case}: {preview}");
            assert_eq!(
                preview["diagnostics"][0]["code"], "ownership_conflict",
                "{provider} {case}: {preview}"
            );
            assert_eq!(
                fs::read(&checkpoint).unwrap(),
                before,
                "{provider} {case}: checkpoint changed"
            );
            assert_eq!(
                inventory(&f.root),
                inventory_before,
                "{provider} {case}: preview changed the worktree"
            );
        }
    }
}

#[cfg(feature = "test-fixtures")]
#[test]
fn interrupted_removal_blocks_new_plans_and_recovers_from_durable_preimages() {
    let f = Fixture::new(true);
    let before = inventory(&f.root);
    let preview = f.run(&["remove"]);
    let out = Command::new(env!("CARGO_BIN_EXE_specgit"))
        .current_dir(&f.root)
        .args([
            "remove",
            "--apply",
            "--expect",
            preview["evidence"]["preview_sha256"].as_str().unwrap(),
        ])
        .env("SPECGIT_FIXTURE_ASSET_CRASH", "before-write:1")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(99));
    let rejected = f.run(&["remove"]);
    assert_ne!(rejected["exit"], 0, "{rejected}");
    let id = fs::read_dir(f.private.join("removal/transactions"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .file_name()
        .into_string()
        .unwrap();
    assert_eq!(
        f.run(&["remove", "--rollback", &id])["status"],
        "rolled_back"
    );
    for (path, value) in before {
        assert_eq!(inventory(&f.root).get(&path), Some(&value));
    }
}

#[test]
fn removal_help_and_schema_export_digest_gating_without_forge_access() {
    let out = executable::command()
        .args(["remove", "--schema"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    for name in ["dry-run", "apply", "expect", "rollback"] {
        assert!(text.contains(name));
    }
    assert!(
        executable::command()
            .args(["remove", "--help"])
            .output()
            .unwrap()
            .status
            .success()
    );
}

#[cfg(feature = "test-fixtures")]
#[test]
fn removal_revalidates_owned_and_preserved_assets_after_lock_wait() {
    use std::{process::Stdio, time::Instant};
    for fault in ["owned content", "user hook", "permissions"] {
        #[cfg(not(unix))]
        if fault == "permissions" {
            continue;
        }
        let f = Fixture::new(true);
        let hook = PathBuf::from(git(
            &f.root,
            &[
                "rev-parse",
                "--path-format=absolute",
                "--git-path",
                "hooks/pre-push",
            ],
        ));
        fs::write(&hook, "user hook").unwrap();
        let preview = f.run(&["remove"]);
        let lock = AssetStore::lock(
            &f.private.join("assets"),
            std::slice::from_ref(&f.root),
            Duration::from_secs(1),
        )
        .unwrap();
        let ready = f.base.join("planned");
        let mut child = Command::new(env!("CARGO_BIN_EXE_specgit"))
            .current_dir(&f.root)
            .args([
                "remove",
                "--apply",
                "--expect",
                preview["evidence"]["preview_sha256"].as_str().unwrap(),
                "--json",
            ])
            .env("SPECGIT_FIXTURE_REMOVE_PLAN_READY", &ready)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        let plan_is_ready = || fs::read(&ready).is_ok_and(|contents| contents == b"planned");
        while !plan_is_ready() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        if !plan_is_ready() {
            let _ = child.kill();
            let out = child.wait_with_output().unwrap();
            panic!("removal never completed planning: {out:?}");
        }
        match fault {
            "owned content" => {
                fs::write(f.root.join("AGENTS.md"), "user edit during lock wait").unwrap()
            }
            "user hook" => fs::write(&hook, "later user hook").unwrap(),
            _ => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    fs::set_permissions(
                        f.root.join(".specgit.yaml"),
                        fs::Permissions::from_mode(0o640),
                    )
                    .unwrap();
                }
            }
        }
        let before = inventory(&f.base);
        drop(lock);
        let out = child.wait_with_output().unwrap();
        let result: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(
            result["diagnostics"][0]["code"], "concurrent_edit",
            "{fault}: {result}"
        );
        assert_eq!(inventory(&f.base), before);
        assert!(f.root.join(".specgit.yaml").exists());
    }
}

#[test]
fn changed_git_branch_invalidates_the_preview_even_with_identical_assets() {
    let f = Fixture::new(true);
    let preview = f.run(&["remove"]);
    git(&f.root, &["switch", "-c", "other"]);
    let before = inventory(&f.base);
    let rejected = f.apply(&preview);
    assert_eq!(
        rejected["diagnostics"][0]["code"], "concurrent_edit",
        "{rejected}"
    );
    assert_eq!(inventory(&f.base), before);
}

/// The real CLI writes init and project-agent assets through one shared
/// transaction store, so a refresh or a later setup leaves one journal that
/// proves assets on both sides. Removal must accept that shared, unchanged
/// proof instead of treating it as overlapping guidance.
#[cfg(feature = "test-fixtures")]
#[test]
fn removal_accepts_a_journal_shared_by_init_and_setup() {
    for order in [
        "init-setup",
        "init-setup-init",
        "setup-init",
        "init-setup-setup",
    ] {
        let f = delivery::Fixture::new("github");
        for step in order.split('-') {
            let out = if step == "init" {
                f.run(&["init", "--manual-observe"])
            } else {
                f.run(&["setup", "--agent", "codex", "--hook-purpose", "context"])
            };
            assert_eq!(out["exit"], 0, "{order} {step}: {out}");
        }
        // Removal never changes the Git index; the fixture tracks the declaration.
        git(&f.root, &["rm", "-q", "--cached", ".specgit.yaml"]);
        let skill = f.root.join(".agents/skills/specgit-native/SKILL.md");
        assert!(skill.exists(), "{order}");
        let base = f.root.parent().unwrap().to_owned();
        let before = inventory(&base);

        let preview = f.run(&["remove", "--dry-run"]);
        assert_eq!(preview["status"], "prepared", "{order}: {preview}");
        // The shared journal is rechecked once and left unchanged.
        let journals: Vec<_> = preview["evidence"]["assets"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|item| {
                // Windows reports backslash separators.
                item["path"].as_str().is_some_and(|path| {
                    let path = path.replace('\\', "/");
                    path.contains("assets/transactions/tx-") && path.ends_with("journal.json")
                })
            })
            .collect();
        assert!(!journals.is_empty(), "{order}: {preview}");
        assert!(
            journals.iter().all(|item| item["state"] == "preserved"),
            "{order}: {preview}"
        );
        assert_eq!(inventory(&base), before, "{order}: preview wrote");

        let digest = preview["evidence"]["preview_sha256"].as_str().unwrap();
        let applied = f.run(&["remove", "--apply", "--expect", digest]);
        assert_eq!(applied["status"], "removed", "{order}: {applied}");
        assert!(!skill.exists(), "{order}");
        assert!(!f.root.join(".specgit.yaml").exists(), "{order}");
        // The real guidance merge beside the shared proof still runs.
        if let Ok(agents) = fs::read_to_string(f.root.join("AGENTS.md")) {
            assert!(!agents.contains("specgit:v2:start"), "{order}: {agents}");
            assert!(
                !agents.contains("specgit:project:v2:start"),
                "{order}: {agents}"
            );
        }
        if let Ok(hooks) = fs::read_to_string(f.root.join(".codex/hooks.json")) {
            assert!(!hooks.contains("specgit"), "{order}: {hooks}");
        }

        let id = applied["evidence"]["transaction"]["transaction"]
            .as_str()
            .unwrap();
        let restored = f.run(&["remove", "--rollback", id]);
        assert_eq!(restored["status"], "rolled_back", "{order}: {restored}");
        let after = inventory(&base);
        for (path, value) in &before {
            assert_eq!(after.get(path), Some(value), "{order}: {}", path.display());
        }
    }
}

#[test]
fn whole_project_removal_combines_hooks_and_readonly_permissions() {
    let f = Fixture::new(true);
    f.claude_with_readonly_permissions();
    let settings = f.root.join(".claude/settings.json");
    let value: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
    assert!(
        !value["permissions"]["allow"].as_array().unwrap().is_empty(),
        "{value}"
    );
    assert!(value["hooks"]["SessionStart"].is_array(), "{value}");
    let receipt: Value =
        serde_json::from_slice(&fs::read(f.private.join("agent-assets/ownership.json")).unwrap())
            .unwrap();
    assert_eq!(receipt["version"], 5, "{receipt}");

    let before = inventory(&f.base);
    let preview = f.run(&["remove"]);
    assert_eq!(preview["status"], "prepared", "{preview}");
    assert_eq!(inventory(&f.base), before, "preview wrote");
    let applied = f.apply(&preview);
    assert_eq!(applied["status"], "removed", "{applied}");
    assert!(!settings.exists());
    assert!(!f.private.join("agent-assets/ownership.json").exists());
}
