#![recursion_limit = "256"]

mod app_setup;
mod completion;
pub mod updater;
pub mod update_install;
pub mod auth;
pub mod preferences;
pub mod snippets;
pub mod terminal_history;
pub mod network;
pub mod recording;
pub mod monitor;
pub mod mosh;
pub mod batch;
pub mod batch_history;
pub mod batch_ops;
pub mod compose;
pub mod docker_fs;
pub mod docker_ops;
pub mod docker_tools;
pub mod ops_activity;
mod jumpserver;
mod kube;
#[cfg(unix)]
pub mod kube_process_guard;
// Learn more about Tauri commands at https://tauri.app/develop/calling-rust/

mod commands;
pub mod diagnostics;
pub mod error;
mod exec_context;
pub mod ftp;
pub mod importers;
pub mod llm;
pub mod llm_protocols;
pub mod llm_sse;
pub mod mcp;
pub mod mcp_client;
pub mod redact;
pub mod runbooks;
pub mod pty;
mod output;
mod terminal_flow;
mod shell_integration;
pub mod rules;
pub mod scheduler;
pub mod secrets;
pub mod credentials;
pub mod sftp;
pub mod transfer_queue;
pub mod tunnels;
pub mod sftp_editor;
pub mod sftp_external_edit;
pub mod ssh;
pub mod ssh_keys;
pub mod ssh_pki;
pub mod ssh_proxy;
pub mod sshconfig;
pub mod store;
pub mod sync_vault;
pub mod x11;
pub mod zmodem;

/// 启动时刻：供 `ui_ready` 命令计算「前端可交互」耗时（M2 验收口径）。
pub struct StartTime(pub std::time::Instant);
pub mod ansi;
pub mod agent_policy;
pub mod agent_target;
pub mod agent_tools;
pub mod ai_tools;
pub mod cli_control;
pub mod enterprise;
pub mod expect_engine;
pub mod extensions;
pub mod notifications;
pub mod rdp;
pub mod serial;
pub mod ssh_tunnel;
pub mod infra_transport;
pub mod infra_mcp;
pub mod ops_engine;
pub mod incident_autopilot;
pub mod host_ops;
pub mod object_storage;
pub mod http_workbench;
pub mod mq_client;
pub mod observability_client;
pub mod registry_client;
pub mod remote_net_diag;
pub mod session_diagnostics;
pub mod sql_client;
pub mod team;
pub mod team_bundle;
pub mod telnet;
pub mod vnc;
use kube::links as kube_links;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let t0 = std::time::Instant::now();
    let context = tauri::generate_context!();
    #[cfg(windows)]
    let context = {
        let mut context = context;
        for window in &mut context.config_mut().app.windows {
            window.theme = Some(tauri::Theme::Dark);
        }
        context
    };
    let builder = tauri::Builder::default();
    // Respect background launches; explicit window activation still works normally.
    #[cfg(target_os = "macos")]
    let builder = builder.activate_ignoring_other_apps(false);
    builder
        .manage(mcp::assist_share::ShareState::default())
        .manage(kube_links::Incoming::default())
        .manage(vnc::VncManager::default())
        .manage(rdp::RdpManager::default())
        .append_invoke_initialization_script(
            if std::env::var_os("CONCH_UPDATE_TRANSACTION").is_some() {
                "window.__CONCH_UPGRADE_PENDING__=true;"
            } else {
                ""
            },
        )
        .plugin(
            tauri::plugin::Builder::<tauri::Wry, ()>::new("update-startup-gate")
                .setup(|app, _| {
                    crate::update_install::startup_gate(app)
                        .map_err(|e| std::io::Error::other(e).into())
                })
                .build(),
        )
        // 单实例：二次启动不创建新进程，改为聚焦已有窗口（官方推荐放最前注册）
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            use tauri::Manager;
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.show();
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .menu(app_setup::build_app_menu)
        .on_menu_event(|app, event| {
            if event.id().as_ref() == "conch-quit" {
                app.exit(0);
            }
        })
        .setup(move |app| app_setup::setup_application(app, t0))
        .on_window_event(app_setup::handle_window_event)
        .invoke_handler(tauri::generate_handler![
            #[cfg(windows)]
            app_setup::popup_application_menu,
            kube_links::take_kubernetes_links,
            auth::ssh_auth_respond,
            agent_policy::agent_policy_get, agent_policy::agent_policy_save,
            agent_policy::agent_policy_effective, agent_policy::agent_prepare,
            agent_target::agent_containers, agent_target::agent_target_select,
            updater::update_status, updater::update_check, updater::update_download, updater::update_install, updater::update_cancel,
            updater::update_channel_get, updater::update_channel_set,
            sync_vault::vault_sync_config_get, sync_vault::vault_sync_config_save,
            sync_vault::vault_export_encrypted, sync_vault::vault_import_encrypted,
            sync_vault::vault_sync_push, sync_vault::vault_sync_pull,
            diagnostics::diagnostics_export, diagnostics::diagnostics_summary,
            cli_control::cli_install_status, cli_control::cli_install_symlink,
            commands::export_text_file,
            commands::export_windows_assist_invitation,
            commands::remote_assist_bundled_probes,
            commands::session_execution_target,
            commands::session_foreground_process,
            sftp_editor::editor_draft_save, sftp_editor::editor_draft_load,
            sftp_editor::editor_draft_delete, sftp_editor::editor_draft_list,
            preferences::provider_list, preferences::provider_activate, preferences::provider_delete,
            preferences::agent_preferences_save, preferences::backup_import, preferences::backup_export,
            preferences::audit_list, preferences::audit_query, preferences::audit_delete, preferences::audit_clear, preferences::audit_reject,
            snippets::snippets_save,
            terminal_history::terminal_history_list, terminal_history::terminal_history_add, terminal_history::terminal_history_clear,
            network::tunnel_start, network::tunnel_list, network::tunnel_stop,
            recording::recording_start, recording::recording_stop, recording::recording_status,
            recording::recording_list, recording::recording_read, recording::recording_delete, recording::recording_export, recording::recording_export_redacted,
            monitor::monitor_sample,
            monitor::monitor_host_details,
            batch_history::batch_history_save,
            batch_history::batch_history_list,
            batch_history::batch_history_search,
            batch_history::batch_history_get,
            batch_history::batch_history_delete,
            batch_history::batch_history_clear,
            batch_history::batch_history_export,
            batch_ops::batch_ops_prepare,
            batch_ops::batch_ops_step,
            batch_ops::batch_ops_stop,
            batch::batch_checks,
            batch::batch_check,
            docker_tools::docker_contexts, docker_tools::docker_inventory, docker_tools::docker_action, docker_tools::docker_prune, docker_tools::docker_disk_usage, docker_tools::docker_builder_prune, docker_tools::docker_logs, docker_tools::docker_shell, docker_tools::docker_stats, docker_tools::docker_inspect, docker_tools::docker_copy_from, docker_tools::docker_copy_to, docker_tools::docker_pull,
            docker_ops::docker_logs_follow, docker_ops::docker_logs_stop, docker_ops::docker_exec_open_remote, docker_ops::docker_run_container, docker_ops::docker_volume_create, docker_ops::docker_network_create, docker_ops::docker_network_inspect, docker_ops::docker_image_history, docker_ops::docker_runtime_info,
            ops_activity::ops_activity_list,
            compose::compose_list, compose::compose_discover, compose::compose_attach,
            compose::compose_status, compose::compose_logs, compose::compose_remove, compose::compose_recheck,
            compose::release::compose_release_history, compose::release::compose_release_prepare,
            compose::release::compose_release_run, compose::release::compose_release_observe,
            kube::local::kube_contexts, kube::local::kube_config_stamp, kube::local::kube_link_config, kube::local::kube_unlink_config,
            kube::local::kube_link_config_folder, kube::local::kube_unlink_config_folder, kube::local::kube_set_home_config_discovery,
            kube::local::kube_import_ssh_k3s,
            kube::kube_cluster_uid, kube::kube_cluster_probe,
            kube::discovery::kube_discovery_list, kube::discovery::kube_discovery_track, kube::discovery::kube_discovery_refresh,
            kube::distro_discovery::kube_distro_probe, kube::distro_discovery::kube_distro_discover, kube::distro_discovery::kube_distro_import,
            kube::relay_share::kube_share_start, kube::relay_share::kube_share_list, kube::relay_share::kube_share_stop,
            kube::kube_pods, kube::kube_events, kube::kube_logs, kube::kube_log_history, kube::kube_export_log, kube::kube_export_csv,
            kube::kube_filter_resources,
            kube::loki::kube_loki_sources, kube::loki::kube_loki_logs,
            kube::kube_deployments, kube::kube_deployment_pods, kube::kube_controller_pods,
            kube::operations::kube_deployment_detail, kube::operations::kube_deployment_yaml,
            kube::operations::kube_deployment_revisions, kube::operations::kube_deployment_prepare,
            kube::operations::kube_deployment_commit, kube::operations::kube_deployment_batch_prepare,
            kube::object_actions::kube_find_resource, kube::object_actions::kube_object_document,
            kube::object_actions::kube_controller_revisions,
            kube::object_actions::kube_rollout_review,
            kube::object_actions::kube_object_prepare, kube::object_actions::kube_object_commit,
            kube::object_actions::kube_flux_path_prepare, kube::object_actions::kube_flux_path_advance,
            kube::object_actions::kube_flux_batch_prepare, kube::object_actions::kube_flux_batch_commit,
            kube::object_actions::kube_keda_batch_prepare, kube::object_actions::kube_keda_batch_commit,
            kube::object_actions::kube_argo_batch_prepare, kube::object_actions::kube_argo_batch_commit,
            kube::object_actions::kube_pod_batch_prepare, kube::object_actions::kube_pod_batch_commit,
            kube::create::kube_create_preview, kube::create::kube_create_commit,
            kube::helm::kube_helm_history, kube::helm::kube_helm_values, kube::helm::kube_helm_revision_values, kube::helm::kube_helm_prepare, kube::helm::kube_helm_commit,
            kube::helm_repos::helm_repo_list, kube::helm_repos::helm_repo_add, kube::helm_repos::helm_repo_update, kube::helm_repos::helm_repo_remove, kube::helm_repos::helm_chart_values, kube::helm_repos::helm_diff_preview,
            kube::rbac::kube_rbac_effective,
            kube::pod_tools::kube_pod_detail, kube::pod_tools::kube_node_pods, kube::pod_tools::kube_claim_pods,
            kube::pod_tools::kube_service_endpoints, kube::pod_tools::kube_slice_endpoints, kube::pod_tools::kube_port_forward,
            kube::pod_tools::kube_argo_web_ui,
            kube::pod_tools::kube_port_forward_active, kube::pod_tools::kube_port_forward_stop, kube::pod_tools::kube_port_forwards,
            kube::pod_tools::kube_port_forward_restart, kube::pod_tools::kube_port_forward_remove,
            kube::node_shell::kube_node_shell_prepare, kube::node_shell::kube_node_shell_start,
            kube::pod_tools::kube_inspect_pod, kube::pod_tools::kube_shell, kube::pod_tools::kube_pod_shell_open, kube::pod_tools::kube_debug_pod, kube::pod_tools::kube_copy_from_pod, kube::pod_tools::kube_copy_to_pod, kube::pod_tools::kube_follow_logs, kube::pod_tools::kube_stop_logs, kube::pod_tools::kube_pod_ls, kube::pod_tools::kube_pod_read_file,
            kube::resources::kube_resources, kube::resources::kube_node_metrics, kube::resources::kube_node_devices,
            kube::volume_attachments::kube_volume_attachments,
            kube::route_grants::kube_route_grants, kube::gateway_routes::kube_gateway_routes,
            kube::hpa_history::kube_hpa_history, kube::scaling::kube_hpa_scaling_chain, kube::scaling::kube_scaling_observations,
            kube::service_gateway::kube_service_gateway_refs,
            kube::resources::kube_namespaces, kube::resources::kube_custom_instances,
            kube::resources::kube_crd_schema,
            kube::quick_search::kube_quick_search,
            kube::quick_search::kube_multi_cluster_search,
            kube::resources::kube_pod_usage,
            kube::resources::kube_node_usage, kube::resources::kube_node_allocation,
            kube::resources::kube_config_values, kube::resources::kube_secret_values, kube::resources::kube_access_review, kube::resources::kube_target_metrics,
            kube::topology::kube_namespace_topology,
            kube::netpol_sim::kube_netpol_sim_list_pods,
            kube::netpol_sim::kube_netpol_simulate,
            kube::health::kube_health_report,
            kube::security_center::kube_security_center_report,
            kube::security_center::kube_security_scan_image,
            kube::security_center::kube_security_export_sarif,
            kube::security_center::kube_security_export_sbom,
            kube::security_center::kube_security_export_markdown,
            kube::connection::kube_connection_probe,
            kube::connection::kube_connection_heartbeat,
            kube::local_clusters::kube_local_dev_list,
            kube::local_clusters::kube_local_dev_action,
            kube::local_clusters::kube_local_dev_create,
            kube::cel::kube_cel_inspect_policy,
            kube::cel::kube_cel_dry_run_yaml,
            kube::client_pool::kube_backend_mode_get,
            kube::client_pool::kube_backend_mode_set,
            kube::diagnose::kube_pod_diagnose_context,
            kube::diagnose::kube_resource_diagnose_context,
            kube::pod_endpoints::kube_pod_discover_endpoints,
            kube::remediation::kube_remediation_analyze,
            kube::remediation::kube_remediation_dry_run,
            kube::remediation::kube_remediation_apply,
            kube::cloud::kube_cloud_connections, kube::cloud::kube_gke_identities, kube::cloud::kube_cloud_accounts, kube::cloud::kube_cloud_discover,
            kube::cloud_login::kube_cloud_login, kube::cloud_login::kube_cloud_login_cancel,
            kube::cloud_login::kube_eks_open_sso, kube::cloud_login::kube_eks_confirm_sso, kube::cloud_login::kube_eks_create_role,
            kube::cloud_login::kube_eks_create_access_key,
            kube::cloud_login::kube_eks_is_role, kube::cloud_login::kube_eks_open_role, kube::cloud_login::kube_eks_confirm_role,
            kube::cloud::kube_eks_regions, kube::cloud::kube_eks_scan,
            kube::cloud::kube_cloud_import, kube::cloud::kube_cloud_remove,
            kube::integrations::kube_gitops_diff, kube::integrations::kube_gitops_inventory, kube::integrations::kube_argo_diagnostics,
            kube::integrations::kube_argo_bind_address,
            kube::integrations::kube_flux_diagnostics,
            kube::integrations::kube_flux_owner_inventory,
            kube::integrations::kube_flux_verify_owner,
            kube::resources::kube_flux_events,
            kube::resources::kube_argo_events,
            kube::integrations::kube_gitops_managed_uid, kube::integrations::kube_argo_owner,
            kube::integrations::kube_vulnerabilities,
            kube::external_secrets::kube_external_secret_impact,
            kube::cost_pricing::kube_cost_node_pricing,
            kube::cost_usage::kube_cost_usage,
            kube::integrations::kube_cost_sources, kube::integrations::kube_cost_allocations,
            kube::integrations::cost_history::kube_cost_history, kube::integrations::cost_history::kube_cost_report,
            kube::history::kube_metric_sources, kube::history::kube_metric_history,
            kube::watch::kube_watch_start, kube::watch::kube_watch_stop,
            kube::windows::kube_window_open, kube::windows::kube_window_read, kube::windows::kube_window_save, kube::windows::kube_window_destinations,
            kube::windows::kube_window_return, kube::windows::kube_window_return_pending, kube::windows::kube_window_return_ack,
            kube::windows::kube_window_share_log_time, kube::windows::kube_window_import_log_query,
            kube::windows::kube_window_log_time, kube::windows::kube_window_take_terminal,
            kube::windows::kube_find_shared_log_target,
            kube::windows::kube_window_closed_list, kube::windows::kube_window_reopen_last,
            kube::windows::kube_window_rename,
            kube::windows::kube_window_layouts_list, kube::windows::kube_window_layout_save,
            kube::windows::kube_window_layout_restore, kube::windows::kube_window_layout_delete,
            ai_tools::ai_tools_detect, ai_tools::ai_tools_select, ai_tools::ai_tools_save_custom,
            ai_tools::ai_tools_launch_session, ai_tools::ai_tools_session_delete,
            ai_tools::ai_tools_open_cluster_shell,
            ai_tools::background::ai_bg_templates_list, ai_tools::background::ai_bg_approval_set,
            ai_tools::background::ai_bg_run, ai_tools::background::ai_bg_jobs_list,
            ai_tools::background::ai_bg_job_cancel, ai_tools::background::ai_bg_job_clear,
            notifications::notifications_list, notifications::notifications_push,
            notifications::notifications_dismiss, notifications::notifications_mark_all_read,
            notifications::notifications_clear,
            extensions::extensions_list, extensions::extensions_catalog,
            extensions::extensions_fetch_registry,
            extensions::extensions_install_catalog_item, extensions::extensions_read_page_html,
            extensions::extensions_install_folder,
            extensions::extensions_install_url,
            extensions::extensions_toggle, extensions::extensions_report_crash,
            extensions::extensions_remove,
            enterprise::enterprise_network_get, enterprise::enterprise_network_save,
            enterprise::enterprise_network_add_ca,
            kube::aks::kube_aks_profiles, kube::aks::kube_aks_subscriptions, kube::aks::kube_aks_clusters,
            kube::aks::kube_aks_import, kube::aks::kube_aks_remove,
            kube::cloud_login::kube_aks_open_principal, kube::cloud_login::kube_aks_confirm_principal,
            commands::app_meta,
            commands::credential_check,
            commands::provider_save,
            commands::provider_models,
            commands::ui_ready,
            commands::host_list,
            commands::host_save,
            commands::host_pick_key,
            commands::host_delete,
            commands::host_test,
            commands::host_test_draft,
            commands::import_ssh_config,
            commands::secret_set,
            commands::secret_get,
            commands::secret_delete,
            commands::session_open,
            jumpserver::jumpserver_certificate, jumpserver::jumpserver_login, jumpserver::jumpserver_logout,
            jumpserver::jumpserver_cancel_login, jumpserver::jumpserver_organizations,
            jumpserver::jumpserver_assets, jumpserver::jumpserver_accounts,
            jumpserver::jumpserver_open, jumpserver::jumpserver_grant,
            pty::profiles::session_open_local,
            pty::profiles::local_shell_profiles,
            commands::session_close,
            commands::session_check_liveness,
            commands::network_resume_cleanup,
            commands::pty_write, commands::pty_ack,
            commands::pty_resize,
            commands::session_directory,
            commands::session_set_follow_shell,
            commands::session_report_shell_user,
            commands::session_end_persistent,
            commands::session_project_scope,
            completion::session_complete,
            commands::rules_test,
            commands::settings_get,
            commands::settings_set,
            commands::settings_compare_set,
            team::team_status,
            team::team_connect,
            team::team_disconnect,
            team::team_request,
            team::team_incident_histories,
            team::team_publish_operation,
            team::team_import,
            commands::agent_session_create,
            commands::agent_session_latest,
            commands::agent_sessions_list,
            commands::agent_session_delete,
            commands::agent_session_rename,
            commands::agent_sessions_search,
            commands::ops_playbooks_list,
            commands::ops_playbook_save,
            commands::ops_playbook_delete,
            commands::ssh_tunnel_config_list,
            commands::ssh_tunnel_config_save,
            commands::ssh_tunnel_config_delete,
            agent_policy::agent_session_readonly_auto_set,
            commands::agent_recent_tasks,
            commands::agent_message_add,
            commands::agent_messages_list,
            commands::exec_command,
            commands::exec_abort,
            commands::llm_chat,
            commands::llm_abort,
            commands::zmodem_cancel,
            commands::sftp_tail,
            commands::sftp_chmod,
            commands::sftp_archive,
            commands::sftp_create,
            commands::sftp_grep,
            commands::local_dir_list,
            commands::local_mkdir,
            commands::local_rename,
            commands::local_delete,
            commands::sftp_sync_compare_recursive,
            commands::sftp_sync_download_file,
            ssh_keys::ssh_key_list,
            ssh_keys::ssh_key_generate,
            ssh_keys::ssh_key_read_public,
            ssh_keys::ssh_key_deploy,
            ssh_pki::ssh_key_inspect,
            ssh_pki::ssh_host_ca_list,
            ssh_pki::ssh_host_ca_upsert,
            ssh_pki::ssh_host_ca_delete,
            ssh_pki::ssh_known_hosts_cas,
            tunnels::ssh_tunnel_start,
            tunnels::ssh_tunnel_start_socks5,
            tunnels::ssh_tunnel_start_remote,
            tunnels::ssh_tunnel_stop,
            tunnels::ssh_tunnel_list,
            sftp::sftp_list, sftp::sftp_users, sftp::sftp_set_user, sftp::sftp_transport_mode,
            sftp_editor::sftp_read_text, sftp_editor::sftp_save_text, sftp_editor::editor_set_dirty,
            sftp_external_edit::sftp_open_external_editor,
            sftp_external_edit::sftp_external_edits_list,
            sftp_external_edit::sftp_external_edit_stop,
            sftp::sftp_change,
            sftp::sftp_cancel,
            sftp::sftp_jobs_list, sftp::sftp_job_discard,
            transfer_queue::transfer_queue_list, transfer_queue::transfer_queue_cancel, transfer_queue::transfer_queue_forget,
            transfer_queue::transfer_queue_config_get, transfer_queue::transfer_queue_config_set, transfer_queue::transfer_queue_clear_finished,
            ftp::ftp_connect,
            ftp::ftp_disconnect,
            ftp::ftp_list,
            ftp::ftp_change,
            ftp::ftp_transfer,
            ftp::ftp_cancel,
            sftp::sftp_transfer,
            mcp::mcp_status,
            mcp::mcp_start,
            mcp::mcp_stop,
            mcp::mcp_set_auto_start,
            mcp::mcp_rotate_token,
            mcp::mcp_reveal_token,
            mcp::mcp_logs,
            mcp::mcp_clear_logs,
            mcp::mcp_set_policy,
            mcp::mcp_proposal_respond,
            mcp::host_set_env,
            mcp::kube_cluster_envs_get,
            mcp::kube_cluster_env_set,
            importers::import_client_pick,
            importers::import_client_commit,
            scheduler::scheduler_jobs_list,
            scheduler::scheduler_job_save,
            scheduler::scheduler_job_delete,
            scheduler::scheduler_job_toggle,
            scheduler::scheduler_job_run_now,
            scheduler::scheduler_runs_list,
            scheduler::scheduler_runs_clear,
            scheduler::scheduler_webhooks_list,
            scheduler::scheduler_webhook_save,
            scheduler::scheduler_webhook_delete,
            scheduler::scheduler_webhook_test,
            scheduler::scheduler_tray_prefs_get,
            scheduler::scheduler_tray_prefs_set,
            scheduler::scheduler_metric_trends,
            scheduler::scheduler_templates_export,
            scheduler::scheduler_templates_import,
            scheduler::scheduler_preview_schedule,
            mcp_client::mcp_client_list,
            mcp_client::mcp_client_save,
            mcp_client::mcp_client_delete,
            mcp_client::mcp_client_discover,
            mcp_client::mcp_client_list_all_tools,
            mcp_client::mcp_client_call_tool,
            mcp::assist_share::assist_share_preview,
            mcp::assist_share::assist_share_check,
            mcp::assist_share::assist_share_start,
            mcp::assist_share::assist_share_status,
            mcp::assist_share::assist_share_stop,
            mcp_client::remote_assist_create,
            mcp_client::remote_assist_status,
            mcp_client::remote_assist_set_external_mcp,
            mcp_client::remote_assist_set_local_approve,
            mcp_client::remote_assist_disconnect,
            mcp_client::remote_assist_identity,
            mcp_client::remote_assist_call_node,
            mcp_client::remote_assist_fanout,
            mcp_client::remote_assist_kick_node,
            mcp_client::remote_assist_local_relay_status,
            mcp_client::remote_assist_local_relay_start,
            mcp_client::remote_assist_local_relay_stop,
            store::usage::llm_usage_record,
            store::usage::llm_usage_summary,
            store::usage::llm_usage_export_csv,
            store::usage::llm_usage_clear,
            runbooks::runbook_list,
            runbooks::runbook_save,
            runbooks::runbook_delete,
            runbooks::runbook_generate_postmortem,
            // Shell commands (v8)
            commands::session_set_encoding,
            commands::session_clone_ssh,
            commands::credential_list,
            commands::credential_save,
            commands::credential_delete,
            commands::snippet_group_list,
            commands::snippet_group_save,
            commands::snippet_group_delete,
            commands::snippet_item_list,
            commands::snippet_item_save,
            commands::snippet_item_delete,
            commands::note_group_list,
            commands::note_group_save,
            commands::note_group_delete,
            commands::note_list,
            commands::note_save,
            commands::note_delete,
            commands::ssh_diagnostic_report,
            commands::connection_diagnostic_record,
            commands::connection_diagnostic_finish,
            commands::ping_host,
            commands::sftp_archive_cancel,
            commands::sftp_chown,
            commands::sftp_symlink,
            commands::scan_large_files,
            commands::clean_file,
            commands::sftp_osc7_diagnose,
            commands::sftp_osc7_install,
            transfer_queue::sftp_pause,
            transfer_queue::sftp_resume,
            sftp::sftp_set_transfer_mode,
            sftp::sftp_get_transfer_mode,
            monitor::monitor_kill_process,
            recording::recording_import,
            recording::recording_export_text,
            recording::recording_export_gif_bytes,
            sync_vault::vault_webdav_test,
            sync_vault::vault_webdav_list,
            serial::serial_list_ports,
            serial::serial_open,
            serial::serial_write_binary,
            serial::serial_set_dtr,
            serial::serial_set_rts,
            serial::serial_send_break,
            serial::serial_get_status,
            docker_fs::docker_container_list_dir,
            docker_fs::docker_container_read_file,
            docker_fs::docker_container_write_file,
            docker_fs::docker_container_create_file,
            docker_fs::docker_container_mkdir,
            docker_fs::docker_container_rename_path,
            docker_fs::docker_container_remove_path,
            docker_fs::docker_container_set_permissions,
            docker_fs::docker_container_upload_file,
            docker_fs::docker_container_download_file,
            docker_fs::docker_container_download_with_dialog,
            docker_fs::docker_container_upload_with_dialog,
            // Database and infrastructure commands (v9)
            sql_client::sql_connection_list,
            sql_client::sql_connection_save,
            sql_client::sql_connection_delete,
            sql_client::sql_test_connection,
            sql_client::sql_test_connection_draft,
            sql_client::sql_list_databases,
            sql_client::sql_list_tables,
            sql_client::sql_describe_table,
            sql_client::sql_read_table,
            sql_client::sql_execute_query,
            sql_client::sql_insert_row,
            sql_client::sql_update_row,
            sql_client::sql_delete_row,
            sql_client::redis_list_databases,
            sql_client::redis_scan_keys,
            sql_client::redis_get_key,
            sql_client::redis_set_key,
            sql_client::redis_delete_key,
            sql_client::redis_set_ttl,
            sql_client::redis_execute_command,
            sql_client::sql_table_ddl,
            sql_client::sql_explain_query,
            sql_client::sql_dba_inspect,
            sql_client::sql_kill_session,
            sql_client::sql_saved_query_list,
            sql_client::sql_saved_query_save,
            sql_client::sql_saved_query_delete,
            sql_client::mongo_find,
            sql_client::mongo_insert_document,
            sql_client::mongo_update_document,
            sql_client::mongo_delete_document,
            sql_client::mongo_run_command,
            sql_client::agent_db_tool_call,
            mcp::prom::agent_prom_tool_call,
            host_ops::host_ops_list_services,
            host_ops::host_ops_service_logs,
            host_ops::host_ops_service_action,
            host_ops::host_ops_list_cron,
            host_ops::host_ops_proxy_inspect,
            host_ops::host_ops_proxy_validate_reload,
            host_ops::tls_inspect_cert,
            object_storage::s3_connection_list,
            object_storage::s3_connection_save,
            object_storage::s3_connection_delete,
            object_storage::s3_list_buckets,
            object_storage::s3_list_objects,
            object_storage::s3_preview_object,
            object_storage::s3_presign_url,
            object_storage::s3_upload_file_dialog,
            object_storage::s3_download_file_dialog,
            object_storage::s3_delete_object,
            http_workbench::http_saved_request_list,
            http_workbench::http_saved_request_save,
            http_workbench::http_saved_request_delete,
            http_workbench::http_workbench_send,
            http_workbench::http_workbench_ws_exchange,
            http_workbench::http_workbench_grpc_call,
            http_workbench::http_workbench_parse_curl,
            infra_transport::infra_connection_list,
            infra_transport::infra_connection_save,
            infra_transport::infra_connection_delete,
            mq_client::mq_overview,
            mq_client::mq_list_topics,
            mq_client::mq_list_groups,
            mq_client::mq_sample_messages,
            mq_client::mq_publish_message,
            observability_client::obs_health,
            observability_client::obs_list_indices,
            observability_client::obs_list_alerts,
            observability_client::obs_query,
            registry_client::registry_list_keys,
            registry_client::registry_get_history,
            registry_client::registry_list_services,
            registry_client::registry_put_key,
            registry_client::registry_delete_key,
            remote_net_diag::remote_net_port_matrix,
            remote_net_diag::remote_net_trace_dns,
            remote_net_diag::remote_net_firewall_inspect,
            vnc::vnc_session_create,
            vnc::vnc_session_close,
            vnc::vnc_session_info,
            rdp::rdp_detect_clients,
            rdp::connect_rdp,
            rdp::disconnect_rdp,
            rdp::rdp_list_sessions,
            commands::known_host_list,
            commands::known_host_delete,
            commands::known_host_clear,
            sync_vault::vault_webdav_pull_record,
            sync_vault::vault_webdav_delete_record,
            app_setup::app_hide_to_tray,
            app_setup::show_main_window,
            app_setup::app_quit,
            sftp::sftp_set_line_mode,
            sftp::sftp_get_line_mode,
            incident_autopilot::incident_autopilot_collect,
            ops_engine::ops_engine_scope_get,
            ops_engine::ops_engine_scope_save,
            ops_engine::ops_engine_inventory,
            ops_engine::ops_engine_group_triage,
            ops_engine::ops_engine_compare,
            ops_engine::ops_engine_system_triage,
            ops_engine::ops_engine_incidents_list,
            ops_engine::ops_engine_incident_get,
            ops_engine::ops_topology_list,
            ops_engine::ops_topology_save,
            ops_engine::ops_topology_delete,
            ops_engine::ops_topology_confirm_edge,
            ops_engine::ops_change_plan_list,
            ops_engine::ops_change_plan_create,
            ops_engine::ops_change_plan_run_step,
            ops_engine::ops_engine_trace_diagnose,
            ops_engine::ops_engine_business_cost,
            ops_engine::ops_investigation_list,
            ops_engine::ops_investigation_save,
            ops_engine::ops_investigation_delete,
            ops_engine::ops_investigation_handoff,
            team_bundle::team_bundle_export,
            team_bundle::team_bundle_preview_import,
            team_bundle::team_bundle_apply_import,
            team_bundle::audit_export_report,
            kube::kubectl_versions::kube_kubectl_versions_status,
            kube::kubectl_versions::kube_kubectl_download_version,
            kube::kubectl_versions::kube_kubectl_delete_version,
            kube::helm_repos::helm_chart_detail,
            kube::artifacthub::kube_artifacthub_search,
            kube::artifacthub::kube_cluster_addons_status,
            kube::artifacthub::kube_cluster_addon_install
        ])
        .build(context)
        .expect("error while building tauri application")
        .run(app_setup::handle_run_event);
}
