//! Native facts and presentation normalization. No policy evaluation or write capability.
use crate::{
    delivery_context::Workspace,
    delivery_model::PullRequest,
    diagnostic::{Code, Diagnostic},
    forge, native_delivery,
    process::Process,
    selection, spec,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

pub use crate::observation_model::{
    AssociationSource, AutoMerge, CheckOutcome, Evidence, IssueAssociation, IssueStateReason,
    LocalApplicability, LocalApplicabilityReason, LocalApplicabilityStatus, Observation,
    ReviewThreads, Status, describe,
};

fn changed() -> Diagnostic {
    Diagnostic::new(
        Code::ConcurrentEdit,
        "observe",
        "Native request or related facts changed during observation.",
        "Read a fresh snapshot of the exact request.",
    )
}
pub async fn observe(request: Option<u64>, process: Process, cwd: &Path) -> Observation {
    observe_in_scope(request, Scope::Worktree, process, cwd).await
}
/// Read one exact request in the configured repository without applying it to this worktree.
pub async fn observe_explicit(request: u64, process: Process, cwd: &Path) -> Observation {
    observe_in_scope(Some(request), Scope::ExplicitReadOnly, process, cwd).await
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scope {
    Worktree,
    ExplicitReadOnly,
}
async fn observe_in_scope(
    request: Option<u64>,
    scope: Scope,
    process: Process,
    cwd: &Path,
) -> Observation {
    let result = async {
        let collected = collect_in_scope(request, scope, process, cwd).await?;
        collected.verify().await
    };
    match Box::pin(result).await {
        Ok(o) => o,
        Err(d) => Observation::unavailable(d),
    }
}
fn local_applicability(
    context: &crate::project::Context,
    local_target: &str,
    request: &PullRequest,
) -> LocalApplicability {
    let mut reasons = Vec::new();
    match context.branch.as_deref() {
        None => reasons.push(LocalApplicabilityReason::DetachedHead),
        Some(branch) if branch != request.source => {
            reasons.push(LocalApplicabilityReason::SourceBranchMismatch)
        }
        Some(_) => {}
    }
    if context.head != request.head {
        reasons.push(LocalApplicabilityReason::HeadMismatch);
    }
    if local_target != request.target {
        reasons.push(LocalApplicabilityReason::TargetMismatch);
    }
    let status = if reasons.is_empty() {
        LocalApplicabilityStatus::Applicable
    } else {
        LocalApplicabilityStatus::NotApplicable
    };
    LocalApplicability { status, reasons }
}
/// Private, unverified facts. Only the polling transport may compare successive
/// collections; ordinary callers still use `observe` and receive full readback.
pub(crate) struct Collected {
    workspace: Workspace,
    request: forge::RequestObservation,
    /// The native closing set with its Issue facts. The same read verifies it.
    native: Option<Vec<IssueFact>>,
    /// Associations outside the native set have no embedded copy, so each one
    /// is read on its own and read again by `verify`.
    single_reads: Vec<IssueFact>,
    checks: Option<Vec<crate::delivery_model::Check>>,
    review: Option<ReviewThreads>,
    pub(crate) assessment: Observation,
}
/// An Issue with its provider close reason.
type IssueFact = (crate::delivery_model::Issue, Option<String>);
impl Collected {
    /// Unlike the durable presentation projection, this covers private Issue and
    /// PR content, opaque native request fields, and local/native project identity.
    /// The opaque request's Debug representation is used only in this process.
    pub(crate) fn fingerprint(&self, declaration: Option<&str>) -> String {
        let w = &self.workspace;
        crate::assets::hash(
            &serde_json::to_vec(&(
                &self.assessment.evidence,
                &self.assessment.diagnostics,
                &self.native,
                format!("{:?}", self.request),
                (&w.context.git_dir, &w.context.remote, w.context.dirty),
                (w.facts.id, &w.facts.default_branch),
                declaration,
            ))
            .expect("collected facts serialize"),
        )
    }
    pub(crate) fn complete(&self) -> bool {
        self.assessment.diagnostics.is_empty()
            && self.assessment.evidence.native_closing_available
            && self.assessment.evidence.checks.is_some()
    }
    pub(crate) async fn verify(self) -> Result<Observation, Diagnostic> {
        let w = &self.workspace;
        let repo = &w.context.repository;
        for known in &self.single_reads {
            let fresh =
                native_delivery::issue_with_reason(&w.reader, repo, w.facts.id, known.0.id).await?;
            if fresh != *known {
                return Err(changed());
            }
        }
        // The closing read returns the facts of its Issues, so it also compares
        // their state and close reason, not only which Issues the set contains.
        if let Some(known) = &self.native
            && forge::closing_issue_facts(&w.reader, repo, w.facts.id, self.request.facts.id)
                .await?
                != *known
        {
            return Err(changed());
        }
        if !forge::unchanged(&w.reader, repo, &self.request).await? {
            return Err(changed());
        }
        w.unchanged().await?;
        // Review threads change on their own, so a decision that rests on them
        // is read twice like the checks. An unknown first read stays unknown,
        // and a failed readback makes the optional fact unknown instead of
        // discarding the rest of the verified observation.
        let mut review_unknown = false;
        if let Some(review) = self.review {
            match forge::review_threads(&w.reader, repo, &self.request).await {
                Ok(fresh) if fresh != review => return Err(changed()),
                Ok(_) => {}
                Err(d) if d.code == Code::Cancelled => return Err(d),
                Err(_) => review_unknown = true,
            }
        }
        if let Some(checks) = &self.checks
            && forge::checks(&w.reader, repo, &self.request).await? != *checks
        {
            return Err(changed());
        }
        let mut assessment = self.assessment;
        if review_unknown {
            assessment.evidence.review = None;
        }
        Ok(assessment)
    }
}
pub(crate) async fn collect(
    request: u64,
    process: Process,
    cwd: &Path,
) -> Result<Collected, Diagnostic> {
    collect_in_scope(Some(request), Scope::Worktree, process, cwd).await
}
async fn collect_in_scope(
    request: Option<u64>,
    scope: Scope,
    process: Process,
    cwd: &Path,
) -> Result<Collected, Diagnostic> {
    if request == Some(0) {
        return Err(Diagnostic::input("Request IDs must be positive."));
    }
    let w = Workspace::load(process, cwd).await?;
    let repo = &w.context.repository;
    // An explicit native identity does not depend on an unrelated local locator.
    // A usable matching checkpoint contributes provenance; it never gets repaired here.
    let selected_candidate = if let Some(number) = request {
        selection::read(&w.context).ok().flatten().filter(|s| {
            s.request == Some(number) && s.project_id == w.facts.id && s.target == w.target
        })
    } else {
        selection::read(&w.context)?
    };
    if scope == Scope::Worktree
        && request.is_none()
        && selected_candidate
            .as_ref()
            .is_some_and(|s| s.project_id != w.facts.id || s.target != w.target)
    {
        return Err(Diagnostic::new(
            Code::IdentityMismatch,
            "observe",
            "The selection belongs to another project or target.",
            "Select the exact native request.",
        ));
    }
    let number = if let Some(n) = request.or(selected_candidate.as_ref().and_then(|s| s.request)) {
        n
    } else {
        let rows = native_delivery::current_request_candidates(
            native_delivery::request_candidates(&w.reader, repo, w.branch()?).await?,
            &w.context.head,
        );
        if rows.len() != 1 {
            return Err(Diagnostic::new(
                Code::AmbiguousRequest,
                "observe",
                "Observation requires one exact native request.",
                "Supply its --request ID after inspecting the candidates.",
            ));
        }
        rows[0].id
    };
    let observed = forge::request(&w.reader, repo, number).await?;
    let r = &observed.facts;
    if r.target_project != w.facts.id || r.source_project != w.facts.id {
        return Err(Diagnostic::new(
            Code::IdentityMismatch,
            "observe",
            "The request belongs to another native project.",
            "Only observe requests returned by the configured repository; cross-project and fork reads are unsupported.",
        ));
    }
    if scope == Scope::Worktree
        && (Some(r.source.as_str()) != w.context.branch.as_deref() || r.target != w.target)
    {
        return Err(Diagnostic::new(
            Code::IdentityMismatch,
            "observe",
            "The request source/target is outside this worktree's observation scope.",
            "Use pr --status --request for same-repository read-only facts; watch and implicit observation remain bound to the local source and target.",
        ));
    }
    let selected = selected_candidate
        .filter(|selection| scope != Scope::ExplicitReadOnly || selection.target == r.target);
    let applicability = local_applicability(&w.context, &w.target, r);
    let mut evidence = Evidence {
        repository: Some(repo.clone()),
        project_id: Some(w.facts.id),
        request: Some(r.clone()),
        local_branch: w.context.branch.clone(),
        local_head: Some(w.context.head.clone()),
        target: Some(w.target.clone()),
        local_applicability: Some(applicability),
        auto_merge: Some(observed.auto_merge()),
        close_issues_after_merge: w.close_issues_after_merge(),
        ..Evidence::default()
    };
    let mut diagnostics = Vec::new();
    let mut associations = BTreeMap::<u64, Vec<AssociationSource>>::new();
    let mut native = None;
    // An unavailable set is diagnostic evidence. `?` is only for a set that
    // embeds an unreadable Issue, which failed the whole observation before the
    // Issues came with the set.
    match forge::closing_read(&w.reader, repo, w.facts.id, number).await? {
        forge::ClosingRead::Complete(facts) => {
            evidence.native_closing_available = true;
            for (issue, _) in &facts {
                associations
                    .entry(issue.id)
                    .or_default()
                    .push(AssociationSource::NativeClosing);
            }
            native = Some(facts);
        }
        forge::ClosingRead::Unavailable(d) => diagnostics.push(d),
    }
    let body_ids = match spec::references_for(repo.provider, &r.body) {
        Ok(ids) => ids,
        Err(d) => {
            diagnostics.push(d);
            BTreeSet::new()
        }
    };
    for id in &body_ids {
        associations
            .entry(*id)
            .or_default()
            .push(AssociationSource::BodyReference);
    }
    if let Some(selected) = selected.as_ref().filter(|s| s.request == Some(number)) {
        evidence.association_discrepancies = selected
            .issues
            .iter()
            .copied()
            .filter(|id| !associations.contains_key(id))
            .collect();
        for id in &selected.issues {
            associations
                .entry(*id)
                .or_default()
                .push(AssociationSource::LocalSelection);
        }
    }
    if associations.len() > 100 {
        return Err(Diagnostic::new(
            Code::OutputLimit,
            "observe",
            "Too many issue associations for one bounded observation.",
            "Inspect native associations in bounded groups.",
        ));
    }
    // Native closing Issues came with the closing set. Body references and
    // local selections outside it are separate resources, read one by one.
    let embedded: BTreeMap<u64, &IssueFact> = native
        .iter()
        .flatten()
        .map(|fact| (fact.0.id, fact))
        .collect();
    let mut issues = Vec::new();
    let mut issue_state_reasons = Vec::new();
    let mut single_reads = Vec::new();
    for id in associations.keys() {
        let (issue, state_reason) = match embedded.get(id) {
            Some(fact) => (*fact).clone(),
            None => {
                let fact =
                    native_delivery::issue_with_reason(&w.reader, repo, w.facts.id, *id).await?;
                single_reads.push(fact.clone());
                fact
            }
        };
        issues.push(issue);
        issue_state_reasons.push((*id, state_reason));
    }
    evidence.associations = Some(
        associations
            .into_iter()
            .map(|(issue, sources)| IssueAssociation { issue, sources })
            .collect(),
    );
    evidence.issue_state_reasons = Some(
        issue_state_reasons
            .iter()
            .map(|(issue, state_reason)| IssueStateReason {
                issue: *issue,
                state_reason: state_reason.clone(),
            })
            .collect(),
    );
    evidence.issues = Some(issues);
    if r.state != "merged" && r.state != "closed" {
        match forge::checks(&w.reader, repo, &observed).await {
            Ok(checks) => {
                if !checks.iter().all(|c| c.valid_for(r, &checks)) {
                    return Err(changed());
                }
                evidence.checks = Some(checks);
            }
            Err(d) => diagnostics.push(d),
        }
        // Review threads are an optional fact. A failed read stays unknown
        // (`None`) and adds no diagnostic, so it cannot mask a confirmed check
        // result; only cancellation is surfaced.
        match forge::review_threads(&w.reader, repo, &observed).await {
            Ok(review) => evidence.review = Some(review),
            Err(d) if d.code == Code::Cancelled => diagnostics.push(d),
            Err(_) => {}
        }
    }
    // `describe` can discard invalid facts. Keep the original readback inputs so
    // one-shot callers still verify every collected resource before describing it.
    let checks = evidence.checks.clone();
    let review = evidence.review;
    let mut result = describe(evidence);
    result.diagnostics.extend(diagnostics);
    Ok(Collected {
        workspace: w,
        request: observed,
        native,
        single_reads,
        checks,
        review,
        assessment: result,
    })
}
