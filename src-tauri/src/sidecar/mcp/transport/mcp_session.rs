use crate::sidecar::services::event_bus::{EventBus as EvtBus, Evt};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, RwLock};
use tokio::time::Instant;

/// Safety cap for a local single-user gateway; hitting it signals a leak or
/// client bug, so new sessions are rejected (503) instead of evicting.
const MAX_SESSIONS: usize = 128;

/// 一个 MCP 会话：空闲时间 + 只属于它的目录变更通知通道。
struct SessionEntry {
    last_active: Instant,
    notify: broadcast::Sender<()>,
    profile_id: Option<String>,
}

#[derive(Clone)]
pub struct McpSessionContext {
    pub profile_id: Option<String>,
}

/// Tracks Streamable HTTP MCP sessions with idle-TTL expiry.
pub struct McpSessionStore {
    sessions: RwLock<HashMap<String, SessionEntry>>,
    forwarder_started: tokio::sync::OnceCell<()>,
}

impl McpSessionStore {
    pub fn new() -> Self {
        Self {
            sessions: RwLock::new(HashMap::new()),
            forwarder_started: tokio::sync::OnceCell::new(),
        }
    }

    /// Creates a session; `None` means the store is at capacity.
    #[cfg(test)]
    pub async fn create(&self) -> Option<String> {
        self.create_with_profile(None).await
    }

    pub async fn create_with_profile(&self, profile_id: Option<String>) -> Option<String> {
        let mut sessions = self.sessions.write().await;
        if sessions.len() >= MAX_SESSIONS {
            return None;
        }
        let id = uuid::Uuid::new_v4().to_string();
        let (notify, _) = broadcast::channel(8);
        sessions.insert(
            id.clone(),
            SessionEntry {
                last_active: Instant::now(),
                notify,
                profile_id,
            },
        );
        Some(id)
    }

    /// Returns true (refreshing liveness) when the session exists and has been
    /// idle for less than `ttl`; expired entries are dropped on sight.
    pub async fn validate_and_touch(&self, session_id: &str, ttl: Duration) -> bool {
        self.validate_and_touch_context(session_id, ttl)
            .await
            .is_some()
    }

    pub async fn validate_and_touch_context(
        &self,
        session_id: &str,
        ttl: Duration,
    ) -> Option<McpSessionContext> {
        let mut sessions = self.sessions.write().await;
        match sessions.get_mut(session_id) {
            Some(entry) if entry.last_active.elapsed() <= ttl => {
                entry.last_active = Instant::now();
                Some(McpSessionContext {
                    profile_id: entry.profile_id.clone(),
                })
            }
            Some(_) => {
                sessions.remove(session_id);
                None
            }
            None => None,
        }
    }

    pub async fn remove(&self, session_id: &str) -> bool {
        self.sessions.write().await.remove(session_id).is_some()
    }

    /// Drops sessions idle beyond `ttl`; returns how many were removed.
    pub async fn sweep_expired(&self, ttl: Duration) -> usize {
        let mut sessions = self.sessions.write().await;
        let before = sessions.len();
        sessions.retain(|_, entry| entry.last_active.elapsed() <= ttl);
        before - sessions.len()
    }

    /// 订阅这个会话自己的通知通道。会话不存在时返回 None。
    pub async fn subscribe(&self, session_id: &str) -> Option<broadcast::Receiver<()>> {
        self.sessions
            .read()
            .await
            .get(session_id)
            .map(|entry| entry.notify.subscribe())
    }

    /// 把目录类事件转成会话通知。只在第一次调用时启动转发任务。
    pub async fn ensure_event_forwarder(self: &Arc<Self>, event_bus: Arc<EvtBus>) {
        if self.forwarder_started.set(()).is_err() {
            return;
        }
        let store = Arc::clone(self);
        let mut events = event_bus.subscribe();
        tokio::spawn(async move {
            while let Ok(event) = events.recv().await {
                match event {
                    Evt::ProfileActivated { .. } => store.notify_unbound().await,
                    event if affects_tool_list(&event) => store.notify_all().await,
                    _ => {}
                }
            }
        });
    }

    async fn notify_all(&self) {
        let sessions = self.sessions.read().await;
        for entry in sessions.values() {
            let _ = entry.notify.send(());
        }
    }

    async fn notify_unbound(&self) {
        let sessions = self.sessions.read().await;
        for entry in sessions.values().filter(|entry| entry.profile_id.is_none()) {
            let _ = entry.notify.send(());
        }
    }

    #[cfg(test)]
    pub async fn len(&self) -> usize {
        self.sessions.read().await.len()
    }
}

fn affects_tool_list(event: &Evt) -> bool {
    matches!(
        event,
        Evt::ServerTools { .. }
            | Evt::ServerStatus { .. }
            | Evt::ProfileActivated { .. }
            | Evt::ToolsChanged { .. }
    )
}

impl Default for McpSessionStore {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEST_TTL: Duration = Duration::from_secs(60 * 60);

    #[tokio::test]
    async fn create_validate_and_remove_session() {
        let store = McpSessionStore::new();
        let id = store.create().await.expect("session created");
        assert!(store.validate_and_touch(&id, TEST_TTL).await);
        assert!(store.remove(&id).await);
        assert!(!store.validate_and_touch(&id, TEST_TTL).await);
    }

    #[tokio::test(start_paused = true)]
    async fn expired_session_fails_validation_and_is_dropped() {
        let store = McpSessionStore::new();
        let id = store.create().await.expect("session created");
        tokio::time::advance(TEST_TTL + Duration::from_secs(1)).await;
        assert!(!store.validate_and_touch(&id, TEST_TTL).await);
        assert_eq!(store.len().await, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn sweep_expired_removes_only_idle_sessions() {
        let store = McpSessionStore::new();
        let idle = store.create().await.expect("session created");
        store.create().await.expect("second session created");
        tokio::time::advance(TEST_TTL + Duration::from_secs(1)).await;
        // Refresh the second session so only the first one is idle.
        let mut sessions = store.sessions.write().await;
        let keys: Vec<String> = sessions.keys().cloned().collect();
        for key in keys {
            if key != idle {
                if let Some(entry) = sessions.get_mut(&key) {
                    entry.last_active = Instant::now();
                }
            }
        }
        drop(sessions);

        assert_eq!(store.sweep_expired(TEST_TTL).await, 1);
        assert_eq!(store.len().await, 1);
    }

    #[tokio::test]
    async fn create_returns_none_at_capacity() {
        let store = McpSessionStore::new();
        for _ in 0..MAX_SESSIONS {
            store
                .create()
                .await
                .expect("sessions below capacity should be created");
        }
        assert!(store.create().await.is_none());
        assert_eq!(store.len().await, MAX_SESSIONS);
    }
}
