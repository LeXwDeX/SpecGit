use super::{
    protocol::{WriteTransport, id, malformed, text},
    review_identity, review_malformed,
};
use crate::{
    delivery_model::{
        CandidateRead, CandidateSearch, HistoryIssue, Issue, PullRequest, ReviewThreads,
    },
    diagnostic::{Code, Diagnostic},
    forge_read::{ForgeRead, Pagination, encode},
    identity::Repository,
};
use serde_json::{Value, json};
pub(super) fn request_route(repo: &Repository, id: u64) -> String {
    format!("{}/pulls/{id}", prefix(repo))
}
pub(super) fn auto_merge(raw: &Value) -> crate::delivery_model::AutoMerge {
    use crate::delivery_model::AutoMerge;
    match raw.get("auto_merge") {
        Some(Value::Null) => AutoMerge::NotRegistered,
        Some(v)
            if v.get("merge_method")
                .and_then(Value::as_str)
                .is_some_and(|s| ["merge", "squash", "rebase"].contains(&s))
                && v.pointer("/enabled_by/id")
                    .and_then(Value::as_u64)
                    .is_some_and(|id| id > 0) =>
        {
            AutoMerge::Registered
        }
        _ => AutoMerge::Unknown,
    }
}

pub(crate) use crate::forge_routes::github_prefix as prefix;
fn labels(v: &Value) -> Result<Vec<String>, Diagnostic> {
    v.get("labels")
        .and_then(Value::as_array)
        .ok_or_else(malformed)?
        .iter()
        .map(|v| text(v, "name"))
        .collect()
}
fn body(v: &Value) -> Result<String, Diagnostic> {
    match v.get("body") {
        Some(Value::Null) => Ok(String::new()),
        Some(Value::String(s)) => Ok(s.clone()),
        _ => Err(malformed()),
    }
}
fn issue_value_with_reason(
    v: &Value,
    project_id: u64,
) -> Result<(Issue, Option<String>), Diagnostic> {
    let issue = issue_value(v, project_id)?;
    let state_reason = match v.get("state_reason") {
        None | Some(Value::Null) => None,
        Some(Value::String(reason)) => Some(reason.clone()),
        _ => return Err(malformed()),
    };
    Ok((issue, state_reason))
}
fn issue_value(v: &Value, _project_id: u64) -> Result<Issue, Diagnostic> {
    if v.get("pull_request").is_some() {
        return Err(Diagnostic::new(
            Code::IdentityMismatch,
            "issue",
            "The native object is not an issue in the selected project.",
            "Select an exact same-project issue ID.",
        ));
    }
    let state = text(v, "state")?;
    if !["open", "opened", "closed"].contains(&state.as_str()) {
        return Err(malformed());
    }
    Ok(Issue {
        id: id(v, "number")?,
        title: text(v, "title")?,
        body: body(v)?,
        labels: labels(v)?,
        state,
        updated_at: text(v, "updated_at")?,
    })
}
pub(crate) async fn issue(
    reader: &ForgeRead,
    repo: &Repository,
    project_id: u64,
    number: u64,
) -> Result<Issue, Diagnostic> {
    Ok(issue_read(reader, repo, project_id, number).await?.issue)
}

pub(crate) async fn issue_read(
    reader: &ForgeRead,
    repo: &Repository,
    project_id: u64,
    number: u64,
) -> Result<crate::delivery_model::IssueRead, Diagnostic> {
    let v = reader
        .get(&format!("{}/issues/{number}", prefix(repo)))
        .await?;
    let (result, _) = issue_value_with_reason(&v, project_id)?;
    if result.id != number {
        return Err(malformed());
    }
    Ok(crate::delivery_model::IssueRead {
        issue: result,
        milestone: milestone_context(&v, repo),
    })
}

pub(crate) async fn issue_with_reason(
    reader: &ForgeRead,
    repo: &Repository,
    project_id: u64,
    number: u64,
) -> Result<(Issue, Option<String>), Diagnostic> {
    let v = reader
        .get(&format!("{}/issues/{number}", prefix(repo)))
        .await?;
    let (issue, state_reason) = issue_value_with_reason(&v, project_id)?;
    if issue.id != number {
        return Err(malformed());
    }
    Ok((issue, state_reason))
}

fn milestone_context(raw: &Value, repo: &Repository) -> crate::delivery_model::MilestoneContext {
    use crate::delivery_model::{Milestone, MilestoneContext};
    let unknown = || MilestoneContext::Unknown {
        reason:
            "The GitHub milestone is missing, malformed, or has unverified repository identity."
                .into(),
    };
    let Some(value) = raw.get("milestone") else {
        return unknown();
    };
    if value.is_null() {
        return MilestoneContext::None;
    }
    let parsed = (|| {
        let id = id(value, "id").ok()?;
        let number = super::protocol::id(value, "number").ok()?;
        let title = text(value, "title").ok()?;
        let state = text(value, "state").ok()?;
        let url = text(value, "html_url").ok()?;
        // An exact native path proves the repository and number. No query,
        // credentials, escapes, fragment or parser normalization is accepted.
        if !["open", "closed"].contains(&state.as_str())
            || title.trim().is_empty()
            || !["https://", "http://"].iter().any(|scheme| {
                url.strip_prefix(scheme)
                    .and_then(|s| s.strip_suffix(&format!("/milestone/{number}")))
                    .is_some_and(|s| {
                        s.eq_ignore_ascii_case(&format!("{}/{}", repo.host, repo.path))
                    })
            })
        {
            return None;
        }
        Some(Milestone::Github {
            id,
            number,
            title,
            state,
            url,
        })
    })();
    parsed
        .map(|milestone| MilestoneContext::Linked { milestone })
        .unwrap_or_else(unknown)
}
fn title_query(query: &str) -> String {
    let summary = match crate::spec::title_header(query) {
        Ok(header) => header.summary,
        Err(_) => query,
    };
    let summary: String = summary
        .chars()
        .map(|c| {
            if matches!(c, ':' | '"' | '\\') || c.is_control() {
                ' '
            } else {
                c
            }
        })
        .collect();
    format!(
        "in:title \"{}\"",
        summary.split_whitespace().collect::<Vec<_>>().join(" ")
    )
}
fn verify_search_repository(row: &Value, repo: &Repository) -> Result<(), Diagnostic> {
    if !text(row, "repository_url")?
        .rsplit_once("/repos/")
        .is_some_and(|(_, path)| path.eq_ignore_ascii_case(&repo.path))
    {
        return Err(malformed());
    }
    Ok(())
}
pub(crate) async fn recent_issues(
    reader: &ForgeRead,
    repo: &Repository,
    project_id: u64,
) -> Result<Vec<Issue>, Diagnostic> {
    let mut issues = Vec::new();
    for state in ["open", "closed"] {
        let value = reader
            .get(&format!(
                "{}/issues?state={state}&sort=created&direction=desc&per_page=100",
                prefix(repo)
            ))
            .await?;
        let rows = value.as_array().ok_or_else(malformed)?;
        if rows.len() > 100 {
            return Err(malformed());
        }
        for row in rows.iter().filter(|row| row.get("pull_request").is_none()) {
            let issue = issue_value(row, project_id)?;
            if issue.state != state {
                return Err(malformed());
            }
            issues.push(issue);
        }
    }
    Ok(issues)
}
pub(crate) async fn candidates(
    reader: &ForgeRead,
    repo: &Repository,
    project_id: u64,
    query: &str,
) -> Result<CandidateSearch, Diagnostic> {
    let route = format!(
        "search/issues?q={}",
        encode(&format!(
            "repo:{} is:issue is:open {}",
            repo.path,
            title_query(query)
        ))
    );
    const PAGE_LIMIT: usize = 10;
    reader.pagination_started(PAGE_LIMIT);
    let mut rows = vec![];
    let mut pages_fetched = 0;
    let mut items_seen = 0;
    let mut complete = false;
    for page in 1..=PAGE_LIMIT {
        let value = reader
            .get(&format!("{route}&per_page=100&page={page}"))
            .await?;
        pages_fetched += 1;
        reader.page_fetched();
        let items = value
            .get("items")
            .and_then(Value::as_array)
            .ok_or_else(|| {
                reader.mark_inspection_incomplete();
                malformed()
            })?;
        if items.len() > 100 {
            reader.mark_inspection_incomplete();
            return Err(malformed());
        }
        items_seen += items.len();
        reader.page_items_seen(items.len());
        if value.get("incomplete_results").and_then(Value::as_bool) != Some(false) {
            reader.mark_inspection_incomplete();
            return Err(Diagnostic::new(
                Code::OutputLimit,
                "issue_search",
                "Native issue search is incomplete.",
                "Narrow the specification query or adopt exact issue IDs.",
            ));
        }
        rows.extend(items.iter().cloned());
        if items.len() < 100 {
            complete = true;
            break;
        }
    }
    if !complete {
        reader.mark_inspection_incomplete();
        return Err(Diagnostic::new(
            Code::OutputLimit,
            "issue_search",
            "Issue candidates exceed the complete search budget.",
            "Narrow the query or select exact IDs.",
        ));
    }
    let mut out = vec![];
    for row in rows {
        verify_search_repository(&row, repo)?;
        let candidate = issue(reader, repo, project_id, id(&row, "number")?).await?;
        // Search rows can lag behind an issue being closed.
        if candidate.state != "closed" {
            out.push(candidate);
        }
    }
    let (history, history_diagnostics) = match history(reader, repo, query).await {
        Ok(history) => (history, vec![]),
        Err(d) if d.code == Code::Cancelled => return Err(d),
        Err(d) => (vec![], vec![d]),
    };
    Ok(CandidateSearch {
        read: CandidateRead {
            issues: out,
            pagination: Pagination {
                pages_fetched,
                items_seen,
                page_limit: PAGE_LIMIT,
                complete,
            },
        },
        history,
        history_diagnostics,
    })
}

async fn history(
    reader: &ForgeRead,
    repo: &Repository,
    query: &str,
) -> Result<Vec<HistoryIssue>, Diagnostic> {
    let value = reader
        .get(&format!(
            "search/issues?q={}&per_page=20&page=1",
            encode(&format!(
                "repo:{} is:issue is:closed {}",
                repo.path,
                title_query(query)
            ))
        ))
        .await?;
    if value.get("incomplete_results").and_then(Value::as_bool) != Some(false) {
        return Err(Diagnostic::new(
            Code::OutputLimit,
            "issue_history",
            "Native closed issue search is incomplete.",
            "Inspect closed issues on the native platform; history is reference evidence only.",
        ));
    }
    let rows = value
        .get("items")
        .and_then(Value::as_array)
        .ok_or_else(malformed)?;
    if rows.len() > 20 {
        return Err(malformed());
    }
    rows.iter()
        .map(|row| {
            verify_search_repository(row, repo)?;
            if row.get("pull_request").is_some() || text(row, "state")? != "closed" {
                return Err(malformed());
            }
            Ok(HistoryIssue {
                id: id(row, "number")?,
                title: text(row, "title")?,
                state: "closed".into(),
                state_reason: optional_history_text(row, "state_reason")?,
                updated_at: text(row, "updated_at")?,
                url: optional_history_text(row, "html_url")?,
            })
        })
        .collect()
}

fn optional_history_text(row: &Value, key: &str) -> Result<Option<String>, Diagnostic> {
    match row.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        _ => Err(malformed()),
    }
}
pub(crate) async fn label_pool(
    reader: &ForgeRead,
    repo: &Repository,
) -> Result<Vec<String>, Diagnostic> {
    reader
        .list(&format!("{}/labels", prefix(repo)), None, 10)
        .await?
        .iter()
        .map(|v| text(v, "name"))
        .collect()
}
pub(crate) async fn pull_request(
    reader: &ForgeRead,
    repo: &Repository,
    number: u64,
) -> Result<PullRequest, Diagnostic> {
    let v = reader.get(&request_route(repo, number)).await?;
    request_value(&v, number)
}
pub(crate) fn request_value(v: &Value, number: u64) -> Result<PullRequest, Diagnostic> {
    let source = v.get("head").ok_or_else(malformed)?;
    let target = v.get("base").ok_or_else(malformed)?;
    let (source, target, head, source_project, target_project) = (
        text(source, "ref")?,
        text(target, "ref")?,
        text(source, "sha")?,
        id(source.get("repo").ok_or_else(malformed)?, "id")?,
        id(target.get("repo").ok_or_else(malformed)?, "id")?,
    );
    let mut state = text(v, "state")?;
    if v.get("merged")
        .and_then(Value::as_bool)
        .ok_or_else(malformed)?
    {
        state = "merged".into();
    }
    if !crate::identity::valid_oid(&head)
        || !["open", "opened", "closed", "merged"].contains(&state.as_str())
    {
        return Err(malformed());
    }
    let result = PullRequest {
        id: id(v, "number")?,
        title: text(v, "title")?,
        body: body(v)?,
        labels: labels(v)?,
        state,
        draft: v
            .get("draft")
            .and_then(Value::as_bool)
            .ok_or_else(malformed)?,
        head,
        source,
        target,
        source_project,
        target_project,
        updated_at: text(v, "updated_at")?,
    };
    if result.id != number {
        return Err(malformed());
    }
    Ok(result)
}
pub(crate) async fn has_open_issue_search_rows(
    reader: &ForgeRead,
    repo: &Repository,
    query: &str,
) -> Result<bool, Diagnostic> {
    let route = format!(
        "search/issues?q={}",
        encode(&format!(
            "repo:{} is:issue is:open {}",
            repo.path,
            title_query(query)
        ))
    );
    let mut found = false;
    for page in 1..=10 {
        let value = reader
            .get(&format!("{route}&per_page=100&page={page}"))
            .await?;
        if value.get("incomplete_results").and_then(Value::as_bool) != Some(false) {
            return Err(malformed());
        }
        let rows = value
            .get("items")
            .and_then(Value::as_array)
            .ok_or_else(malformed)?;
        if rows.len() > 100 {
            return Err(malformed());
        }
        found |= !rows.is_empty();
        if rows.len() < 100 {
            return Ok(found);
        }
    }
    Err(Diagnostic::new(
        Code::OutputLimit,
        "issue_search",
        "Issue candidate search exceeds the complete read budget.",
        "Inspect native candidates before recovery.",
    ))
}

pub(crate) async fn has_request_candidates(
    reader: &ForgeRead,
    repo: &Repository,
    source: &str,
) -> Result<bool, Diagnostic> {
    let owner = repo.path.split('/').next().ok_or_else(malformed)?;
    let route = format!(
        "{}/pulls?state=all&head={}",
        prefix(repo),
        encode(&format!("{owner}:{source}"))
    );
    Ok(!reader.list(&route, None, 10).await?.is_empty())
}

pub(crate) async fn request_candidates(
    reader: &ForgeRead,
    repo: &Repository,
    source: &str,
) -> Result<Vec<PullRequest>, Diagnostic> {
    let owner = repo.path.split('/').next().ok_or_else(malformed)?;
    let route = format!(
        "{}/pulls?state=all&head={}",
        prefix(repo),
        encode(&format!("{owner}:{source}"))
    );
    let rows = reader.list(&route, None, 10).await?;
    let mut results = vec![];
    for row in rows {
        // GitHub retains pull requests whose source fork has been deleted.
        if row.pointer("/head/repo").is_some_and(Value::is_null) {
            continue;
        }
        results.push(pull_request(reader, repo, id(&row, "number")?).await?);
    }
    Ok(results)
}
pub(crate) async fn branch_head(
    reader: &ForgeRead,
    repo: &Repository,
    branch: &str,
) -> Result<String, Diagnostic> {
    let value = reader
        .get(&format!("{}/{}", branches_route(repo), encode(branch)))
        .await?;
    if text(&value, "name")? != branch {
        return Err(malformed());
    }
    let sha = text(value.get("commit").ok_or_else(malformed)?, "sha")?;
    if !crate::identity::valid_oid(&sha) {
        return Err(malformed());
    }
    Ok(sha)
}
/// Proves at least one changed file, never an exhaustive diff inventory.
pub(crate) async fn has_changes(
    reader: &ForgeRead,
    repo: &Repository,
    base: &str,
    head: &str,
) -> Result<bool, Diagnostic> {
    if !crate::identity::valid_oid(base) || !crate::identity::valid_oid(head) {
        return Err(malformed());
    }
    let value = reader
        .get(&format!("{}/compare/{base}...{head}", prefix(repo)))
        .await?;
    let files = value
        .get("files")
        .and_then(Value::as_array)
        .ok_or_else(malformed)?;
    if value
        .get("ahead_by")
        .and_then(Value::as_u64)
        .ok_or_else(malformed)?
        == 0
    {
        return Ok(false);
    }
    Ok(!files.is_empty())
}
pub(crate) async fn add_request_labels(
    writer: &WriteTransport,
    number: u64,
    labels: &[String],
) -> Result<(), Diagnostic> {
    writer
        .write(
            "POST",
            &format!("{}/issues/{number}/labels", prefix(&writer.repo)),
            json!({"labels":labels}),
        )
        .await?;
    Ok(())
}
pub(crate) async fn ready(writer: &WriteTransport, number: u64) -> Result<(), Diagnostic> {
    writer
        .ready(vec![
            "pr".into(),
            "ready".into(),
            number.to_string(),
            "--repo".into(),
            format!("{}/{}", writer.repo.host, writer.repo.path),
        ])
        .await
}
pub(crate) async fn create_label(
    writer: &WriteTransport,
    tag: &crate::declaration::Tag,
) -> Result<(), Diagnostic> {
    writer
        .write(
            "POST",
            &format!("{}/labels", prefix(&writer.repo)),
            json!({"name":tag.name,"color":tag.color,"description":tag.description}),
        )
        .await?;
    Ok(())
}
pub(crate) async fn create_issue(
    writer: &WriteTransport,
    title: &str,
    body: &str,
    labels: &[String],
) -> Result<u64, Diagnostic> {
    let value = writer
        .write(
            "POST",
            &format!("{}/issues", prefix(&writer.repo)),
            json!({"title":title,"body":body,"labels":labels}),
        )
        .await?;
    id(&value, "number")
}
pub(crate) async fn create_request(
    writer: &WriteTransport,
    source: &str,
    target: &str,
    title: &str,
    body: &str,
) -> Result<u64, Diagnostic> {
    let value = writer
        .write(
            "POST",
            &format!("{}/pulls", prefix(&writer.repo)),
            json!({"head":source,"base":target,"title":title,"body":body,"draft":true}),
        )
        .await?;
    id(&value, "number")
}

fn branches_route(repo: &Repository) -> String {
    format!("{}/branches", prefix(repo))
}

pub use crate::forge_read::{CLOSING_ISSUES_QUERY, REVIEW_THREADS_QUERY};

/// Every closing-reference node of the request, by Issue ID, once the whole set
/// is proven complete and same-project. Facts are decoded later by `closing_fact`.
pub(super) async fn closing_nodes(
    reader: &ForgeRead,
    repo: &Repository,
    project_id: u64,
    request_id: u64,
) -> Result<Vec<Value>, Diagnostic> {
    use std::collections::{BTreeMap, BTreeSet};
    let (owner, name) = repo
        .path
        .split_once('/')
        .ok_or_else(super::closing_identity)?;
    if owner.is_empty() || name.is_empty() || name.contains('/') || request_id > i32::MAX as u64 {
        return Err(Diagnostic::input(
            "A GitHub owner/repository and bounded request number are required.",
        ));
    }
    let mut after: Option<String> = None;
    let mut cursors = BTreeSet::new();
    let mut by_issue = BTreeMap::new();
    for _ in 0..10 {
        let value = reader
            .github_closing_issues_page(owner, name, request_id, after.as_deref())
            .await?;
        if let Some(errors) = value.get("errors") {
            let errors = errors.as_array().ok_or_else(super::closing_malformed)?;
            if !errors.is_empty() {
                return Err(Diagnostic::new(
                    graphql_error_code(errors),
                    "closing_issues",
                    "GitHub did not return a complete closing-reference query result.",
                    "Inspect GraphQL field support and repository permissions; partial data is not complete native association evidence.",
                ));
            }
        }
        let repository = value
            .pointer("/data/repository")
            .ok_or_else(super::closing_malformed)?;
        closing_repository(repository, repo, project_id)?;
        let request = repository
            .get("pullRequest")
            .ok_or_else(super::closing_malformed)?;
        let number = request
            .get("number")
            .and_then(Value::as_u64)
            .filter(|id| *id > 0)
            .ok_or_else(super::closing_malformed)?;
        if number != request_id {
            return Err(super::closing_identity());
        }
        let connection = request
            .get("closingIssuesReferences")
            .ok_or_else(super::closing_malformed)?;
        let nodes = connection
            .get("nodes")
            .and_then(Value::as_array)
            .ok_or_else(super::closing_malformed)?;
        if nodes.len() > 100 {
            return Err(super::closing_malformed());
        }
        for node in nodes {
            let issue = node
                .get("number")
                .and_then(Value::as_u64)
                .filter(|id| *id > 0)
                .ok_or_else(super::closing_malformed)?;
            let project = node
                .get("repository")
                .ok_or_else(super::closing_malformed)?;
            closing_repository(project, repo, project_id)?;
            if by_issue.insert(issue, node.clone()).is_some() {
                return Err(super::closing_malformed());
            }
        }
        let page = connection
            .get("pageInfo")
            .ok_or_else(super::closing_malformed)?;
        let more = page
            .get("hasNextPage")
            .and_then(Value::as_bool)
            .ok_or_else(super::closing_malformed)?;
        if !more {
            return Ok(by_issue.into_values().collect());
        }
        let cursor = page
            .get("endCursor")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.len() <= 1024 && !s.chars().any(char::is_control))
            .ok_or_else(super::closing_malformed)?;
        if nodes.is_empty() || !cursors.insert(cursor.to_owned()) {
            return Err(super::closing_malformed());
        }
        after = Some(cursor.to_owned());
    }
    Err(super::closing_limit())
}

/// The Issue facts one closing-reference node embeds, normalized to the values
/// the REST issue read yields for the same Issue (`issue_value_with_reason`).
/// GraphQL enums are mapped explicitly. A missing field, an unknown enum value
/// or a label connection with another page is malformed, never a default.
pub(super) fn closing_fact(node: &Value) -> Result<(Issue, Option<String>), Diagnostic> {
    let state = match node.get("state").and_then(Value::as_str) {
        Some("OPEN") => "open",
        Some("CLOSED") => "closed",
        _ => return Err(malformed()),
    };
    let state_reason = match node.get("stateReason") {
        Some(Value::Null) => None,
        Some(Value::String(reason)) => Some(match reason.as_str() {
            "COMPLETED" => "completed",
            "NOT_PLANNED" => "not_planned",
            "REOPENED" => "reopened",
            "DUPLICATE" => "duplicate",
            _ => return Err(malformed()),
        }),
        _ => return Err(malformed()),
    };
    let issue = Issue {
        id: id(node, "number")?,
        title: text(node, "title")?,
        body: body(node)?,
        labels: closing_labels(node)?,
        state: state.into(),
        updated_at: text(node, "updatedAt")?,
    };
    Ok((issue, state_reason.map(String::from)))
}

/// A truncated label list would make the Issue differ from its exact read.
fn closing_labels(node: &Value) -> Result<Vec<String>, Diagnostic> {
    let connection = node.get("labels").ok_or_else(malformed)?;
    if connection
        .pointer("/pageInfo/hasNextPage")
        .and_then(Value::as_bool)
        != Some(false)
    {
        return Err(malformed());
    }
    let nodes = connection
        .get("nodes")
        .and_then(Value::as_array)
        .filter(|nodes| nodes.len() <= 100)
        .ok_or_else(malformed)?;
    nodes.iter().map(|label| text(label, "name")).collect()
}

fn closing_repository(
    value: &Value,
    repo: &Repository,
    expected_id: u64,
) -> Result<(), Diagnostic> {
    let id = value
        .get("databaseId")
        .and_then(Value::as_u64)
        .filter(|id| *id > 0)
        .ok_or_else(super::closing_malformed)?;
    let name = value
        .get("nameWithOwner")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .ok_or_else(super::closing_malformed)?;
    if id != expected_id || !name.eq_ignore_ascii_case(&repo.path) {
        return Err(super::closing_identity());
    }
    Ok(())
}

/// The failure class of a non-empty GraphQL `errors` array.
fn graphql_error_code(errors: &[Value]) -> Code {
    if errors.iter().any(|e| e["type"] == "FORBIDDEN") {
        Code::PermissionDenied
    } else if errors.iter().any(|e| e["type"] == "NOT_FOUND") {
        Code::AmbiguousNotFound
    } else if errors.iter().any(|e| e["type"] == "RATE_LIMITED") {
        Code::RateLimited
    } else if errors
        .iter()
        .any(|e| e["type"] == "undefinedField" || e["extensions"]["code"] == "undefinedField")
    {
        Code::UnsupportedOperation
    } else {
        Code::MalformedResponse
    }
}

/// The login of a GraphQL `Actor`, `None` for a deleted account. Any other
/// shape is malformed, so an unreadable author never counts as another account.
fn review_author(actor: Option<&Value>) -> Result<Option<String>, Diagnostic> {
    match actor {
        Some(Value::Null) => Ok(None),
        Some(actor) => Ok(Some(
            actor
                .get("login")
                .and_then(Value::as_str)
                .filter(|login| !login.is_empty())
                .ok_or_else(review_malformed)?
                .to_owned(),
        )),
        None => Err(review_malformed()),
    }
}

/// Count the resolvable review threads of one request that another account
/// started. GitHub's REST API exposes no resolution state, so this reads the
/// fixed `reviewThreads` query to the end of its bounded pages. A GraphQL error,
/// partial data, another identity or a missing field is an `Err`, never zero.
pub(super) async fn review_threads(
    reader: &ForgeRead,
    repo: &Repository,
    project_id: u64,
    request_id: u64,
) -> Result<ReviewThreads, Diagnostic> {
    use std::collections::BTreeSet;
    let (owner, name) = repo.path.split_once('/').ok_or_else(review_identity)?;
    if owner.is_empty() || name.is_empty() || name.contains('/') || request_id > i32::MAX as u64 {
        return Err(Diagnostic::input(
            "A GitHub owner/repository and bounded request number are required.",
        ));
    }
    let mut after: Option<String> = None;
    let mut cursors = BTreeSet::new();
    let mut counted = ReviewThreads {
        unresolved: 0,
        total: 0,
    };
    for _ in 0..10 {
        let value = reader
            .github_review_threads_page(owner, name, request_id, after.as_deref())
            .await?;
        if let Some(errors) = value.get("errors") {
            let errors = errors.as_array().ok_or_else(review_malformed)?;
            if !errors.is_empty() {
                return Err(Diagnostic::new(
                    graphql_error_code(errors),
                    "review_threads",
                    "GitHub did not return a complete review-thread query result.",
                    "Inspect GraphQL field support and repository permissions; partial data is not complete review evidence.",
                ));
            }
        }
        let repository = value
            .pointer("/data/repository")
            .ok_or_else(review_malformed)?;
        let same_repository = repository
            .get("databaseId")
            .and_then(Value::as_u64)
            .is_some_and(|id| id == project_id)
            && repository
                .get("nameWithOwner")
                .and_then(Value::as_str)
                .is_some_and(|name| name.eq_ignore_ascii_case(&repo.path));
        if !same_repository {
            return Err(review_identity());
        }
        let request = repository.get("pullRequest").ok_or_else(review_malformed)?;
        if request.get("number").and_then(Value::as_u64) != Some(request_id) {
            return Err(review_identity());
        }
        let request_author = review_author(request.get("author"))?;
        let connection = request.get("reviewThreads").ok_or_else(review_malformed)?;
        let nodes = connection
            .get("nodes")
            .and_then(Value::as_array)
            .filter(|nodes| nodes.len() <= 100)
            .ok_or_else(review_malformed)?;
        for node in nodes {
            let resolved = node
                .get("isResolved")
                .and_then(Value::as_bool)
                .ok_or_else(review_malformed)?;
            let comments = node
                .pointer("/comments/nodes")
                .and_then(Value::as_array)
                .filter(|comments| comments.len() <= 1)
                .ok_or_else(review_malformed)?;
            let starter = match comments.first() {
                Some(comment) => review_author(comment.get("author"))?,
                None => None,
            };
            // The request's own account answers its reviewers; that is not feedback.
            if starter.is_some()
                && request_author.as_deref().is_some_and(|author| {
                    starter
                        .as_deref()
                        .is_some_and(|starter| starter.eq_ignore_ascii_case(author))
                })
            {
                continue;
            }
            counted.total += 1;
            counted.unresolved += u64::from(!resolved);
        }
        let page = connection.get("pageInfo").ok_or_else(review_malformed)?;
        let more = page
            .get("hasNextPage")
            .and_then(Value::as_bool)
            .ok_or_else(review_malformed)?;
        if !more {
            return Ok(counted);
        }
        let cursor = page
            .get("endCursor")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.len() <= 1024 && !s.chars().any(char::is_control))
            .ok_or_else(review_malformed)?;
        if nodes.is_empty() || !cursors.insert(cursor.to_owned()) {
            return Err(review_malformed());
        }
        after = Some(cursor.to_owned());
    }
    Err(Diagnostic::new(
        Code::OutputLimit,
        "review_threads",
        "Native review threads exceed the complete read budget.",
        "Inspect the remaining native review threads; this partial response does not establish the count.",
    ))
}
