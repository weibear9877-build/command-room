//! 内核级指纹浏览器（fingerprint-chromium）外调 + 右侧区域贴靠嵌合。
//!
//! 设计目标（Windows 桌面端）：
//! 1. 每个账号的网页不再加载进共用指纹的系统 WebView2，而是拉起本机
//!    `fingerprint-chromium`（`chrome.exe`），带：
//!      - `--user-data-dir=<账号资料目录>/fp-chromium`（独立配置目录）
//!      - `--fingerprint=<由账号 UUID 确定的整数种子>`（同一账号固定、不同账号不同）
//!      - `--proxy-server=<账号代理>`（经内置代理桥接，带鉴权的代理也能用）
//!    然后把它去边框、设 owner 为主窗口，按指挥室右侧栏 WebView2 的
//!    屏幕位置/可见性实时贴靠覆盖（主窗口拖动、缩放、切号、弹窗遮挡都会跟随）。
//! 2. 若本机没有放置 `fingerprint-chromium`，调用方（webview_lifecycle.rs）
//!    回退到「按账号 UUID 注入独立指纹的 WebView2」模式（`build_fingerprint_spoof_init_js`），
//!    绝不裸跑共用指纹的原版 WebView2。
//!
//! 说明：非 Windows 平台只提供空实现，保证其他端可以正常编译。

/// 指纹内核（fingerprint-chromium）状态，供前端按钮展示与提示。
#[derive(Clone, serde::Serialize)]
pub struct FpKernelStatus {
  pub installed: bool,
  /// 已找到的 chrome.exe 完整路径（未安装时为 None）。
  pub path: Option<String>,
  /// 内核所在目录或建议安装目录。
  pub dir: Option<String>,
  /// 当前平台是否支持内核级指纹浏览器（仅 Windows 桌面端）。
  pub supported: bool,
}

#[cfg(not(windows))]
mod stub {
  use std::path::{Path, PathBuf};

  pub fn resolve_chrome(_profile_dir: &Path) -> Option<PathBuf> {
    None
  }
  pub fn seed_for_uuid(_uuid: &str) -> u32 {
    0
  }
  pub fn is_external(_uuid: &str) -> bool {
    false
  }
  pub fn note_view_state(_uuid: &str, _visible: bool, _rect: Option<(i32, i32, i32, i32)>) {}
  pub fn update_auto_approve(_enabled: bool) {}
  pub fn close_account(_uuid: &str) {}
  pub fn close_all() {}
  pub fn should_show_fp_active_notice() -> bool {
    false
  }
  pub fn should_show_webview_fallback_notice() -> bool {
    false
  }
  pub fn check_kernel_status() -> crate::fp_browser::FpKernelStatus {
    crate::fp_browser::FpKernelStatus {
      installed: false,
      path: None,
      dir: None,
      supported: false,
    }
  }
  pub async fn install_kernel() -> Result<crate::fp_browser::FpKernelStatus, String> {
    Err("仅 Windows 支持安装 fingerprint-chromium 指纹内核".to_string())
  }
}

#[cfg(not(windows))]
pub use stub::*;

#[cfg(not(windows))]
#[allow(dead_code)]
pub async fn launch_account_page(
  _app: &tauri::AppHandle,
  _uuid: &str,
  _profile_dir: &std::path::Path,
  _proxy_url: Option<&url::Url>,
  _entry_url: &str,
  _cookies: &[crate::platform::ImportedCookieSpec],
  _chrome: &std::path::Path,
  _auto_approve: bool,
) -> Result<(), String> {
  Err("仅 Windows 支持外调 fingerprint-chromium".to_string())
}

#[cfg(windows)]
mod imp {
  use std::collections::HashMap;
  use std::ffi::c_void;
  use std::path::{Path, PathBuf};
  use std::process::{Child, Command};
  use std::sync::atomic::{AtomicBool, Ordering};
  use std::sync::{Mutex, OnceLock};
  use std::time::Duration;

  use tauri::{AppHandle, Manager};

  use crate::platform::ImportedCookieSpec;

  // ---------- Win32 原始 FFI（user32，避免额外依赖） ----------
  #[repr(C)]
  struct Point {
    x: i32,
    y: i32,
  }
  type Hwnd = *mut c_void;
  type Bool = i32;
  type WndEnumProc = Option<unsafe extern "system" fn(Hwnd, isize) -> Bool>;

  #[link(name = "user32")]
  extern "system" {
    fn IsWindowVisible(hwnd: Hwnd) -> Bool;
    fn IsIconic(hwnd: Hwnd) -> Bool;
    fn ShowWindow(hwnd: Hwnd, cmd: i32) -> Bool;
    fn SetWindowPos(hwnd: Hwnd, after: Hwnd, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> Bool;
    fn GetWindowLongPtrW(hwnd: Hwnd, index: i32) -> isize;
    fn SetWindowLongPtrW(hwnd: Hwnd, index: i32, value: isize) -> isize;
    fn EnumWindows(cb: WndEnumProc, lparam: isize) -> Bool;
    fn GetWindowThreadProcessId(hwnd: Hwnd, pid: *mut u32) -> u32;
    fn GetClassNameW(hwnd: Hwnd, buf: *mut u16, max: i32) -> i32;
    fn ClientToScreen(hwnd: Hwnd, pt: *mut Point) -> Bool;
  }

  const GWL_STYLE: i32 = -16;
  const GWLP_HWNDPARENT: i32 = -8;
  const WS_CAPTION: isize = 0x00C0_0000;
  const WS_THICKFRAME: isize = 0x0004_0000;
  const WS_MINIMIZEBOX: isize = 0x0002_0000;
  const WS_MAXIMIZEBOX: isize = 0x0001_0000;
  const WS_SYSMENU: isize = 0x0008_0000;
  const SW_HIDE: i32 = 0;
  const SW_SHOWNOACTIVATE: i32 = 4;
  const SWP_NOSIZE: u32 = 0x0001;
  const SWP_NOMOVE: u32 = 0x0002;
  const SWP_NOZORDER: u32 = 0x0004;
  const SWP_NOACTIVATE: u32 = 0x0010;
  const SWP_FRAMECHANGED: u32 = 0x0020;
  const SWP_SHOWWINDOW: u32 = 0x0040;

  #[derive(Clone, Copy, Default)]
  struct ViewState {
    visible: bool,
    rect: Option<(i32, i32, i32, i32)>,
  }

  struct AccountInstance {
    child: Child,
    pid: u32,
    hwnd: isize,
    owner_set: bool,
    framed: bool,
    shown: bool,
    view: ViewState,
    /// 该账号指纹浏览器的 CDP 调试端口（用于同步自动审批开关）。
    cdp_port: u16,
    /// 主页面 targetId 与已注册的自动审批新文档脚本 identifier。
    target_id: Option<String>,
    script_id: Option<String>,
  }

  struct SharedState {
    main_hwnd: isize,
    accounts: HashMap<String, AccountInstance>,
    poller_started: bool,
    /// 指挥室当前的“自动审批”开关，启动新页面与运行中页面都以此为准。
    auto_approve_enabled: bool,
  }

  static STATE: OnceLock<Mutex<SharedState>> = OnceLock::new();
  static ACTIVE_NOTICE_SHOWN: AtomicBool = AtomicBool::new(false);
  static FALLBACK_NOTICE_SHOWN: AtomicBool = AtomicBool::new(false);

  fn state() -> &'static Mutex<SharedState> {
    STATE.get_or_init(|| {
      Mutex::new(SharedState {
        main_hwnd: 0,
        accounts: HashMap::new(),
        poller_started: false,
        auto_approve_enabled: false,
      })
    })
  }

  fn lock_state() -> std::sync::MutexGuard<'static, SharedState> {
    state().lock().unwrap_or_else(|e| e.into_inner())
  }

  // ---------- 浏览器路径 / 种子 ----------

  /// 查找本机 `fingerprint-chromium` 的 chrome.exe：
  /// 1. 环境变量 `DIEHAO_FP_CHROMIUM`（可直接指向 chrome.exe）
  /// 2. 指挥室程序目录：`fingerprint-chromium\chrome.exe`、`chrome.exe`
  /// 3. 账号数据目录：`<app_data>\fingerprint-chromium\chrome.exe`、`<app_data>\chrome.exe`
  /// 4. `%LOCALAPPDATA%\fingerprint-chromium\chrome.exe`
  /// 5. `C:\Program Files\fingerprint-chromium\chrome.exe`、`C:\fingerprint-chromium\chrome.exe`
  pub fn resolve_chrome(profile_dir: &Path) -> Option<PathBuf> {
    if let Ok(raw) = std::env::var("DIEHAO_FP_CHROMIUM") {
      let p = PathBuf::from(raw.trim().trim_matches('"'));
      if p.is_file() {
        return Some(p);
      }
    }
    let mut cands: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
      if let Some(dir) = exe.parent() {
        cands.push(dir.join("fingerprint-chromium").join("chrome.exe"));
        cands.push(dir.join("fingerprint-chromium").join("fingerprint-chromium.exe"));
        cands.push(dir.join("chrome.exe"));
        cands.push(dir.join("fingerprint-chromium.exe"));
      }
    }
    // profile_dir = <app_data>/profiles/<uuid> → app_data = parent().parent()
    if let Some(app_data) = profile_dir.parent().and_then(|p| p.parent()) {
      cands.push(app_data.join("fingerprint-chromium").join("chrome.exe"));
      cands.push(app_data.join("chrome.exe"));
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
      cands.push(
        PathBuf::from(&local)
          .join("fingerprint-chromium")
          .join("chrome.exe"),
      );
    }
    cands.push(PathBuf::from(r"C:\Program Files\fingerprint-chromium\chrome.exe"));
    cands.push(PathBuf::from(r"C:\fingerprint-chromium\chrome.exe"));
    cands.into_iter().find(|p| p.is_file())
  }

  /// 由账号 UUID 确定性生成正整数指纹种子（10000 ~ 999,999,999）。
  pub fn seed_for_uuid(uuid: &str) -> u32 {
    let mut h: u32 = 2166136261;
    for b in uuid.as_bytes() {
      h ^= *b as u32;
      h = h.wrapping_mul(16777619);
    }
    // 再混一轮，避免相近 UUID 种子接近
    h ^= h >> 16;
    h = h.wrapping_mul(0x7feb_352d);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846c_a68b);
    h ^= h >> 16;
    10_000 + (h % 999_989_999)
  }

  pub fn is_external(uuid: &str) -> bool {
    lock_state().accounts.contains_key(uuid)
  }

  pub fn note_view_state(uuid: &str, visible: bool, rect: Option<(i32, i32, i32, i32)>) {
    let mut st = lock_state();
    if let Some(inst) = st.accounts.get_mut(uuid) {
      inst.view = ViewState { visible, rect };
    }
  }

  /// 指挥室界面切换“自动审批”开关时，把新状态推送到所有运行中的指纹浏览器页面：
  /// 1) 立即 Runtime.evaluate 更新 window.__maamAutoApprove 并触发一次扫描；
  /// 2) 重新注册 Page.addScriptToEvaluateOnNewDocument 的初始化脚本，
  ///    保证之后新加载/跳转的文档也使用新的开关值。
  pub fn update_auto_approve(enabled: bool) {
    let snapshot: Vec<(String, u16, Option<String>, Option<String>)> = {
      let mut st = lock_state();
      st.auto_approve_enabled = enabled;
      st
        .accounts
        .iter()
        .map(|(u, i)| (u.clone(), i.cdp_port, i.target_id.clone(), i.script_id.clone()))
        .collect()
    };
    if snapshot.is_empty() {
      return;
    }
    tauri::async_runtime::spawn(async move {
      let Ok(client) = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_millis(1200))
        .build()
      else {
        return;
      };
      for (uuid, port, target_id, old_id) in snapshot {
        if let Some((new_target, new_script)) = cdp_apply_auto_approve(
          &client,
          port,
          target_id.as_deref(),
          old_id.as_deref(),
          enabled,
        )
        .await
        {
          let mut st = lock_state();
          if let Some(inst) = st.accounts.get_mut(&uuid) {
            inst.target_id = Some(new_target);
            if let Some(sid) = new_script {
              inst.script_id = Some(sid);
            }
          }
        }
      }
    });
  }

  fn auto_approve_sync_js(enabled: bool) -> String {
    format!(
      "(() => {{ try {{ window.__maamAutoApprove = {}; if (typeof window.__maamSyncAutoApproveWatcher === 'function') window.__maamSyncAutoApproveWatcher(); if (window.__maamAutoApprove && typeof window.__maamScanAutoApprove === 'function') window.__maamScanAutoApprove(); }} catch (_) {{}} }})()",
      if enabled { "true" } else { "false" }
    )
  }

  pub fn close_account(uuid: &str) {
    let mut st = lock_state();
    if let Some(mut inst) = st.accounts.remove(uuid) {
      if inst.hwnd != 0 && inst.shown {
        unsafe {
          ShowWindow(inst.hwnd as Hwnd, SW_HIDE);
        }
      }
      let _ = inst.child.kill();
      let _ = inst.child.wait();
    }
  }

  pub fn close_all() {
    let mut st = lock_state();
    for (_, mut inst) in st.accounts.drain() {
      let _ = inst.child.kill();
      let _ = inst.child.wait();
    }
  }

  pub fn should_show_fp_active_notice() -> bool {
    !ACTIVE_NOTICE_SHOWN.swap(true, Ordering::SeqCst)
  }

  pub fn should_show_webview_fallback_notice() -> bool {
    !FALLBACK_NOTICE_SHOWN.swap(true, Ordering::SeqCst)
  }

  // ---------- 指纹内核检测 / 一键下载安装 ----------

  fn kernel_install_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
      if !local.trim().is_empty() {
        return PathBuf::from(local).join("fingerprint-chromium");
      }
    }
    std::env::current_exe()
      .ok()
      .and_then(|p| p.parent().map(|d| d.join("fingerprint-chromium")))
      .unwrap_or_else(|| PathBuf::from("fingerprint-chromium"))
  }

  pub fn check_kernel_status() -> crate::fp_browser::FpKernelStatus {
    let found = resolve_chrome(Path::new(""));
    let dir = found
      .as_ref()
      .and_then(|p| p.parent().map(|d| d.to_string_lossy().to_string()))
      .or_else(|| Some(kernel_install_dir().to_string_lossy().to_string()));
    crate::fp_browser::FpKernelStatus {
      installed: found.is_some(),
      path: found.map(|p| p.to_string_lossy().to_string()),
      dir,
      supported: true,
    }
  }

  fn find_chrome_exe_recursive(dir: &Path, depth: usize) -> Option<PathBuf> {
    if depth > 4 || !dir.is_dir() {
      return None;
    }
    let direct = dir.join("chrome.exe");
    if direct.is_file() {
      return Some(direct);
    }
    let entries = std::fs::read_dir(dir).ok()?;
    let mut subdirs: Vec<PathBuf> = Vec::new();
    for entry in entries.flatten() {
      let path = entry.path();
      if path.is_dir() {
        subdirs.push(path);
      }
    }
    for sub in subdirs {
      if let Some(found) = find_chrome_exe_recursive(&sub, depth + 1) {
        return Some(found);
      }
    }
    None
  }

  fn move_dir_contents(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)?.flatten() {
      let from = entry.path();
      let Some(name) = from.file_name() else { continue };
      let to = dst.join(name);
      if to.exists() {
        if to.is_dir() {
          let _ = std::fs::remove_dir_all(&to);
        } else {
          let _ = std::fs::remove_file(&to);
        }
      }
      std::fs::rename(&from, &to)?;
    }
    Ok(())
  }

  const FP_RELEASE_REPO: &str = "adryfish/fingerprint-chromium";
  const FP_HTML_USER_AGENT: &str =
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

  fn is_safe_release_tag(tag: &str) -> bool {
    !tag.is_empty()
      && tag.len() <= 128
      && tag
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'+'))
  }

  /// 从 GitHub `releases/latest` 页面最终跳转地址里取版本 tag，
  /// 例如 `https://github.com/adryfish/fingerprint-chromium/releases/tag/150.0.7871.186` → `150.0.7871.186`。
  fn parse_latest_release_tag(final_url: &str) -> Option<String> {
    let parsed = url::Url::parse(final_url).ok()?;
    let segments: Vec<&str> = parsed
      .path()
      .split('/')
      .filter(|s| !s.is_empty())
      .collect();
    let tag_pos = segments.iter().position(|s| *s == "tag")?;
    let tag = *segments.get(tag_pos + 1)?;
    if is_safe_release_tag(tag) {
      Some(tag.to_string())
    } else {
      None
    }
  }

  /// 从 `releases/expanded_assets/<tag>` 的 HTML 里提取 `releases/download/...` 资产链接。
  /// 不依赖 `api.github.com` 匿名 REST 接口（共享出口 IP 下每小时 60 次极易触发 HTTP 403 限流）。
  fn parse_release_asset_links(html: &str) -> Vec<String> {
    let mut links: Vec<String> = Vec::new();
    let mut rest = html;
    while let Some(pos) = rest.find("href=") {
      rest = &rest[pos + "href=".len()..];
      let Some(quote) = rest.chars().next() else {
        break;
      };
      if quote != '"' && quote != '\'' {
        continue;
      }
      let after = &rest[1..];
      let Some(end) = after.find(quote) else {
        break;
      };
      let raw = &after[..end];
      rest = &after[end + 1..];
      let href = raw.replace("&amp;", "&");
      let path = if let Some(rest_path) = href.strip_prefix("https://github.com/") {
        rest_path
      } else if let Some(rest_path) = href.strip_prefix('/') {
        rest_path
      } else {
        continue;
      };
      let prefix = format!("{FP_RELEASE_REPO}/releases/download/");
      if path.starts_with(&prefix) {
        let full = format!("https://github.com/{path}");
        if !links.iter().any(|u| u == &full) {
          links.push(full);
        }
      }
    }
    links
  }

  /// 在资产链接里选出 Windows x64 zip：优先 x64 / win64 / ungoogled-chromium 的 Windows zip。
  fn pick_windows_x64_zip(links: &[String]) -> Option<String> {
    let mut best: Option<(u8, bool, String)> = None;
    for url in links {
      let file_name = url
        .rsplit('/')
        .next()
        .unwrap_or("")
        .split(['?', '#'])
        .next()
        .unwrap_or("");
      let lower = file_name.to_ascii_lowercase();
      if !lower.ends_with(".zip") {
        continue;
      }
      let is_win = (lower.contains("windows") || lower.contains("win"))
        && !lower.contains("darwin")
        && !lower.contains("mac")
        && !lower.contains("linux");
      if !is_win {
        continue;
      }
      if lower.contains("arm64") || lower.contains("aarch64") || lower.contains("_arm") {
        continue;
      }
      let is_x64 = lower.contains("x64")
        || lower.contains("x86_64")
        || lower.contains("amd64")
        || lower.contains("win64");
      let is_32 = lower.contains("ia32")
        || lower.contains("win32")
        || lower.contains("_x86")
        || lower.contains("x86-");
      let score: u8 = if is_x64 {
        3
      } else if !is_32 {
        2
      } else {
        1
      };
      let is_ungoogled = lower.contains("ungoogled-chromium");
      let better = match &best {
        None => true,
        Some((best_score, best_ungoogled, _)) => {
          score > *best_score || (score == *best_score && is_ungoogled && !*best_ungoogled)
        }
      };
      if better {
        best = Some((score, is_ungoogled, url.clone()));
      }
    }
    best.map(|(_, _, url)| url)
  }

  /// 流式下载到文件（大文件不整包读进内存），配合放大的超时避免指纹内核包下载中断。
  async fn download_file(client: &reqwest::Client, url: &str, dest: &Path) -> Result<u64, String> {
    use std::io::Write;

    let mut resp = client
      .get(url)
      .header("Accept", "*/*")
      .send()
      .await
      .map_err(|e| format!("请求下载地址失败: {e}"))?;
    if !resp.status().is_success() {
      return Err(format!("HTTP {}", resp.status().as_u16()));
    }
    let mut file = std::fs::File::create(dest).map_err(|e| format!("创建下载文件失败: {e}"))?;
    let mut total: u64 = 0;
    while let Some(chunk) = resp
      .chunk()
      .await
      .map_err(|e| format!("读取下载内容失败: {e}"))?
    {
      file
        .write_all(&chunk)
        .map_err(|e| format!("写入下载文件失败: {e}"))?;
      total += chunk.len() as u64;
    }
    file.flush().map_err(|e| format!("保存下载文件失败: {e}"))?;
    if total == 0 {
      return Err("下载内容为空".to_string());
    }
    Ok(total)
  }

  /// 一键下载安装 fingerprint-chromium（Windows x64）：
  /// 先请求普通网页 `releases/latest`（跟随 302 拿版本 tag，不走 api.github.com 匿名 API），
  /// 再请求 `releases/expanded_assets/<tag>` 解析 HTML 中的 Windows x64 zip 下载链接，
  /// 流式下载 → 解压到 `%LOCALAPPDATA%\fingerprint-chromium\`（与 `resolve_chrome` 查找路径一致）→ 校验 chrome.exe。
  pub async fn install_kernel() -> Result<crate::fp_browser::FpKernelStatus, String> {
    let existing = check_kernel_status();
    if existing.installed {
      return Ok(existing);
    }
    // 走系统/环境变量代理（reqwest 默认读取系统代理与 HTTPS_PROXY 等环境变量），总超时 20 分钟。
    let client = crate::platform::new_reqwest_client_builder()
      .user_agent(FP_HTML_USER_AGENT)
      .connect_timeout(Duration::from_secs(30))
      .timeout(Duration::from_secs(1200))
      .build()
      .map_err(|e| format!("创建下载客户端失败: {e}"))?;
    let latest_url = format!("https://github.com/{FP_RELEASE_REPO}/releases/latest");
    let resp = client
      .get(&latest_url)
      .header("Accept", "text/html,application/xhtml+xml")
      .send()
      .await
      .map_err(|e| format!("获取 fingerprint-chromium 最新版本失败: {e}"))?;
    if !resp.status().is_success() {
      return Err(format!(
        "获取 fingerprint-chromium 最新版本失败: HTTP {}",
        resp.status().as_u16()
      ));
    }
    let final_url = resp.url().to_string();
    drop(resp);
    let Some(tag) = parse_latest_release_tag(&final_url) else {
      return Err(format!(
        "解析 fingerprint-chromium 最新版本号失败: {final_url}"
      ));
    };
    let assets_url = format!(
      "https://github.com/{FP_RELEASE_REPO}/releases/expanded_assets/{tag}"
    );
    let assets_resp = client
      .get(&assets_url)
      .header("Accept", "text/html,application/xhtml+xml")
      .send()
      .await
      .map_err(|e| format!("获取 fingerprint-chromium {tag} 发布资产失败: {e}"))?;
    if !assets_resp.status().is_success() {
      return Err(format!(
        "获取 fingerprint-chromium {tag} 发布资产失败: HTTP {}",
        assets_resp.status().as_u16()
      ));
    }
    let html = assets_resp
      .text()
      .await
      .map_err(|e| format!("读取 fingerprint-chromium {tag} 发布资产页面失败: {e}"))?;
    let links = parse_release_asset_links(&html);
    let Some(download_url) = pick_windows_x64_zip(&links) else {
      return Err(format!(
        "未在 fingerprint-chromium {tag} 发布中找到 Windows x64 zip 资产"
      ));
    };
    let asset_name = download_url
      .rsplit('/')
      .next()
      .unwrap_or("fingerprint-chromium.zip")
      .to_string();
    let target_dir = kernel_install_dir();
    if let Some(parent) = target_dir.parent() {
      std::fs::create_dir_all(parent)
        .map_err(|e| format!("创建内核安装目录失败: {e}"))?;
    }
    let tmp_dir = target_dir.with_file_name(format!(
      "fingerprint-chromium-download-{}",
      std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).map_err(|e| format!("创建临时解压目录失败: {e}"))?;
    let zip_path = tmp_dir.join("fp-chromium.zip");
    let extract_dir = tmp_dir.join("extract");
    std::fs::create_dir_all(&extract_dir)
      .map_err(|e| format!("创建临时解压目录失败: {e}"))?;
    let download_result = download_file(&client, &download_url, &zip_path)
      .await
      .map_err(|e| format!("下载 {asset_name} 失败: {e}"));
    let finalize = (|| -> Result<(), String> {
      let _total = download_result?;
      let file = std::fs::File::open(&zip_path)
        .map_err(|e| format!("打开 {asset_name} 下载文件失败: {e}"))?;
      let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| format!("解析内核压缩包失败: {e}"))?;
      archive
        .extract(&extract_dir)
        .map_err(|e| format!("解压内核压缩包失败: {e}"))?;
      let some_chrome = find_chrome_exe_recursive(&extract_dir, 0)
        .ok_or_else(|| "解压完成但未找到 chrome.exe".to_string())?;
      let src_root = some_chrome
        .parent()
        .ok_or_else(|| "无法定位 chrome.exe 所在目录".to_string())?
        .to_path_buf();
      std::fs::create_dir_all(&target_dir).map_err(|e| format!("创建内核目录失败: {e}"))?;
      if src_root != extract_dir {
        move_dir_contents(&src_root, &target_dir)
          .map_err(|e| format!("移动内核文件失败: {e}"))?;
      } else {
        move_dir_contents(&extract_dir, &target_dir)
          .map_err(|e| format!("移动内核文件失败: {e}"))?;
      }
      if !target_dir.join("chrome.exe").is_file() {
        return Err("安装完成后未在目标目录找到 chrome.exe".to_string());
      }
      Ok(())
    })();
    let _ = std::fs::remove_dir_all(&tmp_dir);
    finalize?;
    let status = check_kernel_status();
    if status.installed {
      Ok(status)
    } else {
      Ok(crate::fp_browser::FpKernelStatus {
        installed: true,
        path: Some(target_dir.join("chrome.exe").to_string_lossy().to_string()),
        dir: Some(target_dir.to_string_lossy().to_string()),
        supported: true,
      })
    }
  }

  fn free_port() -> Option<u16> {
    std::net::TcpListener::bind(("127.0.0.1", 0))
      .ok()
      .and_then(|l| l.local_addr().ok())
      .map(|a| a.port())
  }

  fn fnv_hash(text: &str) -> String {
    let mut h: u64 = 1469598103934665603;
    for b in text.as_bytes() {
      h ^= *b as u64;
      h = h.wrapping_mul(1099511628211);
    }
    format!("{h:016x}")
  }

  // ---------- 窗口查找 / 贴靠 ----------

  struct FindWindowData {
    pid: u32,
    hwnd: isize,
  }

  unsafe extern "system" fn enum_windows_proc(hwnd: Hwnd, lparam: isize) -> Bool {
    let data = &mut *(lparam as *mut FindWindowData);
    let mut pid: u32 = 0;
    GetWindowThreadProcessId(hwnd, &mut pid);
    if pid != data.pid {
      return 1;
    }
    let mut buf = [0u16; 96];
    let n = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
    if n <= 0 {
      return 1;
    }
    let class = String::from_utf16_lossy(&buf[..n as usize]);
    if class == "Chrome_WidgetWin_1" && IsWindowVisible(hwnd) != 0 {
      data.hwnd = hwnd as isize;
      return 0;
    }
    1
  }

  fn find_chrome_window(pid: u32) -> isize {
    let mut data = FindWindowData { pid, hwnd: 0 };
    unsafe {
      EnumWindows(
        Some(enum_windows_proc),
        (&mut data as *mut FindWindowData) as isize,
      );
    }
    data.hwnd
  }

  fn strip_chrome_frame(hwnd: Hwnd) {
    unsafe {
      let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
      let stripped = style
        & !(WS_CAPTION | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU);
      if stripped != style {
        SetWindowLongPtrW(hwnd, GWL_STYLE, stripped);
        SetWindowPos(
          hwnd,
          std::ptr::null_mut(),
          0,
          0,
          0,
          0,
          SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
      }
    }
  }

  fn ensure_poller() {
    let mut st = lock_state();
    if st.poller_started {
      return;
    }
    st.poller_started = true;
    drop(st);
    let _ = std::thread::Builder::new()
      .name("diehao-fp-sync".to_string())
      .spawn(|| loop {
        std::thread::sleep(Duration::from_millis(120));
        let mut st = lock_state();
        if st.accounts.is_empty() {
          continue;
        }
        let main = st.main_hwnd;
        let main_ok = main != 0
          && unsafe { IsWindowVisible(main as Hwnd) != 0 && IsIconic(main as Hwnd) == 0 };
        let mut client_origin: Option<(i32, i32)> = None;
        if main_ok {
          let mut pt = Point { x: 0, y: 0 };
          if unsafe { ClientToScreen(main as Hwnd, &mut pt) } != 0 {
            client_origin = Some((pt.x, pt.y));
          }
        }
        let mut exited: Vec<String> = Vec::new();
        for (uuid, inst) in st.accounts.iter_mut() {
          if let Ok(Some(_)) = inst.child.try_wait() {
            exited.push(uuid.clone());
            continue;
          }
          if inst.hwnd == 0 {
            let found = find_chrome_window(inst.pid);
            if found != 0 {
              inst.hwnd = found;
              inst.owner_set = false;
              inst.framed = false;
              inst.shown = false;
            }
          }
          if inst.hwnd == 0 {
            continue;
          }
          let hwnd = inst.hwnd as Hwnd;
          if !inst.owner_set && main != 0 {
            unsafe {
              SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, main);
            }
            inst.owner_set = true;
          }
          let should_show = inst.view.visible && main_ok && client_origin.is_some();
          if should_show {
            if let (Some((ox, oy)), Some((rx, ry, rw, rh))) = (client_origin, inst.view.rect) {
              if rw > 1 && rh > 1 {
                if !inst.framed {
                  strip_chrome_frame(hwnd);
                  inst.framed = true;
                }
                let flags =
                  SWP_NOZORDER | SWP_NOACTIVATE | if inst.shown { 0 } else { SWP_SHOWWINDOW };
                unsafe {
                  SetWindowPos(hwnd, std::ptr::null_mut(), ox + rx, oy + ry, rw, rh, flags);
                }
                if !inst.shown {
                  unsafe {
                    ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                  }
                  inst.shown = true;
                }
                continue;
              }
            }
          }
          if inst.shown {
            unsafe {
              ShowWindow(hwnd, SW_HIDE);
            }
            inst.shown = false;
          }
        }
        for uuid in exited {
          if let Some(mut inst) = st.accounts.remove(&uuid) {
            let _ = inst.child.kill();
          }
        }
      });
  }

  // ---------- CDP 注入 Cookie 并导航 ----------

  fn cookie_to_cdp(spec: &ImportedCookieSpec) -> Option<serde_json::Value> {
    let domain = spec.domain.trim();
    if spec.name.trim().is_empty() || domain.is_empty() {
      return None;
    }
    let mut obj = serde_json::Map::new();
    obj.insert("name".into(), serde_json::Value::String(spec.name.clone()));
    obj.insert("value".into(), serde_json::Value::String(spec.value.clone()));
    obj.insert("domain".into(), serde_json::Value::String(domain.to_string()));
    let path = if spec.path.trim().is_empty() { "/" } else { spec.path.as_str() };
    obj.insert("path".into(), serde_json::Value::String(path.to_string()));
    obj.insert("secure".into(), serde_json::Value::Bool(spec.secure));
    obj.insert("httpOnly".into(), serde_json::Value::Bool(spec.http_only));
    if let Some(ss) = spec.same_site.as_deref() {
      let mapped = match ss {
        "lax" => Some("Lax"),
        "strict" => Some("Strict"),
        "none" => Some("None"),
        _ => None,
      };
      if let Some(mapped) = mapped {
        obj.insert("sameSite".into(), serde_json::Value::String(mapped.to_string()));
      }
    }
    if let Some(max_age) = spec.max_age_secs {
      let now = (crate::storage::now_ms() / 1000) as i64;
      obj.insert(
        "expires".into(),
        serde_json::Value::from((now + max_age.clamp(60, 365 * 86_400)) as f64),
      );
    }
    Some(serde_json::Value::Object(obj))
  }

  type LocalWs = tokio_tungstenite::WebSocketStream<
    tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
  >;

  async fn cdp_call(
    ws: &mut LocalWs,
    id: i64,
    method: &str,
    params: serde_json::Value,
  ) -> Result<serde_json::Value, String> {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;

    let payload = serde_json::json!({ "id": id, "method": method, "params": params });
    ws.send(Message::Text(payload.to_string().into()))
      .await
      .map_err(|e| format!("CDP 发送失败: {e}"))?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    loop {
      let next = tokio::time::timeout_at(deadline, ws.next())
        .await
        .map_err(|_| "CDP 响应超时".to_string())?
        .ok_or_else(|| "CDP 连接已关闭".to_string())?
        .map_err(|e| format!("CDP 接收失败: {e}"))?;
      if let Message::Text(text) = next {
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(text.as_str()) {
          if val.get("id").and_then(|v| v.as_i64()) == Some(id) {
            if let Some(err) = val.get("error") {
              return Err(format!("CDP 错误({method}): {err}"));
            }
            return Ok(val.get("result").cloned().unwrap_or(serde_json::Value::Null));
          }
        }
      }
    }
  }

  async fn cdp_pick_page(
    client: &reqwest::Client,
    port: u16,
    preferred_target: Option<&str>,
  ) -> Option<(String, String)> {
    let list_url = format!("http://127.0.0.1:{port}/json/list");
    let resp = client.get(&list_url).send().await.ok()?;
    let val = resp.json::<serde_json::Value>().await.ok()?;
    let arr = val.as_array()?;
    let mut chosen: Option<(String, String)> = None;
    for item in arr {
      if item.get("type").and_then(|v| v.as_str()) != Some("page") {
        continue;
      }
      let id = item
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
      let Some(ws) = item.get("webSocketDebuggerUrl").and_then(|v| v.as_str()) else {
        continue;
      };
      if preferred_target == Some(id.as_str()) {
        return Some((id, ws.to_string()));
      }
      if chosen.is_none() {
        chosen = Some((id, ws.to_string()));
      }
    }
    chosen
  }

  /// 对运行中的指纹浏览器页面更新自动审批开关：替换新文档注入脚本并立即生效。
  async fn cdp_apply_auto_approve(
    client: &reqwest::Client,
    port: u16,
    preferred_target: Option<&str>,
    old_script_id: Option<&str>,
    enabled: bool,
  ) -> Option<(String, Option<String>)> {
    let (target_id, ws_url) = cdp_pick_page(client, port, preferred_target).await?;
    let (mut ws, _) = tokio_tungstenite::connect_async(ws_url.as_str())
      .await
      .ok()?;
    let _ = cdp_call(&mut ws, 1, "Page.enable", serde_json::json!({})).await;
    if let Some(old) = old_script_id {
      let _ = cdp_call(
        &mut ws,
        2,
        "Page.removeScriptToEvaluateOnNewDocument",
        serde_json::json!({ "identifier": old }),
      )
      .await;
    }
    let init_js = crate::session_manager::build_fp_auto_approve_init_script(enabled);
    let script_id = match cdp_call(
      &mut ws,
      3,
      "Page.addScriptToEvaluateOnNewDocument",
      serde_json::json!({ "source": init_js }),
    )
    .await
    {
      Ok(res) => res
        .get("identifier")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string()),
      Err(_) => None,
    };
    let sync_js = auto_approve_sync_js(enabled);
    let _ = cdp_call(
      &mut ws,
      4,
      "Runtime.evaluate",
      serde_json::json!({ "expression": sync_js, "returnByValue": false }),
    )
    .await;
    let _ = ws.close(None).await;
    Some((target_id, script_id))
  }

  async fn cdp_bootstrap(
    port: u16,
    entry_url: &str,
    cookie_values: Vec<serde_json::Value>,
    profile_dir: &Path,
    marker_value: Option<String>,
    uuid: &str,
  ) {
    let Ok(client) = reqwest::Client::builder()
      .no_proxy()
      .timeout(Duration::from_millis(1200))
      .build()
    else {
      return;
    };
    let list_url = format!("http://127.0.0.1:{port}/json/list");
    let mut ws_url: Option<String> = None;
    let mut page_target_id: Option<String> = None;
    for _ in 0..80 {
      if let Ok(resp) = client.get(&list_url).send().await {
        if let Ok(val) = resp.json::<serde_json::Value>().await {
          if let Some(arr) = val.as_array() {
            for item in arr {
              if item.get("type").and_then(|v| v.as_str()) == Some("page") {
                if let Some(u) = item.get("webSocketDebuggerUrl").and_then(|v| v.as_str()) {
                  ws_url = Some(u.to_string());
                  page_target_id = item
                    .get("id")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                  break;
                }
              }
            }
          }
        }
      }
      if ws_url.is_some() {
        break;
      }
      tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let Some(ws_url) = ws_url else {
      return;
    };
    let target_id_for_ws = page_target_id;
    let Ok((mut ws, _)) = tokio_tungstenite::connect_async(ws_url.as_str()).await else {
      return;
    };
    let target_id: Option<String> = target_id_for_ws.clone();
    let _ = cdp_call(&mut ws, 1, "Network.enable", serde_json::json!({})).await;
    let mut injected = cookie_values.is_empty();
    if !cookie_values.is_empty() {
      match cdp_call(
        &mut ws,
        2,
        "Network.setCookies",
        serde_json::json!({ "cookies": cookie_values.clone() }),
      )
      .await
      {
        Ok(_) => injected = true,
        Err(_) => {
          // 逐条降级写入，避免个别非法 Cookie 导致整批失败
          let mut id = 20;
          let mut ok_any = false;
          for value in cookie_values {
            if cdp_call(
              &mut ws,
              id,
              "Network.setCookie",
              serde_json::json!({
                "name": value.get("name").cloned().unwrap_or(serde_json::Value::Null),
                "value": value.get("value").cloned().unwrap_or(serde_json::Value::Null),
                "domain": value.get("domain").cloned().unwrap_or(serde_json::Value::Null),
                "path": value.get("path").cloned().unwrap_or(serde_json::Value::String("/".into())),
                "secure": value.get("secure").cloned().unwrap_or(serde_json::Value::Bool(false)),
                "httpOnly": value.get("httpOnly").cloned().unwrap_or(serde_json::Value::Bool(false)),
                "sameSite": value.get("sameSite").cloned().unwrap_or(serde_json::Value::Null),
                "expires": value.get("expires").cloned().unwrap_or(serde_json::Value::Null),
              }),
            )
            .await
            .is_ok()
            {
              ok_any = true;
            }
            id += 1;
          }
          injected = ok_any;
        }
      }
    }
    let _ = cdp_call(&mut ws, 3, "Page.enable", serde_json::json!({})).await;
    // 自动审批：读取当前开关（以最近一次为用户准），注入每个新文档，并让当前首屏立即生效。
    let auto_approve_now = lock_state().auto_approve_enabled;
    let init_js = crate::session_manager::build_fp_auto_approve_init_script(auto_approve_now);
    let script_id = match cdp_call(
      &mut ws,
      4,
      "Page.addScriptToEvaluateOnNewDocument",
      serde_json::json!({ "source": init_js.clone() }),
    )
    .await
    {
      Ok(res) => res
        .get("identifier")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string()),
      Err(_) => None,
    };
    let _ = cdp_call(
      &mut ws,
      5,
      "Runtime.evaluate",
      serde_json::json!({ "expression": init_js, "returnByValue": false }),
    )
    .await;
    if let Some(sid) = script_id.clone() {
      let mut st = lock_state();
      if let Some(inst) = st.accounts.get_mut(uuid) {
        inst.target_id = target_id.clone();
        inst.script_id = Some(sid);
      }
    }
    let _ = cdp_call(
      &mut ws,
      6,
      "Page.navigate",
      serde_json::json!({ "url": entry_url }),
    )
    .await;
    let _ = ws.close(None).await;
    if injected {
      if let Some(marker) = marker_value {
        let path = profile_dir.join(".diehao_cookie_sync");
        let _ = std::fs::write(path, marker);
      }
    }
  }

  // ---------- 拉起与登记 ----------

  pub async fn launch_account_page(
    app: &AppHandle,
    uuid: &str,
    profile_dir: &Path,
    proxy_url: Option<&url::Url>,
    entry_url: &str,
    cookies: &[ImportedCookieSpec],
    chrome: &Path,
    auto_approve: bool,
  ) -> Result<(), String> {
    let fp_profile = profile_dir.join("fp-chromium");
    std::fs::create_dir_all(&fp_profile)
      .map_err(|e| format!("创建 fingerprint-chromium 独立资料目录失败: {e}"))?;
    let port = free_port().ok_or_else(|| "无法分配本地调试端口".to_string())?;
    let seed = seed_for_uuid(uuid);

    // 同一账号如已有旧的指纹浏览器进程，先结束再以最新资料重启
    close_account(uuid);

    let mut cmd = Command::new(chrome);
    cmd.arg(format!("--user-data-dir={}", fp_profile.display()));
    cmd.arg(format!("--fingerprint={seed}"));
    cmd.arg("--fingerprint-platform=windows");
    cmd.arg(format!("--remote-debugging-port={port}"));
    cmd.arg("--remote-allow-origins=*");
    cmd.arg("--no-first-run");
    cmd.arg("--no-default-browser-check");
    cmd.arg("--disable-sync");
    cmd.arg("--hide-crash-restore-bubble");
    cmd.arg("--disable-blink-features=AutomationControlled");
    cmd.arg("--window-size=1280,860");
    cmd.arg("--window-position=-30000,-30000");
    if let Some(proxy) = proxy_url {
      let effective = crate::proxy_bridge::resolve_local_http_proxy(proxy)
        .unwrap_or_else(|_| proxy.clone());
      let formatted = crate::platform::format_account_proxy(&effective);
      if !formatted.is_empty() {
        cmd.arg(format!("--proxy-server={formatted}"));
      }
    }
    cmd.arg("about:blank");

    let child = cmd
      .spawn()
      .map_err(|e| format!("启动 fingerprint-chromium 失败: {e}"))?;
    let pid = child.id();

    let main_hwnd = app
      .get_window("main")
      .and_then(|w| w.hwnd().ok())
      .map(|h| h.0 as isize)
      .unwrap_or(0);

    let cookie_values: Vec<serde_json::Value> = cookies.iter().filter_map(cookie_to_cdp).collect();
    let cookie_fingerprint = fnv_hash(&serde_json::to_string(&cookie_values).unwrap_or_default());
    let marker_path = fp_profile.join(".diehao_cookie_sync");
    let already_synced = std::fs::read_to_string(&marker_path)
      .ok()
      .map(|s| s.trim().to_string())
      == Some(cookie_fingerprint.clone());
    let inject_values = if already_synced { Vec::new() } else { cookie_values };
    let marker_value = if already_synced {
      None
    } else {
      Some(cookie_fingerprint)
    };

    {
      let mut st = lock_state();
      if main_hwnd != 0 {
        st.main_hwnd = main_hwnd;
      }
      st.auto_approve_enabled = auto_approve;
      st.accounts.insert(
        uuid.to_string(),
        AccountInstance {
          child,
          pid,
          hwnd: 0,
          owner_set: false,
          framed: false,
          shown: false,
          view: ViewState::default(),
          cdp_port: port,
          target_id: None,
          script_id: None,
        },
      );
    }
    ensure_poller();

    let entry_owned = entry_url.to_string();
    let profile_owned = fp_profile.clone();
    let uuid_owned = uuid.to_string();
    tauri::async_runtime::spawn(async move {
      cdp_bootstrap(
        port,
        &entry_owned,
        inject_values,
        &profile_owned,
        marker_value,
        &uuid_owned,
      )
      .await;
    });

    Ok(())
  }
}

#[cfg(windows)]
pub use imp::*;
