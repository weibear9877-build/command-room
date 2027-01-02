use crate::protocol_client::{
  build_protocol_http_client, fetch_media_as_data_url, DirectUploadAttachment, ProtocolOutcome,
  ProtocolReply, SubmissionCheckpoint,
};
use crate::storage::{DirectApprovalOption, DirectApprovalRequest, GroupMediaAttachment, QuotaDetail};
use base64::Engine as _;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

const HARK_API_BASE: &str = "https://app.hark.com/api";

#[derive(Debug, Clone)]
pub struct HarkAccountStatus {
  pub email: Option<String>,
  pub name: Option<String>,
  pub quota_text: Option<String>,
  pub quota_percent: Option<u8>,
  pub quota_detail: Option<QuotaDetail>,
}

#[derive(Debug, Clone, Default)]
struct HarkMsgState {
  id: String,
  role: String,
  content: String,
  is_streaming: bool,
  job_status: String,
  error: Option<String>,
  artifacts: Vec<Value>,
  attachments: Vec<Value>,
  pending_approval: Option<DirectApprovalRequest>,
  first_seen_order: u64,
  /// V1.1.4：从 Hark 消息帧解析出的真实创建时间（毫秒，0 = 未知）。
  created_at_ms: u64,
  /// V1.1.13：panel_add / panel_update / tool_use_add / tool_use_update 等非审批卡片
  /// （折叠步骤卡 / 多层黑卡 / 代码块卡）渲染出的可读文本，按卡片键去重挂载到对应助手消息。
  panel_cards: Vec<(String, String)>,
}

fn allocate_hark_seen_order(messages: &HashMap<String, HarkMsgState>, id: &str) -> u64 {
  if let Some(prev) = messages.get(id) {
    if prev.first_seen_order > 0 {
      return prev.first_seen_order;
    }
  }
  messages
    .values()
    .map(|m| m.first_seen_order)
    .max()
    .unwrap_or(0)
    .saturating_add(1)
}

/// V1.1.4：把 Hark 帧里各种时间字段（数字毫秒/秒、数字字符串、ISO8601/RFC2822/常见日期时间串）统一解析成毫秒。
fn hark_parse_time_value(v: &serde_json::Value) -> u64 {
  use serde_json::Value;
  match v {
    Value::Number(n) => {
      let f = n.as_f64().unwrap_or(0.0);
      if !f.is_finite() || f <= 0.0 {
        0
      } else if f > 1.0e14 {
        (f / 1000.0) as u64
      } else if f > 1.0e11 {
        f as u64
      } else if f > 1.0e8 {
        (f * 1000.0) as u64
      } else {
        0
      }
    }
    Value::String(s) => {
      let t = s.trim();
      if t.is_empty() {
        return 0;
      }
      if let Ok(f) = t.parse::<f64>() {
        if let Some(n) = serde_json::Number::from_f64(f) {
          return hark_parse_time_value(&Value::Number(n));
        }
      }
      if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(t) {
        return dt.timestamp_millis().max(0) as u64;
      }
      if let Ok(dt) = chrono::DateTime::parse_from_rfc2822(t) {
        return dt.timestamp_millis().max(0) as u64;
      }
      for fmt in ["%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%dT%H:%M:%S"] {
        if let Ok(ndt) = chrono::NaiveDateTime::parse_from_str(t, fmt) {
          return ndt.and_utc().timestamp_millis().max(0) as u64;
        }
      }
      0
    }
    _ => 0,
  }
}

/// V1.1.4：从 Hark 消息对象里尽力读取真实创建时间（毫秒）。兼容 camelCase / snake_case / timestamp / ts 等字段，
/// 也会在 message / payload / data / entry 子对象里再找一层；找不到返回 0（调用方必须把 0 当作「未知」而不是当前时间）。
fn hark_msg_created_at_ms(m: &serde_json::Value) -> u64 {
  for key in [
    "createdAtMs",
    "created_at_ms",
    "createdAt",
    "created_at",
    "created",
    "timestampMs",
    "timestamp_ms",
    "timestamp",
    "ts",
    "time",
    "sentAt",
    "sent_at",
    "updatedAtMs",
  ] {
    if let Some(v) = m.get(key) {
      let t = hark_parse_time_value(v);
      if t > 0 {
        return t;
      }
    }
  }
  for nest in ["message", "payload", "data", "entry", "value"] {
    if let Some(sub) = m.get(nest) {
      if sub.is_object() {
        let t = hark_msg_created_at_ms(sub);
        if t > 0 {
          return t;
        }
      }
    }
  }
  0
}

// v34（修改协议聊天机器人特征）：原硬编码 `Chrome/148.0.0.0` 的 `HARK_BROWSER_UA` 已删除，
// User-Agent 与 `sec-ch-ua*` 改为动态取本机指纹内核真实版本的 Windows Chrome 头。

fn hark_headers(cookie_header: &str) -> reqwest::header::HeaderMap {
  let mut h = reqwest::header::HeaderMap::new();
  if let Ok(v) = reqwest::header::HeaderValue::from_str(cookie_header) {
    h.insert(reqwest::header::COOKIE, v);
  }
  h.insert(
    reqwest::header::ORIGIN,
    reqwest::header::HeaderValue::from_static("https://app.hark.com"),
  );
  h.insert(
    reqwest::header::REFERER,
    reqwest::header::HeaderValue::from_static("https://app.hark.com/"),
  );
  h.insert(
    reqwest::header::ACCEPT,
    reqwest::header::HeaderValue::from_static("application/json"),
  );
  // v34：请求头与「本机正在使用的指纹内核」真实版本保持一致（动态 Windows Chrome UA + sec-ch-ua*），
  // 不再写死 148；保留原有 Origin/Referer/Accept/sec-fetch-* 与单条消息防重 ID 安全边界。
  crate::fp_browser::insert_protocol_chrome_headers(&mut h);
  h.insert(
    reqwest::header::ACCEPT_LANGUAGE,
    // v34：海外英语版（原 zh-CN,zh;q=0.9,en;q=0.8）
    reqwest::header::HeaderValue::from_static(crate::protocol_identity::OVERSEAS_ACCEPT_LANGUAGE),
  );
  h.insert(
    reqwest::header::HeaderName::from_static("sec-fetch-site"),
    reqwest::header::HeaderValue::from_static("same-origin"),
  );
  h.insert(
    reqwest::header::HeaderName::from_static("sec-fetch-mode"),
    reqwest::header::HeaderValue::from_static("cors"),
  );
  h.insert(
    reqwest::header::HeaderName::from_static("sec-fetch-dest"),
    reqwest::header::HeaderValue::from_static("empty"),
  );
  h
}

fn hark_full_url(url: &str, query: &[(&str, &str)]) -> String {
  if query.is_empty() {
    return url.to_string();
  }
  match url::Url::parse(url) {
    Ok(mut u) => {
      {
        let mut qp = u.query_pairs_mut();
        for (k, v) in query {
          qp.append_pair(k, v);
        }
      }
      u.to_string()
    }
    Err(_) => url.to_string(),
  }
}

/// v23：Hark 接口的 HTTP 响应（统一 reqwest 与隐藏 148 内核页面代发两种通道）。
async fn hark_get_text(
  client: &reqwest::Client,
  cookie_header: &str,
  url: &str,
  query: &[(&str, &str)],
) -> Result<(u16, reqwest::header::HeaderMap, String), String> {
  let resp = client
    .get(url)
    .query(query)
    .headers(hark_headers(cookie_header))
    .send()
    .await
    .map_err(|e| crate::protocol_client::format_reqwest_error(&e))?;
  let status = resp.status().as_u16();
  let headers = resp.headers().clone();
  let text = resp.text().await.unwrap_or_default();
  if status == 401 || status == 403 {
    // Cloudflare 403 / 401 误判时，改用该账号隐藏 148 内核页面同源代发（真实 TLS + 页面 Cookie）。
    let full_url = hark_full_url(url, query);
    if let Ok(fb) = crate::protocol_client::browser_fetch_fallback(
      cookie_header,
      "GET",
      &full_url,
      &hark_headers(cookie_header),
      None,
    )
    .await
    {
      let body_text = fb.text_lossy();
      return Ok((fb.status, fb.headers, body_text));
    }
  }
  Ok((status, headers, text))
}

fn hark_403_message(headers: &reqwest::header::HeaderMap, body: &str) -> String {
  if crate::protocol_client::looks_like_cloudflare_block(403, headers, body.as_bytes()) {
    "Hark 接口被 Cloudflare 拦截（HTTP 403），非登录过期；已尝试 148 内核代发仍失败".to_string()
  } else {
    "Hark 接口返回 HTTP 403（站点风控拦截），非登录过期".to_string()
  }
}

pub async fn check_session(
  proxy_url: Option<&url::Url>,
  cookie_header: &str,
) -> ProtocolOutcome<bool> {
  if cookie_header.trim().is_empty() {
    return ProtocolOutcome::NeedsAuth("缺少 Hark 登录 Cookie".to_string());
  }
  let Ok(client) = build_protocol_http_client(proxy_url, 15) else {
    return ProtocolOutcome::FallbackWebView("初始化协议客户端失败".to_string());
  };
  let (status, headers, text) = match hark_get_text(
    &client,
    cookie_header,
    &format!("{HARK_API_BASE}/auth/get-session"),
    &[],
  )
  .await
  {
    Ok(v) => v,
    Err(e) => return ProtocolOutcome::FallbackWebView(format!("Hark 会话检查请求失败: {e}")),
  };
  if status == 401 {
    return ProtocolOutcome::NeedsAuth("Hark 登录已过期".to_string());
  }
  if status == 403 {
    return ProtocolOutcome::FallbackWebView(hark_403_message(&headers, &text));
  }
  let trimmed = text.trim();
  if trimmed == "null" || trimmed.is_empty() {
    return ProtocolOutcome::NeedsAuth("Hark 未登录".to_string());
  }
  if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
    if v.get("user").is_some() || v.get("session").is_some() {
      return ProtocolOutcome::Ok(true);
    }
  }
  ProtocolOutcome::NeedsAuth("Hark 会话无效".to_string())
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
  let y = y - if m <= 2 { 1 } else { 0 };
  let era = if y >= 0 { y } else { y - 399 } / 400;
  let yoe = y - era * 400;
  let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
  let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
  era * 146097 + doe - 719468
}

fn parse_iso8601_utc_secs(raw: &str) -> Option<i64> {
  let s = raw.trim();
  if s.len() < 16 {
    return None;
  }
  let y: i64 = s.get(0..4)?.parse().ok()?;
  let m: i64 = s.get(5..7)?.parse().ok()?;
  let d: i64 = s.get(8..10)?.parse().ok()?;
  let hh: i64 = s.get(11..13)?.parse().ok()?;
  let mm: i64 = s.get(14..16)?.parse().ok()?;
  let ss: i64 = s
    .get(17..19)
    .and_then(|v| if v.bytes().all(|b| b.is_ascii_digit()) { v.parse().ok() } else { None })
    .unwrap_or(0);
  if !(1..=12).contains(&m) || !(1..=31).contains(&d) || hh > 23 || mm > 59 || ss > 59 {
    return None;
  }
  let mut secs = days_from_civil(y, m, d) * 86400 + hh * 3600 + mm * 60 + ss;
  let tz_part = s.get(19..).unwrap_or("");
  if let Some(sign_pos) = tz_part.find(['+', '-']) {
    let tz = &tz_part[sign_pos..];
    let sign: i64 = if tz.starts_with('+') { 1 } else { -1 };
    let digits: String = tz[1..].chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() >= 4 {
      let th: i64 = digits[0..2].parse().ok()?;
      let tm: i64 = digits[2..4].parse().ok()?;
      secs -= sign * (th * 3600 + tm * 60);
    }
  }
  Some(secs)
}

fn format_hark_reset_iso(iso: Option<&str>) -> Option<String> {
  let raw = iso.map(str::trim).filter(|s| !s.is_empty())?;
  let target_secs = parse_iso8601_utc_secs(raw)?;
  let now_secs = SystemTime::now()
    .duration_since(UNIX_EPOCH)
    .map(|d| d.as_secs() as i64)
    .unwrap_or(0);
  let diff = target_secs - now_secs;
  if diff <= 60 {
    return Some("即将重置".to_string());
  }
  let mins = (diff + 59) / 60;
  if mins < 60 {
    return Some(format!("约 {mins} 分钟后重置"));
  }
  let hours = mins / 60;
  if hours < 24 {
    let rem_m = mins % 60;
    return if rem_m == 0 {
      Some(format!("约 {hours} 小时后重置"))
    } else {
      Some(format!("约 {hours}小时{rem_m}分 后重置"))
    };
  }
  let days = (hours + 11) / 24;
  Some(format!("约 {days} 天后重置"))
}

fn json_f64(v: &Value, keys: &[&str]) -> Option<f64> {
  for k in keys {
    if let Some(n) = v.get(*k).and_then(|x| x.as_f64()) {
      return Some(n);
    }
  }
  None
}

fn parse_hark_billing_summary(node: &Value) -> Option<(Option<String>, Option<u8>, QuotaDetail)> {
  let meters = node
    .get("meters")
    .and_then(|m| m.get("harkTokens").or(Some(m)))
    .or_else(|| node.get("harkTokens"))
    .or_else(|| {
      if node.get("dailyLimit").is_some() || node.get("poolLimit").is_some() {
        Some(node)
      } else {
        None
      }
    });

  if let Some(m) = meters {
    let daily_limit = m.get("dailyLimit").and_then(|v| v.as_f64()).filter(|v| *v > 0.0);
    let daily_used = m.get("dailyUsed").and_then(|v| v.as_f64());
    let pool_limit = m.get("poolLimit").and_then(|v| v.as_f64()).filter(|v| *v > 0.0);
    let pool_used = m.get("poolUsed").and_then(|v| v.as_f64());
    if daily_limit.and(daily_used).is_some() || pool_limit.and(pool_used).is_some() {
      let raw_plan = node
        .get("plan")
        .and_then(|p| p.get("name"))
        .or_else(|| node.get("planName"))
        .or_else(|| node.get("plan"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");
      let short_plan = if raw_plan.len() >= 5 && raw_plan[..5].eq_ignore_ascii_case("hark ") {
        raw_plan[5..].trim()
      } else {
        raw_plan
      };
      let daily_pct = daily_limit.zip(daily_used).map(|(lim, used)| {
        ((used / lim) * 100.0).round().clamp(0.0, 100.0) as u8
      });
      let monthly_pct = pool_limit.zip(pool_used).map(|(lim, used)| {
        ((used / lim) * 100.0).round().clamp(0.0, 100.0) as u8
      });
      if let Some(dp) = daily_pct {
        let plan_label = if short_plan.is_empty() {
          "每日上限".to_string()
        } else {
          format!("{short_plan} · 每日")
        };
        let plan_value = format!("已使用 {dp}%");
        let rem = 100u8.saturating_sub(dp);
        let detail = QuotaDetail {
          plan_label,
          plan_value: plan_value.clone(),
          plan_subtext: format_hark_reset_iso(m.get("dailyResetsAt").and_then(|v| v.as_str())),
          plan_used_percent: Some(dp),
          extra_label: monthly_pct.map(|_| "每月上限".to_string()),
          extra_value: monthly_pct.map(|mp| format!("已使用 {mp}%")),
          extra_subtext: monthly_pct
            .and_then(|_| format_hark_reset_iso(m.get("poolResetsAt").and_then(|v| v.as_str()))),
          extra_used_percent: monthly_pct,
        };
        return Some((Some(plan_value), Some(rem), detail));
      }
      if let Some(mp) = monthly_pct {
        let plan_label = if short_plan.is_empty() {
          "每月上限".to_string()
        } else {
          format!("{short_plan} · 每月")
        };
        let plan_value = format!("已使用 {mp}%");
        let rem = 100u8.saturating_sub(mp);
        let detail = QuotaDetail {
          plan_label,
          plan_value: plan_value.clone(),
          plan_subtext: format_hark_reset_iso(m.get("poolResetsAt").and_then(|v| v.as_str())),
          plan_used_percent: Some(mp),
          extra_label: None,
          extra_value: None,
          extra_subtext: None,
          extra_used_percent: None,
        };
        return Some((Some(plan_value), Some(rem), detail));
      }
    }
  }

  let u = node
    .get("usage")
    .or_else(|| node.get("billing"))
    .or_else(|| node.get("credits"))
    .or_else(|| node.get("subscription"))
    .unwrap_or(node);
  let rem = json_f64(
    u,
    &[
      "remaining",
      "remaining_credits",
      "remainingCredits",
      "credits_remaining",
      "creditsRemaining",
      "balance",
      "creditBalance",
      "left",
    ],
  );
  let tot = json_f64(
    u,
    &["total", "limit", "total_credits", "totalCredits", "max", "allowance"],
  );
  let used = json_f64(u, &["used", "used_credits", "usedCredits", "consumed"]);
  if rem.is_some() || used.is_some() {
    let plan_name = u
      .get("plan_name")
      .or_else(|| u.get("planName"))
      .or_else(|| u.get("plan"))
      .or_else(|| node.get("plan_name"))
      .or_else(|| node.get("planName"))
      .or_else(|| node.get("plan"))
      .or_else(|| node.get("tier"))
      .or_else(|| u.get("name"))
      .and_then(|v| v.as_str())
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .unwrap_or("Hark 额度");
    let mut used_pct = None;
    let mut rem_pct = None;
    let mut plan_val = String::new();
    if let Some(t) = tot.filter(|t| *t > 0.0) {
      let actual_used = used.unwrap_or_else(|| (t - rem.unwrap_or(0.0)).max(0.0));
      let up = ((actual_used / t) * 100.0).round().clamp(0.0, 100.0) as u8;
      used_pct = Some(up);
      rem_pct = Some(100u8.saturating_sub(up));
      plan_val = format!("已使用 {up}%");
    } else if let Some(r) = rem {
      plan_val = format!("剩余 {}", r.round() as i64);
    }
    let detail = QuotaDetail {
      plan_label: plan_name.to_string(),
      plan_value: if plan_val.is_empty() {
        plan_name.to_string()
      } else {
        plan_val.clone()
      },
      plan_subtext: format_hark_reset_iso(
        u.get("resets_at")
          .or_else(|| u.get("resetsAt"))
          .and_then(|v| v.as_str()),
      ),
      plan_used_percent: used_pct,
      extra_label: None,
      extra_value: None,
      extra_subtext: None,
      extra_used_percent: None,
    };
    return Some((Some(detail.plan_value.clone()), rem_pct, detail));
  }
  None
}

pub async fn fetch_account_status(
  proxy_url: Option<&url::Url>,
  cookie_header: &str,
) -> ProtocolOutcome<HarkAccountStatus> {
  if cookie_header.trim().is_empty() {
    return ProtocolOutcome::NeedsAuth("缺少 Hark 登录 Cookie".to_string());
  }
  let Ok(client) = build_protocol_http_client(proxy_url, 15) else {
    return ProtocolOutcome::FallbackWebView("初始化协议客户端失败".to_string());
  };
  let (sess_status, sess_headers, sess_text) = match hark_get_text(
    &client,
    cookie_header,
    &format!("{HARK_API_BASE}/auth/get-session"),
    &[],
  )
  .await
  {
    Ok(v) => v,
    Err(e) => return ProtocolOutcome::FallbackWebView(format!("请求 Hark 会话失败: {e}")),
  };
  if sess_status == 401 {
    return ProtocolOutcome::NeedsAuth("Hark 登录已过期".to_string());
  }
  if sess_status == 403 {
    return ProtocolOutcome::FallbackWebView(hark_403_message(&sess_headers, &sess_text));
  }
  let trimmed = sess_text.trim();
  if trimmed == "null" || trimmed.is_empty() {
    return ProtocolOutcome::NeedsAuth("Hark 未登录".to_string());
  }
  let Ok(sess_val) = serde_json::from_str::<Value>(trimmed) else {
    return ProtocolOutcome::NeedsAuth("Hark 会话无效".to_string());
  };
  if sess_val.get("user").is_none() && sess_val.get("session").is_none() {
    return ProtocolOutcome::NeedsAuth("Hark 会话无效".to_string());
  }
  let mut email = sess_val
    .get("user")
    .and_then(|u| u.get("email"))
    .and_then(|v| v.as_str())
    .map(|s| s.trim().to_ascii_lowercase())
    .filter(|s| s.contains('@'));
  let mut name = sess_val
    .get("user")
    .and_then(|u| u.get("name"))
    .and_then(|v| v.as_str())
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(ToString::to_string);

  // v34：会话校验 → 额度 → 资料 各步之间插 100–400ms 随机抖动
  crate::protocol_client::step_jitter().await;
  let (mut quota_text, mut quota_percent, mut quota_detail) = (None, None, None);
  if let Ok((code, _b_headers, b_text)) = hark_get_text(
    &client,
    cookie_header,
    &format!("{HARK_API_BASE}/billing/summary"),
    &[],
  )
  .await
  {
    if code == 401 || code == 403 {
      // v24：get-session 已确认会话有效；/billing/summary 的 401/403 只代表额度接口受限或受风控，
      // 不能因此把刚登录的账号降级成 FallbackWebView（那样会永远不亮绿点）。跳过额度，保留已登录状态。
      crate::observability::log_event(
        "WARN",
        "protocol",
        &format!("Hark billing/summary 返回 {code}，跳过额度但保持会话已登录"),
      );
    } else if (200..300).contains(&code) {
      if let Ok(bill_val) = serde_json::from_str::<Value>(&b_text) {
        if let Some((qt, qp, qd)) = parse_hark_billing_summary(&bill_val) {
          quota_text = qt;
          quota_percent = qp;
          quota_detail = Some(qd);
        }
      }
    }
  }

  if email.is_none() {
    crate::protocol_client::step_jitter().await;
    if let Ok((code, _p_headers, p_text)) = hark_get_text(
      &client,
      cookie_header,
      &format!("{HARK_API_BASE}/profile"),
      &[],
    )
    .await
    {
      if (200..300).contains(&code) {
        if let Ok(prof_val) = serde_json::from_str::<Value>(&p_text) {
          email = prof_val
            .get("email")
            .and_then(|v| v.as_str())
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| s.contains('@'));
          if name.is_none() {
            name = prof_val
              .get("name")
              .and_then(|v| v.as_str())
              .map(str::trim)
              .filter(|s| !s.is_empty())
              .map(ToString::to_string);
          }
        }
      }
    }
  }

  ProtocolOutcome::Ok(HarkAccountStatus {
    email,
    name,
    quota_text,
    quota_percent,
    quota_detail,
  })
}

fn extract_hark_pending_approval_inner(
  val: &Value,
  cid: &str,
  ignored_request_ids: &HashSet<String>,
  parent_dispatch_id: Option<&str>,
  depth: u8,
) -> Option<DirectApprovalRequest> {
  if depth > 8 {
    return None;
  }
  match val {
    Value::Object(map) => {
      let own_dispatch = map
        .get("dispatchId")
        .or_else(|| map.get("dispatch_id"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(parent_dispatch_id);

      let obj_status = map
        .get("status")
        .and_then(|v| v.as_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
      let terminal = matches!(
        obj_status.as_str(),
        "completed" | "cancelled" | "failed" | "resolved" | "approved" | "denied"
      );

      if !terminal
        && map
          .get("userInputResolution")
          .is_none_or(|v| v.is_null())
      {
        if let Some(req_obj) = map.get("userInputRequest").and_then(|v| v.as_object()) {
          let request_id = req_obj
            .get("requestId")
            .or_else(|| req_obj.get("id"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or("")
            .to_string();
          if !request_id.is_empty() && !ignored_request_ids.contains(&request_id) {
            let dispatch_id = own_dispatch
              .or_else(|| {
                req_obj
                  .get("dispatchId")
                  .and_then(|v| v.as_str())
                  .map(str::trim)
                  .filter(|s| !s.is_empty())
              })
              .map(ToString::to_string);
            let display_hint = req_obj
              .get("displayHint")
              .and_then(|v| v.as_str())
              .map(str::trim)
              .filter(|s| !s.is_empty())
              .map(ToString::to_string);
            let summary = req_obj
              .get("prompt")
              .or_else(|| req_obj.get("title"))
              .or_else(|| req_obj.get("description"))
              .and_then(|v| v.as_str())
              .map(str::trim)
              .filter(|s| !s.is_empty())
              .unwrap_or("Hark 请求授权确认")
              .to_string();

            let mut options = Vec::new();
            if let Some(choices) = req_obj.get("choices").and_then(|v| v.as_array()) {
              for ch in choices {
                if let Some(s) = ch.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                  let low = s.to_ascii_lowercase();
                  let destructive = low.contains("deny")
                    || low.contains("reject")
                    || low.contains("decline")
                    || low.contains("block")
                    || low.contains("cancel")
                    || low.contains("never")
                    || s.contains("拒绝")
                    || s.contains("不允许")
                    || s.contains("不批准")
                    || s.contains("禁止")
                    || s.contains("取消");
                  options.push(DirectApprovalOption {
                    label: s.to_string(),
                    decision: s.to_string(),
                    destructive,
                  });
                }
              }
            } else if let Some(cand_arr) = req_obj
              .get("cardFill")
              .and_then(|c| c.get("candidates"))
              .and_then(|v| v.as_array())
            {
              if let Some(first_id) = cand_arr
                .first()
                .and_then(|c| c.get("secretId"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
              {
                options.push(DirectApprovalOption {
                  label: "允许填充".to_string(),
                  decision: serde_json::json!({ "approved": true, "secretId": first_id }).to_string(),
                  destructive: false,
                });
                options.push(DirectApprovalOption {
                  label: "拒绝".to_string(),
                  decision: serde_json::json!({ "approved": false }).to_string(),
                  destructive: true,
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
                decision: "deny".to_string(),
                destructive: true,
              });
            }

            return Some(DirectApprovalRequest {
              provider: "hark".to_string(),
              approval_id: request_id,
              conversation_id: if cid.is_empty() { None } else { Some(cid.to_string()) },
              dispatch_id,
              display_hint,
              message_revision: None,
              allow_always_scope: None,
              input_mode: None,
              input_placeholder: None,
              summary,
              options,
            });
          }
        }
      }

      for v in map.values() {
        if let Some(found) =
          extract_hark_pending_approval_inner(v, cid, ignored_request_ids, own_dispatch, depth + 1)
        {
          return Some(found);
        }
      }
      None
    }
    Value::Array(arr) => {
      for item in arr {
        if let Some(found) = extract_hark_pending_approval_inner(
          item,
          cid,
          ignored_request_ids,
          parent_dispatch_id,
          depth + 1,
        ) {
          return Some(found);
        }
      }
      None
    }
    _ => None,
  }
}

fn extract_hark_pending_approval(
  val: &Value,
  cid: &str,
  ignored_request_ids: &HashSet<String>,
) -> Option<DirectApprovalRequest> {
  extract_hark_pending_approval_inner(val, cid, ignored_request_ids, None, 0)
}

fn upsert_hark_approval_state(
  messages: &mut HashMap<String, HarkMsgState>,
  req: DirectApprovalRequest,
) {
  let id = format!("hark-approval-{}", req.approval_id);
  let seen_order = allocate_hark_seen_order(messages, &id);
  messages.insert(
    id.clone(),
    HarkMsgState {
      id,
      role: "assistant".to_string(),
      content: String::new(),
      is_streaming: false,
      job_status: "requires_approval".to_string(),
      error: None,
      artifacts: Vec::new(),
      attachments: Vec::new(),
      pending_approval: Some(req),
      first_seen_order: seen_order,
      created_at_ms: 0,
      panel_cards: Vec::new(),
    },
  );
}

#[cfg(test)]
fn apply_hark_frame_val(parsed: &Value, messages: &mut HashMap<String, HarkMsgState>) {
  let empty = HashSet::new();
  apply_hark_frame_val_with_ctx(parsed, "", &empty, messages);
}

fn apply_hark_frame_val_with_ctx(
  parsed: &Value,
  cid: &str,
  ignored_request_ids: &HashSet<String>,
  messages: &mut HashMap<String, HarkMsgState>,
) {
  let kind = parsed.get("type").and_then(|v| v.as_str()).unwrap_or("");
  if kind == "snapshot" {
    let data = parsed.get("data").unwrap_or(parsed);
    if let Some(arr) = data.get("messages").and_then(|v| v.as_array()) {
      for m in arr {
        upsert_hark_msg_with_ctx(None, m, cid, ignored_request_ids, messages);
      }
    } else if let Some(obj) = data.get("messages").and_then(|v| v.as_object()) {
      for (id, m) in obj {
        upsert_hark_msg_with_ctx(Some(id.as_str()), m, cid, ignored_request_ids, messages);
      }
    }
    for extra_key in ["windows", "asks"] {
      if let Some(extra) = data.get(extra_key) {
        if let Some(req) = extract_hark_pending_approval(extra, cid, ignored_request_ids) {
          upsert_hark_approval_state(messages, req);
        }
      }
    }
  } else if kind == "patches" {
    let patches = parsed
      .get("data")
      .and_then(|v| v.as_array())
      .or_else(|| parsed.get("patches").and_then(|v| v.as_array()));
    if let Some(arr) = patches {
      for p in arr {
        let op = p.get("op").and_then(|v| v.as_str()).unwrap_or("");
        match op {
          "entry_add" | "message_add" => {
            if let Some(req) = extract_hark_pending_approval(p, cid, ignored_request_ids) {
              upsert_hark_approval_state(messages, req);
            }
            let entry_kind = p.get("entry").and_then(|v| v.as_str()).unwrap_or("message");
            if entry_kind != "message" {
              let kind_low = entry_kind.to_ascii_lowercase();
              if (kind_low.contains("approval")
                || kind_low.contains("permission")
                || kind_low.contains("confirm")
                || kind_low.contains("consent")
                || kind_low.contains("authorize"))
                && !messages
                  .values()
                  .any(|m| m.pending_approval.is_some())
              {
                let id = p
                  .get("id")
                  .or_else(|| p.get("entryId"))
                  .and_then(|v| v.as_str())
                  .unwrap_or("hark-approval-prompt")
                  .to_string();
                let seen_order = allocate_hark_seen_order(messages, &id);
                messages.insert(
                  id.clone(),
                  HarkMsgState {
                    id,
                    role: "assistant".to_string(),
                    content: String::new(),
                    is_streaming: false,
                    job_status: "requires_approval".to_string(),
                    error: Some("Hark 当前操作需要授权或交互确认，请切回「网页端」处理".to_string()),
                    artifacts: Vec::new(),
                    attachments: Vec::new(),
                    pending_approval: None,
                    first_seen_order: seen_order,
                    created_at_ms: 0,
                    panel_cards: Vec::new(),
                  },
                );
              }
              continue;
            }
            let id = p.get("id").or_else(|| p.get("messageId")).and_then(|v| v.as_str());
            if let Some(m) = p.get("value").or_else(|| p.get("message")) {
              upsert_hark_msg_with_ctx(id, m, cid, ignored_request_ids, messages);
            }
          }
          "message_update" => {
            let id = p.get("id").or_else(|| p.get("messageId")).and_then(|v| v.as_str()).unwrap_or("");
            let fields = p.get("fields").unwrap_or(p);
            let extracted_approval = extract_hark_pending_approval(fields, cid, ignored_request_ids);
            if let Some(existing) = messages.get_mut(id) {
              let updated_text = hark_extract_message_text(fields);
              if !updated_text.trim().is_empty() {
                existing.content = updated_text;
              }
              if let Some(delta) = fields.get("delta").and_then(|v| v.as_str()) {
                existing.content.push_str(delta);
              }
              if let Some(s) = fields.get("isStreaming").and_then(|v| v.as_bool()) {
                existing.is_streaming = s;
              }
              if let Some(js) = fields.get("jobStatus").and_then(|v| v.as_str()) {
                existing.job_status = js.to_string();
              }
              if let Some(err) = fields.get("error").and_then(|v| v.as_str()) {
                existing.error = Some(err.to_string());
              }
              if let Some(arts) = fields.get("artifacts").and_then(|v| v.as_array()) {
                existing.artifacts = arts.clone();
              }
              if let Some(atts) = fields.get("attachments").and_then(|v| v.as_array()) {
                existing.attachments = atts.clone();
              }
              let upd_created = hark_msg_created_at_ms(fields);
              if upd_created > 0 {
                existing.created_at_ms = upd_created;
              }
              if let Some(req) = extracted_approval {
                existing.pending_approval = Some(req);
              }
            } else if let Some(req) = extracted_approval {
              upsert_hark_approval_state(messages, req);
            }
          }
          "panel_add" | "panel_update" | "tool_use_add" | "tool_use_update" => {
            if let Some(req) = extract_hark_pending_approval(p, cid, ignored_request_ids) {
              upsert_hark_approval_state(messages, req);
            } else {
              let resolved_status = p
                .get("fields")
                .and_then(|f| f.get("status"))
                .or_else(|| p.get("status"))
                .and_then(|v| v.as_str())
                .map(str::to_ascii_lowercase)
                .unwrap_or_default();
              let has_res = p
                .get("fields")
                .and_then(|f| f.get("userInputResolution"))
                .or_else(|| p.get("userInputResolution"))
                .is_some_and(|v| !v.is_null());
              if has_res
                || matches!(
                  resolved_status.as_str(),
                  "resolved" | "approved" | "denied" | "cancelled" | "completed"
                )
              {
                let did = p
                  .get("dispatchId")
                  .or_else(|| p.get("fields").and_then(|f| f.get("dispatchId")))
                  .and_then(|v| v.as_str());
                let rid = p
                  .get("requestId")
                  .or_else(|| p.get("fields").and_then(|f| f.get("requestId")))
                  .and_then(|v| v.as_str());
                let mut to_remove = Vec::new();
                for (k, m) in messages.iter_mut() {
                  let Some(ref pa) = m.pending_approval else {
                    continue;
                  };
                  let match_req = rid.is_some_and(|r| pa.approval_id == r);
                  let match_disp = did.is_some_and(|d| pa.dispatch_id.as_deref() == Some(d));
                  if match_req || match_disp {
                    if k.starts_with("hark-approval-") && m.content.trim().is_empty() {
                      to_remove.push(k.clone());
                    } else {
                      m.pending_approval = None;
                    }
                  }
                }
                for k in to_remove {
                  messages.remove(&k);
                }
              }
              // V1.1.13：非审批卡片（折叠步骤白卡 / 多层黑卡 / 代码块卡）不再直接丢弃——
              // 抽出标题 + 步骤 + 代码块，按卡片键去重挂载到对应助手消息，防止落回「收到，主人」。
              apply_hark_panel_card_patch(p, messages);
            }
          }
          _ => {}
        }
      }
    }
  }
}

#[cfg(test)]
fn apply_hark_frame(raw_frame: &str, messages: &mut HashMap<String, HarkMsgState>) {
  let Ok(parsed) = serde_json::from_str::<Value>(raw_frame) else {
    return;
  };
  apply_hark_frame_val(&parsed, messages);
}

fn apply_hark_frame_with_ctx(
  raw_frame: &str,
  cid: &str,
  ignored_request_ids: &HashSet<String>,
  messages: &mut HashMap<String, HarkMsgState>,
) {
  let Ok(parsed) = serde_json::from_str::<Value>(raw_frame) else {
    return;
  };
  apply_hark_frame_val_with_ctx(&parsed, cid, ignored_request_ids, messages);
}

/// v40（第 2 回合）：Hark 助手角色宽松识别（assistant / ai / model / bot / agent）。
fn is_hark_assistant_role(role: &str) -> bool {
  let r = role.trim().to_ascii_lowercase();
  matches!(r.as_str(), "assistant" | "ai" | "model" | "bot" | "agent")
}

/// V1.1.13：把代码块渲染成标准 Markdown 三反引号代码块（保留换行与缩进）。
fn hark_render_fenced_code(raw: &str, lang: &str) -> String {
  let body = raw.replace("\r\n", "\n").replace('\r', "\n");
  let body = body.trim_matches('\n');
  if body.trim().is_empty() {
    return String::new();
  }
  let lang = lang.trim();
  if lang.is_empty() {
    format!("```\n{body}\n```")
  } else {
    format!("```{lang}\n{body}\n```")
  }
}

const HARK_CODE_KEYS: &[&str] = &[
  "code",
  "codeBlock",
  "code_block",
  "codeBlocks",
  "code_blocks",
  "snippet",
  "command",
  "shell",
  "terminal",
  "pre",
  "lines",
];

fn hark_obj_is_code_block(map: &serde_json::Map<String, Value>) -> bool {
  if HARK_CODE_KEYS
    .iter()
    .any(|k| map.get(*k).is_some_and(|v| !v.is_null()))
  {
    return true;
  }
  map
    .get("type")
    .and_then(|v| v.as_str())
    .map(|t| t.trim().to_ascii_lowercase())
    .is_some_and(|t| {
      matches!(
        t.as_str(),
        "code"
          | "codeblock"
          | "code_block"
          | "code-block"
          | "snippet"
          | "terminal"
          | "shell"
          | "command"
          | "pre"
      )
    })
}

fn hark_code_lang(map: &serde_json::Map<String, Value>) -> String {
  for k in ["language", "lang", "syntax", "mimeType", "mime_type", "mime"] {
    if let Some(s) = map.get(k).and_then(|v| v.as_str()) {
      let s = s.trim();
      if !s.is_empty() {
        return s.to_string();
      }
    }
  }
  String::new()
}

fn hark_code_raw_from_val(v: &Value, depth: u8) -> Option<String> {
  if depth == 0 {
    return None;
  }
  match v {
    Value::String(s) => Some(s.clone()),
    Value::Number(n) => Some(n.to_string()),
    Value::Array(arr) => {
      let parts: Vec<String> = arr
        .iter()
        .filter_map(|it| hark_code_raw_from_val(it, depth - 1))
        .filter(|s| !s.trim().is_empty())
        .collect();
      if parts.is_empty() {
        None
      } else {
        Some(parts.join("\n"))
      }
    }
    Value::Object(map) => {
      for k in [
        "code", "codeBlock", "code_block", "snippet", "command", "shell", "terminal", "pre",
        "lines", "text", "content", "value",
      ] {
        if let Some(sub) = map.get(k) {
          if let Some(s) = hark_code_raw_from_val(sub, depth - 1) {
            if !s.trim().is_empty() {
              return Some(s);
            }
          }
        }
      }
      None
    }
    _ => None,
  }
}

fn hark_obj_code_raw(map: &serde_json::Map<String, Value>, depth: u8) -> Option<String> {
  if depth == 0 {
    return None;
  }
  for k in HARK_CODE_KEYS {
    if let Some(sub) = map.get(*k) {
      if let Some(s) = hark_code_raw_from_val(sub, depth - 1) {
        if !s.trim().is_empty() {
          return Some(s);
        }
      }
    }
  }
  None
}

/// V1.1.13：Hark 卡片/代码块渲染深度（原 4 → 8，防止多层折叠卡片 / 黑卡被截断抽空）。
const HARK_TEXT_MAX_DEPTH: u8 = 8;

/// V1.1.13：递归抽取 Hark 消息 / 折叠步骤卡片 / 多层黑卡 / 代码块的可读文本。
/// - 字符串原样返回；数组去重换行拼接；
/// - 代码块对象（code / codeBlock / snippet / command / shell / terminal / pre / lines 等）
///   输出标准 Markdown 三反引号代码块（带 language/lang 语言标签，保留换行与缩进）；
/// - 折叠步骤卡片（steps / substeps / guide / accordion / collapsible / panel / panels / tabs / tab / details / heading）
///   输出「标题 + 第 1. 2. 3. 步 + 代码块」完整可读文本。
fn hark_text_from_val(v: &Value, depth: u8) -> String {
  if depth == 0 {
    return String::new();
  }
  match v {
    Value::String(s) => s.clone(),
    Value::Number(n) => n.to_string(),
    Value::Bool(_) | Value::Null => String::new(),
    Value::Array(arr) => {
      let mut parts: Vec<String> = Vec::new();
      for it in arr {
        let t = hark_text_from_val(it, depth - 1);
        let t = t.trim();
        if !t.is_empty() && !parts.iter().any(|p| p == t) {
          parts.push(t.to_string());
        }
      }
      parts.join("\n")
    }
    Value::Object(map) => {
      // V1.1.13：代码块 / 终端卡对象 → Markdown 三反引号代码块（可选前置标题）
      if hark_obj_is_code_block(map) {
        if let Some(raw) = hark_obj_code_raw(map, depth) {
          let lang = hark_code_lang(map);
          let fenced = hark_render_fenced_code(&raw, &lang);
          if !fenced.trim().is_empty() {
            let mut lead: Vec<String> = Vec::new();
            for k in ["title", "heading", "label", "description", "caption"] {
              if let Some(sub) = map.get(k) {
                let t = hark_text_from_val(sub, depth - 1);
                let t = t.trim();
                if !t.is_empty() && !lead.iter().any(|p| p == t) && t != fenced.trim() {
                  lead.push(t.to_string());
                }
              }
            }
            lead.push(fenced);
            return lead.join("\n");
          }
        }
      }
      // 1) 主文本字段
      let mut primary = String::new();
      for k in ["text", "content", "value", "body", "message", "delta", "markdown", "caption"] {
        if let Some(sub) = map.get(k) {
          let t = hark_text_from_val(sub, depth - 1);
          if !t.trim().is_empty() {
            primary = t;
            break;
          }
        }
      }
      // V1.1.13：折叠步骤卡片常见结构（标题 + 步骤列表 + 代码块）；带这些结构化字段时，
      // 即使同时存在主文本字段，也把标题/步骤/代码按顺序完整拼上（标题在前、正文其次、结构在后）。
      let has_structured = [
        "title",
        "heading",
        "headline",
        "subtitle",
        "steps",
        "step",
        "substeps",
        "guide",
        "accordion",
        "collapsible",
        "panel",
        "panels",
        "tabs",
        "tab",
        "details",
        "code",
        "codeBlock",
        "code_block",
        "codeBlocks",
        "code_blocks",
        "snippet",
        "command",
        "shell",
        "terminal",
        "pre",
        "lines",
      ]
      .iter()
      .any(|k| map.get(*k).is_some_and(|v| !v.is_null()));
      if !primary.is_empty() && !has_structured {
        return primary;
      }
      let mut parts: Vec<String> = Vec::new();
      let push_part = |parts: &mut Vec<String>, t: String| {
        let t = t.trim();
        if !t.is_empty() && !parts.iter().any(|p| p == t) {
          parts.push(t.to_string());
        }
      };
      for k in ["title", "heading", "headline", "subtitle"] {
        if let Some(sub) = map.get(k) {
          push_part(&mut parts, hark_text_from_val(sub, depth - 1));
        }
      }
      if !primary.is_empty() {
        push_part(&mut parts, primary.clone());
      }
      for k in [
        "description",
        "summary",
        "label",
        "steps",
        "step",
        "substeps",
        "guide",
        "accordion",
        "collapsible",
        "panel",
        "panels",
        "tabs",
        "tab",
        "details",
        "code",
        "codeBlock",
        "code_block",
        "codeBlocks",
        "code_blocks",
        "snippet",
        "command",
        "shell",
        "terminal",
        "pre",
        "lines",
        "parts",
        "segments",
        "blocks",
        "data",
        "items",
        "children",
        "elements",
        "sections",
        "fields",
        "rows",
        "cells",
        "columns",
        "card",
        "cards",
        "richCard",
        "rich_card",
        "payload",
        "metadata",
        "result",
        "output",
        "input",
        "arguments",
        "args",
        "params",
      ] {
        if let Some(sub) = map.get(k) {
          let is_code_key = HARK_CODE_KEYS.contains(&k);
          if is_code_key {
            if let Value::String(raw) = sub {
              let lang = hark_code_lang(map);
              push_part(&mut parts, hark_render_fenced_code(raw, &lang));
              continue;
            }
          }
          // 步骤类数组：按 1. 2. 3. 编号拼接，读起来像网页端的步骤卡片
          if matches!(k, "steps" | "step" | "substeps" | "guide" | "accordion" | "collapsible")
            && matches!(sub, Value::Array(a) if a.len() > 1)
          {
            if let Some(arr) = sub.as_array() {
              let mut numbered: Vec<String> = Vec::new();
              for (idx, it) in arr.iter().enumerate() {
                let item = hark_text_from_val(it, depth - 1);
                let item = item.trim();
                if item.is_empty() {
                  continue;
                }
                let cont = item.replace('\n', "\n   ");
                numbered.push(format!("{}. {}", idx + 1, cont));
              }
              if !numbered.is_empty() {
                push_part(&mut parts, numbered.join("\n"));
              }
              continue;
            }
          }
          push_part(&mut parts, hark_text_from_val(sub, depth - 1));
        }
      }
      parts.join("\n")
    }
  }
}

/// v40（第 2 回合）：Hark 消息正文宽松抽取。
/// V1.1.13：补齐折叠步骤卡 / 多层黑卡 / 代码块字段，递归深度 4 → 8。
fn hark_extract_message_text(m: &Value) -> String {
  for key in [
    "content",
    "text",
    "message",
    "body",
    "parts",
    "blocks",
    "cards",
    "card",
    "richCard",
    "rich_card",
    "metadata",
    "payload",
    "steps",
    "panels",
    "tabs",
    "accordion",
    "collapsible",
    "details",
    "guide",
  ] {
    if let Some(v) = m.get(key) {
      let t = hark_text_from_val(v, HARK_TEXT_MAX_DEPTH);
      if !t.trim().is_empty() {
        return t;
      }
    }
  }
  // V1.1.13：顶层对象本身就是卡片 / 代码块结构时兜底整体抽取
  let t = hark_text_from_val(m, HARK_TEXT_MAX_DEPTH);
  if !t.trim().is_empty() {
    return t;
  }
  String::new()
}

/// V1.1.13：Hark 消息最终可展示文本 = 主正文 + 已挂载的折叠步骤 / 代码块卡片（自动去重）。
fn hark_msg_effective_content(m: &HarkMsgState) -> String {
  let base = m.content.trim();
  let mut parts: Vec<String> = Vec::new();
  if !base.is_empty() {
    parts.push(base.to_string());
  }
  for (_, t) in &m.panel_cards {
    let t = t.trim();
    if t.is_empty() {
      continue;
    }
    if parts.iter().any(|p| p == t || p.contains(t)) {
      continue;
    }
    // 若新卡片内容更完整并包含旧片段，则替换旧片段
    parts.retain(|p| !t.contains(p.as_str()));
    parts.push(t.to_string());
  }
  parts.join("\n\n")
}

/// V1.1.13：panel_add / panel_update / tool_use_add / tool_use_update 中非审批卡片
/// （折叠步骤白卡 / 多层黑卡 / 独立代码块卡）抽取可读文本，并按卡片键去重挂载到对应助手消息。
fn apply_hark_panel_card_patch(p: &Value, messages: &mut HashMap<String, HarkMsgState>) {
  let fields = p.get("fields").filter(|v| v.is_object());
  let op = p.get("op").and_then(|v| v.as_str()).unwrap_or("panel");
  const ID_KEYS: &[&str] = &[
    "panelId",
    "panel_id",
    "toolUseId",
    "tool_use_id",
    "toolCallId",
    "tool_call_id",
    "dispatchId",
    "dispatch_id",
    "requestId",
    "request_id",
    "messageId",
    "message_id",
    "id",
  ];
  let from_p = ID_KEYS.iter().find_map(|k| {
    p.get(*k)
      .and_then(|v| v.as_str())
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .map(str::to_string)
  });
  let from_f = fields.and_then(|f| {
    ID_KEYS.iter().find_map(|k| {
      f.get(*k)
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
    })
  });
  let card_id = from_p.or(from_f);
  // 卡片正文来源：fields 优先，其次 panel / toolUse / value / card / data，最后整个补丁对象
  let mut text = String::new();
  let mut src_candidates: Vec<&Value> = Vec::new();
  if let Some(f) = fields {
    src_candidates.push(f);
  }
  for k in ["panel", "toolUse", "tool_use", "toolCall", "tool_call", "value", "card", "data"] {
    if let Some(v) = p.get(k) {
      if v.is_object() || v.is_array() {
        src_candidates.push(v);
      }
    }
  }
  src_candidates.push(p);
  for src in src_candidates {
    let t = hark_text_from_val(src, HARK_TEXT_MAX_DEPTH);
    let t = t.trim();
    if !t.is_empty() {
      text = t.to_string();
      break;
    }
  }
  let text = text.trim().to_string();
  if text.is_empty() {
    return;
  }
  let low = text.to_ascii_lowercase();
  if matches!(
    low.as_str(),
    "running"
      | "pending"
      | "completed"
      | "done"
      | "failed"
      | "error"
      | "cancelled"
      | "canceled"
      | "resolved"
      | "in_progress"
  ) {
    return;
  }
  let card_key = format!(
    "{op}:{}",
    card_id.unwrap_or_else(|| {
      let mut h: u64 = 1469598103934665603;
      for b in text.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(1099511628211);
      }
      format!("auto-{h:x}")
    })
  );
  let pick = |keys: &[&str]| -> Option<String> {
    keys.iter()
      .find_map(|k| {
        p.get(*k)
          .and_then(|v| v.as_str())
          .map(str::trim)
          .filter(|s| !s.is_empty())
          .map(str::to_string)
      })
      .or_else(|| {
        fields.and_then(|f| {
          keys.iter().find_map(|k| {
            f.get(*k)
              .and_then(|v| v.as_str())
              .map(str::trim)
              .filter(|s| !s.is_empty())
              .map(str::to_string)
          })
        })
      })
  };
  let msg_id_hint = pick(&["messageId", "message_id"]);
  let dispatch_hint = pick(&["dispatchId", "dispatch_id"]);
  let mut target_id: Option<String> = msg_id_hint;
  if target_id.is_none() {
    if let Some(did) = dispatch_hint.as_deref() {
      if let Some((id, _)) = messages.iter().find(|(_, m)| {
        is_hark_assistant_role(&m.role)
          && m
            .pending_approval
            .as_ref()
            .and_then(|pa| pa.dispatch_id.as_deref())
            == Some(did)
      }) {
        target_id = Some(id.clone());
      } else {
        target_id = Some(format!("hark-dispatch-{did}"));
      }
    }
  }
  if target_id.is_none() {
    target_id = messages
      .values()
      .filter(|m| is_hark_assistant_role(&m.role))
      .max_by_key(|m| m.first_seen_order)
      .map(|m| m.id.clone());
  }
  let target_id = target_id.unwrap_or_else(|| format!("hark-card-{card_key}"));
  if !messages.contains_key(&target_id) {
    let seen_order = allocate_hark_seen_order(messages, &target_id);
    messages.insert(
      target_id.clone(),
      HarkMsgState {
        id: target_id.clone(),
        role: "assistant".to_string(),
        content: String::new(),
        is_streaming: false,
        job_status: String::new(),
        error: None,
        artifacts: Vec::new(),
        attachments: Vec::new(),
        pending_approval: None,
        first_seen_order: seen_order,
        created_at_ms: 0,
        panel_cards: Vec::new(),
      },
    );
  }
  if let Some(m) = messages.get_mut(&target_id) {
    let already_in_base = m.content.contains(&text);
    if already_in_base {
      return;
    }
    if let Some(slot) = m.panel_cards.iter_mut().find(|(k, _)| *k == card_key) {
      if slot.1 != text {
        slot.1 = text;
      }
      return;
    }
    if m.panel_cards.iter().any(|(_, t)| *t == text) {
      return;
    }
    m.panel_cards.push((card_key, text));
  }
}

fn upsert_hark_msg_with_ctx(
  fallback_id: Option<&str>,
  m: &Value,
  cid: &str,
  ignored_request_ids: &HashSet<String>,
  messages: &mut HashMap<String, HarkMsgState>,
) {
  let Some(id) = m.get("id").and_then(|v| v.as_str()).or(fallback_id) else {
    return;
  };
  let role = m.get("role").and_then(|v| v.as_str()).unwrap_or("").to_string();
  // v40（第 2 回合）：Hark 正文宽松抽取——兼容 content 为字符串 / 文本块数组 / 对象 / parts 等结构；
  // 发 .docx 等附件后的长回复若是结构化正文，不再因 as_str() 得空串而漏抓、落回「收到，主人」。
  let content = hark_extract_message_text(m);
  let is_streaming = m.get("isStreaming").and_then(|v| v.as_bool()).unwrap_or(false);
  let job_status = m.get("jobStatus").and_then(|v| v.as_str()).unwrap_or("").to_string();
  let error = m.get("error").and_then(|v| v.as_str()).map(ToString::to_string);
  let artifacts = m
    .get("artifacts")
    .and_then(|v| v.as_array())
    .cloned()
    .unwrap_or_default();
  let attachments = m
    .get("attachments")
    .and_then(|v| v.as_array())
    .cloned()
    .unwrap_or_default();
  let pending_approval = extract_hark_pending_approval(m, cid, ignored_request_ids);
  let seen_order = allocate_hark_seen_order(messages, id);
  // V1.1.4：保留真实 created_at_ms（帧里缺失时保留旧值，绝不改成 0 覆盖已有时间）
  let parsed_created = hark_msg_created_at_ms(m);
  let prev_created = messages.get(id).map(|p| p.created_at_ms).unwrap_or(0);
  let created_at_ms = if parsed_created > 0 { parsed_created } else { prev_created };
  // V1.1.13：同一消息再次 upsert 时保留已挂载的折叠步骤 / 代码块卡片，绝不丢卡片也不重复插
  let prev_panel_cards = messages
    .get(id)
    .map(|p| p.panel_cards.clone())
    .unwrap_or_default();
  messages.insert(
    id.to_string(),
    HarkMsgState {
      id: id.to_string(),
      role,
      content,
      is_streaming,
      job_status,
      error,
      artifacts,
      attachments,
      pending_approval,
      first_seen_order: seen_order,
      created_at_ms,
      panel_cards: prev_panel_cards,
    },
  );
}

fn classify_media_kind(mime: Option<&str>, name_or_url: &str) -> &'static str {
  let lower = name_or_url.to_ascii_lowercase();
  if let Some(m) = mime {
    let ml = m.to_ascii_lowercase();
    if ml.starts_with("image/") {
      return "image";
    }
    if ml.starts_with("video/") {
      return "video";
    }
  }
  if lower.ends_with(".png")
    || lower.ends_with(".jpg")
    || lower.ends_with(".jpeg")
    || lower.ends_with(".webp")
    || lower.ends_with(".gif")
  {
    "image"
  } else if lower.ends_with(".mp4") || lower.ends_with(".webm") || lower.ends_with(".mov") {
    "video"
  } else {
    "file"
  }
}

fn hark_str_field<'a>(item: &'a Value, keys: &[&str]) -> Option<&'a str> {
  keys
    .iter()
    .find_map(|k| item.get(*k).and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()))
}

// v39.7.2：Hark 产物 / 附件对象字段兼容（只做已有字段的宽读取，不臆造任何私有 API）——
// 直链可能叫 downloadUrl / url / fileUrl / signedUrl / href / objectUrl …，也可能藏在 file / attachment / metadata / data 等嵌套对象里。
const HARK_NESTED_CONTAINER_KEYS: &[&str] = &[
  "file", "attachment", "attachments", "data", "metadata", "meta", "source", "asset", "resource",
  "payload", "raw", "content", "original", "details", "info",
];
const HARK_MEDIA_DIRECT_URL_KEYS: &[&str] = &[
  "downloadUrl", "download_url", "url", "fileUrl", "file_url", "signedUrl", "signed_url",
  "presignedUrl", "presigned_url", "href", "objectUrl", "object_url", "publicUrl", "public_url",
  "uri", "src",
];
const HARK_MEDIA_S3_KEY_KEYS: &[&str] = &["s3Key", "s3_key", "storageKey", "storage_key"];
const HARK_MEDIA_NAME_KEYS: &[&str] = &["name", "filename", "fileName", "file_name", "title", "path"];
const HARK_MEDIA_MIME_KEYS: &[&str] = &[
  "mediaType", "media_type", "mimeType", "mime_type", "contentType", "content_type", "mime",
];
const HARK_MEDIA_PREVIEW_URL_KEYS: &[&str] = &["previewUrl", "preview_url", "thumbnailUrl", "thumbnail_url"];

fn hark_find_str_field<'a>(item: &'a Value, keys: &[&str], depth: u8) -> Option<&'a str> {
  if let Some(v) = hark_str_field(item, keys) {
    return Some(v);
  }
  if depth == 0 {
    return None;
  }
  for container in HARK_NESTED_CONTAINER_KEYS {
    let Some(sub) = item.get(*container) else {
      continue;
    };
    if sub.is_object() {
      if let Some(v) = hark_find_str_field(sub, keys, depth - 1) {
        return Some(v);
      }
    } else if let Some(arr) = sub.as_array() {
      for it in arr {
        if it.is_object() {
          if let Some(v) = hark_find_str_field(it, keys, depth - 1) {
            return Some(v);
          }
        }
      }
    }
  }
  None
}

fn hark_media_direct_url(item: &Value) -> Option<&str> {
  hark_find_str_field(item, HARK_MEDIA_DIRECT_URL_KEYS, 3)
}

fn hark_media_s3_key(item: &Value) -> Option<&str> {
  hark_find_str_field(item, HARK_MEDIA_S3_KEY_KEYS, 3)
}

fn hark_media_mime(item: &Value) -> Option<&str> {
  hark_find_str_field(item, HARK_MEDIA_MIME_KEYS, 3)
}

fn hark_media_name(item: &Value, s3_key: Option<&str>) -> Option<String> {
  hark_find_str_field(item, HARK_MEDIA_NAME_KEYS, 3)
    .map(ToString::to_string)
    .or_else(|| {
      s3_key
        .and_then(|k| k.rsplit('/').next())
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
    })
}

async fn presign_hark_image_keys(
  client: &reqwest::Client,
  cookie_header: &str,
  keys: &[String],
) -> HashMap<String, String> {
  let mut unique_keys = Vec::new();
  let mut seen = HashSet::new();
  for k in keys {
    let trimmed = k.trim();
    if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
      unique_keys.push(trimmed.to_string());
    }
  }
  let mut out = HashMap::new();
  if unique_keys.is_empty() {
    return out;
  }
  match client
    .post(format!("{HARK_API_BASE}/images/presign"))
    .headers(hark_headers(cookie_header))
    .json(&serde_json::json!({ "keys": unique_keys }))
    .send()
    .await
  {
    Ok(resp) if resp.status().is_success() => {
      if let Ok(val) = resp.json::<Value>().await {
        if let Some(urls) = val.get("urls").and_then(|v| v.as_object()) {
          for (k, v) in urls {
            if let Some(u) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
              out.insert(k.clone(), u.to_string());
            }
          }
        }
        eprintln!("[hark-media] presigned {}/{} keys", out.len(), unique_keys.len());
      }
    }
    Ok(resp) => {
      eprintln!("[hark-media] POST /images/presign HTTP {}", resp.status().as_u16());
    }
    Err(err) => {
      eprintln!("[hark-media] POST /images/presign err: {}", err);
    }
  }
  out
}

async fn resolve_hark_media_items(
  client: &reqwest::Client,
  proxy_url: Option<&url::Url>,
  cookie_header: &str,
  items: &[Value],
) -> Vec<GroupMediaAttachment> {
  if items.is_empty() {
    return Vec::new();
  }
  let mut presign_keys = Vec::new();
  for item in items {
    let has_direct = hark_media_direct_url(item).is_some();
    if !has_direct {
      if let Some(k) = hark_media_s3_key(item) {
        presign_keys.push(k.to_string());
      }
    }
  }
  let presigned = presign_hark_image_keys(client, cookie_header, &presign_keys).await;

  let mut media = Vec::new();
  let mut seen_dedup = HashSet::new();
  let mut unresolved_items: usize = 0;
  for item in items {
    if media.len() >= 12 {
      break;
    }
    let s3_key = hark_media_s3_key(item);
    let raw_url = hark_media_direct_url(item)
      .or_else(|| s3_key.and_then(|k| presigned.get(k).map(String::as_str)))
      .or_else(|| {
        hark_find_str_field(item, HARK_MEDIA_PREVIEW_URL_KEYS, 3).filter(|u| {
          u.starts_with("https://") || u.starts_with("http://") || u.starts_with("data:")
        })
      });
    let Some(raw_url) = raw_url else {
      // v39.7.2：拿不到直链也拿不到预签名（Word / Excel / PDF 等非图片附件往往只给 s3Key，而 /images/presign 只认图片）→
      // 打印清晰诊断日志（含对象 keys / s3Key / mime / name），绝不静默丢弃，也不臆造未经验证的私有下载接口。
      unresolved_items += 1;
      let keys = item
        .as_object()
        .map(|o| o.keys().cloned().collect::<Vec<_>>().join(","))
        .unwrap_or_default();
      eprintln!(
        "[hark-media] unresolved item keys=[{}] s3Key={:?} mime={:?} name={:?}",
        keys,
        s3_key,
        hark_media_mime(item),
        hark_media_name(item, s3_key),
      );
      continue;
    };
    let full_url = if raw_url.starts_with("https://")
      || raw_url.starts_with("http://")
      || raw_url.starts_with("data:")
    {
      raw_url.to_string()
    } else if raw_url.starts_with('/') {
      format!("https://app.hark.com{raw_url}")
    } else {
      format!("https://app.hark.com/{raw_url}")
    };
    let dedup_id = s3_key
      .map(|k| format!("s3:{k}"))
      .unwrap_or_else(|| format!("url:{full_url}"));
    if !seen_dedup.insert(dedup_id) {
      continue;
    }

    let mut mime = hark_media_mime(item).map(ToString::to_string);
    let name = hark_media_name(item, s3_key);
    let mut kind = classify_media_kind(
      mime.as_deref(),
      name.as_deref().or(s3_key).unwrap_or(&full_url),
    );
    if kind == "file" && s3_key.is_some() {
      let has_non_image_mime = mime
        .as_deref()
        .is_some_and(|m| !m.to_ascii_lowercase().starts_with("image/"));
      let hint_low = name
        .as_deref()
        .or(s3_key)
        .unwrap_or("")
        .to_ascii_lowercase();
      let has_known_non_image_ext = [
        ".pdf", ".txt", ".md", ".csv", ".json", ".zip", ".doc", ".docx", ".xls", ".xlsx",
        ".mp3", ".wav", ".ogg",
      ]
      .iter()
      .any(|ext| hint_low.ends_with(ext));
      if !has_non_image_mime && !has_known_non_image_ext {
        kind = "image";
      }
    }

    let resolved_url = if kind == "image" && !full_url.starts_with("data:") {
      fetch_media_as_data_url(
        proxy_url,
        &crate::providers::ProviderId::hark(),
        cookie_header,
        &full_url,
        mime.as_deref().unwrap_or("image/png"),
        12 * 1024 * 1024,
      )
      .await
      .unwrap_or(full_url)
    } else {
      full_url
    };
    if mime.is_none() {
      if let Some(rest) = resolved_url.strip_prefix("data:") {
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
      url: resolved_url,
      mime_type: mime,
      name,
      local_path: None,
      text_preview: None,
      size_bytes: None,
      sync_blob_sha256: None,
    });
  }
  if unresolved_items > 0 || !items.is_empty() {
    eprintln!(
      "[hark-media] resolved {}/{} items (unresolved={})",
      media.len(),
      items.len(),
      unresolved_items
    );
  }
  media
}

pub fn parse_hark_cid_from_thread_url(raw: &str) -> Option<String> {
  let trimmed = raw.trim();
  if trimmed.is_empty() {
    return None;
  }
  if let Ok(u) = url::Url::parse(trimmed) {
    if let Some(cid) = u
      .query_pairs()
      .find(|(k, _)| k == "cid" || k == "conversationId")
      .map(|(_, v)| v.trim().to_string())
      .filter(|s| !s.is_empty())
    {
      return Some(cid);
    }
    if let Some(mut segs) = u.path_segments() {
      while let Some(seg) = segs.next() {
        if matches!(seg, "chat" | "c" | "conversations") {
          if let Some(id) = segs.next().map(str::trim).filter(|s| !s.is_empty()) {
            if id != "main" && id != "new" {
              return Some(id.to_string());
            }
          }
        }
      }
    }
    return None;
  }
  if !trimmed.contains('/') && !trimmed.contains(' ') {
    return Some(trimmed.to_string());
  }
  None
}

async fn send_hark_get_with_retry(
  client: &mut reqwest::Client,
  proxy_url: Option<&url::Url>,
  cookie_header: &str,
  url: &str,
  query: &[(&str, &str)],
  timeout_secs: u64,
) -> Result<reqwest::Response, String> {
  match client
    .get(url)
    .query(query)
    .headers(hark_headers(cookie_header))
    .send()
    .await
  {
    Ok(r) => Ok(r),
    Err(first_err) if crate::protocol_client::is_retryable_transport_or_tls_error(&first_err) => {
      crate::protocol_client::evict_protocol_http_client(proxy_url);
      // v34：重试前插 120–360ms 随机抖动
      crate::protocol_client::jitter_sleep(120, 360).await;
      let fresh = crate::protocol_client::build_fresh_http1_protocol_client(proxy_url, timeout_secs)?;
      *client = fresh.clone();
      fresh
        .get(url)
        .query(query)
        .headers(hark_headers(cookie_header))
        .send()
        .await
        .map_err(|e| crate::protocol_client::format_reqwest_error(&e))
    }
    Err(e) => Err(crate::protocol_client::format_reqwest_error(&e)),
  }
}

async fn send_hark_get_v23(
  client: &mut reqwest::Client,
  proxy_url: Option<&url::Url>,
  cookie_header: &str,
  url: &str,
  query: &[(&str, &str)],
  timeout_secs: u64,
) -> Result<(u16, reqwest::header::HeaderMap, Vec<u8>), String> {
  let resp = send_hark_get_with_retry(client, proxy_url, cookie_header, url, query, timeout_secs).await?;
  let status = resp.status().as_u16();
  let headers = resp.headers().clone();
  let bytes = resp.bytes().await.map(|b| b.to_vec()).unwrap_or_default();
  if status == 401 || status == 403 {
    let full_url = hark_full_url(url, query);
    if let Ok(fb) = crate::protocol_client::browser_fetch_fallback(
      cookie_header,
      "GET",
      &full_url,
      &hark_headers(cookie_header),
      None,
    )
    .await
    {
      return Ok((fb.status, fb.headers, fb.body));
    }
  }
  Ok((status, headers, bytes))
}

async fn poll_hark_once_with_retry(
  client: &mut reqwest::Client,
  proxy_url: Option<&url::Url>,
  cookie_header: &str,
  cid: &str,
  manager_id: &str,
) -> Result<Option<Value>, String> {
  let poll_url = format!("{HARK_API_BASE}/sync/poll");
  let query = [
    ("conversationId", cid),
    ("manager", manager_id),
    ("v", "2"),
    ("mode", "in_tab"),
    ("dial", "initial"),
    ("first", "1"),
  ];
  let (status, headers, bytes) =
    send_hark_get_v23(client, proxy_url, cookie_header, &poll_url, &query, 35).await?;
  if status == 401 {
    return Err("NEEDS_AUTH:Hark 登录已过期".to_string());
  }
  if status == 403 {
    return Err(format!(
      "BLOCKED:{}",
      hark_403_message(&headers, &String::from_utf8_lossy(&bytes))
    ));
  }
  if !(200..300).contains(&status) {
    return Ok(None);
  }
  match serde_json::from_slice::<Value>(&bytes) {
    Ok(v) => Ok(Some(v)),
    Err(_) => Ok(None),
  }
}

async fn fetch_main_hark_conversation(
  client: &mut reqwest::Client,
  proxy_url: Option<&url::Url>,
  cookie_header: &str,
  tz: Option<&str>,
) -> ProtocolOutcome<String> {
  let main_url = format!("{HARK_API_BASE}/conversations/main");
  // v35.2（P1）：无时区时不带 timezone 查询参数（不再伪造 Asia/Shanghai）。
  let mut main_query: Vec<(&str, &str)> = Vec::new();
  if let Some(tz) = tz {
    main_query.push(("timezone", tz));
  }
  let (status, headers, bytes) = match send_hark_get_v23(
    client,
    proxy_url,
    cookie_header,
    &main_url,
    &main_query,
    20,
  )
  .await
  {
    Ok(v) => v,
    Err(e) => return ProtocolOutcome::FallbackWebView(format!("Hark 获取主会话失败: {e}")),
  };
  if status == 401 {
    return ProtocolOutcome::NeedsAuth("Hark 登录已过期".to_string());
  }
  if status == 403 {
    return ProtocolOutcome::FallbackWebView(hark_403_message(
      &headers,
      &String::from_utf8_lossy(&bytes),
    ));
  }
  if !(200..300).contains(&status) {
    return ProtocolOutcome::FallbackWebView(format!("Hark 主会话返回 HTTP {status}"));
  }
  let Ok(main_json) = serde_json::from_slice::<Value>(&bytes) else {
    return ProtocolOutcome::FallbackWebView("Hark 主会话 JSON 解析失败".to_string());
  };
  let Some(cid) = main_json
    .get("conversationId")
    .or_else(|| main_json.get("id"))
    .and_then(|v| v.as_str())
    .map(str::trim)
    .filter(|s| !s.is_empty())
  else {
    return ProtocolOutcome::FallbackWebView("Hark 主会话缺少 conversationId".to_string());
  };
  ProtocolOutcome::Ok(cid.to_string())
}

async fn upload_hark_attachments(
  client: &reqwest::Client,
  cookie_header: &str,
  cid: &str,
  attachments: &[DirectUploadAttachment],
) -> Result<Vec<Value>, String> {
  let mut out = Vec::with_capacity(attachments.len());
  for att in attachments {
    let raw_bytes = base64::engine::general_purpose::STANDARD
      .decode(att.data_base64.trim())
      .map_err(|e| format!("解码附件「{}」失败: {e}", att.name))?;
    if !out.is_empty() {
      // v34：多个附件逐个上传时，两个之间插 100–400ms 随机微停顿
      crate::protocol_client::jitter_sleep(100, 400).await;
    }
    let byte_len = raw_bytes.len() as u64;
    let mime = if att.mime_type.trim().is_empty() {
      "application/octet-stream"
    } else {
      att.mime_type.trim()
    };
    let presign_resp = client
      .post(format!("{HARK_API_BASE}/files/upload/{cid}/presign"))
      .headers(hark_headers(cookie_header))
      .json(&serde_json::json!({
        "filename": att.name,
        "content_type": mime,
        "size": byte_len,
      }))
      .send()
      .await
      .map_err(|e| format!("Hark 申请上传签名失败: {e}"))?;
    let p_status = presign_resp.status().as_u16();
    if p_status == 401 {
      return Err("NEEDS_AUTH:Hark 登录已过期".to_string());
    }
    if p_status == 403 {
      return Err("Hark 上传签名被站点风控拦截 (HTTP 403)，非登录过期".to_string());
    }
    if !presign_resp.status().is_success() {
      return Err(format!("Hark 上传签名返回 HTTP {p_status}"));
    }
    let pj = presign_resp
      .json::<Value>()
      .await
      .map_err(|e| format!("Hark 上传签名 JSON 无效: {e}"))?;
    let upload_url = pj
      .get("upload_url")
      .and_then(|v| v.as_str())
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .ok_or_else(|| "Hark 预签名缺少 upload_url".to_string())?;
    let attachment_id = pj
      .get("attachment_id")
      .and_then(|v| v.as_str())
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .ok_or_else(|| "Hark 预签名缺少 attachment_id".to_string())?;
    let s3_key = pj
      .get("s3_key")
      .and_then(|v| v.as_str())
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .ok_or_else(|| "Hark 预签名缺少 s3_key".to_string())?;
    let path = pj
      .get("path")
      .and_then(|v| v.as_str())
      .unwrap_or("");
    let put_ct = pj
      .get("content_type")
      .and_then(|v| v.as_str())
      .filter(|s| !s.trim().is_empty())
      .unwrap_or(mime);

    let put_resp = client
      .put(upload_url)
      .header(reqwest::header::CONTENT_TYPE, put_ct)
      .body(raw_bytes)
      .send()
      .await
      .map_err(|e| format!("Hark S3 文件直传失败: {e}"))?;
    if !put_resp.status().is_success() {
      return Err(format!("Hark S3 上传返回 HTTP {}", put_resp.status().as_u16()));
    }

    let fin_resp = client
      .post(format!("{HARK_API_BASE}/files/{cid}/{attachment_id}/finalize"))
      .headers(hark_headers(cookie_header))
      .json(&serde_json::json!({
        "s3_key": s3_key,
        "path": path,
      }))
      .send()
      .await
      .map_err(|e| format!("Hark 上传确认失败: {e}"))?;
    if !fin_resp.status().is_success() {
      return Err(format!("Hark 上传确认返回 HTTP {}", fin_resp.status().as_u16()));
    }
    let fj = fin_resp.json::<Value>().await.unwrap_or(Value::Null);
    out.push(serde_json::json!({
      "attachment_id": fj.get("attachment_id").and_then(|v| v.as_str()).unwrap_or(attachment_id),
      "name": fj.get("name").and_then(|v| v.as_str()).unwrap_or(att.name.as_str()),
      "media_type": fj.get("media_type").and_then(|v| v.as_str()).unwrap_or(put_ct),
      "size": fj.get("size").and_then(|v| v.as_u64()).unwrap_or(byte_len),
      "path": fj.get("path").and_then(|v| v.as_str()).unwrap_or(path),
      "s3_key": fj.get("s3_key").and_then(|v| v.as_str()).unwrap_or(s3_key),
      "kind": "file",
    }));
  }
  Ok(out)
}

/// v39.7.3：Hark 本轮已收到非空回复正文后，若连续静默（既无新文本增长、也无任何状态变化）达到该秒数，
/// 即使 job_status 仍挂着 running / streaming，也直接按「回复已完成」正常收尾落 Done，
/// 不再把 idle_deadline 每轮续期 60s~75s 拖到 120s 硬超时。
const HARK_SILENT_COMPLETE_SECS: u64 = 7;

/// v39.7.4：只盯「本轮新出现的助手消息」（排除发送前就存在的 before_ids / 历史基线与动态基线 dynamic_before_ids）
/// 的正文长度与附件 / artifact 数量——旧历史消息或 job_status / is_streaming 抖动不再计入签名，
/// 确保本轮回复吐完后 7 秒静默必定落 Done。
fn hark_messages_progress_sig(
  messages: &HashMap<String, HarkMsgState>,
  before_ids: &HashSet<String>,
  dynamic_before_ids: &HashSet<String>,
) -> String {
  let mut parts: Vec<String> = messages
    .values()
    .filter(|m| is_hark_assistant_role(&m.role))
    .filter(|m| !before_ids.contains(&m.id) && !dynamic_before_ids.contains(&m.id))
    .map(|m| {
      format!(
        "{}:{}:{}",
        m.id,
        hark_msg_effective_content(m).chars().count(),
        m.artifacts.len() + m.attachments.len()
      )
    })
    .collect();
  parts.sort();
  parts.join("|")
}

async fn poll_hark_reply(
  client: &mut reqwest::Client,
  proxy_url: Option<&url::Url>,
  cookie_header: &str,
  cid: &str,
  manager_id: &str,
  before_ids: &HashSet<String>,
  mut messages: HashMap<String, HarkMsgState>,
  ignored_request_ids: &HashSet<String>,
  pre_texts: Option<HashMap<String, String>>,
  expected_response_id: Option<&str>,
  pre_poll_ok: bool,
  progress_tx: Option<tokio::sync::mpsc::UnboundedSender<String>>,
) -> ProtocolOutcome<ProtocolReply> {
  let mut last_emitted = String::new();
  let mut saw_change = pre_texts.is_none();
  let started_at = Instant::now();
  let hard_deadline = started_at + Duration::from_secs(120);
  let mut idle_deadline = started_at + Duration::from_secs(60);
  let mut settled_polls: u8 = 0;
  let mut prev_media_len: usize = 0;
  let mut consecutive_poll_errors: u32 = 0;
  let mut last_poll_err = String::new();
  let mut effective_pre_poll_ok = pre_poll_ok;
  let mut dynamic_before_ids: HashSet<String> = before_ids.clone();
  let mut captured_fallback_baseline = pre_poll_ok;
  let mut fallback_allowed_ids: HashSet<String> = HashSet::new();
  // v39.7.3：Hark 静默收尾跟踪——最后一次「有新文本增长 / 新状态变化」的时间与消息签名。
  let mut last_progress_at = Instant::now();
  let mut last_progress_sig = String::new();

  while Instant::now() < idle_deadline && Instant::now() < hard_deadline {
    let mut got_poll_snapshot = false;
    // v39.7.2：单次 poll（最长 60s HTTP timeout + 传输错误重试一次）必须用「离最近截止时间还剩多少」硬截断，
    // 否则到点后这一轮仍可能再卡 1~2 分钟，把 120s 的 hard_deadline 拖成 3 分钟死卡。
    let poll_wait_budget = idle_deadline
      .min(hard_deadline)
      .saturating_duration_since(Instant::now());
    let poll_result = match tokio::time::timeout(
      poll_wait_budget,
      poll_hark_once_with_retry(client, proxy_url, cookie_header, cid, manager_id),
    )
    .await
    {
      Ok(res) => res,
      Err(_) => {
        eprintln!("[hark] poll hard-timeout budget reached cid={cid} -> stop waiting");
        break;
      }
    };
    match poll_result {
      Ok(Some(poll_json)) => {
        consecutive_poll_errors = 0;
        got_poll_snapshot = true;
        if let Some(frames) = poll_json.get("frames").and_then(|v| v.as_array()) {
          for fr in frames {
            if let Some(raw_str) = fr.as_str() {
              apply_hark_frame_with_ctx(raw_str, cid, ignored_request_ids, &mut messages);
            } else if fr.is_object() {
              apply_hark_frame_val_with_ctx(fr, cid, ignored_request_ids, &mut messages);
            }
          }
        }
      }
      Ok(None) => {
        consecutive_poll_errors = 0;
      }
      Err(err) => {
        if let Some(msg) = err.strip_prefix("NEEDS_AUTH:") {
          return ProtocolOutcome::NeedsAuth(msg.to_string());
        }
        if let Some(msg) = err.strip_prefix("BLOCKED:") {
          return ProtocolOutcome::FallbackWebView(msg.to_string());
        }
        consecutive_poll_errors += 1;
        last_poll_err = err;
        if consecutive_poll_errors >= 5 {
          let hint = if last_poll_err.contains("429") {
            "Hark 轮询连续 5 次触发限流（HTTP 429），请稍后或更换代理节点后重试".to_string()
          } else {
            format!("Hark 轮询连续 5 次网络失败（{last_poll_err}），请检查代理节点或稍后重试")
          };
          // v39.7.1：连续 5 次网络失败 / HTTP 429 属于真断网 / 报错，如实返回 FallbackWebView（不能当作「对方静默」回「收到，主人」）。
          eprintln!("[hark] poll failed 5 times after send cid={cid}: {hint}");
          return ProtocolOutcome::FallbackWebView(hint);
        }
      }
    }

    // v39.7.3：若发送前 pre_poll 失败（没有历史基线），首帧把所有「发送前就已在会话里的旧消息」统一记入排除集
    // （包括仍残留 streaming/running 的旧气泡——旧「输入中…」若也被当候选，会永远 any_active 阻塞本轮新回复与附件解析）；
    // 仅发送时指定的 responseMessageId 与首帧之后新出现的助手消息才可被认领。
    if !effective_pre_poll_ok && got_poll_snapshot {
      if !captured_fallback_baseline {
        for m in messages.values() {
          if expected_response_id == Some(m.id.as_str()) {
            fallback_allowed_ids.insert(m.id.clone());
          } else if !dynamic_before_ids.contains(&m.id) {
            dynamic_before_ids.insert(m.id.clone());
          }
        }
        captured_fallback_baseline = true;
      } else {
        for m in messages.values() {
          if !dynamic_before_ids.contains(&m.id) && is_hark_assistant_role(&m.role) {
            fallback_allowed_ids.insert(m.id.clone());
          }
        }
      }
      if !fallback_allowed_ids.is_empty() {
        effective_pre_poll_ok = true;
      }
    }

    // v39.7.4：记录本轮新助手消息的快照签名（在基线更新之后计算，确保排除全部旧消息）——
    // 只有本轮新消息的正文长度 / 附件数量变化才重置静默计时，7 秒静默必落 Done。
    let progress_sig = hark_messages_progress_sig(&messages, before_ids, &dynamic_before_ids);
    if progress_sig != last_progress_sig {
      last_progress_sig = progress_sig;
      last_progress_at = Instant::now();
    }

    let allow_unchanged = started_at.elapsed() >= Duration::from_secs(15);
    let guard = pre_texts
      .as_ref()
      .map(|pt| (pt, &mut saw_change, allow_unchanged));
    let prev_emitted_len = last_emitted.len();
    if let Some(outcome) = evaluate_hark_poll_state_inner(
      &messages,
      &dynamic_before_ids,
      &mut last_emitted,
      &progress_tx,
      &mut idle_deadline,
      hard_deadline,
      guard,
      expected_response_id,
      effective_pre_poll_ok,
    ) {
      match outcome {
        HarkPollDecision::NeedsApproval(partial_text, approval) => {
          return ProtocolOutcome::NeedsApproval {
            partial_text,
            thread_url: Some(format!("https://app.hark.com/chat/{cid}")),
            approval,
          };
        }
        HarkPollDecision::Error(msg) => return ProtocolOutcome::FallbackWebView(msg),
        HarkPollDecision::Complete(text, media_items) => {
          let cur_media_len = media_items.len();
          if last_emitted.len() != prev_emitted_len || cur_media_len != prev_media_len {
            settled_polls = 0;
          } else {
            settled_polls = settled_polls.saturating_add(1);
          }
          prev_media_len = cur_media_len;
          let is_very_short_early = text.chars().count() <= 80
            && media_items.is_empty()
            && started_at.elapsed() < Duration::from_secs(15);
          let required_polls: u8 = if is_very_short_early { 7 } else { 3 };
          if settled_polls >= required_polls {
            let media = resolve_hark_media_items(client, proxy_url, cookie_header, &media_items).await;
            return ProtocolOutcome::Ok(ProtocolReply {
              text,
              media,
              thread_url: Some(format!("https://app.hark.com/chat/{cid}")),
            });
          }
        }
      }
    } else {
      settled_polls = 0;
      prev_media_len = 0;
    }

    // v39.7.3：本轮已收到非空回复正文（审批恢复时旧正文不算），且连续静默无新文本 / 无状态变化
    // 达到 HARK_SILENT_COMPLETE_SECS → 正常完成并返回 Ok(reply) 落定 Done，不再无限续期 idle_deadline。
    if last_progress_at.elapsed() >= Duration::from_secs(HARK_SILENT_COMPLETE_SECS) {
      let mut fresh_parts: Vec<String> = Vec::new();
      let mut all_media_items: Vec<Value> = Vec::new();
      for m in messages.values() {
        if before_ids.contains(&m.id) || dynamic_before_ids.contains(&m.id) {
          continue;
        }
        if !is_hark_assistant_role(&m.role) {
          continue;
        }
        let eff = hark_msg_effective_content(m);
        let t = eff.trim();
        if !t.is_empty() && !fresh_parts.iter().any(|existing| existing == t) {
          if let Some(pt) = pre_texts.as_ref() {
            if pt.get(&m.id).is_some_and(|old| old.trim() == t) {
              continue;
            }
          }
          fresh_parts.push(t.to_string());
          all_media_items.extend(m.artifacts.iter().cloned());
          all_media_items.extend(m.attachments.iter().cloned());
        }
      }
      let fresh_text = fresh_parts.join("\n\n");
      if !fresh_text.trim().is_empty() {
        let media = resolve_hark_media_items(client, proxy_url, cookie_header, &all_media_items).await;
        eprintln!(
          "[hark] silent-complete after reply settled cid={cid} quiet={}s text_len={} media={}",
          last_progress_at.elapsed().as_secs(),
          fresh_text.chars().count(),
          media.len()
        );
        return ProtocolOutcome::Ok(ProtocolReply {
          text: fresh_text,
          media,
          thread_url: Some(format!("https://app.hark.com/chat/{cid}")),
        });
      }
    }

    // v39.6.3：轮询降频（流式约 500ms，无输出 800–1200ms），减少 429 压力
    let sleep_ms = if !last_emitted.is_empty() {
      crate::protocol_client::jitter_around_ms(500, 100)
    } else {
      crate::protocol_client::jitter_around_ms(1000, 200)
    };
    tokio::time::sleep(Duration::from_millis(sleep_ms)).await;
  }

  // v39.7.1：严格区分「真断网 / 报错」与「对方静默无回复」——
  // 只要期间出现过轮询错误（consecutive_poll_errors > 0），或仍本轮新消息处于流式 / running|pending|queued|generating|searching|processing
  // → 返回 FallbackWebView；仅在全程无轮询报错 + 没吐字 + 无运行中任务时才落「已送达无回复」（收到，主人）。
  // v39.7.2：still_running 只检查「本轮发送之后新出现」的助手消息——排除 before_ids / dynamic_before_ids 里的历史老消息，
  // 彻底杜绝旧气泡残留的 running/streaming 误杀成 FallbackWebView。
  let still_running = messages.values().any(|m| {
    if dynamic_before_ids.contains(&m.id) || before_ids.contains(&m.id) {
      return false;
    }
    if !is_hark_assistant_role(&m.role) {
      return false;
    }
    let low = m.job_status.to_ascii_lowercase();
    m.is_streaming
      || matches!(
        low.as_str(),
        "running" | "pending" | "queued" | "generating" | "searching" | "processing"
      )
  });
  if consecutive_poll_errors > 0 || still_running {
    eprintln!(
      "[hark] poll timeout after send cid={cid} poll_errors={consecutive_poll_errors} still_running={still_running} -> fallback"
    );
    return ProtocolOutcome::FallbackWebView(
      "Hark 协议拉取回复超时，请稍后重试或切回网页会话".to_string(),
    );
  }
  // v39.7：发送已成功（send_ok=true 后才进入本函数）但等待/拉取回复超时或为空 → 已送达无回复，落「收到，主人」。
  eprintln!("[hark] poll timeout after send cid={cid}; marking delivered-no-reply");
  crate::protocol_client::delivered_no_reply(Some(format!("https://app.hark.com/chat/{cid}")))
}

/// v39.7.5：发消息后 +30s / +90s 静默补拉用的轻量回拉——单次 poll 主会话帧，返回全部非空消息
/// (remote_id, role, text, created_at_ms)。只读、不发送任何内容、不打扰会话；失败一律返回默认空结果由调用方静默忽略。
/// V1.1.23（第 2 项）：同时透传用户自己发的消息（role = "user"）与助手回复（role = "assistant"），
/// 网页/他端发出的用户气泡（如「下载的可以」）不再丢失；提问在前、回复在后由时间戳 + 首次出现顺序保证。
pub async fn fetch_recent_messages_with_roles(
  proxy_url: Option<&url::Url>,
  cookie_header: &str,
  thread_url: Option<&str>,
  timezone: Option<&str>,
) -> ProtocolOutcome<Vec<(String, String, String, u64)>> {
  if cookie_header.trim().is_empty() {
    return ProtocolOutcome::NeedsAuth("缺少 Hark 登录 Cookie".to_string());
  }
  let mut client = match build_protocol_http_client(proxy_url, 25) {
    Ok(c) => c,
    Err(e) => return ProtocolOutcome::FallbackWebView(e),
  };
  let tz: Option<&str> = timezone.map(str::trim).filter(|s| !s.is_empty());
  let cid = if let Some(c) = thread_url.and_then(parse_hark_cid_from_thread_url) {
    c
  } else {
    match fetch_main_hark_conversation(&mut client, proxy_url, cookie_header, tz).await {
      ProtocolOutcome::Ok(c) => c,
      ProtocolOutcome::NeedsAuth(m) => return ProtocolOutcome::NeedsAuth(m),
      ProtocolOutcome::FallbackWebView(m) => return ProtocolOutcome::FallbackWebView(m),
      ProtocolOutcome::NeedsApproval { .. } => unreachable!(),
    }
  };
  let manager_id = Uuid::new_v4().hyphenated().to_string();
  let ignored_ids: HashSet<String> = HashSet::new();
  let mut messages: HashMap<String, HarkMsgState> = HashMap::new();
  for attempt in 0..2 {
    if attempt > 0 {
      tokio::time::sleep(Duration::from_millis(600)).await;
    }
    match poll_hark_once_with_retry(&mut client, proxy_url, cookie_header, &cid, &manager_id).await {
      Ok(Some(poll_json)) => {
        if let Some(frames) = poll_json.get("frames").and_then(|v| v.as_array()) {
          for fr in frames {
            if let Some(raw_str) = fr.as_str() {
              apply_hark_frame_with_ctx(raw_str, &cid, &ignored_ids, &mut messages);
            } else if fr.is_object() {
              apply_hark_frame_val_with_ctx(fr, &cid, &ignored_ids, &mut messages);
            }
          }
        }
        break;
      }
      Ok(None) => {
        if attempt == 1 {
          break;
        }
      }
      Err(err) => {
        if let Some(msg) = err.strip_prefix("NEEDS_AUTH:") {
          return ProtocolOutcome::NeedsAuth(msg.to_string());
        }
        if attempt == 1 {
          return ProtocolOutcome::FallbackWebView(err);
        }
      }
    }
  }
  // V1.1.4：返回真实 created_at_ms，并按 (created_at_ms, 首次出现顺序 first_seen_order) 稳定升序排序；
  // 绝不按 id 字典序排（那是「拉取时间线错乱」的根因）。
  // V1.1.23（第 2 项）：用户消息（user / human）与助手消息一并返回，真实 role 透传。
  let mut out: Vec<(String, String, String, u64, u64)> = messages
    .values()
    .filter_map(|m| {
      let role = if is_hark_assistant_role(&m.role) {
        "assistant"
      } else if is_hark_user_role(&m.role) {
        "user"
      } else {
        return None;
      };
      let eff = hark_msg_effective_content(m);
      let t = eff.trim();
      if t.is_empty() {
        None
      } else {
        Some((
          m.id.clone(),
          role.to_string(),
          t.to_string(),
          m.created_at_ms,
          m.first_seen_order,
        ))
      }
    })
    .collect();
  out.sort_by(|a, b| a.3.cmp(&b.3).then(a.4.cmp(&b.4)).then_with(|| a.0.cmp(&b.0)));
  let out: Vec<(String, String, String, u64)> = out
    .into_iter()
    .map(|(id, role, text, ts, _)| (id, role, text, ts))
    .collect();
  ProtocolOutcome::Ok(out)
}

/// V1.1.23（第 2 项）：Hark 用户角色识别（user / human / me）。
fn is_hark_user_role(role: &str) -> bool {
  let r = role.trim().to_ascii_lowercase();
  matches!(r.as_str(), "user" | "human" | "me")
}

/// 兼容旧调用：只要助手消息。
#[allow(dead_code)]
pub async fn fetch_recent_assistant_messages(
  proxy_url: Option<&url::Url>,
  cookie_header: &str,
  thread_url: Option<&str>,
  timezone: Option<&str>,
) -> ProtocolOutcome<Vec<(String, String, u64)>> {
  match fetch_recent_messages_with_roles(proxy_url, cookie_header, thread_url, timezone).await {
    ProtocolOutcome::Ok(list) => ProtocolOutcome::Ok(
      list
        .into_iter()
        .filter(|(_, role, _, _)| role == "assistant")
        .map(|(id, _, text, ts)| (id, text, ts))
        .collect(),
    ),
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

pub async fn send_and_poll_reply(
  proxy_url: Option<&url::Url>,
  cookie_header: &str,
  timezone: Option<&str>,
  prompt: &str,
  attachments: &[DirectUploadAttachment],
  bound_thread_url: Option<&str>,
  progress_tx: Option<tokio::sync::mpsc::UnboundedSender<String>>,
  checkpoint: Option<SubmissionCheckpoint<'_, bool>>,
) -> ProtocolOutcome<ProtocolReply> {
  if cookie_header.trim().is_empty() {
    return ProtocolOutcome::NeedsAuth("缺少 Hark 登录 Cookie".to_string());
  }
  let mut client = match build_protocol_http_client(proxy_url, 60) {
    Ok(c) => c,
    Err(e) => return ProtocolOutcome::FallbackWebView(e),
  };
  // v35.2（P1）：去掉 "Asia/Shanghai" 硬编码兜底——账号没有时区时这几处请求一律省略时区参数/字段，
  // 绝不向平台伪造中国时区（海外代理出口 + 中国时区是明显的不一致信号）。
  let tz: Option<&str> = timezone.map(str::trim).filter(|s| !s.is_empty());

  let bound_cid = bound_thread_url.and_then(parse_hark_cid_from_thread_url);
  let mut cid = if let Some(ref c) = bound_cid {
    c.clone()
  } else {
    match fetch_main_hark_conversation(&mut client, proxy_url, cookie_header, tz).await {
      ProtocolOutcome::Ok(c) => c,
      ProtocolOutcome::NeedsAuth(m) => return ProtocolOutcome::NeedsAuth(m),
      ProtocolOutcome::FallbackWebView(m) => return ProtocolOutcome::FallbackWebView(m),
      ProtocolOutcome::NeedsApproval { .. } => unreachable!(),
    }
  };

  // v34：取主会话 → 预拉取 → 上传附件 → 发送 各步之间插 100–400ms 随机微停顿
  crate::protocol_client::step_jitter().await;
  let mut messages: HashMap<String, HarkMsgState> = HashMap::new();
  let mut before_ids: HashSet<String> = HashSet::new();
  let ignored_ids = HashSet::new();
  let manager_id = Uuid::new_v4().hyphenated().to_string();

  let mut pre_poll_ok = false;
  let pre_poll_backoffs_ms = [0u64, 500u64, 1000u64];
  for delay_ms in pre_poll_backoffs_ms {
    if delay_ms > 0 {
      tokio::time::sleep(Duration::from_millis(delay_ms)).await;
    }
    match poll_hark_once_with_retry(&mut client, proxy_url, cookie_header, &cid, &manager_id).await {
      Ok(Some(pre_json)) => {
        if let Some(frames) = pre_json.get("frames").and_then(|v| v.as_array()) {
          for fr in frames {
            if let Some(raw_str) = fr.as_str() {
              apply_hark_frame_with_ctx(raw_str, &cid, &ignored_ids, &mut messages);
            } else if fr.is_object() {
              apply_hark_frame_val_with_ctx(fr, &cid, &ignored_ids, &mut messages);
            }
          }
        }
        for id in messages.keys() {
          before_ids.insert(id.clone());
        }
        pre_poll_ok = true;
        break;
      }
      Ok(None) => {}
      Err(err) => {
        if let Some(msg) = err.strip_prefix("NEEDS_AUTH:") {
          return ProtocolOutcome::NeedsAuth(msg.to_string());
        }
        if let Some(msg) = err.strip_prefix("BLOCKED:") {
          return ProtocolOutcome::FallbackWebView(msg.to_string());
        }
      }
    }
  }

  let mut used_bound = bound_cid.is_some();
  let mut response_message_id = Uuid::new_v4().hyphenated().to_string();
  let mut send_ok = false;
  let mut last_send_err = String::new();

  for attempt in 0..2 {
    if attempt > 0 {
      if !used_bound {
        break;
      }
      cid = match fetch_main_hark_conversation(&mut client, proxy_url, cookie_header, tz).await {
        ProtocolOutcome::Ok(c) => c,
        ProtocolOutcome::NeedsAuth(m) => return ProtocolOutcome::NeedsAuth(m),
        ProtocolOutcome::FallbackWebView(m) => return ProtocolOutcome::FallbackWebView(m),
        ProtocolOutcome::NeedsApproval { .. } => unreachable!(),
      };
      used_bound = false;
      response_message_id = Uuid::new_v4().hyphenated().to_string();
      messages.clear();
      before_ids.clear();
      pre_poll_ok = false;
      if let Ok(Some(pre_json)) =
        poll_hark_once_with_retry(&mut client, proxy_url, cookie_header, &cid, &manager_id).await
      {
        if let Some(frames) = pre_json.get("frames").and_then(|v| v.as_array()) {
          for fr in frames {
            if let Some(raw_str) = fr.as_str() {
              apply_hark_frame_with_ctx(raw_str, &cid, &ignored_ids, &mut messages);
            } else if fr.is_object() {
              apply_hark_frame_val_with_ctx(fr, &cid, &ignored_ids, &mut messages);
            }
          }
        }
        for id in messages.keys() {
          before_ids.insert(id.clone());
        }
        pre_poll_ok = true;
      }
    }

    crate::protocol_client::step_jitter().await;
    let uploaded_atts = if attachments.is_empty() {
      Vec::new()
    } else {
      match upload_hark_attachments(&client, cookie_header, &cid, attachments).await {
        Ok(list) => list,
        Err(e) => {
          if let Some(rest) = e.strip_prefix("NEEDS_AUTH:") {
            return ProtocolOutcome::NeedsAuth(rest.to_string());
          }
          return ProtocolOutcome::FallbackWebView(e);
        }
      }
    };

    crate::protocol_client::step_jitter().await;
    let idempotency_key = Uuid::new_v4().hyphenated().to_string();
    let mut send_body = serde_json::json!({
      "conversationId": cid,
      "message": prompt,
      "idempotencyKey": idempotency_key,
      "responseMessageId": response_message_id,
    });
    // v35.2（P1）：只有账号确实配置了时区才发送 timezone 字段。
    if let Some(tz) = tz {
      send_body["timezone"] = Value::String(tz.to_string());
    }
    if !uploaded_atts.is_empty() {
      send_body["attachments"] = Value::Array(uploaded_atts);
    }

    if let Some(checkpoint) = checkpoint {
      if let Err(error) = checkpoint(true).await {
        return ProtocolOutcome::FallbackWebView(error);
      }
    }
    let send_url = format!("{HARK_API_BASE}/messages/send");
    let send_resp = match client
      .post(&send_url)
      .query(&[("cid", cid.as_str())])
      .headers(hark_headers(cookie_header))
      .json(&send_body)
      .send()
      .await
    {
      Ok(r) => r,
      Err(first_err) if crate::protocol_client::is_retryable_transport_or_tls_error(&first_err) => {
        crate::protocol_client::evict_protocol_http_client(proxy_url);
        crate::protocol_client::jitter_sleep(120, 360).await;
        match crate::protocol_client::build_fresh_http1_protocol_client(proxy_url, 60) {
          Ok(fresh) => {
            client = fresh.clone();
            match fresh
              .post(&send_url)
              .query(&[("cid", cid.as_str())])
              .headers(hark_headers(cookie_header))
              .json(&send_body)
              .send()
              .await
            {
              Ok(r) => r,
              Err(e) => {
                return ProtocolOutcome::FallbackWebView(format!(
                  "Hark 发送请求失败: {}",
                  crate::protocol_client::format_reqwest_error(&e)
                ));
              }
            }
          }
          Err(_) => {
            return ProtocolOutcome::FallbackWebView(format!(
              "Hark 发送请求失败: {}",
              crate::protocol_client::format_reqwest_error(&first_err)
            ));
          }
        }
      }
      Err(e) => {
        return ProtocolOutcome::FallbackWebView(format!(
          "Hark 发送请求失败: {}",
          crate::protocol_client::format_reqwest_error(&e)
        ));
      }
    };
    let mut status = send_resp.status().as_u16();
    let send_resp_headers = send_resp.headers().clone();
    let mut browser_resp: Option<crate::protocol_client::BrowserFetchResponse> = None;
    if status == 401 || status == 403 {
      let send_full = hark_full_url(&send_url, &[("cid", cid.as_str())]);
      if let Ok(body_bytes) = serde_json::to_vec(&send_body) {
        if let Ok(fb) = crate::protocol_client::browser_fetch_fallback(
          cookie_header,
          "POST",
          &send_full,
          &hark_headers(cookie_header),
          Some(&body_bytes),
        )
        .await
        {
          status = fb.status;
          browser_resp = Some(fb);
        }
      }
    }
    if matches!(status, 400 | 401 | 403 | 404 | 422 | 429) {
      if let Some(checkpoint) = checkpoint {
        if let Err(error) = checkpoint(false).await {
          return ProtocolOutcome::FallbackWebView(error);
        }
      }
    }
    if status == 401 {
      return ProtocolOutcome::NeedsAuth("Hark 登录已过期".to_string());
    }
    if status == 403 {
      let msg = match browser_resp.as_ref() {
        Some(fb) => {
          let body_str = fb.text_lossy();
          hark_403_message(&fb.headers, &body_str)
        }
        None => {
          let body_text = send_resp.text().await.unwrap_or_default();
          hark_403_message(&send_resp_headers, &body_text)
        }
      };
      return ProtocolOutcome::FallbackWebView(msg);
    }
    if (200..300).contains(&status) {
      send_ok = true;
      break;
    }
    let body_snip: String = match browser_resp.as_ref() {
      Some(fb) => fb.text_lossy().chars().take(180).collect(),
      None => send_resp
        .text()
        .await
        .unwrap_or_default()
        .chars()
        .take(180)
        .collect(),
    };
    last_send_err = if body_snip.is_empty() {
      format!("Hark 发送返回 HTTP {status}")
    } else {
      format!("Hark 发送返回 HTTP {status}: {body_snip}")
    };
    if !(used_bound && matches!(status, 400 | 404 | 422)) {
      break;
    }
  }

  if !send_ok {
    return ProtocolOutcome::FallbackWebView(last_send_err);
  }

  poll_hark_reply(
    &mut client,
    proxy_url,
    cookie_header,
    &cid,
    &manager_id,
    &before_ids,
    messages,
    &ignored_ids,
    None,
    Some(response_message_id.as_str()),
    pre_poll_ok,
    progress_tx,
  )
  .await
}

pub async fn resolve_approval_and_resume(
  proxy_url: Option<&url::Url>,
  cookie_header: &str,
  conversation_id: &str,
  dispatch_id: &str,
  request_id: &str,
  decision_value: &str,
  progress_tx: Option<tokio::sync::mpsc::UnboundedSender<String>>,
) -> ProtocolOutcome<ProtocolReply> {
  resolve_approval_and_resume_with_ignored(
    proxy_url,
    cookie_header,
    conversation_id,
    dispatch_id,
    request_id,
    decision_value,
    None,
    progress_tx,
  )
  .await
}

#[allow(clippy::too_many_arguments)]
pub async fn resolve_approval_and_resume_with_ignored(
  proxy_url: Option<&url::Url>,
  cookie_header: &str,
  conversation_id: &str,
  dispatch_id: &str,
  request_id: &str,
  decision_value: &str,
  extra_ignored_ids: Option<&HashSet<String>>,
  progress_tx: Option<tokio::sync::mpsc::UnboundedSender<String>>,
) -> ProtocolOutcome<ProtocolReply> {
  if cookie_header.trim().is_empty() {
    return ProtocolOutcome::NeedsAuth("缺少 Hark 登录 Cookie".to_string());
  }
  let cid = conversation_id.trim();
  if cid.is_empty() {
    return ProtocolOutcome::FallbackWebView("Hark 审批缺少会话 ID，请切回网页端处理".to_string());
  }
  let mut client = match build_protocol_http_client(proxy_url, 35) {
    Ok(c) => c,
    Err(e) => return ProtocolOutcome::FallbackWebView(e),
  };

  let mut ignored_ids = extra_ignored_ids.cloned().unwrap_or_default();
  if !request_id.trim().is_empty() {
    ignored_ids.insert(request_id.trim().to_string());
  }
  let mut messages: HashMap<String, HarkMsgState> = HashMap::new();
  let mut before_ids: HashSet<String> = HashSet::new();
  let mut pre_texts: HashMap<String, String> = HashMap::new();
  let mut latest_assistant_id: Option<String> = None;
  let manager_id = Uuid::new_v4().hyphenated().to_string();

  if let Ok(pre_resp) = client
    .get(format!("{HARK_API_BASE}/sync/poll"))
    .query(&[
      ("conversationId", cid),
      ("manager", manager_id.as_str()),
      ("v", "2"),
      ("mode", "in_tab"),
      ("dial", "initial"),
      ("first", "1"),
    ])
    .headers(hark_headers(cookie_header))
    .send()
    .await
  {
    if pre_resp.status().is_success() {
      if let Ok(pre_json) = pre_resp.json::<Value>().await {
        if let Some(frames) = pre_json.get("frames").and_then(|v| v.as_array()) {
          for fr in frames {
            if let Some(raw_str) = fr.as_str() {
              apply_hark_frame_with_ctx(raw_str, cid, &ignored_ids, &mut messages);
            } else if fr.is_object() {
              apply_hark_frame_val_with_ctx(fr, cid, &ignored_ids, &mut messages);
            }
            if let Ok(val) = fr
              .as_str()
              .map(serde_json::from_str::<Value>)
              .transpose()
            {
              let v = val.as_ref().unwrap_or(fr);
              let kind = v.get("type").and_then(|x| x.as_str()).unwrap_or("");
              if kind == "snapshot" {
                let data = v.get("data").unwrap_or(v);
                if let Some(arr) = data.get("messages").and_then(|m| m.as_array()) {
                  for item in arr.iter().rev() {
                    if item.get("role").and_then(|r| r.as_str()).is_some_and(is_hark_assistant_role) {
                      if let Some(id) = item.get("id").and_then(|x| x.as_str()) {
                        latest_assistant_id = Some(id.to_string());
                        break;
                      }
                    }
                  }
                }
              } else if kind == "patches" {
                if let Some(arr) = v
                  .get("data")
                  .and_then(|x| x.as_array())
                  .or_else(|| v.get("patches").and_then(|x| x.as_array()))
                {
                  for p in arr {
                    let msg_val = p.get("value").or_else(|| p.get("message"));
                    if let Some(mv) = msg_val {
                      if mv.get("role").and_then(|r| r.as_str()).is_some_and(is_hark_assistant_role) {
                        if let Some(id) = p
                          .get("id")
                          .or_else(|| p.get("messageId"))
                          .or_else(|| mv.get("id"))
                          .and_then(|x| x.as_str())
                        {
                          latest_assistant_id = Some(id.to_string());
                        }
                      }
                    }
                  }
                }
              }
            }
          }
        }
        for (id, m) in &messages {
          if is_hark_assistant_role(&m.role) {
            pre_texts.insert(id.clone(), hark_msg_effective_content(m));
          }
          let low = m.job_status.to_ascii_lowercase();
          let is_active = m.is_streaming
            || m.pending_approval.is_some()
            || matches!(
              low.as_str(),
              "running"
                | "pending"
                | "queued"
                | "generating"
                | "searching"
                | "processing"
                | "waiting_approval"
                | "requires_action"
                | "pending_approval"
                | "awaiting_confirmation"
                | "waiting_confirmation"
                | "approval_required"
                | "needs_approval"
                | "requires_approval"
            );
          let is_latest = latest_assistant_id.as_deref() == Some(id.as_str());
          if !is_active && !is_latest {
            before_ids.insert(id.clone());
          }
        }
      }
    }
  }

  let submit_decision = |client: &reqwest::Client, val: &str| {
    let body = serde_json::json!({
      "conversationId": cid,
      "dispatchId": dispatch_id,
      "requestId": request_id,
      "type": "user_input",
      "value": val,
    });
    client
      .post(format!("{HARK_API_BASE}/messages/tool-response"))
      .headers(hark_headers(cookie_header))
      .json(&body)
      .send()
  };
  let mut resp = match submit_decision(&client, decision_value).await {
    Ok(r) => r,
    Err(e) => return ProtocolOutcome::FallbackWebView(format!("Hark 提交审批失败: {e}")),
  };
  let mut status = resp.status().as_u16();
  let resp_status_headers = resp.headers().clone();
  let dec_low = decision_value.trim().to_ascii_lowercase();
  let is_negative = dec_low.contains("deny")
    || dec_low.contains("reject")
    || dec_low.contains("cancel")
    || dec_low.contains("decline");
  if matches!(status, 400 | 422) && !is_negative && dec_low != "allow" && dec_low != "approve" {
    for fallback_val in ["allow", "approve"] {
      if let Ok(r2) = submit_decision(&client, fallback_val).await {
        status = r2.status().as_u16();
        resp = r2;
        if resp.status().is_success() || matches!(status, 404 | 409 | 410) {
          break;
        }
      }
    }
  }
  if status == 401 {
    return ProtocolOutcome::NeedsAuth("Hark 登录已过期".to_string());
  }
  let mut browser_ok = false;
  if status == 403 {
    let body = serde_json::json!({
      "conversationId": cid,
      "dispatchId": dispatch_id,
      "requestId": request_id,
      "type": "user_input",
      "value": decision_value,
    });
    let tool_url = format!("{HARK_API_BASE}/messages/tool-response");
    let mut fb_opt: Option<crate::protocol_client::BrowserFetchResponse> = None;
    if let Ok(body_bytes) = serde_json::to_vec(&body) {
      fb_opt = crate::protocol_client::browser_fetch_fallback(
        cookie_header,
        "POST",
        &tool_url,
        &hark_headers(cookie_header),
        Some(&body_bytes),
      )
      .await
      .ok();
    }
    match fb_opt {
      Some(fb) if fb.status == 401 => {
        return ProtocolOutcome::NeedsAuth("Hark 登录已过期".to_string());
      }
      Some(fb) if fb.is_success() => {
        browser_ok = true;
      }
      Some(fb) => {
        let body_str = fb.text_lossy();
        return ProtocolOutcome::FallbackWebView(hark_403_message(&fb.headers, &body_str));
      }
      None => {
        let body_str = resp.text().await.unwrap_or_default();
        return ProtocolOutcome::FallbackWebView(hark_403_message(&resp_status_headers, &body_str));
      }
    }
  }
  if !browser_ok && !resp.status().is_success() && !matches!(status, 404 | 409 | 410) {
    let snip: String = resp.text().await.unwrap_or_default().chars().take(160).collect();
    return ProtocolOutcome::FallbackWebView(if snip.is_empty() {
      format!("Hark 审批提交返回 HTTP {status}")
    } else {
      format!("Hark 审批提交返回 HTTP {status}: {snip}")
    });
  }

  for m in messages.values_mut() {
    if m
      .pending_approval
      .as_ref()
      .is_some_and(|pa| ignored_ids.contains(&pa.approval_id))
    {
      m.pending_approval = None;
    }
    let low = m.job_status.to_ascii_lowercase();
    if matches!(
      low.as_str(),
      "waiting_approval"
        | "requires_action"
        | "pending_approval"
        | "awaiting_confirmation"
        | "waiting_confirmation"
        | "approval_required"
        | "needs_approval"
        | "requires_approval"
    ) {
      m.job_status.clear();
      m.error = None;
    }
  }

  poll_hark_reply(
    &mut client,
    proxy_url,
    cookie_header,
    cid,
    &manager_id,
    &before_ids,
    messages,
    &ignored_ids,
    Some(pre_texts),
    None,
    true,
    progress_tx,
  )
  .await
}

enum HarkPollDecision {
  NeedsApproval(String, DirectApprovalRequest),
  Error(String),
  Complete(String, Vec<Value>),
}

#[cfg(test)]
fn evaluate_hark_poll_state(
  messages: &HashMap<String, HarkMsgState>,
  before_ids: &HashSet<String>,
  last_emitted: &mut String,
  progress_tx: &Option<tokio::sync::mpsc::UnboundedSender<String>>,
  idle_deadline: &mut Instant,
  hard_deadline: Instant,
) -> Option<HarkPollDecision> {
  evaluate_hark_poll_state_inner(
    messages,
    before_ids,
    last_emitted,
    progress_tx,
    idle_deadline,
    hard_deadline,
    None,
    None,
    true,
  )
}

fn evaluate_hark_poll_state_inner(
  messages: &HashMap<String, HarkMsgState>,
  before_ids: &HashSet<String>,
  last_emitted: &mut String,
  progress_tx: &Option<tokio::sync::mpsc::UnboundedSender<String>>,
  idle_deadline: &mut Instant,
  hard_deadline: Instant,
  resume_guard: Option<(&HashMap<String, String>, &mut bool, bool)>,
  expected_response_id: Option<&str>,
  pre_poll_ok: bool,
) -> Option<HarkPollDecision> {
  let exp_order = if !pre_poll_ok {
    expected_response_id
      .and_then(|exp| messages.get(exp))
      .map(|m| m.first_seen_order)
  } else {
    None
  };
  let raw_candidates: Vec<&HarkMsgState> = messages
    .values()
    .filter(|m| {
      if !is_hark_assistant_role(&m.role) || before_ids.contains(&m.id) {
        return false;
      }
      if !pre_poll_ok {
        return expected_response_id.is_some_and(|exp| m.id == exp)
          || exp_order.is_some_and(|ord| m.first_seen_order > ord);
      }
      true
    })
    .collect();

  if raw_candidates.is_empty() {
    return None;
  }

  let mut new_assistant: Vec<&HarkMsgState> = if let Some((pre_texts, _, _)) = resume_guard.as_ref() {
    let brand_new: Vec<&HarkMsgState> = raw_candidates
      .iter()
      .copied()
      .filter(|m| !pre_texts.contains_key(&m.id))
      .collect();
    if !brand_new.is_empty() {
      brand_new
    } else {
      raw_candidates
    }
  } else {
    raw_candidates
  };
  new_assistant.sort_by(|a, b| {
    a.first_seen_order
      .cmp(&b.first_seen_order)
      .then_with(|| a.id.cmp(&b.id))
  });

  let effective_of: HashMap<&str, String> = new_assistant
    .iter()
    .map(|m| (m.id.as_str(), hark_msg_effective_content(m)))
    .collect();
  let combined_text: String = {
    // V1.1.13：叠挂面板卡片后的有效正文；若后一段包含前一段（更完整），替换旧段，严防同一张卡片重复出现
    let mut parts: Vec<String> = Vec::new();
    for m in &new_assistant {
      let eff = effective_of.get(m.id.as_str()).cloned().unwrap_or_default();
      let t = eff.trim();
      if t.is_empty() {
        continue;
      }
      if parts.iter().any(|existing| existing == t || existing.contains(t)) {
        continue;
      }
      parts.retain(|existing| !t.contains(existing.as_str()));
      parts.push(t.to_string());
    }
    parts.join("\n\n")
  };

  let best_payload = new_assistant
    .iter()
    .filter(|m| {
      !effective_of
        .get(m.id.as_str())
        .is_none_or(|t| t.trim().is_empty())
        || !m.artifacts.is_empty()
        || !m.attachments.is_empty()
    })
    .max_by_key(|m| {
      (
        effective_of.get(m.id.as_str()).map(|t| t.len()).unwrap_or(0),
        m.artifacts.len() + m.attachments.len(),
      )
    });

  let any_active = new_assistant.iter().any(|m| {
    let low = m.job_status.to_ascii_lowercase();
    m.is_streaming
      || matches!(
        low.as_str(),
        "running" | "pending" | "queued" | "generating" | "searching" | "processing"
      )
  });

  let defer_old_status = if let Some((pre_texts, saw_change, allow_unchanged)) = resume_guard {
    if any_active
      || new_assistant
        .iter()
        .any(|m| {
          pre_texts
            .get(&m.id)
            .is_none_or(|old| old != effective_of.get(m.id.as_str()).map(String::as_str).unwrap_or(""))
        })
    {
      *saw_change = true;
    }
    (!*saw_change && !allow_unchanged, Some(pre_texts))
  } else {
    (false, None)
  };

  for m in &new_assistant {
    if let Some(ref req) = m.pending_approval {
      let partial = if !combined_text.is_empty() {
        combined_text.clone()
      } else {
        best_payload
          .map(|b| effective_of.get(b.id.as_str()).cloned().unwrap_or_default())
          .unwrap_or_default()
      };
      return Some(HarkPollDecision::NeedsApproval(partial, req.clone()));
    }
    let low = m.job_status.to_ascii_lowercase();
    if matches!(
      low.as_str(),
      "waiting_approval"
        | "requires_action"
        | "pending_approval"
        | "awaiting_confirmation"
        | "waiting_confirmation"
        | "approval_required"
        | "needs_approval"
        | "requires_approval"
    ) {
      if defer_old_status.0 && defer_old_status.1.is_some_and(|pt| pt.contains_key(&m.id)) {
        continue;
      }
      return Some(HarkPollDecision::Error(
        m.error
          .clone()
          .unwrap_or_else(|| "Hark 当前操作需要授权或交互确认，请切回「网页端」处理".to_string()),
      ));
    }
    if matches!(low.as_str(), "failed" | "error" | "cancelled") || m.error.is_some() {
      return Some(HarkPollDecision::Error(
        m.error.clone().unwrap_or_else(|| format!("Hark 任务状态异常: {}", m.job_status)),
      ));
    }
  }

  if !any_active && defer_old_status.0 {
    return None;
  }

  if best_payload.is_some() {
    if !combined_text.trim().is_empty() && combined_text != *last_emitted {
      *last_emitted = combined_text.clone();
      if let Some(ref tx) = progress_tx {
        let _ = tx.send(combined_text.clone());
      }
      *idle_deadline = (Instant::now() + Duration::from_secs(75)).min(hard_deadline);
    } else if any_active {
      *idle_deadline = (Instant::now() + Duration::from_secs(60)).min(hard_deadline);
    }

    if !any_active {
      let mut all_media_items = Vec::new();
      for m in &new_assistant {
        all_media_items.extend(m.artifacts.iter().cloned());
        all_media_items.extend(m.attachments.iter().cloned());
      }
      return Some(HarkPollDecision::Complete(combined_text, all_media_items));
    }
  } else if any_active {
    *idle_deadline = (Instant::now() + Duration::from_secs(60)).min(hard_deadline);
  }

  None
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HarkPkceStart {
  pub verifier: String,
  pub nonce: String,
}

#[derive(Debug, Clone)]
pub struct HarkSocialOAuthStart {
  pub browser_url: String,
  pub region: Option<String>,
  pub pkce: HarkPkceStart,
}

pub fn generate_hark_pkce() -> HarkPkceStart {
  use base64::Engine as _;
  use rand::RngCore as _;
  use sha2::Digest as _;

  let mut bytes = [0u8; 32];
  rand::thread_rng().fill_bytes(&mut bytes);
  let verifier = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
  let digest = sha2::Sha256::digest(verifier.as_bytes());
  let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest);
  HarkPkceStart {
    verifier,
    nonce: format!("pkce.{challenge}"),
  }
}

pub fn build_hark_callback_url(nonce: &str, loopback_port: Option<u16>) -> Result<String, String> {
  let mut cb = url::Url::parse("hark-desktop://sign-in")
    .map_err(|e| format!("构造 Hark 回调地址失败: {e}"))?;
  {
    let mut qp = cb.query_pairs_mut();
    qp.append_pair("nonce", nonce);
    if let Some(port) = loopback_port {
      qp.append_pair("loopback_port", &port.to_string());
    }
  }
  Ok(cb.to_string())
}

pub fn build_hark_expo_proxy_url(auth_url: &str, region: Option<&str>) -> Result<String, String> {
  let mut proxy = url::Url::parse("https://app.hark.com/api/auth/expo-authorization-proxy")
    .map_err(|e| format!("构造 Hark 授权代理地址失败: {e}"))?;
  {
    let mut qp = proxy.query_pairs_mut();
    qp.append_pair("authorizationURL", auth_url);
    if let Some(r) = region.map(str::trim).filter(|s| !s.is_empty()) {
      qp.append_pair("hark_region", r);
    }
  }
  Ok(proxy.to_string())
}

#[cfg(mobile)]
pub fn parse_hark_callback_url(callback_url: &str) -> Option<crate::platform::HarkOAuthCallbackPayload> {
  let parsed = url::Url::parse(callback_url.trim()).ok()?;
  if !parsed.scheme().eq_ignore_ascii_case("hark-desktop") {
    return None;
  }
  let mut payload = crate::platform::HarkOAuthCallbackPayload::default();
  for (k, v) in parsed.query_pairs() {
    let val = v.trim();
    if val.is_empty() {
      continue;
    }
    match k.as_ref() {
      "nonce" => payload.nonce = Some(val.to_string()),
      "code" => payload.code = Some(val.to_string()),
      "region" | "hark_region" => payload.region = Some(val.to_string()),
      "cookie" => payload.cookie = Some(val.to_string()),
      "error" | "error_description" if payload.error.is_none() => {
        payload.error = Some(val.to_string())
      }
      _ => {}
    }
  }
  if payload.code.is_none() && payload.cookie.is_none() && payload.error.is_none() {
    return None;
  }
  Some(payload)
}

pub async fn start_hark_desktop_oauth(
  proxy_url: Option<&url::Url>,
  provider: &str,
  loopback_port: Option<u16>,
) -> Result<HarkSocialOAuthStart, String> {
  let pkce = generate_hark_pkce();
  let cb = build_hark_callback_url(&pkce.nonce, loopback_port)?;
  let client = build_protocol_http_client(proxy_url, 20)?;
  let provider_clean = match provider.trim().to_ascii_lowercase().as_str() {
    "apple" => "apple",
    _ => "google",
  };
  let body = serde_json::json!({
    "provider": provider_clean,
    "callbackURL": cb,
    "errorCallbackURL": cb,
    "disableRedirect": true,
  });

  let resp = client
    .post(format!("{HARK_API_BASE}/auth/sign-in/social"))
    .header(reqwest::header::ORIGIN, "https://app.hark.com")
    .header(reqwest::header::REFERER, "https://app.hark.com/login")
    .json(&body)
    .send()
    .await
    .map_err(|e| format!("请求 Hark OAuth 启动接口失败: {e}"))?;

  let header_region = resp
    .headers()
    .get("x-hark-region")
    .and_then(|v| v.to_str().ok())
    .map(|s| s.trim().to_string())
    .filter(|s| !s.is_empty());
  let retry_after_secs = resp
    .headers()
    .get(reqwest::header::RETRY_AFTER)
    .and_then(|v| v.to_str().ok())
    .and_then(|s| s.trim().parse::<u64>().ok());
  let status = resp.status();
  let text = resp
    .text()
    .await
    .map_err(|e| format!("读取 Hark OAuth 启动响应失败: {e}"))?;
  if !status.is_success() {
    if status.as_u16() == 429 {
      let wait_hint = match retry_after_secs {
        Some(s) if s >= 60 => format!("，约需等待 {} 分钟，或更换该账号代理节点后重试", (s + 59) / 60),
        Some(s) => format!("，约需等待 {s} 秒，或更换该账号代理节点后重试"),
        None => "，请稍后或更换该账号代理节点后重试".to_string(),
      };
      return Err(format!("Hark 接口触发临时限流（HTTP 429{wait_hint}）"));
    }
    let msg = serde_json::from_str::<Value>(&text)
      .ok()
      .and_then(|v| v.get("message").and_then(|m| m.as_str()).map(ToString::to_string))
      .unwrap_or_else(|| format!("HTTP {}", status.as_u16()));
    return Err(format!("Hark OAuth 启动失败: {msg}"));
  }

  let parsed: Value =
    serde_json::from_str(&text).map_err(|_| "Hark OAuth 启动响应格式异常".to_string())?;
  let auth_url = parsed
    .get("url")
    .and_then(|v| v.as_str())
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .ok_or_else(|| "Hark OAuth 响应缺少授权地址".to_string())?;
  let region = header_region.or_else(|| Some("us".to_string()));
  let browser_url = build_hark_expo_proxy_url(auth_url, region.as_deref())?;
  Ok(HarkSocialOAuthStart {
    browser_url,
    region,
    pkce,
  })
}

fn push_set_cookie_string(raw_line: &str, out: &mut Vec<Value>, now_secs: i64) {
  let trimmed = raw_line.trim();
  if trimmed.is_empty() {
    return;
  }
  let mut parts = trimmed.split(';');
  let Some(kv) = parts.next().map(str::trim).filter(|s| !s.is_empty()) else {
    return;
  };
  let Some((name, value)) = kv.split_once('=') else {
    return;
  };
  let name = name.trim();
  if name.is_empty() {
    return;
  }

  let mut domain = "app.hark.com".to_string();
  let mut path = "/".to_string();
  let mut secure = name.starts_with("__Secure-") || name.starts_with("__Host-");
  let mut http_only = false;
  let mut same_site: Option<String> = None;
  let mut expiration_date: Option<i64> = None;

  for attr in parts {
    let attr = attr.trim();
    if attr.is_empty() {
      continue;
    }
    if attr.eq_ignore_ascii_case("secure") {
      secure = true;
      continue;
    }
    if attr.eq_ignore_ascii_case("httponly") {
      http_only = true;
      continue;
    }
    let Some((k, v)) = attr.split_once('=') else {
      continue;
    };
    let k = k.trim();
    let v = v.trim();
    if k.eq_ignore_ascii_case("domain") && !v.is_empty() {
      let clean = v.trim_start_matches('.');
      if !clean.is_empty() {
        domain = if name.starts_with("__Host-") {
          clean.to_string()
        } else {
          format!(".{clean}")
        };
      }
    } else if k.eq_ignore_ascii_case("path") && !v.is_empty() {
      path = v.to_string();
    } else if k.eq_ignore_ascii_case("samesite") && !v.is_empty() {
      same_site = Some(v.to_ascii_lowercase());
    } else if k.eq_ignore_ascii_case("max-age") {
      if let Ok(secs) = v.parse::<i64>() {
        if secs <= 0 {
          return;
        }
        expiration_date = Some(now_secs + secs);
      }
    }
  }

  let mut obj = serde_json::json!({
    "name": name,
    "value": value.trim(),
    "domain": domain,
    "path": path,
    "secure": secure,
    "httpOnly": http_only,
  });
  if let Some(ss) = same_site {
    obj["sameSite"] = Value::String(ss);
  }
  if let Some(exp) = expiration_date {
    obj["expirationDate"] = Value::Number(exp.into());
  }
  out.push(obj);
}

pub fn serialize_hark_redeemed_cookies(
  set_cookies: &[String],
  body_json: Option<&Value>,
  now_secs: i64,
) -> Result<String, String> {
  let mut items = Vec::new();
  for line in set_cookies {
    push_set_cookie_string(line, &mut items, now_secs);
  }
  if let Some(body) = body_json {
    if let Some(arr) = body.get("cookies").and_then(|v| v.as_array()) {
      for entry in arr {
        if let Some(s) = entry.as_str() {
          push_set_cookie_string(s, &mut items, now_secs);
        } else if entry.is_object() {
          items.push(entry.clone());
        }
      }
    } else if let Some(raw) = body
      .get("cookies")
      .or_else(|| body.get("cookie"))
      .and_then(|v| v.as_str())
    {
      for line in raw.lines() {
        push_set_cookie_string(line, &mut items, now_secs);
      }
    }
  }
  if items.is_empty() {
    return Err("Hark 授权兑换响应中未包含有效 Cookie".to_string());
  }
  serde_json::to_string(&items).map_err(|e| format!("序列化 Hark Cookie 失败: {e}"))
}

pub async fn redeem_hark_desktop_code(
  proxy_url: Option<&url::Url>,
  code: &str,
  verifier: &str,
  region: Option<&str>,
) -> Result<String, String> {
  let client = build_protocol_http_client(proxy_url, 20)?;
  let mut redeem_url = url::Url::parse(&format!("{HARK_API_BASE}/auth/desktop-sign-in/redeem"))
    .map_err(|e| format!("构造 Hark 兑换地址失败: {e}"))?;
  let clean_region = region.map(str::trim).filter(|s| !s.is_empty());
  if let Some(r) = clean_region {
    redeem_url.query_pairs_mut().append_pair("hark_region", r);
  }
  let mut req = client
    .post(redeem_url)
    .header(reqwest::header::ORIGIN, "https://app.hark.com")
    .header(reqwest::header::REFERER, "https://app.hark.com/login")
    .json(&serde_json::json!({
      "code": code,
      "verifier": verifier,
      "setCookies": true,
    }));
  if let Some(r) = clean_region {
    req = req.header("X-Hark-Region", r);
  }
  let resp = req
    .send()
    .await
    .map_err(|e| format!("请求 Hark 授权兑换接口失败: {e}"))?;

  let status = resp.status();
  let set_cookies: Vec<String> = resp
    .headers()
    .get_all(reqwest::header::SET_COOKIE)
    .iter()
    .filter_map(|v| v.to_str().ok().map(ToString::to_string))
    .collect();
  let text = resp
    .text()
    .await
    .map_err(|e| format!("读取 Hark 兑换响应失败: {e}"))?;
  let body_json = serde_json::from_str::<Value>(&text).ok();
  if !status.is_success() {
    let msg = body_json
      .as_ref()
      .and_then(|v| v.get("message").or_else(|| v.get("code")).and_then(|m| m.as_str()))
      .map(ToString::to_string)
      .unwrap_or_else(|| format!("HTTP {}", status.as_u16()));
    return Err(format!("Hark 授权兑换被拒绝: {msg}"));
  }

  let now_secs = std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .map(|d| d.as_secs() as i64)
    .unwrap_or(0);
  serialize_hark_redeemed_cookies(&set_cookies, body_json.as_ref(), now_secs)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn apply_hark_snapshot_and_patch_extracts_text_and_artifacts() {
    let mut map = HashMap::new();
    let snap = serde_json::json!({
      "type": "snapshot",
      "messages": [{
        "id": "m1",
        "role": "assistant",
        "content": "生成中",
        "isStreaming": true,
        "jobStatus": "running"
      }]
    })
    .to_string();
    apply_hark_frame(&snap, &mut map);
    assert_eq!(map.get("m1").unwrap().content, "生成中");

    let patch = serde_json::json!({
      "type": "patches",
      "patches": [{
        "op": "message_update",
        "id": "m1",
        "content": "已完成图片生成",
        "isStreaming": false,
        "jobStatus": "completed",
        "artifacts": [{
          "name": "output.png",
          "path": "/tmp/output.png",
          "downloadUrl": "/api/files/download/output.png",
          "mimeType": "image/png"
        }]
      }]
    })
    .to_string();
    apply_hark_frame(&patch, &mut map);
    let m = map.get("m1").unwrap();
    assert!(!m.is_streaming);
    assert_eq!(m.content, "已完成图片生成");
    assert_eq!(m.artifacts.len(), 1);
    assert_eq!(
      parse_hark_cid_from_thread_url("https://app.hark.com/chat/abc-123"),
      Some("abc-123".to_string())
    );
    assert_eq!(
      parse_hark_cid_from_thread_url("https://app.hark.com/?cid=xyz-789"),
      Some("xyz-789".to_string())
    );
    assert_eq!(parse_hark_cid_from_thread_url("https://app.hark.com/"), None);

    let mut split_msgs = HashMap::new();
    split_msgs.insert(
      "job-msg".to_string(),
      HarkMsgState {
        id: "job-msg".to_string(),
        role: "assistant".to_string(),
        content: String::new(),
        is_streaming: false,
        job_status: "completed".to_string(),
        error: None,
        artifacts: Vec::new(),
        attachments: Vec::new(),
        pending_approval: None,
        first_seen_order: 1,
        created_at_ms: 0,
        panel_cards: Vec::new(),
      },
    );
    split_msgs.insert(
      "text-msg".to_string(),
      HarkMsgState {
        id: "text-msg".to_string(),
        role: "assistant".to_string(),
        content: "OK".to_string(),
        is_streaming: false,
        job_status: String::new(),
        error: None,
        artifacts: Vec::new(),
        attachments: Vec::new(),
        pending_approval: None,
        first_seen_order: 2,
        created_at_ms: 0,
        panel_cards: Vec::new(),
      },
    );
    let mut emitted = String::new();
    let hard = Instant::now() + Duration::from_secs(60);
    let mut idle = hard;
    let res = evaluate_hark_poll_state(
      &split_msgs,
      &std::collections::HashSet::new(),
      &mut emitted,
      &None,
      &mut idle,
      hard,
    );
    assert!(matches!(res, Some(HarkPollDecision::Complete(ref txt, _)) if txt == "OK"));
  }

  #[test]
  fn hark_approval_frame_triggers_error_state() {
    let mut msgs = HashMap::new();
    let patch = r#"{
      "type": "patches",
      "patches": [
        { "op": "entry_add", "entry": "tool_approval", "id": "ap1" }
      ]
    }"#;
    apply_hark_frame(patch, &mut msgs);
    let mut emitted = String::new();
    let hard = Instant::now() + Duration::from_secs(60);
    let mut idle = hard;
    let res = evaluate_hark_poll_state(
      &msgs,
      &std::collections::HashSet::new(),
      &mut emitted,
      &None,
      &mut idle,
      hard,
    );
    assert!(matches!(res, Some(HarkPollDecision::Error(ref msg)) if msg.contains("网页端")));
  }

  #[cfg(any(desktop, test))]
  #[test]
  fn hark_desktop_oauth_pkce_and_cookie_serialization() {
    use base64::Engine as _;
    use sha2::Digest as _;

    let pkce = generate_hark_pkce();
    assert!(pkce.nonce.starts_with("pkce."));
    let expected_hash = base64::engine::general_purpose::URL_SAFE_NO_PAD
      .encode(sha2::Sha256::digest(pkce.verifier.as_bytes()));
    assert_eq!(pkce.nonce, format!("pkce.{expected_hash}"));

    let cb = build_hark_callback_url(&pkce.nonce, Some(54321)).unwrap();
    let cb_parsed = url::Url::parse(&cb).unwrap();
    assert_eq!(cb_parsed.scheme(), "hark-desktop");
    assert_eq!(cb_parsed.host_str(), Some("sign-in"));
    let pairs: HashMap<_, _> = cb_parsed.query_pairs().into_owned().collect();
    assert_eq!(pairs.get("nonce"), Some(&pkce.nonce));
    assert_eq!(pairs.get("loopback_port").map(String::as_str), Some("54321"));

    let proxy = build_hark_expo_proxy_url("https://accounts.google.com/o/oauth2/v2/auth?a=1", Some("us")).unwrap();
    assert!(proxy.starts_with("https://app.hark.com/api/auth/expo-authorization-proxy?"));
    assert!(proxy.contains("hark_region=us"));

    let cookies_json = serialize_hark_redeemed_cookies(
      &[
        "__Secure-better-auth.session_token=tok123.sig; Max-Age=2592000; Domain=hark.com; Path=/; HttpOnly; Secure; SameSite=Lax".to_string(),
      ],
      None,
      1_700_000_000,
    )
    .unwrap();
    let parsed_vals: Vec<Value> = serde_json::from_str(&cookies_json).unwrap();
    assert_eq!(parsed_vals.len(), 1);
    assert_eq!(parsed_vals[0]["name"], "__Secure-better-auth.session_token");
    assert_eq!(parsed_vals[0]["value"], "tok123.sig");
    assert_eq!(parsed_vals[0]["domain"], ".hark.com");
    assert_eq!(parsed_vals[0]["httpOnly"], true);
    assert_eq!(parsed_vals[0]["secure"], true);
  }

  #[test]
  fn parse_hark_billing_summary_extracts_daily_and_monthly_meters() {
    let payload = serde_json::json!({
      "plan": { "name": "Hark Pro" },
      "meters": {
        "harkTokens": {
          "dailyLimit": 1000,
          "dailyUsed": 250,
          "dailyResetsAt": "2099-01-01T12:00:00Z",
          "poolLimit": 10000,
          "poolUsed": 800,
          "poolResetsAt": "2099-02-01T00:00:00Z"
        }
      }
    });
    let (qt, rem, detail) = parse_hark_billing_summary(&payload).expect("should parse meters");
    assert_eq!(qt.as_deref(), Some("已使用 25%"));
    assert_eq!(rem, Some(75));
    assert_eq!(detail.plan_label, "Pro · 每日");
    assert_eq!(detail.plan_used_percent, Some(25));
    assert_eq!(detail.extra_label.as_deref(), Some("每月上限"));
    assert_eq!(detail.extra_value.as_deref(), Some("已使用 8%"));
    assert_eq!(detail.extra_used_percent, Some(8));
  }

  #[test]
  fn hark_snapshot_and_patch_extracts_attachments_with_s3_key() {
    let mut map = HashMap::new();
    let snap = serde_json::json!({
      "type": "snapshot",
      "data": {
        "messages": [{
          "id": "a1",
          "role": "assistant",
          "content": "",
          "isStreaming": true,
          "jobStatus": "running"
        }]
      }
    })
    .to_string();
    apply_hark_frame(&snap, &mut map);

    let patch = serde_json::json!({
      "type": "patches",
      "data": [{
        "op": "message_update",
        "id": "a1",
        "fields": {
          "content": "画好了：热带雨林",
          "isStreaming": false,
          "jobStatus": "completed",
          "attachments": [{
            "s3Key": "gen/rainforest_01.png",
            "name": "rainforest.png",
            "mediaType": "image/png"
          }]
        }
      }]
    })
    .to_string();
    apply_hark_frame(&patch, &mut map);
    let m = map.get("a1").unwrap();
    assert_eq!(m.attachments.len(), 1);
    assert_eq!(m.attachments[0]["s3Key"], "gen/rainforest_01.png");

    let mut emitted = String::new();
    let hard = Instant::now() + Duration::from_secs(60);
    let mut idle = hard;
    let res = evaluate_hark_poll_state(
      &map,
      &HashSet::new(),
      &mut emitted,
      &None,
      &mut idle,
      hard,
    );
    match res {
      Some(HarkPollDecision::Complete(txt, items)) => {
        assert_eq!(txt, "画好了：热带雨林");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["s3Key"], "gen/rainforest_01.png");
      }
      _ => panic!("expected Complete with attachment"),
    }

    let mut att_only = HashMap::new();
    let add_att = serde_json::json!({
      "type": "patches",
      "data": [{
        "op": "entry_add",
        "entry": "message",
        "id": "a2",
        "value": {
          "id": "a2",
          "role": "assistant",
          "content": "",
          "isStreaming": false,
          "jobStatus": "completed",
          "attachments": [{ "s3Key": "gen/only.png", "mediaType": "image/png" }]
        }
      }]
    })
    .to_string();
    apply_hark_frame(&add_att, &mut att_only);
    let mut emitted2 = String::new();
    let res2 = evaluate_hark_poll_state(
      &att_only,
      &HashSet::new(),
      &mut emitted2,
      &None,
      &mut idle,
      hard,
    );
    match res2 {
      Some(HarkPollDecision::Complete(txt, items)) => {
        assert!(txt.is_empty());
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["s3Key"], "gen/only.png");
      }
      _ => panic!("expected Complete for attachment-only message"),
    }

    // pre_poll_ok == false 时绝不能把历史旧消息当成新回复；只匹配 expected_response_id
    let mut mixed = HashMap::new();
    mixed.insert(
      "old-msg".to_string(),
      HarkMsgState {
        id: "old-msg".to_string(),
        role: "assistant".to_string(),
        content: "旧历史".to_string(),
        is_streaming: false,
        job_status: "completed".to_string(),
        error: None,
        artifacts: Vec::new(),
        attachments: Vec::new(),
        pending_approval: None,
        first_seen_order: 1,
        created_at_ms: 0,
        panel_cards: Vec::new(),
      },
    );
    let mut emitted_pre = String::new();
    let res_ignore_old = evaluate_hark_poll_state_inner(
      &mixed,
      &HashSet::new(),
      &mut emitted_pre,
      &None,
      &mut idle,
      hard,
      None,
      Some("resp-new-1"),
      false,
    );
    assert!(res_ignore_old.is_none());

    mixed.insert(
      "resp-new-1".to_string(),
      HarkMsgState {
        id: "resp-new-1".to_string(),
        role: "assistant".to_string(),
        content: "本轮准确回复".to_string(),
        is_streaming: false,
        job_status: "completed".to_string(),
        error: None,
        artifacts: Vec::new(),
        attachments: Vec::new(),
        pending_approval: None,
        first_seen_order: 2,
        created_at_ms: 0,
        panel_cards: Vec::new(),
      },
    );
    let res_match_exp = evaluate_hark_poll_state_inner(
      &mixed,
      &HashSet::new(),
      &mut emitted_pre,
      &None,
      &mut idle,
      hard,
      None,
      Some("resp-new-1"),
      false,
    );
    assert!(matches!(res_match_exp, Some(HarkPollDecision::Complete(ref t, _)) if t == "本轮准确回复"));

    mixed.insert(
      "aaa-followup-2".to_string(),
      HarkMsgState {
        id: "aaa-followup-2".to_string(),
        role: "assistant".to_string(),
        content: "第二段工具结论".to_string(),
        is_streaming: false,
        job_status: "completed".to_string(),
        error: None,
        artifacts: Vec::new(),
        attachments: Vec::new(),
        pending_approval: None,
        first_seen_order: 3,
        created_at_ms: 0,
        panel_cards: Vec::new(),
      },
    );
    let res_multi = evaluate_hark_poll_state_inner(
      &mixed,
      &HashSet::new(),
      &mut emitted_pre,
      &None,
      &mut idle,
      hard,
      None,
      Some("resp-new-1"),
      false,
    );
    assert!(
      matches!(res_multi, Some(HarkPollDecision::Complete(ref t, _)) if t == "本轮准确回复\n\n第二段工具结论")
    );
  }
}
