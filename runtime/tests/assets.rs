use specgit::{
    assets::{AssetStore, Change, MaintenancePlan, Snapshot},
    diagnostic::{Code, Diagnostic},
};
use std::{fs, path::PathBuf, time::Duration};
fn fixture() -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    (temp, root)
}
fn store(root: &std::path::Path) -> AssetStore {
    AssetStore::lock(
        &root.join("state"),
        &[root.into()],
        Duration::from_millis(100),
    )
    .unwrap()
}

#[test]
fn two_plans_rebase_only_the_first_confirmed_write_to_a_shared_file() {
    let (_temp, root) = fixture();
    let guidance = root.join("AGENTS.md");
    fs::write(&guidance, b"init-old\nsetup-old\n").unwrap();
    let make = |name: &str, content: &[u8]| {
        MaintenancePlan::new(
            root.join(name),
            vec![root.clone()],
            vec![Change::new(guidance.clone(), Some(content.to_vec())).unwrap()],
            vec![],
        )
    };
    let first = make("init-store", b"init-new\nsetup-old\n");
    let stale_second = make("setup-store", b"init-old\nsetup-new\n");
    let baseline = stale_second.read_set();
    first.apply().unwrap();
    let writes = first.write_set().unwrap();
    let mut fresh_second = make("setup-store", b"init-new\nsetup-new\n");
    fresh_second.validate_rebase(&baseline, &[writes]).unwrap();
    fresh_second.apply().unwrap();
    assert_eq!(fs::read(&guidance).unwrap(), b"init-new\nsetup-new\n");

    fs::write(&guidance, b"init-old\nsetup-old\n").unwrap();
    let first = make("init-store", b"init-new\nsetup-old\n");
    let second = make("setup-store", b"init-old\nsetup-new\n");
    let baseline = second.read_set();
    first.apply().unwrap();
    let writes = first.write_set().unwrap();
    fs::write(&guidance, b"foreign edit\n").unwrap();
    let mut fresh_second = make("setup-store", b"foreign edit\nsetup-new\n");
    assert_eq!(
        fresh_second
            .validate_rebase(&baseline, &[writes])
            .unwrap_err()
            .code,
        Code::ConcurrentEdit
    );
    assert_eq!(fs::read(&guidance).unwrap(), b"foreign edit\n");
}

#[test]
fn rebase_rejects_unconfirmed_output_and_expanded_write_scope() {
    let (_temp, root) = fixture();
    let shared = root.join("AGENTS.md");
    let foreign = root.join("foreign.md");
    fs::write(&shared, b"old").unwrap();
    let first = MaintenancePlan::new(
        root.join("first-store"),
        vec![root.clone()],
        vec![Change::new(shared.clone(), Some(b"new".to_vec())).unwrap()],
        vec![],
    );
    first.apply().unwrap();
    fs::write(&shared, b"foreign").unwrap();
    assert_eq!(first.write_set().err().unwrap().code, Code::ConcurrentEdit);

    let original = MaintenancePlan::new(
        root.join("second-store"),
        vec![root.clone()],
        vec![Change::new(shared.clone(), Some(b"expected".to_vec())).unwrap()],
        vec![],
    );
    let baseline = original.read_set();
    let mut expanded = MaintenancePlan::new(
        root.join("second-store"),
        vec![root.clone()],
        vec![Change::new(foreign.clone(), Some(b"new file".to_vec())).unwrap()],
        vec![],
    );
    assert_eq!(
        expanded.validate_rebase(&baseline, &[]).unwrap_err().code,
        Code::ConcurrentEdit
    );
    assert!(!foreign.exists());
}
#[test]
fn transactions_restore_exact_bytes_and_remove_only_the_created_files() {
    let (_temp, root) = fixture();
    let existing = root.join("user settings.json");
    let created = root.join("assets/中文.txt");
    let foreign = root.join("foreign.txt");
    fs::write(&existing, b"{\n  \"unknown\": true\n}\n").unwrap();
    fs::write(&foreign, b"leave me").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&existing, fs::Permissions::from_mode(0o640)).unwrap();
    }
    let old = Snapshot::read(&existing).unwrap();
    let locked = store(&root);
    let result = locked
        .apply(vec![
            Change::new(existing.clone(), Some(b"new bytes".to_vec())).unwrap(),
            Change::new(created.clone(), Some(b"new asset".to_vec())).unwrap(),
        ])
        .unwrap();
    assert_eq!(result.changes, 2);
    assert_eq!(fs::read(&existing).unwrap(), b"new bytes");
    locked.rollback(&result.transaction).unwrap();
    assert_eq!(fs::read(&existing).unwrap(), old.bytes.unwrap());
    assert!(!created.exists());
    assert_eq!(fs::read(&foreign).unwrap(), b"leave me");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&existing).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }
}
#[test]
fn stale_plan_and_mid_commit_user_edit_are_preserved() {
    let (_temp, root) = fixture();
    let a = root.join("a");
    let b = root.join("b");
    fs::write(&a, b"a0").unwrap();
    fs::write(&b, b"b0").unwrap();
    let locked = store(&root);
    let stale = Change::new(a.clone(), Some(b"a1".to_vec())).unwrap();
    fs::write(&a, b"user-a").unwrap();
    assert_eq!(
        locked.apply(vec![stale]).unwrap_err().code,
        Code::ConcurrentEdit
    );
    assert_eq!(fs::read(&a).unwrap(), b"user-a");
    let changes = vec![
        Change::new(a.clone(), Some(b"a1".to_vec())).unwrap(),
        Change::new(b.clone(), Some(b"b1".to_vec())).unwrap(),
    ];
    let result = locked.apply_checked(changes, |i| {
        if i == 1 {
            fs::write(&b, b"user-b").unwrap();
        }
        Ok(())
    });
    assert_eq!(result.unwrap_err().code, Code::ConcurrentEdit);
    assert_eq!(fs::read(&a).unwrap(), b"user-a");
    assert_eq!(fs::read(&b).unwrap(), b"user-b");
}
#[test]
fn partial_failure_rolls_back_and_later_edit_blocks_manual_rollback() {
    let (_temp, root) = fixture();
    let a = root.join("a");
    let b = root.join("b");
    fs::write(&a, b"a0").unwrap();
    let locked = store(&root);
    let changes = vec![
        Change::new(a.clone(), Some(b"a1".to_vec())).unwrap(),
        Change::new(b.clone(), Some(b"b1".to_vec())).unwrap(),
    ];
    assert!(
        locked
            .apply_checked(changes, |i| if i == 1 {
                Err(Diagnostic::input("fixture disk failure"))
            } else {
                Ok(())
            })
            .is_err()
    );
    assert_eq!(fs::read(&a).unwrap(), b"a0");
    assert!(!b.exists());
    let result = locked
        .apply(vec![Change::new(a.clone(), Some(b"a1".to_vec())).unwrap()])
        .unwrap();
    fs::write(&a, b"user edit").unwrap();
    assert_eq!(
        locked.rollback(&result.transaction).unwrap_err().code,
        Code::RollbackConflict
    );
    assert_eq!(fs::read(&a).unwrap(), b"user edit");
}
#[test]
fn lock_is_bounded_and_released_by_the_owner() {
    let (_temp, root) = fixture();
    let first = store(&root);
    let second = AssetStore::lock(
        &root.join("state"),
        std::slice::from_ref(&root),
        Duration::from_millis(50),
    );
    assert!(
        matches!(&second,Err(d) if d.code==Code::LockBusy),
        "unexpected lock diagnostic: {:?}",
        second.err()
    );
    drop(first);
    assert!(AssetStore::lock(&root.join("state"), &[root], Duration::from_millis(50)).is_ok());
}
#[test]
fn symlink_ancestors_and_outside_roots_are_rejected_before_writes() {
    let (_temp, root) = fixture();
    let outside = tempfile::tempdir().unwrap();
    let link = root.join("link");
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.path(), &link).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_dir(outside.path(), &link).unwrap();
    let rejected = Change::new(link.join("owned"), Some(vec![1])).unwrap_err();
    assert_eq!(rejected.code, Code::UnsafePath);
    assert!(
        rejected.message.contains(&format!("{:?}", link)),
        "{rejected:?}"
    );
    let locked = store(&root);
    let target = outside.path().canonicalize().unwrap().join("unowned");
    assert_eq!(
        locked
            .apply(vec![Change::new(target.clone(), Some(vec![1])).unwrap()])
            .unwrap_err()
            .code,
        Code::UnsafePath
    );
    assert!(!target.exists());
}

#[cfg(feature = "test-fixtures")]
#[test]
fn another_process_recovers_a_crashed_transaction_from_durable_preimages() {
    let (_temp, root) = fixture();
    fs::write(root.join("a"), b"a0").unwrap();
    fs::write(root.join("b"), b"b0").unwrap();
    let result = std::process::Command::new(env!("CARGO_BIN_EXE_specgit-process-fixture"))
        .args(["asset-crash", root.to_str().unwrap()])
        .status()
        .unwrap();
    assert_eq!(result.code(), Some(99));
    assert_eq!(fs::read(root.join("a")).unwrap(), b"a1");
    assert_eq!(fs::read(root.join("b")).unwrap(), b"b0");
    let locked = store(&root);
    let pending = locked.pending_transactions().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(
        locked
            .apply(vec![
                Change::new(root.join("a"), Some(b"overwrite".to_vec())).unwrap()
            ])
            .unwrap_err()
            .code,
        Code::RollbackConflict
    );
    locked.rollback(&pending[0]).unwrap();
    assert_eq!(fs::read(root.join("a")).unwrap(), b"a0");
    assert_eq!(fs::read(root.join("b")).unwrap(), b"b0");
    assert!(locked.pending_transactions().unwrap().is_empty());
}

#[test]
fn foreign_lock_content_is_preserved_and_rejected_after_acquisition() {
    let (_temp, root) = fixture();
    let state = root.join("state");
    std::fs::create_dir_all(&state).unwrap();
    let path = state.join(".specgit-lock");
    std::fs::write(&path, b"user-owned content").unwrap();
    let result = AssetStore::lock(
        &state,
        std::slice::from_ref(&root),
        Duration::from_millis(50),
    );
    assert!(matches!(result, Err(d) if d.code==Code::OwnershipConflict));
    assert_eq!(std::fs::read(path).unwrap(), b"user-owned content");
}

#[test]
fn empty_lock_left_by_a_creator_is_initialized_after_acquisition() {
    let (_temp, root) = fixture();
    let state = root.join("state");
    std::fs::create_dir_all(&state).unwrap();
    let path = state.join(".specgit-lock");
    // A creator that has not written the marker yet still holds the OS lock.
    let creator = std::fs::File::create_new(&path).unwrap();
    creator.lock().unwrap();
    let waiter = {
        let (state, root) = (state.clone(), root.clone());
        std::thread::spawn(move || {
            AssetStore::lock(&state, std::slice::from_ref(&root), Duration::from_secs(2)).map(drop)
        })
    };
    std::thread::sleep(Duration::from_millis(50));
    drop(creator);
    waiter.join().unwrap().unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"specgit-owned-assets-v2\n");
    drop(store(&root));
    assert_eq!(std::fs::read(path).unwrap(), b"specgit-owned-assets-v2\n");
}

#[cfg(unix)]
#[test]
fn rollback_preserves_later_chmod_and_restores_permission_only_transactions() {
    use std::os::unix::fs::PermissionsExt;
    let (_temp, root) = fixture();
    let path = root.join("settings");
    std::fs::write(&path, b"before").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let store = store(&root);
    let applied = store
        .apply(vec![
            Change::new(path.clone(), Some(b"after".to_vec())).unwrap(),
        ])
        .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(
        store.rollback(&applied.transaction).unwrap_err().code,
        Code::RollbackConflict
    );
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"after");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    store.rollback(&applied.transaction).unwrap();
    let mut change = Change::new(path.clone(), Some(b"before".to_vec())).unwrap();
    change.permissions = Some(std::fs::Permissions::from_mode(0o600));
    let applied = store.apply(vec![change]).unwrap();
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    store.rollback(&applied.transaction).unwrap();
    assert_eq!(
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
        0o644
    );
}

#[cfg(windows)]
fn windows_atomic_blocker(path: &std::path::Path) -> std::fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    // Allow concurrent readers/writers but deliberately withhold delete sharing.
    fs::OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(0x1 | 0x2)
        .open(path)
        .unwrap()
}

#[cfg(windows)]
#[test]
fn windows_atomic_replace_waits_for_a_released_destination_handle() {
    let (_temp, root) = fixture();
    let path = root.join("checkpoint.json");
    fs::write(&path, b"before").unwrap();
    let locked = store(&root);
    let change = Change::new(path.clone(), Some(b"after".to_vec())).unwrap();
    let blocker = windows_atomic_blocker(&path);
    let (send, receive) = std::sync::mpsc::channel();
    let release = std::thread::spawn(move || {
        receive.recv().unwrap();
        std::thread::sleep(Duration::from_millis(200));
        drop(blocker);
    });
    let result = locked.apply_checked(vec![change], |_| {
        send.send(()).unwrap();
        Ok(())
    });
    release.join().unwrap();
    result.unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"after");
}

#[cfg(windows)]
#[test]
fn windows_atomic_replace_preserves_a_permanently_blocked_destination() {
    let (_temp, root) = fixture();
    let path = root.join("checkpoint.json");
    fs::write(&path, b"before").unwrap();
    let locked = store(&root);
    let change = Change::new(path.clone(), Some(b"after".to_vec())).unwrap();
    let blocker = windows_atomic_blocker(&path);
    let started = std::time::Instant::now();
    let result = locked.apply(vec![change]);
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(result.unwrap_err().code, Code::IoFailed);
    assert_eq!(fs::read(&path).unwrap(), b"before");
    drop(blocker);
}

#[cfg(windows)]
#[test]
fn windows_atomic_replace_preserves_an_edit_during_the_sharing_conflict() {
    use std::io::{Seek, SeekFrom, Write};
    let (_temp, root) = fixture();
    let path = root.join("checkpoint.json");
    fs::write(&path, b"before").unwrap();
    let locked = store(&root);
    let change = Change::new(path.clone(), Some(b"after".to_vec())).unwrap();
    let mut blocker = windows_atomic_blocker(&path);
    let (send, receive) = std::sync::mpsc::channel();
    let (edited, edited_receive) = std::sync::mpsc::channel();
    let edit = std::thread::spawn(move || {
        receive.recv().unwrap();
        blocker.seek(SeekFrom::Start(0)).unwrap();
        blocker.write_all(b"user edit").unwrap();
        blocker.set_len(9).unwrap();
        blocker.sync_all().unwrap();
        drop(blocker);
        edited.send(()).unwrap();
    });
    let result = locked.apply_checked(vec![change], |_| {
        send.send(()).unwrap();
        edited_receive.recv().unwrap();
        Ok(())
    });
    edit.join().unwrap();
    assert_eq!(result.unwrap_err().code, Code::ConcurrentEdit);
    assert_eq!(fs::read(&path).unwrap(), b"user edit");
}

#[cfg(windows)]
#[test]
fn windows_atomic_replace_preserves_a_permission_edit_during_the_conflict() {
    let (_temp, root) = fixture();
    let path = root.join("checkpoint.json");
    fs::write(&path, b"before").unwrap();
    let original = fs::metadata(&path).unwrap().permissions();
    let locked = store(&root);
    let change = Change::new(path.clone(), Some(b"after".to_vec())).unwrap();
    let blocker = windows_atomic_blocker(&path);
    let edited_path = path.clone();
    let mut readonly = original.clone();
    readonly.set_readonly(true);
    let (send, receive) = std::sync::mpsc::channel();
    let (edited, edited_receive) = std::sync::mpsc::channel();
    let edit = std::thread::spawn(move || {
        receive.recv().unwrap();
        fs::set_permissions(&edited_path, readonly).unwrap();
        drop(blocker);
        edited.send(()).unwrap();
    });
    let result = locked.apply_checked(vec![change], |_| {
        send.send(()).unwrap();
        edited_receive.recv().unwrap();
        Ok(())
    });
    edit.join().unwrap();
    let kept_readonly = fs::metadata(&path).unwrap().permissions().readonly();
    let kept_bytes = fs::read(&path).unwrap();
    fs::set_permissions(&path, original).unwrap();
    assert_eq!(result.unwrap_err().code, Code::ConcurrentEdit);
    assert!(kept_readonly);
    assert_eq!(kept_bytes, b"before");
}

#[test]
fn persisted_sha256_format_matches_known_vectors() {
    for (input, expected) in [
        (
            &b""[..],
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855",
        ),
        (
            &b"abc"[..],
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        ),
    ] {
        assert_eq!(specgit::assets::hash(input), expected);
    }
}

#[cfg(feature = "test-fixtures")]
#[test]
fn atomic_expected_conflict_child() {
    let Some(root) = std::env::var_os("SPECGIT_TEST_ATOMIC_ROOT") else {
        return;
    };
    let root = PathBuf::from(root);
    let change = Change::new(root.join("checkpoint.json"), Some(b"after".to_vec())).unwrap();
    assert_eq!(
        store(&root).apply(vec![change]).unwrap_err().code,
        Code::ConcurrentEdit
    );
}

#[cfg(feature = "test-fixtures")]
fn edit_at_atomic_barrier(point: &str, readonly_edit: bool, sharing_blocked: bool) {
    use std::{
        process::{Command, Stdio},
        time::Instant,
    };
    let (_temp, root) = fixture();
    let path = root.join("checkpoint.json");
    fs::write(&path, b"before").unwrap();
    let original = fs::metadata(&path).unwrap().permissions();
    let pause = root.join("pause");
    fs::create_dir(&pause).unwrap();
    #[cfg(windows)]
    let blocker = sharing_blocked.then(|| windows_atomic_blocker(&path));
    #[cfg(not(windows))]
    assert!(!sharing_blocked);
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "atomic_expected_conflict_child", "--nocapture"])
        .env("SPECGIT_TEST_ATOMIC_ROOT", &root)
        .env("SPECGIT_FIXTURE_ASSET_PAUSE", point)
        .env("SPECGIT_FIXTURE_ASSET_PAUSE_DIR", &pause)
        .env("SPECGIT_FIXTURE_ASSET_PAUSE_TARGET", &path)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !pause.join("ready").exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    if !pause.join("ready").exists() {
        let _ = child.kill();
        let output = child.wait_with_output().unwrap();
        panic!("writer did not reach {point}: {output:?}");
    }
    if readonly_edit {
        let mut permissions = original.clone();
        permissions.set_readonly(true);
        fs::set_permissions(&path, permissions).unwrap();
    } else {
        fs::write(&path, b"user edit").unwrap();
    }
    #[cfg(windows)]
    drop(blocker);
    fs::write(pause.join("go"), b"go").unwrap();
    let output = child.wait_with_output().unwrap();
    let kept_readonly = fs::metadata(&path).unwrap().permissions().readonly();
    let kept_bytes = fs::read(&path).unwrap();
    fs::set_permissions(&path, original).unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        kept_bytes,
        if readonly_edit {
            &b"before"[..]
        } else {
            &b"user edit"[..]
        }
    );
    if readonly_edit {
        assert!(kept_readonly);
    }
}

#[cfg(feature = "test-fixtures")]
#[test]
fn atomic_replace_preserves_edits_after_validation_before_staging() {
    for readonly in [false, true] {
        edit_at_atomic_barrier("before-atomic-write", readonly, false);
    }
}

#[cfg(all(windows, feature = "test-fixtures"))]
#[test]
fn windows_atomic_replace_preserves_edits_after_a_confirmed_sharing_failure() {
    for readonly in [false, true] {
        edit_at_atomic_barrier("atomic-replace-blocked", readonly, true);
    }
}
#[cfg(unix)]
#[test]
fn asset_lock_rejects_symlink_without_touching_target() {
    use std::{fs, os::unix::fs::symlink, time::Duration};
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let foreign = root.join("foreign");
    fs::write(&foreign, b"foreign").unwrap();
    symlink(&foreign, root.join(".specgit-lock")).unwrap();
    assert!(specgit::assets::AssetStore::lock(&root, &[], Duration::from_secs(1)).is_err());
    assert_eq!(fs::read(foreign).unwrap(), b"foreign");
}

#[test]
fn a_fingerprint_judges_content_and_permissions_without_holding_the_bytes() {
    use specgit::assets::{Fingerprint, Recheck};
    let (_temp, root) = fixture();
    let path = root.join("backup.json");
    fs::write(&path, vec![b'a'; 1 << 20]).unwrap();
    let mut fingerprint = Fingerprint::of(&Snapshot::read(&path).unwrap()).unwrap();
    assert_eq!(fingerprint.size(), 1 << 20);
    assert_eq!(
        fingerprint.sha256(),
        specgit::assets::hash(&vec![b'a'; 1 << 20])
    );
    for recheck in [Recheck::Cheap, Recheck::Content] {
        assert!(fingerprint.unchanged(&path, recheck).unwrap());
    }

    // Rewriting the same bytes, or touching the file, is not a change.
    fs::write(&path, vec![b'a'; 1 << 20]).unwrap();
    for recheck in [Recheck::Cheap, Recheck::Content] {
        assert!(
            fingerprint.unchanged(&path, recheck).unwrap(),
            "{recheck:?}"
        );
    }

    // The same length with one byte changed, a different length, a replacement
    // file with other bytes, and a missing file are all changes.
    let mut edited = vec![b'a'; 1 << 20];
    edited[1 << 19] = b'b';
    fs::write(&path, &edited).unwrap();
    for recheck in [Recheck::Cheap, Recheck::Content] {
        assert!(
            !fingerprint.unchanged(&path, recheck).unwrap(),
            "{recheck:?}"
        );
    }
    fs::write(&path, vec![b'a'; (1 << 20) + 1]).unwrap();
    assert!(!fingerprint.unchanged(&path, Recheck::Cheap).unwrap());
    let swap = root.join("swap.json");
    fs::write(&swap, &edited).unwrap();
    fs::rename(&swap, &path).unwrap();
    assert!(!fingerprint.unchanged(&path, Recheck::Cheap).unwrap());
    fs::remove_file(&path).unwrap();
    for recheck in [Recheck::Cheap, Recheck::Content] {
        assert!(
            !fingerprint.unchanged(&path, recheck).unwrap(),
            "{recheck:?}"
        );
    }
    // A directory in its place is not a regular file.
    fs::create_dir(&path).unwrap();
    assert!(fingerprint.unchanged(&path, Recheck::Content).is_err());

    // A file edited after its snapshot was read and before it was fingerprinted
    // is a change even for the first cheap check: no stamp is trusted until a
    // content pass has matched the fingerprinted bytes.
    let raced = root.join("raced.json");
    fs::write(&raced, vec![b'a'; 4096]).unwrap();
    let snapshot = Snapshot::read(&raced).unwrap();
    fs::write(&raced, vec![b'b'; 4096]).unwrap();
    let mut fingerprint = Fingerprint::of(&snapshot).unwrap();
    assert!(!fingerprint.unchanged(&raced, Recheck::Cheap).unwrap());
    assert!(!fingerprint.unchanged(&raced, Recheck::Cheap).unwrap());
}
