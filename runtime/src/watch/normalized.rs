//! Compose bounded transport facts from pure state classification and next-action policy.
use super::{actions, classification, projection};
use crate::{
    observation::{CheckOutcome, Observation as NativeObservation, Status},
    project::Context,
    watch_store::{ActionKind, EventState, Goal, Identity, NextAction, Revision},
};

pub(super) struct Observation {
    pub revision: Revision,
    pub state: EventState,
    pub reason: String,
    pub next_step: NextAction,
    pub terminal: bool,
    pub retryable: bool,
    pub unknown_checks: bool,
    pub same_source_mismatch: bool,
    /// Set for `review_feedback` only; see `projection::feedback_key`.
    pub feedback_key: Option<String>,
    /// The native facts end any acknowledged review feedback: the request is
    /// settled, or its review threads were read with none unresolved.
    pub forgets_feedback: bool,
}

pub(super) fn normalized(
    assessment: &NativeObservation,
    context: &Context,
    goal: Goal,
    request_id: u64,
    declaration: Option<&str>,
) -> Observation {
    let evidence = &assessment.evidence;
    let request = evidence.request.as_ref();
    let revision = projection::revision(assessment, context, declaration);
    let classification::Classified {
        state,
        reason,
        terminal,
        retryable,
        unknown_checks,
    } = classification::classify(assessment, context, goal, &revision);
    let next_step = actions::next_step(assessment, goal, request_id, &state);
    let feedback_key = (state == EventState::ReviewFeedback)
        .then(|| projection::feedback_key(assessment, &revision.head));
    // An unknown count says nothing, so only a known count of zero or a settled
    // request ends the acknowledged feedback; threads that come back report again.
    let forgets_feedback = request.is_some_and(|r| matches!(r.state.as_str(), "merged" | "closed"))
        || (assessment.status == Status::Open
            && evidence.review.is_some_and(|review| review.unresolved == 0));
    Observation {
        revision,
        state,
        reason,
        next_step,
        terminal,
        retryable,
        unknown_checks,
        feedback_key,
        forgets_feedback,
        same_source_mismatch: request.is_some_and(|r| {
            evidence
                .project_id
                .is_some_and(|id| id > 0 && r.source_project == id && r.target_project == id)
                && evidence.target.as_deref() == Some(r.target.as_str())
                && Some(r.source.as_str()) == context.branch.as_deref()
        }),
    }
}

pub(super) fn empty_next_step(identity: &Identity, kind: ActionKind, message: &str) -> NextAction {
    NextAction {
        kind,
        goal: identity.goal,
        request_id: identity.request,
        request_state: None,
        check_outcome: CheckOutcome::Unobserved,
        draft: None,
        auto_merge: None,
        close_issues_after_merge: false,
        issue_ids: Vec::new(),
        failed_checks: Vec::new(),
        diagnostics: Vec::new(),
        message: message.into(),
        command: None,
        requires_user_authorization: false,
    }
}
pub(super) fn override_next_step(observation: &mut Observation, kind: ActionKind, message: &str) {
    observation.next_step.kind = kind;
    observation.next_step.message = message.into();
    observation.next_step.command = None;
    observation.next_step.requires_user_authorization = false;
}
