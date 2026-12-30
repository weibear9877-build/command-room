//! `Window` 兼容外观：单主窗（Slint 窗口），所有操作经 [`WindowOps`] 落到壳层。

use crate::host;
use crate::types::{
  Error, Image, LogicalPosition, LogicalSize, PhysicalPosition, PhysicalSize, Position, Result,
  Runtime, Size, WindowEvent, Wry,
};
use std::marker::PhantomData;
use std::sync::OnceLock;

/// 与 windows crate 的 HWND 同布局的轻量句柄（core 只用 `.0 as isize`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct HWND(pub isize);

pub struct Window<R: Runtime = Wry> {
  label: String,
  _marker: PhantomData<fn() -> R>,
}

impl<R: Runtime> Clone for Window<R> {
  fn clone(&self) -> Self {
    Self {
      label: self.label.clone(),
      _marker: PhantomData,
    }
  }
}

pub(crate) fn main_window_by_label<R: Runtime>(label: &str) -> Option<Window<R>> {
  if label == "main" {
    Some(Window {
      label: label.to_string(),
      _marker: PhantomData,
    })
  } else {
    None
  }
}

static APP_HANDLE: OnceLock<host::HostEvent> = OnceLock::new();
static ICON: OnceLock<Image> = OnceLock::new();

pub(crate) fn static_app_handle_ref<R: Runtime>() -> &'static crate::app::AppHandle<R> {
  // AppHandle 是零大小类型（PhantomData），可安全地制造 'static 引用。
  let _ = &APP_HANDLE;
  Box::leak(Box::new(crate::app::AppHandle::<R>::new()))
}

pub(crate) fn default_window_icon() -> Option<&'static Image> {
  Some(ICON.get_or_init(|| {
    Image {
      rgba: Vec::new(),
      width: 32,
      height: 32,
      raw_bytes: include_bytes!("../../../src-tauri/icons/32x32.png").to_vec(),
    }
  }))
}

pub(crate) fn available_monitors() -> Vec<crate::app::Monitor> {
  let ops = host::window_ops();
  let scale = ops.as_ref().map(|o| o.scale_factor()).unwrap_or(1.0);
  let work = ops
    .as_ref()
    .and_then(|o| o.primary_work_area_logical())
    .unwrap_or((0.0, 0.0, 1920.0, 1080.0));
  vec![crate::app::Monitor {
    name: Some("Primary".to_string()),
    size: PhysicalSize::new(
      (work.2 * scale).round() as u32,
      (work.3 * scale).round() as u32,
    ),
    position: PhysicalPosition::new(
      (work.0 * scale).round() as i32,
      (work.1 * scale).round() as i32,
    ),
    work_area: crate::types::Rect::new(
      crate::types::Position::new(work.0.round() as i32, work.1.round() as i32),
      crate::types::Size::new(work.2.round() as u32, work.3.round() as u32),
    ),
    scale_factor: scale,
  }]
}

fn ops<R: Runtime>(_label: &str) -> Result<std::sync::Arc<dyn host::WindowOps>> {
  host::window_ops().ok_or(Error::WindowNotFound)
}

impl<R: Runtime> Window<R> {
  pub fn label(&self) -> &str {
    &self.label
  }

  pub fn show(&self) -> Result<()> {
    ops::<R>(&self.label)?.show();
    Ok(())
  }

  pub fn hide(&self) -> Result<()> {
    ops::<R>(&self.label)?.hide();
    Ok(())
  }

  pub fn set_focus(&self) -> Result<()> {
    ops::<R>(&self.label)?.set_focus();
    Ok(())
  }

  pub fn set_theme(&self, _theme: Option<crate::types::Theme>) -> Result<()> {
    Ok(())
  }

  pub fn set_always_on_top(&self, always_on_top: bool) -> Result<()> {
    ops::<R>(&self.label)?.set_always_on_top(always_on_top);
    Ok(())
  }

  pub fn unminimize(&self) -> Result<()> {
    ops::<R>(&self.label)?.unminimize();
    Ok(())
  }

  pub fn minimize(&self) -> Result<()> {
    ops::<R>(&self.label)?.minimize();
    Ok(())
  }

  pub fn maximize(&self) -> Result<()> {
    ops::<R>(&self.label)?.maximize();
    Ok(())
  }

  pub fn unmaximize(&self) -> Result<()> {
    ops::<R>(&self.label)?.unmaximize();
    Ok(())
  }

  pub fn toggle_maximize(&self) -> Result<()> {
    let o = ops::<R>(&self.label)?;
    if o.is_maximized() {
      o.unmaximize();
    } else {
      o.maximize();
    }
    Ok(())
  }

  pub fn is_maximized(&self) -> Result<bool> {
    Ok(ops::<R>(&self.label)?.is_maximized())
  }

  pub fn is_minimized(&self) -> Result<bool> {
    Ok(ops::<R>(&self.label)?.is_minimized())
  }

  pub fn is_visible(&self) -> Result<bool> {
    Ok(ops::<R>(&self.label)?.is_visible())
  }

  pub fn is_focused(&self) -> Result<bool> {
    Ok(ops::<R>(&self.label)?.is_focused())
  }

  pub fn close(&self) -> Result<()> {
    ops::<R>(&self.label)?.request_close();
    Ok(())
  }

  pub fn destroy(&self) -> Result<()> {
    ops::<R>(&self.label)?.request_close();
    Ok(())
  }

  pub fn set_title(&self, title: &str) -> Result<()> {
    ops::<R>(&self.label)?.set_title(title);
    Ok(())
  }

  pub fn title(&self) -> Result<String> {
    Ok("Alan Slint V1".to_string())
  }

  pub fn start_dragging(&self) -> Result<()> {
    ops::<R>(&self.label)?.start_dragging();
    Ok(())
  }

  pub fn hwnd(&self) -> Result<HWND> {
    ops::<R>(&self.label)?
      .hwnd()
      .map(HWND)
      .ok_or(Error::WindowNotFound)
  }

  pub fn scale_factor(&self) -> Result<f64> {
    Ok(ops::<R>(&self.label)?.scale_factor())
  }

  pub fn inner_size(&self) -> Result<Size> {
    let o = ops::<R>(&self.label)?;
    let (w, h) = o.inner_size_logical();
    let scale = o.scale_factor();
    Ok(Size::new(
      (w * scale).round().max(0.0) as u32,
      (h * scale).round().max(0.0) as u32,
    ))
  }

  pub fn outer_size(&self) -> Result<Size> {
    self.inner_size()
  }

  pub fn inner_size_logical(&self) -> Result<LogicalSize<f64>> {
    let (w, h) = ops::<R>(&self.label)?.inner_size_logical();
    Ok(LogicalSize::new(w, h))
  }

  pub fn outer_position(&self) -> Result<PhysicalPosition<i32>> {
    let o = ops::<R>(&self.label)?;
    let (x, y) = o.outer_position_logical();
    let scale = o.scale_factor();
    Ok(PhysicalPosition::new(
      (x * scale).round() as i32,
      (y * scale).round() as i32,
    ))
  }

  pub fn outer_position_logical(&self) -> Result<LogicalPosition<f64>> {
    let (x, y) = ops::<R>(&self.label)?.outer_position_logical();
    Ok(LogicalPosition::new(x, y))
  }

  pub fn set_size<S: Into<Size>>(&self, _size: S) -> Result<()> {
    Ok(())
  }

  pub fn set_position<P: Into<Position>>(&self, _position: P) -> Result<()> {
    Ok(())
  }

  /// 兼容占位：Slint 壳把窗口事件回调直接交给 Slint 壳层处理，不使用该监听器。
  pub fn on_window_event<F: Fn(&WindowEvent) + Send + 'static>(&self, _f: F) {}

  pub fn add_child<P: Into<Position>, S: Into<Size>>(
    &self,
    _webview_builder: crate::webview_impl::WebviewBuilder<R>,
    _position: P,
    _size: S,
  ) -> Result<crate::webview_impl::Webview<R>> {
    Err(Error::Other(
      "Slint 原生版不提供内嵌 WebView2 窗口".to_string(),
    ))
  }

  pub fn eval(&self, _script: &str) -> Result<()> {
    Ok(())
  }

  pub fn with_webview<F: FnOnce(PlatformWebview) + Send + 'static>(&self, _f: F) -> Result<()> {
    Err(Error::WindowNotFound)
  }
}

/// `with_webview` 的回调参数（Slint 壳没有内嵌 webview，仅用于让代码编译通过）。
#[cfg(windows)]
pub struct PlatformWebview {
  controller: webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Controller,
  environment: webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment,
}

#[cfg(windows)]
impl PlatformWebview {
  pub fn controller(
    &self,
  ) -> webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Controller {
    self.controller.clone()
  }
  pub fn environment(
    &self,
  ) -> webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Environment {
    self.environment.clone()
  }
  pub fn inner(&self) -> *mut std::ffi::c_void {
    std::ptr::null_mut()
  }
}

#[cfg(not(windows))]
pub struct PlatformWebview;

/// 替代 `tauri::window::WindowBuilder`（Slint 壳的主窗口由 Slint 创建，这里只做类型占位）。
pub struct WindowBuilder<R: Runtime = Wry> {
  label: String,
  title: String,
  inner_size: (f64, f64),
  position: (f64, f64),
  min_size: (f64, f64),
  decorations: bool,
  _marker: PhantomData<fn() -> R>,
}

impl<R: Runtime> WindowBuilder<R> {
  pub fn new(_app: &crate::app::AppHandle<R>, label: &str) -> Self {
    Self {
      label: label.to_string(),
      title: "Alan Slint V1".to_string(),
      inner_size: (1240.0, 800.0),
      position: (0.0, 0.0),
      min_size: (480.0, 400.0),
      decorations: false,
      _marker: PhantomData,
    }
  }

  pub fn title(mut self, title: &str) -> Self {
    self.title = title.to_string();
    self
  }
  pub fn inner_size(mut self, width: f64, height: f64) -> Self {
    self.inner_size = (width, height);
    self
  }
  pub fn position(mut self, x: f64, y: f64) -> Self {
    self.position = (x, y);
    self
  }
  pub fn min_inner_size(mut self, width: f64, height: f64) -> Self {
    self.min_size = (width, height);
    self
  }
  pub fn decorations(mut self, decorations: bool) -> Self {
    self.decorations = decorations;
    self
  }
  pub fn hidden_title(self, _hidden: bool) -> Self {
    self
  }
  pub fn title_bar_style(self, _style: crate::types::TitleBarStyle) -> Self {
    self
  }
  pub fn resizable(self, _resizable: bool) -> Self {
    self
  }
  pub fn center(self) -> Self {
    self
  }
  pub fn focused(self) -> Self {
    self
  }
  pub fn visible(self) -> Self {
    self
  }
  pub fn transparent(self) -> Self {
    self
  }
  pub fn shadow(self) -> Self {
    self
  }
  pub fn always_on_top(self) -> Self {
    self
  }
  pub fn skip_taskbar(self) -> Self {
    self
  }
  pub fn max_inner_size(self, _width: f64, _height: f64) -> Self {
    self
  }

  pub fn build(self) -> Result<Window<R>> {
    main_window_by_label::<R>(&self.label).ok_or(Error::WindowNotFound)
  }
}
