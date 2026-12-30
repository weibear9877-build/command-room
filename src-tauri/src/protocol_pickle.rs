//! v36：新增内置 Pickle 协议平台（`id = "pickle"`）——独立协议会话 + 账号级独立设备身份。
//!
//! 铁律（与 Cue / Dot / Hark 一致，且更严格）：
//! - **对外 HTTP 请求绝不出现 `moltskin` 字样**（UA 用 Pickle App 画像，不是 Chrome UA）；
//! - **所有请求（含 `backend-endpoints` 解析、Stytch、API、SSE、媒体）强制走账号代理**；
//! - **设备号** `pickle_device_id` 按 `uuid + FP#` 确定性派生并持久化到 `protocol_device_ids.json`；
//! - **每个账号独立**：独立 `X-Client-Launch-Id`、独立时区 / 地区头、独立 `Accept-Language`、
//!   独立代理 HTTP 客户端（连接池绝不跨号共用）、独立画像（iOS / Android）按账号绑定持久保存；
//! - **登录会话链（`ls_…`，一次性轮换）只存设备本地 `pickle_sessions.json`，绝不写入同步包**。
//!
//! 接口事实参考只读调研报告（`handoffs/🔍-调研-pickle-双登录与协议接入方案/调研报告.md`）；
//! 全部实现为 Alan 自写代码，未抄录任何 AGPL 源码。

use crate::protocol_client::{
  build_fresh_protocol_http_client, build_fresh_protocol_stream_client, jitter_around_ms,
  jitter_sleep, DirectUploadAttachment, ProtocolOutcome, ProtocolReply,
};
use crate::storage::{
  DirectApprovalOption, DirectApprovalRequest, GroupMediaAttachment, PickleBuildLock,
  PickleHeaderAdvanced, PickleHeaderPair, QuotaDetail,
};
use base64::Engine as _;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use url::Url;

// ---------- 常量 ----------

pub const PICKLE_ENDPOINTS_URL: &str = "https://pickle.com/api/backend-endpoints";
pub const PICKLE_DEFAULT_API_BASE: &str = "https://character-api-prod.picklemem.com";
pub const PICKLE_FALLBACK_IOS_BUILD: &str = "202612221829";
pub const PICKLE_FALLBACK_ANDROID_BUILD: &str = "517552";
pub const PICKLE_DEFAULT_CLIENT_VERSION: &str = "1.1.23";
pub const PICKLE_IOS_UA_TAIL: &str = "CFNetwork/3860.700.1 Darwin/25.6.0";
pub const PICKLE_ANDROID_UA: &str = "okhttp/4.12.0";
const PICKLE_VOCABULARY: &str = "6d926b057792cf46";
const PICKLE_DEFAULT_ACCEPT_LANGUAGE: &str = "en-US,en;q=0.9";
const PICKLE_DEFAULT_TIMEZONE: &str = "America/Los_Angeles";

// Stytch 公共客户端标识（App 内置的公开 token，不是密钥）。
const STYTCH_PUBLIC_TOKEN: &str = "public-token-live-6a52f1b2-e5b8-4470-9858-eb145d610c3a";
const STYTCH_REDIRECT_URI: &str = "com.pickle.client.auth://google";
const STYTCH_OAUTH_START_BASE: &str = "https://api.stytch.com/v1/public/oauth/google/start";
const STYTCH_AUTHENTICATE_URL: &str = "https://web.stytch.com/sdk/v1/oauth/authenticate";
const PICKLE_APP_IDENTIFIER: &str = "com.pickle.client";

const WAIT_STATE_TOKENS: &[&str] = &[
  "invite_waitlist_joined",
  "region_waitlist_joined",
  "phone_verification_required",
  "invite_only",
  "invite_required",
  "waitlist",
];

const SESSIONS_FILE_NAME: &str = "pickle_sessions.json";

// ---------- 错误类型 ----------

#[derive(Debug, Clone)]
pub enum PickleApiError {
  /// 401 invalid_code —— 验证码错误，pending 仍有效可重试。
  InvalidCode,
  /// 401 code_expired —— 验证码过期，必须重新发送。
  CodeExpired,
  /// 401 login_session_not_found —— pending / 登录会话不存在。
  PendingNotFound,
  /// 401 unauthenticated —— 没带 Bearer / 未登录。
  Unauthenticated,
  /// 401 invalid_session / session_not_found / token_expired —— 本机会话失效（需要重新登录）。
  InvalidSession,
  /// v36：iOS 等移动端的「同步短票」已过期（手机端不执行登录，等电脑端在线自动续票）。
  PassiveTicketExpired,
  /// CloudFront HTML 403（通常缺 X-Client-Build 或 Build 过旧）。
  CloudFrontBlock,
  /// 服务端明确提示客户端版本过旧。
  ClientTooOld(String),
  /// 账号处于等待队列（invite_waitlist_joined 等）。
  Waitlist(String),
  /// 其它 HTTP 错误。
  Http(u16, String),
  /// 网络/代理/超时错误。
  Network(String),
  /// 响应解析失败。
  Parse(String),
}

impl PickleApiError {
  pub fn user_message(&self) -> String {
    match self {
      PickleApiError::InvalidCode => "验证码错误，可重试（每个验证码最多 3 次）".to_string(),
      PickleApiError::CodeExpired => "验证码已过期，请点「重新发送验证码」".to_string(),
      PickleApiError::PendingNotFound => "登录验证已失效，请重新发送验证码".to_string(),
      PickleApiError::Unauthenticated => "尚未登录 Pickle 账号，请先完成短信或谷歌授权登录".to_string(),
      PickleApiError::InvalidSession => "Pickle 登录会话已失效，请重新登录".to_string(),
      PickleApiError::PassiveTicketExpired => {
        "手机端不执行登录，请保持电脑端 Alan 在线自动续票（短票过期后电脑端同步会自动续期）".to_string()
      }
      PickleApiError::CloudFrontBlock => {
        "Pickle 服务返回 CloudFront 403（客户端 Build 可能过旧）：请在「协议请求头高级设置」点「同步官网最新 Build」后重试".to_string()
      }
      PickleApiError::ClientTooOld(msg) => format!("Pickle 客户端版本过旧：{msg}"),
      PickleApiError::Waitlist(s) => format!("账号处于等待队列（{s}），请先完成邀请激活"),
      PickleApiError::Http(status, msg) => {
        if msg.trim().is_empty() {
          format!("Pickle 接口返回 HTTP {status}")
        } else {
          format!("Pickle 接口返回 HTTP {status}：{msg}")
        }
      }
      PickleApiError::Network(msg) => format!("Pickle 网络请求失败：{msg}"),
      PickleApiError::Parse(msg) => format!("Pickle 返回数据解析失败：{msg}"),
    }
  }

  pub fn is_auth_error(&self) -> bool {
    matches!(
      self,
      PickleApiError::Unauthenticated
        | PickleApiError::InvalidSession
        | PickleApiError::PendingNotFound
        | PickleApiError::PassiveTicketExpired
    )
  }
}

fn now_ms() -> u64 {
  std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .map(|d| d.as_millis() as u64)
    .unwrap_or(0)
}

// ---------- 账号级选项（画像 / 请求头高级覆盖 / Build 锁） ----------

#[derive(Debug, Clone)]
pub struct PickleAccountOptions {
  /// "ios"（默认）| "android" —— 按账号独立绑定持久保存，绝不自动切换 / 轮换。
  pub profile: String,
  pub headers: Option<PickleHeaderAdvanced>,
  pub build_lock: Option<PickleBuildLock>,
}

impl Default for PickleAccountOptions {
  fn default() -> Self {
    Self {
      profile: "ios".to_string(),
      headers: None,
      build_lock: None,
    }
  }
}

impl PickleAccountOptions {
  pub fn new(profile: Option<&str>, headers: Option<PickleHeaderAdvanced>, build_lock: Option<PickleBuildLock>) -> Self {
    Self {
      profile: normalize_pickle_profile(profile.unwrap_or("ios")),
      headers,
      build_lock,
    }
  }
}

pub fn normalize_pickle_profile(raw: &str) -> String {
  let v = raw.trim().to_ascii_lowercase();
  if v == "android" {
    "android".to_string()
  } else {
    "ios".to_string()
  }
}

/// 已登记的各账号选项（`fetch_media` 等拿不到完整 AccountRecord 的调用点用）。
static ACCOUNT_OPTIONS: OnceLock<Mutex<HashMap<String, PickleAccountOptions>>> = OnceLock::new();

pub fn set_account_options(uuid: &str, options: PickleAccountOptions) {
  let map = ACCOUNT_OPTIONS.get_or_init(|| Mutex::new(HashMap::new()));
  if let Ok(mut g) = map.lock() {
    g.insert(uuid.trim().to_string(), options);
  }
}

pub fn get_account_options(uuid: &str) -> PickleAccountOptions {
  ACCOUNT_OPTIONS
    .get()
    .and_then(|m| m.lock().ok().and_then(|g| g.get(uuid.trim()).cloned()))
    .unwrap_or_default()
}

pub fn clear_account_options(uuid: &str) {
  if let Some(m) = ACCOUNT_OPTIONS.get() {
    if let Ok(mut g) = m.lock() {
      g.remove(uuid.trim());
    }
  }
}

// ---------- 端点解析（backend-endpoints） ----------

#[derive(Debug, Clone)]
pub struct PickleEndpoints {
  pub api_base: String,
  pub released_build: String,
  pub released_android_build: String,
  pub ttl_s: u64,
  pub fetched_at_ms: u64,
}

impl Default for PickleEndpoints {
  fn default() -> Self {
    Self {
      api_base: PICKLE_DEFAULT_API_BASE.to_string(),
      released_build: PICKLE_FALLBACK_IOS_BUILD.to_string(),
      released_android_build: PICKLE_FALLBACK_ANDROID_BUILD.to_string(),
      ttl_s: 300,
      fetched_at_ms: 0,
    }
  }
}

static ENDPOINT_CACHE: OnceLock<Mutex<Option<PickleEndpoints>>> = OnceLock::new();

fn endpoint_cache() -> &'static Mutex<Option<PickleEndpoints>> {
  ENDPOINT_CACHE.get_or_init(|| Mutex::new(None))
}

pub fn cached_endpoints() -> PickleEndpoints {
  endpoint_cache()
    .lock()
    .ok()
    .and_then(|g| g.clone())
    .unwrap_or_default()
}

fn store_endpoints(ep: PickleEndpoints) {
  if let Ok(mut g) = endpoint_cache().lock() {
    *g = Some(ep);
  }
}

pub fn ua_for_profile(profile: &str, build: &str) -> String {
  if profile == "android" {
    PICKLE_ANDROID_UA.to_string()
  } else {
    format!("Pickle/{build} {PICKLE_IOS_UA_TAIL}")
  }
}

/// 拉取 `https://pickle.com/api/backend-endpoints`（走账号代理，带 Pickle App UA）。
pub async fn refresh_endpoints(
  proxy_url: Option<&url::Url>,
  ua: Option<&str>,
) -> Result<PickleEndpoints, PickleApiError> {
  let client = build_fresh_protocol_http_client(proxy_url, 10).map_err(PickleApiError::Network)?;
  let agent = ua
    .map(str::trim)
    .filter(|s| !s.is_empty() && !s.to_ascii_lowercase().contains("moltskin"))
    .map(str::to_string)
    .unwrap_or_else(|| ua_for_profile("ios", &cached_endpoints().released_build));
  jitter_sleep(150, 550).await;
  let resp = client
    .get(PICKLE_ENDPOINTS_URL)
    .header("accept", "application/json")
    .header("accept-language", PICKLE_DEFAULT_ACCEPT_LANGUAGE)
    .header("user-agent", agent)
    .header("pragma", "no-cache")
    .header("cache-control", "no-cache")
    .send()
    .await
    .map_err(|e| PickleApiError::Network(crate::protocol_client::format_reqwest_error(&e)))?;
  let status = resp.status().as_u16();
  let body = resp
    .bytes()
    .await
    .map_err(|e| PickleApiError::Network(crate::protocol_client::format_reqwest_error(&e)))?;
  if !(200..300).contains(&status) {
    return Err(PickleApiError::Http(status, "backend-endpoints 解析失败".to_string()));
  }
  let v: Value = serde_json::from_slice(&body)
    .map_err(|e| PickleApiError::Parse(format!("backend-endpoints: {e}")))?;
  let prod = v.get("environments").and_then(|e| e.get("prod"));
  let api_base = prod
    .and_then(|p| p.get("api_base_url"))
    .or_else(|| v.get("api_base_url"))
    .or_else(|| v.get("character_api"))
    .and_then(|x| x.as_str())
    .map(str::trim)
    .filter(|s| s.starts_with("https://"))
    .map(|s| s.trim_end_matches('/').to_string())
    .unwrap_or_else(|| PICKLE_DEFAULT_API_BASE.to_string());
  let get_build = |keys: &[&str], fallback: &str| -> String {
    for src in [prod, Some(&v)] {
      if let Some(obj) = src {
        for k in keys {
          if let Some(s) = obj.get(*k).and_then(|x| x.as_str()).map(str::trim).filter(|s| !s.is_empty()) {
            return s.to_string();
          }
        }
      }
    }
    fallback.to_string()
  };
  let released_build = get_build(&["released_build", "ios_build"], PICKLE_FALLBACK_IOS_BUILD);
  let released_android_build = get_build(
    &["released_android_build", "android_build"],
    PICKLE_FALLBACK_ANDROID_BUILD,
  );
  let ttl_s = v
    .get("ttl_s")
    .and_then(|x| x.as_u64())
    .or_else(|| prod.and_then(|p| p.get("ttl_s")).and_then(|x| x.as_u64()))
    .unwrap_or(300);
  let ep = PickleEndpoints {
    api_base,
    released_build,
    released_android_build,
    ttl_s,
    fetched_at_ms: now_ms(),
  };
  store_endpoints(ep.clone());
  Ok(ep)
}

/// 端点缓存过期（按 ttl_s，夹在 60..3600 秒）或从未拉取时刷新一次；失败保持兜底值。
pub async fn ensure_endpoints_fresh(proxy_url: Option<&url::Url>, profile: &str) {
  let cur = cached_endpoints();
  let ttl_ms = cur.ttl_s.clamp(60, 3600) * 1000;
  if cur.fetched_at_ms > 0 && now_ms().saturating_sub(cur.fetched_at_ms) < ttl_ms {
    return;
  }
  let _ = refresh_endpoints(proxy_url, Some(&ua_for_profile(profile, &cur.released_build))).await;
}

fn api_base() -> String {
  let b = cached_endpoints().api_base;
  b.trim().trim_end_matches('/').to_string()
}

// ---------- 账号级 HTTP 客户端（连接池绝不跨号共用） ----------

static ACCOUNT_CLIENTS: OnceLock<Mutex<HashMap<String, (String, reqwest::Client)>>> = OnceLock::new();
static STREAM_CLIENTS: OnceLock<Mutex<HashMap<String, (String, reqwest::Client)>>> = OnceLock::new();

fn proxy_key(proxy: Option<&url::Url>) -> String {
  proxy.map(|u| u.as_str().to_string()).unwrap_or_default()
}

fn account_client(
  uuid: &str,
  proxy_url: Option<&url::Url>,
  timeout_secs: u64,
) -> Result<reqwest::Client, PickleApiError> {
  let key = format!("{}|{}", proxy_key(proxy_url), timeout_secs);
  let cache = ACCOUNT_CLIENTS.get_or_init(|| Mutex::new(HashMap::new()));
  if let Ok(g) = cache.lock() {
    if let Some((cached_key, client)) = g.get(uuid.trim()) {
      if cached_key == &key {
        return Ok(client.clone());
      }
    }
  }
  let built = build_fresh_protocol_http_client(proxy_url, timeout_secs).map_err(PickleApiError::Network)?;
  if let Ok(mut g) = cache.lock() {
    if g.len() > 256 && !g.contains_key(uuid.trim()) {
      g.clear();
    }
    g.insert(uuid.trim().to_string(), (key, built.clone()));
  }
  Ok(built)
}

fn stream_client(uuid: &str, proxy_url: Option<&url::Url>) -> Result<reqwest::Client, String> {
  let key = proxy_key(proxy_url);
  let cache = STREAM_CLIENTS.get_or_init(|| Mutex::new(HashMap::new()));
  if let Ok(g) = cache.lock() {
    if let Some((cached_key, client)) = g.get(uuid.trim()) {
      if cached_key == &key {
        return Ok(client.clone());
      }
    }
  }
  let built = build_fresh_protocol_stream_client(proxy_url)?;
  if let Ok(mut g) = cache.lock() {
    if g.len() > 256 && !g.contains_key(uuid.trim()) {
      g.clear();
    }
    g.insert(uuid.trim().to_string(), (key, built.clone()));
  }
  Ok(built)
}

/// 代理变化 / 退出登录时清掉该账号的独立 HTTP 客户端缓存。
pub fn evict_account_client(uuid: &str) {
  if let Some(c) = ACCOUNT_CLIENTS.get() {
    if let Ok(mut g) = c.lock() {
      g.remove(uuid.trim());
    }
  }
  if let Some(c) = STREAM_CLIENTS.get() {
    if let Ok(mut g) = c.lock() {
      g.remove(uuid.trim());
    }
  }
}

// ---------- 设备身份：每账号独立 X-Client-Launch-Id（每进程每账号一个随机 UUID） ----------

static LAUNCH_IDS: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();

fn launch_id_for(uuid: &str) -> String {
  let map = LAUNCH_IDS.get_or_init(|| Mutex::new(HashMap::new()));
  if let Ok(mut g) = map.lock() {
    if let Some(existing) = g.get(uuid.trim()) {
      return existing.clone();
    }
    let id = uuid::Uuid::new_v4().to_string();
    g.insert(uuid.trim().to_string(), id.clone());
    return id;
  }
  uuid::Uuid::new_v4().to_string()
}

// ---------- 登录会话本地存储（pickle_sessions.json，仅设备本地，绝不进同步包） ----------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PickleSession {
  /// 一次性轮换刷新链 `ls_…`：每次刷新换新，旧值立刻作废（绝不能跨设备共用）。
  pub login_session_token: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub access_jwt: Option<String>,
  #[serde(default)]
  pub access_exp_ms: u64,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub sid: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub user_id: Option<String>,
  #[serde(default)]
  pub expires_at_ms: u64,
  /// "sms" | "google" | "synced"（电脑端同步下来的短期票，仅限移动端）
  #[serde(default)]
  pub login_method: String,
  /// v36：当前角色房间 id（电脑端随短票同步给 iOS，iOS 无需调 /api/sync 就能发消息）。
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub character_room_id: Option<String>,
  /// v36：true = iOS 等移动端持有的「同步短票」会话（不含 ls_ 刷新链，绝不调用 refresh）。
  #[serde(default)]
  pub passive_access_only: bool,
  /// "ios" | "android"（登录时的画像；以账号当前设置为准）
  #[serde(default)]
  pub profile: String,
  #[serde(default)]
  pub created_at_ms: u64,
  #[serde(default)]
  pub updated_at_ms: u64,
}

static PICKLE_DATA_DIR: OnceLock<PathBuf> = OnceLock::new();
static SESSIONS: OnceLock<Mutex<HashMap<String, PickleSession>>> = OnceLock::new();
static SESSIONS_LOADED: AtomicBool = AtomicBool::new(false);

fn sessions_map() -> &'static Mutex<HashMap<String, PickleSession>> {
  SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn sessions_file_path() -> Option<PathBuf> {
  PICKLE_DATA_DIR.get().map(|d| d.join(SESSIONS_FILE_NAME))
}

fn ensure_sessions_loaded() {
  if SESSIONS_LOADED.swap(true, Ordering::SeqCst) {
    return;
  }
  let Some(path) = sessions_file_path() else {
    return;
  };
  let Ok(raw) = std::fs::read_to_string(&path) else {
    return;
  };
  let Ok(parsed) = serde_json::from_str::<HashMap<String, PickleSession>>(&raw) else {
    return;
  };
  if let Ok(mut g) = sessions_map().lock() {
    for (k, v) in parsed {
      g.insert(k, v);
    }
  }
}

fn persist_sessions(map: &HashMap<String, PickleSession>) {
  let Some(path) = sessions_file_path() else {
    return;
  };
  if let Some(parent) = path.parent() {
    let _ = std::fs::create_dir_all(parent);
  }
  let Ok(text) = serde_json::to_string_pretty(map) else {
    return;
  };
  let tmp = path.with_file_name(format!(
    ".{SESSIONS_FILE_NAME}.tmp-{}",
    uuid::Uuid::new_v4().simple()
  ));
  if std::fs::write(&tmp, format!("{text}\n")).is_ok() {
    #[cfg(unix)]
    {
      use std::os::unix::fs::PermissionsExt as _;
      let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    if std::fs::rename(&tmp, &path).is_err() {
      let _ = std::fs::remove_file(&tmp);
    }
  }
}

/// 登记数据目录（`SessionManager::new` 调用一次）；同时读取设备本地已有的 Pickle 会话。
pub fn set_pickle_data_dir(dir: &Path) {
  let _ = PICKLE_DATA_DIR.set(dir.to_path_buf());
  ensure_sessions_loaded();
}

pub fn get_session(uuid: &str) -> Option<PickleSession> {
  ensure_sessions_loaded();
  sessions_map()
    .lock()
    .ok()
    .and_then(|g| g.get(uuid.trim()).cloned())
}

pub fn has_session(uuid: &str) -> bool {
  get_session(uuid).is_some()
}

pub fn save_session(uuid: &str, session: PickleSession) {
  ensure_sessions_loaded();
  if let Ok(mut g) = sessions_map().lock() {
    g.insert(uuid.trim().to_string(), session);
    persist_sessions(&g);
  }
}

pub fn remove_session(uuid: &str) -> Option<PickleSession> {
  ensure_sessions_loaded();
  if let Ok(mut g) = sessions_map().lock() {
    let removed = g.remove(uuid.trim());
    if removed.is_some() {
      persist_sessions(&g);
    }
    return removed;
  }
  None
}

// ---------- 内存暂存：短信 pending 与谷歌授权 PKCE（不落盘；验证码 / verifier 用完即弃） ----------

#[derive(Debug, Clone)]
pub struct PickleSmsPending {
  pub pending_id: String,
  pub phone: String,
  pub region: String,
  pub expires_at_ms: u64,
}

static SMS_PENDINGS: OnceLock<Mutex<HashMap<String, PickleSmsPending>>> = OnceLock::new();
static BROWSER_PENDINGS: OnceLock<Mutex<HashMap<String, (String, u64)>>> = OnceLock::new();

pub fn put_sms_pending(uuid: &str, pending: PickleSmsPending) {
  let map = SMS_PENDINGS.get_or_init(|| Mutex::new(HashMap::new()));
  if let Ok(mut g) = map.lock() {
    g.insert(uuid.trim().to_string(), pending);
  }
}

pub fn get_sms_pending(uuid: &str) -> Option<PickleSmsPending> {
  SMS_PENDINGS
    .get()
    .and_then(|m| m.lock().ok().and_then(|g| g.get(uuid.trim()).cloned()))
}

pub fn clear_sms_pending(uuid: &str) {
  if let Some(m) = SMS_PENDINGS.get() {
    if let Ok(mut g) = m.lock() {
      g.remove(uuid.trim());
    }
  }
}

pub fn put_browser_pending(uuid: &str, verifier: String, expires_at_ms: u64) {
  let map = BROWSER_PENDINGS.get_or_init(|| Mutex::new(HashMap::new()));
  if let Ok(mut g) = map.lock() {
    g.insert(uuid.trim().to_string(), (verifier, expires_at_ms));
  }
}

pub fn take_browser_pending(uuid: &str) -> Option<String> {
  BROWSER_PENDINGS
    .get()
    .and_then(|m| m.lock().ok().and_then(|mut g| g.remove(uuid.trim())))
    .map(|(verifier, _)| verifier)
}

pub fn peek_browser_pending_valid(uuid: &str) -> Option<String> {
  BROWSER_PENDINGS.get().and_then(|m| {
    m.lock().ok().and_then(|g| {
      g.get(uuid.trim())
        .filter(|(_, exp)| *exp > now_ms())
        .map(|(v, _)| v.clone())
    })
  })
}

pub fn clear_browser_pending(uuid: &str) {
  if let Some(m) = BROWSER_PENDINGS.get() {
    if let Ok(mut g) = m.lock() {
      g.remove(uuid.trim());
    }
  }
}

// ---------- 画像 / 时区 / 地区 / 请求头 ----------

/// 账号时区 → (大写大区, 可选小写 storefront)。美区优先：时区为空或未识别时回落 US / us。
/// 仅 us / kr / jp 三个 storefront 才发送 `X-Pickle-Storefront-Country`（其余只发大区）。
pub fn region_for_timezone(timezone: Option<&str>) -> (String, Option<String>) {
  let raw = timezone.unwrap_or("").trim();
  if raw.is_empty() {
    return ("US".to_string(), Some("us".to_string()));
  }
  let low = raw.to_ascii_lowercase();
  if low == "asia/tokyo" {
    return ("JP".to_string(), Some("jp".to_string()));
  }
  if low == "asia/seoul" {
    return ("KR".to_string(), Some("kr".to_string()));
  }
  if low.starts_with("america/") {
    return ("US".to_string(), Some("us".to_string()));
  }
  let region = match low.as_str() {
    "asia/shanghai" | "asia/chongqing" | "asia/harbin" | "asia/urumqi" | "asia/hong_kong"
    | "asia/macau" | "asia/taipei" => "CN",
    "asia/singapore" => "SG",
    "asia/bangkok" => "TH",
    "asia/jakarta" | "asia/pontianak" | "asia/makassar" | "asia/jayapura" => "ID",
    "asia/kolkata" | "asia/calcutta" => "IN",
    "europe/london" | "europe/dublin" => "GB",
    "europe/berlin" | "europe/busingen" => "DE",
    "europe/paris" | "europe/monaco" => "FR",
    "europe/madrid" => "ES",
    "europe/moscow" | "europe/samara" | "europe/volgograd" => "RU",
    "europe/rome" => "IT",
    "europe/amsterdam" => "NL",
    "america/toronto" | "america/vancouver" => "CA",
    "america/sao_paulo" => "BR",
    "australia/sydney" | "australia/melbourne" | "australia/brisbane" | "australia/perth" => "AU",
    _ => "US",
  };
  (region.to_string(), None)
}

/// 覆盖值安全清洗：去掉首尾空白；含 `moltskin`（不分大小写）或换行/控制字符一律拒绝。
pub fn sanitized_override(raw: &str) -> Option<String> {
  let v = raw.trim();
  if v.is_empty() {
    return None;
  }
  if v.to_ascii_lowercase().contains("moltskin") {
    return None;
  }
  if v.chars().any(|c| c == '\r' || c == '\n' || c == '\0') {
    return None;
  }
  Some(v.to_string())
}

fn sanitize_header_name(raw: &str) -> Option<String> {
  let v = raw.trim();
  if v.is_empty() || v.len() > 80 {
    return None;
  }
  if !v
    .bytes()
    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
  {
    return None;
  }
  let low = v.to_ascii_lowercase();
  if matches!(
    low.as_str(),
    "host" | "content-length" | "transfer-encoding" | "connection" | "cookie" | "proxy-authorization" | "upgrade"
  ) {
    return None;
  }
  Some(low)
}

/// 供命令层校验用户手填的自定义请求头（铁律兜底：拦截任何包含 `moltskin` 的值）。
pub fn validate_custom_header(name: &str, value: &str) -> Result<(), String> {
  let n = name.trim();
  let v = value.trim();
  if n.is_empty() && v.is_empty() {
    return Ok(());
  }
  if n.is_empty() {
    return Err("自定义请求头缺少名称".to_string());
  }
  if sanitize_header_name(n).is_none() {
    return Err(format!("自定义请求头名称无效：{n}（只允许字母、数字、- 与 _，且不能是 Host/Cookie 等保留头）"));
  }
  if v.to_ascii_lowercase().contains("moltskin") {
    return Err("铁律拦截：自定义请求头的值不得包含 moltskin（内核名称会暴露整机指纹，已拒绝保存）".to_string());
  }
  if v.chars().any(|c| c == '\r' || c == '\n' || c == '\0') {
    return Err("自定义请求头的值不能包含换行或控制字符".to_string());
  }
  Ok(())
}

/// 校验并清洗整份高级请求头设置（任何含 moltskin 的值被静默丢弃并报错，绝不写入存储）。
pub fn sanitize_header_advanced(adv: PickleHeaderAdvanced) -> Result<PickleHeaderAdvanced, String> {
  let clean_opt = |raw: Option<String>, field: &str| -> Result<Option<String>, String> {
    let Some(v) = raw else {
      return Ok(None);
    };
    let t = v.trim();
    if t.is_empty() {
      return Ok(None);
    }
    if t.to_ascii_lowercase().contains("moltskin") {
      return Err(format!(
        "铁律拦截：请求头「{field}」的值不得包含 moltskin，已拒绝保存"
      ));
    }
    if t.chars().any(|c| c == '\r' || c == '\n' || c == '\0') {
      return Err(format!("请求头「{field}」的值不能包含换行或控制字符"));
    }
    Ok(Some(t.to_string()))
  };
  let x_client_version = clean_opt(adv.x_client_version, "X-Client-Version")?;
  let x_client_build = clean_opt(adv.x_client_build, "X-Client-Build")?;
  let user_agent = clean_opt(adv.user_agent, "User-Agent")?;
  let accept_language = clean_opt(adv.accept_language, "Accept-Language")?;
  let mut extra_headers: Vec<PickleHeaderPair> = Vec::new();
  for pair in adv.extra_headers {
    let name = pair.name.trim().to_string();
    let value = pair.value.trim().to_string();
    if name.is_empty() && value.is_empty() {
      continue;
    }
    validate_custom_header(&name, &value)?;
    let Some(clean_name) = sanitize_header_name(&name) else {
      return Err(format!("自定义请求头名称无效：{name}"));
    };
    extra_headers.push(PickleHeaderPair {
      name: clean_name,
      value,
    });
    if extra_headers.len() >= 24 {
      break;
    }
  }
  Ok(PickleHeaderAdvanced {
    x_client_version,
    x_client_build,
    user_agent,
    accept_language,
    extra_headers,
  })
}

/// 当前生效的 `X-Client-Build`：手动覆盖 > 账号锁定值 > 官网最新（未锁定时）。
pub fn effective_client_build(profile: &str, opts: &PickleAccountOptions) -> String {
  if let Some(v) = opts
    .headers
    .as_ref()
    .and_then(|h| h.x_client_build.as_deref())
    .and_then(sanitized_override)
  {
    return v;
  }
  if let Some(lock) = opts.build_lock.as_ref() {
    let b = if profile == "android" {
      lock.android_build.trim()
    } else {
      lock.ios_build.trim()
    };
    if !b.is_empty() {
      return b.to_string();
    }
  }
  let ep = cached_endpoints();
  if profile == "android" {
    ep.released_android_build
  } else {
    ep.released_build
  }
}

pub fn effective_client_version(opts: &PickleAccountOptions) -> String {
  opts
    .headers
    .as_ref()
    .and_then(|h| h.x_client_version.as_deref())
    .and_then(sanitized_override)
    .unwrap_or_else(|| PICKLE_DEFAULT_CLIENT_VERSION.to_string())
}

/// 生成「当前生效的请求头」有序键值对（供实际请求与前端预览共用）。
/// `app_headers = true` 时包含 App 身份头（X-Client-* / X-Pickle-*），否则只有基础头。
pub fn effective_header_pairs(
  uuid: &str,
  opts: &PickleAccountOptions,
  timezone: Option<&str>,
  app_headers: bool,
) -> Vec<(String, String)> {
  let profile = normalize_pickle_profile(&opts.profile);
  let build = effective_client_build(&profile, opts);
  let version = effective_client_version(opts);
  let ua = opts
    .headers
    .as_ref()
    .and_then(|h| h.user_agent.as_deref())
    .and_then(sanitized_override)
    .unwrap_or_else(|| ua_for_profile(&profile, &build));
  let accept_lang = opts
    .headers
    .as_ref()
    .and_then(|h| h.accept_language.as_deref())
    .and_then(sanitized_override)
    .unwrap_or_else(|| PICKLE_DEFAULT_ACCEPT_LANGUAGE.to_string());
  let (region, storefront) = region_for_timezone(timezone);
  let tz = timezone
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .unwrap_or(PICKLE_DEFAULT_TIMEZONE)
    .to_string();
  let launch = launch_id_for(uuid);
  let mut out: Vec<(String, String)> = vec![
    ("Accept".to_string(), "*/*".to_string()),
    ("Accept-Language".to_string(), accept_lang),
    ("User-Agent".to_string(), ua),
    ("Pragma".to_string(), "no-cache".to_string()),
    ("Cache-Control".to_string(), "no-cache".to_string()),
  ];
  if app_headers {
    out.push(("X-Client-Version".to_string(), version));
    out.push(("X-Client-Build".to_string(), build));
    out.push(("X-Client-Launch-Id".to_string(), launch));
    out.push(("X-Client-Platform".to_string(), profile));
    out.push(("X-Client-Timezone".to_string(), tz));
    out.push(("X-Pickle-Language".to_string(), "en".to_string()));
    out.push(("X-Pickle-Language-Source".to_string(), "device_language".to_string()));
    out.push(("X-Pickle-Device-Region".to_string(), region));
    if let Some(sf) = storefront.as_ref() {
      out.push(("X-Pickle-Storefront-Country".to_string(), sf.clone()));
    }
    out.push((
      "X-Pickle-Store-Country-Resolved".to_string(),
      if storefront.is_some() { "true".to_string() } else { "false".to_string() },
    ));
    out.push(("X-Pickle-Sign-In-Flow".to_string(), "2".to_string()));
    out.push(("X-Pickle-Onboarding-Flow".to_string(), "4".to_string()));
    if let Some(extra) = opts.headers.as_ref() {
      for pair in &extra.extra_headers {
        let (Some(name), Some(value)) = (
          sanitize_header_name(&pair.name),
          sanitized_override(&pair.value),
        ) else {
          continue;
        };
        if let Some(slot) = out.iter_mut().find(|(existing, _)| existing.eq_ignore_ascii_case(&name)) {
          slot.1 = value;
        } else {
          out.push((name, value));
        }
      }
    }
  }
  out
}

fn header_map_from_pairs(pairs: &[(String, String)]) -> HeaderMap {
  let mut hm = HeaderMap::new();
  for (name, value) in pairs {
    let Ok(hn) = HeaderName::from_bytes(name.trim().to_ascii_lowercase().as_bytes()) else {
      continue;
    };
    // 铁律兜底：绝不发出任何包含 moltskin 的请求头值。
    if value.to_ascii_lowercase().contains("moltskin") {
      continue;
    }
    let Ok(hv) = HeaderValue::from_str(value) else {
      continue;
    };
    hm.insert(hn, hv);
  }
  hm
}

fn headers_with_bearer(
  uuid: &str,
  opts: &PickleAccountOptions,
  timezone: Option<&str>,
  bearer: Option<&str>,
  app_headers: bool,
) -> HeaderMap {
  let pairs = effective_header_pairs(uuid, opts, timezone, app_headers);
  let mut hm = header_map_from_pairs(&pairs);
  if let Some(tok) = bearer.map(str::trim).filter(|s| !s.is_empty()) {
    if let Ok(hv) = HeaderValue::from_str(&format!("Bearer {tok}")) {
      hm.insert("authorization", hv);
    }
  }
  hm
}

// ---------- 错误分类 ----------

fn classify_error(status: u16, headers: &HeaderMap, body: &[u8]) -> PickleApiError {
  let text = String::from_utf8_lossy(&body[..body.len().min(8192)]).to_string();
  let trimmed = text.trim_start();
  let content_type = headers
    .get("content-type")
    .and_then(|v| v.to_str().ok())
    .unwrap_or("")
    .to_ascii_lowercase();
  if trimmed.starts_with('<') || content_type.contains("text/html") {
    if status == 403 {
      return PickleApiError::CloudFrontBlock;
    }
    return PickleApiError::Http(status, "服务返回了 HTML 页面（可能被边缘节点拦截）".to_string());
  }
  let mut detail = String::new();
  if let Ok(v) = serde_json::from_str::<Value>(&text) {
    for key in ["detail", "error", "message", "code", "error_code", "reason"] {
      if let Some(s) = v.get(key).and_then(|x| x.as_str()) {
        let t = s.trim();
        if !t.is_empty() {
          detail = t.to_string();
          break;
        }
      }
    }
    if detail.is_empty() {
      if let Some(arr) = v.get("detail").and_then(|x| x.as_array()) {
        if let Some(first) = arr.first() {
          if let Some(msg) = first.get("msg").and_then(|x| x.as_str()) {
            detail = msg.to_string();
          }
        }
      }
    }
  }
  if detail.is_empty() {
    detail = trimmed.chars().take(160).collect();
  }
  let low = detail.to_ascii_lowercase();
  if low == "invalid_code" {
    return PickleApiError::InvalidCode;
  }
  if low == "code_expired" {
    return PickleApiError::CodeExpired;
  }
  if low == "login_session_not_found" {
    return PickleApiError::PendingNotFound;
  }
  if low == "unauthenticated" {
    return PickleApiError::Unauthenticated;
  }
  if low == "invalid_session" || low == "session_not_found" || low == "token_expired" {
    return PickleApiError::InvalidSession;
  }
  if WAIT_STATE_TOKENS.iter().any(|w| low.contains(w)) {
    return PickleApiError::Waitlist(low);
  }
  if low.contains("too_old")
    || low.contains("outdated")
    || low.contains("min_build")
    || low.contains("upgrade")
    || low.contains("unsupported_build")
    || low.contains("client_build")
    || low.contains("update_required")
  {
    return PickleApiError::ClientTooOld(detail);
  }
  PickleApiError::Http(status, detail)
}

// ---------- 底层请求 ----------

#[allow(clippy::too_many_arguments)]
async fn app_request_json(
  uuid: &str,
  proxy_url: Option<&url::Url>,
  opts: &PickleAccountOptions,
  timezone: Option<&str>,
  method: Method,
  path: &str,
  bearer: Option<&str>,
  app_headers: bool,
  body: Option<Value>,
  timeout_secs: u64,
) -> Result<Value, PickleApiError> {
  let client = account_client(uuid, proxy_url, timeout_secs)?;
  let headers = headers_with_bearer(uuid, opts, timezone, bearer, app_headers);
  let url = if path.starts_with("http://") || path.starts_with("https://") {
    path.to_string()
  } else {
    format!("{}{}", api_base(), path)
  };
  jitter_sleep(150, 550).await;
  let mut rb = client
    .request(method, &url)
    .headers(headers)
    .timeout(Duration::from_secs(timeout_secs));
  if let Some(b) = body {
    rb = rb.json(&b);
  }
  let resp = rb
    .send()
    .await
    .map_err(|e| PickleApiError::Network(crate::protocol_client::format_reqwest_error(&e)))?;
  let status = resp.status().as_u16();
  let hdrs = resp.headers().clone();
  let bytes = resp
    .bytes()
    .await
    .map_err(|e| PickleApiError::Network(crate::protocol_client::format_reqwest_error(&e)))?
    .to_vec();
  if !(200..300).contains(&status) {
    return Err(classify_error(status, &hdrs, &bytes));
  }
  if bytes.is_empty() {
    return Ok(Value::Null);
  }
  serde_json::from_slice::<Value>(&bytes).map_err(|e| PickleApiError::Parse(e.to_string()))
}

// ---------- 手机短信登录 ----------

pub fn normalize_phone_e164(raw: &str) -> Result<String, String> {
  let cleaned: String = raw
    .chars()
    .filter(|c| !c.is_whitespace() && *c != '-' && *c != '(' && *c != ')' && *c != '.')
    .collect();
  if cleaned.is_empty() {
    return Err("请输入手机号（E.164 国际格式，美区默认 +1）".to_string());
  }
  let with_plus = if let Some(rest) = cleaned.strip_prefix("00") {
    format!("+{rest}")
  } else if cleaned.starts_with('+') {
    cleaned.clone()
  } else if cleaned.chars().all(|c| c.is_ascii_digit()) {
    // 美区优先：10 位或 11 位（以 1 开头）按 +1 补全；其它按 +<国家码...> 原样
    if cleaned.len() == 10 {
      format!("+1{cleaned}")
    } else if cleaned.len() == 11 && cleaned.starts_with('1') {
      format!("+{cleaned}")
    } else {
      format!("+{cleaned}")
    }
  } else {
    return Err("手机号格式无效，请使用 E.164 国际格式（例如 +14155550123）".to_string());
  };
  let digits = &with_plus[1..];
  if !(7..=15).contains(&digits.len()) || !digits.chars().all(|c| c.is_ascii_digit()) {
    return Err("手机号格式无效，请使用 E.164 国际格式（例如 +14155550123）".to_string());
  }
  Ok(with_plus)
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PicklePhoneCodeRequested {
  pub pending_id: String,
  pub expires_in: u64,
  pub region: String,
}

pub async fn request_phone_code(
  uuid: &str,
  proxy_url: Option<&url::Url>,
  opts: &PickleAccountOptions,
  timezone: Option<&str>,
  phone: &str,
  region: Option<&str>,
) -> Result<PicklePhoneCodeRequested, PickleApiError> {
  let phone_e164 = normalize_phone_e164(phone).map_err(PickleApiError::Parse)?;
  let profile = normalize_pickle_profile(&opts.profile);
  ensure_endpoints_fresh(proxy_url, &profile).await;
  let (default_region, _) = region_for_timezone(timezone);
  let reg = region
    .map(|s| s.trim().to_ascii_lowercase())
    .filter(|s| !s.is_empty())
    .unwrap_or_else(|| default_region.to_ascii_lowercase());
  let body = json!({ "phone": phone_e164, "region": reg });
  let v = app_request_json(
    uuid,
    proxy_url,
    opts,
    timezone,
    Method::POST,
    "/api/login-sessions/phone-code",
    None,
    true,
    Some(body),
    25,
  )
  .await?;
  let pending_id = v
    .get("pending_id")
    .and_then(|x| x.as_str())
    .unwrap_or("")
    .trim()
    .to_string();
  if pending_id.is_empty() {
    return Err(PickleApiError::Parse("响应缺少 pending_id".to_string()));
  }
  let expires_in = v
    .get("expires_in")
    .and_then(|x| x.as_u64())
    .unwrap_or(600)
    .clamp(60, 1200);
  Ok(PicklePhoneCodeRequested {
    pending_id,
    expires_in,
    region: reg,
  })
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickleLoginIssued {
  pub user_id: String,
  pub login_session_jwt: String,
  pub login_session_token: String,
  pub expires_at: String,
  pub status: String,
}

pub fn parse_login_issued(v: &Value) -> Option<PickleLoginIssued> {
  let jwt = v
    .get("login_session_jwt")
    .and_then(|x| x.as_str())
    .map(str::trim)
    .filter(|s| !s.is_empty())?
    .to_string();
  let token = v
    .get("login_session_token")
    .and_then(|x| x.as_str())
    .map(str::trim)
    .filter(|s| !s.is_empty())?
    .to_string();
  Some(PickleLoginIssued {
    user_id: v
      .get("user_id")
      .and_then(|x| x.as_str())
      .unwrap_or("")
      .to_string(),
    login_session_jwt: jwt,
    login_session_token: token,
    expires_at: v
      .get("expires_at")
      .and_then(|x| x.as_str())
      .unwrap_or("")
      .to_string(),
    status: v
      .get("status")
      .and_then(|x| x.as_str())
      .unwrap_or("issued")
      .to_string(),
  })
}

pub async fn verify_phone_code(
  uuid: &str,
  proxy_url: Option<&url::Url>,
  opts: &PickleAccountOptions,
  timezone: Option<&str>,
  pending_id: &str,
  code: &str,
) -> Result<PickleLoginIssued, PickleApiError> {
  let profile = normalize_pickle_profile(&opts.profile);
  ensure_endpoints_fresh(proxy_url, &profile).await;
  let body = json!({
    "kind": "phone_code",
    "pending_id": pending_id.trim(),
    "code": code.trim(),
  });
  let v = app_request_json(
    uuid,
    proxy_url,
    opts,
    timezone,
    Method::POST,
    "/api/login-sessions",
    None,
    true,
    Some(body),
    25,
  )
  .await?;
  if v.get("status").and_then(|x| x.as_str()) == Some("phone_verification_required") {
    return Err(PickleApiError::Http(401, "phone_verification_required".to_string()));
  }
  parse_login_issued(&v).ok_or_else(|| PickleApiError::Parse("登录响应缺少会话字段".to_string()))
}

// ---------- 谷歌授权（Stytch PKCE） ----------

/// 生成 Stytch Google 授权地址与 PKCE code_verifier（43 字符 base64url）。
pub fn build_stytch_authorize_url() -> Result<(String, String), String> {
  use rand::RngCore as _;
  let mut bytes = [0u8; 32];
  rand::thread_rng().fill_bytes(&mut bytes);
  let verifier = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
  let mut hasher = Sha256::new();
  hasher.update(verifier.as_bytes());
  let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(hasher.finalize());
  let mut url = Url::parse(STYTCH_OAUTH_START_BASE).map_err(|e| e.to_string())?;
  url
    .query_pairs_mut()
    .append_pair("public_token", STYTCH_PUBLIC_TOKEN)
    .append_pair("login_redirect_url", STYTCH_REDIRECT_URI)
    .append_pair("signup_redirect_url", STYTCH_REDIRECT_URI)
    .append_pair("code_challenge", &challenge)
    .append_pair("code_challenge_method", "S256");
  Ok((url.to_string(), verifier))
}

/// 接受整条回调 URL（`com.pickle.client.auth://google?token=…`）或裸 token。
pub fn parse_stytch_callback_input(raw: &str) -> Result<String, String> {
  let input = raw.trim();
  if input.is_empty() {
    return Err("请输入回调 URL 或 Token".to_string());
  }
  if !input.contains(':') {
    if input.contains(['?', '&', '#', '/']) {
      return Err("无法识别的回调输入：请粘贴完整的 com.pickle.client.auth://google?token=… 回调地址或裸 token".to_string());
    }
    if input.chars().any(|c| c.is_whitespace()) {
      return Err("Token 不能包含空白字符".to_string());
    }
    return Ok(input.to_string());
  }
  let url = Url::parse(input).map_err(|_| "回调 URL 格式无效".to_string())?;
  let scheme = url.scheme().to_ascii_lowercase();
  if scheme != "com.pickle.client.auth" {
    return Err(format!(
      "不支持的授权回调 scheme：{scheme}（应为 com.pickle.client.auth://google?token=…）"
    ));
  }
  let pairs: Vec<(String, String)> = url
    .query_pairs()
    .map(|(k, v)| (k.into_owned(), v.into_owned()))
    .collect();
  if pairs
    .iter()
    .any(|(k, _)| k == "error" || k == "error_type" || k == "stytch_error")
  {
    return Err("Google 授权已取消或被拒绝".to_string());
  }
  let tokens: Vec<&str> = pairs
    .iter()
    .filter(|(k, v)| k == "token" && !v.trim().is_empty())
    .map(|(_, v)| v.as_str())
    .collect();
  match tokens.as_slice() {
    [token] => Ok((*token).to_string()),
    _ => Err("回调 URL 里没有找到 token 参数".to_string()),
  }
}

/// 用 `{token, code_verifier}` 换 Stytch `session_jwt`（走账号代理）。
pub async fn exchange_stytch_token(
  uuid: &str,
  proxy_url: Option<&url::Url>,
  opts: &PickleAccountOptions,
  timezone: Option<&str>,
  token: &str,
  verifier: &str,
) -> Result<String, PickleApiError> {
  let profile = normalize_pickle_profile(&opts.profile);
  let build = effective_client_build(&profile, opts);
  let client = account_client(uuid, proxy_url, 30)?;
  let basic = base64::engine::general_purpose::STANDARD.encode(format!(
    "{STYTCH_PUBLIC_TOKEN}:{STYTCH_PUBLIC_TOKEN}"
  ));
  let sdk_payload = json!({
    "app": { "identifier": PICKLE_APP_IDENTIFIER, "version": PICKLE_DEFAULT_CLIENT_VERSION },
    "sdk": { "identifier": "stytch-android", "version": "0.60.0" },
    "os": { "identifier": "Android", "version": "15" },
    "device": { "identifier": "Pixel", "screenSize": "(1080,2400)" }
  });
  let sdk_client = base64::engine::general_purpose::STANDARD.encode(sdk_payload.to_string());
  let body = json!({
    "token": token,
    "code_verifier": verifier,
    "session_duration_minutes": 60
  });
  jitter_sleep(150, 550).await;
  let resp = client
    .post(STYTCH_AUTHENTICATE_URL)
    .timeout(Duration::from_secs(30))
    .header("authorization", format!("Basic {basic}"))
    .header("x-sdk-client", sdk_client)
    .header("content-type", "application/json")
    .header("accept", "application/json")
    .header("accept-language", PICKLE_DEFAULT_ACCEPT_LANGUAGE)
    .header("user-agent", ua_for_profile(&profile, &build))
    .json(&body)
    .send()
    .await
    .map_err(|e| PickleApiError::Network(crate::protocol_client::format_reqwest_error(&e)))?;
  let status = resp.status().as_u16();
  let hdrs = resp.headers().clone();
  let bytes = resp
    .bytes()
    .await
    .map_err(|e| PickleApiError::Network(crate::protocol_client::format_reqwest_error(&e)))?
    .to_vec();
  if !(200..300).contains(&status) {
    return Err(classify_error(status, &hdrs, &bytes));
  }
  let v: Value = serde_json::from_slice(&bytes).map_err(|e| PickleApiError::Parse(e.to_string()))?;
  let jwt = v
    .get("session_jwt")
    .and_then(|x| x.as_str())
    .or_else(|| v.pointer("/data/session_jwt").and_then(|x| x.as_str()))
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(str::to_string);
  jwt.ok_or_else(|| PickleApiError::Parse("Stytch 响应缺少 session_jwt".to_string()))
}

pub enum PickleSocialOutcome {
  Issued(PickleLoginIssued),
  PhoneVerificationRequired(String),
}

pub async fn login_with_stytch_session(
  uuid: &str,
  proxy_url: Option<&url::Url>,
  opts: &PickleAccountOptions,
  timezone: Option<&str>,
  session_jwt: &str,
) -> Result<PickleSocialOutcome, PickleApiError> {
  let profile = normalize_pickle_profile(&opts.profile);
  ensure_endpoints_fresh(proxy_url, &profile).await;
  let body = json!({ "kind": "stytch_session", "session_jwt": session_jwt.trim() });
  let v = app_request_json(
    uuid,
    proxy_url,
    opts,
    timezone,
    Method::POST,
    "/api/login-sessions",
    None,
    true,
    Some(body),
    25,
  )
  .await?;
  if v.get("status").and_then(|x| x.as_str()) == Some("phone_verification_required") {
    let ticket = v
      .get("identity_ticket")
      .and_then(|x| x.as_str())
      .unwrap_or("")
      .to_string();
    return Ok(PickleSocialOutcome::PhoneVerificationRequired(ticket));
  }
  match parse_login_issued(&v) {
    Some(issued) => Ok(PickleSocialOutcome::Issued(issued)),
    None => Err(PickleApiError::Parse("登录响应缺少会话字段".to_string())),
  }
}

// ---------- JWT 解析与刷新链（一次性轮换） ----------

fn decode_jwt_payload(jwt: &str) -> Option<Value> {
  let parts: Vec<&str> = jwt.split('.').collect();
  if parts.len() < 2 {
    return None;
  }
  let payload = parts[1].trim_end_matches('=');
  let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
    .decode(payload.as_bytes())
    .ok()?;
  serde_json::from_slice(&bytes).ok()
}

fn jwt_exp_ms(jwt: &str) -> (u64, Option<u64>, Option<String>) {
  let Some(v) = decode_jwt_payload(jwt) else {
    return (0, None, None);
  };
  let num_ms = |key: &str| -> Option<u64> {
    let n = v.get(key)?;
    let secs = n.as_u64().or_else(|| n.as_f64().map(|f| f as u64))?;
    Some(secs.saturating_mul(1000))
  };
  let exp = num_ms("exp").unwrap_or(0);
  let sexp = num_ms("sexp");
  let sid = v
    .get("sid")
    .and_then(|x| x.as_str())
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(str::to_string);
  (exp, sexp, sid)
}

pub fn session_from_issued(
  issued: &PickleLoginIssued,
  method: &str,
  profile: &str,
) -> PickleSession {
  let now = now_ms();
  let (exp, sexp, sid) = jwt_exp_ms(&issued.login_session_jwt);
  PickleSession {
    login_session_token: issued.login_session_token.clone(),
    access_jwt: Some(issued.login_session_jwt.clone()),
    access_exp_ms: exp,
    sid,
    user_id: if issued.user_id.trim().is_empty() {
      None
    } else {
      Some(issued.user_id.clone())
    },
    expires_at_ms: sexp.unwrap_or_else(|| now.saturating_add(7 * 86_400_000)),
    login_method: method.to_string(),
    character_room_id: None,
    passive_access_only: false,
    profile: normalize_pickle_profile(profile),
    created_at_ms: now,
    updated_at_ms: now,
  }
}

/// v36：「电脑端唯一主人 + 同步短票」：移动端（iOS / Android）接收电脑端同步包下发的有效 5 分钟 access_jwt，
/// 以 `passive_access_only: true` 写入本地 pickle_sessions.json；电脑端不采用。（绝不包含 ls_ 刷新链）
pub fn adopt_passive_short_tickets(
  tickets: &std::collections::BTreeMap<String, crate::storage::PickleShortTicket>,
) {
  if cfg!(desktop) {
    return;
  }
  ensure_sessions_loaded();
  for (uuid_raw, ticket) in tickets {
    let uuid = uuid_raw.trim();
    let jwt = ticket.access_jwt.trim();
    if uuid.is_empty() || jwt.is_empty() {
      continue;
    }
    match get_session(uuid) {
      Some(existing) if !existing.passive_access_only => {
        // 本机存在真实登录链（不会在移动端发生）——绝不覆盖。
        continue;
      }
      Some(existing) => {
        if ticket.updated_at_ms >= existing.updated_at_ms
          && ticket.access_exp_ms >= existing.access_exp_ms
        {
          let mut next = existing;
          next.access_jwt = Some(jwt.to_string());
          next.access_exp_ms = ticket.access_exp_ms;
          if ticket.user_id.is_some() {
            next.user_id = ticket.user_id.clone();
          }
          if ticket.character_room_id.is_some() {
            next.character_room_id = ticket.character_room_id.clone();
          }
          next.updated_at_ms = ticket.updated_at_ms.max(next.updated_at_ms);
          save_session(uuid, next);
        }
      }
      None => {
        let now = now_ms();
        let profile = get_account_options(uuid).profile;
        save_session(
          uuid,
          PickleSession {
            login_session_token: String::new(),
            access_jwt: Some(jwt.to_string()),
            access_exp_ms: ticket.access_exp_ms,
            sid: None,
            user_id: ticket.user_id.clone(),
            expires_at_ms: ticket.access_exp_ms,
            login_method: "synced".to_string(),
            character_room_id: ticket.character_room_id.clone(),
            passive_access_only: true,
            profile,
            created_at_ms: now,
            updated_at_ms: ticket.updated_at_ms,
          },
        );
      }
    }
  }
}

/// 电脑端把当前有效短票（access_jwt / exp / user_id / character_room_id）打包给同步包（绝不含 ls_ 刷新链）。
pub fn export_short_tickets_for(
  uuids: &[String],
) -> std::collections::BTreeMap<String, crate::storage::PickleShortTicket> {
  let mut out = std::collections::BTreeMap::new();
  for uuid in uuids {
    let Some(sess) = get_session(uuid) else {
      continue;
    };
    if sess.passive_access_only {
      continue;
    }
    let Some(jwt) = sess
      .access_jwt
      .as_deref()
      .map(str::trim)
      .filter(|s| !s.is_empty())
    else {
      continue;
    };
    if sess.access_exp_ms > 0 && sess.access_exp_ms <= now_ms() {
      continue;
    }
    out.insert(
      uuid.trim().to_string(),
      crate::storage::PickleShortTicket {
        access_jwt: jwt.to_string(),
        access_exp_ms: sess.access_exp_ms,
        user_id: sess.user_id.clone(),
        character_room_id: sess.character_room_id.clone(),
        updated_at_ms: sess.updated_at_ms,
      },
    );
  }
  out
}

pub async fn refresh_login_session(
  uuid: &str,
  proxy_url: Option<&url::Url>,
  opts: &PickleAccountOptions,
  timezone: Option<&str>,
  login_session_token: &str,
) -> Result<PickleLoginIssued, PickleApiError> {
  // v36 硬性铁律：「电脑端唯一主人」——iOS 端绝不调用 /api/login-sessions/refresh。
  if cfg!(target_os = "ios") {
    return Err(PickleApiError::PassiveTicketExpired);
  }
  let client = account_client(uuid, proxy_url, 25)?;
  let mut headers = headers_with_bearer(uuid, opts, timezone, None, true);
  headers.insert("x-pickle-login-session-rotation", HeaderValue::from_static("1"));
  let url = format!("{}/api/login-sessions/refresh", api_base());
  let body = json!({ "login_session_token": login_session_token.trim() });
  jitter_sleep(150, 550).await;
  let resp = client
    .post(&url)
    .headers(headers)
    .json(&body)
    .timeout(Duration::from_secs(25))
    .send()
    .await
    .map_err(|e| PickleApiError::Network(crate::protocol_client::format_reqwest_error(&e)))?;
  let status = resp.status().as_u16();
  let hdrs = resp.headers().clone();
  let bytes = resp
    .bytes()
    .await
    .map_err(|e| PickleApiError::Network(crate::protocol_client::format_reqwest_error(&e)))?
    .to_vec();
  if !(200..300).contains(&status) {
    return Err(classify_error(status, &hdrs, &bytes));
  }
  let v: Value = serde_json::from_slice(&bytes).map_err(|e| PickleApiError::Parse(e.to_string()))?;
  let jwt = v
    .get("login_session_jwt")
    .and_then(|x| x.as_str())
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(str::to_string)
    .ok_or_else(|| PickleApiError::Parse("刷新响应缺少 login_session_jwt".to_string()))?;
  let token = v
    .get("login_session_token")
    .and_then(|x| x.as_str())
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(str::to_string)
    .ok_or_else(|| PickleApiError::Parse("刷新响应缺少新的 login_session_token".to_string()))?;
  Ok(PickleLoginIssued {
    user_id: String::new(),
    login_session_jwt: jwt,
    login_session_token: token,
    expires_at: v.get("expires_at").and_then(|x| x.as_str()).unwrap_or("").to_string(),
    status: "refreshed".to_string(),
  })
}

static REFRESH_LOCKS: OnceLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();

fn refresh_lock_for(uuid: &str) -> Arc<tokio::sync::Mutex<()>> {
  let map = REFRESH_LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
  let mut g = map.lock().unwrap_or_else(|e| e.into_inner());
  Arc::clone(
    g.entry(uuid.trim().to_string())
      .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
  )
}

/// v36：桌面端 Pickle 保活续期——只要本地已保存 `ls_…` 刷新链，且 `expires_at` 距离到期不足 4 天（7 天滑动窗口过半），
/// 就主动静默调用一次 `/api/login-sessions/refresh` 续上新的 7 天并原子写回 `pickle_sessions.json`（单飞锁防并发冲突）。
/// 返回 Ok(true) 表示本次确实续期了。移动端（iOS）绝不调用。
pub async fn keepalive_refresh_if_needed(
  uuid: &str,
  proxy_url: Option<&url::Url>,
  opts: &PickleAccountOptions,
  timezone: Option<&str>,
) -> Result<bool, PickleApiError> {
  if cfg!(any(target_os = "ios", target_os = "android")) {
    return Ok(false);
  }
  let lock = refresh_lock_for(uuid);
  let _guard = lock.lock().await;
  let Some(sess) = get_session(uuid) else {
    return Ok(false);
  };
  if sess.passive_access_only || sess.login_session_token.trim().is_empty() {
    return Ok(false);
  }
  let now = now_ms();
  const FOUR_DAYS_MS: u64 = 4 * 86_400_000;
  if sess.expires_at_ms > 0 && sess.expires_at_ms > now.saturating_add(FOUR_DAYS_MS) {
    return Ok(false);
  }
  let issued = refresh_login_session(uuid, proxy_url, opts, timezone, &sess.login_session_token).await?;
  let (exp, sexp, sid) = jwt_exp_ms(&issued.login_session_jwt);
  let mut next = sess;
  next.login_session_token = issued.login_session_token;
  next.access_jwt = Some(issued.login_session_jwt);
  next.access_exp_ms = exp;
  if let Some(s) = sexp {
    next.expires_at_ms = s;
  }
  if sid.is_some() {
    next.sid = sid;
  }
  next.updated_at_ms = now_ms();
  save_session(uuid, next);
  Ok(true)
}

/// 取得当前可用 access JWT：提前 90 秒刷新（单飞）；若刷新时 token 已作废返回 InvalidSession。
pub async fn ensure_access_token(
  uuid: &str,
  proxy_url: Option<&url::Url>,
  opts: &PickleAccountOptions,
  timezone: Option<&str>,
) -> Result<String, PickleApiError> {
  let lock = refresh_lock_for(uuid);
  let _guard = lock.lock().await;
  let Some(sess) = get_session(uuid) else {
    return Err(PickleApiError::Unauthenticated);
  };
  let now = now_ms();
  if sess.passive_access_only {
    // 移动端同步短票：不刷新、不登录，有效就用；过期就友好提示等电脑端在线续票。
    if let Some(jwt) = sess.access_jwt.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
      if sess.access_exp_ms > now.saturating_add(10_000) {
        return Ok(jwt.to_string());
      }
    }
    return Err(PickleApiError::PassiveTicketExpired);
  }
  if let Some(jwt) = sess.access_jwt.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
    if sess.access_exp_ms > now.saturating_add(90_000) {
      return Ok(jwt.to_string());
    }
  }
  match refresh_login_session(uuid, proxy_url, opts, timezone, &sess.login_session_token).await {
    Ok(issued) => {
      let (exp, sexp, sid) = jwt_exp_ms(&issued.login_session_jwt);
      let mut next = sess;
      next.access_jwt = Some(issued.login_session_jwt.clone());
      next.access_exp_ms = exp;
      next.login_session_token = issued.login_session_token;
      if let Some(s) = sexp {
        next.expires_at_ms = s;
      }
      if sid.is_some() {
        next.sid = sid;
      }
      next.updated_at_ms = now_ms();
      save_session(uuid, next);
      Ok(issued.login_session_jwt)
    }
    Err(e) => Err(e),
  }
}

/// 退出登录时尽力吊销本机会话（绝不吊销手机上的其它会话）。
pub async fn revoke_login_session(
  uuid: &str,
  proxy_url: Option<&url::Url>,
  opts: &PickleAccountOptions,
  timezone: Option<&str>,
  login_session_token: &str,
) {
  let token = login_session_token.trim();
  if token.is_empty() {
    return;
  }
  let body = json!({ "login_session_token": token });
  let _ = app_request_json(
    uuid,
    proxy_url,
    opts,
    timezone,
    Method::POST,
    "/api/login-sessions/revoke",
    None,
    true,
    Some(body),
    15,
  )
  .await;
}

// ---------- 账号 / 会话（/api/session 状态机 + 等待队列 + 额度） ----------

#[derive(Debug, Clone)]
pub struct PickleAccountStatus {
  pub user_id: String,
  pub display_name: Option<String>,
  pub handle: Option<String>,
  pub avatar_url: Option<String>,
  pub character_room_id: String,
  pub character_name: Option<String>,
  pub plan: Option<String>,
  pub quota_text: Option<String>,
  pub quota_percent: Option<u8>,
  pub quota_detail: Option<QuotaDetail>,
  pub ios_min_build: Option<String>,
  pub android_min_build: Option<String>,
}

pub enum PickleSessionOutcome {
  Ready(PickleAccountStatus),
  Waitlist(String),
  NeedsAuth(String),
  Failed(String),
}

pub struct PickleStatusReport {
  pub outcome: PickleSessionOutcome,
  /// 本次自动首次锁定 / 过旧升级得到的新 Build 锁（Some 时调用方应写回账号并持久化）。
  pub build_lock: Option<PickleBuildLock>,
  pub error: Option<PickleApiError>,
}

fn waitlist_token_in(text: &str) -> Option<String> {
  let low = text.trim().to_ascii_lowercase();
  if WAIT_STATE_TOKENS.iter().any(|w| low.contains(w)) {
    Some(low)
  } else {
    None
  }
}

/// 检查 /api/session 或 /api/profile 响应里是否处于等待队列（invite_waitlist_joined / region_waitlist_joined 等）。
/// 同时识别字符串状态值与 onboarding 里的布尔标志（如 `onboarding.invite_waitlist_joined == true`）。
pub fn detect_wait_state(v: &Value) -> Option<String> {
  let mut candidates: Vec<String> = Vec::new();
  for key in [
    "state",
    "status",
    "entry",
    "account_state",
    "onboarding_state",
    "gate",
    "access_state",
  ] {
    if let Some(s) = v.get(key).and_then(|x| x.as_str()) {
      candidates.push(s.to_string());
    }
  }
  if let Some(ob) = v.get("onboarding") {
    for key in ["state", "status", "stage", "entry"] {
      if let Some(s) = ob.get(key).and_then(|x| x.as_str()) {
        candidates.push(s.to_string());
      }
    }
  }
  for c in candidates {
    if let Some(tok) = waitlist_token_in(&c) {
      return Some(tok);
    }
  }
  const BOOL_KEYS: &[&str] = &[
    "invite_waitlist_joined",
    "region_waitlist_joined",
    "phone_verification_required",
    "invite_only",
    "invite_required",
    "waitlist",
    "needs_invite",
  ];
  for src in [
    Some(v),
    v.get("onboarding"),
    v.get("waitlist"),
    v.get("account"),
    v.get("gate"),
    v.get("flags"),
  ] {
    let Some(obj) = src.and_then(|x| x.as_object()) else {
      continue;
    };
    for k in BOOL_KEYS {
      if obj.get(*k).and_then(|x| x.as_bool()) == Some(true) {
        return Some((*k).to_string());
      }
    }
  }
  None
}

/// 拉取 `/api/profile?region=<大区>`（等待队列标志 / 展示名等）。
async fn fetch_profile_value(
  uuid: &str,
  proxy_url: Option<&url::Url>,
  opts: &PickleAccountOptions,
  timezone: Option<&str>,
  jwt: &str,
) -> Result<Value, PickleApiError> {
  let (region, _) = region_for_timezone(timezone);
  let path = format!("/api/profile?region={}", url_segment_encode(&region));
  app_request_json(
    uuid,
    proxy_url,
    opts,
    timezone,
    Method::GET,
    &path,
    Some(jwt),
    true,
    None,
    20,
  )
  .await
}

fn humanize_iso(raw: &str) -> Option<String> {
  let t = raw.trim();
  if t.is_empty() {
    return None;
  }
  let core = t.trim_end_matches('Z');
  let core = core.split('.').next().unwrap_or(core);
  let pretty = core.replace('T', " ");
  let cut: String = pretty.chars().take(16).collect();
  if cut.len() >= 10 {
    if t.ends_with('Z') {
      Some(format!("{cut} UTC"))
    } else {
      Some(cut)
    }
  } else {
    None
  }
}

/// 解析 credits（session.credits 或 SSE usage.credits）→ (quota_text, quota_percent, quota_detail)。
pub fn parse_credits(
  credits: Option<&Value>,
) -> (Option<String>, Option<u8>, Option<QuotaDetail>) {
  let Some(c) = credits else {
    return (None, None, None);
  };
  let allowance = c.get("allowance").and_then(|x| x.as_i64()).unwrap_or(0);
  let remaining = c.get("remaining").and_then(|x| x.as_i64()).unwrap_or(0);
  let used = c
    .get("used")
    .and_then(|x| x.as_i64())
    .unwrap_or(allowance.saturating_sub(remaining));
  let bonus = c.get("bonus").and_then(|x| x.as_i64()).unwrap_or(0);
  let exhausted = c.get("exhausted").and_then(|x| x.as_bool()).unwrap_or(false);
  let reset_at = c.get("reset_at").and_then(|x| x.as_str()).unwrap_or("");
  let period = c.get("period").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
  let pct_remaining: u8 = if allowance > 0 {
    (((remaining.max(0) as f64) / (allowance as f64)) * 100.0)
      .round()
      .clamp(0.0, 100.0) as u8
  } else if exhausted {
    0
  } else {
    0
  };
  let used_pct: u8 = 100u8.saturating_sub(pct_remaining);
  let quota_text = if exhausted {
    format!("已用尽（剩余 {remaining}/{allowance}）")
  } else {
    format!("剩余 {pct_remaining}%（{remaining}/{allowance}）")
  };
  let plan_label = if period.is_empty() {
    "额度".to_string()
  } else {
    format!("额度 · {period}")
  };
  let plan_value = format!("剩余 {pct_remaining}%（{remaining} / {allowance}）");
  let plan_subtext = humanize_iso(reset_at);
  let extra_label = if bonus > 0 {
    Some("赠送额度".to_string())
  } else {
    None
  };
  let extra_value = if bonus > 0 {
    Some(format!("剩余 {bonus}"))
  } else {
    None
  };
  let detail = QuotaDetail {
    plan_label,
    plan_value,
    plan_subtext,
    plan_used_percent: Some(used_pct),
    extra_label,
    extra_value,
    extra_subtext: None,
    extra_used_percent: None,
  };
  (Some(quota_text), Some(pct_remaining), Some(detail))
}

pub fn parse_account_status(v: &Value) -> PickleAccountStatus {
  let credits = v.get("credits");
  let (quota_text, quota_percent, quota_detail) = parse_credits(credits);
  let str_opt = |key: &str| -> Option<String> {
    v.get(key)
      .and_then(|x| x.as_str())
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .map(str::to_string)
  };
  PickleAccountStatus {
    user_id: str_opt("user_id").unwrap_or_default(),
    display_name: str_opt("display_name"),
    handle: str_opt("handle"),
    avatar_url: str_opt("profile_avatar_url").or_else(|| str_opt("character_avatar_url")),
    character_room_id: str_opt("character_room_id").unwrap_or_default(),
    character_name: str_opt("character_name"),
    plan: str_opt("plan"),
    quota_text,
    quota_percent,
    quota_detail,
    ios_min_build: str_opt("ios_min_build"),
    android_min_build: str_opt("android_min_build"),
  }
}

pub fn build_is_older(current: &str, minimum: &str) -> bool {
  let c = current.trim();
  let m = minimum.trim();
  if c.is_empty() || m.is_empty() {
    return false;
  }
  match (c.parse::<u64>(), m.parse::<u64>()) {
    (Ok(a), Ok(b)) => a < b,
    _ => c.to_ascii_lowercase() < m.to_ascii_lowercase(),
  }
}

async fn post_session_once(
  uuid: &str,
  proxy_url: Option<&url::Url>,
  opts: &PickleAccountOptions,
  timezone: Option<&str>,
  jwt: &str,
) -> Result<Value, PickleApiError> {
  let profile = normalize_pickle_profile(&opts.profile);
  let build = effective_client_build(&profile, opts);
  let version = effective_client_version(opts);
  let body = json!({
    "bgm_library": [],
    "app_version": version,
    "vocabulary": PICKLE_VOCABULARY,
    "rig_ready": true,
    "client_connect_id": uuid::Uuid::new_v4().to_string(),
    "room_demand": "none",
    "platform": profile,
    "app_build": build,
    "device_memory_bytes": 12_262_113_280u64,
    "establishment_aware": true,
    "world_ready": false
  });
  app_request_json(
    uuid,
    proxy_url,
    opts,
    timezone,
    Method::POST,
    "/api/session",
    Some(jwt),
    true,
    Some(body),
    35,
  )
  .await
}

/// 首次锁定或过旧升级时，用当前缓存的官网最新 Build 生成新的 Build 锁。
fn fresh_build_lock_from_cache() -> PickleBuildLock {
  let ep = cached_endpoints();
  PickleBuildLock {
    ios_build: ep.released_build,
    android_build: ep.released_android_build,
    locked_at_ms: now_ms(),
  }
}

/// 拉取 /api/session（含状态机轮询、等待队列识别、min_build 过旧自动升级并重锁 Build）。
pub async fn fetch_account_status(
  uuid: &str,
  proxy_url: Option<&url::Url>,
  options: &PickleAccountOptions,
  timezone: Option<&str>,
) -> PickleStatusReport {
  let profile = normalize_pickle_profile(&options.profile);
  ensure_endpoints_fresh(proxy_url, &profile).await;
  let mut opts = options.clone();
  opts.profile = profile.clone();
  let mut lock_out: Option<PickleBuildLock> = None;
  let need_initial_lock = opts
    .build_lock
    .as_ref()
    .map(|l| {
      let b = if profile == "android" {
        l.android_build.trim()
      } else {
        l.ios_build.trim()
      };
      b.is_empty()
    })
    .unwrap_or(true);
  if need_initial_lock {
    let lock = fresh_build_lock_from_cache();
    opts.build_lock = Some(lock.clone());
    lock_out = Some(lock);
  }
  let jwt = match ensure_access_token(uuid, proxy_url, &opts, timezone).await {
    Ok(j) => j,
    Err(e) if e.is_auth_error() => {
      return PickleStatusReport {
        outcome: PickleSessionOutcome::NeedsAuth(e.user_message()),
        build_lock: lock_out,
        error: None,
      };
    }
    Err(e) => {
      return PickleStatusReport {
        outcome: PickleSessionOutcome::Failed(String::new()),
        build_lock: lock_out,
        error: Some(e),
      };
    }
  };
  // 每次启动调用一次 register（失败不影响主流程）。
  let _ = app_request_json(
    uuid,
    proxy_url,
    &opts,
    timezone,
    Method::POST,
    "/api/account/register",
    Some(&jwt),
    true,
    Some(json!({})),
    15,
  )
  .await;

  let mut upgrade_retries = 0u32;
  let mut last_state = String::new();
  for _ in 0..12 {
    match post_session_once(uuid, proxy_url, &opts, timezone, &jwt).await {
      Ok(v) => {
        if let Some(wait) = detect_wait_state(&v) {
          return PickleStatusReport {
            outcome: PickleSessionOutcome::Waitlist(wait),
            build_lock: lock_out,
            error: None,
          };
        }
        if upgrade_retries < 2 {
          let cur = effective_client_build(&profile, &opts);
          let min = v
            .get(if profile == "android" {
              "android_min_build"
            } else {
              "ios_min_build"
            })
            .and_then(|x| x.as_str())
            .map(str::to_string);
          if min.as_deref().is_some_and(|m| build_is_older(&cur, m)) {
            upgrade_retries += 1;
            let _ = refresh_endpoints(proxy_url, Some(&ua_for_profile(&profile, &cur))).await;
            let lock = fresh_build_lock_from_cache();
            opts.build_lock = Some(lock.clone());
            lock_out = Some(lock);
            continue;
          }
        }
        let has_payload = v.get("credits").is_some()
          || v.get("entry").is_some()
          || v.get("user_id").is_some();
        if !has_payload {
          if let Some(state) = v.get("state").and_then(|x| x.as_str()) {
            last_state = state.to_string();
            if state == "failed" {
              return PickleStatusReport {
                outcome: PickleSessionOutcome::Failed("Pickle 会话启动失败（state=failed）".to_string()),
                build_lock: lock_out,
                error: None,
              };
            }
            let wait_s = v
              .get("poll_after_s")
              .and_then(|x| x.as_f64())
              .or_else(|| v.get("retry_after_s").and_then(|x| x.as_f64()))
              .unwrap_or(0.8)
              .clamp(0.2, 3.0);
            let ms = (wait_s * 1000.0) as u64;
            tokio::time::sleep(Duration::from_millis(jitter_around_ms(ms, ms / 5))).await;
            continue;
          }
        }
        let st = parse_account_status(&v);
        if st.character_room_id.trim().is_empty() {
          // 尚无 character_room_id：按等待队列处理，并再看 /api/profile 的 onboarding 标志。
          let wait = match fetch_profile_value(uuid, proxy_url, &opts, timezone, &jwt).await {
            Ok(profile) => detect_wait_state(&profile),
            Err(_) => None,
          }
          .unwrap_or_else(|| "invite_waitlist_joined".to_string());
          return PickleStatusReport {
            outcome: PickleSessionOutcome::Waitlist(wait),
            build_lock: lock_out,
            error: None,
          };
        }
        return PickleStatusReport {
          outcome: PickleSessionOutcome::Ready(st),
          build_lock: lock_out,
          error: None,
        };
      }
      Err(PickleApiError::Waitlist(s)) => {
        return PickleStatusReport {
          outcome: PickleSessionOutcome::Waitlist(s),
          build_lock: lock_out,
          error: None,
        };
      }
      Err(PickleApiError::ClientTooOld(_)) if upgrade_retries < 2 => {
        upgrade_retries += 1;
        let cur = effective_client_build(&profile, &opts);
        let _ = refresh_endpoints(proxy_url, Some(&ua_for_profile(&profile, &cur))).await;
        let lock = fresh_build_lock_from_cache();
        opts.build_lock = Some(lock.clone());
        lock_out = Some(lock);
        continue;
      }
      Err(e) if e.is_auth_error() => {
        return PickleStatusReport {
          outcome: PickleSessionOutcome::NeedsAuth(e.user_message()),
          build_lock: lock_out,
          error: None,
        };
      }
      Err(e) => {
        return PickleStatusReport {
          outcome: PickleSessionOutcome::Failed(String::new()),
          build_lock: lock_out,
          error: Some(e),
        };
      }
    }
  }
  PickleStatusReport {
    outcome: PickleSessionOutcome::Failed(if last_state.is_empty() {
      "Pickle 会话启动轮询超时".to_string()
    } else {
      format!("Pickle 会话启动轮询超时（最后状态 state={last_state}）")
    }),
    build_lock: lock_out,
    error: None,
  }
}

/// 手动「同步官网最新 Build」：强制刷新 backend-endpoints 并返回新的锁值。
pub async fn sync_latest_build_lock(
  proxy_url: Option<&url::Url>,
  profile: &str,
) -> Result<PickleBuildLock, PickleApiError> {
  let ep = cached_endpoints();
  let _ = refresh_endpoints(proxy_url, Some(&ua_for_profile(profile, &ep.released_build))).await?;
  Ok(fresh_build_lock_from_cache())
}

/// 从 SSE usage 事件提取额度变化（credits / plan 事件）。
pub fn quota_from_usage_event(event: &Value) -> Option<(Option<String>, Option<u8>, Option<QuotaDetail>)> {
  if event.get("event").and_then(|x| x.as_str()) != Some("usage") {
    return None;
  }
  let data = event.get("data")?;
  let kind = data.get("kind").and_then(|x| x.as_str()).unwrap_or("");
  if kind == "credits" {
    return Some(parse_credits(Some(data)));
  }
  if kind == "plan" {
    if let Some(c) = data.get("credits") {
      return Some(parse_credits(Some(c)));
    }
  }
  None
}

// ---------- 房间 / 聊天 / 历史 / 已读 / 附件 ----------

static ROOM_CACHE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();

pub fn pickle_thread_url(room_id: &str) -> String {
  format!("pickle://room/{}", room_id.trim())
}

pub fn parse_room_from_thread_url(url: &str) -> Option<String> {
  let t = url.trim();
  let rest = t.strip_prefix("pickle://room/")?;
  let room = rest.split(['?', '#', '/']).next().unwrap_or("").trim();
  if room.is_empty() {
    None
  } else {
    Some(room.to_string())
  }
}

fn url_segment_encode(seg: &str) -> String {
  let mut out = String::with_capacity(seg.len() * 3);
  for b in seg.as_bytes() {
    let c = *b;
    if c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.' | b'_' | b'~') {
      out.push(c as char);
    } else {
      out.push_str(&format!("%{c:02X}"));
    }
  }
  out
}

fn encode_attachment_path(path: &str) -> String {
  path
    .trim()
    .trim_start_matches('/')
    .split('/')
    .filter(|s| !s.is_empty())
    .map(url_segment_encode)
    .collect::<Vec<_>>()
    .join("/")
}

pub async fn sync_rooms(
  uuid: &str,
  proxy_url: Option<&url::Url>,
  opts: &PickleAccountOptions,
  timezone: Option<&str>,
) -> Result<Value, PickleApiError> {
  let jwt = ensure_access_token(uuid, proxy_url, opts, timezone).await?;
  app_request_json(
    uuid,
    proxy_url,
    opts,
    timezone,
    Method::GET,
    "/api/sync",
    Some(&jwt),
    true,
    None,
    25,
  )
  .await
}

pub async fn resolve_character_room(
  uuid: &str,
  proxy_url: Option<&url::Url>,
  opts: &PickleAccountOptions,
  timezone: Option<&str>,
  bound_thread_url: Option<&str>,
) -> Result<String, PickleApiError> {
  if let Some(hint) = bound_thread_url.and_then(parse_room_from_thread_url) {
    if let Some(m) = ROOM_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock().ok() {
      if let Some(existing) = m.get(uuid.trim()) {
        if existing == &hint {
          return Ok(hint);
        }
      }
    }
    return Ok(hint);
  }
  if let Some(existing) = ROOM_CACHE
    .get_or_init(|| Mutex::new(HashMap::new()))
    .lock()
    .ok()
    .and_then(|g| g.get(uuid.trim()).cloned())
  {
    return Ok(existing);
  }
  // v36：移动端同步短票携带的 character_room_id（无需调 /api/sync 也能直接发消息）。
  if let Some(room) = get_session(uuid)
    .and_then(|s| s.character_room_id)
    .map(|r| r.trim().to_string())
    .filter(|r| !r.is_empty())
  {
    if let Ok(mut g) = ROOM_CACHE
      .get_or_init(|| Mutex::new(HashMap::new()))
      .lock()
    {
      g.insert(uuid.trim().to_string(), room.clone());
    }
    return Ok(room);
  }
  let v = sync_rooms(uuid, proxy_url, opts, timezone).await?;
  let rooms = v
    .get("rooms")
    .and_then(|r| r.as_array())
    .cloned()
    .unwrap_or_default();
  let mut found: Option<String> = None;
  for room in &rooms {
    if room.get("kind").and_then(|k| k.as_str()) == Some("character") {
      if let Some(id) = room.get("room_id").and_then(|x| x.as_str()).filter(|s| !s.trim().is_empty()) {
        found = Some(id.trim().to_string());
        break;
      }
    }
  }
  if found.is_none() {
    for room in &rooms {
      if let Some(id) = room.get("room_id").and_then(|x| x.as_str()).filter(|s| !s.trim().is_empty()) {
        found = Some(id.trim().to_string());
        break;
      }
    }
  }
  let room = found.ok_or_else(|| PickleApiError::Parse("未找到 Pickle 主会话房间（/api/sync 无房间）".to_string()))?;
  if let Ok(mut g) = ROOM_CACHE
    .get_or_init(|| Mutex::new(HashMap::new()))
    .lock()
  {
    g.insert(uuid.trim().to_string(), room.clone());
  }
  Ok(room)
}

#[allow(clippy::too_many_arguments)]
pub async fn send_message(
  uuid: &str,
  proxy_url: Option<&url::Url>,
  opts: &PickleAccountOptions,
  timezone: Option<&str>,
  room: &str,
  text: &str,
  client_msg_id: &str,
  attachment_refs: &[String],
) -> Result<Value, PickleApiError> {
  let jwt = ensure_access_token(uuid, proxy_url, opts, timezone).await?;
  let mut body = json!({
    "text": text,
    "client_msg_id": client_msg_id,
    "in_call": false
  });
  if !attachment_refs.is_empty() {
    body["attachments"] = json!(attachment_refs);
  }
  let path = format!("/api/rooms/{}/messages", url_segment_encode(room));
  app_request_json(
    uuid,
    proxy_url,
    opts,
    timezone,
    Method::POST,
    &path,
    Some(&jwt),
    true,
    Some(body),
    30,
  )
  .await
}

pub async fn mark_read(
  uuid: &str,
  proxy_url: Option<&url::Url>,
  opts: &PickleAccountOptions,
  timezone: Option<&str>,
  room: &str,
  seq: i64,
) -> Result<Value, PickleApiError> {
  let jwt = ensure_access_token(uuid, proxy_url, opts, timezone).await?;
  let device_id = crate::protocol_identity::pickle_device_id(uuid);
  let body = json!({ "seq": seq, "device_id": device_id });
  let path = format!("/api/rooms/{}/read", url_segment_encode(room));
  app_request_json(
    uuid,
    proxy_url,
    opts,
    timezone,
    Method::PUT,
    &path,
    Some(&jwt),
    true,
    Some(body),
    15,
  )
  .await
}

pub async fn fetch_history_window(
  uuid: &str,
  proxy_url: Option<&url::Url>,
  opts: &PickleAccountOptions,
  timezone: Option<&str>,
  room: &str,
) -> Result<Value, PickleApiError> {
  let jwt = ensure_access_token(uuid, proxy_url, opts, timezone).await?;
  let path = format!("/api/rooms/{}/history", url_segment_encode(room));
  app_request_json(
    uuid,
    proxy_url,
    opts,
    timezone,
    Method::GET,
    &path,
    Some(&jwt),
    true,
    None,
    25,
  )
  .await
}

pub async fn fetch_history_delta(
  uuid: &str,
  proxy_url: Option<&url::Url>,
  opts: &PickleAccountOptions,
  timezone: Option<&str>,
  room: &str,
  after_seq: i64,
) -> Result<Value, PickleApiError> {
  let jwt = ensure_access_token(uuid, proxy_url, opts, timezone).await?;
  let path = format!(
    "/api/rooms/{}/history/delta?after_seq={}&limit=500",
    url_segment_encode(room),
    after_seq.max(0)
  );
  app_request_json(
    uuid,
    proxy_url,
    opts,
    timezone,
    Method::GET,
    &path,
    Some(&jwt),
    true,
    None,
    25,
  )
  .await
}

// ---------- 附件上传 / 媒体下载 ----------

fn read_attachment_bytes(att: &DirectUploadAttachment) -> Result<Vec<u8>, String> {
  if let Some(path) = att.local_path.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
    if let Ok(bytes) = std::fs::read(path) {
      if !bytes.is_empty() {
        return Ok(bytes);
      }
    }
  }
  let raw = att.data_base64.trim();
  if raw.is_empty() {
    return Err(format!("附件「{}」没有可上传的数据", att.name));
  }
  let payload = if let Some(idx) = raw.find(',') {
    if raw[..idx].contains("base64") {
      &raw[idx + 1..]
    } else {
      raw
    }
  } else {
    raw
  };
  base64::engine::general_purpose::STANDARD
    .decode(payload.trim())
    .map_err(|e| format!("附件「{}」base64 解码失败: {e}", att.name))
}

pub async fn upload_attachment(
  uuid: &str,
  proxy_url: Option<&url::Url>,
  opts: &PickleAccountOptions,
  timezone: Option<&str>,
  att: &DirectUploadAttachment,
) -> Result<String, PickleApiError> {
  let bytes = read_attachment_bytes(att).map_err(PickleApiError::Parse)?;
  let jwt = ensure_access_token(uuid, proxy_url, opts, timezone).await?;
  let client = account_client(uuid, proxy_url, 60)?;
  // 附件上传只带 Bearer + 基础头（不带 X-Client-* / X-Pickle-*）。
  let mut headers = headers_with_bearer(uuid, &PickleAccountOptions::default(), None, Some(&jwt), false);
  let mime = if att.mime_type.trim().is_empty() {
    "application/octet-stream"
  } else {
    att.mime_type.trim()
  };
  match HeaderValue::from_str(mime) {
    Ok(hv) => {
      headers.insert("content-type", hv);
    }
    Err(_) => {
      headers.insert("content-type", HeaderValue::from_static("application/octet-stream"));
    }
  }
  let mut url = Url::parse(&format!("{}/api/attachments", api_base()))
    .map_err(|e| PickleApiError::Parse(e.to_string()))?;
  url
    .query_pairs_mut()
    .append_pair("filename", att.name.trim())
    .append_pair("upload_id", &uuid::Uuid::new_v4().to_string());
  jitter_sleep(150, 550).await;
  let resp = client
    .post(url)
    .headers(headers)
    .body(bytes)
    .timeout(Duration::from_secs(60))
    .send()
    .await
    .map_err(|e| PickleApiError::Network(crate::protocol_client::format_reqwest_error(&e)))?;
  let status = resp.status().as_u16();
  let hdrs = resp.headers().clone();
  let body = resp
    .bytes()
    .await
    .map_err(|e| PickleApiError::Network(crate::protocol_client::format_reqwest_error(&e)))?
    .to_vec();
  if !(200..300).contains(&status) {
    return Err(classify_error(status, &hdrs, &body));
  }
  let v: Value = serde_json::from_slice(&body).map_err(|e| PickleApiError::Parse(e.to_string()))?;
  let r = v
    .get("ref")
    .and_then(|x| x.as_str())
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(str::to_string);
  r.ok_or_else(|| PickleApiError::Parse("附件上传响应缺少 ref".to_string()))
}

static PICKLE_PROXY_HINTS: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();

/// 登记「该代理 / 直连出口对应哪个 Pickle 账号」——供媒体缓存等拿不到账号 uuid 的调用点找到正确账号的独立客户端。
pub fn register_pickle_proxy_hint(uuid: &str, proxy_url: Option<&url::Url>) {
  let map = PICKLE_PROXY_HINTS.get_or_init(|| Mutex::new(HashMap::new()));
  if let Ok(mut g) = map.lock() {
    g.insert(proxy_key(proxy_url), uuid.trim().to_string());
  }
}

/// 传入 proxy 时按出口匹配账号；找不到则回退到任一有本地会话的 Pickle 账号。
pub fn pickle_uuid_for_media(proxy_url: Option<&url::Url>) -> Option<String> {
  ensure_sessions_loaded();
  if let Some(map) = PICKLE_PROXY_HINTS.get() {
    if let Ok(g) = map.lock() {
      if let Some(u) = g.get(&proxy_key(proxy_url)) {
        if get_session(u).is_some() {
          return Some(u.clone());
        }
      }
    }
  }
  if let Some(map) = ACCOUNT_OPTIONS.get() {
    if let Ok(g) = map.lock() {
      for u in g.keys() {
        if get_session(u).is_some() {
          return Some(u.clone());
        }
      }
    }
  }
  sessions_map()
    .lock()
    .ok()
    .and_then(|g| g.keys().next().cloned())
}

/// 供媒体缓存调用（不带账号 uuid）：按 proxy 找到对应账号的独立客户端与 Bearer 登录链。
pub async fn fetch_pickle_media_any(
  proxy_url: Option<&url::Url>,
  media_url: &str,
  timeout_secs: u64,
) -> Option<reqwest::Response> {
  let uuid = pickle_uuid_for_media(proxy_url)?;
  fetch_pickle_media(proxy_url, &uuid, media_url, timeout_secs).await
}

/// 媒体 / 附件下载（只带 Bearer + 基础头，走该账号的独立客户端与账号代理）。
pub async fn fetch_pickle_media(
  proxy_url: Option<&url::Url>,
  uuid: &str,
  media_url: &str,
  timeout_secs: u64,
) -> Option<reqwest::Response> {
  let url = media_url.trim();
  if !url.starts_with("https://") && !url.starts_with("http://") {
    return None;
  }
  let opts = get_account_options(uuid);
  let jwt = ensure_access_token(uuid, proxy_url, &opts, None).await.ok()?;
  let client = account_client(uuid, proxy_url, timeout_secs.max(15)).ok()?;
  let headers = headers_with_bearer(uuid, &opts, None, Some(&jwt), false);
  let resp = client
    .get(url)
    .headers(headers)
    .timeout(Duration::from_secs(timeout_secs.max(15)))
    .send()
    .await
    .ok()?;
  if resp.status().is_success() {
    Some(resp)
  } else {
    None
  }
}

// ---------- 文本解析（<bubble> 拆分） ----------

pub fn split_pickle_bubbles(text: &str) -> Vec<String> {
  let mut out: Vec<String> = Vec::new();
  let mut rest = text;
  loop {
    match rest.find("<bubble>") {
      Some(start) => {
        let before = rest[..start].trim();
        if !before.is_empty() {
          out.push(before.to_string());
        }
        let after = &rest[start + "<bubble>".len()..];
        if let Some(end) = after.find("</bubble>") {
          let inner = after[..end].trim();
          if !inner.is_empty() {
            out.push(inner.to_string());
          }
          rest = &after[end + "</bubble>".len()..];
        } else {
          let inner = after.trim();
          if !inner.is_empty() {
            out.push(inner.to_string());
          }
          rest = "";
          break;
        }
      }
      None => {
        let last = rest.trim();
        if !last.is_empty() {
          out.push(last.to_string());
        }
        break;
      }
    }
  }
  if out.is_empty() {
    let t = text.trim();
    if !t.is_empty() {
      out.push(t.to_string());
    }
  }
  out
}

/// 把 `<bubble>…</bubble>` 多段气泡拆开并用空行连接，保留 Markdown 正文。
pub fn clean_pickle_text(raw: &str) -> String {
  split_pickle_bubbles(raw).join("\n\n").trim().to_string()
}

fn media_from_assistant(data: &Value) -> Vec<GroupMediaAttachment> {
  let base = api_base();
  let mut out: Vec<GroupMediaAttachment> = Vec::new();
  let mut seen: HashSet<String> = HashSet::new();
  let mut push = |url: String, name: Option<String>, kind_hint: Option<&str>| {
    if url.is_empty() || !seen.insert(url.clone()) {
      return;
    }
    let kind = kind_hint
      .map(str::to_string)
      .unwrap_or_else(|| crate::protocol_client::classify_media_kind(&url, None, name.as_deref()).to_string());
    out.push(GroupMediaAttachment {
      kind,
      url,
      mime_type: None,
      name,
      local_path: None,
      text_preview: None,
      size_bytes: None,
      sync_blob_sha256: None,
    });
  };
  let abs_path_url = |raw: &str| -> String {
    let t = raw.trim();
    if t.starts_with("http://") || t.starts_with("https://") {
      t.to_string()
    } else {
      format!("{base}/api/attachments/{}", encode_attachment_path(t))
    }
  };
  let name_of = |raw: &str| -> Option<String> {
    raw.trim()
      .rsplit('/')
      .next()
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .map(percent_decode_light)
  };
  for key in ["attachments", "files"] {
    if let Some(arr) = data.get(key).and_then(|x| x.as_array()) {
      for item in arr {
        if let Some(p) = item.as_str() {
          push(abs_path_url(p), name_of(p), None);
        }
      }
    }
  }
  if let Some(map) = data.get("inline_images").and_then(|x| x.as_object()) {
    for (k, v) in map {
      if let Some(p) = v.as_str() {
        let name = name_of(p).or_else(|| Some(k.clone()));
        push(abs_path_url(p), name, Some("image"));
      }
    }
  }
  if let Some(map) = data.get("inline_files").and_then(|x| x.as_object()) {
    for (k, v) in map {
      if let Some(p) = v.as_str() {
        let name = name_of(p).or_else(|| Some(k.clone()));
        push(abs_path_url(p), name, None);
      }
    }
  }
  out
}

fn percent_decode_light(raw: &str) -> String {
  let bytes = raw.as_bytes();
  let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
  let mut i = 0;
  while i < bytes.len() {
    if bytes[i] == b'%' && i + 2 < bytes.len() {
      if let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
        out.push((h << 4) | l);
        i += 3;
        continue;
      }
    }
    out.push(bytes[i]);
    i += 1;
  }
  String::from_utf8_lossy(&out).to_string()
}

fn hex_val(b: u8) -> Option<u8> {
  match b {
    b'0'..=b'9' => Some(b - b'0'),
    b'a'..=b'f' => Some(b - b'a' + 10),
    b'A'..=b'F' => Some(b - b'A' + 10),
    _ => None,
  }
}

// ---------- SSE 解析 ----------

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PickleSseFrame {
  pub event: Option<String>,
  pub data: String,
  pub retry_ms: Option<u64>,
}

#[derive(Debug, Default)]
pub struct PickleSseParser {
  buf: Vec<u8>,
}

impl PickleSseParser {
  pub fn new() -> Self {
    Self::default()
  }

  pub fn push_bytes(&mut self, chunk: &[u8]) -> Vec<PickleSseFrame> {
    self.buf.extend_from_slice(chunk);
    let mut frames: Vec<PickleSseFrame> = Vec::new();
    let mut event: Option<String> = None;
    let mut data_lines: Vec<String> = Vec::new();
    let mut retry: Option<u64> = None;
    let mut line_start = 0usize;
    let mut i = 0usize;
    while i < self.buf.len() {
      let b = self.buf[i];
      if b == b'\n' || b == b'\r' {
        let line_end = i;
        let consumed: usize;
        if b == b'\r' {
          if i + 1 < self.buf.len() {
            consumed = if self.buf[i + 1] == b'\n' { i + 2 } else { i + 1 };
          } else {
            // 等待下一个 chunk 判断是否为 \r\n
            break;
          }
        } else {
          consumed = i + 1;
        }
        let line = String::from_utf8_lossy(&self.buf[line_start..line_end]).to_string();
        if line.is_empty() {
          if event.is_some() || !data_lines.is_empty() || retry.is_some() {
            frames.push(PickleSseFrame {
              event: event.take(),
              data: data_lines.join("\n"),
              retry_ms: retry.take(),
            });
            data_lines.clear();
          }
        } else if !line.starts_with(':') {
          if let Some(rest) = line.strip_prefix("event:") {
            event = Some(rest.trim().to_string());
          } else if let Some(rest) = line.strip_prefix("data:") {
            data_lines.push(rest.strip_prefix(' ').unwrap_or(rest).to_string());
          } else if let Some(rest) = line.strip_prefix("retry:") {
            if let Ok(v) = rest.trim().parse::<u64>() {
              retry = Some(v);
            }
          }
        }
        line_start = consumed;
        i = consumed;
      } else {
        i += 1;
      }
    }
    if line_start > 0 {
      self.buf.drain(..line_start);
    }
    frames
  }

  pub fn push_chunk(&mut self, chunk: &str) -> Vec<PickleSseFrame> {
    self.push_bytes(chunk.as_bytes())
  }
}

async fn open_events_response(
  uuid: &str,
  proxy_url: Option<&url::Url>,
  opts: &PickleAccountOptions,
  timezone: Option<&str>,
  jwt: &str,
) -> Result<reqwest::Response, String> {
  let client = stream_client(uuid, proxy_url)?;
  let pairs = effective_header_pairs(uuid, opts, timezone, true);
  let mut headers = header_map_from_pairs(&pairs);
  headers.insert("accept", HeaderValue::from_static("text/event-stream"));
  headers.insert("cache-control", HeaderValue::from_static("no-cache"));
  if let Ok(hv) = HeaderValue::from_str(&format!("Bearer {}", jwt.trim())) {
    headers.insert("authorization", hv);
  }
  let url = format!("{}/api/events", api_base());
  let resp = client
    .get(&url)
    .headers(headers)
    .send()
    .await
    .map_err(|e| crate::protocol_client::format_reqwest_error(&e))?;
  let status = resp.status().as_u16();
  if !(200..300).contains(&status) {
    return Err(format!("Pickle 实时流连接失败 HTTP {status}"));
  }
  Ok(resp)
}

// ---------- 审批卡片 / 决策 ----------

pub fn parse_approval_decision(decision: &str) -> (String, Option<String>) {
  let d = decision.trim();
  if let Some(rest) = d.strip_prefix("select:") {
    return ("select".to_string(), Some(rest.trim().to_string()));
  }
  let low = d.to_ascii_lowercase();
  if low.contains("deny") || low.contains("decline") || low.contains("reject") || low == "no" {
    return ("decline".to_string(), None);
  }
  if low == "cancel" {
    return ("cancel".to_string(), None);
  }
  if low.contains("confirm") {
    return ("confirm".to_string(), None);
  }
  if low.contains("approve") || low.contains("allow") || low == "yes" || low == "ok" {
    return ("approve".to_string(), None);
  }
  ("confirm".to_string(), None)
}

pub fn approval_from_event(
  data: &Value,
  room: &str,
  partial_text: &str,
) -> Option<DirectApprovalRequest> {
  let req = data.get("request")?;
  let request_id = data
    .get("id")
    .and_then(|x| x.as_str())
    .or_else(|| req.get("id").and_then(|x| x.as_str()))
    .map(str::trim)
    .filter(|s| !s.is_empty())?
    .to_string();
  let kind = req
    .get("kind")
    .and_then(|x| x.as_str())
    .unwrap_or("choice")
    .to_string();
  let question = req
    .get("question")
    .and_then(|x| x.as_str())
    .unwrap_or("")
    .trim()
    .to_string();
  let mut options: Vec<DirectApprovalOption> = Vec::new();
  if let Some(arr) = req.get("options").and_then(|x| x.as_array()) {
    for o in arr {
      let id = o.get("id").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
      let label = o.get("label").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
      if id.is_empty() || label.is_empty() {
        continue;
      }
      options.push(DirectApprovalOption {
        label,
        decision: format!("select:{id}"),
        destructive: false,
      });
    }
  }
  if options.is_empty() {
    options.push(DirectApprovalOption {
      label: "允许".to_string(),
      decision: "approve".to_string(),
      destructive: false,
    });
    options.push(DirectApprovalOption {
      label: "拒绝".to_string(),
      decision: "decline".to_string(),
      destructive: true,
    });
  }
  let summary = if question.is_empty() {
    if partial_text.trim().is_empty() {
      format!("Pickle 请求确认（{kind}）")
    } else {
      partial_text.trim().to_string()
    }
  } else {
    question
  };
  Some(DirectApprovalRequest {
    provider: "pickle".to_string(),
    approval_id: request_id,
    conversation_id: Some(room.to_string()),
    dispatch_id: None,
    display_hint: Some(kind),
    message_revision: None,
    allow_always_scope: None,
    input_mode: None,
    input_placeholder: None,
    summary,
    options,
  })
}

pub async fn post_request_answer(
  uuid: &str,
  proxy_url: Option<&url::Url>,
  opts: &PickleAccountOptions,
  timezone: Option<&str>,
  request_id: &str,
  decision: &str,
) -> Result<Value, PickleApiError> {
  let jwt = ensure_access_token(uuid, proxy_url, opts, timezone).await?;
  let (action, option_id) = parse_approval_decision(decision);
  let mut body = json!({ "action": action, "in_call": false });
  if let Some(oid) = option_id {
    body["option_id"] = json!(oid);
  }
  let path = format!("/api/chat/requests/{}/answer", url_segment_encode(request_id));
  app_request_json(
    uuid,
    proxy_url,
    opts,
    timezone,
    Method::POST,
    &path,
    Some(&jwt),
    true,
    Some(body),
    20,
  )
  .await
}

// ---------- 实时流回合 ----------

enum PicklePumpOutcome {
  Final {
    text: String,
    media: Vec<GroupMediaAttachment>,
    seq: i64,
  },
  Approval {
    partial_text: String,
    approval: DirectApprovalRequest,
  },
  Timeout {
    partial: String,
    message: String,
  },
  /// v39.7.1：实时流被对端断开 / 收到后正常关闭（Ok(None)）——与 Error(网络报错) 一样属于真实的流中断，不是「对方静默」。
  Disconnected {
    partial: String,
    message: String,
  },
  Error(String),
}

fn push_progress(
  progress_tx: &Option<tokio::sync::mpsc::UnboundedSender<String>>,
  text: &str,
  last_push_ms: &mut u64,
  force: bool,
) {
  if text.trim().is_empty() {
    return;
  }
  let now = now_ms();
  if force || now.saturating_sub(*last_push_ms) >= 120 {
    if let Some(tx) = progress_tx {
      let _ = tx.send(text.to_string());
    }
    *last_push_ms = now;
  }
}

async fn pump_pickle_reply(
  mut resp: reqwest::Response,
  room: &str,
  progress_tx: Option<tokio::sync::mpsc::UnboundedSender<String>>,
  deadline_secs: u64,
) -> PicklePumpOutcome {
  let mut parser = PickleSseParser::new();
  let mut partial = String::new();
  let mut last_push_ms: u64 = 0;
  let deadline = tokio::time::Instant::now() + Duration::from_secs(deadline_secs);
  loop {
    let chunk_res = tokio::select! {
      _ = tokio::time::sleep_until(deadline) => {
        return PicklePumpOutcome::Timeout {
          partial: partial.clone(),
          message: if partial.is_empty() { "等待 Pickle 回复超时".to_string() } else { String::new() },
        };
      }
      res = resp.chunk() => res,
    };
    let chunk = match chunk_res {
      Ok(Some(c)) => c,
      Ok(None) => {
        // v39.7.1：实时流提前结束 / 被断开 —— 与超时区分开，空正文时返回 FallbackWebView 如实报错。
        return PicklePumpOutcome::Disconnected {
          partial: partial.clone(),
          message: if partial.is_empty() {
            "Pickle 实时流已断开".to_string()
          } else {
            String::new()
          },
        };
      }
      Err(e) => {
        return PicklePumpOutcome::Error(crate::protocol_client::format_reqwest_error(&e));
      }
    };
    for frame in parser.push_bytes(&chunk) {
      let Some(ev) = frame.event.as_deref() else {
        continue;
      };
      if frame.data.trim().is_empty() {
        continue;
      }
      let Ok(data) = serde_json::from_str::<Value>(&frame.data) else {
        continue;
      };
      if ev != "chat" {
        continue;
      }
      let kind = data.get("kind").and_then(|k| k.as_str()).unwrap_or("");
      match kind {
        "assistant_partial" => {
          let raw = data.get("text").and_then(|t| t.as_str()).unwrap_or("");
          let clean = clean_pickle_text(raw);
          if !clean.is_empty() && clean != partial {
            partial = clean.clone();
            push_progress(&progress_tx, &clean, &mut last_push_ms, false);
          }
        }
        "activity" => {
          if partial.is_empty() {
            let label = data
              .get("label")
              .and_then(|l| l.as_str())
              .map(str::trim)
              .filter(|s| !s.is_empty());
            let state = data.get("state").and_then(|s| s.as_str()).unwrap_or("");
            let msg = if let Some(l) = label {
              format!("⏳ {l}")
            } else if state == "thinking" {
              "思考中…".to_string()
            } else {
              String::new()
            };
            if !msg.is_empty() {
              push_progress(&progress_tx, &msg, &mut last_push_ms, false);
            }
          }
        }
        "assistant" => {
          let raw = data.get("text").and_then(|t| t.as_str()).unwrap_or("");
          let text = clean_pickle_text(raw);
          let final_text = if text.trim().is_empty() {
            partial.clone()
          } else {
            text
          };
          let seq = data.get("seq").and_then(|s| s.as_i64()).unwrap_or(0);
          push_progress(&progress_tx, &final_text, &mut last_push_ms, true);
          let media = media_from_assistant(&data);
          return PicklePumpOutcome::Final {
            text: final_text,
            media,
            seq,
          };
        }
        "agent_request" => {
          if let Some(ap) = approval_from_event(&data, room, &partial) {
            return PicklePumpOutcome::Approval {
              partial_text: partial.clone(),
              approval: ap,
            };
          }
        }
        _ => {}
      }
    }
  }
}

fn pump_outcome_to_protocol(
  outcome: PicklePumpOutcome,
  room: &str,
) -> ProtocolOutcome<ProtocolReply> {
  match outcome {
    PicklePumpOutcome::Final { text, media, seq: _ } => ProtocolOutcome::Ok(ProtocolReply {
      text,
      media,
      thread_url: Some(pickle_thread_url(room)),
    }),
    PicklePumpOutcome::Approval {
      partial_text,
      approval,
    } => ProtocolOutcome::NeedsApproval {
      partial_text,
      thread_url: Some(pickle_thread_url(room)),
      approval,
    },
    PicklePumpOutcome::Timeout { partial, message } => {
      if !partial.trim().is_empty() {
        ProtocolOutcome::Ok(ProtocolReply {
          text: partial,
          media: Vec::new(),
          thread_url: Some(pickle_thread_url(room)),
        })
      } else {
        // v39.7.1：真超时（全程无报错、无正文、无断开）→ 才落「已送达无回复」（收到，主人）。
        eprintln!("[pickle] pump timeout after send (delivered-no-reply): {message}");
        crate::protocol_client::delivered_no_reply(Some(pickle_thread_url(room)))
      }
    }
    PicklePumpOutcome::Disconnected { partial, message } => {
      if !partial.trim().is_empty() {
        ProtocolOutcome::Ok(ProtocolReply {
          text: partial,
          media: Vec::new(),
          thread_url: Some(pickle_thread_url(room)),
        })
      } else {
        // v39.7.1：实时流中途断开（Ok(None)）是真实的流中断，如实返回 FallbackWebView 报错，不回「收到，主人」。
        let msg = if message.trim().is_empty() {
          "Pickle 实时流已断开".to_string()
        } else {
          message
        };
        eprintln!("[pickle] pump disconnected after send: {msg}");
        ProtocolOutcome::FallbackWebView(msg)
      }
    }
    PicklePumpOutcome::Error(e) => {
      ProtocolOutcome::FallbackWebView(format!("Pickle 实时流出错：{e}"))
    }
  }
}

#[allow(clippy::too_many_arguments)]
pub async fn send_and_stream_reply(
  proxy_url: Option<&url::Url>,
  account_uuid: &str,
  timezone: Option<&str>,
  options: &PickleAccountOptions,
  prompt: &str,
  attachments: &[DirectUploadAttachment],
  bound_thread_url: Option<&str>,
  progress_tx: Option<tokio::sync::mpsc::UnboundedSender<String>>,
) -> ProtocolOutcome<ProtocolReply> {
  let profile = normalize_pickle_profile(&options.profile);
  ensure_endpoints_fresh(proxy_url, &profile).await;
  let jwt = match ensure_access_token(account_uuid, proxy_url, options, timezone).await {
    Ok(j) => j,
    Err(e) if e.is_auth_error() => return ProtocolOutcome::NeedsAuth(e.user_message()),
    Err(e) => return ProtocolOutcome::FallbackWebView(e.user_message()),
  };
  let room = match resolve_character_room(account_uuid, proxy_url, options, timezone, bound_thread_url).await {
    Ok(r) => r,
    Err(e) if e.is_auth_error() => return ProtocolOutcome::NeedsAuth(e.user_message()),
    Err(e) => return ProtocolOutcome::FallbackWebView(e.user_message()),
  };
  let mut attachment_refs: Vec<String> = Vec::new();
  for att in attachments {
    match upload_attachment(account_uuid, proxy_url, options, timezone, att).await {
      Ok(r) => attachment_refs.push(r),
      Err(e) if e.is_auth_error() => return ProtocolOutcome::NeedsAuth(e.user_message()),
      Err(e) => {
        return ProtocolOutcome::FallbackWebView(format!("上传附件失败：{}", e.user_message()));
      }
    }
  }
  let resp = match open_events_response(account_uuid, proxy_url, options, timezone, &jwt).await {
    Ok(r) => r,
    Err(e) => return ProtocolOutcome::FallbackWebView(format!("连接 Pickle 实时流失败：{e}")),
  };
  let client_msg_id = uuid::Uuid::new_v4().to_string();
  let text_to_send = if prompt.trim().is_empty() && !attachment_refs.is_empty() {
    "请查看并处理我上传的附件。".to_string()
  } else {
    prompt.to_string()
  };
  match send_message(
    account_uuid,
    proxy_url,
    options,
    timezone,
    &room,
    &text_to_send,
    &client_msg_id,
    &attachment_refs,
  )
  .await
  {
    Ok(_) => {}
    Err(e) if e.is_auth_error() => return ProtocolOutcome::NeedsAuth(e.user_message()),
    Err(e) => {
      return ProtocolOutcome::FallbackWebView(format!("发送 Pickle 消息失败：{}", e.user_message()));
    }
  }
  let outcome = pump_pickle_reply(resp, &room, progress_tx, 240).await;
  if let PicklePumpOutcome::Final { seq, .. } = &outcome {
    if *seq > 0 {
      let _ = mark_read(account_uuid, proxy_url, options, timezone, &room, *seq).await;
    }
  }
  pump_outcome_to_protocol(outcome, &room)
}

#[allow(clippy::too_many_arguments)]
pub async fn resolve_approval_and_wait(
  proxy_url: Option<&url::Url>,
  account_uuid: &str,
  timezone: Option<&str>,
  options: &PickleAccountOptions,
  room: &str,
  request_id: &str,
  decision: &str,
  progress_tx: Option<tokio::sync::mpsc::UnboundedSender<String>>,
) -> ProtocolOutcome<ProtocolReply> {
  let profile = normalize_pickle_profile(&options.profile);
  ensure_endpoints_fresh(proxy_url, &profile).await;
  let jwt = match ensure_access_token(account_uuid, proxy_url, options, timezone).await {
    Ok(j) => j,
    Err(e) if e.is_auth_error() => return ProtocolOutcome::NeedsAuth(e.user_message()),
    Err(e) => return ProtocolOutcome::FallbackWebView(e.user_message()),
  };
  let resp = match open_events_response(account_uuid, proxy_url, options, timezone, &jwt).await {
    Ok(r) => r,
    Err(e) => return ProtocolOutcome::FallbackWebView(format!("连接 Pickle 实时流失败：{e}")),
  };
  if let Err(e) = post_request_answer(account_uuid, proxy_url, options, timezone, request_id, decision).await {
    if e.is_auth_error() {
      return ProtocolOutcome::NeedsAuth(e.user_message());
    }
    return ProtocolOutcome::FallbackWebView(format!("提交 Pickle 授权失败：{}", e.user_message()));
  }
  let outcome = pump_pickle_reply(resp, room, progress_tx, 240).await;
  pump_outcome_to_protocol(outcome, room)
}

// ---------- 账号级实时流中心（PickleEventHub：额度 usage 实时更新） ----------

struct PickleHubHandle {
  tx: tokio::sync::broadcast::Sender<Value>,
  stop: tokio::sync::watch::Sender<bool>,
}

static HUBS: OnceLock<Mutex<HashMap<String, PickleHubHandle>>> = OnceLock::new();

pub fn stop_pickle_hub(uuid: &str) {
  if let Some(hubs) = HUBS.get() {
    if let Ok(mut g) = hubs.lock() {
      if let Some(handle) = g.remove(uuid.trim()) {
        let _ = handle.stop.send(true);
      }
    }
  }
}

/// 确保该账号有一条持久的 `GET /api/events` SSE 实时流（断线按 retry / 指数退避重连）；可重复调用。
pub fn ensure_pickle_hub(
  uuid: &str,
  proxy_url: Option<Url>,
  options: PickleAccountOptions,
  timezone: Option<String>,
) -> bool {
  let hubs = HUBS.get_or_init(|| Mutex::new(HashMap::new()));
  if let Ok(g) = hubs.lock() {
    if let Some(handle) = g.get(uuid.trim()) {
      if !*handle.stop.borrow() {
        return true;
      }
    }
  }
  let (tx, _rx) = tokio::sync::broadcast::channel::<Value>(256);
  let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
  if let Ok(mut g) = hubs.lock() {
    g.insert(
      uuid.trim().to_string(),
      PickleHubHandle {
        tx: tx.clone(),
        stop: stop_tx,
      },
    );
  }
  let uuid_owned = uuid.trim().to_string();
  tauri::async_runtime::spawn(async move {
    pickle_hub_loop(uuid_owned, proxy_url, options, timezone, tx, stop_rx).await;
  });
  true
}

pub fn subscribe_pickle_hub(uuid: &str) -> Option<tokio::sync::broadcast::Receiver<Value>> {
  let hubs = HUBS.get()?;
  let g = hubs.lock().ok()?;
  g.get(uuid.trim()).map(|h| h.tx.subscribe())
}

async fn pickle_hub_loop(
  uuid: String,
  proxy_url: Option<Url>,
  mut options: PickleAccountOptions,
  timezone: Option<String>,
  tx: tokio::sync::broadcast::Sender<Value>,
  mut stop_rx: tokio::sync::watch::Receiver<bool>,
) {
  let mut backoff_ms: u64 = 1000;
  loop {
    if *stop_rx.borrow() {
      break;
    }
    if get_session(&uuid).is_none() {
      tokio::select! {
        _ = tokio::time::sleep(Duration::from_secs(5)) => {}
        _ = stop_rx.changed() => { break; }
      }
      continue;
    }
    let profile = normalize_pickle_profile(&options.profile);
    ensure_endpoints_fresh(proxy_url.as_ref(), &profile).await;
    let jwt = match ensure_access_token(&uuid, proxy_url.as_ref(), &options, timezone.as_deref()).await {
      Ok(j) => j,
      Err(_) => {
        tokio::select! {
          _ = tokio::time::sleep(Duration::from_millis(backoff_ms)) => {}
          _ = stop_rx.changed() => { break; }
        }
        backoff_ms = (backoff_ms.saturating_mul(2)).min(30_000);
        continue;
      }
    };
    let mut resp = match open_events_response(&uuid, proxy_url.as_ref(), &options, timezone.as_deref(), &jwt).await {
      Ok(r) => r,
      Err(_) => {
        tokio::select! {
          _ = tokio::time::sleep(Duration::from_millis(backoff_ms)) => {}
          _ = stop_rx.changed() => { break; }
        }
        backoff_ms = (backoff_ms.saturating_mul(2)).min(30_000);
        continue;
      }
    };
    backoff_ms = 1000;
    let mut parser = PickleSseParser::new();
    let mut retry_ms: Option<u64> = None;
    loop {
      let chunk_res = tokio::select! {
        _ = stop_rx.changed() => { break; }
        res = resp.chunk() => res,
      };
      let chunk = match chunk_res {
        Ok(Some(c)) => c,
        Ok(None) => break,
        Err(_) => break,
      };
      for frame in parser.push_bytes(&chunk) {
        if let Some(r) = frame.retry_ms {
          retry_ms = Some(r);
        }
        if frame.data.trim().is_empty() {
          continue;
        }
        let Ok(data) = serde_json::from_str::<Value>(&frame.data) else {
          continue;
        };
        let ev = json!({
          "event": frame.event.clone().unwrap_or_default(),
          "data": data
        });
        let _ = tx.send(ev);
      }
    }
    if *stop_rx.borrow() {
      break;
    }
    let base_ms = retry_ms.unwrap_or(backoff_ms).clamp(500, 30_000);
    let wait_ms = jitter_around_ms(base_ms, base_ms / 5);
    tokio::select! {
      _ = tokio::time::sleep(Duration::from_millis(wait_ms)) => {}
      _ = stop_rx.changed() => { break; }
    }
    // 重连前重新读取账号选项（用户可能刚切换画像 / 改了请求头）。
    options = get_account_options(&uuid);
  }
  if let Some(hubs) = HUBS.get() {
    if let Ok(mut g) = hubs.lock() {
      if let Some(h) = g.get(&uuid) {
        if *h.stop.borrow() {
          g.remove(&uuid);
        }
      }
    }
  }
}

// ---------- 邀请链接 / 邀请码 ----------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickleInviteCheck {
  pub ok: bool,
  pub code: String,
  pub message: String,
  pub http_status: Option<u16>,
}

/// 从邀请链接里解析邀请码，或接受裸邀请码。
pub fn extract_invite_code(raw: &str) -> String {
  let t = raw.trim();
  if t.is_empty() {
    return String::new();
  }
  let looks_url = t.contains("://") || t.to_ascii_lowercase().starts_with("pickle.com") || t.to_ascii_lowercase().starts_with("www.pickle.com");
  if looks_url {
    let with_scheme = if t.contains("://") {
      t.to_string()
    } else {
      format!("https://{t}")
    };
    if let Ok(u) = Url::parse(&with_scheme) {
      for (k, v) in u.query_pairs() {
        let kl = k.to_ascii_lowercase();
        if matches!(
          kl.as_str(),
          "code" | "invite" | "invite_code" | "invitecode" | "ref" | "c"
        ) && !v.trim().is_empty()
        {
          return v.trim().to_string();
        }
      }
      let segs: Vec<&str> = u.path().split('/').filter(|s| !s.is_empty()).collect();
      if let Some(last) = segs.last() {
        let first = segs.first().map(|s| s.to_ascii_lowercase()).unwrap_or_default();
        if matches!(first.as_str(), "invite" | "i" | "r" | "join" | "inv" | "code") {
          return last.trim().to_string();
        }
      }
    }
    return String::new();
  }
  t.trim_matches(|c: char| c.is_whitespace() || c == '/' || c == '"' || c == '\'')
    .to_string()
}

/// 验证邀请链接 / 邀请码有效性：走账号代理检测链接可达性；若已有本机会话再试探 /api/onboarding/invite-code。
pub async fn verify_invite(
  uuid: &str,
  proxy_url: Option<&url::Url>,
  options: &PickleAccountOptions,
  timezone: Option<&str>,
  raw_input: &str,
) -> PickleInviteCheck {
  let code = extract_invite_code(raw_input);
  if code.is_empty() {
    return PickleInviteCheck {
      ok: false,
      code,
      message: "请输入邀请链接或邀请码".to_string(),
      http_status: None,
    };
  }
  let profile = normalize_pickle_profile(&options.profile);
  ensure_endpoints_fresh(proxy_url, &profile).await;
  let client = match account_client(uuid, proxy_url, 20) {
    Ok(c) => c,
    Err(e) => {
      return PickleInviteCheck {
        ok: false,
        code,
        message: e.user_message(),
        http_status: None,
      };
    }
  };
  let url = format!("https://pickle.com/invite/{}", url_segment_encode(&code));
  let headers = headers_with_bearer(uuid, options, timezone, None, false);
  jitter_sleep(150, 550).await;
  let mut status_out: Option<u16> = None;
  match client
    .get(&url)
    .headers(headers)
    .timeout(Duration::from_secs(20))
    .send()
    .await
  {
    Ok(resp) => {
      let st = resp.status().as_u16();
      status_out = Some(st);
      let text = resp.text().await.unwrap_or_default();
      let low = text.to_ascii_lowercase();
      if st == 404
        || st == 410
        || low.contains("invalid invite")
        || low.contains("invite not found")
        || low.contains("邀请码无效")
        || low.contains("invite expired")
      {
        return PickleInviteCheck {
          ok: false,
          code,
          message: "邀请链接无效或已过期".to_string(),
          http_status: Some(st),
        };
      }
    }
    Err(e) => {
      return PickleInviteCheck {
        ok: false,
        code,
        message: format!("检测失败：{}", crate::protocol_client::format_reqwest_error(&e)),
        http_status: None,
      };
    }
  }
  if get_session(uuid).is_some() {
    if let Ok(jwt) = ensure_access_token(uuid, proxy_url, options, timezone).await {
      let body = json!({ "code": code });
      match app_request_json(
        uuid,
        proxy_url,
        options,
        timezone,
        Method::POST,
        "/api/onboarding/invite-code",
        Some(&jwt),
        true,
        Some(body),
        20,
      )
      .await
      {
        Ok(v) => {
          if let Some(wait) = detect_wait_state(&v) {
            let msg = if wait == "phone_verification_required" {
              "邀请码已提交，但该账号还需要手机验证（请在手机端用对应手机号打开邀请链接接受邀请）".to_string()
            } else {
              format!("邀请码已提交，账号状态：{wait}（等待激活 / 手机验证）")
            };
            return PickleInviteCheck {
              ok: true,
              code,
              message: msg,
              http_status: status_out,
            };
          }
          return PickleInviteCheck {
            ok: true,
            code,
            message: "邀请码验证通过".to_string(),
            http_status: status_out,
          };
        }
        Err(PickleApiError::Waitlist(s)) => {
          return PickleInviteCheck {
            ok: true,
            code,
            message: format!("邀请码已提交，账号状态：{s}"),
            http_status: status_out,
          };
        }
        Err(PickleApiError::Http(_, msg)) => {
          return PickleInviteCheck {
            ok: false,
            code,
            message: format!("邀请码被拒绝：{msg}"),
            http_status: status_out,
          };
        }
        Err(e) => {
          return PickleInviteCheck {
            ok: false,
            code,
            message: e.user_message(),
            http_status: status_out,
          };
        }
      }
    }
  }
  PickleInviteCheck {
    ok: true,
    code,
    message: "邀请链接可访问（如仍处于等待队列，请在手机端用对应手机号打开邀请链接接受邀请后，再点「重新检测 / 登录」）".to_string(),
    http_status: status_out,
  }
}

// ---------- 请求头预览（协议请求头高级设置面板） ----------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickleHeaderPreviewEntry {
  pub name: String,
  pub value: String,
  pub source: String,
}

pub fn preview_effective_headers(
  uuid: &str,
  opts: &PickleAccountOptions,
  timezone: Option<&str>,
) -> Vec<PickleHeaderPreviewEntry> {
  let profile = normalize_pickle_profile(&opts.profile);
  let adv = opts.headers.as_ref();
  let pairs = effective_header_pairs(uuid, opts, timezone, true);
  let mut out = Vec::new();
  for (name, value) in pairs {
    let low = name.to_ascii_lowercase();
    let source: String = match low.as_str() {
      "x-client-build" => {
        if adv.and_then(|h| h.x_client_build.as_deref()).and_then(sanitized_override).is_some() {
          "手动覆盖".to_string()
        } else if opts
          .build_lock
          .as_ref()
          .map(|l| {
            let b = if profile == "android" { l.android_build.trim() } else { l.ios_build.trim() };
            !b.is_empty()
          })
          .unwrap_or(false)
        {
          "账号锁定".to_string()
        } else {
          "官网最新（未锁定）".to_string()
        }
      }
      "x-client-version" => {
        if adv.and_then(|h| h.x_client_version.as_deref()).and_then(sanitized_override).is_some() {
          "手动覆盖".to_string()
        } else {
          "默认".to_string()
        }
      }
      "user-agent" => {
        if adv.and_then(|h| h.user_agent.as_deref()).and_then(sanitized_override).is_some() {
          "手动覆盖".to_string()
        } else {
          "按画像自动生成".to_string()
        }
      }
      "accept-language" => {
        if adv.and_then(|h| h.accept_language.as_deref()).and_then(sanitized_override).is_some() {
          "手动覆盖".to_string()
        } else {
          "默认".to_string()
        }
      }
      "x-client-timezone" => "跟随账号时区".to_string(),
      "x-pickle-device-region" | "x-pickle-storefront-country" => "按账号时区推导".to_string(),
      "x-client-platform" => "按账号绑定画像".to_string(),
      "x-client-launch-id" => "每账号独立随机（每进程一次）".to_string(),
      _ => {
        if adv
          .map(|h| h.extra_headers.iter().any(|p| p.name.eq_ignore_ascii_case(&name)))
          .unwrap_or(false)
        {
          "自定义".to_string()
        } else {
          "默认".to_string()
        }
      }
    };
    out.push(PickleHeaderPreviewEntry { name, value, source });
  }
  out
}

// ---------- 单元测试 ----------

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn region_mapping_is_us_first_and_storefront_limited() {
    assert_eq!(region_for_timezone(None), ("US".to_string(), Some("us".to_string())));
    assert_eq!(region_for_timezone(Some("Asia/Tokyo")), ("JP".to_string(), Some("jp".to_string())));
    assert_eq!(region_for_timezone(Some("Asia/Seoul")), ("KR".to_string(), Some("kr".to_string())));
    assert_eq!(
      region_for_timezone(Some("America/New_York")),
      ("US".to_string(), Some("us".to_string()))
    );
    assert_eq!(region_for_timezone(Some("Asia/Shanghai")), ("CN".to_string(), None));
    assert_eq!(region_for_timezone(Some("Europe/London")), ("GB".to_string(), None));
  }

  #[test]
  fn headers_never_contain_moltskin_and_override_wins() {
    let opts = PickleAccountOptions {
      profile: "ios".to_string(),
      headers: Some(PickleHeaderAdvanced {
        x_client_version: Some("1.1.23".to_string()),
        x_client_build: Some("209901010000".to_string()),
        user_agent: Some("Pickle/209901010000 CFNetwork/3860.700.1 Darwin/25.6.0".to_string()),
        accept_language: Some("en-US,en;q=0.9".to_string()),
        extra_headers: vec![
          PickleHeaderPair {
            name: "X-Pickle-Language".to_string(),
            value: "en".to_string(),
          },
          PickleHeaderPair {
            name: "x-custom".to_string(),
            value: "moltskin-leak".to_string(),
          },
        ],
      }),
      build_lock: Some(PickleBuildLock {
        ios_build: "202612221829".to_string(),
        android_build: "517552".to_string(),
        locked_at_ms: 1,
      }),
    };
    let pairs = effective_header_pairs("11111111-1111-4111-8111-111111111111", &opts, Some("Asia/Tokyo"), true);
    let map: HashMap<String, String> = pairs
      .iter()
      .map(|(k, v)| (k.to_ascii_lowercase(), v.clone()))
      .collect();
    assert_eq!(map.get("x-client-build").map(String::as_str), Some("209901010000"));
    assert_eq!(map.get("x-client-platform").map(String::as_str), Some("ios"));
    assert_eq!(map.get("x-pickle-device-region").map(String::as_str), Some("JP"));
    assert_eq!(map.get("x-pickle-storefront-country").map(String::as_str), Some("jp"));
    assert_eq!(map.get("x-client-timezone").map(String::as_str), Some("Asia/Tokyo"));
    assert!(!map.contains_key("x-custom"), "含 moltskin 的自定义头必须被丢弃");
    for (k, v) in &pairs {
      assert!(!k.to_ascii_lowercase().contains("moltskin"));
      assert!(!v.to_ascii_lowercase().contains("moltskin"));
    }
  }

  #[test]
  fn android_profile_uses_okhttp_ua_and_locked_build() {
    let opts = PickleAccountOptions {
      profile: "android".to_string(),
      headers: None,
      build_lock: Some(PickleBuildLock {
        ios_build: "202612221829".to_string(),
        android_build: "517552".to_string(),
        locked_at_ms: 1,
      }),
    };
    let pairs = effective_header_pairs("u1", &opts, Some("America/Los_Angeles"), true);
    let map: HashMap<String, String> = pairs.into_iter().map(|(k, v)| (k.to_ascii_lowercase(), v)).collect();
    assert_eq!(map.get("user-agent").map(String::as_str), Some("okhttp/4.12.0"));
    assert_eq!(map.get("x-client-platform").map(String::as_str), Some("android"));
    assert_eq!(map.get("x-client-build").map(String::as_str), Some("517552"));
    assert_eq!(map.get("x-pickle-device-region").map(String::as_str), Some("US"));
    assert_eq!(map.get("x-pickle-storefront-country").map(String::as_str), Some("us"));
  }

  #[test]
  fn validate_custom_header_blocks_moltskin() {
    assert!(validate_custom_header("x-test", "moltskin-159").is_err());
    assert!(validate_custom_header("x-test", "MoLtSkIn").is_err());
    assert!(validate_custom_header("x-test", "ok-value").is_ok());
    assert!(validate_custom_header("x test", "v").is_err());
    assert!(validate_custom_header("host", "example.com").is_err());
    assert!(validate_custom_header("", "v").is_err());
  }

  #[test]
  fn split_bubbles_keeps_markdown_and_orders() {
    let raw = "<bubble>第一段 **粗体**</bubble>\n<bubble>第二段</bubble>";
    assert_eq!(split_pickle_bubbles(raw), vec!["第一段 **粗体**".to_string(), "第二段".to_string()]);
    assert_eq!(clean_pickle_text(raw), "第一段 **粗体**\n\n第二段");
    assert_eq!(clean_pickle_text("纯文本回复"), "纯文本回复");
    assert_eq!(clean_pickle_text("前导文字<bubble>气泡</bubble>尾"), "前导文字\n\n气泡\n\n尾");
  }

  #[test]
  fn sse_parser_handles_crlf_multiline_and_retry() {
    let mut parser = PickleSseParser::new();
    let frames = parser.push_chunk("retry: 1500\r\n\r\nevent: chat\r\ndata: {\"kind\":\"user\"}\r\n\r\n");
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].event.as_deref(), Some("chat"));
    assert_eq!(frames[0].data, "{\"kind\":\"user\"}");
    assert_eq!(frames[0].retry_ms, Some(1500));

    let split_a = "event: chat\ndata: line1\ndata: line2\n\n";
    let mut parser2 = PickleSseParser::new();
    let mut got = parser2.push_chunk(&split_a[..split_a.len() / 2]);
    got.extend(parser2.push_chunk(&split_a[split_a.len() / 2..]));
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].data, "line1\nline2");

    let mut parser3 = PickleSseParser::new();
    let f = parser3.push_chunk(": comment\n\nevent: usage\ndata: {\"kind\":\"credits\"}\n\n");
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].event.as_deref(), Some("usage"));
  }

  #[test]
  fn phone_normalization_us_first() {
    assert_eq!(normalize_phone_e164("4155550123").unwrap(), "+14155550123");
    assert_eq!(normalize_phone_e164("+1 415-555-0123").unwrap(), "+14155550123");
    assert_eq!(normalize_phone_e164("+81 90 1234 5678").unwrap(), "+819012345678");
    assert!(normalize_phone_e164("abc").is_err());
    assert!(normalize_phone_e164("").is_err());
  }

  #[test]
  fn invite_code_extraction() {
    assert_eq!(extract_invite_code("https://pickle.com/invite/ABC123"), "ABC123");
    assert_eq!(
      extract_invite_code("https://pickle.com/i/xyz?ref=1"),
      "xyz"
    );
    assert_eq!(extract_invite_code("https://pickle.com/?invite=CODE99"), "CODE99");
    assert_eq!(extract_invite_code("  RAWCODE "), "RAWCODE");
    assert_eq!(extract_invite_code(""), "");
  }

  #[test]
  fn approval_decision_mapping() {
    assert_eq!(parse_approval_decision("select:opt1"), ("select".to_string(), Some("opt1".to_string())));
    assert_eq!(parse_approval_decision("approve"), ("approve".to_string(), None));
    assert_eq!(parse_approval_decision("decline"), ("decline".to_string(), None));
    assert_eq!(parse_approval_decision("deny"), ("decline".to_string(), None));
    assert_eq!(parse_approval_decision("confirm"), ("confirm".to_string(), None));
  }

  #[test]
  fn build_compare() {
    assert!(build_is_older("202611071128", "202612221829"));
    assert!(!build_is_older("202612221829", "202612221829"));
    assert!(build_is_older("517000", "517552"));
    assert!(!build_is_older("", "517552"));
  }

  #[test]
  fn credits_parsing() {
    let credits = json!({
      "allowance": 1000, "used": 250, "remaining": 750, "bonus": 100,
      "exhausted": false, "reset_at": "2027-01-03T00:00:00Z", "period": "weekly"
    });
    let (text, pct, detail) = parse_credits(Some(&credits));
    assert_eq!(pct, Some(75));
    let d = detail.unwrap();
    assert_eq!(d.plan_used_percent, Some(25));
    assert!(d.plan_label.contains("weekly"));
    assert!(d.plan_subtext.unwrap().contains("2027-01-03 00:00"));
    assert!(text.unwrap().contains("75%"));
    assert_eq!(d.extra_label.as_deref(), Some("赠送额度"));
  }

  #[test]
  fn waitlist_detection() {
    assert_eq!(
      detect_wait_state(&json!({"state": "invite_waitlist_joined"})),
      Some("invite_waitlist_joined".to_string())
    );
    assert_eq!(
      detect_wait_state(&json!({"status": "region_waitlist_joined"})),
      Some("region_waitlist_joined".to_string())
    );
    assert_eq!(
      detect_wait_state(&json!({"onboarding": {"invite_waitlist_joined": true, "phone_verification_required": false}})),
      Some("invite_waitlist_joined".to_string())
    );
    assert_eq!(
      detect_wait_state(&json!({"onboarding": {"invite_waitlist_joined": false}})),
      None
    );
    assert_eq!(detect_wait_state(&json!({"state": "core_queued"})), None);
    assert_eq!(detect_wait_state(&json!({"credits": {}})), None);
  }

  #[test]
  fn stytch_callback_parsing() {
    assert_eq!(
      parse_stytch_callback_input("com.pickle.client.auth://google?token=abc123&stytch_token_type=oauth").unwrap(),
      "abc123"
    );
    assert_eq!(parse_stytch_callback_input("rawtoken").unwrap(), "rawtoken");
    assert!(parse_stytch_callback_input("com.pickle.client.auth://google?error=denied").is_err());
    assert!(parse_stytch_callback_input("https://example.com/?token=x").is_err());
  }

  #[test]
  fn thread_url_round_trip() {
    assert_eq!(pickle_thread_url("room-1"), "pickle://room/room-1");
    assert_eq!(parse_room_from_thread_url("pickle://room/room-1"), Some("room-1".to_string()));
    assert_eq!(parse_room_from_thread_url("https://example.com"), None);
  }
}
