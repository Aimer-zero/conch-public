//! Per-application startup wrappers. Never modify user dotfiles; remote wrappers use a private temporary directory.
use portable_pty::CommandBuilder;
use std::path::Path;
const ZSHENV: &str = include_str!("../shell/zshenv");
const ZPROFILE: &str = include_str!("../shell/zprofile");
const ZSHRC: &str = include_str!("../shell/zshrc");
const BASHRC: &str = include_str!("../shell/bashrc");
const ENVIRONMENT: &str = include_str!("../shell/environment");
pub fn configure(cmd: &mut CommandBuilder, shell: &str, dir: &Path) -> Result<(), String> {
    let name = Path::new(shell)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    if !["zsh", "bash"].contains(&name) {
        return Ok(());
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| e.to_string())?;
    }
    for (file, text) in [(".zshenv", ZSHENV), (".zprofile", ZPROFILE), (".zshrc", ZSHRC), ("bashrc", BASHRC), ("environment", ENVIRONMENT)] {
        if std::fs::read_to_string(dir.join(file)).ok().as_deref() == Some(text) {
            continue;
        }
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let temp = dir.join(format!(
            "{file}.{}.{}.tmp",
            std::process::id(),
            SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::write(&temp, text).map_err(|e| e.to_string())?;
        std::fs::rename(&temp, dir.join(file)).map_err(|e| e.to_string())?;
    }
    cmd.env("CONCH_INTEGRATION_DIR", dir);
    if name == "zsh" {
        cmd.env(
            "CONCH_USER_ZDOTDIR",
            std::env::var_os("ZDOTDIR").unwrap_or_default(),
        );
        cmd.env("CONCH_INTEGRATION_DIR", dir);
        cmd.env("ZDOTDIR", dir);
        // Finder starts with a minimal PATH. Match macOS Terminal's login zsh so
        // ~/.zprofile can initialize Homebrew/toolchains before ~/.zshrc runs.
        #[cfg(target_os = "macos")]
        cmd.arg("-l");
    } else {
        cmd.arg("--rcfile");
        cmd.arg(dir.join("bashrc"));
    }
    cmd.arg("-i");
    Ok(())
}

/// Disposable startup files only; the parent owns cleanup after the interactive shell exits.
/// tmux runs this parent inside its pane, so disconnecting a client cannot remove live hooks.
pub fn remote_script() -> String {
    let mut s = String::from("umask 077\nconch_dir=$(mktemp -d \"${TMPDIR:-/tmp}/conch-shell.XXXXXXXX\") || exec \"${SHELL:-/bin/sh}\" -l\ntrap 'rm -rf -- \"$conch_dir\"' EXIT\n");
    for (name, content) in [(".zshenv", ZSHENV), (".zprofile", ZPROFILE), (".zshrc", ZSHRC), ("bashrc", BASHRC), ("environment", ENVIRONMENT)] {
        s.push_str(&format!("cat >\"$conch_dir/{name}\" <<'CONCH_SCRIPT_END'\n{content}\nCONCH_SCRIPT_END\n"));
    }
    s.push_str("export CONCH_INTEGRATION_DIR=$conch_dir\ncase ${SHELL##*/} in\nzsh) export CONCH_USER_ZDOTDIR=${ZDOTDIR:-$HOME}; export ZDOTDIR=$conch_dir; \"$SHELL\" -il ;;\nbash) CONCH_LOGIN_SHELL=1 \"$SHELL\" --rcfile \"$conch_dir/bashrc\" -i ;;\n*) \"${SHELL:-/bin/sh}\" -l ;;\nesac\n");
    s
}
pub fn tmux_name(name: &str) -> bool {
    name.starts_with("conch-") && name.len() <= 64 && name.len() > 6 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}
pub fn auto_tmux_session_name(sid: &str) -> String {
    let suffix: String = sid
        .bytes()
        .filter(|b| b.is_ascii_alphanumeric())
        .take(24)
        .map(|b| (b as char).to_ascii_lowercase())
        .collect();
    if suffix.is_empty() {
        "conch-auto-default".into()
    } else {
        format!("conch-auto-{suffix}")
    }
}
pub fn remote_command_graceful_tmux(name: &str) -> Result<String, String> {
    if !tmux_name(name) {
        return Err("无效的持久会话名称".into());
    }
    let shell = format!("sh -c {}", shell_quote(&remote_script()));
    let script = format!(
        "conch_tmux_ok=0\n\
         if command -v tmux >/dev/null 2>&1; then\n\
           conch_tv=$(tmux -V 2>/dev/null)\n\
           conch_tv=${{conch_tv#tmux }}\n\
           conch_tv=${{conch_tv#next-}}\n\
           case \"$conch_tv\" in\n\
             *.*)\n\
               conch_tmaj=${{conch_tv%%.*}}\n\
               conch_trest=${{conch_tv#*.}}\n\
               conch_tmin=${{conch_trest%%[!0-9]*}}\n\
               case \"$conch_tmaj:$conch_tmin\" in\n\
                 *[!0-9:]*|:*|*:) ;;\n\
                 *) if [ \"$conch_tmaj\" -gt 3 ] || {{ [ \"$conch_tmaj\" -eq 3 ] && [ \"$conch_tmin\" -ge 3 ]; }}; then conch_tmux_ok=1; fi ;;\n\
               esac ;;\n\
           esac\n\
         fi\n\
         if [ \"$conch_tmux_ok\" -eq 1 ]; then\n\
           exec tmux -L conch -f /dev/null start-server \\; set-option -g allow-passthrough on \\; new-session -A -s {} {}\n\
         fi\n\
         exec {}",
        shell_quote(name),
        shell_quote(&shell),
        shell
    );
    Ok(format!("sh -c {}", shell_quote(&script)))
}
pub fn remote_command_with_options(persistent: Option<&str>, auto_tmux_name: Option<&str>) -> Result<String, String> {
    let shell = format!("sh -c {}", shell_quote(&remote_script()));
    match (persistent, auto_tmux_name) {
        (Some(name), _) if tmux_name(name) => Ok(format!("exec tmux -L conch -f /dev/null start-server \\; set-option -g allow-passthrough on \\; new-session -A -s {} {}", shell_quote(name), shell_quote(&shell))),
        (Some(_), _) => Err("无效的持久会话名称".into()),
        (None, Some(auto_name)) => remote_command_graceful_tmux(auto_name),
        (None, None) => Ok(shell),
    }
}
pub fn shell_quote(s: &str) -> String { format!("'{}'", s.replace('\'', "'\\''")) }
