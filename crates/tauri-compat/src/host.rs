//! 宿主全局状态：路径、托管状态表、事件总线、主线程派发器、窗口/托盘操作回调。
//!
//! Slint 壳在启动时调用 [`init_host`]，然后注册 [`WindowOps`]、[`TrayOps`] 与主线程派发器。
//! core 里的 `AppHandle` / `Window` / `Webview` 等全部代理到这里。

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

/// 一个跨线程推送的事件（对应 tauri `emit` / `emit_to`）。
#[derive(Clone, Debug)]
pub struct HostEvent {
  pub name: String,
  pub target: Option<String>,
  pub payload: serde_json::Value,
}

type EventSender = tokio::sync::mpsc::UnboundedSender<HostEvent>;

#[derive(Default)]
pub struct EventBus {
  next_id: AtomicU64,
  subs: Mutex<HashMap<u64, EventSender>>,
}

impl EventBus {
  pub fn subscribe(&self, sender: EventSender) -> u64 {
    let id = self.next_id.fetch_add(1, Ordering::SeqCst) + 1;
    if let Ok(mut subs) = self.subs.lock() {
      subs.insert(id, sender);
    }
    id
  }

  pub fn unsubscribe(&self, id: u64) {
    if let Ok(mut subs) = self.subs.lock() {
      subs.remove(&id);
    }
  }

  pub fn publish(&self, event: HostEvent) {
    let mut dead = Vec::new();
    if let Ok(mut subs) = self.subs.lock() {
      subs.retain(|id, sender| {
        if sender.send(event.clone()).is_err() {
          dead.push(*id);
          false
        } else {
          true
        }
      });
      for id in dead {
        subs.remove(&id);
      }
    }
  }

  pub fn subscriber_count(&self) -> usize {
    self.subs.lock().map(|s| s.len()).unwrap_or(0)
  }
}

/// 宿主提供给 core 的窗口操作回调（由 Slint 壳实现）。
pub trait WindowOps: Send + Sync {
  fn show(&self);
  fn hide(&self);
  fn set_focus(&self);
  fn unminimize(&self);
  fn minimize(&self);
  fn maximize(&self);
  fn unmaximize(&self);
  fn is_maximized(&self) -> bool;
  fn is_minimized(&self) -> bool;
  fn is_visible(&self) -> bool;
  fn is_focused(&self) -> bool;
  /// 请求关闭：壳层按 `minimize_to_tray` 决定是隐藏到托盘还是真正退出。
  fn request_close(&self);
  fn set_title(&self, title: &str);
  fn hwnd(&self) -> Option<isize>;
  /// 逻辑像素（DIP）下的窗口客户区尺寸。
  fn inner_size_logical(&self) -> (f64, f64);
  /// 逻辑像素下的窗口左上角屏幕坐标。
  fn outer_position_logical(&self) -> (f64, f64);
  fn scale_factor(&self) -> f64;
  fn start_dragging(&self);
  fn quit(&self, exit_code: i32);
  fn set_always_on_top(&self, on_top: bool);
  /// 主显示器工作区（逻辑像素）：(x, y, w, h)。
  fn primary_work_area_logical(&self) -> Option<(f64, f64, f64, f64)>;
}

/// 托盘操作回调（由 Slint 壳的 `SystemTrayIcon` 实现）。
pub trait TrayOps: Send + Sync {
  fn set_tooltip(&self, tooltip: Option<&str>);
  fn set_toggle_text(&self, text: &str);
  fn set_quit_text(&self, text: &str);
}

/// 主线程派发器：把闭包投递到 UI（Slint）事件循环执行。
pub type MainThreadDispatcher = Arc<dyn Fn(Box<dyn FnOnce() + Send + 'static>) + Send + Sync>;

pub struct HostInner {
  pub app_data_dir: PathBuf,
  pub app_local_data_dir: PathBuf,
  pub app_config_dir: PathBuf,
  pub app_cache_dir: PathBuf,
  pub download_dir: PathBuf,
  pub desktop_dir: PathBuf,
  pub document_dir: PathBuf,
  pub home_dir: PathBuf,
  pub temp_dir: PathBuf,
  pub resource_dir: PathBuf,
  pub identifier: String,
  pub product_name: String,
  pub version: (u64, u64, u64),
  pub version_string: String,
  pub events: EventBus,
  state: RwLock<HashMap<TypeId, &'static (dyn Any + Send + Sync)>>,
  window_ops: RwLock<Option<Arc<dyn WindowOps>>>,
  tray_ops: RwLock<Option<Arc<dyn TrayOps>>>,
  main_thread: RwLock<Option<MainThreadDispatcher>>,
  ui_thread_id: AtomicU64,
  quitting: AtomicBool,
}

static HOST: OnceLock<HostInner> = OnceLock::new();

fn env_dir(var: &str) -> PathBuf {
  std::env::var_os(var).map(PathBuf::from).unwrap_or_default()
}

/// 默认宿主配置：数据目录沿用 `%APPDATA%\com.commandroom.app`（与旧版共用）。
pub fn default_host_config() -> HostConfig {
  let identifier = "com.commandroom.app".to_string();
  let app_data_dir = env_dir("APPDATA").join(&identifier);
  let app_local_data_dir = env_dir("LOCALAPPDATA").join(&identifier);
  let app_config_dir = app_data_dir.clone();
  let app_cache_dir = app_local_data_dir.clone();
  let home_dir = env_dir("USERPROFILE");
  let download_dir = home_dir.join("Downloads");
  let desktop_dir = home_dir.join("Desktop");
  let document_dir = home_dir.join("Documents");
  let temp_dir = env_dir("TEMP");
  HostConfig {
    app_data_dir,
    app_local_data_dir,
    app_config_dir,
    app_cache_dir,
    download_dir,
    desktop_dir,
    document_dir,
    home_dir,
    temp_dir,
    resource_dir: PathBuf::new(),
    identifier,
    product_name: "Alan".to_string(),
    version: (40, 0, 0),
    version_string: crate::APP_VERSION.to_string(),
  }
}

#[derive(Clone, Debug)]
pub struct HostConfig {
  pub app_data_dir: PathBuf,
  pub app_local_data_dir: PathBuf,
  pub app_config_dir: PathBuf,
  pub app_cache_dir: PathBuf,
  pub download_dir: PathBuf,
  pub desktop_dir: PathBuf,
  pub document_dir: PathBuf,
  pub home_dir: PathBuf,
  pub temp_dir: PathBuf,
  pub resource_dir: PathBuf,
  pub identifier: String,
  pub product_name: String,
  pub version: (u64, u64, u64),
  pub version_string: String,
}

/// 初始化宿主（只生效一次；重复调用直接返回已有宿主）。
pub fn init_host(config: HostConfig) -> &'static HostInner {
  let inner = HostInner {
    app_data_dir: config.app_data_dir,
    app_local_data_dir: config.app_local_data_dir,
    app_config_dir: config.app_config_dir,
    app_cache_dir: config.app_cache_dir,
    download_dir: config.download_dir,
    desktop_dir: config.desktop_dir,
    document_dir: config.document_dir,
    home_dir: config.home_dir,
    temp_dir: config.temp_dir,
    resource_dir: config.resource_dir,
    identifier: config.identifier,
    product_name: config.product_name,
    version: config.version,
    version_string: config.version_string,
    events: EventBus::default(),
    state: RwLock::new(HashMap::new()),
    window_ops: RwLock::new(None),
    tray_ops: RwLock::new(None),
    main_thread: RwLock::new(None),
    ui_thread_id: AtomicU64::new(0),
    quitting: AtomicBool::new(false),
  };
  let _ = HOST.set(inner);
  host()
}

/// 取宿主；若尚未初始化则以默认配置惰性初始化（便于单测 / 提前调用的库函数）。
pub fn host() -> &'static HostInner {
  if let Some(h) = HOST.get() {
    return h;
  }
  let _ = init_host(default_host_config());
  HOST.get().expect("host initialized")
}

pub fn is_initialized() -> bool {
  HOST.get().is_some()
}

pub fn set_window_ops(ops: Arc<dyn WindowOps>) {
  if let Ok(mut w) = host().window_ops.write() {
    *w = Some(ops);
  }
}

pub fn window_ops() -> Option<Arc<dyn WindowOps>> {
  host().window_ops.read().ok().and_then(|w| w.clone())
}

pub fn set_tray_ops(ops: Arc<dyn TrayOps>) {
  if let Ok(mut w) = host().tray_ops.write() {
    *w = Some(ops);
  }
}

pub fn tray_ops() -> Option<Arc<dyn TrayOps>> {
  host().tray_ops.read().ok().and_then(|w| w.clone())
}

pub fn set_main_thread_dispatcher(dispatcher: MainThreadDispatcher) {
  if let Ok(mut w) = host().main_thread.write() {
    *w = Some(dispatcher);
  }
}

/// 标记当前线程为 UI 主线程（Slint 事件循环所在线程）。
pub fn mark_ui_thread() {
  let id = current_thread_id();
  host().ui_thread_id.store(id, Ordering::SeqCst);
}

fn current_thread_id() -> u64 {
  // std::thread::ThreadId 不是数字；用哈希稳定映射（仅用于同线程判断）。
  use std::hash::{Hash, Hasher};
  let mut hasher = std::collections::hash_map::DefaultHasher::new();
  std::thread::current().id().hash(&mut hasher);
  hasher.finish()
}

pub fn is_ui_thread() -> bool {
  let marked = host().ui_thread_id.load(Ordering::SeqCst);
  marked != 0 && marked == current_thread_id()
}

/// 在 UI 主线程执行闭包；若已在主线程则直接执行；若壳尚未注册派发器则直接执行。
pub fn run_on_main_thread<F: FnOnce() + Send + 'static>(f: F) {
  if is_ui_thread() {
    f();
    return;
  }
  let dispatcher = host().main_thread.read().ok().and_then(|w| w.clone());
  match dispatcher {
    Some(d) => d(Box::new(f)),
    None => f(),
  }
}

pub fn mark_quitting() {
  host().quitting.store(true, Ordering::SeqCst);
}

pub fn is_quitting() -> bool {
  host().quitting.load(Ordering::SeqCst)
}

/// 托管状态（替代 tauri 的 `manage` / `state`）。存成 `'static` 引用（进程生命周期）。
pub fn manage_state<T: Send + Sync + 'static>(value: T) -> bool {
  let host = host();
  let key = TypeId::of::<T>();
  if let Ok(map) = host.state.read() {
    if map.contains_key(&key) {
      return false;
    }
  }
  let leaked: &'static (dyn Any + Send + Sync) = Box::leak(Box::new(value));
  if let Ok(mut map) = host.state.write() {
    map.insert(key, leaked);
  }
  true
}

pub fn try_get_state<T: Send + Sync + 'static>() -> Option<&'static T> {
  let host = host();
  let key = TypeId::of::<T>();
  let map = host.state.read().ok()?;
  let any = *map.get(&key)?;
  any.downcast_ref::<T>()
}

/// 订阅层面：供 Slint 桥接使用（`HostEvent` 走 tokio unbounded channel）。
pub fn subscribe_events(sender: tokio::sync::mpsc::UnboundedSender<HostEvent>) -> u64 {
  host().events.subscribe(sender)
}

pub fn unsubscribe_events(id: u64) {
  host().events.unsubscribe(id);
}
