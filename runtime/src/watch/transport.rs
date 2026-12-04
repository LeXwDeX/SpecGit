//! Bounded polling owns leases, local revalidation and durable event publication.
use super::normalized::{Observation, empty_next_step, normalized, override_next_step};
use super::{ObservedEvents, Options, Timing, local_snapshot, timing};
use crate::{
    config,
    diagnostic::{Code, Diagnostic},
    observation::{self, Observation as NativeObservation},
    process::Process,
    project::{self, Context},
    watch_store::{self, ActionKind, EventState, Identity, KnownReview, Revision, Store},
};
use std::{
    path::Path,
    time::{Duration, Instant},
};

async fn observe(
    identity: &Identity,
    context: &Context,
    process: &Process,
    budget: Duration,
    cycle: &Cycle<'_>,
    verified: &mut Option<String>,
    known_review: &mut Option<KnownReview>,
) -> (Observation, Option<Diagnostic>, bool) {
    let read = async {
        let collected =
            observation::collect(identity.request, process.clone(), &context.root).await?;
        let fingerprint = collected.fingerprint(cycle.digest.as_deref());
        let candidate = normalized(
            &collected.assessment,
            context,
            identity.goal,
            identity.request,
            cycle.digest.as_deref(),
        );
        let complete = collected.complete();
        let terminal = candidate.terminal
            || collected
                .assessment
                .evidence
                .request
                .as_ref()
                .is_some_and(|r| matches!(r.state.as_str(), "merged" | "closed"));
        let assessment =
            if !cycle.once && complete && !terminal && verified.as_ref() == Some(&fingerprint) {
                // Two independent collections agree with this loop's verified facts.
                collected.assessment
            } else {
                collected.verify().await?
            };
        Ok::<_, Diagnostic>((assessment, (complete && !terminal).then_some(fingerprint)))
    };
    let result = tokio::time::timeout(budget, Box::pin(read)).await;
    let (mut assessment, persistence_failure, retired) = match result {
        Ok(Ok((assessment, fingerprint))) => {
            *verified = fingerprint;
            let (persistence_failure, retired) = retire_delivered(context, &assessment);
            (assessment, persistence_failure, retired)
        }
        Ok(Err(d)) => {
            *verified = None;
            (NativeObservation::unavailable(d), None, false)
        }
        Err(_) => {
            *verified = None;
            (
                NativeObservation::unavailable(Diagnostic::new(
                    Code::Timeout,
                    "watch",
                    "The native observation deadline expired.",
                    "Resume; partial evidence is not acceptance.",
                )),
                None,
                false,
            )
        }
    };
    // A failed review read must not flip the event between known and unknown.
    let carried = super::carry::carry_review(&mut assessment, known_review, watch_store::now());
    let mut observation = normalized(
        &assessment,
        context,
        identity.goal,
        identity.request,
        cycle.digest.as_deref(),
    );
    if carried {
        // The reused count is not a fresh read: keep the pointer an unknown count
        // gets. The guidance is outside the fingerprint, so no new event follows.
        append_bounded(
            &mut observation.next_step.message,
            " The latest review thread read failed, so the review thread counts in this observation come from an earlier read; check the threads on the platform.",
            watch_store::NEXT_ACTION_MAX_BYTES,
        );
    }
    (observation, persistence_failure, retired)
}

/// A verified merged read of this checkpoint's own request retires it. A failed
/// write leaves the checkpoint unchanged and stays visible to the caller.
fn retire_delivered(
    context: &Context,
    assessment: &NativeObservation,
) -> (Option<Diagnostic>, bool) {
    use crate::observation::Status;
    if !matches!(
        assessment.status,
        Status::Merged | Status::Completed | Status::MergedIssuesOpen
    ) || !assessment.diagnostics.is_empty()
        || assessment.evidence.repository.as_ref() != Some(&context.repository)
    {
        return (None, false);
    }
    let (Some(request), Some(project_id)) = (
        assessment.evidence.request.as_ref(),
        assessment.evidence.project_id,
    ) else {
        return (None, false);
    };
    match crate::selection::record_delivery(context, project_id, request) {
        Ok(Some(_)) => (None, true),
        Ok(None) => (None, false),
        Err(d) => (
            Some(crate::selection::delivered_persistence_failure(d, true)),
            false,
        ),
    }
}

struct Cycle<'a> {
    declaration: &'a config::Declaration,
    digest: &'a Option<String>,
    once: bool,
}

pub(super) async fn subscribe(
    o: Options,
    process: Process,
    cwd: &Path,
    stop_on_attention: bool,
) -> Result<(ObservedEvents, Option<Diagnostic>, Option<Diagnostic>, bool), Diagnostic> {
    let (initial, mut declaration, mut digest) = local_snapshot(&process, cwd).await?;
    let configured = declaration.observation.clone();
    let timing = timing(&o, &configured)?;
    let identity = Identity::new(&initial, &o.session, o.request, o.goal)?;
    let store = Store::new(identity.clone())?;
    let (_lock, lease) = store.lease(watch_store::now().saturating_add(timing.max_wait_seconds))?;
    let deadline = Instant::now() + Duration::from_secs(timing.max_wait_seconds);
    let subscription = Subscription {
        options: &o,
        process: &process,
        cwd,
        identity: &identity,
        deadline,
    };
    let mut failures = 0_u32;
    let mut unknown_checks = 0_u32;
    let mut context = initial;
    let mut verified = None;
    let mut known_review = store.known_review()?;
    let mut previous_digest = digest.clone();
    let mut first = true;
    let result = loop {
        let mut declaration_error = None;
        if !first {
            let snapshot = config::snapshot(&context.root)?;
            digest = snapshot.digest();
            let parsed = snapshot
                .bytes
                .as_deref()
                .ok_or_else(|| {
                    Diagnostic::input("Initialize a v2 project before observing a delivery.")
                })
                .and_then(config::Declaration::parse);
            match parsed {
                Ok(current) => declaration = current,
                Err(d) => declaration_error = Some(d),
            }
        }
        first = false;
        let cycle = Cycle {
            declaration: &declaration,
            digest: &digest,
            once: o.once,
        };
        let remaining = deadline.saturating_duration_since(Instant::now());
        let (mut observation, persistence_failure, retired) = if let Some(d) = declaration_error {
            verified = None;
            (
                normalized(
                    &NativeObservation::unavailable(d),
                    &context,
                    identity.goal,
                    identity.request,
                    digest.as_deref(),
                ),
                None,
                false,
            )
        } else {
            current_observation(
                &identity,
                &context,
                &process,
                remaining,
                &cycle,
                &mut verified,
                &mut known_review,
            )
            .await
        };
        refresh(
            &subscription,
            &mut context,
            &mut observation,
            previous_digest.as_deref(),
            &cycle,
        )
        .await?;
        previous_digest = digest.clone();
        // Local refresh may supersede otherwise verified native evidence.
        if observation.revision.local_head != context.head || observation.terminal {
            verified = None;
        }
        unknown_checks = if observation.state == EventState::Unknown && observation.unknown_checks {
            unknown_checks.saturating_add(1)
        } else {
            0
        };
        if unknown_checks >= 3 {
            observation.reason =
                "Native checks reported an unrecognized state in three observations.".into();
            override_next_step(
                &mut observation,
                ActionKind::RefreshNativeEvidence,
                "Repeated observations could not interpret the check state; inspect native checks and refresh the exact request before acting.",
            );
            observation.terminal = true;
        }
        finish_poll(&process, deadline, &mut observation);
        // A refresh or the deadline may have replaced the review_feedback state;
        // only a review_feedback event carries the key an acknowledgement refers to.
        let feedback_key = observation
            .feedback_key
            .take()
            .filter(|_| observation.state == EventState::ReviewFeedback);
        let state = store.publish_next_action(
            observation.revision,
            observation.state.clone(),
            observation.reason,
            observation.next_step,
            watch_store::Remembered {
                feedback_key,
                known_review: known_review.clone(),
                forgets_feedback: observation.forgets_feedback,
            },
            watch_store::now(),
        )?;
        // Review feedback is terminal for the lifecycle goal only until the Agent
        // has acknowledged this exact state: threads that nobody resolves would
        // otherwise end every later watch at once and hide the real outcome.
        // Any change of counts, head or checks is a new event and returns again.
        let acknowledged_feedback = observation.state == EventState::ReviewFeedback
            && state
                .events
                .last()
                .is_some_and(|event| event.acknowledged_at.is_some());
        if o.once
            || (observation.terminal && !acknowledged_feedback)
            || (stop_on_attention
                && configured.notify.contains(&config::Notification::Attention)
                && matches!(
                    observation.state,
                    EventState::ChecksPassed | EventState::ChecksCompleted
                ))
        {
            break (
                ObservedEvents {
                    state,
                    event_state: observation.state,
                },
                persistence_failure,
                retired,
            );
        }
        failures = if observation.retryable {
            failures.saturating_add(1).min(4)
        } else {
            0
        };
        let delay = backoff_delay(timing, failures, &lease.owner, deadline);
        let delay = if unknown_checks > 0 {
            delay.min(Duration::from_secs(2))
        } else {
            delay
        };
        tokio::select! { _ = tokio::time::sleep(delay) => {}, _ = process.cancellation.cancelled() => {} }
    };
    let release = store.release(&lease).err().map(release_diagnostic);
    Ok((result.0, result.1, release, result.2))
}

fn release_diagnostic(error: crate::diagnostic::Diagnostic) -> crate::diagnostic::Diagnostic {
    crate::diagnostic::Diagnostic::new(
        error.code,
        "release_watch_lease",
        &error.message,
        &error.remedy,
    )
}

fn append_bounded(text: &mut String, suffix: &str, limit: usize) {
    if text.len().saturating_add(suffix.len()) <= limit {
        text.push_str(suffix);
    }
}

struct Subscription<'a> {
    options: &'a Options,
    process: &'a Process,
    cwd: &'a Path,
    identity: &'a Identity,
    deadline: Instant,
}

async fn refresh(
    subscription: &Subscription<'_>,
    context: &mut Context,
    observation: &mut Observation,
    declaration_before: Option<&str>,
    cycle: &Cycle<'_>,
) -> Result<(), Diagnostic> {
    let o = subscription.options;
    let process = subscription.process;
    let cwd = subscription.cwd;
    let identity = subscription.identity;
    let deadline = subscription.deadline;
    if !process.cancellation.is_cancelled() && Instant::now() < deadline {
        let refreshed =
            tokio::time::timeout(deadline.saturating_duration_since(Instant::now()), async {
                let current = config::resolve(
                    process,
                    cwd,
                    cycle.declaration.remote.as_deref(),
                    cycle.declaration.provider,
                    None,
                )
                .await?;
                let local_ahead = observation.same_source_mismatch
                    && observation.revision.head != current.head
                    && project::git(
                        process,
                        &current.root,
                        &[
                            "merge-base",
                            "--is-ancestor",
                            &observation.revision.head,
                            &current.head,
                        ],
                    )
                    .await
                    .is_ok();
                Ok::<_, Diagnostic>((current, local_ahead))
            })
            .await;
        match refreshed {
            Ok(Ok((current, local_ahead)))
                if Identity::new(&current, &o.session, o.request, o.goal)? == *identity =>
            {
                if current.branch != context.branch || cycle.digest.as_deref() != declaration_before
                {
                    observation.state = EventState::IdentityChanged;
                    observation.reason = "Local branch/declaration changed during observation; the previous assessment was superseded.".into();
                    override_next_step(
                        observation,
                        ActionKind::ReconcileSubscription,
                        "The local branch or declaration changed during observation. Reconcile the subscription, then refresh native evidence.",
                    );
                    observation.revision.local_head = current.head.clone();
                    observation.terminal = true;
                } else if observation
                    .next_step
                    .request_state
                    .as_deref()
                    .is_some_and(|state| matches!(state, "merged" | "closed"))
                {
                    // The native request state is merged or closed. Local
                    // divergence stays in the revision and bounded guidance; it
                    // is never treated as new deliverable work for that request.
                    let divergent = context.dirty
                        || observation.revision.head != observation.revision.local_head
                        || current.head != context.head
                        || current.dirty != context.dirty;
                    if divergent {
                        match observation.state {
                            EventState::Completed => {
                                observation.next_step.message = "Native evidence confirms the selected request was merged and its associated issues were closed. This merged request accepts no new work; local commits or edits do not change that result. Start additional work from a new branch or worktree and select new Issues.".into();
                            }
                            EventState::MergedIssuesOpen => append_bounded(
                                &mut observation.reason,
                                " Local commits or edits do not change this native merge; this request accepts no new work. Start additional work from a new branch or worktree and select new Issues. The listed open Issues still require inspection.",
                                4096,
                            ),
                            EventState::Unknown => append_bounded(
                                &mut observation.reason,
                                " Local commits or edits do not change the native state. Verify the current request and issue facts first; additional local work requires a new branch or worktree and a new Issue selection.",
                                4096,
                            ),
                            EventState::ClosedUnmerged => append_bounded(
                                &mut observation.reason,
                                " Local commits or edits do not change this closed request, and a push cannot reopen it. Choose reopen or follow-up explicitly; additional local work requires a new branch or worktree and a new Issue selection.",
                                4096,
                            ),
                            _ => {}
                        }
                        observation.revision.local_head = current.head.clone();
                    }
                } else if local_ahead {
                    observation.state = EventState::Pending;
                    observation.reason = "Local commits are ahead of the selected native source head; previous success is superseded.".into();
                    override_next_step(
                        observation,
                        ActionKind::RefreshNativeEvidence,
                        "Local commits are ahead of the selected request. Push reviewed commits through the ordinary native workflow, then refresh native evidence.",
                    );
                    observation.next_step.requires_user_authorization = true;
                    observation.next_step.message.push_str(
                        " The Agent can execute this scoped push under existing task authorization; seek permission only for missing scope.",
                    );
                    observation.revision.local_head = current.head.clone();
                    observation.terminal = false;
                    observation.retryable = false;
                } else if current.head != context.head || current.dirty != context.dirty {
                    observation.state = EventState::Pending;
                    observation.reason = "Local changes superseded the assessment; the selected source branch will be observed again.".into();
                    override_next_step(
                        observation,
                        ActionKind::RefreshNativeEvidence,
                        "Local changes superseded this assessment. Continue the subscription and refresh native evidence for the current revision.",
                    );
                    observation.revision.local_head = current.head.clone();
                    observation.terminal = false;
                    observation.retryable = false;
                }
                *context = current;
            }
            Err(_) => {} // The deadline is classified below, after child cleanup.
            Ok(Err(d)) if d.code == Code::Cancelled => {}
            _ => {
                observation.state = EventState::IdentityChanged;
                observation.reason = "The subscriber worktree or project identity changed.".into();
                override_next_step(
                    observation,
                    ActionKind::ReconcileSubscription,
                    "The subscriber worktree or project identity changed. Reconcile the subscription, then refresh native evidence.",
                );
                observation.terminal = true;
            }
        }
    }
    Ok(())
}

async fn current_observation(
    identity: &Identity,
    context: &Context,
    process: &Process,
    remaining: Duration,
    cycle: &Cycle<'_>,
    verified: &mut Option<String>,
    known_review: &mut Option<KnownReview>,
) -> (Observation, Option<Diagnostic>, bool) {
    if remaining.is_zero() || process.cancellation.is_cancelled() {
        (
            Observation {
                revision: Revision {
                    head: context.head.clone(),
                    local_head: context.head.clone(),
                    target: String::new(),
                    declaration: String::new(),
                    evidence_digest: String::new(),
                },
                state: if process.cancellation.is_cancelled() {
                    EventState::Cancelled
                } else {
                    EventState::TimedOut
                },
                reason: "The bounded subscription remains resumable.".into(),
                next_step: empty_next_step(
                    identity,
                    ActionKind::ResumeSubscription,
                    "The bounded observation stopped before confirming the goal. Resume this exact subscription to collect fresh native evidence.",
                ),
                terminal: true,
                retryable: false,
                unknown_checks: false,
                same_source_mismatch: false,
                feedback_key: None,
                forgets_feedback: false,
            },
            None,
            false,
        )
    } else {
        observe(
            identity,
            context,
            process,
            remaining.min(Duration::from_secs(90)),
            cycle,
            verified,
            known_review,
        )
        .await
    }
}

fn finish_poll(process: &Process, deadline: Instant, observation: &mut Observation) {
    if process.cancellation.is_cancelled() || Instant::now() >= deadline {
        observation.state = if process.cancellation.is_cancelled() {
            EventState::Cancelled
        } else {
            EventState::TimedOut
        };
        observation.reason = "The bounded subscription remains resumable.".into();
        override_next_step(
            observation,
            ActionKind::ResumeSubscription,
            "The bounded observation stopped before confirming the goal. Resume this exact subscription to collect fresh native evidence.",
        );
        observation.terminal = true;
    }
    if observation.state == EventState::IdentityChanged {
        override_next_step(
            observation,
            ActionKind::ReconcileSubscription,
            "The selected worktree, source, head, or target changed. Reconcile the subscription, then refresh native evidence.",
        );
    }
}

fn backoff_delay(timing: Timing, failures: u32, owner: &str, deadline: Instant) -> Duration {
    let jitter = if failures == 0 {
        0
    } else {
        u64::from(owner.as_bytes()[failures as usize] % 3)
    };
    Duration::from_secs(
        timing
            .poll_seconds
            .saturating_mul(1 << failures)
            .saturating_add(jitter)
            .min(300),
    )
    .min(deadline.saturating_duration_since(Instant::now()))
}

#[cfg(test)]
mod tests {
    use super::release_diagnostic;
    use crate::diagnostic::{Code, Diagnostic};

    #[test]
    fn release_failure_keeps_the_cause_and_names_the_operation() {
        let error = Diagnostic::new(Code::LockBusy, "watch_state", "busy", "retry later");
        let diagnostic = release_diagnostic(error);
        assert_eq!(diagnostic.code, Code::LockBusy);
        assert_eq!(diagnostic.operation, "release_watch_lease");
        assert_eq!(diagnostic.message, "busy");
        assert_eq!(diagnostic.remedy, "retry later");
    }
}
