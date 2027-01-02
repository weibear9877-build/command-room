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
use windows::Win32::UI::Shell::{DefSubclassProc, DragAcceptFiles, DragFinish, DragQueryFileW, DragQueryPoint, HDROP, SetWindowSubclass};
use slint::winit_030::WinitWindowAccessor;
use windows::Win32::UI::WindowsAndMessaging::{
  FindWindowW, GetClientRect, GetWindowLongPtrW, IsIconic, IsWindowVisible, IsZoomed, MessageBoxW,
  SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow, GWL_STYLE, HTBOTTOM,
  HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTLEFT, HTMAXBUTTON, HTRIGHT, HTTOP,
  HTTOPLEFT, HTTOPRIGHT, MB_ICONWARNING, MB_OK, SC_MAXIMIZE, SC_RESTORE, SIZE_MAXIMIZED,
  SIZE_MINIMIZED, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
  SW_MAXIMIZE, SW_RESTORE, SW_SHOWNORMAL, WA_INACTIVE, WM_ACTIVATE, WM_GETMINMAXINFO,
  WM_NCHITTEST, WM_NCLBUTTONDOWN, WM_SIZE, WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_THICKFRAME,
  MINMAXINFO, WM_SYSCOMMAND, WM_RBUTTONUP, WM_KEYDOWN, WM_DROPFILES, WM_COPYDATA,
  ChangeWindowMessageFilterEx, MSGFLT_ALLOW,
};
use windows::Win32::System::Ole::RevokeDragDrop;
use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState;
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
/// 标题栏右侧「分屏分段条 + 转入确认钮」占用的逻辑宽度（由 app.rs 随状态写入，
/// WM_NCHITTEST 据此把该区域交还给 Slint 处理点击，而不是当作拖拽标题栏）。
static TITLEBAR_EXTRA_BITS: AtomicU32 = AtomicU32::new(0);
/// V1.1.6：同步 / 设置弹窗或任意模态对话框打开中（由 app.rs 随状态写入）。
/// WM_NCHITTEST 据此把标题栏（左竖栏右侧）交还 Slint，弹窗控件/关闭按钮绝不会被 HTCAPTION 吞掉。
static MODAL_OPEN: AtomicBool = AtomicBool::new(false);

pub fn set_modal_open(open: bool) {
  MODAL_OPEN.store(open, Ordering::SeqCst);
}
/// V1.1.2：主窗口弱引用（右键气泡菜单 / Ctrl+C 兜底复制 需要从 Win32 子类化回调派发到 Slint 事件循环）
static UI_WEAK: Mutex<Option<slint::Weak<MainWindow>>> = Mutex::new(None);

pub fn set_ui_weak(w: slint::Weak<MainWindow>) {
  if let Ok(mut g) = UI_WEAK.lock() {
    *g = Some(w);
  }
}

pub fn set_titlebar_extra_width(w: f32) {
  let w = w.max(0.0);
  if (w - f32::from_bits(TITLEBAR_EXTRA_BITS.load(Ordering::SeqCst))).abs() > 0.5 {
    TITLEBAR_EXTRA_BITS.store(w.to_bits(), Ordering::SeqCst);
  }
}

// 标题栏按钮布局常量（必须与 ui/main.slint 的 TitleBar 保持一致）
const TITLEBAR_H: f32 = 38.0;
const BTN_W: f32 = 28.0;
const BTN_H: f32 = 26.0;
const BTN_Y: f32 = 6.0;
const RIGHT_PAD: f32 = 8.0;
const BTN_GAP: f32 = 2.0;
const THEME_GAP: f32 = 8.0;
const RESIZE_BORDER: f32 = 6.0;
/// 左侧竖栏宽度（与 ui/main.slint 的 DesktopRail width: 52px 一致）
const MODAL_RAIL_W: f32 = 52.0;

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
  // Slint 1.19 的 Window::size() / position() 返回的是物理像素（与 main.rs 12) 节拍里按物理像素上报 core 一致）；
  // 这里统一除以 scale 换算成逻辑像素再存 SIZE_LOGICAL / POS_LOGICAL，避免高 DPI（125%/150%）下窗口几何偏大、错位。
  let sf = scale as f64;
  if let Ok(mut s) = SIZE_LOGICAL.lock() {
    *s = (size.width as f64 / sf, size.height as f64 / sf);
  }
  if let Ok(mut p) = POS_LOGICAL.lock() {
    *p = (pos.x as f64 / sf, pos.y as f64 / sf);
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
      let extra_w = f32::from_bits(TITLEBAR_EXTRA_BITS.load(Ordering::SeqCst)) * scale;
      let extra_x0 = theme_x0 - THEME_GAP * scale - extra_w;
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
        // 标题栏右侧：分屏分段条 / 转入确认按钮 → 交给 Slint 自己响应点击
        if extra_w > 0.0 && x >= extra_x0 && x < theme_x0 {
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

      // V1.1.6：模态弹窗打开时，标题栏上位于弹窗覆盖区（左竖栏 52px 以右）的部分交还 Slint 响应点击，
      // 不再返回 HTCAPTION；仅保留最左侧竖栏宽度的标题栏仍可拖动窗口。
      if MODAL_OPEN.load(Ordering::SeqCst) && y < TITLEBAR_H * scale && x >= MODAL_RAIL_W * scale {
        return LRESULT(HTCLIENT as isize);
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
    // V1.1.2：气泡右键菜单——Slint 的 StyledText 会吞掉右键事件，这里在 Win32 层捕获后带坐标派发给 Slint。
    WM_RBUTTONUP => {
      let dpi = GetDpiForWindow(hwnd);
      let scale = if dpi == 0 { 1.0f32 } else { dpi as f32 / 96.0 };
      let px = (lparam.0 & 0xffff) as i16 as f32;
      let py = ((lparam.0 >> 16) & 0xffff) as i16 as f32;
      let lx = px / scale;
      let ly = py / scale;
      let weak = UI_WEAK.lock().ok().and_then(|g| g.clone());
      if let Some(weak) = weak {
        let _ = slint::invoke_from_event_loop(move || {
          if let Some(ui) = weak.upgrade() {
            let app = ui.global::<crate::App>();
            app.set_rclick_x(lx);
            app.set_rclick_y(ly);
            app.set_rclick_tick(app.get_rclick_tick().wrapping_add(1));
          }
        });
      }
      DefSubclassProc(hwnd, msg, wparam, lparam)
    }
    // V1.1.4：外部文件拖拽进窗口（资源管理器 → 协议聊天区 / 输入框）：
    // DragQueryFileW 取全部拖入路径 + DragQueryPoint 取落点坐标 → 映射逻辑坐标后命中 2/4 分屏具体槽位。
    WM_DROPFILES => {
      let hdrop = HDROP(wparam.0 as *mut core::ffi::c_void);
      let dpi = GetDpiForWindow(hwnd);
      let scale = if dpi == 0 { 1.0f32 } else { dpi as f32 / 96.0 };
      let mut files: Vec<std::path::PathBuf> = Vec::new();
      unsafe {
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
            files.push(std::path::PathBuf::from(path));
          }
        }
        let mut pt = POINT::default();
        let has_pt = DragQueryPoint(hdrop, &mut pt).as_bool();
        let _ = DragFinish(hdrop);
        let lx = if has_pt { pt.x as f32 / scale } else { -1.0 };
        let ly = if has_pt { pt.y as f32 / scale } else { -1.0 };
        crate::app::click_log(
          "drop",
          &format!(
            "WM_DROPFILES files={} pt=({:.1},{:.1}) logical=({:.1},{:.1}) scale={:.2}",
            files.len(),
            pt.x,
            pt.y,
            lx,
            ly,
            scale
          ),
        );
        if !files.is_empty() {
          let _ = slint::invoke_from_event_loop(move || {
            crate::app::handle_os_file_drop(lx, ly, files);
          });
        }
      }
      LRESULT(0)
    }
    // V1.1.2：Ctrl+C 兜底复制——StyledText 失焦时也能把当前选中片段写入剪贴板
    WM_KEYDOWN => {
      let vk = wparam.0 as u32;
      // V1.1.6：Esc 关闭右键菜单（菜单遮罩不再用 FocusScope 抢焦点，避免清空气泡选区）
      if vk == 0x1B {
        let weak = UI_WEAK.lock().ok().and_then(|g| g.clone());
        if let Some(weak) = weak {
          let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = weak.upgrade() {
              // V1.1.8：Esc 统一兜底 —— 右键菜单 → 任意模态对话框 → 同步/设置弹窗（此前只能关菜单）
              if ui.get_menu_kind() != 0 {
                ui.invoke_menu_close();
                return;
              }
              let dk = ui.get_dlg_kind();
              if dk != 0 {
                match dk {
                  10 => ui.invoke_af_action(slint::SharedString::from("cancel")),
                  11 => ui.invoke_pf_action(slint::SharedString::from("cancel")),
                  12 => ui.invoke_mg_action(slint::SharedString::from("close"), slint::SharedString::from("")),
                  7 => ui.invoke_pool_cancel(),
                  _ => ui.invoke_dlg_cancel(),
                }
                return;
              }
              let rail = ui.get_rail_index();
              if rail == 2 || rail == 3 {
                ui.invoke_setup_close();
              }
            }
          });
        }
      }
      if vk == 0x43 {
        let ctrl_down = unsafe { GetKeyState(0x11) } < 0;
        if ctrl_down {
          let weak = UI_WEAK.lock().ok().and_then(|g| g.clone());
          if let Some(weak) = weak {
            let _ = slint::invoke_from_event_loop(move || {
              if let Some(ui) = weak.upgrade() {
                let app = ui.global::<crate::App>();
                let mid = app.get_selected_msg_id().to_string();
                if !mid.is_empty() {
                  app.set_action_msg_id(slint::SharedString::from(mid));
                  app.set_action_kind(1);
                  app.set_action_tick(app.get_action_tick().wrapping_add(1));
                }
              }
            });
          }
        }
      }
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
    // V1.1.6（P0 文件拖拽根治）：winit 0.30 在创建窗口时会 RegisterDragDrop 注册 OLE IDropTarget，
    // 但 Slint 的 winit 后端丢弃了 HoveredFile/DroppedFile 事件 → 资源管理器走 OLE 根本不会发 WM_DROPFILES。
    // 这里撤销 winit 的 OLE 目标，改走经典 DragAcceptFiles(WM_DROPFILES) 路线，并放行 UIPI 消息过滤。
    let _ = RevokeDragDrop(h);
    DragAcceptFiles(h, true);
    let _ = ChangeWindowMessageFilterEx(h, WM_DROPFILES, MSGFLT_ALLOW, None);
    let _ = ChangeWindowMessageFilterEx(h, 0x0049, MSGFLT_ALLOW, None); // WM_COPYGLOBALDATA
    let _ = ChangeWindowMessageFilterEx(h, WM_COPYDATA, MSGFLT_ALLOW, None);
    crate::app::click_log("frame", &format!("install_frame hwnd=0x{hwnd:x} drag_accept=true ole_revoked"));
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
// 单实例互斥体
// - 自己的实例键：Local\com.commandroom.app.native-slint（V1 / V1.1 互斥，防双开）
// - 旧版（v39.7.5 Tauri + tauri-plugin-single-instance）的实例键：com.commandroom.app-sim
//   两者同时持有，防止旧版与本版同时读写同一份 %APPDATA%\com.commandroom.app 数据。
// ---------------------------------------------------------------------------
pub struct SingleInstanceGuard {
  own: windows::Win32::Foundation::HANDLE,
  legacy: windows::Win32::Foundation::HANDLE,
}

impl Drop for SingleInstanceGuard {
  fn drop(&mut self) {
    unsafe {
      let _ = CloseHandle(self.own);
      let _ = CloseHandle(self.legacy);
    }
  }
}

pub enum SingleInstanceState {
  /// 本进程是唯一实例，持有互斥体句柄（进程存活期间有效）
  Owned(SingleInstanceGuard),
  /// 已有 Alan Slint V1 / V1.1 在运行：把它的窗口带到前台并退出本进程
  AlreadyRunning,
  /// 旧版 Alan（v39.7.x）正在运行：提示用户先退出旧版，避免两边同时写同一数据目录
  LegacyRunning,
}

pub fn acquire_single_instance() -> SingleInstanceState {
  unsafe {
    // 1) 旧版实例键（tauri-plugin-single-instance：{identifier}-sim = com.commandroom.app-sim）
    let legacy_name = windows::core::HSTRING::from("com.commandroom.app-sim");
    let legacy_handle = match CreateMutexW(None, false, windows::core::PCWSTR(legacy_name.as_ptr())) {
      Ok(h) => h,
      Err(_) => return SingleInstanceState::AlreadyRunning,
    };
    if GetLastError() == ERROR_ALREADY_EXISTS {
      let _ = CloseHandle(legacy_handle);
      return SingleInstanceState::LegacyRunning;
    }

    // 2) 自己的实例键
    let own_name = windows::core::HSTRING::from("Local\\com.commandroom.app.native-slint");
    let own_handle = match CreateMutexW(None, false, windows::core::PCWSTR(own_name.as_ptr())) {
      Ok(h) => h,
      Err(_) => {
        let _ = CloseHandle(legacy_handle);
        return SingleInstanceState::AlreadyRunning;
      }
    };
    if GetLastError() == ERROR_ALREADY_EXISTS {
      let _ = CloseHandle(own_handle);
      let _ = CloseHandle(legacy_handle);
      return SingleInstanceState::AlreadyRunning;
    }
    SingleInstanceState::Owned(SingleInstanceGuard {
      own: own_handle,
      legacy: legacy_handle,
    })
  }
}

/// 第二次双击启动：找到已在运行的 Alan Slint 主窗口，恢复显示（可能被最小化或隐藏到托盘）并带到前台。
pub fn activate_existing_window() {
  unsafe {
    let mut hwnd = HWND::default();
    for title in ["Alan Slint V1.1.23", "Alan Slint V1.1.22", "Alan Slint V1.1.21", "Alan Slint V1.1.20", "Alan Slint V1.1.19", "Alan Slint V1.1.18", "Alan Slint V1.1.17", "Alan Slint V1.1.16", "Alan Slint V1.1.15", "Alan Slint V1.1.14", "Alan Slint V1.1.13", "Alan Slint V1.1.12", "Alan Slint V1.1.11", "Alan Slint V1.1.10", "Alan Slint V1.1.9", "Alan Slint V1.1.8", "Alan Slint V1.1.7", "Alan Slint V1.1.6", "Alan Slint V1.1.5", "Alan Slint V1.1.2", "Alan Slint V1.1.1", "Alan Slint V1.1", "Alan Slint V1"] {
      let wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
      if let Ok(h) = FindWindowW(windows::core::PCWSTR::null(), windows::core::PCWSTR(wide.as_ptr())) {
        if !h.0.is_null() {
          hwnd = h;
          break;
        }
      }
    }
    if hwnd.0.is_null() {
      return;
    }
    if IsIconic(hwnd).as_bool() {
      let _ = ShowWindow(hwnd, SW_RESTORE);
    } else {
      let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
    }
    let _ = SetForegroundWindow(hwnd);
  }
}

/// 旧版 Alan 正在运行时给出原生提示（release 版是 windows 子系统，没有控制台）。
pub fn show_legacy_running_warning() {
  unsafe {
    let text: Vec<u16> = "检测到旧版 Alan（v39.7.x）正在运行。\n\n为避免两个版本同时读写同一份账号数据（%APPDATA%\\com.commandroom.app），\n请先完全退出旧版 Alan（托盘 → 退出），再启动 Alan Slint V1.1.7。"
      .encode_utf16()
      .chain(std::iter::once(0))
      .collect();
    let cap: Vec<u16> = "Alan Slint V1.1.9".encode_utf16().chain(std::iter::once(0)).collect();
    let _ = MessageBoxW(
      None,
      windows::core::PCWSTR(text.as_ptr()),
      windows::core::PCWSTR(cap.as_ptr()),
      MB_OK | MB_ICONWARNING,
    );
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
    // V1.1.16（第 6 项）：从托盘 / 最小化恢复后重建被释放的气泡缩略图
    crate::app::refresh_from_any_thread();
  }

  fn hide(&self) {
    with_ui(&self.ui, |ui| {
      let _ = ui.window().hide();
      VISIBLE.store(false, Ordering::SeqCst);
      FOCUSED.store(false, Ordering::SeqCst);
      // V1.1.16（第 6 项）：最小化到托盘立刻释放气泡缩略图缓存
      crate::app::release_media_image_cache();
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
      // V1.1.16（第 6 项）：最小化同样释放气泡缩略图缓存
      crate::app::release_media_image_cache();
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

pub fn clipboard_text_get() -> String {
  use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
  use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
  let mut out = String::new();
  unsafe {
    if OpenClipboard(None).is_err() {
      return out;
    }
    // CF_UNICODETEXT = 13
    if let Ok(handle) = GetClipboardData(13) {
      let hglobal = windows::Win32::Foundation::HGLOBAL(handle.0);
      let ptr = GlobalLock(hglobal);
      if !ptr.is_null() {
        let size = GlobalSize(hglobal);
        let n = (size / 2) as usize;
        let slice = std::slice::from_raw_parts(ptr as *const u16, n);
        let end = slice.iter().position(|c| *c == 0).unwrap_or(slice.len());
        out = String::from_utf16_lossy(&slice[..end]);
        let _ = GlobalUnlock(hglobal);
      }
    }
    let _ = CloseClipboard();
  }
  out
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

/// 回复提示音（Windows 系统提示音兜底；不同预设映射不同提示音型）
/// V1.1.14：原生文件选择框（导入代理池节点文件用）。返回选中的本地绝对路径；取消返回 None。
#[cfg(windows)]
pub fn pick_file_path(title: &str, filters: &[(&str, &str)]) -> Option<String> {
  use windows::core::HSTRING;
  use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
  };
  use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
  use windows::Win32::UI::Shell::{
    FileOpenDialog, IFileOpenDialog, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, SIGDN_FILESYSPATH,
  };
  unsafe {
    // 可能已由主线程初始化过 COM；无论初值是否成功，结束时只在本次成功初始化时反初始化。
    let init_ok = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
    let run = || -> Option<String> {
      let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL).ok()?;
      let mut opts = dlg.GetOptions().ok()?;
      opts |= FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST;
      let _ = dlg.SetOptions(opts);
      let _ = dlg.SetTitle(&HSTRING::from(title));
      // 持有 HSTRING 所有权，确保 SetFileTypes 调用期间指针有效
      let owned: Vec<(HSTRING, HSTRING)> = filters
        .iter()
        .map(|(name, pat)| (HSTRING::from(*name), HSTRING::from(*pat)))
        .collect();
      let owned_specs: Vec<COMDLG_FILTERSPEC> = owned
        .iter()
        .map(|(name, pat)| COMDLG_FILTERSPEC {
          pszName: windows::core::PCWSTR(name.as_ptr()),
          pszSpec: windows::core::PCWSTR(pat.as_ptr()),
        })
        .collect();
      let _ = dlg.SetFileTypes(&owned_specs);
      if dlg.Show(None).is_err() {
        return None;
      }
      let item = dlg.GetResult().ok()?;
      let path = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
      let s = path.to_string().ok()?;
      Some(s)
    };
    let out = run();
    if init_ok {
      CoUninitialize();
    }
    out
  }
}

#[cfg(not(windows))]
pub fn pick_file_path(_title: &str, _filters: &[(&str, &str)]) -> Option<String> {
  None
}

/// V1.1.14：原生「另存为」对话框（点击附件 下载 按钮用）。返回用户选择的目标绝对路径；取消返回 None。
#[cfg(windows)]
pub fn save_file_path(title: &str, default_name: &str) -> Option<String> {
  use windows::core::HSTRING;
  use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED};
  use windows::Win32::UI::Shell::{
    FileSaveDialog, IFileSaveDialog, FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, SIGDN_FILESYSPATH,
  };
  unsafe {
    let init_ok = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
    let run = || -> Option<String> {
      let dlg: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_ALL).ok()?;
      let mut opts = dlg.GetOptions().ok()?;
      opts |= FOS_FORCEFILESYSTEM | FOS_OVERWRITEPROMPT;
      let _ = dlg.SetOptions(opts);
      let _ = dlg.SetTitle(&HSTRING::from(title));
      if !default_name.trim().is_empty() {
        let _ = dlg.SetFileName(&HSTRING::from(default_name.trim()));
      }
      if dlg.Show(None).is_err() {
        return None;
      }
      let item = dlg.GetResult().ok()?;
      let path = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
      path.to_string().ok()
    };
    let out = run();
    if init_ok {
      CoUninitialize();
    }
    out
  }
}

#[cfg(not(windows))]
pub fn save_file_path(_title: &str, _default_name: &str) -> Option<String> {
  None
}

pub fn notify_beep(preset: &str) {
  use windows::Win32::System::Diagnostics::Debug::Beep;
  if preset == "silent" {
    return;
  }
  let freq: u32 = match preset {
    "dingdong" | "chime" | "chirp" => 1175,
    "marimba" | "piano" | "thump" => 880,
    "bubble" | "droplet" | "blip" | "classic" => 660,
    _ => 1000,
  };
  unsafe {
    let _ = Beep(freq, 180);
  }
}
