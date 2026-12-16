//! Expected-content transactions for explicitly selected owned assets.
//! The journal retains recoverable preimages; an edit after planning is a conflict.
use crate::diagnostic::{Code, Diagnostic};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions, Permissions, TryLockError},
    io::{Read, Seek, SeekFrom, Write},
    path::{Component, Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

const FILE_LIMIT: u64 = 134_217_728;
const JOURNAL_LIMIT: usize = 1_048_576;
const LOCK_MARKER: &[u8] = b"specgit-owned-assets-v2\n";
pub fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
#[cfg(feature = "test-fixtures")]
fn fixture_crash(point: &str) {
    if std::env::var("SPECGIT_FIXTURE_ASSET_CRASH").as_deref() == Ok(point) {
        std::process::exit(99);
    }
}

/// Pause a fixture writer inside the locked transaction so tests can change
/// state that SpecGit's lock cannot serialize, such as `git worktree add`.
#[cfg(feature = "test-fixtures")]
fn fixture_pause(point: &str) {
    if std::env::var("SPECGIT_FIXTURE_ASSET_PAUSE").as_deref() != Ok(point) {
        return;
    }
    let Some(directory) = std::env::var_os("SPECGIT_FIXTURE_ASSET_PAUSE_DIR").map(PathBuf::from)
    else {
        return;
    };
    let _ = fs::write(directory.join("ready"), b"ready");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !directory.join("go").exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// Append a named event to the file a fixture test selects, so a test can count
/// work that a command does not report, such as full-content passes.
#[cfg(feature = "test-fixtures")]
fn fixture_event(event: &str) {
    let Some(log) = std::env::var_os("SPECGIT_FIXTURE_ASSET_EVENTS") else {
        return;
    };
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(log) {
        let _ = writeln!(file, "{event}");
    }
}

#[cfg(feature = "test-fixtures")]
fn fixture_atomic_pause(path: &Path, point: &str) {
    if std::env::var_os("SPECGIT_FIXTURE_ASSET_PAUSE_TARGET")
        .is_some_and(|selected| Path::new(&selected) != path)
    {
        return;
    }
    fixture_pause(point);
}

fn error(code: Code, message: &str) -> Diagnostic {
    Diagnostic::new(
        code,
        "owned_assets",
        message,
        "Keep the existing files. Inspect the reported transaction or refresh the plan before retrying.",
    )
}
fn io_error() -> Diagnostic {
    error(
        Code::IoFailed,
        "The owned-asset filesystem operation failed.",
    )
}

fn filesystem_error(operation: &str, cause: &std::io::Error) -> Diagnostic {
    // Error strings can contain user paths or file contents. Keep only the
    // operation and structured OS classification in machine-readable reports.
    error(
        Code::IoFailed,
        &format!(
            "The owned-asset filesystem operation {operation} failed (kind={:?}, os_code={:?}).",
            cause.kind(),
            cause.raw_os_error()
        ),
    )
}

/// Reject symbolic links at every existing component, including a dangling leaf.
pub fn safe_path(path: &Path) -> Result<(), Diagnostic> {
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return Err(error(
            Code::UnsafePath,
            &format!(
                "Asset paths must be absolute without traversal; rejected {:?}.",
                path
            ),
        ));
    }
    let mut prefix = PathBuf::new();
    for part in path.components() {
        prefix.push(part.as_os_str());
        // A Windows verbatim drive prefix is not a complete filesystem path
        // until its following root separator has been appended.
        if matches!(part, Component::Prefix(_)) {
            continue;
        }
        match fs::symlink_metadata(&prefix) {
            Ok(meta) if meta.file_type().is_symlink() => {
                return Err(error(
                    Code::UnsafePath,
                    &format!(
                        "A symbolic-link boundary at {:?} prevents this asset operation.",
                        prefix
                    ),
                ));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(filesystem_error("path_metadata", &e)),
        }
    }
    Ok(())
}

#[cfg(windows)]
fn same_missing_asset_path(recorded: &Path, selected: &Path) -> bool {
    if recorded == selected {
        return true;
    }
    // The leaf is absent, so require the same name under the same existing,
    // symlink-free parent. This accepts Windows verbatim/ordinary path aliases
    // without treating a different directory as owned.
    let (Some(recorded_parent), Some(selected_parent)) = (recorded.parent(), selected.parent())
    else {
        return false;
    };
    if recorded.file_name() != selected.file_name()
        || safe_path(recorded).is_err()
        || safe_path(selected).is_err()
    {
        return false;
    }
    matches!(
        (recorded_parent.canonicalize(), selected_parent.canonicalize()),
        (Ok(recorded), Ok(selected)) if recorded == selected
    )
}
/// Open only ordinary files; nonblocking/no-follow also covers a Unix leaf swap.
pub fn open_regular(path: &Path) -> std::io::Result<File> {
    if !fs::symlink_metadata(path)?.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Not a regular file",
        ));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Not a regular file",
        ));
    }
    Ok(file)
}

/// Open a persistent lock without following a substituted leaf on Unix.
pub(crate) fn open_lock(path: &Path) -> std::io::Result<File> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.is_file() => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Lock is not a regular file",
            ));
        }
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "Lock is not a regular file",
        ));
    }
    Ok(file)
}

fn ensure_directory(path: &Path) -> Result<(), Diagnostic> {
    safe_path(path)?;
    fs::create_dir_all(path).map_err(|e| filesystem_error("create_directory", &e))?;
    safe_path(path)
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub bytes: Option<Vec<u8>>,
    pub permissions: Option<Permissions>,
}
impl Snapshot {
    pub fn read(path: &Path) -> Result<Self, Diagnostic> {
        safe_path(path)?;
        let meta = match fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self {
                    bytes: None,
                    permissions: None,
                });
            }
            Err(e) => return Err(filesystem_error("snapshot_metadata", &e)),
        };
        if !meta.is_file() {
            return Err(error(
                Code::OwnershipConflict,
                "An asset destination is not a regular file.",
            ));
        }
        if meta.len() > FILE_LIMIT {
            return Err(error(
                Code::InputLimit,
                "An asset exceeds the bounded file allowance.",
            ));
        }
        let mut bytes = vec![];
        open_regular(path)
            .map_err(|e| filesystem_error("snapshot_open", &e))?
            .take(FILE_LIMIT + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| filesystem_error("snapshot_read", &e))?;
        if bytes.len() as u64 > FILE_LIMIT {
            return Err(error(
                Code::InputLimit,
                "An asset grew beyond its read allowance.",
            ));
        }
        safe_path(path)?;
        Ok(Self {
            bytes: Some(bytes),
            permissions: Some(meta.permissions()),
        })
    }
    pub fn digest(&self) -> Option<String> {
        self.bytes.as_deref().map(hash)
    }
}
/// The identity of a large file kept only as evidence: its length, permissions
/// and SHA-256, never its bytes. A read dependency on such a file holds a few
/// dozen bytes however large the file is, and a check streams the file instead
/// of buffering it.
#[derive(Clone, Debug)]
pub struct Fingerprint {
    len: u64,
    sha256: String,
    permissions: Option<Permissions>,
    stamp: Option<Stamp>,
}

/// How hard a [`Fingerprint`] check looks at the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recheck {
    /// Compare the content only when the file's length, timestamps or identity
    /// differ from those the last content pass confirmed. It reads nothing from
    /// a file untouched since then, so it can run before every write. A
    /// fingerprint that no content pass has confirmed yet is always streamed.
    Cheap,
    /// Stream the whole file and compare its content.
    Content,
}

/// What the filesystem reports about a file apart from its bytes. A write,
/// replacement or `chmod` normally moves at least one field, and the change
/// time cannot be set back by the writer on Unix; but timestamps are only as
/// fine as the filesystem clock, and Windows has no change time, so a cheap
/// check is an early refusal and a content pass stays the final authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: Option<std::time::SystemTime>,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
}

impl Stamp {
    fn of(meta: &fs::Metadata) -> Self {
        #[cfg(unix)]
        let identity = {
            use std::os::unix::fs::MetadataExt;
            (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec())
        };
        Self {
            len: meta.len(),
            modified: meta.modified().ok(),
            #[cfg(unix)]
            identity,
        }
    }
}

impl Fingerprint {
    /// Fingerprint the bytes of a snapshot just read. The caller drops the
    /// snapshot afterwards; the file is not read again here. No timestamps are
    /// taken: the file may have changed since the snapshot was read, so only a
    /// later content pass that matches these bytes confirms a stamp.
    pub fn of(snapshot: &Snapshot) -> Result<Self, Diagnostic> {
        let bytes = snapshot
            .bytes
            .as_deref()
            .ok_or_else(|| error(Code::OwnershipConflict, "A fingerprinted file is absent."))?;
        Ok(Self {
            len: bytes.len() as u64,
            sha256: hash(bytes),
            permissions: snapshot.permissions.clone(),
            stamp: None,
        })
    }

    pub fn size(&self) -> u64 {
        self.len
    }

    pub fn sha256(&self) -> &str {
        &self.sha256
    }

    /// Whether `path` still holds the same bytes with the same permissions. A
    /// missing file, a different length, other content or other permissions is
    /// `false`; a path that is no longer a regular file is an error, as for a
    /// snapshot read. A content pass that matches, with the file's stamp the
    /// same before and after it, records that stamp, so later cheap checks of
    /// a file touched once do not stream it again.
    pub fn unchanged(&mut self, path: &Path, recheck: Recheck) -> Result<bool, Diagnostic> {
        safe_path(path)?;
        let meta = match fs::symlink_metadata(path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(filesystem_error("snapshot_metadata", &e)),
        };
        if !meta.is_file() {
            return Err(error(
                Code::OwnershipConflict,
                "An asset destination is not a regular file.",
            ));
        }
        if meta.len() != self.len
            || PermissionRecord::capture(Some(&meta.permissions()))
                != PermissionRecord::capture(self.permissions.as_ref())
        {
            return Ok(false);
        }
        let observed = Stamp::of(&meta);
        if recheck == Recheck::Cheap && self.stamp == Some(observed) {
            return Ok(true);
        }
        #[cfg(feature = "test-fixtures")]
        fixture_event(&format!("content-pass:{}", path.display()));
        let mut digest = Sha256::new();
        let mut file = open_regular(path).map_err(|e| filesystem_error("snapshot_open", &e))?;
        let mut buffer = vec![0u8; 64 * 1024];
        let mut seen = 0u64;
        loop {
            let read = file
                .read(&mut buffer)
                .map_err(|e| filesystem_error("snapshot_read", &e))?;
            if read == 0 {
                break;
            }
            seen += read as u64;
            if seen > self.len {
                return Ok(false);
            }
            digest.update(&buffer[..read]);
        }
        // As for a snapshot read, an ancestor swapped while the file was read
        // makes the content unattributable to the path.
        safe_path(path)?;
        let same = seen == self.len
            && digest
                .finalize()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
                == self.sha256;
        if !same {
            return Ok(false);
        }
        // The permissions compared above were read before the file was opened:
        // a `chmod`, a deletion, or a swap to a file with the same bytes and
        // other permissions, during the pass is a change too. Adopt the stamp
        // only when nothing moved it during the read, so a write racing the
        // pass is never confirmed by it.
        let Ok(after) = fs::symlink_metadata(path) else {
            return Ok(false);
        };
        if !after.is_file()
            || PermissionRecord::capture(Some(&after.permissions()))
                != PermissionRecord::capture(self.permissions.as_ref())
        {
            return Ok(false);
        }
        if Stamp::of(&after) == observed {
            self.stamp = Some(observed);
        }
        Ok(true)
    }
}

#[derive(Clone, Debug)]
pub struct Change {
    pub path: PathBuf,
    pub before: Snapshot,
    pub after: Option<Vec<u8>>,
    pub permissions: Option<Permissions>,
}
impl Change {
    pub fn new(path: PathBuf, after: Option<Vec<u8>>) -> Result<Self, Diagnostic> {
        let before = Snapshot::read(&path)?;
        Ok(Self {
            path,
            permissions: before.permissions.clone(),
            before,
            after,
        })
    }
    pub fn unchanged(&self) -> bool {
        // An absent file that stays absent has no permissions to compare.
        if self.before.bytes.is_none() && self.after.is_none() {
            return true;
        }
        self.before.bytes == self.after
            && PermissionRecord::capture(self.before.permissions.as_ref())
                == PermissionRecord::capture(self.permissions.as_ref())
    }
    /// Mark a file the project is expected to commit. A file this change creates
    /// then gets the mode an ordinary new file would get under the current umask
    /// instead of the private default. Existing files keep their permissions, and
    /// private state must not call this. Call it once `after` is final.
    #[must_use]
    pub fn shared(mut self) -> Self {
        if self.before.bytes.is_none()
            && self.after.is_some()
            && self.permissions.is_none()
            && let Some(mode) = shared_mode()
        {
            self.permissions = Some(mode);
        }
        self
    }
}

/// The permissions a new ordinary file gets under the current umask, observed
/// from a probe file outside the project. Without proof, files stay private.
#[cfg(unix)]
fn shared_mode() -> Option<Permissions> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    static MODE: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    let mode = *MODE.get_or_init(|| {
        let directory = tempfile::tempdir().ok()?;
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o666)
            .open(directory.path().join("probe"))
            .ok()?;
        // A shared file is never executable, and the owner must keep read-write.
        let observed = file.metadata().ok()?.permissions().mode() & 0o666;
        (observed & 0o600 == 0o600).then_some(observed)
    });
    mode.map(Permissions::from_mode)
}
#[cfg(not(unix))]
fn shared_mode() -> Option<Permissions> {
    None
}

/// Paths Git tracks, by canonical project root, supplied by the layer that may
/// ask Git. A project asset recorded under an earlier mode is compared only by
/// what Git can express while it is tracked: the executable bit and read-only,
/// and it may not gain other-write or change setuid, setgid or sticky bits.
/// Anything not recorded here, including every private state file, stays exact.
/// This is process-wide: each command refreshes it before planning, and a
/// caller that skips the refresh sees the last recorded state for that root.
static TRACKED: Mutex<BTreeMap<PathBuf, BTreeSet<PathBuf>>> = Mutex::new(BTreeMap::new());

/// Replace what is known as tracked under `root`. An empty set (also the
/// answer to a failed probe) restores exact comparison.
pub fn record_tracked(root: &Path, relative: impl IntoIterator<Item = PathBuf>) {
    let Ok(root) = root.canonicalize() else {
        return;
    };
    let set: BTreeSet<PathBuf> = relative.into_iter().collect();
    if let Ok(mut tracked) = TRACKED.lock() {
        if set.is_empty() {
            tracked.remove(&root);
        } else {
            tracked.insert(root, set);
        }
    }
}

fn tracked_by_git(canonical: &Path) -> bool {
    TRACKED.lock().is_ok_and(|tracked| {
        tracked.iter().any(|(root, set)| {
            canonical
                .strip_prefix(root)
                .is_ok_and(|relative| set.contains(relative))
        })
    })
}
#[derive(Debug, Serialize)]
pub struct Applied {
    pub transaction: String,
    pub changes: usize,
}

/// A read-only maintenance preview. Construction never creates the asset store.
/// Dependencies include receipts, journals and external executable snapshots.
pub struct MaintenancePlan {
    store: PathBuf,
    allowed: Vec<PathBuf>,
    changes: Vec<Change>,
    dependencies: Vec<Change>,
    precondition: Option<Box<dyn Fn() -> Result<(), Diagnostic> + Send + Sync>>,
    serialization_locks: Vec<PathBuf>,
    observations: Vec<PathBuf>,
}

#[derive(Clone, Debug, Serialize)]
pub struct MaintenanceAsset {
    pub path: PathBuf,
    pub state: &'static str,
}

/// The exact files a plan inspected before any repair was applied.
#[derive(Clone)]
pub struct MaintenanceBaseline {
    reads: BTreeMap<PathBuf, Snapshot>,
    writes: BTreeSet<PathBuf>,
}

/// Files written by a completed plan, read back with their actual permissions.
#[derive(Clone)]
pub struct MaintenanceWrites(BTreeMap<PathBuf, Snapshot>);

impl MaintenancePlan {
    pub fn new(
        store: PathBuf,
        allowed: Vec<PathBuf>,
        changes: Vec<Change>,
        dependencies: Vec<Change>,
    ) -> Self {
        Self {
            store,
            allowed,
            changes,
            dependencies,
            precondition: None,
            serialization_locks: Vec::new(),
            observations: Vec::new(),
        }
    }

    /// Recheck a read-only ownership condition under the asset lock and before
    /// each write. The caller owns the check; the asset store stays independent
    /// of project-specific rules.
    pub fn with_precondition(
        mut self,
        check: impl Fn() -> Result<(), Diagnostic> + Send + Sync + 'static,
    ) -> Self {
        let previous = self.precondition.take();
        self.precondition = Some(Box::new(move || {
            if let Some(previous) = &previous {
                previous()?;
            }
            check()
        }));
        self
    }

    pub(crate) fn serialize_with(&mut self, path: PathBuf) {
        self.serialization_locks.push(path);
    }

    pub(crate) fn custody_store(&mut self, store: PathBuf) {
        if self.store != store {
            self.serialization_locks.push(self.store.clone());
            self.store = store;
        }
    }
    pub(crate) fn observe(&mut self, paths: Vec<PathBuf>) {
        self.observations.extend(paths);
    }

    pub(crate) fn extend(
        &mut self,
        changes: Vec<Change>,
        dependencies: Vec<Change>,
        allowed: Vec<PathBuf>,
    ) {
        self.changes.extend(changes);
        self.dependencies.extend(dependencies);
        self.allowed.extend(allowed);
    }

    pub(crate) fn planned_changes(&self) -> &[Change] {
        &self.changes
    }

    pub fn assets(&self) -> Vec<MaintenanceAsset> {
        self.changes
            .iter()
            .filter(|change| !change.unchanged())
            .map(|change| MaintenanceAsset {
                path: change.path.clone(),
                state: if change.after.is_none() {
                    "removed"
                } else if change.before.bytes.is_none() {
                    "created"
                } else {
                    "updated"
                },
            })
            .collect()
    }

    pub fn depend_on(&mut self, path: &Path) -> Result<(), Diagnostic> {
        let snapshot = Snapshot::read(path)?;
        self.depend_on_snapshot(path, &snapshot);
        Ok(())
    }

    pub fn depend_on_snapshot(&mut self, path: &Path, snapshot: &Snapshot) {
        self.dependencies.push(Change {
            path: path.to_owned(),
            before: snapshot.clone(),
            after: snapshot.bytes.clone(),
            permissions: snapshot.permissions.clone(),
        });
    }

    pub fn read_set(&self) -> MaintenanceBaseline {
        let mut paths = BTreeMap::new();
        for change in self.dependencies.iter().chain(&self.changes) {
            paths.insert(change.path.clone(), change.before.clone());
        }
        MaintenanceBaseline {
            reads: paths,
            writes: self
                .changes
                .iter()
                .filter(|change| !change.unchanged())
                .map(|change| change.path.clone())
                .collect(),
        }
    }

    /// Verify the exact postimages before treating them as this command's own
    /// writes during a subsequent plan. A concurrent edit never becomes proof.
    pub fn write_set(&self) -> Result<MaintenanceWrites, Diagnostic> {
        let mut paths = BTreeMap::new();
        for change in self.changes.iter().filter(|change| !change.unchanged()) {
            let current = Snapshot::read(&change.path)?;
            if !matches_after(change, &current) {
                return Err(error(
                    Code::ConcurrentEdit,
                    "A maintenance output changed after the transaction.",
                ));
            }
            paths.insert(change.path.clone(), current);
        }
        Ok(MaintenanceWrites(paths))
    }

    /// Bind a freshly planned step to the original read set plus only the
    /// postimages this command has confirmed from earlier steps.
    pub fn validate_rebase(
        &mut self,
        baseline: &MaintenanceBaseline,
        prior: &[MaintenanceWrites],
    ) -> Result<(), Diagnostic> {
        let current = self.read_set();
        for (path, snapshot) in &current.reads {
            if !baseline.reads.contains_key(path) {
                let expected = prior
                    .iter()
                    .filter_map(|writes| writes.0.get(path))
                    .next_back()
                    .ok_or_else(|| {
                        error(
                            Code::ConcurrentEdit,
                            "A replanned maintenance step reads a new unverified path.",
                        )
                    })?;
                if !same_snapshot(snapshot, expected)
                    || !same_snapshot(&Snapshot::read(path)?, expected)
                {
                    return Err(error(
                        Code::ConcurrentEdit,
                        "A new maintenance input differs from the confirmed repair output.",
                    ));
                }
            }
        }
        if !current.writes.is_subset(&baseline.writes) {
            return Err(error(
                Code::ConcurrentEdit,
                "A replanned maintenance step would expand its write scope.",
            ));
        }
        for (path, original) in &baseline.reads {
            let expected = prior
                .iter()
                .filter_map(|writes| writes.0.get(path))
                .next_back()
                .unwrap_or(original);
            let planned = self
                .dependencies
                .iter()
                .chain(&self.changes)
                .find(|change| &change.path == path);
            let actual = if let Some(change) = planned {
                &change.before
            } else {
                self.depend_on_snapshot(path, expected);
                expected
            };
            if !same_snapshot(actual, expected) || !same_snapshot(&Snapshot::read(path)?, expected)
            {
                return Err(error(
                    Code::ConcurrentEdit,
                    "A maintenance input changed outside the confirmed repairs.",
                ));
            }
        }
        Ok(())
    }

    pub fn apply(&self) -> Result<Applied, Diagnostic> {
        if self.assets().is_empty() {
            return Ok(Applied {
                transaction: String::new(),
                changes: 0,
            });
        }
        let _serialization: Vec<_> = self
            .serialization_locks
            .iter()
            .map(|path| AssetStore::lock(path, std::slice::from_ref(path), Duration::from_secs(2)))
            .collect::<Result<_, _>>()?;
        let store = AssetStore::lock(&self.store, &self.allowed, Duration::from_secs(2))?;
        if !store.pending_transactions()?.is_empty() {
            return Err(error(
                Code::RollbackConflict,
                "An interrupted transaction requires explicit recovery before maintenance.",
            ));
        }
        let filtered: Vec<_> = self
            .changes
            .iter()
            .filter(|change| !change.unchanged() || self.observations.contains(&change.path))
            .collect();
        let pending: Vec<_> = filtered
            .iter()
            .copied()
            .filter(|change| !change.unchanged())
            .collect();
        let recheck = |written: usize| {
            if let Some(check) = &self.precondition {
                check()?;
            }
            let changed_before = filtered[..written]
                .iter()
                .filter(|change| !change.unchanged())
                .count();
            for dependency in &self.dependencies {
                safe_path(&dependency.path)?;
                let current = Snapshot::read(&dependency.path)?;
                let own_write = pending[..changed_before]
                    .iter()
                    .find(|change| change.path == dependency.path);
                let matches = own_write.map_or_else(
                    || same_snapshot(&current, &dependency.before),
                    |change| matches_after(change, &current),
                );
                if !matches {
                    return Err(error(
                        Code::ConcurrentEdit,
                        "A maintenance dependency changed after planning.",
                    ));
                }
            }
            Ok(())
        };
        recheck(0)?;
        store.apply_recording_checked(self.changes.clone(), &self.observations, recheck)
    }
}

fn same_snapshot(left: &Snapshot, right: &Snapshot) -> bool {
    left.digest() == right.digest()
        && PermissionRecord::capture(left.permissions.as_ref())
            == PermissionRecord::capture(right.permissions.as_ref())
}

fn matches_after(change: &Change, actual: &Snapshot) -> bool {
    actual.digest() == change.after.as_deref().map(hash)
        && PermissionRecord::capture(actual.permissions.as_ref())
            == PermissionRecord::after(change.after.is_some(), change.permissions.as_ref())
}

/// A stable lock file is never deleted, avoiding lock-inode replacement races
/// between cooperating writers. OS release handles process death without PID reuse.
pub struct AssetStore {
    root: PathBuf,
    allowed: Vec<PathBuf>,
    _lock: File,
}
impl AssetStore {
    /// One-file runtime checkpoints use atomic replacement, without a rollback
    /// journal that could erase evidence of an already attempted remote write.
    pub(crate) fn checkpoint(
        &self,
        path: &Path,
        expected: &Snapshot,
        bytes: &[u8],
    ) -> Result<(), Diagnostic> {
        self.validate(path)?;
        let actual = Snapshot::read(path)?;
        if actual.bytes != expected.bytes {
            return Err(error(
                Code::ConcurrentEdit,
                "The checkpoint changed outside the held operation lock.",
            ));
        }
        #[cfg(feature = "test-fixtures")]
        fixture_atomic_pause(path, "checkpoint-before-atomic-write");
        atomic_expected(path, bytes, actual.permissions.as_ref(), &actual)
    }
    pub fn lock(root: &Path, allowed: &[PathBuf], timeout: Duration) -> Result<Self, Diagnostic> {
        if timeout.is_zero() || timeout > Duration::from_secs(30) {
            return Err(Diagnostic::input(
                "Asset lock timeout must be positive and at most 30 seconds.",
            ));
        }
        ensure_directory(root)?;
        for path in allowed {
            safe_path(path)?;
        }
        let lock_path = root.join(".specgit-lock");
        safe_path(&lock_path)?;
        // The creator writes the marker only under the held lock, so a
        // concurrent opener never observes partial content after acquisition.
        let mut file = open_lock(&lock_path).map_err(|e| filesystem_error("lock_open", &e))?;
        let start = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => break,
                Err(TryLockError::WouldBlock) if start.elapsed() < timeout => {
                    std::thread::sleep(Duration::from_millis(10))
                }
                Err(TryLockError::WouldBlock) => {
                    return Err(error(
                        Code::LockBusy,
                        "Another owned-asset transaction holds the lock.",
                    ));
                }
                Err(TryLockError::Error(e)) => return Err(filesystem_error("lock_acquire", &e)),
            }
        }
        safe_path(&lock_path)?;
        // Windows byte-range locks are mandatory: inspect through the owning
        // handle only after acquisition, never via a second unlocked reader.
        file.seek(SeekFrom::Start(0))
            .map_err(|e| filesystem_error("lock_seek", &e))?;
        let mut marker = Vec::new();
        (&mut file)
            .take(64)
            .read_to_end(&mut marker)
            .map_err(|e| filesystem_error("lock_marker_read", &e))?;
        // An empty lock is a SpecGit lock whose creator has not written the
        // marker yet or stopped first; it holds no foreign bytes to preserve.
        if marker.is_empty() {
            file.write_all(LOCK_MARKER)
                .map_err(|e| filesystem_error("lock_marker_write", &e))?;
            file.sync_all()
                .map_err(|e| filesystem_error("lock_marker_sync", &e))?;
        } else if marker != LOCK_MARKER {
            return Err(error(
                Code::OwnershipConflict,
                "The asset lock path belongs to another owner.",
            ));
        }
        let mut allowed = allowed.to_vec();
        allowed.push(root.to_owned());
        Ok(Self {
            root: root.into(),
            allowed,
            _lock: file,
        })
    }
    fn validate(&self, path: &Path) -> Result<(), Diagnostic> {
        safe_path(path)?;
        if !self
            .allowed
            .iter()
            .any(|root| path.starts_with(root) && path != root)
        {
            return Err(error(
                Code::UnsafePath,
                "The asset is outside the explicitly selected roots.",
            ));
        }
        Ok(())
    }
    pub fn pending_transactions(&self) -> Result<Vec<String>, Diagnostic> {
        Self::pending_at(&self.root)
    }
    /// Read-only inspection must not create the store or its lock file.
    pub(crate) fn pending_at(root: &Path) -> Result<Vec<String>, Diagnostic> {
        let directory = root.join("transactions");
        safe_path(&directory)?;
        if !directory.exists() {
            return Ok(vec![]);
        }
        let mut pending = vec![];
        for (i, entry) in fs::read_dir(directory).map_err(|_| io_error())?.enumerate() {
            if i >= 1000 {
                return Err(error(
                    Code::OutputLimit,
                    "Transaction inventory exceeds its bound; inspect retained backups before further writes.",
                ));
            }
            let entry = entry.map_err(|_| io_error())?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with("tx-") {
                continue;
            }
            let bytes = Snapshot::read(&entry.path().join("journal.json"))?;
            let Some(bytes) = bytes.bytes else {
                continue;
            };
            if bytes.len() > JOURNAL_LIMIT {
                return Err(error(
                    Code::InputLimit,
                    "Transaction journal exceeds its allowance.",
                ));
            }
            let journal: Journal = serde_json::from_slice(&bytes).map_err(|_| {
                error(
                    Code::RollbackConflict,
                    "A retained transaction journal is damaged.",
                )
            })?;
            if !journal.valid() {
                return Err(error(
                    Code::RollbackConflict,
                    "A retained transaction journal has invalid ownership state.",
                ));
            }
            if journal.state == "prepared" {
                pending.push(name);
            }
        }
        pending.sort();
        Ok(pending)
    }
    /// Existing init/migrate journals prove the exact bytes and permissions of
    /// declarations written before a separate removal command was shipped.
    pub(crate) fn owned_at(
        root: &Path,
        path: &Path,
        snapshot: &Snapshot,
    ) -> Result<Option<Change>, Diagnostic> {
        Self::owned_matching_at(root, path, snapshot, None)
    }
    /// Follow committed receipt revisions back to the transaction that wrote
    /// the asset. Every journal in the chain is returned for lock-time recheck.
    pub(crate) fn owned_pair_at(
        root: &Path,
        receipt_path: &Path,
        receipt: &Snapshot,
        asset_path: &Path,
        asset: &Snapshot,
        asset_digest: Option<&str>,
    ) -> Result<Option<Vec<Change>>, Diagnostic> {
        Self::owned_pair_across_at(
            &[root.to_owned()],
            receipt_path,
            receipt,
            asset_path,
            asset,
            asset_digest,
        )
    }

    pub(crate) fn owned_pair_across_at(
        roots: &[PathBuf],
        receipt_path: &Path,
        receipt: &Snapshot,
        asset_path: &Path,
        asset: &Snapshot,
        asset_digest: Option<&str>,
    ) -> Result<Option<Vec<Change>>, Diagnostic> {
        Self::read_pair_history(
            roots,
            receipt_path,
            receipt,
            asset_path,
            asset,
            asset_digest,
            false,
        )
    }

    /// Diagnose a missing selected asset. This proves historical selection only,
    /// never its lost contents or current permissions, and grants no write proof.
    pub(crate) fn selected_missing_asset_at(
        roots: &[PathBuf],
        receipt_path: &Path,
        receipt: &Snapshot,
        asset_path: &Path,
    ) -> Result<bool, Diagnostic> {
        let missing = Snapshot::read(asset_path)?;
        if missing.bytes.is_some() {
            return Ok(false);
        }
        Ok(Self::read_pair_history(
            roots,
            receipt_path,
            receipt,
            asset_path,
            &missing,
            None,
            true,
        )?
        .is_some())
    }

    fn read_pair_history(
        roots: &[PathBuf],
        receipt_path: &Path,
        receipt: &Snapshot,
        asset_path: &Path,
        asset: &Snapshot,
        asset_digest: Option<&str>,
        missing_diagnosis: bool,
    ) -> Result<Option<Vec<Change>>, Diagnostic> {
        if receipt.bytes.is_none()
            || (asset.bytes.is_none() && asset_digest.is_none() && !missing_diagnosis)
        {
            return Ok(None);
        }
        // Resolve the selected paths before reading journals so a bad path is
        // reported ahead of unrelated journal damage.
        receipt_path.canonicalize().map_err(|_| io_error())?;
        safe_path(asset_path)?;
        if asset.bytes.is_some() {
            asset_path.canonicalize().map_err(|_| io_error())?;
        }
        let records = Self::load_proof_records(roots)?;
        Self::prove_pair(
            &records,
            receipt.digest().expect("present receipt"),
            receipt_path,
            receipt,
            asset_path,
            asset,
            asset_digest,
            missing_diagnosis,
            None,
        )
    }

    /// Committed journals, and rolled-back journals that retained entries, are
    /// proof-bearing. Prepared and fully rolled-back journals prove nothing.
    fn load_proof_records(roots: &[PathBuf]) -> Result<Vec<ProofRecord>, Diagnostic> {
        let mut paths = Vec::new();
        for root in roots {
            let directory = root.join("transactions");
            safe_path(&directory)?;
            if !directory.exists() {
                continue;
            }
            for entry in fs::read_dir(directory).map_err(|_| io_error())? {
                if paths.len() >= 1000 {
                    return Err(error(
                        Code::OutputLimit,
                        "Transaction inventory exceeds its bound.",
                    ));
                }
                paths.push(entry.map_err(|_| io_error())?.path());
            }
        }
        paths.sort();
        let mut records = Vec::new();
        for entry in paths {
            if !entry
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("tx-"))
            {
                continue;
            }
            let journal_path = entry.join("journal.json");
            let before = Snapshot::read(&journal_path)?;
            let Some(bytes) = &before.bytes else { continue };
            let journal: Journal =
                serde_json::from_value(crate::input::json(bytes, JOURNAL_LIMIT, 20)?).map_err(
                    |_| {
                        error(
                            Code::RollbackConflict,
                            "A retained transaction journal is damaged.",
                        )
                    },
                )?;
            if !journal.valid() {
                return Err(error(
                    Code::RollbackConflict,
                    "A retained transaction journal is unsupported.",
                ));
            }
            if journal.state == "committed" || journal.state == "rolled_back_retaining" {
                records.push((journal_path, before, journal));
            }
        }
        Ok(records)
    }

    /// Journal paths of every proof-bearing transaction in `roots`.
    pub(crate) fn proof_journal_paths(roots: &[PathBuf]) -> Result<Vec<PathBuf>, Diagnostic> {
        Ok(Self::load_proof_records(roots)?
            .into_iter()
            .map(|(path, _, _)| path)
            .collect())
    }

    #[allow(clippy::too_many_arguments)]
    fn prove_pair(
        records: &[ProofRecord],
        initial_digest: String,
        receipt_path: &Path,
        receipt: &Snapshot,
        asset_path: &Path,
        asset: &Snapshot,
        asset_digest: Option<&str>,
        missing_diagnosis: bool,
        mut executable_gains: Option<&mut Vec<ExecutableGain>>,
    ) -> Result<Option<Vec<Change>>, Diagnostic> {
        let expected_receipt = receipt_path.canonicalize().map_err(|_| io_error())?;
        // A removed leaf (or its parent directory) cannot be canonicalized.
        // The journal path must exactly equal the selected absolute path.
        safe_path(asset_path)?;
        let expected_asset = if asset.bytes.is_some() {
            asset_path.canonicalize().map_err(|_| io_error())?
        } else {
            asset_path.to_owned()
        };
        // A partially rolled-back journal proves only the entries it retained.
        let records: Vec<(&PathBuf, &Snapshot, Vec<&Entry>)> = records
            .iter()
            .map(|(path, snapshot, journal)| {
                let retaining = journal.state == "rolled_back_retaining";
                let entries = journal
                    .entries
                    .iter()
                    .filter(|entry| !retaining || journal.retained_paths.contains(&entry.path))
                    .collect();
                (path, snapshot, entries)
            })
            .collect();
        let mut queue = std::collections::VecDeque::from([(
            initial_digest.clone(),
            PermissionRecord::capture(receipt.permissions.as_ref()),
        )]);
        let mut visited = std::collections::HashSet::new();
        let mut dependencies = Vec::new();
        let mut permission_conflicts = BTreeSet::new();
        let mut matched = false;
        let mut incomplete = false;
        while let Some((current, expected_permissions)) = queue.pop_front() {
            if !visited.insert((current.clone(), expected_permissions.clone())) {
                continue;
            }
            let mut receipt_found = false;
            for (path, snapshot, entries) in &records {
                let Some(receipt_entry) = entries.iter().find(|e| {
                    safe_path(&e.path).is_ok()
                        && e.path.canonicalize().ok().as_deref() == Some(expected_receipt.as_path())
                        && e.after.as_deref() == Some(current.as_str())
                }) else {
                    continue;
                };
                receipt_found = true;
                // Every reachable candidate matters: a matching branch cannot
                // hide a contradictory one, and all are lock-time dependencies.
                if !dependencies
                    .iter()
                    .any(|proof: &Change| proof.path == **path)
                {
                    dependencies.push(Change {
                        path: (*path).clone(),
                        before: (*snapshot).clone(),
                        after: snapshot.bytes.clone(),
                        permissions: snapshot.permissions.clone(),
                    });
                }
                if receipt_entry.after_permissions.as_ref() != Some(&expected_permissions) {
                    incomplete = true;
                    if let Some(recorded) = &receipt_entry.after_permissions {
                        permission_conflicts.insert(if current == initial_digest {
                            format!(
                                "Recorded permissions do not match the observed permissions for {}: recorded {}; observed {}.",
                                receipt_path.display(), recorded.description(), expected_permissions.description()
                            )
                        } else {
                            format!(
                                "Receipt permission records disagree for {}: earlier write {}; later preimage {}.",
                                receipt_path.display(), recorded.description(), expected_permissions.description()
                            )
                        });
                    }
                    continue;
                }
                let asset_entry = entries.iter().find(|e| {
                    safe_path(&e.path).is_ok()
                        && if asset.bytes.is_some() {
                            e.path.canonicalize().ok().as_deref() == Some(expected_asset.as_path())
                        } else {
                            #[cfg(windows)]
                            {
                                same_missing_asset_path(&e.path, &expected_asset)
                            }
                            #[cfg(not(windows))]
                            {
                                e.path == expected_asset
                            }
                        }
                });
                if let Some(entry) = asset_entry {
                    // A removal, different digest or missing permissions ends
                    // this branch. Never fall back to a still older asset.
                    if entry.after.is_none()
                        || asset_digest.is_some_and(|digest| entry.after.as_deref() != Some(digest))
                    {
                        incomplete = true;
                        continue;
                    }
                    let observed = if asset.bytes.is_none() {
                        PermissionRecord::after(true, None)
                    } else {
                        PermissionRecord::capture(asset.permissions.as_ref())
                    };
                    let tracked = asset.bytes.is_some() && tracked_by_git(&expected_asset);
                    if (missing_diagnosis
                        && entry.after_permissions.as_ref().is_some_and(|permissions| {
                            permissions.readonly.is_some()
                                && (!cfg!(unix) || permissions.unix_mode.is_some())
                        }))
                        || entry.after_permissions.as_ref().is_some_and(|recorded| {
                            recorded.agrees(&observed, tracked)
                                // A missing file is recreated with whatever the current
                                // umask gives, so any ordinary non-executable record fits.
                                || (asset.bytes.is_none() && recorded.is_shared_form())
                        })
                    {
                        matched = true;
                    } else if let Some(gains) = executable_gains.as_mut()
                        && asset.bytes.is_some()
                        && let Some(recorded) = &entry.after_permissions
                        && recorded.gains_execute_only(&observed)
                    {
                        // Only the explicit claim asks for this: the file differs
                        // from its record by the execute bit alone, which the
                        // caller reports and re-records instead of accepting
                        // silently.
                        if !gains
                            .iter()
                            .any(|gain| gain.journal == **path && gain.path == entry.path)
                        {
                            gains.push(ExecutableGain {
                                journal: (*path).clone(),
                                path: entry.path.clone(),
                                recorded: recorded.clone(),
                                observed,
                            });
                        }
                        matched = true;
                    } else {
                        incomplete = true;
                        if asset.bytes.is_some()
                            && let Some(recorded) = &entry.after_permissions
                        {
                            permission_conflicts.insert(format!(
                                "Recorded permissions do not match the observed permissions for {}: recorded {}; observed {}.",
                                asset_path.display(), recorded.description(), observed.description()
                            ));
                        }
                    }
                    continue;
                }
                if let Some(previous) = &receipt_entry.before {
                    queue.push_back((previous.clone(), receipt_entry.permissions.clone()));
                } else {
                    incomplete = true;
                }
            }
            incomplete |= !receipt_found;
        }
        if !permission_conflicts.is_empty() {
            return Err(Diagnostic::new(
                Code::OwnershipConflict,
                "owned_assets",
                &permission_conflicts
                    .into_iter()
                    .collect::<Vec<_>>()
                    .join(" "),
                "Keep the existing files and permissions. Reconcile the recorded and observed permissions explicitly, then preview again; no permission change or ownership adoption was authorized.",
            ));
        }
        Ok((matched && !incomplete).then_some(dependencies))
    }

    /// Re-anchor every proof-bearing journal of a verified copy from the root
    /// recorded at installation to the current root. Nothing is written: the
    /// returned changes are the journal rewrites for the caller's one transaction,
    /// and the in-memory records let the caller prove ownership before writing.
    /// A journal that names a path outside the recorded root is not re-anchored
    /// silently; it refuses the whole claim.
    pub(crate) fn rebase_journals(
        roots: &[PathBuf],
        recorded: &Path,
        current: &Path,
    ) -> Result<RebasedJournals, Diagnostic> {
        let mut records = Self::load_proof_records(roots)?;
        let mut changes = Vec::new();
        for (path, snapshot, journal) in &mut records {
            let outside = |path: &Path| {
                error(
                    Code::OwnershipConflict,
                    &format!(
                        "A retained transaction journal names {} outside the recorded root; the receipt root cannot be claimed.",
                        path.display()
                    ),
                )
            };
            for entry in &mut journal.entries {
                entry.path = rebase_path(&entry.path, recorded, current)
                    .ok_or_else(|| outside(&entry.path))?;
            }
            for retained in &mut journal.retained_paths {
                *retained =
                    rebase_path(retained, recorded, current).ok_or_else(|| outside(retained))?;
            }
            for directory in &mut journal.created_directories {
                directory.path = rebase_path(&directory.path, recorded, current)
                    .ok_or_else(|| outside(&directory.path))?;
            }
            if !journal.valid() {
                return Err(error(
                    Code::RollbackConflict,
                    "A re-anchored transaction journal has invalid ownership state.",
                ));
            }
            let bytes = serde_json::to_vec_pretty(&*journal).map_err(|_| io_error())?;
            if bytes.len() > JOURNAL_LIMIT {
                return Err(error(
                    Code::InputLimit,
                    "Transaction journal exceeds its size allowance.",
                ));
            }
            changes.push(Change {
                path: path.clone(),
                permissions: snapshot.permissions.clone(),
                before: snapshot.clone(),
                after: Some(bytes),
            });
        }
        Ok(RebasedJournals {
            records,
            changes,
            gains: Vec::new(),
        })
    }

    fn owned_matching_at(
        root: &Path,
        path: &Path,
        snapshot: &Snapshot,
        recorded_digest: Option<&str>,
    ) -> Result<Option<Change>, Diagnostic> {
        let directory = root.join("transactions");
        safe_path(&directory)?;
        if !directory.exists() {
            return Ok(None);
        }
        let mut paths = Vec::new();
        for (i, entry) in fs::read_dir(directory).map_err(|_| io_error())?.enumerate() {
            if i >= 1000 {
                return Err(error(
                    Code::OutputLimit,
                    "Transaction inventory exceeds its bound.",
                ));
            }
            paths.push(entry.map_err(|_| io_error())?.path());
        }
        paths.sort();
        let expected_path = path.canonicalize().map_err(|_| io_error())?;
        let tracked = snapshot.bytes.is_some() && tracked_by_git(&expected_path);
        for entry in paths {
            if !entry
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("tx-"))
            {
                continue;
            }
            let journal_path = entry.join("journal.json");
            let before = Snapshot::read(&journal_path)?;
            let Some(bytes) = &before.bytes else { continue };
            let journal: Journal =
                serde_json::from_value(crate::input::json(bytes, JOURNAL_LIMIT, 20)?).map_err(
                    |_| {
                        error(
                            Code::RollbackConflict,
                            "A retained transaction journal is damaged.",
                        )
                    },
                )?;
            if !journal.valid() {
                return Err(error(
                    Code::RollbackConflict,
                    "A retained transaction journal is unsupported.",
                ));
            }
            if (journal.state == "committed" || journal.state == "rolled_back_retaining")
                && journal.entries.iter().any(|entry| {
                    (journal.state == "committed" || journal.retained_paths.contains(&entry.path))
                        && safe_path(&entry.path).is_ok()
                        && entry.path.canonicalize().ok().as_ref() == Some(&expected_path)
                        && match recorded_digest {
                            Some(digest) => {
                                entry.after.as_deref() == Some(digest)
                                    && entry.after_permissions.as_ref().is_some_and(|recorded| {
                                        recorded.agrees(
                                            &PermissionRecord::capture(
                                                snapshot.permissions.as_ref(),
                                            ),
                                            tracked,
                                        )
                                    })
                            }
                            None => entry.matches_with(snapshot, true, tracked),
                        }
                })
            {
                return Ok(Some(Change {
                    path: journal_path,
                    after: before.bytes.clone(),
                    permissions: before.permissions.clone(),
                    before,
                }));
            }
        }
        Ok(None)
    }
    pub fn apply(&self, changes: Vec<Change>) -> Result<Applied, Diagnostic> {
        self.apply_checked(changes, |_| Ok(()))
    }
    /// A commit observer allows callers to stop after an external precondition
    /// changes. Failure rolls back committed entries using their expected hashes.
    pub fn apply_checked(
        &self,
        changes: Vec<Change>,
        mut before_write: impl FnMut(usize) -> Result<(), Diagnostic>,
    ) -> Result<Applied, Diagnostic> {
        self.apply_checked_recording(changes, &[], &mut before_write)
    }

    pub(crate) fn apply_recording_checked(
        &self,
        changes: Vec<Change>,
        observations: &[PathBuf],
        mut before_write: impl FnMut(usize) -> Result<(), Diagnostic>,
    ) -> Result<Applied, Diagnostic> {
        self.apply_checked_recording(changes, observations, &mut before_write)
    }

    fn apply_checked_recording(
        &self,
        changes: Vec<Change>,
        observations: &[PathBuf],
        before_write: &mut impl FnMut(usize) -> Result<(), Diagnostic>,
    ) -> Result<Applied, Diagnostic> {
        let pending = self.pending_transactions()?;
        if !pending.is_empty() {
            return Err(error(
                Code::RollbackConflict,
                &format!(
                    "An interrupted transaction requires explicit rollback first: {}",
                    pending.join(", ")
                ),
            ));
        }
        // Unchanged journal proofs are read dependencies. Validate them under
        // the lock even though they are not written into a new transaction.
        let mut paths = std::collections::HashSet::new();
        for change in &changes {
            self.validate(&change.path)?;
            if !paths.insert(&change.path) {
                return Err(Diagnostic::input(
                    "An asset path occurs twice in the transaction.",
                ));
            }
            self.expected_snapshot(&change.path, &change.before)?;
        }
        let proofs: Vec<_> = changes
            .iter()
            .filter(|c| c.unchanged())
            .map(|c| (c.path.clone(), c.before.clone()))
            .collect();
        let changes: Vec<_> = changes
            .into_iter()
            .filter(|c| !c.unchanged() || observations.contains(&c.path))
            .collect();
        if changes
            .iter()
            .map(|c| {
                c.before
                    .bytes
                    .as_ref()
                    .map_or(0, Vec::len)
                    .saturating_add(c.after.as_ref().map_or(0, Vec::len))
            })
            .try_fold(0usize, |a, b| a.checked_add(b))
            .is_none_or(|n| n > 268_435_456)
        {
            return Err(Diagnostic::input(
                "Asset transaction exceeds its total byte allowance.",
            ));
        }
        if changes.len() > 100 {
            return Err(Diagnostic::input(
                "At most 100 asset changes may be committed together.",
            ));
        }
        if changes.is_empty() {
            return Ok(Applied {
                transaction: String::new(),
                changes: 0,
            });
        }
        let transactions = self.root.join("transactions");
        ensure_directory(&transactions)?;
        let directory = tempfile::Builder::new()
            .prefix("tx-")
            .tempdir_in(&transactions)
            .map_err(|_| io_error())?
            .keep();
        private_directory(&directory)?;
        let id = directory
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(io_error)?
            .to_owned();
        let mut journal = Journal {
            version: 3,
            state: "prepared".into(),
            entries: vec![],
            retained_paths: vec![],
            created_directories: vec![],
        };
        for (i, change) in changes.iter().enumerate() {
            let backup = format!("{i}.before");
            if let Some(bytes) = &change.before.bytes {
                atomic(&directory.join(&backup), bytes, None)?;
            }
            journal.entries.push(Entry {
                path: change.path.clone(),
                before: change.before.digest(),
                after: change.after.as_deref().map(hash),
                backup,
                permissions: PermissionRecord::capture(change.before.permissions.as_ref()),
                after_permissions: Some(PermissionRecord::after(
                    change.after.is_some(),
                    change.permissions.as_ref(),
                )),
            });
        }
        self.save_journal(&directory, &journal)?;
        for (i, change) in changes.iter().enumerate() {
            let result = (|| {
                #[cfg(feature = "test-fixtures")]
                fixture_crash(&format!("before-write:{i}"));
                #[cfg(feature = "test-fixtures")]
                fixture_pause(&format!("before-write:{i}"));
                before_write(i)?;
                for (path, expected) in &proofs {
                    self.validate(path)?;
                    self.expected_snapshot(path, expected)?;
                }
                self.validate(&change.path)?;
                self.expected_snapshot(&change.path, &change.before)?;
                if change.unchanged() {
                    return Ok(());
                }
                match &change.after {
                    Some(bytes) => {
                        self.create_asset_parents(&change.path, &mut journal)?;
                        self.save_journal(&directory, &journal)?;
                        #[cfg(feature = "test-fixtures")]
                        fixture_atomic_pause(&change.path, "before-atomic-write");
                        atomic_expected(
                            &change.path,
                            bytes,
                            change.permissions.as_ref(),
                            &change.before,
                        )
                    }
                    None => fs::remove_file(&change.path).map_err(|_| io_error()),
                }
            })();
            if let Err(original) = result {
                // Restore only our own writes. A concurrent edit to the current
                // uncommitted entry belongs to its writer and is left intact.
                let current_was_written = Snapshot::read(&change.path)
                    .map(|s| journal.entries[i].matches(&s, true))
                    .unwrap_or(false);
                let end = if current_was_written { i + 1 } else { i };
                if self.restore(&directory, &journal.entries[..end]).is_err() {
                    return Err(error(
                        Code::RollbackConflict,
                        &format!(
                            "Transaction {id} could not be fully restored; retained backups require inspection."
                        ),
                    ));
                }
                self.prune_directories(&journal.created_directories, None)?;
                journal.state = "rolled_back".into();
                self.save_journal(&directory, &journal)?;
                return Err(original);
            }
        }
        #[cfg(feature = "test-fixtures")]
        fixture_crash("before-commit");
        journal.state = "committed".into();
        self.save_journal(&directory, &journal)?;
        Ok(Applied {
            transaction: id,
            changes: changes.len(),
        })
    }
    fn validate_directory(&self, path: &Path) -> Result<(), Diagnostic> {
        safe_path(path)?;
        if self.allowed.iter().any(|root| path.starts_with(root)) {
            Ok(())
        } else {
            Err(error(
                Code::UnsafePath,
                "The asset directory is outside the explicitly selected roots.",
            ))
        }
    }

    fn create_asset_parents(&self, path: &Path, journal: &mut Journal) -> Result<(), Diagnostic> {
        let mut missing = Vec::new();
        for parent in path.ancestors().skip(1) {
            if parent.exists() {
                break;
            }
            self.validate_directory(parent)?;
            missing.push(parent.to_owned());
        }
        for path in missing.into_iter().rev() {
            match fs::create_dir(&path) {
                Ok(()) => journal.created_directories.push(CreatedDirectory {
                    identity: DirectoryIdentity::capture(
                        &path,
                        &fs::metadata(&path).map_err(|_| io_error())?,
                    ),
                    permissions: PermissionRecord::capture(Some(
                        &fs::metadata(&path).map_err(|_| io_error())?.permissions(),
                    )),
                    path,
                }),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    safe_path(&path)?
                }
                Err(_) => return Err(io_error()),
            }
        }
        Ok(())
    }

    fn prune_directories(
        &self,
        directories: &[CreatedDirectory],
        root: Option<&Path>,
    ) -> Result<(), Diagnostic> {
        let mut directories: Vec<_> = directories.iter().collect();
        directories.sort_by_key(|directory| std::cmp::Reverse(directory.path.components().count()));
        for directory in directories {
            if root.is_some_and(|root| directory.path == root || !directory.path.starts_with(root))
            {
                continue;
            }
            self.validate_directory(&directory.path)?;
            let metadata = match fs::symlink_metadata(&directory.path) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(_) => return Err(io_error()),
            };
            if !metadata.is_dir()
                || directory.identity.is_none()
                || DirectoryIdentity::capture(&directory.path, &metadata) != directory.identity
                || PermissionRecord::capture(Some(&metadata.permissions())) != directory.permissions
            {
                continue;
            }
            match fs::remove_dir(&directory.path) {
                Ok(()) => {}
                Err(error)
                    if matches!(
                        error.kind(),
                        std::io::ErrorKind::DirectoryNotEmpty | std::io::ErrorKind::NotFound
                    ) => {}
                Err(_) => return Err(io_error()),
            }
        }
        Ok(())
    }

    /// Reclaim only empty project directories whose creation was recorded.
    /// Existing user directories and private journal evidence are retained.
    pub(crate) fn prune_empty_project_directories(&self, root: &Path) -> Result<(), Diagnostic> {
        let transactions = self.root.join("transactions");
        if !transactions.exists() {
            return Ok(());
        }
        for (index, entry) in fs::read_dir(&transactions)
            .map_err(|_| io_error())?
            .enumerate()
        {
            if index >= 1000 {
                return Err(error(
                    Code::OutputLimit,
                    "Transaction inventory exceeds its bound.",
                ));
            }
            let entry = entry.map_err(|_| io_error())?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with("tx-") {
                continue;
            }
            // The journal is written atomically before any asset or directory
            // proof. A transaction directory without one crashed before it
            // could change the project, so it is not evidence of ownership;
            // `pending_at` already applies the same rule. Explicit rollback of
            // a named transaction still reports the missing journal.
            if Snapshot::read(&entry.path().join("journal.json"))?
                .bytes
                .is_none()
            {
                continue;
            }
            let (_, journal) = self.rollback_journal(&name)?;
            if journal.state != "prepared" {
                self.prune_directories(&journal.created_directories, Some(root))?;
            }
        }
        Ok(())
    }

    fn expected_snapshot(&self, path: &Path, expected: &Snapshot) -> Result<(), Diagnostic> {
        let actual = Snapshot::read(path)?;
        if actual.digest() != expected.digest()
            || PermissionRecord::capture(actual.permissions.as_ref())
                != PermissionRecord::capture(expected.permissions.as_ref())
        {
            return Err(error(
                Code::ConcurrentEdit,
                "An asset or its permissions changed after inspection.",
            ));
        }
        Ok(())
    }
    fn save_journal(&self, directory: &Path, journal: &Journal) -> Result<(), Diagnostic> {
        let bytes = serde_json::to_vec_pretty(journal).map_err(|_| io_error())?;
        if bytes.len() > JOURNAL_LIMIT {
            return Err(error(
                Code::InputLimit,
                "Transaction journal exceeds its size allowance.",
            ));
        }
        atomic(&directory.join("journal.json"), &bytes, None)
    }
    fn restore(&self, directory: &Path, entries: &[Entry]) -> Result<(), Diagnostic> {
        self.restore_checked(directory, entries, &|| Ok(()))
    }
    /// Restore preimages, running `check` before every write and once after
    /// the last one. A failed check undoes this call's own writes, so an
    /// external precondition (such as an unchanged worktree inventory) holds
    /// for every restored file or for none of them.
    fn restore_checked(
        &self,
        directory: &Path,
        entries: &[Entry],
        check: &dyn Fn() -> Result<(), Diagnostic>,
    ) -> Result<(), Diagnostic> {
        // Validate every preimage before the first restore, including backup hashes.
        for entry in entries {
            self.validate(&entry.path)?;
            if entry.after_permissions.is_none() {
                return Err(error(
                    Code::RollbackConflict,
                    "Legacy rollback evidence lacks post-write permissions; preserve backups and inspect explicitly.",
                ));
            }
            let current = Snapshot::read(&entry.path)?;
            if !entry.matches(&current, false) && !entry.matches(&current, true) {
                return Err(error(
                    Code::RollbackConflict,
                    "A concurrent edit prevents safe rollback.",
                ));
            }
            if entry.before.is_some() {
                if entry.backup.contains(['/', '\\']) || entry.backup.starts_with('.') {
                    return Err(error(Code::UnsafePath, "Invalid backup locator."));
                }
                if Snapshot::read(&directory.join(&entry.backup))?.digest() != entry.before {
                    return Err(error(
                        Code::RollbackConflict,
                        "A backup is missing or changed.",
                    ));
                }
            }
        }
        #[cfg(feature = "test-fixtures")]
        let mut writes = 0usize;
        let mut written: Vec<(&Entry, Snapshot)> = Vec::new();
        for entry in entries.iter().rev() {
            let current = Snapshot::read(&entry.path)?;
            if entry.matches(&current, false) {
                continue;
            }
            if !entry.matches(&current, true) {
                return Err(error(
                    Code::RollbackConflict,
                    "A concurrent content or permission edit prevents rollback.",
                ));
            }
            #[cfg(feature = "test-fixtures")]
            {
                fixture_pause(&format!("before-rollback-write:{writes}"));
                writes += 1;
            }
            if let Err(original) = check() {
                return Err(undo_restore(&written, original));
            }
            written.push((entry, current));
            match &entry.before {
                Some(_) => {
                    let backup = Snapshot::read(&directory.join(&entry.backup))?;
                    atomic_expected(
                        &entry.path,
                        backup.bytes.as_deref().ok_or_else(io_error)?,
                        entry
                            .permissions
                            .restore(backup.permissions.as_ref())
                            .as_ref(),
                        &written.last().expect("restore snapshot").1,
                    )?;
                }
                None => fs::remove_file(&entry.path).map_err(|_| io_error())?,
            }
        }
        if let Err(original) = check() {
            return Err(undo_restore(&written, original));
        }
        Ok(())
    }
    fn rollback_journal(&self, id: &str) -> Result<(PathBuf, Journal), Diagnostic> {
        if !id.starts_with("tx-") || !id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-') {
            return Err(Diagnostic::input("Use an exact reported transaction id."));
        }
        let directory = self.root.join("transactions").join(id);
        let bytes = Snapshot::read(&directory.join("journal.json"))?
            .bytes
            .ok_or_else(io_error)?;
        let journal: Journal =
            serde_json::from_value(crate::input::json(&bytes, JOURNAL_LIMIT, 20)?)
                .map_err(|_| io_error())?;
        if !journal.valid() {
            return Err(Diagnostic::input("Unsupported transaction journal."));
        }
        #[cfg(windows)]
        for (index, entry) in journal.entries.iter().enumerate() {
            for other in &journal.entries[..index] {
                if same_asset_path(&entry.path, &other.path)? {
                    return Err(error(
                        Code::RollbackConflict,
                        "Journal entries alias the same rollback asset.",
                    ));
                }
            }
        }
        Ok((directory, journal))
    }
    pub(crate) fn rollback_paths(&self, id: &str) -> Result<Vec<PathBuf>, Diagnostic> {
        let (_, journal) = self.rollback_journal(id)?;
        if journal.state == "rolled_back" {
            return Ok(Vec::new());
        }
        Ok(journal
            .entries
            .iter()
            .filter(|entry| {
                journal.state != "rolled_back_retaining"
                    || journal.retained_paths.contains(&entry.path)
            })
            .map(|entry| entry.path.clone())
            .collect())
    }
    /// The target bytes after rollback, if this transaction owns the path.
    pub(crate) fn rollback_content(
        &self,
        id: &str,
        path: &Path,
    ) -> Result<Option<Option<Vec<u8>>>, Diagnostic> {
        let (directory, journal) = self.rollback_journal(id)?;
        if journal.state == "rolled_back" {
            return Ok(None);
        }
        let mut matched = None;
        for entry in &journal.entries {
            if (journal.state != "rolled_back_retaining"
                || journal.retained_paths.contains(&entry.path))
                && same_asset_path(&entry.path, path)?
            {
                if matched.is_some() {
                    return Err(error(
                        Code::RollbackConflict,
                        "Multiple journal entries resolve to the same rollback asset.",
                    ));
                }
                matched = Some(entry);
            }
        }
        let Some(entry) = matched else {
            return Ok(None);
        };
        self.validate(&entry.path)?;
        if entry.before.is_none() {
            return Ok(Some(None));
        }
        if entry.backup.contains(['/', '\\']) || entry.backup.starts_with('.') {
            return Err(error(Code::UnsafePath, "Invalid backup locator."));
        }
        let backup = Snapshot::read(&directory.join(&entry.backup))?;
        if backup.digest() != entry.before {
            return Err(error(
                Code::RollbackConflict,
                "A rollback preimage is missing or changed.",
            ));
        }
        Ok(Some(backup.bytes))
    }
    pub fn rollback(&self, id: &str) -> Result<Applied, Diagnostic> {
        self.rollback_retaining(id, &[]).map(|(applied, _)| applied)
    }
    /// Roll back a transaction but keep the current content of `retain` paths,
    /// such as worktree-shared files still used by another worktree.
    /// Returns the retained paths that the journal would otherwise have restored.
    pub fn rollback_retaining(
        &self,
        id: &str,
        retain: &[PathBuf],
    ) -> Result<(Applied, Vec<PathBuf>), Diagnostic> {
        self.rollback_retaining_checked(id, retain, &|| Ok(()))
    }
    /// [`Self::rollback_retaining`] with `check` run before every restore
    /// write and before the journal records the rollback. A failed check
    /// aborts, undoes this rollback's writes and leaves the journal unchanged.
    pub(crate) fn rollback_retaining_checked(
        &self,
        id: &str,
        retain: &[PathBuf],
        check: &dyn Fn() -> Result<(), Diagnostic>,
    ) -> Result<(Applied, Vec<PathBuf>), Diagnostic> {
        let (directory, mut journal) = self.rollback_journal(id)?;
        if journal.state == "rolled_back" {
            return Ok((
                Applied {
                    transaction: id.into(),
                    changes: 0,
                },
                Vec::new(),
            ));
        }
        let mut retained = Vec::new();
        let mut restored = Vec::new();
        for entry in &journal.entries {
            if journal.state == "rolled_back_retaining"
                && !journal.retained_paths.contains(&entry.path)
            {
                continue;
            }
            let mut keep = false;
            for selected in retain {
                keep |= same_asset_path(&entry.path, selected)?;
            }
            if keep {
                retained.push(entry.path.clone());
            } else {
                restored.push(entry.clone());
            }
        }
        self.restore_checked(&directory, &restored, check)?;
        journal.state = if retained.is_empty() {
            "rolled_back"
        } else {
            "rolled_back_retaining"
        }
        .into();
        journal.retained_paths = retained.clone();
        self.save_journal(&directory, &journal)?;
        self.prune_directories(&journal.created_directories, None)?;
        Ok((
            Applied {
                transaction: id.into(),
                changes: restored.len(),
            },
            retained,
        ))
    }
}

/// Put back the post-write content that an aborted restore replaced. A file
/// changed again since that restore belongs to its writer and stops the undo.
fn undo_restore(written: &[(&Entry, Snapshot)], original: Diagnostic) -> Diagnostic {
    for (entry, previous) in written.iter().rev() {
        let undone = Snapshot::read(&entry.path).and_then(|current| {
            if !entry.matches(&current, false) {
                return Err(io_error());
            }
            match &previous.bytes {
                Some(bytes) => {
                    atomic_expected(&entry.path, bytes, previous.permissions.as_ref(), &current)
                }
                None => fs::remove_file(&entry.path).map_err(|_| io_error()),
            }
        });
        if undone.is_err() {
            return error(
                Code::RollbackConflict,
                "A rollback precondition changed and the partial restore could not be fully undone; inspect the journal and backups before retrying.",
            );
        }
    }
    original
}

// Only Windows spelling aliases are equivalent here. Unix symlinks and
// unrelated roots never gain identity or authorization through this helper.
fn same_asset_path(left: &Path, right: &Path) -> Result<bool, Diagnostic> {
    if left == right {
        return Ok(true);
    }
    #[cfg(windows)]
    {
        fn identity(path: &Path) -> Result<PathBuf, Diagnostic> {
            safe_path(path)?;
            let mut existing = path;
            let mut missing = Vec::new();
            while !existing.try_exists().map_err(|_| io_error())? {
                missing.push(existing.file_name().ok_or_else(io_error)?.to_os_string());
                existing = existing.parent().ok_or_else(io_error)?;
            }
            let mut resolved = existing.canonicalize().map_err(|_| io_error())?;
            for component in missing.into_iter().rev() {
                resolved.push(component);
            }
            safe_path(&resolved)?;
            Ok(resolved)
        }
        Ok(identity(left)? == identity(right)?)
    }
    #[cfg(not(windows))]
    {
        Ok(false)
    }
}

/// The ordinary spelling of a canonical Windows disk/UNC path. Consumers must
/// verify it resolves to the selected directory before treating it as a root.
#[cfg(windows)]
pub(crate) fn ordinary_windows_path(path: &Path) -> Option<PathBuf> {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::Prefix;
    let Component::Prefix(prefix) = path.components().next()? else {
        return None;
    };
    let units: Vec<u16> = path.as_os_str().encode_wide().collect();
    let ordinary = match prefix.kind() {
        Prefix::VerbatimDisk(_) => units.get(4..)?.to_vec(),
        Prefix::VerbatimUNC(_, _) => {
            let mut ordinary = vec![b'\\' as u16, b'\\' as u16];
            ordinary.extend_from_slice(units.get(8..)?);
            ordinary
        }
        _ => return None,
    };
    Some(PathBuf::from(std::ffi::OsString::from_wide(&ordinary)))
}

/// Replace a recorded root prefix component-wise; anything outside it is `None`.
pub(crate) fn rebase_path(path: &Path, recorded: &Path, current: &Path) -> Option<PathBuf> {
    let rest = path.strip_prefix(recorded).ok()?;
    Some(if rest.as_os_str().is_empty() {
        current.to_owned()
    } else {
        current.join(rest)
    })
}

/// Journals re-anchored in memory, with the exact rewrites that persist them.
pub(crate) struct RebasedJournals {
    records: Vec<ProofRecord>,
    /// One rewrite per record, in the same order.
    changes: Vec<Change>,
    gains: Vec<ExecutableGain>,
}
impl RebasedJournals {
    pub(crate) fn changes(&self) -> &[Change] {
        &self.changes
    }
    /// The same ownership proof `owned_pair` performs, over the re-anchored
    /// journals. `initial_digest` is the digest of the receipt as the journals
    /// last wrote it, because the claim itself is not yet recorded.
    pub(crate) fn owned_pair(
        &self,
        initial_digest: &str,
        receipt_path: &Path,
        receipt: &Snapshot,
        asset_path: &Path,
        asset: &Snapshot,
        asset_digest: Option<&str>,
    ) -> Result<bool, Diagnostic> {
        if receipt.bytes.is_none() || (asset.bytes.is_none() && asset_digest.is_none()) {
            return Ok(false);
        }
        Ok(AssetStore::prove_pair(
            &self.records,
            initial_digest.to_owned(),
            receipt_path,
            receipt,
            asset_path,
            asset,
            asset_digest,
            false,
            None,
        )?
        .is_some())
    }

    /// `owned_pair`, except that an existing file whose record has no execute
    /// bit and whose only difference is that it now has execute bits including
    /// the owner's (`PermissionRecord::gains_execute_only`) is accepted: the
    /// journal entry is re-recorded with the observed mode in the rewrite this
    /// value already holds, and listed in `executable_gains`. Every other
    /// permission difference stays the same refusal. Only the explicit claim
    /// calls this; nothing is written here.
    pub(crate) fn owned_pair_accepting_executable_gain(
        &mut self,
        initial_digest: &str,
        receipt_path: &Path,
        receipt: &Snapshot,
        asset_path: &Path,
        asset: &Snapshot,
        asset_digest: Option<&str>,
    ) -> Result<bool, Diagnostic> {
        if receipt.bytes.is_none() || (asset.bytes.is_none() && asset_digest.is_none()) {
            return Ok(false);
        }
        let mut gains = Vec::new();
        if AssetStore::prove_pair(
            &self.records,
            initial_digest.to_owned(),
            receipt_path,
            receipt,
            asset_path,
            asset,
            asset_digest,
            false,
            Some(&mut gains),
        )?
        .is_none()
        {
            return Ok(false);
        }
        // Proved without any allowance: nothing to re-record or prove again.
        if gains.is_empty() {
            return Ok(true);
        }
        // Re-record on a copy: `self` changes only once the re-recorded history
        // proves the pair, so a refusal leaves no partial rewrite behind.
        let mut records = self.records.clone();
        let mut rewrites = Vec::new();
        for gain in &gains {
            let (index, (_, _, journal)) = records
                .iter_mut()
                .enumerate()
                .find(|(_, (path, _, _))| *path == gain.journal)
                .ok_or_else(io_error)?;
            let entry = journal
                .entries
                .iter_mut()
                .find(|entry| entry.path == gain.path)
                .ok_or_else(io_error)?;
            entry.after_permissions = Some(gain.observed.clone());
            if !journal.valid() {
                return Err(error(
                    Code::RollbackConflict,
                    "A re-anchored transaction journal has invalid ownership state.",
                ));
            }
            let bytes = serde_json::to_vec_pretty(&*journal).map_err(|_| io_error())?;
            if bytes.len() > JOURNAL_LIMIT {
                return Err(error(
                    Code::InputLimit,
                    "Transaction journal exceeds its size allowance.",
                ));
            }
            rewrites.push((index, bytes));
        }
        // The re-recorded history must now prove the pair without any allowance.
        if AssetStore::prove_pair(
            &records,
            initial_digest.to_owned(),
            receipt_path,
            receipt,
            asset_path,
            asset,
            asset_digest,
            false,
            None,
        )?
        .is_none()
        {
            return Ok(false);
        }
        self.records = records;
        for (index, bytes) in rewrites {
            self.changes[index].after = Some(bytes);
        }
        for gain in gains {
            if !self
                .gains
                .iter()
                .any(|known| known.journal == gain.journal && known.path == gain.path)
            {
                self.gains.push(gain);
            }
        }
        Ok(true)
    }

    /// The permission records the claim re-recorded, as preview evidence.
    pub(crate) fn executable_gains(&self) -> Vec<serde_json::Value> {
        let mut gains: Vec<&ExecutableGain> = self.gains.iter().collect();
        gains.sort_by(|a, b| (&a.path, &a.journal).cmp(&(&b.path, &b.journal)));
        gains.into_iter().map(ExecutableGain::evidence).collect()
    }
}

/// A recorded permission set that lacks every execute bit, for a file that now
/// has execute bits including the owner's and differs in nothing else.
pub(crate) struct ExecutableGain {
    journal: PathBuf,
    path: PathBuf,
    recorded: PermissionRecord,
    observed: PermissionRecord,
}
impl ExecutableGain {
    fn evidence(&self) -> serde_json::Value {
        serde_json::json!({
            "path": self.path,
            "journal": self.journal,
            "recorded": self.recorded.description(),
            "observed": self.observed.description(),
            "change": "record_executable",
            "note": "The record had no execute bit and the file has one now. The claim re-records the observed permissions in this transaction; it never changes file permissions.",
        })
    }
}

type ProofRecord = (PathBuf, Snapshot, Journal);

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    version: u32,
    state: String,
    entries: Vec<Entry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    retained_paths: Vec<PathBuf>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    created_directories: Vec<CreatedDirectory>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CreatedDirectory {
    path: PathBuf,
    permissions: PermissionRecord,
    // Missing identity in an older v3 proof never authorizes directory removal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    identity: Option<DirectoryIdentity>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct DirectoryIdentity {
    device: u64,
    inode: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    windows_id: Option<String>,
    created_seconds: u64,
    created_nanoseconds: u32,
}
impl DirectoryIdentity {
    #[cfg(unix)]
    fn capture(_path: &Path, metadata: &fs::Metadata) -> Option<Self> {
        use std::os::unix::fs::MetadataExt;
        let created = metadata
            .created()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?;
        Some(Self {
            device: metadata.dev(),
            inode: metadata.ino(),
            windows_id: None,
            created_seconds: created.as_secs(),
            created_nanoseconds: created.subsec_nanos(),
        })
    }
    #[cfg(windows)]
    fn capture(path: &Path, metadata: &fs::Metadata) -> Option<Self> {
        let created = metadata
            .created()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?;
        let (device, inode, windows_id) = match file_id::get_file_id(path).ok()? {
            file_id::FileId::HighRes {
                volume_serial_number,
                file_id,
            } => (volume_serial_number, 0, format!("high:{file_id:032x}")),
            file_id::FileId::LowRes {
                volume_serial_number,
                file_index,
            } => (u64::from(volume_serial_number), file_index, "low".into()),
            file_id::FileId::Inode { .. } => return None,
        };
        Some(Self {
            device,
            inode,
            windows_id: Some(windows_id),
            created_seconds: created.as_secs(),
            created_nanoseconds: created.subsec_nanos(),
        })
    }
    #[cfg(not(any(unix, windows)))]
    fn capture(_path: &Path, _metadata: &fs::Metadata) -> Option<Self> {
        None
    }
}
impl Journal {
    fn valid(&self) -> bool {
        matches!(self.version, 2 | 3)
            && (self.version == 3 || self.created_directories.is_empty())
            && self.created_directories.len() <= 1000
            && self.created_directories.iter().all(|directory| {
                self.entries.iter().any(|entry| {
                    entry.path != directory.path && entry.path.starts_with(&directory.path)
                })
            })
            && self.entries.len() <= 100
            && self
                .entries
                .iter()
                .map(|entry| &entry.path)
                .collect::<BTreeSet<_>>()
                .len()
                == self.entries.len()
            && self.retained_paths.len() <= 100
            && self.retained_paths.iter().collect::<BTreeSet<_>>().len()
                == self.retained_paths.len()
            && self
                .retained_paths
                .iter()
                .all(|path| self.entries.iter().any(|entry| entry.path == *path))
            && match self.state.as_str() {
                "prepared" | "committed" | "rolled_back" => self.retained_paths.is_empty(),
                "rolled_back_retaining" => !self.retained_paths.is_empty(),
                _ => false,
            }
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    path: PathBuf,
    before: Option<String>,
    after: Option<String>,
    backup: String,
    permissions: PermissionRecord,
    #[serde(default)]
    after_permissions: Option<PermissionRecord>,
}
impl Entry {
    fn matches(&self, snapshot: &Snapshot, after: bool) -> bool {
        self.matches_with(snapshot, after, false)
    }
    fn matches_with(&self, snapshot: &Snapshot, after: bool, tracked: bool) -> bool {
        let (digest, permissions) = if after {
            (&self.after, self.after_permissions.as_ref())
        } else {
            (&self.before, Some(&self.permissions))
        };
        snapshot.digest() == *digest
            && permissions.is_some_and(|recorded| {
                recorded.agrees(
                    &PermissionRecord::capture(snapshot.permissions.as_ref()),
                    tracked,
                )
            })
    }
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
struct PermissionRecord {
    readonly: Option<bool>,
    unix_mode: Option<u32>,
}
impl PermissionRecord {
    /// Exact equality, except that a Git-tracked file only has to agree on what
    /// Git can represent: any executable bit and the read-only state. Checkout
    /// rewrites the other mode bits (group write under umask 002), which says
    /// nothing about the content. Short of a zero umask it never makes a file
    /// world-writable, and it never sets setuid, setgid or sticky bits, so the
    /// observed mode may not carry an other-write bit the record lacks and its
    /// special bits must match.
    fn agrees(&self, observed: &Self, tracked: bool) -> bool {
        if self == observed {
            return true;
        }
        tracked
            && cfg!(unix)
            && self.readonly == observed.readonly
            && matches!(
                (self.unix_mode, observed.unix_mode),
                (Some(recorded), Some(current))
                    if (recorded & 0o111 != 0) == (current & 0o111 != 0)
                        && current & 0o002 <= recorded & 0o002
                        && current & 0o7000 == recorded & 0o7000
            )
    }
    /// Whether the only difference is the execute bit: this record has none and
    /// `observed` has some, including the owner's (Git, run by the file's owner,
    /// skips a hook only its group or others may execute), with every other
    /// mode bit and the read-only state equal. A lost execute bit, a group- or
    /// other-only execute bit, a changed read, write, setuid, setgid or sticky
    /// bit and an unknown mode are not.
    fn gains_execute_only(&self, observed: &Self) -> bool {
        cfg!(unix)
            && self.readonly == observed.readonly
            && matches!(
                (self.unix_mode, observed.unix_mode),
                (Some(recorded), Some(current))
                    if recorded & 0o111 == 0
                        && current & 0o100 != 0
                        && recorded & !0o111 == current & !0o111
            )
    }
    /// The shape of a mode an ordinary new file gets under some umask: writable,
    /// owner read-write, no executable bit and nothing beyond 0666.
    fn is_shared_form(&self) -> bool {
        cfg!(unix)
            && self.readonly == Some(false)
            && self.unix_mode.is_some_and(|mode| {
                mode & 0o111 == 0 && mode & 0o600 == 0o600 && mode & !0o666 == 0
            })
    }
    fn description(&self) -> String {
        let readonly = self
            .readonly
            .map_or_else(|| "unknown".into(), |value| value.to_string());
        match self.unix_mode {
            Some(mode) => format!("unix_mode={mode:04o}, readonly={readonly}"),
            None => format!("readonly={readonly}"),
        }
    }
    fn after(present: bool, permissions: Option<&Permissions>) -> Self {
        if !present {
            return Self::capture(None);
        }
        if let Some(p) = permissions {
            return Self::capture(Some(p));
        }
        Self {
            readonly: Some(false),
            unix_mode: if cfg!(unix) { Some(0o600) } else { None },
        }
    }
    fn capture(p: Option<&Permissions>) -> Self {
        #[cfg(unix)]
        let unix_mode = {
            use std::os::unix::fs::PermissionsExt;
            p.map(|p| p.mode() & 0o7777)
        };
        #[cfg(not(unix))]
        let unix_mode = None;
        Self {
            readonly: p.map(Permissions::readonly),
            unix_mode,
        }
    }
    fn restore(&self, fallback: Option<&Permissions>) -> Option<Permissions> {
        let _ = fallback;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            self.unix_mode.map(Permissions::from_mode)
        }
        #[cfg(not(unix))]
        {
            fallback.map(|permissions| {
                let mut p = permissions.clone();
                if let Some(readonly) = self.readonly {
                    p.set_readonly(readonly);
                }
                p
            })
        }
    }
}
fn private_directory(path: &Path) -> Result<(), Diagnostic> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, Permissions::from_mode(0o700)).map_err(|_| io_error())?;
    }
    let _ = path;
    Ok(())
}
fn atomic(path: &Path, bytes: &[u8], permissions: Option<&Permissions>) -> Result<(), Diagnostic> {
    let expected = Snapshot::read(path)?;
    atomic_expected(path, bytes, permissions, &expected)
}

fn atomic_expected(
    path: &Path,
    bytes: &[u8],
    permissions: Option<&Permissions>,
    expected: &Snapshot,
) -> Result<(), Diagnostic> {
    let parent = path.parent().ok_or_else(io_error)?;
    ensure_directory(parent)?;
    safe_path(path)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)
        .map_err(|e| filesystem_error("temporary_create", &e))?;
    temp.write_all(bytes)
        .map_err(|e| filesystem_error("temporary_write", &e))?;
    #[cfg(unix)]
    if permissions.is_none() {
        use std::os::unix::fs::PermissionsExt;
        temp.as_file()
            .set_permissions(Permissions::from_mode(0o600))
            .map_err(|e| filesystem_error("temporary_private_permissions", &e))?;
    }
    if let Some(permissions) = permissions {
        temp.as_file()
            .set_permissions(permissions.clone())
            .map_err(|e| filesystem_error("temporary_permissions", &e))?;
    }
    temp.as_file()
        .sync_all()
        .map_err(|e| filesystem_error("temporary_sync", &e))?;
    safe_path(path)?;
    check_atomic_destination(path, expected)?;
    #[cfg(not(windows))]
    temp.persist(path)
        .map_err(|e| filesystem_error("atomic_replace", &e.error))?;
    #[cfg(windows)]
    persist_windows(temp, path, expected)?;
    #[cfg(unix)]
    File::open(parent)
        .and_then(|f| f.sync_all())
        .map_err(|e| filesystem_error("directory_sync", &e))?;
    Ok(())
}

fn check_atomic_destination(path: &Path, expected: &Snapshot) -> Result<(), Diagnostic> {
    let actual = Snapshot::read(path)?;
    if actual.bytes != expected.bytes
        || PermissionRecord::capture(actual.permissions.as_ref())
            != PermissionRecord::capture(expected.permissions.as_ref())
    {
        return Err(error(
            Code::ConcurrentEdit,
            "The destination changed before its atomic replacement completed.",
        ));
    }
    Ok(())
}

#[cfg(windows)]
fn persist_windows(
    mut temp: tempfile::NamedTempFile,
    path: &Path,
    expected: &Snapshot,
) -> Result<(), Diagnostic> {
    let started = Instant::now();
    loop {
        check_atomic_destination(path, expected)?;
        match temp.persist(path) {
            Ok(_) => return Ok(()),
            Err(failure) => {
                // Keep the original caller snapshot across all retry attempts.
                // Classify an edit before a terminal filesystem error as well.
                #[cfg(feature = "test-fixtures")]
                if matches!(failure.error.raw_os_error(), Some(5 | 32 | 33)) {
                    fixture_atomic_pause(path, "atomic-replace-blocked");
                }
                check_atomic_destination(path, expected)?;
                if !matches!(failure.error.raw_os_error(), Some(5 | 32 | 33))
                    || started.elapsed() >= Duration::from_secs(1)
                {
                    return Err(filesystem_error("atomic_replace", &failure.error));
                }
                temp = failure.file;
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
}

#[cfg(test)]
mod maintenance_observation_tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    fn temporary_root() -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        (temp, root)
    }

    fn planned(
        root: &Path,
        changes: Vec<Change>,
        dependencies: Vec<Change>,
        observations: Vec<PathBuf>,
    ) -> MaintenancePlan {
        let mut plan = MaintenancePlan::new(
            root.join("state"),
            vec![root.to_owned()],
            changes,
            dependencies,
        );
        plan.observe(observations);
        plan
    }

    #[test]
    fn leading_observations_match_only_the_written_changed_prefix() {
        let (_temp, root) = temporary_root();
        let hook = root.join("pre-commit");
        let push = root.join("pre-push");
        let changed = root.join("changed");
        let dependency = root.join("dependency");
        fs::write(&hook, b"hook\n").unwrap();
        fs::write(&push, b"hook\n").unwrap();
        fs::write(&changed, b"old\n").unwrap();
        fs::write(&dependency, b"dependency\n").unwrap();
        let changes = vec![
            Change::new(hook.clone(), Some(b"hook\n".to_vec())).unwrap(),
            Change::new(push.clone(), Some(b"hook\n".to_vec())).unwrap(),
            Change::new(changed.clone(), Some(b"new\n".to_vec())).unwrap(),
        ];
        let dependencies =
            vec![Change::new(dependency.clone(), Some(b"dependency\n".to_vec())).unwrap()];
        let plan = planned(
            &root,
            changes,
            dependencies,
            vec![hook.clone(), push.clone()],
        );
        let applied = plan.apply().unwrap();
        assert_eq!(fs::read(&changed).unwrap(), b"new\n");
        assert_eq!(fs::read(&hook).unwrap(), b"hook\n");
        assert_eq!(fs::read(&push).unwrap(), b"hook\n");
        let store = AssetStore::lock(
            &root.join("state"),
            std::slice::from_ref(&root),
            Duration::from_secs(2),
        )
        .unwrap();
        store.rollback(&applied.transaction).unwrap();
        assert_eq!(fs::read(&changed).unwrap(), b"old\n");
    }

    #[test]
    fn between_observations_match_an_overlapping_dependency_only_after_its_write() {
        let (_temp, root) = temporary_root();
        let first = root.join("first");
        let observed = root.join("observed");
        let second = root.join("second");
        fs::write(&first, b"first-old\n").unwrap();
        fs::write(&observed, b"observed\n").unwrap();
        fs::write(&second, b"second-old\n").unwrap();
        let changes = vec![
            Change::new(first.clone(), Some(b"first-new\n".to_vec())).unwrap(),
            Change::new(observed.clone(), Some(b"observed\n".to_vec())).unwrap(),
            Change::new(second.clone(), Some(b"second-new\n".to_vec())).unwrap(),
        ];
        let dependencies = vec![
            Change::new(first.clone(), Some(b"first-old\n".to_vec())).unwrap(),
            Change::new(second.clone(), Some(b"second-old\n".to_vec())).unwrap(),
        ];
        let plan = planned(&root, changes, dependencies, vec![observed.clone()]);
        plan.apply().unwrap();
        assert_eq!(fs::read(&first).unwrap(), b"first-new\n");
        assert_eq!(fs::read(&observed).unwrap(), b"observed\n");
        assert_eq!(fs::read(&second).unwrap(), b"second-new\n");
    }

    #[test]
    fn trailing_observations_do_not_index_past_the_changed_prefix() {
        let (_temp, root) = temporary_root();
        let changed = root.join("changed");
        let first = root.join("observed-1");
        let second = root.join("observed-2");
        let dependency = root.join("dependency");
        fs::write(&changed, b"old\n").unwrap();
        fs::write(&first, b"first\n").unwrap();
        fs::write(&second, b"second\n").unwrap();
        fs::write(&dependency, b"dependency\n").unwrap();
        let changes = vec![
            Change::new(changed.clone(), Some(b"new\n".to_vec())).unwrap(),
            Change::new(first.clone(), Some(b"first\n".to_vec())).unwrap(),
            Change::new(second.clone(), Some(b"second\n".to_vec())).unwrap(),
        ];
        let dependencies =
            vec![Change::new(dependency.clone(), Some(b"dependency\n".to_vec())).unwrap()];
        let plan = planned(
            &root,
            changes,
            dependencies,
            vec![first.clone(), second.clone()],
        );
        plan.apply().unwrap();
        assert_eq!(fs::read(&changed).unwrap(), b"new\n");
        assert_eq!(fs::read(&first).unwrap(), b"first\n");
        assert_eq!(fs::read(&second).unwrap(), b"second\n");
    }

    #[test]
    fn a_failed_write_restores_written_bytes_and_clears_the_pending_barrier() {
        let (_temp, root) = temporary_root();
        let first = root.join("first");
        let second = root.join("second");
        let next_path = root.join("next");
        fs::write(&first, b"first-old\n").unwrap();
        fs::write(&second, b"second-old\n").unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let visits = Arc::clone(&calls);
        let plan = planned(
            &root,
            vec![
                Change::new(first.clone(), Some(b"first-new\n".to_vec())).unwrap(),
                Change::new(second.clone(), Some(b"second-new\n".to_vec())).unwrap(),
            ],
            vec![],
            vec![],
        )
        .with_precondition(move || {
            if visits.fetch_add(1, Ordering::SeqCst) + 1 == 3 {
                return Err(error(Code::ConcurrentEdit, "Stop before the second write."));
            }
            Ok(())
        });
        assert_eq!(plan.apply().unwrap_err().code, Code::ConcurrentEdit);
        assert_eq!(fs::read(&first).unwrap(), b"first-old\n");
        assert_eq!(fs::read(&second).unwrap(), b"second-old\n");
        let store = AssetStore::lock(
            &root.join("state"),
            std::slice::from_ref(&root),
            Duration::from_secs(2),
        )
        .unwrap();
        assert!(store.pending_transactions().unwrap().is_empty());
        drop(store);
        let next_plan = planned(
            &root,
            vec![Change::new(next_path.clone(), Some(b"next\n".to_vec())).unwrap()],
            vec![],
            vec![],
        );
        next_plan.apply().unwrap();
        assert_eq!(fs::read(&next_path).unwrap(), b"next\n");
    }

    #[test]
    fn a_later_edit_is_preserved_and_keeps_the_pending_barrier() {
        let (_temp, root) = temporary_root();
        let first = root.join("first");
        let second = root.join("second");
        let next_path = root.join("next");
        fs::write(&first, b"first-old\n").unwrap();
        fs::write(&second, b"second-old\n").unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let visits = Arc::clone(&calls);
        let edited = first.clone();
        let plan = planned(
            &root,
            vec![
                Change::new(first.clone(), Some(b"first-new\n".to_vec())).unwrap(),
                Change::new(second.clone(), Some(b"second-new\n".to_vec())).unwrap(),
            ],
            vec![],
            vec![],
        )
        .with_precondition(move || {
            if visits.fetch_add(1, Ordering::SeqCst) + 1 == 3 {
                fs::write(&edited, b"later edit\n").unwrap();
                return Err(error(Code::ConcurrentEdit, "Stop after a later edit."));
            }
            Ok(())
        });
        assert_eq!(plan.apply().unwrap_err().code, Code::RollbackConflict);
        assert_eq!(fs::read(&first).unwrap(), b"later edit\n");
        assert_eq!(fs::read(&second).unwrap(), b"second-old\n");
        let pending = {
            let store = AssetStore::lock(
                &root.join("state"),
                std::slice::from_ref(&root),
                Duration::from_secs(2),
            )
            .unwrap();
            store.pending_transactions().unwrap()
        };
        assert_eq!(pending.len(), 1);
        let next_plan = planned(
            &root,
            vec![Change::new(next_path.clone(), Some(b"next\n".to_vec())).unwrap()],
            vec![],
            vec![],
        );
        assert_eq!(next_plan.apply().unwrap_err().code, Code::RollbackConflict);
        assert!(!next_path.exists());
        let store = AssetStore::lock(
            &root.join("state"),
            std::slice::from_ref(&root),
            Duration::from_secs(2),
        )
        .unwrap();
        assert_eq!(
            store.rollback(&pending[0]).unwrap_err().code,
            Code::RollbackConflict
        );
        assert_eq!(fs::read(&first).unwrap(), b"later edit\n");
        assert_eq!(store.pending_transactions().unwrap(), pending);
    }
}

#[cfg(test)]
mod rollback_terminal_tests {
    use super::*;

    #[test]
    fn historical_directory_proofs_preserve_user_recreated_directories() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let store = AssetStore::lock(
            &root.join("state"),
            std::slice::from_ref(&root),
            Duration::from_secs(2),
        )
        .unwrap();
        let parent = root.join("owned");
        let asset = parent.join("file");
        store
            .apply(vec![
                Change::new(asset.clone(), Some(b"first".to_vec())).unwrap(),
            ])
            .unwrap();
        store
            .apply(vec![Change::new(asset.clone(), None).unwrap()])
            .unwrap();
        store.prune_empty_project_directories(&root).unwrap();
        // A filesystem without reliable identity evidence preserves directories.
        if parent.exists() {
            fs::remove_dir(&parent).unwrap();
        }
        fs::create_dir(&parent).unwrap();
        let user_identity = fs::metadata(&parent).unwrap();
        store
            .apply(vec![
                Change::new(asset.clone(), Some(b"second".to_vec())).unwrap(),
            ])
            .unwrap();
        store
            .apply(vec![Change::new(asset.clone(), None).unwrap()])
            .unwrap();
        store.prune_empty_project_directories(&root).unwrap();
        assert!(
            parent.is_dir(),
            "an old proof must not own a later user directory"
        );
        assert_eq!(
            DirectoryIdentity::capture(&parent, &fs::metadata(&parent).unwrap()),
            DirectoryIdentity::capture(&parent, &user_identity)
        );
    }

    #[test]
    fn prune_preserves_a_transaction_directory_without_a_journal() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let store = AssetStore::lock(
            &root.join("state"),
            std::slice::from_ref(&root),
            Duration::from_secs(2),
        )
        .unwrap();
        let asset = root.join("owned/file");
        store
            .apply(vec![
                Change::new(asset, Some(b"committed".to_vec())).unwrap(),
            ])
            .unwrap();
        let orphan = root.join("state/transactions/tx-crashed-before-journal");
        fs::create_dir_all(&orphan).unwrap();
        fs::write(orphan.join("0.before"), b"partial backup").unwrap();
        store.prune_empty_project_directories(&root).unwrap();
        assert!(
            orphan.is_dir(),
            "a transaction without a journal never changed the project and must be retained"
        );
    }

    #[test]
    fn prune_still_rejects_a_corrupt_journal() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let store = AssetStore::lock(
            &root.join("state"),
            std::slice::from_ref(&root),
            Duration::from_secs(2),
        )
        .unwrap();
        let corrupt = root.join("state/transactions/tx-corrupt");
        fs::create_dir_all(&corrupt).unwrap();
        fs::write(corrupt.join("journal.json"), b"{not a journal").unwrap();
        assert!(
            store.prune_empty_project_directories(&root).is_err(),
            "a present but corrupt journal is still an error"
        );
    }

    #[test]
    fn active_directory_proofs_preserve_replacements_and_identityless_proofs() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let store = AssetStore::lock(
            &root.join("state"),
            std::slice::from_ref(&root),
            Duration::from_secs(2),
        )
        .unwrap();
        let parent = root.join("owned");
        let asset = parent.join("file");
        let applied = store
            .apply(vec![Change::new(asset, Some(b"first".to_vec())).unwrap()])
            .unwrap();
        fs::rename(&parent, root.join("retained-original")).unwrap();
        fs::create_dir(&parent).unwrap();
        store.prune_empty_project_directories(&root).unwrap();
        assert!(
            parent.is_dir(),
            "a replacement during the install lifecycle belongs to its creator"
        );
        let (directory, mut journal) = store.rollback_journal(&applied.transaction).unwrap();
        for proof in &mut journal.created_directories {
            proof.identity = None;
        }
        store.save_journal(&directory, &journal).unwrap();
        store.prune_empty_project_directories(&root).unwrap();
        assert!(
            parent.is_dir(),
            "old v3 proofs lacking identity cannot authorize cleanup"
        );
    }

    #[test]
    fn version_two_journals_remain_recoverable_without_directory_claims() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let store = AssetStore::lock(
            &root.join("state"),
            std::slice::from_ref(&root),
            Duration::from_secs(2),
        )
        .unwrap();
        let asset = root.join("owned/nested/file");
        let id = store
            .apply(vec![
                Change::new(asset.clone(), Some(b"owned".to_vec())).unwrap(),
            ])
            .unwrap()
            .transaction;
        let journal_path = root
            .join("state/transactions")
            .join(&id)
            .join("journal.json");
        let mut journal: serde_json::Value =
            serde_json::from_slice(&fs::read(&journal_path).unwrap()).unwrap();
        assert_eq!(journal["version"], 3);
        journal["version"] = 2.into();
        journal
            .as_object_mut()
            .unwrap()
            .remove("created_directories");
        fs::write(&journal_path, serde_json::to_vec(&journal).unwrap()).unwrap();
        store.rollback(&id).unwrap();
        assert!(!asset.exists());
        assert!(
            root.join("owned/nested").exists(),
            "v2 has no evidence permitting directory cleanup"
        );
    }

    #[cfg(windows)]
    #[test]
    fn ordinary_receipt_lookup_finds_the_canonical_rollback_preimage() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let store = AssetStore::lock(
            &root.join("state"),
            std::slice::from_ref(&root),
            Duration::from_secs(2),
        )
        .unwrap();
        let receipt = root.join("ownership.json");
        let ordinary = PathBuf::from(receipt.to_str().unwrap().strip_prefix(r"\\?\").unwrap());
        let id = store
            .apply(vec![
                Change::new(receipt.clone(), Some(b"current guard demand".to_vec())).unwrap(),
            ])
            .unwrap()
            .transaction;
        assert_eq!(store.rollback_content(&id, &ordinary).unwrap(), Some(None));
        std::fs::remove_file(&receipt).unwrap();
        assert_eq!(store.rollback_content(&id, &ordinary).unwrap(), Some(None));
    }

    #[test]
    fn completed_rollback_has_no_remaining_paths_or_preimages() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let store = AssetStore::lock(
            &root.join("state"),
            std::slice::from_ref(&root),
            Duration::from_secs(2),
        )
        .unwrap();
        let path = root.join("asset");
        let id = store
            .apply(vec![
                Change::new(path.clone(), Some(b"owned".to_vec())).unwrap(),
            ])
            .unwrap()
            .transaction;
        store.rollback(&id).unwrap();
        std::fs::write(&path, b"owned").unwrap();
        assert!(store.rollback_paths(&id).unwrap().is_empty());
        assert!(store.rollback_content(&id, &path).unwrap().is_none());
        assert_eq!(std::fs::read(&path).unwrap(), b"owned");
    }
}

#[cfg(test)]
mod safe_path_diagnostic_tests {
    use super::*;

    #[test]
    fn rebase_path_follows_components_not_string_prefixes() {
        let recorded = Path::new("/srv/a");
        let current = Path::new("/home/b");
        assert_eq!(
            rebase_path(Path::new("/srv/a/.git/x"), recorded, current),
            Some(PathBuf::from("/home/b/.git/x"))
        );
        assert_eq!(
            rebase_path(Path::new("/srv/a"), recorded, current),
            Some(PathBuf::from("/home/b"))
        );
        assert_eq!(rebase_path(Path::new("/srv/ab/x"), recorded, current), None);
        assert_eq!(rebase_path(Path::new("/other/x"), recorded, current), None);
    }

    #[cfg(unix)]
    #[test]
    fn only_a_gained_execute_bit_is_a_claimable_permission_difference() {
        let record = |mode: u32| PermissionRecord {
            readonly: Some(mode & 0o222 == 0),
            unix_mode: Some(mode),
        };
        // 0644 -> 0755 and 0600 -> 0700 differ by execute bits alone.
        assert!(record(0o644).gains_execute_only(&record(0o755)));
        assert!(record(0o600).gains_execute_only(&record(0o700)));
        assert!(record(0o644).gains_execute_only(&record(0o744)));
        // A group- or other-only execute bit leaves the hook unrunnable for its
        // owner, so it is not a claimable gain.
        assert!(!record(0o644).gains_execute_only(&record(0o654)));
        assert!(!record(0o644).gains_execute_only(&record(0o645)));
        // Nothing changed, a lost or kept execute bit, or any other bit.
        assert!(!record(0o644).gains_execute_only(&record(0o644)));
        assert!(!record(0o755).gains_execute_only(&record(0o644)));
        assert!(!record(0o755).gains_execute_only(&record(0o775)));
        assert!(!record(0o644).gains_execute_only(&record(0o775)));
        assert!(!record(0o644).gains_execute_only(&record(0o757)));
        assert!(!record(0o444).gains_execute_only(&record(0o755)));
        assert!(!record(0o644).gains_execute_only(&record(0o4755)));
        assert!(!record(0o644).gains_execute_only(&record(0o1755)));
        let unknown = PermissionRecord {
            readonly: Some(false),
            unix_mode: None,
        };
        assert!(!unknown.gains_execute_only(&record(0o755)));
        assert!(!record(0o644).gains_execute_only(&unknown));
    }

    #[test]
    fn rejected_relative_and_traversal_paths_are_named() {
        for rejected in [".specgit.yaml", "/tmp/project/../escape"] {
            let diagnostic = safe_path(Path::new(rejected)).unwrap_err();
            assert_eq!(diagnostic.code, Code::UnsafePath);
            assert!(diagnostic.message.contains(rejected), "{diagnostic:?}");
        }
    }
}
