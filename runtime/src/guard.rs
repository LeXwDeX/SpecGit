//! Local Git hook backstop. It uses only Git objects and the branch checkpoint.
use crate::{
    assets::{self, AssetStore, Change, Snapshot},
    config,
    diagnostic::{Code, Diagnostic},
    process::Process,
    project, selection,
};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Debug, Clone, Copy, ValueEnum)]
#[clap(rename_all = "kebab-case")]
pub enum Stage {
    PreCommit,
    PrePush,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct HookReceipt {
    path: PathBuf,
    block: String,
    created: bool,
    original_empty: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    version: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    generation: Option<String>,
    hooks: BTreeMap<String, HookReceipt>,
}

fn hook_block(stage: &str, executable: &str) -> String {
    if stage == "pre-push" {
        return format!(
            "# >>> specgit-v2:{stage}:start >>>\nspecgit_input=$(mktemp \"${{TMPDIR:-/tmp}}/specgit-pre-push.XXXXXX\") || exit 1\ntrap 'rm -f \"$specgit_input\"' EXIT HUP INT TERM\ncat > \"$specgit_input\" || exit 1\n{executable} guard --stage pre-push < \"$specgit_input\" || exit $?\nexec < \"$specgit_input\"\nrm -f \"$specgit_input\"\ntrap - EXIT HUP INT TERM\n# <<< specgit-v2:{stage}:end <<<"
        );
    }
    format!(
        "# >>> specgit-v2:{stage}:start >>>\n{executable} guard --stage {stage} || exit $?\n# <<< specgit-v2:{stage}:end <<<"
    )
}

fn repository_environment_name_matches(name: &std::ffi::OsStr, expected: &str) -> bool {
    #[cfg(windows)]
    {
        // Windows environment names are case-insensitive. to_str() refuses
        // invalid Unicode instead of applying a lossy conversion.
        name.to_str()
            .is_some_and(|name| name.eq_ignore_ascii_case(expected))
    }
    #[cfg(not(windows))]
    {
        name == std::ffi::OsStr::new(expected)
    }
}

fn require_guard_repository_environment(process: &Process) -> Result<(), Diagnostic> {
    project::require_local_repository_environment()?;
    if ["GIT_DIR", "GIT_WORK_TREE", "GIT_COMMON_DIR"]
        .iter()
        .any(|name| {
            process
                .environment
                .keys()
                .any(|key| repository_environment_name_matches(key.as_os_str(), name))
        })
    {
        return Err(Diagnostic::new(
            Code::InvalidInput,
            "project_environment",
            "Guard asset operations do not support GIT_DIR, GIT_WORK_TREE or GIT_COMMON_DIR overrides.",
            "Run the operation from its checkout without repository-location overrides; keep Git hook environment intact for guard stages.",
        ));
    }
    Ok(())
}

fn hook_executable(
    old: Option<&HookReceipt>,
    hook_root: &Path,
    common: &Path,
    source: Option<&Path>,
) -> Result<String, Diagnostic> {
    // A hooksPath inside the worktree can be committed. Keep it portable;
    // the returned operation evidence reports its deliberate PATH dependency.
    if !hook_root.starts_with(common) {
        return Ok("specgit".into());
    }
    let executable = if let Some(source) = source {
        source.to_owned()
    } else {
        // Maintenance retains a proven pin without requiring its old target
        // to remain installed. Fresh library plans resolve the shared CLI.
        if let Some(command) = old.and_then(|old| {
            old.block.lines().find_map(|line| {
                line.split_once(" guard --stage ")
                    .map(|(command, _)| command)
            })
        }) && command.starts_with('\'')
            && command.ends_with('\'')
        {
            return Ok(command.to_owned());
        }
        crate::process::resolve_executable("specgit")?
    };
    if source.is_some() {
        assets::safe_path(&executable)?;
        let metadata = std::fs::metadata(&executable)
            .map_err(|_| rejected("The explicit shared CLI executable is unavailable."))?;
        if !metadata.is_file() {
            return Err(rejected("The explicit shared CLI must be a regular file."));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if metadata.permissions().mode() & 0o111 == 0 {
                return Err(rejected(
                    "The explicit shared CLI lacks execute permission.",
                ));
            }
        }
    }
    let binary = executable
        .to_str()
        .ok_or_else(|| rejected("The shared CLI path must be UTF-8."))?;
    if !executable.is_absolute() || binary.contains(['\n', '\r', '\0']) {
        return Err(rejected(
            "The shared CLI path must be absolute and contain no line breaks.",
        ));
    }
    #[cfg(windows)]
    let binary = if let Some(unc) = binary.strip_prefix("\\\\?\\UNC\\") {
        format!("//{}", unc.replace('\\', "/"))
    } else {
        binary
            .strip_prefix("\\\\?\\")
            .unwrap_or(binary)
            .replace('\\', "/")
    };
    Ok(format!("'{}'", binary.replace('\'', "'\\''")))
}

fn executable_binding(changes: &[Change]) -> &'static str {
    if changes
        .iter()
        .filter(|change| {
            matches!(
                change.path.file_name().and_then(|name| name.to_str()),
                Some("pre-commit" | "pre-push")
            )
        })
        .any(|change| {
            change
                .after
                .as_deref()
                .or(change.before.bytes.as_deref())
                .and_then(|bytes| std::str::from_utf8(bytes).ok())
                .is_some_and(|script| {
                    script
                        .lines()
                        .any(|line| line.starts_with('\'') && line.contains(" guard --stage "))
                })
        })
    {
        "absolute_shared"
    } else {
        "path_lookup"
    }
}

/// Why Git cannot run the guard through this first line, as a clause that
/// completes "The existing Git <stage> hook <path> ..."; `None` when it can.
fn shebang_problem(before: &str) -> Option<&'static str> {
    let first = before.lines().next().unwrap_or("");
    if !first.starts_with("#!") {
        return Some("has no shell shebang and was preserved.");
    }
    let raw = &first[2..];
    if raw.contains(['\'', '"', '\\']) {
        return Some("has an ambiguous shell shebang and was preserved.");
    }
    let words: Vec<&str> = raw.split_whitespace().collect();
    let interpreter = words.first().and_then(|word| word.rsplit('/').next());
    let shell_index = if interpreter == Some("env") {
        if words.get(1) == Some(&"-S") { 2 } else { 1 }
    } else {
        0
    };
    let shell = words
        .get(shell_index)
        .and_then(|word| word.rsplit('/').next());
    if !matches!(shell, Some("sh" | "bash" | "zsh")) {
        return Some("is not a supported shell script and was preserved.");
    }
    for word in &words[shell_index + 1..] {
        if *word == "--" {
            return Some("separates the shell from a script operand and was preserved.");
        }
        if !word.starts_with('-') {
            return Some("invokes a script other than itself and was preserved.");
        }
        if *word == "-" {
            return Some("reads its script from stdin and was preserved.");
        }
        if matches!(*word, "--command" | "--stdin")
            || word.starts_with("--command=")
            || word.starts_with("--stdin=")
            || (word.starts_with('-') && !word.starts_with("--") && word[1..].contains(['c', 's']))
        {
            return Some("invokes an inline shell command and was preserved.");
        }
        if matches!(
            *word,
            "--help"
                | "--version"
                | "--dump-strings"
                | "--dump-po-strings"
                | "--pretty-print"
                | "--rcfile"
                | "--init-file"
        ) || word.starts_with("--rcfile=")
            || word.starts_with("--init-file=")
        {
            return Some("suppresses execution or consumes trailing arguments and was preserved.");
        }
        if word.starts_with('-')
            && !word.starts_with("--")
            && word[1..].contains(['n', 'D', 't', 'o', 'O'])
        {
            return Some(
                "uses a shell option that suppresses or changes the script and was preserved.",
            );
        }
    }
    None
}

fn hook_shebang(site: HookSite<'_>, before: &str) -> Result<(), Diagnostic> {
    match shebang_problem(before) {
        Some(problem) => Err(site.shebang(problem)),
        None => Ok(()),
    }
}

fn insert_after_shebang(
    site: HookSite<'_>,
    before: &str,
    block: &str,
) -> Result<String, Diagnostic> {
    if before.contains("specgit-v2:pre-") {
        return Err(rejected(
            "An unowned SpecGit Git-hook marker already exists.",
        ));
    }
    if before.is_empty() {
        return Ok(format!("#!/bin/sh\n{block}"));
    }
    // The hook is the user's own, not a guard yet: there is no owner worktree to
    // repair it in, and rewriting its first line could break the user's script.
    if let Some(problem) = shebang_problem(before) {
        return Err(site.foreign_shebang(problem));
    }
    let split = before.find('\n').map_or(before.len(), |index| index + 1);
    let newline = if before[..split].ends_with('\n') {
        ""
    } else {
        "\n"
    };
    Ok(format!(
        "{}{newline}{block}{}",
        &before[..split],
        &before[split..]
    ))
}

pub(crate) async fn plan(
    process: &Process,
    cwd: &Path,
    uninstall: bool,
) -> Result<(Vec<Change>, PathBuf, PathBuf), Diagnostic> {
    plan_named(process, cwd, uninstall, "guard-hooks.json").await
}

pub(crate) async fn plan_named(
    process: &Process,
    cwd: &Path,
    uninstall: bool,
    name: &str,
) -> Result<(Vec<Change>, PathBuf, PathBuf), Diagnostic> {
    plan_named_with_executable(process, cwd, uninstall, name, None).await
}

pub(crate) async fn plan_named_with_executable(
    process: &Process,
    cwd: &Path,
    uninstall: bool,
    name: &str,
    source: Option<&Path>,
) -> Result<(Vec<Change>, PathBuf, PathBuf), Diagnostic> {
    require_guard_repository_environment(process)?;
    let Some(root) = root(process, cwd).await? else {
        return Err(Diagnostic::new(
            Code::MissingProject,
            "git_guard",
            "Git-hook installation requires a working tree.",
            "Run the command from the intended repository.",
        ));
    };
    let git_dir = git_path(
        project::git(process, &root, &["rev-parse", "--absolute-git-dir"]).await?,
        "metadata",
    )?;
    let hook_root = config::worktree::hooks(process, &root).await?;
    let common_dir = git_path(
        project::git(
            process,
            &root,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )
        .await?,
        "common metadata",
    )?;
    if !hook_root.starts_with(&root) && !hook_root.starts_with(&common_dir) {
        return Err(rejected(
            "The effective Git hooks path is external to this repository and its common Git directory.",
        ));
    }
    if !uninstall
        && hook_root.starts_with(&common_dir)
        && let Some(source) = source
    {
        let executable = source
            .canonicalize()
            .map_err(|_| rejected("The shared CLI executable cannot be resolved."))?;
        let project = root
            .canonicalize()
            .map_err(|_| rejected("The project root cannot be resolved."))?;
        if executable.starts_with(project)
            || config::worktree::source_in_same_repository_checkout(&executable, &root)?
        {
            return Err(rejected(
                "Git hooks require an installed shared CLI outside this project checkout; do not use a project-local executable.",
            ));
        }
    }
    assets::safe_path(&hook_root)?;
    let legacy_pending = AssetStore::pending_at(&git_dir.join("specgit-v2/transactions"))?;
    if !legacy_pending.is_empty() {
        return Err(Diagnostic::new(
            Code::RollbackConflict,
            "git_guard",
            &format!(
                "Unfinished legacy guard transactions require recovery: {}.",
                legacy_pending.join(", ")
            ),
            "Preserve the legacy transactions/transactions journals and recover their exact ids before installing or migrating guard ownership.",
        ));
    }
    let shared = config::worktree::shared_setup_guard_private(process, &root).await?;
    let setup_path = setup_source(&git_dir.join("specgit-v2"), &shared)?;
    let receipt_path = if name == "setup-guard-hooks.json" {
        setup_path.clone()
    } else {
        git_dir.join("specgit-v2").join(name)
    };
    let receipt_snapshot = Snapshot::read(&receipt_path)?;
    // Independent installation, transfer and an ownerless uninstall would
    // otherwise conclude "no setup source" from the current custody key only.
    if name == "guard-hooks.json" && (!uninstall || receipt_snapshot.bytes.is_none()) {
        reject_foreign_custody(process, &root, "git_guard").await?;
        if !uninstall {
            reject_shared_pending(&shared, "git_guard")?;
        }
    }
    let transfer_path = setup_path;
    if name == "setup-guard-hooks.json"
        && receipt_snapshot.bytes.is_some()
        && Snapshot::read(&git_dir.join("specgit-v2/guard-hooks.json"))?
            .bytes
            .is_some()
    {
        return Err(rejected(
            "Independent and setup guard sources both claim this worktree; preserve both receipts for reconciliation.",
        ));
    }
    let transferred = name == "guard-hooks.json"
        && !uninstall
        && receipt_snapshot.bytes.is_none()
        && Snapshot::read(&transfer_path)?.bytes.is_some();
    if receipt_snapshot.bytes.is_some()
        && name == "guard-hooks.json"
        && Snapshot::read(&transfer_path)?.bytes.is_some()
    {
        return Err(rejected(
            "Independent and setup guard sources both claim this worktree; preserve both receipts and reconcile the recorded transaction before maintenance.",
        ));
    }
    let previous_snapshot = if transferred {
        Snapshot::read(&transfer_path)?
    } else {
        receipt_snapshot.clone()
    };
    let previous: Option<Receipt> = previous_snapshot
        .bytes
        .as_ref()
        .map(|bytes| {
            let value = crate::input::json(bytes, 1_048_576, 16)?;
            serde_json::from_value(value).map_err(|_| {
                rejected("The Git-hook ownership receipt is malformed and was preserved.")
            })
        })
        .transpose()?;
    if previous
        .as_ref()
        .is_some_and(|receipt| !valid_receipt(receipt) || !complete_inventory(receipt))
    {
        return Err(rejected(
            "The Git-hook ownership receipt version or inventory is unsupported.",
        ));
    }
    if uninstall && previous.is_none() {
        return Err(rejected("No owned SpecGit Git-hook installation exists."));
    }
    let mut changes = vec![];
    let mut recorded = BTreeMap::new();
    // Recorded hooks whose mode this plan changes, with the mode before and after.
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut regrants: Vec<(&str, u32, u32)> = vec![];
    for stage in ["pre-commit", "pre-push"] {
        let old = previous
            .as_ref()
            .and_then(|receipt| receipt.hooks.get(stage));
        let path = old
            .map(|receipt| receipt.path.clone())
            .unwrap_or_else(|| hook_root.join(stage));
        if path != hook_root.join(stage) {
            return Err(rejected(
                "The recorded Git hook no longer matches the effective hooks path; preserve all assets and reconcile core.hooksPath before refreshing.",
            ));
        }
        let mut change = Change::new(path.clone(), None)?;
        let site = HookSite {
            owner: &root,
            stage,
            path: &path,
        };
        let before = std::str::from_utf8(change.before.bytes.as_deref().unwrap_or_default())
            .map_err(|_| {
                // A recorded guard hook is reported as `doctor` reports it.
                if old.is_some() && !uninstall {
                    site.not_utf8()
                } else {
                    rejected("The existing Git hook is not UTF-8 and was preserved.")
                }
            })?;
        let next_block = if uninstall {
            String::new()
        } else {
            let executable = hook_executable(old, &hook_root, &common_dir, source)?;
            format!("{}\n", hook_block(stage, &executable))
        };
        let original_empty = old.map_or(before.is_empty(), |old| old.original_empty);
        let exact_generated = old.is_some_and(|old| before == format!("#!/bin/sh\n{}", old.block));
        let (after, created) = if let Some(old) = old {
            if !uninstall {
                // A recorded hook that is gone is reported as `doctor` reports it,
                // not as a hook without a shebang.
                if change.before.bytes.is_none() {
                    return Err(site.missing());
                }
                hook_shebang(site, before)?;
            }
            if before.matches(&old.block).count() != 1 {
                return Err(if uninstall {
                    rejected("An owned SpecGit Git-hook block was edited, removed, or duplicated.")
                } else {
                    site.block_missing()
                });
            }
            (
                before.replacen(&old.block, if uninstall { "" } else { &next_block }, 1),
                old.created,
            )
        } else {
            if before.contains("specgit-v2:pre-")
                && let Some(owner) = owner(process, &root, &path).await?
            {
                return Err(owned_elsewhere(&path, &owner));
            }
            (
                insert_after_shebang(site, before, &next_block)?,
                change.before.bytes.is_none(),
            )
        };
        change.after = if uninstall && exact_generated {
            if created {
                None
            } else if original_empty {
                Some(vec![])
            } else {
                Some(after.into_bytes())
            }
        } else {
            Some(after.into_bytes())
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if !uninstall {
                let mode = change.permissions.as_ref().map(|p| p.mode());
                match mode {
                    // The owner may already execute it: leave the mode alone.
                    Some(mode) if mode & 0o100 != 0 => {}
                    // A hook that only group or other users may execute: Git run
                    // by the owner checks only the owner's execute bit, so add
                    // that bit and nothing else. For an already recorded hook the
                    // setup receipt below moves to a new generation in the same
                    // transaction, so the ownership proof follows the new record.
                    Some(mode) if mode & 0o111 != 0 => {
                        change.permissions = Some(std::fs::Permissions::from_mode(mode | 0o100));
                    }
                    // No execute bit at all, or a new file: an ordinary 0755 script.
                    _ => change.permissions = Some(std::fs::Permissions::from_mode(0o755)),
                }
                if old.is_some()
                    && let (Some(before), Some(after)) = (
                        change.before.permissions.as_ref().map(|p| p.mode()),
                        change.permissions.as_ref().map(|p| p.mode()),
                    )
                    && before & 0o7777 != after & 0o7777
                {
                    regrants.push((stage, before & 0o7777, after & 0o7777));
                }
            }
        }
        if !uninstall {
            recorded.insert(
                stage.to_owned(),
                HookReceipt {
                    path,
                    block: next_block,
                    created,
                    original_empty,
                },
            );
        }
        changes.push(change);
    }
    if previous.is_some() && (name == "setup-guard-hooks.json" || transferred) {
        let ownership = if transferred {
            &transfer_path
        } else {
            &receipt_path
        };
        for change in &changes {
            AssetStore::owned_pair_across_at(
                &source_stores(&git_dir.join("specgit-v2"), &shared),
                ownership,
                &previous_snapshot,
                &change.path,
                &change.before,
                None,
            )?
            .ok_or_else(|| {
                rejected("The setup guard ownership or permissions cannot be proved.")
            })?;
        }
    }
    let generation = match previous.as_ref().and_then(|r| r.generation.clone()) {
        // A mode change alone leaves the receipt bytes, and so the receipt digest
        // the ownership proof starts from, unchanged. Only the setup receipt carries
        // that proof; derive a new generation so the transaction also rewrites it.
        Some(generation) if name == "setup-guard-hooks.json" && !regrants.is_empty() => {
            Some(regranted_generation(&generation, &regrants))
        }
        Some(generation) => Some(generation),
        None if name == "setup-guard-hooks.json" && !uninstall => Some(new_generation()?),
        None => None,
    };
    let receipt = (!uninstall).then_some(Receipt {
        version: if generation.is_some() { 2 } else { 1 },
        generation,
        hooks: recorded,
    });
    changes.push(Change {
        path: receipt_path.clone(),
        before: receipt_snapshot.clone(),
        after: receipt
            .as_ref()
            .map(serde_json::to_vec_pretty)
            .transpose()
            .map_err(|_| Diagnostic::input("Git-hook receipt cannot be represented."))?,
        permissions: receipt_snapshot.permissions,
    });
    if transferred {
        changes.push(Change::new(transfer_path, None)?);
    }
    let receipt_parent = receipt_path
        .parent()
        .ok_or_else(|| Diagnostic::input("Invalid Git-hook receipt path."))?
        .to_owned();
    Ok((changes, hook_root, receipt_parent))
}

/// A selected guard installation. Unlike the ordinary install planner this
/// cannot introduce hooks when the worktree has no ownership receipt.
pub struct GuardHealthPlan {
    root: PathBuf,
    hook_root: PathBuf,
    receipt_parent: PathBuf,
    changes: Vec<Change>,
    dependencies: Vec<Change>,
}

impl GuardHealthPlan {
    pub fn depend_on(&mut self, path: &Path) -> Result<(), Diagnostic> {
        let snapshot = Snapshot::read(path)?;
        self.depend_on_snapshot(path, &snapshot);
        Ok(())
    }

    pub fn depend_on_snapshot(&mut self, path: &Path, snapshot: &Snapshot) {
        self.dependencies.push(Change {
            path: path.to_path_buf(),
            before: snapshot.clone(),
            after: snapshot.bytes.clone(),
            permissions: snapshot.permissions.clone(),
        });
    }

    pub fn assets(&self) -> Vec<assets::MaintenanceAsset> {
        self.changes
            .iter()
            .filter(|change| !change.unchanged())
            .map(|change| assets::MaintenanceAsset {
                path: change.path.clone(),
                state: if change.after.is_none() {
                    "removed"
                } else {
                    "updated"
                },
            })
            .collect()
    }

    /// Coordinate a guard repair with a composite setup plan. Delegation is
    /// allowed only when every guard write has the same preimage, postimage and
    /// permissions; partial or inconsistent overlap is a planning conflict.
    pub fn covered_by(&self, plan: &assets::MaintenancePlan) -> Result<bool, Diagnostic> {
        let writes: Vec<_> = self
            .changes
            .iter()
            .filter(|change| !change.unchanged())
            .collect();
        let setup = plan.planned_changes();
        if !writes.iter().any(|guard| {
            setup
                .iter()
                .any(|change| change.path == guard.path && !change.unchanged())
        }) {
            return Ok(false);
        }
        if writes.iter().all(|guard| {
            setup.iter().any(|change| {
                change.path == guard.path
                    && change.before.bytes == guard.before.bytes
                    && change.before.permissions.as_ref().map(permission_bits)
                        == guard.before.permissions.as_ref().map(permission_bits)
                    && change.after == guard.after
                    && change.permissions.as_ref().map(permission_bits)
                        == guard.permissions.as_ref().map(permission_bits)
            })
        }) {
            Ok(true)
        } else {
            Err(rejected(
                "Setup and Git guard repair plans overlap without identical ownership snapshots and target contents; inspect again before repair.",
            ))
        }
    }

    /// Hold the guard transaction lock while re-reading the effective Git
    /// path, ownership receipt, sibling consumers and hook permissions.
    pub async fn apply(self, process: &Process) -> Result<assets::Applied, Diagnostic> {
        require_guard_repository_environment(process)?;
        if self.assets().is_empty() {
            return Ok(assets::Applied {
                transaction: String::new(),
                changes: 0,
            });
        }
        let serialization = serialization_path(process, &self.root).await?;
        let _serialization = AssetStore::lock(
            &serialization,
            std::slice::from_ref(&serialization),
            Duration::from_secs(2),
        )?;
        let store = AssetStore::lock(
            &self.receipt_parent.join("assets"),
            &[self.hook_root.clone(), self.receipt_parent.clone()],
            Duration::from_secs(2),
        )?;
        if !store.pending_transactions()?.is_empty() {
            return Err(rejected(
                "An unfinished guard transaction requires recovery.",
            ));
        }
        guard_dependencies_unchanged(&self.dependencies)?;
        let fresh = health_plan(process, &self.root)
            .await?
            .ok_or_else(|| rejected("The Git guard ownership receipt disappeared."))?;
        let same = self.changes.len() == fresh.changes.len()
            && self.changes.iter().zip(&fresh.changes).all(|(a, b)| {
                a.path == b.path && a.after == b.after && a.before.bytes == b.before.bytes
            });
        if !same || self.hook_root != fresh.hook_root {
            return Err(rejected("Git guard state changed after inspection."));
        }
        let dependencies = self.dependencies;
        store.apply_checked(self.changes, move |_| {
            guard_dependencies_unchanged(&dependencies)
        })
    }
}

fn guard_dependencies_unchanged(dependencies: &[Change]) -> Result<(), Diagnostic> {
    for dependency in dependencies {
        let current = Snapshot::read(&dependency.path)?;
        if current.bytes != dependency.before.bytes
            || current.permissions.as_ref().map(permission_bits)
                != dependency.before.permissions.as_ref().map(permission_bits)
        {
            return Err(rejected(
                "A guard maintenance dependency changed after inspection.",
            ));
        }
    }
    Ok(())
}

/// Whether both guard blocks are present in the effective hook files, whichever
/// worktree owns them. Presence does not prove that Git runs the hooks.
pub async fn installed(process: &Process, root: &Path) -> Result<bool, Diagnostic> {
    let hook_root = config::worktree::hooks(process, root).await?;
    for stage in ["pre-commit", "pre-push"] {
        let marker = format!("# >>> specgit-v2:{stage}:start >>>");
        let Some(bytes) = Snapshot::read(&hook_root.join(stage))?.bytes else {
            return Ok(false);
        };
        if !bytes
            .windows(marker.len())
            .any(|part| part == marker.as_bytes())
        {
            return Ok(false);
        }
    }
    Ok(true)
}

pub async fn health_plan(
    process: &Process,
    cwd: &Path,
) -> Result<Option<GuardHealthPlan>, Diagnostic> {
    require_guard_repository_environment(process)?;
    let Some(root) = root(process, cwd).await? else {
        return Ok(None);
    };
    let private = config::worktree::private_root(process, &root).await?;
    let mut pending = AssetStore::pending_at(&private.join("transactions"))?;
    pending.extend(AssetStore::pending_at(&private.join("assets"))?);
    if !pending.is_empty() {
        return Err(Diagnostic::new(
            Code::RollbackConflict,
            "git_guard_health",
            &format!(
                "Unfinished Git guard transaction(s): {}.",
                pending.join(", ")
            ),
            &format!(
                "Preserve and inspect assets/transactions and legacy transactions/transactions under {} for id(s) {}; recover each verified id before using guard or doctor again. This CLI has no guard rollback command.",
                private.display(),
                pending.join(", ")
            ),
        ));
    }
    let shared = config::worktree::shared_setup_guard_private(process, &root).await?;
    // Incomplete shared custody state is never current, whichever receipt exists.
    reject_shared_pending(&shared, "git_guard_health")?;
    let setup_path = setup_source(&private, &shared)?;
    let receipt_name = if Snapshot::read(&private.join("guard-hooks.json"))?
        .bytes
        .is_none()
        && Snapshot::read(&setup_path)?.bytes.is_some()
    {
        "setup-guard-hooks.json"
    } else {
        "guard-hooks.json"
    };
    let receipt_path = if receipt_name == "setup-guard-hooks.json" {
        setup_path
    } else {
        private.join(receipt_name)
    };
    let receipt_snapshot = Snapshot::read(&receipt_path)?;
    let Some(bytes) = receipt_snapshot.bytes.as_deref() else {
        // Read-only: report hidden custody or an unfinished shared transaction
        // instead of "no guard ownership".
        reject_foreign_custody(process, &root, "git_guard_health").await?;
        let hook_root = config::worktree::hooks(process, &root).await?;
        // Prove the owner of every marked hook first: without the owner's record a
        // borrowing worktree cannot identify the guard, so `ownership_conflict` on
        // either hook takes precedence over a finding on the other. A hook with no
        // marker at all (its block removed, or the file gone) is judged too when
        // a sibling's guard record still names it: the guard it borrows is gone.
        let mut borrowed = Vec::new();
        // The worktrees are enumerated once for both hooks and both lookups.
        let candidates = record_candidates(process, &root).await?;
        for stage in ["pre-commit", "pre-push"] {
            let path = hook_root.join(stage);
            let snapshot = Snapshot::read(&path)?;
            if carries_marker(&snapshot) {
                let Some((owner_root, block)) = owner_record_in(&candidates, &path, true)? else {
                    return Err(Diagnostic::new(
                        Code::OwnershipConflict,
                        "git_guard_health",
                        &format!(
                            "The Git hook {} contains a SpecGit marker but this worktree has no guard ownership receipt.",
                            path.display()
                        ),
                        "Preserve the hook and recover its ownership receipt or inspect the owning sibling worktree before making changes.",
                    ));
                };
                borrowed.push((stage, path, snapshot, owner_root, block));
            } else if let Some((owner_root, block)) = owner_record_in(&candidates, &path, false)? {
                borrowed.push((stage, path, snapshot, owner_root, block));
            }
        }
        // A borrowed guard runs through the shared hook: Git cannot run it here
        // exactly when it cannot run it in the owner's worktree, so the same
        // evidence check applies, in the owner's order, and names the owner.
        for (stage, path, snapshot, owner_root, block) in borrowed {
            hook_evidence(
                HookSite {
                    owner: &owner_root,
                    stage,
                    path: &path,
                },
                &snapshot,
                &block,
            )?;
        }
        return Ok(None);
    };
    let value = crate::input::json(bytes, 1_048_576, 16)?;
    let receipt: Receipt = serde_json::from_value(value)
        .map_err(|_| rejected("The Git-hook ownership receipt is malformed."))?;
    if !valid_receipt(&receipt) || receipt.hooks.len() != 2 {
        return Err(rejected(
            "The Git-hook ownership receipt inventory is unsupported.",
        ));
    }
    let hook_root = config::worktree::hooks(process, &root).await?;
    let common_dir = git_path(
        project::git(
            process,
            &root,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )
        .await?,
        "common metadata",
    )?;
    if !hook_root.starts_with(&root) && !hook_root.starts_with(&common_dir) {
        return Err(rejected(
            "The effective Git hooks path is external to this repository.",
        ));
    }
    assets::safe_path(&hook_root)?;
    for stage in ["pre-commit", "pre-push"] {
        let hook = receipt
            .hooks
            .get(stage)
            .ok_or_else(|| rejected("The Git-hook ownership receipt inventory is incomplete."))?;
        if !valid_block(stage, &hook.block) {
            return Err(rejected(
                "The recorded Git-hook block has an invalid format.",
            ));
        }
        if hook.path != hook_root.join(stage) {
            return Err(rejected(
                "The recorded Git hook no longer matches the effective hooks path.",
            ));
        }
        hook_evidence(
            HookSite {
                owner: &root,
                stage,
                path: &hook.path,
            },
            &Snapshot::read(&hook.path)?,
            &hook.block,
        )?;
    }
    let (changes, planned_root, receipt_parent) =
        plan_named(process, &root, false, receipt_name).await?;
    if changes
        .iter()
        .any(|change| change.path.starts_with(&hook_root) && !change.unchanged())
    {
        for sibling in config::worktree::siblings(process, &root).await? {
            let shares = sibling.hooks == hook_root
                || matches!((sibling.hooks.canonicalize(), hook_root.canonicalize()), (Ok(a), Ok(b)) if a == b);
            if shares
                && Snapshot::read(&sibling.private_root.join("guard-hooks.json"))?
                    .bytes
                    .is_some()
            {
                return Err(rejected(
                    "Shared Git hooks have another ownership receipt; refresh from its owning worktree.",
                ));
            }
        }
        let consumers = config::worktree::sibling_hook_consumers(process, &root).await?;
        if consumers
            .iter()
            .any(|consumer| config::worktree::shares_hooks(consumer, &hook_root))
        {
            return Err(rejected(
                "Shared Git hooks have another initialized worktree consumer; refresh ownership from that worktree.",
            ));
        }
    }
    Ok(Some(GuardHealthPlan {
        root,
        hook_root: planned_root,
        receipt_parent,
        changes,
        dependencies: vec![],
    }))
}

#[cfg(unix)]
fn permission_bits(permission: &std::fs::Permissions) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    permission.mode()
}

#[cfg(not(unix))]
fn permission_bits(permission: &std::fs::Permissions) -> bool {
    permission.readonly()
}

/// The worktree whose guard receipt proves this shared hook file, chosen as
/// `owner_record_in` describes (the current worktree's own receipts compete on
/// the same path order as its siblings').
async fn owner(process: &Process, root: &Path, hook: &Path) -> Result<Option<PathBuf>, Diagnostic> {
    Ok(owner_record(process, root, hook, true)
        .await?
        .map(|(owner_root, _)| owner_root))
}

/// Whether the hook file carries any SpecGit guard marker.
fn carries_marker(snapshot: &Snapshot) -> bool {
    let marker = b"specgit-v2:pre-";
    snapshot
        .bytes
        .as_deref()
        .is_some_and(|contents| contents.windows(marker.len()).any(|part| part == marker))
}

/// The worktree whose guard receipt a worktree that has none of its own borrows
/// the shared guard hooks from: the proved owner of `pre-commit`, or, when that
/// hook carries no marker at all (its block removed, or the file gone), the
/// worktree whose record still names it. A marked hook that no record proves has
/// no owner here, as in `doctor`, which reports it as `ownership_conflict`.
async fn borrowed_owner(
    process: &Process,
    root: &Path,
    hooks: &Path,
) -> Result<Option<PathBuf>, Diagnostic> {
    let pre_commit = hooks.join("pre-commit");
    // The worktrees are enumerated once for both lookups.
    let candidates = record_candidates(process, root).await?;
    if let Some((owner, _)) = owner_record_in(&candidates, &pre_commit, true)? {
        return Ok(Some(owner));
    }
    if carries_marker(&Snapshot::read(&pre_commit)?) {
        return Ok(None);
    }
    Ok(owner_record_in(&candidates, &pre_commit, false)?.map(|(owner_root, _)| owner_root))
}

/// A worktree and where its guard receipts live.
struct RecordCandidate {
    root: PathBuf,
    private_root: PathBuf,
    hooks: PathBuf,
}

/// The sibling worktrees, then the current one (its shared and its own private
/// root), whose guard receipts may record a shared hook.
async fn record_candidates(
    process: &Process,
    root: &Path,
) -> Result<Vec<RecordCandidate>, Diagnostic> {
    let mut candidates: Vec<_> = config::worktree::siblings(process, root)
        .await?
        .into_iter()
        .map(|s| RecordCandidate {
            root: s.root,
            private_root: s.private_root,
            hooks: s.hooks,
        })
        .collect();
    candidates.push(RecordCandidate {
        root: root.to_owned(),
        private_root: config::worktree::shared_setup_guard_private(process, root).await?,
        hooks: config::worktree::hooks(process, root).await?,
    });
    candidates.push(RecordCandidate {
        root: root.to_owned(),
        private_root: config::worktree::private_root(process, root).await?,
        hooks: config::worktree::hooks(process, root).await?,
    });
    Ok(candidates)
}

/// The worktree whose guard receipt records this shared hook file, with the
/// block it recorded. With `proved`, the hook must still hold that block exactly
/// once: that is the ownership proof. Without it the record alone names the owner,
/// which only locates where a hook that lost its block is to be repaired; it
/// proves nothing and grants nothing.
async fn owner_record(
    process: &Process,
    root: &Path,
    hook: &Path,
    proved: bool,
) -> Result<Option<(PathBuf, String)>, Diagnostic> {
    owner_record_in(&record_candidates(process, root).await?, hook, proved)
}

/// `owner_record` over worktrees that were already enumerated. When several
/// receipts record the hook (legacy copies in sibling worktrees), the owner is
/// the one with the first checkout path (`Path` order, component by component),
/// then the first receipt file name (`guard-hooks.json` before
/// `setup-guard-hooks.json`). The choice depends only on those paths, never on
/// the order `git worktree list` happens to return them in, so every worktree
/// names the same owner.
fn owner_record_in(
    candidates: &[RecordCandidate],
    hook: &Path,
    proved: bool,
) -> Result<Option<(PathBuf, String)>, Diagnostic> {
    let Some(stage) = hook.file_name().and_then(|name| name.to_str()) else {
        return Ok(None);
    };
    if !["pre-commit", "pre-push"].contains(&stage) {
        return Ok(None);
    }
    let current = Snapshot::read(hook)?;
    let current = match (current.bytes, proved) {
        (Some(bytes), _) => bytes,
        (None, true) => return Ok(None),
        (None, false) => Vec::new(),
    };
    let mut found: Option<(&Path, &str, String)> = None;
    for RecordCandidate {
        root: owner_root,
        private_root,
        hooks,
    } in candidates
    {
        for name in ["guard-hooks.json", "setup-guard-hooks.json"] {
            let Some(bytes) = Snapshot::read(&private_root.join(name))?.bytes else {
                continue;
            };
            // A malformed sibling receipt names no owner; the generic conflict still applies.
            let Some(receipt) = crate::input::json(&bytes, 1_048_576, 16)
                .ok()
                .and_then(|value| serde_json::from_value::<Receipt>(value).ok())
            else {
                continue;
            };
            if !valid_receipt(&receipt) || !complete_inventory(&receipt) {
                continue;
            }
            let Some(recorded) = receipt.hooks.get(stage) else {
                continue;
            };
            let same_path = recorded.path == hook
                || matches!((recorded.path.canonicalize(), hook.canonicalize()), (Ok(a), Ok(b)) if a == b)
                // A hook that no longer exists cannot be canonicalized: compare its directory.
                || (!proved
                    && recorded.path.file_name() == hook.file_name()
                    && matches!((recorded.path.parent().map(Path::canonicalize), hook.parent().map(Path::canonicalize)), (Some(Ok(a)), Some(Ok(b))) if a == b));
            let same_root = hook.parent().is_some_and(|parent| {
                hooks == parent
                    || matches!((hooks.canonicalize(), parent.canonicalize()), (Ok(a), Ok(b)) if a == b)
            });
            if same_path
                && same_root
                && valid_block(stage, &recorded.block)
                && (!proved
                    || current
                        .windows(recorded.block.len())
                        .filter(|part| *part == recorded.block.as_bytes())
                        .count()
                        == 1)
                && found.as_ref().is_none_or(|(first, first_name, _)| {
                    (owner_root.as_path(), name) < (*first, *first_name)
                })
            {
                found = Some((owner_root, name, recorded.block.clone()));
            }
        }
    }
    Ok(found.map(|(owner_root, _, block)| (owner_root.to_owned(), block)))
}

fn owned_elsewhere(hook: &Path, owner: &Path) -> Diagnostic {
    Diagnostic::new(
        Code::OwnershipConflict,
        "git_guard",
        &format!(
            "The shared Git hook {} already runs the SpecGit guard; linked worktree {} owns it.",
            hook.display(),
            owner.display()
        ),
        &format!(
            "No hook was changed. Linked worktrees share this hook, so it already checks this worktree once it is initialized. Manage it from {} with specgit guard --install or --uninstall.",
            owner.display()
        ),
    )
}

/// Prepare native guard changes without creating locks, directories, or assets.
pub async fn preview(process: &Process, cwd: &Path, uninstall: bool) -> Result<Value, Diagnostic> {
    install_with_preview(process, cwd, uninstall, true, None).await
}

pub async fn install(process: &Process, cwd: &Path, uninstall: bool) -> Result<Value, Diagnostic> {
    install_with_preview(process, cwd, uninstall, false, None).await
}

/// Preview using the caller's explicit shared CLI instead of PATH discovery.
pub async fn preview_with_executable(
    process: &Process,
    cwd: &Path,
    uninstall: bool,
    executable: &Path,
) -> Result<Value, Diagnostic> {
    install_with_preview(process, cwd, uninstall, true, Some(executable)).await
}

/// Install using the caller's explicit shared CLI instead of PATH discovery.
pub async fn install_with_executable(
    process: &Process,
    cwd: &Path,
    uninstall: bool,
    executable: &Path,
) -> Result<Value, Diagnostic> {
    install_with_preview(process, cwd, uninstall, false, Some(executable)).await
}

async fn install_with_preview(
    process: &Process,
    cwd: &Path,
    uninstall: bool,
    dry_run: bool,
    source: Option<&Path>,
) -> Result<Value, Diagnostic> {
    require_guard_repository_environment(process)?;
    let root = root(process, cwd)
        .await?
        .ok_or_else(|| rejected("Native guard installation requires a Git worktree."))?;
    let serialization = serialization_path(process, &root).await?;
    let _serialization = if dry_run {
        None
    } else {
        Some(AssetStore::lock(
            &serialization,
            std::slice::from_ref(&serialization),
            Duration::from_secs(2),
        )?)
    };
    let shared = config::worktree::shared_setup_guard_private(process, &root).await?;
    let (changes, hook_root, receipt_parent) = if let Some(executable) = source {
        plan_named_with_executable(
            process,
            cwd,
            uninstall,
            "guard-hooks.json",
            Some(executable),
        )
        .await?
    } else {
        plan(process, cwd, uninstall).await?
    };
    let executable_binding = executable_binding(&changes);
    // A transfer from retained shared custody removes exactly that receipt; its
    // fixed custody directory is the only extra root this operation may write.
    let transfer = setup_source(&receipt_parent, &shared)?;
    let mut roots = vec![hook_root.clone(), receipt_parent.clone()];
    if transfer.starts_with(&shared)
        && changes
            .iter()
            .any(|c| c.path == transfer && c.after.is_none())
    {
        roots.push(shared.clone());
    }
    if dry_run {
        for change in &changes {
            assets::safe_path(&change.path)?;
            if !roots.iter().any(|root| change.path.starts_with(root)) {
                return Err(rejected(
                    "A recorded Git-hook path is outside the planned asset roots.",
                ));
            }
        }
        if !AssetStore::pending_at(&receipt_parent.join("assets"))?.is_empty() {
            return Err(rejected(
                "An unfinished guard transaction requires recovery.",
            ));
        }
    }
    let mut dependencies = Vec::new();
    if let Some(change) = changes
        .iter()
        .find(|c| c.path == transfer && c.after.is_none())
    {
        for hook in changes.iter().filter(|c| c.path.starts_with(&hook_root)) {
            dependencies.extend(AssetStore::owned_pair_across_at(&source_stores(&receipt_parent, &shared), &transfer, &change.before, &hook.path, &hook.before, None)?.ok_or_else(|| rejected("The setup guard transfer requires current transaction and permission proof."))?);
        }
    }

    if uninstall {
        // Hooks live in the shared directory, but the receipt is per worktree.
        let consumers: Vec<_> = config::worktree::sibling_hook_consumers(process, &root)
            .await?
            .into_iter()
            .filter(|consumer| config::worktree::shares_hooks(consumer, &hook_root))
            .collect();
        let setup_demand = setup_wants_guard(&receipt_parent, &root)?;
        if !consumers.is_empty() || setup_demand {
            let retained: Vec<_> = changes
                .iter()
                .filter(|c| c.path.starts_with(&hook_root))
                .map(|c| &c.path)
                .collect();
            if dry_run {
                return Ok(json!({
                        "dry_run": true,
                        "prepared": true,
                        "hook_root": hook_root,
                "executable_binding": executable_binding,
                        "changes": [],
                        "retained": {
                            "reason": if setup_demand { "setup_guard_purpose" } else { "shared_initialized_worktree" },
                            "paths": changes.iter().map(|change| &change.path).collect::<Vec<_>>(),
                            "shared_consumers": consumers
                        }
                    }));
            }
            return Ok(json!({
                "installed": true,
                "hooks": ["pre-commit", "pre-push"],
                "retained": {
                    "reason": if setup_demand { "setup_guard_purpose" } else { "shared_initialized_worktree" },
                    "paths": retained,
                    "shared_consumers": consumers,
                    "remedy": if setup_demand { "Setup still selects the native Git guard. Uninstall the setup integration first; its borrowed independent guard remains available for explicit guard --uninstall." } else { "Sibling worktrees still rely on these shared hook blocks; the blocks and this worktree's receipt were kept. Retire those worktrees first, then uninstall again." }
                },
                "transaction": null
            }));
        }
    }
    if dry_run {
        guard_dependencies_unchanged(&dependencies)?;
        let planned: Vec<_> = changes.iter().map(|change| json!({
            "path": change.path,
            "operation": if change.unchanged() { "keep" } else if change.after.is_none() { "remove" } else if change.before.bytes.is_none() { "create" } else { "update" }
        })).collect();
        return Ok(json!({
            "dry_run": true,
            "prepared": true,
            "hook_root": hook_root,
            "executable_binding": executable_binding,
            "changes": planned,
            "retained": null
        }));
    }
    let store = AssetStore::lock(
        &receipt_parent.join("assets"),
        &roots,
        Duration::from_secs(2),
    )?;
    if !uninstall {
        // Re-check after locking: setup writers retain or retire shared
        // custody under the same native serialization lock.
        reject_foreign_custody(process, &root, "git_guard").await?;
        reject_shared_pending(&shared, "git_guard")?;
    }
    let custody = shared
        .parent()
        .map(|namespace| Inventory::read(namespace.to_owned()))
        .transpose()?;
    let observations: Vec<_> = changes
        .iter()
        .filter(|c| {
            changes
                .iter()
                .any(|c| c.path == transfer && c.after.is_none())
                && c.unchanged()
                && matches!(
                    c.path.file_name().and_then(|n| n.to_str()),
                    Some("pre-commit" | "pre-push")
                )
        })
        .map(|c| c.path.clone())
        .collect();
    guard_dependencies_unchanged(&dependencies)?;
    let applied = store.apply_recording_checked(changes, &observations, |_| {
        guard_dependencies_unchanged(&dependencies)?;
        if !uninstall {
            reject_shared_pending(&shared, "git_guard")?;
        }
        custody.as_ref().map_or(Ok(()), Inventory::verify)
    })?;
    Ok(json!({
        "installed": !uninstall,
        "executable_binding": executable_binding,
        "hooks": if uninstall { vec![] } else { vec!["pre-commit", "pre-push"] },
        "transaction": applied
    }))
}

fn rejected(message: &str) -> Diagnostic {
    Diagnostic::new(
        Code::EvidenceRejected,
        "git_guard",
        message,
        "Select complete Issues with specgit issue on this branch, then retry the Git operation.",
    )
}

fn checkpoint_valid(
    context: &project::Context,
    target: Option<&str>,
) -> Result<selection::Selection, Diagnostic> {
    let selected = selection::read(context)?
        .ok_or_else(|| rejected("No Issue checkpoint is selected for this project and branch."))?;
    if selected.branch == selected.target {
        return Err(Diagnostic::new(
            Code::EvidenceRejected,
            "git_guard",
            &format!(
                "The checkpoint for refs/heads/{} records its delivery target as its own branch.",
                selected.branch
            ),
            "Start a new delivery on a branch distinct from the target in a separate worktree: `specgit issue <spec> --branch <name>`.",
        ));
    }
    if let Some(request) = selected.delivered_request {
        return Err(Diagnostic::new(
            Code::EvidenceRejected,
            "git_guard",
            &format!(
                "The checkpoint for refs/heads/{} was delivered by merged request #{request}; its Issues cannot bind new commits.",
                selected.branch
            ),
            "Switch to the updated target branch, select the next Issues with `specgit issue <spec> --branch <name>`, then commit with an `Issue: #N` trailer.",
        ));
    }
    if !selected.checkpoint_valid(target) {
        return Err(rejected(
            "The selected checkpoint is incomplete or targets another delivery branch.",
        ));
    }
    Ok(selected)
}

fn zero_oid(value: &str) -> bool {
    [40, 64].contains(&value.len()) && value.bytes().all(|byte| byte == b'0')
}

/// A pushed branch and the exact local object Git is about to send.
struct PushedBranch {
    branch: String,
    remote_branch: String,
    oid: String,
}

fn pushed_branches(bytes: &[u8]) -> Result<Vec<PushedBranch>, Diagnostic> {
    if bytes.len() > 1_048_576 {
        return Err(Diagnostic::input("pre-push input exceeds 1 MiB."));
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| Diagnostic::input("pre-push input must be UTF-8."))?;
    let mut branches = vec![];
    for line in text.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        if fields.len() != 4 {
            return Err(Diagnostic::input(
                "pre-push input must contain local-ref local-oid remote-ref remote-oid.",
            ));
        }
        let [local_ref, local_oid, remote_ref, _remote_oid] = fields.as_slice() else {
            unreachable!("the field count was checked")
        };
        if *local_ref == "(delete)" || zero_oid(local_oid) {
            continue;
        }
        if local_ref.starts_with("refs/tags/") && remote_ref.starts_with("refs/tags/") {
            continue;
        }
        let Some(branch) = local_ref.strip_prefix("refs/heads/") else {
            return Err(rejected(
                "A non-branch, non-tag ref update cannot be matched to an Issue checkpoint.",
            ));
        };
        let Some(remote_branch) = remote_ref.strip_prefix("refs/heads/") else {
            return Err(rejected(
                "A local branch may only be guarded when it updates a remote branch ref.",
            ));
        };
        if branch.is_empty()
            || remote_branch.is_empty()
            || branch.len() > 1024
            || remote_branch.len() > 1024
        {
            return Err(Diagnostic::input("pre-push branch identity is invalid."));
        }
        if ![40, 64].contains(&local_oid.len()) || !local_oid.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(Diagnostic::input("pre-push object identity is invalid."));
        }
        branches.push(PushedBranch {
            branch: branch.to_owned(),
            remote_branch: remote_branch.to_owned(),
            oid: (*local_oid).to_owned(),
        });
        if branches.len() > 100 {
            return Err(Diagnostic::input(
                "pre-push input contains too many ref updates.",
            ));
        }
    }
    Ok(branches)
}

async fn root(process: &Process, cwd: &Path) -> Result<Option<PathBuf>, Diagnostic> {
    let bytes = match project::git(process, cwd, &["rev-parse", "--show-toplevel"]).await {
        Ok(bytes) => bytes,
        Err(d) if d.code == Code::MissingProject => return Ok(None),
        Err(d) => return Err(d),
    };
    Ok(Some(git_path(bytes, "project root")?))
}

fn git_path(bytes: Vec<u8>, what: &str) -> Result<PathBuf, Diagnostic> {
    let text = String::from_utf8(bytes)
        .map_err(|_| Diagnostic::input(&format!("Git returned a non-UTF-8 {what} path.")))?;
    let path = text
        .strip_suffix('\n')
        .ok_or_else(|| Diagnostic::input(&format!("Git returned an unterminated {what} path.")))?;
    #[cfg(windows)]
    let path = path.strip_suffix('\r').unwrap_or(path);
    Ok(PathBuf::from(path))
}

pub async fn check(
    stage: Stage,
    bytes: &[u8],
    process: &Process,
    cwd: &Path,
) -> Result<(), Diagnostic> {
    let pushed = if matches!(stage, Stage::PrePush) {
        pushed_branches(bytes)?
    } else {
        vec![]
    };
    let Some(root) = root(process, cwd).await? else {
        return Ok(());
    };
    // A missing declaration means "never initialized" only without private state.
    // A lost one fails closed wherever the checkpoint rule would apply.
    let declaration = match config::read(&root)? {
        Some(declaration) => Ok(declaration),
        None => match config::worktree::declaration_lost(process, &root).await? {
            Some(lost) => Err(lost),
            None => return Ok(()),
        },
    };
    if matches!(stage, Stage::PrePush) && pushed.is_empty() {
        return Ok(());
    }
    let staged = if matches!(stage, Stage::PreCommit) {
        staged_entries(process, &root).await?
    } else {
        vec![]
    };
    if matches!(stage, Stage::PreCommit) && staged.is_empty() {
        return Ok(());
    }
    let declaration = declaration?;
    if matches!(stage, Stage::PreCommit) {
        let managed = crate::local_exclude::managed_paths(process, &root).await?;
        if let Some(entry) = staged.iter().find(|entry| {
            generated_status(entry.status)
                && managed
                    .iter()
                    .any(|name| name.as_bytes() == entry.path.as_slice())
        }) {
            return Err(generated_tracked(&entry.path));
        }
    }
    let context = config::resolve(
        process,
        &root,
        declaration.remote.as_deref(),
        declaration.provider,
        None,
    )
    .await?;
    let selected = checkpoint_valid(&context, declaration.target.as_deref())?;
    if matches!(stage, Stage::PrePush) {
        for pushed in &pushed {
            if pushed.branch != selected.branch || pushed.remote_branch != selected.branch {
                return Err(rejected(&format!(
                    "Ref refs/heads/{} pushes to refs/heads/{} but the checkpoint covers refs/heads/{}.",
                    pushed.branch, pushed.remote_branch, selected.branch
                )));
            }
        }
        for pushed in &pushed {
            bound_commits(process, &root, pushed, &selected).await?;
        }
    }
    Ok(())
}

struct StagedEntry {
    status: char,
    path: Vec<u8>,
}

/// Parse `git diff --cached --name-status -z`. Rename and copy entries keep the
/// destination path because that is the path the commit records. Paths stay as
/// bytes so a legal non-UTF-8 ordinary filename never fails the check.
async fn staged_entries(process: &Process, root: &Path) -> Result<Vec<StagedEntry>, Diagnostic> {
    let output = project::git(process, root, &["diff", "--cached", "--name-status", "-z"]).await?;
    let mut fields = output
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty());
    let mut entries = Vec::new();
    while let Some(status) = fields.next() {
        let status = std::str::from_utf8(status)
            .map_err(|_| Diagnostic::input("Git returned a non-UTF-8 staged status."))?
            .chars()
            .next()
            .ok_or_else(|| Diagnostic::input("Git returned an empty staged status."))?;
        let mut path = fields
            .next()
            .ok_or_else(|| Diagnostic::input("Git returned a staged entry without a path."))?;
        if matches!(status, 'R' | 'C') {
            path = fields
                .next()
                .ok_or_else(|| Diagnostic::input("Git returned a rename without a destination."))?;
        }
        entries.push(StagedEntry {
            status,
            path: path.to_vec(),
        });
    }
    Ok(entries)
}

/// A staged generated asset is rejected unless the commit removes it.
fn generated_status(status: char) -> bool {
    matches!(status, 'A' | 'M' | 'T' | 'R' | 'C')
}

fn generated_tracked(path: &[u8]) -> Diagnostic {
    let path = String::from_utf8_lossy(path);
    Diagnostic::new(
        Code::EvidenceRejected,
        "git_guard",
        &format!("{path} is a SpecGit-generated local asset and must stay untracked."),
        &format!(
            "Unstage it with `git restore --staged -- {path}`. If a legacy commit tracks a copy, clean that copy with an authorized `git rm --cached -- {path}`; the generated file stays in the worktree. Do not use `git add -f`."
        ),
    )
}

/// The most new commits one push may carry before the binding check fails closed.
const MAX_BOUND_COMMITS: usize = 1000;

/// Every new non-merge commit must name a selected Issue in an `Issue: #N`
/// trailer, so the binding survives in history after the checkpoint is gone.
async fn bound_commits(
    process: &Process,
    root: &Path,
    pushed: &PushedBranch,
    selected: &selection::Selection,
) -> Result<(), Diagnostic> {
    let target_ref = format!("refs/heads/{}", selected.target);
    let target = project::git(
        process,
        root,
        &["for-each-ref", "--format=%(objectname)", &target_ref],
    )
    .await?;
    let target = String::from_utf8_lossy(&target).trim().to_owned();
    let limit = format!("--max-count={}", MAX_BOUND_COMMITS + 1);
    let mut args = vec![
        "log",
        "--no-merges",
        &limit,
        "--format=%H%x00%(trailers:key=Issue,valueonly,separator=%x2C)%x1e",
        &pushed.oid,
        "--not",
        "--remotes",
    ];
    if !target.is_empty() {
        args.push(&target);
    }
    args.push("--");
    let output = project::git(process, root, &args).await?;
    let text = String::from_utf8(output)
        .map_err(|_| Diagnostic::input("Git returned non-UTF-8 commit trailers."))?;
    let records: Vec<_> = text
        .split('\u{1e}')
        .map(str::trim)
        .filter(|record| !record.is_empty())
        .collect();
    if records.len() > MAX_BOUND_COMMITS {
        return Err(rejected(&format!(
            "refs/heads/{} carries more than {MAX_BOUND_COMMITS} new commits; their Issue binding cannot be verified in one push.",
            pushed.branch
        )));
    }
    let mut unbound = Unbound::default();
    for record in records {
        let (commit, values) = record.split_once('\0').unwrap_or((record, ""));
        let named: Vec<u64> = values
            .split(',')
            .filter_map(|value| value.trim().strip_prefix('#')?.parse::<u64>().ok())
            .filter(|id| *id > 0)
            .collect();
        if named.iter().any(|id| selected.issues.contains(id)) {
            continue;
        }
        let commit = commit.chars().take(12).collect::<String>();
        if named.is_empty() {
            unbound.missing.push(commit);
        } else {
            unbound.foreign.push(commit);
            unbound.unselected.extend(named);
        }
    }
    unbound.diagnostic(&pushed.branch, selected)
}

/// New commits whose trailers do not name a selected Issue, split by cause:
/// no `Issue:` trailer at all, or trailers that only name unselected Issues.
#[derive(Default)]
struct Unbound {
    missing: Vec<String>,
    foreign: Vec<String>,
    unselected: std::collections::BTreeSet<u64>,
}

impl Unbound {
    fn diagnostic(
        &self,
        branch: &str,
        checkpoint: &selection::Selection,
    ) -> Result<(), Diagnostic> {
        if self.missing.is_empty() && self.foreign.is_empty() {
            return Ok(());
        }
        let issues = |ids: &mut dyn Iterator<Item = &u64>, prefix: &str, separator: &str| {
            ids.map(|id| format!("{prefix}{id}"))
                .collect::<Vec<_>>()
                .join(separator)
        };
        let commits =
            |list: &[String]| list.iter().take(10).cloned().collect::<Vec<_>>().join(", ");
        let selected = issues(&mut checkpoint.issues.iter(), "#", ", ");
        let mut message = vec![];
        let mut remedy = vec![];
        if !self.foreign.is_empty() {
            let mut unselected = issues(&mut self.unselected.iter().take(20), "#", ", ");
            if self.unselected.len() > 20 {
                unselected.push_str(&format!(", ... {} in total", self.unselected.len()));
            }
            message.push(format!(
                "{} new commit(s) on refs/heads/{branch} name only Issues outside this branch's checkpoint ({unselected}; selected: {selected}): {}.",
                self.foreign.len(),
                commits(&self.foreign)
            ));
            // An unresolved creation intent may adopt a single appended ID, and
            // one delivery holds at most 100 Issues; name no command then.
            let unresolved = checkpoint
                .intents
                .iter()
                .filter(|intent| intent.issue.is_none())
                .count();
            let fits = checkpoint.issues.len() + unresolved + self.unselected.len() <= 100;
            remedy.push(if unresolved > 0 {
                "Resolve the checkpoint's unconfirmed Issue creation first (`specgit issue` with its exact native ID), then select these Issues if they belong to this delivery.".to_owned()
            } else if !fits {
                "Selecting all of these Issues would exceed 100 Issues in one delivery; split the commits into separate deliveries.".to_owned()
            } else {
                // Command arguments: one exact ID per argv entry.
                let ids = issues(&mut self.unselected.iter(), "", " ");
                format!(
                    "If these Issues belong to this delivery, add them to the checkpoint with `specgit issue {ids}` (selection on the same branch is additive; preview with --dry-run) and keep their trailers, then push again."
                )
            });
            remedy.push("Otherwise correct a mistyped trailer or move those commits to their own delivery; never rebind a commit only to pass the guard.".to_owned());
        }
        if !self.missing.is_empty() {
            message.push(format!(
                "{} new commit(s) on refs/heads/{branch} lack an `Issue: #N` trailer for the selected Issues ({selected}): {}.",
                self.missing.len(),
                commits(&self.missing)
            ));
            remedy.push("Bind each commit without a trailer to a selected Issue, for example `git commit --amend --no-edit --trailer \"Issue: #N\"` or `git rebase --exec 'git commit --amend --no-edit --trailer \"Issue: #N\"' <upstream>`, then push again. For new commits use `git commit --trailer \"Issue: #N\"`, or end the message with an `Issue: #N` line on Git before 2.32.".to_owned());
        }
        Err(Diagnostic::new(
            Code::EvidenceRejected,
            "git_guard",
            &message.join(" "),
            &remedy.join(" "),
        ))
    }
}

/// Whether Git can run this hook file: on Unix the owner's execute bit must be
/// set. Git checks execute permission for the user who runs it, and for the
/// hook's owner (the usual case) only the owner's bit counts, so Git run by the
/// owner skips a hook that only its group or other users may execute. Other
/// platforms have no such bit and are not judged.
fn runnable_hook(snapshot: &Snapshot) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        snapshot
            .permissions
            .as_ref()
            .is_some_and(|mode| mode.mode() & 0o100 != 0)
    }
    #[cfg(not(unix))]
    {
        let _ = snapshot;
        true
    }
}

/// Whether a hook that `runnable_hook` rejects still has an execute bit for its
/// group or other users, which Git does not use when the owner runs it.
fn executable_only_by_others(snapshot: &Snapshot) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        snapshot
            .permissions
            .as_ref()
            .is_some_and(|mode| mode.mode() & 0o100 == 0 && mode.mode() & 0o011 != 0)
    }
    #[cfg(not(unix))]
    {
        let _ = snapshot;
        false
    }
}

/// The guard hook an evidence check judges: the worktree that owns the guard,
/// the stage and the shared hook file. Every finding names all three, so the
/// same bad hook reads the same in `setup --claim-root`, `setup` and `doctor`,
/// whichever worktree runs them.
#[derive(Clone, Copy)]
struct HookSite<'a> {
    owner: &'a Path,
    stage: &'a str,
    path: &'a Path,
}

/// The remedy for a hook without the owner's execute bit. Doctor in the owner
/// worktree runs this check before it proves ownership, so it covers both
/// causes: a hook changed after it was recorded, and a record that never had
/// the owner's bit.
const OWNER_EXECUTE_REMEDY: &str = "Git run by the hook's owner needs the owner's execute bit. If the hook was changed after SpecGit recorded it, restore its recorded mode on that file (`chmod u+x` when only the owner's execute bit was removed). If the record itself lacks the owner's execute bit (left by an older version; for a guard set up with `specgit setup`, `chmod u+x` alone then reports `ownership_conflict`), first put that file back at its recorded mode (for example undo an earlier `chmod u+x` with `chmod u-x`), then run `specgit setup --hook-purpose guard` in the worktree that owns the guard (once the guard is in shared custody, in any worktree that uses it): it adds the owner's execute bit and records it in the same transaction. In a copied checkout that `specgit setup --claim-root` refused for this hook, that copy is the worktree named above and the claim takes the place of setup: restore the recorded mode there, or run `chmod u+x` there when the record has no execute bit at all (the claim re-records that change), then preview the claim again; only a record that lets just its group or other users execute the hook cannot be re-recorded by the claim, so repair that one in the original checkout as `specgit doctor` there describes, then copy the repository again. For a guard installed with `specgit guard --install`, `chmod u+x` on that file or `specgit guard --install` is enough. Nothing was changed.";

impl HookSite<'_> {
    fn finding(&self, message: &str, remedy: &str) -> Diagnostic {
        Diagnostic::new(Code::EvidenceRejected, "git_guard", message, remedy)
    }

    fn describe(&self) -> String {
        format!("Git {} hook {}", self.stage, self.path.display())
    }

    /// The remedy prefix every finding shares: where the repair is made.
    fn repair_in(&self) -> String {
        format!(
            "Repair the {} in the worktree {} that owns the guard.",
            self.describe(),
            self.owner.display()
        )
    }

    /// The first line is not one Git can run the guard through.
    fn shebang(&self, problem: &str) -> Diagnostic {
        self.finding(
            &format!("The existing {} {problem}", self.describe()),
            &format!(
                "{} Nothing was changed. Restore the first line the guard generates (`#!/bin/sh`) in that hook, keeping the rest of its content, then rerun the command that reported this.",
                self.repair_in()
            ),
        )
    }

    /// The first line of an existing hook that holds no guard yet is not one the
    /// guard can wrap. The hook is the user's own, so nothing names an owner.
    fn foreign_shebang(&self, problem: &str) -> Diagnostic {
        self.finding(
            &format!("The existing {} {problem}", self.describe()),
            "Nothing was changed. The guard is inserted only into an empty hook or a shell script whose first line it can wrap (for example `#!/bin/sh`). Keep that hook as it is and call it from a shell hook (for example a `#!/bin/sh` wrapper that runs the original script), or move it aside, then rerun the command that reported this.",
        )
    }

    fn not_utf8(&self) -> Diagnostic {
        self.finding(
            &format!(
                "The recorded {} is not valid UTF-8, so Git could not run its guard.",
                self.describe()
            ),
            &format!(
                "{} Nothing was changed. Restore the hook as the guard generated it (`#!/bin/sh` and the managed block), then rerun the command that reported this.",
                self.repair_in()
            ),
        )
    }

    fn missing(&self) -> Diagnostic {
        self.finding(
            &format!(
                "The recorded {} does not exist, so Git cannot run its guard.",
                self.describe()
            ),
            &format!(
                "{} Nothing was changed. Restore that hook file as SpecGit recorded it (the first line the guard generates, `#!/bin/sh`, the managed block recorded for this hook exactly once, and the owner's execute bit, for example `chmod u+x`), then rerun the command that reported this.",
                self.repair_in()
            ),
        )
    }

    /// The hook lacks the owner's execute bit, so Git skips it.
    fn not_runnable(&self, snapshot: &Snapshot) -> Diagnostic {
        let reason = if executable_only_by_others(snapshot) {
            "is executable only by its group or other users, but Git run by the file owner checks only the owner's execute bit and will skip it, so the guard does not run"
        } else {
            "is not executable by its owner, so Git will skip it and the guard does not run"
        };
        self.finding(
            &format!("The recorded {} {reason}.", self.describe()),
            &format!("{} {OWNER_EXECUTE_REMEDY}", self.repair_in()),
        )
    }

    fn restore_block(&self) -> String {
        format!(
            "{} Nothing was changed. Restore the managed block recorded for this hook exactly once (undo the edit that removed, changed or duplicated it) and keep a supported first line, then rerun the command that reported this.",
            self.repair_in()
        )
    }

    fn block_missing(&self) -> Diagnostic {
        self.finding(
            &format!(
                "The recorded {} no longer contains its managed block exactly once, so its guard may not run.",
                self.describe()
            ),
            &self.restore_block(),
        )
    }
}

/// The one evidence check for a guard hook that Git runs for its owner, shared
/// by `setup --claim-root`, `setup` (borrowing a guard) and `doctor` (in the
/// owner worktree and in a worktree that borrows the guard). The order is
/// fixed: the hook file must exist and be valid UTF-8, then the first line must
/// be a shell shebang the guard can wrap, then the owner's execute bit must be
/// set, then the recorded block must be present exactly once. Reading only; no check is relaxed for any caller.
fn hook_evidence(site: HookSite<'_>, snapshot: &Snapshot, block: &str) -> Result<(), Diagnostic> {
    let Some(bytes) = snapshot.bytes.as_deref() else {
        return Err(site.missing());
    };
    let Ok(script) = std::str::from_utf8(bytes) else {
        return Err(site.not_utf8());
    };
    hook_shebang(site, script)?;
    if !runnable_hook(snapshot) {
        return Err(site.not_runnable(snapshot));
    }
    if !valid_block(site.stage, block) || script.matches(block).count() != 1 {
        return Err(site.block_missing());
    }
    Ok(())
}

fn read_dependency(path: &Path) -> Result<Change, Diagnostic> {
    let snapshot = Snapshot::read(path)?;
    Ok(Change {
        path: path.to_owned(),
        before: snapshot.clone(),
        after: snapshot.bytes,
        permissions: snapshot.permissions,
    })
}
/// Re-anchor the hook receipts of a verified copy. Each recorded hook path
/// moves from the recorded root to the current one, and the current hook file
/// must still contain the recorded managed block exactly once. A hook outside
/// the recorded root (an external hooks directory) is never re-anchored, and
/// the moved path must be the hook Git now runs (`hook_root`), as the guard
/// planner requires on the next refresh. A hook that Git could not execute is
/// refused too, as is a hook whose first line is not a supported shell shebang, all through `hook_evidence`, which `health_plan` applies in the same order and reports the same way. Besides the receipt rewrites,
/// the inspected hook files are returned as read dependencies for the caller to
/// recheck before writing. A setup-guard hook whose history records no execute
/// bit but which now has the owner's execute bit, with every other mode bit
/// unchanged, is re-recorded in `journals` (reported through
/// `journals.executable_gains()`); any other permission difference is refused.
pub(crate) fn rebased_receipts(
    private: &Path,
    recorded: &Path,
    current: &Path,
    hook_root: &Path,
    journals: &mut assets::RebasedJournals,
) -> Result<(Vec<Change>, Vec<Change>), Diagnostic> {
    let refuse = |message: &str| {
        Diagnostic::new(
            Code::OwnershipConflict,
            "git_guard",
            message,
            "Keep the hooks and receipts as they are; restore the recorded managed hook blocks in this checkout, then preview the claim again.",
        )
    };
    let mut changes = Vec::new();
    let mut dependencies = Vec::new();
    // The independent and the setup guard receipt never coexist; doctor and
    // setup preserve both and refuse, so a claim must not re-anchor both.
    if ["setup-guard-hooks.json", "guard-hooks.json"]
        .iter()
        .try_fold(0, |present, name| {
            Snapshot::read(&private.join(name)).map(|s| present + usize::from(s.bytes.is_some()))
        })?
        == 2
    {
        return Err(refuse(
            "Independent and setup guard sources both claim this worktree; preserve both receipts and reconcile the recorded transaction before claiming.",
        ));
    }
    for name in ["setup-guard-hooks.json", "guard-hooks.json"] {
        let path = private.join(name);
        let snapshot = Snapshot::read(&path)?;
        let Some(bytes) = &snapshot.bytes else {
            continue;
        };
        let mut receipt: Receipt =
            serde_json::from_value(crate::input::json(bytes, 1_048_576, 16)?)
                .map_err(|_| refuse("The recorded Git guard receipt is malformed."))?;
        if !valid_receipt(&receipt) {
            return Err(refuse("The recorded Git guard receipt is unsupported."));
        }
        // Exactly the two guard hooks, as `health_plan` requires; a receipt that
        // lost one would claim fine and then fail doctor.
        if !complete_inventory(&receipt) {
            return Err(refuse(
                "The recorded Git guard receipt does not list exactly the pre-commit and pre-push hooks.",
            ));
        }
        // The receipt itself is proved for every hook before any hook file is
        // judged, so a damaged hook never hides an invalid receipt
        // (`ownership_conflict`) behind an evidence finding.
        let mut anchored = Vec::new();
        for (stage, hook) in &receipt.hooks {
            let moved = assets::rebase_path(&hook.path, recorded, current).ok_or_else(|| {
                refuse("A recorded Git hook lies outside the recorded project root.")
            })?;
            if moved != hook_root.join(stage) {
                return Err(refuse(
                    "A recorded Git hook no longer matches the effective hooks path of this checkout.",
                ));
            }
            // A receipt whose recorded block is not a guard block proves nothing
            // about the hook.
            if !valid_block(stage, &hook.block) {
                return Err(refuse(
                    "The recorded Git guard receipt holds a hook block with an invalid format.",
                ));
            }
            anchored.push(moved);
        }
        let mut inspected = Vec::new();
        for ((stage, hook), moved) in receipt.hooks.iter_mut().zip(anchored) {
            let current_hook = Snapshot::read(&moved)?;
            // The same evidence check `doctor` and `setup` apply, in the same
            // order (file, UTF-8, shebang, owner's execute bit, recorded block); the checkout
            // being claimed is the worktree that owns the guard.
            hook_evidence(
                HookSite {
                    owner: current,
                    stage,
                    path: &moved,
                },
                &current_hook,
                &hook.block,
            )?;
            dependencies.push(Change {
                path: moved.clone(),
                before: current_hook.clone(),
                after: current_hook.bytes.clone(),
                permissions: current_hook.permissions.clone(),
            });
            inspected.push((moved.clone(), current_hook));
            hook.path = moved;
        }
        let after = serde_json::to_vec_pretty(&receipt)
            .map_err(|_| Diagnostic::input("The Git guard receipt cannot be represented."))?;
        // A setup receipt must stay provable from the re-anchored transaction
        // history, the proof `plan_named` demands of every hook on the next
        // refresh. A receipt whose digest the history never recorded (for example
        // an edited generation) would be accepted here and rejected there.
        if name == "setup-guard-hooks.json" {
            let before = snapshot.digest().expect("present receipt");
            let rewritten = Snapshot {
                bytes: Some(after.clone()),
                permissions: snapshot.permissions.clone(),
            };
            for (hook_path, hook_snapshot) in &inspected {
                // A hook that was recorded without an execute bit and has one now
                // is the only permission difference the claim re-records; the
                // preview lists it and `--expect` confirms it.
                if !journals.owned_pair_accepting_executable_gain(
                    &before,
                    &path,
                    &rewritten,
                    hook_path,
                    hook_snapshot,
                    None,
                )? {
                    return Err(refuse(
                        "The setup guard receipt or a hook's ownership and permissions cannot be proved from the recorded history.",
                    ));
                }
            }
        }
        changes.push(Change {
            path,
            permissions: snapshot.permissions.clone(),
            before: snapshot,
            after: Some(after),
        });
    }
    if changes.is_empty() {
        // Without a receipt `health_plan` refuses a hook carrying a SpecGit
        // marker, as no worktree owns it; the claim cannot make it owned.
        for stage in ["pre-commit", "pre-push"] {
            let path = hook_root.join(stage);
            let hook = Snapshot::read(&path)?;
            let marker = b"specgit-v2:pre-";
            if hook
                .bytes
                .as_deref()
                .is_some_and(|contents| contents.windows(marker.len()).any(|part| part == marker))
            {
                return Err(refuse(&format!(
                    "The Git {stage} hook contains a SpecGit marker but no Git guard ownership receipt exists: {}.",
                    path.display()
                )));
            }
        }
    }
    Ok((changes, dependencies))
}

/// The setup-owned Git guard receipt as seen by an explicit request to forget
/// hooks that are no longer on disk. Reading only: the caller decides whether to
/// delete `receipt` and pins `dependencies` against concurrent edits.
pub(crate) struct ForgetGuard {
    pub(crate) receipt: Snapshot,
    pub(crate) path: PathBuf,
    /// The inspected hook files, including absent ones.
    pub(crate) dependencies: Vec<Change>,
    /// One record per stage for the preview.
    pub(crate) stages: Vec<Value>,
    /// Both stages are absent or carry no SpecGit content, so the receipt
    /// describes nothing that exists.
    pub(crate) abandonable: bool,
    /// Both stages still hold their recorded managed block exactly once.
    pub(crate) intact: bool,
    /// Why the receipt cannot be abandoned, for every stage that prevents it.
    pub(crate) blockers: Vec<String>,
}

/// Classify the setup guard receipt of a standalone checkout. `None` means no
/// setup receipt exists. A stage counts as gone only when its file is absent or
/// holds no `specgit-v2:` marker and no `guard --stage` invocation, which is
/// strictly wider than the orphan check `health_plan` makes; a receipt is
/// abandoned only when both stages are gone, at the effective hooks path.
pub(crate) fn forget_missing(
    private: &Path,
    hook_root: &Path,
) -> Result<Option<ForgetGuard>, Diagnostic> {
    let path = private.join("setup-guard-hooks.json");
    let receipt = Snapshot::read(&path)?;
    let Some(bytes) = &receipt.bytes else {
        return Ok(None);
    };
    let independent = Snapshot::read(&private.join("guard-hooks.json"))?;
    let mut guard = ForgetGuard {
        receipt: receipt.clone(),
        path,
        dependencies: vec![read_dependency(&private.join("guard-hooks.json"))?],
        stages: Vec::new(),
        abandonable: false,
        intact: false,
        blockers: Vec::new(),
    };
    if independent.bytes.is_some() {
        guard.blockers.push(
            "An independent Git guard receipt also exists beside the setup guard receipt."
                .to_owned(),
        );
    }
    let parsed = crate::input::json(bytes, 1_048_576, 16)
        .ok()
        .and_then(|value| serde_json::from_value::<Receipt>(value).ok())
        .filter(|receipt| valid_receipt(receipt) && complete_inventory(receipt));
    let Some(parsed) = parsed else {
        guard.blockers.push(
            "The setup Git guard receipt is malformed or does not list exactly the pre-commit and pre-push hooks."
                .to_owned(),
        );
        return Ok(Some(guard));
    };
    let mut gone = 0;
    let mut kept = 0;
    for (stage, hook) in &parsed.hooks {
        let expected = hook_root.join(stage);
        if hook.path != expected {
            guard.blockers.push(format!(
                "The recorded Git {stage} hook {} is not the effective hooks path of this checkout {}.",
                hook.path.display(),
                expected.display()
            ));
            guard
                .stages
                .push(json!({"stage":stage,"path":hook.path,"state":"other_hooks_path"}));
            continue;
        }
        let current = match Snapshot::read(&expected) {
            Ok(current) => current,
            Err(cause) => {
                guard.blockers.push(format!(
                    "The Git {stage} hook cannot be read safely: {}: {}",
                    expected.display(),
                    cause.message
                ));
                guard
                    .stages
                    .push(json!({"stage":stage,"path":expected,"state":"unreadable"}));
                continue;
            }
        };
        guard.dependencies.push(Change {
            path: expected.clone(),
            before: current.clone(),
            after: current.bytes.clone(),
            permissions: current.permissions.clone(),
        });
        let state = match current.bytes.as_deref() {
            None => {
                gone += 1;
                "missing"
            }
            Some(contents) => match std::str::from_utf8(contents) {
                Err(_) => {
                    guard.blockers.push(format!(
                        "The Git {stage} hook is not UTF-8, so its content cannot be shown to hold no guard: {}.",
                        expected.display()
                    ));
                    "not_utf8"
                }
                Ok(text) => {
                    let block_count = contents
                        .windows(hook.block.len().max(1))
                        .filter(|part| *part == hook.block.as_bytes())
                        .count();
                    if valid_block(stage, &hook.block) && block_count == 1 {
                        kept += 1;
                        "intact"
                    } else if text.contains("specgit-v2:") || text.contains("guard --stage") {
                        guard.blockers.push(format!(
                            "The Git {stage} hook still carries SpecGit guard content that differs from the receipt: {}.",
                            expected.display()
                        ));
                        "edited"
                    } else {
                        gone += 1;
                        "no_guard_content"
                    }
                }
            },
        };
        guard.stages.push(json!({
            "stage": stage,
            "path": expected,
            "state": state,
            "sha256": current.digest(),
        }));
    }
    guard.abandonable = gone == 2 && guard.blockers.is_empty();
    guard.intact = kept == 2 && guard.blockers.is_empty();
    if !guard.abandonable && !guard.intact && guard.blockers.is_empty() {
        guard.blockers.push(
            "Only one Git guard hook is gone; the pre-commit and pre-push records are abandoned together or not at all."
                .to_owned(),
        );
    }
    Ok(Some(guard))
}

fn valid_block(stage: &str, block: &str) -> bool {
    block.starts_with(&format!("# >>> specgit-v2:{stage}:start >>>\n"))
        && block.ends_with(&format!("# <<< specgit-v2:{stage}:end <<<\n"))
        && block.lines().any(|line| {
            line.starts_with("specgit guard --stage ")
                || (line.starts_with('\'') && line.contains(&format!("\' guard --stage {stage}")))
        })
}

/// The guard owns exactly its `pre-commit` and `pre-push` hooks.
fn complete_inventory(receipt: &Receipt) -> bool {
    receipt.hooks.len() == 2
        && ["pre-commit", "pre-push"]
            .iter()
            .all(|stage| receipt.hooks.contains_key(*stage))
}

fn valid_receipt(receipt: &Receipt) -> bool {
    match receipt.version {
        1 => receipt.generation.is_none(),
        2 => receipt
            .generation
            .as_ref()
            .is_some_and(|g| g.len() == 64 && g.bytes().all(|b| b.is_ascii_hexdigit())),
        _ => false,
    }
}
/// The generation after a recorded hook gains the owner's execute bit. It is a
/// pure function of the previous generation and the mode changes, so a preview,
/// the apply and the lock-time replan all name the same value.
fn regranted_generation(previous: &str, regrants: &[(&str, u32, u32)]) -> String {
    let mut identity = previous.as_bytes().to_vec();
    identity.extend_from_slice(b"specgit-owner-execute-v1");
    for (stage, before, after) in regrants {
        identity.extend_from_slice(format!("\n{stage}:{before:o}:{after:o}").as_bytes());
    }
    crate::assets::hash(&identity)
}
fn new_generation() -> Result<String, Diagnostic> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)
        .map_err(|_| Diagnostic::input("Cannot create a native guard ownership generation."))?;
    Ok(crate::assets::hash(&bytes))
}
/// Whether the recorded setup selection includes the guard purpose.
pub fn setup_wants_guard(private: &Path, root: &Path) -> Result<bool, Diagnostic> {
    let snapshot = Snapshot::read(&private.join("agent-assets/ownership.json"))?;
    crate::config::worktree::setup_guard_demand(snapshot.bytes.as_deref(), root)
}

#[derive(Clone)]
pub(crate) struct Inventory {
    path: PathBuf,
    entries: Vec<std::ffi::OsString>,
}
impl Inventory {
    fn read(path: PathBuf) -> Result<Self, Diagnostic> {
        let mut entries = Vec::new();
        match std::fs::read_dir(&path) {
            Ok(directory) => {
                for entry in directory.take(1025) {
                    entries.push(
                        entry
                            .map_err(|_| rejected("Git worktree inventory is unreadable."))?
                            .file_name(),
                    );
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err(rejected("Git worktree inventory is unreadable.")),
        }
        if entries.len() > 1024 {
            return Err(rejected(
                "Git worktree inventory exceeds its bounded limit.",
            ));
        }
        entries.sort();
        Ok(Self { path, entries })
    }
    pub(crate) fn verify(&self) -> Result<(), Diagnostic> {
        if Self::read(self.path.clone())?.entries != self.entries {
            return Err(rejected(
                "The Git worktree inventory changed after planning.",
            ));
        }
        Ok(())
    }
}
pub(crate) async fn serialization_path(
    process: &Process,
    root: &Path,
) -> Result<PathBuf, Diagnostic> {
    config::worktree::native_guard_lock(process, root).await
}

fn setup_source(private: &Path, shared: &Path) -> Result<PathBuf, Diagnostic> {
    let local = private.join("setup-guard-hooks.json");
    let common = shared.join("setup-guard-hooks.json");
    let local_exists = Snapshot::read(&local)?.bytes.is_some();
    let common_exists = Snapshot::read(&common)?.bytes.is_some();
    if local_exists && common_exists {
        return Err(rejected(
            "Local and shared setup guard sources both claim these hooks; preserve both histories for reconciliation.",
        ));
    }
    Ok(if common_exists { common } else { local })
}
/// Custody is keyed by the effective hook directory, so an empty current key
/// does not prove "no setup source". Retained setup custody recorded for
/// another hook directory is an ownership conflict, never "no ownership".
async fn reject_foreign_custody(
    process: &Process,
    root: &Path,
    operation: &str,
) -> Result<(), Diagnostic> {
    let foreign = config::worktree::foreign_setup_guard_custody(process, root).await?;
    let Some(custody) = foreign.first() else {
        return Ok(());
    };
    Err(Diagnostic::new(
        Code::OwnershipConflict,
        operation,
        &format!(
            "Retained shared setup guard custody {} records the hook directory {} instead of the current core.hooksPath.",
            custody.directory.display(),
            custody.hooks.display()
        ),
        &format!(
            "Restore core.hooksPath to {} before installing, transferring or inspecting guard ownership; no receipts or hooks were changed.",
            custody.hooks.display()
        ),
    ))
}

/// An unfinished transaction in the current shared custody store may still
/// restore the shared receipt, so ownership must not move until it is recovered.
/// Every custody bucket is checked, so a moved `core.hooksPath` cannot hide an
/// interrupted transaction whose receipt was already removed.
fn reject_shared_pending(shared: &Path, operation: &str) -> Result<(), Diagnostic> {
    let namespace = shared
        .parent()
        .ok_or_else(|| Diagnostic::input("Shared guard custody is malformed."))?;
    let pending = config::worktree::pending_custody_transactions(namespace)?;
    if pending.is_empty() {
        return Ok(());
    }
    let ids = pending
        .iter()
        .flat_map(|(_, ids)| ids.iter().map(String::as_str))
        .collect::<Vec<_>>()
        .join(", ");
    let stores = pending
        .iter()
        .map(|(bucket, _)| bucket.join("assets/transactions").display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    Err(Diagnostic::new(
        Code::RollbackConflict,
        operation,
        &format!("Unfinished shared setup guard transaction(s) require recovery: {ids}."),
        &format!(
            "Preserve {stores} and recover each exact transaction id ({ids}) with specgit setup --rollback, restoring the recorded core.hooksPath first if needed, before changing guard ownership; no receipts or hooks were changed."
        ),
    ))
}

fn source_stores(private: &Path, shared: &Path) -> [PathBuf; 2] {
    [private.join("assets"), shared.join("assets")]
}

/// An asynchronously discovered native Git plan, merged into setup's transaction.
pub struct SetupPlan {
    pub(crate) serialization: PathBuf,
    pub(crate) inventory: Inventory,
    pub(crate) root: PathBuf,
    pub(crate) enabled: bool,
    pub(crate) changes: Vec<Change>,
    pub(crate) dependencies: Vec<Change>,
    pub(crate) allowed: Vec<PathBuf>,
    pub(crate) evidence: Value,
    pub(crate) transaction_store: Option<PathBuf>,
}
impl SetupPlan {
    pub(crate) fn observations(&self) -> Vec<PathBuf> {
        if !self.changes.iter().any(|c| {
            c.path
                .file_name()
                .is_some_and(|n| n == "setup-guard-hooks.json")
                && !c.unchanged()
                && c.after.is_some()
        }) {
            return vec![];
        }
        self.changes
            .iter()
            .filter(|c| {
                c.unchanged()
                    && matches!(
                        c.path.file_name().and_then(|n| n.to_str()),
                        Some("pre-commit" | "pre-push")
                    )
            })
            .map(|c| c.path.clone())
            .collect()
    }
}
pub async fn setup_plan(
    process: &Process,
    root: &Path,
    enabled: bool,
) -> Result<SetupPlan, Diagnostic> {
    setup_plan_inner(process, root, enabled, !enabled, None).await
}
/// Plan a setup guard using the embedding caller's separately installed CLI.
/// Existing APIs retain a proven pin or resolve the shared CLI through PATH.
pub async fn setup_plan_with_executable(
    process: &Process,
    root: &Path,
    enabled: bool,
    executable: &Path,
) -> Result<SetupPlan, Diagnostic> {
    setup_plan_inner(process, root, enabled, !enabled, Some(executable)).await
}

pub(crate) async fn retiring_setup_plan(
    process: &Process,
    root: &Path,
) -> Result<SetupPlan, Diagnostic> {
    setup_plan_inner(process, root, false, true, None).await
}
async fn setup_plan_inner(
    process: &Process,
    root: &Path,
    enabled: bool,
    retiring: bool,
    source: Option<&Path>,
) -> Result<SetupPlan, Diagnostic> {
    let private = config::worktree::private_root(process, root).await?;
    let legacy_pending = AssetStore::pending_at(&private.join("transactions"))?;
    if enabled && !legacy_pending.is_empty() {
        return Err(Diagnostic::new(
            Code::RollbackConflict,
            "git_guard",
            &format!(
                "Unfinished legacy guard transactions require recovery: {}.",
                legacy_pending.join(", ")
            ),
            "Recover the exact legacy guard journal ids before setup migration; no host or Git hooks were changed.",
        ));
    }
    let common = git_path(
        project::git(
            process,
            root,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )
        .await?,
        "common metadata",
    )?;
    let serialization = common.join("specgit-v2/native-guard-lock");
    let inventory = Inventory::read(common.join("worktrees"))?;
    let shared = config::worktree::shared_setup_guard_private(process, root).await?;
    reject_shared_pending(&shared, "git_guard")?;
    // Decide ownership and pin dependencies from one set of snapshots. A
    // concurrent owner retirement then invalidates this plan at lock time.
    let local_path = private.join("setup-guard-hooks.json");
    let shared_path = shared.join("setup-guard-hooks.json");
    let independent_path = private.join("guard-hooks.json");
    let local_setup = Snapshot::read(&local_path)?;
    let shared_setup = Snapshot::read(&shared_path)?;
    let independent = Snapshot::read(&independent_path)?;
    if local_setup.bytes.is_some() && shared_setup.bytes.is_some() {
        return Err(rejected(
            "Local and shared setup guard sources both claim these hooks; preserve both histories for reconciliation.",
        ));
    }
    let (own, existing) = if shared_setup.bytes.is_some() {
        (shared_path.clone(), shared_setup.clone())
    } else {
        (local_path.clone(), local_setup.clone())
    };
    if existing.bytes.is_some() && independent.bytes.is_some() {
        return Err(rejected(
            "Independent and setup guard sources both claim this worktree; preserve both receipts and reconcile the recorded transaction before setup.",
        ));
    }
    let pinned = |path: &Path, snapshot: &Snapshot| Change {
        path: path.to_owned(),
        before: snapshot.clone(),
        after: snapshot.bytes.clone(),
        permissions: snapshot.permissions.clone(),
    };
    let mut dependencies = vec![
        pinned(&local_path, &local_setup),
        pinned(&shared_path, &shared_setup),
        pinned(&independent_path, &independent),
    ];
    // Custody is keyed by the effective hook directory. A moved core.hooksPath
    // must not turn retained custody into "no ownership" for a worktree whose
    // setup still selects the guard; keep every receipt as a lock-time pin.
    let foreign = config::worktree::foreign_setup_guard_custody(process, root).await?;
    // Installing a new setup guard here would also create a second owner.
    if existing.bytes.is_none()
        && let Some(custody) = foreign.first()
        && (enabled
            || config::worktree::setup_guard_demand(
                Snapshot::read(&private.join("agent-assets/ownership.json"))?
                    .bytes
                    .as_deref(),
                root,
            )?)
    {
        return Err(Diagnostic::new(
            Code::OwnershipConflict,
            "git_guard",
            &format!(
                "Setup selects the native guard, but its retained shared custody {} records the hook directory {} instead of the current core.hooksPath.",
                custody.directory.display(),
                custody.hooks.display()
            ),
            &format!(
                "Restore core.hooksPath to {} and rerun setup, or roll back the reported transaction id after restoring it; no setup state or hooks were changed.",
                custody.hooks.display()
            ),
        ));
    }
    dependencies.extend(
        foreign
            .iter()
            .map(|custody| pinned(&custody.receipt, &custody.snapshot)),
    );
    let hooks = config::worktree::hooks(process, root).await?;
    if !enabled && existing.bytes.is_none() {
        return Ok(SetupPlan {
            transaction_store: None,
            serialization,
            inventory,
            root: root.to_owned(),
            enabled,
            changes: vec![],
            dependencies,
            allowed: vec![hooks],
            evidence: json!({"selected":false,"ownership":"none"}),
        });
    }
    // Pin every currently participating Git configuration origin. These are read
    // dependencies, not writable asset roots.
    for path in [
        common.join("config"),
        private.parent().unwrap_or(&private).join("config.worktree"),
        root.join(".git"),
    ] {
        if !path.is_dir() {
            dependencies.push(read_dependency(&path)?);
        }
    }
    let origins = project::git(process, root, &["config", "--list", "--show-origin", "-z"]).await?;
    for field in origins.split(|b| *b == 0) {
        if let Some(file) = field.strip_prefix(b"file:") {
            let file = PathBuf::from(String::from_utf8_lossy(file).into_owned());
            let path = if file.is_absolute() {
                file
            } else {
                root.join(file)
            };
            if !dependencies.iter().any(|c| c.path == path) {
                let snapshot = Snapshot::read(&path)?;
                dependencies.push(Change {
                    path,
                    before: snapshot.clone(),
                    after: snapshot.bytes,
                    permissions: snapshot.permissions,
                });
            }
        }
    }
    for sibling in config::worktree::siblings(process, root).await? {
        dependencies.push(read_dependency(&sibling.root.join(".specgit.yaml"))?);
        for name in config::worktree::RECEIPT_MARKERS {
            dependencies.push(read_dependency(&sibling.private_root.join(name))?);
        }
    }
    // Independent installations are only borrowed, never rewritten by setup.
    if existing.bytes.is_none()
        && let Some(owner_root) = borrowed_owner(process, root, &hooks).await?
    {
        let owner_private = config::worktree::private_root(process, &owner_root).await?;
        let independent = owner_private.join("guard-hooks.json");
        let receipt = if Snapshot::read(&independent)?.bytes.is_some() {
            independent
        } else {
            owner_private.join("setup-guard-hooks.json")
        };
        let snapshot = Snapshot::read(&receipt)?;
        let value: Receipt = serde_json::from_value(crate::input::json(
            snapshot
                .bytes
                .as_deref()
                .ok_or_else(|| rejected("The guard owner disappeared."))?,
            1_048_576,
            16,
        )?)
        .map_err(|_| rejected("The guard owner receipt is malformed."))?;
        if !valid_receipt(&value) {
            return Err(rejected("The guard owner receipt is unsupported."));
        }
        for stage in ["pre-commit", "pre-push"] {
            let expected = value
                .hooks
                .get(stage)
                .ok_or_else(|| rejected("The guard owner inventory is incomplete."))?;
            let current = Snapshot::read(&hooks.join(stage))?;
            if expected.path != hooks.join(stage) || !valid_block(stage, &expected.block) {
                return Err(rejected("The borrowed guard is changed or incomplete."));
            }
            // The evidence is judged as `doctor` judges it, so a guard that
            // setup borrows is one that `doctor` here then accepts.
            hook_evidence(
                HookSite {
                    owner: &owner_root,
                    stage,
                    path: &hooks.join(stage),
                },
                &current,
                &expected.block,
            )?;
            dependencies.push(Change {
                path: hooks.join(stage),
                before: current.clone(),
                after: current.bytes,
                permissions: current.permissions,
            });
        }
        dependencies.push(Change {
            path: receipt,
            before: snapshot.clone(),
            after: snapshot.bytes,
            permissions: snapshot.permissions,
        });
        return Ok(SetupPlan {
            transaction_store: None,
            serialization,
            inventory,
            root: root.to_owned(),
            enabled,
            changes: vec![],
            dependencies,
            allowed: vec![hooks],
            evidence: json!({"selected":true,"ownership":"borrowed","owner":owner_root}),
        });
    }
    let consumers = config::worktree::sibling_hook_consumers(process, root).await?;
    if !enabled
        && consumers
            .iter()
            .any(|c| config::worktree::shares_hooks(c, &hooks))
    {
        let (current, _, _) =
            plan_named_with_executable(process, root, false, "setup-guard-hooks.json", None)
                .await?;
        for change in current.iter().filter(|c| c.path != own) {
            dependencies.extend(
                AssetStore::owned_pair_across_at(
                    &source_stores(&private, &shared),
                    &own,
                    &existing,
                    &change.path,
                    &change.before,
                    None,
                )?
                .ok_or_else(|| {
                    rejected("The retained shared guard ownership or permissions cannot be proved.")
                })?,
            );
        }
        if retiring && !own.starts_with(&shared) {
            let shared_receipt = shared.join("setup-guard-hooks.json");
            let mut changes = current;
            let recorded = changes.iter_mut().find(|c| c.path == own).ok_or_else(|| {
                rejected("The retiring setup guard receipt is missing from its plan.")
            })?;
            let mut receipt: Receipt = serde_json::from_slice(
                recorded
                    .after
                    .as_deref()
                    .ok_or_else(|| rejected("The retiring guard has no source postimage."))?,
            )
            .map_err(|_| rejected("The retiring guard source is malformed."))?;
            receipt.version = 2;
            // Derive a distinct custody identity from the already proven source
            // identity and target contents. Preview, apply and lock-time replan
            // must name the same generation without writing preview state.
            let mut identity = serde_json::to_vec(&receipt)
                .map_err(|_| rejected("The custody identity cannot be represented."))?;
            identity.extend_from_slice(shared.as_os_str().as_encoded_bytes());
            identity.extend_from_slice(b"specgit-shared-custody-v1");
            receipt.generation = Some(crate::assets::hash(&identity));
            *recorded = Change::new(
                shared_receipt,
                Some(
                    serde_json::to_vec_pretty(&receipt)
                        .map_err(|_| rejected("The shared guard source cannot be represented."))?,
                ),
            )?;
            changes.push(Change::new(own.clone(), None)?);
            dependencies.retain(|d| !changes.iter().any(|c| c.path == d.path && !c.unchanged()));
            return Ok(SetupPlan {
                serialization,
                inventory,
                root: root.to_owned(),
                enabled,
                changes,
                dependencies,
                allowed: vec![hooks, private, shared.clone()],
                evidence: json!({"selected":false,"ownership":"shared_custody","retained":"shared_worktree"}),
                transaction_store: Some(shared.join("assets")),
            });
        }
        for stage in ["pre-commit", "pre-push"] {
            dependencies.push(read_dependency(&hooks.join(stage))?);
        }
        return Ok(SetupPlan {
            transaction_store: None,
            serialization,
            inventory,
            root: root.to_owned(),
            enabled,
            changes: vec![],
            dependencies,
            allowed: vec![hooks],
            evidence: json!({"selected":false,"ownership":"setup","retained":"shared_worktree"}),
        });
    }
    let (changes, hook_root, _) =
        plan_named_with_executable(process, root, !enabled, "setup-guard-hooks.json", source)
            .await?;
    if existing.bytes.is_some() {
        for change in changes.iter().filter(|c| c.path != own) {
            let proofs = AssetStore::owned_pair_across_at(
                &source_stores(&private, &shared),
                &own,
                &existing,
                &change.path,
                &change.before,
                None,
            )?
            .ok_or_else(|| {
                rejected("The setup guard ownership or permissions cannot be proved.")
            })?;
            dependencies.extend(proofs);
        }
    }
    dependencies.retain(|d| !changes.iter().any(|c| c.path == d.path && !c.unchanged()));
    let executable_binding = executable_binding(&changes);
    Ok(SetupPlan {
        transaction_store: (own.starts_with(&shared) && changes.iter().any(|c| !c.unchanged()))
            .then(|| shared.join("assets")),
        serialization,
        inventory,
        root: root.to_owned(),
        enabled,
        changes,
        dependencies,
        // Git may spell its metadata root differently from a caller's
        // canonical Windows checkout path. Authorize the discovered receipt
        // directory explicitly, alongside the discovered hook directory.
        allowed: vec![hook_root, private, shared],
        evidence: json!({"selected":enabled,"ownership":"setup","executable_binding":executable_binding}),
    })
}

#[cfg(test)]
mod coordinated_health_tests {
    use super::*;

    #[test]
    fn composite_guard_repair_requires_complete_identical_writes() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let hook = Change::new(root.join("pre-commit"), Some(b"canonical hook".to_vec())).unwrap();
        let receipt = Change::new(
            root.join("setup-guard-hooks.json"),
            Some(b"receipt".to_vec()),
        )
        .unwrap();
        let guard = GuardHealthPlan {
            root: root.clone(),
            hook_root: root.clone(),
            receipt_parent: root.clone(),
            changes: vec![hook.clone(), receipt.clone()],
            dependencies: vec![],
        };
        let plan = |changes| {
            assets::MaintenancePlan::new(root.join("assets"), vec![root.clone()], changes, vec![])
        };
        assert!(
            guard
                .covered_by(&plan(vec![hook.clone(), receipt.clone()]))
                .unwrap()
        );
        assert!(!guard.covered_by(&plan(vec![])).unwrap());
        assert!(guard.covered_by(&plan(vec![hook.clone()])).is_err());
        let mut drifted = receipt.clone();
        drifted.before.bytes = Some(b"concurrent receipt".to_vec());
        assert!(
            guard
                .covered_by(&plan(vec![hook.clone(), drifted]))
                .is_err()
        );
        let mut different = receipt;
        different.after = Some(b"different target".to_vec());
        assert!(guard.covered_by(&plan(vec![hook, different])).is_err());
    }
}

#[cfg(test)]
mod regranted_generation_tests {
    use super::*;

    fn receipt(generation: String) -> Receipt {
        Receipt {
            version: 2,
            generation: Some(generation),
            hooks: BTreeMap::new(),
        }
    }

    #[test]
    fn a_regranted_generation_is_deterministic_valid_and_new() {
        let previous = "a".repeat(64);
        let regrants = [("pre-commit", 0o654, 0o754), ("pre-push", 0o645, 0o745)];
        let first = regranted_generation(&previous, &regrants);
        assert_eq!(first, regranted_generation(&previous, &regrants));
        assert_ne!(first, previous);
        assert!(valid_receipt(&receipt(first.clone())));
        // Each input changes the result: the stage set, the modes and the source.
        assert_ne!(first, regranted_generation(&previous, &regrants[..1]));
        assert_ne!(
            first,
            regranted_generation(
                &previous,
                &[("pre-commit", 0o654, 0o754), ("pre-push", 0o655, 0o755)]
            )
        );
        assert_ne!(first, regranted_generation(&"b".repeat(64), &regrants));
    }
}

#[cfg(all(test, unix))]
mod owner_record_tests {
    use super::*;

    /// Receipts of several worktrees that all record the same shared hook.
    fn candidates(directory: &Path, owners: &[&str]) -> Vec<RecordCandidate> {
        let hooks = directory.join("hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        owners
            .iter()
            .map(|owner| {
                let private_root = directory.join("private").join(owner);
                std::fs::create_dir_all(&private_root).unwrap();
                let hooks_map: BTreeMap<_, _> = ["pre-commit", "pre-push"]
                    .into_iter()
                    .map(|stage| {
                        (
                            stage.to_owned(),
                            HookReceipt {
                                path: hooks.join(stage),
                                block: format!(
                                    "# >>> specgit-v2:{stage}:start >>>\nspecgit guard --stage {stage} || exit $?\n# <<< specgit-v2:{stage}:end <<<\n"
                                ),
                                created: false,
                                original_empty: false,
                            },
                        )
                    })
                    .collect();
                let receipt = Receipt {
                    version: 1,
                    generation: None,
                    hooks: hooks_map,
                };
                std::fs::write(
                    private_root.join("guard-hooks.json"),
                    serde_json::to_vec(&receipt).unwrap(),
                )
                .unwrap();
                RecordCandidate {
                    root: PathBuf::from("/worktrees").join(owner),
                    private_root,
                    hooks: hooks.clone(),
                }
            })
            .collect()
    }

    #[test]
    fn several_receipts_naming_one_hook_choose_the_first_checkout_path_in_any_order() {
        let temporary = tempfile::tempdir().unwrap();
        let directory = temporary.path().canonicalize().unwrap();
        let mut all = candidates(&directory, &["m", "z", "a", "q"]);
        let hook = directory.join("hooks/pre-push");
        // The hook lost its block: only the records name the owner.
        std::fs::write(&hook, "#!/bin/sh\n").unwrap();
        for _ in 0..all.len() {
            all.rotate_left(1);
            let (owner, _) = owner_record_in(&all, &hook, false).unwrap().unwrap();
            assert_eq!(owner, PathBuf::from("/worktrees/a"));
        }
        all.reverse();
        let (owner, _) = owner_record_in(&all, &hook, false).unwrap().unwrap();
        assert_eq!(owner, PathBuf::from("/worktrees/a"));
        // A record that does not name the hook (another hooks directory) is not chosen.
        all.iter_mut()
            .find(|c| c.root.ends_with("a"))
            .unwrap()
            .hooks = directory.join("elsewhere");
        let (owner, _) = owner_record_in(&all, &hook, false).unwrap().unwrap();
        assert_eq!(owner, PathBuf::from("/worktrees/m"));
    }
}
