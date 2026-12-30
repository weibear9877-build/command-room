// Alan Slint V1 · 原生桌面版（Slint 1.19，无 WebView2 / 无 Tauri 运行时）
//
// 启动流程（对照旧版 v39.7.5 的 lib.rs::run() + setup()）：
//   CLI cue 回调转发 → 单实例互斥体 → 宿主初始化（%APPDATA%\com.commandroom.app 只读挂载）→
//   tokio 运行时 → Slint 主窗 + 托盘 → `alan_core::bootstrap`（SessionManager / 托盘菜单项 /
//   急停快捷键 / 通知回调 / run_startup_tasks）→ `dispatch("get_manager_state")` 首帧 →
//   订阅 `manager-state-changed` 等事件。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

slint::include_modules!();

mod vm;
#[cfg(windows)]
mod win32_frame;

use serde::{Deserialize, Serialize};
use slint::{ComponentHandle, ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::host::{self, HostEvent, TrayOps};
use tauri::Manager;

static SHUTDOWN_DONE: AtomicBool = AtomicBool::new(false);

/// 本地 UI 偏好（蓝图 §2.2：`%APPDATA%\com.commandroom.app\native-ui-prefs.json`，Slint 版自己的文件）。
#[derive(Default, Serialize, Deserialize)]
struct NativeUiPrefs {
  #[serde(default)]
  theme: Option<String>,
  #[serde(default)]
  collapsed_groups: Vec<String>,
}

fn prefs_path(app_data_dir: &Path) -> PathBuf {
  app_data_dir.join("native-ui-prefs.json")
}

fn load_prefs(app_data_dir: &Path) -> NativeUiPrefs {
  std::fs::read_to_string(prefs_path(app_data_dir))
    .ok()
    .and_then(|raw| serde_json::from_str::<NativeUiPrefs>(&raw).ok())
    .unwrap_or_default()
}

fn save_prefs(app_data_dir: &Path, prefs: &NativeUiPrefs) {
  let _ = std::fs::create_dir_all(app_data_dir);
  if let Ok(text) = serde_json::to_string_pretty(prefs) {
    let _ = std::fs::write(prefs_path(app_data_dir), text);
  }
}

fn process_name() -> String {
  std::env::current_exe()
    .ok()
    .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
    .unwrap_or_else(|| "AlanNative.exe".to_string())
}

/// 标题栏 X / Alt+F4 / core `Window::close()` 统一入口：交给 core 的 CloseRequested 逻辑
/// （最小化到托盘设置开启时 core 会调 `win.hide()` 并 prevent_close）。
pub fn handle_close_request(ui: &MainWindow) {
  let _ = ui;
  let app = tauri::AppHandle::<tauri::Wry>::new();
  let api = tauri::CloseRequestApi::new();
  let ev = tauri::WindowEvent::CloseRequested { api: api.clone() };
  let prevented = alan_core::handle_main_window_event(&app, &ev);
  if !prevented {
    quit_app_ui_thread();
  }
}

/// 真正退出（UI 线程）：标记退出意图 → 存窗口状态 → core 收尾（等同旧版 RunEvent::Exit）→ 停事件循环。
pub fn quit_app_ui_thread() {
  if SHUTDOWN_DONE.swap(true, Ordering::SeqCst) {
    return;
  }
  let app = tauri::AppHandle::<tauri::Wry>::new();
  alan_core::mark_quit_requested();
  alan_core::save_window_state_on_exit(&app);
  alan_core::shutdown(&app);
  let _ = slint::quit_event_loop();
}

struct TrayOpsImpl {
  tray: Arc<Mutex<Option<slint::Weak<AlanTray>>>>,
}

impl TrayOps for TrayOpsImpl {
  fn set_tooltip(&self, tooltip: Option<&str>) {
    let Some(text) = tooltip.map(|t| t.to_string()) else {
      return;
    };
    let weak = self.tray.lock().ok().and_then(|g| g.clone());
    if let Some(weak) = weak {
      let _ = slint::invoke_from_event_loop(move || {
        if let Some(tray) = weak.upgrade() {
          tray.set_tooltip_text(SharedString::from(text));
        }
      });
    }
  }

  fn set_toggle_text(&self, text: &str) {
    let text = text.to_string();
    let weak = self.tray.lock().ok().and_then(|g| g.clone());
    if let Some(weak) = weak {
      let _ = slint::invoke_from_event_loop(move || {
        if let Some(tray) = weak.upgrade() {
          tray.set_toggle_text(SharedString::from(text));
        }
      });
    }
  }

  fn set_quit_text(&self, text: &str) {
    let text = text.to_string();
    let weak = self.tray.lock().ok().and_then(|g| g.clone());
    if let Some(weak) = weak {
      let _ = slint::invoke_from_event_loop(move || {
        if let Some(tray) = weak.upgrade() {
          tray.set_quit_text(SharedString::from(text));
        }
      });
    }
  }
}

fn apply_initial_geometry(ui: &MainWindow, app_data_dir: &Path) {
  let ((x, y), (w, h)) = alan_core::compute_main_window_geometry(app_data_dir);
  ui.window().set_position(slint::LogicalPosition::new(x as f32, y as f32));
  ui.window().set_size(slint::LogicalSize::new(w as f32, h as f32));
}

#[cfg(windows)]
fn current_hwnd(ui: &MainWindow) -> isize {
  use slint::winit_030::WinitWindowAccessor;
  let mut out = 0isize;
  ui.window().with_winit_window(|w| {
    use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if let Ok(handle) = w.window_handle() {
      if let RawWindowHandle::Win32(h) = handle.as_raw() {
        out = h.hwnd.get() as isize;
      }
    }
  });
  out
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
  // 1) 第二实例带 cue:// 回调参数：转给已运行实例（与旧版 run() 一致）
  if alan_core::try_forward_cue_callback_from_cli() {
    return Ok(());
  }

  // 2) 单实例（独立键 com.commandroom.app.native-slint；与旧版 Tauri 单实例互不干扰）
  #[cfg(windows)]
  let _single_instance = match win32_frame::acquire_single_instance() {
    Some(guard) => guard,
    None => return Ok(()),
  };

  // 3) 加密提供方 + 宿主初始化（数据目录 = %APPDATA%\com.commandroom.app，与旧版完全共用）
  alan_core::install_crypto_provider();
  host::init_host(host::default_host_config());
  host::mark_ui_thread();

  // 4) tokio 运行时（core 的 tauri::async_runtime::spawn 全部跑在这里）
  let rt = tokio::runtime::Builder::new_multi_thread()
    .enable_all()
    .thread_name("alan-core-rt")
    .build()?;
  tauri::async_runtime::set(rt.handle().clone());

  let app_data_dir = host::host().app_data_dir.clone();

  // 5) Slint 主窗
  let ui = MainWindow::new()?;
  ui.set_process_name(SharedString::from(process_name()));
  ui.set_version_label(SharedString::from("Alan Slint V1"));
  ui.set_rail_index(1);

  // 6) 宿主回调：WindowOps / 主线程派发器
  #[cfg(windows)]
  host::set_window_ops(Arc::new(win32_frame::MainWindowOps { ui: ui.as_weak() }));
  host::set_main_thread_dispatcher(Arc::new(|f| {
    let _ = slint::invoke_from_event_loop(move || f());
  }));

  // 7) 托盘（Slint SystemTrayIcon，Windows 走 Shell_NotifyIcon）
  let tray_weak_slot: Arc<Mutex<Option<slint::Weak<AlanTray>>>> = Arc::new(Mutex::new(None));
  let tray = AlanTray::new()?;
  if let Ok(mut slot) = tray_weak_slot.lock() {
    *slot = Some(tray.as_weak());
  }
  host::set_tray_ops(Arc::new(TrayOpsImpl {
    tray: Arc::clone(&tray_weak_slot),
  }));
  {
    let ui_weak = ui.as_weak();
    tray.on_toggle_requested(move || {
      if ui_weak.upgrade().is_none() {
        return;
      }
      alan_core::SessionManager::toggle_main_window(&tauri::AppHandle::<tauri::Wry>::new());
    });
  }
  tray.on_quit_requested(move || {
    quit_app_ui_thread();
  });

  // 8) core 启动（等价旧版 setup() 里与业务相关的部分；不建任何 WebView2/主窗）
  let app_handle = tauri::AppHandle::<tauri::Wry>::new();
  let _session_mgr = match alan_core::bootstrap(&app_handle) {
    Ok(mgr) => mgr,
    Err(err) => {
      eprintln!("alan_core::bootstrap failed: {err}");
      return Err(err.into());
    }
  };

  // 9) UI 状态 + 偏好
  let state = Arc::new(Mutex::new(vm::VmState::default()));
  let prefs = load_prefs(&app_data_dir);
  let dark = prefs.theme.as_deref() == Some("dark");
  {
    let mut st = state.lock().unwrap();
    st.collapsed = prefs.collapsed_groups.iter().cloned().collect();
  }
  ui.set_dark(dark);

  let prefs_saved = Arc::new(Mutex::new(prefs));
  let persist_prefs = {
    let app_data_dir = app_data_dir.clone();
    let state = Arc::clone(&state);
    let prefs_saved = Arc::clone(&prefs_saved);
    move |dark: bool| {
      if let Ok(mut p) = prefs_saved.lock() {
        p.theme = Some(if dark { "dark".into() } else { "light".into() });
        if let Ok(st) = state.lock() {
          p.collapsed_groups = st.collapsed.iter().cloned().collect();
        }
        save_prefs(&app_data_dir, &p);
      }
    }
  };

  // 10) 首次快照（dispatch 228 命令分发器中的 get_manager_state）
  {
    let state = Arc::clone(&state);
    let ui_weak = ui.as_weak();
    rt.spawn(async move {
      match alan_core::dispatch("get_manager_state", serde_json::json!({})).await {
        Ok(value) => {
          {
            let mut st = state.lock().unwrap();
            st.last_state_version = value
              .get("stateVersion")
              .and_then(|v| v.as_u64())
              .unwrap_or(0);
            st.snapshot = Some(value);
          }
          let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = ui_weak.upgrade() {
              let st = state.lock().unwrap().clone();
              vm::apply(&ui, &st);
            }
          });
        }
        Err(err) => eprintln!("get_manager_state failed: {err}"),
      }
    });
  }

  // 11) 事件订阅：manager-state-changed（快照）/ manager-stream-text 等（P1 仅消费快照）
  {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<HostEvent>();
    host::subscribe_events(tx);
    let state = Arc::clone(&state);
    let ui_weak = ui.as_weak();
    rt.spawn(async move {
      while let Some(ev) = rx.recv().await {
        match ev.name.as_str() {
          "manager-state-changed" | "manager" => {
            let version = ev
              .payload
              .get("stateVersion")
              .and_then(|v| v.as_u64())
              .unwrap_or(0);
            {
              let mut st = state.lock().unwrap();
              if version != 0 && version < st.last_state_version {
                continue;
              }
              st.last_state_version = version;
              st.snapshot = Some(ev.payload.clone());
            }
            let state_cb = Arc::clone(&state);
            let weak_cb = ui_weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
              if let Some(ui) = weak_cb.upgrade() {
                let st = state_cb.lock().unwrap().clone();
                vm::apply(&ui, &st);
              }
            });
          }
          _ => {
            // P1：其余 16 个事件先只记录；P2–P4 逐项接入（fp-* / ai-reply-notify / download-event 等）
          }
        }
      }
    });
  }

  // 12) 交互回调
  {
    let ui_weak = ui.as_weak();
    let state = Arc::clone(&state);
    let persist = persist_prefs.clone();
    ui.on_toggle_theme(move || {
      let Some(ui) = ui_weak.upgrade() else { return };
      let next = !ui.get_dark();
      ui.set_dark(next);
      persist(next);
    });
  }
  {
    let ui_weak = ui.as_weak();
    ui.on_minimize_window(move || {
      if let Some(ui) = ui_weak.upgrade() {
        ui.window().set_minimized(true);
      }
    });
  }
  {
    let ui_weak = ui.as_weak();
    ui.on_toggle_maximize_window(move || {
      if let Some(ui) = ui_weak.upgrade() {
        let cur = ui.window().is_maximized();
        ui.window().set_maximized(!cur);
      }
    });
  }
  {
    let ui_weak = ui.as_weak();
    ui.on_close_window(move || {
      if let Some(ui) = ui_weak.upgrade() {
        handle_close_request(&ui);
      }
    });
  }
  {
    let ui_weak = ui.as_weak();
    let state = Arc::clone(&state);
    ui.on_account_clicked(move |key| {
      let Some(ui) = ui_weak.upgrade() else { return };
      {
        let mut st = state.lock().unwrap();
        st.selected = Some(key.to_string());
      }
      let st = state.lock().unwrap().clone();
      vm::apply(&ui, &st);
    });
  }
  {
    let ui_weak = ui.as_weak();
    let state = Arc::clone(&state);
    let persist = persist_prefs.clone();
    ui.on_group_clicked(move |key| {
      let Some(ui) = ui_weak.upgrade() else { return };
      {
        let mut st = state.lock().unwrap();
        let k = key.to_string();
        if !st.collapsed.remove(&k) {
          st.collapsed.insert(k);
        }
      }
      let st = state.lock().unwrap().clone();
      vm::apply(&ui, &st);
      persist(ui.get_dark());
    });
  }
  {
    let ui_weak = ui.as_weak();
    let state = Arc::clone(&state);
    ui.on_search_edited(move |text| {
      let Some(ui) = ui_weak.upgrade() else { return };
      {
        let mut st = state.lock().unwrap();
        st.search = text.to_string();
        ui.set_search_text(text);
      }
      let st = state.lock().unwrap().clone();
      vm::apply(&ui, &st);
    });
  }
  ui.on_rail_clicked(move |idx| {
    // P1：竖栏 消息/通讯录/同步/设置 先做视觉选中（各页面 P2/P4 接入）
    let _ = idx;
  });
  {
    let ui_weak = ui.as_weak();
    ui.on_stage_tab_clicked(move |mode| {
      if let Some(ui) = ui_weak.upgrade() {
        ui.set_active_mode(mode);
      }
    });
  }

  // 13) 关闭请求（Alt+F4 / 系统关闭）走 core 的 CloseRequested 逻辑
  {
    let ui_weak = ui.as_weak();
    ui.window().on_close_requested(move || {
      if let Some(ui) = ui_weak.upgrade() {
        handle_close_request(&ui);
      }
      slint::CloseRequestResponse::KeepWindowShown
    });
  }

  // 14) 初始几何（scale=1 兜底；拿到 HWND 后会按真实 DPI/工作区再套一次）
  apply_initial_geometry(&ui, &app_data_dir);

  // 15) 250ms 节拍：同步 HWND / DPI / 最大化状态 / 焦点 / 几何变化给 core
  let timer = Timer::default();
  let ui_timer = ui.as_weak();
  let frame_installed = Arc::new(AtomicBool::new(false));
  let last_focus = Arc::new(AtomicBool::new(false));
  let last_geom: Arc<Mutex<Option<(i32, i32, u32, u32)>>> = Arc::new(Mutex::new(None));
  let app_data_dir_timer = app_data_dir.clone();
  timer.start(TimerMode::Repeated, Duration::from_millis(250), move || {
    let Some(ui) = ui_timer.upgrade() else { return };
    #[cfg(windows)]
    {
      win32_frame::update_geometry_from_ui(&ui);
      if !frame_installed.load(Ordering::SeqCst) {
        let hwnd = current_hwnd(&ui);
        if hwnd != 0 {
          if win32_frame::install_frame(hwnd) {
            frame_installed.store(true, Ordering::SeqCst);
            // 真实 DPI/工作区已知：按旧版 v31.1 算法套用窗口位置与大小
            apply_initial_geometry(&ui, &app_data_dir_timer);
          }
        }
      }
      let maximized = win32_frame::MAXIMIZED.load(Ordering::SeqCst);
      if ui.get_is_maximized() != maximized {
        ui.set_is_maximized(maximized);
      }
      // 焦点变化 → core（触发失焦留存/回前台静默同步）
      let focused = win32_frame::FOCUSED.load(Ordering::SeqCst);
      if focused != last_focus.swap(focused, Ordering::SeqCst) {
        let app = tauri::AppHandle::<tauri::Wry>::new();
        let ev = tauri::WindowEvent::Focused(focused);
        alan_core::handle_main_window_event(&app, &ev);
      }
      // 几何变化 → core（节流保存 window-state.json + 16ms 防抖 recompute bounds）
      let size = ui.window().size();
      let pos = ui.window().position();
      let cur = (pos.x, pos.y, size.width, size.height);
      let changed = match last_geom.lock() {
        Ok(mut g) => {
          let different = g.map(|prev| prev != cur).unwrap_or(false);
          *g = Some(cur);
          different
        }
        Err(_) => false,
      };
      if changed && frame_installed.load(Ordering::SeqCst) {
        let app = tauri::AppHandle::<tauri::Wry>::new();
        let ev = tauri::WindowEvent::Resized(tauri::PhysicalSize::new(size.width, size.height));
        alan_core::handle_main_window_event(&app, &ev);
        let ev2 = tauri::WindowEvent::Moved(tauri::PhysicalPosition::new(pos.x, pos.y));
        alan_core::handle_main_window_event(&app, &ev2);
      }
    }
  });

  // 16) 显示主窗并进入 Slint 事件循环
  ui.show()?;
  ui.run()?;

  // 事件循环退出后的收尾（通常 quit_app_ui_thread 已执行过；这里兜底）
  if !SHUTDOWN_DONE.swap(true, Ordering::SeqCst) {
    let app = tauri::AppHandle::<tauri::Wry>::new();
    alan_core::save_window_state_on_exit(&app);
    alan_core::shutdown(&app);
  }
  drop(rt);
  Ok(())
}

// 占位：避免未使用导入告警（ModelRc/VecModel 供以后 P2 的模型局部更新使用）
#[allow(dead_code)]
fn _model_types() {
  let _: Option<ModelRc<crate::RowItem>> = None;
  let _ = VecModel::<crate::RowItem>::default();
}
