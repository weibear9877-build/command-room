use super::*;

// ================= v33.2：「协议缓存」管理（media_cache 自定义目录 / 容量上限 / 分类清理 / 明细） =================

/// v33.2：「协议缓存」设置——持久化在 `<app_data_dir>/media_cache_prefs.json`。
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MediaCachePrefs {
    /// 自定义缓存目录；None / 空串 = 使用默认目录 `<app_data_dir>/media_cache`。
    pub custom_dir: Option<String>,
    /// 最大文件数量上限（默认 400）。
    pub max_files: u32,
    /// 最大总容量上限（MB，默认 300）。
    pub max_size_mb: u32,
}

pub const MEDIA_CACHE_DEFAULT_MAX_FILES: u32 = 400;
pub const MEDIA_CACHE_DEFAULT_MAX_SIZE_MB: u32 = 300;
const MEDIA_CACHE_PREFS_FILE: &str = "media_cache_prefs.json";

impl Default for MediaCachePrefs {
    fn default() -> Self {
        Self {
            custom_dir: None,
            max_files: MEDIA_CACHE_DEFAULT_MAX_FILES,
            max_size_mb: MEDIA_CACHE_DEFAULT_MAX_SIZE_MB,
        }
    }
}

#[derive(Clone, Debug, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaCacheCategoryStats {
    pub count: u64,
    pub bytes: u64,
}

/// v33.2：协议缓存面板总览（目录 / 上限 / 总文件数 / 总大小 / 图片 / 文档 / 其他）。
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaCacheOverview {
    pub dir: String,
    pub default_dir: String,
    pub is_custom: bool,
    pub max_files: u32,
    pub max_size_mb: u32,
    pub total_files: u64,
    pub total_bytes: u64,
    pub image: MediaCacheCategoryStats,
    pub document: MediaCacheCategoryStats,
    pub other: MediaCacheCategoryStats,
    /// 本次切换目录时自动迁移成功的文件数 / 失败数（其他操作恒为 0）。
    pub migrated_files: u64,
    pub migrate_failed_files: u64,
}

/// v33.2：协议缓存明细中的单个文件。
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaCacheFileItem {
    pub filename: String,
    pub ext: String,
    /// image | document | other
    pub category: String,
    pub mime_type: String,
    pub size_bytes: u64,
    pub modified_ms: u64,
}

/// v33.2：按扩展名给协议缓存文件分类（图片 / 文档 / 其他文件）。
pub(crate) fn media_cache_category_for_ext(ext: &str) -> &'static str {
    match ext.to_ascii_lowercase().as_str() {
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "bmp" | "avif" | "heic" | "heif"
        | "ico" => "image",
        // V1.1.18（B7）：视频 / 音频分类（对齐协议缓存管理 全部/图片/视频/音频/文档/其他 六个标签）
        "mp4" | "m4v" | "webm" | "mov" | "mkv" | "avi" | "flv" | "wmv" | "ts" | "3gp" => "video",
        "mp3" | "wav" | "flac" | "aac" | "ogg" | "m4a" | "opus" | "wma" => "audio",
        "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "md" | "markdown"
        | "csv" | "tsv" | "json" | "xml" | "yaml" | "yml" | "log" | "html" | "htm" | "css"
        | "sql" | "sh" | "toml" | "ini" | "py" | "rs" | "ts" | "tsx" | "js" | "jsx" => "document",
        _ => "other",
    }
}

/// v33.2：读取 `<app_data_dir>/media_cache_prefs.json`（文件不存在 / 损坏时回退默认值）。
pub(crate) fn load_media_cache_prefs(app_data_dir: &Path) -> MediaCachePrefs {
    let mut prefs = std::fs::read_to_string(app_data_dir.join(MEDIA_CACHE_PREFS_FILE))
        .ok()
        .and_then(|raw| serde_json::from_str::<MediaCachePrefs>(&raw).ok())
        .unwrap_or_default();
    prefs.max_files = prefs.max_files.clamp(10, 100_000);
    prefs.max_size_mb = prefs.max_size_mb.clamp(1, 100_000);
    prefs.custom_dir = prefs
        .custom_dir
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    prefs
}

/// v33.2：解析「协议缓存」当前生效目录（自定义目录优先，否则默认 `<app_data_dir>/media_cache`）。
pub(crate) fn resolve_media_cache_dir_for(app_data_dir: &Path) -> PathBuf {
    let prefs = load_media_cache_prefs(app_data_dir);
    match prefs.custom_dir.as_deref() {
        Some(dir) => PathBuf::from(dir),
        None => app_data_dir.join("media_cache"),
    }
}

/// v33.2：校验协议缓存文件名（只能是单层文件名，绝不允许路径穿越）。
pub(crate) fn safe_media_cache_filename(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.starts_with('.')
    {
        return Err("无效的缓存文件名".to_string());
    }
    Ok(trimmed.to_string())
}

impl SessionManager {
    pub(crate) fn read_media_cache_prefs(app_data_dir: &Path) -> MediaCachePrefs {
        load_media_cache_prefs(app_data_dir)
    }

    pub(crate) fn write_media_cache_prefs(
        app_data_dir: &Path,
        prefs: &MediaCachePrefs,
    ) -> Result<(), String> {
        let path = app_data_dir.join(MEDIA_CACHE_PREFS_FILE);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("创建配置目录失败: {e}"))?;
        }
        let text =
            serde_json::to_string_pretty(prefs).map_err(|e| format!("序列化配置失败: {e}"))?;
        let tmp = app_data_dir.join(format!(
            ".{MEDIA_CACHE_PREFS_FILE}.tmp-{}",
            Uuid::new_v4().simple()
        ));
        std::fs::write(&tmp, format!("{text}\n")).map_err(|e| format!("写入配置失败: {e}"))?;
        if std::fs::rename(&tmp, &path).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return Err("保存协议缓存配置失败（无法替换旧文件）".to_string());
        }
        Ok(())
    }

    pub(crate) fn default_media_cache_dir(app_data_dir: &Path) -> PathBuf {
        app_data_dir.join("media_cache")
    }

    pub(crate) fn resolve_media_cache_dir(app_data_dir: &Path) -> PathBuf {
        resolve_media_cache_dir_for(app_data_dir)
    }

    /// v38（H2）：协议缓存目录 / 文件存在性缓存失效（清理、迁移、裁剪后调用；`new_dir` 有值时同步更新目录缓存）。
    pub(crate) async fn refresh_media_cache_caches(&self, new_dir: Option<PathBuf>) {
        let mut locked = self.inner.lock().await;
        if let Some(dir) = new_dir {
            locked.media_cache_dir_cache = dir;
        }
        {
            // 单独作用域：让内存缓存锁守卫在 `locked` 释放前先释放（否则 E0597 临时值生命周期报错）。
            let mut map = locked
                .media_cache_exists_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            map.clear();
        }
    }

    fn media_cache_overview_for(
        app_data_dir: &Path,
        migrated_files: u64,
        migrate_failed_files: u64,
    ) -> MediaCacheOverview {
        let prefs = Self::read_media_cache_prefs(app_data_dir);
        let default_dir = Self::default_media_cache_dir(app_data_dir);
        let dir = Self::resolve_media_cache_dir(app_data_dir);
        let mut ov = MediaCacheOverview {
            dir: dir.to_string_lossy().into_owned(),
            default_dir: default_dir.to_string_lossy().into_owned(),
            is_custom: prefs.custom_dir.is_some(),
            max_files: prefs.max_files,
            max_size_mb: prefs.max_size_mb,
            total_files: 0,
            total_bytes: 0,
            image: MediaCacheCategoryStats::default(),
            document: MediaCacheCategoryStats::default(),
            other: MediaCacheCategoryStats::default(),
            migrated_files,
            migrate_failed_files,
        };
        let Ok(rd) = std::fs::read_dir(&dir) else {
            return ov;
        };
        for ent in rd.flatten() {
            let Ok(meta) = ent.metadata() else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let len = meta.len();
            let name = ent.file_name().to_string_lossy().to_string();
            if name.starts_with('.') && name.contains(".tmp-") {
                continue;
            }
            let ext = name
                .rsplit_once('.')
                .map(|(_, e)| e.to_ascii_lowercase())
                .unwrap_or_default();
            let cat = media_cache_category_for_ext(&ext);
            ov.total_files += 1;
            ov.total_bytes = ov.total_bytes.saturating_add(len);
            let slot = match cat {
                "image" => &mut ov.image,
                "document" => &mut ov.document,
                _ => &mut ov.other,
            };
            slot.count += 1;
            slot.bytes = slot.bytes.saturating_add(len);
        }
        ov
    }

    /// v33.2：协议缓存总览（当前目录、上限、总数量/体积、分类统计）。
    /// v38（H3）：目录遍历与逐文件 metadata 放到 spawn_blocking，不再堵 tokio 工作线程。
    pub async fn media_cache_overview(&self) -> Result<MediaCacheOverview, String> {
        let app_data_dir = self.app_data_dir().await;
        tokio::task::spawn_blocking(move || Self::media_cache_overview_for(&app_data_dir, 0, 0))
            .await
            .map_err(|e| format!("读取协议缓存总览失败: {e}"))
    }

    /// v33.2：协议缓存文件明细（filter: all / image / document / other），按修改时间倒序。
    /// v38（H3）：目录遍历与逐文件 metadata 放到 spawn_blocking。
    pub async fn list_media_cache_files(
        &self,
        filter: Option<String>,
    ) -> Result<Vec<MediaCacheFileItem>, String> {
        let app_data_dir = self.app_data_dir().await;
        tokio::task::spawn_blocking(move || {
            Self::list_media_cache_files_blocking(&app_data_dir, filter)
        })
        .await
        .map_err(|e| format!("读取协议缓存明细失败: {e}"))?
    }

    fn list_media_cache_files_blocking(
        app_data_dir: &Path,
        filter: Option<String>,
    ) -> Result<Vec<MediaCacheFileItem>, String> {
        let dir = Self::resolve_media_cache_dir(app_data_dir);
        let want = match filter.as_deref().map(str::trim).unwrap_or("all") {
            "image" | "video" | "audio" | "document" | "other" => {
                filter.as_deref().map(str::trim).unwrap_or("all")
            }
            _ => "all",
        };
        let mut items: Vec<MediaCacheFileItem> = Vec::new();
        let Ok(rd) = std::fs::read_dir(&dir) else {
            return Ok(items);
        };
        for ent in rd.flatten() {
            let Ok(meta) = ent.metadata() else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let name = ent.file_name().to_string_lossy().to_string();
            if name.starts_with('.') && name.contains(".tmp-") {
                continue;
            }
            let ext = name
                .rsplit_once('.')
                .map(|(_, e)| e.to_ascii_lowercase())
                .unwrap_or_default();
            let cat = media_cache_category_for_ext(&ext);
            if want != "all" && cat != want {
                continue;
            }
            let modified_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::SystemTime::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            items.push(MediaCacheFileItem {
                mime_type: Self::mime_from_cache_filename(&name).to_string(),
                filename: name,
                ext,
                category: cat.to_string(),
                size_bytes: meta.len(),
                modified_ms,
            });
        }
        items.sort_by(|a, b| b.modified_ms.cmp(&a.modified_ms));
        Ok(items)
    }

    /// v33.2：切换协议缓存目录（None = 恢复默认）——把原目录已有缓存文件自动迁移到新目录，并持久化。
    pub async fn set_media_cache_directory(
        &self,
        new_dir: Option<String>,
    ) -> Result<MediaCacheOverview, String> {
        let app_data_dir = self.app_data_dir().await;
        let mut prefs = Self::read_media_cache_prefs(&app_data_dir);
        let old_dir = Self::resolve_media_cache_dir(&app_data_dir);
        let default_dir = Self::default_media_cache_dir(&app_data_dir);
        let (target_dir, custom): (PathBuf, Option<String>) =
            match new_dir.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                Some(raw) => {
                    let p = PathBuf::from(raw);
                    if !p.is_absolute() {
                        return Err("请选择完整的绝对路径文件夹".to_string());
                    }
                    (p, Some(raw.to_string()))
                }
                None => (default_dir.clone(), None),
            };
        std::fs::create_dir_all(&target_dir).map_err(|e| format!("创建目录失败: {e}"))?;
        let mut migrated: u64 = 0;
        let mut failed: u64 = 0;
        if old_dir != target_dir {
            if let Ok(rd) = std::fs::read_dir(&old_dir) {
                for ent in rd.flatten() {
                    let src = ent.path();
                    let is_file = ent.metadata().map(|m| m.is_file()).unwrap_or(false);
                    if !is_file {
                        continue;
                    }
                    let dst = target_dir.join(ent.file_name());
                    if std::fs::rename(&src, &dst).is_ok() {
                        migrated += 1;
                    } else if std::fs::copy(&src, &dst).is_ok() {
                        let _ = std::fs::remove_file(&src);
                        migrated += 1;
                    } else {
                        failed += 1;
                    }
                }
            }
        }
        prefs.custom_dir = custom;
        Self::write_media_cache_prefs(&app_data_dir, &prefs)?;
        Self::prune_media_cache_for(&app_data_dir, &target_dir);
        // v38（H2）：prefs 已写入——同步更新 InnerState 的目录缓存并清空文件存在性缓存。
        self.refresh_media_cache_caches(Some(target_dir.clone()))
            .await;
        Ok(Self::media_cache_overview_for(
            &app_data_dir,
            migrated,
            failed,
        ))
    }

    /// v33.2：保存容量上限（最大文件数 / 最大总容量 MB），持久化并立即按新上限清理。
    pub async fn update_media_cache_limits(
        &self,
        max_files: u32,
        max_size_mb: u32,
    ) -> Result<MediaCacheOverview, String> {
        let app_data_dir = self.app_data_dir().await;
        let mut prefs = Self::read_media_cache_prefs(&app_data_dir);
        prefs.max_files = max_files.clamp(10, 100_000);
        prefs.max_size_mb = max_size_mb.clamp(1, 100_000);
        Self::write_media_cache_prefs(&app_data_dir, &prefs)?;
        let dir = Self::resolve_media_cache_dir(&app_data_dir);
        Self::prune_media_cache_for(&app_data_dir, &dir);
        // v38（H2）：按新上限裁剪后清空文件存在性缓存。
        self.refresh_media_cache_caches(None).await;
        Ok(Self::media_cache_overview_for(&app_data_dir, 0, 0))
    }

    /// V1.1.16（第 12 项）：从会话记录里找出被清理文件关联的远端 URL（写进清理黑名单，防轮询 / 同步自动拉回）。
    fn media_urls_for_files(
        store: &crate::storage::AccountsStoreFile,
        files: &[String],
    ) -> Vec<String> {
        let want: std::collections::HashSet<&str> = files.iter().map(|s| s.as_str()).collect();
        let mut hits: Vec<String> = Vec::new();
        {
            let mut inspect = |msgs: &[crate::storage::GroupChatMessage]| {
                for m in msgs {
                    for md in &m.media {
                        if let Some(lp) = md.local_path.as_deref() {
                            let base = std::path::Path::new(lp.trim())
                                .file_name()
                                .map(|s| s.to_string_lossy().to_string())
                                .unwrap_or_else(|| lp.trim().to_string());
                            if want.contains(lp.trim()) || want.contains(base.as_str()) {
                                let u = md.url.trim();
                                if !u.is_empty()
                                    && (u.starts_with("http://") || u.starts_with("https://"))
                                {
                                    if !hits.iter().any(|x| x == u) {
                                        hits.push(u.to_string());
                                    }
                                }
                            }
                        }
                    }
                }
            };
            for g in &store.group_chats {
                inspect(&g.messages);
            }
            for dc in &store.cue_direct_chats {
                inspect(&dc.messages);
                for t in &dc.archived_topics {
                    inspect(&t.messages);
                }
            }
        }
        hits
    }

    /// V1.1.18（B6）：图片按内容 SHA-256 去重命名 —— 字节完全相同（哪怕换了带签名的 URL）只存一份。
    /// 返回 (文件名, 是否新写入)。
    fn write_content_addressed_image(
        cache_dir: &std::path::Path,
        bytes: &[u8],
        ext: &str,
    ) -> Option<(String, bool)> {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(bytes);
        let hex: String = digest.iter().map(|b| format!("{:02x}", b)).collect();
        let name = format!("img-{}.{}", &hex[..32], ext);
        let path = cache_dir.join(&name);
        if path.is_file() {
            if let Ok(md) = std::fs::metadata(&path) {
                if md.len() as usize == bytes.len() {
                    return Some((name, false));
                }
            }
        }
        if std::fs::write(&path, bytes).is_ok() {
            Some((name, true))
        } else {
            None
        }
    }

    /// V1.1.18（B5）：收集一批消息引用的媒体本机文件名（local_path 的 basename）与远端 URL。
    pub(super) fn collect_media_refs(
        msgs: &[crate::storage::GroupChatMessage],
    ) -> (Vec<String>, Vec<String>) {
        let mut files: Vec<String> = Vec::new();
        let mut urls: Vec<String> = Vec::new();
        for m in msgs {
            for md in &m.media {
                if let Some(lp) = md
                    .local_path
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let base = std::path::Path::new(lp)
                        .file_name()
                        .map(|s| s.to_string_lossy().to_string())
                        .unwrap_or_else(|| lp.to_string());
                    if !base.is_empty() && !files.iter().any(|x| x == &base) {
                        files.push(base);
                    }
                }
                let u = md.url.trim();
                if (u.starts_with("http://") || u.starts_with("https://"))
                    && !urls.iter().any(|x| x == u)
                {
                    urls.push(u.to_string());
                }
            }
        }
        (files, urls)
    }

    /// V1.1.18（B5）：「清空记录」时彻底清理该会话引用的本机媒体缓存 ——
    /// 只删「未被其他任何会话 / 归档引用」的文件；同时删除 media_cache/ 原文件 + 对应 thumbs/ 缩略图；
    /// 并把删掉的文件名与 URL 写入 media_cache_deleted.json 黑名单（轮询 / 同步绝不拉回）。
    pub(super) fn purge_cleared_media_refs(
        store: &crate::storage::AccountsStoreFile,
        app_data_dir: &std::path::Path,
        files: &[String],
        urls: &[String],
        skip_group_id: Option<&str>,
        skip_cue_topic: Option<(&str, &str)>,
    ) -> usize {
        use std::collections::HashSet;
        if files.is_empty() && urls.is_empty() {
            return 0;
        }
        let mut still_files: HashSet<String> = HashSet::new();
        let mut still_urls: HashSet<String> = HashSet::new();
        let mut scan = |msgs: &[crate::storage::GroupChatMessage]| {
            for m in msgs {
                for md in &m.media {
                    if let Some(lp) = md
                        .local_path
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        let base = std::path::Path::new(lp)
                            .file_name()
                            .map(|s| s.to_string_lossy().to_string())
                            .unwrap_or_else(|| lp.to_string());
                        if !base.is_empty() {
                            still_files.insert(base);
                        }
                    }
                    let u = md.url.trim();
                    if !u.is_empty() && (u.starts_with("http://") || u.starts_with("https://")) {
                        still_urls.insert(u.to_string());
                    }
                }
            }
        };
        for g in &store.group_chats {
            if Some(g.id.as_str()) == skip_group_id {
                continue;
            }
            scan(&g.messages);
        }
        for dc in &store.cue_direct_chats {
            let skip_acc = skip_cue_topic.is_some_and(|(u, _)| u == dc.account_uuid);
            if !skip_acc {
                scan(&dc.messages);
            }
            for t in &dc.archived_topics {
                if skip_acc && skip_cue_topic.is_some_and(|(_, tid)| tid == t.id) {
                    continue;
                }
                scan(&t.messages);
            }
        }
        let dir = Self::resolve_media_cache_dir(app_data_dir);
        let thumbs = app_data_dir.join("media_cache").join("thumbs");
        let mut deleted_files: Vec<String> = Vec::new();
        let mut deleted_urls: Vec<String> = Vec::new();
        for f in files {
            if still_files.contains(f) {
                continue;
            }
            let path = dir.join(f);
            // V1.1.19（第 9 项）：必须先按原文件 metadata 算出缩略图路径，再删原文件，最后删缩略图！
            // （旧代码先 remove_file 再调 thumb_path_for_media_file → metadata 必然 Err → thumbs/t*.jpg 一张都没删过）
            let tp = Self::thumb_path_for_media_file(&dir, &thumbs, f);
            if path.is_file() {
                let _ = std::fs::remove_file(&path);
            }
            if let Some(tp) = tp {
                if tp.is_file() {
                    let _ = std::fs::remove_file(&tp);
                }
            }
            deleted_files.push(f.clone());
        }
        for u in urls {
            if !still_urls.contains(u) {
                deleted_urls.push(u.clone());
            }
        }
        if !deleted_files.is_empty() || !deleted_urls.is_empty() {
            crate::cache_guard::add_media_blacklist(app_data_dir, &deleted_files, &deleted_urls);
        }
        deleted_files.len()
    }

    /// V1.1.18（B5）：按与前端缩略图缓存完全相同的规则（文件名 + mtime 秒 + 大小 + 360 边长）
    /// 推出 thumbs/t<hash>.jpg 路径，以便清空记录时一并删除对应缩略图。
    fn thumb_path_for_media_file(
        dir: &std::path::Path,
        thumbs_dir: &std::path::Path,
        fname: &str,
    ) -> Option<std::path::PathBuf> {
        let p = dir.join(fname);
        let md = std::fs::metadata(&p).ok()?;
        if !md.is_file() {
            return None;
        }
        let mtime = md
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        std::hash::Hash::hash(fname, &mut hasher);
        std::hash::Hash::hash(&mtime, &mut hasher);
        std::hash::Hash::hash(&md.len(), &mut hasher);
        std::hash::Hash::hash(&360u32, &mut hasher);
        Some(thumbs_dir.join(format!("t{:x}.jpg", std::hash::Hasher::finish(&hasher))))
    }

    /// v33.2：删除协议缓存中勾选的若干文件。
    /// V1.1.16（第 12 项）：删除的同时把文件名与关联 URL 写进清理黑名单 `media_cache_deleted.json`，
    /// 后台自动下载 / 轮询 / 同步命中黑名单一律跳过，绝不偷偷重新下载回来。
    pub async fn delete_media_cache_files(
        &self,
        filenames: Vec<String>,
    ) -> Result<MediaCacheOverview, String> {
        let app_data_dir = self.app_data_dir().await;
        let dir = Self::resolve_media_cache_dir(&app_data_dir);
        let mut deleted: Vec<String> = Vec::new();
        let thumbs = app_data_dir.join("media_cache").join("thumbs");
        for raw in &filenames {
            let safe = Self::validate_media_cache_filename(raw)?;
            let path = dir.join(safe);
            // V1.1.19（第 9 项）：先算缩略图路径再删原文件，随后一并删掉 thumbs/t*.jpg。
            let tp = Self::thumb_path_for_media_file(&dir, &thumbs, safe);
            if path.is_file() {
                let _ = std::fs::remove_file(&path);
            }
            if let Some(tp) = tp {
                if tp.is_file() {
                    let _ = std::fs::remove_file(&tp);
                }
            }
            deleted.push(safe.to_string());
        }
        if !deleted.is_empty() {
            let urls = {
                let locked = self.inner.lock().await;
                Self::media_urls_for_files(&locked.store, &deleted)
            };
            crate::cache_guard::add_media_blacklist(&app_data_dir, &deleted, &urls);
        }
        // v38（H2）：删过缓存文件——清空文件存在性缓存。
        self.refresh_media_cache_caches(None).await;
        Ok(Self::media_cache_overview_for(&app_data_dir, 0, 0))
    }

    /// v33.2：按分类一键清理协议缓存（image / document / other / all）。
    pub async fn clear_media_cache_category(
        &self,
        category: String,
    ) -> Result<MediaCacheOverview, String> {
        let app_data_dir = self.app_data_dir().await;
        let dir = Self::resolve_media_cache_dir(&app_data_dir);
        let want = category.trim().to_ascii_lowercase();
        let mut deleted: Vec<String> = Vec::new();
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for ent in rd.flatten() {
                let Ok(meta) = ent.metadata() else {
                    continue;
                };
                if !meta.is_file() {
                    continue;
                }
                let name = ent.file_name().to_string_lossy().to_string();
                let ext = name
                    .rsplit_once('.')
                    .map(|(_, e)| e.to_ascii_lowercase())
                    .unwrap_or_default();
                let cat = media_cache_category_for_ext(&ext);
                if want == "all" || want == cat {
                    let thumbs = app_data_dir.join("media_cache").join("thumbs");
                    let tp = Self::thumb_path_for_media_file(&dir, &thumbs, &name);
                    let _ = std::fs::remove_file(ent.path());
                    if let Some(tp) = tp {
                        if tp.is_file() {
                            let _ = std::fs::remove_file(&tp);
                        }
                    }
                    deleted.push(name);
                }
            }
        }
        // V1.1.16（第 12 项）：分类清理同样写进清理黑名单（文件名 + 关联 URL），防轮询/同步自动拉回
        if !deleted.is_empty() {
            let urls = {
                let locked = self.inner.lock().await;
                Self::media_urls_for_files(&locked.store, &deleted)
            };
            crate::cache_guard::add_media_blacklist(&app_data_dir, &deleted, &urls);
        }
        // v38（H2）：按分类清理后清空文件存在性缓存。
        self.refresh_media_cache_caches(None).await;
        Ok(Self::media_cache_overview_for(&app_data_dir, 0, 0))
    }

    /// v33.2：拖拽消息里的纯远程外链文件时，由后端带账号 Cookie / 代理异步拉进媒体缓存（不阻塞主线程）。
    /// 成功返回缓存文件内容（与 load_cached_media 相同的 payload），供聊天输入框挂为待发送附件或本地秒拖。
    pub async fn cache_media_url_for_attach(
        &self,
        app: &AppHandle,
        url: String,
        suggested_name: Option<String>,
        provider_id: Option<String>,
        account_uuid: Option<String>,
    ) -> Result<CachedMediaPayload, String> {
        use base64::Engine as _;
        let raw_url = url.trim().to_string();
        if raw_url.is_empty() {
            return Err("缺少文件地址".to_string());
        }
        let requested_pid = provider_id
            .as_deref()
            .and_then(ProviderId::parse)
            .filter(|p| !p.is_external());
        let mut proxy_url: Option<Url> = None;
        let mut cookie_header = String::new();
        let mut fetch_pid: Option<ProviderId> = requested_pid.clone();
        let mut account_key: Option<AccountKey> = None;
        {
            let locked = self.inner.lock().await;
            let lookup = |pid: &ProviderId| -> Option<AccountRecord> {
                let by_uuid = account_uuid.as_deref().and_then(|u| {
                    locked
                        .store
                        .accounts
                        .iter()
                        .find(|a| &a.provider_id == pid && a.uuid == u)
                        .cloned()
                });
                by_uuid.or_else(|| {
                    locked
                        .store
                        .accounts
                        .iter()
                        .find(|a| &a.provider_id == pid && a.auth_state == AuthState::Authenticated)
                        .cloned()
                })
            };
            if let Some(pid) = requested_pid.clone() {
                if let Some(acc) = lookup(&pid) {
                    proxy_url = Self::resolve_account_effective_proxy(&locked.store, &acc)
                        .ok()
                        .flatten();
                    if acc.auth_state == AuthState::Authenticated {
                        account_key = Some(AccountKey {
                            provider_id: pid,
                            uuid: acc.uuid.clone(),
                        });
                    }
                }
            } else {
                for pid in [
                    ProviderId::cue(),
                    ProviderId::hark(),
                    ProviderId::muse(),
                    ProviderId::xiaodou(),
                    ProviderId::dot(),
                    ProviderId::gemini(),
                    ProviderId::pickle(),
                ] {
                    if crate::protocol_client::is_provider_first_party_media_url(&pid, &raw_url) {
                        fetch_pid = Some(pid.clone());
                        if let Some(acc) = lookup(&pid) {
                            proxy_url = Self::resolve_account_effective_proxy(&locked.store, &acc)
                                .ok()
                                .flatten();
                            if acc.auth_state == AuthState::Authenticated {
                                account_key = Some(AccountKey {
                                    provider_id: pid,
                                    uuid: acc.uuid.clone(),
                                });
                            }
                        }
                        break;
                    }
                }
            }
        }
        if let Some(key) = account_key.as_ref() {
            cookie_header = self
                .read_protocol_cookie_header_for_key(app, key)
                .await
                .unwrap_or_default();
        }
        let mut mime: Option<String> = None;
        let mut filename_hint = suggested_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let bytes: Vec<u8>;
        if let Some((data_mime, data_bytes)) = Self::decode_data_url_bytes(&raw_url) {
            mime = Some(data_mime);
            bytes = data_bytes;
        } else {
            let parsed = Url::parse(&raw_url).map_err(|_| "文件地址无效".to_string())?;
            if !matches!(parsed.scheme(), "http" | "https") {
                return Err("不支持的文件地址".to_string());
            }
            let media_pid = fetch_pid.unwrap_or_else(ProviderId::cue);
            let fetched_response = if media_pid.is_pickle() {
                crate::protocol_pickle::fetch_pickle_media_any(proxy_url.as_ref(), &raw_url, 30)
                    .await
            } else {
                crate::protocol_client::fetch_media_response(
                    proxy_url.as_ref(),
                    &media_pid,
                    &cookie_header,
                    &raw_url,
                )
                .await
            };
            let Some(mut response) = fetched_response else {
                return Err(
                    "拉取失败：无法访问该文件地址（链接可能已过期或需要重新登录）".to_string(),
                );
            };
            if let Some(ct) = response
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .map(|v| v.split(';').next().unwrap_or(v).trim().to_string())
                .filter(|v| !v.is_empty())
            {
                mime = Some(ct);
            }
            if filename_hint.is_none() {
                if let Some(cd) = response
                    .headers()
                    .get(reqwest::header::CONTENT_DISPOSITION)
                    .and_then(|v| v.to_str().ok())
                {
                    if let Some(index) = cd.to_ascii_lowercase().find("filename=") {
                        let name = cd[index + 9..]
                            .split(';')
                            .next()
                            .unwrap_or("")
                            .trim()
                            .trim_matches(['"', '\''])
                            .trim();
                        if !name.is_empty() {
                            filename_hint = Some(name.to_string());
                        }
                    }
                }
            }
            let max_bytes = 200 * 1024 * 1024;
            bytes = crate::protocol_client::read_media_bytes(&mut response, max_bytes)
                .await
                .ok_or_else(|| "拉取失败：文件过大或读取失败".to_string())?;
        }
        let ext = Self::safe_media_cache_ext(mime.as_deref(), filename_hint.as_deref(), &raw_url);
        let app_data_dir = self.app_data_dir().await;
        let cache_dir = Self::resolve_media_cache_dir(&app_data_dir);
        std::fs::create_dir_all(&cache_dir).map_err(|e| format!("创建媒体缓存目录失败: {e}"))?;
        // V1.1.18（B6）：图片按内容 SHA-256 去重命名（同一张图换签名 URL 也只存一份）。
        let is_image = crate::protocol_client::classify_media_kind(
            &raw_url,
            mime.as_deref(),
            filename_hint.as_deref(),
        ) == "image";
        let cache_name = if is_image {
            match Self::write_content_addressed_image(&cache_dir, &bytes, ext) {
                Some((name, _)) => name,
                None => return Err("写入媒体缓存失败".to_string()),
            }
        } else {
            let name = format!("{}.{}", Uuid::new_v4().simple(), ext);
            std::fs::write(cache_dir.join(&name), &bytes)
                .map_err(|e| format!("写入媒体缓存失败: {e}"))?;
            name
        };
        Self::prune_media_cache_for(&app_data_dir, &cache_dir);
        // v38（H2）：新文件已写入但可能触发了裁剪——清空存在性缓存让下次快照重新校验。
        self.refresh_media_cache_caches(None).await;
        let mime_type = mime
            .clone()
            .filter(|m| !m.trim().is_empty())
            .unwrap_or_else(|| Self::mime_from_cache_filename(&cache_name).to_string());
        let text_content = Self::extract_utf8_text_preview(
            &bytes,
            Some(mime_type.as_str()),
            filename_hint.as_deref().or(Some(cache_name.as_str())),
            &raw_url,
        );
        Ok(CachedMediaPayload {
            filename: cache_name,
            mime_type,
            size_bytes: bytes.len() as u64,
            data_base64: base64::engine::general_purpose::STANDARD.encode(&bytes),
            text_content,
        })
    }

    pub(super) fn safe_media_cache_ext(
        mime: Option<&str>,
        name: Option<&str>,
        url: &str,
    ) -> &'static str {
        for raw in [
            name.unwrap_or(""),
            url.split(['?', '#']).next().unwrap_or(""),
        ] {
            if let Some((_, ext)) = raw.trim().rsplit_once('.') {
                let e = ext.to_ascii_lowercase();
                let matched = match e.as_str() {
                    "png" => Some("png"),
                    "jpg" | "jpeg" => Some("jpg"),
                    "webp" => Some("webp"),
                    "gif" => Some("gif"),
                    "svg" => Some("svg"),
                    "bmp" => Some("bmp"),
                    "avif" => Some("avif"),
                    "heic" => Some("heic"),
                    "heif" => Some("heif"),
                    "ico" => Some("ico"),
                    "mp4" | "m4v" => Some("mp4"),
                    "webm" => Some("webm"),
                    "mov" => Some("mov"),
                    "mkv" => Some("mkv"),
                    "avi" => Some("avi"),
                    "mp3" => Some("mp3"),
                    "wav" => Some("wav"),
                    "ogg" => Some("ogg"),
                    "m4a" => Some("m4a"),
                    "flac" => Some("flac"),
                    "aac" => Some("aac"),
                    "opus" => Some("opus"),
                    "txt" => Some("txt"),
                    "md" | "markdown" => Some("md"),
                    "pdf" => Some("pdf"),
                    "doc" => Some("doc"),
                    "docx" => Some("docx"),
                    "xls" => Some("xls"),
                    "xlsx" => Some("xlsx"),
                    "ppt" => Some("ppt"),
                    "pptx" => Some("pptx"),
                    "csv" => Some("csv"),
                    "tsv" => Some("tsv"),
                    "json" => Some("json"),
                    "xml" => Some("xml"),
                    "yaml" | "yml" => Some("yaml"),
                    "log" => Some("log"),
                    "html" | "htm" => Some("html"),
                    "css" => Some("css"),
                    "sql" => Some("sql"),
                    "sh" => Some("sh"),
                    "toml" => Some("toml"),
                    "ini" => Some("ini"),
                    "py" => Some("py"),
                    "rs" => Some("rs"),
                    "ts" => Some("ts"),
                    "tsx" => Some("tsx"),
                    "js" => Some("js"),
                    "jsx" => Some("jsx"),
                    "zip" => Some("zip"),
                    "7z" => Some("7z"),
                    "tar" => Some("tar"),
                    "gz" | "tgz" => Some("gz"),
                    "rar" => Some("rar"),
                    "dmg" => Some("dmg"),
                    "exe" => Some("exe"),
                    "apk" => Some("apk"),
                    "ipa" => Some("ipa"),
                    _ => None,
                };
                if let Some(m) = matched {
                    return m;
                }
            }
        }
        if let Some(m) = mime.map(|s| s.to_ascii_lowercase()) {
            if m.contains("png") {
                return "png";
            }
            if m.contains("jpeg") || m.contains("jpg") {
                return "jpg";
            }
            if m.contains("webp") {
                return "webp";
            }
            if m.contains("gif") {
                return "gif";
            }
            if m.contains("svg") {
                return "svg";
            }
            if m.contains("mp4") {
                return "mp4";
            }
            if m.contains("webm") {
                return "webm";
            }
            if m.contains("quicktime") {
                return "mov";
            }
            if m.contains("mpeg") && m.starts_with("audio/") {
                return "mp3";
            }
            if m.contains("wav") {
                return "wav";
            }
            if m.contains("pdf") {
                return "pdf";
            }
            if m.contains("json") {
                return "json";
            }
            if m.contains("markdown") {
                return "md";
            }
            if m.contains("csv") {
                return "csv";
            }
            if m.contains("html") {
                return "html";
            }
            if m.starts_with("text/") {
                return "txt";
            }
        }
        "bin"
    }

    pub(crate) fn mime_from_cache_filename(filename: &str) -> &'static str {
        let ext = filename
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase())
            .unwrap_or_default();
        match ext.as_str() {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "webp" => "image/webp",
            "gif" => "image/gif",
            "svg" => "image/svg+xml",
            "bmp" => "image/bmp",
            "avif" => "image/avif",
            "heic" => "image/heic",
            "heif" => "image/heif",
            "ico" => "image/x-icon",
            "mp4" | "m4v" => "video/mp4",
            "webm" => "video/webm",
            "mov" => "video/quicktime",
            "mkv" => "video/x-matroska",
            "avi" => "video/x-msvideo",
            "mp3" => "audio/mpeg",
            "wav" => "audio/wav",
            "ogg" | "opus" => "audio/ogg",
            "m4a" => "audio/mp4",
            "flac" => "audio/flac",
            "aac" => "audio/aac",
            "pdf" => "application/pdf",
            "txt" | "log" | "py" | "rs" | "ts" | "tsx" | "js" | "jsx" | "css" | "sql" | "sh"
            | "toml" | "ini" | "tsv" => "text/plain; charset=utf-8",
            "md" | "markdown" => "text/markdown; charset=utf-8",
            "csv" => "text/csv; charset=utf-8",
            "json" => "application/json; charset=utf-8",
            "xml" => "application/xml; charset=utf-8",
            "html" | "htm" => "text/html; charset=utf-8",
            "yaml" | "yml" => "text/yaml; charset=utf-8",
            "zip" => "application/zip",
            _ => "application/octet-stream",
        }
    }

    #[cfg(desktop)]
    pub(super) fn resolve_markdown_local_path(raw_target: &str) -> Option<std::path::PathBuf> {
        let trimmed = raw_target
            .trim()
            .trim_matches(['<', '>'])
            .split_whitespace()
            .next()
            .unwrap_or("")
            .trim();
        if trimmed.is_empty() {
            return None;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("mailto:")
            || lower.starts_with("data:")
            || lower.starts_with("javascript:")
            || lower.starts_with('#')
        {
            return None;
        }
        if lower.starts_with("file://") {
            if let Ok(parsed) = url::Url::parse(trimmed) {
                if let Ok(p) = parsed.to_file_path() {
                    return Some(p);
                }
            }
            let stripped = trimmed.trim_start_matches("file://");
            return Some(std::path::PathBuf::from(stripped));
        }
        if trimmed == "~" || trimmed.starts_with("~/") || trimmed.starts_with("~\\") {
            let home = std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(std::path::PathBuf::from)?;
            let rest = trimmed
                .trim_start_matches('~')
                .trim_start_matches(['/', '\\']);
            return Some(if rest.is_empty() {
                home
            } else {
                home.join(rest)
            });
        }
        let bytes = trimmed.as_bytes();
        let is_win_abs = bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && (bytes[2] == b'\\' || bytes[2] == b'/');
        if trimmed.starts_with('/') || is_win_abs {
            return Some(std::path::PathBuf::from(trimmed));
        }
        None
    }

    #[cfg(desktop)]
    pub(super) fn extract_and_cache_local_markdown_media(
        app_data_dir: &std::path::Path,
        text: &str,
    ) -> (String, Vec<GroupMediaAttachment>) {
        const MAX_LOCAL_FILES: usize = 12;
        const MAX_LOCAL_FILE_BYTES: u64 = 50 * 1024 * 1024;
        let cache_dir = Self::resolve_media_cache_dir(app_data_dir);
        let mut cache_dir_ready = false;
        let mut seen_paths = HashSet::<std::path::PathBuf>::new();
        let mut out_media = Vec::<GroupMediaAttachment>::new();
        let mut cleaned = String::with_capacity(text.len());
        let mut cursor = 0usize;

        while cursor < text.len() {
            let rest = &text[cursor..];
            let Some(open_rel) = rest.find('[') else {
                cleaned.push_str(rest);
                break;
            };
            let bracket_start = cursor + open_rel;
            let is_image = bracket_start > 0 && text.as_bytes()[bracket_start - 1] == b'!';
            let prefix_start = if is_image {
                bracket_start - 1
            } else {
                bracket_start
            };
            cleaned.push_str(&text[cursor..prefix_start]);

            let after_open = &text[bracket_start + 1..];
            let Some(close_bracket_rel) = after_open.find("](") else {
                cleaned.push_str(&text[prefix_start..bracket_start + 1]);
                cursor = bracket_start + 1;
                continue;
            };
            let label = &after_open[..close_bracket_rel];
            if label.contains('\n') || label.contains('[') {
                cleaned.push_str(&text[prefix_start..bracket_start + 1]);
                cursor = bracket_start + 1;
                continue;
            }
            let target_start = bracket_start + 1 + close_bracket_rel + 2;
            let after_paren = &text[target_start..];
            let (raw_target, close_paren_end_rel) =
                if let Some(inner) = after_paren.strip_prefix('<') {
                    if let Some(gt_rel) = inner.find(">)") {
                        (&inner[..gt_rel], 1 + gt_rel + 1)
                    } else {
                        let Some(close_paren_rel) = after_paren.find(')') else {
                            cleaned.push_str(&text[prefix_start..bracket_start + 1]);
                            cursor = bracket_start + 1;
                            continue;
                        };
                        (&after_paren[..close_paren_rel], close_paren_rel)
                    }
                } else {
                    let Some(close_paren_rel) = after_paren.find(')') else {
                        cleaned.push_str(&text[prefix_start..bracket_start + 1]);
                        cursor = bracket_start + 1;
                        continue;
                    };
                    (&after_paren[..close_paren_rel], close_paren_rel)
                };
            if raw_target.contains('\n') {
                cleaned.push_str(&text[prefix_start..bracket_start + 1]);
                cursor = bracket_start + 1;
                continue;
            }
            let token_end = target_start + close_paren_end_rel + 1;
            let full_token = &text[prefix_start..token_end];

            if let Some(path) = Self::resolve_markdown_local_path(raw_target) {
                let meta_ok = std::fs::metadata(&path)
                    .ok()
                    .filter(|m| m.is_file() && m.len() <= MAX_LOCAL_FILE_BYTES);
                if meta_ok.is_some() {
                    let canonical = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
                    if seen_paths.contains(&canonical) {
                        if !is_image {
                            cleaned.push_str(label);
                        }
                        cursor = token_end;
                        continue;
                    }
                    if out_media.len() < MAX_LOCAL_FILES {
                        if let Ok(bytes) = std::fs::read(&canonical) {
                            if (bytes.len() as u64) <= MAX_LOCAL_FILE_BYTES {
                                if !cache_dir_ready {
                                    let _ = std::fs::create_dir_all(&cache_dir);
                                    cache_dir_ready = true;
                                }
                                let file_name = canonical
                                    .file_name()
                                    .map(|s| s.to_string_lossy().to_string())
                                    .unwrap_or_else(|| "file.bin".to_string());
                                let kind = crate::protocol_client::classify_media_kind(
                                    "",
                                    None,
                                    Some(&file_name),
                                );
                                let ext = Self::safe_media_cache_ext(None, Some(&file_name), "");
                                // V1.1.18（B6）：图片按内容 SHA-256 去重命名。
                                let cache_write_ok = if kind == "image" {
                                    match Self::write_content_addressed_image(
                                        &cache_dir, &bytes, ext,
                                    ) {
                                        Some((name, _)) => Some(name),
                                        None => None,
                                    }
                                } else {
                                    let name = format!("{}.{}", Uuid::new_v4().simple(), ext);
                                    if std::fs::write(cache_dir.join(&name), &bytes).is_ok() {
                                        Some(name)
                                    } else {
                                        None
                                    }
                                };
                                if let Some(cache_name) = cache_write_ok {
                                    seen_paths.insert(canonical);
                                    let resolved_mime =
                                        Self::mime_from_cache_filename(&cache_name).to_string();
                                    let text_preview = Self::extract_utf8_text_preview(
                                        &bytes,
                                        Some(&resolved_mime),
                                        Some(&file_name),
                                        "",
                                    );
                                    // v31.13：已落盘缓存的图片不再内联 base64 data URL（前端按需 load_cached_media），省掉快照与 WebView 内存。
                                    out_media.push(GroupMediaAttachment {
                                        kind: kind.to_string(),
                                        url: String::new(),
                                        mime_type: Some(resolved_mime),
                                        name: Some(file_name.clone()),
                                        local_path: Some(cache_name),
                                        text_preview,
                                        size_bytes: Some(bytes.len() as u64),
                                        sync_blob_sha256: None,
                                    });
                                    if !is_image {
                                        cleaned.push_str(if label.trim().is_empty() {
                                            &file_name
                                        } else {
                                            label
                                        });
                                    }
                                    cursor = token_end;
                                    continue;
                                }
                            }
                        }
                    }
                }
            }

            cleaned.push_str(full_token);
            cursor = token_end;
        }

        if !out_media.is_empty() {
            Self::prune_media_cache_for(app_data_dir, &cache_dir);
        }
        let normalized = if out_media.is_empty() {
            text.to_string()
        } else {
            cleaned
                .lines()
                .collect::<Vec<_>>()
                .join("\n")
                .trim()
                .to_string()
        };
        (normalized, out_media)
    }

    pub(super) async fn process_reply_text_and_media(
        &self,
        raw_text: String,
        remote_media: Vec<GroupMediaAttachment>,
        provider_id: &ProviderId,
        proxy_url: Option<&reqwest::Url>,
        cookie_header: &str,
    ) -> (String, Vec<GroupMediaAttachment>) {
        self.process_reply_text_and_media_ex(
            raw_text,
            remote_media,
            provider_id,
            proxy_url,
            cookie_header,
            false,
        )
        .await
    }

    /// V1.1.19（第 8 项）：`ignore_blacklist = true` 仅用于用户手动点「从当前网页拉取」时允许重新取回被清理的图片。
    pub(super) async fn process_reply_text_and_media_ex(
        &self,
        raw_text: String,
        mut remote_media: Vec<GroupMediaAttachment>,
        provider_id: &ProviderId,
        proxy_url: Option<&reqwest::Url>,
        cookie_header: &str,
        ignore_blacklist: bool,
    ) -> (String, Vec<GroupMediaAttachment>) {
        // v31.12：先剥离内部 UI 占位标签（如 [[hatch_widget:...]]），避免原始标签泄露进聊天气泡。
        let raw_text = crate::protocol_client::strip_internal_widget_tags(&raw_text);
        let app_data_dir = {
            let locked = self.inner.lock().await;
            locked.app_data_dir.clone()
        };
        #[cfg(desktop)]
        let (clean_text, mut all_media) =
            Self::extract_and_cache_local_markdown_media(&app_data_dir, &raw_text);
        #[cfg(not(desktop))]
        let (clean_text, mut all_media) = (raw_text, Vec::<GroupMediaAttachment>::new());

        for item in crate::protocol_client::extract_markdown_media(&clean_text) {
            if !remote_media.iter().any(|m| m.url == item.url) {
                remote_media.push(item);
            }
        }
        if !remote_media.is_empty() {
            let cached_remote = Self::cache_group_media_attachments_ex(
                &app_data_dir,
                provider_id,
                proxy_url,
                cookie_header,
                remote_media,
                ignore_blacklist,
            )
            .await;
            all_media.extend(cached_remote);
        }
        (clean_text, all_media)
    }

    pub(super) fn decode_data_url_bytes(raw_url: &str) -> Option<(String, Vec<u8>)> {
        use base64::Engine as _;
        let rest = raw_url.trim().strip_prefix("data:")?;
        let (meta, payload) = rest.split_once(',')?;
        if !meta.to_ascii_lowercase().contains(";base64") {
            return None;
        }
        let mime = meta
            .split(';')
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("application/octet-stream")
            .to_string();
        if payload.len() > 70_000_000 {
            return None;
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(payload.trim())
            .ok()?;
        Some((mime, bytes))
    }

    pub(super) fn extract_utf8_text_preview(
        bytes: &[u8],
        mime: Option<&str>,
        name: Option<&str>,
        url: &str,
    ) -> Option<String> {
        if !crate::protocol_client::is_text_previewable(mime, name, url) {
            return None;
        }
        // v39.3：字节嗅探兜底——即使后缀/MIME 伪装成文本，只要含 NUL、非法 UTF-8 或高比例控制字符，
        // 一律不做文本预览（避免把 docx/xlsx/pptx/pdf/zip 等二进制读成乱码塞进附件卡片）。
        if bytes.is_empty() {
            return None;
        }
        let sniff_len = bytes.len().min(4096);
        let scan_start =
            if sniff_len >= 3 && bytes[0] == 0xEF && bytes[1] == 0xBB && bytes[2] == 0xBF {
                3
            } else {
                0
            };
        let mut ctrl_bytes = 0usize;
        for &b in &bytes[scan_start..sniff_len] {
            if b == 0 {
                return None;
            }
            if (b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r')) || b == 0x7F {
                ctrl_bytes += 1;
            }
        }
        let scanned = sniff_len - scan_start;
        if scanned > 0 && ctrl_bytes > 0 && (ctrl_bytes >= 8 || ctrl_bytes * 50 > scanned) {
            return None;
        }
        let slice = if bytes.len() > 32 * 1024 {
            &bytes[..32 * 1024]
        } else {
            bytes
        };
        let max_trim = if bytes.len() > slice.len() {
            3usize.min(slice.len())
        } else {
            0
        };
        let mut decoded: Option<&str> = None;
        for trim in 0..=max_trim {
            if let Ok(s) = std::str::from_utf8(&slice[..slice.len() - trim]) {
                decoded = Some(s);
                break;
            }
        }
        let text = decoded?;
        if text.contains('\u{FFFD}') {
            return None;
        }
        let ctrl_count = text
            .chars()
            .take(512)
            .filter(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
            .count();
        if ctrl_count > 6 {
            return None;
        }
        let clipped: String = text.chars().take(16 * 1024).collect();
        if clipped.trim().is_empty() {
            None
        } else {
            Some(clipped)
        }
    }

    #[cfg(test)]
    pub(super) fn should_send_cookie_for_media_url(
        provider_id: &ProviderId,
        target_url: &str,
    ) -> bool {
        crate::protocol_client::is_provider_first_party_media_url(provider_id, target_url)
    }

    /// v33.2：按上限（文件个数 + 总容量字节）清理缓存目录——保留最近 10 分钟内的文件，防异步读取中断。
    pub(super) fn prune_media_cache_dir(cache_dir: &Path, max_files: usize, max_bytes: u64) {
        let Ok(rd) = std::fs::read_dir(cache_dir) else {
            return;
        };
        let mut entries: Vec<(std::path::PathBuf, u64, std::time::SystemTime)> = Vec::new();
        let mut total_bytes: u64 = 0;
        for ent in rd.flatten() {
            let path = ent.path();
            let Ok(meta) = ent.metadata() else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let len = meta.len();
            let modified = meta.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            total_bytes = total_bytes.saturating_add(len);
            entries.push((path, len, modified));
        }
        if entries.len() <= max_files && total_bytes <= max_bytes {
            return;
        }
        entries.sort_by_key(|(_, _, modified)| *modified);
        let recent_cutoff = std::time::SystemTime::now()
            .checked_sub(std::time::Duration::from_secs(10 * 60))
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        let mut remaining_count = entries.len();
        for (path, len, modified) in entries {
            if remaining_count <= max_files && total_bytes <= max_bytes {
                break;
            }
            if modified > recent_cutoff {
                continue;
            }
            if std::fs::remove_file(&path).is_ok() {
                remaining_count = remaining_count.saturating_sub(1);
                total_bytes = total_bytes.saturating_sub(len);
            }
        }
    }

    /// v33.2：按「协议缓存」当前设置的上限清理缓存目录。
    pub(super) fn prune_media_cache_for(app_data_dir: &Path, cache_dir: &Path) {
        let prefs = Self::read_media_cache_prefs(app_data_dir);
        Self::prune_media_cache_dir(
            cache_dir,
            prefs.max_files as usize,
            (prefs.max_size_mb as u64).saturating_mul(1024 * 1024),
        );
    }

    pub(super) async fn cache_group_media_attachments(
        app_data_dir: &Path,
        provider_id: &ProviderId,
        proxy_url: Option<&Url>,
        cookie_header: &str,
        items: Vec<GroupMediaAttachment>,
    ) -> Vec<GroupMediaAttachment> {
        Self::cache_group_media_attachments_ex(
            app_data_dir,
            provider_id,
            proxy_url,
            cookie_header,
            items,
            false,
        )
        .await
    }

    /// V1.1.19（第 8 项）：媒体清理黑名单命中时（非手动网页拉取）直接丢弃该媒体项，绝不重新下载、也不写回消息媒体列表；
    /// 同时在内容寻址文件名（img-<sha256>.ext）落盘前再次校验黑名单，防换签名 URL 绕过。
    pub(super) async fn cache_group_media_attachments_ex(
        app_data_dir: &Path,
        provider_id: &ProviderId,
        proxy_url: Option<&Url>,
        cookie_header: &str,
        items: Vec<GroupMediaAttachment>,
        ignore_blacklist: bool,
    ) -> Vec<GroupMediaAttachment> {
        if items.is_empty() {
            return items;
        }
        let cache_dir = Self::resolve_media_cache_dir(app_data_dir);
        let _ = std::fs::create_dir_all(&cache_dir);
        let mut out = Vec::with_capacity(items.len().min(10));
        let mut wrote_file = false;

        for mut item in items.into_iter().take(10) {
            if item.local_path.as_ref().is_some_and(|p| !p.is_empty()) {
                out.push(item);
                continue;
            }
            let trimmed_url = item.url.trim().to_string();
            // V1.1.16（第 12 项）：已被用户从「协议缓存」清理掉的媒体（黑名单命中）——后台自动缓存 / 轮询 / 同步一律跳过，
            // 绝不偷偷重新下载回来；只有用户主动点「下载」或「打开大图」或手动「从当前网页拉取」才允许重新拉取。
            // V1.1.19（第 8 项）：命中黑名单时直接丢弃该媒体项（不再保留远端 url 写回消息媒体列表）。
            if !ignore_blacklist
                && crate::cache_guard::media_blacklist_contains(
                    app_data_dir,
                    item.name.as_deref(),
                    Some(&trimmed_url),
                )
            {
                continue;
            }
            let mut fetched_mime = item.mime_type.clone();
            let mut bytes_opt: Option<Vec<u8>> = None;

            if let Some((mime, bytes)) = Self::decode_data_url_bytes(&trimmed_url) {
                fetched_mime = Some(mime);
                if bytes.len() <= 15 * 1024 * 1024 {
                    bytes_opt = Some(bytes);
                }
            } else if let Some(mut response) = if provider_id.is_pickle() {
                crate::protocol_pickle::fetch_pickle_media_any(proxy_url, &trimmed_url, 30).await
            } else {
                crate::protocol_client::fetch_media_response(
                    proxy_url,
                    provider_id,
                    cookie_header,
                    &trimmed_url,
                )
                .await
            } {
                if let Some(content_type) = response
                    .headers()
                    .get(reqwest::header::CONTENT_TYPE)
                    .and_then(|value| value.to_str().ok())
                    .map(|value| value.split(';').next().unwrap_or(value).trim().to_string())
                    .filter(|value| !value.is_empty())
                {
                    fetched_mime = Some(content_type);
                }
                if item.name.is_none() {
                    if let Some(disposition) = response
                        .headers()
                        .get(reqwest::header::CONTENT_DISPOSITION)
                        .and_then(|value| value.to_str().ok())
                    {
                        if let Some(index) = disposition.to_ascii_lowercase().find("filename=") {
                            let name = disposition[index + 9..]
                                .split(';')
                                .next()
                                .unwrap_or("")
                                .trim()
                                .trim_matches(['"', '\''])
                                .trim();
                            if !name.is_empty() {
                                item.name = Some(name.to_string());
                            }
                        }
                    }
                }
                let max_bytes = if item.kind == "image" { 10 } else { 25 } * 1024 * 1024;
                bytes_opt =
                    crate::protocol_client::read_media_bytes(&mut response, max_bytes).await;
            }

            if let Some(bytes) = bytes_opt {
                let refined_kind = crate::protocol_client::classify_media_kind(
                    &trimmed_url,
                    fetched_mime.as_deref(),
                    item.name.as_deref(),
                );
                if item.kind == "file" || refined_kind != "file" {
                    item.kind = refined_kind.to_string();
                }
                let ext = Self::safe_media_cache_ext(
                    fetched_mime.as_deref(),
                    item.name.as_deref(),
                    &trimmed_url,
                );
                // V1.1.18（B6）：图片按内容 SHA-256 去重命名（同一张图换签名 URL 也只存一份）。
                let cache_name_opt = if item.kind == "image"
                    || crate::protocol_client::classify_media_kind(
                        &trimmed_url,
                        fetched_mime.as_deref(),
                        item.name.as_deref(),
                    ) == "image"
                {
                    Self::write_content_addressed_image(&cache_dir, &bytes, ext).map(|(n, _)| n)
                } else {
                    let name = format!("{}.{}", Uuid::new_v4().simple(), ext);
                    if std::fs::write(cache_dir.join(&name), &bytes).is_ok() {
                        Some(name)
                    } else {
                        None
                    }
                };
                if let Some(cache_name) = cache_name_opt {
                    // V1.1.19（第 8 / 9 项）：内容寻址文件名也命中黑名单（同图换了签名 URL 或原名）→ 丢弃该媒体项。
                    if !ignore_blacklist
                        && crate::cache_guard::media_blacklist_contains(
                            app_data_dir,
                            Some(cache_name.as_str()),
                            Some(&trimmed_url),
                        )
                    {
                        let _ = std::fs::remove_file(cache_dir.join(&cache_name));
                        continue;
                    }
                    wrote_file = true;
                    item.local_path = Some(cache_name);
                    item.size_bytes = Some(bytes.len() as u64);
                    item.mime_type = fetched_mime.clone();
                    if item.text_preview.is_none() {
                        item.text_preview = Self::extract_utf8_text_preview(
                            &bytes,
                            fetched_mime.as_deref(),
                            item.name.as_deref(),
                            &trimmed_url,
                        );
                    }
                    // v31.13：已写入 media_cache 的媒体（local_path 已设置）一律不再把 base64 data URL 留在消息/快照里，
                    // 前端按需通过 load_cached_media 读取缓存文件，避免巨量 base64 常驻 ManagerSnapshot 与 WebView 内存。
                    item.url.clear();
                }
            }

            out.push(item);
        }
        if wrote_file {
            Self::prune_media_cache_for(app_data_dir, &cache_dir);
        }
        out
    }

    #[cfg(desktop)]
    pub(super) fn format_cached_attachment_paths(
        app_data_dir: &std::path::Path,
        media: &[GroupMediaAttachment],
        include_cached: bool,
    ) -> Option<String> {
        if media.is_empty() {
            return None;
        }
        let cache_dir = Self::resolve_media_cache_dir(app_data_dir);
        let lines: Vec<String> = media
            .iter()
            .filter_map(|m| {
                let disp_name = m.name.as_deref().unwrap_or("附件");
                let mime = m.mime_type.as_deref().unwrap_or("application/octet-stream");
                if let Some(abs_path) = m
                    .text_preview
                    .as_deref()
                    .and_then(|s| s.strip_prefix("本地大文件路径："))
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    return Some(format!(
                        "- {} ({}, {}, 未经 Base64 上传，请使用本地工具读取) => {}",
                        disp_name, m.kind, mime, abs_path
                    ));
                }
                if !include_cached {
                    return None;
                }
                let local_name = m.local_path.as_deref()?.trim();
                if local_name.is_empty() {
                    return None;
                }
                let abs = cache_dir.join(local_name);
                Some(format!(
                    "- {} ({}, {}) => {}",
                    disp_name,
                    m.kind,
                    mime,
                    abs.display()
                ))
            })
            .collect();
        if lines.is_empty() {
            None
        } else {
            Some(format!("[本地附件文件路径]\n{}", lines.join("\n")))
        }
    }

    pub(super) fn cache_user_upload_attachments(
        app_data_dir: &std::path::Path,
        atts: &[crate::protocol_client::DirectUploadAttachment],
    ) -> Result<Vec<GroupMediaAttachment>, String> {
        use base64::Engine as _;
        let cache_dir = Self::resolve_media_cache_dir(app_data_dir);
        let _ = std::fs::create_dir_all(&cache_dir);
        let mut out = Vec::with_capacity(atts.len());
        for att in atts {
            let raw_mime = att.mime_type.trim();
            let mime_opt = if raw_mime.is_empty() {
                None
            } else {
                Some(raw_mime)
            };
            let kind = crate::protocol_client::classify_media_kind("", mime_opt, Some(&att.name));
            if att.data_base64.trim().is_empty() {
                if let Some(ref abs_path) = att
                    .local_path
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let fallback_ext =
                        Self::safe_media_cache_ext(mime_opt, Some(&att.name), &att.name);
                    let resolved_mime = mime_opt.map(ToString::to_string).unwrap_or_else(|| {
                        Self::mime_from_cache_filename(&format!("file.{fallback_ext}")).to_string()
                    });
                    out.push(GroupMediaAttachment {
                        kind: kind.to_string(),
                        url: String::new(),
                        mime_type: Some(resolved_mime),
                        name: Some(att.name.clone()),
                        local_path: None,
                        text_preview: Some(format!("本地大文件路径：{abs_path}")),
                        size_bytes: Some(att.size as u64),
                        sync_blob_sha256: None,
                    });
                    continue;
                }
            }
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(att.data_base64.trim())
                .map_err(|e| format!("解析上传附件「{}」失败: {e}", att.name))?;
            let ext = Self::safe_media_cache_ext(mime_opt, Some(&att.name), &att.name);
            // V1.1.18（B6）：图片按内容 SHA-256 去重命名。
            let is_img = crate::protocol_client::classify_media_kind("", mime_opt, Some(&att.name))
                == "image";
            let cache_name = if is_img {
                match Self::write_content_addressed_image(&cache_dir, &bytes, ext) {
                    Some((name, _)) => name,
                    None => return Err(format!("缓存上传附件「{}」失败", att.name)),
                }
            } else {
                let name = format!("{}.{}", Uuid::new_v4().simple(), ext);
                let cache_path = cache_dir.join(&name);
                std::fs::write(&cache_path, &bytes)
                    .map_err(|e| format!("缓存上传附件「{}」失败: {e}", att.name))?;
                name
            };
            let text_preview = att
                .extracted_text
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.chars().take(1_500).collect::<String>())
                .or_else(|| {
                    Self::extract_utf8_text_preview(&bytes, mime_opt, Some(&att.name), &att.name)
                })
                .or_else(|| crate::doc_extract::extract_attachment_text(att))
                .map(|s| s.chars().take(1_500).collect::<String>());
            let resolved_mime = mime_opt
                .map(ToString::to_string)
                .unwrap_or_else(|| Self::mime_from_cache_filename(&cache_name).to_string());
            // v31.13：已落盘缓存的图片不再内联 base64 data URL（前端按需 load_cached_media）。
            out.push(GroupMediaAttachment {
                kind: kind.to_string(),
                url: String::new(),
                mime_type: Some(resolved_mime),
                name: Some(att.name.clone()),
                local_path: Some(cache_name),
                text_preview,
                size_bytes: Some(bytes.len() as u64),
                sync_blob_sha256: None,
            });
        }
        if out.iter().any(|m| m.local_path.is_some()) {
            Self::prune_media_cache_for(app_data_dir, &cache_dir);
        }
        Ok(out)
    }

    pub(super) async fn should_attach_user_uploads_for_msg(
        &self,
        group_id: &str,
        msg_id: &str,
        hop_depth: u8,
        has_handoff_attachment: bool,
    ) -> bool {
        if has_handoff_attachment {
            return false;
        }
        if hop_depth == 0 {
            return true;
        }
        if hop_depth == 1 {
            let locked = self.inner.lock().await;
            return locked
                .store
                .group_chats
                .iter()
                .find(|g| g.id == group_id)
                .and_then(|g| g.messages.iter().find(|m| m.id == msg_id))
                .and_then(|m| m.stage_label.as_deref())
                .is_some_and(|lbl| lbl.starts_with("指挥派单 · R1"));
        }
        false
    }

    pub(super) fn load_cached_attachments_from_media(
        app_data_dir: &std::path::Path,
        items: &[GroupMediaAttachment],
    ) -> Vec<(
        crate::protocol_client::DirectUploadAttachment,
        std::path::PathBuf,
    )> {
        use base64::Engine as _;
        if items.is_empty() {
            return Vec::new();
        }
        let cache_dir = Self::resolve_media_cache_dir(app_data_dir);
        let mut out = Vec::new();
        for item in items {
            let Some(ref local_name) = item.local_path else {
                #[cfg(desktop)]
                if let Some(raw_abs) = item
                    .text_preview
                    .as_deref()
                    .and_then(|s| s.strip_prefix("本地大文件路径："))
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let abs_path = std::path::PathBuf::from(raw_abs);
                    if let Ok(meta) = std::fs::metadata(&abs_path) {
                        if meta.is_file() {
                            let name = item
                                .name
                                .clone()
                                .or_else(|| {
                                    abs_path
                                        .file_name()
                                        .map(|s| s.to_string_lossy().to_string())
                                })
                                .unwrap_or_else(|| "file.bin".to_string());
                            let mime_type = item.mime_type.clone().unwrap_or_else(|| {
                                Self::mime_from_cache_filename(&name).to_string()
                            });
                            out.push((
                                crate::protocol_client::DirectUploadAttachment {
                                    name,
                                    mime_type,
                                    size: meta.len() as usize,
                                    data_base64: String::new(),
                                    local_path: Some(raw_abs.to_string()),
                                    extracted_text: None,
                                },
                                abs_path,
                            ));
                        }
                    }
                }
                continue;
            };
            if Self::validate_media_cache_filename(local_name).is_err() {
                continue;
            }
            let path = cache_dir.join(local_name);
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            if bytes.len() > 50 * 1024 * 1024 {
                continue;
            }
            let name = item.name.clone().unwrap_or_else(|| local_name.clone());
            let mime_type = item
                .mime_type
                .clone()
                .unwrap_or_else(|| Self::mime_from_cache_filename(local_name).to_string());
            out.push((
                crate::protocol_client::DirectUploadAttachment {
                    name,
                    mime_type,
                    size: bytes.len(),
                    data_base64: base64::engine::general_purpose::STANDARD.encode(&bytes),
                    local_path: Some(path.to_string_lossy().to_string()),
                    extracted_text: item
                        .text_preview
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty() && !s.starts_with("本地大文件路径："))
                        .map(ToString::to_string),
                },
                path,
            ));
        }
        out
    }

    pub(super) async fn load_user_turn_attachments(
        &self,
        group_id: &str,
        user_msg_id: &str,
    ) -> Vec<(
        crate::protocol_client::DirectUploadAttachment,
        std::path::PathBuf,
    )> {
        let (app_data_dir, items) = {
            let locked = self.inner.lock().await;
            let Some(grp) = locked.store.group_chats.iter().find(|g| g.id == group_id) else {
                return Vec::new();
            };
            let Some(um) = grp
                .messages
                .iter()
                .find(|m| m.id == user_msg_id && m.role == "user")
            else {
                return Vec::new();
            };
            (locked.app_data_dir.clone(), um.media.clone())
        };
        Self::load_cached_attachments_from_media(&app_data_dir, &items)
    }

    pub(super) fn validate_media_cache_filename(raw: &str) -> Result<&str, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.contains('/')
            || trimmed.contains('\\')
            || trimmed.contains("..")
            || trimmed.starts_with('.')
        {
            return Err("无效的缓存文件名".to_string());
        }
        Ok(trimmed)
    }

    pub(super) async fn ensure_media_cache_file_local(
        &self,
        app: &AppHandle,
        safe_name: &str,
    ) -> Result<PathBuf, String> {
        let (app_data_dir, blob_sha_opt, sh_cfg) = {
            let locked = self.inner.lock().await;
            // V1.1.16（第 12 项）：黑名单里的缓存文件（用户主动清理过）——云同步后台补回时一律跳过
            if crate::cache_guard::media_blacklist_contains(
                &locked.app_data_dir,
                Some(safe_name),
                None,
            ) {
                return Err("缓存媒体文件已按用户清理（黑名单，不自动补回）".to_string());
            }
            let path = Self::resolve_media_cache_dir(&locked.app_data_dir).join(safe_name);
            if path.exists() {
                return Ok(path);
            }
            let find_sha = |msgs: &[GroupChatMessage]| -> Option<String> {
                msgs.iter().find_map(|msg| {
                    msg.media.iter().find_map(|m| {
                        if m.local_path.as_deref().map(str::trim) == Some(safe_name) {
                            m.sync_blob_sha256.clone()
                        } else {
                            None
                        }
                    })
                })
            };
            let sha = locked
                .store
                .group_chats
                .iter()
                .find_map(|g| find_sha(&g.messages))
                .or_else(|| {
                    locked.store.cue_direct_chats.iter().find_map(|dc| {
                        find_sha(&dc.messages).or_else(|| {
                            dc.archived_topics
                                .iter()
                                .find_map(|t| find_sha(&t.messages))
                        })
                    })
                })
                .or_else(|| locked.storage.find_sync_blob_sha256(safe_name));
            (
                locked.app_data_dir.clone(),
                sha,
                locked.store.settings.webdav.clone(),
            )
        };

        let path = Self::resolve_media_cache_dir(&app_data_dir).join(safe_name);
        let Some(sha256) = blob_sha_opt else {
            return Err("缓存媒体文件不存在".to_string());
        };
        if sh_cfg.provider != CloudSyncProvider::SelfHosted
            || sh_cfg.url.trim().is_empty()
            || sh_cfg.auth_token.trim().is_empty()
            || sh_cfg.sync_passphrase.trim().chars().count() < 4
        {
            return Err("缓存媒体文件不存在".to_string());
        }

        let bytes = crate::self_hosted_sync::download_encrypted_blob(
            app,
            &sh_cfg.url,
            &sh_cfg.auth_token,
            &sh_cfg.sync_passphrase,
            &sha256,
        )
        .await?;
        let cache_dir = Self::resolve_media_cache_dir(&app_data_dir);
        std::fs::create_dir_all(&cache_dir).map_err(|e| format!("创建媒体缓存目录失败: {e}"))?;
        let tmp_path = cache_dir.join(format!("{safe_name}.dl-{}", Uuid::new_v4().simple()));
        std::fs::write(&tmp_path, &bytes).map_err(|e| format!("写入下载媒体失败: {e}"))?;
        if std::fs::rename(&tmp_path, &path).is_err() {
            let _ = std::fs::copy(&tmp_path, &path);
            let _ = std::fs::remove_file(&tmp_path);
        }
        Self::prune_media_cache_for(&app_data_dir, &cache_dir);
        Ok(path)
    }

    pub async fn load_cached_media(
        &self,
        app: &AppHandle,
        cache_file: String,
    ) -> Result<CachedMediaPayload, String> {
        self.load_cached_media_with_limit(app, cache_file, None)
            .await
    }

    /// v35：带自定义体积上限的缓存读取——协议缓存面板「直接预览」用更大上限（如 64MB）内嵌音频 / 视频。
    pub async fn load_cached_media_with_limit(
        &self,
        app: &AppHandle,
        cache_file: String,
        max_bytes: Option<u64>,
    ) -> Result<CachedMediaPayload, String> {
        use base64::Engine as _;
        let safe_name = Self::validate_media_cache_filename(&cache_file)?.to_string();
        let path = self.ensure_media_cache_file_local(app, &safe_name).await?;
        let meta = std::fs::metadata(&path).map_err(|_| "缓存媒体文件不存在".to_string())?;
        let limit = max_bytes
            .unwrap_or(26 * 1024 * 1024)
            .clamp(1, 200 * 1024 * 1024);
        if meta.len() > limit {
            return Err("缓存文件体积过大，请使用保存功能到本地查看".to_string());
        }
        let bytes = std::fs::read(&path).map_err(|e| format!("读取缓存媒体失败: {e}"))?;
        let mime_type = Self::mime_from_cache_filename(&safe_name).to_string();
        let text_content = Self::extract_utf8_text_preview(
            &bytes,
            Some(mime_type.as_str()),
            Some(safe_name.as_str()),
            &safe_name,
        )
        .or_else(|| {
            let tmp_att = crate::protocol_client::DirectUploadAttachment {
                name: safe_name.clone(),
                mime_type: mime_type.clone(),
                data_base64: String::new(),
                size: bytes.len(),
                local_path: Some(path.to_string_lossy().into_owned()),
                extracted_text: None,
            };
            crate::doc_extract::extract_attachment_text(&tmp_att)
        });
        Ok(CachedMediaPayload {
            filename: safe_name,
            mime_type,
            size_bytes: bytes.len() as u64,
            data_base64: base64::engine::general_purpose::STANDARD.encode(&bytes),
            text_content,
        })
    }

    pub async fn save_cached_media_to_downloads(
        &self,
        app: &AppHandle,
        cache_file: String,
        suggested_name: Option<String>,
    ) -> Result<String, String> {
        let safe_cache = Self::validate_media_cache_filename(&cache_file)?;
        let src_path = self.ensure_media_cache_file_local(app, safe_cache).await?;
        let ext = safe_cache
            .rsplit_once('.')
            .map(|(_, ext)| ext)
            .unwrap_or("bin");
        let desired_name = suggested_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .unwrap_or(safe_cache);
        let mut filename = Self::sanitize_download_filename(desired_name);
        if !filename.contains('.') {
            filename.push('.');
            filename.push_str(ext);
        }

        #[cfg(mobile)]
        {
            let mime_type = Self::mime_from_cache_filename(safe_cache);
            Self::save_mobile_download(app, src_path, &filename, mime_type).await
        }

        #[cfg(desktop)]
        {
            let directory = self
                .configured_download_directory()
                .or_else(|| app.path().download_dir().ok().filter(|path| path.is_dir()))
                .or_else(|| app.path().desktop_dir().ok())
                .or_else(|| app.path().app_data_dir().ok())
                .ok_or_else(|| "无法获取下载目录".to_string())?;
            let dest = tauri::async_runtime::spawn_blocking(move || {
                Self::copy_download_file(&src_path, &directory, &filename)
            })
            .await
            .map_err(|err| err.to_string())?
            .map_err(|err| format!("保存文件失败: {err}"))?;
            let _ = platform::reveal_path_in_file_manager(&dest);
            Ok(dest.to_string_lossy().into_owned())
        }
    }

    /// v31.16：媒体/文件卡片的统一「下载」后端——当消息里没有本地缓存（localPath）但有可用 URL 时，
    /// 由后端带着所属账号的 Cookie / 代理真正拉取文件并直接写入电脑下载目录（不只是新开浏览器标签页）。
    pub async fn download_media_url_to_downloads(
        &self,
        app: &AppHandle,
        url: String,
        suggested_name: Option<String>,
        provider_id: Option<String>,
        account_uuid: Option<String>,
    ) -> Result<String, String> {
        let raw_url = url.trim().to_string();
        if raw_url.is_empty() {
            return Err("缺少下载地址".to_string());
        }
        let requested_pid = provider_id
            .as_deref()
            .and_then(ProviderId::parse)
            .filter(|p| !p.is_external());
        let mut proxy_url: Option<Url> = None;
        let mut cookie_header = String::new();
        let mut fetch_pid: Option<ProviderId> = requested_pid.clone();
        let mut account_key: Option<AccountKey> = None;
        {
            let locked = self.inner.lock().await;
            let lookup = |pid: &ProviderId| -> Option<AccountRecord> {
                let by_uuid = account_uuid.as_deref().and_then(|u| {
                    locked
                        .store
                        .accounts
                        .iter()
                        .find(|a| &a.provider_id == pid && a.uuid == u)
                        .cloned()
                });
                by_uuid.or_else(|| {
                    locked
                        .store
                        .accounts
                        .iter()
                        .find(|a| &a.provider_id == pid && a.auth_state == AuthState::Authenticated)
                        .cloned()
                })
            };
            if let Some(pid) = requested_pid.clone() {
                if let Some(acc) = lookup(&pid) {
                    proxy_url = Self::resolve_account_effective_proxy(&locked.store, &acc)
                        .ok()
                        .flatten();
                    if acc.auth_state == AuthState::Authenticated {
                        account_key = Some(AccountKey {
                            provider_id: pid,
                            uuid: acc.uuid.clone(),
                        });
                    }
                }
            } else {
                // 没指定账号时，按 URL 域名匹配平台（Cue / Hark / Muse / 小豆 / Dot / Gemini），取该平台已登录账号。
                for pid in [
                    ProviderId::cue(),
                    ProviderId::hark(),
                    ProviderId::muse(),
                    ProviderId::xiaodou(),
                    ProviderId::dot(),
                    ProviderId::gemini(),
                    ProviderId::pickle(),
                ] {
                    if crate::protocol_client::is_provider_first_party_media_url(&pid, &raw_url) {
                        fetch_pid = Some(pid.clone());
                        if let Some(acc) = lookup(&pid) {
                            proxy_url = Self::resolve_account_effective_proxy(&locked.store, &acc)
                                .ok()
                                .flatten();
                            if acc.auth_state == AuthState::Authenticated {
                                account_key = Some(AccountKey {
                                    provider_id: pid,
                                    uuid: acc.uuid.clone(),
                                });
                            }
                        }
                        break;
                    }
                }
            }
        }
        if let Some(key) = account_key.as_ref() {
            cookie_header = self
                .read_protocol_cookie_header_for_key(app, key)
                .await
                .unwrap_or_default();
        }

        let mut mime: Option<String> = None;
        let mut filename_hint = suggested_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let bytes: Vec<u8>;
        if let Some((data_mime, data_bytes)) = Self::decode_data_url_bytes(&raw_url) {
            mime = Some(data_mime);
            bytes = data_bytes;
        } else {
            let parsed = Url::parse(&raw_url).map_err(|_| "下载地址无效".to_string())?;
            if !matches!(parsed.scheme(), "http" | "https") {
                return Err("不支持的下载地址".to_string());
            }
            let media_pid = fetch_pid.unwrap_or_else(ProviderId::cue);
            let Some(mut response) = crate::protocol_client::fetch_media_response(
                proxy_url.as_ref(),
                &media_pid,
                &cookie_header,
                &raw_url,
            )
            .await
            else {
                return Err("下载失败：无法访问该地址（链接可能已过期或需要重新登录）".to_string());
            };
            if let Some(ct) = response
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .map(|v| v.split(';').next().unwrap_or(v).trim().to_string())
                .filter(|v| !v.is_empty())
            {
                mime = Some(ct);
            }
            if filename_hint.is_none() {
                if let Some(cd) = response
                    .headers()
                    .get(reqwest::header::CONTENT_DISPOSITION)
                    .and_then(|v| v.to_str().ok())
                {
                    if let Some(index) = cd.to_ascii_lowercase().find("filename=") {
                        let name = cd[index + 9..]
                            .split(';')
                            .next()
                            .unwrap_or("")
                            .trim()
                            .trim_matches(['"', '\''])
                            .trim();
                        if !name.is_empty() {
                            filename_hint = Some(name.to_string());
                        }
                    }
                }
            }
            let max_bytes = 200 * 1024 * 1024;
            bytes = crate::protocol_client::read_media_bytes(&mut response, max_bytes)
                .await
                .ok_or_else(|| "下载失败：文件过大或读取失败".to_string())?;
        }

        let url_path_name = Url::parse(&raw_url).ok().and_then(|u| {
            u.path_segments()
                .and_then(|mut s| s.next_back())
                .map(str::to_string)
        });
        let base_name = filename_hint
            .or(url_path_name.filter(|s| s.contains('.')))
            .unwrap_or_else(|| "附件".to_string());
        let ext = Self::safe_media_cache_ext(mime.as_deref(), Some(base_name.as_str()), &raw_url);
        let mut filename = Self::sanitize_download_filename(&base_name);
        if !filename.contains('.') && !ext.is_empty() {
            filename.push('.');
            filename.push_str(ext);
        }

        #[cfg(mobile)]
        {
            let mime_type = mime
                .clone()
                .unwrap_or_else(|| Self::mime_from_cache_filename(&filename).to_string());
            Self::save_mobile_export(app, &filename, &bytes, &mime_type).await
        }

        #[cfg(desktop)]
        {
            let directory = self
                .configured_download_directory()
                .or_else(|| app.path().download_dir().ok().filter(|path| path.is_dir()))
                .or_else(|| app.path().desktop_dir().ok())
                .or_else(|| app.path().app_data_dir().ok())
                .ok_or_else(|| "无法获取下载目录".to_string())?;
            let dest = tauri::async_runtime::spawn_blocking(move || {
                Self::write_download_file(&directory, &filename, |output| {
                    use std::io::Write;
                    output.write_all(&bytes)
                })
            })
            .await
            .map_err(|err| err.to_string())?
            .map_err(|err| format!("保存文件失败: {err}"))?;
            let _ = platform::reveal_path_in_file_manager(&dest);
            Ok(dest.to_string_lossy().into_owned())
        }
    }

    #[cfg(mobile)]
    pub(super) async fn save_mobile_export(
        app: &AppHandle,
        filename: &str,
        content: &[u8],
        mime_type: &str,
    ) -> Result<String, String> {
        let directory = app
            .path()
            .app_cache_dir()
            .map_err(|err| err.to_string())?
            .join("download_staging");
        std::fs::create_dir_all(&directory)
            .map_err(|err| format!("无法创建临时下载目录: {err}"))?;
        let source = directory.join(Uuid::new_v4().to_string());
        let result = match std::fs::write(&source, content) {
            Ok(()) => Self::save_mobile_download(app, source.clone(), filename, mime_type).await,
            Err(err) => Err(format!("保存文件失败: {err}")),
        };
        let _ = std::fs::remove_file(source);
        result
    }

    #[cfg(mobile)]
    pub(super) async fn save_mobile_download(
        app: &AppHandle,
        source: PathBuf,
        filename: &str,
        mime_type: &str,
    ) -> Result<String, String> {
        platform::mobile::save_download(app, &source, filename, mime_type).await
    }

    #[cfg(desktop)]
    pub(super) fn copy_download_file(
        source: &Path,
        directory: &Path,
        filename: &str,
    ) -> std::io::Result<PathBuf> {
        let mut input = std::fs::File::open(source)?;
        Self::write_download_file(directory, filename, |output| {
            std::io::copy(&mut input, output).map(|_| ())
        })
    }

    #[cfg(desktop)]
    pub(super) fn write_download_file(
        directory: &Path,
        filename: &str,
        write_contents: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
    ) -> std::io::Result<PathBuf> {
        std::fs::create_dir_all(directory)?;
        let stem = Path::new(filename)
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or(filename);
        let suffix = Path::new(filename)
            .extension()
            .and_then(|ext| ext.to_str())
            .map_or(String::new(), |ext| format!(".{ext}"));
        let mut counter = 0;
        loop {
            let destination = if counter == 0 {
                directory.join(filename)
            } else {
                directory.join(format!("{stem} ({counter}){suffix}"))
            };
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&destination)
            {
                Ok(mut output) => {
                    if let Err(err) = write_contents(&mut output) {
                        drop(output);
                        let _ = std::fs::remove_file(&destination);
                        return Err(err);
                    }
                    return Ok(destination);
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => counter += 1,
                Err(err) => return Err(err),
            }
        }
    }

    pub(super) fn cancel_dot_watcher(&self, key: &str) {
        if let Ok(mut map) = self.dot_followup_watchers.lock() {
            if let Some((_, tx)) = map.remove(key) {
                let _ = tx.send(true);
            }
        }
    }

    pub(super) fn cancel_group_dot_watchers_for_group(&self, group_id: &str) {
        if let Ok(mut map) = self.dot_followup_watchers.lock() {
            let keys_to_remove: Vec<String> = map
                .iter()
                .filter_map(|(k, (scope, _))| {
                    if scope == group_id {
                        Some(k.clone())
                    } else {
                        None
                    }
                })
                .collect();
            for k in keys_to_remove {
                if let Some((_, tx)) = map.remove(&k) {
                    let _ = tx.send(true);
                }
            }
        }
    }

    pub(super) fn cancel_dot_watchers_for_account(&self, uuid: &str) {
        if let Ok(mut map) = self.dot_followup_watchers.lock() {
            let suffix = format!(":{uuid}");
            let direct_key = format!("direct:{uuid}");
            let keys_to_remove: Vec<String> = map
                .iter()
                .filter_map(|(k, _)| {
                    if k == &direct_key || k.ends_with(&suffix) {
                        Some(k.clone())
                    } else {
                        None
                    }
                })
                .collect();
            for k in keys_to_remove {
                if let Some((_, tx)) = map.remove(&k) {
                    let _ = tx.send(true);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn spawn_direct_dot_followup_watcher(
        self: &Arc<Self>,
        app: &AppHandle,
        key: AccountKey,
        initial_msg_id: String,
        dot_profile_dir: PathBuf,
        proxy_url: Option<Url>,
        cookie_header: String,
        timezone: Option<String>,
        orig_content: String,
        meta: crate::protocol_dot::DotFollowupMeta,
    ) {
        let watcher_key = format!("direct:{}", key.uuid);
        let (cancel_tx, mut cancel_rx) = tokio::sync::watch::channel(false);
        if let Ok(mut map) = self.dot_followup_watchers.lock() {
            if let Some((_, old_tx)) = map.insert(
                watcher_key.clone(),
                (watcher_key.clone(), cancel_tx.clone()),
            ) {
                let _ = old_tx.send(true);
            }
        }

        let mgr = Arc::clone(self);
        let app_h = app.clone();
        tauri::async_runtime::spawn(async move {
            let hard_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(600);
            let mut idle_deadline = (tokio::time::Instant::now()
                + std::time::Duration::from_secs(180))
            .min(hard_deadline);
            let initial_id_set: HashSet<String> = meta.initial_remote_ids.iter().cloned().collect();
            let single_initial = meta.initial_remote_ids.len() == 1;

            let mut seen_texts: HashMap<String, String> = HashMap::new();
            let mut desktop_handled_ids: HashSet<String> = HashSet::new();
            let mut note_handled_ids: HashSet<String> = HashSet::new();
            let mut deferred_action_msgs: Vec<(String, String)> = Vec::new();

            loop {
                if *cancel_rx.borrow() {
                    break;
                }
                let now = tokio::time::Instant::now();
                if now >= hard_deadline || now >= idle_deadline {
                    break;
                }
                // v34：Dot 跟随轮询间隔由固定 2500ms 改为带随机浮动的 1950–3050ms
                let sleep_until = (now
                    + std::time::Duration::from_millis(crate::protocol_client::jitter_around_ms(
                        2500, 550,
                    )))
                .min(idle_deadline)
                .min(hard_deadline);
                tokio::select! {
                  _ = tokio::time::sleep_until(sleep_until) => {}
                  _ = cancel_rx.changed() => {
                    if *cancel_rx.borrow() {
                      break;
                    }
                  }
                }
                if *cancel_rx.borrow() {
                    break;
                }

                let snap = match crate::protocol_dot::poll_room_dot_messages(
                    &dot_profile_dir,
                    proxy_url.as_ref(),
                    &cookie_header,
                    &meta,
                    false,
                )
                .await
                {
                    crate::protocol_client::ProtocolOutcome::Ok(s) => s,
                    crate::protocol_client::ProtocolOutcome::NeedsAuth(_) => break,
                    _ => continue,
                };

                if snap.in_progress {
                    idle_deadline = (tokio::time::Instant::now()
                        + std::time::Duration::from_secs(180))
                    .min(hard_deadline);
                }

                let mut any_new_or_grown = false;
                let mut should_stop = false;
                let mut emitted_snap: Option<ManagerSnapshot> = None;
                let mut push_events: Vec<(String, crate::self_hosted_sync::SyncEventPayload)> =
                    Vec::new();
                let mut notify_info: Option<(String, String)> = None;
                let mut updated_action_msgs: Vec<(String, String)> = Vec::new();

                let processed = {
                    let mut out = Vec::with_capacity(snap.messages.len());
                    for m in snap.messages {
                        if seen_texts.get(&m.id).is_some_and(|prev| prev == &m.text) {
                            continue;
                        }
                        let raw_text = m.text.clone();
                        let (clean_text, _) = mgr
                            .process_reply_text_and_media(
                                m.text,
                                Vec::new(),
                                &key.provider_id,
                                proxy_url.as_ref(),
                                &cookie_header,
                            )
                            .await;
                        seen_texts.insert(m.id.clone(), raw_text);
                        if !clean_text.trim().is_empty() {
                            out.push((m.id, clean_text, m.created_at_ms));
                        }
                    }
                    out
                };

                if !processed.is_empty() {
                    let mut locked = mgr.inner.lock().await;
                    let app_data_dir = locked.app_data_dir.clone();
                    let webdav_cfg = locked.store.settings.webdav.clone();
                    let alias = Self::resolve_member_alias_locked(&locked, &key)
                        .unwrap_or_else(|| "Dot".to_string());
                    if let Some(chat) = locked.store.cue_direct_chats.iter_mut().find(|c| {
                        c.provider_id.as_ref().unwrap_or(&ProviderId::cue()) == &key.provider_id
                            && c.account_uuid == key.uuid
                    }) {
                        if !chat.messages.iter().any(|lm| lm.id == initial_msg_id) {
                            should_stop = true;
                        } else {
                            let mut mutated = false;
                            let mut sync_meta: Option<String> = chat.thread_url.clone();
                            for (rid, clean_text, created_ms) in processed {
                                let is_init = initial_id_set.contains(&rid);
                                if is_init && !single_initial {
                                    continue;
                                }
                                if let Some(existing) = chat
                                    .messages
                                    .iter_mut()
                                    .find(|lm| lm.remote_id.as_deref() == Some(rid.as_str()))
                                {
                                    if clean_text.trim().chars().count()
                                        > existing.content.trim().chars().count()
                                    {
                                        existing.content = clean_text.clone();
                                        mutated = true;
                                        any_new_or_grown = true;
                                        updated_action_msgs
                                            .push((existing.id.clone(), clean_text.clone()));
                                        push_events.push((
                      existing.id.clone(),
                      crate::self_hosted_sync::SyncEventPayload::DirectMessageUpsert {
                        provider_id: key.provider_id.clone(),
                        account_uuid: key.uuid.clone(),
                        thread_url: sync_meta.clone(),
                        message: Self::sanitize_sync_message_for_event(existing),
                      },
                    ));
                                    }
                                    continue;
                                }
                                if is_init {
                                    continue;
                                }
                                let msg_id = format!("dot-{rid}");
                                if chat.messages.iter().any(|lm| lm.id == msg_id) {
                                    continue;
                                }
                                // v39.7.5：因果保护——后续追加的回复时间戳必须晚于会话里最后一条消息（尤其用户提问）。
                                let last_ts = chat
                                    .messages
                                    .iter()
                                    .map(|m| m.created_at_ms)
                                    .max()
                                    .unwrap_or(0);
                                let created_at_ms = created_ms.max(last_ts.saturating_add(1));
                                let new_msg = GroupChatMessage {
                                    id: msg_id.clone(),
                                    role: "assistant".to_string(),
                                    sender: Some(key.clone()),
                                    sender_name: alias.clone(),
                                    content: clean_text.clone(),
                                    created_at_ms,
                                    status: GroupReplyStatus::Done,
                                    targets: Vec::new(),
                                    error: None,
                                    stage_label: None,
                                    hop_depth: 0,
                                    auto_routed_channel: None,
                                    media: Vec::new(),
                                    pending_approval: None,
                                    remote_id: Some(rid),
                                    note_actions: Vec::new(),
                                    reply_to_id: None,
                                    task: None,
                                };
                                updated_action_msgs.push((msg_id.clone(), clean_text.clone()));
                                if notify_info.is_none() {
                                    let preview = Self::format_notification_preview(
                                        &clean_text,
                                        false,
                                        mgr.ui_english.load(Ordering::Relaxed),
                                    );
                                    notify_info = Some((format!("Dot · {alias}"), preview));
                                }
                                push_events.push((
                  msg_id,
                  crate::self_hosted_sync::SyncEventPayload::DirectMessageUpsert {
                    provider_id: key.provider_id.clone(),
                    account_uuid: key.uuid.clone(),
                    thread_url: sync_meta.take(),
                    message: Self::sanitize_sync_message_for_event(&new_msg),
                  },
                ));
                                chat.messages.push(new_msg);
                                mutated = true;
                                any_new_or_grown = true;
                            }
                            if mutated {
                                if locked.persist().is_ok() {
                                    mgr.mark_store_dirty();
                                    for (mid, payload) in push_events {
                                        Self::spawn_self_hosted_event_push_with_media(
                                            &app_h,
                                            &webdav_cfg,
                                            &mgr.self_hosted_rt,
                                            Some(app_data_dir.clone()),
                                            "direct_message_upsert",
                                            format!(
                                                "{}:{}:{}",
                                                key.provider_id.as_str(),
                                                key.uuid,
                                                mid
                                            ),
                                            payload,
                                        );
                                    }
                                    emitted_snap = Some(Self::snapshot_from_locked(&locked));
                                }
                            }
                        }
                    } else {
                        should_stop = true;
                    }
                }

                if any_new_or_grown {
                    idle_deadline = (tokio::time::Instant::now()
                        + std::time::Duration::from_secs(180))
                    .min(hard_deadline);
                }
                if let Some(snap_out) = emitted_snap {
                    mgr.emit_snapshot(&app_h, &snap_out);
                }
                if let Some((title, body)) = notify_info {
                    mgr.notify_ai_reply(
                        &app_h,
                        "direct",
                        title,
                        body,
                        Some(key.provider_id.as_str().to_string()),
                        Some(key.uuid.clone()),
                        None,
                    )
                    .await;
                }
                for (mid, txt) in updated_action_msgs {
                    if let Some(pos) = deferred_action_msgs.iter().position(|(id, _)| id == &mid) {
                        deferred_action_msgs[pos].1 = txt;
                    } else {
                        deferred_action_msgs.push((mid, txt));
                    }
                }
                if !deferred_action_msgs.is_empty() {
                    let mut remaining = Vec::new();
                    let batch = std::mem::take(&mut deferred_action_msgs);
                    for (mid, txt) in batch {
                        let fence_count = txt.matches("```").count();
                        let has_closed_fence = fence_count >= 2 && fence_count % 2 == 0;
                        if snap.in_progress && !has_closed_fence {
                            remaining.push((mid, txt));
                            continue;
                        }
                        let has_desktop_actions = !desktop_handled_ids.contains(&mid)
                            && !crate::desktop_tools::parse_desktop_action_blocks(&txt).is_empty();
                        if !note_handled_ids.contains(&mid)
                            && !crate::note_agent::parse_note_actions(&txt).is_empty()
                        {
                            note_handled_ids.insert(mid.clone());
                            mgr.handle_direct_reply_note_actions(
                                &app_h,
                                &key,
                                &proxy_url,
                                &timezone,
                                &None,
                                &orig_content,
                                &mid,
                                &txt,
                                !has_desktop_actions,
                            )
                            .await;
                        }
                        if has_desktop_actions {
                            desktop_handled_ids.insert(mid.clone());
                            mgr.handle_direct_reply_desktop_actions(
                                &app_h,
                                &key,
                                &proxy_url,
                                &timezone,
                                &orig_content,
                                &mid,
                                &txt,
                            )
                            .await;
                            should_stop = true;
                            break;
                        }
                    }
                    if !should_stop {
                        deferred_action_msgs = remaining;
                    }
                }
                if should_stop {
                    break;
                }
            }

            if let Ok(mut map) = mgr.dot_followup_watchers.lock() {
                if let Some((_, cur_tx)) = map.get(&watcher_key) {
                    if cur_tx.same_channel(&cancel_tx) {
                        map.remove(&watcher_key);
                    }
                }
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn spawn_group_dot_followup_watcher(
        self: &Arc<Self>,
        app: &AppHandle,
        group_id: String,
        member_key: AccountKey,
        account_uuid: String,
        initial_msg_id: String,
        user_msg_id: String,
        raw_user_content: String,
        dot_profile_dir: PathBuf,
        proxy_url: Option<Url>,
        cookie_header: String,
        hop_depth: u8,
        meta: crate::protocol_dot::DotFollowupMeta,
    ) {
        let watcher_key = format!("group:{group_id}:{initial_msg_id}:{account_uuid}");
        let (cancel_tx, mut cancel_rx) = tokio::sync::watch::channel(false);
        if let Ok(mut map) = self.dot_followup_watchers.lock() {
            if let Some((_, old_tx)) =
                map.insert(watcher_key.clone(), (group_id.clone(), cancel_tx.clone()))
            {
                let _ = old_tx.send(true);
            }
        }

        let mgr = Arc::clone(self);
        let app_h = app.clone();
        tauri::async_runtime::spawn(async move {
            let hard_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(600);
            let mut idle_deadline = (tokio::time::Instant::now()
                + std::time::Duration::from_secs(180))
            .min(hard_deadline);
            let initial_id_set: HashSet<String> = meta.initial_remote_ids.iter().cloned().collect();
            let single_initial = meta.initial_remote_ids.len() == 1;

            let mut seen_texts: HashMap<String, String> = HashMap::new();
            let mut desktop_handled_ids: HashSet<String> = HashSet::new();
            let mut deferred_action_msgs: Vec<(String, String)> = Vec::new();

            loop {
                if *cancel_rx.borrow() {
                    break;
                }
                let now = tokio::time::Instant::now();
                if now >= hard_deadline || now >= idle_deadline {
                    break;
                }
                // v34：Dot 跟随轮询间隔由固定 2500ms 改为带随机浮动的 1950–3050ms
                let sleep_until = (now
                    + std::time::Duration::from_millis(crate::protocol_client::jitter_around_ms(
                        2500, 550,
                    )))
                .min(idle_deadline)
                .min(hard_deadline);
                tokio::select! {
                  _ = tokio::time::sleep_until(sleep_until) => {}
                  _ = cancel_rx.changed() => {
                    if *cancel_rx.borrow() {
                      break;
                    }
                  }
                }
                if *cancel_rx.borrow() {
                    break;
                }

                let snap = match crate::protocol_dot::poll_room_dot_messages(
                    &dot_profile_dir,
                    proxy_url.as_ref(),
                    &cookie_header,
                    &meta,
                    true,
                )
                .await
                {
                    crate::protocol_client::ProtocolOutcome::Ok(s) => s,
                    crate::protocol_client::ProtocolOutcome::NeedsAuth(_) => break,
                    _ => continue,
                };
                if *cancel_rx.borrow() {
                    break;
                }

                if snap.in_progress {
                    idle_deadline = (tokio::time::Instant::now()
                        + std::time::Duration::from_secs(180))
                    .min(hard_deadline);
                }

                let mut any_new_or_grown = false;
                let mut should_stop = false;
                let mut emitted_snap: Option<ManagerSnapshot> = None;
                let mut push_events: Vec<(String, crate::self_hosted_sync::SyncEventPayload)> =
                    Vec::new();
                let mut updated_action_msgs: Vec<(String, String)> = Vec::new();

                let processed = {
                    let mut out = Vec::with_capacity(snap.messages.len());
                    for m in snap.messages {
                        let media_urls = m
                            .media
                            .iter()
                            .map(|x| x.url.as_str())
                            .collect::<Vec<_>>()
                            .join(",");
                        let sig = format!("{}|m:{}", m.text, media_urls);
                        if seen_texts.get(&m.id).is_some_and(|prev| prev == &sig) {
                            continue;
                        }
                        let raw_media_empty = m.media.is_empty();
                        let (clean_text, cached_media) = mgr
                            .process_reply_text_and_media(
                                m.text,
                                m.media,
                                &member_key.provider_id,
                                proxy_url.as_ref(),
                                &cookie_header,
                            )
                            .await;
                        if raw_media_empty || !cached_media.is_empty() {
                            seen_texts.insert(m.id.clone(), sig);
                        }
                        if !clean_text.trim().is_empty() || !cached_media.is_empty() {
                            out.push((m.id, clean_text, cached_media, m.created_at_ms));
                        }
                    }
                    out
                };

                if !processed.is_empty() {
                    let mut locked = mgr.inner.lock().await;
                    let app_data_dir = locked.app_data_dir.clone();
                    let webdav_cfg = locked.store.settings.webdav.clone();
                    let alias = Self::resolve_member_alias_locked(&locked, &member_key)
                        .unwrap_or_else(|| member_key.uuid.chars().take(6).collect());
                    if let Some(g) = locked
                        .store
                        .group_chats
                        .iter_mut()
                        .find(|g| g.id == group_id)
                    {
                        if !g.messages.iter().any(|gm| gm.id == initial_msg_id) {
                            should_stop = true;
                        } else {
                            let mut mutated = false;
                            for (rid, clean_text, cached_media, created_ms) in processed {
                                let is_init = initial_id_set.contains(&rid);
                                let target_idx = g
                                    .messages
                                    .iter()
                                    .position(|gm| {
                                        gm.remote_id.as_deref() == Some(rid.as_str())
                                            && (gm.id == initial_msg_id
                                                || gm.reply_to_id.as_deref()
                                                    == Some(initial_msg_id.as_str()))
                                    })
                                    .or_else(|| {
                                        if is_init && !single_initial {
                                            g.messages.iter().position(|gm| gm.id == initial_msg_id)
                                        } else {
                                            None
                                        }
                                    });
                                if let Some(idx) = target_idx {
                                    let existing = &mut g.messages[idx];
                                    let trimmed_clean = clean_text.trim();
                                    let text_grew = !trimmed_clean.is_empty()
                                        && !existing.content.contains(trimmed_clean)
                                        && trimmed_clean.chars().count()
                                            > existing.content.trim().chars().count();
                                    let mut new_media_added = false;
                                    for item in cached_media {
                                        let dup = existing.media.iter().any(|em| {
                                            (!item.url.is_empty() && em.url == item.url)
                                                || em
                                                    .local_path
                                                    .as_ref()
                                                    .zip(item.local_path.as_ref())
                                                    .is_some_and(|(a, b)| a == b)
                                        });
                                        if !dup {
                                            existing.media.push(item);
                                            new_media_added = true;
                                        }
                                    }
                                    if text_grew || new_media_added {
                                        if text_grew {
                                            existing.content = clean_text.clone();
                                        }
                                        mutated = true;
                                        any_new_or_grown = true;
                                        if !existing.content.trim().is_empty() {
                                            updated_action_msgs.push((
                                                existing.id.clone(),
                                                existing.content.clone(),
                                            ));
                                        }
                                        push_events.push((
                      existing.id.clone(),
                      crate::self_hosted_sync::SyncEventPayload::GroupMessageUpsert {
                        group_id: group_id.clone(),
                        message: Self::sanitize_sync_message_for_event(existing),
                      },
                    ));
                                    }
                                    continue;
                                }
                                if is_init {
                                    continue;
                                }
                                let msg_id = format!("dot-grp-{initial_msg_id}-{rid}");
                                if g.messages.iter().any(|gm| gm.id == msg_id) {
                                    continue;
                                }
                                let last_ts = g
                                    .messages
                                    .iter()
                                    .map(|m| m.created_at_ms)
                                    .max()
                                    .unwrap_or(0);
                                let created_at_ms = created_ms.max(last_ts.saturating_add(1));
                                let new_msg = GroupChatMessage {
                                    id: msg_id.clone(),
                                    role: "assistant".to_string(),
                                    sender: Some(member_key.clone()),
                                    sender_name: alias.clone(),
                                    content: clean_text.clone(),
                                    created_at_ms,
                                    status: GroupReplyStatus::Done,
                                    targets: Vec::new(),
                                    error: None,
                                    stage_label: None,
                                    hop_depth,
                                    auto_routed_channel: None,
                                    media: cached_media,
                                    pending_approval: None,
                                    remote_id: Some(rid),
                                    note_actions: Vec::new(),
                                    reply_to_id: Some(initial_msg_id.clone()),
                                    task: None,
                                };
                                if !clean_text.trim().is_empty() {
                                    updated_action_msgs.push((msg_id.clone(), clean_text));
                                }
                                push_events.push((
                                    msg_id,
                                    crate::self_hosted_sync::SyncEventPayload::GroupMessageUpsert {
                                        group_id: group_id.clone(),
                                        message: Self::sanitize_sync_message_for_event(&new_msg),
                                    },
                                ));
                                g.messages.push(new_msg);
                                mutated = true;
                                any_new_or_grown = true;
                            }
                            if mutated {
                                if locked.persist().is_ok() {
                                    mgr.mark_store_dirty();
                                    for (mid, payload) in push_events {
                                        Self::spawn_self_hosted_event_push_with_media(
                                            &app_h,
                                            &webdav_cfg,
                                            &mgr.self_hosted_rt,
                                            Some(app_data_dir.clone()),
                                            "group_message_upsert",
                                            format!("{group_id}:{mid}"),
                                            payload,
                                        );
                                    }
                                    emitted_snap = Some(Self::snapshot_from_locked(&locked));
                                }
                            }
                        }
                    } else {
                        should_stop = true;
                    }
                }

                if any_new_or_grown {
                    idle_deadline = (tokio::time::Instant::now()
                        + std::time::Duration::from_secs(180))
                    .min(hard_deadline);
                }
                if let Some(snap_out) = emitted_snap {
                    mgr.emit_snapshot(&app_h, &snap_out);
                }
                for (mid, txt) in updated_action_msgs {
                    if let Some(pos) = deferred_action_msgs.iter().position(|(id, _)| id == &mid) {
                        deferred_action_msgs[pos].1 = txt;
                    } else {
                        deferred_action_msgs.push((mid, txt));
                    }
                }
                if !deferred_action_msgs.is_empty() {
                    let mut remaining = Vec::new();
                    let batch = std::mem::take(&mut deferred_action_msgs);
                    for (mid, txt) in batch {
                        let fence_count = txt.matches("```").count();
                        let has_closed_fence = fence_count >= 2 && fence_count % 2 == 0;
                        if snap.in_progress && !has_closed_fence {
                            remaining.push((mid, txt));
                            continue;
                        }
                        if !desktop_handled_ids.contains(&mid)
                            && !crate::desktop_tools::parse_desktop_action_blocks(&txt).is_empty()
                        {
                            desktop_handled_ids.insert(mid.clone());
                            if let Some((followup_prompt, followup_atts, aborted)) = mgr
                                .process_desktop_actions_for_group(
                                    &app_h,
                                    &group_id,
                                    &member_key,
                                    &mid,
                                    &txt,
                                )
                                .await
                            {
                                if aborted {
                                    let combined = format!("{txt}\n\n---\n{followup_prompt}");
                                    mgr.update_group_message_state(
                                        &app_h,
                                        &group_id,
                                        &mid,
                                        GroupReplyStatus::Done,
                                        Some(combined),
                                        Some(None),
                                        true,
                                    )
                                    .await;
                                } else if let Some(followup_msg_id) = mgr
                                    .append_group_desktop_followup_message(
                                        &app_h,
                                        &group_id,
                                        &mid,
                                        &member_key,
                                        hop_depth,
                                        "已执行桌面操作，等待继续…",
                                    )
                                    .await
                                {
                                    crate::desktop_tools::push_group_followup_attachments(
                                        followup_msg_id.clone(),
                                        followup_atts,
                                    );
                                    let mgr_next = Arc::clone(&mgr);
                                    let app_next = app_h.clone();
                                    let gid_next = group_id.clone();
                                    let mkey_next = member_key.clone();
                                    let umid_next = user_msg_id.clone();
                                    let raw_next = raw_user_content.clone();
                                    tauri::async_runtime::spawn(async move {
                                        let _ = Box::pin(mgr_next.run_group_member_turn_inner(
                                            &app_next,
                                            &gid_next,
                                            &mkey_next,
                                            &followup_msg_id,
                                            &umid_next,
                                            &raw_next,
                                            Some(followup_prompt.as_str()),
                                            None,
                                            None,
                                            hop_depth,
                                            false,
                                        ))
                                        .await;
                                    });
                                }
                                should_stop = true;
                                break;
                            }
                        }
                    }
                    if !should_stop {
                        deferred_action_msgs = remaining;
                    }
                }
                if should_stop {
                    break;
                }
            }

            if let Ok(mut map) = mgr.dot_followup_watchers.lock() {
                if let Some((_, cur_tx)) = map.get(&watcher_key) {
                    if cur_tx.same_channel(&cancel_tx) {
                        map.remove(&watcher_key);
                    }
                }
            }
        });
    }

    pub(super) fn cancel_group_cue_watcher_for_account(&self, cue_uuid: &str) -> bool {
        if let Ok(mut map) = self.group_cue_watchers.lock() {
            let keys_to_remove: Vec<(String, String)> =
                map.keys().filter(|(u, _)| u == cue_uuid).cloned().collect();
            let mut removed = false;
            for k in keys_to_remove {
                if let Some(tx) = map.remove(&k) {
                    let _ = tx.send(true);
                    removed = true;
                }
            }
            return removed;
        }
        false
    }

    pub(super) fn cancel_group_cue_watchers_for_group(&self, group_id: &str) {
        if let Ok(mut map) = self.group_cue_watchers.lock() {
            let keys_to_remove: Vec<(String, String)> = map
                .keys()
                .filter(|(_, gid)| gid == group_id)
                .cloned()
                .collect();
            for k in keys_to_remove {
                if let Some(tx) = map.remove(&k) {
                    let _ = tx.send(true);
                }
            }
        }
    }

    /// 2026-12-30：群聊 Cue 回复去重用的正文规范化（压缩空白、去零宽字符），只用于判重，不改写正式内容。
    fn normalize_group_dedup_text(raw: &str) -> String {
        raw.chars()
            .filter(|c| !matches!(c, '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{feff}'))
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn spawn_group_cue_followup_watcher(
        self: &Arc<Self>,
        app: &AppHandle,
        group_id: String,
        member_key: AccountKey,
        cue_uuid: String,
        initial_msg_id: String,
        bound_thread_url: Option<String>,
        initial_last_event_id: Option<String>,
        initial_assistant_remote_id: Option<String>,
        turn_started_ms: u64,
        proxy_url: Option<Url>,
        cookie_header: String,
        timezone: Option<String>,
        hop_depth: u8,
    ) {
        // V1.1.22（第 8 项）：群聊 Cue 监听只订阅「该群 Cue 成员专属会话」的明确 sessionUid（严格绑定）；
        // 没有明确绑定就绝不启动监听（旧版 resolve_session_uid 会兜底猜到账号主 1v1 会话 → 把 Cue 单聊回复写进群聊）。
        let Some(bound_sid) =
            crate::protocol_cue::strict_session_uid_from_thread(bound_thread_url.as_deref())
        else {
            crate::observability::log_event(
                "WARN",
                "group",
                &format!("群聊 {group_id} 的 Cue 监听未启动：缺少明确的专属群会话绑定（防串台）"),
            );
            return;
        };
        let stopped_listener = self.stop_cue_realtime_listener(&cue_uuid);
        let (cancel_tx, mut cancel_rx) = tokio::sync::watch::channel(false);
        let watcher_key = (cue_uuid.clone(), group_id.clone());
        if let Ok(mut map) = self.group_cue_watchers.lock() {
            if let Some(old_tx) = map.insert(watcher_key.clone(), cancel_tx.clone()) {
                let _ = old_tx.send(true);
            }
        }

        let mgr = Arc::clone(self);
        let app_h = app.clone();
        tauri::async_runtime::spawn(async move {
            if stopped_listener {
                tokio::time::sleep(std::time::Duration::from_millis(220)).await;
            }
            let hard_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(600);
            let mut idle_deadline = (tokio::time::Instant::now()
                + std::time::Duration::from_secs(180))
            .min(hard_deadline);
            let mut current_last_id = initial_last_event_id;
            let mut current_thread_url = bound_thread_url;
            let mut reconnects = 0usize;
            let app_data_dir = {
                let locked = mgr.inner.lock().await;
                locked.app_data_dir.clone()
            };

            'outer: loop {
                if *cancel_rx.borrow() {
                    break;
                }
                let now = tokio::time::Instant::now();
                if now >= hard_deadline || now >= idle_deadline {
                    break;
                }

                let (ev_tx, mut ev_rx) = tokio::sync::mpsc::unbounded_channel();
                let (run_cancel_tx, run_cancel_rx) = tokio::sync::watch::channel(false);
                let p_px = proxy_url.clone();
                let p_ck = cookie_header.clone();
                let p_tz = timezone.clone();
                let p_th = current_thread_url.clone();
                let p_id = current_last_id.clone();
                let listener_handle = tauri::async_runtime::spawn(async move {
                    crate::protocol_cue::run_cue_session_listener(
                        p_px.as_ref(),
                        &p_ck,
                        p_tz.as_deref(),
                        p_th.as_deref(),
                        p_id.as_deref(),
                        run_cancel_rx,
                        ev_tx,
                    )
                    .await
                });

                let mut cancelled_or_expired = false;
                loop {
                    let deadline = idle_deadline.min(hard_deadline);
                    tokio::select! {
                      maybe_batch = ev_rx.recv() => {
                        let Some((t_url, latest_id, batch)) = maybe_batch else {
                          break;
                        };
                        if !t_url.trim().is_empty() {
                          // V1.1.22（第 8 项）：监听器回传的 thread_url 必须仍是同一专属群会话的 sessionUid，否则忽略（防串台）
                          if crate::protocol_cue::strict_session_uid_from_thread(Some(&t_url)).as_deref() == Some(bound_sid.as_str()) {
                            current_thread_url = Some(t_url);
                          }
                        }
                        if latest_id.as_ref().is_some_and(|s| !s.trim().is_empty()) {
                          current_last_id = latest_id;
                        }
                        idle_deadline = (tokio::time::Instant::now() + std::time::Duration::from_secs(180)).min(hard_deadline);

                        for m in batch {
                          if m.role != "assistant" {
                            continue;
                          }
                          if m.created_at_ms > 0 && m.created_at_ms + 3_000 < turn_started_ms {
                            continue;
                          }
                          let clean_text = m.content.trim().to_string();
                          let combined_media = crate::protocol_cue::convert_attachments_to_media(
                            proxy_url.as_ref(),
                            &cookie_header,
                            &clean_text,
                            m.attachments,
                          )
                          .await;
                          let cached_media = if combined_media.is_empty() {
                            Vec::new()
                          } else {
                            Self::cache_group_media_attachments(
                              &app_data_dir,
                              &ProviderId::cue(),
                              proxy_url.as_ref(),
                              &cookie_header,
                              combined_media,
                            )
                            .await
                          };
                          if clean_text.is_empty() && cached_media.is_empty() {
                            continue;
                          }

                          let mut should_stop = false;
                          let mut emitted_snap: Option<ManagerSnapshot> = None;
                          {
                            let mut locked = mgr.inner.lock().await;
                            let alias = Self::resolve_member_alias_locked(&locked, &member_key)
                              .unwrap_or_else(|| member_key.uuid.chars().take(6).collect());
                            if let Some(g) = locked.store.group_chats.iter_mut().find(|g| g.id == group_id) {
                              if !g.messages.iter().any(|gm| gm.id == initial_msg_id) {
                                should_stop = true;
                              } else {
                                let mut mutated = false;
                                let existing_idx = g
                                  .messages
                                  .iter()
                                  .position(|gm| gm.remote_id.as_deref() == Some(m.id.as_str()))
                                  .or_else(|| {
                                    if initial_assistant_remote_id.as_deref() == Some(m.id.as_str()) {
                                      g.messages.iter().position(|gm| gm.id == initial_msg_id)
                                    } else {
                                      None
                                    }
                                  })
                                  .or_else(|| {
                                    // 2026-12-30 修复「群聊 Cue 回复重复发 2 遍」：Cue 监听器重连/补发同一条已完成回复时，
                                    // 事件 id 可能变化（remote_id 对不上），此前只按 id 去重 → 一字不差的正文被再插一遍。
                                    // 落库前再加一层严格去重：同一成员 + 同一轮次（turn_started_ms 起）+ 规范化后完全相同正文
                                    //（正文为空时：附件列表完全相同）即视为重复，只做回填/补全，不再新增气泡。
                                    let norm_new = Self::normalize_group_dedup_text(&clean_text);
                                    g.messages.iter().position(|gm| {
                                      if gm.role != "assistant" {
                                        return false;
                                      }
                                      let same_member = gm.sender.as_ref().is_some_and(|sm| {
                                        sm.provider_id == member_key.provider_id && sm.uuid == member_key.uuid
                                      });
                                      if !same_member {
                                        return false;
                                      }
                                      if gm.created_at_ms.saturating_add(3_000) < turn_started_ms {
                                        return false;
                                      }
                                      if !norm_new.is_empty() {
                                        Self::normalize_group_dedup_text(gm.content.trim()) == norm_new
                                      } else {
                                        !cached_media.is_empty()
                                          && gm.media.len() == cached_media.len()
                                          && cached_media.iter().all(|nm| {
                                            gm.media.iter().any(|em| {
                                              (em.local_path.is_some() && em.local_path == nm.local_path)
                                                || (!em.url.is_empty() && em.url == nm.url)
                                            })
                                          })
                                      }
                                    })
                                  });
                                if let Some(idx) = existing_idx {
                                  let existing = &mut g.messages[idx];
                                  if existing.remote_id.is_none() {
                                    existing.remote_id = Some(m.id.clone());
                                    mutated = true;
                                  }
                                  if clean_text.len() > existing.content.trim().len() {
                                    existing.content = clean_text.clone();
                                    mutated = true;
                                  }
                                  for new_item in cached_media {
                                    let dup = existing.media.iter().any(|em| {
                                      em.local_path
                                        .as_ref()
                                        .zip(new_item.local_path.as_ref())
                                        .is_some_and(|(a, b)| a == b)
                                        || (!em.url.is_empty() && em.url == new_item.url)
                                    });
                                    if !dup {
                                      existing.media.push(new_item);
                                      mutated = true;
                                    }
                                  }
                                } else {
                                  // v39.7.5：因果保护——群聊后续追加的回复必须晚于会话里最后一条消息（尤其用户提问）。
                                  let last_ts = g.messages.iter().map(|lm| lm.created_at_ms).max().unwrap_or(0);
                                  let created_at_ms = m.created_at_ms.max(last_ts.saturating_add(1));
                                  g.messages.push(GroupChatMessage {
                                    // V1.1.18（B4）：同 id 撞名时加短 uuid 后缀，保证消息 id 唯一。
                                    id: {
                                      let base = format!("cue-grp-{}", m.id);
                                      if g.messages.iter().any(|gm| gm.id == base) {
                                        format!("cue-grp-{}-{}", m.id, &uuid::Uuid::new_v4().simple().to_string()[..8])
                                      } else { base }
                                    },
                                    role: "assistant".to_string(),
                                    sender: Some(member_key.clone()),
                                    sender_name: alias,
                                    content: clean_text,
                                    created_at_ms,
                                    status: GroupReplyStatus::Done,
                                    targets: Vec::new(),
                                    error: None,
                                    stage_label: None,
                                    hop_depth,
                                    auto_routed_channel: None,
                                    media: cached_media,
                                    pending_approval: None,
                                    remote_id: Some(m.id.clone()),
                                    note_actions: Vec::new(),
                                    reply_to_id: None,
                                    task: None,
                                  });
                                  mutated = true;
                                }
                                if mutated {
                                  locked.persist_or_notify(MessageWrites::All);
                                  emitted_snap = Some(Self::snapshot_from_locked(&locked));
                                }
                              }
                            } else {
                              should_stop = true;
                            }
                          }
                          if let Some(snap) = emitted_snap {
                            mgr.emit_snapshot(&app_h, &snap);
                          }
                          if should_stop {
                            cancelled_or_expired = true;
                            let _ = run_cancel_tx.send(true);
                            break;
                          }
                        }
                      }
                      _ = cancel_rx.changed() => {
                        if *cancel_rx.borrow() {
                          cancelled_or_expired = true;
                          let _ = run_cancel_tx.send(true);
                          break;
                        }
                      }
                      _ = tokio::time::sleep_until(deadline) => {
                        cancelled_or_expired = true;
                        let _ = run_cancel_tx.send(true);
                        break;
                      }
                    }
                }

                let outcome = listener_handle.await;
                if cancelled_or_expired || *cancel_rx.borrow() {
                    break 'outer;
                }
                let now2 = tokio::time::Instant::now();
                if now2 >= hard_deadline || now2 >= idle_deadline || reconnects >= 2 {
                    break 'outer;
                }
                match outcome {
                    Ok(crate::protocol_cue::CueListenerOutcome::Stopped)
                    | Ok(crate::protocol_cue::CueListenerOutcome::NeedsAuth(_)) => break 'outer,
                    Ok(crate::protocol_cue::CueListenerOutcome::Disconnected(_)) | Err(_) => {
                        reconnects += 1;
                        tokio::select! {
                          _ = tokio::time::sleep(std::time::Duration::from_secs(2)) => {}
                          _ = cancel_rx.changed() => {
                            if *cancel_rx.borrow() {
                              break 'outer;
                            }
                          }
                        }
                    }
                }
            }

            if let Ok(mut map) = mgr.group_cue_watchers.lock() {
                if let Some(cur_tx) = map.get(&watcher_key) {
                    if cur_tx.same_channel(&cancel_tx) {
                        map.remove(&watcher_key);
                    }
                }
            }
        });
    }

    pub(super) async fn update_group_message_media(
        self: &Arc<Self>,
        app: &AppHandle,
        group_id: &str,
        msg_id: &str,
        media: Vec<crate::storage::GroupMediaAttachment>,
    ) {
        if media.is_empty() {
            return;
        }
        let snap = {
            let mut locked = self.inner.lock().await;
            let Some(g) = locked
                .store
                .group_chats
                .iter_mut()
                .find(|g| g.id == group_id)
            else {
                return;
            };
            let Some(m) = g.messages.iter_mut().find(|m| m.id == msg_id) else {
                return;
            };
            m.media = media;
            if let Err(error) = locked.persist_message(msg_id) {
                locked.notice = Some(error);
            }
            Self::snapshot_from_locked(&locked)
        };
        self.emit_snapshot(app, &snap);
    }
}
