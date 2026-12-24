use super::{aks::Profiles, json, label, text, ConfigSnapshot, PodRef, Scope};
use crate::pty::{KubeTerminalTarget, SessionManager, WindowTerminalStart};
use serde::Serialize;
use serde_json::{json, Value};
use std::{collections::HashMap, path::PathBuf, sync::{atomic::{AtomicU64, Ordering}, Mutex}, time::{Duration, Instant}};
use tauri::{ipc::Channel, Emitter, Manager, State, WebviewWindow};

const LIFETIME: u64 = 1800;
const LIMIT: usize = 1024 * 1024;
#[derive(Default)]
pub struct Plans { next: AtomicU64, entries: Mutex<HashMap<u64, Plan>> }
struct Plan { owner: String, scope: Scope, fingerprint: u64, target: PodRef, object: Value, expires: Instant }
#[derive(Serialize)]
pub struct Preview { id: u64, name: String, manifest: String }
#[derive(Clone, Serialize)]
pub struct Status { phase: &'static str, message: String, name: String, uid: String, namespace: String }

#[derive(Clone, Serialize)]
pub(crate) struct Terminal { pub node: PodRef, pub job: PodRef, pub image: String }

fn send_status(app: &tauri::AppHandle, channel: &Channel<Status>, sid: &str, status: &Status) {
    let _ = channel.send(status.clone());
    let _ = app.emit(&format!("node-shell://{sid}"), status);
}

pub(crate) async fn verify_transfer(scope: &Scope, target: &Terminal, pod: &PodRef) -> Result<(), String> {
    node(scope, &target.node).await?;
    let job = json(&scope.get_api(&format!("/apis/batch/v1/namespaces/{}/jobs/{}", scope.namespace, target.job.name), LIMIT).await?)?;
    let current = pod.current_raw(scope).await?;
    if !transfer_matches(target, &job, &current) {
        return Err("节点辅助任务已结束或身份已变化，原终端未移动。".into());
    }
    Ok(())
}

fn transfer_matches(target: &Terminal, job: &Value, pod: &Value) -> bool {
    job["metadata"]["uid"] == target.job.uid && job["metadata"]["deletionTimestamp"].is_null()
        && pod["spec"]["nodeName"] == target.node.name && pod["metadata"]["deletionTimestamp"].is_null()
        && pod["metadata"]["ownerReferences"].as_array().is_some_and(|owners| owners.iter().any(|owner|
            owner["kind"] == "Job" && owner["uid"] == target.job.uid && owner["controller"] == true))
        && pod["status"]["containerStatuses"].as_array().is_some_and(|containers| containers.iter().any(|container|
            container["name"] == "shell" && container["state"]["running"].is_object()))
}

fn manifest(target: &PodRef, namespace: &str, image: &str, token: &str) -> Result<Value, String> {
    if !label(namespace) || target.uid.is_empty() || target.uid.len() > 128 || target.name.len() > 253
        || !target.name.split('.').all(super::dns_fragment) || image.is_empty() || image.len() > 512
        || image.starts_with('-') || image.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("请选择有效的节点、命名空间和容器镜像。".into());
    }
    Ok(json!({"apiVersion":"batch/v1","kind":"Job","metadata":{"name":format!("conch-node-shell-{token}"),"namespace":namespace,
        "annotations":{"conch.cc/node-shell-token":token},"ownerReferences":[{"apiVersion":"v1","kind":"Node","name":target.name,"uid":target.uid}]},
        "spec":{"backoffLimit":0,"activeDeadlineSeconds":LIFETIME,"ttlSecondsAfterFinished":60,"template":{"spec":{
            "nodeName":target.name,"hostPID":true,"hostNetwork":true,"hostIPC":true,"automountServiceAccountToken":false,"restartPolicy":"Never",
            "terminationGracePeriodSeconds":1,"tolerations":[{"operator":"Exists"}],
            "containers":[{"name":"shell","image":image,"imagePullPolicy":"IfNotPresent","command":["/bin/sh","-c","sleep 1800"],
                "securityContext":{"privileged":true,"runAsUser":0},"resources":{"requests":{"cpu":"10m","memory":"16Mi"},"limits":{"cpu":"250m","memory":"128Mi"}}}]
        }}}}))
}

async fn node(scope: &Scope, target: &PodRef) -> Result<(), String> {
    let value = json(&scope.get_api(&format!("/api/v1/nodes/{}", target.name), LIMIT).await?)?;
    if text(&value["metadata"]["uid"]) != target.uid || !value["metadata"]["deletionTimestamp"].is_null() {
        return Err("节点已重建或正在删除，请重新选择。".into());
    }
    if value["status"]["nodeInfo"]["operatingSystem"] != "linux" {
        return Err("节点 Shell 当前要求 Linux 节点。".into());
    }
    Ok(())
}

async fn access(scope: &Scope) -> Result<(), String> {
    for (group, resource, verb, subresource) in [("batch", "jobs", "create", ""), ("batch", "jobs", "get", ""), ("batch", "jobs", "delete", ""),
        ("", "pods", "list", ""), ("", "pods", "get", ""), ("", "pods", "create", "exec")] {
        let data = serde_json::to_vec(&json!({"apiVersion":"authorization.k8s.io/v1","kind":"SelfSubjectAccessReview","spec":{"resourceAttributes":{
            "namespace":scope.namespace,"group":group,"resource":resource,"verb":verb,"subresource":subresource
        }}})).map_err(|e| e.to_string())?;
        let result = json(&scope.raw_request("create", "/apis/authorization.k8s.io/v1/selfsubjectaccessreviews", LIMIT, Some(&data), None).await?)?;
        if result["status"]["allowed"] != true { return Err(format!("当前账号缺少 {verb} {resource}{suffix} 权限，无法安全创建、连接和清理节点 Shell。", suffix=if subresource.is_empty() { String::new() } else { format!("/{subresource}") })); }
    }
    Ok(())
}

#[tauri::command]
pub async fn kube_node_shell_prepare(window: WebviewWindow, scope: Scope, target: PodRef, image: String, profiles: State<'_, Profiles>, plans: State<'_, Plans>) -> Result<Preview, String> {
    if window.label() != "main" && super::windows::window_token(window.label()).is_none() { return Err("请从 Kubernetes 工作台打开节点 Shell。".into()); }
    let nonce = tempfile::Builder::new().prefix("ns-").rand_bytes(24).tempdir().map_err(|e| e.to_string())?;
    let token = nonce.path().file_name().ok_or("无法生成辅助任务标识。")?.to_string_lossy().to_ascii_lowercase();
    let object = manifest(&target, &scope.namespace, &image, &token)?;
    let scope = scope.bind(&profiles)?;
    let fingerprint = scope.preview_config().await?;
    node(&scope, &target).await?;
    access(&scope).await?;
    let path = format!("/apis/batch/v1/namespaces/{}/jobs?dryRun=All", scope.namespace);
    let data = serde_json::to_vec(&object).map_err(|e| e.to_string())?;
    scope.raw_request("create", &path, LIMIT, Some(&data), Some(fingerprint)).await?;
    let preview = Preview { id: plans.next.fetch_add(1, Ordering::Relaxed) + 1, name: text(&object["metadata"]["name"]).into(),
        manifest: serde_json::to_string_pretty(&object).map_err(|e| e.to_string())? };
    let mut entries = plans.entries.lock().map_err(|e| e.to_string())?;
    entries.retain(|_, entry| entry.expires > Instant::now());
    if entries.len() >= 16 { return Err("待确认的节点 Shell 已达到上限，请稍后重试。".into()); }
    entries.insert(preview.id, Plan { owner: window.label().into(), scope, fingerprint, target, object, expires: Instant::now() + Duration::from_secs(120) });
    Ok(preview)
}

fn take(plans: &Plans, id: u64, owner: &str) -> Result<Plan, String> {
    let mut entries = plans.entries.lock().map_err(|e| e.to_string())?;
    if !entries.get(&id).is_some_and(|plan| plan.owner == owner && plan.expires > Instant::now()) { return Err("节点 Shell 预览已失效，请重新预览。".into()); }
    entries.remove(&id).ok_or_else(|| "节点 Shell 预览已失效。".into())
}

fn owned_job(value: &Value, expected: &Value) -> bool {
    value["metadata"]["name"] == expected["metadata"]["name"] && value["metadata"]["namespace"] == expected["metadata"]["namespace"]
        && value["metadata"]["annotations"]["conch.cc/node-shell-token"] == expected["metadata"]["annotations"]["conch.cc/node-shell-token"]
        && !text(&value["metadata"]["uid"]).is_empty()
}

async fn cleanup(scope: &Scope, path: &str, expected: &Value, uid: &str) -> Result<(), String> {
    let mut error = String::new();
    for attempt in 0..3 {
        if attempt > 0 { tokio::time::sleep(Duration::from_secs(1)).await; }
        let result = async {
            let bytes = match scope.get_api(path, LIMIT).await {
                Ok(bytes) => bytes,
                Err(e) if e.contains("(NotFound)") => return Ok(()),
                Err(e) => return Err(e),
            };
            let current = json(&bytes)?;
            if !owned_job(&current, expected) || !uid.is_empty() && text(&current["metadata"]["uid"]) != uid {
                return Err("同名辅助任务身份已变化，未删除该资源。".into());
            }
            let data = serde_json::to_vec(&json!({"apiVersion":"v1","kind":"DeleteOptions","propagationPolicy":"Background",
                "preconditions":{"uid":current["metadata"]["uid"]}})).map_err(|e| e.to_string())?;
            scope.raw_request("delete", path, LIMIT, Some(&data), None).await?;
            Ok::<_, String>(())
        }.await;
        match result { Ok(()) => return Ok(()), Err(e) => error = e }
    }
    Err(error)
}

async fn ready_pod(scope: &Scope, job: &Value, target: &PodRef, cancel: &tokio_util::sync::CancellationToken) -> Result<PodRef, String> {
    let uid = text(&job["metadata"]["uid"]);
    let route = format!("/api/v1/namespaces/{}/pods?labelSelector={}", scope.namespace, super::url_encode(&format!("batch.kubernetes.io/controller-uid={uid}")));
    let deadline = tokio::time::sleep(Duration::from_secs(60)); tokio::pin!(deadline);
    loop {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err("节点 Shell 连接已取消。".into()),
            _ = &mut deadline => return Err("辅助容器在 60 秒内未就绪，请检查镜像拉取和节点状态。".into()),
            response = scope.get_api(&route, LIMIT) => {
                let response = json(&response?)?;
                for pod in super::list(&response)? {
                    if pod["spec"]["nodeName"] != target.name || !pod["metadata"]["ownerReferences"].as_array().is_some_and(|owners| owners.iter().any(|owner| owner["uid"] == uid)) { continue; }
                    let parsed = super::pod(pod)?;
                    if parsed.containers.iter().any(|container| container.name == "shell" && container.state == "running") {
                        return Ok(PodRef { name: parsed.name, uid: parsed.uid });
                    }
                    if matches!(text(&pod["status"]["phase"]), "Failed" | "Succeeded") { return Err("辅助容器在连接前已结束。".into()); }
                }
            }
        }
        tokio::select! { _ = cancel.cancelled() => return Err("节点 Shell 连接已取消。".into()), _ = tokio::time::sleep(Duration::from_millis(400)) => {} }
    }
}

#[tauri::command]
pub async fn kube_node_shell_start(window: WebviewWindow, id: u64, sid: String, channel: Channel<Status>, profiles: State<'_, Profiles>, plans: State<'_, Plans>) -> Result<(), String> {
    if !super::pod_tools::terminal_id(window.label(), &sid) { return Err("终端标识与当前窗口不匹配。".into()); }
    let plan = take(&plans, id, window.label())?;
    plan.scope.verify_source(&profiles)?; plan.scope.verify_config(plan.fingerprint)?;
    let snapshot: ConfigSnapshot = plan.scope.snapshot_config(Some(plan.fingerprint))?.ok_or("无法固定集群连接。")?;
    let scope = Scope { context: plan.scope.context.clone(), namespace: plan.scope.namespace.clone(), config: Some(PathBuf::from(&snapshot.paths)), ..Scope::default() };
    let app = window.app_handle().clone();
    let startup = app.state::<SessionManager>().kube_terminal_startups.register(sid.clone(), 32, "正在运行的 Kubernetes 终端已达到上限。")?;
    node(&scope, &plan.target).await?;
    let name = text(&plan.object["metadata"]["name"]).to_string();
    let collection = format!("/apis/batch/v1/namespaces/{}/jobs", scope.namespace);
    let path = format!("{collection}/{name}");
    let mut status = Status { phase: "starting", message: "正在创建辅助任务并等待容器…".into(), name, uid: String::new(), namespace: scope.namespace.clone() };
    send_status(&app, &channel, &sid, &status);
    if startup.cancel.is_cancelled() { return Err("节点 Shell 连接已取消。".into()); }
    let data = serde_json::to_vec(&plan.object).map_err(|e| e.to_string())?;
    // Await creation even after cancellation so its UID remains available for cleanup.
    let result = async {
        let job = json(&scope.raw_request("create", &collection, LIMIT, Some(&data), None).await?)?;
        if !owned_job(&job, &plan.object) { return Err("辅助任务身份与预览不一致。".into()); }
        status.uid = text(&job["metadata"]["uid"]).into();
        send_status(&app, &channel, &sid, &status);
        let pod = ready_pod(&scope, &job, &plan.target, &startup.cancel).await?;
        node(&scope, &plan.target).await?;
        pod.current_raw(&scope).await?;
        if startup.cancel.is_cancelled() { return Err("节点 Shell 连接已取消。".into()); }
        let mut command = portable_pty::CommandBuilder::new("kubectl");
        #[cfg(target_os = "macos")]
        command.env("PATH", super::cli_path()?);
        command.env("TERM", "xterm-256color"); command.env("KUBECONFIG", &snapshot.paths);
        command.args([format!("--context={}", scope.context), format!("--namespace={}", scope.namespace), "exec".into(), format!("pod/{}", pod.name), "--container=shell".into(), "-it".into(), "--".into(),
            "nsenter".into(), "--target=1".into(), "--mount".into(), "--uts".into(), "--ipc".into(), "--net".into(), "--pid".into(), "--root".into(), "--wd".into(), "--".into(), "/bin/sh".into()]);
        let (complete, ended) = tokio::sync::oneshot::channel();
        app.state::<SessionManager>().open_pty_command(&app, &sid, command, true, None, Some(WindowTerminalStart {
            owner: window.label(), target: Some(KubeTerminalTarget {
                scope: plan.scope.clone(), pod, container: "shell".into(), tool: "nodeShell",
                node_shell: Some(Terminal { node: plan.target.clone(), job: PodRef { name: status.name.clone(), uid: status.uid.clone() },
                    image: text(&plan.object["spec"]["template"]["spec"]["containers"][0]["image"]).into() }),
            }), completion: Some(complete),
        }))?;
        Ok(ended)
    }.await;
    let ended = match result {
        Ok(ended) => ended,
        Err(error) => {
            status.phase = "cleaning"; status.message = "正在清理辅助任务…".into(); send_status(&app, &channel, &sid, &status);
            let clean = cleanup(&scope, &path, &plan.object, &status.uid).await;
            status.phase = if clean.is_ok() { "closed" } else { "cleanupFailed" };
            status.message = clean.err().map_or_else(|| "辅助任务已提交清理。".into(), |e| format!("清理失败：{e}。请在 Jobs 中删除 {}/{}；任务最长运行 30 分钟。", status.namespace, status.name));
            send_status(&app, &channel, &sid, &status); return Err(error);
        }
    };
    status.phase = "connected"; status.message = "已连接主机命名空间；会话最长 30 分钟。".into(); send_status(&app, &channel, &sid, &status);
    tauri::async_runtime::spawn(async move {
        let _snapshot = snapshot;
        tokio::select! { _ = ended => {}, _ = startup.cancel.cancelled() => {}, _ = tokio::time::sleep(Duration::from_secs(LIFETIME)) => {} }
        let _ = app.state::<SessionManager>().close(&sid).await;
        status.phase = "cleaning"; status.message = "正在清理辅助任务…".into(); send_status(&app, &channel, &sid, &status);
        let result = cleanup(&scope, &path, &plan.object, &status.uid).await;
        status.phase = if result.is_ok() { "closed" } else { "cleanupFailed" };
        status.message = result.err().map_or_else(|| "辅助任务已提交清理。".into(), |e| format!("清理失败：{e}。请在 Jobs 中删除 {}/{}；任务最长运行 30 分钟。", status.namespace, status.name));
        send_status(&app, &channel, &sid, &status);
        drop(startup);
    });
    Ok(())
}
