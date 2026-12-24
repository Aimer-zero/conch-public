use super::*;
use std::collections::HashMap;

#[derive(Clone, PartialEq, Eq, Serialize)]
pub(super) struct Identity {
    kind: &'static str,
    namespace: String,
    name: String,
    uid: String,
    generation: u64,
}

#[derive(Clone, PartialEq, Eq)]
struct Source {
    kind: Kind,
    namespace: String,
    name: String,
}

impl Source {
    fn target(&self, value: &Value) -> Result<Identity, String> {
        let meta = &value["metadata"];
        let kind = match self.kind {
            Kind::FluxKustomizations => "Kustomization",
            Kind::FluxHelmReleases => "HelmRelease",
            Kind::FluxHelmCharts => "HelmChart",
            Kind::FluxHelmRepositories => "HelmRepository",
            Kind::FluxGitRepositories => "GitRepository",
            Kind::FluxOCIRepositories => "OCIRepository",
            Kind::FluxBuckets => "Bucket",
            _ => return Err("此类型没有可请求的来源控制器。".into()),
        };
        if value["kind"] != kind
            || text(&value["apiVersion"])
                .split_once('/')
                .map(|(group, _)| group)
                != self.kind.flux_group()
            || text(&meta["uid"]).is_empty()
            || !meta["deletionTimestamp"].is_null()
        {
            return Err(format!("{kind}/{} 身份已变化或正在删除。", self.name));
        }
        Ok(Identity {
            kind,
            namespace: self.namespace.clone(),
            name: self.name.clone(),
            uid: text(&meta["uid"]).into(),
            generation: meta["generation"]
                .as_u64()
                .ok_or("Flux 资源缺少 generation。")?,
        })
    }

    fn from_ref(value: &Value, default_ns: &str) -> Result<Self, String> {
        let kind = match text(&value["kind"]) {
            "GitRepository" => Kind::FluxGitRepositories,
            "OCIRepository" => Kind::FluxOCIRepositories,
            "Bucket" => Kind::FluxBuckets,
            "HelmRepository" => Kind::FluxHelmRepositories,
            "HelmChart" => Kind::FluxHelmCharts,
            other => return Err(format!("来源类型 {other} 不支持主动调和。")),
        };
        if let Some(api) = value["apiVersion"].as_str().filter(|s| !s.is_empty()) {
            if api.split_once('/').map(|(group, _)| group) != kind.flux_group() {
                return Err("来源的 API 组与资源类型不一致。".into());
            }
        }
        let ns = value["namespace"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or(default_ns);
        Ok(Self {
            kind,
            namespace: ns.into(),
            name: text(&value["name"]).into(),
        })
    }
}

struct Step {
    source: Source,
    identity: Identity,
    version: String,
    flux: FluxStatus,
    current_ready: bool,
    passive: bool,
}

struct GeneratedChart {
    release: String,
    namespace: String,
    source: Source,
}

fn next_source(
    source: &Source,
    value: &Value,
) -> Result<(Option<Source>, Option<GeneratedChart>), String> {
    let spec = &value["spec"];
    let next = match source.kind {
        Kind::FluxHelmReleases if spec["chartRef"].is_object() => {
            Source::from_ref(&spec["chartRef"], &source.namespace)?
        }
        Kind::FluxHelmReleases => {
            let (ns, name) = text(&value["status"]["helmChart"])
                .split_once('/')
                .ok_or("Helm 控制器尚未记录生成的 HelmChart。")?;
            let expected =
                Source::from_ref(&spec["chart"]["spec"]["sourceRef"], &source.namespace)?;
            return Ok((
                Some(Source {
                    kind: Kind::FluxHelmCharts,
                    namespace: ns.into(),
                    name: name.into(),
                }),
                Some(GeneratedChart {
                    release: source.name.clone(),
                    namespace: source.namespace.clone(),
                    source: expected,
                }),
            ));
        }
        Kind::FluxKustomizations | Kind::FluxHelmCharts => {
            Source::from_ref(&spec["sourceRef"], &source.namespace)?
        }
        _ => return Ok((None, None)),
    };
    let supported = match source.kind {
        Kind::FluxHelmReleases => {
            matches!(next.kind, Kind::FluxOCIRepositories | Kind::FluxHelmCharts)
        }
        Kind::FluxHelmCharts => matches!(
            next.kind,
            Kind::FluxHelmRepositories | Kind::FluxGitRepositories | Kind::FluxBuckets
        ),
        Kind::FluxKustomizations => matches!(
            next.kind,
            Kind::FluxGitRepositories | Kind::FluxOCIRepositories | Kind::FluxBuckets
        ),
        _ => false,
    };
    if !supported {
        return Err("Flux 对象引用了不兼容的来源类型。".into());
    }
    Ok((Some(next), None))
}

async fn read_path(scope: &Scope, root: Kind, target: &PodRef) -> Result<Vec<Step>, String> {
    if !matches!(root, Kind::FluxKustomizations | Kind::FluxHelmReleases) {
        return Err("请选择 Kustomization 或 HelmRelease。".into());
    }
    target.validate()?;
    let mut source = Source {
        kind: root,
        name: target.name.clone(),
        namespace: scope.namespace.clone(),
    };
    let mut generated: Option<GeneratedChart> = None;
    let mut steps = Vec::new();
    loop {
        if steps.len() >= 3 {
            return Err("Flux 来源链超过支持的长度或存在循环引用。".into());
        }
        if !crate::kube::label(&source.namespace) {
            return Err("Flux 来源的命名空间无效。".into());
        }
        let local = Scope {
            namespace: source.namespace.clone(),
            ..scope.clone()
        };
        let path = object_path(&local, source.kind, &source.name).await?;
        let live = read_object(
            &local,
            &path,
            &source.name,
            steps.is_empty().then_some(target.uid.as_str()),
            &source.namespace,
        )
        .await?;
        let identity = source.target(&live)?;
        let (next, expected) = next_source(&source, &live)?;
        if let Some(chart) = generated.take() {
            let labels = &live["metadata"]["labels"];
            if labels["helm.toolkit.fluxcd.io/name"] != chart.release
                || labels["helm.toolkit.fluxcd.io/namespace"] != chart.namespace
                || next.as_ref() != Some(&chart.source)
            {
                return Err("生成的 HelmChart 与当前 HelmRelease 来源不一致，请刷新。".into());
            }
        }
        let ready = live["status"]["conditions"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|c| c["type"] == "Ready");
        let generation = ready
            .and_then(|c| c["observedGeneration"].as_u64())
            .or(live["status"]["observedGeneration"].as_u64());
        let current_ready = generation == Some(identity.generation);
        let passive = source.kind == Kind::FluxHelmRepositories && live["spec"]["type"] == "oci";
        let version = text(&live["metadata"]["resourceVersion"]).to_owned();
        if version.is_empty() {
            return Err("资源缺少 resourceVersion，请刷新。".into());
        }
        steps.push(Step {
            source,
            identity,
            version,
            flux: flux_status(&live),
            current_ready,
            passive,
        });
        let Some(next) = next else { break };
        source = next;
        generated = expected;
    }
    steps.reverse();
    Ok(steps)
}

pub(super) struct Slot {
    id: u64,
    expires: Instant,
    plan: Option<PathPlan>,
}
pub(super) type PathPlans = Mutex<HashMap<String, Slot>>;

struct PathPlan {
    deadline: Instant,
    scope: Scope,
    fingerprint: u64,
    root: Kind,
    target: PodRef,
    identities: Vec<(Identity, bool)>,
    requests: Vec<Option<String>>,
}

#[derive(Serialize)]
pub struct FluxPathPreview {
    id: u64,
    steps: Vec<PathItem>,
}
#[derive(Serialize)]
struct PathItem {
    #[serde(flatten)]
    identity: Identity,
    passive: bool,
    notices: Vec<String>,
}
#[derive(Serialize)]
pub struct FluxPathProgress {
    ready: usize,
    submitted: usize,
    done: bool,
}

async fn stage(
    scope: &Scope,
    item: &Step,
    plans: &Plans,
    fingerprint: u64,
) -> Result<(Prepared, Preview), String> {
    let local = Scope {
        namespace: item.identity.namespace.clone(),
        ..scope.clone()
    };
    let object = PodRef {
        name: item.identity.name.clone(),
        uid: item.identity.uid.clone(),
    };
    let (plan, preview) = prepare(
        local,
        item.source.kind,
        object,
        Some(&item.version),
        Action::FluxReconcile,
        plans,
        None,
        None,
    )
    .await
    .map_err(|message| {
        format!(
            "{} {}/{}：{message}",
            item.identity.kind, item.identity.namespace, item.identity.name
        )
    })?;
    if plan.config_fingerprint != fingerprint {
        return Err("连接配置已变化，请重新预览。".into());
    }
    Ok((plan, preview))
}

#[tauri::command]
pub async fn kube_flux_path_prepare(
    window: tauri::WebviewWindow,
    scope: Scope,
    kind: Kind,
    target: PodRef,
    profiles: State<'_, aks::Profiles>,
    plans: State<'_, Plans>,
) -> Result<FluxPathPreview, String> {
    let id = plans.id.fetch_add(1, Ordering::Relaxed) + 1;
    let scope = scope.bind(&profiles)?;
    let fingerprint = scope.preview_config().await?;
    let path = read_path(&scope, kind, &target).await?;
    let mut steps = Vec::new();
    let mut identities = Vec::new();
    for item in path {
        let notices = if item.passive {
            vec!["此 OCI 仓库用于提供连接配置，HelmChart 控制器负责拉取。".into()]
        } else {
            stage(&scope, &item, &plans, fingerprint).await?.1.notices
        };
        identities.push((item.identity.clone(), item.passive));
        steps.push(PathItem {
            identity: item.identity,
            passive: item.passive,
            notices,
        });
    }
    scope.verify_source(&profiles)?;
    scope.verify_config(fingerprint)?;
    let mut slots = plans.flux_path.lock().map_err(|e| e.to_string())?;
    slots.retain(|_, s| s.expires > Instant::now());
    if slots
        .get(window.label())
        .is_some_and(|s| s.id > id || s.plan.is_none())
    {
        return Err("已有步骤正在处理，请稍后重试。".into());
    }
    slots.insert(
        window.label().into(),
        Slot {
            id,
            expires: Instant::now() + Duration::from_secs(180),
            plan: Some(PathPlan {
                deadline: Instant::now() + Duration::from_secs(1800),
                scope,
                fingerprint,
                root: kind,
                target,
                identities,
                requests: Vec::new(),
            }),
        },
    );
    Ok(FluxPathPreview { id, steps })
}

fn acknowledged(step: &Step, request: &str) -> Result<bool, String> {
    if step.flux.suspended || step.flux.requested_at != request {
        return Err(format!(
            "{}/{} 被暂停或调和请求已被替换。",
            step.identity.kind, step.identity.name
        ));
    }
    if step.flux.handled_at != request || !step.current_ready {
        return Ok(false);
    }
    if step.flux.ready == "False" {
        return Err(format!(
            "{} {}/{} 调和失败：{} {}",
            step.identity.kind,
            step.identity.namespace,
            step.identity.name,
            step.flux.reason,
            step.flux.message
        ));
    }
    Ok(!step.flux.reconciling && step.flux.ready == "True")
}

async fn advance(
    plan: &mut PathPlan,
    profiles: &aks::Profiles,
    plans: &Plans,
    store: &Mutex<crate::store::Store>,
) -> Result<FluxPathProgress, String> {
    plan.scope.verify_source(profiles)?;
    plan.scope.verify_config(plan.fingerprint)?;
    let steps = read_path(&plan.scope, plan.root, &plan.target).await?;
    if !steps
        .iter()
        .map(|s| (&s.identity, s.passive))
        .eq(plan.identities.iter().map(|(id, passive)| (id, *passive)))
    {
        return Err("资源身份、来源引用或配置版本已变化，请重新预览。".into());
    }
    for (index, request) in plan.requests.iter().enumerate() {
        if let Some(request) = request {
            if !acknowledged(&steps[index], request)? {
                return Ok(FluxPathProgress {
                    ready: index,
                    submitted: plan.requests.len(),
                    done: false,
                });
            }
        }
    }
    let mut ready = plan.requests.len();
    while steps.get(ready).is_some_and(|s| s.passive) {
        plan.requests.push(None);
        ready += 1;
    }
    if let Some(item) = steps.get(ready) {
        let (prepared, _) = stage(&plan.scope, item, plans, plan.fingerprint).await?;
        let intended = prepared
            .data
            .as_deref()
            .and_then(|data| serde_json::from_slice::<Value>(data).ok())
            .and_then(|value| {
                value["metadata"]["annotations"][FLUX_REQUEST]
                    .as_str()
                    .map(str::to_owned)
            })
            .filter(|stamp| !stamp.is_empty())
            .ok_or("来源链缺少调和请求标识。")?;
        let result = commit::commit(prepared, profiles, store, None).await?;
        let request = result
            .reconcile_request
            .filter(|s| !s.is_empty())
            .ok_or("控制器请求标识未返回，请检查当前对象。")?;
        if request != intended {
            return Err("API 返回了不同的请求标识，请检查此步骤。".into());
        }
        plan.requests.push(Some(request));
    }
    Ok(FluxPathProgress {
        ready,
        submitted: plan.requests.len(),
        done: ready == steps.len(),
    })
}

#[tauri::command]
pub async fn kube_flux_path_advance(
    window: tauri::WebviewWindow,
    id: u64,
    profiles: State<'_, aks::Profiles>,
    plans: State<'_, Plans>,
    store: State<'_, Mutex<crate::store::Store>>,
) -> Result<FluxPathProgress, String> {
    let key = window.label();
    let mut plan = {
        let mut slots = plans.flux_path.lock().map_err(|e| e.to_string())?;
        let slot = slots
            .get_mut(key)
            .filter(|s| s.id == id && s.expires > Instant::now())
            .ok_or("来源链预览已过期，请核对已处理步骤后重试。")?;
        slot.plan.take().ok_or("该步骤正在处理。")?
    };
    let result = advance(&mut plan, &profiles, &plans, &store).await;
    let mut slots = plans.flux_path.lock().map_err(|e| e.to_string())?;
    if let Some(slot) = slots.get_mut(key).filter(|s| s.id == id) {
        if result.as_ref().is_ok_and(|p| !p.done) {
            slot.expires = plan.deadline.min(Instant::now() + Duration::from_secs(180));
            slot.plan = Some(plan);
        } else {
            slots.remove(key);
        }
    }
    result
}
