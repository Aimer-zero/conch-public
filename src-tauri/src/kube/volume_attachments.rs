use super::{
    aks, continuation, label, list, object_actions::read_object, resource_version, text, Page,
    PodRef, Scope, PAGE,
};
use chrono::DateTime;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::State;

pub(super) const ATTACHMENTS_PATH: &str = "/apis/storage.k8s.io/v1/volumeattachments";

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum VolumeTarget {
    Claim,
    Volume,
}

#[derive(Serialize)]
struct VolumeError {
    message: String,
    time: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Attachment {
    name: String,
    uid: String,
    node: String,
    driver: String,
    attached: bool,
    detaching: bool,
    predates_volume: bool,
    attach_error: Option<VolumeError>,
    detach_error: Option<VolumeError>,
}

#[derive(Serialize)]
pub struct VolumeAttachments {
    volume: Option<PodRef>,
    #[serde(flatten)]
    page: Page<Attachment>,
}

fn claim_binding_matches(claim: &Value, volume: &Value) -> bool {
    let meta = &claim["metadata"];
    let reference = &volume["spec"]["claimRef"];
    claim["spec"]["volumeName"] == volume["metadata"]["name"]
        && ["uid", "namespace", "name"]
            .iter()
            .all(|field| !text(&meta[*field]).is_empty() && reference[*field] == meta[*field])
}

async fn selected_volume(
    scope: &Scope,
    kind: VolumeTarget,
    target: &PodRef,
) -> Result<Option<Value>, String> {
    if matches!(kind, VolumeTarget::Volume) {
        return read_object(
            scope,
            &format!("/api/v1/persistentvolumes/{}", target.name),
            &target.name,
            Some(&target.uid),
            "",
        )
        .await
        .map(Some);
    }
    if !label(&scope.namespace) {
        return Err("请选择 PVC 的命名空间。".into());
    }
    let route = scope.collection_path("/api/v1", "persistentvolumeclaims")?;
    let claim = read_object(
        scope,
        &format!("{route}/{}", target.name),
        &target.name,
        Some(&target.uid),
        &scope.namespace,
    )
    .await?;
    let name = text(&claim["spec"]["volumeName"]);
    if name.is_empty() {
        return Ok(None);
    }
    if name.len() > 253 || !name.split('.').all(super::dns_fragment) {
        return Err("绑定卷名称无效。".into());
    }
    let volume = read_object(
        scope,
        &format!("/api/v1/persistentvolumes/{name}"),
        name,
        None,
        "",
    )
    .await?;
    if !claim_binding_matches(&claim, &volume) {
        return Err("PV 的绑定记录尚未指向此 PVC，请刷新后重试。".into());
    }
    Ok(Some(volume))
}

fn project_attachment(item: &Value, volume: &Value) -> Option<Attachment> {
    let meta = &item["metadata"];
    let spec = &item["spec"];
    let status = &item["status"];
    if spec["source"]["persistentVolumeName"] != volume["metadata"]["name"] {
        return None;
    }
    let timestamp = |value: &Value| DateTime::parse_from_rfc3339(text(value)).ok();
    let predates_volume = timestamp(&meta["creationTimestamp"])
        .zip(timestamp(&volume["metadata"]["creationTimestamp"]))
        .is_some_and(|(created, volume_created)| created < volume_created);
    let error = |key: &str| {
        let value = &status[key];
        value.is_object().then(|| VolumeError {
            message: text(&value["message"]).chars().take(1600).collect(),
            time: text(&value["time"]).into(),
        })
    };
    Some(Attachment {
        name: text(&meta["name"]).into(),
        uid: text(&meta["uid"]).into(),
        node: text(&spec["nodeName"]).into(),
        driver: text(&spec["attacher"]).into(),
        attached: status["attached"] == true,
        detaching: !meta["deletionTimestamp"].is_null(),
        predates_volume,
        attach_error: error("attachError"),
        detach_error: error("detachError"),
    })
}

#[tauri::command]
pub async fn kube_volume_attachments(
    scope: Scope,
    target: PodRef,
    kind: VolumeTarget,
    cursor: Option<String>,
    expected_volume: Option<PodRef>,
    profiles: State<'_, aks::Profiles>,
) -> Result<VolumeAttachments, String> {
    target
        .validate()
        .map_err(|_| "存储资源标识无效，请刷新列表。".to_string())?;
    let scope = scope.bind(&profiles)?;
    let selected = selected_volume(&scope, kind, &target).await?;
    let identity = |value: &Value| PodRef {
        name: text(&value["metadata"]["name"]).into(),
        uid: text(&value["metadata"]["uid"]).into(),
    };
    if (cursor.is_some() || expected_volume.is_some())
        && !selected
            .as_ref()
            .zip(expected_volume.as_ref())
            .is_some_and(|(volume, expected)| {
                volume["metadata"]["name"] == expected.name
                    && volume["metadata"]["uid"] == expected.uid
            })
    {
        return Err("绑定卷已变化，请重新读取附加状态。".into());
    }
    let Some(volume) = selected else {
        return Ok(VolumeAttachments {
            volume: None,
            page: Page {
                items: Vec::new(),
                limited: false,
                cursor: None,
                resource_version: None,
            },
        });
    };
    let path = format!("{ATTACHMENTS_PATH}?limit={PAGE}");
    let records = scope.list_pages_from(&path, cursor).await?;
    let current = selected_volume(&scope, kind, &target).await?;
    if !current.is_some_and(|value| value["metadata"]["uid"] == volume["metadata"]["uid"]) {
        return Err("绑定卷已变化，请重新读取附加状态。".into());
    }
    let cursor = continuation(&records);
    let mut items: Vec<_> = list(&records)?
        .iter()
        .filter_map(|item| project_attachment(item, &volume))
        .collect();
    items.sort_by(|a, b| a.node.cmp(&b.node).then_with(|| a.name.cmp(&b.name)));
    Ok(VolumeAttachments {
        volume: Some(identity(&volume)),
        page: Page {
            items,
            limited: cursor.is_some(),
            cursor,
            resource_version: resource_version(&records),
        },
    })
}
