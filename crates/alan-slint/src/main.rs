// Alan Slint V1 · 原生桌面版（Slint 1.19，无 WebView2 / 无 Tauri 运行时）
// 第 2 回合（P2+P3 主力）：消息视图 / 通讯录视图 / 舞台单屏·2分屏·4分屏 / 协议直聊与群聊（R1–R11 红线）/
// 路线 B 独立 Moltskin 159 大窗状态卡 / Cue 头像点击换头像 / 同步·设置占位页。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

slint::include_modules!();

mod app;
#[cfg(windows)]
mod win32_frame;

use slint::{ComponentHandle, SharedString, Timer, TimerMode};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::host::{self, HostEvent, TrayOps};

static SHUTDOWN_DONE: AtomicBool = AtomicBool::new(false);
/// 退出时后台收尾（存窗口状态 / core shutdown）完成通知：主线程最多等 1.5s 即强制结束进程
static SHUTDOWN_WAIT: Mutex<Option<std::sync::mpsc::Receiver<()>>> = Mutex::new(None);

/// V1.1.13：轻量分段启动耗时日志（写入数据目录 startup_perf.log + stderr），方便真机定位启动瓶颈。
/// 只在每次进程启动首次调用时截断重建日志文件，之后逐行追加；任何 IO 失败都不影响启动。
pub(crate) fn startup_mark(stage: &str) {
  use std::io::Write as _;
  use std::sync::atomic::AtomicBool as PerfAtomicBool;
  static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
  static FIRST_WRITE: PerfAtomicBool = PerfAtomicBool::new(true);
  let ms = START.get_or_init(std::time::Instant::now).elapsed().as_millis();
  let line = format!("[{ms:>6} ms] {stage}\n");
  eprint!("[startup] {line}");
  let mut candidates: Vec<std::path::PathBuf> = Vec::new();
  if let Some(appdata) = std::env::var_os("APPDATA") {
    candidates.push(
      std::path::PathBuf::from(appdata)
        .join("com.commandroom.app")
        .join("startup_perf.log"),
    );
  }
  if let Some(local) = std::env::var_os("LOCALAPPDATA") {
    candidates.push(
      std::path::PathBuf::from(local)
        .join("AlanNative")
        .join("startup_perf.log"),
    );
  }
  candidates.push(std::env::temp_dir().join("alan-slint-startup.log"));
  let first = FIRST_WRITE.swap(false, Ordering::SeqCst);
  for path in candidates {
    if let Some(parent) = path.parent() {
      let _ = std::fs::create_dir_all(parent);
    }
    let file = if first {
      std::fs::File::create(&path)
    } else {
      std::fs::OpenOptions::new().create(true).append(true).open(&path)
    };
    if let Ok(mut f) = file {
      if f.write_all(line.as_bytes()).is_ok() {
        break;
      }
    }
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

/// 真正退出（UI 线程）：先关事件循环（托盘图标随 tray 释放而移除），再在后台线程收尾并兜底强制结束进程，
/// 绝不让 core shutdown 卡住事件循环退出、残留幽灵托盘图标或进程。
pub fn quit_app_ui_thread() {
  if SHUTDOWN_DONE.swap(true, Ordering::SeqCst) {
    return;
  }
  let _ = slint::quit_event_loop();
  let (tx, rx) = std::sync::mpsc::channel::<()>();
  if let Ok(mut g) = SHUTDOWN_WAIT.lock() {
    *g = Some(rx);
  }
  std::thread::spawn(move || {
    let app = tauri::AppHandle::<tauri::Wry>::new();
    alan_core::mark_quit_requested();
    let app2 = tauri::AppHandle::<tauri::Wry>::new();
    std::thread::spawn(move || {
      let _ = alan_core::save_window_state_on_exit(&app2);
      alan_core::shutdown(&app2);
      let _ = tx.send(());
    });
    let _ = app;
  });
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

/// V1.1.4（P0 闪退定位）：启动最前面装 panic 钩子 —— 把 panic 信息 + 位置 + backtrace 追加写入
/// %LOCALAPPDATA%\AlanNative\crash.log（不可写时退回 %TEMP%\alan-slint-crash.log），无任何副作用。
fn install_panic_log_hook() {
  use std::io::Write as _;
  let default_hook = std::panic::take_hook();
  std::panic::set_hook(Box::new(move |info| {
    let ts = chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f").to_string();
    let mut msg = String::new();
    msg.push_str(&format!("\n===== [{ts}] panic =====\n"));
    if let Some(loc) = info.location() {
      msg.push_str(&format!("location: {}:{}:{}\n", loc.file(), loc.line(), loc.column()));
    }
    let payload = info.payload();
    let text = if let Some(s) = payload.downcast_ref::<&str>() {
      (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
      s.clone()
    } else {
      "(non-string panic payload)".to_string()
    };
    msg.push_str(&format!("message: {text}\n"));
    let thread = std::thread::current();
    msg.push_str(&format!("thread: {}\n", thread.name().unwrap_or("unnamed")));
    let bt = std::backtrace::Backtrace::force_capture().to_string();
    msg.push_str(&bt);
    msg.push('\n');
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
      candidates.push(std::path::PathBuf::from(local).join("AlanNative").join("crash.log"));
    }
    candidates.push(std::env::temp_dir().join("alan-slint-crash.log"));
    let mut wrote = false;
    for path in candidates {
      if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
      }
      if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        if f.write_all(msg.as_bytes()).is_ok() {
          wrote = true;
          break;
        }
      }
    }
    if !wrote {
      eprintln!("{msg}");
    }
    default_hook(info);
  }));
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
  startup_mark("main_enter");
  // V1.1.4（P0）：最先安装 panic 日志钩子，万一再遇闪退能 1 秒锁定行号（不影响正常流程）
  install_panic_log_hook();
  // 0) 渲染后端：默认软件渲染（winit-software）——远程桌面 / 核显 / 高缩放下不做 OpenGL 上下文与着色器编译，
  //    避免 femtovg 卡死或无限期建不出首帧；可用环境变量 SLINT_BACKEND 覆盖（如 winit-femtovg）。
  if std::env::var_os("SLINT_BACKEND").is_none() {
    std::env::set_var("SLINT_BACKEND", "winit-software");
  }

  // 1) 第二实例带 cue:// 回调参数：转给已运行实例
  if alan_core::try_forward_cue_callback_from_cli() {
    return Ok(());
  }

  // 2) 单实例：
  //    - 已是第二个 Alan Slint 实例 → 通过 Win32 找到已有窗口，恢复显示并带到前台（绝不静默退出）
  //    - 旧版 Alan（v39.7.x）正在运行 → 原生提示先退出旧版，避免两边同时写同一份 %APPDATA% 数据
  #[cfg(windows)]
  let _single_instance = match win32_frame::acquire_single_instance() {
    win32_frame::SingleInstanceState::Owned(guard) => guard,
    win32_frame::SingleInstanceState::AlreadyRunning => {
      win32_frame::activate_existing_window();
      return Ok(());
    }
    win32_frame::SingleInstanceState::LegacyRunning => {
      win32_frame::show_legacy_running_warning();
      return Ok(());
    }
  };

  // 3) 加密提供方 + 宿主初始化（数据目录 = %APPDATA%\com.commandroom.app，与旧版完全共用）
  alan_core::install_crypto_provider();
  host::init_host(host::default_host_config());
  host::mark_ui_thread();

  // 4) tokio 运行时
  let rt = tokio::runtime::Builder::new_multi_thread()
    .enable_all()
    .thread_name("alan-core-rt")
    .build()?;
  tauri::async_runtime::set(rt.handle().clone());
  app::set_runtime(rt.handle().clone());

  let app_data_dir = host::host().app_data_dir.clone();
  startup_mark("host_and_runtime_ready");

  // 5) Slint 主窗
  let ui = MainWindow::new()?;
  startup_mark("main_window_created");
  ui.set_process_name(SharedString::from(process_name()));
  ui.set_version_label(SharedString::from("Alan Slint V1.1.20"));

  // 6) 宿主回调：WindowOps / 主线程派发器
  #[cfg(windows)]
  host::set_window_ops(Arc::new(win32_frame::MainWindowOps { ui: ui.as_weak() }));
  #[cfg(windows)]
  win32_frame::set_ui_weak(ui.as_weak());
  host::set_main_thread_dispatcher(Arc::new(|f| {
    let _ = slint::invoke_from_event_loop(move || f());
  }));

  // 7) 应用状态（偏好 native-ui-prefs.json）—— 先建状态、先亮窗口；托盘 / 回调注册 / core 重初始化全部推迟到 ui.show() 之后

  // 8) 应用状态（偏好 native-ui-prefs.json）—— 先建状态、先亮窗口，core 重初始化放到后台线程（启动秒开）
  let prefs = app::load_prefs(&app_data_dir);
  let ctx = Arc::new(app::AppCtx {
    state: Mutex::new(app::AppState::new(prefs)),
    rt: rt.handle().clone(),
    app_data_dir: app_data_dir.clone(),
  });
  app::boot(&ui, &ctx);
  startup_mark("ui_boot_models_done");

  // App 全局 data-transfer 回调（侧栏拖拽排序 / 拖入分屏格）
  {
    let app_global = ui.global::<App>();
    app_global.on_to_transfer(|key| {
      let mut dt = slint::DataTransfer::default();
      dt.set_plain_text(key);
      dt
    });
    app_global.on_transfer_key(|data| data.plain_text().unwrap_or_default());
    // V1.1.3：Slint 指针拖拽落点（左侧账号/群聊/会话 → 分屏格 / 分屏格互换）
    let ctx_drag = Arc::clone(&ctx);
    let ui_drag = ui.as_weak();
    app_global.on_drag_drop(move |slot, key| {
      // V1.1.8：松手时若 Slint 侧 slot 仍为 -1（极快拖放来不及更新 drag-slot），按松手坐标兜底命中槽位
      let mut s = slot;
      if s < 0 {
        if let Some(u) = ui_drag.upgrade() {
          let g = u.global::<crate::App>();
          s = app::hit_slot_at(g.get_drag_x(), g.get_drag_y());
          if s >= 0 {
            app::click_log("drag-drop", &format!("fallback slot={s} at ({:.0},{:.0})", g.get_drag_x(), g.get_drag_y()));
          }
        }
      }
      app::drag_drop(&ctx_drag, s, &key.to_string());
    });
    // V1.1.4：分屏格几何回报（外部文件拖拽落点命中槽位用）
    app_global.on_slot_geom(move |slot, x, y, w, h| {
      app::set_slot_geom(slot, x as f32, y as f32, w as f32, h as f32);
    });
    // V1.1.8：左侧 → 舞台拖拽链路埋点（click.log 的 [drag] 行：起点 / 命中槽位 / 松手坐标结果）
    app_global.on_drag_log(move |msg| {
      app::click_log("drag", &msg.to_string());
    });
  }

  // 9) 事件订阅（在 bootstrap 之前注册，避免漏掉启动期事件）
  let event_rx = {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel::<HostEvent>();
    host::subscribe_events(tx);
    rx
  };
  {
    let ctx = Arc::clone(&ctx);
    rt.spawn(async move {
      let mut rx = event_rx;
      while let Some(ev) = rx.recv().await {
        let name = ev.name.clone();
        let payload = ev.payload.clone();
        let ctx2 = Arc::clone(&ctx);
        match name.as_str() {
          "manager-state-changed" | "manager" => {
            let _ = slint::invoke_from_event_loop(move || {
              app::on_snapshot_event(&ctx2, payload);
            });
          }
          "manager-stream-text" => {
            let _ = slint::invoke_from_event_loop(move || {
              app::on_stream_text(&ctx2, &payload);
            });
          }
          "fp-running-changed" => {
            let _ = slint::invoke_from_event_loop(move || {
              app::on_fp_running(&ctx2, &payload);
            });
          }
          "fp-layout-resync" | "fp-auth-redocked" | "fp-detached-reset" => {
            let uuid = payload.get("uuid").and_then(|v| v.as_str()).unwrap_or("").to_string();
            if !uuid.is_empty() {
              let _ = slint::invoke_from_event_loop(move || {
                app::refresh_fp_state_for(&ctx2, &uuid);
              });
            }
          }
          "fp-proxy-latency" => {
            let _ = slint::invoke_from_event_loop(move || {
              app::refresh_latencies(&ctx2);
            });
          }
          "notification-open-target" => {
            let _ = slint::invoke_from_event_loop(move || {
              app::handle_notification_open(&ctx2, &payload);
            });
          }
          "download-event" => {
            let _ = slint::invoke_from_event_loop(move || {
              app::handle_download_event(&ctx2, &payload);
            });
          }
          "ai-reply-notify" => {
            let _ = slint::invoke_from_event_loop(move || {
              app::handle_ai_reply_notify(&ctx2, &payload);
            });
          }
          _ => {}
        }
      }
    });
  }

  // 10) 关闭请求
  {
    let ui_weak = ui.as_weak();
    ui.window().on_close_requested(move || {
      if let Some(ui) = ui_weak.upgrade() {
        handle_close_request(&ui);
      }
      slint::CloseRequestResponse::KeepWindowShown
    });
  }

  // 11) 先显示窗口（骨架秒弹），紧接着第一时间安装无边框框架 + 初始几何（不再等 250ms 二次重绘）
  apply_initial_geometry(&ui, &app_data_dir);
  ui.show()?;
  startup_mark("ui_shown");
  let frame_installed = Arc::new(AtomicBool::new(false));
  #[cfg(windows)]
  {
    let hwnd = current_hwnd(&ui);
    if hwnd != 0 && win32_frame::install_frame(hwnd) {
      frame_installed.store(true, Ordering::SeqCst);
    }
  }
  startup_mark("frame_installed");

  // 11.1) V1.1.13：托盘 + 全部交互回调（app::wire）全部推迟到窗口先亮出之后再创建/注册，不阻塞首屏；
  //       首屏骨架在 ui.show() 前已由 app::boot 建好，这里只挂事件回调，不改变任何首屏状态。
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
  startup_mark("tray_ready");
  app::wire(&ui, &ctx);
  startup_mark("wire_registered");

  // 12) 250ms 节拍：框架兜底安装 / DPI / 最大化 / 焦点 / 几何上报 + toast 过期 + 偏好落盘
  let timer = Timer::default();
  let ui_timer = ui.as_weak();
  let last_focus = Arc::new(AtomicBool::new(false));
  let last_geom: Arc<Mutex<Option<(i32, i32, u32, u32)>>> = Arc::new(Mutex::new(None));
  let ctx_timer = Arc::clone(&ctx);
  let frame_installed_timer = Arc::clone(&frame_installed);
  let timer_started_at = std::time::Instant::now();
  let first_tick_marked = Arc::new(AtomicBool::new(false));
  let boot_fallback_done = Arc::new(AtomicBool::new(false));
  let first_tick_marked_t = Arc::clone(&first_tick_marked);
  let boot_fallback_done_t = Arc::clone(&boot_fallback_done);
  timer.start(TimerMode::Repeated, Duration::from_millis(250), move || {
    let Some(ui) = ui_timer.upgrade() else { return };
    // V1.1.20（内存/空转清理）：窗口最小化且无 toast / 无弹窗 / 无待落盘偏好 / 无流式刷新时，
    // 不跑几何上报、焦点轮询、tick_ui 遍历，只保留轻量邮件轮询节拍。
    #[cfg(windows)]
    {
      if win32_frame::is_minimized_now() && timer_started_at.elapsed() >= Duration::from_secs(20) {
        let busy = {
          let st = ctx_timer.state.lock().unwrap_or_else(|e| e.into_inner());
          st.toast.is_some()
            || st.app_toast.is_some()
            || st.switching.is_some()
            || st.stream_dirty
            || st.prefs_dirty
            || st.dlg.kind != 0
            || st.boot_loading
            || st.setup_status_at.map(|t| t.elapsed() < Duration::from_millis(2500)).unwrap_or(false)
        };
        if !busy {
          app::minimized_idle_tick(&ctx_timer);
          return;
        }
      }
    }
    if !first_tick_marked_t.swap(true, Ordering::SeqCst) {
      startup_mark("first_ui_tick");
    }
    // V1.1.13：启动加载屏兜底超时——20 秒后若仍在 booting（且非显式启动错误）强制淡出主界面，绝不卡住不消失
    if timer_started_at.elapsed() >= Duration::from_secs(20) && !boot_fallback_done_t.swap(true, Ordering::SeqCst) {
      let forced = {
        let mut st = ctx_timer.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.boot_loading && st.boot_error.is_empty() {
          st.boot_loading = false;
          true
        } else {
          false
        }
      };
      if forced {
        startup_mark("boot_loading_fallback_timeout");
        app::refresh_now(&ctx_timer);
      }
    }
    #[cfg(windows)]
    {
      win32_frame::update_geometry_from_ui(&ui);
      if !frame_installed_timer.load(Ordering::SeqCst) {
        let hwnd = current_hwnd(&ui);
        if hwnd != 0 && win32_frame::install_frame(hwnd) {
          frame_installed_timer.store(true, Ordering::SeqCst);
        }
      }
      let maximized = win32_frame::MAXIMIZED.load(Ordering::SeqCst);
      if ui.get_is_maximized() != maximized {
        ui.set_is_maximized(maximized);
      }
      let focused = win32_frame::FOCUSED.load(Ordering::SeqCst);
      if focused != last_focus.swap(focused, Ordering::SeqCst) {
        let app = tauri::AppHandle::<tauri::Wry>::new();
        let ev = tauri::WindowEvent::Focused(focused);
        alan_core::handle_main_window_event(&app, &ev);
      }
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
      if changed && frame_installed_timer.load(Ordering::SeqCst) {
        // Slint 1.19 的 Window::size()/position() 已是物理像素（winit PhysicalSize<u32> / PhysicalPosition<i32>），
        // 直接上报 core（与旧版 Tauri 的 PhysicalSize/Position 一致）；win32_frame 里存逻辑几何时会除以 scale。
        let phys_w = size.width.max(1);
        let phys_h = size.height.max(1);
        let phys_x = pos.x;
        let phys_y = pos.y;
        let app = tauri::AppHandle::<tauri::Wry>::new();
        let ev = tauri::WindowEvent::Resized(tauri::PhysicalSize::new(phys_w, phys_h));
        alan_core::handle_main_window_event(&app, &ev);
        let ev2 = tauri::WindowEvent::Moved(tauri::PhysicalPosition::new(phys_x, phys_y));
        alan_core::handle_main_window_event(&app, &ev2);
      }
    }
    app::tick_ui(&ctx_timer);
  });

  // 13) 后台线程：core bootstrap（读账号库 / 日志 / 快捷键 / 桥接）+ 首帧数据拉取
  {
    let ctx_boot = Arc::clone(&ctx);
    let rt_boot = rt.handle().clone();
    std::thread::Builder::new()
      .name("alan-bootstrap".into())
      .spawn(move || {
        startup_mark("bootstrap_thread_start");
        let app_handle = tauri::AppHandle::<tauri::Wry>::new();
        match alan_core::bootstrap(&app_handle) {
          Ok(mgr) => {
            startup_mark("bootstrap_core_done");
            // 让 SessionManager 存活到进程结束（进程退出由操作系统回收）
            Box::leak(Box::new(mgr));
            let ctx_mail = Arc::clone(&ctx_boot);
            let _ = slint::invoke_from_event_loop(move || {
              app::boot_mail_refresh(&ctx_mail);
            });
            let ctx2 = Arc::clone(&ctx_boot);
            rt_boot.spawn(async move {
              match alan_core::dispatch("get_manager_state", serde_json::json!({})).await {
                Ok(value) => {
                  startup_mark("first_snapshot_fetched");
                  let _ = slint::invoke_from_event_loop(move || {
                    app::on_snapshot_event(&ctx2, value);
                  });
                }
                Err(err) => {
                  eprintln!("get_manager_state failed: {err}");
                  let ctx_err = Arc::clone(&ctx2);
                  let _ = slint::invoke_from_event_loop(move || {
                    app::push_app_toast(&ctx_err, &format!("读取账号状态失败：{err}"));
                  });
                }
              }
            });
            let ctx3 = Arc::clone(&ctx_boot);
            rt_boot.spawn(async move {
              if let Ok(v) = alan_core::dispatch("list_fp_running_uuids", serde_json::json!({})).await {
                let ctx_ev = Arc::clone(&ctx3);
                let _ = slint::invoke_from_event_loop(move || {
                  app::on_fp_running(&ctx_ev, &serde_json::json!({ "uuids": v }));
                });
              }
              if let Ok(v) = alan_core::dispatch("get_account_proxy_latencies", serde_json::json!({ "force": false })).await {
                let ctx4 = Arc::clone(&ctx3);
                let _ = slint::invoke_from_event_loop(move || {
                  if let Some(arr) = v.as_array() {
                    let mut st = ctx4.state.lock().unwrap_or_else(|e| e.into_inner());
                    for it in arr {
                      let pid = it.get("providerId").and_then(|x| x.as_str()).unwrap_or("");
                      let uuid = it.get("uuid").and_then(|x| x.as_str()).unwrap_or("");
                      st.latencies.insert(format!("{pid}:{uuid}"), it.clone());
                    }
                    drop(st);
                  }
                  app::refresh_now(&ctx4);
                });
              }
            });
          }
          Err(err) => {
            eprintln!("alan_core::bootstrap failed: {err}");
            let ctx_err = Arc::clone(&ctx_boot);
            let msg = format!("启动核心失败：{err}");
            let _ = slint::invoke_from_event_loop(move || {
              app::push_app_toast(&ctx_err, &msg);
            });
          }
        }
      })
      .ok();
  }

  // 14) 进入 Slint 事件循环（V1.1.1 修复：此前漏掉这一行，程序会直接落到下面的退出清理并秒退）
  //     run_event_loop_until_quit 在 quit_event_loop() 被调用（quit_app_ui_thread / 托盘退出 / 关闭请求）时返回，
  //     随后正常执行下面的 drop(tray) 与后台收尾清理。
  startup_mark("event_loop_enter");
  let _ = slint::run_event_loop_until_quit();

  // 退出：托盘图标随 tray 释放移除；等待后台收尾（最多 1.5s）后强制结束进程，绝不残留幽灵托盘/进程
  drop(tray);
  let rx = SHUTDOWN_WAIT.lock().ok().and_then(|mut g| g.take());
  if let Some(rx) = rx {
    let _ = rx.recv_timeout(Duration::from_millis(1500));
  } else if !SHUTDOWN_DONE.swap(true, Ordering::SeqCst) {
    let app = tauri::AppHandle::<tauri::Wry>::new();
    alan_core::save_window_state_on_exit(&app);
    alan_core::shutdown(&app);
  }
  drop(rt);
  std::process::exit(0);
}
