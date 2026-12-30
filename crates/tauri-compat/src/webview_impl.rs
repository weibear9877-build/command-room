//! `Webview` / `WebviewWindow` / 构建器兼容外观。
//!
//! Slint 原生版按路线 B（独立 Moltskin 指纹大窗，Win32 直写）运行，**不创建任何内嵌 WebView2**。
//! 这些类型保留与 tauri 2 相同的形状，让 20+ 个模块里的内嵌网页代码原样编译；所有构建器
//! `build()` 一律返回明确的错误（不会启动 Edge WebView2，也不会加载 WebView2Loader.dll）。

use crate::host;
use crate::types::{
  Error, LogicalPosition, LogicalSize, PhysicalPosition, PhysicalSize, Position, Rect, Result,
  Runtime, Size, Theme, TitleBarStyle, Wry,
};
use std::marker::PhantomData;
use std::path::PathBuf;
use url::Url;

#[derive(Clone, Debug)]
pub enum WebviewUrl {
  External(Url),
  App(PathBuf),
  CustomProtocol(Url),
  Internal(Url),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageLoadEvent {
  Started,
  Finished,
}

#[derive(Clone, Debug)]
pub struct PageLoadPayload<'a> {
  url: &'a Url,
  event: PageLoadEvent,
}

impl<'a> PageLoadPayload<'a> {
  pub fn url(&self) -> &'a Url {
    self.url
  }
  pub fn event(&self) -> PageLoadEvent {
    self.event
  }
}

/// 与 tauri 2 的 `DownloadEvent<'a>` 同形（Slint 壳没有内嵌下载，仅编译兼容）。
pub enum DownloadEvent<'a> {
  Requested {
    url: Url,
    destination: &'a mut PathBuf,
  },
  Finished {
    url: Url,
    path: Option<PathBuf>,
    success: bool,
  },
}

#[derive(Clone, Debug, Default)]
pub struct NewWindowFeatures {
  pub size: Option<(f64, f64)>,
  pub position: Option<(f64, f64)>,
  pub user_agent: Option<String>,
}

#[derive(Clone, Debug)]
pub enum NewWindowResponse<R: Runtime = Wry> {
  Allow,
  Deny,
  Create {
    window: WebviewWindow<R>,
  },
}

/// 与 tauri 2 的 `Cookie<'a>` 同名占位（仅非 Windows/测试路径引用）。
#[derive(Clone, Debug)]
pub struct Cookie<'a> {
  name: String,
  value: String,
  domain: String,
  path: String,
  secure: bool,
  http_only: bool,
  same_site: Option<String>,
  max_age: Option<i64>,
  _marker: PhantomData<&'a ()>,
}

impl<'a> Cookie<'a> {
  pub fn parse(raw: &str) -> std::result::Result<Cookie<'static>, String> {
    let mut parts = raw.split(';').map(|p| p.trim());
    let first = parts.next().unwrap_or_default();
    let (name, value) = first
      .split_once('=')
      .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
      .unwrap_or_else(|| (String::new(), String::new()));
    let mut cookie = Cookie {
      name,
      value,
      domain: String::new(),
      path: "/".to_string(),
      secure: false,
      http_only: false,
      same_site: None,
      max_age: None,
      _marker: PhantomData,
    };
    for attr in parts {
      if let Some((k, v)) = attr.split_once('=') {
        let k = k.trim().to_ascii_lowercase();
        let v = v.trim().to_string();
        match k.as_str() {
          "domain" => cookie.domain = v,
          "path" => cookie.path = v,
          "max-age" => cookie.max_age = v.parse().ok(),
          "samesite" => cookie.same_site = Some(v),
          "expires" => {}
          _ => {}
        }
      } else if attr.eq_ignore_ascii_case("secure") {
        cookie.secure = true;
      } else if attr.eq_ignore_ascii_case("httponly") {
        cookie.http_only = true;
      }
    }
    Ok(cookie)
  }
  pub fn set_name(&mut self, name: String) {
    self.name = name;
  }
  pub fn set_value(&mut self, value: String) {
    self.value = value;
  }
  pub fn name(&self) -> &str {
    &self.name
  }
  pub fn value(&self) -> &str {
    &self.value
  }
  pub fn domain(&self) -> Option<&str> {
    Some(self.domain.as_str())
  }
  pub fn path(&self) -> Option<&str> {
    Some(self.path.as_str())
  }
  pub fn secure(&self) -> bool {
    self.secure
  }
  pub fn http_only(&self) -> Option<bool> {
    Some(self.http_only)
  }
  /// 过期时间（占位：没有真实 webview 时不会调用到有效 Cookie）。
  pub fn expires_datetime(&self) -> Option<CookieExpiry> {
    self.max_age.map(|secs| CookieExpiry(secs))
  }
}

#[derive(Clone, Copy, Debug)]
pub struct CookieExpiry(i64);

impl CookieExpiry {
  pub fn unix_timestamp(&self) -> i64 {
    self.0
  }
}

// ---------------------------------------------------------------------------
// Webview
// ---------------------------------------------------------------------------

pub struct Webview<R: Runtime = Wry> {
  label: String,
  _marker: PhantomData<fn() -> R>,
}

impl<R: Runtime> Clone for Webview<R> {
  fn clone(&self) -> Self {
    Self {
      label: self.label.clone(),
      _marker: PhantomData,
    }
  }
}

impl<R: Runtime> Webview<R> {
  pub fn new(label: impl Into<String>) -> Self {
    Self {
      label: label.into(),
      _marker: PhantomData,
    }
  }
  pub fn label(&self) -> &str {
    &self.label
  }
  pub fn window(&self) -> crate::win::Window<R> {
    crate::win::main_window_by_label::<R>("main").expect("main window")
  }
  pub fn eval(&self, _script: &str) -> Result<()> {
    Ok(())
  }
  pub fn set_zoom(&self, _scale: f64) -> Result<()> {
    Ok(())
  }
  pub fn set_bounds(&self, _bounds: Rect) -> Result<()> {
    Ok(())
  }
  pub fn set_auto_resize(&self, _auto_resize: bool) -> Result<()> {
    Ok(())
  }
  pub fn hide(&self) -> Result<()> {
    Ok(())
  }
  pub fn show(&self) -> Result<()> {
    Ok(())
  }
  pub fn close(&self) -> Result<()> {
    Ok(())
  }
  pub fn reload(&self) -> Result<()> {
    Ok(())
  }
  pub fn url(&self) -> Result<Url> {
    Ok(Url::parse("about:blank").expect("valid url"))
  }
  pub fn with_webview<F: FnOnce(crate::win::PlatformWebview) + Send + 'static>(
    &self,
    _f: F,
  ) -> Result<()> {
    Err(Error::WebviewNotFound)
  }

  /// 导航到新地址（Slint 壳没有内嵌 webview，返回明确错误）。
  pub fn navigate<U: Into<String>>(&self, _url: U) -> Result<()> {
    Err(Error::WebviewNotFound)
  }

  pub fn set_focus(&self) -> Result<()> {
    Ok(())
  }

  /// 执行脚本并回传结果（Slint 壳没有内嵌 webview，返回明确错误）。
  pub fn eval_with_callback<F: FnOnce(String) + Send + 'static>(
    &self,
    _script: &str,
    _callback: F,
  ) -> Result<()> {
    Err(Error::WebviewNotFound)
  }

  /// 读取指定 URL 的 Cookie（Slint 壳没有内嵌 webview，返回空集）。
  pub fn cookies_for_url(&self, _url: Url) -> Result<Vec<Cookie<'static>>> {
    Ok(Vec::new())
  }
}

impl<R: Runtime> crate::app::Emitter<R> for Webview<R> {}

/// 同名查找：Slint 壳里没有任何已创建的 webview（"manager" 也不再是 WebView2）。
pub(crate) fn lookup_webview<R: Runtime>(_label: &str) -> Option<Webview<R>> {
  None
}

// ---------------------------------------------------------------------------
// WebviewWindow
// ---------------------------------------------------------------------------

pub struct WebviewWindow<R: Runtime = Wry> {
  label: String,
  _marker: PhantomData<fn() -> R>,
}

impl<R: Runtime> std::fmt::Debug for WebviewWindow<R> {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("WebviewWindow").field("label", &self.label).finish()
  }
}

impl<R: Runtime> Clone for WebviewWindow<R> {
  fn clone(&self) -> Self {
    Self {
      label: self.label.clone(),
      _marker: PhantomData,
    }
  }
}

impl<R: Runtime> WebviewWindow<R> {
  pub fn new(label: impl Into<String>) -> Self {
    Self {
      label: label.into(),
      _marker: PhantomData,
    }
  }
  pub fn label(&self) -> &str {
    &self.label
  }
  pub fn show(&self) -> Result<()> {
    Ok(())
  }
  pub fn hide(&self) -> Result<()> {
    Ok(())
  }
  pub fn set_focus(&self) -> Result<()> {
    Ok(())
  }
  pub fn set_title(&self, _title: &str) -> Result<()> {
    Ok(())
  }
  pub fn minimize(&self) -> Result<()> {
    Ok(())
  }
  pub fn maximize(&self) -> Result<()> {
    Ok(())
  }
  pub fn unminimize(&self) -> Result<()> {
    Ok(())
  }
  pub fn unmaximize(&self) -> Result<()> {
    Ok(())
  }
  pub fn close(&self) -> Result<()> {
    Ok(())
  }
  pub fn destroy(&self) -> Result<()> {
    Ok(())
  }
  pub fn eval(&self, _script: &str) -> Result<()> {
    Ok(())
  }
  pub fn url(&self) -> Result<Url> {
    Ok(Url::parse("about:blank").expect("valid url"))
  }
  pub fn window(&self) -> crate::win::Window<R> {
    crate::win::main_window_by_label::<R>("main").expect("main window")
  }
  pub fn as_ref(&self) -> &Self {
    self
  }
  pub fn on_window_event<F: Fn(&crate::types::WindowEvent) + Send + 'static>(&self, _f: F) {}
  pub fn with_webview<F: FnOnce(crate::win::PlatformWebview) + Send + 'static>(
    &self,
    _f: F,
  ) -> Result<()> {
    Err(Error::WebviewNotFound)
  }
}

impl<R: Runtime> crate::app::Emitter<R> for WebviewWindow<R> {}

pub(crate) fn lookup_webview_window<R: Runtime>(_label: &str) -> Option<WebviewWindow<R>> {
  None
}

// ---------------------------------------------------------------------------
// WebviewBuilder
// ---------------------------------------------------------------------------

pub struct WebviewBuilder<R: Runtime = Wry> {
  label: String,
  _marker: PhantomData<fn() -> R>,
}

impl<R: Runtime> WebviewBuilder<R> {
  pub fn new(label: impl Into<String>, _url: WebviewUrl) -> Self {
    Self {
      label: label.into(),
      _marker: PhantomData,
    }
  }

  pub fn disable_drag_drop_handler(self) -> Self {
    self
  }
  pub fn zoom_hotkeys_enabled(self, _enabled: bool) -> Self {
    self
  }
  pub fn focused(self, _focused: bool) -> Self {
    self
  }
  pub fn background_throttling(
    self,
    _policy: crate::misc::utils::config::BackgroundThrottlingPolicy,
  ) -> Self {
    self
  }
  pub fn initialization_script(self, _script: impl Into<String>) -> Self {
    self
  }
  pub fn data_directory(self, _dir: impl Into<PathBuf>) -> Self {
    self
  }
  pub fn additional_browser_args(self, _args: impl Into<String>) -> Self {
    self
  }
  pub fn user_agent(self, _user_agent: impl Into<String>) -> Self {
    self
  }
  pub fn transparent(self, _transparent: bool) -> Self {
    self
  }
  pub fn incognito(self, _incognito: bool) -> Self {
    self
  }
  pub fn devtools(self, _enabled: bool) -> Self {
    self
  }
  pub fn auto_resize(self) -> Self {
    self
  }
  pub fn browser_extensions_enabled(self, _enabled: bool) -> Self {
    self
  }
  pub fn enable_clipboard_access(self) -> Self {
    self
  }
  pub fn disable_context_menu(self) -> Self {
    self
  }
  pub fn on_navigation<F: Fn(&Url) -> bool + Send + 'static>(self, _handler: F) -> Self {
    self
  }
  pub fn on_new_window<F: Fn(Url, NewWindowFeatures) -> NewWindowResponse<R> + Send + 'static>(
    self,
    _handler: F,
  ) -> Self {
    self
  }
  pub fn on_download<F: Fn(Webview<R>, DownloadEvent<'_>) -> bool + Send + 'static>(
    self,
    _handler: F,
  ) -> Self {
    self
  }
  pub fn on_page_load<F: Fn(Webview<R>, PageLoadPayload<'_>) + Send + 'static>(
    self,
    _handler: F,
  ) -> Self {
    self
  }
  pub fn proxy_url(self, _url: Url) -> Self {
    self
  }

  pub fn build(self) -> Result<Webview<R>> {
    Err(Error::Other(
      "Slint 原生版不提供内嵌 WebView2 窗口".to_string(),
    ))
  }
}

// ---------------------------------------------------------------------------
// WebviewWindowBuilder
// ---------------------------------------------------------------------------

pub struct WebviewWindowBuilder<R: Runtime = Wry> {
  label: String,
  _marker: PhantomData<fn() -> R>,
}

impl<R: Runtime> WebviewWindowBuilder<R> {
  pub fn new<L: Into<String>>(
    _manager: &crate::app::AppHandle<R>,
    label: L,
    _url: WebviewUrl,
  ) -> Self {
    Self {
      label: label.into(),
      _marker: PhantomData,
    }
  }

  pub fn title(self, _title: impl Into<String>) -> Self {
    self
  }
  pub fn inner_size(self, _width: f64, _height: f64) -> Self {
    self
  }
  pub fn position(self, _x: f64, _y: f64) -> Self {
    self
  }
  pub fn min_inner_size(self, _width: f64, _height: f64) -> Self {
    self
  }
  pub fn max_inner_size(self, _width: f64, _height: f64) -> Self {
    self
  }
  pub fn resizable(self, _resizable: bool) -> Self {
    self
  }
  pub fn center(self) -> Self {
    self
  }
  pub fn focused(self, _focused: bool) -> Self {
    self
  }
  pub fn visible(self) -> Self {
    self
  }
  pub fn decorations(self, _decorations: bool) -> Self {
    self
  }
  pub fn hidden_title(self, _hidden: bool) -> Self {
    self
  }
  pub fn title_bar_style(self, _style: TitleBarStyle) -> Self {
    self
  }
  pub fn theme(self, _theme: Option<Theme>) -> Self {
    self
  }
  pub fn transparent(self, _transparent: bool) -> Self {
    self
  }
  pub fn always_on_top(self) -> Self {
    self
  }
  pub fn skip_taskbar(self) -> Self {
    self
  }
  pub fn shadow(self) -> Self {
    self
  }
  pub fn maximized(self) -> Self {
    self
  }
  pub fn fullscreen(self) -> Self {
    self
  }
  pub fn disable_drag_drop_handler(self) -> Self {
    self
  }
  pub fn window_features(self, _features: NewWindowFeatures) -> Self {
    self
  }
  pub fn initialization_script(self, _script: impl Into<String>) -> Self {
    self
  }
  pub fn data_directory(self, _dir: impl Into<PathBuf>) -> Self {
    self
  }
  pub fn data_store_identifier(self, _identifier: [u8; 16]) -> Self {
    self
  }
  pub fn user_agent(self, _user_agent: impl Into<String>) -> Self {
    self
  }
  pub fn proxy_url(self, _url: Url) -> Self {
    self
  }
  pub fn additional_browser_args(self, _args: impl Into<String>) -> Self {
    self
  }
  pub fn on_navigation<F: Fn(&Url) -> bool + Send + 'static>(self, _handler: F) -> Self {
    self
  }
  pub fn on_download<F: Fn(Webview<R>, DownloadEvent<'_>) -> bool + Send + 'static>(
    self,
    _handler: F,
  ) -> Self {
    self
  }
  pub fn on_page_load<F: Fn(Webview<R>, PageLoadPayload<'_>) + Send + 'static>(
    self,
    _handler: F,
  ) -> Self {
    self
  }
  pub fn on_window_event<F: Fn(&crate::types::WindowEvent) + Send + 'static>(self, _f: F) -> Self {
    self
  }

  pub fn build(self) -> Result<WebviewWindow<R>> {
    Err(Error::Other(
      "Slint 原生版不提供内嵌 WebView2 窗口".to_string(),
    ))
  }
}

// 让 `NewWindowResponse::Create { window }` 的 Default 派生可用。
impl<R: Runtime> Default for WebviewWindow<R> {
  fn default() -> Self {
    Self::new("")
  }
}

// 避免未使用告警（供 core 里的 isize/int 运算转换使用）。
#[allow(dead_code)]
fn _type_checks() {
  let _ = host::is_ui_thread();
  let _: Option<Size> = None;
  let _: Option<Position> = None;
  let _: Option<PhysicalSize<u32>> = None;
  let _: Option<LogicalSize<f64>> = None;
  let _: Option<LogicalPosition<f64>> = None;
  let _: Option<PhysicalPosition<i32>> = None;
}
