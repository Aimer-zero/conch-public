use std::sync::Mutex;

#[cfg(target_os = "macos")]
use crate::kube::windows::{decode_log_query_link, log_comparison_reference, portable_log_query, rollout_review_reference};
#[cfg(target_os = "macos")]
use tauri::{AppHandle, Emitter, Manager};
use tauri::{Runtime, State};

#[cfg(target_os = "macos")]
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum WorkspaceLink {
    Incident { id: String },
    LogQuery { text: String },
    RolloutReview { reference: Box<crate::kube::windows::RolloutReviewReference> },
    LogComparison { reference: Box<crate::kube::windows::LogComparisonReference> },
    Resource {
        cluster: String,
        #[serde(rename = "resourceType")]
        resource_type: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        namespace: Option<String>,
        name: String,
    },
    View {
        #[serde(skip_serializing_if = "Option::is_none")]
        cluster: Option<String>,
        section: String,
    },
}

#[cfg(not(target_os = "macos"))]
#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) enum WorkspaceLink {}

#[derive(Default)]
pub struct Incoming(Mutex<Vec<WorkspaceLink>>);

impl Incoming {
    #[cfg(target_os = "macos")]
    fn enqueue(&self, urls: &[tauri::Url]) -> bool {
        let Ok(mut pending) = self.0.lock() else {
            return false;
        };
        let mut valid = false;
        for link in urls.iter().filter_map(workspace_link) {
            valid = true;
            if pending.len() < 32 && !pending.contains(&link) {
                pending.push(link);
            }
        }
        valid
    }

    fn take(&self) -> Vec<WorkspaceLink> {
        self.0.lock()
            .map(|mut pending| std::mem::take(&mut *pending))
            .unwrap_or_default()
    }
}

fn valid_deep_link_token(value: &str, max_len: usize) -> bool {
    let trimmed = value.trim();
    !trimmed.is_empty()
        && trimmed.len() <= max_len
        && !trimmed.contains("..")
        && !trimmed.chars().any(char::is_control)
        && !trimmed.chars().any(|c| matches!(c, '<' | '>' | '"' | '\'' | '\\'))
}

/// Parses universal Conch deep-links:
/// - `conch://app/resource?cluster=<id>&type=<plural>&namespace=<ns>&name=<name>`
/// - `conch://app/view?cluster=<id>&section=<view>`
pub(crate) fn parse_resource_or_view_link(
    url: &tauri::Url,
) -> Option<crate::ai_tools::functions_socket::DeepLinkUiEvent> {
    if url.scheme() != "conch"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    if url.host_str()? != "app" {
        return None;
    }
    let mut params = std::collections::HashMap::<String, String>::new();
    for (k, v) in url.query_pairs() {
        params.insert(k.into_owned(), v.into_owned());
    }
    match url.path() {
        "/resource" => {
            let cluster = params.get("cluster")?.trim().to_string();
            let resource_type = params
                .get("type")
                .or_else(|| params.get("kind"))?
                .trim()
                .to_ascii_lowercase();
            let name = params.get("name")?.trim().to_string();
            let namespace = params
                .get("namespace")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            if !valid_deep_link_token(&cluster, 200)
                || !valid_deep_link_token(&resource_type, 80)
                || !valid_deep_link_token(&name, 253)
                || namespace
                    .as_deref()
                    .is_some_and(|ns| !valid_deep_link_token(ns, 253))
            {
                return None;
            }
            Some(crate::ai_tools::functions_socket::DeepLinkUiEvent {
                kind: "resource".into(),
                cluster: Some(cluster),
                resource_type: Some(resource_type),
                namespace,
                name: Some(name),
                section: None,
            })
        }
        "/view" => {
            let section = params.get("section")?.trim().to_string();
            let cluster = params
                .get("cluster")
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let name = params
                .get("name")
                .or_else(|| params.get("jobId"))
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            if !valid_deep_link_token(&section, 80)
                || cluster
                    .as_deref()
                    .is_some_and(|c| !valid_deep_link_token(c, 200))
                || name
                    .as_deref()
                    .is_some_and(|n| !valid_deep_link_token(n, 253))
            {
                return None;
            }
            Some(crate::ai_tools::functions_socket::DeepLinkUiEvent {
                kind: "view".into(),
                cluster,
                resource_type: None,
                namespace: None,
                name,
                section: Some(section),
            })
        }
        _ => None,
    }
}

#[cfg(target_os = "macos")]
fn workspace_link(url: &tauri::Url) -> Option<WorkspaceLink> {
    if let Some(ev) = parse_resource_or_view_link(url) {
        return match ev.kind.as_str() {
            "resource" => Some(WorkspaceLink::Resource {
                cluster: ev.cluster?,
                resource_type: ev.resource_type?,
                namespace: ev.namespace,
                name: ev.name?,
            }),
            "view" => Some(WorkspaceLink::View {
                cluster: ev.cluster,
                section: ev.section?,
            }),
            _ => None,
        };
    }
    if url.scheme() != "conch"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let payload = url.path().strip_prefix('/')?;
    match url.host_str()? {
        "incident" if payload.len() == 32 && payload.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) => {
            Some(WorkspaceLink::Incident { id: payload.into() })
        }
        "log-query" => {
            let text = decode_log_query_link(payload).ok()?;
            portable_log_query(&text, 0).ok()?;
            Some(WorkspaceLink::LogQuery { text })
        }
        "rollout-review" => {
            let text = decode_log_query_link(payload).ok()?;
            Some(WorkspaceLink::RolloutReview { reference: Box::new(rollout_review_reference(&text)?) })
        }
        "log-comparison" => {
            let text = decode_log_query_link(payload).ok()?;
            Some(WorkspaceLink::LogComparison { reference: Box::new(log_comparison_reference(&text)?) })
        }
        _ => None,
    }
}

#[cfg(target_os = "macos")]
pub fn receive<R: Runtime>(app: &AppHandle<R>, urls: &[tauri::Url]) -> bool {
    if !app.state::<Incoming>().enqueue(urls) {
        return false;
    }
    let _ = app.emit_to("main", "kube-link-available", ());
    true
}

#[tauri::command]
pub(crate) fn take_kubernetes_links<R: Runtime>(
    window: tauri::WebviewWindow<R>,
    incoming: State<'_, Incoming>,
) -> Vec<WorkspaceLink> {
    if window.label() != "main" {
        return Vec::new();
    }
    incoming.take()
}
