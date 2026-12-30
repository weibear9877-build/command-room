//! 快照 JSON → Slint 视图模型（侧栏分组/账号行、舞台顶栏属性）。
//!
//! 数据来源：`alan_core::dispatch("get_manager_state")` 与 `manager-state-changed` 事件里的
//! `ManagerSnapshot`（与旧版 v39.7.5 同一份 JSON 结构），字段读取全部容错，缺库/缺字段不 panic。

use crate::MainWindow;
use serde_json::Value;
use slint::{ModelRc, SharedString, VecModel};
use std::collections::HashSet;

#[derive(Default, Clone)]
pub struct VmState {
  pub snapshot: Option<Value>,
  pub selected: Option<String>, // "providerId:uuid"
  pub collapsed: HashSet<String>,
  pub search: String,
  pub last_state_version: u64,
}

fn s<'a>(v: &'a Value, key: &str) -> &'a str {
  v.get(key).and_then(Value::as_str).unwrap_or("")
}

fn alias_of(acc: &Value) -> String {
  let alias = s(acc, "alias").trim();
  if !alias.is_empty() {
    return alias.to_string();
  }
  let uuid = s(acc, "uuid");
  if uuid.is_empty() {
    s(acc, "providerId").to_string()
  } else {
    uuid.chars().take(8).collect()
  }
}

fn provider_label(id: &str) -> &'static str {
  match id {
    "muse" => "Muse",
    "hark" => "Hark",
    "cue" => "Cue",
    "dot" => "Dot",
    "gemini" => "Gemini",
    "xiaodou" => "小豆",
    _ => "",
  }
}

/// 头像圆底色（柔和浅色，字母深色，与实拍图里的浅色头像一致）。
fn avatar_color(provider: &str) -> (u8, u8, u8) {
  match provider {
    "muse" => (232, 224, 255),
    "hark" => (255, 233, 214),
    "cue" => (217, 236, 255),
    "dot" => (217, 247, 236),
    "gemini" => (227, 231, 255),
    "xiaodou" => (255, 224, 230),
    _ => (233, 233, 238),
  }
}

/// 对齐 `lib/quota.ts: usesNativeDirectStage` —— 当前是否「协议」模式（否则「网页」）。
fn uses_native_direct_stage(acc: &Value, platform: &str) -> bool {
  let pid = s(acc, "providerId");
  let auth = s(acc, "authState");
  let lightweight = acc
    .get("lightweightChat")
    .and_then(Value::as_bool)
    .unwrap_or(false);
  if pid == "cue" || pid == "dot" || pid == "gemini" {
    return true;
  }
  if pid == "xiaodou" {
    return lightweight || platform == "android" || platform == "ios";
  }
  if platform == "android" || platform == "ios" {
    return pid == "hark" || pid == "muse";
  }
  if auth != "authenticated" {
    return false;
  }
  (pid == "hark" || pid == "muse") && lightweight
}

/// 对齐 `lib/quota.ts: quotaCycleFromText`。
fn quota_cycle_prefix(label: &str, subtext: &str) -> &'static str {
  let l = label.to_lowercase();
  if l.contains("5小时") || l.contains("5h") || l.contains("5小时") {
    return "5h剩";
  }
  if l.contains("周") || l.contains("week") {
    return "周剩";
  }
  if l.contains("月") || l.contains("month") {
    return "月剩";
  }
  if l.contains("日") || l.contains("天") || l.contains("daily") || l.contains("day") {
    return "日剩";
  }
  // 无 label 时看重置跨度（>24h 视为周）
  if let Some(h) = reset_span_hours(subtext) {
    if h > 24.0 {
      return "周剩";
    }
  }
  ""
}

fn reset_span_hours(subtext: &str) -> Option<f64> {
  let t = subtext.trim();
  if t.is_empty() {
    return None;
  }
  let mut hours = 0.0f64;
  let mut any = false;
  let chars: Vec<char> = t.chars().collect();
  let mut i = 0;
  while i < chars.len() {
    if chars[i].is_ascii_digit() {
      let start = i;
      while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
        i += 1;
      }
      let num: String = chars[start..i].iter().collect();
      let rest: String = chars[i..].iter().take(8).collect();
      let rest_l = rest.to_lowercase();
      if rest.starts_with('天') || rest_l.starts_with("day") {
        if let Ok(n) = num.parse::<f64>() {
          hours += n * 24.0;
          any = true;
        }
      } else if rest.starts_with("小时") || rest_l.starts_with("hour") || rest.starts_with('h') {
        if let Ok(n) = num.parse::<f64>() {
          hours += n;
          any = true;
        }
      } else if rest.starts_with('分') || rest_l.starts_with("min") || rest.starts_with('m') {
        if let Ok(n) = num.parse::<f64>() {
          hours += n / 60.0;
          any = true;
        }
      }
    } else {
      i += 1;
    }
  }
  if any {
    Some(hours)
  } else {
    None
  }
}

fn remaining_pct(used: Option<f64>) -> Option<i64> {
  used.map(|u| (100.0 - u).round().clamp(0.0, 100.0) as i64)
}

/// 对齐 `lib/quota.ts: quotaRemainingLabel` 的常用分支。
fn remaining_label(used: Option<f64>, label: &str, subtext: &str) -> String {
  match remaining_pct(used) {
    None => String::new(),
    Some(rem) => {
      let prefix = quota_cycle_prefix(label, subtext);
      if prefix.is_empty() {
        format!("剩余 {rem}%")
      } else {
        format!("{prefix} {rem}%")
      }
    }
  }
}

/// 对齐 `lib/quota.ts: formatCompactSidebarReset`。
fn compact_reset(raw: &str) -> String {
  let short = raw.trim();
  if short.is_empty() {
    return String::new();
  }
  if short.contains("即将重置") {
    return "即将".to_string();
  }
  let mut parts: Vec<String> = Vec::new();
  let chars: Vec<char> = short.chars().collect();
  let mut i = 0;
  let mut day = None;
  let mut hour = None;
  let mut minute = None;
  while i < chars.len() {
    if chars[i].is_ascii_digit() {
      let start = i;
      while i < chars.len() && chars[i].is_ascii_digit() {
        i += 1;
      }
      let num: String = chars[start..i].iter().collect();
      let rest: String = chars[i..].iter().take(4).collect();
      let rest_l = rest.to_lowercase();
      if rest.starts_with('天') {
        day = Some(num);
      } else if rest.starts_with("小时") || rest_l.starts_with("hour") || rest_l.starts_with('h') {
        hour = Some(num);
      } else if rest.starts_with('分') || rest_l.starts_with("min") || rest_l.starts_with('m') {
        minute = Some(num);
      }
    } else {
      i += 1;
    }
  }
  if let Some(d) = day {
    parts.push(format!("{d}天"));
  }
  if let Some(h) = hour {
    parts.push(format!("{h}h"));
  }
  if let Some(m) = minute {
    parts.push(format!("{m}m"));
  }
  if !parts.is_empty() {
    return parts.join("");
  }
  short.trim_start_matches("约 ").trim_end_matches("重置").trim().to_string()
}

fn quota_line(acc: &Value, auth: &str) -> (String, String) {
  // 返回 (侧栏第二行文本, 顶栏配额胶囊文本)
  if auth == "logged_out" {
    return ("需重登".to_string(), String::new());
  }
  let detail = acc.get("quotaDetail").filter(|v| !v.is_null());
  let quota_text = s(acc, "quotaText").trim().to_string();
  let quota_pct = acc.get("quotaPercent").and_then(Value::as_f64);
  if let Some(d) = detail {
    let plan_used = d.get("planUsedPercent").and_then(Value::as_f64);
    let extra_used = d.get("extraUsedPercent").and_then(Value::as_f64);
    let plan_label = s(d, "planLabel");
    let plan_sub = s(d, "planSubtext");
    let extra_label = s(d, "extraLabel");
    let plan_text = remaining_label(plan_used.or(quota_pct.map(|p| 100.0 - p)), plan_label, plan_sub);
    let extra_text = remaining_label(extra_used, extra_label, s(d, "extraSubtext"));
    let has_extra = !extra_label.is_empty() || !s(d, "extraValue").is_empty() || extra_used.is_some();
    let mut wide = plan_text.clone();
    if has_extra && !extra_text.is_empty() {
      let cap = extra_label.contains('月') || extra_label.contains('周');
      if cap {
        if !wide.is_empty() {
          wide.push(' ');
        }
        wide.push_str(&extra_text);
      }
    }
    let reset = compact_reset(plan_sub);
    let line = if reset.is_empty() {
      wide.clone()
    } else if wide.is_empty() {
      reset.clone()
    } else {
      format!("{wide} · {reset}")
    };
    if !line.is_empty() {
      return (line, wide.replace(' ', " · "));
    }
  }
  if !quota_text.is_empty() {
    let t = quota_text.trim_start_matches("余 ").to_string();
    let t = if t != quota_text { format!("剩余 {}", t.trim_start_matches("余 ")) } else { t };
    return (t.clone(), t);
  }
  if let Some(p) = quota_pct {
    let rem = p.round().clamp(0.0, 100.0) as i64;
    return (format!("剩余 {rem}%"), format!("剩余 {rem}%"));
  }
  if auth == "authenticated" {
    return ("在线可聊".to_string(), String::new());
  }
  ("待检测".to_string(), String::new())
}

fn presence_of(acc: &Value) -> i32 {
  let auth = s(acc, "authState");
  if auth == "logged_out" {
    0
  } else if auth == "authenticated" {
    1
  } else {
    2
  }
}

fn selected_account<'a>(st: &'a VmState) -> Option<(&'a Value, String)> {
  let snap = st.snapshot.as_ref()?;
  let sel = st.selected.as_deref()?;
  let (pid, uuid) = sel.split_once(':')?;
  let accounts = snap.get("accounts").and_then(Value::as_array)?;
  accounts
    .iter()
    .find(|a| s(a, "providerId") == pid && s(a, "uuid") == uuid)
    .map(|a| (a, pid.to_string()))
}

/// 把当前 VmState 推到 Slint 窗口（必须在 UI 线程调用）。
pub fn apply(ui: &MainWindow, st: &VmState) {
  let snap = st.snapshot.as_ref();
  let platform = snap
    .and_then(|s| s.get("platform"))
    .and_then(Value::as_str)
    .unwrap_or("windows")
    .to_string();

  let mut rows: Vec<crate::RowItem> = Vec::new();
  let mut total_accounts = 0usize;
  if let Some(snapshot) = snap {
    let providers = snapshot
      .get("providers")
      .and_then(Value::as_array)
      .cloned()
      .unwrap_or_default();
    let accounts = snapshot
      .get("accounts")
      .and_then(Value::as_array)
      .cloned()
      .unwrap_or_default();
    total_accounts = accounts.len();
    let q = st.search.trim().to_lowercase();

    for p in &providers {
      let pid = s(p, "id").to_string();
      if pid.is_empty() {
        continue;
      }
      let label = {
        let sn = s(p, "shortName");
        let nm = s(p, "name");
        if !sn.is_empty() {
          sn.to_string()
        } else if !nm.is_empty() {
          nm.to_string()
        } else {
          provider_label(&pid).to_string()
        }
      };
      let mut group_accounts: Vec<&Value> = accounts
        .iter()
        .filter(|a| s(a, "providerId") == pid)
        .collect();
      if !q.is_empty() {
        group_accounts.retain(|a| alias_of(a).to_lowercase().contains(&q));
        if group_accounts.is_empty() {
          continue;
        }
      }
      let gkey = format!("provider:{pid}");
      let collapsed = st.collapsed.contains(&gkey) && q.is_empty();
      rows.push(crate::RowItem {
        kind: 0,
        key: SharedString::from(gkey.clone()),
        title: SharedString::from(label.clone()),
        meta: SharedString::from(group_accounts.len().to_string()),
        initial: SharedString::default(),
        provider: SharedString::from(pid.clone()),
        provider_label: SharedString::from(label.clone()),
        mode_label: SharedString::default(),
        latency: SharedString::default(),
        latency_tone: 0,
        quota: SharedString::default(),
        selected: false,
        online: false,
        presence_tone: 0,
        collapsed,
        avatar_color: slint::Color::from_rgb_u8(0, 0, 0),
      });
      if collapsed {
        continue;
      }
      for a in group_accounts {
        let uuid = s(a, "uuid").to_string();
        let key = format!("{pid}:{uuid}");
        let alias = alias_of(a);
        let initial = alias
          .chars()
          .find(|c| c.is_alphanumeric())
          .map(|c| c.to_uppercase().collect::<String>())
          .unwrap_or_else(|| "?".to_string());
        let auth = s(a, "authState");
        let mode_label = if uses_native_direct_stage(a, &platform) {
          "协议"
        } else {
          "网页"
        };
        let (quota, _) = quota_line(a, auth);
        let presence_tone = presence_of(a);
        let (r, g, b) = avatar_color(&pid);
        rows.push(crate::RowItem {
          kind: 1,
          key: SharedString::from(key.clone()),
          title: SharedString::from(alias.clone()),
          meta: SharedString::default(),
          initial: SharedString::from(initial),
          provider: SharedString::from(pid.clone()),
          provider_label: SharedString::from(label.clone()),
          mode_label: SharedString::from(mode_label),
          latency: SharedString::default(),
          latency_tone: 0,
          quota: SharedString::from(quota),
          selected: st.selected.as_deref() == Some(key.as_str()),
          online: presence_tone == 1,
          presence_tone,
          collapsed: false,
          avatar_color: slint::Color::from_rgb_u8(r, g, b),
        });
      }
    }
  }

  ui.set_rows(ModelRc::new(VecModel::from(rows)));
  ui.set_empty_text(SharedString::from(if snap.is_some() {
    "账号库里还没有账号\n点 + 新增，或先打开旧版 Alan 登录一次"
  } else {
    "未检测到账号库\n请先打开一次旧版 Alan 登录账号\n（%APPDATA%\\com.commandroom.app）"
  }));
  let _ = total_accounts;

  // 舞台属性
  if let Some((acc, pid)) = selected_account(st) {
    let alias = alias_of(acc);
    let label = {
      let providers = snap
        .and_then(|s| s.get("providers"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
      providers
        .iter()
        .find(|p| s(p, "id") == pid)
        .map(|p| {
          let sn = s(p, "shortName");
          if sn.is_empty() {
            s(p, "name").to_string()
          } else {
            sn.to_string()
          }
        })
        .filter(|x| !x.is_empty())
        .unwrap_or_else(|| provider_label(&pid).to_string())
    };
    let auth = s(acc, "authState");
    let (_, stage_quota) = quota_line(acc, auth);
    let mode = if uses_native_direct_stage(acc, &platform) {
      "协议"
    } else {
      "网页"
    };
    let initial = alias
      .chars()
      .find(|c| c.is_alphanumeric())
      .map(|c| c.to_uppercase().collect::<String>())
      .unwrap_or_else(|| "?".to_string());
    let (r, g, b) = avatar_color(&pid);
    ui.set_has_active(true);
    ui.set_active_title(SharedString::from(alias));
    ui.set_active_provider(SharedString::from(label));
    ui.set_active_quota_text(SharedString::from(stage_quota));
    ui.set_active_node_text(SharedString::default());
    ui.set_active_mode(SharedString::from(mode));
    ui.set_active_initial(SharedString::from(initial));
    ui.set_active_avatar_color(slint::Color::from_rgb_u8(r, g, b));
    ui.set_active_presence(presence_of(acc));
    ui.set_body_text(SharedString::from(
      "P1 原生骨架：账号库已接通（与旧版共用 %APPDATA%\\com.commandroom.app）。\n协议聊天 / 群聊 / 分屏将在 P2–P3 阶段接入。",
    ));
  } else {
    ui.set_has_active(false);
    ui.set_active_title(SharedString::default());
    ui.set_active_provider(SharedString::default());
    ui.set_active_quota_text(SharedString::default());
    ui.set_active_node_text(SharedString::default());
    ui.set_active_mode(SharedString::from("协议"));
    ui.set_active_initial(SharedString::default());
    ui.set_active_presence(0);
    ui.set_body_text(SharedString::from(if total_accounts > 0 {
      "从左侧选择一个账号查看"
    } else {
      "Alan Slint V1 · 原生界面已就绪（零 WebView2）"
    }));
  }
}
