use crate::storage::GroupMediaAttachment;
use base64::Engine as _;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

// v34（修改协议聊天机器人特征）：原硬编码的 `CHROME_UA`（Mac Chrome 136）已删除。
// 各协议端改用 `crate::fp_browser::protocol_chrome_ua()` —— 它只读探测本机指纹内核的真实 Chromium
// 主版本（如 159）并生成一致的 Windows Chrome UA；配套的 `sec-ch-ua*` 头用
// `crate::fp_browser::insert_protocol_chrome_headers(&mut headers)` 写入。

// ---------- v34：请求节奏随机化（轻量抖动；供各协议模块与轮询/重试循环共用） ----------

/// v34：在 `[min_ms, max_ms]` 之间均匀随机取一个毫秒数（`max_ms < min_ms` 时自动交换）。
pub fn jitter_ms(min_ms: u64, max_ms: u64) -> u64 {
  use rand::Rng as _;
  let (a, b) = if max_ms >= min_ms {
    (min_ms, max_ms)
  } else {
    (max_ms, min_ms)
  };
  if a == b {
    return a;
  }
  rand::thread_rng().gen_range(a..=b)
}

/// v34：围绕基准值 `base_ms` 做 ±`spread_ms` 的随机浮动（下限夹到 0）。
pub fn jitter_around_ms(base_ms: u64, spread_ms: u64) -> u64 {
  let lo = base_ms.saturating_sub(spread_ms);
  let hi = base_ms.saturating_add(spread_ms);
  jitter_ms(lo, hi)
}

/// v34：把固定间隔换成带随机浮动的 Duration（±`spread_ms`）。
pub fn jittered_duration(base_ms: u64, spread_ms: u64) -> Duration {
  Duration::from_millis(jitter_around_ms(base_ms, spread_ms))
}

/// v34：把固定毫秒数换成带随机浮动的毫秒数（±`spread_ms`）。
pub fn jittered_ms(base_ms: u64, spread_ms: u64) -> u64 {
  jitter_around_ms(base_ms, spread_ms)
}

/// v34：随机 sleep `[min_ms, max_ms]`（多步请求之间的随机微停顿）。
pub async fn jitter_sleep(min_ms: u64, max_ms: u64) {
  tokio::time::sleep(Duration::from_millis(jitter_ms(min_ms, max_ms))).await;
}

/// v34：多步刷新/聊天步骤之间的轻量停顿（默认 100–400ms，不拖慢正常聊天首字响应）。
pub async fn step_jitter() {
  jitter_sleep(100, 400).await;
}

/// v34：Cue 刷新接口之间的随机抖动（150–550ms）。
pub async fn cue_step_jitter() {
  jitter_sleep(150, 550).await;
}

/// v34：多账号批量初始化/刷新时按序号错峰（第 0 个不等；之后每个再叠加 60–220ms 随机微延迟），
/// 避免同一毫秒并发打到同一平台。
pub async fn stagger_account_delay(index: usize) {
  if index == 0 {
    return;
  }
  jitter_sleep(60, 220).await;
}

/// v34：抖动后的重试/轮询间隔（带 ±20% 浮动，最小 50ms 保持可用性）。
pub fn poll_interval_jittered(base_ms: u64) -> Duration {
  let spread = (base_ms / 5).max(25);
  Duration::from_millis(jitter_around_ms(base_ms, spread).max(50))
}

static PROTOCOL_CLIENT_CACHE: OnceLock<Mutex<HashMap<(String, u64), reqwest::Client>>> = OnceLock::new();

pub type SubmissionCheckpoint<'a, Receipt> =
  &'a (dyn Fn(Receipt) -> futures_util::future::BoxFuture<'a, Result<(), String>> + Send + Sync);

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectUploadAttachment {
  pub name: String,
  pub mime_type: String,
  #[serde(default)]
  pub data_base64: String,
  #[serde(default)]
  pub size: usize,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub local_path: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub extracted_text: Option<String>,
}

#[derive(Debug)]
pub enum ProtocolOutcome<T> {
  Ok(T),
  NeedsAuth(String),
  NeedsApproval {
    partial_text: String,
    thread_url: Option<String>,
    approval: crate::storage::DirectApprovalRequest,
  },
  FallbackWebView(String),
}

#[derive(Debug, Clone)]
pub struct ProtocolReply {
  pub text: String,
  pub media: Vec<GroupMediaAttachment>,
  pub thread_url: Option<String>,
}

/// v39.7：协议聊天「消息已成功送达服务端，但后续轮询/流式拉取为空或超时」时的统一正常回复。
/// 不再走 FallbackWebView（前端会标红「发送失败」并触发网页兜底），而是按正常回复落盘。
pub const DELIVERED_NO_REPLY_TEXT: &str = "收到，主人";

/// v39.7：构造「已送达但无回复」的正常 ProtocolOutcome::Ok 回复。
pub fn delivered_no_reply(thread_url: Option<String>) -> ProtocolOutcome<ProtocolReply> {
  ProtocolOutcome::Ok(ProtocolReply {
    text: DELIVERED_NO_REPLY_TEXT.to_string(),
    media: Vec::new(),
    thread_url,
  })
}

/// v39.7：判断错误文案是否为本机环回代理端口拒连（Connection refused / os error 61）。
pub fn looks_like_local_proxy_refused(msg: &str) -> bool {
  let low = msg.to_ascii_lowercase();
  low.contains("connection refused") || low.contains("os error 61")
}

/// v39.7：提取本机环回代理 URL 的端口（127.0.0.1 / localhost / ::1）。
pub fn loopback_proxy_port(proxy: &url::Url) -> Option<u16> {
  let host = proxy.host_str()?.trim_matches(['[', ']']).to_ascii_lowercase();
  if !matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1") {
    return None;
  }
  proxy.port_or_known_default()
}

/// v39.7：该本机端口是否属于内置 sing-box（运行时池/中转/链式）或代理池本地路由监听端口。
pub fn is_internal_local_proxy_port(port: u16) -> bool {
  crate::proxy_bridge::is_pool_route_port(port) || crate::singbox_sidecar::runtime_owns_local_port(port)
}

/// v39.7：针对本机代理端口拒连的清晰提示——内置 sing-box 端口自动唤醒中；外部端口（如 7897）未开启时明确标出端口号。
pub fn decorate_local_proxy_refused_message(proxy_url: Option<&url::Url>, msg: String) -> String {
  if !looks_like_local_proxy_refused(&msg) {
    return msg;
  }
  let Some(proxy) = proxy_url else {
    return msg;
  };
  let Some(port) = loopback_proxy_port(proxy) else {
    return msg;
  };
  if is_internal_local_proxy_port(port) {
    format!("{msg}（本机内置 sing-box 代理端口 {port} 暂时不可用，已自动尝试重建并唤醒，请直接重试）")
  } else {
    format!(
      "本机代理端口 127.0.0.1:{port} 未开启（Connection refused）：请先启动对应的代理软件（如 Clash / 小火箭），或在账号设置里改用内置代理池。（原始错误：{msg}）"
    )
  }
}

pub fn build_fresh_protocol_http_client(
  proxy_url: Option<&url::Url>,
  timeout_secs: u64,
) -> Result<reqwest::Client, String> {
  let is_dynamic = proxy_url.is_some_and(crate::proxy_bridge::is_dynamic_rotating_proxy);
  let connect_timeout_secs = timeout_secs.clamp(8, 18);
  let mut builder = crate::platform::new_reqwest_client_builder_with_alpn(true)
    .http1_only()
    .tcp_nodelay(true)
    .user_agent(crate::fp_browser::protocol_chrome_ua())
    .connect_timeout(Duration::from_secs(connect_timeout_secs))
    .timeout(Duration::from_secs(timeout_secs));
  if is_dynamic {
    builder = builder.pool_max_idle_per_host(0);
  } else {
    builder = builder
      .pool_idle_timeout(Duration::from_secs(60))
      .pool_max_idle_per_host(2)
      .tcp_keepalive(Duration::from_secs(30));
  }

  if let Some(upstream) = proxy_url {
    let effective = crate::proxy_bridge::resolve_local_http_proxy(upstream)?;
    let proxy = reqwest::Proxy::all(effective.as_str())
      .map_err(|e| format!("构造协议代理失败: {e}"))?;
    builder = builder.proxy(proxy);
  }

  builder
    .build()
    .map_err(|e| format!("初始化协议 HTTP 客户端失败: {e}"))
}

pub fn build_fresh_http1_protocol_client(
  proxy_url: Option<&url::Url>,
  timeout_secs: u64,
) -> Result<reqwest::Client, String> {
  let connect_timeout_secs = timeout_secs.clamp(8, 18);
  let mut builder = crate::platform::new_reqwest_client_builder_with_alpn(true)
    .user_agent(crate::fp_browser::protocol_chrome_ua())
    .http1_only()
    .tcp_nodelay(true)
    .pool_max_idle_per_host(0)
    .connect_timeout(Duration::from_secs(connect_timeout_secs))
    .timeout(Duration::from_secs(timeout_secs));
  if let Some(upstream) = proxy_url {
    let effective = crate::proxy_bridge::resolve_local_http_proxy(upstream)?;
    let proxy = reqwest::Proxy::all(effective.as_str())
      .map_err(|e| format!("构造协议代理失败: {e}"))?;
    builder = builder.proxy(proxy);
  }
  builder
    .build()
    .map_err(|e| format!("初始化 HTTP/1.1 协议客户端失败: {e}"))
}

/// v36：SSE / 长连接专用 HTTP 客户端（无总超时，只保留连接超时与单次读取超时）。
/// 供 Pickle 账号级 `GET /api/events` 实时流使用；按账号创建独立连接池，绝不跨号共用。
pub fn build_fresh_protocol_stream_client(
  proxy_url: Option<&url::Url>,
) -> Result<reqwest::Client, String> {
  let mut builder = crate::platform::new_reqwest_client_builder_with_alpn(true)
    .user_agent(crate::fp_browser::protocol_chrome_ua())
    .http1_only()
    .tcp_nodelay(true)
    .pool_max_idle_per_host(0)
    .connect_timeout(Duration::from_secs(15))
    .read_timeout(Duration::from_secs(65));
  if let Some(upstream) = proxy_url {
    let effective = crate::proxy_bridge::resolve_local_http_proxy(upstream)?;
    let proxy = reqwest::Proxy::all(effective.as_str())
      .map_err(|e| format!("构造协议代理失败: {e}"))?;
    builder = builder.proxy(proxy);
  }
  builder
    .build()
    .map_err(|e| format!("初始化协议实时流客户端失败: {e}"))
}

pub fn is_pre_send_connect_or_tls_chain(chain: &str, is_connect: bool) -> bool {
  if is_connect {
    return true;
  }
  let low = chain.to_ascii_lowercase();
  [
    "tls",
    "ssl",
    "handshake",
    "proxy connect",
    "tunnel",
    "connection refused",
    "dns error",
    "certificate",
  ]
  .iter()
  .any(|kw| low.contains(kw))
}

pub fn is_pre_send_connect_or_tls_error(err: &reqwest::Error) -> bool {
  let chain = format_reqwest_error(err);
  is_pre_send_connect_or_tls_chain(&chain, err.is_connect())
}

pub fn is_retryable_transport_or_tls_chain(chain: &str, is_connect: bool, is_timeout: bool, _is_request: bool, is_body: bool) -> bool {
  if is_connect || is_timeout || is_body {
    return true;
  }
  let low = chain.to_ascii_lowercase();
  [
    "tls",
    "ssl",
    "handshake",
    "unexpected eof",
    "eof",
    "connection reset",
    "broken pipe",
    "http2",
    "goaway",
    "connection closed",
    "channel closed",
    "proxy connect",
    "tunnel",
    "connection refused",
    "dns error",
  ]
  .iter()
  .any(|kw| low.contains(kw))
}

pub fn is_retryable_transport_or_tls_error(err: &reqwest::Error) -> bool {
  let chain = format_reqwest_error(err);
  is_retryable_transport_or_tls_chain(
    &chain,
    err.is_connect(),
    err.is_timeout(),
    err.is_request(),
    err.is_body(),
  )
}

pub fn is_transient_pre_send_error_message(msg: &str) -> bool {
  let low = msg.to_ascii_lowercase();
  [
    "连接超时",
    "timed out",
    "timeout",
    "broken pipe",
    "connection reset",
    "unexpected eof",
    "代理隧道",
    "代理池",
    "proxy connect",
    "tunnel",
    "502 bad gateway",
    "503 service",
    "504 gateway",
    "http 502",
    "http 503",
    "http 504",
    "http 429",
    "tls",
    "handshake",
    "connection closed",
    "channel closed",
    "connection refused",
    "dns error",
  ]
  .iter()
  .any(|kw| low.contains(kw))
}

pub fn evict_protocol_http_client(proxy_url: Option<&url::Url>) {
  let Some(cache) = PROTOCOL_CLIENT_CACHE.get() else {
    return;
  };
  let Ok(mut guard) = cache.lock() else {
    return;
  };
  if let Some(upstream) = proxy_url {
    let effective = crate::proxy_bridge::resolve_local_http_proxy(upstream).ok();
    guard.retain(|(k, _), _| {
      k != upstream.as_str() && effective.as_ref().is_none_or(|e| k != e.as_str())
    });
  } else {
    guard.retain(|(k, _), _| !k.is_empty());
  }
}

pub fn evict_protocol_http_client_by_local_url(local_url: &str) {
  let Some(cache) = PROTOCOL_CLIENT_CACHE.get() else {
    return;
  };
  let Ok(mut guard) = cache.lock() else {
    return;
  };
  guard.retain(|(k, _), _| k != local_url);
}

pub fn classify_transport_hint(chain: &str, is_timeout: bool, is_connect: bool) -> Option<&'static str> {
  let lower = chain.to_ascii_lowercase();
  if lower.contains("503") || lower.contains("tunnel") {
    Some("代理隧道不可用，请检查账号代理或系统代理节点")
  } else if lower.contains("407") {
    Some("代理认证失败 (HTTP 407)")
  } else if is_timeout || lower.contains("timed out") || lower.contains("timeout") {
    Some("连接超时")
  } else if is_connect {
    Some("网络连接失败，请检查代理或网络")
  } else {
    None
  }
}

pub fn format_reqwest_error(err: &reqwest::Error) -> String {
  use std::error::Error as _;
  let mut parts = vec![err.to_string()];
  let mut cur = err.source();
  while let Some(src) = cur {
    let s = src.to_string();
    if !parts.last().is_some_and(|p| p == &s) {
      parts.push(s);
    }
    cur = src.source();
  }
  let chain = parts.join(": ");
  match classify_transport_hint(&chain, err.is_timeout(), err.is_connect()) {
    Some(hint) => format!("{hint} ({chain})"),
    None => chain,
  }
}

pub fn build_protocol_http_client(
  proxy_url: Option<&url::Url>,
  timeout_secs: u64,
) -> Result<reqwest::Client, String> {
  let Some(upstream) = proxy_url else {
    return build_fresh_protocol_http_client(None, timeout_secs);
  };
  if crate::proxy_bridge::is_dynamic_rotating_proxy(upstream) {
    return build_fresh_protocol_http_client(Some(upstream), timeout_secs);
  }
  let effective = crate::proxy_bridge::resolve_local_http_proxy(upstream)?;
  let cache_key = (effective.as_str().to_string(), timeout_secs);
  let cache = PROTOCOL_CLIENT_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
  if let Ok(guard) = cache.lock() {
    if let Some(existing) = guard.get(&cache_key) {
      return Ok(existing.clone());
    }
  }

  let built = build_fresh_protocol_http_client(Some(upstream), timeout_secs)?;
  if let Ok(mut guard) = cache.lock() {
    // V1.1.22（第 3 项）：同一出站代理（同一账号出口）只保留最新一份连接池，插入新 (key,new_hash) 时淘汰旧的 (key,old_hash)
    guard.retain(|(k, _), _| k != &cache_key.0);
    // 整体封顶 ≤ 64 条：超限先淘汰一半旧项，绝不无限增长
    if guard.len() >= 64 {
      let victims: Vec<(String, u64)> = guard.keys().take(32).cloned().collect();
      for key in victims {
        guard.remove(&key);
      }
    }
    guard.insert(cache_key, built.clone());
  }
  Ok(built)
}

// ---------- v23：协议 Cookie 归属登记 + Cloudflare/WAF 403 识别 + 隐藏 148 内核页面代发兜底 ----------

/// 协议 Cookie 请求头 → 账号 UUID 的登记表。只保存最近使用的少量映射，用于在协议请求被
/// Cloudflare/WAF 403（或被误判 401）时找到对应账号的指纹浏览器页面代为发送同源 fetch。
static PROTOCOL_COOKIE_OWNERS: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();

pub fn register_protocol_cookie_owner(cookie_header: &str, uuid: &str) {
  let key = cookie_header.trim();
  let clean = uuid.trim();
  if key.is_empty() || clean.is_empty() {
    return;
  }
  let map = PROTOCOL_COOKIE_OWNERS.get_or_init(|| Mutex::new(HashMap::new()));
  if let Ok(mut guard) = map.lock() {
    if guard.len() > 256 {
      guard.clear();
    }
    guard.insert(key.to_string(), clean.to_string());
  }
}

pub fn lookup_protocol_account_uuid(cookie_header: &str) -> Option<String> {
  let key = cookie_header.trim();
  if key.is_empty() {
    return None;
  }
  let map = PROTOCOL_COOKIE_OWNERS.get()?;
  let guard = map.lock().ok()?;
  guard.get(key).cloned()
}

/// 粗判一段 Cookie 请求头里是否包含认证类 Cookie（session/token/auth/__Secure-/__Host- 等）。
/// 仅用于防止“只同步到 __cf_bm 之类的噪声 Cookie 就把已有登录态覆盖”的兜底判断。
pub fn cookie_header_has_auth(header: &str) -> bool {
  header.split(';').any(|pair| {
    let name = pair.split('=').next().unwrap_or("").trim();
    let value = pair.split_once('=').map(|(_, v)| v.trim()).unwrap_or("");
    !name.is_empty() && !value.is_empty() && crate::platform::is_auth_cookie_name(name)
  })
}

/// 判断 403 是否为 Cloudflare / WAF 拦截页（而非账号登录失效）。
pub fn looks_like_cloudflare_block(status: u16, headers: &reqwest::header::HeaderMap, body: &[u8]) -> bool {
  if status != 403 {
    return false;
  }
  if headers.get("cf-mitigated").is_some() {
    return true;
  }
  let server_cf = headers
    .get(reqwest::header::SERVER)
    .and_then(|v| v.to_str().ok())
    .map(|s| s.to_ascii_lowercase().contains("cloudflare"))
    .unwrap_or(false);
  let text = String::from_utf8_lossy(&body[..body.len().min(4096)]).to_ascii_lowercase();
  server_cf
    || text.contains("just a moment")
    || text.contains("attention required")
    || text.contains("cf-chl")
    || text.contains("cloudflare")
    || text.contains("challenge-platform")
    || text.trim_start().starts_with('<')
}

#[derive(Debug, Clone)]
pub struct BrowserFetchResponse {
  pub status: u16,
  pub headers: reqwest::header::HeaderMap,
  pub body: Vec<u8>,
}

impl BrowserFetchResponse {
  pub fn text_lossy(&self) -> String {
    String::from_utf8_lossy(&self.body).to_string()
  }
  pub fn is_success(&self) -> bool {
    (200..300).contains(&self.status)
  }
}

/// v23：让该 Cookie 所属账号的隐藏 fingerprint-chromium 页面（真实 148 内核网络栈 + 页面自身 Cookie）
/// 同源代发一次 HTTP 请求，用于绕过 Cloudflare 对 Rust HTTP 客户端 TLS 指纹的 403 拦截。
/// 仅在账号处于协议模式（窗口隐藏）时才会拉起/复用内核，绝不打断正在网页模式显示的窗口。
pub async fn browser_fetch_fallback(
  cookie_header: &str,
  method: &str,
  url: &str,
  headers: &reqwest::header::HeaderMap,
  body: Option<&[u8]>,
) -> Result<BrowserFetchResponse, String> {
  let uuid = lookup_protocol_account_uuid(cookie_header)
    .ok_or_else(|| "未找到该 Cookie 对应的账号实例".to_string())?;
  let mut pairs: Vec<(String, String)> = Vec::new();
  for (name, value) in headers.iter() {
    let lower = name.as_str().to_ascii_lowercase();
    if matches!(
      lower.as_str(),
      "cookie" | "host" | "content-length" | "origin" | "referer" | "connection" | "user-agent" | "accept-encoding"
    ) || lower.starts_with("sec-")
    {
      continue;
    }
    if let Ok(v) = value.to_str() {
      pairs.push((name.as_str().to_string(), v.to_string()));
    }
  }
  let res = crate::fp_browser::cdp_page_fetch(&uuid, method, url, &pairs, body).await?;
  let mut hm = reqwest::header::HeaderMap::new();
  for (k, v) in res.headers {
    if let (Ok(kn), Ok(hv)) = (
      reqwest::header::HeaderName::from_bytes(k.as_bytes()),
      reqwest::header::HeaderValue::from_str(&v),
    ) {
      hm.append(kn, hv);
    }
  }
  Ok(BrowserFetchResponse {
    status: res.status,
    headers: hm,
    body: res.body,
  })
}

fn extract_url_path_lower(url: &str) -> String {
  let no_frag = url.split('#').next().unwrap_or(url);
  let no_query = no_frag.split('?').next().unwrap_or(no_frag);
  no_query.trim().to_ascii_lowercase()
}

fn has_any_ext(s: &str, exts: &[&str]) -> bool {
  exts.iter().any(|ext| s.ends_with(ext))
}

const IMAGE_EXTS: &[&str] = &[
  ".png", ".jpg", ".jpeg", ".webp", ".gif", ".bmp", ".svg", ".avif", ".heic", ".heif", ".ico",
];
const VIDEO_EXTS: &[&str] = &[".mp4", ".webm", ".mov", ".m4v", ".mkv", ".avi"];
const AUDIO_EXTS: &[&str] = &[".mp3", ".wav", ".ogg", ".m4a", ".aac", ".flac", ".opus"];
const DOC_EXTS: &[&str] = &[
  ".txt", ".md", ".markdown", ".pdf", ".doc", ".docx", ".xls", ".xlsx", ".ppt", ".pptx", ".csv",
  ".tsv", ".json", ".xml", ".yaml", ".yml", ".log", ".html", ".htm", ".py", ".rs", ".ts", ".js",
  ".tsx", ".jsx", ".css", ".sql", ".sh", ".toml", ".ini", ".conf", ".rtf",
];
const ARCHIVE_EXTS: &[&str] = &[
  ".zip", ".tar", ".gz", ".tgz", ".7z", ".rar", ".dmg", ".exe", ".apk", ".ipa",
];

pub fn classify_media_kind(url: &str, mime: Option<&str>, name: Option<&str>) -> &'static str {
  if let Some(m) = mime.map(str::trim).filter(|s| !s.is_empty()) {
    let low = m.to_ascii_lowercase();
    if low.starts_with("image/") {
      return "image";
    }
    if low.starts_with("video/") {
      return "video";
    }
    if low.starts_with("audio/") {
      return "audio";
    }
    if low.starts_with("text/")
      || low.contains("pdf")
      || low.contains("json")
      || low.contains("xml")
      || low.contains("yaml")
      || low.contains("csv")
      || low.contains("word")
      || low.contains("document")
      || low.contains("spreadsheet")
      || low.contains("excel")
      || low.contains("presentation")
      || low.contains("powerpoint")
      || low.contains("msword")
    {
      return "document";
    }
  }

  let url_low = url.trim().to_ascii_lowercase();
  if url_low.starts_with("data:image/") {
    return "image";
  }
  if url_low.starts_with("data:video/") {
    return "video";
  }
  if url_low.starts_with("data:audio/") {
    return "audio";
  }
  if url_low.starts_with("data:text/") || url_low.starts_with("data:application/pdf") {
    return "document";
  }

  let name_low = name
    .map(|s| s.trim().to_ascii_lowercase())
    .unwrap_or_default();
  let path_low = extract_url_path_lower(url);

  for cand in [name_low.as_str(), path_low.as_str()] {
    if has_any_ext(cand, IMAGE_EXTS) {
      return "image";
    }
    if has_any_ext(cand, VIDEO_EXTS) {
      return "video";
    }
    if has_any_ext(cand, AUDIO_EXTS) {
      return "audio";
    }
    if has_any_ext(cand, DOC_EXTS) {
      return "document";
    }
    if has_any_ext(cand, ARCHIVE_EXTS) {
      return "file";
    }
  }
  "file"
}

/// v39.3：明确的二进制后缀黑名单——即使 MIME 声称是文本（或被误判）也绝不做 UTF-8 文本预览。
const BINARY_PREVIEW_EXTS: &[&str] = &[
  ".pdf", ".doc", ".docx", ".docm", ".dot", ".dotx", ".xls", ".xlsx", ".xlsm", ".xlsb", ".ppt", ".pptx",
  ".pptm", ".pps", ".ppsx", ".zip", ".rar", ".7z", ".tar", ".gz", ".tgz", ".bz2", ".xz", ".zst", ".png",
  ".jpg", ".jpeg", ".gif", ".webp", ".bmp", ".ico", ".heic", ".heif", ".avif", ".tif", ".tiff", ".svgz",
  ".psd", ".ai", ".sketch", ".mp3", ".wav", ".m4a", ".ogg", ".flac", ".aac", ".wma", ".opus", ".mp4",
  ".mov", ".mkv", ".avi", ".webm", ".flv", ".wmv", ".m4v", ".exe", ".dll", ".msi", ".dmg", ".ipa",
  ".apk", ".deb", ".rpm", ".bin", ".dat", ".db", ".sqlite", ".woff", ".woff2", ".ttf", ".otf", ".eot",
  ".wasm", ".class", ".jar", ".iso", ".epub",
];

/// v39.3：精确的文本 MIME 白名单（绝不再用裸 "xml" 子串——`.docx` / `.xlsx` / `.pptx` 的官方 MIME
/// `application/vnd.openxmlformats-officedocument.*` 正好包含 "xml"，旧逻辑会把二进制 ZIP 当纯文本读成乱码）。
fn is_textual_mime(low: &str) -> bool {
  if low.starts_with("text/") {
    return true;
  }
  if matches!(
    low,
    "application/json"
      | "application/x-json"
      | "application/ld+json"
      | "application/jsonl"
      | "application/x-ndjson"
      | "application/xml"
      | "application/xhtml+xml"
      | "application/atom+xml"
      | "application/rss+xml"
      | "application/soap+xml"
      | "application/javascript"
      | "application/x-javascript"
      | "application/ecmascript"
      | "application/typescript"
      | "application/x-typescript"
      | "application/x-yaml"
      | "application/yaml"
      | "application/x-sh"
      | "application/x-shellscript"
      | "application/x-toml"
      | "application/toml"
      | "application/x-ini"
      | "application/sql"
      | "application/csv"
      | "application/tab-separated-values"
      | "application/x-markdown"
      | "application/markdown"
  ) {
    return true;
  }
  if let Some(prefix) = low.strip_suffix("+json") {
    return prefix.starts_with("application/");
  }
  if let Some(prefix) = low.strip_suffix("+xml") {
    return prefix.starts_with("application/");
  }
  false
}

pub fn is_text_previewable(mime: Option<&str>, name: Option<&str>, url: &str) -> bool {
  let name_low = name
    .map(|s| s.trim().to_ascii_lowercase())
    .unwrap_or_default();
  let path_low = extract_url_path_lower(url);
  if has_any_ext(&name_low, BINARY_PREVIEW_EXTS) || has_any_ext(&path_low, BINARY_PREVIEW_EXTS) {
    return false;
  }
  let mime_low = mime
    .map(|s| s.split(';').next().unwrap_or(s).trim().to_ascii_lowercase())
    .unwrap_or_default();
  let strong_binary_mime = mime_low.starts_with("image/")
    || mime_low.starts_with("video/")
    || mime_low.starts_with("audio/")
    || mime_low.starts_with("font/")
    || matches!(
      mime_low.as_str(),
      "application/pdf"
        | "application/zip"
        | "application/x-zip-compressed"
        | "application/gzip"
        | "application/x-rar-compressed"
        | "application/x-7z-compressed"
        | "application/x-tar"
        | "application/wasm"
        | "application/x-msdownload"
        | "application/x-msi"
        | "application/vnd.android.package-archive"
        | "application/x-apple-diskimage"
    );
  if strong_binary_mime {
    return false;
  }
  if !mime_low.is_empty() && is_textual_mime(&mime_low) {
    return true;
  }
  const TEXT_EXTS: &[&str] = &[
    ".txt", ".md", ".markdown", ".csv", ".tsv", ".json", ".jsonl", ".xml", ".yaml", ".yml", ".log", ".html",
    ".htm", ".py", ".rs", ".ts", ".js", ".tsx", ".jsx", ".css", ".sql", ".sh", ".toml", ".ini", ".conf",
  ];
  TEXT_EXTS
    .iter()
    .any(|ext| name_low.ends_with(ext) || path_low.ends_with(ext))
}

fn looks_like_link_media_url(url: &str, name: &str) -> bool {
  let path_low = extract_url_path_lower(url);
  let name_low = name.trim().to_ascii_lowercase();
  let url_low = url.trim().to_ascii_lowercase();
  if has_any_ext(&path_low, IMAGE_EXTS)
    || has_any_ext(&path_low, VIDEO_EXTS)
    || has_any_ext(&path_low, AUDIO_EXTS)
    || has_any_ext(&path_low, DOC_EXTS)
    || has_any_ext(&path_low, ARCHIVE_EXTS)
    || has_any_ext(&name_low, IMAGE_EXTS)
    || has_any_ext(&name_low, VIDEO_EXTS)
    || has_any_ext(&name_low, AUDIO_EXTS)
    || has_any_ext(&name_low, DOC_EXTS)
    || has_any_ext(&name_low, ARCHIVE_EXTS)
  {
    return true;
  }
  url_low.contains("/download")
    || url_low.contains("response-content-disposition=attachment")
    || url_low.contains("content-disposition=attachment")
    || url_low.contains("download=1")
    || url_low.contains("download=true")
}

pub fn extract_markdown_media(text: &str) -> Vec<GroupMediaAttachment> {
  let mut out = Vec::new();
  let mut seen = std::collections::HashSet::new();
  let bytes = text.as_bytes();
  let mut i = 0usize;
  while i + 3 < bytes.len() {
    let is_image_syntax = bytes[i] == b'!' && bytes[i + 1] == b'[';
    let is_link_syntax = bytes[i] == b'[' && (i == 0 || bytes[i - 1] != b'!');
    if is_image_syntax || is_link_syntax {
      let label_start = if is_image_syntax { i + 2 } else { i + 1 };
      if let Some(close_bracket) = text[label_start..].find("](") {
        let label = text[label_start..label_start + close_bracket].trim();
        if label.contains('\n') {
          i += 1;
          continue;
        }
        let url_start = label_start + close_bracket + 2;
        if let Some(close_paren) = text[url_start..].find(')') {
          let raw_target = text[url_start..url_start + close_paren].trim();
          let url = raw_target
            .split_whitespace()
            .next()
            .unwrap_or("")
            .trim_matches(['<', '>']);
          // v31.15：Cue / Manus 正文里残留的 `device-attachments/attachment:...` 占位链接
          // 是失效的临时引用（访问返回 InvalidKey），绝不能当成第二个媒体附件再渲染一张破图。
          let url_low = url.to_ascii_lowercase();
          let is_broken_device_attachment =
            url_low.starts_with("attachment:") || url_low.contains("/device-attachments/attachment:");
          let allowed_scheme = !is_broken_device_attachment
            && (url.starts_with("https://")
              || url.starts_with("http://")
              || (is_image_syntax && url.starts_with("data:image/")));
          let keep = allowed_scheme
            && (is_image_syntax || looks_like_link_media_url(url, label));
          if keep && seen.insert(url.to_string()) {
            let inferred_kind = classify_media_kind(url, None, if label.is_empty() { None } else { Some(label) });
            let kind = if is_image_syntax && inferred_kind == "file" {
              "image"
            } else {
              inferred_kind
            };
            out.push(GroupMediaAttachment {
              kind: kind.to_string(),
              url: url.to_string(),
              mime_type: None,
              name: if label.is_empty() { None } else { Some(label.to_string()) },
              local_path: None,
              text_preview: None,
              size_bytes: None,
              sync_blob_sha256: None,
            });
          }
          i = url_start + close_paren + 1;
          continue;
        }
      }
    }
    i += 1;
  }
  out
}

pub fn is_safe_public_url(raw: &str, require_https: bool) -> bool {
  let Ok(parsed) = url::Url::parse(raw.trim()) else {
    return false;
  };
  let scheme_ok = if require_https {
    parsed.scheme() == "https"
  } else {
    matches!(parsed.scheme(), "http" | "https")
  };
  if !scheme_ok {
    return false;
  }
  match parsed.host() {
    None => false,
    Some(url::Host::Domain(dom)) => {
      let host = dom.trim_end_matches('.').to_ascii_lowercase();
      !host.is_empty() && host != "localhost" && !host.ends_with(".localhost")
    }
    Some(url::Host::Ipv4(ip)) => is_public_media_ip(ip.into()),
    Some(url::Host::Ipv6(ip)) => is_public_media_ip(ip.into()),
  }
}

fn is_public_media_ip(ip: IpAddr) -> bool {
  match ip.to_canonical() {
    IpAddr::V4(ip) => {
      let [first, second, third, _] = ip.octets();
      !ip.is_loopback()
        && !ip.is_private()
        && !ip.is_link_local()
        && !ip.is_documentation()
        && !matches!((first, second, third), (0 | 224..=255, _, _) | (100, 64..=127, _) | (192, 0, 0) | (198, 18 | 19, _))
    }
    IpAddr::V6(ip) => {
      let segments = ip.segments();
      (segments[0] & 0xe000) == 0x2000
        && !matches!((segments[0], segments[1]), (0x2001, 0 | 0x0db8) | (0x2002, _) | (0x3fff, _))
    }
  }
}

pub(crate) async fn resolve_public_media_addrs(
  host: &str,
  port: u16,
  proxy_url: Option<&url::Url>,
) -> std::io::Result<Vec<SocketAddr>> {
  let clean_host = host.trim_matches(['[', ']']);
  if let Ok(ip) = clean_host.parse::<IpAddr>() {
    return if is_public_media_ip(ip) {
      Ok(vec![SocketAddr::new(ip, port)])
    } else {
      Err(std::io::Error::other("media host has no public address"))
    };
  }
  let dns_suffix = clean_host.trim_end_matches('.').rsplit_once('.').map(|(_, suffix)| suffix);
  let is_public_resolvable_domain = dns_suffix.is_some_and(|suffix| {
    !matches!(
      suffix.to_ascii_lowercase().as_str(),
      "arpa" | "example" | "internal" | "invalid" | "lan" | "local" | "localhost" | "onion" | "test"
    )
  });

  if proxy_url.is_some() {
    if !is_public_resolvable_domain {
      return Err(std::io::Error::other("media host has no public address"));
    }
    let doh_addrs = resolve_media_fake_ip(clean_host, port, proxy_url)
      .await
      .unwrap_or_default();
    return if doh_addrs.is_empty() {
      Err(std::io::Error::other("media host has no public address"))
    } else {
      Ok(doh_addrs)
    };
  }

  let resolved: Vec<_> = tokio::net::lookup_host((clean_host, port)).await?.collect();
  let mut addresses: Vec<_> = resolved.iter().copied()
    .filter(|address| is_public_media_ip(address.ip())).collect();
  if addresses.is_empty()
    && is_public_resolvable_domain
    && !resolved.is_empty()
    && resolved.iter().all(|address| match address.ip().to_canonical() {
      IpAddr::V4(ip) => matches!(ip.octets(), [198, 18 | 19, ..]),
      IpAddr::V6(ip) => ip.segments()[..2] == [0xfc00, 0],
    })
  {
    addresses = resolve_media_fake_ip(clean_host, port, None).await.unwrap_or_default();
  }
  if addresses.is_empty() {
    Err(std::io::Error::other("media host has no public address"))
  } else {
    Ok(addresses)
  }
}

async fn resolve_media_fake_ip(
  host: &str,
  port: u16,
  proxy_url: Option<&url::Url>,
) -> Option<Vec<SocketAddr>> {
  use futures_util::{stream::FuturesUnordered, StreamExt};

  const DOH_ENDPOINTS: &[&str] = &[
    "https://cloudflare-dns.com/dns-query",
    "https://dns.google/resolve",
    "https://dns.alidns.com/resolve",
  ];
  let mut builder = crate::platform::new_reqwest_client_builder()
    .no_proxy()
    .redirect(reqwest::redirect::Policy::none())
    .timeout(Duration::from_secs(5));
  if let Some(proxy_url) = proxy_url {
    let upstream = crate::proxy_bridge::resolve_local_http_proxy(proxy_url).ok()?;
    builder = builder.proxy(reqwest::Proxy::all(upstream.as_str()).ok()?);
  }
  let client = builder.build().ok()?;
  let mut tasks = FuturesUnordered::new();
  for endpoint in DOH_ENDPOINTS {
    let client = client.clone();
    let host = host.to_string();
    let endpoint = *endpoint;
    tasks.push(async move {
      let query = |kind: &'static str, record_type: u64| {
        let request = client
          .get(endpoint)
          .header(reqwest::header::ACCEPT, "application/dns-json")
          .query(&[("name", host.as_str()), ("type", kind)]);
        async move {
          let mut response = request.send().await.ok()?.error_for_status().ok()?;
          let response: serde_json::Value =
            serde_json::from_slice(&read_media_bytes(&mut response, 64 * 1024).await?).ok()?;
          if response.get("Status")?.as_u64()? != 0 {
            return None;
          }
          Some(
            response
              .get("Answer")?
              .as_array()?
              .iter()
              .filter(|answer| {
                answer.get("type").and_then(serde_json::Value::as_u64) == Some(record_type)
              })
              .filter_map(|answer| answer.get("data")?.as_str()?.parse::<IpAddr>().ok())
              .filter(|ip| is_public_media_ip(*ip))
              .map(|ip| SocketAddr::new(ip, port))
              .collect::<Vec<_>>(),
          )
        }
      };
      let (ipv4, ipv6) = tokio::join!(query("A", 1), query("AAAA", 28));
      let combined: Vec<_> = ipv4.into_iter().flatten().chain(ipv6.into_iter().flatten()).collect();
      if combined.is_empty() {
        None
      } else {
        Some(combined)
      }
    });
  }
  while let Some(res) = tasks.next().await {
    if let Some(addrs) = res {
      return Some(addrs);
    }
  }
  None
}

struct MediaDnsResolver;

impl reqwest::dns::Resolve for MediaDnsResolver {
  fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
    Box::pin(async move {
      let addresses = resolve_public_media_addrs(name.as_str(), 0, None).await?;
      Ok(Box::new(addresses.into_iter()) as reqwest::dns::Addrs)
    })
  }
}

pub fn is_provider_first_party_media_url(
  provider_id: &crate::providers::ProviderId,
  raw: &str,
) -> bool {
  if !is_safe_public_url(raw, true) {
    return false;
  }
  let Ok(parsed) = url::Url::parse(raw.trim()) else {
    return false;
  };
  if parsed.port().is_some() || !parsed.username().is_empty() || parsed.password().is_some() {
    return false;
  }
  let Some(host) = parsed
    .host_str()
    .map(|h| h.trim_end_matches('.').to_ascii_lowercase())
  else {
    return false;
  };
  let domains: &[&str] = match provider_id.as_str() {
    "muse" => &[
      "muse.ai",
      "museai.com",
      "hatch.ai",
      "metaaivm.com",
      "metaaiusercontent.com",
      "ecto1usercontent.com",
      "meta-agents-apps.workers.dev",
    ],
    "cue" => &["manus.im", "cue.ai", "cue.im"],
    "hark" => &["hark.com", "hark.ai"],
    "dot" => &["openai.com", "chatgpt.com"],
    "gemini" => &["gemini.google.com", "google.com", "googleusercontent.com", "lh3.googleusercontent.com"],
    "xiaodou" => &["doubao.com", "bytedance.com", "byteimg.com"],
    "pickle" => &["picklemem.com", "pickle.com", "cloudfront.net"],
    _ => &[],
  };
  domains
    .iter()
    .any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

pub async fn fetch_media_response_with_timeout(
  proxy_url: Option<&url::Url>,
  provider_id: &crate::providers::ProviderId,
  cookie_header: &str,
  media_url: &str,
  timeout_secs: u64,
) -> Option<reqwest::Response> {
  let mut url = url::Url::parse(media_url.trim()).ok()?;
  let system_proxy = proxy_url.is_none().then(
    hyper_util::client::proxy::matcher::Matcher::from_system,
  );
  let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs.max(10));
  let mut send_cookie = !cookie_header.trim().is_empty();
  for _ in 0..=5 {
    if !is_safe_public_url(url.as_str(), false)
      || !url.username().is_empty()
      || url.password().is_some()
    {
      return None;
    }
    let mut builder = crate::platform::new_reqwest_client_builder()
      .no_proxy()
      .redirect(reqwest::redirect::Policy::none())
      .user_agent(crate::fp_browser::protocol_chrome_ua())
      .connect_timeout(Duration::from_secs(10))
      .timeout(deadline.checked_duration_since(tokio::time::Instant::now())?);
    let matched = system_proxy.as_ref().and_then(|matcher| {
      matcher.intercept(&url.as_str().parse().ok()?)
    });
    let system_url = if let Some(proxy) = matched {
      let mut upstream = url::Url::parse(&proxy.uri().to_string()).ok()?;
      let basic = proxy.basic_auth().and_then(|value| {
        let encoded = value.to_str().ok()?.strip_prefix("Basic ")?;
        String::from_utf8(base64::engine::general_purpose::STANDARD.decode(encoded).ok()?).ok()
      });
      if let Some((username, password)) = proxy.raw_auth().or_else(|| basic.as_deref()?.split_once(':')) {
        upstream.set_username(username).ok()?;
        upstream.set_password(Some(password)).ok()?;
      }
      Some(upstream)
    } else {
      None
    };
    if let Some(upstream) = proxy_url.or(system_url.as_ref()) {
      let proxy = crate::proxy_bridge::resolve_media_http_proxy(upstream).ok()?;
      builder = builder.proxy(reqwest::Proxy::all(proxy.as_str()).ok()?);
    } else {
      builder = builder.dns_resolver(std::sync::Arc::new(MediaDnsResolver));
    }
    let client = builder.build().ok()?;
    send_cookie &= is_provider_first_party_media_url(provider_id, url.as_str());
    let mut request = client.get(url.clone());
    if send_cookie {
      request = request.header(reqwest::header::COOKIE, cookie_header);
    }
    let response = request.send().await.ok()?;
    if response.status().is_success() {
      return Some(response);
    }
    if !matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
      return None;
    }
    let next = url.join(response.headers().get(reqwest::header::LOCATION)?.to_str().ok()?).ok()?;
    if url.scheme() == "https" && next.scheme() != "https" {
      return None;
    }
    send_cookie &= url.origin() == next.origin();
    url = next;
  }
  None
}

pub async fn read_media_bytes(response: &mut reqwest::Response, max_bytes: usize) -> Option<Vec<u8>> {
  if response.content_length().is_some_and(|length| length > max_bytes as u64) {
    return None;
  }
  let mut bytes = Vec::new();
  while let Some(chunk) = response.chunk().await.ok()? {
    if bytes.len().saturating_add(chunk.len()) > max_bytes {
      return None;
    }
    bytes.extend_from_slice(&chunk);
  }
  (!bytes.is_empty()).then_some(bytes)
}

pub async fn fetch_media_response(
  proxy_url: Option<&url::Url>,
  provider_id: &crate::providers::ProviderId,
  cookie_header: &str,
  media_url: &str,
) -> Option<reqwest::Response> {
  fetch_media_response_with_timeout(proxy_url, provider_id, cookie_header, media_url, 30).await
}

pub async fn fetch_media_bytes_with_limit(
  proxy_url: Option<&url::Url>,
  provider_id: &crate::providers::ProviderId,
  cookie_header: &str,
  media_url: &str,
  fallback_mime: &str,
  max_bytes: usize,
  timeout_secs: u64,
) -> Option<(Vec<u8>, String)> {
  let mut resp =
    fetch_media_response_with_timeout(proxy_url, provider_id, cookie_header, media_url, timeout_secs)
      .await?;
  let content_type = resp
    .headers()
    .get(reqwest::header::CONTENT_TYPE)
    .and_then(|v| v.to_str().ok())
    .map(|s| s.split(';').next().unwrap_or(s).trim().to_string())
    .filter(|s| !s.is_empty())
    .unwrap_or_else(|| fallback_mime.to_string());
  let bytes = read_media_bytes(&mut resp, max_bytes).await?;
  Some((bytes, content_type))
}

pub async fn fetch_media_as_data_url(
  proxy_url: Option<&url::Url>,
  provider_id: &crate::providers::ProviderId,
  cookie_header: &str,
  media_url: &str,
  fallback_mime: &str,
  max_bytes: usize,
) -> Option<String> {
  let mut resp = fetch_media_response(proxy_url, provider_id, cookie_header, media_url).await?;
  let content_type = resp
    .headers()
    .get(reqwest::header::CONTENT_TYPE)
    .and_then(|v| v.to_str().ok())
    .map(|s| s.split(';').next().unwrap_or(s).trim().to_string())
    .filter(|s| !s.is_empty())
    .unwrap_or_else(|| fallback_mime.to_string());
  let bytes = read_media_bytes(&mut resp, max_bytes).await?;
  let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
  Some(format!("data:{content_type};base64,{b64}"))
}

/// v31.12：剥离内部 UI 占位标签（如 Muse 泄露到正文里的 `[[hatch_widget:widget-...]]`），
/// 并清理因此留下的多余空行/首尾空白。
pub fn strip_internal_widget_tags(text: &str) -> String {
  if !text.contains("[[hatch_widget:") {
    return text.to_string();
  }
  let mut out = String::with_capacity(text.len());
  let mut rest = text;
  while let Some(start) = rest.find("[[hatch_widget:") {
    out.push_str(&rest[..start]);
    let after = &rest[start..];
    if let Some(end_rel) = after.find("]]") {
      rest = &after[end_rel + 2..];
      // 删掉标签后面紧跟的多余换行（标签常独占一行）
      if rest.starts_with('\r') {
        rest = &rest[1..];
      }
      if rest.starts_with('\n') {
        rest = &rest[1..];
      }
    } else {
      // 未闭合的标签：整段丢弃
      rest = "";
      break;
    }
  }
  out.push_str(rest);
  // 清理尾部/多余空行
  let mut lines: Vec<&str> = out.lines().collect();
  while lines.last().is_some_and(|l| l.trim().is_empty()) {
    lines.pop();
  }
  let mut joined = lines.join("\n");
  while joined.contains("\n\n\n") {
    joined = joined.replace("\n\n\n", "\n\n");
  }
  joined.trim().to_string()
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn extract_markdown_media_deduplicates_and_classifies() {
    let md = "看图 ![img](https://cdn.example.com/a.png) 和 ![vid](https://cdn.example.com/b.mp4) 以及文档 [report.txt](https://cdn.example.com/report.txt) [总结.pdf](https://cdn.example.com/download?id=9) 普通链接 [官网](https://example.com/home) 以及重复 ![dup](https://cdn.example.com/a.png)";
    let list = extract_markdown_media(md);
    assert_eq!(list.len(), 4);
    assert_eq!(list[0].kind, "image");
    assert_eq!(list[0].url, "https://cdn.example.com/a.png");
    assert_eq!(list[1].kind, "video");
    assert_eq!(list[2].kind, "document");
    assert_eq!(list[2].name.as_deref(), Some("report.txt"));
    assert_eq!(list[3].kind, "document");
    assert_eq!(list[3].name.as_deref(), Some("总结.pdf"));
  }

  #[test]
  fn classify_transport_hint_identifies_proxy_tunnel_and_timeout() {
    assert_eq!(
      classify_transport_hint("hyper::Error(Connect, TunnelUnsuccessful): 503", false, true),
      Some("代理隧道不可用，请检查账号代理或系统代理节点")
    );
    assert_eq!(
      classify_transport_hint("proxy authentication required: 407", false, true),
      Some("代理认证失败 (HTTP 407)")
    );
    assert_eq!(
      classify_transport_hint("operation timed out", true, false),
      Some("连接超时")
    );
    assert_eq!(
      classify_transport_hint("connection refused", false, true),
      Some("网络连接失败，请检查代理或网络")
    );
    assert_eq!(classify_transport_hint("unexpected eof", false, false), None);
  }

  #[test]
  fn muse_first_party_media_url_includes_metaaivm() {
    assert!(is_provider_first_party_media_url(
      &crate::providers::ProviderId::muse(),
      "https://vm.metaaivm.com/media/raw/workspace/a.mp4"
    ));
  }

  #[test]
  fn detects_retryable_tls_errors_and_builds_http1_client() {
    assert!(is_retryable_transport_or_tls_chain(
      "error sending request: tls handshake unexpected eof",
      false,
      false,
      false,
      false,
    ));
    assert!(is_retryable_transport_or_tls_chain(
      "http2 error: GOAWAY",
      false,
      false,
      false,
      false,
    ));
    assert!(!is_retryable_transport_or_tls_chain(
      "HTTP 400 bad request",
      false,
      false,
      false,
      false,
    ));
    assert!(is_pre_send_connect_or_tls_chain("tls handshake failed", false));
    assert!(is_pre_send_connect_or_tls_chain("", true));
    assert!(!is_pre_send_connect_or_tls_chain("operation timed out", false));
    assert!(build_fresh_http1_protocol_client(None, 20).is_ok());
  }
}
