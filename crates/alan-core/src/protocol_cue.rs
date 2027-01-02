use crate::protocol_client::{
  build_protocol_http_client, extract_markdown_media, fetch_media_as_data_url, ProtocolOutcome,
  ProtocolReply, SubmissionCheckpoint,
};
use crate::storage::{GroupMediaAttachment, QuotaDetail};
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio_tungstenite::tungstenite::{
  client::IntoClientRequest, http::HeaderValue, Message,
};

const CUE_WEB_ORIGIN: &str = "https://cue.im";
const CUE_API_ORIGIN: &str = "https://api.manus.im";
const CUE_WS_URL: &str = "wss://api.manus.im/socket.io/";
// v34（修改协议聊天机器人特征）：原硬编码的 Mac Chrome 131 `CUE_UA` 已删除，Cue 的 User-Agent 与
// `sec-ch-ua*` 请求头改为取本机指纹内核真实版本的 Windows Chrome 头（fp_browser::protocol_chrome_*）。

// ---------- v34：Cue 账号 ↔ 会话 token 映射（x-client-id 按账号 uuid + FP # 确定性派生） ----------

static CUE_COOKIE_ACCOUNTS: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();

/// v34：登记「Cue 会话 token → 账号 uuid」只读映射（每次读取该账号的 Cue Cookie 时调用）。
/// `cue_rpc_headers` 与 WebSocket 握手都经由 `cue_client_id_for` 取同一个 x-client-id：
/// 按账号 `uuid` + 当前 `FP #` 确定性派生并持久化，重启/升级/导出配置不变、账号间互不相同。
pub fn register_cue_cookie_account(cookie_header: &str, account_uuid: &str) {
  let uuid = account_uuid.trim();
  let Some(tok) = extract_cue_token(cookie_header) else {
    return;
  };
  let tok = tok.trim().to_string();
  if tok.is_empty() || uuid.is_empty() {
    return;
  }
  let map = CUE_COOKIE_ACCOUNTS.get_or_init(|| Mutex::new(HashMap::new()));
  if let Ok(mut guard) = map.lock() {
    if guard.len() > 512 {
      guard.clear();
    }
    guard.insert(tok, uuid.to_string());
  }
}

fn lookup_cue_account_uuid(cookie_header: &str) -> Option<String> {
  let tok = extract_cue_token(cookie_header)?;
  let map = CUE_COOKIE_ACCOUNTS.get()?;
  let guard = map.lock().ok()?;
  guard.get(tok.trim()).cloned()
}

/// v34：该 Cue 账号固定的 `x-client-id`（RPC 与 WebSocket 共用同一个值）。
/// 找到账号 uuid 时按 `uuid + FP #` 确定性派生并持久化；极早的匿名调用（如登录换 token）按 token 做确定性派生。
fn cue_client_id_for(cookie_header: &str) -> String {
  if let Some(uuid) = lookup_cue_account_uuid(cookie_header) {
    return crate::protocol_identity::cue_client_id(&uuid);
  }
  let tok = extract_cue_token(cookie_header).unwrap_or_default();
  crate::protocol_identity::cue_client_id_from_token(&tok)
}

// ---------- v31.6：Cue 协议层协议抓包缓冲（供「协议接口抓包诊断 → 导出抓包」使用） ----------
// 协议直连（UserInfo / GetAvailableCredits / GetFreeQuota / ListAgentsV2 / getSessionView / Socket.IO）
// 走的是 Rust 侧请求，不经 WebView 的 fetch/XHR 钩子，因此单独在这里缓冲脱敏后的响应/帧，
// 导出时并入同一个抓包 JSON（脱敏规则与 WebView 钩子一致：保留全部字段名与 JSON 结构，只把口令类字段值换成 ***REDACTED***）。

static CUE_PROTOCOL_CAPTURE_ENABLED: AtomicBool = AtomicBool::new(false);
const CUE_CAPTURE_MAX_MAIN_ENTRIES: usize = 220;
const CUE_CAPTURE_MAX_WS_ENTRIES: usize = 160;
const CUE_CAPTURE_MAX_WS_DELTA_ENTRIES: usize = 70;

fn cue_capture_main_log() -> &'static Mutex<Vec<Value>> {
  static LOG: OnceLock<Mutex<Vec<Value>>> = OnceLock::new();
  LOG.get_or_init(|| Mutex::new(Vec::new()))
}

fn cue_capture_ws_log() -> &'static Mutex<Vec<Value>> {
  static LOG: OnceLock<Mutex<Vec<Value>>> = OnceLock::new();
  LOG.get_or_init(|| Mutex::new(Vec::new()))
}

/// v31.6：由 `set_protocol_capture_enabled` 同步开关；开启时清空旧缓冲。
pub fn set_cue_protocol_capture_enabled(enabled: bool) {
  CUE_PROTOCOL_CAPTURE_ENABLED.store(enabled, AtomicOrdering::SeqCst);
  if enabled {
    if let Ok(mut list) = cue_capture_main_log().lock() {
      list.clear();
    }
    if let Ok(mut list) = cue_capture_ws_log().lock() {
      list.clear();
    }
  }
}

pub fn is_cue_protocol_capture_enabled() -> bool {
  CUE_PROTOCOL_CAPTURE_ENABLED.load(AtomicOrdering::SeqCst)
}

/// v31.6：导出时取出 Cue 协议层捕获的全部（已脱敏）条目，按时间排序。
pub fn cue_protocol_capture_entries() -> Vec<Value> {
  let mut all: Vec<Value> = Vec::new();
  if let Ok(list) = cue_capture_main_log().lock() {
    all.extend(list.iter().cloned());
  }
  if let Ok(list) = cue_capture_ws_log().lock() {
    all.extend(list.iter().cloned());
  }
  all.sort_by_key(|v| v.get("ts").and_then(|t| t.as_u64()).unwrap_or(0));
  all
}

fn cue_capture_is_sensitive_key(key: &str) -> bool {
  let k = key.trim().to_ascii_lowercase();
  if k.is_empty() {
    return false;
  }
  // 说明：sessionId / sessionUid / targetEventId / id 等业务标识不脱敏，保留 JSON 结构与字段名。
  if k == "token"
    || k == "auth"
    || k == "authorization"
    || k == "credential"
    || k == "credentials"
    || k.ends_with("token")
    || k.starts_with("token_")
  {
    return true;
  }
  [
    "cookie",
    "secret",
    "password",
    "passwd",
    "apikey",
    "api_key",
    "csrf",
    "jwt",
    "bearer",
    "session_id",
    "authorization",
  ]
  .iter()
  .any(|needle| k.contains(needle))
}

fn cue_sanitize_text(text: &str, max_chars: usize) -> String {
  if text.chars().count() > max_chars {
    let mut out: String = text.chars().take(max_chars).collect();
    out.push('…');
    out
  } else {
    text.to_string()
  }
}

/// v31.6：递归脱敏 JSON（保留结构与字段名；敏感键值换成 ***REDACTED***；超长字符串/数组截断）。
fn cue_sanitize_json(value: &Value, max_str: usize, max_array: usize, depth: usize) -> Value {
  match value {
    Value::Object(map) => {
      if depth >= 8 {
        return Value::String("***DEPTH_LIMIT***".to_string());
      }
      let mut out = serde_json::Map::new();
      for (k, v) in map {
        if cue_capture_is_sensitive_key(k) {
          out.insert(k.clone(), Value::String("***REDACTED***".to_string()));
        } else {
          out.insert(k.clone(), cue_sanitize_json(v, max_str, max_array, depth + 1));
        }
      }
      Value::Object(out)
    }
    Value::Array(arr) => {
      let mut out: Vec<Value> = Vec::new();
      for item in arr.iter().take(max_array) {
        out.push(cue_sanitize_json(item, max_str, max_array, depth + 1));
      }
      if arr.len() > max_array {
        out.push(Value::String(format!("…（另有 {} 项已截断）", arr.len() - max_array)));
      }
      Value::Array(out)
    }
    Value::String(s) => Value::String(cue_sanitize_text(s, max_str)),
    other => other.clone(),
  }
}

fn cue_capture_push_main(mut entry: Value) {
  if !is_cue_protocol_capture_enabled() {
    return;
  }
  if let Some(obj) = entry.as_object_mut() {
    if !obj.contains_key("ts") {
      obj.insert("ts".to_string(), serde_json::json!(now_ms()));
    }
    if !obj.contains_key("source") {
      obj.insert("source".to_string(), serde_json::json!("cue-protocol"));
    }
  }
  if let Ok(mut list) = cue_capture_main_log().lock() {
    list.push(entry);
    if list.len() > CUE_CAPTURE_MAX_MAIN_ENTRIES {
      let drop_n = list.len() - CUE_CAPTURE_MAX_MAIN_ENTRIES;
      list.drain(0..drop_n);
    }
  }
}

fn cue_capture_push_ws(ev_type: Option<&str>, entry: Value) {
  if !is_cue_protocol_capture_enabled() {
    return;
  }
  if let Ok(mut list) = cue_capture_ws_log().lock() {
    if ev_type == Some("chatDelta") {
      let deltas = list
        .iter()
        .filter(|v| v.get("ev_type").and_then(|t| t.as_str()) == Some("chatDelta"))
        .count();
      if deltas >= CUE_CAPTURE_MAX_WS_DELTA_ENTRIES {
        return;
      }
    }
    list.push(entry);
    if list.len() > CUE_CAPTURE_MAX_WS_ENTRIES {
      let drop_n = list.len() - CUE_CAPTURE_MAX_WS_ENTRIES;
      list.drain(0..drop_n);
    }
  }
}

fn cue_json_top_keys(json: &Value, limit: usize) -> Vec<String> {
  json
    .as_object()
    .map(|m| m.keys().take(limit).cloned().collect())
    .unwrap_or_default()
}

/// v31.6：每次 Cue RPC（UserInfo / GetAvailableCredits / GetFreeQuota / ListAgentsV2 / InitManusAgent 等）
/// 都记一条脱敏摘要到抓包缓冲，并写入诊断日志（INFO / cue）。
fn cue_capture_rpc(service_method: &str, req_body: &Value, http_status: u16, response: &Value, failed: bool) {
  let method_name = service_method.rsplit('/').next().unwrap_or(service_method);
  let keys = cue_json_top_keys(response, 16);
  let counts: Vec<String> = response
    .as_object()
    .map(|m| {
      m.iter()
        .filter_map(|(k, v)| v.as_array().map(|a| format!("{k}={}", a.len())))
        .collect::<Vec<String>>()
    })
    .unwrap_or_default();
  let summary = {
    let mut parts: Vec<String> = Vec::new();
    if !keys.is_empty() {
      parts.push(format!("顶层字段=[{}]", keys.join(", ")));
    }
    if !counts.is_empty() {
      parts.push(format!("数组计数=[{}]", counts.join(", ")));
    }
    if parts.is_empty() {
      String::new()
    } else {
      format!(" {}", parts.join(" "))
    }
  };
  if matches!(
    method_name,
    "UserInfo"
      | "GetAvailableCredits"
      | "GetFreeQuota"
      | "ListAgentsV2"
      | "InitManusAgent"
      | "ListAgentGroups"
      | "GetAgentsAvailableCredits"
      | "GetAgentsMembership"
  ) {
    crate::observability::log_event(
      "INFO",
      "cue",
      &format!("Cue RPC {method_name} → HTTP {http_status}{summary}"),
    );
  }
  let lower = service_method.to_ascii_lowercase();
  let omit_request = lower.contains("exchange") || lower.contains("auth") || lower.contains("login");
  let entry = serde_json::json!({
    "ts": now_ms(),
    "source": "cue-protocol",
    "kind": "rpc",
    "method": service_method,
    "methodName": method_name,
    "httpStatus": http_status,
    "ok": !failed && http_status < 400,
    "request": if omit_request { Value::Null } else { cue_sanitize_json(req_body, 800, 30, 0) },
    "response": cue_sanitize_json(response, 2000, 40, 0),
    "topLevelKeys": keys,
  });
  cue_capture_push_main(entry);
}

/// v31.6：记录一帧 Cue Socket.IO 入站消息（脱敏 + 摘要，供核对群聊多 Agent 字段）。
fn cue_capture_ws_frame(kind: &str, target_session_uid: &str, text: &str) {
  if !is_cue_protocol_capture_enabled() {
    return;
  }
  let trimmed = text.trim();
  if trimmed.is_empty() || trimmed == "2" || trimmed == "3" {
    return;
  }
  // CONNECT / CONNECT Ack / open 包可能携带 token，不落盘。
  if trimmed.starts_with('0') || trimmed.starts_with("40") || trimmed.starts_with("44") {
    return;
  }
  let mut entry = serde_json::Map::new();
  entry.insert("ts".into(), serde_json::json!(now_ms()));
  entry.insert("source".into(), serde_json::json!("cue-protocol"));
  entry.insert("kind".into(), serde_json::json!(kind));
  entry.insert("targetSessionUid".into(), serde_json::json!(target_session_uid));
  entry.insert("rawHead".into(), serde_json::json!(cue_sanitize_text(trimmed, 180)));
  let mut ev_type: Option<String> = None;
  if let Some(rest) = trimmed.strip_prefix("42") {
    if let Some(start) = rest.find('[') {
      if let Ok(arr) = serde_json::from_str::<Vec<Value>>(&rest[start..]) {
        let ev_name = arr.first().and_then(|v| v.as_str()).unwrap_or("");
        entry.insert("socketEvent".into(), serde_json::json!(ev_name));
        if let Some(payload) = arr.get(1) {
          if let Some(obj) = payload.as_object() {
            for k in ["type", "sessionId", "sessionUid", "channelUid", "id"] {
              if let Some(v) = obj.get(k).and_then(|v| v.as_str()) {
                entry.insert(format!("top_{k}"), serde_json::json!(cue_sanitize_text(v, 96)));
              }
            }
            if let Some(ev) = obj.get("event").and_then(|v| v.as_object()) {
              ev_type = ev.get("type").and_then(|v| v.as_str()).map(ToString::to_string);
              for k in ["type", "id", "sender", "targetEventId", "agentStatus", "timestamp"] {
                if let Some(v) = ev.get(k) {
                  entry.insert(format!("ev_{k}"), cue_sanitize_json(v, 160, 8, 0));
                }
              }
              entry.insert(
                "ev_senderName".into(),
                serde_json::json!(extract_event_sender_name(ev)),
              );
            }
          }
          entry.insert("payload".into(), cue_sanitize_json(payload, 1200, 30, 0));
        }
      }
    }
  } else {
    entry.insert("raw".into(), serde_json::json!(cue_sanitize_text(trimmed, 1600)));
  }
  if let Some(t) = ev_type.as_deref() {
    entry.insert("ev_type".into(), serde_json::json!(t));
  }
  cue_capture_push_ws(ev_type.as_deref(), Value::Object(entry));
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct CueIdentity {
  pub user_id: String,
  pub email: Option<String>,
  pub name: Option<String>,
  pub avatar: Option<String>,
  pub quota_text: Option<String>,
  pub quota_percent: Option<u8>,
  pub quota_detail: Option<QuotaDetail>,
}

fn gen_cue_id22() -> String {
  use rand::Rng;
  const ALPHABET: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
  let mut rng = rand::thread_rng();
  (0..22)
    .map(|_| ALPHABET[rng.gen_range(0..ALPHABET.len())] as char)
    .collect()
}

fn now_ms() -> u64 {
  SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .map(|d| d.as_millis() as u64)
    .unwrap_or(0)
}

fn decode_cookie_value(raw: &str) -> String {
  let bytes = raw.as_bytes();
  let mut out = Vec::with_capacity(bytes.len());
  let mut i = 0;
  while i < bytes.len() {
    if bytes[i] == b'%' && i + 2 < bytes.len() {
      if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
        if let Ok(val) = u8::from_str_radix(hex, 16) {
          out.push(val);
          i += 3;
          continue;
        }
      }
    }
    out.push(bytes[i]);
    i += 1;
  }
  String::from_utf8(out).unwrap_or_else(|_| raw.to_string())
}

pub fn extract_cookie_value(cookie_header: &str, target_name: &str) -> Option<String> {
  for part in cookie_header.split(';') {
    let trimmed = part.trim();
    let Some((name, val)) = trimmed.split_once('=') else {
      continue;
    };
    if name.trim().eq_ignore_ascii_case(target_name) {
      let clean = val.trim().trim_matches('"');
      if !clean.is_empty() {
        return Some(decode_cookie_value(clean));
      }
    }
  }
  None
}

pub fn extract_cue_token(cookie_header: &str) -> Option<String> {
  extract_cookie_value(cookie_header, "cue_session_id")
    .or_else(|| extract_cookie_value(cookie_header, "session_id"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CueCallbackCredential {
  SessionToken(String),
  LoginCode(String),
}

pub fn extract_cue_callback_credential(
  callback_url: &str,
  expected_nonce: Option<&str>,
) -> Result<CueCallbackCredential, String> {
  let parsed = url::Url::parse(callback_url.trim())
    .map_err(|_| "Cue 回调地址格式无效".to_string())?;
  if !matches!(parsed.scheme(), "cue" | "cuedev") {
    return Err("Cue 回调协议不匹配".to_string());
  }
  if let Some(err) = parsed
    .query_pairs()
    .find(|(k, _)| k == "error")
    .map(|(_, v)| v.trim().to_string())
    .filter(|s| !s.is_empty())
  {
    return Err(format!("Cue 登录未完成: {err}"));
  }
  if let Some(expected) = expected_nonce.filter(|s| !s.is_empty()) {
    if let Some(actual) = parsed
      .query_pairs()
      .find(|(k, _)| k == "nonce")
      .map(|(_, v)| v.trim().to_string())
      .filter(|s| !s.is_empty())
    {
      if actual != expected {
        return Err("Cue 登录回调 nonce 校验失败".to_string());
      }
    }
  }
  for (k, v) in parsed.query_pairs() {
    let val = decode_cookie_value(v.trim());
    if val.is_empty() {
      continue;
    }
    match k.as_ref() {
      "token" | "cue_session_id" | "session_id" => {
        return Ok(CueCallbackCredential::SessionToken(val));
      }
      "login_code" => {
        return Ok(CueCallbackCredential::LoginCode(val));
      }
      _ => {}
    }
  }
  if let Some(frag) = parsed.fragment() {
    let frag_query = frag.split('#').next().unwrap_or(frag).trim_start_matches('?');
    for (k, v) in url::form_urlencoded::parse(frag_query.as_bytes()) {
      let val = decode_cookie_value(v.trim());
      if val.is_empty() {
        continue;
      }
      match k.as_ref() {
        "token" | "cue_session_id" | "session_id" => {
          return Ok(CueCallbackCredential::SessionToken(val));
        }
        "login_code" => {
          return Ok(CueCallbackCredential::LoginCode(val));
        }
        _ => {}
      }
    }
  }
  Err("Cue 登录回调缺少 token".to_string())
}

pub fn extract_cue_callback_token(callback_url: &str, expected_nonce: Option<&str>) -> Result<String, String> {
  match extract_cue_callback_credential(callback_url, expected_nonce)? {
    CueCallbackCredential::SessionToken(tok) | CueCallbackCredential::LoginCode(tok) => Ok(tok),
  }
}

#[cfg_attr(not(any(desktop, mobile)), allow(dead_code))]
pub async fn exchange_login_code_for_token(
  proxy_url: Option<&url::Url>,
  login_code: &str,
) -> Result<String, String> {
  let clean_code = login_code.trim();
  if clean_code.is_empty() {
    return Err("Cue 登录授权码为空".to_string());
  }
  let client = build_protocol_http_client(proxy_url, 20)?;
  let data = match cue_rpc_post(
    &client,
    proxy_url,
    "",
    None,
    "user.v1.UserAuthPublicService/ExchangeTokenByCode",
    serde_json::json!({ "token": clean_code }),
    false,
  )
  .await
  {
    ProtocolOutcome::Ok(v) => v,
    ProtocolOutcome::NeedsAuth(m) | ProtocolOutcome::FallbackWebView(m) => {
      return Err(format!("Cue 授权码换取登录态失败: {m}"));
    }
    ProtocolOutcome::NeedsApproval { approval, .. } => {
      return Err(approval.summary);
    }
  };
  data
    .get("token")
    .and_then(|v| v.as_str())
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(|s| s.to_string())
    .ok_or_else(|| "Cue 授权码换取结果缺少 token".to_string())
}

pub fn extract_cue_credential_from_input(raw: &str) -> Option<CueCallbackCredential> {
  let trimmed = raw.trim();
  if trimmed.is_empty() {
    return None;
  }
  if trimmed.starts_with("cue://") || trimmed.starts_with("cuedev://") {
    return extract_cue_callback_credential(trimmed, None).ok();
  }
  if trimmed.starts_with("intent://") {
    let normalized = format!("https://{}", trimmed.trim_start_matches("intent://"));
    if let Ok(parsed) = url::Url::parse(&normalized) {
      if let Some(cred) = extract_credential_from_url(&parsed) {
        return Some(cred);
      }
    }
  }
  if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
    if let Ok(parsed) = url::Url::parse(trimmed) {
      if let Some(cred) = extract_credential_from_url(&parsed) {
        return Some(cred);
      }
    }
    return None;
  }
  if let Some(tok) = extract_cue_token(trimmed) {
    return Some(CueCallbackCredential::SessionToken(tok));
  }
  if !trimmed.starts_with('[')
    && !trimmed.starts_with('{')
    && !trimmed.contains('\n')
    && !trimmed.contains('\t')
    && !trimmed.contains(' ')
    && !trimmed.contains(';')
    && !trimmed.contains('=')
    && trimmed.len() >= 16
  {
    return Some(CueCallbackCredential::SessionToken(trimmed.to_string()));
  }
  None
}

pub fn extract_cue_token_from_input(raw: &str) -> Option<String> {
  match extract_cue_credential_from_input(raw)? {
    CueCallbackCredential::SessionToken(tok) | CueCallbackCredential::LoginCode(tok) => Some(tok),
  }
}

fn extract_credential_from_url(parsed: &url::Url) -> Option<CueCallbackCredential> {
  let mut login_code: Option<String> = None;
  for (k, v) in parsed.query_pairs() {
    let val = decode_cookie_value(v.trim());
    if val.is_empty() {
      continue;
    }
    match k.as_ref() {
      "token" | "cue_session_id" | "session_id" => {
        return Some(CueCallbackCredential::SessionToken(val));
      }
      "login_code" if login_code.is_none() => {
        login_code = Some(val);
      }
      _ => {}
    }
  }
  if let Some(frag) = parsed.fragment() {
    let frag_query = frag.split('#').next().unwrap_or(frag);
    let clean_query = frag_query.trim_start_matches('?');
    for (k, v) in url::form_urlencoded::parse(clean_query.as_bytes()) {
      let val = decode_cookie_value(v.trim());
      if val.is_empty() {
        continue;
      }
      match k.as_ref() {
        "token" | "cue_session_id" | "session_id" => {
          return Some(CueCallbackCredential::SessionToken(val));
        }
        "login_code" if login_code.is_none() => {
          login_code = Some(val);
        }
        _ => {}
      }
    }
  }
  login_code.map(CueCallbackCredential::LoginCode)
}

pub fn build_cue_cookie_specs(token: &str) -> Vec<crate::platform::ImportedCookieSpec> {
  let clean = token.trim().to_string();
  let max_age = Some(90 * 86_400);
  vec![
    crate::platform::ImportedCookieSpec {
      name: "cue_session_id".to_string(),
      value: clean.clone(),
      domain: ".cue.im".to_string(),
      path: "/".to_string(),
      secure: true,
      http_only: false,
      same_site: Some("lax".to_string()),
      max_age_secs: max_age,
    },
    crate::platform::ImportedCookieSpec {
      name: "session_id".to_string(),
      value: clean.clone(),
      domain: ".manus.im".to_string(),
      path: "/".to_string(),
      secure: true,
      http_only: false,
      same_site: Some("lax".to_string()),
      max_age_secs: max_age,
    },
    crate::platform::ImportedCookieSpec {
      name: "session_id".to_string(),
      value: clean,
      domain: "api.manus.im".to_string(),
      path: "/".to_string(),
      secure: true,
      http_only: false,
      same_site: Some("lax".to_string()),
      max_age_secs: max_age,
    },
  ]
}

pub fn extract_session_uid_from_url(raw: &str) -> Option<String> {
  let trimmed = raw.trim();
  if trimmed.is_empty() {
    return None;
  }
  if let Ok(parsed) = url::Url::parse(trimmed) {
    let segs: Vec<&str> = parsed
      .path_segments()
      .map(|s| s.filter(|p| !p.is_empty()).collect())
      .unwrap_or_default();
    if let Some(pos) = segs.iter().position(|s| *s == "chat" || *s == "session") {
      if let Some(uid) = segs.get(pos + 1) {
        if !uid.trim().is_empty() {
          return Some(uid.trim().to_string());
        }
      }
    }
    if let Some(q_uid) = parsed
      .query_pairs()
      .find(|(k, _)| k == "sessionId" || k == "sessionUid")
      .map(|(_, v)| v.trim().to_string())
      .filter(|v| !v.is_empty())
    {
      return Some(q_uid);
    }
  }
  if !trimmed.contains('/') && !trimmed.contains(':') && trimmed.len() >= 6 {
    return Some(trimmed.to_string());
  }
  None
}

fn cue_rpc_headers(cookie_header: &str, token: Option<&str>) -> reqwest::header::HeaderMap {
  let mut h = reqwest::header::HeaderMap::new();
  if !cookie_header.trim().is_empty() {
    if let Ok(v) = reqwest::header::HeaderValue::from_str(cookie_header) {
      h.insert(reqwest::header::COOKIE, v);
    }
  }
  if let Some(tok) = token.filter(|s| !s.trim().is_empty()) {
    if let Ok(v) = reqwest::header::HeaderValue::from_str(&format!("Bearer {tok}")) {
      h.insert(reqwest::header::AUTHORIZATION, v);
    }
  }
  h.insert(
    reqwest::header::ORIGIN,
    reqwest::header::HeaderValue::from_static(CUE_WEB_ORIGIN),
  );
  h.insert(
    reqwest::header::REFERER,
    reqwest::header::HeaderValue::from_static("https://cue.im/"),
  );
  h.insert(
    reqwest::header::CONTENT_TYPE,
    reqwest::header::HeaderValue::from_static("application/json"),
  );
  h.insert(
    reqwest::header::ACCEPT,
    reqwest::header::HeaderValue::from_static("application/json"),
  );
  // v34：动态对齐指纹内核真实版本的 Windows Chrome UA + sec-ch-ua* 头
  crate::fp_browser::insert_protocol_chrome_headers(&mut h);
  h.insert(
    reqwest::header::HeaderName::from_static("connect-protocol-version"),
    reqwest::header::HeaderValue::from_static("1"),
  );
  h.insert(
    reqwest::header::HeaderName::from_static("x-product-name"),
    reqwest::header::HeaderValue::from_static("manus-agents"),
  );
  h.insert(
    reqwest::header::HeaderName::from_static("x-client-type"),
    reqwest::header::HeaderValue::from_static("web"),
  );
  // v34：海外英语版 —— x-client-locale 改为 en-US，并补 Accept-Language
  h.insert(
    reqwest::header::HeaderName::from_static("x-client-locale"),
    reqwest::header::HeaderValue::from_static(crate::protocol_identity::OVERSEAS_LOCALE),
  );
  h.insert(
    reqwest::header::ACCEPT_LANGUAGE,
    reqwest::header::HeaderValue::from_static(crate::protocol_identity::OVERSEAS_ACCEPT_LANGUAGE),
  );
  // v34：x-client-id 固定 = 该账号按 uuid + FP # 确定性派生并持久化的 UUID（绝不再每次 Uuid::new_v4()）
  if let Ok(cid) = reqwest::header::HeaderValue::from_str(&cue_client_id_for(cookie_header)) {
    h.insert(reqwest::header::HeaderName::from_static("x-client-id"), cid);
  }
  h
}

async fn cue_rpc_post(
  client: &reqwest::Client,
  proxy_url: Option<&url::Url>,
  cookie_header: &str,
  token: Option<&str>,
  service_method: &str,
  body: Value,
  idempotent: bool,
) -> ProtocolOutcome<Value> {
  let url = format!("{CUE_API_ORIGIN}/{service_method}");
  let resp = match client
    .post(&url)
    .headers(cue_rpc_headers(cookie_header, token))
    .json(&body)
    .send()
    .await
  {
    Ok(r) => r,
    Err(first_err) => {
      let should_retry = if idempotent {
        crate::protocol_client::is_retryable_transport_or_tls_error(&first_err)
      } else {
        crate::protocol_client::is_pre_send_connect_or_tls_error(&first_err)
      };
      if !should_retry {
        return ProtocolOutcome::FallbackWebView(format!(
          "Cue RPC 请求失败: {}",
          crate::protocol_client::format_reqwest_error(&first_err)
        ));
      }
      crate::protocol_client::evict_protocol_http_client(proxy_url);
      let fresh = match crate::protocol_client::build_fresh_http1_protocol_client(proxy_url, 45) {
        Ok(c) => c,
        Err(_) => {
          return ProtocolOutcome::FallbackWebView(format!(
            "Cue RPC 请求失败: {}",
            crate::protocol_client::format_reqwest_error(&first_err)
          ));
        }
      };
      match fresh
        .post(&url)
        .headers(cue_rpc_headers(cookie_header, token))
        .json(&body)
        .send()
        .await
      {
        Ok(r) => r,
        Err(retry_err) => {
          return ProtocolOutcome::FallbackWebView(format!(
            "Cue RPC 请求失败: {}",
            crate::protocol_client::format_reqwest_error(&retry_err)
          ));
        }
      }
    }
  };

  let status = resp.status();
  let text = resp.text().await.unwrap_or_default();
  if status.as_u16() == 401 || status.as_u16() == 403 {
    return ProtocolOutcome::NeedsAuth(format!("Cue 登录已失效 (HTTP {})", status.as_u16()));
  }

  let parsed: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
  // v31.6：每次 Cue RPC（UserInfo / GetAvailableCredits / GetFreeQuota / ListAgentsV2 等）都记一条脱敏摘要。
  cue_capture_rpc(service_method, &body, status.as_u16(), &parsed, !status.is_success());
  if !status.is_success() {
    let code = parsed
      .get("code")
      .and_then(|v| v.as_str())
      .unwrap_or("");
    let msg = parsed
      .get("message")
      .and_then(|v| v.as_str())
      .unwrap_or("");
    if code == "unauthenticated" || code == "permission_denied" {
      return ProtocolOutcome::NeedsAuth(if msg.is_empty() {
        format!("Cue 认证失效 ({code})")
      } else {
        format!("Cue 认证失效: {msg}")
      });
    }
    return ProtocolOutcome::FallbackWebView(if msg.is_empty() {
      format!("Cue RPC {service_method} 返回 HTTP {}", status.as_u16())
    } else {
      format!("Cue RPC {service_method}: {msg}")
    });
  }

  ProtocolOutcome::Ok(parsed)
}

#[cfg_attr(not(any(desktop, mobile)), allow(dead_code))]
pub async fn check_session(
  proxy_url: Option<&url::Url>,
  cookie_header: &str,
) -> ProtocolOutcome<CueIdentity> {
  if cookie_header.trim().is_empty() {
    return ProtocolOutcome::NeedsAuth("缺少 Cue 登录 Cookie".to_string());
  }
  let token = extract_cue_token(cookie_header);
  let client = match build_protocol_http_client(proxy_url, 20) {
    Ok(c) => c,
    Err(e) => return ProtocolOutcome::FallbackWebView(e),
  };
  let data = match cue_rpc_post(
    &client,
    proxy_url,
    cookie_header,
    token.as_deref(),
    "user.v1.UserService/UserInfo",
    serde_json::json!({}),
    true,
  )
  .await
  {
    ProtocolOutcome::Ok(v) => v,
    ProtocolOutcome::NeedsAuth(m) => return ProtocolOutcome::NeedsAuth(m),
    ProtocolOutcome::FallbackWebView(m) => return ProtocolOutcome::FallbackWebView(m),
    ProtocolOutcome::NeedsApproval { .. } => unreachable!(),
  };

  let user_id = data
    .get("userId")
    .or_else(|| data.get("user_id"))
    .and_then(|v| v.as_str())
    .map(|s| s.trim().to_string())
    .filter(|s| !s.is_empty());
  let Some(user_id) = user_id else {
    return ProtocolOutcome::NeedsAuth("Cue 用户登录态无效".to_string());
  };

  let email = data
    .get("email")
    .and_then(|v| v.as_str())
    .map(|s| s.trim().to_lowercase())
    .filter(|s| s.contains('@'));
  let name = data
    .get("displayname")
    .or_else(|| data.get("nickname"))
    .or_else(|| data.get("firstname"))
    .and_then(|v| v.as_str())
    .map(|s| s.trim().to_string())
    .filter(|s| !s.is_empty());
  let avatar = data
    .get("avatar")
    .and_then(|v| v.as_str())
    .map(|s| s.trim().to_string())
    .filter(|s| s.starts_with("http://") || s.starts_with("https://") || s.starts_with("data:"));

  let trace = std::env::var("MAAM_CUE_TRACE").as_deref() == Ok("1");
  // v34（修改协议聊天机器人特征）：
  //  - 精简冗余旧额度探测：删掉第三层旧的 GetFreeQuota，只保留 ① 每周额度 GetAgentsAvailableCredits（主）
  //    → ② 字段没命中时才回退：GetAgentsMembership 与旧每日积分 GetAvailableCredits（两者互不依赖，
  //    随机决定先后顺序）；
  //  - 必要接口之间插入 150–550ms 随机抖动（cue_step_jitter），不再固定节拍连发。
  let probe = |method: &'static str| {
    let client = &client;
    let cookie_header = cookie_header;
    let token = token.clone();
    async move {
      match cue_rpc_post(
        client,
        proxy_url,
        cookie_header,
        token.as_deref(),
        method,
        serde_json::json!({}),
        true,
      )
      .await
      {
        ProtocolOutcome::Ok(v) => Some(v),
        _ => None,
      }
    }
  };
  crate::protocol_client::cue_step_jitter().await;
  let agents_credits_val = probe("user.v1.SubscriptionService/GetAgentsAvailableCredits").await;
  let mut weekly_quota = agents_credits_val.as_ref().and_then(parse_cue_weekly_quota);
  let mut agents_membership_val: Option<Value> = None;
  let mut credits_val: Option<Value> = None;
  if weekly_quota.is_none() {
    // 两个互不依赖的回退探测，随机顺序（各步之间 150–550ms 抖动）；一旦识别出每周额度即停止。
    let membership_first = crate::protocol_client::jitter_ms(0, 1) == 0;
    let order: [&'static str; 2] = if membership_first {
      [
        "user.v1.SubscriptionService/GetAgentsMembership",
        "user.v1.UserService/GetAvailableCredits",
      ]
    } else {
      [
        "user.v1.UserService/GetAvailableCredits",
        "user.v1.SubscriptionService/GetAgentsMembership",
      ]
    };
    for method in order {
      crate::protocol_client::cue_step_jitter().await;
      match probe(method).await {
        Some(v) if method.contains("GetAgentsMembership") => {
          weekly_quota = parse_cue_weekly_quota(&v);
          agents_membership_val = Some(v);
        }
        Some(v) => {
          credits_val = Some(v);
        }
        None => {}
      }
      if weekly_quota.is_some() {
        break;
      }
    }
  }
  if trace {
    eprintln!("[cue-trace] UserInfo={data}");
    if let Some(ref av) = agents_credits_val {
      eprintln!("[cue-trace] GetAgentsAvailableCredits={av}");
    }
    if let Some(ref mv) = agents_membership_val {
      eprintln!("[cue-trace] GetAgentsMembership={mv}");
    }
    if let Some(ref cv) = credits_val {
      eprintln!("[cue-trace] GetAvailableCredits={cv}");
    }
  }

  let (quota_text, quota_percent, quota_detail) = if let Some(q) = weekly_quota {
    build_cue_weekly_quota(q)
  } else {
    build_cue_quota(&data, credits_val.as_ref(), None)
  };

  ProtocolOutcome::Ok(CueIdentity {
    user_id,
    email,
    name,
    avatar,
    quota_text,
    quota_percent,
    quota_detail,
  })
}

fn json_num(val: &Value, keys: &[&str]) -> Option<f64> {
  for k in keys {
    if let Some(v) = val.get(*k) {
      if let Some(n) = v.as_f64() {
        return Some(n);
      }
      if let Some(s) = v.as_str() {
        if let Ok(n) = s.trim().parse::<f64>() {
          return Some(n);
        }
      }
    }
  }
  None
}

/// v31.7：Cue 每周额度统一解析结果（剩余百分比 / 已用百分比，均 0..100）。
/// v31.8：附带 `windowEndMs`（每周额度窗口结束时间，ms），用于显示「约 X天Y小时 后重置」。
#[derive(Debug, Clone, Copy)]
struct CueWeeklyQuota {
  remaining_pct: u8,
  used_pct: u8,
  window_end_ms: Option<u64>,
  /// v31.9：`GetAgentsAvailableCredits` 返回的精确剩余量与上限（如 4954 / 5000），
  /// 用于顶栏显示「余 99% (4954/5000)」，避免只显示四舍五入后的百分比。
  remaining_amount: Option<f64>,
  limit_amount: Option<f64>,
}

/// v31.7：在任意 JSON 树里按候选字段名递归取数字（对象逐层下钻、数组逐项；数字字符串也接受）。
/// 只用于 `GetAgentsAvailableCredits` / `GetAgentsMembership` 这类字段名尚未公开文档化的新接口。
fn cue_json_num_anywhere(val: &Value, keys: &[&str]) -> Option<f64> {
  fn num_of(v: &Value) -> Option<f64> {
    if let Some(n) = v.as_f64() {
      return Some(n);
    }
    if let Some(s) = v.as_str() {
      let t = s.trim().trim_end_matches('%').trim();
      if let Ok(n) = t.parse::<f64>() {
        return Some(n);
      }
    }
    None
  }
  fn walk(v: &Value, keys: &[&str]) -> Option<f64> {
    match v {
      Value::Object(map) => {
        for k in keys {
          if let Some(n) = map.get(*k).and_then(num_of) {
            return Some(n);
          }
        }
        for child in map.values() {
          if let Some(n) = walk(child, keys) {
            return Some(n);
          }
        }
        None
      }
      Value::Array(arr) => {
        for child in arr {
          if let Some(n) = walk(child, keys) {
            return Some(n);
          }
        }
        None
      }
      _ => None,
    }
  }
  walk(val, keys)
}

/// v31.7：解析 `user.v1.SubscriptionService/GetAgentsAvailableCredits`（或 `GetAgentsMembership`）响应里的
/// 每周额度实时百分比。只认明确字段、绝不估算：
/// - 剩余百分比：remainingPercent / remaining_percent / remainingPct / remaining_pct
/// - 已用百分比：usedPercent / used_percent / usedPct / used_pct
/// - 通用百分比：percent / percentage（按剩余百分比理解）
/// - 剩余量 ÷ 总量：remaining / availableCredits ÷ total / limit / weeklyCredits / maxCredits 等
fn parse_cue_weekly_quota(val: &Value) -> Option<CueWeeklyQuota> {
  let pct_of = |n: f64| -> Option<u8> {
    if !n.is_finite() || n < 0.0 {
      return None;
    }
    Some(n.round().clamp(0.0, 100.0) as u8)
  };
  // v31.8：每周额度窗口结束时间（毫秒时间戳）：GetAgentsAvailableCredits / GetAgentsMembership
  // 都返回 `windowStartMs` / `windowEndMs`（相差 604800000ms = 精确 7 天）。
  let window_end_ms = cue_json_num_anywhere(
    val,
    &[
      "windowEndMs",
      "window_end_ms",
      "weeklyWindowEndMs",
      "weekly_window_end_ms",
      "resetAtMs",
      "reset_at_ms",
    ],
  )
  .filter(|n| n.is_finite() && *n > 1_000_000_000_000.0)
  .map(|n| n as u64);
  let mk = |rem_pct: u8, used_pct: u8| CueWeeklyQuota {
    remaining_pct: rem_pct,
    used_pct,
    window_end_ms,
    remaining_amount: None,
    limit_amount: None,
  };
  if let Some(rem) = cue_json_num_anywhere(
    val,
    &[
      "remainingPercent",
      "remaining_percent",
      "remainingPct",
      "remaining_pct",
    ],
  ) {
    if let Some(rem_pct) = pct_of(rem) {
      return Some(mk(rem_pct, 100u8.saturating_sub(rem_pct)));
    }
  }
  if let Some(used) = cue_json_num_anywhere(
    val,
    &["usedPercent", "used_percent", "usedPct", "used_pct"],
  ) {
    if let Some(used_pct) = pct_of(used) {
      return Some(mk(100u8.saturating_sub(used_pct), used_pct));
    }
  }
  if let Some(p) = cue_json_num_anywhere(val, &["percent", "percentage"]) {
    if let Some(rem_pct) = pct_of(p) {
      return Some(mk(rem_pct, 100u8.saturating_sub(rem_pct)));
    }
  }
  // v31.9：真实响应字段为 `remainingCredits` / `weeklyRemainingCredits` / `limitCredits` / `usedCredits`
  // （全部是数字字符串）。补上 `limitCredits` 才能算出百分比，之前缺这个字段导致一直回退到每日积分 100%。
  let remaining = cue_json_num_anywhere(
    val,
    &[
      "remainingCredits",
      "remaining_credits",
      "weeklyRemainingCredits",
      "weekly_remaining_credits",
      "remaining",
      "availableCredits",
      "available_credits",
    ],
  );
  let total = cue_json_num_anywhere(
    val,
    &[
      "limitCredits",
      "limit_credits",
      "weeklyLimitCredits",
      "weekly_limit_credits",
      "total",
      "totalCredits",
      "total_credits",
      "limit",
      "weeklyCredits",
      "weekly_credits",
      "weeklyLimit",
      "weekly_limit",
      "maxCredits",
      "max_credits",
    ],
  );
  let floor_pct = |ratio: f64| -> u8 { (ratio * 100.0).floor().clamp(0.0, 100.0) as u8 };
  if let (Some(rem), Some(tot)) = (remaining, total) {
    if tot > 0.0 && rem >= 0.0 && rem <= tot {
      // 向下取整：4954/5000 = 99.08% → 99%，4999/5000 也绝不误显 100%。
      let rem_pct = floor_pct(rem / tot);
      return Some(CueWeeklyQuota {
        remaining_pct: rem_pct,
        used_pct: 100u8.saturating_sub(rem_pct),
        window_end_ms,
        remaining_amount: Some(rem),
        limit_amount: Some(tot),
      });
    }
  }
  let used = cue_json_num_anywhere(
    val,
    &[
      "usedCredits",
      "used_credits",
      "used",
      "spentCredits",
      "spent_credits",
    ],
  );
  if let (Some(used_amt), Some(tot)) = (used, total) {
    if tot > 0.0 && used_amt >= 0.0 && used_amt <= tot {
      let rem_pct = floor_pct(1.0 - used_amt / tot);
      return Some(CueWeeklyQuota {
        remaining_pct: rem_pct,
        used_pct: 100u8.saturating_sub(rem_pct),
        window_end_ms,
        remaining_amount: Some(tot - used_amt),
        limit_amount: Some(tot),
      });
    }
  }
  None
}

fn fmt_cue_credit_amount(n: f64) -> String {
  if !n.is_finite() {
    return "0".to_string();
  }
  if (n.fract()).abs() < 1e-6 {
    format!("{}", n.round() as i64)
  } else {
    format!("{n:.1}")
  }
}

/// v31.8：把每周额度窗口结束时间（ms）转成「约 X天Y小时 后重置」字样（写入 plan_subtext，
/// 侧栏 / 悬停提示 / 详情面板沿用现有 planSubtext 展示与 resetText 解析）。
fn format_cue_weekly_reset(window_end_ms: u64) -> Option<String> {
  let now = now_ms();
  if window_end_ms <= now {
    return Some("每周限额即将重置".to_string());
  }
  let secs = (window_end_ms - now) / 1000;
  let days = secs / 86_400;
  let hours = (secs % 86_400) / 3_600;
  let mins = (secs % 3_600) / 60;
  let zh = if days > 0 {
    if hours > 0 {
      format!("每周限额将在 {days}天{hours}小时后重置")
    } else {
      format!("每周限额将在 {days}天后重置")
    }
  } else if hours > 0 {
    if mins > 0 {
      format!("每周限额将在 {hours}小时{mins}分钟后重置")
    } else {
      format!("每周限额将在 {hours}小时后重置")
    }
  } else {
    format!("每周限额将在 {}分钟后重置", mins.max(1))
  };
  Some(zh)
}

/// v31.7：把解析出的每周额度百分比组装成与其它平台一致的 QuotaDetail：
/// 标签「每周额度」、值「剩余 XX%」、进度条按已用百分比填充；不再带 300/300 与 额外 988。
fn build_cue_weekly_quota(q: CueWeeklyQuota) -> (Option<String>, Option<u8>, Option<QuotaDetail>) {
  let rem = q.remaining_pct;
  let used = q.used_pct;
  // v31.16：「余」容易被听成数字 1，统一写「剩余」；同时显示百分比与精确数字，例如「剩余 99% (4954/5000)」。
  let value = match (q.remaining_amount, q.limit_amount) {
    (Some(rem_amt), Some(limit_amt)) if limit_amt > 0.0 => format!(
      "剩余 {rem}% ({}/{})",
      fmt_cue_credit_amount(rem_amt),
      fmt_cue_credit_amount(limit_amt)
    ),
    _ => format!("剩余 {rem}%"),
  };
  let text = format!("每周额度 · {value}");
  let detail = QuotaDetail {
    plan_label: "每周额度".to_string(),
    plan_value: value,
    plan_subtext: q.window_end_ms.and_then(format_cue_weekly_reset),
    plan_used_percent: Some(used),
    extra_label: None,
    extra_value: None,
    extra_subtext: None,
    extra_used_percent: None,
  };
  (Some(text), Some(rem), Some(detail))
}

/// v31.9：旧接口 `UserService/GetAvailableCredits` 是主站每日积分（300/天），不是 Cue Agents 每周额度；
/// 回退展示时改标「每日积分」，避免再把 300/300 误标成「每周额度 · 剩余 100%」。
fn build_cue_daily_quota(
  rem_pct: u8,
  used_pct: u8,
  remaining_amount: Option<f64>,
  limit_amount: Option<f64>,
) -> (Option<String>, Option<u8>, Option<QuotaDetail>) {
  let value = match (remaining_amount, limit_amount) {
    (Some(r), Some(l)) if l > 0.0 => format!(
      "剩余 {rem_pct}% ({}/{})",
      fmt_cue_credit_amount(r),
      fmt_cue_credit_amount(l)
    ),
    _ if rem_pct == 0 => "已用完".to_string(),
    _ => format!("剩余 {rem_pct}%"),
  };
  let text = format!("每日积分 · {value}");
  let detail = QuotaDetail {
    plan_label: "每日积分".to_string(),
    plan_value: value,
    plan_subtext: None,
    plan_used_percent: Some(used_pct),
    extra_label: None,
    extra_value: None,
    extra_subtext: None,
    extra_used_percent: None,
  };
  (Some(text), Some(rem_pct), Some(detail))
}

/// v31.7：旧接口 `UserService/GetAvailableCredits` 回退：同样只按「每周额度 · 剩余 XX%」展示
/// （用 refreshCredits ÷ maxRefreshCredits 算真实剩余百分比），去掉不准确的 `300/300` 与 `额外 988`；
/// 没有任何可算的上限字段时返回 None，绝不估算。
fn build_cue_quota(
  _user_info: &Value,
  credits: Option<&Value>,
  free_quota: Option<&Value>,
) -> (Option<String>, Option<u8>, Option<QuotaDetail>) {
  if let Some(c) = credits {
    let refresh = json_num(c, &["refreshCredits", "refresh_credits"]);
    let max_refresh = json_num(c, &["maxRefreshCredits", "max_refresh_credits"]);
    if let (Some(r), Some(m)) = (refresh, max_refresh) {
      if m > 0.0 {
        let rem_pct = ((r.max(0.0) / m) * 100.0).floor().clamp(0.0, 100.0) as u8;
        return build_cue_daily_quota(
          rem_pct,
          100u8.saturating_sub(rem_pct),
          Some(r.max(0.0)),
          Some(m),
        );
      }
    }
    return (None, None, None);
  }
  if let Some(fq) = free_quota {
    if let Some(left) = json_num(fq, &["leftQuota", "left_quota"]) {
      let left_i = left.max(0.0).round() as i64;
      // 只有剩余积分、没有总量/上限时不编造百分比；仅在已耗尽时给出明确的提示。
      if left_i <= 0 {
        return build_cue_daily_quota(0, 100, None, None);
      }
    }
  }
  (None, None, None)
}

fn parse_cue_agent_object(a: &Value) -> Option<crate::storage::CueAgentProfile> {
  let outer = a.as_object()?;
  // v31.6：兼容 `{"agent": {...}}` / `{"member": {...}}` 包裹形式。
  let looks_direct = ["sessionUid", "session_uid", "uid", "agentUid", "agent_uid", "id"]
    .iter()
    .any(|k| outer.get(*k).and_then(|v| v.as_str()).is_some());
  let obj = if looks_direct {
    outer
  } else {
    outer
      .get("agent")
      .or_else(|| outer.get("member"))
      .and_then(|v| v.as_object())
      .unwrap_or(outer)
  };
  let session_uid = obj
    .get("sessionUid")
    .or_else(|| obj.get("session_uid"))
    .and_then(|v| v.as_str())
    .map(str::trim)
    .filter(|s| !s.is_empty())?
    .to_string();
  let agent_uid = obj
    .get("uid")
    .or_else(|| obj.get("agentUid"))
    .or_else(|| obj.get("agent_uid"))
    .or_else(|| obj.get("id"))
    .and_then(|v| v.as_str())
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .unwrap_or(&session_uid)
    .to_string();
  let is_manus = obj
    .get("isManus")
    .or_else(|| obj.get("is_manus"))
    .and_then(|v| v.as_bool())
    .unwrap_or(false);
  let name = obj
    .get("name")
    .or_else(|| obj.get("displayName"))
    .or_else(|| obj.get("display_name"))
    .or_else(|| obj.get("title"))
    .and_then(|v| v.as_str())
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(|s| s.chars().take(48).collect::<String>())
    .unwrap_or_else(|| {
      if is_manus {
        "Manus".to_string()
      } else {
        "Cue Agent".to_string()
      }
    });
  let description = obj
    .get("description")
    .or_else(|| obj.get("bio"))
    .or_else(|| obj.get("role"))
    .and_then(|v| v.as_str())
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(|s| s.chars().take(160).collect::<String>());
  let avatar_url = obj
    .get("avatarUrl")
    .or_else(|| obj.get("avatar_url"))
    .or_else(|| obj.get("avatar"))
    .or_else(|| obj.get("iconUrl"))
    .or_else(|| {
      // v31.9：ICON_TYPE_URL 的官方头像直接在 `icon` 字段里（真实响应：Cue = ICON_TYPE_URL）。
      obj.get("icon").filter(|v| {
        v.as_str()
          .is_some_and(|s| s.starts_with("http://") || s.starts_with("https://") || s.starts_with("data:"))
      })
    })
    .and_then(|v| v.as_str())
    .map(str::trim)
    .filter(|s| s.starts_with("http://") || s.starts_with("https://") || s.starts_with("data:"))
    .map(ToString::to_string);
  // v31.9：真实 ListAgentsV2 响应里的官方头像字段：
  //   Cue → iconType=ICON_TYPE_URL（icon 缺省，回退 /logos/cue.png）
  //   市场分析师 → iconType=ICON_TYPE_CHARACTER, icon="background=%238c8c8c&shape=shape7&face=face10"
  let icon_type = obj
    .get("iconType")
    .or_else(|| obj.get("icon_type"))
    .and_then(|v| v.as_str())
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(ToString::to_string);
  let icon = obj
    .get("icon")
    .or_else(|| obj.get("iconKey"))
    .and_then(|v| v.as_str())
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(ToString::to_string);
  Some(crate::storage::CueAgentProfile {
    agent_uid,
    session_uid,
    name,
    description,
    avatar_url,
    icon_type,
    icon,
    is_manus,
    is_custom: false,
    is_channel: false,
    role_prompt: None,
  })
}

/// v31.5（需求 10）：从 JSON 对象里取首个非空字符串字段（字段名别名容错）。
fn cue_first_str(obj: &serde_json::Map<String, Value>, keys: &[&str]) -> Option<String> {
  for key in keys {
    if let Some(v) = obj.get(*key).and_then(|v| v.as_str()) {
      let clean = v.trim();
      if !clean.is_empty() {
        return Some(clean.to_string());
      }
    }
  }
  None
}

/// v31.5（需求 10）：解析 Cue 群聊（channel）条目。
/// 官方 `ListAgentsV2` 响应里 `channels` 条目的字段名尚未公开文档化，这里做常见别名容错：
/// - uid ← uid / channelUid / channel_uid / agentUid / agent_uid / id / channelId / channel_id / groupId / group_id / chatId / chat_id ...
/// - sessionUid ← sessionUid / session_uid / sessionId / session_id / conversationUid ...，缺省时退回 uid
/// - name ← name / title / displayName / display_name / nickname / channelName / groupName / chatName，缺省「Cue 群聊」
/// v31.6：若条目是嵌套包裹（`{"channel": {...}}` / `{"group": {...}}` / `{"chat": {...}}` / `{"room": {...}}` /
/// `{"session": {...}}`），先解包内部对象；内部缺名字时回退外层对象取值。
fn parse_cue_channel_object(a: &Value) -> Option<crate::storage::CueAgentProfile> {
  let outer = a.as_object()?;
  let inner = ["channel", "group", "chat", "room", "session"]
    .iter()
    .find_map(|k| outer.get(*k).and_then(|v| v.as_object()));
  let primary = inner.unwrap_or(outer);
  let pick = |keys: &[&str]| -> Option<String> {
    cue_first_str(primary, keys).or_else(|| {
      if inner.is_some() {
        cue_first_str(outer, keys)
      } else {
        None
      }
    })
  };
  let raw_uid = pick(&[
    "uid",
    "groupUid",
    "group_uid",
    "channelUid",
    "channel_uid",
    "channelId",
    "channel_id",
    "groupId",
    "group_id",
    "chatId",
    "chat_id",
    "roomId",
    "room_id",
    "agentUid",
    "agent_uid",
    "conversationId",
    "conversation_id",
    "id",
    "uuid",
  ]);
  let raw_session = pick(&[
    "sessionUid",
    "session_uid",
    "sessionId",
    "session_id",
    "conversationUid",
    "conversation_uid",
    "channelSessionUid",
    "channel_session_uid",
    "chatUid",
    "chat_uid",
    "groupSessionUid",
    "group_session_uid",
  ]);
  let agent_uid = raw_uid.or_else(|| raw_session.clone())?;
  let session_uid = raw_session.unwrap_or_else(|| agent_uid.clone());
  let name = pick(&[
    "name",
    "title",
    "displayName",
    "display_name",
    "nickname",
    "channelName",
    "channel_name",
    "groupName",
    "group_name",
    "chatName",
    "chat_name",
    "subject",
  ])
  .map(|s| s.chars().take(48).collect::<String>())
  .unwrap_or_else(|| "Cue 群聊".to_string());
  let description = pick(&["description", "bio", "about", "role", "intro", "summary"])
    .map(|s| s.chars().take(160).collect::<String>());
  let avatar_url = pick(&[
    "avatarUrl",
    "avatar_url",
    "avatar",
    "iconUrl",
    "icon_url",
    "icon",
    "channelAvatar",
    "channel_avatar",
    "groupAvatar",
    "group_avatar",
  ])
  .filter(|s| s.starts_with("http://") || s.starts_with("https://") || s.starts_with("data:"));
  Some(crate::storage::CueAgentProfile {
    agent_uid,
    session_uid,
    name,
    description,
    avatar_url,
    icon_type: None,
    icon: None,
    is_manus: false,
    is_custom: false,
    is_channel: true,
    role_prompt: None,
  })
}

pub fn parse_cue_agents_list(list_val: &Value) -> Vec<crate::storage::CueAgentProfile> {
  let mut out: Vec<crate::storage::CueAgentProfile> = Vec::new();
  let mut seen_sessions = HashSet::new();
  if let Some(arr) = list_val.get("agents").and_then(|v| v.as_array()) {
    for item in arr {
      if let Some(prof) = parse_cue_agent_object(item) {
        if seen_sessions.insert(prof.agent_uid.clone()) {
          out.push(prof);
        }
      }
    }
  }
  // v31.5（需求 10）：同一份 ListAgentsV2 响应里的 Cue 群聊（channels）也并入角色列表，
  // 排在 Agent 之后，下次同步时由 apply_remote_cue_agents 合并持久化。
  // v31.6：除 channels 外再容错检查 groups / groupList / group_list / chats / sessions 等数组；
  // 与已有 1v1 Agent 同会话的条目（例如 sessions 列表里的普通 Agent 会话）不重复当成群聊。
  for key in [
    "channels",
    "channelList",
    "channel_list",
    "groups",
    "groupList",
    "group_list",
    "chats",
    "chatList",
    "chat_list",
    "sessions",
    "sessionList",
    "session_list",
    "conversations",
  ] {
    let Some(arr) = list_val.get(key).and_then(|v| v.as_array()) else {
      continue;
    };
    for item in arr {
      if let Some(prof) = parse_cue_channel_object(item) {
        let dup_agent = out.iter().any(|p| {
          !p.is_channel && (p.agent_uid == prof.agent_uid || p.session_uid == prof.session_uid)
        });
        if dup_agent {
          continue;
        }
        if seen_sessions.insert(prof.agent_uid.clone()) {
          out.push(prof);
        }
      }
    }
  }
  out.sort_by_key(|p| if p.is_manus { 0 } else if !p.is_channel { 1 } else { 2 });
  out
}

/// v31.7（Cue 群聊）：解析 `agents.v1.AgentGroupsService/ListAgentGroups` 的响应。
/// 官方字段名未公开文档化，按常见别名容错：
/// - 数组容器：groups / agentGroups / agent_groups / items / data / list / result / groupList / group_list
///   （允许 data 内再嵌一层，顶层直接是数组也支持）；
/// - 群 uid：groupUid / group_uid / uid / id / groupId ...（复用 parse_cue_channel_object 的全套别名）；
/// - 会话 uid：sessionUid / session_uid / sessionId / session_id ...；
/// - 名称：name / title / groupName / group_name ...；
/// 全部输出为 `CueAgentProfile { is_channel: true, .. }`。
pub fn parse_cue_agent_groups_list(group_val: &Value) -> Vec<crate::storage::CueAgentProfile> {
  fn collect_group_items(val: &Value, depth: usize, out: &mut Vec<Value>) {
    if depth > 3 {
      return;
    }
    match val {
      Value::Array(arr) => {
        for item in arr {
          out.push(item.clone());
        }
      }
      Value::Object(map) => {
        for key in [
          "groups",
          "agentGroups",
          "agent_groups",
          "items",
          "data",
          "list",
          "result",
          "groupList",
          "group_list",
        ] {
          if let Some(child) = map.get(key) {
            if child.is_array() || child.is_object() {
              collect_group_items(child, depth + 1, out);
            }
          }
        }
      }
      _ => {}
    }
  }
  let mut items: Vec<Value> = Vec::new();
  collect_group_items(group_val, 0, &mut items);
  let mut out: Vec<crate::storage::CueAgentProfile> = Vec::new();
  let mut seen: HashSet<String> = HashSet::new();
  for item in &items {
    if let Some(prof) = parse_cue_channel_object(item) {
      if seen.insert(prof.agent_uid.clone()) {
        out.push(prof);
      }
    }
  }
  out
}

pub async fn list_cue_agents(
  proxy_url: Option<&url::Url>,
  cookie_header: &str,
) -> ProtocolOutcome<Vec<crate::storage::CueAgentProfile>> {
  let token = extract_cue_token(cookie_header);
  if token.is_none() && cookie_header.trim().is_empty() {
    return ProtocolOutcome::NeedsAuth("未找到有效的 Cue 登录凭据".to_string());
  }
  let client = match build_protocol_http_client(proxy_url, 20) {
    Ok(c) => c,
    Err(e) => return ProtocolOutcome::FallbackWebView(e),
  };
  let list_val = match cue_rpc_post(
    &client,
    proxy_url,
    cookie_header,
    token.as_deref(),
    "agents.v1.AgentsService/ListAgentsV2",
    serde_json::json!({
      "agentsOffset": 0,
      "agentsLimit": 100,
      "channelsOffset": 0,
      "channelsLimit": 100
    }),
    true,
  )
  .await
  {
    ProtocolOutcome::Ok(v) => v,
    ProtocolOutcome::NeedsAuth(m) => return ProtocolOutcome::NeedsAuth(m),
    ProtocolOutcome::FallbackWebView(m) => return ProtocolOutcome::FallbackWebView(m),
    ProtocolOutcome::NeedsApproval { .. } => unreachable!(),
  };

  let mut agents = parse_cue_agents_list(&list_val);
  // v31.8：ListAgentsV2 的 id -> name 写入动态 Agent 名字缓存（绝不硬编码 agent 名）。
  cache_cue_agent_names(&agents);
  // v34（修改协议聊天机器人特征）：ListAgentsV2 之后的两步探测互不依赖——
  //   A) InitManusAgent（仅当列表里没有非频道 Agent 时才需要）；
  //   B) ListAgentGroups（Cue 群聊不在 ListAgentsV2 响应里，单独调）；
  // 随机决定先后顺序，且每步前插入 150–550ms 随机抖动，避免固定脚本节拍。
  let need_init_agent = !agents.iter().any(|p| !p.is_channel);
  let mut group_vals: Vec<Value> = Vec::new();
  let groups_first = crate::protocol_client::jitter_ms(0, 1) == 0;
  for step in 0..2 {
    let do_groups = (step == 0) == groups_first;
    if do_groups {
      if group_vals.is_empty() {
        crate::protocol_client::cue_step_jitter().await;
        for body in [serde_json::json!({ "offset": 0, "limit": 100 })] {
          match cue_rpc_post(
            &client,
            proxy_url,
            cookie_header,
            token.as_deref(),
            "agents.v1.AgentGroupsService/ListAgentGroups",
            body,
            true,
          )
          .await
          {
            ProtocolOutcome::Ok(v) => {
              group_vals.push(v);
              break;
            }
            ProtocolOutcome::NeedsAuth(_) => break,
            _ => {}
          }
        }
      }
    } else if need_init_agent {
      crate::protocol_client::cue_step_jitter().await;
      if let ProtocolOutcome::Ok(init_val) = cue_rpc_post(
        &client,
        proxy_url,
        cookie_header,
        token.as_deref(),
        "agents.v1.AgentsService/InitManusAgent",
        serde_json::json!({}),
        false,
      )
      .await
      {
        if let Some(prof) = init_val.get("agent").and_then(parse_cue_agent_object) {
          agents.push(prof);
        }
      }
    }
  }

  let mut added_group = false;
  for gv in &group_vals {
    for prof in parse_cue_agent_groups_list(gv) {
      let dup = agents
        .iter()
        .any(|p| p.agent_uid == prof.agent_uid || p.session_uid == prof.session_uid);
      if !dup {
        agents.push(prof);
        added_group = true;
      }
    }
  }
  if added_group {
    agents.sort_by_key(|p| if p.is_manus { 0 } else if !p.is_channel { 1 } else { 2 });
  }
  cache_cue_agent_names(&agents);
  ProtocolOutcome::Ok(agents)
}

/// v31.10：按 Cue 官方 ICON_TYPE_CHARACTER 头像格式生成随机吉祥物描述符。
/// 取值直接取自 Cue 官方前端 JS（1whq8rwd_iu5k.js）：
///   背景色 #8c8c8c / #5f9fe8 / #db665a / #efb63c / #aa7a64；
///   身形 shape1..shape10；表情 face1..face10；
///   官方 URLSearchParams 编码形如 `background=%238c8c8c&shape=shape7&face=face10`。
#[cfg_attr(not(any(desktop, mobile)), allow(dead_code))]
pub fn gen_cue_character_icon(seed: &str) -> String {
  const BGS: [&str; 5] = ["8c8c8c", "5f9fe8", "db665a", "efb63c", "aa7a64"];
  const SHAPES: [&str; 10] = [
    "shape1", "shape2", "shape3", "shape4", "shape5", "shape6", "shape7", "shape8", "shape9",
    "shape10",
  ];
  const FACES: [&str; 10] = [
    "face1", "face2", "face3", "face4", "face5", "face6", "face7", "face8", "face9", "face10",
  ];
  let mut hash: u64 = 0xcbf29ce484222325;
  if seed.is_empty() {
    hash ^= now_ms();
  } else {
    for b in seed.as_bytes() {
      hash ^= u64::from(*b);
      hash = hash.wrapping_mul(0x100000001b3);
    }
    hash ^= now_ms();
    hash = hash.wrapping_mul(0x100000001b3);
  }
  let bg = BGS[(hash % 5) as usize];
  let shape = SHAPES[((hash / 5) % 10) as usize];
  let face = FACES[((hash / 50) % 10) as usize];
  format!("background=%23{bg}&shape={shape}&face={face}")
}

/// v31.10（需求 1）：`+ 角色` 真正在 Cue 远端创建独立 Agent。
/// 官方前端同款流程（Cue 公开前端 JS `createAgentV2` 调用）：
///  1) `agents.v1.AgentsService/CreateAgentV2`
///     body: { name, instruction?, icon, iconType: "ICON_TYPE_CHARACTER",
///             assets: { phoneNumber: "", pcId: "", enablePayment: false } }
///     → 响应 { agent: Agent }，agent.id 即新 Agent 的 agent_uid，agent.sessionUid 为独立会话；
///  2) 官方紧接着调 `agents.v1.AgentsService/UpdateAgent` 落定 name / icon / iconType。
/// 只有服务端真的返回 agent.id + sessionUid 才返回 Ok，绝不伪造成功。
#[cfg_attr(not(any(desktop, mobile)), allow(dead_code))]
pub async fn create_cue_remote_agent(
  proxy_url: Option<&url::Url>,
  cookie_header: &str,
  name: &str,
  instruction: Option<&str>,
) -> ProtocolOutcome<crate::storage::CueAgentProfile> {
  let token = extract_cue_token(cookie_header);
  if token.is_none() && cookie_header.trim().is_empty() {
    return ProtocolOutcome::NeedsAuth("未找到有效的 Cue 登录凭据".to_string());
  }
  let client = match build_protocol_http_client(proxy_url, 30) {
    Ok(c) => c,
    Err(e) => return ProtocolOutcome::FallbackWebView(e),
  };
  let icon = gen_cue_character_icon(name);
  let mut body = serde_json::json!({
    "name": name,
    "icon": icon,
    "iconType": "ICON_TYPE_CHARACTER",
    "assets": { "phoneNumber": "", "pcId": "", "enablePayment": false }
  });
  if let Some(ins) = instruction.map(str::trim).filter(|s| !s.is_empty()) {
    body["instruction"] = Value::String(ins.to_string());
  }
  let created = match cue_rpc_post(
    &client,
    proxy_url,
    cookie_header,
    token.as_deref(),
    "agents.v1.AgentsService/CreateAgentV2",
    body,
    false,
  )
  .await
  {
    ProtocolOutcome::Ok(v) => v,
    ProtocolOutcome::NeedsAuth(m) => return ProtocolOutcome::NeedsAuth(m),
    ProtocolOutcome::FallbackWebView(m) => return ProtocolOutcome::FallbackWebView(m),
    ProtocolOutcome::NeedsApproval { .. } => {
      return ProtocolOutcome::FallbackWebView("Cue 创建 Agent 需要授权确认".to_string())
    }
  };
  let Some(agent_val) = created.get("agent").filter(|v| v.is_object()) else {
    return ProtocolOutcome::FallbackWebView(
      "Cue 创建 Agent 未返回 agent 对象（服务端可能拒绝了本次创建）".to_string(),
    );
  };
  let Some(mut prof) = parse_cue_agent_object(agent_val) else {
    return ProtocolOutcome::FallbackWebView(
      "Cue 创建 Agent 的响应缺少 id 或 sessionUid，未创建成功".to_string(),
    );
  };
  // 官方流程：CreateAgentV2 后紧接 UpdateAgent 落定名字/头像（尽力而为，CreateAgentV2 已带最终名字）。
  let _ = cue_rpc_post(
    &client,
    proxy_url,
    cookie_header,
    token.as_deref(),
    "agents.v1.AgentsService/UpdateAgent",
    serde_json::json!({
      "id": prof.agent_uid,
      "name": name,
      "icon": icon,
      "iconType": "ICON_TYPE_CHARACTER"
    }),
    true,
  )
  .await;
  prof.name = name.to_string();
  prof.icon_type = Some("ICON_TYPE_CHARACTER".to_string());
  prof.icon = Some(icon);
  prof.is_custom = false;
  prof.is_channel = false;
  ProtocolOutcome::Ok(prof)
}

/// v31.10（需求 2）：解析 `agents.v1.AgentGroupsService/GetAgentGroup` 响应。
/// 响应结构（来自 Cue 官方 proto 描述符 agents/v1/agent_groups.proto）：
///   { group: AgentGroup{ id, name, sessionUid, members:[{agentId, sessionId, memberEpoch, joinedOrder}], ... },
///     agents: [AgentGroupAgentInfo{ agentId, name, email, icon, sessionUid, ownerUserId, iconType }] }
#[cfg_attr(not(any(desktop, mobile)), allow(dead_code))]
pub fn parse_cue_group_members_view(
  group_id: &str,
  fallback_name: &str,
  val: &Value,
) -> crate::storage::CueGroupMembersView {
  use crate::storage::{CueGroupMemberInfo, CueGroupMembersView};
  let group_obj = val.get("group").filter(|v| v.is_object());
  let mut group_name = fallback_name.to_string();
  let mut order: Vec<(String, Option<u64>, Option<String>)> = Vec::new();
  if let Some(g) = group_obj {
    if let Some(n) = g
      .get("name")
      .and_then(|v| v.as_str())
      .map(str::trim)
      .filter(|s| !s.is_empty())
    {
      group_name = n.to_string();
    }
    if let Some(arr) = g.get("members").and_then(|v| v.as_array()) {
      for m in arr {
        let aid = m
          .get("agentId")
          .or_else(|| m.get("agent_id"))
          .and_then(|v| v.as_str())
          .map(str::trim)
          .filter(|s| !s.is_empty())
          .map(str::to_string);
        if let Some(aid) = aid {
          let joined = m
            .get("joinedOrder")
            .or_else(|| m.get("joined_order"))
            .and_then(|v| {
              v.as_str()
                .and_then(|s| s.parse::<u64>().ok())
                .or_else(|| v.as_u64())
            });
          let sess = m
            .get("sessionId")
            .or_else(|| m.get("session_id"))
            .and_then(|v| v.as_str())
            .map(str::to_string);
          order.push((aid, joined, sess));
        }
      }
    }
  }
  let mut infos: Vec<CueGroupMemberInfo> = Vec::new();
  if let Some(arr) = val.get("agents").and_then(|v| v.as_array()) {
    for a in arr {
      let aid = a
        .get("agentId")
        .or_else(|| a.get("agent_id"))
        .or_else(|| a.get("id"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
      let Some(aid) = aid else { continue };
      if infos.iter().any(|i| i.agent_id == aid) {
        continue;
      }
      let meta = order.iter().find(|(id, _, _)| id == aid);
      let name = a
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(aid)
        .to_string();
      infos.push(CueGroupMemberInfo {
        agent_id: aid.to_string(),
        name,
        email: a
          .get("email")
          .and_then(|v| v.as_str())
          .map(str::trim)
          .filter(|s| !s.is_empty())
          .map(str::to_string),
        icon_type: a
          .get("iconType")
          .or_else(|| a.get("icon_type"))
          .and_then(|v| v.as_str())
          .map(str::trim)
          .filter(|s| !s.is_empty())
          .map(str::to_string),
        icon: a
          .get("icon")
          .and_then(|v| v.as_str())
          .map(str::trim)
          .filter(|s| !s.is_empty())
          .map(str::to_string),
        session_uid: a
          .get("sessionUid")
          .or_else(|| a.get("session_uid"))
          .and_then(|v| v.as_str())
          .map(str::trim)
          .filter(|s| !s.is_empty())
          .map(str::to_string)
          .or_else(|| meta.and_then(|m| m.2.clone())),
        joined_order: meta.and_then(|m| m.1),
      });
    }
  }
  for (aid, joined, sess) in &order {
    if !infos.iter().any(|i| &i.agent_id == aid) {
      infos.push(CueGroupMemberInfo {
        agent_id: aid.clone(),
        name: aid.clone(),
        email: None,
        icon_type: None,
        icon: None,
        session_uid: sess.clone(),
        joined_order: *joined,
      });
    }
  }
  infos.sort_by_key(|m| m.joined_order.unwrap_or(u64::MAX));
  CueGroupMembersView {
    group_id: group_id.to_string(),
    name: group_name,
    members: infos,
  }
}

/// v31.10（需求 2）：调用 `agents.v1.AgentGroupsService/GetAgentGroup { id }` 读取群成员。
#[cfg_attr(not(any(desktop, mobile)), allow(dead_code))]
pub async fn fetch_cue_group_members(
  proxy_url: Option<&url::Url>,
  cookie_header: &str,
  group_id: &str,
  fallback_name: &str,
) -> ProtocolOutcome<crate::storage::CueGroupMembersView> {
  let token = extract_cue_token(cookie_header);
  if token.is_none() && cookie_header.trim().is_empty() {
    return ProtocolOutcome::NeedsAuth("未找到有效的 Cue 登录凭据".to_string());
  }
  let client = match build_protocol_http_client(proxy_url, 20) {
    Ok(c) => c,
    Err(e) => return ProtocolOutcome::FallbackWebView(e),
  };
  match cue_rpc_post(
    &client,
    proxy_url,
    cookie_header,
    token.as_deref(),
    "agents.v1.AgentGroupsService/GetAgentGroup",
    serde_json::json!({ "id": group_id }),
    true,
  )
  .await
  {
    ProtocolOutcome::Ok(v) => {
      ProtocolOutcome::Ok(parse_cue_group_members_view(group_id, fallback_name, &v))
    }
    ProtocolOutcome::NeedsAuth(m) => ProtocolOutcome::NeedsAuth(m),
    ProtocolOutcome::FallbackWebView(m) => ProtocolOutcome::FallbackWebView(m),
    ProtocolOutcome::NeedsApproval { .. } => {
      ProtocolOutcome::FallbackWebView("Cue 读取群成员需要授权确认".to_string())
    }
  }
}

/// v31.10（需求 2）：调用 `agents.v1.AgentGroupsService/BatchAddAgentGroupMember { groupId, agentIds }`。
/// 返回 `failedAgents: [{ agentId, error }]`（空 = 全部添加成功）。
#[cfg_attr(not(any(desktop, mobile)), allow(dead_code))]
pub async fn batch_add_cue_group_members(
  proxy_url: Option<&url::Url>,
  cookie_header: &str,
  group_id: &str,
  agent_ids: &[String],
) -> ProtocolOutcome<Vec<(String, String)>> {
  let token = extract_cue_token(cookie_header);
  if token.is_none() && cookie_header.trim().is_empty() {
    return ProtocolOutcome::NeedsAuth("未找到有效的 Cue 登录凭据".to_string());
  }
  let client = match build_protocol_http_client(proxy_url, 20) {
    Ok(c) => c,
    Err(e) => return ProtocolOutcome::FallbackWebView(e),
  };
  match cue_rpc_post(
    &client,
    proxy_url,
    cookie_header,
    token.as_deref(),
    "agents.v1.AgentGroupsService/BatchAddAgentGroupMember",
    serde_json::json!({ "groupId": group_id, "agentIds": agent_ids }),
    false,
  )
  .await
  {
    ProtocolOutcome::Ok(v) => {
      let mut failed: Vec<(String, String)> = Vec::new();
      if let Some(arr) = v
        .get("failedAgents")
        .or_else(|| v.get("failed_agents"))
        .and_then(|x| x.as_array())
      {
        for f in arr {
          let aid = f
            .get("agentId")
            .or_else(|| f.get("agent_id"))
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
          let err = f
            .get("error")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
          failed.push((aid, err));
        }
      }
      ProtocolOutcome::Ok(failed)
    }
    ProtocolOutcome::NeedsAuth(m) => ProtocolOutcome::NeedsAuth(m),
    ProtocolOutcome::FallbackWebView(m) => ProtocolOutcome::FallbackWebView(m),
    ProtocolOutcome::NeedsApproval { .. } => {
      ProtocolOutcome::FallbackWebView("Cue 添加群成员需要授权确认".to_string())
    }
  }
}

/// v31.10（需求 2）：调用 `agents.v1.AgentGroupsService/RemoveAgentFromAgentGroup { groupId, agentId }`。
#[cfg_attr(not(any(desktop, mobile)), allow(dead_code))]
pub async fn remove_cue_group_member(
  proxy_url: Option<&url::Url>,
  cookie_header: &str,
  group_id: &str,
  agent_id: &str,
) -> ProtocolOutcome<()> {
  let token = extract_cue_token(cookie_header);
  if token.is_none() && cookie_header.trim().is_empty() {
    return ProtocolOutcome::NeedsAuth("未找到有效的 Cue 登录凭据".to_string());
  }
  let client = match build_protocol_http_client(proxy_url, 20) {
    Ok(c) => c,
    Err(e) => return ProtocolOutcome::FallbackWebView(e),
  };
  match cue_rpc_post(
    &client,
    proxy_url,
    cookie_header,
    token.as_deref(),
    "agents.v1.AgentGroupsService/RemoveAgentFromAgentGroup",
    serde_json::json!({ "groupId": group_id, "agentId": agent_id }),
    false,
  )
  .await
  {
    ProtocolOutcome::Ok(_) => ProtocolOutcome::Ok(()),
    ProtocolOutcome::NeedsAuth(m) => ProtocolOutcome::NeedsAuth(m),
    ProtocolOutcome::FallbackWebView(m) => ProtocolOutcome::FallbackWebView(m),
    ProtocolOutcome::NeedsApproval { .. } => {
      ProtocolOutcome::FallbackWebView("Cue 移出群成员需要授权确认".to_string())
    }
  }
}

/// v31.10（需求 2）：调用 `agents.v1.AgentGroupsService/UpdateAgentGroup { id, name }` 修改群名。
#[cfg_attr(not(any(desktop, mobile)), allow(dead_code))]
pub async fn rename_cue_agent_group(
  proxy_url: Option<&url::Url>,
  cookie_header: &str,
  group_id: &str,
  name: &str,
) -> ProtocolOutcome<()> {
  let token = extract_cue_token(cookie_header);
  if token.is_none() && cookie_header.trim().is_empty() {
    return ProtocolOutcome::NeedsAuth("未找到有效的 Cue 登录凭据".to_string());
  }
  let client = match build_protocol_http_client(proxy_url, 20) {
    Ok(c) => c,
    Err(e) => return ProtocolOutcome::FallbackWebView(e),
  };
  match cue_rpc_post(
    &client,
    proxy_url,
    cookie_header,
    token.as_deref(),
    "agents.v1.AgentGroupsService/UpdateAgentGroup",
    serde_json::json!({ "id": group_id, "name": name }),
    false,
  )
  .await
  {
    ProtocolOutcome::Ok(_) => ProtocolOutcome::Ok(()),
    ProtocolOutcome::NeedsAuth(m) => ProtocolOutcome::NeedsAuth(m),
    ProtocolOutcome::FallbackWebView(m) => ProtocolOutcome::FallbackWebView(m),
    ProtocolOutcome::NeedsApproval { .. } => {
      ProtocolOutcome::FallbackWebView("Cue 修改群名需要授权确认".to_string())
    }
  }
}

/// V1.1.22（第 8 项）：按 sessionUid 生成标准 Cue 会话 thread_url。
pub fn thread_url_for_session_uid(session_uid: &str) -> String {
  format!("{CUE_WEB_ORIGIN}/chat/{}", session_uid.trim())
}

/// V1.1.22（第 8 项）：从绑定的 thread_url 严格提取 sessionUid —— 只认明确绑定，绝不猜。
pub fn strict_session_uid_from_thread(bound_thread_url: Option<&str>) -> Option<String> {
  bound_thread_url
    .and_then(extract_session_uid_from_url)
    .map(|s| s.trim().to_string())
    .filter(|s| !s.is_empty())
}

/// V1.1.22（第 8 项）：严格解析会话 —— 只认绑定 thread_url 中明确给出的 sessionUid，没有就失败；
/// 绝不回退 ListAgentsV2 去猜一个「首选 Agent 会话」（那会把群聊成员的发/拉都落到账号主 1v1 会话上，导致 Cue 单聊 ↔ 群聊串台）。
async fn resolve_session_uid_strict(bound_thread_url: Option<&str>) -> ProtocolOutcome<(String, String)> {
  if let Some(uid) = strict_session_uid_from_thread(bound_thread_url) {
    return ProtocolOutcome::Ok((uid.clone(), thread_url_for_session_uid(&uid)));
  }
  ProtocolOutcome::FallbackWebView(
    "Cue 会话未绑定（缺少明确的 sessionUid 绑定，已拒绝兜底猜会话，防单聊/群聊串台）".to_string(),
  )
}

/// V1.1.22（第 8 项）：检查一帧 Socket.IO 载荷里是否带了「别的会话」的 session 标识（顶层 sessionId 之外的嵌套字段兜底）。
/// 返回 Some(foreign_sid) 表示该帧属于其他会话，必须整帧丢弃。
fn foreign_session_id_in_payload(payload: &Value, target_session_uid: &str) -> Option<String> {
  const KEYS: [&str; 6] = ["sessionId", "sessionUid", "session_uid", "session_id", "conversationId", "conversation_id"];
  let check_obj = |obj: &serde_json::Map<String, Value>| -> Option<String> {
    for k in KEYS {
      if let Some(v) = obj.get(k).and_then(|x| x.as_str()) {
        let sid = v.trim();
        if !sid.is_empty() && sid != target_session_uid {
          return Some(sid.to_string());
        }
      }
    }
    None
  };
  if let Some(obj) = payload.as_object() {
    if let Some(hit) = check_obj(obj) {
      return Some(hit);
    }
    if let Some(ev) = obj.get("event").and_then(|v| v.as_object()) {
      if let Some(hit) = check_obj(ev) {
        return Some(hit);
      }
      if let Some(msg) = ev.get("message").and_then(|v| v.as_object()) {
        if let Some(hit) = check_obj(msg) {
          return Some(hit);
        }
      }
    }
  }
  None
}

async fn resolve_session_uid(
  client: &reqwest::Client,
  proxy_url: Option<&url::Url>,
  cookie_header: &str,
  token: Option<&str>,
  bound_thread_url: Option<&str>,
) -> ProtocolOutcome<(String, String)> {
  if let Some(bound) = bound_thread_url.and_then(extract_session_uid_from_url) {
    let url = format!("{CUE_WEB_ORIGIN}/chat/{bound}");
    return ProtocolOutcome::Ok((bound, url));
  }

  let list_val = match cue_rpc_post(
    client,
    proxy_url,
    cookie_header,
    token,
    "agents.v1.AgentsService/ListAgentsV2",
    serde_json::json!({
      "agentsOffset": 0,
      "agentsLimit": 100,
      "channelsOffset": 0,
      "channelsLimit": 100
    }),
    true,
  )
  .await
  {
    ProtocolOutcome::Ok(v) => v,
    ProtocolOutcome::NeedsAuth(m) => return ProtocolOutcome::NeedsAuth(m),
    ProtocolOutcome::FallbackWebView(m) => return ProtocolOutcome::FallbackWebView(m),
    ProtocolOutcome::NeedsApproval { .. } => unreachable!(),
  };

  let agents = list_val
    .get("agents")
    .and_then(|v| v.as_array())
    .cloned()
    .unwrap_or_default();
  let preferred = agents
    .iter()
    .find(|a| {
      a.get("isManus").and_then(|v| v.as_bool()).unwrap_or(false)
        && a
          .get("sessionUid")
          .and_then(|v| v.as_str())
          .map(|s| !s.trim().is_empty())
          .unwrap_or(false)
    })
    .or_else(|| {
      agents.iter().find(|a| {
        a.get("sessionUid")
          .and_then(|v| v.as_str())
          .map(|s| !s.trim().is_empty())
          .unwrap_or(false)
      })
    });

  if let Some(uid) = preferred
    .and_then(|a| a.get("sessionUid"))
    .and_then(|v| v.as_str())
    .map(|s| s.trim().to_string())
  {
    let url = format!("{CUE_WEB_ORIGIN}/chat/{uid}");
    return ProtocolOutcome::Ok((uid, url));
  }

  // v34：没有现成 Agent 会话要新建时，先插 150–550ms 随机抖动再打 InitManusAgent。
  crate::protocol_client::cue_step_jitter().await;
  let init_val = match cue_rpc_post(
    client,
    proxy_url,
    cookie_header,
    token,
    "agents.v1.AgentsService/InitManusAgent",
    serde_json::json!({}),
    false,
  )
  .await
  {
    ProtocolOutcome::Ok(v) => v,
    ProtocolOutcome::NeedsAuth(m) => return ProtocolOutcome::NeedsAuth(m),
    ProtocolOutcome::FallbackWebView(m) => return ProtocolOutcome::FallbackWebView(m),
    ProtocolOutcome::NeedsApproval { .. } => unreachable!(),
  };

  if let Some(uid) = init_val
    .get("agent")
    .and_then(|a| a.get("sessionUid"))
    .and_then(|v| v.as_str())
    .map(|s| s.trim().to_string())
    .filter(|s| !s.is_empty())
  {
    let url = format!("{CUE_WEB_ORIGIN}/chat/{uid}");
    return ProtocolOutcome::Ok((uid, url));
  }

  ProtocolOutcome::FallbackWebView("Cue 未找到可用 Agent 会话".to_string())
}

#[derive(Debug, Clone)]
pub struct CueRemoteMessage {
  pub id: String,
  pub role: String,
  pub content: String,
  pub created_at_ms: u64,
  pub attachments: Vec<(String, Option<String>, Option<String>)>,
  /// v31.5（需求 10）：Cue 群聊（channel）多成员场景下的发送者显示名（字段名容错提取，缺失为 None）。
  pub sender_name: Option<String>,
  /// v31.8：发送者 Agent 的 id（从 groupMessage.sender.id 或 event.senderId 提取），
  /// 供上层按动态 agentId -> name 映射补全名字，并在遇到未知 id 时触发 ListAgentsV2 自动刷新。
  pub sender_agent_id: Option<String>,
}

/// v31.8：Cue 单次发送里每个 Agent 的独立回复气泡（按 messageEventId 拆分，不再拼成一条）。
#[derive(Debug, Clone)]
pub struct CueReplyBubble {
  pub remote_id: String,
  pub text: String,
  pub sender_name: Option<String>,
  pub sender_agent_id: Option<String>,
  pub created_at_ms: u64,
  pub media: Vec<GroupMediaAttachment>,
}

#[derive(Debug, Clone)]
pub struct CueSendResult {
  pub reply: ProtocolReply,
  pub last_event_id: Option<String>,
  pub user_remote_id: Option<String>,
  pub assistant_remote_id: Option<String>,
  /// v31.5（需求 10）：本次回复事件里能识别到的发送成员显示名（群聊时可能包含；1v1 通常为空）。
  pub sender_name: Option<String>,
  /// v31.8：按 messageEventId 拆分的独立气泡列表（群聊里多个 Agent 各自一条）。
  pub bubbles: Vec<CueReplyBubble>,
}

/// v31.9：Cue 流式输出中单个消息/Agent 气泡的实时状态（供前端立刻按 Agent 拆泡，而不是等整轮结束）。
#[derive(Debug, Clone, Default)]
pub struct CueStreamBubble {
  pub remote_id: String,
  pub text: String,
  pub sender_agent_id: Option<String>,
  pub sender_name: Option<String>,
  pub created_at_ms: u64,
  /// 该条消息是否已收到完整的 `chat` 事件（群聊里每个 Agent 都发完整 chat 事件）。
  pub done: bool,
}

/// v31.9：一次 Cue 流式快照：各 Agent 独立气泡 + 当前正在思考/输入中的 Agent id 列表。
#[derive(Debug, Clone, Default)]
pub struct CueStreamUpdate {
  pub bubbles: Vec<CueStreamBubble>,
  pub typing_agent_ids: Vec<String>,
  pub group_active: bool,
}

// ---------- v31.8：Cue Agent 动态名字缓存（agentId -> name，每账号动态抓取，绝不硬编码） ----------

fn cue_agent_name_cache() -> &'static Mutex<HashMap<String, String>> {
  static CACHE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
  CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// v31.12：session_uid / 别名 id -> 文件名（用于 1v1 事件里只带 session_uid 或短 id 时仍能还原真实 Agent 名称）。
fn cue_agent_alias_cache() -> &'static Mutex<HashMap<String, String>> {
  static CACHE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
  CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn clean_cached_agent_name(raw: &str) -> Option<String> {
  let t = raw.trim();
  if t.is_empty() || t.eq_ignore_ascii_case("user") || t.eq_ignore_ascii_case("assistant") {
    None
  } else {
    Some(t.chars().take(64).collect())
  }
}

/// v31.12：看起来像原始短 hex/uid 的字符串（如 `47dad2`、22/24 位 hex），绝不能当作显示名。
pub fn looks_like_raw_cue_id(raw: &str) -> bool {
  let t = raw.trim();
  if t.len() < 4 || t.len() > 40 {
    return false;
  }
  t.chars().all(|c| c.is_ascii_hexdigit() || c == '-') && t.chars().any(|c| c.is_ascii_digit())
}

/// 把已知 Agent（ListAgentsV2 / 账号本地角色列表）的 agent_uid / session_uid -> name 写入动态缓存。
pub fn cache_cue_agent_names(agents: &[crate::storage::CueAgentProfile]) {
  let Ok(mut map) = cue_agent_name_cache().lock() else {
    return;
  };
  let Ok(mut aliases) = cue_agent_alias_cache().lock() else {
    return;
  };
  for ag in agents {
    let id = ag.agent_uid.trim();
    let sid = ag.session_uid.trim();
    let Some(name) = clean_cached_agent_name(&ag.name) else {
      continue;
    };
    if !id.is_empty() {
      map.insert(id.to_string(), name.clone());
    }
    if !sid.is_empty() {
      aliases.insert(sid.to_string(), name.clone());
    }
    // 群聊也登记（群成员里会有它的名字），但 1v1 名字缓存仍按 agent 优先。
    if ag.is_channel && !id.is_empty() {
      aliases.entry(id.to_string()).or_insert(name);
    }
  }
}

pub fn cache_cue_agent_name_pair(agent_id: &str, name: &str) {
  let id = agent_id.trim();
  if id.is_empty() || looks_like_raw_cue_id(name) {
    return;
  }
  if let Some(name) = clean_cached_agent_name(name) {
    if let Ok(mut map) = cue_agent_name_cache().lock() {
      map.insert(id.to_string(), name);
    }
  }
}

pub fn cached_cue_agent_name(agent_id: &str) -> Option<String> {
  let id = agent_id.trim();
  if id.is_empty() {
    return None;
  }
  if let Ok(map) = cue_agent_name_cache().lock() {
    if let Some(n) = map.get(id) {
      return Some(n.clone());
    }
  }
  if let Ok(aliases) = cue_agent_alias_cache().lock() {
    if let Some(n) = aliases.get(id) {
      return Some(n.clone());
    }
  }
  // v31.12：容错匹配——远端事件偶尔只带 agent id 的尾部短码或 session 前缀。
  if id.len() >= 4 {
    if let Ok(map) = cue_agent_name_cache().lock() {
      for (k, v) in map.iter() {
        if k == id || k.ends_with(id) || (id.len() >= 6 && k.starts_with(id)) {
          return Some(v.clone());
        }
      }
    }
    if let Ok(aliases) = cue_agent_alias_cache().lock() {
      for (k, v) in aliases.iter() {
        if k.ends_with(id) || (id.len() >= 6 && k.starts_with(id)) {
          return Some(v.clone());
        }
      }
    }
  }
  None
}

/// 从任意 Cue JSON（sessionView / WS 帧 / groupUpdated invitees）里扫描 `{ agentId, name }`
/// 与 `invitees: [{ agentId, name }]` 这类结构，把 agentId -> name 记进动态缓存。
pub fn record_cue_agent_names_from_json(value: &Value) {
  fn walk(v: &Value, depth: usize, out: &mut Vec<(String, String)>) {
    if depth > 14 || out.len() >= 64 {
      return;
    }
    match v {
      Value::Object(map) => {
        let id = map
          .get("agentId")
          .or_else(|| map.get("agent_id"))
          .and_then(|v| v.as_str());
        let name = map.get("name").and_then(|v| v.as_str());
        if let (Some(id), Some(name)) = (id, name) {
          out.push((id.to_string(), name.to_string()));
        }
        for child in map.values() {
          walk(child, depth + 1, out);
        }
      }
      Value::Array(arr) => {
        for child in arr {
          walk(child, depth + 1, out);
        }
      }
      _ => {}
    }
  }
  let mut pairs: Vec<(String, String)> = Vec::new();
  walk(value, 0, &mut pairs);
  if pairs.is_empty() {
    return;
  }
  let Ok(mut map) = cue_agent_name_cache().lock() else {
    return;
  };
  for (id, name) in pairs {
    let id = id.trim();
    if id.is_empty() {
      continue;
    }
    if let Some(name) = clean_cached_agent_name(&name) {
      map.insert(id.to_string(), name);
    }
  }
}

fn group_message_obj(ev: &serde_json::Map<String, Value>) -> Option<&serde_json::Map<String, Value>> {
  ev.get("groupMessage").and_then(|v| v.as_object())
}

/// v31.8：群聊事件里 `groupMessage.sender.type == "user"` 或顶层 `sender == "user"` 均按用户消息。
fn event_sender_is_user(ev: &serde_json::Map<String, Value>) -> bool {
  if ev
    .get("sender")
    .and_then(|v| v.as_str())
    .is_some_and(|s| s.eq_ignore_ascii_case("user"))
  {
    return true;
  }
  group_message_obj(ev)
    .and_then(|gm| gm.get("sender"))
    .and_then(|s| s.as_object())
    .and_then(|s| s.get("type"))
    .and_then(|v| v.as_str())
    .is_some_and(|t| t.eq_ignore_ascii_case("user"))
}

/// v31.8：提取 assistant 消息的 Agent id：优先 `groupMessage.sender.id`（仅 type == "agent"），
/// 否则用顶层 `senderId`（1v1 与群聊的 assistant 事件都带，user 消息不会走这里）。
fn extract_event_sender_agent_id(ev: &serde_json::Map<String, Value>) -> Option<String> {
  if event_sender_is_user(ev) {
    return None;
  }
  if let Some(gm) = group_message_obj(ev) {
    if let Some(sender) = gm.get("sender").and_then(|v| v.as_object()) {
      let t = sender.get("type").and_then(|v| v.as_str()).unwrap_or("");
      if t.eq_ignore_ascii_case("agent") {
        if let Some(id) = sender
          .get("id")
          .and_then(|v| v.as_str())
          .map(str::trim)
          .filter(|s| !s.is_empty())
        {
          return Some(id.to_string());
        }
      }
    }
  }
  ev
    .get("senderId")
    .or_else(|| ev.get("sender_id"))
    .and_then(|v| v.as_str())
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(ToString::to_string)
}

/// v31.8：拿到事件发送者显示名：先找显式 name 字段，再用动态 agentId -> name 缓存。
fn resolve_event_sender_name(ev: &serde_json::Map<String, Value>) -> (Option<String>, Option<String>) {
  let agent_id = extract_event_sender_agent_id(ev);
  let mut explicit = extract_event_sender_name(ev);
  if explicit.as_deref().is_some_and(looks_like_raw_cue_id) {
    explicit = None;
  }
  let name = explicit
    .or_else(|| agent_id.as_deref().and_then(cached_cue_agent_name))
    .or_else(|| {
      // v31.12：事件里没有 senderId 时，尝试用 sender 字段（可能是 agent uid / session uid）反查真实名字。
      ev.get("senderId")
        .or_else(|| ev.get("sender_id"))
        .or_else(|| ev.get("sender"))
        .and_then(|v| v.as_str())
        .and_then(cached_cue_agent_name)
    });
  (agent_id, name)
}

/// v31.5（需求 10）：从 Cue 聊天事件里提取发送成员显示名（群聊/多 Agent 场景）。
/// 服务端字段名未公开文档化，这里做常见别名容错；找不到或只是 role（user/assistant）时返回 None。
fn extract_event_sender_name(map: &serde_json::Map<String, Value>) -> Option<String> {
  fn clean(s: &str) -> Option<String> {
    let t = s.trim();
    if t.is_empty() || t.eq_ignore_ascii_case("user") || t.eq_ignore_ascii_case("assistant") {
      None
    } else {
      Some(t.chars().take(64).collect())
    }
  }
  for key in [
    "senderName",
    "sender_name",
    "senderDisplayName",
    "sender_display_name",
    "senderNickname",
    "sender_nickname",
    "agentName",
    "agent_name",
    "agentDisplayName",
    "agent_display_name",
    "agentNickname",
    "agent_nickname",
    "agentTitle",
    "agent_title",
    "authorName",
    "author_name",
    "authorDisplayName",
    "author_display_name",
    "speakerName",
    "speaker_name",
    "fromName",
    "from_name",
    "fromDisplayName",
    "from_display_name",
    "memberName",
    "member_name",
    "memberDisplayName",
    "member_display_name",
    "actorName",
    "actor_name",
    "displaySenderName",
    "display_sender_name",
  ] {
    if let Some(v) = map.get(key).and_then(|v| v.as_str()).and_then(clean) {
      return Some(v);
    }
  }
  for key in [
    "sender",
    "agent",
    "author",
    "speaker",
    "member",
    "actor",
    "from",
    "senderInfo",
    "sender_info",
    "agentInfo",
    "agent_info",
    "memberInfo",
    "member_info",
    "authorInfo",
    "author_info",
  ] {
    if let Some(obj) = map.get(key).and_then(|v| v.as_object()) {
      for nk in [
        "name",
        "displayName",
        "display_name",
        "nickname",
        "title",
        "label",
        "agentName",
        "agent_name",
      ] {
        if let Some(v) = obj.get(nk).and_then(|v| v.as_str()).and_then(clean) {
          return Some(v);
        }
      }
    }
  }
  None
}

fn extract_event_content(ev: &serde_json::Map<String, Value>) -> String {
  let raw = ev.get("content").and_then(|v| v.as_str()).unwrap_or("");
  if !raw.is_empty() {
    return raw.to_string();
  }
  if let Some(arr) = ev.get("contents").and_then(|v| v.as_array()) {
    let mut parts = Vec::new();
    for item in arr {
      if item.get("noRender").and_then(|v| v.as_bool()).unwrap_or(false) {
        continue;
      }
      if let Some(val) = item.get("value").or_else(|| item.get("text")).and_then(|v| v.as_str()) {
        let clean = val.trim();
        if !clean.is_empty() {
          parts.push(clean);
        }
      }
    }
    if !parts.is_empty() {
      return parts.join("\n");
    }
  }
  String::new()
}

/// v31.12：按多种可能的远端附件结构抽取（attachments / attachmentRefs / 嵌套 contents / groupMessage / replyAttachments / files）。
/// 每项返回 (url, mime, filename)。
fn extract_event_attachments(
  ev: &serde_json::Map<String, Value>,
) -> Vec<(String, Option<String>, Option<String>)> {
  fn pick_str<'a>(obj: &'a serde_json::Map<String, Value>, keys: &[&str]) -> Option<&'a str> {
    for k in keys {
      if let Some(s) = obj.get(*k).and_then(|v| v.as_str()) {
        let t = s.trim();
        if !t.is_empty() {
          return Some(t);
        }
      }
    }
    None
  }
  fn from_attachment_value(att: &Value) -> Option<(String, Option<String>, Option<String>)> {
    let obj = match att {
      Value::Object(o) => o,
      Value::String(s) => {
        let t = s.trim();
        if t.starts_with("http://") || t.starts_with("https://") || t.starts_with("data:image/") {
          return Some((t.to_string(), None, None));
        }
        return None;
      }
      _ => return None,
    };
    // 嵌套形态：contents 里的 { type: "attachment", attachment: {...} } 或 { url: {...} }
    if let Some(inner) = obj.get("attachment").and_then(|v| v.as_object()) {
      if let Some(found) = from_attachment_value(&Value::Object(inner.clone())) {
        return Some(found);
      }
    }
    let url = pick_str(
      obj,
      &[
        "publicUrl",
        "public_url",
        "url",
        "cdnUrl",
        "cdn_url",
        "originalUrl",
        "original_url",
        "fileUrl",
        "file_url",
        "downloadUrl",
        "download_url",
        "previewUrl",
        "preview_url",
        "canvasPreviewUrl",
        "s3Url",
        "s3_url",
        "imageUrl",
        "image_url",
        "src",
      ],
    )?;
    if !(url.starts_with("http://")
      || url.starts_with("https://")
      || url.starts_with("data:image/"))
    {
      return None;
    }
    let name = pick_str(
      obj,
      &[
        "filename",
        "fileName",
        "file_name",
        "name",
        "title",
        "displayName",
        "display_name",
        "displayFilename",
        "path",
      ],
    )
    .map(|s| {
      s.rsplit('/').next().unwrap_or(s).trim().to_string()
    })
    .filter(|s| !s.is_empty());
    let mime = pick_str(
      obj,
      &[
        "mimeType",
        "mime_type",
        "contentType",
        "content_type",
        "filetype",
        "fileType",
      ],
    )
    .map(ToString::to_string);
    Some((url.to_string(), mime, name))
  }
  fn push_unique(
    out: &mut Vec<(String, Option<String>, Option<String>)>,
    item: Option<(String, Option<String>, Option<String>)>,
  ) {
    if let Some((u, m, n)) = item {
      if !out.iter().any(|(eu, _, _)| eu == &u) {
        out.push((u, m, n));
      }
    }
  }
  fn collect_array(
    out: &mut Vec<(String, Option<String>, Option<String>)>,
    val: Option<&Value>,
  ) {
    match val {
      Some(Value::Array(arr)) => {
        for att in arr {
          push_unique(out, from_attachment_value(att));
        }
      }
      Some(Value::Object(map)) => {
        // attachmentRefs 形态：{ "ref-1": { url, filename, ... } }
        for (_k, att) in map {
          push_unique(out, from_attachment_value(att));
        }
      }
      _ => {}
    }
  }
  let mut out: Vec<(String, Option<String>, Option<String>)> = Vec::new();
  for key in ["attachments", "attachmentRefs", "attachment_refs", "replyAttachments", "reply_attachments", "files", "media"] {
    collect_array(&mut out, ev.get(key));
  }
  if let Some(gm) = group_message_obj(ev) {
    for key in ["attachments", "attachmentRefs", "files", "media"] {
      collect_array(&mut out, gm.get(key));
    }
  }
  // contents 数组里除了文本块，也可能携带图片/文件块（type=attachment/image/file 等）。
  if let Some(arr) = ev.get("contents").and_then(|v| v.as_array()) {
    for item in arr {
      let Some(obj) = item.as_object() else {
        continue;
      };
      let item_type = obj.get("type").and_then(|v| v.as_str()).unwrap_or("");
      if item_type.eq_ignore_ascii_case("text") {
        continue;
      }
      if obj.contains_key("attachment") || obj.contains_key("url") || obj.contains_key("imageUrl") || obj.contains_key("publicUrl") {
        push_unique(&mut out, from_attachment_value(item));
      }
    }
  }
  // 有些事件把图片/文件直接挂在 `image` / `file` 单对象字段上。
  for key in ["image", "file", "attachment"] {
    if let Some(v) = ev.get(key) {
      if v.is_object() || v.is_string() {
        push_unique(&mut out, from_attachment_value(v));
      }
    }
  }
  out
}

#[derive(Debug, Default)]
pub(crate) struct CueStreamAccumulator {
  streams: BTreeMap<String, String>,
  active_order: Vec<String>,
  seen_deltas: HashSet<String>,
  seen_attachments: HashSet<String>,
  attachments: Vec<(String, Option<String>, Option<String>)>,
  expected_user_msg_id: Option<String>,
  send_started_ms: u64,
  user_msg_acked: bool,
  user_msg_ack_ts: Option<u64>,
  last_event_id: Option<String>,
  assistant_msg_ids: Vec<String>,
  /// v31.5（需求 10）：按事件/流 id 记录发送成员显示名（群聊多成员发言时区分气泡上方名字）。
  sender_names: BTreeMap<String, String>,
  /// v31.8：按流 id 记录 Agent id / 创建时间 / 各自的附件（多 Agent 回复拆分气泡用）。
  sender_agent_ids: BTreeMap<String, String>,
  stream_ts: BTreeMap<String, u64>,
  stream_attachments: BTreeMap<String, Vec<(String, Option<String>, Option<String>)>>,
  seen_running: bool,
  settled: bool,
  error_msg: Option<String>,
  /// v31.9：是否 Cue 群聊（groupMessage / groupState / groupTyping 任一出现即判定）。
  group_chat: bool,
  /// v31.9：已收到完整 `chat` 事件的 messageEventId 集合（群聊里每个 Agent 一条）。
  complete_ids: HashSet<String>,
  /// v31.9：groupTyping(active=true) 的 Agent id → 时间戳；收到 chat / active=false 后不再算输入中。
  typing_since: BTreeMap<String, u64>,
  /// v31.9：各 Agent 最近一次发出 chat 事件的时间戳。
  agent_replied_at: BTreeMap<String, u64>,
  /// v31.9：groupState 里的等待/排队 Agent（服务器自己会切下一个发言者，清空时表示整轮结束）。
  group_waiting_agent: Option<String>,
  group_queued_agents: Vec<String>,
  group_seen_state: bool,
  group_idle: bool,
}

impl CueStreamAccumulator {
  fn record_event_id(&mut self, ev: &serde_json::Map<String, Value>, top_id: Option<&str>) {
    if let Some(eid) = ev
      .get("id")
      .and_then(|v| v.as_str())
      .or(top_id)
      .map(str::trim)
      .filter(|s| !s.is_empty())
    {
      self.last_event_id = Some(eid.to_string());
    }
  }

  fn push_single_event(&mut self, ev: &serde_json::Map<String, Value>, top_id: Option<&str>) -> bool {
    let ev_type = ev.get("type").and_then(|v| v.as_str()).unwrap_or("");
    let ev_ts = ev.get("timestamp").and_then(|v| v.as_u64());
    let awaiting_ack = self.expected_user_msg_id.is_some() && !self.user_msg_acked;
    let stale_before_send = self.send_started_ms > 0
      && ev_ts.is_some_and(|ts| ts < self.send_started_ms.saturating_sub(2_000));
    match ev_type {
      // v31.9：Cue 群聊「某 Agent 正在思考/输入」信号；只用于输入中指示，不当作回复内容，也不提前结算。
      "groupTyping" => {
        self.group_chat = true;
        let active = ev.get("active").and_then(|v| v.as_bool()).unwrap_or(true);
        let aid = ev
          .get("agentId")
          .or_else(|| ev.get("agent_id"))
          .and_then(|v| v.as_str())
          .unwrap_or("")
          .trim()
          .to_string();
        let ts = ev_ts.unwrap_or_else(now_ms);
        if !aid.is_empty() {
          if active {
            self.typing_since.insert(aid, ts);
          } else {
            self.typing_since.remove(&aid);
          }
        }
        if active {
          self.settled = false;
        }
        true
      }
      // v31.9：Cue 群聊状态（谁在等待、谁排队、哪一轮已经结束）。
      // 真实群聊没有 1v1 的 statusUpdate(stopped) 终态，只能靠 groupState 清空 waiting/queued 判定整轮结束。
      "groupState" => {
        self.group_chat = true;
        self.group_seen_state = true;
        let waiting = ev
          .get("waitingAgentId")
          .or_else(|| ev.get("waiting_agent_id"))
          .and_then(|v| v.as_str())
          .map(str::trim)
          .filter(|s| !s.is_empty())
          .map(ToString::to_string);
        let queued: Vec<String> = ev
          .get("queuedAgentIds")
          .or_else(|| ev.get("queued_agent_ids"))
          .and_then(|v| v.as_array())
          .map(|arr| {
            arr
              .iter()
              .filter_map(|x| x.as_str())
              .map(|s| s.trim().to_string())
              .filter(|s| !s.is_empty())
              .collect()
          })
          .unwrap_or_default();
        self.group_waiting_agent = waiting;
        self.group_queued_agents = queued;
        self.group_idle = self.group_waiting_agent.is_none() && self.group_queued_agents.is_empty();
        let has_reply_activity = self.seen_running
          || !self.complete_ids.is_empty()
          || !self.streams.is_empty();
        if self.group_idle {
          // 只有已经收到至少一条 Agent 回复后的「空闲 groupState」才算整轮结束，
          // 避免刚发完消息、服务器还没派单时的空闲态把本轮提前结算。
          if has_reply_activity {
            self.settled = true;
          }
        } else if has_reply_activity || self.user_msg_acked {
          self.settled = false;
        }
        true
      }
      "chatDelta" => {
        if awaiting_ack || stale_before_send {
          return false;
        }
        if let (Some(ack_ts), Some(ts)) = (self.user_msg_ack_ts, ev_ts) {
          if ts < ack_ts {
            return false;
          }
        }
        let delta_id = ev.get("id").and_then(|v| v.as_str()).unwrap_or("");
        if !delta_id.is_empty() && !self.seen_deltas.insert(delta_id.to_string()) {
          return false;
        }
        let sender = ev.get("sender").and_then(|v| v.as_str()).unwrap_or("assistant");
        // v31.6：Cue 群聊（channel）里多成员发言的 sender 可能是成员/Agent 标识（未必是字面 "assistant"），
        // 只要不是 user 自身的回声就当作 Agent 流式输出接收，避免丢后续 Agent 的回复。
        if sender.eq_ignore_ascii_case("user") {
          return false;
        }
        let target_id = ev
          .get("targetEventId")
          .and_then(|v| v.as_str())
          .unwrap_or("_default")
          .to_string();
        if let Some(id) = extract_event_sender_agent_id(ev) {
          self.sender_agent_ids.insert(target_id.clone(), id);
        }
        if let Some(ts) = ev_ts {
          self.stream_ts.entry(target_id.clone()).or_insert(ts);
        }
        if let Some(name) = resolve_event_sender_name(ev).1 {
          self.sender_names.insert(target_id.clone(), name);
        }
        let chunk = ev
          .get("delta")
          .and_then(|d| d.get("content"))
          .and_then(|c| c.as_str())
          .unwrap_or("");
        if chunk.is_empty() {
          return false;
        }
        self.seen_running = true;
        self.settled = false;
        if target_id != "_default" && !self.assistant_msg_ids.contains(&target_id) {
          self.assistant_msg_ids.push(target_id.clone());
        }
        if !self.streams.contains_key(&target_id) {
          self.active_order.push(target_id.clone());
        }
        self.streams.entry(target_id).or_default().push_str(chunk);
        true
      }
      "chat" => {
        let is_user = event_sender_is_user(ev);
        if is_user {
          let ev_id = ev.get("id").and_then(|v| v.as_str()).unwrap_or("");
          if self.expected_user_msg_id.as_deref() == Some(ev_id) && !ev_id.is_empty() {
            self.user_msg_acked = true;
            if let Some(ts) = ev_ts {
              self.user_msg_ack_ts = Some(ts);
            }
            self.record_event_id(ev, top_id);
          } else if !awaiting_ack && !stale_before_send {
            self.record_event_id(ev, top_id);
          }
          return false;
        }
        if awaiting_ack || stale_before_send {
          return false;
        }
        self.record_event_id(ev, top_id);
        if ev.get("noRender").and_then(|v| v.as_bool()).unwrap_or(false)
          || ev.get("userCanceled").and_then(|v| v.as_bool()).unwrap_or(false)
          || ev.get("fromSnapshot").and_then(|v| v.as_bool()).unwrap_or(false)
        {
          return false;
        }
        if let (Some(ack_ts), Some(ts)) = (self.user_msg_ack_ts, ev_ts) {
          if ts < ack_ts {
            return false;
          }
        }
        let msg_id = ev
          .get("messageEventId")
          .and_then(|v| v.as_str())
          .filter(|s| !s.trim().is_empty())
          .or_else(|| ev.get("id").and_then(|v| v.as_str()))
          .or(top_id)
          .unwrap_or("_default")
          .to_string();
        let (agent_id, resolved_name) = resolve_event_sender_name(ev);
        if let Some(id) = agent_id {
          self.sender_agent_ids.insert(msg_id.clone(), id);
        }
        if let Some(name) = resolved_name {
          self.sender_names.insert(msg_id.clone(), name);
        }
        if let Some(ts) = ev_ts {
          self.stream_ts.insert(msg_id.clone(), ts);
        }
        if group_message_obj(ev).is_some() {
          self.group_chat = true;
        }
        let content = extract_event_content(ev);
        let content_nonempty = !content.trim().is_empty();
        let mut changed = false;
        // v31.12：去重——若之前流式 delta 用另一个临时 id（targetEventId）攒出了同样的文本，
        // 而完整 chat 事件的 id（messageEventId）不同，合并为同一条气泡，避免同一回复显示两遍。
        if content_nonempty {
          let cur_agent_id = extract_event_sender_agent_id(ev);
          let dup_old_ids: Vec<String> = self
            .streams
            .iter()
            .filter(|(k, v)| {
              let old_t = v.trim();
              let same_sender = match (
                self.sender_agent_ids.get(*k),
                cur_agent_id.as_deref(),
              ) {
                (Some(a), Some(b)) => a == b,
                _ => true,
              };
              k.as_str() != msg_id.as_str()
                && same_sender
                && !self.complete_ids.contains(*k)
                && !old_t.is_empty()
                && (old_t == content.trim()
                  || (old_t.chars().count() >= 4
                    && (content.trim().starts_with(old_t) || old_t.starts_with(content.trim()))))
            })
            .map(|(k, _)| k.clone())
            .collect();
          for old_id in dup_old_ids {
            if let Some(old_text) = self.streams.remove(&old_id) {
              self.streams.insert(msg_id.clone(), old_text);
            }
            if let Some(atts_old) = self.stream_attachments.remove(&old_id) {
              let entry = self.stream_attachments.entry(msg_id.clone()).or_default();
              for a in atts_old {
                if !entry.iter().any(|(u, _, _)| u == &a.0) {
                  entry.push(a);
                }
              }
            }
            if let Some(aid) = self.sender_agent_ids.remove(&old_id) {
              self.sender_agent_ids.entry(msg_id.clone()).or_insert(aid);
            }
            if let Some(nm) = self.sender_names.remove(&old_id) {
              self.sender_names.entry(msg_id.clone()).or_insert(nm);
            }
            if let Some(ts) = self.stream_ts.remove(&old_id) {
              self.stream_ts.entry(msg_id.clone()).or_insert(ts);
            }
            self.assistant_msg_ids.retain(|x| x != &old_id);
            if let Some(pos) = self.active_order.iter().position(|x| x == &old_id) {
              if !self.active_order.contains(&msg_id) {
                self.active_order[pos] = msg_id.clone();
              } else {
                self.active_order.remove(pos);
              }
            }
            changed = true;
          }
        }
        let atts_before = self.attachments.len();
        if !content.is_empty() {
          self.seen_running = true;
          self.settled = false;
          if msg_id != "_default" && !self.assistant_msg_ids.contains(&msg_id) {
            self.assistant_msg_ids.push(msg_id.clone());
          }
          if !self.streams.contains_key(&msg_id) {
            self.active_order.push(msg_id.clone());
          }
          let entry = self.streams.entry(msg_id.clone()).or_default();
          if content != entry.as_str() {
            *entry = content;
            changed = true;
          }
        }
        for (u, mime, name) in extract_event_attachments(ev) {
          if self.seen_attachments.insert(u.clone()) {
            self.settled = false;
            self.attachments.push((u.clone(), mime.clone(), name.clone()));
            self
              .stream_attachments
              .entry(msg_id.clone())
              .or_default()
              .push((u, mime, name));
            changed = true;
          }
        }
        if let Some(err_type) = ev.get("errorType").and_then(|v| v.as_str()) {
          if !err_type.trim().is_empty() && self.error_msg.is_none() {
            self.error_msg = Some(format!("Cue 响应异常: {err_type}"));
          }
        }
        // v31.9：收到完整 chat 事件（有正文或附件）→ 这条 Agent 消息已成型，可立刻以独立气泡呈现。
        let has_full_msg = content_nonempty || self.attachments.len() > atts_before;
        if has_full_msg {
          self.complete_ids.insert(msg_id.clone());
          if let Some(aid) = extract_event_sender_agent_id(ev) {
            let ts = ev_ts.unwrap_or_else(now_ms);
            self
              .agent_replied_at
              .entry(aid)
              .and_modify(|v| {
                if ts > *v {
                  *v = ts;
                }
              })
              .or_insert(ts);
          }
        }
        changed
      }
      "statusUpdate" => {
        if awaiting_ack || stale_before_send {
          return false;
        }
        self.record_event_id(ev, top_id);
        if ev.get("fromSnapshot").and_then(|v| v.as_bool()).unwrap_or(false) {
          return false;
        }
        let st = ev.get("agentStatus").and_then(|v| v.as_str()).unwrap_or("");
        if matches!(st, "running" | "thinking" | "working" | "pending") {
          self.seen_running = true;
          self.settled = false;
          return false;
        }
        if matches!(st, "stopped" | "error") {
          if let (Some(ack_ts), Some(ts)) = (self.user_msg_ack_ts, ev_ts) {
            if ts < ack_ts {
              return false;
            }
          }
          if st == "error" {
            let desc = ev
              .get("description")
              .and_then(|v| v.as_str())
              .unwrap_or("Cue 任务运行出错")
              .trim()
              .to_string();
            if !desc.is_empty() {
              self.error_msg = Some(desc);
            }
            self.settled = true;
            return true;
          }
          if self.seen_running
            || self.user_msg_acked
            || !self.streams.is_empty()
            || !self.attachments.is_empty()
          {
            self.settled = true;
            return true;
          }
          return false;
        }
        false
      }
      _ => false,
    }
  }

  pub fn push_frame(&mut self, json_payload: &Value, target_session_id: &str) -> bool {
    record_cue_agent_names_from_json(json_payload);
    let Some(obj) = json_payload.as_object() else {
      return false;
    };
    if let Some(sid) = obj.get("sessionId").and_then(|v| v.as_str()) {
      if !sid.is_empty() && sid != target_session_id {
        return false;
      }
    }

    let top_type = obj.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if top_type == "agent_error" {
      let msg = obj
        .get("message")
        .and_then(|v| v.as_str())
        .unwrap_or("Cue Agent 返回错误")
        .trim()
        .to_string();
      if !msg.is_empty() {
        self.error_msg = Some(msg);
      }
      self.settled = true;
      return true;
    }

    if top_type != "event" {
      return false;
    }

    let top_id = obj.get("id").and_then(|v| v.as_str());
    let Some(ev) = obj.get("event").and_then(|v| v.as_object()) else {
      return false;
    };
    let ev_type = ev.get("type").and_then(|v| v.as_str()).unwrap_or("");
    if ev_type == "eventsNotifyEventsAfter" {
      let mut any_changed = false;
      if let Some(arr) = ev
        .get("events")
        .or_else(|| ev.get("items"))
        .and_then(|v| v.as_array())
      {
        for item in arr {
          let inner_obj = item
            .get("event")
            .and_then(|v| v.as_object())
            .or_else(|| item.as_object());
          if let Some(inner) = inner_obj {
            let inner_top_id = item.get("id").and_then(|v| v.as_str());
            if self.push_single_event(inner, inner_top_id) {
              any_changed = true;
            }
          }
        }
      }
      return any_changed;
    }
    self.push_single_event(ev, top_id)
  }

  pub fn combined_text(&self) -> String {
    let parts: Vec<String> = self
      .active_order
      .iter()
      .filter_map(|id| self.streams.get(id))
      .map(|s| crate::protocol_client::strip_internal_widget_tags(s.trim()))
      .filter(|s| !s.is_empty())
      .collect();
    parts.join("\n\n")
  }

  /// v31.5（需求 10）：取指定消息/流 id 的发送成员名；找不到时若全局只记录过唯一一个名字则回退它。
  pub fn sender_name_for(&self, id: &str) -> Option<String> {
    if let Some(name) = self.sender_names.get(id) {
      return Some(name.clone());
    }
    if let Some(name) = self
      .sender_agent_ids
      .get(id)
      .and_then(|aid| cached_cue_agent_name(aid))
    {
      return Some(name);
    }
    self.sender_name_any()
  }

  pub fn sender_agent_id_for(&self, id: &str) -> Option<String> {
    self.sender_agent_ids.get(id).cloned()
  }

  /// v31.9：实时流式快照——每个 Agent 的独立气泡（已完成/仍在流式）+ 正在输入中的 Agent 列表。
  pub fn stream_update(&self) -> CueStreamUpdate {
    let mut bubbles: Vec<CueStreamBubble> = Vec::new();
    for id in &self.active_order {
      let text = self.streams.get(id).cloned().unwrap_or_default();
      let has_atts = self
        .stream_attachments
        .get(id)
        .is_some_and(|items| !items.is_empty());
      if text.trim().is_empty() && !has_atts {
        continue;
      }
      let sender_agent_id = self.sender_agent_ids.get(id).cloned();
      let sender_name = self
        .sender_names
        .get(id)
        .cloned()
        .or_else(|| sender_agent_id.as_deref().and_then(cached_cue_agent_name));
      let done = if self.group_chat {
        self.complete_ids.contains(id)
      } else {
        self.settled
      };
      let trimmed = text.trim();
      if let Some(prev) = bubbles.iter_mut().find(|b| {
        !trimmed.is_empty()
          && b.text.trim() == trimmed
          && (b.sender_agent_id == sender_agent_id || b.sender_agent_id.is_none() || sender_agent_id.is_none())
      }) {
        if done {
          prev.done = true;
        }
        if prev.text.len() < text.len() {
          prev.text = text.clone();
        }
        continue;
      }
      bubbles.push(CueStreamBubble {
        remote_id: id.clone(),
        text,
        sender_agent_id,
        sender_name,
        created_at_ms: self.stream_ts.get(id).copied().unwrap_or(0),
        done,
      });
    }
    let mut typing: Vec<String> = Vec::new();
    if !self.settled {
      for (aid, ts) in &self.typing_since {
        let replied = self.agent_replied_at.get(aid).copied().unwrap_or(0);
        if *ts >= replied {
          typing.push(aid.clone());
        }
      }
      if let Some(w) = &self.group_waiting_agent {
        if !typing.contains(w) {
          typing.push(w.clone());
        }
      }
      for q in &self.group_queued_agents {
        if !typing.contains(q) {
          typing.push(q.clone());
        }
      }
    }
    let group_active = !self.settled && (self.group_chat || self.seen_running);
    CueStreamUpdate {
      bubbles,
      typing_agent_ids: typing,
      group_active,
    }
  }

  /// v31.12：把去重后的气泡列表：同文本（或同 remote_id）只保留一条，优先保留有附件/发送者信息/已完成的那条。
  fn dedup_bubbles(bubbles: Vec<CueReplyBubble>) -> Vec<CueReplyBubble> {
    let mut out: Vec<CueReplyBubble> = Vec::new();
    for b in bubbles {
      let key_text = b.text.trim();
      let mut merged = false;
      for existing in out.iter_mut() {
        let same_id = !b.remote_id.trim().is_empty() && existing.remote_id == b.remote_id;
        let same_sender = existing.sender_agent_id.is_none()
          || b.sender_agent_id.is_none()
          || existing.sender_agent_id == b.sender_agent_id;
        let close_ts = existing.created_at_ms == 0
          || b.created_at_ms == 0
          || existing.created_at_ms.abs_diff(b.created_at_ms) <= 120_000;
        let same_text = same_sender && close_ts && !key_text.is_empty() && existing.text.trim() == key_text;
        if same_id || same_text {
          if existing.text.trim().is_empty() && !key_text.is_empty() {
            existing.text = b.text.clone();
          }
          if existing.media.is_empty() && !b.media.is_empty() {
            existing.media = b.media.clone();
          }
          if existing.sender_name.is_none() {
            existing.sender_name = b.sender_name.clone();
          }
          if existing.sender_agent_id.is_none() {
            existing.sender_agent_id = b.sender_agent_id.clone();
          }
          if existing.created_at_ms == 0 {
            existing.created_at_ms = b.created_at_ms;
          }
          if existing.remote_id.trim().is_empty() {
            existing.remote_id = b.remote_id.clone();
          }
          merged = true;
          break;
        }
      }
      if !merged {
        out.push(b);
      }
    }
    out
  }

  /// v31.8：把累计的每个流（每个 messageEventId）拆成独立气泡，供上层每条建一个独立消息记录。
  pub fn reply_bubbles(&self) -> Vec<CueReplyBubble> {
    let mut out: Vec<CueReplyBubble> = Vec::new();
    for id in &self.active_order {
      let text = self
        .streams
        .get(id)
        .map(|s| crate::protocol_client::strip_internal_widget_tags(s.trim()))
        .unwrap_or_default();
      let atts = self.stream_attachments.get(id).cloned().unwrap_or_default();
      if text.is_empty() && atts.is_empty() {
        continue;
      }
      let sender_agent_id = self.sender_agent_ids.get(id).cloned();
      let sender_name = self
        .sender_names
        .get(id)
        .cloned()
        .filter(|s| !looks_like_raw_cue_id(s))
        .or_else(|| sender_agent_id.as_deref().and_then(cached_cue_agent_name));
      out.push(CueReplyBubble {
        remote_id: id.clone(),
        text,
        sender_name,
        sender_agent_id,
        created_at_ms: self.stream_ts.get(id).copied().unwrap_or(0),
        media: Vec::new(),
      });
    }
    Self::dedup_bubbles(out)
  }

  pub fn sender_name_any(&self) -> Option<String> {
    let mut uniq: Option<&String> = None;
    for name in self.sender_names.values() {
      match uniq {
        None => uniq = Some(name),
        Some(prev) if prev == name => {}
        Some(_) => return None,
      }
    }
    uniq.cloned()
  }
}

#[allow(dead_code)]
pub(crate) fn parse_socketio_event_payload(text: &str) -> Option<(&str, Value)> {
  let rest = text.strip_prefix("42")?;
  let json_start = rest.find('[')?;
  let arr = serde_json::from_str::<Vec<Value>>(&rest[json_start..]).ok()?;
  if arr.len() >= 2 {
    let ev_name = arr[0].as_str()?;
    let ev_box = match ev_name {
      "message" => ("message", arr[1].clone()),
      _ => return None,
    };
    return Some(ev_box);
  }
  None
}

/// v31.6：解析任意事件名（不限于 "message"）的 Socket.IO 事件帧 `42["<event>", payload]`。
/// Cue 群聊（channel）的实时事件若改用其他事件名推送，监听端也能兼容处理并在抓包里看到。
pub(crate) fn parse_any_socketio_event_payload(text: &str) -> Option<(String, Value)> {
  let rest = text.strip_prefix("42")?;
  let json_start = rest.find('[')?;
  let arr = serde_json::from_str::<Vec<Value>>(&rest[json_start..]).ok()?;
  let ev_name = arr.first()?.as_str()?.to_string();
  let payload = arr.get(1).cloned().unwrap_or(Value::Null);
  Some((ev_name, payload))
}

type CueWsStream = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

fn cue_should_send_cookie(target_url: &str) -> bool {
  crate::protocol_client::is_provider_first_party_media_url(&crate::providers::ProviderId::cue(), target_url)
}

fn classify_cue_attachment_kind(
  url: &str,
  mime: Option<&str>,
  name: Option<&str>,
) -> &'static str {
  let classified = crate::protocol_client::classify_media_kind(url, mime, name);
  if classified != "file" {
    return classified;
  }
  let has_non_image_mime = mime
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .is_some_and(|m| !m.to_ascii_lowercase().starts_with("image/"));
  let path_low = url.split(['?', '#']).next().unwrap_or(url).to_ascii_lowercase();
  let name_low = name.unwrap_or("").trim().to_ascii_lowercase();
  let has_known_non_image_ext = [
    ".pdf", ".doc", ".docx", ".xls", ".xlsx", ".ppt", ".pptx", ".txt", ".md", ".csv",
    ".json", ".zip", ".tar", ".gz", ".tgz", ".7z", ".rar",
  ]
  .iter()
  .any(|ext| path_low.ends_with(ext) || name_low.ends_with(ext));
  if has_non_image_mime || has_known_non_image_ext {
    "file"
  } else {
    "image"
  }
}

pub async fn convert_attachments_to_media(
  proxy_url: Option<&url::Url>,
  cookie_header: &str,
  text: &str,
  attachments: Vec<(String, Option<String>, Option<String>)>,
) -> Vec<GroupMediaAttachment> {
  let mut media: Vec<GroupMediaAttachment> = Vec::new();
  for (url, mut mime, name) in attachments {
    let kind = classify_cue_attachment_kind(&url, mime.as_deref(), name.as_deref());
    let final_url = if kind == "image" {
      let fetch_cookie = if cue_should_send_cookie(&url) {
        cookie_header
      } else {
        ""
      };
      fetch_media_as_data_url(
        proxy_url,
        &crate::providers::ProviderId::cue(),
        fetch_cookie,
        &url,
        mime.as_deref().unwrap_or("image/png"),
        12 * 1024 * 1024,
      )
      .await
      .unwrap_or_else(|| url.clone())
    } else {
      url.clone()
    };
    if mime.is_none() {
      if let Some(rest) = final_url.strip_prefix("data:") {
        if let Some((ct, _)) = rest.split_once(";base64,") {
          let ct = ct.trim();
          if !ct.is_empty() {
            mime = Some(ct.to_string());
          }
        }
      }
    }
    media.push(GroupMediaAttachment {
      kind: kind.to_string(),
      url: final_url,
      mime_type: mime,
      name,
      local_path: None,
      text_preview: None,
      size_bytes: None,
      sync_blob_sha256: None,
    });
  }
  for item in extract_markdown_media(text) {
    if !media.iter().any(|m| m.url == item.url) {
      media.push(item);
    }
  }
  media
}

fn format_ws_handshake_error(
  err: &tokio_tungstenite::tungstenite::Error,
) -> (Option<u16>, String) {
  match err {
    tokio_tungstenite::tungstenite::Error::Http(resp) => {
      let status_code = resp.status().as_u16();
      let reason = resp.status().canonical_reason().unwrap_or("");
      let body_snippet = resp
        .body()
        .as_deref()
        .map(|b| String::from_utf8_lossy(b).trim().to_string())
        .filter(|s| !s.is_empty())
        .map(|s| {
          if s.chars().count() > 240 {
            format!("{}…", s.chars().take(240).collect::<String>())
          } else {
            s
          }
        });
      let base = if reason.is_empty() {
        format!("HTTP error: {status_code}")
      } else {
        format!("HTTP error: {status_code} {reason}")
      };
      let detail = match body_snippet {
        Some(body) => format!("{base} ({body})"),
        None => base,
      };
      let msg = if status_code == 409 {
        format!(
          "Cue WS 握手失败: {detail}（该 Cue 账号可能在其他设备/浏览器中存在冲突连接，或旧连接尚未释放，请稍后重试）"
        )
      } else {
        format!("Cue WS 握手失败: {detail}")
      };
      (Some(status_code), msg)
    }
    _ => (None, format!("Cue WS 握手失败: {err}")),
  }
}

async fn open_cue_socketio_ws(
  proxy_url: Option<&url::Url>,
  cookie_header: &str,
  token: Option<&str>,
  timezone: Option<&str>,
  session_uid: &str,
  last_remote_event_id: Option<&str>,
) -> ProtocolOutcome<CueWsStream> {
  let mut ws_url = url::Url::parse(CUE_WS_URL).unwrap();
  {
    // v35.2（P1）：去掉 "Asia/Shanghai" 硬编码兜底——账号没有时区时不发送 tz 参数，
    // 绝不向平台伪造中国时区。
    let tz_opt = timezone.map(str::trim).filter(|s| !s.is_empty());
    let mut q = ws_url.query_pairs_mut();
    q.append_pair("EIO", "4");
    q.append_pair("transport", "websocket");
    // v34：海外英语版 —— WebSocket 握手 locale 改为 en-US
    q.append_pair("locale", crate::protocol_identity::OVERSEAS_LOCALE);
    if let Some(tz) = tz_opt {
      q.append_pair("tz", tz);
    }
    q.append_pair("clientType", "web");
    q.append_pair("x-product-name", "manus-agents");
    q.append_pair("branch", "");
    q.append_pair("maxSessionSubscriptions", "16");
    q.append_pair("sessionViewUpdates", "1");
  }

  let retry_delays_ms = [600u64, 1500];
  let mut ws_opt = None;
  for attempt in 0..=retry_delays_ms.len() {
    let mut req = match ws_url.as_str().into_client_request() {
      Ok(r) => r,
      Err(e) => return ProtocolOutcome::FallbackWebView(format!("Cue WS 请求构造失败: {e}")),
    };
    {
      let headers = req.headers_mut();
      if let Ok(v) = HeaderValue::from_str(cookie_header) {
        headers.insert("Cookie", v);
      }
      headers.insert("Origin", HeaderValue::from_static(CUE_WEB_ORIGIN));
      // v34：海外英语版 —— WebSocket 握手同样带 Accept-Language: en-US,en;q=0.9
      headers.insert(
        "Accept-Language",
        HeaderValue::from_static(crate::protocol_identity::OVERSEAS_ACCEPT_LANGUAGE),
      );
      // v34：与 RPC 一致 —— 动态指纹内核 Windows Chrome UA + sec-ch-ua* 头
      if let Ok(v) = HeaderValue::from_str(crate::fp_browser::protocol_chrome_ua()) {
        headers.insert("User-Agent", v);
      }
      if let Ok(v) = HeaderValue::from_str(crate::fp_browser::protocol_sec_ch_ua()) {
        headers.insert("sec-ch-ua", v);
      }
      headers.insert("sec-ch-ua-mobile", HeaderValue::from_static("?0"));
      headers.insert("sec-ch-ua-platform", HeaderValue::from_static("\"Windows\""));
      // v34：与 RPC 共用同一个固定 x-client-id（该账号 uuid + FP # 派生，绝不再随机）
      if let Ok(cid) = HeaderValue::from_str(&cue_client_id_for(cookie_header)) {
        headers.insert("x-client-id", cid);
      }
    }

    let tcp_stream = match crate::proxy_bridge::connect_proxied_tcp(proxy_url, "api.manus.im", 443).await
    {
      Ok(s) => s,
      Err(e) => {
        if attempt < retry_delays_ms.len() {
          let delay = crate::protocol_client::jitter_around_ms(retry_delays_ms[attempt], 300);
          tokio::time::sleep(Duration::from_millis(delay)).await;
          continue;
        }
        return ProtocolOutcome::FallbackWebView(format!("Cue WS 代理连接失败: {e}"));
      }
    };

    match tokio::time::timeout(
      Duration::from_secs(15),
      tokio_tungstenite::client_async_tls(req, tcp_stream),
    )
    .await
    {
      Ok(Ok((ws_stream, _))) => {
        ws_opt = Some(ws_stream);
        break;
      }
      Ok(Err(e)) => {
        let (status_opt, err_msg) = format_ws_handshake_error(&e);
        let low_err = err_msg.to_ascii_lowercase();
        let tls_or_io_retryable = status_opt.is_none()
          && (low_err.contains("tls")
            || low_err.contains("ssl")
            || low_err.contains("handshake")
            || low_err.contains("eof")
            || low_err.contains("reset")
            || low_err.contains("broken pipe")
            || low_err.contains("io"));
        let retryable = matches!(status_opt, Some(409 | 429 | 502 | 503)) || tls_or_io_retryable;
        if retryable && attempt < retry_delays_ms.len() {
          let delay = crate::protocol_client::jitter_around_ms(retry_delays_ms[attempt], 300);
          tokio::time::sleep(Duration::from_millis(delay)).await;
          continue;
        }
        return ProtocolOutcome::FallbackWebView(err_msg);
      }
      Err(_) => {
        if attempt < retry_delays_ms.len() {
          let delay = crate::protocol_client::jitter_around_ms(retry_delays_ms[attempt], 300);
          tokio::time::sleep(Duration::from_millis(delay)).await;
          continue;
        }
        return ProtocolOutcome::FallbackWebView("Cue WS 握手超时".to_string());
      }
    }
  }
  let mut ws = match ws_opt {
    Some(s) => s,
    None => return ProtocolOutcome::FallbackWebView("Cue WS 握手失败".to_string()),
  };

  let open_deadline = Instant::now() + Duration::from_secs(10);
  loop {
    let rem = open_deadline.saturating_duration_since(Instant::now());
    if rem.is_zero() {
      return ProtocolOutcome::FallbackWebView("Cue Engine.IO open 超时".to_string());
    }
    match tokio::time::timeout(rem, ws.next()).await {
      Ok(Some(Ok(Message::Text(t)))) => {
        if t.starts_with('0') {
          break;
        }
        if t == "2" {
          let _ = ws.send(Message::Text("3".into())).await;
        }
      }
      Ok(Some(Ok(Message::Ping(p)))) => {
        let _ = ws.send(Message::Pong(p)).await;
      }
      Ok(Some(Ok(_))) => continue,
      _ => return ProtocolOutcome::FallbackWebView("Cue Engine.IO open 读取失败".to_string()),
    }
  }

  let connect_pkt = if let Some(tok) = token {
    format!("40{}", serde_json::json!({ "token": tok }))
  } else {
    "40".to_string()
  };
  if ws.send(Message::Text(connect_pkt.into())).await.is_err() {
    return ProtocolOutcome::FallbackWebView("Cue Socket.IO CONNECT 发送失败".to_string());
  }

  let ack_deadline = Instant::now() + Duration::from_secs(10);
  loop {
    let rem = ack_deadline.saturating_duration_since(Instant::now());
    if rem.is_zero() {
      return ProtocolOutcome::FallbackWebView("Cue Socket.IO CONNECT 确认超时".to_string());
    }
    match tokio::time::timeout(rem, ws.next()).await {
      Ok(Some(Ok(Message::Text(t)))) => {
        if t == "2" {
          let _ = ws.send(Message::Text("3".into())).await;
          continue;
        }
        if t.starts_with("40") {
          break;
        }
        if t.starts_with("44") {
          return ProtocolOutcome::NeedsAuth(format!("Cue Socket.IO 鉴权失败: {t}"));
        }
      }
      Ok(Some(Ok(Message::Ping(p)))) => {
        let _ = ws.send(Message::Pong(p)).await;
      }
      Ok(Some(Ok(_))) => continue,
      _ => return ProtocolOutcome::FallbackWebView("Cue Socket.IO CONNECT Ack 失败".to_string()),
    }
  }

  let last_msg_id = last_remote_event_id
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .unwrap_or("new_session");
  let join_pkt = serde_json::json!([
    "message",
    {
      "id": gen_cue_id22(),
      "type": "join_session",
      "sessionId": session_uid,
      "lastMessageId": last_msg_id,
      "version": 2,
      "timestamp": now_ms()
    }
  ]);
  if ws
    .send(Message::Text(format!("42{join_pkt}").into()))
    .await
    .is_err()
  {
    return ProtocolOutcome::FallbackWebView("Cue join_session 发送失败".to_string());
  }
  if is_cue_protocol_capture_enabled() {
    cue_capture_push_main(serde_json::json!({
      "ts": now_ms(),
      "source": "cue-protocol",
      "kind": "ws_out",
      "socketEvent": "message",
      "eventType": "join_session",
      "sessionId": session_uid,
      "lastMessageId": last_msg_id,
      "payload": cue_sanitize_json(&join_pkt, 400, 20, 0),
    }));
  }

  // v31.12：等服务器确认已订阅本会话（session_subscriptions）再返回，
  // 否则刚切 Agent 后首条 user_message 可能在订阅生效前发出而收不到任何回复（表现为「Cue 未返回有效回复」）。
  let sub_deadline = Instant::now() + Duration::from_millis(2500);
  loop {
    let rem = sub_deadline.saturating_duration_since(Instant::now());
    if rem.is_zero() {
      break;
    }
    match tokio::time::timeout(rem, ws.next()).await {
      Ok(Some(Ok(Message::Text(t)))) => {
        if t == "2" {
          let _ = ws.send(Message::Text("3".into())).await;
          continue;
        }
        if let Some((ev_name, payload)) = parse_any_socketio_event_payload(&t) {
          let top_type = payload.get("type").and_then(|v| v.as_str()).unwrap_or("");
          if ev_name == "message" && top_type == "session_subscriptions" {
            break;
          }
          if payload
            .get("event")
            .and_then(|e| e.as_object())
            .and_then(|e| e.get("type"))
            .and_then(|v| v.as_str())
            .is_some_and(|t| t == "eventsNotifyEventsAfter")
          {
            // 订阅历史推送已到，也说明订阅生效了。
            break;
          }
        }
      }
      Ok(Some(Ok(Message::Ping(p)))) => {
        let _ = ws.send(Message::Pong(p)).await;
      }
      Ok(Some(Ok(Message::Pong(_)))) => continue,
      Ok(Some(Ok(Message::Close(_)))) | Ok(None) => break,
      Ok(Some(Ok(_))) => continue,
      Ok(Some(Err(_))) => break,
      Err(_) => break,
    }
  }

  ProtocolOutcome::Ok(ws)
}

/// v31.12：Cue 真实上传流程（来自官方前端公开 chunk 中的 file/v1/file.proto 与上传代码）：
/// 1) `file.v1.FileService/SignUrl`（Connect JSON RPC）拿 preSignUrl/cdnUrl；
/// 2) `PUT preSignUrl` 上传原始字节（Content-Type 为文件 MIME）；
/// 3) 把 cdnUrl 写入 user_message 的 attachments 字段。
/// 任一步失败都返回真实错误，绝不假成功。
pub async fn upload_cue_attachments(
  proxy_url: Option<&url::Url>,
  cookie_header: &str,
  session_uid: &str,
  attachments: &[crate::protocol_client::DirectUploadAttachment],
) -> Result<Vec<(String, Option<String>, Option<String>)>, String> {
  if attachments.is_empty() {
    return Ok(Vec::new());
  }
  let token = extract_cue_token(cookie_header);
  let client = build_protocol_http_client(proxy_url, 90)
    .map_err(|e| format!("Cue 上传客户端初始化失败: {e}"))?;
  let mut out: Vec<(String, Option<String>, Option<String>)> = Vec::new();
  for att in attachments {
    let name = att.name.trim().to_string();
    if name.is_empty() {
      continue;
    }
    if !out.is_empty() {
      // v34：多个附件逐个上传时，两个之间插 150–550ms 随机抖动
      crate::protocol_client::cue_step_jitter().await;
    }
    let mime = if att.mime_type.trim().is_empty() {
      "application/octet-stream".to_string()
    } else {
      att.mime_type.trim().to_string()
    };
    let bytes: Vec<u8> = if !att.data_base64.trim().is_empty() {
      let trimmed = att.data_base64.trim();
      let pure = if let Some(rest) = trimmed.strip_prefix("data:") {
        rest.split_once(',').map(|(_, b)| b).unwrap_or(trimmed)
      } else {
        trimmed
      };
      base64::engine::general_purpose::STANDARD
        .decode(pure.trim())
        .map_err(|e| format!("Cue 上传附件「{name}」base64 解码失败: {e}"))?
    } else if let Some(local_p) = att.local_path.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
      std::fs::read(local_p).map_err(|e| format!("Cue 上传附件「{name}」读取本地文件失败: {e}"))?
    } else {
      return Err(format!("Cue 上传附件「{name}」缺少文件内容"));
    };
    let size = bytes.len();
    let presign_body = serde_json::json!({
      "filename": name,
      "module": "PRE_SIGN_MODULE_SESSION_FILE",
      "sessionUid": session_uid,
    });
    let signed = match cue_rpc_post(
      &client,
      proxy_url,
      cookie_header,
      token.as_deref(),
      "file.v1.FileService/SignUrl",
      presign_body,
      true,
    )
    .await
    {
      ProtocolOutcome::Ok(v) => v,
      ProtocolOutcome::NeedsAuth(m) => return Err(m),
      ProtocolOutcome::FallbackWebView(m) => return Err(m),
      ProtocolOutcome::NeedsApproval { .. } => unreachable!(),
    };
    let pre_sign = signed
      .get("preSignUrl")
      .or_else(|| signed.get("pre_sign_url"))
      .and_then(|v| v.as_str())
      .map(str::trim)
      .filter(|s| s.starts_with("http"));
    let cdn_url = signed
      .get("cdnUrl")
      .or_else(|| signed.get("cdn_url"))
      .or_else(|| signed.get("objectUrl"))
      .or_else(|| signed.get("object_url"))
      .and_then(|v| v.as_str())
      .map(str::trim)
      .filter(|s| s.starts_with("http"));
    let (Some(pre_sign), Some(cdn_url)) = (pre_sign, cdn_url) else {
      return Err(format!(
        "Cue 上传预签名失败：SignUrl 响应缺少 preSignUrl/cdnUrl（附件「{name}」）"
      ));
    };
    let put_resp = client
      .put(pre_sign)
      .header(reqwest::header::CONTENT_TYPE, mime.clone())
      .body(bytes)
      .send()
      .await
      .map_err(|e| format!("Cue 上传附件「{name}」失败: {}", crate::protocol_client::format_reqwest_error(&e)))?;
    let put_status = put_resp.status();
    if !put_status.is_success() {
      let body_head = put_resp
        .text()
        .await
        .unwrap_or_default()
        .chars()
        .take(160)
        .collect::<String>();
      return Err(format!(
        "Cue 上传附件「{name}」失败 HTTP {}{}",
        put_status.as_u16(),
        if body_head.trim().is_empty() { String::new() } else { format!(": {}", body_head.trim()) }
      ));
    }
    let _ = size;
    out.push((cdn_url.to_string(), Some(mime), Some(name)));
  }
  Ok(out)
}

pub async fn send_and_stream_reply(
  proxy_url: Option<&url::Url>,
  cookie_header: &str,
  timezone: Option<&str>,
  prompt: &str,
  bound_thread_url: Option<&str>,
  progress_tx: Option<tokio::sync::mpsc::UnboundedSender<String>>,
) -> ProtocolOutcome<ProtocolReply> {
  match send_and_stream_reply_with_meta(
    proxy_url,
    cookie_header,
    timezone,
    prompt,
    bound_thread_url,
    None,
    progress_tx,
    None,
    None,
  )
  .await
  {
    ProtocolOutcome::Ok(res) => ProtocolOutcome::Ok(res.reply),
    ProtocolOutcome::NeedsAuth(m) => ProtocolOutcome::NeedsAuth(m),
    ProtocolOutcome::FallbackWebView(m) => ProtocolOutcome::FallbackWebView(m),
    ProtocolOutcome::NeedsApproval {
      partial_text,
      thread_url,
      approval,
    } => ProtocolOutcome::NeedsApproval {
      partial_text,
      thread_url,
      approval,
    },
  }
}

pub async fn send_and_stream_reply_with_meta(
  proxy_url: Option<&url::Url>,
  cookie_header: &str,
  timezone: Option<&str>,
  prompt: &str,
  bound_thread_url: Option<&str>,
  last_remote_event_id: Option<&str>,
  progress_tx: Option<tokio::sync::mpsc::UnboundedSender<String>>,
  stream_tx: Option<tokio::sync::mpsc::UnboundedSender<CueStreamUpdate>>,
  checkpoint: Option<SubmissionCheckpoint<'_, bool>>,
) -> ProtocolOutcome<CueSendResult> {
  send_and_stream_reply_with_meta_attachments(
    proxy_url,
    cookie_header,
    timezone,
    prompt,
    bound_thread_url,
    last_remote_event_id,
    progress_tx,
    stream_tx,
    &[],
    checkpoint,
  )
  .await
}

#[allow(clippy::too_many_arguments)]
pub async fn send_and_stream_reply_with_meta_attachments(
  proxy_url: Option<&url::Url>,
  cookie_header: &str,
  timezone: Option<&str>,
  prompt: &str,
  bound_thread_url: Option<&str>,
  last_remote_event_id: Option<&str>,
  progress_tx: Option<tokio::sync::mpsc::UnboundedSender<String>>,
  stream_tx: Option<tokio::sync::mpsc::UnboundedSender<CueStreamUpdate>>,
  attachments: &[crate::protocol_client::DirectUploadAttachment],
  checkpoint: Option<SubmissionCheckpoint<'_, bool>>,
) -> ProtocolOutcome<CueSendResult> {
  if cookie_header.trim().is_empty() {
    return ProtocolOutcome::NeedsAuth("缺少 Cue 登录 Cookie".to_string());
  }
  let token = extract_cue_token(cookie_header);
  let client = match build_protocol_http_client(proxy_url, 90) {
    Ok(c) => c,
    Err(e) => return ProtocolOutcome::FallbackWebView(e),
  };

  let (session_uid, thread_url) =
    match resolve_session_uid(&client, proxy_url, cookie_header, token.as_deref(), bound_thread_url).await {
      ProtocolOutcome::Ok(pair) => pair,
      ProtocolOutcome::NeedsAuth(m) => return ProtocolOutcome::NeedsAuth(m),
      ProtocolOutcome::FallbackWebView(m) => return ProtocolOutcome::FallbackWebView(m),
      ProtocolOutcome::NeedsApproval { .. } => unreachable!(),
    };
  // v34：多步发送流程之间加入 150–550ms 随机抖动（解析会话 → 上传附件 → 建 WebSocket）。
  crate::protocol_client::cue_step_jitter().await;
  // v31.12：先真实上传附件（SignUrl -> PUT），失败直接回真实错误。
  let uploaded_atts: Vec<(String, Option<String>, Option<String>)> = if attachments.is_empty() {
    Vec::new()
  } else {
    match upload_cue_attachments(proxy_url, cookie_header, &session_uid, attachments).await {
      Ok(v) => v,
      Err(e) => return ProtocolOutcome::FallbackWebView(e),
    }
  };
  let trace = std::env::var("MAAM_CUE_TRACE").as_deref() == Ok("1");
  if trace {
    eprintln!(
      "[cue-trace] session_uid={} thread_url={} token_len={}",
      session_uid,
      thread_url,
      token.as_deref().map_or(0, |s| s.len())
    );
  }

  crate::protocol_client::cue_step_jitter().await;
  let mut ws = match open_cue_socketio_ws(
    proxy_url,
    cookie_header,
    token.as_deref(),
    timezone,
    &session_uid,
    last_remote_event_id,
  )
  .await
  {
    ProtocolOutcome::Ok(s) => s,
    ProtocolOutcome::NeedsAuth(m) => return ProtocolOutcome::NeedsAuth(m),
    ProtocolOutcome::FallbackWebView(m) => return ProtocolOutcome::FallbackWebView(m),
    ProtocolOutcome::NeedsApproval { .. } => unreachable!(),
  };

  let msg_id = gen_cue_id22();
  let sent_at_ms = now_ms();
  let upload_atts_json: Vec<Value> = uploaded_atts
    .iter()
    .map(|(url, mime, name)| {
      let kind = classify_cue_attachment_kind(url, mime.as_deref(), name.as_deref());
      serde_json::json!({
        "type": if kind == "image" { "image" } else { "file" },
        "filename": name.clone().unwrap_or_else(|| "attachment".to_string()),
        "url": url,
        "path": name.clone().unwrap_or_default(),
        "contentType": mime.clone().unwrap_or_else(|| "application/octet-stream".to_string()),
      })
    })
    .collect();
  let mut user_msg_body = serde_json::json!({
    "id": msg_id,
    "type": "user_message",
    "sessionId": session_uid,
    "timestamp": sent_at_ms,
    "agentVersion": "agent",
    "messageType": "text",
    "content": prompt
  });
  if !upload_atts_json.is_empty() {
    if let Some(obj) = user_msg_body.as_object_mut() {
      obj.insert("attachments".to_string(), Value::Array(upload_atts_json));
    }
  }
  let user_msg_pkt = serde_json::json!(["message", user_msg_body]);
  if let Some(checkpoint) = checkpoint {
    if let Err(error) = checkpoint(true).await {
      return ProtocolOutcome::FallbackWebView(error);
    }
  }
  if ws
    .send(Message::Text(format!("42{user_msg_pkt}").into()))
    .await
    .is_err()
  {
    if let Some(cp) = checkpoint {
      let _ = cp(false).await;
    }
    return ProtocolOutcome::FallbackWebView("Cue user_message 发送失败".to_string());
  }
  if is_cue_protocol_capture_enabled() {
    cue_capture_push_main(serde_json::json!({
      "ts": now_ms(),
      "source": "cue-protocol",
      "kind": "ws_out",
      "socketEvent": "message",
      "eventType": "user_message",
      "sessionId": session_uid,
      "payload": cue_sanitize_json(&user_msg_pkt, 600, 20, 0),
    }));
  }

  let mut acc = CueStreamAccumulator {
    expected_user_msg_id: Some(msg_id.clone()),
    send_started_ms: sent_at_ms,
    ..CueStreamAccumulator::default()
  };
  let total_deadline = Instant::now() + Duration::from_secs(600);
  let mut settle_grace_deadline: Option<Instant> = None;
  let mut last_activity = Instant::now();
  let mut last_emitted = String::new();

  loop {
    let now = Instant::now();
    if now >= total_deadline {
      break;
    }
    let step_timeout = if let Some(grace) = settle_grace_deadline {
      if now >= grace {
        break;
      }
      grace.saturating_duration_since(now)
    } else {
      let base = total_deadline.saturating_duration_since(now).min(Duration::from_secs(30));
      let reply_activity = acc.seen_running
        || !acc.streams.is_empty()
        || !acc.complete_ids.is_empty()
        || !acc.attachments.is_empty();
      // v31.12：收到回复后更快收尾（不傻等）：
      // - 1v1 已经出现完整 chat 帧 / 流式内容时，2.5s 无新帧即收尾；
      // - 群聊没有 groupState 时，2.5s 无新帧即收尾；有 groupState 且进入空闲（waiting/queued 清空）时 600ms。
      let idle_cap: Option<Duration> = if acc.group_chat {
        if acc.group_seen_state {
          if acc.group_idle && reply_activity {
            Some(Duration::from_millis(600))
          } else {
            None
          }
        } else if acc.seen_running {
          Some(Duration::from_millis(2500))
        } else {
          None
        }
      } else if reply_activity {
        Some(Duration::from_millis(2500))
      } else {
        None
      };
      if let Some(cap) = idle_cap {
        let elapsed = last_activity.elapsed();
        if elapsed >= cap {
          break;
        }
        base.min(cap.saturating_sub(elapsed))
      } else {
        base
      }
    };

    match tokio::time::timeout(step_timeout, ws.next()).await {
      Ok(Some(Ok(Message::Text(t)))) => {
        last_activity = Instant::now();
        if trace {
          eprintln!("[cue-trace] ws-in: {}", &t[..t.len().min(500)]);
        }
        if t == "2" {
          let _ = ws.send(Message::Text("3".into())).await;
          continue;
        }
        cue_capture_ws_frame("ws_in_send", &session_uid, &t);
        if let Some((ev_name, payload)) = parse_any_socketio_event_payload(&t) {
          let looks_like_event = ev_name == "message"
            || payload
              .as_object()
              .is_some_and(|obj| obj.get("event").is_some() || obj.get("type").is_some());
          if !looks_like_event {
            continue;
          }
          let changed = acc.push_frame(&payload, &session_uid);
          if changed {
            if let Some(ref stx) = stream_tx {
              let _ = stx.send(acc.stream_update());
            }
            let cur = acc.combined_text();
            if !cur.is_empty() && cur != last_emitted {
              last_emitted = cur.clone();
              if let Some(ref tx) = progress_tx {
                let _ = tx.send(cur);
              }
            }
          }
          if acc.settled {
            if settle_grace_deadline.is_none() {
              let cur = acc.combined_text();
              if cur.is_empty() && acc.attachments.is_empty() {
                settle_grace_deadline = Some(Instant::now() + Duration::from_millis(800));
              } else {
                settle_grace_deadline = Some(Instant::now() + Duration::from_millis(600));
              }
            }
          } else {
            settle_grace_deadline = None;
          }
        }
      }
      Ok(Some(Ok(Message::Ping(p)))) => {
        last_activity = Instant::now();
        let _ = ws.send(Message::Pong(p)).await;
      }
      Ok(Some(Ok(Message::Pong(_)))) => {
        last_activity = Instant::now();
        continue;
      }
      Ok(Some(Ok(Message::Close(_)))) | Ok(None) => break,
      Ok(Some(Ok(_))) => continue,
      Ok(Some(Err(e))) => {
        // v39.7.1：WS 接收错误（真实断连 / 网络报错）→ 写入 error_msg，空正文时走 FallbackWebView 如实报错；
        // 仅正常关闭 / 安静超时且全程无报错、无正文时才落「收到，主人」。
        if acc.error_msg.is_none() {
          acc.error_msg = Some(format!("Cue 实时连接中断: {e}"));
        }
        break;
      }
      Err(_) => {
        if settle_grace_deadline.is_some() {
          break;
        }
        let reply_activity = acc.seen_running
          || !acc.streams.is_empty()
          || !acc.complete_ids.is_empty()
          || !acc.attachments.is_empty();
        if acc.group_chat && acc.group_seen_state && acc.group_idle && reply_activity
          && last_activity.elapsed() >= Duration::from_millis(600)
        {
          break;
        }
        if reply_activity && last_activity.elapsed() >= Duration::from_millis(2500) {
          break;
        }
        if last_activity.elapsed() >= Duration::from_secs(90) {
          break;
        }
      }
    }
  }

  let _ = ws.close(None).await;

  // v31.9：收尾时向流式 UI 发送最终快照（清掉「输入中」状态，所有气泡标记完成）。
  if let Some(ref stx) = stream_tx {
    let mut fin = acc.stream_update();
    fin.typing_agent_ids.clear();
    fin.group_active = false;
    for b in &mut fin.bubbles {
      b.done = true;
    }
    let _ = stx.send(fin);
  }

  let text = acc.combined_text();
  if text.is_empty() && acc.attachments.is_empty() {
    if let Some(err) = acc.error_msg {
      return ProtocolOutcome::FallbackWebView(err);
    }
    // v31.12：WS 没有收到回复时（刚切 Agent 订阅延迟等），再从 getSessionView 兜底找本轮回复。
    // v31.13：首条消息常见「对方已收到，但会话视图晚 1~2 秒才落地」——空手时每 1.5 秒重拉一次，
    // 最多 3 次（约 3 秒），避免把已送达的消息误报成「未返回有效回复」。
    let mut fb_msgs = Vec::new();
    for attempt in 0..3 {
      fb_msgs = fetch_cue_recent_assistant_replies(
        &client,
        cookie_header,
        token.as_deref(),
        &session_uid,
        sent_at_ms,
      )
      .await;
      if !fb_msgs.is_empty() {
        break;
      }
      if attempt < 2 {
        // v34：兜底轮询间隔由固定 1.5s 改为带抖动的 1.1–1.9s
        crate::protocol_client::jitter_sleep(1100, 1900).await;
      }
    }
    if !fb_msgs.is_empty() {
      let mut fb_bubbles: Vec<CueReplyBubble> = Vec::new();
      let mut fb_texts: Vec<String> = Vec::new();
      let mut fb_all_media: Vec<GroupMediaAttachment> = Vec::new();
      for m in fb_msgs {
        let media = convert_attachments_to_media(
          proxy_url,
          cookie_header,
          &m.content,
          m.attachments.clone(),
        )
        .await;
        if !m.content.trim().is_empty() {
          fb_texts.push(m.content.trim().to_string());
        }
        if fb_all_media.is_empty() && !media.is_empty() {
          fb_all_media = media.clone();
        }
        fb_bubbles.push(CueReplyBubble {
          remote_id: m.id.clone(),
          text: m.content.trim().to_string(),
          sender_name: m.sender_name.clone().filter(|s| !looks_like_raw_cue_id(s)),
          sender_agent_id: m.sender_agent_id.clone(),
          created_at_ms: m.created_at_ms,
          media,
        });
      }
      let fb_bubbles = CueStreamAccumulator::dedup_bubbles(fb_bubbles);
      let fb_text = fb_texts.join("\n\n");
      if !fb_text.trim().is_empty() || !fb_all_media.is_empty() {
        let last_id = fb_bubbles.last().map(|b| b.remote_id.clone());
        let last_name = fb_bubbles.last().and_then(|b| b.sender_name.clone());
        return ProtocolOutcome::Ok(CueSendResult {
          reply: ProtocolReply {
            text: fb_text,
            media: fb_all_media,
            thread_url: Some(thread_url),
          },
          last_event_id: last_id.clone(),
          user_remote_id: Some(msg_id),
          assistant_remote_id: last_id,
          sender_name: last_name,
          bubbles: fb_bubbles,
        });
      }
    }
    eprintln!(
      "[cue-ws] empty reply for session={} user_acked={} seen_running={} settled={}",
      session_uid, acc.user_msg_acked, acc.seen_running, acc.settled
    );
    // v39.7：user_message 已成功发出（ws.send 成功）但流式/兜底拉取均为空或超时——
    // 属于「已送达但无回复」，绝不走 FallbackWebView 标红「发送失败」，直接落一条正常回复「收到，主人」。
    return ProtocolOutcome::Ok(CueSendResult {
      reply: ProtocolReply {
        text: crate::protocol_client::DELIVERED_NO_REPLY_TEXT.to_string(),
        media: Vec::new(),
        thread_url: Some(thread_url),
      },
      last_event_id: acc.last_event_id.clone(),
      user_remote_id: Some(msg_id),
      assistant_remote_id: None,
      sender_name: None,
      bubbles: Vec::new(),
    });
  }

  let last_event_id = acc.last_event_id.clone();
  let assistant_remote_id = acc.assistant_msg_ids.last().cloned();
  // v31.5（需求 10）：先提取发送成员名（只借 acc），再移走 acc.attachments 做附件转媒体。
  let sender_name = assistant_remote_id
    .as_deref()
    .and_then(|id| acc.sender_name_for(id))
    .or_else(|| acc.sender_name_any());
  // v31.8：按 messageEventId 拆分多个 Agent 的回复，每个气泡单独转媒体。
  let mut bubbles = acc.reply_bubbles();
  for bubble in &mut bubbles {
    if !bubble.media.is_empty() {
      continue;
    }
    let atts = acc
      .stream_attachments
      .get(&bubble.remote_id)
      .cloned()
      .unwrap_or_default();
    if !atts.is_empty() {
      let media = convert_attachments_to_media(
        proxy_url,
        cookie_header,
        &bubble.text,
        atts,
      )
      .await;
      bubble.media = media;
    }
  }
  if bubbles.is_empty() && (!text.is_empty() || !acc.attachments.is_empty()) {
    let media = convert_attachments_to_media(proxy_url, cookie_header, &text, acc.attachments.clone()).await;
    bubbles.push(CueReplyBubble {
      remote_id: assistant_remote_id
        .clone()
        .unwrap_or_else(|| "_default".to_string()),
      text: text.clone(),
      sender_name: sender_name.clone(),
      sender_agent_id: assistant_remote_id
        .as_deref()
        .and_then(|id| acc.sender_agent_ids.get(id).cloned()),
      created_at_ms: 0,
      media,
    });
  }
  let media = convert_attachments_to_media(proxy_url, cookie_header, &text, acc.attachments).await;

  ProtocolOutcome::Ok(CueSendResult {
    reply: ProtocolReply {
      text,
      media,
      thread_url: Some(thread_url),
    },
    last_event_id,
    user_remote_id: acc.expected_user_msg_id,
    assistant_remote_id,
    sender_name,
    bubbles,
  })
}

fn scan_session_view_node(
  node: &Value,
  msgs: &mut BTreeMap<String, CueRemoteMessage>,
  latest_event_id: &mut Option<String>,
  latest_ts: &mut u64,
  pending_parent: bool,
) {
  match node {
    Value::Array(arr) => {
      for item in arr {
        scan_session_view_node(item, msgs, latest_event_id, latest_ts, pending_parent);
      }
    }
    Value::Object(map) => {
      let msg_status = map
        .get("messageStatus")
        .and_then(|v| v.as_str())
        .unwrap_or("");
      let is_pending = pending_parent || msg_status == "pending";
      let ev_type = map.get("type").and_then(|v| v.as_str()).unwrap_or("");
      let ev_ts = map.get("timestamp").and_then(|v| v.as_u64()).unwrap_or(0);
      if let Some(id) = map
        .get("id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
      {
        if ev_type != "chatDelta" && ev_ts >= *latest_ts && ev_type != "" {
          *latest_ts = ev_ts;
          *latest_event_id = Some(id.to_string());
        }
      }
      if ev_type == "chat" && !is_pending {
        // v31.6：Cue 群聊（channel）里多成员消息的 sender 可能是成员/Agent 标识（未必是字面 "assistant"），
        // 只要不是 user 的 chat 都按 assistant 气泡展示（用 sender_name 区分成员）。
        // v31.8：groupMessage.sender.type == "user" 也按用户消息处理。
        let role = if event_sender_is_user(map) {
          Some("user")
        } else {
          Some("assistant")
        };
        let hidden = map.get("noRender").and_then(|v| v.as_bool()).unwrap_or(false)
          || map.get("userCanceled").and_then(|v| v.as_bool()).unwrap_or(false);
        if let (Some(role_str), Some(id)) = (
          role,
          map
            .get("id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty()),
        ) {
          if !hidden {
            let content = extract_event_content(map);
            let attachments = extract_event_attachments(map);
            if !content.trim().is_empty() || !attachments.is_empty() {
              let replace = match msgs.get(id) {
                None => true,
                Some(prev) => {
                  content.len() > prev.content.len()
                    || attachments.len() > prev.attachments.len()
                    || ev_ts > prev.created_at_ms
                }
              };
              if replace {
                let (sender_agent_id, sender_name) = resolve_event_sender_name(map);
                msgs.insert(
                  id.to_string(),
                  CueRemoteMessage {
                    id: id.to_string(),
                    role: role_str.to_string(),
                    content,
                    created_at_ms: ev_ts,
                    attachments,
                    sender_name,
                    sender_agent_id,
                  },
                );
              }
            }
          }
        }
      }
      for (k, v) in map {
        if k == "turns"
          || k == "events"
          || k == "event"
          || k == "blocks"
          || k == "items"
          || k == "page"
          || k == "result"
          || k == "results"
          || k == "messages"
          || k == "records"
          || k == "list"
          || k == "data"
        {
          scan_session_view_node(v, msgs, latest_event_id, latest_ts, is_pending);
        }
      }
    }
    _ => {}
  }
}

pub fn parse_session_view_messages(root: &Value) -> (Vec<CueRemoteMessage>, Option<String>) {
  record_cue_agent_names_from_json(root);
  let mut by_id: BTreeMap<String, CueRemoteMessage> = BTreeMap::new();
  let mut latest_event_id: Option<String> = None;
  let mut latest_ts: u64 = 0;
  scan_session_view_node(root, &mut by_id, &mut latest_event_id, &mut latest_ts, false);
  let mut list: Vec<CueRemoteMessage> = by_id.into_values().collect();
  list.sort_by(|a, b| {
    a.created_at_ms
      .cmp(&b.created_at_ms)
      .then_with(|| a.id.cmp(&b.id))
  });
  (list, latest_event_id)
}

pub async fn fetch_session_messages(
  proxy_url: Option<&url::Url>,
  cookie_header: &str,
  bound_thread_url: Option<&str>,
) -> ProtocolOutcome<(String, String, Vec<CueRemoteMessage>, Option<String>)> {
  if cookie_header.trim().is_empty() {
    return ProtocolOutcome::NeedsAuth("缺少 Cue 登录 Cookie".to_string());
  }
  let token = extract_cue_token(cookie_header);
  let client = match build_protocol_http_client(proxy_url, 20) {
    Ok(c) => c,
    Err(e) => return ProtocolOutcome::FallbackWebView(e),
  };

  // V1.1.22（第 8 项）：拉取会话消息一律严格按明确绑定的 sessionUid（绝不兜底猜主 1v1 会话）
  let (session_uid, thread_url) = match resolve_session_uid_strict(bound_thread_url).await {
    ProtocolOutcome::Ok(pair) => pair,
    ProtocolOutcome::NeedsAuth(m) => return ProtocolOutcome::NeedsAuth(m),
    ProtocolOutcome::FallbackWebView(m) => return ProtocolOutcome::FallbackWebView(m),
    ProtocolOutcome::NeedsApproval { .. } => unreachable!(),
  };

  let mut last_err = None;
  let mut empty_ok: Option<(String, String, Vec<CueRemoteMessage>, Option<String>)> = None;
  // v31.5（需求 10）：Cue 群聊（channel）会话的历史视图 type 未公开文档化：
  // 依次容错尝试 type=private → type=channel → 不带 type（每种再试 layout=events / 默认），
  // 任一返回消息即采用；全部为空时返回首次成功解析的空结果，全部失败才报最后错误。
  let mut session_view_attempts: usize = 0;
  for type_suffix in ["&type=private", "&type=channel", ""] {
    for layout_suffix in ["&layout=events", ""] {
      // v34：getSessionView 多次容错尝试之间插 120–320ms 随机抖动，避免固定节拍连打
      if session_view_attempts > 0 {
        crate::protocol_client::jitter_sleep(120, 320).await;
      }
      session_view_attempts += 1;
      let url = format!(
        "{CUE_API_ORIGIN}/api/chat/getSessionView?sessionId={session_uid}{type_suffix}{layout_suffix}"
      );
      let resp = match client
        .get(&url)
        .headers(cue_rpc_headers(cookie_header, token.as_deref()))
        .send()
        .await
      {
        Ok(r) => r,
        Err(e) => {
          last_err = Some(format!("Cue 会话拉取失败: {e}"));
          continue;
        }
      };
      let status = resp.status();
      if status.as_u16() == 401 || status.as_u16() == 403 {
        return ProtocolOutcome::NeedsAuth(format!("Cue 登录已失效 (HTTP {})", status.as_u16()));
      }
      let text = resp.text().await.unwrap_or_default();
      if !status.is_success() {
        if is_cue_protocol_capture_enabled() {
          cue_capture_push_main(serde_json::json!({
            "ts": now_ms(),
            "source": "cue-protocol",
            "kind": "cue_getSessionView",
            "sessionUid": session_uid,
            "type": type_suffix.trim_start_matches('&'),
            "layout": layout_suffix.trim_start_matches('&'),
            "httpStatus": status.as_u16(),
            "error": "http_error",
            "responseTextHead": cue_sanitize_text(&text, 600),
          }));
        }
        last_err = Some(format!("Cue getSessionView HTTP {}", status.as_u16()));
        continue;
      }
      let Ok(parsed) = serde_json::from_str::<Value>(&text) else {
        last_err = Some("Cue getSessionView JSON 无效".to_string());
        continue;
      };
      let (msgs, latest_event_id) = parse_session_view_messages(&parsed);
      record_cue_agent_names_from_json(&parsed);
      // v31.6：把每次 getSessionView 尝试（包括 type=channel 与空结果）脱敏后记入协议抓包缓冲，
      // 方便核对真实的 Cue 群聊历史载荷字段名（sender / senderName / events 结构等）。
      if is_cue_protocol_capture_enabled() {
        let type_value = type_suffix.trim_start_matches('&');
        let layout_value = layout_suffix.trim_start_matches('&');
        let sample: Vec<Value> = msgs
          .iter()
          .take(12)
          .map(|m| {
            serde_json::json!({
              "id": m.id,
              "role": m.role,
              "senderName": m.sender_name,
              "createdAtMs": m.created_at_ms,
              "content": cue_sanitize_text(&m.content, 400),
              "attachments": m.attachments.len(),
            })
          })
          .collect();
        cue_capture_push_main(serde_json::json!({
          "ts": now_ms(),
          "source": "cue-protocol",
          "kind": "cue_getSessionView",
          "sessionUid": session_uid,
          "type": type_value,
          "layout": layout_value,
          "httpStatus": status.as_u16(),
          "messageCount": msgs.len(),
          "latestEventId": latest_event_id,
          "messagesSample": sample,
          "response": cue_sanitize_json(&parsed, 300, 24, 0),
        }));
      }
      if !msgs.is_empty() && type_suffix == "&type=channel" {
        crate::observability::log_event(
          "INFO",
          "cue",
          &format!(
            "Cue 群聊历史（getSessionView type=channel）：session={session_uid} HTTP {} 消息 {} 条（带发送者名 {} 条）",
            status.as_u16(),
            msgs.len(),
            msgs.iter().filter(|m| m.sender_name.is_some()).count()
          ),
        );
      }
      if !msgs.is_empty() {
        return ProtocolOutcome::Ok((session_uid.clone(), thread_url.clone(), msgs, latest_event_id));
      }
      if empty_ok.is_none() {
        empty_ok = Some((session_uid.clone(), thread_url.clone(), msgs, latest_event_id));
      }
    }
  }
  if let Some(ok) = empty_ok {
    return ProtocolOutcome::Ok(ok);
  }

  ProtocolOutcome::FallbackWebView(last_err.unwrap_or_else(|| "Cue getSessionView 请求失败".to_string()))
}

/// v31.12：指定 session_uid 直接拉 getSessionView，找回本轮（since_ms 之后）尚未通过 WS 收到的 assistant 回复。
async fn fetch_cue_recent_assistant_replies(
  client: &reqwest::Client,
  cookie_header: &str,
  token: Option<&str>,
  session_uid: &str,
  since_ms: u64,
) -> Vec<CueRemoteMessage> {
  let mut recent_attempts: usize = 0;
  for (type_suffix, layout_suffix) in [
    ("&type=private", "&layout=events"),
    ("&type=private", ""),
    ("&type=channel", "&layout=events"),
    ("", ""),
  ] {
    if recent_attempts > 0 {
      // v34：兜底回看 getSessionView 的多次尝试之间插 80–220ms 随机抖动
      crate::protocol_client::jitter_sleep(80, 220).await;
    }
    recent_attempts += 1;
    let url = format!(
      "{CUE_API_ORIGIN}/api/chat/getSessionView?sessionId={session_uid}{type_suffix}{layout_suffix}"
    );
    let Ok(resp) = client
      .get(&url)
      .headers(cue_rpc_headers(cookie_header, token))
      .send()
      .await
    else {
      continue;
    };
    if !resp.status().is_success() {
      continue;
    }
    let Ok(text) = resp.text().await else {
      continue;
    };
    let Ok(parsed) = serde_json::from_str::<Value>(&text) else {
      continue;
    };
    let (msgs, _latest) = parse_session_view_messages(&parsed);
    let cutoff = since_ms.saturating_sub(3_000);
    let picked: Vec<CueRemoteMessage> = msgs
      .into_iter()
      .filter(|m| {
        m.role == "assistant"
          && (m.created_at_ms == 0 || m.created_at_ms >= cutoff)
          && (!m.content.trim().is_empty() || !m.attachments.is_empty())
      })
      .collect();
    if !picked.is_empty() {
      return picked;
    }
  }
  Vec::new()
}

#[allow(dead_code)]
pub enum CueListenerOutcome {
  Stopped,
  NeedsAuth(String),
  Disconnected(String),
}

pub async fn run_cue_session_listener(
  proxy_url: Option<&url::Url>,
  cookie_header: &str,
  timezone: Option<&str>,
  bound_thread_url: Option<&str>,
  last_remote_event_id: Option<&str>,
  mut cancel_rx: tokio::sync::watch::Receiver<bool>,
  event_tx: tokio::sync::mpsc::UnboundedSender<(String, Option<String>, Vec<CueRemoteMessage>)>,
) -> CueListenerOutcome {
  if cookie_header.trim().is_empty() {
    return CueListenerOutcome::NeedsAuth("缺少 Cue 登录 Cookie".to_string());
  }
  let token = extract_cue_token(cookie_header);
  let client = match build_protocol_http_client(proxy_url, 20) {
    Ok(c) => c,
    Err(e) => return CueListenerOutcome::Disconnected(e),
  };

  // V1.1.22（第 8 项）：实时监听只订阅明确绑定的 sessionUid（绝不兜底猜会话）
  let (session_uid, thread_url) = match resolve_session_uid_strict(bound_thread_url).await {
    ProtocolOutcome::Ok(pair) => pair,
    ProtocolOutcome::NeedsAuth(m) => return CueListenerOutcome::NeedsAuth(m),
    ProtocolOutcome::FallbackWebView(m) => {
      crate::observability::log_event("WARN", "cue", &format!("Cue 实时监听拒绝启动：{m}"));
      return CueListenerOutcome::Stopped;
    }
    ProtocolOutcome::NeedsApproval { .. } => unreachable!(),
  };

  let mut ws = match open_cue_socketio_ws(
    proxy_url,
    cookie_header,
    token.as_deref(),
    timezone,
    &session_uid,
    last_remote_event_id,
  )
  .await
  {
    ProtocolOutcome::Ok(s) => s,
    ProtocolOutcome::NeedsAuth(m) => return CueListenerOutcome::NeedsAuth(m),
    ProtocolOutcome::FallbackWebView(m) => return CueListenerOutcome::Disconnected(m),
    ProtocolOutcome::NeedsApproval { .. } => unreachable!(),
  };

  let mut acc = CueStreamAccumulator::default();
  let mut emitted_sigs: std::collections::HashMap<String, (usize, usize)> =
    std::collections::HashMap::new();
  let mut delta_ts: std::collections::HashMap<String, u64> = std::collections::HashMap::new();
  let mut last_activity = Instant::now();

  loop {
    if *cancel_rx.borrow() {
      let _ = ws.close(None).await;
      return CueListenerOutcome::Stopped;
    }
    tokio::select! {
      _ = cancel_rx.changed() => {
        if *cancel_rx.borrow() {
          let _ = ws.close(None).await;
          return CueListenerOutcome::Stopped;
        }
      }
      frame = tokio::time::timeout(Duration::from_secs(35), ws.next()) => {
        match frame {
          Ok(Some(Ok(Message::Text(t)))) => {
            last_activity = Instant::now();
            if t == "2" {
              let _ = ws.send(Message::Text("3".into())).await;
              continue;
            }
            // v31.6：先把每一帧入站消息（脱敏摘要）记入协议抓包缓冲，便于核对群聊多成员载荷字段。
            cue_capture_ws_frame("ws_in_listener", &session_uid, &t);
            if let Some((ev_name, payload)) = parse_any_socketio_event_payload(&t) {
              let looks_like_event = ev_name == "message"
                || payload
                  .as_object()
                  .is_some_and(|obj| obj.get("event").is_some() || obj.get("type").is_some());
              if !looks_like_event {
                continue;
              }
              let mut direct_msgs: BTreeMap<String, CueRemoteMessage> = BTreeMap::new();
              let mut latest_id = acc.last_event_id.clone();
              let mut latest_ts = 0u64;
              if let Some(sid) = payload.get("sessionId").and_then(|v| v.as_str()) {
                if !sid.is_empty() && sid != session_uid {
                  continue;
                }
              }
              // V1.1.22（第 8 项）：顶层 sessionId 之外再查嵌套 session 字段；只要出现非本会话的 session 标识整帧丢弃
              if let Some(other) = foreign_session_id_in_payload(&payload, &session_uid) {
                crate::observability::log_event(
                  "WARN",
                  "cue",
                  &format!("Cue 实时推送：丢弃其他会话的帧（目标={session_uid} 帧内={other}）"),
                );
                continue;
              }
              if let Some(ev) = payload.get("event").and_then(|v| v.as_object()) {
                if ev.get("type").and_then(|v| v.as_str()) == Some("chatDelta") {
                  if let (Some(tid), Some(ts)) = (
                    ev.get("targetEventId").and_then(|v| v.as_str()),
                    ev.get("timestamp").and_then(|v| v.as_u64()),
                  ) {
                    delta_ts.entry(tid.to_string()).or_insert(ts);
                  }
                }
              }
              acc.push_frame(&payload, &session_uid);
              if let Some(id) = acc.last_event_id.as_ref() {
                latest_id = Some(id.clone());
              }
              scan_session_view_node(&payload, &mut direct_msgs, &mut latest_id, &mut latest_ts, false);

              let mut out_batch: Vec<CueRemoteMessage> = Vec::new();
              for (_, msg) in direct_msgs {
                if msg.role == "assistant" {
                  let sig = (msg.content.len(), msg.attachments.len());
                  if emitted_sigs.get(&msg.id) != Some(&sig) {
                    emitted_sigs.insert(msg.id.clone(), sig);
                    out_batch.push(msg);
                  }
                }
              }
              if acc.settled {
                for id in &acc.active_order {
                  if id == "_default" || emitted_sigs.contains_key(id) {
                    continue;
                  }
                  if let Some(txt) = acc.streams.get(id) {
                    let clean = txt.trim();
                    if !clean.is_empty() {
                      emitted_sigs.insert(id.clone(), (clean.len(), 0));
                      out_batch.push(CueRemoteMessage {
                        id: id.clone(),
                        role: "assistant".to_string(),
                        content: clean.to_string(),
                        created_at_ms: delta_ts.get(id).copied().unwrap_or_else(now_ms),
                        attachments: Vec::new(),
                        sender_name: acc.sender_name_for(id),
                        sender_agent_id: acc.sender_agent_id_for(id),
                      });
                    }
                  }
                }
                acc.streams.clear();
                acc.active_order.clear();
                acc.settled = false;
              }
              // v35.2（P2）：同一帧里可能有多条助手回复（群聊多个 agent 同帧返回）。BTreeMap 迭代按
              // 消息 ID 字典序，会打乱真实回复顺序——统一下发前按 created_at_ms 稳定排序（同时间保留扫描顺序）。
              out_batch.sort_by_key(|m| m.created_at_ms);
              if !out_batch.is_empty() {
                let names: Vec<String> = out_batch
                  .iter()
                  .filter_map(|m| m.sender_name.clone())
                  .collect();
                crate::observability::log_event(
                  "INFO",
                  "cue",
                  &format!(
                    "Cue 实时推送：session={session_uid} 新消息 {} 条（发送者：{}）",
                    out_batch.len(),
                    if names.is_empty() {
                      "未识别（回退账号名）".to_string()
                    } else {
                      names.join("、")
                    }
                  ),
                );
                if event_tx.send((thread_url.clone(), latest_id, out_batch)).is_err() {
                  let _ = ws.close(None).await;
                  return CueListenerOutcome::Stopped;
                }
              }
            }
          }
          Ok(Some(Ok(Message::Ping(p)))) => {
            last_activity = Instant::now();
            let _ = ws.send(Message::Pong(p)).await;
          }
          Ok(Some(Ok(Message::Pong(_)))) => {
            last_activity = Instant::now();
          }
          Ok(Some(Ok(Message::Close(_)))) | Ok(None) => {
            return CueListenerOutcome::Disconnected("Cue WS 已关闭".to_string());
          }
          Ok(Some(Ok(_))) => {}
          Ok(Some(Err(e))) => {
            return CueListenerOutcome::Disconnected(format!("Cue WS 读取出错: {e}"));
          }
          Err(_) => {
            if last_activity.elapsed() >= Duration::from_secs(90) {
              let _ = ws.close(None).await;
              return CueListenerOutcome::Disconnected("Cue WS 心跳超时".to_string());
            }
          }
        }
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn extracts_session_id_cookie_and_uid_from_url() {
    assert_eq!(
      extract_cue_token("foo=1; cue_session_id=tok_cue%3D1; bar=2").as_deref(),
      Some("tok_cue=1")
    );
    assert_eq!(
      extract_cue_token("foo=1; session_id=tok_abc123; bar=2").as_deref(),
      Some("tok_abc123")
    );
    assert_eq!(
      extract_cue_callback_token(
        "cue://oauth/desktop-callback?token=tok_xyz&nonce=n123",
        Some("n123")
      )
      .unwrap(),
      "tok_xyz"
    );
    assert!(
      extract_cue_callback_token("cue://oauth/desktop-callback?token=tok_xyz&nonce=wrong", Some("n123")).is_err()
    );
    assert_eq!(
      extract_cue_token_from_input("eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.abc.def").as_deref(),
      Some("eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.abc.def")
    );
    assert_eq!(
      extract_session_uid_from_url("https://cue.im/chat/sess_987").as_deref(),
      Some("sess_987")
    );
    assert_eq!(
      extract_session_uid_from_url("sess_987").as_deref(),
      Some("sess_987")
    );
  }

  #[test]
  fn parses_socketio_message_and_accumulates_deltas() {
    let delta_pkt = r#"42["message",{"type":"event","sessionId":"s1","event":{"type":"chatDelta","id":"d1","targetEventId":"m1","sender":"assistant","delta":{"content":"Hello"}}}]"#;
    let (_, val1) = parse_socketio_event_payload(delta_pkt).unwrap();
    let delta_pkt2 = r#"42["message",{"type":"event","sessionId":"s1","event":{"type":"chatDelta","id":"d2","targetEventId":"m1","sender":"assistant","delta":{"content":" Cue"}}}]"#;
    let (_, val2) = parse_socketio_event_payload(delta_pkt2).unwrap();
    let done_pkt = r#"42["message",{"type":"event","sessionId":"s1","event":{"type":"statusUpdate","agentStatus":"stopped"}}]"#;
    let (_, val3) = parse_socketio_event_payload(done_pkt).unwrap();

    let mut acc = CueStreamAccumulator::default();
    assert!(acc.push_frame(&val1, "s1"));
    assert!(!acc.push_frame(&val1, "s1"));
    assert!(acc.push_frame(&val2, "s1"));
    assert_eq!(acc.combined_text(), "Hello Cue");
    assert!(acc.push_frame(&val3, "s1"));
    assert!(acc.settled);
  }

  #[test]
  fn ignores_waiting_snapshot_and_stale_status_updates() {
    let mut acc = CueStreamAccumulator {
      expected_user_msg_id: Some("u1".to_string()),
      ..CueStreamAccumulator::default()
    };
    let ack = serde_json::json!({
      "type": "event",
      "sessionId": "s1",
      "event": { "type": "chat", "id": "u1", "sender": "user", "timestamp": 2000, "content": "hi" }
    });
    assert!(!acc.push_frame(&ack, "s1"));
    assert!(acc.user_msg_acked);
    assert_eq!(acc.user_msg_ack_ts, Some(2000));

    let stale_stop = serde_json::json!({
      "type": "event",
      "sessionId": "s1",
      "event": { "type": "statusUpdate", "id": "st0", "agentStatus": "stopped", "timestamp": 1500 }
    });
    assert!(!acc.push_frame(&stale_stop, "s1"));
    assert!(!acc.settled);

    let snapshot_stop = serde_json::json!({
      "type": "event",
      "sessionId": "s1",
      "event": { "type": "statusUpdate", "id": "st1", "agentStatus": "stopped", "fromSnapshot": true, "timestamp": 2100 }
    });
    assert!(!acc.push_frame(&snapshot_stop, "s1"));
    assert!(!acc.settled);

    let waiting = serde_json::json!({
      "type": "event",
      "sessionId": "s1",
      "event": { "type": "statusUpdate", "id": "st2", "agentStatus": "waiting", "timestamp": 2200 }
    });
    assert!(!acc.push_frame(&waiting, "s1"));
    assert!(!acc.settled);

    let notify = serde_json::json!({
      "type": "event",
      "sessionId": "s1",
      "event": {
        "type": "eventsNotifyEventsAfter",
        "events": [
          { "type": "chat", "id": "a1", "sender": "assistant", "timestamp": 2300, "content": "详细结果已送达" }
        ]
      }
    });
    assert!(acc.push_frame(&notify, "s1"));
    assert_eq!(acc.combined_text(), "详细结果已送达");

    let real_stop = serde_json::json!({
      "type": "event",
      "sessionId": "s1",
      "event": { "type": "statusUpdate", "id": "st3", "agentStatus": "stopped", "timestamp": 2400 }
    });
    assert!(acc.push_frame(&real_stop, "s1"));
    assert!(acc.settled);
    assert_eq!(acc.last_event_id.as_deref(), Some("st3"));
  }

  #[test]
  fn parses_session_view_events_and_turns_deduped_sorted() {
    let payload = serde_json::json!({
      "status": "ready",
      "events": [
        { "id": "m2", "type": "chat", "sender": "assistant", "timestamp": 200, "content": "还没完全整理完。" },
        { "id": "m2", "type": "chat", "sender": "assistant", "timestamp": 200, "content": "还没完全整理完。" },
        { "id": "m_hid", "type": "chat", "sender": "assistant", "timestamp": 250, "noRender": true, "content": "internal" },
        { "id": "m1", "type": "chat", "sender": "user", "timestamp": 100, "content": "看完了吗" }
      ],
      "turns": [
        {
          "events": [
            { "id": "m3", "type": "chat", "sender": "assistant", "timestamp": 300, "content": "整理完毕的详细结果" }
          ]
        }
      ]
    });
    let (msgs, latest) = parse_session_view_messages(&payload);
    assert_eq!(msgs.len(), 3);
    assert_eq!(msgs[0].id, "m1");
    assert_eq!(msgs[1].id, "m2");
    assert_eq!(msgs[2].id, "m3");
    assert_eq!(latest.as_deref(), Some("m3"));
  }

  #[test]
  fn parses_list_agents_v2_profiles() {
    let payload = serde_json::json!({
      "agents": [
        {
          "uid": "ag-research",
          "sessionUid": "sess-research",
          "name": "调研助手",
          "description": "负责深挖资料",
          "isManus": false
        },
        {
          "uid": "ag-manus",
          "sessionUid": "sess-manus",
          "name": "Manus 主角",
          "isManus": true
        },
        {
          "uid": "ag-empty",
          "sessionUid": "   ",
          "name": "无效"
        }
      ]
    });
    let list = parse_cue_agents_list(&payload);
    assert_eq!(list.len(), 2);
    assert!(list[0].is_manus);
    assert_eq!(list[0].agent_uid, "ag-manus");
    assert_eq!(list[1].agent_uid, "ag-research");
    assert_eq!(list[1].description.as_deref(), Some("负责深挖资料"));
  }

  #[test]
  fn parses_list_agents_v2_channels_alongside_agents() {
    let payload = serde_json::json!({
      "agents": [
        {
          "uid": "ag-manus",
          "sessionUid": "sess-manus",
          "name": "Manus",
          "isManus": true
        }
      ],
      "channels": [
        {
          "channelUid": "ch-1",
          "sessionUid": "sess-ch-1",
          "name": "项目群聊",
          "description": "市场与销售协作"
        },
        {
          "uid": "ch-2",
          "title": "销售群"
        },
        {
          "channelUid": "   ",
          "name": "无效群聊"
        }
      ]
    });
    let list = parse_cue_agents_list(&payload);
    assert_eq!(list.len(), 3);
    assert!(list[0].is_manus && !list[0].is_channel);
    assert!(list[1].is_channel);
    assert_eq!(list[1].agent_uid, "ch-1");
    assert_eq!(list[1].session_uid, "sess-ch-1");
    assert_eq!(list[1].name, "项目群聊");
    assert_eq!(list[2].agent_uid, "ch-2");
    assert_eq!(list[2].session_uid, "ch-2");
    assert_eq!(list[2].name, "销售群");
  }

  #[test]
  fn ignores_replayed_history_before_user_msg_ack() {
    let mut acc = CueStreamAccumulator {
      expected_user_msg_id: Some("u_new".to_string()),
      send_started_ms: 50_000,
      ..CueStreamAccumulator::default()
    };

    // Snapshot / history replay pushed right after join_session("new_session") before user_msg ack
    let replay = serde_json::json!({
      "type": "event",
      "sessionId": "s1",
      "event": {
        "type": "eventsNotifyEventsAfter",
        "events": [
          { "type": "chat", "id": "old_a1", "sender": "assistant", "timestamp": 10_000, "content": "历史回复 A" },
          { "type": "chat", "id": "old_a2", "sender": "assistant", "timestamp": 20_000, "content": "历史回复 B" },
          { "type": "statusUpdate", "id": "old_st", "agentStatus": "stopped", "timestamp": 20_001 }
        ]
      }
    });
    assert!(!acc.push_frame(&replay, "s1"));
    assert_eq!(acc.combined_text(), "");
    assert!(!acc.settled);
    assert!(acc.last_event_id.is_none());

    // Actual ack of newly sent user message
    let ack = serde_json::json!({
      "type": "event",
      "sessionId": "s1",
      "event": { "type": "chat", "id": "u_new", "sender": "user", "timestamp": 50_100, "content": "你好" }
    });
    assert!(!acc.push_frame(&ack, "s1"));
    assert!(acc.user_msg_acked);

    // Current turn reply after ack
    let delta = serde_json::json!({
      "type": "event",
      "sessionId": "s1",
      "event": {
        "type": "chatDelta",
        "id": "d_new",
        "targetEventId": "a_new",
        "sender": "assistant",
        "timestamp": 50_200,
        "delta": { "content": "新角色当前回复" }
      }
    });
    assert!(acc.push_frame(&delta, "s1"));
    assert_eq!(acc.combined_text(), "新角色当前回复");
  }

  #[test]
  fn cue_cookie_origin_and_attachment_kind_classification() {
    assert!(cue_should_send_cookie("https://api.manus.im/files/img.png"));
    assert!(cue_should_send_cookie("https://cue.im/assets/a.png"));
    assert!(cue_should_send_cookie("https://files.cue.ai/a.png"));
    assert!(!cue_should_send_cookie("https://s3.amazonaws.com/bucket/a.png?X-Amz-Signature=123"));

    assert_eq!(
      classify_cue_attachment_kind("https://cdn.example.com/signed-blob-no-ext", None, None),
      "image"
    );
    assert_eq!(
      classify_cue_attachment_kind("https://cdn.example.com/report.pdf", Some("application/pdf"), Some("report.pdf")),
      "document"
    );
    assert_eq!(
      classify_cue_attachment_kind("https://cdn.example.com/clip.mp4", Some("video/mp4"), Some("clip.mp4")),
      "video"
    );
  }

  #[test]
  fn extracts_cue_token_from_login_success_url_and_intent_uri() {
    assert_eq!(
      extract_cue_token_from_input("https://cue.im/login-success?desktopAgents=1&token=tok_1234567890abcdef"),
      Some("tok_1234567890abcdef".to_string())
    );
    assert_eq!(
      extract_cue_token_from_input("https://cue.im/login-success#cue_session_id=sess_987654321"),
      Some("sess_987654321".to_string())
    );
    assert_eq!(
      extract_cue_token_from_input("https://cue.im/login-success?desktopAgents=1&agentsScheme=cue"),
      None
    );
    assert_eq!(
      extract_cue_token_from_input("intent://login?token=tok_intent_ok&nonce=n1#Intent;scheme=cue;end"),
      Some("tok_intent_ok".to_string())
    );
    assert_eq!(
      extract_cue_callback_credential(
        "cuedev://oauth/desktop-callback?token=tok_abc&nonce=n1",
        Some("n1")
      ),
      Ok(CueCallbackCredential::SessionToken("tok_abc".to_string()))
    );
    assert_eq!(
      extract_cue_callback_credential(
        "cuedev://oauth/desktop-callback?login_code=code_123",
        Some("n1")
      ),
      Ok(CueCallbackCredential::LoginCode("code_123".to_string()))
    );
    assert!(
      extract_cue_callback_credential(
        "cuedev://oauth/desktop-callback?login_code=code_123&nonce=wrong",
        Some("n1")
      )
      .is_err()
    );
    assert_eq!(
      extract_cue_callback_credential(
        "cue://oauth/desktop-callback#cue_session_id=frag_tok",
        None
      ),
      Ok(CueCallbackCredential::SessionToken("frag_tok".to_string()))
    );
  }

  #[test]
  fn formats_ws_handshake_409_error_with_body() {
    let resp = tokio_tungstenite::tungstenite::http::Response::builder()
      .status(409)
      .body(Some(b"session conflict".to_vec()))
      .unwrap();
    let err = tokio_tungstenite::tungstenite::Error::Http(resp);
    let (status, msg) = format_ws_handshake_error(&err);
    assert_eq!(status, Some(409));
    assert!(msg.contains("409 Conflict"));
    assert!(msg.contains("session conflict"));
  }
}
