//! Permission handling of managed project assets that Git may rewrite.
//!
//! Git records only the executable bit. A tracked asset that a checkout rewrites
//! with another mode but the same bytes must stay owned, while content changes,
//! executable-bit changes, untracked drift and private state remain exact.
#![cfg(all(unix, feature = "test-fixtures"))]
#[path = "support/executable.rs"]
mod executable;

use serde_json::Value;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
};

struct Project {
    _temp: tempfile::TempDir,
    root: PathBuf,
}

impl Project {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap().join("checkout");
        fs::create_dir(&root).unwrap();
        let project = Self { _temp: temp, root };
        project.git(&["init", "-b", "feature"]);
        project.commit("fixture", &["--allow-empty"]);
        project
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .current_dir(&self.root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().into()
    }

    fn commit(&self, message: &str, extra: &[&str]) {
        let mut args = vec![
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "commit",
            "-m",
            message,
        ];
        args.extend(extra);
        self.git(&args);
    }

    /// Run the CLI under an explicit umask so the recorded mode is deterministic.
    fn cli(&self, umask: &str, args: &[&str]) -> Value {
        let out = Command::new("sh")
            .arg("-c")
            .arg(format!("umask {umask}; exec \"$0\" \"$@\""))
            .arg(executable::binary())
            .current_dir(&self.root)
            .args(args)
            .arg("--json")
            .output()
            .unwrap();
        let value: Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|_| panic!("{args:?}: {}", String::from_utf8_lossy(&out.stderr)));
        assert_eq!(out.status.code(), value["exit"].as_i64().map(|n| n as i32));
        value
    }

    fn install(&self, umask: &str) -> Value {
        self.cli(
            umask,
            &[
                "setup",
                "--agent",
                "claude",
                "--agent",
                "codex",
                "--hook-purpose",
                "guard",
                "--hook-purpose",
                "context",
            ],
        )
    }

    fn mode(&self, relative: &str) -> u32 {
        fs::metadata(self.root.join(relative))
            .unwrap()
            .permissions()
            .mode()
            & 0o7777
    }

    fn set_mode(&self, relative: &str, mode: u32) {
        fs::set_permissions(self.root.join(relative), fs::Permissions::from_mode(mode)).unwrap();
    }

    /// Commit the files, then let Git rewrite them as a checkout would under `umask`.
    fn commit_and_rewrite(&self, files: &[&str], umask: &str) {
        let mut add = vec!["add", "--"];
        add.extend(files);
        self.git(&add);
        self.commit("assets", &[]);
        for file in files {
            fs::remove_file(self.root.join(file)).unwrap();
        }
        let status = Command::new("sh")
            .arg("-c")
            .arg(format!("umask {umask}; exec git checkout -- \"$@\""))
            .arg("sh")
            .args(files)
            .current_dir(&self.root)
            .status()
            .unwrap();
        assert!(status.success());
    }

    fn private(&self) -> PathBuf {
        PathBuf::from(self.git(&["rev-parse", "--absolute-git-dir"])).join("specgit-v2")
    }
}

fn diagnostics(report: &Value) -> String {
    report["diagnostics"].to_string()
}

fn journal_paths(directory: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            journal_paths(&path, found);
        } else if path.file_name().is_some_and(|name| name == "journal.json") {
            found.push(path);
        }
    }
}

/// Every `unix_mode` a transaction journal recorded as the result for `path`.
fn recorded_modes(private: &Path, path: &Path) -> Vec<u64> {
    let mut journals = Vec::new();
    journal_paths(private, &mut journals);
    journals
        .iter()
        .map(|journal| serde_json::from_slice::<Value>(&fs::read(journal).unwrap()).unwrap())
        .flat_map(|journal| journal["entries"].as_array().unwrap().clone())
        .filter(|entry| entry["path"] == path.to_string_lossy().as_ref())
        .filter_map(|entry| entry["after_permissions"]["unix_mode"].as_u64())
        .collect()
}

const COMMITTED: [&str; 2] = ["AGENTS.md", ".claude/settings.json"];

#[test]
fn new_committable_assets_follow_the_umask_and_the_journal_records_the_actual_mode() {
    let project = Project::new();
    let report = project.install("022");
    assert_eq!(report["exit"], 0, "{report}");
    let private = project.private();
    for relative in [
        "AGENTS.md",
        ".claude/settings.json",
        ".codex/hooks.json",
        ".agents/skills/specgit-native/SKILL.md",
    ] {
        let mode = project.mode(relative);
        assert_eq!(mode, 0o644, "{relative}");
        assert_eq!(
            recorded_modes(&private, &project.root.join(relative)).last(),
            Some(&u64::from(mode)),
            "{relative}"
        );
    }
    // Private state is never shared.
    let receipt = private.join("agent-assets/ownership.json");
    assert_eq!(
        fs::metadata(&receipt).unwrap().permissions().mode() & 0o7777,
        0o600
    );
    assert_eq!(recorded_modes(&private, &receipt).last(), Some(&0o600));
    let mut journals = Vec::new();
    journal_paths(&private, &mut journals);
    assert!(!journals.is_empty());
    for journal in journals {
        assert_eq!(
            fs::metadata(&journal).unwrap().permissions().mode() & 0o7777,
            0o600,
            "{}",
            journal.display()
        );
    }

    // A restrictive umask is honored too, and what is recorded stays the actual mode.
    let restrictive = Project::new();
    assert_eq!(restrictive.install("077")["exit"], 0);
    let mode = restrictive.mode("AGENTS.md");
    assert_eq!(mode, 0o600);
    assert_eq!(
        recorded_modes(&restrictive.private(), &restrictive.root.join("AGENTS.md")).last(),
        Some(&u64::from(mode))
    );
}

#[test]
fn tracked_assets_rewritten_by_git_keep_ownership() {
    let project = Project::new();
    // Assets recorded under an owner-only mode, as earlier versions created them.
    assert_eq!(project.install("077")["exit"], 0);
    assert_eq!(project.mode("AGENTS.md"), 0o600);
    assert_eq!(project.mode(".claude/settings.json"), 0o600);
    // Git checkout rewrites tracked files with the ordinary mode.
    project.commit_and_rewrite(&COMMITTED, "022");
    assert_eq!(project.mode("AGENTS.md"), 0o644);
    assert_eq!(project.mode(".claude/settings.json"), 0o644);

    let setup = project.install("022");
    assert_eq!(setup["exit"], 0, "{setup}");
    assert!(
        !diagnostics(&setup).contains("ownership_conflict"),
        "{setup}"
    );
    let doctor = project.cli("022", &["doctor", "--offline"]);
    assert!(
        !diagnostics(&doctor).contains("ownership_conflict"),
        "{doctor}"
    );
    // SpecGit never chmods what it did not write.
    assert_eq!(project.mode("AGENTS.md"), 0o644);
    let preview = project.cli("022", &["remove"]);
    assert_eq!(preview["status"], "prepared", "{preview}");
    let evidence = preview["evidence"]["preview_sha256"].as_str().unwrap();
    let applied = project.cli("022", &["remove", "--apply", "--expect", evidence]);
    assert_eq!(applied["status"], "removed", "{applied}");
    assert!(!project.root.join(".codex/hooks.json").exists());
}

#[test]
fn tracked_assets_still_conflict_on_content_or_executable_bit_changes() {
    for what in ["executable bit", "content", "readonly"] {
        let project = Project::new();
        assert_eq!(project.install("077")["exit"], 0);
        project.commit_and_rewrite(&COMMITTED, "022");
        match what {
            "executable bit" => project.set_mode(".claude/settings.json", 0o755),
            "readonly" => project.set_mode(".claude/settings.json", 0o444),
            _ => {
                // Mode drift alone is tolerated; a changed managed command is not.
                let path = project.root.join(".claude/settings.json");
                let text = fs::read_to_string(&path).unwrap();
                assert!(text.contains("specgit"), "{text}");
                fs::write(&path, text.replacen("specgit", "specgix", 1)).unwrap();
            }
        }
        let preview = project.cli("022", &["remove"]);
        assert_eq!(preview["exit"], 3, "{what}: {preview}");
        assert!(
            diagnostics(&preview).contains("ownership_conflict"),
            "{what}: {preview}"
        );
        if what == "readonly" {
            // Let the temporary directory be removed.
            project.set_mode(".claude/settings.json", 0o644);
        }
    }
}

#[test]
fn untracked_assets_and_private_state_stay_exact() {
    let project = Project::new();
    assert_eq!(project.install("077")["exit"], 0);
    // Only the committed files get the relaxed comparison; .codex/hooks.json is untracked.
    project.commit_and_rewrite(&COMMITTED, "022");
    project.set_mode(".codex/hooks.json", 0o644);
    let preview = project.cli("022", &["remove"]);
    assert_eq!(preview["exit"], 3, "{preview}");
    let text = diagnostics(&preview);
    assert!(text.contains("ownership_conflict"), "{preview}");
    assert!(text.contains("recorded unix_mode=0600"), "{preview}");
    assert!(text.contains("observed unix_mode=0644"), "{preview}");
    assert!(text.contains(".codex/hooks.json"), "{preview}");

    // Private state is exact whether or not anything is tracked.
    let project = Project::new();
    assert_eq!(project.install("077")["exit"], 0);
    project.commit_and_rewrite(&COMMITTED, "022");
    let receipt = project.private().join("agent-assets/ownership.json");
    fs::set_permissions(&receipt, fs::Permissions::from_mode(0o644)).unwrap();
    let preview = project.cli("022", &["remove"]);
    assert_eq!(preview["exit"], 3, "{preview}");
    assert!(
        diagnostics(&preview).contains("ownership_conflict"),
        "{preview}"
    );
}
