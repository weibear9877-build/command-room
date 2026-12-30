//! `tauri-plugin-dialog` 兼容外观：文件/文件夹选择与消息确认框，用 `rfd` 调原生 Win32 对话框。

use std::fmt;
use std::path::{Path, PathBuf};

use tauri::app::AppHandle;
use tauri::types::{Runtime, Wry};
use tauri::win::Window;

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

#[derive(Clone, Debug)]
pub struct FilePath {
  path: PathBuf,
}

impl FilePath {
  pub fn as_path(&self) -> &Path {
    &self.path
  }
  pub fn into_path(self) -> Result<PathBuf> {
    Ok(self.path)
  }
  pub fn simplified(self) -> PathBuf {
    self.path
  }
}

impl From<PathBuf> for FilePath {
  fn from(path: PathBuf) -> Self {
    Self { path }
  }
}

impl From<FilePath> for PathBuf {
  fn from(fp: FilePath) -> Self {
    fp.path
  }
}

impl AsRef<Path> for FilePath {
  fn as_ref(&self) -> &Path {
    &self.path
  }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageDialogKind {
  Info,
  Warning,
  Error,
}

#[derive(Clone, Debug)]
pub enum MessageDialogButtons {
  Ok,
  OkCancel,
  YesNo,
  OkCustom(String),
  OkCancelCustom(String, String),
  YesNoCancel(String, String, String),
}

pub struct MessageDialogBuilder<R: Runtime> {
  title: String,
  message: String,
  kind: MessageDialogKind,
  buttons: MessageDialogButtons,
  _marker: std::marker::PhantomData<fn() -> R>,
}

impl<R: Runtime> MessageDialogBuilder<R> {
  pub fn title(mut self, title: impl Into<String>) -> Self {
    self.title = title.into();
    self
  }
  pub fn kind(mut self, kind: MessageDialogKind) -> Self {
    self.kind = kind;
    self
  }
  pub fn buttons(mut self, buttons: MessageDialogButtons) -> Self {
    self.buttons = buttons;
    self
  }
  pub fn parent(self, _window: &Window<R>) -> Self {
    self
  }

  fn run(self) -> bool {
    let level = match self.kind {
      MessageDialogKind::Info => rfd::MessageLevel::Info,
      MessageDialogKind::Warning => rfd::MessageLevel::Warning,
      MessageDialogKind::Error => rfd::MessageLevel::Error,
    };
    let mut dialog = rfd::MessageDialog::new()
      .set_title(&self.title)
      .set_description(&self.message)
      .set_level(level);
    let ok_label = match &self.buttons {
      MessageDialogButtons::Ok => {
        dialog = dialog.set_buttons(rfd::MessageButtons::Ok);
        None
      }
      MessageDialogButtons::OkCancel => {
        dialog = dialog.set_buttons(rfd::MessageButtons::OkCancel);
        None
      }
      MessageDialogButtons::YesNo => {
        dialog = dialog.set_buttons(rfd::MessageButtons::YesNo);
        None
      }
      MessageDialogButtons::OkCustom(ok) => {
        dialog = dialog.set_buttons(rfd::MessageButtons::OkCustom(ok.clone()));
        Some(ok.clone())
      }
      MessageDialogButtons::OkCancelCustom(ok, cancel) => {
        dialog = dialog.set_buttons(rfd::MessageButtons::OkCancelCustom(
          ok.clone(),
          cancel.clone(),
        ));
        Some(ok.clone())
      }
      MessageDialogButtons::YesNoCancel(yes, no, _cancel) => {
        dialog = dialog.set_buttons(rfd::MessageButtons::YesNoCancelCustom(
          yes.clone(),
          no.clone(),
          "取消".to_string(),
        ));
        Some(yes.clone())
      }
    };
    match dialog.show() {
      rfd::MessageDialogResult::Ok | rfd::MessageDialogResult::Yes => true,
      rfd::MessageDialogResult::Custom(text) => ok_label.as_deref() == Some(text.as_str()),
      _ => false,
    }
  }

  pub fn show<F: FnOnce(bool) + Send + 'static>(self, f: F) {
    tokio::task::spawn_blocking(move || {
      let ok = self.run();
      f(ok);
    });
  }

  pub fn blocking_show(self) -> bool {
    self.run()
  }
}

pub struct FileDialogBuilder<R: Runtime> {
  directory: Option<PathBuf>,
  filters: Vec<(String, Vec<String>)>,
  _marker: std::marker::PhantomData<fn() -> R>,
}

impl<R: Runtime> FileDialogBuilder<R> {
  pub fn set_parent(self, _window: &Window<R>) -> Self {
    self
  }
  pub fn set_directory(mut self, directory: impl Into<PathBuf>) -> Self {
    self.directory = Some(directory.into());
    self
  }
  pub fn set_file_name(self, _name: impl Into<String>) -> Self {
    self
  }
  pub fn add_filter(mut self, name: impl Into<String>, extensions: &[&str]) -> Self {
    self.filters.push((
      name.into(),
      extensions.iter().map(|e| e.to_string()).collect(),
    ));
    self
  }

  fn base(&self) -> rfd::FileDialog {
    let mut dialog = rfd::FileDialog::new();
    if let Some(dir) = &self.directory {
      dialog = dialog.set_directory(dir);
    }
    for (name, exts) in &self.filters {
      let refs: Vec<&str> = exts.iter().map(|s| s.as_str()).collect();
      dialog = dialog.add_filter(name, &refs);
    }
    dialog
  }

  fn base_async(&self) -> rfd::AsyncFileDialog {
    let mut dialog = rfd::AsyncFileDialog::new();
    if let Some(dir) = &self.directory {
      dialog = dialog.set_directory(dir);
    }
    for (name, exts) in &self.filters {
      let refs: Vec<&str> = exts.iter().map(|s| s.as_str()).collect();
      dialog = dialog.add_filter(name, &refs);
    }
    dialog
  }

  pub fn pick_folder<F: FnOnce(Option<FilePath>) + Send + 'static>(self, f: F) {
    let dialog = self.base();
    tokio::task::spawn_blocking(move || {
      let picked = dialog.pick_folder().map(FilePath::from);
      f(picked);
    });
  }

  pub fn pick_folders<F: FnOnce(Option<Vec<FilePath>>) + Send + 'static>(self, f: F) {
    let dialog = self.base();
    tokio::task::spawn_blocking(move || {
      let picked = dialog
        .pick_folders()
        .map(|list| list.into_iter().map(FilePath::from).collect());
      f(picked);
    });
  }

  pub fn pick_file<F: FnOnce(Option<FilePath>) + Send + 'static>(self, f: F) {
    let dialog = self.base();
    tokio::task::spawn_blocking(move || {
      let picked = dialog.pick_file().map(FilePath::from);
      f(picked);
    });
  }

  pub fn pick_files<F: FnOnce(Option<Vec<FilePath>>) + Send + 'static>(self, f: F) {
    let dialog = self.base();
    tokio::task::spawn_blocking(move || {
      let picked = dialog
        .pick_files()
        .map(|list| list.into_iter().map(FilePath::from).collect());
      f(picked);
    });
  }

  pub fn save_file<F: FnOnce(Option<FilePath>) + Send + 'static>(self, f: F) {
    let dialog = self.base();
    tokio::task::spawn_blocking(move || {
      let picked = dialog.save_file().map(FilePath::from);
      f(picked);
    });
  }

  pub fn blocking_pick_folder(self) -> Option<FilePath> {
    self.base().pick_folder().map(FilePath::from)
  }

  pub fn blocking_pick_file(self) -> Option<FilePath> {
    self.base().pick_file().map(FilePath::from)
  }

  pub fn blocking_pick_files(self) -> Option<Vec<FilePath>> {
    self
      .base()
      .pick_files()
      .map(|list| list.into_iter().map(FilePath::from).collect())
  }

  pub fn blocking_save_file(self) -> Option<FilePath> {
    self.base().save_file().map(FilePath::from)
  }

  #[allow(dead_code)]
  fn _async_touch(&self) {
    let _ = self.base_async();
  }
}

pub struct Dialog<R: Runtime> {
  _marker: std::marker::PhantomData<fn() -> R>,
}

impl<R: Runtime> Dialog<R> {
  pub fn file(self) -> FileDialogBuilder<R> {
    FileDialogBuilder {
      directory: None,
      filters: Vec::new(),
      _marker: std::marker::PhantomData,
    }
  }

  pub fn message(self, message: impl Into<String>) -> MessageDialogBuilder<R> {
    MessageDialogBuilder {
      title: String::new(),
      message: message.into(),
      kind: MessageDialogKind::Info,
      buttons: MessageDialogButtons::Ok,
      _marker: std::marker::PhantomData,
    }
  }
}

pub trait DialogExt<R: Runtime = Wry> {
  fn dialog(&self) -> Dialog<R>;
}

impl<R: Runtime> DialogExt<R> for AppHandle<R> {
  fn dialog(&self) -> Dialog<R> {
    Dialog {
      _marker: std::marker::PhantomData,
    }
  }
}

/// 旧版 `builder.plugin(tauri_plugin_dialog::init())` 的占位。
pub fn init() {}
