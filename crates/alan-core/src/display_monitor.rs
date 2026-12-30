//! 显示器枚举与整屏截图（Alan Slint 原生版本地实现）。
//!
//! v39.7.5 的 `desktop_tools.rs` 里用第三方 `xcap` 枚举显示器并 `capture_image()`。
//! Slint 原生版不引入 `xcap`（它会拉进 Direct3D11 / DXGI / WGC 一大串 `windows` feature，
//! 对「原生轻量」毫无必要），改用 Win32 `EnumDisplayMonitors` + GDI `BitBlt` 直接实现同样的
//! `all() / is_primary() / x() / y() / width() / height() / capture_image()` 接口。

#[derive(Clone)]
pub struct DisplayMonitor {
  pub handle: isize,
  pub monitor_x: i32,
  pub monitor_y: i32,
  pub monitor_w: u32,
  pub monitor_h: u32,
  pub primary: bool,
}

impl DisplayMonitor {
  pub fn all() -> Result<Vec<DisplayMonitor>, String> {
    platform::all()
  }

  pub fn is_primary(&self) -> Result<bool, String> {
    Ok(self.primary)
  }

  pub fn x(&self) -> Result<i32, String> {
    Ok(self.monitor_x)
  }

  pub fn y(&self) -> Result<i32, String> {
    Ok(self.monitor_y)
  }

  pub fn width(&self) -> Result<u32, String> {
    Ok(self.monitor_w)
  }

  pub fn height(&self) -> Result<u32, String> {
    Ok(self.monitor_h)
  }

  pub fn capture_image(&self) -> Result<image::RgbaImage, String> {
    platform::capture(self.monitor_x, self.monitor_y, self.monitor_w, self.monitor_h)
  }
}

#[cfg(windows)]
mod platform {
  use super::DisplayMonitor;
  use windows::Win32::Foundation::{LPARAM, RECT};
  use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HDC,
    SRCCOPY,
  };
  use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HMONITOR, MONITORINFOEXW,
  };

  unsafe extern "system" fn enum_proc(
    hmonitor: HMONITOR,
    _hdc: windows::Win32::Graphics::Gdi::HDC,
    _lprc_clip: *mut RECT,
    lparam: LPARAM,
  ) -> windows::core::BOOL {
    let list = &mut *(lparam.0 as *mut Vec<DisplayMonitor>);
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if GetMonitorInfoW(hmonitor, &mut info.monitorInfo).as_bool() {
      let r = info.monitorInfo.rcMonitor;
      let primary = (info.monitorInfo.dwFlags & 1) != 0; // MONITORINFOF_PRIMARY
      list.push(DisplayMonitor {
        handle: hmonitor.0 as isize,
        monitor_x: r.left,
        monitor_y: r.top,
        monitor_w: (r.right - r.left).max(1) as u32,
        monitor_h: (r.bottom - r.top).max(1) as u32,
        primary,
      });
    }
    windows::core::BOOL(1)
  }

  pub fn all() -> Result<Vec<DisplayMonitor>, String> {
    let mut list: Vec<DisplayMonitor> = Vec::new();
    let ok = unsafe {
      EnumDisplayMonitors(
        None,
        None,
        Some(enum_proc),
        LPARAM((&mut list as *mut Vec<DisplayMonitor>) as isize),
      )
    };
    if !ok.as_bool() {
      return Err("枚举显示器失败".to_string());
    }
    Ok(list)
  }

  pub fn capture(x: i32, y: i32, w: u32, h: u32) -> Result<image::RgbaImage, String> {
    let width = w.max(1) as i32;
    let height = h.max(1) as i32;
    unsafe {
      let screen_dc: HDC = GetDC(None);
      if screen_dc.is_invalid() {
        return Err("获取屏幕设备上下文失败".to_string());
      }
      let mem_dc = CreateCompatibleDC(Some(screen_dc));
      if mem_dc.is_invalid() {
        ReleaseDC(None, screen_dc);
        return Err("创建截图设备上下文失败".to_string());
      }
      let bitmap = CreateCompatibleBitmap(screen_dc, width, height);
      if bitmap.is_invalid() {
        let _ = DeleteDC(mem_dc);
        ReleaseDC(None, screen_dc);
        return Err("创建截图位图失败".to_string());
      }
      let old = SelectObject(mem_dc, windows::Win32::Graphics::Gdi::HGDIOBJ(bitmap.0));
      let blt_ok = BitBlt(
        mem_dc,
        0,
        0,
        width,
        height,
        Some(screen_dc),
        x,
        y,
        SRCCOPY,
      )
      .is_ok();

      let mut result: Result<image::RgbaImage, String> =
        Err("屏幕截图失败（BitBlt）".to_string());
      if blt_ok {
        let mut bmi = BITMAPINFO {
          bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height, // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
          },
          ..Default::default()
        };
        let mut buf = vec![0u8; (width as usize) * (height as usize) * 4];
        let lines = GetDIBits(
          mem_dc,
          bitmap,
          0,
          height as u32,
          Some(buf.as_mut_ptr() as *mut core::ffi::c_void),
          &mut bmi,
          DIB_RGB_COLORS,
        );
        if lines > 0 {
          // BGRA -> RGBA
          for px in buf.chunks_exact_mut(4) {
            px.swap(0, 2);
            px[3] = 255;
          }
          result = Ok(image::RgbaImage::from_raw(width as u32, height as u32, buf)
            .ok_or_else(|| "截图缓冲构建失败".to_string())?);
        }
      }

      let _ = SelectObject(mem_dc, old);
      let _ = DeleteObject(windows::Win32::Graphics::Gdi::HGDIOBJ(bitmap.0));
      let _ = DeleteDC(mem_dc);
      ReleaseDC(None, screen_dc);
      result
    }
  }
}

#[cfg(not(windows))]
mod platform {
  use super::DisplayMonitor;

  pub fn all() -> Result<Vec<DisplayMonitor>, String> {
    Err("当前平台暂不支持显示器枚举".to_string())
  }

  pub fn capture(_x: i32, _y: i32, _w: u32, _h: u32) -> Result<image::RgbaImage, String> {
    Err("当前平台暂不支持屏幕截图".to_string())
  }
}
