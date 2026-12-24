//! Selector-matched PodDisruptionBudget (PDB) impact analysis for Pod Evict and Node Drain.

use crate::kube::{controller, text};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PdbImpact {
    pub name: String,
    pub namespace: String,
    pub disruptions_allowed: i64,
    pub current_healthy: i64,
    pub desired_healthy: i64,
    pub expected_pods: i64,
    pub matched_pods: usize,
    pub blocked: bool,
    pub reason: String,
}

/// Evaluates a Kubernetes `LabelSelector` (`matchLabels` + `matchExpressions`) against Pod labels.
/// - A `null` / missing selector matches nothing.
/// - An empty object selector `{}` matches all Pods in the PDB's namespace.
pub(super) fn selector_matches(selector: &Value, labels: &Value) -> bool {
    if !selector.is_object() {
        return false;
    }
    let label_map = labels.as_object();

    if let Some(match_labels) = selector["matchLabels"].as_object() {
        for (key, expected) in match_labels {
            let Some(expected_val) = expected.as_str() else {
                return false;
            };
            let actual = label_map.and_then(|m| m.get(key)).and_then(Value::as_str);
            if actual != Some(expected_val) {
                return false;
            }
        }
    }

    if let Some(expressions) = selector["matchExpressions"].as_array() {
        for expr in expressions {
            let key = text(&expr["key"]);
            if key.is_empty() {
                return false;
            }
            let operator = text(&expr["operator"]);
            let has_key = label_map.is_some_and(|m| m.contains_key(key));
            let actual = label_map.and_then(|m| m.get(key)).and_then(Value::as_str);
            let values = expr["values"].as_array();
            let in_values = |val: &str| {
                values.is_some_and(|arr| arr.iter().any(|item| item.as_str() == Some(val)))
            };

            let matched = match operator {
                "In" => actual.is_some_and(in_values),
                "NotIn" => actual.is_none_or(|val| !in_values(val)),
                "Exists" => has_key,
                "DoesNotExist" => !has_key,
                _ => false,
            };
            if !matched {
                return false;
            }
        }
    }

    true
}

pub(super) fn analyze_pdb_impacts(pdbs: &[Value], pods: &[Value]) -> Vec<PdbImpact> {
    let refs: Vec<&Value> = pods.iter().collect();
    analyze_pdb_impacts_refs(pdbs, &refs)
}

pub(super) fn analyze_pdb_impacts_refs(pdbs: &[Value], pods: &[&Value]) -> Vec<PdbImpact> {
    let mut impacts = Vec::new();
    for pdb in pdbs {
        let namespace = text(&pdb["metadata"]["namespace"]);
        let name = text(&pdb["metadata"]["name"]);
        if name.is_empty() {
            continue;
        }
        let selector = &pdb["spec"]["selector"];
        let matched_pods = pods
            .iter()
            .filter(|pod| {
                text(&pod["metadata"]["namespace"]) == namespace
                    && selector_matches(selector, &pod["metadata"]["labels"])
            })
            .count();
        if matched_pods == 0 {
            continue;
        }
        let status = &pdb["status"];
        let disruptions_allowed = status["disruptionsAllowed"].as_i64().unwrap_or(0);
        let current_healthy = status["currentHealthy"].as_i64().unwrap_or(0);
        let desired_healthy = status["desiredHealthy"].as_i64().unwrap_or(0);
        let expected_pods = status["expectedPods"].as_i64().unwrap_or(0);
        let blocked = disruptions_allowed <= 0 || (matched_pods as i64) > disruptions_allowed;
        let reason = if disruptions_allowed <= 0 {
            format!(
                "当前允许中断数为 {disruptions_allowed}（健康 {current_healthy}/{desired_healthy}），将阻塞 {matched_pods} 个匹配 Pod 的驱逐。"
            )
        } else if (matched_pods as i64) > disruptions_allowed {
            format!(
                "待驱逐 {matched_pods} 个匹配 Pod 超过当前允许中断数 {disruptions_allowed}（健康 {current_healthy}/{desired_healthy}），驱逐可能阻塞等待重建就绪。"
            )
        } else {
            format!(
                "匹配 {matched_pods} 个 Pod，当前允许中断数 {disruptions_allowed}（健康 {current_healthy}/{desired_healthy}）。"
            )
        };
        impacts.push(PdbImpact {
            name: name.to_owned(),
            namespace: namespace.to_owned(),
            disruptions_allowed,
            current_healthy,
            desired_healthy,
            expected_pods,
            matched_pods,
            blocked,
            reason,
        });
    }
    impacts.sort_by(|a, b| {
        b.blocked
            .cmp(&a.blocked)
            .then_with(|| a.namespace.cmp(&b.namespace))
            .then_with(|| a.name.cmp(&b.name))
    });
    impacts
}

pub(super) struct DrainClassification<'a> {
    pub(super) evictable_pods: Vec<&'a Value>,
    pub(super) daemonset_count: usize,
    pub(super) standalone_pods: Vec<String>,
}

/// Classifies active pods on a node for Drain PDB matching and risk notices:
/// - Skips terminal pods (`Succeeded`/`Failed`) and static mirror pods.
/// - Counts and excludes DaemonSet pods (`--ignore-daemonsets`).
/// - Identifies standalone/unmanaged pods without a controller ownerReference.
pub(super) fn classify_drain_pods(pods: &[Value]) -> DrainClassification<'_> {
    let mut evictable_pods = Vec::new();
    let mut daemonset_count = 0usize;
    let mut standalone_pods = Vec::new();
    for pod in pods {
        let phase = text(&pod["status"]["phase"]);
        if matches!(phase, "Succeeded" | "Failed") {
            continue;
        }
        let is_mirror = pod["metadata"]["annotations"]["kubernetes.io/config.mirror"]
            .as_str()
            .is_some_and(|v| !v.is_empty());
        if is_mirror {
            continue;
        }
        let owner = controller(pod);
        if owner.is_some_and(|o| text(&o["kind"]) == "DaemonSet") {
            daemonset_count += 1;
            continue;
        }
        if owner.is_none() {
            standalone_pods.push(format!(
                "{}/{}",
                text(&pod["metadata"]["namespace"]),
                text(&pod["metadata"]["name"])
            ));
        }
        evictable_pods.push(pod);
    }
    DrainClassification {
        evictable_pods,
        daemonset_count,
        standalone_pods,
    }
}
