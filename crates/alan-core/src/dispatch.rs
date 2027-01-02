//! 228 个命令的分发表（由脚本从 v39.7.5 `#[tauri::command]` 签名与蓝图附录 B 的 228 条清单机器生成）。
//!
//! * 每个命令体 = v39.7.5 `lib.rs` 原函数，零改动；
//! * `State` / `AppHandle` / `Webview` 由宿主注入（`Webview::label() == "manager"`，等同主界面来源）；
//! * 其余参数按名字从 JSON 反序列化（`Option<T>` 缺省为 `None`，与真实 Tauri 的 IPC 语义一致）；
//! * 为控制单个 async 函数体积，按清单顺序切成若干分片函数。

use super::*;
use tauri::Manager;

/// V1.1.15：按名字从 args 取值 —— 先查规范 `snake_case` 原名，没有时回退到对应的 `camelCase` 键。
/// 前端（Slint 壳 app.rs）历史上有一批调用传了 camelCase（providerId / accountUuid / configJson / suggestedName …），
/// 而命令签名是 snake_case；这里做一次极简兼容，避免报「缺少参数」或参数被静默丢弃。
#[inline]
fn lookup_arg<'a>(args: &'a serde_json::Value, name: &str) -> Option<&'a serde_json::Value> {
  if let Some(v) = args.get(name) {
    return Some(v);
  }
  if name.contains('_') {
    let mut camel = String::with_capacity(name.len());
    let mut upper_next = false;
    for ch in name.chars() {
      if ch == '_' {
        upper_next = true;
        continue;
      }
      if upper_next {
        camel.extend(ch.to_uppercase());
        upper_next = false;
      } else {
        camel.push(ch);
      }
    }
    if camel != name {
      return args.get(camel.as_str());
    }
  }
  None
}

#[inline]
fn take<T: serde::de::DeserializeOwned>(args: &serde_json::Value, name: &str) -> Result<T, String> {
  let value = lookup_arg(args, name)
    .cloned()
    .ok_or_else(|| format!("缺少参数 {name}"))?;
  serde_json::from_value(value).map_err(|err| format!("参数 {name} 无效: {err}"))
}

#[inline]
fn take_opt<T: serde::de::DeserializeOwned>(
  args: &serde_json::Value,
  name: &str,
) -> Result<Option<T>, String> {
  match lookup_arg(args, name) {
    None | Some(serde_json::Value::Null) => Ok(None),
    Some(value) => serde_json::from_value(value.clone())
      .map(Some)
      .map_err(|err| format!("参数 {name} 无效: {err}")),
  }
}

#[inline]
fn finish<T: serde::Serialize, E: std::fmt::Display>(
  res: Result<T, E>,
) -> Result<serde_json::Value, String> {
  match res {
    Ok(value) => serde_json::to_value(&value).map_err(|err| err.to_string()),
    Err(err) => Err(err.to_string()),
  }
}

/// 命令总数（与蓝图附录 B / 旧版 `generate_handler!` 的 228 条一致；V1.1.23 追加 12 条纯协议邮箱命令）。
pub const COMMAND_COUNT: usize = 257;

/// 228 条命令名清单（便于静态核对）。
pub const COMMAND_NAMES: &[&str] = &[
  "get_manager_state",
  "select_provider",
  "add_account",
  "rename_account",
  "test_account_proxy",
  "update_relay_proxy_settings",
  "fetch_subscription_nodes",
  "import_proxy_pool_nodes_file",
  "save_proxy_pool",
  "rotate_account_proxy_session",
  "delete_proxy_pool",
  "test_proxy_pool",
  "check_accounts_proxy_health",
  "copy_account_cookie",
  "import_account_cookies",
  "start_cue_browser_login",
  "import_cue_token_or_cookies",
  "refresh_cue_account_status",
  "sync_cue_agents",
  "select_cue_agent",
  "save_cue_custom_role",
  "delete_cue_custom_role",
  "create_cue_remote_agent",
  "get_cue_group_members",
  "add_cue_group_members",
  "remove_cue_group_member",
  "rename_cue_agent_group",
  "start_pickle_browser_login",
  "cancel_pickle_browser_waiting",
  "send_pickle_sms_code",
  "login_pickle_sms_code",
  "import_pickle_callback_or_token",
  "logout_pickle_account",
  "refresh_pickle_account_status",
  "set_pickle_account_settings",
  "get_pickle_effective_headers",
  "sync_pickle_latest_build",
  "open_pickle_invite_window",
  "verify_pickle_invite",
  "logout_cue_account",
  "start_xiaodou_qr_login",
  "poll_xiaodou_qr_login",
  "logout_xiaodou_account",
  "start_dot_browser_login",
  "cancel_dot_browser_login",
  "complete_dot_oauth_callback",
  "logout_dot_account",
  "start_gemini_browser_login",
  "cancel_gemini_browser_login",
  "sync_login_cookies_and_probe",
  "send_xiaodou_sms_code",
  "login_xiaodou_sms_code",
  "open_xiaodou_sso_login",
  "check_xiaodou_login_status",
  "cancel_cue_browser_waiting",
  "reopen_hark_browser_login",
  "cancel_hark_browser_waiting",
  "send_cue_direct_message",
  "clear_cue_direct_chat",
  "set_account_lightweight_chat",
  "prewarm_account",
  "batch_set_lightweight_chat",
  "optimize_background_chromium",
  "send_direct_message",
  "resolve_direct_approval",
  "clear_direct_chat",
  "delete_direct_messages",
  "cancel_direct_message",
  "retry_direct_message",
  "export_chat_markdown",
  "set_protocol_capture_enabled",
  "export_protocol_capture",
  "remove_account",
  "reorder_accounts",
  "reorder_providers",
  "reorder_group_chats",
  "reload_account",
  "clear_account_data",
  "reveal_downloaded_file",
  "pick_download_directory",
  "switch_account",
  "set_modal_active",
  "set_ui_zoom",
  "set_desktop_drawer_open",
  "set_desktop_left_pane_width",
  "set_app_theme",
  "set_app_language",
  "open_official_site",
  "resolve_uuid_conflict",
  "dismiss_notice",
  "trigger_quota_sync",
  "update_app_settings",
  "translate_text",
  "test_reply_notification",
  "switch_direct_chat_topic",
  "delete_direct_chat_topic",
  "save_prompt_template",
  "delete_prompt_template",
  "upsert_note",
  "delete_note",
  "export_note_markdown",
  "set_ai_note_access",
  "resolve_ai_note_action",
  "undo_ai_note_action",
  "add_custom_provider",
  "delete_custom_provider",
  "update_custom_provider",
  "set_provider_launch_lang",
  "set_provider_browser_env",
  "set_account_browser_env",
  "update_webdav_auto_sync",
  "update_cloud_sync_config",
  "export_cloud_sync_config_qr",
  "import_cloud_sync_config_uri",
  "select_group_chat",
  "create_group_chat",
  "update_group_chat",
  "delete_group_chat",
  "send_group_message",
  "retry_group_message",
  "resolve_group_approval",
  "load_cached_media",
  "load_chat_history",
  "save_cached_media_to_downloads",
  "download_media_url_to_downloads",
  "sync_group_message_reply",
  "clear_group_messages",
  "delete_group_messages",
  "clear_local_deleted_items",
  "start_group_new_topic",
  "update_group_knowledge",
  "append_group_shared_context",
  "upsert_external_agent",
  "delete_external_agent",
  "fetch_openai_models",
  "check_desktop_control_permissions",
  "get_desktop_queue_status",
  "open_desktop_permission_settings",
  "update_computer_use_settings",
  "stop_desktop_control",
  "resolve_desktop_approval",
  "get_local_mcp_status",
  "update_local_mcp_server",
  "upsert_mcp_server",
  "delete_mcp_server",
  "test_mcp_server",
  "pick_local_attachment_files",
  "read_clipboard_image",
  "convert_heic_to_jpeg",
  "update_group_workflow",
  "stop_group_relay",
  "reset_group_thread_binding",
  "get_site_adapters",
  "save_site_adapter_overrides",
  "reset_site_adapter_overrides",
  "check_for_updates",
  "download_and_install_update",
  "get_community_qr",
  "get_special_thanks",
  "window_control",
  "open_external_url",
  "export_sync_bundle",
  "import_sync_bundle",
  "start_lan_sync_share",
  "start_relay_sync_share",
  "stop_lan_sync_share",
  "pull_lan_sync_share",
  "scan_sync_qr_code",
  "start_voice_dictation",
  "stop_voice_dictation",
  "test_webdav_sync",
  "push_webdav_sync",
  "pull_webdav_sync",
  "test_cloud_sync",
  "push_cloud_sync",
  "pull_cloud_sync",
  "google_drive_oauth_authorize",
  "cf_sync_start",
  "cf_sync_stop",
  "cf_sync_sync_now",
  "sync_from_phone_now",
  "cf_sync_clear_room",
  "cf_sync_set_content",
  "cf_sync_room_meta",
  "cf_sync_estimate_sizes",
  "self_hosted_sync_auth",
  "self_hosted_sync_list_devices",
  "self_hosted_sync_revoke_device",
  "self_hosted_sync_logout",
  "self_hosted_sync_pull_events_now",
  "account_auth",
  "account_refresh_profile",
  "account_list_devices",
  "account_revoke_device",
  "account_logout",
  "get_browser_bridge_status",
  "update_browser_bridge_config",
  "open_browser_extension_dir",
  "get_im_channel_statuses",
  "save_im_channel",
  "delete_im_channel",
  "start_wechat_ilink_qr_login",
  "poll_wechat_ilink_qr_login",
  "check_fp_kernel_status",
  "install_fp_kernel",
  "check_fp_kernel_update",
  "install_fp_kernel_update",
  "import_fp_kernel_zip",
  "get_fp_account_state",
  "rotate_fp_seed",
  "set_fp_detached",
  "set_fp_split_layout",
  "set_fp_auth_view",
  "ensure_fp_account_running",
  "sleep_fp_account",
  "clear_fp_browser_cache",
  "scan_old_fp_kernels",
  "remove_old_fp_kernels",
  "list_fp_kernels",
  "switch_fp_kernel",
  "get_fp_window_layout_pref",
  "set_fp_window_layout_pref",
  "get_mobile_kernel_config",
  "save_mobile_kernel_config",
  "reset_mobile_kernel_config",
  "fetch_moltskin_official_presets",
  "get_fp_browser_ui_prefs",
  "save_fp_browser_ui_prefs",
  "extract_fp_browser_ui_template",
  "apply_fp_browser_ui_prefs_to_all",
  "get_account_proxy_latencies",
  "list_fp_running_uuids",
  "start_native_file_drag",
  "cache_media_url_to_cache",
  "get_media_cache_overview",
  "list_media_cache_files",
  "pick_media_cache_directory",
  "set_media_cache_directory",
  "update_media_cache_limits",
  "delete_media_cache_files",
  "clear_media_cache_category",
  "refresh_direct_chat_incremental",
  "save_protocol_poll_settings",
  "refresh_group_chat_incremental",
  "set_onscreen_muse_accounts",
  // V1.1.23（第 5 项）：内置纯协议隔离邮箱（双端共用）
  "mail_list_accounts",
  "mail_add_account",
  "mail_add_custom_account",
  "mail_connect_app_password",
  "mail_remove_account",
  "mail_rename_account",
  "mail_list_messages",
  "mail_refresh",
  "mail_mark_read",
  "mail_mark_all_read",
  "mail_send",
  "mail_pull_from_computer",
];

async fn dispatch_chunk_0(
  app_handle: tauri::AppHandle,
  webview: tauri::Webview,
  cmd: &str,
  __args: &serde_json::Value,
) -> Result<serde_json::Value, String> {
  let _ = &app_handle;
  let _ = &webview;
  match cmd {
    "get_manager_state" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
      finish(super::get_manager_state(mgr).await)
    }
    "select_provider" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let provider_id: String = take::<String>(&__args, "provider_id")?;
      finish(super::select_provider(app, mgr, provider_id).await)
    }
    "add_account" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let provider_id: String = take::<String>(&__args, "provider_id")?;
    let alias: String = take::<String>(&__args, "alias")?;
    let proxy_url = take_opt::<String>(&__args, "proxy_url")?;
    let timezone = take_opt::<String>(&__args, "timezone")?;
    let raw_cookies = take_opt::<String>(&__args, "raw_cookies")?;
    let proxy_pool_id = take_opt::<String>(&__args, "proxy_pool_id")?;
    let proxy_pool_node_id = take_opt::<String>(&__args, "proxy_pool_node_id")?;
    let proxy_via_relay = take_opt::<bool>(&__args, "proxy_via_relay")?;
    let launch_lang = take_opt::<String>(&__args, "launch_lang")?;
    let browser_env = take_opt::<String>(&__args, "browser_env")?;
      finish(super::add_account(app, mgr, provider_id, alias, proxy_url, timezone, raw_cookies, proxy_pool_id, proxy_pool_node_id, proxy_via_relay, launch_lang, browser_env).await)
    }
    "rename_account" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let provider_id: String = take::<String>(&__args, "provider_id")?;
    let uuid: String = take::<String>(&__args, "uuid")?;
    let alias: String = take::<String>(&__args, "alias")?;
    let proxy_url = take_opt::<String>(&__args, "proxy_url")?;
    let timezone = take_opt::<String>(&__args, "timezone")?;
    let proxy_pool_id = take_opt::<String>(&__args, "proxy_pool_id")?;
    let proxy_pool_node_id = take_opt::<String>(&__args, "proxy_pool_node_id")?;
    let proxy_via_relay = take_opt::<bool>(&__args, "proxy_via_relay")?;
    let launch_lang = take_opt::<String>(&__args, "launch_lang")?;
      finish(super::rename_account(app, mgr, provider_id, uuid, alias, proxy_url, timezone, proxy_pool_id, proxy_pool_node_id, proxy_via_relay, launch_lang).await)
    }
    "test_account_proxy" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let provider_id: String = take::<String>(&__args, "provider_id")?;
    let proxy_url: String = take::<String>(&__args, "proxy_url")?;
    let account_uuid = take_opt::<String>(&__args, "account_uuid")?;
    let proxy_pool_id = take_opt::<String>(&__args, "proxy_pool_id")?;
    let proxy_pool_node_id = take_opt::<String>(&__args, "proxy_pool_node_id")?;
    let proxy_via_relay = take_opt::<bool>(&__args, "proxy_via_relay")?;
      finish(super::test_account_proxy(app, mgr, webview, provider_id, proxy_url, account_uuid, proxy_pool_id, proxy_pool_node_id, proxy_via_relay).await)
    }
    "update_relay_proxy_settings" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let enabled: bool = take::<bool>(&__args, "enabled")?;
    let pool_id = take_opt::<String>(&__args, "pool_id")?;
    let node_id = take_opt::<String>(&__args, "node_id")?;
    let manual_url = take_opt::<String>(&__args, "manual_url")?;
    let bypass_tun = take_opt::<bool>(&__args, "bypass_tun")?;
    let enable_ipv6 = take_opt::<bool>(&__args, "enable_ipv6")?;
      finish(super::update_relay_proxy_settings(app, mgr, webview, enabled, pool_id, node_id, manual_url, bypass_tun, enable_ipv6).await)
    }
    "fetch_subscription_nodes" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let source: String = take::<String>(&__args, "source")?;
      finish(super::fetch_subscription_nodes(mgr, webview, source).await)
    }
    "import_proxy_pool_nodes_file" => {
    let app: tauri::AppHandle = app_handle.clone();
    let webview = webview.clone();
      finish(super::import_proxy_pool_nodes_file(app, webview).await)
    }
    "save_proxy_pool" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let id = take_opt::<String>(&__args, "id")?;
    let name: String = take::<String>(&__args, "name")?;
    let raw_proxies: Vec<String> = take::<Vec<String>>(&__args, "raw_proxies")?;
    let timezone = take_opt::<String>(&__args, "timezone")?;
    let account_keys: Vec<AccountKey> = take::<Vec<AccountKey>>(&__args, "account_keys")?;
    let subscription_url = take_opt::<String>(&__args, "subscription_url")?;
    let node_filter = take_opt::<String>(&__args, "node_filter")?;
    let subscription_nodes = take_opt::<Vec<SubscriptionNode>>(&__args, "subscription_nodes")?;
    let bypass_tun = take_opt::<bool>(&__args, "bypass_tun")?;
    let dynamic_rotating = take_opt::<bool>(&__args, "dynamic_rotating")?;
    let enable_ipv6 = take_opt::<bool>(&__args, "enable_ipv6")?;
      finish(super::save_proxy_pool(app, mgr, webview, id, name, raw_proxies, timezone, account_keys, subscription_url, node_filter, subscription_nodes, bypass_tun, dynamic_rotating, enable_ipv6).await)
    }
    "rotate_account_proxy_session" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let provider_id: String = take::<String>(&__args, "provider_id")?;
    let uuid: String = take::<String>(&__args, "uuid")?;
      finish(super::rotate_account_proxy_session(app, mgr, webview, provider_id, uuid).await)
    }
    "delete_proxy_pool" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let pool_id: String = take::<String>(&__args, "pool_id")?;
      finish(super::delete_proxy_pool(app, mgr, webview, pool_id).await)
    }
    "test_proxy_pool" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let provider_id: String = take::<String>(&__args, "provider_id")?;
    let raw_proxies: Vec<String> = take::<Vec<String>>(&__args, "raw_proxies")?;
    let subscription_nodes = take_opt::<Vec<SubscriptionNode>>(&__args, "subscription_nodes")?;
    let bypass_tun = take_opt::<bool>(&__args, "bypass_tun")?;
    let enable_ipv6 = take_opt::<bool>(&__args, "enable_ipv6")?;
      finish(super::test_proxy_pool(app, mgr, webview, provider_id, raw_proxies, subscription_nodes, bypass_tun, enable_ipv6).await)
    }
    "check_accounts_proxy_health" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let provider_id: String = take::<String>(&__args, "provider_id")?;
      finish(super::check_accounts_proxy_health(mgr, webview, provider_id).await)
    }
    "copy_account_cookie" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let provider_id: String = take::<String>(&__args, "provider_id")?;
    let uuid: String = take::<String>(&__args, "uuid")?;
      finish(super::copy_account_cookie(app, mgr, webview, provider_id, uuid).await)
    }
    "import_account_cookies" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let provider_id: String = take::<String>(&__args, "provider_id")?;
    let uuid: String = take::<String>(&__args, "uuid")?;
    let raw_cookies: String = take::<String>(&__args, "raw_cookies")?;
      finish(super::import_account_cookies(app, mgr, webview, provider_id, uuid, raw_cookies).await)
    }
    "start_cue_browser_login" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
      finish(super::start_cue_browser_login(app, mgr, webview, uuid).await)
    }
    "import_cue_token_or_cookies" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
    let raw_input: String = take::<String>(&__args, "raw_input")?;
      finish(super::import_cue_token_or_cookies(app, mgr, webview, uuid, raw_input).await)
    }
    "refresh_cue_account_status" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let uuid: String = take::<String>(&__args, "uuid")?;
      finish(super::refresh_cue_account_status(app, mgr, uuid).await)
    }
    "sync_cue_agents" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let uuid: String = take::<String>(&__args, "uuid")?;
      finish(super::sync_cue_agents(app, mgr, uuid).await)
    }
    "select_cue_agent" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let uuid: String = take::<String>(&__args, "uuid")?;
    let agent_uid: String = take::<String>(&__args, "agent_uid")?;
      finish(super::select_cue_agent(app, mgr, uuid, agent_uid).await)
    }
    "save_cue_custom_role" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let uuid: String = take::<String>(&__args, "uuid")?;
    let role_id = take_opt::<String>(&__args, "role_id")?;
    let name: String = take::<String>(&__args, "name")?;
    let session_uid = take_opt::<String>(&__args, "session_uid")?;
    let role_prompt = take_opt::<String>(&__args, "role_prompt")?;
      finish(super::save_cue_custom_role(app, mgr, uuid, role_id, name, session_uid, role_prompt).await)
    }
    "delete_cue_custom_role" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let uuid: String = take::<String>(&__args, "uuid")?;
    let role_id: String = take::<String>(&__args, "role_id")?;
      finish(super::delete_cue_custom_role(app, mgr, uuid, role_id).await)
    }
    "create_cue_remote_agent" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let uuid: String = take::<String>(&__args, "uuid")?;
    let name: String = take::<String>(&__args, "name")?;
    let instruction = take_opt::<String>(&__args, "instruction")?;
      finish(super::create_cue_remote_agent(app, mgr, uuid, name, instruction).await)
    }
    "get_cue_group_members" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let uuid: String = take::<String>(&__args, "uuid")?;
    let group_id: String = take::<String>(&__args, "group_id")?;
      finish(super::get_cue_group_members(app, mgr, uuid, group_id).await)
    }
    "add_cue_group_members" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let uuid: String = take::<String>(&__args, "uuid")?;
    let group_id: String = take::<String>(&__args, "group_id")?;
    let agent_ids: Vec<String> = take::<Vec<String>>(&__args, "agent_ids")?;
      finish(super::add_cue_group_members(app, mgr, uuid, group_id, agent_ids).await)
    }
    "remove_cue_group_member" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let uuid: String = take::<String>(&__args, "uuid")?;
    let group_id: String = take::<String>(&__args, "group_id")?;
    let agent_id: String = take::<String>(&__args, "agent_id")?;
      finish(super::remove_cue_group_member(app, mgr, uuid, group_id, agent_id).await)
    }
    "rename_cue_agent_group" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let uuid: String = take::<String>(&__args, "uuid")?;
    let group_id: String = take::<String>(&__args, "group_id")?;
    let name: String = take::<String>(&__args, "name")?;
      finish(super::rename_cue_agent_group(app, mgr, uuid, group_id, name).await)
    }
    "start_pickle_browser_login" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
      finish(super::start_pickle_browser_login(app, mgr, webview, uuid).await)
    }
    "cancel_pickle_browser_waiting" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
      finish(super::cancel_pickle_browser_waiting(app, mgr, webview, uuid).await)
    }
    "send_pickle_sms_code" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
    let phone: String = take::<String>(&__args, "phone")?;
    let region = take_opt::<String>(&__args, "region")?;
      finish(super::send_pickle_sms_code(mgr, webview, uuid, phone, region).await)
    }
    "login_pickle_sms_code" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
    let phone: String = take::<String>(&__args, "phone")?;
    let code: String = take::<String>(&__args, "code")?;
      finish(super::login_pickle_sms_code(app, mgr, webview, uuid, phone, code).await)
    }
    "import_pickle_callback_or_token" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
    let raw_input: String = take::<String>(&__args, "raw_input")?;
      finish(super::import_pickle_callback_or_token(app, mgr, webview, uuid, raw_input).await)
    }
    "logout_pickle_account" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
      finish(super::logout_pickle_account(app, mgr, webview, uuid).await)
    }
    "refresh_pickle_account_status" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
      finish(super::refresh_pickle_account_status(app, mgr, webview, uuid).await)
    }
    "set_pickle_account_settings" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
    let profile = take_opt::<String>(&__args, "profile")?;
    let headers_json = take_opt::<String>(&__args, "headers_json")?;
    let invite = take_opt::<String>(&__args, "invite")?;
    let invite_clear = take_opt::<bool>(&__args, "invite_clear")?;
    let browser_env = take_opt::<String>(&__args, "browser_env")?;
    let browser_env_clear = take_opt::<bool>(&__args, "browser_env_clear")?;
      finish(super::set_pickle_account_settings(app, mgr, webview, uuid, profile, headers_json, invite, invite_clear, browser_env, browser_env_clear).await)
    }
    "get_pickle_effective_headers" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
      finish(super::get_pickle_effective_headers(mgr, webview, uuid).await)
    }
    "sync_pickle_latest_build" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
      finish(super::sync_pickle_latest_build(app, mgr, webview, uuid).await)
    }
    "open_pickle_invite_window" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
    let url = take_opt::<String>(&__args, "url")?;
    let mobile = take_opt::<bool>(&__args, "mobile")?;
      finish(super::open_pickle_invite_window(app, mgr, webview, uuid, url, mobile).await)
    }
    "verify_pickle_invite" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
    let input: String = take::<String>(&__args, "input")?;
      finish(super::verify_pickle_invite(mgr, webview, uuid, input).await)
    }
    "logout_cue_account" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let uuid: String = take::<String>(&__args, "uuid")?;
      finish(super::logout_cue_account(app, mgr, uuid).await)
    }
    "start_xiaodou_qr_login" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
      finish(super::start_xiaodou_qr_login(mgr, webview, uuid).await)
    }
    _ => Err(format!("未知命令: {cmd}")),
  }
}

async fn dispatch_chunk_1(
  app_handle: tauri::AppHandle,
  webview: tauri::Webview,
  cmd: &str,
  __args: &serde_json::Value,
) -> Result<serde_json::Value, String> {
  let _ = &app_handle;
  let _ = &webview;
  match cmd {
    "poll_xiaodou_qr_login" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
    let token: String = take::<String>(&__args, "token")?;
      finish(super::poll_xiaodou_qr_login(app, mgr, webview, uuid, token).await)
    }
    "logout_xiaodou_account" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
      finish(super::logout_xiaodou_account(app, mgr, webview, uuid).await)
    }
    "start_dot_browser_login" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
      finish(super::start_dot_browser_login(app, mgr, webview, uuid).await)
    }
    "cancel_dot_browser_login" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
      finish(super::cancel_dot_browser_login(app, mgr, webview, uuid).await)
    }
    "complete_dot_oauth_callback" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
    let input: String = take::<String>(&__args, "input")?;
      finish(super::complete_dot_oauth_callback(app, mgr, webview, uuid, input).await)
    }
    "logout_dot_account" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
      finish(super::logout_dot_account(app, mgr, webview, uuid).await)
    }
    "start_gemini_browser_login" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
      finish(super::start_gemini_browser_login(app, mgr, webview, uuid).await)
    }
    "cancel_gemini_browser_login" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
      finish(super::cancel_gemini_browser_login(app, mgr, webview, uuid).await)
    }
    "sync_login_cookies_and_probe" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let provider_id: String = take::<String>(&__args, "provider_id")?;
    let uuid: String = take::<String>(&__args, "uuid")?;
      finish(super::sync_login_cookies_and_probe(app, mgr, webview, provider_id, uuid).await)
    }
    "send_xiaodou_sms_code" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
    let mobile: String = take::<String>(&__args, "mobile")?;
      finish(super::send_xiaodou_sms_code(mgr, webview, uuid, mobile).await)
    }
    "login_xiaodou_sms_code" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
    let mobile: String = take::<String>(&__args, "mobile")?;
    let code: String = take::<String>(&__args, "code")?;
      finish(super::login_xiaodou_sms_code(app, mgr, webview, uuid, mobile, code).await)
    }
    "open_xiaodou_sso_login" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
      finish(super::open_xiaodou_sso_login(app, mgr, webview, uuid).await)
    }
    "check_xiaodou_login_status" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
      finish(super::check_xiaodou_login_status(app, mgr, webview, uuid).await)
    }
    "cancel_cue_browser_waiting" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
      finish(super::cancel_cue_browser_waiting(app, mgr, webview, uuid).await)
    }
    "reopen_hark_browser_login" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
      finish(super::reopen_hark_browser_login(app, mgr, webview, uuid).await)
    }
    "cancel_hark_browser_waiting" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
      finish(super::cancel_hark_browser_waiting(app, mgr, webview, uuid).await)
    }
    "send_cue_direct_message" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
    let content: String = take::<String>(&__args, "content")?;
      finish(super::send_cue_direct_message(app, mgr, webview, uuid, content).await)
    }
    "clear_cue_direct_chat" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
      finish(super::clear_cue_direct_chat(app, mgr, webview, uuid).await)
    }
    "set_account_lightweight_chat" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let provider_id: String = take::<String>(&__args, "provider_id")?;
    let uuid: String = take::<String>(&__args, "uuid")?;
    let enabled: bool = take::<bool>(&__args, "enabled")?;
      finish(super::set_account_lightweight_chat(app, mgr, webview, provider_id, uuid, enabled).await)
    }
    "prewarm_account" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let provider_id: String = take::<String>(&__args, "provider_id")?;
    let uuid: String = take::<String>(&__args, "uuid")?;
      finish(super::prewarm_account(app, mgr, webview, provider_id, uuid).await)
    }
    "batch_set_lightweight_chat" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let enabled: bool = take::<bool>(&__args, "enabled")?;
      finish(super::batch_set_lightweight_chat(app, mgr, webview, enabled).await)
    }
    "optimize_background_chromium" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let provider_id = take_opt::<String>(&__args, "provider_id")?;
    let provider_ids = take_opt::<Vec<String>>(&__args, "provider_ids")?;
      finish(super::optimize_background_chromium(app, mgr, webview, provider_id, provider_ids).await)
    }
    "send_direct_message" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let provider_id: String = take::<String>(&__args, "provider_id")?;
    let uuid: String = take::<String>(&__args, "uuid")?;
    let content: String = take::<String>(&__args, "content")?;
    let attachments = take_opt::<Vec<crate::protocol_client::DirectUploadAttachment>>(&__args, "attachments")?;
      finish(super::send_direct_message(app, mgr, webview, provider_id, uuid, content, attachments).await)
    }
    "resolve_direct_approval" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let provider_id: String = take::<String>(&__args, "provider_id")?;
    let uuid: String = take::<String>(&__args, "uuid")?;
    let msg_id: String = take::<String>(&__args, "msg_id")?;
    let decision: String = take::<String>(&__args, "decision")?;
      finish(super::resolve_direct_approval(app, mgr, webview, provider_id, uuid, msg_id, decision).await)
    }
    "clear_direct_chat" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let provider_id: String = take::<String>(&__args, "provider_id")?;
    let uuid: String = take::<String>(&__args, "uuid")?;
      finish(super::clear_direct_chat(app, mgr, webview, provider_id, uuid).await)
    }
    "delete_direct_messages" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let provider_id: String = take::<String>(&__args, "provider_id")?;
    let uuid: String = take::<String>(&__args, "uuid")?;
    let message_ids: Vec<String> = take::<Vec<String>>(&__args, "message_ids")?;
      finish(super::delete_direct_messages(app, mgr, webview, provider_id, uuid, message_ids).await)
    }
    "cancel_direct_message" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let provider_id: String = take::<String>(&__args, "provider_id")?;
    let uuid: String = take::<String>(&__args, "uuid")?;
    let msg_id: String = take::<String>(&__args, "msg_id")?;
      finish(super::cancel_direct_message(app, mgr, webview, provider_id, uuid, msg_id).await)
    }
    "retry_direct_message" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let provider_id: String = take::<String>(&__args, "provider_id")?;
    let uuid: String = take::<String>(&__args, "uuid")?;
    let msg_id: String = take::<String>(&__args, "msg_id")?;
      finish(super::retry_direct_message(app, mgr, webview, provider_id, uuid, msg_id).await)
    }
    "export_chat_markdown" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let filename: String = take::<String>(&__args, "filename")?;
    let content: String = take::<String>(&__args, "content")?;
      finish(super::export_chat_markdown(app, mgr, webview, filename, content).await)
    }
    _ => Err(format!("未知命令: {cmd}")),
  }
}

async fn dispatch_chunk_2(
  app_handle: tauri::AppHandle,
  webview: tauri::Webview,
  cmd: &str,
  __args: &serde_json::Value,
) -> Result<serde_json::Value, String> {
  let _ = &app_handle;
  let _ = &webview;
  match cmd {
    "set_protocol_capture_enabled" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let enabled: bool = take::<bool>(&__args, "enabled")?;
      finish(super::set_protocol_capture_enabled(app, mgr, webview, enabled).await)
    }
    "export_protocol_capture" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
      finish(super::export_protocol_capture(app, mgr, webview).await)
    }
    "remove_account" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let provider_id: String = take::<String>(&__args, "provider_id")?;
    let uuid: String = take::<String>(&__args, "uuid")?;
      finish(super::remove_account(app, mgr, provider_id, uuid).await)
    }
    "reorder_accounts" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let provider_id: String = take::<String>(&__args, "provider_id")?;
    let ordered_uuids: Vec<String> = take::<Vec<String>>(&__args, "ordered_uuids")?;
      finish(super::reorder_accounts(mgr, webview, provider_id, ordered_uuids).await)
    }
    "reorder_providers" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let ordered_provider_ids: Vec<String> = take::<Vec<String>>(&__args, "ordered_provider_ids")?;
      finish(super::reorder_providers(mgr, webview, ordered_provider_ids).await)
    }
    "reorder_group_chats" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let ordered_group_ids: Vec<String> = take::<Vec<String>>(&__args, "ordered_group_ids")?;
      finish(super::reorder_group_chats(mgr, webview, ordered_group_ids).await)
    }
    "reload_account" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let provider_id: String = take::<String>(&__args, "provider_id")?;
    let uuid: String = take::<String>(&__args, "uuid")?;
      finish(super::reload_account(app, mgr, webview, provider_id, uuid).await)
    }
    "clear_account_data" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let provider_id: String = take::<String>(&__args, "provider_id")?;
    let uuid: String = take::<String>(&__args, "uuid")?;
      finish(super::clear_account_data(app, mgr, webview, provider_id, uuid).await)
    }
    "reveal_downloaded_file" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let download_id: u64 = take::<u64>(&__args, "download_id")?;
      finish(super::reveal_downloaded_file(mgr, webview, download_id).await)
    }
    "pick_download_directory" => {
    let app: tauri::AppHandle = app_handle.clone();
    let webview = webview.clone();
    let current_directory = take_opt::<std::path::PathBuf>(&__args, "current_directory")?;
      finish(super::pick_download_directory(app, webview, current_directory).await)
    }
    "switch_account" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let provider_id: String = take::<String>(&__args, "provider_id")?;
    let uuid: String = take::<String>(&__args, "uuid")?;
      finish(super::switch_account(app, mgr, provider_id, uuid).await)
    }
    "set_modal_active" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let active: bool = take::<bool>(&__args, "active")?;
      finish(super::set_modal_active(app, mgr, active).await)
    }
    "set_ui_zoom" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let zoom_percent: u16 = take::<u16>(&__args, "zoom_percent")?;
    let persist = take_opt::<bool>(&__args, "persist")?;
      finish(super::set_ui_zoom(app, mgr, webview, zoom_percent, persist).await)
    }
    "set_desktop_drawer_open" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let open: bool = take::<bool>(&__args, "open")?;
      finish(super::set_desktop_drawer_open(app, mgr, open).await)
    }
    "set_desktop_left_pane_width" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let width: f64 = take::<f64>(&__args, "width")?;
    let top_offset = take_opt::<f64>(&__args, "top_offset")?;
    let right_inset = take_opt::<f64>(&__args, "right_inset")?;
    let bottom_inset = take_opt::<f64>(&__args, "bottom_inset")?;
    let viewport_width = take_opt::<f64>(&__args, "viewport_width")?;
    let viewport_height = take_opt::<f64>(&__args, "viewport_height")?;
    let measured_viewport = take_opt::<bool>(&__args, "measured_viewport")?;
      finish(super::set_desktop_left_pane_width(app, mgr, width, top_offset, right_inset, bottom_inset, viewport_width, viewport_height, measured_viewport).await)
    }
    "set_app_theme" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let mode: String = take::<String>(&__args, "mode")?;
    let effective_dark: bool = take::<bool>(&__args, "effective_dark")?;
      finish(super::set_app_theme(app, mgr, webview, mode, effective_dark).await)
    }
    "set_app_language" => {
    let app: tauri::AppHandle = app_handle.clone();
    let webview = webview.clone();
    let language: String = take::<String>(&__args, "language")?;
      finish(super::set_app_language(app, webview, language).await)
    }
    "open_official_site" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let provider_id: String = take::<String>(&__args, "provider_id")?;
      finish(super::open_official_site(app, mgr, provider_id).await)
    }
    "resolve_uuid_conflict" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let keep_provider_id: String = take::<String>(&__args, "keep_provider_id")?;
    let uuid: String = take::<String>(&__args, "uuid")?;
      finish(super::resolve_uuid_conflict(mgr, keep_provider_id, uuid).await)
    }
    "dismiss_notice" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
      finish(super::dismiss_notice(mgr).await)
    }
    "trigger_quota_sync" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
      finish(super::trigger_quota_sync(app, mgr).await)
    }
    "update_app_settings" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let minimize_to_tray: bool = take::<bool>(&__args, "minimize_to_tray")?;
    let prevent_sleep = take_opt::<bool>(&__args, "prevent_sleep")?;
    let telemetry_enabled = take_opt::<bool>(&__args, "telemetry_enabled")?;
    let global_shortcut: String = take::<String>(&__args, "global_shortcut")?;
    let auto_approve = take_opt::<bool>(&__args, "auto_approve")?;
    let isolate_same_proxy_keep_alive = take_opt::<bool>(&__args, "isolate_same_proxy_keep_alive")?;
    let max_warm_desktop_views = take_opt::<u8>(&__args, "max_warm_desktop_views")?;
    let idle_reclaim_mins = take_opt::<u16>(&__args, "idle_reclaim_mins")?;
    let silent_sync_interval_mins = take_opt::<u16>(&__args, "silent_sync_interval_mins")?;
    let enable_protocol_transport = take_opt::<bool>(&__args, "enable_protocol_transport")?;
    let ui_zoom_percent = take_opt::<u16>(&__args, "ui_zoom_percent")?;
    let reply_notification_enabled = take_opt::<bool>(&__args, "reply_notification_enabled")?;
    let reply_sound_enabled = take_opt::<bool>(&__args, "reply_sound_enabled")?;
    let reply_sound_preset = take_opt::<String>(&__args, "reply_sound_preset")?;
    let reply_sound_volume = take_opt::<u8>(&__args, "reply_sound_volume")?;
    let reply_sound_custom_name = take_opt::<String>(&__args, "reply_sound_custom_name")?;
    let reply_sound_custom_data_url = take_opt::<String>(&__args, "reply_sound_custom_data_url")?;
    let clear_reply_sound_custom = take_opt::<bool>(&__args, "clear_reply_sound_custom")?;
    let notify_only_when_background = take_opt::<bool>(&__args, "notify_only_when_background")?;
    let local_reply_notify_enabled = take_opt::<bool>(&__args, "local_reply_notify_enabled")?;
    let download_directory = take_opt::<String>(&__args, "download_directory")?;
    let translation_engine = take_opt::<String>(&__args, "translation_engine")?;
    let translation_target_lang = take_opt::<String>(&__args, "translation_target_lang")?;
    let translation_secondary_lang = take_opt::<String>(&__args, "translation_secondary_lang")?;
    let translation_muse_uuids = take_opt::<Vec<String>>(&__args, "translation_muse_uuids")?;
    let domestic_direct_enabled = take_opt::<bool>(&__args, "domestic_direct_enabled")?;
    let domestic_direct_rules = take_opt::<String>(&__args, "domestic_direct_rules")?;
      finish(super::update_app_settings(app, mgr, webview, minimize_to_tray, prevent_sleep, telemetry_enabled, global_shortcut, auto_approve, isolate_same_proxy_keep_alive, max_warm_desktop_views, idle_reclaim_mins, silent_sync_interval_mins, enable_protocol_transport, ui_zoom_percent, reply_notification_enabled, reply_sound_enabled, reply_sound_preset, reply_sound_volume, reply_sound_custom_name, reply_sound_custom_data_url, clear_reply_sound_custom, notify_only_when_background, local_reply_notify_enabled, download_directory, translation_engine, translation_target_lang, translation_secondary_lang, translation_muse_uuids, domestic_direct_enabled, domestic_direct_rules).await)
    }
    "translate_text" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let text: String = take::<String>(&__args, "text")?;
    let target_lang_override = take_opt::<String>(&__args, "target_lang_override")?;
      finish(super::translate_text(app, mgr, webview, text, target_lang_override).await)
    }
    "test_reply_notification" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let enable_popup: bool = take::<bool>(&__args, "enable_popup")?;
    let enable_sound: bool = take::<bool>(&__args, "enable_sound")?;
      finish(super::test_reply_notification(app, mgr, webview, enable_popup, enable_sound).await)
    }
    "switch_direct_chat_topic" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let provider_id: String = take::<String>(&__args, "provider_id")?;
    let uuid: String = take::<String>(&__args, "uuid")?;
    let topic_id: String = take::<String>(&__args, "topic_id")?;
      finish(super::switch_direct_chat_topic(app, mgr, webview, provider_id, uuid, topic_id).await)
    }
    "delete_direct_chat_topic" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let provider_id: String = take::<String>(&__args, "provider_id")?;
    let uuid: String = take::<String>(&__args, "uuid")?;
    let topic_id: String = take::<String>(&__args, "topic_id")?;
      finish(super::delete_direct_chat_topic(app, mgr, webview, provider_id, uuid, topic_id).await)
    }
    "save_prompt_template" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let id = take_opt::<String>(&__args, "id")?;
    let shortcut: String = take::<String>(&__args, "shortcut")?;
    let title: String = take::<String>(&__args, "title")?;
    let content: String = take::<String>(&__args, "content")?;
      finish(super::save_prompt_template(app, mgr, webview, id, shortcut, title, content).await)
    }
    "delete_prompt_template" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let id: String = take::<String>(&__args, "id")?;
      finish(super::delete_prompt_template(app, mgr, webview, id).await)
    }
    "upsert_note" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let id = take_opt::<String>(&__args, "id")?;
    let title: String = take::<String>(&__args, "title")?;
    let content: String = take::<String>(&__args, "content")?;
    let tags: Vec<String> = take::<Vec<String>>(&__args, "tags")?;
    let pinned: bool = take::<bool>(&__args, "pinned")?;
    let source_label = take_opt::<String>(&__args, "source_label")?;
      finish(super::upsert_note(app, mgr, webview, id, title, content, tags, pinned, source_label).await)
    }
    _ => Err(format!("未知命令: {cmd}")),
  }
}

async fn dispatch_chunk_3(
  app_handle: tauri::AppHandle,
  webview: tauri::Webview,
  cmd: &str,
  __args: &serde_json::Value,
) -> Result<serde_json::Value, String> {
  let _ = &app_handle;
  let _ = &webview;
  match cmd {
    "delete_note" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let note_id: String = take::<String>(&__args, "note_id")?;
      finish(super::delete_note(app, mgr, webview, note_id).await)
    }
    "export_note_markdown" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let note_id: String = take::<String>(&__args, "note_id")?;
      finish(super::export_note_markdown(app, mgr, webview, note_id).await)
    }
    "set_ai_note_access" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let enabled: bool = take::<bool>(&__args, "enabled")?;
      finish(super::set_ai_note_access(app, mgr, webview, enabled).await)
    }
    "resolve_ai_note_action" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let scope: String = take::<String>(&__args, "scope")?;
    let target_id: String = take::<String>(&__args, "target_id")?;
    let msg_id: String = take::<String>(&__args, "msg_id")?;
    let action_id: String = take::<String>(&__args, "action_id")?;
    let approve: bool = take::<bool>(&__args, "approve")?;
      finish(super::resolve_ai_note_action(app, mgr, webview, scope, target_id, msg_id, action_id, approve).await)
    }
    "undo_ai_note_action" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let scope: String = take::<String>(&__args, "scope")?;
    let target_id: String = take::<String>(&__args, "target_id")?;
    let msg_id: String = take::<String>(&__args, "msg_id")?;
    let action_id: String = take::<String>(&__args, "action_id")?;
      finish(super::undo_ai_note_action(app, mgr, webview, scope, target_id, msg_id, action_id).await)
    }
    "add_custom_provider" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let name: String = take::<String>(&__args, "name")?;
    let short_name = take_opt::<String>(&__args, "short_name")?;
    let entry_url: String = take::<String>(&__args, "entry_url")?;
    let allowed_hosts = take_opt::<Vec<String>>(&__args, "allowed_hosts")?;
    let launch_lang = take_opt::<String>(&__args, "launch_lang")?;
      finish(super::add_custom_provider(app, mgr, webview, name, short_name, entry_url, allowed_hosts, launch_lang).await)
    }
    "delete_custom_provider" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let provider_id: String = take::<String>(&__args, "provider_id")?;
      finish(super::delete_custom_provider(app, mgr, webview, provider_id).await)
    }
    "update_custom_provider" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let provider_id: String = take::<String>(&__args, "provider_id")?;
    let name: String = take::<String>(&__args, "name")?;
    let short_name = take_opt::<String>(&__args, "short_name")?;
    let entry_url: String = take::<String>(&__args, "entry_url")?;
    let allowed_hosts = take_opt::<Vec<String>>(&__args, "allowed_hosts")?;
    let launch_lang = take_opt::<String>(&__args, "launch_lang")?;
      finish(super::update_custom_provider(app, mgr, webview, provider_id, name, short_name, entry_url, allowed_hosts, launch_lang).await)
    }
    "set_provider_launch_lang" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let provider_id: String = take::<String>(&__args, "provider_id")?;
    let lang: String = take::<String>(&__args, "lang")?;
      finish(super::set_provider_launch_lang(app, mgr, webview, provider_id, lang).await)
    }
    "set_provider_browser_env" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let provider_id: String = take::<String>(&__args, "provider_id")?;
    let config_json: String = take::<String>(&__args, "config_json")?;
      finish(super::set_provider_browser_env(app, mgr, webview, provider_id, config_json).await)
    }
    "set_account_browser_env" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let provider_id: String = take::<String>(&__args, "provider_id")?;
    let uuid: String = take::<String>(&__args, "uuid")?;
    let env: String = take::<String>(&__args, "env")?;
      finish(super::set_account_browser_env(app, mgr, webview, provider_id, uuid, env).await)
    }
    "update_webdav_auto_sync" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let url: String = take::<String>(&__args, "url")?;
    let username: String = take::<String>(&__args, "username")?;
    let password: String = take::<String>(&__args, "password")?;
    let filename = take_opt::<String>(&__args, "filename")?;
    let sync_passphrase: String = take::<String>(&__args, "sync_passphrase")?;
    let auto_sync_enabled: bool = take::<bool>(&__args, "auto_sync_enabled")?;
    let auto_pull_on_startup: bool = take::<bool>(&__args, "auto_pull_on_startup")?;
    let auto_push_interval_mins: u16 = take::<u16>(&__args, "auto_push_interval_mins")?;
    let auto_include_proxy: bool = take::<bool>(&__args, "auto_include_proxy")?;
    let auto_include_full_config = take_opt::<bool>(&__args, "auto_include_full_config")?;
      finish(super::update_webdav_auto_sync(app, mgr, webview, url, username, password, filename, sync_passphrase, auto_sync_enabled, auto_pull_on_startup, auto_push_interval_mins, auto_include_proxy, auto_include_full_config).await)
    }
    "update_cloud_sync_config" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let config: CloudSyncRequestConfig = take::<CloudSyncRequestConfig>(&__args, "config")?;
    let sync_passphrase: String = take::<String>(&__args, "sync_passphrase")?;
    let auto_sync_enabled: bool = take::<bool>(&__args, "auto_sync_enabled")?;
    let auto_pull_on_startup: bool = take::<bool>(&__args, "auto_pull_on_startup")?;
    let auto_push_on_auth: bool = take::<bool>(&__args, "auto_push_on_auth")?;
    let auto_pull_on_resume: bool = take::<bool>(&__args, "auto_pull_on_resume")?;
    let auto_push_interval_mins: u16 = take::<u16>(&__args, "auto_push_interval_mins")?;
    let auto_include_proxy: bool = take::<bool>(&__args, "auto_include_proxy")?;
    let auto_include_full_config = take_opt::<bool>(&__args, "auto_include_full_config")?;
      finish(super::update_cloud_sync_config(app, mgr, webview, config, sync_passphrase, auto_sync_enabled, auto_pull_on_startup, auto_push_on_auth, auto_pull_on_resume, auto_push_interval_mins, auto_include_proxy, auto_include_full_config).await)
    }
    "export_cloud_sync_config_qr" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let config: CloudSyncRequestConfig = take::<CloudSyncRequestConfig>(&__args, "config")?;
    let sync_passphrase: String = take::<String>(&__args, "sync_passphrase")?;
    let auto_sync_enabled: bool = take::<bool>(&__args, "auto_sync_enabled")?;
    let auto_pull_on_startup: bool = take::<bool>(&__args, "auto_pull_on_startup")?;
    let auto_push_on_auth: bool = take::<bool>(&__args, "auto_push_on_auth")?;
    let auto_pull_on_resume: bool = take::<bool>(&__args, "auto_pull_on_resume")?;
    let auto_push_interval_mins: u16 = take::<u16>(&__args, "auto_push_interval_mins")?;
    let auto_include_proxy: bool = take::<bool>(&__args, "auto_include_proxy")?;
      finish(super::export_cloud_sync_config_qr(mgr, webview, config, sync_passphrase, auto_sync_enabled, auto_pull_on_startup, auto_push_on_auth, auto_pull_on_resume, auto_push_interval_mins, auto_include_proxy).await)
    }
    "import_cloud_sync_config_uri" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let config_uri: String = take::<String>(&__args, "config_uri")?;
    let pull_now = take_opt::<bool>(&__args, "pull_now")?;
      finish(super::import_cloud_sync_config_uri(app, mgr, webview, config_uri, pull_now).await)
    }
    "select_group_chat" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let group_id = take_opt::<String>(&__args, "group_id")?;
      finish(super::select_group_chat(app, mgr, webview, group_id).await)
    }
    "create_group_chat" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let name: String = take::<String>(&__args, "name")?;
    let members: Vec<AccountKey> = take::<Vec<AccountKey>>(&__args, "members")?;
      finish(super::create_group_chat(app, mgr, webview, name, members).await)
    }
    "update_group_chat" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let group_id: String = take::<String>(&__args, "group_id")?;
    let name: String = take::<String>(&__args, "name")?;
    let members: Vec<AccountKey> = take::<Vec<AccountKey>>(&__args, "members")?;
      finish(super::update_group_chat(app, mgr, webview, group_id, name, members).await)
    }
    "delete_group_chat" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let group_id: String = take::<String>(&__args, "group_id")?;
      finish(super::delete_group_chat(app, mgr, webview, group_id).await)
    }
    "send_group_message" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let group_id: String = take::<String>(&__args, "group_id")?;
    let content: String = take::<String>(&__args, "content")?;
    let target_members = take_opt::<Vec<AccountKey>>(&__args, "target_members")?;
    let auto_channels = take_opt::<Vec<String>>(&__args, "auto_channels")?;
    let attachments = take_opt::<Vec<crate::protocol_client::DirectUploadAttachment>>(&__args, "attachments")?;
    let reply_to_id = take_opt::<String>(&__args, "reply_to_id")?;
    let template_id = take_opt::<String>(&__args, "template_id")?;
      finish(super::send_group_message(app, mgr, webview, group_id, content, target_members, auto_channels, attachments, reply_to_id, template_id).await)
    }
    "retry_group_message" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let group_id: String = take::<String>(&__args, "group_id")?;
    let msg_id: String = take::<String>(&__args, "msg_id")?;
    let resume_commander = take_opt::<bool>(&__args, "resume_commander")?;
    let force_retry = take_opt::<bool>(&__args, "force_retry")?;
      finish(super::retry_group_message(app, mgr, webview, group_id, msg_id, resume_commander, force_retry).await)
    }
    "resolve_group_approval" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let group_id: String = take::<String>(&__args, "group_id")?;
    let msg_id: String = take::<String>(&__args, "msg_id")?;
    let decision: String = take::<String>(&__args, "decision")?;
    let input_text = take_opt::<String>(&__args, "input_text")?;
      finish(super::resolve_group_approval(app, mgr, webview, group_id, msg_id, decision, input_text).await)
    }
    "load_cached_media" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let cache_file: String = take::<String>(&__args, "cache_file")?;
    let max_bytes = take_opt::<u64>(&__args, "max_bytes")?;
      finish(super::load_cached_media(app, mgr, webview, cache_file, max_bytes).await)
    }
    "load_chat_history" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let owner: String = take::<String>(&__args, "owner")?;
    let before: usize = take::<usize>(&__args, "before")?;
      finish(super::load_chat_history(mgr, webview, owner, before).await)
    }
    "save_cached_media_to_downloads" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let cache_file: String = take::<String>(&__args, "cache_file")?;
    let suggested_name = take_opt::<String>(&__args, "suggested_name")?;
      finish(super::save_cached_media_to_downloads(app, mgr, webview, cache_file, suggested_name).await)
    }
    "download_media_url_to_downloads" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let url: String = take::<String>(&__args, "url")?;
    let suggested_name = take_opt::<String>(&__args, "suggested_name")?;
    let provider_id = take_opt::<String>(&__args, "provider_id")?;
    let account_uuid = take_opt::<String>(&__args, "account_uuid")?;
      finish(super::download_media_url_to_downloads(app, mgr, webview, url, suggested_name, provider_id, account_uuid).await)
    }
    "sync_group_message_reply" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let group_id: String = take::<String>(&__args, "group_id")?;
    let msg_id: String = take::<String>(&__args, "msg_id")?;
      finish(super::sync_group_message_reply(app, mgr, webview, group_id, msg_id).await)
    }
    "clear_group_messages" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let group_id: String = take::<String>(&__args, "group_id")?;
      finish(super::clear_group_messages(mgr, webview, group_id).await)
    }
    "delete_group_messages" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let group_id: String = take::<String>(&__args, "group_id")?;
    let message_ids: Vec<String> = take::<Vec<String>>(&__args, "message_ids")?;
      finish(super::delete_group_messages(mgr, webview, group_id, message_ids).await)
    }
    _ => Err(format!("未知命令: {cmd}")),
  }
}

async fn dispatch_chunk_4(
  app_handle: tauri::AppHandle,
  webview: tauri::Webview,
  cmd: &str,
  __args: &serde_json::Value,
) -> Result<serde_json::Value, String> {
  let _ = &app_handle;
  let _ = &webview;
  match cmd {
    "clear_local_deleted_items" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
      finish(super::clear_local_deleted_items(mgr, webview).await)
    }
    "start_group_new_topic" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let group_id: String = take::<String>(&__args, "group_id")?;
    let keep_shared_context: bool = take::<bool>(&__args, "keep_shared_context")?;
      finish(super::start_group_new_topic(mgr, webview, group_id, keep_shared_context).await)
    }
    "update_group_knowledge" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let group_id: String = take::<String>(&__args, "group_id")?;
    let shared_context: String = take::<String>(&__args, "shared_context")?;
    let shared_skills: Vec<GroupSharedSkill> = take::<Vec<GroupSharedSkill>>(&__args, "shared_skills")?;
    let member_roles: Vec<GroupMemberRole> = take::<Vec<GroupMemberRole>>(&__args, "member_roles")?;
      finish(super::update_group_knowledge(app, mgr, webview, group_id, shared_context, shared_skills, member_roles).await)
    }
    "append_group_shared_context" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let group_id: String = take::<String>(&__args, "group_id")?;
    let snippet: String = take::<String>(&__args, "snippet")?;
      finish(super::append_group_shared_context(app, mgr, webview, group_id, snippet).await)
    }
    "upsert_external_agent" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let id = take_opt::<String>(&__args, "id")?;
    let kind: ExternalAgentKind = take::<ExternalAgentKind>(&__args, "kind")?;
    let name: String = take::<String>(&__args, "name")?;
    let base_url: String = take::<String>(&__args, "base_url")?;
    let api_key: String = take::<String>(&__args, "api_key")?;
    let model: String = take::<String>(&__args, "model")?;
    let command: String = take::<String>(&__args, "command")?;
    let args: Vec<String> = take::<Vec<String>>(&__args, "args")?;
    let workdir = take_opt::<String>(&__args, "workdir")?;
    let provider_preset = take_opt::<String>(&__args, "provider_preset")?;
    let supports_vision = take_opt::<bool>(&__args, "supports_vision")?;
    let enable_computer_use = take_opt::<bool>(&__args, "enable_computer_use")?;
      finish(super::upsert_external_agent(app, mgr, webview, id, kind, name, base_url, api_key, model, command, args, workdir, provider_preset, supports_vision, enable_computer_use).await)
    }
    "delete_external_agent" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let id: String = take::<String>(&__args, "id")?;
      finish(super::delete_external_agent(app, mgr, webview, id).await)
    }
    "fetch_openai_models" => {
    let webview = webview.clone();
    let base_url: String = take::<String>(&__args, "base_url")?;
    let api_key: String = take::<String>(&__args, "api_key")?;
      finish(super::fetch_openai_models(webview, base_url, api_key).await)
    }
    "check_desktop_control_permissions" => {
    let webview = webview.clone();
      finish(super::check_desktop_control_permissions(webview).await)
    }
    "get_desktop_queue_status" => {
    let webview = webview.clone();
      finish(super::get_desktop_queue_status(webview).await)
    }
    "open_desktop_permission_settings" => {
    let webview = webview.clone();
    let kind: String = take::<String>(&__args, "kind")?;
      finish(super::open_desktop_permission_settings(webview, kind).await)
    }
    "update_computer_use_settings" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let settings: ComputerUseSettings = take::<ComputerUseSettings>(&__args, "settings")?;
      finish(super::update_computer_use_settings(app, mgr, webview, settings).await)
    }
    "stop_desktop_control" => {
    let app: tauri::AppHandle = app_handle.clone();
    let webview = webview.clone();
      finish(super::stop_desktop_control(app, webview).await)
    }
    "resolve_desktop_approval" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let approval_id: String = take::<String>(&__args, "approval_id")?;
    let decision: String = take::<String>(&__args, "decision")?;
      finish(super::resolve_desktop_approval(app, mgr, webview, approval_id, decision).await)
    }
    "get_local_mcp_status" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
      finish(super::get_local_mcp_status(mgr, webview).await)
    }
    "update_local_mcp_server" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let enabled: bool = take::<bool>(&__args, "enabled")?;
    let port: u16 = take::<u16>(&__args, "port")?;
    let regenerate_token = take_opt::<bool>(&__args, "regenerate_token")?;
      finish(super::update_local_mcp_server(app, mgr, webview, enabled, port, regenerate_token).await)
    }
    "upsert_mcp_server" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let config: McpServerConfig = take::<McpServerConfig>(&__args, "config")?;
      finish(super::upsert_mcp_server(app, mgr, webview, config).await)
    }
    "delete_mcp_server" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let id: String = take::<String>(&__args, "id")?;
      finish(super::delete_mcp_server(app, mgr, webview, id).await)
    }
    "test_mcp_server" => {
    let webview = webview.clone();
    let config: McpServerConfig = take::<McpServerConfig>(&__args, "config")?;
      finish(super::test_mcp_server(webview, config).await)
    }
    "pick_local_attachment_files" => {
    let app: tauri::AppHandle = app_handle.clone();
    let webview = webview.clone();
    let max_count = take_opt::<usize>(&__args, "max_count")?;
      finish(super::pick_local_attachment_files(app, webview, max_count).await)
    }
    "read_clipboard_image" => {
    let webview = webview.clone();
      finish(super::read_clipboard_image(webview).await)
    }
    "convert_heic_to_jpeg" => {
    let webview = webview.clone();
    let name: String = take::<String>(&__args, "name")?;
    let data_base64: String = take::<String>(&__args, "data_base64")?;
      finish(super::convert_heic_to_jpeg(webview, name, data_base64).await)
    }
    "update_group_workflow" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let group_id: String = take::<String>(&__args, "group_id")?;
    let workflow_mode: GroupWorkflowMode = take::<GroupWorkflowMode>(&__args, "workflow_mode")?;
    let max_relay_hops: u8 = take::<u8>(&__args, "max_relay_hops")?;
    let commander = take_opt::<AccountKey>(&__args, "commander")?;
    let cross_member_context = take_opt::<bool>(&__args, "cross_member_context")?;
    let allow_relay_return = take_opt::<bool>(&__args, "allow_relay_return")?;
    let max_revisits_per_member = take_opt::<u8>(&__args, "max_revisits_per_member")?;
      finish(super::update_group_workflow(mgr, webview, group_id, workflow_mode, max_relay_hops, commander, cross_member_context, allow_relay_return, max_revisits_per_member).await)
    }
    "stop_group_relay" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let group_id: String = take::<String>(&__args, "group_id")?;
      finish(super::stop_group_relay(app, mgr, webview, group_id).await)
    }
    "reset_group_thread_binding" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let group_id: String = take::<String>(&__args, "group_id")?;
    let member: AccountKey = take::<AccountKey>(&__args, "member")?;
      finish(super::reset_group_thread_binding(mgr, webview, group_id, member).await)
    }
    "get_site_adapters" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
      finish(super::get_site_adapters(mgr, webview).await)
    }
    "save_site_adapter_overrides" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let raw_json: String = take::<String>(&__args, "raw_json")?;
      finish(super::save_site_adapter_overrides(mgr, webview, raw_json).await)
    }
    "reset_site_adapter_overrides" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
      finish(super::reset_site_adapter_overrides(mgr, webview).await)
    }
    "check_for_updates" => {
    let app: tauri::AppHandle = app_handle.clone();
      finish(super::check_for_updates(app).await)
    }
    "download_and_install_update" => {
    let app: tauri::AppHandle = app_handle.clone();
    let request: InstallUpdateRequest = take::<InstallUpdateRequest>(&__args, "request")?;
      finish(super::download_and_install_update(app, request).await)
    }
    _ => Err(format!("未知命令: {cmd}")),
  }
}

async fn dispatch_chunk_5(
  app_handle: tauri::AppHandle,
  webview: tauri::Webview,
  cmd: &str,
  __args: &serde_json::Value,
) -> Result<serde_json::Value, String> {
  let _ = &app_handle;
  let _ = &webview;
  match cmd {
    "get_community_qr" => {
    let force = take_opt::<bool>(&__args, "force")?;
      finish(super::get_community_qr(force).await)
    }
    "get_special_thanks" => {
    let force = take_opt::<bool>(&__args, "force")?;
      finish(super::get_special_thanks(force).await)
    }
    "window_control" => {
    let app: tauri::AppHandle = app_handle.clone();
    let webview = webview.clone();
    let action: String = take::<String>(&__args, "action")?;
    let direction = take_opt::<String>(&__args, "direction")?;
      finish(super::window_control(app, webview, action, direction).await)
    }
    "open_external_url" => {
    let app: tauri::AppHandle = app_handle.clone();
    let url: String = take::<String>(&__args, "url")?;
      finish(super::open_external_url(app, url).await)
    }
    "export_sync_bundle" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let passphrase: String = take::<String>(&__args, "passphrase")?;
    let include_proxy = take_opt::<bool>(&__args, "include_proxy")?;
    let account_keys = take_opt::<Vec<String>>(&__args, "account_keys")?;
    let include_full_config = take_opt::<bool>(&__args, "include_full_config")?;
      finish(super::export_sync_bundle(app, mgr, webview, passphrase, include_proxy, account_keys, include_full_config).await)
    }
    "import_sync_bundle" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let bundle_json: String = take::<String>(&__args, "bundle_json")?;
    let passphrase: String = take::<String>(&__args, "passphrase")?;
    let include_proxy = take_opt::<bool>(&__args, "include_proxy")?;
    let include_full_config = take_opt::<bool>(&__args, "include_full_config")?;
      finish(super::import_sync_bundle(app, mgr, webview, bundle_json, passphrase, include_proxy, include_full_config).await)
    }
    "start_lan_sync_share" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let passphrase = take_opt::<String>(&__args, "passphrase")?;
    let include_proxy = take_opt::<bool>(&__args, "include_proxy")?;
    let account_keys = take_opt::<Vec<String>>(&__args, "account_keys")?;
    let include_full_config = take_opt::<bool>(&__args, "include_full_config")?;
      finish(super::start_lan_sync_share(app, mgr, webview, passphrase, include_proxy, account_keys, include_full_config).await)
    }
    "start_relay_sync_share" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let relay_url = take_opt::<String>(&__args, "relay_url")?;
    let include_proxy = take_opt::<bool>(&__args, "include_proxy")?;
    let account_keys = take_opt::<Vec<String>>(&__args, "account_keys")?;
    let include_full_config = take_opt::<bool>(&__args, "include_full_config")?;
      finish(super::start_relay_sync_share(app, mgr, webview, relay_url, include_proxy, account_keys, include_full_config).await)
    }
    "stop_lan_sync_share" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
      finish(super::stop_lan_sync_share(app, mgr, webview).await)
    }
    "pull_lan_sync_share" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let address: String = take::<String>(&__args, "address")?;
    let passphrase: String = take::<String>(&__args, "passphrase")?;
    let include_proxy = take_opt::<bool>(&__args, "include_proxy")?;
    let include_full_config = take_opt::<bool>(&__args, "include_full_config")?;
      finish(super::pull_lan_sync_share(app, mgr, webview, address, passphrase, include_proxy, include_full_config).await)
    }
    "scan_sync_qr_code" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
      finish(super::scan_sync_qr_code(app, mgr, webview).await)
    }
    "start_voice_dictation" => {
    let app: tauri::AppHandle = app_handle.clone();
    let webview = webview.clone();
      finish(super::start_voice_dictation(app, webview).await)
    }
    "stop_voice_dictation" => {
    let app: tauri::AppHandle = app_handle.clone();
    let webview = webview.clone();
      finish(super::stop_voice_dictation(app, webview).await)
    }
    "test_webdav_sync" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let url: String = take::<String>(&__args, "url")?;
    let username: String = take::<String>(&__args, "username")?;
    let password: String = take::<String>(&__args, "password")?;
    let filename = take_opt::<String>(&__args, "filename")?;
      finish(super::test_webdav_sync(app, mgr, webview, url, username, password, filename).await)
    }
    "push_webdav_sync" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let url: String = take::<String>(&__args, "url")?;
    let username: String = take::<String>(&__args, "username")?;
    let password: String = take::<String>(&__args, "password")?;
    let filename = take_opt::<String>(&__args, "filename")?;
    let passphrase: String = take::<String>(&__args, "passphrase")?;
    let include_proxy = take_opt::<bool>(&__args, "include_proxy")?;
    let account_keys = take_opt::<Vec<String>>(&__args, "account_keys")?;
    let include_full_config = take_opt::<bool>(&__args, "include_full_config")?;
      finish(super::push_webdav_sync(app, mgr, webview, url, username, password, filename, passphrase, include_proxy, account_keys, include_full_config).await)
    }
    "pull_webdav_sync" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let url: String = take::<String>(&__args, "url")?;
    let username: String = take::<String>(&__args, "username")?;
    let password: String = take::<String>(&__args, "password")?;
    let filename = take_opt::<String>(&__args, "filename")?;
    let passphrase: String = take::<String>(&__args, "passphrase")?;
    let include_proxy = take_opt::<bool>(&__args, "include_proxy")?;
    let include_full_config = take_opt::<bool>(&__args, "include_full_config")?;
      finish(super::pull_webdav_sync(app, mgr, webview, url, username, password, filename, passphrase, include_proxy, include_full_config).await)
    }
    "test_cloud_sync" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let config: CloudSyncRequestConfig = take::<CloudSyncRequestConfig>(&__args, "config")?;
      finish(super::test_cloud_sync(app, mgr, webview, config).await)
    }
    "push_cloud_sync" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let config: CloudSyncRequestConfig = take::<CloudSyncRequestConfig>(&__args, "config")?;
    let passphrase: String = take::<String>(&__args, "passphrase")?;
    let include_proxy = take_opt::<bool>(&__args, "include_proxy")?;
    let account_keys = take_opt::<Vec<String>>(&__args, "account_keys")?;
    let include_full_config = take_opt::<bool>(&__args, "include_full_config")?;
      finish(super::push_cloud_sync(app, mgr, webview, config, passphrase, include_proxy, account_keys, include_full_config).await)
    }
    "pull_cloud_sync" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let config: CloudSyncRequestConfig = take::<CloudSyncRequestConfig>(&__args, "config")?;
    let passphrase: String = take::<String>(&__args, "passphrase")?;
    let include_proxy = take_opt::<bool>(&__args, "include_proxy")?;
    let include_full_config = take_opt::<bool>(&__args, "include_full_config")?;
      finish(super::pull_cloud_sync(app, mgr, webview, config, passphrase, include_proxy, include_full_config).await)
    }
    "google_drive_oauth_authorize" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let client_id: String = take::<String>(&__args, "client_id")?;
    let client_secret: String = take::<String>(&__args, "client_secret")?;
      finish(super::google_drive_oauth_authorize(app, mgr, webview, client_id, client_secret).await)
    }
    "cf_sync_start" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let url: String = take::<String>(&__args, "url")?;
    let passphrase: String = take::<String>(&__args, "passphrase")?;
      finish(super::cf_sync_start(app, mgr, webview, url, passphrase).await)
    }
    "cf_sync_stop" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
      finish(super::cf_sync_stop(app, mgr, webview).await)
    }
    "cf_sync_sync_now" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
      finish(super::cf_sync_sync_now(app, mgr, webview).await)
    }
    "sync_from_phone_now" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let window_ms: Option<u64> = take_opt::<u64>(&__args, "window_ms")?;
    let force: Option<bool> = take_opt::<bool>(&__args, "force")?;
      finish(super::sync_from_phone_now(app, mgr, webview, window_ms, force).await)
    }
    "cf_sync_clear_room" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
      finish(super::cf_sync_clear_room(app, mgr, webview).await)
    }
    "cf_sync_set_content" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let accounts_and_cookies: bool = take::<bool>(&__args, "accounts_and_cookies")?;
    let proxies: bool = take::<bool>(&__args, "proxies")?;
    let settings: bool = take::<bool>(&__args, "settings")?;
    let group_defs: bool = take::<bool>(&__args, "group_defs")?;
    let chat_text: bool = take::<bool>(&__args, "chat_text")?;
    let chat_media: bool = take::<bool>(&__args, "chat_media")?;
    let chat_media_kinds = take_opt::<crate::storage::ChatMediaKinds>(&__args, "chat_media_kinds")?;
      finish(super::cf_sync_set_content(app, mgr, webview, accounts_and_cookies, proxies, settings, group_defs, chat_text, chat_media, chat_media_kinds).await)
    }
    "cf_sync_room_meta" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
      finish(super::cf_sync_room_meta(app, mgr, webview).await)
    }
    "cf_sync_estimate_sizes" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
      finish(super::cf_sync_estimate_sizes(app, mgr, webview).await)
    }
    "self_hosted_sync_auth" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let url: String = take::<String>(&__args, "url")?;
    let username: String = take::<String>(&__args, "username")?;
    let password: String = take::<String>(&__args, "password")?;
    let invite_code = take_opt::<String>(&__args, "invite_code")?;
    let sync_passphrase: String = take::<String>(&__args, "sync_passphrase")?;
    let is_register: bool = take::<bool>(&__args, "is_register")?;
    let sync_realtime_enabled = take_opt::<bool>(&__args, "sync_realtime_enabled")?;
      finish(super::self_hosted_sync_auth(app, mgr, webview, url, username, password, invite_code, sync_passphrase, is_register, sync_realtime_enabled).await)
    }
    "self_hosted_sync_list_devices" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
      finish(super::self_hosted_sync_list_devices(app, mgr, webview).await)
    }
    _ => Err(format!("未知命令: {cmd}")),
  }
}

async fn dispatch_chunk_6(
  app_handle: tauri::AppHandle,
  webview: tauri::Webview,
  cmd: &str,
  __args: &serde_json::Value,
) -> Result<serde_json::Value, String> {
  let _ = &app_handle;
  let _ = &webview;
  match cmd {
    "self_hosted_sync_revoke_device" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let device_id: String = take::<String>(&__args, "device_id")?;
      finish(super::self_hosted_sync_revoke_device(app, mgr, webview, device_id).await)
    }
    "self_hosted_sync_logout" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
      finish(super::self_hosted_sync_logout(app, mgr, webview).await)
    }
    "self_hosted_sync_pull_events_now" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
      finish(super::self_hosted_sync_pull_events_now(app, mgr, webview).await)
    }
    "account_auth" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let server_url = take_opt::<String>(&__args, "server_url")?;
    let username: String = take::<String>(&__args, "username")?;
    let password: String = take::<String>(&__args, "password")?;
    let invite_code = take_opt::<String>(&__args, "invite_code")?;
    let is_register: bool = take::<bool>(&__args, "is_register")?;
      finish(super::account_auth(app, mgr, webview, server_url, username, password, invite_code, is_register).await)
    }
    "account_refresh_profile" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
      finish(super::account_refresh_profile(app, mgr, webview).await)
    }
    "account_list_devices" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
      finish(super::account_list_devices(app, mgr, webview).await)
    }
    "account_revoke_device" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let device_id: String = take::<String>(&__args, "device_id")?;
      finish(super::account_revoke_device(app, mgr, webview, device_id).await)
    }
    "account_logout" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
      finish(super::account_logout(app, mgr, webview).await)
    }
    "get_browser_bridge_status" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
      finish(super::get_browser_bridge_status(mgr, webview).await)
    }
    "update_browser_bridge_config" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let enabled: bool = take::<bool>(&__args, "enabled")?;
    let port: u16 = take::<u16>(&__args, "port")?;
    let max_agent_steps: u8 = take::<u8>(&__args, "max_agent_steps")?;
    let require_approval_for_sensitive: bool = take::<bool>(&__args, "require_approval_for_sensitive")?;
    let regenerate_token = take_opt::<bool>(&__args, "regenerate_token")?;
      finish(super::update_browser_bridge_config(app, mgr, webview, enabled, port, max_agent_steps, require_approval_for_sensitive, regenerate_token).await)
    }
    "open_browser_extension_dir" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
      finish(super::open_browser_extension_dir(mgr, webview).await)
    }
    "get_im_channel_statuses" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
      finish(super::get_im_channel_statuses(mgr, webview).await)
    }
    "save_im_channel" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let channel: ImChannelConfig = take::<ImChannelConfig>(&__args, "channel")?;
      finish(super::save_im_channel(app, mgr, webview, channel).await)
    }
    "delete_im_channel" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let channel_id: String = take::<String>(&__args, "channel_id")?;
      finish(super::delete_im_channel(app, mgr, webview, channel_id).await)
    }
    "start_wechat_ilink_qr_login" => {
    let webview = webview.clone();
    let base_url = take_opt::<String>(&__args, "base_url")?;
      finish(super::start_wechat_ilink_qr_login(webview, base_url).await)
    }
    "poll_wechat_ilink_qr_login" => {
    let webview = webview.clone();
    let base_url = take_opt::<String>(&__args, "base_url")?;
    let qrcode: String = take::<String>(&__args, "qrcode")?;
      finish(super::poll_wechat_ilink_qr_login(webview, base_url, qrcode).await)
    }
    "check_fp_kernel_status" => {
      finish(super::check_fp_kernel_status().await)
    }
    "install_fp_kernel" => {
    let app: tauri::AppHandle = app_handle.clone();
      finish(super::install_fp_kernel(app).await)
    }
    "check_fp_kernel_update" => {
    let webview = webview.clone();
      finish(super::check_fp_kernel_update(webview).await)
    }
    "install_fp_kernel_update" => {
    let app: tauri::AppHandle = app_handle.clone();
    let webview = webview.clone();
    let download_url: String = take::<String>(&__args, "download_url")?;
    let asset_name: String = take::<String>(&__args, "asset_name")?;
    let sha256 = take_opt::<String>(&__args, "sha256")?;
      finish(super::install_fp_kernel_update(app, webview, download_url, asset_name, sha256).await)
    }
    "import_fp_kernel_zip" => {
    let app: tauri::AppHandle = app_handle.clone();
    let webview = webview.clone();
      finish(super::import_fp_kernel_zip(app, webview).await)
    }
    "get_fp_account_state" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let uuid: String = take::<String>(&__args, "uuid")?;
    let auth = take_opt::<bool>(&__args, "auth")?;
      finish(super::get_fp_account_state(mgr, uuid, auth).await)
    }
    "rotate_fp_seed" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let provider_id: String = take::<String>(&__args, "provider_id")?;
    let uuid: String = take::<String>(&__args, "uuid")?;
    let auth_only = take_opt::<bool>(&__args, "auth_only")?;
      finish(super::rotate_fp_seed(app, mgr, provider_id, uuid, auth_only).await)
    }
    "set_fp_detached" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
    let provider_id = take_opt::<String>(&__args, "provider_id")?;
    let detached: bool = take::<bool>(&__args, "detached")?;
    let auth = take_opt::<bool>(&__args, "auth")?;
      finish(super::set_fp_detached(app, mgr, webview, uuid, provider_id, detached, auth).await)
    }
    "set_fp_split_layout" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let mode: u32 = take::<u32>(&__args, "mode")?;
    let view_w: f64 = take::<f64>(&__args, "view_w")?;
    let view_h: f64 = take::<f64>(&__args, "view_h")?;
    let slots: Vec<FpSplitSlotArg> = take::<Vec<FpSplitSlotArg>>(&__args, "slots")?;
    let pinned_uuids = take_opt::<Vec<String>>(&__args, "pinned_uuids")?;
    let single_uuid = take_opt::<String>(&__args, "single_uuid")?;
    let single_x = take_opt::<f64>(&__args, "single_x")?;
    let single_y = take_opt::<f64>(&__args, "single_y")?;
    let single_width = take_opt::<f64>(&__args, "single_width")?;
    let single_height = take_opt::<f64>(&__args, "single_height")?;
      finish(super::set_fp_split_layout(app, mgr, webview, mode, view_w, view_h, slots, pinned_uuids, single_uuid, single_x, single_y, single_width, single_height).await)
    }
    "set_fp_auth_view" => {
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
    let visible: bool = take::<bool>(&__args, "visible")?;
    let x = take_opt::<f64>(&__args, "x")?;
    let y = take_opt::<f64>(&__args, "y")?;
    let width = take_opt::<f64>(&__args, "width")?;
    let height = take_opt::<f64>(&__args, "height")?;
    let view_w = take_opt::<f64>(&__args, "view_w")?;
    let view_h = take_opt::<f64>(&__args, "view_h")?;
      finish(super::set_fp_auth_view(webview, uuid, visible, x, y, width, height, view_w, view_h).await)
    }
    "ensure_fp_account_running" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let provider_id: String = take::<String>(&__args, "provider_id")?;
    let uuid: String = take::<String>(&__args, "uuid")?;
    let single_screen = take_opt::<bool>(&__args, "single_screen")?;
      finish(super::ensure_fp_account_running(app, mgr, webview, provider_id, uuid, single_screen).await)
    }
    "sleep_fp_account" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let uuid: String = take::<String>(&__args, "uuid")?;
    let release_single = take_opt::<bool>(&__args, "release_single")?;
      finish(super::sleep_fp_account(app, mgr, uuid, release_single).await)
    }
    "clear_fp_browser_cache" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
      finish(super::clear_fp_browser_cache(mgr, webview).await)
    }
    _ => Err(format!("未知命令: {cmd}")),
  }
}

async fn dispatch_chunk_7(
  app_handle: tauri::AppHandle,
  webview: tauri::Webview,
  cmd: &str,
  __args: &serde_json::Value,
) -> Result<serde_json::Value, String> {
  let _ = &app_handle;
  let _ = &webview;
  match cmd {
    "scan_old_fp_kernels" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
      finish(super::scan_old_fp_kernels(mgr, webview).await)
    }
    "remove_old_fp_kernels" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
      finish(super::remove_old_fp_kernels(mgr, webview).await)
    }
    "list_fp_kernels" => {
    let webview = webview.clone();
      finish(super::list_fp_kernels(webview).await)
    }
    "switch_fp_kernel" => {
    let webview = webview.clone();
    let path: String = take::<String>(&__args, "path")?;
      finish(super::switch_fp_kernel(webview, path).await)
    }
    "get_fp_window_layout_pref" => {
      finish(super::get_fp_window_layout_pref().await)
    }
    "set_fp_window_layout_pref" => {
    let webview = webview.clone();
    let pref: fp_browser::FpWindowLayoutPref = take::<fp_browser::FpWindowLayoutPref>(&__args, "pref")?;
      finish(super::set_fp_window_layout_pref(webview, pref).await)
    }
    "get_mobile_kernel_config" => {
    let webview = webview.clone();
      finish(super::get_mobile_kernel_config(webview).await)
    }
    "save_mobile_kernel_config" => {
    let webview = webview.clone();
    let config: fp_browser::MobileKernelConfig = take::<fp_browser::MobileKernelConfig>(&__args, "config")?;
      finish(super::save_mobile_kernel_config(webview, config).await)
    }
    "reset_mobile_kernel_config" => {
    let webview = webview.clone();
      finish(super::reset_mobile_kernel_config(webview).await)
    }
    "fetch_moltskin_official_presets" => {
    let webview = webview.clone();
      finish(super::fetch_moltskin_official_presets(webview).await)
    }
    "get_fp_browser_ui_prefs" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
      finish(super::get_fp_browser_ui_prefs(mgr, webview).await)
    }
    "save_fp_browser_ui_prefs" => {
    let webview = webview.clone();
    let overrides: std::collections::BTreeMap<String, serde_json::Value> = take::<std::collections::BTreeMap<String, serde_json::Value>>(&__args, "overrides")?;
      finish(super::save_fp_browser_ui_prefs(webview, overrides).await)
    }
    "extract_fp_browser_ui_template" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let uuid: String = take::<String>(&__args, "uuid")?;
      finish(super::extract_fp_browser_ui_template(mgr, webview, uuid).await)
    }
    "apply_fp_browser_ui_prefs_to_all" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
      finish(super::apply_fp_browser_ui_prefs_to_all(mgr, webview).await)
    }
    "get_account_proxy_latencies" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let force = take_opt::<bool>(&__args, "force")?;
      finish(super::get_account_proxy_latencies(app, mgr, webview, force).await)
    }
    "list_fp_running_uuids" => {
    let webview = webview.clone();
      finish(super::list_fp_running_uuids(webview).await)
    }
    "start_native_file_drag" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let cache_file: String = take::<String>(&__args, "cache_file")?;
    let display_name = take_opt::<String>(&__args, "display_name")?;
      finish(super::start_native_file_drag(mgr, webview, cache_file, display_name).await)
    }
    "cache_media_url_to_cache" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let url: String = take::<String>(&__args, "url")?;
    let suggested_name = take_opt::<String>(&__args, "suggested_name")?;
    let provider_id = take_opt::<String>(&__args, "provider_id")?;
    let account_uuid = take_opt::<String>(&__args, "account_uuid")?;
      finish(super::cache_media_url_to_cache(app, mgr, webview, url, suggested_name, provider_id, account_uuid).await)
    }
    "get_media_cache_overview" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
      finish(super::get_media_cache_overview(mgr, webview).await)
    }
    "list_media_cache_files" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let filter = take_opt::<String>(&__args, "filter")?;
      finish(super::list_media_cache_files(mgr, webview, filter).await)
    }
    "pick_media_cache_directory" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
      finish(super::pick_media_cache_directory(app, mgr, webview).await)
    }
    "set_media_cache_directory" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let new_dir = take_opt::<String>(&__args, "new_dir")?;
      finish(super::set_media_cache_directory(mgr, webview, new_dir).await)
    }
    "update_media_cache_limits" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let max_files: u32 = take::<u32>(&__args, "max_files")?;
    let max_size_mb: u32 = take::<u32>(&__args, "max_size_mb")?;
      finish(super::update_media_cache_limits(mgr, webview, max_files, max_size_mb).await)
    }
    "delete_media_cache_files" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let filenames: Vec<String> = take::<Vec<String>>(&__args, "filenames")?;
      finish(super::delete_media_cache_files(mgr, webview, filenames).await)
    }
    "clear_media_cache_category" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let category: String = take::<String>(&__args, "category")?;
      finish(super::clear_media_cache_category(mgr, webview, category).await)
    }
    "refresh_direct_chat_incremental" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let provider_id: String = take::<String>(&__args, "provider_id")?;
    let uuid: String = take::<String>(&__args, "uuid")?;
    let window_ms: Option<u64> = take_opt::<u64>(&__args, "window_ms")?;
    let force: Option<bool> = take_opt::<bool>(&__args, "force")?;
      finish(super::refresh_direct_chat_incremental(app, mgr, webview, provider_id, uuid, window_ms, force).await)
    }
    "save_protocol_poll_settings" => {
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let enabled: bool = take::<bool>(&__args, "enabled")?;
    let interval_secs: Option<u64> = take_opt::<u64>(&__args, "interval_secs")?;
      finish(super::save_protocol_poll_settings(mgr, enabled, interval_secs).await)
    }
    "refresh_group_chat_incremental" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let webview = webview.clone();
    let group_id: String = take::<String>(&__args, "group_id")?;
    let window_ms: Option<u64> = take_opt::<u64>(&__args, "window_ms")?;
    let force: Option<bool> = take_opt::<bool>(&__args, "force")?;
      finish(super::refresh_group_chat_incremental(app, mgr, webview, group_id, window_ms, force).await)
    }
    "set_onscreen_muse_accounts" => {
    let app: tauri::AppHandle = app_handle.clone();
    let mgr = app_handle.state::<Arc<SessionManager>>();
    let uuids: Option<Vec<String>> = take_opt::<Vec<String>>(&__args, "uuids")?;
      finish(super::set_onscreen_muse_accounts(app, mgr, uuids).await)
    }
    _ => Err(format!("未知命令: {cmd}")),
  }
}

/// V1.1.23（第 5 项）：内置纯协议隔离邮箱命令分片（12 条，与 COMMAND_NAMES 尾部顺序一一对应）。
async fn dispatch_chunk_8(
  app_handle: tauri::AppHandle,
  webview: tauri::Webview,
  cmd: &str,
  __args: &serde_json::Value,
) -> Result<serde_json::Value, String> {
  let _ = (&webview, __args);
  match cmd {
    "mail_list_accounts" => {
      finish(super::mail_list_accounts().await)
    }
    "mail_add_account" => {
      let provider: String = take::<String>(&__args, "provider")?;
      let email: Option<String> = take_opt::<String>(&__args, "email")?;
      let alias: Option<String> = take_opt::<String>(&__args, "alias")?;
      let proxy_url: Option<String> = take_opt::<String>(&__args, "proxy_url")?;
      let auth_kind: Option<String> = take_opt::<String>(&__args, "auth_kind")?;
      let client_id: Option<String> = take_opt::<String>(&__args, "client_id")?;
      let client_secret: Option<String> = take_opt::<String>(&__args, "client_secret")?;
      finish(super::mail_add_account(provider, email, alias, proxy_url, auth_kind, client_id, client_secret).await)
    }
    "mail_add_custom_account" => {
      let email: String = take::<String>(&__args, "email")?;
      let alias: Option<String> = take_opt::<String>(&__args, "alias")?;
      let proxy_url: Option<String> = take_opt::<String>(&__args, "proxy_url")?;
      let imap_host: String = take::<String>(&__args, "imap_host")?;
      let imap_port: Option<u16> = take_opt::<u16>(&__args, "imap_port")?;
      let smtp_host: String = take::<String>(&__args, "smtp_host")?;
      let smtp_port: Option<u16> = take_opt::<u16>(&__args, "smtp_port")?;
      finish(super::mail_add_custom_account(email, alias, proxy_url, imap_host, imap_port, smtp_host, smtp_port).await)
    }
    "mail_connect_app_password" => {
      let id: String = take::<String>(&__args, "id")?;
      let password: String = take::<String>(&__args, "password")?;
      finish(super::mail_connect_app_password(id, password).await)
    }
    "mail_remove_account" => {
      let id: String = take::<String>(&__args, "id")?;
      finish(super::mail_remove_account(id).await)
    }
    "mail_rename_account" => {
      let id: String = take::<String>(&__args, "id")?;
      let alias: String = take::<String>(&__args, "alias")?;
      finish(super::mail_rename_account(id, alias).await)
    }
    "mail_list_messages" => {
      let id: String = take::<String>(&__args, "id")?;
      finish(super::mail_list_messages(id).await)
    }
    "mail_refresh" => {
      let id: String = take::<String>(&__args, "id")?;
      let only_new: Option<bool> = take_opt::<bool>(&__args, "only_new")?;
      finish(super::mail_refresh(id, only_new).await)
    }
    "mail_mark_read" => {
      let id: String = take::<String>(&__args, "id")?;
      let uid: u32 = take::<u32>(&__args, "uid")?;
      finish(super::mail_mark_read(id, uid).await)
    }
    "mail_mark_all_read" => {
      let id: String = take::<String>(&__args, "id")?;
      finish(super::mail_mark_all_read(id).await)
    }
    "mail_send" => {
      let id: String = take::<String>(&__args, "id")?;
      let to: String = take::<String>(&__args, "to")?;
      let subject: Option<String> = take_opt::<String>(&__args, "subject")?;
      let body: String = take::<String>(&__args, "body")?;
      let in_reply_to: Option<String> = take_opt::<String>(&__args, "in_reply_to")?;
      finish(super::mail_send(id, to, subject, body, in_reply_to).await)
    }
    "mail_pull_from_computer" => {
      let app: tauri::AppHandle = app_handle.clone();
      let mgr = app_handle.state::<Arc<SessionManager>>();
      finish(super::mail_pull_from_computer(app, mgr).await)
    }
    _ => Err(format!("未知命令: {cmd}")),
  }
}

/// 9 个分片函数在 COMMAND_NAMES 中的真实起止索引（闭区间，顺序即分片编号）。
/// V1.1.3 修复：此前 dispatch() 用 `i / 29` 推算分片号，而 chunk_0 实际有 41 条
/// （1..=7 号分片各 29 / 29 / 29 / 29 / 29 / 29 / 25 条），导致 92 个命令被路由到
/// 不含该命令的分片函数、全部报「未知命令」。这里按真实区间精确路由，并由单测锁定。
pub const CHUNK_RANGES: &[(usize, usize)] = &[
  (0, 40),    // dispatch_chunk_0 · 41 条（0..=40）
  (41, 69),   // dispatch_chunk_1 · 29 条
  (70, 98),   // dispatch_chunk_2 · 29 条
  (99, 127),  // dispatch_chunk_3 · 29 条
  (128, 156), // dispatch_chunk_4 · 29 条
  (157, 186), // dispatch_chunk_5 · 30 条（含 V1.1.19 sync_from_phone_now）
  (187, 215), // dispatch_chunk_6 · 29 条
  (216, 244), // dispatch_chunk_7 · 29 条
  (245, 256), // dispatch_chunk_8 · 12 条（V1.1.23 纯协议邮箱）
];

/// 命令名 → 分片编号（0..=7）；不在 COMMAND_NAMES 或不在任何区间时返回 None。
#[inline]
fn chunk_of(cmd: &str) -> Option<usize> {
  let i = COMMAND_NAMES.iter().position(|name| *name == cmd)?;
  chunk_of_index(i)
}

/// 索引 → 分片编号（真实区间，绝不能用除法估算）。
#[inline]
fn chunk_of_index(i: usize) -> Option<usize> {
  CHUNK_RANGES
    .iter()
    .position(|&(start, end)| i >= start && i <= end)
}

/// 单源分发核心：宿主注入真实的 AppHandle / Webview（Slint 兼容壳与真实 Tauri iOS 壳共用同一套命令实现）。
pub async fn dispatch_with_host(
  app_handle: tauri::AppHandle,
  webview: tauri::Webview,
  cmd: &str,
  args: &serde_json::Value,
) -> Result<serde_json::Value, String> {
  let owned_args = if args.is_null() {
    serde_json::Value::Object(serde_json::Map::new())
  } else {
    args.clone()
  };
  match chunk_of(cmd) {
    Some(0) => dispatch_chunk_0(app_handle, webview, cmd, &owned_args).await,
    Some(1) => dispatch_chunk_1(app_handle, webview, cmd, &owned_args).await,
    Some(2) => dispatch_chunk_2(app_handle, webview, cmd, &owned_args).await,
    Some(3) => dispatch_chunk_3(app_handle, webview, cmd, &owned_args).await,
    Some(4) => dispatch_chunk_4(app_handle, webview, cmd, &owned_args).await,
    Some(5) => dispatch_chunk_5(app_handle, webview, cmd, &owned_args).await,
    Some(6) => dispatch_chunk_6(app_handle, webview, cmd, &owned_args).await,
    Some(7) => dispatch_chunk_7(app_handle, webview, cmd, &owned_args).await,
    Some(8) => dispatch_chunk_8(app_handle, webview, cmd, &owned_args).await,
    _ => Err(format!("未知命令: {cmd}")),
  }
}

/// Slint 原生桌面壳入口（原签名不变）：内部构造 compat AppHandle / Webview("manager")。
#[cfg(feature = "compat-host")]
pub async fn dispatch(cmd: &str, __args: serde_json::Value) -> Result<serde_json::Value, String> {
  let app_handle: tauri::AppHandle = tauri::AppHandle::new();
  let webview: tauri::Webview = tauri::Webview::new("manager");
  dispatch_with_host(app_handle, webview, cmd, &__args).await
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn command_table_len() {
    assert_eq!(COMMAND_NAMES.len(), COMMAND_COUNT);
  }

  /// 240/240：每个命令都能命中一个分片，且 0..COMMAND_COUNT 无空洞、无重复。
  #[test]
  fn every_command_routes_to_a_chunk() {
    let mut hit = vec![0usize; CHUNK_RANGES.len()];
    let mut seen = vec![false; COMMAND_NAMES.len()];
    for name in COMMAND_NAMES {
      let i = COMMAND_NAMES.iter().position(|n| n == name).expect("name in table");
      assert!(!seen[i], "COMMAND_NAMES 存在重复项: {name}");
      seen[i] = true;
      let c = chunk_of(name).unwrap_or_else(|| panic!("命令未命中任何分片: {name} (index {i})"));
      assert!(c < 8);
      hit[c] += 1;
    }
    assert!(seen.iter().all(|&x| x), "存在未覆盖的索引");
    assert_eq!(hit, vec![41, 29, 29, 29, 29, 30, 29, 29, 12]);
    assert_eq!(hit.iter().sum::<usize>(), COMMAND_COUNT);
  }

  /// 分片边界：每个分片的首尾命令必须路由到自己（回归 i/29 错位）。
  #[test]
  fn chunk_boundaries_route_correctly() {
    let expected: &[(usize, &str, &str)] = &[
      (0, "get_manager_state", "start_xiaodou_qr_login"),
      (1, "poll_xiaodou_qr_login", "export_chat_markdown"),
      (2, "set_protocol_capture_enabled", "upsert_note"),
      (3, "delete_note", "delete_group_messages"),
      (4, "clear_local_deleted_items", "download_and_install_update"),
      (5, "get_community_qr", "self_hosted_sync_list_devices"),
      (6, "self_hosted_sync_revoke_device", "clear_fp_browser_cache"),
      (7, "scan_old_fp_kernels", "set_onscreen_muse_accounts"),
      (8, "mail_list_accounts", "mail_pull_from_computer"),
    ];
    for &(chunk, first, last) in expected {
      assert_eq!(chunk_of(first), Some(chunk), "首条 {first}");
      assert_eq!(chunk_of(last), Some(chunk), "尾条 {last}");
    }
    // 之前被 i/29 打挂的典型命令
    for name in ["send_direct_message", "cache_media_url_to_cache", "pick_local_attachment_files", "get_media_cache_overview", "list_media_cache_files"] {
      assert!(chunk_of(name).is_some(), "{name} 必须有路由");
    }
    assert_eq!(chunk_of("__no_such_command__"), None);
  }
}
