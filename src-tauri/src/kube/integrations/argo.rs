use super::*;
use crate::kube::{
    json, label, resources::Kind, run_cli, text, Scope,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use futures_util::{stream, StreamExt, TryStreamExt};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Serialize, Deserialize)]
pub(in crate::kube) struct ArgoRequest {
    pub(super) controller: String,
    pub(super) revisions: Vec<String>,
    pub(super) multi: bool,
    pub(super) id: String,
    pub(super) prune_resources: Vec<ArgoPruneResource>,
    #[serde(default)]
    pub(super) prune_api: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct ArgoPruneResource {
    pub(super) resource: GitOpsResourceRef,
    pub(super) uid: Option<String>,
}

#[derive(Serialize)]
pub(in crate::kube) struct ArgoPrunePreview {
    pub(super) revision: String,
    pub(super) choices: Vec<ArgoPruneChoice>,
}

#[derive(Serialize)]
pub(super) struct ArgoPruneChoice {
    selector: String,
    label: String,
}

impl ArgoPruneResource {
    pub(super) fn selector(&self) -> String {
        let target = &self.resource;
        format!("{}:{}:{}/{}", target.group, target.kind, target.namespace, target.name)
    }

    fn description(&self) -> String {
        let target = &self.resource;
        let scope = if target.namespace.is_empty() { "集群级" } else { &target.namespace };
        format!("{scope} {} / {}", target.kind, target.name)
    }
}

impl ArgoRequest {
    pub(in crate::kube) fn from_application(value: &Value, id: String, prune: bool) -> Result<Self, String> {
        let controller = text(&value["status"]["controllerNamespace"]);
        let sync = &value["status"]["sync"];
        let spec = &value["spec"];
        if !label(controller)
            || !value["metadata"]["deletionTimestamp"].is_null()
            || !value["operation"].is_null()
            || matches!(
                text(&value["status"]["operationState"]["phase"]),
                "Running" | "Terminating"
            )
        {
            return Err("Argo CD 控制器未确认、应用正在终止，或已有操作在运行。".into());
        }
        if !matches!(text(&sync["status"]), "Synced" | "OutOfSync")
            || spec["destination"] != sync["comparedTo"]["destination"]
        {
            return Err("应用配置与控制器比较结果有变化。请先刷新应用。".into());
        }
        let sources = spec["sources"].as_array().filter(|items| !items.is_empty());
        let revisions = if let Some(sources) = sources {
            let compared = sync["comparedTo"]["sources"].as_array();
            let revisions = sync["revisions"]
                .as_array()
                .ok_or("控制器尚未报告各来源的修订。")?;
            if Some(sources) != compared || revisions.len() != sources.len() || sources.len() > 20 {
                return Err("多来源配置与已比较的修订不一致，或来源超过 20 项。".into());
            }
            revisions
                .iter()
                .map(|revision| text(revision).to_owned())
                .collect::<Vec<_>>()
        } else {
            if !spec["source"].is_object() || spec["source"] != sync["comparedTo"]["source"] {
                return Err("应用来源已变化，请先刷新应用。".into());
            }
            vec![text(&sync["revision"]).into()]
        };
        if revisions.iter().any(|revision| {
            revision.is_empty()
                || revision.len() > 256
                || revision.starts_with('-')
                || !revision
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b".:/+_-@".contains(&c))
        }) {
            return Err("控制器尚未报告可用于同步的修订。".into());
        }
        Ok(Self {
            controller: controller.into(),
            revisions,
            multi: sources.is_some(),
            id,
            prune_resources: if prune { argo_prune_resources(value)? } else { Vec::new() },
            prune_api: None,
        })
    }

    pub(in crate::kube) fn revision_summary(&self) -> String {
        self.revisions.join("\n")
    }

    pub(in crate::kube) fn id(&self) -> &str {
        &self.id
    }

    pub(in crate::kube) fn prune_summary(&self) -> String {
        self.prune_resources.iter().map(|item| {
            let resource = &item.resource;
            if resource.namespace.is_empty() {
                format!("集群级 · {} · {} · {}", resource.kind, resource.name,
                    if resource.group.is_empty() { "core" } else { &resource.group })
            } else {
                item.selector()
            }
        }).collect::<Vec<_>>().join("\n")
    }

    pub(in crate::kube) fn has_cluster_prune_resources(&self) -> bool {
        self.prune_resources.iter().any(|item| item.resource.namespace.is_empty())
    }

    pub(in crate::kube) fn prune_preview(&self) -> ArgoPrunePreview {
        ArgoPrunePreview {
            revision: self.revision_summary(),
            choices: self.prune_resources.iter().map(|item| {
                let group = &item.resource.group;
                ArgoPruneChoice { selector: item.selector(),
                    label: format!("{} · {}", item.description(), if group.is_empty() { "core" } else { group }) }
            }).collect(),
        }
    }

    pub(in crate::kube) fn select_prune(&mut self, choices: &[String]) -> Result<(), String> {
        let selected: std::collections::HashSet<_> = choices.iter().map(String::as_str).collect();
        if selected.is_empty() || selected.len() != choices.len()
            || selected.iter().any(|selector| !self.prune_resources.iter().any(|item|
                item.uid.is_some() && item.selector() == *selector))
        {
            return Err("清理范围必须从已核对的预览中选择，请重新预览。".into());
        }
        self.prune_resources.retain(|item| selected.contains(item.selector().as_str()));
        Ok(())
    }

    pub(in crate::kube) async fn verify_prune(
        &mut self, scope: &Scope, target: &PodRef, fingerprint: u64, version: &str, submitting: bool,
    ) -> Result<(), String> {
        let verified = if self.prune_api.is_some() {
            self.verify_api_prune(scope, target, version).await?
        } else {
            match self.verify_core_prune(scope, target, fingerprint).await {
                Ok(verified) => verified,
                Err(error) if !submitting => {
                    self.verify_api_prune(scope, target, version).await
                        .map_err(|api| format!("{error}\nArgo CD API：{api}"))?
                }
                Err(error) => return Err(error),
            }
        };
        for (index, uid) in verified {
            let item = &mut self.prune_resources[index];
            if submitting && item.uid.as_deref() != Some(uid.as_str()) {
                return Err(format!("{} 已被替换，请重新预览。", item.description()));
            }
            item.uid = Some(uid);
        }
        scope.verify_config(fingerprint)
    }

    pub(in crate::kube) fn uses_prune_api(&self) -> bool {
        self.prune_api.is_some()
    }

    async fn verify_core_prune(&self, scope: &Scope, target: &PodRef, fingerprint: u64) -> Result<Vec<(usize, String)>, String> {
        let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
        let config = scoped_argocd_config(scope, Some(fingerprint), &temp, &self.controller).await?;
        let client = temp.path().join("argocd");
        let client = client.to_str().ok_or("配置路径无效。")?;
        let pending = self.prune_resources.clone();
        stream::iter(pending.into_iter().enumerate()).map(|(index, item)| {
            let config = &config;
            async move {
                let resource = &item.resource;
                let output = run_cli(
                    "argocd", &["app", "get-resource", &target.name, "--core", "--kube-context", &scope.context,
                        "--app-namespace", &scope.namespace, "--config", client, "--group", &resource.group,
                        "--kind", &resource.kind, "--resource-name", &resource.name, "--output", "json",
                        "--filter-fields", "apiVersion,kind,metadata"],
                    4 * 1024 * 1024, 16, Some(config.as_os_str()),
                ).await.map_err(|error| format!("无法核对 {}：{error}", item.description()))?;
                Ok::<_, String>((index, prune_uid(&item, &output)?))
            }
        }).buffer_unordered(3).try_collect().await
    }

    async fn verify_api_prune(&mut self, scope: &Scope, target: &PodRef, version: &str) -> Result<Vec<(usize, String)>, String> {
        let config = argo_tracking_config(scope, &self.controller).await?;
        let endpoint = crate::kube::kube_api_endpoint(text(&config["data"]["url"]))
            .filter(|url| url.starts_with("https://"))
            .ok_or("请在 argocd-cm 中设置 Argo CD 的 HTTPS 地址。")?;
        if self.prune_api.as_ref().is_some_and(|expected| expected != &endpoint) {
            return Err("Argo CD API 地址已变化，请重新预览。".into());
        }
        let api = ArgoPruneApi::open(&endpoint)?;
        let route = format!("{endpoint}/api/v1/applications/{}", target.name);
        api.check_app(&route, scope, target, version).await?;
        let resource_route = format!("{route}/resource");
        let verified = stream::iter(self.prune_resources.clone().into_iter().enumerate()).map(|(index, item)| {
            let api = &api;
            let route = &resource_route;
            async move {
                let resource = &item.resource;
                let live = api.get(route, &[("appNamespace", &scope.namespace), ("namespace", &resource.namespace),
                    ("group", &resource.group), ("kind", &resource.kind), ("version", &resource.version),
                    ("resourceName", &resource.name)]).await.map_err(|error| format!("无法核对 {}：{error}", item.description()))?;
                Ok::<_, String>((index, prune_uid(&item, text(&live["manifest"]).as_bytes())?))
            }
        }).buffer_unordered(3).try_collect().await?;
        api.check_app(&route, scope, target, version).await?;
        self.prune_api = Some(endpoint);
        Ok(verified)
    }

    pub(in crate::kube) async fn run(
        &self,
        scope: &Scope,
        target: &PodRef,
        fingerprint: u64,
        sync: bool,
    ) -> Result<String, String> {
        let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
        let config =
            scoped_argocd_config(scope, Some(fingerprint), &temp, &self.controller).await?;
        let argocd = temp.path().join("argocd");
        let appconfig = argocd.to_str().ok_or("配置路径无效。")?;
        let mut revisions = Vec::new();
        if !self.multi {
            revisions.push(format!("--revision={}", self.revisions[0]));
        } else {
            for (index, revision) in self.revisions.iter().enumerate() {
                revisions.push(format!("--revisions={revision}"));
                revisions.push(format!("--source-positions={}", index + 1));
            }
        }
        let info = format!("conch-request={}", self.id);
        let mut args = vec![
            "app",
            if sync { "sync" } else { "diff" },
            &target.name,
            "--core",
            "--kube-context",
            &scope.context,
            "--app-namespace",
            &scope.namespace,
            "--config",
            appconfig,
            "--controller-name",
            "argocd-application-controller",
        ];
        let mut resources = Vec::new();
        if sync {
            let prune = !self.prune_resources.is_empty();
            args.extend(["--async", if prune { "--prune=true" } else { "--prune=false" }, "--info", &info]);
            resources.extend(self.prune_resources.iter().map(|item| format!("--resource={}", item.selector())));
            args.extend(resources.iter().map(String::as_str));
        }
        args.extend(revisions.iter().map(String::as_str));
        scope.verify_config(fingerprint)?;
        let output = run_cli_status(
            "argocd",
            &args,
            512 * 1024,
            35,
            Some(config.as_os_str()),
            None,
            false,
            !sync,
        )
        .await?;
        Ok(String::from_utf8_lossy(&output).into_owned())
    }
}

pub(super) struct ArgoPruneApi {
    client: reqwest::Client,
    token: String,
}

impl ArgoPruneApi {
    fn open(endpoint: &str) -> Result<Self, String> {
        use std::io::Read;
        let legacy = std::env::home_dir().map(|home| home.join(".argocd"));
        let dir = std::env::var_os("ARGOCD_CONFIG_DIR").filter(|path| !path.is_empty()).map(std::path::PathBuf::from)
            .or_else(|| legacy.filter(|path| path.exists()))
            .or_else(|| std::env::var_os("XDG_CONFIG_HOME").filter(|path| !path.is_empty()).map(|path| std::path::PathBuf::from(path).join("argocd")))
            .or_else(|| std::env::home_dir().map(|home| home.join(".config/argocd")));
        let login = "请先使用 argocd login 登录该 HTTPS 地址，并使用受信任的服务器证书。";
        let file = std::fs::File::open(dir.ok_or(login)?.join("config")).map_err(|_| login)?;
        let mut bytes = Vec::new();
        file.take(1024 * 1024 + 1).read_to_end(&mut bytes).map_err(|_| login)?;
        if bytes.len() > 1024 * 1024 { return Err(login.into()); }
        let config: Value = serde_saphyr::from_slice(&bytes).map_err(|_| login)?;
        let (server, user) = prune_api_session(&config, endpoint).ok_or(login)?;
        let mut client = reqwest::Client::builder().https_only(true).redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(12));
        for cert in crate::enterprise::load_custom_ca_reqwest_certs(
            &crate::enterprise::runtime_config().custom_ca_paths,
        ) {
            client = client.add_root_certificate(cert);
        }
        if let Some(pem) = server["certificate-authority-data"].as_str().filter(|pem| !pem.is_empty()) {
            let pem = STANDARD.decode(pem).map_err(|_| login)?;
            for certificate in reqwest::Certificate::from_pem_bundle(&pem).map_err(|_| login)? {
                client = client.add_root_certificate(certificate);
            }
        }
        let client = client.build().map_err(|_| "无法建立 Argo CD HTTPS 客户端。")?;
        Ok(Self { client, token: text(&user["auth-token"]).to_owned() })
    }

    async fn get(&self, route: &str, query: &[(&str, &str)]) -> Result<Value, String> {
        let mut response = self.client.get(route).query(query).bearer_auth(&self.token).send().await
            .map_err(|_| "无法建立受信任的 Argo CD HTTPS 连接。")?;
        match response.status().as_u16() {
            200 => {},
            401 | 403 => return Err("本机 Argo CD 登录已过期或无权读取该应用的资源。".into()),
            status => return Err(format!("Argo CD API 返回 HTTP {status}。")),
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| "读取 Argo CD API 响应失败。")? {
            if bytes.len() + chunk.len() > 4 * 1024 * 1024 { return Err("Argo CD API 响应超出读取上限。".into()); }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| "Argo CD API 返回了无法解析的响应。".into())
    }

    async fn check_app(&self, route: &str, scope: &Scope, target: &PodRef, version: &str) -> Result<(), String> {
        let app = self.get(route, &[("appNamespace", &scope.namespace)]).await?;
        if app["metadata"]["uid"] != target.uid || app["metadata"]["resourceVersion"] != version
            || app["metadata"]["namespace"] != scope.namespace || app["metadata"]["name"] != target.name
        {
            return Err("Argo CD API 返回的应用与 Kubernetes 中的预览对象不一致，请重新预览。".into());
        }
        Ok(())
    }
}

pub(super) fn prune_api_session<'a>(config: &'a Value, endpoint: &str) -> Option<(&'a Value, &'a Value)> {
    let servers = config["servers"].as_array()?;
    let users = config["users"].as_array()?;
    let mut sessions = config["contexts"].as_array()?.iter().filter_map(|context| {
        let mut matching_servers = servers.iter().filter(|server| server["server"] == context["server"]);
        let server = matching_servers.next()?;
        if matching_servers.next().is_some() || ["insecure", "plain-text", "core"].iter().any(|flag| server[flag] == true) {
            return None;
        }
        let address = server["server"].as_str()?;
        let root = text(&server["grpc-web-root-path"]);
        if address.contains('/') || !root.is_empty() && !root.starts_with('/')
            || crate::kube::kube_api_endpoint(&format!("https://{address}{root}")).as_deref() != Some(endpoint)
        {
            return None;
        }
        let mut matching_users = users.iter().filter(|user| user["name"] == context["user"]);
        let user = matching_users.next()?;
        let token = user["auth-token"].as_str()?;
        if matching_users.next().is_some() || token.is_empty() || token.len() > 32768 || !token.bytes().all(|byte|
            byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
        {
            return None;
        }
        Some((server, user))
    });
    let session = sessions.next()?;
    sessions.next().is_none().then_some(session)
}


pub(super) fn prune_uid(item: &ArgoPruneResource, output: &[u8]) -> Result<String, String> {
    let unknown = || format!("无法确认 {} 的实时对象，请刷新应用。", item.description());
    let resource = &item.resource;
    let output = std::str::from_utf8(output).map_err(|_| unknown())?;
    let mut uid = None;
    // Argo CD lists same-name resources from every namespace as JSON documents separated by `---`.
    for manifest in output.trim().split("\n---\n") {
        let live = json(manifest.as_bytes()).map_err(|_| unknown())?;
        let api = text(&live["apiVersion"]);
        let group = api.split_once('/').map_or("", |(group, _)| group);
        let meta = &live["metadata"];
        if api.is_empty() || group != resource.group || live["kind"] != resource.kind
            || meta["name"] != resource.name || text(&meta["namespace"]) != resource.namespace
        {
            continue;
        }
        let found = text(&meta["uid"]);
        if found.is_empty() || !meta["deletionTimestamp"].is_null() || uid.is_some() {
            return Err(unknown());
        }
        uid = Some(found.to_owned());
    }
    uid.ok_or_else(unknown)
}

pub(super) fn argo_prune_resources(value: &Value) -> Result<Vec<ArgoPruneResource>, String> {
    let status = &value["status"];
    if status["sync"]["status"] != "OutOfSync"
        || status["conditions"].as_array().into_iter().flatten().any(|item| text(&item["type"]).ends_with("Error"))
    {
        return Err("控制器尚未报告可清理的资源，请刷新应用并检查比较状态。".into());
    }
    let mut resources = Vec::new();
    for item in status["resources"].as_array().into_iter().flatten().filter(|item| item["requiresPruning"] == true) {
        let resource = argo_resource(item).ok_or("待清理资源标识无效。")?;
        let GitOpsResourceRef { group, kind, namespace, name, .. } = &resource;
        if (!group.is_empty() && !group.split('.').all(crate::kube::dns_fragment))
            || kind.is_empty() || !kind.bytes().all(|byte| byte.is_ascii_alphanumeric())
            || (!namespace.is_empty() && !label(namespace)) || name.len() > 253 || !name.split('.').all(crate::kube::dns_fragment)
            || resources.len() >= 100
        {
            return Err("待清理资源标识无效，或数量超过 100 项。".into());
        }
        if item["hook"] == true {
            return Err("清单包含 Hook，请刷新应用后重试。".into());
        }
        resources.push(ArgoPruneResource { resource, uid: None });
    }
    if resources.is_empty() {
        return Err("没有可清理的资源。".into());
    }
    resources.sort_by_cached_key(ArgoPruneResource::selector);
    resources.dedup_by(|left, right| {
        left.resource.group == right.resource.group && left.resource.kind == right.resource.kind
            && left.resource.namespace == right.resource.namespace && left.resource.name == right.resource.name
    });
    Ok(resources)
}


pub(super) async fn scoped_argocd_config(
    scope: &Scope,
    fingerprint: Option<u64>,
    temp: &tempfile::TempDir,
    namespace: &str,
) -> Result<std::path::PathBuf, String> {
    use std::io::Write;
    let snapshot = scope.snapshot_config(fingerprint)?;
    let context = format!("--context={}", scope.context);
    let data = run_cli(
        "kubectl",
        &[
            &context,
            "config",
            "view",
            "--flatten",
            "--minify",
            "--raw",
            "-o",
            "json",
        ],
        4 * 1024 * 1024,
        12,
        scope.command_config(&snapshot),
    )
    .await?;
    let mut config = json(&data)?;
    let mut contexts = config["contexts"]
        .as_array_mut()
        .ok_or("缺少 Kubernetes 上下文。")?
        .iter_mut();
    let item = contexts
        .find(|item| item["name"] == scope.context)
        .ok_or("当前 Kubernetes 上下文已变化。")?;
    item["context"]["namespace"] = Value::String(namespace.into());
    scope.verify_tool_config(fingerprint)?;
    let config_path = temp.path().join("kubeconfig");
    let mut file = tempfile::NamedTempFile::new_in(temp.path()).map_err(|e| e.to_string())?;
    file.write_all(&serde_json::to_vec(&config).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    file.persist(&config_path).map_err(|e| e.to_string())?;
    Ok(config_path)
}

pub(super) fn argo_public_endpoint(value: &str) -> Option<String> {
    let raw = value.trim();
    if raw.is_empty() || raw.len() > 4096 || raw.chars().any(char::is_control) {
        return None;
    }
    fn scrub(mut url: reqwest::Url) -> Option<String> {
        if !matches!(url.scheme(), "http" | "https" | "ssh" | "git" | "oci") || url.host_str().is_none() {
            return None;
        }
        url.set_password(None).ok()?;
        url.set_username("").ok()?;
        url.set_query(None);
        url.set_fragment(None);
        Some(url.into())
    }
    if raw.contains("://") {
        return scrub(reqwest::Url::parse(raw).ok()?);
    }
    let raw = raw.split(['?', '#']).next()?;
    if raw.starts_with(['/', '.']) {
        return None;
    }
    if let Ok(url) = reqwest::Url::parse(&format!("https://{raw}")) {
        return scrub(url).and_then(|value| value.strip_prefix("https://").map(str::to_owned));
    }
    // Git also accepts scp-style SSH endpoints such as git@host:team/repo.
    let (authority, path) = raw.split_once(':')?;
    let host = authority.rsplit('@').next()?;
    scrub(reqwest::Url::parse(&format!("ssh://{host}/{path}")).ok()?)
}

pub(in crate::kube) type ProjectedArgoSecret = ([String; 3], Vec<(&'static str, String)>, bool);

pub(in crate::kube) fn project_argo_secret(kind: Kind, value: &Value) -> Result<ProjectedArgoSecret, String> {
    let secret_type = kind.argo_secret_type().ok_or("不支持的 Argo CD 配置类型。")?;
    let metadata = &value["metadata"];
    if value["kind"].as_str().is_some_and(|name| name != "Secret")
        || metadata["labels"]["argocd.argoproj.io/secret-type"] != secret_type {
        return Err("资源不是所选类型的 Argo CD 配置。".into());
    }
    let field = |key: &str| argo_secret_field(value, key);
    let name = field("name");
    let project = field("project");
    if matches!(kind, Kind::ArgoRepositories) {
        let repository_type = match field("type").as_str() {
            "helm" if field("enableOCI") == "true" => "Helm OCI",
            "helm" => "Helm",
            "oci" => "OCI",
            "" | "git" => "Git",
            _ => "未知",
        };
        let url = argo_public_endpoint(&field("url")).unwrap_or_default();
        return Ok(([repository_type.into(), url, project], vec![("仓库名称", name)], false));
    }
    let server = argo_public_endpoint(&field("server"))
        .filter(|url| url.starts_with("https://") || url.starts_with("http://")).unwrap_or_default();
    let namespaces = field("namespaces");
    let cluster_resources = namespaces.is_empty() || field("clusterResources") == "true";
    let paused = metadata["annotations"]["argocd.argoproj.io/skip-reconcile"] == "true";
    Ok((
        [name, server, project],
        vec![
            ("部署命名空间", if namespaces.is_empty() { "全部命名空间".into() } else { namespaces }),
            ("允许管理集群级资源", if cluster_resources { "是" } else { "否" }.into()),
            ("调和", if paused { "已暂停" } else { "已启用" }.into()),
        ],
        paused,
    ))
}

pub(super) fn argo_secret_field(value: &Value, key: &str) -> String {
    value["data"][key].as_str().filter(|encoded| encoded.len() <= 8192)
        .and_then(|encoded| STANDARD.decode(encoded).ok())
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .filter(|value| !value.chars().any(char::is_control))
        .map(|value| value.trim().to_owned()).unwrap_or_default()
}
