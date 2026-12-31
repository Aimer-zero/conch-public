//! JumpServer 2.28 Core API. Only the authenticated user's own grants are queried.
use super::{network_error, Choice};
use reqwest::header::{HeaderMap, HeaderValue, AUTHORIZATION};
use reqwest::{Client, RequestBuilder};
use serde_json::{json, Value};
use std::time::Duration;
use tokio::time::{sleep, timeout};
use tokio_util::sync::CancellationToken;
use url::Url;

const AUTH: &str = "/api/v1/authentication/auth/";
const CHALLENGE: &str = "/api/v1/authentication/mfa/challenge/";
const APPROVAL: &str = "/api/v1/authentication/login-confirm-ticket/status/";
const APPROVAL_LIMIT: Duration = Duration::from_secs(180);
const POLL_INTERVAL: Duration = Duration::from_secs(5);
const ASSETS: &str = "/api/v1/perms/users/assets/tree/";
const CONNECTION_TOKEN: &str = "/api/v1/authentication/connection-token/";
const MAX_RESPONSE: usize = 4 * 1024 * 1024;

#[derive(Clone)]
pub(super) struct Api {
    client: Client,
    origin: Url,
    headers: HeaderMap,
    organizations: Vec<Choice>,
}

impl Api {
    pub(super) async fn login(
        client: Client,
        origin: Url,
        username: &str,
        password: &str,
        otp: &str,
        on_approval: impl FnOnce() + Send,
        cancel: CancellationToken,
    ) -> Result<Self, String> {
        if username.trim().is_empty() || password.is_empty() {
            return Err("JMS_LOGIN".into());
        }
        let mut result = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err("JMS_CLOSED".into()),
            result = authenticate(&client, &origin, username.trim(), password, otp.trim()) => result?,
        };
        if result["error"] == "login_confirm_wait" {
            on_approval();
            wait_for_approval(&client, &origin, &cancel).await?;
            // 审批通过后，只凭本次登录的会话完成认证。
            let finish = client.post(endpoint(&origin, AUTH)).json(&json!({}));
            result = tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err("JMS_CLOSED".into()),
                result = response_json(finish, "JMS_LOGIN") => result?,
            };
        }
        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, bearer_header(&result)?);
        let organizations = workbench_organizations(&result)?;
        // 首次登录默认使用第一个获授权的工作台组织。
        if let Some(org) = organizations.first() {
            set_org_header(&mut headers, &org.id)?;
        }
        Ok(Self {
            client,
            origin,
            headers,
            organizations,
        })
    }

    pub(super) fn organizations(&self) -> Vec<Choice> {
        self.organizations.clone()
    }

    pub(super) fn with_org(&self, org_id: &str) -> Result<Self, String> {
        if !self.organizations.iter().any(|org| org.id == org_id) {
            return Err("JMS_PERMISSION".into());
        }
        let mut selected = self.clone();
        set_org_header(&mut selected.headers, org_id)?;
        Ok(selected)
    }

    fn get(&self, path: &str) -> RequestBuilder {
        self.client
            .get(endpoint(&self.origin, path))
            .headers(self.headers.clone())
    }

    pub(super) async fn assets(&self, search: &str) -> Result<Vec<Choice>, String> {
        let request = self.get(ASSETS).query(&[("search", search.trim())]);
        choices(
            response_json(request, "JMS_PERMISSION").await?,
            asset_choice,
        )
    }

    pub(super) async fn accounts(&self, asset_id: &str) -> Result<Vec<Choice>, String> {
        require_uuid(asset_id)?;
        let path = format!("/api/v1/perms/users/assets/{asset_id}/system-users/");
        choices(
            response_json(self.get(&path), "JMS_PERMISSION").await?,
            account_choice,
        )
    }

    pub(super) async fn connection_token(
        &self,
        asset_id: &str,
        account_id: &str,
    ) -> Result<String, String> {
        require_uuid(asset_id)?;
        require_uuid(account_id)?;
        let request = self
            .client
            .post(endpoint(&self.origin, CONNECTION_TOKEN))
            .headers(self.headers.clone())
            .json(&json!({"asset": asset_id, "system_user": account_id}));
        let result = response_json(request, "JMS_PERMISSION").await?;
        if result["is_valid"] == false
            || result.get("asset").is_some_and(|v| v != asset_id)
            || result.get("system_user").is_some_and(|v| v != account_id)
        {
            return Err("JMS_PERMISSION".into());
        }
        // Koko 仅需要连接令牌 ID，响应中的 secret 不进入前端或日志。
        let id = result["id"].as_str().ok_or("JMS_PROTOCOL")?;
        require_uuid(id)?;
        Ok(id.to_owned())
    }
}

async fn authenticate(
    client: &Client,
    origin: &Url,
    username: &str,
    password: &str,
    otp: &str,
) -> Result<Value, String> {
    let auth = client
        .post(endpoint(origin, AUTH))
        .json(&json!({"username": username, "password": password}));
    let result = response_json(auth, "JMS_LOGIN").await?;
    if result["error"] == "mfa_required" {
        return verify_otp(client, origin, &result, otp).await;
    }
    Ok(result)
}

async fn wait_for_approval(
    client: &Client,
    origin: &Url,
    cancel: &CancellationToken,
) -> Result<(), String> {
    let status = endpoint(origin, APPROVAL);
    let result = tokio::select! {
        biased;
        _ = cancel.cancelled() => Err("JMS_CLOSED".to_string()),
        _ = sleep(APPROVAL_LIMIT) => Err("JMS_TIMEOUT".to_string()),
        result = poll_approval(client, &status, POLL_INTERVAL) => result,
    };
    if matches!(&result, Err(code) if code == "JMS_CLOSED" || code == "JMS_TIMEOUT") {
        // DELETE 由独立会话定位当前审批单，不使用服务端传入的地址或工单号。
        // 网络中断时，清理请求不应阻塞用户取消或推迟超时返回。
        let close = client.delete(status);
        tokio::spawn(async move {
            let _ = timeout(Duration::from_secs(3), close.send()).await;
        });
    }
    result
}

async fn poll_approval(client: &Client, status: &Url, interval: Duration) -> Result<(), String> {
    loop {
        sleep(interval).await;
        let result = response_json(client.get(status.clone()), "JMS_PERMISSION").await?;
        match result["error"].as_str() {
            Some("login_confirm_wait") => continue,
            Some("login_confirm_error" | "login_confirm_rejected") => {
                return Err("JMS_APPROVAL_DENIED".into())
            }
            None if result["msg"] == "ok" => return Ok(()),
            _ => return Err("JMS_PROTOCOL".into()),
        }
    }
}

fn workbench_organizations(result: &Value) -> Result<Vec<Choice>, String> {
    let orgs = &result["user"]["workbench_orgs"];
    if orgs.is_null() {
        return Ok(Vec::new());
    }
    orgs.as_array()
        .ok_or("JMS_PROTOCOL")?
        .iter()
        .map(|org| {
            let name = org["name"]
                .as_str()
                .or_else(|| org["id"].as_str())
                .ok_or("JMS_PROTOCOL")?;
            choice(org, name, None).ok_or_else(|| "JMS_PROTOCOL".into())
        })
        .collect()
}

fn set_org_header(headers: &mut HeaderMap, org_id: &str) -> Result<(), String> {
    headers.insert(
        "x-jms-org",
        HeaderValue::from_str(org_id).map_err(|_| "JMS_PROTOCOL")?,
    );
    Ok(())
}

async fn verify_otp(
    client: &Client,
    origin: &Url,
    challenge: &Value,
    otp: &str,
) -> Result<Value, String> {
    // MFA 仅在原登录会话中验证，不跟随响应中的 URL，也不重发密码。
    let accepts_otp = challenge["data"]["choices"]
        .as_array()
        .is_some_and(|choices| choices.iter().any(|choice| choice == "otp"));
    if otp.is_empty() || !accepts_otp {
        return Err("JMS_MFA".into());
    }
    let request = client
        .post(endpoint(origin, CHALLENGE))
        .json(&json!({"type": "otp", "code": otp}));
    if response_json(request, "JMS_MFA").await?["msg"] != "ok" {
        return Err("JMS_MFA".into());
    }
    let finish = client.post(endpoint(origin, AUTH)).json(&json!({}));
    response_json(finish, "JMS_MFA").await
}

fn endpoint(origin: &Url, path: &str) -> Url {
    let mut url = origin.clone();
    url.set_path(path);
    url
}

async fn response_json(request: RequestBuilder, denied: &'static str) -> Result<Value, String> {
    let mut response = request.send().await.map_err(network_error)?;
    let status = response.status();
    if !status.is_success() {
        return Err(match status.as_u16() {
            301..=308 | 401 if denied == "JMS_PERMISSION" => "JMS_EXPIRED",
            400..=403 | 429 => denied,
            500..=599 => "JMS_NETWORK",
            _ => "JMS_PROTOCOL",
        }
        .into());
    }
    // 分块响应可能没有 Content-Length，按实际读取字节数限制大小。
    if response
        .content_length()
        .is_some_and(|n| n > MAX_RESPONSE as u64)
    {
        return Err("JMS_PROTOCOL".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(network_error)? {
        if chunk.len() > MAX_RESPONSE - bytes.len() {
            return Err("JMS_PROTOCOL".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| "JMS_PROTOCOL".into())
}

fn bearer_header(result: &Value) -> Result<HeaderValue, String> {
    match result["error"].as_str() {
        Some("mfa_required" | "mfa_failed") => return Err("JMS_MFA".into()),
        Some("login_confirm_error" | "login_confirm_rejected") => {
            return Err("JMS_APPROVAL_DENIED".into())
        }
        Some("login_confirm_wait") => return Err("JMS_PERMISSION".into()),
        Some(error) if !error.is_empty() => return Err("JMS_LOGIN".into()),
        _ => {}
    }
    let token = result["token"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or("JMS_LOGIN")?;
    if token.len() > 4096 || !token.bytes().all(|c| c.is_ascii_graphic()) {
        return Err("JMS_PROTOCOL".into());
    }
    let mut header =
        HeaderValue::from_str(&format!("Bearer {token}")).map_err(|_| "JMS_PROTOCOL")?;
    header.set_sensitive(true);
    Ok(header)
}

fn require_uuid(id: &str) -> Result<(), String> {
    let valid = id.len() == 36
        && id.bytes().enumerate().all(|(i, byte)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        });
    valid.then_some(()).ok_or_else(|| "JMS_PROTOCOL".into())
}

fn choices(data: Value, parse: fn(&Value) -> Option<Choice>) -> Result<Vec<Choice>, String> {
    let rows = data
        .as_array()
        .or_else(|| data["results"].as_array())
        .ok_or("JMS_PROTOCOL")?;
    Ok(rows.iter().filter_map(parse).collect())
}

fn asset_choice(row: &Value) -> Option<Choice> {
    if row["chkDisabled"] == true || row["meta"]["type"] != "asset" {
        return None;
    }
    let details = &row["meta"]["data"];
    if let Some(protocols) = details["protocols"].as_array() {
        if !protocols
            .iter()
            .filter_map(Value::as_str)
            .any(|p| p == "ssh" || p.starts_with("ssh/"))
        {
            return None;
        }
    }
    choice(
        row,
        row["name"]
            .as_str()
            .or_else(|| details["hostname"].as_str())?,
        details["ip"].as_str().or_else(|| row["title"].as_str()),
    )
}

fn account_choice(row: &Value) -> Option<Choice> {
    // 仅允许堡垒机代管登录；手工认证需在 Web CLI 内完成。
    if row["protocol"] != "ssh" || row["login_mode"] != "auto" {
        return None;
    }
    if let Some(actions) = row["actions"].as_array() {
        if !actions.iter().any(|a| a == "connect" || a == "all") {
            return None;
        }
    }
    choice(row, row["name"].as_str()?, row["username"].as_str())
}

fn choice(row: &Value, name: &str, detail: Option<&str>) -> Option<Choice> {
    let id = row["id"].as_str()?;
    require_uuid(id).ok()?;
    let label = match detail.filter(|v| !v.is_empty() && *v != name) {
        Some(value) => format!("{name} ({value})"),
        None => name.to_owned(),
    };
    if name.trim().is_empty() || label.len() > 1024 || label.chars().any(char::is_control) {
        return None;
    }
    Some(Choice {
        id: id.to_owned(),
        label,
    })
}
