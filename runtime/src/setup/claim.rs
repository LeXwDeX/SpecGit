//! Explicit claim of a project integration whose receipt records another root,
//! such as a repository copied to a new directory.
//!
//! The claim never relaxes the default ownership check. It is a previewed,
//! digest-bound write that re-anchors every record holding the recorded root in
//! one native transaction, after proving the rest of the receipt against the
//! current disk. Reading, previewing and writing stay separate.
use super::*;
use crate::assets::Recheck;
use crate::project_receipt::{ProjectReceipt, decode};
use std::collections::BTreeSet;
use std::io::Read;

#[derive(Clone, Debug, Default)]
pub struct ClaimOptions {
    /// Plan and report only; grants no write authorization.
    pub dry_run: bool,
    /// The reviewed `preview_sha256`; required to write.
    pub expect: Option<String>,
    /// Restore the records a reported claim transaction replaced.
    pub rollback: Option<String>,
}

/// Records are small JSON documents; larger files are not inspected as state.
const SCAN_FILE_LIMIT: u64 = 1_048_576;
/// A migration backup holds up to 32 MiB of retired v1 assets, base64 encoded.
const BACKUP_FILE_LIMIT: u64 = 48 * 1_048_576;
/// The claim keeps at most this many bytes of migration backups in all. Each
/// kept backup is streamed and hashed several times while the project lock is
/// held, so the total bounds that work. It equals the 128 MiB read allowance of
/// one asset snapshot: several ordinary backups fit, and a state directory that
/// holds more than two full-size ones must be trimmed before it is claimed.
const BACKUP_TOTAL_LIMIT: u64 = 128 * 1_048_576;
const SCAN_ENTRY_LIMIT: usize = 5_000;
const SCAN_DEPTH_LIMIT: usize = 8;

pub(super) struct Plan {
    pub(super) changes: Vec<Change>,
    /// Assets the claim inspected to authorize itself and does not rewrite; each
    /// is rechecked against its inspected snapshot before every write.
    pub(super) dependencies: Vec<Change>,
    /// Large kept files, such as migration backups, bound by length, permissions
    /// and SHA-256 instead of bytes, so the plan never holds their content.
    pub(super) fingerprints: Vec<(PathBuf, assets::Fingerprint)>,
    pub(super) evidence: Value,
    pub(super) store_path: PathBuf,
    pub(super) state_root: PathBuf,
}

pub(super) fn refuse(message: &str) -> Diagnostic {
    Diagnostic::new(
        Code::OwnershipConflict,
        "setup",
        message,
        "Nothing was changed. Keep the receipt and files; restore the recorded content or leave the project unclaimed.",
    )
}

/// A read dependency on the exact bytes and permissions that were inspected.
pub(super) fn depend(path: &Path, snapshot: &Snapshot) -> Change {
    Change {
        path: path.to_owned(),
        before: snapshot.clone(),
        after: snapshot.bytes.clone(),
        permissions: snapshot.permissions.clone(),
    }
}

pub(super) fn describe(change: &Change) -> Value {
    json!({
        "path": change.path,
        "before_sha256": change.before.digest(),
        "after_sha256": change.after.as_deref().map(assets::hash),
    })
}

/// Transaction stores whose journals can prove an asset: the shared init/setup
/// store, the earlier setup store and the legacy guard store, whose journals
/// live in `transactions/transactions`. A shared custody namespace is outside
/// the claim.
pub(super) fn proof_stores(state_root: &Path) -> Vec<PathBuf> {
    vec![
        state_root.join("assets"),
        state_root.join("agent-assets"),
        state_root.join("transactions"),
    ]
}

/// An unfinished transaction in any proof store blocks a write that rewrites
/// records those transactions may still own.
pub(super) fn require_settled(state_root: &Path, message: &str) -> Result<(), Diagnostic> {
    for store in proof_stores(state_root) {
        if !AssetStore::pending_at(&store)?.is_empty() {
            return Err(refuse(message));
        }
    }
    Ok(())
}

/// A complete backup `specgit migrate` saved before it retired v1 assets,
/// `migration/<preview_sha256>.json`. It records the root it ran in, is kept for
/// manual recovery only, and neither proves ownership nor authorizes a write.
/// The claim keeps it byte for byte only when its name is the digest it records
/// and its root is the recorded or the current root.
fn is_migration_backup(bytes: &[u8], name_digest: &str, recorded: &Path, current: &Path) -> bool {
    let Ok(Value::Object(backup)) = crate::input::json(bytes, BACKUP_FILE_LIMIT as usize, 8) else {
        return false;
    };
    backup.get("version") == Some(&json!(2))
        && backup.get("preview_sha256").and_then(Value::as_str) == Some(name_digest)
        && backup
            .get("root")
            .and_then(Value::as_str)
            .is_some_and(|root| Path::new(root) == recorded || Path::new(root) == current)
        && backup.get("entries").is_some_and(Value::is_array)
}

/// Whether a name is a SHA-256 digest in lowercase hexadecimal.
fn is_digest(name: &str) -> bool {
    name.len() == 64
        && name
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// The digest a file directly inside `migration/` is named after, when its name
/// has the shape of a migration backup.
fn backup_name_digest<'a>(path: &'a Path, directory: &Path) -> Option<&'a str> {
    let digest = path.file_name()?.to_str()?.strip_suffix(".json")?;
    (path.parent() == Some(directory) && is_digest(digest)).then_some(digest)
}

/// The key a file `subscriptions/<key>/state.json` belongs to, when its place
/// has the shape of a watch subscription state.
fn subscription_key<'a>(path: &'a Path, directory: &Path) -> Option<&'a str> {
    if path.file_name()? != "state.json" {
        return None;
    }
    let held = path.parent()?;
    let key = held.file_name()?.to_str()?;
    (held.parent() == Some(directory) && is_digest(key)).then_some(key)
}

/// The persisted state of a `specgit watch` subscription made in the recorded
/// root, `subscriptions/<key>/state.json`. It is the subscription's own record
/// (version 2 with only the fields `watch` records, an identity whose key is its
/// directory name, an event list), not a record of ownership, and the claim
/// neither rewrites nor deletes it. It is kept byte for byte only when its
/// identity names the recorded or the current worktree.
fn is_subscription_state(bytes: &[u8], key: &str, recorded: &Path, current: &Path) -> bool {
    let Ok(value) = crate::input::json(bytes, crate::declaration::MAX_BYTES, 24) else {
        return false;
    };
    // The same typed shape and bounds `watch` itself reads: an added, missing or
    // edited field, or a state `watch` would reject, is a damaged state, not a
    // subscription record.
    let Ok(state) = serde_json::from_value::<crate::watch_store::State>(value) else {
        return false;
    };
    let identity = &state.identity;
    crate::watch_store::validate(&state, identity).is_ok()
        && identity.key() == key
        && (identity.worktree == recorded || identity.worktree == current)
}

/// A path as it appears verbatim and inside a JSON string.
fn path_needles(path: &Path) -> [Vec<u8>; 2] {
    let raw = path.to_string_lossy().into_owned();
    let escaped = serde_json::to_string(&raw).expect("strings are JSON serializable");
    let escaped = escaped[1..escaped.len() - 1].to_owned();
    [raw.into_bytes(), escaped.into_bytes()]
}

/// Whether the byte after a path occurrence ends that path: a separator, a
/// string or line delimiter, or the end of the file. A longer name such as
/// `proj-copy-old` after `proj-copy` does not end the current root.
fn ends_path(next: Option<u8>) -> bool {
    next.is_none_or(|byte| {
        matches!(
            byte,
            b'/' | b'\\' | b'"' | b'\'' | b'\n' | b'\r' | b'\t' | 0
        )
    })
}

/// Files kept byte for byte: each backup with the fingerprint of the bytes that
/// were inspected, each subscription state with its inspected snapshot.
#[derive(Default)]
struct Retained {
    /// Fingerprints only: a backup holds tens of MiB, and its bytes are dropped
    /// as soon as it has been recognized.
    backups: Vec<(PathBuf, assets::Fingerprint)>,
    subscriptions: Vec<(PathBuf, Snapshot)>,
}

/// Anything that still names the recorded root is a record the claim does not
/// understand. Transaction directories are excluded: their journals are
/// re-anchored explicitly and their backups preserve earlier bytes on purpose.
/// An occurrence that is the start of the current root (a copy named after the
/// original, such as `proj` and `proj-copy`) names the current root instead.
/// Migration backups and watch subscription states that still name the
/// recorded root are recognized, kept unchanged and returned with the snapshot
/// that was inspected.
fn scan_for_recorded_root(
    state_root: &Path,
    recorded: &Path,
    current: &Path,
    handled: &BTreeSet<PathBuf>,
) -> Result<Retained, Diagnostic> {
    let needles = path_needles(recorded);
    let current_needles = path_needles(current);
    let names_recorded = |bytes: &[u8]| {
        needles
            .iter()
            .zip(&current_needles)
            .any(|(needle, current)| {
                bytes.windows(needle.len()).enumerate().any(|(at, window)| {
                    window == needle.as_slice()
                        && !(current.len() > needle.len()
                            && bytes[at..].starts_with(current)
                            && ends_path(bytes.get(at + current.len()).copied()))
                })
            })
    };
    let transactions: BTreeSet<PathBuf> = proof_stores(state_root)
        .into_iter()
        .map(|store| store.join("transactions"))
        .collect();
    let backups = state_root.join("migration");
    let subscriptions = state_root.join("subscriptions");
    let mut retained = Retained::default();
    let mut pending = vec![(state_root.to_owned(), 0usize)];
    let mut seen = 0usize;
    while let Some((directory, depth)) = pending.pop() {
        if depth > SCAN_DEPTH_LIMIT {
            return Err(refuse(
                "The SpecGit state directory is nested deeper than the claim can verify.",
            ));
        }
        let entries = std::fs::read_dir(&directory)
            .map_err(|_| refuse("The SpecGit state directory cannot be inspected."))?;
        for entry in entries {
            seen += 1;
            if seen > SCAN_ENTRY_LIMIT {
                return Err(refuse(
                    "The SpecGit state directory is larger than the claim can verify.",
                ));
            }
            let path = entry
                .map_err(|_| refuse("The SpecGit state directory cannot be inspected."))?
                .path();
            let metadata = std::fs::symlink_metadata(&path)
                .map_err(|_| refuse("The SpecGit state directory cannot be inspected."))?;
            if metadata.is_dir() {
                if !transactions.contains(&path) {
                    pending.push((path, depth + 1));
                }
                continue;
            }
            if !metadata.is_file() {
                return Err(refuse(
                    "The SpecGit state directory contains a non-regular file.",
                ));
            }
            // Asset-store lock files hold only the fixed SpecGit marker, and the
            // claim holds some of them; Windows locks forbid a second reader.
            if handled.contains(&path)
                || path.file_name().is_some_and(|name| name == ".specgit-lock")
            {
                continue;
            }
            let backup = backup_name_digest(&path, &backups);
            let subscription = subscription_key(&path, &subscriptions);
            let kept = backup.is_some() || subscription.is_some();
            let limit = if backup.is_some() {
                BACKUP_FILE_LIMIT
            } else if subscription.is_some() {
                crate::declaration::MAX_BYTES as u64
            } else {
                SCAN_FILE_LIMIT
            };
            if metadata.len() > limit {
                return Err(refuse(
                    "A SpecGit state file is larger than the claim can verify.",
                ));
            }
            let snapshot = if kept {
                let snapshot = Snapshot::read(&path)
                    .map_err(|_| refuse("A SpecGit state file cannot be read."))?;
                // A file listed a moment ago that is now absent is unreadable
                // state, as for every other file, not an empty record.
                if snapshot.bytes.is_none() {
                    return Err(refuse("A SpecGit state file cannot be read."));
                }
                // A snapshot read allows far more than a kept file's limit, so a
                // file that grew after its metadata was read is refused here.
                if snapshot.bytes.as_ref().map_or(0, Vec::len) as u64 > limit {
                    return Err(refuse(
                        "A SpecGit state file is larger than the claim can verify.",
                    ));
                }
                Some(snapshot)
            } else {
                None
            };
            let owned;
            let bytes: &[u8] = match &snapshot {
                Some(snapshot) => snapshot.bytes.as_deref().unwrap_or_default(),
                None => {
                    // Bounded like the size check above: a file that grew after
                    // its metadata was read is refused, not read without limit.
                    let mut read = Vec::new();
                    std::fs::File::open(&path)
                        .and_then(|file| file.take(limit + 1).read_to_end(&mut read))
                        .map_err(|_| refuse("A SpecGit state file cannot be read."))?;
                    if read.len() as u64 > limit {
                        return Err(refuse(
                            "A SpecGit state file is larger than the claim can verify.",
                        ));
                    }
                    owned = read;
                    &owned
                }
            };
            if !names_recorded(bytes) {
                continue;
            }
            let recognized_backup =
                backup.is_some_and(|digest| is_migration_backup(bytes, digest, recorded, current));
            let recognized_subscription = subscription
                .is_some_and(|key| is_subscription_state(bytes, key, recorded, current));
            match snapshot {
                Some(snapshot) if recognized_backup => {
                    let fingerprint = assets::Fingerprint::of(&snapshot)
                        .map_err(|_| refuse("A SpecGit state file cannot be read."))?;
                    retained.backups.push((path, fingerprint));
                }
                Some(snapshot) if recognized_subscription => {
                    retained.subscriptions.push((path, snapshot))
                }
                _ => {
                    return Err(refuse(&format!(
                        "An unrecognized SpecGit state file still names the recorded root: {}.",
                        path.display()
                    )));
                }
            }
        }
    }
    let kept: u64 = retained.backups.iter().map(|(_, f)| f.size()).sum();
    if kept > BACKUP_TOTAL_LIMIT {
        return Err(Diagnostic::new(
            Code::OwnershipConflict,
            "setup",
            &format!(
                "The claim would keep {} migration backups of {kept} bytes in all, more than the {BACKUP_TOTAL_LIMIT} bytes it verifies while holding the project lock.",
                retained.backups.len()
            ),
            "Nothing was changed. Save a copy of the older migration backups elsewhere, move them out of the migration directory in the SpecGit state directory until at most 128 MiB remain, and preview the claim again.",
        ));
    }
    retained.backups.sort_by(|a, b| a.0.cmp(&b.0));
    retained.subscriptions.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(retained)
}

/// Read-only: decide whether the receipt can be claimed and compute the exact
/// rewrites. Every check runs against the re-anchored records, so a claim that
/// passes here leaves a state `init`, `setup` and `doctor` can prove.
fn plan(root: &Path, git_dir: &Path, hook_root: &Path) -> Result<Plan, Diagnostic> {
    assets::safe_path(root)?;
    assets::safe_path(git_dir)?;
    let state_root = git_dir.join("specgit-v2");
    let private = state_root.join("agent-assets");
    let receipt_path = private.join("ownership.json");
    let store_path = state_root.join("assets");
    let snapshot = Snapshot::read(&receipt_path)?;
    let Some(bytes) = &snapshot.bytes else {
        return Err(Diagnostic::input(
            "This checkout has no project integration receipt; there is nothing to claim.",
        ));
    };
    let recorded_receipt = decode(bytes)?;
    let recorded = recorded_receipt.root.clone();
    assets::safe_path(&recorded)?;
    // A recorded root that no longer resolves (a moved checkout on Windows)
    // is a different root, which is exactly what a claim re-anchors.
    if crate::project::same_root(&recorded, root).unwrap_or(false) {
        return Err(Diagnostic::input(
            "The project integration receipt already belongs to this root; there is nothing to claim.",
        ));
    }
    if !crate::config::worktree::shared_setup_guard_stores(root)?.is_empty() {
        return Err(refuse(
            "Shared Git guard custody exists for this repository; claim is limited to a standalone checkout.",
        ));
    }
    require_settled(
        &state_root,
        "An interrupted transaction requires recovery before the receipt root can be claimed.",
    )?;

    // Re-anchor the receipt and prove the result is still a valid receipt.
    let mut receipt = decode(bytes)?;
    receipt.rebase(|path| assets::rebase_path(path, &recorded, root))?;
    let receipt_bytes = serde_json::to_vec_pretty(&receipt)
        .map_err(|_| refuse("The project receipt cannot be represented."))?;
    let reread: ProjectReceipt = decode(&receipt_bytes)?;
    if reread.root != root {
        return Err(refuse("The re-anchored receipt does not name this root."));
    }
    let new_snapshot = Snapshot {
        bytes: Some(receipt_bytes.clone()),
        permissions: snapshot.permissions.clone(),
    };
    let old_digest = snapshot.digest().expect("present receipt");

    let mut journals = AssetStore::rebase_journals(&proof_stores(&state_root), &recorded, root)?;
    let (guard_receipts, mut dependencies) =
        crate::guard::rebased_receipts(&state_root, &recorded, root, hook_root, &mut journals)?;

    // The remainder of the receipt must match the disk exactly and be provable
    // from the re-anchored history, the same proof refresh will later perform.
    let prove = |path: &Path,
                 asset: &Snapshot,
                 digest: Option<&str>,
                 what: &str|
     -> Result<(), Diagnostic> {
        if journals.owned_pair(
            &old_digest,
            &receipt_path,
            &new_snapshot,
            path,
            asset,
            digest,
        )? {
            Ok(())
        } else {
            Err(conflict_at(
                what,
                path,
                None,
                "Ownership or permissions cannot be proved from the recorded history.",
            ))
        }
    };
    // The shared AGENTS.md entry Codex reads must not be hidden by an override,
    // the same check doctor makes.
    project::reject_shadowed_codex_guidance(root, &receipt)?;
    dependencies.push(depend(
        &root.join("AGENTS.override.md"),
        &Snapshot::read(&root.join("AGENTS.override.md"))?,
    ));
    let mut verified = Vec::new();
    for (relative, digest) in &receipt.skills {
        let path = root.join(relative);
        let current = Snapshot::read(&path)?;
        if current.digest().as_deref() != Some(digest.as_str()) {
            return Err(conflict_at(
                "project",
                &path,
                None,
                "The managed Skill differs from the receipt.",
            ));
        }
        prove(&path, &current, Some(digest), "project")?;
        dependencies.push(depend(&path, &current));
        verified.push(json!({"kind":"skill","path":path,"sha256":digest}));
    }
    for (host, old) in &receipt.instructions {
        let path = root.join(&old.instructions);
        let current = Snapshot::read(&path)?;
        if current.bytes.is_none() {
            return Err(conflict_at(
                host,
                &path,
                None,
                "Recorded guidance is missing and cannot be verified.",
            ));
        }
        // The recorded managed block must still be present exactly once.
        instruction_change(host, root, Some(old), false, false)?;
        prove(&path, &current, None, host)?;
        dependencies.push(depend(&path, &current));
        verified.push(json!({"kind":"instructions","host":host,"path":path}));
    }
    let mut hosted: BTreeMap<
        &str,
        (
            Option<&Registration>,
            Option<&crate::project_receipt::ReadonlyPermissionRegistration>,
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
        let current = Snapshot::read(&path)?;
        if current.bytes.is_none() {
            return Err(conflict_at(
                host,
                &path,
                None,
                "Recorded host settings are missing and cannot be verified.",
            ));
        }
        let entries = hooks.map(|old| old.entries.clone());
        let desired = permissions.map(|old| old.rules.clone());
        // Re-applying exactly the recorded content must be a no-op; any edit to
        // a registered hook entry or permission rule is a conflict here.
        let outcome = host_settings_change(
            host,
            &path,
            hooks,
            entries.as_ref(),
            &BTreeSet::new(),
            permissions,
            desired.as_ref(),
        )?;
        if !outcome.change.unchanged() {
            return Err(conflict_at(
                host,
                &path,
                None,
                "Recorded host settings differ from the receipt.",
            ));
        }
        prove(&path, &current, None, host)?;
        dependencies.push(depend(&path, &current));
        verified.push(json!({"kind":"host_settings","host":host,"path":path}));
    }

    let mut changes = vec![Change {
        path: receipt_path.clone(),
        permissions: snapshot.permissions.clone(),
        before: snapshot.clone(),
        after: Some(receipt_bytes),
    }];
    changes.extend(guard_receipts);
    changes.extend(journals.changes().iter().cloned());
    if changes.len() > 100 {
        return Err(refuse(
            "The recorded history has too many records to re-anchor in one transaction.",
        ));
    }
    let handled: BTreeSet<PathBuf> = changes.iter().map(|change| change.path.clone()).collect();
    let Retained {
        backups,
        subscriptions,
    } = scan_for_recorded_root(&state_root, &recorded, root, &handled)?;
    // A retained file is evidence of a precondition, not a record to rewrite:
    // its exact bytes join the preview digest and the pre-write recheck.
    let list = |files: Vec<(&PathBuf, String)>, note: &str| -> Vec<Value> {
        files
            .into_iter()
            .map(|(path, sha256)| json!({"path": path, "sha256": sha256, "note": note}))
            .collect()
    };
    let retained = list(
        backups
            .iter()
            .map(|(path, fingerprint)| (path, fingerprint.sha256().to_owned()))
            .collect(),
        "Kept byte for byte. It still records the previous root and serves manual recovery only; it is not ownership proof and authorizes no write.",
    );
    let retained_subscriptions = list(
        subscriptions
            .iter()
            .map(|(path, snapshot)| (path, snapshot.digest().unwrap_or_default()))
            .collect(),
        "Kept byte for byte. It is a watch subscription state that still names the previous root; it is not ownership proof and authorizes no write. The claim neither rewrites nor deletes it.",
    );
    // A subscription state is small, so its inspected snapshot moves into its
    // dependency as `before`, with `after` repeating its bytes as every
    // unchanged read dependency does. A backup holds up to 48 MiB: it stays a
    // fingerprint and is streamed when it is rechecked.
    dependencies.extend(subscriptions.into_iter().map(|(path, snapshot)| Change {
        path,
        after: snapshot.bytes.clone(),
        permissions: snapshot.permissions.clone(),
        before: snapshot,
    }));

    let evidence = json!({
        "scope": "project",
        "action": "claim_root",
        "recorded_root": recorded,
        "current_root": root,
        "verified": verified,
        "records": changes.iter().map(describe).collect::<Vec<_>>(),
        "permission_changes": journals.executable_gains(),
        "retained_migration_backups": retained,
        "retained_subscriptions": retained_subscriptions,
        "written": false,
    });
    Ok(Plan {
        changes,
        dependencies,
        fingerprints: backups,
        evidence,
        store_path,
        state_root,
    })
}

pub(super) fn digest(evidence: &Value) -> Result<String, Diagnostic> {
    Ok(assets::hash(&serde_json::to_vec(evidence).map_err(
        |_| Diagnostic::input("The claim preview cannot be represented."),
    )?))
}

pub(super) async fn git_path(
    process: &Process,
    cwd: &Path,
    args: &[&str],
) -> Result<PathBuf, Diagnostic> {
    let bytes = crate::project::git(process, cwd, args).await?;
    let text =
        std::str::from_utf8(&bytes).map_err(|_| Diagnostic::input("Git path is not UTF-8."))?;
    let path = PathBuf::from(crate::project::git_path_line(text));
    assets::safe_path(&path)?;
    Ok(path)
}

pub(super) fn transaction_id(id: &str) -> Result<(), Diagnostic> {
    if !id.starts_with("tx-") || !id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') {
        return Err(Diagnostic::input("Use an exact reported transaction id."));
    }
    Ok(())
}

pub async fn run(options: ClaimOptions, process: Process, cwd: &Path) -> Report {
    let result = execute(&options, &process, cwd).await;
    match result {
        Ok(evidence) => Report::success(
            "setup",
            if options.dry_run {
                "dry_run"
            } else if options.rollback.is_some() {
                "rolled_back"
            } else {
                "claimed"
            },
            evidence,
        ),
        Err(d) => Report::failure("setup", d),
    }
}

/// What a locked, previewed write says when its plan went stale or doctor
/// rejects the state it produced.
pub(super) struct Wording {
    /// The state is described in the message, for example "the claimed state".
    pub(super) rejected: &'static str,
    pub(super) rejected_remedy: &'static str,
    pub(super) stale_remedy: &'static str,
}

const CLAIM_WORDING: Wording = Wording {
    rejected: "The claim was rolled back because doctor would reject the claimed state",
    rejected_remedy: "The claim was rolled back and the receipt is unchanged. Resolve the finding named above (`specgit doctor` reports it), then preview the claim again.",
    stale_remedy: "Run specgit setup --claim-root --dry-run again and review its exact preview_sha256.",
};

/// The health planners `doctor` runs for the project integration, the init
/// guidance and the Git guard, called on the current disk state. Planning reads
/// only, so it is safe under the locks of a write. An error is a state doctor
/// rejects; a plan that merely proposes a repair is not one, as the write does
/// not promise a project that needs no repair. A missing or invalid
/// declaration is a separate doctor finding unrelated to the receipt.
async fn doctor_findings(
    process: &Process,
    root: &Path,
    git_dir: &Path,
    wording: &Wording,
) -> Result<(), Diagnostic> {
    let finding = |check: &str, d: Diagnostic| {
        Diagnostic::new(
            Code::OwnershipConflict,
            "setup",
            &format!("{} ({check} check): {}", wording.rejected, d.message),
            wording.rejected_remedy,
        )
    };
    let private = git_dir.join("specgit-v2");
    let source = std::env::current_exe()
        .map_err(|_| Diagnostic::input("Current executable is unavailable."))?;
    crate::setup::project::health_plan_with_context(
        process,
        root,
        &private.join("agent-assets"),
        &source,
    )
    .await
    .map_err(|d| finding("setup", d))?;
    if let Some(declaration) = crate::config::snapshot(root)
        .ok()
        .and_then(|snapshot| snapshot.bytes)
        .and_then(|bytes| crate::declaration::Declaration::parse(&bytes).ok())
    {
        crate::guidance::health_plan(root, &private, &declaration)
            .map_err(|d| finding("guidance", d))?;
    }
    crate::guard::health_plan(process, root)
        .await
        .map_err(|d| finding("guard", d))?;
    Ok(())
}

/// The checkout this write may operate on: a standalone repository whose Git
/// directory lies inside it. A linked worktree shares custody with other
/// checkouts, and a Git directory outside the checkout cannot be re-anchored by
/// path prefix. Returns the top level and the absolute Git directory.
pub(super) async fn standalone_checkout(
    process: &Process,
    cwd: &Path,
    refusal: &str,
) -> Result<(PathBuf, PathBuf), Diagnostic> {
    let root = git_path(process, cwd, &["rev-parse", "--show-toplevel"]).await?;
    let git_dir = git_path(process, cwd, &["rev-parse", "--absolute-git-dir"]).await?;
    let common = git_path(
        process,
        cwd,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )
    .await?;
    if !git_dir.starts_with(&root) || !crate::project::same_root(&common, &git_dir)? {
        return Err(refuse(refusal));
    }
    Ok((root, git_dir))
}

/// A read dependency on a large kept file: it must still hold the inspected
/// bytes and permissions, or the write fails as a concurrent edit.
fn verify_fingerprints(
    fingerprints: &mut [(PathBuf, assets::Fingerprint)],
    recheck: Recheck,
) -> Result<(), Diagnostic> {
    for (path, fingerprint) in fingerprints {
        if !fingerprint.unchanged(path, recheck)? {
            return Err(Diagnostic::new(
                Code::ConcurrentEdit,
                "setup",
                "A Git or project file that the plan was based on changed after planning.",
                "Preview again with the current Git configuration, ownership and project files.",
            ));
        }
    }
    Ok(())
}

/// Apply a previewed plan: native guard serialization precedes the asset store,
/// as for every other write, and everything is re-planned under both locks.
/// The re-plan must reproduce the reviewed preview; the assets that authorized
/// it are read dependencies that fail the write when they change before any
/// record is rewritten. Doctor is the final authority: a state it would reject
/// is rolled back so the records stay as found.
pub(super) async fn apply_locked(
    process: &Process,
    root: &Path,
    git_dir: &Path,
    (store_path, state_root): (&Path, &Path),
    preview: &str,
    wording: &Wording,
    replan: impl FnOnce(&Path) -> Result<Plan, Diagnostic>,
) -> Result<assets::Applied, Diagnostic> {
    let serialization = crate::config::worktree::lock_native_guard(process, root).await?;
    let allowed = state_root.to_owned();
    let store = AssetStore::lock(
        store_path,
        std::slice::from_ref(&allowed),
        Duration::from_secs(2),
    )?;
    let hook_root_locked = crate::config::worktree::hooks(process, root).await?;
    let locked = replan(&hook_root_locked)?;
    if digest(&locked.evidence)? != preview {
        return Err(Diagnostic::new(
            Code::ConcurrentEdit,
            "setup",
            "The recorded state changed while acquiring the lock.",
            wording.stale_remedy,
        ));
    }
    let dependencies = locked.dependencies;
    let mut fingerprints = locked.fingerprints;
    crate::setup::project::verify_dependencies(&dependencies)?;
    verify_fingerprints(&mut fingerprints, Recheck::Content)?;
    // A large kept file is streamed in full once before the first write and once
    // after the last. Between writes only its length, timestamps and identity
    // are compared against those the last content pass confirmed, so the data
    // read under the lock does not grow with the number of records the claim
    // rewrites; any change those fields show is judged by content, exactly as a
    // full check would.
    let applied = store.apply_recording_checked(locked.changes, &[], |_| {
        crate::setup::project::verify_dependencies(&dependencies)?;
        verify_fingerprints(&mut fingerprints, Recheck::Cheap)
    })?;
    if let Err(finding) = verify_fingerprints(&mut fingerprints, Recheck::Content) {
        store.rollback(&applied.transaction)?;
        return Err(finding);
    }
    if let Err(finding) = doctor_findings(process, root, git_dir, wording).await {
        store.rollback(&applied.transaction)?;
        return Err(finding);
    }
    drop(serialization);
    Ok(applied)
}

async fn execute(
    options: &ClaimOptions,
    process: &Process,
    cwd: &Path,
) -> Result<Value, Diagnostic> {
    crate::project::require_local_repository_environment()?;
    if options.rollback.is_some() && (options.dry_run || options.expect.is_some()) {
        return Err(Diagnostic::input(
            "Rollback restores a recorded claim transaction; omit --dry-run and --expect.",
        ));
    }
    if options.dry_run && options.expect.is_some() {
        return Err(Diagnostic::input(
            "--dry-run only previews; apply with --expect <preview_sha256> without --dry-run.",
        ));
    }
    let (root, git_dir) = standalone_checkout(
        process,
        cwd,
        "Claiming a receipt root requires a standalone checkout whose Git directory is inside it.",
    )
    .await?;
    let state_root = git_dir.join("specgit-v2");
    let store_path = state_root.join("assets");

    if let Some(id) = &options.rollback {
        transaction_id(id)?;
        let serialization = crate::config::worktree::lock_native_guard(process, &root).await?;
        let store = AssetStore::lock(
            &store_path,
            std::slice::from_ref(&state_root),
            Duration::from_secs(2),
        )?;
        let receipt_path = state_root.join("agent-assets/ownership.json");
        // Only a transaction that replaced a receipt of another root is a claim.
        let restored = store
            .rollback_content(id, &receipt_path)?
            .flatten()
            .ok_or_else(|| {
                Diagnostic::input("That transaction did not replace the project receipt.")
            })?;
        let earlier = decode(&restored)?;
        if crate::project::same_root(&earlier.root, &root).unwrap_or(false) {
            return Err(Diagnostic::input(
                "That transaction is not a receipt-root claim; use setup --rollback for it.",
            ));
        }
        // Every proof-bearing journal other than the claim was re-anchored by
        // it. A later committed transaction names the current root; restoring
        // the recorded root would leave it unprovable and block a new claim.
        let rewritten: BTreeSet<PathBuf> = store.rollback_paths(id)?.into_iter().collect();
        let own = store_path
            .join("transactions")
            .join(id)
            .join("journal.json");
        if AssetStore::proof_journal_paths(&proof_stores(&state_root))?
            .iter()
            .any(|journal| *journal != own && !rewritten.contains(journal))
        {
            return Err(Diagnostic::new(
                Code::RollbackConflict,
                "setup",
                "A later transaction depends on the claimed root; the claim cannot be rolled back.",
                "Keep the claim, or first roll back every later transaction, newest first, then roll back the claim.",
            ));
        }
        let applied = store.rollback(id)?;
        drop(serialization);
        return Ok(json!({
            "scope": "project",
            "action": "claim_root",
            "root": root,
            "restored_root": earlier.root,
            "rolled_back": applied.transaction,
            "records": applied.changes,
        }));
    }

    // Git resolves the hooks path from configuration that the copy carried
    // over; an absolute path may still point into the recorded root.
    let hook_root = crate::config::worktree::hooks(process, &root).await?;
    // Only the evidence and store locations of the unlocked plan are kept; its
    // inspected snapshots are released before the locked re-plan reads them again.
    let Plan {
        evidence: first_evidence,
        store_path: first_store_path,
        state_root: first_state_root,
        ..
    } = plan(&root, &git_dir, &hook_root)?;
    let preview = digest(&first_evidence)?;
    let mut evidence = first_evidence;
    evidence["preview_sha256"] = json!(preview);
    if options.dry_run {
        evidence["apply"] = json!(format!("specgit setup --claim-root --expect {preview}"));
        return Ok(evidence);
    }
    let Some(expect) = &options.expect else {
        return Err(Diagnostic::input(
            "Claiming writes state: preview with `specgit setup --claim-root --dry-run`, then apply with --expect <preview_sha256>.",
        ));
    };
    if *expect != preview {
        return Err(Diagnostic::new(
            Code::ConcurrentEdit,
            "setup",
            "The preview digest no longer matches the recorded state.",
            CLAIM_WORDING.stale_remedy,
        ));
    }

    let applied = apply_locked(
        process,
        &root,
        &git_dir,
        (&first_store_path, &first_state_root),
        &preview,
        &CLAIM_WORDING,
        |hook_root| plan(&root, &git_dir, hook_root),
    )
    .await?;
    evidence["written"] = json!(true);
    evidence["transaction"] = json!(applied);
    evidence["rollback"] = json!(format!(
        "specgit setup --claim-root --rollback {}",
        applied.transaction
    ));
    Ok(evidence)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_root_exemption_requires_a_whole_path() {
        let state = tempfile::tempdir().unwrap();
        let recorded = Path::new("/srv/proj");
        let current = Path::new("/srv/proj-copy");
        let file = state.path().join("record.json");
        let empty = BTreeSet::new();
        std::fs::write(&file, br#"{"root":"/srv/proj-copy/sub"}"#).unwrap();
        scan_for_recorded_root(state.path(), recorded, current, &empty).unwrap();
        std::fs::write(&file, br#"{"root":"/srv/proj-copy"}"#).unwrap();
        scan_for_recorded_root(state.path(), recorded, current, &empty).unwrap();
        std::fs::write(&file, br#"{"root":"/srv/proj-copy-old"}"#).unwrap();
        assert!(scan_for_recorded_root(state.path(), recorded, current, &empty).is_err());
    }
}
