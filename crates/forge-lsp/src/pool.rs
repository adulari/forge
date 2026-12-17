use std::sync::{Arc, Mutex as StdMutex, OnceLock, Weak};

use sysinfo::System;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tracing::debug;

use crate::registry::ServerSlot;

/// Language-server processes Forge keeps alive at once, across every session in the process. When
/// memory is tight the pool shrinks to one (see [`memory_is_tight`]).
pub(crate) const MAX_LIVE_SERVERS: usize = 2;

/// A server used more recently than this counts as in use and is never evicted, so sessions that
/// share a repo cannot kill each other's multi-GB analyzers in a restart loop. Clamped to the
/// registry's idle timeout when that is shorter.
pub(crate) const MIN_IDLE_BEFORE_EVICTION: std::time::Duration = std::time::Duration::from_secs(60);

struct Pool {
    permits: Arc<Semaphore>,
    slots: StdMutex<Vec<Weak<tokio::sync::Mutex<crate::registry::ServerEntry>>>>,
    /// Permits parked so that fewer than `MAX_LIVE_SERVERS` servers can run while memory is tight.
    reserve: StdMutex<Vec<OwnedSemaphorePermit>>,
}

fn pool() -> &'static Pool {
    static POOL: OnceLock<Pool> = OnceLock::new();
    POOL.get_or_init(|| Pool {
        permits: Arc::new(Semaphore::new(MAX_LIVE_SERVERS)),
        slots: StdMutex::new(Vec::new()),
        reserve: StdMutex::new(Vec::new()),
    })
}

pub(crate) fn global_permits() -> &'static Arc<Semaphore> {
    &pool().permits
}

#[cfg(test)]
pub(crate) static AVAILABLE_MEMORY_OVERRIDE: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(u64::MAX);

fn available_memory_bytes() -> u64 {
    #[cfg(test)]
    {
        let forced = AVAILABLE_MEMORY_OVERRIDE.load(std::sync::atomic::Ordering::SeqCst);
        if forced != u64::MAX {
            return forced;
        }
    }
    let mut system = System::new();
    system.refresh_memory();
    system.available_memory()
}

/// A second analyzer is only worth its resident-memory budget when the machine can hold the whole
/// pool at the per-server limit. A disabled guard (`0`) is planned for at the default limit.
pub(crate) fn memory_is_tight(memory_limit_mb: u64) -> bool {
    let per_server_mb = if memory_limit_mb == 0 {
        forge_config::LspConfig::default().memory_limit_mb
    } else {
        memory_limit_mb
    };
    let needed = per_server_mb
        .saturating_mul(1024 * 1024)
        .saturating_mul(MAX_LIVE_SERVERS as u64);
    available_memory_bytes() < needed
}

/// Make room for `wanted` before its caller tries to start a server. Never awaits: busy slots are
/// skipped with `try_lock`, so a server that is mid-request is never evicted, and servers used
/// within the minimum idle age are kept.
pub(crate) fn prepare(wanted: &ServerSlot, memory_limit_mb: u64, idle_ttl: std::time::Duration) {
    let min_idle = MIN_IDLE_BEFORE_EVICTION.min(idle_ttl);
    let pool = pool();
    {
        let mut slots = pool.slots.lock().unwrap_or_else(|e| e.into_inner());
        slots.retain(|slot| slot.strong_count() > 0);
        if !slots
            .iter()
            .any(|slot| std::ptr::eq(slot.as_ptr(), Arc::as_ptr(wanted)))
        {
            slots.push(Arc::downgrade(wanted));
        }
    }
    let needs_server = wanted.try_lock().is_ok_and(|slot| {
        slot.server.is_none()
            && slot.abandoned.is_none()
            && !slot.cooling_down(std::time::Instant::now())
    });
    if !needs_server {
        return;
    }

    let target_reserve = if memory_is_tight(memory_limit_mb) {
        MAX_LIVE_SERVERS - 1
    } else {
        0
    };
    loop {
        let held = pool.reserve.lock().unwrap_or_else(|e| e.into_inner()).len();
        if held <= target_reserve {
            break;
        }
        pool.reserve.lock().unwrap_or_else(|e| e.into_inner()).pop();
    }
    while pool.reserve.lock().unwrap_or_else(|e| e.into_inner()).len() < target_reserve {
        let permit = match pool.permits.clone().try_acquire_owned() {
            Ok(permit) => permit,
            Err(_) if evict_least_recently_used(wanted, min_idle) => continue,
            Err(_) => return,
        };
        pool.reserve
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(permit);
    }

    if pool.permits.available_permits() == 0 {
        evict_least_recently_used(wanted, min_idle);
    }
}

fn evict_least_recently_used(except: &ServerSlot, min_idle: std::time::Duration) -> bool {
    let now = std::time::Instant::now();
    let mut candidates: Vec<(std::time::Instant, ServerSlot)> = Vec::new();
    for slot in pool()
        .slots
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter_map(Weak::upgrade)
    {
        if Arc::ptr_eq(&slot, except) {
            continue;
        }
        if let Ok(entry) = slot.try_lock() {
            if entry.server.is_some() && now.duration_since(entry.last_used) >= min_idle {
                candidates.push((entry.last_used, slot.clone()));
            }
        }
    }
    candidates.sort_by_key(|(last_used, _)| *last_used);
    for (_, slot) in candidates {
        if let Ok(mut entry) = slot.try_lock() {
            if entry.server.is_some() && now.duration_since(entry.last_used) >= min_idle {
                debug!("lsp: evicting the least-recently-used idle server to make room");
                entry.shut_down();
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
pub(crate) fn release_reserve() {
    pool()
        .reserve
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear();
}
