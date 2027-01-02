//! 第 2 回合（P2+P3 主力）：状态机 + 视图模型 + 全部交互动作。
//!
//! 数据来源：`alan_core::dispatch("get_manager_state")` 与 `manager-state-changed` 事件的 `ManagerSnapshot`
//! （与旧版 v39.7.5 同一份 JSON 结构）。所有命令调用走 `alan_core::dispatch(cmd, JSON)`，命令体零改动。

use crate::{App, AttItem, CacheItem, CodeItem, DlgItem, MailAccItem, MailItem, MainWindow, MenuItem, MsgItem, NavItem, RowItem, SetupRow, SlotItem};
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
pub struct CueTab {
  #[serde(default)]
  pub uid: String,
  #[serde(default)]
  pub name: String,
  #[serde(default)]
  pub channel: bool,
}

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
  pub quick_add_order: Vec<String>,
  #[serde(default)]
  pub mail_polling: Option<bool>,
  #[serde(default)]
  pub mail_notify: Option<bool>,
  #[serde(default)]
  pub mail_poll_secs: Option<u64>,
  // 协议聊天字体（与 v39.7.5 protoFont.ts 对齐：家族 id + 12..=24 字号 + 自定义字体名）
  #[serde(default)]
  pub proto_font_family: Option<String>,
  #[serde(default)]
  pub proto_font_size: Option<u8>,
  #[serde(default)]
  pub proto_font_custom: Option<String>,
  #[serde(default)]
  pub notify_hide_detail: Option<bool>,
  #[serde(default)]
  pub sidebar_width: Option<f32>,
  #[serde(default)]
  pub unread_counts: HashMap<String, i32>,
  #[serde(default)]
  pub sound_preset: Option<String>,
  #[serde(default)]
  pub sidebar_collapsed: Option<bool>,
  #[serde(default)]
  pub show_dock: Option<bool>,
  // C-12 / TL-18：Cue 标签页（按 "pid:uuid" 持久化 {uid,name,channel}）
  #[serde(default)]
  pub cue_tabs: HashMap<String, Vec<CueTab>>,
  /// V1.1.5：在「管理账号与平台」里隐藏的平台（仅隐藏侧栏 / + 菜单显示，不动账号数据）
  #[serde(default)]
  pub hidden_providers: Vec<String>,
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
pub struct Optimistic {
  pub id: String,
  pub content: String,
  pub created: u64,
  pub att_names: Vec<String>,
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
  pub wide: bool,
  /// V1.1.23：超宽菜单（↻ 同步 6 项长文案不截断）
  pub xxwide: bool,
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
  GroupEdit(String),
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
  DirectClear(String, String),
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
  // ---- V1.1 ----
  SplitPicker(usize),
  CueAgentPick(String, String),
  CueNewAgent(String),
  CueGroupMembers(String, String),
  CueGroupRename(String, String),
  ProtoFontPick,
  ProtoSizePick,
  ProtoFontCustom,
  SoundPick,
  PicklePhone(String),
  PickleCode(String, String),
  PickleInvite(String),
  PickleHeadersJson(String),
  PickleHeadersView(String),
  PoolRename(String),
  // ---- V1.1 收尾 ----
  PoolEditor(String),
  // ---- V1.1.5 ----
  OptAll,
  ClearCustomProvider(String),
  RemoveAccountKeys(Vec<String>),
  ClearAccountData(String, String),
  // ---- V1.1.1 ----
  MediaCacheList,
  CueAgentRename(String, String), // uuid, agent_uid
  CueAgentDelete(String, String), // uuid, agent_uid
  CueTabAdd(String),              // uuid
  XiaodouAuth(String, String),    // uuid, tab
  KernelWinLayoutSave,
  KernelUiTemplatePick(String),
  /// V1.1.10：协议缓存二次确认（仅删本机缓存文件，不影响账号与聊天记录）
  CacheClear(String),
  CacheDelete(String),
  /// V1.1.18（B7）：协议缓存批量删除所选（多选）
  CacheDeleteSelected(Vec<String>),
  /// V1.1.11：重命名邮箱账号（只改本机备注名）
  RenameMail(String),
  /// V1.1.19（第 6 项）：强制覆盖拉取（忽略本地清空记录）
  SyncForcePull(usize),
  /// V1.1.23（第 1 项）：强制覆盖同步（从手机同步，红字二次确认后）
  SyncForcePhone(usize),
}

pub struct AppState {
  pub prefs: NativeUiPrefs,
  pub snapshot: Option<Value>,
  /// V1.1.21（第 2 项）：热快照体积轻量估算（KB）+ 顶层字段字节分布（零序列化，mem-ledger 直接打印）
  pub snapshot_est_kb: u64,
  pub snapshot_top_keys: String,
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
  /// V1.1.12：顶栏「同步」按钮拉取中状态（4 个分屏槽位）
  pub pull_busy: [bool; 4],
  /// V1.1.19（第 6 项）：「从手机同步」进行中标记（防连点）
  pub phone_sync_busy: bool,
  pub fp_running: HashSet<String>,
  pub fp_states: HashMap<String, Value>,
  pub slot_hint: [Option<(bool, String)>; 4],
  pub slot_busy: [bool; 4],
  pub older: HashMap<String, Vec<Value>>,
  pub older_cursor: HashMap<String, usize>,
  pub older_done: HashSet<String>,
  /// V1.1.19（第 14 项）：每个会话当前渲染的消息条数上限（默认 20，每次「加载更早消息」+20，切会话重置）。
  pub older_limit: HashMap<String, usize>,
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
  /// V1.1.14：+ 快速新建菜单「排序」模式（显示 ↑/↓ 即时调整并持久化）
  pub menu_sort_mode: bool,
  // ---- 第 3 回合：同步页 / 设置页 ----
  pub setup_inputs: HashMap<String, String>,
  pub setup_toggles: HashMap<String, bool>,
  pub setup_status: String,
  /// V1.1.8：设置/同步页左下角状态时间戳（~2.5s 自动消失，切页立即清空）
  pub setup_status_at: Option<Instant>,
  pub kernel_info: String,
  // ---- 第 3 回合：邮箱 ----
  pub mail_accounts: Vec<MailAccount>,
  pub mail_active: String,
  pub mail_summaries: Vec<MailSummary>,
  pub mail_view: Vec<usize>,
  pub mail_search: String,
  /// V1.1.4：邮箱筛选（all / unread / code）
  pub mail_filter: String,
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
  pub mail_form_imap_host: String,
  pub mail_form_imap_port: String,
  pub mail_form_smtp_host: String,
  pub mail_form_smtp_port: String,
  pub mail_form_status: String,
  pub mail_form_busy: bool,
  pub mail_compose_open: bool,
  pub mail_compose_to: String,
  pub mail_compose_subject: String,
  pub mail_compose_body: String,
  pub mail_compose_status: String,
  pub mail_compose_busy: bool,
  /// V1.1.18（C10）：写信 / 回复弹窗待发送的本地附件
  pub mail_compose_atts: Vec<PendingAtt>,
  pub mail_compose_parent: String,
  // ---- V1.1：标题栏分屏格选中 / 设置弹窗分类导航与卡片折叠 ----
  pub split_selected: [bool; 4],
  pub split_sel_order: Vec<usize>,
  pub unread_init: bool,
  pub setup_section: String,
  pub setup_collapsed: HashSet<String>,
  /// V1.1.12：设置页折叠分组默认全部收起，只有用户本次会话手动点开过的分组 id 记录在这里
  pub setup_expanded: HashSet<String>,
  /// V1.1.12：代理池节点最近一次测速延迟（key = "poolId:nodeId" 或 "mail:<邮箱id>"）
  pub pool_node_latency: HashMap<String, u64>,
  pub prev_rail: i32,
  pub drawer_open: bool,
  pub drawer_slot: usize,
  pub platform_filter: Option<String>,
  pub chat_search: String,
  pub chat_search_open: bool,
  pub stage_cleared: bool,
  pub optimistic: HashMap<String, Vec<Optimistic>>,
  pub mention_open: bool,
  pub mention_items: Vec<(String, String, String)>,
  pub mention_index: usize,
  pub mention_start: usize,
  pub switching: Option<(String, std::time::Instant)>,
  pub boot_loading: bool,
  pub boot_error: String,
  pub app_toast: Option<(String, Instant)>,
  // ---- V1.1 收尾：等待授权阶段 / 小豆三 Tab / 附件异步读取 / 悬停卡缓存 ----
  pub wait_input: String,
  pub xd_uuid: String,
  pub xd_tab: String,
  pub xd_status: String,
  pub xd_mobile: String,
  pub xd_code: String,
  pub xd_busy: bool,
  pub xd_token: String,
  pub xd_qr_bytes: Vec<u8>,
  pub xd_qr_path: Option<PathBuf>,
  pub xd_poll_gen: u64,
  pub att_reading: [usize; 4],
  pub pending_send: [Option<String>; 4],
  pub pool_edit_id: String,
  pub mascot_shape: i32,
  pub mascot_face: i32,
  pub mascot_color: String,
  pub pool_edit_fields: HashMap<String, String>,
  pub pool_edit_toggles: HashMap<String, bool>,
  pub pool_edit_nodes: Vec<Value>,
  pub win_layout: Option<Value>,
  pub ui_prefs_json: String,
  pub ui_prefs_loaded: bool,
  // ---- V1.1.1：UI-15 同步配置码二维码 / UI-32 协议缓存文件预览 ----
  pub sync_qr_uri: String,
  pub sync_qr_path: Option<PathBuf>,
  pub cache_files: Vec<Value>,
  /// V1.1.18（B7）：协议缓存多选勾选的文件名集合
  pub cache_selected: std::collections::HashSet<String>,
  pub cache_preview_file: String,
  pub cache_preview_text: String,
  pub cache_preview_img_path: Option<PathBuf>,
  // ---- V1.1.1：流式文本缓存上限 + 刷 UI 节流 ----
  pub stream_keys: Vec<String>,
  pub stream_last_refresh: Option<Instant>,
  pub stream_dirty: bool,
  // IX-17 本地通知聚合
  pub notify_batch: Vec<(String, String)>,
  pub notify_last: Option<Instant>,
  pub notify_armed: bool,
  // ===== V1.1.5 =====
  pub hidden_providers: HashSet<String>,
  pub send_inflight: [bool; 4],
  pub last_send_text: [String; 4],
  pub last_send_at: [Option<Instant>; 4],
  pub kernel_path: String,
  // 一屏账号表单
  pub af_mode: String,
  pub af_provider: String,
  pub af_uuid: String,
  pub af_alias: String,
  pub af_raw_cookies: String,
  pub af_proxy_mode: String,
  pub af_proxy_url: String,
  pub af_pool_id: String,
  pub af_pool_node: String,
  pub af_tz_mode: String,
  pub af_tz: String,
  pub af_lang: String,
  pub af_env: String,
  pub af_fp_seed: String,
  pub af_status: String,
  pub af_error: String,
  pub af_busy: bool,
  pub af_cookie_import_open: bool,
  pub af_cookie_import: String,
  /// V1.1.10：账号弹窗「测试代理连通性」返回的出口时区 / 地区（联动 时区/语言 跟随代理提示与保存）
  pub af_test_tz: String,
  pub af_test_region: String,
  /// V1.1.14：代理池下拉展开态 + 当前实际已绑定（保存/最近一次点选）的池与节点（临时切池浏览时摘要条仍显示绑定项）
  pub af_pool_open: bool,
  pub af_pool_bound: String,
  pub af_pool_bound_id: String,
  pub af_pool_bound_node: String,
  // 自定义平台表单
  pub pf_mode: String,
  pub pf_id: String,
  pub pf_name: String,
  pub pf_short: String,
  pub pf_url: String,
  pub pf_hosts: String,
  pub pf_lang: String,
  pub pf_env: String,
  pub pf_builtin: bool,
  pub pf_busy: bool,
  pub pf_error: String,
  // 管理账号与平台
  pub mg_open: bool,
  pub mg_checked: HashSet<String>,
  pub mg_status: String,
  pub mg_edit_was_open: bool,
  /// V1.1.8：管理账号与平台里被折叠的平台 id
  pub mg_collapsed: HashSet<String>,
  /// V1.1.8：协议缓存文件浏览分类筛选（all / image / document / other）
  pub cache_filter: String,
  /// V1.1.8：账号表单代理池节点搜索词
  pub af_node_query: String,
  /// V1.1.8：添加邮箱弹窗——代理方式 / 代理池 / 节点 / 时区 / 语言 / 浏览器环境 / 节点搜索
  pub mail_form_proxy_mode: String,
  pub mail_form_pool_id: String,
  pub mail_form_pool_node: String,
  pub mail_form_node_query: String,
  pub mail_form_tz_mode: String,
  pub mail_form_tz: String,
  pub mail_form_lang: String,
  pub mail_form_env: String,
  /// V1.1.8：邮箱舞台底部快速发信栏草稿
  pub mail_quick_draft: String,
  /// V1.1.10：邮箱槽位（m:<id>）当前视图模式：协议 / 网页
  pub mail_modes: HashMap<String, String>,
  /// V1.1.10：代理池编辑器测速结果文本（手动节点 + 订阅节点出口地区汇总）
  pub pool_test_text: String,
  /// V1.1.14：代理池「就地测速反馈」—— 正在测速的池 id + 每池最近一次状态摘要（显示在该池行内）
  pub pool_testing_id: String,
  pub pool_test_result: HashMap<String, String>,
  /// V1.1.18（A2）：测速代际号 —— 每次发起/取消测速自增；过期回调直接丢弃，避免取消后旧结果回写。
  pub pool_test_gen: u64,
  /// V1.1.14：编辑代理池弹窗内「测速」进行中（按钮显示 测速中… 并防重复点击）
  pub pool_edit_testing: bool,
  /// V1.1.14：编辑代理池弹窗内的节点搜索 / 过滤关键词（只影响显示，不影响勾选）
  pub pool_edit_query: String,
  /// V1.1.14：同步页「云端占用」卡片与「同步内容」各项预估体积（真实接口返回，未拉取时显示 -）
  pub cf_ui_meta_total: String,
  pub cf_ui_meta_chunks: String,
  pub cf_ui_meta_generation: String,
  pub cf_ui_meta_device_time: String,
  pub cf_ui_est_labels: Vec<String>,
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
    let prefs_unread: HashMap<String, i32> = prefs.unread_counts.clone();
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
      snapshot_est_kb: 0,
      snapshot_top_keys: String::new(),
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
      pull_busy: [false; 4],
      phone_sync_busy: false,
      fp_running: HashSet::new(),
      fp_states: HashMap::new(),
      slot_hint: Default::default(),
      slot_busy: [false; 4],
      older: HashMap::new(),
      older_cursor: HashMap::new(),
      older_done: HashSet::new(),
      older_limit: HashMap::new(),
      read_msgs,
      last_seen,
      unread: prefs_unread,
      unread_init: false,
      menu: MenuState::default(),
      dlg: DialogState::default(),
      dlg_action: DlgAction::None,
      avatar_ctx: None,
      toast: None,
      group_new_name: String::new(),
      group_pick: Vec::new(),
      group_pick_selected: HashSet::new(),
      prefs_dirty: false,
      menu_sort_mode: false,
      setup_inputs: HashMap::new(),
      setup_toggles: HashMap::new(),
      setup_status: String::new(),
      setup_status_at: None,
      kernel_info: String::new(),
      mail_accounts,
      mail_active,
      mail_summaries,
      mail_view: Vec::new(),
      mail_search: String::new(),
      mail_filter: "inbox".to_string(),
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
      mail_form_imap_host: String::new(),
      mail_form_imap_port: "993".into(),
      mail_form_smtp_host: String::new(),
      mail_form_smtp_port: "465".into(),
      mail_form_status: String::new(),
      mail_form_busy: false,
      mail_compose_open: false,
      mail_compose_to: String::new(),
      mail_compose_subject: String::new(),
      mail_compose_body: String::new(),
      mail_compose_status: String::new(),
      mail_compose_busy: false,
      mail_compose_atts: Vec::new(),
      mail_compose_parent: String::new(),
      split_selected: [false; 4],
      split_sel_order: Vec::new(),
      setup_section: String::new(),
      setup_collapsed: HashSet::new(),
      setup_expanded: HashSet::new(),
      pool_node_latency: HashMap::new(),
      cf_ui_meta_total: "-".to_string(),
      cf_ui_meta_chunks: "-".to_string(),
      cf_ui_meta_generation: "-".to_string(),
      cf_ui_meta_device_time: "-".to_string(),
      cf_ui_est_labels: vec![String::new(); 10],
      prev_rail: 0,
      drawer_open: false,
      drawer_slot: 0,
      platform_filter: None,
      chat_search: String::new(),
      chat_search_open: false,
      stage_cleared: false,
      optimistic: HashMap::new(),
      mention_open: false,
      mention_items: Vec::new(),
      mention_index: 0,
      mention_start: 0,
      switching: None,
      boot_loading: true,
      boot_error: String::new(),
      app_toast: None,
      wait_input: String::new(),
      xd_uuid: String::new(),
      xd_tab: "qr".into(),
      xd_status: String::new(),
      xd_mobile: String::new(),
      xd_code: String::new(),
      xd_busy: false,
      xd_token: String::new(),
      xd_qr_bytes: Vec::new(),
      xd_qr_path: None,
      xd_poll_gen: 0,
      att_reading: [0; 4],
      pending_send: [None, None, None, None],
      pool_edit_id: String::new(),
      mascot_shape: 1,
      mascot_face: 1,
      mascot_color: "#5f9fe8".into(),
      pool_edit_fields: HashMap::new(),
      pool_edit_toggles: HashMap::new(),
      pool_edit_nodes: Vec::new(),
      win_layout: None,
      ui_prefs_json: String::new(),
      ui_prefs_loaded: false,
      sync_qr_uri: String::new(),
      sync_qr_path: None,
      cache_files: Vec::new(),
      cache_selected: std::collections::HashSet::new(),
      cache_preview_file: String::new(),
      cache_preview_text: String::new(),
      cache_preview_img_path: None,
      stream_keys: Vec::new(),
      stream_last_refresh: None,
      stream_dirty: false,
      notify_batch: Vec::new(),
      notify_last: None,
      notify_armed: false,
      hidden_providers: prefs.hidden_providers.iter().cloned().collect(),
      send_inflight: [false; 4],
      last_send_text: Default::default(),
      last_send_at: [None; 4],
      kernel_path: String::new(),
      af_mode: "add".into(),
      af_provider: String::new(),
      af_uuid: String::new(),
      af_alias: String::new(),
      af_raw_cookies: String::new(),
      af_proxy_mode: "direct".into(),
      af_proxy_url: String::new(),
      af_pool_id: String::new(),
      af_pool_node: String::new(),
      af_tz_mode: "proxy".into(),
      af_tz: String::new(),
      af_lang: "system".into(),
      af_env: "follow".into(),
      af_fp_seed: String::new(),
      af_status: String::new(),
      af_error: String::new(),
      af_busy: false,
      af_cookie_import_open: false,
      af_cookie_import: String::new(),
      af_test_tz: String::new(),
      af_test_region: String::new(),
      af_pool_open: false,
      af_pool_bound: String::new(),
      af_pool_bound_id: String::new(),
      af_pool_bound_node: String::new(),
      pf_mode: "new".into(),
      pf_id: String::new(),
      pf_name: String::new(),
      pf_short: String::new(),
      pf_url: String::new(),
      pf_hosts: String::new(),
      pf_lang: "system".into(),
      pf_env: "desktop".into(),
      pf_builtin: false,
      pf_busy: false,
      pf_error: String::new(),
      mg_open: false,
      mg_checked: HashSet::new(),
      mg_status: String::new(),
      mg_edit_was_open: false,
      mg_collapsed: HashSet::new(),
      cache_filter: "all".into(),
      af_node_query: String::new(),
      mail_form_proxy_mode: "direct".into(),
      mail_form_pool_id: String::new(),
      mail_form_pool_node: String::new(),
      mail_form_node_query: String::new(),
      mail_form_tz_mode: "proxy".into(),
      mail_form_tz: String::new(),
      mail_form_lang: "system".into(),
      mail_form_env: "follow".into(),
      mail_quick_draft: String::new(),
      mail_modes: HashMap::new(),
      pool_test_text: String::new(),
      pool_testing_id: String::new(),
      pool_test_result: HashMap::new(),
      pool_test_gen: 0,
      pool_edit_testing: false,
      pool_edit_query: String::new(),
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
    self.prefs.unread_counts = self.unread.clone();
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
  mention_sig: String,
  ui: slint::Weak<MainWindow>,
  // V1.1.9：4 份独立消息模型（每格只装自己槽位的消息）
  msg_models: [Option<ModelRc<MsgItem>>; 4],
  msg_ids: [Vec<String>; 4],
  msg_ticks: [Vec<i32>; 4],
  styled: HashMap<String, (String, slint::StyledText)>,
  // V1.1 性能：签名 diff，避免每次 refresh_now 都全量重建 VecModel
  rows_sig: String,
  slots_sig: String,
  atts_sig: String,
  mail_compose_atts_sig: String,
  setup_sig: String,
  menu_sig: String,
  dlg_sig: String,
  setup_rows_sig: String,
  drawer_sig: String,
  media_imgs: HashMap<String, slint::Image>,
  // V1.1.18（第 3 项）：缩略图 LRU 访问顺序（队尾最近使用，超上限淘汰队首 1 张）
  media_order: std::collections::VecDeque<String>,
  // V1.1.8：协议缓存文件浏览弹窗模型（图片缩略图随分类/列表变化按签名重建）
  cache_sig: String,
  cache_items: Vec<CacheItem>,
  // V1.1.16（第 8 项）：高频列表的轻量签名跳过 —— 内容无变化时不再反复重建 VecModel
  cue_tabs_sig: String,
  group_members_sig: String,
  mail_accounts_sig: String,
  mail_mails_sig: String,
  // V1.1.20（第 10d 项）：每槽位消息源签名 —— 严格对比，数据没变直接跳过重建（消除空闲 30s 空刷 slot-render）
  msg_src_sig: [u64; 4],
  msg_src_ok: [bool; 4],
}

/// V1.1.16（第 8 项）：全局轻量签名表（用于不在 refresh_now_inner 作用域内的列表：代理池 / 节点 / 管理行）。
fn sig_skip(key: &str, sig: String) -> bool {
  static S: std::sync::OnceLock<std::sync::Mutex<HashMap<String, String>>> = std::sync::OnceLock::new();
  let m = S.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
  let mut g = m.lock().unwrap_or_else(|e| e.into_inner());
  if g.get(key).map(|x| x.as_str()) == Some(sig.as_str()) {
    true
  } else {
    g.insert(key.to_string(), sig);
    false
  }
}

thread_local! {
  static UI: RefCell<Option<UiHandles>> = RefCell::new(None);
}

// ---------------------------------------------------------------------------
// V1.1.2：协议图片消息异步缓存（只有远程 url、没有 localPath 时后台拉取后内联显示）
// ---------------------------------------------------------------------------
static MEDIA_URL_LOCAL: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);
static MEDIA_FETCH_TRIED: Mutex<Option<HashSet<String>>> = Mutex::new(None);
/// V1.1.18（E18）：两张全局缓存表上限 2000 条；data: URL 等超长 key 一律用哈希短 key，绝不让整张 base64 常驻。
/// V1.1.22（第 3 项）：上限收紧到 1000 条，超限先淘汰一半旧项（长期挂机不再缓慢上涨）。
const MEDIA_URL_CACHE_CAP: usize = 1000;

fn media_url_key(url: &str) -> String {
  if url.starts_with("data:") || url.len() > 160 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    std::hash::Hash::hash(url, &mut hasher);
    format!("h:{:x}", std::hash::Hasher::finish(&hasher))
  } else {
    url.to_string()
  }
}

fn media_url_local_insert(url: &str, pstr: String) {
  if let Ok(mut g) = MEDIA_URL_LOCAL.lock() {
    let map = g.get_or_insert_with(HashMap::new);
    if map.len() >= MEDIA_URL_CACHE_CAP && !map.contains_key(&media_url_key(url)) {
      let victims: Vec<String> = map.keys().take(MEDIA_URL_CACHE_CAP / 2).cloned().collect();
      for k in victims {
        map.remove(&k);
      }
    }
    map.insert(media_url_key(url), pstr);
  }
}

/// 短锁读取：只克隆命中的那一条路径，绝不再整表 clone。
fn media_url_local_get(url: &str) -> Option<String> {
  let key = media_url_key(url);
  MEDIA_URL_LOCAL
    .lock()
    .ok()
    .and_then(|g| g.as_ref().and_then(|m| m.get(&key).cloned()))
}

fn media_fetch_tried_insert(url: &str) -> bool {
  let key = media_url_key(url);
  MEDIA_FETCH_TRIED
    .lock()
    .ok()
    .map(|mut g| {
      let set = g.get_or_insert_with(HashSet::new);
      if set.len() >= MEDIA_URL_CACHE_CAP && !set.contains(&key) {
        let victims: Vec<String> = set.iter().take(MEDIA_URL_CACHE_CAP / 2).cloned().collect();
        for k in victims {
          set.remove(&k);
        }
      }
      set.insert(key)
    })
    .unwrap_or(false)
}
static MEDIA_TMP_DIR: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);
static CTX_FOR_MEDIA: Mutex<Option<std::sync::Weak<AppCtx>>> = Mutex::new(None);
/// V1.1.19（第 9 项）：大图预览 / 预览弹窗后台解码代际号（关闭或切换后旧结果直接丢弃）。
static LIGHTBOX_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static PREVIEW_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// V1.1.19（第 12 项）：气泡缩略图命中 / 未命中计数（切会话汇总写 click.log，方便真机一测定音）。
static THUMB_HIT_CNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static THUMB_MISS_CNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

async fn fetch_and_store_media(url: String, name: String, pid: String, uuid: String, tmp_dir: std::path::PathBuf) {
  // V1.1.16（第 12 项）：后台自动缓存命中「协议缓存清理黑名单」一律跳过，绝不偷偷重新下载回来
  // （只有用户主动点某条消息的「下载」或「打开大图」时才允许重新下载并移除黑名单）。
  if let Some(ctx) = CTX_FOR_MEDIA.lock().ok().and_then(|g| g.as_ref().and_then(|w| w.upgrade())) {
    let name_opt = if name.trim().is_empty() { None } else { Some(name.as_str()) };
    if alan_core::cache_guard::media_blacklist_contains(&ctx.app_data_dir, name_opt, Some(url.as_str())) {
      return;
    }
  }
  let args = serde_json::json!({
    "url": url,
    "suggested_name": if name.is_empty() { Value::Null } else { Value::String(name) },
    "provider_id": if pid.is_empty() { Value::Null } else { Value::String(pid) },
    "account_uuid": if uuid.is_empty() { Value::Null } else { Value::String(uuid) },
  });
  let Ok(v) = alan_core::dispatch("cache_media_url_to_cache", args).await else { return };
  let b64 = v.get("dataBase64").and_then(Value::as_str).unwrap_or("");
  if b64.is_empty() {
    return;
  }
  use base64::Engine as _;
  let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64) else { return };
  let _ = std::fs::create_dir_all(&tmp_dir);
  let mut hasher = std::collections::hash_map::DefaultHasher::new();
  std::hash::Hash::hash(&url, &mut hasher);
  let path = tmp_dir.join(format!("m{:x}.img", std::hash::Hasher::finish(&hasher)));
  if std::fs::write(&path, &bytes).is_err() {
    return;
  }
  let pstr = path.to_string_lossy().to_string();
  media_url_local_insert(&url, pstr);
  if let Some(ctx) = CTX_FOR_MEDIA.lock().ok().and_then(|g| g.as_ref().and_then(|w| w.upgrade())) {
    let _ = slint::invoke_from_event_loop(move || {
      refresh_now(&ctx);
    });
  }
}

/// V1.1.3：切进/切出设置·同步页后，延迟两帧核对并恢复原窗口尺寸（仅非最大化时）。
/// 根因：Slint 布局约束（min/max/preferred）随页面内容变化时，winit 后端会 set_max_inner_size /
/// adjust_window_size_to_satisfy_constraints 把主窗口挤窄。除 main.slint 里给 Window 锁死
/// max-width/max-height 外，这里在 Rust 侧再做一道尺寸守卫，任何 DPI / 屏幕都绝不缩小。
fn schedule_window_size_restore(ui: &MainWindow, before: slint::PhysicalSize) {
  let weak = ui.as_weak();
  let _ = slint::invoke_from_event_loop(move || {
    if let Some(ui) = weak.upgrade() {
      let w = ui.window();
      if !w.is_maximized() && w.size() != before {
        w.set_size(before);
      }
    }
  });
  let weak2 = ui.as_weak();
  let _ = slint::invoke_from_event_loop(move || {
    let weak3 = weak2.clone();
    let _ = slint::invoke_from_event_loop(move || {
      if let Some(ui) = weak3.upgrade() {
        let w = ui.window();
        if !w.is_maximized() && w.size() != before {
          w.set_size(before);
        }
      }
    });
  });
}

pub fn boot(ui: &MainWindow, ctx: &Arc<AppCtx>) {
  if let Ok(mut g) = CTX_FOR_MEDIA.lock() {
    *g = Some(Arc::downgrade(ctx));
  }
  if let Ok(mut g) = MEDIA_TMP_DIR.lock() {
    *g = Some(ctx.app_data_dir.join("slint-media-cache"));
  }
  UI.with(|c| {
    *c.borrow_mut() = Some(UiHandles {
      mention_sig: String::new(),
      ui: ui.as_weak(),
      msg_models: std::array::from_fn(|_| None),
      msg_ids: std::array::from_fn(|_| Vec::new()),
      msg_ticks: std::array::from_fn(|_| Vec::new()),
      styled: HashMap::new(),
      rows_sig: String::new(),
      slots_sig: String::new(),
      atts_sig: String::new(),
      mail_compose_atts_sig: String::new(),
      setup_sig: String::new(),
      menu_sig: String::new(),
      dlg_sig: String::new(),
      setup_rows_sig: String::new(),
      drawer_sig: String::new(),
      media_imgs: HashMap::new(),
      media_order: std::collections::VecDeque::new(),
      cache_sig: String::new(),
      cache_items: Vec::new(),
      cue_tabs_sig: String::new(),
      group_members_sig: String::new(),
      mail_accounts_sig: String::new(),
      mail_mails_sig: String::new(),
      msg_src_sig: [0; 4],
      msg_src_ok: [false; 4],
    });
  });
  let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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

/// TL-19 群工作流中文标签映射（DetailDrawer.tsx:69-76）
fn workflow_label_zh(mode: &str) -> &'static str {
  match mode {
    "commander" => "指挥官派活",
    "review" => "串行交叉评审",
    "a2a_relay" => "接力协同 (A2A)",
    "parallel" | "" => "并行广播",
    _ => "并行广播",
  }
}

fn workflow_short_zh(mode: &str) -> &'static str {
  match mode {
    "commander" => "指挥官",
    "review" => "评审",
    "a2a_relay" => "接力",
    "parallel" | "" => "并行",
    _ => "并行",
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

/// v39.7.5 avatarText：autoAlias 显示 "@"，其余取别名首字符大写
fn avatar_text(acc: &Value) -> String {
  if jb(acc, "autoAlias") {
    return "@".to_string();
  }
  let alias = alias_of(acc);
  let first = alias.trim().chars().next();
  match first {
    Some(c) => c.to_uppercase().collect::<String>(),
    None => "#".to_string(),
  }
}

/// 群聊拼图头像（v39.7.5 GroupAvatarCells）：取前 4 个成员的账号头像首字母
/// TL-11 GroupAvatarCells：最多 9 格，成员账号优先取备注名首字母，无账号用平台短名首字母
fn group_cells(grp: &Value) -> Vec<String> {
  let members = grp.get("members").and_then(Value::as_array).cloned().unwrap_or_default();
  let mut out: Vec<String> = Vec::new();
  for m in members.iter().take(9) {
    let pid = jstr(m, "providerId");
    let uuid = jstr(m, "uuid");
    let alias = jstr(m, "alias");
    let name = jstr(m, "name");
    let ch = if !alias.is_empty() {
      initial_of(alias)
    } else if !name.is_empty() {
      initial_of(name)
    } else if !pid.is_empty() {
      provider_label(pid).chars().next().map(|c| c.to_uppercase().collect::<String>()).unwrap_or_else(|| "A".to_string())
    } else {
      "A".to_string()
    };
    let _ = uuid;
    out.push(ch);
  }
  out
}

fn group_cells9(cells: &[String]) -> [String; 9] {
  let mut a: [String; 9] = Default::default();
  for (i, c) in cells.iter().take(9).enumerate() {
    a[i] = c.clone();
  }
  a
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

/// V1.1.10：邮箱平台显示名（Outlook / Gmail / 邮箱）
fn mail_provider_label(provider: &str) -> String {
  match provider.trim().to_ascii_lowercase().as_str() {
    "gmail" | "google" => "Gmail".to_string(),
    "outlook" | "hotmail" | "office365" => "Outlook".to_string(),
    _ => "邮箱".to_string(),
  }
}

/// V1.1.11：拉起某邮箱账号的独立 Moltskin 指纹浏览器窗口并打开干净网页入口（与 AI 账号同一条 launch_account_page 链路：
/// 统一窗口大小与阶梯错开 / 同一套 FP# 种子 / 资料目录 / 代理 / TZ 时区 / --lang；已在运行则直接置顶），Cookie 自动持久化在独立资料目录。
fn launch_mail_web_login(ctx: &Arc<AppCtx>, mail_id: &str) {
  let id = mail_id.to_string();
  let ctx2 = Arc::clone(ctx);
  ctx.rt.spawn(async move {
    let res = mailbox::open_web_login_window(&id).await;
    let _ = slint::invoke_from_event_loop(move || {
      match res {
        Ok(true) => toast_on_ui(&ctx2, "已拉起邮箱独立指纹浏览器窗口（Moltskin 159），登录后 Cookie 自动保存"),
        Ok(false) => toast_on_ui(&ctx2, "未找到 Moltskin 指纹内核，请先到 设置 → 电脑指纹内核 安装内核"),
        Err(e) => toast_on_ui(&ctx2, &format!("打开邮箱浏览器失败：{}", e.chars().take(100).collect::<String>())),
      }
      refresh_now(&ctx2);
    });
  });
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
  remaining_label_fb(used, label, subtext, "")
}

/// TL-03 quotaRemainingLabel（含 fallbackText：已使用/已用 N% 反推；余 x → 剩余 x）
fn remaining_label_fb(used: Option<f64>, label: &str, subtext: &str, fallback: &str) -> String {
  if let Some(rem) = used.map(|u| (100.0 - u).round().clamp(0.0, 100.0) as i64) {
    let prefix = quota_cycle_prefix(label, subtext);
    if prefix.is_empty() {
      return format!("剩余 {rem}%");
    }
    return format!("{prefix} {rem}%");
  }
  let fb_raw = fallback.trim();
  if !fb_raw.is_empty() {
    // 匹配「已(使用|用) N%」反推
    let bytes = fb_raw.as_bytes();
    let mut i = 0usize;
    while i + 3 < bytes.len() {
      if fb_raw[i..].starts_with("已使用") || fb_raw[i..].starts_with("已用") {
        let adv = if fb_raw[i..].starts_with("已使用") { "已使用".len() } else { "已用".len() };
        let rest = fb_raw[i + adv..].trim_start();
        let num: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
        if let Ok(n) = num.parse::<f64>() {
          return remaining_label_fb(Some(n), label, subtext, "");
        }
      }
      i += fb_raw[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
    }
    if let Some(r) = fb_raw.strip_prefix("余 ") {
      if !r.trim().is_empty() {
        return format!("剩余 {}", r.trim());
      }
    }
    if !fb_raw.is_empty() {
      return fb_raw.to_string();
    }
  }
  String::new()
}

/// TL-03 quotaValueNumbers：从「剩余 x%（…）」提取括号内容附加（返回 " (xxx)"）
fn quota_value_numbers(raw: &str) -> String {
  let s = raw.trim();
  let open = s.find(|c| c == '（' || c == '(');
  let close = s.rfind(|c| c == '）' || c == ')');
  if let (Some(o), Some(c)) = (open, close) {
    if c > o {
      let head = s[..o].trim();
      let inner = s[o + 1..c].trim();
      let is_pct = {
        let mut t = head;
        if let Some(x) = t.strip_prefix("剩余").or_else(|| t.strip_prefix("余")) {
          t = x.trim_start();
        }
        t.ends_with('%') && t[..t.len().saturating_sub(1)].chars().all(|ch| ch.is_ascii_digit() || ch == '.')
      };
      if is_pct && !inner.is_empty() {
        return format!(" ({inner})");
      }
    }
  }
  String::new()
}

/// TL-03 isMuseQuotaPlanLabel：匹配「（免费版/专业版/…）· （每周/每月/每日）」时隐藏 plan 标签
fn is_muse_quota_plan_label(label: &str) -> bool {
  let s = label.trim();
  if s.is_empty() {
    return false;
  }
  let parts: Vec<&str> = s.split("·").map(|x| x.trim()).collect();
  if parts.len() != 2 {
    return false;
  }
  let left_ok = matches!(parts[0], "免费版" | "专业版" | "高级版" | "基础版" | "标准版" | "团队版" | "旗舰版" | "订阅版" | "赠送版" | "基础额度");
  let right_ok = matches!(parts[1], "每周" | "每月" | "每日");
  left_ok && right_ok
}

/// TL-03 quotaResetLineText：带「重置：」/「有效期：」前缀规则
fn quota_reset_line_text(raw: &str, kind: &str) -> String {
  let clean = raw.trim();
  if clean.is_empty() {
    return String::new();
  }
  let short = if kind == "plan" { compact_reset(clean) } else { clean.to_string() };
  if short.is_empty() {
    return String::new();
  }
  if short.contains("重置") || short.to_lowercase().contains("reset") {
    return format!("重置：{short}");
  }
  // 形如「1月2日 …」也按重置换算
  let b = short.as_bytes();
  if b.first().map(|c| c.is_ascii_digit()).unwrap_or(false) && short.contains('月') && short.contains('日') {
    return format!("重置：{short}");
  }
  if short.contains("有效期至") {
    return short;
  }
  if short.contains("过期") || short.contains("有效") || short.to_lowercase().contains("expire") || short.to_lowercase().contains("valid") {
    return format!("有效期：{short}");
  }
  short
}

#[derive(Default, Clone)]
struct HoverQuota {
  status: String,
  tip: String,
  plan_show: bool,
  plan_label: String,
  plan_value: String,
  plan_bar: i32,
  plan_tone: i32,
  plan_reset: String,
  extra_show: bool,
  extra_label: String,
  extra_value: String,
  extra_bar: i32,
  extra_tone: i32,
  extra_reset: String,
}

fn hover_status_label(presence: i32, acc: &Value) -> String {
  match presence {
    1 => "在线可聊".to_string(),
    2 => "偏低".to_string(),
    3 => {
      let d = acc.get("quotaDetail").filter(|v| !v.is_null());
      let lbl = d.map(|x| jstr(x, "planLabel").to_string()).unwrap_or_default();
      if lbl.contains("5小时") || lbl.contains("5h") { "已限额".to_string() } else { "已限额".to_string() }
    }
    4 => "需重登".to_string(),
    _ => "待检测".to_string(),
  }
}

/// TL-03 + UI-21：额度块模型（plan / extra: showLabel, label, barPct, value, resetLine, tone）
fn build_hover_quota(acc: &Value, presence: i32) -> HoverQuota {
  let mut hq = HoverQuota::default();
  hq.status = hover_status_label(presence, acc);
  if presence == 4 {
    return hq;
  }
  let auth = jstr(acc, "authState");
  let quota_text = jstr(acc, "quotaText").trim().to_string();
  let quota_pct = acc.get("quotaPercent").and_then(Value::as_f64);
  let detail = acc.get("quotaDetail").filter(|v| !v.is_null());
  let tone_of = |p: i32| -> i32 { if p == 3 { 2 } else if p == 2 { 1 } else { 0 } };
  if let Some(d) = detail {
    let plan_used = d.get("planUsedPercent").and_then(Value::as_f64);
    let plan_label = jstr(d, "planLabel").to_string();
    let plan_sub = jstr(d, "planSubtext").to_string();
    let plan_val = jstr(d, "planValue").to_string();
    let extra_label = jstr(d, "extraLabel").to_string();
    let extra_sub = jstr(d, "extraSubtext").to_string();
    let extra_val = jstr(d, "extraValue").to_string();
    let extra_used = d.get("extraUsedPercent").and_then(Value::as_f64);
    let plan_rem = match plan_used {
      Some(u) => Some((100.0 - u).round().clamp(0.0, 100.0) as i64),
      None => quota_pct.map(|p| p.round().clamp(0.0, 100.0) as i64),
    };
    let fb_main = {
      let v = plan_val.trim();
      match v.find(|c| c == '（' || c == '(') {
        Some(i) if i > 0 => v[..i].trim().to_string(),
        _ => v.to_string(),
      }
    };
    let fb_main = if fb_main.is_empty() { quota_text.clone() } else { fb_main };
    let used_for = plan_used.or_else(|| quota_pct.map(|p| 100.0 - p));
    let plan_text = remaining_label_fb(used_for, &plan_label, &plan_sub, &fb_main);
    let plan_right = if plan_rem.is_some() {
      format!("{plan_text}{}", quota_value_numbers(&plan_val))
    } else {
      plan_text
    };
    let hide_muse = is_muse_quota_plan_label(&plan_label);
    hq.plan_show = !hide_muse && !plan_label.trim().is_empty();
    hq.plan_label = plan_label.clone();
    hq.plan_value = if presence == 3 && plan_rem == Some(0) { if plan_right.trim().is_empty() { "已限额".to_string() } else { plan_right.clone() } } else { plan_right.clone() };
    hq.plan_bar = plan_rem.map(|r| r as i32).unwrap_or(-1);
    hq.plan_tone = tone_of(presence);
    hq.plan_reset = quota_reset_line_text(&plan_sub, "plan");

    let has_extra = !extra_label.is_empty()
      || !extra_val.is_empty()
      || d.get("extraUsedPercent").map(|v| !v.is_null()).unwrap_or(false)
      || !extra_sub.is_empty();
    if has_extra {
      let extra_rem = extra_used.map(|u| (100.0 - u).round().clamp(0.0, 100.0) as i64);
      let extra_depleted = extra_rem == Some(0);
      let extra_text = {
        if let Some(rem) = extra_rem {
          let is_extra_term = {
            let l = extra_label.to_lowercase();
            l.contains("额外的使用额度") || l.contains("额外额度") || l.contains("额外") || l.contains("additional") || l.contains("top-up") || l.contains("extra")
          };
          if is_extra_term {
            let fb = extra_val.trim().trim_start_matches("余 ").trim();
            if fb.starts_with("剩余") && fb.chars().nth(2).map(|c| c.is_ascii_digit()).unwrap_or(false) {
              fb.to_string()
            } else {
              format!("额外剩余 {rem}%")
            }
          } else {
            let prefix = quota_cycle_prefix(&extra_label, &extra_sub);
            if prefix.is_empty() { format!("剩余 {rem}%") } else { format!("{prefix} {rem}%") }
          }
        } else {
          extra_val.trim().trim_start_matches("余 ").to_string()
        }
      };
      hq.extra_show = true;
      hq.extra_label = if extra_label.trim().is_empty() { "额外额度".to_string() } else { extra_label.clone() };
      hq.extra_value = extra_text;
      hq.extra_bar = extra_rem.map(|r| r as i32).unwrap_or(-1);
      hq.extra_tone = if extra_depleted { 2 } else if extra_rem.map(|r| r <= 15).unwrap_or(false) { 1 } else { 0 };
      hq.extra_reset = quota_reset_line_text(&extra_sub, "extra");
    }
    let parts: Vec<String> = [quota_text.clone(), plan_sub.clone(), extra_label.clone(), extra_sub.clone()]
      .into_iter()
      .filter(|x| !x.trim().is_empty())
      .collect();
    hq.tip = if parts.is_empty() { hq.plan_value.clone() } else { parts.join(" · ") };
    return hq;
  }
  // 无 quotaDetail：回退 quotaText / quotaPercent
  let mut value = String::new();
  if !quota_text.is_empty() {
    value = if let Some(r) = quota_text.trim_start_matches("余 ").strip_prefix("余 ") {
      format!("剩余 {r}")
    } else if quota_text.starts_with("余 ") {
      format!("剩余 {}", quota_text.trim_start_matches("余 ").trim())
    } else {
      quota_text.clone()
    };
  }
  if let Some(p) = quota_pct {
    let rem = p.round().clamp(0.0, 100.0) as i64;
    if value.is_empty() || value.contains("已用") || value.starts_with("余 ") {
      value = format!("剩余 {rem}%");
    }
    hq.plan_bar = rem as i32;
  } else {
    hq.plan_bar = -1;
  }
  if value.is_empty() && auth == "authenticated" {
    value = "在线可聊".to_string();
  }
  hq.plan_label = "额度".to_string();
  hq.plan_show = false;
  hq.plan_value = value.clone();
  hq.plan_tone = tone_of(presence);
  hq.plan_reset = String::new();
  hq.tip = value;
  hq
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

/// 状态点判定（1:1 复刻 v39.7.5 resolveAccountPresence）：
/// 0 unknown 待检测 / 1 online 在线可聊·自定义已就绪 / 2 low 额度偏低 / 3 limited 已限额 / 4 offline 需重登·异常
fn resolve_presence(snap: &Value, acc: &Value) -> i32 {
  let pid = jstr(acc, "providerId");
  let uuid = jstr(acc, "uuid");
  let page_error = snap
    .get("accountErrors")
    .and_then(Value::as_array)
    .map(|arr| {
      arr.iter().any(|e| jstr(e, "providerId") == pid && jstr(e, "uuid") == uuid && !jstr(e, "message").is_empty())
    })
    .unwrap_or(false);
  let is_custom = snap
    .get("providers")
    .and_then(Value::as_array)
    .map(|arr| {
      arr.iter().any(|p| {
        jstr(p, "id") == pid && (jb(p, "isCustom") || pid.starts_with("custom"))
      })
    })
    .unwrap_or(false);
  if is_custom {
    return if page_error { 4 } else { 1 };
  }
  let auth = jstr(acc, "authState");
  if auth == "logged_out" || page_error {
    return 4;
  }
  // quotaState：critical → limited(3)，low → low(2)
  let mut critical = false;
  let mut low = false;
  if let Some(d) = acc.get("quotaDetail").filter(|v| !v.is_null()) {
    let plan_used = d.get("planUsedPercent").and_then(Value::as_f64);
    let plan_val = jstr(d, "planValue");
    let plan_depleted = plan_used.map(|u| u >= 100.0).unwrap_or(false) || plan_val.contains("用尽") || plan_val.contains("DEPLETED");
    let plan_low = !plan_depleted && (plan_used.map(|u| u >= 85.0).unwrap_or(false) || plan_val.contains("偏低") || plan_val.contains("LOW"));
    let has_extra = !jstr(d, "extraLabel").is_empty() || !jstr(d, "extraValue").is_empty() || d.get("extraUsedPercent").map(|v| !v.is_null()).unwrap_or(false);
    let extra_used = d.get("extraUsedPercent").and_then(Value::as_f64);
    let extra_val = jstr(d, "extraValue");
    let extra_depleted = has_extra
      && (extra_used.map(|u| u >= 100.0).unwrap_or(false)
        || extra_val.contains("用尽")
        || extra_val.contains("耗尽")
        || extra_val.contains("DEPLETED"));
    let extra_low = has_extra && !extra_depleted && (extra_used.map(|u| u >= 85.0).unwrap_or(false) || extra_val.contains("偏低") || extra_val.contains("LOW"));
    let extra_label = jstr(d, "extraLabel").to_lowercase();
    let extra_is_cap = extra_label.contains('月') || extra_label.contains('周') || extra_label.contains("monthly") || extra_label.contains("weekly");
    if extra_is_cap {
      if plan_depleted || extra_depleted {
        critical = true;
      } else if plan_low || extra_low {
        low = true;
      }
    } else if plan_depleted {
      if !has_extra || extra_depleted {
        critical = true;
      } else if extra_low {
        low = true;
      }
    } else if plan_low {
      low = true;
    }
  } else {
    let pct = acc.get("quotaPercent").and_then(Value::as_f64);
    let qt = jstr(acc, "quotaText");
    if pct == Some(0.0) || qt.contains("用尽") {
      critical = true;
    } else if pct.map(|p| p <= 15.0).unwrap_or(false) || qt.contains("偏低") {
      low = true;
    }
  }
  if critical {
    return 3;
  }
  if low {
    return 2;
  }
  if auth == "authenticated" {
    return 1;
  }
  0
}

/// 侧栏账号行的额度条信息（对齐 v39.7.5 QuotaStrip / buildSidebarQuotaSummary）
struct QuotaStripInfo {
  bar: i32,   // 0..=100 进度；-1 = 不显示进度条
  tone: i32,  // 0 正常 1 低 2 已限额 3 额外
  wide: String,
  reset: String,
}

fn quota_strip_of(acc: &Value, presence: i32) -> Option<QuotaStripInfo> {
  if presence == 4 {
    return None;
  }
  let tone_of = |p: i32| -> i32 {
    if p == 3 { 2 } else if p == 2 { 1 } else { 0 }
  };
  let detail = acc.get("quotaDetail").filter(|v| !v.is_null());
  let quota_text = jstr(acc, "quotaText").trim().to_string();
  let quota_pct = acc.get("quotaPercent").and_then(Value::as_f64);
  if detail.is_none() && quota_text.is_empty() && quota_pct.is_none() {
    return None;
  }
  if let Some(d) = detail {
    let plan_used = d.get("planUsedPercent").and_then(Value::as_f64);
    let extra_used = d.get("extraUsedPercent").and_then(Value::as_f64);
    let plan_label = jstr(d, "planLabel");
    let plan_sub = jstr(d, "planSubtext");
    let extra_label = jstr(d, "extraLabel");
    let plan_rem: Option<i64> = plan_used
      .map(|u| (100.0 - u).round().clamp(0.0, 100.0) as i64)
      .or(quota_pct.map(|p| p.round().clamp(0.0, 100.0) as i64));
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
    if wide.is_empty() && reset.is_empty() {
      // 回退到 quotaText / quotaPercent
    } else {
      let rem = plan_rem;
      let limited = presence == 3;
      let tone = tone_of(presence);
      let wide_text = if limited && wide.is_empty() {
        "已限额".to_string()
      } else {
        wide
      };
      return Some(QuotaStripInfo {
        bar: rem.map(|r| r as i32).unwrap_or(-1),
        tone,
        wide: wide_text,
        reset,
      });
    }
  }
  let mut text = if !quota_text.is_empty() {
    let t = quota_text.trim_start_matches("余 ").to_string();
    if t != quota_text {
      format!("剩余 {}", t.trim_start_matches("余 "))
    } else {
      t
    }
  } else {
    String::new()
  };
  let rem = quota_pct.map(|p| p.round().clamp(0.0, 100.0) as i64);
  if text.is_empty() {
    if let Some(r) = rem {
      text = format!("剩余 {r}%");
    }
  }
  if text.is_empty() {
    return None;
  }
  let tone = tone_of(presence);
  Some(QuotaStripInfo {
    bar: rem.map(|r| r as i32).unwrap_or(-1),
    tone,
    wide: text,
    reset: String::new(),
  })
}

/// 侧栏账号行：消息预览 + 最近消息时间 + 是否告警色（离线时为红色「登录态失效，请重登」）
fn account_preview_time(snap: &Value, pid: &str, uuid: &str, auth: &str) -> (String, String, bool) {
  if auth == "logged_out" {
    return ("登录态失效，请重登".to_string(), String::new(), true);
  }
  let Some(chat) = snap_direct_chat(snap, pid, uuid) else {
    return (String::new(), String::new(), false);
  };
  let msgs = chat.get("messages").and_then(Value::as_array).cloned().unwrap_or_default();
  let last = msgs.last();
  let last_ts = msgs
    .iter()
    .map(|m| m.get("createdAtMs").and_then(Value::as_u64).unwrap_or(0))
    .max()
    .unwrap_or(0);
  let time = format_conv_time(last_ts);
  let preview = match last {
    Some(m) => {
      let content = jstr(m, "content").trim();
      let media = m.get("media").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0);
      let mut text = if !content.is_empty() {
        content.split_whitespace().collect::<Vec<_>>().join(" ")
      } else if media > 0 {
        "[附件]".to_string()
      } else {
        String::new()
      };
      if text.chars().count() > 80 {
        text = text.chars().take(80).collect::<String>() + "…";
      }
      if jstr(m, "role") == "user" {
        format!("我: {text}")
      } else {
        text
      }
    }
    None => String::new(),
  };
  (preview, time, false)
}

// ---------------------------------------------------------------------------
// 协议聊天字体（对齐 v39.7.5 src/lib/protoFont.ts 的 15 个预设 + 自定义）
// ---------------------------------------------------------------------------
const PROTO_FONT_FAMILIES: &[(&str, &str)] = &[
  ("system", "默认系统字体"),
  ("yahei", "微软雅黑"),
  ("jhenghei", "微软正黑体"),
  ("dengxian", "等线"),
  ("source", "思源/苹方黑体"),
  ("simhei", "黑体 SimHei"),
  ("simsun", "宋体 SimSun"),
  ("nsimsun", "新宋体 NSimSun"),
  ("fangsong", "仿宋 FangSong"),
  ("kaiti", "楷体 KaiTi"),
  ("segoe", "Segoe UI"),
  ("arial", "Arial / 无衬线"),
  ("georgia", "Georgia / 衬线"),
  ("times", "Times New Roman"),
  ("mono", "等宽代码风"),
  ("custom", "自定义字体…"),
];

fn proto_font_css_for(id: &str) -> String {
  match id {
    "system" => "Microsoft YaHei UI".to_string(),
    "yahei" => "Microsoft YaHei".to_string(),
    "jhenghei" => "Microsoft JhengHei".to_string(),
    "dengxian" => "DengXian".to_string(),
    "source" => "PingFang SC".to_string(),
    "simhei" => "SimHei".to_string(),
    "simsun" => "SimSun".to_string(),
    "nsimsun" => "NSimSun".to_string(),
    "fangsong" => "FangSong".to_string(),
    "kaiti" => "KaiTi".to_string(),
    "segoe" => "Segoe UI".to_string(),
    "arial" => "Arial".to_string(),
    "georgia" => "Georgia".to_string(),
    "times" => "Times New Roman".to_string(),
    "mono" => "Cascadia Mono".to_string(),
    _ => "Microsoft YaHei UI".to_string(),
  }
}

fn proto_font_size_clamped(st: &AppState) -> u8 {
  st.prefs
    .proto_font_size
    .unwrap_or(14)
    .clamp(12, 24)
}

fn proto_font_custom_name(st: &AppState) -> String {
  let raw = st.prefs.proto_font_custom.clone().unwrap_or_default();
  let cleaned: String = raw
    .chars()
    .filter(|c| !matches!(c, '"' | '\'' | '\\' | ';' | '{' | '}' | '<' | '>'))
    .collect();
  let squeezed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
  squeezed.chars().take(48).collect()
}

fn proto_font_family_id(st: &AppState) -> String {
  let id = st.prefs.proto_font_family.clone().unwrap_or_else(|| "system".to_string());
  if PROTO_FONT_FAMILIES.iter().any(|(k, _)| *k == id) {
    id
  } else {
    "system".to_string()
  }
}

/// 实际绑定到 Slint 的字体家族名（Slint 只认单个 font-family，取该预设的首选字体）
fn proto_font_family_slint(st: &AppState) -> String {
  let id = proto_font_family_id(st);
  match id.as_str() {
    "system" => "Microsoft YaHei UI".to_string(),
    "yahei" => "Microsoft YaHei".to_string(),
    "jhenghei" => "Microsoft JhengHei".to_string(),
    "dengxian" => "DengXian".to_string(),
    "source" => "PingFang SC".to_string(),
    "simhei" => "SimHei".to_string(),
    "simsun" => "SimSun".to_string(),
    "nsimsun" => "NSimSun".to_string(),
    "fangsong" => "FangSong".to_string(),
    "kaiti" => "KaiTi".to_string(),
    "segoe" => "Segoe UI".to_string(),
    "arial" => "Arial".to_string(),
    "georgia" => "Georgia".to_string(),
    "times" => "Times New Roman".to_string(),
    "mono" => "Cascadia Mono".to_string(),
    "custom" => {
      let name = proto_font_custom_name(st);
      if name.is_empty() {
        "Microsoft YaHei UI".to_string()
      } else {
        name
      }
    }
    _ => "Microsoft YaHei UI".to_string(),
  }
}

fn proto_font_family_label(st: &AppState) -> String {
  let id = proto_font_family_id(st);
  if id == "custom" {
    let name = proto_font_custom_name(st);
    return if name.is_empty() {
      "自定义字体".to_string()
    } else {
      format!("自定义：{name}")
    };
  }
  PROTO_FONT_FAMILIES
    .iter()
    .find(|(k, _)| *k == id)
    .map(|(_, label)| label.to_string())
    .unwrap_or_else(|| "默认系统字体".to_string())
}

fn local_date(ms: u64) -> (i32, u32, u32, u32, u32) {
  use chrono::{Datelike, Local, TimeZone, Timelike};
  let dt = Local
    .timestamp_millis_opt(ms as i64)
    .single()
    .unwrap_or_else(|| Local.timestamp_millis_opt(now_ms() as i64).single().unwrap());
  (dt.year(), dt.month(), dt.day(), dt.hour(), dt.minute())
}

/// V1.1.15：把核心 `get_account_proxy_latencies` 的单条结果转成侧栏延迟胶囊（文字, 色调）。
/// ok → "269ms"；fail → "超时"；direct → "直连"；pending/缺失 → None。
fn latency_pill_from_value(l: &Value) -> Option<(String, i32)> {
  match jstr(l, "status") {
    "ok" => {
      let ms = l.get("latencyMs").and_then(Value::as_u64).unwrap_or(0);
      if ms == 0 {
        None
      } else {
        let tone = if ms < 300 { 1 } else if ms < 800 { 2 } else { 3 };
        Some((format!("{ms}ms"), tone))
      }
    }
    "fail" => Some(("超时".to_string(), 3)),
    "direct" => Some(("直连".to_string(), 0)),
    _ => None,
  }
}

/// V1.1.18（B7）：协议缓存文件列表里的日期展示（本地时间 `YYYY-MM-DD HH:MM`）。
fn format_cache_date_time(ms: u64) -> String {
  if ms == 0 {
    return String::new();
  }
  use chrono::TimeZone;
  chrono::Local
    .timestamp_millis_opt(ms as i64)
    .single()
    .map(|t| t.format("%Y-%m-%d %H:%M").to_string())
    .unwrap_or_default()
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

/// Muse 内部 widget 标签 [[hatch_widget:…]] 渲染前剥离（v39.7.5 stripInternalWidgetTags）
fn strip_internal_widget_tags(raw: &str) -> String {
  let mut out = String::with_capacity(raw.len());
  let mut rest = raw;
  loop {
    let Some(start) = rest.find("[[hatch_widget") else {
      out.push_str(rest);
      break;
    };
    out.push_str(&rest[..start]);
    let after = &rest[start..];
    if let Some(end) = after.find("]]") {
      rest = &after[end + 2..];
    } else {
      break;
    }
  }
  out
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
  ("mascot-sun", "小太阳", "🌞", (239, 182, 60)),
  ("mascot-rainbow", "彩虹云", "🌈", (125, 170, 255)),
  ("mascot-ghost", "小幽灵", "👻", (176, 176, 196)),
  ("mascot-panda", "熊猫", "🐼", (120, 120, 128)),
  ("mascot-fox", "小狐狸", "🦊", (232, 136, 78)),
  ("mascot-whale", "小鲸鱼", "🐳", (72, 165, 232)),
];

/// C-12 / TL-09：吉祥物 10 身形（Slint 无运行时 SVG 栅格化 → 用对应身形符号 + 自选色呈现）
fn mascot_shape_glyph(shape: i32) -> &'static str {
  match shape {
    1 => "●",
    2 => "🐱",
    3 => "🐻",
    4 => "❤️",
    5 => "🌸",
    6 => "☁️",
    7 => "⭐",
    8 => "💧",
    9 => "☀️",
    10 => "👑",
    _ => "●",
  }
}

fn parse_hex_color(s: &str) -> Option<(u8, u8, u8)> {
  let h = s.trim().strip_prefix('#')?;
  let full = if h.len() == 3 {
    h.chars().flat_map(|c| [c, c]).collect::<String>()
  } else if h.len() >= 6 {
    h[..6].to_string()
  } else {
    return None;
  };
  let r = u8::from_str_radix(&full[0..2], 16).ok()?;
  let g = u8::from_str_radix(&full[2..4], 16).ok()?;
  let b = u8::from_str_radix(&full[4..6], 16).ok()?;
  Some((r, g, b))
}

/// TL-09 parseCueCharacterIcon：解析 Cue 官方 ICON_TYPE_CHARACTER 的 URLSearchParams（background/bg、shape、face）
fn parse_cue_character_icon(icon: &str) -> Option<(String, i32, i32)> {
  let raw = icon.trim();
  if raw.is_empty() || raw.starts_with("http://") || raw.starts_with("https://") {
    return None;
  }
  let query = if raw.contains('=') { raw } else { "" };
  let mut bg = String::new();
  let mut shape = 0i32;
  let mut face = 0i32;
  let mut has_shape = false;
  let mut has_face = false;
  for kv in query.split('&') {
    if let Some((k, v)) = kv.split_once('=') {
      let val = v.trim();
      match k.trim() {
        "background" | "bg" => if bg.is_empty() { bg = val.to_string(); },
        "shape" => {
          has_shape = true;
          let digits: String = val.chars().filter(|c| c.is_ascii_digit()).collect();
          shape = digits.parse::<i32>().unwrap_or(1);
        }
        "face" => {
          has_face = true;
          let digits: String = val.chars().filter(|c| c.is_ascii_digit()).collect();
          face = digits.parse::<i32>().unwrap_or(1);
        }
        _ => {}
      }
    }
  }
  if bg.is_empty() && !has_shape && !has_face {
    return None;
  }
  let color = if parse_hex_color(&bg).is_some() { bg } else { "#8c8c8c".to_string() };
  let shape = if (1..=10).contains(&shape) { shape } else { 1 };
  let face = if (1..=10).contains(&face) { face } else { 1 };
  Some((color, shape, face))
}

fn resolve_cue_avatar_full(
  avatars: &HashMap<String, String>,
  agent_uid: &str,
  agent_name: &str,
  official: Option<&Value>,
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
  // TL-09 mascot:color:shape:face（DIY 吉祥物组合）
  if let Some(rest) = pref.strip_prefix("mascot:") {
    let parts: Vec<&str> = rest.split(':').collect();
    if parts.len() == 3 {
      if let Some((r, g, b)) = parse_hex_color(parts[0]) {
        if let (Ok(sh), Ok(_fa)) = (parts[1].parse::<i32>(), parts[2].parse::<i32>()) {
          if (1..=10).contains(&sh) {
            return (mascot_shape_glyph(sh).to_string(), slint::Color::from_rgb_u8(r, g, b));
          }
        }
      }
    }
  }
  if let Some(rest) = pref.strip_prefix("img:") {
    let raw = rest.trim();
    if raw.starts_with("data:image/svg+xml") || raw.starts_with("data:image/svg") {
      // 无法运行时栅格化 SVG：回退首字母，不阻塞
    } else if let Some(slot) = cue_img_slot_for(raw) {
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
  // TL-09 官方图标：ICON_TYPE_CHARACTER（解析 background/shape/face） / ICON_TYPE_URL / avatarUrl
  if let Some(ag) = official {
    let icon_type = jstr(ag, "iconType").trim().to_uppercase();
    let icon_raw = ag.get("icon").and_then(Value::as_str).unwrap_or("").trim();
    if icon_type == "ICON_TYPE_CHARACTER" {
      if let Some((bg, shape, _face)) = parse_cue_character_icon(icon_raw) {
        let (r, g, b) = parse_hex_color(&bg).unwrap_or((140, 140, 140));
        return (mascot_shape_glyph(shape).to_string(), slint::Color::from_rgb_u8(r, g, b));
      }
    }
    // V1.1.21（第 2 项）：头像 data: URL 已在快照里落盘成 cue-avatar-cache 本地路径（不再携带大块 base64）
    let icon_is_local = !icon_raw.is_empty() && Path::new(icon_raw).is_file();
    if icon_type == "ICON_TYPE_URL" && (icon_raw.starts_with("http://") || icon_raw.starts_with("https://") || icon_is_local) {
      if let Some(slot) = cue_img_slot_for(icon_raw) {
        return (format!("@img{slot}"), slint::Color::from_rgb_u8(96, 96, 110));
      }
    }
    let avatar_url = ag.get("avatarUrl").and_then(Value::as_str).unwrap_or("").trim();
    let avatar_is_local = !avatar_url.is_empty() && Path::new(avatar_url).is_file();
    if avatar_is_local
      || ((avatar_url.starts_with("http://") || avatar_url.starts_with("https://") || avatar_url.starts_with("data:image/"))
        && !avatar_url.starts_with("data:image/svg"))
    {
      if let Some(slot) = cue_img_slot_for(avatar_url) {
        return (format!("@img{slot}"), slint::Color::from_rgb_u8(96, 96, 110));
      }
    }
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

fn resolve_cue_avatar(
  avatars: &HashMap<String, String>,
  agent_uid: &str,
  agent_name: &str,
) -> (String, slint::Color) {
  resolve_cue_avatar_full(avatars, agent_uid, agent_name, None)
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
  // V1.1.10：邮箱账号槽位 "m:<mailId>"（与 AI 账号同权进入 1/2/4 分屏舞台）
  if let Some(mid) = key.strip_prefix("m:") {
    return ('m', mid.to_string(), String::new());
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
  let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
  st.toast = Some((msg.to_string(), Instant::now()));
}

/// V1.1.18（E17）：已持有 state 锁时设置 toast —— 绝不再重入 `toast_on_ui`（std::Mutex 不可重入会死锁）。
fn toast_locked(st: &mut AppState, msg: &str) {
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
pub fn apply_snapshot(ctx: &Arc<AppCtx>, mut snap: Value) {
  // V1.1.21（第 2 项）：接收端先再兜底瘦身（只改内存副本）—— 所有协议 + 群聊只保留最近 36 条，
  // 内联 data: 图片 / base64 附件与头像统一落盘 slint-media-cache，不动数据库 / 导出 / 同步。
  sanitize_snapshot_payload(&mut snap);
  let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
  let version = snap.get("stateVersion").and_then(Value::as_u64).unwrap_or(0);
  if version != 0 && version < st.version {
    return;
  }
  st.version = version;
  let platform = jstr(&snap, "platform").to_string();
  // 计算未读 / 已读
  // ---- 未读状态机（对齐 v39.7.5 store.ts:585-680）----
  // 首次快照只建基线不计数；之后仅当某会话最新 assistant 时间戳增大时 +1（不计我方消息）；
  // 正在查看的会话（激活槽）不计并清零；未读落盘到 native-ui-prefs（相当于 maam_unread_counts_v2）。
  let mut unread: HashMap<String, i32> = HashMap::new();
  let active_conv_key: Option<String> = st
    .slots
    .get(st.active_slot.clamp(0, 3) as usize)
    .and_then(|k| k.as_ref())
    .and_then(|k| slot_to_conv_key(&st, &snap, k));
  let open_conv_keys: HashSet<String> = st
    .slots
    .iter()
    .flatten()
    .filter_map(|k| slot_to_conv_key(&st, &snap, k))
    .collect();
  let mut read_add: Vec<String> = Vec::new();
  let first_init = !st.unread_init;
  let prev_unread = st.unread.clone();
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
      let last_asst_ts = msgs
        .iter()
        .filter(|m| jstr(m, "role") == "assistant")
        .map(|m| m.get("createdAtMs").and_then(Value::as_u64).unwrap_or(0))
        .max()
        .unwrap_or(0);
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
      } else if first_init {
        if last_ts > seen {
          st.last_seen.insert(conv_key.clone(), last_ts);
        }
        if let Some(n) = prev_unread.get(&conv_key) {
          if *n > 0 {
            unread.insert(conv_key.clone(), *n);
          }
        }
      } else if last_asst_ts > seen {
        let n = prev_unread.get(&conv_key).copied().unwrap_or(0) + 1;
        unread.insert(conv_key.clone(), n.min(99));
        st.last_seen.insert(conv_key.clone(), last_ts.max(last_asst_ts));
      } else if let Some(n) = prev_unread.get(&conv_key) {
        if *n > 0 {
          unread.insert(conv_key.clone(), *n);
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
      let last_asst_ts = msgs
        .iter()
        .filter(|m| jstr(m, "role") == "assistant")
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
      } else if first_init {
        if last_ts > seen {
          st.last_seen.insert(conv_key.clone(), last_ts);
        }
        if let Some(n) = prev_unread.get(&conv_key) {
          if *n > 0 {
            unread.insert(conv_key.clone(), *n);
          }
        }
      } else if last_asst_ts > seen {
        let n = prev_unread.get(&conv_key).copied().unwrap_or(0) + 1;
        unread.insert(conv_key.clone(), n.min(99));
        st.last_seen.insert(conv_key.clone(), last_ts.max(last_asst_ts));
      } else if let Some(n) = prev_unread.get(&conv_key) {
        if *n > 0 {
          unread.insert(conv_key.clone(), *n);
        }
      }
    }
  }
  // 正在查看的会话：不计并清零
  if let Some(ak) = &active_conv_key {
    unread.remove(ak);
  }
  st.unread_init = true;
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
  // C-12 / TL-18：Cue 标签页同步（过滤不存在的 uid、同步 name/isChannel、确保 active 在 tabs 中并写回）
  if let Some(accounts) = snap.get("accounts").and_then(Value::as_array) {
    for acc in accounts {
      if jstr(acc, "providerId") != "cue" {
        continue;
      }
      let uuid = jstr(acc, "uuid").to_string();
      let key = format!("cue:{uuid}");
      let agents = acc.get("cueAgents").and_then(Value::as_array).cloned().unwrap_or_default();
      let active_uid = acc.get("activeCueAgentUid").and_then(Value::as_str).unwrap_or("").to_string();
      let active_prof = agents
        .iter()
        .find(|a| jstr(a, "agentUid") == active_uid)
        .or_else(|| agents.iter().find(|a| !jb(a, "isChannel")))
        .or_else(|| agents.first())
        .cloned();
      let prev = st.prefs.cue_tabs.get(&key).cloned().unwrap_or_default();
      let mut next: Vec<CueTab> = Vec::new();
      for t in prev {
        if let Some(live) = agents.iter().find(|a| jstr(a, "agentUid") == t.uid) {
          let nm = jstr(live, "name").to_string();
          let ch = jb(live, "isChannel");
          if !next.iter().any(|x| x.uid == t.uid) {
            next.push(CueTab { uid: t.uid.clone(), name: if nm.is_empty() { t.name.clone() } else { nm }, channel: ch });
          }
        }
      }
      if let Some(ap) = active_prof {
        let auid = jstr(&ap, "agentUid").to_string();
        if !auid.is_empty() && !next.iter().any(|x| x.uid == auid) {
          next.push(CueTab { uid: auid, name: jstr(&ap, "name").to_string(), channel: jb(&ap, "isChannel") });
        }
      }
      let old = st.prefs.cue_tabs.get(&key);
      let changed = old.map(|v| v.len()).unwrap_or(0) != next.len()
        || next.iter().enumerate().any(|(i, t)| {
          old.and_then(|v| v.get(i)).map(|o| o.uid != t.uid || o.name != t.name || o.channel != t.channel).unwrap_or(true)
        });
      if changed {
        st.prefs.cue_tabs.insert(key, next);
        st.prefs_dirty = true;
      }
    }
  }
  // V1.1.21（第 2 项）：改用零序列化轻量估算，彻底砍掉每次记账都 serde_json::to_vec(&snap) 白复印 73.6 MB；
  // 启动后只打 1 次「顶层各字段字节分布」清单到 click.log（snap-ledger）。
  let (est_kb, top_keys) = snapshot_size_summary(&snap);
  st.snapshot_est_kb = est_kb;
  st.snapshot_top_keys = top_keys.clone();
  st.snapshot = Some(snap);
  {
    use std::sync::atomic::{AtomicBool, Ordering as AOrd};
    static SNAP_LEDGER_ONCE: AtomicBool = AtomicBool::new(false);
    if !SNAP_LEDGER_ONCE.swap(true, AOrd::SeqCst) {
      click_log("snap-ledger", &format!("snapshot_kb={est_kb} top_keys={top_keys}"));
    }
  }
  // V1.1.1：快照里已不在 sending/streaming/queued 的消息（落盘 Done / 报错 / 停止）立即清掉对应流式缓存
  prune_done_streams(&mut st);
  let _ = platform;
  st.prefs_dirty = true;
}

fn conv_key_of_slot_key(slot_key: &str) -> String {
  let (kind, a, b) = split_slot_key(slot_key);
  match kind {
    'a' => format!("direct:{a}:{b}"),
    'g' => format!("group:{a}"),
    _ => slot_key.to_string(),
  }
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
    // V1.1.20（第 6 项）：头像右下角平台角标 provider key
    platform: SharedString::default(),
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
    last_error: SharedString::default(),
    last_error_brief: SharedString::default(),
    busy: false,
    sync_busy: false,
    has_topic: false,
    topic_title: SharedString::default(),
    cue_agent_uid: SharedString::default(),
    cue_agent_name: SharedString::default(),
    cue_agent_is_channel: false,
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
    selected: false,
    can_pick: false,
    wait_state: SharedString::default(),
  }
}

/// TL-01 detectProxyCountry：31 条国家/地区匹配（对齐 lib/format.ts:112-155）
fn detect_proxy_country(text: &str) -> &'static str {
  let up = text.to_uppercase();
  let has = |kw: &str| up.contains(kw);
  let code = |c: &str| -> bool {
    let b = up.as_bytes();
    let cb = c.as_bytes();
    let mut i = 0;
    while i + cb.len() <= b.len() {
      if &b[i..i + cb.len()] == cb {
        let prev_ok = i == 0 || !b[i - 1].is_ascii_uppercase();
        let next_ok = i + cb.len() == b.len() || !b[i + cb.len()].is_ascii_uppercase();
        if prev_ok && next_ok {
          return true;
        }
      }
      i += 1;
    }
    false
  };
  let rules: &[(&str, &dyn Fn() -> bool)] = &[
    ("香港", &|| has("香港") || has("HONGKONG") || has("HONG KONG") || code("HK")),
    ("台湾", &|| has("台湾") || has("台灣") || has("TAIWAN") || code("TW") || has("台北")),
    ("澳门", &|| has("澳门") || has("澳門") || has("MACAU") || code("MO")),
    ("日本", &|| has("日本") || has("JAPAN") || code("JP") || has("东京") || has("大阪") || has("TOKYO") || has("OSAKA")),
    ("新加坡", &|| has("新加坡") || has("狮城") || has("SINGAPORE") || code("SG")),
    ("韩国", &|| has("韩国") || has("韓國") || has("KOREA") || code("KR") || has("首尔") || has("SEOUL")),
    ("美国", &|| has("美国") || has("美國") || has("UNITEDSTATES") || has("UNITED STATES") || code("US") || has("USA") || has("洛杉矶") || has("圣何塞") || has("硅谷") || has("纽约") || has("西雅图") || has("达拉斯") || has("芝加哥") || has("LOSANGELES") || has("LOS ANGELES") || has("SANJOSE") || has("SAN JOSE") || has("SEATTLE") || has("NEWYORK") || has("NEW YORK") || has("DALLAS") || has("CHICAGO")),
    ("英国", &|| has("英国") || has("英國") || has("BRITAIN") || has("ENGLAND") || code("UK") || code("GB") || has("伦敦") || has("LONDON")),
    ("德国", &|| has("德国") || has("德國") || has("GERMANY") || code("DE") || has("法兰克福") || has("FRANKFURT")),
    ("法国", &|| has("法国") || has("法國") || has("FRANCE") || code("FR") || has("巴黎") || has("PARIS")),
    ("荷兰", &|| has("荷兰") || has("荷蘭") || has("NETHERLANDS") || code("NL") || has("阿姆斯特丹")),
    ("加拿大", &|| has("加拿大") || has("CANADA") || code("CA") || has("多伦多") || has("温哥华") || has("TORONTO") || has("VANCOUVER")),
    ("澳大利亚", &|| has("澳大利亚") || has("澳洲") || has("AUSTRALIA") || code("AU") || has("悉尼") || has("SYDNEY")),
    ("俄罗斯", &|| has("俄罗斯") || has("俄羅斯") || has("RUSSIA") || code("RU") || has("莫斯科")),
    ("印度", &|| has("印度") || has("INDIA") || code("IN") || has("孟买") || has("MUMBAI")),
    ("土耳其", &|| has("土耳其") || has("TURKEY") || code("TR") || has("伊斯坦布尔")),
    ("迪拜", &|| has("迪拜") || has("DUBAI") || code("AE") || has("阿联酋")),
    ("马来西亚", &|| has("马来西亚") || has("馬來西亞") || has("MALAYSIA") || code("MY")),
    ("泰国", &|| has("泰国") || has("泰國") || has("THAILAND") || code("TH") || has("曼谷")),
    ("越南", &|| has("越南") || has("VIETNAM") || code("VN")),
    ("菲律宾", &|| has("菲律宾") || has("PHILIPPINES") || code("PH")),
    ("印尼", &|| has("印尼") || has("印度尼西亚") || has("INDONESIA") || code("ID")),
    ("巴西", &|| has("巴西") || has("BRAZIL") || code("BR")),
    ("阿根廷", &|| has("阿根廷") || has("ARGENTINA") || code("AR")),
    ("南非", &|| has("南非") || has("SOUTHAFRICA") || has("SOUTH AFRICA") || code("ZA")),
    ("瑞士", &|| has("瑞士") || has("SWITZERLAND") || code("CH")),
    ("瑞典", &|| has("瑞典") || has("SWEDEN") || code("SE")),
    ("波兰", &|| has("波兰") || has("POLAND") || code("PL")),
    ("意大利", &|| has("意大利") || has("ITALY") || code("IT")),
    ("西班牙", &|| has("西班牙") || has("SPAIN") || code("ES")),
    ("新西兰", &|| has("新西兰") || has("NEWZEALAND") || has("NEW ZEALAND") || code("NZ")),
    ("墨西哥", &|| has("墨西哥") || has("MEXICO") || code("MX")),
    ("中国", &|| has("中国") || has("中國") || has("CHINA") || has("回国") || code("CN")),
  ];
  for (name, f) in rules {
    if f() {
      return name;
    }
  }
  ""
}

/// TL-01 shortRoutePillLabel：顶栏路由短标签（对齐 lib/format.ts:157-177）
fn short_route_pill_label(label: &str, index_fallback: Option<usize>) -> String {
  let raw = label.trim();
  if raw.is_empty() {
    return String::new();
  }
  if raw == "独立代理" || raw == "直连" {
    return raw.to_string();
  }
  let mut node_name = String::new();
  if let Some(pos) = raw.rfind(" · ") {
    node_name = raw[pos + " · ".len()..].trim().to_string();
  }
  node_name = node_name.split('|').next().unwrap_or("").trim().to_string();
  if node_name.is_empty() {
    let pool = raw.trim_start_matches("代理池:").trim_start_matches("代理池：").trim();
    if pool.is_empty() {
      return "直连".to_string();
    }
    let cut: String = pool.chars().take(8).collect();
    return if pool.chars().count() > 8 { format!("{cut}…") } else { cut };
  }
  let country = detect_proxy_country(&node_name);
  let mut num_str = String::new();
  // 取节点名中最后一段 1-3 位数字
  let bytes: Vec<char> = node_name.chars().collect();
  let mut end = bytes.len();
  while end > 0 && !bytes[end - 1].is_ascii_digit() {
    end -= 1;
  }
  if end > 0 {
    let mut start = end;
    while start > 0 && bytes[start - 1].is_ascii_digit() && end - start < 6 {
      start -= 1;
    }
    if end - start >= 1 && end - start <= 3 {
      let digits: String = bytes[start..end].iter().collect();
      if let Ok(n) = digits.parse::<u32>() {
        if n > 0 {
          num_str = if n < 100 { format!("{n:02}") } else { format!("{n}") };
        }
      }
    }
  }
  if num_str.is_empty() {
    if let Some(idx) = index_fallback {
      if idx > 0 {
        num_str = if idx < 100 { format!("{idx:02}") } else { format!("{idx}") };
      }
    }
  }
  if !country.is_empty() {
    return if num_str.is_empty() { country.to_string() } else { format!("{country} {num_str}") };
  }
  if !num_str.is_empty() {
    return num_str;
  }
  let cut: String = node_name.chars().take(10).collect();
  if node_name.chars().count() > 10 {
    format!("{cut}…")
  } else {
    cut
  }
}

/// V1.1.12：邮箱顶栏代理胶囊——按代理池当前选中节点显示具体节点短名（如「日本 01」）+ 最近一次测速延迟（能取到时）
fn mail_proxy_pill_label(st: &AppState, snap: &Value, acc: &mailbox::MailAccount) -> String {
  let mut label = if acc.proxy_mode == "pool" && !acc.pool_id.trim().is_empty() {
    let pool_id = acc.pool_id.trim();
    let node_id = acc.pool_node.trim();
    let pool = snap
      .get("proxyPools")
      .and_then(Value::as_array)
      .and_then(|arr| arr.iter().find(|p| jstr(p, "id") == pool_id));
    let pool_name = pool.map(|p| jstr(p, "name").to_string()).unwrap_or_else(|| "代理池".to_string());
    let mut node_label = if let Some(raw) = node_id.strip_prefix("manual:") {
      // 手工节点：只显示 host:port
      url::Url::parse(raw)
        .ok()
        .and_then(|u| u.host_str().map(|h| format!("{}{}", h, u.port().map(|p| format!(":{p}")).unwrap_or_default())))
        .unwrap_or_else(|| pool_name.chars().take(8).collect())
    } else if !node_id.is_empty() {
      let node_name = pool
        .and_then(|p| p.get("subscriptionNodes").and_then(Value::as_array))
        .and_then(|arr| arr.iter().find(|n| jstr(n, "id") == node_id))
        .map(|n| jstr(n, "name").to_string());
      match node_name {
        Some(n) if !n.trim().is_empty() => short_route_pill_label(&format!("{pool_name} · {n}"), Some(1)),
        _ => pool_name.chars().take(8).collect(),
      }
    } else {
      // 自动轮询：取池内第一/代表节点短名做提示
      let first_name = pool
        .and_then(|p| p.get("subscriptionNodes").and_then(Value::as_array))
        .and_then(|arr| arr.iter().find(|n| jb(n, "enabled")).or_else(|| arr.first()))
        .map(|n| jstr(n, "name").to_string())
        .filter(|s| !s.trim().is_empty());
      match first_name {
        Some(n) => short_route_pill_label(&format!("{pool_name} · {n}"), Some(1)),
        None => pool_name.chars().take(8).collect(),
      }
    };
    if let Some(ms) = st
      .pool_node_latency
      .get(&format!("{}:{}", pool_id, node_id))
      .or_else(|| st.pool_node_latency.get(&format!("mail:{}", acc.id)))
    {
      node_label = format!("{} / {}ms", node_label, ms);
    }
    node_label
  } else if acc.proxy_url.trim().is_empty() {
    "直连".to_string()
  } else {
    let mut s = "独立代理".to_string();
    if let Some(ms) = st.pool_node_latency.get(&format!("mail:{}", acc.id)) {
      s = format!("{} / {}ms", s, ms);
    }
    s
  };
  if label.trim().is_empty() {
    label = "直连".to_string();
  }
  label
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
        let short_n: String = n.split('|').next().unwrap_or(&n).chars().take(10).collect();
        return format!("{pool_name} · {short_n}");
      }
    }
    // TL-01 短标签：池名截 8 字
    return pool_name.chars().take(8).collect();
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

/// V1.1.18（第 14 项）：顶部红条只显示 1–2 行简洁中文；长串 login.live.com OAuth URL 等细节绝不刷屏，只留在「复制报错」。
fn concise_mail_error(full: &str) -> String {
  let f = full.trim();
  if f.is_empty() {
    return String::new();
  }
  if f.contains("尚未就绪") || f.contains("转发端口未启动") || f.contains("sing-box") {
    return "代理节点尚未就绪，正在静默重试…".to_string();
  }
  if f.contains("login.live.com") || f.contains("login.microsoftonline.com") || f.contains("oauth20") || f.contains("OWA 会话令牌") || f.contains("OAuth") || f.contains("MSAL") {
    return "Outlook 登录态已过期：请切到网页模式打开一次该邮箱保持登录后重试".to_string();
  }
  if f.contains("HTTP 401") || f.contains("HTTP 403") || f.contains("HTTP 440") {
    return "Outlook 拒绝了当前登录态：请切到网页模式重新打开该邮箱后重试".to_string();
  }
  if f.contains("请求失败") || f.contains("error sending request") || f.contains("timed out") || f.contains("timeout") {
    return "网络连接不稳定，请求失败，请稍后点刷新重试".to_string();
  }
  let first = f.lines().next().unwrap_or(f);
  let cleaned = strip_urls_in_text(first);
  let s: String = cleaned.trim().chars().take(68).collect();
  if s.chars().count() < cleaned.trim().chars().count() {
    format!("{}…", s)
  } else {
    s
  }
}

fn strip_urls_in_text(s: &str) -> String {
  let mut out = String::new();
  let mut rest = s;
  loop {
    let lower = rest.to_ascii_lowercase();
    let Some(pos) = lower.find("http") else {
      out.push_str(rest);
      break;
    };
    out.push_str(&rest[..pos]);
    let after = &rest[pos..];
    if after.starts_with("http://") || after.starts_with("https://") {
      out.push('…');
      let end = after.find(|c: char| c.is_whitespace()).unwrap_or(after.len());
      rest = &after[end..];
    } else {
      out.push_str(&after[..4]);
      rest = &after[4..];
    }
  }
  out
}

fn build_slot_item(g: &BuildCtx, i: usize) -> SlotItem {
  let mut item = slot_item_default(i as i32);
  item.selected = g.state.split_selected[i];
  item.can_pick = g.state.layout_mode > 1;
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
  item.sync_busy = g.state.pull_busy[i];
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
      item.platform = SharedString::from("group");
      item.initial = SharedString::from(initial_of(&name));
      item.avatar_color = group_color(&gid);
      item.presence_tone = 1;
      item.members_count = group.get("members").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0) as i32;
      item.workflow_label = SharedString::from(workflow_label_zh(jstr(group, "workflowMode")));
      item.cue_agent_uid = SharedString::from(gid.clone());
    }
    'a' => {
      let (pid, uuid) = (a, b);
      let Some(acc) = snap_account(g.snap, &pid, &uuid) else {
        return slot_item_default(i as i32);
      };
      let platform = jstr(g.snap, "platform");
      let base_native = uses_native_direct_stage(acc, platform);
      // shouldShowWebStatusCard（对齐 Stage.tsx:68-80）：协议登录平台在未登录 / presence=offline 时显示状态卡而非聊天
      let auth_state_here = jstr(acc, "authState");
      let presence_here = resolve_presence(g.snap, acc);
      let protocol_login_platform = matches!(pid.as_str(), "cue" | "dot" | "gemini" | "hark" | "muse" | "xiaodou" | "pickle");
      let show_wsc = if protocol_login_platform {
        auth_state_here != "authenticated" || presence_here == 4
      } else {
        true
      };
      let native = base_native && !show_wsc;
      item.kind = if native { 1 } else { 3 };
      // IX-12 / IX-13：等待授权阶段（AuthWaitStage）与 Pickle 等待邀请卡（PickleWaitCard）
      if platform == "windows" {
        let wait_key = match pid.as_str() {
          "cue" => "cueBrowserWaitingUuid",
          "hark" => "harkBrowserWaitingUuid",
          "dot" => "dotBrowserWaitingUuid",
          "gemini" => "geminiBrowserWaitingUuid",
          "pickle" => "pickleBrowserWaitingUuid",
          _ => "",
        };
        if !wait_key.is_empty() && jstr(g.snap, wait_key) == uuid {
          item.kind = 4;
        }
      }
      if pid == "pickle" {
        let ws = acc.get("pickleWaitState").and_then(Value::as_str).unwrap_or("").trim().to_string();
        if !ws.is_empty() {
          item.wait_state = SharedString::from(ws.clone());
          if item.kind != 4 {
            item.kind = 5;
          }
        }
      }
      item.title = SharedString::from(alias_of(acc));
      item.provider = SharedString::from(provider_short(g.snap, &pid));
      item.platform = SharedString::from(pid.clone());
      item.initial = SharedString::from(initial_of(&alias_of(acc)));
      item.avatar_color = avatar_color(&pid);
      if pid == "dot" {
        item.avatar_glyph = SharedString::from("@dot");
      }
      item.presence_tone = presence_of(acc);
      item.supports_mode = supports_lightweight_mode(acc, platform);
      item.mode = SharedString::from(if native { "协议" } else { "网页" });
      item.is_cue = pid == "cue";
      item.auth_offline = jstr(acc, "authState") == "logged_out";
      item.is_auth_window_provider = matches!(pid.as_str(), "cue" | "dot" | "gemini" | "pickle");
      let (_, pill) = quota_line(acc, jstr(acc, "authState"));
      // IX-33：已限额（presence=3）时顶栏胶囊改为可点的「已限额 · 智能切号」
      item.quota = SharedString::from(if presence_here == 3 && pill != "" { format!("已限额 · 智能切号") } else { pill });
      item.node = SharedString::from(short_route_pill_label(&route_label(g.snap, acc), None));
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
            item.cue_agent_is_channel = jb(a, "isChannel");
            let (glyph, color) = resolve_cue_avatar_full(&g.state.prefs.cue_avatars, jstr(a, "agentUid"), jstr(a, "name"), Some(a));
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
    // V1.1.10：邮箱槽位（与 AI 账号同权进入 1/2/4 分屏舞台，支持 协议 | 网页 切换）
    'm' => {
      let mid = a;
      let Some(acc) = g.state.mail_accounts.iter().find(|x| x.id == mid) else {
        return slot_item_default(i as i32);
      };
      let label = if acc.alias.trim().is_empty() {
        if acc.email.trim().is_empty() {
          format!("{} 邮箱", mail_provider_label(&acc.provider))
        } else {
          acc.email.clone()
        }
      } else {
        acc.alias.clone()
      };
      let unread = if acc.id == g.state.mail_active && !g.state.mail_summaries.is_empty() {
        g.state.mail_summaries.iter().filter(|m| m.unread && m.folder != "sent").count() as i32
      } else {
        acc.unread
      };
      let mode = g.state.mail_modes.get(&mid).cloned().unwrap_or_else(|| "协议".to_string());
      let pv = acc.provider.to_ascii_lowercase();
      let mail_kind_key = if pv == "gmail" || pv == "google" {
        "gmail"
      } else if pv == "outlook" || pv == "hotmail" || pv == "office365" {
        "outlook"
      } else {
        "mail"
      };
      item.kind = 6;
      item.title = SharedString::from(label.clone());
      item.provider = SharedString::from(mail_provider_label(&acc.provider));
      item.platform = SharedString::from(mail_kind_key);
      item.initial = SharedString::from(initial_of(&label));
      item.avatar_color = avatar_color(mail_kind_key);
      // V1.1.11：顶栏头像改官方 Outlook / Gmail 商标图标（不再灰底字母 O）
      item.avatar_glyph = SharedString::from(if mail_kind_key == "gmail" {
        "@gmail"
      } else if mail_kind_key == "outlook" {
        "@outlook"
      } else {
        ""
      });
      // 与 AI 账号 presence 同口径：1 在线绿 / 4 异常红 / 0 待登录灰
      item.presence_tone = if acc.connected && acc.last_error.is_empty() {
        1
      } else if !acc.last_error.is_empty() {
        4
      } else {
        0
      };
      // V1.1.14：完整报错透传给 MailPage 顶部报错条
      item.last_error = SharedString::from(acc.last_error.clone());
      // V1.1.18（第 14 项）：顶部红条只显示 1–2 行简洁中文，完整信息留「复制报错」
      item.last_error_brief = SharedString::from(concise_mail_error(&acc.last_error));
      item.supports_mode = true;
      item.mode = SharedString::from(if mode == "网页" { "网页" } else { "协议" });
      let proxy_empty = acc.proxy_url.trim().is_empty();
      // V1.1.12：代理胶囊不再只写「代理池」——显示当前选中具体节点名 + 延迟（如「日本 01 / 241ms」）
      let _ = unread;
      item.node = SharedString::from(mail_proxy_pill_label(g.state, g.snap, acc));
      // V1.1.12：邮箱不显示「周剩」额度胶囊（未读用其它角标），保持与 AI 账号顶栏其余元素对齐
      item.quota = SharedString::default();
      item.fp_running = mailbox::is_web_window_running(&acc.id);
      item.fp_seed = SharedString::from(if acc.fp_seed > 0 {
        format!("FP #{}", acc.fp_seed)
      } else {
        String::new()
      });
      item.fp_status = SharedString::from(if item.fp_running {
        "浏览器窗口运行中".to_string()
      } else if mode == "网页" {
        "已在独立指纹浏览器打开网页登录页".to_string()
      } else {
        "浏览器窗口已休眠".to_string()
      });
      item.fp_proxy = SharedString::from(if acc.proxy_mode == "pool" && !acc.pool_id.trim().is_empty() {
        "代理池（跟随所选节点）".to_string()
      } else if proxy_empty {
        "直连".to_string()
      } else {
        acc.proxy_url.clone()
      });
      item.fp_timezone = SharedString::from(acc.timezone.clone());
      item.fp_lang = SharedString::from(match acc.lang.trim() {
        "" | "system" => "跟随系统".to_string(),
        "proxy" => "跟随代理".to_string(),
        other => other.to_string(),
      });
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

/// IX-03 账号搜索匹配范围：alias / provider.name / shortName / proxyUrl（小写包含）
fn account_matches_query(snap: &Value, acc: &Value, q: &str) -> bool {
  if q.is_empty() {
    return true;
  }
  let alias = alias_of(acc).to_lowercase();
  let pid = jstr(acc, "providerId");
  let mut pname = String::new();
  let mut pshort = String::new();
  if let Some(provs) = snap.get("providers").and_then(Value::as_array) {
    if let Some(p) = provs.iter().find(|p| jstr(p, "id") == pid) {
      pname = jstr(p, "name").to_lowercase();
      pshort = jstr(p, "shortName").to_lowercase();
    }
  }
  let proxy = jstr(acc, "proxyUrl").to_lowercase();
  alias.contains(q) || pname.contains(q) || pshort.contains(q) || proxy.contains(q)
}

fn build_rows(g: &BuildCtx) -> Vec<RowItem> {
  let snap = g.snap;
  let mut rows: Vec<RowItem> = Vec::new();
  let q = g.state.search.trim().to_lowercase();
  let rail = g.state.rail;
  let platform = jstr(snap, "platform").to_string();
  let opened_keys: HashSet<String> = g.state.slots.iter().flatten().cloned().collect();
  let active_key = g.state.slots[g.state.active_slot].clone().unwrap_or_default();

  // V1.1.15：每个邮箱账号「最新一封真实邮件的时间」——当前激活账号取内存里的 summaries，其余读本地缓存；
  // 没有真实邮件时间就返回 0（侧栏时间留空，绝不拿 last_sync_at 这类同步时刻冒充）。
  let mail_latest_ts: HashMap<String, u64> = {
    let mut m: HashMap<String, u64> = HashMap::new();
    for a in &g.state.mail_accounts {
      let latest = if a.id == g.state.mail_active && !g.state.mail_summaries.is_empty() {
        g.state.mail_summaries.iter().map(|x| x.date_ms).max().unwrap_or(0)
      } else {
        mailbox::load_cache(&a.id).iter().map(|x| x.date_ms).max().unwrap_or(0)
      };
      if latest > 0 {
        m.insert(a.id.clone(), latest);
      }
    }
    m
  };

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
    let switching = g.state.switching.as_ref().map(|(k, at)| k == &key && at.elapsed() < Duration::from_millis(1500)).unwrap_or(false);
    let (glyph, color) = if pid == "dot" {
      ("@dot".to_string(), avatar_color(pid))
    } else if pid == "cue" {
      if let Some(agents) = acc.get("cueAgents").and_then(Value::as_array) {
        let active_uid = acc.get("activeCueAgentUid").and_then(Value::as_str).unwrap_or("");
        let active = agents
          .iter()
          .find(|a| jstr(a, "agentUid") == active_uid && !active_uid.is_empty())
          .or_else(|| agents.iter().find(|a| !jb(a, "isChannel")))
          .or_else(|| agents.first());
        if let Some(a) = active {
          resolve_cue_avatar_full(&g.state.prefs.cue_avatars, jstr(a, "agentUid"), jstr(a, "name"), Some(a))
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
    let presence = resolve_presence(snap, acc);
    let strip = quota_strip_of(acc, presence);
    let (preview, time_text, preview_warn) = account_preview_time(snap, pid, uuid, auth);
    let conv_key = format!("direct:{pid}:{uuid}");
    let unread = g.state.unread.get(&conv_key).copied().unwrap_or(0);
    let can_proto = native || supports_lightweight_mode(acc, &platform);
    let can_web = platform == "windows" && is_web_capable_provider(pid);
    let (q_bar, q_tone, q_wide, q_reset) = match &strip {
      Some(st) => (st.bar, st.tone, st.wide.clone(), st.reset.clone()),
      None => (-1, 0, String::new(), String::new()),
    };
    let hq = build_hover_quota(acc, presence);
    RowItem {
      kind: 1,
      key: SharedString::from(key.clone()),
      title: SharedString::from(alias.clone()),
      meta: SharedString::default(),
      preview: SharedString::from(preview),
      initial: SharedString::from(avatar_text(acc)),
      avatar_glyph: SharedString::from(glyph),
      provider: SharedString::from(pid.to_string()),
      provider_label: SharedString::from(provider_short(snap, pid)),
      mode_label: SharedString::from(if native { "协议" } else { "网页" }),
      latency: SharedString::from(latency),
      latency_tone,
      quota: SharedString::from(q_wide.clone()),
      selected: active_key == key,
      opened: opened_keys.contains(&key) && !(if native { true } else { fp_running }),
      lit: if native {
        if opened_keys.contains(&key) { 1 } else { 0 }
      } else if fp_running {
        2
      } else {
        0
      },
      online: presence == 1,
      presence_tone: presence,
      collapsed: false,
      avatar_color: color,
      unread,
      pinned: g.state.prefs.pinned.contains(&key),
      running: fp_running,
      checked: g.state.checked.contains(&key),
      badge: SharedString::default(),
      removable: true,
      is_cue: pid == "cue",
      sub: SharedString::default(),
      time: SharedString::from(time_text),
      quota_bar: q_bar,
      quota_tone: q_tone,
      quota_reset: SharedString::from(q_reset),
      can_proto,
      can_web,
      preview_warn,
      group_avatar: false,
      ga1: SharedString::default(),
      ga2: SharedString::default(),
      ga3: SharedString::default(),
      ga4: SharedString::default(),
      ga5: SharedString::default(),
      ga6: SharedString::default(),
      ga7: SharedString::default(),
      ga8: SharedString::default(),
      ga9: SharedString::default(),
      switching,
      hover_status: SharedString::from(hq.status.clone()),
      hover_tip: SharedString::from(hq.tip.clone()),
      h_plan_show: hq.plan_show,
      h_plan_label: SharedString::from(hq.plan_label.clone()),
      h_plan_value: SharedString::from(hq.plan_value.clone()),
      h_plan_bar: hq.plan_bar,
      h_plan_tone: hq.plan_tone,
      h_plan_reset: SharedString::from(hq.plan_reset.clone()),
      h_extra_show: hq.extra_show,
      h_extra_label: SharedString::from(hq.extra_label.clone()),
      h_extra_value: SharedString::from(hq.extra_value.clone()),
      h_extra_bar: hq.extra_bar,
      h_extra_tone: hq.extra_tone,
      h_extra_reset: SharedString::from(hq.extra_reset.clone()),
    }
  };

  if rail == 0 {
    // ---- 消息视图：最近会话（与 v39.7.5 sideConversations 1:1：直聊 + 群聊，置顶优先、按最新消息倒序；不再插「置顶」分区头）----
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
      ga: [String; 9],
    }
    let mut convs: Vec<Conv> = Vec::new();
    // 群聊
    if let Some(groups) = snap.get("groupChats").and_then(Value::as_array) {
      for grp in groups {
        let gid = jstr(grp, "id");
        if gid.is_empty() {
          continue;
        }
        let msgs = grp.get("messages").and_then(Value::as_array).cloned().unwrap_or_default();
        if msgs.is_empty() {
          continue;
        }
        let name = jstr(grp, "name");
        let title = if name.is_empty() { "群聊".to_string() } else { name.to_string() };
        let key = group_key(gid);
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
            let body = preview_of(m);
            if jstr(m, "role") == "user" {
              body
            } else {
              let sender = jstr(m, "senderName");
              if sender.is_empty() { body } else { format!("{sender}: {body}") }
            }
          }
          None => String::new(),
        };
        if !q.is_empty() && !title.to_lowercase().contains(&q) && !preview.to_lowercase().contains(&q) {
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
          ga: { let v = group_cells(grp); let mut a: [String; 9] = Default::default(); for (i, x) in v.iter().take(9).enumerate() { a[i] = x.clone(); } a },
        });
      }
    }
    // 直聊（cueDirectChats 覆盖全协议）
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
        if !q.is_empty() && !alias.to_lowercase().contains(&q) && !preview.to_lowercase().contains(&q) {
          continue;
        }
        let key = account_key(pid, uuid);
        let color_pref = avatar_color(pid);
        convs.push(Conv {
          key,
          title: alias.clone(),
          preview,
          time: format_conv_time(last_ts),
          last_ts,
          pinned: g.state.prefs.pinned.contains(&account_key(pid, uuid)),
          unread: g.state.unread.get(&conv_key).copied().unwrap_or(0),
          is_group: false,
          initial: avatar_text(acc),
          color: color_pref,
          provider: pid.to_string(),
          ga: Default::default(),
        });
      }
    }
    if let Some(pf) = &g.state.platform_filter {
      if !q.is_empty() || true {
        let pf2 = pf.clone();
        convs.retain(|c| c.is_group || c.provider == pf2);
      }
    }
    convs.sort_by(|a, b| b.pinned.cmp(&a.pinned).then(b.last_ts.cmp(&a.last_ts)));
    for c in &convs {
      let parsed = split_slot_key(&c.key);
      let is_web_mode = if c.is_group {
        false
      } else {
        snap_account(snap, &parsed.1, &parsed.2).map(|acc| !uses_native_direct_stage(acc, &platform)).unwrap_or(false)
      };
      let fp_running = !c.is_group && (g.state.fp_running.contains(&parsed.2) || g.state.fp_states.get(&parsed.2).map(|v| jb(v, "running")).unwrap_or(false));
      let lit = if is_web_mode {
        if fp_running { 2 } else { 0 }
      } else if opened_keys.contains(&c.key) {
        1
      } else {
        0
      };
      let opened = lit == 0 && opened_keys.contains(&c.key);
      // V1.1.15：会话/群聊行右上角也统一为「协议/网页 · 延迟 · 时间」（延迟取对应账号 / 群成员账号的真实测速结果）
      let (conv_mode, conv_lat, conv_lat_tone) = if c.is_group {
        let grp = snap
          .get("groupChats")
          .and_then(Value::as_array)
          .and_then(|arr| arr.iter().find(|x| format!("g:{}", jstr(x, "id")) == c.key));
        let mut pill: Option<(String, i32)> = None;
        if let Some(members) = grp.and_then(|x| x.get("members")).and_then(Value::as_array) {
          for m in members {
            let mp = jstr(m, "providerId");
            let mu = jstr(m, "uuid");
            if mp.is_empty() || mu.is_empty() {
              continue;
            }
            if let Some(l) = g.state.latencies.get(&format!("{mp}:{mu}")) {
              if let Some(p) = latency_pill_from_value(l) {
                let stop = p.1 != 3;
                pill = Some(p);
                if stop {
                  break;
                }
              }
            }
          }
        }
        match pill {
          Some((t, tone)) => ("协议".to_string(), t, tone),
          None => ("协议".to_string(), String::new(), 0),
        }
      } else {
        let away = g.state.latencies.get(&format!("{}:{}", parsed.1, parsed.2));
        let (lt, ltone) = away.and_then(|l| latency_pill_from_value(l)).unwrap_or((String::new(), 0));
        (if is_web_mode { "网页".to_string() } else { "协议".to_string() }, lt, ltone)
      };
      rows.push(RowItem {
        kind: if c.is_group { 2 } else { 3 },
        key: SharedString::from(c.key.clone()),
        title: SharedString::from(c.title.clone()),
        meta: SharedString::from(c.provider.clone()),
        preview: SharedString::from(c.preview.clone()),
        initial: SharedString::from(c.initial.clone()),
        avatar_glyph: SharedString::default(),
        provider: SharedString::from(if c.is_group { "group".to_string() } else { c.provider.clone() }),
        provider_label: SharedString::from(if c.is_group { "群聊".to_string() } else { provider_short(snap, &c.provider) }),
        mode_label: SharedString::from(conv_mode),
        latency: SharedString::from(conv_lat),
        latency_tone: conv_lat_tone,
        quota: SharedString::default(),
        selected: active_key == c.key,
        opened,
        lit,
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
        is_cue: !c.is_group && parsed.1 == "cue",
        sub: SharedString::default(),
        time: SharedString::from(c.time.clone()),
        quota_bar: -1,
        quota_tone: 0,
        quota_reset: SharedString::default(),
        can_proto: false,
        can_web: false,
        preview_warn: false,
        group_avatar: c.is_group,
        ga1: SharedString::from(c.ga[0].clone()),
        ga2: SharedString::from(c.ga[1].clone()),
        ga3: SharedString::from(c.ga[2].clone()),
        ga4: SharedString::from(c.ga[3].clone()),
        ga5: SharedString::from(c.ga[4].clone()),
        ga6: SharedString::from(c.ga[5].clone()),
        ga7: SharedString::from(c.ga[6].clone()),
        ga8: SharedString::from(c.ga[7].clone()),
        ga9: SharedString::from(c.ga[8].clone()),
        switching: false,
        hover_status: SharedString::default(),
        hover_tip: SharedString::default(),
        h_plan_show: false,
        h_plan_label: SharedString::default(),
        h_plan_value: SharedString::default(),
        h_plan_bar: -1,
        h_plan_tone: 0,
        h_plan_reset: SharedString::default(),
        h_extra_show: false,
        h_extra_label: SharedString::default(),
        h_extra_value: SharedString::default(),
        h_extra_bar: -1,
        h_extra_tone: 0,
        h_extra_reset: SharedString::default(),
      });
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
      .filter(|a| account_matches_query(snap, a, &q))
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
        lit: 0,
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
        time: SharedString::default(),
        quota_bar: -1,
        quota_tone: 0,
        quota_reset: SharedString::default(),
        can_proto: false,
        can_web: false,
        preview_warn: false,
        group_avatar: false,
        ga1: SharedString::default(),
        ga2: SharedString::default(),
        ga3: SharedString::default(),
        ga4: SharedString::default(),
        ga5: SharedString::default(),
        ga6: SharedString::default(),
        ga7: SharedString::default(),
        ga8: SharedString::default(),
        ga9: SharedString::default(),
        switching: false,
        hover_status: SharedString::default(),
        hover_tip: SharedString::default(),
        h_plan_show: false,
        h_plan_label: SharedString::default(),
        h_plan_value: SharedString::default(),
        h_plan_bar: -1,
        h_plan_tone: 0,
        h_plan_reset: SharedString::default(),
        h_extra_show: false,
        h_extra_label: SharedString::default(),
        h_extra_value: SharedString::default(),
        h_extra_bar: -1,
        h_extra_tone: 0,
        h_extra_reset: SharedString::default(),
      }
    };
    if !pinned_accounts.is_empty() && g.state.platform_filter.is_none() && q.is_empty() {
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
          let cells = group_cells(grp);
          // V1.1.7（P0）：3 人群聊时 cells 只有 3 个元素，旧代码硬读 cells[0]..cells[8] 必然越界 panic
          // （用户 crash.log 275/275 次 panic 全在此处：index out of bounds: the len is 3 but the index is 3）。
          // 一律用 .get(i) 安全取，缺失格给空串。
          let cell = |i: usize| SharedString::from(cells.get(i).cloned().unwrap_or_default());
          let last_msg = msgs.and_then(|arr| arr.last());
          let g_preview = match last_msg {
            Some(m) => {
              let body = preview_of(m);
              if jstr(m, "role") == "user" {
                body
              } else {
                let sname = jstr(m, "senderName");
                if sname.is_empty() { body } else { format!("{sname}: {body}") }
              }
            }
            None => format!("{members} 个 AI 成员"),
          };
          // V1.1.15：群聊行右上角同样显示「协议 · 延迟胶囊 · 时间」；延迟取群成员账号的真实测速结果（首个有结果的成员）
          let mut grp_pill: Option<(String, i32)> = None;
          if let Some(members_arr) = grp.get("members").and_then(Value::as_array) {
            for m in members_arr {
              let mp = jstr(m, "providerId");
              let mu = jstr(m, "uuid");
              if mp.is_empty() || mu.is_empty() {
                continue;
              }
              if let Some(l) = g.state.latencies.get(&format!("{mp}:{mu}")) {
                if let Some(p) = latency_pill_from_value(l) {
                  let stop = p.1 != 3;
                  grp_pill = Some(p);
                  if stop {
                    break;
                  }
                }
              }
            }
          }
          let (grp_lat, grp_tone) = grp_pill.unwrap_or((String::new(), 0));
          rows.push(RowItem {
            kind: 2,
            key: SharedString::from(key.clone()),
            title: SharedString::from(title.clone()),
            meta: SharedString::default(),
            preview: SharedString::from(g_preview),
            initial: SharedString::from(initial_of(&title)),
            avatar_glyph: SharedString::default(),
            provider: SharedString::from("群聊"),
            provider_label: SharedString::from("群聊"),
            mode_label: SharedString::from("协议"),
            latency: SharedString::from(grp_lat),
            latency_tone: grp_tone,
            quota: SharedString::default(),
            selected: active_key == key,
            opened: false,
            lit: if opened_keys.contains(&key) { 1 } else { 0 },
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
            sub: SharedString::from(format!("{members} 个成员")),
            time: SharedString::from(format_conv_time(last_ts)),
            quota_bar: -1,
            quota_tone: 0,
            quota_reset: SharedString::default(),
            can_proto: false,
            can_web: false,
            preview_warn: false,
            group_avatar: cells.first().is_some_and(|s| !s.is_empty()),
            ga1: cell(0),
            ga2: cell(1),
            ga3: cell(2),
            ga4: cell(3),
            ga5: cell(4),
            ga6: cell(5),
            ga7: cell(6),
            ga8: cell(7),
            ga9: cell(8),
            switching: false,
            hover_status: SharedString::default(),
            hover_tip: SharedString::default(),
            h_plan_show: false,
            h_plan_label: SharedString::default(),
            h_plan_value: SharedString::default(),
            h_plan_bar: -1,
            h_plan_tone: 0,
            h_plan_reset: SharedString::default(),
            h_extra_show: false,
            h_extra_label: SharedString::default(),
            h_extra_value: SharedString::default(),
            h_extra_bar: -1,
            h_extra_tone: 0,
            h_extra_reset: SharedString::default(),
          });
        }
      }
    }
    // ===== V1.1.9：邮箱与 AI 平台同权 —— 通讯录按 Outlook / Gmail / 其他邮箱 分组（可折叠） =====
    if !g.state.mail_accounts.is_empty() && g.state.platform_filter.is_none() {
      let mail_accs: Vec<&MailAccount> = g
        .state
        .mail_accounts
        .iter()
        .filter(|a| {
          if q.is_empty() {
            return true;
          }
          a.email.to_lowercase().contains(&q) || a.alias.to_lowercase().contains(&q) || a.provider.to_lowercase().contains(&q)
        })
        .collect();
      let groups: [(&str, &str, &str); 3] = [
        ("outlook", "Outlook", "mail:outlook"),
        ("gmail", "Gmail", "mail:gmail"),
        ("other", "邮箱", "mail:all"),
      ];
      for (gid, glabel, gkey) in groups.iter() {
        let mut grp_accs: Vec<&MailAccount> = Vec::new();
        for a in &mail_accs {
          let pv = a.provider.to_lowercase();
          let hit = if *gid == "outlook" {
            pv == "outlook" || pv == "hotmail" || pv == "office365"
          } else if *gid == "gmail" {
            pv == "gmail" || pv == "google"
          } else {
            pv != "outlook" && pv != "hotmail" && pv != "office365" && pv != "gmail" && pv != "google"
          };
          if hit {
            grp_accs.push(a);
          }
        }
        if grp_accs.is_empty() {
          continue;
        }
        let collapsed = g.collapsed.contains(*gkey) && q.is_empty();
        rows.push(make_group_header(gkey, glabel, grp_accs.len(), collapsed));
        if collapsed {
          continue;
        }
        for a in grp_accs {
          let label = if a.alias.trim().is_empty() { a.email.clone() } else { a.alias.clone() };
          let unread = if a.id == g.state.mail_active && !g.state.mail_summaries.is_empty() {
            g.state.mail_summaries.iter().filter(|m| m.unread && m.folder != "sent").count() as i32
          } else {
            a.unread
          };
          // V1.1.18（第 13/14 项）：左侧「消息」列表里的邮箱行 —— 副标题永远优先显示最新一封收件箱邮件摘要（发件人: 主题），
          // 绝不被「异常：…」这类临时报错文字覆盖；没有邮件时才退回连接状态。
          let latest_mail = if a.id == g.state.mail_active {
            g.state.mail_summaries.iter().filter(|m| m.folder != "sent").max_by_key(|m| m.date_ms)
          } else {
            None
          };
          let latest_summary = latest_mail
            .map(|m| {
              let who = if m.from.trim().is_empty() { m.from_addr.clone() } else { m.from.clone() };
              let subj = m.subject.trim();
              if subj.is_empty() { who } else { format!("{}: {}", who, subj) }
            })
            .unwrap_or_default();
          let provider = if a.provider == "gmail" {
            "gmail"
          } else if a.provider == "outlook" {
            "outlook"
          } else {
            "mail"
          };
          let ok = a.connected && a.last_error.is_empty();
          let status = if ok {
            "已连接".to_string()
          } else if !a.last_error.is_empty() {
            "连接异常".to_string()
          } else {
            "未连接".to_string()
          };
          let mail_preview = if !latest_summary.is_empty() {
            latest_summary
          } else {
            status.clone()
          };
          let key = format!("m:{}", a.id);
          let mail_opened = opened_keys.contains(&key);
          let mail_mode = g.state.mail_modes.get(&a.id).cloned().unwrap_or_else(|| "协议".to_string());
          // V1.1.14：邮箱行第一行右侧补齐「代理测速延迟胶囊」+「最新邮件时间」（与 Muse 同款口径）
          let mp_pool = a.pool_id.trim();
          let mp_node = a.pool_node.trim();
          let mut mail_lat_ms: Option<u64> = if !mp_pool.is_empty() {
            g
              .state
              .pool_node_latency
              .get(&format!("{mp_pool}:{mp_node}"))
              .copied()
              .or_else(|| g.state.pool_node_latency.get(&format!("mail:{}", a.id)).copied())
          } else {
            g.state.pool_node_latency.get(&format!("mail:{}", a.id)).copied()
          };
          // V1.1.15：邮箱行延迟与全平台统一口径——优先「该账号自己测得的延迟 / 邮箱所在池节点测速」，
          // 否则借用「同一代理池节点 / 同一手工代理」上 AI 账号最近一次真实测速结果（同一节点延迟与平台无关），
          // 再否则纯直连邮箱显示「直连」；都没有就留空，不硬塞假数。
          let mut mail_lat_fail = false;
          let mut mail_lat_direct = false;
          if mail_lat_ms.is_none() {
            if mp_pool.is_empty() && a.proxy_url.trim().is_empty() {
              mail_lat_direct = true;
            } else if let Some(accounts) = snap.get("accounts").and_then(Value::as_array) {
              let manual_url = a.proxy_url.trim();
              for acc2 in accounts {
                let pid2 = jstr(acc2, "providerId");
                let u2 = jstr(acc2, "uuid");
                let same_route = if !mp_pool.is_empty() {
                  jstr(acc2, "proxyPoolId") == mp_pool && jstr(acc2, "proxyPoolNodeId") == mp_node
                } else {
                  !manual_url.is_empty() && jstr(acc2, "proxyUrl").trim() == manual_url
                };
                if !same_route {
                  continue;
                }
                if let Some(l) = g.state.latencies.get(&format!("{pid2}:{u2}")) {
                  match jstr(l, "status") {
                    "ok" => {
                      let ms = l.get("latencyMs").and_then(Value::as_u64).unwrap_or(0);
                      if ms > 0 {
                        mail_lat_ms = Some(ms);
                        break;
                      }
                    }
                    "fail" => {
                      mail_lat_fail = true;
                      break;
                    }
                    "direct" => {
                      mail_lat_direct = true;
                      break;
                    }
                    _ => {}
                  }
                }
              }
            }
          }
          let (mail_lat_txt, mail_lat_tone) = match mail_lat_ms {
            Some(ms) => {
              let tone = if ms < 300 { 1 } else if ms < 800 { 2 } else { 3 };
              (format!("{ms}ms"), tone)
            }
            None if mail_lat_fail => ("超时".to_string(), 3),
            None if mail_lat_direct => ("直连".to_string(), 0),
            None => (String::new(), 0),
          };
          // 时间只显示真实「最新一封邮件」的时间（不拿 last_sync_at 冒充）；没有就留空，延迟胶囊自然贴最右
          let mail_time_ms = mail_latest_ts.get(&a.id).copied().unwrap_or(0);
          rows.push(RowItem {
            kind: 6,
            key: SharedString::from(key.clone()),
            title: SharedString::from(label.clone()),
            meta: SharedString::from("邮箱"),
            preview: SharedString::from(mail_preview),
            initial: SharedString::from(initial_of(&label)),
            avatar_glyph: SharedString::default(),
            provider: SharedString::from(provider.to_string()),
            provider_label: SharedString::from("邮箱"),
            mode_label: SharedString::from(if mail_mode == "网页" { "网页" } else { "协议" }),
            latency: SharedString::from(mail_lat_txt),
            latency_tone: mail_lat_tone,
            quota: SharedString::from(if ok { String::new() } else { status.clone() }),
            selected: active_key == key,
            opened: mail_opened,
            lit: if mail_opened || ok { if mail_mode == "网页" { 2 } else { 1 } } else { 0 },
            online: ok,
            presence_tone: if ok { 1 } else if !a.last_error.is_empty() { 4 } else { 0 },
            collapsed: false,
            avatar_color: avatar_color(provider),
            unread,
            pinned: g.state.prefs.pinned.contains(&key),
            running: false,
            checked: false,
            badge: SharedString::default(),
            removable: false,
            is_cue: false,
            sub: SharedString::default(),
            time: SharedString::from(if mail_time_ms > 0 { format_conv_time(mail_time_ms) } else { String::new() }),
            quota_bar: -1,
            quota_tone: 0,
            quota_reset: SharedString::default(),
            can_proto: true,
            can_web: true,
              preview_warn: false,
              group_avatar: false,
              ga1: SharedString::default(),
              ga2: SharedString::default(),
              ga3: SharedString::default(),
              ga4: SharedString::default(),
              ga5: SharedString::default(),
              ga6: SharedString::default(),
              ga7: SharedString::default(),
              ga8: SharedString::default(),
              ga9: SharedString::default(),
              switching: false,
              hover_status: SharedString::default(),
              hover_tip: SharedString::default(),
              h_plan_show: false,
              h_plan_label: SharedString::default(),
              h_plan_value: SharedString::default(),
              h_plan_bar: -1,
              h_plan_tone: 0,
              h_plan_reset: SharedString::default(),
              h_extra_show: false,
              h_extra_label: SharedString::default(),
              h_extra_value: SharedString::default(),
              h_extra_bar: -1,
              h_extra_tone: 0,
              h_extra_reset: SharedString::default(),
            });
          let _ = &key;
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
      if pid.is_empty() || g.state.hidden_providers.contains(pid) {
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
      if let Some(pf) = &g.state.platform_filter {
        if pf != pid {
          continue;
        }
      }
      let group_accounts: Vec<&Value> = accounts
        .iter()
        .filter(|a| jstr(a, "providerId") == pid)
        .copied()
        .filter(|a| account_matches_query(snap, a, &q))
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

/// V1.1.13：从消息正文提取围栏代码块（```lang ... ``` / ~~~ ... ~~~），返回（剩余正文, [(语言, 代码)]）。
/// 提取出的代码块由 Slint 原生 CodeBlock 组件渲染（圆角深色 + 语言标签 + 一键复制）。
fn extract_fenced_code_blocks(content: &str) -> (String, Vec<(String, String)>) {
  fn clean_lang(raw: &str) -> String {
    let first = raw.split_whitespace().next().unwrap_or("");
    first
      .chars()
      .filter(|c| c.is_ascii_alphanumeric() || matches!(*c, '+' | '#' | '-' | '_' | '.'))
      .take(16)
      .collect()
  }
  let src = content.replace("\r\n", "\n").replace('\r', "\n");
  let lines: Vec<&str> = src.split('\n').collect();
  let mut prose: Vec<&str> = Vec::new();
  let mut blocks: Vec<(String, String)> = Vec::new();
  let mut i = 0usize;
  while i < lines.len() {
    let line = lines[i];
    let trimmed = line.trim_start();
    let fence_ch = if trimmed.starts_with("```") {
      Some('`')
    } else if trimmed.starts_with("~~~") {
      Some('~')
    } else {
      None
    };
    if let Some(ch) = fence_ch {
      let fence_len = trimmed.chars().take_while(|c| *c == ch).count();
      let info = trimmed[fence_len.min(trimmed.len())..].trim();
      let lang = clean_lang(info);
      let mut code: Vec<&str> = Vec::new();
      let mut j = i + 1;
      let mut closed = false;
      while j < lines.len() {
        let t2 = lines[j].trim_start();
        let l2 = t2.chars().take_while(|c| *c == ch).count();
        if l2 >= fence_len && t2[l2.min(t2.len())..].trim().is_empty() {
          closed = true;
          j += 1;
          break;
        }
        code.push(lines[j]);
        j += 1;
      }
      if !code.is_empty() || closed {
        let _ = closed;
        while code.last().is_some_and(|l| l.trim().is_empty()) {
          code.pop();
        }
        if !code.is_empty() {
          blocks.push((lang, code.join("\n")));
        }
        if prose.last().is_some_and(|l| !l.trim().is_empty()) {
          prose.push("");
        }
        i = j;
        continue;
      }
    }
    prose.push(line);
    i += 1;
  }
  (prose.join("\n"), blocks)
}

/// V1.1.6：把 LLM 常见的扩展 Markdown（标题 / 围栏代码块 / 引用 / 表格 / 分隔线 / 任务列表 / 图片 / HTML / Setext 标题）
/// 归一化为 Slint StyledText 支持的子集（段落 / 粗体 / 斜体 / 删除线 / 链接 / 列表 / 行内代码）。
/// 根因：Slint 的 from_markdown 碰到 headings / code blocks / tables / block quotes / hr / html 会报错，
/// 旧逻辑一整条 Err 就退化成 from_plain_text，把 `##` `**` 裸符号原样吐出来。
fn normalize_markdown_for_slint(content: &str) -> String {
  fn is_hr_line(t: &str) -> bool {
    let core: String = t.chars().filter(|c| !c.is_whitespace()).collect();
    if core.len() < 3 {
      return false;
    }
    let first = core.chars().next().unwrap();
    matches!(first, '-' | '*' | '_') && core.chars().all(|c| c == first)
  }
  fn strip_tags(line: &str) -> String {
    let mut s = line.to_string();
    for br in ["<br>", "<br/>", "<br />", "<BR>", "<BR/>", "<BR />"] {
      s = s.replace(br, " ");
    }
    // 自动链接 <https://...> / <a@b.c> 去尖括号
    let mut out = String::new();
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
      if chars[i] == '<' {
        if let Some(rel) = chars[i..].iter().position(|c| *c == '>') {
          let inner: String = chars[i + 1..i + rel].iter().collect();
          let il = inner.trim();
          let looks_like_tag = il.starts_with('/')
            || il.ends_with('/')
            || il.contains("=")
            || il.split_whitespace().next().map(|w| w.chars().all(|c| c.is_ascii_alphanumeric() && !c.is_ascii_uppercase()) && !w.is_empty()).unwrap_or(false);
          let looks_link = il.starts_with("http://") || il.starts_with("https://") || (il.contains('@') && !il.contains(' ') && !il.contains('<'));
          if looks_link {
            out.push_str(il);
          } else if looks_like_tag {
            // 丢弃 HTML 标签
          } else {
            out.push('＜');
            out.push_str(&inner);
            out.push('＞');
          }
          i += rel + 1;
          continue;
        }
      }
      out.push(chars[i]);
      i += 1;
    }
    out
  }
  fn strip_images(line: &str) -> String {
    // ![alt](url) → alt（无 alt 写「图片」）
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
      if chars[i] == '!' && i + 1 < chars.len() && chars[i + 1] == '[' {
        if let Some(close) = chars[i + 2..].iter().position(|c| *c == ']') {
          let alt: String = chars[i + 2..i + 2 + close].iter().collect();
          let after = i + 2 + close + 1;
          if after < chars.len() && chars[after] == '(' {
            if let Some(pclose) = chars[after + 1..].iter().position(|c| *c == ')') {
              let label = if alt.trim().is_empty() { "图片".to_string() } else { format!("[图片: {}]", alt.trim()) };
              out.push_str(&label);
              i = after + 1 + pclose + 1;
              continue;
            }
          }
        }
      }
      out.push(chars[i]);
      i += 1;
    }
    out
  }

  let src = content.replace("\r\n", "\n").replace('\r', "\n");
  let raw_lines: Vec<&str> = src.split('\n').collect();
  let mut out: Vec<String> = Vec::new();
  let mut in_fence = false;
  let mut fence_ch = '`';
  let mut i = 0;
  while i < raw_lines.len() {
    let raw = raw_lines[i];
    let line = raw.trim_end();
    let trimmed = line.trim_start();
    // 围栏代码块：去掉 ``` / ~~~ 行，内容行加全角空格前缀避免被当成列表/引用等块语法
    if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
      let ch = trimmed.chars().next().unwrap_or('`');
      if !in_fence {
        in_fence = true;
        fence_ch = ch;
        if out.last().map(|l| !l.trim().is_empty()).unwrap_or(false) {
          out.push(String::new());
        }
        i += 1;
        continue;
      } else if ch == fence_ch {
        in_fence = false;
        out.push(String::new());
        i += 1;
        continue;
      }
    }
    if in_fence {
      out.push(format!("\u{2003}{}", raw));
      i += 1;
      continue;
    }
    // 缩进 ≥4 空格的代码/续行：用全角空格替代，避免被 pulldown 判成 indented code block
    let lead: usize = line
      .chars()
      .take_while(|c| *c == ' ' || *c == '\t')
      .map(|c| if c == '\t' { 4 } else { 1 })
      .sum();
    if lead >= 4 {
      let body = line.trim_start();
      let em = "\u{2003}".repeat(lead / 4);
      out.push(format!("{em}{body}"));
      i += 1;
      continue;
    }
    let t = trimmed;
    if t.is_empty() {
      out.push(String::new());
      i += 1;
      continue;
    }
    // 分隔线
    if is_hr_line(t) {
      out.push("────────────────".to_string());
      i += 1;
      continue;
    }
    // Setext 标题：下一行是 ==== 或 ---- 时，本行加粗
    let next_trim = raw_lines.get(i + 1).map(|x| x.trim()).unwrap_or("");
    let next_is_setext = !next_trim.is_empty()
      && (next_trim.chars().all(|c| c == '=') && next_trim.len() >= 2 || next_trim.chars().all(|c| c == '-') && next_trim.len() >= 2);
    if next_is_setext {
      let clean = strip_images(&strip_tags(t));
      if out.last().map(|l| !l.trim().is_empty()).unwrap_or(false) {
        out.push(String::new());
      }
      out.push(format!("**{}**", clean.trim().trim_matches('*').trim()));
      out.push(String::new());
      i += 2;
      continue;
    }
    // ATX 标题：## 标题 → 加粗独立段落（前后空行），绝不吐裸 #
    let hashes = t.chars().take_while(|c| *c == '#').count();
    if (1..=6).contains(&hashes) && (t.len() == hashes || t[hashes..].starts_with(' ')) {
      let clean = strip_images(&strip_tags(t[hashes..].trim()));
      let clean = clean.trim();
      if clean.is_empty() {
        out.push(String::new());
      } else {
        if out.last().map(|l| !l.trim().is_empty()).unwrap_or(false) {
          out.push(String::new());
        }
        let body = clean.trim_matches('*').trim();
        out.push(format!("**{}**", body));
        out.push(String::new());
      }
      i += 1;
      continue;
    }
    // 引用：> 内容 → ▎ 内容
    if t.starts_with('>') {
      let mut rest = t;
      while rest.starts_with('>') {
        rest = rest[1..].trim_start();
      }
      out.push(format!("▎{}", strip_images(&strip_tags(rest))));
      i += 1;
      continue;
    }
    // 表格：| a | b | → a  │  b；分隔行跳过
    if t.starts_with('|') {
      let cells: Vec<String> = t
        .trim_matches('|')
        .split('|')
        .map(|c| c.trim().to_string())
        .filter(|c| !c.is_empty())
        .collect();
      let is_sep = !cells.is_empty()
        && cells.iter().all(|c| {
          let cc = c.trim_matches(':');
          !cc.is_empty() && cc.chars().all(|x| x == '-')
        });
      if is_sep || cells.is_empty() {
        i += 1;
        continue;
      }
      let row = cells.join(" │ ");
      out.push(strip_images(&strip_tags(&row)));
      i += 1;
      continue;
    }
    // 任务列表：- [ ] / - [x] → - ☐ / - ☑（TaskListMarker 在 Slint 解析器里会报错）
    let mut work = t.to_string();
    for marker in ["- ", "* ", "+ ", "-  ", "*  "] {
      if let Some(rest) = work.strip_prefix(marker) {
        let r = rest.trim_start();
        let low = r.to_ascii_lowercase();
        if low.starts_with("[ ]") {
          work = format!("- ☐ {}", r[3..].trim_start());
        } else if low.starts_with("[x]") {
          work = format!("- ☑ {}", r[3..].trim_start());
        }
        break;
      }
    }
    // 脚注引用 [^1] → [1]
    while let Some(pos) = work.find("[^") {
      work.replace_range(pos..pos + 2, "[");
    }
    let processed = strip_images(&strip_tags(&work));
    out.push(processed);
    i += 1;
  }
  // 收敛连续空行（最多 2 个）
  let mut joined: Vec<String> = Vec::new();
  for l in out {
    if l.trim().is_empty() && joined.last().map(|p| p.trim().is_empty()).unwrap_or(false) {
      continue;
    }
    joined.push(l);
  }
  while joined.last().map(|p| p.trim().is_empty()).unwrap_or(false) {
    joined.pop();
  }
  joined.join("\n")
}

/// 最终兜底：纯文本模式剥离裸 Markdown 标记，绝不把 `##` / `**` 显示给用户
fn strip_markdown_markers(text: &str) -> String {
  let mut out: Vec<String> = Vec::new();
  for line in text.split('\n') {
    let mut l = line.to_string();
    loop {
      let t = l.trim_start();
      let hashes = t.chars().take_while(|c| *c == '#').count();
      if (1..=6).contains(&hashes) && (t.len() == hashes || t[hashes..].starts_with(' ')) {
        l = t[hashes..].trim_start().to_string();
      } else {
        break;
      }
    }
    l = l.replace("**", "").replace("__", "").replace('`', "");
    out.push(l);
  }
  out.join("\n")
}

fn styled_markdown(content: &str) -> slint::StyledText {
  let norm = normalize_markdown_for_slint(content);
  if let Ok(st) = slint::StyledText::from_markdown(&norm) {
    return st;
  }
  // 第二道：把残留的尖括号换成全角再试一次
  let safe: String = norm.chars().map(|c| match c { '<' => '＜', '>' => '＞', _ => c }).collect();
  if let Ok(st) = slint::StyledText::from_markdown(&safe) {
    return st;
  }
  // 最终兜底：纯文本但剥掉裸 Markdown 标记
  let plain = strip_markdown_markers(&norm);
  slint::StyledText::from_plain_text(&plain)
}

/// TL-07 Markdown 渲染映射与缓存：keyPrefix "md:"，容量封顶 80 条（V1.1.20（第 10c 项）：80 条封顶，只保留当前可见气泡，
/// refresh 时还会按可见消息 id 精准淘汰非可见条目）；正文 > 16384 UTF-16 字符不缓存（每次直接解析，避免占内存）
fn styled_for(h: &mut UiHandles, id: &str, content: &str) -> slint::StyledText {
  let key = format!("md:{id}");
  let cacheable = content.encode_utf16().count() <= 16384;
  if cacheable {
    if let Some((cached, st)) = h.styled.get(&key) {
      if cached == content {
        return st.clone();
      }
    }
  }
  // V1.1.6：先归一化扩展 Markdown 再交给 Slint 解析（heading/bold/list 真渲染，不再整条 fallback 成裸符号纯文本）
  let parsed = styled_markdown(content);
  if cacheable {
    h.styled.insert(key.clone(), (content.to_string(), parsed.clone()));
    // V1.1.20（第 10c 项）：封顶 80 条 —— 超出时淘汰最旧的一批，杜绝无上限增长
    if h.styled.len() > 80 {
      let excess = h.styled.len() - 80;
      let keys: Vec<String> = h.styled.keys().take(excess).cloned().collect();
      for k in keys {
        h.styled.remove(&k);
      }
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

/// 用户气泡内联文本附件剥离（对齐 v39.7.5 MessageList.tsx splitUserInlineAttachments）
/// 形如：`[附件: 名.txt]` 换行 ```ext 正文 ``` → 剥离为内联文件卡片
fn split_user_inline_attachments(text: &str) -> (String, Vec<(String, String)>) {
  let lines: Vec<&str> = text.split('\n').collect();
  let mut kept: Vec<String> = Vec::new();
  let mut atts: Vec<(String, String)> = Vec::new();
  let mut i = 0;
  while i < lines.len() {
    let ln = lines[i].trim();
    let name = if let Some(r) = ln.strip_prefix("[附件: ") {
      r.strip_suffix(']')
    } else if let Some(r) = ln.strip_prefix("[附件：") {
      r.strip_suffix(']')
    } else if let Some(r) = ln.strip_prefix("[Attachment: ") {
      r.strip_suffix(']')
    } else {
      None
    };
    if let Some(nm) = name {
      if i + 1 < lines.len() && lines[i + 1].trim_start().starts_with("```") {
        let mut j = i + 2;
        let mut body_lines: Vec<&str> = Vec::new();
        while j < lines.len() && lines[j].trim() != "```" {
          body_lines.push(lines[j]);
          j += 1;
        }
        if j < lines.len() && !nm.is_empty() {
          atts.push((nm.to_string(), body_lines.join("\n")));
          i = j + 1;
          if i < lines.len() && lines[i].trim().is_empty() {
            i += 1;
          }
          continue;
        }
      }
    }
    kept.push(lines[i].to_string());
    i += 1;
  }
  let cleaned = kept.join("\n");
  let cleaned = cleaned.trim().to_string();
  (cleaned, atts)
}

/// V1.1.6：Cue 等协议回读图片时会把图片转成 `data:image/...;base64,...` 存进 message.media.url
/// （无 localPath）。Slint 无法直接渲染 data URL，旧逻辑只在 https/http 时才落盘，导致 Cue 图片气泡永远灰占位。
/// 这里把 data URL 解码写到 slint-media-cache 临时文件并返回本地路径。
/// V1.1.15：统一解析媒体缓存文件的真实磁盘路径。
/// 背景：media_cache.rs 落盘后把 `local_path` 只写成纯文件名（如 `a1b2c3d4.png`，位于
/// `<app_data_dir>/media_cache/` 或用户在「协议缓存」里设置的自定义目录），并清空 `url`；
/// 而渲染缩略图 / 大图预览 / 点「下载」时直接拿这个相对名去 `Path::exists()`，永远找不到 → 灰框 + 「暂无可下载的内容」。
/// 这里统一拼回缓存目录：空串 → None；已是存在的绝对/相对路径 → 原样返回；纯文件名 → 依次探测自定义目录、默认目录。
/// V1.1.18（E20）：媒体缓存目录探测结果缓存（避免每次渲染都读盘解析 media_cache_prefs.json）。
/// 以 prefs 文件 mtime 作为失效依据：设置里改自定义缓存目录并写入 prefs 后自动失效重算。
static MEDIA_DIR_CACHE: Mutex<Option<(std::path::PathBuf, Option<std::time::SystemTime>, Vec<std::path::PathBuf>)>> =
  Mutex::new(None);

fn media_cache_dirs_cached(data_dir: &std::path::Path) -> Vec<std::path::PathBuf> {
  let prefs_path = data_dir.join("media_cache_prefs.json");
  let mtime = std::fs::metadata(&prefs_path).and_then(|m| m.modified()).ok();
  if let Ok(g) = MEDIA_DIR_CACHE.lock() {
    if let Some((d, m, dirs)) = g.as_ref() {
      if d == data_dir && *m == mtime {
        return dirs.clone();
      }
    }
  }
  let mut dirs: Vec<std::path::PathBuf> = Vec::new();
  if let Ok(raw_prefs) = std::fs::read_to_string(&prefs_path) {
    if let Ok(v) = serde_json::from_str::<Value>(&raw_prefs) {
      if let Some(d) = v.get("customDir").and_then(Value::as_str) {
        let d = d.trim();
        if !d.is_empty() {
          dirs.push(std::path::PathBuf::from(d));
        }
      }
    }
  }
  dirs.push(data_dir.join("media_cache"));
  if let Ok(mut g) = MEDIA_DIR_CACHE.lock() {
    *g = Some((data_dir.to_path_buf(), mtime, dirs.clone()));
  }
  dirs
}

/// 主动失效（设置里修改自定义缓存目录后调用）。
pub fn invalidate_media_dir_cache() {
  if let Ok(mut g) = MEDIA_DIR_CACHE.lock() {
    *g = None;
  }
}

fn resolve_media_cache_path(raw: &str) -> Option<String> {
  let t = raw.trim();
  if t.is_empty() {
    return None;
  }
  // file:// URL（如 file:///C:/...）转本地路径
  let candidate = if let Some(rest) = t.strip_prefix("file://") {
    let decoded = rest.trim_start_matches('/');
    if decoded.len() >= 2 && decoded.as_bytes()[1] == b':' {
      decoded.to_string()
    } else {
      format!("/{decoded}")
    }
  } else {
    t.to_string()
  };
  let p = Path::new(&candidate);
  if p.is_absolute() {
    return if p.is_file() { Some(candidate) } else { None };
  }
  if p.is_file() {
    return Some(candidate);
  }
  // 相对文件名：拼回 <app_data_dir>/media_cache/ 与自定义缓存目录
  let data_dir = CTX_FOR_MEDIA
    .lock()
    .ok()
    .and_then(|g| g.as_ref().and_then(|w| w.upgrade()))
    .map(|c| c.app_data_dir.clone())?;
  let dirs = media_cache_dirs_cached(&data_dir);
  for d in dirs {
    let full = d.join(&candidate);
    if full.is_file() {
      return Some(full.to_string_lossy().to_string());
    }
  }
  None
}

fn data_url_image_to_file(url: &str) -> Option<String> {
  use base64::Engine as _;
  let rest = url.strip_prefix("data:")?;
  let (meta, b64) = rest.split_once(",")?;
  if !meta.to_ascii_lowercase().contains("base64") {
    return None;
  }
  let payload: String = b64.chars().filter(|c| !c.is_whitespace()).collect();
  let bytes = base64::engine::general_purpose::STANDARD
    .decode(payload.as_bytes())
    .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(payload.as_bytes()))
    .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(payload.as_bytes()))
    .ok()?;
  if bytes.is_empty() {
    return None;
  }
  let tmp_dir = MEDIA_TMP_DIR
    .lock()
    .ok()
    .and_then(|g| g.clone())
    .unwrap_or_else(|| std::env::temp_dir().join("alan-slint-media"));
  let _ = std::fs::create_dir_all(&tmp_dir);
  let mut hasher = std::collections::hash_map::DefaultHasher::new();
  std::hash::Hash::hash(&url, &mut hasher);
  let path = tmp_dir.join(format!("d{:x}.img", std::hash::Hasher::finish(&hasher)));
  if !path.exists() && std::fs::write(&path, &bytes).is_err() {
    return None;
  }
  let pstr = path.to_string_lossy().to_string();
  media_url_local_insert(url, pstr.clone());
  Some(pstr)
}

/// V1.1.18（第 1–4 项）：聊天气泡图片缩略图（微信级内存治理）
/// 1) 优先读磁盘 480px 小 .jpg（零原图解码）；2) 缺图时后台限并发（≤2 路）异步解码生成；3) 内存按张 LRU 淘汰。
/// 用户真机实测：4 张 5.2MB 的高清 PNG 解码成 RGBA 后常驻内存 ≈ 200MB；缩到 480px 后仅几十 KB/张。
const MEDIA_IMG_CACHE_MAX: usize = 18;
const MEDIA_THUMB_MAX_EDGE: u32 = 360;

fn decode_scaled_image(path: &str, max_edge: u32) -> Option<image::RgbaImage> {
  // V1.1.19（第 10 项）：解码前先读图片头尺寸做保护：极端超大图（> 60MP）直接拒绝，避免一次性吃几百 MB。
  // V1.1.21（第 1 项）：按文件头魔数识别真实格式（with_guessed_format）—— 不再用按后缀猜格式的
  // image::image_dimensions（data URL 落盘的 `dxxxx.img` 后缀未知会直接判失败 → 坏图死循环）。
  let (w, h) = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.into_dimensions().ok()?;
  if w == 0 || h == 0 || (w as u64).saturating_mul(h as u64) > 60_000_000 {
    return None;
  }
  let reader = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?;
  let img = reader.decode().ok()?;
  let longest = w.max(h);
  // V1.1.19（第 10 项）：缩放完立即 drop 原图，再 into_rgba8()（不再同时持有 img + resized + rgb 多份拷贝）。
  let rgba = if longest > max_edge {
    let scale = max_edge as f32 / longest as f32;
    let nw = ((w as f32) * scale).round().max(1.0) as u32;
    let nh = ((h as f32) * scale).round().max(1.0) as u32;
    let resized = img.resize_exact(nw, nh, image::imageops::FilterType::Triangle);
    drop(img);
    resized.into_rgba8()
  } else {
    img.into_rgba8()
  };
  if rgba.width() == 0 || rgba.height() == 0 {
    return None;
  }
  Some(rgba)
}

/// V1.1.19（第 9 项）：协议缓存预览图后台解码，最长边封顶 1600px，绝不在 UI 线程解原图。
fn spawn_preview_image_load(path: String) {
  let gen = PREVIEW_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
  std::thread::spawn(move || {
    // V1.1.19（第 9 项）：slint::Image 不是 Send —— 后台线程只产出 (宽, 高, RGBA 字节)，到 UI 线程再包成 Image。
    let raw: Option<(u32, u32, Vec<u8>)> = decode_scaled_image(&path, 1600).and_then(|rgba| {
      let (w, h) = (rgba.width(), rgba.height());
      if w == 0 || h == 0 {
        None
      } else {
        Some((w, h, rgba.into_raw()))
      }
    });
    drop(path);
    if PREVIEW_GEN.load(std::sync::atomic::Ordering::SeqCst) != gen {
      return;
    }
    let _ = slint::invoke_from_event_loop(move || {
      if PREVIEW_GEN.load(std::sync::atomic::Ordering::SeqCst) != gen {
        return;
      }
      let img = match raw {
        Some((w, h, bytes)) => {
          let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(w, h);
          let dst = buf.make_mut_bytes();
          if dst.len() == bytes.len() {
            dst.copy_from_slice(&bytes);
          }
          slint::Image::from_rgba8(buf)
        }
        None => slint::Image::default(),
      };
      UI.with(|c| {
        if let Some(h) = c.borrow().as_ref() {
          if let Some(ui) = h.ui.upgrade() {
            ui.global::<App>().set_cache_preview_img(img);
          }
        }
      });
    });
    trim_working_set();
  });
}

fn rgba_to_slint(rgba: &image::RgbaImage) -> slint::Image {
  let (rw, rh) = (rgba.width(), rgba.height());
  let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(rw, rh);
  buf.make_mut_bytes().copy_from_slice(rgba.as_raw());
  slint::Image::from_rgba8(buf)
}

fn load_thumbnail_image(path: &str, max_edge: u32) -> slint::Image {
  if let Some(rgba) = decode_scaled_image(path, max_edge) {
    if rgba.width() > 0 {
      return rgba_to_slint(&rgba);
    }
  }
  // 解码失败（如非常规格式）时退回 Slint 自带解码器
  slint::Image::load_from_path(std::path::Path::new(path)).unwrap_or_default()
}

/// 磁盘缩略图缓存目录：<app_data_dir>/media_cache/thumbs/
fn thumbs_dir() -> Option<PathBuf> {
  let data_dir = CTX_FOR_MEDIA
    .lock()
    .ok()
    .and_then(|g| g.as_ref().and_then(|w| w.upgrade()))
    .map(|c| c.app_data_dir.clone())?;
  let dir = data_dir.join("media_cache").join("thumbs");
  let _ = std::fs::create_dir_all(&dir);
  Some(dir)
}

/// 按「原文件名 + 修改时间 + 文件大小」哈希生成磁盘 480px 小图 .jpg 路径
fn thumb_disk_path(orig: &str) -> Option<PathBuf> {
  let p = Path::new(orig);
  let md = std::fs::metadata(p).ok()?;
  if !md.is_file() {
    return None;
  }
  let mtime = md
    .modified()
    .ok()
    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
    .map(|d| d.as_secs())
    .unwrap_or(0);
  let fname = p.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
  let mut hasher = std::collections::hash_map::DefaultHasher::new();
  std::hash::Hash::hash(&fname, &mut hasher);
  std::hash::Hash::hash(&mtime, &mut hasher);
  std::hash::Hash::hash(&md.len(), &mut hasher);
  // V1.1.18（A3）：把缩略图边长纳入 key，旧的 480px 缓存自动换代成 360px 小图。
  std::hash::Hash::hash(&MEDIA_THUMB_MAX_EDGE, &mut hasher);
  let key = format!("t{:x}.jpg", std::hash::Hasher::finish(&hasher));
  Some(thumbs_dir()?.join(key))
}

fn load_jpeg_thumb(path: &Path) -> Option<slint::Image> {
  let reader = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?;
  let img = reader.decode().ok()?.to_rgba8();
  if img.width() == 0 || img.height() == 0 {
    return None;
  }
  Some(rgba_to_slint(&img))
}

static THUMB_QUEUE: Mutex<std::collections::VecDeque<(String, PathBuf)>> = Mutex::new(std::collections::VecDeque::new());
static THUMB_INFLIGHT: Mutex<Option<HashSet<String>>> = Mutex::new(None);
/// V1.1.21（第 1 项）：坏图黑名单（解码或写缩略图失败一次即拉黑，上限 2000 条）—— 后续绝不自动重入队。
static THUMB_FAILED: Mutex<Option<HashSet<String>>> = Mutex::new(None);
static THUMB_ACTIVE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static THUMB_DONE_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static THUMB_REFRESH_PENDING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// V1.1.18（第 2 项）：缺缩略图时派后台线程（同时最多 2 路）解码缩放 → 写磁盘 .jpg → 完成后通知 UI 刷入。
fn enqueue_thumb_decode(orig: String, dest: PathBuf) {
  if THUMB_FAILED
    .lock()
    .unwrap_or_else(|e| e.into_inner())
    .as_ref()
    .is_some_and(|s| s.contains(&orig))
  {
    return;
  }
  {
    let mut g = THUMB_INFLIGHT.lock().unwrap_or_else(|e| e.into_inner());
    let set = g.get_or_insert_with(HashSet::new);
    if !set.insert(orig.clone()) {
      return;
    }
  }
  THUMB_QUEUE.lock().unwrap_or_else(|e| e.into_inner()).push_back((orig, dest));
  pump_thumb_workers();
}

fn pump_thumb_workers() {
  use std::sync::atomic::Ordering;
  loop {
    if THUMB_ACTIVE.load(Ordering::SeqCst) >= 1 {
      break;
    }
    let next = THUMB_QUEUE.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
    let Some((orig, dest)) = next else { break };
    THUMB_ACTIVE.fetch_add(1, Ordering::SeqCst);
    std::thread::spawn(move || {
      // 解码 → 等比缩到最长边 360px → 转 RGB8 后编码 JPEG（quality 80）→ 原子写盘；临时缓冲立刻 drop
      // V1.1.19（第 10 项）：每张缩略图生成完毕立刻释放全部中间缓冲，并写 click.log 一行极轻统计。
      let mut ok_write = false;
      if let Some(rgba) = decode_scaled_image(&orig, MEDIA_THUMB_MAX_EDGE) {
        if let Some(parent) = dest.parent() {
          let _ = std::fs::create_dir_all(parent);
        }
        let mut out: Vec<u8> = Vec::new();
        let mut ok_enc = false;
        {
          let rgb = image::DynamicImage::ImageRgba8(rgba).into_rgb8();
          let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 80);
          ok_enc = enc.encode_image(&rgb).is_ok();
          drop(rgb);
        }
        if ok_enc && !out.is_empty() {
          let tmp = dest.with_extension("jpg.tmp");
          if std::fs::write(&tmp, &out).is_ok() && std::fs::rename(&tmp, &dest).is_ok() {
            ok_write = true;
          } else {
            let _ = std::fs::remove_file(&tmp);
          }
        }
        drop(out);
      }
      let fname_log = dest
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
      if ok_write {
        click_log("thumb-write-ok", &format!("{} <- {}", fname_log, Path::new(&orig).file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()));
        if let Some(set) = THUMB_INFLIGHT.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
          set.remove(&orig);
        }
        THUMB_ACTIVE.fetch_sub(1, Ordering::SeqCst);
        THUMB_DONE_GEN.fetch_add(1, Ordering::SeqCst);
        // V1.1.18（A3）：每批压缩完退回空闲工作集。
        trim_working_set();
        schedule_thumb_ui_refresh();
      } else {
        // V1.1.21（第 1 项）：失败一次即进入 THUMB_FAILED 黑名单 —— 后续绝不自动重入队；
        // 失败分支绝不 +1 THUMB_DONE_GEN、绝不 schedule_thumb_ui_refresh()（否则 refresh 看到仍缺缩略图又立刻重解 → 每秒 1 次死循环）。
        // UI 保持占位图标 + 「下载」按钮，不再卡加载页。
        click_log("thumb-write-err", &orig);
        if let Some(set) = THUMB_INFLIGHT.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
          set.remove(&orig);
        }
        {
          let mut g = THUMB_FAILED.lock().unwrap_or_else(|e| e.into_inner());
          let set = g.get_or_insert_with(HashSet::new);
          if set.len() >= 2000 {
            set.clear();
          }
          set.insert(orig.clone());
        }
        THUMB_ACTIVE.fetch_sub(1, Ordering::SeqCst);
      }
      pump_thumb_workers();
    });
  }
}

/// V1.1.20（空转清理）：彻底删掉常驻 260ms 轮询线程 —— 缩略图解码完成时直接从工作线程投递到 UI 事件循环通知刷新
/// （AtomicBool 合并去重，多张同时完成只投递一次），零空醒、零常驻线程。
fn schedule_thumb_ui_refresh() {
  use std::sync::atomic::Ordering;
  if THUMB_REFRESH_PENDING.swap(true, Ordering::SeqCst) {
    return;
  }
  let posted = slint::invoke_from_event_loop(|| {
    THUMB_REFRESH_PENDING.store(false, Ordering::SeqCst);
    // V1.1.18（A3）：解码完后先退回空闲工作集，再刷 UI。
    trim_working_set();
    refresh_from_any_thread();
  });
  if posted.is_err() {
    THUMB_REFRESH_PENDING.store(false, Ordering::SeqCst);
  }
}

fn lru_insert_media(h: &mut UiHandles, key: &str, img: slint::Image) {
  if let Some(pos) = h.media_order.iter().position(|k| k == key) {
    h.media_order.remove(pos);
  }
  h.media_order.push_back(key.to_string());
  h.media_imgs.insert(key.to_string(), img);
  // V1.1.18（第 3 项）：按访问顺序真正淘汰最旧 1 张，绝不再整表 .clear()
  while h.media_order.len() > MEDIA_IMG_CACHE_MAX {
    if let Some(old) = h.media_order.pop_front() {
      h.media_imgs.remove(&old);
    }
  }
}

/// V1.1.18（第 1–3 项）：取缩略图 —— 内存 LRU → 磁盘 480px .jpg → 后台异步生成；缺图先返回空占位，绝不阻塞主线程解码原图。
fn media_image(h: &mut UiHandles, path: &str) -> slint::Image {
  if path.is_empty() {
    return slint::Image::default();
  }
  if let Some(img) = h.media_imgs.get(path).cloned() {
    if img.size().width > 0 {
      THUMB_HIT_CNT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
      if let Some(pos) = h.media_order.iter().position(|k| k == path) {
        if let Some(k) = h.media_order.remove(pos) {
          h.media_order.push_back(k);
        }
      }
      return img;
    }
  }
  // V1.1.21（第 1 项）：已在坏图黑名单里的原图一律直接返回空占位（UI 显示占位图标 + 下载按钮），绝不再自动重解。
  if THUMB_FAILED
    .lock()
    .unwrap_or_else(|e| e.into_inner())
    .as_ref()
    .is_some_and(|s| s.contains(path))
  {
    return slint::Image::default();
  }
  let Some(dest) = thumb_disk_path(path) else {
    // 文件不存在 / 已失效：零成本返回空占位（不再同步解码）
    return slint::Image::default();
  };
  if dest.is_file() {
    if let Some(img) = load_jpeg_thumb(&dest) {
      THUMB_HIT_CNT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
      click_log("thumb-hit", &dest.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default());
      lru_insert_media(h, path, img.clone());
      return img;
    }
    // 磁盘缩略图损坏读不出来：删掉它再按原图重新生成（若原图也解不了，失败分支会拉黑，不再循环）。
    let _ = std::fs::remove_file(&dest);
  }
  THUMB_MISS_CNT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
  click_log("thumb-miss", &Path::new(path).file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default());
  enqueue_thumb_decode(path.to_string(), dest);
  slint::Image::default()
}

/// V1.1.18（第 4 项）：Windows 主动回收空闲工作集 —— 任务管理器内存数字立刻回落（kernel32，无需新 crate）。
#[cfg(windows)]
pub fn trim_working_set() {
  #[link(name = "kernel32")]
  extern "system" {
    fn GetCurrentProcess() -> *mut core::ffi::c_void;
    fn SetProcessWorkingSetSize(h: *mut core::ffi::c_void, min: usize, max: usize) -> i32;
  }
  unsafe {
    SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
  }
}

#[cfg(not(windows))]
pub fn trim_working_set() {}

/// V1.1.22（第 7 项）：用 Windows 系统默认播放器打开本地视频 / 音频文件（ShellExecuteW "open"）。
/// 零额外依赖（复用已引入的 windows crate）、零常驻内存，不塞 ffmpeg / 解码器 / WebView2。
/// 返回 true 表示系统已接受打开请求（ShellExecuteW 返回值 > 32）。
/// V1.1.23：修复 ShellExecuteW 返回 3（ERROR_PATH_NOT_FOUND）——呼唤前先规范化路径（去 \\?\ 长路径前缀、
/// `/` 全转 `\`、确认 is_file() 非空）；ShellExecuteW 失败时兑底 cmd /C start（CREATE_NO_WINDOW）。
#[cfg(windows)]
fn normalize_shell_path(raw: &str) -> String {
  let mut p = raw.trim().trim_matches('"').to_string();
  // 1) 去掉 canonicalize 的 \\?\ 长路径前缀（UNC: \\?\UNC\server → \\server）
  if let Some(rest) = p.strip_prefix(r"\\?\UNC\") {
    p = format!(r"\\{rest}");
  } else if let Some(rest) = p.strip_prefix(r"\\?\") {
    p = rest.to_string();
  }
  // 2) 统一反斜杠（ShellExecuteW / cmd start 都只认 Windows 分隔符）
  let p = p.replace('/', r"\");
  p
}

/// 脱敏路径（仅保留末尾文件名与上一层目录，不暴露完整用户名路径）。
#[cfg(windows)]
fn sanitized_path_for_error(clean: &str) -> String {
  let path = Path::new(clean);
  let name = path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
  let parent = path
    .parent()
    .and_then(|p| p.file_name())
    .map(|s| s.to_string_lossy().to_string())
    .unwrap_or_default();
  if parent.is_empty() {
    name
  } else {
    format!("…\\{parent}\\{name}")
  }
}

#[cfg(windows)]
fn open_with_default_player(path: &str) -> Result<(), String> {
  use windows::core::HSTRING;
  use windows::Win32::UI::Shell::ShellExecuteW;
  use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
  let clean = normalize_shell_path(path);
  if clean.is_empty() || !Path::new(&clean).is_file() {
    return Err(format!(
      "文件不存在或已被清理（{}），请点右侧「下载」按钮重新保存到本机",
      sanitized_path_for_error(&clean)
    ));
  }
  let op = HSTRING::from("open");
  let file = HSTRING::from(clean.as_str());
  let h = unsafe {
    ShellExecuteW(
      None,
      &op,
      &file,
      windows::core::PCWSTR::null(),
      windows::core::PCWSTR::null(),
      SW_SHOWNORMAL,
    )
  };
  let code = h.0 as isize;
  if code > 32 {
    return Ok(());
  }
  // 兑底：cmd /C start "" "<clean>"（CREATE_NO_WINDOW 0x08000000，不弹黑框）
  #[cfg(windows)]
  let started = {
    use std::os::windows::process::CommandExt;
    std::process::Command::new("cmd.exe")
      .args(["/C", "start", "", clean.as_str()])
      .creation_flags(0x0800_0000)
      .spawn()
      .is_ok()
  };
  if started {
    return Ok(());
  }
  // 仍失败：定位到文件所在目录（explorer /select），并提示点气泡右侧「下载」按钮另存再开
  let _ = std::process::Command::new("explorer.exe")
    .arg(format!("/select,{}", clean))
    .spawn();
  Err(format!(
    "ShellExecuteW 返回 {code}（系统未接受打开请求，可能无关联播放器）；已定位到文件所在目录，请点右侧「下载」按钮另存后再打开（{}）",
    sanitized_path_for_error(&clean)
  ))
}

#[cfg(not(windows))]
fn open_with_default_player(_path: &str) -> Result<(), String> {
  Err("仅 Windows 支持系统默认播放器打开".to_string())
}

static INLINE_DOC_FILES: Mutex<Option<HashMap<u64, String>>> = Mutex::new(None);

/// V1.1.19（第 12 项）：内联文本附件只落一次临时文件并记住路径 —— 每次 refresh / 切会话不再把整份 Word/文本正文
/// 反复 base64 编码塞进 MsgItem（旧逻辑切到带 Word 文档的会话会瞬时飙升几百 MB）。
fn inline_doc_file_for_body(body: &str) -> Option<String> {
  use std::hash::Hasher as _;
  let mut hasher = std::collections::hash_map::DefaultHasher::new();
  std::hash::Hash::hash(body, &mut hasher);
  let key = hasher.finish();
  if let Ok(g) = INLINE_DOC_FILES.lock() {
    if let Some(m) = g.as_ref() {
      if let Some(p) = m.get(&key) {
        if Path::new(p).is_file() {
          return Some(p.clone());
        }
      }
    }
  }
  let tmp_dir = MEDIA_TMP_DIR
    .lock()
    .ok()
    .and_then(|g| g.clone())
    .unwrap_or_else(|| std::env::temp_dir().join("alan-slint-media"));
  let _ = std::fs::create_dir_all(&tmp_dir);
  let path = tmp_dir.join(format!("id{key:x}.txt"));
  if !path.is_file() {
    if std::fs::write(&path, body.as_bytes()).is_err() {
      return None;
    }
    click_log("inline-doc-file", &format!("{} bytes={}", path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(), body.len()));
  }
  let pstr = path.to_string_lossy().to_string();
  if let Ok(mut g) = INLINE_DOC_FILES.lock() {
    let m = g.get_or_insert_with(HashMap::new);
    // V1.1.22（第 3 项）：长期运行封顶 ≤ 200 条，超限先淘汰一半旧项
    if m.len() >= 200 && !m.contains_key(&key) {
      let victims: Vec<u64> = m.keys().take(100).cloned().collect();
      for k in victims {
        m.remove(&k);
      }
    }
    m.insert(key, pstr.clone());
  }
  Some(pstr)
}

/// V1.1.16（第 5 项）：用户气泡里的内联文本附件（inline-doc:<base64> 或 inline-doc-file:<path>）解析到本地文件。
fn inline_doc_to_file(url: &str) -> Option<String> {
  if let Some(p) = url.strip_prefix("inline-doc-file:") {
    let p = p.trim();
    if !p.is_empty() && Path::new(p).is_file() {
      return Some(p.to_string());
    }
    return None;
  }
  use base64::Engine as _;
  let b64 = url.strip_prefix("inline-doc:")?.trim();
  let payload: String = b64.chars().filter(|c| !c.is_whitespace()).collect();
  let bytes = base64::engine::general_purpose::STANDARD
    .decode(payload.as_bytes())
    .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(payload.as_bytes()))
    .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(payload.as_bytes()))
    .ok()?;
  if bytes.is_empty() {
    return None;
  }
  let tmp_dir = MEDIA_TMP_DIR
    .lock()
    .ok()
    .and_then(|g| g.clone())
    .unwrap_or_else(|| std::env::temp_dir().join("alan-slint-media"));
  let _ = std::fs::create_dir_all(&tmp_dir);
  let mut hasher = std::collections::hash_map::DefaultHasher::new();
  std::hash::Hash::hash(&url, &mut hasher);
  let path = tmp_dir.join(format!("i{:x}.bin", std::hash::Hasher::finish(&hasher)));
  if !path.exists() && std::fs::write(&path, &bytes).is_err() {
    return None;
  }
  Some(path.to_string_lossy().to_string())
}

/// V1.1.16（第 6 项）：切走会话 / 最小化到托盘时立刻释放所有气泡缩略图（含消息模型里持有的图片引用）。
pub fn release_media_image_cache() {
  UI.with(|cell| {
    if let Ok(mut borrow) = cell.try_borrow_mut() {
      if let Some(h) = borrow.as_mut() {
        h.media_imgs.clear();
        h.media_order.clear();
        h.styled.clear();
        h.msg_models = std::array::from_fn(|_| None);
        h.msg_ids = std::array::from_fn(|_| Vec::new());
        h.msg_ticks = std::array::from_fn(|_| Vec::new());
        h.msg_src_ok = [false; 4];
        h.msg_src_sig = [0; 4];
        if let Some(ui) = h.ui.upgrade() {
          let app = ui.global::<App>();
          app.set_messages_0(ModelRc::new(VecModel::from(Vec::<MsgItem>::new())));
          app.set_messages_1(ModelRc::new(VecModel::from(Vec::<MsgItem>::new())));
          app.set_messages_2(ModelRc::new(VecModel::from(Vec::<MsgItem>::new())));
          app.set_messages_3(ModelRc::new(VecModel::from(Vec::<MsgItem>::new())));
        }
      }
    }
  });
  // V1.1.18（第 4 项）：释放缩略图后立刻回收空闲工作集
  trim_working_set();
}

/// V1.1.16（第 6 项）：从托盘恢复窗口后，在 UI 线程重新刷新一次（重建被释放的气泡缩略图）。
pub fn refresh_from_any_thread() {
  if let Some(ctx) = CTX_FOR_MEDIA.lock().ok().and_then(|g| g.clone()).and_then(|w| w.upgrade()) {
    let _ = slint::invoke_from_event_loop(move || {
      refresh_now(&ctx);
    });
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
  let mut all: Vec<Value> = Vec::new();
  all.extend(older);
  all.extend(msgs.iter().cloned());
  // V1.1.14：整条气泡重复去重（同角色 / 同发送者 / 规范化正文相同 / 2.5 秒时间窗内只保留一条）
  {
    let mut kept: Vec<Value> = Vec::with_capacity(all.len());
    for m in all.into_iter() {
      let dup = kept.last().is_some_and(|prev| {
        let same_role = jstr(prev, "role") == jstr(&m, "role");
        let same_sender = jstr(prev, "sender") == jstr(&m, "sender");
        let norm = |x: &Value| jstr(x, "content").trim().to_string();
        let pa = norm(prev);
        let pb = norm(&m);
        if pa.is_empty() || pa != pb {
          return false;
        }
        let ta = prev.get("createdAtMs").and_then(Value::as_u64).unwrap_or(0);
        let tb = m.get("createdAtMs").and_then(Value::as_u64).unwrap_or(0);
        same_role && same_sender && ta > 0 && tb > 0 && ta.abs_diff(tb) <= 2500
      });
      if !dup {
        kept.push(m);
      }
    }
    all = kept;
  }
  // V1.1.4：公用渲染层排序兜底 —— 渲染前按 createdAtMs 稳定升序排序。
  // createdAtMs 为 0 的消息沿用「它前面最近一条的有效时间」作为排序键（保持原有相对位置，不跑到最前也不倒挂）。
  {
    let mut key_ts: Vec<u64> = Vec::with_capacity(all.len());
    let mut carry: u64 = 0;
    for m in &all {
      let t = m.get("createdAtMs").and_then(Value::as_u64).unwrap_or(0);
      if t > 0 {
        carry = t;
      }
      key_ts.push(if t > 0 { t } else { carry });
    }
    let mut order: Vec<usize> = (0..all.len()).collect();
    order.sort_by(|&a, &b| key_ts[a].cmp(&key_ts[b]).then(a.cmp(&b)));
    // V1.1.19（第 14 项）：零拷贝重排（Option::take 移动，不再整批 clone）
    let mut slots_tmp: Vec<Option<Value>> = all.into_iter().map(Some).collect();
    let mut sorted: Vec<Value> = Vec::with_capacity(order.len());
    for i in order {
      if let Some(v) = slots_tmp[i].take() {
        sorted.push(v);
      }
    }
    all = sorted;
  }
  // V1.1.19（第 14 项）：切会话默认只渲染最新 20 条；顶部「加载更早消息」每点一次再往前展开 20 条。
  let total_sorted = all.len();
  let view_limit = g.state.older_limit.get(key).copied().unwrap_or(20).max(20);
  let truncated_in_memory = total_sorted > view_limit;
  if truncated_in_memory {
    all = all.split_off(total_sorted - view_limit);
  }
  let has_older_more = history_start > 0
    || !g.state.older_done.contains(key)
    || g.state.older_cursor.get(key).copied().unwrap_or(0) > 0
    || truncated_in_memory;
  if has_older_more && (truncated_in_memory || history_start > 0 || g.state.older_cursor.get(key).copied().unwrap_or(0) > 0) {
    out.push(MsgItem {
      id: SharedString::from("load-older"),
      slot: slot_i as i32,
      kind: 3,
      hint: SharedString::from("加载更早消息"),
      tick: 1,
      ..msg_default(slot_i as i32)
    });
  }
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
    // V1.1.4：时间分隔线跟随真实排序后的时间生成；0 时间戳沿用前一条有效时间（没有则用当前时间），
    // 不再用 max(prev_ts) 掩盖倒挂（排序已在上方稳定完成）。
    let ts = if raw_ts > 0 { raw_ts } else if prev_ts > 0 { prev_ts } else { fallback_now };
    prev_ts = ts;
    if last_divider_ts == 0 || ts.saturating_sub(last_divider_ts) >= 5 * 60_000 || !same_day(last_divider_ts, ts) {
      let div_ts = ts;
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
    // v39.7.5：手动停止 = 中性「已停止生成」，不标红、不出重试
    let is_stopped = status_raw == "error"
      && (error.contains("手动停止") || error.contains("已停止生成") || error.contains("已取消生成") || error.contains("stop"));
    if is_stopped {
      content = "已停止生成".to_string();
    }
    // Muse：剥离内部 widget 标签 [[hatch_widget:…]]
    if !is_own {
      let pid_here = if kind == 'a' { a.clone() } else { String::new() };
      if pid_here == "muse" {
        content = strip_internal_widget_tags(&content);
      }
      // V1.1.14：助手气泡内连续重复行折叠（防流式累加 / 终稿回填把同一句拼两次）
      content = dedupe_consecutive_duplicate_lines(&content);
    }
    let has_body = !content.trim().is_empty();
    let (status_kind, status_text): (i32, String) = if fallback || is_stopped {
      (0, if is_stopped && !fallback { "已停止生成".to_string() } else { String::new() })
    } else {
      match status_raw {
        "sending" => (1, if is_own { "发送中…".to_string() } else { "思考中…".to_string() }),
        "streaming" => (2, "输入中…".to_string()),
        "queued" => (3, "排队中…".to_string()),
        "waiting_approval" => (4, "待授权确认".to_string()),
        "needs_auth" => (5, "需重新授权".to_string()),
        "error" => (6, "发送失败".to_string()),
        _ => (0, String::new()),
      }
    };
    let media: Vec<Value> = m.get("media").and_then(Value::as_array).cloned().unwrap_or_default();
    let mut media_count = media.len();
    let mut media_fields: Vec<(String, String, String, String, String, String)> = Vec::new();
    let mut media_ext: [String; 3] = Default::default();
    let mut media_snip: [String; 3] = Default::default();
    for md in media.iter().take(3) {
      let raw_local = md.get("localPath").and_then(Value::as_str).unwrap_or("").to_string();
      // V1.1.15：localPath 可能是纯文件名（在 <app_data_dir>/media_cache/ 下）——统一解析回真实路径
      let local = if raw_local.is_empty() {
        raw_local
      } else {
        resolve_media_cache_path(&raw_local).unwrap_or(raw_local)
      };
      let url = md.get("url").and_then(Value::as_str).unwrap_or("").to_string();
      let thumb_src = if !local.is_empty() { local.clone() } else { url.clone() };
      let nm = human_media_name(md);
      let ext = {
        let e = nm.rsplit('.').next().unwrap_or("").to_uppercase();
        if e.len() >= 1 && e.len() <= 4 && e != nm.to_uppercase() { e } else { String::new() }
      };
      let raw_snip = md.get("snippet").and_then(Value::as_str)
        .or_else(|| md.get("text").and_then(Value::as_str))
        .or_else(|| md.get("content").and_then(Value::as_str))
        .unwrap_or("");
      let snip = sanitize_doc_snippet(raw_snip);
      let idx = media_fields.len();
      if idx < 3 { media_ext[idx] = ext; media_snip[idx] = snip; }
      media_fields.push((
        jstr(md, "kind").to_string(),
        nm,
        format_bytes(md.get("sizeBytes").and_then(Value::as_u64).unwrap_or(0)),
        local,
        jstr(md, "kind").to_string(),
        format!("{}\u{1}{}", url, thumb_src),
      ));
    }
    while media_fields.len() < 3 {
      media_fields.push(Default::default());
    }
    // 图片内联缩略图（本地已缓存路径才加载，缺图不阻塞）
    let mut media_img_list: [slint::Image; 3] = [slint::Image::default(), slint::Image::default(), slint::Image::default()];
    for mi in 0..3 {
      if media_fields[mi].0 == "image" {
        let mut local = media_fields[mi].3.clone();
        let url0 = media_fields[mi].5.split('\u{1}').next().unwrap_or("").to_string();
        if local.is_empty() {
          if let Some(p) = media_url_local_get(&url0) {
            local = p;
          }
        }
        // V1.1.6：Cue 图片（data:image/...;base64）落盘后直接内联渲染，不再停在灰占位框
        if local.is_empty() && url0.starts_with("data:image/") {
          if let Some(p) = data_url_image_to_file(&url0) {
            local = p;
          }
        }
        if !local.is_empty() && Path::new(&local).exists() {
          media_img_list[mi] = media_image(h, &local);
        } else if local.is_empty() && (url0.starts_with("http://") || url0.starts_with("https://")) {
          let first = media_fetch_tried_insert(&url0);
          if first {
            let name = media_fields[mi].1.clone();
            let pid = if kind == 'a' { a.clone() } else { String::new() };
            let uuid = if kind == 'a' { b.clone() } else { String::new() };
            let tmp_dir = MEDIA_TMP_DIR
              .lock()
              .ok()
              .and_then(|g| g.clone())
              .unwrap_or_else(|| std::env::temp_dir().join("alan-slint-media"));
            let url_sp = url0.clone();
            let _ = tauri::async_runtime::spawn(fetch_and_store_media(url_sp, name, pid, uuid, tmp_dir));
          }
        }
      }
    }
    // V1.1.14：不仅图片，视频 / 音频 / 文档等附件在未缓存且带 http(s) 地址时也后台静默缓存（复用该账号自己的代理与核心安全上限）
    for mi in 0..3 {
      if media_fields[mi].0.is_empty() || media_fields[mi].0 == "image" {
        continue;
      }
      // V1.1.16（第 7 项）：非图片附件同样走 resolve_media_cache_path（纯文件名拼回缓存目录），
      // 已缓存的文件不再被误判为「未缓存」而重复后台静默下载。
      if !media_fields[mi].3.is_empty() && resolve_media_cache_path(&media_fields[mi].3).is_some() {
        continue;
      }
      let url0 = media_fields[mi].5.split('\u{1}').next().unwrap_or("").to_string();
      if url0.starts_with("http://") || url0.starts_with("https://") {
        let first = media_fetch_tried_insert(&url0);
        if first {
          let name = media_fields[mi].1.clone();
          let pid = if kind == 'a' { a.clone() } else { String::new() };
          let uuid = if kind == 'a' { b.clone() } else { String::new() };
          let tmp_dir = MEDIA_TMP_DIR
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .unwrap_or_else(|| std::env::temp_dir().join("alan-slint-media"));
          let _ = tauri::async_runtime::spawn(fetch_and_store_media(url0, name, pid, uuid, tmp_dir));
        }
      }
    }
    let mut media_extra = if media_count > 3 {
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
      // TL-05：用户气泡内联文本附件 → 剥离正文并渲染内联文件卡片（原始 content/复制/引用仍保留全文）
      let (cleaned, inline_atts) = split_user_inline_attachments(&body_text);
      if !inline_atts.is_empty() {
        body_text = cleaned;
        for (nm, ibody) in inline_atts {
          // 找到空的 media 槽位（最多 3 个）
          let mut placed = false;
          if let Some(idx_pl) = media_fields.iter().position(|x| x.0.is_empty()) {
            let file_ref = inline_doc_file_for_body(&ibody).unwrap_or_default();
            media_fields[idx_pl] = (
              "file".to_string(),
              nm.clone(),
              format_bytes(ibody.len() as u64),
              String::new(),
              "inline".to_string(),
              format!("inline-doc-file:{file_ref}\u{1}"),
            );
            media_ext[idx_pl] = {
              let e = nm.rsplit('.').next().unwrap_or("").to_uppercase();
              if e.len() >= 1 && e.len() <= 4 && e != nm.to_uppercase() { e } else { "TXT".to_string() }
            };
            media_snip[idx_pl] = sanitize_doc_snippet(&ibody);
            placed = true;
          }
          if placed {
            media_count += 1;
          }
        }
      }
    }
    // R7：旧版历史里的二进制乱码围栏折叠为一句提示
    if !is_own {
      body_text = fold_legacy_binary_garbage(&body_text);
    }
    // V1.1.13：围栏代码块单独抽出交给原生 CodeBlock 渲染（语言标签 + 一键复制），剩余正文走 Markdown 气泡文本
    let (body_prose, code_blocks) = extract_fenced_code_blocks(&body_text);
    let has_body_final = !body_prose.trim().is_empty() || !code_blocks.is_empty();
    let body = if !body_prose.trim().is_empty() {
      styled_for(h, &id, &body_prose)
    } else {
      slint::StyledText::default()
    };
    let code_items: Vec<CodeItem> = code_blocks
      .iter()
      .enumerate()
      .map(|(ci, (lang, code))| CodeItem {
        id: SharedString::from(format!("{id}:c{ci}")),
        lang: SharedString::from(lang.clone()),
        code: SharedString::from(code.clone()),
      })
      .collect();
    let codes: ModelRc<CodeItem> = ModelRc::new(VecModel::from(code_items));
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
        let (glyph, col) = resolve_cue_avatar_full(&g.state.prefs.cue_avatars, &cue_agent_uid, &cue_agent_name, Some(p));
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
    // 兜底：头像圆圈里只放单个字符（绝不把整串名字/邮箱塞进圆圈被裁切）
    if !is_own && avatar_glyph.is_empty() {
      let base = if sender.trim().is_empty() { "AI" } else { sender.trim() };
      avatar_glyph = initial_of(base);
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
    let show_retry = !is_own && status_raw == "error" && !fallback && !is_stopped;
    let show_sync = false;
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
    // V1.1.19（第 10 项）：缩略图就绪状态纳入 tick —— 后台生成完毕刷新时能真正把行更新为带图状态（不再卡灰框）。
    let img_ready_bits: i32 = (0..3)
      .map(|mi| if media_img_list.get(mi).map(|im| im.size().width > 0).unwrap_or(false) { 1 << mi } else { 0 })
      .sum();
    let tick: i32 = (content.len() as i32).wrapping_mul(31)
      + (status_raw.len() as i32)
      + if read { 7 } else { 0 }
      + if checked.contains(&id) { 13 } else { 0 }
      + if multi { 17 } else { 0 }
      + img_ready_bits * 131;
    out.push(MsgItem {
      id: SharedString::from(id.clone()),
      slot: slot_i as i32,
      kind: if is_own { 0 } else { 1 },
      sender: SharedString::from(sender.clone()),
      avatar_glyph: SharedString::from(avatar_glyph.clone()),
      avatar_color: avatar_col,
      body,
      has_body: has_body_final,
      codes,
      raw: SharedString::from(content.clone()),
      status_kind,
      status_text: SharedString::from(status_text),
      error_text: SharedString::from(if fallback || is_stopped { String::new() } else { error.clone() }),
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
      m1_img: media_img_list[0].clone(),
      m2_img: media_img_list[1].clone(),
      m3_img: media_img_list[2].clone(),
      m1_ext: SharedString::from(media_ext[0].clone()),
      m1_snip: SharedString::from(media_snip[0].clone()),
      m2_ext: SharedString::from(media_ext[1].clone()),
      m2_snip: SharedString::from(media_snip[1].clone()),
      m3_ext: SharedString::from(media_ext[2].clone()),
      m3_snip: SharedString::from(media_snip[2].clone()),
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
  // IX-23 乐观上屏：已发送但正式快照尚未回显的我方气泡 + 「思考中…」占位（对齐 DirectChatPane.tsx:180-260）
  if let Some(list) = g.state.optimistic.get(key) {
    for o in list.iter() {
      let echoed = msgs.iter().any(|m| {
        jstr(m, "role") == "user"
          && jstr(m, "content").trim() == o.content.trim()
          && m.get("createdAtMs").and_then(Value::as_u64).unwrap_or(0) + 2000 >= o.created
      });
      if echoed {
        continue;
      }
      out.push(MsgItem {
        id: SharedString::from(o.id.clone()),
        slot: slot_i as i32,
        kind: 0,
        sender: SharedString::from("我"),
        avatar_glyph: SharedString::from("我"),
        avatar_color: slint::Color::from_rgb_u8(0, 122, 255),
        body: styled_for(h, &o.id, &o.content),
        has_body: !o.content.trim().is_empty(),
        raw: SharedString::from(o.content.clone()),
        status_kind: 1,
        status_text: SharedString::from("发送中…"),
        is_own: true,
        tick: 1,
        ..msg_default(slot_i as i32)
      });
      let replied = msgs.iter().any(|m| {
        jstr(m, "role") != "user" && m.get("createdAtMs").and_then(Value::as_u64).unwrap_or(0) >= o.created
      });
      if !replied {
        out.push(MsgItem {
          id: SharedString::from(format!("optim-think-{}", o.id)),
          slot: slot_i as i32,
          kind: 1,
          sender: SharedString::from("AI"),
          avatar_glyph: SharedString::from("A"),
          avatar_color: avatar_color(if kind == 'a' { &a } else { "" }),
          status_kind: 2,
          status_text: SharedString::from("思考中…"),
          pending_text: SharedString::from("已建立连接，正在思考…"),
          tick: 2,
          ..msg_default(slot_i as i32)
        });
      }
    }
  }
  // 会话内搜索：仅当前激活格且搜索词非空时过滤（气泡正文包含匹配，大小写不敏感）
  let cq = g.state.chat_search.trim().to_lowercase();
  if !cq.is_empty() && slot_i == g.state.active_slot {
    out.retain(|m| (m.kind == 0 || m.kind == 1) && (m.raw.to_lowercase().contains(&cq) || m.sender.to_lowercase().contains(&cq)));
  }
  // V1.1.19（第 12 项）：切会话 / 刷新时极轻一行统计（仅当前激活槽位），方便真机 click.log 一测定音。
  if !out.is_empty() && slot_i == g.state.active_slot as usize {
    let total_chars: usize = out.iter().map(|m| m.raw.as_str().len() + m.m1_url.as_str().len() + m.m2_url.as_str().len() + m.m3_url.as_str().len()).sum();
    click_log(
      "slot-render",
      &format!(
        "slot={} key={} shown={} total={} chars={} thumbs_hit={} thumbs_miss={}",
        slot_i,
        key,
        out.len(),
        total_sorted,
        total_chars,
        THUMB_HIT_CNT.load(std::sync::atomic::Ordering::SeqCst),
        THUMB_MISS_CNT.load(std::sync::atomic::Ordering::SeqCst),
      ),
    );
  }
  out
}

/// V1.1.14：同一气泡内连续重复行去重（保守策略：只在非代码围栏内、整行去除首尾空白后完全相同、
/// 长度 ≤ 80 字符、且连续出现时折叠为一行；不触碰代码块与普通用户的重复文本）。
fn dedupe_consecutive_duplicate_lines(text: &str) -> String {
  if text.is_empty() {
    return String::new();
  }
  let mut out: Vec<&str> = Vec::new();
  let mut in_fence = false;
  let mut prev_norm: Option<String> = None;
  for raw in text.split('\n') {
    let trimmed = raw.trim();
    if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
      in_fence = !in_fence;
      prev_norm = None;
      out.push(raw);
      continue;
    }
    if !in_fence && !trimmed.is_empty() && trimmed.chars().count() <= 80 {
      if prev_norm.as_deref() == Some(trimmed) {
        // 跳过与上一行完全相同的重复行
        continue;
      }
      prev_norm = Some(trimmed.to_string());
    } else {
      prev_norm = None;
    }
    out.push(raw);
  }
  out.join("\n")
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
    codes: ModelRc::new(VecModel::<CodeItem>::from(Vec::<CodeItem>::new())),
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
    m1_img: slint::Image::default(),
    m2_img: slint::Image::default(),
    m3_img: slint::Image::default(),
    m1_ext: SharedString::default(),
    m1_snip: SharedString::default(),
    m2_ext: SharedString::default(),
    m2_snip: SharedString::default(),
    m3_ext: SharedString::default(),
    m3_snip: SharedString::default(),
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

fn hash_mix(h: &mut u64, s: &str) {
  for b in s.bytes() {
    *h = h.wrapping_mul(1099511628211) ^ (b as u64);
  }
  *h = h.wrapping_mul(1099511628211) ^ 0xff;
}
fn hash_i(h: &mut u64, v: i64) {
  *h = h.wrapping_mul(1099511628211) ^ (v as u64);
}
fn hash_b(h: &mut u64, v: bool) {
  hash_i(h, if v { 1 } else { 0 });
}
fn hash_c(h: &mut u64, c: slint::Color) {
  hash_i(h, c.as_argb_encoded() as i64);
}
fn sig_rows(rows: &[RowItem]) -> u64 {
  let mut h: u64 = 1469598103934665603;
  for r in rows {
    hash_i(&mut h, r.kind as i64);
    hash_mix(&mut h, r.key.as_str());
    hash_mix(&mut h, r.title.as_str());
    hash_mix(&mut h, r.meta.as_str());
    hash_mix(&mut h, r.preview.as_str());
    hash_mix(&mut h, r.initial.as_str());
    hash_mix(&mut h, r.avatar_glyph.as_str());
    hash_mix(&mut h, r.provider.as_str());
    hash_mix(&mut h, r.provider_label.as_str());
    hash_mix(&mut h, r.mode_label.as_str());
    hash_mix(&mut h, r.latency.as_str());
    hash_i(&mut h, r.latency_tone as i64);
    hash_mix(&mut h, r.quota.as_str());
    hash_b(&mut h, r.selected);
    hash_b(&mut h, r.opened);
    hash_b(&mut h, r.online);
    hash_i(&mut h, r.presence_tone as i64);
    hash_b(&mut h, r.collapsed);
    hash_c(&mut h, r.avatar_color);
    hash_i(&mut h, r.unread as i64);
    hash_b(&mut h, r.pinned);
    hash_b(&mut h, r.running);
    hash_b(&mut h, r.checked);
    hash_mix(&mut h, r.badge.as_str());
    hash_b(&mut h, r.removable);
    hash_b(&mut h, r.is_cue);
    hash_mix(&mut h, r.sub.as_str());
    hash_mix(&mut h, r.time.as_str());
    hash_i(&mut h, r.quota_bar as i64);
    hash_i(&mut h, r.quota_tone as i64);
    hash_mix(&mut h, r.quota_reset.as_str());
    hash_b(&mut h, r.can_proto);
    hash_b(&mut h, r.can_web);
    hash_b(&mut h, r.preview_warn);
    hash_i(&mut h, r.lit as i64);
    hash_b(&mut h, r.group_avatar);
    hash_mix(&mut h, r.ga1.as_str());
    hash_mix(&mut h, r.ga2.as_str());
    hash_mix(&mut h, r.ga3.as_str());
    hash_mix(&mut h, r.ga4.as_str());
    // V1.1.8 修复：此前只哈希了 ga1..ga4，5~9 人群聊头像格变化不会触发侧栏模型重建
    hash_mix(&mut h, r.ga5.as_str());
    hash_mix(&mut h, r.ga6.as_str());
    hash_mix(&mut h, r.ga7.as_str());
    hash_mix(&mut h, r.ga8.as_str());
    hash_mix(&mut h, r.ga9.as_str());
    hash_mix(&mut h, r.hover_status.as_str());
    hash_mix(&mut h, r.hover_tip.as_str());
    hash_b(&mut h, r.h_plan_show);
    hash_mix(&mut h, r.h_plan_label.as_str());
    hash_mix(&mut h, r.h_plan_value.as_str());
    hash_i(&mut h, r.h_plan_bar as i64);
    hash_i(&mut h, r.h_plan_tone as i64);
    hash_mix(&mut h, r.h_plan_reset.as_str());
    hash_b(&mut h, r.h_extra_show);
    hash_mix(&mut h, r.h_extra_label.as_str());
    hash_mix(&mut h, r.h_extra_value.as_str());
    hash_i(&mut h, r.h_extra_bar as i64);
    hash_i(&mut h, r.h_extra_tone as i64);
    hash_mix(&mut h, r.h_extra_reset.as_str());
  }
  h
}
fn sig_slots(slots: &[SlotItem]) -> u64 {
  let mut h: u64 = 1469598103934665603;
  for r in slots {
    hash_i(&mut h, r.slot as i64);
    hash_i(&mut h, r.kind as i64);
    hash_mix(&mut h, r.key.as_str());
    hash_mix(&mut h, r.title.as_str());
    hash_mix(&mut h, r.provider.as_str());
    hash_mix(&mut h, r.initial.as_str());
    hash_mix(&mut h, r.avatar_glyph.as_str());
    hash_c(&mut h, r.avatar_color);
    hash_i(&mut h, r.presence_tone as i64);
    hash_mix(&mut h, r.mode.as_str());
    hash_b(&mut h, r.supports_mode);
    hash_mix(&mut h, r.quota.as_str());
    hash_mix(&mut h, r.node.as_str());
    hash_mix(&mut h, r.fp_seed.as_str());
    hash_b(&mut h, r.fp_running);
    hash_mix(&mut h, r.fp_status.as_str());
    hash_mix(&mut h, r.fp_proxy.as_str());
    hash_mix(&mut h, r.fp_timezone.as_str());
    hash_mix(&mut h, r.fp_lang.as_str());
    hash_b(&mut h, r.auth_offline);
    hash_b(&mut h, r.is_cue);
    hash_b(&mut h, r.is_auth_window_provider);
    hash_mix(&mut h, r.hint.as_str());
    hash_b(&mut h, r.hint_ok);
    hash_b(&mut h, r.busy);
    hash_b(&mut h, r.has_topic);
    hash_mix(&mut h, r.topic_title.as_str());
    hash_mix(&mut h, r.cue_agent_uid.as_str());
    hash_mix(&mut h, r.cue_agent_name.as_str());
    hash_i(&mut h, if r.cue_agent_is_channel { 1 } else { 0 });
    hash_i(&mut h, r.cue_agent_count as i64);
    hash_mix(&mut h, r.typing_line.as_str());
    hash_b(&mut h, r.has_quote);
    hash_mix(&mut h, r.quote_sender.as_str());
    hash_mix(&mut h, r.quote_text.as_str());
    hash_b(&mut h, r.multi);
    hash_i(&mut h, r.multi_count as i64);
    hash_mix(&mut h, r.workflow_label.as_str());
    hash_i(&mut h, r.members_count as i64);
    hash_i(&mut h, r.att_count as i64);
    hash_b(&mut h, r.selected);
    hash_b(&mut h, r.can_pick);
    hash_mix(&mut h, r.wait_state.as_str());
  }
  h
}
fn sig_atts(atts: &[AttItem]) -> u64 {
  let mut h: u64 = 1469598103934665603;
  for r in atts {
    hash_mix(&mut h, r.id.as_str());
    hash_i(&mut h, r.slot as i64);
    hash_mix(&mut h, r.name.as_str());
    hash_mix(&mut h, r.size.as_str());
    hash_mix(&mut h, r.kind.as_str());
    hash_b(&mut h, r.reading);
  }
  h
}
fn sig_setup(rows: &[SetupRow]) -> u64 {
  let mut h: u64 = 1469598103934665603;
  for r in rows {
    hash_i(&mut h, r.kind as i64);
    hash_mix(&mut h, r.id.as_str());
    hash_mix(&mut h, r.label.as_str());
    hash_mix(&mut h, r.sub.as_str());
    hash_mix(&mut h, r.value.as_str());
    hash_b(&mut h, r.on);
    hash_b(&mut h, r.disabled);
    hash_mix(&mut h, r.group.as_str());
    hash_b(&mut h, r.collapsed);
    hash_b(&mut h, r.danger);
  }
  h
}
fn sig_nav(items: &[NavItem]) -> u64 {
  let mut h: u64 = 1469598103934665603;
  for r in items {
    hash_mix(&mut h, r.id.as_str());
    hash_mix(&mut h, r.label.as_str());
    hash_b(&mut h, r.active);
  }
  h
}

/// TL-02 Cookie 到期文案（对齐 quota.ts formatCookieExpiry）
fn cookie_expiry_text(acc: &Value) -> String {
  let pid = jstr(acc, "providerId");
  if pid == "pickle" || jstr(acc, "authState") == "logged_out" {
    return "—".to_string();
  }
  if jb(acc, "cookieSessionOnly") {
    return "仅本次会话有效".to_string();
  }
  let exp = acc.get("cookieExpiresAtMs").and_then(Value::as_u64).unwrap_or(0);
  if exp == 0 {
    return "未知".to_string();
  }
  let now = now_ms();
  if exp <= now {
    return "Cookie 已过期".to_string();
  }
  let ms = exp - now;
  let days = ms / 86_400_000;
  if days >= 365 {
    format!("约 {} 年", days / 365)
  } else if days >= 1 {
    format!("剩 {days} 天")
  } else {
    let hrs = ms / 3_600_000;
    if hrs >= 1 {
      format!("剩 {hrs} 小时")
    } else {
      format!("剩 {} 分钟", (ms / 60_000).max(1))
    }
  }
}

/// DetailDrawer（298px）模型：账号 / 群聊详情与操作（对齐 v39.7.5 DetailDrawer.tsx）
fn build_drawer(st: &AppState, snap: &Value) -> (String, String, Vec<SetupRow>) {
  let mut rows: Vec<SetupRow> = Vec::new();
  let slot = st.drawer_slot.clamp(0, 3);
  let Some(key) = st.slots[slot].clone() else {
    return ("详情".to_string(), String::new(), rows);
  };
  let (kind, a, b) = split_slot_key(&key);
  match kind {
    'g' => {
      let Some(g) = snap_group(snap, &a) else {
        return ("群聊详情".to_string(), String::new(), rows);
      };
      let name = {
        let n = jstr(g, "name");
        if n.is_empty() { "群聊".to_string() } else { n.to_string() }
      };
      let members = g.get("members").and_then(Value::as_array).cloned().unwrap_or_default();
      let hs = snap
        .get("historyStarts")
        .and_then(|h| h.get(format!("group:{a}")))
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize;
      let msgs = g.get("messages").and_then(Value::as_array).map(|x| x.len()).unwrap_or(0) + hs;
      let wf = match jstr(g, "workflowMode") {
        "review" => "串行交叉评审",
        "a2a_relay" => "接力协同 (A2A)",
        "commander" => "指挥官派活",
        _ => "并行广播",
      };
      let skills = g
        .get("sharedSkills")
        .and_then(Value::as_array)
        .map(|x| x.len())
        .or_else(|| g.get("skills").and_then(Value::as_array).map(|x| x.len()))
        .unwrap_or(0);
      rows.push(srow(0, "sec_info", "会话信息", "", "", false, false));
      rows.push(srow(3, "g_name", "群聊名称", "", &name, false, false));
      rows.push(srow(3, "g_wf", "工作流", "", wf, false, false));
      rows.push(srow(3, "g_members", "成员数量", "", &format!("{} 人", members.len()), false, false));
      rows.push(srow(3, "g_msgs", "消息数量", "", &format!("{msgs} 条"), false, false));
      rows.push(srow(3, "g_skills", "共享技能", "", &format!("已启用 {skills} 个"), false, false));
      rows.push(srow(0, "sec_members", "群成员", "", "", false, false));
      for m in &members {
        let pid = jstr(m, "providerId");
        let uuid = jstr(m, "uuid");
        let acc = snap_account(snap, &pid, &uuid);
        let nm = acc.map(alias_of).unwrap_or_else(|| format!("{pid}:{}", uuid.chars().take(6).collect::<String>()));
        let off = acc.map(|x| jstr(x, "authState") == "logged_out").unwrap_or(true);
        let sub = format!("{} · {}", provider_short(snap, &pid), if off { "已退出" } else { "在线" });
        // V1.1.4：成员行 = plain 白底灰字头像 + 平台角标 + 右侧细线 × 一键移出
        // kind 21：id 放单首字母（头像字形），value 放移出动作 id
        let mrow = srow(21, &initial_of(&nm), &nm, &sub, &format!("m:{pid}:{uuid}"), false, false);
        rows.push(mrow);
      }
      rows.push(srow(0, "sec_gops", "群操作", "", "", false, false));
      // V1.1.22（第 9 项）：群详情面板 4 个操作 id 必须带 g: 前缀（group_key）—— handle_menu_item 用 split_slot_key
      // 解析 g:<gid>；旧写法直接拼裸 gid 会被解析成空 gid 导致点按钮毫无反应。
      let gk = group_key(&a);
      rows.push(srow(4, &format!("grp:rename:{gk}"), "编辑群名与成员…", "", "", false, false));
      rows.push(srow(4, &format!("grp:workflow:{gk}"), "切换工作流…", "", "", false, false));
      rows.push(srow(6, &format!("grp:clear:{gk}"), "清空群聊记录…", "", "", false, false));
      rows.push(srow(6, &format!("grp:delete:{gk}"), "删除群聊…", "", "", false, false));
      (name, "群聊详情".to_string(), rows)
    }
    'a' => {
      let Some(acc) = snap_account(snap, &a, &b) else {
        return ("账号详情".to_string(), String::new(), rows);
      };
      let alias = alias_of(acc);
      let auth = jstr(acc, "authState");
      let platform = jstr(snap, "platform");
      let native = uses_native_direct_stage(acc, platform);
      let presence = resolve_presence(snap, acc);
      let pres_lbl = match presence {
        1 => "在线",
        2 => "额度偏低",
        3 => "已限额",
        4 => "离线 / 异常",
        _ => "待检测",
      };
      let (qlabel, _) = quota_line(acc, auth);
      rows.push(srow(0, "sec_acc", "账号", "", "", false, false));
      rows.push(srow(3, "a_name", "备注名称", "", &alias, false, false));
      rows.push(srow(3, "a_mode", "运行模式", "", if native { "协议会话" } else { "网页隔离" }, false, false));
      rows.push(srow(3, "a_state", "账号状态", "", pres_lbl, false, false));
      if !qlabel.is_empty() {
        rows.push(srow(3, "a_quota", "额度", "", &qlabel, false, false));
      }
      rows.push(srow(3, "a_cookie", "Cookie 到期", "", &cookie_expiry_text(acc), false, false));
      let added = acc.get("createdAtMs").and_then(Value::as_u64).unwrap_or(0);
      if added > 0 {
        rows.push(srow(3, "a_added", "添加时间", "", &format_conv_time(added), false, false));
      }
      rows.push(srow(0, "sec_net", "网络与环境", "", "", false, false));
      rows.push(srow(3, "a_route", "代理路由", "", &route_label(snap, acc), false, false));
      let tz0 = acc.get("timezone").and_then(Value::as_str).unwrap_or("");
      rows.push(srow(3, "a_tz", "时区", "", if tz0.is_empty() { "跟随代理 / 系统" } else { tz0 }, false, false));
      rows.push(srow(3, "a_lang", "语言", "", &lang_label(acc), false, false));
      let seed = st.fp_states.get(&b).and_then(|v| v.get("seed")).and_then(Value::as_u64).unwrap_or(0);
      let fp_text = if seed > 0 { format!("FP #{seed}") } else { "—".to_string() };
      rows.push(srow(3, "a_fp", "指纹种子", "", &fp_text, false, false));
      rows.push(srow(0, "sec_aops", "账号操作", "", "", false, false));
      rows.push(srow(4, &format!("acct:edit:{key}"), "编辑账号（备注 / 代理 / 时区 / 语言）…", "", "", false, false));
      if supports_lightweight_mode(acc, platform) {
        rows.push(srow(4, &format!("acct:mode:{key}"), if native { "切回网页模式" } else { "切到协议模式" }, "", "", false, false));
      }
      rows.push(srow(4, &format!("acct:auth:{key}"), "登录 / 重新授权…", "", "", false, false));
      rows.push(srow(4, &format!("acct:reload:{key}"), "刷新网页 / 重新检测状态", "", "", false, false));
      if is_web_capable_provider(&a) {
        rows.push(srow(4, &format!("acct:open-win:{key}"), "打开 / 置顶浏览器窗口", "", "", false, false));
        rows.push(srow(4, &format!("acct:sleep:{key}"), "休眠释放内存", "", "", false, false));
        rows.push(srow(4, &format!("acct:rotate:{key}"), "换新指纹", "", "", false, false));
      }
      rows.push(srow(4, &format!("acct:cookie:{key}"), "复制 Cookie", "", "", false, false));
      rows.push(srow(6, &format!("acct:remove:{key}"), "清除该账号数据…", "", "", false, false));
      (alias, provider_short(snap, &a), rows)
    }
    _ => ("详情".to_string(), String::new(), rows),
  }
}

fn setup_sections_for(st: &AppState, is_sync: bool) -> (Vec<NavItem>, String) {
  let cur = st.setup_section.as_str();
  // V1.1.3：对齐 v39.7.5 —— 同步是单栏卡片页（Cloudflare / Google Drive（含同步配置码）/ .maam 备份 / 允许补回），
  // 「同步配置码」不是一级菜单，不再拆成左侧一级导航。
  let defs: &[(&str, &str)] = if is_sync {
    &[("all", "同步")]
  } else {
    &[
      ("general", "常规"),
      ("appearance", "外观"),
      ("kernel", "电脑指纹内核"),
      ("mobile", "手机指纹内核"),
      ("proxy", "代理池"),
      ("optimize", "后台优化"),
      ("cache", "协议缓存"),
    ]
  };
  let fallback = defs.first().map(|(id, _)| id.to_string()).unwrap_or_default();
  let active_id = if defs.iter().any(|(id, _)| *id == cur) {
    cur.to_string()
  } else {
    fallback
  };
  let items = defs
    .iter()
    .map(|(id, label)| NavItem {
      id: SharedString::from(id.to_string()),
      label: SharedString::from(label.to_string()),
      active: active_id.as_str() == *id,
      // V1.1.18（第 18 项）：7 个苹果风极简线框图标（齿轮 / 太阳 / 显示器 / 手机 / 指南针 / 闪电 / 下载）
      glyph: SharedString::from(match *id {
        "general" => "\u{E713}",
        "appearance" => "\u{E706}",
        "kernel" => "\u{E7F4}",
        "mobile" => "\u{E8EA}",
        "proxy" => "\u{E823}",
        "optimize" => "\u{E945}",
        "cache" => "\u{E896}",
        _ => "",
      }),
    })
    .collect();
  let title = defs
    .iter()
    .find(|(id, _)| active_id.as_str() == *id)
    .map(|(_, l)| l.to_string())
    .unwrap_or_default();
  (items, title)
}

/// IX-23：正式快照回显同内容我方消息后清除乐观条目
fn prune_optimistic(st: &mut AppState) {
  if st.optimistic.is_empty() {
    return;
  }
  let Some(snap) = st.snapshot.clone() else { return };
  let keys: Vec<String> = st.optimistic.keys().cloned().collect();
  for key in keys {
    let Some(conv_key) = slot_to_conv_key(st, &snap, &key) else { continue };
    let msgs = conv_messages(&snap, &conv_key);
    let Some(list) = st.optimistic.get(&key).cloned() else { continue };
    let before = list.len();
    let kept: Vec<Optimistic> = list
      .into_iter()
      .filter(|o| {
        !msgs.iter().any(|m| {
          jstr(m, "role") == "user"
            && jstr(m, "content").trim() == o.content.trim()
            && m.get("createdAtMs").and_then(Value::as_u64).unwrap_or(0) + 2000 >= o.created
        })
      })
      .collect();
    if kept.len() != before {
      if kept.is_empty() {
        st.optimistic.remove(&key);
      } else {
        st.optimistic.insert(key, kept);
      }
    }
  }
}

/// V1.1.3：分屏格落点统一处理（Slint 指针拖拽经 App.drag-drop 进来，或旧 DropArea 回调进来）
fn apply_slot_drop(ctx: &Arc<AppCtx>, s: usize, d: &str) {
  let s = s.min(3);
  // V1.1.8：拖拽全链路埋点（click.log 的 [drag] 行：落点槽位 / 拖入内容 / 命中结果）
  click_log("drag-drop", &format!("slot={} data={} layout={}", s, d, ctx.state.lock().unwrap_or_else(|e| e.into_inner()).layout_mode));
  if let Some(from_s) = d.strip_prefix("slot:") {
    if let Ok(from) = from_s.parse::<usize>() {
      if from < 4 && from != s {
        {
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          let a = st.slots[from].clone();
          st.slots[from] = st.slots[s].clone();
          st.slots[s] = a;
          // 选中 / 激活索引同步迁移
          let sa = st.split_selected[from];
          st.split_selected[from] = st.split_selected[s];
          st.split_selected[s] = sa;
          for x in st.split_sel_order.iter_mut() {
            if *x == from {
              *x = s;
            } else if *x == s {
              *x = from;
            }
          }
          if st.active_slot == from {
            st.active_slot = s;
          } else if st.active_slot == s {
            st.active_slot = from;
          }
          st.prefs_dirty = true;
        }
        refresh_now(ctx);
      }
    }
    return;
  }
  if d.starts_with("a:") || d.starts_with("g:") || d.starts_with("m:") {
    open_key_in_slot(ctx, s, d);
  }
}

/// V1.1.3：Slint 指针拖拽落点（App.drag-drop(slot, key)）：左侧账号/群聊/会话 → 分屏格，或分屏格 → 分屏格互换
pub fn drag_drop(ctx: &Arc<AppCtx>, slot: i32, key: &str) {
  let s = slot.clamp(0, 3) as usize;
  apply_slot_drop(ctx, s, key);
}

// V1.1.4：分屏格绝对几何（逻辑像素，由 Slint Pane 定时回报）—— 外部文件拖拽落点 → 命中具体槽位
static SLOT_GEOM: Mutex<[(f32, f32, f32, f32); 4]> = Mutex::new([(0.0, 0.0, 0.0, 0.0); 4]);

/// V1.1.8：松手坐标兜底命中槽位（Slint 侧 drag-slot 来不及更新的极快拖放时，用最近一次回报的槽位几何判定）
pub fn hit_slot_at(x: f32, y: f32) -> i32 {
  let g = SLOT_GEOM.lock().map(|g| *g).unwrap_or([(0.0, 0.0, 0.0, 0.0); 4]);
  for (i, (gx, gy, gw, gh)) in g.iter().enumerate() {
    if *gw > 1.0 && *gh > 1.0 && x >= *gx && x < gx + gw && y >= *gy && y < gy + gh {
      return i as i32;
    }
  }
  -1
}

pub fn set_slot_geom(slot: i32, x: f32, y: f32, w: f32, h: f32) {
  let i = slot.clamp(0, 3) as usize;
  if let Ok(mut g) = SLOT_GEOM.lock() {
    if w > 1.0 && h > 1.0 {
      g[i] = (x, y, w, h);
    }
  }
}

/// V1.1.4：外部文件从资源管理器拖到窗口（WM_DROPFILES）—— 按落点 (lx, ly) 命中 2/4 分屏具体槽位，
/// 直接把文件挂入对应槽位的附件队列；单屏命中整窗即当前槽位。
pub fn handle_os_file_drop(lx: f32, ly: f32, files: Vec<PathBuf>) {
  click_log("drop-in", &format!("files={} lx={lx:.1} ly={ly:.1}", files.len()));
  if files.is_empty() {
    return;
  }
  let ctx = CTX_FOR_MEDIA.lock().ok().and_then(|g| g.clone()).and_then(|w| w.upgrade());
  let Some(ctx) = ctx else {
    click_log("drop-err", "ctx missing");
    return;
  };
  let (layout_mode, active_slot, mut target): (i32, usize, Option<usize>) = {
    let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    let mut hit: Option<usize> = None;
    if let Ok(g) = SLOT_GEOM.lock() {
      for i in 0..4 {
        let (gx, gy, gw, gh) = g[i];
        if gw > 1.0 && gh > 1.0 && lx >= gx && lx < gx + gw && ly >= gy && ly < gy + gh {
          hit = Some(i);
          break;
        }
      }
    }
    // V1.1.6：落点命中的槽位若为空（无打开的聊天）则不作数 → 兜底挂到当前激活槽位，绝不静默地挂到空槽位没人看见
    if let Some(h) = hit {
      if st.slots[h].is_none() {
        hit = None;
      }
    }
    (st.layout_mode as i32, st.active_slot.min(3), hit)
  };
  if target.is_none() {
    // 没命中任何已回报几何：单屏回落到当前槽位；分屏用最近中心点或当前激活槽位
    target = Some(active_slot);
  }
  let slot = target.unwrap_or(0).min(3);
  // 若命中的槽位为空且当前在单屏，仍挂当前激活槽位
  let slot = if layout_mode <= 1 { active_slot } else { slot };
  // 最终兑底：目标槽位没打开会话时，找第一个有会话的槽位（单屏也适用）
  let slot = {
    let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    if st.slots[slot].is_some() {
      slot
    } else if st.slots[active_slot].is_some() {
      active_slot
    } else {
      (0..4).find(|i| st.slots[*i].is_some()).unwrap_or(slot)
    }
  };
  click_log("drop-slot", &format!("layout={layout_mode} active={active_slot} target={slot}"));
  let ctx2 = Arc::clone(&ctx);
  let rt = ctx.rt.clone();
  rt.spawn(async move {
    let (atts, skipped) = tokio::task::spawn_blocking(move || read_files_as_attachments(files))
      .await
      .unwrap_or_default();
    let _ = slint::invoke_from_event_loop(move || {
      add_pending_attachments(&ctx2, slot, atts);
      if let Some(first) = skipped.first() {
        toast_on_ui(&ctx2, first);
      }
      refresh_now(&ctx2);
    });
  });
}

/// V1.1.4：为指定槽位打开「选择账号或群聊」弹窗
fn open_split_picker_for(ctx: &Arc<AppCtx>, s: usize) {
  let s = s.min(3);
  let items: Vec<DlgItem> = {
    let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    let Some(snap) = st.snapshot.as_ref() else { return };
    let mut out: Vec<DlgItem> = Vec::new();
    if let Some(groups) = snap.get("groupChats").and_then(Value::as_array) {
      for grp in groups {
        let gid = jstr(grp, "id");
        let name = {
          let n = jstr(grp, "name");
          if n.is_empty() { "群聊".to_string() } else { n.to_string() }
        };
        let key = group_key(gid);
        let mut sub = "群聊".to_string();
        for (i, slotk) in st.slots.iter().enumerate() {
          if slotk.as_deref() == Some(key.as_str()) {
            sub = format!("群聊 · 已在第 {} 格", i + 1);
          }
        }
        out.push(DlgItem {
          id: SharedString::from(key),
          label: SharedString::from(name.clone()),
          sub: SharedString::from(sub),
          glyph: SharedString::from(initial_of(&name)),
          color: group_color(gid),
          removable: false,
          checked: false,
          danger: false,
          collapsed: false,
        });
      }
    }
    if let Some(accounts) = snap.get("accounts").and_then(Value::as_array) {
      for acc in accounts {
        let pid = jstr(acc, "providerId");
        let uuid = jstr(acc, "uuid");
        let key = account_key(pid, uuid);
        let alias = alias_of(acc);
        let mut sub = provider_short(snap, pid);
        for (i, slotk) in st.slots.iter().enumerate() {
          if slotk.as_deref() == Some(key.as_str()) {
            sub = format!("{} · 已在第 {} 格", sub, i + 1);
          }
        }
        out.push(DlgItem {
          id: SharedString::from(key),
          label: SharedString::from(alias.clone()),
          sub: SharedString::from(sub),
          glyph: SharedString::from(initial_of(&alias)),
          color: avatar_color(pid),
          removable: false,
          checked: false,
          danger: false,
          collapsed: false,
        });
      }
    }
    // V1.1.11：分屏「+ 选号」也列出邮箱账号（与 AI 账号同权）
    for a in st.mail_accounts.iter() {
      let key = format!("m:{}", a.id);
      let label = if a.alias.trim().is_empty() {
        if a.email.trim().is_empty() {
          format!("{} 邮箱", mail_provider_label(&a.provider))
        } else {
          a.email.clone()
        }
      } else {
        a.alias.clone()
      };
      let mut sub = format!("{} 邮箱", mail_provider_label(&a.provider));
      for (i, slotk) in st.slots.iter().enumerate() {
        if slotk.as_deref() == Some(key.as_str()) {
          sub = format!("{} 邮箱 · 已在第 {} 格", mail_provider_label(&a.provider), i + 1);
        }
      }
      let pv = a.provider.to_ascii_lowercase();
      let mkey = if pv == "gmail" || pv == "google" {
        "gmail"
      } else if pv == "outlook" || pv == "hotmail" || pv == "office365" {
        "outlook"
      } else {
        "mail"
      };
      out.push(DlgItem {
        id: SharedString::from(key),
        label: SharedString::from(label.clone()),
        sub: SharedString::from(sub),
        glyph: SharedString::from(initial_of(&label)),
        color: avatar_color(mkey),
        removable: false,
        checked: false,
        danger: false,
        collapsed: false,
      });
    }
    out
  };
  let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
  st.dlg = DialogState {
    kind: 3,
    title: format!("第 {} 格 · 选择账号或群聊", s + 1),
    hint: "点选一个账号 / 群聊放入当前分屏格".into(),
    items,
    ..Default::default()
  };
  st.dlg_action = DlgAction::SplitPicker(s);
  drop(st);
  refresh_now(ctx);
}

/// V1.1.4：把指定槽位最大化到单屏（与顶栏最大化按钮同逻辑）
fn slot_maximize_to_single(ctx: &Arc<AppCtx>, s: usize) {
  let s = s.min(3);
  {
    let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
  refresh_now(ctx);
}

/// V1.1.18（第 15 项）：分屏格顶栏「···」更多操作菜单 —— 有账号时与左侧头像右键菜单 **完全一致**（打开协议聊天 /
/// 打开网页指纹浏览器 / 切到网页模式 / 刷新收件箱 / 编辑账号 / 重命名 / 换新指纹 / 复制 Cookie / 置顶 / 移除该账号），
/// 分屏下底部再追加「最大化到单屏」「关闭该格」；空格子才显示新建/选号菜单。
fn open_slot_menu(ctx: &Arc<AppCtx>, slot: usize, x: f32, y: f32) {
  let s = slot.min(3);
  let (key_opt, layout_mode, multi_on) = {
    let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    (st.slots[s].clone(), st.layout_mode, st.multi_mode[s])
  };
  let mut items: Vec<MenuItem> = Vec::new();
  let mut title = format!("第 {} 格 · 更多操作", s + 1);
  if let Some(key) = key_opt {
    let (ch, _, _) = split_slot_key(&key);
    let kind = match ch {
      'a' => 1,
      'g' => 2,
      'm' => 6,
      'c' => 3,
      _ => 1,
    };
    let (t, mut row_items) = row_menu_build(ctx, &key, kind);
    if !t.is_empty() {
      title = t;
    }
    items.append(&mut row_items);
    // V1.1.20（第 5 项）：清空记录 / 新话题 与 多选 收入 ··· 菜单 —— 顶栏变窄整块隐藏后仍可在此完成同样操作
    if kind == 1 || kind == 2 {
      items.push(menu_item(
        if kind == 2 { "新话题" } else { "清空记录" },
        &format!("slotm:new:{s}"),
        "\u{E74D}",
        false,
      ));
      items.push(menu_item(
        if multi_on { "退出多选" } else { "多选" },
        &format!("slotm:multi:{s}"),
        "\u{E8FD}",
        false,
      ));
    }
    if layout_mode > 1 {
      items.push(menu_item("最大化到单屏", &format!("slotm:max:{s}"), "\u{E740}", false));
    }
    items.push(menu_item("关闭该格", &format!("slotm:close:{s}"), "\u{E8BB}", true));
  } else {
    items.push(menu_item("新对话", &format!("slotm:new:{s}"), "\u{E710}", false));
    items.push(menu_item("选择账号 / 群聊…", &format!("slotm:pick:{s}"), "\u{E77B}", false));
  }
  let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
  st.menu = MenuState {
    kind: 2,
    x,
    y,
    title,
    items,
    target_key: String::new(),
    msg_id: String::new(),
    slot: s,
    wide: false,
    xxwide: false,
  };
  drop(st);
  refresh_now(ctx);
}

pub fn refresh_now(ctx: &Arc<AppCtx>) {
  // V1.1.4（P0 闪退修复）：快速连点会话/群聊时，若 UI 句柄正被占用（回调重入）绝不能用 borrow_mut() 直接 panic；
  // 改用 try_borrow_mut()，占用时延后一帧重试（带 pending 去重，避免疯狂重排）。
  let mut won = false;
  UI.with(|cell| {
    if cell.try_borrow_mut().is_ok() {
      won = true;
    }
  });
  if !won {
    REFRESH_RETRY_PENDING.with(|f| {
      if !f.swap(true, std::sync::atomic::Ordering::SeqCst) {
        let ctx2 = Arc::clone(ctx);
        let _ = slint::invoke_from_event_loop(move || {
          REFRESH_RETRY_PENDING.with(|f| f.store(false, std::sync::atomic::Ordering::SeqCst));
          refresh_now(&ctx2);
        });
      }
    });
    return;
  }
  // 任何 UI 刷新里的逻辑 panic 都被捕获并记日志，绝不让 panic 穿过 winit 的 FFI 边界直接崩掉整个进程
  let ctx_c = Arc::clone(ctx);
  let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || refresh_now_inner(&ctx_c)));
  if let Err(e) = res {
    // V1.1.7：不再静默吞掉 —— 记入 click.log，同一会话首次往 app_toast_text 留痕（方便一眼看到）
    let msg = if let Some(s) = e.downcast_ref::<&str>() {
      s.to_string()
    } else if let Some(s) = e.downcast_ref::<String>() {
      s.clone()
    } else {
      "unknown panic".to_string()
    };
    eprintln!("[alan-slint] refresh_now caught panic (ignored to keep UI alive): {msg}");
    click_log("refresh-panic", &msg);
    let first = REFRESH_PANIC_TOASTED.with(|f| !f.swap(true, std::sync::atomic::Ordering::SeqCst));
    if first {
      let toast = format!("界面刷新异常已捕获（详情见 click.log）：{}", msg.chars().take(60).collect::<String>());
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.app_toast = Some((toast.clone(), Instant::now()));
      }
      // 直接写入 UI：万一 refresh 仍失败，也能让这次的提示落到 app_toast_text 上
      UI.with(|cell| {
        if let Ok(borrow) = cell.try_borrow() {
          if let Some(h) = borrow.as_ref() {
            if let Some(ui) = h.ui.upgrade() {
              ui.set_app_toast_text(SharedString::from(toast.clone()));
            }
          }
        }
      });
      click_log("refresh-panic-toast", &toast);
    }
  }
}

thread_local! {
  static REFRESH_RETRY_PENDING: std::sync::atomic::AtomicBool = const { std::sync::atomic::AtomicBool::new(false) };
  static REFRESH_PANIC_TOASTED: std::sync::atomic::AtomicBool = const { std::sync::atomic::AtomicBool::new(false) };
}

/// V1.1.13 追加（1:1 复刻真网页版 Muse）：把「当前屏幕可见槽位里正在展示的 Muse 账号 uuid」同步给核心——
/// 这些账号的 Noise WS 复用隧道持续保活不做 150s 空闲回收；切走/关闭/不在屏幕立即恢复 150s 空闲回收。
/// 仅在聊天工作区（rail 0 消息 / rail 1 通讯录，即 Workspace 可见）且槽位在可见分屏内时计入。
fn sync_onscreen_muse_accounts(ctx: &Arc<AppCtx>) {
  let uuids: Vec<String> = {
    let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    if !(st.rail == 0 || st.rail == 1) {
      Vec::new()
    } else {
      let visible = match st.layout_mode {
        2 => 2,
        4 => 4,
        _ => 1,
      };
      (0..visible)
        .filter_map(|i| st.slots.get(i).cloned().flatten())
        .filter_map(|k| {
          let (kd, pid, uuid) = split_slot_key(&k);
          (kd == 'a' && pid == "muse" && !uuid.is_empty()).then_some(uuid)
        })
        .collect()
    }
  };
  static LAST: std::sync::OnceLock<std::sync::Mutex<Option<Vec<String>>>> = std::sync::OnceLock::new();
  {
    let mut last = LAST
      .get_or_init(|| std::sync::Mutex::new(None))
      .lock()
      .unwrap_or_else(|e| e.into_inner());
    if last.as_ref() == Some(&uuids) {
      return;
    }
    *last = Some(uuids.clone());
  }
  run_cmd(ctx, "set_onscreen_muse_accounts", json!({ "uuids": uuids }), |_, _| {});
}

// ============================================================================
// V1.1.20（第 10 项）：全面内存优化辅助
// ============================================================================
fn fnv_u8(h: &mut u64, b: u8) {
  *h ^= b as u64;
  *h = h.wrapping_mul(0x100000001b3);
}
fn fnv_str(h: &mut u64, s: &str) {
  for &b in s.as_bytes() {
    fnv_u8(h, b);
  }
  fnv_u8(h, 0xff);
}
fn fnv_i64(h: &mut u64, v: i64) {
  fnv_str(h, &v.to_string());
}
fn fnv_json(h: &mut u64, v: &Value) {
  match v {
    Value::Null => fnv_u8(h, 0),
    Value::Bool(b) => fnv_u8(h, if *b { 1 } else { 2 }),
    Value::Number(n) => fnv_str(h, &n.to_string()),
    Value::String(s) => fnv_str(h, s),
    Value::Array(a) => {
      fnv_u8(h, b'[');
      for x in a {
        fnv_json(h, x);
      }
      fnv_u8(h, b']');
    }
    Value::Object(m) => {
      fnv_u8(h, b'{');
      for (k, x) in m {
        fnv_str(h, k);
        fnv_json(h, x);
      }
      fnv_u8(h, b'}');
    }
  }
}

/// V1.1.20（第 10d 项）：消息模型源数据签名（FNV-1a 64）—— 包含所有会影响 MsgItem 的输入：
/// 会话 key / older_limit / older / 多选态 / 搜索词 / 活跃槽位 / 快照消息 / 流式覆盖 / 乐观气泡 / 已读集合 / 缩略图完成代号。
fn slot_msg_src_sig(g: &BuildCtx, i: usize, key: &str) -> u64 {
  let mut h: u64 = 0xcbf29ce484222325;
  fnv_str(&mut h, key);
  fnv_i64(&mut h, g.state.older_limit.get(key).copied().unwrap_or(20) as i64);
  fnv_u8(&mut h, if g.state.multi_mode[i] { 1 } else { 0 });
  for k in g.state.multi_checked[i].iter() {
    fnv_str(&mut h, k);
  }
  fnv_str(&mut h, &g.state.chat_search);
  fnv_i64(&mut h, g.state.active_slot as i64);
  fnv_i64(&mut h, THUMB_DONE_GEN.load(std::sync::atomic::Ordering::SeqCst) as i64);
  fnv_u8(&mut h, if g.state.older_done.contains(key) { 1 } else { 0 });
  fnv_i64(&mut h, g.state.older_cursor.get(key).copied().unwrap_or(0) as i64);
  let (kind, a, b) = split_slot_key(key);
  let owner = match kind {
    'g' => {
      if let Some(grp) = snap_group(g.snap, &a) {
        fnv_json(&mut h, grp);
      }
      format!("group:{a}")
    }
    'a' => {
      let chat_opt = snap_direct_chat(g.snap, &a, &b);
      if let Some(chat) = chat_opt {
        fnv_json(&mut h, chat);
      }
      if let Some(acc) = snap_account(g.snap, &a, &b) {
        if let Some(ca) = acc.get("cueAgents") {
          fnv_json(&mut h, ca);
        }
        if let Some(au) = acc.get("activeCueAgentUid") {
          fnv_json(&mut h, au);
        }
      }
      if a == "cue" {
        fnv_str(&mut h, &format!("{:?}", g.state.prefs.cue_avatars));
      }
      let topic_id = chat_opt.map(|c| jstr(c, "activeTopicId").to_string()).unwrap_or_default();
      format!("direct:{a}:{b}:{topic_id}")
    }
    _ => return h,
  };
  let history_start = g
    .snap
    .get("historyStarts")
    .and_then(|hs| hs.get(&owner))
    .and_then(Value::as_u64)
    .unwrap_or(0);
  fnv_i64(&mut h, history_start as i64);
  if let Some(old) = g.state.older.get(key) {
    fnv_i64(&mut h, old.len() as i64);
    for m in old {
      fnv_json(&mut h, m);
    }
  }
  if !g.state.stream.is_empty() {
    let mut sk: Vec<&String> = g.state.stream.keys().collect();
    sk.sort();
    for k in sk {
      fnv_str(&mut h, k);
      if let Some(v) = g.state.stream.get(k) {
        fnv_str(&mut h, v);
      }
    }
  }
  if let Some(opt) = g.state.optimistic.get(key) {
    for o in opt {
      fnv_str(&mut h, &o.id);
      fnv_str(&mut h, &o.content);
      fnv_i64(&mut h, o.created as i64);
    }
  }
  let prefix = format!("{owner}|");
  let mut rk: Vec<&String> = g.state.read_msgs.iter().filter(|x| x.starts_with(prefix.as_str())).collect();
  rk.sort();
  for k in rk {
    fnv_str(&mut h, k);
  }
  h
}

#[cfg(windows)]
fn process_working_set_mb() -> u64 {
  #[repr(C)]
  struct ProcessMemoryCounters {
    cb: u32,
    page_fault_count: u32,
    peak_working_set_size: usize,
    working_set_size: usize,
    quota_peak_paged_pool_usage: usize,
    quota_paged_pool_usage: usize,
    quota_peak_non_paged_pool_usage: usize,
    quota_non_paged_pool_usage: usize,
    pagefile_usage: usize,
    peak_pagefile_usage: usize,
  }
  #[link(name = "kernel32")]
  extern "system" {
    fn GetCurrentProcess() -> *mut core::ffi::c_void;
    fn K32GetProcessMemoryInfo(process: *mut core::ffi::c_void, counters: *mut ProcessMemoryCounters, cb: u32) -> i32;
  }
  let mut pmc = ProcessMemoryCounters {
    cb: std::mem::size_of::<ProcessMemoryCounters>() as u32,
    page_fault_count: 0,
    peak_working_set_size: 0,
    working_set_size: 0,
    quota_peak_paged_pool_usage: 0,
    quota_paged_pool_usage: 0,
    quota_peak_non_paged_pool_usage: 0,
    quota_non_paged_pool_usage: 0,
    pagefile_usage: 0,
    peak_pagefile_usage: 0,
  };
  let cb = pmc.cb;
  unsafe {
    K32GetProcessMemoryInfo(GetCurrentProcess(), &mut pmc, cb);
  }
  (pmc.working_set_size as u64) / (1024 * 1024)
}

#[cfg(not(windows))]
fn process_working_set_mb() -> u64 {
  0
}

/// V1.1.20（第 10f 项）：click.log 一行轻量分桶内存账本（切会话 / × / 切屏时打），方便真机一测定音 AppState.snapshot 占比。
fn mem_ledger(ctx: &Arc<AppCtx>, tag: &str) {
  let (media_imgs, styled, msg_rows) = UI.with(|c| {
    if let Ok(b) = c.try_borrow() {
      if let Some(h) = b.as_ref() {
        let rows: usize = h.msg_models.iter().filter_map(|m| m.as_ref()).map(|m| m.row_count()).sum();
        (h.media_imgs.len(), h.styled.len(), rows)
      } else {
        (0, 0, 0)
      }
    } else {
      (0, 0, 0)
    }
  });
  let (older_keys, snapshot_kb, snapshot_top, mode) = {
    let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    (st.older.len(), st.snapshot_est_kb, st.snapshot_top_keys.clone(), st.layout_mode)
  };
  let ws_mb = process_working_set_mb();
  click_log(
    "mem-ledger",
    &format!(
      "tag={tag} layout={mode} ws_mb={ws_mb} media_imgs={media_imgs} styled={styled} older_keys={older_keys} msg_rows={msg_rows} snapshot_kb={snapshot_kb} top_keys={snapshot_top}"
    ),
  );
}

// ============================================================================
// V1.1.21（第 2 项）：热快照接收端兜底瘦身 + 轻量内存账本（绝不再序列化整棵快照）
// ============================================================================
const SNAP_MSG_WINDOW: usize = 36;
const SNAP_INLINE_MIN_BYTES: usize = 2048;

fn json_est_bytes(v: &Value) -> usize {
  match v {
    Value::Null => 4,
    Value::Bool(_) => 5,
    Value::Number(n) => n.to_string().len(),
    Value::String(s) => s.len() + 2,
    Value::Array(a) => 2 + a.iter().map(json_est_bytes).sum::<usize>(),
    Value::Object(m) => 2 + m.iter().map(|(k, x)| k.len() + 4 + json_est_bytes(x)).sum::<usize>(),
  }
}

/// 顶层字段字节分布（估算，零序列化、零大内存分配）。
fn snapshot_size_summary(snap: &Value) -> (u64, String) {
  let mut total = 0usize;
  let mut parts: Vec<(String, usize)> = Vec::new();
  if let Some(m) = snap.as_object() {
    for (k, v) in m {
      let b = json_est_bytes(v);
      total += k.len() + 4 + b;
      parts.push((k.clone(), b));
    }
  }
  parts.sort_by(|a, b| b.1.cmp(&a.1));
  let top = parts
    .iter()
    .filter(|(_, b)| *b >= 1024)
    .take(6)
    .map(|(k, b)| format!("{}:{}KB", k, b / 1024))
    .collect::<Vec<_>>()
    .join(",");
  ((total / 1024) as u64, top)
}

fn slint_media_cache_dir() -> PathBuf {
  MEDIA_TMP_DIR
    .lock()
    .ok()
    .and_then(|g| g.clone())
    .unwrap_or_else(|| std::env::temp_dir().join("alan-slint-media"))
}

/// 把 data: URL 解码落盘到 slint-media-cache（按内容哈希去重），返回缓存文件绝对路径。
fn cache_inline_data_url(url: &str) -> Option<String> {
  use base64::Engine as _;
  let rest = url.strip_prefix("data:")?;
  let (meta, b64) = rest.split_once(',')?;
  if !meta.to_ascii_lowercase().contains("base64") {
    return None;
  }
  let payload: String = b64.chars().filter(|c| !c.is_whitespace()).collect();
  let bytes = base64::engine::general_purpose::STANDARD
    .decode(payload.as_bytes())
    .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(payload.as_bytes()))
    .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(payload.as_bytes()))
    .ok()?;
  if bytes.is_empty() {
    return None;
  }
  let mime = meta.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
  let ext = if mime.contains("png") {
    "png"
  } else if mime.contains("jpeg") || mime.contains("jpg") {
    "jpg"
  } else if mime.contains("webp") {
    "webp"
  } else if mime.contains("gif") {
    "gif"
  } else if mime.contains("bmp") {
    "bmp"
  } else if mime.contains("svg") {
    "svg"
  } else {
    "img"
  };
  let mut hasher = std::collections::hash_map::DefaultHasher::new();
  std::hash::Hash::hash(&bytes, &mut hasher);
  let dir = slint_media_cache_dir();
  let _ = std::fs::create_dir_all(&dir);
  let path = dir.join(format!("s{:016x}.{}", std::hash::Hasher::finish(&hasher), ext));
  if !path.is_file() && std::fs::write(&path, &bytes).is_err() {
    return None;
  }
  Some(path.to_string_lossy().to_string())
}

/// 正文里内嵌的巨型 data:...;base64,... 落盘并替换为缓存文件路径（小块不动）。
fn scrub_text_inline_data_urls(text: &str) -> String {
  if !text.contains("data:") || text.len() <= SNAP_INLINE_MIN_BYTES {
    return text.to_string();
  }
  let mut out = String::with_capacity(text.len().min(256 * 1024) + 64);
  let mut cursor = 0usize;
  while let Some(rel) = text[cursor..].find("data:") {
    let start = cursor + rel;
    out.push_str(&text[cursor..start]);
    let rest = &text[start..];
    let mut end = rest.len();
    for (j, ch) in rest.char_indices() {
      if j == 0 {
        continue;
      }
      if matches!(ch, ')' | '"' | '\'' | '>' | '<' | ' ' | '\n' | '\r' | '\t' | ']' | '[') {
        end = j;
        break;
      }
    }
    if end == 0 {
      end = rest.len();
    }
    let candidate = &rest[..end];
    let head_lc: String = candidate.chars().take(96).collect::<String>().to_ascii_lowercase();
    if head_lc.contains(";base64,") && candidate.len() > SNAP_INLINE_MIN_BYTES {
      match cache_inline_data_url(candidate) {
        Some(p) => out.push_str(&p),
        None => out.push_str("[图片]"),
      }
    } else {
      out.push_str(candidate);
    }
    cursor = start + end;
  }
  out.push_str(&text[cursor..]);
  out
}

fn trim_snap_messages(obj: &mut Value, limit: usize) -> usize {
  let Some(msgs) = obj.get_mut("messages").and_then(Value::as_array_mut) else {
    return 0;
  };
  if msgs.len() <= limit {
    return 0;
  }
  let dropped = msgs.len() - limit;
  msgs.drain(..dropped);
  dropped
}

fn bump_history_start(hs: &mut serde_json::Map<String, Value>, owner: &str, dropped: usize) {
  let base = hs.get(owner).and_then(Value::as_u64).unwrap_or(0) as usize;
  hs.insert(owner.to_string(), Value::from(base.saturating_add(dropped) as u64));
}

fn scrub_avatar_field(obj: &mut Value, key: &str) {
  let val = obj.get(key).and_then(Value::as_str).map(|s| s.to_string());
  if let Some(s) = val {
    if s.starts_with("data:") && s.len() > SNAP_INLINE_MIN_BYTES {
      let repl = cache_inline_data_url(&s).unwrap_or_default();
      if let Some(o) = obj.as_object_mut() {
        o.insert(key.to_string(), Value::String(repl));
      }
    }
  }
}

fn scrub_snap_messages(msgs: &mut [Value]) {
  for m in msgs.iter_mut() {
    if let Some(media) = m.get_mut("media").and_then(Value::as_array_mut) {
      for md in media.iter_mut() {
        let url = md.get("url").and_then(Value::as_str).unwrap_or("").to_string();
        if url.starts_with("data:") && url.len() > SNAP_INLINE_MIN_BYTES {
          let cached = cache_inline_data_url(&url);
          if let Some(o) = md.as_object_mut() {
            o.insert("url".to_string(), Value::String(String::new()));
            if let Some(p) = cached {
              o.insert("localPath".to_string(), Value::String(p));
            }
          }
        }
      }
    }
    let content = m.get("content").and_then(Value::as_str).map(|s| s.to_string());
    if let Some(c) = content {
      if c.contains("data:") && c.len() > SNAP_INLINE_MIN_BYTES {
        let cleaned = scrub_text_inline_data_urls(&c);
        if let Some(o) = m.as_object_mut() {
          o.insert("content".to_string(), Value::String(cleaned));
        }
      }
    }
  }
}

/// V1.1.21（第 2 项）：alan-slint 接收热快照后的兜底瘦身（只改内存里的快照副本，不动数据库 / 导出 / 同步）：
/// 1) 所有群聊 + 所有协议直聊只保留最近 36 条消息，并同步抬高 historyStarts 保持「加载更早消息」游标正确；
/// 2) 所有消息内联 data: 图片 / base64 附件落盘到 slint-media-cache，本地缓存路径写回 localPath / 正文；
/// 3) 账号与 Cue Agent 头像的 data: URL 同样落盘为本地路径。
fn sanitize_snapshot_payload(snap: &mut Value) {
  let mut hs = snap
    .get("historyStarts")
    .and_then(Value::as_object)
    .cloned()
    .unwrap_or_default();
  if let Some(groups) = snap.get_mut("groupChats").and_then(Value::as_array_mut) {
    for g in groups.iter_mut() {
      let owner = format!("group:{}", jstr(g, "id"));
      let dropped = trim_snap_messages(g, SNAP_MSG_WINDOW);
      if dropped > 0 {
        bump_history_start(&mut hs, &owner, dropped);
      }
      if let Some(msgs) = g.get_mut("messages").and_then(Value::as_array_mut) {
        scrub_snap_messages(msgs);
      }
    }
  }
  if let Some(chats) = snap.get_mut("cueDirectChats").and_then(Value::as_array_mut) {
    for c in chats.iter_mut() {
      let raw_pid = jstr(c, "providerId");
      let pid = if raw_pid.is_empty() { "cue" } else { raw_pid };
      let uuid = jstr(c, "accountUuid").to_string();
      let topic = jstr(c, "activeTopicId").to_string();
      let owner = format!("direct:{pid}:{uuid}:{topic}");
      let dropped = trim_snap_messages(c, SNAP_MSG_WINDOW);
      if dropped > 0 {
        bump_history_start(&mut hs, &owner, dropped);
      }
      if let Some(msgs) = c.get_mut("messages").and_then(Value::as_array_mut) {
        scrub_snap_messages(msgs);
      }
      if let Some(topics) = c.get_mut("archivedTopics").and_then(Value::as_array_mut) {
        for t in topics.iter_mut() {
          if let Some(m) = t.get_mut("messages").and_then(Value::as_array_mut) {
            m.clear();
          }
        }
      }
    }
  }
  if let Some(obj) = snap.as_object_mut() {
    obj.insert("historyStarts".to_string(), Value::Object(hs));
  }
  if let Some(accs) = snap.get_mut("accounts").and_then(Value::as_array_mut) {
    for a in accs.iter_mut() {
      scrub_avatar_field(a, "avatarUrl");
      if let Some(agents) = a.get_mut("cueAgents").and_then(Value::as_array_mut) {
        for ag in agents.iter_mut() {
          scrub_avatar_field(ag, "avatarUrl");
          scrub_avatar_field(ag, "icon");
        }
      }
    }
  }
}

fn refresh_now_inner(ctx: &Arc<AppCtx>) {
  sync_onscreen_muse_accounts(ctx);
  UI.with(|cell| {
    let Ok(mut borrow) = cell.try_borrow_mut() else { return };
    let Some(h) = borrow.as_mut() else { return };
    let Some(ui) = h.ui.upgrade() else { return };
    {
      let mut st0 = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      prune_optimistic(&mut st0);
      // V1.1.20（第 10b 项）：只保留当前可见槽位（1屏=slot 0 / 2屏=0..1 / 4屏=0..3）的内存状态 ——
      // 切会话 / 关槽位 / 4→2→1 屏切换时，非可见槽位的 older / older_limit 立即清空。
      let vis0: usize = if st0.layout_mode == 4 { 4 } else if st0.layout_mode == 2 { 2 } else { 1 };
      let keep_keys: HashSet<String> = (0..vis0).filter_map(|i| st0.slots[i].clone()).collect();
      st0.older.retain(|k, _| keep_keys.contains(k));
      st0.older_limit.retain(|k, _| keep_keys.contains(k));
    }
    let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    // V1.1.6：同步 / 设置弹窗或任意模态对话框打开时，通知 win32_frame 把标题栏交还 Slint（弹窗按钮不被 HTCAPTION 吞）
    #[cfg(windows)]
    crate::win32_frame::set_modal_open(st.rail == 2 || st.rail == 3 || st.dlg.kind != 0);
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
    let rows_sig = sig_rows(&rows);
    ui.set_search_text(SharedString::from(st.search.clone()));
    ui.set_rail_index(st.rail);
    ui.set_sidebar_mode(if st.prefs.sidebar_mode.as_deref() == Some("contacts") { 1 } else { 0 });
    ui.set_batch_mode(st.batch_mode);
    ui.set_batch_count(st.checked.len() as i32);
    let total_unread: i32 = st.unread.values().sum();
    ui.set_total_unread(total_unread);
    ui.set_latency_loading(st.latency_loading);
    ui.set_sync_detail(SharedString::from(sync_summary(&snap)));
    ui.set_sync_on(jb(&snap.get("cfSyncStatus").cloned().unwrap_or(Value::Null), "connected"));
    ui.set_settings_detail(SharedString::from(settings_summary(&snap)));

    // 分屏格
    let slots: Vec<SlotItem> = (0..4).map(|i| build_slot_item(&g, i)).collect();
    let slots_sig = sig_slots(&slots);
    let active_slot = st.active_slot as i32;
    let layout_mode = st.layout_mode as i32;
    let split_ratio = st.split_ratio;
    let grid_ratio = st.grid_ratio;

    // 标题栏分屏分段条 + 转入确认钮（对齐 v39.7.5 TitleBar.tsx）
    let visible_slots: usize = if layout_mode == 1 { 1 } else if layout_mode == 2 { 2 } else { 4 };
    let sel_count = (0..visible_slots)
      .filter(|&i| st.split_selected[i] && slots[i].kind != 0)
      .count();
    let (show_confirm, confirm_text, confirm_enabled) = match layout_mode {
      4 => match sel_count {
        1 => (true, "转入单屏".to_string(), true),
        2 => (true, "转入 2 分屏".to_string(), true),
        n if n > 2 => (true, format!("请只选 1 格或 2 格 · {n}"), false),
        _ => (false, String::new(), true),
      },
      2 => {
        if sel_count == 1 {
          (true, "进入单屏".to_string(), true)
        } else {
          (false, String::new(), true)
        }
      }
      _ => (false, String::new(), true),
    };
    #[cfg(windows)]
    {
      let extra = 120.0 + if show_confirm { 2.0 + 128.0 } else { 0.0 };
      crate::win32_frame::set_titlebar_extra_width(extra);
    }

    // 设置 / 同步弹窗的左侧分类导航
    let (setup_sections, setup_title) = setup_sections_for(&st, st.rail == 2);

    // 协议聊天字体
    let proto_family = proto_font_family_slint(&st);
    let proto_size = proto_font_size_clamped(&st) as f32;

    // V1.1.20（第 10b / 10c / 10d 项）：只重建可见槽位；非可见槽位 msg_models 立即释放；
    // 消息源签名严格对比，数据没变直接跳过重建（消除空闲 30s 空刷 slot-render）；
    // styled / media_imgs 仅保留当前可见槽位气泡引用，淘汰后立刻 trim_working_set()。
    let mut slot_msgs: [Vec<MsgItem>; 4] = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    let mut slot_rebuilt: [bool; 4] = [false, false, false, false];
    let mut dropped_ui_mem = false;
    for i in visible_slots..4 {
      let had_model = h.msg_models[i].take().is_some();
      let had_ids = !h.msg_ids[i].is_empty();
      if had_model || had_ids {
        dropped_ui_mem = true;
        h.msg_ids[i].clear();
        h.msg_ticks[i].clear();
        let empty: ModelRc<MsgItem> = ModelRc::new(VecModel::from(Vec::<MsgItem>::new()));
        match i {
          0 => ui.global::<App>().set_messages_0(empty),
          1 => ui.global::<App>().set_messages_1(empty),
          2 => ui.global::<App>().set_messages_2(empty),
          _ => ui.global::<App>().set_messages_3(empty),
        }
      } else {
        h.msg_ticks[i].clear();
      }
      h.msg_src_ok[i] = false;
      h.msg_src_sig[i] = 0;
    }
    for i in 0..visible_slots {
      if let Some(key) = st.slots[i].clone() {
        if slots[i].kind == 1 || slots[i].kind == 2 {
          let sig = slot_msg_src_sig(&g, i, &key);
          if !(h.msg_src_ok[i] && h.msg_src_sig[i] == sig) {
            let checked = st.multi_checked[i].clone();
            slot_msgs[i] = build_slot_messages(&g, h, i, &key, st.multi_mode[i], &checked);
            h.msg_src_sig[i] = sig;
            h.msg_src_ok[i] = true;
            slot_rebuilt[i] = true;
          }
          continue;
        }
      }
      if h.msg_src_ok[i] || h.msg_models[i].is_some() {
        h.msg_src_ok[i] = false;
        h.msg_src_sig[i] = 0;
        slot_rebuilt[i] = true;
      }
    }
    // 只保留可见槽位气泡的富文本缓存条目 / 缩略图引用
    {
      let mut allowed_styled: HashSet<String> = HashSet::new();
      let mut allowed_media: HashSet<String> = HashSet::new();
      for i in 0..visible_slots {
        if slot_rebuilt[i] {
          for m in &slot_msgs[i] {
            if !m.id.is_empty() {
              allowed_styled.insert(format!("md:{}", m.id));
            }
            if !m.m1_local.is_empty() {
              allowed_media.insert(m.m1_local.to_string());
            }
            if !m.m2_local.is_empty() {
              allowed_media.insert(m.m2_local.to_string());
            }
            if !m.m3_local.is_empty() {
              allowed_media.insert(m.m3_local.to_string());
            }
          }
        } else {
          for id in &h.msg_ids[i] {
            if !id.is_empty() {
              allowed_styled.insert(format!("md:{id}"));
            }
          }
          if let Some(model) = h.msg_models[i].as_ref() {
            for idx in 0..model.row_count() {
              if let Some(m) = model.row_data(idx) {
                if !m.m1_local.is_empty() {
                  allowed_media.insert(m.m1_local.to_string());
                }
                if !m.m2_local.is_empty() {
                  allowed_media.insert(m.m2_local.to_string());
                }
                if !m.m3_local.is_empty() {
                  allowed_media.insert(m.m3_local.to_string());
                }
              }
            }
          }
        }
      }
      let before_styled = h.styled.len();
      h.styled.retain(|k, _| allowed_styled.contains(k));
      let before_media = h.media_imgs.len();
      h.media_imgs.retain(|k, _| allowed_media.contains(k));
      h.media_order.retain(|k| allowed_media.contains(k));
      if h.styled.len() < before_styled || h.media_imgs.len() < before_media {
        dropped_ui_mem = true;
      }
    }
    if dropped_ui_mem {
      trim_working_set();
    }
    // 附件
    let active_search_count = if st.chat_search.trim().is_empty() {
      0
    } else {
      slot_msgs.iter().flatten().filter(|m| m.slot == active_slot && (m.kind == 0 || m.kind == 1)).count() as i32
    };
    {
      let app = ui.global::<App>();
      app.set_chat_search_open(st.chat_search_open);
      app.set_chat_search_text(SharedString::from(st.chat_search.clone()));
      app.set_chat_search_count(active_search_count);
      app.set_stage_cleared(st.stage_cleared);
      app.set_mention_open(st.mention_open);
      app.set_mention_index(st.mention_index as i32);
      let mitems: Vec<DlgItem> = st
        .mention_items
        .iter()
        .enumerate()
        .map(|(i, (id, label, sub))| DlgItem {
          id: SharedString::from(id.clone()),
          label: SharedString::from(label.clone()),
          sub: SharedString::from(sub.clone()),
          glyph: SharedString::default(),
          color: slint::Color::from_rgb_u8(120, 132, 148),
          removable: false,
          checked: i == st.mention_index,
          danger: false,
          collapsed: false,
        })
        .collect();
      if h.mention_sig != format!("{}:{}:{}", st.mention_open, st.mention_index, mitems.len()) {
        h.mention_sig = format!("{}:{}:{}", st.mention_open, st.mention_index, mitems.len());
        app.set_mention_items(ModelRc::new(VecModel::from(mitems)));
      }
    }
    let mut atts: Vec<AttItem> = Vec::new();
    for i in 0..4 {
      for a in &st.attachments[i] {
        atts.push(AttItem {
          id: SharedString::from(a.id.clone()),
          slot: i as i32,
          name: SharedString::from(a.name.clone()),
          size: SharedString::from(format_bytes(a.size)),
          kind: SharedString::from(a.kind.clone()),
          reading: a.kind == "reading",
        });
      }
    }
    let atts_sig = sig_atts(&atts);
    // V1.1.18（C10）：邮箱写信 / 回复弹窗里的附件标签模型
    let compose_atts_v: Vec<AttItem> = st
      .mail_compose_atts
      .iter()
      .enumerate()
      .map(|(i, a)| AttItem {
        id: SharedString::from(a.id.clone()),
        slot: i as i32,
        name: SharedString::from(a.name.clone()),
        size: SharedString::from(format_bytes(a.size)),
        kind: SharedString::from(a.kind.clone()),
        reading: false,
      })
      .collect();
    let compose_atts_sig = sig_atts(&compose_atts_v);
    // 弹层
    let menu_kind = st.menu.kind;
    let menu_x = st.menu.x;
    let menu_y = st.menu.y;
    let menu_title = st.menu.title.clone();
    let menu_items = st.menu.items.clone();
    let menu_sig = format!("{}:{}:{}:{}:{}:{}", menu_kind, menu_x, menu_y, menu_title, menu_items.len(), st.menu.wide).to_string();
    let dlg_kind = st.dlg.kind;
    let dlg_title = st.dlg.title.clone();
    let dlg_text = st.dlg.text.clone();
    let dlg_hint = st.dlg.hint.clone();
    let dlg_input = st.dlg.input.clone();
    let dlg_ok_text = st.dlg.ok_text.clone();
    let dlg_danger = st.dlg.danger;
    // V1.1.4：列表弹窗头像兜底 —— glyph 为空时只显示单首字母（绝不把整段名称塞进圆头像截断）
    let dlg_items: Vec<DlgItem> = st
      .dlg
      .items
      .iter()
      .enumerate()
      .filter(|(_, it)| {
        // V1.1.14：编辑代理池弹窗节点搜索 / 过滤（只过滤显示，勾选状态保存在 st.dlg.items 原始下标上不受影响）
        if dlg_kind != 7 {
          return true;
        }
        let q = st.pool_edit_query.trim().to_lowercase();
        if q.is_empty() {
          return true;
        }
        it.label.to_lowercase().contains(&q) || it.sub.to_lowercase().contains(&q)
      })
      .map(|(_, it)| {
        let mut c = it.clone();
        if c.glyph.is_empty() && !c.label.is_empty() {
          c.glyph = SharedString::from(initial_of(c.label.as_str()));
        }
        c
      })
      .collect();
    let mut dlg_sig = format!("{}:{}:{}:{}:{}:{}", dlg_kind, dlg_title, dlg_text, dlg_hint, dlg_input, dlg_items.len());
    for it in &dlg_items {
      dlg_sig.push('|');
      dlg_sig.push_str(it.id.as_str());
      dlg_sig.push(':');
      dlg_sig.push_str(it.label.as_str());
      dlg_sig.push(':');
      dlg_sig.push_str(it.sub.as_str());
      dlg_sig.push(if it.checked { '1' } else { '0' });
      dlg_sig.push(if it.danger { '!' } else { '.' });
    }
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
          collapsed: false,
        })
        .collect()
    } else {
      Vec::new()
    };
    let toast_text = match &st.toast {
      Some((t, at)) if at.elapsed() < Duration::from_millis(1800) => t.clone(),
      _ => String::new(),
    };
    let sbw = st.prefs.sidebar_width.unwrap_or(278.0).clamp(120.0, 420.0);
    let sb_collapsed = st.prefs.sidebar_collapsed.unwrap_or(false);
    let drawer_open = st.drawer_open;
    let drawer_sig = format!("{}:{}", drawer_open, st.drawer_slot);
    let (drawer_title, drawer_sub, drawer_rows) = if drawer_open {
      build_drawer(&st, &snap)
    } else {
      (String::new(), String::new(), Vec::new())
    };
    let drawer_rows_sig = sig_setup(&drawer_rows);
    let show_dock = st.prefs.show_dock.unwrap_or(true);
    let boot_loading = st.boot_loading;
    let boot_error = st.boot_error.clone();
    let app_toast_text = match &st.app_toast {
      Some((t, at)) if at.elapsed() < Duration::from_millis(6000) => t.clone(),
      _ => String::new(),
    };
    // Dock 平台过滤按钮（日常平台 muse/hark/cue 优先，最多 4 个有账号的平台）
    let dock_items: Vec<NavItem> = {
      let mut v: Vec<String> = Vec::new();
      if let Some(accs) = snap.get("accounts").and_then(Value::as_array) {
        for a in accs {
          let pid = jstr(a, "providerId").to_string();
          if !pid.is_empty() && !v.contains(&pid) {
            v.push(pid);
          }
        }
      }
      let mut ordered: Vec<String> = Vec::new();
      for fav in ["muse", "hark", "cue"] {
        if v.iter().any(|x| x == fav) {
          ordered.push(fav.to_string());
        }
      }
      for p in v {
        if !ordered.contains(&p) {
          ordered.push(p);
        }
      }
      ordered.truncate(4);
      ordered
        .iter()
        .map(|pid| NavItem {
          id: SharedString::from(pid.clone()),
          label: SharedString::from(provider_short(&snap, pid)),
          active: st.platform_filter.as_deref() == Some(pid.as_str()),
          glyph: SharedString::default(),
        })
        .collect()
    };
    let dock_all_active = st.platform_filter.is_none();
    // C-12 / TL-18：当前激活 Cue 格的标签页；UI-30：当前激活群聊的成员条
    let (cue_tabs_items, group_member_items): (Vec<DlgItem>, Vec<DlgItem>) = {
      let mut ct: Vec<DlgItem> = Vec::new();
      let mut gm: Vec<DlgItem> = Vec::new();
      if let Some(key) = st.slots.get(st.active_slot).cloned().flatten() {
        let (kind, a, b) = split_slot_key(&key);
        if kind == 'a' && a == "cue" {
          if let Some(acc) = snap_account(&snap, "cue", &b) {
            let active_uid = acc.get("activeCueAgentUid").and_then(Value::as_str).unwrap_or("").to_string();
            let agents = acc.get("cueAgents").and_then(Value::as_array).cloned().unwrap_or_default();
            let active_prof = agents
              .iter()
              .find(|x| jstr(x, "agentUid") == active_uid)
              .or_else(|| agents.iter().find(|x| !jb(x, "isChannel")))
              .or_else(|| agents.first());
            let active_uid2 = active_prof.map(|x| jstr(x, "agentUid").to_string()).unwrap_or(active_uid);
            let mut tabs = st.prefs.cue_tabs.get(&format!("cue:{b}")).cloned().unwrap_or_default();
            if tabs.is_empty() {
              for ag in &agents {
                tabs.push(CueTab { uid: jstr(ag, "agentUid").to_string(), name: jstr(ag, "name").to_string(), channel: jb(ag, "isChannel") });
              }
            }
            for t in tabs {
              ct.push(DlgItem {
                id: SharedString::from(t.uid.clone()),
                label: SharedString::from(if t.name.is_empty() { t.uid.clone() } else { t.name.clone() }),
                sub: SharedString::from(if t.channel { "群聊".to_string() } else { String::new() }),
                glyph: SharedString::default(),
                color: slint::Color::from_rgb_u8(61, 139, 255),
                removable: true,
                checked: t.uid == active_uid2,
                danger: false,
                collapsed: false,
              });
            }
          }
        }
        if kind == 'g' {
          if let Some(grp) = snap_group(&snap, &a) {
            if let Some(members) = grp.get("members").and_then(Value::as_array) {
              for m in members {
                let pid = jstr(m, "providerId").to_string();
                let uuid = jstr(m, "uuid").to_string();
                if pid.is_empty() && uuid.is_empty() { continue; }
                let name = snap_account(&snap, &pid, &uuid).map(alias_of).unwrap_or_else(|| format!("{pid}:{uuid}"));
                gm.push(DlgItem {
                  id: SharedString::from(format!("{pid}:{uuid}")),
                  label: SharedString::from(name),
                  sub: SharedString::from(provider_short(&snap, &pid)),
                  glyph: SharedString::default(),
                  color: avatar_color(&pid),
                  removable: true,
                  checked: false,
                  danger: false,
                  collapsed: false,
                });
              }
            }
          }
        }
      }
      (ct, gm)
    };
    let r3 = build_round3_models(&st);
    // V1.1 收尾：弹窗 / 编辑器 / 小豆 / 吉祥物 DIY / 语言
    let menu_wide = st.menu.wide;
    let menu_xxwide = st.menu.xxwide;
    let lang_en = snap.pointer("/settings/language").and_then(Value::as_str).map(|l| l.starts_with("en")).unwrap_or(false);
    let wait_input_s = st.wait_input.clone();
    let pool_editing = !st.pool_edit_id.trim().is_empty();
    let pool_title = if pool_editing { st.dlg.title.clone() } else { String::new() };
    let pool_nodes_items: Vec<DlgItem> = if pool_editing { st.dlg.items.clone() } else { Vec::new() };
    let pool_test_text = st.pool_test_text.clone();
    // V1.1.20（第 1 项）：同步页 Cloudflare 折叠行展开态（复用 setup_expanded: "hdr_cf"，默认收起）
    let cf_panel_open = st.setup_expanded.contains("hdr_cf");
    let pf = |k: &str| st.pool_edit_fields.get(k).cloned().unwrap_or_default();
    let (pool_name, pool_tz, pool_sub, pool_manual, pool_bind) = (pf("name"), pf("timezone"), pf("subUrl"), pf("manual"), pf("bind"));
    let pt = |k: &str, d: bool| st.pool_edit_toggles.get(k).copied().unwrap_or(d);
    let (pool_bypass, pool_rotate, pool_ipv6) = (pt("bypassTun", true), pt("dynamicRotating", false), pt("enableIpv6", false));
    // V1.1.18（第 17 项）：编辑代理池页 —— 统计行 + 绑定账号勾选列表（蓝圆勾选 + 账号名 + 右平台名）
    let pool_enabled_cnt = st.dlg.items.iter().filter(|x| x.checked).count();
    let pool_stats_txt = format!("共 {} 个节点，已启用 {} 个 · 单池运行时最多同时启用前 64 个节点", st.dlg.items.len(), pool_enabled_cnt);
    let bind_set: HashSet<String> = pool_bind
      .split(|c: char| c == ',' || c == ';' || c == '，' || c == '；' || c.is_whitespace())
      .map(|x| x.trim().to_string())
      .filter(|x| !x.is_empty())
      .collect();
    let mut pool_bind_items: Vec<DlgItem> = Vec::new();
    if pool_editing {
      if let Some(accs) = snap.get("accounts").and_then(Value::as_array) {
        for a in accs {
          let pid_a = jstr(a, "providerId").to_string();
          let uuid_a = jstr(a, "uuid").to_string();
          if pid_a.is_empty() || uuid_a.is_empty() {
            continue;
          }
          let key_id = format!("{pid_a}:{uuid_a}");
          pool_bind_items.push(DlgItem {
            id: SharedString::from(key_id.clone()),
            label: SharedString::from(alias_of(a)),
            sub: SharedString::from(provider_short(&snap, &pid_a)),
            glyph: SharedString::default(),
            color: slint::Color::from_rgb_u8(142, 142, 147),
            removable: false,
            checked: bind_set.contains(&key_id),
            danger: false,
            collapsed: false,
          });
        }
      }
    }
    let (xd_tab, xd_status, xd_mobile, xd_code, xd_busy) = (st.xd_tab.clone(), st.xd_status.clone(), st.xd_mobile.clone(), st.xd_code.clone(), st.xd_busy);
    let xd_qr_bytes = st.xd_qr_bytes.clone();
    let xd_qr_path = st.xd_qr_path.clone();
    // V1.1.1：UI-15 同步二维码 / UI-32 协议缓存预览
    let sync_qr_uri = st.sync_qr_uri.clone();
    let sync_qr_path = st.sync_qr_path.clone();
    let cache_preview_text = st.cache_preview_text.clone();
    let cache_preview_img_path = st.cache_preview_img_path.clone();
    let (mascot_shape, mascot_face, mascot_color) = (st.mascot_shape, st.mascot_face, st.mascot_color.clone());
    let mascot_colors: Vec<(String, String)> = vec![
      ("#8c8c8c".into(), "官方灰".into()),
      ("#5f9fe8".into(), "官方蓝".into()),
      ("#db665a".into(), "官方红".into()),
      ("#efb63c".into(), "官方黄".into()),
      ("#aa7a64".into(), "官方棕".into()),
      ("#62d4a8".into(), "薄荷".into()),
      ("#a78bfa".into(), "薰衣草".into()),
      ("#ffa25c".into(), "蜜桃".into()),
      ("#42c9c3".into(), "青碧".into()),
    ];
    let mascot_items: Vec<DlgItem> = mascot_colors
      .iter()
      .map(|(hex, label)| {
        let (r, g, b) = parse_hex_color(hex).unwrap_or((140, 140, 140));
        DlgItem {
          id: SharedString::from(hex.clone()),
          label: SharedString::from(label.clone()),
          sub: SharedString::default(),
          glyph: SharedString::default(),
          color: slint::Color::from_rgb_u8(r, g, b),
          removable: false,
          checked: *hex == mascot_color,
          danger: false,
          collapsed: false,
        }
      })
      .collect();
    let mascot_glyph = mascot_shape_glyph(mascot_shape).to_string();
    let sync_on_v: Vec<bool> = {
      let f = sync_flags_of(&st, &snap);
      (0..10).map(|i| (f >> i) & 1 == 1).collect()
    };
    // V1.1.8：协议缓存文件浏览弹窗（分类筛选 + 缩略图）
    let cache_filter_s = st.cache_filter.clone();
    let cache_files_v = st.cache_files.clone();
    // V1.1.14：+ 菜单排序开关状态（在 drop(st) 前取出局部变量）
    let menu_sortable_v = menu_kind == 4;
    let menu_sort_mode_v = st.menu_sort_mode;
    let cache_dir_s = st
      .setup_inputs
      .get("cache_stats")
      .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
      .and_then(|v| v.get("dir").and_then(Value::as_str).map(|s| s.to_string()))
      .unwrap_or_default();
    // V1.1.18（B7）：协议缓存多选状态（在 drop(st) 前快照）
    let cache_selected_v = st.cache_selected.clone();
    let cache_visible: Vec<&Value> = cache_files_v
      .iter()
      .filter(|it| cache_filter_s == "all" || jstr(it, "category") == cache_filter_s.as_str())
      .collect();
    let cache_sel_count_v = cache_visible
      .iter()
      .filter(|it| cache_selected_v.contains(jstr(it, "filename")))
      .count() as i32;
    let cache_all_checked_v = !cache_visible.is_empty()
      && cache_visible
        .iter()
        .all(|it| cache_selected_v.contains(jstr(it, "filename")));
    drop(st);

    // ===== 应用到 UI（带签名 diff，未变化绝不重建 VecModel）=====
    if h.rows_sig != format!("{:x}", rows_sig) {
      h.rows_sig = format!("{:x}", rows_sig);
      ui.set_rows(ModelRc::new(VecModel::from(rows)));
    }
    let app = ui.global::<App>();
    app.set_cache_filter(SharedString::from(cache_filter_s.clone()));
    if dlg_kind == 14 || !cache_files_v.is_empty() {
      // V1.1.18（第 1 项）：磁盘缩略图完成后也触发一次重建，让弹窗里的缩略图自动刷入
      let mut csig = format!("{}:{}:{}:t{}", cache_filter_s, cache_files_v.len(), cache_dir_s, THUMB_DONE_GEN.load(std::sync::atomic::Ordering::SeqCst));
      for it in &cache_files_v {
        csig.push(',');
        csig.push_str(jstr(it, "filename"));
        csig.push(':');
        csig.push_str(&it.get("sizeBytes").and_then(Value::as_u64).unwrap_or(0).to_string());
        // V1.1.18（B7）：勾选态也进签名，点选后立刻重建列表模型
        csig.push(if cache_selected_v.contains(jstr(it, "filename")) { '#' } else { '.' });
      }
      if h.cache_sig != csig {
        h.cache_sig = csig;
        let mut items: Vec<CacheItem> = Vec::new();
        let mut img_budget: usize = 36;
        for it in &cache_files_v {
          let cat = jstr(it, "category").to_string();
          if cache_filter_s != "all" && cache_filter_s != cat {
            continue;
          }
          let fname = jstr(it, "filename").to_string();
          let ext = it
            .get("ext")
            .and_then(Value::as_str)
            .map(|e| e.to_ascii_uppercase())
            .unwrap_or_else(|| fname.rsplit_once('.').map(|(_, e)| e.to_ascii_uppercase()).unwrap_or_default());
          let size = it.get("sizeBytes").and_then(Value::as_u64).unwrap_or(0);
          let modified_ms = it.get("modifiedMs").and_then(Value::as_u64).unwrap_or(0);
          let date_s = format_cache_date_time(modified_ms);
          let sub_txt = if date_s.is_empty() {
            format!("{} · {}", cache_cat_label(&cat), format_bytes(size))
          } else {
            format!("{} · {} · {}", cache_cat_label(&cat), format_bytes(size), date_s)
          };
          let checked = cache_selected_v.contains(&fname);
          let mut img = slint::Image::default();
          let mut has_img = false;
          if cat == "image" && img_budget > 0 && !cache_dir_s.is_empty() {
            let path = std::path::Path::new(&cache_dir_s).join(&fname);
            // V1.1.18（第 1–2 项）：协议缓存管理弹窗缩略图同样优先读磁盘 360px 小 .jpg，缺图后台异步生成
            if path.is_file() {
              img = media_image(h, &path.to_string_lossy());
              if img.size().width > 0 {
                has_img = true;
                img_budget -= 1;
              }
            }
          }
          items.push(CacheItem {
            filename: SharedString::from(fname.clone()),
            label: SharedString::from(fname),
            sub: SharedString::from(sub_txt),
            ext: SharedString::from(ext.clone()),
            badge: SharedString::from(if ext.is_empty() { "FILE".to_string() } else { ext.chars().take(4).collect::<String>() }),
            category: SharedString::from(cat),
            has_img,
            img,
            checked,
          });
        }
        h.cache_items = items;
        app.set_cache_items(ModelRc::new(VecModel::from(h.cache_items.clone())));
      }
    }
    // V1.1.18（B7）：多选计数 / 全选状态
    app.set_cache_sel_count(cache_sel_count_v);
    app.set_cache_all_checked(cache_all_checked_v);
    app.set_sync_on(slint::ModelRc::new(slint::VecModel::from(sync_on_v)));
    app.set_layout_mode(layout_mode);
    app.set_split_ratio(split_ratio);
    app.set_grid_ratio(grid_ratio);
    app.set_active_slot(active_slot);
    app.set_proto_font_family(SharedString::from(proto_family));
    app.set_proto_font_size(proto_size);
    if h.slots_sig != format!("{:x}", slots_sig) {
      h.slots_sig = format!("{:x}", slots_sig);
      app.set_slots(ModelRc::new(VecModel::from(slots)));
    }
    if h.atts_sig != format!("{:x}", atts_sig) {
      h.atts_sig = format!("{:x}", atts_sig);
      app.set_attachments(ModelRc::new(VecModel::from(atts)));
    }
    if h.mail_compose_atts_sig != format!("{:x}", compose_atts_sig) {
      h.mail_compose_atts_sig = format!("{:x}", compose_atts_sig);
      app.set_mail_compose_atts(ModelRc::new(VecModel::from(compose_atts_v)));
    }
    app.set_chat_rev(app.get_chat_rev().wrapping_add(1));
    // V1.1.16（第 8 项）：轻量签名跳过 —— 内容没变就不重建 VecModel
    {
      let cue_tabs_sig = format!("{:?}", cue_tabs_items);
      if h.cue_tabs_sig != cue_tabs_sig {
        h.cue_tabs_sig = cue_tabs_sig;
        app.set_cue_tabs(ModelRc::new(VecModel::from(cue_tabs_items)));
      }
      let group_members_sig = format!("{:?}", group_member_items);
      if h.group_members_sig != group_members_sig {
        h.group_members_sig = group_members_sig;
        app.set_group_members(ModelRc::new(VecModel::from(group_member_items)));
      }
    }
    app.set_xd_tab(SharedString::from(xd_tab));
    app.set_xd_status(SharedString::from(xd_status));
    app.set_xd_mobile(SharedString::from(xd_mobile));
    app.set_xd_code(SharedString::from(xd_code));
    app.set_xd_busy(xd_busy);
    let _ = &xd_qr_bytes;
    if let Some(p) = xd_qr_path.as_ref().filter(|p| p.exists()) {
      if let Ok(img) = slint::Image::load_from_path(p) {
        app.set_xd_qr_img(img);
      }
    }
    // V1.1.1 UI-15：同步配置码二维码（仅内容变化时重新加载 PNG）
    if app.get_sync_qr_uri().as_str() != sync_qr_uri.as_str() {
      app.set_sync_qr_uri(SharedString::from(sync_qr_uri));
      let loaded = sync_qr_path
        .as_ref()
        .filter(|p| p.exists())
        .and_then(|p| slint::Image::load_from_path(p).ok())
        .unwrap_or_default();
      app.set_sync_qr_img(loaded);
    }
    // V1.1.1 UI-32：协议缓存单文件预览（图片 / 文本）
    app.set_cache_preview_text(SharedString::from(cache_preview_text));
    let cp_src = cache_preview_img_path
      .as_ref()
      .map(|p| p.to_string_lossy().to_string())
      .unwrap_or_default();
    if app.get_cache_preview_src().as_str() != cp_src.as_str() {
      app.set_cache_preview_src(SharedString::from(cp_src.clone()));
      // V1.1.19（第 9 项）：预览图不再在主线程整张解码原图 —— 后台解码封顶 1600px。
      app.set_cache_preview_img(slint::Image::default());
      if !cp_src.is_empty() && Path::new(&cp_src).is_file() {
        spawn_preview_image_load(cp_src);
      }
    }
    app.set_wait_input(SharedString::from(wait_input_s));
    app.set_lang(SharedString::from(if lang_en { "en" } else { "zh" }));
    app.set_mascot_shape(mascot_shape);
    app.set_mascot_face(mascot_face);
    let (mr, mg, mb) = parse_hex_color(&mascot_color).unwrap_or((95, 159, 232));
    app.set_mascot_color_c(slint::Color::from_rgb_u8(mr, mg, mb));
    app.set_mascot_color(SharedString::from(mascot_color));
    app.set_mascot_colors(ModelRc::new(VecModel::from(mascot_items)));
    app.set_mascot_glyph(SharedString::from(mascot_glyph));

    ui.set_sidebar_width(sbw);
    ui.set_sidebar_collapsed(sb_collapsed);
    ui.set_show_dock(show_dock);
    ui.set_dock_items(ModelRc::new(VecModel::from(dock_items)));
    ui.set_dock_all_active(dock_all_active);
    ui.set_drawer_open(drawer_open);
    ui.set_drawer_title(SharedString::from(drawer_title));
    ui.set_drawer_sub(SharedString::from(drawer_sub));
    if h.drawer_sig != format!("{drawer_sig}:{:x}", drawer_rows_sig) {
      h.drawer_sig = format!("{drawer_sig}:{:x}", drawer_rows_sig);
      ui.set_drawer_rows(ModelRc::new(VecModel::from(drawer_rows)));
    }
    ui.set_boot_loading(boot_loading);
    ui.set_boot_error(SharedString::from(boot_error));
    ui.set_app_toast_text(SharedString::from(app_toast_text));
    ui.set_show_split_confirm(show_confirm);
    ui.set_split_confirm_text(SharedString::from(confirm_text));
    ui.set_split_confirm_enabled(confirm_enabled);
    if h.setup_sig != format!("{:x}", sig_nav(&setup_sections)) {
      h.setup_sig = format!("{:x}", sig_nav(&setup_sections));
      ui.set_setup_sections(ModelRc::new(VecModel::from(setup_sections)));
    }
    ui.set_setup_title(SharedString::from(setup_title));

    // V1.1.9：4 份消息模型各自增量 diff（同一槽位 id 序列一致 → 只更新 tick 变化的行）
    for si in 0..4usize {
      if !slot_rebuilt[si] {
        continue;
      }
      let msgs = std::mem::take(&mut slot_msgs[si]);
      let new_ids: Vec<String> = msgs.iter().map(|m| m.id.to_string()).collect();
      let new_ticks: Vec<i32> = msgs.iter().map(|m| m.tick).collect();
      let model_rows = h.msg_models[si].as_ref().map(|m| m.row_count()).unwrap_or(0);
      let same_shape = h.msg_models[si].is_some()
        && model_rows == msgs.len()
        && h.msg_ids[si].len() == new_ids.len()
        && h.msg_ids[si] == new_ids;
      if same_shape {
        for (idx, m) in msgs.into_iter().enumerate() {
          if h.msg_ticks[si].get(idx).copied().unwrap_or(i32::MIN) != new_ticks.get(idx).copied().unwrap_or(i32::MIN) {
            if let Some(model) = h.msg_models[si].as_ref() {
              if idx < model.row_count() {
                model.set_row_data(idx, m);
              }
            }
          }
        }
        h.msg_ticks[si] = new_ticks;
      } else {
        let model: ModelRc<MsgItem> = ModelRc::new(VecModel::from(msgs));
        match si {
          0 => app.set_messages_0(model.clone()),
          1 => app.set_messages_1(model.clone()),
          2 => app.set_messages_2(model.clone()),
          _ => app.set_messages_3(model.clone()),
        }
        h.msg_models[si] = Some(model);
        h.msg_ids[si] = new_ids;
        h.msg_ticks[si] = new_ticks;
      }
    }

    ui.set_menu_wide(menu_wide);
    ui.set_menu_xxwide(menu_xxwide);
    ui.set_pool_title(SharedString::from(pool_title.clone()));
    ui.set_pool_name(SharedString::from(pool_name.clone()));
    ui.set_pool_tz(SharedString::from(pool_tz.clone()));
    ui.set_pool_sub(SharedString::from(pool_sub.clone()));
    ui.set_pool_manual(SharedString::from(pool_manual.clone()));
    ui.set_pool_bind(SharedString::from(pool_bind.clone()));
    {
      let app_g0 = ui.global::<App>();
      app_g0.set_pool_stats(SharedString::from(pool_stats_txt));
      app_g0.set_pool_bind_list(ModelRc::new(VecModel::from(pool_bind_items)));
      // V1.1.18（D15）：代理池编辑页在设置右半边原位渲染 —— App 全局属性同步
      app_g0.set_pool_editing(pool_editing);
      app_g0.set_pool_nodes(ModelRc::new(VecModel::from(pool_nodes_items)));
      app_g0.set_pool_title(SharedString::from(pool_title.clone()));
      app_g0.set_pool_name(SharedString::from(pool_name.clone()));
      app_g0.set_pool_tz(SharedString::from(pool_tz.clone()));
      app_g0.set_pool_sub(SharedString::from(pool_sub.clone()));
      app_g0.set_pool_manual(SharedString::from(pool_manual.clone()));
      app_g0.set_pool_bind(SharedString::from(pool_bind.clone()));
      app_g0.set_pool_bypass_tun(pool_bypass);
      app_g0.set_pool_rotate(pool_rotate);
      app_g0.set_pool_ipv6(pool_ipv6);
      app_g0.set_pool_test_text(SharedString::from(pool_test_text.clone()));
      app_g0.set_cf_panel_open(cf_panel_open);
    }
    ui.set_pool_bypass_tun(pool_bypass);
    ui.set_pool_rotate(pool_rotate);
    ui.set_pool_ipv6(pool_ipv6);
    ui.set_pool_test_text(SharedString::from(pool_test_text));
    if h.menu_sig != menu_sig {
      h.menu_sig = menu_sig;
      ui.set_menu_kind(menu_kind);
      ui.set_menu_x(menu_x);
      ui.set_menu_y(menu_y);
      ui.set_menu_title(SharedString::from(menu_title));
      ui.set_menu_sortable(menu_sortable_v);
      ui.set_menu_sort_mode(menu_sort_mode_v);
      ui.set_menu_items(ModelRc::new(VecModel::from(menu_items)));
    }
    if h.dlg_sig != dlg_sig {
      h.dlg_sig = dlg_sig;
      ui.set_dlg_kind(dlg_kind);
      ui.set_dlg_title(SharedString::from(dlg_title));
      ui.set_dlg_text(SharedString::from(dlg_text));
      ui.set_dlg_hint(SharedString::from(dlg_hint));
      ui.set_dlg_input(SharedString::from(dlg_input));
      ui.set_dlg_ok_text(SharedString::from(dlg_ok_text));
      ui.set_dlg_danger(dlg_danger);
      ui.set_dlg_items(ModelRc::new(VecModel::from(dlg_items)));
      ui.set_picker_items(ModelRc::new(VecModel::from(picker_items)));
    }
    ui.set_toast_text(SharedString::from(toast_text));
    apply_round3(&ui, h, r3);
    {
      let st2 = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      push_v115_props(&ui, &st2, &snap);
    }
  });
}

/// V1.1.14：Cloudflare 同步页时间格式（本地 `YYYY/M/D HH:MM`；0 → "-"）
fn fmt_cf_ts(ms: u64) -> String {
  if ms == 0 {
    return "-".to_string();
  }
  use chrono::{Datelike, Local, TimeZone, Timelike};
  match Local.timestamp_millis_opt(ms as i64).single() {
    Some(dt) => format!(
      "{}/{}/{} {:02}:{:02}",
      dt.year(),
      dt.month(),
      dt.day(),
      dt.hour(),
      dt.minute()
    ),
    None => "-".to_string(),
  }
}

/// V1.1.5：一屏表单 / 管理账号与平台 / 新对话框属性的模型同步
fn push_v115_props(ui: &MainWindow, st: &AppState, snap: &Value) {
  ui.set_af_mode(SharedString::from(st.af_mode.clone()));
  ui.set_af_provider(SharedString::from(st.af_provider.clone()));
  let short = if st.af_provider == "outlook" || st.af_provider == "gmail" {
    mail_provider_label(&st.af_provider)
  } else {
    provider_short(snap, &st.af_provider)
  };
  let (title, sub) = if st.af_mode == "add" {
    (format!("新增 {short} 账号"), String::new())
  } else {
    ("账号设置".to_string(), format!("{short} · {}", st.af_alias))
  };
  ui.set_af_title(SharedString::from(title));
  ui.set_af_sub(SharedString::from(sub));
  ui.set_af_alias(SharedString::from(st.af_alias.clone()));
  ui.set_af_raw_cookies(SharedString::from(st.af_raw_cookies.clone()));
  ui.set_af_proxy_mode(SharedString::from(st.af_proxy_mode.clone()));
  ui.set_af_proxy_url(SharedString::from(st.af_proxy_url.clone()));
  ui.set_af_pool_id(SharedString::from(st.af_pool_id.clone()));
  ui.set_af_pool_node(SharedString::from(st.af_pool_node.clone()));
  let pools: Vec<NavItem> = snap
    .get("proxyPools")
    .and_then(Value::as_array)
    .map(|arr| {
      arr
        .iter()
        .map(|p| NavItem {
          id: SharedString::from(jstr(p, "id").to_string()),
          label: SharedString::from(jstr(p, "name").to_string()),
          active: st.af_pool_id == jstr(p, "id"),
          glyph: SharedString::default(),
        })
        .collect()
    })
    .unwrap_or_default();
  // V1.1.14：单一下拉框显示当前代理池名 + 固定已选摘要 + 节点的协议/延迟小标签
  let af_pool_label = pools
    .iter()
    .find(|p| p.id == st.af_pool_id)
    .map(|p| p.label.to_string())
    .unwrap_or_default();
  ui.set_af_pool_label(SharedString::from(af_pool_label));
  if !sig_skip("af_pools", format!("{:?}", pools)) {
    // V1.1.16（第 8 项）：轻量签名跳过 —— 无变化不重建 VecModel
    ui.set_af_pools(ModelRc::new(VecModel::from(pools)));
  }
  // V1.1.8：选中代理池后直接给出该池真实节点列表（首项自动轮询，可搜索过滤）
  let af_nodes = if st.af_pool_id.is_empty() {
    Vec::new()
  } else {
    pool_nodes_for(snap, &st.af_pool_id, &st.af_node_query, &st.af_pool_node, true, true)
  };
  ui.set_af_pool_open(st.af_pool_open);
  let bound_text = if st.af_pool_bound.trim().is_empty() {
    "尚未选择节点".to_string()
  } else {
    st.af_pool_bound.clone()
  };
  ui.set_af_pool_bound_text(SharedString::from(bound_text));
  let af_node_tag = af_nodes
    .iter()
    .find(|n| n.checked && !n.id.is_empty())
    .map(|n| n.sub.to_string())
    .unwrap_or_default();
  ui.set_af_pool_node_tag(SharedString::from(af_node_tag));
  if !sig_skip("af_nodes", format!("{:?}", af_nodes)) {
    // V1.1.16（第 8 项）：轻量签名跳过 —— 无变化不重建 VecModel
    ui.set_af_pool_nodes(ModelRc::new(VecModel::from(af_nodes)));
  }
  ui.set_af_node_query(SharedString::from(st.af_node_query.clone()));
  ui.set_af_tz_mode(SharedString::from(st.af_tz_mode.clone()));
  ui.set_af_tz(SharedString::from(st.af_tz.clone()));
  ui.set_af_lang(SharedString::from(st.af_lang.clone()));
  ui.set_af_env(SharedString::from(st.af_env.clone()));
  let env_mobile = snap
    .pointer(&format!("/settings/providerBrowserEnv/{}/mode", st.af_provider))
    .and_then(Value::as_str)
    .map(|m| m == "mobile")
    .unwrap_or(false);
  ui.set_af_env_platform_label(SharedString::from(if env_mobile { "跟随平台（手机）" } else { "跟随平台（桌面）" }));
  ui.set_af_fp_seed(SharedString::from(if st.af_fp_seed.is_empty() { "…".to_string() } else { st.af_fp_seed.clone() }));
  ui.set_af_status(SharedString::from(st.af_status.clone()));
  ui.set_af_test_tz(SharedString::from(st.af_test_tz.clone()));
  ui.set_af_test_region(SharedString::from(st.af_test_region.clone()));
  ui.set_af_error(SharedString::from(st.af_error.clone()));
  ui.set_af_busy(st.af_busy);
  ui.set_af_cookie_import_open(st.af_cookie_import_open);
  ui.set_af_cookie_import(SharedString::from(st.af_cookie_import.clone()));

  ui.set_pf_mode(SharedString::from(st.pf_mode.clone()));
  ui.set_pf_id(SharedString::from(st.pf_id.clone()));
  ui.set_pf_name(SharedString::from(st.pf_name.clone()));
  ui.set_pf_short(SharedString::from(st.pf_short.clone()));
  ui.set_pf_url(SharedString::from(st.pf_url.clone()));
  ui.set_pf_hosts(SharedString::from(st.pf_hosts.clone()));
  ui.set_pf_lang(SharedString::from(st.pf_lang.clone()));
  ui.set_pf_env(SharedString::from(st.pf_env.clone()));
  ui.set_pf_builtin(st.pf_builtin);
  ui.set_pf_busy(st.pf_busy);
  ui.set_pf_error(SharedString::from(st.pf_error.clone()));

  let mg_rows = build_mg_rows(st, snap);
  ui.set_mg_selected_count(st.mg_checked.len() as i32);
  ui.set_mg_any_hidden(!st.hidden_providers.is_empty());
  ui.set_mg_status(SharedString::from(st.mg_status.clone()));
  if !sig_skip("mg_rows", format!("{:?}", mg_rows)) {
    // V1.1.16（第 8 项）：轻量签名跳过 —— 无变化不重建 VecModel
    ui.set_mg_rows(ModelRc::new(VecModel::from(mg_rows)));
  }

  // V1.1.8：添加邮箱弹窗补齐项（代理方式 / 代理池节点 / 时区 / 语言 / 环境）+ 邮箱舞台头部 + 快速发信草稿
  ui.set_mail_form_proxy_mode(SharedString::from(st.mail_form_proxy_mode.clone()));
  ui.set_mail_form_pool_id(SharedString::from(st.mail_form_pool_id.clone()));
  ui.set_mail_form_pool_node(SharedString::from(st.mail_form_pool_node.clone()));
  ui.set_mail_form_node_query(SharedString::from(st.mail_form_node_query.clone()));
  ui.set_mail_form_tz_mode(SharedString::from(st.mail_form_tz_mode.clone()));
  ui.set_mail_form_tz(SharedString::from(st.mail_form_tz.clone()));
  ui.set_mail_form_lang(SharedString::from(st.mail_form_lang.clone()));
  ui.set_mail_form_env(SharedString::from(st.mail_form_env.clone()));
  let m_pools: Vec<NavItem> = snap
    .get("proxyPools")
    .and_then(Value::as_array)
    .map(|arr| {
      arr
        .iter()
        .map(|p| NavItem {
          id: SharedString::from(jstr(p, "id").to_string()),
          label: SharedString::from(jstr(p, "name").to_string()),
          active: st.mail_form_pool_id == jstr(p, "id"),
          glyph: SharedString::default(),
        })
        .collect()
    })
    .unwrap_or_default();
  ui.set_mail_form_pools(ModelRc::new(VecModel::from(m_pools)));
  let m_nodes = if st.mail_form_pool_id.is_empty() {
    Vec::new()
  } else {
    // 邮箱只能用池里的手工代理节点（订阅节点依赖 sing-box，仅指纹浏览器可用）
    pool_nodes_for(snap, &st.mail_form_pool_id, &st.mail_form_node_query, &st.mail_form_pool_node, true, true)
  };
  ui.set_mail_form_pool_nodes(ModelRc::new(VecModel::from(m_nodes)));
  if let Some((idx, a)) = st.mail_accounts.iter().enumerate().find(|(_, a)| a.id == st.mail_active) {
    let label = if a.alias.is_empty() { a.email.clone() } else { a.alias.clone() };
    ui.set_mail_active_initial(SharedString::from(initial_of(&label)));
    ui.set_mail_active_label(SharedString::from(label));
    ui.set_mail_active_email(SharedString::from(a.email.clone()));
    ui.set_mail_active_provider(SharedString::from(a.provider.clone()));
    ui.set_mail_active_connected(a.connected && a.last_error.is_empty());
    ui.set_mail_active_idx(idx as i32);
  } else {
    ui.set_mail_active_label(SharedString::default());
    ui.set_mail_active_initial(SharedString::default());
    ui.set_mail_active_email(SharedString::default());
    ui.set_mail_active_provider(SharedString::default());
    ui.set_mail_active_connected(false);
    ui.set_mail_active_idx(-1);
  }
  ui.set_mail_quick_draft(SharedString::from(st.mail_quick_draft.clone()));
  let app_g = ui.global::<App>();
  app_g.set_mail_quick_text(SharedString::from(st.mail_quick_draft.clone()));
  // V1.1.14：Cloudflare 同步页（云端占用卡片 / 同步内容 / 输入框 / 底部元数据）
  let cf_url_val = st
    .setup_inputs
    .get("cf_url")
    .cloned()
    .unwrap_or_else(|| snap.pointer("/settings/cfSync/url").and_then(Value::as_str).unwrap_or("").to_string());
  let cf_pass_val = st
    .setup_inputs
    .get("cf_pass")
    .cloned()
    .unwrap_or_else(|| snap.pointer("/settings/cfSync/passphrase").and_then(Value::as_str).unwrap_or("").to_string());
  app_g.set_cf_url(SharedString::from(cf_url_val));
  app_g.set_cf_pass(SharedString::from(cf_pass_val));
  let cf = snap.get("cfSyncStatus").cloned().unwrap_or(Value::Null);
  // V1.1.18（第 16 项）：同步页顶部连接状态（已连接（实时推送中）/ 连接中… / 未连接）
  app_g.set_cf_connected(jb(&cf, "connected"));
  app_g.set_cf_connecting(jb(&cf, "connecting"));
  app_g.set_cf_enabled(jb(&cf, "enabled"));
  app_g.set_cf_last_sync(SharedString::from(fmt_cf_ts(cf.get("lastSyncAtMs").and_then(Value::as_u64).unwrap_or(0))));
  app_g.set_cf_last_push(SharedString::from(fmt_cf_ts(cf.get("lastPushAtMs").and_then(Value::as_u64).unwrap_or(0))));
  let cf_room = jstr(&cf, "roomId").trim().to_string();
  app_g.set_cf_room_id(SharedString::from(if cf_room.is_empty() { "-".to_string() } else { cf_room }));
  app_g.set_cf_meta_total(SharedString::from(st.cf_ui_meta_total.clone()));
  app_g.set_cf_meta_chunks(SharedString::from(st.cf_ui_meta_chunks.clone()));
  app_g.set_cf_meta_generation(SharedString::from(st.cf_ui_meta_generation.clone()));
  app_g.set_cf_meta_device_time(SharedString::from(st.cf_ui_meta_device_time.clone()));
  let est_labels_ss: Vec<SharedString> = st.cf_ui_est_labels.iter().map(|x| SharedString::from(x.clone())).collect();
  app_g.set_cf_est_labels(ModelRc::new(VecModel::from(est_labels_ss)));
  app_g.set_pool_testing(st.pool_edit_testing);
  app_g.set_pool_edit_query(SharedString::from(st.pool_edit_query.clone()));
}

/// V1.1.14：把「代理池 id + 节点 id」格式化为界面摘要（如 `赔钱机场2T · SG新加坡02-0.1倍｜电信联通推荐` / `池名 · 自动轮询`）。
fn pool_binding_summary(snap: &Value, pool_id: &str, node_id: &str) -> String {
  let pool_id = pool_id.trim();
  let node_id = node_id.trim();
  if pool_id.is_empty() {
    return "尚未选择节点".to_string();
  }
  let pool = snap
    .get("proxyPools")
    .and_then(Value::as_array)
    .and_then(|a| a.iter().find(|p| jstr(p, "id") == pool_id));
  let pname = pool.map(|p| jstr(p, "name").to_string()).unwrap_or_else(|| "代理池".to_string());
  if node_id.is_empty() {
    return format!("{pname} · 自动轮询");
  }
  if let Some(raw) = node_id.strip_prefix("manual:") {
    let host = url::Url::parse(raw)
      .ok()
      .and_then(|u| u.host_str().map(|h| format!("{}{}", h, u.port().map(|p| format!(":{p}")).unwrap_or_default())))
      .unwrap_or_else(|| raw.to_string());
    return format!("{pname} · {host}");
  }
  let nname = pool
    .and_then(|p| p.get("subscriptionNodes").and_then(Value::as_array))
    .and_then(|a| a.iter().find(|n| jstr(n, "id") == node_id))
    .map(|n| jstr(n, "name").to_string())
    .filter(|x| !x.trim().is_empty())
    .unwrap_or_else(|| node_id.to_string());
  format!("{pname} · {nname}")
}

/// V1.1.8：某代理池的真实节点列表（第一项「自动轮询」id=""）；allow_sub=true 时一并列出订阅节点（账号表单用）
fn pool_nodes_for(snap: &Value, pool_id: &str, query: &str, selected: &str, allow_auto: bool, allow_sub: bool) -> Vec<DlgItem> {
  let mut out: Vec<DlgItem> = Vec::new();
  let q = query.trim().to_lowercase();
  fn mk(id: &str, label: &str, sub: &str, checked: bool) -> DlgItem {
    DlgItem {
      id: SharedString::from(id.to_string()),
      label: SharedString::from(label.to_string()),
      sub: SharedString::from(sub.to_string()),
      glyph: SharedString::default(),
      color: slint::Color::default(),
      removable: false,
      checked,
      danger: false,
      collapsed: false,
    }
  }
  if allow_auto && q.is_empty() {
    out.push(mk("", "自动轮询", "推荐", selected.trim().is_empty()));
  }
  let Some(pool) = snap
    .get("proxyPools")
    .and_then(Value::as_array)
    .and_then(|a| a.iter().find(|p| jstr(p, "id") == pool_id))
  else {
    return out;
  };
  if let Some(arr) = pool.get("proxies").and_then(Value::as_array) {
    for raw in arr.iter().filter_map(Value::as_str) {
      let label = raw.rsplit('@').next().unwrap_or(raw).to_string();
      if !q.is_empty() && !label.to_lowercase().contains(&q) {
        continue;
      }
      let id = format!("manual:{raw}");
      out.push(mk(&id, &label, "手工节点", selected == id));
    }
  }
  if allow_sub {
    if let Some(arr) = pool.get("subscriptionNodes").and_then(Value::as_array) {
      for n in arr {
        if n.get("enabled").and_then(Value::as_bool) == Some(false) {
          continue;
        }
        let name = jstr(n, "name");
        let label = if name.is_empty() { jstr(n, "server").to_string() } else { name.to_string() };
        if !q.is_empty() && !label.to_lowercase().contains(&q) {
          continue;
        }
        let id = jstr(n, "id").to_string();
        out.push(mk(&id, &label, jstr(n, "protocol"), selected == id));
      }
    }
  }
  // V1.1.14：未搜索时把「当前选中的节点」置顶到「自动轮询」紧下方，打开编辑弹窗一眼就能看到当前选择
  if q.is_empty() && allow_auto {
    if let Some(pos) = out.iter().position(|it| !it.id.is_empty() && it.checked) {
      if pos > 1 {
        let item = out.remove(pos);
        out.insert(1, item);
      }
    }
  }
  out
}

/// V1.1.8：把邮箱表单的「代理池 + 节点」解析为 mailbox 可用的独立代理 URL。
/// 只有池里的手工代理（pool.proxies）能直接喂给 IMAP/SMTP 客户端；订阅节点依赖 sing-box 本地转发，仅浏览器可用。
fn resolve_mail_pool_proxy(snap: &Value, pool_id: &str, node_id: &str, email: &str) -> Result<String, String> {
  let Some(pool) = snap
    .get("proxyPools")
    .and_then(Value::as_array)
    .and_then(|a| a.iter().find(|p| jstr(p, "id") == pool_id))
  else {
    return Err("所选代理池已不存在，请重新选择".to_string());
  };
  let proxies: Vec<&str> = pool
    .get("proxies")
    .and_then(Value::as_array)
    .map(|a| a.iter().filter_map(Value::as_str).collect())
    .unwrap_or_default();
  if proxies.is_empty() {
    return Err("该代理池没有手工代理节点（只有订阅节点，仅指纹浏览器可用）；邮箱请改用「独立代理」填写 socks5:// 或 http://".to_string());
  }
  let nid = node_id.trim();
  if let Some(raw) = nid.strip_prefix("manual:") {
    // 允许 URL 编码差异：以原始字符串比对
    if proxies.iter().any(|p| *p == raw) {
      return Ok(raw.to_string());
    }
    return Err("所选节点不在该代理池中，请重新选择".to_string());
  }
  if !nid.is_empty() {
    return Err("订阅节点依赖 sing-box 本地转发，邮箱独立代理请改选手工节点或「独立代理」".to_string());
  }
  // 自动轮询：按邮箱哈希稳定选一个手工节点（同一邮箱不飘）
  let mut h: u64 = 1469598103934665603;
  for b in email.to_ascii_lowercase().bytes() {
    h ^= b as u64;
    h = h.wrapping_mul(1099511628211);
  }
  let idx = (h as usize) % proxies.len();
  Ok(proxies[idx].to_string())
}

/// V1.1.10：统一账号弹窗里邮箱的代理池解析（绝不因订阅节点报错）：优先所选节点 → sing-box 本地转发 → 手工节点 → 直连。
fn resolve_mail_pool_proxy_any(snap: &Value, pool_id: &str, node_id: &str, email: &str) -> String {
  let Some(pool) = snap
    .get("proxyPools")
    .and_then(Value::as_array)
    .and_then(|a| a.iter().find(|p| jstr(p, "id") == pool_id))
  else {
    return String::new();
  };
  let proxies: Vec<&str> = pool
    .get("proxies")
    .and_then(Value::as_array)
    .map(|a| a.iter().filter_map(Value::as_str).collect())
    .unwrap_or_default();
  let nid = node_id.trim();
  if let Some(raw) = nid.strip_prefix("manual:") {
    if proxies.iter().any(|p| *p == raw) {
      return raw.to_string();
    }
  }
  if !nid.is_empty() {
    if let Some(local) = mailbox::pool_local_proxy_for_node(pool_id, nid) {
      return local;
    }
  }
  if proxies.is_empty() {
    return String::new();
  }
  let mut h: u64 = 1469598103934665603;
  for b in email.to_ascii_lowercase().bytes() {
    h ^= b as u64;
    h = h.wrapping_mul(1099511628211);
  }
  proxies[(h as usize) % proxies.len()].to_string()
}

/// V1.1.10：代理池测速需要一个合法的 provider 标识（之前传空串 / 池 id 会被后端以「无效的服务标识」拒绝 → 看起来没测速）。
fn default_test_provider_id(ctx: &Arc<AppCtx>) -> String {
  let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
  if let Some(snap) = st.snapshot.as_ref() {
    if let Some(accs) = snap.get("accounts").and_then(Value::as_array) {
      for a in accs {
        let pid = jstr(a, "providerId");
        if !pid.is_empty() {
          return pid.to_string();
        }
      }
    }
    if let Some(provs) = snap.get("providers").and_then(Value::as_array) {
      for p in provs {
        let pid = jstr(p, "id");
        if !pid.is_empty() {
          return pid.to_string();
        }
      }
    }
  }
  "cue".to_string()
}

/// V1.1.10：新增账号保存成功后自动拉起对应指纹浏览器登录（与网页状态卡「打开」同一套命令）
fn launch_login_browser_for_new_account(ctx: &Arc<AppCtx>, pid: &str, uuid: &str, slot: usize) {
  match pid {
    "pickle" => run_cmd_snapshot(ctx, "start_pickle_browser_login", json!({ "uuid": uuid })),
    "cue" => run_cmd_snapshot(ctx, "start_cue_browser_login", json!({ "uuid": uuid })),
    "hark" => run_cmd_snapshot(ctx, "reopen_hark_browser_login", json!({ "uuid": uuid })),
    "dot" => run_cmd_snapshot(ctx, "start_dot_browser_login", json!({ "uuid": uuid })),
    "gemini" => run_cmd_snapshot(ctx, "start_gemini_browser_login", json!({ "uuid": uuid })),
    "xiaodou" => run_cmd_snapshot(ctx, "start_xiaodou_qr_login", json!({ "uuid": uuid })),
    _ => start_fp_launch(ctx, slot, pid, uuid),
  }
}

fn build_mg_rows(st: &AppState, snap: &Value) -> Vec<DlgItem> {
  let mut out: Vec<DlgItem> = Vec::new();
  // V1.1.14：邮箱账号（Outlook / Gmail）也纳入管理面板，与 AI 账号统一查看 / 新增 / 删除
  for (mpid, mlabel) in [("outlook", "Outlook 邮箱"), ("gmail", "Gmail 邮箱")] {
    let m_accs: Vec<&MailAccount> = st
      .mail_accounts
      .iter()
      .filter(|a| a.provider.eq_ignore_ascii_case(mpid))
      .collect();
    let gid = format!("mail:{}", mpid);
    let collapsed_m = st.mg_collapsed.contains(&gid);
    out.push(DlgItem {
      id: SharedString::from(gid.clone()),
      label: SharedString::from(mlabel.to_string()),
      sub: SharedString::from(format!("{} 个账号 · 内置邮箱", m_accs.len())),
      glyph: SharedString::from("H"),
      color: slint::Color::default(),
      removable: false,
      checked: false,
      danger: false,
      collapsed: collapsed_m,
    });
    if collapsed_m {
      continue;
    }
    for a in m_accs {
      let alias = if a.alias.trim().is_empty() { a.email.clone() } else { a.alias.clone() };
      out.push(DlgItem {
        id: SharedString::from(format!("mailacc:{}:{}", mpid, a.id)),
        label: SharedString::from(alias),
        sub: SharedString::from(a.email.clone()),
        glyph: SharedString::from("A"),
        color: slint::Color::default(),
        removable: false,
        checked: false,
        danger: false,
        collapsed: false,
      });
    }
  }
  let accounts = snap.get("accounts").and_then(Value::as_array).cloned().unwrap_or_default();
  for p in snap.get("providers").and_then(Value::as_array).cloned().unwrap_or_default() {
    let pid = jstr(&p, "id").to_string();
    if pid.is_empty() || !p.get("enabled").and_then(Value::as_bool).unwrap_or(true) {
      continue;
    }
    let custom = jb(&p, "isCustom") || pid.starts_with("custom") || jstr(&p, "statusText") == "自定义站点";
    let hidden = st.hidden_providers.contains(&pid);
    let accs: Vec<&Value> = accounts.iter().filter(|a| jstr(a, "providerId") == pid).collect();
    let all_checked = !accs.is_empty()
      && accs.iter().all(|a| {
        st.mg_checked
          .contains(&format!("{}:{}", pid, jstr(a, "uuid")))
      });
    let name = if jstr(&p, "name").is_empty() { pid.clone() } else { jstr(&p, "name").to_string() };
    let tag = if hidden {
      "已隐藏".to_string()
    } else if custom {
      "自定义平台".to_string()
    } else {
      "内置平台".to_string()
    };
    let collapsed = st.mg_collapsed.contains(&pid);
    out.push(DlgItem {
      id: SharedString::from(pid.clone()),
      label: SharedString::from(name),
      sub: SharedString::from(format!("{} 个账号 · {}", accs.len(), tag)),
      glyph: SharedString::from("H"),
      color: slint::Color::default(),
      removable: custom,
      checked: all_checked,
      danger: hidden,
      collapsed,
    });
    if collapsed {
      continue;
    }
    for a in accs {
      let uuid = jstr(a, "uuid").to_string();
      let key = format!("{}:{}", pid, uuid);
      let alias = alias_of(a);
      out.push(DlgItem {
        id: SharedString::from(key.clone()),
        label: SharedString::from(alias),
        sub: SharedString::from(format!("#{}", uuid.chars().take(6).collect::<String>())),
        glyph: SharedString::from("A"),
        color: slint::Color::default(),
        removable: false,
        checked: st.mg_checked.contains(&key),
        danger: false,
        collapsed: false,
      });
    }
  }
  out
}

fn open_manage_panel(ctx: &Arc<AppCtx>) {
  let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
  st.mg_checked.clear();
  st.mg_status.clear();
  st.mg_open = true;
  st.dlg = DialogState {
    kind: 12,
    title: "管理账号与平台".into(),
    ..Default::default()
  };
  drop(st);
  refresh_now(ctx);
}

fn open_account_form(ctx: &Arc<AppCtx>, mode: &str, pid: &str, uuid: &str) {
  let (snap, fp_seed) = {
    let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    let seed = st
      .fp_states
      .get(uuid)
      .and_then(|v| v.get("seed"))
      .and_then(Value::as_u64)
      .unwrap_or(0);
    (st.snapshot.clone().unwrap_or(Value::Null), seed)
  };
  let acc = if mode == "edit" { snap_account(&snap, pid, uuid).cloned() } else { None };
  // V1.1.11：邮箱账号（m:<id>）也走同一个 AccountModal 编辑（备注 / 代理 / 代理池 / 时区 / 语言 / 浏览器环境）。
  let mail_acc = if mode == "edit" && acc.is_none() { mailbox::find_account(uuid) } else { None };
  {
    let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    st.af_mode = mode.to_string();
    st.af_provider = if let Some(ma) = mail_acc.as_ref() { ma.provider.clone() } else { pid.to_string() };
    st.af_uuid = uuid.to_string();
    st.af_status.clear();
    st.af_error.clear();
    st.af_busy = false;
    st.af_node_query.clear();
    st.af_cookie_import_open = false;
    st.af_cookie_import.clear();
    st.af_test_tz.clear();
    st.af_test_region.clear();
    if let Some(a) = acc.as_ref() {
      st.af_alias = alias_of(a);
      let pool_id = jstr(a, "proxyPoolId").to_string();
      let proxy_url = jstr(a, "proxyUrl").to_string();
      st.af_proxy_mode = if !pool_id.is_empty() {
        "pool".into()
      } else if !proxy_url.is_empty() {
        "manual".into()
      } else {
        "direct".into()
      };
      st.af_pool_id = pool_id;
      st.af_pool_node = jstr(a, "proxyPoolNodeId").to_string();
      st.af_proxy_url = proxy_url;
      let tz = jstr(a, "timezone").trim().to_string();
      st.af_tz_mode = if tz.is_empty() || tz == "跟随代理" { "proxy".into() } else { "manual".into() };
      st.af_tz = if st.af_tz_mode == "manual" { tz } else { String::new() };
      let lang = jstr(a, "launchLang").trim().to_string();
      st.af_lang = if lang.is_empty() { "system".into() } else { lang };
      let env = jstr(a, "browserEnv").trim().to_string();
      st.af_env = if env == "mobile" { "mobile".into() } else if env == "desktop" { "desktop".into() } else { "follow".into() };
      st.af_fp_seed = if fp_seed > 0 { format!("FP #{fp_seed}") } else { String::new() };
      st.af_raw_cookies.clear();
    } else if let Some(ma) = mail_acc.as_ref() {
      st.af_alias = ma.alias.clone();
      let pool_id = ma.pool_id.clone();
      let proxy_url = ma.proxy_url.clone();
      st.af_proxy_mode = if ma.proxy_mode == "pool" && !pool_id.is_empty() {
        "pool".into()
      } else if !proxy_url.is_empty() {
        "manual".into()
      } else if ma.proxy_mode == "pool" {
        "pool".into()
      } else {
        "direct".into()
      };
      st.af_pool_id = pool_id;
      st.af_pool_node = ma.pool_node.clone();
      st.af_proxy_url = proxy_url;
      let tz = ma.timezone.trim().to_string();
      st.af_tz_mode = if tz.is_empty() { "proxy".into() } else { "manual".into() };
      st.af_tz = tz;
      let lang = ma.lang.trim().to_string();
      st.af_lang = if lang.is_empty() { "system".into() } else { lang };
      let env = ma.browser_env.trim().to_string();
      st.af_env = if env == "mobile" { "mobile".into() } else if env == "desktop" { "desktop".into() } else { "follow".into() };
      st.af_fp_seed = if ma.fp_seed > 0 { format!("FP #{}", ma.fp_seed) } else { String::new() };
      st.af_raw_cookies.clear();
    } else {
      st.af_alias.clear();
      st.af_raw_cookies.clear();
      st.af_proxy_mode = "direct".into();
      st.af_proxy_url.clear();
      st.af_pool_id.clear();
      st.af_pool_node.clear();
      st.af_tz_mode = "proxy".into();
      st.af_tz.clear();
      st.af_lang = "system".into();
      st.af_env = "follow".into();
      st.af_fp_seed.clear();
    }
    st.af_pool_open = false;
    st.af_pool_bound = pool_binding_summary(&snap, &st.af_pool_id, &st.af_pool_node);
    st.af_pool_bound_id = st.af_pool_id.clone();
    st.af_pool_bound_node = st.af_pool_node.clone();
    let prov_short = if let Some(ma) = mail_acc.as_ref() {
      mail_provider_label(&ma.provider)
    } else if pid == "outlook" || pid == "gmail" {
      mail_provider_label(pid)
    } else {
      provider_short(&snap, pid)
    };
    st.dlg = DialogState {
      kind: 10,
      title: if mode == "add" {
        format!("新增 {prov_short} 账号")
      } else if mail_acc.is_some() {
        "邮箱设置".to_string()
      } else {
        "账号设置".to_string()
      },
      ..Default::default()
    };
  }
  refresh_now(ctx);
  if mode == "edit" && !uuid.is_empty() && mail_acc.is_none() {
    let ctx2 = Arc::clone(ctx);
    let uuid_s = uuid.to_string();
    run_cmd(ctx, "get_fp_account_state", json!({ "uuid": uuid_s }), move |ctx, res| {
      if let Ok(v) = res {
        if let Some(seed) = v.get("seed").and_then(Value::as_u64) {
          ctx.state.lock().unwrap_or_else(|e| e.into_inner()).af_fp_seed = format!("FP #{seed}");
          refresh_now(ctx);
        }
      }
      let _ = &ctx2;
    });
  }
}

fn handle_acct_form_action(ctx: &Arc<AppCtx>, action: &str) {
  match action {
    "cancel" => {
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.dlg = DialogState::default();
      drop(st);
      refresh_now(ctx);
    }
    "toggle-import" => {
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.af_cookie_import_open = !st.af_cookie_import_open;
      drop(st);
      refresh_now(ctx);
    }
    "test-proxy" => {
      let (pid, uuid, mode, purl, pool, node) = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        (st.af_provider.clone(), st.af_uuid.clone(), st.af_proxy_mode.clone(), st.af_proxy_url.clone(), st.af_pool_id.clone(), st.af_pool_node.clone())
      };
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.af_status = "正在测试代理连通性…".into();
      }
      refresh_now(ctx);
      let test_pid = if pid == "outlook" || pid == "gmail" {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.snapshot
          .as_ref()
          .and_then(|s| s.get("accounts").and_then(Value::as_array))
          .and_then(|a| a.first())
          .map(|a| jstr(a, "providerId").to_string())
          .filter(|p| !p.is_empty())
          .unwrap_or_else(|| "cue".to_string())
      } else {
        pid.clone()
      };
      let (pool_key, mail_key) = (
        format!("{}:{}", pool.trim(), node.trim()),
        if uuid.is_empty() { String::new() } else { format!("mail:{}", uuid) },
      );
      let mut args = json!({
        "providerId": test_pid,
        "proxyUrl": if mode == "manual" { purl } else { String::new() },
        "proxyPoolId": if mode == "pool" && !pool.is_empty() { Some(pool) } else { None },
        "proxyPoolNodeId": if mode == "pool" && !node.is_empty() { Some(node) } else { None },
        "accountUuid": if uuid.is_empty() { None } else { Some(uuid) },
      });
      run_cmd(ctx, "test_account_proxy", args.take(), move |ctx, res| {
        let mut exit_tz = String::new();
        let mut exit_region = String::new();
        let mut lat_ok: u64 = 0;
        let msg = match res {
          Ok(v) => {
            let ok = v.get("ok").and_then(Value::as_bool).unwrap_or(false);
            if ok {
              let ms = v.get("latencyMs").and_then(Value::as_u64).unwrap_or(0);
              if ms > 0 {
                lat_ok = ms;
              }
              let ip = v.get("exitIp").and_then(Value::as_str).unwrap_or("").trim().to_string();
              let loc = v.get("exitLocation").and_then(Value::as_str).unwrap_or("").trim().to_string();
              exit_tz = v.get("timezone").and_then(Value::as_str).unwrap_or("").trim().to_string();
              exit_region = loc.clone();
              let mut s = format!("连通 · {ms} ms");
              if !loc.is_empty() {
                s.push_str(&format!(" · 出口 {loc}"));
              } else if !ip.is_empty() {
                s.push_str(&format!(" · 出口 {ip}"));
              }
              if !exit_tz.is_empty() {
                s.push_str(&format!(" · 时区 {exit_tz}"));
              }
              s
            } else {
              format!("失败：{}", jstr(&v, "message").chars().take(80).collect::<String>())
            }
          }
          Err(e) => format!("失败：{}", e.chars().take(80).collect::<String>()),
        };
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.af_status = msg;
        st.af_test_tz = exit_tz;
        st.af_test_region = exit_region;
        if lat_ok > 0 {
          if mode == "pool" && !pool_key.ends_with(':') {
            st.pool_node_latency.insert(pool_key.clone(), lat_ok);
          }
          if !mail_key.is_empty() {
            st.pool_node_latency.insert(mail_key.clone(), lat_ok);
          }
        }
        drop(st);
        refresh_now(ctx);
      });
    }
    "rotate-seed" => {
      let (pid, uuid) = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        (st.af_provider.clone(), st.af_uuid.clone())
      };
      if uuid.is_empty() {
        return;
      }
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.af_busy = true;
        st.af_status = "正在换新指纹…".into();
      }
      refresh_now(ctx);
      run_cmd(
        ctx,
        "rotate_fp_seed",
        json!({ "provider_id": pid, "uuid": uuid, "auth_only": true }),
        move |ctx, res| {
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          st.af_busy = false;
          match res {
            Ok(v) => {
              let seed = v.as_u64().or_else(|| v.get("seed").and_then(Value::as_u64)).unwrap_or(0);
              st.af_fp_seed = if seed > 0 { format!("FP #{seed}") } else { st.af_fp_seed.clone() };
              st.af_status = format!("已换新指纹：{}", st.af_fp_seed);
            }
            Err(e) => st.af_status = format!("换新指纹失败：{}", e.chars().take(80).collect::<String>()),
          }
          drop(st);
          refresh_now(ctx);
        },
      );
    }
    "import-cookies" => {
      let (pid, uuid, raw) = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        (st.af_provider.clone(), st.af_uuid.clone(), st.af_cookie_import.trim().to_string())
      };
      if raw.is_empty() || uuid.is_empty() {
        return;
      }
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.af_busy = true;
      }
      refresh_now(ctx);
      run_cmd(ctx, "import_account_cookies", json!({ "provider_id": pid, "uuid": uuid, "raw_cookies": raw }), move |ctx, res| {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.af_busy = false;
        match res {
          Ok(_) => {
            maybe_apply_snapshot_result(ctx, &res);
            st.af_cookie_import.clear();
            st.af_cookie_import_open = false;
            st.af_status = "Cookie 已导入并保存".into();
          }
          Err(e) => st.af_error = format!("导入失败：{}", e.chars().take(100).collect::<String>()),
        }
        drop(st);
        refresh_now(ctx);
      });
    }
    "clear-cookie" => {
      let (pid, uuid) = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        (st.af_provider.clone(), st.af_uuid.clone())
      };
      if uuid.is_empty() {
        return;
      }
      open_confirm(
        ctx,
        "清除该账号数据",
        "将清除该账号在本机的 Cookie 与浏览器数据（保留账号条目、指纹种子与配置），确定继续？",
        "清除数据",
        true,
        DlgAction::ClearAccountData(pid, uuid),
      );
    }
    "save" => {
      let (
        mode, pid, uuid, alias, raw, pmode, purl, pool, node, tzmode, tz, lang, env, busy, test_tz,
      ) = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        (
          st.af_mode.clone(),
          st.af_provider.clone(),
          st.af_uuid.clone(),
          st.af_alias.trim().to_string(),
          st.af_raw_cookies.trim().to_string(),
          st.af_proxy_mode.clone(),
          st.af_proxy_url.trim().to_string(),
          st.af_pool_id.clone(),
          st.af_pool_node.trim().to_string(),
          st.af_tz_mode.clone(),
          st.af_tz.trim().to_string(),
          st.af_lang.clone(),
          st.af_env.clone(),
          st.af_busy,
          st.af_test_tz.clone(),
        )
      };
      if busy {
        return;
      }
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.af_busy = true;
        st.af_error.clear();
      }
      refresh_now(ctx);
      let proxy_url = if pmode == "manual" { purl.clone() } else { String::new() };
      let has_pool = !pool.is_empty();
      let pool_id = if pmode == "pool" && has_pool { Some(pool.clone()) } else { None };
      // V1.1.8：只有确实选了代理池时才带节点（修复清空代理池后仍把旧节点写进保存参数的 bug）
      let node_id = if pmode == "pool" && has_pool && !node.is_empty() { Some(node.clone()) } else { None };
      let tz_final = if tzmode == "manual" {
        tz.clone()
      } else if tzmode == "proxy" {
        test_tz.clone()
      } else {
        String::new()
      };
      if mode == "edit" && mailbox::find_account(&uuid).is_some() {
        // V1.1.11：邮箱账号设置保存（与 AI 账号同一个 AccountModal）：备注 / 代理方式 / 代理池 / 时区 / 语言 / 浏览器环境
        let snap_now = ctx
          .state
          .lock()
          .unwrap_or_else(|e| e.into_inner())
          .snapshot
          .clone()
          .unwrap_or(Value::Null);
        let proxy_eff = match pmode.as_str() {
          "pool" => {
            if pool.trim().is_empty() {
              String::new()
            } else {
              resolve_mail_pool_proxy_any(&snap_now, &pool, &node, &alias)
            }
          }
          "manual" => purl.clone(),
          _ => String::new(),
        };
        let proxy_mode_eff = if pmode == "pool" && !pool.trim().is_empty() {
          "pool"
        } else if proxy_eff.trim().is_empty() {
          "direct"
        } else {
          "manual"
        };
        let cur_email = mailbox::find_account(&uuid).map(|a| a.email).unwrap_or_default();
        let lang_eff = if lang.trim().is_empty() { "system".to_string() } else { lang.clone() };
        let save_res = mailbox::update_account_settings(
          &uuid,
          &alias,
          &cur_email,
          &proxy_eff,
          proxy_mode_eff,
          if proxy_mode_eff == "pool" { pool.as_str() } else { "" },
          if proxy_mode_eff == "pool" { node.as_str() } else { "" },
          &tz_final,
          &lang_eff,
          &env,
        );
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.af_busy = false;
        match save_res {
          Ok(_) => {
            st.dlg = DialogState::default();
            drop(st);
            mail_set_accounts_refresh(ctx);
            refresh_now(ctx);
            toast(ctx, "邮箱设置已保存");
          }
          Err(e) => {
            st.af_error = format!("保存失败：{}", e.chars().take(140).collect::<String>());
            drop(st);
            refresh_now(ctx);
          }
        }
        return;
      }
      if mode == "add" && (pid == "outlook" || pid == "gmail") {
        // V1.1.10：Outlook / Gmail 统一走 AccountModal → 建邮箱账号 → 自动拉起独立指纹浏览器登录并持久化 Cookie
        let snap_now = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).snapshot.clone().unwrap_or(Value::Null);
        let proxy_eff = match pmode.as_str() {
          "pool" => {
            if pool.trim().is_empty() {
              String::new()
            } else {
              resolve_mail_pool_proxy_any(&snap_now, &pool, &node, &alias)
            }
          }
          "manual" => purl.clone(),
          _ => String::new(),
        };
        let proxy_mode_eff = if pmode == "pool" { "pool" } else if proxy_eff.trim().is_empty() { "direct" } else { "manual" };
        match mailbox::add_account(&pid, "", &alias, &proxy_eff, "oauth", "", "") {
          Ok(acc) => {
            let _ = mailbox::set_account_prefs(
              &acc.id,
              proxy_mode_eff,
              if pmode == "pool" { pool.as_str() } else { "" },
              if pmode == "pool" { node.as_str() } else { "" },
              tz_final.as_str(),
              lang.as_str(),
              env.as_str(),
            );
            let slot = {
              let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
              st.af_busy = false;
              st.dlg = DialogState::default();
              st.mail_active = acc.id.clone();
              st.mail_summaries.clear();
              st.mail_selected = 0;
              st.mail_status.clear();
              st.mail_modes.insert(acc.id.clone(), "协议".to_string());
              st.active_slot.min(3)
            };
            mail_set_accounts_refresh(ctx);
            open_key_in_slot(ctx, slot, &format!("m:{}", acc.id));
            launch_mail_web_login(ctx, &acc.id);
            toast(ctx, "已新增邮箱账号，正在拉起独立指纹浏览器登录并保存 Cookie");
          }
          Err(e) => {
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            st.af_busy = false;
            st.af_error = format!("新增失败：{}", e.chars().take(140).collect::<String>());
            drop(st);
            refresh_now(ctx);
          }
        }
        return;
      }
      if mode == "add" {
        let before_keys: Vec<String> = {
          let snap_now = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).snapshot.clone().unwrap_or(Value::Null);
          snap_now
            .get("accounts")
            .and_then(Value::as_array)
            .map(|arr| {
              arr.iter()
                .filter(|a| jstr(a, "providerId") == pid)
                .map(|a| jstr(a, "uuid").to_string())
                .collect()
            })
            .unwrap_or_default()
        };
        let slot_now = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).active_slot.min(3);
        let mut args = json!({
          "providerId": pid,
          "alias": alias,
          "proxyUrl": proxy_url,
          "timezone": tz_final,
          "launchLang": lang,
        });
        if !raw.is_empty() {
          args["rawCookies"] = Value::String(raw);
        }
        if let Some(pi) = pool_id {
          args["proxyPoolId"] = Value::String(pi);
        }
        if let Some(ni) = node_id {
          args["proxyPoolNodeId"] = Value::String(ni);
        }
        if env != "follow" {
          args["browserEnv"] = Value::String(env);
        }
        let pid_new = pid.clone();
        run_cmd(ctx, "add_account", args, move |ctx, res| {
          let mut new_uuid: Option<String> = None;
          {
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            st.af_busy = false;
            if let Err(e) = &res {
              st.af_error = format!("新增失败：{}", e.chars().take(140).collect::<String>());
            }
          }
          if res.is_ok() {
            maybe_apply_snapshot_result(ctx, &res);
            let found = {
              let st2 = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
              let mut u_found: Option<String> = None;
              if let Some(snap) = st2.snapshot.as_ref() {
                if let Some(arr) = snap.get("accounts").and_then(Value::as_array) {
                  for a in arr {
                    if jstr(a, "providerId") == pid_new {
                      let u = jstr(a, "uuid").to_string();
                      if !u.is_empty() && !before_keys.contains(&u) {
                        u_found = Some(u);
                      }
                    }
                  }
                }
              }
              u_found
            };
            new_uuid = found;
            {
              let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
              st.dlg = DialogState::default();
            }
          }
          if let Some(uuid_new) = new_uuid.clone() {
            // V1.1.10：点「新增」保存成功后立刻打开该账号槽位并自动拉起对应指纹浏览器登录落 Cookie
            open_key_in_slot(ctx, slot_now, &format!("a:{}:{}", pid_new, uuid_new));
            launch_login_browser_for_new_account(ctx, &pid_new, &uuid_new, slot_now);
            toast(ctx, "已新增账号，正在拉起指纹浏览器进入登录…");
          }
          refresh_now(ctx);
        });
      } else {
        let args = json!({
          "providerId": pid,
          "uuid": uuid,
          "alias": alias,
          "proxyUrl": proxy_url,
          "timezone": tz_final,
          "launchLang": lang,
          "proxyPoolId": pool_id.clone().unwrap_or_default(),
          "proxyPoolNodeId": node_id.clone().unwrap_or_default(),
        });
        let env_s = env.clone();
        let pid2 = pid.clone();
        let uuid2 = uuid.clone();
        run_cmd(ctx, "rename_account", args, move |ctx, res| {
          match res {
            Ok(_) => {
              maybe_apply_snapshot_result(ctx, &res);
              let pid3 = pid2.clone();
              let uuid3 = uuid2.clone();
              let env_use = env_s.clone();
              run_cmd(ctx, "set_account_browser_env", json!({ "provider_id": pid3, "uuid": uuid3, "env": env_use }), move |ctx, res2| {
                if res2.is_ok() {
                  maybe_apply_snapshot_result(ctx, &res2);
                }
                {
                  let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                  st.af_busy = false;
                  if res2.is_ok() {
                    st.dlg = DialogState::default();
                  }
                }
                refresh_now(ctx);
              });
            }
            Err(e) => {
              let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
              st.af_busy = false;
              st.af_error = format!("保存失败：{}", e.chars().take(140).collect::<String>());
              drop(st);
              refresh_now(ctx);
            }
          }
        });
      }
    }
    _ => {}
  }
}

fn open_provider_form(ctx: &Arc<AppCtx>, mode: &str, pid: &str) {
  let snap = ctx
    .state
    .lock()
    .unwrap_or_else(|e| e.into_inner())
    .snapshot
    .clone()
    .unwrap_or(Value::Null);
  let p = snap
    .get("providers")
    .and_then(Value::as_array)
    .and_then(|arr| arr.iter().find(|x| jstr(x, "id") == pid))
    .cloned()
    .unwrap_or(Value::Null);
  let wide_locale = jstr(&p, "providerId");
  let _ = wide_locale;
  let builtin = mode == "edit" && !(jb(&p, "isCustom") || pid.starts_with("custom"));
  let env_mode = snap
    .pointer(&format!("/settings/providerBrowserEnv/{}/mode", pid))
    .and_then(Value::as_str)
    .unwrap_or("desktop")
    .to_string();
  let lang = snap
    .pointer(&format!("/settings/providerLaunchLang/{}", pid))
    .and_then(Value::as_str)
    .unwrap_or("system")
    .to_string();
  let hosts = p
    .get("allowedHosts")
    .and_then(Value::as_array)
    .map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", "))
    .unwrap_or_default();
  {
    let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    st.pf_mode = mode.to_string();
    st.pf_id = pid.to_string();
    st.pf_builtin = builtin;
    st.pf_busy = false;
    st.pf_error.clear();
    if mode == "edit" {
      st.pf_name = jstr(&p, "name").to_string();
      st.pf_short = jstr(&p, "shortName").to_string();
      st.pf_url = jstr(&p, "entryUrl").to_string();
      st.pf_hosts = hosts;
      st.pf_lang = if lang.is_empty() { "system".into() } else { lang };
      st.pf_env = if env_mode == "mobile" { "mobile".into() } else { "desktop".into() };
    } else {
      st.pf_name.clear();
      st.pf_short.clear();
      st.pf_url = "https://".into();
      st.pf_hosts.clear();
      st.pf_lang = "system".into();
      st.pf_env = "desktop".into();
    }
    let title = if mode == "new" {
      "新增自定义平台".to_string()
    } else if builtin {
      format!("编辑内置平台 · {}", jstr(&p, "name"))
    } else {
      format!("编辑自定义平台 · {}", jstr(&p, "name"))
    };
    st.dlg = DialogState {
      kind: 11,
      title,
      ..Default::default()
    };
  }
  refresh_now(ctx);
}

fn handle_provider_form_action(ctx: &Arc<AppCtx>, action: &str) {
  match action {
    "cancel" => {
      let reopen_mg = {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let r = st.mg_edit_was_open;
        st.mg_edit_was_open = false;
        if r {
          st.dlg = DialogState { kind: 12, title: "管理账号与平台".into(), ..Default::default() };
        } else {
          st.dlg = DialogState::default();
        }
        r
      };
      let _ = reopen_mg;
      refresh_now(ctx);
    }
    "save" => {
      let (mode, pid, name, short, url, hosts_raw, lang, env, builtin, busy) = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        (
          st.pf_mode.clone(),
          st.pf_id.clone(),
          st.pf_name.trim().to_string(),
          st.pf_short.trim().to_string(),
          st.pf_url.trim().to_string(),
          st.pf_hosts.trim().to_string(),
          st.pf_lang.clone(),
          st.pf_env.clone(),
          st.pf_builtin,
          st.pf_busy,
        )
      };
      if busy {
        return;
      }
      if mode == "new" && (name.is_empty() || url.is_empty() || url == "https://") {
        ctx.state.lock().unwrap_or_else(|e| e.into_inner()).pf_error = "请填写站点名称与入口地址（HTTPS）".into();
        refresh_now(ctx);
        return;
      }
      let hosts: Vec<String> = hosts_raw
        .split(|c: char| c == ',' || c == '，' || c == ';' || c == '；' || c.is_whitespace())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.pf_busy = true;
        st.pf_error.clear();
      }
      refresh_now(ctx);
      let env_cfg = json!({ "mode": if env == "mobile" { "mobile" } else { "desktop" } }).to_string();
      let reopen = { ctx.state.lock().unwrap_or_else(|e| e.into_inner()).mg_edit_was_open };
      if builtin {
        let pid_s = pid.clone();
        run_cmd(ctx, "set_provider_launch_lang", json!({ "provider_id": pid_s, "lang": lang.clone() }), move |ctx, res| {
          if let Ok(v) = res {
            maybe_apply_snapshot_result(ctx, &Ok(v));
          }
          let pid2 = pid_s.clone();
          let cfg = env_cfg.clone();
          run_cmd(ctx, "set_provider_browser_env", json!({ "provider_id": pid2, "config_json": cfg }), move |ctx, res2| {
            if let Ok(v) = res2 {
              maybe_apply_snapshot_result(ctx, &Ok(v));
            }
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            st.pf_busy = false;
            if reopen {
              st.mg_edit_was_open = false;
              st.dlg = DialogState { kind: 12, title: "管理账号与平台".into(), ..Default::default() };
            } else {
              st.dlg = DialogState::default();
            }
            drop(st);
            refresh_now(ctx);
          });
        });
      } else if mode == "edit" {
        let args = json!({
          "providerId": pid,
          "name": name,
          "shortName": short,
          "entryUrl": url,
          "allowedHosts": hosts,
          "launchLang": lang,
        });
        run_cmd(ctx, "update_custom_provider", args, move |ctx, res| {
          let ok = res.is_ok();
          if let Ok(v) = res {
            maybe_apply_snapshot_result(ctx, &Ok(v));
          }
          let pid2 = pid.clone();
          let cfg = env_cfg.clone();
          run_cmd(ctx, "set_provider_browser_env", json!({ "provider_id": pid2, "config_json": cfg }), move |ctx, res2| {
            if let Ok(v) = res2 {
              maybe_apply_snapshot_result(ctx, &Ok(v));
            }
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            st.pf_busy = false;
            if reopen {
              st.mg_edit_was_open = false;
              st.dlg = DialogState { kind: 12, title: "管理账号与平台".into(), ..Default::default() };
            } else {
              st.dlg = DialogState::default();
            }
            drop(st);
            refresh_now(ctx);
          });
          let _ = ok;
        });
      } else {
        let before_pids: Vec<String> = {
          let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          st.snapshot
            .as_ref()
            .and_then(|s| s.get("providers"))
            .and_then(Value::as_array)
            .map(|arr| arr.iter().map(|p| jstr(p, "id").to_string()).collect())
            .unwrap_or_default()
        };
        let name_find = name.clone();
        let short_find = short.clone();
        let env_find = env.clone();
        let env_cfg_add = env_cfg.clone();
        let args = json!({
          "name": name,
          "shortName": short,
          "entryUrl": url,
          "allowedHosts": hosts,
          "launchLang": lang,
        });
        run_cmd(ctx, "add_custom_provider", args, move |ctx, res| {
          let ok = res.is_ok();
          if let Ok(ref v) = res {
            maybe_apply_snapshot_result(ctx, &Ok(v.clone()));
          }
          if !ok {
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            st.pf_busy = false;
            if let Err(e) = res {
              st.pf_error = format!("添加失败：{}", e.chars().take(140).collect::<String>());
            }
            drop(st);
            refresh_now(ctx);
            return;
          }
          let new_pid = {
            let st2 = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            st2.snapshot
              .as_ref()
              .and_then(|s| s.get("providers"))
              .and_then(Value::as_array)
              .and_then(|arr| {
                arr.iter()
                  .find(|p| {
                    let id = jstr(p, "id");
                    !id.is_empty()
                      && !before_pids.contains(&id.to_string())
                      && (jstr(p, "name") == name_find || jstr(p, "shortName") == short_find)
                  })
                  .map(|p| jstr(p, "id").to_string())
              })
              .unwrap_or_default()
          };
          if !new_pid.is_empty() && env_find != "desktop" {
            // V1.1.10：新增自定义平台后把「手机」浏览器环境一并落到平台级设置
            let cfg = env_cfg_add;
            run_cmd(ctx, "set_provider_browser_env", json!({ "provider_id": new_pid, "config_json": cfg }), move |ctx, res2| {
              if let Ok(v) = res2 {
                maybe_apply_snapshot_result(ctx, &Ok(v));
              }
              {
                let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                st.pf_busy = false;
                if reopen {
                  st.mg_edit_was_open = false;
                  st.dlg = DialogState { kind: 12, title: "管理账号与平台".into(), ..Default::default() };
                } else {
                  st.dlg = DialogState::default();
                }
              }
              toast(ctx, "已添加自定义平台");
              refresh_now(ctx);
            });
          } else {
            {
              let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
              st.pf_busy = false;
              if reopen {
                st.mg_edit_was_open = false;
                st.dlg = DialogState { kind: 12, title: "管理账号与平台".into(), ..Default::default() };
              } else {
                st.dlg = DialogState::default();
              }
            }
            toast(ctx, "已添加自定义平台");
            refresh_now(ctx);
          }
        });
      }
    }
    _ => {}
  }
}

fn handle_manage_action(ctx: &Arc<AppCtx>, action: &str, id: &str) {
  match action {
    // V1.1.8：平台行 ▸ / ▾ 折叠切换（收长列表用）
    "toggle-collapse" => {
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        if !st.mg_collapsed.remove(id) {
          st.mg_collapsed.insert(id.to_string());
        }
      }
      refresh_now(ctx);
    }
    "close" => {
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.mg_open = false;
      st.mg_status.clear();
      st.dlg = DialogState::default();
      drop(st);
      refresh_now(ctx);
    }
    "select-all" => {
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      let mut keys: Vec<String> = Vec::new();
      if let Some(snap) = st.snapshot.as_ref() {
        if let Some(arr) = snap.get("accounts").and_then(Value::as_array) {
          for a in arr {
            let pid = jstr(a, "providerId").to_string();
            if st.hidden_providers.contains(&pid) {
              continue;
            }
            keys.push(format!("{}:{}", pid, jstr(a, "uuid")));
          }
        }
      }
      st.mg_checked = keys.into_iter().collect();
      drop(st);
      refresh_now(ctx);
    }
    "select-none" => {
      ctx.state.lock().unwrap_or_else(|e| e.into_inner()).mg_checked.clear();
      refresh_now(ctx);
    }
    "delete-selected" => {
      let keys: Vec<String> = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.mg_checked.iter().cloned().collect()
      };
      if keys.is_empty() {
        return;
      }
      open_confirm(
        ctx,
        "批量删除账号",
        &format!("确定移除选中的 {} 个账号吗？只会从 Alan 移除，不会删除远端平台账号，且无法撤销。", keys.len()),
        &format!("移除 {} 个账号", keys.len()),
        true,
        DlgAction::RemoveAccountKeys(keys),
      );
    }
    "new-custom" => {
      ctx.state.lock().unwrap_or_else(|e| e.into_inner()).mg_edit_was_open = true;
      open_provider_form(ctx, "new", "");
    }
    "edit" => {
      // V1.1.14：管理面板里的邮箱分组 → 直接打开新增邮箱表单（Outlook / Gmail）
      if let Some(mpid) = id.strip_prefix("mail:") {
        open_account_form(ctx, "add", if mpid == "gmail" { "gmail" } else { "outlook" }, "");
        return;
      }
      ctx.state.lock().unwrap_or_else(|e| e.into_inner()).mg_edit_was_open = true;
      open_provider_form(ctx, "edit", id);
    }
    "delete-platform" => {
      let name = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.snapshot
          .as_ref()
          .and_then(|s| s.get("providers").and_then(Value::as_array))
          .and_then(|arr| arr.iter().find(|p| jstr(p, "id") == id))
          .map(|p| jstr(p, "name").to_string())
          .unwrap_or_else(|| id.to_string())
      };
      open_confirm(
        ctx,
        "删除自定义平台",
        &format!("确定删除自定义平台「{name}」吗？会同时移除该平台下的账号条目（仅从 Alan 本机移除，不会删除远端网站账号），且无法撤销。"),
        "删除平台",
        true,
        DlgAction::ClearCustomProvider(id.to_string()),
      );
    }
    "toggle-hide" => {
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      let pid = id.to_string();
      if !st.hidden_providers.remove(&pid) {
        st.hidden_providers.insert(pid);
      }
      st.prefs.hidden_providers = st.hidden_providers.iter().cloned().collect();
      st.prefs_dirty = true;
      drop(st);
      refresh_now(ctx);
    }
    "restore-hidden" => {
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.hidden_providers.clear();
      st.prefs.hidden_providers.clear();
      st.prefs_dirty = true;
      drop(st);
      refresh_now(ctx);
    }
    "toggle-platform" => {
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      let keys: Vec<String> = st
        .snapshot
        .as_ref()
        .and_then(|s| s.get("accounts").and_then(Value::as_array))
        .map(|arr| {
          arr
            .iter()
            .filter(|a| jstr(a, "providerId") == id)
            .map(|a| format!("{}:{}", id, jstr(a, "uuid")))
            .collect()
        })
        .unwrap_or_default();
      let all_on = !keys.is_empty() && keys.iter().all(|k| st.mg_checked.contains(k));
      for k in keys {
        if all_on {
          st.mg_checked.remove(&k);
        } else {
          st.mg_checked.insert(k);
        }
      }
      drop(st);
      refresh_now(ctx);
    }
    "toggle-account" => {
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      let k = id.to_string();
      if !st.mg_checked.remove(&k) {
        st.mg_checked.insert(k);
      }
      drop(st);
      refresh_now(ctx);
    }
    "remove-account" => {
      // V1.1.14：管理面板里的邮箱账号 → 沿用邮箱删除确认（删除本机令牌与缓存，不动远端邮箱）
      if let Some(rest) = id.strip_prefix("mailacc:") {
        let mail_id = rest.split_once(':').map(|(_, b)| b.to_string()).unwrap_or_default();
        let email = {
          let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          st.mail_accounts.iter().find(|a| a.id == mail_id).map(|a| a.email.clone()).unwrap_or_default()
        };
        if !email.is_empty() {
          open_confirm(
            ctx,
            "删除邮箱",
            &format!("确定删除邮箱「{email}」吗？将同时删除该邮箱在本机保存的加密令牌与本地邮件缓存（不影响远端邮箱）。"),
            "删除",
            true,
            DlgAction::MailDelete(mail_id),
          );
        }
        return;
      }
      let (pid, uuid) = match id.split_once(':') {
        Some((a, b)) => (a.to_string(), b.to_string()),
        None => return,
      };
      let alias = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.snapshot
          .as_ref()
          .and_then(|s| snap_account(s, &pid, &uuid))
          .map(alias_of)
          .unwrap_or_else(|| uuid.clone())
      };
      open_confirm(
        ctx,
        "移除账号",
        &format!("确定移除「{alias}」吗？只会从 Alan 移除该账号，不会删除远端平台账号，且无法撤销。"),
        "移除",
        true,
        DlgAction::RemoveAccount(pid, uuid),
      );
    }
    _ => {}
  }
}

/// V1.1.5：导出当前槽位会话为 Markdown（调用核心 export_chat_markdown 弹出保存对话框）
fn export_slot_markdown(ctx: &Arc<AppCtx>, slot: usize) {
  let (title, md) = {
    let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    let Some(snap) = st.snapshot.as_ref() else { return };
    let Some(key) = st.slots.get(slot).cloned().flatten() else {
      toast(ctx, "该格暂无会话");
      return;
    };
    let (kind, a, b) = split_slot_key(&key);
    let (msgs, name) = if kind == 'g' {
      let g = snap_group(snap, &a).cloned().unwrap_or(Value::Null);
      (
        g.get("messages").and_then(Value::as_array).cloned().unwrap_or_default(),
        jstr(&g, "name").to_string(),
      )
    } else {
      let d = snap_direct_chat(snap, &a, &b).cloned().unwrap_or(Value::Null);
      (
        d.get("messages").and_then(Value::as_array).cloned().unwrap_or_default(),
        snap_account(snap, &a, &b).map(alias_of).unwrap_or_else(|| "对话".to_string()),
      )
    };
    if msgs.is_empty() {
      drop(st);
      toast(ctx, "当前会话暂无消息可导出");
      return;
    }
    let title = if name.trim().is_empty() { "chat".to_string() } else { name };
    let mut md = format!("# {}\n\n", title);
    for m in msgs {
      let role = jstr(&m, "role");
      let content = jstr(&m, "content").trim();
      if content.is_empty() {
        continue;
      }
      let who = if role == "user" {
        "我".to_string()
      } else {
        let s = jstr(&m, "senderName").trim().to_string();
        if s.is_empty() { "AI".to_string() } else { s }
      };
      md.push_str(&format!("**{}**:\n\n{}\n\n", who, content));
    }
    (title, md)
  };
  let safe: String = title
    .chars()
    .map(|c| if "\\/:*?\"<>|".contains(c) { '_' } else { c })
    .collect();
  let fname = format!("{}-{}.md", safe.trim(), now_ms());
  run_cmd(ctx, "export_chat_markdown", json!({ "filename": fname, "content": md }), move |ctx, res| match res {
    Ok(_) => toast(ctx, "已导出为 Markdown"),
    Err(e) => toast(ctx, &format!("导出失败：{}", e.chars().take(120).collect::<String>())),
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
    "当前状态：Cloudflare 实时同步 {}（{}）· 云端账号 {}{}",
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
  let slot = slot.min(3);
  let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
  st.slots[slot] = key.clone();
  st.active_slot = slot;
  st.multi_mode[slot] = false;
  st.multi_checked[slot].clear();
  st.slot_hint[slot] = None;
  st.quotes[slot] = None;
  st.prefs_dirty = true;
  if key.is_some() {
    st.stage_cleared = false;
  }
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
  let slot = slot.min(3);
  let (kind, pid, uuid) = split_slot_key(key);
  // 若该账号已在别格：仅在目标格已有内容时互换；目标格为空时只填目标格，绝不动其他已在聊天的槽位（V1.1.5）
  {
    let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = st.slots.iter().position(|k| k.as_deref() == Some(key)) {
      if existing != slot && st.slots[slot].is_some() {
        let target = st.slots[slot].clone();
        st.slots[existing] = target;
      }
    }
  }
  // V1.1.16（第 6 项）：切走会话立刻释放上一会话的气泡缩略图缓存（最多 24 张 × 480px ≈ 数 MB，不再是 200MB）
  release_media_image_cache();
  // V1.1.19（第 14 项）：切会话回到默认只渲染最新 20 条。
  ctx.state.lock().unwrap_or_else(|e| e.into_inner()).older_limit.remove(key);
  set_slot_key(ctx, slot, Some(key.to_string()));
  refresh_now(ctx);
  // V1.1.22（第 4 项）：切完会话渲染完新页面后再回收 1 次空闲工作集（仅此处切会话 1 次；
  // 滚动 / 打字 / 流式回复 / 悬停里绝不调用，确保流畅度）。之前 release_media_image_cache 里的 trim 在
  // refresh_now 之前，新会话刚解析的临时页要等 Windows 2–3 秒才回收。
  trim_working_set();
  mem_ledger(ctx, "switch-chat");
  match kind {
    'g' => {
      run_cmd_snapshot(ctx, "select_group_chat", json!({ "groupId": pid }));
      // V1.1.12（第 9 项）：切回群聊时静默做一次增量补拉（同一调度器去重 + 因果排序）
      run_cmd(
        ctx,
        "refresh_group_chat_incremental",
        json!({ "group_id": pid }),
        |ctx, _res| {
          run_cmd_snapshot(ctx, "get_manager_state", json!({}));
        },
      );
    }
    'a' => {
      let snap_opt = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).snapshot.clone();
      let Some(snap) = snap_opt else { return };
      let platform = jstr(&snap, "platform").to_string();
      let Some(acc) = snap_account(&snap, &pid, &uuid) else { return };
      let native = uses_native_direct_stage(acc, &platform);
      if native {
        // 协议舞台：通知 core 激活（写入 active_slot，刷新状态）
        {
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          st.switching = Some((key.to_string(), std::time::Instant::now()));
        }
        refresh_now(ctx);
        run_cmd_snapshot(ctx, "switch_account", json!({ "providerId": pid, "uuid": uuid }));
        // V1.1.12（第 9 项）：切回协议会话时静默做一次增量补拉（走统一调度器去重 + 因果排序，不含 Pickle）
        if pid != "pickle" {
          run_cmd(
            ctx,
            "refresh_direct_chat_incremental",
            json!({ "provider_id": pid, "uuid": uuid }),
            |ctx, _res| {
              run_cmd_snapshot(ctx, "get_manager_state", json!({}));
            },
          );
        }
      } else {
        // 路线 B（对齐 v39.7.5 Stage.tsx：点侧栏账号只切舞台 / 状态卡，不自动拉起浏览器；
        // 只有显式点「打开 / 置顶窗口」、侧栏地球按钮、右键菜单或切到网页模式才拉起）
        let _ = &pid;
        refresh_fp_state(ctx, &uuid);
      }
    }
    'm' => {
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.mail_active = pid.clone();
        st.mail_summaries = mailbox::load_cache(&pid);
        st.mail_selected = 0;
        st.mail_status.clear();
      }
      mail_set_accounts_refresh(ctx);
      refresh_now(ctx);
      // V1.1.11：协议模式下打开邮箱槽位立即刷新一次收件箱（网页 Cookie / 令牌 / 密码自动选路）
      let is_proto = ctx
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .mail_modes
        .get(&pid)
        .map(|m| m == "协议")
        .unwrap_or(true);
      if is_proto {
        // V1.1.22（第 2 项）：切到邮箱槽位属于自动预热（已有本地摘要时瞬断不盖红条）
        handle_mail_refresh_auto(ctx, false);
      }
    }
    _ => {}
  }
  let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
  if st.prefs_dirty {
    st.persist(&ctx.app_data_dir);
  }
}

fn refresh_fp_state(ctx: &Arc<AppCtx>, uuid: &str) {
  let uuid_s = uuid.to_string();
  run_cmd(ctx, "get_fp_account_state", json!({ "uuid": uuid_s }), move |ctx, res| {
    if let Ok(v) = res {
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.fp_states.insert(uuid_s.clone(), v);
    }
    refresh_now(ctx);
  });
}

fn start_fp_launch(ctx: &Arc<AppCtx>, slot: usize, pid: &str, uuid: &str) {
  {
    let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
    json!({ "provider_id": pid_s, "uuid": uuid_s, "single_screen": true }),
    move |ctx, res| {
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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

/// V1.1.6：读剪贴板纯文本（右击选区缓存命中时核对剪贴板仍是那段选中子串）
fn clipboard_text() -> String {
  #[cfg(windows)]
  {
    crate::win32_frame::clipboard_text_get()
  }
  #[cfg(not(windows))]
  {
    String::new()
  }
}

/// V1.1.6：点击/菜单/弹窗/拖拽轻量追加日志 → %LOCALAPPDATA%\AlanNative\click.log（时间 + 动作 + 值），
/// 以后真遇到「点了没反应」1 秒定位是哪一步没进来。
pub fn click_log(action: &str, value: &str) {
  use std::io::Write as _;
  let base = std::env::var_os("LOCALAPPDATA")
    .map(PathBuf::from)
    .unwrap_or_else(std::env::temp_dir);
  let dir = base.join("AlanNative");
  let _ = std::fs::create_dir_all(&dir);
  if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("click.log")) {
    let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
    let _ = writeln!(f, "[{now}] {action} {value}");
  }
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
// ---------------------------------------------------------------------------
// IX-21 @ 提及（候选来源：普通群聊 group.members；Cue 频道群聊沿用其成员列表）
// ---------------------------------------------------------------------------
fn mention_candidates_of(snap: &Value, key: &str) -> Vec<(String, String, String)> {
  let (kind, a, _b) = split_slot_key(key);
  let mut out: Vec<(String, String, String)> = Vec::new();
  if kind == 'g' {
    if let Some(grp) = snap_group(snap, &a) {
      if let Some(members) = grp.get("members").and_then(Value::as_array) {
        for m in members {
          let pid = jstr(m, "providerId").to_string();
          let uuid = jstr(m, "uuid").to_string();
          let label = snap_account(snap, &pid, &uuid)
            .map(alias_of)
            .filter(|x| !x.is_empty())
            .unwrap_or_else(|| uuid.chars().take(6).collect());
          let short = provider_short(snap, &pid);
          out.push((format!("{pid}:{uuid}"), label, if short.is_empty() { pid } else { short }));
        }
      }
    }
  }
  out
}

fn mention_match_tail(text: &str) -> Option<(usize, String)> {
  // (?:^|\s)@([^\s@]{0,24})$ —— 只匹配光标在末尾的常见输入场景
  let mut i = text.len();
  loop {
    if i == 0 {
      return None;
    }
    let ch = text[..i].chars().next_back().unwrap();
    if ch == '@' {
      let prev_ok = i == 1 || text[..i - 1].chars().next_back().map(|c| c.is_whitespace()).unwrap_or(true);
      let q = &text[i..];
      if prev_ok && q.chars().count() <= 24 {
        return Some((i - 1, q.to_string()));
      }
      return None;
    }
    if ch.is_whitespace() {
      return None;
    }
    i -= ch.len_utf8();
  }
}

fn mention_update(ctx: &Arc<AppCtx>, text: &str) {
  let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
  let slot = st.active_slot;
  let Some(key) = st.slots[slot].clone() else { st.mention_open = false; return };
  let Some(snap) = st.snapshot.clone() else { st.mention_open = false; return };
  let cands = mention_candidates_of(&snap, &key);
  if cands.is_empty() {
    st.mention_open = false;
    return;
  }
  let Some((pos, q)) = mention_match_tail(text) else {
    st.mention_open = false;
    return;
  };
  let ql = q.to_lowercase();
  let mut items: Vec<(String, String, String)> = cands
    .into_iter()
    .filter(|(_, label, sub)| label.to_lowercase().contains(&ql) || sub.to_lowercase().contains(&ql))
    .collect();
  items.truncate(8);
  if items.is_empty() {
    st.mention_open = false;
    st.mention_items.clear();
    return;
  }
  st.mention_items = items;
  st.mention_start = pos;
  if st.mention_index >= st.mention_items.len() {
    st.mention_index = 0;
  }
  st.mention_open = true;
}

fn mention_accept_label(ctx: &Arc<AppCtx>, label: &str) {
  let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
  let slot = st.active_slot;
  let Some(key) = st.slots[slot].clone() else { return };
  let cur = st.drafts.get(&key).cloned().unwrap_or_default();
  // V1.1.4：mention_start 可能来自上一次文本（快速输入后已变），必须夹到合法 UTF-8 字符边界，绝不按字节下标切片 panic
  let mut start = st.mention_start.min(cur.len());
  while start > 0 && !cur.is_char_boundary(start) {
    start -= 1;
  }
  let before = &cur[..start];
  let after = &cur[start..];
  // after 形如 @query
  let after_rest = match after.find(char::is_whitespace) {
    Some(ws) => &after[ws..],
    None => "",
  };
  let next = format!("{before}@{label} {after_rest}");
  let next2 = next.clone();
  st.drafts.insert(key.clone(), next);
  st.mention_open = false;
  st.mention_items.clear();
  let slot_idx = st.slots.iter().position(|k| k.as_deref() == Some(key.as_str())).unwrap_or(0).min(3) as i32;
  drop(st);
  // V1.1.4：@ 补全结果单向同步到输入框（不重建 slots 模型，避免打断 IME / 光标）
  UI.with(|c| {
    if let Ok(h) = c.try_borrow() {
      if let Some(h) = h.as_ref() {
        if let Some(ui) = h.ui.upgrade() {
          let app = ui.global::<App>();
          app.set_draft_set_slot(slot_idx);
          app.set_draft_set_text(SharedString::from(next2));
          app.set_draft_set_tick(app.get_draft_set_tick().wrapping_add(1));
        }
      }
    }
  });
  refresh_now(ctx);
}

// ---------------------------------------------------------------------------
// TL-04 智能切号评分（lib/quota.ts:537-561 scoreAccountAvailability）
// ---------------------------------------------------------------------------
fn score_account_availability(snap: &Value, acc: &Value) -> Option<(i32, f64)> {
  let auth = jstr(acc, "authState");
  if auth == "logged_out" {
    return None;
  }
  let presence = resolve_presence(snap, acc);
  if presence == 4 {
    return None; // 页面错误 / 离线 → tier0 不可用
  }
  if presence == 3 {
    return None; // critical → tier1 不可用（已限额）
  }
  if let Some(d) = acc.get("quotaDetail").filter(|v| !v.is_null()) {
    let plan_used = d.get("planUsedPercent").and_then(Value::as_f64);
    let plan_rem = plan_used.map(|u| (100.0 - u).clamp(0.0, 100.0));
    if jstr(d, "planValue").contains("用尽") || jstr(d, "planValue").contains("DEPLETED") {
      return None;
    }
    if let Some(pr) = plan_rem {
      let extra_label = jstr(d, "extraLabel");
      let extra_used = d.get("extraUsedPercent").and_then(Value::as_f64);
      let has_extra = !extra_label.is_empty() || d.get("extraUsedPercent").map(|v| !v.is_null()).unwrap_or(false);
      if has_extra {
        if let Some(eu) = extra_used {
          let er = (100.0 - eu).clamp(0.0, 100.0);
          let is_cap = extra_label.contains('月') || extra_label.contains('周') || extra_label.to_lowercase().contains("monthly") || extra_label.to_lowercase().contains("weekly");
          let rem = if is_cap { pr.min(er) } else { er };
          if rem <= 0.0 {
            return None;
          }
          return Some(if rem <= 15.0 { (3, rem) } else { (5, rem) });
        }
      }
      return Some(if pr <= 15.0 { (3, pr) } else { (5, pr) });
    }
  }
  if let Some(p) = acc.get("quotaPercent").and_then(Value::as_f64) {
    let rem = (100.0 - p).clamp(0.0, 100.0);
    return Some(if rem <= 15.0 { (3, rem) } else { (5, rem) });
  }
  if auth == "authenticated" {
    return Some((4, 50.0));
  }
  Some((2, 50.0))
}

/// 在同一个平台里挑出评分最高、且有余额的另一个账号（排除自身）
fn find_best_available_account(snap: &Value, pid: &str, exclude_uuid: &str) -> Option<String> {
  let accounts = snap.get("accounts").and_then(Value::as_array)?;
  let mut best: Option<(i32, f64, String)> = None;
  for acc in accounts {
    if jstr(acc, "providerId") != pid {
      continue;
    }
    let uuid = jstr(acc, "uuid");
    if uuid == exclude_uuid {
      continue;
    }
    let Some((tier, score)) = score_account_availability(snap, acc) else { continue };
    let better = match &best {
      None => true,
      Some((bt, bs, _)) => tier > *bt || (tier == *bt && score > *bs),
    };
    if better {
      best = Some((tier, score, uuid.to_string()));
    }
  }
  best.map(|(_, _, uuid)| account_key(pid, &uuid))
}


// ---------------------------------------------------------------------------
// V1.1 收尾：小豆三 Tab / 代理池编辑器 / Cue 标签 / 等待授权阶段 / 图片 lightbox
// ---------------------------------------------------------------------------
fn decode_data_url(url: &str) -> Vec<u8> {
  use base64::Engine as _;
  if let Some((_, b64)) = url.split_once("base64,") {
    let payload: String = b64.chars().filter(|c| !c.is_whitespace()).collect();
    return base64::engine::general_purpose::STANDARD
      .decode(payload.as_bytes())
      .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(payload.as_bytes()))
      .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(payload.as_bytes()))
      .unwrap_or_default();
  }
  Vec::new()
}

/// V1.1.15：data:（非 base64 的百分号编码文本）尽力解码成字节。
fn percent_decode_bytes(s: &str) -> Vec<u8> {
  let b = s.as_bytes();
  let mut out = Vec::with_capacity(b.len());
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
  out
}

fn xd_poll_loop(ctx: &Arc<AppCtx>, uuid: String, token: String, mygen: u64) {
  let ctx2 = Arc::clone(ctx);
  ctx.rt.spawn(async move {
    loop {
      tokio::time::sleep(Duration::from_millis(2000)).await;
      let (gen_now, open) = {
        let st = ctx2.state.lock().unwrap_or_else(|e| e.into_inner());
        (st.xd_poll_gen, st.dlg.kind == 8)
      };
      if gen_now != mygen || !open {
        break;
      }
      let res = alan_core::dispatch("poll_xiaodou_qr_login", json!({ "uuid": uuid, "token": token })).await;
      match res {
        Ok(v) => {
          let status = jstr(&v, "status").to_string();
          let message = jstr(&v, "message").to_string();
          let snap = v.get("snapshot").cloned();
          let ctx3 = Arc::clone(&ctx2);
          let _ = slint::invoke_from_event_loop(move || {
            let gen_chk = { ctx3.state.lock().unwrap_or_else(|e| e.into_inner()).xd_poll_gen };
            if gen_chk != mygen {
              return;
            }
            match status.as_str() {
              "confirmed" => {
                if let Some(snap) = snap {
                  apply_snapshot(&ctx3, snap);
                }
                {
                  let mut st = ctx3.state.lock().unwrap_or_else(|e| e.into_inner());
                  st.dlg = DialogState::default();
                  st.dlg_action = DlgAction::None;
                  st.xd_poll_gen += 1;
                  st.xd_status.clear();
                }
                toast_on_ui(&ctx3, "小豆登录成功");
              }
              "scanned" => {
                ctx3.state.lock().unwrap_or_else(|e| e.into_inner()).xd_status = "已扫码，请在手机上确认".into();
              }
              "expired" => {
                let mut st = ctx3.state.lock().unwrap_or_else(|e| e.into_inner());
                st.xd_status = "二维码已过期，请刷新".into();
                st.xd_poll_gen += 1;
              }
              "refused" => {
                let mut st = ctx3.state.lock().unwrap_or_else(|e| e.into_inner());
                st.xd_status = "已取消登录".into();
                st.xd_poll_gen += 1;
              }
              "error" => {
                let mut st = ctx3.state.lock().unwrap_or_else(|e| e.into_inner());
                st.xd_status = if message.is_empty() { "登录失败".into() } else { message };
                st.xd_poll_gen += 1;
              }
              _ => {
                ctx3.state.lock().unwrap_or_else(|e| e.into_inner()).xd_status = "请使用小豆 App 扫码登录".into();
              }
            }
            refresh_now(&ctx3);
          });
        }
        Err(e) => {
          let msg: String = e.chars().take(120).collect();
          let ctx3 = Arc::clone(&ctx2);
          let _ = slint::invoke_from_event_loop(move || {
            {
              let mut st = ctx3.state.lock().unwrap_or_else(|e| e.into_inner());
              if st.xd_poll_gen == mygen {
                st.xd_status = format!("登录失败：{msg}");
                st.xd_poll_gen += 1;
              }
            }
            refresh_now(&ctx3);
          });
          break;
        }
      }
    }
  });
}

fn xd_refresh_qr(ctx: &Arc<AppCtx>) {
  let (uuid, mygen) = {
    let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    st.xd_poll_gen += 1;
    let mygen = st.xd_poll_gen;
    st.xd_status = "正在获取二维码…".into();
    st.xd_busy = true;
    st.xd_qr_bytes.clear();
    (st.xd_uuid.clone(), mygen)
  };
  refresh_now(ctx);
  if uuid.is_empty() {
    return;
  }
  let ctx2 = Arc::clone(ctx);
  run_cmd(&ctx2, "start_xiaodou_qr_login", json!({ "uuid": uuid }), move |ctx, res| {
    match res {
      Ok(v) => {
        let token = jstr(&v, "token").to_string();
        let data_url = jstr(&v, "qrDataUrl").to_string();
        let bytes = decode_data_url(&data_url);
        let qr_path = ctx.app_data_dir.join("xd-login-qr.png");
        let wrote = !bytes.is_empty() && std::fs::write(&qr_path, &bytes).is_ok();
        {
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          if st.xd_poll_gen != mygen {
            return;
          }
          st.xd_token = token.clone();
          st.xd_qr_bytes = bytes;
          st.xd_qr_path = if wrote { Some(qr_path.clone()) } else { None };
          st.xd_status = "请使用小豆 App 扫码登录".into();
          st.xd_busy = false;
        }
        refresh_now(ctx);
        xd_poll_loop(ctx, uuid.clone(), token, mygen);
      }
      Err(e) => {
        let msg: String = e.chars().take(140).collect();
        {
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          if st.xd_poll_gen == mygen {
            st.xd_status = format!("获取二维码失败：{msg}");
            st.xd_busy = false;
          }
        }
        refresh_now(ctx);
      }
    }
  });
}

fn open_xiaodou_dialog(ctx: &Arc<AppCtx>, uuid: &str) {
  {
    let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    st.dlg = DialogState { kind: 8, title: "小豆登录".into(), ..Default::default() };
    st.dlg_action = DlgAction::XiaodouAuth("xiaodou".into(), uuid.to_string());
    st.xd_uuid = uuid.to_string();
    st.xd_tab = "qr".into();
    st.xd_status = "正在获取二维码…".into();
    st.xd_mobile.clear();
    st.xd_code.clear();
    st.xd_token.clear();
    st.xd_qr_bytes.clear();
    st.xd_busy = false;
    st.xd_poll_gen += 1;
  }
  refresh_now(ctx);
  xd_refresh_qr(ctx);
}

fn open_pool_editor(ctx: &Arc<AppCtx>, pool_id: &str) {
  let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
  let snap = st.snapshot.clone().unwrap_or(Value::Null);
  let pool = snap
    .get("proxyPools")
    .and_then(Value::as_array)
    .and_then(|a| a.iter().find(|p| jstr(p, "id") == pool_id))
    .cloned()
    .unwrap_or(Value::Null);
  st.pool_edit_id = pool_id.to_string();
  st.pool_test_text.clear();
  let name0 = jstr(&pool, "name").to_string();
  {
    let f = &mut st.pool_edit_fields;
    f.clear();
    f.insert("name".into(), name0.clone());
    f.insert("timezone".into(), pool.get("timezone").and_then(Value::as_str).unwrap_or("").to_string());
    f.insert("subUrl".into(), pool.get("subscriptionUrl").and_then(Value::as_str).unwrap_or("").to_string());
    f.insert("nodeFilter".into(), pool.get("nodeFilter").and_then(Value::as_str).unwrap_or("").to_string());
    let proxies: Vec<String> = pool
      .get("proxies")
      .and_then(Value::as_array)
      .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
      .unwrap_or_default();
    f.insert("manual".into(), proxies.join("\n"));
    let mut bound: Vec<String> = Vec::new();
    if let Some(accs) = snap.get("accounts").and_then(Value::as_array) {
      for a in accs {
        if jstr(a, "proxyPoolId") == pool_id {
          bound.push(format!("{}:{}", jstr(a, "providerId"), jstr(a, "uuid")));
        }
      }
    }
    f.insert("bind".into(), bound.join(", "));
  }
  {
    let tg = &mut st.pool_edit_toggles;
    tg.clear();
    tg.insert("bypassTun".into(), pool.get("bypassTun").and_then(Value::as_bool).unwrap_or(true));
    tg.insert("dynamicRotating".into(), pool.get("dynamicRotating").and_then(Value::as_bool).unwrap_or(false));
    tg.insert("enableIpv6".into(), pool.get("enableIpv6").and_then(Value::as_bool).unwrap_or(false));
  }
  let nodes: Vec<Value> = pool.get("subscriptionNodes").and_then(Value::as_array).cloned().unwrap_or_default();
  let items: Vec<DlgItem> = nodes
    .iter()
    .take(64)
    .enumerate()
    .map(|(i, n)| {
      let enabled = n.get("enabled").and_then(Value::as_bool).unwrap_or(true);
      DlgItem {
        id: SharedString::from(i.to_string()),
        label: SharedString::from(jstr(n, "name").to_string()),
        sub: SharedString::from(jstr(n, "type").to_string()),
        glyph: SharedString::default(),
        color: slint::Color::from_rgb_u8(142, 142, 147),
        removable: false,
        checked: enabled,
        danger: false,
        collapsed: false,
      }
    })
    .collect();
  let node_count = nodes.len();
  st.pool_edit_nodes = nodes;
  st.pool_edit_query.clear();
  st.pool_edit_testing = false;
  // V1.1.18（D15）：不再弹独立「套娃」对话框 —— 在 设置 → 代理池 右半边原位切换编辑页。
  // st.dlg 仅作为节点列表 / 提示文字的数据容器（kind 0 = 不渲染弹窗层）。
  st.dlg = DialogState {
    kind: 0,
    title: if pool_id.is_empty() { "新建代理池".to_string() } else { format!("编辑代理池 · {name0}") },
    hint: format!("共 {node_count} 个节点 · 单池运行时最多同时启用前 64 个节点"),
    items,
    ..Default::default()
  };
  st.dlg_action = DlgAction::PoolEditor(pool_id.to_string());
  st.setup_section = "proxy".to_string();
  if st.rail != 3 {
    st.prev_rail = st.rail;
  }
  st.rail = 3;
  drop(st);
  refresh_now(ctx);
}

fn pool_editor_save(ctx: &Arc<AppCtx>) {
  let (id, name, manual, tz, sub, filter, bind, mut nodes, bypass, rotate, ipv6) = {
    let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    let g = |k: &str| st.pool_edit_fields.get(k).cloned().unwrap_or_default();
    let tg = |k: &str, d: bool| st.pool_edit_toggles.get(k).copied().unwrap_or(d);
    let mut nodes = st.pool_edit_nodes.clone();
    for (i, n) in nodes.iter_mut().enumerate() {
      let enabled = st.dlg.items.get(i).map(|x| x.checked).unwrap_or(true);
      n["enabled"] = Value::Bool(enabled);
    }
    (
      st.pool_edit_id.clone(),
      g("name"),
      g("manual"),
      g("timezone"),
      g("subUrl"),
      g("nodeFilter"),
      g("bind"),
      nodes,
      tg("bypassTun", true),
      tg("dynamicRotating", false),
      tg("enableIpv6", false),
    )
  };
  if name.trim().is_empty() {
    toast(ctx, "请填写代理池名称");
    return;
  }
  let proxies: Vec<String> = manual.lines().map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect();
  // 绑定账号：逗号/分号/换行分隔，支持 "pid:uuid" 或备注名
  let snap = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).snapshot.clone().unwrap_or(Value::Null);
  let mut keys: Vec<Value> = Vec::new();
  for tok in bind.split(|c| c == ',' || c == '，' || c == ';' || c == '；' || c == '\n' || c == ' ') {
    let t = tok.trim();
    if t.is_empty() {
      continue;
    }
    if let Some(accs) = snap.get("accounts").and_then(Value::as_array) {
      for a in accs {
        let pid = jstr(a, "providerId");
        let uuid = jstr(a, "uuid");
        if t == format!("{pid}:{uuid}") || t == uuid || t == alias_of(a) {
          if !keys.iter().any(|k| jstr(k, "uuid") == uuid && jstr(k, "providerId") == pid) {
            keys.push(json!({ "providerId": pid, "uuid": uuid }));
          }
        }
      }
    }
  }
  let sub_nodes_arg = if nodes.is_empty() { Value::Null } else { Value::Array(std::mem::take(&mut nodes)) };
  run_cmd_snapshot(
    ctx,
    "save_proxy_pool",
    json!({
      "id": id,
      "name": name.trim(),
      "rawProxies": proxies,
      "timezone": if tz.trim().is_empty() { Value::Null } else { Value::String(tz.trim().to_string()) },
      "accountKeys": keys,
      "subscriptionUrl": if sub.trim().is_empty() { Value::Null } else { Value::String(sub.trim().to_string()) },
      "nodeFilter": if filter.trim().is_empty() { Value::Null } else { Value::String(filter.trim().to_string()) },
      "subscriptionNodes": sub_nodes_arg,
      "bypassTun": bypass,
      "dynamicRotating": rotate,
      "enableIpv6": ipv6
    }),
  );
  close_dlg(ctx);
  toast(ctx, "代理池已保存");
}

/// V1.1.10：把 test_proxy_pool 返回的结果格式化成界面文本（延迟 + 出口地区 JP/US/SG + 时区），并给出节点 id → 展示串。
fn format_pool_test_results(arr: &[Value]) -> (Vec<String>, String, HashMap<String, String>) {
  let mut lines: Vec<String> = Vec::new();
  let mut sub_map: HashMap<String, String> = HashMap::new();
  let mut ok_n = 0usize;
  let mut total_n = 0usize;
  let mut regions: Vec<String> = Vec::new();
  for r in arr {
    total_n += 1;
    let ok = r.get("ok").and_then(Value::as_bool).unwrap_or(false);
    let ms = r.get("latencyMs").and_then(Value::as_u64).unwrap_or(0);
    let ip = r.get("exitIp").and_then(Value::as_str).unwrap_or("").trim().to_string();
    let loc = r.get("exitLocation").and_then(Value::as_str).unwrap_or("").trim().to_string();
    let tz = r.get("timezone").and_then(Value::as_str).unwrap_or("").trim().to_string();
    let msg = r.get("message").and_then(Value::as_str).unwrap_or("").trim().to_string();
    let region = if !loc.is_empty() { loc.split(|c: char| c == '·' || c == ',' || c == '，').next().unwrap_or("").trim().to_string() } else { String::new() };
    let mut detail = String::new();
    if ok {
      ok_n += 1;
      detail.push_str(&format!("{ms} ms"));
      if !loc.is_empty() {
        detail.push_str(&format!(" · 出口 {loc}"));
        if !region.is_empty() && !regions.contains(&region) {
          regions.push(region.clone());
        }
      } else if !ip.is_empty() {
        detail.push_str(&format!(" · 出口 {ip}"));
      }
      if !tz.is_empty() {
        detail.push_str(&format!(" · 时区 {tz}"));
      }
    } else {
      detail = if msg.is_empty() { "超时".to_string() } else { format!("超时/失败：{}", msg.chars().take(48).collect::<String>()) };
    }
    let nid = jstr(r, "nodeId").to_string();
    if !nid.is_empty() {
      sub_map.insert(nid.clone(), detail.clone());
    }
    let proxy = jstr(r, "proxy").to_string();
    let name = if !nid.is_empty() {
      proxy
    } else {
      let host = proxy.rsplit('@').next().unwrap_or(&proxy).to_string();
      host.chars().take(46).collect::<String>()
    };
    lines.push(format!("{name} — {detail}"));
  }
  let mut summary = format!("测速完成：可用 {ok_n} / {total_n} 个，超时 {} 个", total_n.saturating_sub(ok_n));
  if !regions.is_empty() {
    summary.push_str(&format!(" · 出口地区：{}", regions.join("、")));
  }
  (lines, summary, sub_map)
}

/// V1.1.18（A2）：立即取消正在进行的代理池 / 节点测速 —— 杀光全部临时 sing-box.exe（后台只留 1 个主进程）。
/// 在关闭设置页、离开代理池栏目、关闭/返回代理池编辑页时调用。
pub fn cancel_proxy_pool_tests(ctx: &Arc<AppCtx>) {
  alan_core::cancel_singbox_node_tests();
  let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
  st.pool_test_gen = st.pool_test_gen.wrapping_add(1);
  st.pool_edit_testing = false;
  if !st.pool_testing_id.is_empty() {
    let id = st.pool_testing_id.clone();
    st.pool_testing_id.clear();
    st.pool_test_result.insert(id, "已取消测速".to_string());
  }
  if !st.pool_edit_id.trim().is_empty() {
    st.dlg.hint = "已取消测速".to_string();
  }
}

/// V1.1.10：统一发起代理池测速（修正 providerId 必须合法；之前传空串 / 池 id 直接被后端拒绝 → 看起来没测速）。
fn start_pool_test_run(
  ctx: &Arc<AppCtx>,
  provider_id: String,
  pool_id: String,
  raw: Vec<String>,
  nodes: Vec<Value>,
  bypass: bool,
  ipv6: bool,
  from_editor: bool,
) {
  if raw.is_empty() && nodes.is_empty() {
    toast(ctx, "请先填写手动节点或拉取订阅节点后再测速");
    return;
  }
  let my_gen; 
  {
    let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    // V1.1.14：就地反馈 —— 只在被测的那个池子行内显示「正在测速…」，不再写全局孤立状态行
    st.pool_test_text.clear();
    st.pool_test_gen = st.pool_test_gen.wrapping_add(1);
    my_gen = st.pool_test_gen;
    st.pool_testing_id = pool_id.trim().to_string();
    if !pool_id.trim().is_empty() {
      st.pool_test_result.insert(pool_id.trim().to_string(), "正在测速…".to_string());
    }
    if from_editor && !st.pool_edit_id.trim().is_empty() {
      st.dlg.hint = "测速中…".to_string();
      st.pool_edit_testing = true;
    }
  }
  refresh_now(ctx);
  let raw_arg: Value = if raw.is_empty() { json!([]) } else { json!(raw) };
  let sub_arg: Value = if nodes.is_empty() { Value::Null } else { json!(nodes) };
  let ctx2 = Arc::clone(ctx);
  run_cmd(
    &ctx2,
    "test_proxy_pool",
    json!({
      "provider_id": provider_id,
      "raw_proxies": raw_arg,
      "subscription_nodes": sub_arg,
      "bypass_tun": bypass,
      "enable_ipv6": ipv6
    }),
    move |ctx, res| {
      // V1.1.18（A2）：已被取消 / 被新一次测速取代 → 丢弃过期回调。
      if ctx.state.lock().unwrap_or_else(|e| e.into_inner()).pool_test_gen != my_gen {
        return;
      }
      match res {
        Ok(v) => {
          let arr = v
            .as_array()
            .cloned()
            .or_else(|| v.get("results").and_then(Value::as_array).cloned())
            .unwrap_or_default();
          let (lines, summary, sub_map) = format_pool_test_results(&arr);
          {
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            // V1.1.12：记住每个节点最近一次测速延迟，供邮箱顶栏代理胶囊显示（如「日本 01 / 241ms」）
            if !pool_id.trim().is_empty() {
              for r in &arr {
                let nid = jstr(r, "nodeId");
                let ok = r.get("ok").and_then(Value::as_bool).unwrap_or(false);
                if ok && !nid.is_empty() {
                  let ms = r.get("latencyMs").and_then(Value::as_u64).unwrap_or(0);
                  if ms > 0 {
                    st.pool_node_latency.insert(format!("{}:{}", pool_id.trim(), nid), ms);
                  }
                }
              }
            }
            // V1.1.20（第 3 项）：只保留单行汇总（每个节点的延迟/超时已在节点行右侧胶囊显示），绝不把 56 行明细塞进顶栏小 Text
            let _ = &lines;
            st.pool_test_text = summary.clone();
            if st.pool_testing_id == pool_id.trim() {
              st.pool_testing_id.clear();
            }
            if from_editor {
              st.pool_edit_testing = false;
            }
            if !pool_id.trim().is_empty() {
              let short = if let Some(rest) = summary.strip_prefix("测速完成：") {
                format!("测速完成（{}）", rest)
              } else {
                summary.clone()
              };
              st.pool_test_result.insert(pool_id.trim().to_string(), short);
            }
            if from_editor && !st.pool_edit_id.trim().is_empty() {
              st.dlg.hint = summary.clone();
              let n_nodes = st.pool_edit_nodes.len().min(st.dlg.items.len());
              for i in 0..n_nodes {
                let nid = jstr(&st.pool_edit_nodes[i], "id").to_string();
                if let Some(detail) = sub_map.get(&nid) {
                  let _ = detail;
                  let ty = jstr(&st.pool_edit_nodes[i], "type").trim().to_string();
                  let sep = if ty.is_empty() { "" } else { " · " };
                  let hit = arr.iter().find(|r| jstr(r, "nodeId") == nid.as_str());
                  let ok = hit.map(|r| r.get("ok").and_then(Value::as_bool).unwrap_or(false)).unwrap_or(false);
                  let ms = hit.and_then(|r| r.get("latencyMs").and_then(Value::as_u64)).unwrap_or(0);
                  st.pool_edit_nodes[i]["_ok"] = Value::Bool(ok);
                  // V1.1.14：结果直接显示在节点行最右侧（绿 142ms / 橙慢节点 / 红 超时），仍保留协议便于搜索过滤
                  if ok {
                    st.dlg.items[i].sub = SharedString::from(format!("{ty}{sep}{ms}ms"));
                    st.dlg.items[i].danger = false;
                    st.dlg.items[i].color = if ms < 300 {
                      slint::Color::from_rgb_u8(0x34, 0xc7, 0x59)
                    } else {
                      slint::Color::from_rgb_u8(0xff, 0x95, 0x00)
                    };
                  } else {
                    st.dlg.items[i].sub = SharedString::from(format!("{ty}{sep}超时"));
                    st.dlg.items[i].danger = true;
                    st.dlg.items[i].color = slint::Color::from_rgb_u8(0xff, 0x3b, 0x30);
                  }
                }
              }
            }
            st.setup_status = summary.clone();
            st.setup_status_at = Some(Instant::now());
          }
          toast(ctx, &summary);
          refresh_now(ctx);
        }
        Err(e) => {
          let msg = format!("代理池测速失败：{}", e.chars().take(120).collect::<String>());
          {
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            st.pool_test_text = msg.clone();
            if st.pool_testing_id == pool_id.trim() {
              st.pool_testing_id.clear();
            }
            if from_editor {
              st.pool_edit_testing = false;
            }
            if !pool_id.trim().is_empty() {
              st.pool_test_result.insert(
                pool_id.trim().to_string(),
                format!("测速失败：{}", msg.chars().take(36).collect::<String>()),
              );
            }
            if from_editor && !st.pool_edit_id.trim().is_empty() {
              st.dlg.hint = msg.clone();
            }
            st.setup_status = msg.clone();
            st.setup_status_at = Some(Instant::now());
          }
          toast(ctx, &msg);
          refresh_now(ctx);
        }
      }
    },
  );
}

pub fn wire(ui: &MainWindow, ctx: &Arc<AppCtx>) {
  // ---- TL-20 外链：仅 http/https 交给系统浏览器 ----
  {
    let ctx = Arc::clone(ctx);
    ui.global::<App>().on_open_url(move |link| {
      let l = link.to_string();
      if l.starts_with("http://") || l.starts_with("https://") {
        run_cmd_snapshot(&ctx, "open_external_url", json!({ "url": l }));
      }
    });
  }
  // ---- IX-33 已限额 · 智能切号 ----
  {
    let ctx = Arc::clone(ctx);
    ui.on_smart_switch(move |slot| {
      let s = slot.clamp(0, 3) as usize;
      let (pid, uuid) = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(key) = st.slots[s].clone() else { return };
        let (k, pid, uuid) = split_slot_key(&key);
        if k != 'a' {
          return;
        }
        (pid, uuid)
      };
      let best = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(snap) = st.snapshot.as_ref() else { return };
        find_best_available_account(snap, &pid, &uuid)
      };
      if let Some(k) = best {
        open_key_in_slot(&ctx, s, &k);
      }
    });
  }
  // ---- App 全局：@ 提及 ----
  {
    let ctx = Arc::clone(ctx);
    ui.global::<App>().on_mention_update(move |text| {
      mention_update(&ctx, text.as_str());
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.global::<App>().on_mention_move(move |delta| {
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.mention_open && !st.mention_items.is_empty() {
          let n = st.mention_items.len() as i32;
          let mut idx = st.mention_index as i32 + delta;
          idx = ((idx % n) + n) % n;
          st.mention_index = idx as usize;
        }
      }
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.global::<App>().on_mention_accept(move || {
      let label = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.mention_items.get(st.mention_index).map(|x| x.1.clone())
      };
      if let Some(l) = label {
        mention_accept_label(&ctx, &l);
      }
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.global::<App>().on_mention_pick(move |id| {
      let label = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.mention_items.iter().find(|x| x.0 == id.as_str()).map(|x| x.1.clone())
      };
      if let Some(l) = label {
        mention_accept_label(&ctx, &l);
      }
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.global::<App>().on_mention_close(move || {
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.mention_open = false;
      }
      refresh_now(&ctx);
    });
  }
  // ---- App 全局：会话内搜索 ----
  {
    let ctx = Arc::clone(ctx);
    let app = ui.global::<App>();
    app.on_chat_search_toggle(move || {
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.chat_search_open = !st.chat_search_open;
        if !st.chat_search_open {
          st.chat_search.clear();
        }
      }
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    let app = ui.global::<App>();
    app.on_chat_search_input(move |q| {
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.chat_search = q.to_string();
      st.chat_search_open = true;
      drop(st);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    let app = ui.global::<App>();
    app.on_chat_search_close(move || {
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.chat_search_open = false;
        st.chat_search.clear();
      }
      refresh_now(&ctx);
    });
  }
  // ---- 窗口按钮 ----
  {
    let ctx = Arc::clone(ctx);
    let w = ui.as_weak();
    ui.on_toggle_theme(move || {
      let Some(ui) = w.upgrade() else { return };
      let next = !ui.get_dark();
      ui.set_dark(next);
      ui.global::<crate::Theme>().set_dark(next);
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
      // V1.1.19（第 10 项）：标题栏最小化立刻释放缩略图与原图内存缓存（磁盘 thumbs 保留，恢复后瞬间读回）。
      release_media_image_cache();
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
      let idx = idx.clamp(0, 3);
      click_log("rail", &idx.to_string());
      // V1.1.3：记住切换前的窗口尺寸（同步 / 设置覆盖层出现时绝不让主窗口缩小）
      let ui_now = w.upgrade();
      let size_before = ui_now.as_ref().map(|u| u.window().size());
      let was_maximized = ui_now.as_ref().map(|u| u.window().is_maximized()).unwrap_or(false);
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.menu.kind = 0; // V1.1.6：切 rail 前同步关菜单，杜绝残留遮罩吞点击
        if (idx == 2 || idx == 3) && (st.rail == 0 || st.rail == 1) {
          st.prev_rail = st.rail;
        }
        st.rail = idx;
        st.setup_status.clear();
        st.setup_status_at = None;
        if idx == 2 {
          st.setup_section = "cf".to_string();
        } else if idx == 3 {
          st.setup_section = "general".to_string();
        }
        if st.rail == 0 || st.rail == 1 {
          st.prefs.sidebar_mode = Some(if st.rail == 0 { "messages".into() } else { "contacts".into() });
        }
        st.batch_mode = false;
        st.checked.clear();
        st.prefs_dirty = true;
      }
      if let Some(ui) = w.upgrade() {
        ui.set_rail_index(idx);
      }
      if idx == 3 {
        // 进入设置页时异步读取一次当前内核状态
        let ctx2 = Arc::clone(&ctx);
        run_cmd(&ctx2, "check_fp_kernel_status", json!({}), move |ctx, res| {
          if let Ok(v) = res {
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            st.kernel_info = format_kernel_status(&v);
            let path = jstr(&v, "path").to_string();
            if !path.is_empty() {
              st.kernel_path = path;
            }
          }
          refresh_now(ctx);
        });
      }
      refresh_now(&ctx);
      if let (Some(ui), Some(b)) = (ui_now.as_ref(), size_before) {
        if !was_maximized {
          schedule_window_size_restore(ui, b);
        }
      }
    });
  }

  // ---- 侧栏 ----
  {
    let ctx = Arc::clone(ctx);
    ui.on_search_edited(move |text| {
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
    let w = ui.as_weak();
    ui.on_row_clicked(move |key, kind| {
      let key_s = key.to_string();
      let _ = &w;
      let (slot, batch, toggled_check, to_open) = {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.batch_mode && kind == 1 {
          if !st.checked.remove(&key_s) {
            st.checked.insert(key_s.clone());
          }
          (st.active_slot, true, true, None)
        } else {
          // V1.1.4：2/4 分屏时点击/打开其他账号或会话 → 顺位填进下一个空槽位（不清空已有槽位）
          let already = st.slots.iter().position(|k| k.as_deref() == Some(key_s.as_str()));
          // V1.1.8 修复：空槽位只在「当前可见的格」里找（2 分屏只找 0..2），
          // 之前 0..4 会把账号写进看不见的第 3/4 格并把激活格抢走，看起来像点什么都没反应
          let visible = if st.layout_mode == 4 { 4 } else if st.layout_mode == 2 { 2 } else { 1 };
          let slot = if let Some(e) = already.filter(|&e| e < visible) {
            e
          } else if st.layout_mode > 1 {
            (0..visible).find(|&i| st.slots[i].is_none()).unwrap_or(st.active_slot.min(visible - 1))
          } else {
            st.active_slot.min(3)
          };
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
      // IX-29：Cue 头像点击 → 先列该账号所有 Agent（当前头像 + 换头像 ›），再进头像选择器
      handle_menu_item(&ctx, &format!("cue:avatar:{pid}:{uuid}"));
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_tool_check(move || {
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
              let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
              for it in arr {
                let pid = jstr(it, "providerId");
                let uuid = jstr(it, "uuid");
                st.latencies.insert(format!("{pid}:{uuid}"), it.clone());
              }
            }
          }
          {
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      let snap = st.snapshot.clone();
      let q = st.search.trim().to_lowercase();
      st.checked.clear();
      if let Some(snap) = snap {
        if let Some(accounts) = snap.get("accounts").and_then(Value::as_array) {
          for a in accounts {
            // 全选 = 当前可见（匹配搜索）账号
            if !q.is_empty() {
              let alias = alias_of(a).to_lowercase();
              let pid = jstr(a, "providerId");
              let prov_name = provider_short(&snap, pid).to_lowercase();
              if !alias.contains(&q) && !prov_name.contains(&q) {
                continue;
              }
            }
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
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.checked.iter().cloned().collect()
      };
      if checked.is_empty() {
        return;
      }
      match act.as_str() {
        "pin" => {
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
          let snap = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).snapshot.clone();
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
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
      click_log("menu-close", "");
      ctx.state.lock().unwrap_or_else(|e| e.into_inner()).menu.kind = 0;
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_menu_item_clicked(move |value| {
      let val = value.to_string();
      click_log("menu-item", &val);
      // V1.1.6（P0）：同步先关闭菜单 —— 不再延后一帧，杜绝 z:30/95 透明遮罩残留吞掉全屏左键点击；
      // 只清 kind，保留 target_key / msg_id / slot 供 handle_menu_item 读取。
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.menu.kind = 0;
      }
      handle_menu_item(&ctx, &val);
      refresh_now(&ctx);
    });
  }
  {
    // V1.1.14：+ 快速新建菜单「排序」开关（仅影响 kind==4）
    let ctx = Arc::clone(ctx);
    ui.on_menu_sort_toggle(move || {
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.menu_sort_mode = !st.menu_sort_mode;
      }
      refresh_now(&ctx);
    });
  }
  {
    // V1.1.14：+ 快速新建菜单 ↑ / ↓ 排序（即时生效并持久化到 prefs.quick_add_order）
    let ctx = Arc::clone(ctx);
    ui.on_menu_move_item(move |value, dir| {
      let val = value.to_string();
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.menu.kind != 4 {
          return;
        }
        let Some(idx) = st.menu.items.iter().position(|it| it.value.as_str() == val.as_str()) else { return };
        let target = if dir < 0 {
          if idx == 0 { return; }
          idx - 1
        } else {
          if idx + 1 >= st.menu.items.len() { return; }
          idx + 1
        };
        st.menu.items.swap(idx, target);
        st.prefs.quick_add_order = st.menu.items.iter().map(|it| it.value.to_string()).collect();
        st.prefs_dirty = true;
      }
      refresh_now(&ctx);
    });
  }

  // ---- 舞台 / 分屏格 ----
  {
    let ctx = Arc::clone(ctx);
    ui.on_slot_activated(move |slot| {
      let s = slot.clamp(0, 3) as usize;
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      if st.active_slot != s {
        if let Some(k) = st.slots[s].clone() {
          st.older_limit.remove(&k);
        }
      }
      st.active_slot = s;
      st.stage_cleared = false;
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
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.slots[s] = None;
        st.slot_hint[s] = None;
        st.prefs_dirty = true;
        if st.layout_mode == 1 {
          st.stage_cleared = true;
        }
      }
      // V1.1.20（第 10a 项）：× 关槽位之前漏调 —— 立即释放缩略图/消息模型缓存 + 归还空闲工作集 + 内存账本
      release_media_image_cache();
      trim_working_set();
      refresh_now(&ctx);
      mem_ledger(&ctx, "slot-close");
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_slot_maximize(move |slot| {
      let s = slot.clamp(0, 3) as usize;
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
      mem_ledger(&ctx, "slot-maximize");
    });
  }
  {
    let ctx = Arc::clone(ctx);
    // V1.1.4：点顶栏协作模式胶囊 → 直接弹出工作流切换面板
    ui.on_workflow_menu(move |slot, _x, _y| {
      let gid = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(k) = st.slots[slot.clamp(0, 3) as usize].clone() else { return };
        let (kd, a, _) = split_slot_key(&k);
        if kd != 'g' { return }
        a
      };
      handle_menu_item(&ctx, &format!("grp:workflow:{}", group_key(&gid)));
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_slot_menu(move |slot, x, y| {
      open_slot_menu(&ctx, slot.clamp(0, 3) as usize, x as f32, y as f32);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_layout_mode_clicked(move |mode| {
      let new_mode: u8 = if mode == 2 { 2 } else if mode == 4 { 4 } else { 1 };
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let old = st.layout_mode;
        if old != new_mode {
          if new_mode > 1 && old == 1 {
            // 1→2 / 1→4：把当前账号放到第 0 格
            let cur = st.slots[st.active_slot.clamp(0, 3) as usize]
              .clone()
              .or_else(|| st.slots.iter().flatten().next().cloned());
            st.slots = [cur, None, None, None];
            st.active_slot = 0;
          } else if new_mode == 1 && old > 1 {
            // 2/4→1：依次取 selected[0] → activeSlot → slots 中第一个有效账号
            let sel = st
              .split_sel_order
              .iter()
              .copied()
              .find(|&i| st.split_selected[i] && st.slots[i].is_some());
            let pick = sel
              .or_else(|| {
                let a = st.active_slot.clamp(0, 3) as usize;
                if st.slots[a].is_some() { Some(a) } else { None }
              })
              .or_else(|| (0..4).find(|&i| st.slots[i].is_some()));
            let k = pick.and_then(|i| st.slots[i].clone());
            st.slots = [k, None, None, None];
            st.active_slot = 0;
          } else if new_mode == 2 && old == 4 {
            // 4→2：按格位顺序取选中的 2 格；无选中则按原顺序取前 2 个有效账号
            let mut picks: Vec<usize> = (0..4)
              .filter(|&i| st.split_selected[i] && st.slots[i].is_some())
              .collect();
            picks.sort();
            let mut keys: Vec<String> = picks.iter().filter_map(|&i| st.slots[i].clone()).collect();
            if keys.len() < 2 {
              for i in 0..4 {
                if keys.len() >= 2 {
                  break;
                }
                if picks.contains(&i) {
                  continue;
                }
                if let Some(k) = st.slots[i].clone() {
                  keys.push(k);
                }
              }
            }
            st.slots = [keys.get(0).cloned(), keys.get(1).cloned(), None, None];
            st.active_slot = 0;
          }
          st.layout_mode = new_mode;
          st.split_selected = [false; 4];
          st.split_sel_order.clear();
          st.prefs_dirty = true;
        }
      }
      refresh_now(&ctx);
      // V1.1.20（第 10b / 10e 项）：切屏（4→2→1 / 1→2 / 2→4）后归还空闲工作集 + 记账
      trim_working_set();
      mem_ledger(&ctx, "layout-switch");
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_split_ratio_changed(move |r| {
      let ratio = r.clamp(0.15, 0.85);
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
      let key = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).slots[s].clone();
      let Some(key) = key else { return };
      let (kind, pid, uuid) = split_slot_key(&key);
      if kind == 'm' {
        // V1.1.11：邮箱槽位 协议 | 网页 切换：网页 = 拉起该邮箱独立指纹浏览器窗口（已在运行则置顶）；
        // 协议 = 切回收件箱并立即刷新一次（网页 Cookie / 令牌 / 密码任一登录态自动选路）。
        let to_proto = mode_s == "协议";
        {
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          st.mail_modes.insert(pid.clone(), if to_proto { "协议".to_string() } else { "网页".to_string() });
          if to_proto {
            st.mail_active = pid.clone();
            st.mail_summaries = mailbox::load_cache(&pid);
            st.mail_selected = 0;
          }
        }
        if !to_proto {
          launch_mail_web_login(&ctx, &pid);
        } else {
          handle_mail_refresh_auto(&ctx, false);
        }
        refresh_now(&ctx);
        return;
      }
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
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
      let key = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).slots[s].clone();
      let Some(key) = key else { return };
      let (kind, pid, uuid) = split_slot_key(&key);
      if kind == 'm' {
        launch_mail_web_login(&ctx, &pid);
        return;
      }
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
      let key = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).slots[s].clone();
      let Some(key) = key else { return };
      let (kind, _, uuid) = split_slot_key(&key);
      if kind != 'a' {
        return;
      }
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
      let key = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).slots[s].clone();
      let Some(key) = key else { return };
      let (kind, pid, uuid) = split_slot_key(&key);
      if kind == 'a' {
        run_cmd_snapshot(&ctx, "rotate_fp_seed", json!({ "provider_id": pid, "uuid": uuid }));
        refresh_fp_state(&ctx, &uuid);
        toast(&ctx, "已换新指纹种子");
      }
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_web_new_node(move |slot| {
      let s = slot.clamp(0, 3) as usize;
      let key = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).slots[s].clone();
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
      let key = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).slots[s].clone();
      let Some(key) = key else { return };
      let (kind, pid, uuid) = split_slot_key(&key);
      if kind != 'a' {
        return;
      }
      run_cmd(
        &ctx,
        "sync_login_cookies_and_probe",
        json!({ "provider_id": pid, "uuid": uuid }),
        move |ctx, res| {
          match res {
            Ok(v) => {
              if v.get("snapshot").is_some() {
                let _ = maybe_apply_snapshot_result(ctx, &Ok(v.clone()));
              }
              let logged_in = jb(&v, "loggedIn");
              let message = jstr(&v, "message").to_string();
              let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
              st.slot_hint[s] = Some((logged_in, if message.is_empty() { "已同步".to_string() } else { message }));
            }
            Err(e) => {
              let msg: String = e.chars().take(140).collect();
              let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
      let key = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).slots[s].clone();
      let Some(key) = key else { return };
      let (kind, pid, uuid) = split_slot_key(&key);
      if kind == 'a' {
        run_cmd_snapshot(&ctx, "set_account_lightweight_chat", json!({ "providerId": pid, "uuid": uuid, "enabled": true }));
      } else if kind == 'm' {
        {
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          st.mail_modes.insert(pid.clone(), "协议".to_string());
          st.mail_active = pid.clone();
          st.mail_summaries = mailbox::load_cache(&pid);
          st.mail_selected = 0;
        }
        refresh_now(&ctx);
        handle_mail_refresh_auto(&ctx, false);
      }
    });
  }
  // ===== V1.1 收尾：等待授权阶段（IX-12 / IX-13）=====
  {
    let ctx = Arc::clone(ctx);
    ui.global::<App>().on_wait_input_changed(move |t| {
      ctx.state.lock().unwrap_or_else(|e| e.into_inner()).wait_input = t.to_string();
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_web_verify_invite(move |slot| {
      let s = slot.clamp(0, 3) as usize;
      let (kind, _, uuid) = { let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner()); let Some(k) = st.slots.get(s).cloned().flatten() else { return }; split_slot_key(&k) };
      if kind != 'a' { return; }
      let input = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).wait_input.trim().to_string();
      if input.is_empty() { toast(&ctx, "请先粘贴邀请链接或邀请码"); return; }
      run_cmd(&ctx, "verify_pickle_invite", json!({ "uuid": uuid, "input": input }), move |ctx, res| {
        match res {
          Ok(v) => {
            let ok = jb(&v, "ok");
            let msg = jstr(&v, "message").to_string();
            ctx.state.lock().unwrap_or_else(|e| e.into_inner()).slot_hint[s] = Some((ok, if msg.is_empty() { if ok { "邀请有效".into() } else { "邀请无效".into() } } else { msg }));
          }
          Err(e) => {
            let m: String = e.chars().take(140).collect();
            ctx.state.lock().unwrap_or_else(|e| e.into_inner()).slot_hint[s] = Some((false, m));
          }
        }
        refresh_now(ctx);
      });
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_web_invite_window(move |slot, mobile| {
      let s = slot.clamp(0, 3) as usize;
      let (kind, _, uuid) = { let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner()); let Some(k) = st.slots.get(s).cloned().flatten() else { return }; split_slot_key(&k) };
      if kind != 'a' { return; }
      let input = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).wait_input.trim().to_string();
      let url_arg = if input.is_empty() { Value::Null } else { Value::String(input) };
      run_cmd(&ctx, "open_pickle_invite_window", json!({ "uuid": uuid, "url": url_arg, "mobile": mobile }), move |ctx, res| {
        match res {
          Ok(v) => {
            let _ = maybe_apply_snapshot_result(ctx, &Ok(v.clone()));
            let msg = if mobile { "已用「📱 手机环境」临时打开邀请链接（不改平台设置）。" } else { "已在指纹浏览器打开邀请链接：用对应手机号登录并接受邀请。" };
            ctx.state.lock().unwrap_or_else(|e| e.into_inner()).slot_hint[s] = Some((true, msg.to_string()));
          }
          Err(e) => {
            let m: String = e.chars().take(140).collect();
            ctx.state.lock().unwrap_or_else(|e| e.into_inner()).slot_hint[s] = Some((false, m));
          }
        }
        refresh_now(ctx);
      });
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_web_recheck(move |slot| {
      let s = slot.clamp(0, 3) as usize;
      let (kind, _, uuid) = { let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner()); let Some(k) = st.slots.get(s).cloned().flatten() else { return }; split_slot_key(&k) };
      if kind != 'a' { return; }
      run_cmd(&ctx, "refresh_pickle_account_status", json!({ "uuid": uuid }), move |ctx, res| {
        match res {
          Ok(v) => {
            let _ = maybe_apply_snapshot_result(ctx, &Ok(v.clone()));
            let activated = v
              .get("accounts")
              .and_then(Value::as_array)
              .and_then(|a| a.iter().find(|x| jstr(x, "providerId") == "pickle"))
              .map(|a| jstr(a, "authState") == "authenticated" && a.get("pickleWaitState").and_then(Value::as_str).unwrap_or("").is_empty())
              .unwrap_or(false);
            let msg = if activated { "邀请已接受，账号已激活并进入 Pickle 协议聊天" } else { "仍在等待激活，系统会继续自动复查。" };
            ctx.state.lock().unwrap_or_else(|e| e.into_inner()).slot_hint[s] = Some((true, msg.to_string()));
          }
          Err(e) => {
            let m: String = e.chars().take(140).collect();
            ctx.state.lock().unwrap_or_else(|e| e.into_inner()).slot_hint[s] = Some((false, m));
          }
        }
        refresh_now(ctx);
      });
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_web_cancel_wait(move |slot| {
      let s = slot.clamp(0, 3) as usize;
      let (kind, pid, uuid) = { let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner()); let Some(k) = st.slots.get(s).cloned().flatten() else { return }; split_slot_key(&k) };
      if kind != 'a' { return; }
      let cmd = match pid.as_str() {
        "cue" => "cancel_cue_browser_waiting",
        "hark" => "cancel_hark_browser_waiting",
        "dot" => "cancel_dot_browser_login",
        "gemini" => "cancel_gemini_browser_login",
        "pickle" => "cancel_pickle_browser_waiting",
        _ => "",
      };
      if !cmd.is_empty() {
        run_cmd_snapshot(&ctx, cmd, json!({ "uuid": uuid }));
      }
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_web_callback_submit(move |slot| {
      let s = slot.clamp(0, 3) as usize;
      let (kind, pid, uuid) = { let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner()); let Some(k) = st.slots.get(s).cloned().flatten() else { return }; split_slot_key(&k) };
      if kind != 'a' { return; }
      let raw = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).wait_input.trim().to_string();
      if raw.is_empty() { toast(&ctx, "请粘贴回调 URL / Token"); return; }
      if pid == "pickle" {
        run_cmd_snapshot(&ctx, "import_pickle_callback_or_token", json!({ "uuid": uuid, "rawInput": raw }));
      } else {
        run_cmd_snapshot(&ctx, "import_account_cookies", json!({ "provider_id": pid, "uuid": uuid, "raw_cookies": raw }));
      }
      ctx.state.lock().unwrap_or_else(|e| e.into_inner()).wait_input.clear();
    });
  }
  // ===== C-15 代理池编辑器 =====
  {
    // V1.1.14：编辑代理池节点搜索 / 过滤（只更新显示过滤词）
    let ctx = Arc::clone(ctx);
    ui.on_pool_edit_search(move |q| {
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.pool_edit_query = q.to_string();
      }
      refresh_now(&ctx);
    });
  }
  {
    // V1.1.14：代理池编辑器「导入文件」—— 原生文件选择框（.yaml/.yml/.txt/.json）→ 读入内容 → 复用现有解析逻辑自动解析节点
    let ctx = Arc::clone(ctx);
    ui.on_pool_import_file(move || {
      let picked = crate::win32_frame::pick_file_path(
        "导入代理池节点文件（Clash YAML / Base64 订阅 / sing-box JSON / URI 列表）",
        &[("代理池节点文件", "*.yaml;*.yml;*.txt;*.json;*.conf")],
      );
      let Some(path) = picked else { return };
      let meta = match std::fs::metadata(&path) {
        Ok(m) => m,
        Err(e) => {
          toast(&ctx, &format!("读取文件失败：{e}"));
          return;
        }
      };
      if !meta.is_file() {
        toast(&ctx, "请选择有效的节点文件");
        return;
      }
      if meta.len() > 10 * 1024 * 1024 {
        toast(&ctx, "文件过大（超过 10 MB），请精简后再导入");
        return;
      }
      let content = match std::fs::read(&path) {
        Ok(b) => String::from_utf8_lossy(&b).trim_start_matches('\u{feff}').to_string(),
        Err(e) => {
          toast(&ctx, &format!("读取文件失败：{e}"));
          return;
        }
      };
      if content.trim().is_empty() {
        toast(&ctx, "文件内容为空");
        return;
      }
      // 若当前有搜索过滤词，先记下来（导入后列表会被重置）
      toast(&ctx, "正在解析导入的节点文件…");
      let ctx2 = Arc::clone(&ctx);
      run_cmd(&ctx2, "fetch_subscription_nodes", json!({ "source": content.trim() }), move |ctx, res| match res {
        Ok(v) => {
          let mut arr = v
            .as_array()
            .cloned()
            .or_else(|| v.get("nodes").and_then(Value::as_array).cloned())
            .unwrap_or_default();
          for (i, n) in arr.iter_mut().enumerate() {
            if jstr(n, "id").is_empty() {
              n["id"] = Value::String(format!("n{i}"));
            }
            if jstr(n, "type").is_empty() {
              n["type"] = Value::String("auto".to_string());
            }
            if n.get("enabled").and_then(Value::as_bool).is_none() {
              n["enabled"] = Value::Bool(true);
            }
          }
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          let n = arr.len();
          if n == 0 {
            drop(st);
            toast(ctx, "未从文件中解析到可用节点（支持 Clash YAML / Base64 订阅 / sing-box JSON / URI 列表）");
            refresh_now(ctx);
            return;
          }
          st.pool_edit_nodes = arr.clone();
          st.dlg.items = arr
            .iter()
            .enumerate()
            .map(|(i, d)| DlgItem {
              id: SharedString::from(i.to_string()),
              label: SharedString::from(jstr(d, "name").to_string()),
              sub: SharedString::from(jstr(d, "type").to_string()),
              glyph: SharedString::default(),
              color: slint::Color::from_rgb_u8(142, 142, 147),
              removable: false,
              checked: d.get("enabled").and_then(Value::as_bool).unwrap_or(true),
              danger: false,
              collapsed: false,
            })
            .collect();
          st.dlg.hint = format!("共 {n} 个节点 · 单池运行时最多同时启用前 64 个节点");
          st.pool_edit_query.clear();
          drop(st);
          toast(ctx, &format!("已从文件解析导入 {n} 个节点"));
          refresh_now(ctx);
        }
        Err(e) => {
          toast(ctx, &format!("解析节点文件失败：{}", e.chars().take(120).collect::<String>()));
          refresh_now(ctx);
        }
      });
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_pool_field(move |key, val| {
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.pool_edit_fields.insert(key.to_string(), val.to_string());
      drop(st);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_pool_toggle(move |key, on| {
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.pool_edit_toggles.insert(key.to_string(), on);
      drop(st);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_pool_save(move || {
      pool_editor_save(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_pool_cancel(move || {
      // V1.1.18（A2）：返回代理池列表 → 立即取消未完成测速。
      cancel_proxy_pool_tests(&ctx);
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.pool_edit_id.clear();
      drop(st);
      close_dlg(&ctx);
    });
  }
  // ===== UI-28 图片 lightbox =====
  {
    let ctx = Arc::clone(ctx);
    ui.on_media_preview(move |kind, name, local, _url| {
      // V1.1.22（第 7 项）：视频 / 音频卡片也走这里 —— 点击直接用 Windows 系统默认播放器打开
      if kind != "image" && kind != "video" && kind != "audio" {
        return;
      }
      let name_s = name.to_string();
      let local_s = local.to_string();
      let url_field = _url.to_string();
      let real_url = url_field.split('\u{1}').next().unwrap_or("").to_string();
      // V1.1.16（第 12 项）：用户主动点「打开大图」= 允许重新下载，先把该文件 / URL 从清理黑名单移除。
      alan_core::cache_guard::remove_media_blacklist(
        &ctx.app_data_dir,
        if local_s.trim().is_empty() {
          if name_s.trim().is_empty() { None } else { Some(name_s.as_str()) }
        } else {
          Some(local_s.as_str())
        },
        if real_url.is_empty() { None } else { Some(real_url.as_str()) },
      );
      // V1.1.16（第 5 项）：全平台点击大图预览 —— 与气泡缩略图复用同一套来源解析：
      // ① local（纯文件名拼回缓存目录）② 后台缓存表 MEDIA_URL_LOCAL ③ data: 解码 ④ inline-doc: 解码。
      // 只要气泡里已经显示出来，点开大图就一定能加载原图，不再误弹「图片尚未缓存到本机」。
      let mut path = resolve_media_cache_path(&local_s).unwrap_or_default();
      if path.is_empty() && !real_url.is_empty() {
        if let Some(p) = media_url_local_get(&real_url) {
          if Path::new(&p).is_file() {
            path = p;
          }
        }
      }
      if path.is_empty() && real_url.starts_with("data:") {
        if let Some(p) = data_url_image_to_file(&real_url) {
          if Path::new(&p).is_file() {
            path = p;
          }
        }
      }
      if path.is_empty() && (real_url.starts_with("inline-doc:") || real_url.starts_with("inline-doc-file:")) {
        if let Some(p) = inline_doc_to_file(&real_url) {
          path = p;
        }
      }
      // V1.1.22（第 7 项）：视频 / 音频卡片点击 → 直接调用 Windows 系统默认播放器（ShellExecuteW "open"，零依赖、零额外内存、
      // 不塞任何解码器 / WebView2）：本地已有缓存或已下载文件直接打开；本地暂无则先触发下载，下载完成后自动拉起系统默认播放器。
      if kind == "video" || kind == "audio" {
        if !path.is_empty() && Path::new(&path).is_file() {
          match open_with_default_player(&path) {
            Ok(()) => {
              click_log("media-open-default-player", &format!("{name_s} kind={kind} cached=1"));
              toast_on_ui(&ctx, &format!("已用系统默认播放器打开：{name_s}"));
            }
            Err(e) => toast_on_ui(&ctx, &format!("打开失败：{e}")),
          }
          refresh_now(&ctx);
          return;
        }
        if real_url.starts_with("http://") || real_url.starts_with("https://") {
          toast_on_ui(&ctx, "尚未缓存到本机，正在下载…");
          let name_s2 = name_s.clone();
          let (pid, uuid) = {
            let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            let key = st.slots[st.active_slot].clone().unwrap_or_default();
            let (k, pid, uuid) = split_slot_key(&key);
            if k == 'a' { (pid, uuid) } else { (String::new(), String::new()) }
          };
          let sug = if name_s2.trim().is_empty() { Value::Null } else { Value::String(name_s2.clone()) };
          let pid_v = if pid.is_empty() { Value::Null } else { Value::String(pid) };
          let uuid_v = if uuid.is_empty() { Value::Null } else { Value::String(uuid) };
          let real_url2 = real_url.clone();
          run_cmd(
            &ctx,
            "download_media_url_to_downloads",
            json!({ "url": real_url, "suggested_name": sug, "provider_id": pid_v, "account_uuid": uuid_v }),
            move |ctx, res| match res {
              Ok(v) => {
                let saved = v.as_str().unwrap_or("").to_string();
                if !saved.is_empty() && Path::new(&saved).is_file() {
                  media_url_local_insert(&real_url2, saved.clone());
                  match open_with_default_player(&saved) {
                    Ok(()) => {
                      click_log("media-open-default-player", &format!("{name_s2} kind={kind} afterDownload=1"));
                      toast_on_ui(ctx, &format!("已下载并打开：{saved}"));
                    }
                    Err(e) => toast_on_ui(ctx, &format!("已下载到：{saved}，但打开失败：{e}")),
                  }
                } else {
                  toast_on_ui(ctx, "下载完成，但未找到文件");
                }
                refresh_now(ctx);
              }
              Err(e) => {
                let msg: String = e.chars().take(100).collect();
                toast_on_ui(ctx, &format!("下载失败：{msg}"));
                refresh_now(ctx);
              }
            },
          );
          refresh_now(&ctx);
          return;
        }
        toast_on_ui(&ctx, "该视频/音频尚未缓存到本机，请稍候重试或右键下载");
        refresh_now(&ctx);
        return;
      }
      let Some(ui) = UI.with(|c| c.borrow().as_ref().and_then(|h| h.ui.upgrade())) else { return };
      let app = ui.global::<App>();
      if !path.is_empty() && Path::new(&path).is_file() {
        // V1.1.19（第 9 项）：修复「点图片大窗打不开 + 瞬飙 1.5G」——
        // ① 先用已有 360px 缩略图零等待立刻弹出大窗；
        // ② 后台线程异步 decode_scaled_image 最长边封顶 1920px，完成后替换大图；
        // ③ 绝不再在 UI 线程 slint::Image::load_from_path 整张原图（旧逻辑瞬间吃 1.5GB 且解码失败就不弹窗）。
        let gen = LIGHTBOX_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
        click_log("lightbox-open", &format!("{} edge=1920", Path::new(&path).file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()));
        let thumb = UI.with(|c| c.borrow_mut().as_mut().map(|h| media_image(h, &path))).unwrap_or_default();
        app.set_lightbox_img(thumb);
        app.set_lightbox_name(name.clone());
        app.set_lightbox_open(true);
        let path_bg = path.clone();
        std::thread::spawn(move || {
          // V1.1.19（第 9 项）：slint::Image 不是 Send —— 后台只解码出 RGBA 字节，UI 线程再包成 Image。
          let decoded = decode_scaled_image(&path_bg, 1920).and_then(|rgba| {
            let (w, h) = (rgba.width(), rgba.height());
            if w == 0 || h == 0 {
              None
            } else {
              Some((w, h, rgba.into_raw()))
            }
          });
          if LIGHTBOX_GEN.load(std::sync::atomic::Ordering::SeqCst) != gen {
            return;
          }
          if let Some((w, h, bytes)) = decoded {
            let _ = slint::invoke_from_event_loop(move || {
              if LIGHTBOX_GEN.load(std::sync::atomic::Ordering::SeqCst) != gen {
                return;
              }
              let mut buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(w, h);
              let dst = buf.make_mut_bytes();
              if dst.len() == bytes.len() {
                dst.copy_from_slice(&bytes);
              }
              let img = slint::Image::from_rgba8(buf);
              UI.with(|c| {
                if let Some(h) = c.borrow().as_ref() {
                  if let Some(ui) = h.ui.upgrade() {
                    let app = ui.global::<App>();
                    if app.get_lightbox_open() {
                      app.set_lightbox_img(img);
                    }
                  }
                }
              });
            });
          }
          trim_working_set();
        });
        return;
      }
      // V1.1.14：未缓存时不再只弹死路 toast —— 直接触发下载到本机下载目录，下载完成后即可查看
      if real_url.starts_with("http://") || real_url.starts_with("https://") {
        toast_on_ui(&ctx, "图片尚未缓存到本机，正在下载…");
        let name_s = name.to_string();
        let (pid, uuid) = {
          let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          let key = st.slots[st.active_slot].clone().unwrap_or_default();
          let (k, pid, uuid) = split_slot_key(&key);
          if k == 'a' { (pid, uuid) } else { (String::new(), String::new()) }
        };
        let sug = if name_s.trim().is_empty() { Value::Null } else { Value::String(name_s) };
        let pid_v = if pid.is_empty() { Value::Null } else { Value::String(pid) };
        let uuid_v = if uuid.is_empty() { Value::Null } else { Value::String(uuid) };
        run_cmd(
          &ctx,
          "download_media_url_to_downloads",
          json!({ "url": real_url, "suggested_name": sug, "provider_id": pid_v, "account_uuid": uuid_v }),
          move |ctx, res| match res {
            Ok(v) => {
              let path = v.as_str().unwrap_or("已保存").to_string();
              toast_on_ui(ctx, &format!("已下载到：{path}"));
              refresh_now(ctx);
            }
            Err(e) => {
              let msg: String = e.chars().take(100).collect();
              toast_on_ui(ctx, &format!("下载失败：{msg}"));
              refresh_now(ctx);
            }
          },
        );
        return;
      }
      toast_on_ui(&ctx, "图片尚未缓存到本机，请稍候重试或右键保存");
      refresh_now(&ctx);
    });
  }
  ui.global::<App>().on_lightbox_close(move || {
    UI.with(|c| {
      if let Some(h) = c.borrow().as_ref() {
        if let Some(ui) = h.ui.upgrade() {
          let app = ui.global::<App>();
          LIGHTBOX_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
          app.set_lightbox_open(false);
          // V1.1.16（第 6 项）：关大图那一刻立刻释放高清原图，不再让原图常驻内存
          app.set_lightbox_img(slint::Image::default());
          app.set_lightbox_name(SharedString::default());
        }
      }
    });
    // V1.1.19（第 9 项）：关闭大窗后立刻归还空闲工作集
    trim_working_set();
  });
  // ===== V1.1.1 UI-32：协议缓存预览弹窗「保存 / 分享」 =====
  {
    let ctx = Arc::clone(ctx);
    ui.global::<App>().on_cache_preview_save(move || {
      let fname = { let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner()); st.cache_preview_file.clone() };
      if fname.is_empty() {
        return;
      }
      let ctx2 = Arc::clone(&ctx);
      run_cmd(
        &ctx2,
        "save_cached_media_to_downloads",
        json!({ "cache_file": fname.clone(), "suggested_name": fname }),
        move |ctx, res| match res {
          Ok(v) => {
            let p = v.as_str().unwrap_or("").to_string();
            toast_on_ui(ctx, &format!("已保存到下载目录：{p}"));
          }
          Err(e) => toast_on_ui(ctx, &format!("保存失败：{}", e.chars().take(140).collect::<String>())),
        },
      );
      refresh_now(&ctx2);
    });
  }
  // ===== C-12 / TL-18 Cue 标签页 =====
  {
    let ctx = Arc::clone(ctx);
    ui.global::<App>().on_cue_tab_pick(move |uid| {
      let (kind, pid, uuid) = { let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner()); let Some(k) = st.slots.get(st.active_slot).cloned().flatten() else { return }; split_slot_key(&k) };
      if kind == 'a' && pid == "cue" {
        run_cmd_snapshot(&ctx, "select_cue_agent", json!({ "uuid": uuid, "agentUid": uid.to_string() }));
      }
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.global::<App>().on_cue_tab_close(move |uid| {
      let uid_s = uid.to_string();
      let (slot_idx, kind, pid, uuid) = { let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner()); let s = st.active_slot; let Some(k) = st.slots.get(s).cloned().flatten() else { return }; let (kd, p, u) = split_slot_key(&k); (s, kd, p, u) };
      if kind != 'a' || pid != "cue" { return; }
      let key = format!("cue:{uuid}");
      let fallback: Option<String> = {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let snap = st.snapshot.clone().unwrap_or(Value::Null);
        let active_uid = snap_account(&snap, "cue", &uuid).and_then(|a| a.get("activeCueAgentUid")).and_then(Value::as_str).unwrap_or("").to_string();
        let tabs = st.prefs.cue_tabs.get(&key).cloned().unwrap_or_default();
        if tabs.len() <= 1 {
          drop(st);
          toast(&ctx, "至少保留 1 个标签页");
          return;
        }
        let remaining: Vec<CueTab> = tabs.into_iter().filter(|t| t.uid != uid_s).collect();
        let was_active = active_uid == uid_s;
        st.prefs.cue_tabs.insert(key.clone(), remaining.clone());
        st.prefs_dirty = true;
        if was_active {
          remaining.iter().find(|t| !t.channel).map(|t| t.uid.clone()).or_else(|| remaining.first().map(|t| t.uid.clone()))
        } else {
          None
        }
      };
      ctx.state.lock().unwrap_or_else(|e| e.into_inner()).persist(&ctx.app_data_dir);
      if let Some(fb) = fallback {
        let _ = slot_idx;
        run_cmd_snapshot(&ctx, "select_cue_agent", json!({ "uuid": uuid, "agentUid": fb }));
      }
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.global::<App>().on_cue_tab_add(move || {
      let (kind, pid, uuid) = { let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner()); let Some(k) = st.slots.get(st.active_slot).cloned().flatten() else { return }; split_slot_key(&k) };
      if kind != 'a' || pid != "cue" { return; }
      let items: Vec<DlgItem> = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let snap = st.snapshot.clone().unwrap_or(Value::Null);
        let Some(acc) = snap_account(&snap, "cue", &uuid) else { return };
        let existing: HashSet<String> = st.prefs.cue_tabs.get(&format!("cue:{uuid}")).map(|v| v.iter().map(|t| t.uid.clone()).collect()).unwrap_or_default();
        let agents = acc.get("cueAgents").and_then(Value::as_array).cloned().unwrap_or_default();
        agents
          .iter()
          .filter(|a| !existing.contains(jstr(a, "agentUid")))
          .map(|a| DlgItem {
            id: SharedString::from(jstr(a, "agentUid").to_string()),
            label: SharedString::from(jstr(a, "name").to_string()),
            sub: SharedString::from(if jb(a, "isChannel") { "频道群聊" } else { "Agent" }),
            glyph: SharedString::default(),
            color: slint::Color::from_rgb_u8(61, 139, 255),
            removable: false,
            checked: false,
            danger: false,
            collapsed: false,
          })
          .collect()
      };
      if items.is_empty() {
        toast(&ctx, "所有 Agent 都已在标签页中；可用「同步 Agent」拉取新列表");
        return;
      }
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.dlg = DialogState { kind: 3, title: "新建 Cue 标签页（选择 Agent / 群聊）".into(), hint: "点选即打开并加入标签页".into(), items, ..Default::default() };
      st.dlg_action = DlgAction::CueTabAdd(uuid);
      drop(st);
      refresh_now(&ctx);
    });
  }
  // ===== C-12 吉祥物 DIY =====
  {
    let ctx = Arc::clone(ctx);
    ui.global::<App>().on_mascot_shape_set(move |n| { ctx.state.lock().unwrap_or_else(|e| e.into_inner()).mascot_shape = n.clamp(1, 10); refresh_now(&ctx); });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.global::<App>().on_mascot_face_set(move |n| { ctx.state.lock().unwrap_or_else(|e| e.into_inner()).mascot_face = n.clamp(1, 10); refresh_now(&ctx); });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.global::<App>().on_mascot_color_set(move |c| {
      let cs = c.to_string();
      if parse_hex_color(&cs).is_some() {
        ctx.state.lock().unwrap_or_else(|e| e.into_inner()).mascot_color = cs;
        refresh_now(&ctx);
      }
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.global::<App>().on_mascot_apply(move || {
      let pref = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        format!("mascot:{}:{}:{}", st.mascot_color, st.mascot_shape, st.mascot_face)
      };
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      let Some(agent_key) = st.avatar_ctx.clone() else { return };
      st.prefs.cue_avatars.insert(agent_key, pref);
      st.prefs_dirty = true;
      drop(st);
      ctx.state.lock().unwrap_or_else(|e| e.into_inner()).persist(&ctx.app_data_dir);
      toast(&ctx, "已应用自定义吉祥物头像");
      refresh_now(&ctx);
    });
  }
  // ===== UI-30 群成员条移出 =====
  {
    let ctx = Arc::clone(ctx);
    ui.global::<App>().on_group_member_kick(move |id| {
      let id_s = id.to_string();
      let gid = { let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner()); let Some(k) = st.slots.get(st.active_slot).cloned().flatten() else { return }; let (kd, a, _) = split_slot_key(&k); if kd != 'g' { return; } a };
      let (count, name) = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let snap = st.snapshot.clone().unwrap_or(Value::Null);
        let Some(g) = snap_group(&snap, &gid) else { return };
        (g.get("members").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0), jstr(g, "name").to_string())
      };
      if count <= 1 {
        toast(&ctx, "群聊至少需要保留 1 个成员");
        return;
      }
      open_confirm(&ctx, "移出群成员", &format!("确定把该成员移出群聊「{name}」吗？"), "移出", true, DlgAction::GroupKick(gid, id_s));
    });
  }
  // ===== C-16 小豆三 Tab =====
  {
    let app = ui.global::<App>();
    {
      let ctx = Arc::clone(ctx);
      app.on_xd_tab_set(move |tab| {
        let t = tab.to_string();
        {
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          st.xd_poll_gen += 1;
          st.xd_tab = t.clone();
          if t == "qr" {
            st.xd_qr_bytes.clear();
            st.xd_qr_path = None;
            st.xd_status = "正在获取二维码…".into();
          } else {
            st.xd_status.clear();
          }
        }
        refresh_now(&ctx);
        if t == "qr" {
          xd_refresh_qr(&ctx);
        }
      });
    }
    {
      let ctx = Arc::clone(ctx);
      app.on_xd_refresh_qr(move || { xd_refresh_qr(&ctx); });
    }
    {
      let ctx = Arc::clone(ctx);
      app.on_xd_field(move |k, v| {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        match k.as_str() {
          "mobile" => st.xd_mobile = v.to_string(),
          "code" => st.xd_code = v.to_string(),
          _ => {}
        }
      });
    }
    {
      let ctx = Arc::clone(ctx);
      app.on_xd_send_sms(move || {
        let (uuid, mobile) = { let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner()); (st.xd_uuid.clone(), st.xd_mobile.trim().to_string()) };
        if mobile.is_empty() { toast(&ctx, "请先输入手机号"); return; }
        ctx.state.lock().unwrap_or_else(|e| e.into_inner()).xd_busy = true;
        refresh_now(&ctx);
        let c2 = Arc::clone(&ctx);
        run_cmd(&c2, "send_xiaodou_sms_code", json!({ "uuid": uuid, "mobile": mobile }), move |ctx, res| {
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          st.xd_busy = false;
          st.xd_status = match res {
            Ok(v) => {
              let m = jstr(&v, "message").to_string();
              if m.is_empty() { "验证码已发送".to_string() } else { m }
            }
            Err(e) => format!("发送失败：{}", e.chars().take(120).collect::<String>()),
          };
          drop(st);
          refresh_now(ctx);
        });
      });
    }
    {
      let ctx = Arc::clone(ctx);
      app.on_xd_login_sms(move || {
        let (uuid, mobile, code) = { let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner()); (st.xd_uuid.clone(), st.xd_mobile.trim().to_string(), st.xd_code.trim().to_string()) };
        if mobile.is_empty() || code.is_empty() { toast(&ctx, "请输入手机号和短信验证码"); return; }
        ctx.state.lock().unwrap_or_else(|e| e.into_inner()).xd_busy = true;
        refresh_now(&ctx);
        let c2 = Arc::clone(&ctx);
        run_cmd(&c2, "login_xiaodou_sms_code", json!({ "uuid": uuid, "mobile": mobile, "code": code }), move |ctx, res| {
          match res {
            Ok(v) => {
              let _ = maybe_apply_snapshot_result(ctx, &Ok(v.clone()));
              let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
              st.xd_busy = false;
              st.dlg = DialogState::default();
              st.dlg_action = DlgAction::None;
              st.xd_poll_gen += 1;
              toast_locked(&mut st, "小豆登录成功");
            }
            Err(e) => {
              let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
              st.xd_busy = false;
              st.xd_status = format!("登录失败：{}", e.chars().take(120).collect::<String>());
            }
          }
          refresh_now(ctx);
        });
      });
    }
    {
      let ctx = Arc::clone(ctx);
      app.on_xd_sso(move || {
        let uuid = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).xd_uuid.clone();
        let c2 = Arc::clone(&ctx);
        run_cmd(&c2, "open_xiaodou_sso_login", json!({ "uuid": uuid }), move |ctx, res| {
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          match res {
            Ok(v) => {
              let _ = maybe_apply_snapshot_result(ctx, &Ok(v.clone()));
              st.xd_status = "已打开小豆 SSO 登录窗口（在独立指纹浏览器中完成登录后自动刷新）".into();
            }
            Err(e) => st.xd_status = format!("打开 SSO 失败：{}", e.chars().take(120).collect::<String>()),
          }
          drop(st);
          refresh_now(ctx);
        });
      });
    }
    {
      let ctx = Arc::clone(ctx);
      app.on_xd_cookie_import(move |raw| {
        let raw_s = raw.to_string();
        let uuid = { let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner()); st.xd_uuid.clone() };
        if raw_s.trim().is_empty() { toast(&ctx, "请粘贴小豆 Cookie"); return; }
        let c2 = Arc::clone(&ctx);
        run_cmd(&c2, "import_account_cookies", json!({ "provider_id": "xiaodou", "uuid": uuid, "raw_cookies": raw_s }), move |ctx, res| {
          match res {
            Ok(v) => {
              let _ = maybe_apply_snapshot_result(ctx, &Ok(v.clone()));
              let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
              st.dlg = DialogState::default();
              st.dlg_action = DlgAction::None;
              toast_locked(&mut st, "小豆 Cookie 已导入并登录");
            }
            Err(e) => {
              ctx.state.lock().unwrap_or_else(|e| e.into_inner()).xd_status = format!("导入失败：{}", e.chars().take(120).collect::<String>());
            }
          }
          refresh_now(ctx);
        });
      });
    }
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_new_chat(move |slot| {
      let s = slot.clamp(0, 3) as usize;
      let key = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).slots[s].clone();
      let Some(key) = key else { return };
      let (kind, pid, uuid) = split_slot_key(&key);
      match kind {
        'g' => {
          run_cmd_snapshot(&ctx, "start_group_new_topic", json!({ "groupId": pid, "keepSharedContext": true }));
        }
        'a' => {
          // V1.1.14：清空记录前二次确认，防误删
          let what = if pid == "cue" { "Cue 对话记录" } else { "当前单聊记录" };
          open_confirm(
            &ctx,
            "清空记录",
            &format!("确定清空{}吗？清空后本地与协议会话记录将被重置（不会删除远端账号），且无法撤销。", what),
            "清空记录",
            true,
            DlgAction::DirectClear(pid, uuid),
          );
        }
        _ => {}
      }
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_cue_agent_menu(move |slot, x, y| {
      let s = slot.clamp(0, 3) as usize;
      let key = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).slots[s].clone();
      let Some(key) = key else { return };
      let (kind, pid, uuid) = split_slot_key(&key);
      if kind != 'a' || pid != "cue" {
        return;
      }
      let items: Vec<MenuItem> = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(snap) = st.snapshot.as_ref() else { return };
        let Some(acc) = snap_account(snap, &pid, &uuid) else { return };
        let active_uid = acc.get("activeCueAgentUid").and_then(Value::as_str).unwrap_or("").to_string();
        acc.get("cueAgents")
          .and_then(Value::as_array)
          .map(|arr| {
            arr.iter()
              .filter(|a| !jb(a, "isChannel"))
              .map(|a| {
                let uid = jstr(a, "agentUid").to_string();
                MenuItem {
                  label: SharedString::from(jstr(a, "name").to_string()),
                  value: SharedString::from(format!("select-cue-agent:{uuid}:{uid}")),
                  glyph: SharedString::default(),
                  danger: false,
                  disabled: false,
                  checked: uid == active_uid,
                  color: slint::Color::default(),
                  sub: SharedString::from(if jb(a, "isManus") { "Manus".to_string() } else if jb(a, "isCustom") { "自定义".to_string() } else { String::new() }),
                  separator: false,
                  icon: SharedString::default(),
                }
              })
              .collect()
          })
          .unwrap_or_default()
      };
      let mut items = items;
      let (active_uid, _active_channel_uid) = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let snap = st.snapshot.as_ref();
        let acc = snap.and_then(|sn| snap_account(sn, &pid, &uuid));
        let auid = acc.and_then(|a| a.get("activeCueAgentUid")).and_then(Value::as_str).unwrap_or("").to_string();
        let agents = acc.and_then(|a| a.get("cueAgents")).and_then(Value::as_array).cloned().unwrap_or_default();
        let chan = agents.iter().find(|a| jstr(a, "agentUid") == auid && jb(a, "isChannel")).map(|a| jstr(a, "agentUid").to_string()).unwrap_or_default();
        (auid, chan)
      };
      let mk = |label: &str, value: String, sub: &str, danger: bool| MenuItem {
        label: SharedString::from(label.to_string()),
        value: SharedString::from(value),
        glyph: SharedString::default(),
        danger,
        disabled: false,
        checked: false,
        color: slint::Color::default(),
        sub: SharedString::from(sub.to_string()),
        separator: false,
        icon: SharedString::default(),
      };
      // V1.1.8：真细线分隔（separator 类型）+ 文案精简利落 + 去掉挤爆左字的右侧长副文 + 宽菜单（标题左对齐）
      if !items.is_empty() {
        items.push(MenuItem {
          label: SharedString::default(),
          value: SharedString::from("noop"),
          glyph: SharedString::default(),
          danger: false,
          disabled: true,
          checked: false,
          color: slint::Color::default(),
          sub: SharedString::default(),
          separator: true,
          icon: SharedString::default(),
        });
      }
      items.push(mk("同步 Agent", format!("cue:sync:{uuid}"), "", false));
      items.push(mk("增加 Agent…", format!("cue:newagent:{uuid}"), "", false));
      items.push(mk("换头像…", format!("cue:avatar:{pid}:{uuid}"), "", false));
      if !active_uid.is_empty() {
        items.push(mk("删除当前 Agent…", format!("cue:delagent:{uuid}:{active_uid}"), "", true));
      }
      items.push(mk("刷新账号状态", format!("cue:refresh:{uuid}"), "", false));
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.menu = MenuState {
        kind: 1,
        x,
        y,
        title: "Cue Agent · 切换 / 管理".into(),
        items,
        target_key: key,
        msg_id: String::new(),
        slot: s,
        wide: true,
        xxwide: false,
      };
      drop(st);
      refresh_now(&ctx);
    });
  }
  // V1.1.6：Cue「Agent群聊」菜单（对齐 v39.7.5 CueHeaderBar 的 Agent群聊 胶囊：列出全部 isChannel 群聊 + 行内管理入口）
  {
    let ctx = Arc::clone(ctx);
    ui.on_cue_group_menu(move |slot, x, y| {
      let s = slot.clamp(0, 3) as usize;
      let key = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).slots[s].clone();
      let Some(key) = key else { return };
      let (kind, pid, uuid) = split_slot_key(&key);
      if kind != 'a' || pid != "cue" {
        return;
      }
      let mut items: Vec<MenuItem> = Vec::new();
      let mut active_channel_uid = String::new();
      {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(snap) = st.snapshot.as_ref() else { return };
        let Some(acc) = snap_account(snap, &pid, &uuid) else { return };
        let active_uid = acc.get("activeCueAgentUid").and_then(Value::as_str).unwrap_or("").to_string();
        if let Some(arr) = acc.get("cueAgents").and_then(Value::as_array) {
          for a in arr.iter().filter(|a| jb(a, "isChannel")) {
            let uid = jstr(a, "agentUid").to_string();
            let name = jstr(a, "name").to_string();
            if uid == active_uid {
              active_channel_uid = uid.clone();
            }
            items.push(MenuItem {
              label: SharedString::from(if name.is_empty() { "群聊".to_string() } else { name.clone() }),
              value: SharedString::from(format!("select-cue-agent:{uuid}:{uid}")),
              glyph: SharedString::default(),
              danger: false,
              disabled: false,
              checked: uid == active_uid,
              color: slint::Color::default(),
              sub: SharedString::from("群聊".to_string()),
              separator: false,
              icon: SharedString::default(),
            });
            items.push(MenuItem {
              label: SharedString::from(format!("管理群成员：{name}…")),
              value: SharedString::from(format!("cue:group:{uuid}:{uid}")),
              glyph: SharedString::default(),
              danger: false,
              disabled: false,
              checked: false,
              color: slint::Color::default(),
              sub: SharedString::from("添加 / 移出成员".to_string()),
              separator: false,
              icon: SharedString::default(),
            });
          }
        }
      }
      let mk = |label: &str, value: String, sub: &str, danger: bool| MenuItem {
        label: SharedString::from(label.to_string()),
        value: SharedString::from(value),
        glyph: SharedString::default(),
        danger,
        disabled: false,
        checked: false,
        color: slint::Color::default(),
        sub: SharedString::from(sub.to_string()),
        separator: false,
        icon: SharedString::default(),
      };
      if !items.is_empty() {
        items.push(MenuItem {
          label: SharedString::default(),
          value: SharedString::from("noop"),
          glyph: SharedString::default(),
          danger: false,
          disabled: true,
          checked: false,
          color: slint::Color::default(),
          sub: SharedString::default(),
          separator: true,
          icon: SharedString::default(),
        });
      } else {
        items.push(mk("还没有建好的群聊（点下方同步 Agent 与群聊列表拉取）", "noop".into(), "", false));
      }
      if !active_channel_uid.is_empty() {
        items.push(mk("管理当前群聊成员…", format!("cue:group:{uuid}:{active_channel_uid}"), "", false));
        items.push(mk("修改当前群聊名称…", format!("cue:renamegroup:{uuid}:{active_channel_uid}"), "", false));
      }
      items.push(mk("同步 Agent 与群聊列表", format!("cue:sync:{uuid}"), "", false));
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.menu = MenuState {
        kind: 1,
        x,
        y,
        title: "Cue Agent群聊".into(),
        items,
        target_key: key,
        msg_id: String::new(),
        slot: s,
        wide: false,
        xxwide: false,
      };
      drop(st);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_topic_menu(move |slot, x, y| {
      let s = slot.clamp(0, 3) as usize;
      let key = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).slots[s].clone();
      let Some(key) = key else { return };
      let (kind, pid, uuid) = split_slot_key(&key);
      if kind != 'a' {
        return;
      }
      let mut items: Vec<MenuItem> = Vec::new();
      {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
              separator: false,
              icon: SharedString::default(),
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
                separator: false,
                icon: SharedString::default(),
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
              separator: false,
              icon: SharedString::default(),
            });
          }
        }
      }
      if items.is_empty() {
        toast(&ctx, "暂无历史话题");
        return;
      }
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.menu = MenuState {
        kind: 1,
        x,
        y,
        title: "话题".into(),
        items,
        target_key: key,
        msg_id: String::new(),
        slot: s,
        wide: true,
        xxwide: false,
      };
      drop(st);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_detail_open(move |slot| {
      let s = slot.clamp(0, 3) as usize;
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let same = st.drawer_open && st.drawer_slot == s;
        st.drawer_open = !same;
        st.drawer_slot = s;
      }
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_pane_avatar_clicked(move |slot, _id| {
      let s = slot.clamp(0, 3) as usize;
      let key = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).slots[s].clone();
      let Some(key) = key else { return };
      let (kind, pid, uuid) = split_slot_key(&key);
      if kind != 'a' || pid != "cue" {
        return;
      }
      let agent = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let ids: Vec<String> = st.multi_checked[s].iter().cloned().collect();
        (ids, st.slots[s].clone().unwrap_or_default())
      };
      if ids.is_empty() || key.is_empty() {
        return;
      }
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.dlg = DialogState {
        kind: 1,
        title: "删除聊天消息".into(),
        text: format!(
          "确定删除选中的 {} 条消息吗？（会同步双方基准线，双方自动轮询均不会再拉回）只从本机聊天记录移除，不会撤回、也不会删除另一台设备上的记录；同步时也不会再把它们补回来。",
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
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
        run_cmd_snapshot(&ctx, "retry_group_message", json!({ "groupId": a, "msgId": mid }));
      }
      let _ = slot;
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_cancel(move |msg_id| {
      let mid = msg_id.to_string();
      let key = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
    // V1.1.13：代码块一键复制
    let ctx = Arc::clone(ctx);
    ui.on_copy_code(move |code| {
      let c = code.to_string();
      if !c.is_empty() {
        copy_text(&c);
        toast(&ctx, "已复制代码");
      }
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_media_download(move |_kind, name, local, url| {
      // V1.1.15：点「下载」先校验「有没有可下载内容」再弹「另存为」（不再让用户选完路径才报错）；
      // 已缓存 → 从 <app_data_dir>/media_cache/ 复制；inline-doc: / data: → 本地解码写出；http(s) → 核心带代理下载后另存。
      let name_s = name.to_string();
      let local_s = local.to_string();
      let url_field = url.to_string();
      let real_url = url_field.split('\u{1}').next().unwrap_or("").to_string();
      let default_name = if name_s.trim().is_empty() { "附件".to_string() } else { name_s.clone() };
      // V1.1.16（第 12 项）：用户主动点「下载」= 允许重新下载，先把该文件 / URL 从清理黑名单移除。
      alan_core::cache_guard::remove_media_blacklist(
        &ctx.app_data_dir,
        Some(local_s.as_str()).filter(|v| !v.trim().is_empty()).or(Some(name_s.as_str())),
        if real_url.is_empty() { None } else { Some(real_url.as_str()) },
      );
      if !local_s.trim().is_empty() {
        alan_core::cache_guard::remove_media_blacklist(&ctx.app_data_dir, Some(name_s.as_str()), None);
      }

      // ① 本地缓存：local 解析回缓存目录（纯文件名拼回 media_cache）；否则看后台缓存表 MEDIA_URL_LOCAL
      let mut cached: Option<String> = resolve_media_cache_path(&local_s);
      if cached.is_none() && !real_url.is_empty() {
        if let Some(p) = media_url_local_get(&real_url) {
          if Path::new(&p).is_file() {
            cached = Some(p);
          }
        }
      }
      // ② data: URL 图片：直接落成临时文件（复用缩略图同一套解码）
      if cached.is_none() && real_url.starts_with("data:") {
        cached = data_url_image_to_file(&real_url).filter(|p| Path::new(p).is_file());
      }
      let inline_doc_b64: Option<String> = real_url.strip_prefix("inline-doc:").map(|v| v.trim().to_string());
      let inline_doc_file: Option<String> = real_url
        .strip_prefix("inline-doc-file:")
        .map(|v| v.trim().to_string())
        .filter(|p| Path::new(p).is_file());
      let is_data_url = real_url.starts_with("data:");
      let is_http = real_url.starts_with("http://") || real_url.starts_with("https://");

      // 先确认有可下载来源（本地文件 / 内联文档 / data: / http(s)），没有就直接提示，不弹「另存为」
      if cached.is_none() && inline_doc_b64.is_none() && inline_doc_file.is_none() && !is_data_url && !is_http {
        toast_on_ui(&ctx, "该附件暂无可下载的内容");
        refresh_now(&ctx);
        return;
      }

      let target = match crate::win32_frame::save_file_path("另存为", &default_name) {
        Some(p) => p,
        None => return,
      };
      let target_std = std::path::PathBuf::from(&target);
      let write_bytes = |bytes: &[u8]| -> Result<(), String> {
        let ok = match target_std.parent() {
          Some(parent) if !parent.as_os_str().is_empty() => std::fs::create_dir_all(parent).is_ok(),
          _ => true,
        };
        if !ok {
          return Err("无法创建目标目录".to_string());
        }
        std::fs::write(&target_std, bytes).map_err(|e| e.to_string())
      };

      if let Some(p) = cached.as_deref().or(inline_doc_file.as_deref()) {
        match std::fs::copy(p, &target_std) {
          Ok(_) => toast_on_ui(&ctx, &format!("已保存到：{target}")),
          Err(e) => toast_on_ui(&ctx, &format!("保存失败：{e}")),
        }
        refresh_now(&ctx);
        return;
      }
      if let Some(b64) = inline_doc_b64 {
        use base64::Engine as _;
        let payload: String = b64.chars().filter(|c| !c.is_whitespace()).collect();
        match base64::engine::general_purpose::STANDARD
          .decode(payload.as_bytes())
          .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(payload.as_bytes()))
          .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(payload.as_bytes()))
        {
          Ok(bytes) => match write_bytes(&bytes) {
            Ok(()) => toast_on_ui(&ctx, &format!("已保存到：{target}")),
            Err(e) => toast_on_ui(&ctx, &format!("保存失败：{e}")),
          },
          Err(_) => toast_on_ui(&ctx, "保存失败：内联附件数据损坏"),
        }
        refresh_now(&ctx);
        return;
      }
      if is_data_url {
        // V1.1.15：data: URL 直接 base64 解码写入目标文件（原实现完全没处理 data:，只能报「暂无可下载的内容」）
        let mut bytes = decode_data_url(&real_url);
        if bytes.is_empty() && !real_url.to_ascii_lowercase().contains("base64,") {
          if let Some((_, payload)) = real_url.split_once(',') {
            bytes = percent_decode_bytes(payload);
          }
        }
        if bytes.is_empty() {
          toast_on_ui(&ctx, "保存失败：内联附件数据损坏");
        } else {
          match write_bytes(&bytes) {
            Ok(()) => toast_on_ui(&ctx, &format!("已保存到：{target}")),
            Err(e) => toast_on_ui(&ctx, &format!("保存失败：{e}")),
          }
        }
        refresh_now(&ctx);
        return;
      }
      // http(s)：交给核心带账号代理下载 → 再另存到所选路径
      let (pid, uuid) = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let key = st.slots[st.active_slot].clone().unwrap_or_default();
        let (k, pid, uuid) = split_slot_key(&key);
        if k == 'a' { (pid, uuid) } else { (String::new(), String::new()) }
      };
      let sug = if name_s.trim().is_empty() { Value::Null } else { Value::String(name_s.clone()) };
      let pid_v = if pid.is_empty() { Value::Null } else { Value::String(pid) };
      let uuid_v = if uuid.is_empty() { Value::Null } else { Value::String(uuid) };
      toast_on_ui(&ctx, "正在下载附件…");
      run_cmd(
        &ctx,
        "download_media_url_to_downloads",
        json!({ "url": real_url, "suggested_name": sug, "provider_id": pid_v, "account_uuid": uuid_v }),
        move |ctx, res| match res {
          Ok(v) => {
            let tmp_path = v.as_str().unwrap_or("").to_string();
            let mut saved = false;
            if !tmp_path.is_empty() && Path::new(&tmp_path).exists() {
              if std::fs::copy(&tmp_path, &target_std).is_ok() {
                saved = true;
              }
            }
            if saved {
              toast_on_ui(ctx, &format!("已保存到：{target}"));
            } else if !tmp_path.is_empty() {
              toast_on_ui(ctx, &format!("已下载到：{tmp_path}"));
            } else {
              toast_on_ui(ctx, "保存失败：未获取到文件");
            }
            refresh_now(ctx);
          }
          Err(e) => {
            let msg: String = e.chars().take(100).collect();
            toast_on_ui(ctx, &format!("下载失败：{msg}"));
            refresh_now(ctx);
          }
        },
      );
    });
  }

  {
    let ctx = Arc::clone(ctx);
    ui.on_load_older(move |slot| {
      let s_idx = slot.clamp(0, 3) as usize;
      let (key, owner, cursor, in_mem_avail, cur_limit): (String, String, usize, usize, usize) = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(key) = st.slots[s_idx].clone() else { return };
        let snap_opt = st.snapshot.clone();
        let Some(snap) = snap_opt else { return };
        let (kind, a, b) = split_slot_key(&key);
        let (owner, snap_len) = match kind {
          'g' => (
            format!("group:{a}"),
            snap_group(&snap, &a).and_then(|gr| gr.get("messages")).and_then(Value::as_array).map(|v| v.len()).unwrap_or(0),
          ),
          'a' => {
            let c = snap_direct_chat(&snap, &a, &b);
            let topic = c.map(|c| jstr(c, "activeTopicId").to_string()).unwrap_or_default();
            (
              format!("direct:{a}:{b}:{topic}"),
              c.and_then(|c| c.get("messages")).and_then(Value::as_array).map(|v| v.len()).unwrap_or(0),
            )
          }
          _ => return,
        };
        let in_mem_avail = st.older.get(&key).map(|v| v.len()).unwrap_or(0) + snap_len;
        let cur_limit = st.older_limit.get(&key).copied().unwrap_or(20).max(20);
        let before = st
          .older_cursor
          .get(&key)
          .copied()
          .or_else(|| snap.get("historyStarts").and_then(|h| h.get(&owner)).and_then(Value::as_u64).map(|x| x as usize))
          .unwrap_or(0);
        (key, owner, before, in_mem_avail, cur_limit)
      };
      // V1.1.19（第 14 项）：内存里已有更早消息时直接再展开 20 条，不必回后端。
      if in_mem_avail > cur_limit {
        let next_limit = (cur_limit + 20).min(in_mem_avail);
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.older_limit.insert(key, next_limit);
        drop(st);
        refresh_now(&ctx);
        return;
      }
      if cursor == 0 {
        return;
      }
      {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.older_done.contains(&key) {
          return;
        }
      }
      let key2 = key.clone();
      run_cmd(&ctx, "load_chat_history", json!({ "owner": owner, "before": cursor }), move |ctx, res| {
        match res {
          Ok(v) => {
            let page: Vec<Value> = v.as_array().cloned().unwrap_or_default();
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            let entry = st.older.entry(key2.clone()).or_default();
            let mut merged = page.clone();
            merged.append(entry);
            *entry = merged;
            // 新拉到的一页同样只多展开 20 条
            let cur = st.older_limit.get(&key2).copied().unwrap_or(20).max(20);
            st.older_limit.insert(key2.clone(), cur + 20);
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
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
      ctx.state.lock().unwrap_or_else(|e| e.into_inner()).quotes[s_idx] = None;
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
      run_cmd(&ctx2, "pick_local_attachment_files", json!({ "max_count": 6 }), move |ctx, res| {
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
                if size > 50 * 1024 * 1024 {
                  toast_on_ui(ctx, &format!("「{name}」超过 50MB，已跳过"));
                  continue;
                }
                let b64 = item.get("dataBase64").and_then(Value::as_str).unwrap_or("").to_string();
                if b64.is_empty() {
                  toast_on_ui(ctx, &format!("读取文件「{name}」失败"));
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
              // IX-22：先挂「读取中…」占位，逐帧读取（每读完一个基于最新草稿合并，防并发覆盖）
              let max_take = pending.len().min(6usize.saturating_sub({
                let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                st.attachments[s_idx].iter().filter(|a| a.kind != "reading").count()
              }));
              let mut placeholders: Vec<String> = Vec::new();
              {
                let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                for a in pending.iter().take(max_take) {
                  st.att_seq += 1;
                  let pid = format!("rd-{}", st.att_seq);
                  placeholders.push(pid.clone());
                  st.attachments[s_idx].push(PendingAtt {
                    id: pid,
                    name: a.name.clone(),
                    mime: String::new(),
                    size: a.size,
                    data_base64: String::new(),
                    kind: "reading".to_string(),
                  });
                }
                if pending.len() > max_take && pending.len() > 0 {
                  toast_on_ui(ctx, "最多附加 6 个文件");
                }
              }
              refresh_now(ctx);
              let ctx3 = Arc::clone(ctx);
              ctx.rt.spawn(async move {
                for (i, a) in pending.into_iter().take(max_take).enumerate() {
                  tokio::time::sleep(Duration::from_millis(8)).await;
                  let ctx4 = Arc::clone(&ctx3);
                  let ph = placeholders[i].clone();
                  let _ = slint::invoke_from_event_loop(move || {
                    {
                      let mut st = ctx4.state.lock().unwrap_or_else(|e| e.into_inner());
                      if let Some(pos) = st.attachments[s_idx].iter().position(|x| x.id == ph) {
                        st.attachments[s_idx].remove(pos);
                      }
                      if st.attachments[s_idx].len() < 6 && !st.attachments[s_idx].iter().any(|x| x.name == a.name && x.size == a.size && x.kind != "reading") {
                        st.att_seq += 1;
                        let mut real = a;
                        real.id = format!("att-{}", st.att_seq);
                        st.attachments[s_idx].push(real);
                      }
                    }
                    refresh_now(&ctx4);
                    // 全部读取完成且有待发送文本 → 自动继续发送
                    let ready = {
                      let mut st = ctx4.state.lock().unwrap_or_else(|e| e.into_inner());
                      let still = st.attachments[s_idx].iter().any(|x| x.kind == "reading");
                      if !still {
                        st.pending_send[s_idx].take()
                      } else {
                        None
                      }
                    };
                    if let Some(t) = ready {
                      send_message(&ctx4, s_idx, &t);
                    }
                  });
                }
              });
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
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
      click_log("dlg-cancel", "");
      let mut dlg_kind_closed: i32 = 0;
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.menu.kind = 0;
        if st.dlg.kind == 9 {
          st.cache_preview_text.clear();
          st.cache_preview_img_path = None;
          st.cache_preview_file.clear();
        }
        dlg_kind_closed = st.dlg.kind;
        st.dlg = DialogState::default();
        st.dlg_action = DlgAction::None;
      }
      if dlg_kind_closed == 9 || dlg_kind_closed == 14 {
        // V1.1.16（第 6 项）：关掉缓存弹窗立刻释放缩略图与原图预览
        release_cache_modal_caches(&ctx);
      }
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_dlg_input_edited(move |text| {
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.dlg.input = text.to_string();
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_dlg_ok(move |input| {
      click_log("dlg-ok", &input.to_string());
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
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      if let Some(agent_key) = st.avatar_ctx.clone() {
        st.prefs.cue_avatars.insert(agent_key, pref_id);
        st.prefs_dirty = true;
      }
      st.dlg = DialogState::default();
      drop(st);
      ctx.state.lock().unwrap_or_else(|e| e.into_inner()).persist(&ctx.app_data_dir);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_picker_reset(move || {
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      if let Some(agent_key) = st.avatar_ctx.clone() {
        st.prefs.cue_avatars.remove(&agent_key);
        st.prefs_dirty = true;
      }
      st.dlg = DialogState::default();
      drop(st);
      ctx.state.lock().unwrap_or_else(|e| e.into_inner()).persist(&ctx.app_data_dir);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_picker_custom(move || {
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
    // V1.1.10：邮箱「+ 添加邮箱」统一打开与 AI 平台完全相同的 AccountModal（kind 10）
    ui.on_mail_acc_add(move || {
      open_account_form(&ctx, "add", "outlook", "");
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_acc_edit_proxy(move |idx| {
      let i = idx.max(0) as usize;
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      let Some(a) = st.mail_accounts.get(i).cloned() else { return };
      st.mail_form_open = true;
      st.mail_form_mode = "proxy".into();
      st.mail_form_id = a.id.clone();
      st.mail_form_proxy = a.proxy_url.clone();
      st.mail_form_proxy_mode = "manual".into();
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
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.mail_accounts.get(i).map(|a| a.email.clone()).unwrap_or_default()
      };
      if email.is_empty() {
        return;
      }
      let id = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).mail_accounts[i].id.clone();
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
      let acc = { ctx.state.lock().unwrap_or_else(|e| e.into_inner()).mail_accounts.get(i).cloned() };
      let Some(acc) = acc else { return };
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.mail_status = format!("正在测试 {} 的连接…", acc.email);
        st.mail_busy = true;
      }
      refresh_now(&ctx);
      let ctx2 = Arc::clone(&ctx);
      ctx.rt.spawn(async move {
        let res = alan_core::mailbox::test_imap(&acc).await;
        let _ = slint::invoke_from_event_loop(move || {
          {
            let mut st = ctx2.state.lock().unwrap_or_else(|e| e.into_inner());
            st.mail_busy = false;
            match res {
              Ok(()) => {
                st.mail_status = format!("{} 连接测试成功 ✓", acc.email);
                if let Some(a) = st.mail_accounts.iter_mut().find(|a| a.id == acc.id) {
                  a.connected = true;
                  a.last_error.clear();
                }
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
    ui.on_mail_filter_set(move |v| {
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.mail_filter = match v.as_str() {
          "code" => "code".to_string(),
          "sent" => "sent".to_string(),
          "unread" => "unread".to_string(),
          _ => "inbox".to_string(),
        };
      }
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_search_edited(move |t| {
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.mail_search = t.to_string();
      drop(st);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_open(move |idx| {
      let i = idx.max(0) as usize;
      let (acc_id, uid, was_unread) = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let view = mail_filtered(&st);
        let Some(si) = view.get(i).copied() else { return };
        let Some(m) = st.mail_summaries.get(si) else { return };
        (st.mail_active.clone(), m.uid, m.unread && m.folder != "sent")
      };
      if acc_id.is_empty() {
        return;
      }
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.mail_selected = uid;
        // V1.1.21（第 3 项）：展开查看即彻底标记已读 —— 本地缓存 + 本地已读 UID（防同步覆盖回未读）+ 账号未读数。
        st.mail_summaries = mailbox::mark_read(&acc_id, uid);
        st.mail_accounts = mailbox::load_accounts();
      }
      refresh_now(&ctx);
      // 尽量把已读状态同步到服务端（后台执行，失败只记日志，绝不阻断 UI）。
      if was_unread {
        let acc_id_bg = acc_id.clone();
        ctx.rt.spawn(async move {
          mailbox::mark_read_remote(&acc_id_bg, uid).await;
        });
      }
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
    // V1.1.14：MailPage 顶部报错条「复制报错」
    let ctx = Arc::clone(ctx);
    ui.on_mail_copy_error(move |text| {
      let t = if text.trim().is_empty() {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.mail_accounts
          .iter()
          .find(|a| a.id == st.mail_active)
          .map(|a| a.last_error.clone())
          .unwrap_or_default()
      } else {
        text.to_string()
      };
      if t.trim().is_empty() {
        return;
      }
      copy_text(&t);
      toast(&ctx, "已复制报错信息");
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_polling_toggled(move |on| {
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.mail_notify = on;
        st.prefs_dirty = true;
      }
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_body_close(move || {
      ctx.state.lock().unwrap_or_else(|e| e.into_inner()).mail_selected = 0;
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_compose_open_new(move || {
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.mail_compose_open = true;
      st.mail_compose_to.clear();
      st.mail_compose_subject.clear();
      st.mail_compose_body.clear();
      st.mail_compose_status.clear();
      st.mail_compose_parent.clear();
      st.mail_compose_busy = false;
      st.mail_compose_atts.clear();
      drop(st);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_compose_open_reply(move || {
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      let sel = st.mail_summaries.iter().find(|m| m.uid == st.mail_selected).cloned();
      let Some(m) = sel else { return };
      st.mail_compose_open = true;
      st.mail_compose_to = m.from_addr.clone();
      st.mail_compose_subject = if m.subject.to_lowercase().starts_with("re:") { m.subject.clone() } else { format!("Re: {}", m.subject) };
      st.mail_compose_body.clear();
      st.mail_compose_status.clear();
      st.mail_compose_parent = m.message_id.clone();
      st.mail_compose_busy = false;
      st.mail_compose_atts.clear();
      drop(st);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_compose_close(move || {
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.mail_compose_open = false;
      st.mail_compose_atts.clear();
      drop(st);
      refresh_now(&ctx);
    });
  }
  {
    // V1.1.18（C10）：邮箱左下角「+」→ 文件选择器；选中文件变为可移除的附件标签，随 OWA CreateItem 发出
    let ctx = Arc::clone(ctx);
    ui.on_mail_pick_attachment(move || {
      let picked = crate::win32_frame::pick_file_path(
        "选择要添加的邮件附件",
        &[
          ("所有文件", "*.*"),
          ("图片", "*.png;*.jpg;*.jpeg;*.gif;*.webp;*.bmp"),
          ("文档", "*.pdf;*.doc;*.docx;*.xls;*.xlsx;*.ppt;*.pptx;*.txt;*.md;*.csv"),
        ],
      );
      let Some(path) = picked else { return };
      let (read_atts, skipped) = read_files_as_attachments(vec![PathBuf::from(path)]);
      let Some(mut a) = read_atts.into_iter().next() else {
        toast(&ctx, skipped.first().map(|s| s.as_str()).unwrap_or("读取附件失败"));
        return;
      };
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      if st.mail_compose_atts.len() >= 8 {
        drop(st);
        toast(&ctx, "最多添加 8 个附件");
        return;
      }
      a.id = format!("matt-{}-{}", now_ms(), st.mail_compose_atts.len());
      st.mail_compose_atts.push(a);
      if !st.mail_compose_open {
        st.mail_compose_open = true;
        st.mail_compose_status.clear();
        st.mail_compose_busy = false;
        let sel = st
          .mail_summaries
          .iter()
          .find(|m| m.uid == st.mail_selected && st.mail_selected > 0)
          .cloned();
        if let Some(m) = sel {
          st.mail_compose_to = m.from_addr.clone();
          st.mail_compose_subject = if m.subject.to_lowercase().starts_with("re:") {
            m.subject.clone()
          } else {
            format!("Re: {}", m.subject)
          };
          st.mail_compose_body.clear();
          st.mail_compose_parent = m.message_id.clone();
        } else {
          st.mail_compose_to.clear();
          st.mail_compose_subject.clear();
          st.mail_compose_body.clear();
          st.mail_compose_parent.clear();
        }
      }
      drop(st);
      if let Some(s) = skipped.first() {
        toast(&ctx, s);
      }
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_compose_remove_att(move |id| {
      let id = id.to_string();
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.mail_compose_atts.retain(|a| a.id != id);
      drop(st);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_compose_field(move |field, value| {
      let f = field.to_string();
      let v = value.to_string();
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
      let (acc_id, to, subject, body, parent, atts) = {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.mail_compose_busy {
          return;
        }
        st.mail_compose_busy = true;
        st.mail_compose_status = "正在发送…".to_string();
        drop(st);
        refresh_now(&ctx);
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let atts: Vec<mailbox::MailAttachmentInput> = st
          .mail_compose_atts
          .iter()
          .map(|a| mailbox::MailAttachmentInput {
            name: a.name.clone(),
            mime_type: a.mime.split(",inline").next().unwrap_or(&a.mime).to_string(),
            data_base64: a.data_base64.clone(),
          })
          .collect();
        (
          st.mail_active.clone(),
          st.mail_compose_to.clone(),
          st.mail_compose_subject.clone(),
          st.mail_compose_body.clone(),
          st.mail_compose_parent.clone(),
          atts,
        )
      };
      let ctx2 = Arc::clone(&ctx);
      ctx.rt.spawn(async move {
        let res = mailbox::send_mail(&acc_id, &to, &subject, &body, if parent.is_empty() { None } else { Some(parent.as_str()) }, &atts).await;
        let _ = slint::invoke_from_event_loop(move || {
          let mut st = ctx2.state.lock().unwrap_or_else(|e| e.into_inner());
          st.mail_compose_busy = false;
          match res {
            Ok(()) => {
              st.mail_compose_open = false;
              st.mail_compose_status.clear();
              st.mail_compose_atts.clear();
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
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      match f.as_str() {
        "email" => st.mail_form_email = v,
        "alias" => st.mail_form_alias = v,
        "proxy" => st.mail_form_proxy = v,
        "client-id" => st.mail_form_client_id = v,
        "client-secret" => st.mail_form_client_secret = v,
        "secret" => st.mail_form_secret = v,
        "imap-host" => st.mail_form_imap_host = v,
        "imap-port" => st.mail_form_imap_port = v,
        "smtp-host" => st.mail_form_smtp_host = v,
        "smtp-port" => st.mail_form_smtp_port = v,
        // V1.1.8：代理方式（pool/direct/manual）+ 代理池 + 节点 + 搜索 + 时区 + 语言 + 浏览器环境
        "proxy-mode" => {
          st.mail_form_proxy_mode = v;
          st.mail_form_status.clear();
        }
        "pool-id" => {
          let next = if st.mail_form_pool_id == v { String::new() } else { v };
          if st.mail_form_pool_id != next {
            st.mail_form_pool_node.clear();
            st.mail_form_node_query.clear();
          }
          st.mail_form_pool_id = next;
          st.mail_form_status.clear();
        }
        "node-query" => st.mail_form_node_query = v,
        "pool-node" => st.mail_form_pool_node = v,
        "tz-mode" => {
          st.mail_form_tz_mode = v;
          if st.mail_form_tz_mode == "manual" && st.mail_form_tz.trim().is_empty() {
            st.mail_form_tz = "Asia/Shanghai".into();
          }
        }
        "tz" => st.mail_form_tz = v,
        "lang" => st.mail_form_lang = v,
        "env" => st.mail_form_env = v,
        _ => {}
      }
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_form_set_provider(move |p| {
      ctx.state.lock().unwrap_or_else(|e| e.into_inner()).mail_form_provider = p.to_string();
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_form_submit(move |action| {
      let act = action.to_string();
      let info = {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
          st.mail_form_imap_host.clone(),
          st.mail_form_imap_port.clone(),
          st.mail_form_smtp_host.clone(),
          st.mail_form_smtp_port.clone(),
          st.mail_form_proxy_mode.clone(),
          st.mail_form_pool_id.clone(),
          st.mail_form_pool_node.clone(),
          st.mail_form_tz_mode.clone(),
          st.mail_form_tz.clone(),
          st.mail_form_lang.clone(),
          st.mail_form_env.clone(),
        )
      };
      let (
        mode,
        id,
        provider,
        email,
        alias,
        proxy,
        cid,
        csec,
        secret,
        imap_host,
        imap_port,
        smtp_host,
        smtp_port,
        proxy_mode,
        pool_id,
        pool_node,
        tz_mode,
        tz,
        lang,
        env,
      ) = info;
      // V1.1.8：时区 / 语言 / 浏览器环境 偏好落库（不改 OAuth2 / IMAP / SMTP 逻辑）
      let tz_final = if tz_mode == "manual" { tz.clone() } else { String::new() };
      if mode == "proxy" {
        // 编辑代理浮层：按填写的地址判断 manual / direct
        let eff_mode = if proxy.trim().is_empty() { "direct" } else { "manual" };
        match mailbox::set_account_proxy(&id, &proxy) {
          Ok(()) => {
            let _ = mailbox::set_account_prefs(&id, eff_mode, "", "", &tz_final, &lang, &env);
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            st.mail_form_open = false;
            drop(st);
            mail_set_accounts_refresh(&ctx);
            refresh_now(&ctx);
            toast(&ctx, "代理已保存");
          }
          Err(e) => {
            ctx.state.lock().unwrap_or_else(|e| e.into_inner()).mail_form_status = e;
            refresh_now(&ctx);
          }
        }
        return;
      }
      // 代理方式 → mailbox 的独立代理 URL：pool 需要把所选池节点解析成手工代理 URL（解析失败给出明确提示）
      let proxy_eff = match proxy_mode.as_str() {
        "pool" => {
          let snap = ctx
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .snapshot
            .clone()
            .unwrap_or(Value::Null);
          if pool_id.trim().is_empty() {
            Err("代理池模式请先选择一个代理池".to_string())
          } else {
            resolve_mail_pool_proxy(&snap, &pool_id, &pool_node, &email)
          }
        }
        "manual" => Ok(proxy.clone()),
        _ => Ok(String::new()),
      };
      let proxy_eff = match proxy_eff {
        Ok(p) => p,
        Err(e) => {
          ctx.state.lock().unwrap_or_else(|e| e.into_inner()).mail_form_status = e;
          refresh_now(&ctx);
          return;
        }
      };
      let proxy_mode_eff = if proxy_mode == "pool" { "pool" } else if proxy_eff.is_empty() { "direct" } else { "manual" };
      if act == "save" {
        match mailbox::add_account(&provider, &email, &alias, &proxy_eff, "oauth", &cid, &csec) {
          Ok(acc) => {
            let _ = mailbox::set_account_prefs(&acc.id, proxy_mode_eff, &pool_id, &pool_node, &tz_final, &lang, &env);
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
            ctx.state.lock().unwrap_or_else(|e| e.into_inner()).mail_form_status = e;
            refresh_now(&ctx);
          }
        }
        return;
      }
      // oauth / password：先创建账号（如尚未创建）
      let acc = if id.is_empty() {
        let created = if provider == "custom" {
          let ip: u16 = imap_port.trim().parse::<u16>().unwrap_or(993);
          let sp: u16 = smtp_port.trim().parse::<u16>().unwrap_or(465);
          mailbox::add_custom_account(&email, &alias, &proxy_eff, &imap_host, ip, &smtp_host, sp)
        } else {
          mailbox::add_account(&provider, &email, &alias, &proxy_eff, if act == "password" { "password" } else { "oauth" }, &cid, &csec)
        };
        match created {
          Ok(a) => {
            let _ = mailbox::set_account_prefs(&a.id, proxy_mode_eff, &pool_id, &pool_node, &tz_final, &lang, &env);
            a
          }
          Err(e) => {
            ctx.state.lock().unwrap_or_else(|e| e.into_inner()).mail_form_status = e;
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
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
              let mut st = ctx2.state.lock().unwrap_or_else(|e| e.into_inner());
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
            let mut st = ctx2.state.lock().unwrap_or_else(|e| e.into_inner());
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

  // ===== V1.1.8：邮箱舞台底部快速发信栏 =====
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_quick_field(move |t| {
      ctx.state.lock().unwrap_or_else(|e| e.into_inner()).mail_quick_draft = t.to_string();
      // V1.1.18（第 7 项）：立刻回写 App.mail-quick-text，placeholder 绑定同一来源绝不再与输入文字重合
      let tv = t.clone();
      UI.with(|c| {
        if let Some(ui) = c.borrow().as_ref().and_then(|h| h.ui.upgrade()) {
          ui.global::<App>().set_mail_quick_text(tv);
        }
      });
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mail_quick_send(move || {
      let (draft, acc_id, to, subject, parent, compose_open) = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let draft = st.mail_quick_draft.trim().to_string();
        if draft.is_empty() || st.mail_compose_busy {
          return;
        }
        let acc_id = st.mail_active.clone();
        if acc_id.is_empty() {
          return;
        }
        if st.mail_compose_open {
          (draft, acc_id, st.mail_compose_to.clone(), st.mail_compose_subject.clone(), st.mail_compose_parent.clone(), true)
        } else if st.mail_selected > 0 {
          if let Some(m) = st.mail_summaries.iter().find(|m| m.uid == st.mail_selected) {
            let subj = if m.subject.to_lowercase().starts_with("re:") { m.subject.clone() } else { format!("Re: {}", m.subject) };
            (draft.clone(), acc_id, m.from_addr.clone(), subj, m.message_id.clone(), false)
          } else {
            (draft.clone(), acc_id, String::new(), String::new(), String::new(), false)
          }
        } else {
          (draft, acc_id, String::new(), String::new(), String::new(), false)
        }
      };
      if to.trim().is_empty() || subject.trim().is_empty() {
        // 信息不全：打开写信浮层并带入已写正文，避免发往空收件人
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.mail_compose_open = true;
        if !to.trim().is_empty() {
          st.mail_compose_to = to;
        }
        if !subject.trim().is_empty() {
          st.mail_compose_subject = subject;
        }
        if st.mail_compose_body.trim().is_empty() {
          st.mail_compose_body = draft.clone();
        }
        st.mail_compose_parent = parent;
        st.mail_compose_status.clear();
        st.mail_quick_draft.clear();
        drop(st);
        refresh_now(&ctx);
        return;
      }
      let body = if compose_open {
        ctx.state.lock().unwrap_or_else(|e| e.into_inner()).mail_compose_body.clone()
      } else {
        draft.clone()
      };
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.mail_compose_busy = true;
        st.mail_compose_status = "正在通过独立代理 SMTP 发送…".to_string();
      }
      refresh_now(&ctx);
      let ctx2 = Arc::clone(&ctx);
      ctx.rt.spawn(async move {
        // V1.1.18（C10）：快速输入框发送时，若写信弹窗开着也带上已选附件
        let atts: Vec<mailbox::MailAttachmentInput> = {
          let st = ctx2.state.lock().unwrap_or_else(|e| e.into_inner());
          if compose_open {
            st.mail_compose_atts
              .iter()
              .map(|a| mailbox::MailAttachmentInput {
                name: a.name.clone(),
                mime_type: a.mime.split(",inline").next().unwrap_or(&a.mime).to_string(),
                data_base64: a.data_base64.clone(),
              })
              .collect()
          } else {
            Vec::new()
          }
        };
        let res = mailbox::send_mail(&acc_id, &to, &subject, &body, if parent.is_empty() { None } else { Some(parent.as_str()) }, &atts).await;
        let _ = slint::invoke_from_event_loop(move || {
          let mut st = ctx2.state.lock().unwrap_or_else(|e| e.into_inner());
          st.mail_compose_busy = false;
          match res {
            Ok(()) => {
              st.mail_quick_draft.clear();
              st.mail_compose_open = false;
              st.mail_compose_status.clear();
              st.mail_status = "邮件已发送".to_string();
              drop(st);
              toast(&ctx2, "邮件已发送");
              handle_mail_refresh(&ctx2, false);
            }
            Err(e) => {
              st.mail_compose_status = format!("发送失败：{}", e.chars().take(120).collect::<String>());
              st.mail_status = st.mail_compose_status.clone();
              drop(st);
            }
          }
          refresh_now(&ctx2);
        });
      });
    });
  }

  // ===================== V1.1 新增回调 =====================
  {
    let ctx = Arc::clone(ctx);
    ui.on_split_confirm(move || {
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let mode = st.layout_mode;
        let mut order: Vec<usize> = st.split_sel_order.iter().copied().filter(|&i| st.split_selected[i] && st.slots[i].is_some()).collect();
        if order.is_empty() {
          order = (0..4).filter(|&i| st.split_selected[i] && st.slots[i].is_some()).collect();
          order.sort();
        }
        if mode == 4 && order.len() == 1 {
          let k = st.slots[order[0]].clone();
          st.slots = [k, None, None, None];
          st.layout_mode = 1;
          st.active_slot = 0;
        } else if mode == 4 && order.len() == 2 {
          let k0 = st.slots[order[0]].clone();
          let k1 = st.slots[order[1]].clone();
          st.slots = [k0, k1, None, None];
          st.layout_mode = 2;
          st.active_slot = 0;
        } else if mode == 2 && order.len() == 1 {
          let k = st.slots[order[0]].clone();
          st.slots = [k, None, None, None];
          st.layout_mode = 1;
          st.active_slot = 0;
        } else {
          return;
        }
        st.split_selected = [false; 4];
        st.split_sel_order.clear();
        st.prefs_dirty = true;
      }
      refresh_now(&ctx);
      // V1.1.20（第 10b 项）：4→2 / 4→1 / 2→1 转入后归还工作集 + 记账
      trim_working_set();
      mem_ledger(&ctx, "split-confirm");
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_slot_pick(move |slot| {
      let s = slot.clamp(0, 3) as usize;
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let mode = st.layout_mode;
        if mode <= 1 || st.slots[s].is_none() {
          return;
        }
        if st.split_selected[s] {
          st.split_selected[s] = false;
          st.split_sel_order.retain(|&i| i != s);
        } else if mode == 2 {
          // 2 分屏单选：新选替换旧选
          st.split_selected = [false; 4];
          st.split_sel_order.clear();
          st.split_selected[s] = true;
          st.split_sel_order.push(s);
        } else {
          // 4 分屏最多 2 格，先进先出
          st.split_selected[s] = true;
          st.split_sel_order.retain(|&i| i != s);
          st.split_sel_order.push(s);
          while st.split_sel_order.len() > 2 {
            let old_i = st.split_sel_order.remove(0);
            st.split_selected[old_i] = false;
          }
        }
      }
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_slot_drop(move |slot, data| {
      apply_slot_drop(&ctx, slot.clamp(0, 3) as usize, &data.to_string());
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_split_picker_open(move |slot| {
      let s = slot.clamp(0, 3) as usize;
      let items: Vec<DlgItem> = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(snap) = st.snapshot.as_ref() else { return };
        let mut out: Vec<DlgItem> = Vec::new();
        if let Some(accounts) = snap.get("accounts").and_then(Value::as_array) {
          for acc in accounts {
            let pid = jstr(acc, "providerId");
            let uuid = jstr(acc, "uuid");
            let key = account_key(pid, uuid);
            let mut sub = provider_short(snap, pid);
            for (i, slotk) in st.slots.iter().enumerate() {
              if slotk.as_deref() == Some(key.as_str()) {
                sub = format!("{} · 已在第 {} 格", sub, i + 1);
              }
            }
            out.push(DlgItem {
              id: SharedString::from(key),
              label: SharedString::from(alias_of(acc)),
              sub: SharedString::from(sub),
              glyph: SharedString::default(),
              color: avatar_color(pid),
              removable: false,
              checked: false,
              danger: false,
              collapsed: false,
            });
          }
        }
        if let Some(groups) = snap.get("groupChats").and_then(Value::as_array) {
          for grp in groups {
            let gid = jstr(grp, "id");
            let name = {
              let n = jstr(grp, "name");
              if n.is_empty() { "群聊".to_string() } else { n.to_string() }
            };
            let key = group_key(gid);
            let mut sub = "群聊".to_string();
            for (i, slotk) in st.slots.iter().enumerate() {
              if slotk.as_deref() == Some(key.as_str()) {
                sub = format!("群聊 · 已在第 {} 格", i + 1);
              }
            }
            out.push(DlgItem {
              id: SharedString::from(key),
              label: SharedString::from(name),
              sub: SharedString::from(sub),
              glyph: SharedString::default(),
              color: group_color(gid),
              removable: false,
              checked: false,
              danger: false,
              collapsed: false,
            });
          }
        }
        out
      };
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.dlg = DialogState {
        kind: 3,
        title: format!("第 {} 格 · 选择账号或群聊", s + 1),
        hint: "点选一个账号 / 群聊放入当前分屏格".into(),
        items,
        ..Default::default()
      };
      st.dlg_action = DlgAction::SplitPicker(s);
      drop(st);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_row_op(move |key, kind, op| {
      let key_s = key.to_string();
      let op_s = op.to_string();
      if kind == 6 {
        // V1.1.11：邮箱行悬停操作胶囊（与 AI 账号完全一致：打开协议 / 打开网页指纹浏览器 / 置顶 / 删除）
        let (k, mid, _) = split_slot_key(&key_s);
        if k != 'm' {
          return;
        }
        match op_s.as_str() {
          "proto" => {
            let slot = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).active_slot.clamp(0, 3) as usize;
            ctx
              .state
              .lock()
              .unwrap_or_else(|e| e.into_inner())
              .mail_modes
              .insert(mid.clone(), "协议".to_string());
            open_key_in_slot(&ctx, slot, &key_s);
          }
          "web" => {
            let slot = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).active_slot.clamp(0, 3) as usize;
            ctx
              .state
              .lock()
              .unwrap_or_else(|e| e.into_inner())
              .mail_modes
              .insert(mid.clone(), "网页".to_string());
            open_key_in_slot(&ctx, slot, &key_s);
            launch_mail_web_login(&ctx, &mid);
          }
          "pin" => {
            {
              let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
              if let Some(pos) = st.prefs.pinned.iter().position(|x| x == &key_s) {
                st.prefs.pinned.remove(pos);
              } else {
                st.prefs.pinned.push(key_s.clone());
              }
              st.prefs_dirty = true;
            }
            refresh_now(&ctx);
          }
          "del" => {
            let label = ctx
              .state
              .lock()
              .unwrap_or_else(|e| e.into_inner())
              .mail_accounts
              .iter()
              .find(|a| a.id == mid)
              .map(|a| if a.alias.trim().is_empty() { a.email.clone() } else { a.alias.clone() })
              .unwrap_or_default();
            open_confirm(
              &ctx,
              "移除该账号",
              &format!("确定移除邮箱「{label}」吗？会关闭它的独立指纹浏览器窗口，并清除本机登录态与邮件缓存（不会删除远端邮箱账号）。"),
              "移除",
              true,
              DlgAction::MailDelete(mid),
            );
          }
          _ => {}
        }
        return;
      }
      if kind == 1 {
        let (k, pid, uuid) = split_slot_key(&key_s);
        if k != 'a' {
          return;
        }
        match op_s.as_str() {
          "proto" => {
            // V1.1.8：点绿色协议图标 = 切入右侧当前槽位 + 强制切到 protocol 视图
            // （网页账号先切回浅量协议模式，再打开；原生协议账号 open_key_in_slot 即协议舞台）
            let slot = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).active_slot.clamp(0, 3) as usize;
            let already_native = {
              let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
              let platform = st.snapshot.as_ref().map(|sn| jstr(sn, "platform").to_string()).unwrap_or_default();
              st.snapshot
                .as_ref()
                .and_then(|sn| snap_account(sn, &pid, &uuid))
                .map(|acc| uses_native_direct_stage(acc, &platform))
                .unwrap_or(false)
            };
            if !already_native {
              run_cmd_snapshot(&ctx, "set_account_lightweight_chat", json!({ "providerId": pid, "uuid": uuid, "enabled": true }));
              {
                let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                st.slot_hint[slot] = None;
              }
            }
            open_key_in_slot(&ctx, slot, &key_s);
          }
          "web" => {
            let slot = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).active_slot.clamp(0, 3) as usize;
            start_fp_launch(&ctx, slot, &pid, &uuid);
          }
          "pin" => {
            {
              let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
              if let Some(pos) = st.prefs.pinned.iter().position(|x| x == &key_s) {
                st.prefs.pinned.remove(pos);
              } else {
                st.prefs.pinned.push(key_s.clone());
              }
              st.prefs_dirty = true;
            }
            refresh_now(&ctx);
          }
          "del" => {
            open_confirm(
              &ctx,
              "移除该账号",
              &format!("确定移除账号「{key_s}」吗？会同时清除该账号的登录态与配置（不会删除远端网站账号）。"),
              "移除",
              true,
              DlgAction::RemoveAccount(pid, uuid),
            );
          }
          _ => {}
        }
      } else if op_s == "pin" {
        {
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          if let Some(pos) = st.prefs.pinned.iter().position(|x| x == &key_s) {
            st.prefs.pinned.remove(pos);
          } else {
            st.prefs.pinned.push(key_s.clone());
          }
          st.prefs_dirty = true;
        }
        refresh_now(&ctx);
      } else if op_s == "hide" && (kind == 2 || kind == 3) {
        // IX-02 消息视图「移出消息列表」：写入 hiddenConversations（key → 隐藏时最新 ts；有新消息自动复现）
        let conv_key = conv_key_of_slot_key(&key_s);
        let last_ts = {
          let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          st.snapshot.as_ref().map(|snap| conv_last_ts(snap, &conv_key)).unwrap_or(0)
        };
        {
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          st.prefs.hidden_convs.insert(conv_key, last_ts.max(1));
          st.prefs_dirty = true;
        }
        ctx.state.lock().unwrap_or_else(|e| e.into_inner()).persist(&ctx.app_data_dir);
        refresh_now(&ctx);
      }
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_sidebar_go_contacts(move || {
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.rail = 1;
        st.prefs.sidebar_mode = Some("contacts".into());
        st.prefs_dirty = true;
      }
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_stage_add_account(move |x, y| {
      open_quick_add_menu(&ctx, x, y);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_stage_new_group(move || {
      handle_menu_item(&ctx, "qa:new-group");
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_setup_close(move || {
      click_log("setup-close", "");
      // V1.1.18（A2）：关闭设置 / 同步页时立即取消未完成的测速并杀光临时 sing-box.exe。
      cancel_proxy_pool_tests(&ctx);
      let ui_now = UI.with(|c| c.borrow().as_ref().and_then(|h| h.ui.upgrade()));
      let size_before = ui_now.as_ref().map(|u| u.window().size());
      let was_maximized = ui_now.as_ref().map(|u| u.window().is_maximized()).unwrap_or(false);
      let next_rail = {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.menu.kind = 0; // V1.1.6：关闭设置同步关菜单
        st.rail = st.prev_rail.clamp(0, 1);
        st.rail
      };
      // V1.1.7：与 on_rail_clicked 一致，直接同步 ui.rail-index（不再只靠 refresh 里的回写）
      if let Some(ui) = ui_now.as_ref() {
        ui.set_rail_index(next_rail);
      }
      refresh_now(&ctx);
      if let (Some(ui), Some(b)) = (ui_now.as_ref(), size_before) {
        if !was_maximized {
          schedule_window_size_restore(ui, b);
        }
      }
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_setup_section_clicked(move |id| {
      let prev_section = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.setup_section.clone()
      };
      // V1.1.18（A2）：离开代理池栏目 → 立即取消未完成的测速。
      if prev_section == "pool" && id.as_str() != "pool" {
        cancel_proxy_pool_tests(&ctx);
      }
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.setup_section = id.to_string();
        // V1.1.8：切 tab 立即清空左下角残留提示
        st.setup_status.clear();
        st.setup_status_at = None;
      }
      if id.as_str() == "kernel" {
        load_kernel_extra(&ctx);
      }
      // V1.1.9：进入「手机指纹内核」自动读取当前预设（3 张卡直接有数据）
      if id.as_str() == "mobile" {
        let has_list = {
          let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          st.setup_inputs.contains_key("mob_presets_list")
        };
        if !has_list {
          handle_setup_action(&ctx, "mob_load", "");
        }
      }
      // V1.1.9：进入「协议缓存」自动拉一次文件列表（内嵌面板直接有内容）
      if id.as_str() == "cache" {
        let ctx2 = Arc::clone(&ctx);
        run_cmd(&ctx2, "list_media_cache_files", json!({}), move |ctx, res| {
          if let Ok(v) = res {
            let arr = v.as_array().cloned().unwrap_or_default();
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            st.cache_files = arr;
            drop(st);
            refresh_now(ctx);
          }
        });
      }
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_setup_card_toggle(move |id| {
      let k = id.to_string();
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        // V1.1.12（第 8 项）：设置页（rail == 3）默认全部收起，记录手动展开的 id；同步页照旧记录手动收起。
        // V1.1.16（第 2 项）：同步页（rail == 2）与设置页一样默认收起，也必须能点开/收起这 3 个折叠栏
        // （Google Drive 同步 / 本地备份与导出 / 允许补回本机已删内容），否则永远锁死在「已收起」。
        if st.rail == 2 || st.rail == 3 {
          if !st.setup_expanded.remove(&k) {
            st.setup_expanded.insert(k);
          }
        } else if !st.setup_collapsed.remove(&k) {
          st.setup_collapsed.insert(k);
        }
      }
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_web_edit(move |slot| {
      let key = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.slots[slot.clamp(0, 3) as usize].clone().unwrap_or_default()
      };
      if key.starts_with("a:") {
        handle_menu_item(&ctx, &format!("acct:edit:{key}"));
        refresh_now(&ctx);
      }
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_web_copy_fp(move |slot| {
      let fp = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let key = st.slots[slot.clamp(0, 3) as usize].clone().unwrap_or_default();
        let (kind, pid, uuid) = split_slot_key(&key);
        if kind != 'a' {
          String::new()
        } else {
          st.fp_states
            .get(&uuid)
            .map(|v| {
              let seed = v.get("seed").and_then(Value::as_u64).unwrap_or(0);
              if seed > 0 { format!("FP #{seed}") } else { String::new() }
            })
            .unwrap_or_default()
        }
      };
      if fp.is_empty() {
        toast(&ctx, "该账号还没有生成指纹种子（打开一次指纹窗口后再复制）");
      } else {
        copy_text(&fp);
        toast(&ctx, &format!("已复制 {fp}"));
      }
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_dlg_pick(move |id| {
      handle_dlg_item_action(&ctx, &id.to_string(), "pick");
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_sidebar_resized(move |w| {
      let ww = w.clamp(120.0, 420.0);
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.prefs.sidebar_width = Some(ww);
        st.prefs_dirty = true;
      }
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_dock_click(move |id| {
      let id_s = id.to_string();
      match id_s.as_str() {
        "settings" => {
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          if st.rail != 2 && st.rail != 3 {
            st.prev_rail = st.rail;
          }
          st.rail = 3;
        }
        "all" => {
          ctx.state.lock().unwrap_or_else(|e| e.into_inner()).platform_filter = None;
        }
        other => {
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          if st.platform_filter.as_deref() == Some(other) {
            st.platform_filter = None;
          } else {
            st.platform_filter = Some(other.to_string());
          }
          if st.rail == 2 || st.rail == 3 {
            st.rail = 0;
          }
        }
      }
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_dock_more(move |x, y| {
      open_dock_more_menu(&ctx, x, y);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_drawer_close(move || {
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.drawer_open = false;
      }
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_drawer_action(move |val| {
      let v = val.to_string();
      if v.starts_with("grp:") || v.starts_with("acct:") {
        handle_menu_item(&ctx, &v);
        refresh_now(&ctx);
      } else if let Some(rest) = v.strip_prefix("m:") {
        // V1.1.4：抽屉群成员 × 一键移出
        let gid = {
          let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          let Some(k) = st.slots.get(st.drawer_slot.clamp(0, 3)).cloned().flatten() else { return };
          let (kd, a, _) = split_slot_key(&k);
          if kd != 'g' { return; }
          a
        };
        let (count, name) = {
          let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          let snap = st.snapshot.clone().unwrap_or(Value::Null);
          let Some(g) = snap_group(&snap, &gid) else { return };
          (g.get("members").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0), jstr(g, "name").to_string())
        };
        if count <= 1 {
          toast(&ctx, "群聊至少需要保留 1 个成员");
          return;
        }
        open_confirm(&ctx, "移出群成员", &format!("确定把该成员移出群聊「{name}」吗？"), "移出", true, DlgAction::GroupKick(gid, rest.to_string()));
      }
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_toggle_sidebar(move || {
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let now = st.prefs.sidebar_collapsed.unwrap_or(false);
        st.prefs.sidebar_collapsed = Some(!now);
        st.prefs_dirty = true;
      }
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_app_toast_close(move || {
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.app_toast = None;
      }
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_boot_reload(move || {
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.boot_error.clear();
        st.boot_loading = true;
      }
      refresh_now(&ctx);
      let ctx2 = Arc::clone(&ctx);
      run_cmd(&ctx2, "get_manager_state", json!({}), move |ctx, res| match res {
        Ok(v) => crate::app::on_snapshot_event(ctx, v),
        Err(e) => push_app_toast(ctx, &format!("重新加载失败：{}", e.chars().take(140).collect::<String>())),
      });
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_web_auth(move |slot| {
      let key = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.slots[slot.clamp(0, 3) as usize].clone().unwrap_or_default()
      };
      if key.starts_with("a:") {
        handle_menu_item(&ctx, &format!("acct:auth:{key}"));
        refresh_now(&ctx);
      }
    });
  }
  // ===================== V1.1.5 新增回调 =====================
  {
    let ctx = Arc::clone(ctx);
    ui.on_export_md(move |slot| {
      export_slot_markdown(&ctx, slot.clamp(0, 3) as usize);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_refresh_slot(move |slot| {
      sync_slot_with_window(&ctx, slot.clamp(0, 3) as usize, None, false);
    });
  }
  {
    // V1.1.16（第 11 项）：↻ ▾ 5 档找回菜单（也支持右键 ↻ 打开）
    let ctx = Arc::clone(ctx);
    ui.on_sync_menu(move |slot, x, y| {
      open_sync_window_menu(&ctx, slot.clamp(0, 3) as usize, x as f32, y as f32);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_af_field(move |key, value| {
      let k = key.to_string();
      let v = value.to_string();
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      match k.as_str() {
        "alias" => st.af_alias = v,
        "raw-cookies" => st.af_raw_cookies = v,
        "proxy-mode" => {
          st.af_proxy_mode = v;
          st.af_status.clear();
          st.af_test_tz.clear();
          st.af_test_region.clear();
        }
        "proxy-url" => {
          st.af_proxy_url = v;
          st.af_status.clear();
          st.af_test_tz.clear();
          st.af_test_region.clear();
        }
        "pool-toggle" => {
          // V1.1.14：单个代理池下拉框展开 / 收起
          st.af_pool_open = !st.af_pool_open;
        }
        "pool-id" => {
          // V1.1.14：下拉选择某个池 → 立即切出对应订阅节点列表并收起下拉；
          // 若切回「原本绑定的池」则恢复原选中节点，否则清空旧节点与搜索词（摘要条仍显示原绑定，避免误以为已换）
          let next = v;
          if st.af_pool_id != next {
            st.af_node_query.clear();
            if !st.af_pool_bound_id.is_empty() && st.af_pool_bound_id == next {
              st.af_pool_node = st.af_pool_bound_node.clone();
            } else {
              st.af_pool_node.clear();
            }
          }
          st.af_pool_id = next;
          st.af_pool_open = false;
          st.af_status.clear();
          st.af_test_tz.clear();
          st.af_test_region.clear();
        }
        "node-query" => st.af_node_query = v,
        "pool-node" => {
          st.af_pool_node = v.clone();
          st.af_pool_open = false;
          // 用户真正点选了节点 → 更新「当前绑定」摘要（自动轮询 id 为空也视为一次明确选择）
          let snap_now = st.snapshot.clone().unwrap_or(Value::Null);
          st.af_pool_bound = pool_binding_summary(&snap_now, &st.af_pool_id, &v);
          st.af_pool_bound_id = st.af_pool_id.clone();
          st.af_pool_bound_node = v;
          st.af_status.clear();
          st.af_test_tz.clear();
          st.af_test_region.clear();
        }
        "tz-mode" => {
          st.af_tz_mode = v;
          if st.af_tz_mode == "manual" && st.af_tz.trim().is_empty() {
            st.af_tz = "Asia/Shanghai".into();
          }
        }
        "tz" => st.af_tz = v,
        "lang" => st.af_lang = v,
        "env" => st.af_env = v,
        "cookie-import" => st.af_cookie_import = v,
        _ => {}
      }
      drop(st);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_af_action(move |action| {
      handle_acct_form_action(&ctx, &action.to_string());
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_pf_field(move |key, value| {
      let k = key.to_string();
      let v = value.to_string();
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      match k.as_str() {
        "name" => st.pf_name = v,
        "short" => st.pf_short = v,
        "url" => st.pf_url = v,
        "hosts" => st.pf_hosts = v,
        "lang" => st.pf_lang = v,
        "env" => st.pf_env = v,
        _ => {}
      }
      drop(st);
      refresh_now(&ctx);
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_pf_action(move |action| {
      handle_provider_form_action(&ctx, &action.to_string());
    });
  }
  {
    let ctx = Arc::clone(ctx);
    ui.on_mg_action(move |action, id| {
      handle_manage_action(&ctx, &action.to_string(), &id.to_string());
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
    separator: false,
    icon: SharedString::default(),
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
    separator: false,
    icon: SharedString::default(),
  }
}

fn open_quick_add_menu(ctx: &Arc<AppCtx>, x: f32, y: f32) {
  let mut items: Vec<MenuItem> = Vec::new();
  // V1.1.14：顺序调整 —— 「发起多 AI 群聊」置顶，其后是 Outlook / Gmail 邮箱入口；均带官方图标
  let mut grp = menu_item("发起多 AI 群聊", "qa:new-group", "\u{E716}", false);
  grp.icon = SharedString::from("group");
  items.push(grp);
  // V1.1.18（E16）：邮箱入口与网页账号入口名称明确区分（避免「新增 Outlook 邮箱」/「新增 Outlook 账号」混淆）
  let mut mo = menu_item("新增 Outlook 邮箱（收发邮件）", "qa:mail-outlook", "", false);
  mo.icon = SharedString::from("outlook");
  items.push(mo);
  let mut mg = menu_item("新增 Gmail 邮箱（收发邮件）", "qa:mail-gmail", "", false);
  mg.icon = SharedString::from("gmail");
  items.push(mg);
  let (providers, hidden): (Vec<(String, String)>, HashSet<String>) = {
    let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    let Some(snap) = st.snapshot.as_ref() else { return };
    let list = snap
      .get("providers")
      .and_then(Value::as_array)
      .map(|arr| {
        arr
          .iter()
          .filter(|p| jb(p, "enabled"))
          .map(|p| {
            let id = jstr(p, "id").to_string();
            let sn = jstr(p, "shortName");
            let name = if sn.is_empty() { jstr(p, "name").to_string() } else { sn.to_string() };
            (id, name)
          })
          .collect()
      })
      .unwrap_or_default();
    (list, st.hidden_providers.clone())
  };
  // V1.1.2：去重（快照 providers 里可能同时出现两个同名/id 的 Pickle 条目）
  let mut seen_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
  let mut seen_names: std::collections::HashSet<String> = std::collections::HashSet::new();
  for (pid, name) in providers {
    if hidden.contains(&pid) {
      continue;
    }
    if !seen_ids.insert(pid.to_lowercase()) || !seen_names.insert(name.trim().to_lowercase()) {
      continue;
    }
    // V1.1.18（E16）：区分「邮箱」与「网页账号」——Outlook / Google 网页账号与上方邮箱入口绝不混淆
    let lname = name.trim().to_lowercase();
    let menu_label = if pid.eq_ignore_ascii_case("outlook") || lname.contains("outlook") {
      "新增 Outlook 网页账号".to_string()
    } else if pid.eq_ignore_ascii_case("google") || lname.contains("google") {
      "新增 Google 网页账号".to_string()
    } else {
      format!("新增 {name} 账号")
    };
    let mut item = menu_item(&menu_label, &format!("qa:add:{pid}"), "\u{E710}", false);
    item.icon = SharedString::from(pid.clone());
    items.push(item);
  }
  items.push(menu_item("新增自定义平台…", "qa:custom-provider", "\u{E710}", false));
  items.push(menu_item("管理账号与平台…", "qa:manage", "\u{E713}", false));
  let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
  // V1.1.14：按用户持久化顺序重排（未记录过的项保持默认相对顺序排在后面）
  let order = st.prefs.quick_add_order.clone();
  if !order.is_empty() {
    let mut indexed: Vec<(usize, usize, MenuItem)> = items
      .into_iter()
      .enumerate()
      .map(|(i, it)| {
        let pos = order.iter().position(|v| v == it.value.as_str()).unwrap_or(usize::MAX / 2 + i);
        (pos, i, it)
      })
      .collect();
    indexed.sort_by_key(|(pos, i, _)| (*pos, *i));
    items = indexed.into_iter().map(|(_, _, it)| it).collect();
  }
  st.menu_sort_mode = false;
  st.menu = MenuState {
    kind: 4,
    x,
    y,
    title: "快速新建".into(),
    items,
    ..Default::default()
  };
}

/// V1.1.5：Dock「更多」菜单 —— 区分「更多平台（带账号数）」与「快捷操作」，对齐 v39.7.5 Dock.tsx
fn open_dock_more_menu(ctx: &Arc<AppCtx>, x: f32, y: f32) {
  let (dock_ids, providers, hidden, counts): (Vec<String>, Vec<(String, String)>, HashSet<String>, HashMap<String, usize>) = {
    let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    let Some(snap) = st.snapshot.as_ref() else { return };
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut with_acc: Vec<String> = Vec::new();
    if let Some(arr) = snap.get("accounts").and_then(Value::as_array) {
      for a in arr {
        let pid = jstr(a, "providerId").to_string();
        *counts.entry(pid.clone()).or_insert(0) += 1;
        if !pid.is_empty() && !with_acc.contains(&pid) {
          with_acc.push(pid);
        }
      }
    }
    let provs: Vec<(String, String)> = snap
      .get("providers")
      .and_then(Value::as_array)
      .map(|arr| {
        arr
          .iter()
          .filter(|p| p.get("enabled").and_then(Value::as_bool).unwrap_or(true))
          .map(|p| {
            let id = jstr(p, "id").to_string();
            let sn = jstr(p, "shortName");
            let name = if sn.is_empty() { jstr(p, "name").to_string() } else { sn.to_string() };
            (id, name)
          })
          .collect()
      })
      .unwrap_or_default();
    let mut dock: Vec<String> = Vec::new();
    for fav in ["muse", "hark", "cue"] {
      if with_acc.iter().any(|x| x == fav) {
        dock.push(fav.to_string());
      }
    }
    for p in &with_acc {
      if !dock.contains(p) {
        dock.push(p.clone());
      }
    }
    dock.truncate(4);
    (dock, provs, st.hidden_providers.clone(), counts)
  };
  let mut items: Vec<MenuItem> = Vec::new();
  let mut more: Vec<(String, String, usize)> = Vec::new();
  for (pid, name) in &providers {
    if hidden.contains(pid) || dock_ids.contains(pid) {
      continue;
    }
    more.push((pid.clone(), name.clone(), *counts.get(pid).unwrap_or(&0)));
  }
  if !more.is_empty() {
    let mut hdr = menu_item("更多平台", "", "", false);
    hdr.disabled = true;
    items.push(hdr);
    for (pid, name, n) in &more {
      items.push(menu_item(&format!("{name} ({n})"), &format!("dock:filter:{pid}"), "", false));
    }
  }
  let mut hdr2 = menu_item("快捷操作", "", "", false);
  hdr2.disabled = true;
  items.push(hdr2);
  items.push(menu_item("发起多 AI 群聊", "qa:new-group", "", false));
  items.push(menu_item("新增自定义平台…", "qa:custom-provider", "", false));
  for (pid, name) in &providers {
    if hidden.contains(pid) {
      continue;
    }
    items.push(menu_item(&format!("新增 {name} 账号"), &format!("qa:add:{pid}"), "", false));
  }
  let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
  st.menu = MenuState {
    kind: 5,
    x,
    y,
    title: String::new(),
    items,
    ..Default::default()
  };
}

/// V1.1.18（第 15 项）：左侧头像右键菜单的纯数据构建 —— 顶栏右上角「•••」直接复用同一份，绝不两套各写各的。
fn row_menu_build(ctx: &Arc<AppCtx>, key: &str, kind: i32) -> (String, Vec<MenuItem>) {
  let mut items: Vec<MenuItem> = Vec::new();
  let mut title = String::new();
  if kind == 1 {
    // 账号
    let (k, pid, uuid) = split_slot_key(key);
    if k != 'a' {
      return (String::new(), Vec::new());
    }
    let (alias, native, pinned, supports) = {
      let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      let Some(snap) = st.snapshot.as_ref() else { return (String::new(), Vec::new()) };
      let Some(acc) = snap_account(snap, &pid, &uuid) else { return (String::new(), Vec::new()) };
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
    if matches!(pid.as_str(), "cue" | "hark" | "dot" | "gemini" | "xiaodou" | "pickle") {
      items.push(menu_item(
        if pid == "pickle" { "重新登录（短信 / 谷歌授权）…" } else { "登录 / 重新授权…" },
        &format!("acct:auth:{key}"),
        "\u{E72E}",
        false,
      ));
    }
    items.push(menu_item("复制 Cookie", &format!("acct:cookie:{key}"), "\u{E8C8}", false));
    items.push(menu_item("编辑账号（备注 / 代理 / 时区 / 语言 / 代理池）", &format!("acct:edit:{key}"), "\u{E70F}", false));
    items.push(menu_item(if pinned { "取消置顶" } else { "置顶" }, &format!("acct:pin:{key}"), "\u{E840}", false));
    items.push(menu_item("移除该账号", &format!("acct:remove:{key}"), "\u{E74D}", true));
  } else if kind == 6 {
    // V1.1.11：邮箱账号右键菜单（与 AI 账号右键菜单样式与交互完全统一）
    let (k, mid, _) = split_slot_key(key);
    if k != 'm' {
      return (String::new(), Vec::new());
    }
    let (mail_title, mail_mode, pinned) = {
      let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      let Some(a) = st.mail_accounts.iter().find(|a| a.id == mid) else { return (String::new(), Vec::new()) };
      let label = if a.alias.trim().is_empty() {
        if a.email.trim().is_empty() {
          format!("{} 邮箱", mail_provider_label(&a.provider))
        } else {
          a.email.clone()
        }
      } else {
        a.alias.clone()
      };
      (
        label,
        st.mail_modes.get(&mid).cloned().unwrap_or_else(|| "协议".to_string()),
        st.prefs.pinned.iter().any(|x| x.as_str() == key),
      )
    };
    title = mail_title;
    items.push(menu_item("打开协议聊天", &format!("mailm:open:{mid}"), "\u{E8BD}", false));
    items.push(menu_item("打开网页指纹浏览器", &format!("mailm:web:{mid}"), "\u{E774}", false));
    items.push(menu_item(
      if mail_mode == "网页" { "切回协议模式" } else { "切到网页模式" },
      &format!("mailm:mode:{mid}"),
      "\u{E8AB}",
      false,
    ));
    items.push(menu_item("刷新收件箱", &format!("mailm:refresh:{mid}"), "\u{E72C}", false));
    items.push(menu_item("编辑账号（备注 / 代理 / 时区 / 语言 / 代理池）", &format!("mailm:edit:{mid}"), "\u{E70F}", false));
    items.push(menu_item("重命名", &format!("mailm:rename:{mid}"), "\u{E8AC}", false));
    items.push(menu_item("换新指纹", &format!("mailm:rotate:{mid}"), "\u{E8D7}", false));
    items.push(menu_item("复制 Cookie", &format!("mailm:cookie:{mid}"), "\u{E8C8}", false));
    items.push(menu_item(if pinned { "取消置顶" } else { "置顶" }, &format!("mailm:pin:{mid}"), "\u{E840}", false));
    items.push(menu_item("移除该账号", &format!("mailm:remove:{mid}"), "\u{E74D}", true));
  } else if kind == 2 {
    // 群聊
    let (k, gid, _) = split_slot_key(key);
    if k != 'g' {
      return (String::new(), Vec::new());
    }
    let (name, pinned) = {
      let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      let Some(snap) = st.snapshot.as_ref() else { return (String::new(), Vec::new()) };
      let Some(g) = snap_group(snap, &gid) else { return (String::new(), Vec::new()) };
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
      return (String::new(), Vec::new());
    }
    let (alias, pinned, conv_key) = {
      let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      let Some(snap) = st.snapshot.as_ref() else { return (String::new(), Vec::new()) };
      let Some(acc) = snap_account(snap, &pid, &uuid) else { return (String::new(), Vec::new()) };
      (alias_of(acc), st.prefs.pinned.iter().any(|x| x.as_str() == key), format!("direct:{pid}:{uuid}"))
    };
    title = alias;
    items.push(menu_item("打开会话", &format!("conv:open:{key}"), "\u{E8BD}", false));
    items.push(menu_item(if pinned { "取消置顶" } else { "置顶" }, &format!("conv:pin:{key}"), "\u{E840}", false));
    items.push(menu_item("移出消息列表", &format!("conv:hide:{conv_key}"), "\u{E738}", false));
  } else {
    return (String::new(), Vec::new());
  }
  (title, items)
}

fn open_row_menu(ctx: &Arc<AppCtx>, key: &str, kind: i32, x: f32, y: f32) {
  let (title, items) = row_menu_build(ctx, key, kind);
  if items.is_empty() {
    return;
  }
  let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
  st.menu = MenuState {
    kind: 2,
    x,
    y,
    title,
    items,
    target_key: key.to_string(),
    msg_id: String::new(),
    slot: st.active_slot,
    wide: false,
    xxwide: false,
  };
}

fn open_bubble_menu(ctx: &Arc<AppCtx>, msg_id: &str, x: f32, y: f32) {
  let slot = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).active_slot;
  let info = {
    let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
    // V1.1.6：删除气泡右键菜单里多余的「选择」项（划选直接用左键，Ctrl+A 仍可用）
    items.push(menu_item("复制", "b:copy", "", false));
  }
  items.push(menu_item("引用", "b:quote", "", false));
  if is_own && (has_text || has_media) {
    items.push(menu_item("重发", "b:resend", "", false));
  }
  items.push(menu_item("多选", "b:multi", "", false));
  items.push(menu_item("删除", "b:delete", "", true));
  let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
  st.menu = MenuState {
    kind: 3,
    x,
    y,
    title: String::new(),
    items,
    target_key: String::new(),
    msg_id: msg_id.to_string(),
    slot,
    wide: false,
    xxwide: false,
  };
}

/// V1.1.16（第 11 项）：顶栏「↻」同步（window_override = None 走默认规则：72h + 跳过已清空；
/// Some(ms) = 用户主动从 `↻ ▾` 菜单选的「找回最近 N 天」；Some(0) = 「恢复全部」）。
fn sync_slot_with_window(ctx: &Arc<AppCtx>, s: usize, window_override: Option<u64>, force_restore_all: bool) {
  let key = {
    let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    st.slots[s].clone().unwrap_or_default()
  };
  let (kind, a, b) = split_slot_key(&key);
  // V1.1.12：顶栏「同步」按钮——立刻绕过轮询间隔触发一次远端增量同步拉取（统一调度器 + 去重 + 因果排序），
  // 拉取中禁用连点（sync-busy），完成后 toast 提示「已同步 +N / 已是最新 / 真实失败原因」。
  if kind == 'a' && a != "pickle" {
    {
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      if st.pull_busy[s] {
        return;
      }
      st.pull_busy[s] = true;
    }
    refresh_now(ctx);
    if a == "cue" {
      run_cmd_snapshot(ctx, "refresh_cue_account_status", json!({ "uuid": b }));
    }
    let pid = a.clone();
    let uuid = b.clone();
    let args = match (window_override, force_restore_all) {
      (ms, true) => json!({ "provider_id": pid, "uuid": uuid, "window_ms": ms, "force": true }),
      (Some(ms), false) => json!({ "provider_id": pid, "uuid": uuid, "window_ms": ms }),
      (None, false) => json!({ "provider_id": pid, "uuid": uuid }),
    };
    run_cmd(
      ctx,
      "refresh_direct_chat_incremental",
      args,
      move |ctx, res| {
        {
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          st.pull_busy[s] = false;
        }
        let text = match res {
          Ok(v) => {
            let added = v.get("added").and_then(Value::as_u64).unwrap_or(0);
            let failed = v.get("failed").and_then(Value::as_bool).unwrap_or(false);
            let rl = v.get("rateLimited").and_then(Value::as_bool).unwrap_or(false);
            let skipped = v.get("skipped").and_then(Value::as_bool).unwrap_or(false);
            if skipped {
              v.get("message").and_then(Value::as_str).unwrap_or("正在同步中，请稍后再试").to_string()
            } else if rl {
              "同步失败：对方接口限流（HTTP 429），已自动退避，请稍后再试".to_string()
            } else if failed && added == 0 {
              v.get("message")
                .and_then(Value::as_str)
                .unwrap_or("拉取失败，请检查该账号登录态或网络")
                .to_string()
            } else if added > 0 {
              format!("已与网页端同步，新增 {} 条消息", added)
            } else if window_override.is_some() {
              "已按所选窗口同步，无额外消息".to_string()
            } else {
              "已与网页端同步，无新消息".to_string()
            }
          }
          Err(e) => format!("同步失败：{}", e.chars().take(120).collect::<String>()),
        };
        toast(ctx, &text);
        refresh_now(ctx);
      },
    );
    return;
  }
  if kind == 'm' {
    handle_mail_refresh(ctx, false);
    toast(ctx, "正在刷新邮箱…");
    return;
  }
  if kind == 'g' {
    // V1.1.12：群聊顶栏「同步」——与单聊同一套统一增量拉取调度器 + 去重 + 因果排序
    {
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      if st.pull_busy[s] {
        return;
      }
      st.pull_busy[s] = true;
    }
    refresh_now(ctx);
    run_cmd_snapshot(ctx, "select_group_chat", json!({ "groupId": a }));
    let gid = a.clone();
    let args = match (window_override, force_restore_all) {
      (ms, true) => json!({ "group_id": gid, "window_ms": ms, "force": true }),
      (Some(ms), false) => json!({ "group_id": gid, "window_ms": ms }),
      (None, false) => json!({ "group_id": gid }),
    };
    run_cmd(
      ctx,
      "refresh_group_chat_incremental",
      args,
      move |ctx, res| {
        {
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          st.pull_busy[s] = false;
        }
        let text = match res {
          Ok(v) => {
            let added = v.get("added").and_then(Value::as_u64).unwrap_or(0);
            let failed = v.get("failed").and_then(Value::as_bool).unwrap_or(false);
            let rl = v.get("rateLimited").and_then(Value::as_bool).unwrap_or(false);
            let skipped = v.get("skipped").and_then(Value::as_bool).unwrap_or(false);
            if skipped {
              v.get("message").and_then(Value::as_str).unwrap_or("正在同步中，请稍后再试").to_string()
            } else if rl {
              "同步失败：对方接口限流（HTTP 429），已自动退避，请稍后再试".to_string()
            } else if failed && added == 0 {
              v.get("message").and_then(Value::as_str).unwrap_or("拉取失败，请检查群成员登录态或网络").to_string()
            } else if added > 0 {
              format!("已与网页端同步，新增 {} 条消息", added)
            } else if window_override.is_some() {
              "已按所选窗口同步，无额外消息".to_string()
            } else {
              "已与网页端同步，无新消息".to_string()
            }
          }
          Err(e) => format!("同步失败：{}", e.chars().take(120).collect::<String>()),
        };
        toast(ctx, &text);
        refresh_now(ctx);
      },
    );
    return;
  }
  run_cmd_snapshot(ctx, "get_manager_state", json!({}));
  toast(ctx, "已刷新额度与连接状态");
}

/// V1.1.23（第 1 项）：↻ 同步菜单（精简为双端完全对称的 6 项）：
/// - 分组 1：从手机同步（立即同步 / 最近 3 天 / 红字强制覆盖同步）
/// - 分组 2：从网页同步（立即同步 / 最近 3 天 / 红字强制覆盖同步）
/// 只有红字「强制覆盖同步」（二次确认后）才放行删除墓碑 / 清空水位线与 3 天硬限制。
fn open_sync_window_menu(ctx: &Arc<AppCtx>, s: usize, x: f32, y: f32) {
  let mk = |label: &str, mode: &str, danger: bool| MenuItem {
    label: SharedString::from(label.to_string()),
    value: SharedString::from(format!("syncw:{s}:{mode}")),
    glyph: SharedString::default(),
    danger,
    disabled: false,
    checked: false,
    color: slint::Color::default(),
    sub: SharedString::default(),
    separator: false,
    icon: SharedString::default(),
  };
  let hd = |label: &str| MenuItem {
    label: SharedString::from(label.to_string()),
    value: SharedString::default(),
    glyph: SharedString::default(),
    danger: false,
    disabled: true,
    checked: false,
    color: slint::Color::default(),
    sub: SharedString::from("§"),
    separator: false,
    icon: SharedString::default(),
  };
  let sep = || MenuItem {
    label: SharedString::default(),
    value: SharedString::default(),
    glyph: SharedString::default(),
    danger: false,
    disabled: false,
    checked: false,
    color: slint::Color::default(),
    sub: SharedString::default(),
    separator: true,
    icon: SharedString::default(),
  };
  let items = vec![
    hd("从手机同步"),
    mk("立即同步（只补新增，不复活已删）", "phone:now", false),
    mk("最近 3 天（只补新增，不复活已删）", "phone:3", false),
    mk("强制覆盖同步（以当前时点手机记录恢复全部历史记录）", "phone:force", true),
    sep(),
    hd("从网页同步"),
    mk("立即同步（只补新增，不复活已删）", "web:now", false),
    mk("最近 3 天（只补新增，不复活已删）", "web:3", false),
    mk("强制覆盖同步（以当前时点网页记录恢复全部历史记录）", "web:force", true),
  ];
  let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
  st.menu = MenuState {
    kind: 2,
    x,
    y,
    title: "同步 / 拉取".to_string(),
    items,
    target_key: String::new(),
    msg_id: String::new(),
    slot: s,
    wide: true,
    xxwide: true,
  };
}

/// V1.1.19（第 6 项）：「从手机同步」真实后端调用（sync_from_phone_now）。
fn start_phone_sync(ctx: &Arc<AppCtx>, window_ms: Option<u64>, force: bool) {
  {
    let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    if st.phone_sync_busy {
      drop(st);
      toast(ctx, "正在从手机同步，请稍候…");
      return;
    }
    st.phone_sync_busy = true;
  }
  refresh_now(ctx);
  toast(ctx, if force { "正在强制覆盖同步（以当前时点手机记录恢复全部历史记录）…" } else { "正在从手机同步…" });
  let args = json!({ "window_ms": window_ms, "force": force });
  run_cmd(ctx, "sync_from_phone_now", args, move |ctx, res| {
    {
      ctx.state.lock().unwrap_or_else(|e| e.into_inner()).phone_sync_busy = false;
    }
    let text = match res {
      Ok(v) => v
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("已从手机同步")
        .chars()
        .take(160)
        .collect::<String>(),
      Err(e) => format!("从手机同步失败：{}", e.chars().take(140).collect::<String>()),
    };
    toast(ctx, &text);
    run_cmd_snapshot(ctx, "get_manager_state", json!({}));
    refresh_now(ctx);
  });
}

fn handle_menu_item(ctx: &Arc<AppCtx>, value: &str) {
  // V1.1.23（第 1 项）：↻ 同步菜单 —— syncw:<slot>:phone:<now|3|force> / web:<now|3|force>
  if let Some(rest) = value.strip_prefix("syncw:") {
    let mut parts = rest.splitn(2, ':');
    let s = parts.next().and_then(|x| x.parse::<usize>().ok()).unwrap_or(0).min(3);
    let mode = parts.next().unwrap_or("web:now");
    if mode == "phone:force" {
      open_confirm(
        ctx,
        "强制覆盖同步（手机 → 本机）",
        "将忽略电脑端已清空 / 已删除的记录，以当前时点手机端记录恢复全部历史记录（可能突破 3 天限制并重新下载已清理的图片）。确定继续？",
        "强制覆盖同步",
        true,
        DlgAction::SyncForcePhone(s),
      );
      return;
    }
    if mode == "web:force" {
      open_confirm(
        ctx,
        "强制覆盖同步（网页 → 本机）",
        "将忽略电脑端已清空 / 已删除的记录，以当前时点网页端记录恢复全部历史记录（可能突破 3 天限制并重新下载已清理的图片）。确定继续？",
        "强制覆盖同步",
        true,
        DlgAction::SyncForcePull(s),
      );
      return;
    }
    if let Some(phone_mode) = mode.strip_prefix("phone:") {
      let window_ms: Option<u64> = match phone_mode {
        "3" => Some(3 * 24 * 3600 * 1000),
        _ => None,
      };
      start_phone_sync(ctx, window_ms, false);
      return;
    }
    let web_mode = mode.strip_prefix("web:").unwrap_or("now");
    let window_override: Option<u64> = match web_mode {
      "3" => Some(3 * 24 * 3600 * 1000),
      _ => None,
    };
    sync_slot_with_window(ctx, s, window_override, false);
    return;
  }
  if let Some(pid) = value.strip_prefix("dock:filter:") {
    let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    st.platform_filter = Some(pid.to_string());
    if st.rail == 2 || st.rail == 3 || st.rail == 4 {
      st.rail = 0;
    }
    drop(st);
    refresh_now(ctx);
    return;
  }
  if let Some(rest) = value.strip_prefix("slotm:") {
    let mut parts = rest.splitn(2, ':');
    let act = parts.next().unwrap_or("");
    let sidx = parts.next().and_then(|x| x.parse::<usize>().ok()).unwrap_or(0).min(3);
    let key_opt = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).slots[sidx].clone();
    match act {
      "new" => {
        if let Some(key) = key_opt {
          let (kind, pid, uuid) = split_slot_key(&key);
          match kind {
            'g' => {
              run_cmd_snapshot(ctx, "start_group_new_topic", json!({ "groupId": pid, "keepSharedContext": true }));
            }
            'a' => {
              let what = if pid == "cue" { "Cue 对话记录" } else { "当前单聊记录" };
              open_confirm(
                ctx,
                "清空记录",
                &format!("确定清空{}吗？清空后本地与协议会话记录将被重置（不会删除远端账号），且无法撤销。", what),
                "清空记录",
                true,
                DlgAction::DirectClear(pid, uuid),
              );
            }
            _ => {}
          }
        }
      }
      "multi" => {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let now = !st.multi_mode[sidx];
        st.multi_mode[sidx] = now;
        st.multi_checked[sidx].clear();
        if now { st.active_slot = sidx; }
        drop(st);
        refresh_now(ctx);
      }
      "pick" => {
        open_split_picker_for(ctx, sidx);
      }
      "max" => {
        slot_maximize_to_single(ctx, sidx);
      }
      "detail" => {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.drawer_open = true;
        st.drawer_slot = sidx;
        drop(st);
        refresh_now(ctx);
      }
      "refresh" => {
        {
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          st.active_slot = sidx;
        }
        run_cmd_snapshot(ctx, "get_manager_state", json!({}));
      }
      "close" => {
        set_slot_key(ctx, sidx, None);
        refresh_now(ctx);
      }
      _ => {}
    }
    return;
  }
  if value == "noop" {
    return;
  }
  if let Some(rest) = value.strip_prefix("qa:add:") {
    let pid = rest.to_string();
    // V1.1.5：新增账号 = 一屏完整表单（对齐 v39.7.5 AccountModal）
    open_account_form(ctx, "add", &pid, "");
    return;
  }
  if value == "qa:auth-menu" {
    return;
  }
  if value == "qa:new-group" {
    let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
    refresh_now(ctx);
    return;
  }
  if value == "qa:custom-provider" {
    open_provider_form(ctx, "new", "");
    return;
  }
  if value == "qa:mail" || value == "qa:mail-outlook" || value == "qa:mail-gmail" {
    // V1.1.10：与所有 AI 平台完全相同的 AccountModal（新增 Outlook 账号 / 新增 Gmail 账号）
    let provider = if value == "qa:mail-gmail" { "gmail" } else { "outlook" };
    open_account_form(ctx, "add", provider, "");
    return;
  }
  if let Some(rest) = value.strip_prefix("cue:") {
    let mut it = rest.splitn(3, ':');
    let action = it.next().unwrap_or("");
    let a = it.next().unwrap_or("").to_string();
    let b = it.next().unwrap_or("").to_string();
    match action {
      "sync" => {
        run_cmd_snapshot(ctx, "sync_cue_agents", json!({ "uuid": a }));
        toast(ctx, "正在同步 Cue Agent…");
      }
      "refresh" => {
        run_cmd_snapshot(ctx, "refresh_cue_account_status", json!({ "uuid": a }));
        toast(ctx, "正在刷新 Cue 账号状态…");
      }
      "newagent" => {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.dlg = DialogState {
          kind: 2,
          title: "增加 Cue Agent".into(),
          text: "输入新 Agent 名称（将创建远程 Agent 并切换）".into(),
          input: String::new(),
          ok_text: "创建".into(),
          ..Default::default()
        };
        st.dlg_action = DlgAction::CueNewAgent(a);
        drop(st);
        refresh_now(ctx);
      }
      "delagent" => {
        let (name, uid_s) = (b.clone(), b.clone());
        open_confirm(ctx, "删除自定义 Agent", &format!("确定删除 Cue 自定义 Agent「{}」吗？官方内置 Agent 不能删除。", if name.is_empty() { uid_s.as_str() } else { name.as_str() }), "删除", true, DlgAction::CueAgentDelete(a, b));
      }
      "renamegroup" => {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.dlg = DialogState {
          kind: 2,
          title: "修改 Agent 群聊名称".into(),
          text: "输入新的群聊名称".into(),
          input: String::new(),
          ok_text: "保存".into(),
          ..Default::default()
        };
        st.dlg_action = DlgAction::CueGroupRename(a, b);
        drop(st);
        refresh_now(ctx);
      }
      "group" => {
        let ctx2 = Arc::clone(ctx);
        let uuid_s = a.clone();
        let gid_s = b.clone();
        run_cmd(&ctx2, "get_cue_group_members", json!({ "uuid": uuid_s, "group_id": gid_s }), move |ctx, res| match res {
          Ok(v) => {
            let members = v.get("members").and_then(Value::as_array).cloned().unwrap_or_else(|| v.as_array().cloned().unwrap_or_default());
            let items: Vec<DlgItem> = members
              .iter()
              .map(|m| DlgItem {
                id: SharedString::from(jstr(m, "agentId").to_string()),
                label: SharedString::from(jstr(m, "name").to_string()),
                sub: SharedString::from(jstr(m, "role").to_string()),
                glyph: SharedString::default(),
                color: slint::Color::from_rgb_u8(61, 139, 255),
                removable: true,
                checked: false,
                danger: false,
                collapsed: false,
              })
              .collect();
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            st.dlg = DialogState {
              kind: 3,
              title: "Agent 群聊成员".into(),
              hint: "点右侧 × 移出该成员；新增成员请到 Cue 官方页面或使用「增加 Agent」后重新同步。".into(),
              items,
              ..Default::default()
            };
            st.dlg_action = DlgAction::CueGroupMembers(uuid_s.clone(), gid_s.clone());
            drop(st);
            refresh_now(ctx);
          }
          Err(e) => toast(ctx, &format!("读取群成员失败：{}", e.chars().take(120).collect::<String>())),
        });
      }
      "avatar" => {
        let items: Vec<DlgItem> = {
          let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          let snap = st.snapshot.as_ref();
          let acc = snap.and_then(|sn| snap_account(sn, &a, &b));
          let auid = acc.and_then(|x| x.get("activeCueAgentUid")).and_then(Value::as_str).unwrap_or("").to_string();
          let agents = acc.and_then(|x| x.get("cueAgents")).and_then(Value::as_array).cloned().unwrap_or_default();
          agents
            .iter()
            .map(|ag| {
              let uid = jstr(ag, "agentUid").to_string();
              let nm = jstr(ag, "name").to_string();
              DlgItem {
                id: SharedString::from(uid.clone()),
                label: SharedString::from(nm),
                sub: SharedString::from(if uid == auid { "当前 Agent · 点选换头像".to_string() } else if jb(ag, "isChannel") { "频道群聊 · 点选换头像".to_string() } else { "点选换头像".to_string() }),
                glyph: SharedString::default(),
                color: slint::Color::from_rgb_u8(61, 139, 255),
                removable: false,
                checked: false,
                danger: false,
                collapsed: false,
              }
            })
            .collect()
        };
        if items.is_empty() {
          toast(ctx, "尚未同步到 Cue Agent，请先点「同步 Agent」");
          return;
        }
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.dlg = DialogState { kind: 3, title: "选择要换头像的 Cue Agent".into(), hint: "每个 Agent 的头像相互独立，只改所选 Agent。".into(), items, ..Default::default() };
        st.dlg_action = DlgAction::CueAgentPick(a, b);
        drop(st);
        refresh_now(ctx);
      }
      _ => {}
    }
    return;
  }
  if value == "qa:manage" {
    open_manage_panel(ctx);
    return;
  }
  if let Some(rest) = value.strip_prefix("mailm:") {
    // V1.1.11：邮箱右键菜单动作（与 AI 账号 acct:* 菜单同一套交互）
    let (action, mid) = match rest.split_once(':') {
      Some((a, k)) => (a.to_string(), k.to_string()),
      None => return,
    };
    let slot = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).active_slot.clamp(0, 3) as usize;
    let mail_key = format!("m:{mid}");
    match action.as_str() {
      "open" => {
        ctx
          .state
          .lock()
          .unwrap_or_else(|e| e.into_inner())
          .mail_modes
          .insert(mid.clone(), "协议".to_string());
        open_key_in_slot(ctx, slot, &mail_key);
      }
      "web" => {
        ctx
          .state
          .lock()
          .unwrap_or_else(|e| e.into_inner())
          .mail_modes
          .insert(mid.clone(), "网页".to_string());
        open_key_in_slot(ctx, slot, &mail_key);
        launch_mail_web_login(ctx, &mid);
      }
      "mode" => {
        let cur = ctx
          .state
          .lock()
          .unwrap_or_else(|e| e.into_inner())
          .mail_modes
          .get(&mid)
          .cloned()
          .unwrap_or_else(|| "协议".to_string());
        if cur == "网页" {
          ctx
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .mail_modes
            .insert(mid.clone(), "协议".to_string());
          refresh_now(ctx);
          handle_mail_refresh_auto(ctx, false);
        } else {
          ctx
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .mail_modes
            .insert(mid.clone(), "网页".to_string());
          open_key_in_slot(ctx, slot, &mail_key);
          launch_mail_web_login(ctx, &mid);
        }
      }
      "refresh" => {
        {
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          st.mail_active = mid.clone();
          st.mail_summaries = mailbox::load_cache(&mid);
          st.mail_selected = 0;
          st.mail_status.clear();
        }
        handle_mail_refresh_auto(ctx, false);
      }
      "edit" => {
        let prov = mailbox::find_account(&mid).map(|a| a.provider).unwrap_or_else(|| "outlook".to_string());
        open_account_form(ctx, "edit", &prov, &mid);
      }
      "rename" => {
        let cur = mailbox::find_account(&mid).map(|a| a.alias).unwrap_or_default();
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.dlg = DialogState {
          kind: 2,
          title: "重命名邮箱".into(),
          text: "输入新的备注名称（只改本机显示名，不影响邮箱账号）".into(),
          input: cur,
          ok_text: "保存".into(),
          ..Default::default()
        };
        st.dlg_action = DlgAction::RenameMail(mid);
        drop(st);
        refresh_now(ctx);
      }
      "rotate" => match mailbox::rotate_account_seed(&mid) {
        Ok(seed) => {
          mail_set_accounts_refresh(ctx);
          refresh_now(ctx);
          toast(ctx, &format!("已换新指纹种子 FP #{seed}（下次打开网页生效）"));
        }
        Err(e) => toast(ctx, &format!("换新指纹失败：{}", e.chars().take(90).collect::<String>())),
      },
      "cookie" => match mailbox::cookie_header_for_copy(&mid) {
        Ok(h) => {
          copy_text(&h);
          toast(ctx, "已复制 Cookie");
        }
        Err(e) => toast(ctx, &format!("复制失败：{}", e.chars().take(90).collect::<String>())),
      },
      "pin" => {
        {
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          if let Some(pos) = st.prefs.pinned.iter().position(|x| x == &mail_key) {
            st.prefs.pinned.remove(pos);
          } else {
            st.prefs.pinned.push(mail_key.clone());
          }
          st.prefs_dirty = true;
          st.persist(&ctx.app_data_dir);
        }
        refresh_now(ctx);
      }
      "remove" => {
        let label = ctx
          .state
          .lock()
          .unwrap_or_else(|e| e.into_inner())
          .mail_accounts
          .iter()
          .find(|a| a.id == mid)
          .map(|a| if a.alias.trim().is_empty() { a.email.clone() } else { a.alias.clone() })
          .unwrap_or_default();
        open_confirm(
          ctx,
          "移除该账号",
          &format!("确定移除邮箱「{label}」吗？会关闭它的独立指纹浏览器窗口，并清除本机登录态与邮件缓存（不会删除远端邮箱账号）。"),
          "移除",
          true,
          DlgAction::MailDelete(mid),
        );
      }
      _ => {}
    }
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
    let slot = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).active_slot;
    match action {
      "open-win" => start_fp_launch(ctx, slot, &pid, &uuid),
      "open" => open_key_in_slot(ctx, slot, key),
      "reload" => run_cmd_snapshot(ctx, "reload_account", json!({ "providerId": pid, "uuid": uuid })),
      "mode" => {
        let native = {
          let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          let Some(snap) = st.snapshot.as_ref() else { return };
          let platform = jstr(snap, "platform");
          snap_account(snap, &pid, &uuid).map(|a| uses_native_direct_stage(a, platform)).unwrap_or(false)
        };
        let enable_proto = !native;
        run_cmd_snapshot(ctx, "set_account_lightweight_chat", json!({ "providerId": pid, "uuid": uuid, "enabled": enable_proto }));
        // V1.1.8 修复：原逻辑写反了 —— enable_proto=true 是「切到协议模式」却去弹了网页大窗；
        // 切回网页（enable_proto=false）反而什么都不弹。现在按方向分别走协议舞台 / 独立大窗。
        if enable_proto {
          set_slot_key(ctx, slot, Some(account_key(&pid, &uuid)));
          run_cmd_snapshot(ctx, "switch_account", json!({ "providerId": pid, "uuid": uuid }));
        } else {
          set_slot_key(ctx, slot, Some(account_key(&pid, &uuid)));
          start_fp_launch(ctx, slot, &pid, &uuid);
        }
      }
      "rotate" => {
        run_cmd_snapshot(ctx, "rotate_fp_seed", json!({ "provider_id": pid, "uuid": uuid }));
        refresh_fp_state(ctx, &uuid);
        toast(ctx, "已换新指纹种子");
      }
      "sleep" => {
        run_cmd_snapshot(ctx, "sleep_fp_account", json!({ "uuid": uuid }));
        ctx.state.lock().unwrap_or_else(|e| e.into_inner()).fp_running.remove(&uuid);
      }
      "cookie" => {
        run_cmd(ctx, "copy_account_cookie", json!({ "provider_id": pid, "uuid": uuid }), move |ctx, res| {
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
        // V1.1.5：账号设置 = 一屏完整表单（对齐 v39.7.5 AccountModal）
        open_account_form(ctx, "edit", &pid, &uuid);
        return;
      }
      "auth" => {
        open_auth_menu(ctx, &pid, &uuid);
      }
      "pin" => {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.prefs.pinned.contains(&key.to_string()) {
          st.prefs.pinned.retain(|x| x != key);
        } else {
          st.prefs.pinned.push(key.to_string());
        }
        st.prefs_dirty = true;
        drop(st);
        ctx.state.lock().unwrap_or_else(|e| e.into_inner()).persist(&ctx.app_data_dir);
      }
      "remove" => {
        let alias = {
          let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          let Some(snap) = st.snapshot.as_ref() else { return };
          snap_account(snap, &pid, &uuid).map(alias_of).unwrap_or_default()
        };
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
    let slot = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).active_slot;
    match action {
      "open" => open_key_in_slot(ctx, slot, key),
      "detail" => open_group_detail(ctx, &gid),
      "rename" | "edit" => open_group_edit(ctx, &gid),
      "clear" => {
        let name = {
          let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
          let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
            collapsed: false,
          })
          .collect();
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.prefs.pinned.contains(&key.to_string()) {
          st.prefs.pinned.retain(|x| x != key);
        } else {
          st.prefs.pinned.push(key.to_string());
        }
        st.prefs_dirty = true;
        drop(st);
        ctx.state.lock().unwrap_or_else(|e| e.into_inner()).persist(&ctx.app_data_dir);
      }
      "delete" => {
        let name = {
          let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          st.snapshot.as_ref().and_then(|s| snap_group(s, &gid)).map(|g| jstr(g, "name").to_string()).unwrap_or_default()
        };
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
      let slot = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).active_slot;
      open_key_in_slot(ctx, slot, key);
    } else if action == "pin" {
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      if st.prefs.pinned.contains(&key.to_string()) {
        st.prefs.pinned.retain(|x| x != key);
      } else {
        st.prefs.pinned.push(key.to_string());
      }
      st.prefs_dirty = true;
      drop(st);
      ctx.state.lock().unwrap_or_else(|e| e.into_inner()).persist(&ctx.app_data_dir);
    } else if action == "hide" {
      // rest after "hide:" is the conv_key
      let conv_key = key.to_string();
      let last_ts = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.snapshot.as_ref().map(|snap| conv_last_ts(snap, &conv_key)).unwrap_or(0)
      };
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.prefs.hidden_convs.insert(conv_key, last_ts.max(1));
      st.prefs_dirty = true;
      drop(st);
      ctx.state.lock().unwrap_or_else(|e| e.into_inner()).persist(&ctx.app_data_dir);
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
  let menu = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).menu.clone();
  let slot = menu.slot.min(3);
  match value {
    "b:copy" => {
      let content = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        find_message_in_state(&st, slot, &menu.msg_id).map(|m| jstr(&m, "content").to_string()).unwrap_or_default()
      };
      let has_body = !content.trim().is_empty();
      if has_body {
        // V1.1.6（P0）：右击瞬间 StyledText2 已把精确选中的子串写入剪贴板并标记 sel-cache-id / sel-cache-tick。
        // 若命中缓存、且剪贴板内容确为该消息正文的子串，直接沿用并 toast「已复制」；
        // 不再依赖焦点还在 StyledText 上（焦点丢失时旧逻辑会 fallback 成复制整条气泡）。
        let cache_hit = UI.with(|c| {
          c.borrow()
            .as_ref()
            .and_then(|h| h.ui.upgrade())
            .map(|ui| {
              let app = ui.global::<App>();
              app.get_sel_cache_id().to_string() == menu.msg_id && app.get_sel_cache_tick() == app.get_rclick_tick()
            })
            .unwrap_or(false)
        });
        if cache_hit {
          let clip = clipboard_text();
          let sel = clip.trim_end_matches(['\r', '\n']);
          if !sel.is_empty() && content.contains(sel) {
            copy_text(sel);
            toast(ctx, "已复制");
            return;
          }
        }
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
        let text = content;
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
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
        ctx.state.lock().unwrap_or_else(|e| e.into_inner()).quotes[slot] = Some(q);
      }
    }
    "b:resend" => {
      let content = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        find_message_in_state(&st, slot, &menu.msg_id).map(|m| jstr(&m, "content").to_string()).unwrap_or_default()
      };
      if content.trim().is_empty() {
        return;
      }
      let key = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).slots[slot].clone().unwrap_or_default();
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
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.multi_mode[slot] = true;
      st.multi_checked[slot].clear();
      // R8：进入多选时预勾选当前条
      st.multi_checked[slot].insert(menu.msg_id.clone());
    }
    "b:delete" => {
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      let key = st.slots[slot].clone().unwrap_or_default();
      st.dlg = DialogState {
        kind: 1,
        title: "删除聊天消息".into(),
        text: "确定删除这条消息吗？（会同步双方基准线，双方自动轮询均不会再拉回）只从本机聊天记录移除，不会撤回、也不会删除另一台设备上的记录；同步时也不会再把它们补回来。".into(),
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

/// V1.1.4：编辑群聊弹窗（对齐 v39.7.5 GroupModal）—— 群名输入 + 成员勾选（勾选即加入、取消即移出，保存一次生效）
fn open_group_edit(ctx: &Arc<AppCtx>, gid: &str) {
  let (name, member_keys, items) = {
    let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    let Some(snap) = st.snapshot.as_ref() else { return };
    let Some(g) = snap_group(snap, gid) else { return };
    let name = jstr(g, "name").to_string();
    let mut member_keys: std::collections::HashSet<String> = std::collections::HashSet::new();
    if let Some(ms) = g.get("members").and_then(Value::as_array) {
      for m in ms {
        member_keys.insert(account_key(jstr(m, "providerId"), jstr(m, "uuid")));
      }
    }
    let mut items: Vec<DlgItem> = Vec::new();
    if let Some(accounts) = snap.get("accounts").and_then(Value::as_array) {
      for acc in accounts {
        let pid = jstr(acc, "providerId");
        let uuid = jstr(acc, "uuid");
        let key = account_key(pid, uuid);
        let alias = alias_of(acc);
        let offline = jstr(acc, "authState") == "logged_out";
        let on = member_keys.contains(&key);
        let sub = format!(
          "{} · {}{}",
          provider_short(snap, pid),
          if offline { "已退出" } else { "在线" },
          if on { " · 已在群内" } else { "" }
        );
        items.push(DlgItem {
          id: SharedString::from(key),
          label: SharedString::from(alias),
          sub: SharedString::from(sub),
          glyph: SharedString::default(),
          color: avatar_color(pid),
          removable: false,
          checked: on,
          danger: offline && !on,
          collapsed: false,
        });
      }
    }
    (name, member_keys, items)
  };
  let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
  st.group_new_name = name.clone();
  st.group_pick_selected = member_keys;
  st.dlg = DialogState {
    kind: 5,
    title: format!("编辑群聊 · {name}"),
    hint: "点成员切换勾选（勾选即加入、取消即移出），改完群名后一次保存生效".into(),
    input: name,
    ok_text: "保存".into(),
    items,
    ..Default::default()
  };
  st.dlg_action = DlgAction::GroupEdit(gid.to_string());
  drop(st);
  refresh_now(ctx);
}

fn open_group_detail(ctx: &Arc<AppCtx>, gid: &str) {
  let items = {
    let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
          collapsed: false,
        }
      })
      .collect()
  };
  let name = {
    let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    st.snapshot.as_ref().and_then(|s| snap_group(s, gid)).map(|g| jstr(g, "name").to_string()).unwrap_or_default()
  };
  let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
  let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
  st.avatar_ctx = Some(key.clone());
  // C-12：读取该 Agent 当前头像偏好，若是 DIY 吉祥物则回填三组选择
  if let Some(pref) = st.prefs.cue_avatars.get(&key).cloned() {
    if let Some(rest) = pref.strip_prefix("mascot:") {
      let parts: Vec<&str> = rest.split(':').collect();
      if parts.len() == 3 {
        if parse_hex_color(parts[0]).is_some() {
          st.mascot_color = parts[0].to_string();
        }
        if let Ok(sh) = parts[1].parse::<i32>() {
          st.mascot_shape = sh.clamp(1, 10);
        }
        if let Ok(fa) = parts[2].parse::<i32>() {
          st.mascot_face = fa.clamp(1, 10);
        }
      }
    }
  }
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
    let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    (st.dlg_action.clone(), st.dlg.kind)
  };
  // 群成员多选（新建 / 编辑群聊）确认
  if dlg_kind == 5 {
    let (name, members) = {
      let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      let mut members: Vec<Value> = Vec::new();
      for key in &st.group_pick_selected {
        let (_, pid, uuid) = split_slot_key(key);
        members.push(json!({ "providerId": pid, "uuid": uuid }));
      }
      let typed = input.trim().to_string();
      let name = if typed.is_empty() {
        st.group_new_name.trim().to_string()
      } else {
        typed
      };
      (name, members)
    };
    if members.is_empty() {
      toast(ctx, "请至少选择 1 个 AI 成员");
      return;
    }
    if name.is_empty() {
      toast(ctx, "请填写群聊名称");
      return;
    }
    {
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.dlg = DialogState::default();
      st.dlg_action = DlgAction::None;
      st.group_pick_selected.clear();
    }
    if let DlgAction::GroupEdit(gid) = action {
      run_cmd_snapshot(ctx, "update_group_chat", json!({ "groupId": gid, "name": name, "members": members }));
      toast(ctx, "群聊已更新");
    } else {
      run_cmd_snapshot(ctx, "create_group_chat", json!({ "name": name, "members": members }));
    }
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
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.batch_mode = false;
      st.checked.clear();
    }
    DlgAction::GroupKick(gid, who) => {
      close_dlg(ctx);
      let (pid, uuid) = match who.split_once(':') {
        Some(x) => (x.0.to_string(), x.1.to_string()),
        None => return,
      };
      let new_members: Option<Vec<Value>> = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(snap) = st.snapshot.as_ref() else { return };
        let Some(g) = snap_group(snap, &gid) else { return };
        let members = g.get("members").and_then(Value::as_array).cloned().unwrap_or_default();
        Some(
          members
            .into_iter()
            .filter(|m| !(jstr(m, "providerId") == pid && jstr(m, "uuid") == uuid))
            .collect(),
        )
      };
      if let Some(ms) = new_members {
        let name = {
          let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          st.snapshot.as_ref().and_then(|sn| snap_group(sn, &gid)).map(|g| jstr(g, "name").to_string()).unwrap_or_default()
        };
        run_cmd_snapshot(ctx, "update_group_chat", json!({ "groupId": gid, "name": name, "members": ms }));
      }
    }
    DlgAction::CueAgentDelete(uuid, uid) => {
      close_dlg(ctx);
      run_cmd_snapshot(ctx, "delete_cue_custom_role", json!({ "uuid": uuid, "roleId": uid }));
      toast(ctx, "已请求删除该自定义 Agent");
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
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
    DlgAction::RenameMail(id) => {
      let alias = input.trim().to_string();
      close_dlg(ctx);
      if alias.is_empty() {
        return;
      }
      match mailbox::rename_account(&id, &alias) {
        Ok(_) => {
          mail_set_accounts_refresh(ctx);
          refresh_now(ctx);
          toast(ctx, "邮箱已重命名");
        }
        Err(e) => {
          toast(ctx, &format!("重命名失败：{}", e.chars().take(90).collect::<String>()));
          refresh_now(ctx);
        }
      }
    }
    DlgAction::AddAccount(pid) => {
      let alias = input.trim().to_string();
      let short = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).snapshot.clone().map(|s| provider_short(&s, &pid)).unwrap_or_default();
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
                ctx.state.lock().unwrap_or_else(|e| e.into_inner()).kernel_info = info;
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
              // V1.1.18（E19）：把检查到的下载地址 / 资产名 / sha256 存进 setup_inputs，供「下载并安装已发现的内核更新」使用
              {
                let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                st.setup_inputs.insert("kn_update_download_url".to_string(), jstr(&v, "downloadUrl").to_string());
                st.setup_inputs.insert("kn_update_asset_name".to_string(), jstr(&v, "assetName").to_string());
                st.setup_inputs.insert("kn_update_sha256".to_string(), jstr(&v, "sha256").to_string());
              }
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
    DlgAction::OptAll => {
      close_dlg(ctx);
      let ctx2 = Arc::clone(ctx);
      set_setup_status(ctx, "正在执行后台优化（一键全转协议 / 全优化）…");
      refresh_now(ctx);
      run_cmd(&ctx2, "optimize_background_chromium", json!({}), move |ctx, res| match res {
        Ok(v) => {
          set_setup_status(ctx, &format!("后台优化完成：{}", v.to_string().chars().take(140).collect::<String>()));
          run_cmd_snapshot(ctx, "get_manager_state", json!({}));
        }
        Err(e) => set_setup_status(ctx, &format!("后台优化失败：{}", e.chars().take(140).collect::<String>())),
      });
    }
    DlgAction::ClearCustomProvider(pid) => {
      close_dlg(ctx);
      run_cmd_snapshot(ctx, "delete_custom_provider", json!({ "provider_id": pid }));
      ctx.state.lock().unwrap_or_else(|e| e.into_inner()).mg_status = "自定义平台已删除".into();
      refresh_now(ctx);
    }
    DlgAction::ClearAccountData(pid, uuid) => {
      close_dlg(ctx);
      run_cmd(ctx, "clear_account_data", json!({ "provider_id": pid, "uuid": uuid }), move |ctx, res| {
        match res {
          Ok(_) => toast(ctx, "账号本地 Cookie 数据已清除"),
          Err(e) => toast(ctx, &format!("清除失败：{}", e.chars().take(120).collect::<String>())),
        }
        refresh_now(ctx);
      });
    }
    DlgAction::RemoveAccountKeys(keys) => {
      close_dlg(ctx);
      let ctx2 = Arc::clone(ctx);
      for k in keys {
        let (kd, pid, uuid) = split_slot_key(&k);
        if kd == 'a' && !pid.is_empty() && !uuid.is_empty() {
          run_cmd_snapshot(&ctx2, "remove_account", json!({ "providerId": pid, "uuid": uuid }));
        }
      }
      ctx.state.lock().unwrap_or_else(|e| e.into_inner()).mg_status = "已移除所选账号".into();
      refresh_now(ctx);
    }
    DlgAction::PoolDelete(pid) => {
      close_dlg(ctx);
      run_cmd_snapshot(ctx, "delete_proxy_pool", json!({ "pool_id": pid }));
      set_setup_status(ctx, "代理池已删除");
    }
    DlgAction::CacheClear(cat) => {
      close_dlg(ctx);
      do_cache_clear(ctx, cat);
    }
    DlgAction::CacheDelete(fname) => {
      close_dlg(ctx);
      do_cache_delete(ctx, fname);
    }
    DlgAction::CacheDeleteSelected(names) => {
      close_dlg(ctx);
      do_cache_delete_many(ctx, names);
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
    DlgAction::SyncForcePull(slot) => {
      close_dlg(ctx);
      let key = ctx
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .slots
        .get(slot)
        .cloned()
        .flatten()
        .unwrap_or_default();
      let (kind, _, _) = split_slot_key(&key);
      if kind == 'a' || kind == 'g' || kind == 'm' {
        sync_slot_with_window(ctx, slot, None, true);
      }
    }
    DlgAction::SyncForcePhone(_slot) => {
      close_dlg(ctx);
      start_phone_sync(ctx, None, true);
    }
    DlgAction::DirectClear(pid, uuid) => {
      close_dlg(ctx);
      if pid == "cue" {
        run_cmd_snapshot(ctx, "clear_cue_direct_chat", json!({ "uuid": uuid }));
      } else {
        run_cmd_snapshot(ctx, "clear_direct_chat", json!({ "providerId": pid, "uuid": uuid }));
      }
    }
    DlgAction::TopicDelete(pid, uuid, tid) => {
      close_dlg(ctx);
      run_cmd_snapshot(ctx, "delete_direct_chat_topic", json!({ "provider_id": pid, "uuid": uuid, "topic_id": tid }));
    }
    DlgAction::AccountEditField(pid, uuid, field) => {
      let val = input.trim().to_string();
      close_dlg(ctx);
      let snap = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).snapshot.clone().unwrap_or(Value::Null);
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
        // V1.1.18（E21）：保留账号原有的「经中继代理」(proxyViaRelay) 设置，编辑其他字段不得把它冲成 false
        "proxyViaRelay": jb(&acc, "proxyViaRelay"),
      });
      match field.as_str() {
        "alias" => { if val.is_empty() { return; } args["alias"] = json!(val); }
        "proxy_url" => { args["proxyUrl"] = json!(val); }
        "proxy_pool_id" => { args["proxyPoolId"] = json!(val); }
        "timezone" => { args["timezone"] = json!(if val == "跟随系统" { "" } else { val.as_str() }); }
        "launch_lang" => { args["launchLang"] = json!(val); }
        _ => {}
      }
      if field.as_str() == "browser_env" {
        let env = match val.to_lowercase().as_str() {
          "mobile" | "手机" => "mobile",
          "desktop" | "桌面" => "desktop",
          _ => "follow",
        };
        run_cmd_snapshot(ctx, "set_account_browser_env", json!({ "provider_id": pid, "uuid": uuid, "env": env }));
        toast(ctx, "已保存浏览器环境");
        return;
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
        "pickle" => run_cmd_snapshot(ctx, "import_pickle_callback_or_token", json!({ "uuid": uuid, "rawInput": raw })),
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
      mailbox::close_web_window(&id);
      let _ = mailbox::remove_account(&id);
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let key = format!("m:{id}");
        for s in 0..4 {
          if st.slots[s].as_deref() == Some(key.as_str()) {
            st.slots[s] = None;
          }
        }
        st.mail_modes.remove(&id);
        st.mail_active.clear();
        let pinned_key = format!("m:{id}");
        st.prefs.pinned.retain(|k| k != &pinned_key);
        st.prefs_dirty = true;
      }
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
          let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
                  collapsed: false,
                }
              })
              .collect()
          })
          .unwrap_or_default();
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.dlg = DialogState {
        kind: 5,
        title: format!("选择群成员 · {name}"),
        hint: "点成员切换选中（已退出账号不能加入群聊），群名可在此直接修改".into(),
        input: name.clone(),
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
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.prefs.cue_avatars.insert(agent_key, pref);
      st.prefs_dirty = true;
      drop(st);
      ctx.state.lock().unwrap_or_else(|e| e.into_inner()).persist(&ctx.app_data_dir);
      refresh_now(ctx);
    }
    DlgAction::CueNewAgent(uuid) => {
      let name = input.trim().to_string();
      if name.is_empty() {
        toast(ctx, "请输入新 Agent 名称");
        return;
      }
      close_dlg(ctx);
      run_cmd_snapshot(ctx, "create_cue_remote_agent", json!({ "uuid": uuid, "name": name }));
      toast(ctx, "已提交创建 Cue Agent");
    }
    DlgAction::CueGroupRename(uuid, group_id) => {
      let name = input.trim().to_string();
      if name.is_empty() {
        return;
      }
      close_dlg(ctx);
      run_cmd_snapshot(ctx, "rename_cue_agent_group", json!({ "uuid": uuid, "groupId": group_id, "name": name }));
      toast(ctx, "已提交修改群聊名称");
    }
    DlgAction::ProtoFontCustom => {
      let name = input.trim().to_string();
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.prefs.proto_font_custom = Some(name);
        st.prefs.proto_font_family = Some("custom".into());
        st.prefs_dirty = true;
      }
      close_dlg(ctx);
    }
    DlgAction::PicklePhone(uuid) => {
      let phone = input.trim().to_string();
      if phone.is_empty() {
        toast(ctx, "请输入手机号（含国家码，例如 +86 138… 或 +1 …）");
        return;
      }
      let ctx2 = Arc::clone(ctx);
      let phone2 = phone.clone();
      let uuid2 = uuid.clone();
      close_dlg(ctx);
      set_setup_status(ctx, "正在发送 Pickle 短信验证码…");
      run_cmd(&ctx2, "send_pickle_sms_code", json!({ "uuid": uuid2, "phone": phone2 }), move |ctx, res| match res {
        Ok(v) => {
          let msg = v.get("message").and_then(Value::as_str).unwrap_or("验证码已发送").to_string();
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          st.dlg = DialogState {
            kind: 2,
            title: "输入 Pickle 短信验证码".into(),
            text: format!("{} · 手机号 {phone2}", msg),
            input: String::new(),
            ok_text: "登录".into(),
            ..Default::default()
          };
          st.dlg_action = DlgAction::PickleCode(uuid2.clone(), phone2.clone());
          drop(st);
          refresh_now(ctx);
        }
        Err(e) => set_setup_status(ctx, &format!("发送 Pickle 短信验证码失败：{}", e.chars().take(140).collect::<String>())),
      });
    }
    DlgAction::PickleCode(uuid, phone) => {
      let code = input.trim().to_string();
      if code.is_empty() {
        toast(ctx, "请输入短信验证码");
        return;
      }
      close_dlg(ctx);
      run_cmd_snapshot(ctx, "login_pickle_sms_code", json!({ "uuid": uuid, "phone": phone, "code": code }));
    }
    DlgAction::PickleInvite(uuid) => {
      let raw = input.trim().to_string();
      if raw.is_empty() {
        return;
      }
      close_dlg(ctx);
      run_cmd(ctx, "verify_pickle_invite", json!({ "uuid": uuid, "input": raw }), move |ctx, res| match res {
        Ok(v) => {
          let text: String = v.to_string().chars().take(300).collect();
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          st.dlg = DialogState { kind: 1, title: "Pickle 邀请验证结果".into(), text, ok_text: "知道了".into(), ..Default::default() };
          st.dlg_action = DlgAction::None;
          drop(st);
          refresh_now(ctx);
        }
        Err(e) => set_setup_status(ctx, &format!("邀请验证失败：{}", e.chars().take(140).collect::<String>())),
      });
    }
    DlgAction::PickleHeadersJson(uuid) => {
      let raw = input.trim().to_string();
      close_dlg(ctx);
      if raw.is_empty() {
        return;
      }
      run_cmd_snapshot(ctx, "set_pickle_account_settings", json!({ "uuid": uuid, "headers_json": raw }));
      toast(ctx, "已提交 Pickle 请求头设置（含 moltskin 的字样会被核心拦截）");
    }
    DlgAction::PoolRename(pid) => {
      let name = input.trim().to_string();
      if name.is_empty() {
        toast(ctx, "代理池名称不能为空");
        return;
      }
      let pool = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.snapshot
          .as_ref()
          .and_then(|sn| sn.get("proxyPools").and_then(Value::as_array))
          .and_then(|arr| arr.iter().find(|p| jstr(p, "id") == pid.as_str()).cloned())
          .unwrap_or(Value::Null)
      };
      if pool.is_null() {
        close_dlg(ctx);
        return;
      }
      close_dlg(ctx);
      run_cmd_snapshot(
        ctx,
        "save_proxy_pool",
        json!({
          "id": pid,
          "name": name,
          "rawProxies": pool.get("proxies").cloned().unwrap_or(json!([])),
          "timezone": pool.get("timezone").and_then(Value::as_str).unwrap_or(""),
          "accountKeys": pool.get("accountKeys").cloned().unwrap_or(json!([])),
          "subscriptionUrl": pool.get("subscriptionUrl").and_then(Value::as_str).unwrap_or(""),
          "nodeFilter": pool.get("nodeFilter").and_then(Value::as_str).unwrap_or(""),
          "subscriptionNodes": pool.get("subscriptionNodes").cloned().unwrap_or(json!([])),
          "bypassTun": pool.get("bypassTun").and_then(Value::as_bool).unwrap_or(false),
          "dynamicRotating": pool.get("dynamicRotating").and_then(Value::as_bool).unwrap_or(false),
          "enableIpv6": pool.get("enableIpv6").and_then(Value::as_bool).unwrap_or(false)
        }),
      );
      toast(ctx, "代理池已保存");
    }
    _ => {
      close_dlg(ctx);
    }
  }
}

/// V1.1.1 UI-15：把同步配置码编码成二维码 PNG 位图（qrcode 0.14 生成模块矩阵 + image 0.25 写 PNG，
/// 与 alan-core 的 render_qr_svg 用同一默认纠错级别；不引入任何 SVG 渲染库）。
/// 输出：白底黑码、四边各留 4 模块静区、每模块 4px（约 148×148 起，Slint Image 里按 contain 缩放显示）。
fn write_qr_png(text: &str, path: &Path) -> Result<(), String> {
  let code = qrcode::QrCode::new(text.as_bytes()).map_err(|e| e.to_string())?;
  let modules = code.width();
  let colors = code.to_colors();
  let quiet = 4usize;
  let scale = 4usize;
  let dim = ((modules + quiet * 2) * scale) as u32;
  let mut img = image::RgbaImage::from_pixel(dim, dim, image::Rgba([255, 255, 255, 255]));
  for y in 0..modules {
    for x in 0..modules {
      if colors[y * modules + x] == qrcode::Color::Dark {
        for dy in 0..scale {
          for dx in 0..scale {
            let px = ((x + quiet) * scale + dx) as u32;
            let py = ((y + quiet) * scale + dy) as u32;
            img.put_pixel(px, py, image::Rgba([15, 23, 42, 255]));
          }
        }
      }
    }
  }
  img.save(path).map_err(|e| e.to_string())
}

fn cache_cat_label(cat: &str) -> &'static str {
  match cat {
    "image" => "图片",
    "video" => "视频",
    "audio" => "音频",
    "document" => "文档",
    _ => "其他",
  }
}

/// V1.1.1 UI-32：协议缓存单文件预览弹窗（860px · mc-preview-modal）——
/// 通过 load_cached_media（上限 64MB）读取缓存：图片按位图显示，文本 / 文档显示文本预览，
/// 其他二进制提示不支持内嵌预览（点「保存 / 分享」用系统应用打开）。
fn open_media_cache_preview(ctx: &Arc<AppCtx>, filename: &str) {
  let (cat, size, mime) = {
    let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    let it = st.cache_files.iter().find(|x| jstr(x, "filename") == filename).cloned().unwrap_or(Value::Null);
    (
      jstr(&it, "category").to_string(),
      it.get("sizeBytes").and_then(Value::as_u64).unwrap_or(0),
      jstr(&it, "mimeType").to_string(),
    )
  };
  let size_txt = {
    let b = format_bytes(size);
    if b.is_empty() { "0KB".to_string() } else { b }
  };
  let mime_show = if mime.is_empty() { "-".to_string() } else { mime };
  {
    let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    st.cache_preview_file = filename.to_string();
    st.cache_preview_text = "正在读取缓存文件…".to_string();
    st.cache_preview_img_path = None;
    st.dlg = DialogState {
      kind: 9,
      title: filename.to_string(),
      text: format!("{} · {} · {}", cache_cat_label(&cat), size_txt, mime_show),
      hint: String::new(),
      ..Default::default()
    };
    st.dlg_action = DlgAction::None;
  }
  refresh_now(ctx);
  let ctx2 = Arc::clone(ctx);
  let fname = filename.to_string();
  run_cmd(
    &ctx2,
    "load_cached_media",
    json!({ "cache_file": fname.clone(), "max_bytes": 67108864u64 }),
    move |ctx, res| {
      // 用户可能已关掉弹窗或点了别的文件：只在仍预览同一个文件时写入
      let still = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.dlg.kind == 9 && st.cache_preview_file == fname
      };
      if !still {
        return;
      }
      match res {
        Ok(v) => {
          let mime_t = jstr(&v, "mimeType").to_string();
          let text_content = v.get("textContent").and_then(Value::as_str).map(|s| s.to_string());
          let data_b64 = jstr(&v, "dataBase64").to_string();
          let bytes = {
            use base64::Engine as _;
            base64::engine::general_purpose::STANDARD.decode(data_b64.as_bytes()).unwrap_or_default()
          };
          if mime_t.starts_with("image/") && !bytes.is_empty() {
            let ext = if mime_t.contains("png") {
              "png"
            } else if mime_t.contains("jpeg") || mime_t.contains("jpg") {
              "jpg"
            } else if mime_t.contains("gif") {
              "gif"
            } else if mime_t.contains("webp") {
              "webp"
            } else if mime_t.contains("bmp") {
              "bmp"
            } else {
              "bin"
            };
            let p = ctx.app_data_dir.join(format!("cache-preview-{}.{ext}", now_ms()));
            if std::fs::write(&p, &bytes).is_ok() {
              let old = {
                let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                let old = std::mem::replace(&mut st.cache_preview_img_path, Some(p));
                st.cache_preview_text.clear();
                old
              };
              if let Some(old) = old {
                let _ = std::fs::remove_file(old);
              }
            } else {
              ctx.state.lock().unwrap_or_else(|e| e.into_inner()).cache_preview_text = "预览图片写入临时文件失败，请点「保存 / 分享」".to_string();
            }
          } else if let Some(t) = text_content {
            let clipped = if t.chars().count() > 200000 {
              format!("{}\n…", t.chars().take(200000).collect::<String>())
            } else {
              t
            };
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            st.cache_preview_img_path = None;
            st.cache_preview_text = clipped;
          } else if let Ok(t) = String::from_utf8(bytes) {
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            st.cache_preview_img_path = None;
            st.cache_preview_text = t;
          } else {
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            st.cache_preview_img_path = None;
            st.cache_preview_text = "该文件类型不支持内嵌预览，可点下方「保存 / 分享」用系统应用打开。".to_string();
          }
        }
        Err(e) => {
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          st.cache_preview_img_path = None;
          st.cache_preview_text = format!("读取缓存文件失败：{}", e.chars().take(160).collect::<String>());
        }
      }
      refresh_now(ctx);
    },
  );
}

/// V1.1.16（第 6 项）：关闭「协议缓存管理」/ 预览弹窗时，立刻释放列表缩略图与原图预览所占内存。
fn release_cache_modal_caches(ctx: &Arc<AppCtx>) {
  PREVIEW_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
  {
    let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    st.cache_files.clear();
  }
  UI.with(|cell| {
    if let Ok(mut borrow) = cell.try_borrow_mut() {
      if let Some(h) = borrow.as_mut() {
        h.cache_items.clear();
        h.cache_sig.clear();
        if let Some(ui) = h.ui.upgrade() {
          let app = ui.global::<App>();
          app.set_cache_items(ModelRc::new(VecModel::from(Vec::<CacheItem>::new())));
          app.set_cache_preview_img(slint::Image::default());
        }
      }
    }
  });
  // V1.1.18（第 4 项）：关缓存弹窗立刻回收空闲工作集
  trim_working_set();
}

fn close_dlg(ctx: &Arc<AppCtx>) {
  // V1.1.18（D15）：离开代理池编辑页（保存 / 取消 / 删除确认完成）时收尾：清空编辑态 + 取消未完成测速。
  let pool_editing = !ctx.state.lock().unwrap_or_else(|e| e.into_inner()).pool_edit_id.trim().is_empty();
  if pool_editing {
    cancel_proxy_pool_tests(ctx);
    ctx.state.lock().unwrap_or_else(|e| e.into_inner()).pool_edit_id.clear();
  }
  let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
  let release_cache = st.dlg.kind == 9 || st.dlg.kind == 14;
  if st.dlg.kind == 9 {
    PREVIEW_GEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    // 关闭预览弹窗时释放内存里的预览文本 / 图片
    st.cache_preview_text.clear();
    st.cache_preview_img_path = None;
    st.cache_preview_file.clear();
  }
  st.dlg = DialogState::default();
  st.dlg_action = DlgAction::None;
  drop(st);
  if release_cache {
    release_cache_modal_caches(ctx);
  }
  refresh_now(ctx);
}

fn open_auth_menu(ctx: &Arc<AppCtx>, pid: &str, uuid: &str) {
  let short = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).snapshot.clone().map(|s| provider_short(&s, pid)).unwrap_or_default();
  let mk = |id: &str, label: &str, sub: &str, danger: bool| DlgItem {
    id: SharedString::from(id.to_string()),
    label: SharedString::from(label.to_string()),
    sub: SharedString::from(sub.to_string()),
    glyph: SharedString::default(),
    color: avatar_color(pid),
    removable: false,
    checked: false,
    danger,
    collapsed: false,
  };
  let (open_label, token_label, token_sub) = match pid {
    "pickle" => ("谷歌授权登录 Pickle（独立指纹浏览器）", "粘贴 Pickle 回调 URL / Token", "从授权回调地址或 Token 写入登录态"),
    "cue" => ("打开独立指纹浏览器登录 Cue", "粘贴 Cue Token / 回调 URL / Cookie", "示例：cue://...token=... 或 cue_session_id 或 Cookie JSON"),
    "hark" => ("打开独立指纹浏览器登录 Hark", "粘贴 Hark Cookie", "Header / JSON / Netscape 均可"),
    "dot" => ("打开浏览器授权 Dot", "粘贴回调 URL / OpenAI Token", "示例：http://localhost:1455/auth/callback?code=..."),
    "gemini" => ("打开浏览器登录 Gemini", "导入 Cookie（需含 __Secure-1PSID / __Secure-1PSIDTS）", "Header / Netscape / JSON 均可"),
    _ => ("扫码 / 浏览器登录小豆", "导入小豆 Cookie", "Header / JSON / Netscape 均可"),
  };
  let mut items = vec![
    mk("open", open_label, "独立 Moltskin 159 指纹大窗 + 独立代理", false),
    mk("cancel", "取消等待", "停止等待浏览器授权回调", false),
    mk("token", token_label, token_sub, false),
  ];
  match pid {
    "pickle" => {
      items.insert(0, mk("pkl_sms", "短信验证码登录（Pickle 官方 App 画像）", "向手机发送验证码并登录", false));
      items.push(mk("pkl_invite", "验证邀请码 / 邀请链接", "输入邀请码 / 邀请链接验证资格", false));
      items.push(mk("pkl_headers", "请求头高级设置（实时预览 / 自定义额外头）", "核心强制拦截含 moltskin 的 UA / 头值", false));
      items.push(mk("pkl_headers_edit", "编辑自定义请求头 JSON…", "自定义额外请求头（JSON 对象）", false));
      items.push(mk("pkl_build", "同步 Pickle 最新 Build", "拉取官方最新 App 版本画像", false));
    }
    "xiaodou" => {
      items.insert(0, mk("xd_modal", "小豆登录（扫码 / 短信 / 导入 Cookie）", "三 Tab：扫码 2 秒轮询 · 短信验证码 · Cookie 导入", false));
      items.push(mk("xd_sso", "打开小豆 SSO 登录窗口", "独立 Moltskin 159 大窗完成 SSO", false));
    }
    _ => {}
  }
  items.push(mk("logout", "退出登录", "清除该账号登录态（保留账号与数据）", true));
  let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
    let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    (st.dlg.kind, st.dlg_action.clone())
  };
  match &dlg_action {
    // V1.1.1 UI-32：协议缓存列表点选文件 → 打开 860px 单文件预览弹窗
    DlgAction::MediaCacheList if action == "pick" => {
      open_media_cache_preview(ctx, id);
      return;
    }
    DlgAction::PoolEditor(pid) if action == "toggle" => {
      let idx = id.parse::<usize>().ok();
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      let Some(i) = idx else { return };
      let turning_on = st.dlg.items.get(i).map(|x| !x.checked).unwrap_or(false);
      if turning_on {
        let enabled = st.dlg.items.iter().filter(|x| x.checked).count();
        if enabled >= 64 {
          drop(st);
          toast(ctx, "单池运行时最多同时启用前 64 个节点");
          return;
        }
      }
      if let Some(it) = st.dlg.items.get_mut(i) {
        it.checked = !it.checked;
      }
      if let Some(n) = st.pool_edit_nodes.get_mut(i) {
        n["enabled"] = Value::Bool(turning_on);
      }
      let _ = pid;
      drop(st);
      refresh_now(ctx);
      return;
    }
    // V1.1.18（第 17 项）：编辑代理池页「绑定账号」蓝圆勾选列表 —— 勾/取消写回 bind（pid:uuid 列表）
    DlgAction::PoolEditor(_) if action == "bind-toggle" => {
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      let key_id = id.to_string();
      let cur = st.pool_edit_fields.get("bind").cloned().unwrap_or_default();
      let mut parts: Vec<String> = cur
        .split(|c: char| c == ',' || c == ';' || c == '，' || c == '；')
        .map(|x| x.trim().to_string())
        .filter(|x| !x.is_empty())
        .collect();
      if let Some(pos) = parts.iter().position(|x| *x == key_id) {
        parts.remove(pos);
      } else {
        parts.push(key_id);
      }
      st.pool_edit_fields.insert("bind".into(), parts.join(", "));
      drop(st);
      refresh_now(ctx);
      return;
    }
    // V1.1.18（第 17 项）：按过滤词重选 —— 只按「节点过滤关键词」重新勾选（不影响手动节点）
    DlgAction::PoolEditor(_) if action == "filter" => {
      let terms: Vec<String> = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.pool_edit_fields
          .get("nodeFilter")
          .cloned()
          .unwrap_or_default()
          .split(|c: char| c == '|' || c == ',' || c == '，' || c.is_whitespace())
          .map(|s| s.trim().to_lowercase())
          .filter(|s| !s.is_empty())
          .collect()
      };
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      if terms.is_empty() {
        drop(st);
        toast(ctx, "请先填写「节点过滤关键词」");
        return;
      }
      let n_items = st.dlg.items.len();
      for i in 0..n_items {
        let name_l = st.dlg.items[i].label.to_lowercase();
        let v = terms.iter().any(|t| name_l.contains(t));
        st.dlg.items[i].checked = v;
        if let Some(n) = st.pool_edit_nodes.get_mut(i) {
          n["enabled"] = Value::Bool(v);
        }
      }
      drop(st);
      refresh_now(ctx);
      return;
    }
    // V1.1.18（第 17 项）：「删除此代理池」红边按钮 → 二次确认后删除
    DlgAction::PoolEditor(pid) if action == "delete" => {
      let pid = pid.clone();
      let name = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.pool_edit_fields.get("name").cloned().unwrap_or_default()
      };
      let disp = if name.trim().is_empty() { pid.clone() } else { name };
      close_dlg(ctx);
      open_confirm(
        ctx,
        "删除代理池",
        &format!("确定删除代理池「{disp}」吗？绑定该代理池的账号会保留，但不再走该池的线路。"),
        "删除",
        true,
        DlgAction::PoolDelete(pid),
      );
      return;
    }
    // V1.1.9：代理池编辑器 —— 拉取解析节点 / 全选 / 全不选 / 节点测速
    DlgAction::PoolEditor(_) if action == "fetch" => {
      let (sub, filter) = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        (
          st.pool_edit_fields.get("subUrl").cloned().unwrap_or_default(),
          st.pool_edit_fields.get("nodeFilter").cloned().unwrap_or_default(),
        )
      };
      if sub.trim().is_empty() {
        toast(ctx, "请先填写订阅链接或分享节点内容");
        return;
      }
      let terms: Vec<String> = filter
        .split(|c: char| c == '|' || c == ',' || c == '，' || c.is_whitespace())
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
      toast(ctx, "正在拉取解析节点…");
      let ctx2 = Arc::clone(ctx);
      run_cmd(&ctx2, "fetch_subscription_nodes", json!({ "source": sub.trim() }), move |ctx, res| match res {
        Ok(v) => {
          let mut arr = v
            .as_array()
            .cloned()
            .or_else(|| v.get("nodes").and_then(Value::as_array).cloned())
            .unwrap_or_default();
          for (i, n) in arr.iter_mut().enumerate() {
            if jstr(n, "id").is_empty() {
              n["id"] = Value::String(format!("n{}", i));
            }
            if jstr(n, "type").is_empty() {
              n["type"] = Value::String("auto".to_string());
            }
            let name_l = jstr(n, "name").to_lowercase();
            let enabled = terms.is_empty() || terms.iter().any(|t| name_l.contains(t));
            n["enabled"] = Value::Bool(enabled);
          }
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          let n = arr.len();
          st.pool_edit_nodes = arr.clone();
          st.dlg.items = arr
            .iter()
            .enumerate()
            .map(|(i, d)| DlgItem {
              id: SharedString::from(jstr(d, "id").to_string()),
              label: SharedString::from(format!("{}. {}", i + 1, jstr(d, "name"))),
              sub: SharedString::from(jstr(d, "type").to_string()),
              glyph: SharedString::default(),
              color: slint::Color::from_rgb_u8(142, 142, 147),
              removable: false,
              checked: d.get("enabled").and_then(Value::as_bool).unwrap_or(true),
              danger: false,
              collapsed: false,
            })
            .collect();
          st.dlg.hint = format!("共 {n} 个节点 · 单池运行时最多同时启用前 64 个节点");
          drop(st);
          refresh_now(ctx);
        }
        Err(e) => {
          toast(ctx, &format!("拉取订阅失败：{}", e.chars().take(120).collect::<String>()));
        }
      });
      return;
    }
    DlgAction::PoolEditor(_) if action == "all" || action == "none" => {
      let on = action == "all";
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      let n_items = st.dlg.items.len();
      for i in 0..n_items {
        let v = on && i < 64;
        st.dlg.items[i].checked = v;
        if let Some(n) = st.pool_edit_nodes.get_mut(i) {
          n["enabled"] = Value::Bool(v);
        }
      }
      drop(st);
      refresh_now(ctx);
      return;
    }
    DlgAction::PoolEditor(_) if action == "test" || action == "test-raw" || action == "test-sub" => {
      let (manual_text, all_nodes, bypass, ipv6) = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        (
          st.pool_edit_fields.get("manual").cloned().unwrap_or_default(),
          st.pool_edit_nodes.clone(),
          st.pool_edit_toggles.get("bypassTun").copied().unwrap_or(true),
          st.pool_edit_toggles.get("enableIpv6").copied().unwrap_or(false),
        )
      };
      let raw: Vec<String> = manual_text
        .lines()
        .map(|x| x.trim().to_string())
        .filter(|x| !x.is_empty())
        .collect();
      let nodes = if action == "test-raw" { Vec::new() } else { all_nodes };
      let raw_use = if action == "test-sub" { Vec::new() } else { raw };
      if action == "test-raw" && raw_use.is_empty() {
        toast(ctx, "请先在「手动节点」填写至少一条代理地址");
        return;
      }
      if action == "test-sub" && nodes.is_empty() {
        toast(ctx, "请先拉取或导入订阅节点");
        return;
      }
      let prov = default_test_provider_id(ctx);
      let pool_id_now = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.pool_edit_id.clone()
      };
      start_pool_test_run(ctx, prov, pool_id_now, raw_use, nodes, bypass, ipv6, true);
      return;
    }
    DlgAction::CueTabAdd(uuid) if action == "pick" => {
      let uid = id.to_string();
      let (pid, uuid) = ("cue".to_string(), uuid.clone());
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let snap = st.snapshot.clone().unwrap_or(Value::Null);
        let mut name = uid.clone();
        let mut ch = false;
        if let Some(acc) = snap_account(&snap, "cue", &uuid) {
          if let Some(ag) = acc.get("cueAgents").and_then(Value::as_array).and_then(|a| a.iter().find(|x| jstr(x, "agentUid") == uid)) {
            name = jstr(ag, "name").to_string();
            ch = jb(ag, "isChannel");
          }
        }
        let key = format!("cue:{uuid}");
        let entry = st.prefs.cue_tabs.entry(key).or_default();
        if !entry.iter().any(|t| t.uid == uid) {
          entry.push(CueTab { uid: uid.clone(), name, channel: ch });
        }
        st.prefs_dirty = true;
      }
      drop(pid);
      close_dlg(ctx);
      run_cmd_snapshot(ctx, "select_cue_agent", json!({ "uuid": uuid, "agentUid": uid }));
      return;
    }
    DlgAction::SplitPicker(slot) if action == "pick" => {
      let slot = *slot;
      let key = id.to_string();
      close_dlg(ctx);
      if key.starts_with("a:") || key.starts_with("g:") || key.starts_with("m:") {
        open_key_in_slot(ctx, slot, &key);
      }
      return;
    }
    DlgAction::CueAgentPick(_, _) if action == "pick" => {
      let label = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.dlg.items.iter().find(|it| it.id == id).map(|it| it.label.to_string()).unwrap_or_default()
      };
      close_dlg(ctx);
      open_avatar_picker(ctx, id, &label);
      return;
    }
    DlgAction::KernelUiTemplatePick(_) if action == "pick" => {
      let uuid_c = id.to_string();
      close_dlg(ctx);
      let ctx2 = Arc::clone(ctx);
      run_cmd(&ctx2, "extract_fp_browser_ui_template", json!({ "uuid": uuid_c }), move |ctx, res| match res {
        Ok(v) => {
          let ov = v.get("overrides").cloned().unwrap_or(json!({}));
          let pretty = serde_json::to_string_pretty(&ov).unwrap_or_else(|_| "{}".into());
          ctx.state.lock().unwrap_or_else(|e| e.into_inner()).setup_inputs.insert("ui_json".into(), pretty);
          set_setup_status(ctx, "已读取模板到界面样式 JSON（点「仅保存」或「保存并应用到全部账号」生效）");
        }
        Err(e) => set_setup_status(ctx, &format!("读取模板失败：{}", e.chars().take(140).collect::<String>())),
      });
      return;
    }
    DlgAction::ProtoFontPick if action == "pick" => {
      let fid = id.to_string();
      if fid == "custom" {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let cur = st.prefs.proto_font_custom.clone().unwrap_or_default();
        st.dlg = DialogState {
          kind: 2,
          title: "自定义协议聊天字体".into(),
          text: "输入本机已安装的字体名（例如 HarmonyOS Sans SC / Microsoft YaHei）".into(),
          input: cur,
          ok_text: "应用".into(),
          ..Default::default()
        };
        st.dlg_action = DlgAction::ProtoFontCustom;
        drop(st);
        refresh_now(ctx);
        return;
      }
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.prefs.proto_font_family = Some(fid);
        st.prefs_dirty = true;
      }
      close_dlg(ctx);
      return;
    }
    DlgAction::ProtoSizePick if action == "pick" => {
      if let Ok(n) = id.parse::<u8>() {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.prefs.proto_font_size = Some(n.clamp(12, 24));
        st.prefs_dirty = true;
      }
      close_dlg(ctx);
      return;
    }
    DlgAction::SoundPick if action == "pick" => {
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.setup_inputs.insert("set_sound_preset".to_string(), id.to_string());
        st.prefs.sound_preset = Some(id.to_string());
        st.prefs_dirty = true;
      }
      close_dlg(ctx);
      handle_setup_action(ctx, "sound_apply", "");
      return;
    }
    DlgAction::CueGroupMembers(uuid, group_id) if action == "kick" => {
      run_cmd_snapshot(
        ctx,
        "remove_cue_group_member",
        json!({ "uuid": uuid, "groupId": group_id, "agentId": id }),
      );
      return;
    }
    DlgAction::PickleHeadersView(_) => {
      close_dlg(ctx);
      return;
    }
    DlgAction::AccountEdit(pid, uuid) if action == "pick" && id == "proxy_test" => {
      let (proxy_url, pool_id, pool_node, via_relay, acc_uuid) = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(snap) = st.snapshot.as_ref() else { return };
        let Some(acc) = snap_account(snap, &pid, &uuid) else { return };
        (
          jstr(acc, "proxyUrl").to_string(),
          acc.get("proxyPoolId").and_then(Value::as_str).unwrap_or("").to_string(),
          acc.get("proxyPoolNodeId").and_then(Value::as_str).unwrap_or("").to_string(),
          jb(acc, "proxyViaRelay"),
          uuid.clone(),
        )
      };
      let ctx2 = Arc::clone(ctx);
      run_cmd(
        &ctx2,
        "test_account_proxy",
        json!({
          "provider_id": pid, "proxy_url": proxy_url, "account_uuid": acc_uuid,
          "proxy_pool_id": pool_id, "proxy_pool_node_id": pool_node, "proxy_via_relay": via_relay,
        }),
        move |ctx, res| match res {
          Ok(v) => {
            let ms = v.get("latencyMs").or_else(|| v.get("latency_ms")).and_then(Value::as_u64).unwrap_or(0);
            let ip = v.get("exitIp").or_else(|| v.get("ip")).and_then(Value::as_str).unwrap_or("");
            let loc = v.get("exitLocation").or_else(|| v.get("location")).and_then(Value::as_str).unwrap_or("");
            let msg = if ms > 0 {
              format!("代理连通 · {ms} ms{}{}", if ip.is_empty() { String::new() } else { format!(" · 出口 IP {ip}") }, if loc.is_empty() { String::new() } else { format!("（{loc}）") })
            } else {
              "代理连通".to_string()
            };
            toast(ctx, &msg);
          }
          Err(e) => {
            let msg = e.chars().take(120).collect::<String>();
            push_app_toast(ctx, &format!("代理测试失败：{msg}"));
          }
        },
      );
      return;
    }
    DlgAction::AccountEdit(pid, uuid) if action == "pick" && id == "fp_rotate" => {
      run_cmd_snapshot(ctx, "rotate_fp_seed", json!({ "provider_id": pid, "uuid": uuid, "auth_only": false }));
      toast(ctx, "已生成新的指纹种子（FP#）");
      return;
    }
    DlgAction::AccountEdit(pid, uuid) if action == "pick" && id == "fp_copy" => {
      let fp = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(snap) = st.snapshot.as_ref() else { return };
        snap_account(snap, &pid, &uuid).map(|a| {
          jstr(a, "fpSeed").to_string()
        }).unwrap_or_default()
      };
      let (label, cur) = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st
          .dlg
          .items
          .iter()
          .find(|it| it.id == id)
          .map(|it| (it.label.to_string(), it.sub.to_string()))
          .unwrap_or((id.to_string(), String::new()))
      };
      let _ = fp;
      copy_text(&cur);
      toast(ctx, "已复制指纹种子");
      let _ = label;
      return;
    }
    DlgAction::AccountEdit(pid, uuid) if action == "pick" => {
      let (label, cur) = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st
          .dlg
          .items
          .iter()
          .find(|it| it.id == id)
          .map(|it| (it.label.to_string(), it.sub.to_string()))
          .unwrap_or((id.to_string(), String::new()))
      };
      let cur = if cur == "（未设置）" { String::new() } else { cur };
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
      let snap = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).snapshot.clone().unwrap_or(Value::Null);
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
        "pkl_sms" => {
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          st.dlg = DialogState {
            kind: 2,
            title: "Pickle 短信登录 · 输入手机号".into(),
            text: "手机号（含国家码，例如 +86 138… 或 +1 …）".into(),
            input: String::new(),
            ok_text: "发送验证码".into(),
            ..Default::default()
          };
          st.dlg_action = DlgAction::PicklePhone(uuid_c);
          drop(st);
          refresh_now(ctx);
        }
        "pkl_invite" => {
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          st.dlg = DialogState {
            kind: 2,
            title: "Pickle 邀请验证".into(),
            text: "粘贴邀请码或邀请链接".into(),
            input: String::new(),
            ok_text: "验证".into(),
            ..Default::default()
          };
          st.dlg_action = DlgAction::PickleInvite(uuid_c);
          drop(st);
          refresh_now(ctx);
        }
        "pkl_headers" => {
          close_dlg(ctx);
          let ctx2 = Arc::clone(ctx);
          let uuid_h = uuid_c.clone();
          run_cmd(&ctx2, "get_pickle_effective_headers", json!({ "uuid": uuid_h }), move |ctx, res| match res {
            Ok(v) => {
              let mut items: Vec<DlgItem> = Vec::new();
              if let Some(obj) = v.as_object() {
                for (k, val) in obj {
                  let vs = val.as_str().map(|x| x.to_string()).unwrap_or_else(|| val.to_string());
                  items.push(DlgItem {
                    id: SharedString::from(k.clone()),
                    label: SharedString::from(k.clone()),
                    sub: SharedString::from(vs.chars().take(140).collect::<String>()),
                    glyph: SharedString::default(),
                    color: avatar_color("pickle"),
                    removable: false,
                    checked: false,
                    danger: false,
                    collapsed: false,
                  });
                }
              } else {
                items.push(DlgItem { id: "raw".into(), label: "请求头预览".into(), sub: SharedString::from(v.to_string().chars().take(600).collect::<String>()), glyph: SharedString::default(), color: avatar_color("pickle"), removable: false, checked: false, danger: false, collapsed: false });
              }
              let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
              st.dlg = DialogState { kind: 3, title: "Pickle 生效请求头（实时预览）".into(), hint: "UA 动态对齐官方 App 版本；含 moltskin 的 UA / 头值一律被核心拒绝。点空白关闭。".into(), items, ..Default::default() };
              st.dlg_action = DlgAction::PickleHeadersView(uuid_h.clone());
              drop(st);
              refresh_now(ctx);
            }
            Err(e) => toast(ctx, &format!("读取请求头失败：{}", e.chars().take(120).collect::<String>())),
          });
        }
        "pkl_headers_edit" => {
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          st.dlg = DialogState {
            kind: 2,
            title: "编辑 Pickle 自定义请求头".into(),
            text: "JSON 对象，例如 {\"X-Trace\":\"1\"}（留空 = 清除自定义头）".into(),
            input: String::new(),
            ok_text: "保存".into(),
            ..Default::default()
          };
          st.dlg_action = DlgAction::PickleHeadersJson(uuid_c);
          drop(st);
          refresh_now(ctx);
        }
        "pkl_build" => {
          close_dlg(ctx);
          run_cmd_snapshot(ctx, "sync_pickle_latest_build", json!({ "uuid": uuid_c }));
        }
        "xd_modal" => {
          open_xiaodou_dialog(ctx, &uuid_c);
        }
        "xd_sso" => {
          close_dlg(ctx);
          run_cmd_snapshot(ctx, "open_xiaodou_sso_login", json!({ "uuid": uuid_c }));
        }
        "xd_sms" => {
          close_dlg(ctx);
          toast(ctx, "小豆短信登录：请先点「打开小豆 SSO 登录窗口」或「扫码登录」，验证码登录由官方登录页完成");
        }
        "open" => {
          close_dlg(ctx);
          match pid_c.as_str() {
            "pickle" => run_cmd_snapshot(ctx, "start_pickle_browser_login", json!({ "uuid": uuid_c })),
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
            "pickle" => ("pickle", "粘贴 Pickle 回调 URL / Token", "从授权回调地址或 Token 写入登录态"),
            "cue" => ("token", "粘贴 Cue Token / 回调 URL / Cookie", "示例：cue://...token=... 或 cue_session_id 或 Cookie JSON"),
            "dot" => ("dot", "粘贴回调 URL / OpenAI Token", "示例：http://localhost:1455/auth/callback?code=..."),
            _ => ("cookie", "粘贴 Cookie", "Header / JSON / Netscape 均可"),
          };
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
            "pickle" => run_cmd_snapshot(ctx, "logout_pickle_account", json!({ "uuid": uuid_c })),
            "hark" | "gemini" => {
              run_cmd_snapshot(ctx, "clear_account_data", json!({ "provider_id": pid_c, "uuid": uuid_c }));
              toast(ctx, "已退出登录并清除该账号本机登录数据");
            }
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
      open_confirm(
        ctx,
        "删除自定义平台",
        "确定删除该自定义平台吗？会同时移除该平台下的账号条目（仅从 Alan 本机移除，不会删除远端网站账号），且无法撤销。",
        "删除平台",
        true,
        DlgAction::ClearCustomProvider(id.to_string()),
      );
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
    let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
  let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
  for a in new_atts.drain(..) {
    if st.attachments[slot].len() >= 6 {
      toast_locked(&mut st, "最多添加 6 个附件");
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
fn is_binary_ext(ext: &str) -> bool {
  matches!(
    ext,
    "7z" | "zip" | "rar" | "gz" | "tgz" | "bz2" | "xz" | "tar" | "zst"
      | "exe" | "dll" | "so" | "dylib" | "msi" | "apk" | "ipa" | "bin" | "dat" | "class" | "jar" | "o" | "a" | "lib" | "pdb"
      | "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "tif" | "tiff" | "heic" | "psd"
      | "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "odt" | "ods" | "odp" | "pages" | "numbers" | "key"
      | "mp3" | "wav" | "flac" | "aac" | "m4a" | "ogg" | "opus" | "wma"
      | "mp4" | "mov" | "avi" | "mkv" | "webm" | "wmv" | "flv" | "m4v"
      | "ttf" | "otf" | "woff" | "woff2" | "eot"
      | "sqlite" | "db" | "mdb" | "iso" | "dmg" | "img" | "vhd" | "swf" | "wasm" | "pyc" | "rlib" | "rmeta" | "onnx" | "safetensors" | "gguf"
  )
}

fn is_text_ext(ext: &str) -> bool {
  matches!(
    ext,
    "txt" | "text" | "md" | "markdown" | "rst" | "log" | "csv" | "tsv" | "json" | "jsonl" | "jsonc" | "xml" | "html" | "htm" | "xhtml" | "css" | "scss" | "less" | "sass"
      | "js" | "mjs" | "cjs" | "jsx" | "ts" | "tsx" | "vue" | "svelte" | "py" | "pyi" | "rb" | "php" | "go" | "rs" | "java" | "kt" | "kts" | "scala" | "swift" | "m" | "mm" | "c" | "cc" | "cpp" | "cxx" | "h" | "hh" | "hpp" | "cs" | "vb" | "lua" | "pl" | "r" | "dart" | "sh" | "bash" | "zsh" | "bat" | "cmd" | "ps1" | "sql" | "yaml" | "yml" | "toml" | "ini" | "cfg" | "conf" | "env" | "properties" | "gradle" | "makefile" | "cmake" | "dockerfile" | "gitignore" | "diff" | "patch" | "tex" | "bib" | "srt" | "vtt" | "ass" | "svg" | "proto" | "graphql" | "gql" | "nsi" | "nsh" | "slint" | "tex" | "asc" | "pem" | "crt"
  )
}

fn ext_of_name(name: &str) -> String {
  name.rsplit('.').next().unwrap_or("").to_ascii_lowercase()
}

/// TL-13 sniffBytesLookBinary：4096 字节嗅探（NUL / 非法 UTF-8 / U+FFFD / 控制字符比例）
fn sniff_bytes_look_binary(bytes: &[u8]) -> bool {
  let head = &bytes[..bytes.len().min(4096)];
  if head.is_empty() {
    return false;
  }
  if head.contains(&0) {
    return true;
  }
  match std::str::from_utf8(head) {
    Ok(s) => {
      let total = s.chars().count().max(1);
      let bad = s
        .chars()
        .filter(|c| {
          let u = *c as u32;
          (*c == '\u{FFFD}') || ((u < 0x20) && *c != '\n' && *c != '\r' && *c != '\t' && *c != '\x0c')
        })
        .count();
      (bad as f64) / (total as f64) > 0.02
    }
    Err(_) => true,
  }
}

/// TL-13 textLooksBinary：全文兜底（控制字符 > 2% 或 U+FFFD 比例 > 2%）
fn text_looks_binary(s: &str) -> bool {
  let total = s.chars().count().max(1);
  let bad = s
    .chars()
    .filter(|c| {
      let u = *c as u32;
      (*c == '\u{FFFD}') || ((u < 0x20) && *c != '\n' && *c != '\r' && *c != '\t' && *c != '\x0c')
    })
    .count();
  (bad as f64) / (total as f64) > 0.02
}

/// TL-13 isTextFile：按扩展名先判二进制/文本集合，其余靠 4KB 嗅探
fn classify_text_file(name: &str, bytes: &[u8]) -> bool {
  let ext = ext_of_name(name);
  if !ext.is_empty() {
    if is_binary_ext(&ext) {
      return false;
    }
    if is_text_ext(&ext) {
      return !sniff_bytes_look_binary(bytes);
    }
  }
  if sniff_bytes_look_binary(bytes) {
    return false;
  }
  std::str::from_utf8(bytes).map(|s| !text_looks_binary(s)).unwrap_or(false)
}

/// TL-13 sanitizeDocSnippet：去控制字符 / 压空白 / 截 140 字
fn sanitize_doc_snippet(raw: &str) -> String {
  let cleaned: String = raw
    .chars()
    .map(|c| {
      let u = c as u32;
      if (u < 0x20 && c != '\n' && c != '\r' && c != '\t') || c == '\u{FFFD}' { ' ' } else { c }
    })
    .collect();
  let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
  collapsed.chars().take(140).collect()
}

fn read_files_as_attachments(paths: Vec<PathBuf>) -> (Vec<PendingAtt>, Vec<String>) {
  use base64::Engine as _;
  let mut out: Vec<PendingAtt> = Vec::new();
  let mut skipped: Vec<String> = Vec::new();
  if paths.len() > 6 {
    skipped.push("最多附加 6 个文件".to_string());
  }
  for path in paths.into_iter().take(6) {
    let name = path
      .file_name()
      .map(|n| n.to_string_lossy().to_string())
      .filter(|s| !s.is_empty())
      .unwrap_or_else(|| "附件".to_string());
    let Ok(meta) = std::fs::metadata(&path) else {
      skipped.push(format!("读取文件「{name}」失败"));
      continue;
    };
    if !meta.is_file() {
      continue;
    }
    let size = meta.len();
    if size > 50 * 1024 * 1024 {
      skipped.push(format!("「{name}」超过 50MB，已跳过"));
      continue;
    }
    let Ok(bytes) = std::fs::read(&path) else {
      skipped.push(format!("读取文件「{name}」失败"));
      continue;
    };
    let mime = mime_from_name(&name).to_string();
    let data_base64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
    // TL-13：纯文本附件以文本内联进消息（[附件: 名] + ```ext 围栏），其余按二进制附件卡片发送
    let kind = if classify_text_file(&name, &bytes) { "text" } else { kind_from_mime(&mime) }.to_string();
    out.push(PendingAtt {
      id: String::new(),
      name,
      mime: if kind == "text" { "text/plain;inline".to_string() } else { mime },
      size,
      data_base64,
      kind,
    });
  }
  (out, skipped)
}

fn send_message(ctx: &Arc<AppCtx>, slot: usize, text: &str) {
  // IX-22 submitGate：附件仍在读取 → 记住待发送文本，读完后自动发送（防重复点击）
  {
    let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    let reading = st.attachments[slot].iter().any(|x| x.kind == "reading");
    if reading {
      st.pending_send[slot] = Some(text.to_string());
      toast_locked(&mut st, "附件读取中，读取完成后自动发送…");
      drop(st);
      refresh_now(ctx);
      return;
    }
  }
  let (key, quote, atts, draft_cleared) = {
    let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
  // V1.1.5：防连发 / 去重守卫（同一槽发送中锁定；2.5s 内同会话完全相同的非空文本直接拦截）
  {
    let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    if st.send_inflight[slot] {
      // 把刚刚取走的草稿与附件放回去，避免丢草稿
      if st.drafts.get(&key).map(|d| d.is_empty()).unwrap_or(true) {
        st.drafts.insert(key.clone(), text.to_string());
      }
      st.attachments[slot] = atts;
      st.quotes[slot] = quote;
      drop(st);
      toast_on_ui(ctx, "上一条还在发送中，请稍候");
      refresh_now(ctx);
      return;
    }
    let txt = text.trim();
    if !txt.is_empty() {
      let dup = st.last_send_at[slot]
        .map(|t| t.elapsed() < Duration::from_millis(2500) && st.last_send_text[slot] == txt)
        .unwrap_or(false);
      if dup {
        // 2.5s 内重复提交同一文本：静默拦截，仍清空输入框
        drop(st);
        refresh_now(ctx);
        return;
      }
    }
    st.send_inflight[slot] = true;
    st.last_send_text[slot] = txt.to_string();
    st.last_send_at[slot] = Some(Instant::now());
  }
  let mut content = match &quote {
    Some(q) => build_quoted_content(&q.sender, &q.text, text),
    None => text.to_string(),
  };
  // TL-13：纯文本附件作为 [附件: 名] + ```ext 内联进正文；二进制附件继续走 attachments 字段
  let mut binary_atts: Vec<&PendingAtt> = Vec::new();
  for a in &atts {
    if a.kind == "text" {
      use base64::Engine as _;
      if let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(a.data_base64.as_bytes()) {
        if let Ok(body) = String::from_utf8(raw) {
          let ext = ext_of_name(&a.name);
          let ext = if ext.is_empty() { "txt".to_string() } else { ext };
          if !content.is_empty() {
            content.push_str("\n\n");
          }
          content.push_str(&format!("[附件: {}]\n```{}\n{}\n```", a.name, ext, body.trim_end_matches('\n')));
        }
      }
    } else {
      binary_atts.push(a);
    }
  }
  let attachments_json: Vec<Value> = binary_atts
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
  // IX-23 乐观上屏：先插入我方气泡 + 思考中占位，正式快照回显后自动移除；失败回滚草稿与附件
  let opt_id = format!("optim-{}", now_ms());
  {
    let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    st.optimistic.entry(key.clone()).or_default().push(Optimistic {
      id: opt_id.clone(),
      content: content.clone(),
      created: now_ms(),
      att_names: atts.iter().map(|a| a.name.clone()).collect(),
    });
  }
  let (kind, a, b) = split_slot_key(&key);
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
      run_send_with_rollback(ctx, "send_direct_message", args, key.clone(), slot, text.to_string(), atts, opt_id);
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
      run_send_with_rollback(ctx, "send_group_message", args, key.clone(), slot, text.to_string(), atts, opt_id);
    }
    _ => {}
  }
}

/// IX-23：发送失败 → 移除乐观气泡、还原草稿与附件、stageError + 全局 toast；成功 → 应用快照（回显后 prune 乐观条目）
fn run_send_with_rollback(ctx: &Arc<AppCtx>, cmd: &'static str, args: Value, key: String, slot: usize, text: String, atts: Vec<PendingAtt>, opt_id: String) {
  let ctx2 = Arc::clone(ctx);
  run_cmd(&ctx2, cmd, args, move |ctx, res| {
    {
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.send_inflight[slot] = false;
    }
    match &res {
      Ok(_) => {
        maybe_apply_snapshot_result(ctx, &res);
      }
      Err(e) => {
        let msg = e.chars().take(120).collect::<String>();
        {
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          if let Some(list) = st.optimistic.get_mut(&key) {
            list.retain(|o| o.id != opt_id);
            if list.is_empty() {
              st.optimistic.remove(&key);
            }
          }
          if st.drafts.get(&key).map(|d| d.is_empty()).unwrap_or(true) {
            st.drafts.insert(key.clone(), text.clone());
          }
          if !atts.is_empty() {
            let cur = st.attachments[slot].clone();
            let mut merged = atts.clone();
            merged.extend(cur);
            st.attachments[slot] = merged;
          }
          st.slot_hint[slot] = Some((false, format!("发送失败：{msg}")));
        }
        push_app_toast(ctx, &format!("发送失败：{msg}"));
      }
    }
    refresh_now(ctx);
  });
}

// ---------------------------------------------------------------------------
// 事件（由 main.rs 的订阅循环调用）
// ---------------------------------------------------------------------------
/// 播放回复提示音（Windows 用系统提示音 MessageBeep 兜底；预设映射不同提示音型）
pub fn play_notify_sound(preset: &str) {
  #[cfg(windows)]
  crate::win32_frame::notify_beep(preset);
  #[cfg(not(windows))]
  let _ = preset;
}

/// `ai-reply-notify` 事件：本地消息提醒 / 提示音开关打开时播放提示音（与 v39.7.5 store.ts 一致）
pub fn handle_ai_reply_notify(ctx: &Arc<AppCtx>, payload: &Value) {
  let (local_on, notify_on, sound_on, preset, hide_detail) = {
    let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    let s = st.snapshot.as_ref().and_then(|sn| sn.get("settings")).cloned().unwrap_or(Value::Null);
    let preset = sound_preset_of(&st, &s);
    (
      s.get("localReplyNotifyEnabled").and_then(Value::as_bool).unwrap_or(true),
      s.get("replyNotificationEnabled").and_then(Value::as_bool).unwrap_or(true),
      s.get("replySoundEnabled").and_then(Value::as_bool).unwrap_or(true),
      preset,
      st.prefs.notify_hide_detail.unwrap_or(false),
    )
  };
  if !local_on {
    return;
  }
  let play = payload.get("playSound").and_then(Value::as_bool).unwrap_or(true);
  if play && sound_on && preset != "silent" {
    play_notify_sound(&preset);
  }
  if !notify_on {
    return;
  }
  let only_bg = payload.get("onlyWhenBackground").and_then(Value::as_bool).unwrap_or(false);
  let focused = payload.get("windowFocused").and_then(Value::as_bool).unwrap_or(false);
  let show_popup = payload.get("showPopup").and_then(Value::as_bool).unwrap_or(true);
  if !show_popup || (only_bg && focused) {
    return;
  }
  // IX-17：同一批次多会话新回复聚合（title=第一个会话名 +N-1；body=第一条新回复最后 assistant 文本 ≤80 字）
  let pid = jstr(payload, "providerId").to_string();
  let uuid = jstr(payload, "accountUuid").to_string();
  let gid = jstr(payload, "groupId").to_string();
  let (conv_name, body_snip) = {
    let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    let snap = st.snapshot.clone().unwrap_or(Value::Null);
    let name = if !gid.is_empty() {
      snap_group(&snap, &gid).map(|g| jstr(g, "name").to_string()).filter(|x| !x.trim().is_empty()).unwrap_or_else(|| "群聊".to_string())
    } else {
      snap_account(&snap, &pid, &uuid).map(alias_of).unwrap_or_else(|| "AI".to_string())
    };
    let conv_key = if !gid.is_empty() { format!("group:{gid}") } else { format!("direct:{pid}:{uuid}") };
    let mut last_text = String::new();
    for m in conv_messages(&snap, &conv_key).iter().rev() {
      if jstr(m, "role") == "user" {
        continue;
      }
      let c = jstr(m, "content").trim().to_string();
      if !c.is_empty() {
        last_text = c;
        break;
      }
      let mc = m.get("media").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0);
      if mc > 0 {
        last_text = "[附件]".to_string();
        break;
      }
    }
    if last_text.is_empty() {
      last_text = jstr(payload, "body").trim().to_string();
      if last_text.is_empty() {
        last_text = "收到新回复".to_string();
      }
    }
    let snip = if hide_detail {
      "发来一条新消息".to_string()
    } else {
      last_text.chars().take(80).collect::<String>()
    };
    (name, snip)
  };
  {
    let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    st.notify_batch.push((conv_name, body_snip));
    if st.notify_armed {
      return;
    }
    st.notify_armed = true;
  }
  let ctx2 = Arc::clone(ctx);
  ctx.rt.spawn(async move {
    tokio::time::sleep(Duration::from_millis(300)).await;
    let _ = slint::invoke_from_event_loop(move || {
      let (batch, skip) = {
        let mut st = ctx2.state.lock().unwrap_or_else(|e| e.into_inner());
        st.notify_armed = false;
        let b = std::mem::take(&mut st.notify_batch);
        let skip = st.notify_last.map(|t| t.elapsed() < Duration::from_millis(1200)).unwrap_or(false);
        if !skip {
          st.notify_last = Some(Instant::now());
        }
        (b, skip)
      };
      if skip || batch.is_empty() {
        return;
      }
      let first_name = batch[0].0.clone();
      let title = if batch.len() > 1 { format!("{} +{}", first_name, batch.len() - 1) } else { first_name };
      let body = batch[0].1.clone();
      alan_core::mailbox::show_system_notification(&title, &body);
    });
  });
}

/// V1.1.1：流式文本缓存硬上限（超过即剔除最旧条目，防止久聊内存无限涨）
const STREAM_MAX_ENTRIES: usize = 200;
/// V1.1.1：流式刷 UI 合并节流窗口（winit-software 软件渲染下不逐 token 全量 refresh）
const STREAM_REFRESH_MIN_MS: u64 = 80;

/// V1.1.1：快照里已不在 sending/streaming/queued 的消息（落盘 Done / 报错 / 停止）→ 清掉对应流式缓存。
fn prune_done_streams(st: &mut AppState) {
  if st.stream.is_empty() && st.stream_keys.is_empty() {
    return;
  }
  let active: HashSet<String> = {
    let Some(snap) = st.snapshot.as_ref() else { return };
    let mut active: HashSet<String> = HashSet::new();
    let mut collect = |msgs: &Vec<Value>| {
      for m in msgs {
        if matches!(jstr(m, "status"), "sending" | "streaming" | "queued") {
          let id = jstr(m, "id");
          if !id.is_empty() {
            active.insert(id.to_string());
          }
        }
      }
    };
    if let Some(groups) = snap.get("groupChats").and_then(Value::as_array) {
      for g in groups {
        if let Some(msgs) = g.get("messages").and_then(Value::as_array) {
          collect(msgs);
        }
      }
    }
    if let Some(chats) = snap.get("cueDirectChats").and_then(Value::as_array) {
      for c in chats {
        if let Some(msgs) = c.get("messages").and_then(Value::as_array) {
          collect(msgs);
        }
      }
    }
    active
  };
  st.stream.retain(|k, _| active.contains(k));
  st.stream_keys.retain(|k| active.contains(k));
}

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
  let due = {
    let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    if !st.stream.contains_key(&msg_id) {
      st.stream_keys.push(msg_id.clone());
    }
    st.stream.insert(msg_id.clone(), content);
    // V1.1.1：硬上限 200 条，超了剔除最旧条目（按首次出现顺序）
    while st.stream_keys.len() > STREAM_MAX_ENTRIES {
      let oldest = st.stream_keys.remove(0);
      st.stream.remove(&oldest);
    }
    st.stream_dirty = true;
    let now = Instant::now();
    let due = st
      .stream_last_refresh
      .map(|t| now.duration_since(t) >= Duration::from_millis(STREAM_REFRESH_MIN_MS))
      .unwrap_or(true);
    if due {
      st.stream_last_refresh = Some(now);
      st.stream_dirty = false;
    }
    due
  };
  // V1.1.1：合并节流——80ms 内最多 refresh 一次；最后一帧由 tick_ui（250ms 节拍）兜底冲刷，不丢字。
  // refresh_now 对同一槽位且 id 序列一致的消息模型走增量 set_row_data，只重绘正文变化的这一条气泡。
  if due {
    refresh_now(ctx);
  }
}

pub fn on_snapshot_event(ctx: &Arc<AppCtx>, payload: Value) {
  let snap = if payload.get("accounts").is_some() {
    payload
  } else if let Some(inner) = payload.get("snapshot").cloned() {
    inner
  } else {
    payload
  };
  {
    let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    st.boot_loading = false;
    st.boot_error.clear();
  }
  apply_snapshot(ctx, snap);
  crate::startup_mark("snapshot_applied");
  refresh_now(ctx);
  crate::startup_mark("first_screen_painted");
}

/// 全局左下角错误 toast（对齐 v39.7.5 .app-toast：6s 自动消失，可点整块或 × 关闭）
pub fn push_app_toast(ctx: &Arc<AppCtx>, msg: &str) {
  let m = msg.chars().take(300).collect::<String>();
  let ctx2 = Arc::clone(ctx);
  let _ = slint::invoke_from_event_loop(move || {
    {
      let mut st = ctx2.state.lock().unwrap_or_else(|e| e.into_inner());
      // V1.1.3：同一条错误 1.5s 内重复到达不再重置计时（避免键入/刷新时同一条提示闪跳）
      if let Some((prev, at)) = &st.app_toast {
        if prev == &m && at.elapsed() < Duration::from_millis(1500) {
          return;
        }
      }
      st.app_toast = Some((m.clone(), Instant::now()));
      st.boot_loading = false;
      if st.snapshot.is_none() {
        st.boot_error = m.clone();
      }
    }
    refresh_now(&ctx2);
  });
}

pub fn refresh_fp_state_for(ctx: &Arc<AppCtx>, uuid: &str) {
  refresh_fp_state(ctx, uuid);
}

pub fn refresh_latencies(ctx: &Arc<AppCtx>) {
  run_cmd(ctx, "get_account_proxy_latencies", json!({ "force": false }), move |ctx, res| {
    if let Ok(v) = res {
      if let Some(arr) = v.as_array() {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
  let slot = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).active_slot.min(3);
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
    let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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

/// V1.1.20：窗口最小化空闲时的极轻节拍 —— 只保留邮件后台轮询检查（不触发任何 UI 刷新 / 几何上报 / 遍历）。
pub fn minimized_idle_tick(ctx: &Arc<AppCtx>) {
  mail_poll_tick(ctx);
}

pub fn tick_ui(ctx: &Arc<AppCtx>) {
  // 250ms 节拍：清理过期 toast、持久化 dirty 偏好
  let mut changed = false;
  {
    let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, at)) = &st.toast {
      if at.elapsed() >= Duration::from_millis(1400) {
        st.toast = None;
        changed = true;
      }
    }
    if let Some((_, at)) = &st.app_toast {
      if at.elapsed() >= Duration::from_millis(6000) {
        st.app_toast = None;
        changed = true;
      }
    }
    if let Some((_, at)) = &st.switching {
      if at.elapsed() >= Duration::from_millis(1500) {
        st.switching = None;
        changed = true;
      }
    }
    if st.setup_status_at.map(|t| t.elapsed() >= Duration::from_millis(2500)).unwrap_or(false) {
      st.setup_status_at = None;
      if !st.setup_status.is_empty() {
        st.setup_status.clear();
        changed = true;
      }
    }
    if st.prefs_dirty {
      st.persist(&ctx.app_data_dir);
    }
    // V1.1.1：流式节流兜底——最后一帧 token 在 80ms 窗口后由节拍冲刷，确保不丢最后一个字
    if st.stream_dirty
      && st
        .stream_last_refresh
        .map(|t| t.elapsed() >= Duration::from_millis(STREAM_REFRESH_MIN_MS))
        .unwrap_or(true)
    {
      st.stream_dirty = false;
      st.stream_last_refresh = Some(Instant::now());
      changed = true;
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
    group: SharedString::default(),
    collapsed: false,
    danger: kind == 6,
  }
}

fn srow_g(group: &str, kind: i32, id: &str, label: &str, sub: &str, value: &str, on: bool, disabled: bool) -> SetupRow {
  let mut r = srow(kind, id, label, sub, value, on, disabled);
  r.group = SharedString::from(group.to_string());
  r
}

fn format_kernel_status(v: &Value) -> String {
  let installed = jb(v, "installed");
  if !installed {
    return "未安装指纹内核".to_string();
  }
  let label = if !jstr(v, "version").is_empty() {
    jstr(v, "version").to_string()
  } else if !jstr(v, "currentLabel").is_empty() {
    jstr(v, "currentLabel").to_string()
  } else {
    jstr(v, "assetTag").to_string()
  };
  let mut s = if label.is_empty() { "已安装".to_string() } else { label };
  if jb(v, "needsUpgrade") {
    s.push_str(" · 需要升级");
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

/// V1.1.4：同步内容 10 项勾选位图（bit0=文字, bit1..9=图片/视频/音频/Word/PPT/Excel/PDF/压缩包/其他附件）
fn sync_flags_of(st: &AppState, snap: &Value) -> i32 {
  let content = snap.pointer("/settings/cfSync/content").cloned().unwrap_or(Value::Null);
  let chat_media_on = content.get("chatMedia").and_then(Value::as_bool).unwrap_or(true);
  let kinds = content.get("chatMediaKinds").cloned().unwrap_or(Value::Null);
  let chat_text_on = st
    .setup_toggles
    .get("cfc:chatText")
    .copied()
    .unwrap_or_else(|| content.get("chatText").and_then(Value::as_bool).unwrap_or(true));
  let mut flags: i32 = if chat_text_on { 1 } else { 0 };
  for (i, (k, _)) in PROTO_SYNC_MEDIA_KINDS.iter().enumerate() {
    let on = st
      .setup_toggles
      .get(&format!("cfc:{k}"))
      .copied()
      .unwrap_or_else(|| chat_media_on && kinds.get(*k).and_then(Value::as_bool).unwrap_or(true));
    if on {
      flags |= 1 << (i + 1);
    }
  }
  flags
}

fn sync_rows(st: &AppState, snap: &Value) -> Vec<SetupRow> {
  let mut r: Vec<SetupRow> = Vec::new();
  let cf = snap.get("cfSyncStatus").cloned().unwrap_or(Value::Null);
  let enabled = jb(&cf, "enabled");
  let connected = jb(&cf, "connected");
  let wd = snap.pointer("/settings/webdav").cloned().unwrap_or(Value::Null);
  let gd_authorized = !wd.get("gdriveRefreshToken").and_then(Value::as_str).unwrap_or("").is_empty();
  let tog = |id: &str, def: bool| -> bool { st.setup_toggles.get(id).copied().unwrap_or(def) };
  let flags = sync_flags_of(st, snap);
  let sel_count: i32 = (0..10).map(|i| ((flags >> i) & 1) as i32).sum();

  // ===== 面板 2：Google Drive 同步 =====
  let gd_hint = if gd_authorized { "● 已授权 >" } else { "● 未授权 >" };
  r.push(srow_g("gdrive", 0, "hdr_gdrive", "谷歌云盘同步 (Google Drive)", gd_hint, "", false, false));
  let gd_status = format!(
    "{} · 上次同步 {}",
    if gd_authorized { "已授权（有 refresh_token）" } else { "未授权：填 OAuth Client ID / Secret 后点「浏览器授权登录 Google Drive」" },
    {
      let ts = wd.get("lastSyncAtMs").and_then(Value::as_u64).unwrap_or(0);
      if ts > 0 { format_conv_time(ts) } else { "—".to_string() }
    }
  );
  r.push(srow_g("gdrive", 3, "gd_state", "授权状态", "", &gd_status, false, false));
  r.push(srow_g("gdrive", 5, "gd_client_id", "OAuth Client ID", "", st.setup_inputs.get("gd_client_id").map(|s| s.as_str()).unwrap_or_else(|| wd.get("gdriveClientId").and_then(Value::as_str).unwrap_or("")), false, false));
  r.push(srow_g("gdrive", 5, "gd_client_secret", "OAuth Client Secret", "", st.setup_inputs.get("gd_client_secret").map(|s| s.as_str()).unwrap_or_else(|| wd.get("gdriveClientSecret").and_then(Value::as_str).unwrap_or("")), false, false));
  r.push(srow_g("gdrive", 5, "gd_pass", "同步加密口令（至少 10 个字符）", "", "", false, false));
  r.push(srow_g("gdrive", 2, "gd_inc_proxy", "包含代理配置", "上传 / 拉取包含代理与代理池配置", "", tog("gd_inc_proxy", true), false));
  r.push(srow_g("gdrive", 2, "gd_inc_full", "包含完整配置", "上传 / 拉取包含完整浏览器环境配置", "", tog("gd_inc_full", true), false));
  r.push(srow_g("gdrive", 4, "gd_oauth", "浏览器授权登录 Google Drive", "", "", false, false));
  r.push(srow_g("gdrive", 4, "gd_save", "保存云盘同步配置", "", "", false, false));
  r.push(srow_g("gdrive", 4, "gd_push", "上传到谷歌云盘", "", "", false, false));
  r.push(srow_g("gdrive", 4, "gd_pull", "从谷歌云盘拉取并合并", "", "", false, false));
  r.push(srow_g("gdrive", 4, "gd_test", "测试连接", "", "", false, false));
  let wd_status = wd.get("lastSyncStatus").and_then(Value::as_str).unwrap_or("");
  if !wd_status.is_empty() {
    r.push(srow_g("gdrive", 1, "", "", &format!("云盘最近状态：{wd_status}"), "", false, false));
  }

  // ===== 面板 3（V1.1.12 整合）：本地备份与导出 —— 展开后分两块：① 手动 .maam 加密备份　② 导出聊天记录（Markdown） =====
  r.push(srow_g("backup", 0, "hdr_backup", "加密备份文件（导入 / 导出）", "本地 .maam 文件 >", "", false, false));
  r.push(srow_g("backup", 32, "sub_backup_maam", "① 手动 .maam 加密备份（含配置码 · 导出 / 导入）", "", "", false, false));
  r.push(srow_g("backup", 1, "", "", "云同步配置码（电脑端 → 手机一键带入谷歌云盘授权）：", "", false, false));
  r.push(srow_g("backup", 17, "cfg_uri", "同步配置码（maam-cloud-cfg://… · 也可直接粘贴手机端配置码）", "", st.setup_inputs.get("cfg_uri").map(|s| s.as_str()).unwrap_or(""), false, false));
  r.push(srow_g("backup", 4, "cfg_qr", "生成同步配置码（写入上方输入框并显示二维码）", "", "", false, false));
  if st.sync_qr_path.as_ref().map(|p| p.exists()).unwrap_or(false) || !st.sync_qr_uri.is_empty() {
    r.push(srow_g("backup", 16, "sync_qr", "", "", "", false, false));
  }
  r.push(srow_g("backup", 4, "cfg_import", "导入配置码并立即拉取", "", "", false, false));
  r.push(srow_g("backup", 5, "bk_pass", "备份口令（至少 10 个字符）", "", "", false, false));
  r.push(srow_g("backup", 2, "bk_inc_proxy", "包含代理配置", "导出 .maam 时一并加密代理与代理池配置", "", tog("bk_inc_proxy", true), false));
  r.push(srow_g("backup", 7, "bk_export", "导出加密备份（.maam）", "", "", false, false));
  r.push(srow_g("backup", 4, "bk_import", "导入 .maam 文件并合并", "", "", false, false));

  // ===== 附加面板：允许补回本机已删内容 / 导出聊天记录 =====
  r.push(srow_g("restore", 0, "hdr_restore", "允许补回本机已删内容", "", "", false, false));
  r.push(srow_g("restore", 1, "", "", "本机主动删除的账号与消息只记录在本机（不会发给另一台设备，也不改云端数据）。清空这份记录后，下次同步会把它们从另一台设备补回来。", "", false, false));
  r.push(srow_g("restore", 6, "allow_restore", "允许补回本机已删内容", "", "", false, false));

  r
}

/// 同步内容 10 项复选里的 9 类媒体/附件（第 10 项是「文字」）
const PROTO_SYNC_MEDIA_KINDS: &[(&str, &str)] = &[
  ("image", "图片"),
  ("video", "视频"),
  ("audio", "音频"),
  ("word", "Word"),
  ("ppt", "PPT"),
  ("excel", "Excel"),
  ("pdf", "PDF"),
  ("archive", "压缩包"),
  ("other", "其他附件"),
];

const REPLY_SOUND_PRESETS: &[(&str, &str)] = &[
  ("classic", "经典嘀"),
  ("dingdong", "清脆叮咚"),
  ("marimba", "柔和木琴"),
  ("bubble", "轻气泡啵"),
  ("droplet", "清澈水滴"),
  ("piano", "钢琴轻敲"),
  ("blip", "电子哔哔"),
  ("chime", "风铃三音"),
  ("thump", "低沉咚声"),
  ("chirp", "雀跃上扬"),
  ("silent", "静音"),
];

/// 前端 11 档提示音 → 核心 reply_sound_preset 4 值枚举（crystal/pop/marimba/piano）的安全映射
fn core_sound_preset(preset: &str) -> &'static str {
  match preset {
    "marimba" | "thump" => "marimba",
    "bubble" | "droplet" => "pop",
    "piano" | "blip" => "piano",
    _ => "crystal",
  }
}

fn sound_preset_of(st: &AppState, s: &Value) -> String {
  if let Some(p) = st.setup_inputs.get("set_sound_preset") {
    return p.clone();
  }
  if let Some(p) = st.prefs.sound_preset.as_ref() {
    return p.clone();
  }
  s.get("replySoundPreset").and_then(Value::as_str).unwrap_or("classic").to_string()
}


fn count_json_keys(raw: &str) -> usize {
  serde_json::from_str::<Value>(raw)
    .ok()
    .and_then(|v| v.as_object().map(|o| o.len()))
    .unwrap_or(0)
}

fn load_kernel_extra(ctx: &Arc<AppCtx>) {
  let go = {
    let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    if st.ui_prefs_loaded {
      false
    } else {
      st.ui_prefs_loaded = true;
      true
    }
  };
  if !go {
    return;
  }
  let ctx2 = Arc::clone(ctx);
  run_cmd(&ctx2, "get_fp_window_layout_pref", json!({}), move |ctx, res| {
    if let Ok(v) = res {
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.win_layout = Some(v.clone());
      st.setup_toggles.insert("kn_win_force".into(), v.get("forceLayout").and_then(Value::as_bool).unwrap_or(true));
      st.setup_toggles.insert("kn_win_stagger".into(), v.get("stagger").and_then(Value::as_bool).unwrap_or(true));
      st.setup_inputs.insert("kn_win_w".into(), v.get("width").and_then(Value::as_i64).unwrap_or(1280).to_string());
      st.setup_inputs.insert("kn_win_h".into(), v.get("height").and_then(Value::as_i64).unwrap_or(820).to_string());
      st.setup_inputs.insert("kn_win_x".into(), v.get("x").and_then(Value::as_i64).unwrap_or(0).to_string());
      st.setup_inputs.insert("kn_win_y".into(), v.get("y").and_then(Value::as_i64).unwrap_or(0).to_string());
      st.setup_inputs.insert("kn_win_step".into(), v.get("step").and_then(Value::as_i64).unwrap_or(28).to_string());
      st.setup_inputs.insert("kn_win_pos".into(), v.get("positionMode").and_then(Value::as_str).unwrap_or("center").to_string());
    }
    refresh_now(ctx);
  });
  let ctx3 = Arc::clone(ctx);
  run_cmd(&ctx3, "get_fp_browser_ui_prefs", json!({}), move |ctx, res| {
    if let Ok(v) = res {
      let overrides = v.get("overrides").cloned().unwrap_or(json!({}));
      let pretty = serde_json::to_string_pretty(&overrides).unwrap_or_else(|_| "{}".to_string());
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.setup_inputs.insert("ui_json".into(), pretty);
      let has_quick = overrides.get("tab_search.pinned_to_tabstrip").and_then(Value::as_bool) == Some(false);
      st.setup_toggles.insert("ui_quick_toggle".into(), has_quick);
    }
    refresh_now(ctx);
  });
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
  let lang_now = sval("language", "zh-CN");
  let sound_preset_now = sound_preset_of(st, &s);
  let sound_preset_label = REPLY_SOUND_PRESETS
    .iter()
    .find(|(k, _)| *k == sound_preset_now)
    .map(|(_, l)| l.to_string())
    .unwrap_or_else(|| "经典嘀".to_string());

  // ================= 常规 =================
  // V1.1.4：按 v39.7.5 GeneralPane 分组（界面与语言 / 消息提醒 / 系统与托盘），无意义折叠壳全部去掉
  r.push(srow_g("general", 0, "grp_general_ui", "界面与语言", "", "", false, false));
  r.push(srow_g("general", 23, "seg_lang", "界面语言", "", &lang_now, false, false));
  r.push(srow_g("general", 23, "seg_zoom", "界面缩放", "", &zoom_now, false, false));
  r.push(srow_g("general", 5, "set_shortcut", "全局呼出 / 隐藏快捷键", "", st.setup_inputs.get("set_shortcut").cloned().unwrap_or_else(|| sval("globalShortcut", "")).as_str(), false, false));
  r.push(srow_g("general", 5, "set_download_dir", "文件下载位置", "", st.setup_inputs.get("set_download_dir").cloned().unwrap_or_else(|| sval("downloadDirectory", "")).as_str(), false, false));
  r.push(srow_g("general", 4, "set_pick_dir", "选择下载文件夹…", "", "", false, false));
  r.push(srow_g("general", 4, "set_reset_dir", "恢复默认下载目录", "", "", false, false));

  r.push(srow_g("general", 0, "grp_general_notify", "消息提醒与提示音", "", "", false, false));
  r.push(srow_g("general", 2, "set_local_notify", "本地消息提醒（回复到达本地提示 / 通知）", "", "", flag("localReplyNotifyEnabled", "set_local_notify", true), false));
  r.push(srow_g("general", 2, "set_reply_notify", "消息提醒：本地通知", "", "", flag("replyNotificationEnabled", "set_reply_notify", true), false));
  r.push(srow_g("general", 2, "set_notify_bg", "仅后台时弹通知", "", "", flag("notifyOnlyWhenBackground", "set_notify_bg", false), false));
  r.push(srow_g("general", 2, "set_notify_hide", "隐藏通知内容（类似微信）", "开启后通知只显示发件人/账号名，正文固定为「发来一条新消息」", "", flag("", "set_notify_hide", false), false));
  r.push(srow_g("general", 2, "set_sound_on", "收到回复时播放提示音", "选择 AI 回复到达时的提示音音色，切换后立即生效", "", flag("replySoundEnabled", "set_sound_on", true), false));
  r.push(srow_g("general", 4, "sound_pick", "提示音音色", "", &sound_preset_label, false, false));
  r.push(srow_g("general", 4, "sound_test", "试听当前提示音", "", "", false, false));
  // V1.1.12（第 10 项）：全协议主动消息轮询开关 + 间隔（不发消息也能主动收到对方消息；不含 Pickle）
  r.push(srow_g("general", 2, "set_proto_poll", "全协议主动消息轮询（不发消息也能收到对方消息）", "对在线且有登录态的 Muse / Hark / Cue / Dot / 小豆 / Gemini 账号每 2–3 分钟错峰增量拉取；遇 429 自动退避、无新消息静默跳过、不写假提示（不含 Pickle）", "", flag("protocolPollEnabled", "set_proto_poll", true), false));
  let poll_secs_now = snap.pointer("/settings/protocolPollIntervalSecs").and_then(Value::as_u64).unwrap_or(150);
  r.push(srow_g("general", 23, "seg_proto_poll", "主动轮询间隔", "", &poll_secs_now.to_string(), false, false));

  r.push(srow_g("general", 0, "grp_general_sys", "系统与托盘", "", "", false, false));
  r.push(srow_g("general", 2, "set_min_tray", "关闭主窗口时最小化到系统托盘", "", "", flag("minimizeToTray", "set_min_tray", true), false));
  r.push(srow_g("general", 2, "set_prevent_sleep", "防止电脑休眠（运行期间保持系统唤醒）", "", "", flag("preventSleep", "set_prevent_sleep", false), false));
  r.push(srow_g("general", 2, "set_proto_transport", "启用内置协议传输（纯协议收发，不依赖网页）", "", "", flag("enableProtocolTransport", "set_proto_transport", true), false));
  let shortcut_note = if jb(snap, "globalShortcutActive") {
    format!("快捷键已注册生效 · 语言 {} · 主题 {}", lang_now, st.prefs.theme.clone().unwrap_or_else(|| "light".into()))
  } else {
    format!("快捷键未注册：{}", snap.get("globalShortcutError").and_then(Value::as_str).unwrap_or("（保存后生效）"))
  };
  r.push(srow_g("general", 3, "set_status", "当前状态", "", &shortcut_note, false, false));
  r.push(srow_g("general", 7, "set_save", "保存设置（写入并生效）", "", "", false, false));

  // ================= 外观 =================
  let dark_now = st.prefs.theme.as_deref() == Some("dark");
  r.push(srow_g("appearance", 0, "grp_appearance_theme", "外观主题", "", "", false, false));
  r.push(srow_g("appearance", 23, "seg_theme", "主题", "macOS 风格极简界面：纯实底不透明（零毛玻璃），浅色 / 深色两套配色。", if dark_now { "dark" } else { "light" }, false, false));
  r.push(srow_g("appearance", 0, "grp_appearance_dock", "底部 Dock", "", "", false, false));
  r.push(srow_g("appearance", 2, "set_show_dock", "显示底部 Dock", "关闭后为聊天与分屏腾出更多高度（设置入口在左侧竖栏）", "", st.prefs.show_dock.unwrap_or(true), false));
  r.push(srow_g("appearance", 0, "grp_appearance_font", "协议聊天字体格式与字号", "", "", false, false));
  r.push(srow_g("appearance", 10, "proto_preview", "你好，这是协议聊天的字体预览。The quick brown fox jumps over the lazy dog 0123456789", "", "", false, false));
  r.push(srow_g("appearance", 4, "proto_font_pick", "协议聊天字体", "作用于协议聊天 / 群聊所有气泡正文（对齐 v39.7.5 15 种预设 + 自定义字体）", &proto_font_family_label(st), false, false));
  r.push(srow_g("appearance", 4, "proto_size_pick", "协议聊天字号", "12 – 24px（默认 14px）", &format!("{}px", proto_font_size_clamped(st)), false, false));

  // ================= 电脑指纹内核 =================
  r.push(srow_g("kernel", 0, "grp_kernel_current", "当前内核", "", "", false, false));
  let kinfo = if st.kernel_info.is_empty() { "点下方「检查当前内核状态」读取".to_string() } else { st.kernel_info.clone() };
  // V1.1.5：当前内核行只显示版本号（不带长路径），右侧按钮可打开所在文件夹
  r.push(srow_g("kernel", 3, "kn_info", "当前内核", "", &kinfo, false, false));
  if st.kernel_path != "" {
    r.push(srow_g("kernel", 4, "kn_open_dir", "打开内核所在文件夹", "", "", false, false));
  }
  r.push(srow_g("kernel", 4, "kn_status", "检查当前内核状态", "", "", false, false));
  r.push(srow_g("kernel", 0, "grp_kernel_switch", "切换 / 替换内核", "", "", false, false));
  r.push(srow_g("kernel", 4, "kn_list", "扫描已安装内核", "", "", false, false));
  r.push(srow_g("kernel", 7, "kn_install", "自动下载指纹内核", "", "", false, false));
  r.push(srow_g("kernel", 4, "kn_import", "手动导入内核 zip", "", "", false, false));
  r.push(srow_g("kernel", 4, "kn_check", "检查内核更新", "", "", false, false));
  r.push(srow_g("kernel", 4, "kn_update_install", "下载并安装已发现的内核更新", "", "", false, false));
  r.push(srow_g("kernel", 0, "grp_kernel_clean", "内核清理与维护", "", "", false, false));
  r.push(srow_g("kernel", 4, "kn_cache", "一键清内核缓存", "", "", false, false));
  r.push(srow_g("kernel", 4, "kn_old_scan", "扫描旧内核残留", "", "", false, false));
  r.push(srow_g("kernel", 6, "kn_old_remove", "一键清理旧内核", "", "", false, false));
  // 默认窗口位置与大小（v39.7.5 KernelModal：强制排布 / 宽高 / 起始位置 / 多窗阶梯错位）
  let tog_k = |id: &str, def: bool| -> bool { st.setup_toggles.get(id).copied().unwrap_or(def) };
  let inp_k = |id: &str, def: &str| -> String { st.setup_inputs.get(id).cloned().unwrap_or_else(|| def.to_string()) };
  r.push(srow_g("kernel", 0, "grp_kernel_win", "默认窗口位置与大小（独立指纹浏览器窗口）", "", "", false, false));
  r.push(srow_g("kernel", 1, "", "", "独立原生浏览器窗口打开时的默认位置与大小。只作用于新打开的窗口，不会移动正在使用的窗口，也绝不改账号资料、Cookie、代理、时区与 FP # 种子。", "", false, false));
  r.push(srow_g("kernel", 2, "kn_win_force", "每次打开强制按此样式排布（含老账号）", "开启：所有账号每次打开都按下面的宽高、起始位置与阶梯排布；关闭：仅新账号用默认 1280×820 + 阶梯，老账号沿用 Chrome 自己记住的位置。", "", tog_k("kn_win_force", true), false));
  r.push(srow_g("kernel", 5, "kn_win_w", "默认宽度（DIP）", "", &inp_k("kn_win_w", "1280"), false, false));
  r.push(srow_g("kernel", 5, "kn_win_h", "默认高度（DIP）", "", &inp_k("kn_win_h", "820"), false, false));
  let pos_mode = inp_k("kn_win_pos", "center");
  r.push(srow_g("kernel", 23, "seg_win_pos", "起始位置", "", &pos_mode, false, false));
  r.push(srow_g("kernel", 5, "kn_win_x", "手动起始 X（屏幕坐标 DIP）", "", &inp_k("kn_win_x", "0"), false, pos_mode != "manual"));
  r.push(srow_g("kernel", 5, "kn_win_y", "手动起始 Y（屏幕坐标 DIP）", "", &inp_k("kn_win_y", "0"), false, pos_mode != "manual"));
  r.push(srow_g("kernel", 2, "kn_win_stagger", "多窗自动阶梯错开", "超过屏幕工作区右边/底边会自动换行并回绕，绝不超出屏幕与任务栏", "", tog_k("kn_win_stagger", true), false));
  r.push(srow_g("kernel", 5, "kn_win_step", "阶梯步长（DIP）", "", &inp_k("kn_win_step", "36"), false, false));
  r.push(srow_g("kernel", 7, "kn_win_save", "保存窗口布局设置", "", "", false, false));
  // 统一浏览器界面样式
  r.push(srow_g("kernel", 0, "grp_kernel_ui", "统一浏览器界面样式", "", "", false, false));
  r.push(srow_g("kernel", 2, "ui_quick_toggle", "快捷开关：隐藏左上角「标签页搜索」按钮", "", "", tog_k("ui_quick_toggle", true), false));
  r.push(srow_g("kernel", 15, "ui_json", "界面样式 JSON（overrides 键值对）", "", st.setup_inputs.get("ui_json").map(|s| s.as_str()).unwrap_or(""), false, false));
  r.push(srow_g("kernel", 12, "ui_kv_count", "当前自定义覆盖项", "", &format!("{} 项", count_json_keys(st.setup_inputs.get("ui_json").map(|s| s.as_str()).unwrap_or(""))), false, false));
  r.push(srow_g("kernel", 14, "ui_warn", "被保护的界面键（如搜索/地址栏安全布局）会被护栏拒绝；只改界面外观，绝不动指纹。", "", "", false, false));
  r.push(srow_g("kernel", 4, "ui_tpl_pick", "读取某账号界面为模板…", "", "", false, false));
  r.push(srow_g("kernel", 4, "ui_save", "仅保存界面样式", "", "", false, false));
  r.push(srow_g("kernel", 7, "ui_apply_all", "保存并应用到全部账号", "", "", false, false));
  r.push(srow_g("kernel", 1, "", "", "所有内核操作都保留全部指纹、Cookie、登录态与配置；切换内核只改当前内核选择。", "", false, false));

  // ================= 手机指纹内核（V1.1.9：严格 3 张卡） =================
  let mob_list_v: Option<Value> = st
    .setup_inputs
    .get("mob_presets_list")
    .and_then(|raw| serde_json::from_str::<Value>(raw).ok());
  let mob_presets: Vec<Value> = mob_list_v
    .as_ref()
    .and_then(|v| v.get("presets").and_then(Value::as_array).cloned())
    .unwrap_or_default();
  let mob_default_id = mob_list_v
    .as_ref()
    .and_then(|v| v.get("default").and_then(Value::as_str).map(|s| s.to_string()))
    .unwrap_or_default();
  let mut mob_def_label = String::new();
  let mut mob_def_platform = String::new();
  for p in &mob_presets {
    if jstr(p, "id") == mob_default_id {
      mob_def_label = jstr(p, "label").to_string();
      mob_def_platform = jstr(p, "platform").to_string();
    }
  }
  if mob_def_label.is_empty() {
    mob_def_label = "Android 15 · Google Pixel 9".to_string();
  }
  if mob_def_platform.is_empty() {
    mob_def_platform = "android:15.0.0:arm64:Pixel 9".to_string();
  }
  let mob_platform_line = format!("--moltskin-platform={}", mob_def_platform);
  // V1.1.10：顶部说明（对照黄金参考图），确保「手机指纹内核」进入即有完整内容、绝不再白板
  r.push(srow_g(
    "mobile",
    1,
    "mob_intro",
    "",
    "全软件唯一集中管理手机型号、预设与参数的地方：所有设为「手机」的平台或账号，打开网页时都套用这里「当前默认手机预设」的参数。桌面指纹参数零改动，绝不追加任何新参数。",
    "",
    false,
    false,
  ));
  // 卡 1：当前默认手机预设 + 等宽 --moltskin-platform ｜ 右侧绿色「当前默认」
  r.push(srow_g("mobile", 26, "mob_default", &mob_def_label, &mob_platform_line, "", true, false));
  // 卡 2：手机预设（共 N 套）｜ 右侧 当前默认：xxx ›（点开在内部展开预设列表）
  let mob_open = st.setup_toggles.get("mob_presets_open").copied().unwrap_or(false);
  r.push(srow_g(
    "mobile",
    27,
    "mob_presets_hdr",
    &format!("手机预设（共 {} 套）", mob_presets.len()),
    &mob_def_label,
    if mob_open { "1" } else { "0" },
    false,
    false,
  ));
  if mob_open {
    for p in &mob_presets {
      let pid = jstr(p, "id").to_string();
      let label = jstr(p, "label").to_string();
      let platform = jstr(p, "platform").to_string();
      let sm = jstr(p, "screenMetrics").to_string();
      let is_def = pid == mob_default_id;
      let src = jstr(p, "source").to_string();
      let official = p.get("official").and_then(Value::as_bool).unwrap_or(false) || src == "official";
      let sub = if official {
        format!("官方 · {} · {}", platform, sm)
      } else {
        format!("常用 · {} · {}", platform, sm)
      };
      r.push(srow_g("mobile", 18, &pid, &label, &sub, "", is_def, false));
    }
  }
  // 卡 3：获取官方推荐 + 2 行灰字 ｜ 右侧白底描边按钮
  let mob_reco_note = st.setup_inputs.get("mobile_reco_note").cloned().unwrap_or_default();
  let mob_fetch_sub = if mob_reco_note.is_empty() {
    "仅在点击时联网读取一次 yushui2022/Moltskin-Browser 官方仓库的 chromium_presets.py 与 config.py，解析最新的 Android / iOS 预设；平时绝不后台联网、绝不定时搜索。".to_string()
  } else {
    mob_reco_note
  };
  r.push(srow_g("mobile", 29, "mob_fetch", "获取官方推荐", &mob_fetch_sub, "", false, false));
  // 高级：JSON 编辑（默认可展开，保存 / 恢复默认保留）
  let mob_json_open = st.setup_toggles.get("mob_json_open").copied().unwrap_or(false);
  r.push(srow_g("mobile", 4, "mob_json_toggle", if mob_json_open { "收起手机内核配置 JSON" } else { "手机内核配置 JSON（高级）" }, "", "", false, false));
  if mob_json_open {
    r.push(srow_g("mobile", 15, "mob_json", "手机内核配置 JSON（可改后保存）", "", st.setup_inputs.get("mob_json").map(|s| s.as_str()).unwrap_or(""), false, false));
  }
  // V1.1.18（D13）：底部两按钮改为紧凑并排（蓝底 保存配置 + 红边 恢复默认）
  r.push(srow_g("mobile", 33, "mob_save", "保存配置", "恢复默认", "mob_reset", false, false));

  // ================= 代理池 =================
  // V1.1.8：「新建代理池」挪到列表最上面（紧凑横栏 [名称][订阅链接(可选)][+ 新建] + 全部健康检查），去掉底部大蓝条与多余「应用」；
  //         每个代理池 = 单行紧凑条（左 名称 + 灰字 节点数 · 订阅状态 ｜ 右 [测速][节点][编辑][导入][删除] 同行）
  let pools = snap.get("proxyPools").and_then(Value::as_array).cloned().unwrap_or_default();
  let pool_name_in = st.setup_inputs.get("pool_name").cloned().unwrap_or_default();
  let pool_sub_in = st.setup_inputs.get("pool_sub").cloned().unwrap_or_default();
  r.push(srow_g("proxy", 25, "pool_new", "", &pool_sub_in, &pool_name_in, false, false));
  r.push(srow_g("proxy", 1, "", "", "自动健康检查与轮询隔离 · 新建后可点「节点 / 导入」管理节点", "", false, false));
  for p in &pools {
    let pid = jstr(p, "id").to_string();
    let name = jstr(p, "name").to_string();
    let nodes = p.get("subscriptionNodes").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0)
      + p.get("proxies").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0);
    let tz = p.get("timezone").and_then(Value::as_str).unwrap_or("");
    let sub = p.get("subscriptionUrl").and_then(Value::as_str).unwrap_or("");
    let status = if sub.is_empty() { "未配置订阅".to_string() } else { "已配置订阅".to_string() };
    r.push(srow_g("proxy", 19, &pid, name.as_str(), &status, &format!("{nodes} 节点"), false, false));
    let _ = tz;
  }
  if let Some(hr) = st.setup_inputs.get("health_result") {
    r.push(srow_g("proxy", 1, "health_result", "", "", hr.as_str(), false, false));
  }

  // ================= 后台优化 =================
  r.push(srow_g("optimize", 0, "grp_optimize", "后台优化（Chromium 后台降耗）", "", "", false, false));
  r.push(srow_g("optimize", 1, "", "", "把网页账号一键转为协议模式 / 优化后台 Chromium 资源占用（关闭后台计时器节流、GPU 降级等）。只改浏览器内核启动参数，绝不动指纹。", "", false, false));
  r.push(srow_g("optimize", 4, "opt_all", "一键全转协议 / 全优化（全部网页账号）", "", "", false, false));
  r.push(srow_g("optimize", 4, "opt_health", "检查账号代理健康状态", "", "", false, false));
  if let Some(hr) = st.setup_inputs.get("health_result") {
    r.push(srow_g("optimize", 1, "health_result", "", "", hr.as_str(), false, false));
  }

  // ================= 协议缓存 =================
  r.push(srow_g("cache", 0, "grp_cache_overview", "容量总览与上限设置", "", "", false, false));
  let cov = st.setup_inputs.get("cache_overview").cloned().unwrap_or_else(|| "点「刷新缓存概览」查看占用与上限。".to_string());
  // UI-32：mc-stats 三张统计卡（文件数 / 占用 / 上限）
  if let Some(ov) = st.setup_inputs.get("cache_stats").cloned() {
    if let Ok(v) = serde_json::from_str::<Value>(&ov) {
      r.push(srow_g("cache", 13, "mc_stat_files", "文件数", &format!("{}", v.get("files").and_then(Value::as_u64).unwrap_or(0)), &format!("/ 上限 {}", v.get("maxFiles").and_then(Value::as_u64).unwrap_or(0)), false, false));
      r.push(srow_g("cache", 13, "mc_stat_bytes", "占用体积", &format_bytes(v.get("bytes").and_then(Value::as_u64).unwrap_or(0)), "本地缓存", false, false));
      r.push(srow_g("cache", 13, "mc_stat_limit", "体积上限", &format!("{} MB", v.get("maxMb").and_then(Value::as_u64).unwrap_or(0)), &v.get("dir").and_then(Value::as_str).unwrap_or("").to_string(), false, false));
    }
  }
  r.push(srow_g("cache", 1, "", "", &cov, "", false, false));
  r.push(srow_g("cache", 5, "cache_max_files", "缓存文件数上限", "", st.setup_inputs.get("cache_max_files").map(|s| s.as_str()).unwrap_or("2000"), false, false));
  r.push(srow_g("cache", 5, "cache_max_mb", "缓存体积上限（MB）", "", st.setup_inputs.get("cache_max_mb").map(|s| s.as_str()).unwrap_or("2048"), false, false));
  r.push(srow_g("cache", 4, "cache_save_limits", "保存缓存上限", "", "", false, false));
  r.push(srow_g("cache", 0, "grp_cache_actions", "分类清理与缓存文件", "", "", false, false));
  // V1.1.3：刷新/列表/选目录 与 清理四类缓存 各自收纳为一排紧凑小按钮（不再 4 条通栏红字）
  r.push(srow_g("cache", 20, "cache_top_actions", "", "", "", false, false));
  r.push(srow_g("cache", 20, "cache_clear_actions", "", "", "", false, false));
  r.push(srow_g("cache", 1, "", "", "仅清理本机缓存文件，不影响聊天记录与另一台设备；清理后本机自动轮询不会重新下载（手动点协议聊天的同步按钮可恢复下载）。", "", false, false));
  // V1.1.9：内嵌筛选+清理+真实文件列表（不再弹第 3 层「缓存文件列表」弹窗）
  r.push(srow_g("cache", 28, "cache_inline_list", "", "", "", false, false));

  // ================= 关于（V1.1.5：并入常规栏底部，设置改回 v39.7.5 的 7 栏） =================
  r.push(srow_g("general", 0, "grp_about", "关于 Alan Slint V1.1.23", "", "", false, false));
  r.push(srow_g("general", 3, "about_ver", "版本", "", "Alan Slint V1.1.23 · 原生桌面版（Slint 1.19.1）", false, false));
  r.push(srow_g("general", 3, "about_ui", "界面引擎", "", "Slint 1.19.1（Royalty-free 授权）· 零 WebView2 / 零 Tauri 运行时", false, false));
  r.push(srow_g("general", 3, "about_data", "数据目录", "", "%APPDATA%\\com.commandroom.app（与旧版共用）", false, false));
  r.push(srow_g("general", 4, "about_slint", "查看 Slint Royalty-free 授权信息", "", "", false, false));
  r
}

fn shape_setup_rows(all: Vec<SetupRow>, section: &str, st: &AppState, default_collapsed: bool) -> Vec<SetupRow> {
  let mut out: Vec<SetupRow> = Vec::new();
  let mut cur_group = String::new();
  let mut collapsed = false;
  for mut r in all {
    if r.kind == 0 {
      cur_group = r.group.to_string();
      // V1.1.12（第 8 项）：设置页各折叠分组默认全部收起（只有用户本次会话手动点开过的记录在 setup_expanded）；
      // 同步页仍沿用原行为（默认展开，点标题收起记录在 setup_collapsed）。
      collapsed = if default_collapsed {
        !st.setup_expanded.contains(r.id.as_str())
      } else {
        st.setup_collapsed.contains(r.id.as_str())
      };
      r.collapsed = collapsed;
      if section == "all" || cur_group == section {
        out.push(r);
      }
      continue;
    }
    // V1.1.10：没有分组标题行的分组（如「手机指纹内核」3 张卡）按本行 self.group 识别分组，
    // 修复之前 cur_group 永远停在上一组导致整页被过滤成白板的问题。
    if !r.group.is_empty() && r.group != cur_group {
      cur_group = r.group.to_string();
      collapsed = false;
    }
    if section != "all" && cur_group != section {
      continue;
    }
    if collapsed {
      continue;
    }
    r.group = SharedString::default();
    out.push(r);
  }
  out
}

fn active_section_id(st: &AppState, is_sync: bool) -> String {
  let (items, _) = setup_sections_for(st, is_sync);
  items.iter().find(|i| i.active).map(|i| i.id.to_string()).unwrap_or_default()
}

struct R3Models {
  sync_rows: Vec<SetupRow>,
  settings_rows: Vec<SetupRow>,
  setup_status: String,
  mail_accounts: Vec<MailAccItem>,
  mail_items: Vec<MailItem>,
  mail_unread: i32,
  mail_search: String,
  mail_filter: String,
  mail_last_sync: String,
  mail_status: String,
  mail_polling: bool,
  mail_notify: bool,
  mail_busy: bool,
  mail_selected_open: bool,
  mail_body: (String, String, String, String, String),
  mail_form: (
    bool,
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    bool,
  ),  mail_compose: (bool, String, String, String, String, bool),
}

fn mail_filtered(st: &AppState) -> Vec<usize> {
  let q = st.mail_search.trim().to_lowercase();
  let filter = st.mail_filter.as_str();
  // V1.1.4：验证码筛选下把带码邮件排到最前（自动置顶）
  let mut out: Vec<usize> = st
    .mail_summaries
    .iter()
    .enumerate()
    .filter(|(_, m)| {
      // V1.1.18（第 10 项）：三个标签 = 验证码 / 收件箱 / 发件箱（按 folder 区分）
      let is_sent = m.folder == "sent";
      match filter {
        "sent" => {
          if !is_sent {
            return false;
          }
        }
        "code" => {
          if is_sent || m.code.trim().is_empty() {
            return false;
          }
        }
        "unread" => {
          if is_sent || !m.unread {
            return false;
          }
        }
        _ => {
          // inbox / all：只看收件箱
          if is_sent {
            return false;
          }
        }
      }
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
    .collect();
  if filter == "all" || filter == "inbox" {
    out.sort_by_key(|&i| if st.mail_summaries[i].code.trim().is_empty() { 1 } else { 0 });
  }
  out
}

/// V1.1.18（第 11 项）：文本视觉宽度单元（全角 / 中文 / 表情 2 单元，半角 1 单元），供 Slint 端估算换行行数。
fn visual_units(s: &str) -> i32 {
  s.chars().map(|c| if (c as u32) >= 0x2E80 { 2 } else { 1 }).sum()
}

fn build_round3_models(st: &AppState) -> R3Models {
  let snap = st.snapshot.clone().unwrap_or(Value::Null);
  let sync_rows_v = if snap.is_null() {
    Vec::new()
  } else {
    let sec = active_section_id(st, true);
    // V1.1.14：同步页所有折叠栏目（Google Drive / 本地备份 / 允许补回）也默认收起
    shape_setup_rows(sync_rows(st, &snap), &sec, st, true)
  };
  let settings_rows_v = if snap.is_null() {
    Vec::new()
  } else {
    let sec = active_section_id(st, false);
    if sec == "proxy" && !st.pool_edit_id.trim().is_empty() {
      // V1.1.18（D15）：代理池编辑页原位渲染时不再显示列表行
      Vec::new()
    } else {
      shape_setup_rows(settings_rows(st, &snap), &sec, st, true)
    }
  };
  let mut mail_accounts_v: Vec<MailAccItem> = Vec::new();
  let mut mail_unread = 0i32;
  for a in &st.mail_accounts {
    let unread = if a.id == st.mail_active && !st.mail_summaries.is_empty() {
      st.mail_summaries.iter().filter(|m| m.unread && m.folder != "sent").count() as i32
    } else {
      a.unread
    };
    mail_unread += unread;
    let label = if a.alias.is_empty() { a.email.clone() } else { a.alias.clone() };
    let initial = initial_of(&label);
    mail_accounts_v.push(MailAccItem {
      idx: mail_accounts_v.len() as i32,
      id: SharedString::from(a.id.clone()),
      label: SharedString::from(label),
      initial: SharedString::from(initial),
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
  let active_mail_addr = st
    .mail_accounts
    .iter()
    .find(|a| a.id == st.mail_active)
    .map(|a| a.email.to_ascii_lowercase())
    .unwrap_or_default();
  for (vi, si) in view.iter().enumerate() {
    let m = &st.mail_summaries[*si];
    let sent_preview: String = m.body.replace('\n', " ").chars().take(90).collect();
    // V1.1.8：已发邮件（发件人是当前邮箱自己）走右侧蓝气泡；点开的那封展开全文
    let is_sent = m.folder == "sent"
      || (!active_mail_addr.is_empty()
        && (m.from_addr.trim().to_ascii_lowercase() == active_mail_addr
          || m.from.trim().to_ascii_lowercase().contains(&active_mail_addr)));
    let subj_txt = if m.subject.is_empty() { "（无主题）".to_string() } else { m.subject.clone() };
    let meta_txt = format!("UID {} · {}", m.uid, if m.date_ms > 0 { format_conv_time(m.date_ms) } else { m.date_text.clone() });
    mail_items_v.push(MailItem {
      idx: vi as i32,
      from: SharedString::from(if m.from.is_empty() { m.from_addr.clone() } else { m.from.clone() }),
      subject: SharedString::from(subj_txt.clone()),
      time: SharedString::from(if m.date_ms > 0 { format_conv_time(m.date_ms) } else { String::new() }),
      preview: SharedString::from(sent_preview.clone()),
      code: SharedString::from(m.code.clone()),
      unread: m.unread,
      is_sent,
      expanded: st.mail_selected > 0 && st.mail_selected == m.uid,
      // V1.1.18（第 11 项）：自适应卡片高度用的视觉宽度单元（全角 2 / 半角 1）
      subject_units: visual_units(&subj_txt),
      preview_units: visual_units(&sent_preview),
      body_units: visual_units(&m.body),
      meta_units: visual_units(&meta_txt),
    });
    let _ = vi;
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
  let mail_last_sync_text = st
    .mail_accounts
    .iter()
    .find(|a| a.id == st.mail_active)
    .map(|a| a.last_sync_at)
    .filter(|t| *t > 0)
    .map(format_conv_time)
    .unwrap_or_default();
  R3Models {
    sync_rows: sync_rows_v,
    settings_rows: settings_rows_v,
    // V1.1.8：左下角状态 ~2.5 秒自动消失（不再残留）
    setup_status: if st.setup_status_at.map(|t| t.elapsed() < Duration::from_millis(2500)).unwrap_or(false) {
      st.setup_status.clone()
    } else {
      String::new()
    },
    mail_accounts: mail_accounts_v,
    mail_items: mail_items_v,
    mail_unread,
    mail_search: st.mail_search.clone(),
    mail_filter: st.mail_filter.clone(),
    mail_last_sync: mail_last_sync_text,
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
      st.mail_form_imap_host.clone(),
      st.mail_form_imap_port.clone(),
      st.mail_form_smtp_host.clone(),
      st.mail_form_smtp_port.clone(),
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

fn apply_round3(ui: &MainWindow, h: &mut UiHandles, r3: R3Models) {
  let rows_sig = format!("{:x}:{:x}", sig_setup(&r3.sync_rows), sig_setup(&r3.settings_rows));
  if h.setup_rows_sig != rows_sig {
    h.setup_rows_sig = rows_sig;
    ui.set_sync_rows(ModelRc::new(VecModel::from(r3.sync_rows)));
    ui.set_settings_rows(ModelRc::new(VecModel::from(r3.settings_rows)));
  }
  ui.set_setup_status(SharedString::from(r3.setup_status));
  // V1.1.16（第 8 项）：邮箱账号 / 邮件列表只在内容变化时重建 VecModel
  {
    let sig = format!("{:?}", r3.mail_accounts);
    if h.mail_accounts_sig != sig {
      h.mail_accounts_sig = sig;
      ui.set_mail_accounts(ModelRc::new(VecModel::from(r3.mail_accounts)));
    }
  }
  let mail_model: ModelRc<MailItem> = if h.mail_mails_sig != format!("{:?}", r3.mail_items) {
    h.mail_mails_sig = format!("{:?}", r3.mail_items);
    let m: ModelRc<MailItem> = ModelRc::new(VecModel::from(r3.mail_items));
    ui.set_mail_mails(m.clone());
    m
  } else {
    ui.get_mail_mails()
  };
  ui.set_mail_unread(r3.mail_unread);
  ui.set_mail_search(SharedString::from(r3.mail_search.clone()));
  ui.set_mail_filter(SharedString::from(r3.mail_filter.clone()));
  ui.set_mail_last_sync(SharedString::from(r3.mail_last_sync.clone()));
  ui.set_mail_status(SharedString::from(r3.mail_status.clone()));
  ui.set_mail_polling(r3.mail_polling);
  ui.set_mail_notify(r3.mail_notify);
  ui.set_mail_busy(r3.mail_busy);
  ui.set_mail_selected_open(r3.mail_selected_open);
  ui.set_mail_body_subject(SharedString::from(r3.mail_body.0.clone()));
  ui.set_mail_body_from(SharedString::from(r3.mail_body.1.clone()));
  ui.set_mail_body_meta(SharedString::from(r3.mail_body.2.clone()));
  ui.set_mail_body_text(SharedString::from(r3.mail_body.3.clone()));
  ui.set_mail_body_code(SharedString::from(r3.mail_body.4.clone()));
  // V1.1.10：同步到 App 全局，供分屏槽位 Pane(kind 6) 内的 MailStage 绑定
  {
    let app = ui.global::<App>();
    app.set_mail_mails(mail_model);
    app.set_mail_filter(SharedString::from(r3.mail_filter.clone()));
    app.set_mail_search(SharedString::from(r3.mail_search.clone()));
    app.set_mail_last_sync(SharedString::from(r3.mail_last_sync.clone()));
    app.set_mail_status(SharedString::from(r3.mail_status.clone()));
    app.set_mail_busy(r3.mail_busy);
    app.set_mail_selected_open(r3.mail_selected_open);
    app.set_mail_body_subject(SharedString::from(r3.mail_body.0.clone()));
    app.set_mail_body_from(SharedString::from(r3.mail_body.1.clone()));
    app.set_mail_body_meta(SharedString::from(r3.mail_body.2.clone()));
    app.set_mail_body_text(SharedString::from(r3.mail_body.3.clone()));
    app.set_mail_body_code(SharedString::from(r3.mail_body.4.clone()));
  }
  let (fo, fm, fp, fe, fa, fpx, fci, fcs, fs2, fst, fih, fip, fsh, fsp, fb) = r3.mail_form;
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
  ui.set_mail_form_imap_host(SharedString::from(fih));
  ui.set_mail_form_imap_port(SharedString::from(fip));
  ui.set_mail_form_smtp_host(SharedString::from(fsh));
  ui.set_mail_form_smtp_port(SharedString::from(fsp));
  ui.set_mail_form_busy(fb);
  let (co, ct, cs, cb, cst, cbu) = r3.mail_compose;
  ui.set_mail_compose_open(co);
  ui.set_mail_compose_to(SharedString::from(ct.clone()));
  ui.set_mail_compose_subject(SharedString::from(cs.clone()));
  ui.set_mail_compose_body(SharedString::from(cb.clone()));
  ui.set_mail_compose_status(SharedString::from(cst.clone()));
  ui.set_mail_compose_busy(cbu);
  {
    let app = ui.global::<App>();
    app.set_mail_compose_open(co);
    app.set_mail_compose_to(SharedString::from(ct));
    app.set_mail_compose_subject(SharedString::from(cs));
    app.set_mail_compose_body(SharedString::from(cb));
    app.set_mail_compose_status(SharedString::from(cst));
    app.set_mail_compose_busy(cbu);
  }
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
  let mut slots = cue_img_slots().lock().unwrap_or_else(|e| e.into_inner());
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
  let slots: Vec<String> = cue_img_slots().lock().unwrap_or_else(|e| e.into_inner()).clone();
  let app = ui.global::<App>();
  CUE_IMG_CACHE.with(|cache_cell| {
    let mut cache = cache_cell.borrow_mut();
    // V1.1.16（第 8 项）：头像缓存封顶 —— 超过 48 条或不再位于当前 8 个槽位的旧条目一律清掉，防长期内存泄漏
    if cache.len() > 48 {
      cache.retain(|k, _| slots.iter().any(|s| s == k));
    }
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
    if cue_img_pending().lock().unwrap_or_else(|e| e.into_inner()).insert(spec.to_string()) {
      let spec_owned = spec.to_string();
      let path_owned = path.clone();
      if let Some(handle) = RT.get() {
        handle.spawn(async move {
          let res = alan_core::mailbox::http_fetch_bytes(&spec_owned, None).await;
          if let Ok(bytes) = res {
            let _ = std::fs::write(&path_owned, &bytes);
            cue_img_pending().lock().unwrap_or_else(|e| e.into_inner()).remove(&spec_owned);
          } else {
            cue_img_pending().lock().unwrap_or_else(|e| e.into_inner()).remove(&spec_owned);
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
  // TL-06 对齐 MessageList.tsx:58-74：长度≥400 且含 ```；围栏 ext ∈ 10 种旧二进制扩展名；body≥200 且（控制字符>20 / \uFFFD 连续≥2 / PK + OOXML 特征）
  if content.is_empty() || content.chars().count() < 400 || !content.contains("```") {
    return content.to_string();
  }
  const EXTS: &[&str] = &["docx", "doc", "xlsx", "xls", "pptx", "ppt", "zip", "rar", "7z", "pdf"];
  let mut out = String::new();
  let mut rest = content;
  let mut changed = false;
  while let Some(start) = rest.find("```") {
    out.push_str(&rest[..start]);
    let after = &rest[start + 3..];
    // 围栏首行：ext + 其余（[A-Za-z0-9_+-]{1,12}）到换行
    let line_end = after.find('\n');
    let (ext, body_and_rest) = match line_end {
      Some(nl) => (&after[..nl], &after[nl + 1..]),
      None => ("", ""),
    };
    let ext_alpha: String = ext
      .trim()
      .chars()
      .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '+' || *c == '-')
      .collect();
    let is_bin_ext = EXTS.contains(&ext_alpha.to_lowercase().as_str()) && !ext_alpha.is_empty() && ext_alpha.len() <= 12;
    if !is_bin_ext {
      // 非目标围栏：原样输出开头，继续从后续内容找下一个（避免误吞）
      out.push_str("```");
      rest = after;
      continue;
    }
    let close_rel = body_and_rest.find("```");
    let (body, consumed_to) = match close_rel {
      Some(cr) => (&body_and_rest[..cr], cr + 3),
      None => (body_and_rest, body_and_rest.len()),
    };
    let body_len = body.chars().count();
    let control_hits = body
      .chars()
      .filter(|c| {
        let u = *c as u32;
        (u <= 0x08) || (0x0e..=0x1f).contains(&u) || *c == '\u{FFFD}'
      })
      .count();
    let has_fffd_pair = body.contains("\u{FFFD}\u{FFFD}");
    let head80: String = body.chars().take(80).collect();
    let pk_ooxml = head80.contains("PK")
      && (body.contains("[Content_Types].xml")
        || body.contains("word/document.xml")
        || body.contains("xl/workbook.xml")
        || body.contains("ppt/presentation.xml"));
    let looks_binary = control_hits > 20 || has_fffd_pair || pk_ooxml;
    if body_len < 200 || !looks_binary {
      out.push_str("```");
      out.push_str(&after[..(line_end.unwrap_or(after.len()))]);
      if line_end.is_some() {
        out.push('\n');
      }
      out.push_str(body);
      if close_rel.is_some() {
        out.push_str("```");
      }
      rest = &body_and_rest[consumed_to..];
      continue;
    }
    changed = true;
    out.push_str("```text\n[旧版历史二进制附件乱码已折叠]\n```");
    rest = &body_and_rest[consumed_to..];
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
  let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
  st.setup_status = msg.chars().take(160).collect();
  st.setup_status_at = Some(Instant::now());
  drop(st);
}

fn handle_setup_input(ctx: &Arc<AppCtx>, id: &str, text: &str) {
  let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
  st.setup_inputs.insert(id.to_string(), text.to_string());
}

fn handle_setup_toggle(ctx: &Arc<AppCtx>, id: &str, on: bool) {
  let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
  st.setup_toggles.insert(id.to_string(), on);
  if id == "set_notify_hide" {
    st.prefs.notify_hide_detail = Some(on);
    st.prefs_dirty = true;
  }
  if id == "set_show_dock" {
    st.prefs.show_dock = Some(on);
    st.prefs_dirty = true;
  }
  if id == "set_proto_poll" {
    // V1.1.12（第 10 项）：开关立即落库生效（默认间隔沿用当前设置，缺省 150 秒）
    let secs = st.snapshot.as_ref().and_then(|s| s.pointer("/settings/protocolPollIntervalSecs")).and_then(Value::as_u64).unwrap_or(150);
    drop(st);
    let ctx2 = Arc::clone(ctx);
    run_cmd(ctx, "save_protocol_poll_settings", json!({ "enabled": on, "interval_secs": secs }), move |ctx, _res| {
      set_setup_status(ctx, if on { "全协议主动消息轮询已开启" } else { "全协议主动消息轮询已关闭" });
      let _ = &ctx2;
      refresh_now(ctx);
    });
    return;
  }
  if id == "ui_quick_toggle" {
    let raw = st.setup_inputs.get("ui_json").cloned().unwrap_or_else(|| "{}".into());
    let mut v: Value = serde_json::from_str(&raw).unwrap_or_else(|_| json!({}));
    if !v.is_object() { v = json!({}); }
    if on {
      v["tab_search.pinned_to_tabstrip"] = Value::Bool(false);
    } else if let Some(o) = v.as_object_mut() {
      o.remove("tab_search.pinned_to_tabstrip");
    }
    st.setup_inputs.insert("ui_json".into(), serde_json::to_string_pretty(&v).unwrap_or_else(|_| "{}".into()));
  }
  drop(st);
  refresh_now(ctx);
}

fn open_confirm(ctx: &Arc<AppCtx>, title: &str, text: &str, ok_text: &str, danger: bool, action: DlgAction) {
  let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
  // TL-10 导出 Markdown 模板（DirectChatPane.tsx:64-75 / GroupChatPane.tsx:370-385）
  let slot = st.active_slot.min(3);
  let key = st.slots[slot].clone()?;
  let conv_key = slot_to_conv_key(st, snap, &key)?;
  let is_group = conv_key.starts_with("group:");
  let msgs = conv_messages(snap, &conv_key);
  if msgs.is_empty() {
    return None;
  }
  let name = alias_or_group_name(snap, &conv_key);
  let mut md = String::new();
  md.push_str(&format!("# {name} {}\n\n", if is_group { "群聊记录" } else { "单聊记录" }));
  for m in msgs {
    let is_user = jstr(&m, "role") == "user";
    let who = if is_user {
      "我".to_string()
    } else {
      let sn = jstr(&m, "senderName").to_string();
      if sn.is_empty() { "AI".to_string() } else { sn }
    };
    let ts = m.get("createdAtMs").and_then(Value::as_u64).unwrap_or(0);
    let when = if ts > 0 { format_divider_time(ts) } else { String::new() };
    md.push_str(&format!("## {who} · {when}\n\n{}\n\n", jstr(&m, "content").trim()));
    if !is_group {
      if let Some(arr) = m.get("media").and_then(Value::as_array) {
        for a in arr {
          let kind = jstr(a, "kind");
          let nm = jstr(a, "name");
          let url = jstr(a, "url");
          let label = if !nm.is_empty() { nm } else { url };
          md.push_str(&format!("- [{}] {}\n", if kind.is_empty() { "file" } else { kind }, label));
        }
        if !arr.is_empty() {
          md.push('\n');
        }
      }
    }
  }
  let suffix = if is_group { "群聊记录" } else { "对话记录" };
  Some((format!("{name}-{suffix}"), md))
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

fn start_proxy_health_check(ctx: &Arc<AppCtx>) {
  let pids: Vec<(String, String)> = {
    let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    let Some(snap) = st.snapshot.as_ref() else { return };
    let mut seen: Vec<(String, String)> = Vec::new();
    if let Some(arr) = snap.get("accounts").and_then(Value::as_array) {
      for a in arr {
        let pid = jstr(a, "providerId").to_string();
        if pid.is_empty() || seen.iter().any(|(p, _)| *p == pid) {
          continue;
        }
        let short = provider_short(snap, &pid);
        seen.push((pid, short));
      }
    }
    seen
  };
  if pids.is_empty() {
    set_setup_status(ctx, "暂无可检查的账号");
    refresh_now(ctx);
    return;
  }
  set_setup_status(ctx, "正在检查账号代理健康状态…");
  refresh_now(ctx);
  let ctx2 = Arc::clone(ctx);
  ctx2.rt.clone().spawn(async move {
    let mut total = 0usize;
    let mut ok = 0usize;
    let mut bad = 0usize;
    let mut lines: Vec<String> = Vec::new();
    for (pid, short) in &pids {
      let res = alan_core::dispatch(
        "check_accounts_proxy_health",
        normalize_args(json!({ "providerId": pid })),
      )
      .await;
      match res {
        Ok(v) => {
          if let Some(arr) = v.as_array() {
            let n = arr.len();
            let mut bad_n = 0usize;
            for it in arr {
              total += 1;
              let good = it.get("ok").and_then(Value::as_bool).unwrap_or(false);
              if good {
                ok += 1;
              } else {
                bad += 1;
                bad_n += 1;
              }
            }
            lines.push(format!("{short}：{n} 个账号，{bad_n} 个异常"));
          }
        }
        Err(e) => {
          lines.push(format!("{short}：检查失败（{}）", e.chars().take(60).collect::<String>()));
        }
      }
    }
    let summary = format!("代理健康检查完成：共 {total} 个账号 · 正常 {ok} · 异常 {bad}");
    let detail = lines.join("；");
    let ctx3 = Arc::clone(&ctx2);
    let _ = slint::invoke_from_event_loop(move || {
      {
        let mut st = ctx3.state.lock().unwrap_or_else(|e| e.into_inner());
        st.setup_inputs.insert("health_result".into(), format!("{summary}\n{detail}"));
      }
      set_setup_status(&ctx3, &summary);
      refresh_now(&ctx3);
    });
  });
}

/// V1.1.18（B7）：把 get_media_cache_overview 返回写入 setup_inputs（含 dir，供统计卡、打开目录、缩略图路径使用）。
fn apply_cache_overview_locked(st: &mut AppState, v: &Value) {
  let files = v.get("totalFiles").and_then(Value::as_u64).unwrap_or(0);
  let bytes = v.get("totalBytes").and_then(Value::as_u64).unwrap_or(0);
  let dir = v.get("dir").and_then(Value::as_str).unwrap_or("");
  let max_files = v.get("maxFiles").and_then(Value::as_u64).unwrap_or(0);
  let max_mb = v.get("maxSizeMb").and_then(Value::as_u64).unwrap_or(0);
  st.setup_inputs.insert("cache_overview".to_string(), format!("共 {files} 个文件 · {} / 上限 {max_files} 个 · {max_mb} MB", format_bytes(bytes)));
  st.setup_inputs.insert("cache_max_files".to_string(), max_files.to_string());
  st.setup_inputs.insert("cache_max_mb".to_string(), max_mb.to_string());
  st.setup_inputs.insert("cache_stats".to_string(), json!({ "files": files, "bytes": bytes, "maxFiles": max_files, "maxMb": max_mb, "dir": dir }).to_string());
}

/// V1.1.18（B7）：刷新协议缓存面板 —— 先刷统计概览（含 dir）再拉文件列表，两个一起更新。
fn refresh_cache_panel(ctx: &Arc<AppCtx>, status_msg: Option<String>) {
  let ctx2 = Arc::clone(ctx);
  run_cmd(&ctx2, "get_media_cache_overview", json!({}), move |ctx, res_ov| {
    if let Ok(v) = res_ov {
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      apply_cache_overview_locked(&mut st, &v);
    }
    let ctx3 = Arc::clone(ctx);
    let msg = status_msg.clone();
    run_cmd(&ctx3, "list_media_cache_files", json!({}), move |ctx, res| match res {
      Ok(v) => {
        let arr = v.as_array().cloned().unwrap_or_default();
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.cache_files = arr.clone();
        // 清掉已经不在列表里的勾选项
        let names: std::collections::HashSet<String> = arr.iter().map(|it| jstr(it, "filename").to_string()).collect();
        st.cache_selected.retain(|f| names.contains(f));
        let status_text = msg
          .clone()
          .unwrap_or_else(|| format!("已加载 {} 个缓存文件", arr.len()));
        st.setup_status = status_text;
        st.setup_status_at = Some(Instant::now());
        drop(st);
        refresh_now(ctx);
      }
      Err(e) => {
        set_setup_status(ctx, &format!("读取缓存列表失败：{}", e.chars().take(140).collect::<String>()));
        refresh_now(ctx);
      }
    });
  });
}

fn do_cache_delete_many(ctx: &Arc<AppCtx>, names: Vec<String>) {
  if names.is_empty() {
    return;
  }
  let count = names.len();
  let ctx2 = Arc::clone(ctx);
  let target: Vec<String> = names.clone();
  run_cmd(&ctx2, "delete_media_cache_files", json!({ "filenames": target }), move |ctx, res| match res {
    Ok(_) => {
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        for f in &names {
          st.cache_selected.remove(f);
          if st.cache_preview_file == *f {
            st.cache_preview_text.clear();
            st.cache_preview_img_path = None;
            st.cache_preview_file.clear();
            if st.dlg.kind == 9 {
              st.dlg = DialogState::default();
            }
          }
        }
      }
      toast(ctx, &format!("已删除 {count} 个缓存文件"));
      refresh_cache_panel(ctx, Some(format!("已删除 {count} 个缓存文件")));
    }
    Err(e) => {
      set_setup_status(ctx, &format!("删除缓存文件失败：{}", e.chars().take(140).collect::<String>()));
      refresh_now(ctx);
    }
  });
}

/// V1.1.10：确认后真正执行单个缓存文件删除
fn do_cache_delete(ctx: &Arc<AppCtx>, fname: String) {
  let ctx2 = Arc::clone(ctx);
  let fname2 = fname.clone();
  run_cmd(&ctx2, "delete_media_cache_files", json!({ "filenames": [fname2] }), move |ctx, res| match res {
    Ok(_) => {
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.cache_selected.remove(&fname);
        if st.cache_preview_file == fname {
          st.cache_preview_text.clear();
          st.cache_preview_img_path = None;
          st.cache_preview_file.clear();
          if st.dlg.kind == 9 {
            st.dlg = DialogState::default();
          }
        }
      }
      let ctx3 = Arc::clone(ctx);
      run_cmd(&ctx3, "list_media_cache_files", json!({}), move |ctx, res2| {
        if let Ok(v) = res2 {
          let arr = v.as_array().cloned().unwrap_or_default();
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          st.cache_files = arr.clone();
          if st.dlg.kind == 14 {
            st.dlg.title = format!("缓存文件列表（{} 个）", arr.len());
            st.dlg.text = format!("共 {} 个缓存文件 · 已删除 1 项", arr.len());
          }
          drop(st);
        }
        refresh_now(ctx);
      });
      // V1.1.18（B7）：删除后同步刷统计概览（文件数 / 占用 / dir）
      let ctx_ov = Arc::clone(ctx);
      run_cmd(&ctx_ov, "get_media_cache_overview", json!({}), move |ctx, res_ov| {
        if let Ok(v) = res_ov {
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          apply_cache_overview_locked(&mut st, &v);
          drop(st);
          refresh_now(ctx);
        }
      });
      toast(ctx, "已删除该缓存文件");
    }
    Err(e) => {
      set_setup_status(ctx, &format!("删除缓存文件失败：{}", e.chars().take(140).collect::<String>()));
      refresh_now(ctx);
    }
  });
}

/// V1.1.10：确认后真正执行分类 / 全部缓存清理
fn do_cache_clear(ctx: &Arc<AppCtx>, category: String) {
  let ctx2 = Arc::clone(ctx);
  let cat = category.clone();
  run_cmd(&ctx2, "clear_media_cache_category", json!({ "category": cat }), move |ctx, res| match res {
    Ok(_) => {
      set_setup_status(ctx, &format!("已清理缓存分类：{cat}"));
      let ctx3 = Arc::clone(ctx);
      run_cmd(&ctx3, "list_media_cache_files", json!({}), move |ctx, r2| {
        if let Ok(v) = r2 {
          let arr = v.as_array().cloned().unwrap_or_default();
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          st.cache_files = arr;
          drop(st);
        }
        refresh_now(ctx);
      });
    }
    Err(e) => {
      set_setup_status(ctx, &format!("清理缓存失败：{}", e.chars().take(140).collect::<String>()));
      refresh_now(ctx);
    }
  });
}

fn handle_setup_action(ctx: &Arc<AppCtx>, id: &str, value: &str) {
  let snap = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).snapshot.clone().unwrap_or(Value::Null);
  let s = snap.get("settings").cloned().unwrap_or(Value::Null);
  match id {
    // ---------------- Cloudflare ----------------
    "cf_start" => {
      let (url, pass) = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
    // V1.1.18（第 16 项）：同步页蓝色链接「查看 Cloudflare Worker 傻瓜部署步骤」—— 一键复制可照做的部署步骤
    "cf_help" => {
      let steps = "Cloudflare Worker 傻瓜部署步骤：\n1. 打开 https://dash.cloudflare.com → Workers & Pages → Create → Create Worker，名称随意。\n2. 把仓库里的 scripts/cloudflare-sync-worker.js 全部内容粘贴进 Worker 编辑器并 Deploy。\n3. 回到 Worker 概览页，复制形如 https://helm-sync.你的子域.workers.dev 的地址。\n4. 在本页「Worker 地址」粘贴该地址，「房间加密口令」填一个至少 4 位、两台设备完全相同的口令。\n5. 点「保存并重连」，顶部显示「已连接（实时推送中）」即可；另一端设备填同一个地址和口令。\n6. 加密与解密只在本机进行（AES-256-GCM），Worker 只转发密文，看不到任何明文。";
      copy_text(steps);
      toast(ctx, "已复制 Cloudflare Worker 部署步骤");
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
          let total = v.get("totalBytes").and_then(Value::as_u64).unwrap_or(0);
          let chunks = v
            .get("chunkCount")
            .and_then(Value::as_u64)
            .unwrap_or(v.get("chunks").and_then(Value::as_u64).unwrap_or(0));
          let gen = v.get("generation").and_then(Value::as_u64).unwrap_or(0);
          let dev = jstr(&v, "deviceName").trim().to_string();
          let plat = jstr(&v, "platform").trim().to_string();
          let updated_raw = v.get("updatedAt").and_then(Value::as_u64).unwrap_or(0);
          let updated_ms = if updated_raw > 0 && updated_raw < 10_000_000_000 { updated_raw * 1000 } else { updated_raw };
          let mut dev_time = String::new();
          if !dev.is_empty() {
            dev_time.push_str(&dev);
          }
          if !plat.is_empty() {
            if !dev_time.is_empty() {
              dev_time.push_str(" · ");
            }
            dev_time.push_str(&plat);
          }
          if updated_ms > 0 {
            if !dev_time.is_empty() {
              dev_time.push_str(" · ");
            }
            dev_time.push_str(&fmt_cf_ts(updated_ms));
          }
          if dev_time.is_empty() {
            dev_time = "-".to_string();
          }
          {
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            st.cf_ui_meta_total = format_bytes(total);
            st.cf_ui_meta_chunks = format!("{} 块", chunks);
            st.cf_ui_meta_generation = if gen > 0 { format!("#{gen}") } else { "-".to_string() };
            st.cf_ui_meta_device_time = dev_time;
          }
          let text = format!(
            "云端占用：{} · 总量 {} · {} 块 · 代号 #{}",
            if jb(&v, "hasSnapshot") { "有快照" } else { "暂无快照" },
            format_bytes(total),
            chunks,
            gen
          );
          set_setup_status(ctx, &text);
          refresh_now(ctx);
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
          let mut labels: Vec<String> = Vec::with_capacity(10);
          for key in [
            "chatText", "mediaImage", "mediaVideo", "mediaAudio", "mediaWord", "mediaPpt",
            "mediaExcel", "mediaPdf", "mediaArchive", "mediaOther",
          ] {
            let b = v.get(key).and_then(Value::as_u64).unwrap_or(0);
            labels.push(if b > 0 { format_bytes(b) } else { String::new() });
          }
          {
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            st.cf_ui_est_labels = labels;
          }
          let summary: String = v
            .as_object()
            .map(|o| o.iter().filter(|(_, val)| val.is_number()).take(4).map(|(k, val)| format!("{k}={val}")).collect::<Vec<_>>().join(" · "))
            .unwrap_or_default();
          set_setup_status(ctx, &format!("体积预估：合计约 {}（{summary}）", format_bytes(total)));
          refresh_now(ctx);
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
      let cfg = cloud_cfg(&snap, &ctx.state.lock().unwrap_or_else(|e| e.into_inner()));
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
      let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      let cfg = cloud_cfg(&snap, &st);
      let pass = cloud_pass(&st, &snap, "gd_pass");
      drop(st);
      if pass.trim().len() < 10 {
        toast(ctx, "同步加密口令至少 10 个字符");
        return;
      }
      let (gd_inc_proxy, gd_inc_full) = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        (
          st.setup_toggles.get("gd_inc_proxy").copied().unwrap_or(true),
          st.setup_toggles.get("gd_inc_full").copied().unwrap_or(true),
        )
      };
      run_cmd_snapshot(
        ctx,
        "update_cloud_sync_config",
        json!({
          "config": cfg, "sync_passphrase": pass, "auto_sync_enabled": true,
          "auto_pull_on_startup": true, "auto_push_on_auth": true, "auto_pull_on_resume": true,
          "auto_push_interval_mins": 30,
          "auto_include_proxy": gd_inc_proxy,
          "auto_include_full_config": gd_inc_full
        }),
      );
      set_setup_status(ctx, "已保存云盘同步配置");
    }
    "gd_push" | "gd_pull" | "gd_test" => {
      let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
        let (gp, gf) = {
          let stg = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          (
            stg.setup_toggles.get("gd_inc_proxy").copied().unwrap_or(true),
            stg.setup_toggles.get("gd_inc_full").copied().unwrap_or(true),
          )
        };
        json!({
          "config": cfg, "passphrase": pass,
          "include_proxy": gp,
          "include_full_config": gf
        })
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
      let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
            // UI-15（V1.1.1）：用 qrcode 生成 148×148 PNG 位图（不再依赖 SVG 渲染库），存到数据目录后交给 Slint Image 显示
            let mut qr_path: Option<PathBuf> = None;
            if !uri.is_empty() {
              // 文件名带毫秒时间戳：避开 Slint 图片按「路径 + 修改时间(秒)」缓存的命中问题
              let p = ctx.app_data_dir.join(format!("sync-config-qr-{}.png", now_ms()));
              match write_qr_png(&uri, &p) {
                Ok(()) => qr_path = Some(p),
                Err(e) => eprintln!("[sync-qr] 生成二维码 PNG 失败: {e}"),
              }
            }
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            if !uri.is_empty() {
              st.setup_inputs.insert("cfg_uri".to_string(), uri.clone());
            }
            st.sync_qr_uri = uri;
            let prev_qr = std::mem::replace(&mut st.sync_qr_path, qr_path);
            drop(st);
            if let Some(old) = prev_qr {
              let _ = std::fs::remove_file(old);
            }
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            st.setup_status = if st.sync_qr_path.is_some() {
              "已生成同步配置码与二维码（148×148 PNG），可扫码或复制给手机导入".to_string()
            } else {
              "已生成同步配置码，可复制给手机导入".to_string()
            };
            drop(st);
            refresh_now(ctx);
          }
          Err(e) => set_setup_status(ctx, &format!("生成配置码失败：{}", e.chars().take(140).collect::<String>())),
        },
      );
    }
    "cfg_import" => {
      let uri = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).setup_inputs.get("cfg_uri").cloned().unwrap_or_default();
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
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.setup_inputs.get("bk_pass").cloned().unwrap_or_default()
      };
      if pass.trim().len() < 10 {
        toast(ctx, "备份口令至少 10 个字符");
        return;
      }
      let bk_inc_proxy = { ctx.state.lock().unwrap_or_else(|e| e.into_inner()).setup_toggles.get("bk_inc_proxy").copied().unwrap_or(true) };
      let ctx2 = Arc::clone(ctx);
      run_cmd(
        &ctx2,
        "export_sync_bundle",
        json!({
          "passphrase": pass,
          "include_proxy": bk_inc_proxy,
          "include_full_config": true
        }),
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
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
    // V1.1.16（第 3 项）：同步页「导出聊天记录（Markdown）」整块删除（用户拍板），对应 md_export 分支一并移除。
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
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.setup_inputs.insert("set_zoom".to_string(), value.to_string());
      drop(st);
      refresh_now(ctx);
      toast(ctx, &format!("界面缩放已设为 {value}%（点「保存设置」生效）"));
    }
    "set_pick_dir" => {
      let cur = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.setup_inputs.get("set_download_dir").cloned().unwrap_or_default()
      };
      let ctx2 = Arc::clone(ctx);
      run_cmd(&ctx2, "pick_download_directory", json!({ "current_directory": cur }), move |ctx, res| match res {
        Ok(v) => {
          let p = v.as_str().map(|s| s.to_string()).or_else(|| v.get("path").and_then(Value::as_str).map(|s| s.to_string())).unwrap_or_default();
          if !p.is_empty() {
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            st.setup_inputs.insert("set_download_dir".to_string(), p);
            drop(st);
            refresh_now(ctx);
          }
        }
        Err(e) => set_setup_status(ctx, &format!("选择文件夹失败：{e}")),
      });
    }
    "set_reset_dir" => {
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.setup_inputs.insert("set_download_dir".to_string(), String::new());
      drop(st);
    }
    "set_save" => {
      let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      let s = snap.get("settings").cloned().unwrap_or(Value::Null);
      let tog = |id: &str, key: &str, def: bool| -> bool { st.setup_toggles.get(id).copied().unwrap_or_else(|| s.get(key).and_then(Value::as_bool).unwrap_or(def)) };
      let minimize_to_tray = tog("set_min_tray", "minimizeToTray", true);
      let prevent_sleep = tog("set_prevent_sleep", "preventSleep", false);
      let local_reply_notify_enabled = tog("set_local_notify", "localReplyNotifyEnabled", true);
      let reply_notification_enabled = tog("set_reply_notify", "replyNotificationEnabled", true);
      let notify_only_when_background = tog("set_notify_bg", "notifyOnlyWhenBackground", false);
      let enable_protocol_transport = tog("set_proto_transport", "enableProtocolTransport", true);
      let reply_sound_enabled = tog("set_sound_on", "replySoundEnabled", true);
      let sound_now = sound_preset_of(&st, &s);
      let sound_silent = sound_now == "silent";
      let reply_sound_preset = core_sound_preset(&sound_now).to_string();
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
          "reply_sound_enabled": reply_sound_enabled && !sound_silent,
          "reply_sound_preset": reply_sound_preset,
          "reply_sound_volume": 80,
          "notify_only_when_background": notify_only_when_background,
          "local_reply_notify_enabled": local_reply_notify_enabled,
          "download_directory": dl,
        }),
      );
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.setup_inputs.remove("set_zoom");
      st.setup_toggles.clear();
      drop(st);
      set_setup_status(ctx, "设置已保存");
    }
    "set_theme_light" | "set_theme_dark" => {
      let dark = id == "set_theme_dark";
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
          let info = format_kernel_status(&v);
          let path = jstr(&v, "path").to_string();
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          st.kernel_info = info.clone();
          st.kernel_path = path.clone();
          if !path.is_empty() {
            st.setup_inputs.insert("kernel_path".into(), path);
          }
        }
        refresh_now(ctx);
      });
    }
    "kn_open_dir" => {
      let path = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        if !st.kernel_path.is_empty() {
          st.kernel_path.clone()
        } else {
          st.setup_inputs.get("kernel_path").cloned().unwrap_or_default()
        }
      };
      if path.is_empty() {
        set_setup_status(ctx, "尚未读取到内核路径，请先点「检查当前内核状态」");
        refresh_now(ctx);
        return;
      }
      #[cfg(windows)]
      {
        let target = std::path::Path::new(&path);
        let dir = if target.is_dir() {
          target.to_path_buf()
        } else {
          target.parent().map(|p| p.to_path_buf()).unwrap_or_default()
        };
        let _ = std::process::Command::new("explorer").arg(dir).spawn();
        set_setup_status(ctx, "已打开内核所在文件夹");
      }
      #[cfg(not(windows))]
      {
        let _ = path;
      }
      refresh_now(ctx);
    }
    "mob_json_toggle" => {
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      let cur = st.setup_toggles.get("mob_json_open").copied().unwrap_or(false);
      st.setup_toggles.insert("mob_json_open".into(), !cur);
      drop(st);
      refresh_now(ctx);
    }
    "mob_toggle" => {
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      let cur = st.setup_toggles.get("mob_collapsed").copied().unwrap_or(false);
      st.setup_toggles.insert("mob_collapsed".into(), !cur);
      drop(st);
      refresh_now(ctx);
    }
    "kn_list" => {
      set_setup_status(ctx, "正在扫描已安装的内核目录…");
      refresh_now(ctx);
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
                collapsed: false,
              }
            })
            .collect();
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
    "pool_new" => {
      open_pool_editor(ctx, "");
      return;
    }
    "pool_save" => {
      let (name, sub) = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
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
          "id": "", "name": name.trim(), "rawProxies": [], "accountKeys": [], "timezone": "",
          "subscriptionUrl": sub.trim(),
          "nodeFilter": "", "bypassTun": false, "dynamicRotating": false, "enableIpv6": false
        }),
      );
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.setup_inputs.remove("pool_name");
      st.setup_inputs.remove("pool_sub");
      drop(st);
      set_setup_status(ctx, "代理池已保存");
    }
    "lang_zh" => {
      run_cmd_snapshot(ctx, "set_app_language", json!({ "language": "zh-CN" }));
      set_setup_status(ctx, "界面语言：简体中文");
      refresh_now(ctx);
    }
    // V1.1.12（第 10 项）：主动轮询间隔 2 / 3 / 5 分钟（立即保存并生效）
    "proto_poll_2m" | "proto_poll_3m" | "proto_poll_5m" => {
      let secs: u64 = if id == "proto_poll_2m" { 120 } else if id == "proto_poll_3m" { 180 } else { 300 };
      let enabled = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.setup_toggles.get("set_proto_poll").copied().unwrap_or_else(|| {
          st.snapshot
            .as_ref()
            .and_then(|s| s.pointer("/settings/protocolPollEnabled"))
            .and_then(Value::as_bool)
            .unwrap_or(true)
        })
      };
      let ctx2 = Arc::clone(ctx);
      run_cmd(ctx, "save_protocol_poll_settings", json!({ "enabled": enabled, "interval_secs": secs }), move |ctx, res| {
        match res {
          Ok(_) => {
            set_setup_status(ctx, &format!("主动消息轮询间隔已设为 {} 分钟", secs / 60));
            let ctx3 = Arc::clone(&ctx2);
            let _ = &ctx3;
            run_cmd(ctx, "get_manager_state", json!({}), |ctx, res| {
              if let Ok(v) = res {
                apply_snapshot(ctx, v);
              }
              refresh_now(ctx);
            });
          }
          Err(e) => {
            set_setup_status(ctx, &format!("保存主动轮询间隔失败：{}", e.chars().take(120).collect::<String>()));
            refresh_now(ctx);
          }
        }
      });
      return;
    }
    "lang_en" => {
      run_cmd_snapshot(ctx, "set_app_language", json!({ "language": "en-US" }));
      set_setup_status(ctx, "界面语言：English");
      refresh_now(ctx);
    }
    "proto_font_pick" => {
      let items: Vec<DlgItem> = PROTO_FONT_FAMILIES
        .iter()
        .map(|(id, label)| DlgItem {
          id: SharedString::from(id.to_string()),
          label: SharedString::from(label.to_string()),
          sub: SharedString::default(),
          glyph: SharedString::from(proto_font_css_for(id)),
          color: slint::Color::from_rgb_u8(0, 122, 255),
          removable: false,
          checked: false,
          danger: false,
          collapsed: false,
        })
        .collect();
      let cur_label = { let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner()); proto_font_family_label(&st) };
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.dlg = DialogState {
        kind: 13,
        title: "协议聊天字体".into(),
        hint: format!("当前：{cur_label} · 每行已按各自字体实时预览，点选即生效"),
        items,
        ..Default::default()
      };
      st.dlg_action = DlgAction::ProtoFontPick;
      drop(st);
      refresh_now(ctx);
    }
    "proto_size_dec" | "proto_size_inc" => {
      let cur = { let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner()); proto_font_size_clamped(&st) as i32 };
      let next = if id == "proto_size_inc" { (cur + 1).min(24) } else { (cur - 1).max(12) } as u8;
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.prefs.proto_font_size = Some(next);
        st.prefs_dirty = true;
      }
      refresh_now(ctx);
      return;
    }
    "proto_size_set" => {
      if let Ok(n) = value.parse::<u8>() {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.prefs.proto_font_size = Some(n.clamp(12, 24));
        st.prefs_dirty = true;
        drop(st);
        refresh_now(ctx);
      }
      return;
    }
    "kn_win_pos_center" | "kn_win_pos_manual" => {
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.setup_inputs.insert("kn_win_pos".into(), if id == "kn_win_pos_manual" { "manual".into() } else { "center".into() });
      let kf = st.setup_toggles.get("kn_win_force").copied().unwrap_or(true);
      st.setup_toggles.insert("kn_win_force".into(), kf);
      drop(st);
      refresh_now(ctx);
      return;
    }
    "kn_win_save" => {
      let (force, stagger, w, h, x, y, step, pos) = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let g = |k: &str, d: i64| st.setup_inputs.get(k).and_then(|v| v.trim().parse::<i64>().ok()).unwrap_or(d);
        (
          st.setup_toggles.get("kn_win_force").copied().unwrap_or(true),
          st.setup_toggles.get("kn_win_stagger").copied().unwrap_or(true),
          g("kn_win_w", 1280).clamp(320, 7680),
          g("kn_win_h", 820).clamp(240, 4320),
          g("kn_win_x", 0),
          g("kn_win_y", 0),
          g("kn_win_step", 28).clamp(0, 400),
          st.setup_inputs.get("kn_win_pos").cloned().unwrap_or_else(|| "center".into()),
        )
      };
      let pref = json!({ "forceLayout": force, "width": w, "height": h, "positionMode": pos, "x": x, "y": y, "stagger": stagger, "step": step });
      let ctx2 = Arc::clone(ctx);
      run_cmd(&ctx2, "set_fp_window_layout_pref", json!({ "pref": pref }), move |ctx, res| {
        match res {
          Ok(_) => set_setup_status(ctx, "窗口布局设置已保存"),
          Err(e) => set_setup_status(ctx, &format!("保存窗口布局失败：{}", e.chars().take(140).collect::<String>())),
        }
        refresh_now(ctx);
      });
      return;
    }
    "ui_save" | "ui_apply_all" => {
      let raw = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).setup_inputs.get("ui_json").cloned().unwrap_or_else(|| "{}".into());
      let parsed: Value = match serde_json::from_str::<Value>(&raw) {
        Ok(v) if v.is_object() => v,
        _ => { toast(ctx, "界面样式 JSON 格式错误（需要 JSON 对象）"); return; }
      };
      if id == "ui_save" {
        let ctx2 = Arc::clone(ctx);
        run_cmd(&ctx2, "save_fp_browser_ui_prefs", json!({ "overrides": parsed }), move |ctx, res| {
          match res {
            Ok(_) => set_setup_status(ctx, "界面样式已保存"),
            Err(e) => set_setup_status(ctx, &format!("保存界面样式失败：{}", e.chars().take(140).collect::<String>())),
          }
          refresh_now(ctx);
        });
      } else {
        let ctx2 = Arc::clone(ctx);
        run_cmd(&ctx2, "save_fp_browser_ui_prefs", json!({ "overrides": parsed }), move |ctx, res| match res {
          Ok(_) => {
            run_cmd(&ctx, "apply_fp_browser_ui_prefs_to_all", json!({}), move |ctx, res| {
              match res {
                Ok(_) => set_setup_status(ctx, "界面样式已保存并应用到全部账号"),
                Err(e) => set_setup_status(ctx, &format!("应用到全部失败：{}", e.chars().take(140).collect::<String>())),
              }
              refresh_now(ctx);
            });
          }
          Err(e) => {
            set_setup_status(ctx, &format!("保存界面样式失败：{}", e.chars().take(140).collect::<String>()));
            refresh_now(ctx);
          }
        });
      }
      return;
    }
    "ui_tpl_pick" => {
      let items: Vec<DlgItem> = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let snap = st.snapshot.clone().unwrap_or(Value::Null);
        snap.get("accounts").and_then(Value::as_array).map(|arr| arr.iter().filter(|a| jstr(a, "providerId") != "pickle").map(|a| DlgItem {
          id: SharedString::from(jstr(a, "uuid").to_string()),
          label: SharedString::from(alias_of(a)),
          sub: SharedString::from(provider_short(&snap, jstr(a, "providerId"))),
          glyph: SharedString::default(),
          color: avatar_color(jstr(a, "providerId")),
          removable: false,
          checked: false,
          danger: false,
          collapsed: false,
        }).collect()).unwrap_or_default()
      };
      if items.is_empty() { toast(ctx, "暂无可用账号"); return; }
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.dlg = DialogState { kind: 3, title: "读取某账号界面为模板".into(), hint: "从该账号的独立浏览器偏好中提取安全界面键".into(), items, ..Default::default() };
      st.dlg_action = DlgAction::KernelUiTemplatePick(String::new());
      drop(st);
      refresh_now(ctx);
      return;
    }
    "ui_quick_toggle" => { return; }
    "proto_size_pick" => {
      let cur = { let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner()); proto_font_size_clamped(&st) };
      let items: Vec<DlgItem> = (12u8..=24u8)
        .map(|n| DlgItem {
          id: SharedString::from(n.to_string()),
          label: SharedString::from(format!("{n}px")),
          sub: SharedString::from(if n == cur { "当前字号".to_string() } else if n == 14 { "默认".to_string() } else { String::new() }),
          glyph: SharedString::default(),
          color: slint::Color::from_rgb_u8(0, 122, 255),
          removable: false,
          checked: false,
          danger: false,
          collapsed: false,
        })
        .collect();
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.dlg = DialogState { kind: 3, title: "协议聊天字号".into(), hint: "12–24px，默认 14px · 气泡正文实时生效".into(), items, ..Default::default() };
      st.dlg_action = DlgAction::ProtoSizePick;
      drop(st);
      refresh_now(ctx);
    }
    "sound_pick" => {
      let items: Vec<DlgItem> = REPLY_SOUND_PRESETS
        .iter()
        .map(|(id, label)| DlgItem {
          id: SharedString::from(id.to_string()),
          label: SharedString::from(label.to_string()),
          sub: SharedString::default(),
          glyph: SharedString::default(),
          color: slint::Color::from_rgb_u8(255, 149, 0),
          removable: false,
          checked: false,
          danger: false,
          collapsed: false,
        })
        .collect();
      let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      st.dlg = DialogState { kind: 3, title: "提示音音色".into(), hint: "收到回复且开启「收到回复时播放提示音」时播放".into(), items, ..Default::default() };
      st.dlg_action = DlgAction::SoundPick;
      drop(st);
      refresh_now(ctx);
    }
    "sound_test" => {
      let preset = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        sound_preset_of(&st, &s)
      };
      if preset == "silent" {
        toast(ctx, "当前为「静音」，不会播放提示音");
      } else {
        play_notify_sound(&preset);
        toast(ctx, "已播放试听提示音");
      }
    }
    "sound_apply" => {
      let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
      let tog = |id: &str, key: &str, def: bool| -> bool { st.setup_toggles.get(id).copied().unwrap_or_else(|| s.get(key).and_then(Value::as_bool).unwrap_or(def)) };
      let preset = sound_preset_of(&st, &s);
      let shortcut = s.get("globalShortcut").and_then(Value::as_str).unwrap_or("CommandOrControl+Shift+M").to_string();
      let payload = json!({
        "minimize_to_tray": tog("set_min_tray", "minimizeToTray", true),
        "prevent_sleep": tog("set_prevent_sleep", "preventSleep", false),
        "global_shortcut": shortcut,
        "reply_notification_enabled": tog("set_reply_notify", "replyNotificationEnabled", true),
        "reply_sound_enabled": tog("set_sound_on", "replySoundEnabled", true) && preset != "silent",
        "reply_sound_preset": core_sound_preset(&preset),
        "reply_sound_volume": 80,
        "notify_only_when_background": tog("set_notify_bg", "notifyOnlyWhenBackground", false),
        "local_reply_notify_enabled": tog("set_local_notify", "localReplyNotifyEnabled", true),
        "enable_protocol_transport": tog("set_proto_transport", "enableProtocolTransport", true),
      });
      drop(st);
      run_cmd_snapshot(ctx, "update_app_settings", payload);
      set_setup_status(ctx, "提示音设置已保存");
    }
    "kn_update_install" => {
      // V1.1.18（E19）：把上次「检查内核更新」保存的下载地址 / 资产名 / sha256 传到 install_fp_kernel_update（缺一不可，否则提示先检查更新）
      let (dl, an, sha) = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        (
          st.setup_inputs.get("kn_update_download_url").cloned().unwrap_or_default(),
          st.setup_inputs.get("kn_update_asset_name").cloned().unwrap_or_default(),
          st.setup_inputs.get("kn_update_sha256").cloned().unwrap_or_default(),
        )
      };
      if dl.trim().is_empty() || an.trim().is_empty() {
        set_setup_status(ctx, "请先检查更新：未找到已发现的内核更新包（先点「检查内核更新」）");
        refresh_now(ctx);
        return;
      }
      run_cmd_snapshot(
        ctx,
        "install_fp_kernel_update",
        json!({
          "download_url": dl.trim(),
          "asset_name": an.trim(),
          "sha256": if sha.trim().is_empty() { Value::Null } else { Value::String(sha.trim().to_string()) }
        }),
      );
      set_setup_status(ctx, "正在下载并安装已发现的内核更新…");
    }
    "mob_load" => {
      let ctx2 = Arc::clone(ctx);
      run_cmd(&ctx2, "get_mobile_kernel_config", json!({}), move |ctx, res| match res {
        Ok(v) => {
          let pretty = serde_json::to_string_pretty(&v).unwrap_or_else(|_| v.to_string());
          let presets = v.get("presets").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0);
          let def = v.get("defaultPresetId").and_then(Value::as_str).unwrap_or("");
          let list = json!({
            "default": def,
            "presets": v.get("presets").cloned().unwrap_or(json!([])),
          });
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          st.setup_inputs.insert("mob_json".to_string(), pretty);
          st.setup_inputs.insert("mob_presets_list".to_string(), serde_json::to_string(&list).unwrap_or_default());
          st.setup_inputs.insert("mobile_status".to_string(), format!("已读取当前手机内核配置：{presets} 套预设 · 默认预设 {def}"));
          drop(st);
          refresh_now(ctx);
        }
        Err(e) => set_setup_status(ctx, &format!("读取手机内核配置失败：{}", e.chars().take(140).collect::<String>())),
      });
    }
    "mob_presets" => {
      let ctx2 = Arc::clone(ctx);
      run_cmd(&ctx2, "fetch_moltskin_official_presets", json!({}), move |ctx, res| match res {
        Ok(v) => {
          let presets = v.get("presets").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0);
          let note = v.get("note").and_then(Value::as_str).unwrap_or("");
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          st.setup_inputs.insert("mobile_status".to_string(), format!("Moltskin 官方预设：{presets} 套 · {note}"));
          st.setup_inputs.insert("mob_presets_json".to_string(), serde_json::to_string(&v).unwrap_or_default());
          st.setup_inputs.insert("mobile_reco_note".to_string(), format!("已联网拉取官方推荐：成功解析 {presets} 套 Android / iOS 预设 · {note}"));
          drop(st);
          toast(ctx, &format!("已获取官方推荐：{presets} 套预设"));
          refresh_now(ctx);
        }
        Err(e) => {
          let msg = format!("拉取官方预设失败：{}", e.chars().take(140).collect::<String>());
          {
            let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
            st.setup_inputs.insert("mobile_reco_note".to_string(), format!("{} · 请检查网络 / 代理后重试", msg));
          }
          toast(ctx, &msg);
          refresh_now(ctx);
        }
      });
    }
    "mob_save" => {
      let raw = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).setup_inputs.get("mob_json").cloned().unwrap_or_default();
      match serde_json::from_str::<Value>(&raw) {
        Ok(cfg) => {
          run_cmd_snapshot(ctx, "save_mobile_kernel_config", json!({ "config": cfg }));
          set_setup_status(ctx, "手机内核配置已保存");
        }
        Err(e) => toast(ctx, &format!("JSON 格式错误：{e}")),
      }
    }
    "mob_reset" => {
      run_cmd_snapshot(ctx, "reset_mobile_kernel_config", json!({}));
      set_setup_status(ctx, "已恢复默认手机内核配置");
      refresh_now(ctx);
    }
    "opt_all" => {
      open_confirm(
        ctx,
        "确认一键全转协议 / 全优化",
        "将把全部网页账号转为协议模式并优化后台 Chromium 资源占用（只改浏览器内核启动参数，绝不动指纹、Cookie 与代理）。确定继续？",
        "开始优化",
        false,
        DlgAction::OptAll,
      );
    }
    "opt_health" | "proxy_health" => {
      start_proxy_health_check(ctx);
    }
    "cache_overview" => {
      let ctx2 = Arc::clone(ctx);
      run_cmd(&ctx2, "get_media_cache_overview", json!({}), move |ctx, res| match res {
        Ok(v) => {
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          apply_cache_overview_locked(&mut st, &v);
          drop(st);
          refresh_now(ctx);
        }
        Err(e) => set_setup_status(ctx, &format!("读取缓存概览失败：{}", e.chars().take(140).collect::<String>())),
      });
    }
    "cache_filter" => {
      // V1.1.8：协议缓存文件浏览弹窗分类筛选（all / image / video / audio / document / other）
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.cache_filter = match value {
          "image" => "image".to_string(),
          "video" => "video".to_string(),
          "audio" => "audio".to_string(),
          "document" => "document".to_string(),
          "other" => "other".to_string(),
          _ => "all".to_string(),
        };
        // V1.1.18（B7）：切换分类时清空勾选（全选只针对当前分类）
        st.cache_selected.clear();
      }
      // 重新拉一次列表（内嵌文件列表按新筛选重建模型）
      let ctx2 = Arc::clone(ctx);
      run_cmd(&ctx2, "list_media_cache_files", json!({}), move |ctx, res| match res {
        Ok(v) => {
          let arr = v.as_array().cloned().unwrap_or_default();
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          st.cache_files = arr.clone();
          if st.dlg.kind == 14 {
            st.dlg.title = format!("缓存文件列表（{} 个）", arr.len());
            st.dlg.text = format!("共 {} 个缓存文件 · 点卡片预览 · 支持图片缩略图与文本/文档预览", arr.len());
          }
          drop(st);
          refresh_now(ctx);
        }
        Err(e) => set_setup_status(ctx, &format!("读取缓存列表失败：{}", e.chars().take(140).collect::<String>())),
      });
    }
    "cache_preview" => {
      // 点卡片 / 预览 → 单文件预览弹窗（图片 / 文本）
      if !value.trim().is_empty() {
        open_media_cache_preview(ctx, value);
      }
    }
    "cache_open_dir" => {
      // 打开协议缓存所在目录（资源管理器）
      let mut dir = ctx
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .setup_inputs
        .get("cache_stats")
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .and_then(|v| v.get("dir").and_then(Value::as_str).map(|s| s.to_string()))
        .unwrap_or_default();
      if dir.trim().is_empty() {
        // V1.1.18（B7）：cache_stats.dir 为空时直接回退解析缓存目录（自定义目录优先，否则默认 media_cache），
        // 彻底消除「尚未读取到缓存目录，请先点刷新概览」。
        let mut cand = ctx.app_data_dir.join("media_cache");
        if let Ok(raw) = std::fs::read_to_string(ctx.app_data_dir.join("media_cache_prefs.json")) {
          if let Ok(v) = serde_json::from_str::<Value>(&raw) {
            if let Some(d) = v.get("customDir").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
              cand = PathBuf::from(d);
            }
          }
        }
        let _ = std::fs::create_dir_all(&cand);
        dir = cand.to_string_lossy().to_string();
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(raw) = st.setup_inputs.get("cache_stats").cloned() {
          if let Ok(mut v) = serde_json::from_str::<Value>(&raw) {
            v["dir"] = Value::String(dir.clone());
            st.setup_inputs.insert("cache_stats".into(), v.to_string());
          }
        }
      }
      #[cfg(windows)]
      {
        let _ = std::process::Command::new("explorer").arg(&dir).spawn();
      }
      set_setup_status(ctx, &format!("已打开缓存目录：{}", dir.chars().take(80).collect::<String>()));
      refresh_now(ctx);
    }
    "cache_delete" => {
      // V1.1.10：删除单个缓存文件前先弹二次确认（说明仅删本机缓存，不影响账号与聊天记录）
      let fname = value.trim().to_string();
      if fname.is_empty() {
        return;
      }
      open_confirm(
        ctx,
        "确认删除该缓存文件",
        &format!("将删除本机缓存文件「{}」。仅删本机缓存，不影响账号、登录态与聊天记录，确认继续？仅清理本机缓存文件，不影响聊天记录与另一台设备；清理后本机自动轮询不会重新下载（手动点协议聊天的同步按钮可恢复下载）。", fname.chars().take(60).collect::<String>()),
        "确认删除",
        true,
        DlgAction::CacheDelete(fname),
      );
    }
    "cache_list" => {
      // V1.1.18（B7）：点「刷新」同时刷统计概览（含 dir）和文件列表（之前只刷列表 → dir 永远为空）。
      {
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.cache_selected.clear();
      }
      refresh_cache_panel(ctx, None);
    }
    "cache_save_limits" => {
      let (mf, mb) = {
        let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        (
          st.setup_inputs.get("cache_max_files").cloned().unwrap_or_else(|| "2000".into()).parse::<u32>().unwrap_or(2000),
          st.setup_inputs.get("cache_max_mb").cloned().unwrap_or_else(|| "2048".into()).parse::<u32>().unwrap_or(2048),
        )
      };
      run_cmd_snapshot(ctx, "update_media_cache_limits", json!({ "max_files": mf, "max_size_mb": mb }));
      set_setup_status(ctx, &format!("缓存上限已保存：{mf} 个 / {mb} MB"));
      refresh_now(ctx);
    }
    "cache_pick_dir" => {
      let ctx2 = Arc::clone(ctx);
      run_cmd(&ctx2, "pick_media_cache_directory", json!({}), move |ctx, res| match res {
        Ok(v) => set_setup_status(ctx, &format!("缓存目录：{}", v.to_string().chars().take(140).collect::<String>())),
        Err(e) => set_setup_status(ctx, &format!("选择缓存目录失败：{}", e.chars().take(140).collect::<String>())),
      });
    }
    "cache_clear_image" | "cache_clear_document" | "cache_clear_other" | "cache_clear_all" => {
      // V1.1.10：全部清空 / 分类清理前先弹二次确认（说明仅删本机缓存，不影响账号与聊天记录）
      let (category, label) = match id {
        "cache_clear_image" => ("image", "图片缓存"),
        "cache_clear_document" => ("document", "文档缓存"),
        "cache_clear_other" => ("other", "其他缓存"),
        _ => ("all", "全部协议缓存"),
      };
      open_confirm(
        ctx,
        &format!("确认清理{label}"),
        "将只删除本机缓存文件（图片 / 视频 / 音频 / 文档等），绝不影响账号、登录态与聊天记录。确认继续？仅清理本机缓存文件，不影响聊天记录与另一台设备；清理后本机自动轮询不会重新下载（手动点协议聊天的同步按钮可恢复下载）。",
        "确认清理",
        true,
        DlgAction::CacheClear(category.to_string()),
      );
    }
    other => {
      // V1.1.18（B7）：协议缓存多选 —— 单行勾选 / 全选当前分类 / 删除所选
      if let Some(fname) = other.strip_prefix("cache_select_toggle:") {
        let f = fname.to_string();
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        if !st.cache_selected.remove(&f) {
          st.cache_selected.insert(f);
        }
        drop(st);
        refresh_now(ctx);
        return;
      }
      if other == "cache_select_all" {
        let (filter, files) = {
          let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          (st.cache_filter.clone(), st.cache_files.clone())
        };
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let visible: Vec<String> = files
          .iter()
          .filter(|it| filter == "all" || jstr(it, "category") == filter.as_str())
          .map(|it| jstr(it, "filename").to_string())
          .filter(|f| !f.is_empty())
          .collect();
        let all_selected = !visible.is_empty() && visible.iter().all(|f| st.cache_selected.contains(f));
        if all_selected {
          for f in &visible {
            st.cache_selected.remove(f);
          }
        } else {
          for f in &visible {
            st.cache_selected.insert(f.clone());
          }
        }
        drop(st);
        refresh_now(ctx);
        return;
      }
      if other == "cache_delete_selected" {
        let (filter, files, selected): (String, Vec<Value>, std::collections::HashSet<String>) = {
          let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          (st.cache_filter.clone(), st.cache_files.clone(), st.cache_selected.clone())
        };
        let names: Vec<String> = files
          .iter()
          .filter(|it| filter == "all" || jstr(it, "category") == filter.as_str())
          .map(|it| jstr(it, "filename").to_string())
          .filter(|f| !f.is_empty() && selected.contains(f))
          .collect();
        if names.is_empty() {
          return;
        }
        open_confirm(
          ctx,
          "确认删除所选缓存文件",
          &format!("将删除本机缓存文件 {} 个（仅删本机缓存，不影响账号、登录态与聊天记录；已清理的文件不会再被轮询或同步拉回）。确认继续？仅清理本机缓存文件，不影响聊天记录与另一台设备；清理后本机自动轮询不会重新下载（手动点协议聊天的同步按钮可恢复下载）。", names.len()),
          "确认删除",
          true,
          DlgAction::CacheDeleteSelected(names),
        );
        return;
      }
      if let Some(k) = other.strip_prefix("cfc:") {
        let key = k.to_string();
        let (payload, any_media, chat_text) = {
          let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
          let fresh = st.snapshot.clone().unwrap_or(Value::Null);
          let content = fresh.pointer("/settings/cfSync/content").cloned().unwrap_or(Value::Null);
          let cur_ct = st.setup_toggles.get("cfc:chatText").copied().unwrap_or_else(|| content.get("chatText").and_then(Value::as_bool).unwrap_or(true));
          let cur_media = content.get("chatMedia").and_then(Value::as_bool).unwrap_or(true);
          let kinds_v = content.get("chatMediaKinds").cloned().unwrap_or(Value::Null);
          let mut kinds = serde_json::Map::new();
          for (mk, _) in PROTO_SYNC_MEDIA_KINDS {
            let cur = st.setup_toggles.get(&format!("cfc:{mk}")).copied().unwrap_or_else(|| if !cur_media { false } else { kinds_v.get(*mk).and_then(Value::as_bool).unwrap_or(true) });
            let next = if key == *mk { !cur } else { cur };
            st.setup_toggles.insert(format!("cfc:{mk}"), next);
            kinds.insert(mk.to_string(), Value::Bool(next));
          }
          if key == "chatText" {
            st.setup_toggles.insert("cfc:chatText".to_string(), !cur_ct);
          }
          let chat_text = st.setup_toggles.get("cfc:chatText").copied().unwrap_or(cur_ct);
          let any_media = PROTO_SYNC_MEDIA_KINDS.iter().any(|(mk, _)| kinds.get(*mk).and_then(Value::as_bool).unwrap_or(false));
          let payload = json!({
            "accountsAndCookies": true, "proxies": true, "settings": false, "groupDefs": true,
            "chatText": chat_text, "chatMedia": any_media, "chatMediaKinds": Value::Object(kinds)
          });
          (payload, any_media, chat_text)
        };
        let _ = any_media;
        run_cmd_snapshot(ctx, "cf_sync_set_content", payload);
        set_setup_status(ctx, &if key == "chatText" {
          format!("已{}「文字」：下次推送/拉取按新勾选执行（绝不删除本机已有数据）", if chat_text { "勾选" } else { "取消" })
        } else {
          "已更新同步内容勾选：下次推送/拉取按新勾选执行（绝不删除本机已有数据）".to_string()
        });
        refresh_now(ctx);
        return;
      }
      if other == "mob_presets_hdr" {
        // 卡 2 点击：在内部展开 / 收起 5 套预设
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        let cur = st.setup_toggles.get("mob_presets_open").copied().unwrap_or(false);
        st.setup_toggles.insert("mob_presets_open".into(), !cur);
        drop(st);
        refresh_now(ctx);
        return;
      }
      if let Some(new_id) = other.strip_prefix("mob_preset:") {
        let new_id = new_id.to_string();
        let raw = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).setup_inputs.get("mob_json").cloned().unwrap_or_default();
        if let Ok(mut cfg) = serde_json::from_str::<Value>(&raw) {
          if cfg.is_object() {
            cfg["defaultPresetId"] = Value::String(new_id.clone());
            let ctx2 = Arc::clone(ctx);
            let nid = new_id.clone();
            run_cmd(&ctx2, "save_mobile_kernel_config", json!({ "config": cfg }), move |ctx, res| match res {
              Ok(v) => {
                let pretty = serde_json::to_string_pretty(&v).unwrap_or_else(|_| v.to_string());
                let def = v.get("defaultPresetId").and_then(Value::as_str).unwrap_or("").to_string();
                let list = json!({ "default": def, "presets": v.get("presets").cloned().unwrap_or(json!([])) });
                let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
                st.setup_inputs.insert("mob_json".to_string(), pretty);
                st.setup_inputs.insert("mob_presets_list".to_string(), serde_json::to_string(&list).unwrap_or_default());
                drop(st);
                set_setup_status(ctx, &format!("已将预设 {nid} 设为当前默认手机预设"));
              }
              Err(e) => set_setup_status(ctx, &format!("切换手机预设失败：{}", e.chars().take(140).collect::<String>())),
            });
            return;
          }
        }
        set_setup_status(ctx, "请先点「读取当前手机内核配置」");
        return;
      }
      if let Some(pid) = other.strip_prefix("pool_nodes:") {
        let pool = snap
          .get("proxyPools")
          .and_then(Value::as_array)
          .and_then(|a| a.iter().find(|p| jstr(p, "id") == pid).cloned())
          .unwrap_or(Value::Null);
        let sub = pool.get("subscriptionUrl").and_then(Value::as_str).unwrap_or("").to_string();
        if !sub.trim().is_empty() {
          let ctx2 = Arc::clone(ctx);
          let sub2 = sub.clone();
          set_setup_status(ctx, "正在拉取订阅节点…");
          refresh_now(ctx);
          run_cmd(&ctx2, "fetch_subscription_nodes", json!({ "source": sub2 }), move |ctx, res| match res {
            Ok(v) => {
              let arr = v.as_array().cloned().or_else(|| v.get("nodes").and_then(Value::as_array).cloned()).unwrap_or_default();
              set_setup_status(ctx, &format!("订阅拉取完成：{} 个节点（再次点「查看节点列表」查看）", arr.len()));
            }
            Err(e) => set_setup_status(ctx, &format!("订阅拉取失败：{}", e.chars().take(140).collect::<String>())),
          });
          return;
        }
        let nodes = pool.get("subscriptionNodes").and_then(Value::as_array).cloned().unwrap_or_default();
        let items: Vec<DlgItem> = nodes
          .iter()
          .map(|n| DlgItem {
            id: SharedString::from(jstr(n, "id").to_string()),
            label: SharedString::from(jstr(n, "name").to_string()),
            sub: SharedString::from(jstr(n, "providerId").to_string()),
            glyph: SharedString::default(),
            color: slint::Color::from_rgb_u8(142, 142, 147),
            removable: false,
            checked: false,
            danger: false,
            collapsed: false,
          })
          .collect();
        let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
        st.dlg = DialogState { kind: 3, title: format!("代理池节点列表（{} 个）", nodes.len()), hint: if nodes.is_empty() { "还没有节点：请先编辑代理池填写订阅链接，或从节点文件导入".into() } else { "关闭即可返回".into() }, items, ..Default::default() };
        st.dlg_action = DlgAction::None;
        drop(st);
        refresh_now(ctx);
      } else if let Some(pid) = other.strip_prefix("pool_edit:") {
        open_pool_editor(ctx, pid);
        return;
      } else if other.starts_with("pool_import:") {
        run_cmd_snapshot(ctx, "import_proxy_pool_nodes_file", json!({}));
        set_setup_status(ctx, "已打开节点文件选择框…");
        refresh_now(ctx);
      } else if let Some(pid) = other.strip_prefix("pool_test:") {
        let pool = snap
          .get("proxyPools")
          .and_then(Value::as_array)
          .and_then(|a| a.iter().find(|p| jstr(p, "id") == pid).cloned())
          .unwrap_or(Value::Null);
        let proxies: Vec<String> = pool
          .get("proxies")
          .and_then(Value::as_array)
          .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
          .unwrap_or_default();
        let nodes: Vec<Value> = pool.get("subscriptionNodes").and_then(Value::as_array).cloned().unwrap_or_default();
        let bypass = pool.get("bypassTun").and_then(Value::as_bool).unwrap_or(true);
        let ipv6 = pool.get("enableIpv6").and_then(Value::as_bool).unwrap_or(false);
        let prov = default_test_provider_id(ctx);
        start_pool_test_run(ctx, prov, pid.to_string(), proxies, nodes, bypass, ipv6, false);
        return;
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
  let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
  st.mail_accounts = mailbox::load_accounts();
  if st.mail_active.is_empty() || !st.mail_accounts.iter().any(|a| a.id == st.mail_active) {
    st.mail_active = st.mail_accounts.first().map(|a| a.id.clone()).unwrap_or_default();
    st.mail_summaries = if st.mail_active.is_empty() { Vec::new() } else { mailbox::load_cache(&st.mail_active) };
    st.mail_selected = 0;
  }
}

fn mail_notify_new(ctx: &Arc<AppCtx>, acc: &MailAccount, items: &[MailSummary]) {
  let notify = ctx.state.lock().unwrap_or_else(|e| e.into_inner()).mail_notify;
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
  handle_mail_refresh_retry(ctx, only_new, false, 0);
}

/// V1.1.22（第 2 项）：后台自动轮询 / 页面预热 —— 已有本地邮件摘要时瞬断只记日志，绝不盖成大红异常条。
fn handle_mail_refresh_auto(ctx: &Arc<AppCtx>, only_new: bool) {
  handle_mail_refresh_retry(ctx, only_new, true, 0);
}

/// V1.1.18（第 14 项）：启动期代理/ sing-box 端口未就绪时静默等待重试（最多 6 次，约 1.5s 一次），绝不弹红条。
fn handle_mail_refresh_retry(ctx: &Arc<AppCtx>, only_new: bool, background: bool, retry: u32) {
  let (acc_id, polling) = {
    let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    if st.mail_busy {
      return;
    }
    if st.mail_active.is_empty() {
      toast_locked(&mut st, "请先添加一个邮箱");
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
    let res = mailbox::fetch_inbox_with_mode(&acc_id, only_new, background).await;
    let _ = slint::invoke_from_event_loop(move || {
      {
        let mut st = ctx2.state.lock().unwrap_or_else(|e| e.into_inner());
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
            // V1.1.15：失败原因已由邮箱页顶部红色报错条（last_error，完整换行 + 复制报错）完整展示；
            // 这里不再往筛选栏塞一条截断的「刷新失败：…」重复报错。
            st.mail_status.clear();
            st.mail_accounts = mailbox::load_accounts();
            drop(st);
            if mailbox::is_transient_startup_error(&e) && retry < 6 {
              let ctx3 = Arc::clone(&ctx2);
              std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(1500));
                let _ = slint::invoke_from_event_loop(move || {
                  handle_mail_refresh_retry(&ctx3, only_new, background, retry + 1);
                });
              });
              refresh_now(&ctx2);
              return;
            }
          }
        }
      }
      refresh_now(&ctx2);
    });
  });
}

fn mail_poll_tick(ctx: &Arc<AppCtx>) {
  let (due, accs) = {
    let st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    let now = now_ms();
    let interval_ms = st.mail_poll_secs.saturating_mul(1000).max(10_000);
    let due = st.mail_polling && !st.mail_busy && now.saturating_sub(st.mail_last_poll) >= interval_ms && !st.mail_accounts.is_empty();
    (due, st.mail_accounts.iter().map(|a| a.id.clone()).collect::<Vec<_>>())
  };
  if !due {
    return;
  }
  {
    let mut st = ctx.state.lock().unwrap_or_else(|e| e.into_inner());
    st.mail_last_poll = now_ms();
    st.mail_busy = true;
  }
  let ctx2 = Arc::clone(ctx);
  let rt = ctx.rt.clone();
  rt.spawn(async move {
    let mut results: Vec<(String, Result<mailbox::FetchOutcome, String>)> = Vec::new();
    for id in accs {
      let r = mailbox::fetch_inbox_with_mode(&id, true, true).await;
      results.push((id, r));
    }
    let _ = slint::invoke_from_event_loop(move || {
      let mut notify_list: Vec<(MailAccount, Vec<MailSummary>)> = Vec::new();
      {
        let mut st = ctx2.state.lock().unwrap_or_else(|e| e.into_inner());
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
