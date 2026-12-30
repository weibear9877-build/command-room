//! tauri 兼容层的基础类型（Error / Runtime / 几何 / 主题 / 窗口事件）。

use std::fmt;
use std::path::PathBuf;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
  /// 保留与真实 tauri 相同的形状：`tauri::Error::Runtime(tauri_runtime::Error::…)`。
  Runtime(tauri_runtime::Error),
  WindowNotFound,
  WebviewNotFound,
  FailedToReceiveMessage,
  Io(std::io::Error),
  Json(serde_json::Error),
  Other(String),
}

impl fmt::Display for Error {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    match self {
      Error::Runtime(err) => write!(f, "{err}"),
      Error::WindowNotFound => write!(f, "window not found"),
      Error::WebviewNotFound => write!(f, "webview not found"),
      Error::FailedToReceiveMessage => write!(f, "failed to receive message"),
      Error::Io(err) => write!(f, "{err}"),
      Error::Json(err) => write!(f, "{err}"),
      Error::Other(msg) => write!(f, "{msg}"),
    }
  }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
  fn from(err: std::io::Error) -> Self {
    Error::Io(err)
  }
}

impl From<serde_json::Error> for Error {
  fn from(err: serde_json::Error) -> Self {
    Error::Json(err)
  }
}

impl From<tauri_runtime::Error> for Error {
  fn from(err: tauri_runtime::Error) -> Self {
    Error::Runtime(err)
  }
}

impl From<Error> for String {
  fn from(err: Error) -> Self {
    err.to_string()
  }
}

/// 真实 tauri 的默认运行时参数；Slint 壳里仅作为类型标记。
#[derive(Clone, Copy, Debug, Default)]
pub struct Wry;

pub trait Runtime: Clone + Send + Sync + 'static {}
impl Runtime for Wry {}

// ---------------------------------------------------------------------------
// 几何类型（与 tauri 2 同名同字段）
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LogicalPosition<P> {
  pub x: P,
  pub y: P,
}

impl<P> LogicalPosition<P> {
  pub const fn new(x: P, y: P) -> Self {
    Self { x, y }
  }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PhysicalPosition<P> {
  pub x: P,
  pub y: P,
}

impl<P> PhysicalPosition<P> {
  pub const fn new(x: P, y: P) -> Self {
    Self { x, y }
  }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LogicalSize<P> {
  pub width: P,
  pub height: P,
}

impl<P> LogicalSize<P> {
  pub const fn new(width: P, height: P) -> Self {
    Self { width, height }
  }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PhysicalSize<P> {
  pub width: P,
  pub height: P,
}

impl<P> PhysicalSize<P> {
  pub const fn new(width: P, height: P) -> Self {
    Self { width, height }
  }
}

impl<P: Copy + Into<f64>> PhysicalSize<P> {
  pub fn to_logical<Q: From<f64>>(&self, scale_factor: f64) -> LogicalSize<Q> {
    LogicalSize::new(
      (self.width.into() / scale_factor).into(),
      (self.height.into() / scale_factor).into(),
    )
  }
}

/// 与 tauri 2 的 `Size` 同形：统一到物理像素的宽高。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
  pub width: u32,
  pub height: u32,
}

impl Size {
  pub const fn new(width: u32, height: u32) -> Self {
    Self { width, height }
  }
  pub fn to_logical<Q: From<f64>>(&self, scale_factor: f64) -> LogicalSize<Q> {
    LogicalSize::new(
      (self.width as f64 / scale_factor).into(),
      (self.height as f64 / scale_factor).into(),
    )
  }
}

/// 与 tauri 2 的 `Position` 同形：物理像素坐标。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Position {
  pub x: i32,
  pub y: i32,
}

impl Position {
  pub const fn new(x: i32, y: i32) -> Self {
    Self { x, y }
  }
}

fn host_scale() -> f64 {
  crate::host::window_ops()
    .map(|w| w.scale_factor())
    .filter(|s| *s > 0.0)
    .unwrap_or(1.0)
}

impl From<LogicalSize<f64>> for Size {
  fn from(size: LogicalSize<f64>) -> Self {
    let scale = host_scale();
    Size::new(
      (size.width.max(0.0) * scale).round() as u32,
      (size.height.max(0.0) * scale).round() as u32,
    )
  }
}

impl From<PhysicalSize<u32>> for Size {
  fn from(size: PhysicalSize<u32>) -> Self {
    Size::new(size.width, size.height)
  }
}

impl From<LogicalSize<u32>> for Size {
  fn from(size: LogicalSize<u32>) -> Self {
    Size::new(size.width, size.height)
  }
}

impl From<PhysicalSize<f64>> for Size {
  fn from(size: PhysicalSize<f64>) -> Self {
    Size::new(size.width.round() as u32, size.height.round() as u32)
  }
}

impl From<LogicalSize<i32>> for Size {
  fn from(size: LogicalSize<i32>) -> Self {
    Size::new(size.width.max(0) as u32, size.height.max(0) as u32)
  }
}

impl From<PhysicalSize<i32>> for Size {
  fn from(size: PhysicalSize<i32>) -> Self {
    Size::new(size.width.max(0) as u32, size.height.max(0) as u32)
  }
}

impl From<LogicalPosition<f64>> for Position {
  fn from(pos: LogicalPosition<f64>) -> Self {
    let scale = host_scale();
    Position::new((pos.x * scale).round() as i32, (pos.y * scale).round() as i32)
  }
}

impl From<PhysicalPosition<i32>> for Position {
  fn from(pos: PhysicalPosition<i32>) -> Self {
    Position::new(pos.x, pos.y)
  }
}

impl From<PhysicalPosition<f64>> for Position {
  fn from(pos: PhysicalPosition<f64>) -> Self {
    Position::new(pos.x.round() as i32, pos.y.round() as i32)
  }
}

impl From<LogicalPosition<i32>> for Position {
  fn from(pos: LogicalPosition<i32>) -> Self {
    Position::new(pos.x, pos.y)
  }
}

impl From<PhysicalPosition<u32>> for Position {
  fn from(pos: PhysicalPosition<u32>) -> Self {
    Position::new(pos.x as i32, pos.y as i32)
  }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
  pub position: Position,
  pub size: Size,
}

impl Rect {
  pub const fn new(position: Position, size: Size) -> Self {
    Self { position, size }
  }
}

// ---------------------------------------------------------------------------
// 主题 / 标题栏 / 窗口事件
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
  Light,
  Dark,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitleBarStyle {
  Visible,
  Transparent,
  Overlay,
}

/// 与 tauri 的 `WindowEvent` 同名变体（Slint 壳把真实的窗口事件翻译成它喂给 core）。
#[derive(Clone, Debug)]
pub enum WindowEvent {
  Resized(PhysicalSize<u32>),
  Moved(PhysicalPosition<i32>),
  CloseRequested { api: CloseRequestApi },
  Destroyed,
  Focused(bool),
  ScaleFactorChanged {
    scale_factor: f64,
    new_inner_size: PhysicalSize<u32>,
  },
  ThemeChanged(Theme),
  DragDrop(DragDropEvent),
  WindowDragDrop(DragDropEvent),
  WindowResized(PhysicalSize<u32>),
  WindowMoved(PhysicalPosition<i32>),
  WindowFocused(bool),
  WindowScaleFactorChanged {
    scale_factor: f64,
    new_inner_size: PhysicalSize<u32>,
  },
  WindowThemeChanged(Theme),
  WindowCloseRequested { api: CloseRequestApi },
  Tailless,
}

/// `CloseRequested` 的 `api`：Slint 壳按 core 的处理结果决定是否真的关闭。
#[derive(Debug, Default)]
pub struct CloseRequestApi {
  prevented: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Clone for CloseRequestApi {
  fn clone(&self) -> Self {
    Self {
      prevented: std::sync::Arc::clone(&self.prevented),
    }
  }
}

impl CloseRequestApi {
  pub fn new() -> Self {
    Self::default()
  }
  pub fn prevent_close(&self) {
    self.prevented.store(true, std::sync::atomic::Ordering::SeqCst);
  }
  pub fn is_prevented(&self) -> bool {
    self.prevented.load(std::sync::atomic::Ordering::SeqCst)
  }
}

#[derive(Clone, Debug, Default)]
pub struct DragDropEvent {
  pub paths: Vec<PathBuf>,
  pub position: PhysicalPosition<f64>,
}

#[derive(Clone, Debug)]
pub enum RunEvent {
  Exit,
  ExitRequested { code: Option<i32> },
  WindowEvent { label: String, event: WindowEvent },
  Ready,
  Resumed,
  MainEventsCleared,
  MenuEvent(i32),
  TrayIconEvent(TrayIconEventPayload),
  Reopen { has_visible_windows: bool },
}

#[derive(Clone, Debug)]
pub struct TrayIconEventPayload {
  pub id: String,
}

// ---------------------------------------------------------------------------
// 配置 / 包信息
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct Config {
  pub identifier: String,
  pub product_name: Option<String>,
  pub version: String,
  pub main_binary_name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
  pub major: u64,
  pub minor: u64,
  pub patch: u64,
}

impl fmt::Display for Version {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
  }
}

#[derive(Clone, Debug)]
pub struct PackageInfo {
  pub name: String,
  pub version: Version,
  pub authors: String,
  pub description: String,
  pub crate_name: String,
}

// ---------------------------------------------------------------------------
// 图像 / 图标
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct Image {
  pub rgba: Vec<u8>,
  pub width: u32,
  pub height: u32,
  pub raw_bytes: Vec<u8>,
}

impl Image {
  pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
    // 仅记录原始 PNG 字节；解码交给 UI 层（这里不解析像素）。
    Ok(Image {
      rgba: Vec::new(),
      width: 32,
      height: 32,
      raw_bytes: bytes.to_vec(),
    })
  }
  pub fn new(_rgba: &[u8], width: u32, height: u32) -> Self {
    Image {
      rgba: Vec::new(),
      width,
      height,
      raw_bytes: Vec::new(),
    }
  }
  pub fn width(&self) -> u32 {
    self.width
  }
  pub fn height(&self) -> u32 {
    self.height
  }
}

// ---------------------------------------------------------------------------
// 权限状态（notification 插件）
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermissionState {
  Granted,
  Denied,
  Prompt,
  PromptWithRationale,
}
