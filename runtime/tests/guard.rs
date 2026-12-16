#[path = "support/executable.rs"]
mod executable;
use serde_json::json;
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

#[tokio::test]
async fn guard_health_requires_receipt_and_live_executable_hooks() {
    let temp = fixture();
    let root = temp.path();
    let process = specgit::process::Process::default();
    assert!(
        specgit::guard::health_plan(&process, root)
            .await
            .unwrap()
            .is_none()
    );
    assert!(manage(root, "--install").status.success());
    let current = specgit::guard::health_plan(&process, root)
        .await
        .unwrap()
        .unwrap();
    assert!(current.assets().is_empty());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let hook = root.join(".git/hooks/pre-commit");
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(specgit::guard::health_plan(&process, root).await.is_err());
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    git(root, &["config", "core.hooksPath", ".alternate-hooks"]);
    assert!(specgit::guard::health_plan(&process, root).await.is_err());
}

#[tokio::test]
async fn guard_health_refresh_rechecks_the_hook_after_preview() {
    let temp = fixture();
    let root = temp.path().canonicalize().unwrap();
    let process = specgit::process::Process::default();
    assert!(manage(&root, "--install").status.success());
    let receipt_path = root.join(".git/specgit-v2/guard-hooks.json");
    let hook_path = root.join(".git/hooks/pre-commit");
    let mut receipt: serde_json::Value =
        serde_json::from_slice(&fs::read(&receipt_path).unwrap()).unwrap();
    let old = receipt["hooks"]["pre-commit"]["block"]
        .as_str()
        .unwrap()
        .to_owned();
    let legacy = old.replace(
        "# <<< specgit-v2:pre-commit:end <<<",
        "# legacy generated line\n# <<< specgit-v2:pre-commit:end <<<",
    );
    receipt["hooks"]["pre-commit"]["block"] = legacy.clone().into();
    fs::write(&receipt_path, serde_json::to_vec_pretty(&receipt).unwrap()).unwrap();
    fs::write(
        &hook_path,
        fs::read_to_string(&hook_path)
            .unwrap()
            .replace(&old, &legacy),
    )
    .unwrap();
    let declaration_path = root.join(".specgit.yaml");
    let declaration_before = specgit::assets::Snapshot::read(&declaration_path).unwrap();
    let mut preview = specgit::guard::health_plan(&process, &root)
        .await
        .unwrap()
        .unwrap();
    preview.depend_on_snapshot(&declaration_path, &declaration_before);
    assert!(!preview.assets().is_empty());
    let concurrent = format!("{}# user edit\n", fs::read_to_string(&hook_path).unwrap());
    fs::write(&hook_path, &concurrent).unwrap();
    assert!(preview.apply(&process).await.is_err());
    assert_eq!(fs::read_to_string(&hook_path).unwrap(), concurrent);
    let mut stale = specgit::guard::health_plan(&process, &root)
        .await
        .unwrap()
        .unwrap();
    stale.depend_on_snapshot(&declaration_path, &declaration_before);
    fs::write(
        &declaration_path,
        "version: 2\nremote: origin\ntarget: main\n# changed\n",
    )
    .unwrap();
    assert!(stale.apply(&process).await.is_err());
    fs::write(&declaration_path, declaration_before.bytes.unwrap()).unwrap();
    let fresh = specgit::guard::health_plan(&process, &root)
        .await
        .unwrap()
        .unwrap();
    fresh.apply(&process).await.unwrap();
    let refreshed = fs::read_to_string(&hook_path).unwrap();
    assert!(!refreshed.contains("# legacy generated line"));
    assert!(refreshed.ends_with("# user edit\n"));
}

#[tokio::test]
async fn guard_health_stops_shared_hook_refresh_for_a_sibling_consumer() {
    let temp = fixture();
    let root = temp.path().canonicalize().unwrap();
    let parent = tempfile::tempdir_in(root.parent().unwrap()).unwrap();
    let name = format!(
        "../{}/linked",
        parent.path().file_name().unwrap().to_str().unwrap()
    );
    git(&root, &["worktree", "add", "-b", "linked", &name]);
    let sibling = parent.path().join("linked");
    fs::write(
        sibling.join(".specgit.yaml"),
        "version: 2\nremote: origin\ntarget: main\n",
    )
    .unwrap();
    assert!(manage(&root, "--install").status.success());
    assert!(
        specgit::guard::health_plan(&specgit::process::Process::default(), &sibling)
            .await
            .unwrap()
            .is_none()
    );
    let receipt_path = root.join(".git/specgit-v2/guard-hooks.json");
    let hook_path = root.join(".git/hooks/pre-commit");
    let mut receipt: serde_json::Value =
        serde_json::from_slice(&fs::read(&receipt_path).unwrap()).unwrap();
    let old = receipt["hooks"]["pre-commit"]["block"]
        .as_str()
        .unwrap()
        .to_owned();
    let legacy = old.replace(
        "# <<< specgit-v2:pre-commit:end <<<",
        "# legacy generated line\n# <<< specgit-v2:pre-commit:end <<<",
    );
    receipt["hooks"]["pre-commit"]["block"] = legacy.clone().into();
    fs::write(&receipt_path, serde_json::to_vec_pretty(&receipt).unwrap()).unwrap();
    fs::write(
        &hook_path,
        fs::read_to_string(&hook_path)
            .unwrap()
            .replace(&old, &legacy),
    )
    .unwrap();
    assert!(
        specgit::guard::health_plan(&specgit::process::Process::default(), &root)
            .await
            .is_err()
    );
    assert!(
        fs::read_to_string(&hook_path)
            .unwrap()
            .contains("# legacy generated line")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn guard_health_preserves_a_repository_path_ending_in_newline() {
    let temp = fixture();
    let original = temp.path().canonicalize().unwrap();
    let renamed = original.with_file_name(format!(
        "{}-newline\n",
        original.file_name().unwrap().to_string_lossy()
    ));
    fs::rename(&original, &renamed).unwrap();
    let process = specgit::process::Process::default();
    assert!(
        specgit::guard::health_plan(&process, &renamed)
            .await
            .unwrap()
            .is_none()
    );
    let installed = manage(&renamed, "--install");
    assert!(installed.status.success(), "{installed:?}");
    let health = specgit::guard::health_plan(&process, &renamed)
        .await
        .unwrap()
        .unwrap();
    assert!(health.assets().is_empty());
    fs::rename(&renamed, &original).unwrap();
}

#[cfg(feature = "test-fixtures")]
#[tokio::test]
async fn guard_health_reports_crashed_transactions_before_declaring_current_or_absent() {
    for crash_point in ["before-write:0", "before-commit"] {
        let temp = fixture();
        let root = temp.path().canonicalize().unwrap();
        // Fault injection belongs to the fixture build, even when the public
        // entrypoint regressions target a separately installed production binary.
        let crashed = Command::new(env!("CARGO_BIN_EXE_specgit"))
            .current_dir(&root)
            .args(["guard", "--install"])
            .env("SPECGIT_FIXTURE_ASSET_CRASH", crash_point)
            .output()
            .unwrap();
        assert_eq!(crashed.status.code(), Some(99), "{crashed:?}");
        // Use the same Git-reported directory as guard's plan. On Windows,
        // canonicalize() may add a verbatim prefix that differs from Git's path.
        let process = specgit::process::Process::default();
        let private = specgit::config::worktree::private_root(&process, &root)
            .await
            .unwrap();
        let receipt = private.join("guard-hooks.json");
        let before = fs::read(&receipt).ok();
        let journal_root = private.join("assets/transactions");
        let id = fs::read_dir(&journal_root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .find(|name| name.starts_with("tx-"))
            .unwrap();
        let error = specgit::guard::health_plan(&process, &root)
            .await
            .err()
            .unwrap();
        assert_eq!(error.code, specgit::diagnostic::Code::RollbackConflict);
        assert!(error.message.contains(&id));
        assert_eq!(fs::read(&receipt).ok(), before);
        let hooks = specgit::config::worktree::hooks(&process, &root)
            .await
            .unwrap();
        let store = specgit::assets::AssetStore::lock(
            &private.join("assets"),
            &[hooks, private.clone()],
            std::time::Duration::from_secs(2),
        )
        .unwrap();
        store.rollback(&id).unwrap();
        assert!(
            specgit::guard::health_plan(&process, &root)
                .await
                .unwrap()
                .is_none()
        );
    }
}

#[tokio::test]
async fn guard_health_reports_orphan_markers_without_taking_ownership() {
    let temp = fixture();
    let root = temp.path().canonicalize().unwrap();
    assert!(manage(&root, "--install").status.success());
    let receipt = root.join(".git/specgit-v2/guard-hooks.json");
    let hook = root.join(".git/hooks/pre-commit");
    let before = fs::read(&hook).unwrap();
    fs::remove_file(receipt).unwrap();
    let error = specgit::guard::health_plan(&specgit::process::Process::default(), &root)
        .await
        .err()
        .unwrap();
    assert_eq!(error.code, specgit::diagnostic::Code::OwnershipConflict);
    assert_eq!(fs::read(&hook).unwrap(), before);
}

#[tokio::test]
async fn guard_health_reads_external_effective_hooks_without_writing() {
    let temp = fixture();
    let root = temp.path().canonicalize().unwrap();
    let external_dir = tempfile::tempdir().unwrap();
    let external = external_dir.path().canonicalize().unwrap();
    fs::write(
        external.join("pre-commit"),
        b"#!/bin/sh\n# >>> specgit-v2:pre-commit:start >>>\n",
    )
    .unwrap();
    git(
        &root,
        &["config", "core.hooksPath", external.to_str().unwrap()],
    );
    let before = fs::read(external.join("pre-commit")).unwrap();
    let error = specgit::guard::health_plan(&specgit::process::Process::default(), &root)
        .await
        .err()
        .unwrap();
    assert_eq!(error.code, specgit::diagnostic::Code::OwnershipConflict);
    assert_eq!(fs::read(external.join("pre-commit")).unwrap(), before);
}

fn git(root: &Path, args: &[&str]) {
    assert!(
        Command::new("git")
            .current_dir(root)
            .args(args)
            .output()
            .unwrap()
            .status
            .success()
    );
}

fn fixture() -> tempfile::TempDir {
    let temp = tempfile::tempdir().unwrap();
    git(temp.path(), &["init", "-b", "feature"]);
    git(temp.path(), &["config", "user.name", "Fixture"]);
    git(
        temp.path(),
        &["config", "user.email", "fixture@example.invalid"],
    );
    git(temp.path(), &["commit", "--allow-empty", "-m", "fixture"]);
    git(
        temp.path(),
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/owner/repo.git",
        ],
    );
    fs::write(
        temp.path().join(".specgit.yaml"),
        "version: 2\nremote: origin\ntarget: main\n",
    )
    .unwrap();
    temp
}

fn repository_root(root: &Path) -> String {
    let output = Command::new("git")
        .current_dir(root)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .unwrap();
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn ownership_receipt(root: &Path, claude: bool) -> serde_json::Value {
    let root = repository_root(root);
    let block =
        "<!-- specgit:project:v2:start -->\n## SpecGit 2\n\n<!-- specgit:project:v2:end -->";
    let mut skills = serde_json::Map::new();
    skills.insert(
        ".agents/skills/specgit-native/SKILL.md".into(),
        json!("hash"),
    );
    let mut instructions = serde_json::Map::new();
    instructions.insert(
        "generic".into(),
        json!({
            "root": &root,
            "skill_hash": "hash",
            "instructions": "AGENTS.md",
            "block": block,
            "created_instructions": false
        }),
    );
    if claude {
        skills.insert(
            ".claude/skills/specgit-native/SKILL.md".into(),
            json!("hash"),
        );
        instructions.insert(
            "claude".into(),
            json!({
                "root": &root,
                "skill_hash": "hash",
                "instructions": "CLAUDE.md",
                "block": block,
                "created_instructions": false
            }),
        );
    }
    json!({
        "version": 1,
        "owner": "specgit",
        "root": &root,
        "shared_root": &root,
        "agents": if claude { json!(["generic", "claude"]) } else { json!(["generic"]) },
        "skills": skills,
        "instructions": instructions,
        "hooks": {}
    })
}

fn checkpoint(root: &Path, branch: &str) {
    checkpoint_issues(root, branch, &[41]);
}

fn checkpoint_issues(root: &Path, branch: &str, issues: &[u64]) {
    let intents: Vec<_> = issues
        .iter()
        .map(|id| json!({"title":format!("feat: fixture {id}"),"body":"complete","labels":[],"issue":id,"write_started":true}))
        .collect();
    let output = Command::new("git")
        .current_dir(root)
        .args(["rev-parse", "--absolute-git-dir"])
        .output()
        .unwrap();
    let directory =
        Path::new(std::str::from_utf8(&output.stdout).unwrap().trim()).join("specgit-v2");
    fs::create_dir_all(&directory).unwrap();
    fs::write(
        directory.join("selection.json"),
        serde_json::to_vec(&json!({
            "version":2,
            "repository":{"provider":"github","host":"github.com","path":"owner/repo"},
            "project_id":7,
            "branch":branch,
            "target":"main",
            "issues":issues,
            "intents":intents,
            "request":null,
            "request_write_started":false,
            "request_intent":null
        }))
        .unwrap(),
    )
    .unwrap();
}

fn guard(root: &Path, stage: &str, input: &str) -> std::process::Output {
    let mut child = executable::command()
        .current_dir(root)
        .args(["guard", "--stage", stage])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

fn manage(root: &Path, action: &str) -> std::process::Output {
    executable::command()
        .current_dir(root)
        .arg("guard")
        .arg(action)
        .output()
        .unwrap()
}

#[cfg(unix)]
#[test]
fn install_makes_existing_hook_executable_and_blocks_commit() {
    use std::os::unix::fs::PermissionsExt;
    let temp = fixture();
    let hook = hook_path(temp.path(), "pre-commit");
    fs::write(&hook, "#!/bin/sh\n# user content\n").unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o644)).unwrap();
    let result = manage(temp.path(), "--install");
    assert!(result.status.success(), "{result:?}");
    assert_ne!(fs::metadata(&hook).unwrap().permissions().mode() & 0o111, 0);
    fs::write(temp.path().join("changed"), "change").unwrap();
    git(temp.path(), &["add", "changed"]);
    let result = hooked_git(temp.path(), &["commit", "-m", "unbound"]);
    assert!(!result.status.success(), "{result:?}");
    assert!(String::from_utf8_lossy(&result.stderr).contains("checkpoint"));
}

#[test]
fn install_validates_shebang_and_preserves_unsupported_hooks() {
    for shell in ["fish", "csh", "tcsh", "pwsh"] {
        let temp = fixture();
        let hook = hook_path(temp.path(), "pre-commit");
        let original = format!("#!/usr/bin/{shell}\n# user content\n");
        fs::write(&hook, &original).unwrap();
        let result = manage(temp.path(), "--install");
        assert!(!result.status.success(), "accepted {shell}: {result:?}");
        assert_eq!(fs::read_to_string(&hook).unwrap(), original);
        // The hook is the user's own: no guard owner exists yet, and the remedy
        // must not ask to rewrite the first line of the user's script.
        let report = format!(
            "{}{}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        assert!(report.contains("pre-commit hook"), "{shell}: {report}");
        assert!(!report.contains("owns the guard"), "{shell}: {report}");
        assert!(
            !report.contains("Restore the first line"),
            "{shell}: {report}"
        );
    }
    for shebang in [
        "#!/usr/bin/env -S bash -c",
        "#!/bin/bash -c",
        "#!/bin/sh -s",
        "#!/usr/bin/env -S bash \"-c\" \":\"",
        "#!/bin/bash '-c' ':'",
        "#!/usr/bin/env -S bash -cfoo",
        "#!/usr/bin/env -S bash -ec",
        "#!/usr/bin/env -S bash -sfoo",
        "#!/usr/bin/env -S bash -- -cfoo",
        "#!/usr/bin/env -S bash -",
        "#!/bin/bash \"\\\\-c\"",
        "#!/bin/sh /path/script",
        "#!/usr/bin/env -S bash /path/script",
        "#!/bin/sh -- /path/script",
        "#!/bin/sh -n",
        "#!/bin/sh -D",
        "#!/bin/sh -t",
        "#!/bin/sh --help",
        "#!/bin/sh --version",
        "#!/bin/sh --rcfile /tmp/rc",
        "#!/bin/sh -o pipefail",
        "#!/bin/sh -O extglob",
        "#!/bin/sh -euo pipefail",
    ] {
        let temp = fixture();
        let hook = hook_path(temp.path(), "pre-commit");
        let original = format!("{shebang}\n# user content\n");
        fs::write(&hook, &original).unwrap();
        let result = manage(temp.path(), "--install");
        assert!(!result.status.success(), "accepted {shebang}: {result:?}");
        assert_eq!(fs::read_to_string(&hook).unwrap(), original);
    }
    for shebang in [
        "#!/usr/bin/env -S bash",
        "#!/usr/bin/env -S bash -eu",
        "#!/usr/bin/env bash",
        "#!/bin/bash -e",
        "#!/bin/sh",
        "#!/usr/bin/env -S sh -eu",
    ] {
        let temp = fixture();
        let hook = hook_path(temp.path(), "pre-commit");
        let original = format!("{shebang}\n# user content\n");
        fs::write(&hook, &original).unwrap();
        let result = manage(temp.path(), "--install");
        assert!(result.status.success(), "rejected {shebang}: {result:?}");
        assert!(
            fs::read_to_string(&hook)
                .unwrap()
                .starts_with(&format!("{shebang}\n# >>>"))
        );
    }
}

#[test]
fn refresh_rejects_a_recorded_hook_with_an_inline_shebang() {
    let temp = fixture();
    let hook = hook_path(temp.path(), "pre-commit");
    assert!(manage(temp.path(), "--install").status.success());
    let installed = fs::read_to_string(&hook).unwrap();
    let changed = installed.replacen("#!/bin/sh", "#!/bin/bash -c", 1);
    fs::write(&hook, &changed).unwrap();
    let result = manage(temp.path(), "--install");
    assert!(!result.status.success());
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("inline shell command"),
        "{result:?}"
    );
    assert_eq!(fs::read_to_string(&hook).unwrap(), changed);
}

#[test]
fn install_terminates_shebang_without_newline() {
    let temp = fixture();
    let hook = hook_path(temp.path(), "pre-commit");
    fs::write(&hook, "#!/bin/sh").unwrap();
    assert!(manage(temp.path(), "--install").status.success());
    assert!(
        fs::read_to_string(hook)
            .unwrap()
            .starts_with("#!/bin/sh\n# >>>")
    );
}

#[tokio::test]
async fn install_rejects_project_local_executable() {
    let temp = fixture();
    let local = temp.path().join(if cfg!(windows) {
        "specgit.exe"
    } else {
        "specgit"
    });
    fs::copy(executable::binary(), &local).unwrap();
    let result = specgit::guard::install_with_executable(
        &specgit::process::Process::default(),
        temp.path(),
        false,
        &local,
    )
    .await;
    let error = result.expect_err("a project-local executable must be rejected");
    assert!(
        error.message.contains("outside"),
        "unexpected diagnostic: {error}"
    );
    assert!(!hook_path(temp.path(), "pre-commit").exists());
}

// Regression for #1000 through the real entry: an orphan registry entry that
// lost its `gitdir` marker, or a stray file, must not block hook installation.
#[test]
fn install_ignores_orphan_worktree_registry_entries() {
    let temp = fixture();
    let registry = temp.path().join(".git/worktrees");
    let orphan = registry.join("gone/specgit-v2");
    fs::create_dir_all(&orphan).unwrap();
    fs::write(orphan.join("selection.json"), b"{}\n").unwrap();
    fs::write(registry.join(".DS_Store"), b"").unwrap();
    let result = manage(temp.path(), "--install");
    assert!(result.status.success(), "{result:?}");
    assert!(hook_path(temp.path(), "pre-commit").exists());
    assert!(orphan.join("selection.json").is_file());
}

#[cfg(unix)]
#[test]
fn pre_push_stdin_read_error_fails_closed_but_eof_succeeds() {
    let temp = fixture();
    assert!(guard(temp.path(), "pre-push", "").status.success());
    let input = fs::File::open(temp.path()).unwrap();
    let result = executable::command()
        .current_dir(temp.path())
        .args(["guard", "--stage", "pre-push"])
        .stdin(Stdio::from(input))
        .output()
        .unwrap();
    assert!(!result.status.success(), "{result:?}");
    assert!(manage(temp.path(), "--install").status.success());
    let input = fs::File::open(temp.path()).unwrap();
    let result = Command::new(hook_path(temp.path(), "pre-push"))
        .current_dir(temp.path())
        .stdin(Stdio::from(input))
        .output()
        .unwrap();
    assert!(!result.status.success(), "{result:?}");
}

#[test]
fn pre_commit_requires_a_checkpoint_only_when_tracked_changes_are_staged() {
    let temp = fixture();
    assert!(guard(temp.path(), "pre-commit", "").status.success());
    fs::write(temp.path().join("source.rs"), "change").unwrap();
    git(temp.path(), &["add", "source.rs"]);
    let denied = guard(temp.path(), "pre-commit", "");
    assert_eq!(denied.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&denied.stderr).contains("No Issue checkpoint"));
    checkpoint(temp.path(), "feature");
    assert!(guard(temp.path(), "pre-commit", "").status.success());
}

#[test]
fn pre_commit_rejects_generated_assets_and_allows_untracking() {
    let temp = fixture();
    checkpoint(temp.path(), "feature");

    // The declaration stays protected even without a managed exclude block.
    git(temp.path(), &["add", "-f", ".specgit.yaml"]);
    let denied = guard(temp.path(), "pre-commit", "");
    assert_eq!(denied.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&denied.stderr).contains(".specgit.yaml"),
        "{denied:?}"
    );
    git(temp.path(), &["reset", "-q"]);

    // A recorded generated Skill stays protected without any block, and a
    // missing worktree copy does not remove that protection from the index.
    fs::create_dir_all(temp.path().join(".git/specgit-v2/agent-assets")).unwrap();
    fs::write(
        temp.path()
            .join(".git/specgit-v2/agent-assets/ownership.json"),
        serde_json::to_vec(&ownership_receipt(temp.path(), false)).unwrap(),
    )
    .unwrap();
    fs::create_dir_all(temp.path().join(".agents/skills/specgit-native")).unwrap();
    fs::write(
        temp.path().join(".agents/skills/specgit-native/SKILL.md"),
        "generated",
    )
    .unwrap();
    git(
        temp.path(),
        &["add", "-f", ".agents/skills/specgit-native/SKILL.md"],
    );
    fs::remove_file(temp.path().join(".agents/skills/specgit-native/SKILL.md")).unwrap();
    let denied = guard(temp.path(), "pre-commit", "");
    assert_eq!(denied.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&denied.stderr).contains("SKILL.md"),
        "{denied:?}"
    );
    git(temp.path(), &["reset", "-q"]);
    fs::write(
        temp.path().join(".agents/skills/specgit-native/SKILL.md"),
        "generated",
    )
    .unwrap();

    // The block alone is evidence; remove the receipt so the block is the source.
    fs::remove_file(
        temp.path()
            .join(".git/specgit-v2/agent-assets/ownership.json"),
    )
    .unwrap();
    let exclude = temp.path().join(".git/info/exclude");
    fs::create_dir_all(exclude.parent().unwrap()).unwrap();
    // A block that omits the declaration must not weaken its protection.
    fs::write(
        &exclude,
        "# specgit:local:v2:start\n/.agents/skills/specgit-native/SKILL.md\n# specgit:local:v2:end\n",
    )
    .unwrap();

    // Force-add is rejected even though the exclude rule hides the file.
    git(temp.path(), &["add", "-f", ".specgit.yaml"]);
    let denied = guard(temp.path(), "pre-commit", "");
    assert_eq!(denied.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&denied.stderr);
    assert!(stderr.contains("must stay untracked"), "{stderr}");
    assert!(stderr.contains("git rm --cached"), "{stderr}");
    git(temp.path(), &["reset", "-q"]);

    // A generated Skill stays protected even when its file is force-added.
    git(
        temp.path(),
        &["add", "-f", ".agents/skills/specgit-native/SKILL.md"],
    );
    assert_eq!(guard(temp.path(), "pre-commit", "").status.code(), Some(1));
    git(temp.path(), &["reset", "-q"]);

    // A legacy tracked copy cannot be modified either.
    git(temp.path(), &["add", "-f", ".specgit.yaml"]);
    git(temp.path(), &["commit", "--no-verify", "-m", "legacy"]);
    fs::write(
        temp.path().join(".specgit.yaml"),
        "version: 2\nremote: origin\ntarget: main\nlanguage: en\n",
    )
    .unwrap();
    git(temp.path(), &["add", ".specgit.yaml"]);
    let denied = guard(temp.path(), "pre-commit", "");
    assert_eq!(denied.status.code(), Some(1));

    // Untracking the generated file is the recovery path.
    git(temp.path(), &["rm", "--cached", "-q", ".specgit.yaml"]);
    assert!(
        guard(temp.path(), "pre-commit", "").status.success(),
        "{}",
        String::from_utf8_lossy(&denied.stderr)
    );

    // Ordinary files still commit.
    git(temp.path(), &["reset", "-q"]);
    fs::write(temp.path().join("source.rs"), "change").unwrap();
    git(temp.path(), &["add", "source.rs"]);
    assert!(guard(temp.path(), "pre-commit", "").status.success());
}

#[test]
fn legacy_whole_file_exclusions_do_not_protect_guidance() {
    let temp = fixture();
    checkpoint(temp.path(), "feature");
    let exclude = temp.path().join(".git/info/exclude");
    fs::create_dir_all(exclude.parent().unwrap()).unwrap();
    fs::write(
        &exclude,
        "# specgit:local:v2:start\n/AGENTS.md\n/CLAUDE.md\n/.specgit.yaml\n# specgit:local:v2:end\n",
    )
    .unwrap();
    for name in ["AGENTS.md", "CLAUDE.md"] {
        fs::write(temp.path().join(name), "manual guidance").unwrap();
        git(temp.path(), &["add", "-f", name]);
    }
    assert!(guard(temp.path(), "pre-commit", "").status.success());
}

#[test]
fn manual_skill_at_a_generated_path_is_not_protected() {
    let temp = fixture();
    checkpoint(temp.path(), "feature");
    fs::create_dir_all(temp.path().join(".claude/skills/specgit-native")).unwrap();
    fs::write(
        temp.path().join(".claude/skills/specgit-native/SKILL.md"),
        "manual",
    )
    .unwrap();
    git(
        temp.path(),
        &["add", ".claude/skills/specgit-native/SKILL.md"],
    );
    assert!(guard(temp.path(), "pre-commit", "").status.success());
}

#[test]
fn damaged_ownership_receipt_fails_closed() {
    let temp = fixture();
    checkpoint(temp.path(), "feature");
    fs::create_dir_all(temp.path().join(".git/specgit-v2/agent-assets")).unwrap();
    let receipt = temp
        .path()
        .join(".git/specgit-v2/agent-assets/ownership.json");
    fs::write(temp.path().join("source.rs"), "change").unwrap();
    git(temp.path(), &["add", "source.rs"]);

    let valid = ownership_receipt(temp.path(), false);
    fs::write(&receipt, serde_json::to_vec(&valid).unwrap()).unwrap();
    assert!(guard(temp.path(), "pre-commit", "").status.success());

    let claude = ownership_receipt(temp.path(), true);
    fs::write(&receipt, serde_json::to_vec(&claude).unwrap()).unwrap();
    assert!(guard(temp.path(), "pre-commit", "").status.success());

    let mut empty = valid.clone();
    empty["skills"] = json!({});
    let mut unknown = valid.clone();
    unknown["skills"][".agents/skills/unknown/SKILL.md"] = json!("hash");
    let mut missing_claude = claude;
    missing_claude["skills"]
        .as_object_mut()
        .unwrap()
        .remove(".claude/skills/specgit-native/SKILL.md");
    for damaged in [empty, unknown, missing_claude] {
        fs::write(&receipt, serde_json::to_vec(&damaged).unwrap()).unwrap();
        let denied = guard(temp.path(), "pre-commit", "");
        assert_eq!(denied.status.code(), Some(3), "{denied:?}");
        assert!(
            String::from_utf8_lossy(&denied.stderr).contains("ownership receipt"),
            "{denied:?}"
        );
    }

    // Top-level duplicate keys are rejected by the bounded decoder.
    let mut duplicate = serde_json::to_string(&valid).unwrap();
    duplicate.pop();
    duplicate.push_str(r#","skills":{".agents/skills/specgit-native/SKILL.md":"hash"}}"#);
    fs::write(&receipt, duplicate).unwrap();
    let denied = guard(temp.path(), "pre-commit", "");
    assert_eq!(denied.status.code(), Some(3), "{denied:?}");
    assert!(
        String::from_utf8_lossy(&denied.stderr).contains("ownership receipt"),
        "{denied:?}"
    );

    fs::remove_file(&receipt).unwrap();
    assert!(guard(temp.path(), "pre-commit", "").status.success());
}

#[cfg(unix)]
#[test]
fn broken_ownership_receipt_link_fails_closed() {
    use std::os::unix::fs::symlink;
    let temp = fixture();
    checkpoint(temp.path(), "feature");
    fs::create_dir_all(temp.path().join(".git/specgit-v2/agent-assets")).unwrap();
    let receipt = temp
        .path()
        .join(".git/specgit-v2/agent-assets/ownership.json");
    symlink("missing", &receipt).unwrap();
    fs::write(temp.path().join("source.rs"), "change").unwrap();
    git(temp.path(), &["add", "source.rs"]);
    let denied = guard(temp.path(), "pre-commit", "");
    assert_eq!(denied.status.code(), Some(3), "{denied:?}");
    assert!(
        String::from_utf8_lossy(&denied.stderr).contains("ownership receipt"),
        "{denied:?}"
    );
}

#[test]
fn damaged_exclusion_block_fails_closed() {
    let temp = fixture();
    checkpoint(temp.path(), "feature");
    let exclude = temp.path().join(".git/info/exclude");
    fs::create_dir_all(exclude.parent().unwrap()).unwrap();
    fs::write(temp.path().join("source.rs"), "change").unwrap();
    git(temp.path(), &["add", "source.rs"]);
    for damaged in [
        &b"# specgit:local:v2:start\n/.specgit.yaml\n"[..],
        &b"# specgit:local:v2:start\r/.specgit.yaml\n# specgit:local:v2:end\n"[..],
        &b"# specgit:local:v2:start\n/.agents/skills/specgit-native/SKILL.md\xff\n# specgit:local:v2:end\n"[..],
        &b"# specgit:local:v2:start\n/unexpected\n# specgit:local:v2:end\n"[..],
    ] {
        fs::write(&exclude, damaged).unwrap();
        let denied = guard(temp.path(), "pre-commit", "");
        assert_eq!(denied.status.code(), Some(3), "{denied:?}");
        assert!(
            String::from_utf8_lossy(&denied.stderr).contains("local exclusion block"),
            "{denied:?}"
        );
    }
    fs::write(
        &exclude,
        b"# specgit:local:v2:start\r\n/.specgit.yaml\r\n# specgit:local:v2:end\r\n",
    )
    .unwrap();
    assert!(guard(temp.path(), "pre-commit", "").status.success());
}

#[test]
fn non_utf8_exclude_user_rules_do_not_block_ordinary_commits() {
    let temp = fixture();
    checkpoint(temp.path(), "feature");
    let exclude = temp.path().join(".git/info/exclude");
    fs::create_dir_all(exclude.parent().unwrap()).unwrap();
    fs::write(
        &exclude,
        b"/cache-\xff\n# specgit:local:v2:start\n/.specgit.yaml\n# specgit:local:v2:end\n",
    )
    .unwrap();
    fs::write(temp.path().join("source.rs"), "change").unwrap();
    git(temp.path(), &["add", "source.rs"]);
    assert!(guard(temp.path(), "pre-commit", "").status.success());
}

#[cfg(target_os = "linux")]
#[test]
fn non_utf8_ordinary_paths_do_not_fail_the_generated_asset_check() {
    use std::os::unix::ffi::OsStrExt;
    let temp = fixture();
    checkpoint(temp.path(), "feature");
    let name = std::ffi::OsStr::from_bytes(b"ordinary-\xff.txt");
    fs::write(temp.path().join(name), "change").unwrap();
    let staged = Command::new("git")
        .current_dir(temp.path())
        .arg("add")
        .arg(name)
        .output()
        .unwrap();
    assert!(staged.status.success());
    assert!(guard(temp.path(), "pre-commit", "").status.success());
}

fn head(root: &Path) -> String {
    let output = Command::new("git")
        .current_dir(root)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Mark the fixture base as already published, then add one bound commit.
fn published_base_with_bound_commit(root: &Path) -> String {
    git(root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    git(
        root,
        &[
            "commit",
            "--no-verify",
            "--allow-empty",
            "-m",
            "bound",
            "--trailer",
            "Issue: #41",
        ],
    );
    head(root)
}

#[test]
fn pre_push_rejects_a_checkpoint_recorded_on_its_target() {
    let temp = fixture();
    git(temp.path(), &["switch", "-c", "main"]);
    checkpoint(temp.path(), "main");
    let oid = &published_base_with_bound_commit(temp.path());
    let zero = "0000000000000000000000000000000000000000";
    let result = guard(
        temp.path(),
        "pre-push",
        &format!("refs/heads/main {oid} refs/heads/main {zero}\n"),
    );
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(!result.status.success(), "{stderr}");
    assert!(stderr.contains("target"), "{stderr}");
}

#[test]
fn pre_push_checks_each_branch_but_allows_deletions_and_tags() {
    let temp = fixture();
    checkpoint(temp.path(), "feature");
    let oid = &published_base_with_bound_commit(temp.path());
    let zero = "0000000000000000000000000000000000000000";
    assert!(
        guard(
            temp.path(),
            "pre-push",
            &format!("refs/heads/feature {oid} refs/heads/feature {zero}\n")
        )
        .status
        .success()
    );
    let denied = guard(
        temp.path(),
        "pre-push",
        &format!(
            "refs/heads/feature {oid} refs/heads/feature {zero}\nrefs/heads/other {oid} refs/heads/other {zero}\n"
        ),
    );
    assert_eq!(denied.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&denied.stderr).contains("refs/heads/other"));
    assert!(
        guard(
            temp.path(),
            "pre-push",
            &format!(
                "(delete) {zero} refs/heads/old {oid}\nrefs/tags/v1 {oid} refs/tags/v1 {zero}\n"
            )
        )
        .status
        .success()
    );
}

#[test]
fn pre_push_requires_new_commits_to_name_a_selected_issue() {
    let temp = fixture();
    let root = temp.path();
    checkpoint(root, "feature");
    let base = published_base_with_bound_commit(root);
    let zero = "0000000000000000000000000000000000000000";
    let push = |oid: &str| {
        guard(
            root,
            "pre-push",
            &format!("refs/heads/feature {oid} refs/heads/feature {zero}\n"),
        )
    };
    assert!(push(&base).status.success());

    // Trailer keys are case-insensitive and one selected Issue is enough.
    git(
        root,
        &[
            "commit",
            "--no-verify",
            "--allow-empty",
            "-m",
            "lower",
            "--trailer",
            "issue: #99",
            "--trailer",
            "issue: #41",
        ],
    );
    assert!(push(&head(root)).status.success());

    git(
        root,
        &["commit", "--no-verify", "--allow-empty", "-m", "unbound"],
    );
    let unbound = head(root);
    let denied = push(&unbound);
    assert_eq!(denied.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&denied.stderr);
    assert!(stderr.contains(&unbound[..12]), "{stderr}");
    assert!(stderr.contains("Issue: #N"), "{stderr}");
    assert!(stderr.contains("#41"), "{stderr}");

    git(root, &["reset", "-q", "--hard", &base]);
    git(
        root,
        &[
            "commit",
            "--no-verify",
            "--allow-empty",
            "-m",
            "other",
            "--trailer",
            "Issue: #99",
        ],
    );
    let foreign = head(root);
    let denied = push(&foreign);
    assert_eq!(denied.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&denied.stderr).contains(&foreign[..12]));

    // A merge commit carries no authored change of its own and is exempt; the
    // merged side's new commits still need their own binding.
    git(root, &["reset", "-q", "--hard", &base]);
    git(root, &["checkout", "-q", "-b", "side"]);
    git(
        root,
        &[
            "commit",
            "--no-verify",
            "--allow-empty",
            "-m",
            "side",
            "--trailer",
            "Issue: #41",
        ],
    );
    git(root, &["checkout", "-q", "feature"]);
    git(
        root,
        &[
            "commit",
            "--no-verify",
            "--allow-empty",
            "-m",
            "main line",
            "--trailer",
            "Issue: #41",
        ],
    );
    git(
        root,
        &[
            "merge",
            "--no-ff",
            "--no-verify",
            "-q",
            "-m",
            "merge side",
            "side",
        ],
    );
    assert!(push(&head(root)).status.success());
}

#[cfg(unix)]
#[test]
fn installed_guard_rejects_a_real_push_of_unbound_commits() {
    let temp = fixture();
    let root = temp.path().canonicalize().unwrap();
    let remote = tempfile::tempdir().unwrap();
    git(remote.path(), &["init", "--bare", "-q"]);
    git(
        &root,
        &["remote", "add", "local", remote.path().to_str().unwrap()],
    );
    // Seed the remote before hooks exist, so every hook invocation below is real.
    let seed = hooked_git(&root, &["push", "-q", "local", "feature:main"]);
    assert!(seed.status.success(), "{seed:?}");
    git(&root, &["fetch", "-q", "local"]);
    assert!(manage(&root, "--install").status.success());

    let index = root.join("guard-index");
    fs::copy(root.join(".git/index"), &index).unwrap();
    let git_dir = root.join(".git");
    let environment = [
        ("GIT_DIR", git_dir.as_path()),
        ("GIT_WORK_TREE", root.as_path()),
        ("GIT_INDEX_FILE", index.as_path()),
    ];
    fs::write(root.join("source.rs"), "change").unwrap();
    let add = hooked_git_env(&root, &environment, &["add", "source.rs"]);
    assert!(add.status.success(), "{add:?}");
    let denied = hooked_git_env(&root, &environment, &["commit", "-q", "-m", "change"]);
    assert!(!denied.status.success());
    assert!(
        String::from_utf8_lossy(&denied.stderr).contains("No Issue checkpoint"),
        "{denied:?}"
    );
    checkpoint(&root, "feature");
    let commit = hooked_git_env(&root, &environment, &["commit", "-q", "-m", "change"]);
    assert!(
        commit.status.success(),
        "{}",
        String::from_utf8_lossy(&commit.stderr)
    );
    let push = hooked_git_env(&root, &environment, &["push", "-q", "local", "feature"]);
    assert!(!push.status.success());
    assert!(String::from_utf8_lossy(&push.stderr).contains("Issue: #N"));
    let amended = hooked_git_env(
        &root,
        &environment,
        &[
            "commit",
            "-q",
            "--amend",
            "--no-edit",
            "--trailer",
            "Issue: #41",
        ],
    );
    assert!(
        amended.status.success(),
        "{}",
        String::from_utf8_lossy(&amended.stderr)
    );
    let push = hooked_git_env(&root, &environment, &["push", "-q", "local", "feature"]);
    assert!(
        push.status.success(),
        "{}",
        String::from_utf8_lossy(&push.stderr)
    );
    let renamed = hooked_git_env(
        &root,
        &environment,
        &["push", "-q", "local", "feature:main"],
    );
    assert!(!renamed.status.success());
    assert!(
        String::from_utf8_lossy(&renamed.stderr).contains("refs/heads/main"),
        "{}",
        String::from_utf8_lossy(&renamed.stderr)
    );
}

/// A delivery that combines branches keeps each commit's own `Issue: #N`
/// trailer. The guard must name the unselected Issues and the additive
/// selection that fixes it, instead of telling the Agent to rewrite trailers.
#[cfg(unix)]
#[test]
fn installed_guard_names_unselected_trailer_issues_and_accepts_them_once_selected() {
    let temp = fixture();
    let root = temp.path().canonicalize().unwrap();
    let remote = tempfile::tempdir().unwrap();
    git(remote.path(), &["init", "--bare", "-q"]);
    git(
        &root,
        &["remote", "add", "local", remote.path().to_str().unwrap()],
    );
    let seed = hooked_git(&root, &["push", "-q", "local", "feature:main"]);
    assert!(seed.status.success(), "{seed:?}");
    git(&root, &["fetch", "-q", "local"]);
    assert!(manage(&root, "--install").status.success());
    checkpoint(&root, "feature");

    let commit = |name: &str, trailer: Option<&str>| {
        fs::write(root.join(name), name).unwrap();
        assert!(hooked_git(&root, &["add", name]).status.success());
        let mut args = vec!["commit", "-q", "-m", name];
        if let Some(trailer) = trailer {
            args.extend(["--trailer", trailer]);
        }
        let output = hooked_git(&root, &args);
        assert!(output.status.success(), "{output:?}");
    };
    commit("selected.rs", Some("Issue: #41"));
    // One selected ID among several keeps a commit bound.
    commit("mixed.rs", Some("Issue: #99, #41"));
    commit("combined-a.rs", Some("Issue: #43"));
    commit("combined-b.rs", Some("Issue: #42"));

    let push = hooked_git(&root, &["push", "-q", "local", "feature"]);
    assert!(!push.status.success());
    let stderr = String::from_utf8_lossy(&push.stderr);
    assert!(
        stderr.contains("2 new commit(s) on refs/heads/feature name only Issues outside this branch's checkpoint (#42, #43; selected: #41)"),
        "{stderr}"
    );
    assert!(stderr.contains("`specgit issue 42 43`"), "{stderr}");
    assert!(stderr.contains("keep their trailers"), "{stderr}");
    assert!(stderr.contains("correct a mistyped trailer"), "{stderr}");
    assert!(!stderr.contains("lack an `Issue: #N` trailer"), "{stderr}");

    // A commit without any trailer still gets the amend guidance, next to the
    // selection guidance for the foreign trailers.
    commit("unbound.rs", None);
    let push = hooked_git(&root, &["push", "-q", "local", "feature"]);
    assert!(!push.status.success());
    let stderr = String::from_utf8_lossy(&push.stderr);
    assert!(stderr.contains("`specgit issue 42 43`"), "{stderr}");
    assert!(
        stderr.contains("1 new commit(s) on refs/heads/feature lack an `Issue: #N` trailer"),
        "{stderr}"
    );
    assert!(stderr.contains("--amend --no-edit --trailer"), "{stderr}");
    let amended = hooked_git(
        &root,
        &[
            "commit",
            "-q",
            "--amend",
            "--no-edit",
            "--trailer",
            "Issue: #41",
        ],
    );
    assert!(amended.status.success(), "{amended:?}");

    // Selecting the named Issues on the same branch is what lets the push through.
    checkpoint_issues(&root, "feature", &[41, 42, 43]);
    let push = hooked_git(&root, &["push", "-q", "local", "feature"]);
    assert!(
        push.status.success(),
        "{}",
        String::from_utf8_lossy(&push.stderr)
    );
}

#[test]
fn pre_push_rejects_malformed_and_unmatched_mirror_refs() {
    let temp = fixture();
    checkpoint(temp.path(), "feature");
    assert_eq!(
        guard(temp.path(), "pre-push", "malformed\n").status.code(),
        Some(2)
    );
    let oid = "1111111111111111111111111111111111111111";
    let zero = "0000000000000000000000000000000000000000";
    let denied = guard(
        temp.path(),
        "pre-push",
        &format!("refs/remotes/origin/x {oid} refs/heads/x {zero}\n"),
    );
    assert_eq!(denied.status.code(), Some(1));
}

#[test]
fn pre_push_rejects_updating_a_remote_branch_other_than_the_checkpoint() {
    let temp = fixture();
    checkpoint(temp.path(), "feature");
    let oid = "1111111111111111111111111111111111111111";
    let zero = "0000000000000000000000000000000000000000";
    let result = guard(
        temp.path(),
        "pre-push",
        &format!("refs/heads/feature {oid} refs/heads/main {zero}\n"),
    );
    assert_eq!(result.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&result.stderr).contains("refs/heads/main"),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn install_refresh_and_uninstall_preserve_native_and_custom_shell_hooks() {
    for custom in [false, true] {
        let temp = fixture();
        let hooks = if custom {
            git(temp.path(), &["config", "core.hooksPath", ".custom-hooks"]);
            temp.path().join(".custom-hooks")
        } else {
            let output = Command::new("git")
                .current_dir(temp.path())
                .args(["rev-parse", "--path-format=absolute", "--git-path", "hooks"])
                .output()
                .unwrap();
            Path::new(std::str::from_utf8(&output.stdout).unwrap().trim()).to_owned()
        };
        fs::create_dir_all(&hooks).unwrap();
        let original = "#!/bin/sh\necho user-pre-push\n";
        fs::write(hooks.join("pre-push"), original).unwrap();
        assert!(manage(temp.path(), "--install").status.success());
        let installed = fs::read_to_string(hooks.join("pre-push")).unwrap();
        assert!(installed.find(" guard --stage").unwrap() < installed.find("echo user").unwrap());
        let first = installed.clone();
        assert!(manage(temp.path(), "--install").status.success());
        assert_eq!(fs::read_to_string(hooks.join("pre-push")).unwrap(), first);
        assert!(manage(temp.path(), "--uninstall").status.success());
        assert_eq!(
            fs::read_to_string(hooks.join("pre-push")).unwrap(),
            original
        );
        assert!(!hooks.join("pre-commit").exists());
    }
}

#[test]
fn install_uses_husky_user_scripts_and_rejects_non_shell_hooks() {
    let temp = fixture();
    git(temp.path(), &["config", "core.hooksPath", ".husky/_"]);
    fs::create_dir_all(temp.path().join(".husky/_")).unwrap();
    fs::write(
        temp.path().join(".husky/pre-commit"),
        "#!/bin/sh\necho husky\n",
    )
    .unwrap();
    assert!(manage(temp.path(), "--install").status.success());
    assert!(
        fs::read_to_string(temp.path().join(".husky/pre-commit"))
            .unwrap()
            .contains(" guard --stage pre-commit")
    );
    assert!(!temp.path().join(".husky/_/pre-commit").exists());
    assert!(manage(temp.path(), "--uninstall").status.success());

    git(temp.path(), &["config", "core.hooksPath", ".python-hooks"]);
    fs::create_dir_all(temp.path().join(".python-hooks")).unwrap();
    fs::write(
        temp.path().join(".python-hooks/pre-commit"),
        "#!/usr/bin/env python3\nprint('keep')\n",
    )
    .unwrap();
    let denied = manage(temp.path(), "--install");
    assert_eq!(denied.status.code(), Some(1));
    assert_eq!(
        fs::read_to_string(temp.path().join(".python-hooks/pre-commit")).unwrap(),
        "#!/usr/bin/env python3\nprint('keep')\n"
    );
    assert!(!temp.path().join(".python-hooks/pre-push").exists());
}

#[test]
fn deletion_only_requires_a_checkpoint() {
    let temp = fixture();
    let root = temp.path();
    fs::write(root.join("tracked.txt"), "tracked").unwrap();
    git(root, &["add", "tracked.txt"]);
    git(root, &["commit", "-m", "tracked"]);
    git(root, &["rm", "tracked.txt"]);
    assert!(!guard(root, "pre-commit", "").status.success());
    checkpoint(root, "feature");
    assert!(guard(root, "pre-commit", "").status.success());
}
#[cfg(unix)]
#[test]
fn type_change_only_requires_a_checkpoint() {
    let temp = fixture();
    let root = temp.path();
    fs::write(root.join("tracked.txt"), "tracked").unwrap();
    git(root, &["add", "tracked.txt"]);
    git(root, &["commit", "-m", "tracked"]);
    fs::remove_file(root.join("tracked.txt")).unwrap();
    std::os::unix::fs::symlink("target.txt", root.join("tracked.txt")).unwrap();
    git(root, &["add", "tracked.txt"]);
    assert!(!guard(root, "pre-commit", "").status.success());
    checkpoint(root, "feature");
    assert!(guard(root, "pre-commit", "").status.success());
}

/// Git with the tested `specgit` first on PATH, so installed hook blocks run it.
#[cfg(unix)]
fn hooked_git(root: &Path, args: &[&str]) -> std::process::Output {
    hooked_git_env(root, &[], args)
}

#[cfg(unix)]
fn hooked_git_env(
    root: &Path,
    environment: &[(&str, &Path)],
    args: &[&str],
) -> std::process::Output {
    let mut paths = vec![
        executable::binary()
            .canonicalize()
            .unwrap()
            .parent()
            .unwrap()
            .to_owned(),
    ];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    let mut command = Command::new("git");
    command
        .current_dir(root)
        .env("PATH", std::env::join_paths(paths).unwrap())
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_INDEX_FILE");
    for (name, value) in environment {
        command.env(name, value);
    }
    command.args(args).output().unwrap()
}

const OID: &str = "1111111111111111111111111111111111111111";
const ZERO: &str = "0000000000000000000000000000000000000000";

#[test]
fn installed_guard_fails_closed_when_an_initialized_declaration_is_lost() {
    let temp = fixture();
    let root = temp.path().canonicalize().unwrap();
    checkpoint(&root, "feature");
    assert!(manage(&root, "--install").status.success());
    fs::write(root.join("kept.txt"), "kept").unwrap();
    git(&root, &["add", "kept.txt"]);
    assert!(guard(&root, "pre-commit", "").status.success());
    git(&root, &["commit", "--no-verify", "-m", "kept"]);

    // A pulled commit that untracked the declaration deletes it here; the
    // checkpoint and guard receipt remain.
    fs::remove_file(root.join(".specgit.yaml")).unwrap();
    fs::write(root.join("source.rs"), "change").unwrap();
    git(&root, &["add", "source.rs"]);
    let denied = guard(&root, "pre-commit", "");
    assert_eq!(denied.status.code(), Some(1));
    let stderr = String::from_utf8_lossy(&denied.stderr);
    assert!(stderr.contains("no .specgit.yaml"), "{stderr}");
    assert!(stderr.contains("selection.json"), "{stderr}");
    assert!(stderr.contains("specgit init"), "{stderr}");
    let pushed = format!("refs/heads/feature {OID} refs/heads/feature {ZERO}\n");
    let denied = guard(&root, "pre-push", &pushed);
    assert_eq!(denied.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&denied.stderr).contains("private state"));
    // Ref updates outside the checkpoint rule keep their existing behavior.
    assert!(
        guard(
            &root,
            "pre-push",
            &format!("refs/tags/v1 {OID} refs/tags/v1 {ZERO}\n")
        )
        .status
        .success()
    );

    #[cfg(unix)]
    {
        let commit = hooked_git(&root, &["commit", "-m", "blocked"]);
        assert!(!commit.status.success());
        assert!(String::from_utf8_lossy(&commit.stderr).contains("private state"));
        let remote = tempfile::tempdir().unwrap();
        git(remote.path(), &["init", "--bare", "-q"]);
        git(
            &root,
            &["remote", "add", "local", remote.path().to_str().unwrap()],
        );
        let push = hooked_git(&root, &["push", "-q", "local", "feature"]);
        assert!(!push.status.success());
        assert!(String::from_utf8_lossy(&push.stderr).contains("private state"));
    }
}

#[test]
fn never_initialized_repositories_with_installed_hooks_are_unaffected() {
    let temp = fixture();
    let root = temp.path().canonicalize().unwrap();
    fs::remove_file(root.join(".specgit.yaml")).unwrap();
    // A lone guard receipt does not prove initialization.
    assert!(manage(&root, "--install").status.success());
    fs::write(root.join("source.rs"), "change").unwrap();
    git(&root, &["add", "source.rs"]);
    assert!(guard(&root, "pre-commit", "").status.success());
    assert!(
        guard(
            &root,
            "pre-push",
            &format!("refs/heads/feature {OID} refs/heads/feature {ZERO}\n")
        )
        .status
        .success()
    );
    #[cfg(unix)]
    assert!(
        hooked_git(&root, &["commit", "-m", "plain"])
            .status
            .success()
    );
}

fn hook_path(root: &Path, stage: &str) -> std::path::PathBuf {
    let output = Command::new("git")
        .current_dir(root)
        .args([
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            &format!("hooks/{stage}"),
        ])
        .output()
        .unwrap();
    Path::new(std::str::from_utf8(&output.stdout).unwrap().trim()).to_owned()
}

#[test]
fn shared_hooks_stay_installed_for_sibling_worktrees_and_name_their_owner() {
    let temp = fixture();
    let root = temp.path().canonicalize().unwrap();
    // Resolve the sibling from cwd; Windows verbatim paths are not Git arguments.
    let parent = tempfile::tempdir_in(root.parent().unwrap()).unwrap();
    let name = format!(
        "../{}/linked",
        parent.path().file_name().unwrap().to_str().unwrap()
    );
    git(&root, &["worktree", "add", "-b", "linked", &name]);
    let sibling = parent.path().join("linked").canonicalize().unwrap();
    fs::write(
        sibling.join(".specgit.yaml"),
        "version: 2\nremote: origin\ntarget: main\n",
    )
    .unwrap();

    assert!(manage(&root, "--install").status.success());
    let hooks: Vec<_> = ["pre-commit", "pre-push"]
        .iter()
        .map(|stage| hook_path(&root, stage))
        .collect();
    assert_eq!(hooks[0], hook_path(&sibling, "pre-commit"));
    let installed: Vec<_> = hooks.iter().map(|h| fs::read(h).unwrap()).collect();

    // The sibling sees the owner's shared hooks and gets an actionable diagnostic.
    let denied = manage(&sibling, "--install");
    assert_eq!(denied.status.code(), Some(3));
    let stderr = String::from_utf8_lossy(&denied.stderr);
    // Git reports worktree paths with forward slashes; canonical Windows paths are verbatim.
    let comparable = |text: &str| {
        let text = text.replace('\\', "/");
        text.strip_prefix("//?/").map(str::to_owned).unwrap_or(text)
    };
    assert!(
        comparable(&stderr).contains(&comparable(&root.display().to_string())),
        "{stderr}"
    );
    assert!(stderr.contains("owns it"), "{stderr}");
    assert!(!stderr.contains("unowned"), "{stderr}");

    // Uninstall in the owner keeps the blocks the initialized sibling relies on.
    let kept = manage(&root, "--uninstall");
    assert!(kept.status.success(), "{kept:?}");
    let report: serde_json::Value = serde_json::from_slice(&kept.stdout).unwrap();
    assert_eq!(report["installed"], true);
    assert_eq!(report["retained"]["reason"], "shared_initialized_worktree");
    assert_eq!(
        Path::new(
            report["retained"]["shared_consumers"][0]["root"]
                .as_str()
                .unwrap()
        )
        .canonicalize()
        .unwrap(),
        sibling
    );
    for (hook, before) in hooks.iter().zip(&installed) {
        assert_eq!(&fs::read(hook).unwrap(), before);
    }

    // Once the sibling no longer relies on SpecGit, uninstall proceeds as before.
    fs::remove_file(sibling.join(".specgit.yaml")).unwrap();
    let removed = manage(&root, "--uninstall");
    assert!(removed.status.success(), "{removed:?}");
    let report: serde_json::Value = serde_json::from_slice(&removed.stdout).unwrap();
    assert_eq!(report["installed"], false);
    assert!(hooks.iter().all(|hook| !hook.exists()));
}

#[cfg(feature = "test-fixtures")]
#[test]
fn metadata_hooks_pin_the_cli_and_ignore_shadowed_or_missing_path_entries() {
    let temp = fixture();
    assert!(manage(temp.path(), "--install").status.success());
    let hook = hook_path(temp.path(), "pre-commit");
    let bytes = fs::read_to_string(&hook).unwrap();
    assert!(
        bytes
            .lines()
            .any(|line| line.starts_with('\'') && line.contains("' guard --stage pre-commit")),
        "{bytes}"
    );
    let fake = tempfile::tempdir().unwrap();
    let fake_name = if cfg!(windows) {
        "specgit.exe"
    } else {
        "specgit"
    };
    fs::copy(
        env!("CARGO_BIN_EXE_specgit-process-fixture"),
        fake.path().join(fake_name),
    )
    .unwrap();
    let binary = executable::binary().canonicalize().unwrap();
    let paths: Vec<_> = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|path| path.canonicalize().ok().as_deref() != binary.parent())
        .collect();
    let git_binary = specgit::process::resolve_executable("git").unwrap();
    for shadow in [false, true] {
        let mut environment = paths.clone();
        if shadow {
            environment.insert(0, fake.path().to_owned());
        }
        let out = Command::new(&git_binary)
            .current_dir(temp.path())
            .env("PATH", std::env::join_paths(environment).unwrap())
            .args(["hook", "run", "pre-commit"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    }
    git(
        temp.path(),
        &["config", "core.hooksPath", ".portable-hooks"],
    );
    // Use a separate repository so the previous receipt correctly remains tied
    // to its original hook directory.
    let portable = fixture();
    git(
        portable.path(),
        &["config", "core.hooksPath", ".portable-hooks"],
    );
    let out = manage(portable.path(), "--install");
    assert!(out.status.success(), "{out:?}");
    let bytes = fs::read_to_string(portable.path().join(".portable-hooks/pre-commit")).unwrap();
    assert!(bytes.contains("\nspecgit guard --stage pre-commit"));
    assert!(!bytes.contains(binary.to_str().unwrap()));
}

#[test]
fn refresh_migrates_owned_bare_guard_blocks_to_the_shared_cli() {
    let temp = fixture();
    assert!(manage(temp.path(), "--install").status.success());
    let receipt_path = temp.path().join(".git/specgit-v2/guard-hooks.json");
    let mut receipt: serde_json::Value =
        serde_json::from_slice(&fs::read(&receipt_path).unwrap()).unwrap();
    for stage in ["pre-commit", "pre-push"] {
        let old = receipt["hooks"][stage]["block"]
            .as_str()
            .unwrap()
            .to_owned();
        let line = old
            .lines()
            .find(|line| line.contains(" guard --stage "))
            .unwrap();
        let command = line.split_once(" guard --stage ").unwrap().0;
        let legacy = old.replace(command, "specgit").replace(
            "\"${TMPDIR:-/tmp}/specgit-pre-push.XXXXXX\"",
            "/tmp/specgit-pre-push.XXXXXX",
        );
        receipt["hooks"][stage]["block"] = legacy.clone().into();
        let path = hook_path(temp.path(), stage);
        fs::write(
            &path,
            fs::read_to_string(&path).unwrap().replace(&old, &legacy),
        )
        .unwrap();
    }
    fs::write(receipt_path, serde_json::to_vec(&receipt).unwrap()).unwrap();
    let out = manage(temp.path(), "--install");
    assert!(out.status.success(), "{out:?}");
    let text = fs::read_to_string(hook_path(temp.path(), "pre-push")).unwrap();
    assert!(text.contains("${TMPDIR:-/tmp}"));
    assert!(
        text.lines()
            .any(|line| line.starts_with('\'') && line.contains("' guard --stage pre-push"))
    );
}
