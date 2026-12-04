//! Next actions describe native evidence and never grant mutation authorization.
use crate::{
    delivery_model::{AutoMerge, ReviewThreads},
    observation::{CheckOutcome, Observation as NativeObservation, Status},
    watch_store::{ActionKind, EventState, Goal, NEXT_ACTION_MAX_BYTES, NextAction},
};

pub(super) fn next_step(
    assessment: &NativeObservation,
    goal: Goal,
    request_id: u64,
    state: &EventState,
) -> NextAction {
    let evidence = &assessment.evidence;
    let request = evidence.request.as_ref();
    let codes: Vec<_> = assessment.diagnostics.iter().map(|d| &d.code).collect();
    let check_outcome = assessment.checks_outcome();
    let failed_checks: Vec<String> = evidence
        .checks
        .iter()
        .flatten()
        .filter(|check| check.failed())
        .map(|check| check.name.clone())
        .collect();
    let observed_issue_ids: Vec<u64> = evidence
        .issues
        .iter()
        .flatten()
        .map(|issue| issue.id)
        .collect();
    let open_issue_ids: Vec<u64> = evidence
        .issues
        .iter()
        .flatten()
        .filter(|issue| issue.state != "closed")
        .map(|issue| issue.id)
        .collect();
    let diagnostics: Vec<String> = codes
        .iter()
        .map(|code| {
            serde_json::to_value(code)
                .ok()
                .and_then(|value| value.as_str().map(str::to_owned))
                .unwrap_or_else(|| "unknown".into())
        })
        .collect();
    let (kind, message, command, requires_user_authorization, issue_ids) = if let Some(action) =
        checks_action(assessment, goal, request_id, state, &failed_checks)
    {
        action
    } else {
        match state {
        EventState::Completed => (
            ActionKind::Completed,
            "Native evidence confirms the selected request was merged and its associated issues were closed. No further action is indicated.".to_owned(),
            None,
            false,
            Vec::new(),
        ),
        EventState::MergedIssuesOpen => {
            let closure_preference = if evidence.close_issues_after_merge {
                "The Agent closure preference is on, but it does not grant authorization and this observer will not close issues."
            } else {
                "The Agent closure preference is off and this observer will not close issues."
            };
            (
                ActionKind::InspectOpenIssues,
                merged_issues_open_message(&open_issue_ids, closure_preference),
                Some(format!("specgit pr --status --request {request_id} --json")),
                false,
                open_issue_ids,
            )
        }
        EventState::ClosedUnmerged => (
            ActionKind::ReopenOrChooseFollowup,
            "The request is closed without native merge evidence. Choose explicitly whether to reopen it or select follow-up work; closure alone is not delivery completion.".into(),
            Some(format!("specgit pr --status --request {request_id} --json")),
            false,
            Vec::new(),
        ),
        EventState::ReviewFeedback => {
            let review = evidence.review.unwrap_or(ReviewThreads {
                unresolved: 0,
                total: 0,
            });
            (
                ActionKind::AddressReview,
                format!(
                    "The request has {} unresolved review threads out of {}. Read each unresolved thread on the platform, judge it on its merits, then fix the cause or reply with your reasoning. Comments, threads and approvals prove neither that a problem is resolved nor that the request is approved; they are not a completion criterion and do not authorize merging. Passing checks do not clear them, and review and merge remain separate native facts. Refresh native evidence before acting. After handling them, acknowledge this event ID with `inbox --ack`: a lifecycle watch then keeps waiting for the outcome while the same threads stay unresolved, and any change of counts or checks reports again.",
                    review.unresolved, review.total
                ),
                Some(format!("specgit pr --status --request {request_id} --json")),
                false,
                Vec::new(),
            )
        }
        EventState::IdentityChanged => (
            ActionKind::ReconcileSubscription,
            "The selected worktree, source, head, or target changed. Reconcile the subscription identity, then refresh native evidence.".into(),
            None,
            false,
            Vec::new(),
        ),
        EventState::Unknown if request.is_some_and(|request| request.is_locked()) => (
            ActionKind::RefreshNativeEvidence,
            "GitLab reports a transitional locked merge request. Merged, closed, and discussion-lock facts are not inferred. Inspect every reported diagnostic and refresh the exact request; do not create, ready, update, or retire it until a settled native state is read.".into(),
            Some(format!("specgit pr --status --request {request_id} --json")),
            false,
            Vec::new(),
        ),
        EventState::Unknown if assessment.status == Status::Merged => {
            let issue_ids = evidence
                .associations
                .as_ref()
                .map(|associations| associations.iter().map(|association| association.issue).collect())
                .unwrap_or(observed_issue_ids);
            (
                ActionKind::VerifyIssueClosure,
                "The request is merged, but native evidence does not confirm the associated issue set and closure. Refresh the request and issue facts; do not treat this as complete or close issues automatically.".into(),
                Some(format!("specgit pr --status --request {request_id} --json")),
                false,
                issue_ids,
            )
        }
        EventState::Unknown => (
            ActionKind::RefreshNativeEvidence,
            if diagnostics.is_empty() {
                "The native lifecycle is unknown. Refresh the exact request and inspect the returned facts before acting.".into()
            } else {
                format!("The native lifecycle is unknown because this observation reported {}. Refresh the exact request before acting; no missing fact is inferred.", diagnostics.join(", "))
            },
            Some(format!("specgit pr --status --request {request_id} --json")),
            false,
            Vec::new(),
        ),
        EventState::TimedOut | EventState::Cancelled => (
            ActionKind::ResumeSubscription,
            "The bounded observation stopped before confirming the goal. Resume this exact subscription to collect fresh native evidence.".into(),
            None,
            false,
            Vec::new(),
        ),
        EventState::Failed | EventState::ChecksPassed | EventState::ChecksCompleted | EventState::Pending => unreachable!("check states are interpreted by checks_action"),
    }
    };
    NextAction {
        kind,
        goal,
        request_id,
        request_state: request.map(|r| r.state.clone()),
        check_outcome,
        draft: request.map(|r| r.draft),
        auto_merge: evidence.auto_merge,
        close_issues_after_merge: evidence.close_issues_after_merge,
        issue_ids,
        failed_checks,
        diagnostics,
        message: if requires_user_authorization {
            format!(
                "{message} The Agent can execute scoped writes under existing task authorization; seek permission only for missing scope."
            )
        } else {
            message
        },
        command,
        requires_user_authorization,
    }
}

/// Keep the human preview within the persisted action bound. Only whole Issue
/// IDs enter the list; the omitted display entries are counted, not truncated.
fn merged_issues_open_message(ids: &[u64], closure_preference: &str) -> String {
    const PREFIX: &str = "The request is merged, but these associated issues remain open: ";
    let suffix = format!(". Read the current native status and issue facts. {closure_preference}");
    let list = |ids: &[u64]| {
        ids.iter()
            .map(|id| format!("#{id}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let complete = format!("{PREFIX}{}{suffix}", list(ids));
    if complete.len() <= NEXT_ACTION_MAX_BYTES {
        return complete;
    }
    let mut shown = Vec::new();
    for (index, id) in ids.iter().enumerate() {
        let omitted = ids.len() - index - 1;
        let omission = if omitted == 0 {
            String::new()
        } else {
            format!(" and {omitted} more")
        };
        let candidate = format!("{PREFIX}{}{omission}{suffix}", list(&ids[..=index]));
        if candidate.len() > NEXT_ACTION_MAX_BYTES {
            break;
        }
        shown.push(*id);
    }
    let omitted = ids.len() - shown.len();
    if shown.is_empty() {
        return format!(
            "{PREFIX}{omitted} open Issues were omitted from this bounded preview{suffix}"
        );
    }
    if omitted == 0 {
        return complete;
    }
    format!("{PREFIX}{} and {omitted} more{suffix}", list(&shown))
}

type SuggestedAction = (ActionKind, String, Option<String>, bool, Vec<u64>);

/// Keep the persisted action inside the event store's byte budget while the
/// structured `failed_checks` field retains every native name.
fn failed_message(failed_checks: &[String]) -> String {
    const PREFIX: &str = "Native checks failed";
    const SUFFIX: &str = "; inspect their logs, repair the cause, and observe the request again. A draft state does not hide failing checks.";
    let limit = crate::watch_store::NEXT_ACTION_MAX_BYTES;
    if failed_checks.is_empty() {
        return format!("{PREFIX}{SUFFIX}");
    }
    let complete = format!("{PREFIX}: {}{SUFFIX}", failed_checks.join(", "));
    if complete.len() <= limit {
        return complete;
    }
    let reserve = format!(" and {} more", failed_checks.len()).len();
    let mut kept: Vec<&str> = Vec::new();
    let mut used = PREFIX.len() + 2 + SUFFIX.len() + reserve;
    for name in failed_checks {
        let cost = name.len() + 2;
        if used + cost > limit {
            break;
        }
        kept.push(name);
        used += cost;
    }
    let omitted = failed_checks.len() - kept.len();
    let message = if kept.is_empty() {
        format!("{PREFIX}: {omitted} failed checks{SUFFIX}")
    } else {
        format!("{PREFIX}: {} and {omitted} more{SUFFIX}", kept.join(", "))
    };
    if message.len() <= limit {
        message
    } else {
        format!("{PREFIX}: {omitted} failed checks{SUFFIX}")
    }
}

fn checks_action(
    assessment: &NativeObservation,
    goal: Goal,
    request_id: u64,
    state: &EventState,
    failed_checks: &[String],
) -> Option<SuggestedAction> {
    let evidence = &assessment.evidence;
    let request = evidence.request.as_ref();
    let check_outcome = assessment.checks_outcome();
    let merge_registration = match evidence.auto_merge {
        Some(AutoMerge::Registered) => "Auto-merge is registered.",
        Some(AutoMerge::NotRegistered) => "Auto-merge is not registered.",
        Some(AutoMerge::Unknown) | None => {
            "Auto-merge registration is unknown from this observation."
        }
    };
    Some(match state {
        EventState::Failed => (
            ActionKind::RepairChecks,
            failed_message(failed_checks),
            None,
            false,
            Vec::new(),
        ),
        EventState::ChecksPassed if evidence.request.as_ref().is_some_and(|request| request.draft) => {
            let message = if goal == Goal::Checks {
                "The checks goal is satisfied, but this request is still a draft. The suggested ready action only marks it ready; it does not approve or merge it, and passing checks are not delivery completion."
            } else {
                "For the lifecycle goal, checks passed but this request is still a draft. Prepare it for review; marking it ready does not approve or merge it, and passing checks are not delivery completion."
            };
            (
                ActionKind::PrepareReview,
                message.into(),
                Some(format!("specgit pr --ready --request {request_id} --json")),
                true,
                Vec::new(),
            )
        }
        EventState::ChecksPassed if evidence.request.as_ref().is_some_and(|request| !request.draft) => {
            // A known zero is not approval either. Unresolved threads reach here only
            // under the checks goal, which waits for CI and does not report them as
            // review_feedback, so say so here; an unreadable count needs a pointer too.
            let review_note = match evidence.review {
                None => " Unresolved review threads could not be read; check them on the platform.",
                Some(review) if review.unresolved > 0 => {
                    " Unresolved review threads remain; read them on the platform."
                }
                Some(_) => "",
            };
            let message = if goal == Goal::Checks {
                format!("The checks goal is satisfied, but this is not delivery completion. The request is ready for platform review. {merge_registration} Review approval and merge are separate native facts and are not inferred; verify them on the platform.{review_note}")
            } else {
                format!("For the lifecycle goal, checks passed and the request is ready for platform review. {merge_registration} Review approval and merge are separate native facts and are not inferred; verify them on the platform before treating delivery as complete.{review_note}")
            };
            (
                ActionKind::ReviewOrMergeOnPlatform,
                message,
                Some(format!("specgit pr --status --request {request_id} --json")),
                true,
                Vec::new(),
            )
        }
        EventState::ChecksPassed => (
            ActionKind::RefreshNativeEvidence,
            "Checks passed, but the request's draft/ready state is unknown. Refresh the native request before choosing a review action.".into(),
            Some(format!("specgit pr --status --request {request_id} --json")),
            false,
            Vec::new(),
        ),
        EventState::ChecksCompleted => (
            ActionKind::InterpretChecks,
            "Checks completed with neutral or skipped results. Interpret their platform meaning; no merge eligibility or delivery completion is inferred.".into(),
            Some(format!("specgit pr --status --request {request_id} --json")),
            false,
            Vec::new(),
        ),
        EventState::Pending if check_outcome == CheckOutcome::Pending => {
            let (draft_context, draft_action, requires_user_authorization) = match request {
                Some(request) if request.draft => (
                    "This request remains a draft.",
                    "The Agent can prepare review and mark a reviewed draft ready under existing task authorization while CI runs, where the platform allows it.",
                    true,
                ),
                Some(_) => (
                    "The request is not marked as a draft.",
                    "This next step only refreshes status; no review state is changed while checks run.",
                    false,
                ),
                None => (
                    "The request's draft/ready state is unknown.",
                    "Refresh the native request before choosing a review action.",
                    false,
                ),
            };
            let goal_context = if goal == Goal::Checks {
                "The checks goal remains open."
            } else {
                "The lifecycle goal remains open."
            };
            (
                ActionKind::WaitForChecks,
                format!("Native checks are still running. {draft_context} Keep observing their result. {draft_action} Actual native required checks and review still govern merge. {goal_context}"),
                Some(format!("specgit pr --status --request {request_id} --json")),
                requires_user_authorization,
                Vec::new(),
            )
        }
        EventState::Pending => (
            ActionKind::InspectChecks,
            if goal == Goal::Checks {
                "The explicit checks goal remains open: no usable native check result is available. Refresh native evidence; absence is not a passing result."
            } else {
                "No usable native check result is available yet. Inspect the native check configuration and actual platform requirements; absent optional CI alone does not prevent review preparation, ready or authorized native delivery. This observation proves neither passing checks nor lifecycle completion."
            }.into(),
            Some(format!("specgit pr --status --request {request_id} --json")),
            goal == Goal::Lifecycle,
            Vec::new(),
        ),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::merged_issues_open_message;
    use crate::watch_store::NEXT_ACTION_MAX_BYTES;

    const OFF: &str =
        "The Agent closure preference is off and this observer will not close issues.";
    const ON: &str = "The Agent closure preference is on, but it does not grant authorization and this observer will not close issues.";

    fn legacy(ids: &[u64], closure_preference: &str) -> String {
        format!(
            "The request is merged, but these associated issues remain open: {}. Read the current native status and issue facts. {closure_preference}",
            ids.iter()
                .map(|id| format!("#{id}"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    }

    fn preview(ids: &[u64], closure_preference: &str) -> (Vec<u64>, usize) {
        let message = merged_issues_open_message(ids, closure_preference);
        assert!(message.len() <= NEXT_ACTION_MAX_BYTES, "{}", message.len());
        assert!(std::str::from_utf8(message.as_bytes()).is_ok());
        let list = message
            .strip_prefix("The request is merged, but these associated issues remain open: ")
            .unwrap()
            .split_once(". Read the current native status and issue facts.")
            .unwrap()
            .0;
        let (shown, omitted) = match list.split_once(" and ") {
            Some((shown, omitted)) => (
                shown,
                omitted
                    .strip_suffix(" more")
                    .unwrap()
                    .parse::<usize>()
                    .unwrap(),
            ),
            None => (list, 0),
        };
        let shown = if shown.is_empty() {
            Vec::new()
        } else {
            shown
                .split(", ")
                .map(|entry| entry.strip_prefix('#').unwrap().parse().unwrap())
                .collect()
        };
        (shown, omitted)
    }

    #[test]
    fn small_sets_keep_the_existing_message() {
        for preference in [OFF, ON] {
            for ids in [vec![1, 2, 3], vec![u64::MAX]] {
                assert_eq!(
                    merged_issues_open_message(&ids, preference),
                    legacy(&ids, preference)
                );
            }
        }
    }

    #[test]
    fn preview_omits_the_next_whole_id_near_the_byte_limit() {
        for preference in [OFF, ON] {
            let mut ids = vec![1];
            let mut next = u64::MAX;
            loop {
                let mut candidate = ids.clone();
                candidate.push(next);
                if legacy(&candidate, preference).len() > NEXT_ACTION_MAX_BYTES {
                    let near = merged_issues_open_message(&ids, preference);
                    assert_eq!(near, legacy(&ids, preference));
                    assert!(near.len() > NEXT_ACTION_MAX_BYTES - 64, "{}", near.len());
                    let bounded = merged_issues_open_message(&candidate, preference);
                    assert!(bounded.len() <= NEXT_ACTION_MAX_BYTES);
                    assert_ne!(bounded, legacy(&candidate, preference));
                    assert!(!bounded.contains(&format!("#{next}")));
                    let (shown, omitted) = preview(&candidate, preference);
                    assert_eq!(shown, candidate[..shown.len()]);
                    assert_eq!(shown.len() + omitted, candidate.len());
                    assert!(omitted > 0);
                    break;
                }
                ids = candidate;
                next -= 1;
            }
        }
    }

    #[test]
    fn preview_keeps_long_ids_whole_when_the_set_exceeds_the_bound() {
        for preference in [OFF, ON] {
            let ids: Vec<u64> = (0..100).map(|i| u64::MAX - i).collect();
            let bounded = merged_issues_open_message(&ids, preference);
            assert!(bounded.len() <= NEXT_ACTION_MAX_BYTES);
            let (shown, omitted) = preview(&ids, preference);
            assert_eq!(shown, ids[..shown.len()]);
            assert!(omitted > 0);
            assert_eq!(shown.len() + omitted, ids.len());
            assert!(bounded.contains(&format!(" and {omitted} more")));
        }
    }
}
