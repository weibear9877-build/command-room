//! 零散兼容类型：菜单 / 托盘 / ipc / utils::config / Builder / App / image。

use crate::types::{Error, Runtime, Wry};
use std::marker::PhantomData;

pub use self::tray::{TrayIcon, TrayIconEvent, MouseButton, MouseButtonState};

pub mod utils {
  pub mod config {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum BackgroundThrottlingPolicy {
      Disabled,
      Suspend,
      Throttle,
    }
  }
}

pub mod ipc {
  use crate::host;

  #[derive(Clone, Debug)]
  pub enum InvokeResponseBody {
    Json(String),
    Raw(Vec<u8>),
  }

  pub struct Channel<T = InvokeResponseBody> {
    handler: Box<dyn Fn(T) -> Result<(), String> + Send + 'static>,
  }

  impl<T: 'static> Channel<T> {
    pub fn new<F: Fn(T) -> Result<(), String> + Send + 'static>(handler: F) -> Self {
      Self {
        handler: Box::new(handler),
      }
    }
    pub fn send(&self, data: T) -> Result<(), String> {
      (self.handler)(data)
    }
  }

  impl<T> std::fmt::Debug for Channel<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
      f.write_str("Channel")
    }
  }

  #[allow(dead_code)]
  fn _host_touch() {
    let _ = host::is_ui_thread();
  }
}

pub mod image {
  pub use crate::types::Image;
}

pub mod menu {
  use crate::app::AppHandle;
  use crate::host;
  use crate::types::{Result, Runtime, Wry};

  pub struct Menu<R: Runtime = Wry> {
    _marker: std::marker::PhantomData<fn() -> R>,
  }

  impl<R: Runtime> Menu<R> {
    pub fn with_items(
      _app: &AppHandle<R>,
      _items: &[&dyn MenuItemLike<R>],
    ) -> Result<Self> {
      Ok(Self {
        _marker: std::marker::PhantomData,
      })
    }
  }

  pub trait MenuItemLike<R: Runtime> {}

  pub struct MenuItem<R: Runtime = Wry> {
    id: String,
    _marker: std::marker::PhantomData<fn() -> R>,
  }

  impl<R: Runtime> MenuItem<R> {
    pub fn with_id(
      _app: &AppHandle<R>,
      id: &str,
      text: &str,
      _enabled: bool,
      _accelerator: Option<&str>,
    ) -> Result<Self> {
      if let Some(ops) = host::tray_ops() {
        if id == "tray_toggle" {
          ops.set_toggle_text(text);
        } else if id == "tray_quit" {
          ops.set_quit_text(text);
        }
      }
      Ok(Self {
        id: id.to_string(),
        _marker: std::marker::PhantomData,
      })
    }

    pub fn id(&self) -> &str {
      &self.id
    }

    pub fn set_text(&self, text: &str) -> Result<()> {
      if let Some(ops) = host::tray_ops() {
        if self.id == "tray_toggle" {
          ops.set_toggle_text(text);
        } else if self.id == "tray_quit" {
          ops.set_quit_text(text);
        }
      }
      Ok(())
    }
  }

  impl<R: Runtime> MenuItemLike<R> for MenuItem<R> {}

  pub struct PredefinedMenuItem<R: Runtime = Wry> {
    _marker: std::marker::PhantomData<fn() -> R>,
  }

  impl<R: Runtime> PredefinedMenuItem<R> {
    pub fn separator(_app: &AppHandle<R>) -> Result<Self> {
      Ok(Self {
        _marker: std::marker::PhantomData,
      })
    }
  }

  impl<R: Runtime> MenuItemLike<R> for PredefinedMenuItem<R> {}
}

pub mod tray {
  use crate::host;
  use crate::types::{Result, Runtime, Wry};

  #[derive(Clone, Copy, Debug, PartialEq, Eq)]
  pub enum MouseButton {
    Left,
    Right,
    Middle,
  }

  #[derive(Clone, Copy, Debug, PartialEq, Eq)]
  pub enum MouseButtonState {
    Up,
    Down,
  }

  pub enum TrayIconEvent {
    Click {
      button: MouseButton,
      button_state: MouseButtonState,
      position: crate::types::PhysicalPosition<f64>,
      rect: crate::types::Rect,
    },
    DoubleClick {
      button: MouseButton,
    },
    Enter,
    Move,
    Leave,
  }

  pub struct TrayIcon<R: Runtime = Wry> {
    pub(crate) _id: String,
    pub(crate) _marker: std::marker::PhantomData<fn() -> R>,
  }

  impl<R: Runtime> TrayIcon<R> {
    pub(crate) fn new(id: &str) -> Self {
      Self {
        _id: id.to_string(),
        _marker: std::marker::PhantomData,
      }
    }
    pub fn set_tooltip(&self, tooltip: Option<&str>) -> Result<()> {
      if let Some(ops) = host::tray_ops() {
        ops.set_tooltip(tooltip);
      }
      Ok(())
    }
    pub fn id(&self) -> &str {
      &self._id
    }
  }
}

/// 替代 `tauri::Builder<R>`（Slint 壳不用 tauri 的 Builder；仅为 `extensions::register_plugins` 等签名保留）。
pub struct Builder<R: Runtime = Wry> {
  _marker: PhantomData<fn() -> R>,
}

impl<R: Runtime> Builder<R> {
  pub fn default() -> Self {
    Self {
      _marker: PhantomData,
    }
  }
}

/// 替代 `tauri::App<R>`（只保留 `handle()`）。
pub struct App<R: Runtime = Wry> {
  _marker: PhantomData<fn() -> R>,
}

impl<R: Runtime> App<R> {
  pub fn handle(&self) -> &crate::app::AppHandle<R> {
    crate::win::static_app_handle_ref()
  }
}

/// `tauri::generate_context!()` 占位：仅被旧版 `run()` 使用（Slint 壳的 lib.rs 已重写 run）。
#[macro_export]
macro_rules! generate_context {
  ($($tt:tt)*) => {
    ()
  };
}

/// `tauri::generate_handler![...]` 占位：Slint 壳的命令分发表在 `alan-core::dispatch`。
#[macro_export]
macro_rules! generate_handler {
  ($($cmd:path),* $(,)?) => {
    ()
  };
}

/// `#[tauri::mobile_entry_point]` 占位。
pub use tauri_macros::command as mobile_entry_point_marker;

#[allow(dead_code)]
pub(crate) fn _err_touch(e: Error) -> String {
  e.to_string()
}
