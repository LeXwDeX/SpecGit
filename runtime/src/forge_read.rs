//! Bounded read-only forge transport. No caller can supply a mutation or GraphQL document.
pub use crate::delivery_model::{Pagination, ProjectFacts};
pub use crate::forge_routes::encode;
use crate::{
    diagnostic::{Code, Diagnostic, classify_failure},
    identity::{Provider, Repository, validate_host},
    process::{Process, Request, resolve_executable},
};
use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct PaginatedRows {
    pub rows: Vec<Value>,
    pub pagination: Pagination,
}
/// Fixed query shared with the read transport and protocol fixtures. Callers can
/// provide only typed variables; no arbitrary GraphQL document is executable.
/// Each node carries the facts of its Issue, so the closing set needs no per-Issue read.
/// https://docs.github.com/en/graphql/reference/pulls#pullrequest
pub const CLOSING_ISSUES_QUERY: &str = r#"query SpecGitClosingIssues($owner: String!, $name: String!, $number: Int!, $after: String) {
  repository(owner: $owner, name: $name) {
    databaseId
    nameWithOwner
    pullRequest(number: $number) {
      number
      closingIssuesReferences(first: 100, after: $after) {
        nodes {
          number
          title
          body
          state
          stateReason
          updatedAt
          labels(first: 100) { nodes { name } pageInfo { hasNextPage } }
          repository { databaseId nameWithOwner }
        }
        pageInfo { hasNextPage endCursor }
      }
    }
  }
}"#;

/// Fixed query for the review threads of one request. As with the closing query,
/// callers can provide only typed variables. A thread's first comment carries the
/// account that started it; the request's own account is read in the same query,
/// so both logins come from one GraphQL namespace.
/// https://docs.github.com/en/graphql/reference/pulls#pullrequestreviewthread
pub const REVIEW_THREADS_QUERY: &str = r#"query SpecGitReviewThreads($owner: String!, $name: String!, $number: Int!, $after: String) {
  repository(owner: $owner, name: $name) {
    databaseId
    nameWithOwner
    pullRequest(number: $number) {
      number
      author { login }
      reviewThreads(first: 100, after: $after) {
        nodes {
          isResolved
          comments(first: 1) { nodes { author { login } } }
        }
        pageInfo { hasNextPage endCursor }
      }
    }
  }
}"#;

#[derive(Clone)]
pub struct ForgeRead {
    process: Process,
    executable: PathBuf,
    cwd: PathBuf,
    pub provider: Provider,
    pub host: String,
}
impl ForgeRead {
    pub fn new(
        process: Process,
        cwd: &Path,
        provider: Provider,
        host: &str,
    ) -> Result<Self, Diagnostic> {
        Self::with_executable(
            process,
            cwd,
            provider,
            host,
            resolve_executable(provider.executable())?,
        )
    }
    /// Explicit executable selection supports isolated native transports without
    /// changing global PATH or the user's authenticated configuration.
    pub fn with_executable(
        process: Process,
        cwd: &Path,
        provider: Provider,
        host: &str,
        executable: PathBuf,
    ) -> Result<Self, Diagnostic> {
        Ok(Self {
            process,
            executable: executable
                .canonicalize()
                .map_err(|_| Diagnostic::input("Selected executable is unavailable."))?,
            cwd: cwd.into(),
            provider,
            host: validate_host(host)?,
        })
    }
    /// Only GET is representable, and callers pass a relative native API route.
    pub async fn get(&self, endpoint: &str) -> Result<Value, Diagnostic> {
        if endpoint.is_empty()
            || endpoint.starts_with(['/', '-'])
            || endpoint.contains("://")
            || endpoint.contains(['#', '\n', '\r'])
            || endpoint.len() > 8192
        {
            return Err(Diagnostic::input(
                "A bounded relative native API endpoint is required.",
            ));
        }
        let operation = match self.provider {
            Provider::Github => "github_api_read",
            Provider::Gitlab => "gitlab_api_read",
        };
        let output = self
            .process
            .run(Request::new(&self.executable, &self.cwd, operation).args([
                "api",
                "--hostname",
                &self.host,
                "--method",
                "GET",
                endpoint,
            ]))
            .await?;
        if output.code != 0 {
            self.process.mark_inspection_incomplete();
            return Err(classify_failure(operation, &output.stderr));
        }
        serde_json::from_slice(&output.stdout).map_err(|_| {
            self.process.mark_inspection_incomplete();
            Diagnostic::new(Code::MalformedResponse, operation, "The native API returned malformed JSON.", "Inspect the selected CLI/API version; partial or malformed evidence cannot be accepted.")
        })
    }

    pub(crate) fn pagination_started(&self, page_limit: usize) {
        self.process.record_page_limit(page_limit);
    }

    pub(crate) fn page_fetched(&self) {
        self.process.record_page_fetched();
    }

    pub(crate) fn page_items_seen(&self, items: usize) {
        self.process.record_page_items(items);
    }

    pub(crate) fn mark_inspection_incomplete(&self) {
        self.process.mark_inspection_incomplete();
    }
    /// GitHub queries use POST on the wire, but this method accepts no operation,
    /// query document or endpoint from its caller. It can only read closing refs.
    pub(crate) async fn github_closing_issues_page(
        &self,
        owner: &str,
        name: &str,
        number: u64,
        after: Option<&str>,
    ) -> Result<Value, Diagnostic> {
        self.github_fixed_query_page(
            "github_closing_issues_read",
            CLOSING_ISSUES_QUERY,
            owner,
            name,
            number,
            after,
        )
        .await
    }

    /// Same fixed-query boundary as the closing read: it can only read the
    /// review threads of one request.
    pub(crate) async fn github_review_threads_page(
        &self,
        owner: &str,
        name: &str,
        number: u64,
        after: Option<&str>,
    ) -> Result<Value, Diagnostic> {
        self.github_fixed_query_page(
            "github_review_threads_read",
            REVIEW_THREADS_QUERY,
            owner,
            name,
            number,
            after,
        )
        .await
    }

    /// Private: only the two fixed constants above reach this transport, with
    /// the same four validated variables.
    async fn github_fixed_query_page(
        &self,
        operation: &'static str,
        query: &'static str,
        owner: &str,
        name: &str,
        number: u64,
        after: Option<&str>,
    ) -> Result<Value, Diagnostic> {
        if self.provider != Provider::Github {
            return Err(Diagnostic::input(
                "GitHub fixed GraphQL reads require a GitHub reader.",
            ));
        }
        if owner.is_empty()
            || name.is_empty()
            || owner.len() > 255
            || name.len() > 255
            || owner.chars().chain(name.chars()).any(char::is_control)
            || number == 0
            || number > i32::MAX as u64
            || after.is_some_and(|value| value.len() > 1024 || value.chars().any(char::is_control))
        {
            return Err(Diagnostic::input(
                "Invalid bounded GraphQL read query variables.",
            ));
        }
        let mut request = Request::new(&self.executable, &self.cwd, operation).args([
            "api",
            "--hostname",
            &self.host,
            "--method",
            "POST",
            "--input",
            "-",
            "graphql",
        ]);
        request.input = serde_json::to_vec(&serde_json::json!({
            "query": query,
            "variables": {"owner":owner,"name":name,"number":number,"after":after},
        }))
        .map_err(|_| malformed())?;
        let output = self.process.run(request).await?;
        let value = crate::input::json(&output.stdout, self.process.limits.output_bytes, 32);
        if output.code != 0 {
            // gh can emit typed GraphQL errors and partial data with nonzero exit.
            // Preserve those errors for protocol decoding, never the partial data.
            if let Ok(value) = value
                && value
                    .get("errors")
                    .and_then(Value::as_array)
                    .is_some_and(|errors| !errors.is_empty())
            {
                return Ok(value);
            }
            return Err(classify_failure(operation, &output.stderr));
        }
        value
    }

    pub async fn list(
        &self,
        endpoint: &str,
        key: Option<&str>,
        max_pages: usize,
    ) -> Result<Vec<Value>, Diagnostic> {
        let result = self.list_report(endpoint, key, max_pages).await?;
        if result.pagination.complete {
            Ok(result.rows)
        } else {
            self.process.mark_inspection_incomplete();
            Err(pagination_limit())
        }
    }

    pub async fn list_report(
        &self,
        endpoint: &str,
        key: Option<&str>,
        max_pages: usize,
    ) -> Result<PaginatedRows, Diagnostic> {
        if !(1..=100).contains(&max_pages) {
            return Err(Diagnostic::input(
                "Pagination budget must be between 1 and 100 pages.",
            ));
        }
        self.pagination_started(max_pages);
        let mut rows = vec![];
        let mut pages_fetched = 0;
        let mut items_seen = 0;
        for page in 1..=max_pages {
            let separator = if endpoint.contains('?') { '&' } else { '?' };
            let body = self
                .get(&format!("{endpoint}{separator}per_page=100&page={page}"))
                .await?;
            pages_fetched += 1;
            self.page_fetched();
            let values = key
                .map(|key| body.get(key).unwrap_or(&Value::Null))
                .unwrap_or(&body)
                .as_array()
                .ok_or_else(|| {
                    self.mark_inspection_incomplete();
                    malformed()
                })?;
            if values.len() > 100 {
                self.mark_inspection_incomplete();
                return Err(malformed());
            }
            items_seen += values.len();
            self.page_items_seen(values.len());
            rows.extend(values.iter().cloned());
            if values.len() < 100 {
                return Ok(PaginatedRows {
                    rows,
                    pagination: Pagination {
                        pages_fetched,
                        items_seen,
                        page_limit: max_pages,
                        complete: true,
                    },
                });
            }
        }
        Ok(PaginatedRows {
            rows,
            pagination: Pagination {
                pages_fetched,
                items_seen,
                page_limit: max_pages,
                complete: false,
            },
        })
    }
    pub async fn project(&self, repo: &Repository) -> Result<ProjectFacts, Diagnostic> {
        Ok(self.project_with_roles(repo).await?.0)
    }
    /// The same single project read, plus role facts decoded from that response.
    /// Role facts are evidence only; they never authorize a write.
    pub async fn project_with_roles(
        &self,
        repo: &Repository,
    ) -> Result<(ProjectFacts, crate::delivery_model::ProjectRolePermissions), Diagnostic> {
        if self.provider != repo.provider || self.host != repo.host {
            return Err(identity_error());
        }
        let endpoint = match self.provider {
            Provider::Github => format!("repos/{}", repo.path),
            Provider::Gitlab => format!("projects/{}", encode(&repo.path)),
        };
        let value = self.get(&endpoint).await?;
        let id = value
            .get("id")
            .and_then(Value::as_u64)
            .filter(|n| *n > 0)
            .ok_or_else(malformed)?;
        let path = value
            .get(if self.provider == Provider::Github {
                "full_name"
            } else {
                "path_with_namespace"
            })
            .and_then(Value::as_str)
            .ok_or_else(malformed)?;
        if !self.provider.same_path(path, &repo.path) {
            return Err(identity_error());
        }
        let default = value
            .get("default_branch")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(malformed)?;
        let cleanup = value
            .get(if self.provider == Provider::Github {
                "delete_branch_on_merge"
            } else {
                "remove_source_branch_after_merge"
            })
            .and_then(Value::as_bool);
        let closing = if self.provider == Provider::Gitlab {
            value
                .get("autoclose_referenced_issues")
                .and_then(Value::as_bool)
        } else {
            None
        };
        let role_permissions = match self.provider {
            Provider::Github => crate::delivery_model::ProjectRolePermissions::Github {
                has_issues: value.get("has_issues").and_then(Value::as_bool),
                admin: value.pointer("/permissions/admin").and_then(Value::as_bool),
                maintain: value
                    .pointer("/permissions/maintain")
                    .and_then(Value::as_bool),
                push: value.pointer("/permissions/push").and_then(Value::as_bool),
                triage: value
                    .pointer("/permissions/triage")
                    .and_then(Value::as_bool),
                pull: value.pointer("/permissions/pull").and_then(Value::as_bool),
            },
            Provider::Gitlab => {
                let project = value.pointer("/permissions/project_access");
                let group = value.pointer("/permissions/group_access");
                // Both-null appears in the Projects API examples. It carries no
                // positive or negative evidence about effective role permissions.
                let both_null =
                    project.is_some_and(Value::is_null) && group.is_some_and(Value::is_null);
                crate::delivery_model::ProjectRolePermissions::Gitlab {
                    issues_enabled: value.get("issues_enabled").and_then(Value::as_bool),
                    merge_requests_enabled: value
                        .get("merge_requests_enabled")
                        .and_then(Value::as_bool),
                    project_access_level: if both_null {
                        None
                    } else {
                        access_level(project)
                    },
                    group_access_level: if both_null { None } else { access_level(group) },
                }
            }
        };
        Ok((
            ProjectFacts {
                id,
                repository: repo.clone(),
                default_branch: default.into(),
                native_source_cleanup: cleanup,
                native_issue_closing: closing,
            },
            role_permissions,
        ))
    }
}
fn access_level(access: Option<&Value>) -> Option<u64> {
    match access {
        // GitLab explicitly returns null when this membership does not exist.
        Some(Value::Null) => Some(0),
        Some(value) => value.get("access_level").and_then(Value::as_u64),
        None => None,
    }
}
pub(crate) fn malformed() -> Diagnostic {
    Diagnostic::new(
        Code::MalformedResponse,
        "api_identity",
        "The native response lacks required typed identity fields.",
        "Verify the selected host/API and retry; unknown fields do not prove success.",
    )
}
fn identity_error() -> Diagnostic {
    Diagnostic::new(
        Code::IdentityMismatch,
        "api_identity",
        "The response does not match the selected repository identity.",
        "Check for transfer/rename or wrong host routing before adopting the returned project.",
    )
}
fn pagination_limit() -> Diagnostic {
    Diagnostic::new(
        Code::OutputLimit,
        "pagination",
        "The complete list exceeds the declared read budget.",
        "Narrow the native query; uninspected pages cannot establish absence or acceptance.",
    )
}
