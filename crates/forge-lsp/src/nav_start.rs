//! The start path `lsp` navigation and `rename_symbol` share: language and trust gates, slot,
//! spawn, initialize and document sync. One copy, so pool permits, the idle timer, failure
//! backoff and the cold budget cannot drift between the two callers.

use std::path::Path;
use std::time::{Duration, Instant};

use tokio::sync::OwnedMutexGuard;
use tokio::time::timeout_at;
use tracing::warn;

use crate::nav::{nav_root, NavFailure, NAV_LANGS};
use crate::nav_rust;
use crate::nav_ts;
use crate::position::Located;
use crate::registry::{
    arm_idle_timer, global_permits, initialization_options_for, path_to_uri, stderr_clause,
    uses_rust_analyzer_profile, LspRegistry, ServerEntry, ServerSlot,
};
use crate::server::LspServer;

/// A synced document on a running server. `slot.server` is always `Some`.
pub(crate) struct Opened {
    pub slot: OwnedMutexGuard<ServerEntry>,
    pub entry: ServerSlot,
    pub ttl: Duration,
    pub uri: String,
    /// The slot key: `typescript` for both TypeScript and JavaScript.
    pub lang: &'static str,
    pub is_ts: bool,
    pub server_name: String,
    pub cold_start: bool,
    pub text: String,
    pub located: Located,
    pub deadline: tokio::time::Instant,
    pub budget: Duration,
}

impl LspRegistry {
    /// `locate` runs on the file text before any server is touched, so a wrong position never
    /// starts one.
    pub(crate) async fn open_document(
        &self,
        path: &Path,
        workspace: &Path,
        deadline: tokio::time::Instant,
        budget: Duration,
        locate: impl FnOnce(&str) -> Result<Located, NavFailure>,
    ) -> Result<Opened, NavFailure> {
        let lang = nav_ts::lang_for(path)
            .filter(|lang| NAV_LANGS.contains(lang))
            .ok_or_else(|| NavFailure::Unavailable(nav_rust::UNSUPPORTED_MSG.into()))?;
        let is_ts = nav_ts::is_ts_lang(lang);
        let language_id = nav_ts::language_id(path, lang);
        // One tsserver serves both languages of a project.
        let lang = if is_ts { "typescript" } else { lang };
        let text = std::fs::read_to_string(path).map_err(|error| {
            NavFailure::Failed(format!("cannot read {}: {error}", path.display()))
        })?;
        let located = locate(&text)?;

        let root = if is_ts {
            nav_ts::root(path, workspace)
        } else {
            nav_root(path, workspace)
        };
        let trusted = forge_config::project_trust::is_trusted;
        nav_rust::gate(lang, &root, trusted)
            .and_then(|()| nav_ts::gate(lang, &root, trusted))
            .map_err(NavFailure::Unavailable)?;
        let (cmd, args) = self.nav_server(lang).map_err(NavFailure::Unavailable)?;
        let server_name = Path::new(&cmd)
            .file_stem()
            .map_or_else(|| cmd.clone(), |stem| stem.to_string_lossy().into_owned());
        let ttl = self.idle_ttl();
        let rust_profile = uses_rust_analyzer_profile(lang, &cmd);
        let Some(entry) = self.slot_for((lang.to_string(), root.clone()), ttl).await else {
            return Err(NavFailure::Unavailable(
                "all language-server slots are busy".into(),
            ));
        };
        let mut slot = timeout_at(deadline, entry.clone().lock_owned())
            .await
            .map_err(|_| {
                NavFailure::Unavailable("language server is busy with another request".into())
            })?;
        let generation = slot.touch();
        arm_idle_timer(&mut slot, entry.clone(), generation, ttl);

        let cold_start = slot.server.is_none();
        let (deadline, budget) = nav_ts::cold_budget(cold_start && is_ts, deadline, budget);
        if slot.server.is_none() {
            let now = Instant::now();
            if let Some(reason) = slot.abandoned.clone() {
                return Err(NavFailure::Unavailable(reason));
            }
            if slot.cooling_down(now) {
                return Err(NavFailure::Unavailable(format!(
                    "{lang} language server is recovering from a previous failure"
                )));
            }
            let Ok(permit) = global_permits().clone().try_acquire_owned() else {
                return Err(NavFailure::Unavailable(
                    "the language-server capacity is full".into(),
                ));
            };
            slot.permit = Some(permit);
            let mut server = match LspServer::spawn_with_memory_limit(
                &cmd,
                &args,
                self.memory_limit_bytes(),
                rust_profile,
            )
            .await
            {
                Ok(server) => server,
                Err(error) => {
                    slot.record_failure(now);
                    return Err(NavFailure::Unavailable(format!(
                        "could not start `{cmd}`: {error}"
                    )));
                }
            };
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            let root_uri = path_to_uri(&root);
            let options = if is_ts {
                Some(nav_ts::initialization_options(&root))
            } else {
                initialization_options_for(rust_profile)
            };
            if let Err(error) = server.initialize_nav(&root_uri, remaining, options).await {
                let cause = server.stderr_summary().await;
                slot.record_failure(now);
                warn!(
                    "lsp: nav initialize failed for {cmd}: {error}{}",
                    stderr_clause(&cause)
                );
                return Err(NavFailure::Unavailable(format!(
                    "{lang} language server initialization failed: {error}{}",
                    stderr_clause(&cause)
                )));
            }
            slot.server = Some(server);
        }

        let uri = path_to_uri(path);
        let server = slot.server.as_mut().expect("server set above");
        let sync = async {
            server.resync_from_disk().await?;
            server.sync_if_changed(&uri, language_id, &text).await
        };
        // A server that stopped reading stdin blocks these writes forever; the deadline covers
        // them and a stuck server is dropped (killed) rather than left holding the slot.
        let synced = match timeout_at(deadline, sync).await {
            Ok(done) => done,
            Err(_) => {
                slot.record_failure(Instant::now());
                return Err(NavFailure::Unavailable(
                    "language server stopped accepting documents (killed)".into(),
                ));
            }
        };
        if let Err(error) = synced {
            slot.record_failure(Instant::now());
            return Err(NavFailure::Unavailable(format!(
                "{lang} language server failed: {error}"
            )));
        }
        Ok(Opened {
            slot,
            entry,
            ttl,
            uri,
            lang,
            is_ts,
            server_name,
            cold_start,
            text,
            located,
            deadline,
            budget,
        })
    }
}
