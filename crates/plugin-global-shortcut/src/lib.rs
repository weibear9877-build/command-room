//! `tauri-plugin-global-shortcut` 兼容外观：用 `global-hotkey` 实现同一套 API
//! （`CommandOrControl+…` 语法、`on_shortcut` / `unregister_all`）。
//!
//! Windows 下 `global-hotkey` 要求「注册热键的线程同时跑 Win32 消息循环」，因此这里起一个
//! 专用线程：创建 `GlobalHotKeyManager`、跑 `GetMessage` 循环，所有注册/注销请求都排队到它。

use std::collections::HashMap;
use std::fmt;
use std::str::FromStr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};

use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager};
use tauri::app::AppHandle;
use tauri::types::{Runtime, Wry};

#[derive(Debug)]
pub enum Error {
  Hotkey(String),
  NoManager,
}

impl fmt::Display for Error {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match self {
      Error::Hotkey(msg) => write!(f, "{msg}"),
      Error::NoManager => write!(f, "全局快捷键线程未启动"),
    }
  }
}

impl std::error::Error for Error {}

impl From<Error> for String {
  fn from(err: Error) -> Self {
    err.to_string()
  }
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShortcutState {
  Pressed,
  Released,
}

#[derive(Clone, Debug)]
pub struct Shortcut {
  raw: String,
}

impl Shortcut {
  pub fn id(&self) -> &str {
    &self.raw
  }
  pub fn matches(&self, other: &str) -> bool {
    self.raw.eq_ignore_ascii_case(other)
  }
}

impl fmt::Display for Shortcut {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str(&self.raw)
  }
}

#[derive(Clone, Copy, Debug)]
pub struct ShortcutEvent {
  pub state: ShortcutState,
  pub id: u32,
}

type Handler = Arc<dyn Fn(ShortcutState) + Send + Sync + 'static>;

enum HotkeyCmd {
  Register {
    raw: String,
    hotkey: HotKey,
    reply: mpsc::SyncSender<Result<u32>>,
  },
  UnregisterAll {
    reply: mpsc::SyncSender<Result<()>>,
  },
}

static REQUESTS: Mutex<Option<mpsc::Sender<HotkeyCmd>>> = Mutex::new(None);
static HANDLERS: OnceLock<Mutex<HashMap<u32, (HotKey, Handler)>>> = OnceLock::new();
static START_GUARD: Mutex<bool> = Mutex::new(false);
/// 热键消息泵线程 ID（Windows：注册/注销入队后用 PostThreadMessage 唤醒阻塞中的 GetMessageW）
static HOTKEY_TID: AtomicU32 = AtomicU32::new(0);

#[cfg(windows)]
fn wake_thread() {
  let tid = HOTKEY_TID.load(Ordering::SeqCst);
  if tid != 0 {
    unsafe {
      use windows::Win32::Foundation::{LPARAM, WPARAM};
      use windows::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_APP};
      let _ = PostThreadMessageW(tid, WM_APP, WPARAM(0), LPARAM(0));
    }
  }
}

#[cfg(not(windows))]
fn wake_thread() {}

fn handlers() -> &'static Mutex<HashMap<u32, (HotKey, Handler)>> {
  HANDLERS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn dispatch(event: GlobalHotKeyEvent) {
  let state = match event.state {
    global_hotkey::HotKeyState::Pressed => ShortcutState::Pressed,
    global_hotkey::HotKeyState::Released => ShortcutState::Released,
  };
  let handler = handlers()
    .lock()
    .ok()
    .and_then(|map| map.get(&event.id).map(|(_, h)| Arc::clone(h)));
  if let Some(handler) = handler {
    handler(state);
  }
}

#[cfg(windows)]
fn run_loop(rx: mpsc::Receiver<HotkeyCmd>, ready: mpsc::SyncSender<Result<()>>) {
  use windows::Win32::UI::WindowsAndMessaging::{GetMessageW, MSG};

  let manager = match GlobalHotKeyManager::new() {
    Ok(m) => m,
    Err(err) => {
      let _ = ready.send(Err(Error::Hotkey(format!("创建全局快捷键管理器失败: {err}"))));
      return;
    }
  };
  let _ = GlobalHotKeyEvent::set_event_handler(Some(dispatch));
  HOTKEY_TID.store(unsafe { windows::Win32::System::Threading::GetCurrentThreadId() }, Ordering::SeqCst);
  let _ = ready.send(Ok(()));

  // 热键消息泵：GlobalHotKeyManager 已在当前线程注册隐藏窗口，必须在本线程跑消息循环。
  let mut msg = MSG::default();
  loop {
    // 先处理排队的注册/注销请求（不阻塞）。
    while let Ok(cmd) = rx.try_recv() {
      match cmd {
        HotkeyCmd::Register { raw, hotkey, reply } => {
          let res = manager
            .register(hotkey)
            .map(|_| hotkey.id())
            .map_err(|err| Error::Hotkey(format!("快捷键格式无效或已被其他应用占用: {err}")));
          let _ = raw;
          let _ = reply.send(res);
        }
        HotkeyCmd::UnregisterAll { reply } => {
          // global-hotkey 0.8 需要传入已注册列表才注销；逐个 unregister。
          let hotkeys: Vec<HotKey> = handlers()
            .lock()
            .map(|mut m| m.drain().map(|(_, (hk, _))| hk).collect())
            .unwrap_or_default();
          let mut last_err = None;
          for hk in hotkeys {
            if let Err(err) = manager.unregister(hk) {
              last_err = Some(err);
            }
          }
          let _ = reply.send(match last_err {
            Some(err) => Err(Error::Hotkey(format!("注销快捷键失败: {err}"))),
            None => Ok(()),
          });
        }
      }
    }
    // 阻塞取一条窗口消息（WM_HOTKEY 由 GlobalHotKeyManager 的 WndProc 转成 GlobalHotKeyEvent）。
    let ret = unsafe { GetMessageW(&mut msg, None, 0, 0) };
    if ret.0 <= 0 {
      break;
    }
  }
}

#[cfg(not(windows))]
fn run_loop(rx: mpsc::Receiver<HotkeyCmd>, ready: mpsc::SyncSender<Result<()>>) {
  let manager = match GlobalHotKeyManager::new() {
    Ok(m) => m,
    Err(err) => {
      let _ = ready.send(Err(Error::Hotkey(format!("创建全局快捷键管理器失败: {err}"))));
      return;
    }
  };
  let _ = GlobalHotKeyEvent::set_event_handler(Some(dispatch));
  let _ = ready.send(Ok(()));
  while let Ok(cmd) = rx.recv() {
    match cmd {
      HotkeyCmd::Register { hotkey, reply, .. } => {
        let res = manager
          .register(hotkey)
          .map(|_| hotkey.id())
          .map_err(|err| Error::Hotkey(format!("快捷键格式无效或已被其他应用占用: {err}")));
        let _ = reply.send(res);
      }
      HotkeyCmd::UnregisterAll { reply } => {
        let _ = reply.send(Ok(()));
      }
    }
  }
}

fn ensure_thread() -> Result<mpsc::Sender<HotkeyCmd>> {
  if let Ok(guard) = REQUESTS.lock() {
    if let Some(tx) = guard.as_ref() {
      return Ok(tx.clone());
    }
  }
  let mut started = START_GUARD.lock().map_err(|_| Error::NoManager)?;
  if let Ok(guard) = REQUESTS.lock() {
    if let Some(tx) = guard.as_ref() {
      return Ok(tx.clone());
    }
  }
  let (tx, rx) = mpsc::channel::<HotkeyCmd>();
  let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<()>>(1);
  std::thread::Builder::new()
    .name("alan-hotkeys".to_string())
    .spawn(move || run_loop(rx, ready_tx))
    .map_err(|err| Error::Hotkey(format!("启动全局快捷键线程失败: {err}")))?;
  match ready_rx.recv() {
    Ok(Ok(())) => {}
    Ok(Err(err)) => return Err(err),
    Err(_) => return Err(Error::NoManager),
  }
  *started = true;
  if let Ok(mut guard) = REQUESTS.lock() {
    *guard = Some(tx.clone());
  }
  Ok(tx)
}

pub struct GlobalShortcut<R: Runtime> {
  _marker: std::marker::PhantomData<fn() -> R>,
}

impl<R: Runtime> GlobalShortcut<R> {
  pub fn on_shortcut<F>(&self, shortcut: &str, handler: F) -> Result<Shortcut>
  where
    F: Fn(&AppHandle<R>, &Shortcut, ShortcutEvent) + Send + Sync + 'static,
  {
    let hotkey = HotKey::from_str(shortcut.trim()).map_err(|err| {
      Error::Hotkey(format!("快捷键格式无效或已被其他应用占用: {err}"))
    })?;
    let app = AppHandle::<R>::new();
    let shortcut_obj = Shortcut {
      raw: shortcut.trim().to_string(),
    };
    let shortcut_for_cb = shortcut_obj.clone();
    let handler = Arc::new(handler);
    // 先占位 handler（用 hotkey id），注册成功即生效。
    if let Ok(mut map) = handlers().lock() {
      map.insert(hotkey.id(), (hotkey, {
        let handler = Arc::clone(&handler);
        let shortcut_obj = shortcut_for_cb;
        let app = app;
        Arc::new(move |state: ShortcutState| {
          handler(
            &app,
            &shortcut_obj,
            ShortcutEvent {
              state,
              id: hotkey.id(),
            },
          );
        })
      }));
    }
    let tx = ensure_thread()?;
    let (reply_tx, reply_rx) = mpsc::sync_channel(1);
    tx.send(HotkeyCmd::Register {
      raw: shortcut_obj.raw.clone(),
      hotkey,
      reply: reply_tx,
    })
    .map_err(|_| Error::NoManager)?;
    wake_thread();
    match reply_rx.recv() {
      Ok(Ok(_id)) => Ok(shortcut_obj),
      Ok(Err(err)) => {
        if let Ok(mut map) = handlers().lock() {
          map.remove(&hotkey.id());
        }
        Err(err)
      }
      Err(_) => Err(Error::NoManager),
    }
  }

  pub fn unregister(&self, shortcut: &Shortcut) -> Result<()> {
    let hotkey = HotKey::from_str(shortcut.raw.trim())
      .map_err(|err| Error::Hotkey(format!("快捷键格式无效: {err}")))?;
    if let Ok(mut map) = handlers().lock() {
      map.remove(&hotkey.id());
    }
    let tx = ensure_thread()?;
    let (reply_tx, reply_rx) = mpsc::sync_channel(1);
    tx.send(HotkeyCmd::UnregisterAll { reply: reply_tx })
      .map_err(|_| Error::NoManager)?;
    wake_thread();
    let _ = reply_rx.recv();
    Ok(())
  }

  /// 注销全部已注册热键（线程内逐个 unregister 并清空回调表）。
  pub fn unregister_all(&self) -> Result<()> {
    let tx = ensure_thread()?;
    let (reply_tx, reply_rx) = mpsc::sync_channel(1);
    let _ = tx.send(HotkeyCmd::UnregisterAll { reply: reply_tx });
    wake_thread();
    let _ = reply_rx.recv();
    Ok(())
  }

  pub fn is_registered(&self, shortcut: &str) -> bool {
    HotKey::from_str(shortcut.trim())
      .ok()
      .and_then(|hk| handlers().lock().ok().map(|m| m.contains_key(&hk.id())))
      .unwrap_or(false)
  }
}

pub trait GlobalShortcutExt<R: Runtime = Wry> {
  fn global_shortcut(&self) -> GlobalShortcut<R>;
}

impl<R: Runtime> GlobalShortcutExt<R> for AppHandle<R> {
  fn global_shortcut(&self) -> GlobalShortcut<R> {
    let _ = ensure_thread();
    GlobalShortcut {
      _marker: std::marker::PhantomData,
    }
  }
}

/// 旧版 `builder.plugin(tauri_plugin_global_shortcut::Builder::new().build())` 的占位。
pub struct Builder;

impl Builder {
  pub fn new() -> Self {
    Self
  }
  pub fn build(self) -> Self {
    self
  }
}

impl Default for Builder {
  fn default() -> Self {
    Self::new()
  }
}

#[allow(dead_code)]
fn _touch() {
  let _ = AtomicU32::new(0).load(Ordering::Relaxed);
}
