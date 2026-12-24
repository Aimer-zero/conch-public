//! Structured in-app Notification Center registry.
//!
//! Shared across the desktop UI, Ask AI Functions socket (`conch.list_notifications`,
//! `conch.dismiss_notification`), background AI job updates, and MCP tools.

use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};
use tauri::{AppHandle, Emitter, Runtime, State};

const MAX_NOTIFICATIONS: usize = 200;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct NotificationItem {
    pub id: String,
    /// `"info" | "success" | "warning" | "error"`
    pub kind: String,
    pub title: String,
    pub message: String,
    pub created_at: String,
    pub read: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_link: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action_label: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PushNotificationInput {
    #[serde(default)]
    pub id: Option<String>,
    pub kind: String,
    pub title: String,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub action_link: Option<String>,
    #[serde(default)]
    pub action_label: Option<String>,
}

#[derive(Clone, Default)]
pub struct NotificationRegistry {
    items: Arc<Mutex<VecDeque<NotificationItem>>>,
}

fn normalize_kind(kind: &str) -> String {
    match kind.trim().to_ascii_lowercase().as_str() {
        "success" | "ok" => "success".into(),
        "warning" | "warn" => "warning".into(),
        "error" | "danger" => "error".into(),
        _ => "info".into(),
    }
}

fn new_notification_id() -> String {
    let mut buf = [0u8; 8];
    let _ = getrandom::fill(&mut buf);
    let mut hex = String::with_capacity(20);
    hex.push_str("ntf-");
    for b in buf {
        hex.push_str(&format!("{b:02x}"));
    }
    hex
}

impl NotificationRegistry {
    pub fn list(&self) -> Vec<NotificationItem> {
        self.items
            .lock()
            .map(|q| q.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn push_internal(&self, input: PushNotificationInput) -> NotificationItem {
        let id = input
            .id
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty() && v.len() <= 80)
            .unwrap_or_else(new_notification_id);
        let item = NotificationItem {
            id: id.clone(),
            kind: normalize_kind(&input.kind),
            title: input.title.chars().take(240).collect(),
            message: input.message.chars().take(1200).collect(),
            created_at: Utc::now().to_rfc3339(),
            read: false,
            source: input.source.map(|s| s.chars().take(80).collect()),
            action_link: input.action_link.map(|s| s.chars().take(512).collect()),
            action_label: input.action_label.map(|s| s.chars().take(80).collect()),
        };
        if let Ok(mut guard) = self.items.lock() {
            guard.retain(|existing| existing.id != id);
            guard.push_front(item.clone());
            while guard.len() > MAX_NOTIFICATIONS {
                guard.pop_back();
            }
        }
        item
    }

    pub fn push_and_emit<R: Runtime>(
        &self,
        app: &AppHandle<R>,
        input: PushNotificationInput,
    ) -> NotificationItem {
        let item = self.push_internal(input);
        let _ = app.emit("conch-notifications-updated", self.list());
        item
    }

    pub fn dismiss<R: Runtime>(&self, app: &AppHandle<R>, id: &str) -> bool {
        let removed = if let Ok(mut guard) = self.items.lock() {
            let before = guard.len();
            guard.retain(|item| item.id != id);
            guard.len() < before
        } else {
            false
        };
        if removed {
            let _ = app.emit("conch-notifications-updated", self.list());
        }
        removed
    }

    pub fn mark_all_read<R: Runtime>(&self, app: &AppHandle<R>) {
        if let Ok(mut guard) = self.items.lock() {
            for item in guard.iter_mut() {
                item.read = true;
            }
        }
        let _ = app.emit("conch-notifications-updated", self.list());
    }

    pub fn clear<R: Runtime>(&self, app: &AppHandle<R>) -> usize {
        let count = if let Ok(mut guard) = self.items.lock() {
            let n = guard.len();
            guard.clear();
            n
        } else {
            0
        };
        if count > 0 {
            let _ = app.emit("conch-notifications-updated", self.list());
        }
        count
    }
}

#[tauri::command]
pub fn notifications_list(state: State<'_, NotificationRegistry>) -> Vec<NotificationItem> {
    state.list()
}

#[tauri::command]
pub fn notifications_push(
    app: AppHandle,
    state: State<'_, NotificationRegistry>,
    input: PushNotificationInput,
) -> NotificationItem {
    state.push_and_emit(&app, input)
}

#[tauri::command]
pub fn notifications_dismiss(
    app: AppHandle,
    state: State<'_, NotificationRegistry>,
    id: String,
) -> bool {
    state.dismiss(&app, &id)
}

#[tauri::command]
pub fn notifications_mark_all_read(app: AppHandle, state: State<'_, NotificationRegistry>) {
    state.mark_all_read(&app);
}

#[tauri::command]
pub fn notifications_clear(app: AppHandle, state: State<'_, NotificationRegistry>) -> usize {
    state.clear(&app)
}
