use crate::{normalize_pairing_code, parse_trust_key};
use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Invitation {
    pub version: u8,
    pub code: String,
    pub relay: String,
    pub trust_key: String,
    pub expires_at_ms: u64,
    pub allow_insecure_ws: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub offer_readonly_auto: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub offer_desktop: bool,
    pub log_dirs: Vec<String>,
    pub db_env: Vec<String>,
    pub ssh_targets: Vec<String>,
    pub docker: bool,
    pub kube: bool,
    pub label: String,
    pub role: String,
}

impl Invitation {
    pub fn validate(&self, now_ms: u64) -> Result<Duration, String> {
        if self.version != 1 {
            return Err("不支持的邀请版本 / unsupported invitation version".into());
        }
        let remaining = self.expires_at_ms.saturating_sub(now_ms) / 1000;
        if remaining == 0 {
            return Err("邀请已过期，请重新导出 / invitation expired".into());
        }
        for s in self
            .log_dirs
            .iter()
            .chain(&self.db_env)
            .chain(&self.ssh_targets)
            .chain([
                &self.label,
                &self.role,
                &self.relay,
                &self.trust_key,
                &self.code,
            ])
        {
            if s.len() > 2048 || s.chars().any(char::is_control) {
                return Err("Invalid invitation field".into());
            }
        }
        for spec in &self.db_env {
            let (alias, env) = spec.split_once('=').unwrap_or(("", spec));
            let mut name = env.bytes();
            if !name
                .next()
                .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
                || !name.all(|b| b.is_ascii_alphanumeric() || b == b'_')
                || !alias
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
            {
                return Err(
                    "填写数据库环境变量名，例如 prod=MYSQL_RO_DSN；请勿填写连接串或密码。".into(),
                );
            }
        }
        let url = url::Url::parse(&self.relay).map_err(|e| e.to_string())?;
        if url.host_str().is_none()
            || !(url.scheme() == "wss" || (url.scheme() == "ws" && self.allow_insecure_ws))
        {
            return Err("Use a WSS relay or explicitly approve LAN WS".into());
        }
        if !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err("邀请中的中继地址不能包含凭据、查询或片段".into());
        }
        parse_trust_key(&self.trust_key)?;
        normalize_pairing_code(&self.code)?;
        Ok(Duration::from_secs(remaining.min(24 * 3600)))
    }
}
