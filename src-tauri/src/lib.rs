#[cfg(desktop)]
mod browser_bridge;
mod desktop_tools;
mod doc_extract;
mod extensions;
mod fp_browser;
mod group_orchestrator;
mod group_transport;
#[cfg(desktop)]
mod im_channel;
#[cfg(desktop)]
mod mcp_bridge;
mod native_drag;
mod note_agent;
mod observability;
mod platform;
mod protocol_client;
mod protocol_cue;
mod protocol_dot;
mod protocol_gemini;
mod protocol_hark;
mod protocol_identity;
mod protocol_muse;
mod protocol_pickle;
mod protocol_xiaodou;
mod providers;
mod proxy_bridge;
mod self_hosted_sync;
mod session_manager;
mod singbox_sidecar;
mod site_adapters;
mod storage;
mod sync_bundle;
mod updater;

use platform::ProxyTestResult;
use session_manager::{
  CachedMediaPayload, ImportSyncBundleResponse, ManagerSnapshot, ScanQrResult, SessionManager,
  APP_TITLE,
};
use site_adapters::SiteAdaptersSnapshot;
use storage::{
  AccountKey, BrowserBridgeStatus, ComputerUseSettings, ExternalAgentKind,
  GroupMemberRole, GroupSharedSkill, GroupWorkflowMode, ImChannelConfig, ImChannelRuntimeStatus,
  ImWechatQrPollResult, ImWechatQrStartResult, LocalMcpStatus, McpServerConfig, McpToolTestResult,
  SubscriptionNode,
};
use sync_bundle::{
  CloudSyncConfigQrResult, CloudSyncPushResult, CloudSyncRequestConfig, CloudSyncTestResult,
  ExportSyncBundleResponse, GoogleDriveAuthResult, LanSyncShareInfo, WebDavPushResult,
  WebDavTestResult,
};
#[cfg(desktop)]
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::{AppHandle, Manager, State};
use updater::{InstallUpdateOutcome, InstallUpdateRequest, UpdateCheckResult};

#[cfg(desktop)]
static QUIT_REQUESTED: AtomicBool = AtomicBool::new(false);

#[cfg(desktop)]
static MANAGER_UI_MOUNTED: AtomicBool = AtomicBool::new(false);

#[cfg(desktop)]
struct TrayItems {
  toggle: tauri::menu::MenuItem<tauri::Wry>,
  quit: tauri::menu::MenuItem<tauri::Wry>,
}

// ---------- v31.1：主窗口默认启动尺寸 + 窗口大小/位置记忆 ----------
/// 窗口逻辑位置与逻辑内尺寸（物理像素 / 当前 scale_factor）。保存于 `<app_data_dir>/window-state.json`。
#[cfg(desktop)]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct MainWindowStateFile {
  x: f64,
  y: f64,
  width: f64,
  height: f64,
}

#[cfg(desktop)]
const MAIN_WINDOW_MIN_W: f64 = 480.0;
#[cfg(desktop)]
const MAIN_WINDOW_MIN_H: f64 = 400.0;

#[cfg(desktop)]
fn main_window_state_path(app_data_dir: &std::path::Path) -> std::path::PathBuf {
  app_data_dir.join("window-state.json")
}

#[cfg(desktop)]
fn read_main_window_state(app_data_dir: &std::path::Path) -> Option<MainWindowStateFile> {
  let raw = std::fs::read_to_string(main_window_state_path(app_data_dir)).ok()?;
  let parsed: MainWindowStateFile = serde_json::from_str(&raw).ok()?;
  if parsed.width >= 200.0
    && parsed.height >= 150.0
    && parsed.x.is_finite()
    && parsed.y.is_finite()
    && parsed.width.is_finite()
    && parsed.height.is_finite()
  {
    Some(parsed)
  } else {
    None
  }
}

#[cfg(desktop)]
fn write_main_window_state(app_data_dir: &std::path::Path, state: &MainWindowStateFile) {
  if let Some(parent) = main_window_state_path(app_data_dir).parent() {
    let _ = std::fs::create_dir_all(parent);
  }
  if let Ok(text) = serde_json::to_string(state) {
    let _ = std::fs::write(main_window_state_path(app_data_dir), text);
  }
}

/// 取主显示器工作区（逻辑像素：x, y, w, h）与 scale_factor；取不到时回退 1280x720 @1.0。
#[cfg(desktop)]
fn primary_work_area_logical<R: tauri::Runtime>(app: &tauri::App<R>) -> (f64, f64, f64, f64, f64) {
  let monitor = app
    .primary_monitor()
    .ok()
    .flatten()
    .or_else(|| app.available_monitors().ok().and_then(|m| m.into_iter().next()));
  if let Some(mon) = monitor {
    let scale = mon.scale_factor().max(0.5);
    let wa = mon.work_area();
    let w = wa.size.width as f64 / scale;
    let h = wa.size.height as f64 / scale;
    if w > 320.0 && h > 240.0 {
      return (
        wa.position.x as f64 / scale,
        wa.position.y as f64 / scale,
        w,
        h,
        scale,
      );
    }
  }
  (0.0, 0.0, 1280.0, 720.0, 1.0)
}

/// v31.1：计算主窗口启动时的逻辑外框位置与逻辑内尺寸。
/// - 无记忆：按当前显示器工作区自适应缩小默认尺寸（尤其高度），居中且绝不顶任务栏；
/// - 有记忆：恢复上次保存的大小/位置，并 clamp 到当前显示器工作区以内（拔掉副屏/换分辨率也不会跑丢）。
#[cfg(desktop)]
fn compute_main_window_geometry<R: tauri::Runtime>(
  app: &tauri::App<R>,
  app_data_dir: &std::path::Path,
) -> ((f64, f64), (f64, f64)) {
  let (wx, wy, ww, wh, _scale) = primary_work_area_logical(app);
  let min_w = MAIN_WINDOW_MIN_W.min(ww - 24.0).max(320.0);
  let min_h = MAIN_WINDOW_MIN_H.min(wh - 24.0).max(240.0);
  let saved = read_main_window_state(app_data_dir);
  let (w, h) = match &saved {
    Some(s) => (s.width.max(min_w).min(ww), s.height.max(min_h).min(wh)),
    None => {
      // 默认：宽度约逻辑 1080（1080p@150% 工作区 1280 时为 1080），高度 = 工作区高 - 100 夹在 520~640
      // （1080p@150% 逻辑工作区高约 680 → 默认高 580，上下留余量不顶任务栏）。
      let w = (ww * 0.86).clamp(min_w, 1080.0_f64.min(ww));
      let h = (wh - 100.0).clamp(min_h, 640.0_f64.min(wh));
      (w, h)
    }
  };
  let w = w.clamp(min_w.min(ww), ww);
  let h = h.clamp(min_h.min(wh), wh);
  let (x, y) = match &saved {
    Some(s) => (
      s.x.clamp(wx, wx + (ww - w).max(0.0)),
      s.y.clamp(wy, wy + (wh - h).max(0.0)),
    ),
    None => (
      wx + ((ww - w) / 2.0).max(0.0),
      wy + ((wh - h) / 2.0).max(0.0),
    ),
  };
  ((x, y), (w, h))
}

/// v31.1：立即保存主窗口当前逻辑位置与内尺寸（最小化/最大化状态不覆盖普通尺寸）。
#[cfg(desktop)]
fn save_main_window_state_now<R: tauri::Runtime>(
  win: &tauri::Window<R>,
  app_data_dir: &std::path::Path,
) {
  if win.is_minimized().unwrap_or(false) || win.is_maximized().unwrap_or(false) {
    return;
  }
  let scale = win.scale_factor().unwrap_or(1.0).max(0.5);
  let (pos, size) = match (win.outer_position(), win.inner_size()) {
    (Ok(p), Ok(s)) => (p, s),
    _ => return,
  };
  let state = MainWindowStateFile {
    x: pos.x as f64 / scale,
    y: pos.y as f64 / scale,
    width: size.width as f64 / scale,
    height: size.height as f64 / scale,
  };
  if state.width < 200.0 || state.height < 150.0 {
    return;
  }
  write_main_window_state(app_data_dir, &state);
}

#[tauri::command]
async fn get_manager_state(mgr: State<'_, Arc<SessionManager>>) -> Result<ManagerSnapshot, String> {
  #[cfg(desktop)]
  MANAGER_UI_MOUNTED.store(true, Ordering::SeqCst);
  if let Some(error) = mgr.storage_error().await {
    return Err(error);
  }
  Ok(mgr.get_snapshot().await)
}

#[tauri::command]
async fn select_provider(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  provider_id: String,
) -> Result<ManagerSnapshot, String> {
  mgr.select_provider(&app, &provider_id).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn add_account(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  provider_id: String,
  alias: String,
  proxy_url: Option<String>,
  timezone: Option<String>,
  raw_cookies: Option<String>,
  proxy_pool_id: Option<String>,
  proxy_pool_node_id: Option<String>,
  proxy_via_relay: Option<bool>,
  launch_lang: Option<String>,
  browser_env: Option<String>,
) -> Result<ManagerSnapshot, String> {
  mgr
    .add_account(
      &app,
      &provider_id,
      &alias,
      proxy_url.as_deref(),
      timezone.as_deref(),
      raw_cookies.as_deref(),
      proxy_pool_id.as_deref(),
      proxy_pool_node_id.as_deref(),
      proxy_via_relay,
      launch_lang.as_deref(),
      browser_env.as_deref(),
    )
    .await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn rename_account(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  provider_id: String,
  uuid: String,
  alias: String,
  proxy_url: Option<String>,
  timezone: Option<String>,
  proxy_pool_id: Option<String>,
  proxy_pool_node_id: Option<String>,
  proxy_via_relay: Option<bool>,
  launch_lang: Option<String>,
) -> Result<ManagerSnapshot, String> {
  mgr
    .update_account_settings(
      &app,
      &provider_id,
      &uuid,
      &alias,
      proxy_url.as_deref(),
      timezone.as_deref(),
      proxy_pool_id.as_deref(),
      proxy_pool_node_id.as_deref(),
      proxy_via_relay,
      launch_lang.as_deref(),
    )
    .await
}

#[tauri::command]
async fn copy_account_cookie(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  provider_id: String,
  uuid: String,
) -> Result<(), String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以复制 Cookie".to_string());
  }
  mgr.copy_account_cookie(&app, &provider_id, &uuid).await
}

#[tauri::command]
async fn import_account_cookies(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  provider_id: String,
  uuid: String,
  raw_cookies: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以导入 Cookie".to_string());
  }
  mgr
    .import_account_cookies(&app, &provider_id, &uuid, &raw_cookies)
    .await
}

#[tauri::command]
async fn start_cue_browser_login(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  uuid: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以发起 Cue 登录".to_string());
  }
  #[cfg(target_os = "ios")]
  {
    let _ = (&app, &uuid);
    return Err(platform::IOS_PROTOCOL_ONLY_MESSAGE.to_string());
  }
  mgr.start_cue_browser_login(&app, &uuid).await
}

#[tauri::command]
async fn import_cue_token_or_cookies(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  uuid: String,
  raw_input: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以导入 Cue 凭据".to_string());
  }
  mgr.import_cue_token_or_cookies(&app, &uuid, &raw_input).await
}

#[tauri::command]
async fn refresh_cue_account_status(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  uuid: String,
) -> Result<ManagerSnapshot, String> {
  mgr.refresh_cue_account_status(&app, &uuid).await
}

#[tauri::command]
async fn sync_cue_agents(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  uuid: String,
) -> Result<ManagerSnapshot, String> {
  mgr.sync_cue_agents(&app, &uuid).await
}

#[tauri::command]
async fn select_cue_agent(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  uuid: String,
  agent_uid: String,
) -> Result<ManagerSnapshot, String> {
  mgr.select_cue_agent(&app, &uuid, &agent_uid).await
}

#[tauri::command]
async fn save_cue_custom_role(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  uuid: String,
  role_id: Option<String>,
  name: String,
  session_uid: Option<String>,
  role_prompt: Option<String>,
) -> Result<ManagerSnapshot, String> {
  mgr
    .save_cue_custom_role(
      &app,
      &uuid,
      role_id.as_deref(),
      &name,
      session_uid.as_deref(),
      role_prompt.as_deref(),
    )
    .await
}

#[tauri::command]
async fn delete_cue_custom_role(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  uuid: String,
  role_id: String,
) -> Result<ManagerSnapshot, String> {
  mgr.delete_cue_custom_role(&app, &uuid, &role_id).await
}

#[tauri::command]
async fn create_cue_remote_agent(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  uuid: String,
  name: String,
  instruction: Option<String>,
) -> Result<ManagerSnapshot, String> {
  mgr
    .create_cue_remote_agent(&app, &uuid, &name, instruction.as_deref())
    .await
}

#[tauri::command]
async fn get_cue_group_members(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  uuid: String,
  group_id: String,
) -> Result<crate::storage::CueGroupMembersView, String> {
  mgr.get_cue_group_members(&app, &uuid, &group_id).await
}

#[tauri::command]
async fn add_cue_group_members(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  uuid: String,
  group_id: String,
  agent_ids: Vec<String>,
) -> Result<ManagerSnapshot, String> {
  mgr.add_cue_group_members(&app, &uuid, &group_id, agent_ids).await
}

#[tauri::command]
async fn remove_cue_group_member(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  uuid: String,
  group_id: String,
  agent_id: String,
) -> Result<ManagerSnapshot, String> {
  mgr
    .remove_cue_group_member_cmd(&app, &uuid, &group_id, &agent_id)
    .await
}

#[tauri::command]
async fn rename_cue_agent_group(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  uuid: String,
  group_id: String,
  name: String,
) -> Result<ManagerSnapshot, String> {
  mgr.rename_cue_agent_group(&app, &uuid, &group_id, &name).await
}

#[tauri::command]
async fn logout_cue_account(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  uuid: String,
) -> Result<ManagerSnapshot, String> {
  mgr.logout_cue_account(&app, &uuid).await
}

#[tauri::command]
async fn start_xiaodou_qr_login(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  uuid: String,
) -> Result<session_manager::XiaodouQrStartResult, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以发起小豆扫码登录".to_string());
  }
  mgr.start_xiaodou_qr_login(&uuid).await
}

#[tauri::command]
async fn poll_xiaodou_qr_login(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  uuid: String,
  token: String,
) -> Result<session_manager::XiaodouQrPollResult, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以轮询小豆扫码状态".to_string());
  }
  mgr.poll_xiaodou_qr_login(&app, &uuid, &token).await
}

#[tauri::command]
async fn logout_xiaodou_account(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  uuid: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以退出小豆账号".to_string());
  }
  mgr.logout_xiaodou_account(&app, &uuid).await
}

#[tauri::command]
async fn start_dot_browser_login(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  uuid: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以发起 ChatGPT Dot 授权登录".to_string());
  }
  #[cfg(target_os = "ios")]
  {
    let _ = (&app, &uuid);
    return Err(platform::IOS_PROTOCOL_ONLY_MESSAGE.to_string());
  }
  mgr.start_dot_browser_login(&app, &uuid).await
}

#[tauri::command]
async fn cancel_dot_browser_login(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  uuid: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以取消 ChatGPT Dot 登录等待".to_string());
  }
  mgr.cancel_dot_browser_login(&app, &uuid).await
}

#[tauri::command]
async fn complete_dot_oauth_callback(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  uuid: String,
  input: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以导入 ChatGPT Dot 授权凭据".to_string());
  }
  mgr.complete_dot_oauth_callback(&app, &uuid, &input).await
}

#[tauri::command]
async fn logout_dot_account(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  uuid: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以退出 ChatGPT Dot 账号".to_string());
  }
  mgr.logout_dot_account(&app, &uuid).await
}

#[tauri::command]
async fn start_gemini_browser_login(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  uuid: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以发起 Gemini 外部浏览器登录".to_string());
  }
  #[cfg(target_os = "ios")]
  {
    let _ = (&app, &uuid);
    return Err(platform::IOS_PROTOCOL_ONLY_MESSAGE.to_string());
  }
  mgr.start_gemini_browser_login(&app, &uuid).await
}

#[tauri::command]
async fn cancel_gemini_browser_login(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  uuid: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以取消 Gemini 登录等待".to_string());
  }
  mgr.cancel_gemini_browser_login(&app, &uuid).await
}

/// v35.3：「我已登录，同步 Cookie / 切协议」——不重开 / 不重启独立浏览器窗口，
/// 后台只读读取该账号 Moltskin 资料目录里的最新 Cookie 并立即做登录态探测；
/// 已登录成功则自动切入协议界面，未登录则返回清晰内联提示。
#[tauri::command]
async fn sync_login_cookies_and_probe(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  provider_id: String,
  uuid: String,
) -> Result<session_manager::LoginCookieSyncResult, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以同步登录 Cookie".to_string());
  }
  mgr.sync_login_cookies_and_probe(&app, &provider_id, &uuid).await
}

#[tauri::command]
async fn send_xiaodou_sms_code(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  uuid: String,
  mobile: String,
) -> Result<session_manager::XiaodouSmsSendResponse, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以发送小豆短信验证码".to_string());
  }
  mgr.send_xiaodou_sms_code(&uuid, &mobile).await
}

#[tauri::command]
async fn login_xiaodou_sms_code(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  uuid: String,
  mobile: String,
  code: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以登录小豆账号".to_string());
  }
  mgr.login_xiaodou_sms_code(&app, &uuid, &mobile, &code).await
}

#[tauri::command]
async fn open_xiaodou_sso_login(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  uuid: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以打开小豆认证窗口".to_string());
  }
  #[cfg(target_os = "ios")]
  {
    let _ = (&app, &uuid);
    return Err(platform::IOS_PROTOCOL_ONLY_MESSAGE.to_string());
  }
  mgr.open_xiaodou_sso_login(&app, &uuid).await
}

#[tauri::command]
async fn check_xiaodou_login_status(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  uuid: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以同步小豆登录态".to_string());
  }
  mgr.check_xiaodou_login_status(&app, &uuid).await
}

#[tauri::command]
async fn cancel_cue_browser_waiting(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  uuid: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以取消浏览器等待".to_string());
  }
  mgr.cancel_cue_browser_waiting(&app, &uuid).await
}

#[tauri::command]
async fn reopen_hark_browser_login(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  uuid: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以拉起 Hark 登录".to_string());
  }
  #[cfg(target_os = "ios")]
  {
    let _ = (&app, &uuid);
    return Err(platform::IOS_PROTOCOL_ONLY_MESSAGE.to_string());
  }
  mgr.reopen_hark_browser_login(&app, &uuid).await
}

#[tauri::command]
async fn cancel_hark_browser_waiting(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  uuid: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以取消浏览器等待".to_string());
  }
  mgr.cancel_hark_browser_waiting(&app, &uuid).await
}

#[tauri::command]
async fn send_cue_direct_message(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  uuid: String,
  content: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以发送 Cue 单聊消息".to_string());
  }
  mgr.send_cue_direct_message(&app, &uuid, &content).await
}

#[tauri::command]
async fn clear_cue_direct_chat(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  uuid: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以开启 Cue 新对话".to_string());
  }
  mgr.clear_cue_direct_chat(&app, &uuid).await
}

#[tauri::command]
async fn set_account_lightweight_chat(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  provider_id: String,
  uuid: String,
  enabled: bool,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以切换轻量单聊模式".to_string());
  }
  mgr
    .set_account_lightweight_chat(&app, &provider_id, &uuid, enabled)
    .await
}

#[tauri::command]
async fn prewarm_account(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  provider_id: String,
  uuid: String,
) -> Result<(), String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以预热账号".to_string());
  }
  mgr.prewarm_account(&app, &provider_id, &uuid).await
}

#[tauri::command]
async fn batch_set_lightweight_chat(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  enabled: bool,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以批量切换轻量模式".to_string());
  }
  mgr.batch_set_lightweight_chat(&app, enabled).await
}

/// v27（问题 #5）：优化后台 Chromium——保留主屏活跃账号，其余已登录 Hark/Muse 优先转协议，
/// 并结束所有非活跃账号的后台 chrome.exe 与 WebView2（返回汇总后的快照）。
/// v31（需求 4）：新增可选 `provider_id`：`None` = 全部分类（原行为）；`Some(pid)` = 仅该分类。
/// v31.1：新增可选 `provider_ids`（自定义分类列表，优先于单个 `provider_id`）：一次处理列表内多个分类；
/// 非 Hark/Muse 分类没有内置协议引擎，只安全关闭其非主屏后台内核并计数。
#[tauri::command]
async fn optimize_background_chromium(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  provider_id: Option<String>,
  provider_ids: Option<Vec<String>>,
) -> Result<session_manager::OptimizeBackgroundResult, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以优化后台 Chromium".to_string());
  }
  mgr
    .optimize_background_chromium(&app, provider_id.as_deref(), provider_ids.as_deref())
    .await
}

#[tauri::command]
async fn send_direct_message(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  provider_id: String,
  uuid: String,
  content: String,
  attachments: Option<Vec<crate::protocol_client::DirectUploadAttachment>>,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以发送单聊消息".to_string());
  }
  mgr
    .send_direct_message(&app, &provider_id, &uuid, &content, attachments)
    .await
}

#[tauri::command]
async fn resolve_direct_approval(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  provider_id: String,
  uuid: String,
  msg_id: String,
  decision: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以处理单聊授权".to_string());
  }
  mgr
    .resolve_direct_approval(&app, &provider_id, &uuid, &msg_id, &decision)
    .await
}

#[tauri::command]
async fn clear_direct_chat(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  provider_id: String,
  uuid: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以开启新对话".to_string());
  }
  mgr.clear_direct_chat(&app, &provider_id, &uuid).await
}

#[tauri::command]
async fn delete_direct_messages(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  provider_id: String,
  uuid: String,
  message_ids: Vec<String>,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以删除单聊消息".to_string());
  }
  mgr
    .delete_direct_messages(&app, &provider_id, &uuid, message_ids)
    .await
}

#[tauri::command]
async fn cancel_direct_message(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  provider_id: String,
  uuid: String,
  msg_id: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以停止单聊回复".to_string());
  }
  mgr
    .cancel_direct_message(&app, &provider_id, &uuid, &msg_id)
    .await
}

#[tauri::command]
async fn retry_direct_message(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  provider_id: String,
  uuid: String,
  msg_id: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以重试单聊回复".to_string());
  }
  mgr
    .retry_direct_message(&app, &provider_id, &uuid, &msg_id)
    .await
}

#[tauri::command]
async fn export_chat_markdown(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  filename: String,
  content: String,
) -> Result<session_manager::ExportChatMarkdownResponse, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以导出对话记录".to_string());
  }
  mgr.export_chat_markdown(&app, &filename, &content).await
}

#[tauri::command]
async fn set_protocol_capture_enabled(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  enabled: bool,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以切换协议抓包诊断".to_string());
  }
  mgr.set_protocol_capture_enabled(&app, enabled).await
}

#[tauri::command]
async fn export_protocol_capture(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
) -> Result<session_manager::ExportProtocolCaptureResponse, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以导出协议抓包日志".to_string());
  }
  mgr.export_protocol_capture(&app).await
}

#[tauri::command]
async fn remove_account(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  provider_id: String,
  uuid: String,
) -> Result<ManagerSnapshot, String> {
  mgr.remove_account(&app, &provider_id, &uuid).await
}

#[tauri::command]
async fn reorder_accounts(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  provider_id: String,
  ordered_uuids: Vec<String>,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以调整账号顺序".to_string());
  }
  mgr.reorder_accounts(&provider_id, ordered_uuids).await
}

#[tauri::command]
async fn reorder_providers(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  ordered_provider_ids: Vec<String>,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以调整服务顺序".to_string());
  }
  mgr.reorder_providers(ordered_provider_ids).await
}

#[tauri::command]
async fn reorder_group_chats(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  ordered_group_ids: Vec<String>,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以调整群聊顺序".to_string());
  }
  mgr.reorder_group_chats(ordered_group_ids).await
}

#[tauri::command]
async fn reveal_downloaded_file(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  download_id: u64,
) -> Result<(), String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以打开下载文件夹".to_string());
  }
  mgr.reveal_downloaded_file(download_id).await
}

#[tauri::command]
async fn pick_download_directory(
  app: AppHandle,
  webview: tauri::Webview,
  current_directory: Option<std::path::PathBuf>,
) -> Result<Option<String>, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以选择下载目录".to_string());
  }
  #[cfg(desktop)]
  {
    use tauri_plugin_dialog::DialogExt;

    let mut dialog = app.dialog().file().set_parent(&webview.window());
    if let Some(directory) = current_directory
      .filter(|path| path.is_absolute() && path.is_dir())
      .or_else(|| app.path().download_dir().ok())
    {
      dialog = dialog.set_directory(directory);
    }
    let (sender, receiver) = tokio::sync::oneshot::channel();
    dialog.pick_folder(move |path| {
      let _ = sender.send(path);
    });
    receiver
      .await
      .map_err(|_| "无法打开目录选择器".to_string())?
      .map(|path| {
        path.into_path()
          .map_err(|err| err.to_string())?
          .into_os_string()
          .into_string()
          .map_err(|_| "下载目录路径包含不支持的字符".to_string())
      })
      .transpose()
  }
  #[cfg(not(desktop))]
  {
    let _ = (app, current_directory);
    Err("当前平台不支持选择下载目录".to_string())
  }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct PickedLocalAttachment {
  name: String,
  mime_type: String,
  size: u64,
  is_binary: bool,
  #[serde(skip_serializing_if = "Option::is_none")]
  text_content: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  data_base64: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  preview_data_url: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  local_path: Option<String>,
}

#[cfg(desktop)]
fn infer_picked_mime(path: &std::path::Path) -> &'static str {
  let ext = path
    .extension()
    .and_then(|s| s.to_str())
    .map(|s| s.to_ascii_lowercase())
    .unwrap_or_default();
  match ext.as_str() {
    "png" => "image/png",
    "jpg" | "jpeg" => "image/jpeg",
    "webp" => "image/webp",
    "gif" => "image/gif",
    "bmp" => "image/bmp",
    "svg" => "image/svg+xml",
    "avif" => "image/avif",
    "heic" => "image/heic",
    "heif" => "image/heif",
    "ico" => "image/x-icon",
    "mp4" | "m4v" => "video/mp4",
    "webm" => "video/webm",
    "mov" => "video/quicktime",
    "mkv" => "video/x-matroska",
    "avi" => "video/x-msvideo",
    "mp3" => "audio/mpeg",
    "wav" => "audio/wav",
    "ogg" | "opus" => "audio/ogg",
    "m4a" => "audio/mp4",
    "flac" => "audio/flac",
    "aac" => "audio/aac",
    "pdf" => "application/pdf",
    "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    "doc" => "application/msword",
    "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    "xls" => "application/vnd.ms-excel",
    "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    "ppt" => "application/vnd.ms-powerpoint",
    "zip" => "application/zip",
    "7z" => "application/x-7z-compressed",
    "tar" => "application/x-tar",
    "gz" | "tgz" => "application/gzip",
    "json" => "application/json",
    "md" | "markdown" => "text/markdown",
    "csv" => "text/csv",
    "xml" => "application/xml",
    "html" | "htm" => "text/html",
    "txt" | "log" | "py" | "rs" | "ts" | "tsx" | "js" | "jsx" | "css" | "sql" | "sh"
    | "yaml" | "yml" | "toml" | "ini" => "text/plain",
    _ => "application/octet-stream",
  }
}

#[cfg(desktop)]
fn is_heic_mime_or_name(mime: &str, name: &str) -> bool {
  let m = mime.trim().to_ascii_lowercase();
  if m == "image/heic" || m == "image/heif" || m == "image/heic-sequence" || m == "image/heif-sequence" {
    return true;
  }
  let lower = name.trim().to_ascii_lowercase();
  lower.ends_with(".heic") || lower.ends_with(".heif")
}

#[cfg(desktop)]
fn run_cmd_with_timeout(cmd: &mut std::process::Command, timeout: std::time::Duration) -> bool {
  let Ok(mut child) = cmd
    .stdout(std::process::Stdio::null())
    .stderr(std::process::Stdio::null())
    .spawn()
  else {
    return false;
  };
  let deadline = std::time::Instant::now() + timeout;
  loop {
    match child.try_wait() {
      Ok(Some(status)) => return status.success(),
      Ok(None) => {
        if std::time::Instant::now() >= deadline {
          let _ = child.kill();
          let _ = child.wait();
          return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
      }
      Err(_) => {
        let _ = child.kill();
        let _ = child.wait();
        return false;
      }
    }
  }
}

#[cfg(desktop)]
fn convert_heic_bytes_to_jpeg(bytes: &[u8]) -> Option<Vec<u8>> {
  let tmp_dir = std::env::temp_dir();
  let token = uuid::Uuid::new_v4().simple().to_string();
  let in_path = tmp_dir.join(format!("maam-heic-{token}.heic"));
  let out_path = tmp_dir.join(format!("maam-heic-{token}.jpg"));
  if std::fs::write(&in_path, bytes).is_err() {
    return None;
  }

  let cmd_timeout = std::time::Duration::from_secs(15);
  #[allow(unused_assignments)]
  let mut converted = false;
  #[cfg(target_os = "macos")]
  {
    let mut cmd = std::process::Command::new("/usr/bin/sips");
    cmd
      .args(["-s", "format", "jpeg", "-s", "formatOptions", "90"])
      .arg(&in_path)
      .arg("--out")
      .arg(&out_path);
    converted = run_cmd_with_timeout(&mut cmd, cmd_timeout);
  }
  #[cfg(windows)]
  {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut cmd = std::process::Command::new("ffmpeg");
    cmd
      .args(["-y", "-i"])
      .arg(&in_path)
      .args(["-frames:v", "1", "-q:v", "2"])
      .arg(&out_path)
      .creation_flags(CREATE_NO_WINDOW);
    converted = run_cmd_with_timeout(&mut cmd, cmd_timeout);
    if !converted {
      let ps = r#"
$ErrorActionPreference='Stop'
$src = $env:MAAM_HEIC_SRC
$dst = $env:MAAM_HEIC_DST
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$asTaskGeneric = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]
$asTaskAction = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncAction' })[0]
function Await($op,$t){ $m=$asTaskGeneric.MakeGenericMethod($t); $task=$m.Invoke($null,@($op)); $task.Wait(); $task.Result }
function AwaitAction($op){ $task=$asTaskAction.Invoke($null,@($op)); $task.Wait() }
[Windows.Storage.StorageFile,Windows.Storage,ContentType=WindowsRuntime] | Out-Null
[Windows.Graphics.Imaging.BitmapDecoder,Windows.Graphics.Imaging,ContentType=WindowsRuntime] | Out-Null
[Windows.Graphics.Imaging.BitmapEncoder,Windows.Graphics.Imaging,ContentType=WindowsRuntime] | Out-Null
$inFile = Await ([Windows.Storage.StorageFile]::GetFileFromPathAsync($src)) ([Windows.Storage.StorageFile])
$inStream = Await ($inFile.OpenAsync([Windows.Storage.FileAccessMode]::Read)) ([Windows.Storage.Streams.IRandomAccessStream])
$decoder = Await ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($inStream)) ([Windows.Graphics.Imaging.BitmapDecoder])
$bmp = Await ($decoder.GetSoftwareBitmapAsync()) ([Windows.Graphics.Imaging.SoftwareBitmap])
$outDir = Split-Path -Parent $dst
$outName = Split-Path -Leaf $dst
$folder = Await ([Windows.Storage.StorageFolder]::GetFolderFromPathAsync($outDir)) ([Windows.Storage.StorageFolder])
$outFile = Await ($folder.CreateFileAsync($outName, [Windows.Storage.CreationCollisionOption]::ReplaceExisting)) ([Windows.Storage.StorageFile])
$outStream = Await ($outFile.OpenAsync([Windows.Storage.FileAccessMode]::ReadWrite)) ([Windows.Storage.Streams.IRandomAccessStream])
$encoder = Await ([Windows.Graphics.Imaging.BitmapEncoder]::CreateAsync([Windows.Graphics.Imaging.BitmapEncoder]::JpegEncoderId, $outStream)) ([Windows.Graphics.Imaging.BitmapEncoder])
$encoder.SetSoftwareBitmap($bmp)
AwaitAction ($encoder.FlushAsync())
$inStream.Dispose(); $outStream.Dispose()
"#;
      let mut ps_cmd = std::process::Command::new("powershell");
      ps_cmd
        .args(["-NoProfile", "-NonInteractive", "-Command", ps])
        .env("MAAM_HEIC_SRC", &in_path)
        .env("MAAM_HEIC_DST", &out_path)
        .creation_flags(CREATE_NO_WINDOW);
      converted = run_cmd_with_timeout(&mut ps_cmd, cmd_timeout);
    }
  }
  #[cfg(all(not(target_os = "macos"), not(windows)))]
  {
    let mut cmd = std::process::Command::new("heif-convert");
    cmd.arg(&in_path).arg(&out_path);
    converted = run_cmd_with_timeout(&mut cmd, cmd_timeout);
    if !converted {
      let mut ff_cmd = std::process::Command::new("ffmpeg");
      ff_cmd
        .args(["-y", "-i"])
        .arg(&in_path)
        .args(["-frames:v", "1", "-q:v", "2"])
        .arg(&out_path);
      converted = run_cmd_with_timeout(&mut ff_cmd, cmd_timeout);
    }
  }

  let out_bytes = if converted {
    std::fs::read(&out_path).ok().filter(|b| !b.is_empty())
  } else {
    None
  };
  let _ = std::fs::remove_file(&in_path);
  let _ = std::fs::remove_file(&out_path);
  out_bytes
}

#[cfg(desktop)]
fn replace_ext_with_jpg(name: &str) -> String {
  match name.rfind('.') {
    Some(idx) if idx > 0 => format!("{}.jpg", &name[..idx]),
    _ => format!("{name}.jpg"),
  }
}

#[cfg(desktop)]
fn can_preview_image_mime(mime: &str) -> bool {
  let m = mime.to_ascii_lowercase();
  if m == "image/heic"
    || m == "image/heif"
    || m == "image/heic-sequence"
    || m == "image/heif-sequence"
  {
    return cfg!(target_os = "macos");
  }
  m.starts_with("image/")
}

#[tauri::command]
async fn read_clipboard_image(
  webview: tauri::Webview,
) -> Result<Option<PickedLocalAttachment>, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以读取剪贴板图片".to_string());
  }
  #[cfg(desktop)]
  {
    use base64::Engine as _;
    let res = tokio::task::spawn_blocking(|| -> Result<Option<PickedLocalAttachment>, String> {
      let mut cb = match arboard::Clipboard::new() {
        Ok(c) => c,
        Err(_) => return Ok(None),
      };
      let img = match cb.get_image() {
        Ok(i) => i,
        Err(_) => return Ok(None),
      };
      if img.width == 0 || img.height == 0 || img.bytes.is_empty() {
        return Ok(None);
      }
      let rgba = image::RgbaImage::from_raw(
        img.width as u32,
        img.height as u32,
        img.bytes.into_owned(),
      )
      .ok_or_else(|| "剪贴板图片像素数据无效".to_string())?;
      let mut png_bytes = Vec::new();
      let mut cursor = std::io::Cursor::new(&mut png_bytes);
      image::DynamicImage::ImageRgba8(rgba)
        .write_to(&mut cursor, image::ImageFormat::Png)
        .map_err(|e| format!("编码剪贴板图片失败: {e}"))?;
      if png_bytes.is_empty() || png_bytes.len() > 50 * 1024 * 1024 {
        return Ok(None);
      }
      let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
      let name = format!("screenshot-{ts}.png");
      let size = png_bytes.len() as u64;
      let b64 = base64::engine::general_purpose::STANDARD.encode(&png_bytes);
      let preview_data_url = if png_bytes.len() <= 12 * 1024 * 1024 {
        Some(format!("data:image/png;base64,{b64}"))
      } else {
        None
      };
      Ok(Some(PickedLocalAttachment {
        name,
        mime_type: "image/png".to_string(),
        size,
        is_binary: true,
        text_content: None,
        data_base64: Some(b64),
        preview_data_url,
        local_path: None,
      }))
    })
    .await
    .map_err(|e| format!("读取剪贴板图片失败: {e}"))??;
    Ok(res)
  }
  #[cfg(not(desktop))]
  {
    Ok(None)
  }
}

#[tauri::command]
async fn convert_heic_to_jpeg(
  webview: tauri::Webview,
  name: String,
  data_base64: String,
) -> Result<Option<PickedLocalAttachment>, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以转换图片".to_string());
  }
  #[cfg(desktop)]
  {
    use base64::Engine as _;
    let raw = base64::engine::general_purpose::STANDARD
      .decode(data_base64.trim())
      .map_err(|e| format!("解码 HEIC 数据失败: {e}"))?;
    if raw.is_empty() || raw.len() > 50 * 1024 * 1024 {
      return Ok(None);
    }
    let converted = tokio::task::spawn_blocking(move || convert_heic_bytes_to_jpeg(&raw))
      .await
      .map_err(|e| format!("转换 HEIC 失败: {e}"))?;
    let Some(jpg_bytes) = converted else {
      return Ok(None);
    };
    let size = jpg_bytes.len() as u64;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&jpg_bytes);
    let preview_data_url = if jpg_bytes.len() <= 12 * 1024 * 1024 {
      Some(format!("data:image/jpeg;base64,{b64}"))
    } else {
      None
    };
    Ok(Some(PickedLocalAttachment {
      name: replace_ext_with_jpg(&name),
      mime_type: "image/jpeg".to_string(),
      size,
      is_binary: true,
      text_content: None,
      data_base64: Some(b64),
      preview_data_url,
      local_path: None,
    }))
  }
  #[cfg(not(desktop))]
  {
    let _ = (name, data_base64);
    Ok(None)
  }
}

#[tauri::command]
async fn pick_local_attachment_files(
  app: AppHandle,
  webview: tauri::Webview,
  max_count: Option<usize>,
) -> Result<Vec<PickedLocalAttachment>, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以选择附件".to_string());
  }
  #[cfg(desktop)]
  {
    use base64::Engine as _;
    use tauri_plugin_dialog::DialogExt;

    let cap = max_count.unwrap_or(6).clamp(1, 6);
    let (sender, receiver) = tokio::sync::oneshot::channel();
    app
      .dialog()
      .file()
      .set_parent(&webview.window())
      .pick_files(move |paths| {
        let _ = sender.send(paths);
      });
    let picked = receiver
      .await
      .map_err(|_| "无法打开文件选择器".to_string())?;
    let Some(file_paths) = picked else {
      return Ok(Vec::new());
    };
    const INLINE_UPLOAD_LIMIT: u64 = 50 * 1024 * 1024;
    let paths: Vec<std::path::PathBuf> = file_paths
      .into_iter()
      .take(cap)
      .filter_map(|fp| fp.into_path().ok())
      .collect();
    let out = tokio::task::spawn_blocking(move || {
      let mut out = Vec::new();
      for path in paths {
        let Ok(meta) = std::fs::metadata(&path) else {
          continue;
        };
        if !meta.is_file() {
          continue;
        }
        let size = meta.len();
        let name = path
          .file_name()
          .map(|s| s.to_string_lossy().to_string())
          .filter(|s| !s.is_empty())
          .unwrap_or_else(|| "file.bin".to_string());
        let abs_str = path.to_string_lossy().to_string();
        let mime = infer_picked_mime(&path).to_string();
        let is_img = mime.starts_with("image/");
        let is_media = is_img || mime.starts_with("video/") || mime.starts_with("audio/");

        if size > INLINE_UPLOAD_LIMIT {
          out.push(PickedLocalAttachment {
            name,
            mime_type: mime,
            size,
            is_binary: true,
            text_content: None,
            data_base64: None,
            preview_data_url: None,
            local_path: Some(abs_str),
          });
          continue;
        }

        let Ok(mut bytes) = std::fs::read(&path) else {
          continue;
        };
        let mut name = name;
        let mut mime = mime;
        let mut size = size;
        let mut local_path = Some(abs_str);
        if is_heic_mime_or_name(&mime, &name) {
          if let Some(jpg) = convert_heic_bytes_to_jpeg(&bytes) {
            name = replace_ext_with_jpg(&name);
            mime = "image/jpeg".to_string();
            size = jpg.len() as u64;
            bytes = jpg;
            local_path = None;
          }
        }
        if !is_media && bytes.len() <= 60 * 1024 && !bytes.contains(&0) {
          if let Ok(text) = std::str::from_utf8(&bytes) {
            out.push(PickedLocalAttachment {
              name,
              mime_type: mime,
              size,
              is_binary: false,
              text_content: Some(text.to_string()),
              data_base64: None,
              preview_data_url: None,
              local_path,
            });
            continue;
          }
        }
        let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
        let preview_data_url = if can_preview_image_mime(&mime) && bytes.len() <= 12 * 1024 * 1024 {
          Some(format!("data:{mime};base64,{b64}"))
        } else {
          None
        };
        out.push(PickedLocalAttachment {
          name,
          mime_type: mime,
          size,
          is_binary: true,
          text_content: None,
          data_base64: Some(b64),
          preview_data_url,
          local_path,
        });
      }
      out
    })
    .await
    .map_err(|e| format!("读取附件失败: {e}"))?;
    Ok(out)
  }
  #[cfg(not(desktop))]
  {
    let _ = (app, max_count);
    Err("移动端请使用系统文件选择器".to_string())
  }
}

#[tauri::command]
async fn switch_account(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  provider_id: String,
  uuid: String,
) -> Result<ManagerSnapshot, String> {
  mgr.switch_account(&app, &provider_id, &uuid).await
}

#[tauri::command]
async fn set_modal_active(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  active: bool,
) -> Result<Option<ManagerSnapshot>, String> {
  mgr.set_modal_active(&app, active).await
}

#[tauri::command]
async fn set_ui_zoom(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  zoom_percent: u16,
  persist: Option<bool>,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以修改缩放比例".to_string());
  }
  mgr
    .set_ui_zoom(&app, zoom_percent, persist.unwrap_or(true))
    .await
}

#[tauri::command]
async fn set_desktop_drawer_open(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  open: bool,
) -> Result<(), String> {
  mgr.set_desktop_drawer_open(&app, open).await
}

#[tauri::command]
async fn set_desktop_left_pane_width(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  width: f64,
  top_offset: Option<f64>,
  right_inset: Option<f64>,
  bottom_inset: Option<f64>,
  viewport_width: Option<f64>,
  viewport_height: Option<f64>,
  measured_viewport: Option<bool>,
) -> Result<(), String> {
  mgr
    .set_desktop_left_pane_width(
      &app,
      width,
      top_offset,
      right_inset,
      bottom_inset,
      viewport_width,
      viewport_height,
      measured_viewport,
    )
    .await
}

#[tauri::command]
async fn set_app_theme(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  mode: String,
  effective_dark: bool,
) -> Result<(), String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以切换应用主题".to_string());
  }
  mgr.set_app_theme(&app, &mode, effective_dark).await
}

#[tauri::command]
async fn set_app_language(
  app: AppHandle,
  webview: tauri::Webview,
  language: String,
) -> Result<(), String> {
  if webview.label() != "manager" {
    return Err("Only the account manager can change the app language".to_string());
  }
  let english = match language.as_str() {
    "en" => true,
    "zh-CN" => false,
    _ => return Err("Unsupported app language".to_string()),
  };
  app.state::<Arc<SessionManager>>().set_ui_language(english);

  #[cfg(desktop)]
  {
    let (toggle, quit, tooltip) = if english {
      ("Show / Hide Window", "Quit Alan", "Alan · AI Account Manager")
    } else {
      ("显示 / 隐藏窗口", "退出 Alan", "Alan · AI 助手账号切换器")
    };
    let items = app.state::<TrayItems>();
    items.toggle.set_text(toggle).map_err(|err| err.to_string())?;
    items.quit.set_text(quit).map_err(|err| err.to_string())?;
    if let Some(tray) = app.tray_by_id("main-tray") {
      tray.set_tooltip(Some(tooltip)).map_err(|err| err.to_string())?;
    }
  }

  #[cfg(mobile)]
  platform::mobile::set_ui_language(&app, english).await?;

  Ok(())
}

#[tauri::command]
async fn open_official_site(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  provider_id: String,
) -> Result<ManagerSnapshot, String> {
  #[cfg(target_os = "ios")]
  {
    let _ = (&app, &provider_id);
    return Err(platform::IOS_PROTOCOL_ONLY_MESSAGE.to_string());
  }
  mgr.open_official_site(&app, &provider_id).await
}

#[tauri::command]
async fn resolve_uuid_conflict(
  mgr: State<'_, Arc<SessionManager>>,
  keep_provider_id: String,
  uuid: String,
) -> Result<ManagerSnapshot, String> {
  mgr.resolve_uuid_conflict(&keep_provider_id, &uuid).await
}

#[tauri::command]
async fn dismiss_notice(mgr: State<'_, Arc<SessionManager>>) -> Result<ManagerSnapshot, String> {
  Ok(mgr.dismiss_notice().await)
}

#[tauri::command]
async fn trigger_quota_sync(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
) -> Result<ManagerSnapshot, String> {
  mgr.trigger_silent_sync(&app, true).await;
  Ok(mgr.get_snapshot().await)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn test_account_proxy(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  provider_id: String,
  proxy_url: String,
  account_uuid: Option<String>,
  proxy_pool_id: Option<String>,
  proxy_pool_node_id: Option<String>,
  proxy_via_relay: Option<bool>,
) -> Result<ProxyTestResult, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以测试代理连接".to_string());
  }
  mgr
    .test_account_proxy(
      &app,
      &provider_id,
      &proxy_url,
      account_uuid.as_deref(),
      proxy_pool_id.as_deref(),
      proxy_pool_node_id.as_deref(),
      proxy_via_relay,
    )
    .await
}

#[tauri::command]
async fn update_relay_proxy_settings(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  enabled: bool,
  pool_id: Option<String>,
  node_id: Option<String>,
  manual_url: Option<String>,
  bypass_tun: Option<bool>,
  enable_ipv6: Option<bool>,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以配置全局前置线路代理".to_string());
  }
  mgr
    .update_relay_proxy_settings(
      &app,
      enabled,
      pool_id.as_deref(),
      node_id.as_deref(),
      manual_url.as_deref(),
      bypass_tun,
      enable_ipv6,
    )
    .await
}

#[tauri::command]
async fn fetch_subscription_nodes(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  source: String,
) -> Result<Vec<SubscriptionNode>, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以拉取订阅节点".to_string());
  }
  mgr.fetch_subscription_nodes(&source).await
}

/// v25.1：从本地 .yaml / .yml / .txt / .json 文件导入代理池节点（仅 manager webview 可调用）。
/// 弹出系统文件选择器，限制文件不超过 10 MB，剥离 UTF-8 BOM 后复用 parse_subscription_content 解析；取消返回 Ok(None)。
#[tauri::command]
async fn import_proxy_pool_nodes_file(
  app: AppHandle,
  webview: tauri::Webview,
) -> Result<Option<Vec<SubscriptionNode>>, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以导入代理池节点文件".to_string());
  }
  #[cfg(desktop)]
  {
    use tauri_plugin_dialog::DialogExt;

    let (sender, receiver) = tokio::sync::oneshot::channel();
    app
      .dialog()
      .file()
      .set_parent(&webview.window())
      .add_filter("Proxy nodes (YAML / TXT / JSON)", &["yaml", "yml", "txt", "json", "conf"])
      .pick_file(move |path| {
        let _ = sender.send(path);
      });
    let picked = receiver
      .await
      .map_err(|_| "无法打开文件选择器".to_string())?;
    let Some(file_path) = picked else {
      return Ok(None);
    };
    let path = file_path.into_path().map_err(|e| e.to_string())?;
    let meta = std::fs::metadata(&path).map_err(|e| format!("读取文件失败: {e}"))?;
    if !meta.is_file() {
      return Err("请选择有效的节点文件".to_string());
    }
    const MAX_IMPORT_FILE_BYTES: u64 = 10 * 1024 * 1024;
    if meta.len() > MAX_IMPORT_FILE_BYTES {
      return Err("文件过大（超过 10 MB），请精简后再导入".to_string());
    }
    let bytes = std::fs::read(&path).map_err(|e| format!("读取文件失败: {e}"))?;
    if bytes.len() as u64 > MAX_IMPORT_FILE_BYTES {
      return Err("文件过大（超过 10 MB），请精简后再导入".to_string());
    }
    let content = String::from_utf8(bytes).map_err(|_| "文件不是有效的 UTF-8 文本".to_string())?;
    let content = content.trim_start_matches('\u{feff}');
    singbox_sidecar::parse_subscription_content(content).map(Some)
  }
  #[cfg(not(desktop))]
  {
    let _ = app;
    Err("当前平台不支持导入代理池节点文件".to_string())
  }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn save_proxy_pool(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  id: Option<String>,
  name: String,
  raw_proxies: Vec<String>,
  timezone: Option<String>,
  account_keys: Vec<AccountKey>,
  subscription_url: Option<String>,
  node_filter: Option<String>,
  subscription_nodes: Option<Vec<SubscriptionNode>>,
  bypass_tun: Option<bool>,
  dynamic_rotating: Option<bool>,
  enable_ipv6: Option<bool>,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以配置代理池".to_string());
  }
  mgr
    .save_proxy_pool(
      &app,
      id.as_deref(),
      &name,
      &raw_proxies,
      timezone.as_deref(),
      &account_keys,
      subscription_url.as_deref(),
      node_filter.as_deref(),
      subscription_nodes,
      bypass_tun.unwrap_or(true),
      dynamic_rotating.unwrap_or(false),
      enable_ipv6,
    )
    .await
}

#[tauri::command]
async fn rotate_account_proxy_session(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  provider_id: String,
  uuid: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以刷新代理会话".to_string());
  }
  mgr
    .rotate_account_proxy_session(&app, &provider_id, &uuid)
    .await
}

#[tauri::command]
async fn delete_proxy_pool(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  pool_id: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以删除代理池".to_string());
  }
  mgr.delete_proxy_pool(&app, &pool_id).await
}

#[tauri::command]
async fn test_proxy_pool(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  provider_id: String,
  raw_proxies: Vec<String>,
  subscription_nodes: Option<Vec<SubscriptionNode>>,
  bypass_tun: Option<bool>,
  enable_ipv6: Option<bool>,
) -> Result<Vec<session_manager::ProxyPoolNodeTestResult>, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以测速代理池".to_string());
  }
  mgr
    .test_proxy_pool(
      &app,
      &provider_id,
      &raw_proxies,
      subscription_nodes,
      bypass_tun.unwrap_or(true),
      enable_ipv6,
    )
    .await
}

#[tauri::command]
async fn check_accounts_proxy_health(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  provider_id: String,
) -> Result<Vec<session_manager::AccountProxyHealthResult>, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以检测代理延迟".to_string());
  }
  mgr.check_accounts_proxy_health(&provider_id).await
}

#[tauri::command]
async fn reload_account(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  provider_id: String,
  uuid: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以刷新账号".to_string());
  }
  mgr.reload_account(&app, &provider_id, &uuid).await
}

#[tauri::command]
async fn clear_account_data(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  provider_id: String,
  uuid: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以清理账号缓存".to_string());
  }
  mgr.clear_account_data(&app, &provider_id, &uuid).await
}

#[tauri::command]
async fn update_app_settings(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  minimize_to_tray: bool,
  prevent_sleep: Option<bool>,
  telemetry_enabled: Option<bool>,
  global_shortcut: String,
  auto_approve: Option<bool>,
  isolate_same_proxy_keep_alive: Option<bool>,
  max_warm_desktop_views: Option<u8>,
  idle_reclaim_mins: Option<u16>,
  silent_sync_interval_mins: Option<u16>,
  enable_protocol_transport: Option<bool>,
  ui_zoom_percent: Option<u16>,
  reply_notification_enabled: Option<bool>,
  reply_sound_enabled: Option<bool>,
  reply_sound_preset: Option<String>,
  reply_sound_volume: Option<u8>,
  reply_sound_custom_name: Option<String>,
  reply_sound_custom_data_url: Option<String>,
  clear_reply_sound_custom: Option<bool>,
  notify_only_when_background: Option<bool>,
  local_reply_notify_enabled: Option<bool>,
  download_directory: Option<String>,
  translation_engine: Option<String>,
  translation_target_lang: Option<String>,
  translation_secondary_lang: Option<String>,
  translation_muse_uuids: Option<Vec<String>>,
  domestic_direct_enabled: Option<bool>,
  domestic_direct_rules: Option<String>,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以修改应用设置".to_string());
  }
  // v31.7：匿名使用统计已删除，前端不再传 telemetryEnabled，收到的值一律忽略。
  let _ = telemetry_enabled;
  mgr
    .update_app_settings(
      &app,
      minimize_to_tray,
      prevent_sleep,
      None,
      &global_shortcut,
      auto_approve,
      isolate_same_proxy_keep_alive,
      max_warm_desktop_views,
      idle_reclaim_mins,
      silent_sync_interval_mins,
      enable_protocol_transport,
      ui_zoom_percent,
      reply_notification_enabled,
      reply_sound_enabled,
      reply_sound_preset,
      reply_sound_volume,
      reply_sound_custom_name,
      reply_sound_custom_data_url,
      clear_reply_sound_custom,
      notify_only_when_background,
      local_reply_notify_enabled,
      download_directory,
      translation_engine,
      translation_target_lang,
      translation_secondary_lang,
      translation_muse_uuids,
      domestic_direct_enabled,
      domestic_direct_rules,
    )
    .await
}

#[tauri::command]
async fn translate_text(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  text: String,
  target_lang_override: Option<String>,
) -> Result<storage::TranslateTextResult, String> {
  if webview.label() != "manager" {
    return Err("仅主管理页可调用翻译".to_string());
  }
  mgr
    .translate_text(&app, &text, target_lang_override.as_deref())
    .await
}

#[tauri::command]
async fn test_reply_notification(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  enable_popup: bool,
  enable_sound: bool,
) -> Result<(), String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以测试通知".to_string());
  }
  mgr.test_reply_notification(&app, enable_popup, enable_sound).await
}

#[tauri::command]
async fn switch_direct_chat_topic(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  provider_id: String,
  uuid: String,
  topic_id: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以切换对话话题".to_string());
  }
  mgr
    .switch_direct_chat_topic(&app, &provider_id, &uuid, &topic_id)
    .await
}

#[tauri::command]
async fn delete_direct_chat_topic(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  provider_id: String,
  uuid: String,
  topic_id: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以删除历史话题".to_string());
  }
  mgr
    .delete_direct_chat_topic(&app, &provider_id, &uuid, &topic_id)
    .await
}

#[tauri::command]
async fn save_prompt_template(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  id: Option<String>,
  shortcut: String,
  title: String,
  content: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以保存提示词模板".to_string());
  }
  mgr
    .save_prompt_template(&app, id.as_deref(), &shortcut, &title, &content)
    .await
}

#[tauri::command]
async fn delete_prompt_template(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  id: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以删除提示词模板".to_string());
  }
  mgr.delete_prompt_template(&app, &id).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn upsert_note(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  id: Option<String>,
  title: String,
  content: String,
  tags: Vec<String>,
  pinned: bool,
  source_label: Option<String>,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以保存笔记".to_string());
  }
  mgr
    .upsert_note(
      &app,
      id.as_deref(),
      &title,
      &content,
      tags,
      pinned,
      source_label.as_deref(),
    )
    .await
}

#[tauri::command]
async fn delete_note(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  note_id: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以删除笔记".to_string());
  }
  mgr.delete_note(&app, &note_id).await
}

#[tauri::command]
async fn set_ai_note_access(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  enabled: bool,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以切换 AI 笔记本权限".to_string());
  }
  mgr.set_ai_note_access(&app, enabled).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn resolve_ai_note_action(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  scope: String,
  target_id: String,
  msg_id: String,
  action_id: String,
  approve: bool,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以处理 AI 笔记请求".to_string());
  }
  mgr
    .resolve_ai_note_action(&app, &scope, &target_id, &msg_id, &action_id, approve)
    .await
}

#[tauri::command]
async fn undo_ai_note_action(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  scope: String,
  target_id: String,
  msg_id: String,
  action_id: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以撤销 AI 笔记操作".to_string());
  }
  mgr
    .undo_ai_note_action(&app, &scope, &target_id, &msg_id, &action_id)
    .await
}

#[tauri::command]
async fn export_note_markdown(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  note_id: String,
) -> Result<session_manager::ExportChatMarkdownResponse, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以导出笔记".to_string());
  }
  mgr.export_note_markdown(&app, &note_id).await
}

#[tauri::command]
async fn add_custom_provider(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  name: String,
  short_name: Option<String>,
  entry_url: String,
  allowed_hosts: Option<Vec<String>>,
  launch_lang: Option<String>,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以添加自定义站点".to_string());
  }
  mgr
    .add_custom_provider(
      &app,
      &name,
      short_name.as_deref(),
      &entry_url,
      allowed_hosts.unwrap_or_default(),
      launch_lang.as_deref(),
    )
    .await
}

#[tauri::command]
async fn delete_custom_provider(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  provider_id: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以删除自定义站点".to_string());
  }
  mgr.delete_custom_provider(&app, &provider_id).await
}

#[tauri::command]
async fn update_custom_provider(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  provider_id: String,
  name: String,
  short_name: Option<String>,
  entry_url: String,
  allowed_hosts: Option<Vec<String>>,
  launch_lang: Option<String>,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以修改自定义站点".to_string());
  }
  mgr
    .update_custom_provider(
      &app,
      &provider_id,
      &name,
      short_name.as_deref(),
      &entry_url,
      allowed_hosts.unwrap_or_default(),
      launch_lang.as_deref(),
    )
    .await
}

/// v35.3：逐平台设置「浏览器启动语言」（`en` = 追加 `--lang=en-US`；`system` = 跟随系统语言），
/// 持久化到设置并同步 fp_browser 内存表，重启永久保留。
#[tauri::command]
async fn set_provider_launch_lang(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  provider_id: String,
  lang: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以修改浏览器启动语言".to_string());
  }
  mgr
    .set_provider_launch_lang(&app, &provider_id, &lang)
    .await
}

// ---------- v36：Pickle 协议平台（双登录 + 邀请联动 + 请求头高级设置 + 浏览器环境） ----------

#[tauri::command]
async fn send_pickle_sms_code(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  uuid: String,
  phone: String,
  region: Option<String>,
) -> Result<session_manager::PickleSmsSendResponse, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以发送 Pickle 短信验证码".to_string());
  }
  #[cfg(target_os = "ios")]
  {
    let _ = (&uuid, &phone, &region);
    return Err(session_manager::PICKLE_IOS_NO_LOGIN_MESSAGE.to_string());
  }
  mgr
    .send_pickle_sms_code(&uuid, &phone, region.as_deref())
    .await
}

#[tauri::command]
async fn login_pickle_sms_code(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  uuid: String,
  phone: String,
  code: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以登录 Pickle 账号".to_string());
  }
  #[cfg(target_os = "ios")]
  {
    let _ = (&app, &uuid, &phone, &code);
    return Err(session_manager::PICKLE_IOS_NO_LOGIN_MESSAGE.to_string());
  }
  mgr.login_pickle_sms_code(&app, &uuid, &phone, &code).await
}

#[tauri::command]
async fn start_pickle_browser_login(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  uuid: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以发起 Pickle 登录".to_string());
  }
  #[cfg(target_os = "ios")]
  {
    let _ = (&app, &uuid);
    return Err(session_manager::PICKLE_IOS_NO_LOGIN_MESSAGE.to_string());
  }
  mgr.start_pickle_browser_login(&app, &uuid).await
}

#[tauri::command]
async fn cancel_pickle_browser_waiting(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  uuid: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以取消 Pickle 浏览器等待".to_string());
  }
  mgr.cancel_pickle_browser_waiting(&app, &uuid).await
}

#[tauri::command]
async fn import_pickle_callback_or_token(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  uuid: String,
  raw_input: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以写入 Pickle 授权凭据".to_string());
  }
  #[cfg(target_os = "ios")]
  {
    let _ = (&app, &uuid, &raw_input);
    return Err(session_manager::PICKLE_IOS_NO_LOGIN_MESSAGE.to_string());
  }
  mgr
    .import_pickle_callback_or_token(&app, &uuid, &raw_input)
    .await
}

#[tauri::command]
async fn logout_pickle_account(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  uuid: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以退出 Pickle 账号".to_string());
  }
  mgr.logout_pickle_account(&app, &uuid).await
}

#[tauri::command]
async fn refresh_pickle_account_status(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  uuid: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以刷新 Pickle 状态".to_string());
  }
  mgr.refresh_pickle_account_status(&app, &uuid).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn set_pickle_account_settings(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  uuid: String,
  profile: Option<String>,
  headers_json: Option<String>,
  invite: Option<String>,
  invite_clear: Option<bool>,
  browser_env: Option<String>,
  browser_env_clear: Option<bool>,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以修改 Pickle 账号设置".to_string());
  }
  mgr
    .set_pickle_account_settings(
      &app,
      &uuid,
      profile,
      headers_json,
      invite,
      invite_clear.unwrap_or(false),
      browser_env,
      browser_env_clear.unwrap_or(false),
    )
    .await
}

#[tauri::command]
async fn get_pickle_effective_headers(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  uuid: String,
) -> Result<serde_json::Value, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以预览 Pickle 请求头".to_string());
  }
  mgr.get_pickle_effective_headers(&uuid).await
}

#[tauri::command]
async fn sync_pickle_latest_build(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  uuid: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以同步 Pickle 最新 Build".to_string());
  }
  mgr.sync_pickle_latest_build(&app, &uuid).await
}

#[tauri::command]
async fn verify_pickle_invite(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  uuid: String,
  input: String,
) -> Result<protocol_pickle::PickleInviteCheck, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以验证 Pickle 邀请".to_string());
  }
  mgr.verify_pickle_invite(&uuid, &input).await
}

#[tauri::command]
async fn open_pickle_invite_window(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  uuid: String,
  url: Option<String>,
  mobile: Option<bool>,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以打开 Pickle 邀请链接".to_string());
  }
  mgr
    .open_pickle_invite_window(&app, &uuid, url, mobile.unwrap_or(false))
    .await
}

#[tauri::command]
async fn set_provider_browser_env(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  provider_id: String,
  config_json: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以修改浏览器环境".to_string());
  }
  mgr
    .set_provider_browser_env(&app, &provider_id, &config_json)
    .await
}

#[tauri::command]
async fn set_account_browser_env(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  provider_id: String,
  uuid: String,
  env: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以修改账号浏览器环境".to_string());
  }
  mgr
    .set_account_browser_env(&app, &provider_id, &uuid, &env)
    .await
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct BrowserBridgeUpdateResponse {
  snapshot: ManagerSnapshot,
  status: BrowserBridgeStatus,
}

#[tauri::command]
async fn get_browser_bridge_status(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
) -> Result<BrowserBridgeStatus, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以查看浏览器伴侣状态".to_string());
  }
  #[cfg(desktop)]
  {
    Ok(mgr.get_browser_bridge_status().await)
  }
  #[cfg(not(desktop))]
  {
    let _ = mgr;
    Ok(BrowserBridgeStatus {
      supported: false,
      enabled: false,
      running: false,
      port: storage::DEFAULT_BROWSER_BRIDGE_PORT,
      connected_clients: 0,
      last_error: None,
      extension_dir: None,
    })
  }
}

#[tauri::command]
async fn get_local_mcp_status(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
) -> Result<LocalMcpStatus, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以查看本地 MCP 状态".to_string());
  }
  #[cfg(desktop)]
  {
    Ok(mgr.get_local_mcp_status())
  }
  #[cfg(not(desktop))]
  {
    let _ = mgr;
    Ok(LocalMcpStatus {
      supported: false,
      enabled: false,
      running: false,
      port: storage::default_local_mcp_port(),
      token: String::new(),
      endpoint: String::new(),
      last_error: None,
    })
  }
}

#[tauri::command]
async fn update_local_mcp_server(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  enabled: bool,
  port: u16,
  regenerate_token: Option<bool>,
) -> Result<LocalMcpStatus, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以配置本地 MCP Server".to_string());
  }
  #[cfg(desktop)]
  {
    let (_snap, status) = mgr
      .update_local_mcp_server(&app, enabled, port, regenerate_token.unwrap_or(false))
      .await?;
    Ok(status)
  }
  #[cfg(not(desktop))]
  {
    let _ = (app, mgr, enabled, port, regenerate_token);
    Err("本地 MCP Server 仅支持桌面端".to_string())
  }
}

#[tauri::command]
async fn upsert_mcp_server(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  config: McpServerConfig,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以管理 MCP 扩展".to_string());
  }
  #[cfg(desktop)]
  {
    mgr.upsert_mcp_server(&app, config).await
  }
  #[cfg(not(desktop))]
  {
    let _ = (app, mgr, config);
    Err("MCP 扩展仅支持桌面端".to_string())
  }
}

#[tauri::command]
async fn delete_mcp_server(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  id: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以管理 MCP 扩展".to_string());
  }
  #[cfg(desktop)]
  {
    mgr.delete_mcp_server(&app, &id).await
  }
  #[cfg(not(desktop))]
  {
    let _ = (app, mgr, id);
    Err("MCP 扩展仅支持桌面端".to_string())
  }
}

#[tauri::command]
async fn test_mcp_server(
  webview: tauri::Webview,
  config: McpServerConfig,
) -> Result<McpToolTestResult, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以测试 MCP 扩展".to_string());
  }
  #[cfg(desktop)]
  {
    match mcp_bridge::list_server_tools(&config).await {
      Ok(tools) => Ok(McpToolTestResult {
        ok: true,
        tools,
        error: None,
      }),
      Err(err) => Ok(McpToolTestResult {
        ok: false,
        tools: Vec::new(),
        error: Some(err),
      }),
    }
  }
  #[cfg(not(desktop))]
  {
    let _ = config;
    Err("MCP 扩展仅支持桌面端".to_string())
  }
}

#[tauri::command]
async fn update_browser_bridge_config(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  enabled: bool,
  port: u16,
  max_agent_steps: u8,
  require_approval_for_sensitive: bool,
  regenerate_token: Option<bool>,
) -> Result<BrowserBridgeUpdateResponse, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以配置浏览器伴侣".to_string());
  }
  #[cfg(desktop)]
  {
    let (snapshot, status) = mgr
      .update_browser_bridge_config(
        &app,
        enabled,
        port,
        max_agent_steps,
        require_approval_for_sensitive,
        regenerate_token.unwrap_or(false),
      )
      .await?;
    Ok(BrowserBridgeUpdateResponse { snapshot, status })
  }
  #[cfg(not(desktop))]
  {
    let _ = (app, mgr, enabled, port, max_agent_steps, require_approval_for_sensitive, regenerate_token);
    Err("浏览器伴侣仅支持桌面端".to_string())
  }
}

#[tauri::command]
async fn open_browser_extension_dir(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
) -> Result<String, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以打开浏览器扩展目录".to_string());
  }
  #[cfg(desktop)]
  {
    mgr.open_browser_extension_dir().await
  }
  #[cfg(not(desktop))]
  {
    let _ = mgr;
    Err("浏览器伴侣仅支持桌面端".to_string())
  }
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ImChannelSaveResponse {
  snapshot: ManagerSnapshot,
  statuses: Vec<ImChannelRuntimeStatus>,
}

#[tauri::command]
async fn get_im_channel_statuses(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
) -> Result<Vec<ImChannelRuntimeStatus>, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以查看消息通道状态".to_string());
  }
  #[cfg(desktop)]
  {
    Ok(mgr.get_im_channel_statuses().await)
  }
  #[cfg(not(desktop))]
  {
    let _ = mgr;
    Ok(Vec::new())
  }
}

#[tauri::command]
async fn save_im_channel(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  channel: ImChannelConfig,
) -> Result<ImChannelSaveResponse, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以保存消息通道配置".to_string());
  }
  #[cfg(desktop)]
  {
    let (snapshot, statuses) = mgr.save_im_channel(&app, channel).await?;
    Ok(ImChannelSaveResponse { snapshot, statuses })
  }
  #[cfg(not(desktop))]
  {
    let _ = (app, mgr, channel);
    Err("外部消息通道仅支持桌面端".to_string())
  }
}

#[tauri::command]
async fn delete_im_channel(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  channel_id: String,
) -> Result<ImChannelSaveResponse, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以删除消息通道".to_string());
  }
  #[cfg(desktop)]
  {
    let (snapshot, statuses) = mgr.delete_im_channel(&app, channel_id).await?;
    Ok(ImChannelSaveResponse { snapshot, statuses })
  }
  #[cfg(not(desktop))]
  {
    let _ = (app, mgr, channel_id);
    Err("外部消息通道仅支持桌面端".to_string())
  }
}

#[tauri::command]
async fn start_wechat_ilink_qr_login(
  webview: tauri::Webview,
  base_url: Option<String>,
) -> Result<ImWechatQrStartResult, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以发起微信扫码绑定".to_string());
  }
  #[cfg(desktop)]
  {
    crate::im_channel::start_wechat_qr_login(
      base_url
        .as_deref()
        .unwrap_or(storage::DEFAULT_WECHAT_ILINK_BASE_URL),
    )
    .await
  }
  #[cfg(not(desktop))]
  {
    let _ = base_url;
    Err("微信 iLink 通道仅支持桌面端".to_string())
  }
}

#[tauri::command]
async fn poll_wechat_ilink_qr_login(
  webview: tauri::Webview,
  base_url: Option<String>,
  qrcode: String,
) -> Result<ImWechatQrPollResult, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以轮询微信扫码状态".to_string());
  }
  #[cfg(desktop)]
  {
    crate::im_channel::poll_wechat_qr_login(
      base_url
        .as_deref()
        .unwrap_or(storage::DEFAULT_WECHAT_ILINK_BASE_URL),
      &qrcode,
    )
    .await
  }
  #[cfg(not(desktop))]
  {
    let _ = (base_url, qrcode);
    Err("微信 iLink 通道仅支持桌面端".to_string())
  }
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn update_cloud_sync_config(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  config: CloudSyncRequestConfig,
  sync_passphrase: String,
  auto_sync_enabled: bool,
  auto_pull_on_startup: bool,
  auto_push_on_auth: bool,
  auto_pull_on_resume: bool,
  auto_push_interval_mins: u16,
  auto_include_proxy: bool,
  auto_include_full_config: Option<bool>,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以配置云端自动同步".to_string());
  }
  mgr
    .update_cloud_sync_config(
      &app,
      config,
      &sync_passphrase,
      auto_sync_enabled,
      auto_pull_on_startup,
      auto_push_on_auth,
      auto_pull_on_resume,
      auto_push_interval_mins,
      auto_include_proxy,
      auto_include_full_config,
    )
    .await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn export_cloud_sync_config_qr(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  config: CloudSyncRequestConfig,
  sync_passphrase: String,
  auto_sync_enabled: bool,
  auto_pull_on_startup: bool,
  auto_push_on_auth: bool,
  auto_pull_on_resume: bool,
  auto_push_interval_mins: u16,
  auto_include_proxy: bool,
) -> Result<CloudSyncConfigQrResult, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以生成云同步配置码".to_string());
  }
  mgr
    .export_cloud_sync_config_qr(
      config,
      sync_passphrase,
      auto_sync_enabled,
      auto_pull_on_startup,
      auto_push_on_auth,
      auto_pull_on_resume,
      auto_push_interval_mins,
      auto_include_proxy,
    )
    .await
}

#[tauri::command]
async fn import_cloud_sync_config_uri(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  config_uri: String,
  pull_now: Option<bool>,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以导入云同步配置码".to_string());
  }
  mgr
    .import_cloud_sync_config_uri(&app, config_uri, pull_now.unwrap_or(true))
    .await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn update_webdav_auto_sync(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  url: String,
  username: String,
  password: String,
  filename: Option<String>,
  sync_passphrase: String,
  auto_sync_enabled: bool,
  auto_pull_on_startup: bool,
  auto_push_interval_mins: u16,
  auto_include_proxy: bool,
  auto_include_full_config: Option<bool>,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以配置 WebDAV 自动同步".to_string());
  }
  mgr
    .update_webdav_auto_sync(
      &app,
      &url,
      &username,
      &password,
      filename.as_deref(),
      &sync_passphrase,
      auto_sync_enabled,
      auto_pull_on_startup,
      auto_push_interval_mins,
      auto_include_proxy,
      auto_include_full_config,
    )
    .await
}

#[tauri::command]
async fn export_sync_bundle(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  passphrase: String,
  include_proxy: Option<bool>,
  account_keys: Option<Vec<String>>,
  include_full_config: Option<bool>,
) -> Result<ExportSyncBundleResponse, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以导出同步备份".to_string());
  }
  mgr
    .export_sync_bundle(
      &app,
      passphrase,
      include_proxy.unwrap_or(false),
      account_keys,
      include_full_config.unwrap_or(false),
    )
    .await
}

#[tauri::command]
async fn import_sync_bundle(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  bundle_json: String,
  passphrase: String,
  include_proxy: Option<bool>,
  include_full_config: Option<bool>,
) -> Result<ImportSyncBundleResponse, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以导入同步备份".to_string());
  }
  mgr
    .import_sync_bundle(
      &app,
      bundle_json,
      passphrase,
      include_proxy.unwrap_or(false),
      include_full_config.unwrap_or(false),
    )
    .await
}

#[tauri::command]
async fn start_lan_sync_share(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  passphrase: Option<String>,
  include_proxy: Option<bool>,
  account_keys: Option<Vec<String>>,
  include_full_config: Option<bool>,
) -> Result<LanSyncShareInfo, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以开启局域网同步".to_string());
  }
  mgr
    .start_lan_sync_share(
      &app,
      passphrase,
      include_proxy.unwrap_or(false),
      account_keys,
      include_full_config.unwrap_or(false),
    )
    .await
}

#[tauri::command]
async fn start_relay_sync_share(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  relay_url: Option<String>,
  include_proxy: Option<bool>,
  account_keys: Option<Vec<String>>,
  include_full_config: Option<bool>,
) -> Result<LanSyncShareInfo, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以开启加密中转同步".to_string());
  }
  mgr
    .start_relay_sync_share(
      &app,
      relay_url,
      include_proxy.unwrap_or(false),
      account_keys,
      include_full_config.unwrap_or(false),
    )
    .await
}

#[tauri::command]
async fn stop_lan_sync_share(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
) -> Result<(), String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以停止同步共享".to_string());
  }
  mgr.stop_lan_sync_share(&app).await
}

#[tauri::command]
async fn pull_lan_sync_share(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  address: String,
  passphrase: String,
  include_proxy: Option<bool>,
  include_full_config: Option<bool>,
) -> Result<ImportSyncBundleResponse, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以拉取局域网同步".to_string());
  }
  mgr
    .pull_lan_sync_share(
      &app,
      address,
      passphrase,
      include_proxy.unwrap_or(false),
      include_full_config.unwrap_or(false),
    )
    .await
}

#[tauri::command]
async fn scan_sync_qr_code(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
) -> Result<ScanQrResult, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以调用扫码同步".to_string());
  }
  mgr.scan_sync_qr_code(&app).await
}

/// v39：iOS 输入框语音听写（连续识别，点一下开始）。
/// 只供 iOS 端的聊天输入框使用；结果与状态经事件 voice-dictation-text / voice-dictation-state 回传。
#[tauri::command]
async fn start_voice_dictation(app: AppHandle, webview: tauri::Webview) -> Result<(), String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以调用语音输入".to_string());
  }
  #[cfg(target_os = "ios")]
  {
    crate::platform::mobile::start_voice_dictation(&app).await
  }
  #[cfg(not(target_os = "ios"))]
  {
    let _ = app;
    Err("仅 iOS 端支持语音输入".to_string())
  }
}

/// v39：iOS 输入框语音听写（点一下停止）。
#[tauri::command]
async fn stop_voice_dictation(app: AppHandle, webview: tauri::Webview) -> Result<(), String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以调用语音输入".to_string());
  }
  #[cfg(target_os = "ios")]
  {
    crate::platform::mobile::stop_voice_dictation(&app).await
  }
  #[cfg(not(target_os = "ios"))]
  {
    let _ = app;
    Err("仅 iOS 端支持语音输入".to_string())
  }
}

#[tauri::command]
async fn test_cloud_sync(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  config: CloudSyncRequestConfig,
) -> Result<CloudSyncTestResult, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以测试云端同步".to_string());
  }
  mgr.test_cloud_sync(&app, config).await
}

#[tauri::command]
async fn google_drive_oauth_authorize(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  client_id: String,
  client_secret: String,
) -> Result<GoogleDriveAuthResult, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以授权登录 Google Drive".to_string());
  }
  #[cfg(target_os = "ios")]
  {
    let _ = (&app, &client_id, &client_secret);
    return Err(platform::IOS_PROTOCOL_ONLY_MESSAGE.to_string());
  }
  mgr
    .google_drive_oauth_authorize(&app, client_id, client_secret)
    .await
}

#[tauri::command]
async fn push_cloud_sync(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  config: CloudSyncRequestConfig,
  passphrase: String,
  include_proxy: Option<bool>,
  account_keys: Option<Vec<String>>,
  include_full_config: Option<bool>,
) -> Result<CloudSyncPushResult, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以上传云端同步".to_string());
  }
  mgr
    .push_cloud_sync(
      &app,
      config,
      passphrase,
      include_proxy.unwrap_or(false),
      account_keys,
      include_full_config.unwrap_or(false),
    )
    .await
}

#[tauri::command]
async fn pull_cloud_sync(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  config: CloudSyncRequestConfig,
  passphrase: String,
  include_proxy: Option<bool>,
  include_full_config: Option<bool>,
) -> Result<ImportSyncBundleResponse, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以拉取云端同步".to_string());
  }
  mgr
    .pull_cloud_sync(
      &app,
      config,
      passphrase,
      include_proxy.unwrap_or(false),
      include_full_config.unwrap_or(false),
    )
    .await
}

#[tauri::command]
async fn cf_sync_start(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  url: String,
  passphrase: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以开启 Cloudflare 实时同步".to_string());
  }
  mgr.cf_sync_start(&app, url, passphrase).await
}

#[tauri::command]
async fn cf_sync_stop(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以停止 Cloudflare 实时同步".to_string());
  }
  mgr.cf_sync_stop(&app).await
}

#[tauri::command]
async fn cf_sync_sync_now(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以手动同步 Cloudflare 实时同步".to_string());
  }
  mgr.cf_sync_sync_now(&app).await
}

#[tauri::command]
async fn cf_sync_clear_room(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以清空 Cloudflare 云端房间数据".to_string());
  }
  mgr.cf_sync_clear_room(&app).await
}

/// v36.2：保存 6 项独立同步内容勾选（推送与拉取共用）。
/// v38：新增 `chat_media_kinds`（图片 / 视频音频 / Word / PDF / Excel / 其他附件 的细分勾选）。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn cf_sync_set_content(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  accounts_and_cookies: bool,
  proxies: bool,
  settings: bool,
  group_defs: bool,
  chat_text: bool,
  chat_media: bool,
  chat_media_kinds: Option<crate::storage::ChatMediaKinds>,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以修改同步内容勾选".to_string());
  }
  mgr
    .cf_sync_set_content(
      &app,
      accounts_and_cookies,
      proxies,
      settings,
      group_defs,
      chat_text,
      chat_media,
      chat_media_kinds,
    )
    .await
}

/// v36.2：读取 Cloudflare 云端占用面板数据（GET /meta，不含密文）。
#[tauri::command]
async fn cf_sync_room_meta(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
) -> Result<session_manager::CfRoomMeta, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以读取云端占用信息".to_string());
  }
  mgr.cf_sync_room_meta(&app).await
}

/// v36.2：推送前每类内容预估体积。
#[tauri::command]
async fn cf_sync_estimate_sizes(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
) -> Result<session_manager::CfSyncEstimate, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以预估同步体积".to_string());
  }
  mgr.cf_sync_estimate_sizes(&app).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn self_hosted_sync_auth(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  url: String,
  username: String,
  password: String,
  invite_code: Option<String>,
  sync_passphrase: String,
  is_register: bool,
  sync_realtime_enabled: Option<bool>,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以登录自建同步服务".to_string());
  }
  mgr
    .self_hosted_sync_auth(
      &app,
      url,
      username,
      password,
      invite_code,
      sync_passphrase,
      is_register,
      sync_realtime_enabled.unwrap_or(true),
    )
    .await
}

#[tauri::command]
async fn self_hosted_sync_list_devices(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
) -> Result<Vec<self_hosted_sync::SelfHostedDeviceInfo>, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以查看已登录设备".to_string());
  }
  mgr.self_hosted_sync_list_devices(&app).await
}

#[tauri::command]
async fn self_hosted_sync_revoke_device(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  device_id: String,
) -> Result<Vec<self_hosted_sync::SelfHostedDeviceInfo>, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以踢出同步设备".to_string());
  }
  mgr.self_hosted_sync_revoke_device(&app, &device_id).await
}

#[tauri::command]
async fn self_hosted_sync_logout(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以退出自建同步登录".to_string());
  }
  mgr.self_hosted_sync_logout(&app).await
}

#[tauri::command]
async fn account_auth(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  server_url: Option<String>,
  username: String,
  password: String,
  invite_code: Option<String>,
  is_register: bool,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以登录 Alan 账号".to_string());
  }
  mgr
    .account_auth(&app, server_url, username, password, invite_code, is_register)
    .await
}

#[tauri::command]
async fn account_refresh_profile(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以刷新账号状态".to_string());
  }
  mgr.account_refresh_profile(&app).await
}

#[tauri::command]
async fn account_list_devices(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
) -> Result<self_hosted_sync::SelfHostedDevicesResponse, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以查看已登录设备".to_string());
  }
  mgr.account_list_devices(&app).await
}

#[tauri::command]
async fn account_revoke_device(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  device_id: String,
) -> Result<Vec<self_hosted_sync::SelfHostedDeviceInfo>, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以踢出登录设备".to_string());
  }
  mgr.account_revoke_device(&app, &device_id).await
}

#[tauri::command]
async fn account_logout(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以退出 Alan 账号".to_string());
  }
  mgr.account_logout(&app).await
}

#[tauri::command]
async fn self_hosted_sync_pull_events_now(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以拉取实时消息".to_string());
  }
  mgr.self_hosted_sync_pull_events_now(&app).await
}

#[tauri::command]
async fn test_webdav_sync(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  url: String,
  username: String,
  password: String,
  filename: Option<String>,
) -> Result<WebDavTestResult, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以测试 WebDAV 同步".to_string());
  }
  mgr
    .test_webdav_sync(&app, url, username, password, filename)
    .await
}

#[tauri::command]
async fn push_webdav_sync(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  url: String,
  username: String,
  password: String,
  filename: Option<String>,
  passphrase: String,
  include_proxy: Option<bool>,
  account_keys: Option<Vec<String>>,
  include_full_config: Option<bool>,
) -> Result<WebDavPushResult, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以上传 WebDAV 同步".to_string());
  }
  mgr
    .push_webdav_sync(
      &app,
      url,
      username,
      password,
      filename,
      passphrase,
      include_proxy.unwrap_or(false),
      account_keys,
      include_full_config.unwrap_or(false),
    )
    .await
}

#[tauri::command]
async fn pull_webdav_sync(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  url: String,
  username: String,
  password: String,
  filename: Option<String>,
  passphrase: String,
  include_proxy: Option<bool>,
  include_full_config: Option<bool>,
) -> Result<ImportSyncBundleResponse, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以拉取 WebDAV 同步".to_string());
  }
  mgr
    .pull_webdav_sync(
      &app,
      url,
      username,
      password,
      filename,
      passphrase,
      include_proxy.unwrap_or(false),
      include_full_config.unwrap_or(false),
    )
    .await
}

#[tauri::command]
async fn select_group_chat(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  group_id: Option<String>,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以切换群聊".to_string());
  }
  mgr.select_group_chat(&app, group_id).await
}

#[tauri::command]
async fn create_group_chat(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  name: String,
  members: Vec<AccountKey>,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以创建群聊".to_string());
  }
  mgr.create_group_chat(&app, name, members).await
}

#[tauri::command]
async fn update_group_chat(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  group_id: String,
  name: String,
  members: Vec<AccountKey>,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以编辑群聊".to_string());
  }
  mgr.update_group_chat(&app, group_id, name, members).await
}

#[tauri::command]
async fn delete_group_chat(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  group_id: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以删除群聊".to_string());
  }
  mgr.delete_group_chat(&app, group_id).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn send_group_message(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  group_id: String,
  content: String,
  target_members: Option<Vec<AccountKey>>,
  auto_channels: Option<Vec<String>>,
  attachments: Option<Vec<crate::protocol_client::DirectUploadAttachment>>,
  reply_to_id: Option<String>,
  template_id: Option<String>,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以发送群聊消息".to_string());
  }
  mgr
    .send_group_message(&app, group_id, content, target_members, auto_channels, attachments, reply_to_id, template_id)
    .await
}

#[tauri::command]
async fn retry_group_message(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  group_id: String,
  msg_id: String,
  resume_commander: Option<bool>,
  force_retry: Option<bool>,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以重试群聊消息".to_string());
  }
  mgr
    .retry_group_message(
      &app,
      group_id,
      msg_id,
      resume_commander.unwrap_or(false),
      force_retry.unwrap_or(false),
    )
    .await
}

#[tauri::command]
async fn resolve_group_approval(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  group_id: String,
  msg_id: String,
  decision: String,
  input_text: Option<String>,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以处理群聊授权".to_string());
  }
  mgr
    .resolve_group_approval(&app, group_id, msg_id, decision, input_text)
    .await
}

#[tauri::command]
async fn load_chat_history(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  owner: String,
  before: usize,
) -> Result<Vec<storage::GroupChatMessage>, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以读取历史消息".to_string());
  }
  mgr.load_chat_history(owner, before).await
}

#[tauri::command]
async fn load_cached_media(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  cache_file: String,
  max_bytes: Option<u64>,
) -> Result<CachedMediaPayload, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以读取媒体缓存".to_string());
  }
  // v35：协议缓存面板「直接预览」可传更大的上限（视频 / 音频等）；不传保持 26MB 原行为。
  mgr.load_cached_media_with_limit(&app, cache_file, max_bytes).await
}

#[tauri::command]
async fn save_cached_media_to_downloads(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  cache_file: String,
  suggested_name: Option<String>,
) -> Result<String, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以保存附件".to_string());
  }
  mgr
    .save_cached_media_to_downloads(&app, cache_file, suggested_name)
    .await
}

#[tauri::command]
async fn download_media_url_to_downloads(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  url: String,
  suggested_name: Option<String>,
  provider_id: Option<String>,
  account_uuid: Option<String>,
) -> Result<String, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以下载附件".to_string());
  }
  mgr
    .download_media_url_to_downloads(&app, url, suggested_name, provider_id, account_uuid)
    .await
}

#[tauri::command]
async fn sync_group_message_reply(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  group_id: String,
  msg_id: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以同步群聊回复".to_string());
  }
  mgr.sync_group_message_reply(&app, group_id, msg_id).await
}

#[tauri::command]
async fn clear_group_messages(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  group_id: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以清空群聊记录".to_string());
  }
  mgr.clear_group_messages(group_id).await
}

#[tauri::command]
async fn delete_group_messages(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  group_id: String,
  message_ids: Vec<String>,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以删除群聊消息".to_string());
  }
  mgr.delete_group_messages(group_id, message_ids).await
}

#[tauri::command]
async fn clear_local_deleted_items(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以清空本机已删记录".to_string());
  }
  mgr.clear_local_deleted_items().await
}

#[tauri::command]
async fn start_group_new_topic(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  group_id: String,
  keep_shared_context: bool,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以开启新话题".to_string());
  }
  mgr.start_group_new_topic(group_id, keep_shared_context).await
}

#[tauri::command]
async fn update_group_knowledge(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  group_id: String,
  shared_context: String,
  shared_skills: Vec<GroupSharedSkill>,
  member_roles: Vec<GroupMemberRole>,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以保存群聊知识配置".to_string());
  }
  let snap = mgr
    .update_group_knowledge(group_id.clone(), shared_context, shared_skills, member_roles)
    .await?;
  mgr.enqueue_group_upsert_by_id(&app, &group_id).await;
  Ok(snap)
}

#[tauri::command]
async fn append_group_shared_context(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  group_id: String,
  snippet: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以沉淀群聊上下文".to_string());
  }
  let snap = mgr
    .append_group_shared_context(group_id.clone(), snippet)
    .await?;
  mgr.enqueue_group_upsert_by_id(&app, &group_id).await;
  Ok(snap)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn upsert_external_agent(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  id: Option<String>,
  kind: ExternalAgentKind,
  name: String,
  base_url: String,
  api_key: String,
  model: String,
  command: String,
  args: Vec<String>,
  workdir: Option<String>,
  provider_preset: Option<String>,
  supports_vision: Option<bool>,
  enable_computer_use: Option<bool>,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以管理 API / CLI 成员".to_string());
  }
  let res = mgr
    .upsert_external_agent(
      id,
      kind,
      name,
      base_url,
      api_key,
      model,
      command,
      args,
      workdir,
      provider_preset,
      supports_vision,
      enable_computer_use,
    )
    .await?;
  mgr.push_local_host_presence(&app).await;
  Ok(res)
}

#[tauri::command]
async fn fetch_openai_models(
  webview: tauri::Webview,
  base_url: String,
  api_key: String,
) -> Result<Vec<String>, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以拉取模型列表".to_string());
  }
  group_transport::fetch_openai_models(&base_url, &api_key).await
}

#[tauri::command]
async fn check_desktop_control_permissions(
  webview: tauri::Webview,
) -> Result<desktop_tools::DesktopPermissionStatus, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以检查桌面控制权限".to_string());
  }
  Ok(desktop_tools::check_permissions())
}

#[tauri::command]
async fn get_desktop_queue_status(
  webview: tauri::Webview,
) -> Result<desktop_tools::DesktopQueueStatus, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以查看控制队列状态".to_string());
  }
  Ok(desktop_tools::get_desktop_queue_status())
}

#[tauri::command]
async fn open_desktop_permission_settings(
  webview: tauri::Webview,
  kind: String,
) -> Result<(), String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以打开权限设置".to_string());
  }
  desktop_tools::open_permission_settings(&kind)
}

#[tauri::command]
async fn update_computer_use_settings(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  settings: ComputerUseSettings,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以修改桌面控制设置".to_string());
  }
  mgr.update_computer_use_settings(&app, settings).await
}

#[tauri::command]
async fn stop_desktop_control(
  app: AppHandle,
  webview: tauri::Webview,
) -> Result<(), String> {
  use tauri::Emitter;

  if webview.label() != "manager" {
    return Err("仅账号管理页可以停止桌面控制".to_string());
  }
  desktop_tools::trigger_emergency_stop();
  let _ = app.emit(
    "desktop-control-progress",
    desktop_tools::DesktopControlProgress {
      active: false,
      step: 0,
      max_steps: 0,
      action: "已手动停止".to_string(),
      target_name: String::new(),
    },
  );
  Ok(())
}

#[tauri::command]
async fn resolve_desktop_approval(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  approval_id: String,
  decision: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以处理桌面控制审批".to_string());
  }
  mgr
    .resolve_desktop_approval_by_id(&app, &approval_id, &decision)
    .await
}

#[tauri::command]
async fn delete_external_agent(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  id: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以删除 API / CLI 成员".to_string());
  }
  let res = mgr.delete_external_agent(id).await?;
  mgr.push_local_host_presence(&app).await;
  Ok(res)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn update_group_workflow(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  group_id: String,
  workflow_mode: GroupWorkflowMode,
  max_relay_hops: u8,
  commander: Option<AccountKey>,
  cross_member_context: Option<bool>,
  allow_relay_return: Option<bool>,
  max_revisits_per_member: Option<u8>,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以修改协作模式".to_string());
  }
  mgr
    .update_group_workflow(
      group_id,
      workflow_mode,
      max_relay_hops,
      commander,
      cross_member_context,
      allow_relay_return,
      max_revisits_per_member,
    )
    .await
}

#[tauri::command]
async fn stop_group_relay(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  group_id: String,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以停止群聊接力".to_string());
  }
  mgr.stop_group_relay(&app, group_id).await
}

#[tauri::command]
async fn reset_group_thread_binding(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  group_id: String,
  member: AccountKey,
) -> Result<ManagerSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以重置成员绑定会话".to_string());
  }
  mgr.reset_group_thread_binding(group_id, member).await
}

#[tauri::command]
async fn get_site_adapters(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
) -> Result<SiteAdaptersSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以查看站点适配规则".to_string());
  }
  Ok(mgr.get_site_adapters().await)
}

#[tauri::command]
async fn save_site_adapter_overrides(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  raw_json: String,
) -> Result<SiteAdaptersSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以保存站点适配规则".to_string());
  }
  mgr.save_site_adapter_overrides(raw_json).await
}

#[tauri::command]
async fn reset_site_adapter_overrides(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
) -> Result<SiteAdaptersSnapshot, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以重置站点适配规则".to_string());
  }
  mgr.reset_site_adapter_overrides().await
}

#[tauri::command]
async fn check_for_updates(app: AppHandle) -> Result<UpdateCheckResult, String> {
  updater::check_for_updates(&app).await
}

#[tauri::command]
async fn download_and_install_update(
  app: AppHandle,
  request: InstallUpdateRequest,
) -> Result<InstallUpdateOutcome, String> {
  updater::download_and_install_update(&app, request).await
}

#[tauri::command]
async fn open_external_url(app: AppHandle, url: String) -> Result<(), String> {
  #[cfg(target_os = "ios")]
  {
    let _ = (&app, &url);
    return Err(platform::IOS_PROTOCOL_ONLY_MESSAGE.to_string());
  }
  updater::open_external_url(&app, &url).await
}

#[tauri::command]
async fn get_community_qr(force: Option<bool>) -> Result<updater::CommunityQrInfo, String> {
  updater::fetch_community_qr(force.unwrap_or(false)).await
}

#[tauri::command]
async fn get_special_thanks(force: Option<bool>) -> Result<updater::SpecialThanksInfo, String> {
  updater::fetch_special_thanks(force.unwrap_or(false)).await
}

#[tauri::command]
async fn check_fp_kernel_status() -> Result<fp_browser::FpKernelStatus, String> {
  Ok(fp_browser::check_kernel_status())
}

#[tauri::command]
async fn install_fp_kernel(app: AppHandle) -> Result<fp_browser::FpKernelStatus, String> {
  fp_browser::install_kernel(&app).await
}

/// v31.5（需求 7）：检查 Moltskin-Browser 最新 Release 是否有更新的 Windows 独立内核资产（只读，不自动下载）。
#[tauri::command]
async fn check_fp_kernel_update(
  webview: tauri::Webview,
) -> Result<fp_browser::FpKernelUpdateInfo, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以检查内核更新".to_string());
  }
  fp_browser::check_kernel_update().await
}

/// v31.5（需求 7）：用户确认后下载并安装指定版本的官方内核 zip（仅允许官方 Moltskin-Browser Release 资产）。
#[tauri::command]
async fn install_fp_kernel_update(
  app: AppHandle,
  webview: tauri::Webview,
  download_url: String,
  asset_name: String,
  sha256: Option<String>,
) -> Result<fp_browser::FpKernelStatus, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以安装内核更新".to_string());
  }
  fp_browser::install_kernel_update(&app, &download_url, &asset_name, sha256.as_deref()).await
}

/// v26：手动导入本地已下载的 Moltskin 159.0.8154.59 Windows x64 v115 zip 兜底安装。
/// 弹出系统文件选择器（仅过滤 .zip），用户取消时返回 Ok(None)。
#[tauri::command]
async fn import_fp_kernel_zip(
  app: AppHandle,
  webview: tauri::Webview,
) -> Result<Option<fp_browser::FpKernelStatus>, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以导入指纹内核压缩包".to_string());
  }
  #[cfg(desktop)]
  {
    use tauri_plugin_dialog::DialogExt;

    let (sender, receiver) = tokio::sync::oneshot::channel();
    app
      .dialog()
      .file()
      .set_parent(&webview.window())
      .add_filter("指纹内核 zip", &["zip"])
      .pick_file(move |path| {
        let _ = sender.send(path);
      });
    let picked = receiver
      .await
      .map_err(|_| "无法打开文件选择器".to_string())?;
    let Some(file_path) = picked else {
      return Ok(None);
    };
    let path = file_path.into_path().map_err(|e| e.to_string())?;
    fp_browser::install_kernel_from_zip(&app, &path)
      .await
      .map(Some)
  }
  #[cfg(not(desktop))]
  {
    let _ = app;
    Err("当前平台不支持导入指纹内核压缩包".to_string())
  }
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FpAccountStateInfo {
  pub uuid: String,
  pub seed: u32,
  pub custom_seed: bool,
  pub detached: bool,
  pub running: bool,
}

#[tauri::command]
async fn get_fp_account_state(
  mgr: State<'_, Arc<SessionManager>>,
  uuid: String,
  auth: Option<bool>,
) -> Result<FpAccountStateInfo, String> {
  let clean = uuid.trim().to_string();
  if clean.is_empty() {
    return Err("缺少账号 UUID".to_string());
  }
  let profile_dir = mgr.app_data_dir().await.join("profiles").join(&clean);
  // v11：auth=true 时查询该账号协议外部授权窗口（键 auth:<uuid>）的弹出/运行状态，
  // 指纹种子仍读同一账号资料目录的 .fp_seed_override，与账号网页显示一致。
  let running_key = if auth.unwrap_or(false) {
    fp_browser::auth_instance_key(&clean)
  } else {
    clean.clone()
  };
  Ok(FpAccountStateInfo {
    uuid: clean.clone(),
    seed: fp_browser::resolve_seed(&clean, &profile_dir),
    custom_seed: fp_browser::read_seed_override(&profile_dir).is_some(),
    detached: fp_browser::is_detached(&running_key),
    running: fp_browser::is_running(&running_key),
  })
}

#[tauri::command]
async fn rotate_fp_seed(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  provider_id: String,
  uuid: String,
  auth_only: Option<bool>,
) -> Result<u32, String> {
  let clean = uuid.trim().to_string();
  if clean.is_empty() {
    return Err("缺少账号 UUID".to_string());
  }
  let profile_dir = mgr.app_data_dir().await.join("profiles").join(&clean);
  let new_seed = fp_browser::rotate_seed(&clean, &profile_dir)?;
  // v11：协议授权页顶栏的「换新指纹」只换种子并关闭旧授权窗口，不重载账号本身；
  // 前端随后重新调用对应的授权登录命令，就会以新种子重开内嵌授权窗口。
  if auth_only.unwrap_or(false) {
    return Ok(new_seed);
  }
  let mgr_arc = mgr.inner().clone();
  match mgr_arc.reload_account(&app, &provider_id, &clean).await {
    Ok(_) => Ok(new_seed),
    Err(err) => Err(format!(
      "新指纹 FP #{new_seed} 已保存，但重启指纹浏览器失败：{err}"
    )),
  }
}

#[tauri::command]
async fn set_fp_detached(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  uuid: String,
  provider_id: Option<String>,
  detached: bool,
  auth: Option<bool>,
) -> Result<bool, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以切换指纹窗口模式".to_string());
  }
  let clean = uuid.trim().to_string();
  if clean.is_empty() {
    return Err("缺少账号 UUID".to_string());
  }
  // v11：协议账号外部授权窗口（键 auth:<uuid>）的弹出/收回贴靠。
  // v31.5（需求 9）：与普通账号一致走纯原生大窗重拉路径（优雅关闭旧窗口后以普通浏览器大窗
  // 重新拉起，同一资料目录 / FP # 种子 / 代理 / 授权 URL），不再对 `--app=` 小窗就地改样式。
  if auth.unwrap_or(false) {
    return fp_browser::reload_auth_window(&app, &clean, detached).await;
  }
  // v31.2：普通账号「弹出大窗」彻底改为纯原生内核大窗：
  //  1) 弹出：记录当前单屏/分屏格 → 优雅 WM_CLOSE 关闭旧贴靠实例（等待 Cookie 落盘）→
  //     用同一 fp-chromium 资料目录 / FP # 种子 / 代理 / TZ 时区 / Cookie，以 100% 原生方式重拉
  //     （不挂 CREATE_SUSPENDED、不挂 WinEvent 隐藏钩子、不 SetWindowRgn、不 WS_POPUP、不设 owner）；
  //  2) 收回：同样优雅 WM_CLOSE 关闭纯原生大窗 → 按普通贴靠流程重拉并自动贴回原单屏 / 2/4 分屏格。
  //  未运行时点击也支持：登记目标模式后直接重拉。
  let _ = &provider_id;
  let running = fp_browser::is_running(&clean);
  let native_now = fp_browser::is_native_window(&clean);
  if running && native_now && detached {
    return Ok(true);
  }
  if running && !detached && !native_now && fp_browser::is_detached(&clean) {
    // 兼容旧式就地弹出（例如其它旧路径）：保持原有收回贴靠逻辑。
    return fp_browser::set_detached(&clean, false);
  }
  if detached {
    fp_browser::prepare_native_detach(&clean);
  } else {
    fp_browser::prepare_redock(&clean);
  }
  match fp_browser::reload_fp_account(&app, &clean).await {
    Ok(()) => Ok(detached),
    Err(err) => {
      fp_browser::clear_pending_detached(&clean);
      fp_browser::clear_pending_native(&clean);
      Err(format!("切换指纹窗口模式失败：{err}"))
    }
  }
}

#[derive(Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FpSplitSlotArg {
  #[serde(default)]
  pub uuid: String,
  #[serde(default)]
  pub x: Option<f64>,
  #[serde(default)]
  pub y: Option<f64>,
  #[serde(default)]
  pub width: Option<f64>,
  #[serde(default)]
  pub height: Option<f64>,
}

/// 右侧舞台「单窗 / 2 分屏 / 4 宫格」布局：前端把每个可见格子的 `.wx-split-hole`
/// getBoundingClientRect() 物理（CSS）矩形与视口宽高同步给后端，由 fp_browser 轮询线程
/// 换算为主窗口客户区物理像素，让多个 fingerprint-chromium 实例各自裁剪贴靠到自己的格子里。
#[tauri::command]
async fn set_fp_split_layout(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  mode: u32,
  view_w: f64,
  view_h: f64,
  slots: Vec<FpSplitSlotArg>,
  pinned_uuids: Option<Vec<String>>,
  single_uuid: Option<String>,
  single_x: Option<f64>,
  single_y: Option<f64>,
  single_width: Option<f64>,
  single_height: Option<f64>,
) -> Result<(), String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以切换分屏布局".to_string());
  }
  let converted = slots
    .into_iter()
    .filter(|s| !s.uuid.trim().is_empty())
    .map(|s| {
      let rect = match (s.x, s.y, s.width, s.height) {
        (Some(x), Some(y), Some(w), Some(h)) => Some((x, y, w, h)),
        _ => None,
      };
      (s.uuid.trim().to_string(), rect)
    })
    .collect();
  // v11：单窗可视矩形（.wx-webview-mount-hole 实测，CSS 像素）随同一份布局一起上报，
  // 与分屏模式切换原子生效，避免两条命令竞态造成贴靠矩形滞后。
  let single = single_uuid.and_then(|u| {
    let clean = u.trim().to_string();
    if clean.is_empty() {
      return None;
    }
    let rect = match (single_x, single_y, single_width, single_height) {
      (Some(x), Some(y), Some(w), Some(h)) => Some((x, y, w, h)),
      _ => None,
    };
    Some((clean, rect))
  });
  fp_browser::set_split_layout(
    mode,
    view_w,
    view_h,
    converted,
    single,
    pinned_uuids.unwrap_or_default(),
  );
  // v28（问题 #7）：替换分屏格 / 缩小分屏（4→2 / 2→1） / 切换布局后，立即关闭非主屏的 warm_pool WebView2 条目。
  let mgr_arc = mgr.inner().clone();
  let app_c = app.clone();
  tauri::async_runtime::spawn(async move {
    mgr_arc.sweep_inactive_warm_entries(&app_c).await;
  });
  Ok(())
}

/// v11：协议账号（Cue/Hark/Dot/Gemini 等）外部 OAuth 授权窗口的前端舞台矩形（CSS 像素）。
/// 前端授权等待页面每次 render / resize / 切换账号时调用；visible=false 时隐藏该授权窗口。
#[tauri::command]
async fn set_fp_auth_view(
  webview: tauri::Webview,
  uuid: String,
  visible: bool,
  x: Option<f64>,
  y: Option<f64>,
  width: Option<f64>,
  height: Option<f64>,
  view_w: Option<f64>,
  view_h: Option<f64>,
) -> Result<(), String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以同步授权窗口位置".to_string());
  }
  let rect = match (x, y, width, height) {
    (Some(x), Some(y), Some(w), Some(h)) => Some((x, y, w, h)),
    _ => None,
  };
  fp_browser::set_auth_view(
    uuid.trim(),
    visible,
    rect,
    (view_w.unwrap_or(0.0), view_h.unwrap_or(0.0)),
  );
  Ok(())
}

/// 分屏多开 / 切回网页模式：确保指定账号的 fingerprint-chromium 正在运行且已显示。
/// `singleScreen = true` 表示单屏切回网页模式（宽屏单屏保持零 CDP；分屏格调用不传，默认总是带 CDP）。
#[tauri::command]
async fn ensure_fp_account_running(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  provider_id: String,
  uuid: String,
  single_screen: Option<bool>,
) -> Result<bool, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以拉起分屏指纹浏览器".to_string());
  }
  #[cfg(target_os = "ios")]
  {
    let _ = (&app, &provider_id, &uuid, &single_screen);
    return Err(platform::IOS_PROTOCOL_ONLY_MESSAGE.to_string());
  }
  let clean = uuid.trim().to_string();
  if clean.is_empty() {
    return Err("缺少账号 UUID".to_string());
  }
  let mgr_arc = mgr.inner().clone();
  mgr_arc
    .ensure_fp_account_running(&app, provider_id.trim(), &clean, single_screen.unwrap_or(false))
    .await
}

#[tauri::command]
async fn sleep_fp_account(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  uuid: String,
  release_single: Option<bool>,
) -> Result<bool, String> {
  let clean = uuid.trim().to_string();
  let was_running = fp_browser::sleep_account(&clean)?;
  // v30（问题 #5）：单屏点「休眠释放」→ 释放进程后把当前单屏舞台清空为未选账号白板
  // （只清 active_slot/底板，不删账号数据、不清 Cookie/登录态；重点左侧账号即可重新拉起）。
  #[cfg(desktop)]
  if release_single.unwrap_or(false) {
    mgr.release_single_screen_after_sleep(&app, &clean).await?;
  }
  #[cfg(not(desktop))]
  let _ = (release_single, &app);
  Ok(was_running)
}

/// v30（问题 #7）：一键清缓存——只按严格白名单删除各账号 fp-chromium 下的可重建缓存/组件目录，
/// 绝不碰 Cookies / Local Storage / IndexedDB / Preferences / Login Data / FP # 种子。
#[tauri::command]
async fn clear_fp_browser_cache(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
) -> Result<fp_browser::FpCacheClearResult, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以清理缓存".to_string());
  }
  let app_data_dir = mgr.app_data_dir().await;
  Ok(fp_browser::clear_fp_browser_cache(&app_data_dir))
}

/// v30（问题 #8）：动态扫描旧内核目录（保留当前在用内核与全部指纹/Cookie/配置）。
#[tauri::command]
async fn scan_old_fp_kernels(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
) -> Result<fp_browser::OldKernelScan, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以扫描旧内核".to_string());
  }
  let app_data_dir = mgr.app_data_dir().await;
  // v38（H3）：递归统计旧内核目录大小很重，放到 spawn_blocking，不堵 tokio 工作线程。
  tokio::task::spawn_blocking(move || fp_browser::scan_old_fp_kernels(&app_data_dir))
    .await
    .map_err(|e| format!("扫描旧内核失败: {e}"))
}

/// v30（问题 #8）：一键清理旧内核（动态白名单；硬红线保护当前内核与当前数据目录）。
#[tauri::command]
async fn remove_old_fp_kernels(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
) -> Result<fp_browser::OldKernelRemoveResult, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以清理旧内核".to_string());
  }
  let app_data_dir = mgr.app_data_dir().await;
  Ok(fp_browser::remove_old_fp_kernels(&app_data_dir))
}

/// v31.17：「切换 / 替换内核」——列出本机已安装的全部指纹内核（版本、当前使用/运行中状态）。
#[tauri::command]
async fn list_fp_kernels(webview: tauri::Webview) -> Result<fp_browser::InstalledKernelList, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以查看已安装内核".to_string());
  }
  // v38（H3）：枚举 %LOCALAPPDATA% 并对每个内核目录递归统计体积很重，放到 spawn_blocking。
  tokio::task::spawn_blocking(fp_browser::list_installed_fp_kernels)
    .await
    .map_err(|e| format!("读取已安装内核失败: {e}"))
}

/// v31.17：一键切换当前使用的指纹内核（只持久化选择，绝不动账号资料/Cookie/代理/时区/FP # 种子）。
#[tauri::command]
async fn switch_fp_kernel(
  webview: tauri::Webview,
  path: String,
) -> Result<fp_browser::InstalledKernelList, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以切换指纹内核".to_string());
  }
  fp_browser::switch_fp_kernel(&path)
}

/// v33.1：读取「默认窗口位置与大小」全局配置（`%APPDATA%\com.commandroom.app\fp_window_layout.json`）。
#[tauri::command]
async fn get_fp_window_layout_pref() -> Result<fp_browser::FpWindowLayoutPref, String> {
  Ok(fp_browser::read_fp_window_layout_pref())
}

/// v33.1：保存「默认窗口位置与大小」全局配置（只写 fp_window_layout.json，绝不动账号资料）。
#[tauri::command]
async fn set_fp_window_layout_pref(
  webview: tauri::Webview,
  pref: fp_browser::FpWindowLayoutPref,
) -> Result<fp_browser::FpWindowLayoutPref, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以修改窗口位置与大小设置".to_string());
  }
  fp_browser::write_fp_window_layout_pref(pref)
}

/// v36.1：读取「设置 → 手机指纹内核」集中配置（fp_mobile_kernel.json；未保存过时返回内置 5 套预设）。
#[tauri::command]
async fn get_mobile_kernel_config(
  webview: tauri::Webview,
) -> Result<fp_browser::MobileKernelConfig, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以读取手机指纹内核设置".to_string());
  }
  Ok(fp_browser::read_mobile_kernel_config())
}

/// v36.1：保存「设置 → 手机指纹内核」集中配置（严格校验后写入 fp_mobile_kernel.json，不碰任何账号资料 / 桌面指纹）。
#[tauri::command]
async fn save_mobile_kernel_config(
  webview: tauri::Webview,
  config: fp_browser::MobileKernelConfig,
) -> Result<fp_browser::MobileKernelConfig, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以修改手机指纹内核设置".to_string());
  }
  fp_browser::write_mobile_kernel_config(config)
}

/// v36.1：恢复内置 5 套默认手机预设（4 套官方 + 1 套常用）。
#[tauri::command]
async fn reset_mobile_kernel_config(
  webview: tauri::Webview,
) -> Result<fp_browser::MobileKernelConfig, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以恢复手机指纹内核默认预设".to_string());
  }
  fp_browser::reset_mobile_kernel_config()
}

/// v36.1：纯手动「获取官方推荐」——只在用户点击时联网读取一次 yushui2022/Moltskin-Browser 官方仓库。
#[tauri::command]
async fn fetch_moltskin_official_presets(
  webview: tauri::Webview,
) -> Result<fp_browser::OfficialPresetFetchResult, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以获取官方推荐手机预设".to_string());
  }
  fp_browser::fetch_moltskin_official_presets().await
}

/// v33.1：读取「统一浏览器界面样式」（已保存的点路径配置 + 可读取模板的账号列表）。
#[tauri::command]
async fn get_fp_browser_ui_prefs(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
) -> Result<fp_browser::FpBrowserUiPrefsState, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以读取浏览器界面样式".to_string());
  }
  let app_data_dir = mgr.app_data_dir().await;
  let prefs = fp_browser::read_fp_browser_ui_prefs();
  let accounts = {
    let locked = mgr.inner.lock().await;
    locked
      .store
      .accounts
      .iter()
      .map(|a| {
        let fp_profile = app_data_dir
          .join("profiles")
          .join(&a.uuid)
          .join("fp-chromium");
        let configured = fp_profile.join("Default").join("Preferences").is_file();
        fp_browser::FpUiStyleAccount {
          uuid: a.uuid.clone(),
          name: if a.alias.trim().is_empty() {
            a.provider_id.as_str().to_string()
          } else {
            a.alias.clone()
          },
          configured,
        }
      })
      .collect::<Vec<_>>()
  };
  Ok(fp_browser::FpBrowserUiPrefsState {
    overrides: prefs.overrides,
    accounts,
  })
}

/// v33.1：保存「统一浏览器界面样式」（净化 + 受保护键护栏；被拒键回传前端提示）。
#[tauri::command]
async fn save_fp_browser_ui_prefs(
  webview: tauri::Webview,
  overrides: std::collections::BTreeMap<String, serde_json::Value>,
) -> Result<fp_browser::FpBrowserUiSaveResult, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以保存浏览器界面样式".to_string());
  }
  fp_browser::write_fp_browser_ui_prefs(overrides)
}

/// v33.1：「从任意账号复制样式」——从该账号 `Default/Preferences` 只提取安全的外壳/界面键（点路径）。
#[tauri::command]
async fn extract_fp_browser_ui_template(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  uuid: String,
) -> Result<fp_browser::FpUiTemplateResult, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以读取账号浏览器样式".to_string());
  }
  let clean_uuid = uuid.trim();
  if clean_uuid.is_empty()
    || !clean_uuid
      .chars()
      .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
  {
    return Err("无效的账号标识".to_string());
  }
  let app_data_dir = mgr.app_data_dir().await;
  let fp_profile = app_data_dir
    .join("profiles")
    .join(clean_uuid)
    .join("fp-chromium");
  if !fp_profile.join("Default").join("Preferences").is_file() {
    return Err("该账号还没有打开过浏览器窗口，没有可读取的样式配置".to_string());
  }
  Ok(fp_browser::extract_fp_browser_ui_template_from_profile(
    &fp_profile,
  ))
}

/// v33.1：「保存并应用到全部账号」——把已保存的界面样式深合并写入所有现有账号的 `Default/Preferences`，
/// 并回报哪些账号当前正在运行（窗口关闭/重开后才生效，避免被运行中的 Chrome 覆写回来）。
#[tauri::command]
async fn apply_fp_browser_ui_prefs_to_all(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
) -> Result<fp_browser::FpBrowserUiApplyResult, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以同步浏览器界面样式".to_string());
  }
  let app_data_dir = mgr.app_data_dir().await;
  let prefs = fp_browser::read_fp_browser_ui_prefs();
  let mut res = fp_browser::apply_fp_browser_ui_prefs_to_all(&app_data_dir, &prefs.overrides);
  let running_keys = fp_browser::running_native_window_keys();
  if !running_keys.is_empty() {
    let name_map: std::collections::HashMap<String, String> = {
      let locked = mgr.inner.lock().await;
      locked
        .store
        .accounts
        .iter()
        .map(|a| {
          (
            a.uuid.clone(),
            if a.alias.trim().is_empty() {
              a.provider_id.as_str().to_string()
            } else {
              a.alias.clone()
            },
          )
        })
        .collect()
    };
    res.running = running_keys
      .into_iter()
      .filter_map(|k| {
        if let Some(u) = k.strip_prefix("auth:") {
          let name = name_map
            .get(u)
            .cloned()
            .unwrap_or_else(|| u.to_string());
          Some(format!("{name}（授权登录窗口）"))
        } else {
          name_map.get(&k).cloned()
        }
      })
      .collect();
  }
  Ok(res)
}

/// v33.1：侧栏账号行代理延迟徽标 —— 只读缓存并后台去重低频探测，立即返回（绝不阻塞 UI）。
/// v33.2：`force = Some(true)`（侧栏「立即测速」按钮）跳过 5 分钟缓存，立即对全部账号代理重测一遍。
#[tauri::command]
async fn get_account_proxy_latencies(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  force: Option<bool>,
) -> Result<Vec<session_manager::AccountProxyLatency>, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以读取代理延迟".to_string());
  }
  let mgr_arc = mgr.inner().clone();
  Ok(
    mgr_arc
      .get_account_proxy_latencies(&app, force.unwrap_or(false))
      .await,
  )
}

/// v33.2：侧栏左侧竖条 —— 当前正在运行的独立 Moltskin 浏览器窗口的账号 UUID 列表（只读内存运行表，绝不阻塞）。
#[tauri::command]
async fn list_fp_running_uuids(webview: tauri::Webview) -> Result<Vec<String>, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以读取运行中的浏览器窗口".to_string());
  }
  Ok(fp_browser::running_web_uuids())
}

/// v33.2：把协议聊天的媒体缓存文件拖到 Windows 其他软件（桌面 / 资源管理器 / 微信 / 钉钉 / 网页上传框）。
/// 按原本文件名在 `%TEMP%\\helm-drag\\<随机短目录>\\` 建硬链接（失败则复制），再启动原生 OLE `DoDragDrop`。
#[tauri::command]
async fn start_native_file_drag(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  cache_file: String,
  display_name: Option<String>,
) -> Result<String, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以拖拽文件".to_string());
  }
  let safe = session_manager::safe_media_cache_filename(&cache_file)?;
  let app_data_dir = mgr.app_data_dir().await;
  let src = session_manager::resolve_media_cache_dir_for(&app_data_dir).join(&safe);
  let temp = native_drag::prepare_drag_temp_file(&src, display_name.as_deref())?;
  let temp_str = temp.to_string_lossy().into_owned();
  native_drag::start_ole_file_drag(temp)?;
  // 每次拖出顺手清理过期临时目录（保留最近 10 分钟，防目标程序异步读取中断）。
  native_drag::cleanup_stale_drag_dirs(600);
  Ok(temp_str)
}

/// v33.2：拖拽消息里的纯远程外链文件时，由后端带账号 Cookie / 代理拉进媒体缓存（不阻塞主线程；下好后可秒拖）。
#[tauri::command]
async fn cache_media_url_to_cache(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  url: String,
  suggested_name: Option<String>,
  provider_id: Option<String>,
  account_uuid: Option<String>,
) -> Result<CachedMediaPayload, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以缓存消息文件".to_string());
  }
  let mgr_arc = mgr.inner().clone();
  mgr_arc
    .cache_media_url_for_attach(&app, url, suggested_name, provider_id, account_uuid)
    .await
}

/// v33.2：「协议缓存」面板总览（当前目录、上限、总数量/体积与分类统计）。
#[tauri::command]
async fn get_media_cache_overview(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
) -> Result<session_manager::MediaCacheOverview, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以读取协议缓存".to_string());
  }
  mgr.media_cache_overview().await
}

/// v33.2：「协议缓存」文件明细（filter: all / image / document / other）。
#[tauri::command]
async fn list_media_cache_files(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  filter: Option<String>,
) -> Result<Vec<session_manager::MediaCacheFileItem>, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以读取协议缓存".to_string());
  }
  mgr.list_media_cache_files(filter).await
}

/// v33.2：选择协议缓存文件夹（tauri-plugin-dialog 选目录）。
#[tauri::command]
async fn pick_media_cache_directory(
  app: AppHandle,
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
) -> Result<Option<String>, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以选择协议缓存目录".to_string());
  }
  #[cfg(desktop)]
  {
    use tauri_plugin_dialog::DialogExt;
    let app_data_dir = mgr.app_data_dir().await;
    let current = session_manager::resolve_media_cache_dir_for(&app_data_dir);
    let mut dialog = app.dialog().file().set_parent(&webview.window());
    if current.is_dir() {
      dialog = dialog.set_directory(current);
    } else if let Ok(home) = app.path().home_dir() {
      dialog = dialog.set_directory(home);
    }
    let (sender, receiver) = tokio::sync::oneshot::channel();
    dialog.pick_folder(move |path| {
      let _ = sender.send(path);
    });
    receiver
      .await
      .map_err(|_| "无法打开目录选择器".to_string())?
      .map(|path| {
        path.into_path()
          .map_err(|err| err.to_string())?
          .into_os_string()
          .into_string()
          .map_err(|_| "目录路径包含不支持的字符".to_string())
      })
      .transpose()
  }
  #[cfg(not(desktop))]
  {
    let _ = (app, mgr);
    Err("当前平台不支持选择文件夹".to_string())
  }
}

/// v33.2：切换协议缓存目录（None = 恢复默认）——自动迁移原目录已有缓存文件并持久化。
#[tauri::command]
async fn set_media_cache_directory(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  new_dir: Option<String>,
) -> Result<session_manager::MediaCacheOverview, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以切换协议缓存目录".to_string());
  }
  mgr.set_media_cache_directory(new_dir).await
}

/// v33.2：保存协议缓存容量上限（最大文件数 / 最大总容量 MB），持久化并立即按新上限清理。
#[tauri::command]
async fn update_media_cache_limits(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  max_files: u32,
  max_size_mb: u32,
) -> Result<session_manager::MediaCacheOverview, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以修改协议缓存上限".to_string());
  }
  mgr.update_media_cache_limits(max_files, max_size_mb).await
}

/// v33.2：删除协议缓存中勾选的部分文件。
#[tauri::command]
async fn delete_media_cache_files(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  filenames: Vec<String>,
) -> Result<session_manager::MediaCacheOverview, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以清理协议缓存".to_string());
  }
  mgr.delete_media_cache_files(filenames).await
}

/// v33.2：按分类一键清理协议缓存（image / document / other / all）。
#[tauri::command]
async fn clear_media_cache_category(
  mgr: State<'_, Arc<SessionManager>>,
  webview: tauri::Webview,
  category: String,
) -> Result<session_manager::MediaCacheOverview, String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以清理协议缓存".to_string());
  }
  mgr.clear_media_cache_category(category).await
}

#[tauri::command]
async fn window_control(
  app: AppHandle,
  webview: tauri::Webview,
  action: String,
  direction: Option<String>,
) -> Result<(), String> {
  if webview.label() != "manager" {
    return Err("仅账号管理页可以控制主窗口".to_string());
  }
  #[cfg(desktop)]
  {
    let Some(win) = app.get_window("main") else {
      return Ok(());
    };
    match action.as_str() {
      "start_dragging" => {
        // v32.2：Windows 上改为自投递 WM_NCLBUTTONDOWN（绕开 tao 0.37 的 dragging 门闸）。
        // v32.3（真因修复）：ReleaseCapture 是线程局部的——v32.2 在 tokio 工作线程上调用是 NO-OP，
        // WebView2 仍握着鼠标捕获，拖动/缩放全部无效（“上下的缩放和拖动窗口还是没有用”）。
        // 现改为 app.run_on_main_thread 把整个 ReleaseCapture + GetCursorPos/GetAsyncKeyState +
        // PostMessageW 派发回拥有主窗口的 Win32 UI 主线程执行。
        #[cfg(target_os = "windows")]
        {
          let hwnd = win.hwnd().map_err(|e| format!("窗口拖拽失败: {e}"))?;
          let hwnd_raw = hwnd.0 as isize;
          let (tx, rx) = std::sync::mpsc::channel::<Result<(), String>>();
          app
            .run_on_main_thread(move || {
              let _ = tx.send(fp_browser::os_begin_window_move(hwnd_raw));
            })
            .map_err(|e| format!("窗口拖拽失败: {e}"))?;
          match rx.recv_timeout(std::time::Duration::from_millis(800)) {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(e),
            Err(_) => {}
          }
        }
        #[cfg(not(target_os = "windows"))]
        {
          win.start_dragging().map_err(|e| format!("窗口拖拽失败: {e}"))?;
        }
      }
      "start_resize" | "resize_begin" => {
        // v32.3：tao 无边框窗口剥掉了 WS_THICKFRAME，Win10/11 会直接忽略 WM_NCLBUTTONDOWN(HT*)
        // 的系统缩放请求（箭头出来但拖不动）。改为自定义缩放：begin 记下窗口矩形与起始光标，
        // step 按光标位移直接 SetWindowPos（不改窗口样式/不加边框，保持无边框圆角外观）。
        #[cfg(target_os = "windows")]
        {
          let hwnd = win.hwnd().map_err(|e| format!("窗口缩放失败: {e}"))?;
          fp_browser::os_resize_begin(hwnd.0 as isize, direction.as_deref().unwrap_or(""))?;
        }
        #[cfg(not(target_os = "windows"))]
        {
          let _ = &win;
          let _ = &direction;
        }
      }
      "resize_step" => {
        #[cfg(target_os = "windows")]
        {
          fp_browser::os_resize_step()?;
        }
      }
      "resize_end" => {
        #[cfg(target_os = "windows")]
        {
          fp_browser::os_resize_end()?;
        }
      }
      "minimize" => {
        win.minimize().map_err(|e| format!("最小化失败: {e}"))?;
      }
      "toggle_maximize" => {
        let max = win.is_maximized().unwrap_or(false);
        if max {
          win.unmaximize().map_err(|e| format!("还原窗口失败: {e}"))?;
        } else {
          win.maximize().map_err(|e| format!("最大化失败: {e}"))?;
        }
      }
      "close" => {
        win.close().map_err(|e| format!("关闭窗口失败: {e}"))?;
      }
      _ => {}
    }
  }
  #[cfg(not(desktop))]
  let _ = (app, action, direction);
  Ok(())
}

#[cfg(desktop)]
fn resolve_default_app_data_dir() -> Option<std::path::PathBuf> {
  #[cfg(target_os = "macos")]
  {
    return std::env::var_os("HOME").map(|home| {
      std::path::PathBuf::from(home)
        .join("Library")
        .join("Application Support")
        .join("com.commandroom.app")
    });
  }
  #[cfg(windows)]
  {
    return std::env::var_os("APPDATA")
      .map(|appdata| std::path::PathBuf::from(appdata).join("com.commandroom.app"));
  }
  #[cfg(all(not(target_os = "macos"), not(windows)))]
  {
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
      return Some(std::path::PathBuf::from(xdg).join("com.commandroom.app"));
    }
    std::env::var_os("HOME").map(|home| {
      std::path::PathBuf::from(home)
        .join(".local")
        .join("share")
        .join("com.commandroom.app")
    })
  }
}

#[cfg(desktop)]
fn extract_cue_callback_arg<I, S>(args: I) -> Option<String>
where
  I: IntoIterator<Item = S>,
  S: AsRef<str>,
{
  let mut iter = args.into_iter();
  while let Some(arg) = iter.next() {
    let s = arg.as_ref().trim();
    if s == "--cue-callback" {
      if let Some(next) = iter.next() {
        let val = next.as_ref().trim();
        if !val.is_empty() {
          return Some(val.to_string());
        }
      }
    } else if s.starts_with("cuedev://") || s.starts_with("cue://") {
      return Some(s.to_string());
    }
  }
  None
}

#[cfg(desktop)]
fn try_forward_cue_callback_from_cli() -> bool {
  use std::io::{Read, Write};

  let Some(raw_url) = extract_cue_callback_arg(std::env::args().skip(1)) else {
    return false;
  };
  let Some(app_data_dir) = resolve_default_app_data_dir() else {
    return true;
  };
  let Ok(port_raw) = std::fs::read_to_string(app_data_dir.join("cue-callback-port")) else {
    return true;
  };
  let Ok(port) = port_raw.trim().parse::<u16>() else {
    return true;
  };
  let query = url::form_urlencoded::Serializer::new(String::new())
    .append_pair("url", &raw_url)
    .finish();
  let mut stream_opt = std::net::TcpStream::connect(("127.0.0.1", port)).ok();
  if stream_opt.is_none() {
    std::thread::sleep(std::time::Duration::from_millis(150));
    stream_opt = std::net::TcpStream::connect(("127.0.0.1", port)).ok();
  }
  if let Some(mut stream) = stream_opt {
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(3)));
    let req = format!(
      "GET /cue-callback?{query} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n"
    );
    let _ = stream.write_all(req.as_bytes());
    let _ = stream.flush();
    let _ = stream.shutdown(std::net::Shutdown::Write);
    let mut resp = [0u8; 256];
    let _ = stream.read(&mut resp);
  }
  true
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
  let _ = rustls::crypto::ring::default_provider().install_default();
  #[cfg(desktop)]
  if try_forward_cue_callback_from_cli() {
    return;
  }

  let _tokio_runtime = tokio::runtime::Builder::new_multi_thread()
    .enable_all()
    .thread_stack_size(8 * 1024 * 1024)
    .build()
    .ok()
    .inspect(|rt| {
      tauri::async_runtime::set(rt.handle().clone());
    });

  let builder = tauri::Builder::default();

  #[cfg(desktop)]
  let builder = builder.plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
    if let Some(cb_url) = extract_cue_callback_arg(args.iter().map(|s| s.as_str())) {
      if let Some(mgr) = app.try_state::<Arc<SessionManager>>() {
        let mgr_cb = Arc::clone(&mgr);
        let app_cb = app.clone();
        tauri::async_runtime::spawn(async move {
          mgr_cb.handle_cue_desktop_callback(&app_cb, &cb_url).await;
        });
      }
    }
    if let Some(win) = app.get_window("main") {
      let _ = win.unminimize();
      let _ = win.show();
      let _ = win.set_focus();
    }
  }));

  let builder = builder.plugin(tauri_plugin_notification::init());

  #[cfg(desktop)]
  let builder = builder
    .plugin(tauri_plugin_global_shortcut::Builder::new().build())
    .plugin(tauri_plugin_dialog::init());

  #[cfg(mobile)]
  let builder = builder.plugin(platform::mobile::init());

  let builder = extensions::register_plugins(builder);

  builder
    .setup(|app| {
      let app_data_dir = app.path().app_data_dir()?;
      // v33.2：启动时清理过期的 `%TEMP%\\helm-drag\\` 拖出临时目录（保留最近 10 分钟，防异步读取中断）。
      native_drag::cleanup_stale_drag_dirs(600);
      let session_mgr = Arc::new(SessionManager::new(app_data_dir));
      app.manage(Arc::clone(&session_mgr));

      #[cfg(desktop)]
      {
        use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
        use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

        let toggle_item = MenuItem::with_id(app, "tray_toggle", "显示 / 隐藏窗口", true, None::<&str>)?;
        let sep_item = PredefinedMenuItem::separator(app)?;
        let quit_item = MenuItem::with_id(app, "tray_quit", "退出 Alan", true, None::<&str>)?;
        let tray_menu = Menu::with_items(app, &[&toggle_item, &sep_item, &quit_item])?;
        let tray_icon = match app.default_window_icon().cloned() {
          Some(icon) => icon,
          None => tauri::image::Image::from_bytes(include_bytes!("../icons/32x32.png"))?,
        };
        let _tray = TrayIconBuilder::with_id("main-tray")
          .icon(tray_icon)
          .menu(&tray_menu)
          .tooltip("Alan · AI 助手账号切换器")
          .show_menu_on_left_click(false)
          .on_menu_event(|app_handle, event| match event.id().as_ref() {
            "tray_toggle" => SessionManager::toggle_main_window(app_handle),
            "tray_quit" => {
              QUIT_REQUESTED.store(true, Ordering::SeqCst);
              app_handle.exit(0);
            }
            _ => {}
          })
          .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
              button: MouseButton::Left,
              button_state: MouseButtonState::Up,
              ..
            } = event
            {
              SessionManager::toggle_main_window(tray.app_handle());
            }
          })
          .build(app)?;
        app.manage(TrayItems {
          toggle: toggle_item,
          quit: quit_item,
        });
        SessionManager::register_desktop_stop_shortcut(app.handle());

        // v31.1：默认启动窗口按当前显示器工作区自适应缩小（尤其高度），居中不顶任务栏；
        // 并恢复上次退出时记住的窗口大小/位置（clamp 到当前显示器工作区以内）。
        let win_state_dir = app.path().app_data_dir()?;
        let (win_pos, win_size) = compute_main_window_geometry(app, &win_state_dir);
        let main_window_builder = tauri::window::WindowBuilder::new(app, "main")
          .title(APP_TITLE)
          .inner_size(win_size.0, win_size.1)
          .position(win_pos.0, win_pos.1)
          .min_inner_size(480.0, 400.0);
        #[cfg(target_os = "macos")]
        let main_window_builder = main_window_builder
          .title_bar_style(tauri::TitleBarStyle::Overlay)
          .hidden_title(true);
        #[cfg(windows)]
        let main_window_builder = main_window_builder.decorations(false);
        let main_window = main_window_builder.build()?;
        // v33.0：启动即安装主窗口子类化 —— 鼠标悬停右上角「□」返回 HTMAXBUTTON，Win11 原生弹出 Snap Layouts 分屏布局框
        // （不依赖先打开浏览器窗口）。
        #[cfg(windows)]
        if let Ok(main_hwnd) = main_window.hwnd() {
          fp_browser::ensure_main_subclass(main_hwnd.0 as isize);
        }
        let initial_zoom = session_mgr.ui_zoom_factor();
        #[cfg(target_os = "macos")]
        platform::position_macos_traffic_lights(
          &main_window,
          28.0 * initial_zoom,
          39.0 * initial_zoom,
        );

        #[cfg(windows)]
        let win_wv_base_dir = app
          .path()
          .app_local_data_dir()
          .or_else(|_| app.path().app_data_dir())?;
        #[cfg(windows)]
        let win_use_sw = platform::windows_manager_should_use_sw_render(&win_wv_base_dir);
        #[cfg(windows)]
        let win_sw_flag_path = platform::windows_manager_sw_flag_path(&win_wv_base_dir);

        let build_manager_wv = |#[allow(unused_variables)] sw_mode: bool| {
          let builder =
            tauri::webview::WebviewBuilder::new("manager", tauri::WebviewUrl::App("index.html".into()))
              .disable_drag_drop_handler()
              .on_navigation(|url| {
                url.as_str() == "about:blank"
                  || url.scheme() == "tauri"
                  || url.domain() == Some("tauri.localhost")
                  || (cfg!(dev) && url.host_str() == Some("localhost"))
              });
          #[cfg(windows)]
          let builder = {
            let args = platform::windows_manager_webview_args(sw_mode);
            if sw_mode {
              let wv_dir = win_wv_base_dir.join("manager-webview2-safe");
              let _ = std::fs::create_dir_all(&wv_dir);
              builder.data_directory(wv_dir).additional_browser_args(&args)
            } else {
              builder.additional_browser_args(&args)
            }
          };
          builder
        };

        #[cfg(windows)]
        let init_child_size: tauri::Size = main_window
          .inner_size()
          .ok()
          .filter(|s| s.width > 0 && s.height > 0)
          .map(Into::into)
          .unwrap_or_else(|| tauri::LogicalSize::new(1240.0, 800.0).into());

        #[cfg(windows)]
        let (win_in_sw, _manager_wv) = match main_window.add_child(
          build_manager_wv(win_use_sw),
          tauri::PhysicalPosition::new(0, 0),
          init_child_size,
        ) {
          Ok(wv) => (win_use_sw, wv),
          Err(_) if !win_use_sw => {
            // v38（H6）：只记录一次崩溃计数（连续 2 次才在下一次启动降级软件渲染）。
            platform::bump_windows_manager_sw_flag(&win_sw_flag_path);
            (
              true,
              main_window.add_child(
                build_manager_wv(true),
                tauri::PhysicalPosition::new(0, 0),
                init_child_size,
              )?,
            )
          }
          Err(err) => return Err(err.into()),
        };
        #[cfg(not(windows))]
        let _manager_wv = main_window.add_child(
          build_manager_wv(false),
          tauri::LogicalPosition::new(0.0, 0.0),
          tauri::LogicalSize::new(1240.0, 800.0),
        )?;
        #[cfg(windows)]
        {
          platform::lock_windows_manager_webview_zoom(&_manager_wv, initial_zoom);
          platform::attach_windows_manager_recovery(&_manager_wv, win_sw_flag_path.clone());
          let app_wd = app.handle().clone();
          let mgr_wd = Arc::clone(&session_mgr);
          let wv_base_wd = win_wv_base_dir.clone();
          let sw_flag_wd = win_sw_flag_path.clone();
          tauri::async_runtime::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            if MANAGER_UI_MOUNTED.load(Ordering::SeqCst) {
              return;
            }
            mgr_wd.recompute_desktop_bounds(&app_wd).await;
            if let Some(wv) = app_wd.get_webview("manager") {
              platform::force_show_and_reload_windows_webview(&wv);
            }
            tokio::time::sleep(std::time::Duration::from_secs(6)).await;
            if MANAGER_UI_MOUNTED.load(Ordering::SeqCst) || win_in_sw {
              return;
            }
            platform::bump_windows_manager_sw_flag(&sw_flag_wd);
            if let Some(old_wv) = app_wd.get_webview("manager") {
              let _ = old_wv.close();
            }
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            let Some(win) = app_wd.get_window("main") else {
              return;
            };
            let size: tauri::Size = win
              .inner_size()
              .ok()
              .filter(|s| s.width > 0 && s.height > 0)
              .map(Into::into)
              .unwrap_or_else(|| tauri::LogicalSize::new(1240.0, 800.0).into());
            let safe_dir = wv_base_wd.join("manager-webview2-safe");
            let _ = std::fs::create_dir_all(&safe_dir);
            let safe_args = platform::windows_manager_webview_args(true);
            let safe_builder =
              tauri::webview::WebviewBuilder::new("manager", tauri::WebviewUrl::App("index.html".into()))
                .disable_drag_drop_handler()
                .data_directory(safe_dir)
                .additional_browser_args(&safe_args)
                .on_navigation(|url| {
                  url.as_str() == "about:blank"
                    || url.scheme() == "tauri"
                    || url.domain() == Some("tauri.localhost")
                    || (cfg!(dev) && url.host_str() == Some("localhost"))
                });
            if let Ok(new_wv) = win.add_child(
              safe_builder,
              tauri::PhysicalPosition::new(0, 0),
              size,
            ) {
              platform::lock_windows_manager_webview_zoom(&new_wv, mgr_wd.ui_zoom_factor());
              platform::attach_windows_manager_recovery(&new_wv, sw_flag_wd);
              mgr_wd.recompute_desktop_bounds(&app_wd).await;
            }
          });
        }
        #[cfg(not(windows))]
        let _ = _manager_wv.set_zoom(initial_zoom);

        let app_for_resize = app.handle().clone();
        let mgr_for_resize = Arc::clone(&session_mgr);
        let resize_seq = Arc::new(std::sync::atomic::AtomicU64::new(0));
        // v31.1：窗口尺寸/位置记忆的轻节流时间戳（≤ 700ms 写一次磁盘）。
        let win_state_save_at_closure: Arc<std::sync::Mutex<Option<std::time::Instant>>> =
          Arc::new(std::sync::Mutex::new(None));
        main_window.on_window_event(move |event| match event {
          tauri::WindowEvent::Moved(_) => {
            // v31.1：窗口拖动后轻节流保存位置/尺寸。
            let now = std::time::Instant::now();
            let due = win_state_save_at_closure
              .lock()
              .map(|g| {
                g.map(|t| now.duration_since(t) >= std::time::Duration::from_millis(700))
                  .unwrap_or(true)
              })
              .unwrap_or(false);
            if due {
              if let Ok(mut g) = win_state_save_at_closure.lock() {
                *g = Some(now);
              }
              if let (Some(win), Ok(dir)) =
                (app_for_resize.get_window("main"), app_for_resize.path().app_data_dir())
              {
                save_main_window_state_now(&win, &dir);
              }
            }
          }
          tauri::WindowEvent::Resized(_)
          | tauri::WindowEvent::ScaleFactorChanged { .. } => {
            // v31.1：窗口尺寸变化后轻节流保存位置/尺寸（≤ 700ms 一次）。
            let now = std::time::Instant::now();
            let due = win_state_save_at_closure
              .lock()
              .map(|g| {
                g.map(|t| now.duration_since(t) >= std::time::Duration::from_millis(700))
                  .unwrap_or(true)
              })
              .unwrap_or(false);
            if due {
              if let Ok(mut g) = win_state_save_at_closure.lock() {
                *g = Some(now);
              }
              if let (Some(win), Ok(dir)) =
                (app_for_resize.get_window("main"), app_for_resize.path().app_data_dir())
              {
                save_main_window_state_now(&win, &dir);
              }
            }
            #[cfg(target_os = "macos")]
            if let Some(win) = app_for_resize.get_window("main") {
              let z = mgr_for_resize.ui_zoom_factor();
              platform::position_macos_traffic_lights(&win, 28.0 * z, 39.0 * z);
            }
            let seq = resize_seq.fetch_add(1, Ordering::SeqCst).wrapping_add(1);
            let seq_ref = Arc::clone(&resize_seq);
            let app_inner = app_for_resize.clone();
            let mgr_inner = Arc::clone(&mgr_for_resize);
            tauri::async_runtime::spawn(async move {
              tokio::time::sleep(std::time::Duration::from_millis(16)).await;
              if seq_ref.load(Ordering::SeqCst) == seq {
                mgr_inner.recompute_desktop_bounds(&app_inner).await;
              }
            });
          }
          tauri::WindowEvent::Focused(focused) => {
            mgr_for_resize.set_main_window_focused(*focused);
            // v39.7.5：Windows WebView2 省内存目标——失焦切 LOW（主动剪工作集），回前台立即 NORMAL（不损前台流畅度）。
            #[cfg(windows)]
            if let Some(wv) = app_for_resize.get_webview("manager") {
              platform::set_windows_manager_memory_target(&wv, !*focused);
            }
            #[cfg(target_os = "macos")]
            if let Some(win) = app_for_resize.get_window("main") {
              let z = mgr_for_resize.ui_zoom_factor();
              platform::position_macos_traffic_lights(&win, 28.0 * z, 39.0 * z);
            }
            if *focused {
              let app_inner = app_for_resize.clone();
              let mgr_inner = Arc::clone(&mgr_for_resize);
              tauri::async_runtime::spawn(async move {
                mgr_inner.trigger_silent_sync(&app_inner, false).await;
                mgr_inner.trigger_cloud_pull_on_resume(&app_inner, 60_000);
              });
            }
          }
          tauri::WindowEvent::CloseRequested { api, .. } => {
            mgr_for_resize.trigger_telemetry_flush();
            // v31.1：关闭前立即保存窗口大小/位置（不受节流限制）。
            if let (Some(win), Ok(dir)) =
              (app_for_resize.get_window("main"), app_for_resize.path().app_data_dir())
            {
              save_main_window_state_now(&win, &dir);
            }
            if !QUIT_REQUESTED.load(Ordering::SeqCst) && mgr_for_resize.minimize_to_tray_enabled() {
              api.prevent_close();
              mgr_for_resize.set_main_window_focused(false);
              // v39.7.5：隐到托盘后立即切 LOW 内存目标（收后台消息依然正常，不丢推送）。
              #[cfg(windows)]
              if let Some(wv) = app_for_resize.get_webview("manager") {
                platform::set_windows_manager_memory_target(&wv, true);
              }
              if let Some(win) = app_for_resize.get_window("main") {
                let _ = win.hide();
              }
            }
          }
          _ => {}
        });
      }

      #[cfg(mobile)]
      {
        let _ = APP_TITLE;
        let mobile_wv = tauri::WebviewWindowBuilder::new(
          app,
          "manager",
          tauri::WebviewUrl::App("index.html".into()),
        )
        .build()?;
        // v39.7：iOS 端不再调用原生 set_zoom（缩放改由前端 .app 根容器反算宽高 + scale 实现，避免视口溢出屏幕）。
        let app_for_mobile = app.handle().clone();
        let mgr_for_mobile = Arc::clone(&session_mgr);
        mobile_wv.on_window_event(move |event| {
          if let tauri::WindowEvent::Focused(true) = event {
            mgr_for_mobile.trigger_cloud_pull_on_resume(&app_for_mobile, 60_000);
          }
        });
      }

      {
        use tauri::Emitter;
        use tauri_plugin_notification::NotificationExt;
        let app_notif = app.handle().clone();
        let mgr_notif = Arc::clone(&session_mgr);
        let _ = app.notification().on_action(move |performed| {
          if performed.action_id() == "dismiss" {
            return;
          }
          #[cfg(desktop)]
          if let Some(win) = app_notif.get_window("main") {
            let _ = win.unminimize();
            let _ = win.show();
            let _ = win.set_focus();
          }
          if let Some(notif_id) = performed.notification().map(|n| n.id()) {
            if let Some(target) = mgr_notif.take_notification_target(notif_id) {
              let _ = app_notif.emit("notification-open-target", &target);
            }
          }
        });
      }

      let app_for_boot = app.handle().clone();
      let mgr_for_boot = Arc::clone(&session_mgr);
      #[cfg(desktop)]
      if matches!(
        std::env::var("MAAM_PROTOCOL_SMOKE_TEST").as_deref(),
        Ok("1") | Ok("cue")
      ) {
        let app_smoke = app.handle().clone();
        let mgr_smoke = Arc::clone(&session_mgr);
        tauri::async_runtime::spawn(async move {
          mgr_smoke.run_protocol_smoke_test(&app_smoke).await;
        });
      }
      if site_adapters::has_server_configured() {
        let adapters_dir = app.path().app_data_dir()?;
        tauri::async_runtime::spawn(async move {
          site_adapters::sync_remote_adapters(adapters_dir).await;
        });
      }
      session_mgr.start_observability_loop();
      tauri::async_runtime::spawn(async move {
        mgr_for_boot.run_startup_tasks(&app_for_boot).await;
      });

      Ok(())
    })
    .invoke_handler(tauri::generate_handler![
      get_manager_state,
      select_provider,
      add_account,
      rename_account,
      test_account_proxy,
      update_relay_proxy_settings,
      fetch_subscription_nodes,
      import_proxy_pool_nodes_file,
      save_proxy_pool,
      rotate_account_proxy_session,
      delete_proxy_pool,
      test_proxy_pool,
      check_accounts_proxy_health,
      copy_account_cookie,
      import_account_cookies,
      start_cue_browser_login,
      import_cue_token_or_cookies,
      refresh_cue_account_status,
      sync_cue_agents,
      select_cue_agent,
      save_cue_custom_role,
      delete_cue_custom_role,
      create_cue_remote_agent,
      get_cue_group_members,
      add_cue_group_members,
      remove_cue_group_member,
      rename_cue_agent_group,
      logout_cue_account,
      start_xiaodou_qr_login,
      poll_xiaodou_qr_login,
      logout_xiaodou_account,
      start_dot_browser_login,
      cancel_dot_browser_login,
      complete_dot_oauth_callback,
      logout_dot_account,
      start_gemini_browser_login,
      cancel_gemini_browser_login,
      sync_login_cookies_and_probe,
      send_xiaodou_sms_code,
      login_xiaodou_sms_code,
      open_xiaodou_sso_login,
      check_xiaodou_login_status,
      cancel_cue_browser_waiting,
      reopen_hark_browser_login,
      cancel_hark_browser_waiting,
      send_cue_direct_message,
      clear_cue_direct_chat,
      set_account_lightweight_chat,
      prewarm_account,
      batch_set_lightweight_chat,
      optimize_background_chromium,
      send_direct_message,
      resolve_direct_approval,
      clear_direct_chat,
      delete_direct_messages,
      cancel_direct_message,
      retry_direct_message,
      export_chat_markdown,
      set_protocol_capture_enabled,
      export_protocol_capture,
      remove_account,
      reorder_accounts,
      reorder_providers,
      reorder_group_chats,
      reload_account,
      clear_account_data,
      reveal_downloaded_file,
      pick_download_directory,
      switch_account,
      set_modal_active,
      set_ui_zoom,
      set_desktop_drawer_open,
      set_desktop_left_pane_width,
      set_app_theme,
      set_app_language,
      open_official_site,
      resolve_uuid_conflict,
      dismiss_notice,
      trigger_quota_sync,
      update_app_settings,
      translate_text,
      test_reply_notification,
      switch_direct_chat_topic,
      delete_direct_chat_topic,
      save_prompt_template,
      delete_prompt_template,
      upsert_note,
      delete_note,
      export_note_markdown,
      set_ai_note_access,
      resolve_ai_note_action,
      undo_ai_note_action,
      add_custom_provider,
      delete_custom_provider,
      update_custom_provider,
      set_provider_launch_lang,
      send_pickle_sms_code,
      login_pickle_sms_code,
      start_pickle_browser_login,
      cancel_pickle_browser_waiting,
      import_pickle_callback_or_token,
      logout_pickle_account,
      refresh_pickle_account_status,
      set_pickle_account_settings,
      get_pickle_effective_headers,
      sync_pickle_latest_build,
      verify_pickle_invite,
      open_pickle_invite_window,
      set_provider_browser_env,
      set_account_browser_env,
      update_webdav_auto_sync,
      update_cloud_sync_config,
      export_cloud_sync_config_qr,
      import_cloud_sync_config_uri,
      select_group_chat,
      create_group_chat,
      update_group_chat,
      delete_group_chat,
      send_group_message,
      retry_group_message,
      resolve_group_approval,
      load_cached_media,
      load_chat_history,
      save_cached_media_to_downloads,
      download_media_url_to_downloads,
      sync_group_message_reply,
      clear_group_messages,
      delete_group_messages,
      clear_local_deleted_items,
      start_group_new_topic,
      update_group_knowledge,
      append_group_shared_context,
      upsert_external_agent,
      delete_external_agent,
      fetch_openai_models,
      check_desktop_control_permissions,
      get_desktop_queue_status,
      open_desktop_permission_settings,
      update_computer_use_settings,
      stop_desktop_control,
      resolve_desktop_approval,
      get_local_mcp_status,
      update_local_mcp_server,
      upsert_mcp_server,
      delete_mcp_server,
      test_mcp_server,
      pick_local_attachment_files,
      read_clipboard_image,
      convert_heic_to_jpeg,
      update_group_workflow,
      stop_group_relay,
      reset_group_thread_binding,
      get_site_adapters,
      save_site_adapter_overrides,
      reset_site_adapter_overrides,
      check_for_updates,
      download_and_install_update,
      get_community_qr,
      get_special_thanks,
      window_control,
      open_external_url,
      export_sync_bundle,
      import_sync_bundle,
      start_lan_sync_share,
      start_relay_sync_share,
      stop_lan_sync_share,
      pull_lan_sync_share,
      scan_sync_qr_code,
      start_voice_dictation,
      stop_voice_dictation,
      test_webdav_sync,
      push_webdav_sync,
      pull_webdav_sync,
      test_cloud_sync,
      push_cloud_sync,
      pull_cloud_sync,
      google_drive_oauth_authorize,
      cf_sync_start,
      cf_sync_stop,
      cf_sync_sync_now,
      cf_sync_clear_room,
      cf_sync_set_content,
      cf_sync_room_meta,
      cf_sync_estimate_sizes,
      self_hosted_sync_auth,
      self_hosted_sync_list_devices,
      self_hosted_sync_revoke_device,
      self_hosted_sync_logout,
      self_hosted_sync_pull_events_now,
      account_auth,
      account_refresh_profile,
      account_list_devices,
      account_revoke_device,
      account_logout,
      get_browser_bridge_status,
      update_browser_bridge_config,
      open_browser_extension_dir,
      get_im_channel_statuses,
      save_im_channel,
      delete_im_channel,
      start_wechat_ilink_qr_login,
      poll_wechat_ilink_qr_login,
      check_fp_kernel_status,
      install_fp_kernel,
      check_fp_kernel_update,
      install_fp_kernel_update,
      import_fp_kernel_zip,
      get_fp_account_state,
      rotate_fp_seed,
      set_fp_detached,
      set_fp_split_layout,
      set_fp_auth_view,
      ensure_fp_account_running,
      sleep_fp_account,
      clear_fp_browser_cache,
      scan_old_fp_kernels,
      remove_old_fp_kernels,
      list_fp_kernels,
      switch_fp_kernel,
      get_fp_window_layout_pref,
      set_fp_window_layout_pref,
      get_mobile_kernel_config,
      save_mobile_kernel_config,
      reset_mobile_kernel_config,
      fetch_moltskin_official_presets,
      get_fp_browser_ui_prefs,
      save_fp_browser_ui_prefs,
      extract_fp_browser_ui_template,
      apply_fp_browser_ui_prefs_to_all,
      get_account_proxy_latencies,
      list_fp_running_uuids,
      start_native_file_drag,
      cache_media_url_to_cache,
      get_media_cache_overview,
      list_media_cache_files,
      pick_media_cache_directory,
      set_media_cache_directory,
      update_media_cache_limits,
      delete_media_cache_files,
      clear_media_cache_category,
    ])
    .build(tauri::generate_context!())
    .expect("error while building tauri application")
    .run(|app_handle, event| {
      if matches!(event, tauri::RunEvent::Exit) {
        #[cfg(desktop)]
        {
          // v31.1：应用退出前再保存一次主窗口大小/位置。
          if let (Some(win), Ok(dir)) = (
            app_handle.get_window("main"),
            app_handle.path().app_data_dir(),
          ) {
            save_main_window_state_now(&win, &dir);
          }
        }
        #[cfg(desktop)]
        if let Some(mgr) = app_handle.try_state::<Arc<SessionManager>>() {
          mgr.shutdown_local_services();
        }
        extensions::on_app_exit();
        singbox_sidecar::shutdown_all();
        fp_browser::close_all();
      }
      #[cfg(target_os = "macos")]
      if let tauri::RunEvent::Reopen {
        has_visible_windows: false,
        ..
      } = event
      {
        if let Some(win) = app_handle.get_window("main") {
          let _ = win.unminimize();
          let _ = win.show();
          let _ = win.set_focus();
        }
      }
      #[cfg(mobile)]
      if let tauri::RunEvent::Resumed = event {
        if let Some(mgr) = app_handle.try_state::<Arc<SessionManager>>() {
          mgr.trigger_cloud_pull_on_resume(app_handle, 60_000);
        }
      }
      #[cfg(all(not(target_os = "macos"), not(mobile)))]
      let _ = app_handle;
    });
}
