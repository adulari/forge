//! Filesystem locations and project-initialization policy.
//!
//! This module owns platform directories and project-local setup detection so
//! config loading does not depend on ambient process working directories.

use std::path::{Path, PathBuf};

/// Per-OS config directory: `<config>/forge`.
/// With `test-secrets`, `FORGE_TEST_CONFIG_DIR` overrides the complete directory path.
pub fn config_dir() -> Option<PathBuf> {
    #[cfg(feature = "test-secrets")]
    if let Some(path) = std::env::var_os("FORGE_TEST_CONFIG_DIR") {
        return test_directory(path);
    }
    directories::ProjectDirs::from("dev", "forge", "forge").map(|d| d.config_dir().to_path_buf())
}

/// Per-OS data directory: `<data>/forge` (e.g. `~/.local/share/forge`). The session + usage store
/// lives here so spend/budget and history persist across restarts and are shared regardless of the
/// directory `forge` is launched from (FR-5 budget is global, not per-project).
/// With `test-secrets`, `FORGE_TEST_DATA_DIR` overrides the complete directory path.
pub fn data_dir() -> Option<PathBuf> {
    #[cfg(feature = "test-secrets")]
    if let Some(path) = std::env::var_os("FORGE_TEST_DATA_DIR") {
        return test_directory(path);
    }
    directories::ProjectDirs::from("dev", "forge", "forge").map(|d| d.data_dir().to_path_buf())
}

#[cfg(feature = "test-secrets")]
fn test_directory(path: std::ffi::OsString) -> Option<PathBuf> {
    let path = PathBuf::from(path);
    if !path.is_absolute()
        || path
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
    {
        return None;
    }
    match std::fs::metadata(&path) {
        Ok(metadata) if metadata.is_dir() => Some(path),
        // A missing destination is safe to create later, but a dangling symlink is not.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            match std::fs::symlink_metadata(&path) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(path),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Where the daemon keeps a JSON state file (`pr-watch.json`, `drains.json`). Follows the store
/// like the workspace state and install notices do: `<FORGE_DB>.daemon/<name>` when a scratch or
/// operator-selected store is in use, so an isolated run never reads or writes the owner's real
/// files; otherwise `<data dir>/<name>`.
pub fn daemon_state_file(name: &str) -> Option<PathBuf> {
    daemon_state_file_for(std::env::var_os("FORGE_DB"), data_dir(), name)
}

fn daemon_state_file_for(
    forge_db: Option<std::ffi::OsString>,
    data: Option<PathBuf>,
    name: &str,
) -> Option<PathBuf> {
    match forge_db.filter(|v| !v.is_empty()) {
        Some(db) => {
            let mut beside = db;
            beside.push(".daemon");
            Some(PathBuf::from(beside).join(name))
        }
        None => data.map(|d| d.join(name)),
    }
}

#[cfg(all(test, feature = "test-secrets"))]
mod test_directory_tests {
    use super::*;
    use std::process::Command;

    const CHILD: &str = "FORGE_TEST_PATHS_CHILD";

    // The subprocess has its own environment; no parallel test can observe a temporary override.
    #[test]
    fn child_observes_test_directories() {
        let Some(mode) = std::env::var_os(CHILD) else {
            return;
        };
        let mode = mode.to_str().unwrap();
        let expected = |name| std::env::var_os(name).map(PathBuf::from);
        match mode {
            "valid" => {
                assert_eq!(config_dir(), expected("FORGE_TEST_CONFIG_DIR"));
                assert_eq!(data_dir(), expected("FORGE_TEST_DATA_DIR"));
                assert_ne!(config_dir(), data_dir());
            }
            "invalid-config" => {
                assert_eq!(config_dir(), None);
                assert_eq!(data_dir(), expected("FORGE_TEST_DATA_DIR"));
            }
            "invalid-data" => {
                assert_eq!(config_dir(), expected("FORGE_TEST_CONFIG_DIR"));
                assert_eq!(data_dir(), None);
            }
            "absent" => {
                let dirs = directories::ProjectDirs::from("dev", "forge", "forge");
                assert_eq!(
                    config_dir(),
                    dirs.as_ref().map(|d| d.config_dir().to_path_buf())
                );
                assert_eq!(data_dir(), dirs.map(|d| d.data_dir().to_path_buf()));
            }
            _ => panic!("unknown child mode"),
        }
    }

    fn run_child(mode: &str, config: Option<&std::ffi::OsStr>, data: Option<&std::ffi::OsStr>) {
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.arg("--exact")
            .arg("paths::test_directory_tests::child_observes_test_directories")
            .arg("--nocapture")
            .env(CHILD, mode)
            .env_remove("FORGE_TEST_CONFIG_DIR")
            .env_remove("FORGE_TEST_DATA_DIR");
        if let Some(config) = config {
            cmd.env("FORGE_TEST_CONFIG_DIR", config);
        }
        if let Some(data) = data {
            cmd.env("FORGE_TEST_DATA_DIR", data);
        }
        let output = cmd.output().expect("run path fixture");
        assert!(
            output.status.success(),
            "child failed: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "child test did not run"
        );
    }

    #[test]
    fn overrides_are_isolated_and_invalid_values_fail_closed() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config");
        let data = dir.path().join("data");
        let file = dir.path().join("file");
        std::fs::write(&file, "not a directory").unwrap();
        let config = config.as_os_str();
        let data = data.as_os_str();
        run_child("valid", Some(config), Some(data));
        run_child("absent", None, None);
        for invalid in [
            std::ffi::OsStr::new(""),
            std::ffi::OsStr::new("relative"),
            file.as_os_str(),
        ] {
            run_child("invalid-config", Some(invalid), Some(data));
            run_child("invalid-data", Some(config), Some(invalid));
        }
        let parent = dir.path().join("../escape");
        run_child("invalid-config", Some(parent.as_os_str()), Some(data));
        run_child("invalid-data", Some(config), Some(parent.as_os_str()));
    }
}

#[cfg(test)]
mod daemon_state_tests {
    use super::*;

    #[test]
    fn an_isolated_store_gets_its_own_daemon_state() {
        let data = Some(PathBuf::from("/real/forge"));
        assert_eq!(
            daemon_state_file_for(
                Some("/scratch/run.db".into()),
                data.clone(),
                "pr-watch.json"
            ),
            Some(PathBuf::from("/scratch/run.db.daemon/pr-watch.json"))
        );
        assert_eq!(
            daemon_state_file_for(None, data.clone(), "pr-watch.json"),
            Some(PathBuf::from("/real/forge/pr-watch.json"))
        );
        assert_eq!(
            daemon_state_file_for(Some("".into()), data, "drains.json"),
            Some(PathBuf::from("/real/forge/drains.json"))
        );
    }
}

/// Whether `path` sits under the directory that holds `[worktree] root = "global"` checkouts.
pub fn is_global_worktree_path(path: &Path) -> bool {
    data_dir().is_some_and(|d| path.starts_with(d.join("worktrees")))
}

/// Claude Code's home directory (`~/.claude`), source for `forge import claude`. `None` if no
/// home directory resolves on this platform.
pub fn claude_dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|b| b.home_dir().join(".claude"))
}

/// Codex CLI's home directory (`~/.codex`), source for `forge import codex`. Custom prompts live
/// under `~/.codex/prompts/*.md` (plain markdown slash-command templates). `None` if no home
/// directory resolves on this platform.
pub fn codex_dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|b| b.home_dir().join(".codex"))
}

/// Cursor AI's home directory (`~/.cursor`), source for `forge import cursor`. Rules live under
/// `~/.cursor/rules/*.mdc`. `None` if no home directory resolves on this platform.
pub fn cursor_dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|b| b.home_dir().join(".cursor"))
}

/// Home directory, `None` if not resolvable. Used by `forge import aider` to locate convention
/// files that don't follow a fixed tool-specific directory structure.
pub fn home_dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|b| b.home_dir().to_path_buf())
}

/// Whether a project contains Forge-specific guidance, configuration, agents, skills, or commands.
///
/// This is the canonical project-initialization check. Callers must pass the session's effective
/// working directory so worktrees and multi-project servers are evaluated correctly. A
/// subdirectory of a set-up repository counts as set up: its parents up to the repository top
/// ([`crate::project_resource_dirs`]) are checked too, so `repo/pkg/` is not offered `/init` (or
/// an automatic setup turn) when `repo/AGENTS.md` exists.
pub fn project_initialization(cwd: &Path) -> ProjectInitialization {
    let initialized = crate::project_resource_dirs(cwd)
        .iter()
        .any(|dir| directory_is_set_up(dir));

    ProjectInitialization {
        initialized,
        hint: (!initialized).then(|| {
            "No project guidance, custom agents, skills, commands, or Forge config found. Add AGENTS.md or run /init."
                .to_string()
        }),
    }
}

/// [`project_initialization`], re-checked at most every [`ProjectInitCache::EVERY`] per directory.
/// The remote snapshot loops build a frame every tick while a turn runs; each check stats about a
/// dozen files per ancestor and re-reads the trust store, which is wasted work at 30+ Hz.
#[derive(Debug, Default)]
pub struct ProjectInitCache {
    last: Option<(PathBuf, std::time::Instant, ProjectInitialization)>,
}

impl ProjectInitCache {
    pub const EVERY: std::time::Duration = std::time::Duration::from_secs(2);

    pub fn get(&mut self, cwd: &Path) -> ProjectInitialization {
        if let Some((dir, at, value)) = &self.last {
            if dir == cwd && at.elapsed() < Self::EVERY {
                return value.clone();
            }
        }
        let value = project_initialization(cwd);
        self.last = Some((cwd.to_path_buf(), std::time::Instant::now(), value.clone()));
        value
    }
}

/// Whether this project has already attempted automatic setup. Stored as a Forge-owned marker so
/// an unsuccessful model turn cannot consume quota again on every new session.
pub fn project_auto_setup_attempted(cwd: &Path) -> bool {
    cwd.join(".forge/.auto-setup-attempted").is_file()
}

/// Record an automatic setup attempt before its model turn starts. The marker never overwrites
/// user files and is only used to prevent repeated opt-in attempts for the same project.
pub fn mark_project_auto_setup_attempted(cwd: &Path) -> std::io::Result<()> {
    let dir = cwd.join(".forge");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join(".auto-setup-attempted"), "auto setup attempted\n")
}

fn directory_is_set_up(dir: &Path) -> bool {
    let forge = dir.join(".forge");
    [
        dir.join("AGENTS.md"),
        dir.join("FORGE.md"),
        dir.join("CLAUDE.md"),
        forge.join("AGENTS.md"),
        forge.join("FORGE.md"),
        forge.join("config.toml"),
        forge.join("agents.md"),
        forge.join("mcp.toml"),
        forge.join("settings.json"),
    ]
    .iter()
    .any(|path| path.is_file())
        || directory_has_entries(&forge.join("agents"))
        || directory_has_entries(&forge.join("skills"))
        || directory_has_entries(&forge.join("commands"))
        || directory_has_entries(&dir.join(".claude/agents"))
}

fn directory_has_entries(path: &Path) -> bool {
    std::fs::read_dir(path)
        .ok()
        .and_then(|mut entries| entries.next())
        .is_some()
}

/// Canonical project-initialization result for a session working directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectInitialization {
    pub initialized: bool,
    pub hint: Option<String>,
}
