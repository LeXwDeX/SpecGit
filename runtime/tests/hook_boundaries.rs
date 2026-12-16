#![cfg(feature = "test-fixtures")]
#[allow(dead_code)]
#[path = "support/delivery.rs"]
mod delivery;
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    process::Stdio,
    time::{Duration, Instant},
};

fn hook(f: &delivery::Fixture, event: &str, payload: Value) -> std::process::Output {
    let mut child = f
        .command(&["hook", "--event", event])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    // Legacy callbacks return without reading stdin, so the child can exit
    // before this write. Only that broken pipe, and only for those events, is
    // expected; events that consume input must still accept the whole payload.
    if let Err(error) = stdin.write_all(&serde_json::to_vec(&payload).unwrap()) {
        assert!(
            matches!(event, "PostToolUse" | "Stop"),
            "{event} rejected its input: {error}"
        );
        assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe, "{error}");
    }
    drop(stdin);
    child.wait_with_output().unwrap()
}

fn add_linked_worktree(
    root: &std::path::Path,
    branch: &str,
) -> (tempfile::TempDir, std::path::PathBuf) {
    // Git for Windows rejects Rust's verbatim absolute paths. Give the worktree
    // a unique sibling directory and pass its ordinary relative path instead.
    let parent = tempfile::tempdir_in(root.parent().unwrap()).unwrap();
    let parent_name = parent.path().file_name().unwrap().to_str().unwrap();
    let name = format!("../{parent_name}/linked");
    let output = std::process::Command::new("git")
        .current_dir(root)
        .args(["worktree", "add", "-b", branch, &name])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let linked = parent.path().join("linked").canonicalize().unwrap();
    (parent, linked)
}

#[test]
fn legacy_callbacks_return_before_reading_stalled_or_malformed_input() {
    let f = delivery::Fixture::new("github");
    for event in ["PostToolUse", "Stop"] {
        for observe in [false, true] {
            let mut command = f.command(&["hook", "--event", event]);
            if observe {
                command.arg("--observe");
            }
            let mut child = command
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let held_stdin = child.stdin.take().unwrap();
            let deadline = Instant::now() + Duration::from_secs(1);
            while child.try_wait().unwrap().is_none() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            if child.try_wait().unwrap().is_none() {
                child.kill().unwrap();
                child.wait().unwrap();
                panic!("{event} observe={observe} waited for stdin");
            }
            drop(held_stdin);
            let output = child.wait_with_output().unwrap();
            assert!(output.status.success());
            assert!(output.stdout.is_empty());
            assert!(output.stderr.is_empty());
        }
        let output = hook(&f, event, json!({"hook_event_name":"wrong"}));
        assert!(output.status.success());
        assert!(output.stdout.is_empty());
        assert!(output.stderr.is_empty());
    }
    assert!(f.state()["calls"].as_array().unwrap().is_empty());
}
#[test]
fn ordinary_edits_are_quiet_without_a_checkpoint() {
    let f = delivery::Fixture::new("github");
    fs::write(f.root.join("unrelated.txt"), "dirty").unwrap();
    for (tool, input) in [
        ("Write", json!({"file_path":f.root.join("src.rs")})),
        ("Bash", json!({"command":"cargo fmt && git add -A"})),
    ] {
        let output = hook(
            &f,
            "PreToolUse",
            json!({"session_id":"boundary","hook_event_name":"PreToolUse","cwd":f.root,"tool_name":tool,"tool_input":input}),
        );
        assert!(output.status.success());
        assert!(
            output.stdout.is_empty(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        assert!(output.stderr.is_empty());
    }
}
#[test]
fn setup_guard_installs_git_hooks_and_context_only_uses_allowed_events() {
    let f = delivery::Fixture::new("github");
    let report = f.run(&[
        "setup",
        "--agent",
        "codex",
        "--hook-purpose",
        "guard",
        "--hook-purpose",
        "context",
        "--hook-purpose",
        "observe",
    ]);
    assert_eq!(report["exit"], 0, "{report}");
    assert!(f.root.join(".git/hooks/pre-commit").is_file());
    assert!(f.root.join(".git/hooks/pre-push").is_file());
    let settings: Value =
        serde_json::from_slice(&fs::read(f.root.join(".codex/hooks.json")).unwrap()).unwrap();
    let events = settings["hooks"].as_object().unwrap();
    assert_eq!(events.len(), 2);
    assert!(events.contains_key("SessionStart"));
    assert!(events.contains_key("PreToolUse"));
    assert_eq!(
        report["evidence"]["host_delivery"]["idle_wake"],
        "not_supported"
    );
    assert!(
        !report["evidence"]["hook_purposes"]["codex"]["installed"]
            .as_array()
            .unwrap()
            .iter()
            .any(|purpose| purpose == "observe")
    );
}

fn guard(f: &delivery::Fixture, action: &str) -> Value {
    let output = f.command(&["guard", action]).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn setup_borrows_independent_guard_and_never_removes_its_assets() {
    let f = delivery::Fixture::new("github");
    guard(&f, "--install");
    let receipt = f.root.join(".git/specgit-v2/guard-hooks.json");
    let owned = fs::read(&receipt).unwrap();
    let hooks: Vec<_> = ["pre-commit", "pre-push"]
        .map(|name| fs::read(f.root.join(".git/hooks").join(name)).unwrap())
        .into();
    let installed = f.run(&["setup", "--agent", "generic", "--hook-purpose", "guard"]);
    assert_eq!(installed["exit"], 0, "{installed}");
    assert_eq!(
        installed["evidence"]["native_guard"]["ownership"],
        "borrowed"
    );
    assert!(
        !f.root
            .join(".git/specgit-v2/setup-guard-hooks.json")
            .exists()
    );
    assert_eq!(fs::read(&receipt).unwrap(), owned);
    let retained = guard(&f, "--uninstall");
    assert!(retained["retained"].is_object(), "{retained}");
    let removed = f.run(&["setup", "--uninstall"]);
    assert_eq!(removed["exit"], 0, "{removed}");
    assert_eq!(fs::read(&receipt).unwrap(), owned);
    for (index, stage) in ["pre-commit", "pre-push"].iter().enumerate() {
        assert_eq!(
            fs::read(f.root.join(".git/hooks").join(stage)).unwrap(),
            hooks[index]
        );
    }
    guard(&f, "--uninstall");
    assert!(!receipt.exists());
}

#[test]
fn explicit_guard_install_transfers_setup_source_atomically_and_remains_maintainable() {
    let f = delivery::Fixture::new("github");
    let installed = f.run(&["setup", "--agent", "generic", "--hook-purpose", "guard"]);
    assert_eq!(installed["exit"], 0, "{installed}");
    let private = f.root.join(".git/specgit-v2");
    assert!(private.join("setup-guard-hooks.json").is_file());
    let hook = f.root.join(".git/hooks/pre-commit");
    let before = fs::read(&hook).unwrap();
    let transferred = guard(&f, "--install");
    assert!(
        transferred["transaction"]["transaction"].is_string(),
        "{transferred}"
    );
    assert!(!private.join("setup-guard-hooks.json").exists());
    assert!(private.join("guard-hooks.json").is_file());
    assert_eq!(fs::read(&hook).unwrap(), before);
    assert_eq!(guard(&f, "--install")["transaction"]["changes"], 0);
    assert!(guard(&f, "--uninstall")["retained"].is_object());
    let refreshed = f.run(&["setup"]);
    assert_eq!(refreshed["exit"], 0, "{refreshed}");
    assert_eq!(
        refreshed["evidence"]["native_guard"]["ownership"],
        "borrowed"
    );
    assert_eq!(f.run(&["setup", "--uninstall"])["exit"], 0);
    guard(&f, "--uninstall");
    assert!(!hook.exists());
}

#[cfg(unix)]
#[test]
fn setup_guard_transfer_rejects_permission_changes_without_rewriting_any_source() {
    use std::os::unix::fs::PermissionsExt;
    let f = delivery::Fixture::new("github");
    assert_eq!(
        f.run(&["setup", "--agent", "generic", "--hook-purpose", "guard"])["exit"],
        0
    );
    let private = f.root.join(".git/specgit-v2");
    let receipt = fs::read(private.join("setup-guard-hooks.json")).unwrap();
    let hook = f.root.join(".git/hooks/pre-commit");
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o700)).unwrap();
    let output = f.command(&["guard", "--install"]).output().unwrap();
    assert!(!output.status.success());
    assert_eq!(
        fs::read(private.join("setup-guard-hooks.json")).unwrap(),
        receipt
    );
    assert!(!private.join("guard-hooks.json").exists());
    assert_eq!(
        fs::metadata(&hook).unwrap().permissions().mode() & 0o777,
        0o700
    );
}

#[test]
fn legacy_host_guard_migration_and_native_install_share_recoverable_transaction() {
    use specgit::assets::{AssetStore, Change};
    let f = delivery::Fixture::new("github");
    assert_eq!(
        f.run(&["setup", "--agent", "codex", "--hook-purpose", "context"])["exit"],
        0
    );
    let private = f.root.join(".git/specgit-v2");
    let settings = f.root.join(".codex/hooks.json");
    let receipt = private.join("agent-assets/ownership.json");
    let mut config: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
    let mut owner: Value = serde_json::from_slice(&fs::read(&receipt).unwrap()).unwrap();
    let command = config["hooks"]["SessionStart"][0]["hooks"][0]["command"]
        .as_str()
        .unwrap()
        .to_owned();
    for event in ["SessionStart", "PreToolUse", "PostToolUse", "Stop"] {
        let group = json!({"matcher":if event == "PreToolUse" || event == "PostToolUse" {"Write|Bash"} else {""},"hooks":[{"type":"command","command":command.replace("--event SessionStart", &format!("--event {event}")),"timeout":5}]});
        config["hooks"][event] = json!([group.clone()]);
        owner["hooks"]["codex"]["entries"][event] = group;
    }
    owner["version"] = json!(3);
    owner.as_object_mut().unwrap().remove("purposes");
    owner["hooks"]["codex"]["created_event_keys"] =
        json!(["SessionStart", "PreToolUse", "PostToolUse", "Stop"]);
    let foreign = json!({"matcher":"*","hooks":[{"type":"command","command":"foreign-stop"}]});
    config["hooks"]["Stop"]
        .as_array_mut()
        .unwrap()
        .push(foreign.clone());
    AssetStore::lock(
        &private.join("assets"),
        &[f.root.clone(), private.clone()],
        Duration::from_secs(2),
    )
    .unwrap()
    .apply(vec![
        Change::new(
            settings.clone(),
            Some(serde_json::to_vec_pretty(&config).unwrap()),
        )
        .unwrap(),
        Change::new(
            receipt.clone(),
            Some(serde_json::to_vec_pretty(&owner).unwrap()),
        )
        .unwrap(),
    ])
    .unwrap();
    let legacy_settings = fs::read(&settings).unwrap();
    let legacy_receipt = fs::read(&receipt).unwrap();
    let crashed = f
        .feature_command(&["setup"])
        .env("SPECGIT_FIXTURE_ASSET_CRASH", "before-commit")
        .output()
        .unwrap();
    assert_eq!(
        crashed.status.code(),
        Some(99),
        "{}",
        String::from_utf8_lossy(&crashed.stdout)
    );
    let pending = AssetStore::lock(
        &private.join("assets"),
        &[f.root.clone(), private.clone()],
        Duration::from_secs(2),
    )
    .unwrap()
    .pending_transactions()
    .unwrap();
    assert_eq!(pending.len(), 1);
    let restored = f.run(&["setup", "--rollback", &pending[0]]);
    assert_eq!(restored["exit"], 0, "{restored}");
    assert_eq!(fs::read(&settings).unwrap(), legacy_settings);
    assert_eq!(fs::read(&receipt).unwrap(), legacy_receipt);
    assert!(!f.root.join(".git/hooks/pre-commit").exists());
    let migrated = f.run(&["setup"]);
    assert_eq!(migrated["exit"], 0, "{migrated}");
    assert!(f.root.join(".git/hooks/pre-commit").is_file());
    let config: Value = serde_json::from_slice(&fs::read(&settings).unwrap()).unwrap();
    assert!(config["hooks"].get("PostToolUse").is_none());
    assert_eq!(config["hooks"]["Stop"], json!([foreign]));
    assert_eq!(
        config["hooks"]["PreToolUse"][0]["hooks"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(f.run(&["setup"])["evidence"]["transaction"]["changes"], 0);
}

#[test]
fn setup_rollback_keeps_native_guard_owned_for_a_linked_worktree() {
    let f = delivery::Fixture::new("github");
    let installed = f.run(&["setup", "--agent", "generic", "--hook-purpose", "guard"]);
    assert_eq!(installed["exit"], 0, "{installed}");
    let transaction = installed["evidence"]["transaction"]["transaction"]
        .as_str()
        .unwrap();
    let (_worktree_parent, sibling) = add_linked_worktree(&f.root, "linked");
    let hook = f.root.join(".git/hooks/pre-commit");
    let before = fs::read(&hook).unwrap();
    let rollback = f.run(&["setup", "--rollback", transaction]);
    assert_eq!(rollback["exit"], 0, "{rollback}");
    assert_eq!(fs::read(&hook).unwrap(), before);
    assert!(
        f.root
            .join(".git/specgit-v2/setup-guard-hooks.json")
            .is_file()
    );
    let retained = rollback["evidence"]["retained"].as_array().unwrap();
    for name in ["pre-commit", "pre-push", "setup-guard-hooks.json"] {
        assert!(
            retained.iter().any(|entry| entry["path"]
                .as_str()
                .is_some_and(|path| path.ends_with(name))),
            "{rollback}"
        );
    }
    let mut command = f.command(&["guard", "--stage", "pre-commit"]);
    fs::write(sibling.join("source.rs"), "change").unwrap();
    assert!(
        std::process::Command::new("git")
            .current_dir(&sibling)
            .args(["add", "source.rs"])
            .output()
            .unwrap()
            .status
            .success()
    );
    let denied = command.current_dir(&sibling).output().unwrap();
    assert!(!denied.status.success());
    assert!(
        String::from_utf8_lossy(&denied.stderr).contains("checkpoint"),
        "{denied:?}"
    );
}

#[tokio::test]
async fn typed_guard_plan_rejects_changed_git_layout_before_any_setup_write() {
    let f = delivery::Fixture::new("github");
    let process = specgit::process::Process::default();
    let native = specgit::guard::setup_plan_with_executable(
        &process,
        &f.root,
        true,
        &delivery::executable::binary(),
    )
    .await
    .unwrap();
    let options = specgit::setup::project::Options {
        agents: vec![specgit::setup::Agent::Generic],
        opencode_claude_hooks: false,
        uninstall: false,
        dry_run: false,
        rollback: None,
        readonly_permissions: false,
        remove_readonly_permissions: false,
    };
    let hooks = specgit::setup::HookOptions {
        purposes: vec![specgit::setup::HookPurpose::Guard],
        opencode_async_rewake: false,
    };
    let changed = std::process::Command::new("git")
        .current_dir(&f.root)
        .args(["config", "core.hooksPath", "different-hooks"])
        .output()
        .unwrap();
    assert!(changed.status.success());
    let result = specgit::setup::project::install_with_guard_plan(
        &options,
        &hooks,
        &f.root,
        &f.root.join(".git/specgit-v2/agent-assets"),
        &delivery::executable::binary(),
        native,
    );
    assert!(result.is_err());
    assert!(!f.root.join("AGENTS.md").exists());
    assert!(!f.root.join(".git/hooks/pre-commit").exists());
    assert!(
        !f.root
            .join(".git/specgit-v2/agent-assets/ownership.json")
            .exists()
    );
}

#[test]
fn session_start_states_no_rules_for_any_label_mode_or_language() {
    let f = delivery::Fixture::new("github");
    let tags = "tags:\n- name: area::cli\n  color: 0e8a16\n";
    for (language, labels, extra) in [
        ("en", "off", ""),
        ("en", "kind", ""),
        ("en", "project", tags),
        ("zh", "off", ""),
        ("zh", "kind", ""),
        ("zh", "project", tags),
    ] {
        fs::write(
            f.root.join(".specgit.yaml"),
            format!(
                "version: 2\nremote: origin\nprovider: github\nlanguage: {language}\nvalidation:\n  labels: {labels}\n{extra}"
            ),
        )
        .unwrap();
        let out = hook(
            &f,
            "SessionStart",
            json!({"session_id":format!("labels-{language}-{labels}"),"hook_event_name":"SessionStart","cwd":f.root}),
        );
        assert!(out.status.success(), "{out:?}");
        assert!(
            out.stdout.is_empty(),
            "{language}/{labels}: {}",
            String::from_utf8_lossy(&out.stdout)
        );
        assert!(out.stderr.is_empty());
    }
}

#[tokio::test]
async fn context_offer_cache_rolls_over_and_deduplicates_without_losing_new_sessions() {
    let f = delivery::Fixture::new("github");
    f.record_uncertain_write().await;
    let directory = f.root.join(".git/specgit-v2/hook-context");
    fs::create_dir_all(&directory).unwrap();
    let entries: Vec<_> = (0..128).map(|index| json!({"key":specgit::assets::hash(format!("older-session-{index}").as_bytes()),"digest":specgit::assets::hash(b"old context")})).collect();
    fs::write(
        directory.join("offers.json"),
        serde_json::to_vec(&json!({"version":1,"entries":entries})).unwrap(),
    )
    .unwrap();
    let payload = json!({"session_id":"new-session","hook_event_name":"SessionStart","cwd":f.root});
    let first = hook(&f, "SessionStart", payload.clone());
    assert!(first.status.success());
    let offered: Value = serde_json::from_slice(&first.stdout).unwrap();
    let text = offered["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(text.contains("uncertain native write"), "{text}");
    assert!(!text.contains("SKILL.md"), "{text}");
    let repeated = hook(&f, "SessionStart", payload);
    assert!(repeated.status.success());
    assert!(repeated.stdout.is_empty());
    let retained: Value =
        serde_json::from_slice(&fs::read(directory.join("offers.json")).unwrap()).unwrap();
    assert_eq!(retained["entries"].as_array().unwrap().len(), 128);
}

#[tokio::test]
async fn failed_pending_context_read_can_retry_all_offers_in_the_same_session() {
    use specgit::{
        identity::Provider,
        process::Process,
        selection::{IssueIntent, Locked, Selection},
        watch_store::{EventState, Goal, Identity, Revision, Store},
    };
    let f = delivery::Fixture::new("github");
    let context = specgit::config::resolve(
        &Process::default(),
        &f.root,
        None,
        Some(Provider::Github),
        None,
    )
    .await
    .unwrap();
    Locked::acquire(&context)
        .unwrap()
        .save(&Selection {
            version: 2,
            repository: context.repository.clone(),
            project_id: 7,
            branch: context.branch.clone().unwrap(),
            target: "main".into(),
            issues: vec![],
            intents: vec![IssueIntent {
                title: "feat: interrupted issue creation".into(),
                body: "Specification awaiting native reconciliation.".into(),
                labels: vec![],
                issue: None,
                write_started: true,
            }],
            adopted: vec![],
            request: Some(7),
            request_write_started: false,
            request_intent: None,
            delivered_request: None,
        })
        .unwrap();
    let session = "retry-context";
    let identity = Identity::new(&context, session, 7, Goal::Lifecycle).unwrap();
    Store::new(identity.clone())
        .unwrap()
        .publish(
            Revision {
                head: "a".repeat(40),
                local_head: "a".repeat(40),
                target: "main".into(),
                declaration: "b".repeat(64),
                evidence_digest: "c".repeat(64),
            },
            EventState::Unknown,
            "Evidence needs refresh.".into(),
            "Inspect native evidence.".into(),
            1,
        )
        .unwrap();
    let state = context
        .git_dir
        .join("specgit-v2/subscriptions")
        .join(identity.key())
        .join("state.json");
    let valid = fs::read(&state).unwrap();
    fs::write(&state, "malformed watch state").unwrap();
    let offers = context.git_dir.join("specgit-v2/hook-context/offers.json");
    let payload = json!({"session_id":session,"hook_event_name":"SessionStart","cwd":f.root});
    let failed = hook(&f, "SessionStart", payload.clone());
    assert!(failed.stdout.is_empty());
    assert!(!failed.stderr.is_empty());
    assert!(
        !offers.exists(),
        "failed context delivery consumed advisory offers"
    );

    fs::write(&state, &valid).unwrap();
    let retried = hook(&f, "SessionStart", payload.clone());
    assert!(retried.status.success());
    assert!(retried.stderr.is_empty());
    let output: Value = serde_json::from_slice(&retried.stdout).unwrap();
    let text = output["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    for expected in ["uncertain native write", "unverified event receipts"] {
        assert!(text.contains(expected), "missing {expected}: {text}");
    }
    assert!(!text.contains("SKILL.md"), "{text}");
    let offered: Value = serde_json::from_slice(&fs::read(&offers).unwrap()).unwrap();
    assert_eq!(offered["entries"].as_array().unwrap().len(), 2);
    let repeated = hook(&f, "SessionStart", payload);
    assert!(repeated.status.success());
    assert!(repeated.stdout.is_empty());
    assert!(repeated.stderr.is_empty());
    assert_eq!(fs::read(&state).unwrap(), valid);
    assert!(f.state()["calls"].as_array().unwrap().is_empty());

    // The first write is adopted and a different native write becomes uncertain
    // in the same host session; its recovery must still be delivered.
    Locked::acquire(&context)
        .unwrap()
        .save(&Selection {
            version: 2,
            repository: context.repository.clone(),
            project_id: 7,
            branch: context.branch.clone().unwrap(),
            target: "main".into(),
            issues: vec![],
            intents: vec![
                IssueIntent {
                    title: "feat: interrupted issue creation".into(),
                    body: "Specification awaiting native reconciliation.".into(),
                    labels: vec![],
                    issue: Some(11),
                    write_started: true,
                },
                IssueIntent {
                    title: "feat: second interrupted issue".into(),
                    body: "Another specification awaiting reconciliation.".into(),
                    labels: vec![],
                    issue: None,
                    write_started: true,
                },
            ],
            adopted: vec![],
            request: Some(7),
            request_write_started: false,
            request_intent: None,
            delivered_request: None,
        })
        .unwrap();
    let later = hook(
        &f,
        "SessionStart",
        json!({"session_id":session,"hook_event_name":"SessionStart","cwd":f.root}),
    );
    assert!(later.status.success());
    let output: Value = serde_json::from_slice(&later.stdout).unwrap();
    let text = output["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(text.contains("uncertain native write"), "{text}");
}

#[tokio::test]
async fn branch_mismatched_checkpoint_keeps_its_uncertain_write_visible() {
    use specgit::{
        identity::Provider,
        process::Process,
        selection::{IssueIntent, Locked, Selection},
    };
    let f = delivery::Fixture::new("github");
    let context = specgit::config::resolve(
        &Process::default(),
        &f.root,
        None,
        Some(Provider::Github),
        None,
    )
    .await
    .unwrap();
    let recorded = context.branch.clone().unwrap();
    Locked::acquire(&context)
        .unwrap()
        .save(&Selection {
            version: 2,
            repository: context.repository.clone(),
            project_id: 7,
            branch: recorded.clone(),
            target: "main".into(),
            issues: vec![],
            intents: vec![IssueIntent {
                title: "feat: interrupted issue creation".into(),
                body: "Specification awaiting native reconciliation.".into(),
                labels: vec![],
                issue: None,
                write_started: true,
            }],
            adopted: vec![],
            request: None,
            request_write_started: false,
            request_intent: None,
            delivered_request: None,
        })
        .unwrap();
    let switched = std::process::Command::new("git")
        .current_dir(&f.root)
        .args(["switch", "-q", "-c", "elsewhere"])
        .output()
        .unwrap();
    assert!(switched.status.success(), "{switched:?}");
    let output = hook(
        &f,
        "SessionStart",
        json!({"session_id":"mismatch","hook_event_name":"SessionStart","cwd":f.root}),
    );
    assert!(output.status.success(), "{output:?}");
    let delivered: Value = serde_json::from_slice(&output.stdout).unwrap();
    let text = delivered["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .unwrap();
    assert!(text.contains("uncertain native write"), "{text}");
    assert!(text.contains(&format!("\"{recorded}\"")), "{text}");
    assert!(text.contains("not the current checkpoint"), "{text}");
    // No rules or selected-Issue summary accompany the recovery text.
    assert!(
        !text.contains("SKILL.md") && !text.contains("selected Issues"),
        "{text}"
    );
}

#[tokio::test]
async fn concurrent_session_start_callbacks_deliver_recovery_to_both_sessions() {
    let f = delivery::Fixture::new("github");
    f.record_uncertain_write().await;
    let sessions = ["concurrent-left", "concurrent-right"];
    let start = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        let threads: Vec<_> = sessions
            .iter()
            .map(|session| {
                let f = &f;
                let start = &start;
                scope.spawn(move || {
                    start.wait();
                    hook(
                        f,
                        "SessionStart",
                        json!({"session_id":session,"hook_event_name":"SessionStart","cwd":f.root}),
                    )
                })
            })
            .collect();
        for thread in threads {
            let output = thread.join().unwrap();
            assert!(output.status.success());
            assert!(
                output.stderr.is_empty(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let delivered: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert!(
                delivered["hookSpecificOutput"]["additionalContext"]
                    .as_str()
                    .unwrap()
                    .contains("uncertain native write")
            );
        }
    });
    for session in sessions {
        let repeated = hook(
            &f,
            "SessionStart",
            json!({"session_id":session,"hook_event_name":"SessionStart","cwd":f.root}),
        );
        assert!(repeated.status.success());
        assert!(repeated.stdout.is_empty());
        assert!(repeated.stderr.is_empty());
    }
    assert!(f.state()["calls"].as_array().unwrap().is_empty());
}

#[test]
fn interrupted_explicit_guard_source_transfer_can_be_rolled_back_without_manual_receipt_edits() {
    use specgit::assets::AssetStore;
    let f = delivery::Fixture::new("github");
    assert_eq!(
        f.run(&["setup", "--agent", "generic", "--hook-purpose", "guard"])["exit"],
        0
    );
    let private = f.root.join(".git/specgit-v2");
    let source = fs::read(private.join("setup-guard-hooks.json")).unwrap();
    let hook = fs::read(f.root.join(".git/hooks/pre-commit")).unwrap();
    let crashed = f
        .feature_command(&["guard", "--install"])
        .env("SPECGIT_FIXTURE_ASSET_CRASH", "before-commit")
        .output()
        .unwrap();
    assert_eq!(crashed.status.code(), Some(99), "{crashed:?}");
    let pending = AssetStore::lock(
        &private.join("assets"),
        &[f.root.clone(), private.clone()],
        Duration::from_secs(2),
    )
    .unwrap()
    .pending_transactions()
    .unwrap();
    assert_eq!(pending.len(), 1);
    let restored = f.run(&["setup", "--rollback", &pending[0]]);
    assert_eq!(restored["exit"], 0, "{restored}");
    assert_eq!(
        fs::read(private.join("setup-guard-hooks.json")).unwrap(),
        source
    );
    assert!(!private.join("guard-hooks.json").exists());
    assert_eq!(
        fs::read(f.root.join(".git/hooks/pre-commit")).unwrap(),
        hook
    );
    guard(&f, "--install");
    assert!(private.join("guard-hooks.json").is_file());
}

#[test]
fn rollback_retains_a_guard_borrowed_by_setup_in_the_same_worktree() {
    let f = delivery::Fixture::new("github");
    let installed = guard(&f, "--install");
    let transaction = installed["transaction"]["transaction"].as_str().unwrap();
    assert_eq!(
        f.run(&["setup", "--agent", "generic", "--hook-purpose", "guard"])["exit"],
        0
    );
    let receipt = f.root.join(".git/specgit-v2/guard-hooks.json");
    let before = fs::read(&receipt).unwrap();
    for command in ["init", "setup"] {
        let rollback = f.run(&[command, "--rollback", transaction]);
        assert_eq!(rollback["exit"], 0, "{rollback}");
        assert_eq!(fs::read(&receipt).unwrap(), before);
        assert!(f.root.join(".git/hooks/pre-push").exists());
        assert!(
            rollback["evidence"]["retained"]
                .as_array()
                .unwrap()
                .iter()
                .any(|path| path["reason"] == "setup_guard_purpose"),
            "{rollback}"
        );
    }
    assert_eq!(f.run(&["setup", "--uninstall"])["exit"], 0);
    let completed = f.run(&["setup", "--rollback", transaction]);
    assert_eq!(completed["exit"], 0, "{completed}");
    assert!(!receipt.exists());
    assert!(!f.root.join(".git/hooks/pre-commit").exists());
}

#[test]
fn a_setup_transaction_that_withdraws_its_own_guard_demand_can_roll_back_all_assets() {
    let f = delivery::Fixture::new("github");
    let installed = f.run(&["setup", "--agent", "generic", "--hook-purpose", "guard"]);
    let transaction = installed["evidence"]["transaction"]["transaction"]
        .as_str()
        .unwrap();
    let rollback = f.run(&["setup", "--rollback", transaction]);
    assert_eq!(rollback["exit"], 0, "{rollback}");
    assert!(!f.root.join(".git/hooks/pre-commit").exists());
    assert!(
        !f.root
            .join(".git/specgit-v2/setup-guard-hooks.json")
            .exists()
    );
    assert!(
        !f.root
            .join(".git/specgit-v2/agent-assets/ownership.json")
            .exists()
    );
}

#[test]
fn changed_hooks_path_rejects_refresh_before_changing_any_project_asset() {
    let f = delivery::Fixture::new("github");
    let configure = |path| {
        assert!(
            std::process::Command::new("git")
                .current_dir(&f.root)
                .args(["config", "core.hooksPath", path])
                .output()
                .unwrap()
                .status
                .success()
        );
    };
    configure(".husky");
    assert_eq!(
        f.run(&[
            "setup",
            "--agent",
            "codex",
            "--hook-purpose",
            "guard",
            "--hook-purpose",
            "context",
        ])["exit"],
        0
    );
    let paths = [
        "AGENTS.md",
        ".agents/skills/specgit-native/SKILL.md",
        ".codex/hooks.json",
        ".git/specgit-v2/agent-assets/ownership.json",
        ".git/specgit-v2/setup-guard-hooks.json",
        ".husky/pre-commit",
        ".husky/pre-push",
    ];
    let before: Vec<_> = paths
        .iter()
        .map(|path| fs::read(f.root.join(path)).unwrap())
        .collect();
    configure(".newhooks");
    let result = f.run(&["setup"]);
    assert_ne!(result["exit"], 0, "{result}");
    assert!(
        result["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains("effective hooks path"),
        "{result}"
    );
    for (path, bytes) in paths.iter().zip(before) {
        assert_eq!(fs::read(f.root.join(path)).unwrap(), bytes);
    }
    assert!(!f.root.join(".newhooks/pre-commit").exists());
}

#[test]
fn doctor_verifies_retained_setup_guard_after_its_project_receipt_is_rolled_back() {
    let damages = if cfg!(unix) {
        vec!["missing", "permissions"]
    } else {
        vec!["missing"]
    };
    for damage in damages {
        let f = delivery::Fixture::new("github");
        let installed = f.run(&["setup", "--agent", "generic", "--hook-purpose", "guard"]);
        let transaction = installed["evidence"]["transaction"]["transaction"]
            .as_str()
            .unwrap();
        let (_worktree_parent, sibling) = add_linked_worktree(&f.root, "consumer");
        let borrowed = f
            .command(&["setup", "--agent", "generic", "--hook-purpose", "guard"])
            .current_dir(&sibling)
            .output()
            .unwrap();
        assert!(borrowed.status.success(), "{borrowed:?}");
        assert_eq!(f.run(&["setup", "--rollback", transaction])["exit"], 0);
        assert!(
            !f.root
                .join(".git/specgit-v2/agent-assets/ownership.json")
                .exists()
        );
        let current = f.run(&["doctor", "--offline"]);
        let guard_check = |report: &Value| {
            report["evidence"]["health"]["checks"]
                .as_array()
                .unwrap()
                .iter()
                .find(|check| check["id"] == "guard")
                .unwrap()
                .clone()
        };
        assert_eq!(guard_check(&current)["status"], "current", "{current}");
        let hook = f.root.join(".git/hooks/pre-push");
        if damage == "missing" {
            fs::remove_file(&hook).unwrap();
        }
        #[cfg(unix)]
        if damage == "permissions" {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&hook, fs::Permissions::from_mode(0o644)).unwrap();
        }
        let damaged = f.run(&["doctor", "--offline"]);
        assert_eq!(
            guard_check(&damaged)["status"],
            "unknown",
            "{damage}: {damaged}"
        );
        assert_eq!(guard_check(&damaged)["severity"], "error");
        assert!(!f.root.join(".git/specgit-v2/guard-hooks.json").exists());
    }
}

/// Every proof-bearing journal under the checkout's private state.
#[cfg(unix)]
fn journals(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    fn walk(dir: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, found);
            } else if path.file_name().is_some_and(|name| name == "journal.json") {
                found.push(path);
            }
        }
    }
    let mut found = Vec::new();
    walk(&root.join(".git/specgit-v2"), &mut found);
    found
}

/// Make the history record, and the file carry, `mode` for a guard hook, as a
/// hook installed by an earlier version leaves it. Returns the entries edited.
#[cfg(unix)]
fn set_recorded_hook_mode(root: &std::path::Path, stage: &str, mode: u32) -> usize {
    use std::os::unix::fs::PermissionsExt;
    let mut edited = 0;
    for journal in journals(root) {
        let mut value: Value = serde_json::from_slice(&fs::read(&journal).unwrap()).unwrap();
        for entry in value["entries"].as_array_mut().unwrap() {
            if entry["path"]
                .as_str()
                .is_some_and(|path| path.ends_with(&format!(".git/hooks/{stage}")))
                && entry["after_permissions"]["unix_mode"].is_u64()
            {
                entry["after_permissions"]["unix_mode"] = json!(mode);
                edited += 1;
            }
        }
        fs::write(&journal, serde_json::to_vec_pretty(&value).unwrap()).unwrap();
    }
    fs::set_permissions(
        root.join(".git/hooks").join(stage),
        fs::Permissions::from_mode(mode),
    )
    .unwrap();
    edited
}

#[cfg(unix)]
fn guard_health(report: &Value) -> Value {
    report["evidence"]["health"]["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["id"] == "guard")
        .unwrap()
        .clone()
}

/// Git run by the file's owner checks only the owner's execute bit, so only that
/// bit makes a recorded hook runnable; a hook only its group or other users may execute is
/// skipped by Git and the guard silently does not run.
#[cfg(unix)]
#[test]
fn doctor_requires_the_owner_execute_bit_on_a_recorded_guard_hook() {
    use std::os::unix::fs::PermissionsExt;
    for stage in ["pre-commit", "pre-push"] {
        for (mode, runnable) in [
            (0o644, false),
            (0o654, false),
            (0o645, false),
            (0o655, false),
            (0o744, true),
            (0o755, true),
            (0o775, true),
        ] {
            let f = delivery::Fixture::new("github");
            let installed = f.run(&["setup", "--agent", "generic", "--hook-purpose", "guard"]);
            assert_eq!(installed["exit"], 0, "{installed}");
            assert!(set_recorded_hook_mode(&f.root, stage, mode) > 0);
            let hook = f.root.join(".git/hooks").join(stage);
            let doctor = f.run(&["doctor", "--offline"]);
            let check = guard_health(&doctor);
            let label = format!("{stage} {mode:o}: {check}");
            if runnable {
                assert_eq!(check["status"], "current", "{label}");
                continue;
            }
            assert_eq!(check["status"], "unknown", "{label}");
            assert_eq!(check["severity"], "error", "{label}");
            let diagnostic = &check["diagnostic"];
            let message = diagnostic["message"].as_str().unwrap();
            assert!(
                message.contains(stage) && message.contains(".git/hooks"),
                "{label}"
            );
            if mode & 0o011 != 0 {
                assert!(
                    message.contains("group or other users")
                        && message.contains("Git run by the file owner"),
                    "{label}"
                );
            } else {
                assert!(message.contains("not executable by its owner"), "{label}");
            }
            assert!(
                diagnostic["remedy"].as_str().unwrap().contains("chmod u+x"),
                "{label}"
            );
            // Diagnosis only: doctor repairs nothing and never changes the mode.
            assert_eq!(
                fs::metadata(&hook).unwrap().permissions().mode() & 0o777,
                mode,
                "{label}"
            );
        }
    }
}

/// Installing over a hook that only its group or other users may execute adds
/// the owner's execute bit and nothing else; a hook without any execute bit
/// still becomes 0755, and a hook the owner can run keeps its mode.
#[cfg(unix)]
#[test]
fn guard_install_gives_the_owner_the_execute_bit_without_widening_other_modes() {
    use std::os::unix::fs::PermissionsExt;
    for (before, after) in [
        (0o644, 0o755),
        (0o654, 0o754),
        (0o645, 0o745),
        (0o655, 0o755),
        (0o744, 0o744),
        (0o775, 0o775),
    ] {
        let f = delivery::Fixture::new("github");
        let hook = f.root.join(".git/hooks/pre-push");
        fs::create_dir_all(hook.parent().unwrap()).unwrap();
        fs::write(&hook, "#!/bin/sh\necho own\n").unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(before)).unwrap();
        let installed = f.run(&["setup", "--agent", "generic", "--hook-purpose", "guard"]);
        assert_eq!(installed["exit"], 0, "{before:o}: {installed}");
        assert_eq!(
            fs::metadata(&hook).unwrap().permissions().mode() & 0o777,
            after,
            "{before:o}"
        );
        let doctor = f.run(&["doctor", "--offline"]);
        assert_eq!(
            guard_health(&doctor)["status"],
            "current",
            "{before:o}: {doctor}"
        );
    }
}

/// An installation left by an earlier version records a hook that only its group
/// or other users may execute, with the file and the record both at `mode`.
#[cfg(unix)]
fn install_recorded_guard(mode: u32) -> delivery::Fixture {
    let f = delivery::Fixture::new("github");
    // The user's own hooks come first, so removing the guard keeps the files.
    fs::create_dir_all(f.root.join(".git/hooks")).unwrap();
    for stage in ["pre-commit", "pre-push"] {
        fs::write(
            f.root.join(".git/hooks").join(stage),
            "#!/bin/sh\necho own\n",
        )
        .unwrap();
    }
    let installed = f.run(&["setup", "--agent", "generic", "--hook-purpose", "guard"]);
    assert_eq!(installed["exit"], 0, "{installed}");
    for stage in ["pre-commit", "pre-push"] {
        assert!(set_recorded_hook_mode(&f.root, stage, mode) > 0);
    }
    f
}

#[cfg(unix)]
fn mode_of(f: &delivery::Fixture, stage: &str) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(f.root.join(".git/hooks").join(stage))
        .unwrap()
        .permissions()
        .mode()
        & 0o777
}

/// Every file under the paths a setup or guard transaction may write, with its
/// bytes and mode: a rejected or repeated command must leave all of it equal.
#[cfg(unix)]
fn write_snapshot(root: &std::path::Path) -> std::collections::BTreeMap<String, (Vec<u8>, u32)> {
    use std::os::unix::fs::PermissionsExt;
    fn walk(dir: &std::path::Path, found: &mut std::collections::BTreeMap<String, (Vec<u8>, u32)>) {
        for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, found);
            } else {
                let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o7777;
                found.insert(
                    path.display().to_string(),
                    (fs::read(&path).unwrap_or_default(), mode),
                );
            }
        }
    }
    let mut found = std::collections::BTreeMap::new();
    for dir in [".git/hooks", ".git/specgit-v2", ".git/worktrees"] {
        walk(&root.join(dir), &mut found);
    }
    found
}

/// Run the CLI from `dir`, which may be a linked worktree of the fixture.
#[cfg(unix)]
fn run_in(f: &delivery::Fixture, dir: &std::path::Path, args: &[&str]) -> Value {
    let out = f.command(args).current_dir(dir).output().unwrap();
    let value: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|_| panic!("stdout={:?} stderr={:?}", out.stdout, out.stderr));
    assert_eq!(value["exit"].as_i64(), out.status.code().map(i64::from));
    value
}

#[cfg(unix)]
const SETUP_GUARD: [&str; 5] = ["setup", "--agent", "generic", "--hook-purpose", "guard"];

#[cfg(unix)]
fn doctor_guard(f: &delivery::Fixture, dir: &std::path::Path) -> Value {
    guard_health(&run_in(f, dir, &["doctor", "--offline"]))
}

/// The journal entries of one transaction, found under any custody bucket.
#[cfg(unix)]
fn transaction_entries(root: &std::path::Path, transaction: &str) -> Vec<Value> {
    let found: Vec<_> = journals(root)
        .into_iter()
        .filter(|journal| journal.to_string_lossy().contains(transaction))
        .collect();
    assert_eq!(found.len(), 1, "{transaction}: {found:?}");
    let value: Value = serde_json::from_slice(&fs::read(&found[0]).unwrap()).unwrap();
    value["entries"].as_array().unwrap().clone()
}

#[cfg(unix)]
fn recorded_mode(entries: &[Value], suffix: &str) -> Option<u64> {
    entries
        .iter()
        .find(|entry| entry["path"].as_str().is_some_and(|p| p.ends_with(suffix)))
        .and_then(|entry| entry["after_permissions"]["unix_mode"].as_u64())
}

#[cfg(unix)]
fn transaction_of(report: &Value) -> String {
    report["evidence"]["transaction"]["transaction"]
        .as_str()
        .unwrap_or_else(|| panic!("no transaction: {report}"))
        .to_owned()
}

/// A hook the project already recorded without the owner's execute bit gets that
/// bit from `setup` (a hook with no execute bit becomes 0755) and nothing else.
/// The same transaction rewrites the setup receipt, so ownership is proved again
/// from the new record, and a repeated setup writes nothing.
#[cfg(unix)]
#[test]
fn setup_gives_an_already_recorded_guard_hook_the_owner_bit_and_records_it() {
    for (mode, after) in [
        (0o644, 0o755),
        (0o654, 0o754),
        (0o645, 0o745),
        (0o655, 0o755),
    ] {
        let f = install_recorded_guard(mode);
        let before = doctor_guard(&f, &f.root);
        assert_eq!(before["status"], "unknown", "{mode:o}: {before}");
        assert_ne!(
            before["diagnostic"]["code"], "ownership_conflict",
            "{mode:o}: {before}"
        );
        let applied = f.run(&SETUP_GUARD);
        assert_eq!(applied["exit"], 0, "{mode:o}: {applied}");
        for stage in ["pre-commit", "pre-push"] {
            assert_eq!(mode_of(&f, stage), after, "{mode:o} {stage}");
        }
        let doctor = doctor_guard(&f, &f.root);
        assert_eq!(doctor["status"], "current", "{mode:o}: {doctor}");
        let entries = transaction_entries(&f.root, &transaction_of(&applied));
        assert!(
            entries.iter().any(|entry| entry["path"]
                .as_str()
                .is_some_and(|p| p.ends_with("setup-guard-hooks.json"))),
            "{mode:o}: the receipt must be part of the transaction: {entries:?}"
        );
        for stage in ["pre-commit", "pre-push"] {
            assert_eq!(
                recorded_mode(&entries, &format!(".git/hooks/{stage}")),
                Some(u64::from(after)),
                "{mode:o} {stage}"
            );
        }
        let settled = write_snapshot(&f.root);
        let again = f.run(&SETUP_GUARD);
        assert_eq!(again["exit"], 0, "{mode:o}: {again}");
        assert_eq!(write_snapshot(&f.root), settled, "{mode:o}");
        assert_eq!(doctor_guard(&f, &f.root)["status"], "current", "{mode:o}");
    }
}

/// Only one hook may lack the owner's bit: that hook alone is changed.
#[cfg(unix)]
#[test]
fn setup_regrants_only_the_recorded_hook_that_lacks_the_owner_bit() {
    let f = install_recorded_guard(0o755);
    assert!(set_recorded_hook_mode(&f.root, "pre-push", 0o654) > 0);
    let before = doctor_guard(&f, &f.root);
    assert_eq!(before["status"], "unknown", "{before}");
    assert_ne!(
        before["diagnostic"]["code"], "ownership_conflict",
        "{before}"
    );
    let applied = f.run(&SETUP_GUARD);
    assert_eq!(applied["exit"], 0, "{applied}");
    assert_eq!(mode_of(&f, "pre-commit"), 0o755);
    assert_eq!(mode_of(&f, "pre-push"), 0o754);
    assert_eq!(doctor_guard(&f, &f.root)["status"], "current");
    let entries = transaction_entries(&f.root, &transaction_of(&applied));
    assert_eq!(
        recorded_mode(&entries, ".git/hooks/pre-push"),
        Some(0o754),
        "{entries:?}"
    );
    let untouched = entries
        .iter()
        .find(|entry| {
            entry["path"]
                .as_str()
                .is_some_and(|p| p.ends_with(".git/hooks/pre-commit"))
        })
        .unwrap();
    assert_eq!(
        untouched["permissions"], untouched["after_permissions"],
        "the hook that already had the owner's bit keeps its mode: {entries:?}"
    );
    let settled = write_snapshot(&f.root);
    assert_eq!(f.run(&SETUP_GUARD)["exit"], 0);
    assert_eq!(write_snapshot(&f.root), settled);
}

/// A record that lacks the owner's bit and a file that already has it differ, so
/// setup refuses without writing; undoing the `chmod u+x` makes the ordinary
/// setup work again.
#[cfg(unix)]
#[test]
fn setup_refuses_a_hand_edited_mode_and_works_again_once_it_is_undone() {
    use std::os::unix::fs::PermissionsExt;
    for mode in [0o654, 0o645, 0o655] {
        let f = install_recorded_guard(mode);
        for stage in ["pre-commit", "pre-push"] {
            let hook = f.root.join(".git/hooks").join(stage);
            fs::set_permissions(&hook, fs::Permissions::from_mode(mode | 0o100)).unwrap();
        }
        let conflict = doctor_guard(&f, &f.root);
        assert_eq!(
            conflict["diagnostic"]["code"], "ownership_conflict",
            "{mode:o}: {conflict}"
        );
        let snapshot = write_snapshot(&f.root);
        let refused = f.run(&SETUP_GUARD);
        assert_ne!(refused["exit"], 0, "{mode:o}: {refused}");
        assert!(
            refused.to_string().contains("ownership_conflict"),
            "{mode:o}: {refused}"
        );
        assert_eq!(write_snapshot(&f.root), snapshot, "{mode:o}");

        for stage in ["pre-commit", "pre-push"] {
            let hook = f.root.join(".git/hooks").join(stage);
            fs::set_permissions(&hook, fs::Permissions::from_mode(mode)).unwrap();
        }
        let repaired = f.run(&SETUP_GUARD);
        assert_eq!(repaired["exit"], 0, "{mode:o}: {repaired}");
        assert_eq!(
            doctor_guard(&f, &f.root)["status"],
            "current",
            "{mode:o}: {repaired}"
        );
        for stage in ["pre-commit", "pre-push"] {
            assert_eq!(mode_of(&f, stage), mode | 0o100, "{mode:o} {stage}");
        }
    }
}

/// Any other difference between the record and the file still refuses, with no
/// write: the proof is never relaxed to reach the regrant.
#[cfg(unix)]
#[test]
fn setup_refuses_every_other_mode_difference_without_writing() {
    use std::os::unix::fs::PermissionsExt;
    for (recorded, file) in [
        (0o654, 0o614),
        (0o654, 0o656),
        (0o654, 0o674),
        (0o654, 0o754),
        (0o755, 0o654),
        (0o755, 0o644),
    ] {
        let f = install_recorded_guard(recorded);
        let hook = f.root.join(".git/hooks/pre-push");
        fs::set_permissions(&hook, fs::Permissions::from_mode(file)).unwrap();
        let snapshot = write_snapshot(&f.root);
        let refused = f.run(&SETUP_GUARD);
        assert_ne!(refused["exit"], 0, "{recorded:o}/{file:o}: {refused}");
        assert!(
            refused.to_string().contains("ownership_conflict"),
            "{recorded:o}/{file:o}: {refused}"
        );
        assert_eq!(write_snapshot(&f.root), snapshot, "{recorded:o}/{file:o}");
    }
}

/// A guard installed with `guard --install` has no permission proof, so a record
/// without the owner's bit needs no detour: installing adds the bit and records
/// it, and a plain `chmod u+x` is enough because the receipt does not carry the
/// mode. This pins the behaviour the remedy text promises for that guard.
#[cfg(unix)]
#[test]
fn an_independent_guard_recorded_without_the_owner_bit_is_repaired_directly() {
    use std::os::unix::fs::PermissionsExt;
    let independent = || {
        let f = delivery::Fixture::new("github");
        fs::create_dir_all(f.root.join(".git/hooks")).unwrap();
        for stage in ["pre-commit", "pre-push"] {
            fs::write(
                f.root.join(".git/hooks").join(stage),
                "#!/bin/sh\necho own\n",
            )
            .unwrap();
        }
        guard(&f, "--install");
        for stage in ["pre-commit", "pre-push"] {
            assert!(set_recorded_hook_mode(&f.root, stage, 0o654) > 0);
        }
        let before = doctor_guard(&f, &f.root);
        assert_eq!(before["status"], "unknown", "{before}");
        assert!(
            before["diagnostic"]["message"]
                .as_str()
                .unwrap()
                .contains("group or other users"),
            "{before}"
        );
        f
    };

    // `guard --install` adds the owner's bit and records it.
    let f = independent();
    let installed = guard(&f, "--install");
    assert_eq!(installed["transaction"]["changes"], 2, "{installed}");
    for stage in ["pre-commit", "pre-push"] {
        assert_eq!(mode_of(&f, stage), 0o754, "{stage}");
    }
    assert_eq!(doctor_guard(&f, &f.root)["status"], "current");
    let settled = write_snapshot(&f.root);
    assert_eq!(guard(&f, "--install")["transaction"]["changes"], 0);
    assert_eq!(write_snapshot(&f.root), settled);

    // Only `chmod u+x`: the record keeps 0654 and doctor is still current.
    let f = independent();
    for stage in ["pre-commit", "pre-push"] {
        let hook = f.root.join(".git/hooks").join(stage);
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o754)).unwrap();
    }
    let check = doctor_guard(&f, &f.root);
    assert_eq!(check["status"], "current", "{check}");
    assert_eq!(guard(&f, "--install")["transaction"]["changes"], 0);
    assert_eq!(doctor_guard(&f, &f.root)["status"], "current");
}

/// A recorded hook without the owner's bit in a repository with a linked
/// worktree that borrowed the owner's guard.
#[cfg(unix)]
fn owner_with_borrower(mode: u32) -> (delivery::Fixture, tempfile::TempDir, std::path::PathBuf) {
    let f = install_recorded_guard(0o755);
    let (parent, sibling) = add_linked_worktree(&f.root, "linked");
    let borrowed = run_in(&f, &sibling, &SETUP_GUARD);
    assert_eq!(borrowed["exit"], 0, "{borrowed}");
    for stage in ["pre-commit", "pre-push"] {
        assert!(set_recorded_hook_mode(&f.root, stage, mode) > 0);
    }
    (f, parent, sibling)
}

#[cfg(unix)]
const REMOVE_GUARD: [&str; 5] = [
    "setup",
    "--agent",
    "generic",
    "--remove-hook-purpose",
    "guard",
];

/// What `doctor` reports in a worktree that borrows a guard whose hooks Git can run.
#[cfg(unix)]
fn healthy_borrower_guard_check() -> Value {
    let (f, _parent, sibling) = owner_with_borrower(0o755);
    doctor_guard(&f, &sibling)
}

/// The owner repairs the guard that a linked worktree borrows; the borrower
/// keeps working and may borrow again afterwards.
#[cfg(unix)]
#[test]
fn setup_in_the_owner_worktree_regrants_a_guard_that_a_linked_worktree_borrows() {
    for (mode, after) in [(0o654, 0o754), (0o644, 0o755)] {
        let (f, _parent, sibling) = owner_with_borrower(mode);
        // The borrower's Git skips the shared hook too: it reports what the owner does.
        let borrower_before = doctor_guard(&f, &sibling);
        assert_eq!(borrower_before["status"], "unknown", "{borrower_before}");
        assert_ne!(
            borrower_before["diagnostic"]["code"], "ownership_conflict",
            "{borrower_before}"
        );
        let owner = doctor_guard(&f, &f.root);
        assert_eq!(owner["status"], "unknown", "{mode:o}: {owner}");
        assert_ne!(owner["diagnostic"]["code"], "ownership_conflict", "{owner}");
        // A borrower cannot adopt a hook its owner cannot run.
        let refused = run_in(&f, &sibling, &SETUP_GUARD);
        assert_ne!(refused["exit"], 0, "{mode:o}: {refused}");

        let applied = f.run(&SETUP_GUARD);
        assert_eq!(applied["exit"], 0, "{mode:o}: {applied}");
        for stage in ["pre-commit", "pre-push"] {
            assert_eq!(mode_of(&f, stage), after, "{mode:o} {stage}");
        }
        assert_eq!(doctor_guard(&f, &f.root)["status"], "current", "{mode:o}");
        // Once the owner repairs the hook, the borrower is back to its healthy report.
        assert_eq!(
            doctor_guard(&f, &sibling),
            healthy_borrower_guard_check(),
            "{mode:o}"
        );
        let borrowed = run_in(&f, &sibling, &SETUP_GUARD);
        assert_eq!(borrowed["exit"], 0, "{mode:o}: {borrowed}");
        let settled = write_snapshot(&f.root);
        assert_eq!(f.run(&SETUP_GUARD)["exit"], 0);
        assert_eq!(write_snapshot(&f.root), settled, "{mode:o}");
    }
}

/// A linked worktree that borrows the owner's guard runs the same shared hook, so
/// `doctor` there judges it like the owner's does and points at the owner's
/// worktree for the repair. It writes nothing, and the owner's report is unchanged.
#[cfg(unix)]
#[test]
fn doctor_in_a_borrowing_worktree_reports_a_shared_hook_git_would_skip() {
    for mode in [0o644, 0o654, 0o645, 0o655] {
        let (f, _parent, sibling) = owner_with_borrower(mode);
        // The linked worktree's `.git` is a file: its private state lives under
        // the owner's `.git/worktrees`, which this snapshot already covers.
        let before = write_snapshot(&f.root);
        let owner = doctor_guard(&f, &f.root);
        let borrower = doctor_guard(&f, &sibling);
        assert_eq!(write_snapshot(&f.root), before, "{mode:o}: doctor wrote");
        assert_eq!(borrower["status"], "unknown", "{mode:o}: {borrower}");
        let diagnostic = &borrower["diagnostic"];
        assert_eq!(
            diagnostic["code"], "evidence_rejected",
            "{mode:o}: {borrower}"
        );
        assert_eq!(
            diagnostic["message"], owner["diagnostic"]["message"],
            "{mode:o}: the borrower names what the owner names"
        );
        let remedy = diagnostic["remedy"].as_str().unwrap();
        assert!(
            remedy.contains("specgit setup --hook-purpose guard"),
            "{mode:o}: {remedy}"
        );
        assert!(
            remedy.contains(f.root.to_str().unwrap()),
            "{mode:o}: the remedy names the owner's worktree: {remedy}"
        );
        // Owner and borrower are given one remedy, naming the owner's worktree.
        assert_eq!(
            diagnostic["remedy"], owner["diagnostic"]["remedy"],
            "{mode:o}: {owner}"
        );
    }
}

/// A shared hook whose shebang Git cannot use is reported by `doctor` in a
/// borrowing worktree as the owner's `doctor` reports it: the same unknown
/// finding and exit code, a remedy pointing at the owner's worktree, and no write.
#[cfg(unix)]
#[test]
fn doctor_in_a_borrowing_worktree_reports_a_shared_hook_with_an_unsupported_shebang() {
    for (shebang, first) in [
        ("#!/usr/bin/python3", "pre-commit"),
        ("#!/usr/bin/env node", "pre-push"),
        ("", "pre-commit"),
    ] {
        let (f, _parent, sibling) = owner_with_borrower(0o755);
        let healthy = doctor_guard(&f, &sibling);
        let path = f.root.join(".git/hooks").join(first);
        let script = fs::read_to_string(&path).unwrap();
        let body = script.split_once('\n').unwrap().1;
        let edited = if shebang.is_empty() {
            body.to_string()
        } else {
            format!("{shebang}\n{body}")
        };
        fs::write(&path, &edited).unwrap();
        let before = write_snapshot(&f.root);
        let owner = run_in(&f, &f.root, &["doctor", "--offline"]);
        let borrower = run_in(&f, &sibling, &["doctor", "--offline"]);
        assert_eq!(write_snapshot(&f.root), before, "{shebang}: doctor wrote");
        assert_eq!(owner["exit"], 1, "{shebang}: {owner}");
        assert_eq!(borrower["exit"], owner["exit"], "{shebang}: {borrower}");
        let owner = guard_health(&owner);
        let borrower = guard_health(&borrower);
        assert_eq!(owner["diagnostic"]["code"], "evidence_rejected", "{owner}");
        assert_eq!(borrower["status"], "unknown", "{shebang}: {borrower}");
        let diagnostic = &borrower["diagnostic"];
        assert_eq!(
            diagnostic["code"], "evidence_rejected",
            "{shebang}: {borrower}"
        );
        assert_eq!(
            diagnostic["message"], owner["diagnostic"]["message"],
            "{shebang}: the borrower names what the owner names"
        );
        let remedy = diagnostic["remedy"].as_str().unwrap();
        assert!(
            remedy.contains(f.root.to_str().unwrap()),
            "{shebang}: the remedy names the owner's worktree: {remedy}"
        );
        assert_eq!(
            diagnostic["remedy"], owner["diagnostic"]["remedy"],
            "{shebang}: {owner}"
        );
        let message = diagnostic["message"].as_str().unwrap();
        assert!(
            message.contains(first)
                && message.contains(f.root.join(".git/hooks").join(first).to_str().unwrap()),
            "{shebang}: the message names the stage and the hook path: {message}"
        );
        // With the shebang back, the borrower is as healthy as before.
        fs::write(&path, &script).unwrap();
        assert_eq!(doctor_guard(&f, &sibling), healthy, "{shebang}");
    }
}

/// A hook that fails both checks is reported for its shebang first, as the
/// owner's `doctor` does.
#[cfg(unix)]
#[test]
fn doctor_in_a_borrowing_worktree_checks_the_shebang_before_the_execute_bit() {
    let (f, _parent, sibling) = owner_with_borrower(0o644);
    let path = f.root.join(".git/hooks/pre-commit");
    let script = fs::read_to_string(&path).unwrap();
    fs::write(
        &path,
        format!("#!/usr/bin/python3\n{}", script.split_once('\n').unwrap().1),
    )
    .unwrap();
    let owner = doctor_guard(&f, &f.root);
    let borrower = doctor_guard(&f, &sibling);
    assert_eq!(borrower["status"], "unknown", "{borrower}");
    assert_eq!(
        borrower["diagnostic"]["message"], owner["diagnostic"]["message"],
        "{borrower} / {owner}"
    );
    assert!(
        borrower["diagnostic"]["message"]
            .as_str()
            .unwrap()
            .contains("not a supported shell script"),
        "{borrower}"
    );
}

/// A shared hook that lost its managed block, or the hook file itself, is what
/// the owner's `doctor` reports: the guard no longer runs in either worktree.
/// The borrower names the owner's worktree and the hook, writes nothing, and is
/// healthy again once the hook is restored.
#[cfg(unix)]
#[test]
fn doctor_in_a_borrowing_worktree_reports_a_shared_hook_without_its_guard_block() {
    for removal in ["block", "file"] {
        let (f, _parent, sibling) = owner_with_borrower(0o755);
        let healthy = doctor_guard(&f, &sibling);
        let path = f.root.join(".git/hooks/pre-push");
        let script = fs::read_to_string(&path).unwrap();
        let mode = mode_of(&f, "pre-push");
        if removal == "block" {
            let kept: Vec<&str> = script
                .lines()
                .take_while(|line| !line.contains("specgit-v2:pre-push:start"))
                .collect();
            fs::write(&path, format!("{}\n", kept.join("\n"))).unwrap();
        } else {
            fs::remove_file(&path).unwrap();
        }
        let before = write_snapshot(&f.root);
        let owner = doctor_guard(&f, &f.root);
        let borrower = doctor_guard(&f, &sibling);
        assert_eq!(write_snapshot(&f.root), before, "{removal}: doctor wrote");
        assert_eq!(borrower["status"], "unknown", "{removal}: {borrower}");
        assert_eq!(
            borrower["diagnostic"]["code"], "evidence_rejected",
            "{removal}: {borrower}"
        );
        assert_eq!(
            borrower["diagnostic"], owner["diagnostic"],
            "{removal}: the borrower reports what the owner reports"
        );
        let diagnostic = &borrower["diagnostic"];
        let message = diagnostic["message"].as_str().unwrap();
        let remedy = diagnostic["remedy"].as_str().unwrap();
        assert!(
            message.contains(path.to_str().unwrap()) && message.contains("pre-push"),
            "{removal}: {message}"
        );
        assert!(
            remedy.contains(f.root.to_str().unwrap()) && remedy.contains(path.to_str().unwrap()),
            "{removal}: the remedy names the owner's worktree and the hook: {remedy}"
        );
        // Restoring the hook returns the borrower to its healthy report.
        fs::write(&path, &script).unwrap();
        fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(mode)).unwrap();
        assert_eq!(doctor_guard(&f, &sibling), healthy, "{removal}");
    }
}

/// A linked worktree's setup refuses to borrow a shared hook whose shebang
/// `doctor` would reject, even when the interpreter's name contains `sh`.
#[cfg(unix)]
#[test]
fn setup_refuses_to_borrow_a_shared_hook_with_an_unsupported_shebang() {
    for shebang in ["#!/bin/dash", "#!/usr/bin/fish", "#!/bin/sh -- x"] {
        let f = install_recorded_guard(0o755);
        let path = f.root.join(".git/hooks/pre-commit");
        let script = fs::read_to_string(&path).unwrap();
        fs::write(
            &path,
            format!("{shebang}\n{}", script.split_once('\n').unwrap().1),
        )
        .unwrap();
        let (_parent, sibling) = add_linked_worktree(&f.root, "linked");
        let before = write_snapshot(&f.root);
        let refused = run_in(&f, &sibling, &SETUP_GUARD);
        assert_ne!(refused["exit"], 0, "{shebang}: {refused}");
        // Refused by the borrow check itself, not by some unrelated failure.
        let diagnostic = &refused["diagnostics"][0];
        assert_eq!(
            diagnostic["code"], "evidence_rejected",
            "{shebang}: {refused}"
        );
        // The same finding `doctor` gives for the shared hook, not a generic refusal.
        let owner = doctor_guard(&f, &f.root);
        assert_eq!(
            diagnostic["message"], owner["diagnostic"]["message"],
            "{shebang}: {refused}"
        );
        assert_eq!(
            diagnostic["remedy"], owner["diagnostic"]["remedy"],
            "{shebang}: {refused}"
        );
        assert!(
            diagnostic["message"]
                .as_str()
                .unwrap()
                .contains(f.root.join(".git/hooks/pre-commit").to_str().unwrap()),
            "{shebang}: {refused}"
        );
        assert_eq!(write_snapshot(&f.root), before, "{shebang}: setup wrote");
    }
}

/// A setup that refreshes its own guard after a recorded hook file was deleted
/// reports the missing file as `doctor` does, not as a hook without a shebang,
/// and writes nothing.
#[cfg(unix)]
#[test]
fn setup_refresh_reports_a_deleted_recorded_hook_as_doctor_does() {
    let f = install_recorded_guard(0o755);
    let path = f.root.join(".git/hooks/pre-commit");
    fs::remove_file(&path).unwrap();
    let before = write_snapshot(&f.root);
    let refused = run_in(&f, &f.root, &SETUP_GUARD);
    assert_ne!(refused["exit"], 0, "{refused}");
    let diagnostic = &refused["diagnostics"][0];
    assert_eq!(diagnostic["code"], "evidence_rejected", "{refused}");
    let owner = doctor_guard(&f, &f.root);
    assert_eq!(
        diagnostic["message"], owner["diagnostic"]["message"],
        "{refused}"
    );
    assert_eq!(
        diagnostic["remedy"], owner["diagnostic"]["remedy"],
        "{refused}"
    );
    let message = diagnostic["message"].as_str().unwrap();
    assert!(
        message.contains("does not exist") && message.contains(path.to_str().unwrap()),
        "{refused}"
    );
    assert_eq!(write_snapshot(&f.root), before, "setup wrote");
}

/// A linked worktree's setup that would borrow a guard whose shared hook lost
/// its block or file, while the owner's record still names it, returns the
/// finding `doctor` reports there (`evidence_rejected`), not a generic refusal,
/// whichever of the two hooks is damaged, and writes nothing. With both hooks
/// damaged it used to install a guard of its own over the recorded hooks.
#[cfg(unix)]
#[test]
fn setup_in_a_borrowing_worktree_reports_a_damaged_shared_hook_as_doctor_does() {
    for stages in [
        &["pre-commit"][..],
        &["pre-push"],
        &["pre-commit", "pre-push"],
    ] {
        for damage in ["block", "file"] {
            let (f, _parent, sibling) = owner_with_borrower(0o755);
            let stage = stages.join("+");
            // `doctor` and setup report the first damaged hook.
            let path = f.root.join(".git/hooks").join(stages[0]);
            for damaged in stages {
                let damaged = f.root.join(".git/hooks").join(damaged);
                if damage == "block" {
                    fs::write(&damaged, "#!/bin/sh\necho kept\n").unwrap();
                    fs::set_permissions(
                        &damaged,
                        std::os::unix::fs::PermissionsExt::from_mode(0o755),
                    )
                    .unwrap();
                } else {
                    fs::remove_file(&damaged).unwrap();
                }
            }
            let before = write_snapshot(&f.root);
            let check = doctor_guard(&f, &sibling);
            assert_eq!(check["status"], "unknown", "{stage} {damage}: {check}");
            assert_eq!(
                check["diagnostic"]["code"], "evidence_rejected",
                "{stage} {damage}: {check}"
            );
            let refused = run_in(&f, &sibling, &SETUP_GUARD);
            assert_eq!(refused["exit"], 1, "{stage} {damage}: {refused}");
            let diagnostic = &refused["diagnostics"][0];
            assert_eq!(
                diagnostic["code"], "evidence_rejected",
                "{stage} {damage}: {refused}"
            );
            assert_eq!(
                diagnostic["message"], check["diagnostic"]["message"],
                "{stage} {damage}: {refused}"
            );
            assert_eq!(
                diagnostic["remedy"], check["diagnostic"]["remedy"],
                "{stage} {damage}: {refused}"
            );
            assert!(
                diagnostic["message"]
                    .as_str()
                    .unwrap()
                    .contains(path.to_str().unwrap()),
                "{stage} {damage}: {refused}"
            );
            assert_eq!(
                write_snapshot(&f.root),
                before,
                "{stage} {damage}: setup wrote"
            );
        }
    }
}

/// A setup that refreshes its own guard reports a recorded hook that lost its
/// managed block, or is not valid UTF-8, as `doctor` does, not with the generic
/// Issue-selection remedy, and writes nothing.
#[cfg(unix)]
#[test]
fn setup_refresh_reports_a_damaged_recorded_hook_as_doctor_does() {
    for stage in ["pre-commit", "pre-push"] {
        for (damage, contents, expected) in [
            (
                "block",
                b"#!/bin/sh\necho kept\n".to_vec(),
                "managed block exactly once",
            ),
            ("utf8", b"#!/bin/sh\n\xff\n".to_vec(), "not valid UTF-8"),
        ] {
            let f = install_recorded_guard(0o755);
            let path = f.root.join(".git/hooks").join(stage);
            fs::write(&path, contents).unwrap();
            let before = write_snapshot(&f.root);
            let refused = run_in(&f, &f.root, &SETUP_GUARD);
            assert_eq!(refused["exit"], 1, "{stage} {damage}: {refused}");
            let diagnostic = &refused["diagnostics"][0];
            assert_eq!(
                diagnostic["code"], "evidence_rejected",
                "{stage} {damage}: {refused}"
            );
            let owner = doctor_guard(&f, &f.root);
            assert_eq!(
                diagnostic["message"], owner["diagnostic"]["message"],
                "{stage} {damage}: {refused}"
            );
            assert_eq!(
                diagnostic["remedy"], owner["diagnostic"]["remedy"],
                "{stage} {damage}: {refused}"
            );
            let message = diagnostic["message"].as_str().unwrap();
            assert!(
                message.contains(expected) && message.contains(path.to_str().unwrap()),
                "{stage} {damage}: {refused}"
            );
            assert_eq!(
                write_snapshot(&f.root),
                before,
                "{stage} {damage}: setup wrote"
            );
        }
    }
}

/// A borrower whose other shared hook no longer matches the owner's record still
/// reports `ownership_conflict`, even when the first hook is not runnable.
#[cfg(unix)]
#[test]
fn doctor_in_a_borrowing_worktree_reports_an_unproved_hook_before_a_skipped_one() {
    let (f, _parent, sibling) = owner_with_borrower(0o644);
    let push = f.root.join(".git/hooks/pre-push");
    let script = fs::read_to_string(&push).unwrap();
    // A duplicated block is no longer the owner's recorded hook.
    fs::write(&push, format!("{script}{script}")).unwrap();
    let borrower = doctor_guard(&f, &sibling);
    assert_eq!(borrower["status"], "unknown", "{borrower}");
    assert_eq!(
        borrower["diagnostic"]["code"], "ownership_conflict",
        "{borrower}"
    );
}

/// With the hooks runnable the borrower reports what it did before, and a
/// repository without a guard is unaffected.
#[cfg(unix)]
#[test]
fn doctor_in_a_borrowing_worktree_is_unchanged_while_the_hook_is_runnable() {
    for mode in [0o744, 0o755, 0o775] {
        let (f, _parent, sibling) = owner_with_borrower(mode);
        let borrower = doctor_guard(&f, &sibling);
        // A borrower has no guard selection of its own: the hooks it runs are
        // reported as installed elsewhere, exactly as before.
        assert_eq!(borrower["status"], "not_selected", "{mode:o}: {borrower}");
        assert!(
            borrower.get("diagnostic").is_none_or(Value::is_null),
            "{borrower}"
        );
        assert_eq!(doctor_guard(&f, &f.root)["status"], "current", "{mode:o}");
    }
    let f = delivery::Fixture::new("github");
    let (_parent, sibling) = add_linked_worktree(&f.root, "linked");
    for dir in [&f.root, &sibling] {
        let check = doctor_guard(&f, dir);
        assert_ne!(check["status"], "unknown", "{check}");
        assert!(
            check.get("diagnostic").is_none_or(Value::is_null),
            "{check}"
        );
    }
}

/// A guard installed with `guard --install` and borrowed by a linked worktree is
/// judged the same way, and the owner's `chmod u+x` clears the borrower's report.
#[cfg(unix)]
#[test]
fn doctor_in_a_borrowing_worktree_follows_an_independent_guard() {
    use std::os::unix::fs::PermissionsExt;
    let f = delivery::Fixture::new("github");
    fs::create_dir_all(f.root.join(".git/hooks")).unwrap();
    for stage in ["pre-commit", "pre-push"] {
        fs::write(
            f.root.join(".git/hooks").join(stage),
            "#!/bin/sh\necho own\n",
        )
        .unwrap();
    }
    guard(&f, "--install");
    let (_parent, sibling) = add_linked_worktree(&f.root, "linked");
    let healthy = doctor_guard(&f, &sibling);
    assert_ne!(healthy["status"], "unknown", "{healthy}");
    for stage in ["pre-commit", "pre-push"] {
        let hook = f.root.join(".git/hooks").join(stage);
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o654)).unwrap();
    }
    // The borrower's private state lives under the owner's `.git/worktrees`.
    let before = write_snapshot(&f.root);
    let borrower = doctor_guard(&f, &sibling);
    assert_eq!(write_snapshot(&f.root), before);
    assert_eq!(borrower["status"], "unknown", "{borrower}");
    assert_eq!(
        borrower["diagnostic"]["code"], "evidence_rejected",
        "{borrower}"
    );
    assert_eq!(doctor_guard(&f, &f.root)["status"], "unknown");
    for stage in ["pre-commit", "pre-push"] {
        let hook = f.root.join(".git/hooks").join(stage);
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o754)).unwrap();
    }
    assert_eq!(doctor_guard(&f, &sibling), healthy);
    assert_eq!(doctor_guard(&f, &f.root)["status"], "current");
}

/// Removing the guard purpose while a linked worktree still uses it moves the
/// record into shared custody. The hooks stay, and the retirement already gives a
/// hook without the owner's bit that bit and records it with the custody.
#[cfg(unix)]
#[test]
fn removing_the_purpose_into_shared_custody_regrants_the_hooks_it_retains() {
    for (mode, after) in [(0o654, 0o754), (0o644, 0o755)] {
        let (f, _parent, sibling) = owner_with_borrower(mode);
        let removed = f.run(&REMOVE_GUARD);
        assert_eq!(removed["exit"], 0, "{mode:o}: {removed}");
        assert_eq!(
            removed["evidence"]["native_guard"]["ownership"], "shared_custody",
            "{mode:o}: {removed}"
        );
        for stage in ["pre-commit", "pre-push"] {
            assert_eq!(mode_of(&f, stage), after, "{mode:o} {stage}");
        }
        for dir in [&f.root, &sibling] {
            let check = doctor_guard(&f, dir);
            assert_eq!(check["status"], "current", "{mode:o}: {check}");
        }
        for dir in [&sibling, &f.root] {
            assert_eq!(run_in(&f, dir, &SETUP_GUARD)["exit"], 0, "{mode:o}");
        }
        for dir in [&f.root, &sibling] {
            assert_eq!(doctor_guard(&f, dir)["status"], "current", "{mode:o}");
        }
        for stage in ["pre-commit", "pre-push"] {
            assert_eq!(mode_of(&f, stage), after, "{mode:o} {stage}");
        }
    }
}

/// Custody retained by an earlier version already records the old mode: setup
/// from the borrower or from the former owner repairs it in the shared bucket.
#[cfg(unix)]
#[test]
fn setup_regrants_hooks_that_shared_custody_recorded_without_the_owner_bit() {
    for (mode, after) in [(0o654, 0o754), (0o644, 0o755)] {
        for borrower_first in [true, false] {
            let label = format!("{mode:o} borrower_first={borrower_first}");
            let (f, _parent, sibling) = owner_with_borrower(0o755);
            let removed = f.run(&REMOVE_GUARD);
            assert_eq!(
                removed["evidence"]["native_guard"]["ownership"], "shared_custody",
                "{label}: {removed}"
            );
            for stage in ["pre-commit", "pre-push"] {
                assert!(set_recorded_hook_mode(&f.root, stage, mode) > 0);
            }
            for dir in [&f.root, &sibling] {
                let check = doctor_guard(&f, dir);
                assert_eq!(check["status"], "unknown", "{label}: {check}");
                assert_ne!(check["diagnostic"]["code"], "ownership_conflict", "{check}");
            }
            let order = if borrower_first {
                [&sibling, &f.root]
            } else {
                [&f.root, &sibling]
            };
            let first = run_in(&f, order[0], &SETUP_GUARD);
            assert_eq!(first["exit"], 0, "{label}: {first}");
            for stage in ["pre-commit", "pre-push"] {
                assert_eq!(mode_of(&f, stage), after, "{label} {stage}");
            }
            let transaction = transaction_of(&first);
            let journal = journals(&f.root)
                .into_iter()
                .find(|j| j.to_string_lossy().contains(&transaction))
                .unwrap();
            assert!(
                journal.to_string_lossy().contains("shared-setup-guard"),
                "{label}: {journal:?}"
            );
            let entries = transaction_entries(&f.root, &transaction);
            assert!(
                entries.iter().any(|entry| entry["path"]
                    .as_str()
                    .is_some_and(|p| p.ends_with("setup-guard-hooks.json"))),
                "{label}: {entries:?}"
            );
            for dir in [&f.root, &sibling] {
                let check = doctor_guard(&f, dir);
                assert_eq!(check["status"], "current", "{label}: {check}");
            }
            let second = run_in(&f, order[1], &SETUP_GUARD);
            assert_eq!(second["exit"], 0, "{label}: {second}");
            for dir in [&f.root, &sibling] {
                assert_eq!(doctor_guard(&f, dir)["status"], "current", "{label}");
            }
            for stage in ["pre-commit", "pre-push"] {
                assert_eq!(mode_of(&f, stage), after, "{label} {stage}");
            }
        }
    }
}

/// Rolling the regrant back restores the earlier mode and the earlier record
/// together, so the guard is back at "not runnable" (not a conflict) and the same
/// setup works again.
#[cfg(unix)]
#[test]
fn rolling_back_a_regrant_restores_mode_and_record_together() {
    for mode in [0o654, 0o644] {
        // One worktree.
        let f = install_recorded_guard(mode);
        let applied = f.run(&SETUP_GUARD);
        assert_eq!(applied["exit"], 0, "{mode:o}: {applied}");
        let rolled = f.run(&["setup", "--rollback", &transaction_of(&applied)]);
        assert_eq!(rolled["exit"], 0, "{mode:o}: {rolled}");
        for stage in ["pre-commit", "pre-push"] {
            assert_eq!(mode_of(&f, stage), mode, "{mode:o} {stage}");
        }
        let check = doctor_guard(&f, &f.root);
        assert_eq!(check["status"], "unknown", "{mode:o}: {check}");
        assert_ne!(check["diagnostic"]["code"], "ownership_conflict", "{check}");
        assert_eq!(f.run(&SETUP_GUARD)["exit"], 0, "{mode:o}");
        assert_eq!(doctor_guard(&f, &f.root)["status"], "current", "{mode:o}");

        // Shared custody, rolled back from the worktree that applied it.
        let (f, _parent, sibling) = owner_with_borrower(0o755);
        assert_eq!(f.run(&REMOVE_GUARD)["exit"], 0);
        for stage in ["pre-commit", "pre-push"] {
            assert!(set_recorded_hook_mode(&f.root, stage, mode) > 0);
        }
        let applied = run_in(&f, &sibling, &SETUP_GUARD);
        assert_eq!(applied["exit"], 0, "{mode:o}: {applied}");
        let rolled = run_in(
            &f,
            &sibling,
            &["setup", "--rollback", &transaction_of(&applied)],
        );
        assert_eq!(rolled["exit"], 0, "{mode:o}: {rolled}");
        for stage in ["pre-commit", "pre-push"] {
            assert_eq!(mode_of(&f, stage), mode, "{mode:o} {stage}");
        }
        for dir in [&f.root, &sibling] {
            let check = doctor_guard(&f, dir);
            assert_eq!(check["status"], "unknown", "{mode:o}: {check}");
            assert_ne!(check["diagnostic"]["code"], "ownership_conflict", "{check}");
        }
        assert_eq!(run_in(&f, &f.root, &SETUP_GUARD)["exit"], 0, "{mode:o}");
        for dir in [&f.root, &sibling] {
            assert_eq!(doctor_guard(&f, dir)["status"], "current", "{mode:o}");
        }
    }
}

/// A preview reports the regrant and writes nothing.
#[cfg(unix)]
#[test]
fn a_dry_run_reports_the_regrant_without_writing() {
    let f = install_recorded_guard(0o654);
    let snapshot = write_snapshot(&f.root);
    let mut args = SETUP_GUARD.to_vec();
    args.push("--dry-run");
    let preview = f.run(&args);
    assert_eq!(preview["exit"], 0, "{preview}");
    let text = preview.to_string();
    for name in ["pre-commit", "pre-push", "setup-guard-hooks.json"] {
        assert!(text.contains(name), "{name}: {preview}");
    }
    assert_eq!(write_snapshot(&f.root), snapshot);
    for stage in ["pre-commit", "pre-push"] {
        assert_eq!(mode_of(&f, stage), 0o654);
    }
}

/// A chmod between planning and the locked write is a concurrent edit: setup
/// refuses and writes nothing, whatever mode the other process left.
#[cfg(unix)]
#[test]
fn a_chmod_between_planning_and_writing_is_a_concurrent_edit() {
    use std::os::unix::fs::PermissionsExt;
    use std::process::Stdio;
    for racing in [0o754, 0o644, 0o655] {
        let f = install_recorded_guard(0o654);
        let native = f.root.join(".git/specgit-v2/native-guard-lock");
        let held = specgit::assets::AssetStore::lock(
            &native,
            std::slice::from_ref(&native),
            Duration::from_secs(5),
        )
        .unwrap();
        let ready = f.root.parent().unwrap().join("regrant-planned");
        let mut child = f
            .feature_command(&SETUP_GUARD)
            .env("SPECGIT_FIXTURE_SETUP_PLAN_READY", &ready)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ready.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        if !ready.exists() {
            // Do not leave the setup running to write once the lock is released.
            let _ = child.kill();
            let _ = child.wait();
        }
        assert!(ready.exists(), "setup did not finish planning");
        let hook = f.root.join(".git/hooks/pre-push");
        fs::set_permissions(&hook, fs::Permissions::from_mode(racing)).unwrap();
        let raced = write_snapshot(&f.root);
        drop(held);
        let output = child.wait_with_output().unwrap();
        let report: Value = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|_| panic!("{racing:o}: {output:?}"));
        assert_ne!(report["exit"], 0, "{racing:o}: {report}");
        assert!(
            report.to_string().contains("concurrent_edit"),
            "{racing:o}: {report}"
        );
        assert_eq!(write_snapshot(&f.root), raced, "{racing:o}");
        assert_eq!(mode_of(&f, "pre-commit"), 0o654, "{racing:o}");
        assert_eq!(mode_of(&f, "pre-push"), racing, "{racing:o}");
    }
}

/// When the record holds the owner's bit and the file was changed afterwards,
/// restoring the recorded mode (`chmod u+x` or the exact record) is enough.
#[cfg(unix)]
#[test]
fn restoring_a_recorded_mode_repairs_a_changed_guard_hook() {
    use std::os::unix::fs::PermissionsExt;
    let f = delivery::Fixture::new("github");
    let installed = f.run(&["setup", "--agent", "generic", "--hook-purpose", "guard"]);
    assert_eq!(installed["exit"], 0, "{installed}");
    let hook = f.root.join(".git/hooks/pre-commit");
    assert_eq!(mode_of(&f, "pre-commit"), 0o755);
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o654)).unwrap();
    let broken = guard_health(&f.run(&["doctor", "--offline"]));
    assert_eq!(broken["status"], "unknown", "{broken}");
    assert!(
        broken["diagnostic"]["message"]
            .as_str()
            .unwrap()
            .contains("group or other users"),
        "{broken}"
    );
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        guard_health(&f.run(&["doctor", "--offline"]))["status"],
        "current"
    );
}

/// A linked worktree that borrows the owner's guard needs hooks Git, run by
/// their owner, can execute, so a hook only its group or other users may execute is refused.
#[cfg(unix)]
#[test]
fn borrowing_a_guard_refuses_hooks_the_owner_cannot_execute() {
    use std::os::unix::fs::PermissionsExt;
    for mode in [0o644, 0o654, 0o645, 0o655] {
        let f = delivery::Fixture::new("github");
        let installed = f.run(&["setup", "--agent", "generic", "--hook-purpose", "guard"]);
        assert_eq!(installed["exit"], 0, "{installed}");
        let hook = f.root.join(".git/hooks/pre-commit");
        fs::set_permissions(&hook, fs::Permissions::from_mode(mode)).unwrap();
        let (_worktree_parent, sibling) = add_linked_worktree(&f.root, "consumer");
        let borrowed = f
            .command(&["setup", "--agent", "generic", "--hook-purpose", "guard"])
            .current_dir(&sibling)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&borrowed.stdout).into_owned()
            + &String::from_utf8_lossy(&borrowed.stderr);
        assert!(!borrowed.status.success(), "{mode:o}: {text}");
        let report: Value = serde_json::from_slice(&borrowed.stdout).unwrap();
        assert_eq!(
            report["diagnostics"][0]["code"], "evidence_rejected",
            "{mode:o}: {text}"
        );
        let expected = if mode & 0o011 != 0 {
            "group or other users"
        } else {
            "not executable by its owner"
        };
        assert!(text.contains(expected), "{mode:o}: {text}");
        assert!(
            text.contains(f.root.join(".git/hooks/pre-commit").to_str().unwrap()),
            "{mode:o}: {text}"
        );
        assert_eq!(
            fs::metadata(&hook).unwrap().permissions().mode() & 0o777,
            mode,
            "{mode:o}"
        );
    }
}

#[tokio::test]
async fn typed_install_rollback_is_rejected_without_side_effects_for_plain_and_guard_transactions()
{
    for purposes in ["none", "guard"] {
        let f = delivery::Fixture::new("github");
        let installed = f.run(&["setup", "--agent", "generic", "--hook-purpose", purposes]);
        let transaction = installed["evidence"]["transaction"]["transaction"]
            .as_str()
            .unwrap()
            .to_owned();
        let options = specgit::setup::project::Options {
            agents: vec![],
            opencode_claude_hooks: false,
            uninstall: false,
            dry_run: false,
            rollback: Some(transaction),
            readonly_permissions: false,
            remove_readonly_permissions: false,
        };
        let process = specgit::process::Process::default();
        let private = f.root.join(".git/specgit-v2/agent-assets");
        let before = fs::read(private.join("ownership.json")).unwrap();
        let hook = fs::read(f.root.join(".git/hooks/pre-commit")).ok();
        let result = specgit::setup::project::install_with_context(
            &options,
            &Default::default(),
            &f.root,
            &private,
            &delivery::executable::binary(),
            &process,
        )
        .await;
        assert!(result.is_err());
        let native = specgit::guard::setup_plan_with_executable(
            &process,
            &f.root,
            purposes == "guard",
            &delivery::executable::binary(),
        )
        .await
        .unwrap();
        let result = specgit::setup::project::install_with_guard_plan(
            &options,
            &Default::default(),
            &f.root,
            &private,
            &delivery::executable::binary(),
            native,
        );
        assert!(result.is_err());
        assert_eq!(fs::read(private.join("ownership.json")).unwrap(), before);
        assert_eq!(fs::read(f.root.join(".git/hooks/pre-commit")).ok(), hook);
    }
}

fn released_init_guidance() -> String {
    include_str!("fixtures/stable-guidance/2.11.1-zh.txt").replace("\r\n", "\n")
}

#[test]
fn setup_migration_preserves_the_only_initialization_marker_and_lost_declaration_guard() {
    let f = delivery::Fixture::new("github");
    let private = f.root.join(".git/specgit-v2");
    fs::create_dir_all(&private).unwrap();
    let legacy = released_init_guidance();
    fs::write(f.root.join("AGENTS.md"), format!("Manual rules\n{legacy}")).unwrap();
    fs::write(private.join("guidance.json"), json!({"version":1,"generator":"2.11.1","blocks":{"AGENTS.md":specgit::assets::hash(legacy.trim_end_matches('\n').as_bytes())}}).to_string()).unwrap();
    assert!(
        specgit::config::worktree::private_state(&private)
            .unwrap()
            .is_initialized()
    );
    let migrated = f.run(&["setup", "--agent", "generic", "--hook-purpose", "guard"]);
    assert_eq!(migrated["exit"], 0, "{migrated}");
    assert!(
        specgit::config::worktree::private_state(&private)
            .unwrap()
            .is_initialized(),
        "setup migration lost the only init marker"
    );
    let marker: Value =
        serde_json::from_slice(&fs::read(private.join("guidance.json")).unwrap()).unwrap();
    assert_eq!(marker["blocks"], json!({}));
    fs::remove_file(f.root.join(".specgit.yaml")).unwrap();
    assert!(
        std::process::Command::new("git")
            .current_dir(&f.root)
            .args(["add", "-u"])
            .output()
            .unwrap()
            .status
            .success()
    );
    let denied = f
        .command(&["guard", "--stage", "pre-commit"])
        .output()
        .unwrap();
    assert!(
        !denied.status.success(),
        "a previously initialized project must fail closed when its declaration disappears"
    );
    assert!(
        String::from_utf8_lossy(&denied.stderr).contains("no .specgit.yaml"),
        "{denied:?}"
    );
    let setup_only = delivery::Fixture::new("github");
    assert_eq!(setup_only.run(&["setup", "--agent", "generic"])["exit"], 0);
    assert!(
        !specgit::config::worktree::private_state(&setup_only.root.join(".git/specgit-v2"))
            .unwrap()
            .is_initialized()
    );
}

#[test]
fn an_empty_init_marker_does_not_hide_claude_legacy_guidance_after_branch_switch() {
    let f = delivery::Fixture::new("github");
    assert_eq!(f.run(&["setup", "--agent", "generic"])["exit"], 0);
    let private = f.root.join(".git/specgit-v2");
    fs::write(
        private.join("guidance.json"),
        json!({"version":1,"generator":"2.12.0","blocks":{}}).to_string(),
    )
    .unwrap();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .current_dir(&f.root)
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    git(&["switch", "-c", "legacy-claude"]);
    fs::write(
        f.root.join("CLAUDE.md"),
        format!("Manual Claude rules\n{}", released_init_guidance()),
    )
    .unwrap();
    git(&["add", "CLAUDE.md"]);
    git(&["commit", "-m", "fixture: legacy Claude branch"]);
    git(&["switch", "feature"]);
    assert!(!f.root.join("CLAUDE.md").exists());
    git(&["switch", "legacy-claude"]);
    let health = specgit::guidance::health_plan(
        &f.root,
        &private,
        &specgit::config::read(&f.root).unwrap().unwrap(),
    );
    assert!(
        health.is_err(),
        "doctor must report legacy Claude guidance instead of treating an empty receipt as no selection"
    );
    let refreshed = f.run(&["setup"]);
    assert_eq!(refreshed["exit"], 0, "{refreshed}");
    let claude = fs::read_to_string(f.root.join("CLAUDE.md")).unwrap();
    assert!(
        claude
            .replace("\r\n", "\n")
            .starts_with("Manual Claude rules\n"),
        "{claude:?}"
    );
    assert!(!claude.contains("<!-- specgit:v2:start -->"), "{claude}");
    assert_eq!(
        claude.matches("<!-- specgit:project:v2:start -->").count(),
        1
    );
    assert!(
        !f.root.join(".claude/settings.json").exists(),
        "migration must not infer a new hook choice"
    );
}

#[tokio::test]
async fn locked_save_rejects_malformed_checkpoints_before_writing_bytes() {
    use specgit::{
        delivery_model::Issue,
        diagnostic::Code,
        identity::Provider,
        process::Process,
        selection::{IssueIntent, Locked, RequestIntent, Selection, path, read_path},
    };
    let f = delivery::Fixture::new("github");
    let context = specgit::config::resolve(
        &Process::default(),
        &f.root,
        None,
        Some(Provider::Github),
        None,
    )
    .await
    .unwrap();
    let checkpoint = path(&context);
    let issue = |id: u64| Issue {
        id,
        title: format!("fix: checkpoint {id}"),
        body: "Specification WHY".into(),
        labels: vec!["kind::fix".into()],
        state: "open".into(),
        updated_at: "2026-10-01T00:00:00Z".into(),
    };
    let intent = |issue: Option<u64>| IssueIntent {
        title: format!("fix: checkpoint {issue:?}"),
        body: "Specification WHY".into(),
        labels: vec!["kind::fix".into()],
        issue,
        write_started: false,
    };
    let selection = |issues: Vec<u64>, adopted: Vec<Issue>, intents: Vec<IssueIntent>| Selection {
        version: 2,
        repository: context.repository.clone(),
        project_id: 7,
        branch: context.branch.clone().unwrap(),
        target: "main".into(),
        issues,
        intents,
        adopted,
        request: None,
        request_write_started: false,
        request_intent: None,
        delivered_request: None,
    };
    Locked::acquire(&context)
        .unwrap()
        .save(&selection(vec![1], vec![issue(1)], vec![intent(Some(1))]))
        .unwrap();
    let before = fs::read(&checkpoint).unwrap();
    let mut too_many_intents = vec![];
    for id in 1..=101 {
        too_many_intents.push(intent(Some(id)));
    }
    let mut too_many_adopted = vec![];
    for _ in 0..101 {
        too_many_adopted.push(issue(1));
    }
    let mut zero_request = selection(vec![1], vec![issue(1)], vec![]);
    zero_request.request = Some(0);
    let mut zero_delivered = selection(vec![1], vec![issue(1)], vec![]);
    zero_delivered.delivered_request = Some(0);
    let invalid = vec![
        selection((1..=101).collect(), vec![issue(1)], vec![]),
        selection(vec![1, 1], vec![issue(1)], vec![]),
        selection(vec![0], vec![], vec![]),
        selection(vec![], vec![issue(1)], vec![]),
        selection(vec![1], too_many_adopted, vec![]),
        selection(vec![1], vec![issue(1)], too_many_intents),
        selection(vec![1], vec![issue(1)], vec![intent(Some(0))]),
        selection(
            vec![1],
            vec![issue(1)],
            vec![IssueIntent {
                title: " ".into(),
                ..intent(Some(1))
            }],
        ),
        zero_request,
        zero_delivered,
    ];
    for malformed in invalid {
        let diagnostic = Locked::acquire(&context)
            .unwrap()
            .save(&malformed)
            .expect_err("malformed checkpoint was saved");
        assert_eq!(diagnostic.code, Code::OwnershipConflict, "{diagnostic:?}");
        assert_eq!(fs::read(&checkpoint).unwrap(), before);
    }

    let mut provisional = selection(vec![], vec![], vec![]);
    provisional.request_write_started = true;
    provisional.request_intent = Some(RequestIntent {
        head: "a".repeat(40),
        title: "feat: provisional request".into(),
        body: "Specification WHY".into(),
        labels: vec![],
    });
    Locked::acquire(&context)
        .unwrap()
        .save(&provisional)
        .unwrap();
    let reread = read_path(&checkpoint).unwrap().unwrap();
    assert!(reread.request_intent.is_some());
    assert!(reread.request_write_started);

    let mut delivered = selection(vec![1], vec![issue(1)], vec![]);
    delivered.delivered_request = Some(7);
    Locked::acquire(&context).unwrap().save(&delivered).unwrap();
    assert_eq!(
        read_path(&checkpoint).unwrap().unwrap().delivered_request,
        Some(7)
    );
}
