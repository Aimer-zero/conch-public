use super::{aks::{subscription_id, tenant_domain, tenant_ref, Cloud, PrincipalIdentity, Profiles}, cli_command, cloud::atom, launch_error, read_cap, run_cli, run_configured_cli, CliChild};
use crate::pty::{SessionManager, WindowTerminalStart};
use std::{fs, io::{Read, Write}, path::{Path, PathBuf}, process::Stdio, sync::{Arc, LazyLock, Mutex}, time::Duration};
use tauri::{Emitter, Manager, State, WebviewWindow};
use tokio::sync::{oneshot, Notify};

#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Provider {
    Aks,
    Eks,
    Gke,
}

#[derive(Default)]
pub(crate) struct Logins(Arc<LoginState>);

#[derive(Default)]
struct LoginState {
    active: Mutex<Option<Attempt>>,
    finished: Notify,
}

struct Attempt {
    window: String,
    cancel: Option<oneshot::Sender<()>>,
}

struct Lease(Arc<LoginState>);

impl Drop for Lease {
    fn drop(&mut self) {
        let mut active = self.0.active.lock().unwrap_or_else(|error| error.into_inner());
        active.take();
        self.0.finished.notify_waiters();
    }
}

impl Logins {
    fn begin(&self, window: &str) -> Result<(Lease, oneshot::Receiver<()>), String> {
        let mut active = self.0.active.lock().map_err(|error| error.to_string())?;
        if active.is_some() { return Err("已有云账号正在登录，请完成或取消该次登录。".into()); }
        let (cancel, signal) = oneshot::channel();
        *active = Some(Attempt { window: window.into(), cancel: Some(cancel) });
        Ok((Lease(self.0.clone()), signal))
    }

    pub(crate) fn cancel(&self, window: Option<&str>) -> bool {
        let mut active = self.0.active.lock().unwrap_or_else(|error| error.into_inner());
        let Some(attempt) = active.as_mut().filter(|attempt| window.is_none_or(|owner| owner == attempt.window)) else {
            return false;
        };
        if let Some(cancel) = attempt.cancel.take() { let _ = cancel.send(()); }
        true
    }

    pub(crate) async fn shutdown(&self) {
        self.stop(None).await;
    }

    async fn stop(&self, window: Option<&str>) -> bool {
        let finished = self.0.finished.notified();
        tokio::pin!(finished);
        finished.as_mut().enable();
        if !self.cancel(window) { return false; }
        finished.await;
        true
    }
}

fn login_args<'a>(provider: Provider, profile: Option<&'a str>, tenant: Option<&'a str>) -> Result<(&'static str, Vec<&'a str>), String> {
    match (provider, profile, tenant) {
        (Provider::Aks, None, tenant) => {
            let mut args = vec!["login", "--allow-no-subscriptions"];
            if let Some(tenant) = tenant {
                if !tenant_ref(tenant) { return Err("请输入有效的 Azure 租户 ID 或 .onmicrosoft.com 域名。".into()); }
                args.extend(["--tenant", tenant]);
            }
            if tenant.is_some_and(tenant_domain) { args.extend(["--output", "json", "--query", "[].tenantId"]); }
            else { args.extend(["--output", "none"]); }
            Ok(("az", args))
        }
        (Provider::Eks, Some(profile), None) if atom(profile) => Ok(("aws", vec!["sso", "login", "--profile", profile, "--no-cli-pager"])),
        (Provider::Eks, _, None) => Err("请选择有效的 AWS SSO Profile。".into()),
        (Provider::Gke, None, None) => Ok(("gcloud", vec!["auth", "login", "--force", "--brief", "--quiet", "--no-activate"])),
        _ => Err("云登录参数无效。".into()),
    }
}

fn resolved_tenant(output: &[u8], requested: &str) -> Result<String, String> {
    let error = "无法从 Azure CLI 确认此域名的租户 ID，请改用租户 ID 登录。";
    let ids: Vec<String> = serde_json::from_slice(output).map_err(|_| error)?;
    // Azure CLI can use the supplied domain as the token tenant in the account cache.
    let first = ids.first().filter(|value| value.eq_ignore_ascii_case(requested) || subscription_id(value)).ok_or(error)?;
    if !ids.iter().all(|value| value.eq_ignore_ascii_case(first)) { return Err(error.into()); }
    Ok(first.to_ascii_lowercase())
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LoginResult {
    authenticated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    tenant_id: Option<String>,
}

#[tauri::command]
pub(crate) async fn kube_cloud_login(window: WebviewWindow, state: State<'_, Logins>, provider: Provider,
    profiles: State<'_, Profiles>, profile: Option<String>, tenant: Option<String>, cloud: Option<Cloud>) -> Result<LoginResult, String> {
    if window.label() != "main" && super::windows::window_token(window.label()).is_none() {
        return Err("请从 Kubernetes 工作台登录云账号。".into());
    }
    if cloud.is_some() && !matches!(provider, Provider::Aks) { return Err("Azure 云环境只能用于 AKS 登录。".into()); }
    let tenant = tenant.map(|value| value.to_ascii_lowercase());
    let (program, args) = login_args(provider, profile.as_deref(), tenant.as_deref())?;
    let resolve = tenant.as_deref().is_some_and(tenant_domain);
    let (_lease, mut cancel) = state.begin(window.label())?;
    let mut command = cli_command(program, None)?;
    if matches!(provider, Provider::Aks) {
        let azure = profiles.azure(cloud);
        tokio::select! {
            biased;
            _ = &mut cancel => return Ok(LoginResult { authenticated: false, tenant_id: None }),
            result = azure.configure_login() => result?,
        }
        azure.configure_command(&mut command);
        command.env("AZURE_CORE_LOGIN_EXPERIENCE_V2", "off");
    }
    // Only consume the projected Azure tenant IDs. Other CLI output may contain OAuth details.
    let mut process = CliChild::spawn(command.args(args).stdin(Stdio::null())
        .stdout(if resolve { Stdio::piped() } else { Stdio::null() }).stderr(Stdio::null()))
        .map_err(|error| launch_error(program, error))?;
    let stdout = process.child.stdout.take();
    let read = async {
        let output = match stdout { Some(stream) => read_cap(stream, 128 * 1024).await?, None => Vec::new() };
        Ok::<_, std::io::Error>((process.child.wait().await?, output))
    };
    let result = tokio::select! {
        biased;
        _ = &mut cancel => { let _ = process.kill().await; return Ok(LoginResult { authenticated: false, tenant_id: None }); }
        result = tokio::time::timeout(Duration::from_secs(300), read) => result,
    };
    let (status, output) = match result {
        Err(_) => { let _ = process.kill().await; return Err("登录等待超时，请重新打开授权页面。".into()); }
        Ok(Err(_)) => { let _ = process.kill().await; return Err("无法读取本机云登录结果，请重试。".into()); }
        Ok(Ok(status)) => status,
    };
    if status.success() {
        let tenant_id = match tenant {
            Some(value) if resolve => Some(resolved_tenant(&output, &value)?),
            value => value,
        };
        return Ok(LoginResult { authenticated: true, tenant_id });
    }
    Err(match provider {
        Provider::Eks => "AWS 登录失败。请在浏览器完成授权，并确认此 Profile 已配置 IAM Identity Center。",
        Provider::Aks => "Azure 登录失败。请检查浏览器中的授权结果和当前 Azure CLI 环境。",
        Provider::Gke => "Google Cloud 登录失败。请检查浏览器中的授权结果和当前 gcloud 配置。",
    }.into())
}

#[tauri::command]
pub(crate) async fn kube_cloud_login_cancel(window: WebviewWindow, state: State<'_, Logins>) -> Result<bool, String> {
    Ok(state.stop(Some(window.label())).await)
}

fn setup_id(owner: &str, sid: &str, prefix: &str) -> bool {
    let value = if owner == "main" { sid.strip_prefix(prefix) }
        else { super::windows::window_token(owner).and_then(|token| sid.strip_prefix(&format!("{prefix}{token}-"))) };
    value.is_some_and(subscription_id)
}

#[tauri::command]
pub(crate) async fn kube_eks_open_sso(window: WebviewWindow, state: State<'_, Logins>, profile: String, sid: String) -> Result<(), String> {
    if !atom(&profile) || !setup_id(window.label(), &sid, "aws-sso-shell-") { return Err("AWS Profile 名称或终端标识无效。".into()); }
    let owner = window.label().to_owned();
    let (lease, mut cancel) = state.begin(&owner)?;
    let existing = tokio::select! {
        biased;
        _ = &mut cancel => return Err("已取消 AWS SSO 配置。".into()),
        result = run_cli("aws", &["configure", "list-profiles"], 128 * 1024, 15, None) => result?,
    };
    if String::from_utf8_lossy(&existing).lines().any(|name| name.trim() == profile) {
        return Err("该 AWS Profile 已存在，请使用另一个名称。".into());
    }
    aws_terminal(&window, sid, &["configure", "sso", "--profile", &profile, "--no-cli-pager"], lease, cancel)
}

#[tauri::command]
pub(crate) async fn kube_aks_open_principal(window: WebviewWindow, state: State<'_, Logins>, profiles: State<'_, Profiles>,
    cloud: Cloud, identity: PrincipalIdentity, sid: String) -> Result<(), String> {
    if !setup_id(window.label(), &sid, "azure-sp-shell-") {
        return Err("Azure 服务主体终端与当前窗口不匹配。".into());
    }
    let azure = profiles.principal(cloud, identity.clone())?;
    let (lease, mut cancel) = state.begin(window.label())?;
    tokio::select! {
        biased;
        _ = &mut cancel => return Err("已取消 Azure 服务主体登录。".into()),
        result = azure.configure_login() => result?,
    }
    #[cfg(not(windows))]
    let mut command = portable_pty::CommandBuilder::new("az");
    #[cfg(windows)]
    let mut command = {
        let mut command = portable_pty::CommandBuilder::new("cmd.exe");
        command.args(["/d", "/c", "az.cmd"]);
        command
    };
    azure.configure_terminal(&mut command);
    command.args(["login", "--service-principal", "--username", &identity.client_id, "--tenant", &identity.tenant_id,
        "--allow-no-subscriptions", "--output", "none", "--only-show-errors"]);
    cloud_terminal(&window, sid, command, lease, cancel)
}

#[tauri::command]
pub(crate) async fn kube_aks_confirm_principal(profiles: State<'_, Profiles>, cloud: Cloud, identity: PrincipalIdentity) -> Result<String, String> {
    let id = identity.id()?;
    profiles.principal(cloud, identity)?.confirm_principal().await?;
    Ok(id)
}

fn aws_terminal(window: &WebviewWindow, sid: String, args: &[&str], lease: Lease, cancel: oneshot::Receiver<()>) -> Result<(), String> {
    let mut command = portable_pty::CommandBuilder::new("aws");
    command.env("AWS_CLI_AUTO_PROMPT", "off");
    command.args(args);
    cloud_terminal(window, sid, command, lease, cancel)
}

fn cloud_terminal(window: &WebviewWindow, sid: String, mut command: portable_pty::CommandBuilder, lease: Lease,
    mut cancel: oneshot::Receiver<()>) -> Result<(), String> {
    let owner = window.label().to_owned();
    #[cfg(target_os = "macos")]
    command.env("PATH", super::cli_path()?);
    command.env("TERM", "xterm-256color");
    let app = window.app_handle().clone();
    let (complete, mut ended) = oneshot::channel();
    app.state::<SessionManager>().open_pty_command(&app, &sid, command, true, None, Some(WindowTerminalStart {
        owner: &owner, target: None, completion: Some(complete),
    }))?;
    tauri::async_runtime::spawn(async move {
        let _lease = lease;
        tokio::select! {
            _ = &mut ended => {}
            _ = &mut cancel => {
                let _ = app.state::<SessionManager>().close_from(&sid, Some(&owner)).await;
                let _ = ended.await;
            }
            _ = tokio::time::sleep(Duration::from_secs(300)) => {
                let _ = app.state::<SessionManager>().close_from(&sid, Some(&owner)).await;
                let _ = ended.await;
                let _ = app.emit_to(tauri::EventTarget::webview_window(owner), &format!("exit://{sid}"), ());
            }
        }
    });
    Ok(())
}

#[tauri::command]
pub(crate) async fn kube_eks_confirm_sso(profile: String) -> Result<(), String> {
    if !atom(&profile) { return Err("AWS Profile 名称无效。".into()); }
    let setting = |name: &'static str| {
        let profile = profile.as_str();
        async move {
            let value = run_cli("aws", &["configure", "get", name, "--profile", profile], 1024, 10, None).await
                .map_err(|_| "AWS CLI 尚未保存完整的 IAM Identity Center Profile。")?;
            Ok::<_, String>(String::from_utf8_lossy(&value).trim().to_owned())
        }
    };
    let (account, role) = tokio::try_join!(setting("sso_account_id"), setting("sso_role_name"))?;
    if account.len() != 12 || !account.bytes().all(|byte| byte.is_ascii_digit()) || role.is_empty() {
        return Err("AWS CLI 尚未保存完整的 IAM Identity Center Profile。".into());
    }
    if setting("sso_session").await.unwrap_or_default().is_empty() && setting("sso_start_url").await?.is_empty() {
        return Err("AWS CLI 尚未保存完整的 IAM Identity Center Profile。".into());
    }
    Ok(())
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct EksRoleProfile {
    profile: String,
    source_profile: String,
    role_arn: String,
    region: String,
    external_id: Option<String>,
    session_name: Option<String>,
    mfa_serial: Option<String>,
}

fn iam_resource<'a>(arn: &'a str, kind: &str) -> Option<(&'a str, &'a str, &'a str)> {
    let segments: Vec<_> = arn.splitn(6, ':').collect();
    let ["arn", partition, "iam", "", account, resource] = segments.as_slice() else { return None; };
    let (resource_kind, path) = resource.split_once('/')?;
    let name = path.rsplit('/').next()?;
    (resource_kind == kind && partition.starts_with("aws") && partition.len() <= 32
        && partition.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && account.len() == 12 && account.bytes().all(|b| b.is_ascii_digit())
        && path.len() <= 576 && !path.starts_with('/') && path.bytes().all(|b| b.is_ascii_graphic())
        && (1..=64).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"_+=,.@-".contains(&b)))
        .then_some((partition, account, name))
}

impl EksRoleProfile {
    fn section(&self) -> Result<String, String> {
        let valid = |text: &str, min, max, extra: &[u8]| {
            (min..=max).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_alphanumeric() || extra.contains(&b))
        };
        if iam_resource(&self.role_arn, "role").is_none() { return Err("IAM 角色 ARN 无效。".into()); }
        if !atom(&self.profile) || !atom(&self.source_profile) || self.profile == "default" || self.profile == self.source_profile {
            return Err("请输入不同于来源 Profile 的新名称。".into());
        }
        if !(1..=64).contains(&self.region.len()) || !self.region.as_bytes()[0].is_ascii_lowercase()
            || !self.region.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
            return Err("请输入有效的 AWS 区域。".into());
        }
        if self.external_id.as_deref().is_some_and(|id| !valid(id, 2, 1224, b"_+=,.@:/-")) {
            return Err("External ID 包含无效字符或长度不合要求。".into());
        }
        if self.session_name.as_deref().is_some_and(|name| !valid(name, 2, 64, b"_+=,.@-")) {
            return Err("角色会话名称需为 2 至 64 个有效字符。".into());
        }
        if self.mfa_serial.as_deref().is_some_and(|serial| serial.len() > 256
            || if serial.starts_with("arn:") { iam_resource(serial, "mfa").is_none() } else { !valid(serial, 9, 256, b"-") }) {
            return Err("请输入有效的 AWS MFA 设备 ARN 或硬件设备序列号。".into());
        }
        let mut section = format!("\n[profile {}]\nrole_arn = {}\nsource_profile = {}\nregion = {}\n",
            self.profile, self.role_arn, self.source_profile, self.region);
        if let Some(id) = &self.external_id { section.push_str(&format!("external_id = {id}\n")); }
        if let Some(name) = &self.session_name { section.push_str(&format!("role_session_name = {name}\n")); }
        if let Some(serial) = &self.mfa_serial { section.push_str(&format!("mfa_serial = {serial}\n")); }
        Ok(section)
    }
}

async fn aws_profile_setting(profile: &str, name: &str) -> Option<String> {
    let data = run_cli("aws", &["configure", "get", name, "--profile", profile], 4096, 8, None).await.ok()?;
    let value = std::str::from_utf8(&data).ok()?.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

#[tauri::command]
pub(crate) async fn kube_eks_is_role(profile: String) -> bool {
    atom(&profile) && aws_profile_setting(&profile, "role_arn").await.is_some_and(|arn| iam_resource(&arn, "role").is_some())
}

async fn aws_role_identity(profile: &str) -> Result<(String, String), String> {
    if !atom(profile) { return Err("请选择有效的 IAM 角色 Profile。".into()); }
    let arn = aws_profile_setting(profile, "role_arn").await.ok_or("所选 Profile 未配置 IAM 角色 ARN。")?;
    let (partition, account, name) = iam_resource(&arn, "role").ok_or("所选 Profile 的 IAM 角色 ARN 无效。")?;
    let region = aws_profile_setting(profile, "region").await
        .or_else(|| match partition {
            "aws" => Some("us-east-1"),
            "aws-cn" => Some("cn-north-1"),
            "aws-us-gov" => Some("us-gov-west-1"),
            _ => None,
        }.map(str::to_owned))
        .filter(|region| atom(region)).ok_or("请先为此 IAM 角色 Profile 配置 AWS 区域。")?;
    Ok((region, format!("arn:{partition}:sts::{account}:assumed-role/{name}/")))
}

fn aws_identity_args<'a>(profile: &'a str, region: &'a str) -> [&'a str; 12] {
    ["sts", "get-caller-identity", "--profile", profile, "--region", region,
        "--query", "Arn", "--output", "text", "--no-cli-pager", "--no-cli-auto-prompt"]
}

#[tauri::command]
pub(crate) async fn kube_eks_open_role(window: WebviewWindow, state: State<'_, Logins>, profile: String, sid: String) -> Result<(), String> {
    if !setup_id(window.label(), &sid, "aws-role-shell-") { return Err("IAM 角色终端标识无效。".into()); }
    let (lease, mut cancel) = state.begin(window.label())?;
    let (region, _) = tokio::select! {
        biased;
        _ = &mut cancel => return Err("已取消 IAM 角色验证。".into()),
        identity = aws_role_identity(&profile) => identity?,
    };
    aws_terminal(&window, sid, &aws_identity_args(&profile, &region), lease, cancel)
}

#[tauri::command]
pub(crate) async fn kube_eks_confirm_role(profile: String) -> Result<(), String> {
    let (region, expected) = aws_role_identity(&profile).await?;
    let value = run_cli("aws", &aws_identity_args(&profile, &region), 4096, 20, None).await
        .map_err(|_| "尚未验证 IAM 角色，请重试并检查 MFA 动态码或来源 Profile。")?;
    let session = std::str::from_utf8(&value).ok().and_then(|value| value.trim().strip_prefix(&expected));
    if session.is_none_or(|session| session.is_empty() || session.contains('/')) {
        return Err("AWS 返回的身份与所选 IAM 角色不一致。".into());
    }
    Ok(())
}

fn aws_file_path(home: &Path, variable: &str, default_name: &str) -> Result<PathBuf, String> {
    let Some(config) = std::env::var_os(variable) else { return Ok(home.join(".aws").join(default_name)); };
    let config = config.to_str().ok_or_else(|| format!("无法解析 {variable}，请使用有效的文件路径。"))?;
    static VAR: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(if cfg!(windows) {
        r"\$\{([^}]+)\}|\$([A-Za-z0-9_]+)|%([^%]+)%"
    } else {
        r"\$\{([^}]+)\}|\$([A-Za-z0-9_]+)"
    }).expect("AWS path variable expression"));
    let path = VAR.replace_all(config, |captures: &regex::Captures<'_>| {
        let name = captures.iter().skip(1).flatten().next().expect("variable name").as_str();
        std::env::var(name).unwrap_or_else(|_| captures[0].to_owned())
    });
    if path.is_empty() { return Err(format!("{variable} 为空，请检查本机 AWS 配置。")); }
    if let Some(relative) = path.strip_prefix("~/").or_else(|| if cfg!(windows) { path.strip_prefix("~\\") } else { None }) {
        return Ok(home.join(relative));
    }
    if path.starts_with('~') { return Err(format!("请为 {variable} 指定当前用户目录或完整路径。")); }
    std::path::absolute(path.as_ref()).map_err(|_| format!("无法解析 {variable}。"))
}

const AWS_CONFIG_LIMIT: u64 = 4 * 1024 * 1024;

fn read_aws_config(path: &Path) -> Result<Option<(Vec<u8>, fs::Permissions)>, String> {
    let metadata = match fs::metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("无法读取 AWS CLI 配置。".into()),
    };
    if !metadata.is_file() || metadata.len() > AWS_CONFIG_LIMIT {
        return Err("AWS CLI 配置不是有效的常规配置文件。".into());
    }
    let mut contents = Vec::new();
    fs::File::open(path).and_then(|file| file.take(AWS_CONFIG_LIMIT+1).read_to_end(&mut contents))
        .map_err(|_| "无法读取 AWS CLI 配置。")?;
    if contents.len() as u64 > AWS_CONFIG_LIMIT { return Err("AWS CLI 配置文件超出读取上限。".into()); }
    Ok(Some((contents, metadata.permissions())))
}

async fn aws_profiles_at(path: &Path, variable: &str) -> Result<Vec<u8>, String> {
    let mut command = cli_command("aws", None)?;
    command.args(["configure", "list-profiles", "--no-cli-pager"]).env(variable, path);
    run_configured_cli(command, "aws", 128*1024, 15, None, false, false).await
        .map_err(|_| "无法使用 AWS CLI 读取 Profile，请检查 AWS CLI 和本机配置。".into())
}

struct AwsProfileFile<'a> {
    path: &'a Path,
    target: PathBuf,
    original: Option<(Vec<u8>, fs::Permissions)>,
}

impl<'a> AwsProfileFile<'a> {
    fn read(path: &'a Path) -> Result<Self, String> {
        // Replace the target of an existing link and keep the link itself.
        let target = path.canonicalize().unwrap_or_else(|_| path.to_owned());
        let original = read_aws_config(&target)?;
        if original.is_none() && fs::symlink_metadata(path).is_ok() { return Err("AWS CLI 配置链接的目标不可读。".into()); }
        Ok(Self { path, target, original })
    }

    fn stage(&self, section: &str) -> Result<tempfile::NamedTempFile, String> {
        let parent = self.target.parent().ok_or("AWS CLI 配置路径无效。")?;
        fs::create_dir_all(parent).map_err(|_| "无法创建 AWS CLI 配置目录。")?;
        let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|_| "无法创建 AWS CLI 配置暂存文件。")?;
        let old = self.original.as_ref().map(|(contents, _)| contents.as_slice()).unwrap_or_default();
        file.write_all(old).and_then(|_| file.write_all(section.as_bytes()))
            .and_then(|_| file.as_file().sync_all()).map_err(|_| "无法保存 AWS CLI Profile。")?;
        Ok(file)
    }

    fn commit(self, file: tempfile::NamedTempFile, private: bool) -> Result<(), String> {
        #[cfg(unix)]
        if private {
            use std::os::unix::fs::PermissionsExt;
            file.as_file().set_permissions(fs::Permissions::from_mode(0o600)).map_err(|_| "无法保护 AWS 凭据文件权限。")?;
        }
        if let Some((original, permissions)) = self.original {
            let current = read_aws_config(&self.target)?.ok_or("AWS CLI 配置已变化，请重试。")?;
            if current.0 != original || self.path.canonicalize().ok().as_deref() != Some(self.target.as_path()) {
                return Err("AWS CLI 配置已变化，请重试。".into());
            }
            if !private { file.as_file().set_permissions(permissions).map_err(|_| "无法保留 AWS CLI 配置权限。")?; }
            file.persist(&self.target).map_err(|_| "无法保存 AWS CLI Profile。")?;
        } else {
            file.persist_noclobber(&self.target).map_err(|_| "AWS CLI 配置无法创建或已被其他程序创建，请重试。")?;
        }
        Ok(())
    }
}

fn has_aws_profile(profiles: &[u8], name: &str) -> bool {
    String::from_utf8_lossy(profiles).lines().any(|line| line.trim() == name)
}

#[tauri::command]
pub(crate) async fn kube_eks_create_role(window: WebviewWindow, state: State<'_, Logins>, role: EksRoleProfile) -> Result<(), String> {
    if window.label() != "main" && super::windows::window_token(window.label()).is_none() {
        return Err("请从 Kubernetes 工作台配置 IAM 角色。".into());
    }
    let section = role.section()?;
    let home = window.path().home_dir().map_err(|_| "无法读取本机用户目录。")?;
    let path = aws_file_path(&home, "AWS_CONFIG_FILE", "config")?;
    let (_lease, mut cancel) = state.begin(window.label())?;
    let config = AwsProfileFile::read(&path)?;
    tokio::select! {
        biased;
        _ = &mut cancel => Err("已取消配置。".into()),
        result = async {
            let profiles = aws_profiles_at(&config.target, "AWS_CONFIG_FILE").await?;
            if has_aws_profile(&profiles, &role.profile) { return Err("该 AWS Profile 已存在，请使用另一个名称。".into()); }
            if !has_aws_profile(&profiles, &role.source_profile) { return Err("来源 AWS Profile 已移除，请重新选择。".into()); }
            let file = config.stage(&section)?;
            let saved = aws_profiles_at(file.path(), "AWS_CONFIG_FILE").await?;
            if !has_aws_profile(&saved, &role.profile) || !has_aws_profile(&saved, &role.source_profile) {
                return Err("AWS CLI 无法识别新 Profile。".into());
            }
            config.commit(file, false)
        } => result,
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct EksAccessKeyProfile {
    profile: String,
    region: String,
    access_key_id: String,
    secret_access_key: String,
    session_token: Option<String>,
}

impl EksAccessKeyProfile {
    fn section(&self) -> Result<String, String> {
        if !atom(&self.profile) || self.profile == "default" {
            return Err("请输入新的 AWS Profile 名称。".into());
        }
        if !atom(&self.region) || !self.region.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-') {
            return Err("请输入有效的 AWS 区域。".into());
        }
        if !(16..=128).contains(&self.access_key_id.len()) || !self.access_key_id.bytes().all(|byte| byte.is_ascii_alphanumeric())
            || !(16..=128).contains(&self.secret_access_key.len())
            || !self.secret_access_key.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"/+=".contains(&byte))
            || self.session_token.as_deref().is_some_and(|token| !(1..=65536).contains(&token.len()) || !token.bytes().all(|byte| byte.is_ascii_graphic()))
        {
            return Err("AWS 访问密钥或会话令牌格式无效。".into());
        }
        let mut section = format!("\n[{}]\naws_access_key_id = {}\naws_secret_access_key = {}\n",
            self.profile, self.access_key_id, self.secret_access_key);
        if let Some(token) = &self.session_token { section.push_str(&format!("aws_session_token = {token}\n")); }
        Ok(section)
    }
}

#[tauri::command]
pub(crate) async fn kube_eks_create_access_key(window: WebviewWindow, state: State<'_, Logins>, profile: EksAccessKeyProfile) -> Result<String, String> {
    if window.label() != "main" && super::windows::window_token(window.label()).is_none() {
        return Err("请从 Kubernetes 工作台配置 AWS 访问密钥。".into());
    }
    let section = profile.section()?;
    let home = window.path().home_dir().map_err(|_| "无法读取本机用户目录。")?;
    let variable = "AWS_SHARED_CREDENTIALS_FILE";
    let path = aws_file_path(&home, variable, "credentials")?;
    let (_lease, mut cancel) = state.begin(window.label())?;
    let credentials = AwsProfileFile::read(&path)?;
    tokio::select! {
        biased;
        _ = &mut cancel => Err("已取消配置。".into()),
        result = async {
            let unique = || async {
                let profiles = aws_profiles_at(&credentials.target, variable).await?;
                if has_aws_profile(&profiles, &profile.profile) {
                    return Err("该 AWS Profile 已存在，请使用另一个名称。".to_string());
                }
                Ok(())
            };
            unique().await?;
            let file = credentials.stage(&section)?;
            let mut command = cli_command("aws", None)?;
            command.args(["sts", "get-caller-identity", "--profile", &profile.profile, "--region", &profile.region,
                "--query", "Account", "--output", "text", "--no-cli-pager", "--no-cli-auto-prompt"])
                .env(variable, file.path());
            let data = run_configured_cli(command, "aws", 4096, 25, None, false, false).await
                .map_err(|_| "AWS 未能验证访问密钥。请检查密钥、临时令牌、区域和网络。")?;
            let account = String::from_utf8_lossy(&data).trim().to_owned();
            if account.len() != 12 || !account.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err("AWS 未返回有效的账号 ID。".into());
            }
            unique().await?;
            credentials.commit(file, true)?;
            Ok(account)
        } => result,
    }
}
