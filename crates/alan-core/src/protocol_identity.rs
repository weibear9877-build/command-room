//! v34（修改协议聊天机器人特征）：协议端「设备身份」统一派生与持久化。
//!
//! 目的：让各协议平台（Cue / Dot 等）看到的设备号做到
//! - 每个账号固定不变（重启、升级、导出/导入配置后仍是同一个值）；
//! - 账号之间绝对唯一、互不共享（不再是进程级单例，也不再每次请求 `Uuid::new_v4()` 随机生成）；
//! - 由账号 `uuid` + 当前 `FP #`（指纹种子，见 `fp_browser::resolve_seed`）确定性派生。
//!
//! 说明：
//! - 只做只读计算与一个小的 JSON 映射落盘（`<app_data>/protocol_device_ids.json`），
//!   绝不改动账号资料、cookie、代理、时区或 `--moltskin-*` 指纹参数；
//! - 持久化表按 `kind:uuid` 记录 `{ fp, id }`：`fp` 与当前一致时直接复用写入值，
//!   否则（首次生成或用户点了「换新指纹」导致 FP # 变化）重新派生并覆盖。
//!   由于派生函数本身是确定性的，即便这个文件丢失/换了机器（导出配置后导入），
//!   只要 `uuid` 与 `FP #` 相同，重新派生的结果与原来完全一致。

use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// v34：「抓紧改成海外的英语版本」——海外协议端（Cue / Hark / Gemini / Muse / Dot）统一使用的语言请求头。
/// 小豆（protocol_xiaodou.rs）是国内平台，保持原有 zh-CN / zh_CN 不变。
pub const OVERSEAS_LOCALE: &str = "en-US";
pub const OVERSEAS_ACCEPT_LANGUAGE: &str = "en-US,en;q=0.9";

const IDS_FILE_NAME: &str = "protocol_device_ids.json";
const SYNCED_VERSION_FILE: &str = "synced_chrome_version.json";
const DERIVE_DOMAIN: &str = "helm-protocol-device-v34";

static APP_DATA_DIR: OnceLock<PathBuf> = OnceLock::new();
static MEMORY_CACHE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();

/// v35：电脑端同步包带过来的指纹内核版本（如 `159.0.8154.59`）。
/// 非 Windows 端（iOS / macOS）导入同步包后持久化到本地，并优先用于协议请求头（UA / sec-ch-ua），
/// 保证手机端与电脑端发往 Cue / Hark / Muse / Dot / Gemini / 小豆 的请求头一字不差。
static SYNCED_CHROME_VERSION: OnceLock<std::sync::RwLock<Option<String>>> = OnceLock::new();

fn synced_version_cell() -> &'static std::sync::RwLock<Option<String>> {
  SYNCED_CHROME_VERSION.get_or_init(|| std::sync::RwLock::new(None))
}

/// v35：当前生效的「电脑端指纹内核版本」覆盖（无覆盖时为 None）。
pub fn synced_chrome_version() -> Option<String> {
  synced_version_cell().read().ok().and_then(|g| g.clone())
}

fn synced_version_path() -> Option<PathBuf> {
  app_data_dir().map(|d| d.join(SYNCED_VERSION_FILE))
}

/// v35：从磁盘加载持久化的电脑端内核版本（`set_app_data_dir` 时自动调用一次）。
pub fn load_synced_chrome_version_from_disk() -> Option<String> {
  let path = synced_version_path()?;
  let raw = std::fs::read_to_string(&path).ok()?;
  let parsed = serde_json::from_str::<serde_json::Value>(&raw).ok()?;
  let ver = parsed
    .get("syncedChromeVersion")
    .and_then(|v| v.as_str())
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(str::to_string)?;
  let clean = crate::fp_browser::extract_version_like(&ver)?;
  if let Ok(mut g) = synced_version_cell().write() {
    *g = Some(clean.clone());
  }
  Some(clean)
}

/// v35：写入（或清除）电脑端指纹内核版本覆盖并持久化到本地；返回生效后的版本串。
/// 仅非 Windows 端（iOS / macOS）在导入同步包时调用；Windows 始终以本机真实探测为准。
pub fn set_synced_chrome_version(raw: Option<&str>) -> Option<String> {
  let next = raw
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .and_then(crate::fp_browser::extract_version_like);
  if let Ok(mut g) = synced_version_cell().write() {
    *g = next.clone();
  }
  if let Some(path) = synced_version_path() {
    if let Some(parent) = path.parent() {
      let _ = std::fs::create_dir_all(parent);
    }
    match next.as_deref() {
      Some(v) => {
        let body = serde_json::json!({
          "syncedChromeVersion": v,
          "updatedAtMs": crate::storage::now_ms(),
        });
        let _ = std::fs::write(
          &path,
          serde_json::to_string_pretty(&body).unwrap_or_default(),
        );
      }
      None => {
        let _ = std::fs::remove_file(&path);
      }
    }
  }
  crate::fp_browser::notify_protocol_kernel_version_changed();
  next
}

/// 记录宿主数据目录（`AccountManager::new` 时调用一次），供无 `profile_dir` 的调用点定位 EACH 账号的 `.fp_seed_override`。
pub fn set_app_data_dir(dir: &Path) {
  if APP_DATA_DIR.set(dir.to_path_buf()).is_ok() {
    let _ = load_synced_chrome_version_from_disk();
  }
}

pub fn app_data_dir() -> Option<&'static Path> {
  APP_DATA_DIR.get().map(|p| p.as_path())
}

/// 把 16 字节按 RFC 4122 v4 形态格式化成小写带连字符的 UUID 字符串。
fn format_uuid_v4(mut bytes: [u8; 16]) -> String {
  bytes[6] = (bytes[6] & 0x0f) | 0x40;
  bytes[8] = (bytes[8] & 0x3f) | 0x80;
  format!(
    "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
    bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
    bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15]
  )
}

fn digest_uuid(parts: &[&str]) -> String {
  let mut h = Sha256::new();
  h.update(DERIVE_DOMAIN.as_bytes());
  for p in parts {
    h.update(b"|");
    h.update(p.as_bytes());
  }
  let d = h.finalize();
  let mut bytes = [0u8; 16];
  bytes.copy_from_slice(&d[..16]);
  format_uuid_v4(bytes)
}

/// 纯函数：按 `kind`（cue / dot …）+ 账号 `uuid` + `FP #`（指纹种子）确定性派生一个固定 UUID。
/// 同一组输入永远得到同一个值；不同账号、不同 kind、不同 FP # 互相独立。
pub fn derive_device_uuid(kind: &str, account_uuid: &str, fp_seed: u32) -> String {
  let fp = fp_seed.to_string();
  digest_uuid(&[kind.trim(), account_uuid.trim(), fp.as_str()])
}

/// 纯函数（兜底）：在拿不到账号 `uuid` 时（例如登录换 token 之前的匿名 RPC），
/// 按一个稳定凭据（会话 token / 登录码）做确定性派生——同一凭据跨重启不变，绝不是随机值。
pub fn derive_device_uuid_from_token(kind: &str, token: &str) -> String {
  digest_uuid(&[kind.trim(), "token", token.trim()])
}

/// 从账号资料目录（`<app_data>/profiles/<uuid>`）取出账号 `uuid`。
pub fn account_uuid_from_profile_dir(profile_dir: &Path) -> String {
  profile_dir
    .file_name()
    .and_then(|n| n.to_str())
    .map(|s| s.trim().to_string())
    .unwrap_or_default()
}

/// 按账号 `uuid` 读取当前 `FP #`（指纹种子）：优先 `.fp_seed_override`，否则由 uuid 确定性生成
/// （与指纹浏览器 `resolve_seed` 完全同一来源，只读）。
pub fn fp_seed_for_account_uuid(account_uuid: &str) -> u32 {
  let clean = account_uuid.trim();
  if clean.is_empty() {
    return 0;
  }
  let Some(root) = app_data_dir() else {
    // 数据目录尚未登记（极早期调用）：无法读取覆盖文件时仍退回 uuid 派生。
    return crate::fp_browser::resolve_seed(clean, Path::new(""));
  };
  let profile_dir = root.join("profiles").join(clean);
  crate::fp_browser::resolve_seed(clean, &profile_dir)
}

fn ids_file_path() -> Option<PathBuf> {
  app_data_dir().map(|d| d.join(IDS_FILE_NAME))
}

fn load_persisted_ids() -> serde_json::Map<String, serde_json::Value> {
  let Some(path) = ids_file_path() else {
    return serde_json::Map::new();
  };
  std::fs::read_to_string(path)
    .ok()
    .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
    .and_then(|v| v.as_object().cloned())
    .unwrap_or_default()
}

fn persist_id_entry(key: &str, fp_seed: u32, id: &str) {
  let Some(path) = ids_file_path() else {
    return;
  };
  let mut map = load_persisted_ids();
  map.insert(
    key.to_string(),
    serde_json::json!({ "fp": fp_seed, "id": id }),
  );
  if let Some(parent) = path.parent() {
    let _ = std::fs::create_dir_all(parent);
  }
  let Ok(text) = serde_json::to_string_pretty(&serde_json::Value::Object(map)) else {
    return;
  };
  let tmp = path.with_file_name(format!(
    ".{IDS_FILE_NAME}.tmp-{}",
    uuid::Uuid::new_v4().simple()
  ));
  if std::fs::write(&tmp, format!("{text}\n")).is_ok() {
    if std::fs::rename(&tmp, &path).is_err() {
      let _ = std::fs::remove_file(&tmp);
    }
  }
}

/// 读持久化表里的既有值：只有当记录的 `fp` 与当前 FP # 一致时才复用（同一 uuid + FP # 固定不变）。
fn read_persisted_id(key: &str, fp_seed: u32) -> Option<String> {
  let map = load_persisted_ids();
  let entry = map.get(key)?;
  let stored_fp = entry.get("fp").and_then(|v| v.as_u64());
  let stored_id = entry
    .get("id")
    .and_then(|v| v.as_str())
    .map(str::trim)
    .filter(|s| !s.is_empty());
  if stored_fp == Some(fp_seed as u64) {
    stored_id.map(ToString::to_string)
  } else {
    None
  }
}

fn cached_or_derive(kind: &str, account_uuid: &str, fp_seed: u32) -> String {
  let key = format!("{kind}:{}", account_uuid.trim());
  let cache_key = format!("{key}:{fp_seed}");
  let cache = MEMORY_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
  if let Ok(guard) = cache.lock() {
    if let Some(id) = guard.get(&cache_key) {
      return id.clone();
    }
  }
  let (id, existed) = match read_persisted_id(&key, fp_seed) {
    Some(id) => (id, true),
    None => (derive_device_uuid(kind, account_uuid, fp_seed), false),
  };
  // 写回持久化表（首次生成或 FP # 变化后更新）与内存缓存。
  if !existed {
    persist_id_entry(&key, fp_seed, &id);
  }
  if let Ok(mut guard) = cache.lock() {
    // V1.1.22（第 3 项）：内存缓存封顶 ≤ 1000 条，超限先淘汰一半旧项（长期运行不缓慢上涨）
    if guard.len() >= 1000 && !guard.contains_key(&cache_key) {
      let victims: Vec<String> = guard.keys().take(500).cloned().collect();
      for k in victims {
        guard.remove(&k);
      }
    }
    guard.insert(cache_key, id.clone());
  }
  id
}

/// 账号级设备号（按 `kind` 区分用途）：`uuid` + 当前 `FP #` 确定性派生并持久化。
pub fn account_device_id(kind: &str, account_uuid: &str) -> String {
  let uuid = account_uuid.trim();
  if uuid.is_empty() {
    return derive_device_uuid_from_token(kind, "anonymous");
  }
  let fp_seed = fp_seed_for_account_uuid(uuid);
  cached_or_derive(kind, uuid, fp_seed)
}

/// 从 `profile_dir`（`<app_data>/profiles/<uuid>`）直接取账号 `uuid` 与 `FP #` 派生设备号；
/// 这样即便 `set_app_data_dir` 尚未登记或调用方只有 `profile_dir`，也能拿到同一个固定值。
pub fn account_device_id_for_profile_dir(kind: &str, profile_dir: &Path) -> String {
  let uuid = account_uuid_from_profile_dir(profile_dir);
  if uuid.is_empty() {
    return derive_device_uuid_from_token(kind, &profile_dir.to_string_lossy());
  }
  let fp_seed = crate::fp_browser::resolve_seed(&uuid, profile_dir);
  cached_or_derive(kind, &uuid, fp_seed)
}

/// Cue 账号的 `x-client-id`（RPC 与 WebSocket 共用同一个值）。
pub fn cue_client_id(account_uuid: &str) -> String {
  account_device_id("cue", account_uuid)
}

/// Cue 登录早期（还没登记账号 ↔ token 映射时）的确定性兜底：按 Cue 会话 token 派生（非随机）。
pub fn cue_client_id_from_token(token: &str) -> String {
  derive_device_uuid_from_token("cue", token)
}

/// Dot 账号的设备 ID（请求头 `oai-did`）。
pub fn dot_device_id(account_uuid: &str) -> String {
  account_device_id("dot", account_uuid)
}

/// Dot：只有 `profile_dir` 时直接派生（与 `dot_device_id(uuid)` 结果一致）。
pub fn dot_device_id_for_profile_dir(profile_dir: &Path) -> String {
  account_device_id_for_profile_dir("dot", profile_dir)
}

/// Dot 兜底：拿不到 uuid / profile_dir 时按账号标识（如 ChatGPT account_id）做确定性派生。
pub fn dot_device_id_from_seed(seed: &str) -> String {
  derive_device_uuid_from_token("dot", seed)
}

/// v36：Pickle 账号的设备号（大写带连字符 UUID，符合 iOS identifierForVendor 形态）。
/// 由账号 uuid + 当前 FP # 确定性派生并写入 `protocol_device_ids.json`，固定、唯一、独立。
pub fn pickle_device_id(account_uuid: &str) -> String {
  account_device_id("pickle", account_uuid).to_ascii_uppercase()
}

/// v36：Pickle 只有 profile_dir 时的设备号（与 `pickle_device_id(uuid)` 结果一致）。
pub fn pickle_device_id_for_profile_dir(profile_dir: &Path) -> String {
  account_device_id_for_profile_dir("pickle", profile_dir).to_ascii_uppercase()
}

/// v34：清掉内存缓存（仅测试用；正常运行时无需调用）。
#[cfg(test)]
pub fn clear_memory_cache_for_test() {
  if let Some(c) = MEMORY_CACHE.get() {
    if let Ok(mut g) = c.lock() {
      g.clear();
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn is_uuid_v4_shape(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    if parts.len() != 5 {
      return false;
    }
    let lens = [8usize, 4, 4, 4, 12];
    if parts.iter().zip(lens.iter()).any(|(p, l)| p.len() != *l) {
      return false;
    }
    if !s
      .chars()
      .all(|c| c.is_ascii_hexdigit() || c == '-')
    {
      return false;
    }
    let lower = s.to_ascii_lowercase();
    // version 4 形态：第 13 个 hex 位是 '4'；variant：第 17 个 hex 位是 8/9/a/b
    lower.as_bytes()[14] == b'4' && matches!(lower.as_bytes()[19], b'8' | b'9' | b'a' | b'b')
  }

  /// v34：跨语言参考向量（Python hashlib.sha256 独立实现算出），确保 Rust 实现与之逐字节一致。
  #[test]
  fn device_uuid_matches_reference_vectors() {
    assert_eq!(
      derive_device_uuid("cue", "11111111-1111-4111-8111-111111111111", 123456),
      "fef80a3a-ae7f-4a40-888d-6c5fa0d747d4"
    );
    assert_eq!(
      derive_device_uuid("cue", "22222222-2222-4222-8222-222222222222", 123456),
      "1441be14-506a-4b19-bfa4-0f77f49247a3"
    );
    assert_eq!(
      derive_device_uuid("cue", "11111111-1111-4111-8111-111111111111", 654321),
      "37523f31-4630-45f8-839d-a12bb4ff876c"
    );
    assert_eq!(
      derive_device_uuid("dot", "11111111-1111-4111-8111-111111111111", 123456),
      "7855c716-c981-46c6-aedb-e1e2f0730f65"
    );
    assert_eq!(
      derive_device_uuid_from_token("cue", "tok_abc"),
      "c37f84c6-cf7a-4b5b-ae66-1a3536d61dcb"
    );
  }

  #[test]
  fn device_uuid_is_deterministic_and_well_formed() {
    let a1 = derive_device_uuid("cue", "11111111-1111-4111-8111-111111111111", 123456);
    let a2 = derive_device_uuid("cue", "11111111-1111-4111-8111-111111111111", 123456);
    assert_eq!(a1, a2, "同一 uuid + FP # 必须得到同一个固定值");
    assert!(is_uuid_v4_shape(&a1), "派生结果应为标准 UUID 文本: {a1}");
  }

  #[test]
  fn device_uuid_is_unique_per_account_kind_and_fp() {
    let uuid_a = "11111111-1111-4111-8111-111111111111";
    let uuid_b = "22222222-2222-4222-8222-222222222222";
    let a = derive_device_uuid("cue", uuid_a, 123456);
    let b = derive_device_uuid("cue", uuid_b, 123456);
    let c = derive_device_uuid("cue", uuid_a, 654321);
    let d = derive_device_uuid("dot", uuid_a, 123456);
    let e = derive_device_uuid("cue", uuid_a, 123456);
    let mut all = vec![a, b, c, d, e];
    all.sort();
    all.dedup();
    assert_eq!(all.len(), 4, "不同账号 / 不同 FP # / 不同 kind 必须互不相同，同输入相同");
  }

  #[test]
  fn device_uuid_is_unique_across_many_accounts() {
    let mut seen = std::collections::HashSet::new();
    for i in 0..200u32 {
      let uuid = format!("acc-{i:04}-uuid");
      let seed = 10_000 + i * 7919;
      let id = derive_device_uuid("cue", &uuid, seed);
      assert!(is_uuid_v4_shape(&id));
      assert!(seen.insert(id), "200 个账号的派生设备号不能碰撞");
    }
  }

  #[test]
  fn token_fallback_is_deterministic_and_not_random() {
    let t1 = derive_device_uuid_from_token("cue", "tok_abc");
    let t2 = derive_device_uuid_from_token("cue", "tok_abc");
    let t3 = derive_device_uuid_from_token("cue", "tok_xyz");
    assert_eq!(t1, t2);
    assert_ne!(t1, t3);
    assert!(is_uuid_v4_shape(&t1));
  }

  #[test]
  fn profile_dir_uuid_round_trip() {
    let p = Path::new("/tmp/.app/profiles/11111111-1111-4111-8111-111111111111");
    assert_eq!(
      account_uuid_from_profile_dir(p),
      "11111111-1111-4111-8111-111111111111"
    );
  }
}
