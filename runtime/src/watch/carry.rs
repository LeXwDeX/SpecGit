//! Keep a flaky optional read from rewriting the event fingerprint.
//!
//! The review thread list is an optional fact: a failed read leaves it unknown.
//! When the list is read well on one poll and fails on the next, the unknown
//! would enter the event reason and evidence digest, publish a new event for
//! each flip and eventually fill the bounded outbox. This rule is pure: the
//! caller supplies the clock and owns every read and write of the stored value.
use crate::{
    observation::{Observation as NativeObservation, Status},
    watch_store::KnownReview,
};

/// How long, in seconds, a failed review read may reuse the last successful one.
/// After that the thread list is reported as unknown again, so a persistent
/// failure is never hidden behind an old count.
pub(super) const CARRY_SECONDS: u64 = 600;

/// Remember a successful review read, or reuse the remembered one for a failed
/// read of the same open request head within [`CARRY_SECONDS`]. Unknown is never
/// turned into zero, and a settled request or a new head forgets the value.
/// Returns whether the evidence now holds a reused count, which the caller must
/// not present as a fresh read.
pub(super) fn carry_review(
    assessment: &mut NativeObservation,
    known: &mut Option<KnownReview>,
    now: u64,
) -> bool {
    let Some(request) = assessment.evidence.request.as_ref() else {
        // No request was observed (an unavailable read): there is nothing to
        // compare, so keep what is remembered for the next poll.
        return false;
    };
    // Only a settled request or a new head forgets the value. A transitional
    // status of the same open request (such as a locked merge request) keeps it.
    let settled = matches!(request.state.as_str(), "merged" | "closed");
    if settled || known.as_ref().is_some_and(|k| k.head != request.head) {
        *known = None;
    }
    if assessment.status != Status::Open {
        return false;
    }
    match assessment.evidence.review {
        Some(review) => {
            *known = Some(KnownReview {
                head: request.head.clone(),
                review,
                read_at: now,
            });
            false
        }
        None => {
            let Some(remembered) = known else {
                return false;
            };
            // A read time in the future (a clock set back) has no known age, so
            // it is not reused rather than reused without bound.
            if remembered.read_at <= now && now - remembered.read_at <= CARRY_SECONDS {
                assessment.evidence.review = Some(remembered.review);
                true
            } else {
                *known = None;
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CARRY_SECONDS, carry_review};
    use crate::{
        delivery_model::{PullRequest, ReviewThreads},
        diagnostic::{Code, Diagnostic},
        observation::{Observation, Status},
        watch_store::KnownReview,
    };

    fn open(head: &str, review: Option<ReviewThreads>) -> Observation {
        let mut observation = Observation::unavailable(Diagnostic::new(
            Code::NetworkFailed,
            "read",
            "message",
            "remedy",
        ));
        observation.diagnostics.clear();
        observation.status = Status::Open;
        observation.evidence.request = Some(PullRequest {
            id: 41,
            title: "fix: example".into(),
            body: "Closes #1".into(),
            labels: vec![],
            state: "opened".into(),
            draft: false,
            head: head.into(),
            source: "feature".into(),
            target: "main".into(),
            source_project: 7,
            target_project: 7,
            updated_at: "2026-10-25T00:00:00Z".into(),
        });
        observation.evidence.review = review;
        observation
    }
    const TWO_OF_THREE: ReviewThreads = ReviewThreads {
        unresolved: 2,
        total: 3,
    };

    #[test]
    fn a_failed_read_reuses_the_last_success_of_the_same_head() {
        let mut known = None;
        let mut first = open("a", Some(TWO_OF_THREE));
        assert!(!carry_review(&mut first, &mut known, 100), "a fresh read");
        assert_eq!(first.evidence.review, Some(TWO_OF_THREE));
        assert_eq!(known.as_ref().map(|k| k.read_at), Some(100));

        let mut failed = open("a", None);
        assert!(
            carry_review(&mut failed, &mut known, 100 + CARRY_SECONDS),
            "a reused count is reported as reused"
        );
        assert_eq!(failed.evidence.review, Some(TWO_OF_THREE));
        // Reusing a value is not a new read: the age keeps counting from 100.
        assert_eq!(known.as_ref().map(|k| k.read_at), Some(100));
    }

    #[test]
    fn a_failure_that_outlasts_the_window_is_unknown_again() {
        let mut known = None;
        carry_review(&mut open("a", Some(TWO_OF_THREE)), &mut known, 100);
        let mut failed = open("a", None);
        assert!(!carry_review(&mut failed, &mut known, 101 + CARRY_SECONDS));
        assert_eq!(failed.evidence.review, None, "unknown, never zero");
        assert!(known.is_none(), "an expired value is dropped");
    }

    #[test]
    fn a_new_success_replaces_the_remembered_value() {
        let mut known = None;
        carry_review(&mut open("a", Some(TWO_OF_THREE)), &mut known, 100);
        let changed = ReviewThreads {
            unresolved: 0,
            total: 3,
        };
        let mut next = open("a", Some(changed));
        carry_review(&mut next, &mut known, 160);
        assert_eq!(next.evidence.review, Some(changed));
        assert_eq!(known.map(|k| (k.review, k.read_at)), Some((changed, 160)));
    }

    #[test]
    fn nothing_is_invented_without_an_earlier_success() {
        let mut known = None;
        let mut failed = open("a", None);
        carry_review(&mut failed, &mut known, 100);
        assert_eq!(failed.evidence.review, None);
        assert!(known.is_none());
    }

    #[test]
    fn a_new_head_or_a_settled_request_forgets_the_value() {
        let remembered = || {
            Some(KnownReview {
                head: "a".into(),
                review: TWO_OF_THREE,
                read_at: 100,
            })
        };
        let mut known = remembered();
        let mut pushed = open("b", None);
        carry_review(&mut pushed, &mut known, 101);
        assert_eq!(pushed.evidence.review, None, "a new head is a new request");
        assert!(known.is_none());

        let mut known = remembered();
        let mut merged = open("a", None);
        merged.status = Status::Merged;
        if let Some(request) = merged.evidence.request.as_mut() {
            request.state = "merged".into();
        }
        carry_review(&mut merged, &mut known, 101);
        assert_eq!(merged.evidence.review, None);
        assert!(known.is_none());
    }

    #[test]
    fn a_transitional_status_of_the_same_request_keeps_the_value() {
        let mut known = Some(KnownReview {
            head: "a".into(),
            review: TWO_OF_THREE,
            read_at: 100,
        });
        let mut locked = open("a", None);
        locked.status = Status::Unknown;
        if let Some(request) = locked.evidence.request.as_mut() {
            request.state = "locked".into();
        }
        carry_review(&mut locked, &mut known, 101);
        assert_eq!(locked.evidence.review, None, "only an open request reuses");
        assert_eq!(known.as_ref().map(|k| k.read_at), Some(100));

        let mut failed = open("a", None);
        carry_review(&mut failed, &mut known, 102);
        assert_eq!(failed.evidence.review, Some(TWO_OF_THREE));
    }

    #[test]
    fn a_read_time_in_the_future_is_not_reused() {
        let mut known = Some(KnownReview {
            head: "a".into(),
            review: TWO_OF_THREE,
            read_at: 1_000,
        });
        let mut failed = open("a", None);
        carry_review(&mut failed, &mut known, 100);
        assert_eq!(
            failed.evidence.review, None,
            "unknown, never an ageless value"
        );
        assert!(known.is_none());
    }

    #[test]
    fn an_unavailable_read_keeps_the_value_for_the_next_poll() {
        let mut known = Some(KnownReview {
            head: "a".into(),
            review: TWO_OF_THREE,
            read_at: 100,
        });
        let mut unavailable =
            Observation::unavailable(Diagnostic::new(Code::Timeout, "watch", "message", "remedy"));
        carry_review(&mut unavailable, &mut known, 101);
        assert_eq!(unavailable.evidence.review, None);
        assert_eq!(known.map(|k| k.read_at), Some(100));
    }
}
