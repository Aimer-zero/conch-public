use super::{objects, text, Related};
use serde_json::Value;

/// Only credential source types and the controller's public workload references belong in this view.
pub(super) fn projection(
    spec: &Value,
    status: &Value,
) -> ([String; 3], Vec<(&'static str, String)>, bool) {
    let sources = [
        "secretTargetRef",
        "configMapTargetRef",
        "env",
        "podIdentity",
        "boundServiceAccountToken",
        "awsSecretManager",
        "azureKeyVault",
        "azureServicePrincipal",
        "gcpSecretManager",
        "hashiCorpVault",
        "oauth2",
        "filePath",
    ]
    .into_iter()
    .filter(|key| match &spec[*key] {
        Value::Array(entries) => !entries.is_empty(),
        Value::Object(_) => true,
        Value::String(value) => !value.is_empty(),
        _ => false,
    })
    .collect::<Vec<_>>()
    .join(", ");
    let scalers = text(&status["scaledobjects"]);
    let jobs = text(&status["scaledjobs"]);
    (
        [sources.clone(), scalers.into(), jobs.into()],
        vec![
            ("认证来源", sources),
            ("ScaledObjects", scalers.into()),
            ("ScaledJobs", jobs.into()),
        ],
        false,
    )
}

pub(super) fn references(spec: &Value, namespace: &str) -> Vec<Related> {
    let mut references = Vec::new();
    for trigger in objects(&spec["triggers"]) {
        let reference = &trigger["authenticationRef"];
        let (kind, scope) = match reference["kind"].as_str().unwrap_or("") {
            "" | "TriggerAuthentication" if !namespace.is_empty() => {
                ("TriggerAuthentication", namespace)
            }
            "ClusterTriggerAuthentication" => ("ClusterTriggerAuthentication", ""),
            _ => continue,
        };
        let name = text(&reference["name"]);
        if name.is_empty() || name.len() > 253 || !name.split('.').all(crate::kube::label) {
            continue;
        }
        let link = Related {
            kind: kind.into(),
            name: name.into(),
            namespace: scope.into(),
            uid: String::new(),
        };
        if !references.contains(&link) {
            references.push(link);
        }
    }
    references
}
