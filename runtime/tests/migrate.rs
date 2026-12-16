#![cfg(feature = "test-fixtures")]
#[path = "support/delivery.rs"]
mod delivery;
use delivery::Fixture;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};
const MAIN: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
/// A PATH that contains Git but no forge CLI. The delivery fixture prepends
/// fake `gh`/`glab`; callers must override PATH explicitly to remove it.
fn git_only_path() -> (Option<tempfile::TempDir>, std::ffi::OsString) {
    let git = specgit::process::resolve_executable("git").unwrap();
    #[cfg(unix)]
    {
        let temp = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(&git, temp.path().join("git")).unwrap();
        let path = temp.path().as_os_str().to_owned();
        (Some(temp), path)
    }
    #[cfg(windows)]
    {
        let directory = git.parent().unwrap();
        for name in ["gh.exe", "glab.exe", "gh", "glab"] {
            assert!(
                !directory.join(name).exists(),
                "cannot isolate Git from forge CLIs: {} contains {name}",
                directory.display()
            );
        }
        (None, directory.as_os_str().to_owned())
    }
}
fn run_with_path(f: &Fixture, path: &std::ffi::OsStr, args: &[&str]) -> Value {
    let out = f.command(args).env("PATH", path).output().unwrap();
    let value: Value = serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|_| panic!("stdout={:?} stderr={:?}", out.stdout, out.stderr));
    assert_eq!(value["exit"].as_i64(), out.status.code().map(i64::from));
    value
}
fn assert_provider_probes_not_checked(report: &Value, provider: &str) {
    let operations: &[&str] = if provider == "github" {
        &[
            "gh_version",
            "gh --help",
            "gh api --help",
            "gh issue view --help",
            "gh pr view --help",
        ]
    } else {
        &[
            "glab_version",
            "glab --help",
            "glab api --help",
            "glab issue view --help",
            "glab mr view --help",
        ]
    };
    for operation in operations {
        let probe = report["evidence"]["probes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|probe| probe["operation"] == *operation)
            .unwrap_or_else(|| panic!("missing probe {operation}: {report}"));
        assert_eq!(probe["status"], "not_checked", "{operation}: {report}");
        assert!(probe["diagnostic"].is_null(), "{operation}: {report}");
    }
}
fn git(root: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(root)
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "{:?}", out.stderr);
    String::from_utf8(out.stdout).unwrap().trim().into()
}
fn fixture(provider: &str) -> (Fixture, PathBuf) {
    let f = Fixture::new(provider);
    let selected = f.root.parent().unwrap().join("next.yaml");
    fs::write(
        &selected,
        format!("version: 2\nremote: origin\nprovider: {provider}\nlanguage: zh\n"),
    )
    .unwrap();
    fs::write(
        f.root.join(".specgit.yaml"),
        "version: 1\ndelivery: unfinished\nissues: [1, 2]\npr: 41\n",
    )
    .unwrap();
    fs::create_dir_all(f.root.join("spec_git/scopes")).unwrap();
    fs::write(
        f.root.join("spec_git/policy.yaml"),
        "version: 1\nautomation:\n  merge: true\n",
    )
    .unwrap();
    fs::write(
        f.root.join("spec_git/scopes/old.yaml"),
        "private retained programme\n",
    )
    .unwrap();
    fs::write(f.root.join("AGENTS.md"),"Human prefix\n<!-- specgit:block:start -->\nold contract\n<!-- specgit:block:end -->\nHuman suffix\n").unwrap();
    fs::write(f.root.join(".gitignore"),"keep\n# >>> specgit: local delivery assets (managed by specgit init) >>>\n/spec_git\n# <<< specgit: local delivery assets (managed by specgit init) <<<\nother\n").unwrap();
    fs::create_dir_all(f.root.join(".github/workflows")).unwrap();
    fs::write(
        f.root.join(".github/workflows/specgit-complete.yml"),
        "# Managed by SpecGit: trusted delivery completion.\nname: SpecGit Completion\n",
    )
    .unwrap();
    fs::write(
        f.root.join(".github/workflows/business.yml"),
        "name: Business\njobs: {}\n",
    )
    .unwrap();
    fs::create_dir_all(f.root.join(".opencode/hooks")).unwrap();
    fs::write(
        f.root.join(".opencode/hooks/specgit-merge-guard.sh"),
        "#!/bin/sh\n# SpecGit guard (managed by specgit init): test\n",
    )
    .unwrap();
    fs::write(f.root.join(".opencode/hooks.json"),json!({"metadata":{"mine":true},"PreToolUse":[{"matcher":"Bash","extension":7,"hooks":[{"type":"command","command":".opencode/hooks/specgit-merge-guard.sh"},{"type":"command","command":"user-hook"}]}]}).to_string()).unwrap();
    fs::create_dir_all(f.root.join(".agents/skills/specgit-finish")).unwrap();
    fs::write(
        f.root.join(".agents/skills/specgit-finish/SKILL.md"),
        "---\nname: specgit-finish\n---\n\n<!-- specgit-managed-entry-point -->\nold\n",
    )
    .unwrap();
    fs::write(f.root.join("unrelated-dirty.txt"), "preserve dirty content").unwrap();
    let hook = PathBuf::from(git(
        &f.root,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "hooks/pre-push",
        ],
    ));
    fs::write(
        hook,
        "#!/bin/sh\n# >>> specgit:start >>>\nold guard\n# <<< specgit:end <<<\necho user\n",
    )
    .unwrap();
    f.edit(|s| {
        let mut r = json!({});
        let base = if provider == "github" {
            "repos/fixture/repo"
        } else {
            "projects/fixture%2Frepo"
        };
        if provider == "github" {
            r[format!("{base}/branches/main")] = json!({"name":"main","commit":{"sha":MAIN}});
            r[format!("{base}/actions/workflows?per_page=100&page=1")] =
                json!({"total_count":0,"workflows":[]});
            for state in ["queued", "in_progress", "waiting", "pending", "requested"] {
                r[format!("{base}/actions/runs?status={state}&per_page=100&page=1")] =
                    json!({"total_count":0,"workflow_runs":[]});
            }
        } else {
            r[format!("{base}/repository/branches/main")] =
                json!({"name":"main","commit":{"id":MAIN}});
            r[format!("{base}/repository/tree?ref={MAIN}&recursive=true&per_page=100&page=1")] =
                json!([]);
            for state in [
                "created",
                "waiting_for_resource",
                "preparing",
                "waiting_for_callback",
                "canceling",
                "pending",
                "running",
                "scheduled",
                "manual",
            ] {
                r[format!("{base}/pipelines?status={state}&per_page=100&page=1")] = json!([]);
                r[format!(
                    "{base}/pipelines?status={state}&source=parent_pipeline&per_page=100&page=1"
                )] = json!([]);
            }
        }
        r[format!("{base}/pipeline_schedules?scope=active&per_page=100&page=1")] = json!([]);
        r[base] = s["project"].clone();
        s["read_routes"] = r;
    });
    (f, selected)
}
fn preview(f: &Fixture, path: &Path, extra: &[&str]) -> Value {
    let mut args = vec!["migrate", "--config-file", path.to_str().unwrap()];
    args.extend(extra);
    f.run(&args)
}
fn apply(f: &Fixture, path: &Path, preview: &Value, extra: &[&str]) -> Value {
    let mut args = vec![
        "migrate",
        "--config-file",
        path.to_str().unwrap(),
        "--apply",
        "--expect",
        preview["evidence"]["preview_sha256"].as_str().unwrap(),
    ];
    args.extend(extra);
    f.run(&args)
}
#[test]
fn native_cutover_and_rollback_preserve_old_work_and_foreign_bytes_on_both_forges() {
    for provider in ["github", "gitlab"] {
        let (f, path) = fixture(provider);
        let before = fs::read(f.root.join("AGENTS.md")).unwrap();
        let pointer = fs::read(f.root.join(".specgit.yaml")).unwrap();
        let p = preview(&f, &path, &[]);
        assert_eq!(p["exit"], 0, "{p}");
        assert_eq!(fs::read(f.root.join("AGENTS.md")).unwrap(), before);
        let a = apply(&f, &path, &p, &[]);
        assert_eq!(a["exit"], 0, "{a}");
        assert_eq!(a["status"], "migrated");
        let private = PathBuf::from(git(&f.root, &["rev-parse", "--absolute-git-dir"]))
            .join("specgit-v2/guidance.json");
        let receipt: Value = serde_json::from_slice(&fs::read(&private).unwrap()).unwrap();
        assert_eq!(receipt["generator"], env!("CARGO_PKG_VERSION"));
        assert!(receipt["blocks"]["AGENTS.md"].as_str().is_some());
        assert_eq!(
            a["evidence"]["local_exclusion"]["excluded_paths"],
            json!([".specgit.yaml"])
        );
        assert!(
            Command::new("git")
                .current_dir(&f.root)
                .args(["check-ignore", "--no-index", ".specgit.yaml"])
                .output()
                .unwrap()
                .status
                .success()
        );
        assert!(
            !f.root
                .join(".github/workflows/specgit-complete.yml")
                .exists()
        );
        assert!(
            !f.root
                .join(".agents/skills/specgit-finish/SKILL.md")
                .exists()
        );
        assert_eq!(
            fs::read_to_string(f.root.join("unrelated-dirty.txt")).unwrap(),
            "preserve dirty content"
        );
        let agents = fs::read_to_string(f.root.join("AGENTS.md")).unwrap();
        assert!(agents.starts_with("Human prefix\nHuman suffix\n"));
        assert!(agents.contains("<!-- specgit:v2:start -->"));
        let hooks: Value =
            serde_json::from_slice(&fs::read(f.root.join(".opencode/hooks.json")).unwrap())
                .unwrap();
        assert_eq!(hooks["metadata"]["mine"], true);
        assert_eq!(hooks["PreToolUse"][0]["extension"], 7);
        assert_eq!(hooks["PreToolUse"][0]["hooks"][0]["command"], "user-hook");
        let archive: Value =
            serde_json::from_slice(&fs::read(a["evidence"]["backup"].as_str().unwrap()).unwrap())
                .unwrap();
        assert!(archive["entries"].as_array().unwrap().iter().any(|e| {
            Path::new(e["path"].as_str().unwrap()).ends_with("spec_git/scopes/old.yaml")
        }));
        let r = f.run(&[
            "migrate",
            "--rollback",
            a["evidence"]["transaction"].as_str().unwrap(),
        ]);
        assert_eq!(r["exit"], 0, "{r}");
        assert!(!private.exists());
        assert_eq!(fs::read(f.root.join("AGENTS.md")).unwrap(), before);
        assert_eq!(fs::read(f.root.join(".specgit.yaml")).unwrap(), pointer);
        assert!(
            f.root
                .join(".github/workflows/specgit-complete.yml")
                .exists()
        );
        assert_eq!(f.writes(), 0);
    }
}
#[test]
fn migration_rollback_keeps_the_shared_exclusion_block_for_an_initialized_sibling() {
    let (f, path) = fixture("github");
    let p = preview(&f, &path, &[]);
    let a = apply(&f, &path, &p, &[]);
    assert_eq!(a["exit"], 0, "{a}");
    let exclude = PathBuf::from(git(
        &f.root,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "info/exclude",
        ],
    ));
    git(&f.root, &["worktree", "add", "-b", "sibling", "../sibling"]);
    let sibling = f.root.parent().unwrap().join("sibling");
    fs::write(
        sibling.join(".specgit.yaml"),
        "version: 2\nremote: origin\nprovider: github\n",
    )
    .unwrap();
    let r = f.run(&[
        "migrate",
        "--rollback",
        a["evidence"]["transaction"].as_str().unwrap(),
    ]);
    assert_eq!(r["exit"], 0, "{r}");
    assert_eq!(
        r["evidence"]["retained"].as_array().unwrap().len(),
        1,
        "{r}"
    );
    assert_eq!(
        r["evidence"]["retained"][0]["reason"],
        "shared_initialized_worktree"
    );
    assert!(
        fs::read_to_string(&exclude)
            .unwrap()
            .contains("/.specgit.yaml")
    );
    assert!(
        Command::new("git")
            .current_dir(&sibling)
            .args(["check-ignore", "-q", "--no-index", ".specgit.yaml"])
            .output()
            .unwrap()
            .status
            .success()
    );
    // The rest of the journal is restored as before.
    assert!(
        fs::read_to_string(f.root.join(".specgit.yaml"))
            .unwrap()
            .contains("version: 1")
    );
}
#[test]
fn changed_preview_and_foreign_writers_never_activate_v2() {
    let (f, path) = fixture("github");
    let p = preview(&f, &path, &[]);
    assert_eq!(p["exit"], 0, "{p}");
    fs::write(f.root.join("AGENTS.md"), "new user edit\n").unwrap();
    let a = apply(&f, &path, &p, &[]);
    assert_eq!(a["exit"], 3, "{a}");
    assert_eq!(a["diagnostics"][0]["code"], "concurrent_edit");
    fs::write(
        f.root.join(".github/workflows/user-writer.yml"),
        "name: mine\nrun: node specgit-completion.js\n",
    )
    .unwrap();
    let p = preview(&f, &path, &[]);
    assert_eq!(p["exit"], 3, "{p}");
    assert_eq!(p["status"], "preview_blocked");
    assert!(
        fs::read_to_string(f.root.join(".specgit.yaml"))
            .unwrap()
            .starts_with("version: 1")
    );
    assert!(f.root.join(".github/workflows/user-writer.yml").exists());
}
#[test]
fn unfinished_remote_runs_block_activation_but_local_retirement_preserves_v1() {
    let (f, path) = fixture("github");
    f.edit(|s| {
        s["read_routes"]["repos/fixture/repo/actions/runs?status=in_progress&per_page=100&page=1"] =
            json!({"total_count":1,"workflow_runs":[{"id":91,"status":"in_progress"}]})
    });
    let p = preview(&f, &path, &[]);
    assert_eq!(p["exit"], 3, "{p}");
    assert_eq!(
        p["evidence"]["remote_retirement"]["unfinished_runs"],
        json!([91])
    );
    let p = preview(&f, &path, &["--retire-only"]);
    assert_eq!(p["exit"], 0, "{p}");
    let a = apply(&f, &path, &p, &["--retire-only"]);
    assert_eq!(a["exit"], 0, "{a}");
    assert!(
        fs::read_to_string(f.root.join(".specgit.yaml"))
            .unwrap()
            .starts_with("version: 1")
    );
    assert!(
        !fs::read_to_string(f.root.join("AGENTS.md"))
            .unwrap()
            .contains("specgit:v2")
    );
}
#[test]
fn retire_only_preview_and_apply_are_offline_when_both_forge_clis_are_absent() {
    let (_git_only, path) = git_only_path();
    for provider in ["github", "gitlab"] {
        let (f, config) = fixture(provider);
        let pointer = fs::read(f.root.join(".specgit.yaml")).unwrap();
        let p = run_with_path(
            &f,
            &path,
            &[
                "migrate",
                "--config-file",
                config.to_str().unwrap(),
                "--retire-only",
            ],
        );
        assert_eq!(p["exit"], 0, "{p}");
        assert_eq!(p["status"], "preview", "{p}");
        assert_eq!(p["evidence"]["remote_retirement"], Value::Null, "{p}");
        assert_eq!(p["evidence"]["native_writes"], false, "{p}");
        assert_eq!(
            p["evidence"]["probes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|probe| probe["operation"] == "git_version")
                .unwrap()["status"],
            "available",
            "{p}"
        );
        assert_provider_probes_not_checked(&p, provider);
        assert_eq!(fs::read(f.root.join(".specgit.yaml")).unwrap(), pointer);
        assert!(
            f.root
                .join(".github/workflows/specgit-complete.yml")
                .exists()
        );
        let a = run_with_path(
            &f,
            &path,
            &[
                "migrate",
                "--config-file",
                config.to_str().unwrap(),
                "--apply",
                "--expect",
                p["evidence"]["preview_sha256"].as_str().unwrap(),
                "--retire-only",
            ],
        );
        assert_eq!(a["exit"], 0, "{a}");
        assert_eq!(a["status"], "retired_local_assets", "{a}");
        assert_eq!(a["evidence"]["activation"], "v1_preserved", "{a}");
        assert_eq!(a["evidence"]["remote_retirement"], Value::Null, "{a}");
        assert_provider_probes_not_checked(&a, provider);
        assert_eq!(fs::read(f.root.join(".specgit.yaml")).unwrap(), pointer);
        let agents = fs::read_to_string(f.root.join("AGENTS.md")).unwrap();
        assert_eq!(agents, "Human prefix\nHuman suffix\n");
        assert!(
            !f.root
                .join(".github/workflows/specgit-complete.yml")
                .exists()
        );
        assert!(
            !f.root
                .join(".agents/skills/specgit-finish/SKILL.md")
                .exists()
        );
        let r = run_with_path(
            &f,
            &path,
            &[
                "migrate",
                "--rollback",
                a["evidence"]["transaction"].as_str().unwrap(),
            ],
        );
        assert_eq!(r["exit"], 0, "{r}");
        assert_eq!(fs::read(f.root.join(".specgit.yaml")).unwrap(), pointer);
        assert!(
            f.root
                .join(".github/workflows/specgit-complete.yml")
                .exists()
        );
        assert!(
            fs::read_to_string(f.root.join("AGENTS.md"))
                .unwrap()
                .contains("old contract")
        );
        assert_eq!(f.state()["calls"], json!([]), "{provider} forge was called");
    }
}

#[test]
fn normal_migration_still_requires_the_selected_forge_cli() {
    let (_git_only, path) = git_only_path();
    let (f, config) = fixture("github");
    let pointer = fs::read(f.root.join(".specgit.yaml")).unwrap();
    let p = run_with_path(
        &f,
        &path,
        &["migrate", "--config-file", config.to_str().unwrap()],
    );
    assert_eq!(p["exit"], 3, "{p}");
    assert_eq!(p["diagnostics"][0]["code"], "missing_executable", "{p}");
    assert_eq!(fs::read(f.root.join(".specgit.yaml")).unwrap(), pointer);
}

#[test]
fn relative_config_file_resolves_against_the_working_directory() {
    // Regression for #954: migrate shares init's relative --config-file resolution.
    let (f, config) = fixture("github");
    let absolute = preview(&f, &config, &["--retire-only"]);
    assert_eq!(absolute["exit"], 0, "{absolute}");
    for spelled in ["../next.yaml", "./../next.yaml"] {
        let relative = f.run(&["migrate", "--config-file", spelled, "--retire-only"]);
        assert_eq!(relative["exit"], 0, "{spelled}: {relative}");
        assert_eq!(
            relative["evidence"]["preview_sha256"], absolute["evidence"]["preview_sha256"],
            "{spelled}: {relative}"
        );
    }
}

#[test]
fn retire_only_changed_inventory_invalidates_the_preview_digest() {
    let (f, config) = fixture("github");
    let p = preview(&f, &config, &["--retire-only"]);
    assert_eq!(p["exit"], 0, "{p}");
    fs::write(
        f.root.join(".github/workflows/specgit-complete.yml"),
        "# changed after preview\n",
    )
    .unwrap();
    let a = apply(&f, &config, &p, &["--retire-only"]);
    assert_eq!(a["exit"], 3, "{a}");
    assert_eq!(a["diagnostics"][0]["code"], "concurrent_edit", "{a}");
    assert!(
        fs::read_to_string(f.root.join(".specgit.yaml"))
            .unwrap()
            .starts_with("version: 1")
    );
}

#[cfg(unix)]
#[test]
fn retire_only_never_executes_a_resolvable_forge_cli() {
    let git = specgit::process::resolve_executable("git").unwrap();
    for provider in ["github", "gitlab"] {
        let (f, config) = fixture(provider);
        let bin = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(&git, bin.path().join("git")).unwrap();
        let marker = bin.path().join("forge-called");
        for name in ["gh", "glab"] {
            let script = format!(
                "#!/bin/sh\nprintf '%s\\n' \"$0\" >> '{}'\nexit 127\n",
                marker.display()
            );
            fs::write(bin.path().join(name), script).unwrap();
            let mut permissions = fs::metadata(bin.path().join(name)).unwrap().permissions();
            use std::os::unix::fs::PermissionsExt;
            permissions.set_mode(0o755);
            fs::set_permissions(bin.path().join(name), permissions).unwrap();
        }
        let p = run_with_path(
            &f,
            bin.path().as_os_str(),
            &[
                "migrate",
                "--config-file",
                config.to_str().unwrap(),
                "--retire-only",
            ],
        );
        assert_eq!(p["exit"], 0, "{p}");
        assert_provider_probes_not_checked(&p, provider);
        assert!(!marker.exists(), "{provider} forge CLI was executed: {p}");
    }
}
#[test]
fn rollback_keeps_post_migration_user_edits_and_retains_backups() {
    let (f, path) = fixture("github");
    let p = preview(&f, &path, &[]);
    let a = apply(&f, &path, &p, &[]);
    assert_eq!(a["exit"], 0, "{a}");
    fs::write(f.root.join("AGENTS.md"), "user changed after migration\n").unwrap();
    let r = f.run(&[
        "migrate",
        "--rollback",
        a["evidence"]["transaction"].as_str().unwrap(),
    ]);
    assert_eq!(r["exit"], 3, "{r}");
    assert_eq!(
        fs::read_to_string(f.root.join("AGENTS.md")).unwrap(),
        "user changed after migration\n"
    );
    assert!(Path::new(a["evidence"]["backup"].as_str().unwrap()).exists());
}
#[cfg(windows)]
#[test]
fn ordinary_and_verbatim_hook_paths_have_the_same_migration_identity() {
    let (f, path) = fixture("github");
    let hooks = f.root.join(".git/hooks").canonicalize().unwrap();
    let verbatim = hooks.to_str().unwrap();
    let ordinary = verbatim.strip_prefix(r"\\?\").unwrap();
    git(&f.root, &["config", "core.hooksPath", ordinary]);
    let first = preview(&f, &path, &[]);
    assert_eq!(first["exit"], 0, "{first}");
    git(&f.root, &["config", "core.hooksPath", verbatim]);
    let second = preview(&f, &path, &[]);
    assert_eq!(second["exit"], 0, "{second}");
    assert_eq!(
        first["evidence"]["inventory"],
        second["evidence"]["inventory"]
    );
    assert_eq!(
        first["evidence"]["preview_sha256"],
        second["evidence"]["preview_sha256"]
    );
    let applied = apply(&f, &path, &second, &[]);
    assert_eq!(applied["exit"], 0, "{applied}");
    assert_eq!(
        fs::read_to_string(hooks.join("pre-push")).unwrap(),
        "#!/bin/sh\necho user\n"
    );
}
#[test]
fn absent_in_project_hook_directory_does_not_block_verified_migration() {
    let (f, path) = fixture("github");
    git(
        &f.root,
        &["config", "core.hooksPath", "missing/native-hooks"],
    );
    let p = preview(&f, &path, &[]);
    assert_eq!(p["exit"], 0, "{p}");
    assert_eq!(apply(&f, &path, &p, &[])["exit"], 0);
    assert!(!f.root.join("missing/native-hooks").exists());
}
#[cfg(unix)]
#[test]
fn symlinked_asset_ancestor_is_rejected_before_any_change() {
    let (f, path) = fixture("github");
    let original = f.root.join(".agents");
    let outside = f.root.parent().unwrap().join("owned-elsewhere");
    fs::rename(&original, &outside).unwrap();
    std::os::unix::fs::symlink(&outside, &original).unwrap();
    let p = preview(&f, &path, &[]);
    assert_eq!(p["exit"], 3, "{p}");
    assert_eq!(p["diagnostics"][0]["code"], "unsafe_path");
    assert!(outside.join("skills/specgit-finish/SKILL.md").exists());
}

#[test]
fn active_native_workflow_and_incomplete_counted_page_block_cutover() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let (f, path) = fixture("github");
    let content = "name: legacy\njobs:\n  complete:\n    steps:\n      - run: specgit pr --merge\n";
    f.edit(|s| {
        s["read_routes"]["repos/fixture/repo/actions/workflows?per_page=100&page=1"]=json!({"total_count":1,"workflows":[{"id":5,"state":"active","path":".github/workflows/renamed.yml"}]});
        s["read_routes"][format!("repos/fixture/repo/contents/.github/workflows/renamed.yml?ref={MAIN}")]=json!({"path":".github/workflows/renamed.yml","type":"file","sha":"b".repeat(40),"size":content.len(),"encoding":"base64","content":STANDARD.encode(content)});
    });
    let p = preview(&f, &path, &[]);
    assert_eq!(p["exit"], 3, "{p}");
    assert_eq!(
        p["evidence"]["remote_retirement"]["blockers"],
        json!([".github/workflows/renamed.yml"])
    );
    f.edit(|s| {
        s["read_routes"]["repos/fixture/repo/actions/workflows?per_page=100&page=1"] =
            json!({"total_count":1,"workflows":[]})
    });
    let p = preview(&f, &path, &[]);
    assert_eq!(p["diagnostics"][0]["code"], "malformed_response", "{p}");
}

#[test]
fn github_managed_dynamic_workflows_are_reported_and_repository_workflows_are_scanned() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let (f, path) = fixture("github");
    let content = "name: business\njobs:\n  build:\n    steps:\n      - run: cargo test\n";
    let dynamic = [
        "dynamic/dependabot/dependabot-updates",
        "dynamic/github-code-scanning/codeql",
        "dynamic/agents/github-advanced-security",
    ];
    let mut workflows: Vec<Value> = dynamic
        .iter()
        .enumerate()
        .map(|(index, path)| json!({"id":20 + index as u64,"state":"active","path":path}))
        .collect();
    workflows.push(json!({"id":30,"state":"active","path":".github/workflows/business.yml"}));
    f.edit(|s| {
        s["read_routes"]["repos/fixture/repo/actions/workflows?per_page=100&page=1"] =
            json!({"total_count":4,"workflows":workflows});
        s["read_routes"][format!("repos/fixture/repo/contents/.github/workflows/business.yml?ref={MAIN}")]=json!({"path":".github/workflows/business.yml","type":"file","sha":"b".repeat(40),"size":content.len(),"encoding":"base64","content":STANDARD.encode(content)});
    });

    let preview = preview(&f, &path, &[]);

    assert_eq!(preview["exit"], 0, "{preview}");
    assert_eq!(
        preview["evidence"]["remote_retirement"]["managed_workflows"],
        json!([
            [20, "dynamic/dependabot/dependabot-updates"],
            [21, "dynamic/github-code-scanning/codeql"],
            [22, "dynamic/agents/github-advanced-security"]
        ])
    );
    assert_eq!(
        preview["evidence"]["remote_retirement"]["scanned_paths"],
        json!([".github/workflows/business.yml"])
    );
}

#[test]
fn unknown_github_dynamic_workflow_blocks_with_specific_diagnostic() {
    let (f, path) = fixture("github");
    f.edit(|s| {
        s["read_routes"]["repos/fixture/repo/actions/workflows?per_page=100&page=1"] =
            json!({"total_count":1,"workflows":[{"id":40,"state":"active","path":"dynamic/new-platform-workflow"}]});
    });

    let preview = preview(&f, &path, &[]);

    assert_eq!(preview["exit"], 3, "{preview}");
    assert_eq!(preview["diagnostics"][0]["code"], "evidence_rejected");
    assert_eq!(
        preview["diagnostics"][0]["message"],
        "GitHub returned an unsupported active workflow path: dynamic/new-platform-workflow."
    );
}

#[test]
fn unreadable_registered_github_workflows_keep_failure_class_and_add_path_context() {
    let workflow_path = ".github/workflows/specgit-reuse.yml";
    let workflow_route =
        "repos/fixture/repo/contents/.github/workflows/specgit-reuse.yml?ref=".to_owned() + MAIN;

    let (missing, missing_config) = fixture("github");
    missing.edit(|state| {
        state["read_routes"]["repos/fixture/repo/actions/workflows?per_page=100&page=1"] =
            json!({"total_count":1,"workflows":[{"id":41,"state":"active","path":workflow_path}]});
    });
    let missing_preview = preview(&missing, &missing_config, &[]);
    assert_eq!(missing_preview["exit"], 3, "{missing_preview}");
    assert_eq!(
        missing_preview["diagnostics"][0]["code"],
        "ambiguous_not_found"
    );
    assert!(
        missing_preview["diagnostics"][0]["message"]
            .as_str()
            .unwrap()
            .contains(workflow_path)
    );

    let (forbidden, forbidden_config) = fixture("github");
    forbidden.edit(|state| {
        state["read_routes"]["repos/fixture/repo/actions/workflows?per_page=100&page=1"] =
            json!({"total_count":1,"workflows":[{"id":41,"state":"active","path":workflow_path}]});
        state["read_routes"][workflow_route] =
            json!({"__fixture_error":"HTTP 403 private https://sentinel:secret@example.invalid/?token=secret"});
    });
    let forbidden_preview = preview(&forbidden, &forbidden_config, &[]);
    assert_eq!(forbidden_preview["exit"], 3, "{forbidden_preview}");
    assert_eq!(
        forbidden_preview["diagnostics"][0]["code"],
        "permission_denied"
    );
    let diagnostic = forbidden_preview["diagnostics"][0].to_string();
    assert!(diagnostic.contains(workflow_path));
    assert!(!diagnostic.contains("sentinel"));
    assert!(!diagnostic.contains("secret"));
}

#[test]
fn gitlab_static_includes_are_followed_and_external_includes_are_explicitly_unverified() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let (f, path) = fixture("gitlab");
    let files = [
        (".gitlab-ci.yml", "include:\n  - local: /ci/build.yml\n"),
        ("ci/build.yml", "build:\n  script: echo build\n"),
    ];
    f.edit(|s| {
        s["read_routes"][format!("projects/fixture%2Frepo/repository/tree?ref={MAIN}&recursive=true&per_page=100&page=1")]=json!(files.iter().map(|(p,_)|json!({"path":p,"id":"b".repeat(40),"type":"blob","mode":"100644"})).collect::<Vec<_>>());
        for (p,bytes) in files {
            s["read_routes"][format!("projects/fixture%2Frepo/repository/files/{}?ref={MAIN}",p.replace('/',"%2F"))]=json!({"file_path":p,"commit_id":MAIN,"blob_id":"b".repeat(40),"size":bytes.len(),"encoding":"base64","content":STANDARD.encode(bytes)});
        }
    });
    let p = preview(&f, &path, &[]);
    assert_eq!(p["exit"], 0, "{p}");
    assert_eq!(
        p["evidence"]["remote_retirement"]["scanned_paths"],
        json!([".gitlab-ci.yml", "ci/build.yml"])
    );
    let remote = "include:\n  - remote: https://example.invalid/ci.yml\n";
    f.edit(|s| {
        let route = &mut s["read_routes"]
            [format!("projects/fixture%2Frepo/repository/files/.gitlab-ci.yml?ref={MAIN}")];
        route["content"] = json!(STANDARD.encode(remote));
        route["size"] = json!(remote.len());
    });
    let p = preview(&f, &path, &[]);
    assert_eq!(p["exit"], 3, "{p}");
    assert_eq!(
        p["evidence"]["remote_retirement"]["blockers"],
        json!(["unverified_include:.gitlab-ci.yml"])
    );
}
/// Serves `files` as the remote default-branch tree and contents of a GitLab project.
fn serve_gitlab_files(f: &Fixture, files: &[(&str, String)]) {
    use base64::{Engine, engine::general_purpose::STANDARD};
    f.edit(|s| {
        s["read_routes"][format!("projects/fixture%2Frepo/repository/tree?ref={MAIN}&recursive=true&per_page=100&page=1")]=json!(files.iter().map(|(p,_)|json!({"path":p,"id":"b".repeat(40),"type":"blob","mode":"100644"})).collect::<Vec<_>>());
        for (p, bytes) in files {
            s["read_routes"][format!("projects/fixture%2Frepo/repository/files/{}?ref={MAIN}",p.replace('/',"%2F"))]=json!({"file_path":p,"commit_id":MAIN,"blob_id":"b".repeat(40),"size":bytes.len(),"encoding":"base64","content":STANDARD.encode(bytes)});
        }
    });
}
#[test]
fn realistic_gitlab_pipeline_with_anchors_merge_keys_and_reference_tags_is_scanned() {
    let (f, path) = fixture("gitlab");
    let root = include_str!("fixtures/ci/gitlab-ci.yml").to_string();
    let files = [
        (".gitlab-ci.yml", root.clone()),
        (
            "ci/build.yml",
            include_str!("fixtures/ci/included-build.yml").into(),
        ),
        (
            "ci/test.yml",
            include_str!("fixtures/ci/included-test.yml").into(),
        ),
        (
            "ci/lint.yml",
            include_str!("fixtures/ci/included-lint.yml").into(),
        ),
    ];
    serve_gitlab_files(&f, &files);
    let p = preview(&f, &path, &[]);
    // `<<: *defaults`, `!reference` and rules-bearing includes are ordinary CI syntax.
    assert_eq!(p["exit"], 0, "{p}");
    assert_eq!(
        p["evidence"]["remote_retirement"]["scanned_paths"],
        json!([
            ".gitlab-ci.yml",
            "ci/build.yml",
            "ci/lint.yml",
            "ci/test.yml"
        ])
    );
    // A project include cannot be followed, so it must stay an explicit blocker.
    let with_project = root.replace(
        "  - local: ci/lint.yml\n",
        "  - local: ci/lint.yml\n  - project: group/templates\n    file: /base.yml\n    ref: main\n",
    );
    assert_ne!(with_project, root);
    let mut files = files;
    files[0].1 = with_project;
    serve_gitlab_files(&f, &files);
    let p = preview(&f, &path, &[]);
    assert_eq!(p["exit"], 3, "{p}");
    assert_eq!(
        p["evidence"]["remote_retirement"]["blockers"],
        json!(["unverified_include:.gitlab-ci.yml"])
    );
}
#[test]
fn gitlab_pipeline_with_a_duplicate_key_is_reported_malformed_not_skipped() {
    // Compatibility change: the previous parser tolerated duplicates inside values it
    // ignored; the new one treats them as a malformed pipeline everywhere.
    let (f, path) = fixture("gitlab");
    let duplicated = format!(
        "{}\nbuild:\n  script: [a]\n  script: [b]\n",
        include_str!("fixtures/ci/gitlab-ci.yml")
    );
    serve_gitlab_files(&f, &[(".gitlab-ci.yml", duplicated)]);
    let p = preview(&f, &path, &[]);
    assert_eq!(p["exit"], 3, "{p}");
    assert_eq!(p["diagnostics"][0]["code"], "malformed_response", "{p}");
}
#[test]
fn github_workflow_with_anchors_and_expressions_is_scanned_without_false_blockers() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    let (f, path) = fixture("github");
    let content = include_str!("fixtures/ci/github-workflow.yml");
    f.edit(|s| {
        s["read_routes"]["repos/fixture/repo/actions/workflows?per_page=100&page=1"]=json!({"total_count":1,"workflows":[{"id":5,"state":"active","path":".github/workflows/ci.yml"}]});
        s["read_routes"][format!("repos/fixture/repo/contents/.github/workflows/ci.yml?ref={MAIN}")]=json!({"path":".github/workflows/ci.yml","type":"file","sha":"b".repeat(40),"size":content.len(),"encoding":"base64","content":STANDARD.encode(content)});
    });
    let p = preview(&f, &path, &[]);
    assert_eq!(p["exit"], 0, "{p}");
    assert_eq!(p["evidence"]["remote_retirement"]["blockers"], json!([]));
}
#[test]
fn edited_generated_gitlab_router_using_yaml_anchors_is_a_conflict_not_malformed() {
    let (f, path) = fixture("gitlab");
    let header = include_str!("fixtures/v1-gitlab-router.yml")
        .lines()
        .next()
        .unwrap()
        .to_string();
    let edited = format!("{header}\n{}", include_str!("fixtures/ci/gitlab-ci.yml"));
    fs::write(f.root.join(".gitlab-ci.yml"), edited).unwrap();
    let p = preview(&f, &path, &[]);
    assert_eq!(p["exit"], 3, "{p}");
    let text = p.to_string();
    assert!(
        text.contains("user edits or an unrecognized generation"),
        "{p}"
    );
    assert!(!text.contains("malformed"), "{p}");
}
#[test]
fn custom_in_project_hook_is_preserved_outside_its_owned_block() {
    let (f, path) = fixture("github");
    fs::create_dir_all(f.root.join("custom-hooks")).unwrap();
    let bytes =
        "#!/bin/sh\n# >>> specgit:start >>>\nold\n# <<< specgit:end <<<\necho personal hook\n";
    fs::write(f.root.join("custom-hooks/pre-push"), bytes).unwrap();
    git(&f.root, &["config", "core.hooksPath", "custom-hooks"]);
    let p = preview(&f, &path, &[]);
    assert_eq!(p["exit"], 0, "{p}");
    let a = apply(&f, &path, &p, &[]);
    assert_eq!(a["exit"], 0, "{a}");
    assert_eq!(
        fs::read_to_string(f.root.join("custom-hooks/pre-push")).unwrap(),
        "#!/bin/sh\necho personal hook\n"
    );
}
#[test]
fn legacy_arguments_have_an_actionable_major_version_diagnostic() {
    let (f, _) = fixture("github");
    for args in [
        vec!["pr", "--merge"],
        vec!["finish", "--scope", "programme"],
        vec!["bind", "--issue", "1"],
        vec!["init", "--automation", "yes"],
    ] {
        let r = f.run(&args);
        assert_eq!(r["exit"], 2, "{r}");
        assert_eq!(r["diagnostics"][0]["operation"], "major_version");
        assert!(
            r["diagnostics"][0]["remedy"]
                .as_str()
                .unwrap()
                .contains("migrate")
        );
    }
    assert_eq!(f.writes(), 0);
}

#[test]
fn shared_worktree_hook_is_reported_and_never_removed_for_another_v1_worktree() {
    let (f, path) = fixture("github");
    let sibling = f.root.parent().unwrap().join("sibling");
    git(&f.root, &["worktree", "add", "-b", "sibling", "../sibling"]);
    fs::write(
        sibling.join(".specgit.yaml"),
        "version: 1\ndelivery: sibling\nissues: [3]\npr: 42\n",
    )
    .unwrap();
    let out = f
        .command(&["migrate", "--config-file", path.to_str().unwrap()])
        .current_dir(&sibling)
        .output()
        .unwrap();
    let r: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(r["exit"], 3, "{r}");
    assert_eq!(r["status"], "preview_blocked");
    assert!(
        r["evidence"]["inventory"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["action"] == "preserve_shared_hook")
    );
    let hook = PathBuf::from(git(
        &f.root,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "hooks/pre-push",
        ],
    ));
    assert!(fs::read_to_string(hook).unwrap().contains("old guard"));
    assert!(
        fs::read_to_string(f.root.join(".specgit.yaml"))
            .unwrap()
            .contains("unfinished")
    );
}
#[test]
fn gitlab_business_routing_is_restored_but_added_user_jobs_are_not_discarded() {
    let (f, path) = fixture("gitlab");
    fs::create_dir_all(f.root.join(".gitlab")).unwrap();
    let business = "build:\n  script: echo user build\n";
    fs::write(f.root.join(".gitlab/specgit-business.yml"), business).unwrap();
    let routing = include_str!("fixtures/v1-gitlab-router.yml");
    fs::write(f.root.join(".gitlab-ci.yml"), routing).unwrap();
    let p = preview(&f, &path, &[]);
    assert_eq!(p["exit"], 0, "{p}");
    let a = apply(&f, &path, &p, &[]);
    assert_eq!(a["exit"], 0, "{a}");
    assert_eq!(
        fs::read_to_string(f.root.join(".gitlab-ci.yml")).unwrap(),
        business
    );
    assert_eq!(
        fs::read_to_string(f.root.join(".gitlab/specgit-business.yml")).unwrap(),
        business
    );
    f.run(&[
        "migrate",
        "--rollback",
        a["evidence"]["transaction"].as_str().unwrap(),
    ]);
    fs::write(
        f.root.join(".gitlab-ci.yml"),
        format!("{routing}user-job:\n  script: echo keep\n"),
    )
    .unwrap();
    let p = preview(&f, &path, &[]);
    assert_eq!(p["exit"], 3, "{p}");
    assert!(
        fs::read_to_string(f.root.join(".gitlab-ci.yml"))
            .unwrap()
            .contains("user-job")
    );
}

#[test]
fn main_checkout_cannot_retire_a_guard_shared_with_a_linked_v1_worktree() {
    let (f, path) = fixture("github");
    let sibling = f.root.parent().unwrap().join("sibling-v1");
    git(
        &f.root,
        &["worktree", "add", "-b", "sibling-v1", "../sibling-v1"],
    );
    fs::write(
        sibling.join(".specgit.yaml"),
        "version: 1\ndelivery: sibling\nissues: [3]\npr: 42\n",
    )
    .unwrap();
    let hook = PathBuf::from(git(
        &f.root,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "hooks/pre-push",
        ],
    ));
    let before = fs::read(&hook).unwrap();
    let p = preview(&f, &path, &["--retire-only"]);
    assert_eq!(p["exit"], 3, "{p}");
    assert!(
        p["evidence"]["inventory"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["action"] == "preserve_shared_hook")
    );
    let a = apply(&f, &path, &p, &["--retire-only"]);
    assert_eq!(a["exit"], 3, "{a}");
    assert_eq!(fs::read(&hook).unwrap(), before);
    fs::remove_file(sibling.join(".specgit.yaml")).unwrap();
    fs::create_dir_all(sibling.join("spec_git")).unwrap();
    fs::write(sibling.join("spec_git/policy.yaml"), "version: 1\n").unwrap();
    let p = preview(&f, &path, &["--retire-only"]);
    assert_eq!(p["exit"], 3, "{p}");
    assert!(
        p["evidence"]["inventory"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["action"] == "preserve_shared_hook")
    );
    assert_eq!(fs::read(&hook).unwrap(), before);
}
#[test]
fn a_user_include_inside_the_marked_gitlab_router_is_preserved() {
    for newline in ["\n", "\r\n"] {
        assert_user_include_is_preserved(newline);
    }
}
fn assert_user_include_is_preserved(newline: &str) {
    let (f, path) = fixture("gitlab");
    fs::create_dir_all(f.root.join(".gitlab")).unwrap();
    fs::write(
        f.root.join(".gitlab/specgit-business.yml"),
        "build:\n  script: echo build\n",
    )
    .unwrap();
    let original = include_str!("fixtures/v1-gitlab-router.yml")
        .replace("\r\n", "\n")
        .replace("include:\n", "include:\n  - local: /ci/user-extra.yml\n")
        .replace('\n', newline);
    assert!(original.contains("  - local: /ci/user-extra.yml"));
    fs::write(f.root.join(".gitlab-ci.yml"), &original).unwrap();
    let p = preview(&f, &path, &[]);
    assert_eq!(p["exit"], 3, "{p}");
    assert_eq!(p["diagnostics"][0]["code"], "ownership_conflict");
    assert_eq!(
        fs::read_to_string(f.root.join(".gitlab-ci.yml")).unwrap(),
        original
    );
}
#[test]
fn detached_child_pipelines_and_old_ref_schedules_block_gitlab_activation() {
    let (f, path) = fixture("gitlab");
    f.edit(|s| {
        s["read_routes"]["projects/fixture%2Frepo/pipelines?status=running&source=parent_pipeline&per_page=100&page=1"]=json!([{"id":97,"status":"running"}]);
    });
    let p = preview(&f, &path, &[]);
    assert_eq!(p["exit"], 3, "{p}");
    assert_eq!(
        p["evidence"]["remote_retirement"]["unfinished_runs"],
        json!([97])
    );
    f.edit(|s| {
        s["read_routes"]["projects/fixture%2Frepo/pipelines?status=running&source=parent_pipeline&per_page=100&page=1"]=json!([]);
        s["read_routes"]["projects/fixture%2Frepo/pipeline_schedules?scope=active&per_page=100&page=1"]=json!([{"id":7,"active":true,"ref":"old-automation"}]);
    });
    let p = preview(&f, &path, &[]);
    assert_eq!(p["exit"], 3, "{p}");
    assert_eq!(
        p["evidence"]["remote_retirement"]["active_schedules"],
        json!([[7, "old-automation"]])
    );
    assert_eq!(
        p["evidence"]["remote_retirement"]["blockers"],
        json!(["unverified_schedule_ref:7:old-automation"])
    );
    f.edit(|s|s["read_routes"]["projects/fixture%2Frepo/pipeline_schedules?scope=active&per_page=100&page=1"][0]["ref"]=json!("refs/heads/main"));
    let p = preview(&f, &path, &[]);
    assert_eq!(p["exit"], 0, "{p}");
    assert!(
        f.state()["calls"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| !c["endpoint"].as_str().unwrap().contains("variables"))
    );
}

#[test]
fn an_unbound_v1_project_requires_migration_and_preserves_its_policy() {
    let (f, path) = fixture("github");
    fs::remove_file(f.root.join(".specgit.yaml")).unwrap();
    let old = fs::read(f.root.join("spec_git/policy.yaml")).unwrap();
    let r = f.run(&["init", "--provider", "github"]);
    assert_eq!(r["exit"], 3, "{r}");
    assert_eq!(r["diagnostics"][0]["code"], "migration_required");
    assert!(!f.root.join(".specgit.yaml").exists());
    let p = preview(&f, &path, &[]);
    assert_eq!(p["exit"], 0, "{p}");
    assert_eq!(p["evidence"]["legacy_work"]["issues"], json!([]));
    let a = apply(&f, &path, &p, &[]);
    assert_eq!(a["exit"], 0, "{a}");
    assert_eq!(fs::read(f.root.join("spec_git/policy.yaml")).unwrap(), old);
    let r = f.run(&[
        "migrate",
        "--rollback",
        a["evidence"]["transaction"].as_str().unwrap(),
    ]);
    assert_eq!(r["exit"], 0, "{r}");
    assert!(!f.root.join(".specgit.yaml").exists());
}

fn interrupt_migration(stage: &str) -> (Fixture, String, Value) {
    let (f, path) = fixture("github");
    let p = preview(&f, &path, &[]);
    assert_eq!(p["exit"], 0, "{p}");
    let planned = p["evidence"]["planned_changes"].as_array().unwrap();
    let point = match stage {
        "after_backup" => "before-write:0".to_owned(),
        "during_writes" => "before-write:2".to_owned(),
        "before_retirement" => {
            let index = planned
                .iter()
                .position(|change| {
                    Path::new(change["path"].as_str().unwrap())
                        .ends_with(".github/workflows/specgit-complete.yml")
                })
                .unwrap();
            format!("before-write:{}", index + 1)
        }
        "before_completion" => "before-commit".to_owned(),
        _ => panic!("unknown interruption stage: {stage}"),
    };
    let out = f
        .feature_command(&[
            "migrate",
            "--config-file",
            path.to_str().unwrap(),
            "--apply",
            "--expect",
            p["evidence"]["preview_sha256"].as_str().unwrap(),
        ])
        .env("SPECGIT_FIXTURE_ASSET_CRASH", point)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(99), "{out:?}");
    assert_eq!(f.writes(), 0);
    let transactions = PathBuf::from(git(&f.root, &["rev-parse", "--absolute-git-dir"]))
        .join("specgit-v2/assets/transactions");
    let mut dirs = fs::read_dir(transactions)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect::<Vec<_>>();
    assert_eq!(dirs.len(), 1);
    let dir = dirs.pop().unwrap();
    let journal: Value =
        serde_json::from_slice(&fs::read(dir.join("journal.json")).unwrap()).unwrap();
    assert_eq!(journal["state"], "prepared");
    assert_eq!(
        journal["entries"].as_array().unwrap().len(),
        planned.len() + 1
    );
    for entry in journal["entries"].as_array().unwrap() {
        if entry["before"].is_string() {
            assert!(dir.join(entry["backup"].as_str().unwrap()).is_file());
        }
    }
    let id = dir.file_name().unwrap().to_str().unwrap().to_owned();
    (f, id, journal)
}

fn rollback_interrupted_migration(f: &Fixture, id: &str) {
    let rollback = f.run(&["migrate", "--rollback", id]);
    assert_eq!(rollback["exit"], 0, "{rollback}");
    assert_eq!(f.writes(), 0);
    assert!(
        fs::read_to_string(f.root.join(".specgit.yaml"))
            .unwrap()
            .starts_with("version: 1")
    );
    assert!(
        f.root
            .join(".github/workflows/specgit-complete.yml")
            .exists()
    );
    assert_eq!(
        fs::read_to_string(f.root.join("AGENTS.md")).unwrap(),
        "Human prefix\n<!-- specgit:block:start -->\nold contract\n<!-- specgit:block:end -->\nHuman suffix\n"
    );
}

#[test]
fn migration_interrupted_after_durable_backup_can_roll_back() {
    let (f, id, journal) = interrupt_migration("after_backup");
    assert_eq!(journal["entries"][0]["before"], Value::Null);
    assert!(!Path::new(journal["entries"][0]["path"].as_str().unwrap()).exists());
    rollback_interrupted_migration(&f, &id);
}

#[test]
fn migration_interrupted_during_asset_writes_can_roll_back() {
    let (f, id, journal) = interrupt_migration("during_writes");
    assert!(Path::new(journal["entries"][0]["path"].as_str().unwrap()).exists());
    let first_asset = &journal["entries"][1];
    assert_ne!(first_asset["before"], first_asset["after"]);
    let written = Path::new(first_asset["path"].as_str().unwrap());
    match first_asset["after"].as_str() {
        Some(expected) => assert_eq!(specgit::assets::hash(&fs::read(written).unwrap()), expected),
        None => assert!(!written.exists()),
    }
    rollback_interrupted_migration(&f, &id);
}

#[test]
fn migration_interrupted_before_old_writer_retirement_can_roll_back() {
    let (f, id, journal) = interrupt_migration("before_retirement");
    let entries = journal["entries"].as_array().unwrap();
    let writer = f.root.join(".github/workflows/specgit-complete.yml");
    let writer_index = entries
        .iter()
        .position(|entry| entry["path"] == writer.to_str().unwrap())
        .unwrap();
    assert!(writer_index > 1);
    assert_eq!(
        specgit::assets::hash(&fs::read(&writer).unwrap()),
        entries[writer_index]["before"].as_str().unwrap()
    );
    assert!(
        fs::read_to_string(f.root.join(".specgit.yaml"))
            .unwrap()
            .starts_with("version: 1")
    );
    rollback_interrupted_migration(&f, &id);
}

#[test]
fn migration_interrupted_before_completion_preserves_user_edit_then_rolls_back() {
    let (f, id, journal) = interrupt_migration("before_completion");
    assert!(Path::new(journal["entries"][0]["path"].as_str().unwrap()).exists());
    assert!(
        !f.root
            .join(".github/workflows/specgit-complete.yml")
            .exists()
    );
    assert!(
        fs::read_to_string(f.root.join(".specgit.yaml"))
            .unwrap()
            .starts_with("version: 2")
    );
    let agents = f.root.join("AGENTS.md");
    let migrated = fs::read(&agents).unwrap();
    fs::write(&agents, b"user edit after interruption\n").unwrap();
    let conflict = f.run(&["migrate", "--rollback", &id]);
    assert_eq!(conflict["exit"], 3, "{conflict}");
    assert_eq!(conflict["diagnostics"][0]["code"], "rollback_conflict");
    assert_eq!(
        fs::read(&agents).unwrap(),
        b"user edit after interruption\n"
    );
    assert!(
        fs::read_to_string(f.root.join(".specgit.yaml"))
            .unwrap()
            .starts_with("version: 2")
    );
    fs::write(agents, migrated).unwrap();
    rollback_interrupted_migration(&f, &id);
}

#[test]
fn gitlab_business_document_mentioning_specgit_does_not_block_the_migration() {
    let (f, path) = fixture("gitlab");
    fs::create_dir_all(f.root.join(".gitlab")).unwrap();
    // The restored document is user content; the word only appears in a script.
    let business = "build:\n  script: echo specgit business\n";
    fs::write(f.root.join(".gitlab/specgit-business.yml"), business).unwrap();
    let routing = include_str!("fixtures/v1-gitlab-router.yml");
    fs::write(f.root.join(".gitlab-ci.yml"), routing).unwrap();
    let p = preview(&f, &path, &[]);
    assert_eq!(p["exit"], 0, "{p}");
    let a = apply(&f, &path, &p, &[]);
    assert_eq!(a["exit"], 0, "{a}");
    assert_eq!(
        fs::read_to_string(f.root.join(".gitlab-ci.yml")).unwrap(),
        business
    );
}

/// Migration that creates project guidance gives it the ordinary umask mode,
/// like init and setup, instead of the private owner-only default.
#[cfg(unix)]
#[test]
fn migration_creates_missing_guidance_with_the_umask_mode() {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let probe = tempfile::tempdir().unwrap();
    let expected = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o666)
        .open(probe.path().join("probe"))
        .unwrap()
        .metadata()
        .unwrap()
        .permissions()
        .mode()
        & 0o666;
    let (f, path) = fixture("github");
    fs::remove_file(f.root.join("AGENTS.md")).unwrap();
    let p = preview(&f, &path, &[]);
    assert_eq!(p["exit"], 0, "{p}");
    let a = apply(&f, &path, &p, &[]);
    assert_eq!(a["exit"], 0, "{a}");
    let agents = f.root.join("AGENTS.md");
    assert!(
        fs::read_to_string(&agents)
            .unwrap()
            .contains("<!-- specgit:v2:start -->")
    );
    assert_eq!(
        fs::metadata(&agents).unwrap().permissions().mode() & 0o777,
        expected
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

/// Contract between the writer and the reader of the migration backup (issue
/// 1012): the backup is the real one `migrate --apply` writes, not one built
/// from the format, and the project is then copied to another directory and
/// claimed there. The claim must keep the backup instead of refusing it as an
/// unrecognized file that names the recorded root.
#[test]
fn a_real_migrate_backup_is_kept_when_the_copied_project_is_claimed() {
    let (f, path) = fixture("github");
    let p = preview(&f, &path, &[]);
    let a = apply(&f, &path, &p, &[]);
    assert_eq!(a["exit"], 0, "{a}");
    let setup = f.run(&["setup", "--agent", "generic"]);
    assert_eq!(setup["exit"], 0, "{}", setup["diagnostics"]);
    let original_backup = PathBuf::from(a["evidence"]["backup"].as_str().unwrap());
    let backup: Value = serde_json::from_slice(&fs::read(&original_backup).unwrap()).unwrap();
    assert_eq!(backup["root"], json!(f.root), "{backup}");

    let copy = f.root.parent().unwrap().join("copy");
    copy_tree(&f.root, &copy);
    let git_dir = PathBuf::from(git(&copy, &["rev-parse", "--absolute-git-dir"]));
    let kept = git_dir
        .join("specgit-v2/migration")
        .join(original_backup.file_name().unwrap());
    let bytes = fs::read(&kept).unwrap();
    assert_eq!(bytes, fs::read(&original_backup).unwrap());
    let claim = |args: &[&str]| {
        let mut selected = vec!["setup", "--claim-root"];
        selected.extend(args);
        let out = f.command(&selected).current_dir(&copy).output().unwrap();
        serde_json::from_slice::<Value>(&out.stdout)
            .unwrap_or_else(|_| panic!("stdout={:?} stderr={:?}", out.stdout, out.stderr))
    };

    let dry = claim(&["--dry-run"]);
    assert_eq!(dry["ok"], true, "{dry}");
    let retained = dry["evidence"]["retained_migration_backups"]
        .as_array()
        .unwrap();
    assert_eq!(retained.len(), 1, "{dry}");
    assert_eq!(retained[0]["path"], json!(kept), "{dry}");
    let sha = dry["evidence"]["preview_sha256"].as_str().unwrap();
    let claimed = claim(&["--expect", sha]);
    assert_eq!(claimed["ok"], true, "{claimed}");
    assert_eq!(claimed["status"], "claimed", "{claimed}");
    assert_eq!(
        fs::read(&kept).unwrap(),
        bytes,
        "the backup is kept as found"
    );
}

/// Every file below `root`, `.git` included, by path.
fn tree(root: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    fn walk(base: &Path, dir: &Path, out: &mut std::collections::BTreeMap<PathBuf, Vec<u8>>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(base, &path, out);
            } else {
                out.insert(
                    path.strip_prefix(base).unwrap().to_owned(),
                    fs::read(&path).unwrap(),
                );
            }
        }
    }
    let mut out = std::collections::BTreeMap::new();
    walk(root, root, &mut out);
    out
}

/// `migrate` with the backup size bound lowered to 1024 bytes.
fn migrate_under_backup_limit(f: &Fixture, path: &Path, extra: &[&str]) -> Value {
    let mut args = vec!["migrate", "--config-file", path.to_str().unwrap()];
    args.extend(extra);
    let out = f
        .feature_command(&args)
        .env("SPECGIT_FIXTURE_BACKUP_LIMIT", "1024")
        .output()
        .unwrap();
    let value = serde_json::from_slice::<Value>(&out.stdout)
        .unwrap_or_else(|_| panic!("stdout={:?} stderr={:?}", out.stdout, out.stderr));
    assert_eq!(value["exit"].as_i64(), out.status.code().map(i64::from));
    value
}

/// A preview that is both blocked and over the backup bound fails with
/// `input_limit` first and still names the blocking integration after it, so
/// shrinking the backup does not reveal a second refusal.
#[test]
fn an_oversized_backup_refusal_still_names_what_blocks_the_migration() {
    let (f, path) = fixture("github");
    fs::write(
        f.root.join(".github/workflows/user-writer.yml"),
        "name: mine\nrun: node specgit-completion.js\n",
    )
    .unwrap();
    let blocked = preview(&f, &path, &[]);
    assert_eq!(blocked["status"], "preview_blocked", "{blocked}");

    let refused = migrate_under_backup_limit(&f, &path, &[]);
    assert_eq!(refused["exit"], 2, "{refused}");
    assert_eq!(refused["status"], "invalid_input", "{refused}");
    let diagnostics = refused["diagnostics"].as_array().unwrap();
    assert_eq!(diagnostics.len(), 2, "{refused}");
    assert_eq!(diagnostics[0]["code"], "input_limit");
    assert!(
        diagnostics[1]["message"]
            .as_str()
            .unwrap()
            .contains("unretired or unprovable v1 integration"),
        "{refused}"
    );
}

/// Issue 1057: a backup `setup --claim-root` could not read back is never
/// written. The size bound is lowered through the test fixture so the real
/// command can exceed it; the production value is covered by the unit test in
/// `migration_assets` and by `tests/claim_root.rs`.
#[test]
fn a_backup_above_the_size_the_claim_reads_is_refused_before_anything_is_written() {
    let (f, path) = fixture("github");
    let p = preview(&f, &path, &[]);
    assert_eq!(p["exit"], 0, "{p}");
    let before = tree(&f.root);
    let git_dir = PathBuf::from(git(&f.root, &["rev-parse", "--absolute-git-dir"]));
    assert!(!git_dir.join("specgit-v2").exists());
    let limited = |extra: &[&str]| migrate_under_backup_limit(&f, &path, extra);

    // The preview already says the backup cannot be written.
    let refused_preview = limited(&[]);
    assert_eq!(refused_preview["ok"], false, "{refused_preview}");
    assert_eq!(refused_preview["diagnostics"][0]["code"], "input_limit");
    assert_eq!(refused_preview["diagnostics"][0]["operation"], "migration");
    assert_eq!(refused_preview["exit"], 2, "{refused_preview}");
    assert_eq!(
        refused_preview["evidence"]["written"], false,
        "{refused_preview}"
    );
    assert!(
        refused_preview["evidence"]["inventory"]
            .as_array()
            .is_some_and(|items| !items.is_empty()),
        "the refusal still lists the inventory: {refused_preview}"
    );

    // Applying the reviewed digest is refused with no lock, backup, transaction
    // or retirement.
    let digest = p["evidence"]["preview_sha256"].as_str().unwrap();
    let refused = limited(&["--apply", "--expect", digest]);
    assert_eq!(refused["ok"], false, "{refused}");
    let diagnostic = &refused["diagnostics"][0];
    assert_eq!(diagnostic["code"], "input_limit", "{refused}");
    let message = diagnostic["message"].as_str().unwrap();
    assert!(message.contains("above the 1024 byte bound"), "{message}");
    assert!(
        diagnostic["remedy"]
            .as_str()
            .unwrap()
            .contains("Nothing was written")
    );
    assert!(!git_dir.join("specgit-v2").exists(), "no state was created");
    assert_eq!(before, tree(&f.root), "no file changed");

    // The refusal is not sticky: the same digest applies under the real bound
    // and writes the backup.
    let applied = apply(&f, &path, &p, &[]);
    assert_eq!(applied["exit"], 0, "{applied}");
    let backup = PathBuf::from(applied["evidence"]["backup"].as_str().unwrap());
    assert!(backup.is_file());
}
