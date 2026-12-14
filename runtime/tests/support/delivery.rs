#[path = "executable.rs"]
pub(crate) mod executable;
#[path = "snapshot.rs"]
mod snapshot;
use serde_json::{Value, json};
use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
};
pub struct Fixture {
    _temp: tempfile::TempDir,
    pub root: PathBuf,
    state: PathBuf,
    bin: PathBuf,
}
impl Fixture {
    pub fn new(provider: &str) -> Self {
        Self::with_observation(provider, "")
    }
    pub fn with_observation(provider: &str, observation_yaml: &str) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path().canonicalize().unwrap();
        let root = base.join("project");
        fs::create_dir_all(&root).unwrap();
        for args in [
            vec!["init", "-b", "feature"],
            vec!["config", "user.name", "Fixture"],
            vec!["config", "user.email", "fixture@example.invalid"],
            vec![
                "remote",
                "add",
                "origin",
                "https://forge.example/fixture/repo.git",
            ],
        ] {
            assert!(
                Command::new("git")
                    .current_dir(&root)
                    .args(args)
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
        }
        fs::write(
            root.join(".specgit.yaml"),
            format!(
                "version: 2\nremote: origin\nprovider: {provider}\nvalidation:\n  labels: kind\n{observation_yaml}"
            ),
        )
        .unwrap();
        for args in [
            vec!["add", ".specgit.yaml"],
            vec!["commit", "-m", "fixture"],
        ] {
            assert!(
                Command::new("git")
                    .current_dir(&root)
                    // Finish fixture maintenance before tests snapshot .git.
                    // Detached maintenance can create/remove files after commit exits.
                    .args([
                        "-c",
                        "maintenance.autoDetach=false",
                        "-c",
                        "gc.autoDetach=false"
                    ])
                    .args(args)
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
        }
        let state = base.join("api.json");
        fs::write(&state,json!({"calls":[],"issues":[],"labels":[],"project":{"id":7,"full_name":"fixture/repo","path_with_namespace":"fixture/repo","default_branch":"main","delete_branch_on_merge":false,"remove_source_branch_after_merge":false}}).to_string()).unwrap();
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
        Self {
            _temp: temp,
            root,
            state,
            bin,
        }
    }
    pub fn run(&self, args: &[&str]) -> Value {
        let out = self.command(args).output().unwrap();
        let value: Value = serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|_| panic!("stdout={:?} stderr={:?}", out.stdout, out.stderr));
        assert_eq!(value["exit"].as_i64(), out.status.code().map(i64::from));
        value
    }
    #[allow(dead_code)]
    pub fn run_human(&self, args: &[&str]) -> Output {
        self.configure(args, executable::command(), false)
            .output()
            .unwrap()
    }
    pub fn command(&self, args: &[&str]) -> Command {
        self.configure(args, executable::command(), true)
    }
    /// Fault injection needs the feature-enabled test binary during installed-runtime qualification.
    #[allow(dead_code)]
    pub fn feature_command(&self, args: &[&str]) -> Command {
        self.configure(args, Command::new(env!("CARGO_BIN_EXE_specgit")), true)
    }
    #[allow(dead_code)]
    pub fn native_command(&self, args: &[&str]) -> Command {
        self.configure(args, Command::new(executable::binary()), true)
    }
    fn configure(&self, args: &[&str], mut command: Command, json: bool) -> Command {
        let mut paths = vec![self.bin.clone()];
        paths.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        command
            .current_dir(&self.root)
            .env("PATH", std::env::join_paths(paths).unwrap())
            .env("HOME", self.root.parent().unwrap())
            .env("LOCALAPPDATA", self.root.parent().unwrap())
            .env("XDG_DATA_HOME", self.root.parent().unwrap())
            .env("SPECGIT_FIXTURE_API_FILE", &self.state)
            .args(args);
        command.arg(if json { "--json" } else { "--human" });
        command
    }
    pub fn state(&self) -> Value {
        snapshot::read(&self.state)
    }
    /// Records an interrupted native Issue write in a GitHub fixture so host
    /// context hooks have recovery text to offer; without it they are silent.
    #[allow(dead_code)]
    pub async fn record_uncertain_write(&self) {
        use specgit::{
            identity::Provider,
            process::Process,
            selection::{IssueIntent, Locked, Selection},
        };
        let context = specgit::config::resolve(
            &Process::default(),
            &self.root,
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
                request: None,
                request_write_started: false,
                request_intent: None,
                delivered_request: None,
            })
            .unwrap();
    }
    /// Serialized with concurrently running fake forge processes.
    pub fn edit(&self, f: impl FnOnce(&mut Value)) {
        let _lock = snapshot::Lock::acquire(&self.state);
        let mut s = self.state();
        f(&mut s);
        snapshot::write(&self.state, &s);
    }
    pub fn writes(&self) -> usize {
        self.state()["calls"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|v| {
                v["method"] != "GET"
                    && !(v["method"] == "POST"
                        && v["endpoint"] == "graphql"
                        && (v["body"]["query"] == specgit::forge::github::CLOSING_ISSUES_QUERY
                            || v["body"]["query"] == specgit::forge::github::REVIEW_THREADS_QUERY))
            })
            .count()
    }
}
