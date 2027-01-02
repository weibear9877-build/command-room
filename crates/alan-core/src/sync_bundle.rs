use crate::platform::ImportedCookieSpec;
use crate::storage::{
  now_ms, AccountRecord, BrowserBridgeConfig, ChatMediaKinds, CloudSyncProvider, ComputerUseSettings,
  CueDirectChatRecord, CustomProviderRecord, ExternalAgentRecord, GroupChatRecord,
  ImChannelConfig, LocalGatewayConfig, LocalMcpServerConfig, McpServerConfig, NoteRecord,
  PromptTemplate, ProxyPool, RelayProxyConfig, SyncContentSelection, WebDavConfig,
};
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::engine::general_purpose::{STANDARD as B64, URL_SAFE_NO_PAD};
use base64::Engine;
use hmac::{Hmac, Mac};
use pbkdf2::pbkdf2_hmac;
use qrcode::render::svg as qr_svg;
use qrcode::QrCode;
use rand::rngs::OsRng;
use rand::RngCore;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::{Mutex as StdMutex, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use url::Url;

pub const SYNC_BUNDLE_MAGIC: &str = "MAAM_SYNC";
pub const SYNC_BUNDLE_VERSION: u32 = 1;
pub const SYNC_BUNDLE_GZIP_VERSION: u32 = 2;
pub const PBKDF2_ITERATIONS: u32 = 120_000;
pub const MAX_SYNC_BODY_BYTES: usize = 128 * 1024 * 1024;
const SYNC_BUNDLE_GZIP_THRESHOLD_BYTES: usize = 8 * 1024 * 1024;
const MAX_SYNC_DECOMPRESSED_BYTES: usize = 256 * 1024 * 1024;
pub const MAX_RELAY_BODY_BYTES: usize = 2 * 1024 * 1024;
pub const OFFICIAL_RELAY_URL: &str = match option_env!("MAAM_RELAY_URL") {
  Some(v) => v,
  None => "",
};
type _HmacCheck = Hmac<Sha256>;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncAppPreferences {
  #[serde(default)]
  pub minimize_to_tray: Option<bool>,
  #[serde(default)]
  pub prevent_sleep: Option<bool>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub global_shortcut: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub ui_zoom_percent: Option<u16>,
  #[serde(default)]
  pub auto_approve: Option<bool>,
  #[serde(default)]
  pub isolate_same_proxy_keep_alive: Option<bool>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub max_warm_desktop_views: Option<u8>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub idle_reclaim_mins: Option<u16>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub silent_sync_interval_mins: Option<u16>,
  #[serde(default)]
  pub enable_protocol_transport: Option<bool>,
  #[serde(default)]
  pub reply_notification_enabled: Option<bool>,
  #[serde(default)]
  pub reply_sound_enabled: Option<bool>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub reply_sound_preset: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub reply_sound_volume: Option<u8>,
  #[serde(default)]
  pub notify_only_when_background: Option<bool>,
  #[serde(default)]
  pub ai_note_access_enabled: Option<bool>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub translation_engine: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub translation_target_lang: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub translation_secondary_lang: Option<String>,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub translation_muse_uuids: Vec<String>,
  /// v35.4（M4）：每平台「浏览器启动语言」（providerId → "en" | "system"），随全量配置一起同步 / 恢复。
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub provider_launch_lang: Option<BTreeMap<String, String>>,
  /// v36：每平台「浏览器环境」（providerId → 手机预设 / 手动微调），随全量配置一起同步 / 恢复。
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub provider_browser_env: Option<BTreeMap<String, crate::storage::BrowserEnvConfig>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncAppConfigBundle {
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub computer_use: Option<ComputerUseSettings>,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub mcp_servers: Vec<McpServerConfig>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub local_mcp: Option<LocalMcpServerConfig>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub local_gateway: Option<LocalGatewayConfig>,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub im_channels: Vec<ImChannelConfig>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub browser_bridge: Option<BrowserBridgeConfig>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub relay_proxy: Option<RelayProxyConfig>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub preferences: Option<SyncAppPreferences>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncBundlePayload {
  pub schema_version: u32,
  pub exported_at_ms: u64,
  pub source_platform: String,
  pub accounts: Vec<AccountRecord>,
  #[serde(default)]
  pub account_cookies: BTreeMap<String, Vec<ImportedCookieSpec>>,
  #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
  pub dot_oauth_credentials: BTreeMap<String, crate::protocol_dot::DotOAuthCredentials>,
  /// 各账号自定义指纹种子（uuid → seed），对应资料目录下的 fp-chromium/.fp_seed_override。
  #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
  pub fp_seeds: BTreeMap<String, u32>,
  #[serde(default)]
  pub group_chats: Vec<GroupChatRecord>,
  #[serde(default)]
  pub external_agents: Vec<ExternalAgentRecord>,
  /// v35：本地协议单聊记录（原 `cueDirectChats` 字段改名为 `directChats` 并兼容旧包；
  /// 只包含协议聊天库，绝不涉及任何网页聊天）。
  #[serde(default, rename = "directChats", alias = "cueDirectChats")]
  pub direct_chats: Vec<CueDirectChatRecord>,
  #[serde(default)]
  pub custom_providers: Vec<CustomProviderRecord>,
  #[serde(default)]
  pub prompt_templates: Vec<PromptTemplate>,
  #[serde(default)]
  pub notes: Vec<NoteRecord>,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub proxy_pools: Vec<ProxyPool>,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub provider_order: Vec<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub app_config: Option<SyncAppConfigBundle>,
  /// v35：电脑端当前指纹内核真实版本（如 `159.0.8154.59`）。iOS 导入后持久化到本地，
  /// 并由 `protocol_identity` / `fp_browser` 优先用于协议请求头（User-Agent / sec-ch-ua*），
  /// 保证手机端与电脑端发往各协议平台的请求头一字不差。
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub synced_chrome_version: Option<String>,
  /// v35：电脑端已授权的 Google Drive 同步配置（仅在电脑端配置过 Google Drive 同步时出现），
  /// 方便 iOS 无需打开网页授权就能直接拉取/上传谷歌云盘同步包。
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub synced_google_drive: Option<SyncedGoogleDriveConfig>,
  /// v35.2：随同步包内嵌的小体积本地附件（key = 媒体缓存文件名 local_path，值 = 附件元数据 + base64 原文）。
  /// Cloudflare 实时同步打包时把电脑端本地上传的图片/文档（单个 ≤ 4MB）一并带给手机端，
  /// 接收端写入本地媒体缓存目录，破解此前只传直链不传本地原文件的限制。
  #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
  pub sync_media_blobs: BTreeMap<String, SyncMediaBlob>,
  /// v36：Pickle 「电脑端唯一主人 + 同步短票」：电脑端把当前有效的 5 分钟 access_jwt 等随包带给 iOS；
  /// 绝不包含一次性的 `login_session_token`（ls_…）刷新链。
  #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
  pub pickle_short_tickets: BTreeMap<String, crate::storage::PickleShortTicket>,
  /// v36.2：生成这份同步包时发送端的 6 项内容勾选（接收端据此只合并发送端真正带上的内容类别；
  /// 旧版同步包没有该字段 → 视为全部勾选，行为与旧版一致）。
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub sync_selection: Option<SyncContentSelection>,
  /// V1.1.23（第 5 项）：内置纯协议隔离邮箱（Outlook / Gmail / 自定义 IMAP）账号与令牌，
  /// 随同步包从电脑端带给手机端（整包仍由同步口令 AES-256-GCM 加密，不落明文）。
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub mail_accounts: Vec<crate::mailbox::MailAccount>,
  #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
  pub mail_secrets: BTreeMap<String, crate::mailbox::MailSecret>,
}

/// v35.2：随同步包内嵌的小体积本地附件（整包仍由同步口令 AES-256-GCM 加密）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncMediaBlob {
  #[serde(default)]
  pub sha256: String,
  #[serde(default)]
  pub mime_type: Option<String>,
  #[serde(default)]
  pub name: Option<String>,
  #[serde(default)]
  pub size_bytes: u64,
  #[serde(default)]
  pub data_base64: String,
}

/// v35：随同步包携带的电脑端 Google Drive 同步配置（整体仍由同步口令 AES-256-GCM 加密）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncedGoogleDriveConfig {
  #[serde(default)]
  pub client_id: String,
  #[serde(default)]
  pub client_secret: String,
  #[serde(default)]
  pub refresh_token: String,
  #[serde(default)]
  pub filename: String,
  #[serde(default)]
  pub slot_id: String,
  #[serde(default)]
  pub sync_passphrase: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EncryptedSyncEnvelope {
  pub magic: String,
  pub version: u32,
  pub kdf: String,
  pub iterations: u32,
  pub cipher: String,
  pub salt_b64: String,
  pub nonce_b64: String,
  pub ciphertext_b64: String,
  pub created_at_ms: u64,
  pub source_platform: String,
  pub account_count: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportSyncBundleResponse {
  pub filename: String,
  pub saved_path: Option<String>,
  pub download_id: Option<u64>,
  pub bundle_json: String,
  pub account_count: usize,
  pub cookie_account_count: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncImportSummary {
  pub added_accounts: usize,
  pub updated_accounts: usize,
  pub imported_cookie_accounts: usize,
  pub skipped_cookie_accounts: usize,
  pub merged_groups: usize,
  pub merged_external_agents: usize,
  #[serde(default)]
  pub merged_proxy_pools: usize,
  #[serde(default)]
  pub merged_mcp_servers: usize,
  #[serde(default)]
  pub restored_app_config: bool,
  /// v35：本次导入后生效的电脑端指纹内核版本（iOS 沿用为协议请求头版本）。
  #[serde(default)]
  pub synced_chrome_version: Option<String>,
  /// v35：是否从同步包中采纳了电脑端的 Google Drive 授权配置。
  #[serde(default)]
  pub adopted_google_drive: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LanSyncShareInfo {
  pub mode: String,
  pub relay_url: Option<String>,
  pub address: String,
  pub passphrase: String,
  pub sync_uri: String,
  pub qr_svg: String,
  pub expires_at_ms: u64,
  pub max_downloads: usize,
  pub account_count: usize,
  pub cookie_account_count: usize,
}

#[derive(Debug, Clone)]
pub struct ActiveRelayDrop {
  pub relay_url: String,
  pub channel_id: String,
  pub delete_token: String,
}

pub struct PreparedRelayDrop {
  pub channel_id: String,
  pub delete_token: String,
  pub upload_json: String,
  pub sync_uri: String,
  pub qr_svg: String,
  pub expires_at_ms: u64,
  pub max_downloads: usize,
}

#[derive(Debug)]
pub struct ParsedRelayTarget {
  pub relay_base_url: String,
  pub channel_id: String,
  pub key: [u8; 32],
  pub claim_token: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RelayDropUploadBody {
  id: String,
  nonce: String,
  ciphertext: String,
  token_hash: String,
  delete_token_hash: String,
  ttl_secs: u64,
  max_downloads: usize,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RelayDropDownloadBody {
  nonce: String,
  ciphertext: String,
}

pub struct LanServerStarted {
  pub address: String,
  pub sync_uri: String,
  pub qr_svg: String,
  pub expires_at_ms: u64,
  pub max_downloads: usize,
  pub cancel_tx: oneshot::Sender<()>,
}

pub fn validate_sync_passphrase(raw: &str) -> Result<String, String> {
  let trimmed = raw.trim();
  if trimmed.chars().count() < 4 {
    return Err("同步口令至少需要 4 个字符".to_string());
  }
  if trimmed.len() > 256 {
    return Err("同步口令长度不能超过 256 字节".to_string());
  }
  Ok(trimmed.to_string())
}

/// v35.2：新设 / 修改同步口令的强度校验（至少 10 个字符、不能是纯数字、不能全部是同一个字符）。
/// 注意：解密、连接既有房间、旧口令兼容仍走 `validate_sync_passphrase`（至少 4 个字符），
/// 保证用户现有房间与旧备份不断连。
pub fn validate_sync_passphrase_strong(raw: &str) -> Result<String, String> {
  let trimmed = raw.trim();
  if trimmed.chars().count() < 10 {
    return Err("同步口令至少需要 10 个字符（建议字母 + 数字混合，不能是纯数字）".to_string());
  }
  let trimmed = validate_sync_passphrase(trimmed)?;
  if trimmed.chars().all(|c| c.is_ascii_digit()) {
    return Err("同步口令不能是纯数字，请混入字母或符号（至少 10 个字符）".to_string());
  }
  let first = trimmed.chars().next().unwrap_or(' ');
  if trimmed.chars().all(|c| c == first) {
    return Err("同步口令过于简单（不能全部是同一个字符），请至少 10 个字符".to_string());
  }
  Ok(trimmed)
}

pub fn encrypt_sync_bundle(payload: &SyncBundlePayload, passphrase: &str) -> Result<String, String> {
  let pass = validate_sync_passphrase(passphrase)?;
  let raw_json = serde_json::to_vec(payload).map_err(|e| format!("序列化同步数据失败: {e}"))?;
  let (plaintext, bundle_version) = if raw_json.len() > SYNC_BUNDLE_GZIP_THRESHOLD_BYTES {
    use std::io::Write as _;
    let mut enc = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    if enc.write_all(&raw_json).is_ok() {
      match enc.finish() {
        Ok(gz) if gz.len() < raw_json.len() => (gz, SYNC_BUNDLE_GZIP_VERSION),
        _ => (raw_json, SYNC_BUNDLE_VERSION),
      }
    } else {
      (raw_json, SYNC_BUNDLE_VERSION)
    }
  } else {
    (raw_json, SYNC_BUNDLE_VERSION)
  };

  let mut salt = [0u8; 16];
  let mut nonce_bytes = [0u8; 12];
  OsRng.fill_bytes(&mut salt);
  OsRng.fill_bytes(&mut nonce_bytes);

  let mut key = [0u8; 32];
  pbkdf2_hmac::<Sha256>(pass.as_bytes(), &salt, PBKDF2_ITERATIONS, &mut key);

  let cipher = Aes256Gcm::new_from_slice(&key).map_err(|_| "初始化加密器失败".to_string())?;
  let nonce = Nonce::from_slice(&nonce_bytes);
  let ciphertext = cipher
    .encrypt(nonce, plaintext.as_ref())
    .map_err(|_| "加密同步数据失败".to_string())?;

  let env = EncryptedSyncEnvelope {
    magic: SYNC_BUNDLE_MAGIC.to_string(),
    version: bundle_version,
    kdf: "pbkdf2-sha256".to_string(),
    iterations: PBKDF2_ITERATIONS,
    cipher: "aes-256-gcm".to_string(),
    salt_b64: B64.encode(salt),
    nonce_b64: B64.encode(nonce_bytes),
    ciphertext_b64: B64.encode(ciphertext),
    created_at_ms: payload.exported_at_ms,
    source_platform: payload.source_platform.clone(),
    account_count: payload.accounts.len(),
  };

  serde_json::to_string(&env).map_err(|e| format!("生成加密包失败: {e}"))
}

pub fn decrypt_sync_bundle(bundle_json: &str, passphrase: &str) -> Result<SyncBundlePayload, String> {
  let pass = validate_sync_passphrase(passphrase)?;
  let trimmed = bundle_json.trim();
  if trimmed.is_empty() {
    return Err("同步备份内容不能为空".to_string());
  }
  if trimmed.len() > MAX_SYNC_BODY_BYTES {
    return Err("同步备份文件过大".to_string());
  }
  let env: EncryptedSyncEnvelope =
    serde_json::from_str(trimmed).map_err(|_| "同步备份格式无效，请确认使用 .maam 加密文件".to_string())?;
  if env.magic != SYNC_BUNDLE_MAGIC
    || (env.version != SYNC_BUNDLE_VERSION && env.version != SYNC_BUNDLE_GZIP_VERSION)
  {
    return Err("不支持的同步备份版本".to_string());
  }
  if env.cipher != "aes-256-gcm" || env.kdf != "pbkdf2-sha256" {
    return Err("不支持的加密算法".to_string());
  }
  if !(10_000..=1_000_000).contains(&env.iterations) {
    return Err("同步备份加密参数无效".to_string());
  }

  let salt = B64
    .decode(env.salt_b64.trim())
    .map_err(|_| "同步备份数据损坏（salt）".to_string())?;
  let nonce_bytes = B64
    .decode(env.nonce_b64.trim())
    .map_err(|_| "同步备份数据损坏（nonce）".to_string())?;
  let ciphertext = B64
    .decode(env.ciphertext_b64.trim())
    .map_err(|_| "同步备份数据损坏（ciphertext）".to_string())?;
  if nonce_bytes.len() != 12 {
    return Err("同步备份 nonce 长度无效".to_string());
  }

  let mut key = [0u8; 32];
  pbkdf2_hmac::<Sha256>(pass.as_bytes(), &salt, env.iterations, &mut key);
  let cipher = Aes256Gcm::new_from_slice(&key).map_err(|_| "初始化解密器失败".to_string())?;
  let nonce = Nonce::from_slice(&nonce_bytes);
  let plaintext = cipher
    .decrypt(nonce, ciphertext.as_ref())
    .map_err(|_| "同步口令错误或备份文件已损坏".to_string())?;

  let json_bytes = if plaintext.starts_with(&[0x1f, 0x8b]) {
    use std::io::Read as _;
    let dec = flate2::read::GzDecoder::new(plaintext.as_slice());
    let mut out = Vec::new();
    dec
      .take((MAX_SYNC_DECOMPRESSED_BYTES + 1) as u64)
      .read_to_end(&mut out)
      .map_err(|_| "同步备份解压失败".to_string())?;
    if out.len() > MAX_SYNC_DECOMPRESSED_BYTES {
      return Err("同步备份解压后体积过大".to_string());
    }
    out
  } else {
    plaintext
  };

  serde_json::from_slice::<SyncBundlePayload>(&json_bytes)
    .map_err(|_| "同步备份内容解析失败".to_string())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EncryptedEventEnvelope {
  v: u8,
  cipher: String,
  salt_b64: String,
  nonce_b64: String,
  ciphertext_b64: String,
}

fn cached_event_master_key(passphrase: &str, scope: &str) -> [u8; 32] {
  static CACHE: OnceLock<StdMutex<HashMap<(String, String), [u8; 32]>>> = OnceLock::new();
  let map = CACHE.get_or_init(|| StdMutex::new(HashMap::new()));
  let key_id = (passphrase.to_string(), scope.to_string());
  if let Ok(guard) = map.lock() {
    if let Some(hit) = guard.get(&key_id) {
      return *hit;
    }
  }
  let mut master = [0u8; 32];
  let salt_str = format!("maam-ev-master-v1:{scope}");
  pbkdf2_hmac::<Sha256>(
    passphrase.as_bytes(),
    salt_str.as_bytes(),
    PBKDF2_ITERATIONS,
    &mut master,
  );
  if let Ok(mut guard) = map.lock() {
    if guard.len() >= 16 {
      guard.clear();
    }
    guard.insert(key_id, master);
  }
  master
}

fn derive_event_subkey(master: &[u8; 32], salt: &[u8]) -> Result<[u8; 32], String> {
  let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(master)
    .map_err(|_| "初始化事件密钥派生失败".to_string())?;
  mac.update(salt);
  let bytes = mac.finalize().into_bytes();
  let mut out = [0u8; 32];
  out.copy_from_slice(&bytes[..32]);
  Ok(out)
}

pub fn encrypt_sync_event_json<T: Serialize>(
  value: &T,
  passphrase: &str,
  scope: &str,
) -> Result<String, String> {
  let pass = validate_sync_passphrase(passphrase)?;
  let plaintext =
    serde_json::to_vec(value).map_err(|e| format!("序列化增量事件失败: {e}"))?;
  let master = cached_event_master_key(&pass, scope);
  let mut salt = [0u8; 16];
  OsRng.fill_bytes(&mut salt);
  let mut nonce_bytes = [0u8; 12];
  OsRng.fill_bytes(&mut nonce_bytes);
  let subkey = derive_event_subkey(&master, &salt)?;
  let cipher = Aes256Gcm::new_from_slice(&subkey)
    .map_err(|_| "初始化事件加密器失败".to_string())?;
  let nonce = Nonce::from_slice(&nonce_bytes);
  let ciphertext = cipher
    .encrypt(nonce, plaintext.as_ref())
    .map_err(|_| "加密增量事件失败".to_string())?;
  let env = EncryptedEventEnvelope {
    v: 1,
    cipher: "aes-256-gcm".to_string(),
    salt_b64: B64.encode(salt),
    nonce_b64: B64.encode(nonce_bytes),
    ciphertext_b64: B64.encode(ciphertext),
  };
  serde_json::to_string(&env).map_err(|e| format!("编码增量事件失败: {e}"))
}

pub fn decrypt_sync_event_json<T: DeserializeOwned>(
  ciphertext_json: &str,
  passphrase: &str,
  scope: &str,
) -> Result<T, String> {
  let pass = validate_sync_passphrase(passphrase)?;
  let env: EncryptedEventEnvelope = serde_json::from_str(ciphertext_json.trim())
    .map_err(|_| "增量事件密文格式无效".to_string())?;
  if env.v != 1 || env.cipher != "aes-256-gcm" {
    return Err("不支持的增量事件加密版本".to_string());
  }
  let salt = B64
    .decode(env.salt_b64.trim())
    .map_err(|_| "增量事件 salt 损坏".to_string())?;
  let nonce_bytes = B64
    .decode(env.nonce_b64.trim())
    .map_err(|_| "增量事件 nonce 损坏".to_string())?;
  let ciphertext = B64
    .decode(env.ciphertext_b64.trim())
    .map_err(|_| "增量事件密文损坏".to_string())?;
  if nonce_bytes.len() != 12 || salt.len() < 8 {
    return Err("增量事件加密参数长度无效".to_string());
  }
  let master = cached_event_master_key(&pass, scope);
  let subkey = derive_event_subkey(&master, &salt)?;
  let cipher = Aes256Gcm::new_from_slice(&subkey)
    .map_err(|_| "初始化事件解密器失败".to_string())?;
  let nonce = Nonce::from_slice(&nonce_bytes);
  let plaintext = cipher
    .decrypt(nonce, ciphertext.as_ref())
    .map_err(|_| "同步口令不匹配或增量事件已损坏".to_string())?;
  serde_json::from_slice::<T>(&plaintext).map_err(|_| "解析增量事件内容失败".to_string())
}

pub const MAX_SYNC_BLOB_RAW_BYTES: usize = 14 * 1024 * 1024;
/// v35.2：随同步包内嵌的单个本地附件上限（4MB）与整包内嵌总量上限（12MB）。
pub const EMBED_MEDIA_MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
pub const EMBED_MEDIA_MAX_TOTAL_BYTES: u64 = 12 * 1024 * 1024;

pub fn sha256_hex_bytes(bytes: &[u8]) -> String {
  let digest = Sha256::digest(bytes);
  digest.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn encrypt_sync_blob_envelope(
  plaintext: &[u8],
  passphrase: &str,
  scope: &str,
) -> Result<(String, String), String> {
  if plaintext.is_empty() {
    return Err("附件内容为空".to_string());
  }
  if plaintext.len() > MAX_SYNC_BLOB_RAW_BYTES {
    return Err("附件体积超出 14MB 同步上限".to_string());
  }
  let pass = validate_sync_passphrase(passphrase)?;
  let master = cached_event_master_key(&pass, scope);
  let plain_hash = Sha256::digest(plaintext);
  let salt_full = derive_event_subkey(&master, &[b"salt:", plain_hash.as_slice()].concat())?;
  let mut salt = [0u8; 16];
  salt.copy_from_slice(&salt_full[..16]);
  let subkey = derive_event_subkey(&master, &salt)?;
  let nonce_full = derive_event_subkey(&subkey, &[b"nonce:", plain_hash.as_slice()].concat())?;
  let mut nonce_bytes = [0u8; 12];
  nonce_bytes.copy_from_slice(&nonce_full[..12]);
  let cipher = Aes256Gcm::new_from_slice(&subkey)
    .map_err(|_| "初始化附件加密器失败".to_string())?;
  let ciphertext = cipher
    .encrypt(Nonce::from_slice(&nonce_bytes), plaintext)
    .map_err(|_| "加密附件失败".to_string())?;
  let env = EncryptedEventEnvelope {
    v: 1,
    cipher: "aes-256-gcm".to_string(),
    salt_b64: B64.encode(salt),
    nonce_b64: B64.encode(nonce_bytes),
    ciphertext_b64: B64.encode(ciphertext),
  };
  let envelope_json =
    serde_json::to_string(&env).map_err(|e| format!("编码加密附件失败: {e}"))?;
  let blob_sha256 = sha256_hex_bytes(envelope_json.as_bytes());
  Ok((blob_sha256, envelope_json))
}

pub fn decrypt_sync_blob_envelope(
  envelope_json: &str,
  passphrase: &str,
  scope: &str,
) -> Result<Vec<u8>, String> {
  let pass = validate_sync_passphrase(passphrase)?;
  let env: EncryptedEventEnvelope = serde_json::from_str(envelope_json.trim())
    .map_err(|_| "同步附件密文格式无效".to_string())?;
  if env.v != 1 || env.cipher != "aes-256-gcm" {
    return Err("不支持的同步附件加密版本".to_string());
  }
  let salt = B64
    .decode(env.salt_b64.trim())
    .map_err(|_| "同步附件 salt 损坏".to_string())?;
  let nonce_bytes = B64
    .decode(env.nonce_b64.trim())
    .map_err(|_| "同步附件 nonce 损坏".to_string())?;
  let ciphertext = B64
    .decode(env.ciphertext_b64.trim())
    .map_err(|_| "同步附件密文损坏".to_string())?;
  if nonce_bytes.len() != 12 || salt.len() < 8 {
    return Err("同步附件加密参数长度无效".to_string());
  }
  let master = cached_event_master_key(&pass, scope);
  let subkey = derive_event_subkey(&master, &salt)?;
  let cipher = Aes256Gcm::new_from_slice(&subkey)
    .map_err(|_| "初始化附件解密器失败".to_string())?;
  cipher
    .decrypt(Nonce::from_slice(&nonce_bytes), ciphertext.as_ref())
    .map_err(|_| "同步口令不匹配或附件密文已损坏".to_string())
}

pub fn generate_lan_pin() -> String {
  let mut buf = [0u8; 4];
  OsRng.fill_bytes(&mut buf);
  let val = 100_000 + (u32::from_le_bytes(buf) % 900_000);
  format!("{val:06}")
}

pub fn derive_lan_token(port: u16, passphrase: &str) -> String {
  let mut hasher = Sha256::new();
  hasher.update(format!("maam-lan-v1:{port}:{}", passphrase.trim()).as_bytes());
  let digest = hasher.finalize();
  digest[..16]
    .iter()
    .map(|b| format!("{b:02x}"))
    .collect::<String>()
}

pub fn render_qr_svg(content: &str) -> Result<String, String> {
  let code =
    QrCode::new(content.as_bytes()).map_err(|e| format!("生成二维码失败: {e}"))?;
  Ok(
    code
      .render::<qr_svg::Color>()
      .min_dimensions(200, 200)
      .quiet_zone(true)
      .dark_color(qr_svg::Color("#0f172a"))
      .light_color(qr_svg::Color("#ffffff"))
      .build(),
  )
}

fn is_usable_lan_ipv4(ip: Ipv4Addr) -> bool {
  ip.is_private()
    && !ip.is_loopback()
    && !ip.is_link_local()
    && !ip.is_unspecified()
    && !ip.is_broadcast()
    && !ip.is_multicast()
}

fn is_virtual_iface_name(name: &str) -> bool {
  let lower = name.trim().to_ascii_lowercase();
  if lower == "lo"
    || (lower.starts_with("lo")
      && lower
        .as_bytes()
        .get(2)
        .is_some_and(|b| b.is_ascii_digit()))
    || (lower.starts_with("ap")
      && lower
        .as_bytes()
        .get(2)
        .is_some_and(|b| b.is_ascii_digit()))
  {
    return true;
  }

  const VIRTUAL_PREFIXES: &[&str] = &[
    "utun", "tun", "tap", "wg", "zt", "br-", "veth", "bridge", "awdl", "llw", "anpi", "pdp_ip",
    "vmnet", "vbox", "ppp", "gif", "stf", "ipsec", "virbr", "feth", "rmnet", "ccmni",
  ];
  if VIRTUAL_PREFIXES.iter().any(|p| lower.starts_with(p)) {
    return true;
  }

  const VIRTUAL_SUBSTRINGS: &[&str] = &[
    "tailscale",
    "zerotier",
    "docker",
    "vethernet",
    "hyper-v",
    "vmware",
    "virtualbox",
    "wsl",
    "clash",
    "mihomo",
    "surge",
    "sing-box",
    "shadowrocket",
    "wintun",
    "wireguard",
    "openvpn",
    "vpn",
    "loopback",
    "pseudo",
    "teredo",
    "isatap",
    "bluetooth",
  ];
  VIRTUAL_SUBSTRINGS.iter().any(|s| lower.contains(s))
}

fn score_lan_candidate(iface_name: &str, ip: Ipv4Addr) -> i32 {
  let lower = iface_name.trim().to_ascii_lowercase();
  let mut score = if matches!(
    lower.as_str(),
    "en0" | "wlan0" | "wi-fi" | "wifi" | "wlan"
  ) {
    110
  } else if (lower.starts_with("en")
    && lower
      .as_bytes()
      .get(2)
      .is_some_and(|b| b.is_ascii_digit()))
    || lower.starts_with("wlan")
    || lower.starts_with("eth")
    || lower.contains("wi-fi")
    || lower.contains("wifi")
    || lower.contains("ethernet")
    || iface_name.contains("以太网")
    || iface_name.contains("本地连接")
  {
    100
  } else {
    20
  };

  let octets = ip.octets();
  score += if octets[0] == 192 && octets[1] == 168 {
    30
  } else if octets[0] == 10 {
    20
  } else if octets[0] == 172 && (16..=31).contains(&octets[1]) {
    10
  } else {
    0
  };
  score
}

fn select_best_lan_ipv4(candidates: &[(&str, Ipv4Addr)]) -> Option<Ipv4Addr> {
  candidates
    .iter()
    .copied()
    .filter(|(name, ip)| !is_virtual_iface_name(name) && is_usable_lan_ipv4(*ip))
    .max_by_key(|(name, ip)| score_lan_candidate(name, *ip))
    .map(|(_, ip)| ip)
}

pub fn detect_lan_ipv4() -> Option<Ipv4Addr> {
  if let Ok(ifaces) = if_addrs::get_if_addrs() {
    let candidates: Vec<(&str, Ipv4Addr)> = ifaces
      .iter()
      .filter(|iface| !iface.is_loopback())
      .filter_map(|iface| match iface.ip() {
        IpAddr::V4(ip) => Some((iface.name.as_str(), ip)),
        IpAddr::V6(_) => None,
      })
      .collect();
    if let Some(ip) = select_best_lan_ipv4(&candidates) {
      return Some(ip);
    }
  }

  for probe in [
    "192.168.1.1:80",
    "192.168.0.1:80",
    "10.0.0.1:80",
    "172.16.0.1:80",
  ] {
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
      if sock.connect(probe).is_ok() {
        if let Ok(SocketAddr::V4(addr)) = sock.local_addr() {
          let ip = *addr.ip();
          if is_usable_lan_ipv4(ip) {
            return Some(ip);
          }
        }
      }
    }
  }
  None
}

fn percent_encode_component(raw: &str) -> String {
  let mut out = String::with_capacity(raw.len());
  for &b in raw.as_bytes() {
    if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
      out.push(b as char);
    } else {
      out.push_str(&format!("%{b:02X}"));
    }
  }
  out
}

fn percent_decode_component(raw: &str) -> String {
  let bytes = raw.as_bytes();
  let mut out = Vec::with_capacity(bytes.len());
  let mut i = 0usize;
  while i < bytes.len() {
    if bytes[i] == b'%' && i + 2 < bytes.len() {
      if let (Some(h), Some(l)) = (
        (bytes[i + 1] as char).to_digit(16),
        (bytes[i + 2] as char).to_digit(16),
      ) {
        out.push(((h << 4) | l) as u8);
        i += 3;
        continue;
      }
    }
    out.push(bytes[i]);
    i += 1;
  }
  String::from_utf8_lossy(&out).to_string()
}

pub fn parse_lan_target(
  raw_address: &str,
  raw_passphrase: &str,
) -> Result<(Ipv4Addr, u16, String), String> {
  let mut addr_str = raw_address.trim().to_string();
  let mut pass_str = raw_passphrase.trim().to_string();

  if let Some((before_hash, frag)) = addr_str.split_once('#') {
    if pass_str.is_empty() && !frag.trim().is_empty() {
      pass_str = percent_decode_component(frag.trim());
    }
    addr_str = before_hash.trim().to_string();
  }

  for prefix in ["maam-sync://", "http://", "https://"] {
    if let Some(rest) = addr_str.strip_prefix(prefix) {
      addr_str = rest.to_string();
      break;
    }
  }
  if let Some((host_port, _)) = addr_str.split_once('/') {
    addr_str = host_port.to_string();
  }
  let (host_str, port_str) = addr_str
    .trim()
    .rsplit_once(':')
    .ok_or_else(|| "请输入有效的局域网同步地址（如 192.168.1.10:52345）".to_string())?;

  let ip: Ipv4Addr = host_str
    .trim()
    .parse()
    .map_err(|_| "仅支持局域网 IPv4 地址".to_string())?;
  if !(ip.is_private() || ip.is_loopback() || ip.is_link_local()) {
    return Err("出于安全考虑，局域网同步仅允许内网或本机 IPv4 地址".to_string());
  }
  let port: u16 = port_str
    .trim()
    .parse()
    .map_err(|_| "同步端口号无效".to_string())?;
  if port == 0 {
    return Err("同步端口号无效".to_string());
  }

  let pass = validate_sync_passphrase(&pass_str)?;
  Ok((ip, port, pass))
}

pub async fn spawn_lan_sync_server(
  encrypted_json: String,
  passphrase: String,
  max_downloads: usize,
  ttl_secs: u64,
) -> Result<LanServerStarted, String> {
  let listener = TcpListener::bind("0.0.0.0:0")
    .await
    .map_err(|e| format!("启动局域网同步服务失败: {e}"))?;
  let port = listener
    .local_addr()
    .map_err(|e| format!("获取同步端口失败: {e}"))?
    .port();
  let ip = detect_lan_ipv4()
    .ok_or_else(|| "未检测到可用的局域网 IPv4 地址，请确认设备已连接 Wi-Fi 或局域网".to_string())?;
  let address = format!("{ip}:{port}");
  let sync_uri = format!("maam-sync://{address}#{}", percent_encode_component(&passphrase));
  let qr_svg = render_qr_svg(&sync_uri)?;
  let expected_token = derive_lan_token(port, &passphrase);
  let expires_at_ms = now_ms() + ttl_secs.saturating_mul(1000);
  let (cancel_tx, mut cancel_rx) = oneshot::channel::<()>();

  let body_bytes = encrypted_json.into_bytes();
  tokio::spawn(async move {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(ttl_secs);
    let mut remaining = max_downloads.max(1);
    let mut bad_attempts = 0usize;

    loop {
      if remaining == 0 || bad_attempts >= 5 {
        break;
      }
      tokio::select! {
        _ = &mut cancel_rx => {
          break;
        }
        _ = tokio::time::sleep_until(deadline) => {
          break;
        }
        accepted = listener.accept() => {
          let Ok((mut stream, _)) = accepted else {
            break;
          };
          let mut buf = [0u8; 4096];
          let read_res = tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buf)).await;
          let Ok(Ok(n)) = read_res else {
            continue;
          };
          if n == 0 {
            continue;
          }
          let req_text = String::from_utf8_lossy(&buf[..n]);
          let mut lines = req_text.lines();
          let first_line = lines.next().unwrap_or("");
          let is_get_sync = first_line.starts_with("GET /sync ") || first_line.starts_with("GET /sync?");
          if !is_get_sync {
            let _ = stream
              .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
              .await;
            continue;
          }
          let mut got_token = String::new();
          for line in lines {
            if let Some((k, v)) = line.split_once(':') {
              if k.trim().eq_ignore_ascii_case("x-sync-token") {
                got_token = v.trim().to_string();
              }
            }
          }
          if got_token != expected_token {
            bad_attempts += 1;
            let _ = stream
              .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
              .await;
            continue;
          }

          let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
            body_bytes.len()
          );
          if stream.write_all(header.as_bytes()).await.is_ok()
            && stream.write_all(&body_bytes).await.is_ok()
          {
            let _ = stream.flush().await;
            remaining = remaining.saturating_sub(1);
          }
        }
      }
    }
  });

  Ok(LanServerStarted {
    address,
    sync_uri,
    qr_svg,
    expires_at_ms,
    max_downloads: max_downloads.max(1),
    cancel_tx,
  })
}

pub async fn fetch_lan_sync_bundle(
  ip: Ipv4Addr,
  port: u16,
  passphrase: &str,
) -> Result<String, String> {
  let token = derive_lan_token(port, passphrase);
  let mut stream = tokio::time::timeout(
    Duration::from_secs(10),
    tokio::net::TcpStream::connect((ip, port)),
  )
  .await
  .map_err(|_| {
    if cfg!(target_os = "android") {
      "连接发送端超时，请确认两台设备在同一局域网且未关闭共享弹窗，并在系统设置中授予Alan“本地网络”权限".to_string()
    } else {
      "连接发送端超时，请确认两台设备在同一局域网且未关闭共享弹窗".to_string()
    }
  })?
  .map_err(|e| {
    if cfg!(target_os = "android") && e.kind() == std::io::ErrorKind::PermissionDenied {
      format!("无法连接到 {ip}:{port}：{e}（请在系统设置中授予Alan“本地网络”权限）")
    } else {
      format!("无法连接到 {ip}:{port}：{e}")
    }
  })?;

  let req = format!(
    "GET /sync HTTP/1.1\r\nHost: {ip}:{port}\r\nX-Sync-Token: {token}\r\nConnection: close\r\n\r\n"
  );
  stream
    .write_all(req.as_bytes())
    .await
    .map_err(|e| format!("发送同步请求失败: {e}"))?;

  let mut raw = Vec::new();
  let mut chunk = [0u8; 8192];
  loop {
    let n = tokio::time::timeout(Duration::from_secs(20), stream.read(&mut chunk))
      .await
      .map_err(|_| "接收同步数据超时".to_string())?
      .map_err(|e| format!("读取同步数据失败: {e}"))?;
    if n == 0 {
      break;
    }
    if raw.len() + n > MAX_SYNC_BODY_BYTES + 16384 {
      return Err("同步数据体积超出限制".to_string());
    }
    raw.extend_from_slice(&chunk[..n]);
  }

  let sep = raw
    .windows(4)
    .position(|w| w == b"\r\n\r\n")
    .ok_or_else(|| "收到无效的局域网同步响应".to_string())?;
  let head = String::from_utf8_lossy(&raw[..sep]);
  let status_line = head.lines().next().unwrap_or("");
  if status_line.contains(" 403 ") {
    return Err("同步口令不正确，请核对后重试".to_string());
  }
  if !status_line.contains(" 200 ") {
    return Err(format!("发送端拒绝或已停止共享（{status_line}）"));
  }
  let body = std::str::from_utf8(&raw[sep + 4..])
    .map_err(|_| "同步响应编码无效".to_string())?
    .trim()
    .to_string();
  if body.is_empty() {
    return Err("同步响应为空".to_string());
  }
  Ok(body)
}

pub fn official_relay_url() -> Option<String> {
  let trimmed = OFFICIAL_RELAY_URL.trim();
  if trimmed.is_empty() {
    None
  } else {
    Some(trimmed.trim_end_matches('/').to_string())
  }
}

pub fn normalize_relay_base_url(raw: &str) -> Result<String, String> {
  let candidate = raw.trim();
  let effective = if candidate.is_empty() {
    OFFICIAL_RELAY_URL.trim()
  } else {
    candidate
  };
  if effective.is_empty() {
    return Err("请先填写 Cloudflare Worker 中转地址（https://...）".to_string());
  }
  let parsed = Url::parse(effective).map_err(|_| "中转服务地址格式无效".to_string())?;
  if parsed.scheme() != "https" {
    return Err("出于安全考虑，加密中转通道仅支持 HTTPS 地址".to_string());
  }
  if !parsed.username().is_empty() || parsed.password().is_some() {
    return Err("中转服务地址不能包含认证凭据".to_string());
  }
  if parsed.query().is_some() || parsed.fragment().is_some() {
    return Err("中转服务地址不应包含查询参数或片段".to_string());
  }
  let host = parsed
    .host_str()
    .map(str::trim)
    .filter(|h| !h.is_empty())
    .ok_or_else(|| "中转服务地址缺少域名".to_string())?;
  let lower_host = host.to_ascii_lowercase();
  if lower_host == "localhost" || lower_host.ends_with(".local") {
    return Err("中转服务地址必须是公网 HTTPS 域名".to_string());
  }
  if let Ok(ip) = host.parse::<IpAddr>() {
    match ip {
      IpAddr::V4(v4) => {
        if v4.is_loopback() || v4.is_private() || v4.is_link_local() || v4.is_unspecified() {
          return Err("中转服务地址必须是公网 HTTPS 域名".to_string());
        }
      }
      IpAddr::V6(v6) => {
        if v6.is_loopback() || v6.is_unspecified() {
          return Err("中转服务地址必须是公网 HTTPS 域名".to_string());
        }
      }
    }
  }
  Ok(parsed.as_str().trim_end_matches('/').to_string())
}

fn sha256_hex(input: &[u8]) -> String {
  let mut hasher = Sha256::new();
  hasher.update(input);
  let digest = hasher.finalize();
  digest.iter().map(|b| format!("{b:02x}")).collect::<String>()
}

fn random_hex(len_bytes: usize) -> String {
  let mut buf = vec![0u8; len_bytes];
  OsRng.fill_bytes(&mut buf);
  buf.iter().map(|b| format!("{b:02x}")).collect::<String>()
}

fn random_b64url(len_bytes: usize) -> String {
  let mut buf = vec![0u8; len_bytes];
  OsRng.fill_bytes(&mut buf);
  URL_SAFE_NO_PAD.encode(&buf)
}

pub fn prepare_relay_drop(
  payload: &SyncBundlePayload,
  relay_base_url: &str,
  max_downloads: usize,
  ttl_secs: u64,
) -> Result<PreparedRelayDrop, String> {
  let base_url = normalize_relay_base_url(relay_base_url)?;
  let plaintext = serde_json::to_vec(payload).map_err(|e| format!("序列化同步数据失败: {e}"))?;

  let mut key = [0u8; 32];
  let mut nonce_bytes = [0u8; 12];
  OsRng.fill_bytes(&mut key);
  OsRng.fill_bytes(&mut nonce_bytes);

  let cipher = Aes256Gcm::new_from_slice(&key).map_err(|_| "初始化加密器失败".to_string())?;
  let nonce = Nonce::from_slice(&nonce_bytes);
  let ciphertext = cipher
    .encrypt(nonce, plaintext.as_ref())
    .map_err(|_| "端到端加密同步数据失败".to_string())?;

  let channel_id = random_hex(16);
  let claim_token = random_b64url(16);
  let delete_token = random_b64url(16);
  let ttl = ttl_secs.clamp(30, 300);
  let max_dl = max_downloads.clamp(1, 3);

  let upload = RelayDropUploadBody {
    id: channel_id.clone(),
    nonce: URL_SAFE_NO_PAD.encode(nonce_bytes),
    ciphertext: B64.encode(ciphertext),
    token_hash: sha256_hex(claim_token.as_bytes()),
    delete_token_hash: sha256_hex(delete_token.as_bytes()),
    ttl_secs: ttl,
    max_downloads: max_dl,
  };
  let upload_json =
    serde_json::to_string(&upload).map_err(|e| format!("生成加密中转负载失败: {e}"))?;
  if upload_json.len() > MAX_RELAY_BODY_BYTES {
    return Err("同步数据加密后超过 2 MB 中转限制，请改用「加密备份文件」导出同步".to_string());
  }

  let key_b64 = URL_SAFE_NO_PAD.encode(key);
  let sync_uri = format!(
    "maam-sync://relay/{channel_id}?u={}#{key_b64}.{claim_token}",
    percent_encode_component(&base_url)
  );
  let qr_svg = render_qr_svg(&sync_uri)?;
  let expires_at_ms = now_ms() + ttl.saturating_mul(1000);

  Ok(PreparedRelayDrop {
    channel_id,
    delete_token,
    upload_json,
    sync_uri,
    qr_svg,
    expires_at_ms,
    max_downloads: max_dl,
  })
}

pub fn is_relay_sync_uri(raw: &str) -> bool {
  raw.trim().starts_with("maam-sync://relay/")
}

pub fn parse_relay_target(
  raw_address: &str,
  raw_fragment: &str,
) -> Result<ParsedRelayTarget, String> {
  let mut addr_str = raw_address.trim().to_string();
  let mut frag_str = raw_fragment.trim().to_string();

  if let Some((before_hash, hash_part)) = addr_str.split_once('#') {
    if frag_str.is_empty() && !hash_part.trim().is_empty() {
      frag_str = percent_decode_component(hash_part.trim());
    }
    addr_str = before_hash.trim().to_string();
  }

  let rest = addr_str
    .strip_prefix("maam-sync://relay/")
    .ok_or_else(|| "中转同步串格式无效".to_string())?;
  let (id_part, query_part) = match rest.split_once('?') {
    Some((id, q)) => (id.trim(), Some(q.trim())),
    None => (rest.trim(), None),
  };

  if !(24..=64).contains(&id_part.len())
    || !id_part.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
  {
    return Err("中转通道 ID 无效".to_string());
  }

  let mut raw_u = String::new();
  if let Some(q) = query_part {
    for pair in q.split('&') {
      if let Some((k, v)) = pair.split_once('=') {
        if k.trim() == "u" {
          raw_u = percent_decode_component(v.trim());
          break;
        }
      }
    }
  }
  let relay_base_url = normalize_relay_base_url(&raw_u)?;

  let (key_b64, claim_token) = frag_str
    .trim()
    .split_once('.')
    .ok_or_else(|| "中转密钥片段无效或缺失，无法端到端解密".to_string())?;
  let key_vec = URL_SAFE_NO_PAD
    .decode(key_b64.trim())
    .map_err(|_| "端到端加密密钥损坏".to_string())?;
  let key: [u8; 32] = key_vec
    .try_into()
    .map_err(|_| "端到端加密密钥长度无效".to_string())?;
  let token = claim_token.trim();
  if token.is_empty() || token.len() > 256 {
    return Err("中转取件令牌无效".to_string());
  }

  Ok(ParsedRelayTarget {
    relay_base_url,
    channel_id: id_part.to_string(),
    key,
    claim_token: token.to_string(),
  })
}

pub fn decrypt_relay_drop(response_json: &str, key: &[u8; 32]) -> Result<SyncBundlePayload, String> {
  let drop: RelayDropDownloadBody =
    serde_json::from_str(response_json.trim()).map_err(|_| "中转响应格式无效".to_string())?;
  let nonce_vec = URL_SAFE_NO_PAD
    .decode(drop.nonce.trim())
    .map_err(|_| "中转密文 nonce 损坏".to_string())?;
  if nonce_vec.len() != 12 {
    return Err("中转密文 nonce 长度无效".to_string());
  }
  let ciphertext = B64
    .decode(drop.ciphertext.trim())
    .map_err(|_| "中转密文数据损坏".to_string())?;

  let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| "初始化解密器失败".to_string())?;
  let nonce = Nonce::from_slice(&nonce_vec);
  let plaintext = cipher
    .decrypt(nonce, ciphertext.as_ref())
    .map_err(|_| "端到端解密失败：密钥不匹配或密文已被篡改".to_string())?;

  serde_json::from_slice::<SyncBundlePayload>(&plaintext)
    .map_err(|_| "解密后同步数据解析失败".to_string())
}

async fn relay_http_request(
  app: &tauri::AppHandle,
  method: &str,
  url: &str,
  headers: HashMap<String, String>,
  body: Option<String>,
) -> Result<(u16, String), String> {
  #[cfg(desktop)]
  {
    let _ = app;
    let client = crate::platform::new_reqwest_client_builder()
      .user_agent("MultiAgentAccountManager/0.2")
      .https_only(true)
      .redirect(reqwest::redirect::Policy::none())
      .connect_timeout(Duration::from_secs(15))
      .timeout(Duration::from_secs(25))
      .build()
      .map_err(|e| format!("初始化中转请求失败: {e}"))?;
    let mut req = match method {
      "POST" => client.post(url),
      "DELETE" => client.delete(url),
      _ => client.get(url),
    };
    for (k, v) in headers {
      req = req.header(&k, v);
    }
    if let Some(payload) = body {
      req = req.body(payload);
    }
    let resp = req
      .send()
      .await
      .map_err(|e| format!("连接加密中转通道失败: {e}"))?;
    let status = resp.status().as_u16();
    let text = resp
      .text()
      .await
      .map_err(|e| format!("读取中转响应失败: {e}"))?;
    Ok((status, text))
  }
  #[cfg(mobile)]
  {
    let resp = crate::platform::mobile::http_request(app, method, url, headers, body).await?;
    Ok((resp.status, resp.body))
  }
}

pub async fn upload_relay_drop(
  app: &tauri::AppHandle,
  relay_base_url: &str,
  upload_json: String,
) -> Result<(), String> {
  let url = format!("{relay_base_url}/v1/drop");
  let mut headers = HashMap::new();
  headers.insert("Content-Type".to_string(), "application/json".to_string());
  let (status, body) = relay_http_request(app, "POST", &url, headers, Some(upload_json)).await?;
  if !(200..300).contains(&status) {
    return Err(format!("上传加密中转通道失败（HTTP {status}）：{body}"));
  }
  Ok(())
}

pub async fn fetch_relay_drop(
  app: &tauri::AppHandle,
  target: &ParsedRelayTarget,
) -> Result<String, String> {
  let url = format!("{}/v1/drop/{}", target.relay_base_url, target.channel_id);
  let mut headers = HashMap::new();
  headers.insert("X-Relay-Token".to_string(), target.claim_token.clone());
  let (status, body) = relay_http_request(app, "GET", &url, headers, None).await?;
  match status {
    200..=299 => Ok(body),
    404 => Err("该中转同步码已过期、已被拉取销毁或不存在".to_string()),
    403 => Err("中转取件凭证无效或已超过尝试次数上限".to_string()),
    _ => Err(format!("中转服务异常（HTTP {status}）")),
  }
}

pub async fn delete_relay_drop(
  app: &tauri::AppHandle,
  active: &ActiveRelayDrop,
) -> Result<(), String> {
  let url = format!("{}/v1/drop/{}", active.relay_url, active.channel_id);
  let mut headers = HashMap::new();
  headers.insert("X-Relay-Token".to_string(), active.delete_token.clone());
  let (status, _) = relay_http_request(app, "DELETE", &url, headers, None).await?;
  if status == 404 || (200..300).contains(&status) {
    Ok(())
  } else {
    Err(format!("销毁中转暂存失败（HTTP {status}）"))
  }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudSyncRequestConfig {
  #[serde(default)]
  pub provider: CloudSyncProvider,
  #[serde(default)]
  pub url: String,
  #[serde(default)]
  pub username: String,
  #[serde(default)]
  pub password: String,
  #[serde(default)]
  pub filename: Option<String>,
  #[serde(default)]
  pub auth_header_name: String,
  #[serde(default)]
  pub auth_token: String,
  #[serde(default)]
  pub gist_id: String,
  #[serde(default)]
  pub slot_id: String,
  #[serde(default = "default_true_flag")]
  pub sync_realtime_enabled: bool,
  #[serde(default)]
  pub gdrive_client_id: String,
  #[serde(default)]
  pub gdrive_client_secret: String,
  #[serde(default)]
  pub gdrive_refresh_token: String,
}

impl CloudSyncRequestConfig {
  pub fn from_webdav_config(cfg: &WebDavConfig) -> Self {
    Self {
      provider: cfg.provider,
      url: cfg.url.clone(),
      username: cfg.username.clone(),
      password: cfg.password.clone(),
      filename: Some(cfg.filename.clone()),
      auth_header_name: cfg.auth_header_name.clone(),
      auth_token: cfg.auth_token.clone(),
      gist_id: cfg.gist_id.clone(),
      slot_id: cfg.slot_id.clone(),
      sync_realtime_enabled: cfg.sync_realtime_enabled,
      gdrive_client_id: cfg.gdrive_client_id.clone(),
      gdrive_client_secret: cfg.gdrive_client_secret.clone(),
      gdrive_refresh_token: cfg.gdrive_refresh_token.clone(),
    }
  }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudSyncTestResult {
  pub ok: bool,
  pub remote_url: String,
  pub file_exists: bool,
  pub resolved_gist_id: Option<String>,
  pub message: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudSyncPushResult {
  pub remote_url: String,
  pub resolved_gist_id: Option<String>,
  pub account_count: usize,
  pub cookie_account_count: usize,
  pub size_bytes: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudSyncConfigQrResult {
  pub config_uri: String,
  pub qr_svg: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudSyncSharePayload {
  pub v: u8,
  pub provider: CloudSyncProvider,
  #[serde(default)]
  pub url: String,
  #[serde(default)]
  pub username: String,
  #[serde(default)]
  pub password: String,
  #[serde(default)]
  pub filename: String,
  #[serde(default)]
  pub auth_header_name: String,
  #[serde(default)]
  pub auth_token: String,
  #[serde(default)]
  pub gist_id: String,
  #[serde(default)]
  pub slot_id: String,
  pub sync_passphrase: String,
  #[serde(default = "default_true_flag")]
  pub auto_sync_enabled: bool,
  #[serde(default = "default_true_flag")]
  pub auto_pull_on_startup: bool,
  #[serde(default = "default_true_flag")]
  pub auto_push_on_auth: bool,
  #[serde(default = "default_true_flag")]
  pub auto_pull_on_resume: bool,
  #[serde(default = "default_interval_flag")]
  pub auto_push_interval_mins: u16,
  #[serde(default)]
  pub auto_include_proxy: bool,
  #[serde(default = "default_true_flag")]
  pub sync_realtime_enabled: bool,
  #[serde(default)]
  pub gdrive_client_id: String,
  #[serde(default)]
  pub gdrive_client_secret: String,
  #[serde(default)]
  pub gdrive_refresh_token: String,
}

fn default_true_flag() -> bool {
  true
}

fn default_interval_flag() -> u16 {
  10
}

pub const CLOUD_SYNC_CFG_PREFIX: &str = "maam-cloud-cfg://v1/";

#[allow(dead_code)]
pub fn is_cloud_sync_config_uri(raw: &str) -> bool {
  raw.trim().starts_with(CLOUD_SYNC_CFG_PREFIX)
}

pub fn normalize_cloud_filename(raw: Option<&str>) -> String {
  let clean = raw.unwrap_or("").trim().trim_matches('/');
  if clean.is_empty() {
    "maam-sync.maam".to_string()
  } else {
    clean.to_string()
  }
}

pub fn normalize_cloud_slot_id(raw: &str) -> Result<String, String> {
  let trimmed = raw.trim();
  let slot = if trimmed.is_empty() { "default" } else { trimmed };
  if slot.len() > 64
    || !slot
      .bytes()
      .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
  {
    return Err("Cloudflare 槽位名仅支持 1~64 位字母、数字、下划线或连字符".to_string());
  }
  Ok(slot.to_string())
}

pub fn normalize_http_sync_url(raw_url: &str, label: &str) -> Result<String, String> {
  let trimmed = raw_url.trim();
  if trimmed.is_empty() {
    return Err(format!("请填写 {label} 地址"));
  }
  let parsed = Url::parse(trimmed).map_err(|_| format!("{label} 地址格式无效"))?;
  let scheme = parsed.scheme().to_ascii_lowercase();
  let host = parsed
    .host_str()
    .map(str::trim)
    .filter(|h| !h.is_empty())
    .ok_or_else(|| format!("{label} 地址缺少域名或主机"))?;
  let allow_http = scheme == "http" && is_local_or_private_host(host);
  if scheme != "https" && !allow_http {
    return Err(format!("公网 {label} 仅允许使用 HTTPS 地址"));
  }
  if !parsed.username().is_empty() || parsed.password().is_some() {
    return Err(format!("请将鉴权凭据填写在下方令牌栏，不要写在 {label} URL 中"));
  }
  Ok(parsed.as_str().to_string())
}

fn normalize_auth_header_pair(
  raw_header_name: &str,
  raw_token: &str,
) -> Result<Option<(String, String)>, String> {
  let tok = raw_token.trim();
  if tok.is_empty() {
    return Ok(None);
  }
  if tok.contains('\r') || tok.contains('\n') {
    return Err("认证令牌包含非法换行符".to_string());
  }
  let header_name = {
    let trimmed = raw_header_name.trim();
    if trimmed.is_empty() {
      "Authorization".to_string()
    } else {
      if trimmed
        .bytes()
        .any(|b| !(b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
      {
        return Err("自定义认证头名称仅支持字母、数字、- 和 _".to_string());
      }
      trimmed.to_string()
    }
  };
  let value = if header_name.eq_ignore_ascii_case("Authorization") && !tok.contains(' ') {
    format!("Bearer {tok}")
  } else {
    tok.to_string()
  };
  Ok(Some((header_name, value)))
}

pub fn normalize_cloudflare_slot_target(
  raw_url: &str,
  raw_slot: &str,
  raw_token: &str,
) -> Result<(String, String, String), String> {
  let clean_url = normalize_http_sync_url(raw_url, "Cloudflare Worker")?;
  let mut parsed =
    Url::parse(&clean_url).map_err(|_| "Cloudflare Worker 地址格式无效".to_string())?;
  parsed.set_query(None);
  parsed.set_fragment(None);
  let base = parsed.as_str().trim_end_matches('/').to_string();
  let slot = normalize_cloud_slot_id(raw_slot)?;
  let tok = raw_token.trim();
  if tok.chars().count() < 8 || tok.len() > 256 {
    return Err("Cloudflare 同步槽位访问口令至少需要 8 个字符".to_string());
  }
  if tok.contains('\r') || tok.contains('\n') {
    return Err("Cloudflare 访问口令包含非法换行符".to_string());
  }
  Ok((base.clone(), slot.clone(), format!("{base}/v1/cloud/{slot}")))
}

pub fn normalize_github_gist_filename(raw: Option<&str>) -> Result<String, String> {
  let name = normalize_cloud_filename(raw);
  if name.contains('/') || name.contains('\\') || name == "." || name == ".." {
    return Err("GitHub Gist 文件名只能为单级文件名（如 maam-sync.maam）".to_string());
  }
  Ok(name)
}

pub fn normalize_github_gist_id(raw: &str) -> Result<Option<String>, String> {
  let trimmed = raw.trim();
  if trimmed.is_empty() {
    return Ok(None);
  }
  let clean = if let Some(rest) = trimmed.strip_prefix("https://gist.github.com/") {
    rest
      .split('/')
      .filter(|s| !s.is_empty())
      .last()
      .unwrap_or("")
      .trim()
  } else {
    trimmed
  };
  if !(8..=64).contains(&clean.len()) || !clean.bytes().all(|b| b.is_ascii_hexdigit()) {
    return Err("GitHub Gist ID 格式无效（应为十六进制 ID，留空将在首次上传时自动创建）".to_string());
  }
  Ok(Some(clean.to_string()))
}

pub fn validate_cloud_sync_request_config(
  cfg: &CloudSyncRequestConfig,
  require_existing_gist_id: bool,
) -> Result<(), String> {
  match cfg.provider {
    CloudSyncProvider::Webdav => {
      let _ = normalize_webdav_target(&cfg.url, cfg.filename.as_deref())?;
      Ok(())
    }
    CloudSyncProvider::Http => {
      let _ = normalize_http_sync_url(&cfg.url, "HTTP 同步端点")?;
      let _ = normalize_auth_header_pair(&cfg.auth_header_name, &cfg.auth_token)?;
      Ok(())
    }
    CloudSyncProvider::Cloudflare => {
      let _ = normalize_cloudflare_slot_target(&cfg.url, &cfg.slot_id, &cfg.auth_token)?;
      Ok(())
    }
    CloudSyncProvider::GithubGist => {
      let tok = cfg.auth_token.trim();
      if tok.is_empty() || tok.contains('\r') || tok.contains('\n') {
        return Err("请填写有效的 GitHub Token（需包含 gist 权限）".to_string());
      }
      let _ = normalize_github_gist_filename(cfg.filename.as_deref())?;
      let gist_id = normalize_github_gist_id(&cfg.gist_id)?;
      if require_existing_gist_id && gist_id.is_none() {
        return Err("尚未绑定 GitHub Gist ID，请先从源设备上传或填写已有 Gist ID".to_string());
      }
      Ok(())
    }
    CloudSyncProvider::SelfHosted => {
      let _ = crate::self_hosted_sync::normalize_self_hosted_url(&cfg.url)?;
      if require_existing_gist_id && cfg.auth_token.trim().is_empty() {
        return Err("请先登录或注册自建同步账号".to_string());
      }
      Ok(())
    }
    CloudSyncProvider::GoogleDrive => {
      if cfg.gdrive_client_id.trim().is_empty() {
        return Err("请填写 Google OAuth Client ID（桌面应用类型）".to_string());
      }
      let _ = gdrive_sync_filename();
      if require_existing_gist_id && cfg.gdrive_refresh_token.trim().is_empty() {
        return Err("尚未授权登录 Google Drive，请先点击「授权登录 Google Drive」".to_string());
      }
      Ok(())
    }
  }
}

pub fn encode_cloud_sync_config_uri(
  payload: &CloudSyncSharePayload,
) -> Result<CloudSyncConfigQrResult, String> {
  let req_cfg = CloudSyncRequestConfig {
    provider: payload.provider,
    url: payload.url.clone(),
    username: payload.username.clone(),
    password: payload.password.clone(),
    filename: Some(payload.filename.clone()),
    auth_header_name: payload.auth_header_name.clone(),
    auth_token: payload.auth_token.clone(),
    gist_id: payload.gist_id.clone(),
    slot_id: payload.slot_id.clone(),
    sync_realtime_enabled: payload.sync_realtime_enabled,
    gdrive_client_id: payload.gdrive_client_id.clone(),
    gdrive_client_secret: payload.gdrive_client_secret.clone(),
    gdrive_refresh_token: payload.gdrive_refresh_token.clone(),
  };
  validate_cloud_sync_request_config(&req_cfg, true)?;
  let _ = validate_sync_passphrase(&payload.sync_passphrase)?;
  let json = serde_json::to_vec(payload).map_err(|e| format!("序列化云同步配置失败: {e}"))?;
  let encoded = URL_SAFE_NO_PAD.encode(json);
  let config_uri = format!("{CLOUD_SYNC_CFG_PREFIX}{encoded}");
  let qr_svg = render_qr_svg(&config_uri)?;
  Ok(CloudSyncConfigQrResult { config_uri, qr_svg })
}

pub fn decode_cloud_sync_config_uri(raw: &str) -> Result<CloudSyncSharePayload, String> {
  let trimmed = raw.trim();
  let encoded = trimmed
    .strip_prefix(CLOUD_SYNC_CFG_PREFIX)
    .ok_or_else(|| "云同步配置码格式无效（应以 maam-cloud-cfg://v1/ 开头）".to_string())?;
  let bytes = URL_SAFE_NO_PAD
    .decode(encoded.trim())
    .map_err(|_| "云同步配置码编码损坏".to_string())?;
  if bytes.len() > 64 * 1024 {
    return Err("云同步配置码内容过长".to_string());
  }
  let mut payload: CloudSyncSharePayload =
    serde_json::from_slice(&bytes).map_err(|_| "云同步配置码解析失败".to_string())?;
  if payload.v != 1 {
    return Err("不支持的云同步配置码版本".to_string());
  }
  payload.auto_push_interval_mins = payload.auto_push_interval_mins.clamp(1, 1440);
  if payload.filename.trim().is_empty() {
    payload.filename = "maam-sync.maam".to_string();
  }
  let req_cfg = CloudSyncRequestConfig {
    provider: payload.provider,
    url: payload.url.clone(),
    username: payload.username.clone(),
    password: payload.password.clone(),
    filename: Some(payload.filename.clone()),
    auth_header_name: payload.auth_header_name.clone(),
    auth_token: payload.auth_token.clone(),
    gist_id: payload.gist_id.clone(),
    slot_id: payload.slot_id.clone(),
    sync_realtime_enabled: payload.sync_realtime_enabled,
    gdrive_client_id: payload.gdrive_client_id.clone(),
    gdrive_client_secret: payload.gdrive_client_secret.clone(),
    gdrive_refresh_token: payload.gdrive_refresh_token.clone(),
  };
  validate_cloud_sync_request_config(&req_cfg, true)?;
  let _ = validate_sync_passphrase(&payload.sync_passphrase)?;
  Ok(payload)
}

fn build_github_headers(token: &str) -> HashMap<String, String> {
  let mut headers = HashMap::new();
  headers.insert(
    "Authorization".to_string(),
    format!("Bearer {}", token.trim()),
  );
  headers.insert(
    "Accept".to_string(),
    "application/vnd.github+json".to_string(),
  );
  headers.insert(
    "X-GitHub-Api-Version".to_string(),
    "2022-11-28".to_string(),
  );
  headers.insert(
    "User-Agent".to_string(),
    "MultiAgentAccountManager/0.5".to_string(),
  );
  headers
}

#[derive(Debug, Deserialize)]
struct GithubGistFileEntry {
  #[serde(default)]
  content: Option<String>,
  #[serde(default)]
  truncated: bool,
  #[serde(default)]
  raw_url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GithubGistApiResp {
  #[serde(default)]
  id: String,
  #[serde(default)]
  html_url: Option<String>,
  #[serde(default)]
  files: BTreeMap<String, Option<GithubGistFileEntry>>,
}

/// v35.2（Y5）：按请求体大小动态计算 HTTP 总超时（基础 120 秒 + 每 16KB 1 秒，上限 900 秒 = 15 分钟），
/// 避免原先固定 60 秒总超时把 30–50MB 的加密同步包上传/下载截断。
fn sync_http_timeout(body: Option<&String>) -> Duration {
  let extra = body.map(|b| (b.len() as u64) / 16_384).unwrap_or(0);
  Duration::from_secs(120u64.saturating_add(extra).min(900))
}

pub(crate) async fn cloud_http_request(
  app: &tauri::AppHandle,
  method: &str,
  url: &str,
  headers: HashMap<String, String>,
  body: Option<String>,
  allow_redirect: bool,
) -> Result<(u16, String), String> {
  #[cfg(desktop)]
  {
    let _ = app;
    let timeout = sync_http_timeout(body.as_ref());
    let policy = if allow_redirect {
      reqwest::redirect::Policy::limited(3)
    } else {
      reqwest::redirect::Policy::none()
    };
    let client = crate::platform::new_reqwest_client_builder()
      .user_agent("MultiAgentAccountManager/0.5")
      .redirect(policy)
      .connect_timeout(Duration::from_secs(15))
      .timeout(timeout)
      .build()
      .map_err(|e| format!("初始化云同步请求失败: {e}"))?;
    let http_method = reqwest::Method::from_bytes(method.as_bytes())
      .map_err(|_| "不支持的 HTTP 方法".to_string())?;
    let mut req = client.request(http_method, url);
    for (k, v) in headers {
      req = req.header(&k, v);
    }
    if let Some(payload) = body {
      req = req.body(payload);
    }
    let resp = req
      .send()
      .await
      .map_err(|e| format!("连接云同步服务失败: {e}"))?;
    let status = resp.status().as_u16();
    let text = resp
      .text()
      .await
      .map_err(|e| format!("读取云同步响应失败: {e}"))?;
    Ok((status, text))
  }
  #[cfg(mobile)]
  {
    let _ = allow_redirect;
    let resp = crate::platform::mobile::http_request(app, method, url, headers, body).await?;
    Ok((resp.status, resp.body))
  }
}

// ---------- Google Drive（谷歌云盘）同步：OAuth 2.0 Loopback + PKCE，Drive REST API v3 ----------

pub const GDRIVE_FOLDER_NAME: &str = "CommandRoom_Backups";
pub const GDRIVE_DEFAULT_FILENAME: &str = "command-room-sync.maam";
const GDRIVE_SCOPE: &str = "https://www.googleapis.com/auth/drive.file email";
const GDRIVE_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const GDRIVE_API_BASE: &str = "https://www.googleapis.com/drive/v3";

fn gdrive_sync_filename() -> &'static str {
  GDRIVE_DEFAULT_FILENAME
}

fn gdrive_form_encode(pairs: &[(&str, &str)]) -> String {
  let mut ser = url::form_urlencoded::Serializer::new(String::new());
  for (k, v) in pairs {
    ser.append_pair(k, v);
  }
  ser.finish()
}

fn build_gdrive_headers(token: &str) -> HashMap<String, String> {
  let mut headers = HashMap::new();
  headers.insert(
    "Authorization".to_string(),
    format!("Bearer {}", token.trim()),
  );
  headers
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GoogleDriveAuthResult {
  pub refresh_token: String,
  pub email: Option<String>,
  pub message: String,
}

fn gdrive_oauth_response(ok: bool, title: &str, detail: &str) -> String {
  let safe_title = title.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
  let safe_detail = detail.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
  let accent = if ok { "#2563eb" } else { "#dc2626" };
  let html = format!(
    "<!doctype html><html><head><meta charset=\"utf-8\"><title>{safe_title}</title><style>body{{font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',sans-serif;background:#f8fafc;color:#0f172a;display:flex;align-items:center;justify-content:center;min-height:100vh;margin:0;padding:20px}}.card{{background:#fff;border:1px solid #e2e8f0;border-radius:14px;padding:24px 28px;max-width:440px;box-shadow:0 10px 30px rgba(15,23,42,.08);text-align:center}}.dot{{width:12px;height:12px;border-radius:999px;background:{accent};display:inline-block;margin-bottom:10px}}h1{{font-size:18px;margin:0 0 8px}}p{{font-size:13.5px;color:#475569;line-height:1.5;margin:0}}</style></head><body><div class=\"card\"><span class=\"dot\"></span><h1>{safe_title}</h1><p>{safe_detail}</p></div></body></html>"
  );
  format!(
    "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
    html.len(),
    html
  )
}

/// 标准桌面端 OAuth 2.0 Loopback（http://127.0.0.1:<随机端口>/callback）+ PKCE：
/// 1. 本地监听 127.0.0.1 随机端口，生成 PKCE code_verifier / code_challenge 与 state；
/// 2. 用 fingerprint-chromium 打开 Google 授权页（access_type=offline&prompt=consent 确保返回 Refresh Token）；
/// 3. 等待授权页重定向回本机 /callback，校验 state 后用授权码换取 Refresh Token（并顺带读取授权账号邮箱）。
pub async fn google_drive_oauth_loopback(
  app: &tauri::AppHandle,
  client_id: &str,
  client_secret: &str,
) -> Result<GoogleDriveAuthResult, String> {
  let client_id = client_id.trim();
  if client_id.is_empty() {
    return Err("请先填写 Google OAuth Client ID（桌面应用类型）".to_string());
  }
  let listener = TcpListener::bind(("127.0.0.1", 0))
    .await
    .map_err(|e| format!("无法监听本机 OAuth 回调端口: {e}"))?;
  let port = listener
    .local_addr()
    .map_err(|e| format!("读取 OAuth 回调端口失败: {e}"))?
    .port();
  let redirect_uri = format!("http://127.0.0.1:{port}/callback");
  let mut rng = OsRng;
  let mut verifier_bytes = [0u8; 48];
  rng.fill_bytes(&mut verifier_bytes);
  let code_verifier = URL_SAFE_NO_PAD.encode(verifier_bytes);
  let code_challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(code_verifier.as_bytes()));
  let mut state_bytes = [0u8; 16];
  rng.fill_bytes(&mut state_bytes);
  let state = URL_SAFE_NO_PAD.encode(state_bytes);
  let query = gdrive_form_encode(&[
    ("client_id", client_id),
    ("redirect_uri", redirect_uri.as_str()),
    ("response_type", "code"),
    ("scope", GDRIVE_SCOPE),
    ("access_type", "offline"),
    ("prompt", "consent"),
    ("include_granted_scopes", "true"),
    ("state", state.as_str()),
    ("code_challenge", code_challenge.as_str()),
    ("code_challenge_method", "S256"),
  ]);
  let auth_url = format!("https://accounts.google.com/o/oauth2/v2/auth?{query}");

  // 用 fingerprint-chromium 打开授权页（独立资料目录，不触碰电脑默认浏览器日常环境）。
  #[cfg(desktop)]
  {
    let auth_url_for_open = auth_url.clone();
    let open_res = tokio::task::spawn_blocking(move || {
      crate::platform::open_external_browser(&auth_url_for_open)
    })
    .await
    .map_err(|e| format!("拉起授权浏览器失败: {e}"))?;
    open_res?;
  }
  #[cfg(mobile)]
  {
    crate::platform::mobile::open_external_url(app, &auth_url).await?;
  }

  let deadline = tokio::time::Instant::now() + Duration::from_secs(180);
  let code = loop {
    let accept = tokio::time::timeout_at(deadline, listener.accept()).await;
    let Ok(Ok((mut stream, _))) = accept else {
      return Err("等待 Google Drive 授权回调超时（3 分钟），请重试".to_string());
    };
    let mut buf = vec![0u8; 16 * 1024];
    let n = match tokio::time::timeout(Duration::from_secs(5), stream.read(&mut buf)).await {
      Ok(Ok(n)) => n,
      _ => 0,
    };
    if n == 0 {
      continue;
    }
    let req = String::from_utf8_lossy(&buf[..n]).to_string();
    let first_line = req.lines().next().unwrap_or("").to_string();
    let mut parts = first_line.split_whitespace();
    let _method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    let parsed = Url::parse(&format!("http://127.0.0.1{target}")).ok();
    let Some(parsed) = parsed else {
      let resp = gdrive_oauth_response(false, "无效的回调请求", "未收到有效的授权参数。");
      let _ = stream.write_all(resp.as_bytes()).await;
      let _ = stream.shutdown().await;
      continue;
    };
    if parsed.path() != "/callback" {
      let resp = gdrive_oauth_response(false, "路径无效", "请使用浏览器中打开的授权页面完成登录。");
      let _ = stream.write_all(resp.as_bytes()).await;
      let _ = stream.shutdown().await;
      continue;
    }
    let mut code_opt: Option<String> = None;
    let mut state_opt: Option<String> = None;
    let mut err_opt: Option<String> = None;
    for (k, v) in parsed.query_pairs() {
      match k.as_ref() {
        "code" => code_opt = Some(v.to_string()),
        "state" => state_opt = Some(v.to_string()),
        "error" => err_opt = Some(v.to_string()),
        _ => {}
      }
    }
    if let Some(err) = err_opt {
      let resp = gdrive_oauth_response(false, "授权已取消", &format!("Google 返回：{err}"));
      let _ = stream.write_all(resp.as_bytes()).await;
      let _ = stream.shutdown().await;
      return Err(format!("Google Drive 授权被取消或拒绝：{err}"));
    }
    if state_opt.as_deref() != Some(state.as_str()) {
      let resp = gdrive_oauth_response(false, "授权校验失败", "state 不匹配，请回到Alan重新发起授权。");
      let _ = stream.write_all(resp.as_bytes()).await;
      let _ = stream.shutdown().await;
      continue;
    }
    let Some(c) = code_opt.filter(|c| !c.trim().is_empty()) else {
      let resp = gdrive_oauth_response(false, "缺少授权码", "回调中缺少 code 参数，请重试。");
      let _ = stream.write_all(resp.as_bytes()).await;
      let _ = stream.shutdown().await;
      continue;
    };
    let resp = gdrive_oauth_response(
      true,
      "Google Drive 授权成功",
      "已取得 Refresh Token，可以关闭此页面并回到「Alan」继续加密上传 / 拉取同步。",
    );
    let _ = stream.write_all(resp.as_bytes()).await;
    let _ = stream.shutdown().await;
    break c;
  };

  let mut headers = HashMap::new();
  headers.insert(
    "Content-Type".to_string(),
    "application/x-www-form-urlencoded".to_string(),
  );
  let body = gdrive_form_encode(&[
    ("code", code.as_str()),
    ("client_id", client_id),
    ("client_secret", client_secret.trim()),
    ("redirect_uri", redirect_uri.as_str()),
    ("grant_type", "authorization_code"),
    ("code_verifier", code_verifier.as_str()),
  ]);
  let (status, resp_body) =
    cloud_http_request(app, "POST", GDRIVE_TOKEN_URL, headers, Some(body), false).await?;
  if !(200..300).contains(&status) {
    let detail = serde_json::from_str::<serde_json::Value>(&resp_body)
      .ok()
      .and_then(|v| {
        v.get("error_description")
          .and_then(|e| e.as_str())
          .or_else(|| v.get("error").and_then(|e| e.as_str()))
          .map(ToString::to_string)
      })
      .unwrap_or_else(|| format!("HTTP {status}"));
    return Err(format!("换取 Google Refresh Token 失败：{detail}"));
  }
  let parsed: serde_json::Value =
    serde_json::from_str(&resp_body).map_err(|_| "解析 Google OAuth 令牌响应失败".to_string())?;
  let refresh_token = parsed
    .get("refresh_token")
    .and_then(|v| v.as_str())
    .filter(|s| !s.trim().is_empty())
    .map(ToString::to_string)
    .ok_or_else(|| "Google 未返回 Refresh Token，请在授权页确认已同意离线访问后重试".to_string())?;
  let access_token = parsed
    .get("access_token")
    .and_then(|v| v.as_str())
    .unwrap_or("")
    .to_string();
  let mut email: Option<String> = None;
  if !access_token.is_empty() {
    let headers = build_gdrive_headers(&access_token);
    if let Ok((st, body)) = cloud_http_request(
      app,
      "GET",
      &format!("{GDRIVE_API_BASE}/about?fields=user(emailAddress)"),
      headers,
      None,
      false,
    )
    .await
    {
      if (200..300).contains(&st) {
        email = serde_json::from_str::<serde_json::Value>(&body)
          .ok()
          .and_then(|v| {
            v.pointer("/user/emailAddress")
              .and_then(|e| e.as_str())
              .map(ToString::to_string)
          });
      }
    }
  }
  let who = email.clone().unwrap_or_else(|| "Google 账号".to_string());
  Ok(GoogleDriveAuthResult {
    refresh_token,
    email,
    message: format!("已授权登录 Google Drive（{who}），Refresh Token 已保存到本机配置"),
  })
}

async fn gdrive_access_token(
  app: &tauri::AppHandle,
  cfg: &CloudSyncRequestConfig,
) -> Result<String, String> {
  let client_id = cfg.gdrive_client_id.trim();
  if client_id.is_empty() {
    return Err("请填写 Google OAuth Client ID（桌面应用类型）".to_string());
  }
  let refresh = cfg.gdrive_refresh_token.trim();
  if refresh.is_empty() {
    return Err("尚未授权登录 Google Drive，请先点击「授权登录 Google Drive」".to_string());
  }
  let body = gdrive_form_encode(&[
    ("client_id", client_id),
    ("client_secret", cfg.gdrive_client_secret.trim()),
    ("refresh_token", refresh),
    ("grant_type", "refresh_token"),
  ]);
  let mut headers = HashMap::new();
  headers.insert(
    "Content-Type".to_string(),
    "application/x-www-form-urlencoded".to_string(),
  );
  let (status, resp_body) =
    cloud_http_request(app, "POST", GDRIVE_TOKEN_URL, headers, Some(body), false).await?;
  if !(200..300).contains(&status) {
    let detail = serde_json::from_str::<serde_json::Value>(&resp_body)
      .ok()
      .and_then(|v| {
        v.get("error_description")
          .and_then(|e| e.as_str())
          .or_else(|| v.get("error").and_then(|e| e.as_str()))
          .map(ToString::to_string)
      })
      .unwrap_or_else(|| format!("HTTP {status}"));
    return Err(format!(
      "刷新 Google Drive 授权令牌失败：{detail}（如 Refresh Token 失效请重新点击授权登录）"
    ));
  }
  let parsed: serde_json::Value =
    serde_json::from_str(&resp_body).map_err(|_| "解析 Google OAuth 令牌响应失败".to_string())?;
  parsed
    .get("access_token")
    .and_then(|v| v.as_str())
    .filter(|s| !s.trim().is_empty())
    .map(ToString::to_string)
    .ok_or_else(|| "Google OAuth 响应中缺少 access_token".to_string())
}

async fn gdrive_find_folder(app: &tauri::AppHandle, token: &str) -> Result<Option<String>, String> {
  let q = format!(
    "name='{}' and mimeType='application/vnd.google-apps.folder' and trashed=false",
    GDRIVE_FOLDER_NAME
  );
  let encoded = url::form_urlencoded::byte_serialize(q.as_bytes()).collect::<String>();
  let list_url = format!(
    "{GDRIVE_API_BASE}/files?q={encoded}&fields=files(id,name)&spaces=drive&pageSize=10"
  );
  let headers = build_gdrive_headers(token);
  let (status, body) = cloud_http_request(app, "GET", &list_url, headers, None, false).await?;
  if status == 401 || status == 403 {
    return Err("Google Drive 授权不足或已失效（401/403），请重新点击「授权登录 Google Drive」".to_string());
  }
  if !(200..300).contains(&status) {
    return Err(format!("查询 Google Drive 文件夹失败（HTTP {status}）"));
  }
  let parsed: serde_json::Value =
    serde_json::from_str(&body).map_err(|_| "解析 Google Drive 文件列表失败".to_string())?;
  Ok(
    parsed
      .get("files")
      .and_then(|f| f.as_array())
      .and_then(|arr| arr.first())
      .and_then(|f| f.get("id"))
      .and_then(|v| v.as_str())
      .filter(|s| !s.is_empty())
      .map(ToString::to_string),
  )
}

async fn gdrive_ensure_folder(app: &tauri::AppHandle, token: &str) -> Result<String, String> {
  if let Some(id) = gdrive_find_folder(app, token).await? {
    return Ok(id);
  }
  let mut headers = build_gdrive_headers(token);
  headers.insert(
    "Content-Type".to_string(),
    "application/json; charset=utf-8".to_string(),
  );
  let create_body = serde_json::json!({
    "name": GDRIVE_FOLDER_NAME,
    "mimeType": "application/vnd.google-apps.folder"
  })
  .to_string();
  let (status, body) = cloud_http_request(
    app,
    "POST",
    &format!("{GDRIVE_API_BASE}/files?fields=id,name"),
    headers,
    Some(create_body),
    false,
  )
  .await?;
  if !(200..300).contains(&status) {
    return Err(format!(
      "创建 Google Drive 文件夹 {GDRIVE_FOLDER_NAME} 失败（HTTP {status}）"
    ));
  }
  let parsed: serde_json::Value =
    serde_json::from_str(&body).map_err(|_| "解析 Google Drive 创建文件夹响应失败".to_string())?;
  parsed
    .get("id")
    .and_then(|v| v.as_str())
    .filter(|s| !s.is_empty())
    .map(ToString::to_string)
    .ok_or_else(|| "Google Drive 创建文件夹响应中缺少 id".to_string())
}

async fn gdrive_find_file_id(
  app: &tauri::AppHandle,
  token: &str,
  folder_id: &str,
  filename: &str,
) -> Result<Option<String>, String> {
  let q = format!("name='{filename}' and '{folder_id}' in parents and trashed=false");
  let encoded = url::form_urlencoded::byte_serialize(q.as_bytes()).collect::<String>();
  let list_url = format!(
    "{GDRIVE_API_BASE}/files?q={encoded}&fields=files(id,name,modifiedTime)&spaces=drive&pageSize=10"
  );
  let headers = build_gdrive_headers(token);
  let (status, body) = cloud_http_request(app, "GET", &list_url, headers, None, false).await?;
  if !(200..300).contains(&status) {
    return Err(format!("查询 Google Drive 备份文件失败（HTTP {status}）"));
  }
  let parsed: serde_json::Value =
    serde_json::from_str(&body).map_err(|_| "解析 Google Drive 文件查询响应失败".to_string())?;
  Ok(
    parsed
      .get("files")
      .and_then(|f| f.as_array())
      .and_then(|arr| arr.first())
      .and_then(|f| f.get("id"))
      .and_then(|v| v.as_str())
      .filter(|s| !s.is_empty())
      .map(ToString::to_string),
  )
}

async fn gdrive_upload_bundle(
  app: &tauri::AppHandle,
  cfg: &CloudSyncRequestConfig,
  encrypted_json: String,
) -> Result<String, String> {
  let token = gdrive_access_token(app, cfg).await?;
  let folder_id = gdrive_ensure_folder(app, &token).await?;
  let filename = gdrive_sync_filename();
  let existing_id = gdrive_find_file_id(app, &token, &folder_id, filename).await?;
  let boundary = format!(
    "commandroom_{}",
    &sha256_hex_bytes(format!("{}:{}:{}", now_ms(), filename, encrypted_json.len()).as_bytes())[..24]
  );
  let metadata = match existing_id {
    Some(_) => serde_json::json!({ "name": filename }).to_string(),
    None => serde_json::json!({
      "name": filename,
      "parents": [folder_id],
      "mimeType": "application/json"
    })
    .to_string(),
  };
  let content_type = format!("multipart/related; boundary={boundary}");
  let mut body = String::with_capacity(encrypted_json.len() + metadata.len() + 512);
  body.push_str(&format!(
    "--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{metadata}\r\n"
  ));
  body.push_str(&format!(
    "--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{encrypted_json}\r\n"
  ));
  body.push_str(&format!("--{boundary}--\r\n"));
  let mut headers = build_gdrive_headers(&token);
  headers.insert("Content-Type".to_string(), content_type);
  let (method, url) = match existing_id {
    Some(id) => (
      "PATCH",
      format!("https://www.googleapis.com/upload/drive/v3/files/{id}?uploadType=multipart&fields=id,webViewLink"),
    ),
    None => (
      "POST",
      "https://www.googleapis.com/upload/drive/v3/files?uploadType=multipart&fields=id,webViewLink".to_string(),
    ),
  };
  let (status, resp_body) =
    cloud_http_request(app, method, &url, headers, Some(body), false).await?;
  if !(200..300).contains(&status) {
    let detail = serde_json::from_str::<serde_json::Value>(&resp_body)
      .ok()
      .and_then(|v| {
        v.get("error")
          .and_then(|e| e.get("message"))
          .and_then(|m| m.as_str())
          .map(ToString::to_string)
      })
      .unwrap_or_else(|| format!("HTTP {status}"));
    return Err(format!("上传到 Google Drive 失败（{detail}）"));
  }
  let parsed: serde_json::Value =
    serde_json::from_str(&resp_body).map_err(|_| "解析 Google Drive 上传响应失败".to_string())?;
  let file_id = parsed
    .get("id")
    .and_then(|v| v.as_str())
    .unwrap_or("")
    .to_string();
  Ok(
    parsed
      .get("webViewLink")
      .and_then(|v| v.as_str())
      .filter(|s| !s.is_empty())
      .map(ToString::to_string)
      .unwrap_or_else(|| format!("https://drive.google.com/file/d/{file_id}/view")),
  )
}

async fn gdrive_download_bundle(
  app: &tauri::AppHandle,
  cfg: &CloudSyncRequestConfig,
) -> Result<String, String> {
  let token = gdrive_access_token(app, cfg).await?;
  let Some(folder_id) = gdrive_find_folder(app, &token).await? else {
    return Err(format!(
      "Google Drive 云端尚无备份（404）：未找到 {GDRIVE_FOLDER_NAME} 文件夹，请先在源设备上传"
    ));
  };
  let file_id = gdrive_find_file_id(app, &token, &folder_id, gdrive_sync_filename())
    .await?
    .ok_or_else(|| {
      format!(
        "Google Drive 云端尚无备份（404）：{GDRIVE_FOLDER_NAME}/{GDRIVE_DEFAULT_FILENAME} 不存在，请先在源设备上传"
      )
    })?;
  let headers = build_gdrive_headers(&token);
  let url = format!("{GDRIVE_API_BASE}/files/{file_id}?alt=media");
  let (status, body) = cloud_http_request(app, "GET", &url, headers, None, false).await?;
  match status {
    200..=299 => {
      let trimmed = body.trim().to_string();
      if trimmed.is_empty() {
        return Err("Google Drive 备份文件为空".to_string());
      }
      if trimmed.len() > MAX_SYNC_BODY_BYTES {
        return Err("Google Drive 备份体积超出限制".to_string());
      }
      Ok(trimmed)
    }
    401 | 403 => Err("Google Drive 授权不足或已失效（401/403），请重新点击「授权登录 Google Drive」".to_string()),
    404 => Err("Google Drive 云端尚无备份文件（404）".to_string()),
    _ => Err(format!("从 Google Drive 下载备份失败（HTTP {status}）")),
  }
}

pub async fn test_cloud_sync_connection(
  app: &tauri::AppHandle,
  cfg: &CloudSyncRequestConfig,
) -> Result<CloudSyncTestResult, String> {
  match cfg.provider {
    CloudSyncProvider::Webdav => {
      let res = test_webdav_connection(
        app,
        &cfg.url,
        &cfg.username,
        &cfg.password,
        cfg.filename.as_deref(),
      )
      .await?;
      Ok(CloudSyncTestResult {
        ok: res.ok,
        remote_url: res.remote_url,
        file_exists: res.file_exists,
        resolved_gist_id: None,
        message: res.message,
      })
    }
    CloudSyncProvider::Http => {
      let clean_url = normalize_http_sync_url(&cfg.url, "HTTP 同步端点")?;
      let mut headers = HashMap::new();
      if let Some((k, v)) = normalize_auth_header_pair(&cfg.auth_header_name, &cfg.auth_token)? {
        headers.insert(k, v);
      }
      let (mut status, _) =
        cloud_http_request(app, "HEAD", &clean_url, headers.clone(), None, false).await?;
      if status == 405 || status == 501 {
        status = cloud_http_request(app, "GET", &clean_url, headers, None, false)
          .await?
          .0;
      }
      match status {
        200..=299 => Ok(CloudSyncTestResult {
          ok: true,
          remote_url: clean_url,
          file_exists: true,
          resolved_gist_id: None,
          message: "HTTP 同步端点连接成功，已检测到远端加密备份".to_string(),
        }),
        404 => Ok(CloudSyncTestResult {
          ok: true,
          remote_url: clean_url,
          file_exists: false,
          resolved_gist_id: None,
          message: "HTTP 同步端点连通（远端尚无备份，可点击上传创建）".to_string(),
        }),
        401 | 403 => Err("HTTP 端点认证失败（401/403），请检查认证头与令牌".to_string()),
        _ => Err(format!("HTTP 端点测试异常（HTTP {status}）")),
      }
    }
    CloudSyncProvider::Cloudflare => {
      let (_, slot, slot_url) =
        normalize_cloudflare_slot_target(&cfg.url, &cfg.slot_id, &cfg.auth_token)?;
      let mut headers = HashMap::new();
      headers.insert("X-Sync-Token".to_string(), cfg.auth_token.trim().to_string());
      let (status, _) = cloud_http_request(app, "HEAD", &slot_url, headers, None, false).await?;
      match status {
        200..=299 => Ok(CloudSyncTestResult {
          ok: true,
          remote_url: slot_url,
          file_exists: true,
          resolved_gist_id: None,
          message: format!("Cloudflare 槽位 [{slot}] 连接成功，已检测到云端备份"),
        }),
        404 => Ok(CloudSyncTestResult {
          ok: true,
          remote_url: slot_url,
          file_exists: false,
          resolved_gist_id: None,
          message: format!("Cloudflare 槽位 [{slot}] 可用（尚无数据，上传后将自动绑定此口令）"),
        }),
        401 | 403 => Err("Cloudflare 槽位访问口令不匹配（401/403）".to_string()),
        _ => Err(format!(
          "Cloudflare Worker 响应异常（HTTP {status}），请确认已部署最新版 relay-worker"
        )),
      }
    }
    CloudSyncProvider::GithubGist => {
      let tok = cfg.auth_token.trim();
      if tok.is_empty() {
        return Err("请填写 GitHub Token（需具备 gist 权限）".to_string());
      }
      let filename = normalize_github_gist_filename(cfg.filename.as_deref())?;
      let headers = build_github_headers(tok);
      if let Some(gid) = normalize_github_gist_id(&cfg.gist_id)? {
        let api_url = format!("https://api.github.com/gists/{gid}");
        let (status, body) = cloud_http_request(app, "GET", &api_url, headers, None, false).await?;
        match status {
          200..=299 => {
            let parsed: GithubGistApiResp =
              serde_json::from_str(&body).map_err(|_| "解析 GitHub Gist 信息失败".to_string())?;
            let exists = parsed
              .files
              .get(&filename)
              .and_then(|v| v.as_ref())
              .is_some();
            Ok(CloudSyncTestResult {
              ok: true,
              remote_url: parsed.html_url.unwrap_or(api_url),
              file_exists: exists,
              resolved_gist_id: Some(parsed.id),
              message: if exists {
                format!("GitHub Gist 连接成功，已检测到文件 {filename}")
              } else {
                format!("GitHub Gist 连接成功（尚未包含 {filename}，上传后将写入）")
              },
            })
          }
          401 | 403 => Err("GitHub Token 无效或缺少 gist 权限".to_string()),
          404 => Err("找不到指定的 Gist ID（404），可留空以便上传时自动创建私有 Gist".to_string()),
          _ => Err(format!("GitHub API 响应异常（HTTP {status}）")),
        }
      } else {
        let (status, body) = cloud_http_request(
          app,
          "GET",
          "https://api.github.com/user",
          headers,
          None,
          false,
        )
        .await?;
        match status {
          200..=299 => {
            let login = serde_json::from_str::<serde_json::Value>(&body)
              .ok()
              .and_then(|v| v.get("login").and_then(|l| l.as_str()).map(ToString::to_string))
              .unwrap_or_else(|| "GitHub".to_string());
            Ok(CloudSyncTestResult {
              ok: true,
              remote_url: "https://gist.github.com".to_string(),
              file_exists: false,
              resolved_gist_id: None,
              message: format!("GitHub Token 验证通过（{login}），首次上传将自动创建私有 Gist"),
            })
          }
          401 | 403 => Err("GitHub Token 无效或已过期".to_string()),
          _ => Err(format!("验证 GitHub Token 失败（HTTP {status}）")),
        }
      }
    }
    CloudSyncProvider::SelfHosted => {
      crate::self_hosted_sync::test_connection(app, &cfg.url, &cfg.auth_token).await
    }
    CloudSyncProvider::GoogleDrive => {
      let token = gdrive_access_token(app, cfg).await?;
      let headers = build_gdrive_headers(&token);
      let (st, about_body) = cloud_http_request(
        app,
        "GET",
        &format!("{GDRIVE_API_BASE}/about?fields=user(emailAddress,displayName)"),
        headers,
        None,
        false,
      )
      .await?;
      if st == 401 || st == 403 {
        return Err("Google Drive 授权已失效或权限不足（401/403），请重新点击「授权登录 Google Drive」".to_string());
      }
      if !(200..300).contains(&st) {
        return Err(format!("Google Drive 授权验证失败（HTTP {st}）"));
      }
      let email = serde_json::from_str::<serde_json::Value>(&about_body)
        .ok()
        .and_then(|v| {
          v.pointer("/user/emailAddress")
            .and_then(|e| e.as_str())
            .map(ToString::to_string)
        });
      let who = email.clone().unwrap_or_else(|| "Google 账号".to_string());
      let folder = gdrive_find_folder(app, &token).await?;
      let file_id = match &folder {
        Some(fid) => gdrive_find_file_id(app, &token, fid, gdrive_sync_filename()).await?,
        None => None,
      };
      let exists = file_id.is_some();
      let remote_url = file_id
        .as_ref()
        .map(|id| format!("https://drive.google.com/file/d/{id}/view"))
        .unwrap_or_else(|| "https://drive.google.com/drive/folders".to_string());
      let message = if exists {
        format!("Google Drive 连接成功（{who}），已检测到 {GDRIVE_FOLDER_NAME}/{GDRIVE_DEFAULT_FILENAME}")
      } else if folder.is_some() {
        format!("Google Drive 连接成功（{who}），{GDRIVE_FOLDER_NAME} 文件夹已就绪（尚无备份，上传后将写入）")
      } else {
        format!("Google Drive 连接成功（{who}），首次上传将自动创建 {GDRIVE_FOLDER_NAME}/{GDRIVE_DEFAULT_FILENAME}")
      };
      Ok(CloudSyncTestResult {
        ok: true,
        remote_url,
        file_exists: exists,
        resolved_gist_id: None,
        message,
      })
    }
  }
}

pub async fn upload_cloud_sync_bundle(
  app: &tauri::AppHandle,
  cfg: &CloudSyncRequestConfig,
  encrypted_json: String,
) -> Result<(String, Option<String>), String> {
  match cfg.provider {
    CloudSyncProvider::Webdav => {
      let url = upload_webdav_bundle(
        app,
        &cfg.url,
        &cfg.username,
        &cfg.password,
        cfg.filename.as_deref(),
        encrypted_json,
      )
      .await?;
      Ok((url, None))
    }
    CloudSyncProvider::Http => {
      let clean_url = normalize_http_sync_url(&cfg.url, "HTTP 同步端点")?;
      let mut headers = HashMap::new();
      headers.insert(
        "Content-Type".to_string(),
        "application/json; charset=utf-8".to_string(),
      );
      if let Some((k, v)) = normalize_auth_header_pair(&cfg.auth_header_name, &cfg.auth_token)? {
        headers.insert(k, v);
      }
      let (status, _) =
        cloud_http_request(app, "PUT", &clean_url, headers, Some(encrypted_json), false).await?;
      match status {
        200..=299 => Ok((clean_url, None)),
        401 | 403 => Err("HTTP 端点认证失败（401/403），请检查认证头与令牌".to_string()),
        _ => Err(format!("上传到 HTTP 端点失败（HTTP {status}）")),
      }
    }
    CloudSyncProvider::Cloudflare => {
      let (_, _, slot_url) =
        normalize_cloudflare_slot_target(&cfg.url, &cfg.slot_id, &cfg.auth_token)?;
      let mut headers = HashMap::new();
      headers.insert(
        "Content-Type".to_string(),
        "application/json; charset=utf-8".to_string(),
      );
      headers.insert("X-Sync-Token".to_string(), cfg.auth_token.trim().to_string());
      let (status, body) =
        cloud_http_request(app, "PUT", &slot_url, headers, Some(encrypted_json), false).await?;
      match status {
        200..=299 => Ok((slot_url, None)),
        401 | 403 => Err("Cloudflare 槽位访问口令不匹配（401/403）".to_string()),
        413 => Err("同步包超过 Cloudflare Worker 大小上限".to_string()),
        _ => Err(format!("上传到 Cloudflare 槽位失败（HTTP {status}）：{body}")),
      }
    }
    CloudSyncProvider::GithubGist => {
      let tok = cfg.auth_token.trim();
      if tok.is_empty() {
        return Err("请填写 GitHub Token（需具备 gist 权限）".to_string());
      }
      let filename = normalize_github_gist_filename(cfg.filename.as_deref())?;
      let mut headers = build_github_headers(tok);
      headers.insert(
        "Content-Type".to_string(),
        "application/json; charset=utf-8".to_string(),
      );
      let gist_id_opt = normalize_github_gist_id(&cfg.gist_id)?;
      let files_obj = serde_json::json!({
        filename: {
          "content": encrypted_json
        }
      });
      let (method, api_url, body_json) = if let Some(ref gid) = gist_id_opt {
        (
          "PATCH",
          format!("https://api.github.com/gists/{gid}"),
          serde_json::json!({ "files": files_obj }).to_string(),
        )
      } else {
        (
          "POST",
          "https://api.github.com/gists".to_string(),
          serde_json::json!({
            "description": "Alan Encrypted Cloud Sync Vault (AES-256-GCM)",
            "public": false,
            "files": files_obj
          })
          .to_string(),
        )
      };
      let (status, resp_body) =
        cloud_http_request(app, method, &api_url, headers, Some(body_json), false).await?;
      match status {
        200..=299 => {
          let parsed: GithubGistApiResp = serde_json::from_str(&resp_body)
            .map_err(|_| "解析 GitHub Gist 上传结果失败".to_string())?;
          let remote = parsed
            .html_url
            .unwrap_or_else(|| format!("https://gist.github.com/{}", parsed.id));
          Ok((remote, Some(parsed.id)))
        }
        401 | 403 => Err("GitHub 认证失败或缺少 gist 权限（401/403）".to_string()),
        404 => Err("找不到指定的 Gist ID（404），请清空 Gist ID 以重新自动创建私有 Gist".to_string()),
        _ => Err(format!("上传到 GitHub Gist 失败（HTTP {status}）")),
      }
    }
    CloudSyncProvider::SelfHosted => {
      let clean_base = crate::self_hosted_sync::push_snapshot(
        app,
        &cfg.url,
        &cfg.auth_token,
        &encrypted_json,
        None,
      )
      .await?;
      Ok((format!("{clean_base}/v1/snapshot"), None))
    }
    CloudSyncProvider::GoogleDrive => {
      let link = gdrive_upload_bundle(app, cfg, encrypted_json).await?;
      Ok((link, None))
    }
  }
}

fn extract_github_gist_raw_or_content(
  body: &str,
  filename: &str,
) -> Result<(Option<String>, Option<String>), String> {
  let parsed: GithubGistApiResp =
    serde_json::from_str(body).map_err(|_| "解析 GitHub Gist 响应失败".to_string())?;
  let entry = parsed
    .files
    .get(filename)
    .and_then(|v| v.as_ref())
    .ok_or_else(|| format!("GitHub Gist 中尚无文件 {filename}，请先在源设备上传"))?;
  if !entry.truncated {
    if let Some(ref content) = entry.content {
      let trimmed = content.trim();
      if !trimmed.is_empty() {
        return Ok((Some(trimmed.to_string()), None));
      }
    }
  }
  if let Some(ref raw_url) = entry.raw_url {
    return Ok((None, Some(raw_url.clone())));
  }
  Err("GitHub Gist 同步文件内容为空".to_string())
}

pub fn validate_github_gist_raw_url(raw_url: &str) -> Result<String, String> {
  let trimmed = raw_url.trim();
  let parsed = Url::parse(trimmed).map_err(|_| "GitHub Gist raw_url 格式无效".to_string())?;
  if !parsed.scheme().eq_ignore_ascii_case("https") {
    return Err("GitHub Gist raw_url 仅允许 HTTPS".to_string());
  }
  let host = parsed
    .host_str()
    .map(str::trim)
    .unwrap_or("")
    .to_ascii_lowercase();
  if host != "gist.githubusercontent.com" && host != "raw.githubusercontent.com" {
    return Err("GitHub Gist raw_url 域名不在白名单内".to_string());
  }
  Ok(parsed.as_str().to_string())
}

pub async fn download_cloud_sync_bundle(
  app: &tauri::AppHandle,
  cfg: &CloudSyncRequestConfig,
) -> Result<String, String> {
  match cfg.provider {
    CloudSyncProvider::Webdav => {
      download_webdav_bundle(
        app,
        &cfg.url,
        &cfg.username,
        &cfg.password,
        cfg.filename.as_deref(),
      )
      .await
    }
    CloudSyncProvider::Http => {
      let clean_url = normalize_http_sync_url(&cfg.url, "HTTP 同步端点")?;
      let mut headers = HashMap::new();
      if let Some((k, v)) = normalize_auth_header_pair(&cfg.auth_header_name, &cfg.auth_token)? {
        headers.insert(k, v);
      }
      let (status, body) = cloud_http_request(app, "GET", &clean_url, headers, None, false).await?;
      match status {
        200..=299 => {
          let trimmed = body.trim().to_string();
          if trimmed.is_empty() {
            return Err("远端 HTTP 备份内容为空".to_string());
          }
          if trimmed.len() > MAX_SYNC_BODY_BYTES {
            return Err("远端 HTTP 备份体积超出限制".to_string());
          }
          Ok(trimmed)
        }
        401 | 403 => Err("HTTP 端点认证失败（401/403）".to_string()),
        404 => Err("远端尚无备份文件（404）".to_string()),
        _ => Err(format!("从 HTTP 端点拉取失败（HTTP {status}）")),
      }
    }
    CloudSyncProvider::Cloudflare => {
      let (_, _, slot_url) =
        normalize_cloudflare_slot_target(&cfg.url, &cfg.slot_id, &cfg.auth_token)?;
      let mut headers = HashMap::new();
      headers.insert("X-Sync-Token".to_string(), cfg.auth_token.trim().to_string());
      let (status, body) = cloud_http_request(app, "GET", &slot_url, headers, None, false).await?;
      match status {
        200..=299 => {
          let trimmed = body.trim().to_string();
          if trimmed.is_empty() {
            return Err("Cloudflare 槽位内容为空".to_string());
          }
          if trimmed.len() > MAX_SYNC_BODY_BYTES {
            return Err("Cloudflare 槽位体积超出限制".to_string());
          }
          Ok(trimmed)
        }
        401 | 403 => Err("Cloudflare 槽位访问口令不匹配（401/403）".to_string()),
        404 => Err("Cloudflare 槽位尚无备份文件（404）".to_string()),
        _ => Err(format!("从 Cloudflare 槽位拉取失败（HTTP {status}）")),
      }
    }
    CloudSyncProvider::GithubGist => {
      let tok = cfg.auth_token.trim();
      if tok.is_empty() {
        return Err("请填写 GitHub Token".to_string());
      }
      let filename = normalize_github_gist_filename(cfg.filename.as_deref())?;
      let gid = normalize_github_gist_id(&cfg.gist_id)?
        .ok_or_else(|| "尚未绑定 GitHub Gist ID，请先在源设备上传或填写 Gist ID".to_string())?;
      let api_url = format!("https://api.github.com/gists/{gid}");
      let headers = build_github_headers(tok);
      let (status, body) = cloud_http_request(app, "GET", &api_url, headers, None, false).await?;
      match status {
        200..=299 => {
          let (content_opt, raw_url_opt) = extract_github_gist_raw_or_content(&body, &filename)?;
          let text = if let Some(c) = content_opt {
            c
          } else if let Some(raw_url) = raw_url_opt {
            let safe_raw_url = validate_github_gist_raw_url(&raw_url)?;
            let mut raw_headers = HashMap::new();
            raw_headers.insert(
              "User-Agent".to_string(),
              "MultiAgentAccountManager/0.5".to_string(),
            );
            let (raw_st, raw_body) =
              cloud_http_request(app, "GET", &safe_raw_url, raw_headers, None, true).await?;
            if !(200..300).contains(&raw_st) {
              return Err(format!("读取 GitHub Gist 原文失败（HTTP {raw_st}）"));
            }
            raw_body.trim().to_string()
          } else {
            return Err("GitHub Gist 文件内容不可用".to_string());
          };
          if text.is_empty() {
            return Err("GitHub Gist 备份文件为空".to_string());
          }
          if text.len() > MAX_SYNC_BODY_BYTES {
            return Err("GitHub Gist 备份体积超出限制".to_string());
          }
          Ok(text)
        }
        401 | 403 => Err("GitHub Token 无效或无权读取该 Gist（401/403）".to_string()),
        404 => Err("找不到指定的 GitHub Gist（404）".to_string()),
        _ => Err(format!("从 GitHub Gist 拉取失败（HTTP {status}）")),
      }
    }
    CloudSyncProvider::SelfHosted => {
      crate::self_hosted_sync::pull_snapshot(app, &cfg.url, &cfg.auth_token).await
    }
    CloudSyncProvider::GoogleDrive => gdrive_download_bundle(app, cfg).await,
  }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebDavTestResult {
  pub ok: bool,
  pub remote_url: String,
  pub file_exists: bool,
  pub message: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebDavPushResult {
  pub remote_url: String,
  pub account_count: usize,
  pub cookie_account_count: usize,
  pub size_bytes: usize,
}

fn is_local_or_private_host(host: &str) -> bool {
  let clean = host.trim().trim_start_matches('[').trim_end_matches(']');
  let lower = clean.to_ascii_lowercase();
  if lower == "localhost" || lower.ends_with(".local") {
    return true;
  }
  if let Ok(ip) = lower.parse::<IpAddr>() {
    return match ip {
      IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
      IpAddr::V6(v6) => v6.is_loopback(),
    };
  }
  false
}

pub fn normalize_webdav_target(
  raw_url: &str,
  raw_filename: Option<&str>,
) -> Result<(String, String, String), String> {
  let trimmed_url = raw_url.trim();
  if trimmed_url.is_empty() {
    return Err("请填写 WebDAV 服务地址（如 https://dav.jianguoyun.com/dav/）".to_string());
  }
  let mut parsed = Url::parse(trimmed_url).map_err(|_| "WebDAV 服务地址格式无效".to_string())?;
  let scheme = parsed.scheme().to_ascii_lowercase();
  let host = parsed
    .host_str()
    .map(str::trim)
    .filter(|h| !h.is_empty())
    .ok_or_else(|| "WebDAV 服务地址缺少域名或主机".to_string())?
    .to_string();
  let allow_http = scheme == "http" && is_local_or_private_host(&host);
  if scheme != "https" && !allow_http {
    return Err("公网 WebDAV 仅允许使用 HTTPS 地址".to_string());
  }
  if !parsed.username().is_empty() || parsed.password().is_some() {
    return Err("请将 WebDAV 用户名和密码填写到下方专用输入框，不要写在 URL 中".to_string());
  }
  if parsed.query().is_some() || parsed.fragment().is_some() {
    return Err("WebDAV 地址不应包含查询参数或片段".to_string());
  }

  let raw_file = raw_filename.unwrap_or("").trim();
  let mut clean_filename = if raw_file.is_empty() {
    "maam-sync.maam".to_string()
  } else {
    raw_file.trim_matches('/').to_string()
  };
  let parts: Vec<&str> = clean_filename.split('/').collect();
  if parts.is_empty() || parts.iter().any(|p| p.is_empty() || *p == "." || *p == "..") {
    return Err("WebDAV 同步文件名格式无效".to_string());
  }
  clean_filename = parts.join("/");

  let path_str = parsed.path().trim_end_matches('/').to_string();
  if path_str.to_ascii_lowercase().ends_with(".maam")
    && (raw_file.is_empty() || raw_file.eq_ignore_ascii_case("maam-sync.maam"))
  {
    if let Some((parent, leaf)) = path_str.rsplit_once('/') {
      parsed.set_path(&format!("{}/", parent));
      clean_filename = leaf.to_string();
    }
  } else {
    let dir_path = if path_str.is_empty() {
      "/".to_string()
    } else {
      format!("{path_str}/")
    };
    parsed.set_path(&dir_path);
  }

  let base_dir_url = parsed.as_str().to_string();
  let full_url = parsed
    .join(&clean_filename)
    .map_err(|_| "拼接 WebDAV 文件地址失败".to_string())?
    .to_string();
  Ok((base_dir_url, clean_filename, full_url))
}

fn build_webdav_headers(
  username: &str,
  password: &str,
  content_type: Option<&str>,
) -> HashMap<String, String> {
  let mut headers = HashMap::new();
  if !username.trim().is_empty() || !password.is_empty() {
    let creds = format!("{}:{}", username.trim(), password);
    headers.insert("Authorization".to_string(), format!("Basic {}", B64.encode(creds)));
  }
  if let Some(ct) = content_type {
    headers.insert("Content-Type".to_string(), ct.to_string());
  }
  headers
}

async fn webdav_http_request(
  app: &tauri::AppHandle,
  method: &str,
  url: &str,
  headers: HashMap<String, String>,
  body: Option<String>,
) -> Result<(u16, String), String> {
  #[cfg(desktop)]
  {
    let _ = app;
    let timeout = sync_http_timeout(body.as_ref());
    let client = crate::platform::new_reqwest_client_builder()
      .user_agent("MultiAgentAccountManager/0.2")
      .redirect(reqwest::redirect::Policy::none())
      .connect_timeout(Duration::from_secs(15))
      .timeout(timeout)
      .build()
      .map_err(|e| format!("初始化 WebDAV 请求失败: {e}"))?;
    let http_method = reqwest::Method::from_bytes(method.as_bytes())
      .map_err(|_| "不支持的 HTTP 方法".to_string())?;
    let mut req = client.request(http_method, url);
    for (k, v) in headers {
      req = req.header(&k, v);
    }
    if let Some(payload) = body {
      req = req.body(payload);
    }
    let resp = req
      .send()
      .await
      .map_err(|e| format!("连接 WebDAV 服务失败: {e}"))?;
    let status = resp.status().as_u16();
    let text = resp
      .text()
      .await
      .map_err(|e| format!("读取 WebDAV 响应失败: {e}"))?;
    Ok((status, text))
  }
  #[cfg(mobile)]
  {
    let resp = crate::platform::mobile::http_request(app, method, url, headers, body).await?;
    Ok((resp.status, resp.body))
  }
}

pub async fn test_webdav_connection(
  app: &tauri::AppHandle,
  raw_url: &str,
  username: &str,
  password: &str,
  raw_filename: Option<&str>,
) -> Result<WebDavTestResult, String> {
  let (base_dir_url, _, full_url) = normalize_webdav_target(raw_url, raw_filename)?;
  let headers = build_webdav_headers(username, password, None);
  #[cfg(not(target_os = "android"))]
  let status = {
    let mut propfind_headers = headers.clone();
    propfind_headers.insert("Depth".to_string(), "0".to_string());
    let (st, _) =
      webdav_http_request(app, "PROPFIND", &base_dir_url, propfind_headers, None).await?;
    if st == 405 || st == 501 {
      let (opt_st, _) =
        webdav_http_request(app, "OPTIONS", &base_dir_url, headers.clone(), None).await?;
      if opt_st == 405 {
        webdav_http_request(app, "HEAD", &base_dir_url, headers.clone(), None).await?.0
      } else {
        opt_st
      }
    } else {
      st
    }
  };
  #[cfg(target_os = "android")]
  let status = {
    let (opt_st, _) =
      webdav_http_request(app, "OPTIONS", &base_dir_url, headers.clone(), None).await?;
    if opt_st == 405 {
      webdav_http_request(app, "HEAD", &base_dir_url, headers.clone(), None).await?.0
    } else {
      opt_st
    }
  };
  if status == 401 || status == 403 {
    return Err("WebDAV 认证失败，请检查账号或应用密码".to_string());
  }
  if status == 404 {
    return Err("WebDAV 目录不存在（HTTP 404），请确认路径已在网盘中创建".to_string());
  }
  if !(200..300).contains(&status) {
    return Err(format!("WebDAV 服务异常（HTTP {status}）"));
  }
  let (head_status, _) = webdav_http_request(app, "HEAD", &full_url, headers, None).await?;
  if head_status == 401 {
    return Err("WebDAV 认证失败，请检查账号或应用密码".to_string());
  }
  if head_status == 403 {
    return Err("WebDAV 目标目录无访问权限（HTTP 403），如使用坚果云请指定子目录（例如 /dav/command-room/）".to_string());
  }
  let file_exists = (200..300).contains(&head_status);
  let message = if file_exists {
    "WebDAV 连接成功，已检测到远端同步备份文件".to_string()
  } else {
    "WebDAV 连接成功（远端尚无备份文件，可点击上传创建）".to_string()
  };
  Ok(WebDavTestResult {
    ok: true,
    remote_url: full_url,
    file_exists,
    message,
  })
}

pub async fn upload_webdav_bundle(
  app: &tauri::AppHandle,
  raw_url: &str,
  username: &str,
  password: &str,
  raw_filename: Option<&str>,
  encrypted_json: String,
) -> Result<String, String> {
  let (base_dir_url, clean_filename, full_url) = normalize_webdav_target(raw_url, raw_filename)?;
  let headers = build_webdav_headers(username, password, Some("application/json; charset=utf-8"));
  #[cfg_attr(target_os = "android", allow(unused_mut))]
  let (mut status, _) =
    webdav_http_request(app, "PUT", &full_url, headers.clone(), Some(encrypted_json.clone())).await?;
  #[cfg(not(target_os = "android"))]
  if status == 409 || status == 404 {
    let mkcol_headers = build_webdav_headers(username, password, None);
    let _ = webdav_http_request(app, "MKCOL", &base_dir_url, mkcol_headers.clone(), None).await;
    if let Some((sub_parent, _)) = clean_filename.rsplit_once('/') {
      if let Ok(base_parsed) = Url::parse(&base_dir_url) {
        if let Ok(sub_url) = base_parsed.join(&format!("{sub_parent}/")) {
          let _ = webdav_http_request(app, "MKCOL", sub_url.as_str(), mkcol_headers, None).await;
        }
      }
    }
    (status, _) = webdav_http_request(app, "PUT", &full_url, headers, Some(encrypted_json)).await?;
  }
  #[cfg(target_os = "android")]
  let _ = (base_dir_url, clean_filename);
  match status {
    200..=299 => Ok(full_url),
    401 | 403 => Err("WebDAV 认证失败，请检查账号或应用密码".to_string()),
    404 | 409 => Err(format!(
      "远端目录不存在（HTTP {status}），请先在 WebDAV 网盘中创建对应目录"
    )),
    _ => Err(format!("上传到 WebDAV 失败（HTTP {status}）")),
  }
}

pub async fn download_webdav_bundle(
  app: &tauri::AppHandle,
  raw_url: &str,
  username: &str,
  password: &str,
  raw_filename: Option<&str>,
) -> Result<String, String> {
  let (_, _, full_url) = normalize_webdav_target(raw_url, raw_filename)?;
  let headers = build_webdav_headers(username, password, None);
  let (status, body) = webdav_http_request(app, "GET", &full_url, headers, None).await?;
  match status {
    200..=299 => {
      let trimmed = body.trim().to_string();
      if trimmed.is_empty() {
        return Err("远端 WebDAV 备份文件为空".to_string());
      }
      if trimmed.len() > MAX_SYNC_BODY_BYTES {
        return Err("远端 WebDAV 备份文件体积超出限制".to_string());
      }
      Ok(trimmed)
    }
    401 | 403 => Err("WebDAV 认证失败，请检查账号或应用密码".to_string()),
    404 => Err("远端尚无备份文件，请先在源设备点击「加密上传到 WebDAV」".to_string()),
    _ => Err(format!("从 WebDAV 拉取失败（HTTP {status}）")),
  }
}

// ---------- v36.2：6 项同步内容勾选（推送前裁剪 + 拉取过滤共用） ----------

/// v36.2：剔除正文里的内联 base64 数据 URI（`data:...;base64,....`），纯文字原样保留。
/// 只处理看起来像 data URI 且 `;base64,` 出现在头部 80 字节内且不含空白/括号的片段，避免误伤普通文字。
pub fn strip_inline_base64_data(content: &str) -> String {
  if !content.contains("data:") || !content.contains(";base64,") {
    return content.to_string();
  }
  let mut out = String::with_capacity(content.len());
  let mut rest = content;
  while let Some(pos) = rest.find("data:") {
    out.push_str(&rest[..pos]);
    let after = &rest[pos..];
    let mut stripped = false;
    if let Some(b64_pos) = after.find(";base64,") {
      let header = &after[..b64_pos];
      let header_clean = b64_pos <= 80
        && !header.chars().any(|c| {
          c.is_whitespace() || matches!(c, ')' | '(' | '"' | '\'' | ']' | '[' | '>' | '<')
        });
      if header_clean {
        let payload_start = pos + b64_pos + ";base64,".len();
        let tail = &rest[payload_start..];
        let end_rel = tail
          .char_indices()
          .find(|(_, c)| {
            c.is_whitespace() || matches!(c, ')' | '(' | '"' | '\'' | ']' | '[' | '>' | '<')
          })
          .map(|(i, _)| i)
          .unwrap_or(tail.len());
        rest = &rest[payload_start + end_rel..];
        stripped = true;
      }
    }
    if !stripped {
      out.push_str("data:");
      rest = &rest[pos + "data:".len()..];
    }
  }
  out.push_str(rest);
  out
}

/// v38：图片/附件细分类型（与 `ChatMediaKinds` 的 9 个布尔字段一一对应）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatMediaKind {
  Image,
  Video,
  Audio,
  Word,
  Ppt,
  Excel,
  Pdf,
  Archive,
  Other,
}

/// v38：按 MIME / data: URL 头 / 文件名或 URL 扩展名判断一条图片或附件的细分类型。
pub fn classify_chat_media_kind(
  mime_type: Option<&str>,
  name_or_path: Option<&str>,
  url: Option<&str>,
) -> ChatMediaKind {
  fn from_mime(raw: &str) -> Option<ChatMediaKind> {
    let m = raw.trim().to_ascii_lowercase();
    if m.is_empty() {
      return None;
    }
    if m.starts_with("image/") {
      return Some(ChatMediaKind::Image);
    }
    if m.starts_with("video/") {
      return Some(ChatMediaKind::Video);
    }
    if m.starts_with("audio/") {
      return Some(ChatMediaKind::Audio);
    }
    if m == "application/pdf" {
      return Some(ChatMediaKind::Pdf);
    }
    if m.contains("msword") || m.contains("wordprocessingml") {
      return Some(ChatMediaKind::Word);
    }
    if m.contains("presentationml") || m.contains("ms-powerpoint") {
      return Some(ChatMediaKind::Ppt);
    }
    if m.contains("ms-excel") || m.contains("spreadsheetml") || m == "text/csv" {
      return Some(ChatMediaKind::Excel);
    }
    if m.contains("zip")
      || m.contains("rar")
      || m.contains("7z")
      || m.contains("x-tar")
      || m.contains("gzip")
      || m.contains("bzip")
      || m.contains("x-xz")
    {
      return Some(ChatMediaKind::Archive);
    }
    None
  }
  fn ext_of(raw: &str) -> Option<String> {
    let clean = raw.split('?').next().unwrap_or(raw);
    let clean = clean.split('#').next().unwrap_or(clean);
    let base = clean.rsplit('/').next().unwrap_or(clean);
    let (_, ext) = base.rsplit_once('.')?;
    let e = ext.trim().to_ascii_lowercase();
    if e.is_empty() || e.len() > 8 || !e.chars().all(|c| c.is_ascii_alphanumeric()) {
      return None;
    }
    Some(e)
  }
  fn from_ext(ext: &str) -> Option<ChatMediaKind> {
    match ext {
      "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "svg" | "avif" | "heic" | "heif" | "ico"
      | "tif" | "tiff" => Some(ChatMediaKind::Image),
      "mp4" | "mov" | "avi" | "mkv" | "webm" | "m4v" | "mpg" | "mpeg" | "wmv" | "flv" | "3gp" => {
        Some(ChatMediaKind::Video)
      }
      "mp3" | "wav" | "ogg" | "opus" | "m4a" | "flac" | "aac" | "wma" | "amr" => {
        Some(ChatMediaKind::Audio)
      }
      "doc" | "docx" => Some(ChatMediaKind::Word),
      "ppt" | "pptx" => Some(ChatMediaKind::Ppt),
      "xls" | "xlsx" | "csv" => Some(ChatMediaKind::Excel),
      "pdf" => Some(ChatMediaKind::Pdf),
      "zip" | "rar" | "7z" | "tar" | "gz" | "tgz" | "bz2" | "xz" => Some(ChatMediaKind::Archive),
      _ => None,
    }
  }
  // 1) data: URL 头里的 MIME（如 data:image/png;base64,...）
  if let Some(u) = url {
    if let Some(rest) = u.strip_prefix("data:") {
      if let Some(semi) = rest.find(';') {
        if let Some(k) = from_mime(&rest[..semi]) {
          return k;
        }
      }
    }
  }
  // 2) 显式 MIME（声明了能识别的类型就直接用）
  if let Some(m) = mime_type {
    if let Some(k) = from_mime(m) {
      return k;
    }
  }
  // 3) 扩展名：先看名字 / 本地路径，再看 URL
  for cand in [name_or_path, url] {
    if let Some(c) = cand {
      if let Some(ext) = ext_of(c) {
        if let Some(k) = from_ext(&ext) {
          return k;
        }
      }
    }
  }
  ChatMediaKind::Other
}

/// v38：该细分类型是否被勾选允许同步。
pub fn media_kind_allowed(kinds: &ChatMediaKinds, kind: ChatMediaKind) -> bool {
  match kind {
    ChatMediaKind::Image => kinds.image,
    ChatMediaKind::Video => kinds.video,
    ChatMediaKind::Audio => kinds.audio,
    ChatMediaKind::Word => kinds.word,
    ChatMediaKind::Ppt => kinds.ppt,
    ChatMediaKind::Excel => kinds.excel,
    ChatMediaKind::Pdf => kinds.pdf,
    ChatMediaKind::Archive => kinds.archive,
    ChatMediaKind::Other => kinds.other,
  }
}

/// v38：剥掉正文里被禁用的 data:<mime>;base64 内联附件（保留允许的类型）。允许全部时直接返回原文。
pub fn strip_inline_base64_by_kinds(content: &str, kinds: &ChatMediaKinds) -> String {
  if kinds.all_enabled() || !content.contains("data:") || !content.contains(";base64,") {
    return content.to_string();
  }
  let mut out = String::with_capacity(content.len());
  let mut rest = content;
  while let Some(pos) = rest.find("data:") {
    out.push_str(&rest[..pos]);
    let after = &rest[pos..];
    let mut handled = false;
    if let Some(b64_pos) = after.find(";base64,") {
      let header = &after[..b64_pos];
      let header_clean = b64_pos <= 80
        && !header.chars().any(|c| {
          c.is_whitespace() || matches!(c, ')' | '(' | '"' | '\'' | ']' | '[' | '>' | '<')
        });
      if header_clean {
        let mime = header.strip_prefix("data:").unwrap_or(header);
        let payload_start = pos + b64_pos + ";base64,".len();
        let tail = &rest[payload_start..];
        let end_rel = tail
          .char_indices()
          .find(|(_, c)| {
            c.is_whitespace() || matches!(c, ')' | '(' | '"' | '\'' | ']' | '[' | '>' | '<')
          })
          .map(|(i, _)| i)
          .unwrap_or(tail.len());
        let chunk_end = payload_start + end_rel;
        let kind = classify_chat_media_kind(Some(mime), None, None);
        if media_kind_allowed(kinds, kind) {
          out.push_str(&rest[..chunk_end]);
        }
        rest = &rest[chunk_end..];
        handled = true;
      }
    }
    if !handled {
      out.push_str("data:");
      rest = &rest[pos + "data:".len()..];
    }
  }
  out.push_str(rest);
  out
}

/// v38：去掉一条消息里被禁用的细分类型媒体（media 字段 + 正文内联 base64），保留允许的类型。
pub fn filter_message_media_by_kinds(msg: &mut crate::storage::GroupChatMessage, kinds: &ChatMediaKinds) {
  if kinds.all_enabled() {
    return;
  }
  msg.media.retain(|m| {
    let kind = classify_chat_media_kind(
      m.mime_type.as_deref(),
      m.name.as_deref().or(m.local_path.as_deref()),
      Some(m.url.as_str()),
    );
    media_kind_allowed(kinds, kind)
  });
  if msg.content.contains("data:") && msg.content.contains(";base64,") {
    msg.content = strip_inline_base64_by_kinds(&msg.content, kinds);
  }
}

/// v38：按细分类型裁剪整份同步包里的图片/附件（消息 media + 内联 data URL + 随包附件 blobs）。
pub fn filter_payload_media_by_kinds(payload: &mut SyncBundlePayload, kinds: &ChatMediaKinds) {
  if kinds.all_enabled() {
    return;
  }
  for grp in &mut payload.group_chats {
    for msg in &mut grp.messages {
      filter_message_media_by_kinds(msg, kinds);
    }
  }
  for dc in &mut payload.direct_chats {
    for msg in &mut dc.messages {
      filter_message_media_by_kinds(msg, kinds);
    }
    for topic in &mut dc.archived_topics {
      for msg in &mut topic.messages {
        filter_message_media_by_kinds(msg, kinds);
      }
    }
  }
  payload.sync_media_blobs.retain(|fname, blob| {
    let kind = classify_chat_media_kind(
      blob.mime_type.as_deref(),
      blob.name.as_deref().or(Some(fname.as_str())),
      Some(fname.as_str()),
    );
    media_kind_allowed(kinds, kind)
  });
}

/// v38：去掉一条聊天消息里的图片/附件（media 字段 + 正文内联 base64），不影响文字内容。
pub fn strip_message_media(msg: &mut crate::storage::GroupChatMessage) {
  if !msg.media.is_empty() {
    msg.media.clear();
  }
  if msg.content.contains("data:") && msg.content.contains(";base64,") {
    msg.content = strip_inline_base64_data(&msg.content);
  }
}

/// v36.2：按 6 项内容勾选裁剪待上传的同步包。
/// 取消勾选的类别在加密上传前就被剔除（云端永远收不到这些内容）；不改变本机任何数据。
pub fn filter_sync_payload_by_selection(payload: &mut SyncBundlePayload, sel: &SyncContentSelection) {
  // v38：核心同步（账号与登录态 / 代理与代理池 / 群聊名单与配置）默认开启且锁定不可关闭，不再按这三项裁剪；
  // 软件设置与界面偏好（app_config / Google Drive 授权 / 提示词 / 笔记 / 自定义平台 / 平台顺序）恒不同步，
  // 保证电脑端与手机端各自的设置、界面偏好互不覆盖；只保留「文字」+ 6 个图片/附件细分开关按勾选裁剪。
  let _ = (sel.accounts_and_cookies, sel.proxies, sel.group_defs);
  payload.app_config = None;
  payload.synced_google_drive = None;
  payload.prompt_templates.clear();
  payload.notes.clear();
  payload.custom_providers.clear();
  payload.provider_order.clear();
  if !sel.chat_text {
    for grp in &mut payload.group_chats {
      grp.messages.clear();
    }
    payload.direct_chats.clear();
  }
  if !sel.chat_media {
    for grp in &mut payload.group_chats {
      for msg in &mut grp.messages {
        strip_message_media(msg);
      }
    }
    for dc in &mut payload.direct_chats {
      for msg in &mut dc.messages {
        strip_message_media(msg);
      }
      for topic in &mut dc.archived_topics {
        for msg in &mut topic.messages {
          strip_message_media(msg);
        }
      }
    }
    payload.sync_media_blobs.clear();
  } else {
    // v38：总开关开启时，再按「图片 / 视频音频 / Word / PDF / Excel / 其他附件」细分勾选裁剪（未设置 = 全开，行为与旧版一致）。
    let kinds = sel.effective_media_kinds();
    if !kinds.all_enabled() {
      filter_payload_media_by_kinds(payload, &kinds);
    }
  }
}

/// v38（H4）：估算同步包 6 类内容的明文字节数（不加密、不重复打包）——供 `cf_sync_estimate_sizes`
/// 展示每类占用，不再为了估算而全量打包 + 加密 7 次。
/// 返回顺序：`[accounts_and_cookies, proxies, settings, group_defs, chat_text, chat_media]`。
/// 口径与「全开密文长度 − 去掉该类后密文长度」一致：各类别按同一份 payload 的对应字段序列化字节数统计；
/// `chat_text` 含消息正文（与之前一样包含其中的媒体），`chat_media` 仅消息里的媒体与内嵌附件，两者不互斥。
pub fn estimate_sync_payload_categories(payload: &SyncBundlePayload) -> [u64; 6] {
  fn json_bytes<T: serde::Serialize>(value: &T) -> u64 {
    serde_json::to_vec(value)
      .map(|buf| buf.len() as u64)
      .unwrap_or(0)
  }

  let accounts = json_bytes(&payload.accounts)
    .saturating_add(json_bytes(&payload.account_cookies))
    .saturating_add(json_bytes(&payload.dot_oauth_credentials))
    .saturating_add(json_bytes(&payload.fp_seeds))
    .saturating_add(json_bytes(&payload.pickle_short_tickets))
    .saturating_add(json_bytes(&payload.external_agents));

  let mut proxies = json_bytes(&payload.proxy_pools);
  for acc in &payload.accounts {
    proxies = proxies.saturating_add(json_bytes(&(
      &acc.proxy_url,
      acc.proxy_via_relay,
      &acc.proxy_pool_id,
      &acc.proxy_pool_node_id,
      &acc.proxy_session_nonce,
    )));
  }

  let settings = json_bytes(&payload.app_config)
    .saturating_add(json_bytes(&payload.synced_google_drive))
    .saturating_add(json_bytes(&payload.prompt_templates))
    .saturating_add(json_bytes(&payload.notes))
    .saturating_add(json_bytes(&payload.custom_providers))
    .saturating_add(json_bytes(&payload.provider_order));

  let mut group_defs = 0u64;
  let mut chat_text = 0u64;
  let mut chat_media = 0u64;
  for grp in &payload.group_chats {
    group_defs = group_defs.saturating_add(json_bytes(&(
      &grp.members,
      &grp.member_roles,
      &grp.thread_bindings,
      &grp.commander,
      &grp.shared_context,
      &grp.shared_skills,
      &grp.task_cards,
      &grp.relay_templates,
    )));
    chat_text = chat_text.saturating_add(json_bytes(&grp.messages));
    for msg in &grp.messages {
      chat_media = chat_media.saturating_add(json_bytes(&msg.media));
    }
  }
  chat_text = chat_text.saturating_add(json_bytes(&payload.direct_chats));
  for dc in &payload.direct_chats {
    for msg in &dc.messages {
      chat_media = chat_media.saturating_add(json_bytes(&msg.media));
    }
    for topic in &dc.archived_topics {
      for msg in &topic.messages {
        chat_media = chat_media.saturating_add(json_bytes(&msg.media));
      }
    }
  }
  chat_media = chat_media.saturating_add(json_bytes(&payload.sync_media_blobs));

  [accounts, proxies, settings, group_defs, chat_text, chat_media]
}

/// v38：估算图片/附件 9 个细分类型的字节数（明文 JSON 近似值）。
/// 返回顺序：`[image, video, audio, word, ppt, excel, pdf, archive, other]`。
pub fn estimate_chat_media_kind_bytes(payload: &SyncBundlePayload) -> [u64; 9] {
  fn json_bytes<T: serde::Serialize>(value: &T) -> u64 {
    serde_json::to_vec(value)
      .map(|buf| buf.len() as u64)
      .unwrap_or(0)
  }
  fn slot(kind: ChatMediaKind) -> usize {
    match kind {
      ChatMediaKind::Image => 0,
      ChatMediaKind::Video => 1,
      ChatMediaKind::Audio => 2,
      ChatMediaKind::Word => 3,
      ChatMediaKind::Ppt => 4,
      ChatMediaKind::Excel => 5,
      ChatMediaKind::Pdf => 6,
      ChatMediaKind::Archive => 7,
      ChatMediaKind::Other => 8,
    }
  }
  let mut out = [0u64; 9];
  let mut add_media = |msg: &crate::storage::GroupChatMessage| {
    for m in &msg.media {
      let kind = classify_chat_media_kind(
        m.mime_type.as_deref(),
        m.name.as_deref().or(m.local_path.as_deref()),
        Some(m.url.as_str()),
      );
      let i = slot(kind);
      out[i] = out[i].saturating_add(json_bytes(m));
    }
  };
  for grp in &payload.group_chats {
    for msg in &grp.messages {
      add_media(msg);
    }
  }
  for dc in &payload.direct_chats {
    for msg in &dc.messages {
      add_media(msg);
    }
    for topic in &dc.archived_topics {
      for msg in &topic.messages {
        add_media(msg);
      }
    }
  }
  drop(add_media);
  for (fname, blob) in &payload.sync_media_blobs {
    let kind = classify_chat_media_kind(
      blob.mime_type.as_deref(),
      blob.name.as_deref().or(Some(fname.as_str())),
      Some(fname.as_str()),
    );
    let i = slot(kind);
    out[i] = out[i].saturating_add(json_bytes(blob));
  }
  out
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::providers::ProviderId;
  use crate::storage::{AccountRecord, AuthState};

  #[test]
  fn encrypt_decrypt_roundtrip_and_wrong_passphrase() {
    let mut cookies = BTreeMap::new();
    cookies.insert(
      "muse:11111111-1111-4111-8111-111111111111".to_string(),
      vec![ImportedCookieSpec {
        name: "sid".to_string(),
        value: "secret-val".to_string(),
        domain: ".muse.ai".to_string(),
        path: "/".to_string(),
        secure: true,
        http_only: true,
        same_site: Some("lax".to_string()),
        max_age_secs: Some(3600),
      }],
    );
    let payload = SyncBundlePayload {
      schema_version: 1,
      exported_at_ms: 1700000000000,
      source_platform: "macos".to_string(),
      accounts: vec![AccountRecord {
        provider_id: ProviderId::muse(),
        uuid: "11111111-1111-4111-8111-111111111111".to_string(),
        alias: "work@example.com".to_string(),
        created_at_ms: 1700000000000,
        auto_alias: false,
        proxy_url: None,
        proxy_via_relay: false,
        proxy_pool_id: None,
        proxy_pool_node_id: None,
        proxy_session_nonce: None,
        timezone: Some("America/New_York".to_string()),
        avatar_url: None,
        quota_text: None,
        quota_percent: None,
        quota_detail: None,
        auth_state: AuthState::Authenticated,
        auth_updated_at_ms: 0,
        cookie_expires_at_ms: None,
        cookie_session_only: false,
        lightweight_chat: false,
        cue_agents: Vec::new(),
        launch_lang: None,
        active_cue_agent_uid: None,
        browser_env: None,
        pickle_profile: None,
        pickle_headers: None,
        pickle_invite: None,
        pickle_wait_state: None,
        pickle_build_lock: None,
        pickle_phone: None,
      }],
      account_cookies: cookies,
      dot_oauth_credentials: BTreeMap::new(),
      fp_seeds: BTreeMap::new(),
      group_chats: Vec::new(),
      external_agents: Vec::new(),
      direct_chats: Vec::new(),
      custom_providers: Vec::new(),
      prompt_templates: Vec::new(),
      notes: Vec::new(),
      proxy_pools: vec![ProxyPool {
        id: "pool-socks5-test".to_string(),
        name: "Socks5 Pool".to_string(),
        proxies: vec!["socks5://127.0.0.1:1080".to_string()],
        timezone: Some("America/New_York".to_string()),
        subscription_url: None,
        node_filter: None,
        subscription_nodes: Vec::new(),
        subscription_updated_at_ms: None,
        bypass_tun: true,
        dynamic_rotating: false,
        updated_at_ms: 1700000000000,
      }],
      provider_order: Vec::new(),
      app_config: Some(SyncAppConfigBundle {
        computer_use: Some(ComputerUseSettings {
          enabled: true,
          local_brain_agent_keys: vec!["muse:11111111-1111-4111-8111-111111111111".to_string()],
          ..ComputerUseSettings::default()
        }),
        mcp_servers: vec![McpServerConfig {
          id: "mcp-1".to_string(),
          name: "Test MCP".to_string(),
          enabled: true,
          transport: crate::storage::McpTransportKind::Stdio,
          command: "npx".to_string(),
          args: vec!["-y".to_string(), "test-mcp".to_string()],
          url: String::new(),
          bearer_token: String::new(),
        }],
        local_gateway: Some(LocalGatewayConfig {
          enabled: true,
          port: 19735,
          allow_lan: false,
          api_key: "gw-test".to_string(),
          pools: Vec::new(),
        }),
        preferences: Some(SyncAppPreferences {
          prevent_sleep: Some(true),
          ui_zoom_percent: Some(110),
          ..SyncAppPreferences::default()
        }),
        ..SyncAppConfigBundle::default()
      }),
      sync_media_blobs: BTreeMap::new(),
      pickle_short_tickets: BTreeMap::new(),
      sync_selection: None,
      synced_chrome_version: Some("159.0.8154.59".to_string()),
      synced_google_drive: Some(SyncedGoogleDriveConfig {
        client_id: "cid".to_string(),
        client_secret: "csec".to_string(),
        refresh_token: "rtoken".to_string(),
        filename: "command-room-sync.maam".to_string(),
        slot_id: "default".to_string(),
        sync_passphrase: "pass1234".to_string(),
      }),
      mail_accounts: Vec::new(),
      mail_secrets: BTreeMap::new(),
    };

    let encrypted = encrypt_sync_bundle(&payload, "pass1234").expect("encrypt ok");
    let err = decrypt_sync_bundle(&encrypted, "wrong999").unwrap_err();
    assert!(err.contains("口令错误"));
    let dec = decrypt_sync_bundle(&encrypted, "pass1234").expect("decrypt ok");
    assert_eq!(dec.accounts.len(), 1);
    assert_eq!(dec.accounts[0].alias, "work@example.com");
    assert_eq!(dec.proxy_pools.len(), 1);
    assert_eq!(dec.proxy_pools[0].proxies, vec!["socks5://127.0.0.1:1080".to_string()]);
    assert_eq!(dec.proxy_pools[0].updated_at_ms, 1700000000000);
    assert_eq!(
      dec.account_cookies["muse:11111111-1111-4111-8111-111111111111"][0].value,
      "secret-val"
    );
    let cfg = dec.app_config.as_ref().expect("app_config present");
    assert!(cfg.computer_use.as_ref().is_some_and(|cu| cu.enabled && cu.local_brain_agent_keys.len() == 1));
    assert_eq!(cfg.mcp_servers.len(), 1);
    assert_eq!(cfg.mcp_servers[0].name, "Test MCP");
    assert!(cfg.local_gateway.as_ref().is_some_and(|gw| gw.enabled && gw.port == 19735));
    assert_eq!(cfg.preferences.as_ref().and_then(|p| p.ui_zoom_percent), Some(110));

    let mut legacy_payload = dec;
    legacy_payload.app_config = None;
    let legacy_enc = encrypt_sync_bundle(&legacy_payload, "pass1234").expect("legacy encrypt");
    let legacy_dec = decrypt_sync_bundle(&legacy_enc, "pass1234").expect("legacy decrypt");
    assert!(legacy_dec.app_config.is_none());
    // v35：电脑端内核版本 / Google Drive 同步配置随包往返。
    assert_eq!(dec.synced_chrome_version.as_deref(), Some("159.0.8154.59"));
    let gd = dec.synced_google_drive.as_ref().expect("synced_google_drive present");
    assert_eq!(gd.client_id, "cid");
    assert_eq!(gd.refresh_token, "rtoken");
  }

  /// v35：旧包（`cueDirectChats` 字段名）仍可正常解析为 `direct_chats`；新包写出 `directChats`。
  #[test]
  fn legacy_cue_direct_chats_alias_and_v35_fields() {
    let raw = r#"{"schemaVersion":1,"exportedAtMs":1,"sourcePlatform":"windows","accounts":[],"cueDirectChats":[{"accountUuid":"11111111-1111-4111-8111-111111111111","messages":[]}]}"#;
    let mut payload: SyncBundlePayload = serde_json::from_str(raw).expect("legacy parse");
    assert_eq!(payload.direct_chats.len(), 1);
    assert!(payload.synced_chrome_version.is_none());
    assert!(payload.synced_google_drive.is_none());

    payload.synced_chrome_version = Some("159.0.8154.59".to_string());
    payload.synced_google_drive = Some(SyncedGoogleDriveConfig {
      client_id: "cid".to_string(),
      refresh_token: "rt".to_string(),
      ..SyncedGoogleDriveConfig::default()
    });
    let json = serde_json::to_string(&payload).expect("serialize");
    assert!(json.contains("\"directChats\""));
    let back: SyncBundlePayload = serde_json::from_str(&json).expect("v35 parse");
    assert_eq!(back.direct_chats.len(), 1);
    assert_eq!(back.synced_chrome_version.as_deref(), Some("159.0.8154.59"));
    assert_eq!(
      back.synced_google_drive.as_ref().map(|g| g.refresh_token.as_str()),
      Some("rt")
    );
  }

  #[test]
  fn parse_lan_target_supports_sync_uri_and_rejects_public_ip() {
    let (ip, port, pass) =
      parse_lan_target("maam-sync://192.168.1.25:54321#123456", "").expect("parse uri");
    assert_eq!(ip, Ipv4Addr::new(192, 168, 1, 25));
    assert_eq!(port, 54321);
    assert_eq!(pass, "123456");

    let err = parse_lan_target("8.8.8.8:8080", "123456").unwrap_err();
    assert!(err.contains("内网"));
  }

  #[test]
  fn normalize_http_and_cloudflare_and_gist_validation() {
    let s3_url = "https://bucket.example.com/sync/vault.maam?X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Signature=abc";
    assert_eq!(
      normalize_http_sync_url(s3_url, "HTTP 同步端点").unwrap(),
      s3_url
    );
    assert!(normalize_http_sync_url("http://8.8.8.8/vault.maam", "HTTP 同步端点").is_err());
    assert!(normalize_http_sync_url("http://192.168.1.20:8080/vault.maam", "HTTP 同步端点").is_ok());

    let (header_k, header_v) = normalize_auth_header_pair("", "my-secret-token").unwrap().unwrap();
    assert_eq!(header_k, "Authorization");
    assert_eq!(header_v, "Bearer my-secret-token");

    let (_, slot, cf_url) =
      normalize_cloudflare_slot_target("https://sync.example.workers.dev/", "work_mbp", "12345678")
        .unwrap();
    assert_eq!(slot, "work_mbp");
    assert_eq!(cf_url, "https://sync.example.workers.dev/v1/cloud/work_mbp");
    assert!(normalize_cloudflare_slot_target("https://sync.example.workers.dev", "bad/slot", "12345678").is_err());

    assert_eq!(
      normalize_github_gist_id("https://gist.github.com/ldjx7/0123456789abcdef0123456789abcdef")
        .unwrap()
        .as_deref(),
      Some("0123456789abcdef0123456789abcdef")
    );
  }

  #[test]
  fn extract_github_gist_handles_inline_and_truncated() {
    let inline_json = r#"{
      "id": "abc12345",
      "files": {
        "maam-sync.maam": {
          "content": "{\"magic\":\"MAAM_SYNC\"}",
          "truncated": false,
          "raw_url": "https://gist.githubusercontent.com/u/abc12345/raw/maam-sync.maam"
        }
      }
    }"#;
    let (c1, r1) = extract_github_gist_raw_or_content(inline_json, "maam-sync.maam").unwrap();
    assert!(c1.unwrap().contains("MAAM_SYNC"));
    assert!(r1.is_none());

    let trunc_json = r#"{
      "id": "abc12345",
      "files": {
        "maam-sync.maam": {
          "content": "partial",
          "truncated": true,
          "raw_url": "https://gist.githubusercontent.com/u/abc12345/raw/maam-sync.maam"
        }
      }
    }"#;
    let (c2, r2) = extract_github_gist_raw_or_content(trunc_json, "maam-sync.maam").unwrap();
    assert!(c2.is_none());
    assert_eq!(
      r2.as_deref(),
      Some("https://gist.githubusercontent.com/u/abc12345/raw/maam-sync.maam")
    );
  }

  #[test]
  fn cloud_sync_config_uri_roundtrip() {
    let payload = CloudSyncSharePayload {
      v: 1,
      provider: CloudSyncProvider::Cloudflare,
      url: "https://my-sync.example.workers.dev".to_string(),
      username: String::new(),
      password: String::new(),
      filename: "maam-sync.maam".to_string(),
      auth_header_name: String::new(),
      auth_token: "slot-token-9988".to_string(),
      gist_id: String::new(),
      slot_id: "mac-mini".to_string(),
      sync_passphrase: "my-e2ee-passphrase".to_string(),
      auto_sync_enabled: true,
      auto_pull_on_startup: true,
      auto_push_on_auth: true,
      auto_pull_on_resume: true,
      auto_push_interval_mins: 5,
      auto_include_proxy: false,
      sync_realtime_enabled: true,
      gdrive_client_id: String::new(),
      gdrive_client_secret: String::new(),
      gdrive_refresh_token: String::new(),
    };
    let qr = encode_cloud_sync_config_uri(&payload).expect("encode cfg");
    assert!(is_cloud_sync_config_uri(&qr.config_uri));
    assert!(qr.qr_svg.contains("<svg"));
    let decoded = decode_cloud_sync_config_uri(&qr.config_uri).expect("decode cfg");
    assert_eq!(decoded.provider, CloudSyncProvider::Cloudflare);
    assert_eq!(decoded.slot_id, "mac-mini");
    assert_eq!(decoded.auth_token, "slot-token-9988");
    assert_eq!(decoded.sync_passphrase, "my-e2ee-passphrase");

    let mut gist_payload = payload.clone();
    gist_payload.provider = CloudSyncProvider::GithubGist;
    gist_payload.url = String::new();
    gist_payload.auth_token = "ghp_test_token_123456".to_string();
    gist_payload.gist_id = String::new();
    assert!(encode_cloud_sync_config_uri(&gist_payload).is_err());

    gist_payload.gist_id = "0123456789abcdef".to_string();
    let gist_qr = encode_cloud_sync_config_uri(&gist_payload).expect("encode gist cfg");
    let gist_decoded = decode_cloud_sync_config_uri(&gist_qr.config_uri).expect("decode gist cfg");
    assert_eq!(gist_decoded.provider, CloudSyncProvider::GithubGist);
    assert_eq!(gist_decoded.gist_id, "0123456789abcdef");
  }

  #[test]
  fn github_gist_raw_url_whitelist_rejects_untrusted_hosts() {
    assert!(validate_github_gist_raw_url(
      "https://gist.githubusercontent.com/u/id/raw/maam-sync.maam"
    )
    .is_ok());
    assert!(validate_github_gist_raw_url(
      "https://raw.githubusercontent.com/u/id/raw/maam-sync.maam"
    )
    .is_ok());
    assert!(validate_github_gist_raw_url("http://gist.githubusercontent.com/a").is_err());
    assert!(validate_github_gist_raw_url("https://evil.example.com/raw").is_err());
  }
}
