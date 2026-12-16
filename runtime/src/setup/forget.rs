//! Explicit abandonment of receipt records whose managed assets are provably
//! gone, for a receipt that belongs to this root.
//!
//! The ordinary refresh refuses a recorded host registration, Git guard hook or
//! `CLAUDE.md` block that disappeared, because the file may have held manual
//! content. This write is the reviewed way out: it changes only the ownership
//! records, never a project file, and only for the three kinds of record below.
//! Anything edited, partly present or unreadable refuses the whole request.
//!
//! 1. A host registration (its hooks and read-only permission rules together):
//!    the settings file is absent, or a JSON object that holds no SpecGit hook
//!    command and none of the permission rules the receipt added.
//! 2. The setup Git guard receipt: the `pre-commit` and `pre-push` hooks are both
//!    absent or free of SpecGit guard content, at the effective hooks path.
//! 3. Claude's `CLAUDE.md` registration: the file is absent and the receipt has a
//!    shared `AGENTS.md` block that Claude falls back to.
//!
//! The preview, `--expect` digest, locks, native transaction, doctor backstop and
//! rollback are the ones the receipt-root claim uses.
use super::claim::{
    Plan, Wording, apply_locked, depend, describe, digest, refuse, require_settled,
    standalone_checkout,
};
use super::*;
use crate::project_receipt::{HookPurpose, ProjectReceipt, ReadonlyPermissionRegistration, decode};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Default)]
pub struct ForgetOptions {
    /// Plan and report only; grants no write authorization.
    pub dry_run: bool,
    /// The reviewed `preview_sha256`; required to write.
    pub expect: Option<String>,
}

const WORDING: Wording = Wording {
    rejected: "Forgetting was rolled back because doctor would reject the resulting state",
    rejected_remedy: "The receipt is unchanged. Resolve the finding named above (`specgit doctor` reports it), then preview again with `specgit setup --forget-missing --dry-run`.",
    stale_remedy: "Run specgit setup --forget-missing --dry-run again and review its exact preview_sha256.",
};

const NOTE: &str = "Forgetting records that no hook, guard or CLAUDE.md block is installed here and writes no project file. Managed content that returns later, for example by switching branches, becomes an orphan without a receipt, which doctor reports and never adopts.";

fn host_name(agent: Agent) -> &'static str {
    match agent {
        Agent::Generic => "generic",
        Agent::Claude => "claude",
        Agent::Codex => "codex",
        Agent::Opencode => "opencode",
    }
}

/// Whether a command line is a SpecGit hook callback: the argv or shell form
/// every manifest SpecGit has written uses (`hook --event <E>`).
fn is_hook_command(object: &serde_json::Map<String, Value>) -> bool {
    let shell = object
        .get("command")
        .and_then(Value::as_str)
        .is_some_and(|command| command.contains("hook --event"));
    let argv = object
        .get("args")
        .and_then(Value::as_array)
        .is_some_and(|args| {
            args.iter().any(|arg| arg == "hook") && args.iter().any(|arg| arg == "--event")
        });
    (shell || argv) && object.contains_key("command")
}

/// Everything in a settings document that is, or could be mistaken for, the
/// managed registration: hook callbacks anywhere in the document (any event, any
/// group, any nesting) and any string equal to a permission rule the receipt added.
fn traces(value: &Value, rules: &BTreeSet<String>, found: &mut BTreeSet<String>) {
    match value {
        Value::Object(object) => {
            if is_hook_command(object) {
                let command = object.get("command").and_then(Value::as_str).unwrap_or("");
                let shown: String = command.chars().take(80).collect();
                found.insert(format!("hook command {shown:?}"));
            }
            for child in object.values() {
                traces(child, rules, found);
            }
        }
        Value::Array(items) => {
            for child in items {
                traces(child, rules, found);
            }
        }
        Value::String(text) if rules.contains(text) => {
            found.insert(format!("permission rule {text:?}"));
        }
        _ => {}
    }
}

/// How one host's registration stands against its settings file.
enum State {
    Gone(&'static str),
    Intact,
}

fn host_state(
    host: &str,
    path: &Path,
    hooks: Option<&Registration>,
    permissions: Option<&ReadonlyPermissionRegistration>,
    current: &Snapshot,
) -> Result<State, String> {
    let Some(bytes) = &current.bytes else {
        return Ok(State::Gone("settings_missing"));
    };
    let document = input::json(bytes, 1_048_576, 32)
        .map_err(|cause| format!("is not valid UTF-8 JSON ({})", cause.message))?;
    if !document.is_object() {
        return Err("is not a JSON object".to_owned());
    }
    // A rule that was already there before SpecGit added its rules is the
    // user's, so it is not a trace of the registration.
    let rules: BTreeSet<String> = permissions
        .map(|old| old.rules.difference(&old.preexisting).cloned().collect())
        .unwrap_or_default();
    let mut found = BTreeSet::new();
    traces(&document, &rules, &mut found);
    if found.is_empty() {
        return Ok(State::Gone("no_registration_left"));
    }
    // Content is left, so the registration is not gone. Intact content is
    // simply kept; anything else was edited or half removed, and which part is
    // the user's cannot be told apart from here.
    let entries = hooks.map(|old| old.entries.clone());
    let desired = permissions.map(|old| old.rules.clone());
    match host_settings_change(
        host,
        path,
        hooks,
        entries.as_ref(),
        &BTreeSet::new(),
        permissions,
        desired.as_ref(),
    ) {
        Ok(outcome) if outcome.change.unchanged() => Ok(State::Intact),
        _ => Err(format!(
            "still holds part of the registration but differs from the receipt ({})",
            found.into_iter().collect::<Vec<_>>().join(", ")
        )),
    }
}

/// A missing recorded asset that this request does not know how to abandon.
fn recorded_present(blockers: &mut Vec<String>, path: &Path, what: &str) {
    match Snapshot::read(path) {
        Ok(snapshot) if snapshot.bytes.is_none() => blockers.push(format!(
            "{what} {} is missing and is not a record this command abandons.",
            path.display()
        )),
        Ok(_) => {}
        Err(cause) => blockers.push(format!(
            "{what} {} cannot be read safely: {}",
            path.display(),
            cause.message
        )),
    }
}

fn purpose_name(purpose: HookPurpose) -> &'static str {
    match purpose {
        HookPurpose::Guard => "guard",
        HookPurpose::Context => "context",
        HookPurpose::Observe => "observe",
        HookPurpose::None => "none",
    }
}

/// An older receipt carries no per-host purposes; they are derived from the
/// recorded hook events. A host that stays registered but has no session
/// context hook (only `PreToolUse` or `Stop` guard hooks, or observe hooks)
/// cannot be written into a version 4 receipt, which requires `context` exactly
/// for hosts with hooks. Name each such host and the purposes its kept hooks
/// imply, so the refusal is actionable instead of a generic receipt validation
/// failure. The validator's own message is kept, so a second cause is not hidden.
fn legacy_incomplete(
    remaining: &ProjectReceipt,
    implied: &BTreeMap<String, BTreeSet<HookPurpose>>,
    cause: &str,
) -> Option<Diagnostic> {
    // Only an older receipt has derived purposes; a version 4 receipt keeps the
    // generic refusal.
    if implied.is_empty() {
        return None;
    }
    let mut findings = Vec::new();
    let mut files = Vec::new();
    for (host, old) in &remaining.hooks {
        let covered = remaining
            .purposes
            .get(host)
            .is_some_and(|purposes| purposes.contains(&HookPurpose::Context));
        if covered {
            continue;
        }
        let named: Vec<&str> = implied
            .get(host)
            .into_iter()
            .flatten()
            .map(|purpose| purpose_name(*purpose))
            .collect();
        findings.push(format!(
            "{host}: the hooks in {} stay registered but imply no session context hook (kept purposes: {}), which a version 4 receipt requires",
            old.settings.display(),
            if named.is_empty() {
                "none".to_owned()
            } else {
                named.join(", ")
            }
        ));
        files.push(old.settings.display().to_string());
    }
    if findings.is_empty() {
        return None;
    }
    Some(Diagnostic::new(
        Code::OwnershipConflict,
        "setup",
        &format!(
            "Nothing was abandoned. The receipt that would remain is not valid because of an older receipt's kept hooks. Findings: {}. Validation: {cause}",
            findings.join("; ")
        ),
        &format!(
            "Nothing was changed. To abandon these hosts in the same request, remove the SpecGit hook entries from {} by hand, then preview again with `specgit setup --forget-missing --dry-run`; otherwise leave the receipt as it is.",
            files.join(", ")
        ),
    ))
}

/// Read-only: decide which records are provably gone and compute the exact
/// receipt that remains. Every refusal lists all findings.
fn plan(root: &Path, git_dir: &Path, hook_root: &Path) -> Result<Plan, Diagnostic> {
    assets::safe_path(root)?;
    assets::safe_path(git_dir)?;
    let state_root = git_dir.join("specgit-v2");
    let private = state_root.join("agent-assets");
    let receipt_path = private.join("ownership.json");
    let store_path = state_root.join("assets");
    // Another recorded root keeps the ordinary refusal and its claim guidance.
    let (snapshot, mut receipt) = super::project::read(root, &private)?;
    if snapshot.bytes.is_none() {
        return Err(Diagnostic::input(
            "This checkout has no project integration receipt; there is nothing to forget.",
        ));
    }
    if receipt.shared_root.is_some() {
        return Err(refuse(
            "A receipt version 1 record cannot be edited by this command; refresh it with `specgit setup` first.",
        ));
    }
    if !crate::config::worktree::shared_setup_guard_stores(root)?.is_empty() {
        return Err(refuse(
            "Shared Git guard custody exists for this repository; forgetting is limited to a standalone checkout.",
        ));
    }
    require_settled(
        &state_root,
        "An interrupted transaction requires recovery before records can be forgotten.",
    )?;

    let mut blockers: Vec<String> = Vec::new();
    let mut forgotten: Vec<Value> = Vec::new();
    let mut kept: Vec<Value> = Vec::new();
    let mut dependencies: Vec<Change> = Vec::new();
    let mut changes: Vec<Change> = Vec::new();
    let mut forget_hosts: BTreeSet<String> = BTreeSet::new();

    // 1. Host registrations, hooks and permissions together.
    let mut hosted: BTreeMap<
        &str,
        (
            Option<&Registration>,
            Option<&ReadonlyPermissionRegistration>,
        ),
    > = BTreeMap::new();
    for (host, old) in &receipt.hooks {
        hosted.entry(host.as_str()).or_default().0 = Some(old);
    }
    for (host, old) in &receipt.readonly_permissions {
        hosted.entry(host.as_str()).or_default().1 = Some(old);
    }
    for (host, (hooks, permissions)) in hosted {
        let path = hooks
            .map(|old| old.settings.clone())
            .or_else(|| permissions.map(|old| old.settings.clone()))
            .expect("a recorded host has a settings path");
        let removes: Vec<&str> = [
            hooks.map(|_| "hooks"),
            permissions.map(|_| "readonly_permissions"),
        ]
        .into_iter()
        .flatten()
        .collect();
        let current = match Snapshot::read(&path) {
            Ok(current) => current,
            Err(cause) => {
                blockers.push(format!(
                    "{host}: settings {} cannot be read safely: {}",
                    path.display(),
                    cause.message
                ));
                continue;
            }
        };
        dependencies.push(depend(&path, &current));
        match host_state(host, &path, hooks, permissions, &current) {
            Ok(State::Gone(reason)) => {
                forget_hosts.insert(host.to_owned());
                forgotten.push(json!({
                    "kind": "host_registration",
                    "host": host,
                    "path": path,
                    "reason": reason,
                    "sha256": current.digest(),
                    "removes": removes,
                }));
            }
            Ok(State::Intact) => kept.push(json!({
                "kind": "host_registration",
                "host": host,
                "path": path,
                "sha256": current.digest(),
            })),
            Err(why) => blockers.push(format!(
                "{host}: settings {} {why}; only a registration with no hook command and no recorded permission rule left can be abandoned.",
                path.display()
            )),
        }
    }

    // 2. Claude's CLAUDE.md registration.
    let mut forget_claude_instructions = false;
    if let Some(old) = receipt.instructions.get("claude") {
        let path = root.join(&old.instructions);
        match Snapshot::read(&path) {
            Ok(current) if current.bytes.is_none() => {
                if crate::project_receipt::shared_guidance(&receipt.instructions) {
                    dependencies.push(depend(&path, &current));
                    forget_claude_instructions = true;
                    forgotten.push(json!({
                        "kind": "claude_instructions",
                        "host": "claude",
                        "path": path,
                        "reason": "file_missing_and_shared_agents_block_recorded",
                    }));
                } else {
                    blockers.push(format!(
                        "claude: {} is missing and the receipt records no shared AGENTS.md block to fall back to.",
                        path.display()
                    ));
                }
            }
            Ok(_) => {}
            Err(cause) => blockers.push(format!(
                "claude: {} cannot be read safely: {}",
                path.display(),
                cause.message
            )),
        }
    }

    // Assets this command never abandons must still be there; doctor would
    // otherwise reject the result, and the preview should say so up front.
    for relative in receipt.skills.keys() {
        recorded_present(&mut blockers, &root.join(relative), "The managed Skill");
    }
    for (host, old) in &receipt.instructions {
        // Claude's own file was judged above.
        if host != "claude" {
            recorded_present(
                &mut blockers,
                &root.join(&old.instructions),
                "The recorded guidance",
            );
        }
    }

    // 3. The setup Git guard receipt.
    let mut forget_guard = false;
    let mut keep_guard = false;
    if let Some(guard) = crate::guard::forget_missing(&state_root, hook_root)? {
        dependencies.extend(guard.dependencies);
        blockers.extend(guard.blockers);
        if guard.abandonable {
            forget_guard = true;
            changes.push(Change {
                path: guard.path.clone(),
                permissions: guard.receipt.permissions.clone(),
                before: guard.receipt.clone(),
                after: None,
            });
            forgotten.push(json!({
                "kind": "git_guard",
                "path": guard.path,
                "hooks": guard.stages,
                "reason": "both_hooks_gone",
            }));
        } else if guard.intact {
            keep_guard = true;
            kept.push(json!({"kind":"git_guard","path":guard.path,"hooks":guard.stages}));
        }
    }

    if !blockers.is_empty() {
        return Err(refuse(&format!(
            "Nothing was abandoned. Findings: {}",
            blockers.join(" ")
        )));
    }
    if forgotten.is_empty() {
        return Err(Diagnostic::input(
            "Every recorded host registration, guard hook and CLAUDE.md block is still present; there is nothing to forget.",
        ));
    }

    // The receipt that remains. Purposes follow the hooks and the guard, so a
    // later refresh does not install again what was just abandoned.
    let mut purposes: BTreeMap<String, BTreeSet<HookPurpose>> = BTreeMap::new();
    // What an older receipt's hooks implied per host, before this request
    // narrows it to the purposes a version 4 receipt can record.
    let mut implied: BTreeMap<String, BTreeSet<HookPurpose>> = BTreeMap::new();
    for agent in &receipt.agents {
        let host = host_name(*agent);
        let mut recorded = super::project::purposes_for(&receipt, host).0;
        if receipt.version < 4 {
            implied.insert(host.to_owned(), recorded.clone());
        }
        recorded.retain(|purpose| matches!(purpose, HookPurpose::Guard | HookPurpose::Context));
        purposes.insert(host.to_owned(), recorded);
    }
    for host in &forget_hosts {
        if let Some(recorded) = purposes.get_mut(host) {
            // Hooks of an older receipt also named the guard; they go with it,
            // unless the Git guard is kept intact: dropping its only purpose
            // would make the next setup or `doctor --fix` retire a guard the
            // preview reports as kept.
            if receipt.version < 4 && !keep_guard {
                recorded.remove(&HookPurpose::Guard);
            }
            recorded.remove(&HookPurpose::Context);
        }
        receipt.hooks.remove(host);
        receipt.readonly_permissions.remove(host);
    }
    if forget_guard {
        for recorded in purposes.values_mut() {
            recorded.remove(&HookPurpose::Guard);
        }
    }
    if forget_claude_instructions {
        receipt.instructions.remove("claude");
    }
    receipt.purposes = purposes;
    receipt.version = if receipt.readonly_permissions.is_empty() {
        4
    } else {
        5
    };
    if receipt.generation.is_none() {
        // A receipt older than version 3 has no installation identity. It is
        // derived from the record being replaced so that the preview, which is
        // digested, is reproduced exactly under the lock.
        receipt.generation = Some(assets::hash(
            format!(
                "forget-missing:{}",
                snapshot.digest().expect("present receipt")
            )
            .as_bytes(),
        ));
    }
    let receipt_bytes = serde_json::to_vec_pretty(&receipt)
        .map_err(|_| refuse("The remaining project receipt cannot be represented."))?;
    let remaining: ProjectReceipt = decode(&receipt_bytes).map_err(|cause| {
        legacy_incomplete(&receipt, &implied, &cause.message).unwrap_or_else(|| {
            refuse(&format!(
                "The receipt that would remain is not a valid project receipt: {}",
                cause.message
            ))
        })
    })?;
    changes.insert(
        0,
        Change {
            path: receipt_path,
            permissions: snapshot.permissions.clone(),
            before: snapshot,
            after: Some(receipt_bytes),
        },
    );
    let evidence = json!({
        "scope": "project",
        "action": "forget_missing",
        "root": root,
        "forgotten": forgotten,
        "kept": kept,
        "remaining": {
            "version": remaining.version,
            "hooks": remaining.hooks.keys().collect::<Vec<_>>(),
            "readonly_permissions": remaining.readonly_permissions.keys().collect::<Vec<_>>(),
            "purposes": remaining.purposes,
        },
        "records": changes.iter().map(describe).collect::<Vec<_>>(),
        "note": NOTE,
        "written": false,
    });
    Ok(Plan {
        changes,
        dependencies,
        fingerprints: Vec::new(),
        evidence,
        store_path,
        state_root,
    })
}

pub async fn run(options: ForgetOptions, process: Process, cwd: &Path) -> Report {
    match execute(&options, &process, cwd).await {
        Ok(evidence) => Report::success(
            "setup",
            if options.dry_run {
                "dry_run"
            } else {
                "forgotten"
            },
            evidence,
        ),
        Err(d) => Report::failure("setup", d),
    }
}

async fn execute(
    options: &ForgetOptions,
    process: &Process,
    cwd: &Path,
) -> Result<Value, Diagnostic> {
    crate::project::require_local_repository_environment()?;
    if options.dry_run && options.expect.is_some() {
        return Err(Diagnostic::input(
            "--dry-run only previews; apply with --expect <preview_sha256> without --dry-run.",
        ));
    }
    let (root, git_dir) = standalone_checkout(
        process,
        cwd,
        "Forgetting records requires a standalone checkout whose Git directory is inside it.",
    )
    .await?;
    let hook_root = crate::config::worktree::hooks(process, &root).await?;
    // Only the evidence and store locations of the unlocked plan are kept; its
    // inspected snapshots are released before the locked re-plan reads them again.
    let Plan {
        evidence: first_evidence,
        store_path,
        state_root,
        ..
    } = plan(&root, &git_dir, &hook_root)?;
    let preview = digest(&first_evidence)?;
    let mut evidence = first_evidence;
    evidence["preview_sha256"] = json!(preview);
    if options.dry_run {
        evidence["apply"] = json!(format!("specgit setup --forget-missing --expect {preview}"));
        return Ok(evidence);
    }
    let Some(expect) = &options.expect else {
        return Err(Diagnostic::input(
            "Forgetting writes state: preview with `specgit setup --forget-missing --dry-run`, then apply with --expect <preview_sha256>.",
        ));
    };
    if *expect != preview {
        return Err(Diagnostic::new(
            Code::ConcurrentEdit,
            "setup",
            "The preview digest no longer matches the recorded state.",
            WORDING.stale_remedy,
        ));
    }
    let applied = apply_locked(
        process,
        &root,
        &git_dir,
        (&store_path, &state_root),
        &preview,
        &WORDING,
        |hook_root| plan(&root, &git_dir, hook_root),
    )
    .await?;
    evidence["written"] = json!(true);
    evidence["transaction"] = json!(applied);
    evidence["rollback"] = json!(format!("specgit setup --rollback {}", applied.transaction));
    Ok(evidence)
}
