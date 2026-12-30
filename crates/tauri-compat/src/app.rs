//! `AppHandle` / `State` / `Manager` / `Emitter` / `PathResolver`：与 tauri 2 同名的兼容外观。

use crate::host::{self, HostEvent};
use crate::types::{Config, Error, Image, PackageInfo, Result, Runtime, Version, Wry};
use serde::Serialize;
use std::marker::PhantomData;
use std::ops::Deref;
use std::path::PathBuf;

/// 替代 tauri 的 `AppHandle<R>`：无内部状态，所有调用都落到进程级宿主。
pub struct AppHandle<R: Runtime = Wry> {
  _marker: PhantomData<fn() -> R>,
}

impl<R: Runtime> Clone for AppHandle<R> {
  fn clone(&self) -> Self {
    Self {
      _marker: PhantomData,
    }
  }
}

impl<R: Runtime> Copy for AppHandle<R> {}

impl<R: Runtime> Default for AppHandle<R> {
  fn default() -> Self {
    Self::new()
  }
}

impl<R: Runtime> AppHandle<R> {
  pub fn new() -> Self {
    Self {
      _marker: PhantomData,
    }
  }

  /// 取主窗口（仅 "main"）。
  pub fn get_window(&self, label: &str) -> Option<crate::win::Window<R>> {
    crate::win::main_window_by_label(label)
  }

  pub fn handle(&self) -> &AppHandle<R> {
    self
  }

  /// 把闭包投递到 UI 线程；若在 UI 线程（或壳未注册派发器）则直接执行。
  pub fn run_on_main_thread<F: FnOnce() + Send + 'static>(&self, f: F) -> Result<()> {
    host::run_on_main_thread(f);
    Ok(())
  }

  /// 退出应用（走壳的退出流程：先让 core 收尾，再退出 Slint 事件循环）。
  pub fn exit(&self, exit_code: i32) {
    host::mark_quitting();
    if let Some(ops) = host::window_ops() {
      ops.quit(exit_code);
    } else {
      std::process::exit(exit_code);
    }
  }

  /// 包信息（同 `Manager::package_info`，做成 AppHandle 固有方法方便直接调用）。
  pub fn package_info(&self) -> PackageInfo {
    <Self as Manager<R>>::package_info(self)
  }

  /// 路径解析器（同 `Manager::path`，做成固有方法）。
  pub fn path(&self) -> PathResolver<R> {
    <Self as Manager<R>>::path(self)
  }

  /// 主窗口（同 `Manager::get_window`）。
  pub fn webviews(&self) -> Vec<(String, crate::webview_impl::Webview<R>)> {
    Vec::new()
  }

  pub fn restart(&self) {
    host::mark_quitting();
    if let Some(ops) = host::window_ops() {
      ops.quit(0);
    }
  }
}

/// 替代 tauri 的 `State<'r, T>`：`Deref<Target = T>`。
pub struct State<'r, T: ?Sized> {
  inner: &'r T,
}

impl<'r, T: ?Sized> State<'r, T> {
  pub fn new(inner: &'r T) -> Self {
    Self { inner }
  }
  pub fn inner(&self) -> &'r T {
    self.inner
  }
}

impl<'r, T: ?Sized> Deref for State<'r, T> {
  type Target = T;
  fn deref(&self) -> &Self::Target {
    self.inner
  }
}

impl<'r, T: ?Sized> Clone for State<'r, T> {
  fn clone(&self) -> Self {
    *self
  }
}

impl<'r, T: ?Sized> Copy for State<'r, T> {}

/// 替代 tauri 的 `PathResolver<R>`：数据目录永远沿用 `%APPDATA%\com.commandroom.app`。
pub struct PathResolver<R: Runtime = Wry> {
  _marker: PhantomData<fn() -> R>,
}

impl<R: Runtime> PathResolver<R> {
  fn path(&self, dir: &std::path::Path) -> Result<PathBuf> {
    if dir.as_os_str().is_empty() {
      return Err(Error::Other("目录不可用".to_string()));
    }
    Ok(dir.to_path_buf())
  }
  pub fn app_data_dir(&self) -> Result<PathBuf> {
    self.path(&host::host().app_data_dir)
  }
  pub fn app_local_data_dir(&self) -> Result<PathBuf> {
    self.path(&host::host().app_local_data_dir)
  }
  pub fn app_config_dir(&self) -> Result<PathBuf> {
    self.path(&host::host().app_config_dir)
  }
  pub fn app_cache_dir(&self) -> Result<PathBuf> {
    self.path(&host::host().app_cache_dir)
  }
  pub fn app_log_dir(&self) -> Result<PathBuf> {
    self.path(&host::host().app_local_data_dir.join("logs"))
  }
  pub fn download_dir(&self) -> Result<PathBuf> {
    self.path(&host::host().download_dir)
  }
  pub fn desktop_dir(&self) -> Result<PathBuf> {
    self.path(&host::host().desktop_dir)
  }
  pub fn document_dir(&self) -> Result<PathBuf> {
    self.path(&host::host().document_dir)
  }
  pub fn home_dir(&self) -> Result<PathBuf> {
    self.path(&host::host().home_dir)
  }
  pub fn audio_dir(&self) -> Result<PathBuf> {
    self.path(&host::host().home_dir.join("Music"))
  }
  pub fn video_dir(&self) -> Result<PathBuf> {
    self.path(&host::host().home_dir.join("Videos"))
  }
  pub fn picture_dir(&self) -> Result<PathBuf> {
    self.path(&host::host().home_dir.join("Pictures"))
  }
  pub fn public_dir(&self) -> Result<PathBuf> {
    self.path(&host::host().home_dir.join("Public"))
  }
  pub fn temp_dir(&self) -> Result<PathBuf> {
    self.path(&host::host().temp_dir)
  }
  pub fn resource_dir(&self) -> Result<PathBuf> {
    self.path(&host::host().resource_dir)
  }
  pub fn template_resolver(&self) -> &Self {
    self
  }
}

/// 替代 tauri 的 `Manager<R>` trait。
pub trait Manager<R: Runtime>: Sized {
  fn get_window(&self, label: &str) -> Option<crate::win::Window<R>> {
    crate::win::main_window_by_label(label)
  }

  fn get_webview(&self, label: &str) -> Option<crate::webview_impl::Webview<R>> {
    crate::webview_impl::lookup_webview(label)
  }

  fn get_webview_window(&self, label: &str) -> Option<crate::webview_impl::WebviewWindow<R>> {
    crate::webview_impl::lookup_webview_window(label)
  }

  fn manage<T: Send + Sync + 'static>(&self, state: T) -> bool {
    host::manage_state(state)
  }

  fn state<T: Send + Sync + 'static>(&self) -> State<'_, T> {
    self
      .try_state::<T>()
      .expect("state not managed for this type; use manage() first")
  }

  fn try_state<T: Send + Sync + 'static>(&self) -> Option<State<'_, T>> {
    host::try_get_state::<T>().map(State::new)
  }

  fn path(&self) -> PathResolver<R> {
    PathResolver {
      _marker: PhantomData,
    }
  }

  fn webviews(&self) -> Vec<(String, crate::webview_impl::Webview<R>)> {
    // Slint 壳没有内嵌 WebView2，也没有任何账号内嵌 webview。
    Vec::new()
  }

  fn config(&self) -> Config {
    let h = host::host();
    Config {
      identifier: h.identifier.clone(),
      product_name: Some(h.product_name.clone()),
      version: h.version_string.clone(),
      main_binary_name: "AlanNative".to_string(),
    }
  }

  fn package_info(&self) -> PackageInfo {
    let h = host::host();
    PackageInfo {
      name: h.product_name.clone(),
      version: Version {
        major: h.version.0,
        minor: h.version.1,
        patch: h.version.2,
      },
      authors: String::new(),
      description: "Alan · AI 助手账号切换器（Slint 原生版）".to_string(),
      crate_name: "alan-slint".to_string(),
    }
  }

  fn default_window_icon(&self) -> Option<&Image> {
    crate::win::default_window_icon()
  }

  fn available_monitors(&self) -> Result<Vec<Monitor>> {
    Ok(crate::win::available_monitors())
  }

  fn tray_by_id(&self, id: &str) -> Option<crate::misc::tray::TrayIcon<R>> {
    if id == "main-tray" && host::tray_ops().is_some() {
      Some(crate::misc::tray::TrayIcon::new(id))
    } else {
      None
    }
  }

  fn handle(&self) -> &AppHandle<R> {
    // AppHandle / App 都直接复用全局宿主，这里返回起始句柄。
    crate::win::static_app_handle_ref()
  }

  fn app_handle(&self) -> &AppHandle<R> {
    crate::win::static_app_handle_ref()
  }

  fn exit(&self, exit_code: i32) {
    crate::win::static_app_handle_ref::<R>().exit(exit_code);
  }
}

impl<R: Runtime> Manager<R> for AppHandle<R> {}

#[derive(Clone, Debug)]
pub struct Monitor {
  pub name: Option<String>,
  pub size: crate::types::PhysicalSize<u32>,
  pub position: crate::types::PhysicalPosition<i32>,
  pub work_area: crate::types::Rect,
  pub scale_factor: f64,
}

/// 替代 tauri 的 `Emitter<R>` trait（`emit` / `emit_to`）。
pub trait Emitter<R: Runtime> {
  fn emit<S: Serialize + Clone>(&self, event: &str, payload: S) -> Result<()> {
    emit_raw(None, event, &payload)
  }

  fn emit_to<S: Serialize + Clone>(&self, target: &str, event: &str, payload: S) -> Result<()> {
    emit_raw(Some(target.to_string()), event, &payload)
  }

  fn emit_filter<S, F>(&self, event: &str, payload: S, _filter: F) -> Result<()>
  where
    S: Serialize + Clone,
    F: Fn(&str) -> bool,
  {
    emit_raw(None, event, &payload)
  }
}

fn emit_raw<S: Serialize>(target: Option<String>, event: &str, payload: &S) -> Result<()> {
  let value = serde_json::to_value(payload)?;
  host::host().events.publish(HostEvent {
    name: event.to_string(),
    target,
    payload: value,
  });
  Ok(())
}

impl<R: Runtime> Emitter<R> for AppHandle<R> {}
