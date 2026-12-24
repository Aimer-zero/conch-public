use super::{cli_command, run_cli, run_configured_cli, text};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    ffi::OsStr, fs, io,
    path::{Path, PathBuf},
};
use tauri::State;

#[derive(Clone)]
pub struct Profiles(pub PathBuf);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Cloud {
    Public,
    China,
    UsGovernment,
}

impl Cloud {
    fn key(self) -> &'static str {
        match self { Self::Public => "public", Self::China => "china", Self::UsGovernment => "us-government" }
    }

    fn from_key(key: &str) -> Result<Self, String> {
        match key {
            "public" => Ok(Self::Public),
            "china" => Ok(Self::China),
            "us-government" => Ok(Self::UsGovernment),
            _ => Err("无法识别 Azure 云环境。".into()),
        }
    }

    fn cli_name(self) -> &'static str {
        match self { Self::Public => "AzureCloud", Self::China => "AzureChinaCloud", Self::UsGovernment => "AzureUSGovernment" }
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PrincipalIdentity {
    pub tenant_id: String,
    pub client_id: String,
}

impl PrincipalIdentity {
    pub(super) fn id(&self) -> Result<String, String> {
        if !subscription_id(&self.tenant_id) || !subscription_id(&self.client_id) {
            return Err("请输入 Azure 租户 ID 和应用程序 ID。".into());
        }
        let digest = Sha256::digest(format!("{}/{}", self.tenant_id.to_ascii_lowercase(), self.client_id.to_ascii_lowercase()));
        Ok(URL_SAFE_NO_PAD.encode(&digest[..16]))
    }

    fn matches(&self, row: &Value) -> bool {
        text(&row["tenantId"]).eq_ignore_ascii_case(&self.tenant_id)
            && text(&row["user"]["name"]).eq_ignore_ascii_case(&self.client_id)
            && text(&row["user"]["type"]).eq_ignore_ascii_case("servicePrincipal")
    }
}

pub(super) fn principal_id(value: &str) -> bool {
    value.len() == 22 && URL_SAFE_NO_PAD.decode(value).is_ok_and(|bytes| bytes.len() == 16)
}

pub(super) struct AzureCli(Option<(Cloud, PathBuf)>, Option<PrincipalIdentity>);

impl AzureCli {
    async fn run(&self, args: &[&str], limit: usize, seconds: u64, kubeconfig: Option<&OsStr>) -> Result<Vec<u8>, String> {
        let mut command = cli_command("az", kubeconfig)?;
        self.configure_command(&mut command);
        command.args(args);
        run_configured_cli(command, "az", limit, seconds, None, false, false).await
    }

    pub(super) fn configure_command(&self, command: &mut tokio::process::Command) {
        if let Some((_, config)) = &self.0 { command.env("AZURE_CONFIG_DIR", config); }
    }

    pub(super) fn configure_terminal(&self, command: &mut portable_pty::CommandBuilder) {
        if let Some((_, config)) = &self.0 { command.env("AZURE_CONFIG_DIR", config); }
        command.env("AZURE_CORE_LOGIN_EXPERIENCE_V2", "off");
    }

    pub(super) async fn configure_login(&self) -> Result<(), String> {
        if let Some((cloud, dir)) = &self.0 {
            let parent = dir.parent().ok_or("无法确定 Azure CLI 目录。")?;
            private_directory(parent, true)?;
            private_directory(dir, true)?;
            self.check_principal_permissions(dir)?;
            self.run(&["cloud", "set", "--name", cloud.cli_name(), "--only-show-errors"], 16 * 1024, 20, None).await?;
        }
        self.verify().await
    }

    async fn verify(&self) -> Result<(), String> {
        if let Some((cloud, dir)) = &self.0 {
            private_directory(dir.parent().ok_or("无法确定 Azure CLI 目录。")?, false)?;
            private_directory(dir, false)?;
            self.check_principal_permissions(dir)?;
            let reported = self.run(&["cloud", "show", "--query", "name", "--output", "tsv", "--only-show-errors"], 1024, 10, None).await?;
            if std::str::from_utf8(&reported).map(str::trim).ok() != Some(cloud.cli_name()) {
                return Err("Azure CLI 的云环境与连接不一致，请重新登录所选云。".into());
            }
        }
        Ok(())
    }

    fn check_principal_permissions(&self, dir: &Path) -> Result<(), String> {
        #[cfg(unix)]
        if self.1.is_some() {
            use std::os::unix::fs::PermissionsExt;
            if !dir.metadata().is_ok_and(|meta| meta.permissions().mode() & 0o077 == 0) {
                return Err("Azure 服务主体目录需要仅本机账户可访问。".into());
            }
        }
        #[cfg(not(unix))]
        let _ = dir;
        Ok(())
    }

    pub(super) async fn confirm_principal(&self) -> Result<(), String> {
        let (_, directory) = self.0.as_ref().ok_or("缺少 Azure 服务主体目录。")?;
        let principal = self.1.as_ref().ok_or("缺少 Azure 服务主体标识。")?;
        self.verify().await?;
        if list_subscriptions(self, Some(&principal.tenant_id)).await?.is_empty() {
            return Err("此服务主体没有可用订阅。请确认登录成功，并检查租户和订阅授权。".into());
        }
        let mut file = tempfile::NamedTempFile::new_in(directory).map_err(|_| "无法保存 Azure 服务主体标识。")?;
        serde_json::to_writer(&mut file, principal).map_err(|_| "无法保存 Azure 服务主体标识。")?;
        file.persist(directory.join("conch-principal.json")).map_err(|_| "无法保存 Azure 服务主体标识。")?;
        Ok(())
    }
}

fn private_directory(path: &Path, create: bool) -> Result<(), String> {
    if create {
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        if let Err(error) = builder.create(path) {
            if error.kind() != io::ErrorKind::AlreadyExists { return Err(format!("无法准备 Azure CLI 目录：{error}")); }
        }
    }
    if !path.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
        return Err("所选云还没有独立的 Azure CLI 目录，请先登录。".into());
    }
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Subscription {
    id: String,
    name: String,
    tenant_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    tenant_name: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cluster {
    pub(crate) name: String,
    resource_group: String,
    subscription: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    tenant: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cloud: Option<Cloud>,
    #[serde(skip_serializing_if = "Option::is_none")]
    principal: Option<String>,
}

#[derive(Serialize)]
pub struct Profile {
    pub(crate) id: String,
    pub(crate) cluster: Cluster,
    #[serde(rename = "connectionId", skip_serializing_if = "Option::is_none")]
    pub(crate) connection_id: Option<String>,
}

pub(super) fn subscription_id(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(i, b)| {
            if [8, 13, 18, 23].contains(&i) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

pub(super) fn tenant_domain(value: &str) -> bool {
    value.strip_suffix(".onmicrosoft.com").is_some_and(|name| {
        (1..=63).contains(&name.len()) && !name.starts_with('-') && !name.ends_with('-')
            && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    })
}

pub(super) fn tenant_ref(value: &str) -> bool {
    subscription_id(value) || tenant_domain(value)
}

fn resource_group(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 90
        && !value.ends_with('.')
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.()-".contains(&b))
}

fn cluster_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 63
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}

impl Cluster {
    fn profile(self) -> Result<Profile, String> {
        if !subscription_id(&self.subscription)
            || self.tenant.as_deref().is_some_and(|value| !tenant_ref(value))
            || !resource_group(&self.resource_group)
            || !cluster_name(&self.name)
            || self.principal.as_deref().is_some_and(|id| self.cloud.is_none() || !principal_id(id))
        {
            return Err("Azure 订阅、资源组或集群名称无效。".into());
        }
        let cluster_id = format!(
            "{}@{}@{}",
            self.subscription, self.resource_group, self.name
        )
        .to_ascii_lowercase();
        let id = match (self.cloud, self.principal.as_deref()) {
            (Some(cloud), Some(principal)) => format!("{}@{principal}@{cluster_id}", cloud.key()),
            (Some(cloud), None) => format!("{}@{cluster_id}", cloud.key()),
            (None, _) => cluster_id,
        };
        Ok(Profile { id, cluster: self, connection_id: None })
    }
}

impl Profile {
    fn from_id(id: &str) -> Result<Self, String> {
        let fields: Vec<_> = id.split('@').collect();
        let (cloud, principal, subscription, resource_group, name) = match fields.as_slice() {
            [subscription, resource_group, name] => (None, None, subscription, resource_group, name),
            [cloud, subscription, resource_group, name] => (Some(Cloud::from_key(cloud)?), None, subscription, resource_group, name),
            [cloud, principal, subscription, resource_group, name] =>
                (Some(Cloud::from_key(cloud)?), Some((*principal).into()), subscription, resource_group, name),
            _ => return Err("AKS 连接标识无效。".into()),
        };
        let profile = Cluster {
            subscription: (*subscription).into(),
            tenant: None,
            cloud,
            principal,
            resource_group: (*resource_group).into(),
            name: (*name).into(),
        }
        .profile()?;
        if profile.id != id {
            return Err("AKS 连接标识无效。".into());
        }
        Ok(profile)
    }
}

impl Profiles {
    pub(super) fn azure(&self, cloud: Option<Cloud>) -> AzureCli {
        AzureCli(cloud.map(|cloud| (cloud, self.0.with_file_name("azure-cli").join(cloud.key()))), None)
    }

    pub(super) fn principal(&self, cloud: Cloud, identity: PrincipalIdentity) -> Result<AzureCli, String> {
        let directory = self.principal_directory(cloud, &identity.id()?);
        Ok(AzureCli(Some((cloud, directory)), Some(identity)))
    }

    fn principal_directory(&self, cloud: Cloud, id: &str) -> PathBuf {
        self.0.with_file_name("azure-cli").join(format!("{}-sp-{id}", cloud.key()))
    }

    fn azure_for(&self, cloud: Option<Cloud>, scope: Option<&str>) -> Result<AzureCli, String> {
        let Some(id) = scope else { return Ok(self.azure(cloud)); };
        let cloud = cloud.filter(|_| principal_id(id)).ok_or("Azure 服务主体范围无效。")?;
        let directory = self.principal_directory(cloud, id);
        private_directory(directory.parent().ok_or("无法确定 Azure CLI 目录。")?, false)?;
        private_directory(&directory, false)?;
        let path = directory.join("conch-principal.json");
        if !path.symlink_metadata().is_ok_and(|meta| meta.is_file() && meta.len() <= 1024) {
            return Err("请先登录此 Azure 服务主体。".into());
        }
        let identity = serde_json::from_slice::<PrincipalIdentity>(&fs::read(path).map_err(|_| "无法读取 Azure 服务主体标识。")?)
            .map_err(|_| "Azure 服务主体标识无效。")?;
        if identity.id()? != id { return Err("Azure 服务主体身份与连接不一致。".into()); }
        self.principal(cloud, identity)
    }

    fn path(&self, id: &str) -> Result<PathBuf, String> {
        Profile::from_id(id)?;
        Ok(self.0.join(format!("{id}.yaml")))
    }

    pub(crate) fn config(&self, id: &str, context: &str) -> Result<PathBuf, String> {
        if context != id {
            return Err("AKS 上下文与所选连接不匹配。".into());
        }
        let profile = Profile::from_id(id)?;
        let azure = self.azure_for(profile.cluster.cloud, profile.cluster.principal.as_deref())?;
        if let Some((_, directory)) = &azure.0 {
            private_directory(directory.parent().ok_or("无法确定 Azure CLI 目录。")?, false)?;
            private_directory(directory, false)?;
            azure.check_principal_permissions(directory)?;
        }
        let path = self.0.join(format!("{id}.yaml"));
        if !path
            .symlink_metadata()
            .is_ok_and(|entry| entry.file_type().is_file())
        {
            return Err("AKS 配置已移除或无法读取，请重新接入。".into());
        }
        Ok(path)
    }

    fn list(&self) -> Result<Vec<Profile>, String> {
        let entries = match self.0.read_dir() {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(format!("无法读取 AKS 连接：{error}")),
        };
        let mut profiles = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|error| error.to_string())?;
            if !entry
                .file_type()
                .map_err(|error| error.to_string())?
                .is_file()
            {
                continue;
            }
            if let Some(profile) = entry
                .file_name()
                .to_str()
                .and_then(|file| file.strip_suffix(".yaml"))
                .and_then(|id| Profile::from_id(id).ok())
            {
                profiles.push(profile);
            }
        }
        profiles.sort_by(|a, b| a.cluster.name.cmp(&b.cluster.name).then(a.id.cmp(&b.id)));
        Ok(profiles)
    }

    async fn import(&self, cluster: Cluster) -> Result<Profile, String> {
        let mut profile = cluster.profile()?;
        let azure = self.azure_for(profile.cluster.cloud, profile.cluster.principal.as_deref())?;
        azure.verify().await?;
        verify_tenant_subscription(&azure, &profile.cluster.subscription, profile.cluster.tenant.as_deref()).await?;
        let destination = self.path(&profile.id)?;
        fs::create_dir_all(&self.0).map_err(|e| format!("无法创建 AKS 配置目录：{e}"))?;
        let temp = tempfile::Builder::new()
            .prefix("aks-")
            .tempfile_in(&self.0)
            .map_err(|e| format!("无法准备 AKS 配置文件：{e}"))?
            .into_temp_path();
        let path: &Path = temp.as_ref();
        let filename = path.to_str().ok_or("AKS 配置路径无法由 Azure CLI 读取。")?;
        let cluster = &profile.cluster;
        // Azure CLI may also invoke kubelogin. Pin both commands to the temporary file.
        azure.run(
            &[
                "aks",
                "get-credentials",
                "--subscription",
                &cluster.subscription,
                "--resource-group",
                &cluster.resource_group,
                "--name",
                &cluster.name,
                "--file",
                filename,
                "--context",
                &profile.id,
                "--format",
                "exec",
                "--only-show-errors",
            ],
            16384,
            45,
            Some(path.as_os_str()),
        )
        .await?;
        if fs::metadata(path).map_err(|e| e.to_string())?.len() > 4 * 1024 * 1024 {
            return Err("AKS 配置超过大小上限。".into());
        }
        let config = run_cli(
            "kubectl",
            &[
                "--kubeconfig",
                filename,
                "config",
                "view",
                "--minify",
                "-o=json",
            ],
            4 * 1024 * 1024,
            15,
            Some(path.as_os_str()),
        )
        .await?;
        let value = super::json(&config)?;
        if value["current-context"] != profile.id
            || value["clusters"]
                .as_array()
                .is_none_or(|items| items.len() != 1)
        {
            return Err("Azure CLI 没有生成所选 AKS 集群的有效配置。".into());
        }
        let user = &value["users"][0]["user"];
        if user["exec"].is_object() && user["exec"]["command"] != "kubelogin" {
            return Err("此 AKS 配置使用了不支持的登录命令。".into());
        }
        if user["exec"]["command"] == "kubelogin" || user["auth-provider"]["name"] == "azure" {
            let mut args = vec!["convert-kubeconfig", "--login", "azurecli", "--kubeconfig", filename,
                "--subscription", &cluster.subscription];
            if let Some((_, dir)) = &azure.0 {
                args.extend(["--azure-config-dir", dir.to_str().ok_or("Azure CLI 目录路径无效。")?]);
            }
            run_cli("kubelogin", &args, 16384, 15, Some(path.as_os_str())).await?;
            if let Some((_, dir)) = &azure.0 {
                let bound = match super::parse_single_kubeconfig_minified(path) {
                    Ok(parsed) => parsed,
                    Err(_) => super::json(&run_cli("kubectl", &["--kubeconfig", filename, "config", "view", "--minify", "-o=json"],
                        4 * 1024 * 1024, 15, Some(path.as_os_str())).await?)?,
                };
                if !bound_exec(&bound["users"][0]["user"]["exec"], dir, &cluster.subscription) {
                    return Err("kubelogin 没有保存所选云的登录目录和订阅，请更新 kubelogin 后重试。".into());
                }
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(path, fs::Permissions::from_mode(0o600))
                .map_err(|e| e.to_string())?;
        }
        profile.connection_id = Some(super::saved_connection_id(path, &profile.id).await
            .ok_or("无法核对 AKS 配置，请重新接入。")?);
        azure.verify().await?;
        verify_tenant_subscription(&azure, &profile.cluster.subscription, profile.cluster.tenant.as_deref()).await?;
        temp.persist(destination)
            .map_err(|e| format!("无法保存 AKS 配置：{e}"))?;
        Ok(profile)
    }
}

fn bound_exec(exec: &Value, directory: &Path, subscription: &str) -> bool {
    exec["command"] == "kubelogin"
        && exec["args"].as_array().is_some_and(|args| {
            [("--login", "azurecli"), ("--subscription", subscription)].iter()
                .all(|(key, value)| args.windows(2).any(|pair| pair[0] == *key && pair[1] == *value))
        })
        && exec["env"].as_array().is_some_and(|env| {
            let mut entries = env.iter().filter(|entry| entry["name"] == "AZURE_CONFIG_DIR");
            entries.next().and_then(|entry| entry["value"].as_str()) == directory.to_str() && entries.next().is_none()
        })
}

async fn azure_json(azure: &AzureCli, args: &[&str]) -> Result<Vec<Value>, String> {
    let output = azure.run(args, 4 * 1024 * 1024, 30, None).await?;
    serde_json::from_slice(&output).map_err(|_| "Azure CLI 返回了无效的列表。".into())
}

#[tauri::command]
pub async fn kube_aks_subscriptions(profiles: State<'_, Profiles>, tenant: Option<String>, cloud: Option<Cloud>, principal: Option<String>) -> Result<Vec<Subscription>, String> {
    let azure = profiles.azure_for(cloud, principal.as_deref())?;
    azure.verify().await?;
    list_subscriptions(&azure, tenant.as_deref()).await
}

async fn list_subscriptions(azure: &AzureCli, tenant: Option<&str>) -> Result<Vec<Subscription>, String> {
    if tenant.is_some_and(|value| !tenant_ref(value)) {
        return Err("请输入有效的 Azure 租户 ID 或 .onmicrosoft.com 域名。".into());
    }
    let mut rows = azure_json(azure, &["account", "list", "--only-show-errors", "-o", "json"]).await?;
    if let Some(principal) = &azure.1 { rows.retain(|row| principal.matches(row)); }
    Ok(available_subscriptions(rows, tenant))
}

async fn verify_tenant_subscription(azure: &AzureCli, subscription: &str, tenant: Option<&str>) -> Result<(), String> {
    if (tenant.is_some() || azure.1.is_some()) && !list_subscriptions(azure, tenant).await?.iter().any(|row| row.id.eq_ignore_ascii_case(subscription)) {
        return Err("所选订阅在当前 Azure CLI 帐户中不属于指定租户，请重新读取订阅。".into());
    }
    Ok(())
}

fn available_subscriptions(rows: Vec<Value>, tenant: Option<&str>) -> Vec<Subscription> {
    rows
        .iter()
        .filter_map(|row| {
            let id = text(&row["id"]);
            let tenant_id = text(&row["tenantId"]);
            let name = text(&row["name"]);
            (row["state"] == "Enabled" && subscription_id(id)
                && name != "N/A(tenant level account)"
                && tenant.is_none_or(|target| target.eq_ignore_ascii_case(tenant_id))).then(|| Subscription {
                id: id.into(),
                name: name.into(),
                tenant_id: tenant_id.into(),
                tenant_name: text(&row["tenantDisplayName"]).into(),
            })
        })
        .collect()
}

#[tauri::command]
pub async fn kube_aks_clusters(profiles: State<'_, Profiles>, subscription: String, tenant: Option<String>, cloud: Option<Cloud>, principal: Option<String>) -> Result<Vec<Cluster>, String> {
    clusters(&profiles, subscription, tenant, cloud, principal).await
}

pub(super) async fn clusters(profiles: &Profiles, subscription: String, tenant: Option<String>, cloud: Option<Cloud>, principal: Option<String>) -> Result<Vec<Cluster>, String> {
    if !subscription_id(&subscription) {
        return Err("Azure 订阅标识无效。".into());
    }
    let azure = profiles.azure_for(cloud, principal.as_deref())?;
    azure.verify().await?;
    verify_tenant_subscription(&azure, &subscription, tenant.as_deref()).await?;
    let rows = azure_json(&azure, &[
        "aks",
        "list",
        "--subscription",
        &subscription,
        "--only-show-errors",
        "-o",
        "json",
    ])
    .await?;
    azure.verify().await?;
    verify_tenant_subscription(&azure, &subscription, tenant.as_deref()).await?;
    Ok(rows
        .iter()
        .filter_map(|row| {
            let name = text(&row["name"]);
            let group = text(&row["resourceGroup"]);
            (cluster_name(name) && resource_group(group)).then(|| Cluster {
                name: name.into(),
                resource_group: group.into(),
                subscription: subscription.clone(),
                tenant: tenant.clone(),
                cloud,
                principal: principal.clone(),
            })
        })
        .collect())
}

pub(crate) async fn list_profiles(profiles: &Profiles) -> Vec<Profile> {
    let Ok(mut rows) = profiles.list() else {
        return Vec::new();
    };
    futures_util::stream::StreamExt::for_each_concurrent(futures_util::stream::iter(&mut rows), 4, |row| {
        async move {
            if let Ok(path) = profiles.config(&row.id, &row.id) {
                row.connection_id = super::saved_connection_id(&path, &row.id).await;
            }
        }
    }).await;
    rows
}

#[tauri::command]
pub async fn kube_aks_profiles(profiles: State<'_, Profiles>) -> Result<Vec<Profile>, String> {
    let mut rows = profiles.list()?;
    futures_util::stream::StreamExt::for_each_concurrent(futures_util::stream::iter(&mut rows), 4, |row| {
        let profiles = &profiles;
        async move {
            if let Ok(path) = profiles.config(&row.id, &row.id) {
                row.connection_id = super::saved_connection_id(&path, &row.id).await;
            }
        }
    }).await;
    Ok(rows)
}

#[tauri::command]
pub async fn kube_aks_import(
    profiles: State<'_, Profiles>,
    cluster: Cluster,
) -> Result<Profile, String> {
    profiles.import(cluster).await
}

#[tauri::command]
pub async fn kube_aks_remove(
    profiles: State<'_, Profiles>,
    id: String,
    forwards: State<'_, super::pod_tools::Forwards>,
) -> Result<(), String> {
    forwards
        .remove_source(&id, || {
            let path = profiles.config(&id, &id)?;
            fs::remove_file(path).map_err(|e| format!("无法移除 AKS 配置：{e}"))
        })
        .await
}
