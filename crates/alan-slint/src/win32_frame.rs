//! Windows 原生窗口框架：无边框窗口的命中测试（拖动 / 八向缩放 / Win11 Snap Layouts 悬停）、
//! 最小化到托盘、DWM 圆角、单实例互斥体，以及 `tauri::WindowOps` 的 Slint 实现。

#![cfg(windows)]

use slint::ComponentHandle;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
use std::sync::Mutex;

use tauri::host::WindowOps;
use windows::Win32::Foundation::{CloseHandle, GetLastError, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM, ERROR_ALREADY_EXISTS};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE};
use windows::Win32::Graphics::Gdi::{
  GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, ScreenToClient, MONITORINFOEXW,
  MONITOR_DEFAULTTOPRIMARY, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use slint::winit_030::WinitWindowAccessor;
use windows::Win32::UI::WindowsAndMessaging::{
  GetClientRect, GetWindowLongPtrW, IsIconic, IsWindowVisible, IsZoomed, SetForegroundWindow,
  SetWindowLongPtrW, SetWindowPos, ShowWindow, GWL_STYLE, HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT,
  HTCAPTION, HTCLIENT, HTLEFT, HTMAXBUTTON, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, SC_MAXIMIZE,
  SC_RESTORE, SIZE_MAXIMIZED, SIZE_MINIMIZED, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE,
  SWP_NOSIZE, SWP_NOZORDER, SW_MAXIMIZE, SW_RESTORE, WA_INACTIVE, WM_ACTIVATE, WM_GETMINMAXINFO,
  WM_NCHITTEST, WM_NCLBUTTONDOWN, WM_SIZE, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_THICKFRAME,
  MINMAXINFO, WM_SYSCOMMAND,
};
use windows::Win32::System::Threading::CreateMutexW;

use crate::MainWindow;

#[inline]
fn hwnd_from(v: isize) -> HWND {
  HWND(v as *mut core::ffi::c_void)
}

pub static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);
pub static FOCUSED: AtomicBool = AtomicBool::new(false);
pub static MAXIMIZED: AtomicBool = AtomicBool::new(false);
pub static MINIMIZED: AtomicBool = AtomicBool::new(false);
pub static VISIBLE: AtomicBool = AtomicBool::new(false);
static SCALE_BITS: AtomicU32 = AtomicU32::new(0x3f800000); // 1.0f32
static SIZE_LOGICAL: Mutex<(f64, f64)> = Mutex::new((1240.0, 800.0));
static POS_LOGICAL: Mutex<(f64, f64)> = Mutex::new((0.0, 0.0));
static WORK_AREA: Mutex<Option<(f64, f64, f64, f64)>> = Mutex::new(None);
static SUBCLASS_INSTALLED: AtomicBool = AtomicBool::new(false);

// 标题栏按钮布局常量（必须与 ui/main.slint 的 TitleBar 保持一致）
const TITLEBAR_H: f32 = 38.0;
const BTN_W: f32 = 28.0;
const BTN_H: f32 = 26.0;
const BTN_Y: f32 = 6.0;
const RIGHT_PAD: f32 = 8.0;
const BTN_GAP: f32 = 2.0;
const THEME_GAP: f32 = 8.0;
const RESIZE_BORDER: f32 = 6.0;

pub fn scale_factor() -> f32 {
  f32::from_bits(SCALE_BITS.load(Ordering::SeqCst))
}

fn set_scale(scale: f32) {
  if scale > 0.1 {
    SCALE_BITS.store(scale.to_bits(), Ordering::SeqCst);
  }
}

pub fn update_geometry_from_ui(ui: &MainWindow) {
  let win = ui.window();
  let scale = win.scale_factor().max(0.1);
  set_scale(scale);
  let size = win.size();
  let pos = win.position();
  if let Ok(mut s) = SIZE_LOGICAL.lock() {
    *s = (size.width as f64 / scale as f64, size.height as f64 / scale as f64);
  }
  if let Ok(mut p) = POS_LOGICAL.lock() {
    *p = (pos.x as f64 / scale as f64, pos.y as f64 / scale as f64);
  }
  MAXIMIZED.store(win.is_maximized(), Ordering::SeqCst);
  MINIMIZED.store(win.is_minimized(), Ordering::SeqCst);
  VISIBLE.store(win.is_visible(), Ordering::SeqCst);
}

/// 主显示器工作区（逻辑像素）：(x, y, w, h)。
fn refresh_work_area(hwnd: isize) {
  unsafe {
    let h = hwnd_from(hwnd);
    let monitor = if hwnd != 0 {
      MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST)
    } else {
      MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY)
    };
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if GetMonitorInfoW(monitor, &mut info.monitorInfo).as_bool() {
      let r = info.monitorInfo.rcWork;
      let scale = scale_factor();
      if let Ok(mut wa) = WORK_AREA.lock() {
        *wa = Some((
          r.left as f64 / scale as f64,
          r.top as f64 / scale as f64,
          (r.right - r.left) as f64 / scale as f64,
          (r.bottom - r.top) as f64 / scale as f64,
        ));
      }
    }
  }
}

pub fn primary_work_area_logical() -> Option<(f64, f64, f64, f64)> {
  refresh_work_area(MAIN_HWND.load(Ordering::SeqCst));
  WORK_AREA.lock().ok().and_then(|w| *w)
}

unsafe extern "system" fn subclass_proc(
  hwnd: HWND,
  msg: u32,
  wparam: WPARAM,
  lparam: LPARAM,
  _uid: usize,
  _data: usize,
) -> LRESULT {
  match msg {
    WM_NCHITTEST => {
      let dpi = GetDpiForWindow(hwnd);
      let scale = if dpi == 0 { 1.0f32 } else { dpi as f32 / 96.0 };
      let mut pt = POINT {
        x: (lparam.0 & 0xffff) as i16 as i32,
        y: ((lparam.0 >> 16) & 0xffff) as i16 as i32,
      };
      let _ = ScreenToClient(hwnd, &mut pt);
      let mut rc = RECT::default();
      let _ = GetClientRect(hwnd, &mut rc);
      let w = rc.right as f32;
      let h = rc.bottom as f32;
      let x = pt.x as f32;
      let y = pt.y as f32;
      let zoomed = IsZoomed(hwnd).as_bool();

      // 顶栏按钮：关闭 / 最大化(HTMAXBUTTON → Win11 Snap Layouts) / 最小化 / 主题
      let bw = BTN_W * scale;
      let bh = BTN_H * scale;
      let by0 = BTN_Y * scale;
      let by1 = by0 + bh;
      let rpad = RIGHT_PAD * scale;
      let gap = BTN_GAP * scale;
      let close_x0 = w - rpad - bw;
      let max_x0 = close_x0 - gap - bw;
      let min_x0 = max_x0 - gap - bw;
      let theme_x0 = min_x0 - THEME_GAP * scale - bw;
      if y >= by0 && y < by1 {
        if x >= close_x0 && x < close_x0 + bw {
          return LRESULT(HTCLIENT as isize);
        }
        if x >= max_x0 && x < max_x0 + bw {
          return LRESULT(HTMAXBUTTON as isize);
        }
        if x >= min_x0 && x < min_x0 + bw {
          return LRESULT(HTCLIENT as isize);
        }
        if x >= theme_x0 && x < theme_x0 + bw {
          return LRESULT(HTCLIENT as isize);
        }
      }

      // 八向边缘缩放（最大化时不缩放）
      if !zoomed {
        let b = RESIZE_BORDER * scale;
        let left = x < b;
        let right = x >= w - b;
        let top = y < b;
        let bottom = y >= h - b;
        if left && top {
          return LRESULT(HTTOPLEFT as isize);
        }
        if right && top {
          return LRESULT(HTTOPRIGHT as isize);
        }
        if left && bottom {
          return LRESULT(HTBOTTOMLEFT as isize);
        }
        if right && bottom {
          return LRESULT(HTBOTTOMRIGHT as isize);
        }
        if left {
          return LRESULT(HTLEFT as isize);
        }
        if right {
          return LRESULT(HTRIGHT as isize);
        }
        if top {
          return LRESULT(HTTOP as isize);
        }
        if bottom {
          return LRESULT(HTBOTTOM as isize);
        }
      }

      // 顶栏其余部分：原生拖动 + 双击最大化 + Win+←/→ 贴靠
      if y < TITLEBAR_H * scale {
        return LRESULT(HTCAPTION as isize);
      }
      DefSubclassProc(hwnd, msg, wparam, lparam)
    }
    WM_NCLBUTTONDOWN => {
      if wparam.0 as u32 == HTMAXBUTTON as u32 {
        if IsZoomed(hwnd).as_bool() {
          let _ = ShowWindow(hwnd, SW_RESTORE);
        } else {
          let _ = ShowWindow(hwnd, SW_MAXIMIZE);
        }
        return LRESULT(0);
      }
      DefSubclassProc(hwnd, msg, wparam, lparam)
    }
    WM_GETMINMAXINFO => {
      let dpi = GetDpiForWindow(hwnd);
      let scale = if dpi == 0 { 1.0f32 } else { dpi as f32 / 96.0 };
      let mmi = &mut *(lparam.0 as *mut MINMAXINFO);
      // 最小 480x400（逻辑像素，见蓝图附录 C MAIN_WINDOW_MIN_W/H）
      mmi.ptMinTrackSize.x = (480.0 * scale).round() as i32;
      mmi.ptMinTrackSize.y = (400.0 * scale).round() as i32;
      // 最大化时贴合工作区（不盖任务栏）
      let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
      let mut info = MONITORINFOEXW::default();
      info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
      if GetMonitorInfoW(monitor, &mut info.monitorInfo).as_bool() {
        let rc_mon = info.monitorInfo.rcMonitor;
        let rc_work = info.monitorInfo.rcWork;
        mmi.ptMaxPosition.x = rc_work.left - rc_mon.left;
        mmi.ptMaxPosition.y = rc_work.top - rc_mon.top;
        mmi.ptMaxSize.x = rc_work.right - rc_work.left;
        mmi.ptMaxSize.y = rc_work.bottom - rc_work.top;
      }
      LRESULT(0)
    }
    WM_ACTIVATE => {
      let active = (wparam.0 & 0xffff) as u32 != WA_INACTIVE;
      FOCUSED.store(active, Ordering::SeqCst);
      DefSubclassProc(hwnd, msg, wparam, lparam)
    }
    WM_SIZE => {
      let kind = wparam.0 as u32;
      MINIMIZED.store(kind == SIZE_MINIMIZED, Ordering::SeqCst);
      MAXIMIZED.store(kind == SIZE_MAXIMIZED, Ordering::SeqCst);
      DefSubclassProc(hwnd, msg, wparam, lparam)
    }
    _ => DefSubclassProc(hwnd, msg, wparam, lparam),
  }
}

/// 拿到 Slint 窗口 HWND 后调用：加 WS_THICKFRAME（让系统原生八向缩放/贴靠生效）、DWM 圆角、子类化。
pub fn install_frame(hwnd: isize) -> bool {
  if hwnd == 0 {
    return false;
  }
  if SUBCLASS_INSTALLED.swap(true, Ordering::SeqCst) {
    return true;
  }
  MAIN_HWND.store(hwnd, Ordering::SeqCst);
  unsafe {
    let h = hwnd_from(hwnd);
    let style = GetWindowLongPtrW(h, GWL_STYLE);
    let add = (WS_THICKFRAME.0 | WS_MAXIMIZEBOX.0 | WS_MINIMIZEBOX.0) as isize;
    SetWindowLongPtrW(h, GWL_STYLE, style | add);
    let _ = SetWindowPos(
      h,
      None,
      0,
      0,
      0,
      0,
      SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
    );
    // Win11 圆角（DWMWA_WINDOW_CORNER_PREFERENCE = 33, DWMWCP_ROUND = 2）
    let pref: i32 = 2;
    let _ = DwmSetWindowAttribute(
      h,
      DWMWA_WINDOW_CORNER_PREFERENCE,
      &pref as *const i32 as *const core::ffi::c_void,
      std::mem::size_of::<i32>() as u32,
    );
    let _ = SetWindowSubclass(h, Some(subclass_proc), 1, 0);
    let dpi = GetDpiForWindow(h);
    if dpi != 0 {
      set_scale(dpi as f32 / 96.0);
    }
    refresh_work_area(hwnd);
  }
  true
}

pub fn hwnd_ready(hwnd: isize) -> bool {
  hwnd != 0 && unsafe { GetWindowLongPtrW(hwnd_from(hwnd), GWL_STYLE) != 0 }
}

pub fn is_minimized_now() -> bool {
  let h = MAIN_HWND.load(Ordering::SeqCst);
  if h != 0 && unsafe { IsIconic(hwnd_from(h)).as_bool() } {
    true
  } else {
    MINIMIZED.load(Ordering::SeqCst)
  }
}

// ---------------------------------------------------------------------------
// 单实例互斥体：com.commandroom.app.native-slint（与旧版 Tauri 单实例键区分开）
// ---------------------------------------------------------------------------
pub struct SingleInstanceGuard(windows::Win32::Foundation::HANDLE);

impl Drop for SingleInstanceGuard {
  fn drop(&mut self) {
    unsafe {
      let _ = CloseHandle(self.0);
    }
  }
}

pub fn acquire_single_instance() -> Option<SingleInstanceGuard> {
  let name = windows::core::HSTRING::from("Local\\com.commandroom.app.native-slint");
  unsafe {
    let handle = CreateMutexW(None, false, windows::core::PCWSTR(name.as_ptr())).ok()?;
    if GetLastError() == ERROR_ALREADY_EXISTS {
      let _ = CloseHandle(handle);
      None
    } else {
      Some(SingleInstanceGuard(handle))
    }
  }
}

// ---------------------------------------------------------------------------
// WindowOps 实现（core 里的 tauri::Window 调用全部落到 Slint 窗口）
// ---------------------------------------------------------------------------
pub struct MainWindowOps {
  pub ui: slint::Weak<MainWindow>,
}

fn with_ui<F: FnOnce(&MainWindow) + Send + 'static>(weak: &slint::Weak<MainWindow>, f: F) {
  let weak = weak.clone();
  let _ = slint::invoke_from_event_loop(move || {
    if let Some(ui) = weak.upgrade() {
      f(&ui);
    }
  });
}

fn focus_window(ui: &MainWindow) {
  let _ = ui.window().show();
  let _ = ui.window().set_minimized(false);
  ui.window().with_winit_window(|w| {
    w.focus_window();
  });
  let h = MAIN_HWND.load(Ordering::SeqCst);
  if h != 0 {
    unsafe {
      let _ = SetForegroundWindow(hwnd_from(h));
    }
  }
}

impl WindowOps for MainWindowOps {
  fn show(&self) {
    with_ui(&self.ui, |ui| {
      let _ = ui.window().show();
      VISIBLE.store(true, Ordering::SeqCst);
    });
  }

  fn hide(&self) {
    with_ui(&self.ui, |ui| {
      let _ = ui.window().hide();
      VISIBLE.store(false, Ordering::SeqCst);
      FOCUSED.store(false, Ordering::SeqCst);
    });
  }

  fn set_focus(&self) {
    with_ui(&self.ui, |ui| focus_window(ui));
  }

  fn unminimize(&self) {
    with_ui(&self.ui, |ui| {
      let _ = ui.window().set_minimized(false);
    });
  }

  fn minimize(&self) {
    with_ui(&self.ui, |ui| {
      ui.window().set_minimized(true);
    });
    MINIMIZED.store(true, Ordering::SeqCst);
  }

  fn maximize(&self) {
    with_ui(&self.ui, |ui| {
      ui.window().set_maximized(true);
    });
    MAXIMIZED.store(true, Ordering::SeqCst);
  }

  fn unmaximize(&self) {
    with_ui(&self.ui, |ui| {
      ui.window().set_maximized(false);
    });
    MAXIMIZED.store(false, Ordering::SeqCst);
  }

  fn is_maximized(&self) -> bool {
    MAXIMIZED.load(Ordering::SeqCst)
  }

  fn is_minimized(&self) -> bool {
    is_minimized_now()
  }

  fn is_visible(&self) -> bool {
    VISIBLE.load(Ordering::SeqCst)
  }

  fn is_focused(&self) -> bool {
    FOCUSED.load(Ordering::SeqCst)
  }

  fn request_close(&self) {
    with_ui(&self.ui, |ui| crate::handle_close_request(ui));
  }

  fn set_title(&self, _title: &str) {}

  fn hwnd(&self) -> Option<isize> {
    let h = MAIN_HWND.load(Ordering::SeqCst);
    if h != 0 {
      Some(h)
    } else {
      None
    }
  }

  fn inner_size_logical(&self) -> (f64, f64) {
    SIZE_LOGICAL.lock().map(|s| *s).unwrap_or((1240.0, 800.0))
  }

  fn outer_position_logical(&self) -> (f64, f64) {
    POS_LOGICAL.lock().map(|p| *p).unwrap_or((0.0, 0.0))
  }

  fn scale_factor(&self) -> f64 {
    scale_factor() as f64
  }

  fn start_dragging(&self) {
    with_ui(&self.ui, |ui| {
      ui.window().with_winit_window(|w| {
        let _ = w.drag_window();
      });
    });
  }

  fn quit(&self, _exit_code: i32) {
    let _ = slint::invoke_from_event_loop(|| crate::quit_app_ui_thread());
  }

  fn set_always_on_top(&self, on_top: bool) {
    with_ui(&self.ui, move |ui| {
      ui.window().with_winit_window(|w| {
        w.set_window_level(if on_top {
          slint::winit_030::winit::window::WindowLevel::AlwaysOnTop
        } else {
          slint::winit_030::winit::window::WindowLevel::Normal
        });
      });
    });
  }

  fn primary_work_area_logical(&self) -> Option<(f64, f64, f64, f64)> {
    primary_work_area_logical()
  }
}


// ---------------------------------------------------------------------------
// 剪贴板：写文本（复制消息 / 已复制提示）与读“复制的文件”列表（Ctrl+V 任意文件）
// ---------------------------------------------------------------------------
pub fn clipboard_text_set(text: &str) {
  use windows::Win32::Foundation::HANDLE;
  use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
  use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
  unsafe {
    if OpenClipboard(None).is_err() {
      return;
    }
    let _ = EmptyClipboard();
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = wide.len() * 2;
    if let Ok(hglobal) = GlobalAlloc(GMEM_MOVEABLE, bytes) {
      let ptr = GlobalLock(hglobal);
      if !ptr.is_null() {
        std::ptr::copy_nonoverlapping(wide.as_ptr() as *const u8, ptr as *mut u8, bytes);
        let _ = GlobalUnlock(hglobal);
        // CF_UNICODETEXT = 13
        let _ = SetClipboardData(13, Some(HANDLE(hglobal.0)));
      }
    }
    let _ = CloseClipboard();
  }
}

pub fn clipboard_file_paths() -> Vec<std::path::PathBuf> {
  use windows::Win32::Foundation::HANDLE;
  use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard};
  use windows::Win32::System::Ole::CF_HDROP;
  use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};
  let mut out: Vec<std::path::PathBuf> = Vec::new();
  unsafe {
    if OpenClipboard(None).is_err() {
      return out;
    }
    if IsClipboardFormatAvailable(CF_HDROP.0 as u32).is_ok() {
      if let Ok(handle) = GetClipboardData(CF_HDROP.0 as u32) {
        let hdrop = HDROP(handle.0 as *mut core::ffi::c_void);
        let count = DragQueryFileW(hdrop, u32::MAX, None);
        for i in 0..count.min(64) {
          let len = DragQueryFileW(hdrop, i, None);
          if len == 0 {
            continue;
          }
          let mut buf = vec![0u16; (len + 1) as usize];
          let got = DragQueryFileW(hdrop, i, Some(&mut buf));
          if got > 0 {
            let path = String::from_utf16_lossy(&buf[..got as usize]);
            out.push(std::path::PathBuf::from(path));
          }
        }
        let _ = HANDLE(handle.0);
      }
    }
    let _ = CloseClipboard();
  }
  out
}

#[allow(dead_code)]
fn _consts() {
  let _ = (SC_MAXIMIZE, SC_RESTORE, WM_SYSCOMMAND, MINMAXINFO::default());
}
