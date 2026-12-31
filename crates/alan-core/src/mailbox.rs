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
  std::fs::read_to_string(cache_path(id))
    .ok()
    .and_then(|raw| serde_json::from_str::<Vec<MailSummary>>(&raw).ok())
    .unwrap_or_default()
}

fn save_cache(id: &str, list: &[MailSummary]) {
  let _ = std::fs::create_dir_all(base_dir().join("cache"));
  let trimmed: Vec<&MailSummary> = list.iter().take(CACHE_MAX).collect();
  if let Ok(text) = serde_json::to_string(&trimmed) {
    let _ = std::fs::write(cache_path(id), text);
  }
}

pub fn mark_read(id: &str, uid: u32) -> Vec<MailSummary> {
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
    let unread = list.iter().filter(|m| m.unread).count() as i32;
    update_account(id, |a| a.unread = unread);
  }
  list
}

pub fn set_all_read(id: &str) -> Vec<MailSummary> {
  let mut list = load_cache(id);
  for m in list.iter_mut() {
    m.unread = false;
  }
  save_cache(id, &list);
  update_account(id, |a| a.unread = 0);
  list
}

// ---------------------------------------------------------------------------
// 代理
// ---------------------------------------------------------------------------
fn proxy_url_opt(acc: &MailAccount) -> Option<url::Url> {
  let clean = acc.proxy_url.trim();
  if clean.is_empty() {
    return None;
  }
  url::Url::parse(clean).ok()
}

fn http_client(acc: &MailAccount, timeout_s: u64) -> Result<reqwest::Client, String> {
  let mut builder = crate::platform::new_reqwest_client_builder()
    .connect_timeout(Duration::from_secs(12))
    .timeout(Duration::from_secs(timeout_s));
  if let Some(p) = proxy_url_opt(acc) {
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
  let proxy = proxy_url_opt(acc);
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
    return Err("尚未完成授权登录（没有 refresh_token），请先点「浏览器授权（OAuth2）」".to_string());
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
  out
    .replace("&nbsp;", " ")
    .replace("&amp;", "&")
    .replace("&lt;", "<")
    .replace("&gt;", ">")
    .replace("&quot;", "\"")
    .replace("&#39;", "'")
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
  let subject = decode_rfc2047(&header_val(&headers, "subject"));
  let date_raw = header_val(&headers, "date");
  let date_ms = chrono::DateTime::parse_from_rfc2822(date_raw.trim())
    .map(|d| d.timestamp_millis().max(0) as u64)
    .unwrap_or(0);
  let message_id = header_val(&headers, "message-id").trim().to_string();
  let mut plain: Vec<String> = Vec::new();
  let mut html: Vec<String> = Vec::new();
  collect_text_parts(raw, 0, &mut plain, &mut html);
  let mut body = if !plain.is_empty() { plain.join("\n\n") } else { html.join("\n\n") };
  body = tidy_text(&body);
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
  }
}

// ---------------------------------------------------------------------------
// 验证码自动正则提取（纯手写，不引入 regex 依赖）
// ---------------------------------------------------------------------------
pub fn extract_code(text: &str) -> Option<String> {
  const KEYWORDS: &[&str] = &[
    "验证码", "校验码", "动态码", "确认码", "安全码", "登录码", "激活码", "一次性", "verification code",
    "security code", "code is", "your code", "one-time", "passcode", "otp", "pin code", "code:",
  ];
  let chars: Vec<char> = text.chars().collect();
  let lower: String = text.to_lowercase();
  let lower_chars: Vec<char> = lower.chars().collect();
  let is_digit = |c: char| c.is_ascii_digit();

  // 收集所有 4–8 位纯数字片段
  let mut candidates: Vec<(usize, String)> = Vec::new();
  let mut i = 0;
  while i < chars.len() {
    if is_digit(chars[i]) {
      let start = i;
      while i < chars.len() && is_digit(chars[i]) {
        i += 1;
      }
      let len = i - start;
      if (4..=8).contains(&len) {
        let before = if start > 0 { chars[start - 1] } else { ' ' };
        let after = if i < chars.len() { chars[i] } else { ' ' };
        let glued = matches!(before, '-' | '/' | '.' | ':' | '#' | '¥' | '$') || matches!(after, '-' | '/' | '.' | '%');
        if !glued {
          let s: String = chars[start..i].iter().collect();
          candidates.push((start, s));
        }
      }
    } else {
      i += 1;
    }
  }
  if candidates.is_empty() {
    return None;
  }
  // 1) 靠近关键词的候选优先（窗口 48 字符）
  let mut best: Option<(usize, String)> = None;
  for (pos, cand) in &candidates {
    let lo = pos.saturating_sub(48);
    let hi = (*pos + cand.chars().count() + 48).min(lower_chars.len());
    let window: String = lower_chars[lo..hi].iter().collect();
    if KEYWORDS.iter().any(|k| window.contains(k)) {
      let dist = KEYWORDS
        .iter()
        .filter_map(|k| window.find(k))
        .map(|p| p.abs_diff(48.min(*pos - lo)))
        .min()
        .unwrap_or(999);
      let better = match &best {
        Some((bd, _)) => dist < *bd,
        None => true,
      };
      if better {
        best = Some((dist, cand.clone()));
      }
    }
  }
  if let Some((_, code)) = best {
    return Some(code);
  }
  // 2) 没有关键词 → 取文本中第一个 6 位（或 4–8 位）数字
  candidates
    .iter()
    .find(|(_, c)| c.len() == 6)
    .or_else(|| candidates.first())
    .map(|(_, c)| c.clone())
}

// ---------------------------------------------------------------------------
// 连接测试 + 收信
// ---------------------------------------------------------------------------
pub async fn test_imap(acc: &MailAccount) -> Result<(), String> {
  let mut imap = Imap::open(acc).await?;
  let _ = imap.cmd("LOGOUT").await;
  Ok(())
}

async fn fetch_summaries(acc: &MailAccount, only_new: bool) -> Result<Vec<MailSummary>, String> {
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
  save_cache(&acc.id, &list);
  let _ = cached_max;
  Ok(list)
}

/// 刷新收件箱：拉取最新邮件并更新本地缓存；返回 summaries（最新在前）与本次新增的邮件。
pub async fn fetch_inbox(id: &str, only_new: bool) -> Result<FetchOutcome, String> {
  let acc = find_account(id).ok_or_else(|| "邮箱账号不存在".to_string())?;
  let before: std::collections::HashSet<u32> = load_cache(id).iter().map(|m| m.uid).collect();
  let list = match fetch_summaries(&acc, only_new && !before.is_empty()).await {
    Ok(l) => l,
    Err(err) => {
      update_account(id, |a| {
        a.last_error = err.clone();
      });
      return Err(err);
    }
  };
  let new_items: Vec<MailSummary> = list.iter().filter(|m| !before.contains(&m.uid)).cloned().collect();
  let unread = list.iter().filter(|m| m.unread).count() as i32;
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
) -> Result<(), String> {
  let acc = find_account(id).ok_or_else(|| "邮箱账号不存在".to_string())?;
  let to_addr = to.trim().to_string();
  if to_addr.is_empty() || !to_addr.contains('@') {
    return Err("请填写收件人邮箱地址".to_string());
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
  let proxy = proxy_url_opt(&acc);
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

/// V1.1.10：取代理池某节点在当前 sing-box 运行时的本地转发地址（订阅节点也能用于邮箱浏览器 / IMAP 代理）。
pub fn pool_local_proxy_for_node(pool_id: &str, node_id: &str) -> Option<String> {
  crate::singbox_sidecar::get_pool_local_nodes(pool_id)
    .into_iter()
    .find(|n| n.node_id == node_id)
    .map(|n| n.url.to_string())
}

/// V1.1.10：统一新增邮箱后自动拉起该邮箱专属 Moltskin 独立指纹浏览器窗口，打开 Outlook / Gmail 网页登录页，
/// 用户登录后 Cookie 自动持久化在该邮箱独立资料目录（account-mail-<id>），与所有 AI 账号完全同一套指纹隔离。
pub fn open_web_login_window(account_id: &str) -> Result<bool, String> {
  let acc = find_account(account_id).ok_or_else(|| "邮箱账号不存在".to_string())?;
  let url = if acc.provider == PROVIDER_GMAIL {
    "https://accounts.google.com/ServiceLogin?service=mail&continue=https%3A%2F%2Fmail.google.com%2Fmail%2F"
  } else {
    "https://login.live.com/login.srf?wa=wsignin1.0&rpsnv=13&rver=7.0.6737.0&wp=MBI_SSL&wreply=https%3A%2F%2Foutlook.live.com%2Fmail%2F0%2F&lc=2052&id=64855&mkt=zh-CN&cbc=0&bk=1&uaid="
  };
  let uuid_key = format!("mail-{account_id}");
  let profile = PathBuf::from(&acc.profile_dir);
  let _ = std::fs::create_dir_all(&profile);
  let proxy = proxy_url_opt(&acc);
  crate::fp_browser::open_url_with_kernel(url, Some(&uuid_key), Some(&profile), proxy.as_ref())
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
  use tauri_plugin_notification::NotificationExt;
  let app = tauri::AppHandle::<tauri::Wry>::new();
  let _ = app.notification().builder().title(title).body(body).show();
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
}
