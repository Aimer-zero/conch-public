/// Apply a directory as data, never interpolate it as executable shell syntax.
/// The grouped command only runs if changing directory succeeded.
pub fn in_directory(command: &str, directory: &str, windows: bool) -> Result<String, String> {
    if directory.is_empty() || directory.len() > 4096
        || directory.chars().any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')) {
        return Err("工作目录为空、过长或包含控制字符".into());
    }
    if windows {
        let bytes = directory.as_bytes();
        if !(directory.starts_with("\\\\") || (bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && &bytes[1..3] == b":\\")) {
            return Err("Windows 工作目录必须为绝对路径".into());
        }
        let quoted = directory.replace('\'', "''");
        Ok(format!("Set-Location -LiteralPath '{quoted}' -ErrorAction Stop\n{command}"))
    } else {
        let quote = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
        let path = if directory == "~" { "\"$HOME\"".to_string() }
            else if let Some(rest) = directory.strip_prefix("~/") { format!("\"$HOME\"/{}", quote(rest)) }
            else if directory.starts_with('/') { quote(directory) }
            else { return Err("工作目录必须为绝对路径或 ~/ 路径".into()); };
        Ok(format!("cd -- {path} && (\n{command}\n)"))
    }
}
