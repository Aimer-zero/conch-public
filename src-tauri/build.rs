fn main() {
    println!("cargo:rerun-if-env-changed=CONCH_UPDATE_URL");
    println!("cargo:rerun-if-env-changed=CONCH_UPDATE_PUBLIC_KEY");
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=shell");
    println!("cargo:rerun-if-changed=../dist");
    println!("cargo:rerun-if-changed=../package.json");
    for path in ["HEAD", "index", "refs/heads"] {
        if let Ok(output) = std::process::Command::new("git").args(["rev-parse", "--git-path", path]).output() {
            if output.status.success() {
                println!("cargo:rerun-if-changed={}", String::from_utf8_lossy(&output.stdout).trim());
            }
        }
    }
    let revision = std::process::Command::new("git").args(["rev-parse", "--short=12", "HEAD"]).output()
        .ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_else(|| "unknown".into());
    let dirty = std::process::Command::new("git").args(["status", "--porcelain", "--untracked-files=normal", "--", ".", "../src", "../package.json", "../pnpm-lock.yaml"])
        .output().map_or(true, |o| !o.status.success() || !o.stdout.is_empty());
    println!("cargo:rustc-env=CONCH_BUILD_REVISION={revision}{}", if dirty { "-modified" } else { "" });
    let built = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    println!("cargo:rustc-env=CONCH_BUILD_TIME={built}");
    tauri_build::build()
}
