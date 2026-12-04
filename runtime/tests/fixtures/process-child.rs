#[path = "../support/snapshot.rs"]
mod snapshot;
use std::{
    io::{Read, Write},
    time::Duration,
};
const CLOSING_QUERY: &str = include_str!("closing-issues.graphql");
const REVIEW_QUERY: &str = include_str!("review-threads.graphql");
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if let Some(directory) = std::env::var_os("SPECGIT_FIXTURE_UPDATE_DIR") {
        let role = std::env::current_exe()
            .unwrap()
            .file_stem()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        if matches!(role.as_str(), "gh" | "cosign" | "specgit") {
            update_release(&role, &args, std::path::Path::new(&directory));
            return;
        }
    }
    if let Some(real_git) = std::env::var_os("SPECGIT_FIXTURE_FORWARD_GIT")
        && std::env::current_exe()
            .unwrap()
            .file_stem()
            .is_some_and(|n| n == "git")
    {
        let status = std::process::Command::new(real_git)
            .args(&args)
            .status()
            .unwrap();
        std::process::exit(status.code().unwrap_or(1));
    }
    #[cfg(windows)]
    if args.first().map(String::as_str) == Some("console-interrupt") {
        console_interrupt(&args[1..]);
        return;
    }
    if let Some(real_git) = std::env::var_os("SPECGIT_FIXTURE_REAL_GIT")
        && std::env::current_exe()
            .unwrap()
            .file_stem()
            .is_some_and(|n| n == "git")
    {
        let path = std::path::PathBuf::from(std::env::var_os("SPECGIT_FIXTURE_API_FILE").unwrap());
        let lock = snapshot::Lock::acquire(&path);
        let mut state = snapshot::read(&path);
        if args.first().is_some_and(|a| a == "rev-parse")
            && args.iter().any(|a| a == "--show-toplevel")
            && state["observation_discovery_failed"] == true
        {
            state["hanging_git_pid"] = serde_json::json!(std::process::id());
            pause(&path, &lock, &mut state, || {
                std::thread::sleep(Duration::from_secs(120))
            });
        }
        if args.first().is_some_and(|a| a == "rev-parse")
            && args.iter().any(|a| a == "--show-toplevel")
            && state["initial_git_complete"] == true
        {
            // End observation at its first discovery read. The next local read
            // is the final revalidation whose real child must hit the deadline.
            // This avoids spending that fault budget on unrelated API discovery.
            state["observation_discovery_failed"] = serde_json::json!(true);
            snapshot::write(&path, &state);
            eprintln!("fatal: synthetic observation discovery failure");
            std::process::exit(128);
        }
        // This proxy is used by the final-revalidation deadline test only. Its
        // Git snapshot is immutable. Warm each real query during initial local
        // discovery, before the observer clock starts, then replay those bytes
        // so the one-second fault budget reaches the hanging final query.
        let key = serde_json::to_string(&args).unwrap();
        if let Some(cached) = state["git_proxy_cache"].get(&key).cloned() {
            state["git_proxy_hits"] =
                serde_json::json!(state["git_proxy_hits"].as_u64().unwrap_or(0) + 1);
            snapshot::write(&path, &state);
            drop(lock);
            if state["initial_git_complete"] == true {
                std::thread::sleep(Duration::from_millis(150));
            }
            let stdout: Vec<u8> = serde_json::from_value(cached["stdout"].clone()).unwrap();
            let stderr: Vec<u8> = serde_json::from_value(cached["stderr"].clone()).unwrap();
            std::io::stdout().write_all(&stdout).unwrap();
            std::io::stderr().write_all(&stderr).unwrap();
            std::process::exit(cached["code"].as_i64().unwrap() as i32);
        }
        let delay = state["git_proxy_delay_ms"].as_u64();
        let output = pause(&path, &lock, &mut state, || {
            if let Some(delay) = delay {
                std::thread::sleep(Duration::from_millis(delay));
            }
            std::process::Command::new(real_git)
                .args(&args)
                .output()
                .unwrap()
        });
        if !state["git_proxy_cache"].is_object() {
            state["git_proxy_cache"] = serde_json::json!({});
        }
        let code = output.status.code().unwrap_or(1);
        state["git_proxy_cache"][key] = serde_json::json!({
            "stdout": &output.stdout,
            "stderr": &output.stderr,
            "code": code,
        });
        if args.first().is_some_and(|a| a == "status")
            || args.first().is_some_and(|a| a == "--no-optional-locks")
                && args.get(1).is_some_and(|a| a == "status")
        {
            state["initial_git_complete"] = serde_json::json!(true);
        }
        snapshot::write(&path, &state);
        std::io::stdout().write_all(&output.stdout).unwrap();
        std::io::stderr().write_all(&output.stderr).unwrap();
        std::process::exit(code);
    }
    if let Some(path) = std::env::var_os("SPECGIT_FIXTURE_API_FILE") {
        native_api(&args, &std::path::PathBuf::from(path));
        return;
    }

    if std::env::var_os("SPECGIT_FIXTURE_PROBE_MODE").is_some()
        && args.first().map(String::as_str) == Some("api")
        && args
            .iter()
            .any(|arg| matches!(arg.as_str(), "--help" | "-h"))
    {
        println!("fixture command help");
        return;
    }
    if std::env::var_os("SPECGIT_FIXTURE_PROBE_MODE").is_some()
        && args.first().map(String::as_str) != Some("api")
    {
        println!("fixture command help");
        return;
    }
    if std::env::var_os("SPECGIT_FIXTURE_GIT_TIMEOUT").is_some() {
        if args.first().map(String::as_str) == Some("rev-parse")
            && args.iter().any(|a| a == "--show-toplevel")
        {
            if let Some(path) = std::env::var_os("SPECGIT_FIXTURE_READY_PID") {
                snapshot::write(path, &serde_json::json!(std::process::id()));
            }
            std::thread::sleep(Duration::from_secs(120));
        }
        println!("fixture command help");
        return;
    }
    match args.first().map(String::as_str).unwrap_or("") {
        "asset-crash" => {
            use specgit::assets::{AssetStore, Change};
            let root = std::path::PathBuf::from(&args[1]);
            let store = AssetStore::lock(
                &root.join("state"),
                std::slice::from_ref(&root),
                Duration::from_secs(1),
            )
            .unwrap();
            let changes = vec![
                Change::new(root.join("a"), Some(b"a1".to_vec())).unwrap(),
                Change::new(root.join("b"), Some(b"b1".to_vec())).unwrap(),
            ];
            let _ = store.apply_checked(changes, |i| {
                if i == 1 {
                    std::process::exit(99);
                }
                Ok(())
            });
        }
        "resolve-executable" => match specgit::process::resolve_executable(&args[1]) {
            Ok(path) => println!("{}", path.display()),
            Err(_) => std::process::exit(3),
        },
        "echo" => {
            let mut bytes = vec![];
            std::io::stdin().read_to_end(&mut bytes).unwrap();
            std::io::stdout().write_all(&bytes).unwrap();
        }
        "args" => println!("{}", serde_json::to_string(&args[1..]).unwrap()),
        "cwd" => println!("{}", std::env::current_dir().unwrap().display()),
        "flood" => loop {
            if std::io::stdout().write_all(&[b'x'; 8192]).is_err() {
                break;
            }
        },
        "stderr" => loop {
            if std::io::stderr().write_all(&[b'x'; 8192]).is_err() {
                break;
            }
        },
        "hang" => {
            std::thread::sleep(Duration::from_secs(120));
        }
        "exit" => std::process::exit(args[1].parse().unwrap()),
        "spawn" => {
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["heartbeat", &args[1]])
                .spawn()
                .unwrap();
            std::fs::write(format!("{}.pid", args[1]), child.id().to_string()).unwrap();
            // The child inherits pipes and remains active after its parent exits.
            std::process::exit(0);
        }
        "spawn-closed-pipes" => {
            // Redirecting the child's standard streams does not prevent Windows
            // from copying other inheritable handles, including our own pipes.
            #[cfg(windows)]
            prevent_stdio_inheritance();
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["heartbeat", &args[1]])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap();
            std::fs::write(format!("{}.pid", args[1]), child.id().to_string()).unwrap();
            while !std::path::Path::new(&args[1]).exists() {
                std::thread::sleep(Duration::from_millis(2));
            }
            std::process::exit(7);
        }
        "heartbeat" => {
            let mut n = 0;
            loop {
                n += 1;
                std::fs::write(&args[1], n.to_string()).unwrap();
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        "api" => {
            if args.len() != 6
                || args[1] != "--hostname"
                || args[2] != "forge.example"
                || args[3] != "--method"
                || args[4] != "GET"
            {
                std::process::exit(2);
            }

            let mode = std::env::var("SPECGIT_FIXTURE_RESPONSE").unwrap();
            match mode.as_str() {
                "forbidden" => {
                    eprintln!(
                        "HTTP 403 private https://sentinel:secret@example.invalid/?token=secret"
                    );
                    std::process::exit(1);
                }
                "unauth" => {
                    eprintln!("HTTP 401");
                    std::process::exit(1);
                }
                "notfound" => {
                    eprintln!("HTTP 404");
                    std::process::exit(1);
                }
                "rate" => {
                    eprintln!("HTTP 403 rate limit exceeded");
                    std::process::exit(1);
                }
                "network" => {
                    eprintln!("error connecting to host");
                    std::process::exit(1);
                }
                "bad" => print!("{{"),
                _ => print!("{mode}"),
            }
        }
        _ => std::process::exit(2),
    }
}

#[cfg(windows)]
fn prevent_stdio_inheritance() {
    use windows_sys::Win32::{
        Foundation::{HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation},
        System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE},
    };
    for stream in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: this single-threaded fixture only borrows its own valid standard
        // handles. Clearing the inheritance flag neither closes nor transfers them;
        // the nested child explicitly receives null standard streams instead.
        let handle = unsafe { GetStdHandle(stream) };
        assert!(!handle.is_null() && handle != INVALID_HANDLE_VALUE);
        assert_ne!(
            // SAFETY: the validated handle remains borrowed and open; only its
            // inheritance flag changes in this single-threaded child fixture.
            unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) },
            0,
            "{}",
            std::io::Error::last_os_error()
        );
    }
}

#[cfg(windows)]
fn console_interrupt(args: &[String]) {
    use std::{
        process::{Command, Stdio},
        time::Instant,
    };
    use windows_sys::Win32::System::Console::{
        CTRL_C_EVENT, GenerateConsoleCtrlEvent, GetConsoleProcessList, SetConsoleCtrlHandler,
    };
    use windows_sys::Win32::{
        Foundation::{CloseHandle, WAIT_OBJECT_0},
        System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject},
    };
    // A CI shell can inherit the separate ignore-Ctrl+C attribute into this
    // helper. Registering a callback alone does not reset that inherited flag.
    // SAFETY: null/FALSE restores normal event processing in this fixture only.
    assert_ne!(unsafe { SetConsoleCtrlHandler(None, 0) }, 0);
    static RECEIVED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    unsafe extern "system" fn keep_fixture_alive(_event: u32) -> i32 {
        RECEIVED.store(true, std::sync::atomic::Ordering::SeqCst);
        1
    }
    assert_ne!(
        // SAFETY: the static callback has the documented signature. Only this helper's
        // dedicated console receives the later event; the runner has another console.
        unsafe { SetConsoleCtrlHandler(Some(keep_fixture_alive), 1) },
        0
    );
    let mut child = Command::new(&args[0])
        .args(&args[1..])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let ready = std::path::PathBuf::from(std::env::var_os("SPECGIT_FIXTURE_READY_PID").unwrap());
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    if !ready.exists() {
        let _ = child.kill();
        let _ = child.wait();
        panic!("native child did not start");
    }
    let git_pid: u32 = serde_json::from_slice(&std::fs::read(&ready).unwrap()).unwrap();
    // SAFETY: the fixture's own readiness file identifies its live Git process.
    // Retaining this handle makes the post-cancellation check immune to PID reuse.
    let git_handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, git_pid) };
    assert!(!git_handle.is_null());
    let mut attached = [0_u32; 32];
    // SAFETY: the array is writable for the supplied length and this query is local.
    let count = unsafe { GetConsoleProcessList(attached.as_mut_ptr(), attached.len() as u32) };
    assert!(count > 0 && count <= attached.len() as u32);
    assert!(
        attached[..count as usize].contains(&child.id()),
        "entrypoint must share the fixture console"
    );
    // SAFETY: group zero targets only this helper's newly allocated console and
    // its attached Node/native children, never the CI runner's console.
    assert_ne!(unsafe { GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0) }, 0);
    while child.try_wait().unwrap().is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    if child.try_wait().unwrap().is_none() {
        let _ = child.kill();
        let _ = child.wait();
        panic!(
            "console cancellation timed out; helper received event: {}",
            RECEIVED.load(std::sync::atomic::Ordering::SeqCst)
        );
    }
    assert!(RECEIVED.load(std::sync::atomic::Ordering::SeqCst));
    let out = child.wait_with_output().unwrap();
    // SAFETY: the handle remains valid until this single close after the wait.
    let git_stopped = unsafe {
        let status = WaitForSingleObject(git_handle, 1000);
        CloseHandle(git_handle);
        status
    };
    assert_eq!(git_stopped, WAIT_OBJECT_0, "owned Git child must be reaped");
    std::io::stdout().write_all(&out.stdout).unwrap();
    std::io::stderr().write_all(&out.stderr).unwrap();
    std::process::exit(out.status.code().unwrap_or(1));
}

/// Release transport (`gh`), signature verifier (`cosign`) and packaged
/// executable (`specgit`) for `specgit update`, selected by executable name.
/// The fake signature binds the bundle to the exact manifest bytes.
fn binary_version(state: &serde_json::Value) -> String {
    std::env::var("SPECGIT_FIXTURE_BINARY_VERSION")
        .ok()
        .filter(|version| !version.is_empty())
        .or_else(|| state["binary_version"].as_str().map(str::to_owned))
        .expect("fixture binary version")
}

fn update_release(role: &str, args: &[String], directory: &std::path::Path) {
    use sha2::{Digest, Sha256};
    let state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(directory.join("state.json")).unwrap()).unwrap();
    let mut log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(directory.join("calls.log"))
        .unwrap();
    writeln!(log, "{}", serde_json::json!({"role":role,"args":args})).unwrap();
    drop(log);
    let not_found = || -> ! {
        eprintln!("gh: Not Found (HTTP 404)");
        std::process::exit(1)
    };
    match role {
        "gh" => {
            let read = ["api", "--hostname", "github.com", "--method", "GET"];
            let download = [&read[..], &["-H", "Accept: application/octet-stream"]].concat();
            let is_read = args.len() == read.len() + 1 && args[..read.len()] == read;
            let is_download =
                args.len() == download.len() + 1 && args[..download.len()] == download;
            if !is_read && !is_download {
                eprintln!("unknown flag: unexpected gh arguments");
                std::process::exit(2);
            }
            let Some(route) = args
                .last()
                .and_then(|route| route.strip_prefix("repos/LeXwDeX/SpecGit/releases/"))
            else {
                not_found()
            };
            if is_read {
                if let Some(error) = state["metadata_error"].as_str() {
                    eprintln!("{error}");
                    std::process::exit(1);
                }
                if state["metadata_malformed"].as_bool() == Some(true) {
                    print!("{{not-json");
                    return;
                }
                let tag = if route == "latest" {
                    state["latest"].as_str()
                } else {
                    route.strip_prefix("tags/")
                };
                match tag.and_then(|tag| state["releases"].get(tag)) {
                    Some(release) => print!("{release}"),
                    None => not_found(),
                }
                return;
            }
            let Some(id) = route.strip_prefix("assets/") else {
                not_found()
            };
            let mut stdout = std::io::stdout().lock();
            if state["oversize_asset"].as_str() == Some(id) {
                let chunk = vec![0u8; 1024 * 1024];
                for _ in 0..33 {
                    if stdout.write_all(&chunk).is_err() {
                        std::process::exit(1);
                    }
                }
                return;
            }
            match std::fs::read(directory.join("assets").join(id)) {
                Ok(bytes) => stdout.write_all(&bytes).unwrap(),
                Err(_) => not_found(),
            }
        }
        "cosign" => {
            let valid = args.len() == 8
                && args[0] == "verify-blob"
                && args[1] == "--bundle"
                && args[3] == "--certificate-identity"
                && args[4]
                    == "https://github.com/LeXwDeX/SpecGit/.github/workflows/release-prepare.yml@refs/heads/main"
                && args[5] == "--certificate-oidc-issuer"
                && args[6] == "https://token.actions.githubusercontent.com";
            if !valid {
                eprintln!("Error: unexpected cosign arguments");
                std::process::exit(2);
            }
            let blob = std::fs::read(&args[7]).unwrap();
            let digest: String = Sha256::digest(&blob)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            if std::fs::read(&args[2]).unwrap() != format!("fixture-signature:{digest}").as_bytes()
            {
                eprintln!("Error: none of the expected identities matched");
                std::process::exit(1);
            }
            eprintln!("Verified OK");
        }
        _ => {
            if args == ["skill", "--user", "--refresh-only", "--json"] {
                match state["skill_failure"].as_str() {
                    Some("malformed") => {
                        print!("not json");
                        return;
                    }
                    Some("exit") => std::process::exit(1),
                    Some("timeout") => std::thread::sleep(Duration::from_secs(60)),
                    _ => {}
                }
                let report = specgit::skill::run(specgit::skill::Options {
                    user: true,
                    refresh_only: true,
                    ..Default::default()
                });
                let exit = report.exit;
                let mut report = serde_json::to_value(report).unwrap();
                report["version"] = serde_json::json!(binary_version(&state));
                println!("{report}");
                std::process::exit(i32::from(exit));
            }
            if args != ["--human", "--version"] {
                std::process::exit(2);
            }
            println!("specgit {}", binary_version(&state));
        }
    }
}

/// Persists `state`, waits without the fixture lock, then rereads the snapshot.
/// A resumed process thus never rewrites a stale copy over concurrent updates.
fn pause<T>(
    path: &std::path::Path,
    lock: &snapshot::Lock,
    state: &mut serde_json::Value,
    wait: impl FnOnce() -> T,
) -> T {
    snapshot::write(path, state);
    let value = lock.released(wait);
    *state = snapshot::read(path);
    value
}

fn wait_for_gate(gate: &serde_json::Value) -> bool {
    let parked = std::path::Path::new(gate["parked"].as_str().unwrap());
    let release = std::path::Path::new(gate["release"].as_str().unwrap());
    std::fs::write(parked, b"").unwrap();
    // The CLI deadline is shorter; this bound only ends an orphaned gate.
    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while !release.exists() {
        if matches!(parked.try_exists(), Ok(false)) {
            std::process::exit(1);
        }
        if std::time::Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    true
}

fn native_api(args: &[String], path: &std::path::Path) {
    use serde_json::{Value, json};
    // Concurrent CLI processes share one snapshot. Hold its lock from the read
    // through the last write, except while pausing, so no update is lost.
    let lock = snapshot::Lock::acquire(path);
    if args.first().is_some_and(|a| a == "pr" || a == "mr") {
        let mut state: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        if state["request_fixture"].as_bool() == Some(true) {
            let number: u64 = args[2].parse().unwrap();
            state["calls"]
                .as_array_mut()
                .unwrap()
                .push(json!({"method":"NATIVE","argv":args}));
            if args[1] == "merge" {
                let response = state["merge_response"]
                    .as_str()
                    .unwrap_or("merged")
                    .to_owned();
                let gh = args[0] == "pr";
                if !gh {
                    // glab sends squash only when true, and auto-merge only with
                    // a head pipeline. Model its API semantics, not just argv.
                    let squash = match state["project"]["squash_option"].as_str() {
                        Some("never") => false,
                        Some("always") => true,
                        _ => {
                            args.iter().any(|a| a == "--squash=true" || a == "--squash")
                                || state["requests"][0]["squash"] == true
                        }
                    };
                    let auto = args.iter().any(|a| a == "--auto-merge=true")
                        && state["requests"][0]["pipeline"].is_object();
                    state["effective_merge"] = json!({"squash":squash,"auto_merge":auto});
                }
                let r = &mut state["requests"][0];
                let expected_head = args
                    .windows(2)
                    .find(|a| a[0] == "--match-head-commit" || a[0] == "--sha")
                    .map(|a| a[1].as_str())
                    .unwrap();
                assert_eq!(
                    if gh {
                        r["head"]["sha"].as_str().unwrap()
                    } else {
                        r["sha"].as_str().unwrap()
                    },
                    expected_head
                );
                assert!(!args.iter().any(|a| {
                    ["--admin", "--delete-branch", "--remove-source-branch"].contains(&a.as_str())
                }));
                if ["merged", "lost_merged"].contains(&response.as_str()) {
                    r["merged"] = json!(true);
                    r["state"] = json!(if gh { "closed" } else { "merged" });
                } else if ["queued", "lost_queued"].contains(&response.as_str()) {
                    if gh {
                        r["auto_merge"] = json!({"merge_method":"squash","enabled_by":{"id":99}});
                    } else {
                        r["merge_when_pipeline_succeeds"] = json!(true);
                    }
                }
                if state["close_on_merge"] == true
                    && ["merged", "lost_merged"].contains(&response.as_str())
                {
                    for issue in state["issues"].as_array_mut().unwrap() {
                        issue["state"] = json!("closed");
                    }
                }
                snapshot::write(path, &state);
                if response.starts_with("lost_") || response == "denied" {
                    eprintln!("HTTP 403 native operation denied or response lost");
                    std::process::exit(1);
                }
                println!("native success");
                return;
            }
            let r = state["requests"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|r| r["number"] == number)
                .unwrap();
            r["draft"] = json!(false);
            if let Some(title) = r["title"]
                .as_str()
                .and_then(|s| s.strip_prefix("Draft: "))
                .map(String::from)
            {
                r["title"] = json!(title);
            }
            snapshot::write(path, &state);
            println!("ready");
            return;
        }
    }
    if args.first().map(String::as_str) != Some("api") || args.iter().any(|a| a == "--help") {
        println!("fixture help and version");
        return;
    }
    let mut state: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let method = args
        .windows(2)
        .find(|a| a[0] == "--method")
        .map(|a| a[1].as_str())
        .unwrap_or("");
    let endpoint = args.last().unwrap();
    let input = if method != "GET" {
        let mut b = vec![];
        std::io::stdin().read_to_end(&mut b).unwrap();
        serde_json::from_slice::<Value>(&b).unwrap()
    } else {
        Value::Null
    };
    let mut call = json!({"method":method,"endpoint":endpoint,"body":input});
    if state["record_transport"].as_bool() == Some(true) {
        call["hostname"] = json!(
            args.windows(2)
                .find(|pair| pair[0] == "--hostname")
                .map(|pair| pair[1].as_str())
        );
        call["executable"] = json!(
            std::env::current_exe()
                .unwrap()
                .file_stem()
                .unwrap()
                .to_string_lossy()
        );
    }
    state["calls"].as_array_mut().unwrap().push(call);
    if method == "GET" {
        // A test can park the final request read before the production CLI
        // retires its checkpoint. This barrier lives in the fake provider, so
        // installed binaries need no fixture instrumentation.
        let gate = state["request_read_gate"].clone();
        if let (Some(request_id), Some(after_calls)) =
            (gate["request_id"].as_u64(), gate["after_calls"].as_u64())
            && gate["resumed"].is_null()
            && (endpoint.ends_with(&format!("/pulls/{request_id}"))
                || endpoint.ends_with(&format!("/merge_requests/{request_id}")))
            && !endpoint.ends_with("/closes_issues")
        {
            let calls = state["calls"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|call| call["method"] == "GET" && call["endpoint"] == *endpoint)
                .count() as u64;
            if calls == after_calls {
                let released = pause(path, &lock, &mut state, || wait_for_gate(&gate));
                if !released {
                    eprintln!("fixture request-read gate was not released");
                    std::process::exit(1);
                }
                state["request_read_gate"]["resumed"] = json!(calls);
                snapshot::write(path, &state);
            }
        }
    }
    if method == "GET" && (endpoint.starts_with("search/issues?") || endpoint.contains("/issues?"))
    {
        if state["edit_declaration_on_search"].as_bool() == Some(true) {
            state
                .as_object_mut()
                .unwrap()
                .remove("edit_declaration_on_search");
            std::fs::write(
                ".specgit.yaml",
                "version: 2\nremote: origin\ntarget: changed-target\n",
            )
            .unwrap();
        }
        if let Some(branch) = state["switch_branch_on_search"].as_str().map(str::to_owned) {
            state
                .as_object_mut()
                .unwrap()
                .remove("switch_branch_on_search");
            // Git on PATH may be the locking proxy, so run it without the lock.
            let switched = pause(path, &lock, &mut state, || {
                std::process::Command::new("git")
                    .args(["switch", "-c", &branch])
                    .output()
                    .unwrap()
                    .status
                    .success()
            });
            assert!(switched);
        }
    }
    if method == "GET"
        && endpoint
            .split('?')
            .next()
            .is_some_and(|route| route.ends_with("/labels"))
    {
        let cwd = std::env::current_dir().unwrap();
        let worktree = cwd.file_name().unwrap().to_string_lossy();
        let gate = state["issue_preflight_gates"][worktree.as_ref()].clone();
        if gate.is_object() && !pause(path, &lock, &mut state, || wait_for_gate(&gate)) {
            eprintln!("fixture issue preflight gate was not released");
            std::process::exit(1);
        }
    }
    // The test-controlled gate parks one issue creation after persisting its
    // call. The parked marker follows that write and only the release marker
    // resumes it, so ordering never depends on how long preflight takes.
    if method == "POST"
        && endpoint.ends_with("/issues")
        && state["issue_create_gate"].is_object()
        && state["issue_create_gate"]["parked_calls"].is_null()
    {
        state["issue_create_gate"]["parked_calls"] =
            json!(state["calls"].as_array().unwrap().len());
        // gh runs in its writer's worktree, which tells the test who parked.
        state["issue_create_gate"]["worktree"] = json!(std::env::current_dir().unwrap());
        let gate = state["issue_create_gate"].clone();
        let released = pause(path, &lock, &mut state, || wait_for_gate(&gate));
        if !released {
            state["issue_create_gate"]["expired"] = json!(true);
            snapshot::write(path, &state);
            eprintln!("fixture issue creation gate was not released");
            std::process::exit(1);
        }
        state["issue_create_gate"]["resumed_calls"] =
            json!(state["calls"].as_array().unwrap().len());
    }
    if method == "POST"
        && endpoint.ends_with("/issues")
        && let Some(delay_ms) = state["create_issue_delay_ms"].as_u64()
    {
        pause(path, &lock, &mut state, || {
            std::thread::sleep(Duration::from_millis(delay_ms.min(60_000)))
        });
    }
    if method == "GET"
        && let Some(delay_ms) = state["api_delay_ms"].as_u64()
    {
        pause(path, &lock, &mut state, || {
            std::thread::sleep(std::time::Duration::from_millis(delay_ms.min(60_000)))
        });
    }
    if method == "GET"
        && endpoint == "projects/7/pipelines/71"
        && let Some(delay_ms) = state["pipeline_delay_ms"].as_u64()
    {
        pause(path, &lock, &mut state, || {
            std::thread::sleep(Duration::from_millis(delay_ms));
        });
    }
    if method == "GET"
        && (endpoint == "repos/fixture/repo" || endpoint == "projects/fixture%2Frepo")
        && state["calls"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|call| call["endpoint"] == *endpoint)
            .count()
            == 2
        && let Some(delay_ms) = state["second_project_read_delay_ms"].as_u64()
    {
        pause(path, &lock, &mut state, || {
            std::thread::sleep(std::time::Duration::from_millis(delay_ms.min(60_000)))
        });
    }
    // glab --input forwards raw bytes without adding a JSON media type.
    // The real GitLab API rejects these writes with HTTP 415 before parsing.
    if method != "GET"
        && endpoint.starts_with("projects/")
        && !args.windows(2).any(|pair| {
            pair[0] == "--header" && pair[1].eq_ignore_ascii_case("Content-Type: application/json")
        })
    {
        snapshot::write(path, &state);
        eprintln!("HTTP 415: JSON content type required");
        std::process::exit(1);
    }
    let fixed_closing_query =
        method == "POST" && endpoint == "graphql" && input["query"] == CLOSING_QUERY.trim_end();
    let fixed_review_query =
        method == "POST" && endpoint == "graphql" && input["query"] == REVIEW_QUERY.trim_end();
    if (method == "GET" || fixed_closing_query || fixed_review_query)
        && state["read_failure"].is_string()
    {
        state["hanging_reader_pid"] = json!(std::process::id());
        snapshot::write(path, &state);
        if state["read_failure"] == "hang" {
            // A hanging reader must not block the other fixture processes.
            drop(lock);
            loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
        }
        eprintln!("HTTP 401 authentication failed");
        std::process::exit(1);
    }
    snapshot::write(path, &state);
    if method == "GET" && endpoint == "user" {
        if let Some(error) = state["account_failure"].as_str() {
            eprintln!("{error}");
            std::process::exit(1);
        }
        if let Some(response) = state["account_response"].as_str() {
            print!("{response}");
            return;
        }
    }
    if state["deny"].as_bool() == Some(true) {
        eprintln!("HTTP 403");
        std::process::exit(1);
    }
    if method == "GET" && state["after_read"]["endpoint"].as_str() == Some(endpoint) {
        let old = state["read_routes"][endpoint].clone();
        state["read_routes"][endpoint] = state["after_read"]["replacement"].clone();
        state.as_object_mut().unwrap().remove("after_read");
        snapshot::write(path, &state);
        println!("{old}");
        return;
    }
    if method == "GET" {
        if let Some(value) = state.get("read_routes").and_then(|r| r.get(endpoint)) {
            if let Some(error) = value
                .get("__fixture_error")
                .and_then(serde_json::Value::as_str)
            {
                eprintln!("{error}");
                std::process::exit(1);
            }
            println!("{value}");
            return;
        }
        if state.get("read_routes").is_some() && state["request_fixture"].as_bool() != Some(true) {
            eprintln!("HTTP 404");
            std::process::exit(1);
        }
    }
    if review_api(&mut state, path, method, endpoint, &input) {
        return;
    }
    if closing_api(&mut state, path, method, endpoint, &input) {
        return;
    }
    let project_endpoint =
        endpoint == "repos/fixture/repo" || endpoint == "projects/fixture%2Frepo";
    if state["request_fixture"].as_bool() == Some(true)
        && request_api(&mut state, path, method, endpoint, &input)
    {
        return;
    }
    if state.get("issues").is_some() && delivery_api(&mut state, path, method, endpoint, &input) {
        return;
    }
    if method == "GET" {
        if endpoint.starts_with("repos/fixture/repo/rules/branches/")
            && endpoint.contains("?per_page=100&page=")
        {
            println!("[]");
            return;
        }
        if endpoint == "user" {
            println!("{}", json!({"id":1,"login":"fixture","username":"fixture"}));
        } else if endpoint.starts_with("repos/fixture/repo/pulls?")
            || endpoint.starts_with("projects/7/merge_requests?")
        {
            println!("{}", state.get("requests").cloned().unwrap_or(json!([])));
        } else if project_endpoint {
            println!("{}", state["project"]);
        } else {
            eprintln!("HTTP 404");
            std::process::exit(1);
        }
    } else if ["PUT", "PATCH"].contains(&method) && project_endpoint {
        let key = if method == "PATCH" {
            "delete_branch_on_merge"
        } else {
            "remove_source_branch_after_merge"
        };
        if input.as_object().is_none_or(|o| o.len() != 1) || !input[key].is_boolean() {
            std::process::exit(2);
        }
        state["project"][key] = input[key].clone();
        snapshot::write(path, &state);
        println!("{}", state["project"]);
    } else {
        std::process::exit(2);
    }
}

/// Review threads of one request, as GitHub GraphQL `reviewThreads` nodes in
/// `state["review_threads"]` or GitLab discussions in `state["review_discussions"]`.
/// An empty state reports no threads. `review_failure` injects a native failure;
/// `review_flap_every` fails every n-th read; `review_edit` replaces state keys
/// at the numbered read, like a concurrent edit.
fn review_api(
    state: &mut serde_json::Value,
    path: &std::path::Path,
    method: &str,
    endpoint: &str,
    input: &serde_json::Value,
) -> bool {
    use serde_json::{Value, json};
    let gh = endpoint == "graphql" && input["query"] == REVIEW_QUERY.trim_end();
    let route = endpoint.split('?').next().unwrap();
    if !gh && !(method == "GET" && route.ends_with("/discussions")) {
        return false;
    }
    let (number, offset) = if gh {
        if input.as_object().is_none_or(|o| o.len() != 2)
            || input["variables"].as_object().is_none_or(|o| o.len() != 4)
        {
            eprintln!("HTTP 400 fixture only supports the fixed review query");
            std::process::exit(1);
        }
        let variables = &input["variables"];
        let offset = match variables["after"].as_str() {
            Some(cursor) => cursor
                .strip_prefix("review:")
                .and_then(|offset| offset.parse::<usize>().ok())
                .unwrap_or(0),
            None => 0,
        };
        (variables["number"].as_u64().unwrap(), offset)
    } else {
        let parts: Vec<_> = route.split('/').collect();
        let number = parts[parts.len() - 2].parse::<u64>().unwrap();
        let query = endpoint.split_once('?').unwrap().1;
        let page = url::form_urlencoded::parse(query.as_bytes())
            .find(|(name, _)| name == "page")
            .unwrap()
            .1
            .parse::<usize>()
            .unwrap();
        (number, (page - 1) * 100)
    };
    state["review_reads"] = json!(state["review_reads"].as_u64().unwrap_or(0) + 1);
    let edit = state["review_edit"].clone();
    if edit["on_read"].is_number() && edit["on_read"] == state["review_reads"] {
        for (key, value) in edit["changes"].as_object().unwrap() {
            state[key] = value.clone();
        }
    }
    snapshot::write(path, state);
    // `review_flap_every: n` fails every n-th read with a 403, like a platform that
    // rate-limits one request in a few.
    let flapping = state["review_flap_every"].as_u64().is_some_and(|n| {
        n > 0
            && state["review_reads"]
                .as_u64()
                .unwrap_or(0)
                .is_multiple_of(n)
    });
    let failure = if flapping {
        Some("forbidden".to_owned())
    } else {
        state["review_failure"].as_str().map(str::to_owned)
    };
    if let Some(failure) = failure {
        match failure.as_str() {
            "forbidden" => {
                eprintln!("HTTP 403");
                std::process::exit(1);
            }
            "graphql_errors" if gh => {
                println!(
                    "{}",
                    json!({"errors":[{"type":"FORBIDDEN","message":"Resource not accessible by integration"}]})
                );
                return true;
            }
            "partial" if gh => {
                // gh prints the partial data and the errors with a nonzero exit.
                println!(
                    "{}",
                    json!({"data":{"repository":null},"errors":[{"type":"INTERNAL","message":"Something went wrong"}]})
                );
                std::process::exit(1);
            }
            "malformed" => {
                println!("null");
                return true;
            }
            _ => panic!("unknown review fixture failure"),
        }
    }
    let request = state["requests"]
        .as_array()
        .and_then(|requests| requests.iter().find(|r| r["number"] == number));
    if gh && let Some(pages) = state["review_graphql_pages"].as_object() {
        // Whole responses keyed by the `after` cursor ("" for the first page), for
        // protocol cases that the node list cannot describe.
        let key = input["variables"]["after"].as_str().unwrap_or("");
        match pages.get(key) {
            Some(page) => println!("{page}"),
            None => {
                eprintln!("HTTP 404 fixture has no review page for cursor {key:?}");
                std::process::exit(1);
            }
        }
        return true;
    }
    if gh {
        let values = state["review_threads"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let nodes: Vec<_> = values.iter().skip(offset).take(100).cloned().collect();
        let more = offset + 100 < values.len();
        let author = request
            .map(|r| json!({"login":r["user"]["login"]}))
            .unwrap_or(json!({"login":"fixture"}));
        let connection = json!({"nodes":nodes,"pageInfo":{"hasNextPage":more,"endCursor":if more {json!(format!("review:{}",offset+100))} else {Value::Null}}});
        println!(
            "{}",
            json!({"data":{"repository":{"databaseId":state["project"]["id"],"nameWithOwner":state["project"]["full_name"],"pullRequest":{"number":number,"author":author,"reviewThreads":connection}}}})
        );
    } else {
        let values = state["review_discussions"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        let page: Vec<_> = values.iter().skip(offset).take(100).cloned().collect();
        println!("{}", json!(page));
    }
    true
}

fn closing_api(
    state: &mut serde_json::Value,
    path: &std::path::Path,
    method: &str,
    endpoint: &str,
    input: &serde_json::Value,
) -> bool {
    use serde_json::{Value, json};
    let gh = endpoint == "graphql";
    let route = endpoint.split('?').next().unwrap();
    if !gh && !route.ends_with("/closes_issues") {
        return false;
    }
    let (number, offset) = if gh {
        if method != "POST"
            || input["query"] != CLOSING_QUERY.trim_end()
            || input.as_object().is_none_or(|o| o.len() != 2)
            || input["variables"].as_object().is_none_or(|o| o.len() != 4)
        {
            eprintln!("HTTP 400 fixture only supports the fixed read query");
            std::process::exit(1);
        }
        let variables = &input["variables"];
        let offset = match variables["after"].as_str() {
            Some(cursor) => cursor
                .strip_prefix("closing:")
                .unwrap()
                .parse::<usize>()
                .unwrap(),
            None => 0,
        };
        (variables["number"].as_u64().unwrap(), offset)
    } else {
        assert_eq!(method, "GET");
        let parts: Vec<_> = route.split('/').collect();
        let number = parts[parts.len() - 2].parse::<u64>().unwrap();
        let query = endpoint.split_once('?').unwrap().1;
        let page = url::form_urlencoded::parse(query.as_bytes())
            .find(|(name, _)| name == "page")
            .unwrap()
            .1
            .parse::<usize>()
            .unwrap();
        (number, (page - 1) * 100)
    };
    state["native_closing_reads"] = json!(state["native_closing_reads"].as_u64().unwrap_or(0) + 1);
    if state["native_closing_on_read"].is_number()
        && state["native_closing_on_read"] == state["native_closing_reads"]
    {
        let changed = state["native_closing_changed"].clone();
        if state["native_closing_by_request"]
            .get(number.to_string())
            .is_some()
        {
            state["native_closing_by_request"][number.to_string()] = changed;
        } else {
            state["native_closing"] = changed;
        }
    }
    // A concurrent native edit of one Issue, applied at the numbered closing
    // read. The platform keeps it, so later reads of that Issue show it as well.
    let edit = state["native_closing_issue_edit"].clone();
    if edit["on_read"].is_number() && edit["on_read"] == state["native_closing_reads"] {
        let key = if gh { "number" } else { "iid" };
        let issue = state["issues"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|issue| issue[key] == edit["issue"])
            .unwrap();
        for (field, value) in edit["fields"].as_object().unwrap() {
            issue[field] = value.clone();
        }
    }
    snapshot::write(path, state);
    if let Some(failure) = state["native_closing_failure"].as_str() {
        match failure {
            "forbidden" => {
                eprintln!("HTTP 403");
                std::process::exit(1);
            }
            "notfound" => {
                eprintln!("HTTP 404");
                std::process::exit(1);
            }
            "unsupported" if gh => {
                println!(
                    "{}",
                    json!({"errors":[{"type":"undefinedField","message":"The selected GraphQL schema does not expose closingIssuesReferences."}]})
                );
                return true;
            }
            "unsupported" => {
                eprintln!("HTTP 404");
                std::process::exit(1);
            }
            "malformed" => {
                println!("null");
                return true;
            }
            _ => panic!("unknown closing fixture failure"),
        }
    }
    let page_key = if gh {
        "native_closing_graphql_pages"
    } else {
        "native_closing_gitlab_pages"
    };
    if let Some(pages) = state.get(page_key).and_then(Value::as_array) {
        println!("{}", pages[offset / 100]);
        return true;
    }
    let values = state["native_closing_by_request"]
        .get(number.to_string())
        .or_else(|| state.get("native_closing"))
        .cloned()
        .unwrap_or(json!([]));
    let values = values.as_array().unwrap();
    let nodes: Vec<_> = values
        .iter()
        .skip(offset)
        .take(100)
        .map(|value| {
            if value.is_object() {
                value.clone()
            } else {
                closing_entry(state, gh, value)
            }
        })
        .collect();
    let response = if gh {
        let more = offset + 100 < values.len();
        let connection = json!({"nodes":nodes,"pageInfo":{"hasNextPage":more,"endCursor":if more {json!(format!("closing:{}",offset+100))} else {Value::Null}}});
        json!({"data":{"repository":{"databaseId":state["project"]["id"],"nameWithOwner":state["project"]["full_name"],"pullRequest":{"number":number,"closingIssuesReferences":connection}}}})
    } else {
        json!(nodes)
    };
    println!("{response}");
    true
}

/// One closing-reference entry as the native protocol returns it. The Issue comes
/// from `state["issues"]`, which holds REST issue objects. GitHub GraphQL returns
/// an `Issue` node: upper-case enums, a label connection and `updatedAt`. GitLab
/// `closes_issues` returns the full REST issue row. A number with no Issue in the
/// state gets a minimal open Issue, so protocol tests need not model Issues.
fn closing_entry(
    state: &serde_json::Value,
    gh: bool,
    number: &serde_json::Value,
) -> serde_json::Value {
    use serde_json::{Value, json};
    let project = &state["project"];
    let key = if gh { "number" } else { "iid" };
    let found = state["issues"]
        .as_array()
        .and_then(|issues| issues.iter().find(|issue| issue[key] == *number));
    let default = json!({
        "number":number,"iid":number,"project_id":project["id"],
        "title":format!("Issue {number}"),"body":"","description":"","labels":[],
        "state":if gh {"open"} else {"opened"},"updated_at":"2026-09-09T00:00:00Z"
    });
    let issue = found.unwrap_or(&default);
    if !gh {
        return issue.clone();
    }
    let upper = |value: &Value| {
        value
            .as_str()
            .map_or(Value::Null, |text| json!(text.to_ascii_uppercase()))
    };
    json!({
        "number":issue["number"],
        "title":issue["title"],
        "body":if issue["body"].is_null() { json!("") } else { issue["body"].clone() },
        "state":upper(&issue["state"]),
        "stateReason":upper(&issue["state_reason"]),
        "updatedAt":issue["updated_at"],
        "labels":{
            "nodes":issue["labels"].as_array().unwrap().iter().map(|label| json!({"name":label["name"]})).collect::<Vec<_>>(),
            "pageInfo":{"hasNextPage":false}
        },
        "repository":{"databaseId":project["id"],"nameWithOwner":project["full_name"]}
    })
}

fn request_api(
    state: &mut serde_json::Value,
    path: &std::path::Path,
    method: &str,
    endpoint: &str,
    input: &serde_json::Value,
) -> bool {
    use serde_json::json;
    let gh = endpoint.starts_with("repos/");
    let route = endpoint.split('?').next().unwrap();
    let list = route.ends_with("/pulls") || route.ends_with("/merge_requests");
    let object = route.contains("/pulls/") || route.contains("/merge_requests/");
    let label_write = method == "POST" && route.contains("/issues/") && route.ends_with("/labels");
    let value = if method == "GET" && route.contains("/branches/") {
        let name = route.rsplit('/').next().unwrap();
        if state["branch_forbidden"] == name {
            eprintln!("HTTP 403");
            std::process::exit(1);
        }
        let sha = &state["branch_heads"][name];
        if !sha.is_string() {
            eprintln!("HTTP 404");
            std::process::exit(1);
        }
        json!({"name":name,"commit":{"sha":sha,"id":sha}})
    } else if method == "GET" && (route.contains("/compare/") || route.ends_with("/compare")) {
        let files = if state["has_diff"] == true {
            json!([{"filename":"real.rs","new_path":"real.rs"}])
        } else {
            json!([])
        };
        json!({"files":files,"diffs":files,"ahead_by":1,"compare_timeout":false})
    } else if method == "GET" && list {
        state["requests"].clone()
    } else if method == "POST" && list {
        if let Some(status) = state["request_create_status"].as_u64() {
            snapshot::write(path, state);
            eprintln!("HTTP {status}");
            std::process::exit(1);
        }
        let number = state["requests"].as_array().unwrap().len() as u64 + 41;
        let source = input[if gh { "head" } else { "source_branch" }]
            .as_str()
            .unwrap();
        let target = input[if gh { "base" } else { "target_branch" }]
            .as_str()
            .unwrap();
        let head = &state["branch_heads"][source];
        let mut r = json!({"id":number+100,"number":number,"iid":number,"title":input["title"],"body":input["body"],"description":input["description"],"labels":[],"draft":true,"state":if gh {"open"} else {"opened"},"merged":false,"user":{"login":"fixture","id":1},"author":{"id":1,"username":"fixture"},"head":{"ref":source,"sha":head,"repo":{"id":7}},"base":{"ref":target,"repo":{"id":7}},"source_branch":source,"target_branch":target,"sha":head,"source_project_id":7,"target_project_id":7,"updated_at":"2026-09-09T00:00:00Z"});
        if !gh {
            r["description"] = gitlab_stored_description(&input["description"]);
        }
        state["requests"].as_array_mut().unwrap().push(r.clone());
        snapshot::write(path, state);
        if state["lose_request_response"] == true {
            eprintln!("connection reset after native request creation");
            std::process::exit(1);
        }
        r
    } else if object || label_write {
        let parts: Vec<_> = route.split('/').collect();
        let number: u64 = parts[if label_write {
            parts.len() - 2
        } else {
            parts.len() - 1
        }]
        .parse()
        .unwrap();
        if method == "GET" {
            state["request_reads"] = json!(state["request_reads"].as_u64().unwrap_or(0) + 1);
        }
        let edit = state["request_reads"].as_u64() == state["edit_request_on_read"].as_u64()
            && state["edit_request_on_read"].is_number();
        let r = state["requests"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|r| r["number"] == number)
            .unwrap();
        if edit {
            r[if gh { "body" } else { "description" }] = json!("Concurrent user edit\n\nCloses #1");
        }
        if method == "GET" {
            r.clone()
        } else if method == "PATCH" || method == "PUT" || label_write {
            if let Some(body) = input.get(if gh { "body" } else { "description" }) {
                r[if gh { "body" } else { "description" }] = if gh {
                    body.clone()
                } else {
                    gitlab_stored_description(body)
                };
            }
            let labels: Vec<String> = if label_write {
                input["labels"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|s| s.as_str().unwrap().into())
                    .collect()
            } else {
                input["add_labels"]
                    .as_str()
                    .unwrap_or("")
                    .split(',')
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .collect()
            };
            for name in labels {
                let label = if gh {
                    json!({"name":name})
                } else {
                    json!(name)
                };
                if !r["labels"].as_array().unwrap().contains(&label) {
                    r["labels"].as_array_mut().unwrap().push(label);
                }
            }
            r.clone()
        } else {
            return false;
        }
    } else {
        return false;
    };
    snapshot::write(path, state);
    println!("{value}");
    true
}

fn gitlab_stored_description(value: &serde_json::Value) -> serde_json::Value {
    // Captured on the real GitLab instance: leading/Unicode whitespace remains.
    serde_json::json!(
        value
            .as_str()
            .unwrap()
            .replace("\r\n", "\n")
            .trim_end_matches([' ', '\t', '\r', '\n'])
    )
}

fn delivery_api(
    state: &mut serde_json::Value,
    path: &std::path::Path,
    method: &str,
    endpoint: &str,
    input: &serde_json::Value,
) -> bool {
    use serde_json::{Value, json};
    let gh = endpoint.starts_with("repos/") || endpoint.starts_with("search/");
    let route = endpoint.split('?').next().unwrap();
    let issue_rows = || {
        let closed = endpoint.contains("is%3Aclosed") || endpoint.contains("state=closed");
        if state["empty_issue_search"] == true
            && (endpoint.starts_with("search/issues?") || endpoint.contains("search="))
        {
            return json!([]);
        }
        match state["issues"].as_array() {
            Some(issues) => json!(
                issues
                    .iter()
                    .filter(|issue| { (issue["state"] == "closed") == closed })
                    .take(if closed { 20 } else { usize::MAX })
                    .collect::<Vec<_>>()
            ),
            None => state["issues"].clone(),
        }
    };
    let response = if method == "GET" && endpoint.starts_with("search/issues?") {
        let mut rows = issue_rows();
        if let Some(items) = rows.as_array_mut() {
            for item in items {
                item.as_object_mut()
                    .unwrap()
                    .entry("repository_url")
                    .or_insert(json!("https://forge.example/api/v3/repos/fixture/repo"));
            }
        }
        json!({"incomplete_results":state["search_incomplete"].as_bool().unwrap_or(false),"items":rows})
    } else if method == "GET" && route.ends_with("/issues") {
        issue_rows()
    } else if method == "GET" && route.contains("/issues/") {
        let number: u64 = route.rsplit('/').next().unwrap().parse().unwrap();
        let found = state["issues"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v[if gh { "number" } else { "iid" }].as_u64() == Some(number));
        match found {
            Some(v) => v.clone(),
            None => {
                eprintln!("HTTP 404");
                std::process::exit(1);
            }
        }
    } else if method == "GET" && route.ends_with("/labels") {
        state.get("labels").cloned().unwrap_or(json!([]))
    } else if method == "POST" && route.ends_with("/labels") {
        if state["deny_label"].as_bool() == Some(true) {
            eprintln!("HTTP 403");
            std::process::exit(1);
        }
        if state.get("labels").is_none() {
            state["labels"] = json!([]);
        }
        state["labels"].as_array_mut().unwrap().push(input.clone());
        input.clone()
    } else if method == "POST" && route.ends_with("/issues") {
        if let Some(status) = state["issue_create_status"].as_u64() {
            snapshot::write(path, state);
            eprintln!("HTTP {status}");
            std::process::exit(1);
        }
        let number = state["issues"].as_array().unwrap().len() as u64 + 1;
        let labels = if gh {
            Value::Array(
                input["labels"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| {
                        let name = state["labels"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .filter_map(|l| l["name"].as_str())
                            .find(|name| v.as_str().is_some_and(|v| name.eq_ignore_ascii_case(v)))
                            .map_or(v.clone(), |name| json!(name));
                        json!({"name":name})
                    })
                    .collect(),
            )
        } else {
            json!(
                input["labels"]
                    .as_str()
                    .unwrap()
                    .split(',')
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
            )
        };
        let mut value = json!({"id":number+100,"number":number,"iid":number,"project_id":7,"title":input["title"],"body":input["body"],"description":input["description"],"labels":labels,"state":if gh {"open"} else {"opened"},"updated_at":"2026-09-09T00:00:00Z"});
        if !gh {
            value["description"] = gitlab_stored_description(&input["description"]);
        }
        state["issues"].as_array_mut().unwrap().push(value.clone());
        snapshot::write(path, state);
        if state["lose_issue_response"].as_bool() == Some(true) {
            eprintln!("connection reset after server write");
            std::process::exit(1);
        }
        value
    } else {
        return false;
    };
    snapshot::write(path, state);
    println!("{response}");
    true
}
