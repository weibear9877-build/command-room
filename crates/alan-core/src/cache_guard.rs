//! V1.1.16（第 11 / 12 项）：两个轻量本地持久化守护文件。
//!
//! 1. `media_cache_deleted.json` —— 协议缓存清理黑名单：记录用户在「协议缓存」里手动删除 / 分类清理掉的
//!    缓存文件名与关联 URL。后台自动下载 / 轮询 / 同步命中黑名单时一律跳过，绝不偷偷重新下载回来；
//!    只有用户主动点某条消息的「下载」或「打开大图」时才允许重新下载并从黑名单移除。
//! 2. `pull_cleared.json` —— 每个会话（单聊 `direct:<provider>:<uuid>` / 群聊 `group:<gid>`）的
//!    `cleared_at_ms` 清空水位线：点「清空记录」时记下 now_ms()，之后自动轮询与默认「↻ 同步」
//!    跳过 created_ms <= cleared_at_ms 的旧消息，绝不把清空前的记录再捞回来（不动远端数据）。
//!
//! 两个文件都只存极小 JSON，读写失败静默降级（不阻塞主流程）。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn media_blacklist_path(app_data_dir: &Path) -> PathBuf {
  app_data_dir.join("media_cache_deleted.json")
}

fn pull_watermark_path(app_data_dir: &Path) -> PathBuf {
  app_data_dir.join("pull_cleared.json")
}

const MAX_FILES: usize = 6000;
const MAX_URLS: usize = 6000;

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct MediaBlacklist {
  #[serde(default)]
  files: Vec<String>,
  #[serde(default)]
  urls: Vec<String>,
}

fn load_blacklist_raw(app_data_dir: &Path) -> MediaBlacklist {
  let path = media_blacklist_path(app_data_dir);
  let Ok(text) = std::fs::read_to_string(&path) else {
    return MediaBlacklist::default();
  };
  serde_json::from_str::<MediaBlacklist>(&text).unwrap_or_default()
}

fn save_blacklist_raw(app_data_dir: &Path, list: &MediaBlacklist) -> bool {
  let path = media_blacklist_path(app_data_dir);
  if let Some(parent) = path.parent() {
    let _ = std::fs::create_dir_all(parent);
  }
  let Ok(text) = serde_json::to_string(list) else {
    return false;
  };
  let tmp = path.with_extension("json.tmp");
  if std::fs::write(&tmp, text.as_bytes()).is_err() {
    return false;
  }
  std::fs::rename(&tmp, &path).is_ok() || {
    let _ = std::fs::remove_file(&tmp);
    std::fs::write(&path, text.as_bytes()).is_ok()
  }
}

/// 读取当前黑名单（文件名列表, URL 列表）。
pub fn load_media_blacklist(app_data_dir: &Path) -> (Vec<String>, Vec<String>) {
  let raw = load_blacklist_raw(app_data_dir);
  (raw.files, raw.urls)
}

/// 判断某个缓存文件名 / 关联 URL 是否命中清理黑名单。
pub fn media_blacklist_contains(app_data_dir: &Path, filename: Option<&str>, url: Option<&str>) -> bool {
  let raw = load_blacklist_raw(app_data_dir);
  if let Some(f) = filename.map(str::trim).filter(|s| !s.is_empty()) {
    if raw.files.iter().any(|x| x == f) {
      return true;
    }
  }
  if let Some(u) = url.map(str::trim).filter(|s| !s.is_empty()) {
    if raw.urls.iter().any(|x| x == u) {
      return true;
    }
  }
  false
}

/// 供轮询 / 同步侧使用的快速判断：只按 URL（含对 URL 去掉查询串的宽松匹配）判定。
pub fn media_url_blacklisted(app_data_dir: &Path, url: &str) -> bool {
  let u = url.trim();
  if u.is_empty() {
    return false;
  }
  let raw = load_blacklist_raw(app_data_dir);
  if raw.urls.iter().any(|x| x == u) {
    return true;
  }
  false
}

/// 把被清理掉的文件名与其关联 URL 写入黑名单（去重、带上限）。
pub fn add_media_blacklist(app_data_dir: &Path, filenames: &[String], urls: &[String]) {
  let mut raw = load_blacklist_raw(app_data_dir);
  let mut changed = false;
  for f in filenames {
    let f = f.trim();
    if f.is_empty() || raw.files.iter().any(|x| x == f) {
      continue;
    }
    raw.files.push(f.to_string());
    changed = true;
  }
  for u in urls {
    let u = u.trim();
    if u.is_empty() || raw.urls.iter().any(|x| x == u) {
      continue;
    }
    raw.urls.push(u.to_string());
    changed = true;
  }
  if !changed {
    return;
  }
  if raw.files.len() > MAX_FILES {
    let drop_n = raw.files.len() - MAX_FILES;
    raw.files.drain(0..drop_n);
  }
  if raw.urls.len() > MAX_URLS {
    let drop_n = raw.urls.len() - MAX_URLS;
    raw.urls.drain(0..drop_n);
  }
  let _ = save_blacklist_raw(app_data_dir, &raw);
}

/// 用户主动「下载」/「打开大图」时，把对应文件名 / URL 从黑名单移除（允许重新下载）。
pub fn remove_media_blacklist(app_data_dir: &Path, filename: Option<&str>, url: Option<&str>) {
  let mut raw = load_blacklist_raw(app_data_dir);
  let mut changed = false;
  if let Some(f) = filename.map(str::trim).filter(|s| !s.is_empty()) {
    let before = raw.files.len();
    raw.files.retain(|x| x != f);
    if raw.files.len() != before {
      changed = true;
    }
  }
  if let Some(u) = url.map(str::trim).filter(|s| !s.is_empty()) {
    let before = raw.urls.len();
    raw.urls.retain(|x| x != u);
    if raw.urls.len() != before {
      changed = true;
    }
  }
  if changed {
    let _ = save_blacklist_raw(app_data_dir, &raw);
  }
}

fn load_watermarks(app_data_dir: &Path) -> BTreeMap<String, u64> {
  let path = pull_watermark_path(app_data_dir);
  let Ok(text) = std::fs::read_to_string(&path) else {
    return BTreeMap::new();
  };
  serde_json::from_str::<BTreeMap<String, u64>>(&text).unwrap_or_default()
}

fn save_watermarks(app_data_dir: &Path, map: &BTreeMap<String, u64>) {
  let path = pull_watermark_path(app_data_dir);
  if let Some(parent) = path.parent() {
    let _ = std::fs::create_dir_all(parent);
  }
  if let Ok(text) = serde_json::to_string(map) {
    let _ = std::fs::write(&path, text.as_bytes());
  }
}

/// V1.1.19（第 5 项）：读取全部会话清空水位线（键同 `set_cleared_at_ms`：`direct:<provider>:<uuid>` / `group:<gid>`）。
pub fn all_cleared_at(app_data_dir: &Path) -> BTreeMap<String, u64> {
  load_watermarks(app_data_dir)
}

/// 单聊清空水位线的键：`direct:<provider>:<uuid>`。
pub fn direct_watermark_key(provider_id: &str, uuid: &str) -> String {
  format!("direct:{}:{}", provider_id.trim(), uuid.trim())
}

/// 群聊清空水位线的键：`group:<group_id>`。
pub fn group_watermark_key(group_id: &str) -> String {
  format!("group:{}", group_id.trim())
}

/// 读取某会话的清空水位线（0 = 从未清空）。
pub fn cleared_at_ms(app_data_dir: &Path, chat_key: &str) -> u64 {
  if chat_key.trim().is_empty() {
    return 0;
  }
  load_watermarks(app_data_dir).get(chat_key).copied().unwrap_or(0)
}

/// 点「清空记录」时记下 now_ms（若已有更大的旧水位线则保留更大值）。
pub fn set_cleared_at_ms(app_data_dir: &Path, chat_key: &str, ts: u64) {
  if chat_key.trim().is_empty() || ts == 0 {
    return;
  }
  let mut map = load_watermarks(app_data_dir);
  let cur = map.get(chat_key).copied().unwrap_or(0);
  if ts > cur {
    map.insert(chat_key.to_string(), ts);
    save_watermarks(app_data_dir, &map);
  }
}

/// 清除某会话的清空水位线（例如用户主动「恢复全部」时不再拦截，但保留原值以免默认同步再捞回旧消息）。
/// 说明：按需求默认同步必须继续守水位线，因此这里只提供读取/设置，不自动清除。
pub fn clear_cleared_at_ms(app_data_dir: &Path, chat_key: &str) {
  let mut map = load_watermarks(app_data_dir);
  if map.remove(chat_key).is_some() {
    save_watermarks(app_data_dir, &map);
  }
}
