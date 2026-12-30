//! 第 2 回合（P2+P3 主力）：状态机 + 视图模型 + 全部交互动作。
//!
//! 数据来源：`alan_core::dispatch("get_manager_state")` 与 `manager-state-changed` 事件的 `ManagerSnapshot`
//! （与旧版 v39.7.5 同一份 JSON 结构）。所有命令调用走 `alan_core::dispatch(cmd, JSON)`，命令体零改动。

use crate::{App, AttItem, DlgItem, MailAccItem, MailItem, MainWindow, MenuItem, MsgItem, RowItem, SetupRow, SlotItem};
use alan_core::mailbox::{self, MailAccount, MailSummary};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

static RT: OnceLock<tokio::runtime::Handle> = OnceLock::new();

pub fn set_runtime(handle: tokio::runtime::Handle) {
  let _ = RT.set(handle);
}

// ---------------------------------------------------------------------------
// 偏好（%APPDATA%\com.commandroom.app\native-ui-prefs.json）
// ---------------------------------------------------------------------------
#[derive(Default, Serialize, Deserialize, Clone)]
pub struct NativeUiPrefs {
  #[serde(default)]
  pub theme: Option<String>,
  #[serde(default)]
  pub collapsed_groups: Vec<String>,
  #[serde(default)]
  pub sidebar_mode: Option<String>,
  #[serde(default)]
  pub selected_keys: Vec<String>,
  #[serde(default)]
  pub pinned: Vec<String>,
  #[serde(default)]
  pub hidden_convs: HashMap<String, u64>,
  #[serde(default)]
  pub read_msgs: Vec<String>,
  #[serde(default)]
  pub last_seen: HashMap<String, u64>,
  #[serde(default)]
  pub split_mode: Option<u8>,
  #[serde(default)]
  pub split_ratio: Option<f32>,
  #[serde(default)]
  pub grid_ratio: Option<f32>,
  #[serde(default)]
  pub drafts: HashMap<String, String>,
  #[serde(default)]
  pub cue_avatars: HashMap<String, String>,
  #[serde(default)]
  pub active_slot: Option<usize>,
  #[serde(default)]
  pub mail_polling: Option<bool>,
  #[serde(default)]
  pub mail_notify: Option<bool>,
  #[serde(default)]
  pub mail_poll_secs: Option<u64>,
}

fn prefs_path(dir: &Path) -> PathBuf {
  dir.join("native-ui-prefs.json")
}

pub fn load_prefs(dir: &Path) -> NativeUiPrefs {
  std::fs::read_to_string(prefs_path(dir))
    .ok()
    .and_then(|raw| serde_json::from_str::<NativeUiPrefs>(&raw).ok())
    .unwrap_or_default()
}

fn save_prefs(dir: &Path, prefs: &NativeUiPrefs) {
  let _ = std::fs::create_dir_all(dir);
  if let Ok(text) = serde_json::to_string_pretty(prefs) {
    let _ = std::fs::write(prefs_path(dir), text);
  }
}

// ---------------------------------------------------------------------------
// 状态
// ---------------------------------------------------------------------------
#[derive(Clone)]
pub struct Quote {
  pub id: String,
  pub sender: String,
  pub text: String,
}

#[derive(Clone)]
pub struct PendingAtt {
  pub id: String,
  pub name: String,
  pub mime: String,
  pub size: u64,
  pub data_base64: String,
  pub kind: String,
}

#[derive(Default, Clone)]
pub struct MenuState {
  pub kind: i32,
  pub x: f32,
  pub y: f32,
  pub title: String,
  pub items: Vec<MenuItem>,
  pub target_key: String,
  pub msg_id: String,
  pub slot: usize,
}

#[derive(Clone)]
pub struct DialogState {
  pub kind: i32,
  pub title: String,
  pub text: String,
  pub hint: String,
  pub input: String,
  pub ok_text: String,
  pub danger: bool,
  pub items: Vec<DlgItem>,
}

impl Default for DialogState {
  fn default() -> Self {
    Self {
      kind: 0,
      title: String::new(),
      text: String::new(),
      hint: String::new(),
      input: String::new(),
      ok_text: "确定".into(),
      danger: false,
      items: Vec::new(),
    }
  }
}

#[derive(Clone, Default)]
pub enum DlgAction {
  #[default]
  None,
  RemoveAccount(String, String),
  RemoveAccounts(Vec<String>),
  RemoveGroup(String),
  DeleteMsgs(String, Vec<String>),
  DeleteTopic(String, String, String), // pid, uuid, topic_id
  RenameAccount(String, String),
  AddAccount(String),
  NewGroupName,
  NewGroupMembers,
  GroupDetail(String),
  GroupKick(String, String),
  CueAvatarCustom(String),
  CueAvatarCtx(String),
  // ---- 第 3 回合 ----
  ClearCfRoom,
  AllowRestore,
  KernelConfirm(String),
  KernelList,
  PoolDelete(String),
  GroupRename(String),
  GroupClear(String),
  GroupWorkflow(String),
  TopicDelete(String, String, String),
  AccountEdit(String, String),
  AccountEditField(String, String, String),
  AddAccountProxy(String, String),
  AuthMenu(String, String),
  AuthTokenInput(String, String, String),
  CustomProviderName,
  CustomProviderUrl(String),
  MailDelete(String),
  CustomProviderManage,
}

pub struct AppState {
  pub prefs: NativeUiPrefs,
  pub snapshot: Option<Value>,
  pub version: u64,
  pub rail: i32,
  pub search: String,
  pub batch_mode: bool,
  pub checked: HashSet<String>,
  pub collapsed: HashSet<String>,
  pub slots: [Option<String>; 4],
  pub active_slot: usize,
  pub layout_mode: u8,
  pub split_ratio: f32,
  pub grid_ratio: f32,
  pub multi_mode: [bool; 4],
  pub multi_checked: [HashSet<String>; 4],
  pub drafts: HashMap<String, String>,
  pub quotes: [Option<Quote>; 4],
  pub attachments: [Vec<PendingAtt>; 4],
  pub att_seq: u64,
  pub stream: HashMap<String, String>,
  pub latencies: HashMap<String, Value>,
  pub latency_loading: bool,
  pub fp_running: HashSet<String>,
  pub fp_states: HashMap<String, Value>,
  pub slot_hint: [Option<(bool, String)>; 4],
  pub slot_busy: [bool; 4],
  pub older: HashMap<String, Vec<Value>>,
  pub older_cursor: HashMap<String, usize>,
  pub older_done: HashSet<String>,
  pub read_msgs: HashSet<String>,
  pub last_seen: HashMap<String, u64>,
  pub unread: HashMap<String, i32>,
  pub menu: MenuState,
  pub dlg: DialogState,
  pub dlg_action: DlgAction,
  pub avatar_ctx: Option<String>, // agent key（用于自定义表情/恢复默认）
  pub toast: Option<(String, Instant)>,
  pub group_new_name: String,
  pub group_pick: Vec<String>,
  pub group_pick_selected: HashSet<String>,
  pub prefs_dirty: bool,
  // ---- 第 3 回合：同步页 / 设置页 ----
  pub setup_inputs: HashMap<String, String>,
  pub setup_toggles: HashMap<String, bool>,
  pub setup_status: String,
  pub kernel_info: String,
  // ---- 第 3 回合：邮箱 ----
  pub mail_accounts: Vec<MailAccount>,
  pub mail_active: String,
  pub mail_summaries: Vec<MailSummary>,
  pub mail_view: Vec<usize>,
  pub mail_search: String,
  pub mail_selected: u32,
  pub mail_polling: bool,
  pub mail_notify: bool,
  pub mail_poll_secs: u64,
  pub mail_busy: bool,
  pub mail_status: String,
  pub mail_last_poll: u64,
  pub mail_form_open: bool,
  pub mail_form_mode: String,
  pub mail_form_id: String,
  pub mail_form_provider: String,
  pub mail_form_email: String,
  pub mail_form_alias: String,
  pub mail_form_proxy: String,
  pub mail_form_client_id: String,
  pub mail_form_client_secret: String,
  pub mail_form_secret: String,
  pub mail_form_status: String,
  pub mail_form_busy: bool,
  pub mail_compose_open: bool,
  pub mail_compose_to: String,
  pub mail_compose_subject: String,
  pub mail_compose_body: String,
  pub mail_compose_status: String,
  pub mail_compose_busy: bool,
  pub mail_compose_parent: String,
}

impl AppState {
  pub fn new(prefs: NativeUiPrefs) -> Self {
    let collapsed = prefs_collapsed(&prefs);
    let split_ratio = prefs.split_ratio.unwrap_or(0.5);
    let grid_ratio = prefs.grid_ratio.unwrap_or(0.5);
    let initial_active_slot = prefs_active_slot(&prefs);
    let mut read_msgs = HashSet::new();
    for k in &prefs.read_msgs {
      read_msgs.insert(k.clone());
    }
    let mut last_seen = HashMap::new();
    for (k, v) in &prefs.last_seen {
      last_seen.insert(k.clone(), *v);
    }
    let mut slots: [Option<String>; 4] = [None, None, None, None];
    for i in 0..4 {
      slots[i] = prefs.selected_keys.get(i).filter(|s| !s.is_empty()).cloned();
    }
    let layout_mode = prefs.split_mode.unwrap_or(1).clamp(1, 4);
    let layout_mode = if layout_mode == 3 { 1 } else { layout_mode };
    let mut drafts = HashMap::new();
    for (k, v) in &prefs.drafts {
      if !v.is_empty() {
        drafts.insert(k.clone(), v.clone());
      }
    }
    let mail_accounts = mailbox::load_accounts();
    let mail_active = mail_accounts.first().map(|a| a.id.clone()).unwrap_or_default();
    let mail_summaries = if mail_active.is_empty() { Vec::new() } else { mailbox::load_cache(&mail_active) };
    let mail_polling = prefs.mail_polling.unwrap_or(true);
    let mail_notify = prefs.mail_notify.unwrap_or(true);
    let mail_poll_secs = prefs.mail_poll_secs.unwrap_or(30).clamp(10, 600);
    Self {
      prefs: prefs.clone(),
      snapshot: None,
      version: 0,
      rail: 0,
      search: String::new(),
      batch_mode: false,
      checked: HashSet::new(),
      collapsed,
      slots,
      active_slot: initial_active_slot,
      layout_mode,
      split_ratio,
      grid_ratio,
      multi_mode: [false; 4],
      multi_checked: Default::default(),
      drafts,
      quotes: [None, None, None, None],
      attachments: Default::default(),
      att_seq: 0,
      stream: HashMap::new(),
      latencies: HashMap::new(),
      latency_loading: false,
      fp_running: HashSet::new(),
      fp_states: HashMap::new(),
      slot_hint: Default::default(),
      slot_busy: [false; 4],
      older: HashMap::new(),
      older_cursor: HashMap::new(),
      older_done: HashSet::new(),
      read_msgs,
      last_seen,
      unread: HashMap::new(),
      menu: MenuState::default(),
      dlg: DialogState::default(),
      dlg_action: DlgAction::None,
      avatar_ctx: None,
      toast: None,
      group_new_name: String::new(),
      group_pick: Vec::new(),
      group_pick_selected: HashSet::new(),
      prefs_dirty: false,
      setup_inputs: HashMap::new(),
      setup_toggles: HashMap::new(),
      setup_status: String::new(),
      kernel_info: String::new(),
      mail_accounts,
      mail_active,
      mail_summaries,
      mail_view: Vec::new(),
      mail_search: String::new(),
      mail_selected: 0,
      mail_polling,
      mail_notify,
      mail_poll_secs,
      mail_busy: false,
      mail_status: String::new(),
      mail_last_poll: 0,
      mail_form_open: false,
      mail_form_mode: "new".into(),
      mail_form_id: String::new(),
      mail_form_provider: "outlook".into(),
      mail_form_email: String::new(),
      mail_form_alias: String::new(),
      mail_form_proxy: String::new(),
      mail_form_client_id: String::new(),
      mail_form_client_secret: String::new(),
      mail_form_secret: String::new(),
      mail_form_status: String::new(),
      mail_form_busy: false,
      mail_compose_open: false,
      mail_compose_to: String::new(),
      mail_compose_subject: String::new(),
      mail_compose_body: String::new(),
      mail_compose_status: String::new(),
      mail_compose_busy: false,
      mail_compose_parent: String::new(),
    }
  }

  pub fn persist(&mut self, dir: &Path) {
    self.prefs.collapsed_groups = self.collapsed_vec();
    self.prefs.selected_keys = self.slots.iter().map(|s| s.clone().unwrap_or_default()).collect();
    self.prefs.drafts = self
      .drafts
      .iter()
      .filter(|(_, v)| !v.trim().is_empty())
      .map(|(k, v)| (k.clone(), v.clone()))
      .collect();
    self.prefs.split_mode = Some(self.layout_mode);
    self.prefs.split_ratio = Some(self.split_ratio);
    self.prefs.grid_ratio = Some(self.grid_ratio);
    self.prefs.active_slot = Some(self.active_slot);
    self.prefs.read_msgs = self.read_msgs.iter().cloned().collect();
    self.prefs.last_seen = self.last_seen.clone();
    self.prefs.mail_polling = Some(self.mail_polling);
    self.prefs.mail_notify = Some(self.mail_notify);
    self.prefs.mail_poll_secs = Some(self.mail_poll_secs);
    save_prefs(dir, &self.prefs);
    self.prefs_dirty = false;
  }

  fn collapsed_vec(&self) -> Vec<String> {
    self.collapsed.iter().cloned().collect()
  }
}

fn prefs_collapsed(prefs: &NativeUiPrefs) -> HashSet<String> {
  prefs.collapsed_groups.iter().cloned().collect()
}

fn prefs_active_slot(prefs: &NativeUiPrefs) -> usize {
  prefs.active_slot.unwrap_or(0).min(3)
}

pub struct AppCtx {
  pub state: Mutex<AppState>,
  pub rt: tokio::runtime::Handle,
  pub app_data_dir: PathBuf,
}

// ---------------------------------------------------------------------------
// 线程本地 UI 句柄（只在 UI 线程访问）
// ---------------------------------------------------------------------------
struct UiHandles {
  ui: slint::Weak<MainWindow>,
  msg_model: Option<ModelRc<MsgItem>>,
  msg_ids: Vec<String>,
  msg_ticks: Vec<i32>,
  msg_slot: i32,
  styled: HashMap<String, (String, slint::StyledText)>,
}

thread_local! {
  static UI: RefCell<Option<UiHandles>> = RefCell::new(None);
}

pub fn boot(ui: &MainWindow, ctx: &Arc<AppCtx>) {
  UI.with(|c| {
    *c.borrow_mut() = Some(UiHandles {
      ui: ui.as_weak(),
      msg_model: None,
      msg_ids: Vec::new(),
      msg_ticks: Vec::new(),
      msg_slot: -1,
      styled: HashMap::new(),
    });
  });
  let st = ctx.state.lock().unwrap();
  let dark = st.prefs.theme.as_deref() == Some("dark");
  ui.set_dark(dark);
  ui.global::<crate::Theme>().set_dark(dark);
  ui.set_rail_index(st.rail);
  ui.set_sidebar_mode(if st.prefs.sidebar_mode.as_deref() == Some("contacts") { 1 } else { 0 });
  ui.set_batch_mode(st.batch_mode);
  ui.global::<App>().set_layout_mode(st.layout_mode as i32);
  ui.global::<App>().set_split_ratio(st.split_ratio);
  ui.global::<App>().set_grid_ratio(st.grid_ratio);
  ui.global::<App>().set_active_slot(st.active_slot as i32);
  drop(st);
  refresh_now(ctx);
}

// ---------------------------------------------------------------------------
// 基础工具
// ---------------------------------------------------------------------------
fn now_ms() -> u64 {
  std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .map(|d| d.as_millis() as u64)
    .unwrap_or(0)
}

fn jstr<'a>(v: &'a Value, k: &str) -> &'a str {
  v.get(k).and_then(Value::as_str).unwrap_or("")
}

fn jb(v: &Value, k: &str) -> bool {
  v.get(k).and_then(Value::as_bool).unwrap_or(false)
}

fn provider_label(id: &str) -> &'static str {
  match id {
    "muse" => "Muse",
    "hark" => "Hark",
    "cue" => "Cue",
    "dot" => "Dot",
    "gemini" => "Gemini",
    "xiaodou" => "小豆",
    "pickle" => "Pickle",
    _ => "",
  }
}

fn avatar_color(provider: &str) -> slint::Color {
  let (r, g, b) = match provider {
    "muse" => (124, 108, 255),
    "hark" => (255, 149, 0),
    "cue" => (61, 139, 255),
    "dot" => (48, 209, 88),
    "gemini" => (99, 102, 241),
    "xiaodou" => (255, 92, 141),
    "pickle" => (120, 120, 130),
    _ => (142, 142, 147),
  };
  slint::Color::from_rgb_u8(r, g, b)
}

fn group_color(seed: &str) -> slint::Color {
  let palette: [(u8, u8, u8); 6] = [
    (88, 86, 214),
    (255, 149, 0),
    (52, 199, 89),
    (0, 122, 255),
    (175, 82, 222),
    (255, 59, 48),
  ];
  let mut h: u32 = 0;
  for ch in seed.chars() {
    h = h.wrapping_mul(31).wrapping_add(ch as u32);
  }
  let (r, g, b) = palette[(h as usize) % palette.len()];
  slint::Color::from_rgb_u8(r, g, b)
}

fn initial_of(name: &str) -> String {
  name
    .chars()
    .find(|c| c.is_alphanumeric())
    .map(|c| c.to_uppercase().collect::<String>())
    .unwrap_or_else(|| "?".to_string())
}

fn alias_of(acc: &Value) -> String {
  let alias = jstr(acc, "alias").trim();
  if !alias.is_empty() {
    return alias.to_string();
  }
  let uuid = jstr(acc, "uuid");
  if uuid.is_empty() {
    jstr(acc, "providerId").to_string()
  } else {
    uuid.chars().take(8).collect()
  }
}

fn uses_native_direct_stage(acc: &Value, platform: &str) -> bool {
  let pid = jstr(acc, "providerId");
  if pid == "pickle" {
    return true;
  }
  if pid == "cue" || pid == "dot" || pid == "gemini" {
    return true;
  }
  if pid == "xiaodou" {
    return jb(acc, "lightweightChat") || platform == "android" || platform == "ios";
  }
  if platform == "android" || platform == "ios" {
    return pid == "hark" || pid == "muse";
  }
  if jstr(acc, "authState") != "authenticated" {
    return false;
  }
  (pid == "hark" || pid == "muse") && jb(acc, "lightweightChat")
}

fn supports_lightweight_mode(acc: &Value, platform: &str) -> bool {
  let pid = jstr(acc, "providerId");
  if pid == "pickle" || platform == "android" || platform == "ios" {
    return false;
  }
  if pid == "xiaodou" {
    return true;
  }
  if pid == "hark" || pid == "muse" {
    return jstr(acc, "authState") != "logged_out" || jb(acc, "lightweightChat");
  }
  false
}

fn is_web_capable_provider(pid: &str) -> bool {
  matches!(pid, "hark" | "muse" | "xiaodou")
}

fn presence_of(acc: &Value) -> i32 {
  match jstr(acc, "authState") {
    "logged_out" => 0,
    "authenticated" => 1,
    _ => 2,
  }
}

fn quota_cycle_prefix(label: &str, subtext: &str) -> &'static str {
  let l = label.to_lowercase();
  if l.contains("5小时") || l.contains("5h") {
    return "5h剩";
  }
  if l.contains('周') || l.contains("week") {
    return "周剩";
  }
  if l.contains('月') || l.contains("month") {
    return "月剩";
  }
  if l.contains('日') || l.contains('天') || l.contains("daily") || l.contains("day") {
    return "日剩";
  }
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

fn remaining_label(used: Option<f64>, label: &str, subtext: &str) -> String {
  match used.map(|u| (100.0 - u).round().clamp(0.0, 100.0) as i64) {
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
  let (mut day, mut hour, mut minute) = (None, None, None);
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

/// 返回 (侧栏额度/状态行, 顶栏配额胶囊文本)
fn quota_line(acc: &Value, auth: &str) -> (String, String) {
  if auth == "logged_out" {
    return ("需重登".to_string(), String::new());
  }
  let detail = acc.get("quotaDetail").filter(|v| !v.is_null());
  let quota_text = jstr(acc, "quotaText").trim().to_string();
  let quota_pct = acc.get("quotaPercent").and_then(Value::as_f64);
  if let Some(d) = detail {
    let plan_used = d.get("planUsedPercent").and_then(Value::as_f64);
    let extra_used = d.get("extraUsedPercent").and_then(Value::as_f64);
    let plan_label = jstr(d, "planLabel");
    let plan_sub = jstr(d, "planSubtext");
    let extra_label = jstr(d, "extraLabel");
    let plan_text = remaining_label(plan_used.or(quota_pct.map(|p| 100.0 - p)), plan_label, plan_sub);
    let extra_text = remaining_label(extra_used, extra_label, jstr(d, "extraSubtext"));
    let has_extra = !extra_label.is_empty() || !jstr(d, "extraValue").is_empty() || extra_used.is_some();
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
    let t = if t != quota_text {
      format!("剩余 {}", t.trim_start_matches("余 "))
    } else {
      t
    };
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

fn format_bytes(bytes: u64) -> String {
  if bytes == 0 {
    return String::new();
  }
  if bytes < 1024 {
    format!("{bytes} B")
  } else if bytes < 1024 * 1024 {
    format!("{:.1} KB", bytes as f64 / 1024.0)
  } else if bytes < 1024 * 1024 * 1024 {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
  } else {
    format!("{:.2} GB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
  }
}

fn local_date(ms: u64) -> (i32, u32, u32, u32, u32) {
  use chrono::{Datelike, Local, TimeZone, Timelike};
  let dt = Local
    .timestamp_millis_opt(ms as i64)
    .single()
    .unwrap_or_else(|| Local.timestamp_millis_opt(now_ms() as i64).single().unwrap());
  (dt.year(), dt.month(), dt.day(), dt.hour(), dt.minute())
}

fn format_conv_time(ms: u64) -> String {
  if ms == 0 {
    return String::new();
  }
  let now = now_ms();
  let (ny, nm, nd, _, _) = local_date(now);
  let (y, m, d, hh, mm) = local_date(ms);
  // 同日
  let today_start = now - (now % 86_400_000);
  let _ = today_start;
  if y == ny && m == nm && d == nd {
    format!("{hh:02}:{mm:02}")
  } else {
    let now_days = ny * 372 + nm as i32 * 31 + nd as i32;
    let days = y * 372 + m as i32 * 31 + d as i32;
    if now_days - days == 1 {
      "昨天".to_string()
    } else if y == ny {
      format!("{m}月{d}日")
    } else {
      format!("{y}/{m}/{d}")
    }
  }
}

fn format_divider_time(ms: u64) -> String {
  if ms == 0 {
    return String::new();
  }
  let now = now_ms();
  let (ny, nm, nd, _, _) = local_date(now);
  let (y, m, d, hh, mm) = local_date(ms);
  let t = format!("{hh:02}:{mm:02}");
  if y == ny && m == nm && d == nd {
    t
  } else if y == ny {
    format!("{m}月{d}日 {t}")
  } else {
    format!("{y}年{m}月{d}日 {t}")
  }
}

fn same_day(a: u64, b: u64) -> bool {
  if a == 0 || b == 0 {
    return false;
  }
  let (ay, am, ad, _, _) = local_date(a);
  let (by, bm, bd, _, _) = local_date(b);
  ay == by && am == bm && ad == bd
}

fn preview_of(msg: &Value) -> String {
  let content = jstr(msg, "content").trim();
  let media = msg.get("media").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0);
  let mut text = if !content.is_empty() {
    content.split_whitespace().collect::<Vec<_>>().join(" ")
  } else if media > 0 {
    "[附件]".to_string()
  } else {
    String::new()
  };
  if text.chars().count() > 60 {
    text = text.chars().take(60).collect::<String>() + "…";
  }
  if jstr(msg, "role") == "user" {
    format!("我: {text}")
  } else {
    let name = jstr(msg, "senderName").trim();
    if !name.is_empty() && content.is_empty() {
      format!("{name}: {text}")
    } else {
      text
    }
  }
}

const DELIVERED_NO_REPLY_ERRORS: &[&str] = &[
  "Cue 未返回有效回复",
  "Hark 协议拉取回复超时，请稍后重试或切回网页会话",
  "Muse 原生协议暂未收到完整回复（可能服务端处理超时或长连接中断），请点击「同步回复」或稍后重试",
  "Dot 暂未返回有效回复，建议稍后重试",
  "Dot 聊天房间暂未返回回复，请稍后重试",
  "Gemini 未返回有效内容，请检查代理或重新导入 Cookie",
  "小豆未返回有效文本内容",
  "等待 Pickle 回复超时",
  "Pickle 实时流已断开",
];

fn parse_quoted(content: &str) -> Option<(String, String, String)> {
  // 返回 (sender, text, rest) —— 对齐 lib/replyQuote.ts parseQuotedContent
  const QUOTE_PREFIX: &str = "> [引用 ";
  let norm = content.replace("\r\n", "\n").replace('\r', "\n");
  let lines: Vec<&str> = norm.split('\n').collect();
  if !lines.first().map(|l| l.starts_with(QUOTE_PREFIX)).unwrap_or(false) {
    return None;
  }
  let mut quote_lines: Vec<String> = Vec::new();
  let mut i = 0;
  while i < lines.len() {
    let line = lines[i];
    if !line.starts_with('>') {
      break;
    }
    let stripped = line.strip_prefix("> ").or_else(|| line.strip_prefix('>')).unwrap_or(line);
    quote_lines.push(stripped.to_string());
    i += 1;
  }
  let joined = quote_lines.join("\n");
  let inner = joined.strip_prefix("[引用 ")?.strip_suffix(']')?;
  let (sender, text) = inner.split_once('：')?;
  let rest = lines[i..].join("\n").trim_start_matches('\n').to_string();
  Some((sender.trim().to_string(), text.to_string(), rest))
}

fn build_quoted_content(sender: &str, text: &str, reply: &str) -> String {
  let sender = if sender.trim().is_empty() { "对方" } else { sender.trim() };
  let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
  let mut lines: Vec<&str> = normalized.split('\n').collect();
  while lines.len() > 1 && lines.last() == Some(&"") {
    lines.pop();
  }
  let n = lines.len();
  let quoted: Vec<String> = lines
    .iter()
    .enumerate()
    .map(|(idx, line)| {
      let lead = if idx == 0 {
        format!("> [引用 {sender}：{line}")
      } else {
        format!("> {line}")
      };
      if idx + 1 == n {
        format!("{lead}]")
      } else {
        lead
      }
    })
    .collect();
  let body = reply.trim_start();
  let block = quoted.join("\n");
  if body.is_empty() {
    block
  } else {
    format!("{block}\n\n{body}")
  }
}

// 头像预设（官方同款列表；Slint 端以 emoji / logo 呈现）
pub const CUE_AVATAR_PRESETS: &[(&str, &str, &str, (u8, u8, u8))] = &[
  ("cue", "Cue 官方", "@cue", (61, 139, 255)),
  ("cue-bot-blue", "官方蓝机器人", "🤖", (61, 139, 255)),
  ("cue-bot-solid", "官方蓝底", "🤖", (61, 139, 255)),
  ("cue-bot-dark", "官方暗夜", "🤖", (31, 36, 48)),
  ("mascot-blue", "可爱蓝", "🔵", (95, 159, 232)),
  ("mascot-coral", "爱心红", "❤️", (219, 102, 90)),
  ("mascot-brown", "暖棕熊", "🐻", (170, 122, 100)),
  ("mascot-slate", "石板猫", "🐱", (140, 140, 140)),
  ("mascot-yellow", "太阳黄", "☀️", (239, 182, 60)),
  ("mascot-mint", "薄荷花", "🌸", (98, 212, 168)),
  ("mascot-purple", "葡萄星", "⭐", (167, 139, 250)),
  ("mascot-orange", "蜜桃滴", "💧", (255, 162, 92)),
  ("mascot-teal", "青碧云", "☁️", (66, 201, 195)),
  ("mascot-crown", "皇冠金", "👑", (239, 182, 60)),
  ("blue-bot", "蓝机器人", "🤖", (59, 130, 246)),
  ("violet-brain", "紫思考", "🧠", (139, 92, 246)),
  ("teal-case", "青公文", "💼", (20, 184, 166)),
  ("amber-chart", "橙分析", "📊", (245, 158, 11)),
  ("rose-pen", "玫文案", "✍️", (236, 72, 153)),
  ("cyan-code", "青代码", "💻", (6, 182, 212)),
  ("green-leaf", "绿叶子", "🌿", (34, 197, 94)),
  ("slate-star", "灰星标", "⭐", (100, 116, 139)),
];

fn resolve_cue_avatar(
  avatars: &HashMap<String, String>,
  agent_uid: &str,
  agent_name: &str,
) -> (String, slint::Color) {
  let mut pref = String::new();
  let uid = agent_uid.trim();
  let name = agent_name.trim();
  if !uid.is_empty() {
    if let Some(v) = avatars.get(uid) {
      pref = v.clone();
    }
  }
  if pref.is_empty() && !name.is_empty() {
    if let Some(v) = avatars.get(&format!("name:{name}")) {
      pref = v.clone();
    }
  }
  if let Some(rest) = pref.strip_prefix("img:") {
    if let Some(slot) = cue_img_slot_for(rest.trim()) {
      return (format!("@img{slot}"), slint::Color::from_rgb_u8(96, 96, 110));
    }
  }
  if let Some(rest) = pref.strip_prefix("glyph:") {
    if !rest.trim().is_empty() {
      return (rest.trim().to_string(), slint::Color::from_rgb_u8(96, 96, 110));
    }
  }
  if let Some((_, _, glyph, (r, g, b))) = CUE_AVATAR_PRESETS.iter().find(|(id, ..)| *id == pref) {
    return ((*glyph).to_string(), slint::Color::from_rgb_u8(*r, *g, *b));
  }
  // 默认：名字含 cue / Manus → Cue 官方 logo
  if name.eq_ignore_ascii_case("cue") || name.eq_ignore_ascii_case("manus") {
    return ("@cue".to_string(), slint::Color::from_rgb_u8(61, 139, 255));
  }
  let mut hash: u32 = 0;
  for ch in name.chars() {
    hash = hash.wrapping_mul(31).wrapping_add(ch as u32);
  }
  let palette = [
    (59, 130, 246),
    (139, 92, 246),
    (20, 184, 166),
    (245, 158, 11),
    (236, 72, 153),
    (6, 182, 212),
    (34, 197, 94),
  ];
  let (r, g, b) = palette[(hash as usize) % palette.len()];
  (String::new(), slint::Color::from_rgb_u8(r, g, b))
}

// ---------------------------------------------------------------------------
// 快照查询
// ---------------------------------------------------------------------------
fn snap_account<'a>(snap: &'a Value, pid: &str, uuid: &str) -> Option<&'a Value> {
  snap
    .get("accounts")
    .and_then(Value::as_array)?
    .iter()
    .find(|a| jstr(a, "providerId") == pid && jstr(a, "uuid") == uuid)
}

fn snap_group<'a>(snap: &'a Value, gid: &str) -> Option<&'a Value> {
  snap
    .get("groupChats")
    .and_then(Value::as_array)?
    .iter()
    .find(|g| jstr(g, "id") == gid)
}

fn snap_direct_chat<'a>(snap: &'a Value, pid: &str, uuid: &str) -> Option<&'a Value> {
  snap
    .get("cueDirectChats")
    .and_then(Value::as_array)?
    .iter()
    .find(|c| {
      let cpid = {
        let raw = jstr(c, "providerId");
        if raw.is_empty() { "cue" } else { raw }
      };
      cpid == pid && jstr(c, "accountUuid") == uuid
    })
}

fn provider_short(snap: &Value, pid: &str) -> String {
  snap
    .get("providers")
    .and_then(Value::as_array)
    .and_then(|arr| {
      arr
        .iter()
        .find(|p| jstr(p, "id") == pid)
        .map(|p| {
          let sn = jstr(p, "shortName");
          if sn.is_empty() {
            jstr(p, "name").to_string()
          } else {
            sn.to_string()
          }
        })
    })
    .filter(|x| !x.is_empty())
    .unwrap_or_else(|| provider_label(pid).to_string())
}

fn split_slot_key(key: &str) -> (char, String, String) {
  // "a:<pid>:<uuid>" | "g:<gid>"
  if let Some(rest) = key.strip_prefix("a:") {
    if let Some((pid, uuid)) = rest.split_once(':') {
      return ('a', pid.to_string(), uuid.to_string());
    }
  }
  if let Some(gid) = key.strip_prefix("g:") {
    return ('g', gid.to_string(), String::new());
  }
  ('?', String::new(), String::new())
}

fn account_key(pid: &str, uuid: &str) -> String {
  format!("a:{pid}:{uuid}")
}

fn group_key(gid: &str) -> String {
  format!("g:{gid}")
}

// ---------------------------------------------------------------------------
// 命令调用助手
// ---------------------------------------------------------------------------
fn camel_to_snake(k: &str) -> String {
  let mut out = String::with_capacity(k.len() + 4);
  for ch in k.chars() {
    if ch.is_ascii_uppercase() {
      out.push('_');
      out.push(ch.to_ascii_lowercase());
    } else {
      out.push(ch);
    }
  }
  out
}

/// core 的 `dispatch` 按 Rust 形参名（snake_case）取顶层参数；这里统一把顶层 camelCase 键转为 snake_case。
/// 嵌套值（如 attachments / members 数组里的结构体字段）原样保留。
fn normalize_args(args: Value) -> Value {
  match args {
    Value::Object(map) => {
      let mut out = serde_json::Map::new();
      for (k, v) in map {
        out.insert(camel_to_snake(&k), v);
      }
      Value::Object(out)
    }
    other => other,
  }
}

pub fn run_cmd<F>(ctx: &Arc<AppCtx>, cmd: &'static str, args: Value, on_done: F)
where
  F: FnOnce(&Arc<AppCtx>, Result<Value, String>) + Send + 'static,
{
  let args = normalize_args(args);
  let ctx2 = Arc::clone(ctx);
  ctx.rt.spawn(async move {
    let res = alan_core::dispatch(cmd, args).await;
    let ctx3 = Arc::clone(&ctx2);
    let _ = slint::invoke_from_event_loop(move || {
      on_done(&ctx3, res);
    });
  });
}

fn toast_on_ui(ctx: &Arc<AppCtx>, msg: &str) {
  let mut st = ctx.state.lock().unwrap();
  st.toast = Some((msg.to_string(), Instant::now()));
}

pub fn toast(ctx: &Arc<AppCtx>, msg: &str) {
  let ctx2 = Arc::clone(ctx);
  let m = msg.to_string();
  let _ = slint::invoke_from_event_loop(move || {
    toast_on_ui(&ctx2, &m);
    refresh_now(&ctx2);
  });
}

fn maybe_apply_snapshot_result(ctx: &Arc<AppCtx>, res: &Result<Value, String>) -> bool {
  match res {
    Ok(v) => {
      let snap = if v.get("accounts").is_some() && v.get("providers").is_some() {
        Some(v.clone())
      } else if let Some(inner) = v.get("snapshot") {
        if inner.get("accounts").is_some() {
          Some(inner.clone())
        } else {
          None
        }
      } else {
        None
      };
      if let Some(snap) = snap {
        apply_snapshot(ctx, snap);
        true
      } else {
        false
      }
    }
    Err(_) => false,
  }
}

fn run_cmd_snapshot(ctx: &Arc<AppCtx>, cmd: &'static str, args: Value) {
  run_cmd(ctx, cmd, args, move |ctx, res| {
    match &res {
      Ok(_) => {
        maybe_apply_snapshot_result(ctx, &res);
      }
      Err(e) => {
        let msg = e.chars().take(120).collect::<String>();
        toast_on_ui(ctx, &format!("操作失败：{msg}"));
      }
    }
    refresh_now(ctx);
  });
}

// ---------------------------------------------------------------------------
// 快照应用
// ---------------------------------------------------------------------------
pub fn apply_snapshot(ctx: &Arc<AppCtx>, snap: Value) {
  let mut st = ctx.state.lock().unwrap();
  let version = snap.get("stateVersion").and_then(Value::as_u64).unwrap_or(0);
  if version != 0 && version < st.version {
    return;
  }
  st.version = version;
  let platform = jstr(&snap, "platform").to_string();
  // 计算未读 / 已读
  let mut unread: HashMap<String, i32> = HashMap::new();
  let open_conv_keys: HashSet<String> = st
    .slots
    .iter()
    .flatten()
    .filter_map(|k| slot_to_conv_key(&st, &snap, k))
    .collect();
  let mut read_add: Vec<String> = Vec::new();
  // 群聊
  if let Some(groups) = snap.get("groupChats").and_then(Value::as_array) {
    for g in groups {
      let gid = jstr(g, "id");
      if gid.is_empty() {
        continue;
      }
      let conv_key = format!("group:{gid}");
      let msgs = g.get("messages").and_then(Value::as_array).cloned().unwrap_or_default();
      let last_ts = msgs
        .iter()
        .map(|m| m.get("createdAtMs").and_then(Value::as_u64).unwrap_or(0))
        .max()
        .unwrap_or(0);
      let hidden = st.prefs.hidden_convs.get(&conv_key).copied().unwrap_or(0);
      let _ = hidden;
      let seen = st.last_seen.get(&conv_key).copied().unwrap_or(0);
      if open_conv_keys.contains(&conv_key) {
        if last_ts > seen {
          st.last_seen.insert(conv_key.clone(), last_ts);
        }
        for m in &msgs {
          if jstr(m, "status") == "done" && !jstr(m, "content").trim().is_empty() {
            read_add.push(format!("{conv_key}|{}", jstr(m, "id")));
          }
        }
      } else {
        let n = msgs
          .iter()
          .filter(|m| {
            let ts = m.get("createdAtMs").and_then(Value::as_u64).unwrap_or(0);
            ts > seen && (jstr(m, "role") != "user" || true)
          })
          .count() as i32;
        if n > 0 {
          unread.insert(conv_key.clone(), n.min(99));
        }
      }
    }
  }
  // 直聊
  if let Some(chats) = snap.get("cueDirectChats").and_then(Value::as_array) {
    for c in chats {
      let raw_pid = jstr(c, "providerId");
      let pid = if raw_pid.is_empty() { "cue" } else { raw_pid };
      let uuid = jstr(c, "accountUuid");
      let conv_key = format!("direct:{pid}:{uuid}");
      let msgs = c.get("messages").and_then(Value::as_array).cloned().unwrap_or_default();
      let last_ts = msgs
        .iter()
        .map(|m| m.get("createdAtMs").and_then(Value::as_u64).unwrap_or(0))
        .max()
        .unwrap_or(0);
      let topic_id = jstr(c, "activeTopicId");
      let owner = format!("direct:{pid}:{uuid}:{topic_id}");
      let seen = st.last_seen.get(&conv_key).copied().unwrap_or(0);
      if open_conv_keys.contains(&conv_key) {
        if last_ts > seen {
          st.last_seen.insert(conv_key.clone(), last_ts);
        }
        for m in &msgs {
          if jstr(m, "status") == "done" && !jstr(m, "content").trim().is_empty() {
            read_add.push(format!("{owner}|{}", jstr(m, "id")));
          }
        }
      } else {
        let n = msgs
          .iter()
          .filter(|m| {
            let ts = m.get("createdAtMs").and_then(Value::as_u64).unwrap_or(0);
            ts > seen
          })
          .count() as i32;
        if n > 0 {
          unread.insert(conv_key, n.min(99));
        }
      }
    }
  }
  for k in read_add {
    st.read_msgs.insert(k);
  }
  if st.read_msgs.len() > 3000 {
    // 简单截断（保持上限）
    let excess = st.read_msgs.len() - 3000;
    let drop_keys: Vec<String> = st.read_msgs.iter().take(excess).cloned().collect();
    for k in drop_keys {
      st.read_msgs.remove(&k);
    }
  }
  st.unread = unread;
  st.snapshot = Some(snap);
  let _ = platform;
  st.prefs_dirty = true;
}

fn slot_to_conv_key(st: &AppState, snap: &Value, slot_key: &str) -> Option<String> {
  let (kind, a, b) = split_slot_key(slot_key);
  let _ = st;
  match kind {
    'a' => {
      let _ = snap_account(snap, &a, &b)?;
      Some(format!("direct:{a}:{b}"))
    }
    'g' => Some(format!("group:{a}")),
    _ => None,
  }
}

// ---------------------------------------------------------------------------
// 视图模型构建
// ---------------------------------------------------------------------------
fn slot_item_default(slot: i32) -> SlotItem {
  SlotItem {
    slot,
    kind: 0,
    key: SharedString::default(),
    title: SharedString::default(),
    provider: SharedString::default(),
    initial: SharedString::default(),
    avatar_glyph: SharedString::default(),
    avatar_color: slint::Color::from_rgb_u8(142, 142, 147),
    presence_tone: 0,
    mode: SharedString::from("协议"),
    supports_mode: false,
    quota: SharedString::default(),
    node: SharedString::default(),
    fp_seed: SharedString::default(),
    fp_running: false,
    fp_status: SharedString::default(),
    fp_proxy: SharedString::default(),
    fp_timezone: SharedString::default(),
    fp_lang: SharedString::default(),
    auth_offline: false,
    is_cue: false,
    is_auth_window_provider: false,
    hint: SharedString::default(),
    hint_ok: false,
    busy: false,
    has_topic: false,
    topic_title: SharedString::default(),
    cue_agent_uid: SharedString::default(),
    cue_agent_name: SharedString::default(),
    cue_agent_count: 0,
    typing_line: SharedString::default(),
    draft_seed: SharedString::default(),
    has_quote: false,
    quote_sender: SharedString::default(),
    quote_text: SharedString::default(),
    multi: false,
    multi_count: 0,
    workflow_label: SharedString::default(),
    members_count: 0,
    att_count: 0,
  }
}

fn route_label(snap: &Value, acc: &Value) -> String {
  let uuid = jstr(acc, "uuid");
  let pid = jstr(acc, "providerId");
  // 优先延迟缓存中的 routeLabel（若存在）
  if let Some(pool_id) = acc.get("proxyPoolId").and_then(Value::as_str).filter(|x| !x.trim().is_empty()) {
    let pool_name = snap
      .get("proxyPools")
      .and_then(Value::as_array)
      .and_then(|arr| arr.iter().find(|p| jstr(p, "id") == pool_id))
      .map(|p| jstr(p, "name").to_string())
      .unwrap_or_else(|| "代理池".to_string());
    if let Some(node_id) = acc.get("proxyPoolNodeId").and_then(Value::as_str).filter(|x| !x.trim().is_empty()) {
      let node_name = snap
        .get("proxyPools")
        .and_then(Value::as_array)
        .and_then(|arr| arr.iter().find(|p| jstr(p, "id") == pool_id))
        .and_then(|p| p.get("subscriptionNodes").and_then(Value::as_array))
        .and_then(|arr| arr.iter().find(|n| jstr(n, "id") == node_id))
        .map(|n| jstr(n, "name").to_string());
      if let Some(n) = node_name {
        return format!("{pool_name} · {n}");
      }
    }
    return pool_name;
  }
  let _ = (uuid, pid);
  let proxy = jstr(acc, "proxyUrl").trim();
  if proxy.is_empty() {
    return "直连".to_string();
  }
  // 隐藏凭据，只显示 host:port
  if let Ok(u) = url::Url::parse(proxy) {
    let host = u.host_str().unwrap_or("");
    let port = u.port().map(|p| format!(":{p}")).unwrap_or_default();
    if !host.is_empty() {
      return format!("{host}{port}");
    }
  }
  "独立代理".to_string()
}

fn lang_label(acc: &Value) -> String {
  match acc.get("launchLang").and_then(Value::as_str).unwrap_or("").trim() {
    "" => "跟随系统 / 代理".to_string(),
    "system" => "跟随系统".to_string(),
    "proxy" => "跟随代理".to_string(),
    other => other.to_string(),
  }
}

fn build_slot_item(g: &BuildCtx, i: usize) -> SlotItem {
  let mut item = slot_item_default(i as i32);
  let Some(key) = g.state.slots[i].clone() else {
    return item;
  };
  item.key = SharedString::from(key.clone());
  item.draft_seed = SharedString::from(g.state.drafts.get(&key).cloned().unwrap_or_default());
  if let Some(q) = &g.state.quotes[i] {
    item.has_quote = true;
    item.quote_sender = SharedString::from(q.sender.clone());
    item.quote_text = SharedString::from(q.text.clone());
  }
  item.multi = g.state.multi_mode[i];
  item.multi_count = g.state.multi_checked[i].len() as i32;
  item.att_count = g.state.attachments[i].len() as i32;
  item.busy = g.state.slot_busy[i];
  if let Some((ok, h)) = &g.state.slot_hint[i] {
    item.hint = SharedString::from(h.clone());
    item.hint_ok = *ok;
  }
  let (kind, a, b) = split_slot_key(&key);
  match kind {
    'g' => {
      let gid = a;
      let Some(group) = snap_group(g.snap, &gid) else {
        return slot_item_default(i as i32);
      };
      let name = jstr(group, "name").to_string();
      item.kind = 2;
      item.title = SharedString::from(if name.is_empty() { "群聊".to_string() } else { name.clone() });
      item.provider = SharedString::from("群聊");
      item.initial = SharedString::from(initial_of(&name));
      item.avatar_color = group_color(&gid);
      item.presence_tone = 1;
      item.members_count = group.get("members").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0) as i32;
      item.workflow_label = SharedString::from(jstr(group, "workflowMode").to_string());
      item.cue_agent_uid = SharedString::from(gid.clone());
    }
    'a' => {
      let (pid, uuid) = (a, b);
      if pid == "pickle" {
        return slot_item_default(i as i32);
      }
      let Some(acc) = snap_account(g.snap, &pid, &uuid) else {
        return slot_item_default(i as i32);
      };
      let platform = jstr(g.snap, "platform");
      let native = uses_native_direct_stage(acc, platform);
      item.kind = if native { 1 } else { 3 };
      item.title = SharedString::from(alias_of(acc));
      item.provider = SharedString::from(provider_short(g.snap, &pid));
      item.initial = SharedString::from(initial_of(&alias_of(acc)));
      item.avatar_color = avatar_color(&pid);
      item.presence_tone = presence_of(acc);
      item.supports_mode = supports_lightweight_mode(acc, platform);
      item.mode = SharedString::from(if native { "协议" } else { "网页" });
      item.is_cue = pid == "cue";
      item.auth_offline = jstr(acc, "authState") == "logged_out";
      item.is_auth_window_provider = matches!(pid.as_str(), "cue" | "dot" | "gemini" | "pickle");
      let (_, pill) = quota_line(acc, jstr(acc, "authState"));
      item.quota = SharedString::from(pill);
      item.node = SharedString::from(route_label(g.snap, acc));
      if native {
        // Cue 当前 Agent
        if let Some(agents) = acc.get("cueAgents").and_then(Value::as_array) {
          let active_uid = acc.get("activeCueAgentUid").and_then(Value::as_str).unwrap_or("");
          let active = agents
            .iter()
            .find(|a| jstr(a, "agentUid") == active_uid && !active_uid.is_empty())
            .or_else(|| agents.iter().find(|a| !jb(a, "isChannel")))
            .or_else(|| agents.first());
          if let Some(a) = active {
            item.cue_agent_uid = SharedString::from(jstr(a, "agentUid").to_string());
            item.cue_agent_name = SharedString::from(jstr(a, "name").to_string());
            let (glyph, color) = resolve_cue_avatar(&g.state.prefs.cue_avatars, jstr(a, "agentUid"), jstr(a, "name"));
            item.avatar_glyph = SharedString::from(glyph);
            item.avatar_color = color;
          }
          item.cue_agent_count = agents.len() as i32;
        }
        if let Some(chat) = snap_direct_chat(g.snap, &pid, &uuid) {
          let topics = chat.get("archivedTopics").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0);
          let topic_title = jstr(chat, "activeTopicTitle").to_string();
          let active_topic = jstr(chat, "activeTopicId").to_string();
          if pid == "cue" && (topics > 0 || !topic_title.is_empty() || !active_topic.is_empty()) {
            item.has_topic = true;
            item.topic_title = SharedString::from(if topic_title.is_empty() { "默认话题".to_string() } else { topic_title });
          }
        }
        if pid == "cue" {
          if let Some(typing) = g.snap.get("cueStreamTyping").and_then(|v| v.get(&uuid)) {
            let names: Vec<String> = typing
              .get("names")
              .and_then(Value::as_array)
              .map(|arr| arr.iter().filter_map(|n| n.as_str().map(|x| x.to_string())).collect())
              .unwrap_or_default();
            if !names.is_empty() {
              item.typing_line = SharedString::from(format!("{} 输入中…", names.join("、")));
            }
          }
        }
      } else {
        // 网页状态卡
        let fp = g.state.fp_states.get(&uuid);
        let running = fp.map(|v| jb(v, "running")).unwrap_or(false) || g.state.fp_running.contains(&uuid);
        item.fp_running = running;
        if let Some(fp) = fp {
          let seed = fp.get("seed").and_then(Value::as_u64).unwrap_or(0);
          let custom = jb(fp, "customSeed");
          item.fp_seed = SharedString::from(format!("FP #{seed}{}", if custom { " · 自定义" } else { "" }));
          item.fp_status = SharedString::from(if g.state.slot_busy[i] {
            "启动中".to_string()
          } else if running {
            "浏览器窗口运行中".to_string()
          } else {
            "已休眠释放".to_string()
          });
        } else {
          item.fp_status = SharedString::from(if g.state.slot_busy[i] { "启动中" } else { "查询中…" });
        }
        item.fp_proxy = SharedString::from(route_label(g.snap, acc));
        item.fp_timezone = SharedString::from(acc.get("timezone").and_then(Value::as_str).unwrap_or("").to_string());
        item.fp_lang = SharedString::from(lang_label(acc));
      }
    }
    _ => {}
  }
  item
}

struct BuildCtx<'a> {
  snap: &'a Value,
  state: &'a AppState,
  collapsed: &'a HashSet<String>,
}

fn build_rows(g: &BuildCtx) -> Vec<RowItem> {
  let snap = g.snap;
  let mut rows: Vec<RowItem> = Vec::new();
  let q = g.state.search.trim().to_lowercase();
  let rail = g.state.rail;
  let platform = jstr(snap, "platform").to_string();
  let opened_keys: HashSet<String> = g.state.slots.iter().flatten().cloned().collect();
  let active_key = g.state.slots[g.state.active_slot].clone().unwrap_or_default();

  let single_account_row = |pid: &str, acc: &Value| -> RowItem {
    let uuid = jstr(acc, "uuid");
    let key = account_key(pid, uuid);
    let alias = alias_of(acc);
    let auth = jstr(acc, "authState");
    let native = uses_native_direct_stage(acc, &platform);
    let (quota, _) = quota_line(acc, auth);
    let lat = g.state.latencies.get(&format!("{pid}:{uuid}"));
    let (latency, latency_tone) = match lat {
      Some(l) => match jstr(l, "status") {
        "ok" => {
          let ms = l.get("latencyMs").and_then(Value::as_u64).unwrap_or(0);
          let tone = if ms < 300 { 1 } else if ms < 800 { 2 } else { 3 };
          (format!("{ms}ms"), tone)
        }
        "fail" => ("超时".to_string(), 3),
        "direct" => ("直连".to_string(), 0),
        _ => ("…".to_string(), 0),
      },
      None => (String::new(), 0),
    };
    let (glyph, color) = if pid == "cue" {
      if let Some(agents) = acc.get("cueAgents").and_then(Value::as_array) {
        let active_uid = acc.get("activeCueAgentUid").and_then(Value::as_str).unwrap_or("");
        let active = agents
          .iter()
          .find(|a| jstr(a, "agentUid") == active_uid && !active_uid.is_empty())
          .or_else(|| agents.iter().find(|a| !jb(a, "isChannel")))
          .or_else(|| agents.first());
        if let Some(a) = active {
          resolve_cue_avatar(&g.state.prefs.cue_avatars, jstr(a, "agentUid"), jstr(a, "name"))
        } else {
          (String::new(), avatar_color(pid))
        }
      } else {
        (String::new(), avatar_color(pid))
      }
    } else {
      (String::new(), avatar_color(pid))
    };
    let fp_running = is_web_capable_provider(pid) && (g.state.fp_running.contains(uuid) || g.state.fp_states.get(uuid).map(|v| jb(v, "running")).unwrap_or(false));
    RowItem {
      kind: 1,
      key: SharedString::from(key.clone()),
      title: SharedString::from(alias.clone()),
      meta: SharedString::default(),
      preview: SharedString::default(),
      initial: SharedString::from(initial_of(&alias)),
      avatar_glyph: SharedString::from(glyph),
      provider: SharedString::from(pid.to_string()),
      provider_label: SharedString::from(provider_short(snap, pid)),
      mode_label: SharedString::from(if native { "协议" } else { "网页" }),
      latency: SharedString::from(latency),
      latency_tone,
      quota: SharedString::from(quota),
      selected: active_key == key,
      opened: opened_keys.contains(&key),
      online: presence_of(acc) == 1,
      presence_tone: presence_of(acc),
      collapsed: false,
      avatar_color: color,
      unread: 0,
      pinned: g.state.prefs.pinned.contains(&key),
      running: fp_running,
      checked: g.state.checked.contains(&key),
      badge: SharedString::from(if auth == "logged_out" { "已退出" } else { "" }),
      removable: true,
      is_cue: pid == "cue",
      sub: SharedString::default(),
    }
  };

  if rail == 0 {
    // ---- 消息视图 ----
    struct Conv {
      key: String,
      title: String,
      preview: String,
      time: String,
      last_ts: u64,
      pinned: bool,
      unread: i32,
      is_group: bool,
      initial: String,
      color: slint::Color,
      provider: String,
    }
    let mut convs: Vec<Conv> = Vec::new();
    // 群聊
    if let Some(groups) = snap.get("groupChats").and_then(Value::as_array) {
      for grp in groups {
        let gid = jstr(grp, "id");
        if gid.is_empty() {
          continue;
        }
        let name = jstr(grp, "name");
        let title = if name.is_empty() { "群聊".to_string() } else { name.to_string() };
        let key = group_key(gid);
        let msgs = grp.get("messages").and_then(Value::as_array).cloned().unwrap_or_default();
        let last = msgs.last();
        let last_ts = msgs
          .iter()
          .map(|m| m.get("createdAtMs").and_then(Value::as_u64).unwrap_or(0))
          .max()
          .unwrap_or(0);
        let conv_key = format!("group:{gid}");
        if let Some(hidden) = g.state.prefs.hidden_convs.get(&conv_key) {
          if last_ts <= *hidden {
            continue;
          }
        }
        let preview = match last {
          Some(m) => {
            let sender = jstr(m, "senderName");
            let body = preview_of(m);
            if jstr(m, "role") == "user" {
              body
            } else if sender.is_empty() {
              body
            } else {
              format!("{sender}: {body}")
            }
          }
          None => format!("{} 位成员协同", grp.get("members").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0)),
        };
        if !q.is_empty()
          && !title.to_lowercase().contains(&q)
          && !preview.to_lowercase().contains(&q)
        {
          continue;
        }
        convs.push(Conv {
          key: key.clone(),
          title: title.clone(),
          preview,
          time: format_conv_time(last_ts),
          last_ts,
          pinned: g.state.prefs.pinned.contains(&key),
          unread: g.state.unread.get(&conv_key).copied().unwrap_or(0),
          is_group: true,
          initial: initial_of(&title),
          color: group_color(gid),
          provider: "群聊".to_string(),
        });
      }
    }
    // 直聊
    if let Some(accounts) = snap.get("accounts").and_then(Value::as_array) {
      for acc in accounts {
        let pid = jstr(acc, "providerId");
        let uuid = jstr(acc, "uuid");
        let Some(chat) = snap_direct_chat(snap, pid, uuid) else {
          continue;
        };
        let msgs = chat.get("messages").and_then(Value::as_array).cloned().unwrap_or_default();
        if msgs.is_empty() {
          continue;
        }
        let last = msgs.last();
        let last_ts = msgs
          .iter()
          .map(|m| m.get("createdAtMs").and_then(Value::as_u64).unwrap_or(0))
          .max()
          .unwrap_or(0);
        let conv_key = format!("direct:{pid}:{uuid}");
        if let Some(hidden) = g.state.prefs.hidden_convs.get(&conv_key) {
          if last_ts <= *hidden {
            continue;
          }
        }
        let alias = alias_of(acc);
        let preview = match last {
          Some(m) => preview_of(m),
          None => String::new(),
        };
        if !q.is_empty()
          && !alias.to_lowercase().contains(&q)
          && !preview.to_lowercase().contains(&q)
        {
          continue;
        }
        let key = account_key(pid, uuid);
        let (glyph_pref, color_pref) = if pid == "cue" {
          if let Some(agents) = acc.get("cueAgents").and_then(Value::as_array) {
            let active_uid = acc.get("activeCueAgentUid").and_then(Value::as_str).unwrap_or("");
            let active = agents
              .iter()
              .find(|a| jstr(a, "agentUid") == active_uid && !active_uid.is_empty())
              .or_else(|| agents.iter().find(|a| !jb(a, "isChannel")))
              .or_else(|| agents.first());
            if let Some(a) = active {
              resolve_cue_avatar(&g.state.prefs.cue_avatars, jstr(a, "agentUid"), jstr(a, "name"))
            } else {
              (String::new(), avatar_color(pid))
            }
          } else {
            (String::new(), avatar_color(pid))
          }
        } else {
          (String::new(), avatar_color(pid))
        };
        let _ = glyph_pref; // 会话行用首字母头像
        convs.push(Conv {
          key,
          title: alias.clone(),
          preview,
          time: format_conv_time(last_ts),
          last_ts,
          pinned: g.state.prefs.pinned.contains(&account_key(pid, uuid)),
          unread: g.state.unread.get(&conv_key).copied().unwrap_or(0),
          is_group: false,
          initial: initial_of(&alias),
          color: color_pref,
          provider: provider_short(snap, pid),
        });
      }
    }
    convs.sort_by(|a, b| b.pinned.cmp(&a.pinned).then(b.last_ts.cmp(&a.last_ts)));
    let pinned_convs: Vec<&Conv> = convs.iter().filter(|c| c.pinned).collect();
    let rest: Vec<&Conv> = convs.iter().filter(|c| !c.pinned).collect();
    let pinned_collapsed = g.collapsed.contains("__pinned_convs__") && q.is_empty();
    let make_conv_row = |c: &Conv| -> RowItem {
      let opened = if c.is_group {
        opened_keys.contains(&c.key)
      } else {
        opened_keys.contains(&c.key)
      };
      RowItem {
        kind: if c.is_group { 2 } else { 3 },
        key: SharedString::from(c.key.clone()),
        title: SharedString::from(c.title.clone()),
        meta: SharedString::from(c.time.clone()),
        preview: SharedString::from(c.preview.clone()),
        initial: SharedString::from(c.initial.clone()),
        avatar_glyph: SharedString::default(),
        provider: SharedString::from(c.provider.clone()),
        provider_label: SharedString::default(),
        mode_label: SharedString::default(),
        latency: SharedString::default(),
        latency_tone: 0,
        quota: SharedString::default(),
        selected: active_key == c.key,
        opened,
        online: false,
        presence_tone: 0,
        collapsed: false,
        avatar_color: c.color,
        unread: c.unread,
        pinned: c.pinned,
        running: false,
        checked: false,
        badge: SharedString::default(),
        removable: false,
        is_cue: false,
        sub: SharedString::default(),
      }
    };
    if !pinned_convs.is_empty() {
      rows.push(RowItem {
        kind: 0,
        key: SharedString::from("__pinned_convs__"),
        title: SharedString::from("置顶"),
        meta: SharedString::from(pinned_convs.len().to_string()),
        preview: SharedString::default(),
        initial: SharedString::default(),
        avatar_glyph: SharedString::default(),
        provider: SharedString::default(),
        provider_label: SharedString::default(),
        mode_label: SharedString::default(),
        latency: SharedString::default(),
        latency_tone: 0,
        quota: SharedString::default(),
        selected: false,
        opened: false,
        online: false,
        presence_tone: 0,
        collapsed: pinned_collapsed,
        avatar_color: slint::Color::from_rgb_u8(0, 0, 0),
        unread: 0,
        pinned: false,
        running: false,
        checked: false,
        badge: SharedString::default(),
        removable: false,
        is_cue: false,
        sub: SharedString::default(),
      });
      if !pinned_collapsed {
        for c in pinned_convs {
          rows.push(make_conv_row(c));
        }
      }
    }
    for c in rest {
      rows.push(make_conv_row(c));
    }
  } else {
    // ---- 通讯录视图 ----
    let accounts: Vec<&Value> = snap
      .get("accounts")
      .and_then(Value::as_array)
      .map(|arr| arr.iter().collect())
      .unwrap_or_default();
    // 置顶账号
    let pinned_accounts: Vec<&&Value> = accounts
      .iter()
      .filter(|a| g.state.prefs.pinned.contains(&account_key(jstr(a, "providerId"), jstr(a, "uuid"))))
      .filter(|a| {
        q.is_empty() || alias_of(a).to_lowercase().contains(&q)
      })
      .collect();
    let make_group_header = |key: &str, title: &str, count: usize, collapsed: bool| -> RowItem {
      RowItem {
        kind: 0,
        key: SharedString::from(key.to_string()),
        title: SharedString::from(title.to_string()),
        meta: SharedString::from(count.to_string()),
        preview: SharedString::default(),
        initial: SharedString::default(),
        avatar_glyph: SharedString::default(),
        provider: SharedString::default(),
        provider_label: SharedString::default(),
        mode_label: SharedString::default(),
        latency: SharedString::default(),
        latency_tone: 0,
        quota: SharedString::default(),
        selected: false,
        opened: false,
        online: false,
        presence_tone: 0,
        collapsed,
        avatar_color: slint::Color::from_rgb_u8(0, 0, 0),
        unread: 0,
        pinned: false,
        running: false,
        checked: false,
        badge: SharedString::default(),
        removable: false,
        is_cue: false,
        sub: SharedString::default(),
      }
    };
    if !pinned_accounts.is_empty() {
      let collapsed = g.collapsed.contains("__pinned__") && q.is_empty();
      rows.push(make_group_header("__pinned__", "置顶", pinned_accounts.len(), collapsed));
      if !collapsed {
        for acc in &pinned_accounts {
          rows.push(single_account_row(jstr(acc, "providerId"), acc));
        }
      }
    }
    // 群聊分组
    let groups: Vec<&Value> = snap
      .get("groupChats")
      .and_then(Value::as_array)
      .map(|arr| {
        arr
          .iter()
          .filter(|grp| {
            q.is_empty()
              || jstr(grp, "name").to_lowercase().contains(&q)
          })
          .collect()
      })
      .unwrap_or_default();
    if !groups.is_empty() {
      let collapsed = g.collapsed.contains("groups:all") && q.is_empty();
      rows.push(make_group_header("groups:all", "群聊", groups.len(), collapsed));
      if !collapsed {
        for grp in &groups {
          let gid = jstr(grp, "id");
          let name = jstr(grp, "name");
          let title = if name.is_empty() { "群聊".to_string() } else { name.to_string() };
          let key = group_key(gid);
          let msgs = grp.get("messages").and_then(Value::as_array);
          let last_ts = msgs
            .and_then(|arr| arr.iter().map(|m| m.get("createdAtMs").and_then(Value::as_u64).unwrap_or(0)).max())
            .unwrap_or(0);
          let members = grp.get("members").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0);
          rows.push(RowItem {
            kind: 2,
            key: SharedString::from(key.clone()),
            title: SharedString::from(title.clone()),
            meta: SharedString::from(format!("{members} 人")),
            preview: SharedString::from(format!("{members} 个 AI 成员 · 点击进入协同")),
            initial: SharedString::from(initial_of(&title)),
            avatar_glyph: SharedString::default(),
            provider: SharedString::from("群聊"),
            provider_label: SharedString::default(),
            mode_label: SharedString::default(),
            latency: SharedString::default(),
            latency_tone: 0,
            quota: SharedString::default(),
            selected: active_key == key,
            opened: opened_keys.contains(&key),
            online: false,
            presence_tone: 0,
            collapsed: false,
            avatar_color: group_color(gid),
            unread: g.state.unread.get(&format!("group:{gid}")).copied().unwrap_or(0),
            pinned: g.state.prefs.pinned.contains(&key),
            running: false,
            checked: false,
            badge: SharedString::default(),
            removable: false,
            is_cue: false,
            sub: SharedString::from(format_conv_time(last_ts)),
          });
        }
      }
    }
    // 平台分组
    let providers = snap
      .get("providers")
      .and_then(Value::as_array)
      .cloned()
      .unwrap_or_default();
    for p in &providers {
      let pid = jstr(p, "id");
      if pid.is_empty() {
        continue;
      }
      let label = {
        let sn = jstr(p, "shortName");
        let nm = jstr(p, "name");
        if !sn.is_empty() {
          sn.to_string()
        } else if !nm.is_empty() {
          nm.to_string()
        } else {
          provider_label(pid).to_string()
        }
      };
      let group_accounts: Vec<&Value> = accounts
        .iter()
        .filter(|a| jstr(a, "providerId") == pid)
        .copied()
        .filter(|a| q.is_empty() || alias_of(a).to_lowercase().contains(&q))
        .collect();
      if group_accounts.is_empty() {
        continue;
      }
      let gkey = format!("provider:{pid}");
      let collapsed = g.collapsed.contains(&gkey) && q.is_empty();
      rows.push(make_group_header(&gkey, &label, group_accounts.len(), collapsed));
      if collapsed {
        continue;
      }
      for acc in group_accounts {
        rows.push(single_account_row(pid, acc));
      }
    }
  }
  rows
}

fn styled_for(h: &mut UiHandles, id: &str, content: &str) -> slint::StyledText {
  if let Some((cached, st)) = h.styled.get(id) {
    if cached == content {
      return st.clone();
    }
  }
  let parsed = slint::StyledText::from_markdown(content)
    .unwrap_or_else(|_| slint::StyledText::from_plain_text(content));
  h.styled.insert(id.to_string(), (content.to_string(), parsed.clone()));
  // 控制缓存大小
  if h.styled.len() > 400 {
    let keys: Vec<String> = h.styled.keys().take(100).cloned().collect();
    for k in keys {
      h.styled.remove(&k);
    }
  }
  parsed
}

fn human_media_name(m: &Value) -> String {
  if let Some(n) = m.get("name").and_then(Value::as_str).filter(|x| !x.trim().is_empty()) {
    return n.to_string();
  }
  let url = jstr(m, "url");
  let clean = url.split('?').next().unwrap_or(url);
  let base = clean.rsplit('/').next().unwrap_or(clean);
  if base.is_empty() {
    "附件".to_string()
  } else {
    base.to_string()
  }
}

fn build_slot_messages(
  g: &BuildCtx,
  h: &mut UiHandles,
  slot_i: usize,
  key: &str,
  multi: bool,
  checked: &HashSet<String>,
) -> Vec<MsgItem> {
  let mut out: Vec<MsgItem> = Vec::new();
  let snap = g.snap;
  let (kind, a, b) = split_slot_key(key);
  let (msgs, owner, is_group): (Vec<Value>, String, bool) = match kind {
    'g' => {
      let Some(grp) = snap_group(snap, &a) else {
        return out;
      };
      (
        grp.get("messages").and_then(Value::as_array).cloned().unwrap_or_default(),
        format!("group:{a}"),
        true,
      )
    }
    'a' => {
      let pid = a.clone();
      let Some(chat) = snap_direct_chat(snap, &pid, &b) else {
        return out;
      };
      let topic_id = jstr(chat, "activeTopicId");
      (
        chat.get("messages").and_then(Value::as_array).cloned().unwrap_or_default(),
        format!("direct:{pid}:{b}:{topic_id}"),
        false,
      )
    }
    _ => return out,
  };
  let history_start = snap
    .get("historyStarts")
    .and_then(|hs| hs.get(&owner))
    .and_then(Value::as_u64)
    .unwrap_or(0) as usize;
  let older = g.state.older.get(key).cloned().unwrap_or_default();
  let has_older_more = history_start > 0 || !g.state.older_done.contains(key);
  if has_older_more && (history_start > 0 || g.state.older_cursor.get(key).copied().unwrap_or(0) > 0) {
    out.push(MsgItem {
      id: SharedString::from("load-older"),
      slot: slot_i as i32,
      kind: 3,
      hint: SharedString::from("加载更早消息"),
      tick: 1,
      ..msg_default(slot_i as i32)
    });
  }
  let mut all: Vec<Value> = Vec::new();
  all.extend(older);
  all.extend(msgs);
  let mut last_divider_ts: u64 = 0;
  let mut prev_ts: u64 = 0;
  let cue_agents: Vec<Value> = match kind {
    'a' => snap_account(snap, &a, &b)
      .and_then(|acc| acc.get("cueAgents").and_then(Value::as_array).cloned())
      .unwrap_or_default(),
    _ => Vec::new(),
  };
  let fallback_now = now_ms();
  for m in &all {
    let id = jstr(m, "id").to_string();
    let role = jstr(m, "role");
    let is_own = role == "user";
    let raw_ts = m.get("createdAtMs").and_then(Value::as_u64).unwrap_or(0);
    let base_ts = if raw_ts > 0 { raw_ts } else { fallback_now };
    let ts = base_ts.max(prev_ts);
    prev_ts = ts;
    // 时间分隔线（单调时间戳，绝不倒挂）
    if last_divider_ts == 0 || ts - last_divider_ts >= 5 * 60_000 || !same_day(last_divider_ts, ts) {
      let div_ts = ts.max(last_divider_ts);
      last_divider_ts = div_ts;
      out.push(MsgItem {
        id: SharedString::default(),
        slot: slot_i as i32,
        kind: 2,
        hint: SharedString::from(format_divider_time(div_ts)),
        tick: 1,
        ..msg_default(slot_i as i32)
      });
    }
    let status_raw = jstr(m, "status");
    let mut content = jstr(m, "content").to_string();
    if let Some(over) = g.state.stream.get(&id) {
      if over.len() > content.len() && matches!(status_raw, "sending" | "streaming" | "queued") {
        content = over.clone();
      }
    }
    let error = m.get("error").and_then(Value::as_str).unwrap_or("").trim().to_string();
    let is_fallback_text = content.trim() == "收到，主人";
    let is_old_fallback = status_raw == "error" && DELIVERED_NO_REPLY_ERRORS.contains(&error.as_str());
    let fallback = is_fallback_text || is_old_fallback;
    if fallback && is_old_fallback {
      content = "收到，主人".to_string();
    }
    let has_body = !content.trim().is_empty();
    let (status_kind, status_text): (i32, String) = if fallback {
      (0, String::new())
    } else {
      match status_raw {
        "sending" => (1, "思考中…".to_string()),
        "streaming" => (2, "输入中…".to_string()),
        "queued" => (3, "排队中…".to_string()),
        "waiting_approval" => (4, "待授权确认".to_string()),
        "needs_auth" => (5, "需重新授权".to_string()),
        "error" => (6, "发送失败".to_string()),
        _ => (0, String::new()),
      }
    };
    let media: Vec<Value> = m.get("media").and_then(Value::as_array).cloned().unwrap_or_default();
    let media_count = media.len();
    let mut media_fields: Vec<(String, String, String, String, String, String)> = Vec::new();
    for md in media.iter().take(3) {
      let local = md.get("localPath").and_then(Value::as_str).unwrap_or("").to_string();
      let url = md.get("url").and_then(Value::as_str).unwrap_or("").to_string();
      let thumb_src = if !local.is_empty() { local.clone() } else { url.clone() };
      media_fields.push((
        jstr(md, "kind").to_string(),
        human_media_name(md),
        format_bytes(md.get("sizeBytes").and_then(Value::as_u64).unwrap_or(0)),
        local,
        jstr(md, "kind").to_string(),
        format!("{}\u{1}{}", url, thumb_src),
      ));
    }
    while media_fields.len() < 3 {
      media_fields.push(Default::default());
    }
    let media_extra = if media_count > 3 {
      format!("另有 {} 个附件", media_count - 3)
    } else {
      String::new()
    };
    // 引用解析
    let mut body_text = content.clone();
    let mut has_quote = false;
    let (mut quote_sender, mut quote_text) = (String::new(), String::new());
    if is_own {
      if let Some((qs, qt, rest)) = parse_quoted(&content) {
        has_quote = true;
        quote_sender = qs;
        quote_text = qt;
        body_text = rest;
      }
    }
    // R7：旧版历史里的二进制乱码围栏折叠为一句提示
    if !is_own {
      body_text = fold_legacy_binary_garbage(&body_text);
    }
    let has_body_final = !body_text.trim().is_empty();
    let body = if has_body_final {
      styled_for(h, &id, &body_text)
    } else {
      slint::StyledText::default()
    };
    let sender = if is_own {
      "我".to_string()
    } else {
      jstr(m, "senderName").to_string()
    };
    // 头像
    let mut avatar_glyph = String::new();
    let mut avatar_col;
    let mut cue_agent_uid = String::new();
    let mut cue_agent_name = String::new();
    if is_own {
      avatar_col = slint::Color::from_rgb_u8(0, 122, 255);
    } else if kind == 'a' && a == "cue" {
      let prof = cue_agents.iter().find(|ag| jstr(ag, "name") == sender.trim());
      if let Some(p) = prof {
        cue_agent_uid = jstr(p, "agentUid").to_string();
        cue_agent_name = jstr(p, "name").to_string();
        let (glyph, col) = resolve_cue_avatar(&g.state.prefs.cue_avatars, &cue_agent_uid, &cue_agent_name);
        avatar_glyph = glyph;
        avatar_col = col;
      } else if sender.trim().eq_ignore_ascii_case("cue") {
        avatar_glyph = "@cue".to_string();
        avatar_col = slint::Color::from_rgb_u8(61, 139, 255);
      } else {
        let (glyph, col) = resolve_cue_avatar(&g.state.prefs.cue_avatars, "", &sender);
        avatar_glyph = glyph;
        avatar_col = col;
      }
    } else if kind == 'g' {
      let spid = m.get("sender").and_then(|x| x.get("providerId")).and_then(Value::as_str).unwrap_or("");
      avatar_col = avatar_color(spid);
    } else {
      avatar_col = avatar_color(&a);
    }
    let _ = &mut avatar_col;
    // 审批卡
    let approval = m.get("pendingApproval").filter(|v| !v.is_null());
    let has_approval = status_raw == "waiting_approval" && approval.is_some();
    let mut opt_count = 0;
    let mut opts: Vec<(String, String, bool)> = Vec::new();
    let (mut ap_summary, mut ap_mode, mut ap_ph) = (String::new(), String::new(), String::new());
    if let Some(ap) = approval {
      ap_summary = jstr(ap, "summary").to_string();
      ap_mode = jstr(ap, "inputMode").to_string();
      ap_ph = jstr(ap, "inputPlaceholder").to_string();
      if let Some(arr) = ap.get("options").and_then(Value::as_array) {
        for o in arr.iter().take(4) {
          opts.push((jstr(o, "label").to_string(), jstr(o, "decision").to_string(), jb(o, "destructive")));
        }
      }
      opt_count = opts.len() as i32;
    }
    while opts.len() < 4 {
      opts.push(Default::default());
    }
    let read = if is_own {
      status_raw == "done" || status_raw == "error"
    } else {
      status_raw == "done" && has_body_final && g.state.read_msgs.contains(&format!("{owner}|{id}"))
    };
    let show_cancel = !is_own && matches!(status_raw, "sending" | "streaming" | "queued");
    let show_retry = !is_own && status_raw == "error" && !fallback && !is_group;
    let show_sync = is_group && !is_own && status_raw == "error" && !fallback && m.get("sender").map(|v| !v.is_null()).unwrap_or(false);
    let pending_text = if !has_body_final && !fallback && media_count == 0 && !has_approval {
      match status_raw {
        "sending" => "已建立连接，正在思考…".to_string(),
        "streaming" => "正在输入回复内容…".to_string(),
        "queued" => "排队等待回复…".to_string(),
        _ => String::new(),
      }
    } else {
      String::new()
    };
    let tick: i32 = (content.len() as i32).wrapping_mul(31)
      + (status_raw.len() as i32)
      + if read { 7 } else { 0 }
      + if checked.contains(&id) { 13 } else { 0 }
      + if multi { 17 } else { 0 };
    out.push(MsgItem {
      id: SharedString::from(id.clone()),
      slot: slot_i as i32,
      kind: if is_own { 0 } else { 1 },
      sender: SharedString::from(sender.clone()),
      avatar_glyph: SharedString::from(avatar_glyph.clone()),
      avatar_color: avatar_col,
      body,
      has_body: has_body_final,
      raw: SharedString::from(content.clone()),
      status_kind,
      status_text: SharedString::from(status_text),
      error_text: SharedString::from(if fallback { String::new() } else { error.clone() }),
      pending_text: SharedString::from(pending_text),
      fallback,
      is_own,
      read,
      checked: checked.contains(&id),
      multi,
      show_cancel,
      show_retry,
      show_sync,
      has_approval,
      approval_summary: SharedString::from(ap_summary),
      approval_input_mode: SharedString::from(ap_mode),
      approval_placeholder: SharedString::from(ap_ph),
      approval_busy: false,
      opt_count,
      opt1_label: SharedString::from(opts[0].0.clone()),
      opt1_decision: SharedString::from(opts[0].1.clone()),
      opt1_danger: opts[0].2,
      opt2_label: SharedString::from(opts[1].0.clone()),
      opt2_decision: SharedString::from(opts[1].1.clone()),
      opt2_danger: opts[1].2,
      opt3_label: SharedString::from(opts[2].0.clone()),
      opt3_decision: SharedString::from(opts[2].1.clone()),
      opt3_danger: opts[2].2,
      opt4_label: SharedString::from(opts[3].0.clone()),
      opt4_decision: SharedString::from(opts[3].1.clone()),
      opt4_danger: opts[3].2,
      media_count: media_count as i32,
      m1_kind: SharedString::from(media_fields[0].0.clone()),
      m1_name: SharedString::from(media_fields[0].1.clone()),
      m1_size: SharedString::from(media_fields[0].2.clone()),
      m1_local: SharedString::from(media_fields[0].3.clone()),
      m1_id: SharedString::from(media_fields[0].4.clone()),
      m1_url: SharedString::from(media_fields[0].5.clone()),
      m2_kind: SharedString::from(media_fields[1].0.clone()),
      m2_name: SharedString::from(media_fields[1].1.clone()),
      m2_size: SharedString::from(media_fields[1].2.clone()),
      m2_local: SharedString::from(media_fields[1].3.clone()),
      m2_id: SharedString::from(media_fields[1].4.clone()),
      m2_url: SharedString::from(media_fields[1].5.clone()),
      m3_kind: SharedString::from(media_fields[2].0.clone()),
      m3_name: SharedString::from(media_fields[2].1.clone()),
      m3_size: SharedString::from(media_fields[2].2.clone()),
      m3_local: SharedString::from(media_fields[2].3.clone()),
      m3_id: SharedString::from(media_fields[2].4.clone()),
      m3_url: SharedString::from(media_fields[2].5.clone()),
      media_extra: SharedString::from(media_extra),
      has_quote,
      quote_sender: SharedString::from(quote_sender),
      quote_text: SharedString::from(quote_text),
      show_sender: true,
      cue_agent_uid: SharedString::from(cue_agent_uid),
      cue_agent_name: SharedString::from(cue_agent_name),
      hint: SharedString::default(),
      tick,
    });
  }
  out
}

fn msg_default(slot: i32) -> MsgItem {
  MsgItem {
    id: SharedString::default(),
    slot,
    kind: 0,
    sender: SharedString::default(),
    avatar_glyph: SharedString::default(),
    avatar_color: slint::Color::from_rgb_u8(142, 142, 147),
    body: slint::StyledText::default(),
    has_body: false,
    raw: SharedString::default(),
    status_kind: 0,
    status_text: SharedString::default(),
    error_text: SharedString::default(),
    pending_text: SharedString::default(),
    fallback: false,
    is_own: false,
    read: false,
    checked: false,
    multi: false,
    show_cancel: false,
    show_retry: false,
    show_sync: false,
    has_approval: false,
    approval_summary: SharedString::default(),
    approval_input_mode: SharedString::default(),
    approval_placeholder: SharedString::default(),
    approval_busy: false,
    opt_count: 0,
    opt1_label: SharedString::default(),
    opt1_decision: SharedString::default(),
    opt1_danger: false,
    opt2_label: SharedString::default(),
    opt2_decision: SharedString::default(),
    opt2_danger: false,
    opt3_label: SharedString::default(),
    opt3_decision: SharedString::default(),
    opt3_danger: false,
    opt4_label: SharedString::default(),
    opt4_decision: SharedString::default(),
    opt4_danger: false,
    media_count: 0,
    m1_kind: SharedString::default(),
    m1_name: SharedString::default(),
    m1_size: SharedString::default(),
    m1_local: SharedString::default(),
    m1_id: SharedString::default(),
    m1_url: SharedString::default(),
    m2_kind: SharedString::default(),
    m2_name: SharedString::default(),
    m2_size: SharedString::default(),
    m2_local: SharedString::default(),
    m2_id: SharedString::default(),
    m2_url: SharedString::default(),
    m3_kind: SharedString::default(),
    m3_name: SharedString::default(),
    m3_size: SharedString::default(),
    m3_local: SharedString::default(),
    m3_id: SharedString::default(),
    m3_url: SharedString::default(),
    media_extra: SharedString::default(),
    has_quote: false,
    quote_sender: SharedString::default(),
    quote_text: SharedString::default(),
    show_sender: false,
    cue_agent_uid: SharedString::default(),
    cue_agent_name: SharedString::default(),
    hint: SharedString::default(),
    tick: 0,
  }
}

pub fn refresh_now(ctx: &Arc<AppCtx>) {
  UI.with(|cell| {
    let mut borrow = cell.borrow_mut();
    let Some(h) = borrow.as_mut() else { return };
    let Some(ui) = h.ui.upgrade() else { return };
    let st = ctx.state.lock().unwrap();
    let Some(snap) = st.snapshot.clone() else {
      // 尚无快照：先给出空模型，避免界面空白无响应
      let app = ui.global::<App>();
      let slots: Vec<SlotItem> = (0..4).map(|i| slot_item_default(i)).collect();
      app.set_slots(ModelRc::new(VecModel::from(slots)));
      drop(st);
      return;
    };
    let g = BuildCtx {
      snap: &snap,
      state: &st,
      collapsed: &st.collapsed,
    };
    // 侧栏
    let rows = build_rows(&g);
    ui.set_rows(ModelRc::new(VecModel::from(rows)));
    ui.set_search_text(SharedString::from(st.search.clone()));
    ui.set_rail_index(st.rail);
    ui.set_sidebar_mode(if st.prefs.sidebar_mode.as_deref() == Some("contacts") { 1 } else { 0 });
    ui.set_batch_mode(st.batch_mode);
    ui.set_batch_count(st.checked.len() as i32);
    let total_unread: i32 = if st.rail == 0 {
      st.unread.values().sum()
    } else {
      st.unread.values().sum()
    };
    ui.set_total_unread(total_unread);
    ui.set_latency_loading(st.latency_loading);
    ui.set_sync_detail(SharedString::from(sync_summary(&snap)));
    ui.set_settings_detail(SharedString::from(settings_summary(&snap)));

    // 分屏格
    let slots: Vec<SlotItem> = (0..4).map(|i| build_slot_item(&g, i)).collect();
    let active_slot = st.active_slot as i32;
    let layout_mode = st.layout_mode as i32;
    let split_ratio = st.split_ratio;
    let grid_ratio = st.grid_ratio;

    // 消息（只给有内容的协议/群聊格）
    let mut all_msgs: Vec<MsgItem> = Vec::new();
    let mut msg_slot = -1i32;
    for i in 0..4 {
      if let Some(key) = st.slots[i].clone() {
        if slots[i].kind == 1 || slots[i].kind == 2 {
          let checked = st.multi_checked[i].clone();
          let mut m = build_slot_messages(&g, h, i, &key, st.multi_mode[i], &checked);
          all_msgs.append(&mut m);
          if msg_slot < 0 || st.active_slot == i {
            msg_slot = i as i32;
          }
        }
      }
    }
    // 附件
    let mut atts: Vec<AttItem> = Vec::new();
    for i in 0..4 {
      for a in &st.attachments[i] {
        atts.push(AttItem {
          id: SharedString::from(a.id.clone()),
          slot: i as i32,
          name: SharedString::from(a.name.clone()),
          size: SharedString::from(format_bytes(a.size)),
          kind: SharedString::from(a.kind.clone()),
          reading: false,
        });
      }
    }
    // 弹层
    let menu_kind = st.menu.kind;
    let menu_x = st.menu.x;
    let menu_y = st.menu.y;
    let menu_title = st.menu.title.clone();
    let menu_items = st.menu.items.clone();
    let dlg_kind = st.dlg.kind;
    let dlg_title = st.dlg.title.clone();
    let dlg_text = st.dlg.text.clone();
    let dlg_hint = st.dlg.hint.clone();
    let dlg_input = st.dlg.input.clone();
    let dlg_ok_text = st.dlg.ok_text.clone();
    let dlg_danger = st.dlg.danger;
    let dlg_items = st.dlg.items.clone();
    let picker_items: Vec<DlgItem> = if dlg_kind == 4 {
      CUE_AVATAR_PRESETS
        .iter()
        .map(|(id, label, glyph, (r, g, b))| DlgItem {
          id: SharedString::from(id.to_string()),
          label: SharedString::from(label.to_string()),
          sub: SharedString::default(),
          glyph: SharedString::from(glyph.to_string()),
          color: slint::Color::from_rgb_u8(*r, *g, *b),
          removable: false,
          checked: false,
          danger: false,
        })
        .collect()
    } else {
      Vec::new()
    };
    let toast_text = match &st.toast {
      Some((t, at)) if at.elapsed() < Duration::from_millis(1800) => t.clone(),
      _ => String::new(),
    };
    let r3 = build_round3_models(&st);
    drop(st);

    // 应用到 UI
    let app = ui.global::<App>();
    app.set_layout_mode(layout_mode);
    app.set_split_ratio(split_ratio);
    app.set_grid_ratio(grid_ratio);
    app.set_active_slot(active_slot);
    app.set_slots(ModelRc::new(VecModel::from(slots)));
    app.set_attachments(ModelRc::new(VecModel::from(atts)));
    app.set_chat_rev(app.get_chat_rev().wrapping_add(1));

    // 消息模型：同一槽位且 id 序列一致 → 仅增量更新变化的行（流式顺滑）
    let new_ids: Vec<String> = all_msgs.iter().map(|m| m.id.to_string()).collect();
    let new_ticks: Vec<i32> = all_msgs.iter().map(|m| m.tick).collect();
    let same_shape = msg_slot == h.msg_slot
      && h.msg_ids.len() == new_ids.len()
      && h.msg_ids == new_ids
      && h.msg_model.is_some();
    if same_shape {
      for (idx, m) in all_msgs.into_iter().enumerate() {
        if h.msg_ticks.get(idx).copied().unwrap_or(i32::MIN) != new_ticks[idx] {
          if let Some(model) = h.msg_model.as_ref() {
            model.set_row_data(idx, m);
          }
        }
      }
      h.msg_ticks = new_ticks;
    } else {
      let model: ModelRc<MsgItem> = ModelRc::new(VecModel::from(all_msgs));
      app.set_messages(model.clone());
      h.msg_model = Some(model);
      h.msg_ids = new_ids;
      h.msg_ticks = new_ticks;
      h.msg_slot = msg_slot;
    }

    ui.set_menu_kind(menu_kind);
    ui.set_menu_x(menu_x);
    ui.set_menu_y(menu_y);
    ui.set_menu_title(SharedString::from(menu_title));
    ui.set_menu_items(ModelRc::new(VecModel::from(menu_items)));
    ui.set_dlg_kind(dlg_kind);
    ui.set_dlg_title(SharedString::from(dlg_title));
    ui.set_dlg_text(SharedString::from(dlg_text));
    ui.set_dlg_hint(SharedString::from(dlg_hint));
    ui.set_dlg_input(SharedString::from(dlg_input));
    ui.set_dlg_ok_text(SharedString::from(dlg_ok_text));
    ui.set_dlg_danger(dlg_danger);
    ui.set_dlg_items(ModelRc::new(VecModel::from(dlg_items)));
    ui.set_picker_items(ModelRc::new(VecModel::from(picker_items)));
    ui.set_toast_text(SharedString::from(toast_text));
    apply_round3(&ui, r3);
  });
}

fn sync_summary(snap: &Value) -> String {
  let cf = snap.get("cfSyncStatus").cloned().unwrap_or(Value::Null);
  let connected = jb(&cf, "connected");
  let enabled = jb(&cf, "enabled");
  let err = cf.get("lastError").and_then(Value::as_str).unwrap_or("");
  let cloud = snap.get("cloudAccount").cloned().unwrap_or(Value::Null);
  let cloud_in = jb(&cloud, "loggedIn");
  let username = jstr(&cloud, "username");
  format!(
    "当前状态：Cloudflare 实时同步 {}（{}）· 云端账号 {} · Google Drive 状态将在第 3 回合接入{}",
    if enabled { "已启用" } else { "未启用" },
    if connected { "已连接" } else { "未连接" },
    if cloud_in { format!("已登录 {username}") } else { "未登录".to_string() },
    if err.is_empty() { String::new() } else { format!(" · 最近错误：{err}") }
  )
}

fn settings_summary(snap: &Value) -> String {
  let settings = snap.get("settings").cloned().unwrap_or(Value::Null);
  let theme = settings.get("themeMode").and_then(Value::as_str).unwrap_or("system");
  let lang = settings.get("language").and_then(Value::as_str).unwrap_or("zh-CN");
  let zoom = settings.get("uiZoomPercent").and_then(Value::as_u64).unwrap_or(100);
  format!("当前库内设置：主题 {theme} · 语言 {lang} · 界面缩放 {zoom}% · 全局快捷键 {}", if jb(snap, "globalShortcutActive") { "已注册" } else { "未注册" })
}

// ---------------------------------------------------------------------------
// 交互动作
// ---------------------------------------------------------------------------
fn set_slot_key(ctx: &Arc<AppCtx>, slot: usize, key: Option<String>) {
  let mut st = ctx.state.lock().unwrap();
  st.slots[slot] = key.clone();
  st.active_slot = slot;
  st.multi_mode[slot] = false;
  st.multi_checked[slot].clear();
  st.slot_hint[slot] = None;
  st.quotes[slot] = None;
  st.prefs_dirty = true;
  if let Some(k) = &key {
    // 打开会话 → 清未读 / 清除“移出消息列表”
    let conv_key = if let Some(gid) = k.strip_prefix("g:") {
      Some(format!("group:{gid}"))
    } else if let Some(rest) = k.strip_prefix("a:") {
      rest.split_once(':').map(|(pid, uuid)| format!("direct:{pid}:{uuid}"))
    } else {
      None
    };
    if let Some(ck) = conv_key {
      st.prefs.hidden_convs.remove(&ck);
      let snap = st.snapshot.clone();
      if let Some(snap) = snap {
        let last_ts = conv_last_ts(&snap, &ck);
        if last_ts > 0 {
          st.last_seen.insert(ck.clone(), last_ts);
        }
        st.unread.remove(&ck);
        // 标记助手消息已读
        let owner_prefix = if let Some(gid) = k.strip_prefix("g:") {
          format!("group:{gid}")
        } else if let Some(rest) = k.strip_prefix("a:") {
          if let Some((pid, uuid)) = rest.split_once(':') {
            let topic = snap_direct_chat(&snap, pid, uuid)
              .map(|c| jstr(c, "activeTopicId").to_string())
              .unwrap_or_default();
            format!("direct:{pid}:{uuid}:{topic}")
          } else {
            String::new()
          }
        } else {
          String::new()
        };
        if !owner_prefix.is_empty() {
          let msgs = conv_messages(&snap, &ck);
          for m in msgs {
            if jstr(&m, "status") == "done" && !jstr(&m, "content").trim().is_empty() {
              st.read_msgs.insert(format!("{owner_prefix}|{}", jstr(&m, "id")));
            }
          }
        }
      }
    }
  }
}

fn conv_last_ts(snap: &Value, conv_key: &str) -> u64 {
  conv_messages(snap, conv_key)
    .iter()
    .map(|m| m.get("createdAtMs").and_then(Value::as_u64).unwrap_or(0))
    .max()
    .unwrap_or(0)
}

fn conv_messages(snap: &Value, conv_key: &str) -> Vec<Value> {
  if let Some(gid) = conv_key.strip_prefix("group:") {
    return snap_group(snap, gid)
      .and_then(|g| g.get("messages").and_then(Value::as_array).cloned())
      .unwrap_or_default();
  }
  if let Some(rest) = conv_key.strip_prefix("direct:") {
    if let Some((pid, uuid)) = rest.split_once(':') {
      return snap_direct_chat(snap, pid, uuid)
        .and_then(|c| c.get("messages").and_then(Value::as_array).cloned())
        .unwrap_or_default();
    }
  }
  Vec::new()
}

pub fn open_key_in_slot(ctx: &Arc<AppCtx>, slot: usize, key: &str) {
  let (kind, pid, uuid) = split_slot_key(key);
  if kind == 'a' && pid == "pickle" {
    toast(ctx, "Pickle 账号不在本回合范围（保持不变）");
    return;
  }
  set_slot_key(ctx, slot, Some(key.to_string()));
  refresh_now(ctx);
  match kind {
    'g' => {
      run_cmd_snapshot(ctx, "select_group_chat", json!({ "groupId": pid }));
    }
    'a' => {
      let snap_opt = ctx.state.lock().unwrap().snapshot.clone();
      let Some(snap) = snap_opt else { return };
      let platform = jstr(&snap, "platform").to_string();
      let Some(acc) = snap_account(&snap, &pid, &uuid) else { return };
      let native = uses_native_direct_stage(acc, &platform);
      if native {
        // 协议舞台：通知 core 激活（写入 active_slot，刷新状态）
        run_cmd_snapshot(ctx, "switch_account", json!({ "providerId": pid, "uuid": uuid }));
      } else {
        // 路线 B：点开网页账号 → 直接弹出独立原生 Moltskin 159 大窗
        if is_web_capable_provider(&pid) {
          start_fp_launch(ctx, slot, &pid, &uuid);
        } else {
          refresh_fp_state(ctx, &uuid);
        }
      }
    }
    _ => {}
  }
  let mut st = ctx.state.lock().unwrap();
  if st.prefs_dirty {
    st.persist(&ctx.app_data_dir);
  }
}

fn refresh_fp_state(ctx: &Arc<AppCtx>, uuid: &str) {
  let uuid_s = uuid.to_string();
  run_cmd(ctx, "get_fp_account_state", json!({ "uuid": uuid_s }), move |ctx, res| {
    if let Ok(v) = res {
      let mut st = ctx.state.lock().unwrap();
      st.fp_states.insert(uuid_s.clone(), v);
    }
    refresh_now(ctx);
  });
}

fn start_fp_launch(ctx: &Arc<AppCtx>, slot: usize, pid: &str, uuid: &str) {
  {
    let mut st = ctx.state.lock().unwrap();
    st.slot_busy[slot] = true;
    st.slot_hint[slot] = Some((true, "正在拉起独立原生指纹浏览器窗口…".to_string()));
  }
  refresh_now(ctx);
  let pid_s = pid.to_string();
  let uuid_s = uuid.to_string();
  let slot_i = slot;
  run_cmd(
    ctx,
    "ensure_fp_account_running",
    json!({ "providerId": pid_s, "uuid": uuid_s, "singleScreen": true }),
    move |ctx, res| {
      {
        let mut st = ctx.state.lock().unwrap();
        st.slot_busy[slot_i] = false;
        match &res {
          Ok(_) => {
            st.fp_running.insert(uuid_s.clone());
            st.slot_hint[slot_i] = Some((true, "已拉起独立原生指纹浏览器窗口（Moltskin 159）".to_string()));
          }
          Err(e) => {
            let msg: String = e.chars().take(140).collect();
            st.slot_hint[slot_i] = Some((false, msg));
          }
        }
        st.prefs_dirty = true;
      }
      // 重新查询真实运行状态
      let uuid2 = uuid_s.clone();
      run_cmd(ctx, "get_fp_account_state", json!({ "uuid": uuid2 }), move |ctx, res2| {
        if let Ok(v) = res2 {
          let mut st = ctx.state.lock().unwrap();
          let running = jb(&v, "running");
          if running {
            st.fp_running.insert(uuid2.clone());
          } else {
            st.fp_running.remove(&uuid2);
          }
          st.fp_states.insert(uuid2.clone(), v);
        }
        refresh_now(ctx);
      });
      refresh_now(ctx);
    },
  );
}

fn copy_text(text: &str) {
  #[cfg(windows)]
  crate::win32_frame::clipboard_text_set(text);
  #[cfg(not(windows))]
  let _ = text;
}

fn find_message_in_state(st: &AppState, slot: usize, msg_id: &str) -> Option<Value> {
  let snap = st.snapshot.as_ref()?;
  let key = st.slots[slot].clone()?;
  let (kind, a, b) = split_slot_key(&key);
  let msgs = match kind {
    'g' => snap_group(snap, &a)?.get("messages").and_then(Value::as_array).cloned().unwrap_or_default(),
    'a' => snap_direct_chat(snap, &a, &b)?.get("messages").and_then(Value::as_array).cloned().unwrap_or_default(),
    _ => Vec::new(),
  };
  msgs.into_iter().find(|m| jstr(m, "id") == msg_id)
}

// ---------------------------------------------------------------------------
// 回调绑定
// ---------------------------------------------------------------------------
pub fn wire(ui: &MainWindow, ctx: &Arc<AppCtx>) {
  // ---- 窗口按钮 ----
  {
    let ctx = Arc::clone(ctx);
    let w = ui.as_weak();
    ui.on_toggle_theme(move || {
      let Some(ui) = w.upgrade() else { return };
      let next = !ui.get_dark();
      ui.set_dark(next);
      ui.global::<crate::Theme>().set_dark(next);
      let mut st = ctx.state.lock().unwrap();
      st.prefs.theme = Some(if next { "dark".into() } else { "light".into() });
      st.prefs_dirty = true;
    });
  }
  {
    let w = ui.as_weak();
    ui.on_minimize_window(move || {
      if let Some(ui) = w.upgrade() {
        ui.window().set_minimized(true);
      }
    });
  }
  {
    let w = ui.as_weak();
    ui.on_toggle_maximize_window(move || {
      if let Some(ui) = w.upgrade() {
        let cur = ui.window().is_maximized();
        ui.window().set_maximized(!cur);
      }
    });
  }
  {
    let w = ui.as_weak();
    ui.on_close_window(move || {
      if let Some(ui) = w.upgrade() {
        crate::handle_close_request(&ui);
      }
    });
  }

  // ---- 竖栏 ----
  {
    let ctx = Arc::clone(ctx);
    let w = ui.as_weak();
    ui.on_rail_clicked(move |idx| {
      {
        let mut st = ctx.state.lock().unwrap();
        st.rail = idx.clamp(0, 4);
        if st.rail == 0 || st.rail == 1 {
          st.prefs.sidebar_mode = Some(if st.rail == 0 { "messages".into() } else { "contacts".into() });
        }
        st.batch_mode = false;
        st.checked.clear();
        st.prefs_dirty = true;
      }
      if let Some(ui) = w.upgrade() {
        ui.set_rail_index(idx.clamp(0, 4));
      }
      if idx.clamp(0, 4) == 3 {
        // 进入设置页时异步读取一次当前内核状态
        let ctx2 = Arc::clone(&ctx);
        run_cmd(&ctx2, "check_fp_kernel_status", json!({}), move |ctx, res| {
          if let Ok(v) = res {
            let mut st = ctx.state.lock().unwrap();
            st.kernel_info = format_kernel_status(&v);
          }
          refresh_now(ctx);
        });
      }
      if idx.clamp(0, 4) == 4 {
        let mut st = ctx.state.lock().unwrap();
        st.mail_accounts = mailbox::load_accounts();
        refresh_now(&ctx);
      }
      refresh_now(&ctx);
    });
  }

  // ---- 侧栏 ----
  {
    let ctx = Arc::clone(ctx);
    ui.on_search_edited(move |text| {
      let mut st = ctx.state.lock().unwrap();
      st.search = text.to_string();
      drop(st);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_group_clicked(move |key| {
      let k = key.to_string();
      {
        let mut st = ctx.state.lock().unwrap();
        if !st.collapsed.remove(&k) {
          st.collapsed.insert(k);
        }
        st.prefs_dirty = true;
      }
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_row_clicked(move |key, kind| {
      let key_s = key.to_string();
      let (slot, batch, toggled_check, to_open) = {
        let mut st = ctx.state.lock().unwrap();
        if st.batch_mode && kind == 1 {
          if !st.checked.remove(&key_s) {
            st.checked.insert(key_s.clone());
          }
          (st.active_slot, true, true, None)
        } else {
          let slot = st.active_slot.min(3);
          (slot, false, false, Some(key_s.clone()))
        }
      };
      let _ = toggled_check;
      if batch {
        refresh_now(&ctx);
      } else if let Some(k) = to_open {
        open_key_in_slot(&ctx, slot, &k);
      }
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_sidebar_avatar_clicked(move |key| {
      let key_s = key.to_string();
      let (kind, pid, uuid) = split_slot_key(&key_s);
      if kind != 'a' || pid != "cue" {
        return;
      }
      let agent = {
        let st = ctx.state.lock().unwrap();
        let Some(snap) = st.snapshot.as_ref() else { return };
        let Some(acc) = snap_account(snap, &pid, &uuid) else { return };
        let agents = acc.get("cueAgents").and_then(Value::as_array).cloned().unwrap_or_default();
        let active_uid = acc.get("activeCueAgentUid").and_then(Value::as_str).unwrap_or("");
        let active = agents
          .iter()
          .find(|a| jstr(a, "agentUid") == active_uid && !active_uid.is_empty())
          .or_else(|| agents.iter().find(|a| !jb(a, "isChannel")))
          .or_else(|| agents.first())
          .cloned();
        active.map(|a| (jstr(&a, "agentUid").to_string(), jstr(&a, "name").to_string()))
      };
      if let Some((agent_uid, agent_name)) = agent {
        open_avatar_picker(&ctx, &agent_uid, &agent_name);
      } else {
        toast(&ctx, "该 Cue 账号还没有可用 Agent，先点「新对话 / 同步」");
      }
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_tool_check(move || {
      let mut st = ctx.state.lock().unwrap();
      st.batch_mode = !st.batch_mode;
      if !st.batch_mode {
        st.checked.clear();
      }
      drop(st);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_tool_refresh(move || {
      {
        let mut st = ctx.state.lock().unwrap();
        if st.latency_loading {
          return;
        }
        st.latency_loading = true;
      }
      refresh_now(&ctx);
      // 1) 快照刷新 + 2) 强制测速
      let ctx2 = Arc::clone(&ctx);
      run_cmd(&ctx2, "get_manager_state", json!({}), move |ctx, res| {
        if let Ok(v) = res {
          apply_snapshot(ctx, v);
        }
        let ctx3 = Arc::clone(ctx);
        run_cmd(&ctx3, "get_account_proxy_latencies", json!({ "force": true }), move |ctx, res| {
          if let Ok(v) = res {
            if let Some(arr) = v.as_array() {
              let mut st = ctx.state.lock().unwrap();
              for it in arr {
                let pid = jstr(it, "providerId");
                let uuid = jstr(it, "uuid");
                st.latencies.insert(format!("{pid}:{uuid}"), it.clone());
              }
            }
          }
          {
            let mut st = ctx.state.lock().unwrap();
            st.latency_loading = false;
          }
          refresh_now(ctx);
        });
      });
      // 同时刷新运行中网页窗口集合
      let ctx4 = Arc::clone(&ctx);
      run_cmd(&ctx4, "list_fp_running_uuids", json!({}), move |ctx, res| {
        if let Ok(v) = res {
          if let Some(arr) = v.as_array() {
            let mut st = ctx.state.lock().unwrap();
            st.fp_running = arr.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect();
          }
        }
        refresh_now(ctx);
      });
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_tool_add(move |x, y| {
      open_quick_add_menu(&ctx, x, y);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_batch_all(move || {
      let mut st = ctx.state.lock().unwrap();
      let snap = st.snapshot.clone();
      st.checked.clear();
      if let Some(snap) = snap {
        if let Some(accounts) = snap.get("accounts").and_then(Value::as_array) {
          for a in accounts {
            st.checked.insert(account_key(jstr(a, "providerId"), jstr(a, "uuid")));
          }
        }
      }
      drop(st);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_batch_cancel(move || {
      let mut st = ctx.state.lock().unwrap();
      st.batch_mode = false;
      st.checked.clear();
      drop(st);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_batch_action(move |action| {
      let act = action.to_string();
      let checked: Vec<String> = {
        let st = ctx.state.lock().unwrap();
        st.checked.iter().cloned().collect()
      };
      if checked.is_empty() {
        return;
      }
      match act.as_str() {
        "pin" => {
          let mut st = ctx.state.lock().unwrap();
          for k in &checked {
            if !st.prefs.pinned.contains(k) {
              st.prefs.pinned.push(k.clone());
            }
          }
          st.prefs_dirty = true;
          drop(st);
          refresh_now(&ctx);
        }
        "unpin" => {
          let mut st = ctx.state.lock().unwrap();
          st.prefs.pinned.retain(|k| !checked.contains(k));
          st.prefs_dirty = true;
          drop(st);
          refresh_now(&ctx);
        }
        "proto" => {
          for k in checked {
            let (kind, pid, uuid) = split_slot_key(&k);
            if kind == 'a' {
              run_cmd_snapshot(&ctx, "set_account_lightweight_chat", json!({ "providerId": pid, "uuid": uuid, "enabled": true }));
            }
          }
        }
        "sleep" => {
          for k in checked {
            let (kind, _, uuid) = split_slot_key(&k);
            if kind == 'a' {
              run_cmd_snapshot(&ctx, "sleep_fp_account", json!({ "uuid": uuid }));
            }
          }
        }
        "remove" => {
          let snap = ctx.state.lock().unwrap().snapshot.clone();
          let mut aliases: Vec<String> = Vec::new();
          if let Some(snap) = snap {
            for k in &checked {
              let (kind, pid, uuid) = split_slot_key(k);
              if kind == 'a' {
                if let Some(acc) = snap_account(&snap, &pid, &uuid) {
                  aliases.push(alias_of(acc));
                }
              }
            }
          }
          let mut st = ctx.state.lock().unwrap();
          st.dlg = DialogState {
            kind: 1,
            title: "批量移除账号".into(),
            text: format!(
              "确定移除选中的 {} 个账号吗？只会从 Alan 移除，不会删除远端平台账号，且无法撤销。\n{}",
              checked.len(),
              aliases.join("、")
            ),
            ok_text: "移除".into(),
            danger: true,
            ..Default::default()
          };
          st.dlg_action = DlgAction::RemoveAccounts(checked);
          drop(st);
          refresh_now(&ctx);
        }
        _ => {}
      }
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_account_dropped(move |from, to| {
      let from_s = from.to_string();
      let to_s = to.to_string();
      let (fk, fpid, fuuid) = split_slot_key(&from_s);
      let (tk, tpid, tuuid) = split_slot_key(&to_s);
      if fk != 'a' || tk != 'a' || fpid != tpid || fuuid == tuuid {
        return;
      }
      let ordered: Option<Vec<String>> = {
        let st = ctx.state.lock().unwrap();
        let Some(snap) = st.snapshot.as_ref() else { return };
        let mut uuids: Vec<String> = snap
          .get("accounts")
          .and_then(Value::as_array)
          .map(|arr| {
            arr
              .iter()
              .filter(|a| jstr(a, "providerId") == fpid)
              .map(|a| jstr(a, "uuid").to_string())
              .collect()
          })
          .unwrap_or_default();
        let from_idx = uuids.iter().position(|u| *u == fuuid);
        let to_idx = uuids.iter().position(|u| *u == tuuid);
        if let (Some(fi), Some(ti)) = (from_idx, to_idx) {
          let item = uuids.remove(fi);
          let insert_at = if fi < ti { ti - 1 } else { ti };
          uuids.insert(insert_at.min(uuids.len()), item);
          Some(uuids)
        } else {
          None
        }
      };
      if let Some(uuids) = ordered {
        run_cmd_snapshot(&ctx, "reorder_accounts", json!({ "providerId": fpid, "orderedUuids": uuids }));
      }
    });
  }

  // ---- 行右键菜单 ----
  {
    let ctx = Arc::clone(ctx);
    ui.on_row_menu(move |key, kind, x, y| {
      open_row_menu(&ctx, &key.to_string(), kind, x, y);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_menu_close(move || {
      ctx.state.lock().unwrap().menu.kind = 0;
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_menu_item_clicked(move |value| {
      handle_menu_item(&ctx, &value.to_string());
      ctx.state.lock().unwrap().menu.kind = 0;
      refresh_now(&ctx);
    });
  }

  // ---- 舞台 / 分屏格 ----
  {
    let ctx = Arc::clone(ctx);
    ui.on_slot_activated(move |slot| {
      let s = slot.clamp(0, 3) as usize;
      let mut st = ctx.state.lock().unwrap();
      st.active_slot = s;
      drop(st);
      if let Some(ui) = UI.with(|c| c.borrow().as_ref().and_then(|h| h.ui.upgrade())) {
        ui.global::<App>().set_active_slot(s as i32);
      }
      let _ = &ctx;
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_slot_close(move |slot| {
      let s = slot.clamp(0, 3) as usize;
      {
        let mut st = ctx.state.lock().unwrap();
        st.slots[s] = None;
        st.slot_hint[s] = None;
        st.prefs_dirty = true;
      }
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_slot_maximize(move |slot| {
      let s = slot.clamp(0, 3) as usize;
      {
        let mut st = ctx.state.lock().unwrap();
        let key = st.slots[s].clone();
        if s != 0 {
          let first = st.slots[0].clone();
          st.slots[0] = key;
          st.slots[s] = first;
        }
        st.active_slot = 0;
        st.layout_mode = 1;
        st.prefs_dirty = true;
      }
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_layout_mode_clicked(move |mode| {
      let mode = if mode == 2 { 2 } else if mode == 4 { 4 } else { 1 };
      {
        let mut st = ctx.state.lock().unwrap();
        st.layout_mode = mode;
        st.prefs_dirty = true;
      }
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_split_ratio_changed(move |r| {
      let ratio = r.clamp(0.15, 0.85);
      {
        let mut st = ctx.state.lock().unwrap();
        st.split_ratio = ratio;
        st.prefs.split_ratio = Some(ratio);
        st.prefs_dirty = true;
      }
      if let Some(ui) = UI.with(|c| c.borrow().as_ref().and_then(|h| h.ui.upgrade())) {
        ui.global::<App>().set_split_ratio(ratio);
      }
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_grid_ratio_changed(move |r| {
      let ratio = r.clamp(0.2, 0.8);
      {
        let mut st = ctx.state.lock().unwrap();
        st.grid_ratio = ratio;
        st.prefs.grid_ratio = Some(ratio);
        st.prefs_dirty = true;
      }
      if let Some(ui) = UI.with(|c| c.borrow().as_ref().and_then(|h| h.ui.upgrade())) {
        ui.global::<App>().set_grid_ratio(ratio);
      }
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mode_clicked(move |slot, mode| {
      let s = slot.clamp(0, 3) as usize;
      let mode_s = mode.to_string();
      let key = ctx.state.lock().unwrap().slots[s].clone();
      let Some(key) = key else { return };
      let (kind, pid, uuid) = split_slot_key(&key);
      if kind != 'a' {
        return;
      }
      let to_proto = mode_s == "协议";
      run_cmd_snapshot(
        &ctx,
        "set_account_lightweight_chat",
        json!({ "providerId": pid, "uuid": uuid, "enabled": to_proto }),
      );
      if !to_proto {
        // 切到网页 → 弹出独立大窗（路线 B）
        {
          let mut st = ctx.state.lock().unwrap();
          st.slot_hint[s] = Some((true, "已切到网页模式".to_string()));
        }
        start_fp_launch(&ctx, s, &pid, &uuid);
      }
    });
  }
  // 网页状态卡按钮
  {
    let ctx = Arc::clone(ctx);
    ui.on_web_open(move |slot| {
      let s = slot.clamp(0, 3) as usize;
      let key = ctx.state.lock().unwrap().slots[s].clone();
      let Some(key) = key else { return };
      let (kind, pid, uuid) = split_slot_key(&key);
      if kind != 'a' {
        return;
      }
      match pid.as_str() {
        "cue" => {
          run_cmd_snapshot(&ctx, "start_cue_browser_login", json!({ "uuid": uuid }));
        }
        "dot" => {
          run_cmd_snapshot(&ctx, "start_dot_browser_login", json!({ "uuid": uuid }));
        }
        "gemini" => {
          run_cmd_snapshot(&ctx, "start_gemini_browser_login", json!({ "uuid": uuid }));
        }
        _ => {
          start_fp_launch(&ctx, s, &pid, &uuid);
        }
      }
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_web_sleep(move |slot| {
      let s = slot.clamp(0, 3) as usize;
      let key = ctx.state.lock().unwrap().slots[s].clone();
      let Some(key) = key else { return };
      let (kind, _, uuid) = split_slot_key(&key);
      if kind != 'a' {
        return;
      }
      {
        let mut st = ctx.state.lock().unwrap();
        st.fp_running.remove(&uuid);
        st.slot_hint[s] = Some((true, "已休眠释放内存".to_string()));
      }
      run_cmd(&ctx, "sleep_fp_account", json!({ "uuid": uuid }), move |ctx, res| {
        if let Err(e) = res {
          let msg: String = e.chars().take(120).collect();
          toast_on_ui(ctx, &format!("休眠失败：{msg}"));
        }
        refresh_now(ctx);
      });
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_web_rotate(move |slot| {
      let s = slot.clamp(0, 3) as usize;
      let key = ctx.state.lock().unwrap().slots[s].clone();
      let Some(key) = key else { return };
      let (kind, pid, uuid) = split_slot_key(&key);
      if kind == 'a' {
        run_cmd_snapshot(&ctx, "rotate_fp_seed", json!({ "providerId": pid, "uuid": uuid }));
        refresh_fp_state(&ctx, &uuid);
        toast(&ctx, "已换新指纹种子");
      }
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_web_new_node(move |slot| {
      let s = slot.clamp(0, 3) as usize;
      let key = ctx.state.lock().unwrap().slots[s].clone();
      let Some(key) = key else { return };
      let (kind, pid, uuid) = split_slot_key(&key);
      if kind == 'a' {
        run_cmd_snapshot(&ctx, "rotate_account_proxy_session", json!({ "providerId": pid, "uuid": uuid }));
        toast(&ctx, "已请求更换代理节点");
      }
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_web_sync_login(move |slot| {
      let s = slot.clamp(0, 3) as usize;
      let key = ctx.state.lock().unwrap().slots[s].clone();
      let Some(key) = key else { return };
      let (kind, pid, uuid) = split_slot_key(&key);
      if kind != 'a' {
        return;
      }
      run_cmd(
        &ctx,
        "sync_login_cookies_and_probe",
        json!({ "providerId": pid, "uuid": uuid }),
        move |ctx, res| {
          match res {
            Ok(v) => {
              if v.get("snapshot").is_some() {
                let _ = maybe_apply_snapshot_result(ctx, &Ok(v.clone()));
              }
              let logged_in = jb(&v, "loggedIn");
              let message = jstr(&v, "message").to_string();
              let mut st = ctx.state.lock().unwrap();
              st.slot_hint[s] = Some((logged_in, if message.is_empty() { "已同步".to_string() } else { message }));
            }
            Err(e) => {
              let msg: String = e.chars().take(140).collect();
              let mut st = ctx.state.lock().unwrap();
              st.slot_hint[s] = Some((false, msg));
            }
          }
          refresh_now(ctx);
        },
      );
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_web_switch_proto(move |slot| {
      let s = slot.clamp(0, 3) as usize;
      let key = ctx.state.lock().unwrap().slots[s].clone();
      let Some(key) = key else { return };
      let (kind, pid, uuid) = split_slot_key(&key);
      if kind == 'a' {
        run_cmd_snapshot(&ctx, "set_account_lightweight_chat", json!({ "providerId": pid, "uuid": uuid, "enabled": true }));
      }
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_new_chat(move |slot| {
      let s = slot.clamp(0, 3) as usize;
      let key = ctx.state.lock().unwrap().slots[s].clone();
      let Some(key) = key else { return };
      let (kind, pid, uuid) = split_slot_key(&key);
      match kind {
        'g' => {
          run_cmd_snapshot(&ctx, "start_group_new_topic", json!({ "groupId": pid, "keepSharedContext": true }));
        }
        'a' => {
          if pid == "cue" {
            run_cmd_snapshot(&ctx, "clear_cue_direct_chat", json!({ "uuid": uuid }));
          } else {
            run_cmd_snapshot(&ctx, "clear_direct_chat", json!({ "providerId": pid, "uuid": uuid }));
          }
        }
        _ => {}
      }
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_cue_agent_menu(move |slot, x, y| {
      let s = slot.clamp(0, 3) as usize;
      let key = ctx.state.lock().unwrap().slots[s].clone();
      let Some(key) = key else { return };
      let (kind, pid, uuid) = split_slot_key(&key);
      if kind != 'a' || pid != "cue" {
        return;
      }
      let items: Vec<MenuItem> = {
        let st = ctx.state.lock().unwrap();
        let Some(snap) = st.snapshot.as_ref() else { return };
        let Some(acc) = snap_account(snap, &pid, &uuid) else { return };
        let active_uid = acc.get("activeCueAgentUid").and_then(Value::as_str).unwrap_or("").to_string();
        acc.get("cueAgents")
          .and_then(Value::as_array)
          .map(|arr| {
            arr.iter()
              .map(|a| {
                let uid = jstr(a, "agentUid").to_string();
                let is_channel = jb(a, "isChannel");
                MenuItem {
                  label: SharedString::from(jstr(a, "name").to_string()),
                  value: SharedString::from(format!("select-cue-agent:{uuid}:{uid}")),
                  glyph: SharedString::default(),
                  danger: false,
                  disabled: false,
                  checked: uid == active_uid,
                  color: slint::Color::default(),
                  sub: SharedString::from(if is_channel { "频道群聊".to_string() } else { String::new() }),
                }
              })
              .collect()
          })
          .unwrap_or_default()
      };
      if items.is_empty() {
        toast(&ctx, "尚未同步到 Cue Agent，请先到第 3 回合登录弹窗同步");
        return;
      }
      let mut st = ctx.state.lock().unwrap();
      st.menu = MenuState {
        kind: 1,
        x,
        y,
        title: "切换 Cue Agent".into(),
        items,
        target_key: key,
        msg_id: String::new(),
        slot: s,
      };
      drop(st);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_topic_menu(move |slot, x, y| {
      let s = slot.clamp(0, 3) as usize;
      let key = ctx.state.lock().unwrap().slots[s].clone();
      let Some(key) = key else { return };
      let (kind, pid, uuid) = split_slot_key(&key);
      if kind != 'a' {
        return;
      }
      let mut items: Vec<MenuItem> = Vec::new();
      {
        let st = ctx.state.lock().unwrap();
        let Some(snap) = st.snapshot.as_ref() else { return };
        if let Some(chat) = snap_direct_chat(snap, &pid, &uuid) {
          let active_id = jstr(chat, "activeTopicId").to_string();
          let active_title = jstr(chat, "activeTopicTitle").to_string();
          if !active_title.is_empty() || !active_id.is_empty() {
            items.push(MenuItem {
              label: SharedString::from(if active_title.is_empty() { "当前话题".to_string() } else { active_title }),
              value: SharedString::from("noop"),
              glyph: SharedString::default(),
              danger: false,
              disabled: true,
              checked: true,
              color: slint::Color::default(),
              sub: SharedString::from("当前"),
            });
          }
          if let Some(topics) = chat.get("archivedTopics").and_then(Value::as_array) {
            for t in topics {
              let tid = jstr(t, "id").to_string();
              let title = {
                let tt = jstr(t, "title");
                if tt.is_empty() { "未命名话题".to_string() } else { tt.to_string() }
              };
              let updated = t.get("updatedAtMs").and_then(Value::as_u64).unwrap_or(0);
              items.push(MenuItem {
                label: SharedString::from(title),
                value: SharedString::from(format!("switch-topic:{pid}:{uuid}:{tid}")),
                glyph: SharedString::default(),
                danger: false,
                disabled: false,
                checked: false,
                color: slint::Color::default(),
                sub: SharedString::from(format_conv_time(updated)),
              });
            }
          }
          if !active_id.is_empty() {
            items.push(MenuItem {
              label: SharedString::from("删除当前话题…"),
              value: SharedString::from(format!("del-topic:{pid}:{uuid}:{active_id}")),
              glyph: SharedString::default(),
              danger: true,
              disabled: false,
              checked: false,
              color: slint::Color::default(),
              sub: SharedString::from("仅删除本机话题记录"),
            });
          }
        }
      }
      if items.is_empty() {
        toast(&ctx, "暂无历史话题");
        return;
      }
      let mut st = ctx.state.lock().unwrap();
      st.menu = MenuState {
        kind: 1,
        x,
        y,
        title: "话题".into(),
        items,
        target_key: key,
        msg_id: String::new(),
        slot: s,
      };
      drop(st);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_detail_open(move |slot| {
      let s = slot.clamp(0, 3) as usize;
      let key = ctx.state.lock().unwrap().slots[s].clone();
      let Some(key) = key else { return };
      let (kind, gid, _) = split_slot_key(&key);
      if kind != 'g' {
        return;
      }
      open_group_detail(&ctx, &gid);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_pane_avatar_clicked(move |slot, _id| {
      let s = slot.clamp(0, 3) as usize;
      let key = ctx.state.lock().unwrap().slots[s].clone();
      let Some(key) = key else { return };
      let (kind, pid, uuid) = split_slot_key(&key);
      if kind != 'a' || pid != "cue" {
        return;
      }
      let agent = {
        let st = ctx.state.lock().unwrap();
        let Some(snap) = st.snapshot.as_ref() else { return };
        let Some(acc) = snap_account(snap, &pid, &uuid) else { return };
        let agents = acc.get("cueAgents").and_then(Value::as_array).cloned().unwrap_or_default();
        let active_uid = acc.get("activeCueAgentUid").and_then(Value::as_str).unwrap_or("");
        let active = agents
          .iter()
          .find(|a| jstr(a, "agentUid") == active_uid && !active_uid.is_empty())
          .or_else(|| agents.iter().find(|a| !jb(a, "isChannel")))
          .or_else(|| agents.first())
          .cloned();
        active.map(|a| (jstr(&a, "agentUid").to_string(), jstr(&a, "name").to_string()))
      };
      if let Some((agent_uid, agent_name)) = agent {
        open_avatar_picker(&ctx, &agent_uid, &agent_name);
      }
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_agent_avatar_clicked(move |agent_key| {
      let agg = agent_key.to_string();
      let (uid, name) = agg.split_once('\u{1}').map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or((agg.clone(), String::new()));
      open_avatar_picker(&ctx, &uid, &name);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_msg_avatar_clicked(move |msg_id| {
      let mid = msg_id.to_string();
      let (slot, uid, name) = {
        let st = ctx.state.lock().unwrap();
        let slot = st.active_slot;
        let Some(m) = find_message_in_state(&st, slot, &mid) else { return };
        let sender = jstr(&m, "senderName").to_string();
        let key = st.slots[slot].clone().unwrap_or_default();
        let (kind, pid, uuid) = split_slot_key(&key);
        if kind != 'a' || pid != "cue" {
          return;
        }
        let Some(snap) = st.snapshot.as_ref() else { return };
        let Some(acc) = snap_account(snap, &pid, &uuid) else { return };
        let agents = acc.get("cueAgents").and_then(Value::as_array).cloned().unwrap_or_default();
        let prof = agents.iter().find(|a| jstr(a, "name") == sender.trim()).cloned();
        match prof {
          Some(p) => (slot, jstr(&p, "agentUid").to_string(), jstr(&p, "name").to_string()),
          None => (slot, String::new(), sender),
        }
      };
      if uid.is_empty() && name.is_empty() {
        return;
      }
      let _ = slot;
      open_avatar_picker(&ctx, &uid, &name);
    });
  }

  // ---- 气泡菜单 / 多选 / 删除 / 重试 / 取消 / 审批 ----
  {
    let ctx = Arc::clone(ctx);
    ui.on_bubble_menu(move |msg_id, x, y| {
      let mid = msg_id.to_string();
      open_bubble_menu(&ctx, &mid, x, y);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_toggle_check(move |msg_id| {
      let mid = msg_id.to_string();
      let mut st = ctx.state.lock().unwrap();
      let slot = st.active_slot;
      if st.multi_checked[slot].contains(&mid) {
        st.multi_checked[slot].remove(&mid);
      } else {
        st.multi_checked[slot].insert(mid);
      }
      drop(st);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_multi_toggle(move |slot| {
      let s = slot.clamp(0, 3) as usize;
      let mut st = ctx.state.lock().unwrap();
      st.multi_mode[s] = !st.multi_mode[s];
      if !st.multi_mode[s] {
        st.multi_checked[s].clear();
      }
      drop(st);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_delete_selected(move |slot| {
      let s = slot.clamp(0, 3) as usize;
      let (ids, key) = {
        let st = ctx.state.lock().unwrap();
        let ids: Vec<String> = st.multi_checked[s].iter().cloned().collect();
        (ids, st.slots[s].clone().unwrap_or_default())
      };
      if ids.is_empty() || key.is_empty() {
        return;
      }
      let mut st = ctx.state.lock().unwrap();
      st.dlg = DialogState {
        kind: 1,
        title: "删除聊天消息".into(),
        text: format!(
          "确定删除选中的 {} 条消息吗？只从本机聊天记录移除，不会撤回、也不会删除另一台设备上的记录；同步时也不会再把它们补回来。",
          ids.len()
        ),
        ok_text: "删除".into(),
        danger: true,
        ..Default::default()
      };
      st.dlg_action = DlgAction::DeleteMsgs(key, ids);
      drop(st);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_retry(move |msg_id| {
      let mid = msg_id.to_string();
      let (slot, key, is_own, content) = {
        let st = ctx.state.lock().unwrap();
        let slot = st.active_slot;
        let key = st.slots[slot].clone().unwrap_or_default();
        let m = find_message_in_state(&st, slot, &mid);
        let is_own = m.as_ref().map(|m| jstr(m, "role") == "user").unwrap_or(false);
        let content = m.as_ref().map(|m| jstr(m, "content").to_string()).unwrap_or_default();
        (slot, key, is_own, content)
      };
      if key.is_empty() {
        return;
      }
      let (kind, a, b) = split_slot_key(&key);
      if is_own {
        // 重发：把这条自己的消息原文再发一次
        if content.trim().is_empty() {
          return;
        }
        match kind {
          'a' => {
            run_cmd_snapshot(&ctx, "send_direct_message", json!({ "providerId": a, "uuid": b, "content": content }));
          }
          'g' => {
            run_cmd_snapshot(&ctx, "send_group_message", json!({ "groupId": a, "content": content }));
          }
          _ => {}
        }
      } else if kind == 'a' {
        run_cmd_snapshot(&ctx, "retry_direct_message", json!({ "providerId": a, "uuid": b, "msgId": mid }));
      } else if kind == 'g' {
        run_cmd_snapshot(&ctx, "sync_group_message_reply", json!({ "groupId": a, "msgId": mid }));
      }
      let _ = slot;
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_cancel(move |msg_id| {
      let mid = msg_id.to_string();
      let key = {
        let st = ctx.state.lock().unwrap();
        st.slots[st.active_slot].clone().unwrap_or_default()
      };
      let (kind, a, b) = split_slot_key(&key);
      match kind {
        'a' => {
          run_cmd_snapshot(&ctx, "cancel_direct_message", json!({ "providerId": a, "uuid": b, "msgId": mid }));
        }
        'g' => {
          run_cmd_snapshot(&ctx, "stop_group_relay", json!({ "groupId": a }));
        }
        _ => {}
      }
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_sync_msg(move |msg_id| {
      let mid = msg_id.to_string();
      let key = {
        let st = ctx.state.lock().unwrap();
        st.slots[st.active_slot].clone().unwrap_or_default()
      };
      let (kind, a, _) = split_slot_key(&key);
      if kind == 'g' {
        run_cmd_snapshot(&ctx, "sync_group_message_reply", json!({ "groupId": a, "msgId": mid }));
      }
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_approval(move |msg_id, decision, input| {
      let mid = msg_id.to_string();
      let dec = decision.to_string();
      let input_s = input.to_string();
      let key = {
        let st = ctx.state.lock().unwrap();
        st.slots[st.active_slot].clone().unwrap_or_default()
      };
      let (kind, a, b) = split_slot_key(&key);
      match kind {
        'a' => {
          run_cmd_snapshot(&ctx, "resolve_direct_approval", json!({ "providerId": a, "uuid": b, "msgId": mid, "decision": dec }));
        }
        'g' => {
          run_cmd_snapshot(
            &ctx,
            "resolve_group_approval",
            json!({ "groupId": a, "msgId": mid, "decision": dec, "inputText": if input_s.trim().is_empty() { Value::Null } else { Value::String(input_s) } }),
          );
        }
        _ => {}
      }
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_quote_msg(move |msg_id| {
      let mid = msg_id.to_string();
      let (slot, quote) = {
        let st = ctx.state.lock().unwrap();
        let slot = st.active_slot;
        let Some(m) = find_message_in_state(&st, slot, &mid) else { return };
        let sender = {
          if jstr(&m, "role") == "user" {
            "我".to_string()
          } else {
            let sn = jstr(&m, "senderName").trim();
            if sn.is_empty() { "AI".to_string() } else { sn.to_string() }
          }
        };
        let mut text = {
          let c = jstr(&m, "content").to_string();
          if let Some((_, _, rest)) = parse_quoted(&c) {
            rest
          } else {
            c
          }
        };
        if text.trim().is_empty() {
          let media = m.get("media").and_then(Value::as_array).cloned().unwrap_or_default();
          text = media.iter().map(human_media_name).collect::<Vec<_>>().join("、");
        }
        (
          slot,
          Quote {
            id: mid.clone(),
            sender,
            text: text.trim().to_string(),
          },
        )
      };
      let mut st = ctx.state.lock().unwrap();
      st.quotes[slot] = Some(quote);
      drop(st);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_copy_msg(move |msg_id| {
      let mid = msg_id.to_string();
      let text = {
        let st = ctx.state.lock().unwrap();
        let slot = st.active_slot;
        find_message_in_state(&st, slot, &mid).map(|m| jstr(&m, "content").to_string()).unwrap_or_default()
      };
      if !text.is_empty() {
        copy_text(&text);
        toast(&ctx, "已复制");
      }
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_media_download(move |_kind, name, local, url| {
      let name_s = name.to_string();
      let local_s = local.to_string();
      let url_field = url.to_string();
      // m1_url 编码格式为 "<url>\u{1}<src>"
      let real_url = url_field.split('\u{1}').next().unwrap_or("").to_string();
      let (pid, uuid) = {
        let st = ctx.state.lock().unwrap();
        let key = st.slots[st.active_slot].clone().unwrap_or_default();
        let (k, pid, uuid) = split_slot_key(&key);
        if k == 'a' { (pid, uuid) } else { (String::new(), String::new()) }
      };
      if !local_s.is_empty() {
        run_cmd(
          &ctx,
          "save_cached_media_to_downloads",
          json!({ "cacheFile": local_s, "suggestedName": name_s }),
          move |ctx, res| match res {
            Ok(v) => {
              let path = v.as_str().unwrap_or("已保存");
              toast_on_ui(ctx, &format!("已保存到：{path}"));
              refresh_now(ctx);
            }
            Err(e) => {
              let msg: String = e.chars().take(100).collect();
              toast_on_ui(ctx, &format!("保存失败：{msg}"));
              refresh_now(ctx);
            }
          },
        );
      } else if !real_url.is_empty() {
        let sug = if name_s.trim().is_empty() { Value::Null } else { Value::String(name_s) };
        let pid_v = if pid.is_empty() { Value::Null } else { Value::String(pid) };
        let uuid_v = if uuid.is_empty() { Value::Null } else { Value::String(uuid) };
        run_cmd(
          &ctx,
          "download_media_url_to_downloads",
          json!({ "url": real_url, "suggestedName": sug, "providerId": pid_v, "accountUuid": uuid_v }),
          move |ctx, res| match res {
            Ok(v) => {
              let path = v.as_str().unwrap_or("已保存");
              toast_on_ui(ctx, &format!("已保存到：{path}"));
              refresh_now(ctx);
            }
            Err(e) => {
              let msg: String = e.chars().take(100).collect();
              toast_on_ui(ctx, &format!("下载失败：{msg}"));
              refresh_now(ctx);
            }
          },
        );
      }
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_load_older(move |slot| {
      let s_idx = slot.clamp(0, 3) as usize;
      let (key, owner, cursor) = {
        let st = ctx.state.lock().unwrap();
        let Some(key) = st.slots[s_idx].clone() else { return };
        let snap_opt = st.snapshot.clone();
        let Some(snap) = snap_opt else { return };
        let (kind, a, b) = split_slot_key(&key);
        let owner = match kind {
          'g' => format!("group:{a}"),
          'a' => {
            let topic = snap_direct_chat(&snap, &a, &b).map(|c| jstr(c, "activeTopicId").to_string()).unwrap_or_default();
            format!("direct:{a}:{b}:{topic}")
          }
          _ => return,
        };
        let before = st
          .older_cursor
          .get(&key)
          .copied()
          .or_else(|| snap.get("historyStarts").and_then(|h| h.get(&owner)).and_then(Value::as_u64).map(|x| x as usize))
          .unwrap_or(0);
        if before == 0 || st.older_done.contains(&key) {
          return;
        }
        (key, owner, before)
      };
      let key2 = key.clone();
      run_cmd(&ctx, "load_chat_history", json!({ "owner": owner, "before": cursor }), move |ctx, res| {
        match res {
          Ok(v) => {
            let page: Vec<Value> = v.as_array().cloned().unwrap_or_default();
            let mut st = ctx.state.lock().unwrap();
            let entry = st.older.entry(key2.clone()).or_default();
            let mut merged = page.clone();
            merged.append(entry);
            *entry = merged;
            if page.len() < 30 {
              st.older_done.insert(key2.clone());
            }
            let next = cursor.saturating_sub(page.len());
            st.older_cursor.insert(key2.clone(), next);
            if next == 0 {
              st.older_done.insert(key2);
            }
          }
          Err(e) => {
            let msg: String = e.chars().take(100).collect();
            toast_on_ui(ctx, &format!("加载历史失败：{msg}"));
          }
        }
        refresh_now(ctx);
      });
    });
  }

  // ---- 输入区 ----
  {
    let ctx = Arc::clone(ctx);
    ui.on_draft_changed(move |slot, text| {
      let s_idx = slot.clamp(0, 3) as usize;
      let mut st = ctx.state.lock().unwrap();
      if let Some(key) = st.slots[s_idx].clone() {
        let t = text.to_string();
        if t.is_empty() {
          st.drafts.remove(&key);
        } else {
          st.drafts.insert(key, t);
        }
        st.prefs_dirty = true;
      }
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_composer_quote_clear(move |slot| {
      let s_idx = slot.clamp(0, 3) as usize;
      ctx.state.lock().unwrap().quotes[s_idx] = None;
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_composer_send(move |slot, text| {
      let s_idx = slot.clamp(0, 3) as usize;
      send_message(&ctx, s_idx, &text.to_string());
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_composer_attach_pick(move |slot| {
      let s_idx = slot.clamp(0, 3) as usize;
      let ctx2 = Arc::clone(&ctx);
      run_cmd(&ctx2, "pick_local_attachment_files", json!({ "maxCount": 6 }), move |ctx, res| {
        match res {
          Ok(v) => {
            if let Some(arr) = v.as_array() {
              let mut pending: Vec<PendingAtt> = Vec::new();
              for item in arr {
                let name = jstr(item, "name").to_string();
                let mime = {
                  let m = jstr(item, "mimeType");
                  if m.is_empty() { "application/octet-stream".to_string() } else { m.to_string() }
                };
                let size = item.get("size").and_then(Value::as_u64).unwrap_or(0);
                let b64 = item.get("dataBase64").and_then(Value::as_str).unwrap_or("").to_string();
                if b64.is_empty() {
                  toast_on_ui(ctx, &format!("「{name}」超过 50MB 或无法读取，未添加"));
                  continue;
                }
                let kind = if mime.starts_with("image/") { "image" } else { "file" };
                pending.push(PendingAtt {
                  id: String::new(),
                  name,
                  mime,
                  size,
                  data_base64: b64,
                  kind: kind.to_string(),
                });
              }
              add_pending_attachments(ctx, s_idx, pending);
            }
          }
          Err(e) => {
            let msg: String = e.chars().take(100).collect();
            toast_on_ui(ctx, &format!("选择附件失败：{msg}"));
          }
        }
        refresh_now(ctx);
      });
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_composer_attach_remove(move |att_id| {
      let id = att_id.to_string();
      let mut st = ctx.state.lock().unwrap();
      for s in 0..4 {
        st.attachments[s].retain(|a| a.id != id);
      }
      drop(st);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_composer_paste(move |slot| {
      let s_idx = slot.clamp(0, 3) as usize;
      // 1) 剪贴板里是文件（资源管理器复制文件 / 截图文件）→ 拦截 Ctrl+V 作为附件
      #[cfg(windows)]
      {
        let files = crate::win32_frame::clipboard_file_paths();
        if !files.is_empty() {
          let ctx2 = Arc::clone(&ctx);
          let rt = ctx.rt.clone();
          rt.spawn(async move {
            let (atts, skipped) = tokio::task::spawn_blocking(move || read_files_as_attachments(files))
              .await
              .unwrap_or_default();
            let _ = slint::invoke_from_event_loop(move || {
              add_pending_attachments(&ctx2, s_idx, atts);
              if let Some(first) = skipped.first() {
                toast_on_ui(&ctx2, first);
              }
              refresh_now(&ctx2);
            });
          });
          return true;
        }
      }
      // 2) 剪贴板里是图片（截图）→ 异步读取（不拦截文字粘贴）
      let ctx2 = Arc::clone(&ctx);
      run_cmd(&ctx2, "read_clipboard_image", json!({}), move |ctx, res| {
        if let Ok(v) = res {
          if !v.is_null() {
            let name = jstr(&v, "name").to_string();
            let name = if name.is_empty() { "剪贴板图片.png".to_string() } else { name };
            let mime = {
              let m = jstr(&v, "mimeType");
              if m.is_empty() { "image/png".to_string() } else { m.to_string() }
            };
            let size = v.get("size").and_then(Value::as_u64).unwrap_or(0);
            let b64 = v.get("dataBase64").and_then(Value::as_str).unwrap_or("").to_string();
            if !b64.is_empty() {
              add_pending_attachments(
                ctx,
                s_idx,
                vec![PendingAtt {
                  id: String::new(),
                  name,
                  mime,
                  size,
                  data_base64: b64,
                  kind: "image".to_string(),
                }],
              );
            }
          }
        }
        refresh_now(ctx);
      });
      let _ = &ctx;
      false
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_composer_drop_action(move |data| {
      let _ = &ctx;
      data.has_file_paths()
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_composer_dropped(move |slot, data| {
      let s_idx = slot.clamp(0, 3) as usize;
      let paths: Vec<PathBuf> = match data.file_paths() {
        Ok(it) => it.map(|p| p.to_path_buf()).collect(),
        Err(_) => Vec::new(),
      };
      if paths.is_empty() {
        return false;
      }
      let ctx2 = Arc::clone(&ctx);
      let rt = ctx.rt.clone();
      rt.spawn(async move {
        let (atts, skipped) = tokio::task::spawn_blocking(move || read_files_as_attachments(paths))
          .await
          .unwrap_or_default();
        let _ = slint::invoke_from_event_loop(move || {
          add_pending_attachments(&ctx2, s_idx, atts);
          if let Some(first) = skipped.first() {
            toast_on_ui(&ctx2, first);
          }
          refresh_now(&ctx2);
        });
      });
      true
    });
  }

  // ---- 对话框 / 头像选择器 ----
  {
    let ctx = Arc::clone(ctx);
    ui.on_dlg_cancel(move || {
      {
        let mut st = ctx.state.lock().unwrap();
        st.dlg = DialogState::default();
        st.dlg_action = DlgAction::None;
      }
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_dlg_input_edited(move |text| {
      let mut st = ctx.state.lock().unwrap();
      st.dlg.input = text.to_string();
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_dlg_ok(move |input| {
      handle_dlg_ok(&ctx, &input.to_string());
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_dlg_item_action(move |id, action| {
      handle_dlg_item_action(&ctx, &id.to_string(), &action.to_string());
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_picker_pick(move |id| {
      let pref_id = id.to_string();
      let mut st = ctx.state.lock().unwrap();
      if let Some(agent_key) = st.avatar_ctx.clone() {
        st.prefs.cue_avatars.insert(agent_key, pref_id);
        st.prefs_dirty = true;
      }
      st.dlg = DialogState::default();
      drop(st);
      ctx.state.lock().unwrap().persist(&ctx.app_data_dir);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_picker_reset(move || {
      let mut st = ctx.state.lock().unwrap();
      if let Some(agent_key) = st.avatar_ctx.clone() {
        st.prefs.cue_avatars.remove(&agent_key);
        st.prefs_dirty = true;
      }
      st.dlg = DialogState::default();
      drop(st);
      ctx.state.lock().unwrap().persist(&ctx.app_data_dir);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_picker_custom(move || {
      let mut st = ctx.state.lock().unwrap();
      let Some(agent_key) = st.avatar_ctx.clone() else { return };
      st.dlg = DialogState {
        kind: 2,
        title: "自定义表情头像".into(),
        text: "输入 1~2 个 emoji 或字符（仅影响当前 Agent）".into(),
        input: String::new(),
        ok_text: "确定".into(),
        ..Default::default()
      };
      st.dlg_action = DlgAction::CueAvatarCustom(agent_key);
      drop(st);
      refresh_now(&ctx);
    });
  }

  // ==== 第 3 回合：同步页 / 设置页 ====
  {
    let ctx = Arc::clone(ctx);
    ui.on_setup_action(move |id, value| {
      let id_s = id.to_string();
      let v_s = value.to_string();
      handle_setup_action(&ctx, &id_s, &v_s);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_setup_input(move |id, text| {
      handle_setup_input(&ctx, &id.to_string(), &text.to_string());
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_setup_toggle(move |id, on| {
      handle_setup_toggle(&ctx, &id.to_string(), on);
    });
  }

  // ==== 第 3 回合：邮箱 ====
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_acc_clicked(move |idx| {
      let i = idx.max(0) as usize;
      {
        let mut st = ctx.state.lock().unwrap();
        let Some(a) = st.mail_accounts.get(i).cloned() else { return };
        st.mail_active = a.id.clone();
        st.mail_summaries = mailbox::load_cache(&a.id);
        st.mail_selected = 0;
        st.mail_status = String::new();
      }
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_acc_add(move || {
      let mut st = ctx.state.lock().unwrap();
      st.mail_form_open = true;
      st.mail_form_mode = "new".into();
      st.mail_form_id.clear();
      st.mail_form_provider = "outlook".into();
      st.mail_form_email.clear();
      st.mail_form_alias.clear();
      st.mail_form_proxy.clear();
      st.mail_form_client_id.clear();
      st.mail_form_client_secret.clear();
      st.mail_form_secret.clear();
      st.mail_form_status.clear();
      st.mail_form_busy = false;
      drop(st);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_acc_edit_proxy(move |idx| {
      let i = idx.max(0) as usize;
      let mut st = ctx.state.lock().unwrap();
      let Some(a) = st.mail_accounts.get(i).cloned() else { return };
      st.mail_form_open = true;
      st.mail_form_mode = "proxy".into();
      st.mail_form_id = a.id.clone();
      st.mail_form_proxy = a.proxy_url.clone();
      st.mail_form_status.clear();
      st.mail_form_busy = false;
      drop(st);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_acc_delete(move |idx| {
      let i = idx.max(0) as usize;
      let email = {
        let st = ctx.state.lock().unwrap();
        st.mail_accounts.get(i).map(|a| a.email.clone()).unwrap_or_default()
      };
      if email.is_empty() {
        return;
      }
      let id = ctx.state.lock().unwrap().mail_accounts[i].id.clone();
      open_confirm(
        &ctx,
        "删除邮箱",
        &format!("确定删除邮箱「{email}」吗？将同时删除该邮箱在本机保存的加密令牌与本地邮件缓存（不影响远端邮箱）。"),
        "删除",
        true,
        DlgAction::MailDelete(id),
      );
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_acc_test(move |idx| {
      let i = idx.max(0) as usize;
      let acc = { ctx.state.lock().unwrap().mail_accounts.get(i).cloned() };
      let Some(acc) = acc else { return };
      {
        let mut st = ctx.state.lock().unwrap();
        st.mail_status = format!("正在测试 {} 的连接…", acc.email);
        st.mail_busy = true;
      }
      refresh_now(&ctx);
      let ctx2 = Arc::clone(&ctx);
      let id = acc.id.clone();
      ctx.rt.spawn(async move {
        let res = alan_core::mailbox::test_imap(&acc).await;
        let _ = slint::invoke_from_event_loop(move || {
          {
            let mut st = ctx2.state.lock().unwrap();
            st.mail_busy = false;
            match res {
              Ok(()) => {
                st.mail_status = format!("{} 连接测试成功 ✓", id);
                if let Some(a) = st.mail_accounts.iter_mut().find(|a| a.id == id) {
                  a.connected = true;
                  a.last_error.clear();
                }
                alan_core::mailbox::set_account_proxy(&id, &alan_core::mailbox::find_account(&id).map(|a| a.proxy_url).unwrap_or_default()).ok();
              }
              Err(e) => {
                st.mail_status = format!("连接测试失败：{}", e.chars().take(120).collect::<String>());
              }
            }
          }
          mail_set_accounts_refresh(&ctx2);
          refresh_now(&ctx2);
        });
      });
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_refresh(move || {
      handle_mail_refresh(&ctx, false);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_search_edited(move |t| {
      let mut st = ctx.state.lock().unwrap();
      st.mail_search = t.to_string();
      drop(st);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_open(move |idx| {
      let i = idx.max(0) as usize;
      let (acc_id, uid) = {
        let st = ctx.state.lock().unwrap();
        let view = mail_filtered(&st);
        let Some(si) = view.get(i).copied() else { return };
        let Some(m) = st.mail_summaries.get(si) else { return };
        (st.mail_active.clone(), m.uid)
      };
      if acc_id.is_empty() {
        return;
      }
      {
        let mut st = ctx.state.lock().unwrap();
        st.mail_selected = uid;
        st.mail_summaries = mailbox::mark_read(&acc_id, uid);
        st.mail_accounts = mailbox::load_accounts();
      }
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_copy_code(move |code| {
      let c = code.to_string();
      if c.is_empty() {
        return;
      }
      copy_text(&c);
      toast(&ctx, "已复制验证码");
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_polling_toggled(move |on| {
      {
        let mut st = ctx.state.lock().unwrap();
        st.mail_polling = on;
        st.prefs_dirty = true;
        st.mail_status = if on { format!("后台轮询已开启（每 {} 秒）", st.mail_poll_secs) } else { "后台轮询已关闭".to_string() };
      }
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_notify_toggled(move |on| {
      {
        let mut st = ctx.state.lock().unwrap();
        st.mail_notify = on;
        st.prefs_dirty = true;
      }
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_body_close(move || {
      ctx.state.lock().unwrap().mail_selected = 0;
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_compose_open_new(move || {
      let mut st = ctx.state.lock().unwrap();
      st.mail_compose_open = true;
      st.mail_compose_to.clear();
      st.mail_compose_subject.clear();
      st.mail_compose_body.clear();
      st.mail_compose_status.clear();
      st.mail_compose_parent.clear();
      st.mail_compose_busy = false;
      drop(st);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_compose_open_reply(move || {
      let mut st = ctx.state.lock().unwrap();
      let sel = st.mail_summaries.iter().find(|m| m.uid == st.mail_selected).cloned();
      let Some(m) = sel else { return };
      st.mail_compose_open = true;
      st.mail_compose_to = m.from_addr.clone();
      st.mail_compose_subject = if m.subject.to_lowercase().starts_with("re:") { m.subject.clone() } else { format!("Re: {}", m.subject) };
      st.mail_compose_body.clear();
      st.mail_compose_status.clear();
      st.mail_compose_parent = m.message_id.clone();
      st.mail_compose_busy = false;
      drop(st);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_compose_close(move || {
      ctx.state.lock().unwrap().mail_compose_open = false;
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_compose_field(move |field, value| {
      let f = field.to_string();
      let v = value.to_string();
      let mut st = ctx.state.lock().unwrap();
      match f.as_str() {
        "to" => st.mail_compose_to = v,
        "subject" => st.mail_compose_subject = v,
        "body" => st.mail_compose_body = v,
        _ => {}
      }
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_compose_send(move || {
      let (acc_id, to, subject, body, parent) = {
        let mut st = ctx.state.lock().unwrap();
        if st.mail_compose_busy {
          return;
        }
        st.mail_compose_busy = true;
        st.mail_compose_status = "正在通过独立代理 SMTP 发送…".to_string();
        drop(st);
        refresh_now(&ctx);
        let st = ctx.state.lock().unwrap();
        (
          st.mail_active.clone(),
          st.mail_compose_to.clone(),
          st.mail_compose_subject.clone(),
          st.mail_compose_body.clone(),
          st.mail_compose_parent.clone(),
        )
      };
      let ctx2 = Arc::clone(&ctx);
      ctx.rt.spawn(async move {
        let res = mailbox::send_mail(&acc_id, &to, &subject, &body, if parent.is_empty() { None } else { Some(parent.as_str()) }).await;
        let _ = slint::invoke_from_event_loop(move || {
          let mut st = ctx2.state.lock().unwrap();
          st.mail_compose_busy = false;
          match res {
            Ok(()) => {
              st.mail_compose_open = false;
              st.mail_compose_status.clear();
              drop(st);
              toast(&ctx2, "邮件已发送");
            }
            Err(e) => {
              st.mail_compose_status = format!("发送失败：{}", e.chars().take(120).collect::<String>());
              drop(st);
            }
          }
          refresh_now(&ctx2);
        });
      });
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_form_close(move || {
      {
        let mut st = ctx.state.lock().unwrap();
        st.mail_form_open = false;
        st.mail_form_busy = false;
      }
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_form_field(move |field, value| {
      let f = field.to_string();
      let v = value.to_string();
      let mut st = ctx.state.lock().unwrap();
      match f.as_str() {
        "email" => st.mail_form_email = v,
        "alias" => st.mail_form_alias = v,
        "proxy" => st.mail_form_proxy = v,
        "client-id" => st.mail_form_client_id = v,
        "client-secret" => st.mail_form_client_secret = v,
        "secret" => st.mail_form_secret = v,
        _ => {}
      }
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_form_set_provider(move |p| {
      ctx.state.lock().unwrap().mail_form_provider = p.to_string();
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_form_submit(move |action| {
      let act = action.to_string();
      let info = {
        let mut st = ctx.state.lock().unwrap();
        if st.mail_form_busy {
          return;
        }
        (
          st.mail_form_mode.clone(),
          st.mail_form_id.clone(),
          st.mail_form_provider.clone(),
          st.mail_form_email.clone(),
          st.mail_form_alias.clone(),
          st.mail_form_proxy.clone(),
          st.mail_form_client_id.clone(),
          st.mail_form_client_secret.clone(),
          st.mail_form_secret.clone(),
        )
      };
      let (mode, id, provider, email, alias, proxy, cid, csec, secret) = info;
      if mode == "proxy" {
        match mailbox::set_account_proxy(&id, &proxy) {
          Ok(()) => {
            let mut st = ctx.state.lock().unwrap();
            st.mail_form_open = false;
            drop(st);
            mail_set_accounts_refresh(&ctx);
            refresh_now(&ctx);
            toast(&ctx, "代理已保存");
          }
          Err(e) => {
            ctx.state.lock().unwrap().mail_form_status = e;
            refresh_now(&ctx);
          }
        }
        return;
      }
      if act == "save" {
        match mailbox::add_account(&provider, &email, &alias, &proxy, "oauth", &cid, &csec) {
          Ok(acc) => {
            let mut st = ctx.state.lock().unwrap();
            st.mail_form_open = false;
            st.mail_active = acc.id.clone();
            st.mail_summaries.clear();
            st.mail_selected = 0;
            drop(st);
            mail_set_accounts_refresh(&ctx);
            refresh_now(&ctx);
            if provider == "gmail" && !secret.trim().is_empty() {
              handle_setup_action(&ctx, "noop", "");
            }
            toast(&ctx, "已添加邮箱，点「浏览器授权（OAuth2）」完成首次授权");
          }
          Err(e) => {
            ctx.state.lock().unwrap().mail_form_status = e;
            refresh_now(&ctx);
          }
        }
        return;
      }
      // oauth / password：先创建账号（如尚未创建）
      let acc = if id.is_empty() {
        match mailbox::add_account(&provider, &email, &alias, &proxy, if act == "password" { "password" } else { "oauth" }, &cid, &csec) {
          Ok(a) => a,
          Err(e) => {
            ctx.state.lock().unwrap().mail_form_status = e;
            refresh_now(&ctx);
            return;
          }
        }
      } else {
        match mailbox::find_account(&id) {
          Some(a) => a,
          None => return,
        }
      };
      {
        let mut st = ctx.state.lock().unwrap();
        st.mail_form_id = acc.id.clone();
        st.mail_form_busy = true;
        st.mail_form_status = "正在启动独立 Moltskin 159 指纹授权大窗…".into();
      }
      refresh_now(&ctx);
      let ctx2 = Arc::clone(&ctx);
      let acc_id = acc.id.clone();
      let email_s = acc.email.clone();
      if act == "password" {
        let pwd = secret.clone();
        ctx.rt.spawn(async move {
          let res = mailbox::connect_with_app_password(&acc_id, &pwd).await;
          let _ = slint::invoke_from_event_loop(move || {
            {
              let mut st = ctx2.state.lock().unwrap();
              st.mail_form_busy = false;
              match res {
                Ok(()) => {
                  st.mail_form_open = false;
                  st.mail_form_status.clear();
                  st.mail_active = acc_id.clone();
                  st.mail_summaries = mailbox::load_cache(&acc_id);
                  st.mail_selected = 0;
                  st.mail_status = format!("{email_s} 已用应用专用密码连接成功");
                }
                Err(e) => st.mail_form_status = e.chars().take(180).collect(),
              }
            }
            mail_set_accounts_refresh(&ctx2);
            refresh_now(&ctx2);
            if act == "password" {
              handle_mail_refresh(&ctx2, false);
            }
          });
        });
        return;
      }
      ctx.rt.spawn(async move {
        let res = mailbox::oauth_login_flow(&acc_id).await;
        let _ = slint::invoke_from_event_loop(move || {
          {
            let mut st = ctx2.state.lock().unwrap();
            st.mail_form_busy = false;
            match res {
              Ok(msg) => {
                st.mail_form_open = false;
                st.mail_form_status.clear();
                st.mail_active = acc_id.clone();
                st.mail_status = format!("{email_s} {msg}");
                st.mail_summaries = mailbox::load_cache(&acc_id);
                st.mail_selected = 0;
              }
              Err(e) => st.mail_form_status = e.chars().take(200).collect(),
            }
          }
          mail_set_accounts_refresh(&ctx2);
          refresh_now(&ctx2);
          handle_mail_refresh(&ctx2, false);
        });
      });
    });
  }
}

// ---------------------------------------------------------------------------
// 菜单 / 对话框逻辑
// ---------------------------------------------------------------------------
fn menu_item(label: &str, value: &str, glyph: &str, danger: bool) -> MenuItem {
  MenuItem {
    label: SharedString::from(label.to_string()),
    value: SharedString::from(value.to_string()),
    glyph: SharedString::from(glyph.to_string()),
    danger,
    disabled: false,
    checked: false,
    color: slint::Color::default(),
    sub: SharedString::default(),
  }
}

fn menu_item_sub(label: &str, value: &str, sub: &str, checked: bool, disabled: bool) -> MenuItem {
  MenuItem {
    label: SharedString::from(label.to_string()),
    value: SharedString::from(value.to_string()),
    glyph: SharedString::default(),
    danger: false,
    disabled,
    checked,
    color: slint::Color::default(),
    sub: SharedString::from(sub.to_string()),
  }
}

fn open_quick_add_menu(ctx: &Arc<AppCtx>, x: f32, y: f32) {
  let mut items: Vec<MenuItem> = Vec::new();
  items.push(menu_item("发起多 AI 群聊", "qa:new-group", "\u{E716}", false));
  let providers: Vec<(String, String)> = {
    let st = ctx.state.lock().unwrap();
    let Some(snap) = st.snapshot.as_ref() else { return };
    snap.get("providers")
      .and_then(Value::as_array)
      .map(|arr| {
        arr.iter()
          .filter(|p| jb(p, "enabled") && jstr(p, "id") != "pickle")
          .map(|p| {
            let id = jstr(p, "id").to_string();
            let sn = jstr(p, "shortName");
            let name = if sn.is_empty() { jstr(p, "name").to_string() } else { sn.to_string() };
            (id, name)
          })
          .collect()
      })
      .unwrap_or_default()
  };
  for (pid, name) in providers {
    items.push(menu_item(&format!("新增 {name} 账号"), &format!("qa:add:{pid}"), "\u{E710}", false));
  }
  items.push(menu_item("新增自定义平台（第 3 回合）", "qa:custom-provider", "\u{E710}", false));
  items.push(menu_item("管理账号与平台（第 3 回合）", "qa:manage", "\u{E713}", false));
  let mut st = ctx.state.lock().unwrap();
  st.menu = MenuState {
    kind: 4,
    x,
    y,
    title: "快速新建".into(),
    items,
    ..Default::default()
  };
}

fn open_row_menu(ctx: &Arc<AppCtx>, key: &str, kind: i32, x: f32, y: f32) {
  let mut items: Vec<MenuItem> = Vec::new();
  let mut title = String::new();
  if kind == 1 {
    // 账号
    let (k, pid, uuid) = split_slot_key(key);
    if k != 'a' {
      return;
    }
    let (alias, native, pinned, supports) = {
      let st = ctx.state.lock().unwrap();
      let Some(snap) = st.snapshot.as_ref() else { return };
      let Some(acc) = snap_account(snap, &pid, &uuid) else { return };
      let platform = jstr(snap, "platform");
      (
        alias_of(acc),
        uses_native_direct_stage(acc, platform),
        st.prefs.pinned.iter().any(|x| x.as_str() == key),
        supports_lightweight_mode(acc, platform),
      )
    };
    title = alias;
    if is_web_capable_provider(&pid) {
      items.push(menu_item("打开 / 置顶浏览器窗口", &format!("acct:open-win:{key}"), "\u{E774}", false));
    }
    if native {
      items.push(menu_item("打开协议聊天", &format!("acct:open:{key}"), "\u{E8BD}", false));
    } else {
      items.push(menu_item("切换到该账号（状态卡）", &format!("acct:open:{key}"), "\u{E8BD}", false));
    }
    items.push(menu_item("重新登录 / 刷新网页", &format!("acct:reload:{key}"), "\u{E72C}", false));
    if supports {
      items.push(menu_item(
        if native { "切回网页模式" } else { "切到协议模式" },
        &format!("acct:mode:{key}"),
        "\u{E8AB}",
        false,
      ));
    }
    if is_web_capable_provider(&pid) {
      items.push(menu_item("换新指纹", &format!("acct:rotate:{key}"), "\u{E8D7}", false));
      items.push(menu_item("休眠释放", &format!("acct:sleep:{key}"), "\u{E708}", false));
    }
    if matches!(pid.as_str(), "cue" | "hark" | "dot" | "gemini" | "xiaodou") {
      items.push(menu_item("登录 / 重新授权…", &format!("acct:auth:{key}"), "\u{E72E}", false));
    }
    items.push(menu_item("复制 Cookie", &format!("acct:cookie:{key}"), "\u{E8C8}", false));
    items.push(menu_item("编辑账号（备注 / 代理 / 时区 / 语言 / 代理池）", &format!("acct:edit:{key}"), "\u{E70F}", false));
    items.push(menu_item(if pinned { "取消置顶" } else { "置顶" }, &format!("acct:pin:{key}"), "\u{E840}", false));
    items.push(menu_item("移除该账号", &format!("acct:remove:{key}"), "\u{E74D}", true));
  } else if kind == 2 {
    // 群聊
    let (k, gid, _) = split_slot_key(key);
    if k != 'g' {
      return;
    }
    let (name, pinned) = {
      let st = ctx.state.lock().unwrap();
      let Some(snap) = st.snapshot.as_ref() else { return };
      let Some(g) = snap_group(snap, &gid) else { return };
      (jstr(g, "name").to_string(), st.prefs.pinned.iter().any(|x| x.as_str() == key))
    };
    title = if name.is_empty() { "群聊".into() } else { name };
    items.push(menu_item("打开群聊", &format!("grp:open:{key}"), "\u{E8BD}", false));
    items.push(menu_item("详情信息 · 群成员", &format!("grp:detail:{key}"), "\u{E716}", false));
    items.push(menu_item("编辑群名", &format!("grp:rename:{key}"), "\u{E70F}", false));
    items.push(menu_item("切换工作流", &format!("grp:workflow:{key}"), "\u{E8AB}", false));
    items.push(menu_item("清空群聊记录", &format!("grp:clear:{key}"), "\u{E74D}", false));
    items.push(menu_item(if pinned { "取消置顶" } else { "置顶" }, &format!("grp:pin:{key}"), "\u{E840}", false));
    items.push(menu_item("删除群聊", &format!("grp:delete:{key}"), "\u{E74D}", true));
  } else if kind == 3 {
    // 消息视图里的直聊会话
    let (k, pid, uuid) = split_slot_key(key);
    if k != 'a' {
      return;
    }
    let (alias, pinned, conv_key) = {
      let st = ctx.state.lock().unwrap();
      let Some(snap) = st.snapshot.as_ref() else { return };
      let Some(acc) = snap_account(snap, &pid, &uuid) else { return };
      (alias_of(acc), st.prefs.pinned.iter().any(|x| x.as_str() == key), format!("direct:{pid}:{uuid}"))
    };
    title = alias;
    items.push(menu_item("打开会话", &format!("conv:open:{key}"), "\u{E8BD}", false));
    items.push(menu_item(if pinned { "取消置顶" } else { "置顶" }, &format!("conv:pin:{key}"), "\u{E840}", false));
    items.push(menu_item("移出消息列表", &format!("conv:hide:{conv_key}"), "\u{E738}", false));
  } else {
    return;
  }
  let mut st = ctx.state.lock().unwrap();
  st.menu = MenuState {
    kind: 2,
    x,
    y,
    title,
    items,
    target_key: key.to_string(),
    msg_id: String::new(),
    slot: st.active_slot,
  };
}

fn open_bubble_menu(ctx: &Arc<AppCtx>, msg_id: &str, x: f32, y: f32) {
  let slot = ctx.state.lock().unwrap().active_slot;
  let info = {
    let st = ctx.state.lock().unwrap();
    if st.multi_mode[slot] {
      return;
    }
    let Some(m) = find_message_in_state(&st, slot, msg_id) else { return };
    let is_own = jstr(&m, "role") == "user";
    let has_text = !jstr(&m, "content").trim().is_empty();
    let has_media = m.get("media").and_then(Value::as_array).map(|a| !a.is_empty()).unwrap_or(false);
    (is_own, has_text, has_media)
  };
  let (is_own, has_text, has_media) = info;
  // R8：无正文且无附件/无重发内容的空气泡不弹菜单
  if !has_text && !has_media {
    return;
  }
  let mut items: Vec<MenuItem> = Vec::new();
  if has_text {
    items.push(menu_item("选择", "b:select", "", false));
    items.push(menu_item("复制", "b:copy", "", false));
  }
  items.push(menu_item("引用", "b:quote", "", false));
  if is_own && (has_text || has_media) {
    items.push(menu_item("重发", "b:resend", "", false));
  }
  items.push(menu_item("多选", "b:multi", "", false));
  items.push(menu_item("删除", "b:delete", "", true));
  let mut st = ctx.state.lock().unwrap();
  st.menu = MenuState {
    kind: 3,
    x,
    y,
    title: String::new(),
    items,
    target_key: String::new(),
    msg_id: msg_id.to_string(),
    slot,
  };
}

fn handle_menu_item(ctx: &Arc<AppCtx>, value: &str) {
  if value == "noop" {
    return;
  }
  if let Some(rest) = value.strip_prefix("qa:add:") {
    let pid = rest.to_string();
    let short = { ctx.state.lock().unwrap().snapshot.clone().map(|s| provider_short(&s, &pid)).unwrap_or_default() };
    let mut st = ctx.state.lock().unwrap();
    st.dlg = DialogState {
      kind: 2,
      title: format!("新增 {short} 账号"),
      text: "输入账号备注名（别名）".into(),
      input: String::new(),
      ok_text: "下一步".into(),
      ..Default::default()
    };
    st.dlg_action = DlgAction::AddAccount(pid);
    drop(st);
    refresh_now(ctx);
    return;
  }
  if value == "qa:auth-menu" {
    return;
  }
  if value == "qa:new-group" {
    let mut st = ctx.state.lock().unwrap();
    st.dlg = DialogState {
      kind: 2,
      title: "发起多 AI 群聊".into(),
      text: "输入群聊名称".into(),
      input: String::new(),
      ok_text: "下一步".into(),
      ..Default::default()
    };
    st.dlg_action = DlgAction::NewGroupName;
    drop(st);
    return;
  }
  if value == "qa:custom-provider" {
    let mut st = ctx.state.lock().unwrap();
    st.dlg = DialogState {
      kind: 2,
      title: "新增自定义平台".into(),
      text: "步骤 1/2：站点名称（例如 Momo）".into(),
      input: String::new(),
      ok_text: "下一步".into(),
      ..Default::default()
    };
    st.dlg_action = DlgAction::CustomProviderName;
    drop(st);
    refresh_now(ctx);
    return;
  }
  if value == "qa:manage" {
    let items: Vec<DlgItem> = {
      let st = ctx.state.lock().unwrap();
      let Some(snap) = st.snapshot.as_ref() else { return };
      let mut out: Vec<DlgItem> = Vec::new();
      for p in snap.get("providers").and_then(Value::as_array).cloned().unwrap_or_default() {
        let pid = jstr(&p, "id").to_string();
        if pid == "pickle" {
          continue;
        }
        let count = snap
          .get("accounts")
          .and_then(Value::as_array)
          .map(|a| a.iter().filter(|x| jstr(x, "providerId") == pid).count())
          .unwrap_or(0);
        let custom = jb(&p, "isCustom") || pid.starts_with("custom");
        out.push(DlgItem {
          id: SharedString::from(pid.clone()),
          label: SharedString::from(jstr(&p, "name").to_string()),
          sub: SharedString::from(format!(
            "{} 个账号{}",
            count,
            if custom { " · 自定义平台（点 × 删除平台）" } else { " · 内置平台" }
          )),
          glyph: SharedString::default(),
          color: avatar_color(&pid),
          removable: custom,
          checked: false,
          danger: custom,
        });
      }
      out
    };
    let mut st = ctx.state.lock().unwrap();
    st.dlg = DialogState {
      kind: 3,
      title: "管理账号与平台".into(),
      hint: "自定义平台可点右侧 × 删除（会移除该平台下的账号条目，不会删除远端网站账号）；新增自定义平台 / 新增账号请用「+」菜单。".into(),
      items,
      ..Default::default()
    };
    st.dlg_action = DlgAction::CustomProviderManage;
    drop(st);
    refresh_now(ctx);
    return;
  }
  if let Some(rest) = value.strip_prefix("acct:") {
    let (action, key) = match rest.split_once(':') {
      Some((a, k)) => (a, k),
      None => return,
    };
    let (k, pid, uuid) = split_slot_key(key);
    if k != 'a' {
      return;
    }
    let slot = ctx.state.lock().unwrap().active_slot;
    match action {
      "open-win" => start_fp_launch(ctx, slot, &pid, &uuid),
      "open" => open_key_in_slot(ctx, slot, key),
      "reload" => run_cmd_snapshot(ctx, "reload_account", json!({ "providerId": pid, "uuid": uuid })),
      "mode" => {
        let native = {
          let st = ctx.state.lock().unwrap();
          let Some(snap) = st.snapshot.as_ref() else { return };
          let platform = jstr(snap, "platform");
          snap_account(snap, &pid, &uuid).map(|a| uses_native_direct_stage(a, platform)).unwrap_or(false)
        };
        let enable_proto = !native;
        run_cmd_snapshot(ctx, "set_account_lightweight_chat", json!({ "providerId": pid, "uuid": uuid, "enabled": enable_proto }));
        if enable_proto {
          // 切回网页 → 直接弹独立大窗
          set_slot_key(ctx, slot, Some(account_key(&pid, &uuid)));
          start_fp_launch(ctx, slot, &pid, &uuid);
        }
      }
      "rotate" => {
        run_cmd_snapshot(ctx, "rotate_fp_seed", json!({ "providerId": pid, "uuid": uuid }));
        refresh_fp_state(ctx, &uuid);
        toast(ctx, "已换新指纹种子");
      }
      "sleep" => {
        run_cmd_snapshot(ctx, "sleep_fp_account", json!({ "uuid": uuid }));
        ctx.state.lock().unwrap().fp_running.remove(&uuid);
      }
      "cookie" => {
        run_cmd(ctx, "copy_account_cookie", json!({ "providerId": pid, "uuid": uuid }), move |ctx, res| {
          match res {
            Ok(_) => toast_on_ui(ctx, "已复制 Cookie"),
            Err(e) => {
              let msg: String = e.chars().take(100).collect();
              toast_on_ui(ctx, &format!("复制失败：{msg}"));
            }
          }
          refresh_now(ctx);
        });
      }
      "edit" => {
        let items: Vec<DlgItem> = {
          let st = ctx.state.lock().unwrap();
          let Some(snap) = st.snapshot.as_ref() else { return };
          let Some(acc) = snap_account(snap, &pid, &uuid) else { return };
          let alias = alias_of(acc);
          let proxy = acc.get("proxyUrl").and_then(Value::as_str).unwrap_or("");
          let proxy_pool = acc.get("proxyPoolId").and_then(Value::as_str).unwrap_or("");
          let tz = acc.get("timezone").and_then(Value::as_str).unwrap_or("");
          let lang = lang_label(acc);
          let mk = |id: &str, label: &str, val: &str| DlgItem {
            id: SharedString::from(id.to_string()),
            label: SharedString::from(label.to_string()),
            sub: SharedString::from(if val.is_empty() { "（未设置）".to_string() } else { val.to_string() }),
            glyph: SharedString::default(),
            color: avatar_color(&pid),
            removable: false,
            checked: false,
            danger: false,
          };
          vec![
            mk("alias", "备注名称", &alias),
            mk("proxy_url", "代理地址（socks5:// / http:// / 留空=直连）", proxy),
            mk("proxy_pool_id", "代理池 ID（留空=不用代理池）", proxy_pool),
            mk("timezone", "时区（如 Asia/Shanghai / 留空=跟随系统）", tz),
            mk("launch_lang", "启动语言（如 en-US / ja-JP / 留空=跟随系统）", &lang),
          ]
        };
        let title = format!("账号设置 · {}", items.first().map(|i| i.sub.to_string()).unwrap_or_default());
        let mut st = ctx.state.lock().unwrap();
        st.dlg = DialogState {
          kind: 3,
          title,
          hint: "点击任意一项修改（备注 / 代理 / 代理池 / 时区 / 语言）；修改后即时保存。".into(),
          items,
          ..Default::default()
        };
        st.dlg_action = DlgAction::AccountEdit(pid, uuid);
        drop(st);
        refresh_now(ctx);
      }
      "auth" => {
        open_auth_menu(ctx, &pid, &uuid);
      }
      "pin" => {
        let mut st = ctx.state.lock().unwrap();
        if st.prefs.pinned.contains(&key.to_string()) {
          st.prefs.pinned.retain(|x| x != key);
        } else {
          st.prefs.pinned.push(key.to_string());
        }
        st.prefs_dirty = true;
        drop(st);
        ctx.state.lock().unwrap().persist(&ctx.app_data_dir);
      }
      "remove" => {
        let alias = {
          let st = ctx.state.lock().unwrap();
          let Some(snap) = st.snapshot.as_ref() else { return };
          snap_account(snap, &pid, &uuid).map(alias_of).unwrap_or_default()
        };
        let mut st = ctx.state.lock().unwrap();
        st.dlg = DialogState {
          kind: 1,
          title: "移除账号".into(),
          text: format!("确定移除「{alias}」吗？只会从 Alan 移除该账号，不会删除远端平台账号。"),
          ok_text: "移除".into(),
          danger: true,
          ..Default::default()
        };
        st.dlg_action = DlgAction::RemoveAccount(pid, uuid);
        drop(st);
      }
      _ => {}
    }
    return;
  }
  if let Some(rest) = value.strip_prefix("grp:") {
    let (action, key) = match rest.split_once(':') {
      Some((a, k)) => (a, k),
      None => return,
    };
    let (_, gid, _) = split_slot_key(key);
    let slot = ctx.state.lock().unwrap().active_slot;
    match action {
      "open" => open_key_in_slot(ctx, slot, key),
      "detail" => open_group_detail(ctx, &gid),
      "rename" => {
        let name = {
          let st = ctx.state.lock().unwrap();
          st.snapshot.as_ref().and_then(|s| snap_group(s, &gid)).map(|g| jstr(g, "name").to_string()).unwrap_or_default()
        };
        let mut st = ctx.state.lock().unwrap();
        st.dlg = DialogState {
          kind: 2,
          title: "编辑群名".into(),
          text: "输入新的群聊名称".into(),
          input: name,
          ok_text: "保存".into(),
          ..Default::default()
        };
        st.dlg_action = DlgAction::GroupRename(gid);
        drop(st);
        refresh_now(ctx);
      }
      "clear" => {
        let name = {
          let st = ctx.state.lock().unwrap();
          st.snapshot.as_ref().and_then(|s| snap_group(s, &gid)).map(|g| jstr(g, "name").to_string()).unwrap_or_default()
        };
        open_confirm(
          ctx,
          "清空群聊记录",
          &format!("确定清空群聊「{name}」的全部聊天记录吗？此操作不可恢复。"),
          "清空",
          true,
          DlgAction::GroupClear(gid),
        );
      }
      "workflow" => {
        let cur = {
          let st = ctx.state.lock().unwrap();
          st.snapshot
            .as_ref()
            .and_then(|s| snap_group(s, &gid))
            .and_then(|g| g.get("workflowMode"))
            .and_then(Value::as_str)
            .unwrap_or("parallel")
            .to_string()
        };
        let modes = [
          ("parallel", "并行广播", "所有成员同时收到并各自回复"),
          ("review", "串行交叉评审", "成员依次审阅上一位的输出"),
          ("a2a_relay", "接力协同 (A2A)", "按顺序接力处理，上一位交给下一位"),
          ("commander", "指挥官派活", "由指挥官拆分派活并汇总"),
        ];
        let items: Vec<DlgItem> = modes
          .iter()
          .map(|(id, label, sub)| DlgItem {
            id: SharedString::from(id.to_string()),
            label: SharedString::from(label.to_string()),
            sub: SharedString::from(sub.to_string()),
            glyph: SharedString::default(),
            color: slint::Color::from_rgb_u8(70, 110, 200),
            removable: false,
            checked: *id == cur,
            danger: false,
          })
          .collect();
        let mut st = ctx.state.lock().unwrap();
        st.dlg = DialogState {
          kind: 3,
          title: "切换群聊工作流".into(),
          hint: "点击选择工作流模式，立即生效。".into(),
          items,
          ..Default::default()
        };
        st.dlg_action = DlgAction::GroupWorkflow(gid);
        drop(st);
        refresh_now(ctx);
      }
      "pin" => {
        let mut st = ctx.state.lock().unwrap();
        if st.prefs.pinned.contains(&key.to_string()) {
          st.prefs.pinned.retain(|x| x != key);
        } else {
          st.prefs.pinned.push(key.to_string());
        }
        st.prefs_dirty = true;
        drop(st);
        ctx.state.lock().unwrap().persist(&ctx.app_data_dir);
      }
      "delete" => {
        let name = {
          let st = ctx.state.lock().unwrap();
          st.snapshot.as_ref().and_then(|s| snap_group(s, &gid)).map(|g| jstr(g, "name").to_string()).unwrap_or_default()
        };
        let mut st = ctx.state.lock().unwrap();
        st.dlg = DialogState {
          kind: 1,
          title: "删除群聊".into(),
          text: format!("确定删除群聊「{name}」吗？群聊记录将从本机移除。"),
          ok_text: "删除".into(),
          danger: true,
          ..Default::default()
        };
        st.dlg_action = DlgAction::RemoveGroup(gid);
        drop(st);
      }
      _ => {}
    }
    return;
  }
  if let Some(rest) = value.strip_prefix("conv:") {
    let (action, key) = match rest.split_once(':') {
      Some((a, k)) => (a, k),
      None => return,
    };
    if action == "open" {
      let slot = ctx.state.lock().unwrap().active_slot;
      open_key_in_slot(ctx, slot, key);
    } else if action == "pin" {
      let mut st = ctx.state.lock().unwrap();
      if st.prefs.pinned.contains(&key.to_string()) {
        st.prefs.pinned.retain(|x| x != key);
      } else {
        st.prefs.pinned.push(key.to_string());
      }
      st.prefs_dirty = true;
      drop(st);
      ctx.state.lock().unwrap().persist(&ctx.app_data_dir);
    } else if action == "hide" {
      // rest after "hide:" is the conv_key
      let conv_key = key.to_string();
      let last_ts = {
        let st = ctx.state.lock().unwrap();
        st.snapshot.as_ref().map(|snap| conv_last_ts(snap, &conv_key)).unwrap_or(0)
      };
      let mut st = ctx.state.lock().unwrap();
      st.prefs.hidden_convs.insert(conv_key, last_ts.max(1));
      st.prefs_dirty = true;
      drop(st);
      ctx.state.lock().unwrap().persist(&ctx.app_data_dir);
    }
    return;
  }
  if let Some(rest) = value.strip_prefix("select-cue-agent:") {
    if let Some((uuid, uid)) = rest.split_once(':') {
      run_cmd_snapshot(ctx, "select_cue_agent", json!({ "uuid": uuid, "agentUid": uid }));
    }
    return;
  }
  if let Some(rest) = value.strip_prefix("switch-topic:") {
    let parts: Vec<&str> = rest.splitn(3, ':').collect();
    if parts.len() == 3 {
      run_cmd_snapshot(ctx, "switch_direct_chat_topic", json!({ "providerId": parts[0], "uuid": parts[1], "topicId": parts[2] }));
    }
    return;
  }
  if let Some(rest) = value.strip_prefix("del-topic:") {
    let parts: Vec<&str> = rest.splitn(3, ':').collect();
    if parts.len() == 3 {
      open_confirm(
        ctx,
        "删除话题",
        "确定删除当前话题吗？该话题下的聊天记录会从本机移除（不可恢复）。",
        "删除话题",
        true,
        DlgAction::TopicDelete(parts[0].to_string(), parts[1].to_string(), parts[2].to_string()),
      );
    }
    return;
  }
  // 气泡菜单
  let menu = ctx.state.lock().unwrap().menu.clone();
  let slot = menu.slot.min(3);
  match value {
    "b:copy" => {
      let has_body = {
        let st = ctx.state.lock().unwrap();
        find_message_in_state(&st, slot, &menu.msg_id).map(|m| !jstr(&m, "content").trim().is_empty()).unwrap_or(false)
      };
      if has_body {
        // 交给 Slint 气泡：有选区复制选区，无选区回调 copy-msg
        UI.with(|c| {
          if let Some(h) = c.borrow().as_ref() {
            if let Some(ui) = h.ui.upgrade() {
              let app = ui.global::<App>();
              app.set_action_msg_id(SharedString::from(menu.msg_id.clone()));
              app.set_action_kind(1);
              app.set_action_tick(app.get_action_tick().wrapping_add(1));
            }
          }
        });
      } else {
        let text = {
          let st = ctx.state.lock().unwrap();
          find_message_in_state(&st, slot, &menu.msg_id).map(|m| jstr(&m, "content").to_string()).unwrap_or_default()
        };
        if !text.is_empty() {
          copy_text(&text);
          toast(ctx, "已复制");
        }
      }
    }
    "b:select" => {
      UI.with(|c| {
        if let Some(h) = c.borrow().as_ref() {
          if let Some(ui) = h.ui.upgrade() {
            let app = ui.global::<App>();
            app.set_action_msg_id(SharedString::from(menu.msg_id.clone()));
            app.set_action_kind(2);
            app.set_action_tick(app.get_action_tick().wrapping_add(1));
          }
        }
      });
    }
    "b:quote" => {
      let quote = {
        let st = ctx.state.lock().unwrap();
        find_message_in_state(&st, slot, &menu.msg_id).map(|m| {
          let sender = if jstr(&m, "role") == "user" {
            "我".to_string()
          } else {
            let sn = jstr(&m, "senderName").trim();
            if sn.is_empty() { "AI".to_string() } else { sn.to_string() }
          };
          let mut text = {
            let c = jstr(&m, "content").to_string();
            if let Some((_, _, rest)) = parse_quoted(&c) {
              rest
            } else {
              c
            }
          };
          if text.trim().is_empty() {
            let media = m.get("media").and_then(Value::as_array).cloned().unwrap_or_default();
            text = media.iter().map(human_media_name).collect::<Vec<_>>().join("、");
          }
          Quote {
            id: menu.msg_id.clone(),
            sender,
            text: text.trim().to_string(),
          }
        })
      };
      if let Some(q) = quote {
        ctx.state.lock().unwrap().quotes[slot] = Some(q);
      }
    }
    "b:resend" => {
      let content = {
        let st = ctx.state.lock().unwrap();
        find_message_in_state(&st, slot, &menu.msg_id).map(|m| jstr(&m, "content").to_string()).unwrap_or_default()
      };
      if content.trim().is_empty() {
        return;
      }
      let key = ctx.state.lock().unwrap().slots[slot].clone().unwrap_or_default();
      let (kind, a, b) = split_slot_key(&key);
      match kind {
        'a' => {
          run_cmd_snapshot(ctx, "send_direct_message", json!({ "providerId": a, "uuid": b, "content": content }));
        }
        'g' => {
          run_cmd_snapshot(ctx, "send_group_message", json!({ "groupId": a, "content": content }));
        }
        _ => {}
      }
    }
    "b:multi" => {
      let mut st = ctx.state.lock().unwrap();
      st.multi_mode[slot] = true;
      st.multi_checked[slot].clear();
      // R8：进入多选时预勾选当前条
      st.multi_checked[slot].insert(menu.msg_id.clone());
    }
    "b:delete" => {
      let mut st = ctx.state.lock().unwrap();
      let key = st.slots[slot].clone().unwrap_or_default();
      st.dlg = DialogState {
        kind: 1,
        title: "删除聊天消息".into(),
        text: "确定删除这条消息吗？只从本机聊天记录移除，不会撤回、也不会删除另一台设备上的记录；同步时也不会再把它们补回来。".into(),
        ok_text: "删除".into(),
        danger: true,
        ..Default::default()
      };
      st.dlg_action = DlgAction::DeleteMsgs(key, vec![menu.msg_id.clone()]);
    }
    _ => {}
  }
  refresh_now(ctx);
}

fn open_group_detail(ctx: &Arc<AppCtx>, gid: &str) {
  let items = {
    let st = ctx.state.lock().unwrap();
    let Some(snap) = st.snapshot.as_ref() else { return };
    let Some(g) = snap_group(snap, gid) else { return };
    let members = g.get("members").and_then(Value::as_array).cloned().unwrap_or_default();
    let multi = members.len() > 1;
    members
      .iter()
      .map(|m| {
        let pid = jstr(m, "providerId").to_string();
        let uuid = jstr(m, "uuid").to_string();
        let acc = snap_account(snap, &pid, &uuid);
        let label = acc.map(alias_of).unwrap_or_else(|| format!("{pid}:{}", uuid.chars().take(8).collect::<String>()));
        let offline = acc.map(|a| jstr(a, "authState") == "logged_out").unwrap_or(true);
        let sub = format!(
          "{} · {}",
          provider_short(snap, &pid),
          if offline { "已退出 / 掉线（仍可一键踢出）" } else { "在线" }
        );
        DlgItem {
          id: SharedString::from(format!("{pid}:{uuid}")),
          label: SharedString::from(label),
          sub: SharedString::from(sub),
          glyph: SharedString::default(),
          color: avatar_color(&pid),
          removable: multi,
          checked: false,
          danger: offline,
        }
      })
      .collect()
  };
  let name = {
    let st = ctx.state.lock().unwrap();
    st.snapshot.as_ref().and_then(|s| snap_group(s, gid)).map(|g| jstr(g, "name").to_string()).unwrap_or_default()
  };
  let mut st = ctx.state.lock().unwrap();
  st.dlg = DialogState {
    kind: 3,
    title: format!("详情信息 · 群成员（{name}）"),
    hint: "点右侧 × 可一键移出该成员（至少保留 1 人；掉线 / 已退出成员同样可踢出）".into(),
    items,
    ..Default::default()
  };
  st.dlg_action = DlgAction::GroupDetail(gid.to_string());
  drop(st);
  refresh_now(ctx);
}

fn open_avatar_picker(ctx: &Arc<AppCtx>, agent_uid: &str, agent_name: &str) {
  let key = if !agent_uid.trim().is_empty() {
    agent_uid.trim().to_string()
  } else {
    format!("name:{}", agent_name.trim())
  };
  let mut st = ctx.state.lock().unwrap();
  st.avatar_ctx = Some(key);
  st.dlg = DialogState {
    kind: 4,
    title: format!("更换头像 · {}", if agent_name.trim().is_empty() { "Agent" } else { agent_name.trim() }),
    ..Default::default()
  };
  drop(st);
  refresh_now(ctx);
}

fn handle_dlg_ok(ctx: &Arc<AppCtx>, input: &str) {
  let (action, dlg_kind) = {
    let st = ctx.state.lock().unwrap();
    (st.dlg_action.clone(), st.dlg.kind)
  };
  // 群成员多选（新群）确认
  if dlg_kind == 5 {
    let (name, members) = {
      let st = ctx.state.lock().unwrap();
      let mut members: Vec<Value> = Vec::new();
      for key in &st.group_pick_selected {
        let (_, pid, uuid) = split_slot_key(key);
        members.push(json!({ "providerId": pid, "uuid": uuid }));
      }
      (st.group_new_name.clone(), members)
    };
    if members.is_empty() {
      toast(ctx, "请至少选择 1 个 AI 成员");
      return;
    }
    {
      let mut st = ctx.state.lock().unwrap();
      st.dlg = DialogState::default();
      st.dlg_action = DlgAction::None;
    }
    run_cmd_snapshot(ctx, "create_group_chat", json!({ "name": name, "members": members }));
    return;
  }
  match action {
    DlgAction::RemoveAccount(pid, uuid) => {
      close_dlg(ctx);
      run_cmd_snapshot(ctx, "remove_account", json!({ "providerId": pid, "uuid": uuid }));
    }
    DlgAction::RemoveAccounts(keys) => {
      close_dlg(ctx);
      for k in keys {
        let (kind, pid, uuid) = split_slot_key(&k);
        if kind == 'a' {
          run_cmd_snapshot(ctx, "remove_account", json!({ "providerId": pid, "uuid": uuid }));
        }
      }
      let mut st = ctx.state.lock().unwrap();
      st.batch_mode = false;
      st.checked.clear();
    }
    DlgAction::RemoveGroup(gid) => {
      close_dlg(ctx);
      run_cmd_snapshot(ctx, "delete_group_chat", json!({ "groupId": gid }));
    }
    DlgAction::DeleteMsgs(slot_key, ids) => {
      close_dlg(ctx);
      let (kind, a, b) = split_slot_key(&slot_key);
      match kind {
        'a' => {
          run_cmd_snapshot(ctx, "delete_direct_messages", json!({ "providerId": a, "uuid": b, "messageIds": ids }));
        }
        'g' => {
          run_cmd_snapshot(ctx, "delete_group_messages", json!({ "groupId": a, "messageIds": ids }));
        }
        _ => {}
      }
      let mut st = ctx.state.lock().unwrap();
      for s in 0..4 {
        st.multi_checked[s].clear();
        st.multi_mode[s] = false;
        // R10：删除正在被引用的消息 → 引用条自动清空
        if let Some(q) = &st.quotes[s] {
          if ids.iter().any(|i| i == &q.id) {
            st.quotes[s] = None;
          }
        }
      }
    }
    DlgAction::RenameAccount(pid, uuid) => {
      let alias = input.trim().to_string();
      close_dlg(ctx);
      if alias.is_empty() {
        return;
      }
      run_cmd_snapshot(ctx, "rename_account", json!({ "providerId": pid, "uuid": uuid, "alias": alias }));
    }
    DlgAction::AddAccount(pid) => {
      let alias = input.trim().to_string();
      let short = ctx.state.lock().unwrap().snapshot.clone().map(|s| provider_short(&s, &pid)).unwrap_or_default();
      let mut st = ctx.state.lock().unwrap();
      st.dlg = DialogState {
        kind: 2,
        title: format!("新增 {short} 账号 · 代理"),
        text: "步骤 2/2：独立代理地址（可留空 = 直连；socks5://user:pass@host:port 或 http://host:port）".into(),
        input: String::new(),
        ok_text: "创建".into(),
        ..Default::default()
      };
      st.dlg_action = DlgAction::AddAccountProxy(pid, alias);
      drop(st);
      refresh_now(ctx);
    }
    DlgAction::ClearCfRoom => {
      close_dlg(ctx);
      let ctx2 = Arc::clone(ctx);
      run_cmd(&ctx2, "cf_sync_clear_room", json!({}), move |ctx, res| {
        match res {
          Ok(_) => set_setup_status(ctx, "已清空云端房间数据"),
          Err(e) => set_setup_status(ctx, &format!("清空云端失败：{}", e.chars().take(120).collect::<String>())),
        }
        refresh_now(ctx);
      });
    }
    DlgAction::AllowRestore => {
      close_dlg(ctx);
      let ctx2 = Arc::clone(ctx);
      run_cmd(&ctx2, "clear_local_deleted_items", json!({}), move |ctx, res| {
        match res {
          Ok(_) => {
            set_setup_status(ctx, "已清空本机已删记录，下次点「立即同步」即可从另一台设备补回");
            toast_on_ui(ctx, "已清空本机已删记录");
          }
          Err(e) => set_setup_status(ctx, &format!("清空失败：{}", e.chars().take(120).collect::<String>())),
        }
        refresh_now(ctx);
      });
    }
    DlgAction::KernelConfirm(kind) => {
      close_dlg(ctx);
      let ctx2 = Arc::clone(ctx);
      match kind.as_str() {
        "install" => {
          run_cmd(&ctx2, "install_fp_kernel", json!({}), move |ctx, res| {
            match res {
              Ok(v) => {
                let info = format_kernel_status(&v);
                set_setup_status(ctx, &format!("指纹内核安装完成：{info}"));
                ctx.state.lock().unwrap().kernel_info = info;
              }
              Err(e) => set_setup_status(ctx, &format!("安装内核失败：{}", e.chars().take(140).collect::<String>())),
            }
            refresh_now(ctx);
          });
        }
        "import" => {
          run_cmd(&ctx2, "import_fp_kernel_zip", json!({}), move |ctx, res| {
            match res {
              Ok(_) => set_setup_status(ctx, "指纹内核导入完成"),
              Err(e) => set_setup_status(ctx, &format!("导入内核失败：{}", e.chars().take(140).collect::<String>())),
            }
            refresh_now(ctx);
          });
        }
        "check" => {
          run_cmd(&ctx2, "check_fp_kernel_update", json!({}), move |ctx, res| match res {
            Ok(v) => {
              let avail = jb(&v, "updateAvailable");
              let text = if avail {
                format!(
                  "发现新内核版本：{}（当前 {}，更新包 {} · {}）",
                  jstr(&v, "releaseTag"),
                  jstr(&v, "currentLabel"),
                  jstr(&v, "assetName"),
                  format_bytes(v.get("sizeBytes").and_then(Value::as_u64).unwrap_or(0))
                )
              } else {
                format!("已是最新内核：{}（最新 {}）", jstr(&v, "currentLabel"), jstr(&v, "releaseTag"))
              };
              set_setup_status(ctx, &text);
            }
            Err(e) => set_setup_status(ctx, &format!("检查更新失败：{}", e.chars().take(140).collect::<String>())),
          });
          refresh_now(&ctx2);
        }
        "cache" => {
          run_cmd(&ctx2, "clear_fp_browser_cache", json!({}), move |ctx, res| match res {
            Ok(v) => set_setup_status(ctx, &format!("内核缓存清理完成：释放 {}（跳过占用 {} 项）", format_bytes(v.get("freedBytes").and_then(Value::as_u64).unwrap_or(0)), v.get("skipped").and_then(Value::as_u64).unwrap_or(0))),
            Err(e) => set_setup_status(ctx, &format!("清理缓存失败：{}", e.chars().take(140).collect::<String>())),
          });
          refresh_now(&ctx2);
        }
        "old_remove" => {
          run_cmd(&ctx2, "remove_old_fp_kernels", json!({}), move |ctx, res| match res {
            Ok(v) => set_setup_status(ctx, &format!("旧内核清理完成：{}", v.to_string().chars().take(140).collect::<String>())),
            Err(e) => set_setup_status(ctx, &format!("清理旧内核失败：{}", e.chars().take(140).collect::<String>())),
          });
          refresh_now(&ctx2);
        }
        other => {
          if let Some(path) = other.strip_prefix("switch:") {
            let path = path.to_string();
            run_cmd(&ctx2, "switch_fp_kernel", json!({ "path": path }), move |ctx, res| match res {
              Ok(v) => {
                let label = v.get("activeLabel").and_then(Value::as_str).unwrap_or("").to_string();
                set_setup_status(ctx, &format!("内核切换完成：{label}"));
              }
              Err(e) => set_setup_status(ctx, &format!("切换内核失败：{}", e.chars().take(140).collect::<String>())),
            });
            refresh_now(&ctx2);
          }
        }
      }
      return;
    }
    DlgAction::PoolDelete(pid) => {
      close_dlg(ctx);
      run_cmd_snapshot(ctx, "delete_proxy_pool", json!({ "pool_id": pid }));
      set_setup_status(ctx, "代理池已删除");
    }
    DlgAction::GroupRename(gid) => {
      let name = input.trim().to_string();
      close_dlg(ctx);
      if name.is_empty() {
        return;
      }
      run_cmd_snapshot(ctx, "update_group_chat", json!({ "group_id": gid, "name": name }));
    }
    DlgAction::GroupClear(gid) => {
      close_dlg(ctx);
      run_cmd_snapshot(ctx, "clear_group_messages", json!({ "group_id": gid }));
    }
    DlgAction::TopicDelete(pid, uuid, tid) => {
      close_dlg(ctx);
      run_cmd_snapshot(ctx, "delete_direct_chat_topic", json!({ "provider_id": pid, "uuid": uuid, "topic_id": tid }));
    }
    DlgAction::AccountEditField(pid, uuid, field) => {
      let val = input.trim().to_string();
      close_dlg(ctx);
      let snap = ctx.state.lock().unwrap().snapshot.clone().unwrap_or(Value::Null);
      let Some(acc) = snap_account(&snap, &pid, &uuid).cloned() else { return };
      let alias = acc.get("alias").and_then(Value::as_str).unwrap_or("").to_string();
      let proxy_url = acc.get("proxyUrl").and_then(Value::as_str).unwrap_or("").to_string();
      let timezone = acc.get("timezone").and_then(Value::as_str).unwrap_or("").to_string();
      let launch_lang = acc.get("launchLang").or_else(|| acc.get("launch_language")).and_then(Value::as_str).unwrap_or("").to_string();
      let pool_id = acc.get("proxyPoolId").and_then(Value::as_str).unwrap_or("").to_string();
      let pool_node = acc.get("proxyPoolNodeId").and_then(Value::as_str).unwrap_or("").to_string();
      let mut args = json!({
        "providerId": pid, "uuid": uuid,
        "alias": alias, "proxyUrl": proxy_url, "timezone": timezone,
        "launchLang": launch_lang, "proxyPoolId": pool_id, "proxyPoolNodeId": pool_node,
        "proxyViaRelay": false,
      });
      match field.as_str() {
        "alias" => { if val.is_empty() { return; } args["alias"] = json!(val); }
        "proxy_url" => { args["proxyUrl"] = json!(val); }
        "proxy_pool_id" => { args["proxyPoolId"] = json!(val); }
        "timezone" => { args["timezone"] = json!(if val == "跟随系统" { "" } else { val.as_str() }); }
        "launch_lang" => { args["launchLang"] = json!(val); }
        _ => {}
      }
      run_cmd_snapshot(ctx, "rename_account", args);
      toast(ctx, "已保存账号设置");
    }
    DlgAction::AddAccountProxy(pid, alias) => {
      let proxy = input.trim().to_string();
      close_dlg(ctx);
      run_cmd_snapshot(
        ctx,
        "add_account",
        json!({
          "providerId": pid, "alias": alias, "proxyUrl": proxy, "timezone": "", "rawCookies": "",
          "proxyPoolId": "", "proxyPoolNodeId": "", "proxyViaRelay": false, "launchLang": "", "browserEnv": ""
        }),
      );
      toast(ctx, "已新增账号");
    }
    DlgAction::AuthTokenInput(pid, uuid, mode) => {
      let raw = input.trim().to_string();
      close_dlg(ctx);
      if raw.is_empty() {
        return;
      }
      match mode.as_str() {
        "token" => run_cmd_snapshot(ctx, "import_cue_token_or_cookies", json!({ "uuid": uuid, "raw_input": raw })),
        "dot" => run_cmd_snapshot(ctx, "complete_dot_oauth_callback", json!({ "uuid": uuid, "input": raw })),
        _ => run_cmd_snapshot(ctx, "import_account_cookies", json!({ "provider_id": pid, "uuid": uuid, "raw_cookies": raw })),
      }
      toast(ctx, "已提交授权信息");
    }
    DlgAction::CustomProviderUrl(name) => {
      let url = input.trim().to_string();
      close_dlg(ctx);
      if !url.starts_with("https://") && !url.starts_with("http://") {
        toast(ctx, "入口地址必须是 http(s):// 开头");
        return;
      }
      let short: String = name.chars().take(6).collect();
      run_cmd_snapshot(
        ctx,
        "add_custom_provider",
        json!({ "name": name, "short_name": short, "entry_url": url, "launch_lang": "system" }),
      );
      toast(ctx, "已添加自定义平台");
    }
    DlgAction::MailDelete(id) => {
      close_dlg(ctx);
      let _ = mailbox::remove_account(&id);
      mail_set_accounts_refresh(ctx);
      refresh_now(ctx);
      toast(ctx, "邮箱已删除");
    }
    DlgAction::NewGroupName => {
      let name = input.trim().to_string();
      if name.is_empty() {
        toast(ctx, "群聊名称不能为空");
        return;
      }
      // 进入成员多选
      let items: Vec<DlgItem> = {
        let snap = {
          let st = ctx.state.lock().unwrap();
          st.snapshot.clone()
        };
        let Some(snap) = snap else { return };
        let list: Vec<DlgItem> = snap
          .get("accounts")
          .and_then(Value::as_array)
          .map(|arr| {
            arr.iter()
              .map(|a| {
                let pid = jstr(a, "providerId").to_string();
                let uuid = jstr(a, "uuid").to_string();
                DlgItem {
                  id: SharedString::from(format!("{pid}:{uuid}")),
                  label: SharedString::from(alias_of(a)),
                  sub: SharedString::from(provider_short(&snap, &pid)),
                  glyph: SharedString::default(),
                  color: avatar_color(&pid),
                  removable: false,
                  checked: false,
                  danger: jstr(a, "authState") == "logged_out",
                }
              })
              .collect()
          })
          .unwrap_or_default();
        let mut st = ctx.state.lock().unwrap();
        st.group_new_name = name.clone();
        st.group_pick_selected.clear();
        st.group_pick = list.iter().map(|it| {
          let id = it.id.to_string();
          match id.split_once(':') {
            Some((pid, uuid)) => account_key(pid, uuid),
            None => id,
          }
        }).collect();
        list
      };
      let mut st = ctx.state.lock().unwrap();
      st.dlg = DialogState {
        kind: 5,
        title: format!("选择群成员 · {name}"),
        hint: "点成员切换选中（已退出账号不能加入群聊）".into(),
        ok_text: "创建群聊".into(),
        items,
        ..Default::default()
      };
      st.dlg_action = DlgAction::NewGroupMembers;
    }
    DlgAction::CustomProviderName => {
      let name = input.trim().to_string();
      if name.is_empty() {
        toast(ctx, "请输入站点名称");
        return;
      }
      let mut st = ctx.state.lock().unwrap();
      st.dlg = DialogState {
        kind: 2,
        title: "新增自定义平台".into(),
        text: "步骤 2/2：入口地址（HTTPS，例如 https://chat.example.com/）".into(),
        input: "https://".into(),
        ok_text: "添加".into(),
        ..Default::default()
      };
      st.dlg_action = DlgAction::CustomProviderUrl(name);
      drop(st);
      refresh_now(ctx);
    }
    DlgAction::CueAvatarCustom(agent_key) => {
      let raw = input.trim().to_string();
      close_dlg(ctx);
      if raw.is_empty() {
        return;
      }
      // R1：自定义 URL / 本地图片 / data:image 也可作为头像；否则当作 emoji 字符
      let is_image = raw.starts_with("http://")
        || raw.starts_with("https://")
        || raw.starts_with("data:image")
        || Path::new(&raw).exists();
      let pref = if is_image {
        if cue_img_slot_for(&raw).is_none() {
          toast(ctx, "自定义图片头像最多 8 个，请先恢复默认一些旧头像");
          return;
        }
        format!("img:{raw}")
      } else {
        format!("glyph:{}", raw.chars().take(4).collect::<String>())
      };
      let mut st = ctx.state.lock().unwrap();
      st.prefs.cue_avatars.insert(agent_key, pref);
      st.prefs_dirty = true;
      drop(st);
      ctx.state.lock().unwrap().persist(&ctx.app_data_dir);
      refresh_now(ctx);
    }
    _ => {
      close_dlg(ctx);
    }
  }
}

fn close_dlg(ctx: &Arc<AppCtx>) {
  let mut st = ctx.state.lock().unwrap();
  st.dlg = DialogState::default();
  st.dlg_action = DlgAction::None;
  drop(st);
  refresh_now(ctx);
}

fn open_auth_menu(ctx: &Arc<AppCtx>, pid: &str, uuid: &str) {
  let short = ctx.state.lock().unwrap().snapshot.clone().map(|s| provider_short(&s, pid)).unwrap_or_default();
  let mk = |id: &str, label: &str, sub: &str, danger: bool| DlgItem {
    id: SharedString::from(id.to_string()),
    label: SharedString::from(label.to_string()),
    sub: SharedString::from(sub.to_string()),
    glyph: SharedString::default(),
    color: avatar_color(pid),
    removable: false,
    checked: false,
    danger,
  };
  let (open_label, token_label, token_sub) = match pid {
    "cue" => ("打开独立指纹浏览器登录 Cue", "粘贴 Cue Token / 回调 URL / Cookie", "示例：cue://...token=... 或 cue_session_id 或 Cookie JSON"),
    "hark" => ("打开独立指纹浏览器登录 Hark", "粘贴 Hark Cookie", "Header / JSON / Netscape 均可"),
    "dot" => ("打开浏览器授权 Dot", "粘贴回调 URL / OpenAI Token", "示例：http://localhost:1455/auth/callback?code=..."),
    "gemini" => ("打开浏览器登录 Gemini", "导入 Cookie（需含 __Secure-1PSID / __Secure-1PSIDTS）", "Header / Netscape / JSON 均可"),
    _ => ("扫码 / 浏览器登录小豆", "导入小豆 Cookie", "Header / JSON / Netscape 均可"),
  };
  let items = vec![
    mk("open", open_label, "独立 Moltskin 159 指纹大窗 + 独立代理", false),
    mk("cancel", "取消等待", "停止等待浏览器授权回调", false),
    mk("token", token_label, token_sub, false),
    mk("logout", "退出登录", "清除该账号登录态（保留账号与数据）", true),
  ];
  let mut st = ctx.state.lock().unwrap();
  st.dlg = DialogState {
    kind: 3,
    title: format!("{short} 授权登录 · {pid}"),
    hint: "登录态只保存在该账号自己的隔离环境里。".into(),
    items,
    ..Default::default()
  };
  st.dlg_action = DlgAction::AuthMenu(pid.to_string(), uuid.to_string());
  drop(st);
  refresh_now(ctx);
}

fn handle_dlg_item_action(ctx: &Arc<AppCtx>, id: &str, action: &str) {
  let (dlg_kind, dlg_action) = {
    let st = ctx.state.lock().unwrap();
    (st.dlg.kind, st.dlg_action.clone())
  };
  match &dlg_action {
    DlgAction::AccountEdit(pid, uuid) if action == "pick" => {
      let (label, cur) = {
        let st = ctx.state.lock().unwrap();
        st
          .dlg
          .items
          .iter()
          .find(|it| it.id == id)
          .map(|it| (it.label.to_string(), it.sub.to_string()))
          .unwrap_or((id.to_string(), String::new()))
      };
      let cur = if cur == "（未设置）" { String::new() } else { cur };
      let mut st = ctx.state.lock().unwrap();
      st.dlg = DialogState {
        kind: 2,
        title: format!("修改 · {label}"),
        text: "输入新的值后点保存".into(),
        input: cur,
        ok_text: "保存".into(),
        ..Default::default()
      };
      st.dlg_action = DlgAction::AccountEditField(pid.clone(), uuid.clone(), id.to_string());
      drop(st);
      refresh_now(ctx);
      return;
    }
    DlgAction::KernelList if action == "pick" => {
      open_confirm(
        ctx,
        "确认切换内核",
        &format!("将把当前使用的指纹内核切换为「{id}」。只改当前内核选择，绝不动账号资料、Cookie、代理、时区与 FP # 种子。确定继续？"),
        "确认切换",
        false,
        DlgAction::KernelConfirm(format!("switch:{id}")),
      );
      return;
    }
    DlgAction::GroupWorkflow(gid) if action == "pick" => {
      let mode = id.to_string();
      let snap = ctx.state.lock().unwrap().snapshot.clone().unwrap_or(Value::Null);
      let g = snap_group(&snap, gid).cloned().unwrap_or(Value::Null);
      let max_hops = g.get("maxRelayHops").and_then(Value::as_u64).unwrap_or(6).min(255) as u8;
      let max_revisits = g.get("maxRevisitsPerMember").and_then(Value::as_u64).unwrap_or(2).min(255) as u8;
      let cross = jb(&g, "crossMemberContext");
      let allow_return = jb(&g, "allowRelayReturn");
      let commander = g.get("commander").cloned().filter(|v| !v.is_null()).unwrap_or_else(|| {
        g.get("members")
          .and_then(Value::as_array)
          .and_then(|a| a.first())
          .cloned()
          .unwrap_or(Value::Null)
      });
      close_dlg(ctx);
      run_cmd_snapshot(
        ctx,
        "update_group_workflow",
        json!({
          "group_id": gid,
          "workflow_mode": mode,
          "max_relay_hops": max_hops,
          "commander": commander,
          "cross_member_context": cross,
          "allow_relay_return": allow_return,
          "max_revisits_per_member": max_revisits
        }),
      );
      toast(ctx, "已切换群聊工作流");
      return;
    }
    DlgAction::AuthMenu(pid, uuid) => {
      let uuid_c = uuid.clone();
      let pid_c = pid.clone();
      match action {
        "open" => {
          close_dlg(ctx);
          match pid_c.as_str() {
            "cue" => run_cmd_snapshot(ctx, "start_cue_browser_login", json!({ "uuid": uuid_c })),
            "hark" => run_cmd_snapshot(ctx, "reopen_hark_browser_login", json!({ "uuid": uuid_c })),
            "dot" => run_cmd_snapshot(ctx, "start_dot_browser_login", json!({ "uuid": uuid_c })),
            "gemini" => run_cmd_snapshot(ctx, "start_gemini_browser_login", json!({ "uuid": uuid_c })),
            _ => run_cmd_snapshot(ctx, "start_xiaodou_qr_login", json!({ "uuid": uuid_c })),
          }
        }
        "cancel" => {
          close_dlg(ctx);
          match pid_c.as_str() {
            "cue" => run_cmd_snapshot(ctx, "cancel_cue_browser_waiting", json!({ "uuid": uuid_c })),
            "hark" => run_cmd_snapshot(ctx, "cancel_hark_browser_waiting", json!({ "uuid": uuid_c })),
            "dot" => run_cmd_snapshot(ctx, "cancel_dot_browser_login", json!({ "uuid": uuid_c })),
            "gemini" => run_cmd_snapshot(ctx, "cancel_gemini_browser_login", json!({ "uuid": uuid_c })),
            _ => toast(ctx, "小豆登录无等待状态"),
          }
        }
        "token" => {
          let (mode, title, hint) = match pid_c.as_str() {
            "cue" => ("token", "粘贴 Cue Token / 回调 URL / Cookie", "示例：cue://...token=... 或 cue_session_id 或 Cookie JSON"),
            "dot" => ("dot", "粘贴回调 URL / OpenAI Token", "示例：http://localhost:1455/auth/callback?code=..."),
            _ => ("cookie", "粘贴 Cookie", "Header / JSON / Netscape 均可"),
          };
          let mut st = ctx.state.lock().unwrap();
          st.dlg = DialogState {
            kind: 2,
            title: title.into(),
            text: hint.into(),
            input: String::new(),
            ok_text: "验证并写入".into(),
            ..Default::default()
          };
          st.dlg_action = DlgAction::AuthTokenInput(pid_c, uuid_c, mode.to_string());
          drop(st);
          refresh_now(ctx);
        }
        "logout" => {
          close_dlg(ctx);
          match pid_c.as_str() {
            "cue" => run_cmd_snapshot(ctx, "logout_cue_account", json!({ "uuid": uuid_c })),
            "dot" => run_cmd_snapshot(ctx, "logout_dot_account", json!({ "uuid": uuid_c })),
            "xiaodou" => run_cmd_snapshot(ctx, "logout_xiaodou_account", json!({ "uuid": uuid_c })),
            _ => {
              run_cmd_snapshot(ctx, "import_account_cookies", json!({ "provider_id": pid_c, "uuid": uuid_c, "raw_cookies": "" }));
              toast(ctx, "请使用「粘贴 Cookie」覆盖登录态");
            }
          }
        }
        _ => {}
      }
      return;
    }
    DlgAction::CustomProviderManage if action == "del" || action == "kick" => {
      close_dlg(ctx);
      run_cmd_snapshot(ctx, "delete_custom_provider", json!({ "provider_id": id }));
      toast(ctx, "自定义平台已删除");
      return;
    }
    _ => {}
  }
  if dlg_kind == 5 && action == "toggle" {
    let key = {
      let mut parts = id.splitn(2, ':');
      let pid = parts.next().unwrap_or("");
      let uuid = parts.next().unwrap_or("");
      account_key(pid, uuid)
    };
    let mut st = ctx.state.lock().unwrap();
    let mut now_selected = false;
    if st.group_pick_selected.contains(&key) {
      st.group_pick_selected.remove(&key);
    } else {
      // 已退出（danger）账号不允许加入新群
      let is_offline = st.dlg.items.iter().find(|it| it.id == id).map(|it| it.danger).unwrap_or(false);
      if is_offline {
        drop(st);
        toast(ctx, "该账号已退出登录，不能加入群聊");
        return;
      }
      st.group_pick_selected.insert(key);
      now_selected = true;
    }
    for it in st.dlg.items.iter_mut() {
      if it.id == id {
        it.checked = now_selected;
      }
    }
    drop(st);
    refresh_now(ctx);
    return;
  }
  if dlg_kind == 3 && action == "kick" {
    if let DlgAction::GroupDetail(gid) = dlg_action {
      // id = "<pid>:<uuid>"
      let (pid, uuid) = match id.split_once(':') {
        Some(x) => x,
        None => return,
      };
      let (name, new_members) = {
        let st = ctx.state.lock().unwrap();
        let Some(snap) = st.snapshot.as_ref() else { return };
        let Some(g) = snap_group(snap, &gid) else { return };
        let members: Vec<Value> = g.get("members").and_then(Value::as_array).cloned().unwrap_or_default();
        if members.len() <= 1 {
          drop(st);
          toast(ctx, "群聊至少需要保留 1 名成员");
          return;
        }
        let retained: Vec<Value> = members
          .into_iter()
          .filter(|m| !(jstr(m, "providerId") == pid && jstr(m, "uuid") == uuid))
          .collect();
        (jstr(g, "name").to_string(), retained)
      };
      run_cmd_snapshot(ctx, "update_group_chat", json!({ "groupId": gid, "name": name, "members": new_members }));
      // 重新打开详情（等快照回来刷新即可；先原样刷新一次）
      let ctx2 = Arc::clone(ctx);
      ctx.rt.spawn(async move {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let _ = slint::invoke_from_event_loop(move || {
          open_group_detail(&ctx2, &gid);
        });
      });
    }
  }
}

// ---------------------------------------------------------------------------
// 发送消息 / 附件
// ---------------------------------------------------------------------------
fn add_pending_attachments(ctx: &Arc<AppCtx>, slot: usize, mut new_atts: Vec<PendingAtt>) {
  let mut st = ctx.state.lock().unwrap();
  for a in new_atts.drain(..) {
    if st.attachments[slot].len() >= 6 {
      toast_on_ui(ctx, "最多添加 6 个附件");
      break;
    }
    if st.attachments[slot].iter().any(|x| x.name == a.name && x.size == a.size) {
      continue; // 去重
    }
    st.att_seq += 1;
    let mut a = a;
    a.id = format!("att-{}", st.att_seq);
    st.attachments[slot].push(a);
  }
}

fn mime_from_name(name: &str) -> &'static str {
  let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
  match ext.as_str() {
    "png" => "image/png",
    "jpg" | "jpeg" => "image/jpeg",
    "gif" => "image/gif",
    "webp" => "image/webp",
    "bmp" => "image/bmp",
    "pdf" => "application/pdf",
    "doc" => "application/msword",
    "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    "xls" => "application/vnd.ms-excel",
    "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    "ppt" => "application/vnd.ms-powerpoint",
    "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    "zip" => "application/zip",
    "txt" => "text/plain",
    "md" => "text/markdown",
    "json" => "application/json",
    "csv" => "text/csv",
    "mp4" => "video/mp4",
    "mp3" => "audio/mpeg",
    _ => "application/octet-stream",
  }
}

fn kind_from_mime(mime: &str) -> &'static str {
  if mime.starts_with("image/") {
    "image"
  } else if mime.starts_with("video/") {
    "video"
  } else if mime.starts_with("audio/") {
    "audio"
  } else {
    "file"
  }
}

/// 读取本地文件为待发附件（≤50MB；任意类型一律二进制上传，不做文本嗅探，杜绝 .docx/.xlsx/.pptx/.pdf 乱码）。
fn read_files_as_attachments(paths: Vec<PathBuf>) -> (Vec<PendingAtt>, Vec<String>) {
  use base64::Engine as _;
  let mut out: Vec<PendingAtt> = Vec::new();
  let mut skipped: Vec<String> = Vec::new();
  for path in paths.into_iter().take(8) {
    let name = path
      .file_name()
      .map(|n| n.to_string_lossy().to_string())
      .filter(|s| !s.is_empty())
      .unwrap_or_else(|| "附件".to_string());
    let Ok(meta) = std::fs::metadata(&path) else { continue };
    if !meta.is_file() {
      continue;
    }
    let size = meta.len();
    if size > 50 * 1024 * 1024 {
      // R7：拖拽 / 粘贴超过 50MB 弹 toast 提示
      skipped.push(format!("「{name}」超过 50MB 已跳过（{:.1}MB）", size as f64 / 1048576.0));
      continue;
    }
    let Ok(bytes) = std::fs::read(&path) else { continue };
    let mime = mime_from_name(&name).to_string();
    let data_base64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    out.push(PendingAtt {
      id: String::new(),
      name,
      mime: mime.clone(),
      size,
      data_base64,
      kind: kind_from_mime(&mime).to_string(),
    });
  }
  (out, skipped)
}

fn send_message(ctx: &Arc<AppCtx>, slot: usize, text: &str) {
  let (key, quote, atts, draft_cleared) = {
    let mut st = ctx.state.lock().unwrap();
    let Some(key) = st.slots[slot].clone() else { return };
    let text_trim = text.trim();
    let atts: Vec<PendingAtt> = st.attachments[slot].drain(..).collect();
    if text_trim.is_empty() && atts.is_empty() {
      return;
    }
    let quote = st.quotes[slot].take();
    st.drafts.remove(&key);
    (key, quote, atts, true)
  };
  if !draft_cleared {
    return;
  }
  let content = match &quote {
    Some(q) => build_quoted_content(&q.sender, &q.text, text),
    None => text.to_string(),
  };
  let attachments_json: Vec<Value> = atts
    .iter()
    .map(|a| {
      json!({
        "name": a.name,
        "mimeType": a.mime,
        "dataBase64": a.data_base64,
        "size": a.size,
      })
    })
    .collect();
  let (kind, a, b) = split_slot_key(&key);
  if a == "pickle" {
    return;
  }
  match kind {
    'a' => {
      let mut args = json!({
        "providerId": a,
        "uuid": b,
        "content": content,
      });
      if !attachments_json.is_empty() {
        args["attachments"] = Value::Array(attachments_json);
      }
      refresh_now(ctx);
      run_cmd_snapshot(ctx, "send_direct_message", args);
    }
    'g' => {
      let mut args = json!({
        "groupId": a,
        "content": content,
      });
      if !attachments_json.is_empty() {
        args["attachments"] = Value::Array(attachments_json);
      }
      if let Some(q) = &quote {
        args["replyToId"] = Value::String(q.id.clone());
      }
      refresh_now(ctx);
      run_cmd_snapshot(ctx, "send_group_message", args);
    }
    _ => {}
  }
}

// ---------------------------------------------------------------------------
// 事件（由 main.rs 的订阅循环调用）
// ---------------------------------------------------------------------------
pub fn on_stream_text(ctx: &Arc<AppCtx>, payload: &Value) {
  // payload = (owner_key, msg_id, content)
  let arr = match payload.as_array() {
    Some(a) if a.len() >= 3 => a,
    _ => return,
  };
  let msg_id = arr[1].as_str().unwrap_or("").to_string();
  let content = arr[2].as_str().unwrap_or("").to_string();
  if msg_id.is_empty() {
    return;
  }
  {
    let mut st = ctx.state.lock().unwrap();
    st.stream.insert(msg_id, content);
  }
  // refresh_now 对同一槽位且 id 序列一致的消息模型走增量 set_row_data，
  // 只重绘正文变化的这一条气泡（其余气泡复用 StyledText 缓存，不重建）。
  refresh_now(ctx);
}

pub fn on_snapshot_event(ctx: &Arc<AppCtx>, payload: Value) {
  let snap = if payload.get("accounts").is_some() {
    payload
  } else if let Some(inner) = payload.get("snapshot").cloned() {
    inner
  } else {
    payload
  };
  apply_snapshot(ctx, snap);
  refresh_now(ctx);
}

pub fn refresh_fp_state_for(ctx: &Arc<AppCtx>, uuid: &str) {
  refresh_fp_state(ctx, uuid);
}

pub fn refresh_latencies(ctx: &Arc<AppCtx>) {
  run_cmd(ctx, "get_account_proxy_latencies", json!({ "force": false }), move |ctx, res| {
    if let Ok(v) = res {
      if let Some(arr) = v.as_array() {
        let mut st = ctx.state.lock().unwrap();
        for it in arr {
          let pid = jstr(it, "providerId");
          let uuid = jstr(it, "uuid");
          st.latencies.insert(format!("{pid}:{uuid}"), it.clone());
        }
      }
    }
    refresh_now(ctx);
  });
}

pub fn handle_notification_open(ctx: &Arc<AppCtx>, payload: &Value) {
  let kind = jstr(payload, "kind");
  let key = if kind == "group" {
    let gid = jstr(payload, "groupId");
    if gid.is_empty() { String::new() } else { group_key(gid) }
  } else {
    let pid = jstr(payload, "providerId");
    let uuid = jstr(payload, "accountUuid");
    if pid.is_empty() || uuid.is_empty() { String::new() } else { account_key(pid, uuid) }
  };
  if key.is_empty() {
    return;
  }
  let slot = ctx.state.lock().unwrap().active_slot.min(3);
  open_key_in_slot(ctx, slot, &key);
}

pub fn handle_download_event(ctx: &Arc<AppCtx>, payload: &Value) {
  let filename = jstr(payload, "filename").to_string();
  let status = jstr(payload, "status").to_string();
  let err = payload.get("error").and_then(Value::as_str).unwrap_or("");
  let msg = match status.as_str() {
    "completed" => format!("下载完成：{filename}"),
    "failed" => format!("下载失败：{filename} {err}"),
    _ => format!("开始下载：{filename}"),
  };
  toast(ctx, &msg);
}

pub fn on_fp_running(ctx: &Arc<AppCtx>, payload: &Value) {
  let mut newly_running: Vec<String> = Vec::new();
  if let Some(arr) = payload.get("uuids").and_then(Value::as_array) {
    let set: HashSet<String> = arr.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect();
    let mut st = ctx.state.lock().unwrap();
    for u in &set {
      if !st.fp_running.contains(u) {
        newly_running.push(u.clone());
      }
    }
    st.fp_running = set;
    let running = st.fp_running.clone();
    for (u, v) in st.fp_states.iter_mut() {
      if let Some(obj) = v.as_object_mut() {
        obj.insert("running".to_string(), Value::Bool(running.contains(u)));
      }
    }
  }
  for u in newly_running {
    refresh_fp_state(ctx, &u);
  }
  refresh_now(ctx);
}

pub fn tick_ui(ctx: &Arc<AppCtx>) {
  // 250ms 节拍：清理过期 toast、持久化 dirty 偏好
  let mut changed = false;
  {
    let mut st = ctx.state.lock().unwrap();
    if let Some((_, at)) = &st.toast {
      if at.elapsed() >= Duration::from_millis(1900) {
        st.toast = None;
        changed = true;
      }
    }
    if st.prefs_dirty {
      st.persist(&ctx.app_data_dir);
    }
  }
  if changed {
    refresh_now(ctx);
  }
  // 第 3 回合：邮箱后台轻量轮询（按设定的间隔）
  mail_poll_tick(ctx);
}

// ============================================================================
// 第 3 回合：同步页 / 设置页 / 邮箱 / R1 R7 R8 R10 补齐
// ============================================================================
fn srow(kind: i32, id: &str, label: &str, sub: &str, value: &str, on: bool, disabled: bool) -> SetupRow {
  SetupRow {
    kind,
    id: SharedString::from(id.to_string()),
    label: SharedString::from(label.to_string()),
    sub: SharedString::from(sub.to_string()),
    value: SharedString::from(value.to_string()),
    on,
    disabled,
  }
}

fn format_kernel_status(v: &Value) -> String {
  let installed = jb(v, "installed");
  if !installed {
    return "未安装指纹内核（当前系统不支持内核级指纹浏览器时请检查是否在 Windows 桌面端）".to_string();
  }
  let label = if jstr(v, "version").is_empty() {
    jstr(v, "path").to_string()
  } else {
    format!("{} ({})", jstr(v, "version"), jstr(v, "assetTag"))
  };
  let mut s = format!("已安装：{label}");
  if jb(v, "needsUpgrade") {
    s.push_str(" · 需要升级");
  }
  if !jstr(v, "path").is_empty() {
    s.push_str(&format!(" · {}", jstr(v, "path")));
  }
  s
}

fn cloud_cfg(snap: &Value, st: &AppState) -> Value {
  let wd = snap.pointer("/settings/webdav").cloned().unwrap_or(Value::Null);
  let gs = |k: &str| wd.get(k).cloned().unwrap_or(Value::Null);
  let client_id = st
    .setup_inputs
    .get("gd_client_id")
    .cloned()
    .filter(|s| !s.trim().is_empty())
    .unwrap_or_else(|| gs("gdriveClientId").as_str().unwrap_or("").to_string());
  let client_secret = st
    .setup_inputs
    .get("gd_client_secret")
    .cloned()
    .filter(|s| !s.trim().is_empty())
    .unwrap_or_else(|| gs("gdriveClientSecret").as_str().unwrap_or("").to_string());
  json!({
    "provider": "google_drive",
    "url": gs("url"),
    "username": gs("username"),
    "password": gs("password"),
    "filename": if gs("filename").is_null() { Value::Null } else { gs("filename") },
    "authHeaderName": gs("authHeaderName"),
    "authToken": gs("authToken"),
    "gistId": gs("gistId"),
    "slotId": gs("slotId"),
    "syncRealtimeEnabled": true,
    "gdriveClientId": client_id,
    "gdriveClientSecret": client_secret,
    "gdriveRefreshToken": gs("gdriveRefreshToken"),
  })
}

fn cloud_pass(st: &AppState, snap: &Value, key: &str) -> String {
  if let Some(v) = st.setup_inputs.get(key) {
    if !v.trim().is_empty() {
      return v.clone();
    }
  }
  snap
    .pointer("/settings/webdav/syncPassphrase")
    .and_then(Value::as_str)
    .unwrap_or("")
    .to_string()
}

fn sync_rows(st: &AppState, snap: &Value) -> Vec<SetupRow> {
  let mut r: Vec<SetupRow> = Vec::new();
  let cf = snap.get("cfSyncStatus").cloned().unwrap_or(Value::Null);
  let enabled = jb(&cf, "enabled");
  let connected = jb(&cf, "connected");
  let wd = snap.pointer("/settings/webdav").cloned().unwrap_or(Value::Null);
  let gd_authorized = !wd.get("gdriveRefreshToken").and_then(Value::as_str).unwrap_or("").is_empty();

  r.push(srow(0, "", "Cloudflare Worker 实时同步", "", "", false, false));
  let cf_state = format!(
    "{} · {} · 房间 {} · 上次同步 {}",
    if enabled { "已开启" } else { "未开启" },
    if connected { "已连接（实时推送中）" } else if enabled { "等待连接" } else { "未连接" },
    if jstr(&cf, "roomId").is_empty() { "—" } else { jstr(&cf, "roomId") },
    {
      let ts = cf.get("lastSyncAtMs").and_then(Value::as_u64).unwrap_or(0);
      if ts > 0 { format_conv_time(ts) } else { "—".to_string() }
    }
  );
  r.push(srow(3, "cf_state", "当前状态", "", &cf_state, false, false));
  let err = jstr(&cf, "lastError");
  if !err.is_empty() {
    r.push(srow(1, "", "", &format!("最近错误：{err}"), "", false, false));
  }
  r.push(srow(1, "", "", "填 Worker 地址 + 房间加密口令：内容 AES-256-GCM 加密后按 2MB 分段实时互通，Windows 与手机填同一个口令即可。", "", false, false));
  r.push(srow(5, "cf_url", "Worker 地址", "", st.setup_inputs.get("cf_url").map(|s| s.as_str()).unwrap_or(""), false, false));
  r.push(srow(5, "cf_pass", "房间加密口令", "", st.setup_inputs.get("cf_pass").map(|s| s.as_str()).unwrap_or(""), false, false));
  r.push(srow(7, "cf_start", "开启实时同步 / 保存并重连", "", "", false, false));
  r.push(srow(4, "cf_stop", "停止实时同步", "", "", false, !enabled));
  r.push(srow(7, "cf_now", "立即同步", "", "", false, false));
  r.push(srow(4, "cf_meta", "刷新云端占用", "", "", false, false));
  r.push(srow(4, "cf_est", "预估各类体积", "", "", false, false));
  r.push(srow(6, "cf_clear", "清空云端房间数据（只清云端密文，本机不受影响）", "", "", false, false));

  r.push(srow(0, "", "谷歌云盘同步（Google Drive）", "", "", false, false));
  let gd_status = format!(
    "{} · 上次同步 {}",
    if gd_authorized { "已授权（有 refresh_token）" } else { "未授权：填 OAuth Client ID / Secret 后点「浏览器授权登录 Google Drive」" },
    {
      let ts = wd.get("lastSyncAtMs").and_then(Value::as_u64).unwrap_or(0);
      if ts > 0 { format_conv_time(ts) } else { "—".to_string() }
    }
  );
  r.push(srow(3, "gd_state", "授权状态", "", &gd_status, false, false));
  r.push(srow(5, "gd_client_id", "OAuth Client ID", "", st.setup_inputs.get("gd_client_id").map(|s| s.as_str()).unwrap_or_else(|| wd.get("gdriveClientId").and_then(Value::as_str).unwrap_or("")), false, false));
  r.push(srow(5, "gd_client_secret", "OAuth Client Secret", "", st.setup_inputs.get("gd_client_secret").map(|s| s.as_str()).unwrap_or_else(|| wd.get("gdriveClientSecret").and_then(Value::as_str).unwrap_or("")), false, false));
  r.push(srow(5, "gd_pass", "同步加密口令（至少 10 个字符）", "", "", false, false));
  r.push(srow(7, "gd_oauth", "浏览器授权登录 Google Drive", "", "", false, false));
  r.push(srow(4, "gd_save", "保存云盘同步配置", "", "", false, false));
  r.push(srow(7, "gd_push", "上传到谷歌云盘", "", "", false, false));
  r.push(srow(7, "gd_pull", "从谷歌云盘拉取并合并", "", "", false, false));
  r.push(srow(4, "gd_test", "测试连接", "", "", false, false));
  let wd_status = wd.get("lastSyncStatus").and_then(Value::as_str).unwrap_or("");
  if !wd_status.is_empty() {
    r.push(srow(1, "", "", &format!("云盘最近状态：{wd_status}"), "", false, false));
  }

  r.push(srow(0, "", "云同步配置码（电脑端 → 手机一键带入谷歌云盘授权）", "", "", false, false));
  r.push(srow(5, "cfg_uri", "同步配置码（helm-sync-config://…）", "", st.setup_inputs.get("cfg_uri").map(|s| s.as_str()).unwrap_or(""), false, false));
  r.push(srow(4, "cfg_qr", "生成同步配置码（写入上方输入框）", "", "", false, false));
  r.push(srow(4, "cfg_import", "导入配置码并立即拉取", "", "", false, false));

  r.push(srow(0, "", "加密备份文件（.maam 导入 / 导出）", "", "", false, false));
  r.push(srow(5, "bk_pass", "备份口令（至少 10 个字符）", "", "", false, false));
  r.push(srow(7, "bk_export", "导出加密备份（.maam）", "", "", false, false));
  r.push(srow(4, "bk_import", "导入 .maam 文件并合并", "", "", false, false));

  r.push(srow(0, "", "导出聊天记录（Markdown）", "", "", false, false));
  r.push(srow(5, "md_name", "文件名（留空自动生成）", "", "", false, false));
  r.push(srow(4, "md_export", "导出当前会话为 Markdown", "", "", false, false));

  r.push(srow(0, "", "允许补回本机已删内容（R10 / R11）", "", "", false, false));
  r.push(srow(1, "", "", "本机主动删除的账号与消息只记录在本机（不会发给另一台设备，也不改云端数据）。清空这份记录后，下次同步会把它们从另一台设备补回来。", "", false, false));
  r.push(srow(6, "allow_restore", "允许补回本机已删内容", "", "", false, false));
  r
}

fn settings_rows(st: &AppState, snap: &Value) -> Vec<SetupRow> {
  let mut r: Vec<SetupRow> = Vec::new();
  let s = snap.get("settings").cloned().unwrap_or(Value::Null);
  let flag = |key: &str, id: &str, def: bool| -> bool {
    if let Some(v) = st.setup_toggles.get(id) {
      return *v;
    }
    s.get(key).and_then(Value::as_bool).unwrap_or(def)
  };
  let sval = |key: &str, def: &str| -> String { s.get(key).and_then(|v| if v.is_string() { v.as_str().map(|x| x.to_string()) } else { None }).unwrap_or_else(|| def.to_string()) };
  let zoom_now = st
    .setup_inputs
    .get("set_zoom")
    .cloned()
    .unwrap_or_else(|| s.get("uiZoomPercent").and_then(Value::as_u64).unwrap_or(100).to_string());

  r.push(srow(0, "", "常规设置", "", "", false, false));
  r.push(srow(2, "set_min_tray", "关闭主窗口时最小化到系统托盘", "", "", flag("minimizeToTray", "set_min_tray", true), false));
  r.push(srow(2, "set_prevent_sleep", "防止电脑休眠（运行期间保持系统唤醒）", "", "", flag("preventSleep", "set_prevent_sleep", false), false));
  r.push(srow(2, "set_local_notify", "本地消息提醒（回复到达本地提示 / 通知）", "", "", flag("localReplyNotifyEnabled", "set_local_notify", true), false));
  r.push(srow(2, "set_reply_notify", "消息提醒：本地通知", "", "", flag("replyNotificationEnabled", "set_reply_notify", true), false));
  r.push(srow(2, "set_notify_bg", "仅后台时弹通知（隐藏通知内容）", "", "", flag("notifyOnlyWhenBackground", "set_notify_bg", false), false));
  r.push(srow(2, "set_proto_transport", "启用内置协议传输（纯协议收发，不依赖网页）", "", "", flag("enableProtocolTransport", "set_proto_transport", true), false));
  r.push(srow(5, "set_shortcut", "全局呼出 / 隐藏快捷键", "", st.setup_inputs.get("set_shortcut").cloned().unwrap_or_else(|| sval("globalShortcut", "")).as_str(), false, false));
  let shortcut_note = if jb(snap, "globalShortcutActive") {
    format!("快捷键已注册生效 · 语言 {} · 主题 {}", sval("language", "zh-CN"), st.prefs.theme.clone().unwrap_or_else(|| "light".into()))
  } else {
    format!("快捷键未注册：{}", snap.get("globalShortcutError").and_then(Value::as_str).unwrap_or("（保存后生效）"))
  };
  r.push(srow(3, "set_status", "当前状态", "", &shortcut_note, false, false));
  r.push(srow(3, "set_zoom_now", "界面缩放", "80% / 90% / 100% / 110% / 125%", &format!("{zoom_now}%"), false, false));
  r.push(srow(4, "set_zoom_80", "界面缩放 80%", "", "80", false, false));
  r.push(srow(4, "set_zoom_90", "界面缩放 90%", "", "90", false, false));
  r.push(srow(4, "set_zoom_100", "界面缩放 100%", "", "100", false, false));
  r.push(srow(4, "set_zoom_110", "界面缩放 110%", "", "110", false, false));
  r.push(srow(4, "set_zoom_125", "界面缩放 125%", "", "125", false, false));
  r.push(srow(5, "set_download_dir", "文件下载位置（留空 = 系统默认下载目录）", "", st.setup_inputs.get("set_download_dir").cloned().unwrap_or_else(|| sval("downloadDirectory", "")).as_str(), false, false));
  r.push(srow(4, "set_pick_dir", "选择下载文件夹…", "", "", false, false));
  r.push(srow(4, "set_reset_dir", "恢复默认下载目录", "", "", false, false));
  r.push(srow(7, "set_save", "保存设置（写入并生效）", "", "", false, false));

  r.push(srow(0, "", "外观", "", "", false, false));
  r.push(srow(4, "set_theme_light", "浅色主题", "", "", false, false));
  r.push(srow(4, "set_theme_dark", "深色主题", "", "", false, false));

  r.push(srow(0, "", "电脑指纹内核管理（v115 / v118 / v120 等）", "", "", false, false));
  let kinfo = if st.kernel_info.is_empty() { "点下方「检查当前内核状态」读取".to_string() } else { st.kernel_info.clone() };
  r.push(srow(3, "kn_info", "当前内核", "", &kinfo, false, false));
  r.push(srow(4, "kn_status", "检查当前内核状态", "", "", false, false));
  r.push(srow(7, "kn_list", "切换 / 替换内核（扫描已安装内核）", "", "", false, false));
  r.push(srow(4, "kn_install", "自动下载指纹内核", "", "", false, false));
  r.push(srow(4, "kn_import", "手动导入内核 zip", "", "", false, false));
  r.push(srow(4, "kn_check", "检查内核更新", "", "", false, false));
  r.push(srow(4, "kn_cache", "一键清内核缓存", "", "", false, false));
  r.push(srow(4, "kn_old_scan", "扫描旧内核残留（归类折叠）", "", "", false, false));
  r.push(srow(6, "kn_old_remove", "一键清理旧内核", "", "", false, false));
  r.push(srow(1, "", "", "所有内核操作都保留全部指纹、Cookie、登录态与配置；切换内核只改当前内核选择。", "", false, false));

  r.push(srow(0, "", "全局代理池管理", "", "", false, false));
  let pools = snap.get("proxyPools").and_then(Value::as_array).cloned().unwrap_or_default();
  r.push(srow(1, "", "", &format!("共 {} 个代理池 · 自动健康检查与轮询隔离", pools.len()), "", false, false));
  for p in &pools {
    let pid = jstr(p, "id");
    let name = jstr(p, "name");
    let nodes = p
      .get("subscriptionNodes")
      .and_then(Value::as_array)
      .map(|a| a.len())
      .unwrap_or(0)
      + p.get("proxies").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0);
    let tz = p.get("timezone").and_then(Value::as_str).unwrap_or("");
    r.push(srow(3, &format!("pool:{pid}"), name, if tz.is_empty() { "时区跟随系统" } else { tz }, &format!("{nodes} 节点"), false, false));
    r.push(srow(4, &format!("pool_test:{pid}"), &format!("测试代理池「{name}」"), "", "", false, false));
    r.push(srow(6, &format!("pool_del:{pid}"), &format!("删除代理池「{name}」"), "", "", false, false));
  }
  r.push(srow(5, "pool_name", "新建代理池名称", "", st.setup_inputs.get("pool_name").map(|s| s.as_str()).unwrap_or(""), false, false));
  r.push(srow(5, "pool_sub", "订阅链接（可留空，稍后导入节点）", "", st.setup_inputs.get("pool_sub").map(|s| s.as_str()).unwrap_or(""), false, false));
  r.push(srow(7, "pool_save", "保存新建代理池", "", "", false, false));

  r.push(srow(0, "", "关于 Alan Slint V1", "", "", false, false));
  r.push(srow(3, "about_ver", "版本", "", "Alan Slint V1 · 原生桌面版（第 3 回合收官）", false, false));
  r.push(srow(3, "about_ui", "界面引擎", "", "Slint 1.19.1（Royalty-free 授权）· 零 WebView2 / 零 Tauri 运行时", false, false));
  r.push(srow(3, "about_data", "数据目录", "", "%APPDATA%\\com.commandroom.app（与旧版共用）", false, false));
  r.push(srow(4, "about_slint", "查看 Slint Royalty-free 授权信息", "", "", false, false));
  r
}

struct R3Models {
  sync_rows: Vec<SetupRow>,
  settings_rows: Vec<SetupRow>,
  setup_status: String,
  mail_accounts: Vec<MailAccItem>,
  mail_items: Vec<MailItem>,
  mail_unread: i32,
  mail_search: String,
  mail_status: String,
  mail_polling: bool,
  mail_notify: bool,
  mail_busy: bool,
  mail_selected_open: bool,
  mail_body: (String, String, String, String, String),
  mail_form: (bool, String, String, String, String, String, String, String, String, String, bool),
  mail_compose: (bool, String, String, String, String, bool),
}

fn mail_filtered(st: &AppState) -> Vec<usize> {
  let q = st.mail_search.trim().to_lowercase();
  st
    .mail_summaries
    .iter()
    .enumerate()
    .filter(|(_, m)| {
      if q.is_empty() {
        return true;
      }
      m.from.to_lowercase().contains(&q)
        || m.from_addr.to_lowercase().contains(&q)
        || m.subject.to_lowercase().contains(&q)
        || m.body.to_lowercase().contains(&q)
        || m.code.contains(&q)
    })
    .map(|(i, _)| i)
    .collect()
}

fn build_round3_models(st: &AppState) -> R3Models {
  let snap = st.snapshot.clone().unwrap_or(Value::Null);
  let sync_rows_v = if snap.is_null() { Vec::new() } else { sync_rows(st, &snap) };
  let settings_rows_v = if snap.is_null() { Vec::new() } else { settings_rows(st, &snap) };
  let mut mail_accounts_v: Vec<MailAccItem> = Vec::new();
  let mut mail_unread = 0i32;
  for a in &st.mail_accounts {
    let unread = if a.id == st.mail_active && !st.mail_summaries.is_empty() {
      st.mail_summaries.iter().filter(|m| m.unread).count() as i32
    } else {
      a.unread
    };
    mail_unread += unread;
    let label = if a.alias.is_empty() { a.email.clone() } else { a.alias.clone() };
    mail_accounts_v.push(MailAccItem {
      idx: mail_accounts_v.len() as i32,
      id: SharedString::from(a.id.clone()),
      label: SharedString::from(label),
      email: SharedString::from(a.email.clone()),
      provider: SharedString::from(a.provider.clone()),
      unread,
      active: a.id == st.mail_active,
      status: SharedString::from(if !a.last_error.is_empty() {
        format!("错误：{}", a.last_error.chars().take(40).collect::<String>())
      } else if a.connected {
        format!("已连接 · {}", if a.auth_kind == "password" { "应用专用密码" } else { "OAuth2 令牌" })
      } else {
        "未连接".to_string()
      }),
      connected: a.connected && a.last_error.is_empty(),
    });
  }
  let view = mail_filtered(st);
  let mut mail_items_v: Vec<MailItem> = Vec::new();
  for (vi, si) in view.iter().enumerate() {
    let m = &st.mail_summaries[*si];
    let preview: String = m.body.replace('\n', " ").chars().take(70).collect();
    mail_items_v.push(MailItem {
      idx: vi as i32,
      from: SharedString::from(if m.from.is_empty() { m.from_addr.clone() } else { m.from.clone() }),
      subject: SharedString::from(if m.subject.is_empty() { "（无主题）".to_string() } else { m.subject.clone() }),
      time: SharedString::from(if m.date_ms > 0 { format_conv_time(m.date_ms) } else { String::new() }),
      preview: SharedString::from(preview),
      code: SharedString::from(m.code.clone()),
      unread: m.unread,
    });
  }
  let sel = st.mail_summaries.iter().find(|m| m.uid == st.mail_selected && st.mail_selected > 0);
  let mail_body = match sel {
    Some(m) => (
      m.subject.clone(),
      format!("{} <{}>", m.from, m.from_addr),
      format!("UID {} · {}", m.uid, if m.date_ms > 0 { format_conv_time(m.date_ms) } else { m.date_text.clone() }),
      if m.body.trim().is_empty() { "（无纯文本正文）".to_string() } else { m.body.clone() },
      m.code.clone(),
    ),
    None => (String::new(), String::new(), String::new(), String::new(), String::new()),
  };
  R3Models {
    sync_rows: sync_rows_v,
    settings_rows: settings_rows_v,
    setup_status: st.setup_status.clone(),
    mail_accounts: mail_accounts_v,
    mail_items: mail_items_v,
    mail_unread,
    mail_search: st.mail_search.clone(),
    mail_status: st.mail_status.clone(),
    mail_polling: st.mail_polling,
    mail_notify: st.mail_notify,
    mail_busy: st.mail_busy,
    mail_selected_open: sel.is_some(),
    mail_body,
    mail_form: (
      st.mail_form_open,
      st.mail_form_mode.clone(),
      st.mail_form_provider.clone(),
      st.mail_form_email.clone(),
      st.mail_form_alias.clone(),
      st.mail_form_proxy.clone(),
      st.mail_form_client_id.clone(),
      st.mail_form_client_secret.clone(),
      st.mail_form_secret.clone(),
      st.mail_form_status.clone(),
      st.mail_form_busy,
    ),
    mail_compose: (
      st.mail_compose_open,
      st.mail_compose_to.clone(),
      st.mail_compose_subject.clone(),
      st.mail_compose_body.clone(),
      st.mail_compose_status.clone(),
      st.mail_compose_busy,
    ),
  }
}

fn apply_round3(ui: &MainWindow, r3: R3Models) {
  ui.set_sync_rows(ModelRc::new(VecModel::from(r3.sync_rows)));
  ui.set_settings_rows(ModelRc::new(VecModel::from(r3.settings_rows)));
  ui.set_setup_status(SharedString::from(r3.setup_status));
  ui.set_mail_accounts(ModelRc::new(VecModel::from(r3.mail_accounts)));
  ui.set_mail_mails(ModelRc::new(VecModel::from(r3.mail_items)));
  ui.set_mail_unread(r3.mail_unread);
  ui.set_mail_search(SharedString::from(r3.mail_search));
  ui.set_mail_status(SharedString::from(r3.mail_status));
  ui.set_mail_polling(r3.mail_polling);
  ui.set_mail_notify(r3.mail_notify);
  ui.set_mail_busy(r3.mail_busy);
  ui.set_mail_selected_open(r3.mail_selected_open);
  ui.set_mail_body_subject(SharedString::from(r3.mail_body.0));
  ui.set_mail_body_from(SharedString::from(r3.mail_body.1));
  ui.set_mail_body_meta(SharedString::from(r3.mail_body.2));
  ui.set_mail_body_text(SharedString::from(r3.mail_body.3));
  ui.set_mail_body_code(SharedString::from(r3.mail_body.4));
  let (fo, fm, fp, fe, fa, fpx, fci, fcs, fs2, fst, fb) = r3.mail_form;
  ui.set_mail_form_open(fo);
  ui.set_mail_form_mode(SharedString::from(fm));
  ui.set_mail_form_provider(SharedString::from(fp));
  ui.set_mail_form_email(SharedString::from(fe));
  ui.set_mail_form_alias(SharedString::from(fa));
  ui.set_mail_form_proxy(SharedString::from(fpx));
  ui.set_mail_form_client_id(SharedString::from(fci));
  ui.set_mail_form_client_secret(SharedString::from(fcs));
  ui.set_mail_form_secret(SharedString::from(fs2));
  ui.set_mail_form_status(SharedString::from(fst));
  ui.set_mail_form_busy(fb);
  let (co, ct, cs, cb, cst, cbu) = r3.mail_compose;
  ui.set_mail_compose_open(co);
  ui.set_mail_compose_to(SharedString::from(ct));
  ui.set_mail_compose_subject(SharedString::from(cs));
  ui.set_mail_compose_body(SharedString::from(cb));
  ui.set_mail_compose_status(SharedString::from(cst));
  ui.set_mail_compose_busy(cbu);
  sync_cue_avatar_images(ui);
}

// ---------------------------------------------------------------------------
// R1：Cue 自定义头像图片（本地图片 / URL / data:image）加载进 App 全局 8 个槽位
// ---------------------------------------------------------------------------
fn cue_img_slots() -> &'static Mutex<Vec<String>> {
  static SLOTS: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
  SLOTS.get_or_init(|| Mutex::new(Vec::new()))
}

thread_local! {
  static CUE_IMG_CACHE: RefCell<HashMap<String, slint::Image>> = RefCell::new(HashMap::new());
}

fn cue_img_pending() -> &'static Mutex<HashSet<String>> {
  static P: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
  P.get_or_init(|| Mutex::new(HashSet::new()))
}

/// 给 Cue 头像 pref 字符串分配一个图片槽位（0..8），返回 None 表示槽位已满。
fn cue_img_slot_for(spec: &str) -> Option<usize> {
  let mut slots = cue_img_slots().lock().unwrap();
  if let Some(i) = slots.iter().position(|s| s == spec) {
    return Some(i);
  }
  if slots.len() >= 8 {
    return None;
  }
  slots.push(spec.to_string());
  Some(slots.len() - 1)
}

fn sync_cue_avatar_images(ui: &MainWindow) {
  let slots: Vec<String> = cue_img_slots().lock().unwrap().clone();
  let app = ui.global::<App>();
  CUE_IMG_CACHE.with(|cache_cell| {
    let mut cache = cache_cell.borrow_mut();
    for (i, spec) in slots.iter().enumerate() {
      if !cache.contains_key(spec) {
        if let Some(img) = load_cue_avatar_image(spec) {
          cache.insert(spec.clone(), img);
        }
      }
      if let Some(img) = cache.get(spec).cloned() {
        match i {
          0 => app.set_cue_img_0(img),
          1 => app.set_cue_img_1(img),
          2 => app.set_cue_img_2(img),
          3 => app.set_cue_img_3(img),
          4 => app.set_cue_img_4(img),
          5 => app.set_cue_img_5(img),
          6 => app.set_cue_img_6(img),
          _ => app.set_cue_img_7(img),
        }
      }
    }
  });
}

fn cue_avatar_cache_dir() -> PathBuf {
  let base = alan_core::mailbox::base_dir();
  let dir = base.parent().map(|p| p.join("cue-avatar-cache")).unwrap_or_else(|| base.join("cue-avatar-cache"));
  let _ = std::fs::create_dir_all(&dir);
  dir
}

fn hash_str(s: &str) -> String {
  use std::hash::{Hash, Hasher};
  let mut h = std::collections::hash_map::DefaultHasher::new();
  s.hash(&mut h);
  format!("{:016x}", h.finish())
}

/// 尝试从 pref 规格加载图片（同步）：本地文件 / data:image / 已缓存的 URL 下载。
fn load_cue_avatar_image(spec: &str) -> Option<slint::Image> {
  let spec = spec.trim();
  if let Some(rest) = spec.strip_prefix("data:") {
    // data:image/png;base64,xxxx
    let b64 = rest.split_once("base64,").map(|(_, b)| b).unwrap_or("");
    if b64.is_empty() {
      return None;
    }
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::STANDARD.decode(b64.trim()).ok()?;
    let path = cue_avatar_cache_dir().join(format!("data-{}.img", hash_str(spec)));
    if !path.exists() {
      std::fs::write(&path, &bytes).ok()?;
    }
    return slint::Image::load_from_path(&path).ok();
  }
  if spec.starts_with("http://") || spec.starts_with("https://") {
    let path = cue_avatar_cache_dir().join(format!("url-{}.img", hash_str(spec)));
    if path.exists() {
      return slint::Image::load_from_path(&path).ok();
    }
    // 后台下载一次（需要 tokio runtime + 刷新事件循环）
    if cue_img_pending().lock().unwrap().insert(spec.to_string()) {
      let spec_owned = spec.to_string();
      let path_owned = path.clone();
      if let Some(handle) = RT.get() {
        handle.spawn(async move {
          let res = alan_core::mailbox::http_fetch_bytes(&spec_owned, None).await;
          if let Ok(bytes) = res {
            let _ = std::fs::write(&path_owned, &bytes);
            cue_img_pending().lock().unwrap().remove(&spec_owned);
          } else {
            cue_img_pending().lock().unwrap().remove(&spec_owned);
          }
        });
      }
    }
    return None;
  }
  // 本地文件路径
  let p = Path::new(spec);
  if p.exists() {
    return slint::Image::load_from_path(p).ok();
  }
  None
}

// ---------------------------------------------------------------------------
// R7：折叠旧版历史消息里的二进制乱码围栏
// ---------------------------------------------------------------------------
fn fold_legacy_binary_garbage(content: &str) -> String {
  if !content.contains("```") {
    return content.to_string();
  }
  let mut out = String::with_capacity(content.len());
  let mut rest = content;
  let mut changed = false;
  while let Some(start) = rest.find("```") {
    out.push_str(&rest[..start]);
    let after = &rest[start + 3..];
    if let Some(end_rel) = after.find("```") {
      let block = &after[..end_rel];
      let inner = block.splitn(2, '\n').nth(1).unwrap_or(block);
      let suspicious = inner.len() > 800
        && inner
          .chars()
          .take(4000)
          .filter(|c| c.is_control() && *c != '\n' && *c != '\r' && *c != '\t' || *c == '\u{FFFD}')
          .count()
          > 2
        || inner.len() > 3000 && inner.matches('\n').count() < 3;
      if suspicious {
        out.push_str("```\n[旧版历史二进制附件乱码已折叠]\n```");
        changed = true;
      } else {
        out.push_str("```");
        out.push_str(block);
        out.push_str("```");
      }
      rest = &after[end_rel + 3..];
    } else {
      out.push_str("```");
      out.push_str(after);
      rest = "";
      break;
    }
  }
  out.push_str(rest);
  if changed {
    out
  } else {
    content.to_string()
  }
}

// ---------------------------------------------------------------------------
// 第 3 回合：设置 / 同步 动作处理
// ---------------------------------------------------------------------------
fn set_setup_status(ctx: &Arc<AppCtx>, msg: &str) {
  let mut st = ctx.state.lock().unwrap();
  st.setup_status = msg.chars().take(160).collect();
  drop(st);
}

fn handle_setup_input(ctx: &Arc<AppCtx>, id: &str, text: &str) {
  let mut st = ctx.state.lock().unwrap();
  st.setup_inputs.insert(id.to_string(), text.to_string());
}

fn handle_setup_toggle(ctx: &Arc<AppCtx>, id: &str, on: bool) {
  let mut st = ctx.state.lock().unwrap();
  st.setup_toggles.insert(id.to_string(), on);
  drop(st);
  refresh_now(ctx);
}

fn open_confirm(ctx: &Arc<AppCtx>, title: &str, text: &str, ok_text: &str, danger: bool, action: DlgAction) {
  let mut st = ctx.state.lock().unwrap();
  st.dlg = DialogState {
    kind: 1,
    title: title.to_string(),
    text: text.to_string(),
    ok_text: ok_text.to_string(),
    danger,
    ..Default::default()
  };
  st.dlg_action = action;
  drop(st);
  refresh_now(ctx);
}

fn markdown_for_slot(st: &AppState, snap: &Value) -> Option<(String, String)> {
  let slot = st.active_slot.min(3);
  let key = st.slots[slot].clone()?;
  let conv_key = slot_to_conv_key(st, snap, &key)?;
  let msgs = conv_messages(snap, &conv_key);
  let mut md = String::new();
  md.push_str(&format!("# Alan 聊天记录 · {conv_key}\n\n"));
  for m in msgs {
    let role = if jstr(&m, "role") == "user" { "我" } else { jstr(&m, "senderName") };
    let ts = m.get("createdAtMs").and_then(Value::as_u64).unwrap_or(0);
    md.push_str(&format!("**{role}** · {} \n\n{}\n\n---\n\n", if ts > 0 { format_conv_time(ts) } else { String::new() }, jstr(&m, "content")));
  }
  let title = alias_or_group_name(snap, &conv_key);
  Some((title, md))
}

fn alias_or_group_name(snap: &Value, conv_key: &str) -> String {
  if let Some(gid) = conv_key.strip_prefix("group:") {
    return snap_group(snap, gid).map(|g| jstr(g, "name").to_string()).unwrap_or_else(|| "group".into());
  }
  if let Some(rest) = conv_key.strip_prefix("direct:") {
    if let Some((pid, uuid)) = rest.split_once(':') {
      let uuid = uuid.split(':').next().unwrap_or(uuid);
      return snap_account(snap, pid, uuid).map(alias_of).unwrap_or_else(|| pid.to_string());
    }
  }
  "chat".to_string()
}

fn handle_setup_action(ctx: &Arc<AppCtx>, id: &str, value: &str) {
  let snap = ctx.state.lock().unwrap().snapshot.clone().unwrap_or(Value::Null);
  match id {
    // ---------------- Cloudflare ----------------
    "cf_start" => {
      let (url, pass) = {
        let st = ctx.state.lock().unwrap();
        (
          st.setup_inputs.get("cf_url").cloned().unwrap_or_default(),
          st.setup_inputs.get("cf_pass").cloned().unwrap_or_default(),
        )
      };
      if url.trim().is_empty() || pass.trim().is_empty() {
        toast(ctx, "请先填写 Worker 地址与房间加密口令");
        return;
      }
      set_setup_status(ctx, "正在开启 Cloudflare 实时同步…");
      refresh_now(ctx);
      run_cmd_snapshot(ctx, "cf_sync_start", json!({ "url": url.trim(), "passphrase": pass }));
      set_setup_status(ctx, "已提交开启 Cloudflare 实时同步");
    }
    "cf_stop" => {
      run_cmd_snapshot(ctx, "cf_sync_stop", json!({}));
      set_setup_status(ctx, "已停止 Cloudflare 实时同步");
    }
    "cf_now" => {
      set_setup_status(ctx, "正在立即同步…");
      refresh_now(ctx);
      run_cmd_snapshot(ctx, "cf_sync_sync_now", json!({}));
    }
    "cf_meta" => {
      let ctx2 = Arc::clone(ctx);
      run_cmd(&ctx2, "cf_sync_room_meta", json!({}), move |ctx, res| match res {
        Ok(v) => {
          let text = format!(
            "云端占用：{} · 总量 {} · {} 块 · 代号 #{}",
            if jb(&v, "hasSnapshot") { "有快照" } else { "暂无快照" },
            format_bytes(v.get("totalBytes").and_then(Value::as_u64).unwrap_or(0)),
            v.get("chunkCount").and_then(Value::as_u64).unwrap_or(v.get("chunks").and_then(Value::as_u64).unwrap_or(0)),
            v.get("generation").and_then(Value::as_u64).unwrap_or(0)
          );
          set_setup_status(ctx, &text);
        }
        Err(e) => set_setup_status(ctx, &format!("读取云端占用失败：{e}")),
      });
      refresh_now(&ctx2);
    }
    "cf_est" => {
      let ctx2 = Arc::clone(ctx);
      run_cmd(&ctx2, "cf_sync_estimate_sizes", json!({}), move |ctx, res| match res {
        Ok(v) => {
          let total = v.get("totalBytes").and_then(Value::as_u64).unwrap_or(0);
          let summary: String = v
            .as_object()
            .map(|o| o.iter().filter(|(_, val)| val.is_number()).take(4).map(|(k, val)| format!("{k}={val}")).collect::<Vec<_>>().join(" · "))
            .unwrap_or_default();
          set_setup_status(ctx, &format!("体积预估：合计约 {}（{summary}）", format_bytes(total)));
        }
        Err(e) => set_setup_status(ctx, &format!("体积预估失败：{e}")),
      });
      refresh_now(&ctx2);
    }
    "cf_clear" => {
      open_confirm(
        ctx,
        "清空云端房间数据",
        "确定清空 Cloudflare 云端房间里的同步快照吗？只清理云端（Worker 端）密文，本机数据不受影响，且无法撤销；房间仍绑定当前口令。",
        "清空云端",
        true,
        DlgAction::ClearCfRoom,
      );
    }
    // ---------------- Google Drive ----------------
    "gd_oauth" => {
      let cfg = cloud_cfg(&snap, &ctx.state.lock().unwrap());
      let cid = cfg.get("gdriveClientId").and_then(Value::as_str).unwrap_or("").to_string();
      let csec = cfg.get("gdriveClientSecret").and_then(Value::as_str).unwrap_or("").to_string();
      if cid.trim().is_empty() {
        toast(ctx, "请先填写 Google OAuth Client ID");
        return;
      }
      set_setup_status(ctx, "等待浏览器授权 Google Drive…");
      refresh_now(ctx);
      let ctx2 = Arc::clone(ctx);
      run_cmd(&ctx2, "google_drive_oauth_authorize", json!({ "client_id": cid, "client_secret": csec }), move |ctx, res| match res {
        Ok(_) => set_setup_status(ctx, "Google Drive 授权成功"),
        Err(e) => set_setup_status(ctx, &format!("Google Drive 授权失败：{}", e.chars().take(120).collect::<String>())),
      });
      refresh_now(&ctx2);
    }
    "gd_save" => {
      let st = ctx.state.lock().unwrap();
      let cfg = cloud_cfg(&snap, &st);
      let pass = cloud_pass(&st, &snap, "gd_pass");
      drop(st);
      if pass.trim().len() < 10 {
        toast(ctx, "同步加密口令至少 10 个字符");
        return;
      }
      run_cmd_snapshot(
        ctx,
        "update_cloud_sync_config",
        json!({
          "config": cfg, "sync_passphrase": pass, "auto_sync_enabled": true,
          "auto_pull_on_startup": true, "auto_push_on_auth": true, "auto_pull_on_resume": true,
          "auto_push_interval_mins": 30, "auto_include_proxy": false, "auto_include_full_config": true
        }),
      );
      set_setup_status(ctx, "已保存云盘同步配置");
    }
    "gd_push" | "gd_pull" | "gd_test" => {
      let st = ctx.state.lock().unwrap();
      let cfg = cloud_cfg(&snap, &st);
      let pass = cloud_pass(&st, &snap, "gd_pass");
      drop(st);
      let cmd = match id {
        "gd_push" => "push_cloud_sync",
        "gd_pull" => "pull_cloud_sync",
        _ => "test_cloud_sync",
      };
      let args = if cmd == "test_cloud_sync" {
        json!({ "config": cfg })
      } else {
        if pass.trim().len() < 10 {
          toast(ctx, "同步加密口令至少 10 个字符");
          return;
        }
        json!({ "config": cfg, "passphrase": pass, "include_proxy": false, "include_full_config": true })
      };
      set_setup_status(ctx, &format!("正在执行 {}…", cmd));
      refresh_now(ctx);
      let ctx2 = Arc::clone(ctx);
      run_cmd(&ctx2, cmd, args, move |ctx, res| match res {
        Ok(v) => {
          if cmd == "test_cloud_sync" {
            set_setup_status(ctx, &format!("连接测试：{}", v.to_string().chars().take(120).collect::<String>()));
          } else {
            let txt = v.to_string();
            set_setup_status(ctx, &format!("{} 完成：{}", if cmd == "push_cloud_sync" { "上传" } else { "拉取合并" }, txt.chars().take(140).collect::<String>()));
          }
          refresh_now(ctx);
        }
        Err(e) => set_setup_status(ctx, &format!("{} 失败：{}", cmd, e.chars().take(140).collect::<String>())),
      });
      refresh_now(&ctx2);
      if matches!(cmd, "push_cloud_sync" | "pull_cloud_sync") {
        let ctx3 = Arc::clone(ctx);
        ctx.rt.spawn(async move {
          tokio::time::sleep(Duration::from_millis(1200)).await;
          let _ = slint::invoke_from_event_loop(move || {
            run_cmd_snapshot(&ctx3, "get_manager_state", json!({}));
          });
        });
      }
    }
    "cfg_qr" => {
      let st = ctx.state.lock().unwrap();
      let cfg = cloud_cfg(&snap, &st);
      let pass = cloud_pass(&st, &snap, "gd_pass");
      drop(st);
      if pass.trim().len() < 10 {
        toast(ctx, "请先填写同步加密口令（至少 10 个字符）");
        return;
      }
      let ctx2 = Arc::clone(ctx);
      run_cmd(
        &ctx2,
        "export_cloud_sync_config_qr",
        json!({
          "config": cfg, "sync_passphrase": pass, "auto_sync_enabled": true,
          "auto_pull_on_startup": true, "auto_push_on_auth": true, "auto_pull_on_resume": true,
          "auto_push_interval_mins": 30, "auto_include_proxy": false
        }),
        move |ctx, res| match res {
          Ok(v) => {
            let uri = v.get("uri").and_then(Value::as_str).or_else(|| v.get("configUri").and_then(Value::as_str)).unwrap_or("").to_string();
            let mut st = ctx.state.lock().unwrap();
            if !uri.is_empty() {
              st.setup_inputs.insert("cfg_uri".to_string(), uri);
            }
            st.setup_status = "已生成同步配置码，可复制给手机导入".to_string();
            drop(st);
            refresh_now(ctx);
          }
          Err(e) => set_setup_status(ctx, &format!("生成配置码失败：{}", e.chars().take(140).collect::<String>())),
        },
      );
    }
    "cfg_import" => {
      let uri = ctx.state.lock().unwrap().setup_inputs.get("cfg_uri").cloned().unwrap_or_default();
      if uri.trim().is_empty() {
        toast(ctx, "请先粘贴同步配置码");
        return;
      }
      set_setup_status(ctx, "正在导入配置码并拉取…");
      refresh_now(ctx);
      run_cmd_snapshot(ctx, "import_cloud_sync_config_uri", json!({ "config_uri": uri.trim(), "pull_now": true }));
    }
    // ---------------- .maam 备份 ----------------
    "bk_export" => {
      let pass = {
        let st = ctx.state.lock().unwrap();
        st.setup_inputs.get("bk_pass").cloned().unwrap_or_default()
      };
      if pass.trim().len() < 10 {
        toast(ctx, "备份口令至少 10 个字符");
        return;
      }
      let ctx2 = Arc::clone(ctx);
      run_cmd(
        &ctx2,
        "export_sync_bundle",
        json!({ "passphrase": pass, "include_proxy": false, "include_full_config": true }),
        move |ctx, res| match res {
          Ok(v) => {
            let path = v.get("savedPath").and_then(Value::as_str).unwrap_or("");
            set_setup_status(ctx, &format!("加密备份已导出：{}", if path.is_empty() { v.to_string().chars().take(120).collect::<String>() } else { path.to_string() }));
          }
          Err(e) => set_setup_status(ctx, &format!("导出失败：{}", e.chars().take(140).collect::<String>())),
        },
      );
      refresh_now(&ctx2);
    }
    "bk_import" => {
      let pass = {
        let st = ctx.state.lock().unwrap();
        st.setup_inputs.get("bk_pass").cloned().unwrap_or_default()
      };
      if pass.trim().len() < 10 {
        toast(ctx, "请先填写备份口令（至少 10 个字符），再点导入");
        return;
      }
      let ctx2 = Arc::clone(ctx);
      run_cmd(&ctx2, "pick_local_attachment_files", json!({ "max_count": 1 }), move |ctx, res| {
        let v = match res {
          Ok(v) => v,
          Err(e) => {
            set_setup_status(ctx, &format!("选择文件失败：{e}"));
            return;
          }
        };
        let Some(first) = v.as_array().and_then(|a| a.first()).cloned() else {
          return;
        };
        let path = first.get("localPath").and_then(Value::as_str).unwrap_or("").to_string();
        let content = if !path.is_empty() {
          std::fs::read_to_string(&path).unwrap_or_default()
        } else {
          first.get("textContent").and_then(Value::as_str).unwrap_or("").to_string()
        };
        if content.is_empty() {
          set_setup_status(ctx, "读取 .maam 文件失败（为空或无法读取）");
          return;
        }
        set_setup_status(ctx, "正在解密导入并合并…");
        refresh_now(ctx);
        let ctx3 = Arc::clone(ctx);
        run_cmd(
          &ctx3,
          "import_sync_bundle",
          json!({ "bundle_json": content, "passphrase": pass, "include_proxy": false, "include_full_config": true }),
          move |ctx, res| match res {
            Ok(_) => {
              set_setup_status(ctx, "已解密导入并合并完成");
              run_cmd_snapshot(ctx, "get_manager_state", json!({}));
            }
            Err(e) => set_setup_status(ctx, &format!("导入失败：{}", e.chars().take(140).collect::<String>())),
          },
        );
      });
    }
    // ---------------- 导出 Markdown ----------------
    "md_export" => {
      let st = ctx.state.lock().unwrap();
      let built = markdown_for_slot(&st, &snap);
      let name_in = st.setup_inputs.get("md_name").cloned().unwrap_or_default();
      drop(st);
      let Some((title, md)) = built else {
        toast(ctx, "当前没有打开的协议会话可导出");
        return;
      };
      let filename = if name_in.trim().is_empty() {
        format!("{title}-{}.md", now_ms() / 1000)
      } else {
        let n = name_in.trim().to_string();
        if n.to_lowercase().ends_with(".md") { n } else { format!("{n}.md") }
      };
      let ctx2 = Arc::clone(ctx);
      run_cmd(&ctx2, "export_chat_markdown", json!({ "filename": filename, "content": md }), move |ctx, res| match res {
        Ok(v) => {
          let p = v.get("savedPath").and_then(Value::as_str).unwrap_or("下载目录");
          set_setup_status(ctx, &format!("已导出 Markdown：{p}"));
        }
        Err(e) => set_setup_status(ctx, &format!("导出失败：{}", e.chars().take(140).collect::<String>())),
      });
      refresh_now(&ctx2);
    }
    "allow_restore" => {
      open_confirm(
        ctx,
        "允许补回本机已删内容？",
        "会清空本机的「已删清单」（只影响这台设备，不会改动另一台设备的数据）。下次点「立即同步」时，本机删除过的账号与聊天消息会从另一台设备重新补回来。",
        "清空本机已删记录",
        true,
        DlgAction::AllowRestore,
      );
    }
    // ---------------- 设置页 ----------------
    "set_zoom_80" | "set_zoom_90" | "set_zoom_100" | "set_zoom_110" | "set_zoom_125" => {
      let mut st = ctx.state.lock().unwrap();
      st.setup_inputs.insert("set_zoom".to_string(), value.to_string());
      drop(st);
      refresh_now(ctx);
      toast(ctx, &format!("界面缩放已设为 {value}%（点「保存设置」生效）"));
    }
    "set_pick_dir" => {
      let cur = {
        let st = ctx.state.lock().unwrap();
        st.setup_inputs.get("set_download_dir").cloned().unwrap_or_default()
      };
      let ctx2 = Arc::clone(ctx);
      run_cmd(&ctx2, "pick_download_directory", json!({ "current_directory": cur }), move |ctx, res| match res {
        Ok(v) => {
          let p = v.as_str().map(|s| s.to_string()).or_else(|| v.get("path").and_then(Value::as_str).map(|s| s.to_string())).unwrap_or_default();
          if !p.is_empty() {
            let mut st = ctx.state.lock().unwrap();
            st.setup_inputs.insert("set_download_dir".to_string(), p);
            drop(st);
            refresh_now(ctx);
          }
        }
        Err(e) => set_setup_status(ctx, &format!("选择文件夹失败：{e}")),
      });
    }
    "set_reset_dir" => {
      let mut st = ctx.state.lock().unwrap();
      st.setup_inputs.insert("set_download_dir".to_string(), String::new());
      drop(st);
    }
    "set_save" => {
      let st = ctx.state.lock().unwrap();
      let s = snap.get("settings").cloned().unwrap_or(Value::Null);
      let tog = |id: &str, key: &str, def: bool| -> bool { st.setup_toggles.get(id).copied().unwrap_or_else(|| s.get(key).and_then(Value::as_bool).unwrap_or(def)) };
      let minimize_to_tray = tog("set_min_tray", "minimizeToTray", true);
      let prevent_sleep = tog("set_prevent_sleep", "preventSleep", false);
      let local_reply_notify_enabled = tog("set_local_notify", "localReplyNotifyEnabled", true);
      let reply_notification_enabled = tog("set_reply_notify", "replyNotificationEnabled", true);
      let notify_only_when_background = tog("set_notify_bg", "notifyOnlyWhenBackground", false);
      let enable_protocol_transport = tog("set_proto_transport", "enableProtocolTransport", true);
      let shortcut = st
        .setup_inputs
        .get("set_shortcut")
        .cloned()
        .unwrap_or_else(|| s.get("globalShortcut").and_then(Value::as_str).unwrap_or("CommandOrControl+Shift+M").to_string());
      let zoom: u16 = st
        .setup_inputs
        .get("set_zoom")
        .cloned()
        .and_then(|z| z.parse::<u16>().ok())
        .unwrap_or_else(|| s.get("uiZoomPercent").and_then(Value::as_u64).unwrap_or(100) as u16);
      let dl = st
        .setup_inputs
        .get("set_download_dir")
        .cloned()
        .unwrap_or_else(|| s.get("downloadDirectory").and_then(Value::as_str).unwrap_or("").to_string());
      drop(st);
      set_setup_status(ctx, "正在保存设置…");
      refresh_now(ctx);
      run_cmd_snapshot(
        ctx,
        "update_app_settings",
        json!({
          "minimize_to_tray": minimize_to_tray,
          "prevent_sleep": prevent_sleep,
          "global_shortcut": shortcut.trim(),
          "enable_protocol_transport": enable_protocol_transport,
          "ui_zoom_percent": zoom,
          "reply_notification_enabled": reply_notification_enabled,
          "notify_only_when_background": notify_only_when_background,
          "local_reply_notify_enabled": local_reply_notify_enabled,
          "download_directory": dl,
        }),
      );
      let mut st = ctx.state.lock().unwrap();
      st.setup_inputs.remove("set_zoom");
      st.setup_toggles.clear();
      drop(st);
      set_setup_status(ctx, "设置已保存");
    }
    "set_theme_light" | "set_theme_dark" => {
      let dark = id == "set_theme_dark";
      let mut st = ctx.state.lock().unwrap();
      st.prefs.theme = Some(if dark { "dark".into() } else { "light".into() });
      st.prefs_dirty = true;
      drop(st);
      UI.with(|c| {
        if let Some(h) = c.borrow().as_ref() {
          if let Some(ui) = h.ui.upgrade() {
            ui.set_dark(dark);
            ui.global::<crate::Theme>().set_dark(dark);
          }
        }
      });
      refresh_now(ctx);
    }
    "about_slint" => {
      UI.with(|c| {
        if let Some(h) = c.borrow().as_ref() {
          if let Some(ui) = h.ui.upgrade() {
            ui.set_about_open(true);
            ui.global::<App>().set_about_open(true);
          }
        }
      });
    }
    "kn_status" => {
      let ctx2 = Arc::clone(ctx);
      run_cmd(&ctx2, "check_fp_kernel_status", json!({}), move |ctx, res| {
        if let Ok(v) = res {
          ctx.state.lock().unwrap().kernel_info = format_kernel_status(&v);
        }
        refresh_now(ctx);
      });
    }
    "kn_list" => {
      let ctx2 = Arc::clone(ctx);
      run_cmd(&ctx2, "list_fp_kernels", json!({}), move |ctx, res| match res {
        Ok(v) => {
          let kernels = v.get("kernels").and_then(Value::as_array).cloned().unwrap_or_default();
          if kernels.is_empty() {
            set_setup_status(ctx, "未扫描到已安装的内核目录");
            refresh_now(ctx);
            return;
          }
          let active = v.get("activePath").and_then(Value::as_str).unwrap_or("").to_string();
          let items: Vec<DlgItem> = kernels
            .iter()
            .map(|k| {
              let path = jstr(k, "path").to_string();
              let is_active = path == active || jb(k, "isActive");
              DlgItem {
                id: SharedString::from(path),
                label: SharedString::from(jstr(k, "label").to_string()),
                sub: SharedString::from(format!("{} · {}{}", jstr(k, "name"), format_bytes(k.get("sizeBytes").and_then(Value::as_u64).unwrap_or(0)), if is_active { " · 当前使用" } else { "" })),
                glyph: SharedString::default(),
                color: slint::Color::from_rgb_u8(70, 110, 200),
                removable: false,
                checked: is_active,
                danger: false,
              }
            })
            .collect();
          let mut st = ctx.state.lock().unwrap();
          st.dlg = DialogState {
            kind: 3,
            title: "切换 / 替换内核（点击选择一个内核）".into(),
            hint: "切换只改当前内核选择，绝不动账号资料、Cookie、代理、时区与 FP # 种子。".into(),
            items,
            ..Default::default()
          };
          st.dlg_action = DlgAction::KernelList;
          drop(st);
          refresh_now(ctx);
        }
        Err(e) => {
          set_setup_status(ctx, &format!("扫描内核失败：{e}"));
          refresh_now(ctx);
        }
      });
    }
    "kn_install" => {
      open_confirm(
        ctx,
        "确认自动下载内核",
        "将自动下载并安装 Moltskin 159 指纹内核（需要联网，数分钟）。所有账号资料、Cookie、登录态与配置保持不变。",
        "开始下载安装",
        false,
        DlgAction::KernelConfirm("install".into()),
      );
    }
    "kn_import" => {
      open_confirm(
        ctx,
        "确认手动导入内核 zip",
        "将弹出文件选择框，选择本地 Moltskin 指纹内核 zip 包导入。",
        "选择 zip",
        false,
        DlgAction::KernelConfirm("import".into()),
      );
    }
    "kn_check" => {
      open_confirm(
        ctx,
        "确认检查内核更新",
        "将联网检查 Moltskin-Browser 官方仓库的最新指纹内核版本。",
        "检查更新",
        false,
        DlgAction::KernelConfirm("check".into()),
      );
    }
    "kn_cache" => {
      open_confirm(
        ctx,
        "确认清理内核缓存",
        "将清理所有账号的指纹浏览器缓存（不影响登录态与配置）。",
        "清理缓存",
        true,
        DlgAction::KernelConfirm("cache".into()),
      );
    }
    "kn_old_scan" => {
      let ctx2 = Arc::clone(ctx);
      run_cmd(&ctx2, "scan_old_fp_kernels", json!({}), move |ctx, res| match res {
        Ok(v) => {
          let msg = format!(
            "旧内核残留扫描：{} 项 · 可释放 {}（当前保留内核与 com.commandroom.app 全部数据不删）",
            v.get("items").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0),
            format_bytes(v.get("totalBytes").and_then(Value::as_u64).unwrap_or(0))
          );
          set_setup_status(ctx, &msg);
          refresh_now(ctx);
        }
        Err(e) => set_setup_status(ctx, &format!("扫描旧内核失败：{e}")),
      });
    }
    "kn_old_remove" => {
      open_confirm(
        ctx,
        "确认清理旧内核",
        "将删除扫描到的旧版内核残留目录（不删当前内核与 com.commandroom.app 全部指纹 / Cookie / 配置）。",
        "清理旧内核",
        true,
        DlgAction::KernelConfirm("old_remove".into()),
      );
    }
    "pool_save" => {
      let (name, sub) = {
        let st = ctx.state.lock().unwrap();
        (
          st.setup_inputs.get("pool_name").cloned().unwrap_or_default(),
          st.setup_inputs.get("pool_sub").cloned().unwrap_or_default(),
        )
      };
      if name.trim().is_empty() {
        toast(ctx, "请填写代理池名称");
        return;
      }
      run_cmd_snapshot(
        ctx,
        "save_proxy_pool",
        json!({
          "id": "", "name": name.trim(), "timezone": "", "subscription_url": sub.trim(),
          "node_filter": "", "bypass_tun": false, "dynamic_rotating": false, "enable_ipv6": false
        }),
      );
      let mut st = ctx.state.lock().unwrap();
      st.setup_inputs.remove("pool_name");
      st.setup_inputs.remove("pool_sub");
      drop(st);
      set_setup_status(ctx, "代理池已保存");
    }
    other => {
      if let Some(pid) = other.strip_prefix("pool_test:") {
        let node = snap
          .get("proxyPools")
          .and_then(Value::as_array)
          .and_then(|a| a.iter().find(|p| jstr(p, "id") == pid).cloned());
        let prov = node.as_ref().and_then(|p| p.get("subscriptionNodes").and_then(Value::as_array)).and_then(|a| a.first()).map(|n| jstr(n, "providerId").to_string()).unwrap_or_default();
        let ctx2 = Arc::clone(ctx);
        let pid_s = pid.to_string();
        run_cmd(&ctx2, "test_proxy_pool", json!({ "provider_id": prov, "bypass_tun": false, "enable_ipv6": false }), move |ctx, res| {
          match res {
            Ok(v) => set_setup_status(ctx, &format!("代理池 {pid_s} 测速完成：{}", v.to_string().chars().take(120).collect::<String>())),
            Err(e) => set_setup_status(ctx, &format!("代理池测速失败：{}", e.chars().take(120).collect::<String>())),
          }
          refresh_now(ctx);
        });
      } else if let Some(pid) = other.strip_prefix("pool_del:") {
        open_confirm(
          ctx,
          "删除代理池",
          &format!("确定删除代理池「{pid}」吗？绑定该代理池的账号会保留，但不再走该池的线路。"),
          "删除",
          true,
          DlgAction::PoolDelete(pid.to_string()),
        );
      }
    }
  }
  refresh_now(ctx);
}

// ---------------------------------------------------------------------------
// 第 3 回合：邮箱交互
// ---------------------------------------------------------------------------
fn mail_set_accounts_refresh(ctx: &Arc<AppCtx>) {
  let mut st = ctx.state.lock().unwrap();
  st.mail_accounts = mailbox::load_accounts();
  if st.mail_active.is_empty() || !st.mail_accounts.iter().any(|a| a.id == st.mail_active) {
    st.mail_active = st.mail_accounts.first().map(|a| a.id.clone()).unwrap_or_default();
    st.mail_summaries = if st.mail_active.is_empty() { Vec::new() } else { mailbox::load_cache(&st.mail_active) };
    st.mail_selected = 0;
  }
}

fn mail_notify_new(ctx: &Arc<AppCtx>, acc: &MailAccount, items: &[MailSummary]) {
  let notify = ctx.state.lock().unwrap().mail_notify;
  if !notify || items.is_empty() {
    return;
  }
  for m in items.iter().take(3) {
    let from = if m.from.is_empty() { m.from_addr.clone() } else { m.from.clone() };
    let subject = if m.subject.is_empty() { "（无主题）".to_string() } else { m.subject.clone() };
    if !m.code.is_empty() {
      mailbox::show_system_notification(
        &format!("验证码 {} · {}", m.code, from),
        &format!("{} — {}（{}）", acc.email, subject, from),
      );
    } else {
      mailbox::show_system_notification(&format!("新邮件 · {}", from), &format!("{} — {}", acc.email, subject));
    }
  }
}

fn handle_mail_refresh(ctx: &Arc<AppCtx>, only_new: bool) {
  let (acc_id, polling) = {
    let mut st = ctx.state.lock().unwrap();
    if st.mail_busy {
      return;
    }
    if st.mail_active.is_empty() {
      toast_on_ui(ctx, "请先添加一个邮箱");
      return;
    }
    st.mail_busy = true;
    st.mail_status = if only_new { "正在轮询新邮件…".to_string() } else { "正在刷新收件箱…".to_string() };
    (st.mail_active.clone(), st.mail_polling)
  };
  refresh_now(ctx);
  let ctx2 = Arc::clone(ctx);
  let rt = ctx.rt.clone();
  rt.spawn(async move {
    let acc = mailbox::find_account(&acc_id);
    let res = mailbox::fetch_inbox(&acc_id, only_new).await;
    let _ = slint::invoke_from_event_loop(move || {
      {
        let mut st = ctx2.state.lock().unwrap();
        st.mail_busy = false;
        match res {
          Ok(out) => {
            let new_n = out.new_items.len();
            st.mail_status = format!(
              "已更新 · {} 封{}",
              out.summaries.len(),
              if new_n > 0 { format!("（新 {new_n} 封）") } else { String::new() }
            );
            if st.mail_active == acc_id {
              st.mail_summaries = out.summaries.clone();
              // 之前缓存的邮件若已被读取为已读，则保持本地已读状态
              if st.mail_selected > 0 && !st.mail_summaries.iter().any(|m| m.uid == st.mail_selected) {
                st.mail_selected = 0;
              }
            }
            st.mail_accounts = mailbox::load_accounts();
            drop(st);
            if let Some(a) = acc {
              if new_n > 0 && (polling || !only_new) {
                mail_notify_new(&ctx2, &a, &out.new_items);
              }
            }
          }
          Err(e) => {
            st.mail_status = format!("刷新失败：{}", e.chars().take(120).collect::<String>());
            st.mail_accounts = mailbox::load_accounts();
          }
        }
      }
      refresh_now(&ctx2);
    });
  });
}

fn mail_poll_tick(ctx: &Arc<AppCtx>) {
  let (due, accs) = {
    let st = ctx.state.lock().unwrap();
    let now = now_ms();
    let interval_ms = st.mail_poll_secs.saturating_mul(1000).max(10_000);
    let due = st.mail_polling && !st.mail_busy && now.saturating_sub(st.mail_last_poll) >= interval_ms && !st.mail_accounts.is_empty();
    (due, st.mail_accounts.iter().map(|a| a.id.clone()).collect::<Vec<_>>())
  };
  if !due {
    return;
  }
  {
    let mut st = ctx.state.lock().unwrap();
    st.mail_last_poll = now_ms();
    st.mail_busy = true;
  }
  let ctx2 = Arc::clone(ctx);
  let rt = ctx.rt.clone();
  rt.spawn(async move {
    let mut results: Vec<(String, Result<mailbox::FetchOutcome, String>)> = Vec::new();
    for id in accs {
      let r = mailbox::fetch_inbox(&id, true).await;
      results.push((id, r));
    }
    let _ = slint::invoke_from_event_loop(move || {
      let mut notify_list: Vec<(MailAccount, Vec<MailSummary>)> = Vec::new();
      {
        let mut st = ctx2.state.lock().unwrap();
        st.mail_busy = false;
        for (id, r) in results {
          if let Ok(out) = r {
            if st.mail_active == id {
              st.mail_summaries = out.summaries.clone();
            }
            if !out.new_items.is_empty() {
              if let Some(a) = st.mail_accounts.iter().find(|a| a.id == id).cloned() {
                notify_list.push((a, out.new_items.clone()));
              }
            }
          }
        }
        st.mail_accounts = mailbox::load_accounts();
        st.mail_status = format!("轮询完成 {}", format_conv_time(now_ms()));
      }
      for (a, items) in notify_list {
        mail_notify_new(&ctx2, &a, &items);
      }
      refresh_now(&ctx2);
    });
  });
}

/// 启动后刷新一次邮箱账号列表（不自动联网拉信，除非开启轮询）。
pub fn boot_mail_refresh(ctx: &Arc<AppCtx>) {
  mail_set_accounts_refresh(ctx);
  refresh_now(ctx);
}
