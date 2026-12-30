//! `tauri-plugin-notification` 兼容外观：Windows 下用 `tauri-winrt-notification` 弹 Toast，
//! 不依赖 Tauri 运行时 / WebView2。通知点击回调（on_action）在 Slint 壳里由 `ai-reply-notify`
//! 事件总线与 Slint 自身处理。

use std::fmt;
use std::sync::atomic::{AtomicI32, Ordering};

use tauri::app::AppHandle;
use tauri::types::Runtime;
pub use tauri::types::PermissionState;

#[derive(Debug)]
pub enum Error {
  Other(String),
}

impl fmt::Display for Error {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match self {
      Error::Other(msg) => write!(f, "{msg}"),
    }
  }
}

impl std::error::Error for Error {}

impl From<Error> for String {
  fn from(err: Error) -> Self {
    err.to_string()
  }
}

pub type Result<T> = std::result::Result<T, Error>;

/// 事件动作回调参数（保留与 tauri-plugin-notification 同名的读取方法）。
pub struct PerformedNotificationAction {
  action_id: String,
  notification_id: Option<i32>,
}

impl PerformedNotificationAction {
  pub fn action_id(&self) -> &str {
    &self.action_id
  }
  pub fn notification(&self) -> Option<NotificationRef> {
    self.notification_id.map(|id| NotificationRef { id })
  }
}

pub struct NotificationRef {
  id: i32,
}

impl NotificationRef {
  pub fn id(&self) -> i32 {
    self.id
  }
}

pub struct Notification<R: Runtime> {
  _marker: std::marker::PhantomData<fn() -> R>,
}

impl<R: Runtime> Notification<R> {
  pub fn permission_state(&self) -> Result<PermissionState> {
    Ok(PermissionState::Granted)
  }

  pub fn request_permission(&self) -> Result<PermissionState> {
    Ok(PermissionState::Granted)
  }

  pub fn builder(&self) -> NotificationBuilder<R> {
    NotificationBuilder {
      id: None,
      title: String::new(),
      body: String::new(),
      _marker: std::marker::PhantomData,
    }
  }

  pub fn on_action<F: Fn(PerformedNotificationAction) + Send + 'static>(
    &self,
    _handler: F,
  ) -> Result<()> {
    Ok(())
  }
}

pub struct NotificationBuilder<R: Runtime> {
  id: Option<i32>,
  title: String,
  body: String,
  _marker: std::marker::PhantomData<fn() -> R>,
}

static NEXT_NOTIFICATION_ID: AtomicI32 = AtomicI32::new(1);

impl<R: Runtime> NotificationBuilder<R> {
  pub fn id(mut self, id: i32) -> Self {
    self.id = Some(id);
    self
  }
  pub fn title(mut self, title: impl Into<String>) -> Self {
    self.title = title.into();
    self
  }
  pub fn body(mut self, body: impl Into<String>) -> Self {
    self.body = body.into();
    self
  }
  pub fn show(self) -> Result<()> {
    let _ = self
      .id
      .unwrap_or_else(|| NEXT_NOTIFICATION_ID.fetch_add(1, Ordering::SeqCst));
    show_toast(&self.title, &self.body)
  }
}

#[cfg(windows)]
fn show_toast(title: &str, body: &str) -> Result<()> {
  use tauri_winrt_notification::Toast;
  let toast = Toast::new("com.commandroom.app")
    .title(title)
    .text1(body);
  toast
    .show()
    .map_err(|err| Error::Other(format!("系统通知发送失败: {err}")))
}

#[cfg(not(windows))]
fn show_toast(_title: &str, _body: &str) -> Result<()> {
  // 非 Windows 平台在 Slint 版本里不投递系统通知（P4 再补）。
  Ok(())
}

pub trait NotificationExt<R: Runtime = tauri::Wry> {
  fn notification(&self) -> Notification<R>;
}

impl<R: Runtime> NotificationExt<R> for AppHandle<R> {
  fn notification(&self) -> Notification<R> {
    Notification {
      _marker: std::marker::PhantomData,
    }
  }
}

/// 旧版 `builder.plugin(tauri_plugin_notification::init())` 的占位（Slint 壳不调用）。
pub fn init() {}

