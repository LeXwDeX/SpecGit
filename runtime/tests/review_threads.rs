//! Native review-thread reads against both protocols: which threads count, and
//! that every unreadable or contradictory response is an error, never zero.
#![cfg(feature = "test-fixtures")]
use serde_json::{Value, json};
use specgit::{
    delivery_model::ReviewThreads,
    diagnostic::{Code, Diagnostic},
    forge,
    probe::ForgeRead,
    process::Process,
    project::{Provider, Repository},
};
use std::{fs, path::PathBuf};
const REVIEW_QUERY: &str = include_str!("fixtures/review-threads.graphql");
const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

struct Fixture {
    _root: tempfile::TempDir,
    file: PathBuf,
    reader: ForgeRead,
    repo: Repository,
}
impl Fixture {
    fn new(provider: Provider, extra: Value) -> Self {
        let root = tempfile::tempdir().unwrap();
        let cwd = root.path().canonicalize().unwrap();
        let file = cwd.join("native.json");
        let request = if provider == Provider::Github {
            json!({
                "id":141,"number":41,"title":"feat: review","body":"","labels":[],
                "draft":false,"state":"open","merged":false,"user":{"login":"fixture"},
                "head":{"ref":"feature","sha":HEAD,"repo":{"id":7}},
                "base":{"ref":"main","repo":{"id":7}},"updated_at":"2026-09-09T00:00:00Z"
            })
        } else {
            json!({
                "id":141,"iid":41,"number":41,"title":"feat: review","description":"",
                "labels":[],"draft":false,"state":"opened","source_branch":"feature",
                "target_branch":"main","sha":HEAD,"source_project_id":7,"target_project_id":7,
                "updated_at":"2026-09-09T00:00:00Z",
                "author":{"id":1,"username":"fixture","name":"Fixture"}
            })
        };
        let mut state = json!({
            "calls":[],"project":{"id":7,"full_name":"fixture/repo"},
            "request_fixture":true,"requests":[request]
        });
        state
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        fs::write(&file, serde_json::to_vec(&state).unwrap()).unwrap();
        let mut process = Process::default();
        // These tests assert counts, pagination and page budgets, not latency. The
        // per-command deadline is covered by `tests/process.rs`; here it only has
        // to stay out of the way when a loaded machine delays the fixture process,
        // which otherwise turns a page-budget result into `Code::Timeout`.
        process.limits.timeout = std::time::Duration::from_secs(300);
        process.environment.insert(
            "SPECGIT_FIXTURE_API_FILE".into(),
            file.clone().into_os_string(),
        );
        let reader = ForgeRead::with_executable(
            process,
            &cwd,
            provider,
            "forge.example",
            env!("CARGO_BIN_EXE_specgit-process-fixture").into(),
        )
        .unwrap();
        Self {
            _root: root,
            file,
            reader,
            repo: Repository {
                provider,
                host: "forge.example".into(),
                path: "fixture/repo".into(),
            },
        }
    }
    fn calls(&self) -> Vec<Value> {
        serde_json::from_slice::<Value>(&fs::read(&self.file).unwrap()).unwrap()["calls"]
            .as_array()
            .unwrap()
            .clone()
    }
    fn edit(&self, change: impl FnOnce(&mut Value)) {
        let mut state: Value = serde_json::from_slice(&fs::read(&self.file).unwrap()).unwrap();
        change(&mut state);
        fs::write(&self.file, serde_json::to_vec(&state).unwrap()).unwrap();
    }
    async fn read(&self) -> Result<ReviewThreads, Diagnostic> {
        let observed = forge::request(&self.reader, &self.repo, 41).await.unwrap();
        forge::review_threads(&self.reader, &self.repo, &observed).await
    }
}
fn counts(unresolved: u64, total: u64) -> ReviewThreads {
    ReviewThreads { unresolved, total }
}

/// A GitHub `reviewThreads` node: the first comment carries the starting account.
fn thread(resolved: bool, author: Option<&str>) -> Value {
    json!({
        "isResolved":resolved,
        "comments":{"nodes":[{"author":author.map(|login| json!({"login":login}))}]}
    })
}
/// A whole GraphQL response page.
fn page(author: Value, nodes: Vec<Value>, more: bool, cursor: Value) -> Value {
    json!({"data":{"repository":{
        "databaseId":7,"nameWithOwner":"fixture/repo",
        "pullRequest":{"number":41,"author":author,"reviewThreads":{
            "nodes":nodes,"pageInfo":{"hasNextPage":more,"endCursor":cursor}
        }}
    }}})
}
fn only_page(nodes: Vec<Value>) -> Value {
    json!({"review_graphql_pages":{"":page(json!({"login":"fixture"}), nodes, false, Value::Null)}})
}

/// A GitLab discussion as the discussions API returns it.
fn discussion(id: &str, notes: Vec<Value>) -> Value {
    json!({"id":id,"individual_note":notes.len() == 1 && notes[0]["type"] == Value::Null,"notes":notes})
}
/// A discussion note; `kind` is its `type` (null for a plain comment or system note).
fn note(
    id: u64,
    kind: Value,
    author: u64,
    system: bool,
    resolvable: bool,
    resolved: Option<bool>,
) -> Value {
    let mut note = json!({
        "id":id,"type":kind,"body":"The new branch drops the guard before the write.",
        "attachment":null,
        "author":{"id":author,"username":format!("user{author}"),"name":format!("User {author}"),
                  "state":"active","avatar_url":null,"web_url":format!("https://forge.example/user{author}")},
        "created_at":"2026-12-01T10:00:00.000Z","updated_at":"2026-12-01T10:00:00.000Z",
        "system":system,"noteable_id":141,"noteable_type":"MergeRequest","project_id":7,
        "resolvable":resolvable,"noteable_iid":41
    });
    if resolvable {
        note["resolved"] = json!(resolved.unwrap_or(false));
        note["resolved_by"] = if resolved == Some(true) {
            json!({"id":2,"username":"user2"})
        } else {
            Value::Null
        };
        note["resolved_at"] = if resolved == Some(true) {
            json!("2026-12-01T11:00:00.000Z")
        } else {
            Value::Null
        };
    }
    note
}
fn diff_note(id: u64, author: u64, resolved: bool) -> Value {
    note(id, json!("DiffNote"), author, false, true, Some(resolved))
}

#[tokio::test]
async fn github_counts_resolvable_threads_started_by_other_accounts() {
    let nodes = vec![
        thread(false, Some("chatgpt-codex-connector")),
        thread(true, Some("chatgpt-codex-connector")),
        // The request's own account, whatever the letter case, answers reviewers.
        thread(false, Some("Fixture")),
        thread(true, Some("fixture")),
        // A deleted account and a thread without a readable comment still count.
        thread(false, None),
        json!({"isResolved":false,"comments":{"nodes":[]}}),
        thread(false, Some("a-human")),
    ];
    let f = Fixture::new(Provider::Github, only_page(nodes));
    assert_eq!(f.read().await.unwrap(), counts(4, 5));
    let query: Vec<_> = f
        .calls()
        .into_iter()
        .filter(|call| call["endpoint"] == "graphql")
        .collect();
    assert_eq!(query.len(), 1);
    assert_eq!(query[0]["method"], "POST");
    assert_eq!(query[0]["body"]["query"], REVIEW_QUERY.trim_end());
    assert_eq!(
        query[0]["body"]["variables"],
        json!({"owner":"fixture","name":"repo","number":41,"after":null})
    );
    let document = query[0]["body"]["query"].as_str().unwrap();
    assert!(!document.contains("mutation"));
}

#[tokio::test]
async fn github_request_author_unknown_keeps_every_thread_countable() {
    let f = Fixture::new(
        Provider::Github,
        json!({"review_graphql_pages":{"":page(
            Value::Null,
            vec![thread(false, Some("fixture")), thread(false, None)],
            false,
            Value::Null
        )}}),
    );
    assert_eq!(f.read().await.unwrap(), counts(2, 2));
}

#[tokio::test]
async fn github_reads_every_page_of_threads() {
    let mut threads: Vec<_> = (0..250)
        .map(|_| thread(true, Some("chatgpt-codex-connector")))
        .collect();
    threads[120] = thread(false, Some("chatgpt-codex-connector"));
    threads[249] = thread(false, Some("a-human"));
    let f = Fixture::new(Provider::Github, json!({"review_threads":threads}));
    assert_eq!(f.read().await.unwrap(), counts(2, 250));
    let after: Vec<_> = f
        .calls()
        .into_iter()
        .filter(|call| call["endpoint"] == "graphql")
        .map(|call| call["body"]["variables"]["after"].clone())
        .collect();
    assert_eq!(
        after,
        [Value::Null, json!("review:100"), json!("review:200")]
    );
}

#[tokio::test]
async fn github_graphql_failures_are_errors_not_zero_threads() {
    for (failure, code) in [
        ("forbidden", Some(Code::PermissionDenied)),
        ("graphql_errors", Some(Code::PermissionDenied)),
        ("partial", None),
        ("malformed", Some(Code::MalformedResponse)),
    ] {
        let f = Fixture::new(
            Provider::Github,
            json!({"review_failure":failure,"review_threads":[thread(false, Some("a-human"))]}),
        );
        let error = f.read().await.expect_err(failure);
        if let Some(code) = code {
            assert_eq!(error.code, code, "{failure}: {error:?}");
        }
    }
}

#[tokio::test]
async fn github_contradictory_or_incomplete_pages_are_errors() {
    let author = || json!({"login":"fixture"});
    let good = || thread(false, Some("a-human"));
    let mut wrong_project = page(author(), vec![good()], false, Value::Null);
    wrong_project["data"]["repository"]["databaseId"] = json!(8);
    let mut wrong_name = page(author(), vec![good()], false, Value::Null);
    wrong_name["data"]["repository"]["nameWithOwner"] = json!("fixture/other");
    let mut wrong_request = page(author(), vec![good()], false, Value::Null);
    wrong_request["data"]["repository"]["pullRequest"]["number"] = json!(42);
    let mut no_author_key = page(author(), vec![good()], false, Value::Null);
    no_author_key["data"]["repository"]["pullRequest"]
        .as_object_mut()
        .unwrap()
        .remove("author");
    let mut no_state = page(author(), vec![good()], false, Value::Null);
    no_state["data"]["repository"]["pullRequest"]["reviewThreads"]["nodes"][0]
        .as_object_mut()
        .unwrap()
        .remove("isResolved");
    let mut two_comments = page(author(), vec![good()], false, Value::Null);
    two_comments["data"]["repository"]["pullRequest"]["reviewThreads"]["nodes"][0]["comments"]["nodes"] =
        json!([{"author":null},{"author":null}]);
    let mut no_comment_author_key = page(author(), vec![good()], false, Value::Null);
    no_comment_author_key["data"]["repository"]["pullRequest"]["reviewThreads"]["nodes"][0]["comments"]
        ["nodes"] = json!([{}]);
    let oversized = page(author(), vec![good(); 101], false, Value::Null);
    let cases = [
        ("project", wrong_project, Code::IdentityMismatch),
        ("repository name", wrong_name, Code::IdentityMismatch),
        ("request number", wrong_request, Code::IdentityMismatch),
        ("request author key", no_author_key, Code::MalformedResponse),
        ("resolution state", no_state, Code::MalformedResponse),
        ("two first comments", two_comments, Code::MalformedResponse),
        (
            "comment author key",
            no_comment_author_key,
            Code::MalformedResponse,
        ),
        ("101 nodes", oversized, Code::MalformedResponse),
        (
            "next page without cursor",
            page(author(), vec![good()], true, Value::Null),
            Code::MalformedResponse,
        ),
        (
            "next page without nodes",
            page(author(), vec![], true, json!("c1")),
            Code::MalformedResponse,
        ),
        ("null body", Value::Null, Code::MalformedResponse),
    ];
    for (name, response, code) in cases {
        let f = Fixture::new(
            Provider::Github,
            json!({"review_graphql_pages":{"":response}}),
        );
        let error = f.read().await.expect_err(name);
        assert_eq!(error.code, code, "{name}: {error:?}");
    }
}

#[tokio::test]
async fn github_repeated_cursor_and_unbounded_pages_are_errors() {
    let author = || json!({"login":"fixture"});
    let looping = json!({
        "":page(author(), vec![thread(false, Some("a-human"))], true, json!("c1")),
        "c1":page(author(), vec![thread(false, Some("a-human"))], true, json!("c1")),
    });
    let f = Fixture::new(Provider::Github, json!({"review_graphql_pages":looping}));
    assert_eq!(
        f.read().await.expect_err("repeated cursor").code,
        Code::MalformedResponse
    );
    let mut chain = serde_json::Map::new();
    for index in 0..12 {
        let key = if index == 0 {
            String::new()
        } else {
            format!("c{index}")
        };
        chain.insert(
            key,
            page(
                author(),
                vec![thread(false, Some("a-human"))],
                true,
                json!(format!("c{}", index + 1)),
            ),
        );
    }
    let f = Fixture::new(Provider::Github, json!({"review_graphql_pages":chain}));
    assert_eq!(
        f.read().await.expect_err("page budget").code,
        Code::OutputLimit
    );
    let reads = f
        .calls()
        .into_iter()
        .filter(|call| call["endpoint"] == "graphql")
        .count();
    assert_eq!(reads, 10, "the page budget bounds the reads");
}

#[tokio::test]
async fn gitlab_counts_only_resolvable_discussions_started_by_other_accounts() {
    let rows = vec![
        // A reviewer's open thread on a diff line.
        discussion("a1", vec![diff_note(1, 2, false)]),
        // The same reviewer's thread, resolved.
        discussion("a2", vec![diff_note(2, 2, true)]),
        // The merge request author's own thread is not feedback for the author.
        discussion("a3", vec![diff_note(3, 1, false)]),
        // GitLab writes system notes into the discussion list.
        discussion("a4", vec![note(4, Value::Null, 1, true, false, None)]),
        // A plain comment cannot be resolved, so it is not a review thread.
        discussion("a5", vec![note(5, Value::Null, 2, false, false, None)]),
        // The author's reply inside a reviewer's thread does not resolve it.
        discussion("a6", vec![diff_note(6, 2, false), diff_note(7, 1, false)]),
        // A general discussion started by a person is resolvable too.
        discussion(
            "a7",
            vec![note(
                8,
                json!("DiscussionNote"),
                3,
                false,
                true,
                Some(false),
            )],
        ),
    ];
    let f = Fixture::new(Provider::Gitlab, json!({"review_discussions":rows}));
    assert_eq!(f.read().await.unwrap(), counts(3, 4));
    let reads: Vec<_> = f
        .calls()
        .into_iter()
        .filter_map(|call| call["endpoint"].as_str().map(String::from))
        .filter(|endpoint| endpoint.contains("/discussions"))
        .collect();
    assert_eq!(
        reads,
        ["projects/fixture%2Frepo/merge_requests/41/discussions?per_page=100&page=1"]
    );
}

#[tokio::test]
async fn gitlab_reads_every_page_and_fails_past_its_budget() {
    let one = |index: usize, resolved: bool| {
        discussion(
            &format!("d{index}"),
            vec![diff_note(index as u64 + 10, 2, resolved)],
        )
    };
    let mut rows: Vec<_> = (0..101).map(|index| one(index, true)).collect();
    rows[100] = one(100, false);
    let f = Fixture::new(Provider::Gitlab, json!({"review_discussions":rows}));
    assert_eq!(f.read().await.unwrap(), counts(1, 101));

    let rows: Vec<_> = (0..1000).map(|index| one(index, true)).collect();
    let f = Fixture::new(Provider::Gitlab, json!({"review_discussions":rows}));
    assert_eq!(f.read().await.expect_err("budget").code, Code::OutputLimit);
}

#[tokio::test]
async fn gitlab_malformed_discussions_are_errors_not_a_smaller_count() {
    let good = || discussion("g1", vec![diff_note(1, 2, false)]);
    let drop_key = |mut row: Value, pointer: &str, key: &str| {
        row.pointer_mut(pointer)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove(key);
        row
    };
    let cases = [
        (
            "missing resolvable",
            drop_key(good(), "/notes/0", "resolvable"),
        ),
        ("missing system", drop_key(good(), "/notes/0", "system")),
        (
            "resolvable without state",
            drop_key(good(), "/notes/0", "resolved"),
        ),
        (
            "missing note author",
            drop_key(good(), "/notes/0", "author"),
        ),
        ("missing discussion id", drop_key(good(), "", "id")),
        (
            "no notes",
            json!({"id":"g2","individual_note":false,"notes":[]}),
        ),
    ];
    for (name, row) in cases {
        let f = Fixture::new(Provider::Gitlab, json!({"review_discussions":[row]}));
        assert_eq!(
            f.read().await.expect_err(name).code,
            Code::MalformedResponse,
            "{name}"
        );
    }
    let f = Fixture::new(
        Provider::Gitlab,
        json!({"review_discussions":[good(), good()]}),
    );
    assert_eq!(
        f.read().await.expect_err("duplicate").code,
        Code::MalformedResponse
    );
    // Without the author's identity the author's own threads cannot be excluded.
    let f = Fixture::new(Provider::Gitlab, json!({"review_discussions":[good()]}));
    f.edit(|state| {
        state["requests"][0]
            .as_object_mut()
            .unwrap()
            .remove("author");
    });
    assert_eq!(
        f.read().await.expect_err("no author").code,
        Code::MalformedResponse
    );
}
