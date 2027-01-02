//! 内置纯协议隔离邮箱（Outlook + Gmail）—— Alan Slint V1 第 3 回合新增。
//!
//! 设计原则（与 Muse / Hark 一致）：
//! - 每个邮箱账号独立资料目录 / 独立 Moltskin 159 指纹种子 / 独立代理（首次授权走该账号自己的独立
//!   Moltskin 159 指纹大窗 + 该账号独立代理 IP 拿 OAuth2 refresh_token；Gmail 同时兼容 2FA 应用专用密码）；
//! - 后续日常收发全部走纯 Rust `IMAP + SMTP` 协议（TLS，零网页指纹、低内存）+ 该邮箱绑定的独立代理；
//! - 令牌 / 应用专用密码按账号独立 AES-256-GCM 加密落盘（AAD = 账号 ID，绝不串号）；
//! - 邮件本地缓存（最近 N 封，纯文本正文 + 自动正则提取验证码）；
//! - 不依赖 OpenSSL / 任何 C 库：复用已有 rustls + tokio-rustls + webpki-roots + reqwest。

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

// ---------------------------------------------------------------------------
// 常量
// ---------------------------------------------------------------------------
pub const PROVIDER_OUTLOOK: &str = "outlook";
pub const PROVIDER_GMAIL: &str = "gmail";

const MS_AUTH_URL: &str = "https://login.microsoftonline.com/common/oauth2/v2.0/authorize";
const MS_TOKEN_URL: &str = "https://login.microsoftonline.com/common/oauth2/v2.0/token";
const MS_SCOPE: &str = "offline_access https://outlook.office.com/IMAP.AccessAsUser.All https://outlook.office.com/SMTP.Send";
const GOOGLE_AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const GOOGLE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const GOOGLE_SCOPE: &str = "openid email https://mail.google.com/";

const CACHE_MAX: usize = 60;

fn now_ms() -> u64 {
  SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .map(|d| d.as_millis() as u64)
    .unwrap_or(0)
}

fn form_encode(pairs: &[(&str, String)]) -> String {
  let mut ser = url::form_urlencoded::Serializer::new(String::new());
  for (k, v) in pairs {
    ser.append_pair(k, v);
  }
  ser.finish()
}

// ---------------------------------------------------------------------------
// 数据结构
// ---------------------------------------------------------------------------
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailAccount {
  pub id: String,
  pub provider: String,
  pub email: String,
  #[serde(default)]
  pub alias: String,
  #[serde(default)]
  pub proxy_url: String,
  /// "oauth" | "password"（Gmail 2FA 应用专用密码）
  #[serde(default)]
  pub auth_kind: String,
  #[serde(default)]
  pub client_id: String,
  #[serde(default)]
  pub fp_seed: u32,
  #[serde(default)]
  pub created_at: u64,
  #[serde(default)]
  pub last_sync_at: u64,
  #[serde(default)]
  pub last_error: String,
  #[serde(default)]
  pub last_uid: u32,
  #[serde(default)]
  pub unread: i32,
  #[serde(default)]
  pub connected: bool,
  #[serde(default)]
  pub profile_dir: String,
  /// V1.1.5：自定义 IMAP（provider == "custom"）的服务器参数（Gmail/Outlook 留空走内置预设）
  #[serde(default)]
  pub imap_host: String,
  #[serde(default)]
  pub imap_port: u16,
  #[serde(default)]
  pub smtp_host: String,
  #[serde(default)]
  pub smtp_port: u16,
  /// V1.1.8：添加邮箱弹窗的代理方式 / 代理池 / 节点 / 时区 / 语言 / 浏览器环境（仅记录偏好，不改变 OAuth2 / IMAP / SMTP 隔离逻辑）
  #[serde(default)]
  pub proxy_mode: String,
  #[serde(default)]
  pub pool_id: String,
  #[serde(default)]
  pub pool_node: String,
  #[serde(default)]
  pub timezone: String,
  #[serde(default)]
  pub lang: String,
  #[serde(default)]
  pub browser_env: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct MailStoreFile {
  #[serde(default)]
  accounts: Vec<MailAccount>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MailSecret {
  #[serde(default)]
  pub refresh_token: String,
  #[serde(default)]
  pub access_token: String,
  #[serde(default)]
  pub access_expires_at: u64,
  #[serde(default)]
  pub app_password: String,
  #[serde(default)]
  pub client_secret: String,
  #[serde(default)]
  pub pending_verifier: String,
  #[serde(default)]
  pub pending_redirect: String,
  #[serde(default)]
  pub pending_state: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MailSummary {
  pub uid: u32,
  pub from: String,
  pub from_addr: String,
  pub subject: String,
  pub date_ms: u64,
  pub date_text: String,
  pub body: String,
  pub code: String,
  #[serde(default)]
  pub unread: bool,
  #[serde(default)]
  pub message_id: String,
  /// V1.1.17（第 10 项）：所属文件夹 —— "" / "inbox" = 收件箱， "sent" = 已发送（发件箱）
  #[serde(default)]
  pub folder: String,
}

#[derive(Debug, Clone, Default)]
pub struct FetchOutcome {
  pub summaries: Vec<MailSummary>,
  pub new_items: Vec<MailSummary>,
}

// ---------------------------------------------------------------------------
// 路径
// ---------------------------------------------------------------------------
pub fn base_dir() -> PathBuf {
  if let Some(dir) = crate::protocol_identity::app_data_dir() {
    return dir.join("mailbox");
  }
  if let Ok(appdata) = std::env::var("APPDATA") {
    return PathBuf::from(appdata).join("com.commandroom.app").join("mailbox");
  }
  std::env::temp_dir().join("alan-mailbox")
}

fn accounts_path() -> PathBuf {
  base_dir().join("accounts.json")
}
fn secrets_dir() -> PathBuf {
  base_dir().join("secrets")
}
fn cache_path(id: &str) -> PathBuf {
  base_dir().join("cache").join(format!("{id}.json"))
}
/// V1.1.21（第 3 项）：本机已读 UID 记录文件（防后台同步把服务端仍报未读的邮件覆盖回未读）。
fn read_uids_path(id: &str) -> PathBuf {
  base_dir().join("cache").join(format!("{id}.read.json"))
}
fn key_path() -> PathBuf {
  base_dir().join("device.key")
}
fn profile_dir_for(id: &str) -> PathBuf {
  base_dir().join("profiles").join(format!("mail-{id}"))
}

// ---------------------------------------------------------------------------
// 账号存储
// ---------------------------------------------------------------------------
pub fn load_accounts() -> Vec<MailAccount> {
  std::fs::read_to_string(accounts_path())
    .ok()
    .and_then(|raw| serde_json::from_str::<MailStoreFile>(&raw).ok())
    .map(|f| f.accounts)
    .unwrap_or_default()
}

pub fn save_accounts(accounts: &[MailAccount]) {
  let _ = std::fs::create_dir_all(base_dir());
  let file = MailStoreFile {
    accounts: accounts.to_vec(),
  };
  if let Ok(text) = serde_json::to_string_pretty(&file) {
    let _ = std::fs::write(accounts_path(), text);
  }
}

/// V1.1.23（第 5 项）：把同步包（电脑端）带来的纯协议邮箱账号与令牌合并进本机邮箱库。
/// - 账号：按 id 合并，缺失则新增；本机已有则保留本机 profile_dir（移动端绝不指向电脑路径）；
/// - 令牌：仅用远端非空字段覆盖（refresh_token / access_token / app_password / client_secret）；
/// - 不删除本机已有账号。
pub fn apply_synced_accounts(
  incoming: &[MailAccount],
  secrets: &std::collections::BTreeMap<String, MailSecret>,
) {
  if incoming.is_empty() && secrets.is_empty() {
    return;
  }
  let mut list = load_accounts();
  let mut touched = false;
  for inc in incoming {
    let id = inc.id.trim();
    if id.is_empty() {
      continue;
    }
    if let Some(existing) = list.iter_mut().find(|a| a.id == id) {
      let mut changed = false;
      if existing.email.trim().is_empty() && !inc.email.trim().is_empty() {
        existing.email = inc.email.clone();
        changed = true;
      }
      if existing.alias.trim().is_empty() && !inc.alias.trim().is_empty() {
        existing.alias = inc.alias.clone();
        changed = true;
      }
      if existing.provider.trim().is_empty() {
        existing.provider = inc.provider.clone();
        changed = true;
      }
      if existing.client_id.trim().is_empty() && !inc.client_id.trim().is_empty() {
        existing.client_id = inc.client_id.clone();
        changed = true;
      }
      if existing.proxy_url.trim().is_empty() && !inc.proxy_url.trim().is_empty() {
        existing.proxy_url = inc.proxy_url.clone();
        changed = true;
      }
      if existing.auth_kind.trim().is_empty() && !inc.auth_kind.trim().is_empty() {
        existing.auth_kind = inc.auth_kind.clone();
        changed = true;
      }
      if existing.imap_host.trim().is_empty() && !inc.imap_host.trim().is_empty() {
        existing.imap_host = inc.imap_host.clone();
        existing.imap_port = inc.imap_port;
        changed = true;
      }
      if existing.smtp_host.trim().is_empty() && !inc.smtp_host.trim().is_empty() {
        existing.smtp_host = inc.smtp_host.clone();
        existing.smtp_port = inc.smtp_port;
        changed = true;
      }
      if existing.fp_seed == 0 && inc.fp_seed != 0 {
        existing.fp_seed = inc.fp_seed;
        changed = true;
      }
      touched |= changed;
    } else {
      let mut rec = inc.clone();
      // 不沿用电脑端 profile_dir（手机端使用自己的资料目录）
      rec.profile_dir = profile_dir_for(&rec.id).to_string_lossy().to_string();
      list.push(rec);
      touched = true;
    }
  }
  if touched {
    save_accounts(&list);
  }
  for (id, sec) in secrets {
    if !list.iter().any(|a| a.id == *id) {
      continue;
    }
    let mut cur = load_secret(id);
    let mut changed = false;
    if !sec.refresh_token.trim().is_empty() && cur.refresh_token != sec.refresh_token {
      cur.refresh_token = sec.refresh_token.clone();
      changed = true;
    }
    if !sec.access_token.trim().is_empty()
      && (cur.access_token != sec.access_token || sec.access_expires_at > cur.access_expires_at)
    {
      cur.access_token = sec.access_token.clone();
      cur.access_expires_at = sec.access_expires_at;
      changed = true;
    }
    if !sec.app_password.trim().is_empty() && cur.app_password != sec.app_password {
      cur.app_password = sec.app_password.clone();
      changed = true;
    }
    if !sec.client_secret.trim().is_empty() && cur.client_secret != sec.client_secret {
      cur.client_secret = sec.client_secret.clone();
      changed = true;
    }
    if changed {
      let _ = save_secret(id, &cur);
    }
  }
}

pub fn find_account(id: &str) -> Option<MailAccount> {
  load_accounts().into_iter().find(|a| a.id == id)
}

fn update_account<F: FnOnce(&mut MailAccount)>(id: &str, f: F) -> Option<MailAccount> {
  let mut list = load_accounts();
  let mut found = None;
  if let Some(a) = list.iter_mut().find(|a| a.id == id) {
    f(a);
    found = Some(a.clone());
  }
  if found.is_some() {
    save_accounts(&list);
  }
  found
}

pub fn remove_account(id: &str) -> Result<(), String> {
  let mut list = load_accounts();
  list.retain(|a| a.id != id);
  save_accounts(&list);
  let _ = std::fs::remove_file(cache_path(id));
  let _ = std::fs::remove_file(secrets_dir().join(format!("{id}.bin")));
  // V1.1.11：与 AI 账号 remove_account 一致——关掉并彻底清理该邮箱的指纹浏览器会话 / Cookie / 独立资料目录，
  // 避免删除后旧登录态复活或残留孤儿窗口。
  let key = browser_key_for(id);
  crate::fp_browser::purge_account_kernel_session(&key);
  let _ = std::fs::remove_dir_all(profile_dir_for(id));
  Ok(())
}

fn random_hex(bytes: usize) -> String {
  use rand::RngCore;
  let mut buf = vec![0u8; bytes];
  rand::thread_rng().fill_bytes(&mut buf);
  buf.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn add_account(
  provider: &str,
  email: &str,
  alias: &str,
  proxy_url: &str,
  auth_kind: &str,
  client_id: &str,
  client_secret: &str,
) -> Result<MailAccount, String> {
  let provider = provider.trim().to_ascii_lowercase();
  if provider != PROVIDER_OUTLOOK && provider != PROVIDER_GMAIL {
    return Err("仅支持 Outlook（outlook）与 Gmail（gmail）".to_string());
  }
  let email = email.trim().to_string();
  // V1.1.10：统一账号弹窗（AccountModal）新增 Outlook / Gmail 时不再强制先填邮箱地址（留空则用指纹浏览器登录后再补全）；
  // 若填了地址则仍校验 @ 格式。
  if !email.is_empty() && !email.contains('@') {
    return Err("请填写完整的邮箱地址".to_string());
  }
  let proxy_url = normalize_proxy(proxy_url)?;
  let auth_kind = if auth_kind == "password" { "password" } else { "oauth" };
  if provider == PROVIDER_OUTLOOK && auth_kind == "password" {
    return Err("Outlook 已停用密码登录，请使用「浏览器授权（OAuth2）」".to_string());
  }
  let id = uuid::Uuid::new_v4().simple().to_string();
  let id = id.chars().take(16).collect::<String>();
  let fp_seed: u32 = {
    use rand::Rng;
    let mut rng = rand::thread_rng();
    rng.gen_range(10_000..99_999_999u32)
  };
  let profile_dir = profile_dir_for(&id);
  let _ = std::fs::create_dir_all(&profile_dir);
  // V1.1.11：把该邮箱的 FP # 指纹种子写入独立资料目录（与 AI 账号同一套 .fp_seed_override），
  // 保证「编辑账号 / 复制 FP# / 换新指纹 / 网页状态卡」显示的种子与实际指纹浏览器内核种子 100% 一致。
  let _ = crate::fp_browser::write_seed_override(&profile_dir, fp_seed);
  let has_proxy = !proxy_url.is_empty();
  let default_alias = if provider == PROVIDER_GMAIL { "Gmail 邮箱".to_string() } else { "Outlook 邮箱".to_string() };
  let acc = MailAccount {
    id: id.clone(),
    provider,
    email: email.clone(),
    alias: if alias.trim().is_empty() {
      if email.is_empty() {
        default_alias
      } else {
        email
      }
    } else {
      alias.trim().to_string()
    },
    proxy_url,
    auth_kind: auth_kind.to_string(),
    client_id: client_id.trim().to_string(),
    fp_seed,
    created_at: now_ms(),
    last_sync_at: 0,
    last_error: String::new(),
    last_uid: 0,
    unread: 0,
    connected: false,
    profile_dir: profile_dir.to_string_lossy().to_string(),
    imap_host: String::new(),
    imap_port: 0,
    smtp_host: String::new(),
    smtp_port: 0,
    proxy_mode: if has_proxy { "manual".to_string() } else { String::new() },
    pool_id: String::new(),
    pool_node: String::new(),
    timezone: String::new(),
    lang: "system".to_string(),
    browser_env: "follow".to_string(),
  };
  let mut list = load_accounts();
  list.push(acc.clone());
  save_accounts(&list);
  let mut sec = MailSecret::default();
  sec.client_secret = client_secret.trim().to_string();
  save_secret(&id, &sec)?;
  Ok(acc)
}

pub fn normalize_proxy(raw: &str) -> Result<String, String> {
  let t = raw.trim();
  if t.is_empty() {
    return Ok(String::new());
  }
  let parsed = url::Url::parse(t).map_err(|_| "代理地址格式无效（示例 socks5://user:pass@host:port 或 http://host:port）".to_string())?;
  match parsed.scheme() {
    "socks5" | "socks5h" | "http" | "https" => Ok(parsed.to_string()),
    other => Err(format!("邮箱代理仅支持 socks5 / http 代理（收到 {other}）")),
  }
}

/// V1.1.8：记录添加邮箱弹窗里的代理方式 / 代理池 / 时区 / 语言 / 浏览器环境偏好（幂等，仅写账号 JSON）。
pub fn set_account_prefs(
  id: &str,
  proxy_mode: &str,
  pool_id: &str,
  pool_node: &str,
  timezone: &str,
  lang: &str,
  browser_env: &str,
) -> Result<(), String> {
  let pm = proxy_mode.trim().to_string();
  let pid = pool_id.trim().to_string();
  let pn = pool_node.trim().to_string();
  let tz = timezone.trim().to_string();
  let lg = lang.trim().to_string();
  let env = browser_env.trim().to_string();
  update_account(id, |a| {
    if !pm.is_empty() {
      a.proxy_mode = pm.clone();
    }
    a.pool_id = pid.clone();
    a.pool_node = pn.clone();
    a.timezone = tz.clone();
    if !lg.is_empty() {
      a.lang = lg.clone();
    }
    if !env.is_empty() {
      a.browser_env = env.clone();
    }
  })
  .ok_or_else(|| "账号不存在".to_string())?;
  Ok(())
}

pub fn set_account_proxy(id: &str, proxy_url: &str) -> Result<(), String> {
  let proxy = normalize_proxy(proxy_url)?;
  update_account(id, |a| {
    a.proxy_url = proxy;
  })
  .ok_or_else(|| "账号不存在".to_string())?;
  Ok(())
}

/// V1.1.11：邮箱「账号设置」（对齐 AI 账号的 AccountModal 编辑）——备注/邮箱地址/代理/代理池/时区/语言/浏览器环境一次性落库。
pub fn update_account_settings(
  id: &str,
  alias: &str,
  email: &str,
  proxy_url: &str,
  proxy_mode: &str,
  pool_id: &str,
  pool_node: &str,
  timezone: &str,
  lang: &str,
  browser_env: &str,
) -> Result<MailAccount, String> {
  let email_clean = email.trim().to_string();
  if !email_clean.is_empty() && !email_clean.contains('@') {
    return Err("请填写完整的邮箱地址".to_string());
  }
  let proxy = normalize_proxy(proxy_url)?;
  let alias_s = alias.trim().to_string();
  let pm = proxy_mode.trim().to_string();
  let pid = pool_id.trim().to_string();
  let pn = pool_node.trim().to_string();
  let tz = timezone.trim().to_string();
  let lg = lang.trim().to_string();
  let env = browser_env.trim().to_string();
  let updated = update_account(id, move |a| {
    a.alias = alias_s.clone();
    if !email_clean.is_empty() {
      a.email = email_clean.clone();
    }
    a.proxy_url = proxy.clone();
    if !pm.is_empty() {
      a.proxy_mode = pm.clone();
    }
    a.pool_id = pid.clone();
    a.pool_node = pn.clone();
    a.timezone = tz.clone();
    if !lg.is_empty() {
      a.lang = lg.clone();
    }
    if !env.is_empty() {
      a.browser_env = env.clone();
    }
  });
  let Some(acc) = updated else {
    return Err("账号不存在".to_string());
  };
  Ok(acc)
}

/// V1.1.11：重命名邮箱账号（只改本机备注名）。
pub fn rename_account(id: &str, alias: &str) -> Result<MailAccount, String> {
  let alias_s = alias.trim().to_string();
  if alias_s.is_empty() {
    return Err("备注名称不能为空".to_string());
  }
  let updated = update_account(id, |a| {
    a.alias = alias_s.clone();
  });
  updated.ok_or_else(|| "账号不存在".to_string())
}

/// V1.1.11：换新指纹（与 AI 账号 rotate_fp_seed 同一套：关闭该邮箱指纹浏览器窗口 → 清理渲染缓存 → 写新种子）。
pub fn rotate_account_seed(id: &str) -> Result<u32, String> {
  let acc = find_account(id).ok_or_else(|| "账号不存在".to_string())?;
  let key = browser_key_for(id);
  let profile = account_profile_dir(&acc);
  let _ = std::fs::create_dir_all(&profile);
  let new_seed = crate::fp_browser::rotate_seed(&key, &profile)?;
  let _ = update_account(id, |a| {
    a.fp_seed = new_seed;
  });
  Ok(new_seed)
}

/// V1.1.11：该邮箱的独立指纹浏览器窗口当前是否在运行。
pub fn is_web_window_running(id: &str) -> bool {
  crate::fp_browser::is_running(&browser_key_for(id))
}

/// V1.1.11：休眠/关闭该邮箱的独立指纹浏览器窗口（Cookie 正常落盘，账号与登录态保留）。
pub fn sleep_web_window(id: &str) -> Result<bool, String> {
  crate::fp_browser::sleep_account_sync(&browser_key_for(id))
}

/// V1.1.11：移除邮箱时一并关掉它正在运行的独立指纹浏览器窗口，避免删除后仍有孤儿窗口。
pub fn close_web_window(id: &str) {
  crate::fp_browser::close_account(&browser_key_for(id));
}

/// V1.1.11：供右键菜单「复制 Cookie」使用——只读返回该邮箱当前登录 Cookie 请求头（不落盘、不展示）。
pub fn cookie_header_for_copy(id: &str) -> Result<String, String> {
  let acc = find_account(id).ok_or_else(|| "账号不存在".to_string())?;
  web_cookie_header(&acc)
}

// ---------------------------------------------------------------------------
// 密钥加密（AES-256-GCM，AAD = 账号 ID，一账号一密文，绝不串号）
// ---------------------------------------------------------------------------
fn device_key() -> Result<[u8; 32], String> {
  let path = key_path();
  if let Ok(bytes) = std::fs::read(&path) {
    if bytes.len() == 32 {
      let mut out = [0u8; 32];
      out.copy_from_slice(&bytes);
      return Ok(out);
    }
  }
  use rand::RngCore;
  let mut key = [0u8; 32];
  rand::thread_rng().fill_bytes(&mut key);
  std::fs::create_dir_all(base_dir()).map_err(|e| format!("创建邮箱目录失败: {e}"))?;
  std::fs::write(&path, key).map_err(|e| format!("写入邮箱设备密钥失败: {e}"))?;
  Ok(key)
}

fn save_secret(id: &str, sec: &MailSecret) -> Result<(), String> {
  use aes_gcm::aead::{Aead, Payload};
  use aes_gcm::{Aes256Gcm, KeyInit};
  let key = device_key()?;
  let cipher = Aes256Gcm::new_from_slice(&key).map_err(|e| e.to_string())?;
  let nonce_bytes = {
    use rand::RngCore;
    let mut n = [0u8; 12];
    rand::thread_rng().fill_bytes(&mut n);
    n
  };
  let plain = serde_json::to_vec(sec).map_err(|e| e.to_string())?;
  let ct = cipher
    .encrypt(
      (&nonce_bytes).into(),
      Payload {
        msg: &plain,
        aad: id.as_bytes(),
      },
    )
    .map_err(|_| "加密邮箱令牌失败".to_string())?;
  std::fs::create_dir_all(secrets_dir()).map_err(|e| format!("创建令牌目录失败: {e}"))?;
  let mut out = nonce_bytes.to_vec();
  out.extend_from_slice(&ct);
  std::fs::write(secrets_dir().join(format!("{id}.bin")), out).map_err(|e| format!("写入令牌失败: {e}"))
}

pub fn load_secret(id: &str) -> MailSecret {
  use aes_gcm::aead::{Aead, Payload};
  use aes_gcm::{Aes256Gcm, KeyInit};
  let Ok(raw) = std::fs::read(secrets_dir().join(format!("{id}.bin"))) else {
    return MailSecret::default();
  };
  if raw.len() < 13 {
    return MailSecret::default();
  }
  let Ok(key) = device_key() else { return MailSecret::default() };
  let Ok(cipher) = Aes256Gcm::new_from_slice(&key) else { return MailSecret::default() };
  let nonce = aes_gcm::Nonce::from_slice(&raw[..12]);
  match cipher.decrypt(
    nonce,
    Payload {
      msg: &raw[12..],
      aad: id.as_bytes(),
    },
  ) {
    Ok(plain) => serde_json::from_slice::<MailSecret>(&plain).unwrap_or_default(),
    Err(_) => MailSecret::default(),
  }
}

fn mutate_secret<F: FnOnce(&mut MailSecret)>(id: &str, f: F) -> Result<MailSecret, String> {
  let mut sec = load_secret(id);
  f(&mut sec);
  save_secret(id, &sec)?;
  Ok(sec)
}

// ---------------------------------------------------------------------------
// 本地邮件缓存
// ---------------------------------------------------------------------------
pub fn load_cache(id: &str) -> Vec<MailSummary> {
  let mut list = std::fs::read_to_string(cache_path(id))
    .ok()
    .and_then(|raw| serde_json::from_str::<Vec<MailSummary>>(&raw).ok())
    .unwrap_or_default();
  // V1.1.18（C9）：旧缓存读出时也做一次乱码修复（历史上没修过的主题/发件人/正文）。
  for m in list.iter_mut() {
    m.subject = fix_mojibake(&m.subject);
    m.from = fix_mojibake(&m.from);
    m.from_addr = fix_mojibake(&m.from_addr);
    m.body = fix_mojibake(&m.body);
  }
  list
}

fn save_cache(id: &str, list: &[MailSummary]) {
  let _ = std::fs::create_dir_all(base_dir().join("cache"));
  let trimmed: Vec<&MailSummary> = list.iter().take(CACHE_MAX).collect();
  if let Ok(text) = serde_json::to_string(&trimmed) {
    let _ = std::fs::write(cache_path(id), text);
  }
}

// ---------------------------------------------------------------------------
// V1.1.21（第 3 项）：本地已读 UID 记录（防同步覆盖回未读）
// ---------------------------------------------------------------------------
fn load_read_uids(id: &str) -> Vec<u32> {
  std::fs::read_to_string(read_uids_path(id))
    .ok()
    .and_then(|raw| serde_json::from_str::<Vec<u32>>(&raw).ok())
    .unwrap_or_default()
}

fn save_read_uids(id: &str, list: &[u32]) {
  let _ = std::fs::create_dir_all(base_dir().join("cache"));
  let trimmed: Vec<u32> = list.iter().copied().take(500).collect();
  if let Ok(text) = serde_json::to_string(&trimmed) {
    let _ = std::fs::write(read_uids_path(id), text);
  }
}

/// 记录本机已读 UID（最新在前，上限 500 条）。
pub fn record_local_read_uids(id: &str, uids: &[u32]) {
  if uids.is_empty() {
    return;
  }
  let mut list = load_read_uids(id);
  for u in uids {
    if !list.contains(u) {
      list.insert(0, *u);
    }
  }
  if list.len() > 500 {
    list.truncate(500);
  }
  save_read_uids(id, &list);
}

/// 合并远端结果后统一套用本机已读记录：只要本机已读过的 UID，服务端即便仍报未读也一律按已读展示。
fn apply_local_read_uids(id: &str, list: &mut [MailSummary]) {
  let read = load_read_uids(id);
  if read.is_empty() {
    return;
  }
  for m in list.iter_mut() {
    if m.unread && read.contains(&m.uid) {
      m.unread = false;
    }
  }
}

/// V1.1.21（第 3 项）：标记已读 —— 同时更新本地缓存、记录本地已读 UID（防同步覆盖回未读）、刷新账号未读数。
pub fn mark_read(id: &str, uid: u32) -> Vec<MailSummary> {
  record_local_read_uids(id, &[uid]);
  let mut list = load_cache(id);
  let mut changed = false;
  for m in list.iter_mut() {
    if m.uid == uid && m.unread {
      m.unread = false;
      changed = true;
    }
  }
  if changed {
    save_cache(id, &list);
  }
  let unread = list.iter().filter(|m| m.unread && m.folder != "sent").count() as i32;
  update_account(id, |a| a.unread = unread);
  list
}

pub fn set_all_read(id: &str) -> Vec<MailSummary> {
  let mut list = load_cache(id);
  let uids: Vec<u32> = list.iter().filter(|m| m.folder != "sent").map(|m| m.uid).collect();
  record_local_read_uids(id, &uids);
  for m in list.iter_mut() {
    m.unread = false;
  }
  save_cache(id, &list);
  update_account(id, |a| a.unread = 0);
  list
}

/// V1.1.21（第 3 项）：尽力把已读状态同步到服务端（不阻断 UI、不抛错）：
/// - Outlook 网页 Cookie 模式：EWS `UpdateItem` 把 `IsRead` 置 true；
/// - IMAP 模式：`UID STORE <uid> +FLAGS (\Seen)`；
/// - Gmail 网页版 / 任意失败：只记日志，本地已读 UID 记录仍保证界面不再弹回未读。
pub async fn mark_read_remote(id: &str, uid: u32) {
  let Some(acc) = find_account(id) else { return };
  if is_web_cookie_mode(&acc) {
    if acc.provider == PROVIDER_OUTLOOK {
      let iid = load_cache(id)
        .into_iter()
        .find(|m| m.uid == uid)
        .map(|m| m.message_id)
        .unwrap_or_default();
      if iid.is_empty() {
        return;
      }
      let Ok((specs, cookie, _source)) = outlook_web_cookie_context(&acc) else { return };
      let Ok(client) = http_client(&acc, 30) else { return };
      let Ok(mut session) = outlook_prepare_session(&client, &acc, specs, cookie).await else { return };
      let body = serde_json::json!({
        "__type": "UpdateItemJsonRequest:#Exchange",
        "Header": owa_header_json(),
        "Body": {
          "__type": "UpdateItemRequest:#Exchange",
          "ConflictResolution": "AutoResolve",
          "ItemChanges": [{
            "__type": "ItemChange:#Exchange",
            "ItemId": { "__type": "ItemId:#Exchange", "Id": iid },
            "Updates": [{
              "__type": "SetItemField:#Exchange",
              "Path": { "__type": "FieldURI:#Exchange", "FieldURI": "IsRead" },
              "Item": { "__type": "Message:#Exchange", "IsRead": true }
            }]
          }]
        }
      });
      match outlook_service_call(&client, &acc, &mut session, "UpdateItem", &body).await {
        Ok(resp) => {
          let class = owa_response_messages(&resp)
            .first()
            .and_then(|m| m.get("ResponseClass"))
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
          crate::observability::log_event(
            "INFO",
            "mail",
            &format!(
              "Outlook 已读同步 UID={uid} 结果={}",
              if class.is_empty() { "未知" } else { class.as_str() }
            ),
          );
        }
        Err(e) => {
          crate::observability::log_event(
            "WARN",
            "mail",
            &format!("Outlook 已读同步失败（忽略）：{}", e.chars().take(120).collect::<String>()),
          );
        }
      }
    }
    return;
  }
  if let Ok(mut imap) = Imap::open(&acc).await {
    let _ = imap.cmd(&format!("UID STORE {uid} +FLAGS (\\Seen)")).await;
    let _ = imap.cmd("LOGOUT").await;
  }
}

// ---------------------------------------------------------------------------
// 代理
// ---------------------------------------------------------------------------
/// V1.1.12（第 1 项）：统一动态解析邮箱当前生效代理（兼容 pool / manual / direct）：
/// - 代理池模式：优先按 `pool_id` / `pool_node` 取当前 sing-box 运行时本地转发端口（重启后端口变化也能拿到新端口）；
/// - 手工模式：用 `proxy_url`；直连 / 未配置：`None`；
/// - 代理池故障时绝不静默直连，返回清晰报错。
fn resolve_effective_proxy_opt(acc: &MailAccount) -> Result<Option<url::Url>, String> {
  let mode = acc.proxy_mode.trim().to_ascii_lowercase();
  let pool_id = acc.pool_id.trim();
  let is_pool = mode == "pool" || (mode.is_empty() && !pool_id.is_empty());
  if is_pool && !pool_id.is_empty() {
    let node_id = acc.pool_node.trim();
    if let Some(raw) = node_id.strip_prefix("manual:") {
      let u = url::Url::parse(raw).map_err(|e| format!("代理池手工节点地址无效：{e}"))?;
      return Ok(Some(u));
    }
    if !node_id.is_empty() {
      if let Some(local) = pool_local_proxy_for_node(pool_id, node_id) {
        let u = url::Url::parse(&local).map_err(|e| format!("代理池节点本地代理地址无效：{e}"))?;
        return Ok(Some(u));
      }
      if let Some(reason) = crate::singbox_sidecar::get_skipped_pool_node_reason(pool_id, node_id) {
        return Err(format!("代理池所选节点不可用（{reason}），已阻止直连"));
      }
      return Err("代理池所选节点尚未就绪（本地 sing-box 转发端口未启动），请先启用代理池或稍后重试（已阻止直连）".to_string());
    }
    // 自动轮询：优先当前运行时任一可用本地节点，其次保存时的池内手工节点
    if let Some(node) = crate::singbox_sidecar::get_pool_local_nodes(pool_id).into_iter().next() {
      if let Ok(u) = url::Url::parse(&node.url.to_string()) {
        return Ok(Some(u));
      }
    }
    let clean = acc.proxy_url.trim();
    if clean.is_empty() {
      return Err("代理池没有可用节点，已阻止直连".to_string());
    }
    return url::Url::parse(clean)
      .map(Some)
      .map_err(|e| format!("邮箱代理地址无效：{e}"));
  }
  let clean = acc.proxy_url.trim();
  if clean.is_empty() {
    return Ok(None);
  }
  url::Url::parse(clean)
    .map(Some)
    .map_err(|e| format!("邮箱代理地址无效：{e}"))
}

/// V1.1.14：主动确保邮箱绑定的代理池节点在本地 sing-box 运行时里有转发端口
/// （与打开网页走同一套运行时；把该原节点固定在运行时最前，绝不切换节点）。
#[cfg(desktop)]
async fn ensure_runtime_for_mail_pin(pool_id: &str, node_id: &str) -> Result<(), String> {
  use tauri::Manager as _;
  let app = tauri::AppHandle::<tauri::Wry>::new();
  let mgr = app
    .try_state::<std::sync::Arc<crate::session_manager::SessionManager>>()
    .map(|s| s.inner().clone());
  let Some(mgr) = mgr else {
    return Err("会话管理器尚未就绪".to_string());
  };
  let (pools, relay, accounts) = {
    let locked = mgr.inner.lock().await;
    (
      locked.store.proxy_pools.clone(),
      locked.store.settings.relay_proxy.clone(),
      locked.store.accounts.clone(),
    )
  };
  crate::singbox_sidecar::sync_runtime_with_extra_pins(
    &app,
    &pools,
    &relay,
    &accounts,
    &[(pool_id.to_string(), node_id.to_string())],
  )
  .await
}

/// V1.1.14：异步确保本地 sing-box 节点端口就绪：先被动等待；仍未就绪则主动触发运行时按原节点启动，
/// 再等待端口就绪（最长约 8 秒，每 200ms 一次）；绝不切换其他节点。
async fn ensure_effective_proxy_opt(acc: &MailAccount) -> Result<Option<url::Url>, String> {
  let pool_id = acc.pool_id.trim();
  let node_id = acc.pool_node.trim();
  let mode = acc.proxy_mode.trim().to_ascii_lowercase();
  let need_wait = (mode == "pool" || (mode.is_empty() && !pool_id.is_empty()))
    && !pool_id.is_empty()
    && !node_id.is_empty()
    && !node_id.starts_with("manual:");
  if need_wait {
    if pool_local_proxy_for_node(pool_id, node_id).is_none() {
      crate::observability::log_event(
        "INFO",
        "mail",
        &format!(
          "邮箱代理池所选节点本地端口未就绪，主动按原节点启动 sing-box 运行时（pool={} node={}）",
          pool_id, node_id
        ),
      );
      #[cfg(desktop)]
      {
        if let Err(e) = ensure_runtime_for_mail_pin(pool_id, node_id).await {
          crate::observability::log_event(
            "WARN",
            "mail",
            &format!("邮箱主动启动原节点运行时失败（pool={} node={}）：{}", pool_id, node_id, e),
          );
        }
      }
    }
    for _ in 0..40 {
      if pool_local_proxy_for_node(pool_id, node_id).is_some() {
        break;
      }
      tokio::time::sleep(Duration::from_millis(200)).await;
    }
  }
  resolve_effective_proxy_opt(acc)
}

fn http_client(acc: &MailAccount, timeout_s: u64) -> Result<reqwest::Client, String> {
  let mut builder = crate::platform::new_reqwest_client_builder()
    .connect_timeout(Duration::from_secs(12))
    .timeout(Duration::from_secs(timeout_s));
  if let Some(p) = resolve_effective_proxy_opt(acc)? {
    let effective = crate::proxy_bridge::resolve_local_http_proxy(&p)?;
    let proxy = reqwest::Proxy::all(effective.as_str()).map_err(|e| format!("构造代理客户端失败: {e}"))?;
    builder = builder.proxy(proxy);
  }
  builder.build().map_err(|e| format!("初始化 HTTP 客户端失败: {e}"))
}

// ---------------------------------------------------------------------------
// TLS / 流
// ---------------------------------------------------------------------------
pub enum Stream {
  Plain(TcpStream),
  Tls(Box<tokio_rustls::client::TlsStream<TcpStream>>),
}

impl AsyncRead for Stream {
  fn poll_read(
    mut self: std::pin::Pin<&mut Self>,
    cx: &mut std::task::Context<'_>,
    buf: &mut tokio::io::ReadBuf<'_>,
  ) -> std::task::Poll<std::io::Result<()>> {
    match &mut *self {
      Stream::Plain(s) => std::pin::Pin::new(s).poll_read(cx, buf),
      Stream::Tls(s) => std::pin::Pin::new(s.as_mut()).poll_read(cx, buf),
    }
  }
}

impl AsyncWrite for Stream {
  fn poll_write(
    mut self: std::pin::Pin<&mut Self>,
    cx: &mut std::task::Context<'_>,
    buf: &[u8],
  ) -> std::task::Poll<std::io::Result<usize>> {
    match &mut *self {
      Stream::Plain(s) => std::pin::Pin::new(s).poll_write(cx, buf),
      Stream::Tls(s) => std::pin::Pin::new(s.as_mut()).poll_write(cx, buf),
    }
  }
  fn poll_flush(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<std::io::Result<()>> {
    match &mut *self {
      Stream::Plain(s) => std::pin::Pin::new(s).poll_flush(cx),
      Stream::Tls(s) => std::pin::Pin::new(s.as_mut()).poll_flush(cx),
    }
  }
  fn poll_shutdown(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<std::io::Result<()>> {
    match &mut *self {
      Stream::Plain(s) => std::pin::Pin::new(s).poll_shutdown(cx),
      Stream::Tls(s) => std::pin::Pin::new(s.as_mut()).poll_shutdown(cx),
    }
  }
}

fn tls_config() -> std::sync::Arc<rustls::ClientConfig> {
  static CFG: OnceLock<std::sync::Arc<rustls::ClientConfig>> = OnceLock::new();
  CFG.get_or_init(|| {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let cfg = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(
      rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .expect("valid tls versions")
    .with_root_certificates(roots)
    .with_no_client_auth();
    std::sync::Arc::new(cfg)
  })
  .clone()
}

async fn tls_connect(host: &str, stream: TcpStream) -> Result<tokio_rustls::client::TlsStream<TcpStream>, String> {
  let server_name = rustls::pki_types::ServerName::try_from(host.to_string()).map_err(|e| format!("TLS 域名无效: {e}"))?;
  tokio::time::timeout(
    Duration::from_secs(20),
    tokio_rustls::TlsConnector::from(tls_config()).connect(server_name, stream),
  )
  .await
  .map_err(|_| "TLS 握手超时".to_string())?
  .map_err(|e| format!("TLS 握手失败: {e}"))
}

async fn open_tcp(acc: &MailAccount, host: &str, port: u16) -> Result<TcpStream, String> {
  let proxy = ensure_effective_proxy_opt(acc).await?;
  match proxy {
    Some(_) => crate::proxy_bridge::connect_proxied_tcp(proxy.as_ref(), host, port)
      .await
      .map_err(|e| format!("经代理连接 {host}:{port} 失败: {e}")),
    None => {
      let stream = tokio::time::timeout(Duration::from_secs(20), TcpStream::connect((host, port)))
        .await
        .map_err(|_| format!("连接 {host}:{port} 超时"))?
        .map_err(|e| format!("连接 {host}:{port} 失败: {e}"))?;
      let _ = stream.set_nodelay(true);
      Ok(stream)
    }
  }
}

// ---------------------------------------------------------------------------
// 账号的服务器参数
// ---------------------------------------------------------------------------
struct ServerCfg {
  imap_host: String,
  imap_port: u16,
  smtp_host: String,
  smtp_port: u16,
  smtp_implicit_tls: bool,
}

fn server_cfg(acc: &MailAccount) -> ServerCfg {
  if acc.provider == "custom" && !acc.imap_host.trim().is_empty() && !acc.smtp_host.trim().is_empty() {
    let imap_port = if acc.imap_port == 0 { 993 } else { acc.imap_port };
    let smtp_port = if acc.smtp_port == 0 { 465 } else { acc.smtp_port };
    return ServerCfg {
      imap_host: acc.imap_host.trim().to_string(),
      imap_port,
      smtp_host: acc.smtp_host.trim().to_string(),
      smtp_port,
      smtp_implicit_tls: smtp_port == 465,
    };
  }
  match acc.provider.as_str() {
    PROVIDER_GMAIL => ServerCfg {
      imap_host: "imap.gmail.com".to_string(),
      imap_port: 993,
      smtp_host: "smtp.gmail.com".to_string(),
      smtp_port: 465,
      smtp_implicit_tls: true,
    },
    _ => ServerCfg {
      imap_host: "outlook.office365.com".to_string(),
      imap_port: 993,
      smtp_host: "smtp.office365.com".to_string(),
      smtp_port: 587,
      smtp_implicit_tls: false,
    },
  }
}

/// V1.1.5：新增自定义 IMAP 邮箱（授权码/密码登录；服务器参数自填）。
pub fn add_custom_account(
  email: &str,
  alias: &str,
  proxy_url: &str,
  imap_host: &str,
  imap_port: u16,
  smtp_host: &str,
  smtp_port: u16,
) -> Result<MailAccount, String> {
  let email = email.trim().to_string();
  if email.is_empty() || !email.contains('@') {
    return Err("请填写完整的邮箱地址".to_string());
  }
  if imap_host.trim().is_empty() || smtp_host.trim().is_empty() {
    return Err("请填写 IMAP 与 SMTP 服务器地址".to_string());
  }
  let proxy_url = normalize_proxy(proxy_url)?;
  let id = uuid::Uuid::new_v4().simple().to_string();
  let id = id.chars().take(16).collect::<String>();
  let fp_seed: u32 = {
    use rand::Rng;
    let mut rng = rand::thread_rng();
    rng.gen_range(10_000..99_999_999u32)
  };
  let profile_dir = profile_dir_for(&id);
  let _ = std::fs::create_dir_all(&profile_dir);
  let _ = crate::fp_browser::write_seed_override(&profile_dir, fp_seed);
  let has_proxy = !proxy_url.is_empty();
  let acc = MailAccount {
    id: id.clone(),
    provider: "custom".to_string(),
    email: email.clone(),
    alias: if alias.trim().is_empty() { email } else { alias.trim().to_string() },
    proxy_url,
    auth_kind: "password".to_string(),
    client_id: String::new(),
    fp_seed,
    created_at: now_ms(),
    last_sync_at: 0,
    last_error: String::new(),
    last_uid: 0,
    unread: 0,
    connected: false,
    profile_dir: profile_dir.to_string_lossy().to_string(),
    imap_host: imap_host.trim().to_string(),
    imap_port: if imap_port == 0 { 993 } else { imap_port },
    smtp_host: smtp_host.trim().to_string(),
    smtp_port: if smtp_port == 0 { 465 } else { smtp_port },
    proxy_mode: if has_proxy { "manual".to_string() } else { String::new() },
    pool_id: String::new(),
    pool_node: String::new(),
    timezone: String::new(),
    lang: "system".to_string(),
    browser_env: "follow".to_string(),
  };
  let mut list = load_accounts();
  list.push(acc.clone());
  save_accounts(&list);
  Ok(acc)
}

// ---------------------------------------------------------------------------
// OAuth2 令牌
// ---------------------------------------------------------------------------
async fn refresh_access_token(acc: &MailAccount) -> Result<String, String> {
  let sec = load_secret(&acc.id);
  if !sec.access_token.is_empty() && sec.access_expires_at > now_ms() + 60_000 {
    return Ok(sec.access_token);
  }
  let refresh = sec.refresh_token.trim().to_string();
  if refresh.is_empty() {
    return Err("尚未在指纹浏览器中登录，请切到网页模式登录".to_string());
  }
  let client_id = acc.client_id.trim().to_string();
  if client_id.is_empty() {
    return Err("请先填写该邮箱自己的 OAuth Client ID".to_string());
  }
  let token_url = if acc.provider == PROVIDER_GMAIL { GOOGLE_TOKEN_URL } else { MS_TOKEN_URL };
  let mut form: Vec<(&str, String)> = vec![
    ("grant_type", "refresh_token".to_string()),
    ("refresh_token", refresh),
    ("client_id", client_id),
  ];
  if !sec.client_secret.trim().is_empty() {
    form.push(("client_secret", sec.client_secret.trim().to_string()));
  }
  let client = http_client(acc, 30)?;
  let body = form_encode(&form);
  let resp = client
    .post(token_url)
    .header("Content-Type", "application/x-www-form-urlencoded")
    .body(body)
    .send()
    .await
    .map_err(|e| format!("刷新令牌请求失败: {e}"))?;
  let status = resp.status();
  let text = resp.text().await.unwrap_or_default();
  if !status.is_success() {
    let msg: String = text.chars().take(200).collect();
    return Err(format!("刷新令牌失败（HTTP {}）：{}", status.as_u16(), msg));
  }
  let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("解析令牌响应失败: {e}"))?;
  let access = v.get("access_token").and_then(|x| x.as_str()).unwrap_or("").to_string();
  if access.is_empty() {
    return Err("令牌响应缺少 access_token".to_string());
  }
  let expires_in = v.get("expires_in").and_then(|x| x.as_u64()).unwrap_or(3600);
  let new_refresh = v.get("refresh_token").and_then(|x| x.as_str()).unwrap_or("").to_string();
  mutate_secret(&acc.id, |s| {
    s.access_token = access.clone();
    s.access_expires_at = now_ms() + expires_in * 1000;
    if !new_refresh.is_empty() {
      s.refresh_token = new_refresh.clone();
    }
  })?;
  Ok(access)
}

fn xoauth2_b64(email: &str, access_token: &str) -> String {
  let raw = format!("user={email}\x01auth=Bearer {access_token}\x01\x01");
  base64::engine::general_purpose::STANDARD.encode(raw.as_bytes())
}

fn imap_quote(s: &str) -> String {
  format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

// ---------------------------------------------------------------------------
// IMAP 极简客户端
// ---------------------------------------------------------------------------
struct Imap {
  io: BufReader<Stream>,
  tag: u32,
}

impl Imap {
  async fn read_line(&mut self) -> Result<String, String> {
    let mut buf: Vec<u8> = Vec::new();
    let n = tokio::time::timeout(Duration::from_secs(40), self.io.read_until(b'\n', &mut buf))
      .await
      .map_err(|_| "读取邮件服务器响应超时".to_string())?
      .map_err(|e| format!("读取邮件服务器响应失败: {e}"))?;
    if n == 0 {
      return Err("邮件服务器断开连接".to_string());
    }
    Ok(String::from_utf8_lossy(&buf).to_string())
  }

  async fn send(&mut self, text: &str) -> Result<(), String> {
    self
      .io
      .write_all(text.as_bytes())
      .await
      .map_err(|e| format!("写入邮件服务器失败: {e}"))?;
    self.io.flush().await.map_err(|e| format!("发送命令失败: {e}"))
  }

  /// 读取到指定 tag 的完整响应（包含 literal 数据）。若遇续行 `+ ` 则自动发空行取消。
  async fn read_until_tag(&mut self, tag: &str) -> Result<Vec<u8>, String> {
    let mut out: Vec<u8> = Vec::new();
    loop {
      let line = self.read_line().await?;
      if line.starts_with("+") && !line.starts_with("+ ") {
        // 无内容续行（少见），直接确认
      }
      if line.starts_with('+') {
        self.send("\r\n").await?;
        out.extend_from_slice(line.as_bytes());
        continue;
      }
      out.extend_from_slice(line.as_bytes());
      if let Some(n) = trailing_literal_size(&line) {
        let mut lit = vec![0u8; n];
        self
          .io
          .read_exact(&mut lit)
          .await
          .map_err(|e| format!("读取邮件内容失败: {e}"))?;
        out.extend_from_slice(&lit);
        continue;
      }
      if line.starts_with(tag) {
        return Ok(out);
      }
    }
  }

  async fn cmd(&mut self, body: &str) -> Result<(bool, Vec<u8>), String> {
    self.tag += 1;
    let tag = format!("M{}", self.tag);
    self.send(&format!("{tag} {body}\r\n")).await?;
    let resp = self.read_until_tag(&tag).await?;
    let text = String::from_utf8_lossy(&resp).to_string();
    let ok = text
      .lines()
      .rev()
      .find(|l| l.starts_with(&tag))
      .map(|l| l.contains(" OK"))
      .unwrap_or(false);
    Ok((ok, resp))
  }

  async fn auth(&mut self, acc: &MailAccount) -> Result<(), String> {
    // 1) 读取欢迎语（可能是 * OK 或 * PREAUTH）
    let greet = self.read_line().await?;
    if !greet.contains("OK") && !greet.contains("PREAUTH") {
      return Err(format!("IMAP 欢迎语异常: {}", greet.trim()));
    }
    if greet.contains("PREAUTH") {
      return Ok(());
    }
    if acc.auth_kind == "password" {
      let sec = load_secret(&acc.id);
      let pwd = sec.app_password.clone();
      if pwd.is_empty() {
        return Err("尚未保存应用专用密码".to_string());
      }
      let (ok, resp) = self.cmd(&format!("LOGIN {} {}", imap_quote(&acc.email), imap_quote(&pwd))).await?;
      if !ok {
        return Err(format!("IMAP 登录失败: {}", first_tag_line(&resp)));
      }
      return Ok(());
    }
    let access = refresh_access_token(acc).await?;
    self.tag += 1;
    let tag = format!("M{}", self.tag);
    self
      .send(&format!("{tag} AUTHENTICATE XOAUTH2 {}\r\n", xoauth2_b64(&acc.email, &access)))
      .await?;
    let mut buf: Vec<u8> = Vec::new();
    loop {
      let line = self.read_line().await?;
      if line.starts_with('+') {
        // 服务器要求空行结束（鉴权失败）
        self.send("\r\n").await?;
        buf.extend_from_slice(line.as_bytes());
        continue;
      }
      buf.extend_from_slice(line.as_bytes());
      if line.starts_with(&tag) {
        break;
      }
    }
    let text = String::from_utf8_lossy(&buf).to_string();
    if !text.contains(" OK") {
      return Err(format!("IMAP OAuth 登录失败: {}", text.lines().last().unwrap_or("")));
    }
    Ok(())
  }

  async fn open(acc: &MailAccount) -> Result<Imap, String> {
    let cfg = server_cfg(acc);
    let tcp = open_tcp(acc, &cfg.imap_host, cfg.imap_port).await?;
    let tls = tls_connect(&cfg.imap_host, tcp).await?;
    let mut imap = Imap {
      io: BufReader::new(Stream::Tls(Box::new(tls))),
      tag: 0,
    };
    imap.auth(acc).await?;
    let (ok, resp) = imap.cmd("SELECT INBOX").await?;
    if !ok {
      return Err(format!("选择收件箱失败: {}", first_tag_line(&resp)));
    }
    Ok(imap)
  }
}

fn trailing_literal_size(line: &str) -> Option<usize> {
  let t = line.trim_end_matches(['\r', '\n']);
  if !t.ends_with('}') {
    return None;
  }
  let open = t.rfind('{')?;
  let num = &t[open + 1..t.len() - 1];
  if num.ends_with('+') {
    return None;
  }
  num.parse::<usize>().ok()
}

fn first_tag_line(resp: &[u8]) -> String {
  let text = String::from_utf8_lossy(resp);
  text
    .lines()
    .rev()
    .find(|l| l.starts_with('M'))
    .map(|s| s.trim().to_string())
    .unwrap_or_else(|| "未知错误".to_string())
}

fn parse_search_uids(resp: &[u8]) -> Vec<u32> {
  let text = String::from_utf8_lossy(resp);
  let mut uids: Vec<u32> = Vec::new();
  for line in text.lines() {
    let l = line.trim();
    if let Some(rest) = l.strip_prefix("* SEARCH") {
      for tok in rest.split_whitespace() {
        if let Ok(u) = tok.parse::<u32>() {
          uids.push(u);
        }
      }
    }
  }
  uids.sort_unstable();
  uids.dedup();
  uids
}

fn extract_literal(resp: &[u8]) -> Option<Vec<u8>> {
  // 找到第一个 `BODY[...] {n}\r\n` 后的 n 字节 literal
  let hay = resp;
  let pos = find_subslice(hay, b"BODY[")?;
  let mut i = pos;
  while i < hay.len() && hay[i] != b'{' {
    i += 1;
  }
  if i >= hay.len() {
    return None;
  }
  let start_brace = i;
  let mut j = i + 1;
  while j < hay.len() && hay[j] != b'}' {
    j += 1;
  }
  if j >= hay.len() {
    return None;
  }
  let n: usize = std::str::from_utf8(&hay[start_brace + 1..j]).ok()?.parse().ok()?;
  let mut data_start = j + 1;
  if data_start < hay.len() && hay[data_start] == b'\r' {
    data_start += 1;
  }
  if data_start < hay.len() && hay[data_start] == b'\n' {
    data_start += 1;
  }
  if data_start + n > hay.len() {
    return None;
  }
  Some(hay[data_start..data_start + n].to_vec())
}

fn find_subslice(hay: &[u8], needle: &[u8]) -> Option<usize> {
  if needle.is_empty() || hay.len() < needle.len() {
    return None;
  }
  hay.windows(needle.len()).position(|w| w == needle)
}

fn response_has_seen(resp: &[u8]) -> bool {
  let text = String::from_utf8_lossy(resp);
  if let Some(p) = text.find("FLAGS (") {
    let rest = &text[p + 7..];
    if let Some(end) = rest.find(')') {
      return rest[..end].contains("\\Seen");
    }
  }
  false
}

// ---------------------------------------------------------------------------
// 邮件解析（RFC822 / MIME / RFC2047 / base64 / QP）
// ---------------------------------------------------------------------------
fn header_end(raw: &[u8]) -> usize {
  raw
    .windows(4)
    .position(|w| w == b"\r\n\r\n")
    .map(|p| p)
    .or_else(|| raw.windows(2).position(|w| w == b"\n\n"))
    .unwrap_or(raw.len())
}

fn split_headers_body(raw: &[u8]) -> (Vec<(String, String)>, Vec<u8>) {
  let end = header_end(raw);
  let sep_len = if end + 4 <= raw.len() && &raw[end..end + 4] == b"\r\n\r\n" { 4 } else if end + 2 <= raw.len() && &raw[end..end + 2] == b"\n\n" { 2 } else { 0 };
  let head_text = String::from_utf8_lossy(&raw[..end]).to_string();
  let body = if end + sep_len <= raw.len() { raw[end + sep_len..].to_vec() } else { Vec::new() };
  let mut headers: Vec<(String, String)> = Vec::new();
  for line in head_text.lines() {
    if line.starts_with(' ') || line.starts_with('\t') {
      if let Some(last) = headers.last_mut() {
        last.1.push(' ');
        last.1.push_str(line.trim());
      }
      continue;
    }
    if let Some((k, v)) = line.split_once(':') {
      headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
    }
  }
  (headers, body)
}

fn header_val(headers: &[(String, String)], name: &str) -> String {
  headers
    .iter()
    .find(|(k, _)| k == name)
    .map(|(_, v)| v.clone())
    .unwrap_or_default()
}

fn decode_rfc2047(input: &str) -> String {
  let mut out = String::new();
  let mut rest = input;
  while let Some(start) = rest.find("=?") {
    out.push_str(&rest[..start]);
    let after = &rest[start + 2..];
    let Some(end_rel) = after.find("?=") else {
      out.push_str(&rest[start..]);
      return out;
    };
    let token = &after[..end_rel];
    let mut parts = token.splitn(3, '?');
    let charset = parts.next().unwrap_or("utf-8").to_ascii_lowercase();
    let enc = parts.next().unwrap_or("B").to_ascii_uppercase();
    let data = parts.next().unwrap_or("");
    let bytes: Vec<u8> = match enc.as_str() {
      "B" => base64::engine::general_purpose::STANDARD
        .decode(data.as_bytes())
        .unwrap_or_default(),
      "Q" => {
        let mut v: Vec<u8> = Vec::new();
        let b = data.as_bytes();
        let mut i = 0;
        while i < b.len() {
          if b[i] == b'_' {
            v.push(b' ');
            i += 1;
          } else if b[i] == b'=' && i + 2 < b.len() {
            let hex = std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("");
            if let Ok(x) = u8::from_str_radix(hex, 16) {
              v.push(x);
              i += 3;
            } else {
              v.push(b[i]);
              i += 1;
            }
          } else {
            v.push(b[i]);
            i += 1;
          }
        }
        v
      }
      _ => data.as_bytes().to_vec(),
    };
    let _ = charset;
    out.push_str(&String::from_utf8_lossy(&bytes));
    rest = &after[end_rel + 2..];
  }
  out.push_str(rest);
  out
}

fn decode_quoted_printable(input: &str) -> Vec<u8> {
  let b = input.as_bytes();
  let mut out: Vec<u8> = Vec::new();
  let mut i = 0;
  while i < b.len() {
    if b[i] == b'=' {
      if i + 1 < b.len() && b[i + 1] == b'\n' {
        i += 2;
        continue;
      }
      if i + 2 < b.len() && b[i + 1] == b'\r' && b[i + 2] == b'\n' {
        i += 3;
        continue;
      }
      if i + 2 < b.len() {
        let hex = std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("");
        if let Ok(x) = u8::from_str_radix(hex, 16) {
          out.push(x);
          i += 3;
          continue;
        }
      }
    }
    out.push(b[i]);
    i += 1;
  }
  out
}

/// V1.1.20（第 7 项 · 真凶 1）：完整 HTML 实体解码（数字十进制 / 十六进制 + 常见命名实体）——
/// Outlook HTML 正文里中文乱码常以 `&auml;&frac12;&nbsp;&aring;&yen;&frac12;` 形式出现，
/// 旧 strip_html 只解 5 个实体，`&nbsp;` 与命名实体把乱码劈成两截，fix_mojibake 就失灵了。
fn decode_html_entities(s: &str) -> String {
  let mut out = String::with_capacity(s.len());
  let bytes = s.as_bytes();
  let mut i = 0usize;
  while i < bytes.len() {
    if bytes[i] == b'&' {
      // 向后最多找 12 个字节内的 ';'
      let max_end = (i + 13).min(bytes.len());
      let mut semi: Option<usize> = None;
      let mut k = i + 1;
      while k < max_end {
        if bytes[k] == b';' {
          semi = Some(k);
          break;
        }
        if !bytes[k].is_ascii_alphanumeric() && bytes[k] != b'#' {
          break;
        }
        k += 1;
      }
      if let Some(end) = semi {
        let ent = &s[i + 1..end];
        let decoded: Option<char> = if let Some(hex) = ent.strip_prefix("#x").or_else(|| ent.strip_prefix("#X")) {
          u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
        } else if let Some(dec) = ent.strip_prefix('#') {
          dec.parse::<u32>().ok().and_then(char::from_u32)
        } else {
          match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            "ensp" => Some('\u{2002}'),
            "emsp" => Some('\u{2003}'),
            "thinsp" => Some('\u{2009}'),
            "ndash" => Some('\u{2013}'),
            "mdash" => Some('\u{2014}'),
            "lsquo" => Some('\u{2018}'),
            "rsquo" => Some('\u{2019}'),
            "ldquo" => Some('\u{201C}'),
            "rdquo" => Some('\u{201D}'),
            "bull" => Some('\u{2022}'),
            "hellip" => Some('\u{2026}'),
            "trade" => Some('\u{2122}'),
            "euro" => Some('\u{20AC}'),
            "iexcl" => Some('\u{A1}'),
            "cent" => Some('\u{A2}'),
            "pound" => Some('\u{A3}'),
            "curren" => Some('\u{A4}'),
            "yen" => Some('\u{A5}'),
            "brvbar" => Some('\u{A6}'),
            "sect" => Some('\u{A7}'),
            "uml" => Some('\u{A8}'),
            "copy" => Some('\u{A9}'),
            "ordf" => Some('\u{AA}'),
            "laquo" => Some('\u{AB}'),
            "not" => Some('\u{AC}'),
            "shy" => Some('\u{AD}'),
            "reg" => Some('\u{AE}'),
            "macr" => Some('\u{AF}'),
            "deg" => Some('\u{B0}'),
            "plusmn" => Some('\u{B1}'),
            "sup2" => Some('\u{B2}'),
            "sup3" => Some('\u{B3}'),
            "acute" => Some('\u{B4}'),
            "micro" => Some('\u{B5}'),
            "para" => Some('\u{B6}'),
            "middot" => Some('\u{B7}'),
            "cedil" => Some('\u{B8}'),
            "sup1" => Some('\u{B9}'),
            "ordm" => Some('\u{BA}'),
            "raquo" => Some('\u{BB}'),
            "frac14" => Some('\u{BC}'),
            "frac12" => Some('\u{BD}'),
            "frac34" => Some('\u{BE}'),
            "iquest" => Some('\u{BF}'),
            "Agrave" => Some('\u{C0}'),
            "Aacute" => Some('\u{C1}'),
            "Acirc" => Some('\u{C2}'),
            "Atilde" => Some('\u{C3}'),
            "Auml" => Some('\u{C4}'),
            "Aring" => Some('\u{C5}'),
            "AElig" => Some('\u{C6}'),
            "Ccedil" => Some('\u{C7}'),
            "Egrave" => Some('\u{C8}'),
            "Eacute" => Some('\u{C9}'),
            "Ecirc" => Some('\u{CA}'),
            "Euml" => Some('\u{CB}'),
            "Igrave" => Some('\u{CC}'),
            "Iacute" => Some('\u{CD}'),
            "Icirc" => Some('\u{CE}'),
            "Iuml" => Some('\u{CF}'),
            "ETH" => Some('\u{D0}'),
            "Ntilde" => Some('\u{D1}'),
            "Ograve" => Some('\u{D2}'),
            "Oacute" => Some('\u{D3}'),
            "Ocirc" => Some('\u{D4}'),
            "Otilde" => Some('\u{D5}'),
            "Ouml" => Some('\u{D6}'),
            "times" => Some('\u{D7}'),
            "Oslash" => Some('\u{D8}'),
            "Ugrave" => Some('\u{D9}'),
            "Uacute" => Some('\u{DA}'),
            "Ucirc" => Some('\u{DB}'),
            "Uuml" => Some('\u{DC}'),
            "Yacute" => Some('\u{DD}'),
            "THORN" => Some('\u{DE}'),
            "szlig" => Some('\u{DF}'),
            "agrave" => Some('\u{E0}'),
            "aacute" => Some('\u{E1}'),
            "acirc" => Some('\u{E2}'),
            "atilde" => Some('\u{E3}'),
            "auml" => Some('\u{E4}'),
            "aring" => Some('\u{E5}'),
            "aelig" => Some('\u{E6}'),
            "ccedil" => Some('\u{E7}'),
            "egrave" => Some('\u{E8}'),
            "eacute" => Some('\u{E9}'),
            "ecirc" => Some('\u{EA}'),
            "euml" => Some('\u{EB}'),
            "igrave" => Some('\u{EC}'),
            "iacute" => Some('\u{ED}'),
            "icirc" => Some('\u{EE}'),
            "iuml" => Some('\u{EF}'),
            "eth" => Some('\u{F0}'),
            "ntilde" => Some('\u{F1}'),
            "ograve" => Some('\u{F2}'),
            "oacute" => Some('\u{F3}'),
            "ocirc" => Some('\u{F4}'),
            "otilde" => Some('\u{F5}'),
            "ouml" => Some('\u{F6}'),
            "divide" => Some('\u{F7}'),
            "oslash" => Some('\u{F8}'),
            "ugrave" => Some('\u{F9}'),
            "uacute" => Some('\u{FA}'),
            "ucirc" => Some('\u{FB}'),
            "uuml" => Some('\u{FC}'),
            "yacute" => Some('\u{FD}'),
            "thorn" => Some('\u{FE}'),
            "yuml" => Some('\u{FF}'),
            _ => None,
          }
        };
        if let Some(c) = decoded {
          out.push(c);
          i = end + 1;
          continue;
        }
      }
    }
    // 非实体：按 UTF-8 字符推进
    let ch = s[i..].chars().next().unwrap_or('\u{FFFD}');
    out.push(ch);
    i += ch.len_utf8();
  }
  out
}

fn strip_html(html: &str) -> String {
  let mut out = String::new();
  let mut in_tag = false;
  let mut in_style = false;
  let lower = html.to_ascii_lowercase();
  let bytes = html.as_bytes();
  let mut i = 0;
  while i < bytes.len() {
    let c = bytes[i] as char;
    if !in_tag && c == '<' {
      if lower[i..].starts_with("<style") || lower[i..].starts_with("<script") {
        in_style = true;
      }
      in_tag = true;
      i += 1;
      continue;
    }
    if in_tag {
      if c == '>' {
        in_tag = false;
        if in_style && (lower[i..].starts_with("</style") || lower[i..].starts_with("</script")) {
          in_style = false;
        }
        // 换行标签
      }
      i += 1;
      continue;
    }
    if in_style {
      i += 1;
      continue;
    }
    out.push(c);
    i += 1;
  }
  decode_html_entities(&out)
}

fn ct_param(content_type: &str, key: &str) -> Option<String> {
  for part in content_type.split(';').skip(1) {
    let p = part.trim();
    if let Some((k, v)) = p.split_once('=') {
      if k.trim().eq_ignore_ascii_case(key) {
        return Some(v.trim().trim_matches('"').to_string());
      }
    }
  }
  None
}

fn decode_part_body(headers: &[(String, String)], body: &[u8]) -> String {
  let cte = header_val(headers, "content-transfer-encoding").to_ascii_lowercase();
  if cte.contains("base64") {
    let cleaned: String = String::from_utf8_lossy(body).chars().filter(|c| !c.is_whitespace()).collect();
    let bytes = base64::engine::general_purpose::STANDARD.decode(cleaned.as_bytes()).unwrap_or_default();
    return String::from_utf8_lossy(&bytes).to_string();
  }
  if cte.contains("quoted-printable") {
    let bytes = decode_quoted_printable(&String::from_utf8_lossy(body));
    return String::from_utf8_lossy(&bytes).to_string();
  }
  String::from_utf8_lossy(body).to_string()
}

fn collect_text_parts(raw: &[u8], depth: usize, plain: &mut Vec<String>, html: &mut Vec<String>) {
  if depth > 4 {
    return;
  }
  let (headers, body) = split_headers_body(raw);
  let ct = header_val(&headers, "content-type");
  let ct_l = ct.to_ascii_lowercase();
  if ct_l.starts_with("multipart/") {
    if let Some(boundary) = ct_param(&ct, "boundary") {
      let delim = format!("--{boundary}");
      let raw_body = body;
      let mut parts: Vec<Vec<u8>> = Vec::new();
      let mut cur: Option<Vec<u8>> = None;
      // 按字节切分，保留原文
      let mut positions: Vec<usize> = Vec::new();
      let bytes = raw_body.as_slice();
      let db = delim.as_bytes();
      let mut i = 0;
      while i + db.len() <= bytes.len() {
        if &bytes[i..i + db.len()] == db {
          positions.push(i);
          i += db.len();
        } else {
          i += 1;
        }
      }
      for (idx, pos) in positions.iter().enumerate() {
        if let Some(prev) = cur.take() {
          let mut p = prev;
          // 去掉结尾的 \r\n
          if p.len() >= 2 && &p[p.len() - 2..] == b"\r\n" {
            p.truncate(p.len() - 2);
          } else if p.len() >= 1 && p[p.len() - 1] == b'\n' {
            p.truncate(p.len() - 1);
          }
          parts.push(p);
        }
        let after = pos + db.len();
        // 跳过 `--` 结束标记与行尾
        let mut start = after;
        if start + 2 <= bytes.len() && &bytes[start..start + 2] == b"--" {
          break;
        }
        while start < bytes.len() && (bytes[start] == b'\r' || bytes[start] == b'\n' || bytes[start] == b' ' || bytes[start] == b'\t') {
          start += 1;
        }
        cur = Some(bytes[start..].to_vec());
        let _ = idx;
      }
      if let Some(prev) = cur.take() {
        let mut p = prev;
        if p.len() >= 2 && &p[p.len() - 2..] == b"\r\n" {
          p.truncate(p.len() - 2);
        }
        parts.push(p);
      }
      for p in parts {
        collect_text_parts(&p, depth + 1, plain, html);
      }
    }
    return;
  }
  if ct_l.starts_with("text/plain") || ct.is_empty() {
    let text = decode_part_body(&headers, &body);
    if !text.trim().is_empty() {
      plain.push(text);
    }
  } else if ct_l.starts_with("text/html") {
    let text = decode_part_body(&headers, &body);
    let stripped = strip_html(&text);
    if !stripped.trim().is_empty() {
      html.push(stripped);
    }
  }
}

fn tidy_text(raw: &str) -> String {
  let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
  let mut out_lines: Vec<String> = Vec::new();
  let mut blank_run = 0;
  for line in normalized.lines() {
    let l = line.trim_end();
    if l.trim().is_empty() {
      blank_run += 1;
      if blank_run > 1 {
        continue;
      }
      out_lines.push(String::new());
    } else {
      blank_run = 0;
      out_lines.push(l.to_string());
    }
  }
  out_lines.join("\n").trim().to_string()
}

/// 把地址头 "名字 <a@b.com>" 拆成 (显示名, 地址)
fn split_address(raw: &str) -> (String, String) {
  let s = raw.trim();
  if let Some(l) = s.rfind('<') {
    if let Some(r) = s.rfind('>') {
      if r > l {
        let name = s[..l].trim().trim_matches('"').to_string();
        let addr = s[l + 1..r].trim().to_string();
        return (decode_rfc2047(&name), addr);
      }
    }
  }
  (String::new(), s.to_string())
}

fn parse_message(uid: u32, raw: &[u8], unread: bool) -> MailSummary {
  let (headers, _body) = split_headers_body(raw);
  let from_raw = decode_rfc2047(&header_val(&headers, "from"));
  let (from_name, from_addr) = split_address(&from_raw);
  let from = if from_name.is_empty() { from_addr.clone() } else { from_name };
  let subject = fix_mojibake(&decode_rfc2047(&header_val(&headers, "subject")));
  let from = fix_mojibake(&from);
  let from_addr = fix_mojibake(&from_addr);
  let date_raw = header_val(&headers, "date");
  let date_ms = chrono::DateTime::parse_from_rfc2822(date_raw.trim())
    .map(|d| d.timestamp_millis().max(0) as u64)
    .unwrap_or(0);
  let message_id = header_val(&headers, "message-id").trim().to_string();
  let mut plain: Vec<String> = Vec::new();
  let mut html: Vec<String> = Vec::new();
  collect_text_parts(raw, 0, &mut plain, &mut html);
  let mut body = if !plain.is_empty() { plain.join("\n\n") } else { html.join("\n\n") };
  body = tidy_text(&fix_mojibake(&body));
  if body.chars().count() > 20_000 {
    body = body.chars().take(20_000).collect::<String>();
  }
  let code = extract_code(&format!("{subject}\n{body}")).unwrap_or_default();
  MailSummary {
    uid,
    from,
    from_addr,
    subject,
    date_ms,
    date_text: date_raw,
    body,
    code,
    unread,
    message_id,
    folder: "inbox".to_string(),
  }
}

// ---------------------------------------------------------------------------
// 验证码自动正则提取（纯手写，不引入 regex 依赖）
// ---------------------------------------------------------------------------
/// V1.1.17（第 8 项）：修复「UTF-8 字节被当成 Latin-1/Windows-1252 解码」产生的乱码
/// （如 `1ä½ å¥½` → `1你好`，`å è ª æ ç` → `发自`）。
/// 判定很保守：字符串里 ≥2 个 U+0080..U+00FF 字符、全部字符都 ≤ U+00FF、且按字节重新拼回后是合法 UTF-8 才替换。
/// V1.1.18（C9）：单字符 → 原始字节（latin-1 / C1 控制字符 / Windows-1252 特殊字符均还原）。
fn mojibake_char_to_byte(c: char) -> Option<u8> {
  let cp = c as u32;
  if cp <= 0xFF {
    return Some(cp as u8);
  }
  Some(match c {
    '\u{20AC}' => 0x80,
    '\u{201A}' => 0x82,
    '\u{0192}' => 0x83,
    '\u{201E}' => 0x84,
    '\u{2026}' => 0x85,
    '\u{2020}' => 0x86,
    '\u{2021}' => 0x87,
    '\u{02C6}' => 0x88,
    '\u{2030}' => 0x89,
    '\u{0160}' => 0x8A,
    '\u{2039}' => 0x8B,
    '\u{0152}' => 0x8C,
    '\u{017D}' => 0x8E,
    '\u{2018}' => 0x91,
    '\u{2019}' => 0x92,
    '\u{201C}' => 0x93,
    '\u{201D}' => 0x94,
    '\u{2022}' => 0x95,
    '\u{2013}' => 0x96,
    '\u{2014}' => 0x97,
    '\u{02DC}' => 0x98,
    '\u{2122}' => 0x99,
    '\u{0161}' => 0x9A,
    '\u{203A}' => 0x9B,
    '\u{0153}' => 0x9C,
    '\u{017E}' => 0x9E,
    '\u{0178}' => 0x9F,
    _ => return None,
  })
}

/// V1.1.19（第 1 项）：常用汉字频次表（前 ~700 高频字，按频次降序）。
/// 仅用于「乱码片段里被规范成空格的 UTF-8 续字节」在多个合法候选之间做最优选择。
const MOJIBAKE_COMMON: &str = "的一是了我不人在他有这个上们来到时大地为子中你说生国年着就那和要她出也得里后自以会家可下而过天去能对小多然于心学么之都好看起发当没成只如事把还用第样道想作种开美总从无情己面最女但现前些所同日手又行意动方期它头经长儿回位分爱老因很给名法间斯知世什两次使身者被高已亲其进此话常与活正感见明问力理尔点文几定本公特做外孩相西果走将月十实向声车全信重三机工物气每并别真打太新比才便夫再书部水像眼等体却加电主界门利海受听表德少克代员许先口由死安写性马光白或住难望教命花结乐色更拉东神记处让母父应直字场平报友关放至张认接告入笑内英军候民岁往何度山觉路带万男边风解叫任金快原吃妈变通师立象数四失满战远格士音轻目条呢病始达深完今提求清王化空业思切怎非找片罗钱吗语元喜曾离飞科言干流欢约各即指合反题必该论交终林请医晚制球决传画保读运及则房早院量苦火布品近坐产答星精视五连司巴奇管类未朋且婚台夜青北队久乎越观落尽形影红爸百令周吧识步希亚术留市半热送兴造谈容极随演收首根讲整式取照办强石古华拿计您装似足双妻尼转诉米称丽客南领节衣站黑刻统断福城故历惊脸选包紧争另建维绝树系伤示愿持千史谁准联妇纪基买志静阿诗独复痛消社算义竟确酒需单治卡幸兰念举仅钟怕共毛句息功官待究跟穿室易游程号居考突皮哪费倒价图具刚脑永歌响商礼细黄块脚味灵改据般破引食仍存众注笔甚某按宽露呀";
/// V1.1.19（第 1 项）：常见双字词（用于局部乱码片段的最优候选打分，弱先验，不影响纯英文与正常中文）。
const MOJIBAKE_WORDS: &str = "发自 自我 我的 你好 您好 谢谢 感谢 收到 回复 邮件 验证码 登录 账号 密码 截图 图片 文件 下载 上传 发送 消息 明天 今天 昨天 时间 可以 没有 什么 怎么 为什么 这个 那个 我们 你们 他们 自己 已经 还是 但是 因为 所以 如果 现在 可能 需要 问题 工作 项目 公司 客户 合同 协议 付款 转账 金额 发票 订单 快递 地址 电话 联系 确认 完成 好的 稍等 马上 正在 处理 一会 辛苦 麻烦 一个 一下 这样 那样 时候 知道 觉得 主题 发件人 收件箱 发件箱 来自 是的 不是 就是 还有 以及 关于 应该 必须 进行 通过 使用 发现 出现 开始 结束 继续 支持 版本 更新";

fn mojibake_char_score(c: char) -> f32 {
  let cp = c as u32;
  if cp < 0x80 {
    return if c == ' ' { 0.4 } else { 0.3 };
  }
  if let Some(rank) = MOJIBAKE_COMMON.chars().position(|x| x == c) {
    return 10.0 - (rank as f32) / 80.0;
  }
  if (0x4E00..=0x9FFF).contains(&cp) || (0x3400..=0x4DBF).contains(&cp) {
    return 1.0;
  }
  if (0x80..=0x9F).contains(&cp) {
    return -30.0;
  }
  if cp == 0xA0 {
    return -5.0;
  }
  if (0x3000..=0x303F).contains(&cp) || (0xFF00..=0xFFEF).contains(&cp) {
    return 2.5;
  }
  if (0x2000..=0x206F).contains(&cp) {
    return 1.5;
  }
  0.5
}

fn mojibake_word_bonus(prev: char, cur: char) -> f32 {
  if prev == '\0' || prev == ' ' || cur == ' ' || cur == '\0' {
    return 0.0;
  }
  let mut buf = [0u8; 8];
  let mut n = 0usize;
  for ch in [prev, cur] {
    let mut tmp = [0u8; 4];
    let enc = ch.encode_utf8(&mut tmp).as_bytes();
    if n + enc.len() > buf.len() {
      return 0.0;
    }
    buf[n..n + enc.len()].copy_from_slice(enc);
    n += enc.len();
  }
  let Ok(pair) = std::str::from_utf8(&buf[..n]) else {
    return 0.0;
  };
  if MOJIBAKE_WORDS.contains(pair) {
    4.0
  } else {
    0.0
  }
}

/// V1.1.19（第 1 项）：局部连续乱码片段（span）修复 —— 只切出含可疑字节（U+0080..U+00FF / CP1252 特殊映射字符）
/// 及其间/尾部空格的小段逐段还原；正常 ASCII 英文单词之间的空格原样保留，绝不再对整封邮件做 repair_space_loss。
/// 片段内部：空格既可能是真实空格（片段尾部），也可能是被邮箱/网页规范成空格的 UTF-8 续字节（0x80..0x9F 或 0xA0），
/// 用逐拍动态规划在全部合法 UTF-8 组合里按常用字/常见词打分选最优（候选数量有上限，绝不爆内存）。
fn decode_mojibake_span(span: &str) -> Option<String> {
  // 先试直接按字节拼回（latin-1 / C1 / CP1252 已还原、或 NBSP=0xA0 完整的情况）
  let mut direct: Vec<u8> = Vec::with_capacity(span.len());
  let mut ok_direct = true;
  for c in span.chars() {
    if c == ' ' {
      direct.push(0x20);
    } else if let Some(b) = mojibake_char_to_byte(c) {
      direct.push(b);
    } else {
      ok_direct = false;
      break;
    }
  }
  if ok_direct {
    if let Ok(t) = std::str::from_utf8(&direct) {
      if t != span && t.chars().any(|c| (c as u32) >= 0x80) {
        return Some(t.to_string());
      }
    }
  }
  let units: Vec<(u8, bool)> = span
    .chars()
    .map(|c| {
      if c == ' ' {
        (0x20u8, true)
      } else {
        (mojibake_char_to_byte(c).unwrap_or(0x20), false)
      }
    })
    .collect();
  let n = units.len();
  if n > 192 || units.iter().filter(|(_, sp)| *sp).count() > 80 {
    return None;
  }
  // V1.1.20（第 7 项 · 真凶 2）：字符级束搜索（BEAM=32）—— 不再用「全部中间状态按分数剪到 64 条」，
  // 修复 V1.1.19 里「和 / 后」等高频字候选把「发」分支整条剪掉 → 长片段（å  è ªæ  ç）直接还原失败的问题。
  const BEAM: usize = 32;
  let mut dp: Vec<Vec<(f32, String, char)>> = vec![Vec::new(); n + 1];
  dp[0].push((0.0, String::new(), '\0'));
  for i in 0..n {
    if dp[i].is_empty() {
      continue;
    }
    let base: Vec<(f32, String, char)> = dp[i].clone();
    let (b, sp) = units[i];
    let mut toks: Vec<(usize, char)> = Vec::new();
    if sp {
      toks.push((1, ' '));
    } else if b < 0x80 {
      toks.push((1, b as char));
    } else {
      let need: usize = if (0xC2..=0xDF).contains(&b) {
        1
      } else if (0xE0..=0xEF).contains(&b) {
        2
      } else if (0xF0..=0xF4).contains(&b) {
        3
      } else {
        0
      };
      if need > 0 && i + need < n {
        let mut combos: Vec<u32> = vec![b as u32];
        let mut good = true;
        for k in 0..need {
          let (ub, usp) = units[i + 1 + k];
          let mut nxt: Vec<u32> = Vec::new();
          if usp {
            if combos.len() * 33 > 1200 {
              good = false;
              break;
            }
            for &p in &combos {
              nxt.push((p << 8) | 0xA0);
              for x in 0..32u8 {
                nxt.push((p << 8) | (0x80 + x) as u32);
              }
            }
          } else if (0x80..=0xBF).contains(&ub) {
            for &p in &combos {
              nxt.push((p << 8) | ub as u32);
            }
          } else {
            good = false;
            break;
          }
          combos = nxt;
        }
        if good {
          let tot = 1 + need;
          for p in combos {
            let mut buf = [0u8; 4];
            let mut v = p;
            for j in (0..tot).rev() {
              buf[j] = (v & 0xFF) as u8;
              v >>= 8;
            }
            if let Ok(s) = std::str::from_utf8(&buf[..tot]) {
              let mut it = s.chars();
              if let Some(ch) = it.next() {
                if it.next().is_none() && !(0x80..=0x9F).contains(&(ch as u32)) {
                  toks.push((tot, ch));
                }
              }
            }
          }
        }
      }
    }
    // 多字节候选最多保留得分最高的 24 个（ASCII / 空格字面量始终保留）
    if toks.len() > 24 {
      let mut keep: Vec<(usize, char)> = Vec::new();
      let mut rest: Vec<(usize, char)> = Vec::new();
      for t in toks {
        if (t.1 as u32) < 0x80 {
          keep.push(t);
        } else {
          rest.push(t);
        }
      }
      rest.sort_by(|a, b| {
        mojibake_char_score(b.1)
          .partial_cmp(&mojibake_char_score(a.1))
          .unwrap_or(std::cmp::Ordering::Equal)
      });
      rest.truncate(24);
      keep.extend(rest);
      toks = keep;
    }
    for &(consumed, ch) in &toks {
      let j = i + consumed;
      if j > n {
        continue;
      }
      let add = mojibake_char_score(ch);
      for (sc, text, prev) in base.iter() {
        let nsc = sc + add + mojibake_word_bonus(*prev, ch);
        let mut nt = text.clone();
        nt.push(ch);
        dp[j].push((nsc, nt, ch));
      }
    }
    let lim = n.min(i + 4);
    for j in i + 1..=lim {
      if dp[j].len() > BEAM * 2 {
        let v = &mut dp[j];
        v.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        v.truncate(BEAM);
      }
    }
  }
  let mut best: Option<(f32, String)> = None;
  for (sc, text, _prev) in dp[n].iter() {
    if text.is_empty() || text.chars().all(|c| c == ' ') {
      continue;
    }
    if text.chars().any(|c| matches!(c as u32, 0x80..=0x9F)) {
      continue;
    }
    if best.as_ref().map(|(bs, _)| *sc > *bs).unwrap_or(true) {
      best = Some((*sc, text.clone()));
    }
  }
  let (score, text) = best?;
  if text == span {
    return None;
  }
  // V1.1.20（第 7 项）：「不要因 score <= 0.0 放过明确中文 UTF-8→Latin1 序列」—— 只要还原结果含中文/全角标点就接受。
  let has_cjk = text.chars().any(|c| {
    (0x3400..=0x9FFF).contains(&(c as u32))
      || (0x3000..=0x303F).contains(&(c as u32))
      || (0xFF00..=0xFFEF).contains(&(c as u32))
  });
  if score > 0.0 || has_cjk {
    Some(text)
  } else {
    None
  }
}

pub fn fix_mojibake(s: &str) -> String {
  if s.is_ascii() {
    return s.to_string();
  }
  let is_suspicious = |c: char| mojibake_char_to_byte(c).map(|b| b >= 0x80).unwrap_or(false);
  let chars: Vec<char> = s.chars().collect();
  let mut out = String::with_capacity(s.len());
  let mut i = 0usize;
  while i < chars.len() {
    if is_suspicious(chars[i]) {
      let mut j = i;
      while j < chars.len() && (is_suspicious(chars[j]) || chars[j] == ' ') {
        j += 1;
      }
      let span: String = chars[i..j].iter().collect();
      // 片段里至少要有 2 个可疑高位字符才尝试还原（单个重音字母如 café 原样保留）
      let high_cnt = chars[i..j].iter().filter(|c| is_suspicious(**c)).count();
      if high_cnt >= 2 {
        if let Some(fixed) = decode_mojibake_span(&span) {
          out.push_str(&fixed);
          i = j;
          continue;
        }
      }
      out.extend(chars[i..j].iter());
      i = j;
    } else {
      out.push(chars[i]);
      i += 1;
    }
  }
  out
}

/// V1.1.17（第 8 项）：按原始字节解码 HTTP 响应体 —— 永远先按严格 UTF-8 解（JSON/OWA 就是 UTF-8），
/// 绝不信任响应头里的错误 charset（如 iso-8859-1），失败再尝试修复 latin1 双重编码，最后才 lossy。
pub fn decode_text_bytes(bytes: &[u8], _content_type: &str) -> String {
  let b = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
  if let Ok(s) = std::str::from_utf8(b) {
    return fix_mojibake(s);
  }
  // 非法 UTF-8：可能是 latin1/windows-1252 文本（逐字节映射），若还能修复成 UTF-8 则修复
  let latin: String = b.iter().map(|&x| x as char).collect();
  let fixed = fix_mojibake(&latin);
  if fixed != latin {
    return fixed;
  }
  if b.iter().any(|&x| x >= 0x80) && !b.contains(&0) {
    latin
  } else {
    String::from_utf8_lossy(b).to_string()
  }
}

/// V1.1.17（第 9 项）：严格验证码提取 ——
/// 1) 先截掉引用原文（`--- Original ---` / `-------- 原始邮件 --------` / `From:` / `发件人:` / `写道:` 之后一律不看）；
/// 2) 先把邮箱地址（如 `polarbear0013@outlook.com`）与 URL 从文本里抹掉，数字再也不会从地址里被误提；
/// 3) 只有紧邻（±60 字符内）真出现验证码关键词才提取 4–8 位数字；
/// 4) 彻底取消「没有关键词就乱抓第一个数字」的兜底。提取不到返回 None。
pub fn extract_code(text: &str) -> Option<String> {
  const KEYWORDS: &[&str] = &[
    "验证码", "校验码", "动态码", "安全码", "登录码", "确认码", "激活码", "一次性密码",
    "verification code", "security code", "passcode", "one-time", "your code", "code:", "code is",
    "pin code", "otp",
  ];
  let chars: Vec<char> = text.chars().collect();
  let lower_str: String = text.to_lowercase();
  let lower_chars: Vec<char> = lower_str.chars().collect();
  let aligned = chars.len() == lower_chars.len();

  // 1) 截掉引用原文：取所有分隔标记里最靠前的那个位置
  let mut end_char = chars.len();
  if aligned {
    const CUTS: &[&str] = &[
      "-------- 原始邮件",
      "-----原始邮件-----",
      "-----original message-----",
      "--- original ---",
      "- - - - - - - - - - - - - - - - - - - - - -",
      "发件人:",
      "发件人：",
      "from:",
      "wrote:",
      "写道",
    ];
    for pat in CUTS {
      if let Some(pos) = lower_str.find(pat) {
        let ci = lower_str[..pos].chars().count();
        if ci < end_char {
          end_char = ci;
        }
      }
    }
  }

  // 2) 抹掉邮箱地址与 URL（保留其余字符位置不变，用空格替换）
  let mut masked: Vec<char> = chars[..end_char].to_vec();
  mask_tokens(&mut masked);
  let masked_str: String = masked.iter().collect();
  let masked_lower: Vec<char> = masked_str.to_lowercase().chars().collect();
  if masked_lower.len() != masked.len() {
    return None;
  }

  // 3) 收集所有 4–8 位纯数字片段（排除小数/版本号/日期等粘连）
  let is_digit = |c: char| c.is_ascii_digit();
  let mut candidates: Vec<(usize, String)> = Vec::new();
  let mut i = 0;
  while i < masked.len() {
    if is_digit(masked[i]) {
      let start = i;
      while i < masked.len() && is_digit(masked[i]) {
        i += 1;
      }
      let len = i - start;
      if (4..=8).contains(&len) {
        let before = if start > 0 { masked[start - 1] } else { ' ' };
        let after = if i < masked.len() { masked[i] } else { ' ' };
        // 句末的 "." 不算粘连（如 "code is 8062."）；只有后面紧跟数字/字母的 "." 才当版本号/小数排除
        let after_dot_glued = after == '.'
          && masked.get(i + 1).map(|c| c.is_ascii_alphanumeric()).unwrap_or(false);
        let before_dot_glued = before == '.'
          && start >= 2
          && masked[start - 2].is_ascii_digit();
        let glued = matches!(before, '-' | '/' | ':' | '#' | '¥' | '$' | '_')
          || matches!(after, '-' | '/' | '%' | '_')
          || after_dot_glued
          || before_dot_glued;
        if !glued {
          candidates.push((start, masked[start..i].iter().collect()));
        }
      }
    } else {
      i += 1;
    }
  }
  if candidates.is_empty() {
    return None;
  }

  // 4) 必须附近真有验证码关键词（±60 字符）才提取，取离关键词最近的那个
  let mut best: Option<(usize, usize, String)> = None; // (dist, pos, code)
  for (pos, cand) in &candidates {
    let clen = cand.chars().count();
    let lo = pos.saturating_sub(60);
    let hi = (*pos + clen + 60).min(masked_lower.len());
    let window: String = masked_lower[lo..hi].iter().collect();
    let mut min_dist: Option<usize> = None;
    for k in KEYWORDS {
      let mut from = 0usize;
      while let Some(off) = window[from..].find(k) {
        let abs_hit = lo + window[..from + off].chars().count();
        // ASCII 短关键词要求词边界（避免 "otp" 命中其他单词内部）
        let ascii_word = k.chars().all(|c| c.is_ascii_alphabetic());
        let mut ok_hit = true;
        if ascii_word {
          let pre = if abs_hit > 0 { masked_lower[abs_hit - 1] } else { ' ' };
          let post_idx = abs_hit + k.chars().count();
          let post = if post_idx < masked_lower.len() { masked_lower[post_idx] } else { ' ' };
          if pre.is_ascii_alphanumeric() || post.is_ascii_alphanumeric() {
            ok_hit = false;
          }
        }
        if ok_hit {
          let hit_end = abs_hit + k.chars().count();
          let dist = if *pos >= hit_end {
            *pos - hit_end
          } else if abs_hit >= *pos + clen {
            abs_hit - (*pos + clen)
          } else {
            0
          };
          min_dist = Some(min_dist.map_or(dist, |m: usize| m.min(dist)));
        }
        from += off + k.len();
        if from >= window.len() {
          break;
        }
      }
    }
    if let Some(dist) = min_dist {
      let better = match &best {
        Some((bd, bp, _)) => dist < *bd || (dist == *bd && *pos < *bp),
        None => true,
      };
      if better {
        best = Some((dist, *pos, cand.clone()));
      }
    }
  }
  best.map(|(_, _, c)| c)
}

/// V1.1.17（第 9 项）：把邮箱地址（xxx@yyy.zzz）与 http(s) URL 整段替换为空格，保留字符下标不动。
fn mask_tokens(chars: &mut [char]) {
  let is_addr_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '%' | '+' | '-' | '@');
  // 邮箱：从 '@' 向左右扩展
  let mut i = 0;
  while i < chars.len() {
    if chars[i] == '@' {
      let mut l = i;
      while l > 0 && is_addr_char(chars[l - 1]) && chars[l - 1] != '@' {
        l -= 1;
      }
      let mut r = i + 1;
      while r < chars.len() && (chars[r].is_ascii_alphanumeric() || chars[r] == '.' || chars[r] == '-') {
        r += 1;
      }
      if l < i && r > i + 1 {
        for c in chars.iter_mut().take(r).skip(l) {
          *c = ' ';
        }
      }
      i = r.max(i + 1);
    } else {
      i += 1;
    }
  }
  // URL：http:// 或 https:// 之后到空白
  let s: String = chars.iter().collect();
  let lower = s.to_ascii_lowercase();
  let mut start = 0usize;
  while let Some(p) = lower[start..].find("http") {
    let at = start + p;
    let rest = &lower[at..];
    if rest.starts_with("http://") || rest.starts_with("https://") {
      let mut r = at;
      let lc: Vec<char> = lower.chars().collect();
      while r < lc.len() && !lc[r].is_whitespace() {
        r += 1;
      }
      for c in chars.iter_mut().take(r).skip(at) {
        *c = ' ';
      }
      start = r;
    } else {
      start = at + 4;
    }
    if start >= lower.len() {
      break;
    }
  }
}

// ---------------------------------------------------------------------------
// V1.1.11：网页 Cookie 协议模式（Outlook OWA / Gmail Web）
// 当账号既没有 OAuth refresh_token 也没有应用专用密码时，不再直接报「尚未完成授权登录」，
// 而是纯磁盘只读复用该邮箱独立 Moltskin 指纹浏览器资料目录（account-mail-<id>）里已登录的 Cookie
// （与 AI 账号同一套零 CDP 磁盘解密链路，绝不拉起 WebView2），直接访问网页接口读取收件 / 正文 / 状态。
// ---------------------------------------------------------------------------
const MAIL_ERR_NOT_LOGGED_IN: &str = "尚未在指纹浏览器中登录，请切到网页模式登录";
const OUTLOOK_WEB_ENTRY: &str = "https://outlook.live.com/mail/0/";
/// V1.1.14：Outlook 网页协议默认的 OWA 源（如被重新跳转到 outlook.office.com 会自动跟随）。
const OUTLOOK_WEB_ORIGIN: &str = "https://outlook.live.com";
const GMAIL_WEB_ENTRY: &str = "https://mail.google.com/mail/u/0/";

/// 该邮箱在指纹浏览器里的实例键（与 AI 账号 uuid 同权：mail-<id>）。
pub fn browser_key_for(id: &str) -> String {
  format!("mail-{id}")
}

/// 邮箱网页登录入口（干净入口：Outlook 直接 outlook.live.com/mail/0/，Gmail 直接 mail.google.com/mail/u/0/）。
pub fn web_entry_url(acc: &MailAccount) -> &'static str {
  if acc.provider == PROVIDER_GMAIL {
    GMAIL_WEB_ENTRY
  } else {
    OUTLOOK_WEB_ENTRY
  }
}

/// 没有任何 OAuth 令牌 / 应用专用密码 → 走网页 Cookie 直读协议。
fn is_web_cookie_mode(acc: &MailAccount) -> bool {
  let sec = load_secret(&acc.id);
  sec.refresh_token.trim().is_empty() && sec.app_password.trim().is_empty()
}

fn account_profile_dir(acc: &MailAccount) -> PathBuf {
  if acc.profile_dir.trim().is_empty() {
    profile_dir_for(&acc.id)
  } else {
    PathBuf::from(&acc.profile_dir)
  }
}

/// V1.1.14：Outlook 网页协议可能落在的 OWA 源（含新版重新跳转后的 outlook.office.com）。
const OUTLOOK_SESSION_ORIGINS: &[&str] = &[
  "https://outlook.live.com",
  "https://outlook.office.com",
  "https://outlook.office365.com",
  "https://outlook.cloud.microsoft",
];

/// V1.1.14：某个 OWA 源下需要匹配的全部入口 URL（OWA 接口 / 邮箱页 / 根路径，Cookie 路径各不相同）。
fn outlook_urls_for_origin(origin: &str) -> Vec<String> {
  let base = origin.trim_end_matches('/');
  vec![
    format!("{base}/owa/0/service.svc"),
    format!("{base}/mail/0/"),
    format!("{base}/owa/"),
    format!("{base}/"),
  ]
}

/// V1.1.14：所有 OWA 源的入口 URL 合集（首次读盘判断是否已登录、诊断 Cookie 名称时用）。
fn outlook_urls_all() -> Vec<String> {
  let mut out = Vec::new();
  for o in OUTLOOK_SESSION_ORIGINS {
    out.extend(outlook_urls_for_origin(o));
  }
  out
}

/// V1.1.14：从 Cookie 请求头拆出（名称, 值）有序列表（同名仅保留第一次出现，忽略空项）。
fn parse_cookie_header_pairs(header: &str) -> Vec<(String, String)> {
  let mut out: Vec<(String, String)> = Vec::new();
  for part in header.split(';') {
    let part = part.trim();
    if part.is_empty() {
      continue;
    }
    let Some((name, value)) = part.split_once('=') else {
      continue;
    };
    let name = name.trim();
    if name.is_empty() {
      continue;
    }
    if out.iter().any(|(n, _)| n == name) {
      continue;
    }
    out.push((name.to_string(), value.trim().to_string()));
  }
  out
}

/// V1.1.14：Cookie 名称列表（只用于脱敏诊断日志，绝不输出值）。
fn cookie_names_of(header: &str) -> Vec<String> {
  parse_cookie_header_pairs(header).into_iter().map(|(n, _)| n).collect()
}

/// V1.1.14：解析一条 Set-Cookie：返回 (name, value, 是否删除)。删除判定：Max-Age<=0 或 Expires 在 1970 年。
fn parse_set_cookie_line(line: &str) -> Option<(String, String, bool)> {
  let first = line.split(';').next()?.trim();
  let (name, value) = first.split_once('=')?;
  let name = name.trim();
  if name.is_empty() {
    return None;
  }
  let value = value.trim().to_string();
  let mut deleted = false;
  for attr in line.split(';').skip(1) {
    let a = attr.trim();
    let lower = a.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("max-age=") {
      if let Ok(secs) = rest.trim().parse::<i64>() {
        if secs <= 0 {
          deleted = true;
        }
      }
    } else if lower.starts_with("expires=") && lower.contains("1970") {
      deleted = true;
    }
  }
  Some((name.to_string(), value, deleted))
}

/// V1.1.14：把一组 Set-Cookie 合并进现有 Cookie 请求头：同名替换 / 新增；删除型 Set-Cookie 移除同名项；
/// 其它 Cookie 保持原有顺序。
fn merge_set_cookie_into_header(cookie_header: &str, set_cookies: &[String]) -> String {
  let mut pairs = parse_cookie_header_pairs(cookie_header);
  for line in set_cookies {
    let Some((name, value, deleted)) = parse_set_cookie_line(line) else {
      continue;
    };
    if deleted {
      pairs.retain(|(n, _)| !n.eq_ignore_ascii_case(&name));
      continue;
    }
    if value.is_empty() {
      continue;
    }
    if let Some(slot) = pairs.iter_mut().find(|(n, _)| n.eq_ignore_ascii_case(&name)) {
      slot.1 = value;
    } else {
      pairs.push((name, value));
    }
  }
  pairs
    .into_iter()
    .map(|(n, v)| format!("{n}={v}"))
    .collect::<Vec<_>>()
    .join("; ")
}

/// V1.1.14：按多个目标 URL 从磁盘 Cookie 列表里挑选并去重（同名 Cookie 优先保留更具体路径 / 更精确主机 / 非空值），
/// 返回可直接放进 `Cookie:` 请求头的字符串。secure Cookie 只匹配 https。
fn cookie_header_for_urls(
  specs: &[crate::platform::ImportedCookieSpec],
  urls: &[String],
) -> String {
  struct Target {
    host: String,
    path: String,
    https: bool,
  }
  let targets: Vec<Target> = urls
    .iter()
    .filter_map(|u| url::Url::parse(u).ok())
    .filter_map(|u| {
      let host = u.host_str()?.to_ascii_lowercase();
      Some(Target {
        host,
        path: u.path().to_string(),
        https: u.scheme().eq_ignore_ascii_case("https"),
      })
    })
    .collect();
  if targets.is_empty() {
    return String::new();
  }
  // name -> (score, value)
  let mut chosen: std::collections::BTreeMap<String, (usize, String)> = std::collections::BTreeMap::new();
  for spec in specs {
    let name = spec.name.trim();
    let value = spec.value.trim();
    if name.is_empty() || value.is_empty() {
      continue;
    }
    let dom = spec.domain.trim().trim_start_matches('.').to_ascii_lowercase();
    if dom.is_empty() {
      continue;
    }
    let sp_raw = spec.path.trim();
    let sp = if sp_raw.is_empty() { "/" } else { sp_raw };
    let mut best_score: Option<usize> = None;
    for t in &targets {
      let host_ok = t.host == dom || t.host.ends_with(&format!(".{dom}"));
      if !host_ok {
        continue;
      }
      if spec.secure && !t.https {
        continue;
      }
      let path_ok = sp == "/"
        || t.path == sp
        || (sp.ends_with('/') && t.path.starts_with(sp))
        || (t.path.starts_with(sp) && t.path.as_bytes().get(sp.len()) == Some(&b'/'));
      if !path_ok {
        continue;
      }
      // 路径更长更具体；主机完全相等比后缀匹配更精确。
      let score = sp.len() * 4 + if t.host == dom { 2 } else { 1 };
      best_score = Some(best_score.map(|b: usize| b.max(score)).unwrap_or(score));
    }
    let Some(score) = best_score else {
      continue;
    };
    match chosen.get(name) {
      Some((prev, _)) if *prev > score => {}
      _ => {
        chosen.insert(name.to_string(), (score, value.to_string()));
      }
    }
  }
  chosen
    .into_iter()
    .map(|(n, (_, v))| format!("{n}={v}"))
    .collect::<Vec<_>>()
    .join("; ")
}

/// V1.1.14：从 Cookie 请求头里按名称（大小写不敏感）取值。
fn cookie_value_from_header(header: &str, name: &str) -> String {
  for (n, v) in parse_cookie_header_pairs(header) {
    if n.eq_ignore_ascii_case(name) && !v.is_empty() {
      return v;
    }
  }
  String::new()
}

/// V1.1.14：从响应头收集全部 Set-Cookie。
fn collect_set_cookies(headers: &reqwest::header::HeaderMap) -> Vec<String> {
  headers
    .get_all(reqwest::header::SET_COOKIE)
    .iter()
    .filter_map(|v| v.to_str().ok())
    .map(|s| s.to_string())
    .collect()
}

/// V1.1.14：读取某个响应头的第一个非空值（大小写不敏感）。
fn header_value(headers: &reqwest::header::HeaderMap, name: &str) -> String {
  headers
    .get(name)
    .and_then(|v| v.to_str().ok())
    .map(|s| s.trim().to_string())
    .unwrap_or_default()
}

/// V1.1.14：从响应头 / Set-Cookie 提取 canary，返回（canary 值, 来源："header" / "set-cookie"）。
fn canary_from_response_headers(headers: &reqwest::header::HeaderMap) -> (String, &'static str) {
  let from_h = header_value(headers, "x-owa-canary");
  if !from_h.is_empty() {
    return (from_h, "header");
  }
  for line in collect_set_cookies(headers) {
    if let Some((name, value, deleted)) = parse_set_cookie_line(&line) {
      if !deleted && name.eq_ignore_ascii_case("X-OWA-CANARY") && !value.is_empty() {
        return (value, "set-cookie");
      }
    }
  }
  (String::new(), "")
}

/// V1.1.14：从 HTML / JS / JSON 文本里尽力提取 canary（"canary":"..." / X-OWA-CANARY=... 形式）。
fn find_canary_in_text(body: &str) -> String {
  let lower = body.to_ascii_lowercase();
  for key in ["\"x-owa-canary\"", "\"canary\""] {
    let mut from = 0usize;
    while let Some(pos) = lower[from..].find(key) {
      let mut idx = from + pos + key.len();
      from = idx;
      let rest = &body[idx..];
      let trimmed = rest.trim_start();
      let Some(after_colon) = trimmed.strip_prefix(':') else {
        continue;
      };
      let t2 = after_colon.trim_start();
      let val = if let Some(q) = t2.chars().next().filter(|c| *c == '"' || *c == '\'') {
        t2[1..].split(q).next().unwrap_or("").trim().to_string()
      } else {
        t2
          .chars()
          .take_while(|c| !matches!(c, ',' | '}' | ';' | '&' | '"' | '\'' | ' ' | '\n' | '\r'))
          .collect::<String>()
      };
      if !val.is_empty() && val.len() <= 512 && !val.contains("canary") {
        return val;
      }
      idx += 1;
      from = idx;
      if from >= lower.len() {
        break;
      }
    }
  }
  // 查询串 / URL 形式：X-OWA-CANARY=...
  for key in ["x-owa-canary=", "canary="] {
    if let Some(pos) = lower.find(key) {
      let rest = &body[pos + key.len()..];
      let val: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .collect();
      if !val.is_empty() && val.len() <= 512 {
        return val;
      }
    }
  }
  String::new()
}

/// V1.1.14：跳转后的最终主机是否为 Microsoft 登录页（会话已失效）。
fn is_login_host(host: &str) -> bool {
  let h = host.trim().to_ascii_lowercase();
  const LOGIN_HOSTS: &[&str] = &[
    "login.live.com",
    "login.microsoftonline.com",
    "login.microsoft.com",
    "account.live.com",
    "signup.live.com",
    "login.microsoft.com",
  ];
  LOGIN_HOSTS.iter().any(|x| h == *x || h.ends_with(&format!(".{x}")))
}

/// V1.1.14：把最终 URL 归一到实际所在的 OWA 源（不认识的主机回退默认 outlook.live.com）。
fn owa_origin_from_url(u: &url::Url) -> String {
  let host = u.host_str().unwrap_or("").to_ascii_lowercase();
  const OWA_HOSTS: &[&str] = &[
    "outlook.live.com",
    "outlook.office.com",
    "outlook.office365.com",
    "outlook.cloud.microsoft",
  ];
  if OWA_HOSTS.contains(&host.as_str()) {
    format!("https://{host}")
  } else {
    OUTLOOK_WEB_ORIGIN.to_string()
  }
}

/// V1.1.14：深度查找 JSON 里第一个键为 canary（大小写不敏感）的字符串值。
fn find_canary_in_json(v: &serde_json::Value) -> String {
  match v {
    serde_json::Value::Object(map) => {
      for (k, val) in map.iter() {
        if k.eq_ignore_ascii_case("canary") || k.eq_ignore_ascii_case("x-owa-canary") {
          if let Some(s) = val.as_str() {
            if !s.trim().is_empty() {
              return s.trim().to_string();
            }
          }
        }
      }
      for (_, val) in map.iter() {
        let found = find_canary_in_json(val);
        if !found.is_empty() {
          return found;
        }
      }
      String::new()
    }
    serde_json::Value::Array(arr) => {
      for item in arr.iter() {
        let found = find_canary_in_json(item);
        if !found.is_empty() {
          return found;
        }
      }
      String::new()
    }
    _ => String::new(),
  }
}

/// V1.1.14：深度查找 JSON 里 AnchorMailbox / X-AnchorMailbox（如有才带上，无则不硬猜）。
fn find_anchor_in_json(v: &serde_json::Value) -> String {
  match v {
    serde_json::Value::Object(map) => {
      for (k, val) in map.iter() {
        if k.eq_ignore_ascii_case("anchormailbox") || k.eq_ignore_ascii_case("x-anchor-mailbox") {
          if let Some(s) = val.as_str() {
            if !s.trim().is_empty() {
              return s.trim().to_string();
            }
          }
        }
      }
      for (_, val) in map.iter() {
        let found = find_anchor_in_json(val);
        if !found.is_empty() {
          return found;
        }
      }
      String::new()
    }
    serde_json::Value::Array(arr) => {
      for item in arr.iter() {
        let found = find_anchor_in_json(item);
        if !found.is_empty() {
          return found;
        }
      }
      String::new()
    }
    _ => String::new(),
  }
}

/// V1.1.14：Outlook 网页会话（Cookie 来源 + 预热后拿到的 canary / 实际 OWA 源 / AnchorMailbox）。
/// `extra_set_cookies` 累积各阶段响应 Set-Cookie，有 `cookie_for(url)` 按目标 URL 实时重算 Cookie 头，
/// 这样 `/owa/0/service.svc` 与 `/mail/0/` 等不同路径的 Cookie 都能按各自路径匹配，且新 Set-Cookie 立即生效。
#[derive(Debug, Clone)]
struct OutlookSession {
  specs: Vec<crate::platform::ImportedCookieSpec>,
  extra_set_cookies: Vec<String>,
  cookie: String,
  canary: String,
  origin: String,
  anchor: String,
  /// V1.1.15：路线 1/2 拿到的 Authorization 头（MSAuth1.0 … / Bearer …）；为空表示只走路线 3 的 Cookie + canary。
  auth_header: String,
  auth_kind: String,
  auth_expires_at_ms: u64,
  client_id: String,
  realm: String,
  refresh_token: String,
  auth_personal: bool,
}

impl OutlookSession {
  fn cookie_for(&self, url: &str) -> String {
    let base = cookie_header_for_urls(&self.specs, &[url.to_string()]);
    merge_set_cookie_into_header(&base, &self.extra_set_cookies)
  }
  fn current_cookie(&self) -> String {
    self.cookie.clone()
  }
  fn apply_auth(&mut self, a: &OwaAuth) {
    self.auth_header = a.header.clone();
    self.auth_kind = match a.kind {
      OwaAuthKind::MsaTicket => "MSA_TICKET".to_string(),
      OwaAuthKind::Bearer => "BEARER".to_string(),
    };
    self.auth_expires_at_ms = a.expires_at_ms;
    self.client_id = a.client_id.clone();
    self.realm = a.realm.clone();
    self.refresh_token = a.refresh_token.clone();
    self.auth_personal = a.kind == OwaAuthKind::MsaTicket;
  }
}

/// 纯磁盘只读读取该邮箱独立指纹浏览器资料目录（account-mail-<id> 或 profiles/mail-<id>/fp-chromium）里
/// 已登录 Cookie，按实际要请求的接口 URL 生成 Cookie 请求头。
fn web_cookie_header(acc: &MailAccount) -> Result<String, String> {
  if acc.provider == PROVIDER_GMAIL {
    let key = browser_key_for(&acc.id);
    let profile = account_profile_dir(acc);
    return match crate::fp_browser::read_login_cookies_from_disk(&profile, &key, "mail", GMAIL_WEB_ENTRY) {
      Ok((header, _specs, _source)) if !header.trim().is_empty() => Ok(header),
      Ok(_) => Err(MAIL_ERR_NOT_LOGGED_IN.to_string()),
      Err(e) => {
        crate::observability::log_event(
          "WARN",
          "mail",
          &format!("读取邮箱网页 Cookie 失败（{}）：{}", acc.id, e),
        );
        Err(MAIL_ERR_NOT_LOGGED_IN.to_string())
      }
    };
  }
  let (_specs, header, _source) = outlook_web_cookie_context(acc)?;
  Ok(header)
}

/// V1.1.14：Outlook 专用 —— 读取磁盘 Cookie 列表，并按多个 OWA 入口 URL（/owa/0、/mail/0、/、outlook.live.com 与 outlook.office.com）
/// 合并去重生成初始 Cookie 头；日志只记数量与名称列表（绝不记录 Cookie / 令牌值）。
fn outlook_web_cookie_context(
  acc: &MailAccount,
) -> Result<(Vec<crate::platform::ImportedCookieSpec>, String, String), String> {
  let key = browser_key_for(&acc.id);
  let profile = account_profile_dir(acc);
  match crate::fp_browser::read_login_cookie_specs_from_disk(&profile, &key, "mail") {
    Ok((specs, source)) => {
      let urls = outlook_urls_all();
      let header = cookie_header_for_urls(&specs, &urls);
      let names = cookie_names_of(&header);
      crate::observability::log_event(
        "INFO",
        "mail",
        &format!(
          "Outlook 网页 Cookie 读取成功（{}）：来源={} · 数量={} · 名称=[{}]",
          acc.id,
          source,
          names.len(),
          names.join(",")
        ),
      );
      if header.trim().is_empty() {
        Err(MAIL_ERR_NOT_LOGGED_IN.to_string())
      } else {
        Ok((specs, header, source))
      }
    }
    Err(e) => {
      crate::observability::log_event(
        "WARN",
        "mail",
        &format!("读取邮箱网页 Cookie 失败（{}）：{}", acc.id, e),
      );
      Err(MAIL_ERR_NOT_LOGGED_IN.to_string())
    }
  }
}

/// 带 Moltskin 159 Chrome 指纹请求头 + 该邮箱 Cookie 的 reqwest 请求构造器（走该邮箱自己的独立代理）。
fn web_request(
  client: &reqwest::Client,
  method: reqwest::Method,
  url: &str,
  cookie: &str,
) -> reqwest::RequestBuilder {
  let mut req = client.request(method, url);
  let headers = crate::fp_browser::protocol_chrome_headers();
  for (name, value) in headers.iter() {
    req = req.header(name.clone(), value.clone());
  }
  req.header("Cookie", cookie)
}

fn fnv32_u32(s: &str) -> u32 {
  let mut h: u32 = 2166136261;
  for b in s.as_bytes() {
    h ^= *b as u32;
    h = h.wrapping_mul(16777619);
  }
  h
}

fn parse_date_ms(text: &str) -> Option<u64> {
  let t = text.trim();
  if t.is_empty() {
    return None;
  }
  if let Ok(d) = chrono::DateTime::parse_from_rfc3339(t) {
    return Some(d.timestamp_millis().max(0) as u64);
  }
  for fmt in ["%Y-%m-%dT%H:%M:%SZ", "%Y-%m-%dT%H:%M:%S%.fZ"] {
    if let Ok(d) = chrono::NaiveDateTime::parse_from_str(t, fmt) {
      return Some(d.and_utc().timestamp_millis().max(0) as u64);
    }
  }
  None
}

fn json_text(v: Option<&serde_json::Value>) -> String {
  match v {
    Some(serde_json::Value::String(s)) => s.clone(),
    Some(serde_json::Value::Number(n)) => n.to_string(),
    Some(other) if !other.is_null() => other.to_string(),
    _ => String::new(),
  }
}

fn json_path_text(v: &serde_json::Value, path: &[&str]) -> String {
  let mut cur = v;
  for key in path {
    match cur.get(*key) {
      Some(next) => cur = next,
      None => return String::new(),
    }
  }
  json_text(Some(cur))
}

// ---------------------------------------------------------------------------
// V1.1.15：Outlook 协议模式「三路兜底」鉴权
//   路线 1：读盘 MSAL 缓存（指纹资料目录 Local Storage/leveldb）→ 个人 MSAuth1.0 / 企业 Bearer；必要时 refresh_token 续期
//   路线 2：磁盘 Cookie 手动逐跳走 login.live.com / login.microsoftonline.com 授权码 + PKCE 静默换证
//   路线 3：保留企业/老 OWA 的 Cookie + X-OWA-CANARY 链路
// 日志只打来源 / 数量 / 状态码 / 主机 / 到期时间戳，绝不打印 token、cookie 值、canary 值。
// ---------------------------------------------------------------------------

/// OWA 第一方 SPA 客户端 ID（MC711020：Outlook for web 新 appID；个人/企业 OWA 共用）。
const OWA_CLIENT_ID: &str = "9199bf20-a13f-4107-85dc-02114787ef48";
/// 个人账号 OWA 缓存里的 MSA ticket scope。
const OWA_PERSONAL_SCOPE: &str = "service::outlook.office.com::mbi_ssl";
const OWA_WORK_SCOPE: &str = "https://outlook.office.com/.default";
const MSAL_ENCRYPTION_COOKIE: &str = "msal.cache.encryption";

/// V1.1.15：Outlook 鉴权 / 续期的进程内全局串行锁。
/// 预留给未来多 Outlook 账号自动续期：保证同一时刻只会有 1 个账号在走授权 / 开浏览器流程。
static OUTLOOK_AUTH_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Clone, Debug, PartialEq, Eq)]
enum OwaAuthKind {
  MsaTicket,
  Bearer,
}

#[derive(Clone, Debug)]
struct OwaAuth {
  /// 直接作为 `Authorization` 请求头的值（MSAuth1.0 … 或 Bearer …）。
  header: String,
  kind: OwaAuthKind,
  expires_at_ms: u64,
  refresh_token: String,
  client_id: String,
  realm: String,
  /// 仅用于脱敏日志。
  source: String,
}

#[derive(Clone, Debug, Default)]
struct MsalEntry {
  credential_type: String,
  secret: String,
  target: String,
  client_id: String,
  realm: String,
  username: String,
  expires_ms: u64,
}

#[derive(Debug, Default)]
struct MsalScan {
  log: String,
  access: Vec<MsalEntry>,
  refresh: Vec<MsalEntry>,
}

/// 个人微软账号常见邮箱域名（决定默认 OWA 源 / OAuth 入口）。
fn is_consumer_ms_email(email: &str) -> bool {
  let e = email.trim().to_ascii_lowercase();
  let dom = e.rsplit('@').next().unwrap_or("");
  matches!(
    dom,
    "outlook.com" | "hotmail.com" | "live.com" | "msn.com" | "hotmail.co.uk" | "hotmail.fr" | "outlook.fr" | "outlook.de" | "outlook.jp" | "outlook.kr"
  ) || dom.starts_with("outlook.")
    || dom.starts_with("hotmail.")
    || dom.starts_with("live.")
}

fn percent_decode_str(s: &str) -> String {
  let b = s.as_bytes();
  let mut out: Vec<u8> = Vec::with_capacity(b.len());
  let mut i = 0usize;
  while i < b.len() {
    if b[i] == b'%' && i + 2 < b.len() {
      if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
        out.push(v);
        i += 3;
        continue;
      }
    }
    out.push(b[i]);
    i += 1;
  }
  String::from_utf8_lossy(&out).into_owned()
}

fn b64url_decode(s: &str) -> Option<Vec<u8>> {
  use base64::Engine as _;
  let t: String = s.chars().filter(|c| !c.is_whitespace()).collect();
  let t = t.trim_end_matches('=');
  base64::engine::general_purpose::URL_SAFE_NO_PAD
    .decode(t.as_bytes())
    .ok()
    .or_else(|| base64::engine::general_purpose::STANDARD_NO_PAD.decode(t.as_bytes()).ok())
    .or_else(|| base64::engine::general_purpose::URL_SAFE.decode(t.as_bytes()).ok())
    .or_else(|| base64::engine::general_purpose::STANDARD.decode(t.as_bytes()).ok())
}

/// HKDF-SHA256（RFC 5869）—— 用已有 hmac + sha2 手写，避免新增 crate 依赖。
fn hkdf_sha256(ikm: &[u8], salt: &[u8], info: &[u8]) -> Option<[u8; 32]> {
  use hmac::{Hmac, Mac};
  use sha2::Sha256;
  let zero_salt = [0u8; 32];
  let salt_bytes: &[u8] = if salt.is_empty() { &zero_salt } else { salt };
  let mut mac = Hmac::<Sha256>::new_from_slice(salt_bytes).ok()?;
  mac.update(ikm);
  let prk = mac.finalize().into_bytes();
  let mut okm = [0u8; 32];
  let mut prev: Vec<u8> = Vec::new();
  let mut pos = 0usize;
  let mut counter: u8 = 1;
  while pos < 32 {
    let mut m = Hmac::<Sha256>::new_from_slice(&prk).ok()?;
    m.update(&prev);
    m.update(info);
    m.update(&[counter]);
    let t = m.finalize().into_bytes();
    for b in t.iter() {
      if pos < 32 {
        okm[pos] = *b;
        pos += 1;
      }
    }
    prev = t.to_vec();
    counter = counter.wrapping_add(1);
  }
  Some(okm)
}

/// 解 MSAL Browser v4 的 localStorage 密文：{id, nonce, data} → AES-256-GCM(HKDF-SHA256(rawKey, salt=nonce, info=clientId))，IV=12 字节全 0。
fn decrypt_msal_v4(obj: &serde_json::Value, key_b64: &str, key_id: &str, context: &str) -> Option<serde_json::Value> {
  use aes_gcm::aead::{Aead, KeyInit};
  let id = obj.get("id").and_then(|v| v.as_str()).unwrap_or("");
  if !key_id.is_empty() && !id.is_empty() && id != key_id {
    return None;
  }
  let nonce_b64 = obj.get("nonce").and_then(|v| v.as_str())?;
  let data_b64 = obj.get("data").and_then(|v| v.as_str())?;
  let raw_key = b64url_decode(key_b64)?;
  let nonce = b64url_decode(nonce_b64)?;
  let data = b64url_decode(data_b64)?;
  let derived = hkdf_sha256(&raw_key, &nonce, context.as_bytes())?;
  let cipher = aes_gcm::Aes256Gcm::new_from_slice(&derived).ok()?;
  let iv = [0u8; 12];
  let plain = cipher.decrypt(aes_gcm::Nonce::from_slice(&iv), data.as_slice()).ok()?;
  serde_json::from_slice::<serde_json::Value>(&plain).ok()
}

fn jwt_exp_ms(token: &str) -> u64 {
  let mut parts = token.split('.');
  let _h = parts.next();
  let Some(payload) = parts.next() else { return 0 };
  let Some(bytes) = b64url_decode(payload) else { return 0 };
  let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes) else { return 0 };
  v.get("exp").and_then(|x| x.as_u64()).map(|s| s.saturating_mul(1000)).unwrap_or(0)
}

/// 从一段字节文本里找出「包含 needle 的最近 JSON 对象」：从 needle 处向前找 `{`（最多试 6 个候选）→ 花括号配对 → serde_json 解析。
fn json_objects_near(text: &str, needle: &str, out: &mut Vec<serde_json::Value>, max_hits: usize) {
  let b = text.as_bytes();
  let mut from = 0usize;
  let mut hits = 0usize;
  while let Some(pos) = text[from..].find(needle) {
    let at = from + pos;
    from = at + needle.len();
    hits += 1;
    if hits > max_hits {
      break;
    }
    // 向前找 '{' 候选（最近的先试，最多 6 个）
    let lo = at.saturating_sub(6000);
    let mut search_end = at;
    let mut tried = 0usize;
    while tried < 6 {
      let Some(rel) = text[lo..search_end].rfind('{') else { break };
      let s0 = lo + rel;
      tried += 1;
      if let Some(end) = match_json_object_end(text, s0) {
        if end > at {
          if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text[s0..=end]) {
            if v.is_object() {
              out.push(v);
              break;
            }
          }
        }
      }
      if s0 == 0 {
        break;
      }
      search_end = s0;
    }
    let _ = b;
  }
}

fn match_json_object_end(text: &str, start: usize) -> Option<usize> {
  let b = text.as_bytes();
  if b.get(start) != Some(&b'{') {
    return None;
  }
  let mut depth: i32 = 0;
  let mut in_str = false;
  let mut esc = false;
  let mut i = start;
  while i < b.len() {
    let c = b[i];
    if in_str {
      if esc {
        esc = false;
      } else if c == b'\\' {
        esc = true;
      } else if c == b'"' {
        in_str = false;
      }
    } else {
      match c {
        b'"' => in_str = true,
        b'{' => depth += 1,
        b'}' => {
          depth -= 1;
          if depth == 0 {
            return Some(i);
          }
        }
        _ => {}
      }
    }
    i += 1;
  }
  None
}

fn msal_entry_from_value(v: &serde_json::Value) -> Option<MsalEntry> {
  let ct = v.get("credentialType").and_then(|x| x.as_str()).unwrap_or("").to_string();
  let secret = v.get("secret").and_then(|x| x.as_str()).unwrap_or("").to_string();
  if ct.is_empty() || secret.is_empty() {
    return None;
  }
  let mut expires_ms: u64 = 0;
  match v.get("expiresOn") {
    Some(serde_json::Value::String(s)) => {
      if let Ok(secs) = s.trim().parse::<u64>() {
        expires_ms = secs.saturating_mul(1000);
      }
    }
    Some(serde_json::Value::Number(n)) => {
      if let Some(secs) = n.as_u64() {
        expires_ms = secs.saturating_mul(1000);
      }
    }
    _ => {}
  }
  if expires_ms == 0 {
    expires_ms = jwt_exp_ms(&secret);
  }
  Some(MsalEntry {
    credential_type: ct,
    secret,
    target: v.get("target").and_then(|x| x.as_str()).unwrap_or("").to_string(),
    client_id: v.get("clientId").and_then(|x| x.as_str()).unwrap_or("").to_string(),
    realm: v.get("realm").and_then(|x| x.as_str()).unwrap_or("").to_string(),
    username: v.get("username").and_then(|x| x.as_str()).unwrap_or("").to_string(),
    expires_ms,
  })
}

fn latin1_string(bytes: &[u8]) -> String {
  bytes.iter().map(|b| *b as char).collect()
}

fn utf16le_string(bytes: &[u8]) -> String {
  let mut units: Vec<u16> = Vec::with_capacity(bytes.len() / 2);
  let mut i = 0usize;
  while i + 1 < bytes.len() {
    units.push(u16::from_le_bytes([bytes[i], bytes[i + 1]]));
    i += 2;
  }
  String::from_utf16_lossy(&units)
}

fn cookie_specs_value(specs: &[crate::platform::ImportedCookieSpec], name: &str) -> String {
  let mut best = String::new();
  for s in specs {
    if s.name.eq_ignore_ascii_case(name) && !s.value.trim().is_empty() {
      best = s.value.trim().to_string();
    }
  }
  best
}

/// V1.1.15：只读扫描该邮箱指纹资料目录里的 MSAL localStorage / sessionStorage（LevelDB）。
/// 个人账号的 OWA token 缓存是明文 JSON；企业账号常是 MSAL v4 密文 {id,nonce,data}，
/// 用磁盘里的 `msal.cache.encryption` cookie（JSON {key,id}）按 HKDF-SHA256 + AES-256-GCM 解密。
fn msal_scan_profile(acc: &MailAccount, specs: &[crate::platform::ImportedCookieSpec]) -> MsalScan {
  let profile = account_profile_dir(acc);
  let key = browser_key_for(&acc.id);
  let ext = crate::fp_browser::auth_window_profile_dir(&key);
  let mut dirs: Vec<PathBuf> = vec![
    profile.join("fp-chromium").join("Default").join("Local Storage").join("leveldb"),
    profile.join("fp-chromium").join("Default").join("Session Storage"),
    profile.join("fp-chromium").join("Local Storage").join("leveldb"),
    ext.join("Default").join("Local Storage").join("leveldb"),
    ext.join("Default").join("Session Storage"),
  ];
  dirs.dedup();
  let mut dir_flags: Vec<String> = Vec::new();
  let mut files: usize = 0;
  let mut bytes_total: u64 = 0;
  let mut texts: Vec<String> = Vec::new();
  for d in &dirs {
    let exists = d.is_dir();
    dir_flags.push(format!("{}={}", d.file_name().map(|x| x.to_string_lossy().to_string()).unwrap_or_default(), if exists { "是" } else { "否" }));
    if !exists {
      continue;
    }
    if let Ok(rd) = std::fs::read_dir(d) {
      for ent in rd.flatten() {
        let p = ent.path();
        if !p.is_file() {
          continue;
        }
        let name = p.file_name().map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
        let lower = name.to_ascii_lowercase();
        if !(lower.ends_with(".ldb") || lower.ends_with(".log") || lower.ends_with(".sst")) {
          continue;
        }
        let Ok(meta) = std::fs::metadata(&p) else { continue };
        if meta.len() > 32 * 1024 * 1024 || bytes_total + meta.len() > 96 * 1024 * 1024 {
          continue;
        }
        let Ok(raw) = std::fs::read(&p) else { continue };
        files += 1;
        bytes_total += raw.len() as u64;
        texts.push(latin1_string(&raw));
        if raw.iter().any(|b| *b == 0) {
          texts.push(utf16le_string(&raw));
        }
      }
    }
  }

  // msal.cache.encryption cookie（可能是 URL 编码的 JSON {key,id}）
  let enc_raw = cookie_specs_value(specs, MSAL_ENCRYPTION_COOKIE);
  let mut enc_key_b64 = String::new();
  let mut enc_key_id = String::new();
  if !enc_raw.is_empty() {
    let decoded = percent_decode_str(&enc_raw);
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&decoded) {
      enc_key_b64 = v.get("key").and_then(|x| x.as_str()).unwrap_or("").to_string();
      enc_key_id = v.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
    }
  }

  let mut access: Vec<MsalEntry> = Vec::new();
  let mut refresh: Vec<MsalEntry> = Vec::new();
  let mut msal_keys_seen: usize = 0;
  let mut encrypted_seen: usize = 0;
  let mut decrypted_ok: usize = 0;
  let mut decrypt_fail: usize = 0;

  let push_entry = |e: MsalEntry, access: &mut Vec<MsalEntry>, refresh: &mut Vec<MsalEntry>| {
    let mut e = e;
    if e.client_id.is_empty() {
      e.client_id = OWA_CLIENT_ID.to_string();
    }
    match e.credential_type.as_str() {
      "AccessToken" => access.push(e),
      "RefreshToken" => refresh.push(e),
      _ => {}
    }
  };

  for text in &texts {
    // 1) 明文条目：值 JSON 里带 "credentialType"
    msal_keys_seen += text.matches("\"credentialType\"").count();
    let mut plain_objs: Vec<serde_json::Value> = Vec::new();
    json_objects_near(text, "\"credentialType\"", &mut plain_objs, 64);
    for v in plain_objs {
      if let Some(e) = msal_entry_from_value(&v) {
        push_entry(e, &mut access, &mut refresh);
      }
    }
    // 2) 密文条目：{id, nonce, data}（MSAL v4 加密的 localStorage 值）
    let enc_count = text.matches("\"nonce\"").count();
    if enc_count > 0 {
      // 每个密文对象尝试定位其所属 msal 键（value 附近的键串里是否含 OWA client id）
      let mut enc_objs: Vec<serde_json::Value> = Vec::new();
      // 只在文本里出现 msal. 键时才尝试（避免把无关 JSON 当作密文）
      if text.contains("msal.") {
        json_objects_near(text, "\"nonce\"", &mut enc_objs, 32);
        for obj in enc_objs {
          if obj.get("data").and_then(|x| x.as_str()).is_none() || obj.get("id").and_then(|x| x.as_str()).is_none() {
            continue;
          }
          encrypted_seen += 1;
          if enc_key_b64.is_empty() {
            decrypt_fail += 1;
            continue;
          }
          let mut done = false;
          for ctx in [OWA_CLIENT_ID, ""] {
            if let Some(plain) = decrypt_msal_v4(&obj, &enc_key_b64, &enc_key_id, ctx) {
              decrypted_ok += 1;
              if let Some(e) = msal_entry_from_value(&plain) {
                push_entry(e, &mut access, &mut refresh);
              }
              done = true;
              break;
            }
          }
          if !done {
            decrypt_fail += 1;
          }
        }
      }
    }
  }
  let log = format!(
    "目录存在=[{}] 文件={}({}B) msal条目≈{} 加密={} 解密成功={}/{} AccessToken={} RefreshToken={}",
    dir_flags.join(","),
    files,
    bytes_total,
    msal_keys_seen,
    encrypted_seen,
    decrypted_ok,
    encrypted_seen,
    access.len(),
    refresh.len()
  );
  let _ = decrypt_fail;
  MsalScan { log, access, refresh }
}

enum MsalPick {
  Ready(OwaAuth),
  NeedRefresh { refresh_token: String, client_id: String, realm: String, personal: bool },
  None,
}

fn owa_auth_from_token(secret: &str, kind: OwaAuthKind, expires_at_ms: u64, refresh_token: &str, client_id: &str, realm: &str, source: &str) -> OwaAuth {
  let header = match kind {
    OwaAuthKind::MsaTicket => format!("MSAuth1.0 usertoken=\"{secret}\", type=\"MSACT\""),
    OwaAuthKind::Bearer => format!("Bearer {secret}"),
  };
  OwaAuth {
    header,
    kind,
    expires_at_ms,
    refresh_token: refresh_token.to_string(),
    client_id: client_id.to_string(),
    realm: realm.to_string(),
    source: source.to_string(),
  }
}

fn pick_msal_auth(acc: &MailAccount, scan: &MsalScan) -> MsalPick {
  let now = now_ms();
  let email_l = acc.email.trim().to_ascii_lowercase();
  let mut valid: Vec<&MsalEntry> = scan
    .access
    .iter()
    .filter(|e| {
      e.secret.len() > 16
        && (e.client_id.eq_ignore_ascii_case(OWA_CLIENT_ID) || e.client_id.is_empty())
        && e.expires_ms > now.saturating_add(60_000)
        && (e.target.is_empty()
          || e.target.to_ascii_lowercase().contains("outlook")
          || e.target.to_ascii_lowercase().contains("mbi_ssl"))
    })
    .collect();
  // 优先与邮箱地址匹配的条目（多账号共用同一浏览器资料目录时防串号）
  if !email_l.is_empty() && valid.iter().any(|e| e.username.eq_ignore_ascii_case(&email_l)) {
    valid.retain(|e| e.username.eq_ignore_ascii_case(&email_l));
  }
  // 个人 MSA ticket 优先（outlook.live.com 当前只认 MSAuth1.0）
  valid.sort_by(|a, b| {
    let pa = a.target.to_ascii_lowercase().contains("mbi_ssl");
    let pb = b.target.to_ascii_lowercase().contains("mbi_ssl");
    pb.cmp(&pa).then_with(|| b.expires_ms.cmp(&a.expires_ms))
  });
  if let Some(e) = valid.first() {
    let personal = e.target.to_ascii_lowercase().contains("mbi_ssl") || is_consumer_ms_email(&acc.email);
    let kind = if e.target.to_ascii_lowercase().contains("mbi_ssl") { OwaAuthKind::MsaTicket } else { OwaAuthKind::Bearer };
    let _ = personal;
    let rt = scan
      .refresh
      .iter()
      .find(|r| r.client_id.eq_ignore_ascii_case(OWA_CLIENT_ID) && !r.secret.is_empty())
      .map(|r| r.secret.clone())
      .unwrap_or_default();
    return MsalPick::Ready(owa_auth_from_token(
      &e.secret,
      kind,
      e.expires_ms,
      &rt,
      OWA_CLIENT_ID,
      &e.realm,
      "msal_cache",
    ));
  }
  // 没有未过期的 AccessToken：看有没有 RefreshToken 可以续期
  let any_target = scan.access.iter().map(|e| e.target.clone()).collect::<Vec<_>>().join(" ");
  let personal = any_target.to_ascii_lowercase().contains("mbi_ssl") || is_consumer_ms_email(&acc.email);
  if let Some(r) = scan
    .refresh
    .iter()
    .find(|r| (r.client_id.eq_ignore_ascii_case(OWA_CLIENT_ID) || r.client_id.is_empty()) && !r.secret.is_empty())
  {
    return MsalPick::NeedRefresh {
      refresh_token: r.secret.clone(),
      client_id: OWA_CLIENT_ID.to_string(),
      realm: r.realm.clone(),
      personal,
    };
  }
  MsalPick::None
}

/// 用 refresh_token 在标准 OAuth2 token 端点续期（必须带 Origin，否则 SPA 客户端会 AADSTS9002327）。
async fn refresh_owa_token(
  acc: &MailAccount,
  refresh_token: &str,
  client_id: &str,
  realm: &str,
  personal: bool,
) -> Result<OwaAuth, String> {
  let tenant = {
    let r = realm.trim();
    if !r.is_empty() && r != "common" && r != "organizations" && r != "consumers" {
      r.to_string()
    } else if personal {
      "consumers".to_string()
    } else {
      "common".to_string()
    }
  };
  let url = format!("https://login.microsoftonline.com/{tenant}/oauth2/v2.0/token");
  let scope = if personal {
    format!("{OWA_PERSONAL_SCOPE} openid profile offline_access")
  } else {
    OWA_WORK_SCOPE.to_string()
  };
  let body = form_encode(&[
    ("client_id", client_id.to_string()),
    ("grant_type", "refresh_token".to_string()),
    ("refresh_token", refresh_token.to_string()),
    ("scope", scope.clone()),
  ]);
  let client = http_client(acc, 30)?;
  let mut req = client
    .post(&url)
    .header("Content-Type", "application/x-www-form-urlencoded")
    .header("Accept", "application/json")
    .header("Origin", if personal { "https://outlook.live.com" } else { "https://outlook.office.com" })
    .header("Referer", if personal { "https://outlook.live.com/mail/" } else { "https://outlook.office.com/mail/" })
    .body(body);
  for (name, value) in crate::fp_browser::protocol_chrome_headers().iter() {
    req = req.header(name.clone(), value.clone());
  }
  let resp = req.send().await.map_err(|e| format!("refresh 请求失败：{e}"))?;
  let status = resp.status().as_u16();
  let text = resp.text().await.unwrap_or_default();
  let json: serde_json::Value = serde_json::from_str(&text).unwrap_or(serde_json::Value::Null);
  if !(200..300).contains(&status) {
    let err = json.get("error").and_then(|x| x.as_str()).unwrap_or("");
    return Err(format!("refresh HTTP {status} {err}"));
  }
  let access = json.get("access_token").and_then(|x| x.as_str()).unwrap_or("").to_string();
  if access.is_empty() {
    return Err(format!("refresh HTTP {status} 响应缺少 access_token"));
  }
  let expires_in = json.get("expires_in").and_then(|x| x.as_u64()).unwrap_or(3600);
  let new_rt = json
    .get("refresh_token")
    .and_then(|x| x.as_str())
    .map(|s| s.to_string())
    .filter(|s| !s.is_empty())
    .unwrap_or_else(|| refresh_token.to_string());
  let got_scope = json.get("scope").and_then(|x| x.as_str()).unwrap_or("");
  let ticket = personal || scope.to_ascii_lowercase().contains("mbi_ssl") || got_scope.to_ascii_lowercase().contains("mbi_ssl");
  let kind = if ticket { OwaAuthKind::MsaTicket } else { OwaAuthKind::Bearer };
  let exp = now_ms().saturating_add(expires_in.saturating_mul(1000));
  Ok(owa_auth_from_token(&access, kind, exp, &new_rt, client_id, &tenant, "msal_refresh"))
}

/// 手动重定向（不自动跟随）的 HTTP 客户端：路线 2 / 路线 3 逐跳吸收 Set-Cookie 必需。
fn http_client_no_redirect(acc: &MailAccount, timeout_s: u64) -> Result<reqwest::Client, String> {
  let mut builder = crate::platform::new_reqwest_client_builder()
    .connect_timeout(Duration::from_secs(12))
    .timeout(Duration::from_secs(timeout_s))
    .redirect(reqwest::redirect::Policy::none());
  // 复刻 http_client 的代理注入
  let mut proxy_builder = crate::platform::new_reqwest_client_builder()
    .connect_timeout(Duration::from_secs(12))
    .timeout(Duration::from_secs(timeout_s))
    .redirect(reqwest::redirect::Policy::none());
  if let Some(p) = resolve_effective_proxy_opt(acc)? {
    let effective = crate::proxy_bridge::resolve_local_http_proxy(&p)?;
    let proxy = reqwest::Proxy::all(effective.as_str()).map_err(|e| format!("构造代理客户端失败: {e}"))?;
    proxy_builder = proxy_builder.proxy(proxy);
  }
  let _ = &mut builder;
  proxy_builder.build().map_err(|e| format!("初始化 HTTP 客户端失败: {e}"))
}

fn html_unescape_min(s: &str) -> String {
  s.replace("&amp;", "&")
    .replace("&quot;", "\"")
    .replace("&#39;", "'")
    .replace("&apos;", "'")
    .replace("&lt;", "<")
    .replace("&gt;", ">")
}

/// 在 HTML 标签文本里找指定属性值（`name="x"` / `name='x'`）。
fn attr_value(tag: &str, attr: &str) -> Option<String> {
  let lower = tag.to_ascii_lowercase();
  let pats = [format!("{}=\"", attr.to_ascii_lowercase()), format!("{}='", attr.to_ascii_lowercase())];
  for (i, p) in pats.iter().enumerate() {
    if let Some(pos) = lower.find(p.as_str()) {
      let start = pos + p.len();
      let quote = if i == 0 { '"' } else { '\'' };
      let rest = &tag[start..];
      let end = rest.find(quote)?;
      return Some(html_unescape_min(&rest[..end]));
    }
  }
  None
}

/// 找 name="fmHF" 的自动提交表单：返回 (绝对 action, 隐藏字段列表)。
fn extract_named_form(html: &str, form_name: &str, base_url: &str) -> Option<(String, Vec<(String, String)>)> {
  let lower = html.to_ascii_lowercase();
  let pat = format!("name=\"{}\"", form_name.to_ascii_lowercase());
  let pat2 = format!("name='{}'", form_name.to_ascii_lowercase());
  let pos = lower.find(&pat).or_else(|| lower.find(&pat2))?;
  // 找到该 <form ...> 标签
  let tag_start = html[..pos].rfind("<form")?;
  let tag_end = tag_start + html[tag_start..].find('>')? + 1;
  let form_tag = &html[tag_start..tag_end];
  let action_raw = attr_value(form_tag, "action")?;
  let action = url::Url::parse(base_url).ok().and_then(|b| b.join(&action_raw).ok()).map(|u| u.to_string()).unwrap_or(action_raw);
  let body_end = html[tag_end..].find("</form").map(|x| tag_end + x).unwrap_or(html.len());
  let body = &html[tag_end..body_end];
  let mut fields: Vec<(String, String)> = Vec::new();
  let mut rest = body;
  while let Some(i) = rest.find("<input") {
    let after = &rest[i..];
    let Some(j) = after.find('>') else { break };
    let tag = &after[..=j];
    if let Some(n) = attr_value(tag, "name") {
      let v = attr_value(tag, "value").unwrap_or_default();
      fields.push((n, v));
    }
    rest = &after[j + 1..];
  }
  if fields.is_empty() {
    return None;
  }
  Some((action, fields))
}

/// 找登录页的 PPFT / urlPost「Continue」表单（有 PPFT 且页面没有密码框时）。
fn extract_ppft_form(html: &str, base_url: &str) -> Option<(String, Vec<(String, String)>)> {
  let lower = html.to_ascii_lowercase();
  let ppft = {
    let mut v: Option<String> = None;
    let mut rest = html;
    while let Some(i) = rest.find("<input") {
      let after = &rest[i..];
      let Some(j) = after.find('>') else { break };
      let tag = &after[..=j];
      if let Some(n) = attr_value(tag, "name") {
        if n.eq_ignore_ascii_case("PPFT") {
          v = attr_value(tag, "value");
          break;
        }
      }
      rest = &after[j + 1..];
    }
    v
  }?;
  // urlPost 可能出现在 JSON 字符串或隐藏 input
  let mut url_post = String::new();
  if let Some(pos) = lower.find("\"urlpost\"") {
    let after = &html[pos + "\"urlpost\"".len()..];
    if let Some(cpos) = after.find(':') {
      let t = after[cpos + 1..].trim_start();
      if let Some(stripped) = t.strip_prefix('"') {
        if let Some(end) = stripped.find('"') {
          url_post = html_unescape_min(&stripped[..end]);
        }
      }
    }
  }
  if url_post.is_empty() {
    let mut rest = html;
    while let Some(i) = rest.find("<input") {
      let after = &rest[i..];
      let Some(j) = after.find('>') else { break };
      let tag = &after[..=j];
      if let Some(n) = attr_value(tag, "name") {
        if n.eq_ignore_ascii_case("urlPost") {
          url_post = attr_value(tag, "value").unwrap_or_default();
          break;
        }
      }
      rest = &after[j + 1..];
    }
  }
  if url_post.is_empty() {
    return None;
  }
  let action = url::Url::parse(base_url).ok().and_then(|b| b.join(&url_post).ok()).map(|u| u.to_string()).unwrap_or(url_post);
  let fields = vec![
    ("PPFT".to_string(), ppft),
    ("LoginOptions".to_string(), "1".to_string()),
    ("type".to_string(), "28".to_string()),
  ];
  Some((action, fields))
}

fn extract_oauth_param(rest: &str, key: &str) -> Option<String> {
  let r = rest.trim_start_matches('#').trim_start_matches('?');
  for kv in r.split('&') {
    if let Some((k, v)) = kv.split_once('=') {
      if k == key {
        return Some(percent_decode_str(v));
      }
    }
  }
  None
}

/// 路线 2：用磁盘 Cookie 手动逐跳走 OAuth2 授权码 + PKCE（无浏览器）。
/// 成功返回 OwaAuth（个人 MSA ticket → MSAuth1.0；企业 → Bearer）。失败返回脱敏原因（只含主机/路径/错误码）。
async fn oauth_silent_exchange(acc: &MailAccount, specs: &[crate::platform::ImportedCookieSpec]) -> Result<OwaAuth, String> {
  use rand::RngCore;
  use sha2::{Digest, Sha256};
  let personal = acc.email.trim().is_empty() || is_consumer_ms_email(&acc.email);
  let mut vb = [0u8; 48];
  rand::thread_rng().fill_bytes(&mut vb);
  let verifier = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(vb);
  let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
  let mut sb = [0u8; 16];
  rand::thread_rng().fill_bytes(&mut sb);
  let state = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sb);
  let mut nb = [0u8; 16];
  rand::thread_rng().fill_bytes(&mut nb);
  let nonce = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(nb);
  let redirect_uri = if personal { "https://outlook.live.com/mail/" } else { "https://outlook.cloud.microsoft/mail/" };
  let scope = if personal {
    format!("{OWA_PERSONAL_SCOPE} openid profile offline_access")
  } else {
    format!("{OWA_WORK_SCOPE} openid profile offline_access")
  };
  let mut url = if personal {
    let q = form_encode(&[
      ("client_id", OWA_CLIENT_ID.to_string()),
      ("scope", scope.clone()),
      ("redirect_uri", redirect_uri.to_string()),
      ("response_type", "code".to_string()),
      ("response_mode", "fragment".to_string()),
      ("code_challenge", challenge.clone()),
      ("code_challenge_method", "S256".to_string()),
      ("client_info", "1".to_string()),
      ("tenant", "common".to_string()),
      ("state", state.clone()),
      ("nonce", nonce.clone()),
      ("x-client-SKU", "msal.js.browser".to_string()),
      ("x-client-Ver", "4.28.2".to_string()),
      ("ui_locales", "zh-CN".to_string()),
    ]);
    format!("https://login.live.com/oauth20_authorize.srf?{q}")
  } else {
    let q = form_encode(&[
      ("client_id", OWA_CLIENT_ID.to_string()),
      ("scope", scope.clone()),
      ("redirect_uri", redirect_uri.to_string()),
      ("response_type", "code".to_string()),
      ("response_mode", "fragment".to_string()),
      ("code_challenge", challenge.clone()),
      ("code_challenge_method", "S256".to_string()),
      ("client_info", "1".to_string()),
      ("tenant", "common".to_string()),
      ("state", state.clone()),
      ("nonce", nonce.clone()),
      ("x-client-SKU", "msal.js.browser".to_string()),
      ("x-client-Ver", "4.28.2".to_string()),
    ]);
    format!("https://login.microsoftonline.com/common/oauth2/v2.0/authorize?{q}")
  };
  let client = http_client_no_redirect(acc, 30)?;
  let mut extra_set: Vec<String> = Vec::new();
  let mut pending_post: Option<(String, Vec<(String, String)>)> = None;
  let mut code: Option<String> = None;
  for _hop in 0..14 {
    let cookie = merge_set_cookie_into_header(&cookie_header_for_urls(specs, &[url.clone()]), &extra_set);
    let (method, target_url, form_fields) = match pending_post.take() {
      Some((action, fields)) => (reqwest::Method::POST, action, Some(fields)),
      None => (reqwest::Method::GET, url.clone(), None),
    };
    let mut req = client
      .request(method.clone(), &target_url)
      .header("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8")
      .header("Accept-Language", "zh-CN,zh;q=0.9,en;q=0.8")
      .header("Upgrade-Insecure-Requests", "1")
      .header("Sec-Fetch-Dest", "document")
      .header("Sec-Fetch-Mode", "navigate")
      .header("Sec-Fetch-Site", "none");
    if !cookie.is_empty() {
      req = req.header("Cookie", cookie);
    }
    if let Some(fields) = form_fields {
      let pairs: Vec<(&str, String)> = fields.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
      req = req
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Origin", if personal { "https://login.live.com" } else { "https://login.microsoftonline.com" })
        .header("Referer", "https://login.live.com/")
        .header("Sec-Fetch-Site", "same-origin")
        .body(form_encode(&pairs));
    }
    for (name, value) in crate::fp_browser::protocol_chrome_headers().iter() {
      req = req.header(name.clone(), value.clone());
    }
    let resp = req.send().await.map_err(|e| format!("authorize 请求失败：{e}"))?;
    let status = resp.status().as_u16();
    let location = header_value(resp.headers(), "location");
    let set_cookies = collect_set_cookies(resp.headers());
    if !set_cookies.is_empty() {
      extra_set.extend(set_cookies.iter().cloned());
    }
    let body = resp.text().await.unwrap_or_default();
    if (300..400).contains(&status) {
      if location.is_empty() {
        return Err(format!("authorize HTTP {status} 无 Location（主机 {}）", header_host(&target_url)));
      }
      let next = url::Url::parse(&target_url)
        .ok()
        .and_then(|b| b.join(&location).ok())
        .map(|u| u.to_string())
        .unwrap_or_else(|| location.clone());
      if let Some(rest) = next.strip_prefix(redirect_uri) {
        if let Some(c) = extract_oauth_param(rest, "code") {
          code = Some(c);
          break;
        }
        if let Some(err) = extract_oauth_param(rest, "error") {
          let desc = extract_oauth_param(rest, "error_description").unwrap_or_default();
          return Err(format!("authorize 返回 error={err}（{}）", desc.chars().take(120).collect::<String>()));
        }
        return Err(format!("authorize 回到 redirect_uri 但没有 code（主机 {}）", header_host(&next)));
      }
      url = next;
      continue;
    }
    if (200..300).contains(&status) {
      let lower = body.to_ascii_lowercase();
      if lower.contains("name=\"passwd\"") || lower.contains("name='passwd'") || lower.contains("name=\"loginfmt\"") || lower.contains("urlpostmsa") {
        return Err(format!("authorize 落在登录页（MSA 会话已失效，需网页模式重新登录一次；主机 {}）", header_host(&target_url)));
      }
      if let Some((action, fields)) = extract_named_form(&body, "fmHF", &target_url) {
        url = action.clone();
        pending_post = Some((action, fields));
        continue;
      }
      if let Some((action, fields)) = extract_ppft_form(&body, &target_url) {
        url = action.clone();
        pending_post = Some((action, fields));
        continue;
      }
      let u = url::Url::parse(&target_url).ok();
      let path = u.as_ref().map(|x| x.path().to_string()).unwrap_or_default();
      return Err(format!("authorize 返回 200 但既不是跳转也不是继续表单（{} {}）", header_host(&target_url), path));
    }
    return Err(format!("authorize HTTP {status}（主机 {}）", header_host(&target_url)));
  }
  let Some(code) = code else {
    return Err("authorize 跳转次数超过上限仍未拿到 code".to_string());
  };
  // 授权码换 token
  let token_url = if personal {
    "https://login.live.com/oauth20_token.srf".to_string()
  } else {
    "https://login.microsoftonline.com/common/oauth2/v2.0/token".to_string()
  };
  let body = form_encode(&[
    ("client_id", OWA_CLIENT_ID.to_string()),
    ("code", code),
    ("redirect_uri", redirect_uri.to_string()),
    ("grant_type", "authorization_code".to_string()),
    ("code_verifier", verifier.clone()),
    ("client_info", "1".to_string()),
  ]);
  let mut req = client
    .post(&token_url)
    .header("Content-Type", "application/x-www-form-urlencoded")
    .header("Accept", "application/json")
    .header("Origin", if personal { "https://outlook.live.com" } else { "https://outlook.office.com" })
    .header("Referer", if personal { "https://login.live.com/" } else { "https://login.microsoftonline.com/" })
    .body(body);
  for (name, value) in crate::fp_browser::protocol_chrome_headers().iter() {
    req = req.header(name.clone(), value.clone());
  }
  let resp = req.send().await.map_err(|e| format!("token 请求失败：{e}"))?;
  let status = resp.status().as_u16();
  let text = resp.text().await.unwrap_or_default();
  let json: serde_json::Value = serde_json::from_str(&text).unwrap_or(serde_json::Value::Null);
  if !(200..300).contains(&status) {
    let err = json.get("error").and_then(|x| x.as_str()).unwrap_or("");
    return Err(format!("token HTTP {status} {err}"));
  }
  let access = json.get("access_token").and_then(|x| x.as_str()).unwrap_or("").to_string();
  if access.is_empty() {
    return Err(format!("token HTTP {status} 响应缺少 access_token"));
  }
  let expires_in = json.get("expires_in").and_then(|x| x.as_u64()).unwrap_or(3600);
  let refresh_token = json.get("refresh_token").and_then(|x| x.as_str()).unwrap_or("").to_string();
  let got_scope = json.get("scope").and_then(|x| x.as_str()).unwrap_or("");
  let ticket = personal || got_scope.to_ascii_lowercase().contains("mbi_ssl");
  let kind = if ticket { OwaAuthKind::MsaTicket } else { OwaAuthKind::Bearer };
  let realm = if personal { "consumers".to_string() } else { "common".to_string() };
  let exp = now_ms().saturating_add(expires_in.saturating_mul(1000));
  Ok(owa_auth_from_token(&access, kind, exp, &refresh_token, OWA_CLIENT_ID, &realm, "oauth_silent"))
}

/// V1.1.15：OWA 响应兼容两种形状：旧 `Body.ResponseMessages: [..]` 与新 `Body.ResponseMessages: { Items: [..] }`。
fn owa_response_messages(v: &serde_json::Value) -> Vec<serde_json::Value> {
  match v.pointer("/Body/ResponseMessages") {
    Some(serde_json::Value::Array(a)) => a.clone(),
    Some(serde_json::Value::Object(o)) => o.get("Items").and_then(|x| x.as_array()).cloned().unwrap_or_default(),
    _ => Vec::new(),
  }
}

/// 列表响应里邮件所在数组：新 FindItem 在 `RootFolder.Items`，旧/GetItem 在 `Items`。
fn owa_message_items(msg: &serde_json::Value) -> Vec<serde_json::Value> {
  if let Some(arr) = msg.get("RootFolder").and_then(|r| r.get("Items")).and_then(|x| x.as_array()) {
    return arr.clone();
  }
  msg.get("Items").and_then(|x| x.as_array()).cloned().unwrap_or_default()
}

fn owa_header_json() -> serde_json::Value {
  serde_json::json!({
    "__type": "JsonRequestHeaders:#Exchange",
    "RequestServerVersion": "V2018_01_08",
    "TimeZoneContext": {
      "__type": "TimeZoneContext:#Exchange",
      "TimeZoneDefinition": {
        "__type": "TimeZoneDefinitionType:#Exchange",
        "Id": "UTC"
      }
    }
  })
}

/// V1.1.14：抓取一次 OWA HTTP 响应（只做网络请求与解析，不把非 2xx 当异常，便于各阶段诊断）。
struct OwaResponse {
  url: String,
  status: u16,
  ok: bool,
  set_cookies: Vec<String>,
  canary_header: String,
  extra_headers: Vec<(String, String)>,
  text: String,
  json: serde_json::Value,
}

fn owa_api_request(
  client: &reqwest::Client,
  method: reqwest::Method,
  url: &str,
  cookie: &str,
  origin: &str,
  canary: &str,
  anchor: &str,
  action: &str,
  auth: &str,
) -> reqwest::RequestBuilder {
  let referer = format!("{}/mail/0/", origin.trim_end_matches('/'));
  let mut req = web_request(client, method, url, cookie)
    .header("Accept", "application/json, text/javascript, */*; q=0.01")
    .header("Accept-Language", "zh-CN,zh;q=0.9,en;q=0.8")
    .header("X-Requested-With", "XMLHttpRequest")
    .header("Origin", origin)
    .header("Referer", referer)
    .header("Sec-Fetch-Dest", "empty")
    .header("Sec-Fetch-Mode", "cors")
    .header("Sec-Fetch-Site", "same-origin");
  if !action.is_empty() {
    req = req.header("Action", action);
  }
  if !canary.trim().is_empty() {
    req = req.header("X-OWA-CANARY", canary.trim());
  }
  if !anchor.trim().is_empty() {
    req = req.header("X-AnchorMailbox", anchor.trim());
  }
  // V1.1.15：路线 1/2 的鉴权头（个人 `MSAuth1.0 usertoken="…", type="MSACT"`；企业 `Bearer …`）
  if !auth.trim().is_empty() {
    req = req.header("Authorization", auth.trim());
  }
  req
}

/// V1.1.22（第 2 项）：把连接层错误的底层原因链完整打出来 —— 区分 timeout / TLS / connect / reset / closed / DNS / proxy，
/// 绝不再只留一句笼统的 `error sending request for url (...)`。
fn describe_net_error(e: &reqwest::Error) -> String {
  use std::error::Error as _;
  let mut causes: Vec<String> = Vec::new();
  let mut cur = e.source();
  while let Some(src) = cur {
    let s = src.to_string();
    if !s.is_empty() && s != e.to_string() && causes.last().map(|p| p != &s).unwrap_or(true) {
      causes.push(s);
    }
    cur = src.source();
  }
  let chain = causes.join(" <- ");
  let dbg: String = format!("{e:?}").chars().take(480).collect();
  let low = format!("{e} {chain} {dbg}").to_ascii_lowercase();
  let mut kinds: Vec<&str> = Vec::new();
  if e.is_timeout() || low.contains("timed out") || low.contains("timeout") {
    kinds.push("timeout");
  }
  if low.contains("tls") || low.contains("ssl") || low.contains("certificate") || low.contains("handshake") {
    kinds.push("tls");
  }
  if low.contains("dns") || low.contains("lookup") || low.contains("resolve") {
    kinds.push("dns");
  }
  if low.contains("reset by peer")
    || low.contains("forcibly closed")
    || low.contains("os error 10054")
    || low.contains("unexpected eof")
    || low.contains("os error 104")
  {
    kinds.push("reset");
  }
  if low.contains("connection closed") || low.contains("channel closed") || low.contains("incomplete message") {
    kinds.push("closed");
  }
  if e.is_connect() || low.contains("connection refused") || low.contains("os error 10061") || low.contains("os error 111") {
    kinds.push("connect");
  }
  if low.contains("proxy") || low.contains("socks") {
    kinds.push("proxy");
  }
  if kinds.is_empty() {
    kinds.push(if e.is_connect() {
      "connect"
    } else if e.is_timeout() {
      "timeout"
    } else {
      "network"
    });
  }
  let kind = kinds.join("+");
  if chain.is_empty() {
    format!("{kind}: {e} [{dbg}]")
  } else {
    format!("{kind}: {e} <- {chain} [{dbg}]")
  }
}

/// V1.1.22（第 2 项）：是否为网络 / 连接层错误（owa_send 统一带「网络请求失败」标记；HTTP 401/403 等登录态错误不走这里）。
fn is_network_layer_error(err: &str) -> bool {
  err.contains("网络请求失败")
}

/// V1.1.22（第 2 项）：是否「登录态真过期 / 被拒」类错误（跳转登录页、HTTP 401/403/440、要求重新登录、Cookie 失效/未登录）——
/// 这类错误即使后台轮询也要写 last_error 显示红条提醒用户重新登录。
pub fn is_login_expired_error(err: &str) -> bool {
  let e = err.to_ascii_lowercase();
  err.contains("登录态已过期")
    || err.contains("登录态可能已失效")
    || err.contains("重新登录")
    || err.contains("登录页")
    || err.contains("尚未在指纹浏览器中登录")
    || err.contains("缺少 Cookie")
    || err.contains("缺少有效 X-OWA-CANARY")
    || err.contains("登录已失效")
    || e.contains("http 401")
    || e.contains("http 403")
    || e.contains("http 440")
    || e.contains("unauthorized")
    || e.contains("invalid_grant")
    || e.contains("interaction_required")
    || e.contains("aadsts")
}

async fn owa_send(
  req: reqwest::RequestBuilder,
  stage: &str,
) -> Result<OwaResponse, String> {
  // V1.1.17（第 14 项）：临时网络抖动（连接中断 / 超时 / error sending request for url）自动静默重试 1 次
  // V1.1.22（第 2 项）：错误文本带底层原因链 + 分类（timeout / TLS / connect / reset / closed / DNS / proxy）
  let retry_req = req.try_clone();
  let resp = match req.send().await {
    Ok(r) => r,
    Err(e) => {
      let msg = format!("{e}");
      let transient = e.is_connect() || e.is_timeout() || msg.contains("error sending request for url") || msg.contains("connection closed") || msg.contains("reset by peer");
      if transient {
        if let Some(r2) = retry_req {
          crate::observability::log_event("INFO", "mail", &format!("{stage} 网络抖动，静默重试 1 次（{}）", describe_net_error(&e)));
          tokio::time::sleep(std::time::Duration::from_millis(600)).await;
          r2.send().await.map_err(|e2| format!("{stage} 网络请求失败：{}", describe_net_error(&e2)))?
        } else {
          return Err(format!("{stage} 网络请求失败：{}", describe_net_error(&e)));
        }
      } else {
        return Err(format!("{stage} 网络请求失败：{}", describe_net_error(&e)));
      }
    }
  };
  let final_url = resp.url().to_string();
  let status = resp.status();
  let code = status.as_u16();
  let set_cookies = collect_set_cookies(resp.headers());
  let canary_header = canary_from_response_headers(resp.headers()).0;
  let extra_headers: Vec<(String, String)> = resp
    .headers()
    .iter()
    .filter_map(|(k, v)| v.to_str().ok().map(|s| (k.as_str().to_ascii_lowercase(), s.trim().to_string())))
    .collect();
  // V1.1.17（第 8 项）：按原始字节严格 UTF-8 解码，绝不跟随错误 charset 把中文解成 `1ä½ å¥½`
  let content_type = resp
    .headers()
    .get(reqwest::header::CONTENT_TYPE)
    .and_then(|v| v.to_str().ok())
    .unwrap_or("")
    .to_string();
  let raw_bytes = resp.bytes().await.unwrap_or_default();
  let text = decode_text_bytes(&raw_bytes, &content_type);
  let json = if text.trim_start().starts_with('{') || text.trim_start().starts_with('[') {
    serde_json::from_str::<serde_json::Value>(&text).unwrap_or(serde_json::Value::Null)
  } else {
    serde_json::Value::Null
  };
  Ok(OwaResponse {
    url: final_url,
    status: code,
    ok: status.is_success(),
    set_cookies,
    canary_header,
    extra_headers,
    text,
    json,
  })
}

/// V1.1.15：OWA service.svc 调用（使用会话里最新的 Cookie / canary / anchor / Authorization，返回解析后的 JSON，
/// 并把响应头里的 Set-Cookie / x-owa-canary 回写进会话）。401/440/403 且手里有 refresh_token 时自动续期重试一次。
async fn outlook_service_call(
  client: &reqwest::Client,
  acc: &MailAccount,
  session: &mut OutlookSession,
  action: &str,
  body: &serde_json::Value,
) -> Result<serde_json::Value, String> {
  let mut refreshed_once = false;
  loop {
    let origin = session.origin.clone();
    let url = format!("{}/owa/0/service.svc?action={action}&app=Mail&n=0", origin.trim_end_matches('/'));
    let cookie = session.cookie_for(&url);
    let req = owa_api_request(
      client,
      reqwest::Method::POST,
      &url,
      &cookie,
      &origin,
      &session.canary.clone(),
      &session.anchor.clone(),
      action,
      &session.auth_header.clone(),
    )
    .header("Content-Type", "application/json; charset=utf-8")
    .header("Prefer", "IdType=\"ImmutableId\"")
    .body(body.to_string());
    let resp = owa_send(req, &format!("Outlook 网页接口 {action}")).await?;
    // 先吸收响应头里的 Set-Cookie / canary（即便这次出错也可能刷新了 canary）
    let canary_src = absorb_owa_response(session, &resp);
    crate::observability::log_event(
      "INFO",
      "mail",
      &format!(
        "OWA service.svc action={action} 状态={} 主机={} canary来源={} 鉴权={}",
        resp.status,
        header_host(&resp.url),
        canary_src,
        if session.auth_kind.is_empty() { "cookie" } else { session.auth_kind.as_str() }
      ),
    );
    if !resp.ok {
      // 令牌过期 / 被拒：有 refresh_token 时自动续期一次再重试
      if !refreshed_once
        && (resp.status == 401 || resp.status == 440 || resp.status == 403)
        && !session.refresh_token.is_empty()
        && !session.client_id.is_empty()
      {
        refreshed_once = true;
        let personal = session.auth_personal || session.auth_kind == "MSA_TICKET";
        match refresh_owa_token(acc, &session.refresh_token.clone(), &session.client_id.clone(), &session.realm.clone(), personal).await {
          Ok(a) => {
            crate::observability::log_event(
              "INFO",
              "mail",
              &format!("OWA 令牌自动续期成功（来源={} 形态={} 到期={}）", a.source, if a.kind == OwaAuthKind::MsaTicket { "MSA_TICKET" } else { "BEARER" }, a.expires_at_ms / 1000),
            );
            session.apply_auth(&a);
            session.auth_personal = personal || a.kind == OwaAuthKind::MsaTicket;
            continue;
          }
          Err(e) => {
            crate::observability::log_event("WARN", "mail", &format!("OWA 令牌自动续期失败：{e}"));
          }
        }
      }
      let snippet: String = resp.text.chars().take(160).collect();
      let hint = if resp.status == 401 || resp.status == 440 || resp.status == 403 {
        if session.auth_header.is_empty() {
          "（Cookie 已过期或缺少有效 X-OWA-CANARY，请切回网页模式重新登录一次 Outlook 邮箱）"
        } else {
          "（令牌被服务端拒绝：请切到网页模式打开一次该 Outlook 邮箱保持登录后重试）"
        }
      } else if resp.status == 404 || resp.status == 405 {
        "（当前 OWA 接口路径或所在主机不匹配，请先切到网页模式打开一次 Outlook 邮箱后重试）"
      } else {
        ""
      };
      return Err(format!(
        "Outlook 网页接口 {action} 返回 HTTP {}（{origin}）：{snippet}{hint}",
        resp.status
      ));
    }
    if resp.json.is_null() {
      return Err(format!(
        "Outlook 网页接口 {action} 响应不是有效 JSON（HTTP {}，{origin}）：{}",
        resp.status,
        resp.text.chars().take(120).collect::<String>()
      ));
    }
    return Ok(resp.json);
  }
}

fn header_host(url: &str) -> String {
  url::Url::parse(url)
    .ok()
    .and_then(|u| u.host_str().map(|h| h.to_string()))
    .unwrap_or_default()
}

/// V1.1.15：手动逐跳的 GET（不自动跟随重定向）——逐跳吸收 Set-Cookie / canary / 实际 OWA 源，
/// 并返回最终那一跳的 OwaResponse（整段响应体进 text，便于查找 canary）。最多 8 跳。
async fn owa_get_absorb(
  client: &reqwest::Client,
  session: &mut OutlookSession,
  url: &str,
  stage: &str,
) -> Result<OwaResponse, String> {
  let mut current = url.to_string();
  let mut last: Option<OwaResponse> = None;
  for _hop in 0..8 {
    let cookie = session.cookie_for(&current);
    // V1.1.22（第 2 项）：GET /mail/0/ 等 OWA 预热入口遇到网络 / 连接层错误（非 HTTP 401/403）时，
    // 自动退避 400ms 后换一份全新请求重试 1 次
    let mut resp_opt: Option<OwaResponse> = None;
    for attempt in 0..2u8 {
      let req = web_request(client, reqwest::Method::GET, &current, &cookie)
        .header("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8")
        .header("Accept-Language", "zh-CN,zh;q=0.9,en;q=0.8")
        .header("Upgrade-Insecure-Requests", "1")
        .header("Sec-Fetch-Dest", "document")
        .header("Sec-Fetch-Mode", "navigate")
        .header("Sec-Fetch-Site", "none");
      match owa_send(req, stage).await {
        Ok(r) => {
          resp_opt = Some(r);
          break;
        }
        Err(e) if attempt == 0 && is_network_layer_error(&e) => {
          crate::observability::log_event(
            "WARN",
            "mail",
            &format!("{stage} 连接层失败，退避 400ms 后换新请求重试 1 次：{e}"),
          );
          tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        }
        Err(e) => return Err(e),
      }
    }
    let Some(resp) = resp_opt else {
      return Err(format!("{stage} 网络请求失败：重试后仍无响应"));
    };
    let _src = absorb_owa_response(session, &resp);
    // 页面里的 canary 也尽量找（只有没有响应头/ cookie canary 时才用）
    if session.canary.is_empty() {
      let c = find_canary_in_text(&resp.text);
      if !c.is_empty() {
        session.canary = c;
      }
    }
    let location = header_value_from_pairs(&resp, "location");
    let is_redirect = (300..400).contains(&resp.status) && !location.is_empty();
    if is_redirect {
      let next = url::Url::parse(&current)
        .ok()
        .and_then(|b| b.join(&location).ok())
        .map(|u| u.to_string())
        .unwrap_or_else(|| location.clone());
      // 若重定向落到 OWA 主机，切到实际源
      if let Ok(u) = url::Url::parse(&next) {
        let host = u.host_str().unwrap_or("").to_ascii_lowercase();
        let o = owa_origin_from_url(&u);
        if host.contains("outlook.") && o != session.origin {
          session.origin = o.clone();
          let base = cookie_header_for_urls(&session.specs, &outlook_urls_for_origin(&o));
          if !base.is_empty() {
            session.cookie = merge_set_cookie_into_header(&base, &session.extra_set_cookies);
          }
        }
      }
      current = next;
      last = Some(resp);
      continue;
    }
    return Ok(resp);
  }
  last.ok_or_else(|| format!("{stage} 重定向次数过多"))
}

/// V1.1.15：Outlook 网页协议建连（三路兜底）：
/// 路线 1：读盘 MSAL 缓存（个人 MSAuth1.0 / 企业 Bearer；必要时 refresh_token 续期）；
/// 路线 2：磁盘 Cookie 手动逐跳走 OAuth2 授权码 + PKCE 静默换证；
/// 路线 3：Cookie + X-OWA-CANARY（企业 / 老 OWA；GET /mail/0/、/owa/0/、/owa/ 手动逐跳吸收 Set-Cookie，再 startupdata / GetOwaUserConfiguration / GetSessionData）。
/// 全部失败时返回包含每条路线具体结果的可读原因，绝不吞错。日志只含来源 / 数量 / 状态码 / 主机 / 到期时间。
async fn outlook_prepare_session(
  client: &reqwest::Client,
  acc: &MailAccount,
  specs: Vec<crate::platform::ImportedCookieSpec>,
  initial_cookie: String,
) -> Result<OutlookSession, String> {
  // V1.1.15：进程内全局串行锁 —— 预留给未来多 Outlook 账号自动续期（同一时刻只允许 1 个账号在建连 / 续期）。
  let _auth_guard = OUTLOOK_AUTH_LOCK.lock().await;
  let personal_acct = acc.email.trim().is_empty() || is_consumer_ms_email(&acc.email);
  let mut session = OutlookSession {
    specs: specs.clone(),
    extra_set_cookies: Vec::new(),
    cookie: initial_cookie,
    canary: String::new(),
    origin: OUTLOOK_WEB_ORIGIN.to_string(),
    anchor: String::new(),
    auth_header: String::new(),
    auth_kind: String::new(),
    auth_expires_at_ms: 0,
    client_id: OWA_CLIENT_ID.to_string(),
    realm: String::new(),
    refresh_token: String::new(),
    auth_personal: personal_acct,
  };
  // 阶段 0：磁盘 Cookie 里已有 X-OWA-CANARY
  session.canary = cookie_value_from_header(&session.cookie, "X-OWA-CANARY");
  let mut canary_source = if session.canary.is_empty() { "" } else { "disk" };
  crate::observability::log_event(
    "INFO",
    "mail",
    &format!(
      "OWA 阶段0：磁盘 Cookie 数量={} 名称=[{}] canary来源={}",
      cookie_names_of(&session.cookie).len(),
      cookie_names_of(&session.cookie).join(","),
      if canary_source.is_empty() { "none" } else { canary_source }
    ),
  );

  // ===== 路线 1（首选）：读盘 MSAL 缓存 → 个人 MSAuth1.0 / 企业 Bearer =====
  let scan = msal_scan_profile(acc, &specs);
  crate::observability::log_event("INFO", "mail", &format!("MSAL 读盘: {}", scan.log));
  let mut r1_note = String::from("无可用缓存");
  match pick_msal_auth(acc, &scan) {
    MsalPick::Ready(a) => {
      r1_note = format!(
        "ok(来源={} 形态={} 到期={})",
        a.source,
        if a.kind == OwaAuthKind::MsaTicket { "MSA_TICKET" } else { "BEARER" },
        a.expires_at_ms / 1000
      );
      session.apply_auth(&a);
    }
    MsalPick::NeedRefresh { refresh_token, client_id, realm, personal } => {
      match refresh_owa_token(acc, &refresh_token, &client_id, &realm, personal).await {
        Ok(a) => {
          r1_note = format!(
            "msal_refresh(ok 形态={} 到期={})",
            if a.kind == OwaAuthKind::MsaTicket { "MSA_TICKET" } else { "BEARER" },
            a.expires_at_ms / 1000
          );
          session.apply_auth(&a);
          session.auth_personal = personal || a.kind == OwaAuthKind::MsaTicket;
        }
        Err(e) => {
          r1_note = format!("msal_refresh({e})");
        }
      }
    }
    MsalPick::None => {}
  }
  crate::observability::log_event("INFO", "mail", &format!("路线1 MSAL缓存：{r1_note}"));

  // ===== 路线 2（兜底）：磁盘 Cookie 手动逐跳静默 OAuth（授权码 + PKCE） =====
  let r2_note: String;
  if session.auth_header.is_empty() {
    match oauth_silent_exchange(acc, &specs).await {
      Ok(a) => {
        r2_note = format!(
          "ok(来源=oauth_silent 形态={} 到期={})",
          if a.kind == OwaAuthKind::MsaTicket { "MSA_TICKET" } else { "BEARER" },
          a.expires_at_ms / 1000
        );
        session.apply_auth(&a);
      }
      Err(e) => r2_note = format!("失败({e})"),
    }
  } else {
    r2_note = "跳过（路线1已取得令牌）".to_string();
  }
  crate::observability::log_event("INFO", "mail", &format!("路线2 Cookie静默OAuth：{r2_note}"));

  // 拿到 Authorization 令牌（路线 1 / 2）：直接用新版 service.svc（个人 MSAuth1.0 / 企业 Bearer），无需 canary 预热
  if !session.auth_header.is_empty() {
    let anchor_cookie = cookie_value_from_header(&session.cookie, "DefaultAnchorMailbox");
    if !anchor_cookie.is_empty() {
      session.anchor = anchor_cookie;
    }
    session.origin = if session.auth_personal || session.auth_kind == "MSA_TICKET" {
      OUTLOOK_WEB_ORIGIN.to_string()
    } else {
      "https://outlook.office.com".to_string()
    };
    crate::observability::log_event(
      "INFO",
      "mail",
      &format!(
        "OWA 预热完成：源={} 鉴权={} 到期={} anchor={} 备注=[路线1 {r1_note}；路线2 {r2_note}]",
        session.origin,
        session.auth_kind,
        session.auth_expires_at_ms / 1000,
        if session.anchor.is_empty() { "无" } else { "有" }
      ),
    );
    return Ok(session);
  }

  // ===== 路线 3（兼容企业 / 老 OWA）：Cookie + X-OWA-CANARY =====
  let mut stage_notes: Vec<String> = Vec::new();

  // 阶段 1：GET /mail/0/（手动逐跳吸收 Set-Cookie；若跳转登录页直接明确报会话过期）
  let entry = format!("{}/mail/0/", OUTLOOK_WEB_ORIGIN);
  let resp1 = owa_get_absorb(client, &mut session, &entry, "Outlook 邮箱首页预热").await?;
  let final1_host = header_host(&resp1.url);
  crate::observability::log_event(
    "INFO",
    "mail",
    &format!("OWA 阶段1：GET /mail/0/ 状态={} 最终主机={}", resp1.status, final1_host),
  );
  if is_login_host(&final1_host) {
    return Err(format!("登录态已过期，请切回网页模式重新登录（阶段「邮箱首页预热」跳转到 {final1_host}）"));
  }
  if session.canary.is_empty() {
    let c = cookie_value_from_header(&session.cookie, "X-OWA-CANARY");
    if !c.is_empty() {
      session.canary = c;
      canary_source = "set-cookie";
    }
  }
  // 实际 OWA 源
  let origin_now = owa_origin_from_url(&url::Url::parse(&resp1.url).unwrap_or_else(|_| url::Url::parse(OUTLOOK_WEB_ENTRY).unwrap()));
  if origin_now != session.origin {
    crate::observability::log_event("INFO", "mail", &format!("OWA 实际源切换：{} → {}", session.origin, origin_now));
    session.origin = origin_now;
    let base = cookie_header_for_urls(&session.specs, &outlook_urls_for_origin(&session.origin.clone()));
    if !base.is_empty() {
      session.cookie = merge_set_cookie_into_header(&base, &session.extra_set_cookies);
    }
  }
  let anchor1 = header_value_from_pairs(&resp1, "x-anchor-mailbox");
  if !anchor1.is_empty() {
    session.anchor = anchor1;
  }

  // 阶段 1b：老 OWA 入口 GET /owa/0/ 与 /owa/（X-OWA-CANARY 是 path=/owa/0/ 的会话 cookie，常由这一跳下发）
  if session.canary.is_empty() {
    for path in ["/owa/0/", "/owa/"] {
      let u = format!("{}{}", session.origin.trim_end_matches('/'), path);
      match owa_get_absorb(client, &mut session, &u, "Outlook OWA 入口预热").await {
        Ok(r) => {
          crate::observability::log_event(
            "INFO",
            "mail",
            &format!(
              "OWA 阶段1b：GET {path} 状态={} 最终主机={} 是否有canary={}",
              r.status,
              header_host(&r.url),
              if session.canary.is_empty() { "否" } else { "是" }
            ),
          );
          if !session.canary.is_empty() {
            canary_source = "owa_get";
            break;
          }
        }
        Err(e) => {
          crate::observability::log_event("WARN", "mail", &format!("OWA 阶段1b GET {path} 失败：{e}"));
        }
      }
    }
  }

  // 阶段 2：startupdata.ashx 预热（部分账号由该接口下发 / 刷新 X-OWA-CANARY）
  let origin = session.origin.clone();
  let sd_url = format!("{}/owa/0/startupdata.ashx?app=Mail&n=0", origin.trim_end_matches('/'));
  let cookie2 = session.cookie_for(&sd_url);
  let req2 = owa_api_request(
    client,
    reqwest::Method::POST,
    &sd_url,
    &cookie2,
    &origin,
    &session.canary.clone(),
    &session.anchor.clone(),
    "",
    "",
  )
  .header("Content-Type", "application/json; charset=utf-8")
  .body("{}");
  match owa_send(req2, "Outlook startupdata 预热").await {
    Ok(resp2) => {
      let host2 = header_host(&resp2.url);
      crate::observability::log_event(
        "INFO",
        "mail",
        &format!("OWA 阶段2：startupdata.ashx 状态={} 主机={}", resp2.status, host2),
      );
      stage_notes.push(format!("阶段「startupdata」HTTP {}（{host2}）", resp2.status));
      if is_login_host(&host2) {
        return Err(format!("登录态已过期，请切回网页模式重新登录（阶段「startupdata」跳转到 {host2}）"));
      }
      let had_before = !session.canary.is_empty();
      let _src2 = absorb_owa_response(&mut session, &resp2);
      if !had_before && !session.canary.is_empty() {
        canary_source = "startupdata";
      }
    }
    Err(e) => {
      crate::observability::log_event("WARN", "mail", &format!("OWA 阶段2 startupdata 失败：{e}"));
      stage_notes.push(format!("阶段「startupdata」{e}"));
    }
  }

  // 阶段 2b：GetOwaUserConfiguration（有些版本只在首个 service.svc 调用的 Set-Cookie 里下发 canary，失败也无妨）
  if session.canary.is_empty() {
    let origin_b = session.origin.clone();
    let url_b = format!("{}/owa/0/service.svc?action=GetOwaUserConfiguration&app=Mail&n=0", origin_b.trim_end_matches('/'));
    let cookie_b = session.cookie_for(&url_b);
    let req_b = owa_api_request(
      client,
      reqwest::Method::POST,
      &url_b,
      &cookie_b,
      &origin_b,
      &session.canary.clone(),
      &session.anchor.clone(),
      "GetOwaUserConfiguration",
      "",
    )
    .header("Content-Type", "application/json; charset=utf-8")
    .body("{}");
    match owa_send(req_b, "Outlook GetOwaUserConfiguration").await {
      Ok(resp_b) => {
        let host_b = header_host(&resp_b.url);
        crate::observability::log_event(
          "INFO",
          "mail",
          &format!("OWA 阶段2b：GetOwaUserConfiguration 状态={} 主机={}", resp_b.status, host_b),
        );
        stage_notes.push(format!("阶段「GetOwaUserConfiguration」HTTP {}（{host_b}）", resp_b.status));
        let had_before = !session.canary.is_empty();
        absorb_owa_response(&mut session, &resp_b);
        if !had_before && !session.canary.is_empty() {
          canary_source = "owa_config";
        }
      }
      Err(e) => {
        crate::observability::log_event("WARN", "mail", &format!("OWA 阶段2b 失败：{e}"));
        stage_notes.push(format!("阶段「GetOwaUserConfiguration」{e}"));
      }
    }
  }

  // 阶段 3：GetSessionData（Cookie 里 / 前面阶段都没有 canary 时才调用）
  if session.canary.is_empty() {
    let body = serde_json::json!({
      "__type": "GetSessionDataJsonRequest:#Exchange",
      "Header": owa_header_json(),
      "Body": { "__type": "GetSessionDataRequest:#Exchange" }
    });
    let origin3 = session.origin.clone();
    let url3 = format!("{}/owa/0/service.svc?action=GetSessionData&app=Mail&n=0", origin3.trim_end_matches('/'));
    let cookie3 = session.cookie_for(&url3);
    let req3 = owa_api_request(
      client,
      reqwest::Method::POST,
      &url3,
      &cookie3,
      &origin3,
      &session.canary.clone(),
      &session.anchor.clone(),
      "GetSessionData",
      "",
    )
    .header("Content-Type", "application/json; charset=utf-8")
    .body(body.to_string());
    match owa_send(req3, "Outlook GetSessionData").await {
      Ok(resp3) => {
        let host3 = header_host(&resp3.url);
        crate::observability::log_event(
          "INFO",
          "mail",
          &format!("OWA 阶段3：GetSessionData 状态={} 主机={}", resp3.status, host3),
        );
        stage_notes.push(format!("阶段「GetSessionData」HTTP {}（{host3}）", resp3.status));
        if is_login_host(&host3) {
          return Err(format!("登录态已过期，请切回网页模式重新登录（阶段「GetSessionData」跳转到 {host3}）"));
        }
        let had_before = !session.canary.is_empty();
        absorb_owa_response(&mut session, &resp3);
        if !had_before && !session.canary.is_empty() {
          canary_source = "sessiondata";
        }
        if !resp3.ok && session.canary.is_empty() {
          let snippet: String = resp3.text.chars().take(120).collect();
          stage_notes.push(format!("阶段「GetSessionData」响应：{snippet}"));
        }
      }
      Err(e) => {
        crate::observability::log_event("WARN", "mail", &format!("OWA 阶段3 GetSessionData 失败：{e}"));
        stage_notes.push(format!("阶段「GetSessionData」{e}"));
      }
    }
  }

  crate::observability::log_event(
    "INFO",
    "mail",
    &format!(
      "OWA 预热完成：源={} canary来源={} 是否有canary={} anchor={} Cookie名称=[{}] 备注=[路线1 {r1_note}；路线2 {r2_note}；路线3 阶段：{}]",
      session.origin,
      if canary_source.is_empty() { "none" } else { canary_source },
      if session.canary.is_empty() { "否" } else { "是" },
      if session.anchor.is_empty() { "无" } else { "有" },
      cookie_names_of(&session.cookie).join(","),
      stage_notes.join("；")
    ),
  );
  if session.canary.is_empty() {
    return Err(format!(
      "获取 OWA 会话令牌（X-OWA-CANARY）失败：路线1 MSAL缓存 {r1_note}；路线2 Cookie静默OAuth {r2_note}；路线3 {}。请切到网页模式打开一次该 Outlook 邮箱（保持登录）后重试",
      if stage_notes.is_empty() { "无阶段响应".to_string() } else { stage_notes.join("；") }
    ));
  }
  Ok(session)
}

/// 读取 OwaResponse（已解析字段）中 Set-Cookie / canary / anchor 并回写进会话，返回 canary 来源标签（空串 = 本次未获得）。
fn absorb_owa_response(session: &mut OutlookSession, resp: &OwaResponse) -> String {
  let mut got = resp.canary_header.clone();
  let mut src = if got.is_empty() { "" } else { "header" };
  // header 未给则看 Set-Cookie
  if got.is_empty() {
    for line in &resp.set_cookies {
      if let Some((name, value, deleted)) = parse_set_cookie_line(line) {
        if !deleted && name.eq_ignore_ascii_case("X-OWA-CANARY") && !value.is_empty() {
          got = value;
          src = "set-cookie";
          break;
        }
      }
    }
  }
  if !resp.set_cookies.is_empty() {
    session.extra_set_cookies.extend(resp.set_cookies.iter().cloned());
    session.cookie = merge_set_cookie_into_header(&session.cookie, &resp.set_cookies);
  }
  if got.is_empty() && !resp.json.is_null() {
    let jc = find_canary_in_json(&resp.json);
    if !jc.is_empty() {
      got = jc;
      src = "json";
    }
  }
  if got.is_empty() {
    let c = cookie_value_from_header(&session.cookie, "X-OWA-CANARY");
    if !c.is_empty() {
      got = c;
      src = "cookie";
    }
  }
  // anchor：响应头（x-anchor-mailbox / x-owa-correlationid）或 JSON（AnchorMailbox）
  let mut anchor = String::new();
  for (k, v) in &resp.extra_headers {
    if k.eq_ignore_ascii_case("x-anchor-mailbox") && !v.trim().is_empty() {
      anchor = v.trim().to_string();
      break;
    }
  }
  if anchor.is_empty() && !resp.json.is_null() {
    anchor = find_anchor_in_json(&resp.json);
  }
  if !anchor.is_empty() {
    session.anchor = anchor;
  }
  if !got.is_empty() {
    session.canary = got;
    src.to_string()
  } else {
    String::new()
  }
}

fn header_value_from_pairs(resp: &OwaResponse, name: &str) -> String {
  resp.extra_headers
    .iter()
    .find(|(k, _)| k.eq_ignore_ascii_case(name))
    .map(|(_, v)| v.trim().to_string())
    .unwrap_or_default()
}

fn owa_item_to_summary(v: &serde_json::Value, folder: &str) -> Option<MailSummary> {
  let item_id = json_path_text(v, &["ItemId", "Id"]);
  if item_id.is_empty() {
    return None;
  }
  let uid = fnv32_u32(&item_id) & 0x7fff_ffff;
  let subject = fix_mojibake(&json_text(v.get("Subject")));
  let from_name = {
    let n = json_path_text(v, &["From", "Mailbox", "Name"]);
    if n.is_empty() {
      json_path_text(v, &["Sender", "Mailbox", "Name"])
    } else {
      n
    }
  };
  let from_addr = {
    let a = json_path_text(v, &["From", "Mailbox", "EmailAddress"]);
    if a.is_empty() {
      json_path_text(v, &["Sender", "Mailbox", "EmailAddress"])
    } else {
      a
    }
  };
  let date_text = {
    let d = json_text(v.get("DateTimeReceived"));
    if d.is_empty() {
      json_text(v.get("DateTimeSent"))
    } else {
      d
    }
  };
  let date_ms = parse_date_ms(&date_text).unwrap_or(0);
  let body_html = {
    let b = json_path_text(v, &["Body", "Value"]);
    if b.is_empty() {
      json_path_text(v, &["UniqueBody", "Value"])
    } else {
      b
    }
  };
  // V1.1.20（第 7 项 · 真凶 1）：顺序修正 —— 先 strip_html 解实体（含完整命名/数字实体）—— 再 tidy_text —— 最后 fix_mojibake：
  // 否则 `ä½&nbsp;å¥½` / 标签会把乱码劈成两截，fix_mojibake 看不到完整 UTF-8 序列就失灵。
  // 注意 strip_html 的字节遍历会把 UTF-8 中文变成 Latin-1 形态，先修一次可避免 tidy_text 把末尾 0xA0（你 的末字节）当空白裁掉。
  let stripped = strip_html(&body_html);
  let once = fix_mojibake(&stripped);
  let body = fix_mojibake(&tidy_text(&once));
  let code = extract_code(&format!("{subject}\n{body}")).unwrap_or_default();
  let unread = !v.get("IsRead").and_then(|x| x.as_bool()).unwrap_or(true);
  Some(MailSummary {
    uid,
    from: if from_name.is_empty() { from_addr.clone() } else { fix_mojibake(&from_name) },
    from_addr: fix_mojibake(&from_addr),
    subject,
    date_ms,
    date_text,
    body,
    code,
    unread,
    message_id: item_id,
    folder: folder.to_string(),
  })
}

async fn outlook_web_fetch(
  acc: &MailAccount,
  specs: &[crate::platform::ImportedCookieSpec],
  cookie: &str,
) -> Result<Vec<MailSummary>, String> {
  let client = http_client(acc, 30)?;
  let mut session = outlook_prepare_session(&client, acc, specs.to_vec(), cookie.to_string()).await?;
  // V1.1.17（第 10 项）：一次建连后，收件箱（inbox）与发件箱（sentitems）各做一次 FindItem + 逐封 GetItem；
  // 发件箱失败不影响收件箱（只记日志）。
  let mut out = outlook_web_fetch_folder(&client, acc, &mut session, "inbox", "inbox").await?;
  match outlook_web_fetch_folder(&client, acc, &mut session, "sentitems", "sent").await {
    Ok(mut sent) => out.append(&mut sent),
    Err(e) => {
      crate::observability::log_event("WARN", "mail", &format!("发件箱 sentitems 拉取失败（忽略）：{}", e.chars().take(120).collect::<String>()));
    }
  }
  Ok(out)
}

async fn outlook_web_fetch_folder(
  client: &reqwest::Client,
  acc: &MailAccount,
  session: &mut OutlookSession,
  owa_folder: &str,
  folder_label: &str,
) -> Result<Vec<MailSummary>, String> {
  // V1.1.15：新版 OWA 信封（RequestServerVersion V2018_01_08 + PropertyUri + SortResults）：
  // 列表只取 IdOnly + 轻量属性（Subject/From/DateTimeReceived/IsRead/HasAttachments/Preview），正文逐封 GetItem 补。
  let find_body = serde_json::json!({
    "__type": "FindItemJsonRequest:#Exchange",
    "Header": owa_header_json(),
    "Body": {
      "__type": "FindItemRequest:#Exchange",
      "ItemShape": {
        "__type": "ItemResponseShape:#Exchange",
        "BaseShape": "IdOnly",
        "AdditionalProperties": [
          { "__type": "PropertyUri:#Exchange", "FieldURI": "Subject" },
          { "__type": "PropertyUri:#Exchange", "FieldURI": "From" },
          { "__type": "PropertyUri:#Exchange", "FieldURI": "Sender" },
          { "__type": "PropertyUri:#Exchange", "FieldURI": "DateTimeReceived" },
          { "__type": "PropertyUri:#Exchange", "FieldURI": "DateTimeSent" },
          { "__type": "PropertyUri:#Exchange", "FieldURI": "IsRead" },
          { "__type": "PropertyUri:#Exchange", "FieldURI": "HasAttachments" },
          { "__type": "PropertyUri:#Exchange", "FieldURI": "Preview" }
        ]
      },
      "ParentFolderIds": [
        { "__type": "DistinguishedFolderId:#Exchange", "Id": owa_folder }
      ],
      "Traversal": "Shallow",
      "ViewFilter": "All",
      "FocusedViewFilter": -1,
      "Paging": {
        "__type": "IndexedPageView:#Exchange",
        "BasePoint": "Beginning",
        "Offset": 0,
        "MaxEntriesReturned": 25
      },
      "SortOrder": [
        {
          "__type": "SortResults:#Exchange",
          "Order": "Descending",
          "Path": { "__type": "PropertyUri:#Exchange", "FieldURI": "DateTimeReceived" }
        }
      ]
    }
  });
  let resp = outlook_service_call(client, acc, session, "FindItem", &find_body).await?;
  let msgs = owa_response_messages(&resp);
  let first = msgs.first().cloned().unwrap_or(serde_json::Value::Null);
  let class = json_text(first.get("ResponseClass"));
  if !class.is_empty() && !class.eq_ignore_ascii_case("Success") {
    let msg = json_text(first.get("MessageText"));
    return Err(format!(
      "Outlook {}读取失败：{}",
      if folder_label == "sent" { "发件箱" } else { "收件箱" },
      if msg.is_empty() {
        first.to_string()
      } else {
        msg
      }
    ));
  }
  let items = owa_message_items(&first);
  let mut out: Vec<MailSummary> = items
    .iter()
    .filter_map(|v| owa_item_to_summary(v, folder_label))
    .collect();
  // FindItem 不带正文（IdOnly）：对最新的至多 12 封逐封 GetItem 补正文与验证码。
  let mut fetched_bodies = 0usize;
  for idx in 0..out.len() {
    if fetched_bodies >= 12 {
      break;
    }
    if !out[idx].body.trim().is_empty() {
      continue;
    }
    let iid = out[idx].message_id.clone();
    if iid.is_empty() {
      continue;
    }
    fetched_bodies += 1;
    let get_body = serde_json::json!({
      "__type": "GetItemJsonRequest:#Exchange",
      "Header": owa_header_json(),
      "Body": {
        "__type": "GetItemRequest:#Exchange",
        "ItemShape": {
          "__type": "ItemResponseShape:#Exchange",
          "BaseShape": "IdOnly",
          "BodyType": "HTML",
          "AdditionalProperties": [
            { "__type": "PropertyUri:#Exchange", "FieldURI": "Subject" },
            { "__type": "PropertyUri:#Exchange", "FieldURI": "From" },
            { "__type": "PropertyUri:#Exchange", "FieldURI": "Sender" },
            { "__type": "PropertyUri:#Exchange", "FieldURI": "DateTimeReceived" },
            { "__type": "PropertyUri:#Exchange", "FieldURI": "DateTimeSent" },
            { "__type": "PropertyUri:#Exchange", "FieldURI": "IsRead" },
            { "__type": "PropertyUri:#Exchange", "FieldURI": "Body" },
            { "__type": "PropertyUri:#Exchange", "FieldURI": "UniqueBody" }
          ]
        },
        "ItemIds": [ { "__type": "ItemId:#Exchange", "Id": iid } ]
      }
    });
    if let Ok(g) = outlook_service_call(client, acc, session, "GetItem", &get_body).await {
      let gmsgs = owa_response_messages(&g);
      if let Some(gm) = gmsgs.first() {
        if let Some(item) = owa_message_items(gm).into_iter().next() {
          if let Some(full) = owa_item_to_summary(&item, folder_label) {
            let body = full.body;
            let code = full.code;
            out[idx].body = body;
            out[idx].code = code;
          }
        }
      }
    }
  }
  Ok(out)
}

fn xml_unescape(s: &str) -> String {
  let mut out = String::with_capacity(s.len());
  let mut rest = s;
  while let Some(pos) = rest.find('&') {
    out.push_str(&rest[..pos]);
    let after = &rest[pos..];
    let mut consumed = false;
    if let Some(end) = after.find(';') {
      if end > 1 && end <= 12 {
        let ent = &after[1..end];
        let decoded: Option<String> = match ent {
          "amp" => Some("&".to_string()),
          "lt" => Some("<".to_string()),
          "gt" => Some(">".to_string()),
          "quot" => Some("\"".to_string()),
          "apos" => Some("'".to_string()),
          _ => {
            if let Some(hex) = ent.strip_prefix("#x").or_else(|| ent.strip_prefix("#X")) {
              u32::from_str_radix(hex, 16)
                .ok()
                .and_then(char::from_u32)
                .map(|c| c.to_string())
            } else if let Some(dec) = ent.strip_prefix('#') {
              dec.parse::<u32>()
                .ok()
                .and_then(char::from_u32)
                .map(|c| c.to_string())
            } else {
              None
            }
          }
        };
        if let Some(d) = decoded {
          out.push_str(&d);
          rest = &after[end + 1..];
          consumed = true;
        }
      }
    }
    if !consumed {
      out.push('&');
      rest = &after[1..];
    }
  }
  out.push_str(rest);
  out
}

fn xml_tag_text(block: &str, tag: &str) -> String {
  let open = format!("<{tag}");
  let close = format!("</{tag}>");
  let Some(s) = block.find(&open) else {
    return String::new();
  };
  let Some(gt) = block[s..].find('>') else {
    return String::new();
  };
  let body_start = s + gt + 1;
  let Some(e) = block[body_start..].find(&close) else {
    return String::new();
  };
  xml_unescape(block[body_start..body_start + e].trim())
}

async fn gmail_web_fetch(acc: &MailAccount, cookie: &str) -> Result<Vec<MailSummary>, String> {
  let client = http_client(acc, 30)?;
  let url = "https://mail.google.com/mail/u/0/feed/atom/";
  let resp = web_request(&client, reqwest::Method::GET, url, cookie)
    .header("Accept", "application/atom+xml,application/xml;q=0.9,*/*;q=0.8")
    .send()
    .await
    .map_err(|e| format!("Gmail 网页接口请求失败：{e}"))?;
  let status = resp.status();
  let text = resp.text().await.unwrap_or_default();
  if !status.is_success() {
    return Err(format!(
      "Gmail 网页接口返回 HTTP {}（需要 Gmail 网页端会话 / 反爬令牌）；请切到网页模式查看，或改用 Gmail 应用专用密码 / OAuth2 授权",
      status.as_u16()
    ));
  }
  if !text.contains("<feed") && !text.contains("<entry") {
    return Err(
      "Gmail 网页接口返回了非 Atom 内容（登录态可能已失效）；请切到网页模式重新登录，或改用 Gmail 应用专用密码 / OAuth2 授权"
        .to_string(),
    );
  }
  let mut out: Vec<MailSummary> = Vec::new();
  for block in text.split("<entry").skip(1) {
    let id = xml_tag_text(block, "id");
    let subject = xml_tag_text(block, "title");
    if id.is_empty() && subject.is_empty() {
      continue;
    }
    let uid = fnv32_u32(if id.is_empty() { subject.as_str() } else { id.as_str() }) & 0x7fff_ffff;
    let from_name = xml_tag_text(block, "name");
    let from_addr = xml_tag_text(block, "email");
    let modified = xml_tag_text(block, "modified");
    let issued = xml_tag_text(block, "issued");
    let date_raw = if modified.is_empty() { issued } else { modified };
    let date_ms = parse_date_ms(&date_raw).unwrap_or(0);
    let summary = xml_tag_text(block, "summary");
    let body = tidy_text(&strip_html(&summary));
    let code = extract_code(&format!("{subject}\n{body}")).unwrap_or_default();
    out.push(MailSummary {
      uid,
      from: if from_name.is_empty() { from_addr.clone() } else { from_name },
      from_addr,
      subject,
      date_ms,
      date_text: date_raw,
      body,
      code,
      unread: false,
      message_id: id,
      folder: "inbox".to_string(),
    });
  }
  Ok(out)
}

async fn fetch_summaries_web(acc: &MailAccount, _only_new: bool) -> Result<Vec<MailSummary>, String> {
  let fetched = if acc.provider == PROVIDER_GMAIL {
    let header = web_cookie_header(acc)?;
    gmail_web_fetch(acc, &header).await?
  } else {
    let (specs, header, _source) = outlook_web_cookie_context(acc)?;
    outlook_web_fetch(acc, &specs, &header).await?
  };
  let cached = load_cache(&acc.id);
  let mut merged: BTreeMap<u32, MailSummary> = BTreeMap::new();
  for mut m in fetched {
    if m.folder.is_empty() {
      m.folder = "inbox".to_string();
    }
    merged.insert(m.uid, m);
  }
  for mut m in cached {
    if m.folder.is_empty() {
      m.folder = "inbox".to_string();
    }
    merged.entry(m.uid).or_insert(m);
  }
  let mut list: Vec<MailSummary> = merged.into_values().collect();
  list.sort_by(|a, b| b.date_ms.cmp(&a.date_ms).then_with(|| b.uid.cmp(&a.uid)));
  list.truncate(CACHE_MAX);
  // V1.1.21（第 3 项）：服务端仍可能把已读过的邮件报成未读（IsRead=false）—— 用本机已读 UID 记录压回已读，绝不弹回未读。
  apply_local_read_uids(&acc.id, &mut list);
  save_cache(&acc.id, &list);
  Ok(list)
}

/// V1.1.20（第 7 项）：HTML 正文转义 —— 除 & < > 与换行外，把非 ASCII 字符写成数字实体（&#x4F60;），
/// 避免 Outlook 服务端把直接塞进去的 UTF-8 中文按 Latin-1 存成 `ä½ å¥½` 乱码。
fn html_escape(s: &str) -> String {
  let mut out = String::with_capacity(s.len() + 16);
  for c in s.chars() {
    match c {
      '&' => out.push_str("&amp;"),
      '<' => out.push_str("&lt;"),
      '>' => out.push_str("&gt;"),
      '\n' => out.push_str("<br>"),
      _ if (c as u32) >= 0x80 => out.push_str(&format!("&#x{:X};", c as u32)),
      _ => out.push(c),
    }
  }
  out
}

/// V1.1.18（C10）：写信附件（本地选中的文件已读成 base64），随 OWA CreateItem 的 Attachments 发出。
#[derive(Debug, Clone, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MailAttachmentInput {
  #[serde(default)]
  pub name: String,
  #[serde(default)]
  pub mime_type: String,
  #[serde(default)]
  pub data_base64: String,
}

fn guess_mime_from_name(name: &str) -> String {
  let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
  match ext.as_str() {
    "png" => "image/png",
    "jpg" | "jpeg" => "image/jpeg",
    "gif" => "image/gif",
    "webp" => "image/webp",
    "bmp" => "image/bmp",
    "pdf" => "application/pdf",
    "txt" => "text/plain",
    "md" => "text/markdown",
    "csv" => "text/csv",
    "doc" => "application/msword",
    "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    "xls" => "application/vnd.ms-excel",
    "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    "ppt" => "application/vnd.ms-powerpoint",
    "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    "zip" => "application/zip",
    "json" => "application/json",
    _ => "application/octet-stream",
  }
  .to_string()
}

async fn send_mail_web(
  acc: &MailAccount,
  to_addr: &str,
  subject: &str,
  body: &str,
  in_reply_to: Option<&str>,
  attachments: &[MailAttachmentInput],
) -> Result<(), String> {
  if acc.provider != PROVIDER_OUTLOOK {
    return Err(
      "当前是网页 Cookie 模式：Gmail 网页版发信需要 Gmail 内部反爬令牌，暂不能直接发送；请在网页模式内发信，或改用 Gmail 应用专用密码 / OAuth2 授权"
        .to_string(),
    );
  }
  let (specs, cookie, _source) = outlook_web_cookie_context(acc)?;
  // V1.1.18（C9）：发信前也对主题 / 正文做乱码修复（正常文字原样不变），确保 CreateItem 负载是正确 UTF-8。
  let subject = fix_mojibake(subject);
  let body = fix_mojibake(body);
  let client = http_client(acc, 30)?;
  let mut session = outlook_prepare_session(&client, acc, specs, cookie).await?;
  // V1.1.15：新版 OWA 发信改为单步 CreateItem + MessageDisposition: SendAndSaveCopy（云端点没有 SendItem），
  // 收件人用扁平对象 {Name, EmailAddress, RoutingType}（旧嵌套 EmailAddressWrapper 在新端点解析失败）。
  let mut msg = serde_json::json!({
    "__type": "Message:#Exchange",
    "ItemClass": "IPM.Note",
    "Subject": subject,
    "Body": {
      "__type": "BodyContentType:#Exchange",
      "BodyType": "HTML",
      "Value": html_escape(&body)
    },
    "ToRecipients": [
      { "Name": to_addr, "EmailAddress": to_addr, "RoutingType": "SMTP" }
    ]
  });
  if let Some(parent) = in_reply_to.map(str::trim).filter(|s| !s.is_empty()) {
    if let Some(obj) = msg.as_object_mut() {
      obj.insert("InReplyTo".to_string(), serde_json::Value::String(parent.to_string()));
      obj.insert("References".to_string(), serde_json::Value::String(parent.to_string()));
    }
  }
  // V1.1.18（C10）：附件直接带入 CreateItem 的 Attachments（EWS JSON FileAttachment），
  // 常见图片 / 文档附件随信一并发出（支持多发件箱保存）。
  if !attachments.is_empty() {
    let mut atts: Vec<serde_json::Value> = Vec::new();
    for att in attachments {
      let name = att.name.trim();
      let content = att.data_base64.trim();
      if name.is_empty() || content.is_empty() {
        continue;
      }
      let mime = if att.mime_type.trim().is_empty() {
        guess_mime_from_name(name)
      } else {
        att.mime_type.trim().to_string()
      };
      atts.push(serde_json::json!({
        "__type": "FileAttachment:#Exchange",
        "Name": name,
        "ContentType": mime,
        "Content": content,
      }));
    }
    if !atts.is_empty() {
      if let Some(obj) = msg.as_object_mut() {
        obj.insert("Attachments".to_string(), serde_json::Value::Array(atts));
      }
    }
  }
  let create_body = serde_json::json!({
    "__type": "CreateItemJsonRequest:#Exchange",
    "Header": owa_header_json(),
    "Body": {
      "__type": "CreateItemRequest:#Exchange",
      "MessageDisposition": "SendAndSaveCopy",
      "SavedItemFolderId": {
        "__type": "TargetFolderId:#Exchange",
        "BaseFolderId": { "__type": "DistinguishedFolderId:#Exchange", "Id": "sentitems" }
      },
      "Items": [ msg ]
    }
  });
  let created = outlook_service_call(&client, acc, &mut session, "CreateItem", &create_body).await?;
  let msgs = owa_response_messages(&created);
  let first = msgs.first().cloned().unwrap_or(serde_json::Value::Null);
  let class = first.get("ResponseClass").and_then(|x| x.as_str()).unwrap_or("");
  if class.eq_ignore_ascii_case("Error") {
    let msg_text = first.get("MessageText").and_then(|x| x.as_str()).unwrap_or("未知错误");
    return Err(format!("Outlook 网页发信失败：{msg_text}"));
  }
  Ok(())
}

// ---------------------------------------------------------------------------
// 连接测试 + 收信
// ---------------------------------------------------------------------------
pub async fn test_imap(acc: &MailAccount) -> Result<(), String> {
  if is_web_cookie_mode(acc) {
    return if acc.provider == PROVIDER_GMAIL {
      let header = web_cookie_header(acc)?;
      gmail_web_fetch(acc, &header).await.map(|_| ())
    } else {
      let (specs, header, _source) = outlook_web_cookie_context(acc)?;
      outlook_web_fetch(acc, &specs, &header).await.map(|_| ())
    };
  }
  let mut imap = Imap::open(acc).await?;
  let _ = imap.cmd("LOGOUT").await;
  Ok(())
}

async fn fetch_summaries(acc: &MailAccount, only_new: bool) -> Result<Vec<MailSummary>, String> {
  if is_web_cookie_mode(acc) {
    return fetch_summaries_web(acc, only_new).await;
  }
  let mut imap = Imap::open(acc).await?;
  let cached = load_cache(&acc.id);
  let cached_max = cached.iter().map(|m| m.uid).max().unwrap_or(0);
  let existed: std::collections::HashSet<u32> = cached.iter().map(|m| m.uid).collect();
  let (ok, resp) = imap.cmd("UID SEARCH ALL").await?;
  if !ok {
    let _ = imap.cmd("LOGOUT").await;
    return Err(format!("搜索邮件失败: {}", first_tag_line(&resp)));
  }
  let mut uids = parse_search_uids(&resp);
  if uids.is_empty() {
    let _ = imap.cmd("LOGOUT").await;
    return Ok(Vec::new());
  }
  let mut fetch_uids: Vec<u32> = Vec::new();
  if only_new && !cached.is_empty() {
    fetch_uids = uids.iter().cloned().filter(|u| !existed.contains(u)).rev().take(25).collect();
  } else {
    // 最近 30 封
    let total = uids.len().max(1) as u32;
    let start = total.saturating_sub(29).max(1);
    let last = *uids.last().unwrap();
    let (ok2, resp2) = imap.cmd(&format!("UID SEARCH UID {start}:{last}")).await?;
    let recent = if ok2 { parse_search_uids(&resp2) } else { uids.clone() };
    fetch_uids = recent.into_iter().rev().take(30).collect();
  }
  let mut fetched: Vec<MailSummary> = Vec::new();
  for uid in fetch_uids {
    let (ok, resp) = imap.cmd(&format!("UID FETCH {uid} (UID FLAGS BODY.PEEK[])")).await?;
    if !ok {
      continue;
    }
    let unread = !response_has_seen(&resp);
    if let Some(raw) = extract_literal(&resp) {
      let sum = parse_message(uid, &raw, unread);
      fetched.push(sum);
    }
  }
  let _ = imap.cmd("LOGOUT").await;
  let mut merged: BTreeMap<u32, MailSummary> = BTreeMap::new();
  for m in fetched {
    merged.insert(m.uid, m);
  }
  for m in cached {
    merged.entry(m.uid).or_insert(m);
  }
  let mut list: Vec<MailSummary> = merged.into_values().collect();
  list.sort_by(|a, b| b.uid.cmp(&a.uid));
  list.truncate(CACHE_MAX);
  // V1.1.21（第 3 项）：套用本机已读 UID 记录，防 IMAP 同步把已读邮件覆盖回未读。
  apply_local_read_uids(&acc.id, &mut list);
  save_cache(&acc.id, &list);
  let _ = cached_max;
  Ok(list)
}

/// V1.1.17（第 14 项）：启动期代理池 / 本地 sing-box 转发端口尚未就绪 —— 静默等待重试，不当作真报错。
pub fn is_transient_startup_error(err: &str) -> bool {
  let e = err.to_ascii_lowercase();
  err.contains("尚未就绪")
    || err.contains("转发端口未启动")
    || err.contains("端口未启动")
    || e.contains("connection refused")
    || (e.contains("sing-box") && (e.contains("端口") || e.contains("port") || e.contains("proxy")))
}

/// 刷新收件箱（兼容旧调用）：`only_new=true` 视作后台轮询。
pub async fn fetch_inbox(id: &str, only_new: bool) -> Result<FetchOutcome, String> {
  fetch_inbox_with_mode(id, only_new, only_new).await
}

/// V1.1.22（第 2 项）：刷新收件箱（带刷新模式）。
/// `background=true` 表示后台自动轮询 / 页面预热：在该邮箱本地已有已加载邮件摘要时，
/// 瞬断（非登录态过期）只记日志、不写 last_error（绝不把已有邮件列表盖成大红异常条）；
/// 手动点刷新（background=false）真失败，或登录态真过期（跳转登录页 / HTTP 401/403/440 / 需重新登录）才写红条。
pub async fn fetch_inbox_with_mode(id: &str, only_new: bool, background: bool) -> Result<FetchOutcome, String> {
  let acc = find_account(id).ok_or_else(|| "邮箱账号不存在".to_string())?;
  let before: std::collections::HashSet<u32> = load_cache(id).iter().map(|m| m.uid).collect();
  let list = match fetch_summaries(&acc, only_new && !before.is_empty()).await {
    Ok(l) => l,
    Err(err) => {
      // V1.1.17（第 14 项）：启动期 sing-box / 代理端口尚未就绪属于临时状态，不写入账号报错（不弹红条）
      // V1.1.22（第 2 项）：已有本地邮件摘要时，后台自动轮询 / 预热瞬断只记日志不盖红条；登录态真过期照常红条
      let login_expired = is_login_expired_error(&err);
      let transient_startup = is_transient_startup_error(&err);
      let suppress_red_bar = transient_startup || (!login_expired && background && !before.is_empty());
      if !suppress_red_bar {
        update_account(id, |a| {
          a.last_error = err.clone();
        });
      }
      crate::observability::log_event(
        if suppress_red_bar { "WARN" } else { "ERROR" },
        "mail",
        &format!(
          "刷新收件箱失败（{id}，background={background}，本地已有摘要={}，登录态过期={login_expired}，{}）：{err}",
          !before.is_empty(),
          if suppress_red_bar { "不盖红条只记日志" } else { "写入 last_error 显示红条" }
        ),
      );
      return Err(err);
    }
  };
  let new_items: Vec<MailSummary> = list.iter().filter(|m| !before.contains(&m.uid)).cloned().collect();
  let unread = list.iter().filter(|m| m.unread && m.folder != "sent").count() as i32;
  let last_uid = list.iter().map(|m| m.uid).max().unwrap_or(0);
  update_account(id, |a| {
    a.last_sync_at = now_ms();
    a.last_error.clear();
    a.connected = true;
    a.unread = unread;
    a.last_uid = last_uid;
  });
  Ok(FetchOutcome {
    summaries: list,
    new_items,
  })
}

// ---------------------------------------------------------------------------
// SMTP 发信
// ---------------------------------------------------------------------------
struct Smtp {
  io: BufReader<Stream>,
}

impl Smtp {
  async fn read_reply(&mut self) -> Result<(u16, String), String> {
    let mut all = String::new();
    let mut code = 0u16;
    loop {
      let line = self.read_line().await?;
      all.push_str(&line);
      if line.len() >= 3 {
        code = line[..3].parse::<u16>().unwrap_or(0);
        if line.as_bytes().get(3).map(|c| *c == b' ').unwrap_or(true) || line.len() <= 3 {
          break;
        }
      } else {
        break;
      }
    }
    Ok((code, all))
  }

  async fn read_line(&mut self) -> Result<String, String> {
    let mut buf: Vec<u8> = Vec::new();
    let n = tokio::time::timeout(Duration::from_secs(40), self.io.read_until(b'\n', &mut buf))
      .await
      .map_err(|_| "读取 SMTP 响应超时".to_string())?
      .map_err(|e| format!("读取 SMTP 响应失败: {e}"))?;
    if n == 0 {
      return Err("SMTP 服务器断开连接".to_string());
    }
    Ok(String::from_utf8_lossy(&buf).to_string())
  }

  async fn send(&mut self, text: &str) -> Result<(), String> {
    self.io.write_all(text.as_bytes()).await.map_err(|e| format!("写入 SMTP 失败: {e}"))?;
    self.io.flush().await.map_err(|e| format!("发送 SMTP 命令失败: {e}"))
  }

  async fn cmd(&mut self, line: &str, expect: u16) -> Result<String, String> {
    self.send(&format!("{line}\r\n")).await?;
    let (code, text) = self.read_reply().await?;
    if code != expect {
      return Err(format!("SMTP 命令 {line} 失败（{code}）: {}", text.trim().chars().take(160).collect::<String>()));
    }
    Ok(text)
  }
}

fn rfc2047_encode(s: &str) -> String {
  if s.is_ascii() && !s.contains("=?") {
    return s.to_string();
  }
  format!("=?UTF-8?B?{}?=", base64::engine::general_purpose::STANDARD.encode(s.as_bytes()))
}

pub async fn send_mail(
  id: &str,
  to: &str,
  subject: &str,
  body: &str,
  in_reply_to: Option<&str>,
  attachments: &[MailAttachmentInput],
) -> Result<(), String> {
  let acc = find_account(id).ok_or_else(|| "邮箱账号不存在".to_string())?;
  let to_addr = to.trim().to_string();
  if to_addr.is_empty() || !to_addr.contains('@') {
    return Err("请填写收件人邮箱地址".to_string());
  }
  if is_web_cookie_mode(&acc) {
    return send_mail_web(&acc, &to_addr, subject, body, in_reply_to, attachments).await;
  }
  if !attachments.is_empty() {
    return Err("附件发送目前仅支持 Outlook 网页（协议）邮箱模式".to_string());
  }
  let cfg = server_cfg(&acc);
  let tcp = open_tcp(&acc, &cfg.smtp_host, cfg.smtp_port).await?;
  let stream = if cfg.smtp_implicit_tls {
    Stream::Tls(Box::new(tls_connect(&cfg.smtp_host, tcp).await?))
  } else {
    Stream::Plain(tcp)
  };
  let mut smtp = Smtp {
    io: BufReader::new(stream),
  };
  let (code, text) = smtp.read_reply().await?;
  if code != 220 {
    return Err(format!("SMTP 欢迎语异常: {}", text.trim()));
  }
  let helo = acc.email.split('@').next().unwrap_or("alan").to_string();
  smtp.cmd(&format!("EHLO {helo}"), 250).await?;

  let mut smtp = smtp;
  if !cfg.smtp_implicit_tls {
    smtp.cmd("STARTTLS", 220).await?;
    let old = smtp.io.into_inner();
    let Stream::Plain(tcp) = old else {
      return Err("STARTTLS 状态异常".to_string());
    };
    let tls = tls_connect(&cfg.smtp_host, tcp).await?;
    smtp = Smtp {
      io: BufReader::new(Stream::Tls(Box::new(tls))),
    };
    smtp.cmd(&format!("EHLO {helo}"), 250).await?;
  }

  if acc.auth_kind == "password" {
    let sec = load_secret(&acc.id);
    let token = base64::engine::general_purpose::STANDARD.encode(format!("\x00{}\x00{}", acc.email, sec.app_password));
    smtp.cmd(&format!("AUTH PLAIN {token}"), 235).await?;
  } else {
    let access = refresh_access_token(&acc).await?;
    smtp.cmd(&format!("AUTH XOAUTH2 {}", xoauth2_b64(&acc.email, &access)), 235).await?;
  }
  smtp.cmd(&format!("MAIL FROM:<{}>", acc.email), 250).await?;
  smtp.cmd(&format!("RCPT TO:<{to_addr}>"), 250).await?;
  smtp.cmd("DATA", 354).await?;

  let date = chrono::Local::now().format("%a, %d %b %Y %H:%M:%S %z").to_string();
  let msg_id = format!("<{}.{}@alan.mail>", now_ms(), random_hex(4));
  let mut raw = String::new();
  raw.push_str(&format!("From: {}\r\n", rfc2047_encode(&acc.alias)));
  raw.push_str(&format!("To: <{to_addr}>\r\n"));
  raw.push_str(&format!("Subject: {}\r\n", rfc2047_encode(subject)));
  raw.push_str(&format!("Date: {date}\r\n"));
  raw.push_str(&format!("Message-ID: {msg_id}\r\n"));
  if let Some(parent) = in_reply_to.map(str::trim).filter(|s| !s.is_empty()) {
    raw.push_str(&format!("In-Reply-To: {parent}\r\nReferences: {parent}\r\n"));
  }
  raw.push_str("MIME-Version: 1.0\r\n");
  raw.push_str("Content-Type: text/plain; charset=\"utf-8\"\r\n");
  raw.push_str("Content-Transfer-Encoding: base64\r\n\r\n");
  let b64 = base64::engine::general_purpose::STANDARD.encode(body.replace("\r\n", "\n").replace('\n', "\r\n").as_bytes());
  for chunk in b64.as_bytes().chunks(76) {
    raw.push_str(std::str::from_utf8(chunk).unwrap_or(""));
    raw.push_str("\r\n");
  }
  // dot-stuffing + 结束符
  let stuffed: String = raw
    .split("\r\n")
    .map(|l| if l.starts_with('.') { format!(".{l}\r\n") } else { format!("{l}\r\n") })
    .collect();
  smtp.send(&stuffed).await?;
  smtp.cmd(".", 250).await?;
  let _ = smtp.send("QUIT\r\n").await;
  Ok(())
}

// ---------------------------------------------------------------------------
// 首次授权：独立 Moltskin 159 指纹大窗 + 该邮箱独立代理 → OAuth2 refresh_token
// ---------------------------------------------------------------------------
fn pkce_challenge(verifier: &str) -> String {
  use sha2::Digest;
  let mut hasher = sha2::Sha256::new();
  hasher.update(verifier.as_bytes());
  let digest = hasher.finalize();
  base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest)
}

pub fn build_oauth_url(acc: &MailAccount, redirect_uri: &str, state: &str, challenge: &str) -> Result<String, String> {
  let client_id = acc.client_id.trim();
  if client_id.is_empty() {
    return Err("请先填写该邮箱自己的 OAuth Client ID".to_string());
  }
  let (mut url, scope) = if acc.provider == PROVIDER_GMAIL {
    (url::Url::parse(GOOGLE_AUTH_URL).unwrap(), GOOGLE_SCOPE)
  } else {
    (url::Url::parse(MS_AUTH_URL).unwrap(), MS_SCOPE)
  };
  let mut qp = url.query_pairs_mut();
  if acc.provider == PROVIDER_GMAIL {
    qp.append_pair("access_type", "offline")
      .append_pair("prompt", "consent");
  }
  qp.append_pair("response_type", "code")
    .append_pair("client_id", client_id)
    .append_pair("redirect_uri", redirect_uri)
    .append_pair("scope", scope)
    .append_pair("state", state)
    .append_pair("code_challenge", challenge)
    .append_pair("code_challenge_method", "S256")
    .append_pair("login_hint", &acc.email);
  drop(qp);
  Ok(url.to_string())
}

/// 打开该邮箱自己的独立 Moltskin 159 指纹大窗（独立资料目录 + 独立 FP 种子 + 独立代理）并等待 OAuth 回调。
/// V1.1.23（第 5 项）：仅桌面端（compat-host）启用浏览器授权窗口；移动端纯协议零指纹浏览器。
#[cfg(feature = "compat-host")]
pub async fn oauth_login_flow(account_id: &str) -> Result<String, String> {
  let acc = find_account(account_id).ok_or_else(|| "邮箱账号不存在".to_string())?;
  if acc.client_id.trim().is_empty() {
    return Err("请先填写该邮箱自己的 OAuth Client ID".to_string());
  }
  let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
    .await
    .map_err(|e| format!("无法监听本地回调端口: {e}"))?;
  let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
  let redirect_uri = format!("http://127.0.0.1:{port}/");
  let verifier = format!("{}{}", random_hex(32), random_hex(16));
  let challenge = pkce_challenge(&verifier);
  let state = random_hex(16);
  let auth_url = build_oauth_url(&acc, &redirect_uri, &state, &challenge)?;
  mutate_secret(account_id, |s| {
    s.pending_verifier = verifier.clone();
    s.pending_redirect = redirect_uri.clone();
    s.pending_state = state.clone();
  })?;

  // 独立 Moltskin 159 指纹大窗（独立资料目录 account-mail-<id> + 独立种子 + 独立代理）
  let uuid_key = format!("mail-{account_id}");
  let profile = PathBuf::from(&acc.profile_dir);
  let _ = std::fs::create_dir_all(&profile);
  let proxy = ensure_effective_proxy_opt(&acc).await?;
  let opened = crate::fp_browser::open_url_with_kernel(&auth_url, Some(&uuid_key), Some(&profile), proxy.as_ref())?;
  if !opened {
    return Err("未找到 Moltskin 159 指纹内核，无法打开独立授权大窗；请先在「设置 → 电脑指纹内核」安装内核".to_string());
  }

  // 等待回调（最长 5 分钟）
  let deadline = tokio::time::Instant::now() + Duration::from_secs(300);
  let (code, returned_state) = loop {
    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
    if remaining.is_zero() {
      return Err("等待浏览器授权超时（5 分钟）".to_string());
    }
    let (mut sock, _) = match tokio::time::timeout(remaining, listener.accept()).await {
      Ok(Ok(pair)) => pair,
      Ok(Err(e)) => return Err(format!("接收授权回调失败: {e}")),
      Err(_) => return Err("等待浏览器授权超时（5 分钟）".to_string()),
    };
    let mut buf = vec![0u8; 8192];
    let n = tokio::time::timeout(Duration::from_secs(5), sock.read(&mut buf))
      .await
      .ok()
      .and_then(|r| r.ok())
      .unwrap_or(0);
    let req = String::from_utf8_lossy(&buf[..n]).to_string();
    let first = req.lines().next().unwrap_or("");
    let target = first.split_whitespace().nth(1).unwrap_or("");
    let parsed = url::Url::parse(&format!("http://127.0.0.1{target}")).ok();
    let cb_code = parsed.as_ref().and_then(|u| u.query_pairs().find(|(k, _)| k == "code").map(|(_, v)| v.to_string()));
    let cb_state = parsed.as_ref().and_then(|u| u.query_pairs().find(|(k, _)| k == "state").map(|(_, v)| v.to_string()));
    let cb_err = parsed.as_ref().and_then(|u| u.query_pairs().find(|(k, _)| k == "error").map(|(_, v)| v.to_string()));
    let body = if cb_code.is_some() {
      "<html><head><meta charset='utf-8'><title>授权完成</title></head><body style='font-family:sans-serif;padding:40px'><h2>授权完成 ✓</h2><p>可以关闭此窗口，回到 Alan 继续使用邮箱。</p></body></html>"
    } else {
      "<html><head><meta charset='utf-8'><title>授权未完成</title></head><body style='font-family:sans-serif;padding:40px'><h2>授权未完成</h2><p>请回到 Alan 查看提示后重试。</p></body></html>"
    };
    let resp = format!(
      "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
      body.len(),
      body
    );
    let _ = sock.write_all(resp.as_bytes()).await;
    let _ = sock.shutdown().await;
    if !target.starts_with("/?") && !target.starts_with("/?") && !target.contains("code=") && !target.contains("error=") && !target.starts_with("/favicon") {
      continue;
    }
    if let Some(err) = cb_err {
      return Err(format!("授权被拒绝或失败: {err}"));
    }
    if let Some(c) = cb_code {
      break (c, cb_state.unwrap_or_default());
    }
  };
  if !returned_state.is_empty() && returned_state != state {
    return Err("授权回调 state 校验失败，请重试".to_string());
  }
  finish_oauth_exchange(account_id, &code).await?;
  Ok("授权成功，已保存独立加密令牌并连接成功".to_string())
}

/// V1.1.23（第 5 项）：移动端不打开任何浏览器授权窗口（零指纹浏览器）。
#[cfg(not(feature = "compat-host"))]
pub async fn oauth_login_flow(_account_id: &str) -> Result<String, String> {
  Err("手机端为纯协议零浏览器：不支持浏览器授权窗口，请使用应用专用密码 / IMAP 凭据，或在电脑端登录后同步令牌到手机".to_string())
}

/// V1.1.10：取代理池某节点在当前 sing-box 运行时的本地转发地址（订阅节点也能用于邮箱浏览器 / IMAP 代理）。
pub fn pool_local_proxy_for_node(pool_id: &str, node_id: &str) -> Option<String> {
  crate::singbox_sidecar::get_pool_local_nodes(pool_id)
    .into_iter()
    .find(|n| n.node_id == node_id)
    .map(|n| n.url.to_string())
}

/// V1.1.11：拉起该邮箱专属 Moltskin 独立指纹浏览器窗口，打开干净的 Outlook / Gmail 网页入口，
/// 与所有 AI 账号（Hark / Muse / …）走完全同一条拉起链路 `fp_browser::launch_account_page`：
/// 同一套独立资料目录 / FP# 种子 / 代理（含绕过 TUN 参数与本地端口就绪等待）/ TZ 时区 / `--lang` /
/// 手机环境 / 统一窗口大小与多窗阶梯错开（native_window_placement）/ 界面样式偏好；
/// 窗口已在运行 → 直接置顶（与 AI 账号「打开 / 置顶浏览器窗口」一致，不重建、不丢登录态）。
/// 入口 URL：Outlook 直接用 https://outlook.live.com/mail/0/（不再走 login.live.com 旧 401 地址），
/// Gmail 直接用 https://mail.google.com/mail/u/0/。Cookie 持久化在该邮箱独立资料目录。
pub async fn open_web_login_window(account_id: &str) -> Result<bool, String> {
  #[cfg(not(feature = "compat-host"))]
  {
    let _ = account_id;
    return Err("手机端为纯协议零浏览器：不支持打开网页登录窗口，请使用应用专用密码 / IMAP 凭据，或在电脑端登录后同步令牌到手机".to_string());
  }
  #[cfg(feature = "compat-host")]
  {
  let acc = find_account(account_id).ok_or_else(|| "邮箱账号不存在".to_string())?;
  let url = web_entry_url(&acc);
  let uuid_key = browser_key_for(account_id);
  let profile = account_profile_dir(&acc);
  let _ = std::fs::create_dir_all(&profile);
  if crate::fp_browser::is_running(&uuid_key) {
    let _ = crate::fp_browser::focus_account_window(&uuid_key);
    return Ok(true);
  }
  let Some(chrome) = crate::fp_browser::resolve_chrome(&profile) else {
    return Err("未检测到 Moltskin 159.0.8154.59 指纹内核，请先到 设置 → 电脑指纹内核 安装内核".to_string());
  };
  match acc.browser_env.trim() {
    "mobile" => crate::fp_browser::set_temp_browser_env_override(&uuid_key, "mobile"),
    "desktop" => crate::fp_browser::set_temp_browser_env_override(&uuid_key, "desktop"),
    _ => {}
  }
  // V1.1.12（第 1 项）：动态解析当前生效代理（代理池按所选节点取当前 sing-box 本地端口，端口未就绪先等待；故障绝不静默直连）
  let proxy = ensure_effective_proxy_opt(&acc).await?;
  let tz = acc.timezone.trim().to_string();
  let lang = acc.lang.trim().to_string();
  let provider = if acc.provider == PROVIDER_GMAIL { "gmail" } else { "outlook" };
  let app = tauri::AppHandle::<tauri::Wry>::new();
  crate::fp_browser::launch_account_page(
    &app,
    &uuid_key,
    provider,
    &profile,
    proxy.as_ref(),
    url,
    &[],
    &chrome,
    false,
    false,
    false,
    if tz.is_empty() { None } else { Some(tz.as_str()) },
    if lang.is_empty() { None } else { Some(lang.as_str()) },
  )
  .await?;
  Ok(true)
  }
}

/// 用授权码换取 refresh_token / access_token，并做一次 IMAP 连接测试。
async fn finish_oauth_exchange(account_id: &str, code: &str) -> Result<(), String> {
  let acc = find_account(account_id).ok_or_else(|| "邮箱账号不存在".to_string())?;
  let sec = load_secret(account_id);
  let token_url = if acc.provider == PROVIDER_GMAIL { GOOGLE_TOKEN_URL } else { MS_TOKEN_URL };
  let mut form: Vec<(&str, String)> = vec![
    ("grant_type", "authorization_code".to_string()),
    ("code", code.to_string()),
    ("redirect_uri", sec.pending_redirect.clone()),
    ("client_id", acc.client_id.clone()),
    ("code_verifier", sec.pending_verifier.clone()),
  ];
  if !sec.client_secret.trim().is_empty() {
    form.push(("client_secret", sec.client_secret.trim().to_string()));
  }
  let client = http_client(&acc, 30)?;
  let body = form_encode(&form);
  let resp = client
    .post(token_url)
    .header("Content-Type", "application/x-www-form-urlencoded")
    .body(body)
    .send()
    .await
    .map_err(|e| format!("换取令牌请求失败: {e}"))?;
  let status = resp.status();
  let text = resp.text().await.unwrap_or_default();
  if !status.is_success() {
    let msg: String = text.chars().take(220).collect();
    return Err(format!("换取令牌失败（HTTP {}）：{}", status.as_u16(), msg));
  }
  let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("解析令牌响应失败: {e}"))?;
  let access = v.get("access_token").and_then(|x| x.as_str()).unwrap_or("").to_string();
  let refresh = v.get("refresh_token").and_then(|x| x.as_str()).unwrap_or("").to_string();
  if access.is_empty() {
    return Err("令牌响应缺少 access_token".to_string());
  }
  let expires_in = v.get("expires_in").and_then(|x| x.as_u64()).unwrap_or(3600);
  mutate_secret(account_id, |s| {
    s.access_token = access.clone();
    s.access_expires_at = now_ms() + expires_in * 1000;
    if !refresh.is_empty() {
      s.refresh_token = refresh.clone();
    }
    s.pending_verifier.clear();
    s.pending_redirect.clear();
    s.pending_state.clear();
  })?;
  if refresh.is_empty() && sec.refresh_token.is_empty() {
    return Err("授权响应没有返回 refresh_token（请在授权页同意离线访问后重试）".to_string());
  }
  update_account(account_id, |a| {
    a.auth_kind = "oauth".to_string();
    a.connected = false;
  });
  match test_imap(&find_account(account_id).unwrap()).await {
    Ok(()) => {
      update_account(account_id, |a| {
        a.connected = true;
        a.last_error.clear();
      });
      Ok(())
    }
    Err(err) => {
      update_account(account_id, |a| {
        a.last_error = err.clone();
      });
      Err(format!("令牌已保存，但 IMAP 连接测试失败：{err}"))
    }
  }
}

/// Gmail 兼容路径：2FA 应用专用密码（不经过 OAuth）。
pub async fn connect_with_app_password(account_id: &str, app_password: &str) -> Result<(), String> {
  let acc = find_account(account_id).ok_or_else(|| "邮箱账号不存在".to_string())?;
  if acc.provider != PROVIDER_GMAIL && acc.provider != "custom" {
    return Err("Outlook 已停用密码登录，请使用浏览器授权（OAuth2）".to_string());
  }
  let pwd: String = app_password.chars().filter(|c| !c.is_whitespace()).collect();
  if pwd.is_empty() {
    return Err("请填写 Gmail 2FA 应用专用密码（16 位）".to_string());
  }
  mutate_secret(account_id, |s| {
    s.app_password = pwd.clone();
  })?;
  update_account(account_id, |a| {
    a.auth_kind = "password".to_string();
  });
  let acc2 = find_account(account_id).unwrap();
  match test_imap(&acc2).await {
    Ok(()) => {
      update_account(account_id, |a| {
        a.connected = true;
        a.last_error.clear();
      });
      Ok(())
    }
    Err(err) => {
      update_account(account_id, |a| {
        a.connected = false;
        a.last_error = err.clone();
      });
      Err(format!("登录失败：{err}"))
    }
  }
}

// ---------------------------------------------------------------------------
// 系统通知 & 通用 HTTP 小工具（Cue 自定义头像 URL 等）
// ---------------------------------------------------------------------------
pub fn show_system_notification(title: &str, body: &str) {
  #[cfg(feature = "compat-host")]
  {
    use tauri_plugin_notification::NotificationExt;
    let app = tauri::AppHandle::<tauri::Wry>::new();
    let _ = app.notification().builder().title(title).body(body).show();
  }
  #[cfg(not(feature = "compat-host"))]
  {
    let _ = (title, body);
  }
}

pub async fn http_fetch_bytes(url: &str, proxy: Option<&str>) -> Result<Vec<u8>, String> {
  let mut builder = crate::platform::new_reqwest_client_builder()
    .connect_timeout(Duration::from_secs(10))
    .timeout(Duration::from_secs(20));
  if let Some(p) = proxy.map(str::trim).filter(|s| !s.is_empty()) {
    if let Ok(parsed) = url::Url::parse(p) {
      if let Ok(effective) = crate::proxy_bridge::resolve_local_http_proxy(&parsed) {
        if let Ok(proxy_obj) = reqwest::Proxy::all(effective.as_str()) {
          builder = builder.proxy(proxy_obj);
        }
      }
    }
  }
  let client = builder.build().map_err(|e| e.to_string())?;
  let resp = client.get(url).send().await.map_err(|e| format!("下载失败: {e}"))?;
  if !resp.status().is_success() {
    return Err(format!("下载失败（HTTP {}）", resp.status().as_u16()));
  }
  let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
  if bytes.len() > 4 * 1024 * 1024 {
    return Err("图片超过 4MB 限制".to_string());
  }
  Ok(bytes.to_vec())
}

// ---------------------------------------------------------------------------
// 单元测试（验证码提取）
// ---------------------------------------------------------------------------
#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn extracts_chinese_code() {
    assert_eq!(extract_code("您的验证码是 482913，10分钟内有效。").as_deref(), Some("482913"));
  }

  #[test]
  fn extracts_english_code() {
    assert_eq!(extract_code("Your verification code is 8062. Do not share it.").as_deref(), Some("8062"));
  }

  #[test]
  fn ignores_years() {
    assert_eq!(extract_code("会议定于 2026 年举行，请准时参加。"), None);
  }

  // ---------- V1.1.14：Outlook 网页 Cookie / canary 纯本地单测 ----------

  fn spec(name: &str, value: &str, domain: &str, path: &str, secure: bool) -> crate::platform::ImportedCookieSpec {
    crate::platform::ImportedCookieSpec {
      name: name.to_string(),
      value: value.to_string(),
      domain: domain.to_string(),
      path: path.to_string(),
      secure,
      http_only: true,
      same_site: Some("lax".to_string()),
      max_age_secs: Some(3600),
    }
  }

  #[test]
  fn merges_set_cookie_updates_and_additions() {
    let merged = merge_set_cookie_into_header(
      "a=1; X-OWA-CANARY=old",
      &[
        "X-OWA-CANARY=new-canary; Path=/; HttpOnly; Secure".to_string(),
        "c=4; Path=/owa".to_string(),
      ],
    );
    assert!(merged.contains("a=1"));
    assert!(merged.contains("X-OWA-CANARY=new-canary"));
    assert!(!merged.contains("old"));
    assert!(merged.contains("c=4"));
  }

  #[test]
  fn merges_set_cookie_deletions() {
    let merged = merge_set_cookie_into_header(
      "a=1; b=2",
      &["b=; Max-Age=0; Path=/".to_string()],
    );
    assert_eq!(merged, "a=1");
    let merged2 = merge_set_cookie_into_header(
      "a=1; b=2",
      &["b=gone; Expires=Thu, 01 Jan 1970 00:00:00 GMT".to_string()],
    );
    assert_eq!(merged2, "a=1");
  }

  #[test]
  fn picks_cookies_for_multi_urls_with_path_and_domain() {
    let specs = vec![
      spec("root", "r1", ".outlook.live.com", "/", true),
      spec("owa", "o1", "outlook.live.com", "/owa", true),
      spec("mailonly", "m1", "outlook.live.com", "/mail/0", true),
      spec("office", "f1", ".office.com", "/", true),
      spec("insecure", "i1", "outlook.live.com", "/", false),
    ];
    let svc = cookie_header_for_urls(&specs, &["https://outlook.live.com/owa/0/service.svc".to_string()]);
    assert!(svc.contains("root=r1"));
    assert!(svc.contains("owa=o1"));
    assert!(svc.contains("insecure=i1"));
    assert!(!svc.contains("mailonly"));
    assert!(!svc.contains("office"));

    let mail = cookie_header_for_urls(&specs, &["https://outlook.live.com/mail/0/".to_string()]);
    assert!(mail.contains("mailonly=m1"));
    assert!(!mail.contains("owa=o1"));
    assert!(mail.contains("root=r1"));

    let office = cookie_header_for_urls(&specs, &["https://outlook.office.com/owa/0/service.svc".to_string()]);
    assert!(office.contains("office=f1"));
    assert!(!office.contains("root=r1"));

    // http 不发送 secure Cookie
    let http = cookie_header_for_urls(&specs, &["http://outlook.live.com/".to_string()]);
    assert!(!http.contains("root=r1"));
  }

  #[test]
  fn prefers_more_specific_path_for_same_cookie_name() {
    let specs = vec![
      spec("X-OWA-CANARY", "generic", "outlook.live.com", "/", true),
      spec("X-OWA-CANARY", "specific", "outlook.live.com", "/owa/0", true),
    ];
    let h = cookie_header_for_urls(&specs, &["https://outlook.live.com/owa/0/service.svc".to_string()]);
    assert!(h.contains("X-OWA-CANARY=specific"));
    assert!(!h.contains("generic"));
  }

  #[test]
  fn extracts_canary_from_json_and_text() {
    let v: serde_json::Value = serde_json::json!({
      "Body": { "ResponseMessages": [{ "Canary": "abc-123" }] }
    });
    assert_eq!(find_canary_in_json(&v), "abc-123");
    assert_eq!(find_canary_in_text("<script>var x = {\"canary\":\"xyz-789\",\"a\":1};</script>"), "xyz-789");
    assert_eq!(find_canary_in_text("https://outlook.live.com/?X-OWA-CANARY=qp-001&x=1"), "qp-001");
    assert!(find_canary_in_text("<html>no token here</html>").is_empty());
  }

  #[test]
  fn detects_login_redirect_and_owa_origin() {
    assert!(is_login_host("login.live.com"));
    assert!(is_login_host("login.microsoftonline.com"));
    assert!(!is_login_host("outlook.live.com"));
    let u = url::Url::parse("https://outlook.live.com/mail/0/?culture=zh-cn").unwrap();
    assert_eq!(owa_origin_from_url(&u), "https://outlook.live.com");
    let u2 = url::Url::parse("https://outlook.office.com/mail/0/").unwrap();
    assert_eq!(owa_origin_from_url(&u2), "https://outlook.office.com");
    let u3 = url::Url::parse("https://login.live.com/ppsecure/post.srf").unwrap();
    assert_eq!(owa_origin_from_url(&u3), OUTLOOK_WEB_ORIGIN);
  }

  #[test]
  fn parses_set_cookie_deletion_flags() {
    let (n, v, del) = parse_set_cookie_line("X-OWA-CANARY=abc; Path=/; Secure; HttpOnly").unwrap();
    assert_eq!((n.as_str(), v.as_str(), del), ("X-OWA-CANARY", "abc", false));
    let (_n, _v, del2) = parse_set_cookie_line("foo=; Max-Age=0").unwrap();
    assert!(del2);
    assert!(parse_set_cookie_line("no-equals-sign").is_none());
  }

  // ---------- V1.1.17：严格验证码提取 + UTF-8 乱码修复 ----------

  #[test]
  fn v1117_code_ignores_email_and_plain_numbers() {
    let t = "Polar Bear <polarbear0013@outlook.com>\nRe: 1你好\n\nGood job —— 发自 iPhone\nUID 1775545840";
    assert_eq!(extract_code(t), None);
    let t2 = "From: Polar Bear <polarbear0013@outlook.com>\nSubject: Re: 1你好\n\nGood job";
    assert_eq!(extract_code(t2), None);
    assert_eq!(extract_code("订单号 12345678 已发货，快递 4321"), None);
  }

  #[test]
  fn v1117_code_requires_keyword_nearby() {
    assert_eq!(extract_code("您的验证码为 482913，5 分钟内有效。").as_deref(), Some("482913"));
    assert_eq!(extract_code("Your verification code is 8062. Do not share it.").as_deref(), Some("8062"));
    assert_eq!(extract_code("验证码：1234").as_deref(), Some("1234"));
    // 引用原文里的验证码不提取
    assert_eq!(extract_code("你好\n-------- 原始邮件 --------\n您的验证码是 482913"), None);
    // 关键词离得太远不提取
    let far = format!("验证码{}", "x".repeat(120)) + " 482913";
    assert_eq!(extract_code(&far), None);
  }

  #[test]
  fn v1117_repairs_utf8_latin1_mojibake() {
    let bad_subject = "1\u{e4}\u{bd}\u{a0}\u{e5}\u{a5}\u{bd}";
    assert_eq!(fix_mojibake(bad_subject), "1你好");
    let bad_sig = "\u{e5}\u{8f}\u{91}\u{e8}\u{87}\u{aa} iPhone";
    assert_eq!(fix_mojibake(bad_sig), "发自 iPhone");
    // 正常中文 / 英文不受影响
    assert_eq!(fix_mojibake("正常中文"), "正常中文");
    assert_eq!(fix_mojibake("hello"), "hello");
    assert_eq!(fix_mojibake("café résumé"), "café résumé");
  }

  #[test]
  fn v1119_fix_mojibake_span_repair_preserves_english_spaces() {
    // V1.1.19（第 1 项）：局部 span 修复，保留正常英文空格
    assert_eq!(fix_mojibake("1\u{e4}\u{bd}\u{a0}\u{e5}\u{a5}\u{bd}"), "1你好");
    assert_eq!(fix_mojibake("1\u{e4}\u{bd} \u{e5}\u{a5}\u{bd}"), "1你好");
    assert_eq!(
      fix_mojibake("Good job\u{e5}\u{8f}\u{91}\u{e8}\u{87}\u{aa} iPhone"),
      "Good job发自 iPhone"
    );
    // 用户 2027-01-02 真机截图样本（0x80..0x9F 控制字节被规范成空格）
    let sig = "\u{e5}  \u{e8} \u{aa}\u{e6}  \u{e7}   iPhone";
    assert_eq!(fix_mojibake(sig), "发自我的 iPhone");
    let body = "Good job\u{e5}  \u{e8} \u{aa}\u{e6}  \u{e7}   iPhone----------------- Original -----------------From: Polar Bear <polarbear0013@outlook.com>Date: Fri,Jan 1,2027 10:38 PMTo: 515110730@qq.com<515110730@qq.com>Subject: Re: 1\u{e4}\u{bd} \u{e5}\u{a5}\u{bd}";
    let fixed = fix_mojibake(body);
    assert_eq!(
      fixed,
      "Good job发自我的 iPhone----------------- Original -----------------From: Polar Bear <polarbear0013@outlook.com>Date: Fri,Jan 1,2027 10:38 PMTo: 515110730@qq.com<515110730@qq.com>Subject: Re: 1你好"
    );
    assert!(fixed.contains("Good job") && fixed.contains("Polar Bear") && fixed.contains("Subject: Re: 1你好"));
    // Windows-1252 特殊字符（‘ ‡ 等）混入同样还原
    assert_eq!(
      fix_mojibake("Good job\u{e5}\u{8f}\u{91}\u{e8}\u{87}\u{aa} iPhone"),
      "Good job发自 iPhone"
    );
    // 正常文字 / 重音拉丁文不变
    assert_eq!(fix_mojibake("正常中文"), "正常中文");
    assert_eq!(fix_mojibake("hello"), "hello");
    assert_eq!(fix_mojibake("café résumé"), "café résumé");
    assert_eq!(fix_mojibake("“hello” world"), "“hello” world");
  }

  #[test]
  fn v1117_decode_text_bytes_ignores_wrong_charset() {
    let bytes = "Subject: Re: 1你好 —— 发自 iPhone".as_bytes();
    let out = decode_text_bytes(bytes, "application/json; charset=iso-8859-1");
    assert_eq!(out, "Subject: Re: 1你好 —— 发自 iPhone");
    // 已经是 latin1 双重编码的文本（1ä½ å¥½）再修复
    let broken: String = "你好".as_bytes().iter().map(|&b| b as char).collect();
    assert_eq!(decode_text_bytes(format!("1{broken}").as_bytes(), "text/plain"), "1你好");
    // 真正的 windows-1252 文本不丢字
    assert_eq!(decode_text_bytes(&[b'c', b'a', b'f', 0xE9], "text/plain; charset=iso-8859-1"), "café");
  }

  #[test]
  fn v1120_mojibake_beam_search_and_html_order() {
    // V1.1.20（第 7 项）：发件箱回退样本（ä½ å¥½a / ä½ å¥½）与真实截图样本
    assert_eq!(fix_mojibake("ä½ å¥½a"), "你好a");
    assert_eq!(fix_mojibake("ä½ å¥½"), "你好");
    assert_eq!(fix_mojibake("1ä½ å¥½"), "1你好");
    let sig = "Good job\u{e5}  \u{e8} \u{aa}\u{e6}  \u{e7}   iPhone";
    assert_eq!(fix_mojibake(sig), "Good job发自我的 iPhone");
    let body = "Good job\u{e5}  \u{e8} \u{aa}\u{e6}  \u{e7}   iPhone...Subject: Re: 1\u{e4}\u{bd} \u{e5}\u{a5}\u{bd}";
    assert_eq!(
      fix_mojibake(body),
      "Good job发自我的 iPhone...Subject: Re: 1你好"
    );
    // HTML 实体解码（Outlook 正文里的命名实体）→ 再 fix_mojibake 还原成中文
    assert_eq!(decode_html_entities("&auml;&frac12;&nbsp;&aring;&yen;&frac12;"), "ä½ å¥½");
    assert_eq!(fix_mojibake(&decode_html_entities("&auml;&frac12;&nbsp;&aring;&yen;&frac12;")), "你好");
    assert_eq!(decode_html_entities("&#20320;&#x597D;a&nbsp;&amp;"), "你好 a &");
    // 真凶 1：必须先 strip_html 解实体 → 再 tidy_text → 再 fix_mojibake（旧顺序 fix 在前会被 &nbsp; / 标签劈成两截）
    let html = "<div>Good job&aring;&nbsp;&nbsp;&egrave;&nbsp;&ordf;&aelig;&nbsp;&nbsp;&ccedil;&nbsp;&nbsp;&nbsp;iPhone</div><div>Subject: 1&auml;&frac12;&nbsp;&aring;&yen;&frac12;a</div>";
    let once = fix_mojibake(&strip_html(html));
    let out = fix_mojibake(&tidy_text(&once));
    assert!(out.contains("Good job发自我的 iPhone"), "out={out}");
    assert!(out.contains("1你好a"), "out={out}");
    // 真机原始 HTML（UTF-8 中文被字节遍历成 Latin-1 形态，含 &nbsp;）同样还原
    let html2 = "<div>你好a</div>";
    let out2 = fix_mojibake(&tidy_text(&fix_mojibake(&strip_html(html2))));
    assert_eq!(out2, "你好a");
    // 发信 HTML 转义：非 ASCII 写成数字实体，避免 Outlook 存成乱码；再解回原文
    let esc = html_escape("你好a\n<hi>&");
    assert_eq!(esc, "&#x4F60;&#x597D;a<br>&lt;hi&gt;&amp;");
    assert_eq!(strip_html(&esc), "你好a<hi>&");
    // 正常文字 / 重音拉丁文不受影响
    assert_eq!(fix_mojibake("正常中文"), "正常中文");
    assert_eq!(fix_mojibake("café résumé"), "café résumé");
    assert_eq!(fix_mojibake("“hello” world"), "“hello” world");
  }
}
