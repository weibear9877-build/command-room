//! v33.2：Windows 原生 OLE 文件拖出（DoDragDrop + CF_HDROP）。
//!
//! 拖拽消息里的文件卡片到桌面 / 资源管理器 / 微信 / 钉钉 / 网页上传框时，前端调用 `start_native_file_drag`：
//! 1. 把媒体缓存里的源文件按**原本文件名**在 `%TEMP%\helm-drag\<随机短目录>\` 建硬链接（失败则复制）；
//! 2. 在独立线程里 `OleInitialize` + `DoDragDrop(CF_HDROP)`，交给 Windows 原生拖放（阻塞到松手，绝不占主线程）；
//! 3. 软件启动与空闲时清理过期的 `%TEMP%\helm-drag\` 临时目录（保留最近若干分钟，防目标程序异步读取中断）。
//!
//! 平时零开销：不预下载、不常驻内存，只在鼠标拖出那一刻才建临时硬链接。

use std::path::{Path, PathBuf};

/// 拖出临时根目录：`%TEMP%\helm-drag`。
pub fn drag_root_dir() -> PathBuf {
  std::env::temp_dir().join("helm-drag")
}

/// 清理过期的拖出临时目录：只删除修改时间早于 `keep_secs` 秒前的目录，保留最近几分钟防异步读取中断。
pub fn cleanup_stale_drag_dirs(keep_secs: u64) {
  let root = drag_root_dir();
  let Ok(rd) = std::fs::read_dir(&root) else {
    return;
  };
  let cutoff = std::time::SystemTime::now().checked_sub(std::time::Duration::from_secs(keep_secs));
  for ent in rd.flatten() {
    let path = ent.path();
    let Ok(meta) = ent.metadata() else {
      continue;
    };
    if !meta.is_dir() {
      continue;
    }
    let stale = match (meta.modified().ok(), cutoff) {
      (Some(modified), Some(cut)) => modified < cut,
      _ => false,
    };
    if stale {
      let _ = std::fs::remove_dir_all(&path);
    }
  }
}

/// 把原始文件名清洗为 Windows 合法文件名（保留原文件名与扩展名，去掉非法字符与路径分隔符）。
pub fn sanitize_drag_display_name(raw: &str, src: &Path) -> String {
  let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw).trim();
  let mut cleaned: String = base
    .chars()
    .filter(|c| !c.is_control() && !matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'))
    .collect();
  while cleaned.ends_with('.') || cleaned.ends_with(' ') {
    cleaned.pop();
  }
  let cleaned = cleaned.trim().to_string();
  let mut name = if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
    "file".to_string()
  } else {
    cleaned
  };
  if !name.contains('.') {
    if let Some(ext) = src.extension().and_then(|e| e.to_str()).filter(|e| !e.trim().is_empty()) {
      name.push('.');
      name.push_str(ext);
    }
  }
  name
}

/// 在 `%TEMP%\helm-drag\<随机短目录>\<原本文件名>` 建硬链接（同盘秒级、零额外空间；失败则复制）。
pub fn prepare_drag_temp_file(src: &Path, display_name: Option<&str>) -> Result<PathBuf, String> {
  if !src.is_file() {
    return Err("缓存文件不存在，请先下载或重新缓存该文件".to_string());
  }
  let root = drag_root_dir();
  std::fs::create_dir_all(&root).map_err(|e| format!("创建拖拽临时目录失败: {e}"))?;
  let name = sanitize_drag_display_name(display_name.unwrap_or(""), src);
  // 随机短目录（8 位十六进制），避免同名冲突与多文件同时拖出互不影响。
  let short: String = uuid::Uuid::new_v4().simple().to_string().chars().take(8).collect();
  let dir = root.join(short);
  std::fs::create_dir_all(&dir).map_err(|e| format!("创建拖拽临时目录失败: {e}"))?;
  let dst = dir.join(&name);
  if std::fs::hard_link(src, &dst).is_err() {
    if let Err(e) = std::fs::copy(src, &dst) {
      let _ = std::fs::remove_dir_all(&dir);
      return Err(format!("准备拖拽文件失败: {e}"));
    }
  }
  Ok(dst)
}

/// 启动 Windows 原生 OLE 文件拖放（CF_HDROP）。立即返回；真正的阻塞拖放循环在独立线程里运行。
pub fn start_ole_file_drag(temp_file: PathBuf) -> Result<(), String> {
  #[cfg(target_os = "windows")]
  {
    ole::start_ole_file_drag(temp_file)
  }
  #[cfg(not(target_os = "windows"))]
  {
    let _ = temp_file;
    Err("仅 Windows 支持把文件拖到其他软件".to_string())
  }
}

#[cfg(target_os = "windows")]
mod ole {
  use super::*;
  use std::os::windows::ffi::OsStrExt;
  use windows::core::{implement, BOOL, HRESULT, Result as WinResult};
  use windows::Win32::Foundation::{
    DATA_S_SAMEFORMATETC, DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS,
    DV_E_FORMATETC, DV_E_TYMED, E_NOTIMPL, HGLOBAL, OLE_E_ADVISENOTSUPPORTED, S_OK,
  };
  use windows::Win32::System::Com::{
    IAdviseSink, IDataObject, IDataObject_Impl, IEnumFORMATETC, IEnumSTATDATA, DATADIR_GET,
    DVASPECT_CONTENT, FORMATETC, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL,
  };
  use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
  use windows::Win32::System::Ole::{
    DoDragDrop, IDropSource, IDropSource_Impl, OleInitialize, CF_HDROP, DROPEFFECT,
    DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_NONE,
  };
  use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
  use windows::Win32::UI::Shell::{SHCreateStdEnumFmtEtc, DROPFILES};

  /// `DROPFILES` 头 + 双 NUL 结尾的 UTF-16 路径列表（HDROP 的内存布局）。
  fn hdrop_bytes(paths: &[PathBuf]) -> Vec<u8> {
    let header = std::mem::size_of::<DROPFILES>();
    let mut wide: Vec<u16> = Vec::new();
    for p in paths {
      wide.extend(p.as_os_str().encode_wide());
      wide.push(0);
    }
    wide.push(0);
    let mut buf = vec![0u8; header + wide.len() * 2];
    let df = DROPFILES {
      pFiles: header as u32,
      pt: Default::default(),
      fNC: BOOL(0),
      fWide: BOOL(1),
    };
    // SAFETY: DROPFILES 是 POD，按字节拷进缓冲区开头。
    unsafe {
      std::ptr::copy_nonoverlapping(&df as *const DROPFILES as *const u8, buf.as_mut_ptr(), header);
    }
    for (i, w) in wide.iter().enumerate() {
      buf[header + i * 2..header + i * 2 + 2].copy_from_slice(&w.to_le_bytes());
    }
    buf
  }

  /// 把字节复制进一块新的 HGLOBAL（接收方负责释放）。
  unsafe fn to_hglobal(bytes: &[u8]) -> WinResult<HGLOBAL> {
    let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len())?;
    let p = GlobalLock(h);
    if p.is_null() {
      return Err(windows::core::Error::from_thread());
    }
    std::ptr::copy_nonoverlapping(bytes.as_ptr(), p as *mut u8, bytes.len());
    let _ = GlobalUnlock(h);
    Ok(h)
  }

  fn hdrop_format() -> FORMATETC {
    FORMATETC {
      cfFormat: CF_HDROP.0,
      ptd: std::ptr::null_mut(),
      dwAspect: DVASPECT_CONTENT.0,
      lindex: -1,
      tymed: TYMED_HGLOBAL.0 as u32,
    }
  }

  /// 只提供 CF_HDROP 一种格式的数据对象。
  #[implement(IDataObject)]
  struct FileData {
    bytes: Vec<u8>,
  }

  #[allow(non_snake_case)]
  impl IDataObject_Impl for FileData_Impl {
    fn GetData(&self, pformatetcin: *const FORMATETC) -> WinResult<STGMEDIUM> {
      let hr = self.QueryGetData(pformatetcin);
      if hr.is_err() {
        return Err(hr.into());
      }
      // SAFETY: 数据在本线程里复制进一块新的 HGLOBAL，接收方拿走所有权。
      let h = unsafe { to_hglobal(&self.bytes)? };
      Ok(STGMEDIUM {
        tymed: TYMED_HGLOBAL.0 as u32,
        u: STGMEDIUM_0 { hGlobal: h },
        pUnkForRelease: std::mem::ManuallyDrop::new(None),
      })
    }

    fn GetDataHere(&self, _pformatetc: *const FORMATETC, _pmedium: *mut STGMEDIUM) -> WinResult<()> {
      Err(E_NOTIMPL.into())
    }

    fn QueryGetData(&self, pformatetc: *const FORMATETC) -> HRESULT {
      if pformatetc.is_null() {
        return DV_E_FORMATETC;
      }
      // SAFETY: 调用方保证指针有效。
      let f = unsafe { &*pformatetc };
      if f.cfFormat != CF_HDROP.0 || f.dwAspect != DVASPECT_CONTENT.0 {
        return DV_E_FORMATETC;
      }
      if f.tymed & TYMED_HGLOBAL.0 as u32 == 0 {
        return DV_E_TYMED;
      }
      S_OK
    }

    fn GetCanonicalFormatEtc(
      &self,
      _pformatectin: *const FORMATETC,
      pformatectcout: *mut FORMATETC,
    ) -> HRESULT {
      if !pformatectcout.is_null() {
        // SAFETY: 调用方保证指针有效。
        unsafe { (*pformatectcout).ptd = std::ptr::null_mut() }
      }
      DATA_S_SAMEFORMATETC
    }

    fn SetData(
      &self,
      _pformatetc: *const FORMATETC,
      _pmedium: *const STGMEDIUM,
      _frelease: BOOL,
    ) -> WinResult<()> {
      Err(E_NOTIMPL.into())
    }

    fn EnumFormatEtc(&self, dwdirection: u32) -> WinResult<IEnumFORMATETC> {
      if dwdirection != DATADIR_GET.0 as u32 {
        return Err(E_NOTIMPL.into());
      }
      // SAFETY: 标准枚举器，Shell 自己管理其生命周期。
      unsafe { SHCreateStdEnumFmtEtc(&[hdrop_format()]) }
    }

    fn DAdvise(
      &self,
      _pformatetc: *const FORMATETC,
      _advf: u32,
      _padvsink: windows::core::Ref<'_, IAdviseSink>,
    ) -> WinResult<u32> {
      Err(OLE_E_ADVISENOTSUPPORTED.into())
    }

    fn DUnadvise(&self, _dwconnection: u32) -> WinResult<()> {
      Err(OLE_E_ADVISENOTSUPPORTED.into())
    }

    fn EnumDAdvise(&self) -> WinResult<IEnumSTATDATA> {
      Err(OLE_E_ADVISENOTSUPPORTED.into())
    }
  }

  /// 拖动源：Esc 取消、松开左键落下、其余交默认光标。
  #[implement(IDropSource)]
  struct Source;

  #[allow(non_snake_case)]
  impl IDropSource_Impl for Source_Impl {
    fn QueryContinueDrag(&self, fescapepressed: BOOL, grfkeystate: MODIFIERKEYS_FLAGS) -> HRESULT {
      if fescapepressed.as_bool() {
        return DRAGDROP_S_CANCEL;
      }
      if grfkeystate & MK_LBUTTON == MODIFIERKEYS_FLAGS(0) {
        return DRAGDROP_S_DROP;
      }
      S_OK
    }

    fn GiveFeedback(&self, _dweffect: DROPEFFECT) -> HRESULT {
      DRAGDROP_S_USEDEFAULTCURSORS
    }
  }

  /// 在独立 STA 线程里跑 DoDragDrop（阻塞到用户松手/取消），绝不阻塞 Tauri 主线程与异步运行时。
  pub fn start_ole_file_drag(temp_file: PathBuf) -> Result<(), String> {
    if !temp_file.is_file() {
      return Err("拖拽文件不存在".to_string());
    }
    std::thread::Builder::new()
      .name("helm-native-drag".to_string())
      .spawn(move || {
        // SAFETY: 本线程刚创建、尚未初始化 COM；OleInitialize 后为 STA，DoDragDrop 自带消息循环。
        unsafe {
          let _ = OleInitialize(None);
          let bytes = hdrop_bytes(&[temp_file]);
          let data: IDataObject = FileData { bytes }.into();
          let source: IDropSource = Source.into();
          let mut effect = DROPEFFECT_NONE;
          let _ = DoDragDrop(&data, &source, DROPEFFECT_COPY | DROPEFFECT_LINK, &mut effect);
        }
      })
      .map_err(|e| format!("启动拖拽失败: {e}"))?;
    Ok(())
  }
}
