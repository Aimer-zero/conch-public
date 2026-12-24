use super::Scope;

#[cfg(unix)]
use {
    super::{cli_command, CliChild, ConfigSnapshot},
    std::{
        os::unix::fs::{FileTypeExt, PermissionsExt},
        process::Stdio,
        sync::{Arc, Mutex},
        time::{Duration, Instant},
    },
    tokio::io::AsyncReadExt,
};

#[cfg(unix)]
const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
#[cfg(unix)]
const LEASE: Duration = Duration::from_secs(30);
#[cfg(unix)]
const PROXY_PARENT_GUARD: &str = r#"
    socket=$1
    shift
    kubectl "$@" </dev/null &
    proxy=$!
    trap 'trap "" TERM; kill -TERM 0 2>/dev/null || :
          wait "$proxy" 2>/dev/null || :
          unlink "$socket" 2>/dev/null || :' EXIT
    exec 1>&-
    read -r unused || :
"#;

pub(super) struct RolloutWire {
    #[cfg(unix)]
    client: reqwest::Client,
    #[cfg(unix)]
    lease: Arc<Mutex<Option<Process>>>,
    #[cfg(unix)]
    expires: Instant,
}

#[cfg(unix)]
struct Process {
    child: CliChild,
    _socket_directory: tempfile::TempDir,
    _config: ConfigSnapshot,
}

impl RolloutWire {
    pub(super) async fn start(scope: &Scope, rollout: &str, fingerprint: u64) -> Result<Option<Self>, String> {
        let replicasets = scope.path("apps/replicasets")?;
        let paths = format!("^{}(/status)?$,^{}$", regex::escape(rollout), regex::escape(&replicasets));
        Self::start_allowed(scope, &paths, fingerprint).await
    }

    #[cfg(unix)]
    pub(super) async fn start_allowed(scope: &Scope, paths: &str, fingerprint: u64) -> Result<Option<Self>, String> {
        let Some(config) = scope.snapshot_config(Some(fingerprint))? else { return Ok(None); };
        Ok(Self::start_local(scope, paths, config).await)
    }

    #[cfg(unix)]
    async fn start_local(scope: &Scope, paths: &str, config: ConfigSnapshot) -> Option<Self> {
        let directory = tempfile::Builder::new()
            .prefix("conch-r-")
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir().ok()?;
        if directory.path().metadata().ok()?.permissions().mode() & 0o777 != 0o700 {
            return None;
        }
        let socket = directory.path().join("api");
        let client = reqwest::Client::builder()
            .unix_socket(socket.clone())
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .timeout(REQUEST_TIMEOUT)
            .build().ok()?;
        // The pipe closes on process exit, including crashes where Rust destructors cannot run.
        let mut command = cli_command("/bin/sh", Some(config.paths.as_os_str())).ok()?;
        command.args(["-c", PROXY_PARENT_GUARD, "conch-rollout-proxy"]).arg(&socket)
            .arg(format!("--context={}", scope.context))
            .args(["--request-timeout=8s", "proxy", "--append-server-path=true", "--accept-hosts=^localhost$"])
            .arg(format!("--accept-paths={paths}"))
            .arg("--reject-methods=^(POST|PUT|DELETE|CONNECT|OPTIONS|TRACE)$")
            .arg("--unix-socket").arg(&socket)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        let mut child = CliChild::spawn(&mut command).ok()?;
        let mut stdout = child.child.stdout.take()?;
        let ready = format!("Starting to serve on {}\n", socket.display());
        let mut received = vec![0; ready.len()];
        tokio::time::timeout(Duration::from_millis(700), stdout.read_exact(&mut received)).await.ok()?.ok()?;
        if received != ready.as_bytes() || !socket.metadata().ok()?.file_type().is_socket() {
            return None;
        }
        let lease = Arc::new(Mutex::new(Some(Process { child, _socket_directory: directory, _config: config })));
        let process = Arc::downgrade(&lease);
        tokio::spawn(async move {
            tokio::time::sleep(LEASE).await;
            if let Some(lease) = process.upgrade() {
                if let Ok(mut active) = lease.lock() {
                    active.take();
                }
            }
        });
        Some(Self { client, lease, expires: Instant::now() + LEASE })
    }

    #[cfg(not(unix))]
    pub(super) async fn start_allowed(_scope: &Scope, _paths: &str, _fingerprint: u64) -> Result<Option<Self>, String> {
        Ok(None)
    }

    #[cfg(unix)]
    fn active(&self) -> bool {
        self.expires.saturating_duration_since(Instant::now()) > REQUEST_TIMEOUT
            && self.lease.lock().is_ok_and(|mut slot| {
                if slot.as_mut().is_some_and(|process| matches!(process.child.child.try_wait(), Ok(None))) {
                    true
                } else {
                    slot.take();
                    false
                }
            })
    }

    #[cfg(unix)]
    pub(super) async fn request(&self, scope: &Scope, path: &str, patch: Option<&[u8]>, fingerprint: u64, limit: usize) -> Result<Option<Vec<u8>>, String> {
        scope.verify_config(fingerprint)?;
        if !self.active() {
            return Ok(None);
        }
        let url = format!("http://localhost{path}");
        let request = if let Some(patch) = patch {
            self.client.patch(url).header("Content-Type", "application/json-patch+json").body(patch.to_vec())
        } else {
            self.client.get(url)
        };
        let response = request.header("Accept", "application/json").send().await;
        let mut response = match response {
            Ok(response) => response,
            // This refers to the local Unix socket. No HTTP request reached kubectl.
            Err(error) if error.is_connect() => {
                if let Ok(mut active) = self.lease.lock() {
                    active.take();
                }
                return Ok(None);
            }
            Err(_) => return Err("Kubernetes 操作未获确认，请核对当前状态。".into()),
        };
        let status = response.status();
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| "Kubernetes 响应中断，请核对当前状态。")? {
            if body.len() + chunk.len() > limit {
                return Err("Kubernetes 响应超过读取上限。".into());
            }
            body.extend_from_slice(&chunk);
        }
        scope.verify_config(fingerprint)?;
        if !status.is_success() {
            let error = serde_json::from_slice::<serde_json::Value>(&body).unwrap_or_default();
            let reason = super::text(&error["reason"]);
            let message = super::text(&error["message"]).chars().take(1000).collect::<String>();
            return Err(format!("Error from server ({}): {}", if reason.is_empty() { status.as_str() } else { reason }, message));
        }
        Ok(Some(body))
    }

    #[cfg(not(unix))]
    pub(super) async fn request(&self, _scope: &Scope, _path: &str, _patch: Option<&[u8]>, _fingerprint: u64, _limit: usize) -> Result<Option<Vec<u8>>, String> {
        Ok(None)
    }
}
