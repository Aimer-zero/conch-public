use super::{aks::Profiles, cli_command, json, run_cli, run_configured_cli, text};
use futures_util::{stream, StreamExt};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs, path::PathBuf};
use tauri::State;

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Eks,
    Gke,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Cluster {
    pub(crate) provider: Provider,
    account: String,
    #[serde(rename = "googleAccount", default, skip_serializing_if = "Option::is_none")]
    google_account: Option<String>,
    pub(super) location: String,
    pub(crate) name: String,
}
#[derive(Serialize)]
pub struct Connection {
    pub(crate) id: String,
    pub(crate) cluster: Cluster,
    #[serde(rename = "connectionId", skip_serializing_if = "Option::is_none")]
    pub(crate) connection_id: Option<String>,
}

pub(super) fn atom(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

pub(super) fn google_account(value: &str) -> bool {
    value.len() <= 254 && value.split_once('@').is_some_and(|(local, domain)| {
        local.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
            && local.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.+-".contains(&b))
            && atom(domain) && domain.contains('.')
    })
}

fn valid_identity(provider: Provider, identity: Option<&str>) -> bool {
    identity.is_none_or(|account| provider == Provider::Gke && google_account(account))
}

fn google_account_key(account: &str) -> String {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    URL_SAFE_NO_PAD.encode(Sha256::digest(account.as_bytes()))
}

impl Cluster {
    fn id(&self) -> Result<String, String> {
        self.id_with_key(self.google_account.as_deref().map(google_account_key).as_deref())
    }

    fn id_with_key(&self, key: Option<&str>) -> Result<String, String> {
        if !atom(&self.account) || !atom(&self.location) || !atom(&self.name) {
            return Err("云账号、区域或集群名称无效。".into());
        }
        if !valid_identity(self.provider, self.google_account.as_deref())
            || key.is_some_and(|key| self.provider != Provider::Gke || key.len() != 43
                || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)))
        {
            return Err("Google Cloud 账号无效。".into());
        }
        let provider = match self.provider {
            Provider::Eks => "eks",
            Provider::Gke => "gke",
        };
        let mut id = format!(
            "cloud@{provider}@{}@{}@{}",
            self.account, self.location, self.name
        );
        if let Some(key) = key {
            id.push('@');
            id.push_str(key);
        }
        if id.len() > 240 {
            return Err("云集群标识超过长度限制。".into());
        }
        Ok(id)
    }
    fn parse(id: &str) -> Result<(Self, Option<&str>), String> {
        let parts: Vec<_> = id.split('@').collect();
        let ["cloud", provider, account, location, name, tail @ ..] = parts.as_slice() else {
            return Err("云集群标识无效。".into());
        };
        let key = match tail {
            [] => None,
            [key] => Some(*key),
            _ => return Err("云集群标识无效。".into()),
        };
        let provider = match *provider {
            "eks" => Provider::Eks,
            "gke" => Provider::Gke,
            _ => return Err("云提供方无效。".into()),
        };
        let value = Self {
            provider,
            account: (*account).into(),
            google_account: None,
            location: (*location).into(),
            name: (*name).into(),
        };
        value.id_with_key(key)?;
        Ok((value, key))
    }
}
pub(super) fn directory(profiles: &Profiles) -> PathBuf {
    profiles.0.with_file_name("cloud-kubeconfigs")
}
fn path(profiles: &Profiles, id: &str) -> Result<PathBuf, String> {
    Cluster::parse(id)?;
    Ok(directory(profiles).join(format!("{id}.yaml")))
}
pub(crate) fn config(profiles: &Profiles, id: &str, context: &str) -> Result<PathBuf, String> {
    if id != context {
        return Err("所选云集群与上下文不匹配。".into());
    }
    let path = path(profiles, id)?;
    if !path.symlink_metadata().is_ok_and(|meta| meta.is_file()) {
        return Err("云连接配置已移除，请重新接入。".into());
    }
    saved_cluster(id, &path)?;
    Ok(path)
}

fn saved_cluster(id: &str, path: &std::path::Path) -> Result<Cluster, String> {
    let (mut cluster, key) = Cluster::parse(id)?;
    if let Some(key) = key {
        let error = || "无法核对 GKE 连接的 Google Cloud 账号，请重新接入。".to_string();
        let file = fs::File::open(path).map_err(|_| error())?;
        if file.metadata().map_err(|_| error())?.len() > 4 * 1024 * 1024 { return Err(error()); }
        let value: serde_json::Value = serde_json::from_reader(file).map_err(|_| error())?;
        let exec = &value["users"][0]["user"]["exec"];
        let account = exec["args"][0].as_str().and_then(|arg| arg.strip_prefix("--account="))
            .filter(|account| google_account(account) && google_account_key(account) == key).ok_or_else(error)?;
        if !bound_gke_config(&value, id, account, &cluster.account) { return Err(error()); }
        cluster.google_account = Some(account.into());
    }
    Ok(cluster)
}

pub(super) fn pin_eks_auth(value: &mut serde_json::Value, id: &str) -> Result<(), String> {
    let (cluster, _) = Cluster::parse(id)?;
    let error = || "无法核对 EKS 连接的 AWS Profile，请重新接入。".to_string();
    let context = &value["contexts"][0];
    let user = &value["users"][0];
    if cluster.provider != Provider::Eks
        || value["current-context"] != id || context["name"] != id
        || value["contexts"].as_array().map(Vec::len) != Some(1)
        || value["users"].as_array().map(Vec::len) != Some(1)
        || !user["name"].as_str().is_some_and(|name| !name.is_empty() && context["context"]["user"] == name)
        || user["user"]["exec"]["command"] != "aws"
    {
        return Err(error());
    }
    let exec = &mut value["users"][0]["user"]["exec"];
    let args = exec["args"].as_array_mut().ok_or_else(error)?;
    let has = |flag, expected: &str| args.windows(2).any(|pair| pair[0] == flag && pair[1] == expected);
    if !has("eks", "get-token") || !has("--cluster-name", &cluster.name) || !has("--region", &cluster.location) {
        return Err(error());
    }
    let profiles: Vec<_> = args.iter().enumerate().filter_map(|(i, arg)| {
        let arg = arg.as_str()?;
        if arg == "--profile" {
            Some(args.get(i + 1).and_then(serde_json::Value::as_str))
        } else {
            arg.strip_prefix("--profile=").map(Some)
        }
    }).collect();
    match profiles.as_slice() {
        [] => args.extend(["--profile".into(), cluster.account.into()]),
        [Some(profile)] if *profile == cluster.account => {}
        _ => return Err(error()),
    }
    Ok(())
}

fn gke_args(account: &str, project: &str) -> [String; 2] {
    [format!("--account={account}"), format!("--project={project}")]
}

// gcloud's token and impersonation properties would otherwise override --account.
const GKE_AUTH_ENV: [(&str, &str); 5] = [
    ("CLOUDSDK_AUTH_ACCESS_TOKEN", ""),
    ("CLOUDSDK_AUTH_ACCESS_TOKEN_FILE", ""),
    ("CLOUDSDK_AUTH_CREDENTIAL_FILE_OVERRIDE", ""),
    ("CLOUDSDK_AUTH_IMPERSONATE_SERVICE_ACCOUNT", ""),
    ("CLOUDSDK_AUTH_DISABLE_CREDENTIALS", "false"),
];

fn gke_exec_env() -> serde_json::Value {
    serde_json::Value::Array(GKE_AUTH_ENV.iter().map(|(name, value)| serde_json::json!({"name": name, "value": value})).collect())
}

fn bound_gke_config(value: &serde_json::Value, id: &str, account: &str, project: &str) -> bool {
    let context = &value["contexts"][0];
    let user = &value["users"][0];
    let exec = &user["user"]["exec"];
    value["current-context"] == id && value["contexts"].as_array().is_some_and(|rows| rows.len() == 1)
        && value["users"].as_array().is_some_and(|rows| rows.len() == 1)
        && context["name"] == id && context["context"]["user"] == user["name"]
        && user["user"].as_object().is_some_and(|fields| fields.len() == 1)
        && exec["command"] == "gke-gcloud-auth-plugin" && exec["args"] == serde_json::json!(gke_args(account, project))
        && exec["env"] == gke_exec_env()
}

pub(crate) async fn list_connections(profiles: &Profiles) -> Vec<Connection> {
    list_connections_inner(profiles).await.unwrap_or_default()
}

async fn list_connections_inner(profiles: &Profiles) -> Result<Vec<Connection>, String> {
    let directory = directory(profiles);
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.to_string()),
    };
    let mut result = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        if !entry.file_type().is_ok_and(|value| value.is_file()) {
            continue;
        }
        let filename = entry.file_name();
        if let Some(id) = filename
            .to_str()
            .and_then(|value| value.strip_suffix(".yaml"))
        {
            if let Ok(cluster) = saved_cluster(id, &entry.path()) {
                result.push(Connection {
                    id: id.into(),
                    cluster,
                    connection_id: None,
                });
            }
        }
    }
    futures_util::stream::StreamExt::for_each_concurrent(futures_util::stream::iter(&mut result), 4, |row| {
        async move {
            if let Ok(path) = path(profiles, &row.id) {
                row.connection_id = super::saved_connection_id(&path, &row.id).await;
            }
        }
    }).await;
    result.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(result)
}

#[tauri::command]
pub async fn kube_cloud_connections(profiles: State<'_, Profiles>) -> Result<Vec<Connection>, String> {
    list_connections_inner(&profiles).await
}

#[tauri::command]
pub async fn kube_gke_identities() -> Result<Vec<String>, String> {
    let result = run_cli("gcloud", &["auth", "list", "--format=value(account)", "--quiet"], 128 * 1024, 15, None).await?;
    Ok(cli_names(&result, google_account))
}

#[tauri::command]
pub async fn kube_cloud_accounts(provider: Provider, google_account: Option<String>) -> Result<Vec<String>, String> {
    if !valid_identity(provider, google_account.as_deref()) { return Err("请选择有效的 Google Cloud 账号。".into()); }
    let data = match provider {
        Provider::Eks => {
            run_cli("aws", &["configure", "list-profiles"], 128 * 1024, 15, None).await?
        }
        Provider::Gke => {
            run_gcloud(
                &["projects", "list", "--format=value(projectId)", "--quiet"], google_account.as_deref(),
                128 * 1024,
                30,
                None,
            )
            .await?
        }
    };
    let mut values = cli_names(&data, atom);
    if provider == Provider::Eks && !values.iter().any(|value| value == "default") {
        values.insert(0, "default".into());
        values.sort();
    }
    Ok(values)
}

fn cli_names(data: &[u8], valid: fn(&str) -> bool) -> Vec<String> {
    let mut values: Vec<_> = String::from_utf8_lossy(data)
        .lines()
        .map(str::trim)
        .filter(|value| valid(value))
        .map(str::to_owned)
        .collect();
    values.sort();
    values.dedup();
    values
}

async fn run_gcloud(args: &[&str], account: Option<&str>, limit: usize, seconds: u64,
    kubeconfig: Option<&std::ffi::OsStr>) -> Result<Vec<u8>, String> {
    let mut command = cli_command("gcloud", kubeconfig)?;
    command.args(args);
    if let Some(account) = account {
        command.arg(format!("--account={account}")).envs(GKE_AUTH_ENV);
    }
    run_configured_cli(command, "gcloud", limit, seconds, None, false, false).await
}

#[tauri::command]
pub async fn kube_eks_regions(account: String, bootstrap_region: Option<String>) -> Result<Vec<String>, String> {
    if !atom(&account) || !bootstrap_region.as_deref().is_none_or(atom) { return Err("请选择有效的 AWS Profile 和区域。".into()); }
    let bootstrap = if let Some(region) = bootstrap_region { region } else {
        let configured = run_cli("aws", &["configure", "get", "region", "--profile", &account], 1024, 10, None).await.ok();
        configured.as_deref().and_then(|data| std::str::from_utf8(data).ok())
            .map(str::trim).filter(|value| atom(value)).map(str::to_owned)
            .or_else(|| ["AWS_REGION", "AWS_DEFAULT_REGION"].into_iter()
                .find_map(|name| std::env::var(name).ok().filter(|value| atom(value))))
            .unwrap_or_else(|| "us-east-1".into())
    };
    let data = run_cli("aws", &["ec2", "describe-regions", "--profile", &account, "--region", &bootstrap,
        "--output", "json", "--no-cli-pager"], 128 * 1024, 20, None).await?;
    let response = json(&data)?;
    let rows = response["Regions"].as_array().ok_or("AWS CLI 返回了无效的区域列表。")?;
    let mut regions: Vec<_> = rows.iter().filter(|row| row["OptInStatus"] != "not-opted-in")
        .filter_map(|row| row["RegionName"].as_str().filter(|name| atom(name)).map(str::to_owned)).collect();
    regions.sort();
    regions.dedup();
    if regions.is_empty() || regions.len() > 64 { return Err("AWS CLI 未返回可用的区域，或区域数量超过上限。".into()); }
    Ok(regions)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EksScan {
    pub(super) clusters: Vec<Cluster>,
    pub(super) failed_regions: Vec<String>,
}

#[tauri::command]
pub async fn kube_eks_scan(account: String, bootstrap_region: Option<String>) -> Result<EksScan, String> {
    let regions = kube_eks_regions(account.clone(), bootstrap_region).await?;
    let count = regions.len();
    let results = stream::iter(regions.into_iter().map(|region| {
        let account = account.clone();
        async move {
            let result = tokio::time::timeout(std::time::Duration::from_secs(20), kube_cloud_discover(Provider::Eks, account, region.clone(), None)).await
                .unwrap_or_else(|_| Err("读取 EKS 集群超时。".into()));
            (region, result)
        }
    })).buffered(6).collect::<Vec<_>>().await;
    let mut scan = EksScan { clusters: Vec::new(), failed_regions: Vec::new() };
    let mut first_error = None;
    for (region, result) in results {
        match result {
            Ok(rows) => scan.clusters.extend(rows),
            Err(error) => { scan.failed_regions.push(region); first_error.get_or_insert(error); }
        }
    }
    if scan.failed_regions.len() == count { return Err(first_error.unwrap_or_else(|| "无法读取任何区域的 EKS 集群。".into())); }
    scan.clusters.sort_by(|a, b| (&a.name, &a.location).cmp(&(&b.name, &b.location)));
    Ok(scan)
}

#[tauri::command]
pub async fn kube_cloud_discover(
    provider: Provider,
    account: String,
    location: String,
    google_account: Option<String>,
) -> Result<Vec<Cluster>, String> {
    if !atom(&account) || (provider == Provider::Eks && !atom(&location)) || !valid_identity(provider, google_account.as_deref()) {
        return Err("请选择云账号和有效区域。".into());
    }
    let data = match provider {
        Provider::Eks => {
            run_cli(
                "aws",
                &[
                    "eks",
                    "list-clusters",
                    "--profile",
                    &account,
                    "--region",
                    &location,
                    "--output",
                    "json",
                    "--no-cli-pager",
                ],
                2 * 1024 * 1024,
                40,
                None,
            )
            .await?
        }
        Provider::Gke => {
            run_gcloud(
                &[
                    "container",
                    "clusters",
                    "list",
                    "--project",
                    &account,
                    "--format=json",
                    "--quiet",
                ], google_account.as_deref(),
                4 * 1024 * 1024,
                45,
                None,
            )
            .await?
        }
    };
    let data = json(&data)?;
    let rows = if provider == Provider::Eks {
        &data["clusters"]
    } else {
        &data
    };
    let rows = rows.as_array().ok_or("云 CLI 返回了无效的集群列表。")?;
    let mut result = Vec::new();
    for item in rows {
        let (name, location) = if provider == Provider::Eks {
            (item.as_str().unwrap_or_default(), location.as_str())
        } else {
            (text(&item["name"]), text(&item["location"]))
        };
        let cluster = Cluster {
            provider,
            account: account.clone(),
            google_account: google_account.clone(),
            location: location.into(),
            name: name.into(),
        };
        if cluster.id().is_ok() {
            result.push(cluster);
        }
    }
    result.sort_by(|a, b| (&a.name, &a.location).cmp(&(&b.name, &b.location)));
    Ok(result)
}

#[tauri::command]
pub async fn kube_cloud_import(
    cluster: Cluster,
    profiles: State<'_, Profiles>,
) -> Result<Connection, String> {
    let id = cluster.id()?;
    let destination = path(&profiles, &id)?;
    let directory = directory(&profiles);
    fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
    let folder = tempfile::tempdir_in(&directory).map_err(|e| e.to_string())?;
    let file = folder.path().join("config");
    let filename = file.to_str().ok_or("云配置路径无效。")?;
    match cluster.provider {
        Provider::Eks => {
            run_cli(
                "aws",
                &[
                    "eks",
                    "update-kubeconfig",
                    "--name",
                    &cluster.name,
                    "--profile",
                    &cluster.account,
                    "--region",
                    &cluster.location,
                    "--kubeconfig",
                    filename,
                    "--alias",
                    &id,
                    "--no-cli-pager",
                ],
                64 * 1024,
                50,
                Some(file.as_os_str()),
            )
            .await?;
        }
        Provider::Gke => {
            run_gcloud(
                &[
                    "container",
                    "clusters",
                    "get-credentials",
                    &cluster.name,
                    "--project",
                    &cluster.account,
                    "--location",
                    &cluster.location,
                    "--quiet",
                ], cluster.google_account.as_deref(),
                64 * 1024,
                50,
                Some(file.as_os_str()),
            )
            .await?;
            let context = run_cli(
                "kubectl",
                &["config", "current-context"],
                4096,
                12,
                Some(file.as_os_str()),
            )
            .await?;
            let old = String::from_utf8_lossy(&context);
            let old = old.trim();
            if !atom(old) {
                return Err("Google Cloud CLI 返回了无效的上下文。".into());
            }
            run_cli(
                "kubectl",
                &["config", "rename-context", old, &id],
                4096,
                12,
                Some(file.as_os_str()),
            )
            .await?;
        }
    };
    let mut value = match super::parse_single_kubeconfig_minified(&file) {
        Ok(parsed) => parsed,
        Err(_) => {
            let output = run_cli(
                "kubectl",
                &["config", "view", "--minify", "--raw", "-o=json"],
                4 * 1024 * 1024,
                12,
                Some(file.as_os_str()),
            )
            .await?;
            json(&output)?
        }
    };
    let command = match cluster.provider {
        Provider::Eks => "aws",
        Provider::Gke => "gke-gcloud-auth-plugin",
    };
    if value["current-context"] != id
        || value["clusters"].as_array().map(Vec::len) != Some(1)
        || !text(&value["clusters"][0]["cluster"]["server"]).starts_with("https://")
        || value["clusters"][0]["cluster"]["insecure-skip-tls-verify"] == true
        || value["users"][0]["user"]["exec"]["command"] != command
    {
        return Err("云 CLI 返回的配置或认证插件不符合所选连接。".into());
    }
    if cluster.provider == Provider::Eks {
        pin_eks_auth(&mut value, &id)?;
    }
    if let Some(account) = cluster.google_account.as_deref() {
        let user = &mut value["users"][0]["user"];
        let mut exec = user["exec"].take();
        exec["args"] = serde_json::json!(gke_args(account, &cluster.account));
        exec["env"] = gke_exec_env();
        *user = serde_json::json!({ "exec": exec });
        if !bound_gke_config(&value, &id, account, &cluster.account) {
            return Err("云 CLI 返回的配置或认证插件不符合所选连接。".into());
        }
    }
    if cluster.provider == Provider::Eks || cluster.google_account.is_some() {
        fs::write(&file, serde_json::to_vec(&value).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).map_err(|e| e.to_string())?;
    }
    let connection_id = Some(super::saved_connection_id(&file, &id).await
        .ok_or("无法核对云集群配置，请重新接入。")?);
    fs::rename(file, destination).map_err(|e| e.to_string())?;
    Ok(Connection { id, cluster, connection_id })
}

#[tauri::command]
pub async fn kube_cloud_remove(
    id: String,
    profiles: State<'_, Profiles>,
    forwards: State<'_, super::pod_tools::Forwards>,
) -> Result<(), String> {
    forwards
        .remove_source(&id, || {
            let file = config(&profiles, &id, &id)?;
            fs::remove_file(file).map_err(|e| e.to_string())
        })
        .await
}
