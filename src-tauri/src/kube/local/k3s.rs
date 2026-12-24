use serde_json::Value;
use url::Url;

const INVALID: &str = "k3s kubeconfig 无效或上下文引用不完整 / Invalid k3s kubeconfig or unresolved context references";
const INVALID_HOST: &str = "无效的服务器地址 / Invalid server address";

pub(super) struct K3sConfig {
    config: Value,
    cluster_index: usize,
    endpoint: Url,
}

fn rename_default(field: &mut Value, name: &str) {
    if field.as_str() == Some("default") {
        *field = name.into();
    }
}

impl K3sConfig {
    pub(super) fn parse(raw: &str, name: &str) -> Result<Self, String> {
        // Syntax errors can contain the source line, including client credentials.
        let mut config: Value = serde_saphyr::from_str(raw).map_err(|_| INVALID)?;
        let contexts = config["contexts"].as_array().ok_or(INVALID)?;
        let current = config["current-context"].as_str().unwrap_or_default();
        let active = match (current, contexts.as_slice()) {
            ("", [only]) => only,
            _ => contexts
                .iter()
                .find(|c| c["name"] == current)
                .ok_or(INVALID)?,
        };
        let context = &active["context"];
        if let Some(user) = context["user"].as_str().filter(|user| !user.is_empty()) {
            if !config["users"]
                .as_array()
                .is_some_and(|users| users.iter().any(|u| u["name"] == user))
            {
                return Err(INVALID.into());
            }
        }
        let cluster = context["cluster"].as_str().ok_or(INVALID)?;
        let clusters = config["clusters"].as_array().ok_or(INVALID)?;
        let cluster_index = clusters
            .iter()
            .position(|c| c["name"] == cluster)
            .ok_or(INVALID)?;
        let endpoint = clusters[cluster_index]["cluster"]["server"]
            .as_str()
            .and_then(super::super::kube_api_endpoint)
            .and_then(|url| Url::parse(&url).ok())
            .ok_or(INVALID)?;
        for group in ["clusters", "users", "contexts"] {
            let Some(entries) = config[group].as_array_mut() else {
                if group == "users" && config[group].is_null() {
                    continue;
                }
                return Err(INVALID.into());
            };
            if entries.iter().any(|e| e["name"] == "default")
                && entries.iter().any(|e| e["name"] == name)
            {
                return Err(INVALID.into());
            }
            for entry in entries {
                let key = entry.get_mut("name").ok_or(INVALID)?;
                rename_default(key, name);
                if group == "contexts" {
                    let context = entry["context"].as_object_mut().ok_or(INVALID)?;
                    for field in ["cluster", "user"] {
                        if let Some(value) = context.get_mut(field) {
                            rename_default(value, name);
                        }
                    }
                }
            }
        }
        if let Some(current) = config.get_mut("current-context") {
            rename_default(current, name);
        }
        Ok(Self {
            config,
            cluster_index,
            endpoint,
        })
    }

    pub(super) fn local_forward_port(&self) -> Option<u16> {
        self.endpoint.port().filter(|port| *port >= 1024 && self.endpoint.host_str() == Some("127.0.0.1"))
    }

    pub(super) fn remote_port(&self) -> u16 {
        self.endpoint
            .port_or_known_default()
            .expect("validated HTTP(S) endpoint")
    }

    pub(super) fn for_target(
        mut self,
        host: &str,
        tunnel_port: Option<u16>,
    ) -> Result<String, String> {
        let host = host.trim();
        if host.is_empty()
            || host.len() > 253
            || !host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || ".-:[]".contains(c))
        {
            return Err(INVALID_HOST.into());
        }
        let original = self.endpoint.host_str().ok_or(INVALID)?;
        let loopback = matches!(original, "localhost" | "127.0.0.1" | "0.0.0.0" | "[::1]");
        let cluster = &mut self.config["clusters"][self.cluster_index]["cluster"];
        if tunnel_port.is_some() || loopback {
            if tunnel_port.is_some() && !loopback && cluster["tls-server-name"].is_null() {
                cluster["tls-server-name"] = original.trim_matches(['[', ']']).into();
            }
            let host = if host.contains(':') && !host.starts_with('[') {
                format!("[{host}]")
            } else {
                host.to_owned()
            };
            self.endpoint
                .set_host(Some(&host))
                .map_err(|_| INVALID_HOST)?;
            if let Some(port) = tunnel_port {
                self.endpoint
                    .set_port(Some(port))
                    .map_err(|_| INVALID_HOST)?;
            }
            cluster["server"] = self.endpoint.as_str().trim_end_matches('/').into();
        }
        serde_saphyr::to_string(&self.config).map_err(|_| INVALID.into())
    }
}
