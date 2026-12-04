//! Unresolved review threads as a platform-neutral observation: `watch` reports
//! `review_feedback` whoever reviewed, and an unreadable thread list stays unknown.
#![cfg(feature = "test-fixtures")]
#[path = "support/acceptance.rs"]
mod acceptance;
#[path = "support/delivery.rs"]
mod delivery;
use acceptance::fixture;
use serde_json::{Value, json};
use specgit::watch_store::{ActionKind, EventState};

fn watch(goal: &str) -> Vec<&str> {
    vec![
        "watch",
        "--request",
        "41",
        "--session",
        "session-a",
        "--goal",
        goal,
        "--once",
    ]
}
fn status() -> Vec<&'static str> {
    vec!["pr", "--status", "--request", "41"]
}

/// Who started a thread. The request in the fixture is opened by the `Author`.
#[derive(Clone, Copy)]
enum By {
    Reviewer,
    Author,
}
/// One thread in the wire shape of the provider under test.
fn thread(provider: &str, index: u64, by: By, resolved: bool) -> Value {
    if provider == "github" {
        let login = match by {
            By::Reviewer => "chatgpt-codex-connector",
            By::Author => "fixture",
        };
        return json!({"isResolved":resolved,"comments":{"nodes":[{"author":{"login":login}}]}});
    }
    let author = match by {
        By::Reviewer => 2,
        By::Author => 1,
    };
    json!({
        "id":format!("{index:040x}"),"individual_note":false,
        "notes":[{
            "id":1000 + index,"type":"DiffNote","body":"finding","attachment":null,
            "author":{"id":author,"username":format!("user{author}"),"name":"User","state":"active"},
            "created_at":"2026-12-01T10:00:00.000Z","updated_at":"2026-12-01T10:00:00.000Z",
            "system":false,"noteable_id":141,"noteable_type":"MergeRequest","project_id":7,
            "resolvable":true,"resolved":resolved,
            "resolved_by":if resolved { json!({"id":2}) } else { Value::Null },
            "noteable_iid":41
        }]
    })
}
fn key(provider: &str) -> &'static str {
    if provider == "github" {
        "review_threads"
    } else {
        "review_discussions"
    }
}
fn set_threads(f: &delivery::Fixture, provider: &str, threads: &[(By, bool)]) {
    let rows: Vec<_> = threads
        .iter()
        .enumerate()
        .map(|(index, (by, resolved))| thread(provider, index as u64, *by, *resolved))
        .collect();
    f.edit(|state| state[key(provider)] = json!(rows));
}
/// Two open threads and one resolved thread from a reviewer, plus one open
/// thread of the request's own author, which is not feedback.
const MIXED: [(By, bool); 4] = [
    (By::Reviewer, false),
    (By::Reviewer, false),
    (By::Reviewer, true),
    (By::Author, false),
];

fn set_check_state(f: &delivery::Fixture, state: &str) {
    f.edit(|fixture| {
        for (route, response) in fixture["read_routes"].as_object_mut().unwrap() {
            if route.contains("/check-runs?") {
                response["check_runs"][0]["status"] = json!(if state == "pending" {
                    "in_progress"
                } else {
                    "completed"
                });
                response["check_runs"][0]["conclusion"] = match state {
                    "pending" => Value::Null,
                    "failed" => json!("failure"),
                    _ => json!("success"),
                };
            } else if route == "projects/7/pipelines/71" || route.contains("pipelines/71/jobs?") {
                let target = if route.contains("jobs?") {
                    &mut response[0]["status"]
                } else {
                    &mut response["status"]
                };
                *target = json!(match state {
                    "pending" => "running",
                    "failed" => "failed",
                    _ => "success",
                });
            }
        }
    });
}
fn event(result: &Value) -> &Value {
    &result["evidence"]["events"][0]
}

#[test]
fn unresolved_threads_report_review_feedback_for_the_lifecycle_goal() {
    for provider in ["github", "gitlab"] {
        let f = fixture(provider);
        set_threads(&f, provider, &MIXED);
        let writes = f.writes();
        let result = f.run(&watch("lifecycle"));
        assert_eq!(result["exit"], 0, "{provider}: {result}");
        assert_eq!(result["status"], "review_feedback", "{provider}: {result}");
        let state: EventState = serde_json::from_value(event(&result)["state"].clone()).unwrap();
        assert_eq!(state, EventState::ReviewFeedback);
        let reason = event(&result)["reason"].as_str().unwrap();
        assert!(
            reason.contains("native_review_threads_unresolved: 2 of 3"),
            "{provider}: {reason}"
        );
        let step = &event(&result)["next_step"];
        let kind: ActionKind = serde_json::from_value(step["kind"].clone()).unwrap();
        assert_eq!(kind, ActionKind::AddressReview);
        assert_eq!(result["next_actions"][0], *step);
        assert_eq!(step["requires_user_authorization"], false);
        let message = step["message"].as_str().unwrap();
        assert!(
            message.contains("2 unresolved review threads out of 3"),
            "{message}"
        );
        assert!(
            message.contains("neither that a problem is resolved nor that the request is approved")
        );
        assert!(message.contains("do not authorize merging"));
        assert!(!message.contains("ready for platform review"));
        assert!(message.len() <= 1024, "{}", message.len());
        assert_eq!(f.writes(), writes, "observation never writes");
    }
}

#[test]
fn checks_goal_keeps_waiting_for_checks_beside_unresolved_threads() {
    for provider in ["github", "gitlab"] {
        let f = fixture(provider);
        set_threads(&f, provider, &MIXED);
        // Passing checks satisfy the checks goal; threads nobody resolved do not
        // turn it into review_feedback, but the fact stays in evidence and reason.
        let result = f.run(&watch("checks"));
        assert_eq!(result["status"], "checks_passed", "{provider}: {result}");
        // The structured counts are `pr --status` evidence; the event carries them
        // in its reason.
        let observed = f.run(&status());
        assert_eq!(
            observed["evidence"]["review"],
            json!({"unresolved": 2, "total": 3}),
            "{provider}: {observed}"
        );
        let reason = event(&result)["reason"].as_str().unwrap();
        assert!(
            reason.contains("native_review_threads_unresolved: 2 of 3"),
            "{provider}: {reason}"
        );
        let step = &event(&result)["next_step"];
        assert_eq!(step["kind"], "review_or_merge_on_platform", "{result}");
        assert!(
            step["message"]
                .as_str()
                .unwrap()
                .contains("Unresolved review threads remain"),
            "{result}"
        );
    }
}

#[test]
fn checks_goal_does_not_return_early_while_checks_are_pending_with_open_threads() {
    for provider in ["github", "gitlab"] {
        let f = fixture(provider);
        set_check_state(&f, "pending");
        set_threads(&f, provider, &MIXED);
        let once = f.run(&watch("checks"));
        assert_eq!(once["status"], "pending", "{provider}: {once}");
        // The same request under the lifecycle goal does stop on the threads.
        let lifecycle = f.run(&watch("lifecycle"));
        assert_eq!(
            lifecycle["status"], "review_feedback",
            "{provider}: {lifecycle}"
        );
        // A bounded checks watch keeps waiting until its deadline.
        let bounded = f.run(&[
            "watch",
            "--request",
            "41",
            "--session",
            "session-b",
            "--goal",
            "checks",
            "--timeout-seconds",
            "1",
            "--poll-seconds",
            "1",
        ]);
        assert_eq!(bounded["status"], "timed_out", "{provider}: {bounded}");
    }
}

#[test]
fn resolved_or_absent_threads_keep_the_checks_result() {
    for provider in ["github", "gitlab"] {
        let f = fixture(provider);
        for (threads, total) in [
            (vec![], 0),
            (vec![(By::Reviewer, true), (By::Reviewer, true)], 2),
            // Only the author's own thread is open.
            (vec![(By::Reviewer, true), (By::Author, false)], 1),
        ] {
            set_threads(&f, provider, &threads);
            let result = f.run(&watch("lifecycle"));
            assert_eq!(result["status"], "checks_passed", "{provider}: {result}");
            let reason = event(&result)["reason"].as_str().unwrap();
            assert!(
                reason.contains(&format!("native_review_threads_unresolved: 0 of {total}")),
                "{reason}"
            );
            assert_eq!(
                event(&result)["next_step"]["kind"],
                "review_or_merge_on_platform"
            );
            assert!(
                !event(&result)["next_step"]["message"]
                    .as_str()
                    .unwrap()
                    .contains("could not be read")
            );
        }
    }
}

#[test]
fn failed_checks_stay_ahead_of_review_feedback() {
    for provider in ["github", "gitlab"] {
        let f = fixture(provider);
        set_check_state(&f, "failed");
        set_threads(&f, provider, &MIXED);
        let result = f.run(&watch("lifecycle"));
        assert_eq!(result["status"], "failed", "{provider}: {result}");
        assert_eq!(event(&result)["next_step"]["kind"], "repair_checks");
        let reason = event(&result)["reason"].as_str().unwrap();
        assert!(reason.contains("native_checks_failed"), "{reason}");
        // The thread count stays visible beside the failure.
        assert!(
            reason.contains("native_review_threads_unresolved: 2 of 3"),
            "{reason}"
        );
    }
}

#[test]
fn unreadable_review_threads_are_unknown_not_empty() {
    let failures = [
        ("github", "forbidden"),
        ("github", "graphql_errors"),
        ("github", "partial"),
        ("github", "malformed"),
        ("gitlab", "forbidden"),
        ("gitlab", "malformed"),
    ];
    for (provider, failure) in failures {
        let f = fixture(provider);
        // Unresolved threads exist, but the read that would show them fails.
        set_threads(&f, provider, &MIXED);
        f.edit(|state| state["review_failure"] = json!(failure));
        let result = f.run(&watch("lifecycle"));
        assert_eq!(
            result["status"], "checks_passed",
            "{provider} {failure}: {result}"
        );
        assert_eq!(result["exit"], 0, "{provider} {failure}: {result}");
        assert_eq!(
            result["diagnostics"],
            json!([]),
            "{provider} {failure}: {result}"
        );
        let reason = event(&result)["reason"].as_str().unwrap();
        assert!(reason.contains("native_review_threads_unknown"), "{reason}");
        assert!(
            !reason.contains("native_review_threads_unresolved"),
            "{reason}"
        );
        let message = event(&result)["next_step"]["message"].as_str().unwrap();
        assert!(
            message.contains("Unresolved review threads could not be read"),
            "{message}"
        );
        // pr --status shows no review fact rather than a zero.
        let observed = f.run(&status());
        assert_eq!(
            observed["status"], "open",
            "{provider} {failure}: {observed}"
        );
        assert!(observed["evidence"].get("review").is_none(), "{observed}");

        // An unreadable list cannot hide a confirmed check failure either.
        set_check_state(&f, "failed");
        let result = f.run(&watch("lifecycle"));
        assert_eq!(result["status"], "failed", "{provider} {failure}: {result}");
        let reason = event(&result)["reason"].as_str().unwrap();
        assert!(reason.contains("native_checks_failed"), "{reason}");
        assert!(reason.contains("native_review_threads_unknown"), "{reason}");
    }
}

#[test]
fn settled_requests_neither_read_nor_report_review_threads() {
    for provider in ["github", "gitlab"] {
        for (state, merged, expected) in [
            ("closed", false, "closed_unmerged"),
            (
                if provider == "github" {
                    "closed"
                } else {
                    "merged"
                },
                true,
                "merged_issues_open",
            ),
        ] {
            let f = fixture(provider);
            set_threads(&f, provider, &MIXED);
            f.edit(|s| {
                s["requests"][0]["state"] = json!(state);
                s["requests"][0]["merged"] = json!(merged);
            });
            let result = f.run(&watch("lifecycle"));
            assert_ne!(
                result["status"], "review_feedback",
                "{provider} {state}: {result}"
            );
            assert_eq!(result["status"], expected, "{provider} {state}: {result}");
            assert!(f.state()["review_reads"].is_null(), "{provider} {state}");
            let observed = f.run(&status());
            assert!(observed["evidence"].get("review").is_none(), "{observed}");
        }
    }
}

#[test]
fn review_changes_publish_new_events_and_repeats_do_not() {
    for provider in ["github", "gitlab"] {
        let f = fixture(provider);
        set_threads(&f, provider, &MIXED);
        let first = f.run(&watch("lifecycle"));
        let again = f.run(&watch("lifecycle"));
        assert_eq!(
            event(&first)["id"],
            event(&again)["id"],
            "{provider}: a repeat is the same event"
        );

        // A new finding arrives.
        let mut more = MIXED.to_vec();
        more.push((By::Reviewer, false));
        set_threads(&f, provider, &more);
        let added = f.run(&watch("lifecycle"));
        assert_ne!(event(&added)["id"], event(&first)["id"], "{provider}");
        assert!(event(&added)["reason"].as_str().unwrap().contains("3 of 4"));
        assert_eq!(added["evidence"]["events"].as_array().unwrap().len(), 1);

        // One is resolved and another arrives: the unresolved count is unchanged,
        // but the thread total is not, so the Agent is told again.
        let mut swapped = more.clone();
        swapped[0].1 = true;
        swapped.push((By::Reviewer, false));
        set_threads(&f, provider, &swapped);
        let swapped_event = f.run(&watch("lifecycle"));
        assert_ne!(
            event(&swapped_event)["id"],
            event(&added)["id"],
            "{provider}"
        );

        // Everything resolved: the checks result returns.
        let resolved: Vec<_> = swapped.iter().map(|(by, _)| (*by, true)).collect();
        set_threads(&f, provider, &resolved);
        let cleared = f.run(&watch("lifecycle"));
        assert_eq!(cleared["status"], "checks_passed", "{provider}: {cleared}");
    }
}

#[test]
fn pr_status_reports_the_review_fact_without_changing_its_status() {
    for provider in ["github", "gitlab"] {
        let f = fixture(provider);
        set_threads(&f, provider, &MIXED);
        let observed = f.run(&status());
        assert_eq!(observed["exit"], 0, "{observed}");
        assert_eq!(observed["status"], "open", "{observed}");
        assert_eq!(
            observed["evidence"]["review"],
            json!({"unresolved":2,"total":3})
        );
        assert!(observed["evidence"].get("native_completion").is_none());
    }
}

#[test]
fn threads_that_change_during_observation_are_not_published() {
    for provider in ["github", "gitlab"] {
        let f = fixture(provider);
        set_threads(&f, provider, &[(By::Reviewer, true)]);
        let changed: Vec<_> = [(By::Reviewer, false)]
            .iter()
            .enumerate()
            .map(|(index, (by, resolved))| thread(provider, index as u64, *by, *resolved))
            .collect();
        // Collection is the first thread read, readback the second.
        f.edit(|s| s["review_edit"] = json!({"on_read":2,"changes":{key(provider):changed}}));
        let observed = f.run(&status());
        assert_eq!(observed["status"], "unknown", "{provider}: {observed}");
        assert_eq!(observed["exit"], 3, "{provider}: {observed}");
        assert_eq!(
            observed["diagnostics"][0]["code"], "concurrent_edit",
            "{observed}"
        );
    }
}

#[test]
fn a_failed_review_readback_is_unknown_not_a_failed_observation() {
    for provider in ["github", "gitlab"] {
        let f = fixture(provider);
        set_threads(&f, provider, &MIXED);
        // Collection reads the threads; the readback read fails.
        f.edit(|s| {
            s["review_edit"] = json!({"on_read":2,"changes":{"review_failure":"forbidden"}})
        });
        let observed = f.run(&status());
        assert_eq!(observed["status"], "open", "{provider}: {observed}");
        assert_eq!(observed["diagnostics"], json!([]), "{provider}: {observed}");
        assert!(observed["evidence"].get("review").is_none(), "{observed}");
    }
}

#[test]
fn review_wire_names_round_trip() {
    assert_eq!(
        serde_json::to_value(EventState::ReviewFeedback).unwrap(),
        "review_feedback"
    );
    assert_eq!(
        serde_json::to_value(ActionKind::AddressReview).unwrap(),
        "address_review"
    );
    // Events and actions written before this state existed are unchanged.
    for old in [
        "pending",
        "checks_passed",
        "failed",
        "unknown",
        "identity_changed",
    ] {
        assert!(
            serde_json::from_value::<EventState>(json!(old)).is_ok(),
            "{old}"
        );
    }
}
