//! # Alan Slint 原生版 · 内部 `tauri` 兼容外观层
//!
//! 这不是 Tauri 运行时：没有 tao/wry/WebView2，不创建任何 Edge WebView2 进程，也不加载
//! `WebView2Loader.dll`。它只是把 `tauri::*` 这一层同名 API 重定向到 Slint 宿主
//! （[`host`]），让 v39.7.5 的 23 个 core 模块（615 个函数、833 处 `tauri::` 引用）
//! 原样编译，228 个命令体零改动。

pub mod async_runtime;
pub mod host;
pub mod types;
pub mod app;
pub mod win;
pub mod webview_impl;
pub mod misc;

pub use app::{AppHandle, Emitter, Manager, PathResolver, State};
pub use misc::{App, Builder};
pub use tauri_macros::command;
pub use types::*;
pub use win::Window;
pub use webview_impl::{Webview, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

/// 本原生版对外显示的版本名（用户拍板 2026-12-30：`Alan Slint V1`）。
pub const APP_VERSION: &str = "Slint V1";

pub mod window {
  pub use crate::win::{Window, WindowBuilder};
}

pub mod webview {
  pub use crate::webview_impl::{
    Cookie, DownloadEvent, NewWindowFeatures, NewWindowResponse, PageLoadEvent, PageLoadPayload,
    Webview, WebviewBuilder, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
  };
}

pub mod webview_window {
  pub use crate::webview_impl::WebviewWindow;
}

pub mod image {
  pub use crate::types::Image;
}

pub mod ipc {
  pub use crate::misc::ipc::{Channel, InvokeResponseBody};
}

pub mod utils {
  pub use crate::misc::utils::*;
}

pub mod menu {
  pub use crate::misc::menu::*;
}

pub mod tray {
  pub use crate::misc::tray::*;
}
