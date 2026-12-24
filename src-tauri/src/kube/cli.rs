use std::{
    ffi::OsStr,
    io,
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
    time::timeout,
};

pub(super) async fn read_cap(input: impl AsyncRead + Unpin, limit: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    input.take(limit as u64 + 1).read_to_end(&mut bytes).await?;
    if bytes.len() > limit {
        return Err(io::Error::other("结果超过本机读取上限"));
    }
    Ok(bytes)
}

pub(crate) async fn run_cli(
    program: &str,
    args: &[&str],
    limit: usize,
    seconds: u64,
    kubeconfig: Option<&OsStr>,
) -> Result<Vec<u8>, String> {
    run_cli_input(program, args, limit, seconds, kubeconfig, None).await
}

pub(super) async fn run_cli_input(
    program: &str,
    args: &[&str],
    limit: usize,
    seconds: u64,
    kubeconfig: Option<&OsStr>,
    input: Option<&[u8]>,
) -> Result<Vec<u8>, String> {
    run_cli_output(program, args, limit, seconds, kubeconfig, input, false).await
}

pub(crate) async fn run_cli_output(
    program: &str,
    args: &[&str],
    limit: usize,
    seconds: u64,
    kubeconfig: Option<&OsStr>,
    input: Option<&[u8]>,
    include_stderr: bool,
) -> Result<Vec<u8>, String> {
    run_cli_status(
        program,
        args,
        limit,
        seconds,
        kubeconfig,
        input,
        include_stderr,
        false,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn run_cli_status(
    program: &str,
    args: &[&str],
    limit: usize,
    seconds: u64,
    kubeconfig: Option<&OsStr>,
    input: Option<&[u8]>,
    include_stderr: bool,
    diff_exit: bool,
) -> Result<Vec<u8>, String> {
    let mut command = cli_command(program, kubeconfig)?;
    command.args(args);
    run_configured_cli(command, program, limit, seconds, input, include_stderr, diff_exit).await
}

pub(super) async fn run_configured_cli(
    mut command: Command, program: &str, limit: usize, seconds: u64, input: Option<&[u8]>,
    include_stderr: bool, diff_exit: bool,
) -> Result<Vec<u8>, String> {
    let mut process = CliChild::spawn(command.stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped()))
        .map_err(|e| launch_error(program, e))?;
    let child = &mut process.child;
    let stdout = child.stdout.take().expect("piped stdout");
    let stderr = child.stderr.take().expect("piped stderr");
    let stdin = child.stdin.take();
    let result = timeout(Duration::from_secs(seconds), async {
        let (out, err, written) = tokio::try_join!(
            read_cap(stdout, limit),
            read_cap(stderr, if include_stderr { limit } else { 16384 }),
            async move {
                Ok(match (stdin, input) {
                    (Some(mut stdin), Some(input)) => stdin.write_all(input).await,
                    _ => Ok(()),
                })
            }
        )?;
        Ok::<_, io::Error>((child.wait().await?, out, err, written))
    })
    .await;
    let (status, out, err, written) = match result {
        Ok(Ok(result)) => result,
        Ok(Err(error)) => {
            let _ = process.kill().await;
            return Err(format!("无法读取 {program} 结果：{error}"));
        }
        Err(_) => {
            let _ = process.kill().await;
            return Err(format!("{program} 超时（{seconds} 秒），请检查网络连接或登录状态。"));
        }
    };
    if !(status.success() || (diff_exit && status.code() == Some(1) && !out.is_empty())) {
        let detail: String = String::from_utf8_lossy(&err)
            .trim()
            .chars()
            .take(1200)
            .collect();
        return Err(if detail.is_empty() {
            format!("{program} 退出：{status}")
        } else {
            detail
        });
    }
    written.map_err(|e| format!("无法向 {program} 发送数据：{e}"))?;
    let mut out = out;
    if include_stderr {
        out.extend(err);
    }
    Ok(out)
}

pub(super) fn launch_error(program: &str, error: io::Error) -> String {
    if error.kind() == io::ErrorKind::NotFound {
        format!("找不到 {program}，请安装后重试。")
    } else {
        format!("无法启动 {program}：{error}")
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn cli_path() -> Result<std::ffi::OsString, String> {
    let mut paths = std::env::var_os("PATH")
        .map(|v| std::env::split_paths(&v).collect::<Vec<_>>())
        .unwrap_or_default();
    paths.extend(["/opt/homebrew/bin".into(), "/usr/local/bin".into()]);
    std::env::join_paths(paths).map_err(|e| e.to_string())
}

pub(super) fn cli_command(program: &str, kubeconfig: Option<&OsStr>) -> Result<Command, String> {
    let managed_kubectl = if program == "kubectl" {
        super::kubectl_versions::current_managed_kubectl()
    } else {
        None
    };
    let mut command = if let Some(bin_path) = managed_kubectl {
        Command::new(bin_path)
    } else {
        let executable = match (cfg!(windows), program) {
            (true, "az") => "az.cmd",
            (true, "gcloud") => "gcloud.cmd",
            _ => program,
        };
        Command::new(executable)
    };
    #[cfg(target_os = "macos")]
    command.env("PATH", cli_path()?);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    if let Some(config) = kubeconfig {
        command.env("KUBECONFIG", config);
    }
    if program == "helm" {
        // Helm's environment overrides the server and credentials in the selected kubeconfig.
        for name in [
            "HELM_KUBEAPISERVER", "HELM_KUBECAFILE", "HELM_KUBEASGROUPS", "HELM_KUBEASUSER",
            "HELM_KUBECONTEXT", "HELM_KUBETOKEN", "HELM_KUBEINSECURE_SKIP_TLS_VERIFY", "HELM_KUBETLS_SERVER_NAME",
        ] {
            command.env_remove(name);
        }
    }
    if program == "argocd" {
        for name in ["ARGOCD_OPTS", "ARGOCD_SERVER", "ARGOCD_AUTH_TOKEN", "ARGOCD_CONTEXT", "KUBECTL_EXTERNAL_DIFF"] {
            command.env_remove(name);
        }
    }
    Ok(command)
}

pub(super) struct CliChild {
    pub(super) child: Child,
    _parent_liveness: Option<tokio::process::ChildStdin>,
}

impl CliChild {
    pub(super) fn spawn(command: &mut Command) -> io::Result<Self> {
        #[cfg(unix)]
        command.process_group(0);
        Ok(Self { child: command.kill_on_drop(true).spawn()?, _parent_liveness: None })
    }

    pub(super) fn spawn_forward(command: &mut Command) -> io::Result<Self> {
        #[cfg(not(unix))]
        { Self::spawn(command) }
        #[cfg(unix)]
        {
            let original = command.as_std();
            let mut guard = Command::new(std::env::current_exe()?);
            guard.arg(crate::kube_process_guard::ARGUMENT).arg(original.get_program()).args(original.get_args());
            for (name, value) in original.get_envs() {
                match value { Some(value) => { guard.env(name, value); }, None => { guard.env_remove(name); } }
            }
            if let Some(dir) = original.get_current_dir() { guard.current_dir(dir); }
            guard.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
            let mut process = Self::spawn(&mut guard)?;
            process._parent_liveness = process.child.stdin.take();
            Ok(process)
        }
    }

    pub(super) async fn kill(&mut self) -> io::Result<()> {
        self.kill_group();
        self.child.kill().await
    }

    pub(super) fn kill_group(&self) {
        // shortcut: descendants that detach from kubectl's process group need separate supervision.
        #[cfg(unix)]
        if let Some(pid) = self.child.id() {
            crate::pty::kill_local_process_group(pid);
        }
        #[cfg(windows)]
        if let Some(pid) = self.child.id() {
            crate::pty::kill_windows_process_tree(pid);
        }
    }
}

impl Drop for CliChild {
    fn drop(&mut self) {
        self.kill_group();
    }
}
