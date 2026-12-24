//! Application lifecycle, managed Tauri state initialization, native menus, tray icon,
//! and window/exit event handling extracted from `lib.rs`.

use tauri::Manager;

pub(crate) async fn close_application_tools<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    app.state::<crate::kube::object_actions::Plans>().discard_previews();
    app.state::<crate::commands::LlmAborts>().cancel_all();
    app.state::<crate::tunnels::TunnelManager>().shutdown_all();
    app.state::<crate::recording::Recordings>().close_all();
    app.state::<crate::sftp_external_edit::ExternalEditManager>().stop_all();
    let forwards = app.state::<crate::kube::pod_tools::Forwards>();
    let shares = app.state::<crate::kube::relay_share::ClusterShares>();
    let logs = app.state::<crate::kube::pod_tools::LogStreams>();
    let docker_logs = app.state::<crate::docker_ops::DockerLogStreams>();
    let watches = app.state::<crate::kube::watch::Watches>();
    let catalog_watcher = app.state::<crate::kube::local::watcher::CatalogWatcher>();
    let cloud_logins = app.state::<crate::kube::cloud_login::Logins>();
    let sessions = app.state::<crate::pty::SessionManager>();
    let mcp_server = app.state::<crate::mcp::McpServerState>();
    let scheduler = app.state::<crate::scheduler::SchedulerState>();
    let remote_assist = app.state::<crate::mcp_client::RemoteAssistManager>();
    let fn_socket = app.state::<crate::ai_tools::functions_socket::FunctionsSocketServer>();
    app.state::<crate::ai_tools::background::BackgroundAiState>().cancel_all();
    crate::sql_client::pool::evict_all_idle();
    let cleanup = async {
        tokio::join!(
            forwards.shutdown(),
            shares.shutdown(),
            logs.shutdown(),
            docker_logs.shutdown(),
            watches.shutdown(),
            catalog_watcher.shutdown(),
            sessions.close_all(),
            cloud_logins.shutdown(),
            mcp_server.shutdown(),
            scheduler.shutdown(),
            remote_assist.shutdown(),
            fn_socket.shutdown(),
            crate::ssh_tunnel::close_all_pooled_tunnels()
        );
    };
    // Bound Quit if the OS stalls during process reaping.
    if tokio::time::timeout(std::time::Duration::from_secs(3), cleanup)
        .await
        .is_err()
    {
        eprintln!("[conch] application tool cleanup timed out");
    }
}

pub(crate) fn block_application_exit(app: &tauri::AppHandle) -> bool {
    app.state::<crate::compose::release::Dispatch>()
        .block_exit(app, || app.state::<crate::sftp_editor::DirtyEditors>().block_exit(app))
}

#[cfg(unix)]
pub(crate) fn handle_terminate_signal(app: tauri::AppHandle) -> std::io::Result<()> {
    use tokio::signal::unix::{signal, SignalKind};
    let mut terminate = {
        let runtime = tauri::async_runtime::handle();
        let _entered = runtime.inner().enter();
        signal(SignalKind::terminate())?
    };
    tauri::async_runtime::spawn(async move {
        while terminate.recv().await.is_some() {
            app.exit(0);
        }
    });
    Ok(())
}

pub(crate) fn build_app_menu(app: &tauri::AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    let menu = tauri::menu::Menu::default(app)?;
    #[cfg(target_os = "macos")]
    {
        // The native predefined Quit calls NSApp.terminate directly, bypassing ExitRequested.
        let quit_text = tauri::menu::PredefinedMenuItem::quit(app, None)?.text()?;
        for item in menu.items()? {
            if let Some(submenu) = item.as_submenu() {
                for (index, entry) in submenu.items()?.iter().enumerate() {
                    if entry
                        .as_predefined_menuitem()
                        .is_some_and(|item| item.text().ok().as_deref() == Some(&quit_text))
                    {
                        submenu.remove_at(index)?;
                        submenu.insert(
                            &tauri::menu::MenuItem::with_id(
                                app,
                                "conch-quit",
                                &quit_text,
                                true,
                                Some("CmdOrCtrl+Q"),
                            )?,
                            index,
                        )?;
                    }
                }
            }
        }
    }
    Ok(menu)
}

#[cfg(windows)]
#[tauri::command]
pub(crate) fn popup_application_menu(window: tauri::WebviewWindow, x: f64, y: f64) -> Result<(), String> {
    let menu = window.menu().ok_or("menu_unavailable")?;
    window.popup_menu_at(&menu, tauri::LogicalPosition::new(x, y))
        .map_err(|error| error.to_string())
}

#[cfg(windows)]
fn hide_native_caption_brand(hwnd: *mut std::ffi::c_void) {
    #[repr(C)]
    struct NonClientOptions {
        flags: u32,
        mask: u32,
    }
    #[link(name = "uxtheme")]
    unsafe extern "system" {
        fn SetWindowThemeAttribute(
            hwnd: *mut std::ffi::c_void,
            attribute: i32,
            options: *const NonClientOptions,
            size: u32,
        ) -> i32;
    }
    // Hide only the caption's branding; keep native controls, system menu, and the
    // actual title/icon used by taskbar previews, Alt+Tab and accessibility.
    const WTA_NONCLIENT: i32 = 1;
    const WTNCA_NODRAWCAPTION: u32 = 1;
    const WTNCA_NODRAWICON: u32 = 2;
    let flags = WTNCA_NODRAWCAPTION | WTNCA_NODRAWICON;
    let options = NonClientOptions { flags, mask: flags };
    // SAFETY: Tauri supplies a live HWND on the UI thread; options has the WTA_OPTIONS ABI.
    let result = unsafe {
        SetWindowThemeAttribute(hwnd, WTA_NONCLIENT, &options, std::mem::size_of::<NonClientOptions>() as u32)
    };
    if result < 0 {
        eprintln!("[conch] native caption styling unavailable: HRESULT {result:#010x}");
    }
}

fn manage_kube_states(app: &tauri::App, dir: &std::path::Path, store: &crate::store::Store) {
    let cache = app
        .path()
        .app_cache_dir()
        .map_err(|_| "无法确定应用缓存目录。".to_string());
    if let Err(error) = crate::kube::prepare_snapshot_root(cache) {
        eprintln!("[conch] {error}");
    }
    let kube_profiles = crate::kube::aks::Profiles(dir.join("aks"));
    app.manage(kube_profiles.clone());
    app.manage(crate::kube::discovery::Catalog::default());
    app.manage(crate::kube::connection::ClusterConnections::default());
    let catalog_watcher = crate::kube::local::watcher::CatalogWatcher::default();
    catalog_watcher.start(app.handle().clone(), kube_profiles);
    app.manage(catalog_watcher);
    app.manage(crate::kube::cloud_login::Logins::default());
    app.manage(crate::kube::operations::Plans::default());
    app.manage(crate::kube::object_actions::Plans::default());
    app.manage(crate::kube::create::Plans::default());
    app.manage(crate::kube::helm::Plans::default());
    app.manage(crate::kube::pod_tools::LogStreams::default());
    app.manage(crate::kube::node_shell::Plans::default());
    app.manage(crate::kube::watch::Watches::default());
    app.manage(crate::kube::windows::Windows::default());
    app.manage(crate::kube::relay_share::ClusterShares::default());
    crate::kube::client_pool::init_mode_from_store(store);
    app.manage(crate::kube::pod_tools::Forwards::restore(store));
}

fn manage_core_and_ops_states(
    app: &tauri::App,
    dir: &std::path::Path,
    store: crate::store::Store,
    t0: std::time::Instant,
) {
    app.manage(std::sync::Mutex::new(store));
    app.manage(crate::pty::SessionManager::new());
    app.manage(crate::docker_ops::DockerLogStreams::default());
    app.manage(
        crate::recording::Recordings::new(dir.join("recordings")).expect("recordings directory"),
    );
    app.manage(crate::sftp::Transfers::default());
    app.manage(crate::transfer_queue::Queue::default());
    app.manage(crate::sftp_editor::DirtyEditors::default());
    app.manage(crate::sftp_editor::DraftDocuments::default());
    app.manage(crate::sftp_external_edit::ExternalEditManager::default());
    app.manage(crate::zmodem::ZmodemSessions::new());
    app.manage(crate::ftp::FtpState::default());
    app.manage(crate::ftp::FtpTransfers::default());
    app.manage(crate::tunnels::TunnelManager::default());
    app.manage(crate::commands::LlmAborts(std::sync::Mutex::new(
        std::collections::HashMap::new(),
    )));
    app.manage(crate::auth::Challenges::default());
    app.manage(crate::updater::Updates::default());
    app.manage(crate::compose::release::Dispatch::default());
    app.manage(crate::agent_policy::Approvals::default());
    app.manage(crate::agent_target::Targets::default());
    app.manage(crate::mcp::McpServerState::default());
    app.state::<crate::mcp::McpServerState>()
        .init_from_store(app.handle().clone());
    app.manage(crate::mcp_client::RemoteAssistManager::default());
    app.manage(crate::scheduler::SchedulerState::default());
    app.state::<crate::scheduler::SchedulerState>()
        .start(app.handle().clone());
    app.manage(crate::notifications::NotificationRegistry::default());
    app.manage(crate::session_diagnostics::SessionDiagnostics::default());
    app.manage(crate::serial::SerialSessions::default());
    app.manage(crate::ai_tools::background::BackgroundAiState::default());
    let fn_socket = crate::ai_tools::functions_socket::FunctionsSocketServer::default();
    fn_socket.start(app.handle().clone());
    app.manage(fn_socket);
    app.manage(crate::StartTime(t0));
    app.manage(crate::batch_ops::OpsEpoch(format!(
        "{:?}",
        std::time::SystemTime::now()
    )));
}

#[tauri::command]
pub fn app_hide_to_tray(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(w) = app.get_webview_window("main") {
        w.hide().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub fn show_main_window(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
    Ok(())
}

#[tauri::command]
pub fn app_quit(app: tauri::AppHandle) {
    app.exit(0);
}

fn build_system_tray(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    use tauri::{
        menu::{Menu, MenuItem, PredefinedMenuItem, Submenu},
        tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
        Emitter,
    };
    let show_item = MenuItem::with_id(app, "tray-show", "打开 Conch / Show Conch", true, None::<&str>)?;
    let new_local_item =
        MenuItem::with_id(app, "tray-new-local", "新建本地终端 / New Terminal", true, None::<&str>)?;
    let db_item = MenuItem::with_id(app, "tray-database", "数据库工作台 / Database", true, None::<&str>)?;
    let sched_item =
        MenuItem::with_id(app, "tray-scheduler", "计划任务 / Scheduler", true, None::<&str>)?;
    let mcp_item = MenuItem::with_id(app, "tray-mcp", "本地 MCP 服务 / Local MCP", true, None::<&str>)?;

    // Build dynamic Quick-Connect submenu from saved hosts (top 10)
    let saved_hosts = app
        .try_state::<std::sync::Mutex<crate::store::Store>>()
        .and_then(|st| st.lock().ok().and_then(|g| g.host_list().ok()))
        .unwrap_or_default();
    let mut host_items: Vec<MenuItem<tauri::Wry>> = Vec::new();
    for h in saved_hosts.into_iter().take(10) {
        let label = format!("{} ({})", h.alias, h.host);
        if let Ok(mi) = MenuItem::with_id(app, format!("tray-host:{}", h.id), label, true, None::<&str>) {
            host_items.push(mi);
        }
    }
    let host_item_refs: Vec<&dyn tauri::menu::IsMenuItem<tauri::Wry>> = host_items
        .iter()
        .map(|i| i as &dyn tauri::menu::IsMenuItem<tauri::Wry>)
        .collect();
    let quick_sub = Submenu::with_items(app, "快速连接 / Quick Connect", true, &host_item_refs)?;

    let sep = PredefinedMenuItem::separator(app)?;
    let quit_item = MenuItem::with_id(app, "tray-quit", "彻底退出 / Quit Conch", true, None::<&str>)?;
    let tray_menu = Menu::with_items(
        app,
        &[
            &show_item,
            &new_local_item,
            &quick_sub,
            &db_item,
            &sched_item,
            &mcp_item,
            &sep,
            &quit_item,
        ],
    )?;
    let mut tray = TrayIconBuilder::with_id("conch-tray")
        .menu(&tray_menu)
        .tooltip("Conch — AI Terminal & K8s Workbench")
        .show_menu_on_left_click(cfg!(target_os = "macos"))
        .on_menu_event(|app, event| {
            let reveal = |app: &tauri::AppHandle| {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.show();
                    let _ = w.unminimize();
                    let _ = w.set_focus();
                }
            };
            let id = event.id().as_ref();
            if let Some(hid_str) = id.strip_prefix("tray-host:") {
                if let Ok(hid) = hid_str.parse::<i64>() {
                    reveal(app);
                    let _ = app.emit("tray-connect-host", hid);
                }
                return;
            }
            match id {
                "tray-show" => reveal(app),
                "tray-new-local" => {
                    reveal(app);
                    let _ = app.emit("tray-navigate", "new-local");
                }
                "tray-database" => {
                    reveal(app);
                    let _ = app.emit("tray-navigate", "database");
                }
                "tray-scheduler" => {
                    reveal(app);
                    let _ = app.emit("tray-navigate", "scheduler");
                }
                "tray-mcp" => {
                    reveal(app);
                    let _ = app.emit("tray-navigate", "mcp");
                }
                "tray-quit" => app.exit(0),
                _ => {}
            }
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                #[cfg(not(target_os = "macos"))]
                if let Some(w) = tray.app_handle().get_webview_window("main") {
                    let _ = w.show();
                    let _ = w.unminimize();
                    let _ = w.set_focus();
                }
                #[cfg(target_os = "macos")]
                let _ = tray;
            }
        });
    let tray_icon = tauri::image::Image::new(include_bytes!("../icons/tray-icon.rgba"), 44, 44);
    tray = tray.icon(tray_icon);
    #[cfg(target_os = "macos")]
    {
        tray = tray.icon_as_template(true);
    }
    if let Err(err) = tray.build(app) {
        eprintln!("[conch] system tray unavailable: {err}");
    }
    Ok(())
}

pub(crate) fn setup_application(
    app: &mut tauri::App,
    t0: std::time::Instant,
) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(windows)]
    {
        app.set_theme(Some(tauri::Theme::Dark));
        if let Some(main) = app.get_webview_window("main") {
            main.hide_menu()?;
            hide_native_caption_brand(main.hwnd()?.0);
        }
    }
    crate::update_install::startup_gate(app.handle()).map_err(std::io::Error::other)?;
    crate::secrets::configure_scope(&app.config().identifier).map_err(std::io::Error::other)?;
    let dir = app.path().app_data_dir().expect("app_data_dir");
    crate::diagnostics::install_panic_hook(dir.clone());
    std::fs::create_dir_all(&dir).expect("create data dir");
    crate::secrets::configure_vault_dir(&dir).map_err(std::io::Error::other)?;
    app.manage(crate::update_install::database_lease(&dir).map_err(std::io::Error::other)?);
    let db_path = dir.join("conch.db");
    let store = crate::store::Store::open(&db_path).expect("open store");
    crate::enterprise::init_from_store(&store);
    match crate::store::Store::open_reader(&db_path, 4) {
        Ok(reader) => {
            app.manage(reader);
        }
        Err(err) => {
            eprintln!("[conch] WAL read pool unavailable, falling back to writer store: {err}");
        }
    }
    manage_kube_states(app, &dir, &store);
    manage_core_and_ops_states(app, &dir, store, t0);
    build_system_tray(app)?;
    crate::update_install::prepare_startup(app.handle()).map_err(std::io::Error::other)?;
    #[cfg(unix)]
    handle_terminate_signal(app.handle().clone())?;
    println!("[conch] ready in {:?}", t0.elapsed());
    Ok(())
}

pub(crate) fn handle_window_event(window: &tauri::Window, event: &tauri::WindowEvent) {
    #[cfg(windows)]
    if window.label() == "main" && matches!(event, tauri::WindowEvent::ThemeChanged(_)) {
        if let Ok(hwnd) = window.hwnd() {
            hide_native_caption_brand(hwnd.0);
        }
    }
    if let tauri::WindowEvent::CloseRequested { api, .. } = event {
        let app = window.app_handle();
        let editors = app.state::<crate::sftp_editor::DirtyEditors>();
        let blocked = if crate::kube::windows::window_token(window.label()).is_some() {
            editors.block_kube_window(app, window.label())
        } else if app.webview_windows().len() > 1
            || (app.tray_by_id("conch-tray").is_some()
                && app
                    .state::<crate::scheduler::SchedulerState>()
                    .minimize_to_tray())
        {
            api.prevent_close();
            let _ = window.hide();
            false
        } else {
            block_application_exit(app)
        };
        if blocked {
            api.prevent_close();
        }
    }
    if matches!(event, tauri::WindowEvent::Destroyed) {
        window
            .state::<crate::kube::cloud_login::Logins>()
            .cancel(Some(window.label()));
        window
            .state::<crate::kube::object_actions::Plans>()
            .discard_warmed_rollouts(window.label());
        crate::kube::windows::closed(window.app_handle(), window.label());
    }
    // macOS：窗口激活时 WKWebView 不会自动成为 first responder（wry 已知问题），
    // 物理键盘事件因此永远不投递到 webview——表现为"能点击但无法打字"。
    #[cfg(target_os = "macos")]
    if let tauri::WindowEvent::Focused(true) = event {
        for w in window.webviews() {
            let _ = w.set_focus();
        }
    }
}

pub(crate) fn handle_run_event(app: &tauri::AppHandle, event: tauri::RunEvent) {
    #[cfg(target_os = "macos")]
    if let tauri::RunEvent::Reopen { .. } = &event {
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.show();
            let _ = window.unminimize();
            let _ = window.set_focus();
        }
    }
    #[cfg(target_os = "macos")]
    if let tauri::RunEvent::Opened { urls } = &event {
        if crate::kube::links::receive(app, urls) {
            if let Some(window) = app.get_webview_window("main") {
                if matches!(window.is_minimized(), Ok(true)) {
                    let _ = window.unminimize();
                }
                if matches!(window.is_visible(), Ok(false)) {
                    let _ = window.show();
                }
            }
        }
    }
    if matches!(event, tauri::RunEvent::Exit) {
        tauri::async_runtime::block_on(close_application_tools(app));
    }
    if let tauri::RunEvent::ExitRequested { api, .. } = event {
        if block_application_exit(app) {
            api.prevent_exit();
        } else {
            app.state::<crate::compose::release::Dispatch>().shutdown();
            crate::kube::windows::quitting(app);
        }
    }
}
