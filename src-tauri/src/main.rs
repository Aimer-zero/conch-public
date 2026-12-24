// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    #[cfg(unix)]
    if let Some(code) = conch_lib::kube_process_guard::helper_mode() { std::process::exit(code); }
    if let Some(code) = conch_lib::update_install::helper_mode() { std::process::exit(code); }
    if let Some(code) = conch_lib::mcp::cli::maybe_run_cli() { std::process::exit(code); }
    if let Some(code) = conch_lib::cli_control::maybe_run_control_cli() { std::process::exit(code); }
    conch_lib::run()
}
