//! Last explicitly accepted local user selection; never inferred from routed usage.
use super::{OptionalExtension, Result, Store, StoreError, TransactionBehavior};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserModelPreference {
    Unset,
    Mesh { revision: i64 },
    Pinned { model: String, revision: i64 },
}

impl UserModelPreference {
    pub fn pin(self) -> Option<String> {
        match self {
            Self::Pinned { model, .. } => Some(model),
            Self::Unset | Self::Mesh { .. } => None,
        }
    }
}

impl Store {
    pub fn user_model_preference(&self) -> Result<UserModelPreference> {
        let row: Option<(Option<String>, i64)> = self
            .lock()?
            .query_row(
                "SELECT model, revision FROM user_model_preference WHERE singleton = 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        Ok(match row {
            None => UserModelPreference::Unset,
            Some((None, revision)) => UserModelPreference::Mesh { revision },
            Some((Some(model), revision)) => UserModelPreference::Pinned { model, revision },
        })
    }

    /// Atomically commit the pin and preference for accepted local, top-level user switches.
    pub fn remember_user_model(&self, session_id: &str, model: Option<&str>) -> Result<()> {
        if model.is_some_and(|m| m.trim().is_empty()) {
            return Err(StoreError::InvalidValue("empty model preference".into()));
        }
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let root: bool = tx.query_row(
            "SELECT parent_session_id IS NULL FROM session WHERE id = ?1",
            [session_id],
            |r| r.get(0),
        )?;
        tx.execute(
            "UPDATE session SET pinned_model = ?2 WHERE id = ?1",
            rusqlite::params![session_id, model],
        )?;
        if root {
            tx.execute(
                "INSERT INTO user_model_preference (singleton, model, revision) VALUES (1, ?1, 1)
                 ON CONFLICT(singleton) DO UPDATE SET model = excluded.model,
                 revision = user_model_preference.revision + 1",
                [model],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Reserve a fresh UUID and take its preference snapshot atomically.
    pub fn create_assigned_session_with_preference(
        &self,
        id: &str,
        cwd: &str,
        mode: &str,
    ) -> Result<()> {
        self.lock()?.execute(
            "INSERT INTO session (id, cwd, permission_mode, pinned_model)
             VALUES (?1, ?2, ?3,
                 (SELECT model FROM user_model_preference WHERE singleton = 1))",
            rusqlite::params![id, cwd, mode],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_preference_states_and_automatic_pins() {
        let store = Store::open_in_memory().unwrap();
        let a = store.create_session("/fixture/a", "default").unwrap();
        let b = store.create_session("/fixture/b", "default").unwrap();
        assert_eq!(
            store.user_model_preference().unwrap(),
            UserModelPreference::Unset
        );
        store.remember_user_model(&a, Some("fixture::a")).unwrap();
        store
            .set_session_pinned_model(&b, Some("fixture::automatic"))
            .unwrap();
        assert_eq!(
            store.user_model_preference().unwrap(),
            UserModelPreference::Pinned {
                model: "fixture::a".into(),
                revision: 1,
            }
        );
        store.remember_user_model(&b, None).unwrap();
        assert_eq!(
            store.user_model_preference().unwrap(),
            UserModelPreference::Mesh { revision: 2 }
        );
        assert_eq!(
            store.session_pinned_model(&a).unwrap().as_deref(),
            Some("fixture::a")
        );
    }

    #[test]
    fn model_preference_assignment_and_child_isolation() {
        let store = Store::open_in_memory().unwrap();
        let a = store.create_session("/fixture/a", "default").unwrap();
        let child = store.create_session("/fixture/child", "default").unwrap();
        store
            .lock()
            .unwrap()
            .execute(
                "UPDATE session SET parent_session_id = ?2 WHERE id = ?1",
                rusqlite::params![child, a],
            )
            .unwrap();
        store.remember_user_model(&a, Some("fixture::a")).unwrap();
        store
            .remember_user_model(&child, Some("fixture::child"))
            .unwrap();
        store
            .create_assigned_session_with_preference("assigned", "/fixture/b", "Plan")
            .unwrap();
        store.remember_user_model(&a, Some("fixture::b")).unwrap();
        assert_eq!(
            store.session_pinned_model("assigned").unwrap().as_deref(),
            Some("fixture::a")
        );
        assert!(store
            .create_assigned_session_with_preference("assigned", "/fixture/c", "Plan")
            .is_err());
        assert!(store
            .remember_user_model("missing", Some("fixture::bad"))
            .is_err());
        assert_eq!(
            store.user_model_preference().unwrap(),
            UserModelPreference::Pinned {
                model: "fixture::b".into(),
                revision: 2,
            }
        );
    }

    #[test]
    fn model_preference_survives_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("forge.db");
        {
            let store = Store::open(&path).unwrap();
            let a = store.create_session("/fixture", "default").unwrap();
            store
                .remember_user_model(&a, Some("fixture::a,fixture::b"))
                .unwrap();
        }
        let store = Store::open(&path).unwrap();
        assert_eq!(
            store.user_model_preference().unwrap().pin().as_deref(),
            Some("fixture::a,fixture::b")
        );
        assert_eq!(
            Store::open_in_memory()
                .unwrap()
                .user_model_preference()
                .unwrap(),
            UserModelPreference::Unset
        );
    }
}
