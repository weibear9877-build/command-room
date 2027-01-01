//! 内核级指纹浏览器（Moltskin 159 指纹内核，可执行文件 `chrome.exe`）外调 + 右侧区域贴靠嵌合。
//!
//! 设计目标（Windows 桌面端）：
//! 1. 每个账号的网页不再加载进共用指纹的系统 WebView2，而是拉起本机
//!    `Moltskin` 指纹内核（`chrome.exe`），带：
//!      - `--user-data-dir=<账号资料目录>/fp-chromium`（独立配置目录）
//!      - `--moltskin-hide-webdriver` / `--moltskin-hardware-seed` / `--moltskin-*-noise` /
//!        `--moltskin-port-scan-protection=1`（由账号 FP # 种子确定性派生，同一账号固定、不同账号不同）
//!      - `--proxy-server=<账号代理>`（经内置代理桥接，带鉴权的代理也能用）
//!      - `--force-webrtc-ip-handling-policy=disable_non_proxied_udp`（有代理时防止 WebRTC 直连泄露）
//!    然后把它去边框，用 `SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, main)` 设为「主窗口拥有的顶层窗口」
//!    （owned top-level window，不设 WS_CHILD、不调用跨进程 SetParent，保留 chrome.exe 独立键盘与
//!    中文输入法焦点），再按指挥室右侧栏 WebView2 的客户区矩形/可见性实时贴靠覆盖：
//!    v16 恢复 v14 验证过的方案：窗口外框按 `(ox+rx-inset, oy+ry-clip_top)` 定位并外扩
//!    `(rw+2*inset, rh+clip_top+inset)`，再用 `SetWindowRgn` 严格裁剪出 `(inset, clip_top)~(inset+rw, clip_top+rh)`——
//!    把 Chromium 自绘的 `- □ ×` 标题条（顶部 `clip_top = 34 逻辑 px`）与四周黑/灰描边（`inset = 6 逻辑 px`）
//!    全部裁出可见区域，使可见网页内容恰好等于前端实测的 `.wx-split-hole` / `.wx-webview-mount-hole` 矩形，
//!    既不会盖住 40px 分屏顶栏，也不会露出标题条和黑边；同时保留 `GetWindowRgnBox` 每帧核对与补裁。
//!    主窗口拖动、缩放、切号、弹窗遮挡都会跟随，且物理上无法单独拖离。
//! 2. 若本机没有放置 `fingerprint-chromium`，调用方（webview_lifecycle.rs）
//!    回退到「按账号 UUID 注入独立指纹的 WebView2」模式（`build_fingerprint_spoof_init_js`），
//!    绝不裸跑共用指纹的原版 WebView2。
//!
//! 说明：非 Windows 平台只提供空实现，保证其他端可以正常编译。

/// 本版固定使用的指纹内核版本（v26 换核）：Moltskin 159.0.8154.59（Chromium 159，Windows x64 v115 独立内核）。
/// 来源：yushui2022/Moltskin-Browser 的 `chromium-kernels` Release 资产
/// `moltskin-kernel-159.0.8154.59-windows-x64-v115.zip`（顶层 `Browser/`，安装时平铺到 `moltskin-159\`）。
/// 官方包自带 `159.0.8154.59.manifest`（SxS 程序集清单）、`chrome.dll`、`chrome_elf.dll`、`dxcompiler.dll`；
/// 不传 `--moltskin-screen-metrics`，让窗口继承宿主真实缩放比（对齐 148 的清晰度），
/// 不使用 148/Apostate 时代的 `--fingerprint=*` / `--use-angle=gl` / `--disable-spoofing=gpu` 参数。
pub const FP_KERNEL_PINNED_TAG: &str = "159.0.8154.59";
/// 界面/提示显示名（含内核品牌与版本）。
pub const FP_KERNEL_DISPLAY_NAME: &str = "Moltskin 159.0.8154.59";
/// Moltskin-Browser 官方 GitHub 仓库与 Release tag（chromium-kernels 下同时挂有 v106~v115 多个 159 内核，
/// 下载解析必须按精确资产文件名匹配，绝不模糊挑选）。
pub const FP_KERNEL_RELEASE_REPO: &str = "yushui2022/Moltskin-Browser";
pub const FP_KERNEL_RELEASE_TAG: &str = "chromium-kernels";
/// 对应 Release 中实测存在的 Windows x64 zip 资产文件名（v115）。
pub const FP_KERNEL_PINNED_WIN64_ZIP: &str = "moltskin-kernel-159.0.8154.59-windows-x64-v115.zip";
/// 官方 Windows x64 下载直链（chromium-kernels Release 资产，实测 HTTP 200，211,347,293 字节）。
pub const FP_KERNEL_PINNED_DOWNLOAD_URL: &str = "https://github.com/yushui2022/Moltskin-Browser/releases/download/chromium-kernels/moltskin-kernel-159.0.8154.59-windows-x64-v115.zip";
/// 官方发布 SHA-256（下载后与手动导入 zip 均按此校验）。
pub const FP_KERNEL_PINNED_SHA256: &str = "799e664e9671748e2d330541fff82163e09010612f39668e253d7e9429e76dfb";
/// 新内核独立安装子目录名（不覆写、不删除旧的 `fingerprint-chromium`(148) 与 `apostate-155` 目录，便于回退/并存）。
pub const FP_KERNEL_INSTALL_DIR_NAME: &str = "moltskin-159";

/// v32.3 路线B：所有指纹网页账号一律以「独立原生浏览器窗口」运行（AdsPower / BitBrowser 风格）。
/// 不再把 Chrome 窗口用 SetWindowRgn 裁剪贴靠进右侧舞台：不卸边框 / 不设 owner / 不隐藏启动 / 不裁剪 / 不摘任务栏，
/// 关闭窗口即休眠（Cookie 已经 WM_CLOSE 正常落盘），点「打开 / 置顶浏览器窗口」随时以同一资料目录/FP# 种子/代理/时区重新拉起或置顶。
/// 设为 false 仅作应急回退（恢复 v32.2 贴靠逻辑）。
pub const NATIVE_STANDALONE_WINDOWS: bool = true;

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
  /// 已安装内核的版本标记（`.fp_kernel_tag` 内容；旧版/手动安装可能为 None）。
  pub version: Option<String>,
  /// v31.5：已安装内核的资产小版本 tag（`.fp_kernel_asset_tag`，如 `v115`；旧安装缺文件但版本等于固定版时回退 `v115`）。
  pub asset_tag: Option<String>,
  /// 本版固定使用的内核版本（Moltskin 159.0.8154.59）。
  pub pinned_version: String,
  /// 已安装但版本标记不是 pinned_version（例如旧 148 / Apostate 155 内核或手动安装无标记），需要一键安装/升级。 
  pub needs_upgrade: bool,
}

/// v31.5（需求 7）：「检查内核更新」返回的 Moltskin-Browser 最新 Release 与 Windows 独立内核资产信息。
#[derive(Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FpKernelUpdateInfo {
  pub current_version: Option<String>,
  pub current_asset_tag: Option<String>,
  pub current_label: String,
  pub release_tag: String,
  pub release_name: String,
  pub release_url: String,
  pub published_at: String,
  pub notes: String,
  pub asset_name: Option<String>,
  pub asset_version: Option<String>,
  pub asset_tag: Option<String>,
  pub download_url: Option<String>,
  pub size_bytes: u64,
  pub sha256: Option<String>,
  pub update_available: bool,
}

/// v30（问题 #7）：「一键清缓存」返回的统计。
#[derive(Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FpCacheClearResult {
  /// 已释放的字节数。
  pub freed_bytes: u64,
  /// 被占用（正在运行）而跳过的文件/目录数。
  pub skipped: u64,
  /// 扫描到的账号 fp-chromium 资料目录数。
  pub accounts: u32,
}

/// v30（问题 #8）：旧内核扫描条目（供前端「指纹内核管理」弹窗展示）。
#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OldKernelDirInfo {
  pub name: String,
  pub path: String,
  pub size_bytes: u64,
  /// 是否为当前正在使用的内核目录（true = 保留不动）。
  pub current: bool,
  /// 是否有运行中的 chrome.exe 占用（true = 保留不动）。
  pub in_use: bool,
}

/// v30（问题 #8）：旧内核扫描结果。
#[derive(Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OldKernelScan {
  /// 当前正在使用的内核目录名（动态取自实际内核可执行文件所在目录，如 moltskin-159）。
  pub current_name: String,
  pub current_path: String,
  pub current_size_bytes: u64,
  /// 可清理的旧内核目录（已自动排除当前内核与运行中进程所在目录）。
  pub old_dirs: Vec<OldKernelDirInfo>,
  pub old_total_bytes: u64,
  /// 旧版数据目录 %APPDATA%\com.ldjx.accountmanager（存在且非当前数据目录时才列出）。
  pub legacy_data_dir: Option<OldKernelDirInfo>,
  pub legacy_data_bytes: u64,
  /// 硬编码保护路径（永不删除）。
  pub protected: Vec<String>,
}

/// v30（问题 #8）：删除旧内核的结果。
#[derive(Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OldKernelRemoveResult {
  pub removed: Vec<OldKernelDirInfo>,
  pub skipped: Vec<OldKernelDirInfo>,
  pub freed_bytes: u64,
  pub scan: OldKernelScan,
}

/// v31.17：「切换 / 替换内核」列表里的一个已安装内核。
#[derive(Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledKernelInfo {
  /// 内核目录名（如 moltskin-159 / moltskin-159-v115-backup / apostate-155）。
  pub name: String,
  /// 内核目录完整路径。
  pub path: String,
  /// chrome.exe 完整路径。
  pub exe_path: String,
  /// 识别出的内核版本（`.fp_kernel_tag` 或同目录 `<version>.manifest`）。
  pub version: Option<String>,
  /// 资产小版本 tag（如 v115 / v117）。
  pub asset_tag: Option<String>,
  /// 界面显示名，例如 `Moltskin 159.0.8154.113 (v117)`；无版本信息时回退目录名。
  pub label: String,
  pub size_bytes: u64,
  /// 是否为当前正在使用的内核（resolve_chrome 实际返回的那个）。
  pub active: bool,
  /// 是否有运行中的 chrome.exe 进程占用该内核目录。
  pub in_use: bool,
  /// 是否 Moltskin 内核（支持 `--moltskin-*` 指纹参数）。
  pub is_moltskin: bool,
}

/// v31.17：已安装内核列表（供「切换 / 替换内核」展示与一键切换）。
#[derive(Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledKernelList {
  pub active_name: String,
  pub active_path: String,
  pub active_version: Option<String>,
  pub active_label: String,
  pub kernels: Vec<InstalledKernelInfo>,
}

/// 自定义指纹种子覆盖文件路径：`<profiles>/<uuid>/fp-chromium/.fp_seed_override`。
pub fn fp_seed_override_path(profile_dir: &std::path::Path) -> std::path::PathBuf {
  profile_dir.join("fp-chromium").join(".fp_seed_override")
}

/// 读取该账号保存的自定义指纹种子（未自定义时返回 None，仍由 UUID 决定性生成）。
pub fn read_seed_override(profile_dir: &std::path::Path) -> Option<u32> {
  let raw = std::fs::read_to_string(fp_seed_override_path(profile_dir)).ok()?;
  let seed = raw.trim().parse::<u32>().ok()?;
  if (10_000..1_000_000_000).contains(&seed) {
    Some(seed)
  } else {
    None
  }
}

/// 持久化保存自定义指纹种子。
pub fn write_seed_override(profile_dir: &std::path::Path, seed: u32) -> Result<(), String> {
  let path = fp_seed_override_path(profile_dir);
  if let Some(parent) = path.parent() {
    std::fs::create_dir_all(parent)
      .map_err(|e| format!("创建指纹资料目录失败: {e}"))?;
  }
  std::fs::write(&path, format!("{seed}\n"))
    .map_err(|e| format!("保存自定义指纹种子失败: {e}"))
}

/// v27（问题 #6/#8）：Moltskin 159 profile 安全/体验预处理。
/// - `<profile_dir>/Default/Preferences` 合并 `extensions.block_external_extensions=true`，
///   阻止 Windows 外部注册表扩展弹窗（“已添加扩展程序/需要点击移除”），不碰 Secure Preferences 与用户已装扩展；
/// - `<profile_dir>/Local State` 合并关闭 Chromium 159 的 OmniboxEverywhere「从桌面搜索」/任务栏放大镜/后台常驻；
/// - `<profile_dir>/Default/Preferences` 同时写入 OmniboxEverywhere 引导已关闭标记；
/// - 全部采用「读取既有 JSON → 递归合并 → 临时文件原子重命名」，保留 Chrome 已有键值。
/// 这里传入的是账号 fp-chromium 资料根目录（即含 `Default/` 与 `Local State` 的目录）。
pub fn prepare_moltskin_profile_guard(profile_dir: &std::path::Path) {
  if profile_dir.as_os_str().is_empty() {
    return;
  }
  fn read_json_object(path: &std::path::Path) -> serde_json::Map<String, serde_json::Value> {
    std::fs::read_to_string(path)
      .ok()
      .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
      .and_then(|v| v.as_object().cloned())
      .unwrap_or_default()
  }
  fn merge_json_object(
    target: &mut serde_json::Map<String, serde_json::Value>,
    patch: serde_json::Value,
  ) {
    let serde_json::Value::Object(patch_map) = patch else {
      return;
    };
    for (key, value) in patch_map {
      if let (Some(serde_json::Value::Object(existing)), serde_json::Value::Object(_)) =
        (target.get_mut(&key), &value)
      {
        merge_json_object(existing, value);
      } else {
        target.insert(key, value);
      }
    }
  }
  fn write_json_object_atomic(path: &std::path::Path, map: &serde_json::Map<String, serde_json::Value>) {
    let Some(parent) = path.parent() else {
      return;
    };
    let _ = std::fs::create_dir_all(parent);
    let Ok(text) = serde_json::to_string(map) else {
      return;
    };
    let file_name = path
      .file_name()
      .map(|n| n.to_string_lossy().to_string())
      .unwrap_or_else(|| "prefs".to_string());
    let tmp = parent.join(format!(
      "{}.tmp-{}",
      file_name,
      uuid::Uuid::new_v4().simple()
    ));
    if std::fs::write(&tmp, text).is_ok() {
      if std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
      }
    }
  }

  // v31.2：全新空资料目录缺少 Chromium 的 `First Run` 哨兵文件时，即使带了 `--no-first-run`，
  // 首启仍会走进「首次运行」任务路径（欢迎页/首启任务把命令行传入的 URL 吞在地址栏不自动提交，
  // 表现为「无标题」+ 地址栏全选白页，按回车或二次启动才加载）。这里预先放好空哨兵文件（零指纹风险）。
  let first_run_sentinel = profile_dir.join("First Run");
  if !first_run_sentinel.exists() {
    let _ = std::fs::write(&first_run_sentinel, b"");
  }

  // 1) Local State：关闭 Chromium 159 OmniboxEverywhere「从桌面搜索」/托盘图标/后台常驻。
  let local_state_path = profile_dir.join("Local State");
  let mut local_state = read_json_object(&local_state_path);
  merge_json_object(
    &mut local_state,
    serde_json::json!({
      "omnibox_everywhere": {
        "enabled": false,
        "background_mode": false,
        "launch_on_startup": false,
        "hotkey_enabled": false,
        "show_shortcuts": 1
      }
    }),
  );
  write_json_object_atomic(&local_state_path, &local_state);

  // 2) Default/Preferences：阻止外部扩展弹窗 + 关闭 OmniboxEverywhere 首次引导提示。
  let prefs_path = profile_dir.join("Default").join("Preferences");
  let mut prefs = read_json_object(&prefs_path);
  merge_json_object(
    &mut prefs,
    serde_json::json!({
      "extensions": { "block_external_extensions": true },
      "omnibox_everywhere": {
        "fre_dismissed": true,
        "fre_intro_dismissed": true,
        "fre_shortcut_setup_dismissed": true,
        "fre_shortcut_reminder_dismissed": true
      },
      // v28（问题 #2）：关闭 Chromium「保存密码？」弹窗与密码泄露检测提示。
      // v31（需求 2）：对齐 Moltskin 官方 launcher 的 _clear_crash_exit_type——上次被强制结束留下的
      // `profile.exit_type=Crashed` 会把 Chrome 启动变成崩溃恢复（可能弹出旧会话白板窗口），这里清成 Normal。
      // v31.1：连同 `profile.exited_cleanly=true` 一起写，彻底关掉崩溃恢复（否则 Chrome 可能把
      // 命令行首次导航挂起等会话恢复，表现为停在「无标题」地址栏全选的白页）。
      "credentials_enable_service": false,
      // v31.2：彻底关掉首启引导/默认浏览器提示/欢迎页（全新资料目录首次拉起时防止首启任务打断初始导航）。
      "distribution": {
        "skip_first_run_ui": true,
        "suppress_first_run_bubble": true,
        "suppress_first_run_default_browser_prompt": true,
        "show_welcome_page": false,
        "make_chrome_default": false
      },
      "browser": {
        "check_default_browser": false,
        "suppress_first_run_default_browser_prompt": true
      },
      "profile": {
        "password_manager_enabled": false,
        "password_manager_leak_detection": false,
        "exit_type": "Normal",
        "exited_cleanly": true
      },
      // v30（问题 #6）：关闭 Live Caption（SODA 语音包预下载）与内置翻译模型后台下载。
      "accessibility": {
        "captions": {
          "live_caption_enabled": false,
          "soda_preemptive_download_initiated": true
        }
      },
      "translate": { "enabled": false }
    }),
  );
  write_json_object_atomic(&prefs_path, &prefs);
}

// ================= v33.1：独立原生窗口「默认窗口位置与大小」与「统一浏览器界面样式」 =================

/// v33.1：全局「默认窗口位置与大小」（`%APPDATA%\com.commandroom.app\fp_window_layout.json`）。
/// 只控制独立原生浏览器窗口打开时的位置/大小/阶梯，绝不碰账号资料、Cookie、代理、时区与 FP # 种子。
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FpWindowLayoutPref {
  /// 每次打开强制按此样式排布：开启 = 所有账号（含老账号）忽略 Chrome 记住的旧位置，按下面参数打开；
  /// 关闭 = 保留 v33.0 逻辑（仅从未保存过位置的新号用默认 1280×820 + 阶梯，老号沿用 Chrome 记忆）。
  pub force_layout: bool,
  /// 默认宽度（DIP）。
  pub width: i32,
  /// 默认高度（DIP）。
  pub height: i32,
  /// 起始位置模式："center"（自动居中）| "manual"（手动 X/Y）。
  pub position_mode: String,
  /// 手动起始 X（屏幕坐标，DIP）。
  pub x: i32,
  /// 手动起始 Y（屏幕坐标，DIP）。
  pub y: i32,
  /// 多窗自动阶梯错开。
  pub stagger: bool,
  /// 阶梯步长（DIP）。
  pub step: i32,
}

impl Default for FpWindowLayoutPref {
  fn default() -> Self {
    Self {
      force_layout: true,
      width: 1280,
      height: 820,
      position_mode: "center".to_string(),
      x: 80,
      y: 60,
      stagger: true,
      step: 36,
    }
  }
}

impl FpWindowLayoutPref {
  /// 夹到合理范围：宽 640~2560、高 480~1600、步长 0~120；位置模式非法时回退自动居中。
  pub fn normalized(mut self) -> Self {
    self.width = self.width.clamp(640, 2560);
    self.height = self.height.clamp(480, 1600);
    self.step = self.step.clamp(0, 120);
    self.x = self.x.clamp(0, 10000);
    self.y = self.y.clamp(0, 10000);
    if self.position_mode != "manual" {
      self.position_mode = "center".to_string();
    }
    self
  }
}

/// v33.1：全局「统一浏览器界面样式」——`%APPDATA%\com.commandroom.app\fp_browser_ui_prefs.json`。
/// 唯一真相来源是 `overrides`（点路径键 → JSON 值，如 `bookmark_bar.show_on_all_tabs: true`），
/// 常用快捷开关也直接读写这里的点路径键；只映射到 Chromium 原生 `Default/Preferences`，
/// 不传命令行参数（零黄色警告条），绝不碰 Cookie/登录态/代理/时区/FP # 种子/指纹参数。
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct FpBrowserUiPrefs {
  pub overrides: std::collections::BTreeMap<String, serde_json::Value>,
}

/// 首次使用（尚无 fp_browser_ui_prefs.json）时的默认样式：隐藏左上角「标签页搜索」按钮。
pub fn default_fp_browser_ui_overrides() -> std::collections::BTreeMap<String, serde_json::Value> {
  let mut m = std::collections::BTreeMap::new();
  m.insert(
    "tab_search.pinned_to_tabstrip".to_string(),
    serde_json::Value::Bool(false),
  );
  m
}

impl Default for FpBrowserUiPrefs {
  fn default() -> Self {
    Self {
      overrides: default_fp_browser_ui_overrides(),
    }
  }
}

/// 被受保护键护栏拒绝的自定义配置项。
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FpRejectedUiKey {
  pub key: String,
  pub reason: String,
}

/// 「统一浏览器界面样式」保存结果（回传净化后的配置 + 被护栏拒绝的键）。
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FpBrowserUiSaveResult {
  pub overrides: std::collections::BTreeMap<String, serde_json::Value>,
  pub rejected: Vec<FpRejectedUiKey>,
}

/// 界面样式面板里「读取为模板」的可选账号。
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FpUiStyleAccount {
  pub uuid: String,
  pub name: String,
  /// 该账号是否已有 `Default/Preferences`（打开过浏览器窗口）可供读取。
  pub configured: bool,
}

/// 界面样式面板初始状态（已保存的点路径配置 + 可选账号列表）。
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FpBrowserUiPrefsState {
  pub overrides: std::collections::BTreeMap<String, serde_json::Value>,
  pub accounts: Vec<FpUiStyleAccount>,
}

/// 「读取为模板」结果：从某账号 Preferences 提取到的安全界面键（点路径 → 值）。
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FpUiTemplateResult {
  pub overrides: std::collections::BTreeMap<String, serde_json::Value>,
}

/// 「保存并应用到全部账号」结果。
#[derive(Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FpBrowserUiApplyResult {
  pub updated: u32,
  pub skipped: u32,
  pub total: u32,
  /// 当前正在运行（窗口已开）的账号名——它们要关闭/重开后才会生效（避免被运行中的 Chrome 覆写回去）。
  pub running: Vec<String>,
  /// 被护栏拒绝并跳过的键（只可能在手改配置文件时出现）。
  pub rejected: Vec<FpRejectedUiKey>,
}

fn fp_app_config_dir() -> Option<std::path::PathBuf> {
  let roaming = std::env::var("APPDATA").ok()?;
  let t = roaming.trim();
  if t.is_empty() {
    return None;
  }
  Some(std::path::PathBuf::from(t).join("com.commandroom.app"))
}

fn read_fp_json_pref<T: serde::de::DeserializeOwned + Default>(file_name: &str) -> T {
  let Some(path) = fp_app_config_dir().map(|d| d.join(file_name)) else {
    return T::default();
  };
  let Ok(raw) = std::fs::read_to_string(path) else {
    return T::default();
  };
  serde_json::from_str::<T>(&raw).unwrap_or_default()
}

fn write_fp_json_pref<T: serde::Serialize>(file_name: &str, value: &T) -> Result<(), String> {
  let Some(dir) = fp_app_config_dir() else {
    return Err("无法定位配置目录（APPDATA 未设置）".to_string());
  };
  let path = dir.join(file_name);
  let text = serde_json::to_string_pretty(value).map_err(|e| format!("序列化配置失败: {e}"))?;
  write_text_atomic(&path, &format!("{text}\n"))
}

fn write_text_atomic(path: &std::path::Path, text: &str) -> Result<(), String> {
  let Some(parent) = path.parent() else {
    return Err("无效的文件路径".to_string());
  };
  std::fs::create_dir_all(parent).map_err(|e| format!("创建配置目录失败: {e}"))?;
  let name = path
    .file_name()
    .map(|n| n.to_string_lossy().to_string())
    .unwrap_or_else(|| "config".to_string());
  let tmp = parent.join(format!(".{name}.tmp-{}", uuid::Uuid::new_v4().simple()));
  std::fs::write(&tmp, text).map_err(|e| format!("写入配置失败: {e}"))?;
  if std::fs::rename(&tmp, path).is_err() {
    let _ = std::fs::remove_file(&tmp);
    return Err("保存配置失败（无法替换旧文件）".to_string());
  }
  Ok(())
}

fn read_prefs_json_map(path: &std::path::Path) -> serde_json::Map<String, serde_json::Value> {
  std::fs::read_to_string(path)
    .ok()
    .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
    .and_then(|v| v.as_object().cloned())
    .unwrap_or_default()
}

fn merge_prefs_json(target: &mut serde_json::Map<String, serde_json::Value>, patch: serde_json::Value) {
  let serde_json::Value::Object(patch_map) = patch else {
    return;
  };
  for (key, value) in patch_map {
    if let (Some(serde_json::Value::Object(existing)), serde_json::Value::Object(_)) =
      (target.get_mut(&key), &value)
    {
      merge_prefs_json(existing, value);
    } else {
      target.insert(key, value);
    }
  }
}

fn write_prefs_json_map_atomic(
  path: &std::path::Path,
  map: &serde_json::Map<String, serde_json::Value>,
) -> Result<(), String> {
  let text = serde_json::to_string(map).map_err(|e| format!("序列化 Preferences 失败: {e}"))?;
  write_text_atomic(path, &text)
}

/// v33.1：读取全局「默认窗口位置与大小」（已夹到合理范围）。
pub fn read_fp_window_layout_pref() -> FpWindowLayoutPref {
  read_fp_json_pref::<FpWindowLayoutPref>("fp_window_layout.json").normalized()
}

/// v33.1：保存全局「默认窗口位置与大小」（只写 fp_window_layout.json，绝不动账号资料）。
pub fn write_fp_window_layout_pref(pref: FpWindowLayoutPref) -> Result<FpWindowLayoutPref, String> {
  let pref = pref.normalized();
  write_fp_json_pref("fp_window_layout.json", &pref)?;
  Ok(pref)
}

/// v33.1：读取全局「统一浏览器界面样式」（文件不存在时返回默认：隐藏「标签页搜索」）。
pub fn read_fp_browser_ui_prefs() -> FpBrowserUiPrefs {
  let Some(path) = fp_app_config_dir().map(|d| d.join("fp_browser_ui_prefs.json")) else {
    return FpBrowserUiPrefs::default();
  };
  let Ok(raw) = std::fs::read_to_string(&path) else {
    return FpBrowserUiPrefs::default();
  };
  serde_json::from_str::<FpBrowserUiPrefs>(&raw).unwrap_or_default()
}

/// 受保护键（根键整棵子树禁止覆盖）：涉及登录态 / 账号资料 / 密码 / 支付 / 代理 / 语言时区 / 扩展设置 / 安全 / 指纹。
const PROTECTED_UI_ROOTS: &[&str] = &[
  "account_info",
  "account_tracker_service_last_update",
  "signin",
  "gaia_cookie",
  "gaia",
  "google",
  "oauth",
  "sync",
  "browser_signin",
  "credentials_enable_service",
  "credentials",
  "credentials_allowlist",
  "autofill",
  "payments",
  "permissions",
  "content_settings",
  "proxy",
  "intl",
  "translate",
  "safebrowsing",
  "safe_browsing",
  "privacy_sandbox",
  "profile",
  "services",
  "variations",
  "variations_country",
  "variations_regular",
  "net",
  "dns_over_https",
  "media",
  "webrtc",
  "webkit",
  "fingerprint",
  "fingerprinting",
  "device",
  "hardware",
  "supervised_user_settings",
  "parental_controls",
  "local_discovery",
  "cert",
  "certificate",
  "ssl",
  "ssl_error_assistant",
  "session_tokens",
  "token_service",
];

/// 根在白名单里、但子路径仍敏感的键（完整点路径前缀）。
const PROTECTED_UI_PREFIXES: &[&str] = &[
  // 窗口位置与大小由「默认窗口位置与大小」单独管理，不允许界面样式覆盖。
  "browser.window_placement",
  "browser.last_clear_browsing_data_time",
];

/// 校验单个自定义原生配置项的键名（点路径）：
/// 只允许字母/数字/下划线/短横线分段、最多 10 层；命中受保护根键或敏感子路径时给出清晰中文原因。
fn validate_ui_override_key(key: &str) -> Result<(), String> {
  let k = key.trim();
  if k.is_empty() {
    return Err("键名不能为空".to_string());
  }
  if k.len() > 200 {
    return Err("键名过长（最多 200 字符）".to_string());
  }
  let segs: Vec<&str> = k.split('.').collect();
  if segs.len() > 10 {
    return Err("层级过深（最多 10 层）".to_string());
  }
  for seg in &segs {
    if seg.is_empty() {
      return Err("键名不能有空段（例如连续两个点或以点开头/结尾）".to_string());
    }
    if !seg
      .chars()
      .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
      return Err("键名每段只能包含字母、数字、下划线和短横线，用 . 分段".to_string());
    }
  }
  let lower: Vec<String> = segs.iter().map(|s| s.to_ascii_lowercase()).collect();
  let root = lower[0].as_str();
  if root == "extensions" {
    // 只允许 extensions.ui.*（扩展界面外观）；extensions.settings 等其他扩展/安全数据全部受保护。
    if lower.len() < 3 || lower[1] != "ui" {
      return Err(
        "受保护的键：仅允许 extensions.ui.*（扩展界面设置），extensions.settings 等扩展/安全数据不允许覆盖"
          .to_string(),
      );
    }
  } else if PROTECTED_UI_ROOTS.contains(&root) {
    return Err(
      "受保护的键（涉及登录态、账号资料、密码/支付、代理、语言时区、安全或指纹），不允许通过界面样式覆盖"
        .to_string(),
    );
  }
  let full = lower.join(".");
  for prefix in PROTECTED_UI_PREFIXES {
    if full == *prefix || full.starts_with(&format!("{prefix}.")) {
      return Err(if *prefix == "browser.window_placement" {
        "窗口位置与大小请用上方「默认窗口位置与大小」设置，不允许在这里覆盖".to_string()
      } else {
        "该子键受保护，不允许通过界面样式覆盖".to_string()
      });
    }
  }
  Ok(())
}

fn validate_ui_override_value(value: &serde_json::Value) -> Result<(), String> {
  if value.is_null() {
    return Err("值不能为 null；要取消这项请直接删除该键".to_string());
  }
  let size = serde_json::to_string(value).map(|s| s.len()).unwrap_or(usize::MAX);
  if size > 16 * 1024 {
    return Err("值过大（单项最多 16 KB）".to_string());
  }
  Ok(())
}

/// 接受前端 / 自定义 JSON 里的点路径键值对：统一净化（键名校验 + 受保护键护栏 + 冲突检测）。
pub fn sanitize_fp_browser_ui_overrides(
  raw: &std::collections::BTreeMap<String, serde_json::Value>,
) -> (std::collections::BTreeMap<String, serde_json::Value>, Vec<FpRejectedUiKey>) {
  let mut clean = std::collections::BTreeMap::new();
  let mut rejected: Vec<FpRejectedUiKey> = Vec::new();
  for (raw_key, value) in raw {
    let key = raw_key.trim().to_string();
    if let Err(reason) = validate_ui_override_key(&key) {
      rejected.push(FpRejectedUiKey { key: raw_key.clone(), reason });
      continue;
    }
    if let Err(reason) = validate_ui_override_value(value) {
      rejected.push(FpRejectedUiKey { key: key.clone(), reason });
      continue;
    }
    clean.insert(key, value.clone());
  }
  // 冲突检测：同一键既被当值又被当对象（如 browser 与 browser.show_home_button 同时存在）。
  let keys: Vec<String> = clean.keys().cloned().collect();
  let mut conflicted: Vec<String> = Vec::new();
  for a in &keys {
    let a_prefix = format!("{a}.");
    for b in &keys {
      if a != b && b.starts_with(&a_prefix) {
        conflicted.push(a.clone());
        break;
      }
    }
  }
  for c in conflicted {
    if let Some(v) = clean.remove(&c) {
      rejected.push(FpRejectedUiKey {
        key: c.clone(),
        reason: format!("与更下层的同名配置冲突（已有 {c}.*），请删除这一条或用对象写法"),
      });
      let _ = v;
    }
  }
  (clean, rejected)
}

/// 把点路径键值表拼成嵌套 JSON；若含 `tab_search.pinned_to_tabstrip`，自动附带 Chromium 迁移标记，
/// 避免 Chromium 的 TabSearch 迁移逻辑把它重置回 true。
fn build_fp_browser_ui_patch(
  overrides: &std::collections::BTreeMap<String, serde_json::Value>,
) -> serde_json::Value {
  let mut root = serde_json::Map::new();
  for (key, value) in overrides {
    let segs: Vec<&str> = key.split('.').collect();
    if segs.is_empty() {
      continue;
    }
    let mut cur = &mut root;
    for seg in &segs[..segs.len() - 1] {
      let entry = cur
        .entry((*seg).to_string())
        .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
      if !entry.is_object() {
        *entry = serde_json::Value::Object(serde_json::Map::new());
      }
      cur = entry.as_object_mut().unwrap();
    }
    cur.insert(
      segs[segs.len() - 1].to_string(),
      value.clone(),
    );
  }
  if let Some(ts) = root.get_mut("tab_search").and_then(|v| v.as_object_mut()) {
    if ts.contains_key("pinned_to_tabstrip") {
      ts.insert(
        "pinned_to_tabstrip_migration_complete".to_string(),
        serde_json::Value::Bool(true),
      );
      ts.insert(
        "pinned_to_tabstrip_migration_complete_2".to_string(),
        serde_json::Value::Bool(true),
      );
    }
  }
  serde_json::Value::Object(root)
}

/// v33.1：把「统一浏览器界面样式」深合并写入某个 Moltskin 资料目录的 `Default/Preferences`。
/// 先过受保护键护栏；空配置不写。只改用户配置的 Chromium 原生 UI 键，其余原样保留，
/// 绝不触碰 Cookie/登录态/代理/时区/FP # 种子/指纹参数。返回 (是否写入, 被拒键)。
pub fn apply_fp_browser_ui_prefs_to_profile(
  fp_profile: &std::path::Path,
  overrides: &std::collections::BTreeMap<String, serde_json::Value>,
) -> (bool, Vec<FpRejectedUiKey>) {
  if fp_profile.as_os_str().is_empty() {
    return (false, Vec::new());
  }
  let (clean, rejected) = sanitize_fp_browser_ui_overrides(overrides);
  if clean.is_empty() {
    return (false, rejected);
  }
  let patch = build_fp_browser_ui_patch(&clean);
  let prefs_path = fp_profile.join("Default").join("Preferences");
  let mut prefs = read_prefs_json_map(&prefs_path);
  merge_prefs_json(&mut prefs, patch);
  match write_prefs_json_map_atomic(&prefs_path, &prefs) {
    Ok(()) => (true, rejected),
    Err(_) => (false, rejected),
  }
}

/// v33.1：「从已配置账号提取样式模板」——从该账号 `Default/Preferences` 只提取安全的「浏览器外壳/界面」相关键
/// （browser.*、bookmark_bar.*、tab_search.*、toolbar.*、side_panel.*、extensions.ui.*、ntp.*、download.* 等），
/// 递归展开成点路径 → 值；逐一过受保护键护栏（Cookie/账号/代理/密码/站点权限/指纹等绝不提取），
/// 并跳过计数/时间戳/窗口位置等非样式键。
pub fn extract_fp_browser_ui_template_from_profile(
  fp_profile: &std::path::Path,
) -> FpUiTemplateResult {
  const EXTRACT_ROOTS: &[&str] = &[
    "browser",
    "bookmark_bar",
    "tab_search",
    "toolbar",
    "side_panel",
    "ntp",
    "download",
    "download_bubble",
    "homepage",
    "homepage_is_newtabpage",
    "omnibox",
    "devtools",
    "find_bar",
    "custom_links",
    "accessibility",
    "session",
    "startup_urls",
    "incognito",
  ];
  const SKIP_KEYS: &[&str] = &[
    "tab_search.pinned_to_tabstrip_migration_complete",
    "tab_search.pinned_to_tabstrip_migration_complete_2",
    "bookmark_bar.hover_count",
    "bookmark_bar.navigation_count",
    "bookmark_bar.previous_render_on_ntp_time",
    "bookmark_bar.rendered_on_ntp_count",
    "browser.window_placement",
    "browser.last_clear_browsing_data_time",
    "browser.show_apps_shortcut_setting",
  ];
  const MAX_KEYS: usize = 300;
  let mut out = std::collections::BTreeMap::new();
  let prefs_path = fp_profile.join("Default").join("Preferences");
  let root = serde_json::Value::Object(read_prefs_json_map(&prefs_path));

  fn walk(
    node: &serde_json::Value,
    path: &mut Vec<String>,
    out: &mut std::collections::BTreeMap<String, serde_json::Value>,
  ) {
    if out.len() >= MAX_KEYS {
      return;
    }
    let Some(obj) = node.as_object() else {
      return;
    };
    for (k, v) in obj {
      path.push(k.clone());
      let joined = path.join(".");
      if v.is_object() {
        // 只进入白名单根/子树（extensions 只进 extensions.ui）。
        let root_ok = {
          let r = path[0].as_str();
          if r == "extensions" {
            path.len() >= 2 && path[1] == "ui"
          } else {
            EXTRACT_ROOTS.contains(&r)
          }
        };
        if root_ok {
          walk(v, path, out);
        }
      } else {
        let root_ok = {
          let r = path[0].as_str();
          EXTRACT_ROOTS.contains(&r) && !SKIP_KEYS.contains(&joined.as_str())
        };
        if root_ok
          && validate_ui_override_key(&joined).is_ok()
          && validate_ui_override_value(v).is_ok()
        {
          out.insert(joined, v.clone());
        }
      }
      path.pop();
      if out.len() >= MAX_KEYS {
        return;
      }
    }
  }

  let mut path: Vec<String> = Vec::new();
  walk(&root, &mut path, &mut out);
  FpUiTemplateResult { overrides: out }
}

/// v33.1：读取并保存「统一浏览器界面样式」（保存前净化；被护栏拒绝的键回传前端提示）。
pub fn write_fp_browser_ui_prefs(
  raw: std::collections::BTreeMap<String, serde_json::Value>,
) -> Result<FpBrowserUiSaveResult, String> {
  let (clean, rejected) = sanitize_fp_browser_ui_overrides(&raw);
  write_fp_json_pref("fp_browser_ui_prefs.json", &FpBrowserUiPrefs { overrides: clean.clone() })?;
  Ok(FpBrowserUiSaveResult {
    overrides: clean,
    rejected,
  })
}

/// v33.1：把已保存的界面样式写入全部现有账号（`<app_data>/profiles/*/fp-chromium`）。
pub fn apply_fp_browser_ui_prefs_to_all(
  app_data_dir: &std::path::Path,
  overrides: &std::collections::BTreeMap<String, serde_json::Value>,
) -> FpBrowserUiApplyResult {
  let mut res = FpBrowserUiApplyResult::default();
  let (clean, rejected) = sanitize_fp_browser_ui_overrides(overrides);
  res.rejected = rejected;
  let profiles_root = app_data_dir.join("profiles");
  let Ok(entries) = std::fs::read_dir(&profiles_root) else {
    return res;
  };
  for entry in entries.flatten() {
    let fp_profile = entry.path().join("fp-chromium");
    if !fp_profile.is_dir() {
      continue;
    }
    res.total += 1;
    let (written, _) = apply_fp_browser_ui_prefs_to_profile(&fp_profile, &clean);
    if written || clean.is_empty() {
      res.updated += 1;
    } else {
      res.skipped += 1;
    }
  }
  res
}

/// v33.1：把「默认窗口位置与大小」写入该账号 `Default/Preferences` 的 `browser.window_placement`（Chromium 原生窗口位置记忆键，DIP）。
/// 这样即使老账号资料里本来就有旧的 `window_placement`（Chromium 可能优先按它恢复窗口），也会按本次设定的位置与大小打开。
pub fn apply_window_placement_to_profile(
  fp_profile: &std::path::Path,
  x: i32,
  y: i32,
  w: i32,
  h: i32,
  work_left: i32,
  work_top: i32,
  work_width: i32,
  work_height: i32,
) -> Result<(), String> {
  if fp_profile.as_os_str().is_empty() {
    return Ok(());
  }
  let prefs_path = fp_profile.join("Default").join("Preferences");
  let mut prefs = read_prefs_json_map(&prefs_path);
  merge_prefs_json(
    &mut prefs,
    serde_json::json!({
      "browser": {
        "window_placement": {
          "left": x,
          "top": y,
          "right": x.saturating_add(w),
          "bottom": y.saturating_add(h),
          "maximized": false,
          "work_area_left": work_left,
          "work_area_top": work_top,
          "work_area_right": work_left.saturating_add(work_width),
          "work_area_bottom": work_top.saturating_add(work_height),
          "always_on_top": false
        }
      }
    }),
  );
  write_prefs_json_map_atomic(&prefs_path, &prefs)
}

/// 解析 `window_size`（`412,915` 或 `412x915`）为 `(w, h)`。
fn parse_window_size_pair(raw: &str) -> Option<(i64, i64)> {
  let t = raw.trim();
  let (a, b) = t
    .split_once(',')
    .or_else(|| t.split_once('x'))
    .or_else(|| t.split_once('X'))?;
  let w: i64 = a.trim().parse().ok()?;
  let h: i64 = b.trim().parse().ok()?;
  if (240..=4000).contains(&w) && (240..=4000).contains(&h) {
    Some((w, h))
  } else {
    None
  }
}

/// v39.4：手机环境启动前，把该账号 `Default/Preferences` 里 Chrome 记住的旧桌面宽屏
/// `browser.window_placement`（以及 `browser.window_placement_is_maximized`）安全改写为本次手机窗口宽高
/// （来自手机预设 `window_size`，如 `412,915`；优先沿用旧位置与工作区，缺失工作区时直接移除旧记忆键），
/// 不破坏 Preferences 其他字段；文件不存在 / 格式异常时静默返回，绝不阻断启动。仅手机环境调用，桌面端零影响。
pub fn apply_mobile_window_placement_to_profile(fp_profile: &std::path::Path, window_size: &str) {
  if fp_profile.as_os_str().is_empty() {
    return;
  }
  let Some((w, h)) = parse_window_size_pair(window_size) else {
    return;
  };
  let prefs_path = fp_profile.join("Default").join("Preferences");
  if !prefs_path.is_file() {
    return;
  }
  let mut prefs = read_prefs_json_map(&prefs_path);
  let Some(browser) = prefs.get_mut("browser").and_then(|v| v.as_object_mut()) else {
    return;
  };
  let mut changed = false;
  if browser.remove("window_placement_is_maximized").is_some() {
    changed = true;
  }
  let old_wp = browser
    .get("window_placement")
    .and_then(|v| v.as_object())
    .cloned();
  if let Some(old) = old_wp {
    let get_f = |k: &str| old.get(k).and_then(|v| v.as_f64());
    let left = get_f("left").unwrap_or(40.0).max(0.0);
    let top = get_f("top").unwrap_or(40.0).max(0.0);
    let work = match (
      get_f("work_area_left"),
      get_f("work_area_top"),
      get_f("work_area_right"),
      get_f("work_area_bottom"),
    ) {
      (Some(wl), Some(wt), Some(wr), Some(wb)) if wr > wl && wb > wt => Some((wl, wt, wr, wb)),
      _ => None,
    };
    match work {
      Some((wl, wt, wr, wb)) => {
        // 位置夹回工作区内，宽高固定为手机预设值（例如 412×915）。
        let max_left = (wr - w as f64).max(wl);
        let max_top = (wb - h as f64).max(wt);
        let left = left.clamp(wl, max_left);
        let top = top.clamp(wt, max_top);
        browser.insert(
          "window_placement".to_string(),
          serde_json::json!({
            "left": left,
            "top": top,
            "right": left + w as f64,
            "bottom": top + h as f64,
            "maximized": false,
            "work_area_left": wl,
            "work_area_top": wt,
            "work_area_right": wr,
            "work_area_bottom": wb,
            "always_on_top": false
          }),
        );
      }
      None => {
        // 旧数据缺工作区信息：直接移除窗口记忆键，让 --window-size 生效。
        browser.remove("window_placement");
      }
    }
    changed = true;
  }
  if changed {
    let _ = write_prefs_json_map_atomic(&prefs_path, &prefs);
  }
}

/// v27（问题 #6/#8）：启动时对存量 Moltskin profile 做一次批量预处理：
/// `<app_data>/profiles/*/fp-chromium` 与 `%LOCALAPPDATA%\fingerprint-chromium-external\account-*`（以及 default）。
/// 不触碰运行中的窗口；正在运行的资料在下次重开后生效，新拉起前也会单独调用预处理。
pub fn prepare_all_moltskin_profiles(app_data_dir: &std::path::Path) {
  let profiles_root = app_data_dir.join("profiles");
  if let Ok(entries) = std::fs::read_dir(&profiles_root) {
    for entry in entries.flatten() {
      let fp_profile = entry.path().join("fp-chromium");
      if fp_profile.is_dir() {
        prepare_moltskin_profile_guard(&fp_profile);
        // v30（问题 #6）：启动时顺手静默清理未锁定（无运行中实例）的账号大体积白名单缓存。
        #[cfg(windows)]
        imp::auto_clean_fp_profile_on_startup(&entry.path());
      }
    }
  }
  let external_root = if let Ok(local) = std::env::var("LOCALAPPDATA") {
    if !local.trim().is_empty() {
      std::path::PathBuf::from(local).join("fingerprint-chromium-external")
    } else {
      std::env::temp_dir().join("fingerprint-chromium-external")
    }
  } else {
    std::env::temp_dir().join("fingerprint-chromium-external")
  };
  if let Ok(entries) = std::fs::read_dir(&external_root) {
    for entry in entries.flatten() {
      let name = entry.file_name().to_string_lossy().to_string();
      let path = entry.path();
      if path.is_dir() && (name.starts_with("account-") || name == "default") {
        prepare_moltskin_profile_guard(&path);
      }
    }
  }
}

/// v23：通过 CDP 在账号指纹浏览器页面内执行同源 fetch 得到的响应（用于 Cloudflare 403 兜底代发）。
#[derive(Debug, Clone)]
pub struct CdpFetchResponse {
  pub status: u16,
  pub headers: Vec<(String, String)>,
  pub body: Vec<u8>,
}

// =====================================================================================
// v34（修改协议聊天机器人特征）：指纹内核真实版本只读探测 + 动态 Windows Chrome 请求头
//
// 目标：协议端（Cue / Dot / Gemini / 小豆 / Hark / Muse）发出的 User-Agent 与 `sec-ch-ua*`
// 不再写死 148 / 131 / 136 / Mac，而是对齐「本机当前正在使用的指纹内核」的真实 Chromium 版本。
//
// 铁律：这里是**只读**探测——不安装、不启动、不改写任何内核文件，不改 `chrome.exe` 的清单/
// 版本资源，也不碰 `--moltskin-*` 参数与账号资料。读不到时兜底为当前固定 Moltskin 内核版本。
// =====================================================================================

/// v34：读不到本机内核版本时的兜底（当前固定 Moltskin 内核 159.0.8154.59）。
pub const FP_KERNEL_FALLBACK_VERSION: &str = FP_KERNEL_PINNED_TAG;

/// v35：同步包带来的「电脑端内核版本」发生变化时递增，用于让 UA / sec-ch-ua 缓存重新计算。
static PROTOCOL_KERNEL_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

#[derive(Clone, Copy)]
struct ProtocolKernelSnapshot {
  epoch: u64,
  version: &'static str,
  major: u32,
  ua: &'static str,
  sec_ch_ua: &'static str,
}

static PROTOCOL_KERNEL_SNAPSHOT: std::sync::OnceLock<
  std::sync::Mutex<Option<ProtocolKernelSnapshot>>,
> = std::sync::OnceLock::new();

/// v35：通知「电脑端同步来的内核版本已改变」——下次取 UA / sec-ch-ua 时重新计算（由 `protocol_identity` 调用）。
pub fn notify_protocol_kernel_version_changed() {
  PROTOCOL_KERNEL_EPOCH.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

fn protocol_kernel_version_major(version: &str) -> u32 {
  version
    .split('.')
    .next()
    .and_then(|s| s.parse::<u32>().ok())
    .filter(|n| *n >= 60)
    .unwrap_or_else(|| {
      FP_KERNEL_FALLBACK_VERSION
        .split('.')
        .next()
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(159)
    })
}

/// v35：当前应当用于协议请求头的指纹内核版本串：
/// - 非 Windows 端（iOS / macOS 等）优先使用同步包带来的「电脑端内核版本」（由 `protocol_identity` 持久化）；
/// - Windows 端始终以本机真实探测为准（探测不到才兜底固定版本）。
fn compute_protocol_kernel_version() -> String {
  #[cfg(not(windows))]
  if let Some(v) = crate::protocol_identity::synced_chrome_version() {
    return v;
  }
  detect_fp_kernel_version().unwrap_or_else(|| FP_KERNEL_FALLBACK_VERSION.to_string())
}

fn protocol_kernel_snapshot() -> ProtocolKernelSnapshot {
  let want_epoch = PROTOCOL_KERNEL_EPOCH.load(std::sync::atomic::Ordering::SeqCst);
  let cell = PROTOCOL_KERNEL_SNAPSHOT.get_or_init(|| std::sync::Mutex::new(None));
  {
    let guard = cell.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(snap) = *guard {
      if snap.epoch == want_epoch {
        return snap;
      }
    }
  }
  let version_text = compute_protocol_kernel_version();
  let major = protocol_kernel_version_major(&version_text);
  let ua: &'static str = Box::leak(
    format!(
      "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{major}.0.0.0 Safari/537.36"
    )
    .into_boxed_str(),
  );
  let sec_ch_ua: &'static str = Box::leak(
    format!("\"Chromium\";v=\"{major}\", \"Not_A Brand\";v=\"24\"").into_boxed_str(),
  );
  let version: &'static str = Box::leak(version_text.into_boxed_str());
  let snap = ProtocolKernelSnapshot {
    epoch: want_epoch,
    version,
    major,
    ua,
    sec_ch_ua,
  };
  if let Ok(mut guard) = cell.lock() {
    *guard = Some(snap);
  }
  snap
}

/// 从一段文本里提取第一个「数字.数字[.数字[.数字]]」形态的版本号（最多 4 段数字）。
/// 例如 `159.0.8154.59.manifest` → `159.0.8154.59`；`Chrome/148.0.0.0` → `148.0.0.0`。
pub fn extract_version_like(raw: &str) -> Option<String> {
  let bytes = raw.as_bytes();
  let mut i = 0usize;
  while i < bytes.len() {
    if !bytes[i].is_ascii_digit() {
      i += 1;
      continue;
    }
    let start = i;
    let mut dots = 0usize;
    while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
      if bytes[i] == b'.' {
        dots += 1;
      }
      i += 1;
    }
    let cand = raw[start..i].trim_matches('.');
    if dots >= 1 {
      let segs: Vec<&str> = cand.split('.').filter(|s| !s.is_empty()).collect();
      if segs.len() >= 2
        && segs.len() <= 4
        && segs.iter().all(|s| !s.is_empty() && s.parse::<u32>().is_ok())
      {
        return Some(segs.join("."));
      }
    }
  }
  None
}

/// v34：当前生效的内核可执行文件候选（只读查找，与 `resolve_chrome` 的查找顺序一致：
/// 环境变量覆盖 → 「切换 / 替换内核」保存的选择 → 程序目录 / `%LOCALAPPDATA%` / `Program Files` 下的 `moltskin-159`）。
fn fp_kernel_version_probe_candidates() -> Vec<std::path::PathBuf> {
  let mut out: Vec<std::path::PathBuf> = Vec::new();
  if let Ok(raw) = std::env::var("COMMAND_ROOM_FP_CHROMIUM") {
    let p = std::path::PathBuf::from(raw.trim().trim_matches('"'));
    if p.is_file() {
      out.push(p);
    }
  }
  if let Some(cfg) = fp_app_config_dir() {
    if let Ok(raw) = std::fs::read_to_string(cfg.join(".fp_active_kernel")) {
      let p = std::path::PathBuf::from(raw.trim().trim_matches('"'));
      if p.is_file() {
        out.push(p);
      }
    }
  }
  if let Ok(exe) = std::env::current_exe() {
    if let Some(dir) = exe.parent() {
      out.push(dir.join(FP_KERNEL_INSTALL_DIR_NAME).join("chrome.exe"));
    }
  }
  if let Ok(local) = std::env::var("LOCALAPPDATA") {
    out.push(
      std::path::PathBuf::from(local)
        .join(FP_KERNEL_INSTALL_DIR_NAME)
        .join("chrome.exe"),
    );
  }
  out.push(std::path::PathBuf::from(format!(
    r"C:\Program Files\{}\chrome.exe",
    FP_KERNEL_INSTALL_DIR_NAME
  )));
  out
}

/// v34：读内核目录里的 `<version>.manifest` 文件名拿版本号（Moltskin 官方 SxS 清单，如 `159.0.8154.59.manifest`）。
fn fp_kernel_manifest_version_in_dir(dir: &std::path::Path) -> Option<String> {
  let entries = std::fs::read_dir(dir).ok()?;
  for entry in entries.flatten() {
    let name = entry.file_name().to_string_lossy().to_string();
    if let Some(stem) = name.strip_suffix(".manifest") {
      if let Some(v) = extract_version_like(stem) {
        return Some(v);
      }
    }
  }
  None
}

#[cfg(windows)]
mod pe_file_version {
  //! 只读查询 Windows PE 的 VS_FIXEDFILEINFO 版本资源（version.dll），绝不改写文件。
  use std::ffi::c_void;

  #[repr(C)]
  struct VsFixedFileInfo {
    dw_signature: u32,
    dw_struc_version: u32,
    dw_file_version_ms: u32,
    dw_file_version_ls: u32,
    dw_product_version_ms: u32,
    dw_product_version_ls: u32,
    dw_file_flags_mask: u32,
    dw_file_flags: u32,
    dw_file_os: u32,
    dw_file_type: u32,
    dw_file_subtype: u32,
    dw_file_date_ms: u32,
    dw_file_date_ls: u32,
  }

  #[link(name = "version")]
  extern "system" {
    fn GetFileVersionInfoSizeW(lptstr_filename: *const u16, lpdw_handle: *mut u32) -> u32;
    fn GetFileVersionInfoW(
      lptstr_filename: *const u16,
      dw_handle: u32,
      dw_len: u32,
      lp_data: *mut c_void,
    ) -> i32;
    fn VerQueryValueW(
      p_block: *const c_void,
      lp_sub_block: *const u16,
      lplp_buffer: *mut *mut c_void,
      pu_len: *mut u32,
    ) -> i32;
  }

  pub fn read_file_version(path: &std::path::Path) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = path
      .as_os_str()
      .encode_wide()
      .chain(std::iter::once(0))
      .collect();
    unsafe {
      let mut handle: u32 = 0;
      let size = GetFileVersionInfoSizeW(wide.as_ptr(), &mut handle);
      if size == 0 {
        return None;
      }
      let mut buf = vec![0u8; size as usize];
      if GetFileVersionInfoW(wide.as_ptr(), 0, size, buf.as_mut_ptr() as *mut c_void) == 0 {
        return None;
      }
      let root: Vec<u16> = "\\".encode_utf16().chain(std::iter::once(0)).collect();
      let mut ptr: *mut c_void = std::ptr::null_mut();
      let mut len: u32 = 0;
      if VerQueryValueW(
        buf.as_ptr() as *const c_void,
        root.as_ptr(),
        &mut ptr,
        &mut len,
      ) == 0
        || ptr.is_null()
        || (len as usize) < std::mem::size_of::<VsFixedFileInfo>()
      {
        return None;
      }
      let info = &*(ptr as *const VsFixedFileInfo);
      if info.dw_signature != 0xFEEF_04BD {
        return None;
      }
      let hi = |x: u32| x >> 16;
      let lo = |x: u32| x & 0xFFFF;
      let product = format!(
        "{}.{}.{}.{}",
        hi(info.dw_product_version_ms),
        lo(info.dw_product_version_ms),
        hi(info.dw_product_version_ls),
        lo(info.dw_product_version_ls)
      );
      let file = format!(
        "{}.{}.{}.{}",
        hi(info.dw_file_version_ms),
        lo(info.dw_file_version_ms),
        hi(info.dw_file_version_ls),
        lo(info.dw_file_version_ls)
      );
      super::extract_version_like(&product).or_else(|| super::extract_version_like(&file))
    }
  }
}

/// v34：只读探测本机当前生效指纹内核的版本串（如 `159.0.8154.59`）：
/// 1. Windows 下先读 `chrome.exe` 的 PE 版本资源（VS_FIXEDFILEINFO，只读）；
/// 2. 其次读内核目录里的 `.fp_kernel_tag`（升级/切换内核时写入的版本标记）；
/// 3. 再次看同目录的 `<version>.manifest` 文件名（Moltskin 官方 SxS 清单）；
/// 4. 都读不到返回 None（调用方兜底固定版本 `159.0.8154.59`）。
fn detect_fp_kernel_version() -> Option<String> {
  for exe in fp_kernel_version_probe_candidates() {
    if !exe.is_file() {
      continue;
    }
    let Some(dir) = exe.parent() else {
      continue;
    };
    #[cfg(windows)]
    if let Some(v) = pe_file_version::read_file_version(&exe) {
      return Some(v);
    }
    if let Some(v) = std::fs::read_to_string(dir.join(".fp_kernel_tag"))
      .ok()
      .and_then(|s| extract_version_like(&s))
    {
      return Some(v);
    }
    if let Some(v) = fp_kernel_manifest_version_in_dir(dir) {
      return Some(v);
    }
  }
  None
}

/// v34/v35：当前指纹内核真实版本串（只读探测；非 Windows 端优先用同步来的电脑端版本；读不到兜底 `159.0.8154.59`）。
pub fn current_fp_kernel_version() -> &'static str {
  protocol_kernel_snapshot().version
}

/// v34：当前指纹内核的 Chromium 主版本号（如 `159`）。
pub fn current_fp_kernel_major() -> u32 {
  protocol_kernel_snapshot().major
}

/// v34：与当前指纹内核版本一致的 Windows Chrome User-Agent（`Chrome/<major>.0.0.0`）。
pub fn protocol_chrome_ua() -> &'static str {
  protocol_kernel_snapshot().ua
}

/// v34：与 `protocol_chrome_ua()` 主版本一致的 `sec-ch-ua` 请求头值。
pub fn protocol_sec_ch_ua() -> &'static str {
  protocol_kernel_snapshot().sec_ch_ua
}

/// v34：把动态 Windows Chrome 的 4 个头（User-Agent / sec-ch-ua / sec-ch-ua-mobile / sec-ch-ua-platform）
/// 写入给定 HeaderMap（已存在的同名头会被覆盖）。
pub fn insert_protocol_chrome_headers(headers: &mut reqwest::header::HeaderMap) {
  headers.insert(
    reqwest::header::USER_AGENT,
    reqwest::header::HeaderValue::from_static(protocol_chrome_ua()),
  );
  headers.insert(
    reqwest::header::HeaderName::from_static("sec-ch-ua"),
    reqwest::header::HeaderValue::from_static(protocol_sec_ch_ua()),
  );
  headers.insert(
    reqwest::header::HeaderName::from_static("sec-ch-ua-mobile"),
    reqwest::header::HeaderValue::from_static("?0"),
  );
  headers.insert(
    reqwest::header::HeaderName::from_static("sec-ch-ua-platform"),
    reqwest::header::HeaderValue::from_static("\"Windows\""),
  );
}

/// v34：返回只含上述 4 个动态 Windows Chrome 头的 HeaderMap。
pub fn protocol_chrome_headers() -> reqwest::header::HeaderMap {
  let mut h = reqwest::header::HeaderMap::new();
  insert_protocol_chrome_headers(&mut h);
  h
}

#[cfg(test)]
mod protocol_version_tests {
  use super::*;

  #[test]
  fn extracts_version_from_tag_manifest_and_ua() {
    assert_eq!(extract_version_like("159.0.8154.59"), Some("159.0.8154.59".to_string()));
    assert_eq!(
      extract_version_like("159.0.8154.113.manifest"),
      Some("159.0.8154.113".to_string())
    );
    assert_eq!(
      extract_version_like("Chrome/148.0.0.0 Safari"),
      Some("148.0.0.0".to_string())
    );
    assert_eq!(extract_version_like("no version here"), None);
  }

  #[test]
  fn dynamic_ua_matches_kernel_major() {
    let major = current_fp_kernel_major();
    assert!(major >= 60, "major={major}");
    let ua = protocol_chrome_ua();
    assert!(
      ua.contains(&format!("Chrome/{major}.0.0.0")),
      "UA 必须与内核主版本一致: {ua}"
    );
    assert!(ua.contains("Windows NT 10.0; Win64; x64"), "UA 必须是 Windows: {ua}");
    assert!(
      protocol_sec_ch_ua().contains(&format!("v=\"{major}\"")),
      "sec-ch-ua 必须与内核主版本一致: {}",
      protocol_sec_ch_ua()
    );
    let h = protocol_chrome_headers();
    assert_eq!(
      h.get(reqwest::header::USER_AGENT).and_then(|v| v.to_str().ok()),
      Some(ua)
    );
    assert_eq!(
      h.get("sec-ch-ua-mobile").and_then(|v| v.to_str().ok()),
      Some("?0")
    );
    assert_eq!(
      h.get("sec-ch-ua-platform").and_then(|v| v.to_str().ok()),
      Some("\"Windows\"")
    );
  }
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
  pub fn resolve_seed(uuid: &str, profile_dir: &Path) -> u32 {
    crate::fp_browser::read_seed_override(profile_dir).unwrap_or_else(|| seed_for_uuid(uuid))
  }
  pub fn is_detached(_uuid: &str) -> bool {
    false
  }
  pub fn is_running(_uuid: &str) -> bool {
    false
  }
  pub fn has_cdp(_uuid: &str) -> bool {
    false
  }
  pub fn set_detached(_uuid: &str, _detached: bool) -> Result<bool, String> {
    Err("仅 Windows 支持指纹浏览器窗口模式切换".to_string())
  }
  pub fn clear_pending_detached(_uuid: &str) {}
  pub fn clear_pending_native(_uuid: &str) {}
  pub fn is_native_window(_uuid: &str) -> bool {
    false
  }
  pub fn prepare_native_detach(_uuid: &str) {}
  pub fn prepare_redock(_uuid: &str) {}
  pub fn sleep_account(_uuid: &str) -> Result<bool, String> {
    Ok(false)
  }
  pub fn sleep_account_sync(_uuid: &str) -> Result<bool, String> {
    Ok(false)
  }
  pub fn rotate_seed(_uuid: &str, _profile_dir: &Path) -> Result<u32, String> {
    Err("仅 Windows 支持换新指纹".to_string())
  }
  pub fn is_external(_uuid: &str) -> bool {
    false
  }
  /// v27（问题 #5）：主屏活跃账号集合（非 Windows 无内核贴靠窗口，返回空）。
  pub fn active_stage_uuids() -> Vec<String> {
    Vec::new()
  }
  pub fn note_view_state(_uuid: &str, _visible: bool, _rect: Option<(i32, i32, i32, i32)>) {}
  /// v32.3 路线B：非 Windows 无独立指纹浏览器窗口可置顶。
  pub fn focus_account_window(_uuid: &str) -> bool {
    false
  }
  /// v32.3：非 Windows 无主窗口无边框自定义缩放。
  pub fn os_resize_begin(_hwnd: isize, _dir: &str) -> Result<(), String> {
    Ok(())
  }
  pub fn os_resize_step() -> Result<(), String> {
    Ok(())
  }
  /// v33.0：非 Windows 无主窗口 HTMAXBUTTON 子类化。
  pub fn ensure_main_subclass(_hwnd: isize) {}
  /// v35.2：非 Windows 无最大化按钮命中测试，忽略 UI 缩放同步。
  pub fn set_hittest_ui_zoom_percent(_percent: u16) {}
  pub fn os_resize_end() -> Result<(), String> {
    Ok(())
  }
  pub fn update_auto_approve(_enabled: bool) {}
  pub fn close_account(_uuid: &str) {}
  pub fn close_account_async(_uuid: &str) {}
  pub fn close_all() {}
  /// v30（问题 #7/#8）：非 Windows 无指纹内核资料目录/旧内核，返回空统计。
  pub fn clear_fp_browser_cache(_app_data_dir: &Path) -> crate::fp_browser::FpCacheClearResult {
    crate::fp_browser::FpCacheClearResult::default()
  }
  pub fn scan_old_fp_kernels(_app_data_dir: &Path) -> crate::fp_browser::OldKernelScan {
    crate::fp_browser::OldKernelScan::default()
  }
  pub fn remove_old_fp_kernels(_app_data_dir: &Path) -> crate::fp_browser::OldKernelRemoveResult {
    crate::fp_browser::OldKernelRemoveResult::default()
  }
  /// v31.17：非 Windows 无本地指纹内核可列。
  pub fn list_installed_fp_kernels() -> crate::fp_browser::InstalledKernelList {
    crate::fp_browser::InstalledKernelList::default()
  }
  /// v31.17：非 Windows 不支持切换内核。
  pub fn switch_fp_kernel(_path: &str) -> Result<crate::fp_browser::InstalledKernelList, String> {
    Err("仅 Windows 支持切换指纹内核".to_string())
  }
  /// v33.1：非 Windows 无独立原生浏览器窗口实例。
  pub fn running_native_window_keys() -> Vec<String> {
    Vec::new()
  }
  /// v33.2：非 Windows 无独立原生浏览器窗口实例。
  pub fn running_web_uuids() -> Vec<String> {
    Vec::new()
  }
  /// v33.2：非 Windows 无运行窗口事件。
  pub fn notify_running_web_changed() {}
  /// v29（问题 #7）：非 Windows 无贴靠轮询线程，空实现。
  pub fn wake_poller() {}
  /// v29（问题 #1）：非 Windows 无指纹内核待注入 Cookie 队列，空实现。
  pub fn set_pending_imported_cookies(
    _uuid: &str,
    _specs: &[crate::platform::ImportedCookieSpec],
  ) {
  }
  pub fn pending_imported_cookies_for(_uuid: &str) -> Vec<crate::platform::ImportedCookieSpec> {
    Vec::new()
  }
  pub fn clear_pending_imported_cookies(_uuid: &str) {}
  pub async fn flush_cookie_sync(_uuid: &str) {}
  /// v24：从 148 内核实时读取账号 Cookie（非 Windows 无实现）。
  pub async fn live_cookie_specs(
    _profile_dir: &Path,
    _uuid: &str,
    _provider_id: &str,
  ) -> Option<Vec<crate::platform::ImportedCookieSpec>> {
    None
  }
  /// v24：作废旧 Cookie 同步任务（非 Windows 无实现）。
  pub fn invalidate_cookie_session(_uuid: &str) {}
  /// v24：注销账号内核会话（非 Windows 无实现）。
  pub fn purge_account_kernel_session(_uuid: &str) {}
  /// v23：记录主窗口 AppHandle（非 Windows 无实现）。
  pub fn set_app_handle(_app: &tauri::AppHandle) {}
  /// v23：直接读取 fp-chromium 完整 Cookie 并构造入口 URL 的协议请求头（非 Windows 无实现）。
  pub async fn protocol_cookie_header(
    _uuid: &str,
    _provider_id: &str,
    _entry_url: &str,
  ) -> Option<String> {
    None
  }
  /// v23：协议模式缺 Cookie 时用隐藏 CDP 内核兜底读取请求头（非 Windows 无实现）。
  pub async fn rescue_protocol_cookie_header(
    _app: &tauri::AppHandle,
    _uuid: &str,
    _provider_id: &str,
    _entry_url: &str,
  ) -> Option<String> {
    None
  }
  /// v23：内核页面同源代发（非 Windows 无实现）。
  pub async fn cdp_page_fetch(
    _uuid: &str,
    _method: &str,
    _url: &str,
    _headers: &[(String, String)],
    _body: Option<&[u8]>,
  ) -> Result<crate::fp_browser::CdpFetchResponse, String> {
    Err("仅 Windows 支持内核页面代发".to_string())
  }
  /// v22：刷新/恢复指定账号的指纹浏览器页面（非 Windows 无实现）。
  pub async fn reload_fp_account(_app: &tauri::AppHandle, _uuid: &str) -> Result<(), String> {
    Ok(())
  }
  /// v22：让轮询线程强制重新贴靠/显示该账号窗口（非 Windows 无实现）。
  pub fn resync_account(_uuid: &str) {}
  pub fn mark_attach_in_flight(_uuid: &str) {}
  pub fn clear_attach_in_flight(_uuid: &str) {}
  pub fn attach_in_flight(_uuid: &str) -> bool {
    false
  }
  pub struct AttachInFlightGuard;
  impl AttachInFlightGuard {
    pub fn new(_uuid: &str) -> Self {
      Self
    }
  }
  pub fn set_split_layout(
    _mode: u32,
    _view_w: f64,
    _view_h: f64,
    _slots: Vec<(String, Option<(f64, f64, f64, f64)>)>,
    _single: Option<(String, Option<(f64, f64, f64, f64)>)>,
    _pinned: Vec<String>,
  ) {
  }
  /// v19：非 Windows 平台没有分屏贴靠窗口，恒为单窗模式。
  pub fn split_mode() -> u32 {
    1
  }
  /// v22：该账号当前是否钉在右侧舞台上（非 Windows 无贴靠窗口，恒为 false）。
  pub fn is_account_pinned_on_stage(_uuid: &str) -> bool {
    false
  }
  pub fn set_auth_view(
    _uuid: &str,
    _visible: bool,
    _rect: Option<(f64, f64, f64, f64)>,
    _view: (f64, f64),
  ) {
  }
  pub fn open_auth_window(
    _app: &tauri::AppHandle,
    _uuid: &str,
    _url: &str,
    _profile_dir: Option<&std::path::Path>,
    _proxy_url: Option<&url::Url>,
    _provider_id: Option<&str>,
    _timezone: Option<&str>,
    _launch_lang: Option<&str>,
  ) -> Result<bool, String> {
    Ok(false)
  }
  pub async fn reload_auth_window(
    _app: &tauri::AppHandle,
    _uuid: &str,
    _native: bool,
  ) -> Result<bool, String> {
    Ok(false)
  }
  pub fn close_auth_window(_uuid: &str) {}
  /// v35.3：非 Windows 暂无 Moltskin 授权窗口资料目录（保留同名接口供条件编译）。
  pub fn auth_window_profile_dir(uuid: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("account-{}", uuid.trim()))
  }
  /// v35.3：非 Windows 不支持从 Moltskin 资料目录只读同步登录 Cookie。
  pub fn read_login_cookies_from_disk(
    _profile_dir: &std::path::Path,
    _uuid: &str,
    _provider_id: &str,
    _entry_url: &str,
  ) -> Result<(String, Vec<crate::platform::ImportedCookieSpec>, String), String> {
    Err("仅 Windows 支持从 Moltskin 指纹浏览器资料目录同步登录 Cookie".to_string())
  }
  /// V1.1.14：非 Windows 无 Moltskin 资料目录，恒返回 Err。
  pub fn read_login_cookie_specs_from_disk(
    _profile_dir: &std::path::Path,
    _uuid: &str,
    _provider_id: &str,
  ) -> Result<(Vec<crate::platform::ImportedCookieSpec>, String), String> {
    Err("仅 Windows 支持从 Moltskin 指纹浏览器资料目录同步登录 Cookie".to_string())
  }
  pub fn open_url_with_kernel(
    _url: &str,
    _account_uuid: Option<&str>,
    _profile_dir: Option<&std::path::Path>,
    _proxy_url: Option<&url::Url>,
  ) -> Result<bool, String> {
    Ok(false)
  }
  pub fn should_show_fp_active_notice() -> bool {
    false
  }
  pub fn check_kernel_status() -> crate::fp_browser::FpKernelStatus {
    crate::fp_browser::FpKernelStatus {
      installed: false,
      path: None,
      dir: None,
      supported: false,
      version: None,
      asset_tag: None,
      pinned_version: crate::fp_browser::FP_KERNEL_PINNED_TAG.to_string(),
      needs_upgrade: false,
    }
  }
  pub async fn install_kernel(_app: &tauri::AppHandle) -> Result<crate::fp_browser::FpKernelStatus, String> {
    Err("仅 Windows 支持安装 Moltskin 159.0.8154.59 指纹内核".to_string())
  }
  pub async fn check_kernel_update() -> Result<crate::fp_browser::FpKernelUpdateInfo, String> {
    Err("仅 Windows 支持检查指纹内核更新".to_string())
  }
  pub async fn install_kernel_update(
    _app: &tauri::AppHandle,
    _download_url: &str,
    _asset_name: &str,
    _expected_sha256: Option<&str>,
  ) -> Result<crate::fp_browser::FpKernelStatus, String> {
    Err("仅 Windows 支持安装指纹内核更新".to_string())
  }
}

#[cfg(not(windows))]
pub use stub::*;

/// 协议账号（Cue/Hark/Dot/Gemini 等）外部 OAuth 授权窗口在指纹浏览器状态表里的实例键：
/// `auth:<uuid>`。授权窗口使用该账号独立的资料目录 `account-<uuid>`、指纹种子与代理，
/// 与账号网页主窗口（键为 `<uuid>`）互不干扰，并由前端 `set_fp_auth_view` 提供的矩形内嵌贴靠。
pub fn auth_instance_key(uuid: &str) -> String {
  format!("auth:{}", uuid.trim())
}

// ---------- v35.5：统一五档「语言」控件（跟随系统 / 跟随代理 / 英文 / 日文 / 手填 BCP-47 语言码） ----------
/// 存储值约定：`"system"` = 跟随系统；`"proxy"` = 跟随代理出口国家/时区；其余为标准化 BCP-47 语言码
/// （如 `"en-US"`、`"ja-JP"`、`"zh-CN"`）。旧版 v35.3/v35.4 的 `"en"` 自动归一为 `"en-US"`。
pub const LAUNCH_LANG_SYSTEM: &str = "system";
pub const LAUNCH_LANG_PROXY: &str = "proxy";

/// 未手动设置时平台的默认启动语言：内置 AI 平台（cue / hark / muse / dot / gemini）默认英文 `--lang=en-US`；
/// 其他平台（outlook / grok / instinct / 小豆 / 所有自定义平台）默认跟随系统语言（中文 Win11 即中文启动）。
pub fn default_provider_launch_lang(provider_id: &str) -> &'static str {
  match provider_id.trim().to_ascii_lowercase().as_str() {
    "cue" | "hark" | "muse" | "dot" | "gemini" => "en-US",
    _ => LAUNCH_LANG_SYSTEM,
  }
}

/// 校验并标准化 BCP-47 语言码（如 `zh-cn` → `zh-CN`、`pt-br` → `pt-BR`、`zh-hans-cn` → `zh-Hans-CN`）。
/// 非法值（含空白、参数注入、超长）返回 None，绝不把用户输入原样拼进 `--lang=`。
pub fn normalize_launch_lang_code(raw: &str) -> Option<String> {
  let v = raw.trim().replace('_', "-");
  if v.is_empty() || v.len() > 32 {
    return None;
  }
  let parts: Vec<&str> = v.split('-').collect();
  if parts.is_empty() || parts.len() > 4 {
    return None;
  }
  let primary = parts[0];
  if !(2..=3).contains(&primary.len()) || !primary.bytes().all(|b| b.is_ascii_alphabetic()) {
    return None;
  }
  let mut out: Vec<String> = vec![primary.to_ascii_lowercase()];
  for part in &parts[1..] {
    if !(2..=8).contains(&part.len()) || !part.bytes().all(|b| b.is_ascii_alphanumeric()) {
      return None;
    }
    if part.len() == 2 && part.bytes().all(|b| b.is_ascii_alphabetic()) {
      out.push(part.to_ascii_uppercase());
    } else if part.len() == 4 && part.bytes().all(|b| b.is_ascii_alphabetic()) {
      let mut chars = part.chars();
      let first = chars.next().map(|c| c.to_ascii_uppercase()).unwrap_or_default();
      out.push(format!("{first}{}", chars.as_str().to_ascii_lowercase()));
    } else {
      out.push(part.to_ascii_lowercase());
    }
  }
  Some(out.join("-"))
}

/// 规范化用户选择的启动语言设置：`system` / `proxy` / `en`(=en-US) / `ja`(=ja-JP) / 任意合法 BCP-47；
/// 非法值回退 `system`（跟随系统）。返回规范存储值。
pub fn normalize_provider_launch_lang(raw: &str) -> String {
  let v = raw.trim();
  if v.is_empty()
    || v.eq_ignore_ascii_case("system")
    || v.eq_ignore_ascii_case("跟随系统")
  {
    return LAUNCH_LANG_SYSTEM.to_string();
  }
  if v.eq_ignore_ascii_case("proxy")
    || v.eq_ignore_ascii_case("follow-proxy")
    || v.eq_ignore_ascii_case("follow_proxy")
    || v.eq_ignore_ascii_case("跟随代理")
  {
    return LAUNCH_LANG_PROXY.to_string();
  }
  if v.eq_ignore_ascii_case("en") || v.eq_ignore_ascii_case("en-US") {
    return "en-US".to_string();
  }
  if v.eq_ignore_ascii_case("ja") || v.eq_ignore_ascii_case("ja-JP") {
    return "ja-JP".to_string();
  }
  normalize_launch_lang_code(v).unwrap_or_else(|| LAUNCH_LANG_SYSTEM.to_string())
}

/// 设置值的界面/提示文案（中文）。
pub fn launch_lang_display_label(setting: &str) -> String {
  match setting {
    LAUNCH_LANG_SYSTEM => "跟随系统".to_string(),
    LAUNCH_LANG_PROXY => "跟随代理".to_string(),
    "en-US" => "英文 en-US".to_string(),
    "ja-JP" => "日文 ja-JP".to_string(),
    other => format!("手填 {other}"),
  }
}

/// 「跟随代理」：按代理出口国家码映射浏览器语言（直连或未识别返回 None → 跟随系统不传 `--lang`）。
pub fn lang_for_country_code(code: &str) -> Option<&'static str> {
  match code.trim().to_ascii_uppercase().as_str() {
    "JP" => Some("ja-JP"),
    "US" | "GB" | "CA" | "AU" | "SG" => Some("en-US"),
    "HK" | "TW" => Some("zh-TW"),
    "CN" => Some("zh-CN"),
    "KR" => Some("ko-KR"),
    "DE" => Some("de-DE"),
    "FR" => Some("fr-FR"),
    "ES" => Some("es-ES"),
    "BR" => Some("pt-BR"),
    "RU" => Some("ru-RU"),
    "TH" => Some("th-TH"),
    "ID" => Some("id-ID"),
    _ => None,
  }
}

/// 「跟随代理」：复用账号已探测到的代理出口 IANA 时区（v34 自动时区）反推国家并映射浏览器语言。
/// 直连或未识别地区返回 None → 跟随系统不传 `--lang`。
pub fn lang_for_proxy_timezone(timezone: &str) -> Option<&'static str> {
  let tz = timezone.trim().to_ascii_lowercase();
  if tz.is_empty() {
    return None;
  }
  match tz.as_str() {
    "asia/tokyo" => Some("ja-JP"),
    "asia/seoul" => Some("ko-KR"),
    "asia/hong_kong" | "asia/macau" | "asia/taipei" => Some("zh-TW"),
    "asia/shanghai" | "asia/chongqing" | "asia/harbin" | "asia/urumqi" => Some("zh-CN"),
    "asia/singapore" => Some("en-US"),
    "asia/bangkok" => Some("th-TH"),
    "asia/jakarta" | "asia/pontianak" | "asia/makassar" | "asia/jayapura" => Some("id-ID"),
    "europe/berlin" | "europe/busingen" => Some("de-DE"),
    "europe/paris" | "europe/monaco" => Some("fr-FR"),
    "europe/madrid" | "africa/ceuta" => Some("es-ES"),
    "europe/moscow" | "europe/samara" | "europe/volgograd" | "asia/yekaterinburg"
    | "asia/novosibirsk" | "asia/krasnoyarsk" | "asia/irkutsk" | "asia/vladivostok" => {
      Some("ru-RU")
    }
    "america/sao_paulo" | "america/fortaleza" | "america/recife" | "america/manaus"
    | "america/belem" | "america/bahia" => Some("pt-BR"),
    "europe/london" | "europe/dublin" | "europe/isle_of_man" => Some("en-US"),
    "america/new_york" | "america/chicago" | "america/denver" | "america/los_angeles"
    | "america/phoenix" | "america/anchorage" | "america/honolulu" | "america/detroit"
    | "america/indianapolis" | "america/indiana/indianapolis" | "america/louisville"
    | "america/boise" | "america/toronto" | "america/vancouver" | "america/edmonton"
    | "america/winnipeg" | "america/halifax" | "america/montreal" | "america/regina"
    | "america/st_johns" | "america/whitehorse" | "america/yellowknife" | "america/iqaluit" => {
      Some("en-US")
    }
    _ if tz.starts_with("australia/") => Some("en-US"),
    _ => None,
  }
}

/// 生成最终 `--lang=` 取值（None = 不传 `--lang`，跟随系统）：
/// 账号级 `launch_lang` 优先于平台级设置；`跟随代理` → 按账号代理出口时区反推语言。
pub fn resolve_launch_lang_flag(
  account_launch_lang: Option<&str>,
  provider_id: &str,
  timezone: Option<&str>,
) -> Option<String> {
  let setting = match account_launch_lang.map(str::trim).filter(|s| !s.is_empty()) {
    Some(v) => normalize_provider_launch_lang(v),
    None => effective_provider_launch_lang(provider_id),
  };
  if setting == LAUNCH_LANG_SYSTEM {
    return None;
  }
  if setting == LAUNCH_LANG_PROXY {
    return timezone.and_then(lang_for_proxy_timezone).map(str::to_string);
  }
  Some(setting)
}

static PROVIDER_LAUNCH_LANG_OVERRIDES: std::sync::OnceLock<
  std::sync::RwLock<std::collections::BTreeMap<String, String>>,
> = std::sync::OnceLock::new();

fn provider_launch_lang_store() -> &'static std::sync::RwLock<std::collections::BTreeMap<String, String>> {
  PROVIDER_LAUNCH_LANG_OVERRIDES.get_or_init(|| {
    std::sync::RwLock::new(std::collections::BTreeMap::new())
  })
}

/// 启动 / 修改 / 云端恢复设置时同步这份内存表，供同步函数 launch_account_page / open_auth_window 直接读取。
pub fn set_provider_launch_lang_overrides(map: std::collections::BTreeMap<String, String>) {
  if let Ok(mut w) = provider_launch_lang_store().write() {
    *w = map;
  }
}

/// 该平台当前生效的启动语言设置（`system` / `proxy` / BCP-47 语言码）。
pub fn effective_provider_launch_lang(provider_id: &str) -> String {
  let trimmed = provider_id.trim();
  if trimmed.is_empty() {
    return LAUNCH_LANG_SYSTEM.to_string();
  }
  if let Ok(g) = provider_launch_lang_store().read() {
    if let Some(v) = g.get(trimmed) {
      if !v.trim().is_empty() {
        return normalize_provider_launch_lang(v);
      }
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower != trimmed {
      if let Some(v) = g.get(&lower) {
        if !v.trim().is_empty() {
          return normalize_provider_launch_lang(v);
        }
      }
    }
  }
  default_provider_launch_lang(trimmed).to_string()
}

// ---------- v36：全平台 & 全账号「独立手机指纹环境」切换 ----------
// ---------- v36.1：手机指纹内核集中管理（设置 → 手机指纹内核）并修复 v36 手机参数名 ----------
// 铁律：环境解析结果为「桌面」时，本模块传给 Moltskin 159 的启动参数与 v35.5 逐字节一致（不追加任何新参数）。

pub const BROWSER_ENV_DESKTOP: &str = "desktop";
pub const BROWSER_ENV_MOBILE: &str = "mobile";
pub const BROWSER_ENV_FOLLOW: &str = "follow";

/// v36.1：手机指纹内核集中配置（当前默认手机预设 + 预设列表）持久化文件名。
pub const MOBILE_KERNEL_PREF_FILE: &str = "fp_mobile_kernel.json";
/// v36.1：Moltskin-Browser 官方仓库 raw 文件地址（仅在用户点「获取官方推荐」时联网读取一次，平时绝不后台联网）。
pub const MOLTSKIN_OFFICIAL_PRESETS_URL: &str =
  "https://raw.githubusercontent.com/yushui2022/Moltskin-Browser/main/moltskin/services/core/chromium_presets.py";
pub const MOLTSKIN_OFFICIAL_CONFIG_URL: &str =
  "https://raw.githubusercontent.com/yushui2022/Moltskin-Browser/main/moltskin/services/core/config.py";

/// 规范化浏览器环境取值：`follow`（跟随平台默认）/ `desktop` / `mobile`。
pub fn normalize_browser_env_mode(raw: &str) -> String {
  let v = raw.trim().to_ascii_lowercase();
  match v.as_str() {
    "desktop" | "桌面" | "pc" => BROWSER_ENV_DESKTOP.to_string(),
    "mobile" | "phone" | "手机" => BROWSER_ENV_MOBILE.to_string(),
    _ => BROWSER_ENV_FOLLOW.to_string(),
  }
}

/// v36.1：手机屏幕规格变体（来自 Moltskin 官方 chromium_presets 的 `screen_window_pairs`）。
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MobileScreenVariant {
  /// `--moltskin-screen-metrics` 完整取值：`412x915x24@2.625|412x915`（`|` 后为屏幕可用工作区）。
  pub screen_metrics: String,
  /// `--window-size` 取值：`412,915`。
  pub window_size: String,
}

/// v36.1：一套手机指纹预设（全软件统一在「设置 → 手机指纹内核」里管理）。
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MobileKernelPreset {
  pub id: String,
  pub label: String,
  /// 来自 Moltskin-Browser 官方 `chromium_presets.py` 的预设（界面显示「官方」徽标）。
  #[serde(default)]
  pub official: bool,
  /// 内置预设（点「恢复内置默认预设」可找回；官方联网拉取的 / 手动新建的不算内置）。
  #[serde(default)]
  pub builtin: bool,
  /// 来源：`builtin` / `official` / `manual`。
  #[serde(default)]
  pub source: String,
  /// `--moltskin-platform=`：如 `android:15.0.0:arm64:Pixel 9` / `ios:18.2:arm64`。
  pub platform: String,
  /// `--moltskin-webgl-vendor=`：如 `ARM` / `Qualcomm` / `Apple Inc.`。
  pub webgl_vendor: String,
  /// `--moltskin-webgl-renderer=`：如 `Mali-G715` / `Adreno (TM) 740` / `Apple GPU`。
  pub webgl_renderer: String,
  /// `--moltskin-webgpu-vendor=`：如 `arm` / `qualcomm` / `apple`。
  pub webgpu_vendor: String,
  /// `--moltskin-webgpu-architecture=`：如 `valhall` / `adreno-7xx` / `metal-3`。
  pub webgpu_architecture: String,
  /// `--moltskin-screen-metrics=`：如 `412x915x24@2.625|412x915`。
  pub screen_metrics: String,
  /// `--window-size=`：如 `412,915`。
  pub window_size: String,
  /// `--moltskin-hardware-concurrency=`。
  pub concurrency: u32,
  /// `--moltskin-device-memory=`。
  pub memory: u32,
  /// `--user-agent=`（留空 = 自动按 platform 与内核主版本生成 Moltskin 官方缩减 UA）。
  #[serde(default)]
  pub user_agent: String,
  /// 官方屏幕尺寸变体（内置预设各 2 个；手动编辑可为空）。
  #[serde(default)]
  pub variants: Vec<MobileScreenVariant>,
}

impl Default for MobileKernelPreset {
  fn default() -> Self {
    Self {
      id: String::new(),
      label: String::new(),
      official: false,
      builtin: false,
      source: "manual".to_string(),
      platform: String::new(),
      webgl_vendor: String::new(),
      webgl_renderer: String::new(),
      webgpu_vendor: String::new(),
      webgpu_architecture: String::new(),
      screen_metrics: String::new(),
      window_size: String::new(),
      concurrency: 8,
      memory: 8,
      user_agent: String::new(),
      variants: Vec::new(),
    }
  }
}

/// v36.1：手机指纹内核集中配置（`%APPDATA%\com.commandroom.app\fp_mobile_kernel.json`）。
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MobileKernelConfig {
  /// 当前默认手机预设 id（所有设为「手机」的账号/平台都套用它）。
  pub default_preset_id: String,
  pub presets: Vec<MobileKernelPreset>,
}

impl Default for MobileKernelConfig {
  fn default() -> Self {
    let presets = builtin_mobile_kernel_presets();
    let default_preset_id = presets
      .first()
      .map(|p| p.id.clone())
      .unwrap_or_else(|| "pixel9".to_string());
    Self {
      default_preset_id,
      presets,
    }
  }
}

/// 构造一个屏幕变体（`screen_metrics` 会自动补齐 `|WxH` 可用工作区，`window_size` 统一为逗号形式）。
fn mobile_screen_variant(screen_metrics: &str, window_size: &str) -> MobileScreenVariant {
  MobileScreenVariant {
    screen_metrics: normalize_screen_metrics_value(screen_metrics).unwrap_or_else(|| screen_metrics.to_string()),
    window_size: normalize_window_size_value(window_size).unwrap_or_else(|| window_size.to_string()),
  }
}

fn mobile_preset_from_parts(
  id: &str,
  label: &str,
  official: bool,
  builtin: bool,
  source: &str,
  platform: &str,
  webgl_vendor: &str,
  webgl_renderer: &str,
  webgpu_vendor: &str,
  webgpu_architecture: &str,
  concurrency: u32,
  memory: u32,
  variants: Vec<MobileScreenVariant>,
) -> MobileKernelPreset {
  let first = variants.first().cloned();
  MobileKernelPreset {
    id: id.to_string(),
    label: label.to_string(),
    official,
    builtin,
    source: source.to_string(),
    platform: platform.to_string(),
    webgl_vendor: webgl_vendor.to_string(),
    webgl_renderer: webgl_renderer.to_string(),
    webgpu_vendor: webgpu_vendor.to_string(),
    webgpu_architecture: webgpu_architecture.to_string(),
    screen_metrics: first.as_ref().map(|v| v.screen_metrics.clone()).unwrap_or_default(),
    window_size: first.as_ref().map(|v| v.window_size.clone()).unwrap_or_default(),
    concurrency,
    memory,
    user_agent: String::new(),
    variants,
  }
}

/// v36.1：内置 5 套手机预设。
/// - 前 4 套逐字段对齐 Moltskin-Browser 官方 `chromium_presets.py`（Android 15 · Pixel 9 / Android 14 · Galaxy S24 /
///   iOS 18 · iPhone 16 Pro / iOS 17 · iPhone 15），界面标「官方」徽标；
/// - 第 5 套「Android 14 · Galaxy S24 Ultra」是最常用的安卓机型补充（按官方参数格式与白名单屏幕尺寸编写，
///   不标「官方」，界面标「常用」）。
pub fn builtin_mobile_kernel_presets() -> Vec<MobileKernelPreset> {
  vec![
    mobile_preset_from_parts(
      "pixel9",
      "Android 15 · Google Pixel 9",
      true,
      true,
      "builtin",
      "android:15.0.0:arm64:Pixel 9",
      "ARM",
      "Mali-G715",
      "arm",
      "valhall",
      8,
      8,
      vec![
        mobile_screen_variant("412x915x24@2.625", "412,915"),
        mobile_screen_variant("360x780x24@3", "360,780"),
      ],
    ),
    mobile_preset_from_parts(
      "galaxy_s24",
      "Android 14 · Galaxy S24",
      true,
      true,
      "builtin",
      "android:14.0.0:arm64:SM-S921B",
      "Qualcomm",
      "Adreno (TM) 740",
      "qualcomm",
      "adreno-7xx",
      8,
      8,
      vec![
        mobile_screen_variant("360x780x24@3", "360,780"),
        mobile_screen_variant("412x915x24@2.625", "412,915"),
      ],
    ),
    mobile_preset_from_parts(
      "iphone16pro",
      "iOS 18 · iPhone 16 Pro",
      true,
      true,
      "builtin",
      "ios:18.2:arm64",
      "Apple Inc.",
      "Apple GPU",
      "apple",
      "metal-3",
      6,
      8,
      vec![
        mobile_screen_variant("393x852x24@3", "393,852"),
        mobile_screen_variant("430x932x24@3", "430,932"),
      ],
    ),
    mobile_preset_from_parts(
      "iphone15",
      "iOS 17 · iPhone 15",
      true,
      true,
      "builtin",
      "ios:17.6:arm64",
      "Apple Inc.",
      "Apple GPU",
      "apple",
      "metal-3",
      6,
      8,
      vec![
        mobile_screen_variant("390x844x24@3", "390,844"),
        mobile_screen_variant("393x852x24@3", "393,852"),
      ],
    ),
    mobile_preset_from_parts(
      "galaxy_s24_ultra",
      "Android 14 · Galaxy S24 Ultra",
      false,
      true,
      "builtin",
      "android:14.0.0:arm64:SM-S928B",
      "Qualcomm",
      "Adreno (TM) 750",
      "qualcomm",
      "adreno-7xx",
      8,
      8,
      vec![
        mobile_screen_variant("412x915x24@2.625", "412,915"),
        mobile_screen_variant("360x780x24@3", "360,780"),
      ],
    ),
  ]
}

fn clean_mobile_token(raw: &str) -> String {
  raw
    .chars()
    .filter(|c| *c != '\r' && *c != '\n' && *c != '\0')
    .map(|c| if c == '\t' { ' ' } else { c })
    .collect::<String>()
    .trim()
    .to_string()
}

/// 解析并规范化 `--moltskin-screen-metrics`：接受 `412x915x24@2.625` 或 `412x915x24@2.625|412x915`，
/// 返回带屏幕可用工作区的标准形式 `WxHxD@DPR|WxH`；值非法时返回 None。
fn normalize_screen_metrics_value(raw: &str) -> Option<String> {
  let v = clean_mobile_token(raw);
  if v.is_empty() {
    return None;
  }
  let at = v.find('@')?;
  let (dims, rest) = v.split_at(at);
  let rest = &rest[1..];
  let dim_parts: Vec<&str> = dims.split('x').collect();
  if dim_parts.len() != 3 {
    return None;
  }
  let width: i32 = dim_parts[0].trim().parse().ok()?;
  let height: i32 = dim_parts[1].trim().parse().ok()?;
  let depth: i32 = dim_parts[2].trim().parse().ok()?;
  let (dpr_text, avail_raw) = match rest.find('|') {
    Some(idx) => (&rest[..idx], Some(rest[idx + 1..].trim().to_string())),
    None => (rest, None),
  };
  let dpr_text = dpr_text.trim();
  let dpr: f64 = dpr_text.parse().ok()?;
  if !(320..=10000).contains(&width)
    || !(240..=10000).contains(&height)
    || !(16..=32).contains(&depth)
    || !(0.5..=4.0).contains(&dpr)
  {
    return None;
  }
  let avail = match avail_raw {
    Some(a) if !a.is_empty() => {
      let parts: Vec<&str> = a.split('x').collect();
      if parts.len() != 2 {
        return None;
      }
      let aw: i32 = parts[0].trim().parse().ok()?;
      let ah: i32 = parts[1].trim().parse().ok()?;
      if aw < 320 || aw > width || ah < 240 || ah > height {
        return None;
      }
      format!("{aw}x{ah}")
    }
    _ => format!("{width}x{height}"),
  };
  Some(format!("{width}x{height}x{depth}@{dpr_text}|{avail}"))
}

/// 解析 `--window-size`：接受 `412,915` 或 `412x915`，统一返回逗号形式 `412,915`。
fn normalize_window_size_value(raw: &str) -> Option<String> {
  let v = clean_mobile_token(raw);
  if v.is_empty() {
    return None;
  }
  let parts: Vec<&str> = if v.contains(',') {
    v.split(',').collect()
  } else if v.contains('x') {
    v.split('x').collect()
  } else {
    return None;
  };
  if parts.len() != 2 {
    return None;
  }
  let w: i32 = parts[0].trim().parse().ok()?;
  let h: i32 = parts[1].trim().parse().ok()?;
  if !(240..=10000).contains(&w) || !(240..=10000).contains(&h) {
    return None;
  }
  Some(format!("{w},{h}"))
}

/// 宽松净化单套手机预设：参数不完整 / 格式非法时返回 None（读取旧配置时丢弃该条）。
fn sanitize_mobile_preset(mut p: MobileKernelPreset) -> Option<MobileKernelPreset> {
  let platform = clean_mobile_token(&p.platform);
  let vendor = clean_mobile_token(&p.webgl_vendor);
  let renderer = clean_mobile_token(&p.webgl_renderer);
  if platform.is_empty() || vendor.is_empty() || renderer.is_empty() {
    return None;
  }
  if [platform.as_str(), vendor.as_str(), renderer.as_str()]
    .iter()
    .any(|s| s.to_ascii_lowercase().contains("moltskin"))
  {
    return None;
  }
  let screen_metrics = normalize_screen_metrics_value(&p.screen_metrics)?;
  let window_size = normalize_window_size_value(&p.window_size)?;
  let mut variants: Vec<MobileScreenVariant> = Vec::new();
  for v in p.variants.drain(..) {
    if let (Some(sm), Some(ws)) = (
      normalize_screen_metrics_value(&v.screen_metrics),
      normalize_window_size_value(&v.window_size),
    ) {
      let item = MobileScreenVariant {
        screen_metrics: sm,
        window_size: ws,
      };
      if !variants.contains(&item) {
        variants.push(item);
      }
    }
  }
  let mut webgpu_vendor = clean_mobile_token(&p.webgpu_vendor);
  let mut webgpu_architecture = clean_mobile_token(&p.webgpu_architecture);
  if [webgpu_vendor.as_str(), webgpu_architecture.as_str()]
    .iter()
    .any(|s| s.to_ascii_lowercase().contains("moltskin"))
  {
    webgpu_vendor.clear();
    webgpu_architecture.clear();
  }
  let mut user_agent = clean_mobile_token(&p.user_agent);
  if user_agent.to_ascii_lowercase().contains("moltskin") {
    user_agent.clear();
  }
  let id = clean_mobile_token(&p.id);
  let mut label = clean_mobile_token(&p.label);
  if label.is_empty() {
    label = platform.clone();
  }
  let source = match p.source.trim() {
    "builtin" | "official" | "manual" => p.source.trim().to_string(),
    _ => "manual".to_string(),
  };
  let concurrency = if (1..=64).contains(&p.concurrency) { p.concurrency } else { 8 };
  let memory = if (1..=64).contains(&p.memory) { p.memory } else { 8 };
  Some(MobileKernelPreset {
    id,
    label,
    official: p.official,
    builtin: p.builtin,
    source,
    platform,
    webgl_vendor: vendor,
    webgl_renderer: renderer,
    webgpu_vendor,
    webgpu_architecture,
    screen_metrics,
    window_size,
    concurrency,
    memory,
    user_agent,
    variants,
  })
}

/// 读取手机指纹内核集中配置（`fp_mobile_kernel.json`）；文件缺失 / 损坏时回退内置 5 套。
pub fn read_mobile_kernel_config() -> MobileKernelConfig {
  let raw: MobileKernelConfig = read_fp_json_pref::<MobileKernelConfig>(MOBILE_KERNEL_PREF_FILE);
  let mut presets: Vec<MobileKernelPreset> = Vec::new();
  let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
  for p in raw.presets {
    let Some(mut clean) = sanitize_mobile_preset(p) else {
      continue;
    };
    if clean.id.is_empty() || seen.contains(&clean.id) {
      let mut n = presets.len() + 1;
      let mut candidate = format!("mobile-{n}");
      while seen.contains(&candidate) {
        n += 1;
        candidate = format!("mobile-{n}");
      }
      clean.id = candidate;
    }
    seen.insert(clean.id.clone());
    presets.push(clean);
  }
  if presets.is_empty() {
    return MobileKernelConfig::default();
  }
  let mut default_preset_id = clean_mobile_token(&raw.default_preset_id);
  if !seen.contains(&default_preset_id) {
    default_preset_id = presets[0].id.clone();
  }
  MobileKernelConfig {
    default_preset_id,
    presets,
  }
}

/// 严格校验并保存手机指纹内核集中配置（参数非法时返回中文错误，不写盘）。
pub fn write_mobile_kernel_config(cfg: MobileKernelConfig) -> Result<MobileKernelConfig, String> {
  let mut presets: Vec<MobileKernelPreset> = Vec::new();
  for p in cfg.presets {
    let label = if p.label.trim().is_empty() {
      p.platform.trim().to_string()
    } else {
      p.label.trim().to_string()
    };
    let Some(clean) = sanitize_mobile_preset(p) else {
      return Err(format!(
        "手机预设「{label}」参数不完整或格式无效：请检查 platform、webglVendor、webglRenderer、screenMetrics（如 412x915x24@2.625|412x915）与 windowSize（如 412,915）"
      ));
    };
    presets.push(clean);
  }
  if presets.is_empty() {
    return Err("至少需要保留一套手机预设".to_string());
  }
  let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
  for idx in 0..presets.len() {
    if presets[idx].id.is_empty() || seen.contains(&presets[idx].id) {
      let mut n = idx + 1;
      let mut candidate = format!("mobile-{n}");
      while seen.contains(&candidate) {
        n += 1;
        candidate = format!("mobile-{n}");
      }
      presets[idx].id = candidate;
    }
    seen.insert(presets[idx].id.clone());
  }
  let mut default_preset_id = clean_mobile_token(&cfg.default_preset_id);
  if !seen.contains(&default_preset_id) {
    default_preset_id = presets[0].id.clone();
  }
  let out = MobileKernelConfig {
    default_preset_id,
    presets,
  };
  write_fp_json_pref(MOBILE_KERNEL_PREF_FILE, &out)?;
  Ok(out)
}

/// v36.1：恢复内置 5 套默认手机预设（4 套官方 + 1 套常用）并写盘。
pub fn reset_mobile_kernel_config() -> Result<MobileKernelConfig, String> {
  let cfg = MobileKernelConfig::default();
  write_fp_json_pref(MOBILE_KERNEL_PREF_FILE, &cfg)?;
  Ok(cfg)
}

static PROVIDER_BROWSER_ENV_OVERRIDES: std::sync::OnceLock<
  std::sync::RwLock<std::collections::BTreeMap<String, crate::storage::BrowserEnvConfig>>,
> = std::sync::OnceLock::new();
static ACCOUNT_BROWSER_ENV_OVERRIDES: std::sync::OnceLock<
  std::sync::RwLock<std::collections::BTreeMap<String, String>>,
> = std::sync::OnceLock::new();
static TEMP_BROWSER_ENV_OVERRIDES: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, String>>> =
  std::sync::OnceLock::new();

fn provider_browser_env_store(
) -> &'static std::sync::RwLock<std::collections::BTreeMap<String, crate::storage::BrowserEnvConfig>> {
  PROVIDER_BROWSER_ENV_OVERRIDES.get_or_init(|| std::sync::RwLock::new(std::collections::BTreeMap::new()))
}

fn account_browser_env_store() -> &'static std::sync::RwLock<std::collections::BTreeMap<String, String>> {
  ACCOUNT_BROWSER_ENV_OVERRIDES.get_or_init(|| std::sync::RwLock::new(std::collections::BTreeMap::new()))
}

fn temp_browser_env_store() -> &'static std::sync::Mutex<std::collections::HashMap<String, String>> {
  TEMP_BROWSER_ENV_OVERRIDES.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

/// 启动 / 修改设置 / 云端恢复后同步平台级「浏览器环境」内存表。
pub fn set_provider_browser_env_overrides(
  map: std::collections::BTreeMap<String, crate::storage::BrowserEnvConfig>,
) {
  if let Ok(mut w) = provider_browser_env_store().write() {
    *w = map;
  }
}

/// 同步各账号的「浏览器环境」覆盖（账号级 > 平台级）。
pub fn set_account_browser_env_overrides(map: std::collections::BTreeMap<String, String>) {
  if let Ok(mut w) = account_browser_env_store().write() {
    *w = map;
  }
}

/// 「📱 手机环境打开」临时覆盖：只消费一次（下一次拉起该账号网页时生效）。
pub fn set_temp_browser_env_override(uuid: &str, mode: &str) {
  if let Ok(mut g) = temp_browser_env_store().lock() {
    g.insert(uuid.trim().to_string(), normalize_browser_env_mode(mode));
  }
}

/// v39.4：清理临时覆盖（不写入任何新值，回退到账号级 / 平台级设置）。
pub fn clear_temp_browser_env_override(uuid: &str) {
  if let Ok(mut g) = temp_browser_env_store().lock() {
    g.remove(uuid.trim());
  }
}

/// v39.4：只在真正拉起浏览器进程成功后消费临时覆盖，保证「只生效一次」。
pub fn consume_temp_browser_env_override(uuid: &str) {
  let _ = clear_temp_browser_env_override(uuid);
}

/// 解析账号实际生效的浏览器环境：临时覆盖 > 账号级覆盖 > 平台级设置 > 桌面（默认）。
/// v39.4：本函数只读（不消费临时覆盖），避免拉起前后的任意查询把一次性「临时手机环境」提前吃掉；
/// 临时覆盖由拉起路径在 spawn 成功后调用 `consume_temp_browser_env_override` 清理。
pub fn resolve_browser_env_mode(uuid: &str, provider_id: &str) -> String {
  let temp_mode = temp_browser_env_store()
    .lock()
    .ok()
    .and_then(|g| g.get(uuid.trim()).cloned());
  if let Some(mode) = temp_mode {
    if mode == BROWSER_ENV_MOBILE || mode == BROWSER_ENV_DESKTOP {
      return mode;
    }
  }
  if let Ok(g) = account_browser_env_store().read() {
    if let Some(mode) = g.get(uuid.trim()) {
      let m = normalize_browser_env_mode(mode);
      if m == BROWSER_ENV_MOBILE || m == BROWSER_ENV_DESKTOP {
        return m;
      }
    }
  }
  if let Ok(g) = provider_browser_env_store().read() {
    let trimmed = provider_id.trim();
    let cfg = g.get(trimmed).or_else(|| g.get(&trimmed.to_ascii_lowercase()));
    if let Some(cfg) = cfg {
      let m = normalize_browser_env_mode(&cfg.mode);
      if m == BROWSER_ENV_MOBILE || m == BROWSER_ENV_DESKTOP {
        return m;
      }
    }
  }
  BROWSER_ENV_DESKTOP.to_string()
}

/// 手机环境解析结果（v36.1：全部来自「设置 → 手机指纹内核」当前默认预设）。
pub struct ResolvedMobileEnv {
  pub platform: String,
  pub webgl_vendor: String,
  pub webgl_renderer: String,
  pub webgpu_vendor: String,
  pub webgpu_architecture: String,
  pub screen_metrics: String,
  pub window_size: String,
  pub concurrency: u32,
  pub memory: u32,
  pub user_agent: String,
  pub preset_id: String,
  pub preset_label: String,
}

fn mobile_kernel_major_version() -> String {
  let ver = current_fp_kernel_version();
  ver
    .split('.')
    .next()
    .map(str::trim)
    .filter(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()))
    .unwrap_or("159")
    .to_string()
}

/// 与 Moltskin 官方 `chromium_presets._reduced_user_agent()` 同款缩减 UA（Android Chrome / iOS CriOS）。
fn default_mobile_user_agent(platform: &str, major: &str) -> String {
  let lower = platform.trim().to_ascii_lowercase();
  if lower.starts_with("ios") || lower.starts_with("iphone") {
    let raw_ver = platform
      .split(':')
      .nth(1)
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .unwrap_or("18.2");
    let ios_token = raw_ver.replace('.', "_");
    format!(
      "Mozilla/5.0 (iPhone; CPU iPhone OS {ios_token} like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) CriOS/{major}.0.0.0 Mobile/15E148 Safari/604.1"
    )
  } else {
    format!(
      "Mozilla/5.0 (Linux; Android 10; K) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{major}.0.0.0 Mobile Safari/537.36"
    )
  }
}

/// 与 Moltskin 官方 `chromium_webgl_profile_family()` 同款：推导 `--moltskin-webgl-profile`。
fn mobile_webgl_profile(platform: &str, webgl_renderer: &str) -> Option<&'static str> {
  let family = platform
    .trim()
    .split(':')
    .next()
    .unwrap_or("")
    .trim()
    .to_ascii_lowercase();
  let r = webgl_renderer.trim().to_ascii_lowercase();
  if family == "ios" || r.contains("apple gpu") {
    return Some("ios-apple");
  }
  if r.contains("adreno") {
    return Some("android-adreno");
  }
  if r.contains("mali") {
    return Some("android-mali");
  }
  if family == "android" {
    return Some("android-adreno");
  }
  None
}

static MOLTSKIN_CAPS_CACHE: std::sync::OnceLock<
  std::sync::Mutex<std::collections::HashMap<String, (u64, Option<std::collections::HashSet<String>>)>>,
> = std::sync::OnceLock::new();

/// v36.1：按「exe 路径 + 修改时间」读取 Moltskin 内核 `--version --moltskin-capabilities` 能力清单（带缓存）。
pub(crate) fn moltskin_kernel_capabilities(exe: &std::path::Path) -> Option<std::collections::HashSet<String>> {
  let key = exe.to_string_lossy().to_string();
  let mtime = std::fs::metadata(exe)
    .ok()
    .and_then(|m| m.modified().ok())
    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
    .map(|d| d.as_secs())
    .unwrap_or(0);
  let cache = MOLTSKIN_CAPS_CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
  if let Ok(g) = cache.lock() {
    if let Some((ts, val)) = g.get(&key) {
      if *ts == mtime {
        return val.clone();
      }
    }
  }
  let probed = probe_moltskin_kernel_capabilities(exe);
  if let Ok(mut g) = cache.lock() {
    g.insert(key, (mtime, probed.clone()));
  }
  probed
}

fn probe_moltskin_kernel_capabilities(exe: &std::path::Path) -> Option<std::collections::HashSet<String>> {
  #[cfg(windows)]
  {
    use std::io::Read;
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--version").arg("--moltskin-capabilities");
    cmd
      .stdin(Stdio::null())
      .stdout(Stdio::piped())
      .stderr(Stdio::null());
    cmd.creation_flags(CREATE_NO_WINDOW);
    let mut child = cmd.spawn().ok()?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(2500);
    let mut exited = false;
    while std::time::Instant::now() < deadline {
      match child.try_wait() {
        Ok(Some(_)) => {
          exited = true;
          break;
        }
        Ok(None) => std::thread::sleep(std::time::Duration::from_millis(25)),
        Err(_) => break,
      }
    }
    if !exited {
      let _ = child.kill();
      let _ = child.wait();
      return None;
    }
    let mut out = String::new();
    if let Some(mut stdout) = child.stdout.take() {
      let _ = stdout.read_to_string(&mut out);
    }
    let caps: std::collections::HashSet<String> = out
      .lines()
      .map(str::trim)
      .filter(|l| l.starts_with("moltskin-"))
      .map(|s| s.to_string())
      .collect();
    if caps.is_empty() {
      None
    } else {
      Some(caps)
    }
  }
  #[cfg(not(windows))]
  {
    let _ = exe;
    None
  }
}

/// 只有环境解析结果为「手机」时才返回手机预设参数；桌面一律 None（零改动）。
/// v36.1：统一套用「设置 → 手机指纹内核」当前默认预设（全软件唯一集中管理）。
pub fn resolve_mobile_env_args(uuid: &str, provider_id: &str) -> Option<ResolvedMobileEnv> {
  if resolve_browser_env_mode(uuid, provider_id) != BROWSER_ENV_MOBILE {
    return None;
  }
  let cfg = read_mobile_kernel_config();
  let preset = cfg
    .presets
    .iter()
    .find(|p| p.id == cfg.default_preset_id)
    .or_else(|| cfg.presets.first())?;
  let major = mobile_kernel_major_version();
  let user_agent = if preset.user_agent.trim().is_empty() {
    default_mobile_user_agent(&preset.platform, &major)
  } else {
    preset.user_agent.trim().to_string()
  };
  Some(ResolvedMobileEnv {
    platform: preset.platform.clone(),
    webgl_vendor: preset.webgl_vendor.clone(),
    webgl_renderer: preset.webgl_renderer.clone(),
    webgpu_vendor: preset.webgpu_vendor.clone(),
    webgpu_architecture: preset.webgpu_architecture.clone(),
    screen_metrics: preset.screen_metrics.clone(),
    window_size: preset.window_size.clone(),
    concurrency: preset.concurrency,
    memory: preset.memory,
    user_agent,
    preset_id: preset.id.clone(),
    preset_label: preset.label.clone(),
  })
}

/// 追加手机环境专用的 `--moltskin-*` 参数（只在解析结果为手机时调用；桌面绝不调用）。
/// v36.1 修复：v36 错传了内核不认识的 `--moltskin-webgl=` / `--moltskin-screen=`，改为对照 Moltskin 官方
/// `chromium.py` 拼装：`--moltskin-webgl-vendor/-renderer`、`--moltskin-webgpu-vendor/-architecture`、
/// `--moltskin-screen-metrics=<WxHxD@DPR|WxH>`；并在能力探测确认内核支持时追加 `--moltskin-webgl-profile`。
/// v39.4 修复：不再追加 `--force-device-scale-factor=<dpr>`（详见函数体内注释）。
fn append_mobile_env_args(cmd: &mut std::process::Command, env: &ResolvedMobileEnv) {
  let caps = moltskin_kernel_capabilities(std::path::Path::new(cmd.get_program()));
  let has_cap = |name: &str| caps.as_ref().is_some_and(|c| c.contains(name));
  // v39.5：补齐手机环境触屏 / 指针 / 视口参数（对齐 Moltskin 官方 chromium.py；仅手机环境调用，桌面零影响）。
  cmd.arg("--touch-events=enabled");
  cmd.arg("--enable-viewport");
  cmd.arg("--blink-settings=primaryPointerType=2,availablePointerTypes=2,primaryHoverType=1,availableHoverTypes=1");
  cmd.arg(format!("--moltskin-platform={}", env.platform));
  // v39.5：手机字体过滤（对齐 Moltskin 官方 chromium.py；仅 android / ios 且内核支持时启用）。
  let target_family = env
    .platform
    .trim()
    .split(':')
    .next()
    .unwrap_or("")
    .trim()
    .to_ascii_lowercase();
  if (target_family == "android" || target_family == "ios")
    && has_cap("moltskin-font-filter-profiles")
  {
    cmd.arg(format!("--moltskin-font-filter={target_family}"));
  }
  cmd.arg(format!("--moltskin-webgl-vendor={}", env.webgl_vendor));
  cmd.arg(format!("--moltskin-webgl-renderer={}", env.webgl_renderer));
  if !env.webgpu_vendor.trim().is_empty() {
    cmd.arg(format!("--moltskin-webgpu-vendor={}", env.webgpu_vendor));
  }
  if !env.webgpu_architecture.trim().is_empty() {
    cmd.arg(format!(
      "--moltskin-webgpu-architecture={}",
      env.webgpu_architecture
    ));
  }
  let screen_metrics = normalize_screen_metrics_value(&env.screen_metrics)
    .unwrap_or_else(|| env.screen_metrics.clone());
  cmd.arg(format!("--moltskin-screen-metrics={screen_metrics}"));
  if has_cap("moltskin-webgl-params") {
    if let Some(profile) = mobile_webgl_profile(&env.platform, &env.webgl_renderer) {
      cmd.arg(format!("--moltskin-webgl-profile={profile}"));
    }
  }
  // v39.4 修复（Pixelscan 分辨率爆红真凶）：删除 v118+ 内核上追加的 `--force-device-scale-factor=<dpr>`。
  // 核实 Moltskin 官方 `moltskin/services/core/chromium.py`（main 分支 585–596 行）确实在 v118+ 能力
  // （moltskin-speech-factory-only）时会拼这条参数；但在 Windows 桌面版实际运行中，宿主窗口本身已带系统
  // DPI 缩放，再叠加 `--force-device-scale-factor=2.625` 与 `--moltskin-screen-metrics` 里的 `@2.625`，
  // devicePixelRatio 被重复放大：实测 Pixel 9（412×915@2.625）在 Pixelscan 上报
  // `Resolution: 1475.7969… × 3277.5586…`（412×2.625×≈1.365），而 `Available screen size` 仍是 412×915。
  // 现在只保留 `--moltskin-screen-metrics=<WxHxD@DPR|WxH>` 作为手机屏幕/DPR 的唯一来源，由内核自己处理
  // DPR 伪装；桌面端不调用本函数，零影响。
  // v39.5：手机语音工厂参数（对齐 Moltskin 官方 chromium.py；内核支持时追加，桌面不调用本函数）。
  if has_cap("moltskin-speech-factory-only") {
    cmd.arg("--moltskin-speech-factory-only");
  }
  cmd.arg(format!(
    "--moltskin-hardware-concurrency={}",
    env.concurrency
  ));
  cmd.arg(format!("--moltskin-device-memory={}", env.memory));
  let ua = env.user_agent.trim();
  if !ua.is_empty() && !ua.to_ascii_lowercase().contains("moltskin") {
    cmd.arg(format!("--user-agent={ua}"));
  }
}

fn mobile_now_ms() -> u64 {
  std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .map(|d| d.as_millis() as u64)
    .unwrap_or(0)
}

/// v36.1：「获取官方推荐」结果（仅在用户手动点击时联网读取一次 Moltskin-Browser 官方仓库）。
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficialPresetFetchResult {
  pub presets: Vec<MobileKernelPreset>,
  pub fetched_at_ms: u64,
  pub source_url: String,
  pub note: String,
}

fn official_quote_value(line: &str, key: &str) -> Option<String> {
  let needle = format!("\"{key}\"");
  let idx = line.find(&needle)?;
  let rest = &line[idx + needle.len()..];
  let colon = rest.find(':')?;
  let rest = &rest[colon + 1..];
  let q1 = rest.find('"')?;
  let rest = &rest[q1 + 1..];
  let mut out = String::new();
  let mut escape = false;
  for ch in rest.chars() {
    if escape {
      out.push(ch);
      escape = false;
      continue;
    }
    if ch == '\\' {
      escape = true;
      continue;
    }
    if ch == '"' {
      return Some(out);
    }
    out.push(ch);
  }
  None
}

/// 从 `(` ... `)` 片段里提取所有整数（用于 `concurrency_choices: (8,)` 与 `memory_choices: (4, 8)`）。
fn official_paren_ints(segment: &str) -> Vec<u32> {
  let open = match segment.find('(') {
    Some(i) => i,
    None => return Vec::new(),
  };
  let close = match segment[open..].find(')') {
    Some(i) => open + i,
    None => return Vec::new(),
  };
  segment[open + 1..close]
    .split(',')
    .filter_map(|part| part.trim().parse::<u32>().ok())
    .collect()
}

/// 从 `screen_window_pairs` 片段里按出现顺序提取所有字符串字面量（每两个 = 一个 (screen, window) 对）。
fn official_quoted_strings(segment: &str) -> Vec<String> {
  let mut out = Vec::new();
  let mut chars = segment.chars().peekable();
  while let Some(ch) = chars.next() {
    if ch != '"' {
      continue;
    }
    let mut buf = String::new();
    while let Some(c) = chars.next() {
      if c == '\\' {
        if let Some(n) = chars.next() {
          buf.push(n);
        }
        continue;
      }
      if c == '"' {
        break;
      }
      buf.push(c);
    }
    out.push(buf);
  }
  out
}

/// 与 Moltskin 官方 `chromium.py::_webgpu_profile()` 同款映射（WebGL 预设串 → WebGPU vendor / architecture）。
fn official_webgpu_profile(webgl_preset: &str) -> (String, String) {
  let lower = webgl_preset.to_ascii_lowercase();
  if lower.contains("nvidia") {
    let arch = if lower.contains("rtx 50") || lower.contains("rtx50") {
      "blackwell"
    } else if lower.contains("rtx 40") || lower.contains("rtx40") {
      "ada-lovelace"
    } else if lower.contains("rtx 20") || lower.contains("gtx 16") {
      "turing"
    } else {
      "ampere"
    };
    return ("nvidia".to_string(), arch.to_string());
  }
  if lower.contains("amd") || lower.contains("radeon") {
    let arch = if lower.contains("rx 7") || lower.contains("780m") {
      "rdna-3"
    } else {
      "rdna-2"
    };
    return ("amd".to_string(), arch.to_string());
  }
  if lower.contains("qualcomm") || lower.contains("adreno") {
    return ("qualcomm".to_string(), "adreno-7xx".to_string());
  }
  if lower.contains("mali") || lower.contains("arm") {
    return ("arm".to_string(), "valhall".to_string());
  }
  if lower.contains("intel") {
    let arch = if lower.contains("arc") {
      "xe-lpg"
    } else if lower.contains("uhd 6") {
      "gen-9"
    } else {
      "gen-12lp"
    };
    return ("intel".to_string(), arch.to_string());
  }
  if lower.contains("apple") {
    return ("apple".to_string(), "metal-3".to_string());
  }
  ("google".to_string(), "swiftshader".to_string())
}

fn official_slug(raw: &str) -> String {
  let mut out = String::new();
  let mut prev_dash = false;
  for ch in raw.chars() {
    if ch.is_ascii_alphanumeric() {
      out.push(ch.to_ascii_lowercase());
      prev_dash = false;
    } else if !prev_dash && !out.is_empty() {
      out.push('-');
      prev_dash = true;
    }
  }
  out.trim_matches('-').to_string()
}

/// 解析官方 `config.py` 的 `_CHROMIUM_SCREEN_AVAIL_MOBILE`（`"412x915x24@2.625": "412x915"`）。
fn parse_official_mobile_screen_avail(cfg_py: &str) -> Vec<(String, String)> {
  let mut out = Vec::new();
  let marker = "_CHROMIUM_SCREEN_AVAIL_MOBILE";
  let Some(start) = cfg_py.find(marker) else {
    return out;
  };
  let rest = &cfg_py[start..];
  let Some(open) = rest.find('{') else {
    return out;
  };
  let body = &rest[open + 1..];
  let body = match body.find('}') {
    Some(i) => &body[..i],
    None => body,
  };
  for line in body.lines() {
    let trimmed = line.trim();
    if !trimmed.starts_with('"') {
      continue;
    }
    let Some(q1) = trimmed.find('"') else { continue };
    let after1 = &trimmed[q1 + 1..];
    let Some(q2) = after1.find('"') else { continue };
    let key = after1[..q2].to_string();
    let after2 = &after1[q2 + 1..];
    let Some(q3) = after2.find('"') else { continue };
    let after3 = &after2[q3 + 1..];
    let Some(q4) = after3.find('"') else { continue };
    let val = after3[..q4].to_string();
    if key.contains('x') && val.contains('x') {
      out.push((key, val));
    }
  }
  out
}

/// 解析官方 `chromium_presets.py` 里的 `_ANDROID_TEMPLATES` / `_IOS_TEMPLATES` 模板。
fn parse_official_mobile_presets(py: &str, avail_map: &[(String, String)]) -> Vec<MobileKernelPreset> {
  let mut out: Vec<MobileKernelPreset> = Vec::new();
  let lines: Vec<&str> = py.lines().collect();
  for (family, marker) in [("android", "_ANDROID_TEMPLATES"), ("ios", "_IOS_TEMPLATES")] {
    let Some(start_idx) = lines.iter().position(|l| {
      let t = l.trim_start();
      t.starts_with(marker) && t.contains('=') && !t.starts_with('#')
    }) else {
      continue;
    };
    let mut obj_lines: Vec<String> = Vec::new();
    let mut in_obj = false;
    let mut brace_depth = 0i32;
    for line in lines.iter().skip(start_idx + 1) {
      let trimmed = line.trim();
      if !in_obj {
        if trimmed == ")" || trimmed == ")," || trimmed.starts_with("def ") || trimmed.starts_with("TEMPLATES") {
          break;
        }
        if trimmed.starts_with('{') {
          in_obj = true;
          brace_depth = 0;
        } else {
          continue;
        }
      }
      brace_depth += line.matches('{').count() as i32 - line.matches('}').count() as i32;
      obj_lines.push((*line).to_string());
      if brace_depth <= 0 {
        in_obj = false;
        let body = obj_lines.join("\n");
        obj_lines.clear();
        if let Some(preset) = parse_official_template_body(family, &body, avail_map) {
          out.push(preset);
        }
      }
    }
  }
  out
}

fn parse_official_template_body(
  family: &str,
  body: &str,
  avail_map: &[(String, String)],
) -> Option<MobileKernelPreset> {
  let label = official_quote_value(body, "label")?;
  let platform = official_quote_value(body, "chromium_platform")?;
  let webgl = official_quote_value(body, "chromium_webgl").unwrap_or_default();
  let parts: Vec<&str> = webgl.splitn(3, '|').collect();
  if parts.len() != 3 {
    return None;
  }
  let webgl_renderer = parts[2].trim().to_string();
  let webgl_vendor = parts[1].trim().to_string();
  let (webgpu_vendor, webgpu_architecture) = official_webgpu_profile(&webgl);
  // concurrency_choices / memory_choices
  let mut concurrency = 8u32;
  let mut memory = 8u32;
  for line in body.lines() {
    if line.contains("\"concurrency_choices\"") {
      if let Some(first) = official_paren_ints(line).first() {
        concurrency = *first;
      }
    }
    if line.contains("\"memory_choices\"") {
      let nums = official_paren_ints(line);
      if !nums.is_empty() {
        memory = if nums.contains(&8) { 8 } else { nums[0] };
      }
    }
  }
  // screen_window_pairs（跨多行）：从该键开始按括号配对截取完整片段
  let mut variants: Vec<MobileScreenVariant> = Vec::new();
  if let Some(idx) = body.find("\"screen_window_pairs\"") {
    let rest = &body[idx..];
    if let Some(colon) = rest.find(':') {
      let after = &rest[colon + 1..];
      let mut depth = 0i32;
      let mut started = false;
      let mut end = after.len();
      for (i, ch) in after.char_indices() {
        match ch {
          '(' => {
            depth += 1;
            started = true;
          }
          ')' => {
            depth -= 1;
            if started && depth <= 0 {
              end = i + 1;
              break;
            }
          }
          _ => {}
        }
      }
      let segment = &after[..end];
      let strings = official_quoted_strings(segment);
      for pair in strings.chunks(2) {
        if pair.len() < 2 {
          break;
        }
        let screen = pair[0].trim();
        let window = pair[1].trim();
        let avail = avail_map
          .iter()
          .find(|(k, _)| k == screen)
          .map(|(_, v)| v.clone());
        let screen_metrics = match avail {
          Some(a) => format!("{screen}|{a}"),
          None => screen.to_string(),
        };
        if let (Some(sm), Some(ws)) = (
          normalize_screen_metrics_value(&screen_metrics),
          normalize_window_size_value(window),
        ) {
          variants.push(MobileScreenVariant {
            screen_metrics: sm,
            window_size: ws,
          });
        }
      }
    }
  }
  let first = variants.first().cloned()?;
  let tail = platform
    .rsplit(':')
    .next()
    .unwrap_or(platform.as_str())
    .trim()
    .to_string();
  let mut id = format!("official-{family}-{}", official_slug(&tail));
  if id.ends_with('-') {
    id = format!("official-{family}-{}", official_slug(&label));
  }
  Some(MobileKernelPreset {
    id,
    label,
    official: true,
    builtin: false,
    source: "official".to_string(),
    platform,
    webgl_vendor,
    webgl_renderer,
    webgpu_vendor,
    webgpu_architecture,
    screen_metrics: first.screen_metrics,
    window_size: first.window_size,
    concurrency,
    memory,
    user_agent: String::new(),
    variants,
  })
}

/// v36.1：手动「获取官方推荐」——仅在被调用时联网读取一次 Moltskin-Browser 官方仓库的
/// `chromium_presets.py`（及 `config.py` 的移动端屏幕工作区表），解析出最新 Android / iOS 预设。
pub async fn fetch_moltskin_official_presets() -> Result<OfficialPresetFetchResult, String> {
  let client = reqwest::Client::builder()
    .timeout(std::time::Duration::from_secs(20))
    .user_agent("Helm/36.1 (Moltskin official presets)")
    .build()
    .map_err(|e| format!("创建网络请求失败：{e}"))?;
  let presets_resp = client
    .get(MOLTSKIN_OFFICIAL_PRESETS_URL)
    .send()
    .await
    .map_err(|e| format!("读取官方 chromium_presets.py 失败：{e}"))?;
  if !presets_resp.status().is_success() {
    return Err(format!(
      "官方 chromium_presets.py 返回 HTTP {}",
      presets_resp.status()
    ));
  }
  let presets_py = presets_resp
    .text()
    .await
    .map_err(|e| format!("读取官方 chromium_presets.py 失败：{e}"))?;
  let mut avail_map: Vec<(String, String)> = Vec::new();
  if let Ok(cfg_resp) = client.get(MOLTSKIN_OFFICIAL_CONFIG_URL).send().await {
    if cfg_resp.status().is_success() {
      if let Ok(cfg_py) = cfg_resp.text().await {
        avail_map = parse_official_mobile_screen_avail(&cfg_py);
      }
    }
  }
  let presets = parse_official_mobile_presets(&presets_py, &avail_map);
  if presets.is_empty() {
    return Err("未能从官方 chromium_presets.py 解析出 Android / iOS 预设".to_string());
  }
  Ok(OfficialPresetFetchResult {
    presets,
    fetched_at_ms: mobile_now_ms(),
    source_url: MOLTSKIN_OFFICIAL_PRESETS_URL.to_string(),
    note: "来自 yushui2022/Moltskin-Browser 官方仓库 main 分支".to_string(),
  })
}

#[cfg(not(windows))]
#[allow(dead_code)]
pub async fn launch_account_page(
  _app: &tauri::AppHandle,
  _uuid: &str,
  _provider_id: &str,
  _profile_dir: &std::path::Path,
  _proxy_url: Option<&url::Url>,
  _entry_url: &str,
  _cookies: &[crate::platform::ImportedCookieSpec],
  _chrome: &std::path::Path,
  _auto_approve: bool,
  _enable_cdp: bool,
  _hidden_startup: bool,
  _timezone: Option<&str>,
  _launch_lang: Option<&str>,
) -> Result<(), String> {
  Err("仅 Windows 支持外调 Moltskin 159.0.8154.59 指纹内核".to_string())
}

#[cfg(windows)]
mod imp {
  use std::collections::{HashMap, HashSet};
  use std::ffi::c_void;
  use std::path::{Path, PathBuf};
  use std::process::{Child, Command};
  use std::sync::atomic::{AtomicBool, Ordering};
  use std::sync::{Mutex, OnceLock};
  use std::time::{Duration, Instant};

  use tauri::{AppHandle, Emitter, Manager};

  use crate::platform::ImportedCookieSpec;
  // v22：零 CDP 单屏下只读解密 fp-chromium Cookies SQLite（DPAPI + AES-256-GCM）。
  use aes_gcm::{aead::Aead, Aes256Gcm, KeyInit, Nonce};
  use base64::Engine as _;

  // ---------- Win32 原始 FFI（user32，避免额外依赖） ----------
  type Hwnd = *mut c_void;
  type Bool = i32;
  type WndEnumProc = Option<unsafe extern "system" fn(Hwnd, isize) -> Bool>;
  type WineventProc =
    Option<unsafe extern "system" fn(*mut c_void, u32, Hwnd, i32, i32, u32, u32)>;

  #[link(name = "user32")]
  extern "system" {
    /// v19：WinEvent 钩子（EVENT_OBJECT_SHOW）在 Chrome 窗口第一次显示时同步回调，立即隐藏。
    fn SetWinEventHook(
      event_min: u32,
      event_max: u32,
      hmod_win_event_proc: *mut c_void,
      pfn_win_event_proc: WineventProc,
      id_process: u32,
      id_thread: u32,
      dw_flags: u32,
    ) -> *mut c_void;
    fn UnhookWinEvent(hook: *mut c_void) -> Bool;
    fn GetMessageW(msg: *mut Msg, hwnd: Hwnd, filter_min: u32, filter_max: u32) -> Bool;
    fn TranslateMessage(msg: *const Msg) -> Bool;
    fn DispatchMessageW(msg: *const Msg) -> isize;
    fn IsWindowVisible(hwnd: Hwnd) -> Bool;
    fn IsIconic(hwnd: Hwnd) -> Bool;
    fn ShowWindow(hwnd: Hwnd, cmd: i32) -> Bool;
    fn SetWindowPos(hwnd: Hwnd, after: Hwnd, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> Bool;
    /// v20：恢复原生窗口样式后强制重绘（含非客户区/子窗口），避免残留旧外框。
    fn RedrawWindow(hwnd: Hwnd, lprc_update: *const Rect, hrgn_update: Hrgn, flags: u32) -> Bool;
    fn GetWindowLongPtrW(hwnd: Hwnd, index: i32) -> isize;
    fn SetWindowLongPtrW(hwnd: Hwnd, index: i32, value: isize) -> isize;
    fn EnumWindows(cb: WndEnumProc, lparam: isize) -> Bool;
    fn EnumChildWindows(hwnd_parent: Hwnd, cb: WndEnumProc, lparam: isize) -> Bool;
    fn GetWindowThreadProcessId(hwnd: Hwnd, pid: *mut u32) -> u32;
    fn GetClassNameW(hwnd: Hwnd, buf: *mut u16, max: i32) -> i32;
    /// v31.2：零 CDP 读窗口标题（判断首启导航是否卡在「无标题/Untitled」）。
    fn GetWindowTextW(hwnd: Hwnd, buf: *mut u16, max: i32) -> i32;
    fn GetSystemMetrics(index: i32) -> i32;
    fn SetForegroundWindow(hwnd: Hwnd) -> Bool;
    fn ClientToScreen(hwnd: Hwnd, lp_point: *mut Point) -> Bool;
    /// v33.0：主窗口右上角最大化按钮命中测试（WM_NCHITTEST → HTMAXBUTTON → Win11 Snap Layouts）。
    fn ScreenToClient(hwnd: Hwnd, lp_point: *mut Point) -> Bool;
    fn GetDpiForWindow(hwnd: Hwnd) -> u32;
    fn SetWindowRgn(hwnd: Hwnd, hrgn: Hrgn, b_redraw: Bool) -> i32;
    /// v14：直接读取窗口区域的外接矩形与区域类型（不创建 GDI 对象），用于每帧低成本核对裁剪区。
    fn GetWindowRgnBox(hwnd: Hwnd, lprc: *mut Rect) -> i32;
    fn IsWindow(hwnd: Hwnd) -> Bool;
    fn GetClientRect(hwnd: Hwnd, lp_rect: *mut Rect) -> Bool;
    fn GetWindowRect(hwnd: Hwnd, lp_rect: *mut Rect) -> Bool;
    /// v28（问题 #3）：向窗口投递 WM_CLOSE，让 Chromium 正常退出并把内存 Cookie 刷入磁盘。
    fn PostMessageW(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> Bool;
    /// v28（问题 #8）：启动屏蔽阶段给窗口加 0 透明度分层属性，显示前再剥除，彻底消除透明闪现。
    fn SetLayeredWindowAttributes(hwnd: Hwnd, key: u32, alpha: u8, flags: u32) -> Bool;
    /// v31.1：弹出大窗居中用——取窗口所在显示器与工作区（避开任务栏）。
    fn MonitorFromWindow(hwnd: Hwnd, dw_flags: u32) -> isize;
    fn GetMonitorInfoW(hmonitor: isize, lpmi: *mut MonitorInfo) -> Bool;
    /// v32.2：主窗口原生拖动/缩放自实现——取当前鼠标屏幕坐标、释放捕获、读左键状态。
    fn GetCursorPos(lp_point: *mut Point) -> Bool;
    fn ReleaseCapture() -> Bool;
    fn GetAsyncKeyState(v_key: i32) -> i16;
    /// v32.3：独立原生浏览器窗口「打开 / 置顶」——取前台窗口、临时挂接输入队列抢前台、检查是否最大化。
    fn GetForegroundWindow() -> Hwnd;
    fn AttachThreadInput(id_attach: u32, id_attach_to: u32, f_attach: Bool) -> Bool;
    fn BringWindowToTop(hwnd: Hwnd) -> Bool;
    fn IsZoomed(hwnd: Hwnd) -> Bool;
  }

  type Hrgn = *mut c_void;

  #[repr(C)]
  struct Point {
    x: i32,
    y: i32,
  }

  #[repr(C)]
  #[derive(Clone, Copy)]
  struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
  }

  /// Win32 MSG（只用于 WinEvent 钩子线程的消息泵，不读取字段内容）。
  #[repr(C)]
  struct Msg {
    hwnd: Hwnd,
    message: u32,
    wparam: usize,
    lparam: isize,
    time: u32,
    pt: Point,
  }

  // ---------- Win32 原始 FFI（comctl32：主窗口子类化，拖动/缩放时同步毫秒级跟随） ----------
  type SubclassProc = unsafe extern "system" fn(Hwnd, u32, usize, isize, usize, usize) -> isize;

  // ---------- Win32 原始 FFI（ole32：ITaskbarList，把内嵌贴靠窗口从任务栏移除） ----------
  #[repr(C)]
  struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
  }
  const CLSID_TASKBAR_LIST: Guid = Guid {
    data1: 0x56FD_F344,
    data2: 0xFD6D,
    data3: 0x11D0,
    data4: [0x95, 0x8A, 0x00, 0x60, 0x97, 0xC9, 0xA0, 0x90],
  };
  const IID_TASKBAR_LIST: Guid = Guid {
    data1: 0x56FD_F342,
    data2: 0xFD6D,
    data3: 0x11D0,
    data4: [0x95, 0x8A, 0x00, 0x60, 0x97, 0xC9, 0xA0, 0x90],
  };
  const CLSCTX_INPROC_SERVER: u32 = 0x1;
  const COINIT_APARTMENTTHREADED: u32 = 0x2;

  #[link(name = "ole32")]
  extern "system" {
    fn CoInitializeEx(pv_reserved: *mut c_void, co_init: u32) -> i32;
    fn CoCreateInstance(
      rclsid: *const Guid,
      p_unk_outer: *mut c_void,
      dw_cls_context: u32,
      riid: *const Guid,
      ppv: *mut *mut c_void,
    ) -> i32;
  }

  // ITaskbarList vtable：IUnknown(3) + HrInit, AddTab, DeleteTab, ActivateTab, SetActiveAlt
  #[repr(C)]
  struct ITaskbarListVtbl {
    query_interface:
      unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    hr_init: unsafe extern "system" fn(*mut c_void) -> i32,
    add_tab: unsafe extern "system" fn(*mut c_void, Hwnd) -> i32,
    delete_tab: unsafe extern "system" fn(*mut c_void, Hwnd) -> i32,
    activate_tab: unsafe extern "system" fn(*mut c_void, Hwnd) -> i32,
    set_active_alt: unsafe extern "system" fn(*mut c_void, Hwnd) -> i32,
  }
  #[repr(C)]
  struct ITaskbarList {
    vtbl: *const ITaskbarListVtbl,
  }

  /// 让指定窗口从 Windows 任务栏（含悬停缩略图）中移除 / 恢复。只在专用线程里调用（线程初始化一次 COM）。
  fn taskbar_tab_action(hwnd: Hwnd, add: bool) -> bool {
    unsafe {
      let mut list: *mut c_void = std::ptr::null_mut();
      let hr = CoCreateInstance(
        &CLSID_TASKBAR_LIST,
        std::ptr::null_mut(),
        CLSCTX_INPROC_SERVER,
        &IID_TASKBAR_LIST,
        &mut list,
      );
      if hr < 0 || list.is_null() {
        return false;
      }
      let obj = list as *mut ITaskbarList;
      let vtbl = (*obj).vtbl;
      if vtbl.is_null() {
        return false;
      }
      let _ = ((*vtbl).hr_init)(list);
      let _hr = if add {
        ((*vtbl).add_tab)(list, hwnd)
      } else {
        ((*vtbl).delete_tab)(list, hwnd)
      };
      let _ = ((*vtbl).release)(list);
      true
    }
  }

  #[link(name = "comctl32")]
  extern "system" {
    fn SetWindowSubclass(
      hwnd: Hwnd,
      pfn_subclass: SubclassProc,
      u_id_subclass: usize,
      dw_ref_data: usize,
    ) -> Bool;
    fn DefSubclassProc(hwnd: Hwnd, msg: u32, wparam: usize, lparam: isize) -> isize;
  }

  // ---------- Win32 原始 FFI（gdi32：贴靠时物理裁剪窗口区域的矩形 Region） ----------
  #[link(name = "gdi32")]
  extern "system" {
    fn CreateRectRgn(x1: i32, y1: i32, x2: i32, y2: i32) -> Hrgn;
    fn DeleteObject(ho: Hrgn) -> Bool;
  }

  // ---------- Win32 原始 FFI（kernel32：枚举并结束指定目录下的 chrome.exe，用于覆盖升级内核） ----------
  type Handle = *mut c_void;
  const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
  const PROCESS_TERMINATE: u32 = 0x0001;
  const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
  const INVALID_HANDLE_VALUE_ISIZE: isize = -1;

  #[repr(C)]
  struct ProcessEntry32W {
    dw_size: u32,
    cnt_usage: u32,
    th32_process_id: u32,
    th32_default_heap_id: usize,
    th32_module_id: u32,
    cnt_threads: u32,
    th32_parent_process_id: u32,
    pc_pri_class_base: i32,
    dw_flags: u32,
    sz_exe_file: [u16; 260],
  }

  #[link(name = "kernel32")]
  extern "system" {
    fn CreateToolhelp32Snapshot(dw_flags: u32, th32_process_id: u32) -> Handle;
    fn Process32FirstW(h_snapshot: Handle, lppe: *mut ProcessEntry32W) -> i32;
    fn Process32NextW(h_snapshot: Handle, lppe: *mut ProcessEntry32W) -> i32;
    fn OpenProcess(dw_desired_access: u32, b_inherit_handle: i32, dw_process_id: u32) -> Handle;
    fn QueryFullProcessImageNameW(
      h_process: Handle,
      dw_flags: u32,
      lp_exe_name: *mut u16,
      lpdw_size: *mut u32,
    ) -> i32;
    fn TerminateProcess(h_process: Handle, u_exit_code: u32) -> i32;
    fn CloseHandle(h_object: Handle) -> i32;
    fn GetCurrentProcessId() -> u32;
    fn GetCurrentThreadId() -> u32;
    fn ResumeThread(h_thread: Handle) -> u32;
  }

  /// v27（问题 #4）：CREATE_SUSPENDED —— 新进程主线程挂起启动，等启动屏蔽钩子就绪后再恢复。
  const CREATE_SUSPENDED: u32 = 0x0000_0004;

  /// 结束指定目录下的所有 `chrome.exe`（仅匹配可执行文件路径在 dirs 下的进程，
  /// 不碰用户自己的 Google Chrome）。用于内核版本重装/降级覆盖前释放文件占用。
  fn kill_chrome_processes_in_dirs(dirs: &[PathBuf]) -> usize {
    let norm_dirs: Vec<String> = dirs
      .iter()
      .map(|d| {
        d.to_string_lossy()
          .replace('/', "\\")
          .trim_end_matches('\\')
          .to_ascii_lowercase()
      })
      .filter(|d| !d.is_empty())
      .collect();
    if norm_dirs.is_empty() {
      return 0;
    }
    let mut killed = 0usize;
    unsafe {
      let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
      if snap.is_null() || snap as isize == INVALID_HANDLE_VALUE_ISIZE {
        return 0;
      }
      let self_pid = GetCurrentProcessId();
      let mut entry: ProcessEntry32W = std::mem::zeroed();
      entry.dw_size = std::mem::size_of::<ProcessEntry32W>() as u32;
      let mut has_entry = Process32FirstW(snap, &mut entry) != 0;
      while has_entry {
        let pid = entry.th32_process_id;
        if pid != 0 && pid != self_pid {
          let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE, 0, pid);
          if !h.is_null() {
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            if QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) != 0 && len > 0 {
              let path = String::from_utf16_lossy(&buf[..len as usize])
                .replace('/', "\\")
                .to_ascii_lowercase();
              let matched = path.ends_with("\\chrome.exe")
                && norm_dirs
                  .iter()
                  .any(|dir| path.starts_with(&format!("{dir}\\")));
              if matched && TerminateProcess(h, 1) != 0 {
                killed += 1;
              }
            }
            CloseHandle(h);
          }
        }
        has_entry = Process32NextW(snap, &mut entry) != 0;
      }
      CloseHandle(snap);
    }
    killed
  }

  const GWL_STYLE: i32 = -16;
  const GWL_EXSTYLE: i32 = -20;
  const GWLP_HWNDPARENT: i32 = -8;
  const WS_VISIBLE: isize = 0x1000_0000;
  const WS_POPUP: isize = 0x8000_0000;
  const WS_CHILD: isize = 0x4000_0000;
  const WS_CLIPSIBLINGS: isize = 0x0400_0000;
  const WS_CLIPCHILDREN: isize = 0x0200_0000;
  const WS_BORDER: isize = 0x0080_0000;
  const WS_DLGFRAME: isize = 0x0040_0000;
  const WS_CAPTION: isize = 0x00C0_0000;
  const WS_THICKFRAME: isize = 0x0004_0000;
  const WS_MINIMIZEBOX: isize = 0x0002_0000;
  const WS_MAXIMIZEBOX: isize = 0x0001_0000;
  const WS_SYSMENU: isize = 0x0008_0000;
  const WS_EX_DLGMODALFRAME: isize = 0x0000_0001;
  const WS_EX_TOOLWINDOW: isize = 0x0000_0080;
  const WS_EX_WINDOWEDGE: isize = 0x0000_0100;
  const WS_EX_CLIENTEDGE: isize = 0x0000_0200;
  const WS_EX_STATICEDGE: isize = 0x0002_0000;
  const WS_EX_APPWINDOW: isize = 0x0004_0000;
  /// v28（问题 #8）：分层窗口样式与 0 透明度（仅在启动隐藏阶段使用，显示前必剥除）。
  const WS_EX_LAYERED: isize = 0x0008_0000;
  const LWA_ALPHA: u32 = 0x0000_0002;
  const DWMWA_NCRENDERING_POLICY: u32 = 2;
  const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
  const DWMWA_BORDER_COLOR: u32 = 34;
  const DWMNCRP_ENABLED: i32 = 1;
  const DWMNCRP_DISABLED: i32 = 2;
  const DWMWCP_DEFAULT: i32 = 0;
  const DWMWCP_DONOTROUND: i32 = 1;
  const DWMWA_COLOR_DEFAULT: u32 = 0xFFFF_FFFF;
  const DWMWA_COLOR_NONE: u32 = 0xFFFF_FFFE;

  #[link(name = "dwmapi")]
  extern "system" {
    fn DwmSetWindowAttribute(
      hwnd: Hwnd,
      dw_attribute: u32,
      pv_attribute: *const c_void,
      cb_attribute: u32,
    ) -> i32;
    /// v31.1：读窗口可见外框（去掉 DWM 隐形缩放边），用于弹出大窗尺寸/位置精确换算。
    fn DwmGetWindowAttribute(
      hwnd: Hwnd,
      dw_attribute: u32,
      pv_attribute: *mut c_void,
      cb_attribute: u32,
    ) -> i32;
  }

  const DWMWA_EXTENDED_FRAME_BOUNDS: u32 = 9;
  const MONITOR_DEFAULTTONEAREST: u32 = 2;

  /// Win32 MONITORINFO（cbSize + rcMonitor + rcWork + dwFlags）。
  #[repr(C)]
  struct MonitorInfo {
    cb_size: u32,
    rc_monitor: Rect,
    rc_work: Rect,
    dw_flags: u32,
  }

  // ---------- v22：Win32 DPAPI（crypt32 / kernel32）用于本地解密 fp-chromium Cookie 主密钥 ----------
  #[repr(C)]
  struct DataBlob {
    cb_data: u32,
    pb_data: *mut u8,
  }

  #[link(name = "crypt32")]
  extern "system" {
    fn CryptUnprotectData(
      p_data_in: *mut DataBlob,
      ppsz_data_descr: *mut *mut u16,
      p_optional_entropy: *mut DataBlob,
      pv_reserved: *mut c_void,
      p_prompt_struct: *mut c_void,
      dw_flags: u32,
      p_data_out: *mut DataBlob,
    ) -> i32;
  }

  #[link(name = "kernel32")]
  extern "system" {
    fn LocalFree(h_mem: *mut c_void) -> *mut c_void;
  }

  const EVENT_OBJECT_CREATE: u32 = 0x8000;
  const EVENT_OBJECT_SHOW: u32 = 0x8002;
  const OBJID_WINDOW: i32 = 0;
  const CHILDID_SELF: i32 = 0;
  const WINEVENT_OUTOFCONTEXT: u32 = 0x0000;
  const WINEVENT_SKIPOWNPROCESS: u32 = 0x0002;
  const SW_HIDE: i32 = 0;
  const SW_SHOWNORMAL: i32 = 1;
  const SW_SHOWNOACTIVATE: i32 = 4;
  /// v32.3：独立原生浏览器窗口「打开 / 置顶」用。
  const SW_SHOW: i32 = 5;
  const SW_RESTORE: i32 = 9;
  const SM_CXSCREEN: i32 = 0;
  const SM_CYSCREEN: i32 = 1;
  const SWP_NOSIZE: u32 = 0x0001;
  const SWP_NOMOVE: u32 = 0x0002;
  const SWP_NOZORDER: u32 = 0x0004;
  const SWP_NOACTIVATE: u32 = 0x0010;
  const SWP_FRAMECHANGED: u32 = 0x0020;
  const SWP_SHOWWINDOW: u32 = 0x0040;
  const RDW_INVALIDATE: u32 = 0x0001;
  const RDW_ERASE: u32 = 0x0004;
  const RDW_FRAME: u32 = 0x0020;
  const RDW_ALLCHILDREN: u32 = 0x0080;
  const RDW_UPDATENOW: u32 = 0x0100;
  const WM_SIZE: u32 = 0x0005;
  const WM_MOVE: u32 = 0x0003;
  const WM_MOVING: u32 = 0x0216;
  const WM_WINDOWPOSCHANGING: u32 = 0x0046;
  const WM_WINDOWPOSCHANGED: u32 = 0x0047;
  const WM_ENTERSIZEMOVE: u32 = 0x0231;
  const WM_EXITSIZEMOVE: u32 = 0x0232;
  const WM_SIZING: u32 = 0x0214;
  /// v35.1：子窗口补挂最大化按钮命中透传子类用的消息常量。
  const WM_PARENTNOTIFY: u32 = 0x0210;
  const WM_NCHITTEST: u32 = 0x0084;
  const HTTRANSPARENT: isize = -1;
  /// v35.2：WM_PARENTNOTIFY 的 LOWORD(wParam) 事件值——只在子窗口创建/销毁时重挂子类。
  const WM_CREATE_NOTIFY: u32 = 0x0001;
  const WM_DESTROY_NOTIFY: u32 = 0x0002;
  /// v35.1：子窗口轻量子类化 id（与主窗口 0x4650_444B 区分）。
  const CHILD_SUBCLASS_ID_MAXHIT: usize = 0x4650_4348;
  /// v35.2：补挂深层 WebView2 子窗口的最低间隔（毫秒）——轮询线程低频节流补挂，防深层后代漏挂。
  const CHILD_SUBCLASS_SWEEP_INTERVAL_MS: u64 = 1000;
  /// v28（问题 #3）：优雅关闭消息，让 Chromium 正常退出并把内存 Cookie 刷入 SQLite。
  const WM_CLOSE: u32 = 0x0010;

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
    /// 已应用的贴靠裁剪区域参数 (l, t, r, b, hole_w, hole_h)；未应用/需重裁时为 None。
    clip_applied: Option<(i32, i32, i32, i32, i32, i32)>,
    /// 是否已把「弹出大窗」样式/位置应用到该窗口（首次以 detached 模式拉起时由轮询应用）。
    detached_applied: bool,
    view: ViewState,
    /// 该账号指纹浏览器的 CDP 调试端口（用于同步自动审批开关与 Cookie 回写）。
    cdp_port: u16,
    /// 主页面 targetId 与已注册的自动审批新文档脚本 identifier。
    target_id: Option<String>,
    script_id: Option<String>,
    /// 账号所属服务标识，用于按该服务允许的域名过滤要回写的 Cookie。
    provider_id: String,
    /// 账号资料根目录 <app_data>/profiles/<uuid>（fp-chromium 位于其下）。
    profile_dir: PathBuf,
    /// 最近一次处于可见状态的时间（后台超过阈值未可见时自动休眠）。
    last_visible_at: Instant,
    /// 最近一次检查指纹浏览器 Cookie 变化的时间。
    last_cookie_check_at: Instant,
    /// v24：快速文件指纹检查（每 ~1.5 秒）的时间与上一次 Cookies 数据库签名（大小 + mtime）。
    /// 登录成功写入 Cookie 后 Cookies / -wal 变化会立刻触发一次同步，无需等满 10 秒。
    last_cookie_quick_check_at: Instant,
    last_cookie_sig: String,
    /// v24：上次因文件变化强制即时同步的时间（节流，避免浏览过程中频繁读库）。
    last_cookie_quick_sync_at: Option<Instant>,
    /// 最近一次已知的 Cookie 语义指纹（与账号导入存储一致时跳过回写）。
    cookie_fingerprint: String,
    /// v27（问题 #2）：最近一次已触发「未变指纹也刷新登录态」的 Cookie 指纹（每个指纹只触发一次）。
    auth_refresh_fp: String,
    cookie_sync_inflight: bool,
    /// 上一次 SetWindowPos 实际应用的屏幕物理矩形；未变化时跳过 Win32 调用。
    last_applied_rect: Option<(i32, i32, i32, i32)>,
    /// v14：上一次尝试 SetWindowPos 的时间（节流保护：窗口被 Chromium 拉回时绝不以 30fps 反复重设造成跳动）。
    last_pos_attempt: Option<Instant>,
    /// v14：上一次记录「裁剪区域被重置并重套」日志的时间（最多每 10 秒一条，避免刷日志）。
    last_region_relog: Option<Instant>,
    /// 是否处于「弹出独立大窗」状态：为 true 时暂停贴靠控制并恢复标准窗口边框/标题栏。
    detached: bool,
    /// v31.2：当前实例是否为「100% 纯原生大窗」（弹出大窗优雅重拉）：
    /// 零 SetWindowRgn / 零 WS_POPUP / 零挂起隐藏 / 零 owner，轮询线程绝不碰它的窗口。
    native_window: bool,
    /// v32.3 路线B：独立原生窗口首次发现时已做过一次「普通应用窗口 / 任务栏 / Alt+Tab」样式校正。
    standalone_chrome_ready: bool,
    /// v11：下一轮询帧强制执行一次完整的重新贴靠（重新剥样式 + 重设裁剪区域 + SWP_FRAMECHANGED）。
    force_resync: bool,
    /// 拉起时使用的代理 URL 字符串（弹出大窗被关闭后自动收回贴靠重拉起时复用）。
    proxy_url: Option<String>,
    /// 拉起时的入口 URL（弹出大窗被关闭后自动收回贴靠重拉起时复用）。
    entry_url: String,
    /// v13：当前已应用的网页等比适配目标 hole 尺寸（CSS px）。None = 未缩放（1:1 原生视口 / 弹出大窗）。
    viewport_applied: Option<(i32, i32)>,
    /// v13：是否有一个 CDP 等比适配任务正在进行（避免每帧重复下发）。
    viewport_inflight: bool,
    /// v13：上一次尝试下发适配的时间（失败时节流重试，避免 33ms 刷请求）。
    viewport_last_attempt: Option<Instant>,
    /// v13：已注册的「新文档自动应用 root zoom」脚本 identifier（导航后仍生效）。
    fit_script_id: Option<String>,
    /// v17：Chrome 网页内容子窗口相对窗口外框的裁剪偏移 (left, top, right, bottom)，
    /// 由子窗口 Chrome_RenderWidgetHostHWND 实测得到（自动适应任意 DPI / 地址栏高度）。
    content_insets: Option<DockCrop>,
    /// v18：剥成 WS_POPUP 后的短时间内持续重测裁剪偏移（等 Chrome 按新窗口样式完成重排）。
    crop_settle_until: Option<Instant>,
    /// v19：显示前「外框/裁剪区域校验」连续失败的次数；超过 40 帧后兜底显示，避免永远隐藏。
    show_fail_count: u32,
    /// v17：是否已经把该窗口从任务栏移除（ITaskbarList::DeleteTab）。
    taskbar_removed: bool,
    /// v28：是否为隐藏协议兜底内核（SW_HIDE 启动，不参与舞台自动回收与 WM_CLOSE 等待）。
    hidden_rescue: bool,
    /// v28：上一帧 should_show 状态（发生切换时立即 8ms 高频重贴显示）。
    should_show_prev: bool,
    /// v30（问题 #2）：主屏应显示但一直未 shown（白板）的起始时间；用于贴靠自愈。
    /// v31.1：保持真实起始时刻，绝不在这里被重置（否则 4 秒重启自愈永远进不去）。
    unshown_since: Option<Instant>,
    /// v31.1：上一次「贴靠自愈重走流程」的时间（1.5 秒节流，单独记，不再动 unshown_since）。
    last_unshown_reheal_at: Option<Instant>,
    /// v31.1：当前帧是否用估算兜底 crop 显示（只用于日志，绝不写入 content_insets）。
    using_fallback_crop: bool,
    /// v31.4：零 CDP 原生 F5 首启轻推——置 true 表示已完成（标题正常或 3 次补推用完）。
    cold_nudge_sent: bool,
    /// v31.17：已发出的 F5 补推次数（最多 3 次，对应 1.2s / 3.0s / 5.5s 三个时间点）。
    cold_nudge_attempts: u8,
    /// v31.4：窗口首次可见（贴靠 shown = true / 纯原生大窗首次可见）后开始计时的起点；
    /// v31.17：在 1.2s / 3.0s / 5.5s 最多检查 3 次，标题一旦正常立刻停止补推。
    first_title_check_at: Option<Instant>,
    /// v31.4：本实例拉起时是否走「CDP about:blank → 写 Cookie → Page.navigate」注入流程；
    /// 为 true 时跳过 F5 首启轻推，避免打断 Cookie 注入。
    cookie_inject_cdp: bool,
    /// v28：拉起时使用的账号时区（IANA，经 TZ 环境变量生效），重启/重新拉起时复用。
    timezone: Option<String>,
    /// v35.5：拉起时使用的账号级「浏览器启动语言」设置（None = 跟随平台设置），重启/重新拉起时复用。
    launch_lang: Option<String>,
    /// v28：实例拉起时间（新拉起账号给前端上报布局的宽限期，避免误回收）。
    launched_at: Instant,
    /// v32.2：贴靠自愈节拍——每 ~500ms 复核一次裁剪区/DWM 属性/内容子窗口实际位置。
    last_heal_at: Option<Instant>,
  }

  /// 右侧多开分屏中的一个格子（CSS 像素矩形，相对于前端视口左上角）。
  #[derive(Clone)]
  struct SplitSlot {
    uuid: String,
    rect: (f64, f64, f64, f64),
  }

  /// 协议账号外部 OAuth 授权窗口的前端可视矩形（CSS 像素）与所属视口尺寸。
  #[derive(Clone, Copy, Default)]
  struct AuthViewState {
    visible: bool,
    rect: Option<(f64, f64, f64, f64)>,
    view: (f64, f64),
  }

  /// v31.5（需求 9）：协议授权窗口（Cue/Hark/Dot/Gemini）最近一次拉起的参数，
  /// 供「弹出大窗 / 收回贴靠」优雅关闭旧窗口后以同一授权 URL / 资料目录 / 代理重新拉起。
  #[derive(Clone)]
  struct AuthLaunchSpec {
    url: String,
    profile_dir: Option<PathBuf>,
    proxy_url: Option<String>,
    /// v35.1：授权窗口所属平台（cue / hark / dot / gemini 等）——重启窗口时按平台语言设置追加 `--lang=`。
    provider_id: Option<String>,
    /// v35.5：授权窗口所属账号的时区（「跟随代理」语言按出口时区反推）与账号级语言设置。
    timezone: Option<String>,
    launch_lang: Option<String>,
  }

  struct SharedState {
    main_hwnd: isize,
    accounts: HashMap<String, AccountInstance>,
    /// 目标账号当前没有运行中的 chrome.exe 时，记录用户点击「弹出大窗/收回贴靠」选择的目标模式，
    /// 由上层自动重新拉起 fingerprint-chromium 后消费并应用。
    pending_detached: HashMap<String, bool>,
    /// v31.2：「弹出大窗」纯原生重拉标记：本次拉起走 100% 纯原生大窗（零裁剪/零挂起隐藏）。
    pending_native: HashSet<String>,
    /// v31.2：弹出大窗前所在位置（0=单屏；1..=4=分屏格序号+1），用于收回贴靠回原位与诊断。
    detached_origin: HashMap<String, u8>,
    poller_started: bool,
    /// 指挥室当前的“自动审批”开关，启动新页面与运行中页面都以此为准。
    auto_approve_enabled: bool,
    /// 主窗口句柄的 AppHandle（用于后台 Cookie 回写与休眠日志）。
    app: Option<AppHandle>,
    /// 右侧舞台布局模式：1 = 单窗，2 = 两分屏，4 = 四宫格。
    split_mode: u32,
    /// 前端 CSS 视口宽高（用于把 CSS 像素矩形等比例换算为主窗口客户区物理像素）。
    split_view: (f64, f64),
    /// 当前分屏中每个可见格子的账号 uuid 与其 CSS 像素矩形。
    split_slots: Vec<SplitSlot>,
    /// v22：前端当前钉在右侧舞台上的全部账号 uuid（单窗当前账号 + 2/4 分屏所有已占格账号，
    /// 含被选号浮层/弹窗遮挡暂时不上报矩形的格）。这些账号一律视为活跃、永不被自动休眠回收。
    pinned_uuids: HashSet<String>,
    /// v11：前端实测的「单窗」可视矩形（CSS 像素，相对视口左上角）与所属账号 uuid。
    /// 前端在每次 render / resize / 模式切换 / 收回贴靠 / 最大化还原 / DPI 变化时立即上报，
    /// 作为单窗贴靠的唯一权威几何（不再依赖 left_pane_width*zoom 推算，避免切换后漂移）。
    single_slot: Option<(String, (f64, f64, f64, f64))>,
    /// 前端是否已上报过至少一次舞台布局；未上报前单窗退回 note_view_state 的 rect。
    layout_reported: bool,
    /// 协议账号外部 OAuth 授权窗口的前端舞台矩形，按账号 uuid 索引。
    auth_views: HashMap<String, AuthViewState>,
    /// v31.5（需求 9）：协议授权窗口启动参数（授权 URL / 资料目录 / 代理），按账号 uuid 索引。
    auth_launch_specs: HashMap<String, AuthLaunchSpec>,
    /// v17：布局代数：每次 set_split_layout 的槽位矩形/视口尺寸/模式真正变化时 +1。
    /// 尺寸拖拽结束后，轮询线程靠它判断「前端新坐标是否已到」。
    layout_gen: u64,
  }

  /// 贴靠轮询间隔（约 30fps，拖动/缩放更跟手）。
  const FP_POLL_INTERVAL_MS: u64 = 33;
  /// 指纹浏览器 Cookie 变化检测间隔。
  const FP_COOKIE_SYNC_INTERVAL_SECS: u64 = 10;
  /// v24：Cookies 数据库文件签名快速检查间隔（登录后尽快发现变化）。
  const FP_COOKIE_QUICK_CHECK_MS: u64 = 1500;
  /// v24：两次即时同步之间的最小间隔（节流，避免浏览过程中频繁读库/挂 CDP）。
  const FP_COOKIE_QUICK_SYNC_MIN_GAP_MS: u64 = 4000;

  static STATE: OnceLock<Mutex<SharedState>> = OnceLock::new();
  static ACTIVE_NOTICE_SHOWN: AtomicBool = AtomicBool::new(false);
  /// v23：全局保存一次 AppHandle，供协议模式兜底拉起隐藏 CDP 内核时使用。
  static APP_HANDLE: OnceLock<AppHandle> = OnceLock::new();
  /// v24：账号会话代号；用户退出登录/清理会话/删除账号时递增，使清空之前已经开始或
  /// 尚未完成的 Cookie 同步任务立即失效，绝不把旧登录态又合并回写回来。
  static SESSION_EPOCHS: OnceLock<Mutex<HashMap<String, u64>>> = OnceLock::new();
  /// v29（问题 #1）：指纹内核启用时，显式导入的 Cookie 不再写入共享 WebView2，而是按账号 uuid
  /// 暂存在这里，等该账号的 fp-chromium 下次启动时经 cdp_bootstrap 仅注入这批属于自己的 Cookie。
  static PENDING_IMPORTED_COOKIES: OnceLock<Mutex<HashMap<String, Vec<ImportedCookieSpec>>>> =
    OnceLock::new();
  /// v29（问题 #7）：贴靠轮询线程的即时唤醒信号（Mutex<代数> + Condvar）。
  static POLLER_WAKE: OnceLock<(Mutex<u64>, std::sync::Condvar)> = OnceLock::new();
  /// v30（问题 #2）：主屏账号内核实例缺失时的自动重拉 / 手动休眠抑制记录（uuid -> 最近一次动作时间）。
  static WATCHDOG_LAST_ACTION: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();

  fn watchdog_last_action_map() -> &'static Mutex<HashMap<String, Instant>> {
    WATCHDOG_LAST_ACTION.get_or_init(|| Mutex::new(HashMap::new()))
  }

  /// 手动休眠/释放后给该账号设一个抑制窗口，避免轮询自愈立即又把它拉起来。
  fn watchdog_suppress(uuid: &str) {
    let clean = uuid.trim();
    if clean.is_empty() {
      return;
    }
    if let Ok(mut m) = watchdog_last_action_map().lock() {
      m.insert(clean.to_string(), Instant::now());
    }
  }

  /// 自愈重拉节流：同一 uuid 至少间隔 min_gap 才允许再触发一次；允许时记下本次时间。
  fn watchdog_allow_action(uuid: &str, min_gap: Duration) -> bool {
    let clean = uuid.trim();
    if clean.is_empty() {
      return false;
    }
    let mut m = watchdog_last_action_map()
      .lock()
      .unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    if let Some(last) = m.get(clean) {
      if now.saturating_duration_since(*last) < min_gap {
        return false;
      }
    }
    m.insert(clean.to_string(), now);
    true
  }

  fn pending_imported_cookies_map() -> &'static Mutex<HashMap<String, Vec<ImportedCookieSpec>>> {
    PENDING_IMPORTED_COOKIES.get_or_init(|| Mutex::new(HashMap::new()))
  }

  pub fn set_pending_imported_cookies(uuid: &str, specs: &[ImportedCookieSpec]) {
    let clean = uuid.trim();
    if clean.is_empty() {
      return;
    }
    if let Ok(mut map) = pending_imported_cookies_map().lock() {
      if specs.is_empty() {
        map.remove(clean);
      } else {
        map.insert(clean.to_string(), specs.to_vec());
      }
    }
  }

  pub fn pending_imported_cookies_for(uuid: &str) -> Vec<ImportedCookieSpec> {
    pending_imported_cookies_map()
      .lock()
      .ok()
      .and_then(|map| map.get(uuid.trim()).cloned())
      .unwrap_or_default()
  }

  pub fn clear_pending_imported_cookies(uuid: &str) {
    if let Ok(mut map) = pending_imported_cookies_map().lock() {
      map.remove(uuid.trim());
    }
  }

  fn poller_wake_slot() -> &'static (Mutex<u64>, std::sync::Condvar) {
    POLLER_WAKE.get_or_init(|| (Mutex::new(0), std::sync::Condvar::new()))
  }

  /// v29（问题 #7）：立即唤醒贴靠轮询线程（布局/侧栏/抽屉/弹窗/拉起变化时 0ms 响应，不再等 33ms）。
  pub fn wake_poller() {
    if let Some(slot) = POLLER_WAKE.get() {
      if let Ok(mut gen) = slot.0.lock() {
        *gen = gen.wrapping_add(1);
      }
      slot.1.notify_all();
    }
  }

  fn session_epochs() -> &'static Mutex<HashMap<String, u64>> {
    SESSION_EPOCHS.get_or_init(|| Mutex::new(HashMap::new()))
  }

  fn cookie_session_epoch(uuid: &str) -> u64 {
    session_epochs()
      .lock()
      .ok()
      .and_then(|m| m.get(uuid.trim()).copied())
      .unwrap_or(0)
  }

  /// v24：让该账号之前发出的 Cookie 同步任务全部作废（退出登录/清理会话时调用）。
  pub fn invalidate_cookie_session(uuid: &str) {
    let clean = uuid.trim();
    if clean.is_empty() {
      return;
    }
    if let Ok(mut map) = session_epochs().lock() {
      let entry = map.entry(clean.to_string()).or_insert(0);
      *entry = entry.wrapping_add(1);
    }
  }

  /// 删除该账号在外部指纹浏览器目录 `account-<uuid>` 中的授权/登录资料。
  pub fn clear_external_profile(uuid: &str) {
    let clean = uuid.trim();
    if clean.is_empty() {
      return;
    }
    let dir = external_kernel_profile_root().join(format!("account-{clean}"));
    if dir.exists() {
      let _ = std::fs::remove_dir_all(&dir);
    }
  }

  /// v24（安全加固 #6）：彻底注销该账号的内核会话——结束 148 内核与协议授权窗口、
  /// 清掉其外置授权资料目录（account-<uuid>），并作废旧 Cookie 同步任务。
  /// WebView2 资料目录与 fp-chromium 资料目录由调用方随后整体删除。
  pub fn purge_account_kernel_session(uuid: &str) {
    let clean = uuid.trim();
    if clean.is_empty() {
      return;
    }
    invalidate_cookie_session(clean);
    close_account(clean);
    close_auth_window(clean);
    lock_state().auth_launch_specs.remove(clean);
    clear_external_profile(clean);
  }

  pub fn set_app_handle(app: &AppHandle) {
    let _ = APP_HANDLE.set(app.clone());
    let mut st = lock_state();
    if st.app.is_none() {
      st.app = Some(app.clone());
    }
  }

  fn state() -> &'static Mutex<SharedState> {
    STATE.get_or_init(|| {
      Mutex::new(SharedState {
        main_hwnd: 0,
        accounts: HashMap::new(),
        pending_detached: HashMap::new(),
        pending_native: HashSet::new(),
        detached_origin: HashMap::new(),
        poller_started: false,
        auto_approve_enabled: false,
        app: None,
        split_mode: 1,
        split_view: (0.0, 0.0),
        split_slots: Vec::new(),
        pinned_uuids: HashSet::new(),
        single_slot: None,
        layout_reported: false,
        auth_views: HashMap::new(),
        auth_launch_specs: HashMap::new(),
        layout_gen: 0,
      })
    })
  }

  fn lock_state() -> std::sync::MutexGuard<'static, SharedState> {
    state().lock().unwrap_or_else(|e| e.into_inner())
  }

  // ---------- 浏览器路径 / 种子 ----------

  /// 查找本机 Moltskin 159 指纹内核的 chrome.exe（v26 换核，独立安装目录 `moltskin-159`）：
  /// 1. 环境变量 `COMMAND_ROOM_FP_CHROMIUM`（可直接指向 chrome.exe）
  /// 2. 指挥室程序目录：`moltskin-159\chrome.exe`
  /// 3. 账号数据目录：`<app_data>\moltskin-159\chrome.exe`
  /// 4. `%LOCALAPPDATA%\moltskin-159\chrome.exe`
  /// 5. `C:\Program Files\moltskin-159\chrome.exe` 与 `C:\moltskin-159\chrome.exe`
  /// 旧 `fingerprint-chromium`(148) / `apostate-155` 内核不认识 `--moltskin-*` 参数，这里**绝不回退**
  /// 到旧核，避免用未隔离的旧核打开账号页面；旧核目录原样保留供回退/并存。
  /// v31.17：用户在「切换 / 替换内核」里选定内核的持久化文件（仅存 chrome.exe 完整路径，
  /// 绝不动任何账号资料 / Cookie / 代理 / 时区 / FP # 种子）。
  fn active_kernel_pref_path() -> Option<PathBuf> {
    if let Ok(roaming) = std::env::var("APPDATA") {
      let t = roaming.trim();
      if !t.is_empty() {
        return Some(
          PathBuf::from(t)
            .join("com.commandroom.app")
            .join(".fp_active_kernel"),
        );
      }
    }
    None
  }

  fn read_active_kernel_pref_exe() -> Option<PathBuf> {
    let p = active_kernel_pref_path()?;
    let raw = std::fs::read_to_string(p).ok()?;
    let s = raw.trim().trim_matches('"');
    if s.is_empty() {
      return None;
    }
    let exe = PathBuf::from(s);
    if exe.is_file() {
      Some(exe)
    } else {
      None
    }
  }

  fn write_active_kernel_pref_exe(exe: &Path) -> Result<(), String> {
    let Some(p) = active_kernel_pref_path() else {
      return Err("无法定位配置目录（APPDATA 未设置）".to_string());
    };
    if let Some(parent) = p.parent() {
      std::fs::create_dir_all(parent).map_err(|e| format!("创建配置目录失败: {e}"))?;
    }
    std::fs::write(&p, format!("{}\n", exe.to_string_lossy()))
      .map_err(|e| format!("写入当前内核配置失败: {e}"))
  }

  pub fn resolve_chrome(profile_dir: &Path) -> Option<PathBuf> {
    if let Ok(raw) = std::env::var("COMMAND_ROOM_FP_CHROMIUM") {
      let p = PathBuf::from(raw.trim().trim_matches('"'));
      if p.is_file() {
        return Some(p);
      }
    }
    // v31.17：优先使用用户在「切换 / 替换内核」中选定的内核；未选过时保持原有自动发现顺序。
    if let Some(active_exe) = read_active_kernel_pref_exe() {
      return Some(active_exe);
    }
    let new_dir = crate::fp_browser::FP_KERNEL_INSTALL_DIR_NAME;
    let mut cands: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
      if let Some(dir) = exe.parent() {
        cands.push(dir.join(new_dir).join("chrome.exe"));
      }
    }
    // profile_dir = <app_data>/profiles/<uuid> → app_data = parent().parent()
    if let Some(app_data) = profile_dir.parent().and_then(|p| p.parent()) {
      cands.push(app_data.join(new_dir).join("chrome.exe"));
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
      cands.push(PathBuf::from(&local).join(new_dir).join("chrome.exe"));
    }
    cands.push(PathBuf::from(format!(r"C:\Program Files\{new_dir}\chrome.exe")));
    cands.push(PathBuf::from(format!(r"C:\{new_dir}\chrome.exe")));
    cands.into_iter().find(|p| p.is_file())
  }

  /// v26：Moltskin 159 官方 zip 自带同目录 `159.0.8154.59.manifest`（SxS 程序集清单，内含
  /// assemblyIdentity 与 chrome_elf.dll）以及完整 `chrome.dll` / `chrome_elf.dll` / `dxcompiler.dll`。
  /// 与 148 / Apostate 155 不同，本版**绝不改写** chrome.exe 内嵌 `RT_MANIFEST`（官方包本来就不写
  /// PerMonitorV2，由 Chromium 运行时自开高 DPI，改写只会篡改官方二进制哈希），这里只做
  /// 「原生清单/核心文件缺失才提示重装」的简单保护。
  pub fn ensure_moltskin_manifest(chrome_exe: &Path) -> Result<(), String> {
    let Some(dir) = chrome_exe.parent() else {
      return Ok(());
    };
    if !chrome_exe.is_file() {
      return Ok(());
    }
    let is_moltskin_dir = dir
      .file_name()
      .and_then(|n| n.to_str())
      .map(|n| n.to_ascii_lowercase().starts_with("moltskin-"))
      .unwrap_or(false);
    if !is_moltskin_dir {
      return Ok(());
    }
    // v31.5：升级安装新内核后目录里的 `.fp_kernel_tag` 会记录实际版本（例如 159.0.8154.59 / 160.x）；
    // 优先按已记录版本定位 `<version>.manifest`，无记录时回退固定版。
    let recorded_version = read_kernel_tag(dir);
    let pinned_tag = crate::fp_browser::FP_KERNEL_PINNED_TAG;
    let expected_tag = recorded_version
      .as_deref()
      .filter(|v| is_safe_release_tag(v))
      .unwrap_or(pinned_tag);
    let manifest_path = dir.join(format!("{expected_tag}.manifest"));
    let manifest_ok = std::fs::read_to_string(&manifest_path)
      .map(|text| moltskin_assembly_manifest_is_valid(&text, expected_tag))
      .unwrap_or(false);
    let core_ok = dir.join("chrome.dll").is_file() && dir.join("chrome_elf.dll").is_file();
    if manifest_ok && core_ok {
      return Ok(());
    }
    let err = format!(
      "Moltskin {expected_tag} 内核文件不完整（缺少或损坏 {} / chrome.dll / chrome_elf.dll）；请点击左下角指纹按钮重新安装指纹内核",
      manifest_path.display()
    );
    crate::observability::log_event("WARN", "fp", &err);
    Err(err)
  }

  /// 校验 Moltskin 原生 `159.0.8154.59.manifest` 是否为合法的极简 SxS 程序集清单。
  fn moltskin_assembly_manifest_is_valid(text: &str, pinned_tag: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let has_root = lower.contains("<assembly") && lower.contains("</assembly>");
    let has_identity = lower.contains("assemblyidentity")
      && (lower.contains(&format!("name='{pinned_tag}'"))
        || lower.contains(&format!("name=\"{pinned_tag}\"")))
      && (lower.contains(&format!("version='{pinned_tag}'"))
        || lower.contains(&format!("version=\"{pinned_tag}\"")));
    let has_elf = lower.contains("<file") && lower.contains("chrome_elf.dll");
    // SxS 程序集清单不能包含 <application>（否则会触发 os error 14001）
    let no_app = !lower.contains("<application");
    has_root && has_identity && has_elf && no_app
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

  /// 该账号当前生效的指纹种子：优先使用 `.fp_seed_override` 保存的自定义种子，
  /// 否则仍由账号 UUID 决定性生成。
  pub fn resolve_seed(uuid: &str, profile_dir: &Path) -> u32 {
    crate::fp_browser::read_seed_override(profile_dir).unwrap_or_else(|| seed_for_uuid(uuid))
  }

  /// v26：由账号的 FP # 种子确定性派生 Moltskin 独立噪声子种子（恒为非零 u32）。
  /// 不同域（canvas / client-rects / audio）用不同 FNV 域常量混合，互不相同；换新指纹后同步变化。
  fn derive_moltskin_noise_seed(seed: u32, domain: &str) -> u32 {
    let mut h: u32 = 2166136261;
    for b in domain.as_bytes() {
      h ^= *b as u32;
      h = h.wrapping_mul(16777619);
    }
    h ^= seed;
    h = h.wrapping_mul(0x85eb_ca6b);
    h ^= h >> 13;
    h = h.wrapping_mul(0xc2b2_ae35);
    h ^= h >> 16;
    // 收到 31 位正整数区间（1..=0x7FFF_FFFF），对 u32 / 有符号 int 解析都安全，且恒非零。
    let v = h & 0x7fff_ffff;
    if v == 0 {
      1
    } else {
      v
    }
  }

  /// v26：Moltskin 159 基础启动参数（与 Moltskin 官方 launcher 对齐）。
  /// v30（问题 #6）：额外关闭 Chromium 组件更新（`--disable-component-update`）——阻止后台静默下载
  /// SODA 语音包、Widevine/WasmTts 等组件 CRX 与组件缓存（实测单机 30 个账号被吃掉 ~12.8 GB）；
  /// 该开关不改变 UA/Canvas/WebGL 等任何指纹面、不建立调试端口、不影响 Turnstile，已放行网页正常功能。
  fn append_moltskin_base_args(cmd: &mut Command, user_data_dir: &Path) {
    cmd.arg(format!("--user-data-dir={}", user_data_dir.display()));
    cmd.arg("--no-first-run");
    cmd.arg("--no-default-browser-check");
    cmd.arg("--disable-backgrounding-occluded-windows");
    cmd.arg("--disable-renderer-backgrounding");
    cmd.arg("--disable-component-update");
  }

  /// v39.6：为 `--lang=` 找到 Chromium `locales/` 目录里真实存在的 UI 语言包名。
  /// Chromium 只有少数语言包保留地区后缀（en-US / en-GB / zh-CN / zh-TW / pt-BR / pt-PT / es-419），
  /// 其余如 ja.pak / ko.pak / de.pak / fr.pak 只有基础语言名；传 `--lang=ja-JP` 会找不到 `ja-JP.pak`
  /// 而静默回退到系统语言。优先按 `<exe_dir>/locales/*.pak` 实际文件（大小写不敏感）判定；
  /// 找不到 locales 目录时按 Chromium 命名规则兜底：保留上述 7 个地区包，其余 `xx-YY` 取 `xx`。
  fn chromium_ui_lang_flag(exe: &std::path::Path, lang: &str) -> String {
    let lang = lang.trim();
    if lang.is_empty() {
      return String::new();
    }
    if let Some(dir) = exe
      .parent()
      .map(|parent| parent.join("locales"))
      .filter(|dir| dir.is_dir())
    {
      let mut pak_stems: Vec<String> = Vec::new();
      if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
          let path = entry.path();
          let is_pak = path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.eq_ignore_ascii_case("pak"))
            .unwrap_or(false);
          if !is_pak {
            continue;
          }
          if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
            pak_stems.push(stem.to_string());
          }
        }
      }
      if let Some(stem) = pak_stems
        .iter()
        .find(|stem| stem.eq_ignore_ascii_case(lang))
      {
        return stem.clone();
      }
      if let Some((base, _)) = lang.split_once('-') {
        let base = base.trim();
        if !base.is_empty() {
          if let Some(stem) = pak_stems
            .iter()
            .find(|stem| stem.eq_ignore_ascii_case(base))
          {
            return stem.clone();
          }
        }
      }
    }
    const REGION_PAK_LANGS: [&str; 7] = [
      "en-US", "en-GB", "zh-CN", "zh-TW", "pt-BR", "pt-PT", "es-419",
    ];
    if let Some(canonical) = REGION_PAK_LANGS
      .iter()
      .find(|code| code.eq_ignore_ascii_case(lang))
    {
      return (*canonical).to_string();
    }
    match lang.split_once('-') {
      Some((base, _)) if !base.trim().is_empty() => base.trim().to_string(),
      _ => lang.to_string(),
    }
  }

  /// v35.5：统一五档「语言」设置（跟随系统 / 跟随代理 / 英文 / 日文 / 手填 BCP-47 语言码）——
  /// 账号级设置优先于平台级设置；`跟随代理` 依据账号已探测的代理出口时区反推语言；
  /// 跟随系统 / 直连 / 代理地区未识别 → 不追加 `--lang` / `--accept-lang` / `--moltskin-locale`。
  /// v39.6：`--lang=` 改用 `chromium_ui_lang_flag`（真实 .pak 名，如 ja-JP→ja）；
  /// `--accept-lang=` 仍为完整 BCP-47 优先并补基础语言（如 ja-JP,ja）；内核具备
  /// `moltskin-locale` 能力时再追加 `--moltskin-locale=<完整 BCP-47>`。
  /// 普通打开、重启窗口与授权窗口（open_auth_window）全部走同一份判定；绝不改动任何 `--moltskin-*` 指纹参数。
  fn append_launch_lang_arg(
    cmd: &mut Command,
    account_launch_lang: Option<&str>,
    provider_id: &str,
    timezone: Option<&str>,
  ) {
    if let Some(lang) =
      crate::fp_browser::resolve_launch_lang_flag(account_launch_lang, provider_id, timezone)
    {
      let exe_path = std::path::PathBuf::from(cmd.get_program());
      let ui_lang = chromium_ui_lang_flag(&exe_path, &lang);
      if !ui_lang.is_empty() {
        cmd.arg(format!("--lang={ui_lang}"));
      }
      let accept_lang = match lang.split_once('-') {
        Some((base, _)) if !base.is_empty() && base != lang.as_str() => {
          format!("{lang},{base}")
        }
        _ => lang.clone(),
      };
      cmd.arg(format!("--accept-lang={accept_lang}"));
      if let Some(caps) = crate::fp_browser::moltskin_kernel_capabilities(&exe_path) {
        if caps.contains("moltskin-locale") {
          cmd.arg(format!("--moltskin-locale={lang}"));
        }
      }
    }
  }

  /// v26：Moltskin 159 指纹与反检测启动参数（基于账号 FP # 种子确定性派生、每账号独立且稳定）。
  /// 不传 `--moltskin-screen-metrics`（不压用户真实 devicePixelRatio，窗口继承真实高清缩放比，
  /// 对齐 148 的清晰度）；不传 `--fingerprint=*` / `--use-angle=gl` / `--disable-spoofing=gpu` 等旧核/无效参数。
  fn append_moltskin_fingerprint_args(cmd: &mut Command, seed: u32) {
    let hardware_seed = seed.max(1);
    cmd.arg("--moltskin-hide-webdriver");
    cmd.arg(format!("--moltskin-hardware-seed={hardware_seed}"));
    cmd.arg(format!(
      "--moltskin-canvas-noise={}",
      derive_moltskin_noise_seed(hardware_seed, "canvas")
    ));
    cmd.arg(format!(
      "--moltskin-client-rects-noise={}",
      derive_moltskin_noise_seed(hardware_seed, "client-rects")
    ));
    cmd.arg(format!(
      "--moltskin-audio-noise={}",
      derive_moltskin_noise_seed(hardware_seed, "audio")
    ));
    cmd.arg("--moltskin-port-scan-protection=1");
  }

  /// v26：账号代理 + WebRTC 防直连泄露（与 Moltskin 官方 launcher 一致，仅在有代理时成对追加）。
  fn append_moltskin_proxy_args(cmd: &mut Command, proxy_url: Option<&url::Url>) {
    if let Some(proxy) = proxy_url {
      let effective = crate::proxy_bridge::resolve_local_http_proxy(proxy)
        .unwrap_or_else(|_| proxy.clone());
      let formatted = crate::platform::format_account_proxy(&effective);
      if !formatted.is_empty() {
        cmd.arg(format!("--proxy-server={formatted}"));
        cmd.arg("--force-webrtc-ip-handling-policy=disable_non_proxied_udp");
        cmd.arg("--webrtc-ip-handling-policy=disable_non_proxied_udp");
      }
    }
  }

  /// v31.1：入口 URL 规范化——去掉首尾空白、BOM、零宽字符与包裹引号；缺少协议头时补 https://。
  /// 只接受 http/https，其它（data:/file: 等）一律返回错误，不把非法参数交给内核。
  fn sanitize_launch_entry_url(raw: &str) -> Result<String, String> {
    let trimmed = raw
      .trim()
      .trim_matches(|c| c == '\u{feff}' || c == '\u{200b}' || c == '\u{200c}' || c == '\u{200d}')
      .trim()
      .trim_matches(|c| c == '"' || c == '\'' || c == '<' || c == '>')
      .trim();
    if trimmed.is_empty() {
      return Err("入口地址为空".to_string());
    }
    let candidate = if trimmed.contains("://") {
      trimmed.to_string()
    } else {
      format!("https://{trimmed}")
    };
    let parsed = url::Url::parse(&candidate).map_err(|e| format!("入口地址无效: {e}"))?;
    match parsed.scheme() {
      "http" | "https" => {
        if parsed.host_str().map(str::is_empty).unwrap_or(true) {
          Err("入口地址缺少主机名".to_string())
        } else {
          Ok(parsed.to_string())
        }
      }
      other => Err(format!("不支持的入口地址协议: {other}")),
    }
  }

  /// v31.1：拉起 chrome.exe 前，对 `--proxy-server` 指向的本机回环代理端口做一次轻量 TCP 就绪探测。
  /// 本地代理桥 / sing-box 端口在极端冷启动时序下可能尚未开始 accept，Chrome 首次导航就会
  /// 卡在「无标题 + 地址栏全选」的 pending 状态（用户手动回车重发一次才立刻出来）。
  /// 最多等 `timeout` 后无条件继续（绝不阻塞/死锁，也不改变任何代理/指纹参数）。
  fn wait_local_proxy_port_ready(cmd: &Command, timeout: Duration) -> bool {
    let mut port: Option<u16> = None;
    for arg in cmd.get_args() {
      let Some(text) = arg.to_str() else {
        continue;
      };
      let Some(value) = text.strip_prefix("--proxy-server=") else {
        continue;
      };
      // 支持 host:port、http://host:port、user:pass@host:port 等格式。
      let after_scheme = value.split_once("://").map(|(_, rest)| rest).unwrap_or(value);
      let host_port = after_scheme.rsplit('@').next().unwrap_or(after_scheme);
      let host_port = host_port.split('/').next().unwrap_or(host_port);
      let (host, port_str) = match host_port.rsplit_once(':') {
        Some((h, p)) => (h.trim_matches(['[', ']']).to_string(), p.to_string()),
        None => (host_port.to_string(), String::new()),
      };
      let is_loopback = matches!(host.as_str(), "127.0.0.1" | "localhost" | "::1") || host == "[::1]";
      if is_loopback {
        if let Ok(p) = port_str.parse::<u16>() {
          if p > 0 {
            port = Some(p);
            break;
          }
        }
      }
    }
    let Some(port) = port else {
      return true;
    };
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let deadline = Instant::now() + timeout;
    let mut attempts = 0u32;
    loop {
      attempts += 1;
      if std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(120)).is_ok() {
        if attempts > 1 {
          crate::observability::log_event(
            "INFO",
            "fp",
            &format!("本地代理端口 127.0.0.1:{port} 就绪（等待 {}ms，第 {attempts} 次探测）", attempts.saturating_sub(1) * 80),
          );
        }
        return true;
      }
      if Instant::now() >= deadline {
        crate::observability::log_event(
          "WARN",
          "fp",
          &format!("本地代理端口 127.0.0.1:{port} 在 {}ms 内未就绪，继续拉起内核（不阻塞）", timeout.as_millis()),
        );
        return false;
      }
      std::thread::sleep(Duration::from_millis(80));
    }
  }

  /// v27（问题 #8）：关闭 Chromium 159 OmniboxEverywhere「从桌面搜索」/任务栏搜索图标与 Lens 引导。
  /// 若启动参数里已有 `--disable-features=...`，会先读取已有列表再合并为单个参数（同名开关后者覆盖前者），
  /// 不会丢弃其他已有特性项。
  fn append_moltskin_disable_features(cmd: &mut Command) {
    // v30（问题 #6）：合并关闭会后台下载大体积模型/语音包的官方特性开关：
    //   - LiveCaption / OnDeviceSpeechRecognition：Live Caption 与端侧语音识别（下载 SODA + 语言包，实测 4.7 GB+0.6 GB）；
    //   - OptimizationGuideModelDownloading / OptimizationHints：优化指南后台模型下载；
    //   - Translate：内置翻译模型后台下载（应用内翻译走后端引擎，不受影响）。
    // 只关后台下载/无障碍语音类特性，不动渲染、GPU、网络、Cookie 与任何指纹面。
    const EXTRA_FEATURES: [&str; 7] = [
      "OmniboxEverywhere",
      "IPH_OmniboxEverywhereLensPromo",
      "LiveCaption",
      "OnDeviceSpeechRecognition",
      "OptimizationGuideModelDownloading",
      "OptimizationHints",
      "Translate",
    ];
    let mut features: Vec<String> = Vec::new();
    let mut had_existing = false;
    for arg in cmd.get_args() {
      let Some(text) = arg.to_str() else {
        continue;
      };
      if let Some(value) = text.strip_prefix("--disable-features=") {
        had_existing = true;
        for part in value.split(',') {
          let clean = part.trim();
          if !clean.is_empty()
            && !features.iter().any(|f| f.eq_ignore_ascii_case(clean))
          {
            features.push(clean.to_string());
          }
        }
      }
    }
    let mut added = false;
    for feature in EXTRA_FEATURES {
      if !features.iter().any(|f| f.eq_ignore_ascii_case(feature)) {
        features.push(feature.to_string());
        added = true;
      }
    }
    if added || !had_existing {
      cmd.arg(format!("--disable-features={}", features.join(",")));
    }
  }

  pub fn is_detached(uuid: &str) -> bool {
    let st = lock_state();
    if let Some(inst) = st.accounts.get(uuid) {
      inst.detached
    } else {
      st.pending_detached.get(uuid).copied().unwrap_or(false)
    }
  }

  /// 清除「待应用目标模式」（自动拉起失败时调用，避免状态残留）。
  pub fn clear_pending_detached(uuid: &str) {
    lock_state().pending_detached.remove(uuid);
  }

  /// v31.2：清除「纯原生大窗」待拉起标记（拉起失败/回退时调用，避免状态残留）。
  pub fn clear_pending_native(uuid: &str) {
    lock_state().pending_native.remove(uuid);
  }

  /// v31.2：该账号当前运行中的实例是否为 100% 纯原生大窗（弹出大窗）。
  pub fn is_native_window(uuid: &str) -> bool {
    lock_state()
      .accounts
      .get(uuid)
      .map(|inst| inst.native_window)
      .unwrap_or(false)
  }

  /// v31.2：「弹出大窗」新方案——记录当前位置（单屏/分屏格）、优雅 WM_CLOSE 关闭当前贴靠实例并等其退出
  /// （Cookie 落盘），登记「本次拉起走 100% 纯原生大窗」后由调用方以同一资料目录/种子/代理/时区重拉。
  pub fn prepare_native_detach(uuid: &str) {
    let clean = uuid.trim();
    if clean.is_empty() {
      return;
    }
    watchdog_suppress(clean);
    let origin: u8 = {
      let mut st = lock_state();
      let origin = if st.split_mode > 1 {
        st
          .split_slots
          .iter()
          .position(|s| s.uuid == clean)
          .map(|i| (i + 1) as u8)
          .unwrap_or(1)
      } else {
        0
      };
      st.detached_origin.insert(clean.to_string(), origin);
      st.pending_detached.insert(clean.to_string(), true);
      st.pending_native.insert(clean.to_string());
      origin
    };
    let removed = lock_state().accounts.remove(clean);
    if let Some(mut inst) = removed {
      if inst.hwnd == 0 {
        inst.hwnd = find_chrome_window(inst.pid);
      }
      crate::observability::log_event(
        "INFO",
        "fp",
        &format!(
          "弹出大窗（v31.2 纯原生）：已记录来源（{clean}，{}），WM_CLOSE 优雅关闭旧贴靠实例并等 Cookie 落盘",
          if origin == 0 { "单屏".to_string() } else { format!("分屏第 {origin} 格") }
        ),
      );
      terminate_chrome_gracefully(inst, true);
    }
    wake_poller();
  }

  /// v31.2：「收回贴靠」新方案——优雅 WM_CLOSE 关闭纯原生大窗并等其退出（Cookie 落盘），
  /// 清掉 detached/native 标记后由调用方以普通贴靠流程重拉，自动贴回原单屏 / 2/4 分屏格。
  pub fn prepare_redock(uuid: &str) {
    let clean = uuid.trim();
    if clean.is_empty() {
      return;
    }
    watchdog_suppress(clean);
    {
      let mut st = lock_state();
      st.pending_native.remove(clean);
      st.pending_detached.insert(clean.to_string(), false);
      st.detached_origin.remove(clean);
    }
    let removed = lock_state().accounts.remove(clean);
    if let Some(mut inst) = removed {
      if inst.hwnd == 0 {
        inst.hwnd = find_chrome_window(inst.pid);
      }
      crate::observability::log_event(
        "INFO",
        "fp",
        &format!("收回贴靠（v31.2）：WM_CLOSE 优雅关闭纯原生大窗（{clean}），等待 Cookie 落盘后重新贴靠"),
      );
      terminate_chrome_gracefully(inst, true);
    }
    wake_poller();
  }

  pub fn is_running(uuid: &str) -> bool {
    let mut st = lock_state();
    let exited = match st.accounts.get_mut(uuid) {
      Some(inst) => matches!(inst.child.try_wait(), Ok(Some(_))),
      None => return false,
    };
    if exited {
      st.accounts.remove(uuid);
      false
    } else {
      true
    }
  }

  /// v16：该账号当前运行的指纹浏览器是否带 CDP 调试端口（分屏/自动审批/注入 Cookie 时为 true）。
  pub fn has_cdp(uuid: &str) -> bool {
    lock_state()
      .accounts
      .get(uuid)
      .map(|inst| inst.cdp_port != 0)
      .unwrap_or(false)
  }

  pub fn is_external(uuid: &str) -> bool {
    lock_state().accounts.contains_key(uuid)
  }

  /// v19：当前前端上报的舞台布局模式（1 = 单窗，2 = 两分屏，4 = 四宫格）。
  /// 供 session_manager 的 WebView2 布局判断：只要处于分屏或内核指纹模式，
  /// 所有账号底板 WebView2 必须绝对隐藏，绝不能盖住分屏顶栏与空位卡片。
  pub fn split_mode() -> u32 {
    lock_state().split_mode
  }

  /// v22：判断账号是否钉在本轮右侧舞台上（单窗正在展示的账号，或 2/4 分屏任一格）。
  /// 这类账号即使某帧因最小化 / 弹窗遮挡 / 选号浮层暂时不可见，也一律视为活跃、永不被自动休眠回收。
  fn uuid_pinned_on_stage(st: &SharedState, uuid: &str) -> bool {
    let clean = uuid.trim();
    if clean.is_empty() {
      return false;
    }
    if st.pinned_uuids.contains(clean) {
      return true;
    }
    if st.split_mode > 1 {
      st.split_slots.iter().any(|s| s.uuid == clean)
    } else {
      st.single_slot
        .as_ref()
        .is_some_and(|(u, _)| u == clean)
    }
  }

  /// v22：供 session_manager 的「后台空闲自动回收」查询——在屏活跃账号永不被回收。
  pub fn is_account_pinned_on_stage(uuid: &str) -> bool {
    let st = lock_state();
    uuid_pinned_on_stage(&st, uuid)
  }

  /// v27（问题 #5）：返回当前主屏活跃账号 UUID 集合（去重后的 Vec）：
  /// 单窗当前账号 + 2/4 分屏全部占格账号 + pinned_uuids 舞台置顶 + 弹出大窗 detached 账号
  /// + 协议授权窗口 auth:<uuid> 对应账号 + 待应用弹出模式的账号。供「优化后台」跳过。
  pub fn active_stage_uuids() -> Vec<String> {
    let st = lock_state();
    let mut set: HashSet<String> = HashSet::new();
    for u in &st.pinned_uuids {
      let clean = u.trim();
      if !clean.is_empty() {
        set.insert(clean.to_string());
      }
    }
    if let Some((u, _)) = &st.single_slot {
      let clean = u.trim();
      if !clean.is_empty() {
        set.insert(clean.to_string());
      }
    }
    for slot in &st.split_slots {
      let clean = slot.uuid.trim();
      if !clean.is_empty() {
        set.insert(clean.to_string());
      }
    }
    for (key, inst) in st.accounts.iter() {
      if let Some(base) = key.strip_prefix("auth:") {
        let clean = base.trim();
        if !clean.is_empty() {
          set.insert(clean.to_string());
        }
      } else if inst.detached {
        let clean = key.trim();
        if !clean.is_empty() {
          set.insert(clean.to_string());
        }
      }
    }
    for (uuid, detached) in st.pending_detached.iter() {
      if *detached {
        let clean = uuid.trim();
        if !clean.is_empty() {
          set.insert(clean.to_string());
        }
      }
    }
    set.into_iter().collect()
  }

  /// 更新右侧多开分屏布局：mode = 1 单窗 / 2 二分屏 / 4 四宫格；
  /// view_w/view_h 为前端 CSS 视口宽高；slots 为每个可见格子的 (uuid, 相对视口左上角的 CSS 像素矩形)，
  /// 轮询线程会按主窗口客户区实际物理尺寸等比例换算后，让每个账号的 fingerprint-chromium 实例
  /// 各自用 SetWindowRgn 裁剪并贴靠在自己的格子里。传 mode=1 即退出分屏（非主账号窗口自动隐藏）。
  pub fn set_split_layout(
    mode: u32,
    view_w: f64,
    view_h: f64,
    slots: Vec<(String, Option<(f64, f64, f64, f64)>)>,
    single: Option<(String, Option<(f64, f64, f64, f64)>)>,
    pinned: Vec<String>,
  ) {
    let mut st = lock_state();
    // v22：记录前端上报的在屏活跃账号（单窗当前账号 + 2/4 分屏全部占格账号）。
    st.pinned_uuids = pinned
      .into_iter()
      .map(|u| u.trim().to_string())
      .filter(|u| !u.is_empty() && !u.starts_with("auth:"))
      .collect();
    let prev_mode = st.split_mode;
    let prev_view = st.split_view;
    let prev_slots: Vec<(String, (f64, f64, f64, f64))> = st
      .split_slots
      .iter()
      .map(|s| (s.uuid.clone(), s.rect))
      .collect();
    let prev_single = st.single_slot.clone();
    st.split_mode = match mode {
      2 => 2,
      4 => 4,
      _ => 1,
    };
    st.split_view = (
      if view_w.is_finite() && view_w > 1.0 { view_w } else { 0.0 },
      if view_h.is_finite() && view_h > 1.0 { view_h } else { 0.0 },
    );
    st.split_slots = slots
      .into_iter()
      .filter_map(|(uuid, rect)| {
        let (x, y, w, h) = rect?;
        if !x.is_finite() || !y.is_finite() || !w.is_finite() || !h.is_finite() {
          return None;
        }
        if w <= 1.0 || h <= 1.0 {
          return None;
        }
        Some(SplitSlot {
          uuid,
          rect: (x, y, w, h),
        })
      })
      .collect();
    // v11：单窗可视矩形（前端实测 .wx-webview-mount-hole）；None 表示当前无单窗舞台（弹窗覆盖等）应隐藏。
    st.single_slot = single.and_then(|(uuid, rect)| {
      let clean = uuid.trim();
      if clean.is_empty() {
        return None;
      }
      let (x, y, w, h) = rect?;
      if !x.is_finite() || !y.is_finite() || !w.is_finite() || !h.is_finite() {
        return None;
      }
      if w <= 1.0 || h <= 1.0 {
        return None;
      }
      Some((clean.to_string(), (x, y, w, h)))
    });
    st.layout_reported = true;
    // v17：几何真的变化时推进布局代数（用于尺寸拖拽结束后的无闪恢复）。
    let now_slots: Vec<(String, (f64, f64, f64, f64))> = st
      .split_slots
      .iter()
      .map(|s| (s.uuid.clone(), s.rect))
      .collect();
    let changed = prev_mode != st.split_mode
      || prev_view != st.split_view
      || prev_slots != now_slots
      || prev_single != st.single_slot;
    if changed {
      st.layout_gen = st.layout_gen.wrapping_add(1);
      LAYOUT_GEN_ATOMIC.store(st.layout_gen, Ordering::SeqCst);
    }
    drop(st);
    // v29（问题 #7）：分屏/单窗布局一变立刻唤醒轮询线程，0ms 重贴对齐。
    wake_poller();
  }

  /// v11：协议账号外部 OAuth 授权窗口的前端舞台矩形（CSS 像素）。
  /// 由前端在授权等待页面每次 render / resize / 切换账号时上报；visible=false 时隐藏该授权窗口。
  pub fn set_auth_view(
    uuid: &str,
    visible: bool,
    rect: Option<(f64, f64, f64, f64)>,
    view: (f64, f64),
  ) {
    let clean = uuid.trim();
    if clean.is_empty() {
      return;
    }
    let mut st = lock_state();
    let prev = st.auth_views.get(clean).copied().unwrap_or_default();
    let vw = if view.0.is_finite() && view.0 > 1.0 { view.0 } else { prev.view.0 };
    let vh = if view.1.is_finite() && view.1 > 1.0 { view.1 } else { prev.view.1 };
    let valid_rect = rect.filter(|(x, y, w, h)| {
      x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite() && *w > 1.0 && *h > 1.0
    });
    st.auth_views.insert(
      clean.to_string(),
      AuthViewState {
        visible: visible && valid_rect.is_some(),
        rect: valid_rect,
        view: (vw, vh),
      },
    );
    drop(st);
    wake_poller();
  }

  /// v11：把 CSS 像素矩形（相对前端视口）换算为主窗口客户区内的物理像素矩形。
  /// 左/右、上/下边各自独立取整，保证相邻分屏格之间与滚动条边沿都不重叠、不留缝。
  fn css_rect_to_phys(
    rect: (f64, f64, f64, f64),
    view: (f64, f64),
    cw: i32,
    ch: i32,
  ) -> Option<(i32, i32, i32, i32)> {
    let (sx, sy, sw, sh) = rect;
    if !sx.is_finite()
      || !sy.is_finite()
      || !sw.is_finite()
      || !sh.is_finite()
      || view.0 <= 1.0
      || view.1 <= 1.0
      || cw <= 1
      || ch <= 1
    {
      return None;
    }
    let x0 = ((sx / view.0) * cw as f64).round() as i32;
    let x1 = (((sx + sw) / view.0) * cw as f64).round() as i32;
    // v32.2：顶边向上取整（ceil）——确保贴靠网页内容严格从 hole 顶边以下开始，
    // 绝不会因四舍五入多出半像素压到 .pane-header / .split-cell-bar 上。
    let y0 = ((sy / view.1) * ch as f64).ceil() as i32;
    let y1 = (((sy + sh) / view.1) * ch as f64).round() as i32;
    if x0 < 0 || y0 < 0 || x0 >= cw || y0 >= ch {
      return None;
    }
    let w = (x1 - x0).max(1).min(cw - x0);
    let h = (y1 - y0).max(1).min(ch - y0);
    if w <= 1 || h <= 1 {
      None
    } else {
      Some((x0, y0, w, h))
    }
  }

  pub fn note_view_state(uuid: &str, visible: bool, rect: Option<(i32, i32, i32, i32)>) {
    let mut st = lock_state();
    // v32.3 路线B：所有网页账号都是独立原生窗口，切号时绝不再把其他已打开的大窗收回贴靠。
    if visible && !crate::fp_browser::NATIVE_STANDALONE_WINDOWS {
      for (other_uuid, other) in st.accounts.iter_mut() {
        if !other_uuid.starts_with("auth:") && other_uuid != uuid && other.detached {
          other.detached = false;
          other.detached_applied = false;
          other.framed = false;
          other.owner_set = false;
          other.last_applied_rect = None;
          other.clip_applied = None;
          other.force_resync = true;
        }
      }
    }
    if let Some(inst) = st.accounts.get_mut(uuid) {
      // 坐标系说明（高 DPI 适配核查结论）：
      // rect 来自 session_manager::apply_desktop_layout_locked，其中 left_phys / top_phys /
      // right_phys / wv_height_phys 已用 main_win.inner_size()（主窗口客户区物理像素）与
      // scale_factor 换算，是主窗口客户区的「物理像素」矩形。
      // v9 起 chrome.exe 窗口为 owned top-level window（不设 WS_CHILD、不 SetParent），
      // SetWindowPos 使用屏幕物理坐标：由轮询线程用 ClientToScreen(main, 0,0) 取主窗口客户区
      // 屏幕原点 (ox, oy)，v16 起恢复 v14 的裁剪贴靠：外框定位到 (ox+rx-inset, oy+ry-clip_top) 并外扩，
      // 再由 SetWindowRgn 裁出 (inset, clip_top)~(inset+rw, clip_top+rh)，使可见网页内容恰好等于 hole 矩形。
      // （v15 把 clip_top/inset 设成 0 后 Chrome 自带的 - □ × 标题条与黑边重新露出，且窗口整体偏高约 40px
      //  盖住了分屏格 40px 顶栏；真机上只有「上移外扩 + SetWindowRgn 裁剪」这一组合能让顶栏 100% 露出且无黑边。）
      inst.view = ViewState { visible, rect };
      if visible {
        inst.last_visible_at = Instant::now();
      }
    }
    drop(st);
    wake_poller();
  }

  /// 指挥室界面切换“自动审批”开关时，把新状态推送到所有运行中的指纹浏览器页面：
  /// 1) 立即 Runtime.evaluate 更新 window.__maamAutoApprove 并触发一次扫描；
  /// 2) 重新注册 Page.addScriptToEvaluateOnNewDocument 的初始化脚本，
  ///    保证之后新加载/跳转的文档也使用新的开关值。
  pub fn update_auto_approve(enabled: bool) {
    let snapshot: Vec<(String, u16, u32, PathBuf, Option<String>, Option<String>)> = {
      let mut st = lock_state();
      st.auto_approve_enabled = enabled;
      st
        .accounts
        .iter()
        .filter(|(_, i)| i.cdp_port != 0)
        .map(|(u, i)| {
          (
            u.clone(),
            i.cdp_port,
            i.pid,
            i.profile_dir.clone(),
            i.target_id.clone(),
            i.script_id.clone(),
          )
        })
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
      for (uuid, port, pid, profile_dir, target_id, old_id) in snapshot {
        let fp_profile = profile_dir.join("fp-chromium");
        let port = effective_cdp_port(port, &fp_profile);
        if let Some((new_target, new_script)) = cdp_apply_auto_approve(
          &client,
          pid,
          port,
          &fp_profile,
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

  /// v28（问题 #3）：优雅结束账号内核进程——先投递 WM_CLOSE 让 Chromium 正常退出并把
  /// 内存 Cookie 刷入 SQLite，最多等 ~1200ms；超时再回退 child.kill()。
  /// 隐藏协议兜底内核（hidden_rescue）或尚未拿到窗口句柄时直接快速结束。
  /// v29（问题 #4）：`wait_sync` 为 false 时不阻塞调用线程——投递 WM_CLOSE 后由一个小后台线程
  /// 轮询 try_wait() 最多 1500ms（等 Chrome 把 Cookie 刷盘），超时才 kill；调用方（已经移出
  /// 状态表并释放锁）立刻返回，切号/换格/缩分屏零 UI 卡顿。
  fn terminate_chrome_gracefully(mut inst: AccountInstance, wait_sync: bool) {
    disarm_launch_hide(inst.pid);
    if inst.hwnd != 0 && inst.shown {
      unsafe {
        ShowWindow(inst.hwnd as Hwnd, SW_HIDE);
      }
    }
    let hwnd = inst.hwnd as Hwnd;
    let can_graceful_close =
      inst.hwnd != 0 && !inst.hidden_rescue && unsafe { IsWindow(hwnd) } != 0;
    if wait_sync {
      if can_graceful_close {
        unsafe {
          PostMessageW(hwnd, WM_CLOSE, 0, 0);
        }
        let deadline = Instant::now() + Duration::from_millis(1200);
        while Instant::now() < deadline {
          match inst.child.try_wait() {
            Ok(Some(_)) => break,
            _ => std::thread::sleep(Duration::from_millis(50)),
          }
        }
      }
      if inst.child.try_wait().ok().flatten().is_none() {
        let _ = inst.child.kill();
      }
      let _ = inst.child.wait();
      // v30（问题 #6）：进程已完全退出（无文件锁），顺手清掉该账号 fp-chromium 的可重新下载大体积垃圾。
      auto_clean_fp_profile_after_exit(&inst.profile_dir);
      return;
    }
    // v29（问题 #4）：后台异步回收。WM_CLOSE 在当前线程立即投递（非阻塞），随后由后台小线程等刷盘。
    if can_graceful_close {
      unsafe {
        PostMessageW(hwnd, WM_CLOSE, 0, 0);
      }
    }
    let profile_dir_for_clean = inst.profile_dir.clone();
    let profile_dir_thread = profile_dir_for_clean.clone();
    let child_slot = std::sync::Arc::new(Mutex::new(Some(inst.child)));
    let child_slot_thread = std::sync::Arc::clone(&child_slot);
    let spawned = std::thread::Builder::new()
      .name("command-room-fp-reaper".to_string())
      .spawn(move || {
        let Some(mut child) = child_slot_thread.lock().ok().and_then(|mut g| g.take()) else {
          return;
        };
        if can_graceful_close {
          let deadline = Instant::now() + Duration::from_millis(1500);
          loop {
            match child.try_wait() {
              Ok(Some(_)) => break,
              _ => {
                if Instant::now() >= deadline {
                  break;
                }
                std::thread::sleep(Duration::from_millis(50));
              }
            }
          }
        }
        if child.try_wait().ok().flatten().is_none() {
          let _ = child.kill();
        }
        let _ = child.wait();
        // v30（问题 #6）：进程退出后立即清理该账号的大体积组件/语音包缓存（白名单）。
        auto_clean_fp_profile_after_exit(&profile_dir_thread);
      });
    if spawned.is_err() {
      if let Some(mut child) = child_slot.lock().ok().and_then(|mut g| g.take()) {
        let _ = child.kill();
        let _ = child.wait();
      }
      auto_clean_fp_profile_after_exit(&profile_dir_for_clean);
    }
  }

  /// v30（问题 #6）：fp-chromium 账号资料里纯缓存/组件目录白名单（进程退出/回收后与启动时自动静默清理）。
  /// 只删浏览器可重新生成的缓存与组件下载（SODA 语音包、组件 CRX 缓存、着色器缓存等）；
  /// 绝不触碰 Cookies / Local Storage / IndexedDB / Preferences / Secure Preferences / Login Data / FP # 等登录态与指纹配置。
  const FP_AUTO_CLEAN_DIRS: &[&str] = &[
    "component_crx_cache",
    "SODALanguagePacks",
    "SODA",
    "WasmTtsEngine",
    "BrowserMetrics",
    "GrShaderCache",
    "GPUPersistentCache",
    "ShaderCache",
    "extensions_crx_cache",
  ];

  /// v30（问题 #7）：「一键清缓存」白名单（在自动清理白名单基础上再包括着色器/扩展缓存与网页缓存）。
  /// 仍然绝对不动 WidevineCdm、Cookies、Local Storage、IndexedDB、Preferences、Login Data 与 FP # 种子。
  const FP_MANUAL_CLEAN_DIRS: &[&str] = &[
    "component_crx_cache",
    "SODALanguagePacks",
    "SODA",
    "WasmTtsEngine",
    "BrowserMetrics",
    "GrShaderCache",
    "GPUPersistentCache",
    "ShaderCache",
    "extensions_crx_cache",
    "Default/Cache",
    "Default/Code Cache",
    "Default/GPUCache",
  ];

  /// v38（H3）：`fp_path_size_bytes` 的 30 秒内存缓存（按目录 → (时间, 字节数)），
  /// 避免每次打开内核面板都递归遍历几千个文件。
  fn fp_path_size_bytes(path: &Path) -> u64 {
    use std::sync::OnceLock;
    static SIZE_CACHE: OnceLock<
      std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, (std::time::Instant, u64)>>,
    > = OnceLock::new();
    const SIZE_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(30);
    let cache = SIZE_CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    if let Ok(map) = cache.lock() {
      if let Some((at, size)) = map.get(path) {
        if at.elapsed() < SIZE_CACHE_TTL {
          return *size;
        }
      }
    }
    let size = fp_path_size_bytes_uncached(path);
    if let Ok(mut map) = cache.lock() {
      map.insert(path.to_path_buf(), (std::time::Instant::now(), size));
    }
    size
  }

  fn fp_path_size_bytes_uncached(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
      return 0;
    };
    if meta.is_file() {
      return meta.len();
    }
    if !meta.is_dir() {
      return 0;
    }
    let mut total = 0u64;
    if let Ok(entries) = std::fs::read_dir(path) {
      for entry in entries.flatten() {
        total = total.saturating_add(fp_path_size_bytes_uncached(&entry.path()));
      }
    }
    total
  }

  /// 逐文件删除：被运行中的 Chromium 占用的文件删不掉就跳过并计入 skipped，能删的删掉并返释放字节数。
  fn fp_remove_tree_partial(path: &Path, skipped: &mut u64) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
      return 0;
    };
    if meta.is_file() {
      let len = meta.len();
      return if std::fs::remove_file(path).is_ok() {
        len
      } else {
        *skipped = skipped.saturating_add(1);
        0
      };
    }
    if !meta.is_dir() {
      return 0;
    }
    let mut freed = 0u64;
    if let Ok(entries) = std::fs::read_dir(path) {
      for entry in entries.flatten() {
        freed = freed.saturating_add(fp_remove_tree_partial(&entry.path(), skipped));
      }
    }
    // 目录已空（或可删）则一并删掉；仍有被占用文件则保留目录，下次再试。
    let _ = std::fs::remove_dir(path);
    freed
  }

  /// 对单个账号的 fp-chromium 资料目录按白名单清理缓存，返回 (释放字节数, 跳过占用项数)。
  fn fp_clean_profile_dirs(profile_dir: &Path, dirs: &[&str]) -> (u64, u64) {
    let fp_profile = profile_dir.join("fp-chromium");
    if !fp_profile.is_dir() {
      return (0, 0);
    }
    let mut freed = 0u64;
    let mut skipped = 0u64;
    for rel in dirs {
      let target = fp_profile.join(rel);
      if !target.exists() {
        continue;
      }
      let size = fp_path_size_bytes(&target);
      if std::fs::remove_dir_all(&target).is_ok() {
        freed = freed.saturating_add(size);
      } else {
        freed = freed.saturating_add(fp_remove_tree_partial(&target, &mut skipped));
      }
    }
    (freed, skipped)
  }

  /// v30（问题 #6）：软件启动时对未锁定的账号目录做一次静默清理（若已有同目录实例在运行则自动跳过）。
  pub(super) fn auto_clean_fp_profile_on_startup(profile_dir: &Path) {
    auto_clean_fp_profile_after_exit(profile_dir);
  }

  /// v30（问题 #6）：浏览器进程退出后（无文件锁），顺手清掉该账号 fp-chromium 下的大体积
  /// 可重新下载垃圾（组件缓存 / SODA 语音包 / WasmTts / BrowserMetrics）。只走白名单，不碰任何
  /// 登录态与指纹配置。若同一资料目录已有新实例在运行则跳过，避免误删运行中文件。
  fn auto_clean_fp_profile_after_exit(profile_dir: &Path) {
    let in_use = {
      let st = lock_state();
      st.accounts
        .values()
        .any(|i| i.profile_dir.as_path() == profile_dir)
    };
    if in_use {
      return;
    }
    let (freed, skipped) = fp_clean_profile_dirs(profile_dir, FP_AUTO_CLEAN_DIRS);
    if freed > 0 || skipped > 0 {
      crate::observability::log_event(
        "INFO",
        "fp",
        &format!(
          "已自动清理账号内核大体积缓存（{}，释放 {} 字节，跳过占用 {} 项）",
          profile_dir.display(),
          freed,
          skipped
        ),
      );
    }
  }

  /// v30（问题 #7）：一键清缓存（严格白名单；正在运行被占用的文件跳过并统计，可稍后再点或退出后自动清）。
  pub fn clear_fp_browser_cache(app_data_dir: &Path) -> super::FpCacheClearResult {
    let profiles_root = app_data_dir.join("profiles");
    let mut result = super::FpCacheClearResult::default();
    let Ok(entries) = std::fs::read_dir(&profiles_root) else {
      return result;
    };
    let mut dirs: Vec<PathBuf> = entries
      .flatten()
      .map(|e| e.path())
      .filter(|p| p.join("fp-chromium").is_dir())
      .collect();
    dirs.sort();
    for profile_dir in dirs {
      result.accounts = result.accounts.saturating_add(1);
      let (freed, skipped) = fp_clean_profile_dirs(&profile_dir, FP_MANUAL_CLEAN_DIRS);
      result.freed_bytes = result.freed_bytes.saturating_add(freed);
      result.skipped = result.skipped.saturating_add(skipped);
    }
    crate::observability::log_event(
      "INFO",
      "fp",
      &format!(
        "一键清缓存完成：{} 个账号，释放 {} 字节，跳过占用 {} 项",
        result.accounts, result.freed_bytes, result.skipped
      ),
    );
    result
  }

  /// v30（问题 #8）：只匹配已定义的浏览器内核命名规则的一级目录名。
  fn kernel_dir_name_matches(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    !lower.is_empty()
      && (lower == "fingerprint-chromium"
        || lower.starts_with("fingerprint-chromium-")
        || lower.starts_with("apostate-")
        || lower.starts_with("moltskin-"))
  }

  fn lower_path_str(p: &Path) -> String {
    p.to_string_lossy()
      .replace('/', "\\")
      .trim_end_matches('\\')
      .to_ascii_lowercase()
  }

  fn env_dir(var: &str) -> Option<PathBuf> {
    let raw = std::env::var(var).ok()?;
    let t = raw.trim();
    if t.is_empty() {
      None
    } else {
      Some(PathBuf::from(t))
    }
  }

  /// 正在运行的 chrome.exe 进程所在目录（小写）——用于排除正在使用的内核目录。
  fn running_chrome_dirs_lowercase() -> Vec<String> {
    let mut dirs: Vec<String> = Vec::new();
    unsafe {
      let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
      if snap.is_null() || snap as isize == INVALID_HANDLE_VALUE_ISIZE {
        return dirs;
      }
      let self_pid = GetCurrentProcessId();
      let mut entry: ProcessEntry32W = std::mem::zeroed();
      entry.dw_size = std::mem::size_of::<ProcessEntry32W>() as u32;
      let mut has_entry = Process32FirstW(snap, &mut entry) != 0;
      while has_entry {
        let pid = entry.th32_process_id;
        if pid != 0 && pid != self_pid {
          let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
          if !h.is_null() {
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            if QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) != 0 && len > 0 {
              let path = String::from_utf16_lossy(&buf[..len as usize])
                .replace('/', "\\")
                .to_ascii_lowercase();
              if path.ends_with("\\chrome.exe") {
                if let Some(parent) = Path::new(&path).parent() {
                  dirs.push(lower_path_str(parent));
                }
              }
            }
            CloseHandle(h);
          }
        }
        has_entry = Process32NextW(snap, &mut entry) != 0;
      }
      CloseHandle(snap);
    }
    dirs
  }

  /// v30（问题 #8）：动态扫描旧内核目录（不写死当前内核目录名，从实际内核路径/常量读取）。
  /// 只扫描 %LOCALAPPDATA% 一级子目录中符合内核命名规则的目录，并自动排除：
  ///   - 当前正在使用的内核目录（实际 chrome.exe 所在目录 + 常量目录）；
  ///   - 正在运行的 chrome.exe 进程所在目录；
  ///   - 当前应用数据目录（app_data_dir，即 %APPDATA%\com.commandroom.app）。
  pub fn scan_old_fp_kernels(app_data_dir: &Path) -> super::OldKernelScan {
    let mut scan = super::OldKernelScan::default();
    let local = env_dir("LOCALAPPDATA");
    let roaming = env_dir("APPDATA");
    let resolved_chrome = resolve_chrome(app_data_dir);
    let current_from_exe = resolved_chrome
      .as_ref()
      .and_then(|c| c.parent().map(|p| p.to_path_buf()));
    let default_current = local
      .as_ref()
      .map(|l| l.join(super::FP_KERNEL_INSTALL_DIR_NAME));
    let current_path = current_from_exe.clone().or_else(|| default_current.clone());
    // 硬红线保护集：当前在用内核目录 + 当前应用数据目录 + %APPDATA%\com.commandroom.app
    // v31.17：只保护实际在用的那个内核目录（切换内核后，其他内核可作为旧内核清理），
    // 不再无条件保护 moltskin-159（否则切换后它仍会被隐藏且无法清理）。
    let mut protected_lower: Vec<String> = Vec::new();
    if let Some(d) = &current_path {
      protected_lower.push(lower_path_str(d));
    } else if let Some(d) = &default_current {
      protected_lower.push(lower_path_str(d));
    }
    protected_lower.push(lower_path_str(app_data_dir));
    if let Some(r) = &roaming {
      protected_lower.push(lower_path_str(&r.join("com.commandroom.app")));
    }
    protected_lower.sort();
    protected_lower.dedup();

    scan.current_name = current_path
      .as_ref()
      .and_then(|p| p.file_name())
      .map(|n| n.to_string_lossy().to_string())
      .filter(|n| !n.trim().is_empty())
      .unwrap_or_else(|| super::FP_KERNEL_INSTALL_DIR_NAME.to_string());
    if let Some(d) = &current_path {
      scan.current_path = d.to_string_lossy().to_string();
      if d.is_dir() {
        scan.current_size_bytes = fp_path_size_bytes(d);
      }
    }
    let running_dirs = running_chrome_dirs_lowercase();

    if let Some(local_root) = &local {
      if let Ok(entries) = std::fs::read_dir(local_root) {
        let mut candidates: Vec<PathBuf> = entries
          .flatten()
          .map(|e| e.path())
          .filter(|p| p.is_dir())
          .collect();
        candidates.sort();
        for p in candidates {
          let Some(name) = p.file_name().map(|n| n.to_string_lossy().to_string()) else {
            continue;
          };
          if !kernel_dir_name_matches(&name) {
            continue;
          }
          let lower = lower_path_str(&p);
          let is_current = protected_lower.iter().any(|pr| pr == &lower);
          if is_current {
            continue;
          }
          let in_use = running_dirs.iter().any(|rd| rd == &lower);
          if in_use {
            // 正在运行的旧内核进程所在目录：保留不动，不列入可清理列表。
            continue;
          }
          let size = fp_path_size_bytes(&p);
          scan.old_total_bytes = scan.old_total_bytes.saturating_add(size);
          scan.old_dirs.push(super::OldKernelDirInfo {
            name,
            path: p.to_string_lossy().to_string(),
            size_bytes: size,
            current: false,
            in_use: false,
          });
        }
      }
    }

    if let Some(roaming_root) = &roaming {
      let legacy = roaming_root.join("com.ldjx.accountmanager");
      let lower = lower_path_str(&legacy);
      let is_protected = protected_lower.iter().any(|pr| pr == &lower);
      if !is_protected && legacy.is_dir() {
        let size = fp_path_size_bytes(&legacy);
        scan.legacy_data_bytes = size;
        scan.legacy_data_dir = Some(super::OldKernelDirInfo {
          name: "com.ldjx.accountmanager".to_string(),
          path: legacy.to_string_lossy().to_string(),
          size_bytes: size,
          current: false,
          in_use: false,
        });
      }
    }
    scan.protected = protected_lower;
    scan
  }

  /// v30（问题 #8）：删除旧内核（动态白名单：只删扫描出来、非当前内核、非保护路径的旧内核目录）。
  pub fn remove_old_fp_kernels(app_data_dir: &Path) -> super::OldKernelRemoveResult {
    let scan = scan_old_fp_kernels(app_data_dir);
    let mut result = super::OldKernelRemoveResult::default();
    let protected_lower: Vec<String> = scan.protected.clone();
    for info in &scan.old_dirs {
      let p = PathBuf::from(&info.path);
      let lower = lower_path_str(&p);
      let name_ok = p
        .file_name()
        .map(|n| kernel_dir_name_matches(&n.to_string_lossy()))
        .unwrap_or(false);
      if !name_ok || protected_lower.iter().any(|pr| pr == &lower) {
        result.skipped.push(info.clone());
        continue;
      }
      let size = fp_path_size_bytes(&p);
      if std::fs::remove_dir_all(&p).is_ok() {
        let mut pushed = info.clone();
        pushed.size_bytes = size;
        result.freed_bytes = result.freed_bytes.saturating_add(size);
        result.removed.push(pushed);
      } else {
        result.skipped.push(info.clone());
      }
    }
    if let Some(legacy) = &scan.legacy_data_dir {
      let p = PathBuf::from(&legacy.path);
      let lower = lower_path_str(&p);
      let name_ok = p
        .file_name()
        .map(|n| n.to_string_lossy().eq_ignore_ascii_case("com.ldjx.accountmanager"))
        .unwrap_or(false);
      let is_protected = protected_lower.iter().any(|pr| pr == &lower);
      if name_ok && !is_protected {
        if std::fs::remove_dir_all(&p).is_ok() {
          result.freed_bytes = result.freed_bytes.saturating_add(legacy.size_bytes);
          result.removed.push(legacy.clone());
        } else {
          result.skipped.push(legacy.clone());
        }
      }
    }
    crate::observability::log_event(
      "INFO",
      "fp",
      &format!(
        "删除旧内核完成：删除 {} 项，释放 {} 字节，跳过 {} 项（保留当前内核 {}）",
        result.removed.len(),
        result.freed_bytes,
        result.skipped.len(),
        scan.current_name
      ),
    );
    result.scan = scan_old_fp_kernels(app_data_dir);
    result
  }

  /// v31.17：在给定目录里找 chrome.exe（支持平铺在根目录或 Browser/ 子目录）。
  fn kernel_exe_in_dir(dir: &Path) -> Option<PathBuf> {
    let direct = dir.join("chrome.exe");
    if direct.is_file() {
      return Some(direct);
    }
    let browser = dir.join("Browser").join("chrome.exe");
    if browser.is_file() {
      return Some(browser);
    }
    find_chrome_exe_recursive(dir, 1)
  }

  /// v31.17：从目录里的 `<version>.manifest`（Moltskin 官方 SxS 清单）识别版本号。
  fn read_kernel_version_from_manifest(dir: &Path) -> Option<String> {
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
      let name = entry.file_name().to_string_lossy().to_string();
      if let Some(stem) = name.strip_suffix(".manifest") {
        if stem.contains('.') && is_safe_release_tag(stem) {
          return Some(stem.to_string());
        }
      }
    }
    None
  }

  fn format_installed_kernel_label(
    version: Option<&str>,
    asset_tag: Option<&str>,
    name: &str,
  ) -> String {
    match (version, asset_tag) {
      (Some(v), Some(tag)) => format!("Moltskin {v} ({tag})"),
      (Some(v), None) => format!("Moltskin {v}"),
      _ => name.to_string(),
    }
  }

  /// v31.17：「切换 / 替换内核」——扫描 %LOCALAPPDATA% 下所有已安装内核（moltskin-* /
  /// apostate-* / fingerprint-chromium* 以及任何直接包含 chrome.exe（或 Browser\chrome.exe）的目录），
  /// 并附带版本号、资产 tag、当前使用 / 运行中状态。
  pub fn list_installed_fp_kernels() -> super::InstalledKernelList {
    let mut list = super::InstalledKernelList::default();
    let running_dirs = running_chrome_dirs_lowercase();
    let active_exe = resolve_chrome(Path::new(""));
    let active_exe_lower = active_exe
      .as_ref()
      .map(|p| lower_path_str(p))
      .unwrap_or_default();
    let pinned_ver = crate::fp_browser::FP_KERNEL_PINNED_TAG;
    let pinned_asset = parse_kernel_asset_meta(crate::fp_browser::FP_KERNEL_PINNED_WIN64_ZIP).1;

    let mut found: Vec<super::InstalledKernelInfo> = Vec::new();
    let mut seen_exe_lower: Vec<String> = Vec::new();
    let push_entry = |dir: PathBuf, exe: PathBuf, found: &mut Vec<super::InstalledKernelInfo>, seen_exe_lower: &mut Vec<String>| {
      let exe_lower = lower_path_str(&exe);
      if seen_exe_lower.iter().any(|s| s == &exe_lower) {
        return;
      }
      seen_exe_lower.push(exe_lower.clone());
      let name = dir
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
      let version = read_kernel_tag(&dir).or_else(|| read_kernel_version_from_manifest(&dir));
      let asset_tag = read_kernel_asset_tag(&dir).or_else(|| {
        if version.as_deref() == Some(pinned_ver) {
          pinned_asset.clone()
        } else {
          None
        }
      });
      let working_dir = exe.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| dir.clone());
      let working_lower = lower_path_str(&working_dir);
      let is_moltskin = dir
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase().starts_with("moltskin-") || version.is_some())
        .unwrap_or(false);
      let label = format_installed_kernel_label(
        version.as_deref(),
        asset_tag.as_deref(),
        &name,
      );
      found.push(super::InstalledKernelInfo {
        name,
        path: dir.to_string_lossy().to_string(),
        exe_path: exe.to_string_lossy().to_string(),
        version,
        asset_tag,
        label,
        size_bytes: fp_path_size_bytes(&dir),
        active: exe_lower == active_exe_lower,
        in_use: running_dirs.iter().any(|rd| rd == &working_lower),
        is_moltskin,
      });
    };

    if let Some(local_root) = env_dir("LOCALAPPDATA") {
      if let Ok(entries) = std::fs::read_dir(&local_root) {
        let mut candidates: Vec<PathBuf> = entries
          .flatten()
          .map(|e| e.path())
          .filter(|p| p.is_dir())
          .collect();
        candidates.sort();
        for p in candidates {
          if let Some(exe) = kernel_exe_in_dir(&p) {
            // 命名符合内核前缀，或任意直接包含 chrome.exe 的 %LOCALAPPDATA% 一级目录均列出。
            push_entry(p, exe, &mut found, &mut seen_exe_lower);
          }
        }
      }
    }
    // 当前在用内核若位于 %LOCALAPPDATA% 之外（如程序目录），也一并列出并标记为当前使用。
    if let Some(exe) = &active_exe {
      let exe_lower = lower_path_str(exe);
      if !seen_exe_lower.iter().any(|s| s == &exe_lower) {
        let dir = exe
          .parent()
          .map(|p| p.to_path_buf())
          .unwrap_or_else(|| PathBuf::from(""));
        push_entry(dir, exe.clone(), &mut found, &mut seen_exe_lower);
      }
    }
    found.sort_by(|a, b| {
      b.active
        .cmp(&a.active)
        .then_with(|| b.is_moltskin.cmp(&a.is_moltskin))
        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    if let Some(active) = found.iter().find(|k| k.active) {
      list.active_name = active.name.clone();
      list.active_path = active.path.clone();
      list.active_version = active.version.clone();
      list.active_label = active.label.clone();
    } else if let Some(exe) = &active_exe {
      let dir = exe
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_default();
      list.active_name = dir
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
      list.active_path = dir.to_string_lossy().to_string();
      list.active_label = list.active_name.clone();
    }
    list.kernels = found;
    list
  }

  /// v31.17：一键切换当前使用的内核（仅持久化选择，绝不动账号资料 / Cookie / 代理 / 时区 / FP # 种子）。
  pub fn switch_fp_kernel(target_path: &str) -> Result<super::InstalledKernelList, String> {
    let want = target_path.trim().trim_matches('"');
    if want.is_empty() {
      return Err("未指定要切换的内核目录".to_string());
    }
    let before = list_installed_fp_kernels();
    let want_canon = std::fs::canonicalize(want).unwrap_or_else(|_| PathBuf::from(want));
    let want_lower = lower_path_str(&want_canon);
    let target = before.kernels.iter().find(|k| {
      let kp = PathBuf::from(&k.path);
      let kc = std::fs::canonicalize(&kp).unwrap_or(kp);
      lower_path_str(&kc) == want_lower
        || lower_path_str(&PathBuf::from(&k.exe_path)) == want_lower
        || k.exe_path.eq_ignore_ascii_case(want)
    });
    let Some(target) = target else {
      return Err("未找到该内核目录（需位于 %LOCALAPPDATA% 且包含 chrome.exe）".to_string());
    };
    let exe = PathBuf::from(&target.exe_path);
    if !exe.is_file() {
      return Err("该内核目录缺少 chrome.exe".to_string());
    }
    write_active_kernel_pref_exe(&exe)?;
    crate::observability::log_event(
      "INFO",
      "fp",
      &format!(
        "已切换指纹内核：{} → {}（仅改当前内核选择，账号资料/Cookie/代理/时区/FP # 种子均未改动）",
        target.label, target.exe_path
      ),
    );
    Ok(list_installed_fp_kernels())
  }

  fn take_account_for_close(uuid: &str) -> Option<AccountInstance> {
    let mut st = lock_state();
    if uuid.starts_with("auth:") {
      st.auth_views.remove(uuid.trim_start_matches("auth:"));
    }
    st.accounts.remove(uuid)
  }

  /// 同步关闭（等待旧 Chrome 退出释放资料目录锁）——供「同一 uuid 立刻重新拉起」前使用。
  pub fn close_account(uuid: &str) {
    if let Some(inst) = take_account_for_close(uuid) {
      terminate_chrome_gracefully(inst, true);
    }
  }

  /// v29（问题 #4）：异步关闭（被替换 / 切走 / 清理非活跃标签时使用，不阻塞调用线程）。
  pub fn close_account_async(uuid: &str) {
    if let Some(inst) = take_account_for_close(uuid) {
      terminate_chrome_gracefully(inst, false);
    }
  }

  /// v11：关闭指定账号的协议外部授权窗口（Cue/Hark/Dot/Gemini 授权完成、取消或超时时调用）。
  /// v31.8：同步清掉 auth_launch_specs，标明是「程序主动结束」（不是用户点 × 关闭原生大窗），
  /// 这样 poller 判断「大窗被用户 × 关掉」时就不会误重新拉起。
  pub fn close_auth_window(uuid: &str) {
    let clean = uuid.trim();
    close_account(&crate::fp_browser::auth_instance_key(clean));
    if !clean.is_empty() {
      lock_state().auth_launch_specs.remove(clean);
      lock_state().pending_native.remove(&crate::fp_browser::auth_instance_key(clean));
      lock_state().pending_detached.remove(&crate::fp_browser::auth_instance_key(clean));
    }
  }

  /// v31.8：授权窗口贴靠启动时的初始位置提示（按前端已上报的 .wx-auth-hole 矩形）。
  fn auth_launch_window_rect_hint(
    app: &AppHandle,
    uuid: &str,
  ) -> Option<(i32, i32, i32, i32)> {
    let clean = uuid.trim();
    if clean.is_empty() {
      return None;
    }
    let main = app
      .get_window("main")
      .and_then(|w| w.hwnd().ok())
      .map(|h| h.0 as isize)
      .unwrap_or(0);
    if main == 0 {
      return None;
    }
    let st = lock_state();
    let av = st.auth_views.get(clean)?;
    if !av.visible {
      return None;
    }
    let rect = av.rect?;
    let (cw, ch) = unsafe {
      let mut rc = Rect {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
      };
      if GetClientRect(main as Hwnd, &mut rc) != 0 {
        (rc.right - rc.left, rc.bottom - rc.top)
      } else {
        return None;
      }
    };
    if cw <= 1 || ch <= 1 {
      return None;
    }
    let (rx, ry, rw, rh) = css_rect_to_phys(rect, av.view, cw, ch)?;
    let (ox, oy, dpi) = main_client_origin_and_dpi(main as Hwnd);
    let crop = launch_hint_crop(dpi);
    Some(dock_target_for(ox, oy, (rx, ry, rw, rh), crop))
  }

  pub fn close_all() {
    let drained: Vec<AccountInstance> = {
      let mut st = lock_state();
      st.auth_views.clear();
      st.accounts.drain().map(|(_, inst)| inst).collect()
    };
    for mut inst in drained {
      disarm_launch_hide(inst.pid);
      let _ = inst.child.kill();
      let _ = inst.child.wait();
    }
    if let Ok(mut t) = dock_targets().lock() {
      t.clear();
    }
  }

  /// 用 fingerprint-chromium 在独立资料目录中打开外部链接（独立指纹种子，
  /// 不触碰电脑默认浏览器的日常环境）。未安装指纹内核时返回 Ok(false)，
  /// 由调用方回退到系统默认浏览器。
  pub fn open_url_with_kernel(
    url: &str,
    account_uuid: Option<&str>,
    profile_dir: Option<&Path>,
    proxy_url: Option<&url::Url>,
  ) -> Result<bool, String> {
    let clean = url.trim();
    if clean.is_empty() {
      return Ok(false);
    }
    let Some(chrome) = resolve_chrome(Path::new("")) else {
      return Ok(false);
    };
    ensure_moltskin_manifest(&chrome)?;
    let root = external_kernel_profile_root();
    // 按账号固定：资料目录使用 account-<uuid>（与指纹种子无关，不随换种子漂移）；
    // 指纹种子优先读该账号资料目录里保存的 .fp_seed_override（resolve_seed），
    // 因此同一 Cue 账号每次点授权登录都是同一个「指纹种子 + 资料目录 + 代理」。
    let (seed, external_dir) = match account_uuid.map(|u| u.trim()).filter(|u| !u.is_empty()) {
      Some(uuid) => {
        let seed = match profile_dir {
          Some(pd) => resolve_seed(uuid, pd),
          None => seed_for_uuid(uuid),
        };
        (seed, root.join(format!("account-{uuid}")))
      }
      None => {
        let seed = seed_for_uuid("command-room-external-browser");
        (seed, root.join("default"))
      }
    };
    std::fs::create_dir_all(&external_dir)
      .map_err(|e| format!("创建外部指纹浏览器资料目录失败: {e}"))?;
    crate::fp_browser::prepare_moltskin_profile_guard(&external_dir);
    let mut cmd = Command::new(&chrome);
    // 工作目录固定到 chrome.exe 所在目录：保证能找到同目录的 DLL 与 crashpad handler。
    if let Some(parent) = chrome.parent() {
      cmd.current_dir(parent);
    }
    // v25.2：静音非官方 Chromium 的 "Google API keys are missing" 提示条（环境变量，不是 CLI 参数）。
    cmd.env("GOOGLE_API_KEY", "no");
    cmd.env("GOOGLE_DEFAULT_CLIENT_ID", "no");
    cmd.env("GOOGLE_DEFAULT_CLIENT_SECRET", "no");
    // v26：Moltskin 159 基础 + 指纹/反检测参数（由账号 FP # 种子确定性派生，绝不传旧核的
    // --fingerprint=* / --use-angle=gl / --disable-spoofing=gpu，也不传 --moltskin-screen-metrics）。
    append_moltskin_base_args(&mut cmd, &external_dir);
    append_moltskin_fingerprint_args(&mut cmd, seed);
    append_moltskin_disable_features(&mut cmd);
    cmd.arg("--disable-sync");
    cmd.arg("--hide-crash-restore-bubble");
    // 不传 --disable-blink-features=AutomationControlled（Moltskin 已内置 --moltskin-hide-webdriver 反检测），
    // 也不传 --disable-gpu-sandbox（会被 Chromium 判定为不受支持的命令行标记而弹出顶部黄色警告条）；
    // --disable-crash-reporter / --disable-breakpad 不在 Chromium 的坏标记名单中，不会触发黄条。
    cmd.arg("--disable-crash-reporter");
    cmd.arg("--disable-breakpad");
    cmd.arg("--new-window");
    cmd.arg("--window-size=1280,860");
    append_moltskin_proxy_args(&mut cmd, proxy_url);
    cmd.arg(clean);
    // 独立窗口，不纳入主窗口贴靠/休眠管理，也不加入主进程 Job（主程序退出后仍可继续浏览）。
    // v27（问题 #4）：同样使用挂起启动流程（此窗口需要正常显示，因此不登记启动屏蔽）。
    let _ = spawn_moltskin_chrome(&mut cmd, false, false, false)
      .map_err(|e| format!("用指纹内核打开外部链接失败: {e}"))?;
    Ok(true)
  }

  fn external_kernel_profile_root() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
      if !local.trim().is_empty() {
        return PathBuf::from(local).join("fingerprint-chromium-external");
      }
    }
    std::env::temp_dir().join("fingerprint-chromium-external")
  }

  /// v11：协议账号（Cue/Hark/Dot/Gemini 等）外部 OAuth 授权窗口。
  /// 保持同一账号的「3 独立」：账号 UUID + 独立资料目录 `account-<uuid>` + 独立指纹种子与代理；
  /// 用 Chromium `--app=<url>` 纯网页 App 模式拉起（无标签栏/地址栏），登记为可贴靠的授权实例
  /// （键 `auth:<uuid>`），由前端 `set_fp_auth_view` 上报的授权舞台矩形内嵌到右侧顶栏下方；
  /// 未上报矩形前窗口停在屏幕外并保持隐藏（不会弹成独立窗口盖住主界面）。
  /// v31.5（需求 9）：若处于「弹出大窗」（pending_native 或当前实例已是纯原生大窗）时，
  /// 改走与普通账号 v31.2 完全一致的纯原生大窗路径（普通浏览器窗口、带标签栏/地址栏、
  /// 纯原生大窗尺寸 `native_detached_window_size`、零 `--app=`、零屏外坐标、零挂起隐藏），
  /// 保证 Cue 等授权窗口点「弹出大窗」和 Hark / Muse 一样是原始浏览器大窗大小。
  /// 未安装指纹内核时返回 Ok(false)，由调用方回退系统浏览器。
  pub fn open_auth_window(
    app: &AppHandle,
    uuid: &str,
    url: &str,
    profile_dir: Option<&Path>,
    proxy_url: Option<&url::Url>,
    provider_id: Option<&str>,
    timezone: Option<&str>,
    launch_lang: Option<&str>,
  ) -> Result<bool, String> {
    let clean_uuid = uuid.trim();
    let clean_url = url.trim();
    if clean_uuid.is_empty() || clean_url.is_empty() {
      return Ok(false);
    }
    let Some(chrome) = resolve_chrome(Path::new("")) else {
      return Ok(false);
    };
    let seed = match profile_dir {
      Some(pd) => resolve_seed(clean_uuid, pd),
      None => seed_for_uuid(clean_uuid),
    };
    let external_dir = external_kernel_profile_root().join(format!("account-{clean_uuid}"));
    std::fs::create_dir_all(&external_dir)
      .map_err(|e| format!("创建外部指纹浏览器资料目录失败: {e}"))?;
    crate::fp_browser::prepare_moltskin_profile_guard(&external_dir);
    // v33.1：授权登录窗口同样应用统一浏览器界面样式。
    let ui_prefs = crate::fp_browser::read_fp_browser_ui_prefs();
    let _ = crate::fp_browser::apply_fp_browser_ui_prefs_to_profile(&external_dir, &ui_prefs.overrides);
    let key = crate::fp_browser::auth_instance_key(clean_uuid);
    // v31.5（需求 9）：记录本次授权页启动参数（URL / 资料目录 / 代理），
    // 供「弹出大窗 / 收回贴靠」优雅关闭旧窗口后以同一授权 URL 重新拉起。
    {
      let mut st = lock_state();
      st.auth_launch_specs.insert(
        clean_uuid.to_string(),
        AuthLaunchSpec {
          url: clean_url.to_string(),
          profile_dir: profile_dir.map(|p| p.to_path_buf()),
          proxy_url: proxy_url.map(|p| p.to_string()),
          provider_id: provider_id.map(|p| p.to_string()),
          timezone: timezone
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
          launch_lang: launch_lang
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(crate::fp_browser::normalize_provider_launch_lang),
        },
      );
    }
    // v31.5（需求 9）：是否需要以「纯原生大窗」拉起授权窗口：
    //  - 用户刚点「弹出大窗」已登记 pending_native；或
    //  - 当前授权实例本身就是纯原生大窗（例如弹出状态下点「重新打开授权页」不打断弹出状态）。
    let want_native = {
      let mut st = lock_state();
      let pending = st.pending_native.remove(&key);
      let existing_native = st
        .accounts
        .get(&key)
        .map(|inst| inst.native_window)
        .unwrap_or(false);
      // v32.3 路线B：协议授权登录窗口同样以独立原生浏览器窗口打开（不再贴靠裁剪）。
      crate::fp_browser::NATIVE_STANDALONE_WINDOWS || pending || existing_native
    };
    // 同一账号已有旧授权窗口时先关闭，避免同资料目录重复拉起冲突。
    close_account(&key);
    // v26：只做原生 .manifest / 核心 DLL 缺失保护，绝不改写 chrome.exe 内嵌 RT_MANIFEST。
    ensure_moltskin_manifest(&chrome)?;
    let mut cmd = Command::new(&chrome);
    // v25.2：静音非官方 Chromium 的 "Google API keys are missing" 提示条（环境变量，不是 CLI 参数）。
    cmd.env("GOOGLE_API_KEY", "no");
    cmd.env("GOOGLE_DEFAULT_CLIENT_ID", "no");
    cmd.env("GOOGLE_DEFAULT_CLIENT_SECRET", "no");
    if let Some(parent) = chrome.parent() {
      cmd.current_dir(parent);
    }
    // v26：Moltskin 159 基础 + 指纹/反检测参数（由账号 FP # 种子确定性派生）。
    append_moltskin_base_args(&mut cmd, &external_dir);
    append_moltskin_fingerprint_args(&mut cmd, seed);
    append_moltskin_disable_features(&mut cmd);
    // v35.5：授权窗口同样按「账号级语言 > 平台级语言」五档设置追加 `--lang=`（跟随系统/未识别不传）。
    append_launch_lang_arg(&mut cmd, launch_lang, provider_id.unwrap_or(""), timezone);
    // v36：手机环境专用参数（仅解析结果为手机时追加；桌面零改动）。
    let mobile_env = crate::fp_browser::resolve_mobile_env_args(clean_uuid, provider_id.unwrap_or(""));
    cmd.arg("--disable-sync");
    cmd.arg("--hide-crash-restore-bubble");
    cmd.arg("--disable-crash-reporter");
    cmd.arg("--disable-breakpad");
    if let Some(env) = mobile_env.as_ref() {
      cmd.arg(format!("--window-size={}", env.window_size));
      // v39.4：手机环境启动前把旧的桌面宽屏 browser.window_placement 改写成手机窗口宽高（静默失败不阻断）。
      crate::fp_browser::apply_mobile_window_placement_to_profile(&external_dir, &env.window_size);
      crate::fp_browser::append_mobile_env_args(&mut cmd, env);
      append_moltskin_proxy_args(&mut cmd, proxy_url);
      wait_local_proxy_port_ready(&cmd, Duration::from_millis(2500));
      cmd.arg(clean_url);
    } else if want_native {
      // v31.5（需求 9）：与普通账号「弹出大窗」（v31.2 纯原生大窗）完全一致：
      // 普通浏览器窗口（不传 --app=），只传 --window-size（不传 --window-position），
      // 由 Chromium 以原生方式居中显示；尺寸约 72% 宽 / 82% 高、夹在 760~1100 × 520~720 逻辑 px。
      // v33.1：「每次打开强制按此样式排布」开启时，授权登录窗口也按全局默认窗口位置与大小打开；
      // 关闭时保留 v31.5 原生大窗尺寸（72% × 82%）。
      if let Some((px, py, nw, nh)) = native_forced_window_placement(app, &external_dir) {
        cmd.arg(format!("--window-position={px},{py}"));
        cmd.arg(format!("--window-size={nw},{nh}"));
      } else {
        let (nw, nh) = native_detached_window_size(app);
        cmd.arg(format!("--window-size={nw},{nh}"));
      }
      append_moltskin_proxy_args(&mut cmd, proxy_url);
      // v31.6：与普通账号启动一致，拉起前轻量探测本地代理端口是否已监听就绪（最多 2.5 秒，超时照常拉起）。
      wait_local_proxy_port_ready(&cmd, Duration::from_millis(2500));
      cmd.arg(clean_url);
    } else {
      // v31.8：贴靠授权窗口改用与普通账号完全一致的启动方式（普通浏览器窗口，不用 `--app=`）：
      // 实测 `--app=` 无标签栏窗口在隐藏启动后首次贴靠容易一直是白板（弹出大窗后正常）；普通窗口
      // 由轮询线程通过实测内容区 crop 把标签栏/工具栏裁到外面，与已稳定工作的普通账号路径一致。
      if let Some((wx, wy, ww, wh)) = auth_launch_window_rect_hint(app, clean_uuid) {
        cmd.arg(format!("--window-position={wx},{wy}"));
        cmd.arg(format!("--window-size={ww},{wh}"));
      } else {
        cmd.arg("--window-size=1280,860");
      }
      append_moltskin_proxy_args(&mut cmd, proxy_url);
      // v31.6：与普通账号启动一致，拉起前轻量探测本地代理端口是否已监听就绪（最多 2.5 秒，超时照常拉起）。
      wait_local_proxy_port_ready(&cmd, Duration::from_millis(2500));
      cmd.arg(clean_url);
    }
    // v27（问题 #4）：挂起启动 → 登记启动屏蔽并等 WinEvent 钩子就绪 → 挂 Job → 恢复主线程。
    // v31.5（需求 9）：纯原生大窗直接普通启动（不挂 CREATE_SUSPENDED、不登记 WinEvent 隐藏钩子，
    // 和双击 chrome.exe / 普通账号纯原生大窗 100% 一致）。
    let child = if want_native {
      spawn_moltskin_chrome(&mut cmd, false, false, true)
        .map_err(|e| format!("启动授权指纹浏览器失败: {e}"))?
    } else {
      spawn_moltskin_chrome(&mut cmd, false, true, true)
        .map_err(|e| format!("启动授权指纹浏览器失败: {e}"))?
    };
    // v39.4：进程真正拉起后才消费一次性临时环境覆盖（失败时保留，重试仍生效）。
    crate::fp_browser::consume_temp_browser_env_override(clean_uuid);
    let pid = child.id();
    let main_hwnd = app
      .get_window("main")
      .and_then(|w| w.hwnd().ok())
      .map(|h| h.0 as isize)
      .unwrap_or(0);
    {
      let mut st = lock_state();
      if main_hwnd != 0 {
        st.main_hwnd = main_hwnd;
      }
      st.app = Some(app.clone());
      let want_detached = if want_native {
        let _ = st.pending_detached.remove(&key);
        true
      } else {
        st.pending_detached.remove(&key).unwrap_or(false)
      };
      st.accounts.insert(
        key,
        AccountInstance {
          child,
          pid,
          hwnd: 0,
          owner_set: false,
          framed: false,
          shown: false,
          clip_applied: None,
          detached_applied: want_native,
          view: ViewState::default(),
          cdp_port: 0,
          target_id: None,
          script_id: None,
          provider_id: String::new(),
          profile_dir: profile_dir.map(|p| p.to_path_buf()).unwrap_or_default(),
          last_visible_at: Instant::now(),
          last_cookie_check_at: Instant::now(),
          last_cookie_quick_check_at: Instant::now(),
          last_cookie_sig: String::new(),
          last_cookie_quick_sync_at: None,
          cookie_fingerprint: String::new(),
          auth_refresh_fp: String::new(),
          cookie_sync_inflight: false,
          last_applied_rect: None,
          last_pos_attempt: None,
          last_region_relog: None,
          detached: want_detached,
          native_window: want_native,
          standalone_chrome_ready: false,
          force_resync: true,
          proxy_url: proxy_url.map(|p| p.to_string()),
          entry_url: clean_url.to_string(),
          viewport_applied: None,
          viewport_inflight: false,
          viewport_last_attempt: None,
          fit_script_id: None,
          content_insets: None,
          crop_settle_until: None,
          show_fail_count: 0,
          taskbar_removed: false,
          hidden_rescue: false,
          should_show_prev: false,
          unshown_since: None,
          last_unshown_reheal_at: None,
          using_fallback_crop: false,
          // v32.1：纯原生大窗（弹出大窗）同样启用首启 F5 轻推——冷启动停在「无标题」白页时自动重载。
          cold_nudge_sent: false,
          cold_nudge_attempts: 0,
          first_title_check_at: None,
          cookie_inject_cdp: false,
          timezone: timezone
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
          launch_lang: launch_lang
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(crate::fp_browser::normalize_provider_launch_lang),
          launched_at: Instant::now(),
          last_heal_at: None,
        },
      );
    }
    ensure_poller();
    if main_hwnd != 0 {
      let _ = app.run_on_main_thread(move || {
        install_main_subclass(main_hwnd);
      });
    }
    Ok(true)
  }

  /// v31.5（需求 9）：协议授权窗口（Cue/Hark/Dot/Gemini）「弹出大窗 / 收回贴靠」。
  /// - 弹出（native=true）：与普通账号 v31.2 纯原生大窗完全一致：优雅 WM_CLOSE 关闭当前贴靠的
  ///   `--app=` 授权窗口（等待 Cookie 落盘），再用同一资料目录 `account-<uuid>` / FP # 种子 / 代理 /
  ///   授权 URL 以普通浏览器窗口（纯原生大窗大小）重新拉起，零裁剪、零 `--app=`、零挂起隐藏；
  /// - 收回（native=false）：优雅关闭纯原生大窗，重新以 `--app=` 授权窗口拉起并贴回授权舞台 hole。
  pub async fn reload_auth_window(app: &AppHandle, uuid: &str, native: bool) -> Result<bool, String> {
    let clean = uuid.trim();
    if clean.is_empty() {
      return Err("缺少账号 UUID".to_string());
    }
    // v32.3 路线B：授权窗口也恒为独立原生窗口。
    let native = crate::fp_browser::NATIVE_STANDALONE_WINDOWS || native;
    let key = crate::fp_browser::auth_instance_key(clean);
    let (running, is_native) = {
      let st = lock_state();
      match st.accounts.get(&key) {
        Some(inst) => (true, inst.native_window),
        None => (false, false),
      }
    };
    if running && is_native == native {
      return Ok(native);
    }
    {
      let mut st = lock_state();
      if native {
        st.pending_detached.insert(key.clone(), true);
        st.pending_native.insert(key.clone());
      } else {
        st.pending_native.remove(&key);
        st.pending_detached.insert(key.clone(), false);
      }
    }
    if running {
      if native {
        prepare_native_detach(&key);
      } else {
        prepare_redock(&key);
      }
    }
    let spec = lock_state().auth_launch_specs.get(clean).cloned();
    let Some(spec) = spec else {
      // 尚未记录过授权页地址（授权窗口还没打开过）：保留目标模式标记，等下次打开授权页时生效。
      return Ok(native);
    };
    let proxy = spec
      .proxy_url
      .as_deref()
      .and_then(|raw| url::Url::parse(raw).ok());
    match open_auth_window(
      app,
      clean,
      &spec.url,
      spec.profile_dir.as_deref(),
      proxy.as_ref(),
      spec.provider_id.as_deref(),
      spec.timezone.as_deref(),
      spec.launch_lang.as_deref(),
    ) {
      Ok(true) => Ok(native),
      Ok(false) => {
        lock_state().pending_native.remove(&key);
        lock_state().pending_detached.remove(&key);
        Err("未检测到 Moltskin 159.0.8154.59 指纹内核，无法切换授权窗口模式".to_string())
      }
      Err(err) => {
        lock_state().pending_native.remove(&key);
        lock_state().pending_detached.remove(&key);
        Err(err)
      }
    }
  }

  pub fn should_show_fp_active_notice() -> bool {
    !ACTIVE_NOTICE_SHOWN.swap(true, Ordering::SeqCst)
  }

  // ---------- 指纹内核检测 / 一键下载安装 ----------

  fn kernel_install_dir() -> PathBuf {
    let new_dir = crate::fp_browser::FP_KERNEL_INSTALL_DIR_NAME;
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
      if !local.trim().is_empty() {
        return PathBuf::from(local).join(new_dir);
      }
    }
    std::env::current_exe()
      .ok()
      .and_then(|p| p.parent().map(|d| d.join(new_dir)))
      .unwrap_or_else(|| PathBuf::from(new_dir))
  }

  /// v31.17：升级/重装前把旧内核目录改名保留为可切换备份（如 moltskin-159-v115-backup），
  /// 绝不直接删除旧版本；改名失败时保持原状，由安装流程自行处理。
  fn backup_existing_kernel_dir(
    target_dir: &Path,
    old_version: Option<&str>,
    old_asset: Option<&str>,
  ) -> Option<PathBuf> {
    let parent = target_dir.parent()?;
    let base_name = target_dir.file_name()?.to_string_lossy().to_string();
    let suffix = old_asset
      .map(|s| s.trim().to_string())
      .filter(|s| !s.is_empty())
      .or_else(|| {
        old_version
          .map(|v| v.trim().to_string())
          .filter(|s| !s.is_empty())
      })
      .unwrap_or_else(|| "old".to_string());
    let mut backup_name = format!("{base_name}-{suffix}-backup");
    let mut backup = parent.join(&backup_name);
    let mut idx = 2;
    while backup.exists() {
      backup_name = format!("{base_name}-{suffix}-backup-{idx}");
      backup = parent.join(&backup_name);
      idx += 1;
    }
    if !kernel_dir_name_matches(&backup_name) {
      return None;
    }
    for _attempt in 0..8 {
      match std::fs::rename(target_dir, &backup) {
        Ok(()) => {
          crate::observability::log_event(
            "INFO",
            "fp",
            &format!(
              "已保留旧内核为可切换备份：{} → {}",
              target_dir.display(),
              backup.display()
            ),
          );
          return Some(backup);
        }
        Err(_) => {
          let target_buf = target_dir.to_path_buf();
          let _ = kill_chrome_processes_in_dirs(std::slice::from_ref(&target_buf));
          std::thread::sleep(Duration::from_millis(400));
        }
      }
    }
    None
  }

  /// v26：内核安装目标目录。
  /// 只有当前生效的内核本来就位于 `moltskin-159` 目录（程序目录 / 数据目录 / `%LOCALAPPDATA%`）时才就地更新；
  /// 旧的 `fingerprint-chromium`（148）与 `apostate-155` 目录一律不覆写、不删除，留给用户随时回退。
  fn kernel_target_dir(existing: &crate::fp_browser::FpKernelStatus) -> PathBuf {
    let new_dir = crate::fp_browser::FP_KERNEL_INSTALL_DIR_NAME;
    if let Some(parent) = existing
      .path
      .as_ref()
      .map(PathBuf::from)
      .and_then(|p| p.parent().map(|d| d.to_path_buf()))
    {
      let is_new_dir = parent
        .file_name()
        .and_then(|n| n.to_str())
        .map(|n| n.eq_ignore_ascii_case(new_dir))
        .unwrap_or(false);
      if is_new_dir {
        return parent;
      }
    }
    kernel_install_dir()
  }

  /// 内核版本标记文件：`<内核目录>\.fp_kernel_tag`，内容为安装时的版本号
  /// （本版固定写 `159.0.8154.59`）。
  fn kernel_tag_path(dir: &Path) -> PathBuf {
    dir.join(".fp_kernel_tag")
  }

  fn read_kernel_tag(dir: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(kernel_tag_path(dir)).ok()?;
    let tag = raw.trim().to_string();
    if tag.is_empty() {
      None
    } else {
      Some(tag)
    }
  }

  fn write_kernel_tag(dir: &Path, tag: &str) {
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(kernel_tag_path(dir), format!("{tag}\n"));
  }

  /// v31.5：内核资产小版本 tag 文件：`<内核目录>\.fp_kernel_asset_tag`，内容为资产名尾部的 `v115` / `v116` 等。
  fn kernel_asset_tag_path(dir: &Path) -> PathBuf {
    dir.join(".fp_kernel_asset_tag")
  }

  fn read_kernel_asset_tag(dir: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(kernel_asset_tag_path(dir)).ok()?;
    let tag = raw.trim().to_string();
    if is_safe_release_tag(&tag) {
      Some(tag)
    } else {
      None
    }
  }

  fn write_kernel_asset_tag(dir: &Path, asset_tag: Option<&str>) {
    let _ = std::fs::create_dir_all(dir);
    match asset_tag.map(str::trim).filter(|t| !t.is_empty()) {
      Some(tag) => {
        let _ = std::fs::write(kernel_asset_tag_path(dir), format!("{tag}\n"));
      }
      None => {
        let _ = std::fs::remove_file(kernel_asset_tag_path(dir));
      }
    }
  }

  /// v31.5：从官方资产文件名解析内核版本与资产小 tag：
  /// `moltskin-kernel-159.0.8154.59-windows-x64-v115.zip` → (`159.0.8154.59`, `v115`)。
  fn parse_kernel_asset_meta(asset_name: &str) -> (Option<String>, Option<String>) {
    let base = asset_name.trim();
    if let Some(rest) = base.strip_prefix("moltskin-kernel-") {
      if let Some(idx) = rest.find("-windows-x64-") {
        let version = rest[..idx].trim();
        let tail = &rest[idx + "-windows-x64-".len()..];
        let asset_tag = tail.strip_suffix(".zip").unwrap_or(tail).trim();
        let v = if !version.is_empty() && is_safe_release_tag(version) {
          Some(version.to_string())
        } else {
          None
        };
        let t = if !asset_tag.is_empty() && is_safe_release_tag(asset_tag) {
          Some(asset_tag.to_string())
        } else {
          None
        };
        return (v, t);
      }
    }
    (None, None)
  }

  /// 比较数字版本号（如 `159.0.8154.59` vs `160.0.1.0`）是否 ≥ 另一版本。
  fn version_at_least(current: &str, baseline: &str) -> bool {
    fn nums(v: &str) -> Vec<u64> {
      v
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse::<u64>().ok())
        .collect()
    }
    let a = nums(current);
    let b = nums(baseline);
    if a.is_empty() {
      return false;
    }
    let len = a.len().max(b.len());
    for i in 0..len {
      let x = a.get(i).copied().unwrap_or(0);
      let y = b.get(i).copied().unwrap_or(0);
      if x != y {
        return x > y;
      }
    }
    true
  }

  pub fn check_kernel_status() -> crate::fp_browser::FpKernelStatus {
    let pinned = crate::fp_browser::FP_KERNEL_PINNED_TAG.to_string();
    // 只认可用作启动的 Moltskin 159 内核（旧 148 / Apostate 155 目录不参与启动也不报作已安装）。
    let found = resolve_chrome(Path::new(""));
    let dir_path = found.as_ref().and_then(|p| p.parent().map(|d| d.to_path_buf()));
    let dir = dir_path
      .as_ref()
      .map(|d| d.to_string_lossy().to_string())
      .or_else(|| Some(kernel_install_dir().to_string_lossy().to_string()));
    let version = dir_path.as_deref().and_then(read_kernel_tag);
    let asset_tag = dir_path.as_deref().and_then(read_kernel_asset_tag).or_else(|| {
      // 兼容 v31.5 之前已有的安装：版本等于固定版（159.0.8154.59）时回退资产名里的 v115。
      if version.as_deref() == Some(pinned.as_str()) {
        parse_kernel_asset_meta(crate::fp_browser::FP_KERNEL_PINNED_WIN64_ZIP).1
      } else {
        None
      }
    });
    let installed = found.is_some();
    // 已安装但不是本版固定的 Moltskin 159.0.8154.59 或更旧（例如无标记的手动安装 / 旧 148 / 155）→ 建议一键安装/升级；
    // 已安装更新版本（例如用户自己检查更新升到 160.x）不算旧版。
    let needs_upgrade = installed
      && match version.as_deref() {
        Some(v) => !version_at_least(v, &pinned),
        None => true,
      };
    crate::fp_browser::FpKernelStatus {
      installed,
      path: found.map(|p| p.to_string_lossy().to_string()),
      dir,
      supported: true,
      version,
      asset_tag,
      pinned_version: pinned,
      needs_upgrade,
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

  const FP_RELEASE_REPO: &str = crate::fp_browser::FP_KERNEL_RELEASE_REPO;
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
  /// 例如 `https://github.com/yushui2022/Moltskin-Browser/releases/tag/chromium-kernels` → `chromium-kernels`。
  /// （现已改为固定安装 Moltskin 159.0.8154.59，保留此解析函数备用。）
  #[allow(dead_code)]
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

  /// v26：在资产链接里按**精确文件名**匹配 pinned 资产（chromium-kernels release 同时挂着
  /// v106~v115 多个 159 内核及无后缀版，必须精确匹配，绝不模糊挑选）。
  fn find_exact_asset_link(links: &[String], file_name: &str) -> Option<String> {
    links
      .iter()
      .find(|url| {
        url
          .rsplit('/')
          .next()
          .unwrap_or("")
          .split(['?', '#'])
          .next()
          .unwrap_or("")
          == file_name
      })
      .cloned()
  }

  /// 内核下载/解压实时进度事件（前端监听 `fp-kernel-progress` 显示进度条）。
  #[derive(Clone, serde::Serialize)]
  struct FpKernelProgress {
    stage: String,
    downloaded: u64,
    total: u64,
    percent: u8,
    message: String,
  }

  fn emit_kernel_progress(
    app: &AppHandle,
    stage: &str,
    downloaded: u64,
    total: u64,
    message: &str,
  ) {
    let percent = if stage == "done" || stage == "extracting" {
      100
    } else if total > 0 {
      (((downloaded as f64 / total as f64) * 100.0).round() as i64).clamp(0, 100) as u8
    } else {
      0
    };
    let _ = app.emit(
      "fp-kernel-progress",
      FpKernelProgress {
        stage: stage.to_string(),
        downloaded,
        total,
        percent,
        message: message.to_string(),
      },
    );
  }

  /// 流式下载到文件（大文件不整包读进内存），配合放大的超时避免指纹内核包下载中断；
  /// 每下载约 1MB 或 ~200ms 通过 `fp-kernel-progress` 推送一次实时进度。
  async fn download_file(
    app: &AppHandle,
    client: &reqwest::Client,
    url: &str,
    dest: &Path,
  ) -> Result<u64, String> {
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
    let expected_total = resp.content_length().unwrap_or(0);
    emit_kernel_progress(app, "downloading", 0, expected_total, "正在下载指纹内核…");
    let mut file = std::fs::File::create(dest).map_err(|e| format!("创建下载文件失败: {e}"))?;
    let mut downloaded: u64 = 0;
    let mut last_emitted: u64 = 0;
    let mut last_emit_at = Instant::now();
    const EMIT_STEP_BYTES: u64 = 1024 * 1024;
    while let Some(chunk) = resp
      .chunk()
      .await
      .map_err(|e| format!("读取下载内容失败: {e}"))?
    {
      file
        .write_all(&chunk)
        .map_err(|e| format!("写入下载文件失败: {e}"))?;
      downloaded += chunk.len() as u64;
      let enough_bytes = downloaded.saturating_sub(last_emitted) >= EMIT_STEP_BYTES;
      let enough_time = last_emit_at.elapsed() >= Duration::from_millis(200);
      if enough_bytes || enough_time {
        emit_kernel_progress(
          app,
          "downloading",
          downloaded,
          expected_total,
          "正在下载指纹内核…",
        );
        last_emitted = downloaded;
        last_emit_at = Instant::now();
      }
    }
    file.flush().map_err(|e| format!("保存下载文件失败: {e}"))?;
    if downloaded == 0 {
      return Err("下载内容为空".to_string());
    }
    emit_kernel_progress(
      app,
      "downloading",
      downloaded,
      if expected_total > 0 { expected_total } else { downloaded },
      "正在下载指纹内核…",
    );
    Ok(downloaded)
  }

  /// 计算文件 SHA-256 十六进制（小写）；分块读取避免大安装包整包进内存。
  fn file_sha256_hex(path: &Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    use std::fmt::Write as _;
    use std::io::Read;

    let mut file = std::fs::File::open(path).map_err(|e| format!("打开内核压缩包失败: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
      let n = file
        .read(&mut buf)
        .map_err(|e| format!("读取内核压缩包失败: {e}"))?;
      if n == 0 {
        break;
      }
      hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
      let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
  }

  /// v26：校验内核 zip 的 SHA-256 与 Moltskin 159.0.8154.59 v115 官方发布值一致。
  fn verify_kernel_zip_sha256(path: &Path) -> Result<(), String> {
    let expected = crate::fp_browser::FP_KERNEL_PINNED_SHA256;
    let actual = file_sha256_hex(path)?;
    if !actual.eq_ignore_ascii_case(expected) {
      return Err(format!(
        "{} 压缩包 SHA-256 校验失败（期望 {expected}，实际 {actual}）；请确认使用的是官方 {} Windows x64 zip（{}）",
        crate::fp_browser::FP_KERNEL_DISPLAY_NAME,
        crate::fp_browser::FP_KERNEL_DISPLAY_NAME,
        crate::fp_browser::FP_KERNEL_PINNED_WIN64_ZIP
      ));
    }
    Ok(())
  }

  /// v26：解压已校验的归档并平铺 `Browser/*` 安装到独立的 `moltskin-159` 目录。
  /// 只清理/写入目标 `moltskin-159` 目录，绝不覆写或删除旧的 `fingerprint-chromium`（148）与 `apostate-155` 目录。
  async fn install_kernel_archive(
    app: &AppHandle,
    zip_path: &Path,
    asset_name: &str,
    downloaded: u64,
    upgrading: bool,
    target_dir: PathBuf,
    version_tag: &str,
    asset_tag: Option<&str>,
  ) -> Result<crate::fp_browser::FpKernelStatus, String> {
    let pinned_tag = version_tag;
    let display_name = format!("Moltskin {version_tag}");
    if let Some(parent) = target_dir.parent() {
      std::fs::create_dir_all(parent).map_err(|e| format!("创建内核安装目录失败: {e}"))?;
    }
    let extract_root = target_dir.with_file_name(format!(
      "{}-extract-{}",
      crate::fp_browser::FP_KERNEL_INSTALL_DIR_NAME,
      std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&extract_root);
    std::fs::create_dir_all(&extract_root)
      .map_err(|e| format!("创建临时解压目录失败: {e}"))?;
    emit_kernel_progress(
      app,
      "extracting",
      downloaded,
      downloaded,
      "正在解压指纹内核…",
    );
    // 安装/升级前先停掉运行中的指纹内核 chrome.exe（仅限内核目录下的进程，不动用户自己的 Chrome）。
    close_all();
    let mut kill_dirs: Vec<PathBuf> = vec![target_dir.clone(), kernel_install_dir()];
    if let Some(existing_dir) = resolve_chrome(Path::new(""))
      .and_then(|p| p.parent().map(|d| d.to_path_buf()))
    {
      kill_dirs.push(existing_dir);
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
      if !local.trim().is_empty() {
        let local_root = PathBuf::from(local);
        kill_dirs.push(local_root.join(crate::fp_browser::FP_KERNEL_INSTALL_DIR_NAME));
        kill_dirs.push(local_root.join("apostate-155"));
        kill_dirs.push(local_root.join("fingerprint-chromium"));
      }
    }
    kill_dirs.sort();
    kill_dirs.dedup();
    let killed = kill_chrome_processes_in_dirs(&kill_dirs);
    if killed > 0 || upgrading {
      crate::observability::log_event(
        "INFO",
        "fp",
        &format!("安装指纹内核 {pinned_tag} 前已停止 {killed} 个指纹内核 chrome.exe 进程"),
      );
      tokio::time::sleep(Duration::from_millis(700)).await;
    }
    // v31.17：安装/升级前把目标目录里已有的旧内核改名保留为可切换备份（不删除旧版本）。
    if target_dir.join("chrome.exe").is_file() || target_dir.join("Browser").join("chrome.exe").is_file() {
      let old_version = read_kernel_tag(&target_dir).or_else(|| read_kernel_version_from_manifest(&target_dir));
      let old_asset = read_kernel_asset_tag(&target_dir);
      let _ = backup_existing_kernel_dir(
        &target_dir,
        old_version.as_deref(),
        old_asset.as_deref(),
      );
    }
    let finalize = (|| -> Result<(), String> {
      let file = std::fs::File::open(zip_path)
        .map_err(|e| format!("打开 {asset_name} 内核压缩包失败: {e}"))?;
      let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| format!("解析内核压缩包失败: {e}"))?;
      archive
        .extract(&extract_root)
        .map_err(|e| format!("解压内核压缩包失败: {e}"))?;
      let some_chrome = find_chrome_exe_recursive(&extract_root, 0)
        .ok_or_else(|| "解压完成但未找到 chrome.exe".to_string())?;
      let src_root = some_chrome
        .parent()
        .ok_or_else(|| "无法定位 chrome.exe 所在目录".to_string())?
        .to_path_buf();
      let move_src = if src_root != extract_root {
        src_root
      } else {
        extract_root.clone()
      };
      // 只清理本次的 moltskin-159 目标目录；旧 fingerprint-chromium / apostate-155 目录保持不变。
      if target_dir.exists() {
        let _ = std::fs::remove_dir_all(&target_dir);
      }
      std::fs::create_dir_all(&target_dir).map_err(|e| format!("创建内核目录失败: {e}"))?;
      let mut last_err = String::new();
      let mut moved = false;
      for _attempt in 0..8 {
        match move_dir_contents(&move_src, &target_dir) {
          Ok(()) => {
            moved = true;
            break;
          }
          Err(e) => {
            last_err = e.to_string();
            let _ = kill_chrome_processes_in_dirs(std::slice::from_ref(&target_dir));
            std::thread::sleep(Duration::from_millis(450));
          }
        }
      }
      if !moved {
        return Err(format!("移动内核文件失败: {last_err}"));
      }
      if !target_dir.join("chrome.exe").is_file() {
        return Err("安装完成后未在目标目录找到 chrome.exe".to_string());
      }
      Ok(())
    })();
    let _ = std::fs::remove_dir_all(&extract_root);
    if let Err(err) = finalize {
      emit_kernel_progress(app, "error", downloaded, downloaded, &err);
      return Err(err);
    }
    write_kernel_tag(&target_dir, pinned_tag);
    write_kernel_asset_tag(&target_dir, asset_tag);
    if let Err(err) = ensure_moltskin_manifest(&target_dir.join("chrome.exe")) {
      emit_kernel_progress(app, "error", downloaded, downloaded, &err);
      return Err(err);
    }
    // v31.17：新安装/升级完成后，把当前使用的内核指向新版本（旧内核已在上方改名为可切换备份）。
    let installed_exe = kernel_exe_in_dir(&target_dir).unwrap_or_else(|| target_dir.join("chrome.exe"));
    let _ = write_active_kernel_pref_exe(&installed_exe);
    emit_kernel_progress(
      app,
      "done",
      downloaded,
      downloaded,
      &format!("指纹内核 {display_name} 安装完成"),
    );
    let status = check_kernel_status();
    if status.installed && status.version.as_deref() == Some(pinned_tag) {
      Ok(status)
    } else {
      Ok(crate::fp_browser::FpKernelStatus {
        installed: true,
        path: Some(target_dir.join("chrome.exe").to_string_lossy().to_string()),
        dir: Some(target_dir.to_string_lossy().to_string()),
        supported: true,
        version: Some(pinned_tag.to_string()),
        asset_tag: asset_tag.map(|s| s.to_string()),
        pinned_version: crate::fp_browser::FP_KERNEL_PINNED_TAG.to_string(),
        needs_upgrade: !version_at_least(pinned_tag, crate::fp_browser::FP_KERNEL_PINNED_TAG),
      })
    }
  }

  /// v26：手动导入本地已下载的 Moltskin 159.0.8154.59 Windows x64 v115 zip 兜底安装
  /// （国内网络下载慢时，可先从官方 Release 或 Google Drive「指纹内核_Moltskin159」备份拿到 zip）。
  /// 先校验 SHA-256 与官方发布值一致，绝不安装被篡改/损坏的包；解压时自动把 `Browser/*` 平铺到 `moltskin-159\`。
  pub async fn install_kernel_from_zip(
    app: &AppHandle,
    zip_path: &Path,
  ) -> Result<crate::fp_browser::FpKernelStatus, String> {
    let display = crate::fp_browser::FP_KERNEL_DISPLAY_NAME;
    if !zip_path.is_file() {
      let err = format!("找不到本地内核压缩包：{}", zip_path.display());
      emit_kernel_progress(app, "error", 0, 0, &err);
      return Err(err);
    }
    emit_kernel_progress(
      app,
      "resolving",
      0,
      0,
      &format!("正在校验本地指纹内核压缩包（{display}）…"),
    );
    let size = std::fs::metadata(zip_path).map(|m| m.len()).unwrap_or(0);
    if let Err(err) = verify_kernel_zip_sha256(zip_path) {
      emit_kernel_progress(app, "error", 0, 0, &err);
      return Err(err);
    }
    let existing = check_kernel_status();
    let upgrading = existing.installed;
    let target_dir = kernel_target_dir(&existing);
    let asset_name = zip_path
      .file_name()
      .and_then(|n| n.to_str())
      .unwrap_or(crate::fp_browser::FP_KERNEL_PINNED_WIN64_ZIP);
    let (parsed_version, parsed_asset_tag) = parse_kernel_asset_meta(asset_name);
    let version_tag = parsed_version.unwrap_or_else(|| crate::fp_browser::FP_KERNEL_PINNED_TAG.to_string());
    let asset_tag = parsed_asset_tag.or_else(|| {
      parse_kernel_asset_meta(crate::fp_browser::FP_KERNEL_PINNED_WIN64_ZIP).1
    });
    install_kernel_archive(
      app,
      zip_path,
      asset_name,
      size,
      upgrading,
      target_dir,
      &version_tag,
      asset_tag.as_deref(),
    )
    .await
  }

  /// 一键下载安装固定版本 Moltskin 159.0.8154.59（Windows x64 v115，Chromium 159）：
  /// - 官方 Release `chromium-kernels`：`yushui2022/Moltskin-Browser`，资产 `moltskin-kernel-159.0.8154.59-windows-x64-v115.zip`；
  /// - 优先解析 `releases/expanded_assets/chromium-kernels` 里**精确文件名**匹配的链接（该 Release 同时挂着
  ///   v106~v115 多个 159 内核，绝不模糊挑选），失败直接用实测官方直链
  ///   `https://github.com/yushui2022/Moltskin-Browser/releases/download/chromium-kernels/moltskin-kernel-159.0.8154.59-windows-x64-v115.zip`；
  /// - 下载后按官方 SHA-256 校验，再解压把 `Browser/*` 平铺安装到独立的 `moltskin-159/` 子目录
  ///   （不覆写/不删除旧 `fingerprint-chromium`(148) 与 `apostate-155` 目录）；
  /// - 安装完成后校验原生 `159.0.8154.59.manifest` 并写入 `<内核目录>\.fp_kernel_tag = 159.0.8154.59`。
  pub async fn install_kernel(app: &AppHandle) -> Result<crate::fp_browser::FpKernelStatus, String> {
    let display = crate::fp_browser::FP_KERNEL_DISPLAY_NAME;
    let existing = check_kernel_status();
    if existing.installed && !existing.needs_upgrade {
      emit_kernel_progress(app, "done", 0, 0, &format!("指纹内核已是 {display}"));
      return Ok(existing);
    }
    let upgrading = existing.installed;
    let resolving_msg = if upgrading {
      format!("正在准备安装/升级指纹内核 {display}…")
    } else {
      format!("正在获取指纹内核 {display}…")
    };
    emit_kernel_progress(app, "resolving", 0, 0, &resolving_msg);
    // 走系统/环境变量代理（reqwest 默认读取系统代理与 HTTPS_PROXY 等环境变量），总超时 20 分钟。
    let client = crate::platform::new_reqwest_client_builder()
      .user_agent(FP_HTML_USER_AGENT)
      .connect_timeout(Duration::from_secs(30))
      .timeout(Duration::from_secs(1200))
      .build()
      .map_err(|e| format!("创建下载客户端失败: {e}"))?;
    let release_tag = crate::fp_browser::FP_KERNEL_RELEASE_TAG;
    let assets_url =
      format!("https://github.com/{FP_RELEASE_REPO}/releases/expanded_assets/{release_tag}");
    let mut resolved_url: Option<String> = None;
    if let Ok(assets_resp) = client
      .get(&assets_url)
      .header("Accept", "text/html,application/xhtml+xml")
      .send()
      .await
    {
      if assets_resp.status().is_success() {
        if let Ok(html) = assets_resp.text().await {
          let links = parse_release_asset_links(&html);
          resolved_url = find_exact_asset_link(
            &links,
            crate::fp_browser::FP_KERNEL_PINNED_WIN64_ZIP,
          );
        }
      }
    }
    let download_url = resolved_url
      .unwrap_or_else(|| crate::fp_browser::FP_KERNEL_PINNED_DOWNLOAD_URL.to_string());
    let asset_name = download_url
      .rsplit('/')
      .next()
      .unwrap_or(crate::fp_browser::FP_KERNEL_PINNED_WIN64_ZIP)
      .to_string();
    let target_dir = kernel_target_dir(&existing);
    if let Some(parent) = target_dir.parent() {
      std::fs::create_dir_all(parent).map_err(|e| format!("创建内核安装目录失败: {e}"))?;
    }
    let tmp_dir = target_dir.with_file_name(format!(
      "{}-download-{}",
      crate::fp_browser::FP_KERNEL_INSTALL_DIR_NAME,
      std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).map_err(|e| format!("创建临时解压目录失败: {e}"))?;
    let zip_path = tmp_dir.join(crate::fp_browser::FP_KERNEL_PINNED_WIN64_ZIP);
    let download_result = match download_file(app, &client, &download_url, &zip_path)
      .await
      .map_err(|e| format!("下载 {asset_name} 失败: {e}"))
    {
      Ok(n) => n,
      Err(err) => {
        emit_kernel_progress(app, "error", 0, 0, &err);
        let _ = std::fs::remove_dir_all(&tmp_dir);
        return Err(err);
      }
    };
    if let Err(err) = verify_kernel_zip_sha256(&zip_path) {
      emit_kernel_progress(app, "error", download_result, download_result, &err);
      let _ = std::fs::remove_dir_all(&tmp_dir);
      return Err(err);
    }
    let result = install_kernel_archive(
      app,
      &zip_path,
      &asset_name,
      download_result,
      upgrading,
      target_dir,
      crate::fp_browser::FP_KERNEL_PINNED_TAG,
      parse_kernel_asset_meta(&asset_name).1.as_deref(),
    )
    .await;
    let _ = std::fs::remove_dir_all(&tmp_dir);
    result
  }

  /// v31.5（需求 7）：从 GitHub 解析最新 Release 与其 Windows 独立内核资产（不自动下载）。
  /// 请求 `https://api.github.com/repos/yushui2022/Moltskin-Browser/releases/latest`，
  /// 挑选资产名符合 `moltskin-kernel-*-windows-x64-*.zip` 且版本/小 tag 最高的一项，
  /// 同时读取资产 `digest`（sha256）与 Release body 里附带的 SHA-256；
  /// 若最新 Release（例如启动器版本）未挂内核资产，则回退查询 `chromium-kernels` 标签 Release。
  /// v31.6：若 `api.github.com` 返回 HTTP 403 / 429（共享出口 IP 匿名限流），自动回退到 GitHub 网页 HTML：
  ///  1) 请求 `/releases/latest`（reqwest 跟随跳转），从最终地址 `/releases/tag/<tag>` 取 release_tag / release_url，
  ///     并从页面 `<title>`、`<relative-time>`、`markdown-body` 尽力提取 Release 标题 / 发布时间 / 更新说明；
  ///  2) 请求 `/releases/expanded_assets/<tag>` 解析资产链接、`sha256:<64hex>` 摘要与大小；
  ///     若其中没有 `moltskin-kernel-*-windows-x64-*.zip`，再回退 `/releases/expanded_assets/chromium-kernels`；
  ///  3) 资产链接统一构造为 `https://github.com/...`，由 `parse_kernel_asset_meta` 解析 version / asset_tag。
  pub async fn check_kernel_update() -> Result<crate::fp_browser::FpKernelUpdateInfo, String> {
    struct KernelAssetCandidate {
      name: String,
      url: String,
      size: u64,
      digest: Option<String>,
      version: Option<String>,
      asset_tag: Option<String>,
    }
    fn tag_num(tag: &str) -> i64 {
      let clean = tag.trim().trim_start_matches(|c: char| !c.is_ascii_digit());
      let digits: String = clean.chars().take_while(|c| c.is_ascii_digit()).collect();
      digits.parse::<i64>().unwrap_or(0)
    }
    fn is_kernel_asset_name(name: &str) -> bool {
      let lower = name.trim().to_ascii_lowercase();
      lower.starts_with("moltskin-kernel-")
        && lower.contains("-windows-x64-")
        && lower.ends_with(".zip")
    }
    fn candidate_is_better(cand: &KernelAssetCandidate, cur: &KernelAssetCandidate) -> bool {
      let cv = cur.version.as_deref().map(version_sort_key).unwrap_or_default();
      let nv = cand.version.as_deref().map(version_sort_key).unwrap_or_default();
      let ct = cur.asset_tag.as_deref().map(tag_num).unwrap_or(-1);
      let nt = cand.asset_tag.as_deref().map(tag_num).unwrap_or(-1);
      (nv, nt) > (cv, ct)
    }
    fn pick_best(candidates: Vec<KernelAssetCandidate>) -> Option<KernelAssetCandidate> {
      let mut best: Option<KernelAssetCandidate> = None;
      for cand in candidates {
        let better = match &best {
          None => true,
          Some(cur) => candidate_is_better(&cand, cur),
        };
        if better {
          best = Some(cand);
        }
      }
      best
    }
    fn pick_asset(json: &serde_json::Value) -> Option<KernelAssetCandidate> {
      let mut list: Vec<KernelAssetCandidate> = Vec::new();
      for asset in json["assets"].as_array().into_iter().flatten() {
        let name = asset["name"].as_str().unwrap_or("").trim().to_string();
        if !is_kernel_asset_name(&name) {
          continue;
        }
        let url = asset["browser_download_url"]
          .as_str()
          .unwrap_or("")
          .trim()
          .to_string();
        if !url.starts_with("https://github.com/") {
          continue;
        }
        let size = asset["size"].as_u64().unwrap_or(0);
        let digest = asset["digest"].as_str().and_then(|d| {
          let hex = d.trim().strip_prefix("sha256:").unwrap_or(d.trim());
          if hex.len() == 64 && hex.chars().all(|c| c.is_ascii_hexdigit()) {
            Some(hex.to_ascii_lowercase())
          } else {
            None
          }
        });
        let (version, asset_tag) = parse_kernel_asset_meta(&name);
        list.push(KernelAssetCandidate { name, url, size, digest, version, asset_tag });
      }
      pick_best(list)
    }
    /// v31.6：从 `releases/expanded_assets/<tag>` HTML 里解析 Windows 独立内核资产候选（链接 / sha256 摘要 / 大小）。
    fn parse_html_asset_candidates(html: &str) -> Vec<KernelAssetCandidate> {
      fn find_sha256_tag_in_text(text: &str) -> Option<String> {
        let mut rest = text;
        while let Some(pos) = rest.find("sha256:") {
          let after = &rest[pos + "sha256:".len()..];
          let hex: String = after.chars().take_while(|c| c.is_ascii_hexdigit()).collect();
          if hex.len() == 64 {
            return Some(hex.to_ascii_lowercase());
          }
          rest = after;
        }
        None
      }
      fn parse_html_size_bytes(block: &str) -> u64 {
        for unit in ["GB", "MB", "KB", "Bytes"] {
          let needle = format!(" {unit}<");
          let Some(pos) = block.find(&needle) else {
            continue;
          };
          let before = block[..pos].trim_end();
          let num_start = before
            .rfind(|c: char| !(c.is_ascii_digit() || c == '.'))
            .map(|i| i + 1)
            .unwrap_or(0);
          let num: String = before[num_start..]
            .chars()
            .filter(|c| c.is_ascii_digit() || *c == '.')
            .collect();
          if let Ok(v) = num.parse::<f64>() {
            let scale = match unit {
              "GB" => 1024.0 * 1024.0 * 1024.0,
              "MB" => 1024.0 * 1024.0,
              "KB" => 1024.0,
              _ => 1.0,
            };
            let total = (v * scale).round() as u64;
            if total > 0 {
              return total;
            }
          }
        }
        0
      }
      let mut out: Vec<KernelAssetCandidate> = Vec::new();
      for url in parse_release_asset_links(html) {
        let name = url
          .rsplit('/')
          .next()
          .unwrap_or("")
          .split(['?', '#'])
          .next()
          .unwrap_or("")
          .trim()
          .to_string();
        if !is_kernel_asset_name(&name) {
          continue;
        }
        // 定位该资产在 HTML 里的区块（到下一个资产链接为止，最多 6000 字符），在其周边找摘要与大小。
        let path_tail = url
          .strip_prefix("https://github.com/")
          .unwrap_or(url.as_str())
          .to_string();
        let (mut digest, mut size) = (None, 0u64);
        if let Some(pos) = html.find(&path_tail) {
          let rest = &html[pos..];
          let mut end = rest.len().min(6000);
          if let Some(next) = rest[path_tail.len()..].find("releases/download/") {
            end = end.min(path_tail.len() + next);
          }
          let block = &rest[..end];
          digest = find_sha256_tag_in_text(block);
          size = parse_html_size_bytes(block);
        }
        let (version, asset_tag) = parse_kernel_asset_meta(&name);
        out.push(KernelAssetCandidate { name, url, size, digest, version, asset_tag });
      }
      out
    }
    fn pick_best_html(html: &str) -> Option<KernelAssetCandidate> {
      pick_best(parse_html_asset_candidates(html))
    }

    let client = crate::platform::new_reqwest_client_builder()
      .user_agent(FP_HTML_USER_AGENT)
      .connect_timeout(Duration::from_secs(15))
      .timeout(Duration::from_secs(30))
      .build()
      .map_err(|e| format!("创建请求客户端失败: {e}"))?;
    async fn fetch_release_json(
      client: &reqwest::Client,
      url: &str,
    ) -> Result<serde_json::Value, (u16, String)> {
      let resp = client
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send()
        .await
        .map_err(|e| (0u16, format!("请求 GitHub Release 失败: {e}")))?;
      let status = resp.status();
      if !status.is_success() {
        let code = status.as_u16();
        let msg = if code == 403 || code == 429 {
          format!("GitHub API 请求过于频繁或受限（HTTP {code}），请稍后再试")
        } else if code == 404 {
          "GitHub 上未找到对应的 Release（HTTP 404）".to_string()
        } else {
          format!("GitHub API 返回错误 HTTP {code}")
        };
        return Err((code, msg));
      }
      resp
        .json::<serde_json::Value>()
        .await
        .map_err(|e| (0u16, format!("解析 GitHub Release 数据失败: {e}")))
    }
    async fn fetch_html_page(
      client: &reqwest::Client,
      url: &str,
    ) -> Result<(String, String), (u16, String)> {
      let resp = client
        .get(url)
        .header("Accept", "text/html,application/xhtml+xml")
        .send()
        .await
        .map_err(|e| (0u16, format!("请求 GitHub 网页失败: {e}")))?;
      let status = resp.status();
      if !status.is_success() {
        let code = status.as_u16();
        return Err((code, format!("GitHub 网页返回错误 HTTP {code}")));
      }
      let final_url = resp.url().to_string();
      let html = resp
        .text()
        .await
        .map_err(|e| (0u16, format!("读取 GitHub 网页失败: {e}")))?;
      Ok((final_url, html))
    }

    let latest_api_url = concat!(
      "https://api.github.com/repos/",
      "yushui2022/Moltskin-Browser/releases/latest"
    );
    let kernels_api_url = concat!(
      "https://api.github.com/repos/",
      "yushui2022/Moltskin-Browser/releases/tags/chromium-kernels"
    );
    let kernels_assets_html_url = format!(
      "https://github.com/{FP_RELEASE_REPO}/releases/expanded_assets/chromium-kernels"
    );
    let (release_tag, release_name, release_url, published_at, notes, cand) =
      match fetch_release_json(&client, latest_api_url).await {
        Ok(json) => {
          let mut cand = pick_asset(&json);
          if cand.is_none() {
            // 最新 Release（例如启动器版本 v1.0.16）只挂 macOS 内核、Windows 独立内核仍在内核专用标签
            // Release `chromium-kernels` 时，保留最新 Release 的版本 tag/更新内容，仅从 `chromium-kernels` 取 Windows 内核资产。
            match fetch_release_json(&client, kernels_api_url).await {
              Ok(kernel_json) => cand = pick_asset(&kernel_json),
              Err((code, _)) if code == 403 || code == 429 => {
                // v31.6：内核标签的 API 也被限流时改走网页资产页。
                if let Ok((_, assets_html)) = fetch_html_page(&client, &kernels_assets_html_url).await {
                  cand = pick_best_html(&assets_html);
                }
              }
              Err(_) => {}
            }
          }
          (
            json["tag_name"].as_str().unwrap_or("").trim().to_string(),
            json["name"].as_str().unwrap_or("").trim().to_string(),
            json["html_url"].as_str().unwrap_or("").trim().to_string(),
            json["published_at"].as_str().unwrap_or("").trim().to_string(),
            json["body"].as_str().unwrap_or("").to_string(),
            cand,
          )
        }
        Err((code, _)) if code == 403 || code == 429 => {
          // v31.6：api.github.com 匿名限流（HTTP 403/429）→ 回退解析 GitHub 网页 HTML。
          crate::observability::log_event(
            "INFO",
            "fp",
            &format!("检查内核更新：GitHub API 受限（HTTP {code}），改走 GitHub 网页 HTML 解析"),
          );
          let latest_html_url = format!("https://github.com/{FP_RELEASE_REPO}/releases/latest");
          let (final_url, html) = fetch_html_page(&client, &latest_html_url)
            .await
            .map_err(|(_, m)| m)?;
          let tag = parse_latest_release_tag(&final_url).unwrap_or_default();
          let release_url = if tag.is_empty() {
            final_url.clone()
          } else {
            format!("https://github.com/{FP_RELEASE_REPO}/releases/tag/{tag}")
          };
          let release_name = extract_release_name_from_html(&html);
          let published_at = extract_release_published_at_from_html(&html);
          let notes = extract_release_notes_from_html(&html);
          let mut cand: Option<KernelAssetCandidate> = None;
          if !tag.is_empty() && is_safe_release_tag(&tag) {
            if let Ok((_, assets_html)) = fetch_html_page(
              &client,
              &format!("https://github.com/{FP_RELEASE_REPO}/releases/expanded_assets/{tag}"),
            )
            .await
            {
              cand = pick_best_html(&assets_html);
            }
          }
          if cand.is_none() {
            if let Ok((_, assets_html)) = fetch_html_page(&client, &kernels_assets_html_url).await {
              cand = pick_best_html(&assets_html);
            }
          }
          (tag, release_name, release_url, published_at, notes, cand)
        }
        Err((_, msg)) => return Err(msg),
      };

    let current = check_kernel_status();
    let current_label = format_kernel_status_label(&current);
    let Some(cand) = cand else {
      return Err(format!(
        "最新 Release（{release_tag}）未找到 Windows 独立内核资产（moltskin-kernel-*-windows-x64-*.zip）"
      ));
    };
    let sha256 = cand
      .digest
      .clone()
      .or_else(|| extract_sha256_for_asset(&notes, &cand.name));
    let update_available = {
      let cv = current.version.as_deref();
      let nv = cand.version.as_deref();
      match (cv, nv) {
        (Some(c), Some(n)) => {
          let ckey = version_sort_key(c);
          let nkey = version_sort_key(n);
          if nkey != ckey {
            nkey > ckey
          } else {
            let cur_tag = current.asset_tag.as_deref().map(tag_num).unwrap_or(-1);
            let new_tag = cand.asset_tag.as_deref().map(tag_num).unwrap_or(-1);
            if new_tag >= 0 && cur_tag >= 0 {
              new_tag > cur_tag
            } else {
              cand.asset_tag != current.asset_tag
            }
          }
        }
        _ => true,
      }
    };
    Ok(crate::fp_browser::FpKernelUpdateInfo {
      current_version: current.version.clone(),
      current_asset_tag: current.asset_tag.clone(),
      current_label,
      release_tag,
      release_name,
      release_url,
      published_at,
      notes,
      asset_name: Some(cand.name.clone()),
      asset_version: cand.version.clone(),
      asset_tag: cand.asset_tag.clone(),
      download_url: Some(cand.url.clone()),
      size_bytes: cand.size,
      sha256,
      update_available,
    })
  }

  /// v31.6：HTML 文本反转义（只处理常见实体）。
  fn decode_html_entities_basic(text: &str) -> String {
    text
      .replace("&nbsp;", " ")
      .replace("&amp;", "&")
      .replace("&lt;", "<")
      .replace("&gt;", ">")
      .replace("&quot;", "\"")
      .replace("&#39;", "'")
      .replace("&#x27;", "'")
  }

  fn strip_html_tags_to_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len() / 2);
    let mut in_tag = false;
    for ch in html.chars() {
      match ch {
        '<' => {
          in_tag = true;
          out.push(' ');
        }
        '>' => {
          in_tag = false;
        }
        _ => {
          if !in_tag {
            out.push(ch);
          }
        }
      }
    }
    let decoded = decode_html_entities_basic(&out);
    let mut lines: Vec<String> = Vec::new();
    for line in decoded.lines() {
      let clean: String = line.split_whitespace().collect::<Vec<_>>().join(" ");
      if clean.is_empty() {
        if lines.last().map(|l: &String| !l.is_empty()).unwrap_or(false) {
          lines.push(String::new());
        }
      } else {
        lines.push(clean);
      }
    }
    lines.join("\n").trim().to_string()
  }

  /// v31.6：从 GitHub Release 网页 `<title>` 取 Release 标题（去掉「Release 」前缀与仓库后缀）。
  fn extract_release_name_from_html(html: &str) -> String {
    if let Some(start) = html.find("<title>") {
      let after = &html[start + "<title>".len()..];
      if let Some(end) = after.find("</title>") {
        let raw = decode_html_entities_basic(after[..end].trim());
        let stripped = raw.strip_prefix("Release ").unwrap_or(&raw).trim();
        let suffix = format!(" · {FP_RELEASE_REPO} · GitHub");
        let trimmed = stripped.strip_suffix(&suffix).unwrap_or(stripped).trim();
        if trimmed != "GitHub" && !trimmed.is_empty() {
          return trimmed.to_string();
        }
      }
    }
    String::new()
  }

  /// v31.6：从 Release 网页取发布时间（首个 `datetime="..."` 属性）。
  fn extract_release_published_at_from_html(html: &str) -> String {
    if let Some(pos) = html.find("datetime=\"") {
      let after = &html[pos + "datetime=\"".len()..];
      if let Some(end) = after.find('"') {
        let candidate = after[..end].trim();
        if candidate.len() >= 10
          && candidate.starts_with(|c: char| c.is_ascii_digit())
          && candidate.contains('-')
        {
          return candidate.to_string();
        }
      }
    }
    String::new()
  }

  /// v31.6：从 Release 网页的 markdown-body 区域提取更新说明纯文本（截断，避免过大）。
  fn extract_release_notes_from_html(html: &str) -> String {
    if let Some(pos) = html.find("markdown-body") {
      let after = &html[pos..];
      let body_start = after.find('>').map(|i| i + 1).unwrap_or(0);
      let body = &after[body_start..];
      let body = match body.find("<footer") {
        Some(i) => &body[..i],
        None => &body[..body.len().min(24000)],
      };
      let text = strip_html_tags_to_text(body);
      return text.chars().take(6000).collect();
    }
    String::new()
  }


  fn version_sort_key(v: &str) -> (u64, u64, u64, u64) {
    let mut nums = v
      .split(|c: char| !c.is_ascii_digit())
      .filter(|s| !s.is_empty())
      .filter_map(|s| s.parse::<u64>().ok());
    (
      nums.next().unwrap_or(0),
      nums.next().unwrap_or(0),
      nums.next().unwrap_or(0),
      nums.next().unwrap_or(0),
    )
  }

  fn format_kernel_status_label(status: &crate::fp_browser::FpKernelStatus) -> String {
    match (status.version.as_deref(), status.asset_tag.as_deref()) {
      (Some(v), Some(tag)) => format!("Moltskin {v} ({tag})"),
      (Some(v), None) => format!("Moltskin {v}"),
      _ => "未安装".to_string(),
    }
  }

  fn find_sha256_hex_in_line(line: &str) -> Option<String> {
    let chars: Vec<char> = line.chars().collect();
    if chars.len() < 64 {
      return None;
    }
    for i in 0..=(chars.len() - 64) {
      let before_ok = i == 0 || !chars[i - 1].is_ascii_hexdigit();
      let after_ok = i + 64 == chars.len() || !chars[i + 64].is_ascii_hexdigit();
      if before_ok
        && after_ok
        && chars[i..i + 64].iter().all(|c| c.is_ascii_hexdigit())
      {
        return Some(chars[i..i + 64].iter().collect::<String>().to_ascii_lowercase());
      }
    }
    None
  }

  fn extract_sha256_for_asset(notes: &str, asset_name: &str) -> Option<String> {
    for line in notes.lines() {
      if line.contains(asset_name) {
        if let Some(hex) = find_sha256_hex_in_line(line) {
          return Some(hex);
        }
      }
    }
    None
  }

  /// v31.5（需求 7）：下载并安装用户确认的更新版本内核 zip（复用现有下载/校验/解压安装流程，
  /// 装到现有独立目录并按资产名更新 `.fp_kernel_tag` / `.fp_kernel_asset_tag`）。
  /// 只接受官方 `yushui2022/Moltskin-Browser` Release 资产 URL。
  pub async fn install_kernel_update(
    app: &AppHandle,
    download_url: &str,
    asset_name: &str,
    expected_sha256: Option<&str>,
  ) -> Result<crate::fp_browser::FpKernelStatus, String> {
    let url = download_url.trim();
    let prefix = format!("https://github.com/{FP_RELEASE_REPO}/releases/download/");
    if !url.starts_with(&prefix) || url.chars().any(|c| c.is_whitespace()) {
      return Err("无效的内核下载地址（仅允许官方 Moltskin-Browser Release 资产）".to_string());
    }
    let name = asset_name.trim();
    let lower = name.to_ascii_lowercase();
    if !lower.starts_with("moltskin-kernel-")
      || !lower.contains("-windows-x64-")
      || !lower.ends_with(".zip")
      || !is_safe_release_tag(name)
    {
      return Err("无效的内核资产文件名".to_string());
    }
    let (version_opt, asset_tag_opt) = parse_kernel_asset_meta(name);
    let version_tag = version_opt.ok_or_else(|| "无法从资产名解析内核版本号".to_string())?;
    let display = format!("Moltskin {version_tag}");
    let existing = check_kernel_status();
    let upgrading = existing.installed;
    let target_dir = kernel_target_dir(&existing);
    if let Some(parent) = target_dir.parent() {
      std::fs::create_dir_all(parent).map_err(|e| format!("创建内核安装目录失败: {e}"))?;
    }
    let tmp_dir = target_dir.with_file_name(format!(
      "{}-update-{}",
      crate::fp_browser::FP_KERNEL_INSTALL_DIR_NAME,
      std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).map_err(|e| format!("创建临时下载目录失败: {e}"))?;
    emit_kernel_progress(app, "resolving", 0, 0, &format!("正在下载内核更新 {display}…"));
    let client = crate::platform::new_reqwest_client_builder()
      .user_agent(FP_HTML_USER_AGENT)
      .connect_timeout(Duration::from_secs(30))
      .timeout(Duration::from_secs(1200))
      .build()
      .map_err(|e| format!("创建下载客户端失败: {e}"))?;
    let zip_path = tmp_dir.join(name);
    let downloaded = match download_file(app, &client, url, &zip_path)
      .await
      .map_err(|e| format!("下载 {name} 失败: {e}"))
    {
      Ok(n) => n,
      Err(err) => {
        emit_kernel_progress(app, "error", 0, 0, &err);
        let _ = std::fs::remove_dir_all(&tmp_dir);
        return Err(err);
      }
    };
    let actual_sha = match file_sha256_hex(&zip_path) {
      Ok(h) => h,
      Err(err) => {
        emit_kernel_progress(app, "error", downloaded, downloaded, &err);
        let _ = std::fs::remove_dir_all(&tmp_dir);
        return Err(err);
      }
    };
    if let Some(expected) = expected_sha256
      .map(str::trim)
      .filter(|s| s.len() == 64 && s.chars().all(|c| c.is_ascii_hexdigit()))
    {
      if !actual_sha.eq_ignore_ascii_case(expected) {
        let err = format!(
          "{display} 压缩包 SHA-256 校验失败（期望 {expected}，实际 {actual_sha}）；已取消安装"
        );
        emit_kernel_progress(app, "error", downloaded, downloaded, &err);
        let _ = std::fs::remove_dir_all(&tmp_dir);
        return Err(err);
      }
    } else {
      crate::observability::log_event(
        "INFO",
        "fp",
        &format!("内核更新 {name} 官方未提供 SHA-256，已记录下载文件哈希 {actual_sha}"),
      );
    }
    let result = install_kernel_archive(
      app,
      &zip_path,
      name,
      downloaded,
      upgrading,
      target_dir,
      &version_tag,
      asset_tag_opt.as_deref(),
    )
    .await;
    let _ = std::fs::remove_dir_all(&tmp_dir);
    result
  }

  fn free_port() -> Option<u16> {
    std::net::TcpListener::bind(("127.0.0.1", 0))
      .ok()
      .and_then(|l| l.local_addr().ok())
      .map(|a| a.port())
  }

  // ---------- v24（安全加固 #4）：CDP 端口归属校验，防本机无关进程抢占端口冒充 ----------
  #[repr(C)]
  struct MibTcpRowOwnerPid {
    state: u32,
    local_addr: u32,
    local_port: u32,
    remote_addr: u32,
    remote_port: u32,
    owning_pid: u32,
  }

  #[link(name = "iphlpapi")]
  extern "system" {
    fn GetExtendedTcpTable(
      p_tcp_table: *mut c_void,
      pdw_size: *mut u32,
      b_order: i32,
      ul_af: u32,
      table_class: i32,
      reserved: u32,
    ) -> u32;
  }

  /// 返回监听指定 TCP 端口（仅 127.0.0.1 回环）的进程 PID。
  fn port_listener_pid(port: u16) -> Option<u32> {
    const AF_INET: u32 = 2;
    const TCP_TABLE_OWNER_PID_LISTENER: i32 = 3;
    const ERROR_INSUFFICIENT_BUFFER: u32 = 122;
    let mut size: u32 = 0;
    unsafe {
      let rc = GetExtendedTcpTable(
        std::ptr::null_mut(),
        &mut size,
        0,
        AF_INET,
        TCP_TABLE_OWNER_PID_LISTENER,
        0,
      );
      if rc != ERROR_INSUFFICIENT_BUFFER || size == 0 {
        return None;
      }
      let mut buf = vec![0u8; size as usize];
      let rc = GetExtendedTcpTable(
        buf.as_mut_ptr() as *mut c_void,
        &mut size,
        0,
        AF_INET,
        TCP_TABLE_OWNER_PID_LISTENER,
        0,
      );
      if rc != 0 || buf.len() < 4 {
        return None;
      }
      let count = *(buf.as_ptr() as *const u32) as usize;
      let row_size = std::mem::size_of::<MibTcpRowOwnerPid>();
      let rows_ptr = buf.as_ptr().add(4) as *const MibTcpRowOwnerPid;
      let loopback = u32::from_ne_bytes([127, 0, 0, 1]);
      for i in 0..count {
        if (i + 1) * row_size + 4 > buf.len() {
          break;
        }
        let row = &*rows_ptr.add(i);
        let p_local = (((row.local_port & 0xFF) << 8) | ((row.local_port >> 8) & 0xFF)) as u16;
        if p_local == port && row.local_addr == loopback {
          return Some(row.owning_pid);
        }
      }
    }
    None
  }

  /// v27（问题 #1）：读取 fp-chromium 资料目录下的 `DevToolsActivePort` 第一行，
  /// 拿到 Chromium 159 实际监听的 CDP 端口（处理 `TCPServerSocketFactoryWithPortFallback`
  /// 在预设端口被占用时静默改用随机端口的情况）。
  fn read_devtools_active_port(fp_profile: &Path) -> Option<u16> {
    let raw = std::fs::read_to_string(fp_profile.join("DevToolsActivePort")).ok()?;
    let first = raw.lines().next()?.trim().trim_start_matches('\u{feff}');
    let port = first.parse::<u16>().ok()?;
    if port != 0 {
      Some(port)
    } else {
      None
    }
  }

  /// v27：给定启动时请求的端口与 fp-chromium 资料目录，返回 Chrome 实际监听端口。
  fn effective_cdp_port(requested_port: u16, fp_profile: &Path) -> u16 {
    if requested_port == 0 {
      return 0;
    }
    read_devtools_active_port(fp_profile).unwrap_or(requested_port)
  }

  /// v27（问题 #1）：返回指定 PID 的可执行文件完整路径。
  fn process_image_path(pid: u32) -> Option<String> {
    unsafe {
      let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
      if h.is_null() {
        return None;
      }
      let mut buf = [0u16; 1024];
      let mut len = buf.len() as u32;
      let ok = QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len);
      CloseHandle(h);
      if ok == 0 || len == 0 {
        return None;
      }
      Some(String::from_utf16_lossy(&buf[..len as usize]))
    }
  }

  #[repr(C)]
  struct UnicodeString {
    length: u16,
    maximum_length: u16,
    _pad: u32,
    buffer: *const u16,
  }

  #[link(name = "ntdll")]
  extern "system" {
    fn NtQueryInformationProcess(
      process_handle: Handle,
      process_information_class: u32,
      process_information: *mut c_void,
      process_information_length: u32,
      return_length: *mut u32,
    ) -> i32;
  }

  const PROCESS_QUERY_INFORMATION: u32 = 0x0400;
  const PROCESS_COMMAND_LINE_INFORMATION_CLASS: u32 = 60;
  const STATUS_BUFFER_TOO_SMALL: i32 = 0xC000_0023u32 as i32;

  /// v27（问题 #1）：读取指定 PID 的完整命令行（Windows 8.1+ ProcessCommandLineInformation）。
  fn process_command_line(pid: u32) -> Option<String> {
    unsafe {
      let mut h = OpenProcess(
        PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_QUERY_INFORMATION,
        0,
        pid,
      );
      if h.is_null() {
        h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
      }
      if h.is_null() {
        return None;
      }
      let mut buf = vec![0u8; 2048];
      let mut ret: u32 = 0;
      let status = NtQueryInformationProcess(
        h,
        PROCESS_COMMAND_LINE_INFORMATION_CLASS,
        buf.as_mut_ptr() as *mut c_void,
        buf.len() as u32,
        &mut ret,
      );
      if status == STATUS_BUFFER_TOO_SMALL && (ret as usize) > buf.len() {
        buf = vec![0u8; ret as usize + 64];
        let retry = NtQueryInformationProcess(
          h,
          PROCESS_COMMAND_LINE_INFORMATION_CLASS,
          buf.as_mut_ptr() as *mut c_void,
          buf.len() as u32,
          &mut ret,
        );
        if retry < 0 {
          CloseHandle(h);
          return None;
        }
      } else if status < 0 {
        CloseHandle(h);
        return None;
      }
      CloseHandle(h);
      if buf.len() < std::mem::size_of::<UnicodeString>() {
        return None;
      }
      let us = &*(buf.as_ptr() as *const UnicodeString);
      let chars = us.length as usize / 2;
      if chars == 0 || us.buffer.is_null() {
        return None;
      }
      let base = buf.as_ptr() as usize;
      let ptr = us.buffer as usize;
      let offset = ptr.checked_sub(base)?;
      if offset + us.length as usize > buf.len() {
        return None;
      }
      let slice = std::slice::from_raw_parts(buf.as_ptr().add(offset) as *const u16, chars);
      Some(String::from_utf16_lossy(slice))
    }
  }

  /// v27（问题 #1）：构建 子 PID -> 父 PID 映射（Toolhelp32 进程快照）。
  fn process_parent_map() -> HashMap<u32, u32> {
    let mut map: HashMap<u32, u32> = HashMap::new();
    unsafe {
      let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
      if snap.is_null() || snap as isize == INVALID_HANDLE_VALUE_ISIZE {
        return map;
      }
      let mut entry: ProcessEntry32W = std::mem::zeroed();
      entry.dw_size = std::mem::size_of::<ProcessEntry32W>() as u32;
      let mut has_entry = Process32FirstW(snap, &mut entry) != 0;
      while has_entry {
        map.insert(entry.th32_process_id, entry.th32_parent_process_id);
        has_entry = Process32NextW(snap, &mut entry) != 0;
      }
      CloseHandle(snap);
    }
    map
  }

  /// v27（问题 #1）：判断 listener_pid 是否属于 expected_pid 的子孙进程树。
  fn pid_belongs_to_spawn_tree(listener_pid: u32, expected_pid: u32) -> bool {
    if listener_pid == expected_pid {
      return true;
    }
    let parents = process_parent_map();
    let mut cur = listener_pid;
    for _ in 0..32 {
      let Some(&parent) = parents.get(&cur) else {
        break;
      };
      if parent == 0 || parent == cur {
        break;
      }
      if parent == expected_pid {
        return true;
      }
      cur = parent;
    }
    false
  }

  fn normalize_win_path(raw: &str) -> String {
    raw
      .trim()
      .trim_matches('"')
      .replace('/', "\\")
      .trim_end_matches('\\')
      .to_ascii_lowercase()
  }

  /// 校验端口确实由本账号的 chrome.exe 进程监听（v27 放宽）：
  /// 监听 PID 必须是 `chrome.exe`，且（PID == 本次 spawn 进程，或命令行 `--user-data-dir` 匹配本账号 fp-chromium，
  /// 或属于本次 spawn 的进程树）；不匹配一律拒绝连接。
  fn verify_cdp_owner(expected_pid: u32, port: u16, fp_profile: &Path) -> Result<(), String> {
    if port == 0 || expected_pid == 0 {
      return Err("CDP 端口或进程标识无效".to_string());
    }
    let Some(pid) = port_listener_pid(port) else {
      return Err(format!("CDP 端口 {port} 未被目标浏览器进程监听"));
    };
    let image_is_chrome = process_image_path(pid)
      .map(|p| {
        let clean = p.replace('/', "\\").to_ascii_lowercase();
        clean.ends_with("\\chrome.exe") || clean == "chrome.exe"
      })
      .unwrap_or(false);
    if pid == expected_pid {
      if process_image_path(pid).is_some() && !image_is_chrome {
        return Err(format!("CDP 端口 {port} 监听进程不是 chrome.exe"));
      }
      return Ok(());
    }
    if !image_is_chrome {
      return Err(format!(
        "CDP 端口 {port} 归属校验失败（监听 PID {pid} 不是 chrome.exe）"
      ));
    }
    let want_dir = normalize_win_path(&fp_profile.to_string_lossy());
    let cmdline_match = process_command_line(pid)
      .map(|cmd| {
        let normalized = cmd.replace('/', "\\").replace('"', "").to_ascii_lowercase();
        !want_dir.is_empty()
          && normalized.contains(&format!("--user-data-dir={want_dir}"))
      })
      .unwrap_or(false);
    if cmdline_match || pid_belongs_to_spawn_tree(pid, expected_pid) {
      return Ok(());
    }
    Err(format!(
      "CDP 端口 {port} 归属校验失败（监听 PID {pid}，期望 {expected_pid}）"
    ))
  }

  /// 只允许连接回环地址 127.0.0.1 上、且端口与目标 CDP 端口一致的 WebSocket 调试地址。
  fn is_loopback_cdp_ws_url(ws_url: &str, port: u16) -> bool {
    url::Url::parse(ws_url).ok().is_some_and(|u| {
      u.scheme() == "ws" && u.host_str() == Some("127.0.0.1") && u.port() == Some(port)
    })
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
    best_area: i64,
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
    if class != "Chrome_WidgetWin_1" {
      return 1;
    }
    // v19：不再要求 IsWindowVisible——窗口在 EVENT_OBJECT_SHOW 时已被钩子隐藏，仍必须能被找到；
    // 按面积取最大的顶层 Chrome_WidgetWin_1（即主浏览器窗口，忽略 0x0 的辅助窗口）。
    let mut rc = Rect {
      left: 0,
      top: 0,
      right: 0,
      bottom: 0,
    };
    if GetWindowRect(hwnd, &mut rc) == 0 {
      return 1;
    }
    let w = rc.right - rc.left;
    let h = rc.bottom - rc.top;
    if w < 120 || h < 80 {
      return 1;
    }
    let area = (w as i64) * (h as i64);
    if area > data.best_area {
      data.best_area = area;
      data.hwnd = hwnd as isize;
    }
    1
  }

  fn find_chrome_window(pid: u32) -> isize {
    let mut data = FindWindowData {
      pid,
      hwnd: 0,
      best_area: 0,
    };
    unsafe {
      EnumWindows(
        Some(enum_windows_proc),
        (&mut data as *mut FindWindowData) as isize,
      );
    }
    data.hwnd
  }

  /// 贴靠状态下的 DWM 属性：禁用 Win11 圆角、保证非客户区渲染开启、去掉窗口细边，
  /// 让外调 fingerprint-chromium 看起来就是主窗口内嵌的纯网页区域（四周无阴影、无圆角、无黑边）。
  /// v32.2（Win11 实测）：**不再设 DWMWA_NCRENDERING_POLICY = DWMNCRP_DISABLED**。
  /// Windows 11 上关了 DWM 非客户区渲染后，DWM 会把贴靠窗口整窗（含被 SetWindowRgn 裁掉的
  /// 88px 浏览器标签栏/地址栏白条）当作一整块合成，导致裁剪区“看似设置成功（GetWindowRgnBox
  /// 一致）却不生效”：白条盖住顶栏/分屏格头，并抢走顶栏与分格头的鼠标，拖不动也拉不动。
  /// WS_POPUP 本来就没有系统边框，保持默认非客户区渲染即可（显式写回 ENABLED 覆盖旧值）。
  fn apply_dwm_docked(hwnd: Hwnd) {
    unsafe {
      let corner: i32 = DWMWCP_DONOTROUND;
      let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_WINDOW_CORNER_PREFERENCE,
        &corner as *const i32 as *const c_void,
        std::mem::size_of::<i32>() as u32,
      );
      let nc_policy: i32 = DWMNCRP_ENABLED;
      let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_NCRENDERING_POLICY,
        &nc_policy as *const i32 as *const c_void,
        std::mem::size_of::<i32>() as u32,
      );
      let border: u32 = DWMWA_COLOR_NONE;
      let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_BORDER_COLOR,
        &border as *const u32 as *const c_void,
        std::mem::size_of::<u32>() as u32,
      );
    }
  }

  /// v32.2：无条件重设贴靠裁剪区（即使 GetWindowRgnBox 看起来已一致）——
  /// 用来打穿 Windows 11 上「区域已登记但 DWM 没按它合成」的假匹配，bRedraw=0 不引发闪烁。
  fn reapply_dock_region_force(hwnd: Hwnd, crop: DockCrop, rw: i32, rh: i32) {
    let trim = dock_right_bottom_trim(hwnd);
    let (l, t, r, b) = dock_region_bounds(crop, rw, rh, trim);
    unsafe {
      let rgn = CreateRectRgn(l, t, r, b);
      if rgn.is_null() {
        return;
      }
      let ok = SetWindowRgn(hwnd, rgn, 0) != 0;
      if !ok {
        let _ = DeleteObject(rgn);
      }
    }
  }

  /// v32.2：找到 Chrome 网页内容子窗口（Chrome_RenderWidgetHostHWND，面积最大者）的句柄。
  fn find_chrome_content_hwnd(hwnd: Hwnd) -> isize {
    let mut data = ChildFindData {
      hwnd: 0,
      best_area: 0,
    };
    unsafe {
      EnumChildWindows(
        hwnd,
        Some(enum_chrome_content_proc),
        (&mut data as *mut ChildFindData) as isize,
      );
    }
    data.hwnd
  }

  /// v32.2：网页内容子窗口左上角的屏幕物理坐标（用于把实际内容与目标 hole 做误差校正）。
  fn chrome_content_screen_origin(hwnd: Hwnd) -> Option<(i32, i32)> {
    let child = find_chrome_content_hwnd(hwnd);
    if child == 0 {
      return None;
    }
    let mut rc = Rect {
      left: 0,
      top: 0,
      right: 0,
      bottom: 0,
    };
    unsafe {
      if GetWindowRect(child as Hwnd, &mut rc) == 0 {
        return None;
      }
    }
    Some((rc.left, rc.top))
  }

  // ---------- v32.2：主窗口原生拖动 / 四边缩放（自实现，绕开 tao 的 dragging 门闸） ----------
  // tao 0.37 的 drag_window / drag_resize_window 共用一个 window_state.dragging 标志：置 true 后只有在
  // 收到 WM_EXITSIZEMOVE 时才清零；只要某一次快速点击/卡顿/分屏格 pointer capture 导致松手早于模态循环
  // 开始，拖动或缩放循环压根没进（也就没有 WM_EXITSIZEMOVE），标志永远卡在 true，之后所有拖动/缩放
  // 都被静默忽略（“有用一会就没用了”）。而且 tao 传给 WM_NCLBUTTONDOWN 的 lParam 是栈变量地址而不是
  // MAKELPARAM(x, y)。这里直接自投递 WM_NCLBUTTONDOWN，不经过 tao 的标志位。
  const WM_NCLBUTTONDOWN: u32 = 0x00A1;
  const HTCAPTION: usize = 2;
  const HTLEFT: usize = 10;
  const HTRIGHT: usize = 11;
  const HTTOP: usize = 12;
  const HTTOPLEFT: usize = 13;
  const HTTOPRIGHT: usize = 14;
  const HTBOTTOM: usize = 15;
  const HTBOTTOMLEFT: usize = 16;
  const HTBOTTOMRIGHT: usize = 17;

  fn os_begin_window_nclbuttondown(hwnd: isize, hit: usize) -> Result<(), String> {
    if hwnd == 0 {
      return Err("主窗口句柄无效".to_string());
    }
    unsafe {
      // 只在左键仍按住时投递：若松手早于消息处理，模态循环会等下一次松手而“粘”在鼠标上。
      if (GetAsyncKeyState(0x01) as u16 & 0x8000) == 0 {
        return Ok(());
      }
      let mut pt = Point { x: 0, y: 0 };
      let got = GetCursorPos(&mut pt) != 0;
      let lparam = if got {
        (((pt.y as u16 as usize) << 16) | (pt.x as u16 as usize)) as isize
      } else {
        0
      };
      let _ = ReleaseCapture();
      let ok = PostMessageW(hwnd as Hwnd, WM_NCLBUTTONDOWN, hit, lparam) != 0;
      if ok {
        Ok(())
      } else {
        Err("投递原生拖动/缩放消息失败".to_string())
      }
    }
  }

  /// v32.2：拖动主窗口（系统原生移动循环，0 延迟跟手、拖拽跟随子类回调照常工作）。
  /// v32.3：必须由 Win32 UI 主线程调用（ReleaseCapture 是线程局部的；tokio 工作线程上调用是 NO-OP，
  /// WebView2 仍握鼠标捕获，拖动永远无效）。lib.rs 的 window_control 已改走 app.run_on_main_thread。
  pub fn os_begin_window_move(hwnd: isize) -> Result<(), String> {
    os_begin_window_nclbuttondown(hwnd, HTCAPTION)
  }

  /// v32.2/v32.3：四边/四角缩放（旧入口，保留兼容）。
  pub fn os_begin_window_resize(hwnd: isize, dir: &str) -> Result<(), String> {
    os_resize_begin(hwnd, dir)
  }

  // ---------- v32.3：无边框主窗口自定义四边/四角缩放 ----------
  // tao 在 Windows 上建无边框窗口时剥掉了 WS_CAPTION | WS_THICKFRAME，而 Win10/11 对没有
  // WS_THICKFRAME 的窗口会直接忽略 WM_NCLBUTTONDOWN(HTLEFT..HTBOTTOMRIGHT) 的系统缩放请求
  // （“箭头出来了但拖不动”）。为不改窗口样式/不破坏无边框圆角外观，这里改为按鼠标位移直接
  // SetWindowPos：按住边缘 → 记下窗口矩形与起始光标；每次 mousemove → 按光标位移重算四条边
  // （对边锚定、最小 480×400 逻辑尺寸，与主窗口 min_inner_size 一致）；松手 → 结束。SetWindowPos 可跨线程调用，无需主线程模态循环。
  #[derive(Clone)]
  struct ResizeDragState {
    hwnd: isize,
    dir: String,
    start_x: i32,
    start_y: i32,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    min_w: i32,
    min_h: i32,
  }

  static RESIZE_DRAG: OnceLock<Mutex<Option<ResizeDragState>>> = OnceLock::new();

  fn resize_drag_slot() -> &'static Mutex<Option<ResizeDragState>> {
    RESIZE_DRAG.get_or_init(|| Mutex::new(None))
  }

  pub fn os_resize_begin(hwnd: isize, dir: &str) -> Result<(), String> {
    if hwnd == 0 {
      return Err("主窗口句柄无效".to_string());
    }
    let dir_clean = dir.trim().to_ascii_lowercase();
    if !matches!(dir_clean.as_str(), "n" | "s" | "e" | "w" | "ne" | "nw" | "se" | "sw") {
      return Ok(());
    }
    unsafe {
      // 最大化状态下不启动缩放（否则会把最大化矩形当基准改坏）。
      if IsZoomed(hwnd as Hwnd) != 0 {
        return Ok(());
      }
      let mut rc = Rect {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
      };
      if GetWindowRect(hwnd as Hwnd, &mut rc) == 0 {
        return Err("读取主窗口位置失败".to_string());
      }
      let mut pt = Point { x: 0, y: 0 };
      let _ = GetCursorPos(&mut pt);
      let dpi = GetDpiForWindow(hwnd as Hwnd).max(96) as f64 / 96.0;
      // v35.1：最小尺寸与主窗口 min_inner_size 同步放宽到 480×400 逻辑 px（Win11 分屏格子能严丝合缝）。
      let min_w = (480.0 * dpi).round().max(320.0) as i32;
      let min_h = (400.0 * dpi).round().max(240.0) as i32;
      if let Ok(mut slot) = resize_drag_slot().lock() {
        *slot = Some(ResizeDragState {
          hwnd,
          dir: dir_clean,
          start_x: pt.x,
          start_y: pt.y,
          left: rc.left,
          top: rc.top,
          right: rc.right,
          bottom: rc.bottom,
          min_w,
          min_h,
        });
      }
    }
    Ok(())
  }

  pub fn os_resize_step() -> Result<(), String> {
    let snap = match resize_drag_slot().lock() {
      Ok(guard) => guard.clone(),
      Err(_) => None,
    };
    let Some(s) = snap else {
      return Ok(());
    };
    if s.hwnd == 0 {
      return Ok(());
    }
    unsafe {
      if IsWindow(s.hwnd as Hwnd) == 0 {
        return Ok(());
      }
      let mut pt = Point { x: 0, y: 0 };
      if GetCursorPos(&mut pt) == 0 {
        return Ok(());
      }
      let dx = pt.x - s.start_x;
      let dy = pt.y - s.start_y;
      let mut l = s.left;
      let mut t = s.top;
      let mut r = s.right;
      let mut b = s.bottom;
      if s.dir.contains('w') {
        l = (s.left + dx).min(s.right - s.min_w);
      }
      if s.dir.contains('e') {
        r = (s.right + dx).max(s.left + s.min_w);
      }
      if s.dir.contains('n') {
        t = (s.top + dy).min(s.bottom - s.min_h);
      }
      if s.dir.contains('s') {
        b = (s.bottom + dy).max(s.top + s.min_h);
      }
      let w = (r - l).max(s.min_w);
      let h = (b - t).max(s.min_h);
      SetWindowPos(
        s.hwnd as Hwnd,
        std::ptr::null_mut(),
        l,
        t,
        w,
        h,
        SWP_NOZORDER | SWP_NOACTIVATE,
      );
    }
    Ok(())
  }

  pub fn os_resize_end() -> Result<(), String> {
    if let Ok(mut slot) = resize_drag_slot().lock() {
      *slot = None;
    }
    Ok(())
  }

  /// v32.3 路线B：「打开 / 置顶浏览器窗口」——把已在运行的独立原生 Chrome 窗口带到前台；
  /// 最小化时先 SW_RESTORE；用 AttachThreadInput 绕过 Windows 前台锁定（成功率高）。
  /// 找不到窗口（刚拉起还没出窗 / 已退出）返回 false。
  pub fn focus_account_window(uuid: &str) -> bool {
    let clean = uuid.trim();
    if clean.is_empty() {
      return false;
    }
    let mut st = lock_state();
    let Some(inst) = st.accounts.get_mut(clean) else {
      return false;
    };
    let mut hwnd = inst.hwnd;
    if hwnd == 0 || unsafe { IsWindow(hwnd as Hwnd) } == 0 {
      hwnd = find_chrome_window(inst.pid);
      if hwnd != 0 {
        inst.hwnd = hwnd;
      }
    }
    if hwnd == 0 {
      return false;
    }
    unsafe {
      if IsIconic(hwnd as Hwnd) != 0 {
        ShowWindow(hwnd as Hwnd, SW_RESTORE);
      } else {
        ShowWindow(hwnd as Hwnd, SW_SHOW);
      }
      let fg = GetForegroundWindow();
      let fg_tid = if fg.is_null() {
        0
      } else {
        GetWindowThreadProcessId(fg, std::ptr::null_mut())
      };
      let cur_tid = GetCurrentThreadId();
      let attached =
        fg_tid != 0 && fg_tid != cur_tid && AttachThreadInput(cur_tid, fg_tid, 1) != 0;
      let _ = BringWindowToTop(hwnd as Hwnd);
      let _ = SetForegroundWindow(hwnd as Hwnd);
      if attached {
        let _ = AttachThreadInput(cur_tid, fg_tid, 0);
      }
    }
    true
  }

  /// 恢复 DWM 默认属性（Win11 圆角、普通阴影渲染、默认窗口边）。
  fn restore_dwm_defaults(hwnd: Hwnd) {
    unsafe {
      let corner: i32 = DWMWCP_DEFAULT;
      let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_WINDOW_CORNER_PREFERENCE,
        &corner as *const i32 as *const c_void,
        std::mem::size_of::<i32>() as u32,
      );
      let nc_policy: i32 = DWMNCRP_ENABLED;
      let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_NCRENDERING_POLICY,
        &nc_policy as *const i32 as *const c_void,
        std::mem::size_of::<i32>() as u32,
      );
      let border: u32 = DWMWA_COLOR_DEFAULT;
      let _ = DwmSetWindowAttribute(
        hwnd,
        DWMWA_BORDER_COLOR,
        &border as *const u32 as *const c_void,
        std::mem::size_of::<u32>() as u32,
      );
    }
  }

  /// 主窗口客户区原点（屏幕物理像素）与主窗口 DPI。
  fn main_client_origin_and_dpi(main: Hwnd) -> (i32, i32, u32) {
    unsafe {
      let mut pt = Point { x: 0, y: 0 };
      if ClientToScreen(main, &mut pt) == 0 {
        pt.x = 0;
        pt.y = 0;
      }
      let dpi = GetDpiForWindow(main);
      let dpi = if dpi == 0 { 96 } else { dpi };
      (pt.x, pt.y, dpi)
    }
  }

  /// v18：贴靠裁剪的备用值（只有找不到 Chrome 内容子窗口时才用）。
  /// fingerprint-chromium 以「普通窗口」启动（顶部是标签栏 + 地址栏，约 88 逻辑 px），
  /// 贴靠时剥成 WS_POPUP 后不再有系统外框/隐形边框，所以左右下偏移为 0。
  /// 平时裁剪偏移都来自 Chrome 网页内容子窗口 Chrome_RenderWidgetHostHWND 的实测矩形，
  /// 这里只按 100% / 125% / 150% 缩放估算一个兜底值，找到子窗口后会立即切换成实测 crop。
  fn dock_fallback_crop(dpi: u32) -> DockCrop {
    let scale = (dpi.max(96) as f64) / 96.0;
    let top = (88.0 * scale).round().max(1.0) as i32;
    DockCrop {
      l: 0,
      t: top,
      r: 0,
      b: 0,
    }
  }

  /// 新拉起的 Chrome 普通窗口（尚未剥成 WS_POPUP）外框四周约有 8 逻辑 px 隐形边框，
  /// 仅用于估算初始摆放位置提示，让首次拉起时网页内容尽量贴近 hole。
  fn launch_hint_crop(dpi: u32) -> DockCrop {
    let scale = (dpi.max(96) as f64) / 96.0;
    let mut c = dock_fallback_crop(dpi);
    let inset = (8.0 * scale).round().max(1.0) as i32;
    c.l = inset;
    c.r = inset;
    c.b = inset;
    c
  }

  /// 贴靠裁剪偏移：Chrome 网页内容子窗口（Chrome_RenderWidgetHostHWND）相对窗口外框的四边距离。
  /// 用子窗口实测而不是写死数值：无论 Chrome 版本/DPI/缩放/工具栏高度怎么变，
  /// 裁出来的可见区域永远恰好等于网页内容本身，进而对齐到 `.wx-split-hole`。
  #[derive(Clone, Copy, PartialEq, Eq)]
  struct DockCrop {
    l: i32,
    t: i32,
    r: i32,
    b: i32,
  }

  struct ChildFindData {
    hwnd: isize,
    best_area: i64,
  }

  unsafe extern "system" fn enum_chrome_content_proc(hwnd: Hwnd, lparam: isize) -> Bool {
    let data = &mut *(lparam as *mut ChildFindData);
    // v19：浏览器主窗口在贴靠完成前保持隐藏，IsWindowVisible 对子窗口会返回 0；
    // 这里只检查内容子窗口自身的 WS_VISIBLE 位，隐藏状态下也能实测内容区偏移。
    if (GetWindowLongPtrW(hwnd, GWL_STYLE) & WS_VISIBLE) == 0 {
      return 1;
    }
    let mut buf = [0u16; 96];
    let n = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
    if n <= 0 {
      return 1;
    }
    let class = String::from_utf16_lossy(&buf[..n as usize]);
    if class != "Chrome_RenderWidgetHostHWND" {
      return 1;
    }
    let mut rc = Rect {
      left: 0,
      top: 0,
      right: 0,
      bottom: 0,
    };
    if GetWindowRect(hwnd, &mut rc) == 0 {
      return 1;
    }
    let area = ((rc.right - rc.left) as i64) * ((rc.bottom - rc.top) as i64);
    if area > data.best_area {
      data.best_area = area;
      data.hwnd = hwnd as isize;
    }
    1
  }

  /// 实测 Chrome 窗口内网页内容区相对窗口外框的四边偏移 (left, top, right, bottom)。
  fn measure_chrome_content_crop(hwnd: Hwnd) -> Option<DockCrop> {
    let mut data = ChildFindData {
      hwnd: 0,
      best_area: 0,
    };
    unsafe {
      EnumChildWindows(
        hwnd,
        Some(enum_chrome_content_proc),
        (&mut data as *mut ChildFindData) as isize,
      );
      if data.hwnd == 0 {
        return None;
      }
      let mut prc = Rect {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
      };
      let mut crc = Rect {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
      };
      if GetWindowRect(hwnd, &mut prc) == 0
        || GetWindowRect(data.hwnd as Hwnd, &mut crc) == 0
      {
        return None;
      }
      let pw = (prc.right - prc.left).max(1);
      let ph = (prc.bottom - prc.top).max(1);
      let l = (crc.left - prc.left).max(0);
      let t = (crc.top - prc.top).max(0);
      let r = (prc.right - crc.right).max(0);
      let b = (prc.bottom - crc.bottom).max(0);
      if l >= pw || t >= ph || (pw - l - r) <= 1 || (ph - t - b) <= 1 {
        return None;
      }
      Some(DockCrop { l, t, r, b })
    }
  }

  /// 贴靠后的窗口目标外框：让网页内容区（子窗口）的外接矩形恰好落在 hole (ox+rx, oy+ry, rw, rh) 上。
  fn dock_target_for(
    ox: i32,
    oy: i32,
    hole: (i32, i32, i32, i32),
    crop: DockCrop,
  ) -> (i32, i32, i32, i32) {
    let (rx, ry, rw, rh) = hole;
    (
      ox + rx - crop.l,
      oy + ry - crop.t,
      rw + crop.l + crop.r,
      rh + crop.t + crop.b,
    )
  }

  /// 当前 chrome.exe 窗口外框是否满足期望：左上角严格一致，且宽高不小于所需（允许 Chromium 自行增大）。
  fn window_outer_rect_ok(hwnd: Hwnd, target: (i32, i32, i32, i32)) -> bool {
    unsafe {
      let mut rc = Rect {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
      };
      if GetWindowRect(hwnd, &mut rc) == 0 {
        return false;
      }
      rc.left == target.0
        && rc.top == target.1
        && (rc.right - rc.left) >= target.2
        && (rc.bottom - rc.top) >= target.3
    }
  }

  /// v22：贴靠裁剪区右侧/底部再内缩的逻辑像素（按窗口 DPI 换算为物理像素）。
  /// 真机 2/4 分屏实测每格右侧与底部多出约 1~2px 深色细线（Chrome 内容子窗口右/下边缘外露），
  /// 只裁右侧与底部、左侧与顶部保持 0 内缩，绝不裁到左侧/顶部内容，也不动滚动条主体。
  const DOCK_RIGHT_BOTTOM_TRIM_LOGICAL: f64 = 2.0;

  /// 当前窗口 DPI 下右/下边缘需要内缩的物理像素（至少 1px）。
  fn dock_right_bottom_trim(hwnd: Hwnd) -> i32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let dpi = if dpi == 0 { 96 } else { dpi };
    ((DOCK_RIGHT_BOTTOM_TRIM_LOGICAL * dpi as f64) / 96.0)
      .round()
      .max(1.0) as i32
  }

  /// v22：贴靠裁剪区唯一整数坐标公式——apply_dock_region（SetWindowRgn）与 window_region_matches
  /// （GetWindowRgnBox 比对）必须共同调用本函数，保证两者算出的 (left, top, right, bottom) 逐像素完全一致，
  /// 绝不可能因差 1px 导致每 33ms/90ms 反复重套 SetWindowRgn 或鬼畜闪烁。
  fn dock_region_bounds(crop: DockCrop, hole_w: i32, hole_h: i32, trim: i32) -> (i32, i32, i32, i32) {
    let left = crop.l;
    let top = crop.t;
    let right = (left + hole_w - trim).max(left + 1);
    let bottom = (top + hole_h - trim).max(top + 1);
    (left, top, right, bottom)
  }

  /// 当前窗口区域是否正好是期望的 (l, t) ~ (l + hole_w - trim, t + hole_h - trim)。
  /// v14：改用 GetWindowRgnBox 直接读取（不创建/释放 GDI 对象），每帧开销极低。
  /// 返回值：0 = ERROR，1 = NULLREGION（窗口没有裁剪区域 = 整窗可见），2 = 单矩形，3 = 复杂区域。
  fn window_region_matches(hwnd: Hwnd, crop: DockCrop, hole_w: i32, hole_h: i32) -> bool {
    let trim = dock_right_bottom_trim(hwnd);
    let (l, t, r, b) = dock_region_bounds(crop, hole_w, hole_h, trim);
    unsafe {
      let mut rc = Rect {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
      };
      let kind = GetWindowRgnBox(hwnd, &mut rc);
      // 我们永远设置的是单个矩形（返回 SIMPLEREGION=2）；无区域/失败（≤ 1）时直接判不匹配。
      (kind == 2 || kind == 3) && rc.left == l && rc.top == t && rc.right == r && rc.bottom == b
    }
  }

  /// 给 chrome.exe 窗口套上贴靠裁剪区域：仅保留网页内容所在的 (l, t) ~ (l+rw-trim, t+rh-trim)，
  /// 被裁掉的标签栏/地址栏/工具栏/标题栏与四周描边既不可见也不可点（鼠标事件穿透），
  /// 彻底杜绝单独拖动；Chromium 最小宽度撑出 hole 的右/下溢出也一并裁掉。
  /// v22：右侧/底部再内缩 trim 物理像素，干净裁掉内容窗口右/下边缘外露的 1~2px 黑线；
  /// 若当前区域已与目标区域完全一致则直接返回，不重复 SetWindowRgn(bRedraw=1) 造成闪烁。
  fn apply_dock_region(hwnd: Hwnd, crop: DockCrop, rw: i32, rh: i32) -> bool {
    if window_region_matches(hwnd, crop, rw, rh) {
      return true;
    }
    let trim = dock_right_bottom_trim(hwnd);
    let (l, t, r, b) = dock_region_bounds(crop, rw, rh, trim);
    unsafe {
      let rgn = CreateRectRgn(l, t, r, b);
      if rgn.is_null() {
        return false;
      }
      let ok = SetWindowRgn(hwnd, rgn, 1) != 0;
      if !ok {
        // SetWindowRgn 失败时系统不接管 region，需要自行释放。
        let _ = DeleteObject(rgn);
      }
      ok
    }
  }

  /// 确保窗口区域等于期望裁剪区；返回 true 表示本次重新设置了区域。
  fn ensure_dock_region(hwnd: Hwnd, crop: DockCrop, rw: i32, rh: i32) -> bool {
    if window_region_matches(hwnd, crop, rw, rh) {
      return false;
    }
    apply_dock_region(hwnd, crop, rw, rh)
  }

  /// 清除贴靠裁剪区域（恢复完整窗口区域，用于「弹出大窗」）。
  fn clear_dock_region(hwnd: Hwnd) {
    unsafe {
      let _ = SetWindowRgn(hwnd, std::ptr::null_mut(), 1);
    }
  }

  // ---------- 主窗口拖动 0 延迟跟随 ----------

  /// 主窗口客户区内某个贴靠中 chrome.exe 的缓存矩形（相对于主窗口客户区左上角的物理像素）。
  /// 由 33ms 轮询线程不断更新；主窗口子类化过程函数在每个窗口消息同步读取，不重锁共享状态锁。
  #[derive(Clone, Copy)]
  struct DockTarget {
    hwnd: isize,
    rx: i32,
    ry: i32,
    crop: DockCrop,
    /// v17：实际提交给 SetWindowPos 的外框宽高（= hole + 四边裁剪偏移，与轮询线程完全一致）。
    ww: i32,
    hh: i32,
  }

  static DOCK_TARGETS: OnceLock<Mutex<Vec<DockTarget>>> = OnceLock::new();
  static MAIN_SUBCLASS_HWND: std::sync::atomic::AtomicIsize =
    std::sync::atomic::AtomicIsize::new(0);
  /// v35.2（W1）：SetWindowSubclass 失败计数（0 表示本轮无失败；仅首次失败打日志，后续由低频补挂自动重试）。
  static CHILD_SUBCLASS_FAIL_COUNT: std::sync::atomic::AtomicU32 =
    std::sync::atomic::AtomicU32::new(0);
  /// v35.2：上一次低频补挂 EnumChildWindows 的 now_ms 时间戳。
  static CHILD_SUBCLASS_SWEEP_LAST_MS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);
  /// v35.2（W2）：前端 UI 缩放百分比（80–125，默认 100），用于把命中测试坐标按 dpi * zoom 换算成 CSS 像素。
  static HITTEST_UI_ZOOM_PERCENT: std::sync::atomic::AtomicU16 =
    std::sync::atomic::AtomicU16::new(100);
  /// v14：防止主窗口子类回调重入（拖动/缩放/层级消息里再次触发自身）。
  static DOCK_SYNC_ACTIVE: AtomicBool = AtomicBool::new(false);
  /// v17：尺寸拖拽防重影。
  /// - SIZE_DRAG_ACTIVE：主窗口正在拖边缘改大小（收到 WM_SIZING 起，到 WM_EXITSIZEMOVE 止）；
  ///   期间前端 WebView2 还没重新排版报告新 hole 坐标，贴靠 Chrome 窗口已先隐藏，不再跟旧裁剪叠画；
  /// - RESIZE_RESYNC_AT_MS / RESIZE_HIDE_LAYOUT_GEN：松手后等待「新 hole 坐标到达」或
  ///   最多等 120ms 的宽限时间，随后按新坐标一次性重算裁剪并无闪恢复。
  static SIZE_DRAG_ACTIVE: AtomicBool = AtomicBool::new(false);
  static RESIZE_RESYNC_AT_MS: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);
  static RESIZE_HIDE_LAYOUT_GEN: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);
  /// v17：布局代数原子镜像（set_split_layout 每次几何真正变化 +1）。
  static LAYOUT_GEN_ATOMIC: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);
  static PROCESS_START: OnceLock<Instant> = OnceLock::new();

  fn now_ms() -> u64 {
    PROCESS_START
      .get_or_init(Instant::now)
      .elapsed()
      .as_millis() as u64
  }

  fn dock_targets() -> &'static Mutex<Vec<DockTarget>> {
    DOCK_TARGETS.get_or_init(|| Mutex::new(Vec::new()))
  }

  /// v17：立即隐藏所有已贴靠的 Chrome 窗口（进入尺寸拖拽的第一帧调用，不等 33ms 轮询）。
  fn hide_docked_targets_now() {
    if let Ok(targets) = dock_targets().try_lock() {
      unsafe {
        for t in targets.iter() {
          if t.hwnd != 0 && IsWindow(t.hwnd as Hwnd) != 0 {
            ShowWindow(t.hwnd as Hwnd, SW_HIDE);
          }
        }
      }
    }
  }

  /// 用缓存的贴靠矩形立刻同步所有贴靠中的 chrome.exe 窗口位置。
  /// 在主窗口收到 WM_MOVE/WM_MOVING/WM_WINDOWPOSCHANGING/WM_WINDOWPOSCHANGED 的同一条消息里同步调用
  /// SetWindowPos，纯移动（拖动）时零延迟跟手，不等待 33ms 轮询。
  /// v17：纯拖动保持 0 延迟；尺寸拖拽期间（SIZE_DRAG_ACTIVE）不跟、已隐藏，避免旧裁剪叠画重影。
  fn sync_docked_targets_now(main: Hwnd) {
    // v35.1：每次几何同步顺便给新创建的 WebView2 子窗口补挂「最大化按钮命中透传」子类（幂等、开销极小）。
    install_child_subclasses(main as isize);
    if SIZE_DRAG_ACTIVE.load(Ordering::SeqCst) {
      return;
    }
    if DOCK_SYNC_ACTIVE.swap(true, Ordering::SeqCst) {
      return;
    }
    let targets = match dock_targets().try_lock() {
      Ok(t) => t,
      Err(_) => {
        DOCK_SYNC_ACTIVE.store(false, Ordering::SeqCst);
        return;
      }
    };
    if targets.is_empty() {
      DOCK_SYNC_ACTIVE.store(false, Ordering::SeqCst);
      return;
    }
    unsafe {
      let mut pt = Point { x: 0, y: 0 };
      if ClientToScreen(main, &mut pt) == 0 {
        DOCK_SYNC_ACTIVE.store(false, Ordering::SeqCst);
        return;
      }
      for t in targets.iter() {
        if t.hwnd == 0 || IsWindow(t.hwnd as Hwnd) == 0 {
          continue;
        }
        let x = pt.x + t.rx - t.crop.l;
        let y = pt.y + t.ry - t.crop.t;
        if window_outer_rect_ok(t.hwnd as Hwnd, (x, y, t.ww, t.hh)) {
          continue;
        }
        SetWindowPos(
          t.hwnd as Hwnd,
          std::ptr::null_mut(),
          x,
          y,
          t.ww,
          t.hh,
          SWP_NOACTIVATE | SWP_NOZORDER,
        );
        // 位置变化后补一次裁剪区域：防止 Chromium 在处理移动/改尺寸消息时把窗口区域清掉。
        let _ = ensure_dock_region(
          t.hwnd as Hwnd,
          t.crop,
          t.ww - t.crop.l - t.crop.r,
          t.hh - t.crop.t - t.crop.b,
        );
      }
    }
    drop(targets);
    DOCK_SYNC_ACTIVE.store(false, Ordering::SeqCst);
  }

  unsafe extern "system" fn fp_main_subclass_proc(
    hwnd: Hwnd,
    msg: u32,
    wparam: usize,
    lparam: isize,
    _u_id_subclass: usize,
    _dw_ref_data: usize,
  ) -> isize {
    match msg {
      WM_SIZING => {
        // v17：进入「拖边缘改大小」。Chrome 贴靠窗口立即隐藏，等松手并拿到新坐标后再一次性无闪恢复。
        if !SIZE_DRAG_ACTIVE.swap(true, Ordering::SeqCst) {
          RESIZE_RESYNC_AT_MS.store(0, Ordering::SeqCst);
          hide_docked_targets_now();
        }
      }
      WM_ENTERSIZEMOVE => {
        // 可能是拖动也可能是缩放；真正的缩放由 WM_SIZING 识别（缩放时两者都会来）。
      }
      WM_EXITSIZEMOVE => {
        if SIZE_DRAG_ACTIVE.swap(false, Ordering::SeqCst) {
          RESIZE_HIDE_LAYOUT_GEN.store(LAYOUT_GEN_ATOMIC.load(Ordering::SeqCst), Ordering::SeqCst);
          RESIZE_RESYNC_AT_MS.store(now_ms() + 120, Ordering::SeqCst);
        } else {
          sync_docked_targets_now(hwnd);
        }
      }
      WM_MOVE | WM_MOVING | WM_WINDOWPOSCHANGING | WM_WINDOWPOSCHANGED => {
        if !SIZE_DRAG_ACTIVE.load(Ordering::SeqCst) {
          sync_docked_targets_now(hwnd);
        }
      }
      WM_SIZE => {
        if !SIZE_DRAG_ACTIVE.load(Ordering::SeqCst) {
          sync_docked_targets_now(hwnd);
        }
        // v35.1：窗口大小变化时 WebView2 可能重建子窗口，补挂子类。
        install_child_subclasses(hwnd as isize);
      }
      // v35.1：子窗口创建/销毁通知 —— 新出现的 WebView2 子窗口立即补挂「最大化按钮命中透传」子类。
      // v35.2（W1）：只处理 WM_CREATE / WM_DESTROY（LOWORD(wParam)），过滤鼠标按下等高频通知，
      // 不再每次点击都做一次全树 EnumChildWindows。
      WM_PARENTNOTIFY => {
        let notify_event = (wparam & 0xFFFF) as u32;
        if notify_event == WM_CREATE_NOTIFY || notify_event == WM_DESTROY_NOTIFY {
          install_child_subclasses(hwnd as isize);
        }
      }
      // v33.0：鼠标悬停右上角「□」最大化按钮时返回 HTMAXBUTTON(9) —— Win11 原生弹出 Snap Layouts 分屏布局框。
      0x0084 /* WM_NCHITTEST */ => {
        let x = (lparam & 0xFFFF) as i16 as i32;
        let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
        if max_button_hit_test(hwnd, x, y) {
          return 9;
        }
      }
      // HTMAXBUTTON 的点击/抬起由本子类自己处理：单击切换最大化 / 还原，抬起/双击吞掉返回 0。
      0x00A1 /* WM_NCLBUTTONDOWN */ if wparam == 9 => {
        toggle_main_maximize(hwnd);
        return 0;
      }
      0x00A2 /* WM_NCLBUTTONUP */ | 0x00A3 /* WM_NCLBUTTONDBLCLK */ if wparam == 9 => {
        return 0;
      }
      // v39.2：系统原生非客户区双击（DefWindowProc 会按标题栏双击处理 → 最大化 / 还原）一律吞掉。
      // 双击最大化/还原只由前端在顶栏空白区双击（mousedown detail===2 → toggle_maximize）触发，
      // 保证右屏聊天正文、弹窗、侧栏正文等区域双击选单词时绝不会缩放/最大化窗口。
      0x00A3 /* WM_NCLBUTTONDBLCLK */ => {
        return 0;
      }
      _ => {}
    }
    DefSubclassProc(hwnd, msg, wparam, lparam)
  }

  /// v35.1：给 main_hwnd 下所有子窗口补挂轻量子类（Chrome_WidgetWin_0 / Chrome_WidgetWin_1 /
  /// Chrome_RenderWidgetHostHWND 等 WebView2 子窗口）。可反复调用：SetWindowSubclass 对同一
  /// (proc, id) 幂等（只刷新 dwRefData），不会重复链式挂接。
  fn install_child_subclasses(main_hwnd: isize) {
    if main_hwnd == 0 {
      return;
    }
    unsafe {
      let main = main_hwnd as Hwnd;
      if IsWindow(main) == 0 {
        return;
      }
      EnumChildWindows(main, Some(fp_child_maxhit_enum_proc), main_hwnd);
    }
  }

  /// v35.2（W1）：轮询线程低频节流补挂——WebView2 的深层后代（Chrome_WidgetWin_0/1 →
  /// Chrome_RenderWidgetHostHWND）可能晚于主窗口/直接子窗口创建，靠主窗口 WM_PARENTNOTIFY 收不到；
  /// 每 1 秒最多枚举一次整棵子窗口树，把新出现的深层窗口补挂上命中透传子类。
  fn maybe_install_child_subclasses_throttled(main_hwnd: isize) {
    if main_hwnd == 0 {
      return;
    }
    let now = now_ms();
    let last = CHILD_SUBCLASS_SWEEP_LAST_MS.load(Ordering::SeqCst);
    if now.saturating_sub(last) < CHILD_SUBCLASS_SWEEP_INTERVAL_MS {
      return;
    }
    CHILD_SUBCLASS_SWEEP_LAST_MS.store(now, Ordering::SeqCst);
    install_child_subclasses(main_hwnd);
  }

  unsafe extern "system" fn fp_child_maxhit_enum_proc(child: Hwnd, lparam: isize) -> Bool {
    if !child.is_null() {
      // v35.2（W1）：检查 SetWindowSubclass 返回值；失败只记录首次日志，1 秒节流补挂会自动重试。
      let ok = SetWindowSubclass(
        child,
        fp_child_maxhit_subclass_proc,
        CHILD_SUBCLASS_ID_MAXHIT,
        lparam as usize,
      );
      if ok == 0 {
        if CHILD_SUBCLASS_FAIL_COUNT.swap(1, Ordering::SeqCst) == 0 {
          eprintln!("[fp-browser] SetWindowSubclass(maxhit) 失败，将低频重试: child={child:p}");
        }
      } else {
        CHILD_SUBCLASS_FAIL_COUNT.store(0, Ordering::SeqCst);
      }
    }
    1 // 继续枚举
  }

  /// v35.1：子窗口 WM_NCHITTEST —— 鼠标落在右上角「□」最大化按钮区域时返回 HTTRANSPARENT(-1)，
  /// 使 Windows 把命中测试透传给外层 main_hwnd（其子类返回 HTMAXBUTTON(9) → 原生 Snap Layouts，
  /// 左键点击由外层子类 toggle_main_maximize 切换最大化 / 还原）。其余位置与消息原样交给 DefSubclassProc。
  unsafe extern "system" fn fp_child_maxhit_subclass_proc(
    hwnd: Hwnd,
    msg: u32,
    wparam: usize,
    lparam: isize,
    _u_id_subclass: usize,
    dw_ref_data: usize,
  ) -> isize {
    if msg == WM_NCHITTEST {
      let main = if dw_ref_data != 0 {
        dw_ref_data as Hwnd
      } else {
        MAIN_SUBCLASS_HWND.load(Ordering::SeqCst) as Hwnd
      };
      if !main.is_null() {
        let x = (lparam & 0xFFFF) as i16 as i32;
        let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
        if max_button_hit_test(main, x, y) {
          return HTTRANSPARENT;
        }
      }
    }
    DefSubclassProc(hwnd, msg, wparam, lparam)
  }

  /// v33.0：Helm 无边框窗口右上角「□」最大化按钮命中测试（屏幕坐标 → 是否落在最大化按钮矩形内）。
  /// 与 styles.css 保持一致：`.titlebar` 高 38px、右内边距 8px；`.win-controls` 间距 2px；三个 `.win-btn` 各 30×26px 垂直居中
  /// （上下各 6px）。从右往左：关闭 [vw-38, vw-8]，最大化 [vw-70, vw-40]，最小化 [vw-102, vw-72]（CSS 像素）。
  fn max_button_hit_test(hwnd: Hwnd, screen_x: i32, screen_y: i32) -> bool {
    unsafe {
      let mut rc = Rect {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
      };
      if GetClientRect(hwnd, &mut rc) == 0 {
        return false;
      }
      let cw = rc.right - rc.left;
      let ch = rc.bottom - rc.top;
      if cw < 360 || ch < 80 {
        return false;
      }
      let mut pt = Point {
        x: screen_x,
        y: screen_y,
      };
      if ScreenToClient(hwnd, &mut pt) == 0 {
        return false;
      }
      let dpi = GetDpiForWindow(hwnd);
      let dpi_scale = if dpi == 0 { 1.0 } else { dpi as f64 / 96.0 };
      // v35.2（W2）：manager WebView 被 set_zoom(ui_zoom) 缩放后，标题栏按钮的物理位置与宽度
      // 同时受 dpi 与 UI 缩放影响：scale_eff = dpi/96 * zoom（80%–125%）。原实现只除 dpi，
      // 缩放后「□」的悬停命中区会横向偏移。
      let zoom_raw = HITTEST_UI_ZOOM_PERCENT.load(Ordering::SeqCst);
      let zoom = if (80..=125).contains(&zoom_raw) { zoom_raw as f64 / 100.0 } else { 1.0 };
      let scale = dpi_scale * zoom;
      let vw_css = cw as f64 / scale;
      if vw_css < 360.0 {
        return false;
      }
      let x_css = pt.x as f64 / scale;
      let y_css = pt.y as f64 / scale;
      let left = vw_css - 71.0;
      let right = vw_css - 39.0;
      x_css >= left && x_css <= right && y_css >= 3.0 && y_css <= 35.0
    }
  }

  /// v35.2（W2）：由 session_manager 在启动 / 修改「界面缩放」时同步过来，供命中测试换算 CSS 像素。
  pub fn set_hittest_ui_zoom_percent(percent: u16) {
    HITTEST_UI_ZOOM_PERCENT.store(percent, Ordering::SeqCst);
  }

  /// v33.0：HTMAXBUTTON 点击 → 最大化 / 还原（与前端「最大化 / 还原」按钮同一效果）。
  fn toggle_main_maximize(hwnd: Hwnd) {
    unsafe {
      if IsZoomed(hwnd) != 0 {
        ShowWindow(hwnd, 9 /* SW_RESTORE */);
      } else {
        ShowWindow(hwnd, 3 /* SW_MAXIMIZE */);
      }
    }
  }

  /// v33.0：供 lib.rs 在启动时立即安装主窗口子类化（HTMAXBUTTON 悬停分屏布局不依赖先打开浏览器窗口）。
  pub fn ensure_main_subclass(hwnd: isize) {
    install_main_subclass(hwnd);
  }

  /// 在主窗口线程内安装窗口子类化（只装一次），拖动/缩放/尺寸变化时同步毫秒级跟随。
  /// v35.2（真机追加）：确保主窗口样式带 WS_MAXIMIZEBOX —— Win11 DWM 只有在窗口样式包含
  /// WS_MAXIMIZEBOX 且 WM_NCHITTEST 返回 HTMAXBUTTON(9) 时才可靠弹出 Snap Layouts 分屏布局框。
  /// `decorations(false)` 的无边框窗口若被去掉了该样式位，这里补回（只补样式位，不动 WS_CAPTION、
  /// 不改窗口可见外观，也不影响 fp_browser 的贴靠裁剪）。返回是否补加了样式。
  fn ensure_main_maximizebox_style(main_hwnd: isize) -> bool {
    if main_hwnd == 0 {
      return false;
    }
    unsafe {
      let main = main_hwnd as Hwnd;
      if IsWindow(main) == 0 {
        return false;
      }
      let style = GetWindowLongPtrW(main, GWL_STYLE);
      if (style & WS_MAXIMIZEBOX) != 0 {
        return false;
      }
      SetWindowLongPtrW(main, GWL_STYLE, style | WS_MAXIMIZEBOX);
      // 只让样式变更生效：不移动、不改尺寸、不改 Z 序、不激活。
      SetWindowPos(
        main,
        std::ptr::null_mut(),
        0,
        0,
        0,
        0,
        SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
      );
      true
    }
  }

  fn install_main_subclass(main_hwnd: isize) {
    if main_hwnd == 0 {
      return;
    }
    // v35.2：无论是否已装过子类，都确保 WS_MAXIMIZEBOX 存在（Win11 Snap Layouts 前提）。
    let _ = ensure_main_maximizebox_style(main_hwnd);
    if MAIN_SUBCLASS_HWND.load(Ordering::SeqCst) == main_hwnd {
      // v35.1：主窗口子类已装过时也补挂一次子窗口（WebView2 子窗口可能晚于主窗口出现）。
      install_child_subclasses(main_hwnd);
      return;
    }
    unsafe {
      if IsWindow(main_hwnd as Hwnd) == 0 {
        return;
      }
      SetWindowSubclass(main_hwnd as Hwnd, fp_main_subclass_proc, 0x4650_444B, 0);
    }
    MAIN_SUBCLASS_HWND.store(main_hwnd, Ordering::SeqCst);
    install_child_subclasses(main_hwnd);
  }

  /// 非 detached 贴靠状态下把外部 chrome.exe 主窗口设为「主窗口拥有的顶层窗口」：
  /// - v18：**贴靠时恢复剥掉 WS_CAPTION | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX |
  ///   WS_SYSMENU 并设 WS_POPUP**——Windows 11 DWM 对带 WS_CAPTION / WS_THICKFRAME 的窗口会无视
  ///   SetWindowRgn，只有 WS_POPUP 才会 100% 按裁剪区域执行，从而把半透明标签栏、红 ×、`□□`
  ///   和右侧溢出彻底切掉；启动参数仍是普通 Chrome 窗口（Turnstile 人机验证可正常通过）；
  /// - 扩展样式：去掉 `WS_EX_APPWINDOW` 等系统边框、加上 `WS_EX_TOOLWINDOW`（不在任务栏 /
  ///   悬停缩略图 / Alt+Tab 里出现独立 Chrome 窗口），并另外用 ITaskbarList::DeleteTab 确认从任务栏移除；
  /// - 用 `GWLP_HWNDPARENT = main` 设为 owned top-level window（不设 WS_CHILD、不 SetParent），
  ///   保留 chrome.exe 独立键盘队列与中文输入法焦点；
  /// - 返回 true 表示本次发生了样式或 owner 变化（调用方需要重新应用 DWM 贴靠属性与裁剪区域）。
  fn dock_chrome_owner(hwnd: Hwnd, main: Hwnd) -> bool {
    if main.is_null() {
      return false;
    }
    unsafe {
      // 样式是 32 位值：按 u32 归一化，避免 WS_POPUP(0x80000000) 符号扩展后比较不一致。
      let style = (GetWindowLongPtrW(hwnd, GWL_STYLE) as u32) as isize;
      let docked = (style
        & !(WS_CHILD
          | WS_CAPTION
          | WS_THICKFRAME
          | WS_MINIMIZEBOX
          | WS_MAXIMIZEBOX
          | WS_SYSMENU
          | WS_BORDER
          | WS_DLGFRAME))
        | WS_POPUP;
      let style_changed = docked != style;
      if style_changed {
        SetWindowLongPtrW(hwnd, GWL_STYLE, docked);
      }
      let ex_style = (GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32) as isize;
      let docked_ex = (ex_style
        & !(WS_EX_WINDOWEDGE
          | WS_EX_CLIENTEDGE
          | WS_EX_DLGMODALFRAME
          | WS_EX_STATICEDGE
          | WS_EX_APPWINDOW))
        | WS_EX_TOOLWINDOW;
      let ex_changed = docked_ex != ex_style;
      if ex_changed {
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, docked_ex);
      }
      // owned top-level window：GWLP_HWNDPARENT 对顶层窗口即 owner（不设 WS_CHILD、不 SetParent）。
      let owner_changed = GetWindowLongPtrW(hwnd, GWLP_HWNDPARENT) != (main as isize);
      if owner_changed {
        SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, main as isize);
      }
      if style_changed || ex_changed || owner_changed {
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
      style_changed || ex_changed || owner_changed
    }
  }

  /// 恢复 Chrome 标准顶层窗口（用于「弹出独立大窗」）：
  /// - 清除贴靠裁剪区域 (`SetWindowRgn(hwnd, NULL, 1)`)，取消 owner（`GWLP_HWNDPARENT = 0`）；
  /// - v18：恢复 `WS_OVERLAPPEDWINDOW`（WS_CAPTION | WS_THICKFRAME | WS_MINIMIZEBOX |
  ///   WS_MAXIMIZEBOX | WS_SYSMENU）与原生标题栏/边框，让大窗可正常拖动、缩放并带地址栏；
  /// - 扩展样式去掉 WS_EX_TOOLWINDOW、恢复 WS_EX_APPWINDOW，并用 ITaskbarList::AddTab 重新挂回任务栏；
  /// - 恢复 DWM 默认圆角/阴影/窗口边。
  fn restore_chrome_frame(hwnd: Hwnd) {
    unsafe {
      // v31.1：先剥掉贴靠阶段加的 0 透明度分层属性，并彻底清空贴靠裁剪区（SetWindowRgn(NULL)）。
      strip_layered_exstyle(hwnd);
      clear_dock_region(hwnd);
      let style = (GetWindowLongPtrW(hwnd, GWL_STYLE) as u32) as isize;
      // v20：清掉 WS_POPUP 后绝不再加回去——纯 WS_OVERLAPPEDWINDOW（WS_CAPTION | WS_THICKFRAME |
      // WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU），与普通 Chrome 窗口完全一致，
      // 否则 Cloudflare Turnstile 仍会把它识别为无边框弹出窗而报验证失败。
      let framed = ((style & !(WS_CHILD | WS_CLIPSIBLINGS | WS_CLIPCHILDREN)) & !WS_POPUP)
        | WS_CAPTION
        | WS_THICKFRAME
        | WS_MINIMIZEBOX
        | WS_MAXIMIZEBOX
        | WS_SYSMENU;
      let style_changed = framed != style;
      if style_changed {
        SetWindowLongPtrW(hwnd, GWL_STYLE, framed);
      }
      let ex_style = (GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32) as isize;
      // 弹出为独立大窗时恢复为普通应用窗口（重新出现在任务栏），去掉工具窗口标记。
      let restored_ex = (ex_style
        & !(WS_EX_TOOLWINDOW
          | WS_EX_LAYERED
          | WS_EX_WINDOWEDGE
          | WS_EX_CLIENTEDGE
          | WS_EX_DLGMODALFRAME
          | WS_EX_STATICEDGE))
        | WS_EX_APPWINDOW;
      let ex_changed = restored_ex != ex_style;
      if ex_changed {
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, restored_ex);
      }
      let owner_changed = GetWindowLongPtrW(hwnd, GWLP_HWNDPARENT) != 0;
      if owner_changed {
        SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, 0);
      }
      // v31.1：先把 DWM 属性恢复默认（Win11 圆角、非客户区渲染启用、默认窗口边），
      // 再发 SWP_FRAMECHANGED 重算非客户区；顺序反了会让 DWM 仍沿用贴靠时的无边框参数，
      // 出现四周一圈透明/黑边不贴合。
      restore_dwm_defaults(hwnd);
      if style_changed || ex_changed || owner_changed {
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
      let _ = taskbar_tab_action(hwnd, true);
      // 再次确认裁剪区为空（SWP_FRAMECHANGED 后某些系统设置会重建区域），并重绘整窗。
      clear_dock_region(hwnd);
      let _ = RedrawWindow(
        hwnd,
        std::ptr::null(),
        std::ptr::null_mut(),
        RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN | RDW_UPDATENOW,
      );
    }
  }

  /// v31.1：读窗口的 DWM 可见外框（去掉左/右/下约 8 逻辑 px 的隐形缩放边），失败返回 None。
  fn dwm_extended_frame_bounds(hwnd: Hwnd) -> Option<Rect> {
    unsafe {
      let mut rc = Rect {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
      };
      let hr = DwmGetWindowAttribute(
        hwnd,
        DWMWA_EXTENDED_FRAME_BOUNDS,
        (&mut rc as *mut Rect) as *mut c_void,
        std::mem::size_of::<Rect>() as u32,
      );
      if hr != 0 || rc.right <= rc.left || rc.bottom <= rc.top {
        return None;
      }
      Some(rc)
    }
  }

  /// v31.1：窗口外框与 DWM 可见外框的差值 (l, t, r, b)（= 隐形缩放边宽度），限制在 0~64px 内。
  fn dwm_frame_insets(hwnd: Hwnd) -> (i32, i32, i32, i32) {
    unsafe {
      let mut wr = Rect {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
      };
      if GetWindowRect(hwnd, &mut wr) == 0 {
        return (0, 0, 0, 0);
      }
      let Some(ext) = dwm_extended_frame_bounds(hwnd) else {
        return (0, 0, 0, 0);
      };
      let clamp_inset = |v: i32| v.clamp(0, 64);
      (
        clamp_inset(ext.left - wr.left),
        clamp_inset(ext.top - wr.top),
        clamp_inset(wr.right - ext.right),
        clamp_inset(wr.bottom - ext.bottom),
      )
    }
  }

  /// v31.1：取窗口所在显示器的工作区（物理像素，已排除任务栏）；取不到时回退主屏尺寸。
  fn monitor_work_area_for_window(hwnd: Hwnd) -> (i32, i32, i32, i32) {
    unsafe {
      let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
      if mon != 0 {
        let mut mi = MonitorInfo {
          cb_size: std::mem::size_of::<MonitorInfo>() as u32,
          rc_monitor: Rect {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
          },
          rc_work: Rect {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
          },
          dw_flags: 0,
        };
        if GetMonitorInfoW(mon, &mut mi as *mut MonitorInfo) != 0 {
          let w = mi.rc_work.right - mi.rc_work.left;
          let h = mi.rc_work.bottom - mi.rc_work.top;
          if w > 200 && h > 200 {
            return (mi.rc_work.left, mi.rc_work.top, w, h);
          }
        }
      }
      let sw = GetSystemMetrics(SM_CXSCREEN).max(640);
      let sh = GetSystemMetrics(SM_CYSCREEN).max(480);
      (0, 0, sw, (sh - 48).max(400))
    }
  }

  /// v31.1：弹出大窗后做一次干净的尺寸/重绘刷新——先 +2px 再回原尺寸，强制 Chromium 在边框样式
  /// 恢复之后重新收到 WM_NCCALCSIZE/WM_SIZE 并重新布局网页内容视口，再补一次 SWP_FRAMECHANGED。
  fn force_native_frame_relayout(hwnd: Hwnd, rect: Rect) {
    let w = (rect.right - rect.left).max(1);
    let h = (rect.bottom - rect.top).max(1);
    unsafe {
      SetWindowPos(
        hwnd,
        std::ptr::null_mut(),
        rect.left,
        rect.top,
        w + 2,
        h + 2,
        SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
      );
      SetWindowPos(
        hwnd,
        std::ptr::null_mut(),
        rect.left,
        rect.top,
        w,
        h,
        SWP_NOZORDER | SWP_NOACTIVATE,
      );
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

  /// v28（问题 #8）：显示前剥除 WS_EX_LAYERED（启动屏蔽阶段加的 0 透明度分层属性），
  /// 保证可见窗口 100% 为普通窗口（零 Turnstile 影响）。
  fn strip_layered_exstyle(hwnd: Hwnd) {
    unsafe {
      let ex_style = (GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32) as isize;
      if ex_style & WS_EX_LAYERED != 0 {
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex_style & !WS_EX_LAYERED);
      }
    }
  }

  /// v32.3 路线B：独立原生浏览器窗口必须像普通 Chrome 一样出现在 Windows 任务栏与 Alt+Tab 切换器：
  /// - 去 WS_EX_TOOLWINDOW（v19 启动屏蔽阶段曾加过的隐藏工具窗样式）、补 WS_EX_APPWINDOW；
  /// - 补齐 WS_CAPTION | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU（完整标题栏/缩放边框/最小化/最大化/关闭），
  ///   并去掉 WS_CHILD / WS_POPUP；
  /// - 取消 owner（GWLP_HWNDPARENT = 0）——owned 顶层窗口不会出现在任务栏；
  /// - 只有在样式/owner 真有改动时才 SetWindowPos(SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER)，
  ///   让 Windows 立即刷新任务栏图标；最后 ITaskbarList::AddTab 再确认一次（幂等）。
  /// 返回是否发生过改动（仅在首次发现独立原生窗口时由轮询线程调一次）。
  fn normalize_standalone_chrome(hwnd: Hwnd) -> bool {
    if hwnd.is_null() {
      return false;
    }
    unsafe {
      // 先剥掉启动屏蔽阶段可能残留的 0 透明度分层属性并清空任何裁剪区（正常原生拉起时两者本就不存在）。
      strip_layered_exstyle(hwnd);
      clear_dock_region(hwnd);
      let style = (GetWindowLongPtrW(hwnd, GWL_STYLE) as u32) as isize;
      let framed = ((style & !(WS_CHILD | WS_CLIPSIBLINGS | WS_CLIPCHILDREN)) & !WS_POPUP)
        | WS_CAPTION
        | WS_THICKFRAME
        | WS_MINIMIZEBOX
        | WS_MAXIMIZEBOX
        | WS_SYSMENU;
      let style_changed = framed != style;
      if style_changed {
        SetWindowLongPtrW(hwnd, GWL_STYLE, framed);
      }
      let ex_style = (GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32) as isize;
      let restored_ex = (ex_style
        & !(WS_EX_TOOLWINDOW
          | WS_EX_WINDOWEDGE
          | WS_EX_CLIENTEDGE
          | WS_EX_DLGMODALFRAME
          | WS_EX_STATICEDGE))
        | WS_EX_APPWINDOW;
      let ex_changed = restored_ex != ex_style;
      if ex_changed {
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, restored_ex);
      }
      let owner_changed = GetWindowLongPtrW(hwnd, GWLP_HWNDPARENT) != 0;
      if owner_changed {
        SetWindowLongPtrW(hwnd, GWLP_HWNDPARENT, 0);
      }
      if style_changed || ex_changed || owner_changed {
        SetWindowPos(
          hwnd,
          std::ptr::null_mut(),
          0,
          0,
          0,
          0,
          SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
      }
      // 再确认一次它已挂在任务栏（之前贴靠阶段可能被 ITaskbarList::DeleteTab 摘掉）。
      let _ = taskbar_tab_action(hwnd, true);
      style_changed || ex_changed || owner_changed
    }
  }

  /// 把指定 chrome.exe 窗口弹出为当前显示器工作区内居中的独立大窗（恢复标准边框/标题栏/任务栏图标）。
  /// v31.1：用 MonitorFromWindow + GetMonitorInfoW 取当前显示器工作区居中，并用
  /// DwmGetWindowAttribute(DWMWA_EXTENDED_FRAME_BOUNDS) 把目标“可见外框”换算成窗口外框，
  /// 再触发一次干净的尺寸/重绘刷新，确保内容与纯原生窗口边框严丝合缝、无透明缺边/黑框，
  /// 且绝不残留 WS_POPUP / WS_EX_LAYERED / 裁剪区（不影响过人机）。
  fn pop_out_chrome_window(hwnd: Hwnd, activate: bool) {
    // 0) 先隐藏，避免还原边框/重排过程中露出半成品状态。
    unsafe {
      ShowWindow(hwnd, SW_HIDE);
    }
    // 1) 剥分层属性、清裁剪区、恢复纯原生 WS_OVERLAPPEDWINDOW 边框与 DWM 默认值。
    strip_layered_exstyle(hwnd);
    clear_dock_region(hwnd);
    restore_chrome_frame(hwnd);
    unsafe {
      let dpi = GetDpiForWindow(hwnd);
      let scale = if dpi == 0 { 1.0 } else { dpi as f64 / 96.0 };
      let (wx, wy, ww, wh) = monitor_work_area_for_window(hwnd);
      let work_w_log = (ww as f64) / scale;
      let work_h_log = (wh as f64) / scale;
      // 可见外框目标（逻辑像素→物理像素）：约 72% 宽 / 82% 高，夹在 [760,1100] x [520,720] 逻辑 px，
      // 且不超过工作区 -24px（留出边距、绝不顶任务栏）。
      let max_w_log = 1100.0_f64.min(work_w_log - 24.0);
      let min_w_log = 760.0_f64.min(work_w_log - 24.0);
      let max_h_log = 720.0_f64.min(work_h_log - 24.0);
      let min_h_log = 520.0_f64.min(work_h_log - 24.0);
      let vis_w_log = (work_w_log * 0.72).clamp(min_w_log, max_w_log.max(min_w_log));
      let vis_h_log = (work_h_log * 0.82).clamp(min_h_log, max_h_log.max(min_h_log));
      let vis_w = (vis_w_log * scale).round().max(320.0) as i32;
      let vis_h = (vis_h_log * scale).round().max(240.0) as i32;
      let vis_x = wx + (ww - vis_w) / 2;
      let vis_y = wy + (wh - vis_h) / 2;
      let target_ext = Rect {
        left: vis_x,
        top: vis_y,
        right: vis_x + vis_w,
        bottom: vis_y + vis_h,
      };
      // 2) 按当前窗口的 DWM 隐形缩放边把“可见外框”换算成 SetWindowPos 用的窗口外框。
      let insets = dwm_frame_insets(hwnd);
      let mut win_rect = Rect {
        left: target_ext.left - insets.0,
        top: target_ext.top - insets.1,
        right: target_ext.right + insets.2,
        bottom: target_ext.bottom + insets.3,
      };
      let show_flags = if activate {
        SWP_NOZORDER | SWP_FRAMECHANGED | SWP_SHOWWINDOW
      } else {
        SWP_NOZORDER | SWP_FRAMECHANGED | SWP_SHOWWINDOW | SWP_NOACTIVATE
      };
      SetWindowPos(
        hwnd,
        std::ptr::null_mut(),
        win_rect.left,
        win_rect.top,
        win_rect.right - win_rect.left,
        win_rect.bottom - win_rect.top,
        show_flags,
      );
      if activate {
        ShowWindow(hwnd, SW_SHOWNORMAL);
        SetForegroundWindow(hwnd);
      } else {
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
      }
      // 3) 显示后强制 Chromium 按恢复后的原生边框做一次干净的尺寸重排 + 整窗重绘。
      force_native_frame_relayout(hwnd, win_rect);
      // 4) 重排后重新核对 DWM 可见外框；若与目标有偏差（隐形边随边框变化），再校正一次。
      if let Some(ext) = dwm_extended_frame_bounds(hwnd) {
        let dl = target_ext.left - ext.left;
        let dt = target_ext.top - ext.top;
        let dr = target_ext.right - ext.right;
        let db = target_ext.bottom - ext.bottom;
        if dl != 0 || dt != 0 || dr != 0 || db != 0 {
          win_rect.left -= dl;
          win_rect.top -= dt;
          win_rect.right -= dr;
          win_rect.bottom -= db;
          SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            win_rect.left,
            win_rect.top,
            win_rect.right - win_rect.left,
            win_rect.bottom - win_rect.top,
            SWP_NOZORDER | SWP_FRAMECHANGED | SWP_NOACTIVATE,
          );
        }
      }
      let _ = RedrawWindow(
        hwnd,
        std::ptr::null(),
        std::ptr::null_mut(),
        RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_ALLCHILDREN | RDW_UPDATENOW,
      );
      let ext = dwm_extended_frame_bounds(hwnd);
      let crop = measure_chrome_content_crop(hwnd);
      crate::observability::log_event(
        "INFO",
        "fp",
        &format!(
          "弹出大窗（v31.1）：work=({wx},{wy},{}x{}) 可见目标=({},{},{}x{}) 窗口外框=({},{},{}x{}) DWM外框={:?} 实测crop={:?} dpi={dpi}",
          ww, wh, target_ext.left, target_ext.top, vis_w, vis_h,
          win_rect.left, win_rect.top, win_rect.right - win_rect.left, win_rect.bottom - win_rect.top,
          ext.map(|r| (r.left, r.top, r.right - r.left, r.bottom - r.top)),
          crop.map(|c| (c.l, c.t, c.r, c.b)),
        ),
      );
    }
  }

  /// v31.2：纯原生大窗的窗口大小（逻辑 DIP，供 `--window-size=`）——按主窗口所在显示器工作区取
  /// 约 72% 宽 / 82% 高，夹在 760~1100 × 520~720 逻辑 px；只传 --window-size，不传 --window-position，
  /// 让 Chrome 用完全原生的方式定位/绘制（零 SetWindowRgn / 零 WS_POPUP / 零挂靠偏移）。
  fn native_detached_window_size(app: &AppHandle) -> (i32, i32) {
    let main = app
      .get_window("main")
      .and_then(|w| w.hwnd().ok())
      .map(|h| h.0 as isize)
      .unwrap_or(0);
    if main == 0 {
      return (1040, 700);
    }
    unsafe {
      let dpi = GetDpiForWindow(main as Hwnd);
      let scale = if dpi == 0 { 1.0 } else { dpi as f64 / 96.0 };
      let (_, _, ww, wh) = monitor_work_area_for_window(main as Hwnd);
      let work_w_log = (ww as f64) / scale;
      let work_h_log = (wh as f64) / scale;
      let max_w_log = 1100.0_f64.min(work_w_log - 24.0).max(360.0);
      let min_w_log = 760.0_f64.min(max_w_log);
      let max_h_log = 720.0_f64.min(work_h_log - 24.0).max(300.0);
      let min_h_log = 520.0_f64.min(max_h_log);
      let vis_w = (work_w_log * 0.72).clamp(min_w_log, max_w_log);
      let vis_h = (work_h_log * 0.82).clamp(min_h_log, max_h_log);
      (vis_w.round() as i32, vis_h.round() as i32)
    }
  }

  /// v33.0：该账号 fp-chromium 资料目录里，Chrome 是否已经保存过窗口位置（Default/Preferences → browser.window_placement）。
  /// 有 → 后续启动不再传 --window-position / --window-size，完全沿用 Chrome 自己记住的位置与大小。
  fn chrome_has_saved_window_placement(fp_profile: &Path) -> bool {
    let prefs = fp_profile.join("Default").join("Preferences");
    let Ok(raw) = std::fs::read_to_string(&prefs) else {
      return false;
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) else {
      return false;
    };
    let Some(wp) = v.get("browser").and_then(|b| b.get("window_placement")) else {
      return false;
    };
    if !wp.is_object() {
      return false;
    }
    let l = wp.get("left").and_then(|x| x.as_f64()).unwrap_or(0.0);
    let t = wp.get("top").and_then(|x| x.as_f64()).unwrap_or(0.0);
    let r = wp.get("right").and_then(|x| x.as_f64()).unwrap_or(0.0);
    let b = wp.get("bottom").and_then(|x| x.as_f64()).unwrap_or(0.0);
    r - l >= 300.0 && b - t >= 220.0
  }

  /// v33.0：首次全新打开的独立原生浏览器窗口：统一默认大小 1280×820（按显示器工作区收紧，绝不超出屏幕/任务栏），
  /// 并且每新开一个窗口向右下阶梯错开（36 DIP 一步，越界自动回绕），绝不平铺叠在同一个位置。
  /// 仅在该账号还没有 Chrome 自己保存过的窗口位置时生效；用户拖动并正常关闭后，Chrome 会记住位置，
  /// 后续启动不再干预。返回 (x, y, w, h)，单位 DIP（与 Chromium --window-position / --window-size 一致）。
  fn native_first_launch_placement(app: &AppHandle, fp_profile: &Path) -> Option<(i32, i32, i32, i32)> {
    if chrome_has_saved_window_placement(fp_profile) {
      return None;
    }
    let main = app
      .get_window("main")
      .and_then(|w| w.hwnd().ok())
      .map(|h| h.0 as isize)
      .unwrap_or(0);
    let scale = if main != 0 {
      unsafe {
        let dpi = GetDpiForWindow(main as Hwnd);
        if dpi == 0 {
          1.0
        } else {
          dpi as f64 / 96.0
        }
      }
    } else {
      1.0
    };
    let (wl, wt, ww_px, wh_px) = if main != 0 {
      monitor_work_area_for_window(main as Hwnd)
    } else {
      unsafe {
        (
          0,
          0,
          GetSystemMetrics(0).max(640),
          (GetSystemMetrics(1) - 48).max(400),
        )
      }
    };
    let wl = wl as f64 / scale;
    let wt = wt as f64 / scale;
    let ww = ww_px as f64 / scale;
    let wh = wh_px as f64 / scale;
    // 默认 1280×820；工作区较小（如 1920×1080 @150% 缩放 ≈ 1280×672 DIP）时按 92% 收紧，给阶梯错开留出边距。
    let w = 1280.0_f64.min(ww * 0.92).max(360.0).round();
    let h = 820.0_f64.min(wh * 0.92).max(300.0).round();
    let bx = wl + ((ww - w) / 2.0).max(8.0);
    let by = wt + ((wh - h) / 2.0).max(8.0);
    const EDGE_MARGIN: f64 = 8.0;
    const STEP: f64 = 36.0;
    let room_x = (wl + ww - EDGE_MARGIN - w - bx).max(0.0);
    let room_y = (wt + wh - EDGE_MARGIN - h - by).max(0.0);
    let slots = ((room_x.min(room_y) / STEP).floor() as usize) + 1;
    let active_native = lock_state()
      .accounts
      .values()
      .filter(|i| i.native_window && !i.hidden_rescue)
      .count();
    let k = if slots <= 1 { 0 } else { active_native % slots };
    let off = (k as f64) * STEP;
    let x = (bx + off).round() as i32;
    let y = (by + off).round() as i32;
    Some((x, y, w as i32, h as i32))
  }

  /// v33.1：读取全局「默认窗口位置与大小」（`fp_window_layout.json`）并算出一个独立原生窗口的 (x, y, w, h)（DIP）。
  /// 只在「每次打开强制按此样式排布」开启时返回 Some：
  /// - 宽高取用户设定（自动夹到当前工作区，绝不超出屏幕/任务栏）；
  /// - 起始位置：自动居中（工作区居中）或手动 X/Y（屏幕坐标 DIP，超出时夹回工作区内）；
  /// - 阶梯错开：按当前已开原生窗口数向后错开步长（列满自动换下一行、到底自动回绕），绝不出界；
  /// - 同时把该矩形写入该账号 `Default/Preferences` 的 `browser.window_placement`（Chromium 原生位置记忆键），
  ///   这样老账号资料里原有的旧 position 也不会把本次设定的位置/大小抢回去。
  /// 关闭时返回 None，调用方回退到 v33.0 的首启逻辑。
  fn native_forced_window_placement(app: &AppHandle, fp_profile: &Path) -> Option<(i32, i32, i32, i32)> {
    let pref = super::read_fp_window_layout_pref().normalized();
    if !pref.force_layout {
      return None;
    }
    let main = app
      .get_window("main")
      .and_then(|w| w.hwnd().ok())
      .map(|h| h.0 as isize)
      .unwrap_or(0);
    let scale = if main != 0 {
      unsafe {
        let dpi = GetDpiForWindow(main as Hwnd);
        if dpi == 0 {
          1.0
        } else {
          dpi as f64 / 96.0
        }
      }
    } else {
      1.0
    };
    let (wl_px, wt_px, ww_px, wh_px) = if main != 0 {
      monitor_work_area_for_window(main as Hwnd)
    } else {
      unsafe {
        (
          0,
          0,
          GetSystemMetrics(0).max(640),
          (GetSystemMetrics(1) - 48).max(400),
        )
      }
    };
    let wl = wl_px as f64 / scale;
    let wt = wt_px as f64 / scale;
    let ww = ww_px as f64 / scale;
    let wh = wh_px as f64 / scale;
    // 用户设定宽高；工作区更小时夹到工作区，保证不越过任务栏/屏幕边界。
    let w = (pref.width as f64)
      .min(ww)
      .max(360.0_f64.min(ww))
      .round();
    let h = (pref.height as f64)
      .min(wh)
      .max(260.0_f64.min(wh))
      .round();
    let max_x = (wl + ww - w).max(wl);
    let max_y = (wt + wh - h).max(wt);
    let (base_x, base_y) = if pref.position_mode == "manual" {
      (
        (pref.x as f64).clamp(wl, max_x),
        (pref.y as f64).clamp(wt, max_y),
      )
    } else {
      (
        wl + ((ww - w) / 2.0).max(0.0),
        wt + ((wh - h) / 2.0).max(0.0),
      )
    };
    let (mut x, mut y) = (base_x, base_y);
    if pref.stagger && pref.step > 0 {
      let step = pref.step as f64;
      let cols = ((((max_x - base_x) / step).floor() as i64).max(0) + 1) as usize;
      let rows = ((((max_y - base_y) / step).floor() as i64).max(0) + 1) as usize;
      let active_native = lock_state()
        .accounts
        .values()
        .filter(|i| i.native_window && !i.hidden_rescue)
        .count();
      let k = active_native % (cols * rows).max(1);
      x = base_x + (k % cols) as f64 * step;
      y = base_y + ((k / cols) % rows) as f64 * step;
    }
    let (x, y, w, h) = (x.round() as i32, y.round() as i32, w as i32, h as i32);
    let _ = super::apply_window_placement_to_profile(
      fp_profile,
      x,
      y,
      w,
      h,
      wl.round() as i32,
      wt.round() as i32,
      ww.round() as i32,
      wh.round() as i32,
    );
    Some((x, y, w, h))
  }

  /// v33.1：独立原生窗口统一排布入口 —「每次打开强制按此样式排布」开启时用全局配置；
  /// 关闭时保留 v33.0 首启逻辑（新号默认 1280×820 + 阶梯，老号沿用 Chrome 记忆）。
  fn native_window_placement(app: &AppHandle, fp_profile: &Path) -> Option<(i32, i32, i32, i32)> {
    if let Some(rect) = native_forced_window_placement(app, fp_profile) {
      return Some(rect);
    }
    native_first_launch_placement(app, fp_profile)
  }

  /// v33.1：当前正在运行的原生窗口实例键（账号 uuid 或 `auth:<uuid>`），供「应用到全部账号」提示。
  pub fn running_native_window_keys() -> Vec<String> {
    lock_state()
      .accounts
      .iter()
      .filter(|(_, i)| i.native_window && !i.hidden_rescue)
      .map(|(k, _)| k.clone())
      .collect()
  }

  /// v33.2：侧栏左侧竖条 —— 当前正在运行的独立 Moltskin 浏览器窗口的账号 uuid 列表（按账号去重、排序）。
  /// 只统计可见的独立网页窗口（native_window && !hidden_rescue，排除 auth:<uuid> 授权窗口与隐藏协议兜底内核）。
  /// 仅读内存运行表，不做任何进程探测 / CDP，开销极小、绝不阻塞。
  pub fn running_web_uuids() -> Vec<String> {
    let mut out: Vec<String> = lock_state()
      .accounts
      .iter()
      .filter(|(k, i)| !i.hidden_rescue && (i.native_window || i.detached) && !k.starts_with("auth:"))
      .map(|(k, _)| k.clone())
      .collect();
    out.sort();
    out
  }

  /// v33.2：运行中网页窗口集合变化时 emit `fp-running-changed` 事件（由轮询线程每帧调用，集合未变时零开销）。
  pub fn notify_running_web_changed() {
    let cur = running_web_uuids();
    static LAST: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    let mut last = LAST
      .get_or_init(|| Mutex::new(Vec::new()))
      .lock()
      .unwrap_or_else(|e| e.into_inner());
    if *last == cur {
      return;
    }
    *last = cur.clone();
    if let Some(app) = APP_HANDLE.get() {
      let _ = app.emit("fp-running-changed", serde_json::json!({ "uuids": cur }));
    }
  }

  /// v31.2：读取 Chrome 顶层窗口标题（纯 Win32 GetWindowTextW，零 CDP、零侵入）。
  fn chrome_window_title(hwnd: Hwnd) -> String {
    if hwnd.is_null() {
      return String::new();
    }
    let mut buf = [0u16; 512];
    let n = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    if n <= 0 {
      return String::new();
    }
    String::from_utf16_lossy(&buf[..n as usize])
  }

  /// v31.2：判断窗口标题是否呈「无标题 / Untitled / about:blank / 新标签页」白页特征。
  /// Chrome 窗口标题通常是 `<页面标题> - Chromium`，取 ` - ` 前的首段判断。
  fn is_blank_chrome_title(title: &str) -> bool {
    let t = title.trim();
    if t.is_empty() {
      return true;
    }
    let head = t.split(" - ").next().unwrap_or(t).trim();
    let lower = head.to_lowercase();
    matches!(
      lower.as_str(),
      "无标题"
        | "untitled"
        | "about:blank"
        | "新标签页"
        | "new tab"
        | "chromium"
        | "google chrome"
        | "chrome"
        | "moltskin"
    ) || head.is_empty()
  }

  struct RenderChildFindData {
    hwnd: isize,
    best_area: i64,
  }

  unsafe extern "system" fn enum_chrome_render_child_proc(hwnd: Hwnd, lparam: isize) -> Bool {
    let data = &mut *(lparam as *mut RenderChildFindData);
    let mut buf = [0u16; 96];
    let n = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
    if n <= 0 {
      return 1;
    }
    let class = String::from_utf16_lossy(&buf[..n as usize]);
    if class != "Chrome_RenderWidgetHostHWND" {
      return 1;
    }
    let mut rc = Rect {
      left: 0,
      top: 0,
      right: 0,
      bottom: 0,
    };
    let area = if GetWindowRect(hwnd, &mut rc) != 0 {
      ((rc.right - rc.left) as i64).max(0) * ((rc.bottom - rc.top) as i64).max(0)
    } else {
      0
    };
    if area >= data.best_area {
      data.best_area = area;
      data.hwnd = hwnd as isize;
    }
    1
  }

  /// v31.4：查找 Chrome 顶层窗口下的 `Chrome_RenderWidgetHostHWND` 渲染子窗口（取面积最大者，
  /// 不要求其自身 WS_VISIBLE——只要存在即可接收 PostMessage 并转交父窗口事件目标）。
  fn find_chrome_render_child(hwnd: Hwnd) -> isize {
    let mut data = RenderChildFindData {
      hwnd: 0,
      best_area: -1,
    };
    unsafe {
      EnumChildWindows(
        hwnd,
        Some(enum_chrome_render_child_proc),
        (&mut data as *mut RenderChildFindData) as isize,
      );
    }
    data.hwnd
  }

  /// v31.4：零 CDP 原生 F5 首启轻推——向目标 Chrome 窗口投递一次 F5（WM_KEYDOWN + WM_KEYUP）。
  /// - 绝不调用 SetForegroundWindow / 不抢键盘焦点；不发 CDP；绝不改窗口样式/位置/裁剪区/owner/任务栏；
  /// - 优先投递给 `Chrome_RenderWidgetHostHWND` 渲染子窗口（Chromium 收到 WM_KEY* 后经
  ///   `HandleKeyboardMessage` 转交父窗口事件目标，与真实按键走同一条「未处理键盘事件 → 浏览器重载」路径；
  ///   顶层 Chrome_WidgetWin_1 在非聚焦状态下直接投递常被忽略）；尚未创建渲染子窗口时退回顶层 hwnd；
  /// - lParam 带正确 F5 扫描码：WM_KEYDOWN = 0x003F0001，WM_KEYUP = 0xC03F0001（bit30/31 置位）。
  /// - v32.1：第 3/4 次补推在 F5 之后追加一次 Ctrl+R（部分 Chromium 失焦时忽略纯 F5，但会响应 Ctrl+R）。
  fn post_cold_start_f5_nudge(hwnd: Hwnd, uuid: &str, title: &str, surface: &str, attempt: u8) {
    const WM_KEYDOWN: u32 = 0x0100;
    const WM_KEYUP: u32 = 0x0101;
    const VK_F5: usize = 0x74;
    const VK_CONTROL: usize = 0x11;
    const VK_R: usize = 0x52;
    const LPARAM_F5_DOWN: isize = 0x003F_0001;
    const LPARAM_F5_UP: isize = 0xC03F_0001u32 as isize;
    const LPARAM_CTRL_DOWN: isize = 0x001D_0001;
    const LPARAM_CTRL_UP: isize = 0xC01D_0001u32 as isize;
    const LPARAM_R_DOWN: isize = 0x0013_0001;
    const LPARAM_R_UP: isize = 0xC013_0001u32 as isize;
    let render_child = find_chrome_render_child(hwnd);
    let (target, target_label) = if render_child != 0 {
      (render_child as Hwnd, "Chrome_RenderWidgetHostHWND")
    } else {
      (hwnd, "Chrome_WidgetWin_1")
    };
    let (down_ok, up_ok) = unsafe {
      (
        PostMessageW(target, WM_KEYDOWN, VK_F5, LPARAM_F5_DOWN) != 0,
        PostMessageW(target, WM_KEYUP, VK_F5, LPARAM_F5_UP) != 0,
      )
    };
    let try_ctrl_r = attempt >= 3;
    let ctrl_r_ok = if try_ctrl_r {
      unsafe {
        let a = PostMessageW(target, WM_KEYDOWN, VK_CONTROL, LPARAM_CTRL_DOWN) != 0;
        let b = PostMessageW(target, WM_KEYDOWN, VK_R, LPARAM_R_DOWN) != 0;
        let c = PostMessageW(target, WM_KEYUP, VK_R, LPARAM_R_UP) != 0;
        let d = PostMessageW(target, WM_KEYUP, VK_CONTROL, LPARAM_CTRL_UP) != 0;
        a && b && c && d
      }
    } else {
      false
    };
    let combo = if try_ctrl_r { "F5 + Ctrl+R" } else { "F5" };
    let ctrl_note = if try_ctrl_r {
      format!(
        "，另 PostMessage 一次 Ctrl+R（{}）",
        if ctrl_r_ok { "ok" } else { "fail" }
      )
    } else {
      String::new()
    };
    crate::observability::log_event(
      "INFO",
      "fp",
      &format!(
        "首启轻推（v32.1，零 CDP 原生 {combo}，第 {attempt}/{} 次）：{surface}窗口标题仍为「{title}」，已向 {target_label} PostMessage 刷新（{uuid}；keydown={} keyup={}{ctrl_note}）",
        COLD_NUDGE_DELAYS_MS.len(),
        if down_ok { "ok" } else { "fail" },
        if up_ok { "ok" } else { "fail" }
      ),
    );
  }

  /// v32.1：首启零 CDP F5 智能补推时间表（窗口首次可见后 1.5s / 3.5s / 6.5s / 10.0s 最多 4 次；
  /// 第 3、4 次在 F5 之外追加 Ctrl+R）。贴靠窗口与纯原生大窗（弹出大窗）共用。
  const COLD_NUDGE_DELAYS_MS: [u64; 4] = [1500, 3500, 6500, 10000];

  /// v32.1：每次轮询调用；到点读一次 GetWindowTextW 标题：
  /// - 标题正常（非 is_blank_chrome_title）→ 立刻标记完成，停止后续补推；
  /// - 仍为空白/无标题/Untitled/about:blank/新标签页/New Tab/Chromium → PostMessage 一次 F5（后两次追加 Ctrl+R）；
  /// - 4 次用完自动结束。全程 100% 零 CDP、零强杀重启、零改指纹。
  fn step_cold_start_f5_nudge(inst: &mut AccountInstance, uuid: &str, now: Instant, surface: &str) {
    if inst.cold_nudge_sent || inst.hwnd == 0 {
      return;
    }
    let start = *inst.first_title_check_at.get_or_insert(now);
    let attempt_idx = inst.cold_nudge_attempts as usize;
    if attempt_idx >= COLD_NUDGE_DELAYS_MS.len() {
      inst.cold_nudge_sent = true;
      return;
    }
    let due = start + Duration::from_millis(COLD_NUDGE_DELAYS_MS[attempt_idx]);
    if now < due {
      return;
    }
    let title = chrome_window_title(inst.hwnd as Hwnd);
    if is_blank_chrome_title(&title) {
      post_cold_start_f5_nudge(inst.hwnd as Hwnd, uuid, &title, surface, (attempt_idx + 1) as u8);
      inst.cold_nudge_attempts = (attempt_idx + 1) as u8;
      if inst.cold_nudge_attempts as usize >= COLD_NUDGE_DELAYS_MS.len() {
        inst.cold_nudge_sent = true;
      }
    } else {
      crate::observability::log_event(
        "INFO",
        "fp",
        &format!(
          "首启标题检查（v32.1，{surface}）：第 {} 次检查标题已正常「{title}」，停止补推（{uuid}）",
          attempt_idx + 1
        ),
      );
      inst.cold_nudge_sent = true;
    }
  }

  /// 切换「弹出独立大窗 / 收回贴靠」：
  /// - v31.2：普通账号改走「优雅 WM_CLOSE 落盘 → 同资料目录/种子/代理/时区以 100% 纯原生大窗重拉」，不再动态改窗口样式；
  /// - 收回：清除 detached 标记，下一次轮询（约 33ms 内）会重新 owner=主窗口 + SetWindowRgn 裁剪贴回右侧栏；
  /// - 若目标账号当前没有运行中的 chrome.exe（例如用户关掉弹出大窗后），不再报错：
  ///   记录目标模式 `pending_detached` 并返回 Ok，由上层 `set_fp_detached` 命令自动重新拉起，
  ///   `launch_account_page` 消费该标记后轮询即按目标模式显示。
  pub fn set_detached(uuid: &str, detached: bool) -> Result<bool, String> {
    let mut st = lock_state();
    if !st.accounts.contains_key(uuid) {
      st.pending_detached.insert(uuid.to_string(), detached);
      return Ok(detached);
    }
    let app_opt = st.app.clone();
    let Some(inst) = st.accounts.get_mut(uuid) else {
      return Ok(detached);
    };
    if inst.detached == detached {
      return Ok(detached);
    }
    inst.detached = detached;
    inst.detached_applied = false;
    inst.framed = false;
    inst.owner_set = false;
    inst.last_applied_rect = None;
    inst.clip_applied = None;
    // v11：无论弹出还是收回，下一帧强制完整重贴（重新剥掉 WS_CAPTION/WS_THICKFRAME 等系统边框、
    // 重设 DWM 圆角与 SetWindowRgn 物理裁剪并带 SWP_FRAMECHANGED）。
    inst.force_resync = true;
    if inst.hwnd != 0 {
      let hwnd = inst.hwnd as Hwnd;
      if detached {
        disarm_launch_hide(inst.pid);
        pop_out_chrome_window(hwnd, true);
        inst.shown = true;
        inst.detached_applied = true;
      } else {
        // v19：收回贴靠时先隐藏（避免剥回 WS_POPUP + 裁剪过程中露出带标题栏的大窗），
        // 交由轮询线程按「隐藏 → 剥框 → 实测裁剪 → 区域校验 → 显示」流程重新贴回。
        if inst.shown {
          unsafe {
            ShowWindow(hwnd, SW_HIDE);
          }
        }
        inst.shown = false;
        arm_launch_hide_window(inst.pid, inst.hwnd);
      }
    }
    drop(st);
    // 收回贴靠时通知前端立即重新测量单窗可视矩形（.wx-webview-mount-hole）并同步回来。
    if !detached {
      if let Some(app) = app_opt {
        let _ = app.emit("fp-layout-resync", serde_json::json!({ "uuid": uuid }));
      }
    }
    wake_poller();
    Ok(detached)
  }

  /// 「休眠释放」：立即结束该账号当前 chrome.exe 释放内存，保留资料目录与 Cookie；
  /// 切回该账号时 webview_lifecycle::ensure_external_fp_running 会自动重新拉起。
  /// v28（问题 #3）：先投递 WM_CLOSE 等 Chromium 把内存 Cookie 刷入磁盘，再回退强杀。
  pub fn sleep_account(uuid: &str) -> Result<bool, String> {
    // v30（问题 #2/#5）：手动休眠/释放后短暂抑制主屏自愈重拉，避免刚释放就被轮询又拉起来。
    watchdog_suppress(uuid);
    let removed = lock_state().accounts.remove(uuid);
    let Some(inst) = removed else {
      return Ok(false);
    };
    terminate_chrome_gracefully(inst, false);
    crate::observability::log_event(
      "INFO",
      "fp",
      &format!("休眠账号指纹浏览器（{uuid}），已排队优雅关闭 chrome.exe 释放内存"),
    );
    Ok(true)
  }

  /// v29（问题 #4）：同步休眠——需要立刻以同一资料目录重新拉起该账号时使用（等旧进程退出释放锁）。
  pub fn sleep_account_sync(uuid: &str) -> Result<bool, String> {
    watchdog_suppress(uuid);
    let removed = lock_state().accounts.remove(uuid);
    let Some(inst) = removed else {
      return Ok(false);
    };
    terminate_chrome_gracefully(inst, true);
    crate::observability::log_event(
      "INFO",
      "fp",
      &format!("休眠账号指纹浏览器（{uuid}），已结束 chrome.exe 释放内存"),
    );
    Ok(true)
  }

  /// v28（问题 #1）：弹窗关闭 / 切回页面后，强制所有运行中的内核窗口立即重新贴靠并显示。
  pub fn resync_all_accounts() {
    let mut st = lock_state();
    for inst in st.accounts.values_mut() {
      inst.force_resync = true;
      inst.last_pos_attempt = None;
      inst.should_show_prev = false;
      inst.crop_settle_until = Some(Instant::now() + Duration::from_millis(500));
    }
    drop(st);
    wake_poller();
  }

  /// v22：让轮询线程立即对该账号做一次完整重贴（重新校验样式/裁剪区/显示）。
  /// 用于切回网页模式或刷新后把已有但被隐藏/未对齐的指纹浏览器窗口恢复显示，不杀进程、不碰 CDP。
  pub fn resync_account(uuid: &str) {
    let clean = uuid.trim();
    if clean.is_empty() {
      return;
    }
    let mut st = lock_state();
    if let Some(inst) = st.accounts.get_mut(clean) {
      inst.force_resync = true;
      inst.crop_settle_until = Some(Instant::now() + Duration::from_millis(700));
    }
    drop(st);
    wake_poller();
  }

  // ---------- v32.2：attach（打开网页账号的后台任务）在途标记 ----------
  // open_desktop_session 在 emit 快照前登记、attach 结束时自动清除；ensure_fp_account_running
  // 只有在确实有 attach 在途时才短暂等待它把内核登记进运行表，绝不再无条件空等 2.5 秒才启动 Chrome。
  static ATTACH_IN_FLIGHT: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();

  fn attach_in_flight_map() -> &'static Mutex<HashMap<String, Instant>> {
    ATTACH_IN_FLIGHT.get_or_init(|| Mutex::new(HashMap::new()))
  }

  pub fn mark_attach_in_flight(uuid: &str) {
    let clean = uuid.trim();
    if clean.is_empty() {
      return;
    }
    if let Ok(mut m) = attach_in_flight_map().lock() {
      m.insert(clean.to_string(), Instant::now());
    }
  }

  pub fn clear_attach_in_flight(uuid: &str) {
    let clean = uuid.trim();
    if clean.is_empty() {
      return;
    }
    if let Ok(mut m) = attach_in_flight_map().lock() {
      m.remove(clean);
    }
  }

  pub fn attach_in_flight(uuid: &str) -> bool {
    let clean = uuid.trim();
    if clean.is_empty() {
      return false;
    }
    if let Ok(mut m) = attach_in_flight_map().lock() {
      if let Some(t) = m.get(clean) {
        if t.elapsed() < Duration::from_secs(12) {
          return true;
        }
        m.remove(clean);
      }
    }
    false
  }

  /// RAII：attach 任务全程保持「在途」，任何提前返回/报错都会自动清除。
  pub struct AttachInFlightGuard {
    uuid: String,
  }
  impl AttachInFlightGuard {
    pub fn new(uuid: &str) -> Self {
      mark_attach_in_flight(uuid);
      Self {
        uuid: uuid.trim().to_string(),
      }
    }
  }
  impl Drop for AttachInFlightGuard {
    fn drop(&mut self) {
      clear_attach_in_flight(&self.uuid);
    }
  }

  /// 「换新指纹」：关闭该账号运行中的 chrome.exe，清理缓存（保留 Cookie/登录资料），
  /// 生成并持久化新的随机指纹种子（`.fp_seed_override`），返回新种子。
  /// 调用方随后触发该账号页面重新加载即可用新指纹重启。
  pub fn rotate_seed(uuid: &str, profile_dir: &Path) -> Result<u32, String> {
    use rand::Rng;
    let old_seed = resolve_seed(uuid, profile_dir);
    close_account(uuid);
    // v11：若该账号还有协议外部授权窗口（account-<uuid> 资料目录），换新指纹时一并关闭，
    // 之后重新拉起授权页即使用新种子。
    close_auth_window(uuid);
    let fp_profile = profile_dir.join("fp-chromium");
    for rel in [
      "Default/Cache",
      "Default/Code Cache",
      "Default/GPUCache",
      "Default/Service Worker/CacheStorage",
      "Default/Service Worker/ScriptCache",
      "ShaderCache",
      "GrShaderCache",
      "GraphiteDawnCache",
    ] {
      let path = fp_profile.join(rel);
      if path.is_dir() {
        let _ = std::fs::remove_dir_all(&path);
      }
    }
    let mut rng = rand::thread_rng();
    let mut new_seed = old_seed;
    for _ in 0..8 {
      let candidate: u32 = rng.gen_range(10_000..1_000_000_000);
      if candidate != old_seed {
        new_seed = candidate;
        break;
      }
    }
    if new_seed == old_seed {
      new_seed = old_seed.wrapping_add(7919) % 999_989_999 + 10_000;
    }
    crate::fp_browser::write_seed_override(profile_dir, new_seed)?;
    crate::observability::log_event(
      "INFO",
      "fp",
      &format!("已换新指纹（{uuid}）：FP #{old_seed} → FP #{new_seed}，已清理缓存"),
    );
    Ok(new_seed)
  }

  /// v19：启动屏蔽表 pid -> 已捕获的 Chrome 顶层窗口句柄（0 = 尚未出现）。
  /// 新拉起的 chrome.exe 会先自己显示带标题栏/标签栏/地址栏的普通大窗；这里用
  /// WinEvent 钩子在 EVENT_OBJECT_SHOW 的第一时间（通常在第一帧绘制前）把窗口隐藏
  /// 并记下 HWND，轮询线程完成 WS_POPUP 剥框 + 实测裁剪 + SetWindowRgn 校验后才允许显示。
  static LAUNCH_HIDE_PIDS: OnceLock<Mutex<HashMap<u32, isize>>> = OnceLock::new();
  /// v27（问题 #4）：WinEvent 钩子安装就绪信号（condvar），供启动线程在恢复挂起主线程前同步等待。
  static LAUNCH_HIDE_READY: OnceLock<(Mutex<bool>, std::sync::Condvar)> = OnceLock::new();

  fn launch_hide_ready() -> &'static (Mutex<bool>, std::sync::Condvar) {
    LAUNCH_HIDE_READY.get_or_init(|| (Mutex::new(false), std::sync::Condvar::new()))
  }

  fn mark_launch_hide_ready() {
    let (lock, cv) = launch_hide_ready();
    if let Ok(mut ready) = lock.lock() {
      *ready = true;
      cv.notify_all();
    }
  }

  fn wait_launch_hide_ready() {
    let (lock, cv) = launch_hide_ready();
    let mut ready = lock.lock().unwrap_or_else(|e| e.into_inner());
    let deadline = Instant::now() + Duration::from_millis(1500);
    while !*ready {
      let remain = deadline.saturating_duration_since(Instant::now());
      if remain.is_zero() {
        break;
      }
      let (guard, timeout) = cv
        .wait_timeout(ready, remain)
        .unwrap_or_else(|e| e.into_inner());
      ready = guard;
      if timeout.timed_out() {
        break;
      }
    }
  }

  fn launch_hide_map() -> &'static Mutex<HashMap<u32, isize>> {
    LAUNCH_HIDE_PIDS.get_or_init(|| Mutex::new(HashMap::new()))
  }

  /// 新拉起进程前登记 pid：在它完成贴靠前，所有来自该进程的 Chrome_WidgetWin_1 显示事件都会被立即隐藏。
  fn arm_launch_hide(pid: u32) {
    if pid == 0 {
      return;
    }
    if let Ok(mut m) = launch_hide_map().lock() {
      m.insert(pid, 0);
    }
    ensure_launch_hide_hook();
  }

  /// 解除某个 pid 的启动屏蔽（贴靠校验通过、准备由我们 ShowWindow 之前，或弹出大窗 / 进程结束时）。
  fn disarm_launch_hide(pid: u32) {
    if pid == 0 {
      return;
    }
    if let Ok(mut m) = launch_hide_map().lock() {
      m.remove(&pid);
    }
  }

  /// v19：为已存在的窗口重新上屏蔽（只针对该 HWND，不会误伤 Chrome 自己的菜单/弹窗窗口）。
  fn arm_launch_hide_window(pid: u32, hwnd: isize) {
    if pid == 0 || hwnd == 0 {
      return;
    }
    if let Ok(mut m) = launch_hide_map().lock() {
      m.insert(pid, hwnd);
    }
    ensure_launch_hide_hook();
  }

  /// 钩子捕获到的窗口句柄（隐藏状态下也能拿到）。
  fn take_launch_hwnd(pid: u32) -> isize {
    launch_hide_map()
      .lock()
      .ok()
      .and_then(|m| m.get(&pid).copied())
      .unwrap_or(0)
  }

  fn is_chrome_widget_class(hwnd: Hwnd) -> bool {
    let mut buf = [0u16; 96];
    let n = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    n > 0 && String::from_utf16_lossy(&buf[..n as usize]) == "Chrome_WidgetWin_1"
  }

  unsafe extern "system" fn launch_hide_win_event_proc(
    _hook: *mut c_void,
    event: u32,
    hwnd: Hwnd,
    id_object: i32,
    id_child: i32,
    _event_thread: u32,
    _event_time: u32,
  ) {
    // v28（问题 #8）：同时监听 EVENT_OBJECT_CREATE 与 EVENT_OBJECT_SHOW，
    // 在 Chrome 首帧绘制前就把窗口隐藏并加 0 透明度分层属性。
    if (event != EVENT_OBJECT_CREATE && event != EVENT_OBJECT_SHOW)
      || id_object != OBJID_WINDOW
      || id_child != CHILDID_SELF
    {
      return;
    }
    if hwnd.is_null() {
      return;
    }
    let mut pid = 0u32;
    GetWindowThreadProcessId(hwnd, &mut pid);
    if pid == 0 {
      return;
    }
    let recorded = launch_hide_map()
      .lock()
      .ok()
      .and_then(|m| m.get(&pid).copied());
    let Some(recorded) = recorded else {
      return;
    };
    // recorded == 0 表示新进程刚拉起、尚未捕获主窗口（接受第一个 Chrome_WidgetWin_1）；
    // 否则只屏蔽已登记的那个窗口，不误伤 Chrome 自身的菜单/弹窗窗口。
    if recorded != 0 && recorded != hwnd as isize {
      return;
    }
    if !is_chrome_widget_class(hwnd) {
      return;
    }
    // 忽略过小的辅助/弹窗窗口（主浏览器窗口尺寸远大于此）。
    {
      let mut rc = Rect {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
      };
      if GetWindowRect(hwnd, &mut rc) == 0 {
        return;
      }
      if (rc.right - rc.left) < 120 || (rc.bottom - rc.top) < 80 {
        return;
      }
    }
    // v28（问题 #8）：立即加 WS_EX_TOOLWINDOW | WS_EX_LAYERED + 0 透明度并隐藏，
    // 彻底避免「先画出一帧透明/白板窗口再被隐藏」的闪现（显示前会在 poller 里剥除 LAYERED）。
    let ex = (GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32) as isize;
    SetWindowLongPtrW(hwnd, GWL_EXSTYLE, ex | WS_EX_TOOLWINDOW | WS_EX_LAYERED);
    SetLayeredWindowAttributes(hwnd, 0, 0, LWA_ALPHA);
    ShowWindow(hwnd, SW_HIDE);
    if let Ok(mut m) = launch_hide_map().lock() {
      if let Some(slot) = m.get_mut(&pid) {
        *slot = hwnd as isize;
      }
    }
  }

  /// 启动一次后台钩子线程：全局监听 EVENT_OBJECT_SHOW（只对已 arm 的 pid 生效）。
  /// v27（问题 #4）：同步阻塞直到 SetWinEventHook 安装成功（或超时），确保挂起中的 chrome.exe
  /// 被恢复运行前屏蔽钩子已就绪，不再给 Chrome 首帧「先显示再隐藏」的闪现机会。
  fn ensure_launch_hide_hook() {
    static HOOK_STARTED: AtomicBool = AtomicBool::new(false);
    if HOOK_STARTED.swap(true, Ordering::SeqCst) {
      wait_launch_hide_ready();
      return;
    }
    let spawned = std::thread::Builder::new()
      .name("command-room-fp-launch-hide".to_string())
      .spawn(|| {
        unsafe {
          let hook = SetWinEventHook(
            EVENT_OBJECT_CREATE,
            EVENT_OBJECT_SHOW,
            std::ptr::null_mut(),
            Some(launch_hide_win_event_proc),
            0,
            0,
            WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
          );
          if hook.is_null() {
            HOOK_STARTED.store(false, Ordering::SeqCst);
            mark_launch_hide_ready();
            return;
          }
          mark_launch_hide_ready();
          let mut msg: Msg = std::mem::zeroed();
          while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
          }
          UnhookWinEvent(hook);
        }
      });
    if spawned.is_err() {
      HOOK_STARTED.store(false, Ordering::SeqCst);
      mark_launch_hide_ready();
      return;
    }
    wait_launch_hide_ready();
  }

  /// v27（问题 #4）：挂起启动 Moltskin chrome.exe —— `CREATE_SUSPENDED` 创建进程后，
  /// 先登记启动屏蔽并同步等待 WinEvent 钩子安装完成（可选 `STARTUPINFO.wShowWindow=SW_HIDE`，
  /// 仅用于隐藏协议兜底内核），再挂 Job Object 并恢复主线程，杜绝「首帧先显示再被隐藏」的透明/空白窗口闪现。
  /// 绝不使用屏外 `-30000` 坐标去跑可见/Turnstile 页面。
  fn spawn_moltskin_chrome(
    cmd: &mut Command,
    hidden_startup: bool,
    arm_hide: bool,
    assign_job: bool,
  ) -> Result<Child, String> {
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::{ChildExt, CommandExt};
    // v31.2：只有需要启动屏蔽（arm_hide）或隐藏内核启动（hidden_startup）时才挂 CREATE_SUSPENDED；
    // 纯原生大窗（arm_hide=false, hidden_startup=false）完全像双击 chrome.exe 一样直接启动。
    let need_suspend = arm_hide || hidden_startup;
    if need_suspend {
      cmd.creation_flags(CREATE_SUSPENDED);
    }
    if hidden_startup {
      cmd.show_window(SW_HIDE as u16);
    }
    let child = cmd
      .spawn()
      .map_err(|e| format!("启动 Moltskin 159.0.8154.59 指纹内核失败: {e}"))?;
    let pid = child.id();
    if arm_hide {
      arm_launch_hide(pid);
      wait_launch_hide_ready();
    }
    if assign_job {
      crate::platform::assign_child_to_kill_on_close_job(&child);
    }
    if need_suspend {
      unsafe {
        ResumeThread(child.main_thread_handle().as_raw_handle() as Handle);
      }
    }
    Ok(child)
  }

  fn ensure_poller() {
    let mut st = lock_state();
    if st.poller_started {
      return;
    }
    st.poller_started = true;
    drop(st);
    let _ = std::thread::Builder::new()
      .name("command-room-fp-sync".to_string())
      .spawn(|| {
        // v17：本线程需要 COM（ITaskbarList 从任务栏移除贴靠窗口）。
        unsafe {
          let _ = CoInitializeEx(std::ptr::null_mut(), COINIT_APARTMENTTHREADED);
        }
        let wake_slot = poller_wake_slot();
        let mut last_wake_gen: u64 = wake_slot.0.lock().map(|g| *g).unwrap_or(0);
        let mut wait_ms: u64 = 8;
        loop {
        // v29（问题 #7）：用 Condvar 可唤醒等待替代固定 sleep(33ms)——布局/弹窗/侧栏/抽屉变化
        // 调用 wake_poller() 时立即（0ms）进入下一帧重贴，不再苦等 33ms。
        {
          let mut gen_guard = wake_slot.0.lock().unwrap_or_else(|e| e.into_inner());
          if *gen_guard == last_wake_gen {
            let (g, _) = wake_slot
              .1
              .wait_timeout(gen_guard, Duration::from_millis(wait_ms))
              .unwrap_or_else(|e| e.into_inner());
            gen_guard = g;
          }
          last_wake_gen = *gen_guard;
        }
        let mut fast_next = false;
        let mut to_check: Vec<(String, u16, u32, String, PathBuf, Option<String>, String, u64)> =
          Vec::new();
        let mut sleeping: Vec<String> = Vec::new();
        let mut sleeping_removed: Vec<(String, AccountInstance)> = Vec::new();
        let mut to_dock_targets: Vec<DockTarget> = Vec::new();
        let mut relaunch_detached: Vec<(
          String,
          String,
          PathBuf,
          Option<String>,
          String,
          Option<String>,
          Option<String>,
        )> = Vec::new();
        let mut viewport_updates: Vec<(
          String,
          u16,
          u32,
          PathBuf,
          Option<String>,
          Option<(i32, i32)>,
          Option<String>,
          Option<(i32, i32)>,
        )> = Vec::new();
        let app_opt: Option<AppHandle>;
        // v30（问题 #2/#6）：本帧退出的实例退出后要清理缓存的资料目录；主屏缺失实例的自愈重拉列表。
        let mut exited_clean_profiles: Vec<PathBuf> = Vec::new();
        let mut watchdog_relaunch: Vec<(String, bool)> = Vec::new();
        // v31（需求 2）：主屏应显示但 4 秒仍未贴出（卡死/白板）的实例 → 重启内核自愈（与「刷新」同路径）。
        let mut unshown_relaunch: Vec<(String, String)> = Vec::new();
        // v31.8：协议授权大窗被用户手动 × 关掉 → 自动收回贴靠重新拉起（终态关闭不会进这里）。
        let mut auth_redock_relaunch: Vec<String> = Vec::new();
        {
          let mut st = lock_state();
          app_opt = st.app.clone();
          let main = st.main_hwnd;
          // v35.2（W1）：无论是否已有账号，轮询线程都低频（≤1 次/秒）补挂深层 WebView2 子窗口
          // （含页面加载后才延迟创建的 Chrome_RenderWidgetHostHWND）的命中透传子类——即使没开浏览器窗口，
          // 主窗口标题栏的「□」也必须能弹 Win11 Snap Layouts。
          maybe_install_child_subclasses_throttled(main as isize);
          if st.accounts.is_empty() {
            drop(st);
            if let Ok(mut t) = dock_targets().lock() {
              t.clear();
            }
            wait_ms = FP_POLL_INTERVAL_MS;
            continue;
          }
          let main_ok = main != 0
            && unsafe { IsWindowVisible(main as Hwnd) != 0 && IsIconic(main as Hwnd) == 0 };
          // 主窗口客户区当前物理尺寸（用于把前端 CSS 像素矩形等比换算为物理像素）。
          let (cw, ch) = if main != 0 {
            unsafe {
              let mut rc = Rect {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
              };
              if GetClientRect(main as Hwnd, &mut rc) != 0 {
                (rc.right - rc.left, rc.bottom - rc.top)
              } else {
                (0, 0)
              }
            }
          } else {
            (0, 0)
          };
          // 多开分屏：把每个格子相对视口的 CSS 像素矩形按主窗口客户区实际物理尺寸等比例换算，
          // 让每个非 detached 的账号实例都能精确贴靠在自己的格子里。
          let split_mode = st.split_mode;
          let split_view = st.split_view;
          let split_slots = st.split_slots.clone();
          let layout_reported = st.layout_reported;
          let single_slot = st.single_slot.clone();
          let auth_views = st.auth_views.clone();
          let split_rects: Option<HashMap<String, (i32, i32, i32, i32)>> =
            if split_mode > 1 && split_view.0 > 1.0 && split_view.1 > 1.0 && cw > 1 && ch > 1 {
              let mut map: HashMap<String, (i32, i32, i32, i32)> = HashMap::new();
              for slot in &split_slots {
                if let Some(phys) = css_rect_to_phys(slot.rect, split_view, cw, ch) {
                  map.insert(slot.uuid.clone(), phys);
                }
              }
              Some(map)
            } else {
              None
            };
          // v11：单窗模式以「前端实测 .wx-webview-mount-hole 并随布局一起上报的 single_slot」为唯一权威。
          // 模式切换 / 收回贴靠 / 最大化还原 / Resize / DPI 变化时前端立即重测上报，因此不会出现
          // 左裁右留白或残留标题条。
          let single_phys: Option<(String, (i32, i32, i32, i32))> =
            if split_mode == 1 && layout_reported && split_view.0 > 1.0 && split_view.1 > 1.0 {
              match &single_slot {
                Some((u, r)) => css_rect_to_phys(*r, split_view, cw, ch).map(|p| (u.clone(), p)),
                None => None,
              }
            } else {
              None
            };
          let now = Instant::now();
          // v17：尺寸拖拽期间 / 松手后等待新 hole 坐标期间，暂停贴靠窗口显示（防重影）。
          let cur_layout_gen = LAYOUT_GEN_ATOMIC.load(Ordering::SeqCst);
          let resync_at = RESIZE_RESYNC_AT_MS.load(Ordering::SeqCst);
          let hide_gen = RESIZE_HIDE_LAYOUT_GEN.load(Ordering::SeqCst);
          let size_drag_now = SIZE_DRAG_ACTIVE.load(Ordering::SeqCst);
          let resize_waiting =
            resync_at != 0 && cur_layout_gen == hide_gen && now_ms() < resync_at;
          if resync_at != 0 && !size_drag_now && !resize_waiting {
            RESIZE_RESYNC_AT_MS.store(0, Ordering::SeqCst);
          }
          let suppress_dock = size_drag_now || resize_waiting;
          // v22：在屏活跃账号（单窗当前账号 + 2/4 分屏全部已占格账号，含被选号浮层/弹窗暂时遮挡的格）
          // 永不自动休眠回收：即使某帧 visible_now 为假（最小化/遮挡/选号浮层），也持续刷新活跃时间。
          let pinned_stage_uuids: HashSet<String> = {
            let mut set = st.pinned_uuids.clone();
            if st.split_mode > 1 {
              for slot in &st.split_slots {
                set.insert(slot.uuid.clone());
              }
            } else if let Some((u, _)) = &st.single_slot {
              set.insert(u.clone());
            }
            set
          };
          // v28（问题 #7）：主屏当前应显示的账号集合（单窗当前账号 + 2/4 分屏已占格账号）。
          // pinned_uuids 由前端在弹窗遮挡时仍保留，因此开弹窗不会误回收；群聊/非账号视图为空。
          let main_screen_uuids: HashSet<String> = pinned_stage_uuids.clone();
          let mut exited: Vec<String> = Vec::new();
          for (uuid, inst) in st.accounts.iter_mut() {
            if let Ok(Some(_)) = inst.child.try_wait() {
              exited.push(uuid.clone());
              continue;
            }
            let is_auth = uuid.starts_with("auth:");
            // 当前生效的贴靠矩形：
            // - 协议授权窗口：始终取前端授权舞台矩形（不受单窗/分屏切换影响）；
            // - 分屏模式：取对应格子矩形；
            // - 单窗模式：已上报布局后只显示绑定在 .wx-webview-mount-hole 上的那个账号，否则退回旧 rect。
            let effective_rect: Option<(i32, i32, i32, i32)> = if is_auth {
              let acc_uuid = uuid.trim_start_matches("auth:");
              match auth_views.get(acc_uuid) {
                Some(av) if av.visible => av
                  .rect
                  .and_then(|r| css_rect_to_phys(r, av.view, cw, ch)),
                _ => None,
              }
            } else if split_mode > 1 {
              split_rects.as_ref().and_then(|m| m.get(uuid).copied())
            } else if layout_reported {
              single_phys
                .as_ref()
                .and_then(|(u, p)| if u == uuid { Some(*p) } else { None })
            } else if inst.view.visible {
              inst.view.rect
            } else {
              None
            };
            let visible_now = effective_rect.is_some() && main_ok && !inst.native_window;
            // v28（问题 #1）：跟踪 should_show 变化；由隐藏→显示（如新建账号关闭弹窗后）
            // 立即强制重贴并 8ms 高频轮询，不再等 33ms 轮询/位置节流造成白板。
            let should_show = effective_rect.is_some() && main_ok && !suppress_dock && !inst.native_window;
            if should_show != inst.should_show_prev {
              inst.should_show_prev = should_show;
              if should_show {
                inst.force_resync = true;
                inst.last_pos_attempt = None;
                fast_next = true;
              }
            }
            // v30（问题 #2）/ v31（需求 2）：贴靠自愈——主屏应显示（hole 存在）但一直没 shown（卡在白板），
            // 持续 1.5 秒就重置重贴状态并强制重走“隐藏→剥框→实测裁剪→校验→显示”，
            // 避免新建账号关闭弹窗/首次拉起的时序问题把窗口永远留在隐藏状态；
            // v31：如果 4 秒后仍未贴出来（例如隐藏启动的内核一直没创建出内容子窗口），直接重启内核（与「刷新」同一条已验证可用的路径）。
            if should_show && !inst.shown && !inst.detached {
              // v31.1：unshown_since 记录「应该显示但还没显示」的真实起始时刻，任何分支都不重置；
              // 1.5 秒重走贴靠流程用 last_unshown_reheal_at 单独做节流（否则旧的 unshown_since=Some(now)
              // 会把 4 秒重启自愈变成死代码）。
              let first_unshown = *inst.unshown_since.get_or_insert(now);
              let reheal_ok = inst
                .last_unshown_reheal_at
                .map(|t| t.elapsed() >= Duration::from_millis(1500))
                .unwrap_or(true);
              if first_unshown.elapsed() >= Duration::from_millis(1500) && reheal_ok {
                inst.last_unshown_reheal_at = Some(now);
                inst.force_resync = true;
                inst.last_pos_attempt = None;
                inst.should_show_prev = false;
                inst.crop_settle_until = None;
                inst.show_fail_count = 0;
                fast_next = true;
                crate::observability::log_event(
                  "WARN",
                  "fp",
                  &format!("贴靠自愈：主屏账号长时间未显示，重走贴靠流程（{uuid}）"),
                );
              }
              if first_unshown.elapsed() >= Duration::from_millis(4000)
                && !inst.hidden_rescue
                && watchdog_allow_action(uuid, Duration::from_secs(6))
              {
                unshown_relaunch.push((uuid.clone(), inst.provider_id.clone()));
                // 重启尝试后重新开始计时（真正的节流由 watchdog_allow_action 6 秒保证）。
                inst.unshown_since = Some(now);
              }
            } else if !should_show || inst.shown || inst.detached {
              inst.unshown_since = None;
              if inst.shown || !should_show {
                inst.last_unshown_reheal_at = None;
              }
            }
            // v14：仅当页面自身内容横向装不下格子时才等比缩小（不再固定按 760 基准硬缩）。
            // v13 的 z = hole_css_w / 760 在 4 分屏把 Hark 这种本来就支持窄屏的响应式页面也缩成 0.42（一小块）。
            // 现在只向页面传当前 hole 尺寸（CSS px），由页面脚本按真实 scrollWidth 判断：
            // 装得下就保持 1:1 铺满格子；装不下才 z = clamp(hole / 自然宽度, 0.42, 1.0) 缩放，
            // 并强制 scrollLeft=0 / overflow-x hidden，绝不把页面往左/往右滚出切字。
            // 目标尺寸变化 ≤ 3 CSS px 视为没变，不重复下发（避免页面反复重排闪烁）。
            // v16（Turnstile）：普通宽屏单窗（hole ≥ 760 CSS px）不连接 CDP、不注入缩放脚本，
            // 只有分屏格（split_mode > 1）或窄屏单窗（hole < 760）才下发自适应缩放。
            let mut fit_required = false;
            let desired_viewport: Option<(i32, i32)> = if !inst.detached
              && !is_auth
              && visible_now
            {
              if let Some((_, _, rw, rh)) = effective_rect {
                let (_, _, dpi) = main_client_origin_and_dpi(main as Hwnd);
                let scale_dpi = (dpi.max(96) as f64) / 96.0;
                let hole_css_w = ((rw as f64) / scale_dpi).round().max(2.0) as i32;
                let hole_css_h = ((rh as f64) / scale_dpi).round().max(2.0) as i32;
                fit_required = split_mode > 1 || hole_css_w < 760;
                Some((hole_css_w, hole_css_h))
              } else {
                None
              }
            } else {
              None
            };
            let viewport_changed = match (inst.viewport_applied, desired_viewport) {
              (None, None) => false,
              (Some(a), Some(b)) => (a.0 - b.0).abs() > 3 || (a.1 - b.1).abs() > 3,
              _ => true,
            };
            if inst.cdp_port != 0 && viewport_changed && !inst.viewport_inflight {
              // 宽屏单窗且当前没有任何缩放脚本：无需 CDP 接触，直接记为已适配。
              if desired_viewport.is_some() && !fit_required && inst.fit_script_id.is_none() {
                inst.viewport_applied = desired_viewport;
              } else {
                let retry_ok = inst
                  .viewport_last_attempt
                  .map(|t| t.elapsed() >= Duration::from_millis(1200))
                  .unwrap_or(true);
                if retry_ok {
                  inst.viewport_inflight = true;
                  inst.viewport_last_attempt = Some(Instant::now());
                  // 宽屏单窗但之前注入过缩放脚本：下发 None 清除脚本与 zoom（恢复 1:1）；
                  // 分屏格 / 窄屏单窗：下发当前 hole 尺寸。
                  let send_fit = if fit_required { desired_viewport } else { None };
                  viewport_updates.push((
                    uuid.clone(),
                    inst.cdp_port,
                    inst.pid,
                    inst.profile_dir.clone(),
                    inst.target_id.clone(),
                    send_fit,
                    inst.fit_script_id.clone(),
                    desired_viewport,
                  ));
                }
              }
            }
            if !inst.detached {
              // v28（问题 #7）：不再保留 300 秒后台空闲宽限——凡不在主屏显示的账号页
              // （非单窗当前账号且不在 2/4 分屏格、非弹出大窗、非协议授权窗口、非隐藏协议兑底内核）
              // 立即优雅关闭（WM_CLOSE 刷 Cookie）释放内存与后台 Chromium；
              // 新拉起实例给 4 秒宽限期，等前端上报新布局后再判定。
              if visible_now || pinned_stage_uuids.contains(uuid.as_str()) {
                inst.last_visible_at = now;
              } else if !is_auth
                && !inst.hidden_rescue
                && layout_reported
                && !main_screen_uuids.contains(uuid.as_str())
                && inst.launched_at.elapsed() >= Duration::from_millis(4000)
              {
                sleeping.push(uuid.clone());
                continue;
              }
            }
            // v24/v30（问题 #3）：每 ~1.5 秒比对一次 fp-chromium Cookies 数据库（含 -wal）大小与修改时间；
            // 注意 Chromium 的 SQLitePersistentCookieStore 对 Cookie 写入是批量提交的：默认最多约 30 秒
            // （或 512 条 / 退出时 Flush）才真正刷盘。所以登录后磁盘出现新 Cookies 的时刻不确定；
            // 一旦签名变化（且当前没有正在进行的同步）→ 立即把 last_cookie_check_at 回拨触发一次同步，
            // 不再受旧版「距上次即时同步 ≥4 秒」或「距上次检查 <10 秒」的限制，避免错过刚刷盘的 Cookies。
            if !is_auth
              && inst.last_cookie_quick_check_at.elapsed() >= Duration::from_millis(FP_COOKIE_QUICK_CHECK_MS)
            {
              inst.last_cookie_quick_check_at = now;
              let sig = cookie_db_signature(&inst.profile_dir);
              if !sig.is_empty() && sig != inst.last_cookie_sig && !inst.cookie_sync_inflight {
                inst.last_cookie_sig = sig;
                let prev_gap_ms = inst
                  .last_cookie_quick_sync_at
                  .map(|t| t.elapsed().as_millis() as u64)
                  .unwrap_or(0);
                inst.last_cookie_check_at = now - Duration::from_secs(FP_COOKIE_SYNC_INTERVAL_SECS);
                inst.last_cookie_quick_sync_at = Some(now);
                crate::observability::log_event(
                  "INFO",
                  "cookie",
                  &format!(
                    "Cookies 数据库发生变化，立即触发 Cookie 同步（{uuid}，距上次即时同步 {prev_gap_ms}ms）"
                  ),
                );
              }
            }
            // v22：零 CDP 单屏（cdp_port == 0）也每 10 秒检查一次：不走 CDP，而是只读拷贝
            // fp-chromium 的 Cookies SQLite 并在本地解密读取，登录后能自动同步 Cookie 与亮绿点。
            if (inst.cdp_port != 0 || !is_auth)
              && !inst.cookie_sync_inflight
              && inst.last_cookie_check_at.elapsed()
                >= Duration::from_secs(FP_COOKIE_SYNC_INTERVAL_SECS)
            {
              inst.last_cookie_check_at = now;
              inst.cookie_sync_inflight = true;
              to_check.push((
                uuid.clone(),
                inst.cdp_port,
                inst.pid,
                inst.provider_id.clone(),
                inst.profile_dir.clone(),
                inst.target_id.clone(),
                inst.cookie_fingerprint.clone(),
                cookie_session_epoch(uuid),
              ));
            }
            // v31.2：100% 纯原生大窗（弹出大窗）——绝不枚举/隐藏/剥框/裁剪/移动它的窗口，也不从任务栏摘除；
            // Cookie 同步（上面）照常，进程退出由下一帧 try_wait 统一处理。
            // v31.4：仅做零 CDP、零侵入的 F5 首启轻推——窗口首次可见后读 GetWindowTextW 标题，
            // 仍为「无标题 / Untitled / about:blank / 新标签页 / New Tab / Chromium」时 PostMessage 刷新；
            // v32.1：窗口首次可见后 1.5s / 3.5s / 6.5s / 10s 最多检查 4 次、智能补推（后两次追加 Ctrl+R），标题一旦正常立刻停止。
            // 绝不动它的样式/位置/裁剪区/owner/任务栏，全程零 CDP。
            if inst.native_window {
              // v32.3 路线B：独立原生窗口首次可见时显式校正一次普通 Chrome 应用窗口样式
              // （去 WS_EX_TOOLWINDOW / 补 WS_EX_APPWINDOW / 补全标题栏与缩放边框 / 取消 owner / AddTab），
              // 确保它 100% 出现在 Windows 任务栏与 Alt+Tab 中。
              if !inst.standalone_chrome_ready {
                if inst.hwnd == 0 || unsafe { IsWindow(inst.hwnd as Hwnd) } == 0 {
                  let found = find_chrome_window(inst.pid);
                  if found != 0 {
                    inst.hwnd = found;
                  }
                }
                if inst.hwnd != 0 && unsafe { IsWindowVisible(inst.hwnd as Hwnd) } != 0 {
                  let changed = normalize_standalone_chrome(inst.hwnd as Hwnd);
                  inst.standalone_chrome_ready = true;
                  if changed {
                    crate::observability::log_event(
                      "INFO",
                      "fp",
                      &format!("独立原生窗口已校正为普通应用窗口（任务栏/Alt+Tab 可见）（{uuid}）"),
                    );
                  }
                }
              }
              if !inst.cold_nudge_sent && !inst.cookie_inject_cdp && !inst.hidden_rescue {
                if inst.hwnd == 0 || unsafe { IsWindow(inst.hwnd as Hwnd) } == 0 {
                  let found = find_chrome_window(inst.pid);
                  if found != 0 && unsafe { IsWindowVisible(found as Hwnd) } != 0 {
                    inst.hwnd = found;
                  }
                }
                if inst.hwnd != 0 {
                  step_cold_start_f5_nudge(inst, uuid, now, "纯原生大窗");
                }
              }
              continue;
            }
            if inst.hwnd != 0 && unsafe { IsWindow(inst.hwnd as Hwnd) } == 0 {
              // v14：Chromium 重建顶层窗口（句柄失效）时重新枚举，避免对已销毁句柄持续操作。
              // v19：新窗口同样先经过「显示前屏蔽」，防止重建后的未裁剪窗口闪现。
              arm_launch_hide(inst.pid);
              inst.hwnd = 0;
              inst.shown = false;
              inst.owner_set = false;
              inst.framed = false;
              inst.last_applied_rect = None;
              inst.clip_applied = None;
              inst.last_pos_attempt = None;
              inst.force_resync = true;
            }
            if inst.hwnd == 0 {
              // v19：优先取 WinEvent 钩子已隐藏并记下的句柄；没有时再用枚举（兼容隐藏窗口）。
              let mut found = take_launch_hwnd(inst.pid);
              if found == 0 {
                found = find_chrome_window(inst.pid);
              }
              if found != 0 {
                inst.hwnd = found;
                inst.owner_set = false;
                inst.framed = false;
                inst.shown = false;
                inst.last_applied_rect = None;
                inst.last_pos_attempt = Some(Instant::now());
                inst.clip_applied = None;
                inst.content_insets = None;
                inst.using_fallback_crop = false;
                inst.detached_applied = false;
                // v19：发现窗口的第一时间先隐藏，绝不让 Chrome 自显的完整大窗盖住指挥室。
                unsafe {
                  ShowWindow(found as Hwnd, SW_HIDE);
                }
              }
            }
            if inst.hwnd == 0 {
              // v27（问题 #4）：还未找到 Chrome 窗口（包括无舞台 hole 的隐藏协议兜底内核）时保持 8ms 高频，
              // 第一时间发现并隐藏窗口。
              fast_next = true;
              continue;
            }
            let hwnd = inst.hwnd as Hwnd;
            if (!inst.shown && effective_rect.is_some())
              // v27（问题 #4）：隐藏实例（含无舞台 hole 的隐藏协议兜底内核）刚拉起 3 秒内同样保持 8ms 高频，
              // 确保第一时间隐藏/稳定窗口；之后回落到 33ms，避免长期空转。
              || (!inst.shown
                && inst
                  .last_pos_attempt
                  .map(|t| t.elapsed() < Duration::from_secs(3))
                  .unwrap_or(false))
              || inst
                .crop_settle_until
                .map(|t| now < t)
                .unwrap_or(false)
            {
              // v17：首次贴靠之前，以 8ms 高频轮询尽快完成隐藏→摆位→裁剪→显示，减少闪跳。
              // v19：刚剥成 WS_POPUP / 刚显示后的 crop 稳定期同样保持 8ms 高频，及时重套被重置的裁剪区。
              fast_next = true;
            }
            if inst.detached {
              // 弹出独立大窗：暂停贴靠控制（不移动、不隐藏、也不参与自动休眠）；
              // 若是刚以 detached 模式重新拉起的新实例，首次找到窗口时立即应用弹出大窗样式并居中显示。
              if !inst.detached_applied {
                // v19：弹出大窗模式解除启动屏蔽，由 pop_out_chrome_window 自己显示。
                disarm_launch_hide(inst.pid);
                pop_out_chrome_window(hwnd, true);
                // v17：弹出大窗后把窗口重新挂回任务栏（与贴靠时的 DeleteTab 对应）。
                let _ = taskbar_tab_action(hwnd, true);
                inst.taskbar_removed = false;
                inst.detached_applied = true;
                inst.shown = true;
                inst.framed = false;
                inst.owner_set = false;
                inst.last_applied_rect = None;
                inst.clip_applied = None;
              }
              continue;
            }
            // v31.4：零 CDP 原生 F5 首启轻推——窗口首次贴靠显示（shown = true）后读 Win32 GetWindowTextW 标题；
            // v32.1：改为窗口首次显示后 1.5s / 3.5s / 6.5s / 10s 最多检查 4 次、智能补推（后两次追加 Ctrl+R；标题一旦正常立刻停止）。
            // 若仍为空 / 无标题 / Untitled / about:blank / 新标签页 / New Tab / Chromium，则原生 PostMessage 一次 F5
            // 轻推（单屏宽屏仍 100% 零 CDP、零命令行/GPU 参数变化、不抢键盘焦点、不改窗口任何样式/位置/裁剪区/owner/任务栏）。
            // 跳过：走 CDP Page.navigate 注入 Cookie 的实例（避免打断注入）、隐藏协议兜底内核。
            // v31.6：贴靠的协议授权窗口（auth:<uuid>）也纳入同一套零 CDP 首启标题检查 + F5 轻推，
            // 防止 Cue / Hark / Dot 授权窗口冷启动时停在「无标题」白页。
            // v31.4 已按用户要求去掉针对「无标题」的整进程强杀/重启兜底。
            if !inst.cold_nudge_sent
              && !inst.cookie_inject_cdp
              && !inst.hidden_rescue
              && should_show
              && inst.shown
              && !inst.detached
            {
              step_cold_start_f5_nudge(inst, uuid, now, "贴靠");
            }
            if should_show {
              if let Some((rx, ry, rw, rh)) = effective_rect {
                if rw > 1 && rh > 1 {
                  // 每帧核对 owned top-level 贴靠状态：确保 chrome.exe 主窗口是 WS_POPUP（无 WS_CHILD、无标题栏）、
                  // WS_EX_TOOLWINDOW（不进任务栏），以 GWLP_HWNDPARENT=主窗口 作为 owned window（保留独立输入队列/IME，
                  // 网页内可正常打字）；即使 Chromium 重置样式后也能立即重新锁回。
                  // v19：在由我们完成裁剪并显示之前，任何时刻 Chrome 自己显出来都立即藏回去。
                  if !inst.shown {
                    unsafe {
                      ShowWindow(hwnd, SW_HIDE);
                    }
                  }
                  let redocked = dock_chrome_owner(hwnd, main as Hwnd);
                  if redocked || !inst.framed || inst.force_resync {
                    // 首次贴靠、从「弹出大窗」收回或强制重贴时：关掉 Win11 圆角/阴影，
                    // 样式变更已由 dock_chrome_owner 以 SWP_FRAMECHANGED 生效。
                    apply_dwm_docked(hwnd);
                    if redocked {
                      inst.clip_applied = None;
                      // v18：窗口刚从普通边框样式剥成 WS_POPUP，Chrome 客户区布局会变化，
                      // 清掉旧裁剪偏移并在接下来约 700ms 内持续重测，直到稳定在实测值。
                      inst.content_insets = None;
                    }
                    inst.crop_settle_until = Some(now + Duration::from_millis(700));
                    // v19：刚剥成 WS_POPUP 时窗口仍隐藏，先跳过这一帧，等 Chrome 处理完
                    // 样式变化（重排客户区/内容子窗口）后下一帧（8ms 高频）再实测 crop 并显示；
                    // 若 700ms 内样式持续被重置则不再等待，避免永远隐藏。
                    if redocked
                      && !inst.shown
                      && inst
                        .last_pos_attempt
                        .map(|t| t.elapsed() < Duration::from_millis(700))
                        .unwrap_or(false)
                    {
                      fast_next = true;
                      continue;
                    }
                  }
                  inst.owner_set = true;
                  inst.framed = true;

                  let (ox, oy, dpi) = main_client_origin_and_dpi(main as Hwnd);
                  // v18：裁剪偏移用 Chrome 网页内容子窗口的实测矩形（自适应任意 DPI/工具栏高度）；
                  // 找不到子窗口时（例如窗口刚创建尚未布局）先保持隐藏，不盲猜坐标。
                  let mut crop_opt = inst.content_insets;
                  let crop_settling = inst
                    .crop_settle_until
                    .map(|t| now < t)
                    .unwrap_or(false);
                  if crop_opt.is_none() || inst.force_resync || crop_settling {
                    if let Some(c) = measure_chrome_content_crop(hwnd) {
                      crop_opt = Some(c);
                      inst.content_insets = Some(c);
                      if inst.using_fallback_crop {
                        inst.using_fallback_crop = false;
                        crate::observability::log_event(
                          "INFO",
                          "fp",
                          &format!(
                            "实测内容区裁剪已生效，不再使用兜底 crop（{uuid}）：l{} t{} r{} b{}",
                            c.l, c.t, c.r, c.b
                          ),
                        );
                      }
                    }
                  }
                  let crop = match crop_opt {
                    Some(c) => c,
                    None => {
                      // 窗口还在加载/还没创建内容子窗口：先隐藏着，下一帧（高频 8ms）再看。
                      // 超过 1.5s 仍找不到子窗口（异常情况）才用估算偏移兜底，避免永远隐藏。
                      // v31（需求 2）：以前只看 last_pos_attempt，而进入 should_show 时会把它清空；
                      // 首次拉起（单屏冷启动）里 Chrome 窗口早已存在时就永远等不到 1.5s → 窗口永久隐藏（白板）。
                      // 现在同时参考 unshown_since（“应该显示但还没显示”的起始时刻），1.5s 后必定兑底显示。
                      let waited = inst
                        .last_pos_attempt
                        .map(|t| t.elapsed() >= Duration::from_millis(1500))
                        .unwrap_or(false)
                        || inst
                          .unshown_since
                          .map(|t| t.elapsed() >= Duration::from_millis(1500))
                          .unwrap_or(false);
                      if waited {
                        // v31.1：兜底 crop 只用于当前帧显示（并已按它设好裁剪区），
                        // 绝不写入 inst.content_insets，后续每一帧继续尝试实测内容子窗口；
                        // 一旦测到真实 Chrome_RenderWidgetHostHWND，立即切回实测 crop 并重贴/重裁。
                        // （v31 把兜底值永久缓存进 content_insets，导致标签栏/地址栏/左边框再也不缩回去。）
                        let fb = dock_fallback_crop(dpi);
                        if !inst.using_fallback_crop {
                          inst.using_fallback_crop = true;
                          crate::observability::log_event(
                            "WARN",
                            "fp",
                            &format!(
                              "超过 1.5 秒仍未测到网页内容子窗口，先用兜底 crop 显示并继续每帧实测（{uuid}，t={}）",
                              fb.t
                            ),
                          );
                        }
                        fb
                      } else {
                        // v19：无论之前是否由我们显示过，都确保 Chrome 窗口处于隐藏状态。
                        unsafe {
                          ShowWindow(hwnd, SW_HIDE);
                        }
                        inst.shown = false;
                        inst.last_applied_rect = None;
                        fast_next = true;
                        continue;
                      }
                    }
                  };
                  let (tx, ty, outer_w, outer_h) = dock_target_for(ox, oy, (rx, ry, rw, rh), crop);
                  let target = (tx, ty, outer_w, outer_h);
                  let region_key = (crop.l, crop.t, crop.r, crop.b, rw, rh);
                  let had_region = inst.clip_applied == Some(region_key);

                  // v14：每帧核对两件事：
                  //  1) 外框位置/最小尺寸（Chromium 自行改大时接受，只保证左上角对齐）；
                  //  2) 窗口裁剪区域是否仍等于 hole。任一不满足才动手，且位置重设带 90ms 节流，
                  //     杜绝「轮询每 33ms 重设 → Chromium 再改回 → 再重设」的互相拉扯与区域被反复清掉。
                  let pos_ok = inst.shown && window_outer_rect_ok(hwnd, target);
                  let need_pos = !inst.shown
                    || inst.force_resync
                    || inst.last_applied_rect != Some(target)
                    || !pos_ok;
                  if need_pos {
                    let throttle_ok = inst.force_resync
                      || !inst.shown
                      || inst
                        .last_pos_attempt
                        .map(|t| t.elapsed() >= Duration::from_millis(90))
                        .unwrap_or(true);
                    if throttle_ok {
                      // v9/v10 真机验证过的顺序：先套裁剪区域、再 SetWindowPos。
                      // 关键：不改 z-order（SWP_NOZORDER）——Chrome 是主窗口的 owned window，系统保证它在主窗口之上。
                      let _ = apply_dock_region(hwnd, crop, rw, rh);
                      let mut flags = SWP_NOACTIVATE;
                      if !redocked && inst.shown {
                        flags |= SWP_NOZORDER;
                      }
                      // v19：定位阶段不再带 SWP_SHOWWINDOW —— 先保持隐藏，裁剪校验通过后才单独显示。
                      unsafe {
                        SetWindowPos(
                          hwnd,
                          std::ptr::null_mut(),
                          target.0,
                          target.1,
                          target.2,
                          target.3,
                          flags,
                        );
                      }
                      // 定位/改尺寸之后再套一次：防止 Chromium 处理 WM_SIZE 时把窗口区域重置。
                      let region_ok = apply_dock_region(hwnd, crop, rw, rh);
                      inst.clip_applied = if region_ok { Some(region_key) } else { None };
                      inst.last_pos_attempt = Some(Instant::now());
                      if !inst.shown {
                        // v19：SetWindowRgn → SetWindowPos → 再补 SetWindowRgn 后，
                        // 校验窗口外框位置与裁剪区域都完全生效，才 ShowWindow(SW_SHOWNOACTIVATE)。
                        let verified = region_ok
                          && window_region_matches(hwnd, crop, rw, rh)
                          && window_outer_rect_ok(hwnd, target);
                        // 兑底：极端情况下校验连续失败（例如系统改写了返回码），
                        // 只要裁剪区域本身已套上，最多等 40 帧（约 0.3s）也必须显示，绝不永远隐藏。
                        let give_up_verify = !verified && region_ok && inst.show_fail_count >= 40;
                        if verified || give_up_verify {
                          if give_up_verify {
                            crate::observability::log_event(
                              "INFO",
                              "fp",
                              &format!("贴靠校验多次未通过，已直接按已验证裁剪区显示（{uuid}）"),
                            );
                          }
                          inst.show_fail_count = 0;
                          disarm_launch_hide(inst.pid);
                          // v28（问题 #8）：显示前剥除启动屏蔽阶段加的 WS_EX_LAYERED，
                          // 保证可见窗口 100% 为普通窗口（零 Turnstile 影响）。
                          strip_layered_exstyle(hwnd);
                          unsafe {
                            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                          }
                          inst.shown = true;
                          inst.last_applied_rect = Some(target);
                          inst.force_resync = false;
                          // v32.2：显示后再补一次 DWM 贴靠属性 + 强制重套裁剪区（Win11 上首帧合成容易绕过区域）。
                          apply_dwm_docked(hwnd);
                          reapply_dock_region_force(hwnd, crop, rw, rh);
                          inst.last_heal_at = Some(Instant::now());
                          crate::observability::log_event(
                            "INFO",
                            "fp",
                            &format!(
                              "贴靠定位（{uuid}，mode={split_mode}）：hole=({rx},{ry},{rw}x{rh}) 外框=({},{},{}x{}) crop=(l{},t{},r{},b{}) origin=({ox},{oy}) dpi={dpi}",
                              target.0, target.1, target.2, target.3, crop.l, crop.t, crop.r, crop.b
                            ),
                          );
                        } else {
                          // 区域/位置校验没过：继续隐藏并立刻重试，绝不以错位/未裁剪状态显示。
                          inst.show_fail_count = inst.show_fail_count.saturating_add(1);
                          inst.clip_applied = None;
                          inst.last_applied_rect = None;
                          fast_next = true;
                        }
                      } else {
                        inst.last_applied_rect = Some(target);
                        inst.force_resync = false;
                      }
                    } else {
                      // 节流期内：不动位置，但仍保证裁剪区域不丢。
                      let _ = ensure_dock_region(hwnd, crop, rw, rh);
                    }
                  } else if ensure_dock_region(hwnd, crop, rw, rh) {
                    // 位置没变但裁剪区丢失（被 Chromium 重置）：立即重套。限频记日志方便以后排查。
                    inst.clip_applied = Some(region_key);
                    let should_log = had_region
                      && inst
                        .last_region_relog
                        .map(|t| t.elapsed() >= Duration::from_secs(10))
                        .unwrap_or(true);
                    if should_log {
                      inst.last_region_relog = Some(Instant::now());
                      crate::observability::log_event(
                        "INFO",
                        "fp",
                        &format!("裁剪区域被重置，已重套（{uuid}，hole={rw}x{rh}）"),
                      );
                    }
                  } else {
                    inst.clip_applied = Some(region_key);
                  }
                  // v32.2（Win11 实测）：贴靠自愈——每 ~750ms 复核一次，防 Windows 11 DWM 绕过 SetWindowRgn、
                  // 或 Chromium 在 Win11 上把圆角偏好/工具栏布局改回去，导致被裁掉的浏览器白条重新露出
                  // （盖住顶栏与分屏格头、抢走鼠标的根因），并自动把内容子窗口实际偏移误差写回 crop。
                  let heal_due = inst
                    .last_heal_at
                    .map(|t| now.saturating_duration_since(t) >= Duration::from_millis(750))
                    .unwrap_or(true);
                  if heal_due && inst.shown {
                    inst.last_heal_at = Some(now);
                    apply_dwm_docked(hwnd);
                    reapply_dock_region_force(hwnd, crop, rw, rh);
                    // 只在窗口已经按当前 target 摆好之后才量误差（位置刚变/被节流推迟时不量，防误校正）。
                    if inst.last_applied_rect == Some(target) {
                      if let Some((cx, cy)) = chrome_content_screen_origin(hwnd) {
                      let dx = cx - (ox + rx);
                      let dy = cy - (oy + ry);
                      if dx.abs() > 2 || dy.abs() > 2 {
                        let nl = (crop.l + dx).clamp(0, 200);
                        let nt = (crop.t + dy).clamp(0, 400);
                        if dx.abs() <= 120
                          && dy.abs() <= 160
                          && (nl != crop.l || nt != crop.t)
                          && !inst.using_fallback_crop
                        {
                          let fixed = DockCrop {
                            l: nl,
                            t: nt,
                            r: crop.r,
                            b: crop.b,
                          };
                          inst.content_insets = Some(fixed);
                          inst.force_resync = true;
                          inst.last_applied_rect = None;
                          inst.last_pos_attempt = None;
                          fast_next = true;
                          crate::observability::log_event(
                            "INFO",
                            "fp",
                            &format!(
                              "贴靠自愈：内容子窗口偏移 (dx={dx}, dy={dy})，校正 crop l{}→{nl} t{}→{nt}（{uuid}）",
                              crop.l, crop.t
                            ),
                          );
                        }
                      }
                      }
                    }
                  }
                  // v17：确认从任务栏（含悬停缩略图）移除该窗口：仅首次目前置为“已移除”后调用。
                  if !inst.taskbar_removed {
                    let _ = taskbar_tab_action(hwnd, false);
                    inst.taskbar_removed = true;
                  }
                  to_dock_targets.push(DockTarget {
                    hwnd: inst.hwnd,
                    rx,
                    ry,
                    crop,
                    ww: outer_w,
                    hh: outer_h,
                  });
                  continue;
                }
              }
            }
            if inst.shown {
              unsafe {
                ShowWindow(hwnd, SW_HIDE);
              }
              inst.shown = false;
              inst.last_applied_rect = None;
              inst.last_pos_attempt = None;
              // v19：隐藏后重新上启动屏蔽，防止 Chrome 自己再显出来。
              arm_launch_hide_window(inst.pid, inst.hwnd);
            }
          }
          if let Ok(mut t) = dock_targets().lock() {
            *t = to_dock_targets;
          }
          for uuid in exited {
            if let Some(mut inst) = st.accounts.remove(&uuid) {
              disarm_launch_hide(inst.pid);
              let _ = inst.child.kill();
              let _ = inst.child.wait();
              // 协议授权窗口退出（完成/失败/被关）：清掉它的前端矩形记录。
              // v31.8：如果是「弹出大窗」状态被用户手动 × 关掉（auth_launch_specs 仍在，说明不是
              // close_auth_window / 取消 / 授权完成等程序主动关闭），自动收回贴靠重新拉起。
              if uuid.starts_with("auth:") {
                let acc_uuid = uuid.trim_start_matches("auth:").to_string();
                st.auth_views.remove(&acc_uuid);
                if !crate::fp_browser::NATIVE_STANDALONE_WINDOWS
                  && inst.native_window
                  && st.auth_launch_specs.contains_key(&acc_uuid)
                {
                  st.pending_native.remove(&uuid);
                  st.pending_detached.insert(uuid.clone(), false);
                  auth_redock_relaunch.push(acc_uuid);
                }
                continue;
              }
              // detached=true 的账号被用户手动点大窗 × 关闭导致进程退出：自动收回贴靠并重新拉起。
              // （休眠释放 / close_all / close_account 都会先把实例从 accounts 移除，不会走到这里。）
              // v32.3 路线B：独立原生窗口被用户手动 × 关闭 = 休眠该账号（Cookie 已由 WM_CLOSE 正常落盘），
              // 绝不再自动重拉；下次点「打开 / 置顶浏览器窗口」或点该账号时再以同一资料/FP#/代理/时区拉起。
              if inst.detached && !crate::fp_browser::NATIVE_STANDALONE_WINDOWS {
                // v31.2：原生大窗被手动关闭——同步清掉 detached/native 状态（含来源记录），
                // 只走下面的 relaunch_detached 重新贴靠，不让 watchdog_relaunch 重复拉起。
                watchdog_suppress(&uuid);
                st.pending_native.remove(&uuid);
                st.detached_origin.remove(&uuid);
                relaunch_detached.push((
                  uuid.clone(),
                  inst.provider_id.clone(),
                  inst.profile_dir.clone(),
                  inst.proxy_url.clone(),
                  inst.entry_url.clone(),
                  inst.timezone.clone(),
                  inst.launch_lang.clone(),
                ));
              }
              // v30（问题 #6）：进程已退出，锁已释放，把该账号的大体积组件/语音包缓存记入待清理。
              exited_clean_profiles.push(inst.profile_dir.clone());
            }
          }
          for uuid in sleeping {
            if let Some(inst) = st.accounts.remove(&uuid) {
              sleeping_removed.push((uuid, inst));
            }
          }
          // v30（问题 #2）：主屏应显示网页的账号（单窗 / 分屏可见格，前端已上报 hole 矩形）如果根本没有
          // 在运行的内核实例（首启崩溃或从未拉起），由轮询线程节流自动重新拉起，不再卡在白板等手动刷新。
          // v33.0 路线B：关闭独立原生浏览器窗口 = 用户主动休眠 —— 绝不因「主屏账号没有运行实例」再自动重拉。
          if !crate::fp_browser::NATIVE_STANDALONE_WINDOWS {
            let mut expected: Vec<(String, bool)> = Vec::new();
            if let Some((u, _)) = &single_phys {
              if !u.starts_with("auth:") {
                expected.push((u.clone(), true));
              }
            }
            if let Some(rects) = split_rects.as_ref() {
              for slot in st.split_slots.iter() {
                if rects.contains_key(&slot.uuid) && !slot.uuid.starts_with("auth:") {
                  expected.push((slot.uuid.clone(), false));
                }
              }
            }
            for (u, single) in expected {
              if st.accounts.contains_key(&u) {
                continue;
              }
              if watchdog_allow_action(&u, Duration::from_secs(8)) {
                watchdog_relaunch.push((u, single));
              }
            }
          }
        }
        // v30（问题 #6）：进程已退出的账号，锁已释放，立刻清理其可重新下载的大体积缓存。
        for profile_dir in exited_clean_profiles {
          auto_clean_fp_profile_after_exit(&profile_dir);
        }
        // v30（问题 #2）：主屏账号没有运行中的内核实例 → 自动重新拉起（节流 8 秒一次）。
        if let Some(app) = app_opt.clone() {
          // v31（需求 2）：主屏账号实例存在但 4 秒仍贴不出来（白板）→ 优雅关掉后按「已上报 hole」重新拉起，
          // 与用户手动点「刷新」走同一条已验证可用的启动/贴靠路径（单屏仍然零 CDP）。
          for (uuid, provider_id) in unshown_relaunch {
            let app_c = app.clone();
            tauri::async_runtime::spawn(async move {
              // v31.7：协议授权窗口（auth:<uuid>）不能走下面「sleep + ensure_fp_account_running」：
              // 授权实例的 provider_id 为空，ensure_fp_account_running 会直接失败，而且会把授权窗口误杀。
              // 4 秒仍未贴出时先把卡住的旧实例优雅关掉（保留 auth_launch_specs 里的授权 URL / 代理 / 资料目录
              // 与前端 auth_views 矩形），再用 reload_auth_window 重新拉起授权窗口并自愈。
              if uuid.starts_with("auth:") {
                let acc_uuid = uuid.trim_start_matches("auth:").to_string();
                crate::observability::log_event(
                  "WARN",
                  "fp",
                  &format!("白板自愈：协议授权窗口长时间贴靠未显示，重新拉起授权窗口（{acc_uuid}）"),
                );
                let _ = crate::fp_browser::sleep_account_sync(&uuid);
                if let Err(err) =
                  crate::fp_browser::reload_auth_window(&app_c, &acc_uuid, false).await
                {
                  crate::observability::log_event(
                    "WARN",
                    "fp",
                    &format!("授权窗口白板自愈重新拉起失败（{acc_uuid}）：{err}"),
                  );
                } else {
                  let _ = app_c.emit("fp-layout-resync", serde_json::json!({ "uuid": acc_uuid }));
                }
                return;
              }
              let Some(mgr) = app_c
                .try_state::<std::sync::Arc<crate::session_manager::SessionManager>>()
                .map(|s| s.inner().clone())
              else {
                return;
              };
              crate::observability::log_event(
                "WARN",
                "fp",
                &format!(
                  "白板自愈：主屏账号长时间贴靠未显示，自动重启内核重新拉起（{provider_id} / {uuid}）"
                ),
              );
              let _ = crate::fp_browser::sleep_account_sync(&uuid);
              let single_screen = crate::fp_browser::split_mode() <= 1;
              if let Err(err) = mgr
                .ensure_fp_account_running(&app_c, &provider_id, &uuid, single_screen)
                .await
              {
                crate::observability::log_event(
                  "WARN",
                  "fp",
                  &format!("白板自愈重新拉起失败（{provider_id} / {uuid}）：{err}"),
                );
              } else {
                let _ = app_c.emit("fp-layout-resync", serde_json::json!({ "uuid": uuid }));
              }
            });
          }
          for acc_uuid in auth_redock_relaunch {
            let app_c = app.clone();
            tauri::async_runtime::spawn(async move {
              crate::observability::log_event(
                "INFO",
                "fp",
                &format!("协议授权大窗被手动关闭，自动收回贴靠并重新拉起（{acc_uuid}）"),
              );
              if let Err(err) =
                crate::fp_browser::reload_auth_window(&app_c, &acc_uuid, false).await
              {
                crate::observability::log_event(
                  "WARN",
                  "fp",
                  &format!("授权大窗关闭后自动收回贴靠失败（{acc_uuid}）：{err}"),
                );
              }
              let _ = app_c.emit("fp-auth-redocked", serde_json::json!({ "uuid": acc_uuid }));
            });
          }
          for (uuid, single_screen) in watchdog_relaunch {
            let app_c = app.clone();
            tauri::async_runtime::spawn(async move {
              let Some(mgr) = app_c
                .try_state::<std::sync::Arc<crate::session_manager::SessionManager>>()
                .map(|s| s.inner().clone())
              else {
                return;
              };
              let provider_opt = {
                let locked = mgr.inner.lock().await;
                locked
                  .store
                  .accounts
                  .iter()
                  .find(|a| a.uuid == uuid)
                  .map(|a| a.provider_id.as_str().to_string())
              };
              let Some(provider_id) = provider_opt else {
                return;
              };
              crate::observability::log_event(
                "INFO",
                "fp",
                &format!("主屏账号内核实例缺失，自动重新拉起（{provider_id} / {uuid}，single={single_screen}）"),
              );
              if let Err(err) = mgr
                .ensure_fp_account_running(&app_c, &provider_id, &uuid, single_screen)
                .await
              {
                crate::observability::log_event(
                  "WARN",
                  "fp",
                  &format!("主屏账号自动重拉失败（{provider_id} / {uuid}）：{err}"),
                );
              }
            });
          }
        }
        // v28（问题 #7）：不在主屏显示的账号页立即优雅关闭（WM_CLOSE 刷 Cookie，超时再强杀）。
        // v29（问题 #4）：后台异步回收，不阻塞轮询线程（0ms 返回，后台小线程等 WM_CLOSE 刷盘）。
        for (uuid, inst) in sleeping_removed {
          let elapsed_ms = inst.launched_at.elapsed().as_millis();
          terminate_chrome_gracefully(inst, false);
          crate::observability::log_event(
            "INFO",
            "fp",
            &format!("非主屏账号浏览器已自动关闭（{uuid}，已运行 {elapsed_ms}ms）"),
          );
        }
        // v13：异步下发 CDP 等比缩放适配（拆到状态锁外，避免阻塞 33ms 轮询）。
        for (uuid, port, pid, profile_dir, target_id, fit_viewport, old_script_id, mark_viewport) in
          viewport_updates
        {
          tauri::async_runtime::spawn(async move {
            let fp_profile = profile_dir.join("fp-chromium");
            let port = effective_cdp_port(port, &fp_profile);
            let (ok, new_script_id) = cdp_apply_fit(
              pid,
              port,
              &fp_profile,
              target_id.as_deref(),
              fit_viewport,
              old_script_id,
            )
            .await;
            let mut st = lock_state();
            if let Some(inst) = st.accounts.get_mut(&uuid) {
              inst.viewport_inflight = false;
              if ok {
                // 记下「本帧期望尺寸」（宽屏单窗清除脚本时 fit_viewport 为 None，但 mark_viewport 仍为当前尺寸）。
                inst.viewport_applied = mark_viewport;
                inst.fit_script_id = new_script_id;
              }
            }
          });
        }
        // 弹出大窗被用户关闭：自动收回贴靠（detached 复位为 false）并重新拉起该账号 fingerprint-chromium，
        // 同时通知前端顶栏按钮恢复为「弹出大窗」。
        if let Some(app) = app_opt.clone() {
          for (uuid, provider_id, profile_dir, proxy_url, entry_url, timezone, launch_lang) in relaunch_detached {
            let app_c = app.clone();
            tauri::async_runtime::spawn(async move {
              let Some(chrome) = resolve_chrome(&profile_dir) else {
                return;
              };
              let Ok(url) = url::Url::parse(&entry_url) else {
                return;
              };
              let proxy = proxy_url.as_deref().and_then(|s| url::Url::parse(s).ok());
              {
                let mut st = lock_state();
                st.pending_detached.insert(uuid.clone(), false);
                st.pending_native.remove(&uuid);
                st.detached_origin.remove(&uuid);
              }
              let auto = lock_state().auto_approve_enabled;
              // v16：重新拉起时若当前处于分屏模式则启用 CDP（需要网页缩放适配），否则不带调试端口。
              let relaunch_split = lock_state().split_mode > 1;
              if launch_account_page(
                &app_c,
                &uuid,
                &provider_id,
                &profile_dir,
                proxy.as_ref(),
                url.as_str(),
                &[],
                &chrome,
                auto,
                relaunch_split,
                false,
                timezone.as_deref(),
                launch_lang.as_deref(),
              )
              .await
              .is_ok()
              {
                crate::observability::log_event(
                  "INFO",
                  "fp",
                  &format!("弹出大窗被关闭，已自动收回贴靠并重新拉起指纹浏览器（{uuid}）"),
                );
                let _ = app_c.emit(
                  "fp-detached-reset",
                  serde_json::json!({ "uuid": uuid, "providerId": provider_id }),
                );
                if let Some(mgr) =
                  app_c.try_state::<std::sync::Arc<crate::session_manager::SessionManager>>()
                {
                  let mgr = mgr.inner().clone();
                  mgr.recompute_desktop_bounds(&app_c).await;
                }
              }
            });
          }
        }
        // 每 ~10 秒检测一次指纹浏览器 Cookie 变化，有变化时回写到账号导入存储（协议聊天登录态）。
        if let Some(app) = app_opt {
          for (uuid, port, pid, provider_id, profile_dir, target_id, expected_fp, epoch) in to_check {
            let app_task = app.clone();
            tauri::async_runtime::spawn(async move {
              let fp_profile = profile_dir.join("fp-chromium");
              // v27（问题 #1）：以 DevToolsActivePort 实际监听端口为准（Chromium 159 端口回退）。
              let actual_port = if port != 0 {
                effective_cdp_port(port, &fp_profile)
              } else {
                0
              };
              // v23/v24：带 CDP 实例取完整 CDP Cookie（权威，先校验端口归属）；零 CDP 实例从磁盘解密，
              // v27：只要目标服务域名内至少解出一个认证 Cookie 就按 merge-only 合并同步，
              // 不因个别无关/辅助 Cookie 的 v20/v24 或解密失败整批放弃（WARN 记录跳过统计）。
              let mut cdp_read_failed = false;
              let (specs, authoritative, usable) = if actual_port != 0 {
                match cdp_fetch_cookies(pid, actual_port, &fp_profile, target_id.as_deref()).await {
                  Ok(s) => {
                    if actual_port != port {
                      let mut st = lock_state();
                      if let Some(inst) = st.accounts.get_mut(&uuid) {
                        if inst.pid == pid {
                          inst.cdp_port = actual_port;
                        }
                      }
                    }
                    (s, true, true)
                  }
                  Err(err) => {
                    cdp_read_failed = true;
                    crate::observability::log_event(
                      "WARN",
                      "cookie",
                      &format!("CDP 读取 Cookie 失败（{provider_id} / {uuid}）：{err}"),
                    );
                    (Vec::new(), true, false)
                  }
                }
              } else {
                match read_fp_chromium_cookies_from_disk(&profile_dir, &provider_id) {
                  Ok(read) if read.is_usable() => {
                    if !read.is_complete() {
                      crate::observability::log_event(
                        "WARN",
                        "cookie",
                        &format!(
                          "磁盘 Cookie 快照不完整但含有效认证 Cookie，按 merge-only 合并同步（{provider_id} / {uuid}：目标域 v20={} 解密失败={}，已解密 {} 条）",
                          read.v20_skipped, read.failed_decrypt, read.specs.len()
                        ),
                      );
                    }
                    (read.specs, false, true)
                  }
                  Ok(read) => {
                    crate::observability::log_event(
                      "WARN",
                      "cookie",
                      &format!(
                        "磁盘 Cookie 快照缺少可解密的认证 Cookie（{provider_id} / {uuid}：目标域 v20={} 解密失败={}），跳过一次回写",
                        read.v20_skipped, read.failed_decrypt
                      ),
                    );
                    (Vec::new(), false, false)
                  }
                  Err(err) => {
                    crate::observability::log_event(
                      "WARN",
                      "cookie",
                      &format!("读取磁盘 Cookie 失败（{provider_id} / {uuid}）：{err}"),
                    );
                    (Vec::new(), false, false)
                  }
                }
              };
              let filtered = if usable {
                filter_cookies_for_provider(&specs, &provider_id)
              } else {
                Vec::new()
              };
              let filtered = if !authoritative
                && !filtered
                  .iter()
                  .any(|c| crate::platform::is_auth_cookie_name(&c.name))
              {
                Vec::new()
              } else {
                filtered
              };
              if !filtered.is_empty() && cookie_session_epoch(&uuid) == epoch {
                let fp = cookie_specs_fingerprint(&filtered);
                let has_auth_cookie = filtered
                  .iter()
                  .any(|c| crate::platform::is_auth_cookie_name(&c.name));
                let mgr_opt = app_task
                  .try_state::<std::sync::Arc<crate::session_manager::SessionManager>>()
                  .map(|s| s.inner().clone());
                let mut auth_not_authed = false;
                let mut auth_state_unknown = false;
                if let Some(mgr_ref) = &mgr_opt {
                  let locked = mgr_ref.inner.lock().await;
                  auth_not_authed = locked
                    .store
                    .accounts
                    .iter()
                    .find(|a| a.provider_id.as_str() == provider_id.as_str() && a.uuid == uuid)
                    .map(|a| {
                      // v28（问题 #3）：Unknown 账号在解出认证 Cookie 前不提前校验登录态。
                      auth_state_unknown = a.auth_state == crate::storage::AuthState::Unknown;
                      a.auth_state != crate::storage::AuthState::Authenticated
                    })
                    .unwrap_or(false);
                }
                let (changed, auth_refresh_pending) = {
                  let st = lock_state();
                  st.accounts
                    .get(&uuid)
                    .map(|i| {
                      (
                        i.cookie_fingerprint == expected_fp && i.cookie_fingerprint != fp,
                        i.auth_refresh_fp != fp,
                      )
                    })
                    .unwrap_or((false, false))
                };
                if let Some(mgr) = mgr_opt {
                  if changed {
                    if mgr
                      .sync_cookies_to_account(
                        &app_task,
                        &provider_id,
                        &uuid,
                        filtered.clone(),
                        authoritative,
                      )
                      .await
                      .is_ok()
                      && cookie_session_epoch(&uuid) == epoch
                    {
                      write_cookie_sync_marker(&profile_dir, &filtered);
                      {
                        let mut st = lock_state();
                        if let Some(inst) = st.accounts.get_mut(&uuid) {
                          inst.cookie_fingerprint = fp.clone();
                          if has_auth_cookie || !auth_state_unknown {
                            inst.auth_refresh_fp = fp;
                          }
                        }
                      }
                      // v28（问题 #3）：账号仍为 Unknown 且本次未解出任何认证 Cookie 时，
                      // 绝不触发登录态校验（Chromium 可能还在把登录 Cookie 刷入磁盘），
                      // 避免提前变红显示「登录态失效，请重登」。
                      if has_auth_cookie || !auth_state_unknown {
                        refresh_auth_after_cookie_sync(&app_task, &mgr, &provider_id, &uuid);
                      }
                    }
                  } else if auth_not_authed
                    && has_auth_cookie
                    && auth_refresh_pending
                    && cookie_session_epoch(&uuid) == epoch
                  {
                    // v27（问题 #2）：指纹未变但账号仍非 Authenticated 且已读到有效认证 Cookie：
                    // 每个 Cookie 指纹只补触发一次登录态刷新，避免首次登录/导入后卡在 Unknown。
                    {
                      let mut st = lock_state();
                      if let Some(inst) = st.accounts.get_mut(&uuid) {
                        inst.auth_refresh_fp = fp;
                      }
                    }
                    refresh_auth_after_cookie_sync(&app_task, &mgr, &provider_id, &uuid);
                  }
                }
              }
              let mut st = lock_state();
              if let Some(inst) = st.accounts.get_mut(&uuid) {
                inst.cookie_sync_inflight = false;
                if cdp_read_failed {
                  // v29（问题 #3）：刚拉起/刷新时 CDP 可能尚未就绪，~3 秒后重试一次，
                  // 让分屏（带 CDP）实例也能尽快刷新登录态而不必苦等 10 秒。
                  inst.last_cookie_check_at = Instant::now()
                    - Duration::from_secs(FP_COOKIE_SYNC_INTERVAL_SECS)
                    + Duration::from_secs(3);
                }
              }
            });
          }
        }
        // v33.2：运行中网页窗口集合变化时通知前端（侧栏蓝条 / 折叠态等即时刷新，集合未变时零开销）。
        notify_running_web_changed();
        wait_ms = if fast_next { 8 } else { FP_POLL_INTERVAL_MS };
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
    expected_pid: u32,
    port: u16,
    fp_profile: &Path,
    preferred_target: Option<&str>,
  ) -> Option<(String, String)> {
    // v24：连接前先校验端口确实由该账号的浏览器进程监听，避免本机无关进程抢占端口冒充 CDP。
    verify_cdp_owner(expected_pid, port, fp_profile).ok()?;
    let list_url = format!("http://127.0.0.1:{port}/json/list");
    let resp = client.get(&list_url).send().await.ok()?;
    let val = resp.json::<serde_json::Value>().await.ok()?;
    let arr = val.as_array()?;
    let mut chosen: Option<(String, String)> = None;
    let mut initial_page: Option<(String, String)> = None;
    let mut fallback: Option<(String, String)> = None;
    for item in arr {
      let id = item
        .get("id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
      let Some(ws) = item.get("webSocketDebuggerUrl").and_then(|v| v.as_str()) else {
        continue;
      };
      if !is_loopback_cdp_ws_url(ws, port) {
        continue;
      }
      let ty = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
      if ty == "page" {
        if preferred_target == Some(id.as_str()) {
          return Some((id, ws.to_string()));
        }
        let url = item.get("url").and_then(|v| v.as_str()).unwrap_or("");
        if initial_page.is_none() && (url.starts_with("data:") || url.starts_with("about:")) {
          initial_page = Some((id.clone(), ws.to_string()));
        }
        if chosen.is_none() {
          chosen = Some((id, ws.to_string()));
        }
      } else if fallback.is_none()
        && !matches!(ty, "service_worker" | "worker" | "background_page" | "iframe")
      {
        fallback = Some((id, ws.to_string()));
      }
    }
    // `--app=data:text/html,` 纯网页模式下页面 target 同样是 type=page；优先选中初始的
    // data:/about: 空白页 target，万一某些版本标记为 tab/webview，仍可回到 fallback
    // 以保证 CDP 注入 Cookie / Page.navigate 正常。
    initial_page.or(chosen).or(fallback)
  }

  /// 对运行中的指纹浏览器页面更新自动审批开关：替换新文档注入脚本并立即生效。
  async fn cdp_apply_auto_approve(
    client: &reqwest::Client,
    expected_pid: u32,
    port: u16,
    fp_profile: &Path,
    preferred_target: Option<&str>,
    old_script_id: Option<&str>,
    enabled: bool,
  ) -> Option<(String, Option<String>)> {
    let (target_id, ws_url) =
      cdp_pick_page(client, expected_pid, port, fp_profile, preferred_target).await?;
    let (mut ws, _) = tokio_tungstenite::connect_async(ws_url.as_str())
      .await
      .ok()?;
    // v16：绝不调用 Runtime.enable（Cloudflare Turnstile 会通过 Error.stack 检测 CDP Runtime.enable）；
    // Page.addScriptToEvaluateOnNewDocument / Runtime.evaluate 等命令无需 Page.enable 即可执行，
    // 因此这里不调用 Page.enable，也不开启任何事件域，用完立即短连接关闭。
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

  /// v14：网页自适应缩放参数。
  /// - 最小缩放比例（4 分屏极窄格子 + 固定 640/886px 宽的页面时的底板）；
  /// - 页面「自然需要宽度」超过窗口实际视口宽度时才缩放（响应式页面如 Hark 保持 1:1 铺满格子）；
  /// - 不使用固定 760 基准，避免 4 分屏把 Hark 缩成一小块；
  /// - 缩放后强制横向回到最左（scrollLeft=0 且 overflow-x:hidden），绝不因横向溢出/滚动而切掉左边缘文字。
  const FIT_MIN_SCALE: f64 = 0.35;

  /// 清除网页上的缩放/旧版 transform 覆盖（恢复 1:1），并清掉 v13 遗留的 overflow-x 锁定。
  fn fit_reset_js() -> &'static str {
    "(() => { try { const de = document.documentElement; if (de) { de.style.removeProperty('zoom'); de.style.removeProperty('overflow-x'); de.style.transform = ''; de.style.transformOrigin = ''; de.scrollLeft = 0; } if (document.body) document.body.scrollLeft = 0; window.__wxFitZoom = 1; window.__wxFitZ = 1; } catch (_) {} })()"
  }

  /// v14：自适应等比缩放脚本（注入到页面根元素 CSS zoom，不触碰 screen.* / devicePixelRatio 指纹）。
  /// 逻辑：先撤掉旧 zoom 并量出页面在 1:1 下的自然宽度 needW = max(innerWidth, html.scrollWidth, body.scrollWidth)；
  /// 若 needW > innerWidth + 2，则 z = clamp(innerWidth / needW, 0.35, 1.0)，把整页等比缩进窗口；
  /// 否则保持 1:1（清除 zoom）。缩放后把横向滚动强制回 0 并加 overflow-x:hidden。
  /// 同时存为 window.__wxFitApply，后续窗口尺寸变化可直接调用；新文档（跳转/刷新）由
  /// Page.addScriptToEvaluateOnNewDocument 重新执行本脚本。
  fn fit_apply_js(hole_css_w: i32) -> String {
    let template = r#"(() => {
  try {
    window.__wxFitHoleW = __HOLE_W__;
    window.__wxFitApply = function(holeW) {
      try {
        var de = document.documentElement;
        if (!de) return;
        var body = document.body;
        var prev = typeof window.__wxFitZ === 'number' ? window.__wxFitZ : 1;
        if (prev !== 1) {
          de.style.removeProperty('zoom');
          de.style.removeProperty('overflow-x');
        }
        var vw = Math.max(1, window.innerWidth || holeW || 1);
        var sw = de.scrollWidth || 0;
        if (body) sw = Math.max(sw, body.scrollWidth || 0, body.offsetWidth || 0);
        var needW = Math.max(vw, sw);
        var z = 1;
        if (needW > vw + 2) {
          z = vw / needW;
          if (z < __MIN_SCALE__) z = __MIN_SCALE__;
          if (z > 1) z = 1;
        }
        z = Math.round(z * 1000) / 1000;
        window.__wxNaturalW = needW;
        window.__wxFitZ = z;
        window.__wxFitZoom = z;
        if (z < 0.999) {
          de.style.setProperty('zoom', String(z), 'important');
          de.style.setProperty('overflow-x', 'hidden', 'important');
        } else {
          de.style.removeProperty('zoom');
          de.style.removeProperty('overflow-x');
        }
        try { window.scrollTo(0, window.scrollY || window.pageYOffset || 0); } catch (e1) {}
        try { de.scrollLeft = 0; if (body) body.scrollLeft = 0; } catch (e2) {}
      } catch (e) {}
    };
    var apply = function() { try { window.__wxFitApply(window.__wxFitHoleW); } catch (e) {} };
    apply();
    try {
      if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', apply, { once: true });
      window.addEventListener('load', apply, { once: true });
      setTimeout(apply, 350);
      setTimeout(apply, 1500);
    } catch (e) {}
  } catch (e) {}
})()"#;
    template
      .replace("__HOLE_W__", &hole_css_w.to_string())
      .replace("__MIN_SCALE__", &format!("{:.3}", FIT_MIN_SCALE))
  }

  /// v14：通过本地 CDP 向页面下发/清除「自适应等比缩放」。
  /// - Some((hole_w, hole_h))：立即 Runtime.evaluate 执行自适应脚本，并注册为
  ///   新文档（跳转/刷新）脚本；页面自身装得下时它会保持 1:1。
  /// - None：弹出大窗 / 隐藏 / 切回原生，移除脚本并清除 zoom 恢复 1:1。
  /// 返回 (是否成功, 新的新文档脚本 identifier)。
  async fn cdp_apply_fit(
    expected_pid: u32,
    port: u16,
    fp_profile: &Path,
    preferred_target: Option<&str>,
    fit: Option<(i32, i32)>,
    old_script_id: Option<String>,
  ) -> (bool, Option<String>) {
    let Ok(client) = reqwest::Client::builder()
      .no_proxy()
      .timeout(Duration::from_millis(1200))
      .build()
    else {
      return (false, old_script_id);
    };
    let Some((_target, ws_url)) =
      cdp_pick_page(&client, expected_pid, port, fp_profile, preferred_target).await
    else {
      return (false, old_script_id);
    };
    let Ok((mut ws, _)) = tokio_tungstenite::connect_async(ws_url.as_str()).await else {
      return (false, old_script_id);
    };
    // v16：不调用 Page.enable / Runtime.enable，只发必要的单次命令，用完立即关闭 WebSocket（短连接）。
    // 清掉 v12 可能残留的 deviceMetrics 覆盖（若从旧版热更新过来）。
    let _ = cdp_call(
      &mut ws,
      2,
      "Emulation.clearDeviceMetricsOverride",
      serde_json::json!({}),
    )
    .await;
    if let Some(old) = old_script_id {
      let _ = cdp_call(
        &mut ws,
        3,
        "Page.removeScriptToEvaluateOnNewDocument",
        serde_json::json!({ "identifier": old }),
      )
      .await;
    }
    let (ok, new_id) = match fit {
      Some((hole_w, _hole_h)) => {
        let js = fit_apply_js(hole_w);
        let applied = cdp_call(
          &mut ws,
          4,
          "Runtime.evaluate",
          serde_json::json!({ "expression": js, "returnByValue": false }),
        )
        .await
        .is_ok();
        let mut script_id: Option<String> = None;
        if let Ok(res) = cdp_call(
          &mut ws,
          5,
          "Page.addScriptToEvaluateOnNewDocument",
          serde_json::json!({ "source": js }),
        )
        .await
        {
          script_id = res
            .get("identifier")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        }
        (applied, script_id)
      }
      None => {
        let reset = cdp_call(
          &mut ws,
          4,
          "Runtime.evaluate",
          serde_json::json!({ "expression": fit_reset_js(), "returnByValue": false }),
        )
        .await
        .is_ok();
        (reset, None)
      }
    };
    let _ = ws.close(None).await;
    (ok, new_id)
  }

  /// v39.7.3：关闭白板兜底的「自动结束 chrome.exe + 等 120ms + 重新拉起内核窗口」。
  /// 旧行为会在用户正在网页窗口登录 / 过人机验证时被悄悄重启，直接把会话与登录流程打断。
  /// 现在仅记录 WARN 日志，提示用户手动刷新或重新打开该账号窗口，不再自动重启 chrome.exe。
  #[allow(clippy::too_many_arguments)]
  fn restart_account_direct_after_bootstrap(
    _app: &AppHandle,
    _expected_pid: u32,
    uuid: &str,
    _provider_id: &str,
    _account_profile_dir: &Path,
    _chrome: &Path,
    _proxy_url: Option<&url::Url>,
    _entry_url: &str,
  ) {
    crate::observability::log_event(
      "WARN",
      "fp",
      &format!(
        "白板兜底已关闭：CDP 引导后页面仍为空白（{uuid}），未自动重启 chrome.exe，请在网页窗口手动刷新或重新打开该账号窗口"
      ),
    );
  }

  /// v16：只在确实需要时做一次短连接 CDP 引导（写入待同步 Cookie / 开启自动审批）；
  /// 普通启动（无需写 Cookie、自动审批关闭）直接以 `--app=<entry_url>` 打开，完全不碰 CDP，
  /// 不调用 `Page.enable` / `Network.enable` / `Runtime.enable`，避免被 Cloudflare Turnstile 判为自动化。
  /// `navigate`：仅当窗口以 `--app=data:text/html,` 空白页启动（需要先写 Cookie 再跳转）时为 true。
  /// v27（问题 #1）：以 `<fp-chromium>/DevToolsActivePort` 实际监听端口为准（Chromium 159 端口回退），
  /// 放宽端口归属校验；失败全部写 WARN 日志；Page.navigate 后确认离开 about:blank，失败则直接重启兜底。
  #[allow(clippy::too_many_arguments)]
  async fn cdp_bootstrap(
    app: &AppHandle,
    expected_pid: u32,
    requested_port: u16,
    entry_url: &str,
    cookie_values: Vec<serde_json::Value>,
    fp_profile: &Path,
    account_profile_dir: &Path,
    provider_id: &str,
    chrome: &Path,
    proxy_url: Option<&url::Url>,
    marker_value: Option<String>,
    uuid: &str,
    navigate: bool,
    inject_auto_approve: bool,
  ) {
    let Ok(client) = reqwest::Client::builder()
      .no_proxy()
      .timeout(Duration::from_millis(1200))
      .build()
    else {
      crate::observability::log_event(
        "WARN",
        "fp",
        &format!("CDP 引导创建客户端失败（{uuid}）"),
      );
      return;
    };
    let mut ws_url: Option<String> = None;
    let mut page_target_id: Option<String> = None;
    let mut effective_port: u16 = requested_port;
    let mut last_fail = String::from("CDP 尚未就绪");
    for _ in 0..80 {
      let actual_port = effective_cdp_port(requested_port, fp_profile);
      effective_port = actual_port;
      if let Err(err) = verify_cdp_owner(expected_pid, actual_port, fp_profile) {
        last_fail = err;
        tokio::time::sleep(Duration::from_millis(200)).await;
        continue;
      }
      let list_url = format!("http://127.0.0.1:{actual_port}/json/list");
      if let Ok(resp) = client.get(&list_url).send().await {
        if let Ok(val) = resp.json::<serde_json::Value>().await {
          if let Some(arr) = val.as_array() {
            let mut fallback: Option<(String, Option<String>)> = None;
            // 优先选中 `--app=data:text/html,` 的初始空白页 target（data:/about:），
            // 避免同一 profile 恢复出其他页面 target 时 Page.navigate 写错窗口。
            let mut initial_page: Option<(String, Option<String>)> = None;
            for item in arr {
              let Some(u) = item.get("webSocketDebuggerUrl").and_then(|v| v.as_str()) else {
                continue;
              };
              if !is_loopback_cdp_ws_url(u, actual_port) {
                continue;
              }
              let ty = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
              let id = item
                .get("id")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
              // `--app=data:text/html,` 纯网页 App 窗口的页面 target 同样为 type=page，
              // 可直接用 Page.navigate 跳到 entry_url；若遇到 tab/webview 等标记则用 fallback 兼容。
              if ty == "page" {
                let url = item.get("url").and_then(|v| v.as_str()).unwrap_or("");
                if initial_page.is_none()
                  && (url.starts_with("data:") || url.starts_with("about:"))
                {
                  initial_page = Some((u.to_string(), id.clone()));
                }
                if ws_url.is_none() {
                  ws_url = Some(u.to_string());
                  page_target_id = id.clone();
                }
              }
              if ty != "page"
                && fallback.is_none()
                && !matches!(ty, "service_worker" | "worker" | "background_page" | "iframe")
              {
                fallback = Some((u.to_string(), id));
              }
            }
            if let Some((u, id)) = initial_page {
              ws_url = Some(u);
              page_target_id = id;
            }
            if ws_url.is_none() {
              if let Some((u, id)) = fallback {
                ws_url = Some(u);
                page_target_id = id;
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
      crate::observability::log_event(
        "WARN",
        "fp",
        &format!(
          "CDP 引导未能连接（{uuid}，port={effective_port}）：{last_fail}"
        ),
      );
      restart_account_direct_after_bootstrap(
        app,
        expected_pid,
        uuid,
        provider_id,
        account_profile_dir,
        chrome,
        proxy_url,
        entry_url,
      );
      return;
    };
    let target_id_for_ws = page_target_id;
    let Ok((mut ws, _)) = tokio_tungstenite::connect_async(ws_url.as_str()).await else {
      crate::observability::log_event(
        "WARN",
        "fp",
        &format!("CDP WebSocket 连接失败（{uuid}，port={effective_port}）"),
      );
      restart_account_direct_after_bootstrap(
        app,
        expected_pid,
        uuid,
        provider_id,
        account_profile_dir,
        chrome,
        proxy_url,
        entry_url,
      );
      return;
    };
    let target_id: Option<String> = target_id_for_ws.clone();
    // v16：不调用 Network.enable / Page.enable（Network.setCookies 等命令无需 enable 即可用）。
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
    // v16：自动审批脚本只在开关开启时才注入（关闭时彻底不往页面里塞任何脚本/全局变量，
    // 避免干扰 Hark 登录页的 Cloudflare Turnstile 校验）。
    let mut script_id: Option<String> = None;
    if inject_auto_approve {
      let auto_approve_now = lock_state().auto_approve_enabled;
      if auto_approve_now {
        let init_js = crate::session_manager::build_fp_auto_approve_init_script(true);
        script_id = match cdp_call(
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
      }
    }
    if target_id.is_some() || script_id.is_some() || effective_port != requested_port {
      let mut st = lock_state();
      if let Some(inst) = st.accounts.get_mut(uuid) {
        if inst.pid == expected_pid {
          if effective_port != requested_port {
            inst.cdp_port = effective_port;
          }
          if target_id.is_some() {
            inst.target_id = target_id.clone();
          }
          if let Some(sid) = script_id.clone() {
            inst.script_id = Some(sid);
          }
        }
      }
    }
    let mut navigate_ok = true;
    if navigate {
      match cdp_call(
        &mut ws,
        6,
        "Page.navigate",
        serde_json::json!({ "url": entry_url }),
      )
      .await
      {
        Err(err) => {
          navigate_ok = false;
          crate::observability::log_event(
            "WARN",
            "fp",
            &format!("CDP Page.navigate 失败（{uuid}）：{err}"),
          );
        }
        Ok(_) => {
          // v27（问题 #1）：轮询 /json/list 确认目标页面已经离开 about:blank / data: 白板。
          let mut reached = false;
          for _ in 0..40 {
            tokio::time::sleep(Duration::from_millis(250)).await;
            let list_url = format!("http://127.0.0.1:{effective_port}/json/list");
            if let Ok(resp) = client.get(&list_url).send().await {
              if let Ok(val) = resp.json::<serde_json::Value>().await {
                if let Some(arr) = val.as_array() {
                  let matched = arr.iter().any(|item| {
                    let ty = item.get("type").and_then(|v| v.as_str()).unwrap_or("");
                    if ty != "page" {
                      return false;
                    }
                    if let Some(tid) = target_id.as_deref() {
                      if item.get("id").and_then(|v| v.as_str()) != Some(tid) {
                        return false;
                      }
                    }
                    let url = item.get("url").and_then(|v| v.as_str()).unwrap_or("");
                    !url.is_empty()
                      && !url.starts_with("about:")
                      && !url.starts_with("data:")
                  });
                  if matched {
                    reached = true;
                    break;
                  }
                }
              }
            }
          }
          if !reached {
            navigate_ok = false;
            crate::observability::log_event(
              "WARN",
              "fp",
              &format!(
                "CDP 导航后页面仍停留在 about:blank（{uuid}，port={effective_port}）"
              ),
            );
          }
        }
      }
    }
    let _ = ws.close(None).await;
    if navigate_ok && injected {
      if let Some(marker) = marker_value {
        let path = fp_profile.join(".command_room_cookie_sync");
        let _ = std::fs::write(path, marker);
      }
    }
    if !navigate_ok {
      restart_account_direct_after_bootstrap(
        app,
        expected_pid,
        uuid,
        provider_id,
        account_profile_dir,
        chrome,
        proxy_url,
        entry_url,
      );
    }
  }

  // ---------- Cookie 自动回写（指纹浏览器 → 账号导入存储 / 协议聊天登录态） ----------

  fn provider_cookie_hosts(provider_id: &str) -> Vec<String> {
    crate::providers::ProviderId::parse(provider_id)
      .and_then(|pid| crate::providers::resolve_provider(&pid))
      .map(|spec| spec.cookie_hosts())
      .unwrap_or_default()
  }

  /// 按服务允许的域名过滤 Cookie（与 platform::read_windows_cookie_specs 的 host_matches 规则一致）。
  fn filter_cookies_for_provider(
    specs: &[ImportedCookieSpec],
    provider_id: &str,
  ) -> Vec<ImportedCookieSpec> {
    let hosts = provider_cookie_hosts(provider_id);
    specs
      .iter()
      .filter(|spec| {
        let host = spec.domain.trim().trim_start_matches('.').to_ascii_lowercase();
        if host.is_empty() {
          return false;
        }
        hosts.is_empty()
          || hosts
            .iter()
            .any(|allowed| crate::providers::host_matches(&host, allowed))
      })
      .cloned()
      .collect()
  }

  /// Cookie 语义指纹（排序后忽略顺序与过期时间细微漂移），用于判断是否有实际变化。
  fn cookie_specs_fingerprint(specs: &[ImportedCookieSpec]) -> String {
    let mut parts: Vec<String> = specs
      .iter()
      .map(|s| {
        let path_trim = s.path.trim();
        let path = if path_trim.is_empty() { "/" } else { path_trim };
        format!(
          "{}|{}|{}|{}|{}|{}|{}",
          s.name,
          s.domain.trim().trim_start_matches('.').to_ascii_lowercase(),
          path,
          s.value,
          if s.secure { 1 } else { 0 },
          if s.http_only { 1 } else { 0 },
          s.same_site.as_deref().unwrap_or("")
        )
      })
      .collect();
    parts.sort();
    fnv_hash(&parts.join("\n"))
  }

  /// 用最新回写的 Cookie 刷新 `.command_room_cookie_sync` 标记，
  /// 使下次拉起该账号指纹浏览器时不会再用旧的 WebView2 Cookie 覆盖回去。
  fn write_cookie_sync_marker(profile_dir: &Path, specs: &[ImportedCookieSpec]) {
    let cookie_values: Vec<serde_json::Value> =
      specs.iter().filter_map(cookie_to_cdp).collect();
    let marker = fnv_hash(&serde_json::to_string(&cookie_values).unwrap_or_default());
    let path = profile_dir.join("fp-chromium").join(".command_room_cookie_sync");
    let _ = std::fs::write(path, marker);
  }

  /// 通过 CDP `Network.getAllCookies` 拉取指纹浏览器当前的全部 Cookie 并转为导入格式。
  async fn cdp_fetch_cookies(
    expected_pid: u32,
    port: u16,
    fp_profile: &Path,
    preferred_target: Option<&str>,
  ) -> Result<Vec<ImportedCookieSpec>, String> {
    let client = reqwest::Client::builder()
      .no_proxy()
      .timeout(Duration::from_millis(1500))
      .build()
      .map_err(|e| format!("创建 CDP 客户端失败: {e}"))?;
    let (target_id, ws_url) =
      cdp_pick_page(&client, expected_pid, port, fp_profile, preferred_target)
      .await
      .ok_or_else(|| "CDP 页面不可用（端口归属校验未通过或未就绪）".to_string())?;
    let _ = target_id;
    let (mut ws, _) = tokio_tungstenite::connect_async(ws_url.as_str())
      .await
      .map_err(|e| format!("CDP 连接失败: {e}"))?;
    let res = cdp_call(&mut ws, 1, "Network.getAllCookies", serde_json::json!({})).await?;
    let _ = ws.close(None).await;
    let arr = res
      .get("cookies")
      .and_then(|v| v.as_array())
      .cloned()
      .unwrap_or_default();
    let now_ms_v = crate::storage::now_ms();
    let mut specs = Vec::new();
    for c in arr {
      let name = c
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
      let value = c
        .get("value")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
      let domain = c
        .get("domain")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
      let path = c
        .get("path")
        .and_then(|v| v.as_str())
        .unwrap_or("/")
        .to_string();
      if name.is_empty() || value.is_empty() || domain.is_empty() {
        continue;
      }
      let session = c.get("session").and_then(|v| v.as_bool()).unwrap_or(false);
      let expires = c.get("expires").and_then(|v| v.as_f64()).unwrap_or(-1.0);
      let max_age_secs = if session || expires <= 0.0 {
        None
      } else {
        let exp_ms = (expires * 1000.0) as i64;
        if exp_ms <= now_ms_v as i64 {
          continue;
        }
        Some((((exp_ms - now_ms_v as i64) / 1000).max(1)).min(365 * 86_400))
      };
      let same_site = c
        .get("sameSite")
        .and_then(|v| v.as_str())
        .map(|s| s.to_ascii_lowercase())
        .filter(|s| matches!(s.as_str(), "lax" | "strict" | "none"));
      specs.push(ImportedCookieSpec {
        name,
        value,
        domain,
        path,
        secure: c.get("secure").and_then(|v| v.as_bool()).unwrap_or(false),
        http_only: c.get("httpOnly").and_then(|v| v.as_bool()).unwrap_or(false),
        same_site,
        max_age_secs,
      });
    }
    Ok(specs)
  }

  /// 即将进入协议聊天前主动拉一次指纹浏览器最新 Cookie 并回写（最多等待 6 秒）。
  pub async fn flush_cookie_sync(uuid: &str) {
    let info = {
      let st = lock_state();
      st.app.as_ref().and_then(|app| {
        st.accounts.get(uuid).map(|i| {
          (
            app.clone(),
            i.cdp_port,
            i.pid,
            i.provider_id.clone(),
            i.profile_dir.clone(),
            i.target_id.clone(),
            i.cookie_fingerprint.clone(),
            cookie_session_epoch(uuid),
          )
        })
      })
    };
    let Some((app, port, pid, provider_id, profile_dir, target_id, expected_fp, epoch)) = info else {
      return;
    };
    // v22/v23：带 CDP 的实例直接走 CDP（完整权威）；零 CDP 单屏只读拷贝 SQLite 并本地解密，
    // v27：只要目标服务域内解出至少一个认证 Cookie 就按 merge-only 合并同步；不完整时若账号处于协议模式，
    // 由隐藏 CDP 内核兜底读取，绝不拿残缺 Cookie 覆盖已有登录态。
    let fut = async {
      let fp_profile = profile_dir.join("fp-chromium");
      let actual_port = if port != 0 {
        effective_cdp_port(port, &fp_profile)
      } else {
        0
      };
      let mut authoritative = actual_port != 0;
      let specs = if actual_port != 0 {
        match cdp_fetch_cookies(pid, actual_port, &fp_profile, target_id.as_deref()).await {
          Ok(s) => s,
          Err(_) => return,
        }
      } else {
        match read_fp_chromium_cookies_from_disk(&profile_dir, &provider_id) {
          Ok(read) if read.is_usable() => {
            if !read.is_complete() {
              crate::observability::log_event(
                "WARN",
                "cookie",
                &format!(
                  "磁盘 Cookie 快照不完整但含有效认证 Cookie，按 merge-only 合并同步（{provider_id} / {uuid}：目标域 v20={} 解密失败={}）",
                  read.v20_skipped, read.failed_decrypt
                ),
              );
            }
            read.specs
          }
          _ => match rescue_protocol_specs(&app, uuid, &provider_id).await {
            Ok(s) => {
              authoritative = true;
              s
            }
            Err(_) => return,
          },
        }
      };
      if cookie_session_epoch(uuid) != epoch {
        return;
      }
      let filtered = filter_cookies_for_provider(&specs, &provider_id);
      if filtered.is_empty() {
        return;
      }
      if !authoritative
        && !filtered
          .iter()
          .any(|c| crate::platform::is_auth_cookie_name(&c.name))
      {
        return;
      }
      let fp = cookie_specs_fingerprint(&filtered);
      let Some(mgr) = app
        .try_state::<std::sync::Arc<crate::session_manager::SessionManager>>()
        .map(|s| s.inner().clone())
      else {
        return;
      };
      if fp == expected_fp {
        // v27（问题 #2）：指纹未变但账号仍非 Authenticated 且已读到有效认证 Cookie：补触发一次登录态刷新。
        let has_auth_cookie = filtered
          .iter()
          .any(|c| crate::platform::is_auth_cookie_name(&c.name));
        if has_auth_cookie {
          let auth_not_authed = {
            let locked = mgr.inner.lock().await;
            locked
              .store
              .accounts
              .iter()
              .find(|a| a.provider_id.as_str() == provider_id.as_str() && a.uuid == uuid)
              .map(|a| a.auth_state != crate::storage::AuthState::Authenticated)
              .unwrap_or(false)
          };
          let pending = {
            let st = lock_state();
            st.accounts
              .get(uuid)
              .map(|i| i.auth_refresh_fp != fp)
              .unwrap_or(false)
          };
          if auth_not_authed && pending && cookie_session_epoch(uuid) == epoch {
            {
              let mut st = lock_state();
              if let Some(inst) = st.accounts.get_mut(uuid) {
                inst.auth_refresh_fp = fp;
              }
            }
            refresh_auth_after_cookie_sync(&app, &mgr, &provider_id, uuid);
          }
        }
        return;
      }
      if mgr
        .sync_cookies_to_account(&app, &provider_id, uuid, filtered.clone(), authoritative)
        .await
        .is_ok()
        && cookie_session_epoch(uuid) == epoch
      {
        let has_auth_cookie = filtered
          .iter()
          .any(|c| crate::platform::is_auth_cookie_name(&c.name));
        let auth_state_unknown = {
          let locked = mgr.inner.lock().await;
          locked
            .store
            .accounts
            .iter()
            .find(|a| a.provider_id.as_str() == provider_id.as_str() && a.uuid == uuid)
            .map(|a| a.auth_state == crate::storage::AuthState::Unknown)
            .unwrap_or(false)
        };
        write_cookie_sync_marker(&profile_dir, &filtered);
        {
          let mut st = lock_state();
          if let Some(inst) = st.accounts.get_mut(uuid) {
            inst.cookie_fingerprint = fp.clone();
            if has_auth_cookie || !auth_state_unknown {
              inst.auth_refresh_fp = fp;
            }
          }
        }
        // v28（问题 #3）：Unknown 账号未解出认证 Cookie 时不触发登录态校验。
        if has_auth_cookie || !auth_state_unknown {
          refresh_auth_after_cookie_sync(&app, &mgr, &provider_id, uuid);
        }
      }
    };
    let _ = tokio::time::timeout(Duration::from_millis(9000), fut).await;
  }

  /// v22/v24：Cookie 回写成功后，立刻用最新 Cookie 按对应服务接口校验登录态（覆盖全部支持 Cookie 的类别：
  /// Hark / Muse / 小豆 / Dot / Gemini / Cue），让登录后的绿点与「协议 | 网页」切换控件自动出现。
  /// 注意：必须通过独立任务（spawn）执行，不能在本 await 链里直接 await——
  /// 协议校验链路会反向调用 fp_browser::flush_cookie_sync，直接 await 会形成异步递归（E0733）。
  fn refresh_auth_after_cookie_sync(
    app: &AppHandle,
    mgr: &std::sync::Arc<crate::session_manager::SessionManager>,
    provider_id: &str,
    uuid: &str,
  ) {
    let Some(pid) = crate::providers::ProviderId::parse(provider_id) else {
      return;
    };
    if pid.is_custom() {
      // 自定义网站账号恒为已登录态，无需接口校验。
      return;
    }
    let uuid_owned = uuid.to_string();
    let pid_check = pid.as_str().to_string();
    let app = app.clone();
    let mgr = std::sync::Arc::clone(mgr);
    tauri::async_runtime::spawn(async move {
      if pid.is_cue() {
        let _ = mgr.refresh_cue_account_status(&app, &uuid_owned).await;
      } else {
        let key = crate::storage::AccountKey {
          provider_id: pid,
          uuid: uuid_owned.clone(),
        };
        let _ = mgr
          .refresh_lightweight_account_status_after_sync(&app, key)
          .await;
      }
      // v31.5（根因修复 #4/#6）：若本轮登录态校验仍然没拿到 Authenticated（网络/代理临时波动等），
      // 清掉 auth_refresh_fp 让下一轮 Cookie 检查（每 ~10 秒）自动重试，不再永远卡在 Unknown 灰色点、
      // 隐藏「协议 | 网页」按钮、并被批量转协议跳过。
      let still_unknown = {
        let locked = mgr.inner.lock().await;
        locked
          .store
          .accounts
          .iter()
          .find(|a| a.provider_id.as_str() == pid_check.as_str() && a.uuid == uuid_owned)
          .map(|a| a.auth_state == crate::storage::AuthState::Unknown)
          .unwrap_or(false)
      };
      if still_unknown {
        let mut st = lock_state();
        if let Some(inst) = st.accounts.get_mut(&uuid_owned) {
          inst.auth_refresh_fp.clear();
        }
      }
    });
  }

  // ---------- v22：零 CDP 单屏直接从 fp-chromium Cookies SQLite 读取（DPAPI + AES-256-GCM） ----------

  const CHROME_EPOCH_OFFSET_SECS: i64 = 11_644_473_600;

  fn dpapi_unprotect(blob: &[u8]) -> Result<Vec<u8>, String> {
    let mut input = blob.to_vec();
    let mut in_blob = DataBlob {
      cb_data: input.len() as u32,
      pb_data: input.as_mut_ptr(),
    };
    let mut out_blob = DataBlob {
      cb_data: 0,
      pb_data: std::ptr::null_mut(),
    };
    let ok = unsafe {
      CryptUnprotectData(
        &mut in_blob,
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        std::ptr::null_mut(),
        0,
        &mut out_blob,
      )
    };
    if ok == 0 || out_blob.pb_data.is_null() {
      return Err("DPAPI 解密失败".to_string());
    }
    let out = unsafe {
      std::slice::from_raw_parts(out_blob.pb_data, out_blob.cb_data as usize).to_vec()
    };
    unsafe {
      let _ = LocalFree(out_blob.pb_data as *mut c_void);
    }
    Ok(out)
  }

  /// 读取 fp-chromium 的 `Local State` -> `os_crypt.encrypted_key`（DPAPI 保护）并解出 32 字节 AES 主密钥。
  fn load_fp_chromium_master_key(fp_profile: &Path) -> Result<[u8; 32], String> {
    let raw = std::fs::read_to_string(fp_profile.join("Local State"))
      .map_err(|e| format!("读取 fp-chromium Local State 失败: {e}"))?;
    let val: serde_json::Value =
      serde_json::from_str(&raw).map_err(|e| format!("解析 Local State 失败: {e}"))?;
    let b64 = val
      .get("os_crypt")
      .and_then(|o| o.get("encrypted_key"))
      .and_then(|v| v.as_str())
      .ok_or_else(|| "Local State 缺少 os_crypt.encrypted_key".to_string())?;
    let decoded = base64::engine::general_purpose::STANDARD
      .decode(b64)
      .map_err(|e| format!("解码 encrypted_key 失败: {e}"))?;
    if decoded.len() <= 5 || &decoded[..5] != b"DPAPI" {
      return Err("encrypted_key 不是 DPAPI 格式".to_string());
    }
    let key_vec = dpapi_unprotect(&decoded[5..])?;
    if key_vec.len() != 32 {
      return Err("fp-chromium 主密钥长度异常".to_string());
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(&key_vec);
    Ok(key)
  }

  /// 解密单个 Chromium Cookie 密文（v10/v11 前缀 + 12 字节 nonce + AES-256-GCM），
  /// 并去掉 Chromium 130+ 在明文前附带的 SHA256(host_key) 32 字节前缀。
  fn decrypt_chromium_cookie_value(
    key: &[u8; 32],
    encrypted: &[u8],
    host_key: &str,
    db_version: i64,
  ) -> Option<String> {
    if encrypted.len() < 3 + 12 + 16 {
      return None;
    }
    if !encrypted.starts_with(b"v10") && !encrypted.starts_with(b"v11") {
      return None;
    }
    let cipher = Aes256Gcm::new_from_slice(key).ok()?;
    let nonce = Nonce::from_slice(&encrypted[3..15]);
    let plain = cipher.decrypt(nonce, &encrypted[15..]).ok()?;
    let stripped: &[u8] = if plain.len() >= 32 {
      use sha2::{Digest, Sha256};
      let expected = Sha256::digest(host_key.as_bytes());
      if plain[..32] == expected[..] {
        &plain[32..]
      } else if db_version >= 24
        && std::str::from_utf8(&plain).is_err()
        && std::str::from_utf8(&plain[32..]).is_ok()
      {
        &plain[32..]
      } else {
        &plain[..]
      }
    } else {
      &plain[..]
    };
    String::from_utf8(stripped.to_vec()).ok()
  }

  fn chrome_us_to_unix_secs(chrome_us: i64) -> i64 {
    if chrome_us <= 0 {
      return 0;
    }
    let secs = chrome_us / 1_000_000 - CHROME_EPOCH_OFFSET_SECS;
    if secs > 0 {
      secs
    } else {
      0
    }
  }

  fn chromium_db_samesite(v: i64) -> Option<String> {
    match v {
      0 => Some("none".to_string()),
      1 => Some("lax".to_string()),
      2 => Some("strict".to_string()),
      _ => None,
    }
  }

  /// v23/v24：从磁盘 SQLite 解密得到的 Cookie 快照及其完整性（按目标服务允许域名口径）。
  /// `failed_decrypt` / `v20_skipped` 只统计落在目标服务允许域名内的 Cookie，
  /// 无关第三方域名的 v20 不再阻塞 Hark/Muse 等服务的同步；目标域内出现任何无法解密项即视为不完整。
  #[derive(Default)]
  struct DiskCookieRead {
    specs: Vec<ImportedCookieSpec>,
    total_rows: usize,
    scoped_rows: usize,
    failed_decrypt: usize,
    v20_skipped: usize,
    /// v27（问题 #2）：目标服务允许域名内是否至少成功解出了一个认证类 Cookie。
    scoped_auth_decrypted: bool,
  }

  impl DiskCookieRead {
    /// 逐字节完整性（仅用于 WARN 统计日志）。
    fn is_complete(&self) -> bool {
      self.failed_decrypt == 0 && self.v20_skipped == 0
    }

    /// v27（问题 #2）：可用判定——不再因个别 v20/v24 或辅助 Cookie 解密失败整批放弃；
    /// 只要目标服务域内解出至少一个认证 Cookie，就将成功解出的全部 Cookie 按 merge-only 合并同步。
    fn is_usable(&self) -> bool {
      self.scoped_auth_decrypted
    }
  }

  fn cookie_db_candidates(fp_profile: &Path) -> Vec<PathBuf> {
    vec![
      fp_profile.join("Default").join("Network").join("Cookies"),
      fp_profile.join("Default").join("Cookies"),
      fp_profile.join("Network").join("Cookies"),
      fp_profile.join("Cookies"),
    ]
  }

  fn find_cookie_db(profile_dir: &Path) -> Option<PathBuf> {
    cookie_db_candidates(&profile_dir.join("fp-chromium"))
      .into_iter()
      .find(|p| p.is_file())
  }

  fn path_file_sig(path: &Path) -> Option<(u64, u128)> {
    let meta = std::fs::metadata(path).ok()?;
    let mtime = meta
      .modified()
      .ok()
      .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
      .map(|d| d.as_millis())
      .unwrap_or(0);
    Some((meta.len(), mtime))
  }

  fn sidecar_path(db: &Path, suffix: &str) -> PathBuf {
    let mut os = db.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
  }

  /// v24：Cookies 数据库（主库 + -wal）的大小/mtime 签名，用于快速发现登录后 Cookie 变化。
  fn cookie_db_signature(profile_dir: &Path) -> String {
    let Some(db) = find_cookie_db(profile_dir) else {
      return String::new();
    };
    let mut parts = Vec::new();
    for (label, path) in [("db", db.clone()), ("wal", sidecar_path(&db, "-wal"))] {
      if let Some((len, mtime)) = path_file_sig(&path) {
        parts.push(format!("{label}:{len}:{mtime}"));
      }
    }
    parts.join("|")
  }

  /// v24（安全加固 #7）：稳定拷贝 Cookies 主库 + -wal 到临时目录：
  /// 拷贝前后比对源文件大小与修改时间，仍在变化则短暂重试；只拷主库与 -wal，不拷 -shm，
  /// 以读写方式打开临时副本让 SQLite 自行回放 -wal 并重建 -shm。
  fn copy_cookie_db_stable(src_db: &Path, dst_db: &Path) -> Result<(), String> {
    let src_wal = sidecar_path(src_db, "-wal");
    let dst_wal = sidecar_path(dst_db, "-wal");
    let dst_shm = sidecar_path(dst_db, "-shm");
    let _ = std::fs::remove_file(&dst_shm);
    let mut last_err = String::new();
    for attempt in 0..6 {
      let before = (path_file_sig(src_db), path_file_sig(&src_wal));
      let copy_res = std::fs::copy(src_db, dst_db)
        .map_err(|e| format!("复制 Cookies 数据库失败: {e}"))
        .and_then(|_| {
          if src_wal.is_file() {
            std::fs::copy(&src_wal, &dst_wal)
              .map(|_| ())
              .map_err(|e| format!("复制 Cookies WAL 失败: {e}"))
          } else {
            let _ = std::fs::remove_file(&dst_wal);
            Ok(())
          }
        });
      let after = (path_file_sig(src_db), path_file_sig(&src_wal));
      let dst_ok = match before.0 {
        Some((len, _)) => path_file_sig(dst_db).map(|(l, _)| l) == Some(len),
        None => false,
      } && match before.1 {
        Some((len, _)) => path_file_sig(&dst_wal).map(|(l, _)| l) == Some(len),
        None => true,
      };
      match copy_res {
        Ok(()) if before == after && dst_ok => return Ok(()),
        Ok(()) => {
          last_err = "Cookies 数据库在拷贝过程中持续变化".to_string();
        }
        Err(err) => {
          last_err = err;
        }
      }
      if attempt < 5 {
        std::thread::sleep(Duration::from_millis(35 + attempt as u64 * 25));
      }
    }
    Err(last_err)
  }

  fn cookie_host_in_scope(host: &str, hosts: &[String]) -> bool {
    if hosts.is_empty() {
      return true;
    }
    let clean = host.trim().trim_start_matches('.').to_ascii_lowercase();
    !clean.is_empty()
      && hosts
        .iter()
        .any(|allowed| crate::providers::host_matches(&clean, allowed))
  }

  /// v22/v24：零 CDP 单屏（宽屏普通窗口，未开 --remote-debugging-port）下读取 fp-chromium 当前 Cookie：
  /// 稳定拷贝 `Cookies` 与 `-wal` 到临时目录后以读写方式打开（让 SQLite 正确回放 WAL），
  /// 用 Local State 的 DPAPI 主密钥解密每条 v10/v11 Cookie，全程不接触 CDP / 调试端口。
  /// v24（安全加固 #7）：完整性按目标服务允许域名口径判断；SQL 读取错误一律如实返回 Err，
  /// 绝不把读取失败伪装成「0 行完整」。
  fn read_fp_chromium_cookies_from_disk(
    profile_dir: &Path,
    provider_id: &str,
  ) -> Result<DiskCookieRead, String> {
    read_user_data_dir_cookies_from_disk(&profile_dir.join("fp-chromium"), provider_id)
  }

  /// v35.3：直接读取指定 Chromium（Moltskin）用户数据目录（`--user-data-dir`）里的 Cookies：
  /// 稳定拷贝主库 + -wal → 临时副本 SQLite 回放 → DPAPI 主密钥解密。
  /// 供账号独立窗口（`profiles/<uuid>/fp-chromium`）与协议授权窗口（`fingerprint-chromium-external/account-<uuid>`）共用。
  fn read_user_data_dir_cookies_from_disk(
    fp_profile: &Path,
    provider_id: &str,
  ) -> Result<DiskCookieRead, String> {
    let db_path = cookie_db_candidates(fp_profile)
      .into_iter()
      .find(|p| p.is_file())
      .ok_or_else(|| "fp-chromium Cookies 数据库尚未生成".to_string())?;
    let key = load_fp_chromium_master_key(fp_profile)?;
    let scoped_hosts = provider_cookie_hosts(provider_id);
    let tmp_dir = std::env::temp_dir().join(format!(
      "command_room_fp_cookie_db_{}",
      uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&tmp_dir).map_err(|e| format!("创建临时目录失败: {e}"))?;
    let dst = tmp_dir.join("Cookies");
    let read_res = (|| -> Result<DiskCookieRead, String> {
      copy_cookie_db_stable(&db_path, &dst)?;
      // v24：读写方式打开临时副本（非只读），SQLite 才能回放 -wal 并重建 -shm。
      let conn = rusqlite::Connection::open_with_flags(
        &dst,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
      )
      .map_err(|e| format!("打开 Cookies 数据库失败: {e}"))?;
      let db_version: i64 = match conn.query_row(
        "SELECT value FROM meta WHERE key='version'",
        [],
        |row| {
          let raw: String = row.get(0)?;
          Ok(raw.parse::<i64>().unwrap_or(0))
        },
      ) {
        Ok(v) => v,
        Err(rusqlite::Error::QueryReturnedNoRows) => 0,
        Err(e) => return Err(format!("读取 Cookies 元数据失败: {e}")),
      };
      let mut stmt = conn
        .prepare(
          "SELECT host_key, name, value, encrypted_value, path, expires_utc, is_httponly, is_secure, samesite FROM cookies",
        )
        .map_err(|e| format!("查询 Cookies 失败: {e}"))?;
      struct RawCookieRow {
        host_key: String,
        name: String,
        value: String,
        encrypted_value: Vec<u8>,
        path: String,
        expires_utc: i64,
        is_httponly: i64,
        is_secure: i64,
        samesite: i64,
      }
      let mapped = stmt
        .query_map([], |row| {
          Ok(RawCookieRow {
            host_key: row.get(0)?,
            name: row.get(1)?,
            value: row.get(2)?,
            encrypted_value: row.get(3)?,
            path: row.get(4)?,
            expires_utc: row.get(5)?,
            is_httponly: row.get(6)?,
            is_secure: row.get(7)?,
            samesite: row.get::<_, Option<i64>>(8)?.unwrap_or(-1),
          })
        })
        .map_err(|e| format!("读取 Cookies 失败: {e}"))?;
      let mut rows: Vec<RawCookieRow> = Vec::new();
      for row in mapped {
        rows.push(row.map_err(|e| format!("逐行读取 Cookies 失败: {e}"))?);
      }
      let now_secs = (crate::storage::now_ms() / 1000) as i64;
      let total_rows = rows.len();
      let mut scoped_rows = 0usize;
      let mut failed_decrypt = 0usize;
      let mut v20_skipped = 0usize;
      let mut scoped_auth_decrypted = false;
      let mut specs = Vec::new();
      for r in rows {
        let in_scope = cookie_host_in_scope(&r.host_key, &scoped_hosts);
        if in_scope {
          scoped_rows += 1;
        }
        // 先判断过期，再解密，避免把已过期行误计为解密失败。
        let max_age_secs = if r.expires_utc <= 0 {
          None
        } else {
          let exp = chrome_us_to_unix_secs(r.expires_utc);
          if exp <= now_secs {
            continue;
          }
          Some((exp - now_secs).max(1).min(365 * 86_400))
        };
        let final_value = if !r.value.trim().is_empty() {
          r.value
        } else if !r.encrypted_value.is_empty() {
          if r.encrypted_value.starts_with(b"v20") || r.encrypted_value.starts_with(b"v24") {
            if in_scope {
              v20_skipped += 1;
            }
            continue;
          }
          match decrypt_chromium_cookie_value(&key, &r.encrypted_value, &r.host_key, db_version) {
            Some(v) => v,
            None => {
              if in_scope {
                failed_decrypt += 1;
              }
              continue;
            }
          }
        } else {
          continue;
        };
        if final_value.trim().is_empty()
          || r.name.trim().is_empty()
          || r.host_key.trim().is_empty()
        {
          continue;
        }
        if in_scope && crate::platform::is_auth_cookie_name(&r.name) {
          scoped_auth_decrypted = true;
        }
        specs.push(ImportedCookieSpec {
          name: r.name.trim().to_string(),
          value: final_value,
          domain: r.host_key.trim().to_ascii_lowercase(),
          path: if r.path.trim().is_empty() {
            "/".to_string()
          } else {
            r.path
          },
          secure: r.is_secure != 0,
          http_only: r.is_httponly != 0,
          same_site: chromium_db_samesite(r.samesite),
          max_age_secs,
        });
      }
      Ok(DiskCookieRead {
        specs,
        total_rows,
        scoped_rows,
        failed_decrypt,
        v20_skipped,
        scoped_auth_decrypted,
      })
    })();
    let _ = std::fs::remove_dir_all(&tmp_dir);
    read_res
  }

  /// v35.3：协议授权窗口（Cue/Hark/Dot/Gemini 等）专用的 Moltskin 用户数据目录。
  pub fn auth_window_profile_dir(uuid: &str) -> PathBuf {
    external_kernel_profile_root().join(format!("account-{}", uuid.trim()))
  }

  /// V1.1.14：返回该账号 / 邮箱在 Moltskin 资料目录中解出的登录态 Cookie 列表（已按服务域名过滤）与来源说明，
  /// 供调用方（Outlook 网页协议）按多个目标 URL / 路径自行挑选与合并 Cookie 请求头。
  /// 与 `read_login_cookies_from_disk` 同一套候选目录（协议授权窗口、独立浏览器窗口）与择优规则（有认证 Cookie 优先、mtime 最新优先）。
  pub fn read_login_cookie_specs_from_disk(
    profile_dir: &Path,
    uuid: &str,
    provider_id: &str,
  ) -> Result<(Vec<ImportedCookieSpec>, String), String> {
    let candidates: Vec<(PathBuf, &str)> = vec![
      (auth_window_profile_dir(uuid), "协议授权窗口"),
      (profile_dir.join("fp-chromium"), "独立浏览器窗口"),
    ];
    let mut best: Option<(bool, u128, Vec<ImportedCookieSpec>, String)> = None;
    let mut last_err = String::new();
    for (dir, label) in candidates {
      if !dir.is_dir() {
        continue;
      }
      let mtime = cookie_db_candidates(&dir)
        .into_iter()
        .find(|p| p.is_file())
        .and_then(|db| {
          let meta = std::fs::metadata(&db).ok()?;
          let wal_meta = std::fs::metadata(sidecar_path(&db, "-wal")).ok();
          let mt = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis())
            .unwrap_or(0);
          let wm = wal_meta
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis())
            .unwrap_or(0);
          Some(mt.max(wm))
        })
        .unwrap_or(0);
      match read_user_data_dir_cookies_from_disk(&dir, provider_id) {
        Ok(read) => {
          let filtered = filter_cookies_for_provider(&read.specs, provider_id);
          if filtered.is_empty() {
            continue;
          }
          let has_auth = filtered
            .iter()
            .any(|c| crate::platform::is_auth_cookie_name(&c.name));
          let better = match &best {
            None => true,
            Some((best_auth, best_mtime, _, _)) => {
              (has_auth && !*best_auth) || (has_auth == *best_auth && mtime > *best_mtime)
            }
          };
          if better {
            best = Some((has_auth, mtime, filtered, dir.display().to_string()));
          }
        }
        Err(err) => {
          last_err = format!("{label}读取失败：{err}");
        }
      }
    }
    let Some((has_auth, _mtime, filtered, source)) = best else {
      return Err(if last_err.is_empty() {
        "尚未找到该账号的 Moltskin 浏览器资料目录（请先在授权窗口或独立浏览器窗口完成登录）".to_string()
      } else {
        last_err
      });
    };
    if !has_auth {
      return Err(format!(
        "已在 {source} 读取到 Cookie，但还没有该平台的登录态 Cookie（请确认登录已完成）"
      ));
    }
    Ok((filtered, source))
  }

  /// v35.3：「我已登录，同步 Cookie / 切协议」——后台只读地从该账号 Moltskin 浏览器资料目录读取最新 Cookie。
  /// 覆盖两处真实落盘目录：协议授权窗口（`fingerprint-chromium-external/account-<uuid>`）与
  /// 账号独立原生窗口（`profiles/<uuid>/fp-chromium`）；零 CDP、不重开 / 不重启 / 不关闭任何浏览器窗口。
  /// 返回（按入口 URL 过滤的 Cookie 请求头，按平台域名过滤后的 Cookie 列表，来源目录说明）。
  pub fn read_login_cookies_from_disk(
    profile_dir: &Path,
    uuid: &str,
    provider_id: &str,
    entry_url: &str,
  ) -> Result<(String, Vec<ImportedCookieSpec>, String), String> {
    let candidates: Vec<(PathBuf, &str)> = vec![
      (auth_window_profile_dir(uuid), "协议授权窗口"),
      (profile_dir.join("fp-chromium"), "独立浏览器窗口"),
    ];
    let mut best: Option<(bool, u128, String, Vec<ImportedCookieSpec>, String)> = None;
    let mut last_err = String::new();
    for (dir, label) in candidates {
      if !dir.is_dir() {
        continue;
      }
      let mtime = cookie_db_candidates(&dir)
        .into_iter()
        .find(|p| p.is_file())
        .and_then(|db| {
          let meta = std::fs::metadata(&db).ok()?;
          let wal_meta = std::fs::metadata(sidecar_path(&db, "-wal")).ok();
          let mt = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis())
            .unwrap_or(0);
          let wm = wal_meta
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis())
            .unwrap_or(0);
          Some(mt.max(wm))
        })
        .unwrap_or(0);
      match read_user_data_dir_cookies_from_disk(&dir, provider_id) {
        Ok(read) => {
          let filtered = filter_cookies_for_provider(&read.specs, provider_id);
          if filtered.is_empty() {
            continue;
          }
          let has_auth = filtered
            .iter()
            .any(|c| crate::platform::is_auth_cookie_name(&c.name));
          let better = match &best {
            None => true,
            Some((best_auth, best_mtime, _, _, _)) => {
              (has_auth && !*best_auth) || (has_auth == *best_auth && mtime > *best_mtime)
            }
          };
          if better {
            best = Some((
              has_auth,
              mtime,
              entry_url.to_string(),
              filtered,
              dir.display().to_string(),
            ));
          }
        }
        Err(err) => {
          last_err = format!("{label}读取失败：{err}");
        }
      }
    }
    let Some((has_auth, _mtime, _url, filtered, source)) = best else {
      return Err(if last_err.is_empty() {
        "尚未找到该账号的 Moltskin 浏览器资料目录（请先在授权窗口或独立浏览器窗口完成登录）".to_string()
      } else {
        last_err
      });
    };
    if !has_auth {
      // 该平台域名下只读到无效/访客 Cookie，尚未解出任何登录态 Cookie。
      return Err(format!(
        "已在 {source} 读取到 Cookie，但还没有该平台的登录态 Cookie（请确认登录已完成）"
      ));
    }
    let mut header = cookie_header_from_specs(&filtered, entry_url);
    let header_names: Vec<String> = header
      .split(';')
      .filter_map(|pair| {
        let name = pair.split('=').next().unwrap_or("").trim();
        if name.is_empty() {
          None
        } else {
          Some(name.to_ascii_lowercase())
        }
      })
      .collect();
    let header_has_auth = header_names
      .iter()
      .any(|name| crate::platform::is_auth_cookie_name(name));
    // v35.4（M12）：入口 URL 域名（如 Cue 的 cue.im）的 Cookie 头里若缺少认证 Cookie
    // （实际登录态 Cookie 可能在 manus.im 的 session_id 上），自动回退全量拼接 filtered。
    if header.trim().is_empty() || !header_has_auth {
      let full = filtered
        .iter()
        .filter(|c| !c.name.trim().is_empty() && !c.value.trim().is_empty())
        .map(|c| format!("{}={}", c.name.trim(), c.value.trim()))
        .collect::<Vec<_>>()
        .join("; ");
      let full_has_auth = full
        .split(';')
        .filter_map(|pair| {
          let name = pair.split('=').next().unwrap_or("").trim();
          if name.is_empty() {
            None
          } else {
            Some(name.to_ascii_lowercase())
          }
        })
        .any(|name| crate::platform::is_auth_cookie_name(&name));
      if !full.trim().is_empty() && (header.trim().is_empty() || full_has_auth) {
        header = full;
      }
    }
    if header.trim().is_empty() {
      return Err(format!("已在 {source} 读取到 Cookie，但未能构造请求头"));
    }
    Ok((header, filtered, source))
  }

  /// v22：通过已有 CDP 实例发送 Page.reload（不调用 Page.enable / Runtime.enable，短连接即关）。
  async fn cdp_reload_page(
    expected_pid: u32,
    port: u16,
    fp_profile: &Path,
    preferred_target: Option<&str>,
  ) -> Result<(), String> {
    let client = reqwest::Client::builder()
      .no_proxy()
      .timeout(Duration::from_millis(1200))
      .build()
      .map_err(|e| format!("创建 CDP 客户端失败: {e}"))?;
    let (_target_id, ws_url) =
      cdp_pick_page(&client, expected_pid, port, fp_profile, preferred_target)
      .await
      .ok_or_else(|| "CDP 页面不可用（端口归属校验未通过或未就绪）".to_string())?;
    let (mut ws, _) = tokio_tungstenite::connect_async(ws_url.as_str())
      .await
      .map_err(|e| format!("CDP 连接失败: {e}"))?;
    let res = cdp_call(
      &mut ws,
      1,
      "Page.reload",
      serde_json::json!({ "ignoreCache": false }),
    )
    .await;
    let _ = ws.close(None).await;
    res.map(|_| ())
  }

  /// v22：刷新指定账号的指纹浏览器页面（彻底修复单屏 / 2、4 分屏刷新变白板）。
  /// - 实例已启用 CDP（2/4 分屏、窄窗单屏、开启自动审批）：直接短连接 CDP 发送 Page.reload，
  ///   随后置 force_resync 让轮询线程重新对齐裁剪区并确保显示，不杀进程、不动 warm_pool/active_slot；
  /// - 零 CDP 单屏（宽屏普通窗口）、实例未运行或 CDP 刷新失败：通过 sleep_account 干净结束旧进程并用
  ///   launch_account_page 重新拉起（保留原 detached 状态与资料目录 Cookie），确保 100% 刷新成功、绝不白板。
  pub async fn reload_fp_account(app: &AppHandle, uuid: &str) -> Result<(), String> {
    let clean = uuid.trim();
    if clean.is_empty() {
      return Err("缺少账号 UUID".to_string());
    }
    let (running, port, pid, target_id, was_detached, was_native, running_profile_dir) = {
      let st = lock_state();
      match st.accounts.get(clean) {
        Some(inst) => (
          true,
          inst.cdp_port,
          inst.pid,
          inst.target_id.clone(),
          inst.detached,
          inst.native_window,
          Some(inst.profile_dir.clone()),
        ),
        None => (false, 0, 0, None, false, false, None),
      }
    };
    // v29（问题 #1）：显式导入的新 Cookie 还在 fp_browser 待注入队列时，不能只做 CDP Page.reload，
    // 需要走下面的干净重启（sleep_account_sync + launch_account_page）才能经 cdp_bootstrap 注入新 Cookie。
    let pending_import = pending_imported_cookies_for(clean);
    // v31.7：「弹出大窗 / 收回贴靠」（set_fp_detached → prepare_native_detach / prepare_redock）复用了本函数；
    // 当本次目标是纯原生大窗（pending_native 已登记）或当前实例本来就是纯原生大窗（was_native）时，
    // 绝不能走 CDP Page.reload 短路提前 return（分屏 / 窄窗 / 自动审批时 cdp_port != 0），
    // 必须往下走 sleep_account_sync + launch_account_page 的干净重启，模式切换才会生效。
    let mode_switch_native = lock_state().pending_native.contains(clean) || was_native;
    if running && port != 0 && pending_import.is_empty() && !mode_switch_native {
      let fp_profile = running_profile_dir
        .as_ref()
        .map(|d| d.join("fp-chromium"))
        .unwrap_or_default();
      let actual_port = effective_cdp_port(port, &fp_profile);
      if cdp_reload_page(pid, actual_port, &fp_profile, target_id.as_deref())
        .await
        .is_ok()
      {
        resync_account(clean);
        let _ = app.emit("fp-layout-resync", serde_json::json!({ "uuid": clean }));
        return Ok(());
      }
    }
    // 需要干净重启：从 SessionManager 获取该账号的 provider / 资料目录 / 代理 / 入口 URL 等启动参数。
    let mgr = app
      .try_state::<std::sync::Arc<crate::session_manager::SessionManager>>()
      .map(|s| s.inner().clone())
      .ok_or_else(|| "会话管理器不可用".to_string())?;
    let (provider_id, profile_dir, proxy_url, entry_url, auto_approve_for_page, timezone, launch_lang) = {
      let locked = mgr.inner.lock().await;
      let acc = locked
        .store
        .accounts
        .iter()
        .find(|a| a.uuid == clean)
        .cloned()
        .ok_or_else(|| "未找到对应的账号记录".to_string())?;
      let spec = crate::providers::resolve_provider(&acc.provider_id)
        .ok_or_else(|| "未找到对应的服务配置".to_string())?;
      if !spec.info.enabled {
        return Err("该服务尚未开放应用内嵌".to_string());
      }
      let proxy = crate::session_manager::SessionManager::resolve_account_effective_proxy(
        &locked.store,
        &acc,
      )
      .ok()
      .flatten();
      let auto_approve_for_page = mgr.auto_approve.load(Ordering::SeqCst)
        && acc.auth_state == crate::storage::AuthState::Authenticated;
      (
        acc.provider_id.as_str().to_string(),
        locked.app_data_dir.join("profiles").join(clean),
        proxy,
        spec.info.entry_url.clone(),
        auto_approve_for_page,
        acc.timezone.clone(),
        acc.launch_lang.clone(),
      )
    };
    let chrome = resolve_chrome(&profile_dir).ok_or_else(|| {
      "未检测到 Moltskin 159.0.8154.59 指纹内核，请先安装指纹内核".to_string()
    })?;
    let url = url::Url::parse(&entry_url).map_err(|e| format!("服务入口地址错误: {e}"))?;
    // v31.2：「弹出大窗」纯原生目标（由 prepare_native_detach 登记，或刷新时沿用当前原生大窗）——
    // 重新拉起时保持 100% 纯原生模式。
    let want_native = was_native || lock_state().pending_native.contains(clean);
    let want_detached = want_native
      || was_detached
      || lock_state()
        .pending_detached
        .get(clean)
        .copied()
        .unwrap_or(false);
    if running {
      let _ = sleep_account_sync(clean);
    }
    if want_detached {
      lock_state().pending_detached.insert(clean.to_string(), true);
    }
    if want_native {
      lock_state().pending_native.insert(clean.to_string());
    }
    let narrow_now = app
      .get_window("main")
      .and_then(|w| {
        let size = w.inner_size().ok()?;
        let scale = w.scale_factor().unwrap_or(1.0);
        Some((size.width as f64 / scale.max(0.5)) < 1000.0)
      })
      .unwrap_or(false);
    let split_now = lock_state().split_mode > 1;
    // 纯原生大窗不需要任何缩放适配，保持零 CDP（除非确实有待注入 Cookie）。
    let (enable_cdp, auto_approve_eff) = if want_native {
      (false, false)
    } else {
      (split_now || narrow_now, auto_approve_for_page)
    };
    launch_account_page(
      app,
      clean,
      &provider_id,
      &profile_dir,
      proxy_url.as_ref(),
      url.as_str(),
      &[],
      &chrome,
      auto_approve_eff,
      enable_cdp,
      false,
      timezone.as_deref(),
      launch_lang.as_deref(),
    )
    .await?;
    // 新实例由后续轮询按当前前端上报的单窗/分屏矩形贴靠显示；立即重算一次布局并通知前端重测。
    mgr.recompute_desktop_bounds(app).await;
    let _ = app.emit("fp-layout-resync", serde_json::json!({ "uuid": clean }));
    Ok(())
  }

  // ---------- 拉起与登记 ----------

  /// v17：给新拉起的 Chrome 普通窗口估算一个「正好盖住该账号 hole」的初始外框位置/尺寸，
  /// 让页面加载时就在正确位置（不再屏外 -30000 或默认位置），随后轮询线程用实测裁剪偏移精确对齐。
  fn launch_window_rect_hint(app: &AppHandle, uuid: &str) -> Option<(i32, i32, i32, i32)> {
    let main = app
      .get_window("main")
      .and_then(|w| w.hwnd().ok())
      .map(|h| h.0 as isize)
      .unwrap_or(0);
    if main == 0 {
      return None;
    }
    let st = lock_state();
    let (cw, ch) = unsafe {
      let mut rc = Rect {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
      };
      if GetClientRect(main as Hwnd, &mut rc) != 0 {
        (rc.right - rc.left, rc.bottom - rc.top)
      } else {
        return None;
      }
    };
    if cw <= 1 || ch <= 1 {
      return None;
    }
    let hole: Option<(i32, i32, i32, i32)> = if st.split_mode > 1 {
      if st.split_view.0 > 1.0 && st.split_view.1 > 1.0 {
        st.split_slots
          .iter()
          .find(|s| s.uuid == uuid)
          .and_then(|s| css_rect_to_phys(s.rect, st.split_view, cw, ch))
      } else {
        None
      }
    } else if let Some((u, r)) = &st.single_slot {
      if u == uuid && st.split_view.0 > 1.0 && st.split_view.1 > 1.0 {
        css_rect_to_phys(*r, st.split_view, cw, ch)
      } else {
        None
      }
    } else {
      None
    };
    let (rx, ry, rw, rh) = hole?;
    let (ox, oy, dpi) = main_client_origin_and_dpi(main as Hwnd);
    let crop = launch_hint_crop(dpi);
    Some(dock_target_for(ox, oy, (rx, ry, rw, rh), crop))
  }

  pub async fn launch_account_page(
    app: &AppHandle,
    uuid: &str,
    provider_id: &str,
    profile_dir: &Path,
    proxy_url: Option<&url::Url>,
    entry_url: &str,
    cookies: &[ImportedCookieSpec],
    chrome: &Path,
    auto_approve: bool,
    enable_cdp: bool,
    hidden_startup: bool,
    timezone: Option<&str>,
    launch_lang: Option<&str>,
  ) -> Result<(), String> {
    launch_account_page_sync(
      app,
      uuid,
      provider_id,
      profile_dir,
      proxy_url,
      entry_url,
      cookies,
      chrome,
      auto_approve,
      enable_cdp,
      hidden_startup,
      timezone,
      launch_lang,
    )
  }

  /// v27：内核启动本体（同步）；异步包装 `launch_account_page` 仅转发到此，
  /// 白板兜底重启也调用此函数，避免异步 future 自引用导致 `!Send`。
  #[allow(clippy::too_many_arguments)]
  fn launch_account_page_sync(
    app: &AppHandle,
    uuid: &str,
    provider_id: &str,
    profile_dir: &Path,
    proxy_url: Option<&url::Url>,
    entry_url: &str,
    cookies: &[ImportedCookieSpec],
    chrome: &Path,
    auto_approve: bool,
    enable_cdp: bool,
    hidden_startup: bool,
    timezone: Option<&str>,
    launch_lang: Option<&str>,
  ) -> Result<(), String> {
    let fp_profile = profile_dir.join("fp-chromium");
    std::fs::create_dir_all(&fp_profile)
      .map_err(|e| format!("创建指纹内核独立资料目录失败: {e}"))?;
    // v31.1：先结束同一账号还在运行的旧指纹内核（刷新/自愈重启/分屏切换时），再写 profile 预处理，
    // 避免旧进程退出时把 Preferences 覆写回 exit_type=Crashed（引发崩溃恢复把首次导航挂起）。
    close_account(uuid);
    // v27（问题 #1）：清掉上一轮遗留的 DevToolsActivePort，避免误读旧端口。
    let _ = std::fs::remove_file(fp_profile.join("DevToolsActivePort"));
    // v27（问题 #6/#8）：启动前预处理 profile（阻止外部扩展弹窗 + 关闭 OmniboxEverywhere 从桌面搜索）。
    crate::fp_browser::prepare_moltskin_profile_guard(&fp_profile);
    // v33.1：统一浏览器界面样式（快捷开关 + 自定义原生配置项）在每次拉起前深合并写入该账号 Preferences。
    let ui_prefs = crate::fp_browser::read_fp_browser_ui_prefs();
    let _ = crate::fp_browser::apply_fp_browser_ui_prefs_to_profile(&fp_profile, &ui_prefs.overrides);
    // v31.1：规范化入口 URL（去空白/BOM/零宽/引号，缺协议头补 https://，非法直接报错）。
    let clean_entry_url = sanitize_launch_entry_url(entry_url)?;
    if clean_entry_url.trim() != entry_url.trim() {
      crate::observability::log_event(
        "INFO",
        "fp",
        &format!("入口地址已规范化：{:?} -> {:?}（{uuid}）", entry_url, clean_entry_url),
      );
    }
    // v29（问题 #1）：把该账号显式导入、暂存在 fp_browser 待注入队列里的 Cookie 并入本次启动
    // （从不读取共享 WebView2；没导入过的全新账号这里为空 → 直接打开 entry_url，零 CDP、零白板）。
    let mut effective_cookies: Vec<ImportedCookieSpec> = cookies.to_vec();
    let pending_cookies = pending_imported_cookies_for(uuid);
    if !pending_cookies.is_empty() {
      for pc in pending_cookies {
        effective_cookies
          .retain(|c| !(c.name == pc.name && c.domain == pc.domain && c.path == pc.path));
        effective_cookies.push(pc);
      }
    }
    // 先算好需要注入的 Cookie（首次同步到独立资料目录；已同步过则为空）。
    let cookie_values: Vec<serde_json::Value> =
      effective_cookies.iter().filter_map(cookie_to_cdp).collect();
    let cookie_fingerprint = fnv_hash(&serde_json::to_string(&cookie_values).unwrap_or_default());
    let marker_path = fp_profile.join(".command_room_cookie_sync");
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
    let need_cookie_inject = !inject_values.is_empty();
    // v16（Cloudflare Turnstile）：是否在启动参数里开启 CDP 调试端口 —— 只在确实需要时才开：
    //   - 调用方明确要求（分屏格需要网页自适应缩放适配）；
    //   - 开启自动审批（需要注入审批脚本）；
    //   - 需要写入待同步 Cookie。
    // 普通单屏网页（如 Hark 登录页）不开 `--remote-debugging-port`、不建立任何 CDP 连接，
    // 页面端看不到任何调试/自动化痕迹（真机实测：内核直接打开 Hark 登录页不跳 Cloudflare 人机验证）。
    // v31.2：「弹出大窗」纯原生重拉标记（由 set_fp_detached → prepare_native_detach 登记）：
    // 100% 原生大窗不开启任何 CDP（除非确实有待注入 Cookie），过人机最稳。
    // v32.3 路线B：所有普通指纹网页账号一律独立原生窗口（hidden_startup 的隐藏协议兑底内核除外）。
    let want_native =
      (crate::fp_browser::NATIVE_STANDALONE_WINDOWS && !hidden_startup)
        || lock_state().pending_native.contains(uuid);
    let use_cdp = if want_native {
      need_cookie_inject
    } else {
      enable_cdp || auto_approve || need_cookie_inject
    };
    let port = if use_cdp {
      free_port().ok_or_else(|| "无法分配本地调试端口".to_string())?
    } else {
      0
    };
    let seed = resolve_seed(uuid, profile_dir);
    // v36：账号级 > 平台级的「浏览器环境」；除结果为「手机」外一律 None（桌面零改动）。
    let mobile_env = crate::fp_browser::resolve_mobile_env_args(uuid, provider_id);

    // v26：只做原生 .manifest / 核心 DLL 缺失保护，绝不改写 chrome.exe 内嵌 RT_MANIFEST。
    ensure_moltskin_manifest(chrome)?;

    let mut cmd = Command::new(chrome);
    // 工作目录固定到 chrome.exe 所在目录：保证能找到同目录 DLL 与 crashpad handler。
    if let Some(parent) = chrome.parent() {
      cmd.current_dir(parent);
    }
    // v25.2：静音非官方 Chromium 的 "Google API keys are missing" 提示条（环境变量，不是 CLI 参数）。
    cmd.env("GOOGLE_API_KEY", "no");
    cmd.env("GOOGLE_DEFAULT_CLIENT_ID", "no");
    cmd.env("GOOGLE_DEFAULT_CLIENT_SECRET", "no");
    // v28（问题 #4）：Moltskin 159 Patch 0009 原生按进程读取 Windows ICU `TZ` 环境变量，
    // 让 Date / Intl / Workers 全部使用该账号 IANA 时区；留空则清除 TZ 继承系统时区。
    match timezone.map(str::trim).filter(|s| !s.is_empty()) {
      Some(tz) => {
        cmd.env("TZ", tz);
      }
      None => {
        cmd.env_remove("TZ");
      }
    }
    // v26：Moltskin 159 基础参数（--user-data-dir / --no-first-run / --no-default-browser-check /
    // --disable-backgrounding-occluded-windows / --disable-renderer-backgrounding，对齐 Moltskin 官方 launcher）。
    append_moltskin_base_args(&mut cmd, &fp_profile);
    // v26：Moltskin 指纹与反检测参数（由账号 FP # 种子确定性派生；不传 --moltskin-screen-metrics）。
    append_moltskin_fingerprint_args(&mut cmd, seed);
    append_moltskin_disable_features(&mut cmd);
    // v35.5：统一五档语言设置（账号级优先于平台级）→ 追加 `--lang=`（跟随系统/直连/未识别不传）。
    append_launch_lang_arg(&mut cmd, launch_lang, provider_id, timezone);
    // v36：手机环境专用参数（仅环境解析结果为手机时追加；桌面绝不进入这里）。
    if let Some(env) = mobile_env.as_ref() {
      // v39.4：手机环境启动前把旧的桌面宽屏 browser.window_placement 改写成手机窗口宽高（静默失败不阻断）。
      crate::fp_browser::apply_mobile_window_placement_to_profile(&fp_profile, &env.window_size);
      crate::fp_browser::append_mobile_env_args(&mut cmd, env);
    }
    // 单屏普通网页绝不带 --remote-debugging-port（只在确实需要 CDP 的分屏/自动审批/Cookie 注入时开启）。
    if use_cdp {
      cmd.arg(format!("--remote-debugging-port={port}"));
      cmd.arg("--remote-allow-origins=*");
    }
    cmd.arg("--hide-crash-restore-bubble");
    // v21：精简非必要启动标记（去掉 --disable-sync / --disable-crash-reporter / --disable-breakpad），
    // 让桌面账号的指纹浏览器更接近普通 Chromium 的默认启动参数。
    // 不传 --disable-blink-features=AutomationControlled（Moltskin 已内置 --moltskin-hide-webdriver），
    // 也不传 --disable-gpu-sandbox（会被 Chromium 判定为不受支持的命令行标记而弹出顶部黄色警告条）。
    // v17（Cloudflare Turnstile 对齐）：不再用 `--app=<url>` 启动，而是和普通双击 Chrome 完全一致的
    // 普通浏览器窗口（带标签栏/工具栏/标题栏）。原因：
    //  1) `--app` 窗口（配合剥掉 WS_CAPTION 的 WS_POPUP）会让页面里 `window.outerWidth/outerHeight`
    //     与 inner 几乎相等，这是 Turnstile 经典的「无头/内嵌」特征；普通窗口的 outer-inner 差值
    //     与 Will 手动打开能过验证的基线一致；
    //  2) 标签栏/工具栏/边框全部由 SetWindowRgn 裁到可见区之外（见 measure_chrome_content_crop），
    //     用户看到的仍然只有网页内容本身。
    // 初始窗口直接放在该账号当前 hole 的大致位置（不再用 -30000 屏外坐标）：
    // 屏外坐标会被 Turnstile 读到 window.screenX=-30000，也会造成首次拉起时那一帧「跳窗」。
    // v31.2：纯原生大窗只用普通 --window-size（不传 --window-position），由 Chromium 以默认方式居中显示。
    if let Some(env) = mobile_env.as_ref() {
      // v36：手机环境固定使用手机预设窗口尺寸（412×915 等），不沿用桌面窗口位置/尺寸。
      cmd.arg(format!("--window-size={}", env.window_size));
    } else if want_native {
      // v33.1：全局「默认窗口位置与大小」——「每次打开强制按此样式排布」开启时按设定宽高/起始位置/阶梯
      // 打开（并同步写入该账号 Preferences 的 browser.window_placement）；关闭时保留 v33.0 首启逻辑
      // （仅从未保存过位置的新号用默认 1280×820 + 阶梯，老号沿用 Chrome 记忆）。
      if let Some((px, py, nw, nh)) = native_window_placement(app, &fp_profile) {
        cmd.arg(format!("--window-position={px},{py}"));
        cmd.arg(format!("--window-size={nw},{nh}"));
      }
    } else if let Some((wx, wy, ww, wh)) = launch_window_rect_hint(app, uuid) {
      cmd.arg(format!("--window-position={wx},{wy}"));
      cmd.arg(format!("--window-size={ww},{wh}"));
    } else {
      cmd.arg("--window-size=1280,860");
    }
    // v26：账号代理 + WebRTC 防直连泄露（--force-webrtc-ip-handling-policy=disable_non_proxied_udp）。
    append_moltskin_proxy_args(&mut cmd, proxy_url);
    // v31.1：拉起前轻量探测本地代理端口是否已监听就绪（最多 2.5 秒，超时不死锁，照常拉起）。
    wait_local_proxy_port_ready(&cmd, Duration::from_millis(2500));
    // 需要先写 Cookie 时以 about:blank 启动，由短连接 CDP 写入 Cookie 后 Page.navigate 到 entry_url；
    // 否则直接把入口 URL 作为普通窗口的地址打开。
    if need_cookie_inject {
      cmd.arg("about:blank");
    } else {
      cmd.arg(clean_entry_url.as_str());
    }

    // v27（问题 #4）：挂起启动 → 登记启动屏蔽并等 WinEvent 钩子就绪 → 挂 Job（KILL_ON_JOB_CLOSE）
    // → 恢复主线程，杜绝首帧先显示再隐藏的透明/空白窗口闪现；hidden_startup 仅用于协议兜底隐藏内核。
    // v31.2：want_native（纯原生大窗）——**不**挂 CREATE_SUSPENDED、**不**登记 WinEvent 隐藏钩子，
    // 直接以普通进程正常启动（和双击 chrome.exe 100% 一致，零隐藏/零改样式/零裁剪）。
    let child = if want_native {
      spawn_moltskin_chrome(&mut cmd, false, false, true)?
    } else {
      spawn_moltskin_chrome(&mut cmd, hidden_startup, true, true)?
    };
    // v39.4：进程真正拉起后才消费一次性临时环境覆盖（失败时保留，重试仍生效）。
    crate::fp_browser::consume_temp_browser_env_override(uuid);
    let pid = child.id();

    let main_hwnd = app
      .get_window("main")
      .and_then(|w| w.hwnd().ok())
      .map(|h| h.0 as isize)
      .unwrap_or(0);

    let initial_cookie_fp =
      cookie_specs_fingerprint(&filter_cookies_for_provider(&effective_cookies, provider_id));
    // v29（问题 #3）：该账号 fp-chromium Cookies 数据库已存在且本次没有要注入的新 Cookie 时，
    // 把 last_cookie_check_at 回拨一个完整轮询周期，让轮询线程启动后立刻同步一次 Cookie 并刷新
    // auth_state（点 ↻ 刷新后「协议 | 网页」按钮立即出现，无需等 10 秒或再点一次刷新）。
    let initial_cookie_check_at = if effective_cookies.is_empty()
      && find_cookie_db(profile_dir).is_some()
    {
      Instant::now() - Duration::from_secs(FP_COOKIE_SYNC_INTERVAL_SECS)
    } else {
      Instant::now()
    };

    {
      let mut st = lock_state();
      if main_hwnd != 0 {
        st.main_hwnd = main_hwnd;
      }
      st.auto_approve_enabled = auto_approve;
      let _ = APP_HANDLE.set(app.clone());
      st.app = Some(app.clone());
      // 消费「弹出大窗/收回贴靠」目标模式：未运行时点击切换后会自动重新拉起，
      // 在这里把目标模式带入新实例，轮询首次找到窗口后即按该模式显示。
      // v31.2：want_native 为 true 时实例标记为 100% 纯原生大窗，轮询线程完全不碰它的窗口。
      // v32.3 路线B：普通网页账号恒为独立原生窗口（detached=true, native_window=true）。
      let want_native_now = st.pending_native.remove(uuid)
        || (crate::fp_browser::NATIVE_STANDALONE_WINDOWS && !hidden_startup);
      let want_detached = st.pending_detached.remove(uuid).unwrap_or(false) || want_native_now;
      st.accounts.insert(
        uuid.to_string(),
        AccountInstance {
          child,
          pid,
          hwnd: 0,
          owner_set: false,
          framed: false,
          shown: false,
          clip_applied: None,
          detached_applied: want_native_now,
          view: ViewState::default(),
          cdp_port: port,
          target_id: None,
          script_id: None,
          provider_id: provider_id.to_string(),
          profile_dir: profile_dir.to_path_buf(),
          last_visible_at: Instant::now(),
          last_cookie_check_at: initial_cookie_check_at,
          last_cookie_quick_check_at: Instant::now(),
          last_cookie_sig: String::new(),
          last_cookie_quick_sync_at: None,
          cookie_fingerprint: initial_cookie_fp,
          auth_refresh_fp: String::new(),
          cookie_sync_inflight: false,
          last_applied_rect: None,
          last_pos_attempt: None,
          last_region_relog: None,
          detached: want_detached,
          native_window: want_native_now,
          standalone_chrome_ready: false,
          force_resync: true,
          proxy_url: proxy_url.map(|p| p.to_string()),
          entry_url: entry_url.to_string(),
          viewport_applied: None,
          viewport_inflight: false,
          viewport_last_attempt: None,
          fit_script_id: None,
          content_insets: None,
          crop_settle_until: None,
          show_fail_count: 0,
          taskbar_removed: false,
          hidden_rescue: hidden_startup,
          should_show_prev: false,
          unshown_since: None,
          last_unshown_reheal_at: None,
          using_fallback_crop: false,
          cold_nudge_sent: false,
          cold_nudge_attempts: 0,
          first_title_check_at: None,
          cookie_inject_cdp: need_cookie_inject,
          timezone: timezone
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
          launch_lang: launch_lang
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(crate::fp_browser::normalize_provider_launch_lang),
          launched_at: Instant::now(),
          last_heal_at: None,
        },
      );
    }
    // v29（问题 #1）：待注入 Cookie 已在本实例启动参数/引导中消费，清掉队列避免下次重复注入。
    clear_pending_imported_cookies(uuid);
    ensure_poller();
    // v29（问题 #7）：新实例登记后立刻唤醒轮询线程。
    wake_poller();
    // 在主窗口线程内安装窗口子类化：拖动/缩放主窗口时同步毫秒级刷新所有贴靠中的
    // chrome.exe 窗口坐标（0 延迟跟手），同时保留 33ms 轮询作为兜底。
    if main_hwnd != 0 {
      let _ = app.run_on_main_thread(move || {
        install_main_subclass(main_hwnd);
      });
    }

    // v16：只在需要写 Cookie 或开启自动审批时才做一次短连接 CDP 引导；否则完全不接触 CDP。
    if use_cdp && (need_cookie_inject || auto_approve) {
      let app_for_bootstrap = app.clone();
      let entry_owned = clean_entry_url.clone();
      let fp_profile_owned = fp_profile.clone();
      let account_profile_owned = profile_dir.to_path_buf();
      let provider_owned = provider_id.to_string();
      let chrome_owned = chrome.to_path_buf();
      let proxy_owned = proxy_url.cloned();
      let uuid_owned = uuid.to_string();
      tauri::async_runtime::spawn(async move {
        cdp_bootstrap(
          &app_for_bootstrap,
          pid,
          port,
          &entry_owned,
          inject_values,
          &fp_profile_owned,
          &account_profile_owned,
          &provider_owned,
          &chrome_owned,
          proxy_owned.as_ref(),
          marker_value,
          &uuid_owned,
          need_cookie_inject,
          true,
        )
        .await;
      });
    }

    Ok(())
  }

  // ---------- v23：协议 Cookie 直读 / 隐藏 CDP 内核兜底 / 页面同源代发 ----------

  /// 按入口 URL 匹配 Cookie（域名后缀、路径前缀、Secure），并去重同名 Cookie（保留路径更长者）。
  fn cookie_header_from_specs(specs: &[ImportedCookieSpec], entry_url: &str) -> String {
    let Ok(u) = url::Url::parse(entry_url) else {
      return String::new();
    };
    let host = u.host_str().unwrap_or("").to_ascii_lowercase();
    if host.is_empty() {
      return String::new();
    }
    let req_path = u.path().to_string();
    let is_https = u.scheme().eq_ignore_ascii_case("https");
    let mut chosen: HashMap<String, (usize, String)> = HashMap::new();
    for spec in specs {
      let name = spec.name.trim();
      let value = spec.value.trim();
      if name.is_empty() || value.is_empty() {
        continue;
      }
      let dom = spec.domain.trim().trim_start_matches('.').to_ascii_lowercase();
      if dom.is_empty() {
        continue;
      }
      if host != dom && !host.ends_with(&format!(".{dom}")) {
        continue;
      }
      if spec.secure && !is_https {
        continue;
      }
      let sp_raw = spec.path.trim();
      let sp = if sp_raw.is_empty() { "/" } else { sp_raw };
      let path_ok = sp == "/"
        || req_path == sp
        || (req_path.starts_with(sp) && req_path.as_bytes().get(sp.len()) == Some(&b'/'));
      if !path_ok {
        continue;
      }
      let score = sp.len();
      let replace = chosen
        .get(name)
        .map(|(prev, _)| score >= *prev)
        .unwrap_or(true);
      if replace {
        chosen.insert(name.to_string(), (score, value.to_string()));
      }
    }
    let mut names: Vec<&String> = chosen.keys().collect();
    names.sort();
    names
      .into_iter()
      .filter_map(|n| chosen.get(n).map(|(_, v)| format!("{n}={v}")))
      .collect::<Vec<_>>()
      .join("; ")
  }

  /// v24：判断该账号当前是否正显示在右侧舞台的网页窗口中（单窗/2/4 分屏有真实网页 hole，
  /// 或窗口已 shown / 弹出大窗）。安全加固 #5：为 true 时协议兜底一律不得挂 CDP、导航或重启该窗口。
  fn account_visibly_displayed(uuid: &str) -> bool {
    let st = lock_state();
    if let Some(inst) = st.accounts.get(uuid) {
      if inst.shown || inst.detached {
        return true;
      }
    }
    if st.single_slot.as_ref().is_some_and(|(u, _)| u == uuid) {
      return true;
    }
    st.split_slots.iter().any(|s| s.uuid == uuid)
  }

  /// 读取账号当前是否处于协议模式（lightweight_chat）。
  async fn account_lightweight_flag(uuid: &str) -> Option<bool> {
    let app = {
      let st = lock_state();
      st.app.clone().or_else(|| APP_HANDLE.get().cloned())
    }?;
    let mgr = app
      .try_state::<std::sync::Arc<crate::session_manager::SessionManager>>()?
      .inner()
      .clone();
    let locked = mgr.inner.lock().await;
    locked
      .store
      .accounts
      .iter()
      .find(|a| a.uuid == uuid)
      .map(|a| a.lightweight_chat)
  }

  /// v24：从该账号 148 内核实时读取最新 Cookie（供「复制 Cookie」使用）：
  /// - 内核实例带 CDP：先校验端口归属再走 Network.getAllCookies（完整含 httpOnly）；
  /// - 零 CDP 或 CDP 失败：读取完整磁盘解密快照（按目标服务域名口径完整）。
  /// 不启动新进程、不向可见网页窗口挂 CDP。
  pub async fn live_cookie_specs(
    profile_dir: &Path,
    uuid: &str,
    provider_id: &str,
  ) -> Option<Vec<ImportedCookieSpec>> {
    let fp_profile = profile_dir.join("fp-chromium");
    let inst_info = {
      let st = lock_state();
      st.accounts
        .get(uuid)
        .map(|i| (i.cdp_port, i.pid, i.target_id.clone()))
    };
    if let Some((port, pid, target_id)) = inst_info {
      if port != 0 && pid != 0 {
        let actual_port = effective_cdp_port(port, &fp_profile);
        if let Ok(specs) =
          cdp_fetch_cookies(pid, actual_port, &fp_profile, target_id.as_deref()).await
        {
          let filtered = filter_cookies_for_provider(&specs, provider_id);
          if !filtered.is_empty() {
            return Some(filtered);
          }
        }
      }
    }
    match read_fp_chromium_cookies_from_disk(profile_dir, provider_id) {
      Ok(read) if read.is_usable() => {
        let filtered = filter_cookies_for_provider(&read.specs, provider_id);
        if filtered.is_empty() {
          None
        } else {
          Some(filtered)
        }
      }
      _ => None,
    }
  }

  /// v23/v24：直接从 fp-chromium 读取该账号当前最新 Cookie 生成入口 URL 的请求头。
  /// - 协议模式（lightweight_chat=true）且网页窗口未显示、带 CDP 的实例：Network.getAllCookies（完整含 httpOnly，权威）；
  /// - 其它情况（零 CDP 或网页模式/可见窗口）：只读目标服务域名口径完整的磁盘解密快照，
  ///   绝不向正在网页模式登录/过人机验证的可见窗口挂 CDP。
  /// 不依赖 WebView2 存储来回倒一手，避免 v22 那种“写入损坏再读错”的链路。
  pub async fn protocol_cookie_header(
    uuid: &str,
    provider_id: &str,
    entry_url: &str,
  ) -> Option<String> {
    // v39.7.3：账号指纹内核未在运行时不再直接 `?` 返回 None——改为由 `app_data_dir/profiles/{uuid}`
    // 定位资料目录，直接走下面现成的零 CDP 磁盘解密读 Cookie 逻辑；只有实例正在运行且满足条件时才走 CDP。
    let inst_info = {
      let st = lock_state();
      st.accounts.get(uuid).map(|inst| {
        (
          inst.cdp_port,
          inst.pid,
          inst.target_id.clone(),
          inst.profile_dir.clone(),
        )
      })
    };
    let profile_dir = match inst_info.as_ref() {
      Some((_, _, _, dir)) => dir.clone(),
      None => {
        let app = {
          let st = lock_state();
          st.app.clone().or_else(|| APP_HANDLE.get().cloned())
        }?;
        let app_data_dir = app.path().app_data_dir().ok()?;
        app_data_dir.join("profiles").join(uuid)
      }
    };
    if let Some((port, pid, target_id, _)) = inst_info.as_ref() {
      let (port, pid) = (*port, *pid);
      let lightweight = account_lightweight_flag(uuid).await.unwrap_or(false);
      let fp_profile = profile_dir.join("fp-chromium");
      if port != 0 && pid != 0 && lightweight && !account_visibly_displayed(uuid) {
        let actual_port = effective_cdp_port(port, &fp_profile);
        if let Ok(specs) =
          cdp_fetch_cookies(pid, actual_port, &fp_profile, target_id.as_deref()).await
        {
          let filtered = filter_cookies_for_provider(&specs, provider_id);
          let header = cookie_header_from_specs(&filtered, entry_url);
          if !header.trim().is_empty() {
            return Some(header);
          }
        }
      }
    }
    if inst_info.is_none() {
      // v39.7.3：账号未运行——复用「我已登录，同步 Cookie / 切协议」同款零 CDP 磁盘解密读取（含认证 Cookie 校验），
      // 同时覆盖协议授权窗口（fingerprint-chromium-external/account-<uuid>）与独立浏览器窗口（profiles/<uuid>/fp-chromium）。
      if let Ok((header, _specs, _source)) =
        read_login_cookies_from_disk(&profile_dir, uuid, provider_id, entry_url)
      {
        if !header.trim().is_empty() {
          return Some(header);
        }
      }
    }
    match read_fp_chromium_cookies_from_disk(&profile_dir, provider_id) {
      Ok(read) if read.is_usable() => {
        let filtered = filter_cookies_for_provider(&read.specs, provider_id);
        let header = cookie_header_from_specs(&filtered, entry_url);
        if header.trim().is_empty() {
          None
        } else {
          Some(header)
        }
      }
      _ => None,
    }
  }

  /// v23/v24：协议模式下将零 CDP 实例重启为「隐藏 + 带 CDP」的指纹内核（同一资料目录与登录态）。
  /// 安全加固 #5 硬性守卫：仅当 lightweight_chat=true 且该账号网页窗口当前未显示在屏幕上
  /// （单窗/2 分屏/4 分屏没有它的网页 hole、未 shown、未弹出大窗）时才允许；等待短暂隐藏过渡，
  /// 绝不向可见网页窗口挂 CDP、导航或重启，守住防跳窗与 Turnstile 零干扰。
  /// v27：返回 (CDP 端口, 浏览器进程 PID, 是否本次新拉起)。
  /// 新拉起时使用挂起启动 + SW_HIDE + 隐藏槽位，绝不把可见/Turnstile 页面放到屏外坐标。
  async fn ensure_protocol_cdp_port(app: &AppHandle, uuid: &str) -> Result<(u16, u32, bool), String> {
    let mgr = app
      .try_state::<std::sync::Arc<crate::session_manager::SessionManager>>()
      .map(|s| s.inner().clone())
      .ok_or_else(|| "会话管理器不可用".to_string())?;
    let (provider_id, profile_dir, proxy_url, entry_url, timezone, launch_lang) = {
      let locked = mgr.inner.lock().await;
      let acc = locked
        .store
        .accounts
        .iter()
        .find(|a| a.uuid == uuid)
        .cloned()
        .ok_or_else(|| "未找到对应的账号记录".to_string())?;
      if !acc.lightweight_chat {
        return Err("账号当前为网页模式，已拒绝在网页窗口挂调试端口或重启".to_string());
      }
      let spec = crate::providers::resolve_provider(&acc.provider_id)
        .ok_or_else(|| "未找到对应的服务配置".to_string())?;
      if !spec.info.enabled {
        return Err("该服务尚未开放应用内嵌".to_string());
      }
      let proxy = crate::session_manager::SessionManager::resolve_account_effective_proxy(
        &locked.store,
        &acc,
      )
      .ok()
      .flatten();
      (
        acc.provider_id.as_str().to_string(),
        locked.app_data_dir.join("profiles").join(uuid),
        proxy,
        spec.info.entry_url.clone(),
        acc.timezone.clone(),
        acc.launch_lang.clone(),
      )
    };
    // 切到协议模式后的过渡帧里网页窗口可能还没隐藏：最多等 1.5 秒。
    for _ in 0..15 {
      if !account_visibly_displayed(uuid) {
        break;
      }
      tokio::time::sleep(Duration::from_millis(100)).await;
    }
    if account_visibly_displayed(uuid) {
      return Err(
        "账号网页窗口正在屏幕上显示，已拒绝后台挂调试端口/重启（防干扰登录与人机验证）".to_string(),
      );
    }
    {
      let st = lock_state();
      if let Some(inst) = st.accounts.get(uuid) {
        if inst.cdp_port != 0 && inst.pid != 0 {
          return Ok((inst.cdp_port, inst.pid, false));
        }
      }
    }
    let chrome = resolve_chrome(&profile_dir).ok_or_else(|| {
      "未检测到 Moltskin 159.0.8154.59 指纹内核，请先安装指纹内核".to_string()
    })?;
    let url = url::Url::parse(&entry_url).map_err(|e| format!("服务入口地址错误: {e}"))?;
    if lock_state().accounts.contains_key(uuid) {
      // 同一 uuid 即将以同一资料目录重新拉起隐藏内核：同步等待旧进程释放锁。
      let _ = sleep_account_sync(uuid);
    }
    // 不注入 Cookie、不开自动审批，只开 CDP；同资料目录会保留浏览器自己的登录 Cookie。
    // v27（问题 #4）：隐藏协议兜底内核以 SW_HIDE + 挂起启动，不放到屏外 -30000 坐标。
    launch_account_page(
      app,
      uuid,
      &provider_id,
      &profile_dir,
      proxy_url.as_ref(),
      url.as_str(),
      &[],
      &chrome,
      false,
      true,
      true,
      timezone.as_deref(),
      launch_lang.as_deref(),
    )
    .await?;
    let (port, pid) = lock_state()
      .accounts
      .get(uuid)
      .map(|i| (i.cdp_port, i.pid))
      .unwrap_or((0, 0));
    if port == 0 || pid == 0 {
      return Err("未分配到 CDP 调试端口".to_string());
    }
    if account_visibly_displayed(uuid) {
      let _ = sleep_account(uuid);
      return Err("检测到账号已在网页窗口显示，已放弃协议兜底".to_string());
    }
    Ok((port, pid, true))
  }

  /// 带重试地等待刚拉起的 CDP 内核就绪并读取全部 Cookie。
  async fn cdp_fetch_cookies_wait(
    expected_pid: u32,
    port: u16,
    fp_profile: &Path,
    target_id: Option<&str>,
  ) -> Result<Vec<ImportedCookieSpec>, String> {
    let mut last_err = String::from("CDP 尚未就绪");
    let deadline = Instant::now() + Duration::from_millis(4500);
    for _ in 0..20 {
      if Instant::now() >= deadline {
        break;
      }
      let actual_port = effective_cdp_port(port, fp_profile);
      match cdp_fetch_cookies(expected_pid, actual_port, fp_profile, target_id).await {
        Ok(s) if !s.is_empty() => return Ok(s),
        Ok(_) => last_err = "CDP Cookie 为空".to_string(),
        Err(e) => last_err = e,
      }
      tokio::time::sleep(Duration::from_millis(200)).await;
    }
    Err(last_err)
  }

  fn active_instance_fp_profile(uuid: &str) -> PathBuf {
    let st = lock_state();
    st.accounts
      .get(uuid)
      .map(|i| i.profile_dir.join("fp-chromium"))
      .unwrap_or_default()
  }

  async fn rescue_protocol_specs(
    app: &AppHandle,
    uuid: &str,
    _provider_id: &str,
  ) -> Result<Vec<ImportedCookieSpec>, String> {
    let (port, pid, fresh) = ensure_protocol_cdp_port(app, uuid).await?;
    let fp_profile = active_instance_fp_profile(uuid);
    let res = cdp_fetch_cookies_wait(pid, port, &fp_profile, None).await;
    // v27（问题 #4）：为本次兜底临时拉起的隐藏内核读完即休眠，不留 5 分钟。
    if fresh {
      let _ = sleep_account(uuid);
    }
    res
  }

  /// v23：协议模式缺少有效 Cookie（比如 v22 已被覆盖）时的兜底：
  /// 拉起/复用隐藏 CDP 内核，直接把浏览器里真实登录着的 Cookie 构造成协议请求头。
  /// v27（问题 #4）：临时拉起的隐藏内核读完 Cookie 后立即 sleep_account，不再保留 5 分钟。
  pub async fn rescue_protocol_cookie_header(
    app: &AppHandle,
    uuid: &str,
    provider_id: &str,
    entry_url: &str,
  ) -> Option<String> {
    let (port, pid, fresh) = ensure_protocol_cdp_port(app, uuid).await.ok()?;
    let fp_profile = active_instance_fp_profile(uuid);
    let specs_res = cdp_fetch_cookies_wait(pid, port, &fp_profile, None).await;
    if fresh {
      let _ = sleep_account(uuid);
    }
    let specs = specs_res.ok()?;
    let filtered = filter_cookies_for_provider(&specs, provider_id);
    let header = cookie_header_from_specs(&filtered, entry_url);
    if header.trim().is_empty() {
      None
    } else {
      Some(header)
    }
  }

  async fn cdp_call_timeout(
    ws: &mut LocalWs,
    id: i64,
    method: &str,
    params: serde_json::Value,
    timeout_secs: u64,
  ) -> Result<serde_json::Value, String> {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    let payload = serde_json::json!({ "id": id, "method": method, "params": params });
    ws.send(Message::Text(payload.to_string().into()))
      .await
      .map_err(|e| format!("CDP 发送失败: {e}"))?;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs);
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

  fn cdp_origin_of(raw: &str) -> Option<String> {
    let u = url::Url::parse(raw).ok()?;
    let scheme = u.scheme().to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
      return None;
    }
    let host = u.host_str()?.to_ascii_lowercase();
    let port = u.port().map(|p| format!(":{p}")).unwrap_or_default();
    Some(format!("{scheme}://{host}{port}"))
  }

  /// v23：在账号指纹浏览器页面内执行同源 fetch（真实 148 内核 TLS/HTTP2 指纹 + 页面 Cookie + cf_clearance），
  /// 用于 Cloudflare 对 Rust HTTP 客户端返回 403 时的兜底代发。
  pub async fn cdp_page_fetch(
    uuid: &str,
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&[u8]>,
  ) -> Result<crate::fp_browser::CdpFetchResponse, String> {
    let clean = uuid.trim();
    let app_opt = {
      let st = lock_state();
      st.app.clone()
    };
    let app = app_opt
      .or_else(|| APP_HANDLE.get().cloned())
      .ok_or_else(|| "指纹浏览器尚未初始化".to_string())?;
    let (port, pid, _fresh) = ensure_protocol_cdp_port(&app, clean).await?;
    // v24（安全加固 #5）：二次校验，绝不对可见网页窗口导航或挂 CDP。
    if account_visibly_displayed(clean) {
      return Err("账号网页窗口正在显示，已拒绝隐藏内核页面代发".to_string());
    }
    let fp_profile = active_instance_fp_profile(clean);
    let actual_port = effective_cdp_port(port, &fp_profile);
    let client = reqwest::Client::builder()
      .no_proxy()
      .timeout(Duration::from_millis(1500))
      .build()
      .map_err(|e| format!("创建 CDP 客户端失败: {e}"))?;
    let (_target_id, ws_url) = cdp_pick_page(&client, pid, actual_port, &fp_profile, None)
      .await
      .ok_or_else(|| "CDP 页面不可用（端口归属校验未通过或未就绪）".to_string())?;
    let (mut ws, _) = tokio_tungstenite::connect_async(ws_url.as_str())
      .await
      .map_err(|e| format!("CDP 连接失败: {e}"))?;
    let want_origin = cdp_origin_of(url).ok_or_else(|| "代发 URL 无效".to_string())?;
    // 检查当前页面是否已在目标站点源，不在则导航到该源首页（入口页）并等待就绪。
    let mut cur = fetch_cdp_eval_string(&mut ws, 1, "location.href").await.unwrap_or_default();
    if cdp_origin_of(&cur).as_deref() != Some(want_origin.as_str()) {
      let nav_url = format!("{want_origin}/");
      let _ = cdp_call_timeout(
        &mut ws,
        2,
        "Page.navigate",
        serde_json::json!({ "url": nav_url }),
        5,
      )
      .await;
      for _ in 0..24 {
        tokio::time::sleep(Duration::from_millis(250)).await;
        cur = fetch_cdp_eval_string(&mut ws, 3, "location.href").await.unwrap_or_default();
        let ready = fetch_cdp_eval_string(&mut ws, 4, "document.readyState").await.unwrap_or_default();
        if cdp_origin_of(&cur).as_deref() == Some(want_origin.as_str())
          && (ready == "interactive" || ready == "complete")
        {
          break;
        }
      }
    }
    let url_json = serde_json::to_string(url).map_err(|e| format!("序列化 URL 失败: {e}"))?;
    let method_json = serde_json::to_string(&method.to_ascii_uppercase())
      .map_err(|e| format!("序列化方法失败: {e}"))?;
    let headers_json = serde_json::to_string(headers).map_err(|e| format!("序列化请求头失败: {e}"))?;
    let body_json = match body {
      Some(b) => serde_json::to_string(&base64::engine::general_purpose::STANDARD.encode(b))
        .map_err(|e| format!("序列化请求体失败: {e}"))?,
      None => "null".to_string(),
    };
    let js = format!(
      r#"(async()=>{{try{{const H={headers};const B={body};const init={{method:{method},headers:H,credentials:'include',cache:'no-store',redirect:'follow'}};if(B!==null){{const bin=atob(B);const u=new Uint8Array(bin.length);for(let i=0;i<bin.length;i++)u[i]=bin.charCodeAt(i);init.body=u;}}const r=await fetch({url},init);const ab=await r.arrayBuffer();const u8=new Uint8Array(ab);let s='';const c=0x8000;for(let i=0;i<u8.length;i+=c){{s+=String.fromCharCode.apply(null,u8.subarray(i,i+c));}}const hs=[];r.headers.forEach((v,k)=>hs.push([k,v]));return JSON.stringify({{ok:true,status:r.status,headers:hs,b64:btoa(s),url:r.url}});}}catch(e){{return JSON.stringify({{ok:false,error:String(e)}});}}}})()"#,
      headers = headers_json,
      body = body_json,
      method = method_json,
      url = url_json
    );
    let eval = cdp_call_timeout(
      &mut ws,
      5,
      "Runtime.evaluate",
      serde_json::json!({ "expression": js, "awaitPromise": true, "returnByValue": true }),
      45,
    )
    .await?;
    let _ = ws.close(None).await;
    if eval.get("exceptionDetails").is_some() {
      return Err("页面代发脚本异常".to_string());
    }
    let raw = eval
      .get("result")
      .and_then(|r| r.get("value"))
      .and_then(|v| v.as_str())
      .unwrap_or("");
    if raw.is_empty() {
      return Err("页面代发返回为空".to_string());
    }
    let parsed: serde_json::Value =
      serde_json::from_str(raw).map_err(|e| format!("页面代发结果解析失败: {e}"))?;
    if parsed.get("ok").and_then(|v| v.as_bool()) != Some(true) {
      return Err(format!(
        "页面代发失败: {}",
        parsed.get("error").and_then(|v| v.as_str()).unwrap_or("未知错误")
      ));
    }
    let status = parsed.get("status").and_then(|v| v.as_u64()).unwrap_or(0) as u16;
    let body_b64 = parsed.get("b64").and_then(|v| v.as_str()).unwrap_or("");
    let body_bytes = base64::engine::general_purpose::STANDARD
      .decode(body_b64)
      .unwrap_or_default();
    let mut resp_headers: Vec<(String, String)> = Vec::new();
    if let Some(arr) = parsed.get("headers").and_then(|v| v.as_array()) {
      for pair in arr {
        if let Some(p) = pair.as_array() {
          let k = p.first().and_then(|v| v.as_str()).unwrap_or("");
          let v = p.get(1).and_then(|v| v.as_str()).unwrap_or("");
          if !k.is_empty() {
            resp_headers.push((k.to_string(), v.to_string()));
          }
        }
      }
    }
    Ok(crate::fp_browser::CdpFetchResponse {
      status,
      headers: resp_headers,
      body: body_bytes,
    })
  }

  async fn fetch_cdp_eval_string(ws: &mut LocalWs, id: i64, expr: &str) -> Option<String> {
    let v = cdp_call_timeout(
      ws,
      id,
      "Runtime.evaluate",
      serde_json::json!({ "expression": expr, "returnByValue": true }),
      4,
    )
    .await
    .ok()?;
    v.get("result")
      .and_then(|r| r.get("value"))
      .and_then(|x| x.as_str())
      .map(|s| s.to_string())
  }
}

#[cfg(windows)]
pub use imp::*;
