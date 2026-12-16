//! Bounded local subscription intent and transport receipts, never remote truth.
use crate::{
    assets::{self, AssetStore, Snapshot},
    delivery_model::{AutoMerge, ReviewThreads},
    diagnostic::{Code, Diagnostic},
    identity::Repository,
    observation_model::CheckOutcome,
    project::Context,
};
use serde::{Deserialize, Serialize};
use std::{
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
pub const RETENTION: u64 = 7 * 24 * 60 * 60;
pub(crate) const NEXT_ACTION_MAX_BYTES: usize = 1024;
const MAX_EVENTS: usize = 64;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum Goal {
    Checks,
    Lifecycle,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub repository: Repository,
    pub worktree: PathBuf,
    pub git_dir: PathBuf,
    pub session: String,
    pub request: u64,
    pub goal: Goal,
}
impl Identity {
    pub fn new(
        context: &Context,
        session: &str,
        request: u64,
        goal: Goal,
    ) -> Result<Self, Diagnostic> {
        if !valid_session(session) || request == 0 {
            return Err(Diagnostic::input(
                "A valid session and positive native request ID are required.",
            ));
        }
        Ok(Self {
            repository: context.repository.clone(),
            worktree: context.root.clone(),
            git_dir: context.git_dir.clone(),
            session: session.into(),
            request,
            goal,
        })
    }
    pub fn key(&self) -> String {
        assets::hash(&serde_json::to_vec(self).expect("identity serializes"))
    }
}
pub fn valid_session(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EventState {
    Pending,
    ChecksPassed,
    ChecksCompleted,
    Completed,
    MergedIssuesOpen,
    ClosedUnmerged,
    Failed,
    ReviewFeedback,
    Unknown,
    TimedOut,
    Cancelled,
    IdentityChanged,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ActionKind {
    WaitForChecks,
    InspectChecks,
    RepairChecks,
    AddressReview,
    InterpretChecks,
    PrepareReview,
    ReviewOrMergeOnPlatform,
    InspectOpenIssues,
    VerifyIssueClosure,
    ReopenOrChooseFollowup,
    RefreshNativeEvidence,
    ReconcileSubscription,
    ResumeSubscription,
    Completed,
}
/// Typed, read-only guidance derived from the same native facts as the event.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct NextAction {
    pub kind: ActionKind,
    pub goal: Goal,
    pub request_id: u64,
    pub request_state: Option<String>,
    pub check_outcome: CheckOutcome,
    pub draft: Option<bool>,
    pub auto_merge: Option<AutoMerge>,
    pub close_issues_after_merge: bool,
    pub issue_ids: Vec<u64>,
    pub failed_checks: Vec<String>,
    pub diagnostics: Vec<String>,
    pub message: String,
    pub command: Option<String>,
    pub requires_user_authorization: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Revision {
    pub head: String,
    pub local_head: String,
    pub target: String,
    pub declaration: String,
    pub evidence_digest: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub id: String,
    pub fingerprint: String,
    pub revision: Revision,
    pub state: EventState,
    pub reason: String,
    pub next_action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_step: Option<NextAction>,
    /// Set on `review_feedback` events only: what an acknowledgement refers to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub feedback_key: Option<String>,
    pub observed_at: u64,
    pub validated_at: u64,
    pub acknowledged_at: Option<u64>,
    pub superseded: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lease {
    pub owner: String,
    pub pid: u32,
    pub started_at: u64,
    pub deadline: u64,
    pub polls_completed: u64,
}
/// The last review thread counts that a native read returned for one request
/// head. A later failed read may reuse them for a bounded time so a flaky read
/// does not rewrite the event fingerprint; they are never a fresh fact.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct KnownReview {
    /// The request head the counts were read for.
    pub head: String,
    /// The counts of that read.
    pub review: ReviewThreads,
    /// Unix seconds of that read; a reuse does not refresh it.
    pub read_at: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    pub version: u8,
    pub identity: Identity,
    pub sequence: u64,
    pub lease: Option<Lease>,
    pub events: Vec<Event>,
    pub expired_unacknowledged: u64,
    /// Written only while a review read has succeeded; an older CLI rejects a
    /// state that holds it as a malformed subscription.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub known_review: Option<KnownReview>,
    /// `feedback_key` of the last current `review_feedback` event that was
    /// acknowledged. An observation with the same key is the state the Agent
    /// already received, so it is recorded as acknowledged and does not end a
    /// watch. A `review_feedback` observation with another key, a known zero
    /// count or a settled request clears it; any other observation keeps it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acknowledged_feedback: Option<String>,
}
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
fn invalid() -> Diagnostic {
    Diagnostic::new(
        Code::OwnershipConflict,
        "watch_state",
        "The subscription state is malformed or belongs to another session/worktree.",
        "Preserve the state and inspect the exact subscription; pending events were not acknowledged.",
    )
}
fn root(identity: &Identity) -> Result<PathBuf, Diagnostic> {
    let base = identity.git_dir.join("specgit-v2");
    if !base.is_absolute() {
        return Err(Diagnostic::input("Observer state root must be absolute."));
    }
    assets::safe_path(&base)?;
    Ok(base.join("subscriptions").join(identity.key()))
}
pub fn read(identity: &Identity) -> Result<Option<State>, Diagnostic> {
    let path = root(identity)?.join("state.json");
    let snapshot = Snapshot::read(&path)?;
    let Some(bytes) = snapshot.bytes else {
        return Ok(None);
    };
    let state: State = serde_json::from_value(crate::input::json(
        &bytes,
        crate::declaration::MAX_BYTES,
        24,
    )?)
    .map_err(|_| invalid())?;
    validate(&state, identity)?;
    Ok(Some(state))
}
/// The bounds `watch` enforces on a stored state beyond its typed shape; a
/// state that fails them is malformed, not a subscription record.
pub(crate) fn validate(state: &State, identity: &Identity) -> Result<(), Diagnostic> {
    if state.version != 2
        || state.identity != *identity
        || state.events.len() > MAX_EVENTS
        || state
            .acknowledged_feedback
            .as_ref()
            .is_some_and(|fingerprint| fingerprint.len() != 64)
        || state.known_review.as_ref().is_some_and(|known| {
            known.head.len() > 128 || known.review.unresolved > known.review.total
        })
        || state.events.iter().any(|e| {
            e.feedback_key.as_ref().is_some_and(|key| key.len() != 64)
                || e.id.len() != 64
                || e.fingerprint.len() != 64
                || e.reason.len() > 4096
                || e.next_action.len() > NEXT_ACTION_MAX_BYTES
        })
        || state
            .events
            .iter()
            .enumerate()
            .any(|(i, e)| state.events[..i].iter().any(|old| old.id == e.id))
    {
        return Err(invalid());
    }
    Ok(())
}
/// What one observation asks the store to remember besides the event itself.
pub struct Remembered {
    /// Identifies the feedback a `review_feedback` event offers.
    pub feedback_key: Option<String>,
    /// The last successful review read; replaces the stored one, even by nothing.
    pub known_review: Option<KnownReview>,
    /// The observation ends any acknowledged feedback: the request is merged or
    /// closed, or its threads were read with none unresolved.
    pub forgets_feedback: bool,
}
/// One observation to record. `known_review` is `None` to leave the remembered
/// review counts alone and `Some` to replace them, including with nothing.
struct Publication {
    revision: Revision,
    state: EventState,
    reason: String,
    next_action: String,
    next_step: Option<NextAction>,
    feedback_key: Option<String>,
    forgets_feedback: bool,
    known_review: Option<Option<KnownReview>>,
}
pub struct Store {
    root: PathBuf,
    identity: Identity,
}
impl Store {
    pub fn new(identity: Identity) -> Result<Self, Diagnostic> {
        let root = root(&identity)?;
        let parent = root.parent().ok_or_else(invalid)?;
        let _registry = AssetStore::lock(&parent.join("registry"), &[], Duration::from_secs(1))?;
        if !root.exists() {
            for (count, entry) in std::fs::read_dir(parent)
                .map_err(|_| invalid())?
                .enumerate()
            {
                entry.map_err(|_| invalid())?;
                if count >= 128 {
                    return Err(Diagnostic::new(
                        Code::OutputLimit,
                        "watch_state",
                        "This state root reached its 128-subscription limit.",
                        "Inspect and explicitly reconcile retained project subscriptions; existing pending events were preserved.",
                    ));
                }
            }
        }
        drop(AssetStore::lock(
            &root.join("state-lock"),
            std::slice::from_ref(&root),
            Duration::from_secs(1),
        )?);
        Ok(Self { root, identity })
    }
    /// The stable OS lock verifies ownership, including after PID reuse. A saved
    /// PID/deadline is informational and never permission to steal a live lock.
    pub fn lease(&self, deadline: u64) -> Result<(AssetStore, Lease), Diagnostic> {
        let lock = AssetStore::lock(&self.root.join("lease"), &[], Duration::from_millis(100))?;
        let nonce =
            tempfile::NamedTempFile::new_in(self.root.join("lease")).map_err(|_| invalid())?;
        let owner =
            assets::hash(format!("{}:{}:{:?}", std::process::id(), now(), nonce.path()).as_bytes());
        let lease = Lease {
            owner,
            pid: std::process::id(),
            started_at: now(),
            deadline,
            polls_completed: 0,
        };
        self.update(|s| {
            s.lease = Some(lease.clone());
            Ok(())
        })?;
        Ok((lock, lease))
    }
    pub fn release(&self, lease: &Lease) -> Result<(), Diagnostic> {
        self.update(|s| {
            if s.lease.as_ref().is_none_or(|l| l.owner != lease.owner) {
                return Err(invalid());
            }
            s.lease = None;
            Ok(())
        })
        .map(|_| ())
    }

    /// Clear a lease only when it is past its deadline and no process holds the
    /// stable OS lease lock. Returns the current state when no cleanup applies.
    pub fn expire_lease(&self) -> Result<Option<State>, Diagnostic> {
        let Some(state) = read(&self.identity)? else {
            return Ok(None);
        };
        let Some(lease) = state.lease.as_ref() else {
            return Ok(Some(state));
        };
        if lease.deadline >= now() {
            return Ok(Some(state));
        }
        let lock = match AssetStore::lock(&self.root.join("lease"), &[], Duration::from_millis(1)) {
            Ok(lock) => lock,
            Err(d) if d.code == Code::LockBusy => return Ok(Some(state)),
            Err(d) => return Err(d),
        };
        let updated = self.update(|s| {
            if s.lease.as_ref().is_none_or(|l| l.deadline >= now()) {
                return Ok(());
            }
            s.lease = None;
            Ok(())
        })?;
        drop(lock);
        Ok(Some(updated))
    }
    fn update(
        &self,
        mutate: impl FnOnce(&mut State) -> Result<(), Diagnostic>,
    ) -> Result<State, Diagnostic> {
        let lock = AssetStore::lock(
            &self.root.join("state-lock"),
            std::slice::from_ref(&self.root),
            Duration::from_secs(1),
        )?;
        let path = self.root.join("state.json");
        let expected = Snapshot::read(&path)?;
        let mut state = read(&self.identity)?.unwrap_or_else(|| State {
            version: 2,
            identity: self.identity.clone(),
            sequence: 0,
            lease: None,
            events: vec![],
            expired_unacknowledged: 0,
            known_review: None,
            acknowledged_feedback: None,
        });
        mutate(&mut state)?;
        let bytes = serde_json::to_vec(&state).map_err(|_| invalid())?;
        if bytes.len() > crate::declaration::MAX_BYTES || state.events.len() > MAX_EVENTS {
            return Err(Diagnostic::new(
                Code::OutputLimit,
                "watch_state",
                "The bounded observer outbox is full.",
                "Inspect and acknowledge retained event IDs before resuming; no pending result was silently discarded.",
            ));
        }
        validate(&state, &self.identity)?;
        lock.checkpoint(&path, &expected, &bytes)?;
        Ok(state)
    }
    pub fn publish(
        &self,
        revision: Revision,
        state: EventState,
        reason: String,
        next_action: String,
        at: u64,
    ) -> Result<State, Diagnostic> {
        self.publish_inner(
            Publication {
                revision,
                state,
                reason,
                next_action,
                next_step: None,
                feedback_key: None,
                forgets_feedback: false,
                known_review: None,
            },
            at,
        )
    }
    pub fn publish_next_action(
        &self,
        revision: Revision,
        state: EventState,
        reason: String,
        next_step: NextAction,
        remembered: Remembered,
        at: u64,
    ) -> Result<State, Diagnostic> {
        self.publish_inner(
            Publication {
                revision,
                state,
                reason,
                next_action: next_step.message.clone(),
                next_step: Some(next_step),
                feedback_key: remembered.feedback_key,
                forgets_feedback: remembered.forgets_feedback,
                known_review: Some(remembered.known_review),
            },
            at,
        )
    }
    /// The review counts remembered by the last publication, for seeding a poll
    /// loop; `None` when no read has succeeded or the state does not exist yet.
    pub fn known_review(&self) -> Result<Option<KnownReview>, Diagnostic> {
        Ok(read(&self.identity)?.and_then(|s| s.known_review))
    }
    fn publish_inner(&self, publication: Publication, at: u64) -> Result<State, Diagnostic> {
        let Publication {
            revision,
            state,
            reason,
            next_action,
            next_step,
            feedback_key,
            forgets_feedback,
            known_review,
        } = publication;
        let fingerprint = assets::hash(
            &serde_json::to_vec(&(&revision, &state, &reason)).map_err(|_| invalid())?,
        );
        self.update(|s| {
            if let Some(lease) = &mut s.lease {
                lease.polls_completed = lease.polls_completed.saturating_add(1);
            }
            if let Some(known_review) = known_review {
                s.known_review = known_review;
            }
            s.events.retain(|e| {
                let expired = at.saturating_sub(e.observed_at) >= RETENTION;
                if expired && e.acknowledged_at.is_none() {
                    s.expired_unacknowledged = s.expired_unacknowledged.saturating_add(1);
                }
                !expired
            });
            if let Some(current) = s
                .events
                .last_mut()
                .filter(|e| e.fingerprint == fingerprint && !e.superseded)
            {
                current.validated_at = at;
                // An event written before the stable key existed has none. The
                // same observation fills it in, and an acknowledgement it already
                // holds becomes the remembered one, so an upgraded subscription
                // gets the same suppression as a new one.
                if state == EventState::ReviewFeedback
                    && current.feedback_key.is_none()
                    && feedback_key.is_some()
                {
                    current.feedback_key = feedback_key.clone();
                    if current.acknowledged_at.is_some() {
                        s.acknowledged_feedback = feedback_key;
                    }
                }
                if let Some(next_step) = next_step {
                    current.next_action = next_step.message.clone();
                    current.next_step = Some(next_step);
                } else if current.next_step.is_none() {
                    current.next_action = next_action;
                }
                return Ok(());
            }
            for event in &mut s.events {
                event.superseded = true;
            }
            // Acknowledged superseded receipts may be compacted. Unacknowledged
            // events remain until the explicit retention policy expires them.
            s.events.retain(|e| e.acknowledged_at.is_none());
            // The Agent already acknowledged exactly this review feedback: record
            // it as received instead of offering the same notice again. Because
            // it is acknowledged, a later event compacts it away.
            let received = state == EventState::ReviewFeedback
                && feedback_key.is_some()
                && s.acknowledged_feedback == feedback_key;
            // Any other review state ends the acknowledged one: a review_feedback
            // state with another key, no unresolved thread or a settled request.
            // Threads that come back, or a reopened request, are new feedback and
            // report again. Any other observation keeps it: an unknown count,
            // `timed_out`, or a `failed` check that outranks unresolved feedback.
            if !received && (forgets_feedback || state == EventState::ReviewFeedback) {
                s.acknowledged_feedback = None;
            }
            s.sequence = s.sequence.checked_add(1).ok_or_else(invalid)?;
            let id = assets::hash(
                format!("{}:{}:{fingerprint}", s.identity.key(), s.sequence).as_bytes(),
            );
            s.events.push(Event {
                id,
                fingerprint,
                revision,
                state,
                reason,
                next_action,
                next_step,
                feedback_key,
                observed_at: at,
                validated_at: at,
                acknowledged_at: received.then_some(at),
                superseded: false,
            });
            Ok(())
        })
    }
    pub fn acknowledge(&self, id: &str, at: u64) -> Result<State, Diagnostic> {
        self.update(|s| {
            let event = s.events.iter_mut().find(|e| e.id == id).ok_or_else(|| {
                Diagnostic::input("The event ID is not in this exact subscription.")
            })?;
            event.acknowledged_at.get_or_insert(at);
            // Only the current notice describes the state a later watch compares
            // against; a late receipt for a superseded notice must not replace it.
            if event.state == EventState::ReviewFeedback
                && !event.superseded
                && event.feedback_key.is_some()
            {
                s.acknowledged_feedback = event.feedback_key.clone();
            }
            Ok(())
        })
    }
}
