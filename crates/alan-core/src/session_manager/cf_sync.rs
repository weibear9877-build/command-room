//! v35：Cloudflare Worker 实时同步（Windows / iOS 通用客户端）。
//!
//! 协议（与 `scripts/cloudflare-sync-worker.js` 配套）：
//! - 房间口令在本机做两次域分离 SHA-256：
//!     roomId    = SHA-256("helm-cf-sync-room-id-v1|<口令>")    前 24 位 hex（只用于 Worker 路由）；
//!     roomToken = SHA-256("helm-cf-sync-room-token-v1|<口令>") 64 位 hex（随请求头发给 Worker 校验，
//!                 Worker 只保存 SHA-256(roomToken)，口令本身绝不离开本机）。
//! - 同步包仍是 `sync_bundle::encrypt_sync_bundle(payload, <口令>)` 的 AES-256-GCM 密文，
//!   Worker 只保存/转发密文（HTTP GET/POST `/v1/room/<roomId>`），WebSocket `/v1/ws` 只推
//!   `{ type: "updated", updatedAt }` 通知，客户端收到后再 HTTP 拉取密文（避开 WebSocket 单帧 1MiB 限制）。
//! - 同步内容与谷歌云盘/局域网一致：账号、代理、Cookie、FP# 种子、内核版本号（syncedChromeVersion）、
//!   应用配置与本地协议聊天记录（directChats / groupChats）。

use super::*;
use futures_util::{SinkExt, StreamExt};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::Mutex as StdMutex;
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

pub const CF_SYNC_ROOM_ID_DOMAIN: &str = "helm-cf-sync-room-id-v1";
pub const CF_SYNC_ROOM_TOKEN_DOMAIN: &str = "helm-cf-sync-room-token-v1";
/// v36.2：分段同步单块大小（字符 = 2MB；同步密文为 ASCII 的 JSON/base64，与字节等长）。
/// 与 Worker 端 `CHUNK_CHARS = 2 * 1024 * 1024`、拉取 `GET /chunk/<gen>/<i>` 的切片粒度完全一致。
pub const CF_SYNC_CHUNK_CHARS: usize = 2 * 1024 * 1024;
/// v36.2：分段上传 / 拉取允许的最大块数保护（256 块 × 2MB = 512MB，与 Worker 端一致）。
const CF_SYNC_MAX_CHUNKS: usize = 256;
/// 两次自动推送之间的最小间隔（毫秒），避免聊天流式输出时高频打包上传。
const CF_SYNC_MIN_PUSH_INTERVAL_MS: u64 = 2500;
const CF_SYNC_PUSH_TICK_MS: u64 = 1200;
/// v35.2（Y5）：大同步包 HTTP 总超时 = 120 秒 + 每 16KB 1 秒，上限 900 秒（15 分钟）。
/// 原 60 秒总超时会截断 30–50MB 级同步包的上传/下载（尤其手机 4G / 家用宽带上行）。
const CF_SYNC_HTTP_BASE_TIMEOUT_SECS: u64 = 120;
const CF_SYNC_HTTP_MAX_TIMEOUT_SECS: u64 = 900;
const CF_SYNC_HTTP_TIMEOUT_PER_16KB_SECS: u64 = 1;
/// v35.2（Y6）：WebSocket 超过该时长没有任何下行消息（pong 等）→ 判定半开连接并主动重连。
const CF_SYNC_WS_STALE_TIMEOUT_SECS: u64 = 70;

fn cf_sync_http_timeout_secs(body_len: usize) -> u64 {
  let extra = (body_len as u64) / 16_384 * CF_SYNC_HTTP_TIMEOUT_PER_16KB_SECS;
  CF_SYNC_HTTP_BASE_TIMEOUT_SECS
    .saturating_add(extra)
    .min(CF_SYNC_HTTP_MAX_TIMEOUT_SECS)
}

/// v35.2：口令校验失败限流（HTTP 429）统一提示文案。
fn cf_sync_429_message() -> String {
  "房间口令校验失败次数过多，已被 Worker 暂时限流（约 1 分钟），请稍后重试".to_string()
}

fn sha256_hex_str(input: &str) -> String {
  let mut hasher = Sha256::new();
  hasher.update(input.as_bytes());
  let digest = hasher.finalize();
  let mut out = String::with_capacity(64);
  for byte in digest {
    out.push_str(&format!("{byte:02x}"));
  }
  out
}

/// v35：由房间加密口令确定性派生房间 ID（24 位小写 hex，仅作 Worker 路由，不泄露口令）。
pub fn cf_sync_room_id(passphrase: &str) -> String {
  sha256_hex_str(&format!(
    "{CF_SYNC_ROOM_ID_DOMAIN}|{}",
    passphrase.trim()
  ))
  .chars()
  .take(24)
  .collect()
}

/// v35：由房间加密口令确定性派生房间校验令牌（64 位小写 hex；Worker 只保存其 SHA-256 哈希）。
pub fn cf_sync_room_token(passphrase: &str) -> String {
  sha256_hex_str(&format!(
    "{CF_SYNC_ROOM_TOKEN_DOMAIN}|{}",
    passphrase.trim()
  ))
}

/// v35：规范化并校验 Cloudflare Worker 地址（只接受 https；本地调试可用 http://localhost / 127.0.0.1）。
pub fn normalize_cf_sync_base_url(raw: &str) -> Result<String, String> {
  let trimmed = raw.trim().trim_end_matches('/');
  if trimmed.is_empty() {
    return Err("请填写 Cloudflare Worker 地址（如 https://helm-sync.xxx.workers.dev）".to_string());
  }
  let parsed = Url::parse(trimmed)
    .map_err(|_| "Worker 地址格式无效（应形如 https://helm-sync.xxx.workers.dev）".to_string())?;
  let host = parsed.host_str().unwrap_or("").trim().to_ascii_lowercase();
  if host.is_empty() {
    return Err("Worker 地址缺少主机名".to_string());
  }
  let is_local = host == "localhost" || host == "127.0.0.1" || host == "::1";
  match parsed.scheme() {
    "https" => {}
    "http" if is_local => {}
    _ => return Err("Worker 地址必须使用 https（仅本机 localhost 调试可用 http）".to_string()),
  }
  let mut out = format!("{}://{}", parsed.scheme(), host);
  if let Some(port) = parsed.port() {
    out.push_str(&format!(":{port}"));
  }
  let path = parsed.path().trim_end_matches('/');
  if !path.is_empty() && path != "/" {
    out.push_str(path);
  }
  Ok(out)
}

fn cf_sync_ws_url(base: &str, room_id: &str, token: &str, device_id: &str) -> String {
  let rest = if let Some(r) = base.strip_prefix("https://") {
    format!("wss://{r}")
  } else if let Some(r) = base.strip_prefix("http://") {
    format!("ws://{r}")
  } else {
    base.to_string()
  };
  let dev = url::form_urlencoded::byte_serialize(device_id.as_bytes()).collect::<String>();
  format!("{rest}/v1/ws?room={room_id}&token={token}&deviceId={dev}")
}

/// v35：Cloudflare Worker 实时同步运行状态（随 ManagerSnapshot 一起下发前端显示）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CfSyncStatus {
  #[serde(default)]
  pub enabled: bool,
  #[serde(default)]
  pub connecting: bool,
  #[serde(default)]
  pub connected: bool,
  #[serde(default)]
  pub room_id: String,
  #[serde(default)]
  pub last_sync_at_ms: u64,
  #[serde(default)]
  pub last_remote_exported_at_ms: u64,
  #[serde(default)]
  pub last_push_at_ms: u64,
  #[serde(default)]
  pub last_error: Option<String>,
}

/// v36.2：Cloudflare 房间云端占用元信息（`GET /v1/room/<roomId>/meta`，不含任何密文）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CfRoomMeta {
  #[serde(default)]
  pub has_snapshot: bool,
  #[serde(default)]
  pub total_bytes: u64,
  #[serde(default)]
  pub ciphertext_length: u64,
  #[serde(default)]
  pub total_chars: u64,
  #[serde(default)]
  pub chunk_count: u32,
  #[serde(default)]
  pub chunk_chars: u32,
  #[serde(default)]
  pub generation: u64,
  #[serde(default)]
  pub updated_at: u64,
  #[serde(default)]
  pub device_id: String,
  #[serde(default)]
  pub device_name: String,
  #[serde(default)]
  pub platform: String,
  #[serde(default)]
  pub upload_in_progress: bool,
}

/// v36.2：推送前每类内容的预估体积（字节，按「去掉该类后密文减小量」估算；界面换算成 MB）。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CfSyncEstimate {
  #[serde(default)]
  pub accounts_and_cookies: u64,
  #[serde(default)]
  pub proxies: u64,
  #[serde(default)]
  pub settings: u64,
  #[serde(default)]
  pub group_defs: u64,
  #[serde(default)]
  pub chat_text: u64,
  #[serde(default)]
  pub chat_media: u64,
  /// v38：图片/附件 9 个细分类型的预估字节数。
  #[serde(default)]
  pub media_image: u64,
  #[serde(default)]
  pub media_video: u64,
  #[serde(default)]
  pub media_audio: u64,
  #[serde(default)]
  pub media_word: u64,
  #[serde(default)]
  pub media_ppt: u64,
  #[serde(default)]
  pub media_excel: u64,
  #[serde(default)]
  pub media_pdf: u64,
  #[serde(default)]
  pub media_archive: u64,
  #[serde(default)]
  pub media_other: u64,
  #[serde(default)]
  pub total_bytes: u64,
  #[serde(default)]
  pub chunk_count: u32,
  #[serde(default)]
  pub chunk_chars: u32,
}

pub struct CfSyncRuntime {
  stop_tx: watch::Sender<u64>,
  generation: AtomicU64,
  status: StdMutex<CfSyncStatus>,
  /// 本进程最近一次成功推送的同步包 `exportedAtMs`（用于识别 Worker 回推的自己那份快照）。
  last_pushed_exported_at_ms: AtomicU64,
  /// 本进程最近一次已合并的远端同步包 `exportedAtMs`。
  last_applied_remote_at_ms: AtomicU64,
  /// 本进程最近一次与实时同步对齐时的 `store_mutation_version`（用于抑制刚合并完又回推）。
  last_pushed_mutation_version: AtomicU64,
}

impl CfSyncRuntime {
  pub fn new() -> Arc<Self> {
    let (stop_tx, _) = watch::channel(0u64);
    Arc::new(Self {
      stop_tx,
      generation: AtomicU64::new(0),
      status: StdMutex::new(CfSyncStatus::default()),
      last_pushed_exported_at_ms: AtomicU64::new(0),
      last_applied_remote_at_ms: AtomicU64::new(0),
      last_pushed_mutation_version: AtomicU64::new(0),
    })
  }

  pub fn status(&self) -> CfSyncStatus {
    self
      .status
      .lock()
      .map(|g| g.clone())
      .unwrap_or_default()
  }

  fn set_status(&self, next: CfSyncStatus) {
    if let Ok(mut g) = self.status.lock() {
      *g = next;
    }
  }

  fn update_status<F: FnOnce(&mut CfSyncStatus)>(&self, gen_id: u64, f: F) {
    if self.generation.load(Ordering::SeqCst) != gen_id {
      return;
    }
    if let Ok(mut g) = self.status.lock() {
      f(&mut g);
    }
  }

  pub fn stop(&self) {
    let next = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
    let _ = self.stop_tx.send(next);
    self.set_status(CfSyncStatus::default());
  }

  /// 按最新配置（重新）启动实时同步任务；`enabled=false` 或配置不完整时停止并清空状态。
  pub async fn sync_with_config(
    self: &Arc<Self>,
    mgr: Arc<SessionManager>,
    app: AppHandle,
    cfg: CfSyncConfig,
  ) {
    let next_gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
    let _ = self.stop_tx.send(next_gen);
    let pass = cfg.passphrase.trim().to_string();
    // v35.2（Y3）：把持久化的“已合并远端 exportedAtMs”载入内存，避免重启后重放同一份远端快照
    // 覆盖本机离线修改的别名 / 代理 / 配置。
    self
      .last_applied_remote_at_ms
      .store(cfg.last_applied_remote_at_ms, Ordering::SeqCst);
    let active = cfg.enabled && !cfg.url.trim().is_empty() && pass.chars().count() >= 4;
    if !active {
      self.set_status(CfSyncStatus::default());
      return;
    }
    let base = match normalize_cf_sync_base_url(&cfg.url) {
      Ok(v) => v,
      Err(err) => {
        self.set_status(CfSyncStatus {
          enabled: true,
          last_error: Some(err),
          ..CfSyncStatus::default()
        });
        return;
      }
    };
    let room_id = cf_sync_room_id(&pass);
    let token = cf_sync_room_token(&pass);
    self.set_status(CfSyncStatus {
      enabled: true,
      connecting: true,
      room_id: room_id.clone(),
      ..CfSyncStatus::default()
    });
    let device_id = {
      let locked = mgr.inner.lock().await;
      locked.store.settings.webdav.sync_device_id.clone()
    };
    let runtime = Arc::clone(self);
    let mut stop_rx = self.stop_tx.subscribe();
    tauri::async_runtime::spawn(async move {
      let mut backoff_secs = 2u64;
      loop {
        if runtime.generation.load(Ordering::SeqCst) != next_gen {
          break;
        }
        runtime.update_status(next_gen, |st| {
          st.connecting = true;
          st.connected = false;
        });
        mgr.emit_current_snapshot(&app).await;

        // 1) 连 WS 之前先 HTTP 拉一次：远端有比本机更新的同步包就先合并。
        match cf_fetch_remote_payload_with_pass(&app, &base, &room_id, &token, &pass).await {
          Ok(Some(payload)) => {
            runtime
              .apply_remote_payload(Arc::clone(&mgr), &app, next_gen, payload)
              .await;
          }
          Ok(None) => {}
          Err(err) => {
            runtime.update_status(next_gen, |st| {
              st.last_error = Some(err);
            });
          }
        }

        // 2) WebSocket 长连接（只收 updated 通知 + ping/pong）。
        let ws_url = cf_sync_ws_url(&base, &room_id, &token, &device_id);
        let mut request = match ws_url.as_str().into_client_request() {
          Ok(r) => r,
          Err(err) => {
            runtime.update_status(next_gen, |st| {
              st.last_error = Some(format!("构造实时同步请求失败: {err}"));
            });
            break;
          }
        };
        if let Ok(value) = tokio_tungstenite::tungstenite::http::HeaderValue::from_str(&format!(
          "Helm-CFSync/1.0 ({})",
          crate::platform::current_platform_name()
        )) {
          request
            .headers_mut()
            .insert(tokio_tungstenite::tungstenite::http::header::USER_AGENT, value);
        }
        let connected = tokio::select! {
          _ = stop_rx.changed() => break,
          res = tokio_tungstenite::connect_async(request) => res,
        };
        let (ws_stream, _) = match connected {
          Ok(pair) => pair,
          Err(err) => {
            let hint = match &err {
              tokio_tungstenite::tungstenite::Error::Http(resp)
                if resp.status() == tokio_tungstenite::tungstenite::http::StatusCode::FORBIDDEN =>
              {
                "房间口令校验失败（403）：两台设备请填写完全相同的房间加密口令".to_string()
              }
              tokio_tungstenite::tungstenite::Error::Http(resp)
                if resp.status() == tokio_tungstenite::tungstenite::http::StatusCode::NOT_FOUND =>
              {
                "Worker 缺少 /v1/ws 接口，请确认已粘贴本版 scripts/cloudflare-sync-worker.js 并重新部署".to_string()
              }
              _ => format!("连接实时同步通道失败: {err}"),
            };
            runtime.update_status(next_gen, |st| {
              st.connecting = false;
              st.connected = false;
              st.last_error = Some(hint);
            });
            mgr.emit_current_snapshot(&app).await;
            tokio::select! {
              _ = stop_rx.changed() => break,
              _ = tokio::time::sleep(std::time::Duration::from_secs(backoff_secs)) => {}
            }
            backoff_secs = (backoff_secs * 2).min(30);
            continue;
          }
        };

        backoff_secs = 2;
        runtime.update_status(next_gen, |st| {
          st.connecting = false;
          st.connected = true;
          st.last_error = None;
        });
        mgr.emit_current_snapshot(&app).await;

        let (mut ws_tx, mut ws_rx) = ws_stream.split();
        let _ = ws_tx
          .send(tokio_tungstenite::tungstenite::Message::Text(
            serde_json::json!({ "type": "hello", "deviceId": device_id }).to_string().into(),
          ))
          .await;
        let mut heartbeat = tokio::time::interval(std::time::Duration::from_secs(25));
        heartbeat.tick().await;
        let mut push_tick =
          tokio::time::interval(std::time::Duration::from_millis(CF_SYNC_PUSH_TICK_MS));
        push_tick.tick().await;
        let mut last_rx_at = tokio::time::Instant::now();
        // v35.4（H3）：同一时间只允许一个后台上传任务，避免慢速大包阻塞 WS 心跳/读循环触发 70 秒断线重连。
        let push_in_flight = Arc::new(AtomicBool::new(false));

        // v35.2（Y6）：welcome / updated 通知只往队列里投一条消息，拉取 + 解密 + 合并交给独立异步任务，
        // 绝不阻塞 WS 主循环（心跳 / pong 超时判断 / 推送 / 后续通知照常处理）；
        // 合并前会再次校验 generation，停止或重配后旧房间的结果不会写入。
        let (merge_tx, mut merge_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
        let merge_runtime = Arc::clone(&runtime);
        let merge_mgr = Arc::clone(&mgr);
        let merge_app = app.clone();
        let merge_base = base.clone();
        let merge_room = room_id.clone();
        let merge_token = token.clone();
        let merge_pass = pass.clone();
        let merge_handle = tauri::async_runtime::spawn(async move {
          while merge_rx.recv().await.is_some() {
            if merge_runtime.generation.load(Ordering::SeqCst) != next_gen {
              break;
            }
            match cf_fetch_remote_payload_with_pass(&merge_app, &merge_base, &merge_room, &merge_token, &merge_pass).await {
              Ok(Some(payload)) => {
                merge_runtime
                  .apply_remote_payload(Arc::clone(&merge_mgr), &merge_app, next_gen, payload)
                  .await;
              }
              Ok(None) => {}
              Err(err) => {
                merge_runtime.update_status(next_gen, |st| {
                  st.last_error = Some(err);
                });
              }
            }
          }
        });

        loop {
          if runtime.generation.load(Ordering::SeqCst) != next_gen {
            merge_handle.abort();
            let _ = ws_tx.close().await;
            return;
          }
          tokio::select! {
            _ = stop_rx.changed() => {
              merge_handle.abort();
              let _ = ws_tx.close().await;
              return;
            }
            _ = heartbeat.tick() => {
              // v35.2（Y6）：超过 70 秒没有收到任何下行消息（包括 pong）→ 判定半开连接，跳出重连。
              if last_rx_at.elapsed() >= std::time::Duration::from_secs(CF_SYNC_WS_STALE_TIMEOUT_SECS) {
                break;
              }
              let ping = serde_json::json!({ "type": "ping" }).to_string();
              if ws_tx.send(tokio_tungstenite::tungstenite::Message::Text(ping.into())).await.is_err() {
                break;
              }
            }
            _ = push_tick.tick() => {
              let cur_ver = super::store_mutation_version();
              let pushed_ver = runtime.last_pushed_mutation_version.load(Ordering::SeqCst);
              if cur_ver == 0 || cur_ver == pushed_ver {
                continue;
              }
              let last_push_at = runtime.status().last_push_at_ms;
              if last_push_at > 0 && now_ms().saturating_sub(last_push_at) < CF_SYNC_MIN_PUSH_INTERVAL_MS {
                continue;
              }
              // v35.4（H3）：push_local_payload 放到独立后台任务，不阻塞 select! 的心跳 / 读循环；
              // 慢速大包上传即使超过 70 秒，WS 仍能持续收发 pong，不会被误判断线重连。
              if push_in_flight.swap(true, Ordering::SeqCst) {
                continue;
              }
              let push_rt = Arc::clone(&runtime);
              let push_mgr = Arc::clone(&mgr);
              let push_app = app.clone();
              let push_base = base.clone();
              let push_room = room_id.clone();
              let push_token = token.clone();
              let push_pass = pass.clone();
              let push_device = device_id.clone();
              let push_flag = Arc::clone(&push_in_flight);
              tauri::async_runtime::spawn(async move {
                push_rt
                  .push_local_payload(
                    push_mgr,
                    &push_app,
                    next_gen,
                    &push_base,
                    &push_room,
                    &push_token,
                    &push_pass,
                    &push_device,
                  )
                  .await;
                push_flag.store(false, Ordering::SeqCst);
              });
            }
            msg_opt = ws_rx.next() => {
              let Some(msg_res) = msg_opt else { break; };
              let Ok(msg) = msg_res else { break; };
              last_rx_at = tokio::time::Instant::now();
              match msg {
                tokio_tungstenite::tungstenite::Message::Text(txt) => {
                  let Ok(val) = serde_json::from_str::<serde_json::Value>(&txt) else { continue; };
                  match val.get("type").and_then(|v| v.as_str()).unwrap_or("") {
                    "welcome" => {
                      let has_snapshot = val.get("hasSnapshot").and_then(|v| v.as_bool()).unwrap_or(false);
                      let src_dev = val.get("deviceId").and_then(|v| v.as_str()).unwrap_or("");
                      if has_snapshot && src_dev != device_id {
                        let _ = merge_tx.send(());
                      }
                    }
                    "updated" => {
                      let src_dev = val.get("deviceId").and_then(|v| v.as_str()).unwrap_or("");
                      if src_dev != device_id {
                        let _ = merge_tx.send(());
                      }
                    }
                    "pong" => {}
                    _ => {}
                  }
                }
                tokio_tungstenite::tungstenite::Message::Ping(_) => {}
                tokio_tungstenite::tungstenite::Message::Pong(_) => {}
                tokio_tungstenite::tungstenite::Message::Close(_) => break,
                _ => {}
              }
            }
          }
        }
        merge_handle.abort();

        runtime.update_status(next_gen, |st| {
          st.connected = false;
          st.connecting = true;
        });
        mgr.emit_current_snapshot(&app).await;
        tokio::select! {
          _ = stop_rx.changed() => break,
          _ = tokio::time::sleep(std::time::Duration::from_secs(backoff_secs)) => {}
        }
        backoff_secs = (backoff_secs * 2).min(30);
      }
    });
  }

  /// v35.2：把“已合并的远端 exportedAtMs”写入持久化配置（防重启后重放旧远端快照覆盖本地新修改）。
  async fn persist_last_applied_remote(mgr: &Arc<SessionManager>, remote_at: u64) {
    let mut locked = mgr.inner.lock().await;
    if locked.store.settings.cf_sync.last_applied_remote_at_ms != remote_at {
      locked.store.settings.cf_sync.last_applied_remote_at_ms = remote_at;
      let _ = locked.persist_metadata();
    }
  }

  /// 合并一份远端同步包（若它不比本机已合并的那份新，则忽略）。
  async fn apply_remote_payload(
    self: &Arc<Self>,
    mgr: Arc<SessionManager>,
    app: &AppHandle,
    gen_id: u64,
    payload: crate::sync_bundle::SyncBundlePayload,
  ) -> bool {
    if self.generation.load(Ordering::SeqCst) != gen_id {
      return false;
    }
    let remote_at = payload.exported_at_ms;
    let already = self.last_applied_remote_at_ms.load(Ordering::SeqCst);
    if remote_at == 0 || remote_at <= already {
      return false;
    }
    if remote_at == self.last_pushed_exported_at_ms.load(Ordering::SeqCst) {
      // Worker 回推的是本机刚推上去的那份，无需合并，只记下已见（并持久化，重启后不再重放）。
      self.last_applied_remote_at_ms.store(remote_at, Ordering::SeqCst);
      Self::persist_last_applied_remote(&mgr, remote_at).await;
      return false;
    }
    // 记录合并前本地未推送的变更版本：合并后不能把它们误标成“已推送”。
    let local_ver_before = super::store_mutation_version();
    let pushed_ver_before = self.last_pushed_mutation_version.load(Ordering::SeqCst);
    // 写入前再次校验 generation（拉取/解密期间可能已停止或重配同步）。
    if self.generation.load(Ordering::SeqCst) != gen_id {
      return false;
    }
    let selection = {
      let locked = mgr.inner.lock().await;
      locked.store.settings.cf_sync.content.clone()
    };
    match mgr
      .apply_sync_bundle_with_selection(app, payload, true, true, Some(selection))
      .await
    {
      Ok(_res) => {
        self.last_applied_remote_at_ms.store(remote_at, Ordering::SeqCst);
        Self::persist_last_applied_remote(&mgr, remote_at).await;
        let after_ver = super::store_mutation_version();
        // v35.2（Y3/Y4）：合并结果 = 远端新增 ∪ 本地未推变更，不能在合并后把当前版本标成“已推送”。
        // 只要本次合并带来了变化、或合并前本地还有未推送的变更，就把版本号推进一格并清掉已推送标记，
        // 让 WS 推送循环（/ 手动同步）主动把并集回推到 Worker，两端最终一致。
        let has_local_delta = after_ver != local_ver_before
          || (local_ver_before != 0 && local_ver_before != pushed_ver_before);
        if has_local_delta {
          super::bump_store_mutation_version();
          self.last_pushed_mutation_version.store(0, Ordering::SeqCst);
        } else {
          self
            .last_pushed_mutation_version
            .store(after_ver, Ordering::SeqCst);
        }
        self.update_status(gen_id, |st| {
          st.last_sync_at_ms = now_ms();
          st.last_remote_exported_at_ms = remote_at;
          st.last_error = None;
        });
        mgr.emit_current_snapshot(app).await;
        true
      }
      Err(err) => {
        self.update_status(gen_id, |st| {
          st.last_error = Some(format!("合并远端实时同步包失败: {err}"));
        });
        mgr.emit_current_snapshot(app).await;
        false
      }
    }
  }

  /// 打包本机最新同步包 → AES-256-GCM 加密 → v36.2 按 2MB 逐块分段上传到 Worker（兼容旧 Worker 整包 POST）。
  #[allow(clippy::too_many_arguments)]
  async fn push_local_payload(
    self: &Arc<Self>,
    mgr: Arc<SessionManager>,
    app: &AppHandle,
    gen_id: u64,
    base: &str,
    room_id: &str,
    token: &str,
    pass: &str,
    device_id: &str,
  ) {
    let target_ver = super::store_mutation_version();
    let sel = {
      let locked = mgr.inner.lock().await;
      locked.store.settings.cf_sync.content.clone()
    };
    let (mut payload, _cookie_count) = match mgr
      .build_sync_bundle_payload_with_selection(app, &sel, None)
      .await
    {
      Ok(v) => v,
      Err(err) => {
        self.update_status(gen_id, |st| {
          st.last_error = Some(format!("打包实时同步包失败: {err}"));
        });
        return;
      }
    };
    // v35.2：把电脑端本地上传的小体积图片/文档（单个 ≤4MB）随同步包一起带给手机端（未勾选图片与附件时不带）。
    if sel.chat_media {
      mgr.attach_embedded_media_blobs(&mut payload).await;
    } else {
      payload.sync_media_blobs.clear();
    }
    let exported_at = payload.exported_at_ms;
    // v38（H4）：同步包序列化 + gzip + AES-256-GCM 加密（PBKDF2）是纯 CPU 重活，放进 spawn_blocking，
    // 不再堵住 tokio 工作线程（之前会把所有命令一起拖慢）。
    let pass_owned = pass.to_string();
    let encrypt_res = tokio::task::spawn_blocking(move || {
      crate::sync_bundle::encrypt_sync_bundle(&payload, &pass_owned)
    })
    .await;
    let encrypted = match encrypt_res {
      Ok(Ok(v)) => v,
      Ok(Err(err)) => {
        self.update_status(gen_id, |st| {
          st.last_error = Some(format!("加密实时同步包失败: {err}"));
        });
        return;
      }
      Err(err) => {
        self.update_status(gen_id, |st| {
          st.last_error = Some(format!("加密实时同步包失败: {err}"));
        });
        return;
      }
    };
    let previous_pushed_at = self.last_pushed_exported_at_ms.load(Ordering::SeqCst);
    // 先记下这次推送的 exportedAt，防止 Worker 广播早于 HTTP 响应到达时把自己刚推的快照当成远端合并回来。
    self.last_pushed_exported_at_ms.store(exported_at, Ordering::SeqCst);
    match cf_upload_snapshot(app, base, room_id, token, &encrypted, exported_at, device_id).await {
      CfUploadOutcome::Ok => {
        self.last_pushed_exported_at_ms.store(exported_at, Ordering::SeqCst);
        self.last_pushed_mutation_version.store(target_ver, Ordering::SeqCst);
        self.update_status(gen_id, |st| {
          st.last_push_at_ms = now_ms();
          st.last_sync_at_ms = now_ms();
          st.last_error = None;
        });
      }
      CfUploadOutcome::Forbidden => {
        self
          .last_pushed_exported_at_ms
          .store(previous_pushed_at, Ordering::SeqCst);
        self.update_status(gen_id, |st| {
          st.last_error = Some(
            "房间口令校验失败（403）：Worker 里该房间已被另一口令占用，请两端改用同一个房间加密口令"
              .to_string(),
          );
        });
        mgr.emit_current_snapshot(app).await;
      }
      CfUploadOutcome::RateLimited => {
        self
          .last_pushed_exported_at_ms
          .store(previous_pushed_at, Ordering::SeqCst);
        self.update_status(gen_id, |st| {
          st.last_error = Some(cf_sync_429_message());
        });
        mgr.emit_current_snapshot(app).await;
      }
      CfUploadOutcome::Failed(err) => {
        self
          .last_pushed_exported_at_ms
          .store(previous_pushed_at, Ordering::SeqCst);
        self.update_status(gen_id, |st| {
          st.last_error = Some(err);
        });
        mgr.emit_current_snapshot(app).await;
      }
    }
  }
}

/// v36.2：一次上传的结局（区别 403 / 429 以统一提示文案）。
enum CfUploadOutcome {
  Ok,
  Forbidden,
  RateLimited,
  Failed(String),
}

fn cf_short_detail(text: &str) -> String {
  text.chars().take(160).collect()
}

fn cf_str_total_chars(s: &str) -> usize {
  if s.is_ascii() {
    s.len()
  } else {
    s.chars().count()
  }
}

/// v36.2：按 2MB（CF_SYNC_CHUNK_CHARS）切出第 index 块（ASCII 快速路径按字节切片，与 Worker 端 `slice(i*CHUNK, (i+1)*CHUNK)` 完全一致）。
fn cf_chunk_slice(s: &str, index: usize) -> &str {
  let start_char = index.saturating_mul(CF_SYNC_CHUNK_CHARS);
  if s.is_ascii() {
    if start_char >= s.len() {
      return "";
    }
    let end = (start_char + CF_SYNC_CHUNK_CHARS).min(s.len());
    return &s[start_char..end];
  }
  let mut iter = s.char_indices().skip(start_char);
  let Some((start_byte, _)) = iter.next() else {
    return "";
  };
  let end_byte = iter
    .nth(CF_SYNC_CHUNK_CHARS.saturating_sub(1))
    .map(|(i, _)| i)
    .unwrap_or(s.len());
  &s[start_byte..end_byte]
}

/// v36.2：分段上传一份密文（init → 逐块 PUT → commit）；旧版 Worker（无分段接口）自动回退整包 POST。
async fn cf_upload_snapshot(
  app: &AppHandle,
  base: &str,
  room_id: &str,
  token: &str,
  ciphertext: &str,
  updated_at: u64,
  device_id: &str,
) -> CfUploadOutcome {
  let total_chars = cf_str_total_chars(ciphertext);
  if total_chars == 0 {
    return CfUploadOutcome::Failed("同步包为空，无法上传".to_string());
  }
  let chunk_count = (total_chars + CF_SYNC_CHUNK_CHARS - 1) / CF_SYNC_CHUNK_CHARS;
  if chunk_count > CF_SYNC_MAX_CHUNKS {
    return CfUploadOutcome::Failed(format!(
      "同步包过大（{chunk_count} 块 × 2MB，超过云端 {CF_SYNC_MAX_CHUNKS} 块上限）"
    ));
  }
  let init_url = format!("{base}/v1/room/{room_id}/upload/init");
  let init_body = serde_json::json!({
    "totalChars": total_chars,
    "totalBytes": total_chars,
    "chunkCount": chunk_count,
    "updatedAt": updated_at,
    "deviceId": device_id,
    "deviceName": crate::self_hosted_sync::default_device_name(),
    "platform": crate::platform::current_platform_name(),
  })
  .to_string();
  let generation: u64 = match cf_sync_http_request(app, "POST", &init_url, token, Some(init_body)).await {
    Ok((status, text)) if (200..300).contains(&status) => {
      let value: serde_json::Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(_) => return CfUploadOutcome::Failed("Worker 返回的分段上传应答不是合法 JSON".to_string()),
      };
      match value.get("generation").and_then(|v| v.as_u64()) {
        Some(g) if g > 0 => g,
        _ => return CfUploadOutcome::Failed("Worker 未返回有效的上传代号 generation".to_string()),
      }
    }
    Ok((403, _)) => return CfUploadOutcome::Forbidden,
    Ok((429, _)) => return CfUploadOutcome::RateLimited,
    Ok((404, _)) | Ok((405, _)) => {
      // 旧版 Worker 没有分段接口：回退整包 POST（兼容旧部署）。
      return cf_upload_snapshot_legacy(app, base, room_id, token, ciphertext, updated_at, device_id).await;
    }
    Ok((status, text)) => {
      return CfUploadOutcome::Failed(format!(
        "开始分段上传失败（HTTP {status}）{}",
        cf_short_detail(&text)
      ));
    }
    Err(err) => return CfUploadOutcome::Failed(err),
  };

  for i in 0..chunk_count {
    let chunk = cf_chunk_slice(ciphertext, i);
    let put_url = format!("{base}/v1/room/{room_id}/upload/{generation}/{i}");
    match cf_sync_http_request_ct(
      app,
      "PUT",
      &put_url,
      token,
      Some(chunk.to_string()),
      "text/plain; charset=utf-8",
    )
    .await
    {
      Ok((status, _)) if (200..300).contains(&status) => {}
      Ok((403, _)) => return CfUploadOutcome::Forbidden,
      Ok((429, _)) => return CfUploadOutcome::RateLimited,
      Ok((status, text)) => {
        return CfUploadOutcome::Failed(format!(
          "上传第 {}/{} 块失败（HTTP {status}）{}",
          i + 1,
          chunk_count,
          cf_short_detail(&text)
        ));
      }
      Err(err) => {
        return CfUploadOutcome::Failed(format!("上传第 {}/{} 块失败: {err}", i + 1, chunk_count));
      }
    }
  }

  let commit_url = format!("{base}/v1/room/{room_id}/upload/{generation}/commit");
  let commit_body = serde_json::json!({
    "totalChars": total_chars,
    "chunkCount": chunk_count,
  })
  .to_string();
  match cf_sync_http_request(app, "POST", &commit_url, token, Some(commit_body)).await {
    Ok((status, _)) if (200..300).contains(&status) => CfUploadOutcome::Ok,
    Ok((403, _)) => CfUploadOutcome::Forbidden,
    Ok((429, _)) => CfUploadOutcome::RateLimited,
    Ok((status, text)) => CfUploadOutcome::Failed(format!(
      "提交分段上传失败（HTTP {status}）{}",
      cf_short_detail(&text)
    )),
    Err(err) => CfUploadOutcome::Failed(err),
  }
}

/// 旧版 Worker 整包 POST（兼容回退）。
async fn cf_upload_snapshot_legacy(
  app: &AppHandle,
  base: &str,
  room_id: &str,
  token: &str,
  ciphertext: &str,
  updated_at: u64,
  device_id: &str,
) -> CfUploadOutcome {
  let body = serde_json::json!({
    "ciphertext": ciphertext,
    "updatedAt": updated_at,
    "deviceId": device_id,
    "deviceName": crate::self_hosted_sync::default_device_name(),
    "platform": crate::platform::current_platform_name(),
  })
  .to_string();
  let url = format!("{base}/v1/room/{room_id}");
  match cf_sync_http_request(app, "POST", &url, token, Some(body)).await {
    Ok((status, _)) if (200..300).contains(&status) => CfUploadOutcome::Ok,
    Ok((403, _)) => CfUploadOutcome::Forbidden,
    Ok((429, _)) => CfUploadOutcome::RateLimited,
    Ok((status, text)) => CfUploadOutcome::Failed(format!(
      "上传实时同步包失败（HTTP {status}）{}",
      cf_short_detail(&text)
    )),
    Err(err) => CfUploadOutcome::Failed(err),
  }
}

/// HTTP 请求封装：桌面端走 reqwest（rustls），移动端走系统网络（原生 URLSession / OkHttp）。
async fn cf_sync_http_request(
  app: &AppHandle,
  method: &str,
  url: &str,
  token: &str,
  body: Option<String>,
) -> Result<(u16, String), String> {
  cf_sync_http_request_ct(app, method, url, token, body, "application/json").await
}

/// v36.2：可指定 Content-Type 的 HTTP 请求封装（分段 PUT 用 `text/plain` 原样上传 2MB 块，避免 JSON 转义开销）。
async fn cf_sync_http_request_ct(
  app: &AppHandle,
  method: &str,
  url: &str,
  token: &str,
  body: Option<String>,
  content_type: &str,
) -> Result<(u16, String), String> {
  let mut headers = HashMap::new();
  headers.insert("X-Helm-Room-Token".to_string(), token.to_string());
  headers.insert("Content-Type".to_string(), content_type.to_string());
  headers.insert("User-Agent".to_string(), "Helm-CFSync/1.0".to_string());
  #[cfg(desktop)]
  {
    let _ = app;
    // v35.2（Y5）：按请求体大小动态延长总超时（60 秒 → 基础 120 秒 + 每 16KB 1 秒，上限 15 分钟）。
    let timeout_secs = cf_sync_http_timeout_secs(body.as_ref().map(|b| b.len()).unwrap_or(0));
    let client = crate::platform::new_reqwest_client_builder()
      .user_agent("Helm-CFSync/1.0")
      .redirect(reqwest::redirect::Policy::none())
      .connect_timeout(std::time::Duration::from_secs(15))
      .timeout(std::time::Duration::from_secs(timeout_secs))
      .build()
      .map_err(|e| format!("初始化实时同步请求失败: {e}"))?;
    let mut req = match method {
      "POST" => client.post(url),
      "PUT" => client.put(url),
      "DELETE" => client.delete(url),
      _ => client.get(url),
    };
    for (k, v) in &headers {
      req = req.header(k.as_str(), v.as_str());
    }
    if let Some(payload) = body {
      req = req.body(payload);
    }
    let resp = req
      .send()
      .await
      .map_err(|e| format!("连接 Cloudflare Worker 失败: {e}"))?;
    let status = resp.status().as_u16();
    let text = resp
      .text()
      .await
      .map_err(|e| format!("读取 Cloudflare Worker 响应失败: {e}"))?;
    Ok((status, text))
  }
  #[cfg(mobile)]
  {
    let resp = crate::platform::mobile::http_request(app, method, url, headers, body).await?;
    Ok((resp.status, resp.body))
  }
}

impl SessionManager {
  /// v35：开启（或更新）Cloudflare Worker 实时同步。
  pub async fn cf_sync_start(
    self: &Arc<Self>,
    app: &AppHandle,
    url: String,
    passphrase: String,
  ) -> Result<ManagerSnapshot, String> {
    let base = normalize_cf_sync_base_url(&url)?;
    let pass = passphrase.trim().to_string();
    if pass.chars().count() < 4 {
      return Err("房间加密口令至少需要 10 个字符（建议字母 + 数字混合）".to_string());
    }
    // v35.2（Y7）：新设 / 修改房间口令要求强口令（≥10 字符、非纯数字、非重复单字符）。
    // 兼容旧口令：与已保存口令完全一致（沿用旧口令），或该口令能连上 Worker 上已存在的旧房间时放行，
    // 保证现有房间不会因升级而断连；其余短口令 / 纯数字弱口令一律拒绝。
    if crate::sync_bundle::validate_sync_passphrase_strong(&pass).is_err() {
      let stored_pass = {
        let locked = self.inner.lock().await;
        locked.store.settings.cf_sync.passphrase.trim().to_string()
      };
      let mut legacy_allowed = !stored_pass.is_empty() && stored_pass == pass;
      if !legacy_allowed {
        let room_id_probe = cf_sync_room_id(&pass);
        let token_probe = cf_sync_room_token(&pass);
        legacy_allowed = cf_room_exists_with_token(app, &base, &room_id_probe, &token_probe).await;
      }
      if !legacy_allowed {
        crate::sync_bundle::validate_sync_passphrase_strong(&pass)?;
      }
    }
    let previous_last_applied = {
      let locked = self.inner.lock().await;
      locked.store.settings.cf_sync.clone()
    };
    let keep_last_applied = if previous_last_applied.passphrase.trim() == pass
      && previous_last_applied.url.trim().trim_end_matches('/') == base.as_str()
    {
      previous_last_applied.last_applied_remote_at_ms
    } else {
      0
    };
    let cfg = CfSyncConfig {
      enabled: true,
      url: base,
      passphrase: pass,
      last_applied_remote_at_ms: keep_last_applied,
      // v36.2：保留用户已保存的 6 项内容勾选（不因重连/修改口令而重置）。
      content: previous_last_applied.content.clone(),
    };
    {
      let mut locked = self.inner.lock().await;
      let previous = locked.store.settings.cf_sync.clone();
      locked.store.settings.cf_sync = cfg.clone();
      if let Err(err) = locked.persist_metadata() {
        locked.store.settings.cf_sync = previous;
        return Err(err);
      }
    }
    self
      .cf_sync_rt
      .sync_with_config(Arc::clone(self), app.clone(), cfg)
      .await;
    let snap = self.get_snapshot().await;
    self.emit_snapshot(app, &snap);
    Ok(snap)
  }

  /// v35：停止 Cloudflare Worker 实时同步（保留已填的地址与口令，下次一键开启）。
  pub async fn cf_sync_stop(self: &Arc<Self>, app: &AppHandle) -> Result<ManagerSnapshot, String> {
    self.cf_sync_rt.stop();
    {
      let mut locked = self.inner.lock().await;
      let previous = locked.store.settings.cf_sync.enabled;
      locked.store.settings.cf_sync.enabled = false;
      if let Err(err) = locked.persist_metadata() {
        locked.store.settings.cf_sync.enabled = previous;
        return Err(err);
      }
    }
    let snap = self.get_snapshot().await;
    self.emit_snapshot(app, &snap);
    Ok(snap)
  }

  /// V1.1.23（第 5 项）：只拉取 Cloudflare 房间快照（不合并任何聊天/账号数据），供手机端邮箱 ↻ 拉取电脑端邮箱账号与令牌。
  pub(crate) async fn cf_pull_mail_payload(
    self: &Arc<Self>,
    app: &AppHandle,
  ) -> Result<Option<crate::sync_bundle::SyncBundlePayload>, String> {
    let cfg = {
      let locked = self.inner.lock().await;
      locked.store.settings.cf_sync.clone()
    };
    let pass = cfg.passphrase.trim().to_string();
    if cfg.url.trim().is_empty() || pass.chars().count() < 4 {
      return Err("请先填写 Cloudflare Worker 地址与房间加密口令".to_string());
    }
    let base = normalize_cf_sync_base_url(&cfg.url)?;
    let room_id = cf_sync_room_id(&pass);
    let token = cf_sync_room_token(&pass);
    cf_fetch_remote_payload_with_pass(app, &base, &room_id, &token, &pass).await
  }

  /// V1.1.19（第 6 项）：「从手机同步」菜单专用 —— 只拉取 Cloudflare 房间快照并按 opts 合并到本机（不回推）。
  /// opts 默认严格遵守电脑端 cleared_at 水位线 / 删除墓碑 / 媒体黑名单；force=true 才忽略本地清空记录。
  pub(crate) async fn cf_pull_merge_with_options(
    self: &Arc<Self>,
    app: &AppHandle,
    opts: super::cloud_sync::SyncMergeOpts,
  ) -> Result<(usize, usize, usize), String> {
    let cfg = {
      let locked = self.inner.lock().await;
      locked.store.settings.cf_sync.clone()
    };
    let pass = cfg.passphrase.trim().to_string();
    if cfg.url.trim().is_empty() || pass.chars().count() < 4 {
      return Err("请先填写 Cloudflare Worker 地址与房间加密口令".to_string());
    }
    let base = normalize_cf_sync_base_url(&cfg.url)?;
    let room_id = cf_sync_room_id(&pass);
    let token = cf_sync_room_token(&pass);
    let remote = cf_fetch_remote_payload_with_pass(app, &base, &room_id, &token, &pass).await?;
    let Some(payload) = remote else {
      return Ok((0, 0, 0));
    };
    let remote_at = payload.exported_at_ms;
    let selection = {
      let locked = self.inner.lock().await;
      locked.store.settings.cf_sync.content.clone()
    };
    let res = self
      .apply_sync_bundle_with_options(app, payload, true, true, Some(selection), opts)
      .await?;
    if remote_at > self.cf_sync_rt.last_applied_remote_at_ms.load(Ordering::SeqCst) {
      self.cf_sync_rt.last_applied_remote_at_ms.store(remote_at, Ordering::SeqCst);
      CfSyncRuntime::persist_last_applied_remote(self, remote_at).await;
    }
    let gen = self.cf_sync_rt.generation.load(Ordering::SeqCst);
    self.cf_sync_rt.update_status(gen, |st| {
      st.last_sync_at_ms = now_ms();
      st.last_remote_exported_at_ms = remote_at;
      st.last_error = None;
    });
    let snap = self.get_snapshot().await;
    self.emit_snapshot(app, &snap);
    Ok((
      res.summary.added_accounts,
      res.summary.updated_accounts,
      res.summary.imported_cookie_accounts,
    ))
  }

  /// v35：立即手动同步一次：先 HTTP 拉取远端（比本机新则合并），否则把本机最新状态推送上去。
  pub async fn cf_sync_sync_now(self: &Arc<Self>, app: &AppHandle) -> Result<ManagerSnapshot, String> {
    let cfg = {
      let locked = self.inner.lock().await;
      locked.store.settings.cf_sync.clone()
    };
    let pass = cfg.passphrase.trim().to_string();
    if cfg.url.trim().is_empty() || pass.chars().count() < 4 {
      return Err("请先填写 Cloudflare Worker 地址与房间加密口令".to_string());
    }
    let base = normalize_cf_sync_base_url(&cfg.url)?;
    let room_id = cf_sync_room_id(&pass);
    let token = cf_sync_room_token(&pass);
    let device_id = {
      let locked = self.inner.lock().await;
      locked.store.settings.webdav.sync_device_id.clone()
    };
    let remote = cf_fetch_remote_payload_with_pass(app, &base, &room_id, &token, &pass).await?;
    let mut applied = false;
    if let Some(payload) = remote {
      let remote_at = payload.exported_at_ms;
      if remote_at > self.cf_sync_rt.last_applied_remote_at_ms.load(Ordering::SeqCst) {
        applied = self
          .cf_sync_rt
          .apply_remote_payload(
            Arc::clone(self),
            app,
            self.cf_sync_rt.generation.load(Ordering::SeqCst),
            payload,
          )
          .await;
      }
    }
    // v35.2：合并后如还有本地未推增量（apply_remote_payload 已把已推标记清零并推进版本号），
    // 立即把并集回推到 Worker，保证两端最终一致。
    let cur_ver = super::store_mutation_version();
    let pushed_ver = self.cf_sync_rt.last_pushed_mutation_version.load(Ordering::SeqCst);
    let need_push = !applied
      || (cur_ver != 0 && cur_ver != pushed_ver)
      || (applied && self.cf_sync_rt.last_pushed_mutation_version.load(Ordering::SeqCst) == 0 && cur_ver != 0);
    let mut pushed_at = 0u64;
    if need_push {
      let sel = cfg.content.clone();
      let (mut payload, _) = self
        .build_sync_bundle_payload_with_selection(app, &sel, None)
        .await?;
      if sel.chat_media {
        self.attach_embedded_media_blobs(&mut payload).await;
      } else {
        payload.sync_media_blobs.clear();
      }
      let exported_at = payload.exported_at_ms;
      // v38（H4）：加密移到 spawn_blocking，不堵 tokio 工作线程。
      let pass_owned = pass.clone();
      let encrypted = tokio::task::spawn_blocking(move || {
        crate::sync_bundle::encrypt_sync_bundle(&payload, &pass_owned)
      })
      .await
      .map_err(|e| format!("加密实时同步包失败: {e}"))??;
      match cf_upload_snapshot(app, &base, &room_id, &token, &encrypted, exported_at, &device_id).await {
        CfUploadOutcome::Ok => {}
        CfUploadOutcome::Forbidden => {
          return Err("房间口令校验失败（403）：Worker 里该房间已被另一口令占用".to_string());
        }
        CfUploadOutcome::RateLimited => return Err(cf_sync_429_message()),
        CfUploadOutcome::Failed(err) => return Err(err),
      }
      self
        .cf_sync_rt
        .last_pushed_exported_at_ms
        .store(exported_at, Ordering::SeqCst);
      self
        .cf_sync_rt
        .last_pushed_mutation_version
        .store(super::store_mutation_version(), Ordering::SeqCst);
      pushed_at = now_ms();
    }
    if applied || pushed_at > 0 {
      let mut locked = self.inner.lock().await;
      locked.notice = Some(if applied && pushed_at > 0 {
        "已从 Cloudflare 实时同步拉取并合并，并把合并结果回推到云端".to_string()
      } else if applied {
        "已从 Cloudflare 实时同步拉取并合并最新状态".to_string()
      } else {
        "已把本机最新状态推送到 Cloudflare 实时同步".to_string()
      });
    }
    let snap = self.get_snapshot().await;
    self.emit_snapshot(app, &snap);
    Ok(snap)
  }

  /// v35.2：清空云端房间内的同步快照（Worker DELETE /v1/room/<roomId>，需房间口令校验）。
  /// 只清理 Worker 端密文，不动本机数据；房间仍绑定原口令（proof 保留，不会被他人抢占）。
  pub async fn cf_sync_clear_room(self: &Arc<Self>, app: &AppHandle) -> Result<ManagerSnapshot, String> {
    let cfg = {
      let locked = self.inner.lock().await;
      locked.store.settings.cf_sync.clone()
    };
    let pass = cfg.passphrase.trim().to_string();
    if cfg.url.trim().is_empty() || pass.chars().count() < 4 {
      return Err("请先填写 Cloudflare Worker 地址与房间加密口令".to_string());
    }
    let base = normalize_cf_sync_base_url(&cfg.url)?;
    let room_id = cf_sync_room_id(&pass);
    let token = cf_sync_room_token(&pass);
    let url = format!("{base}/v1/room/{room_id}");
    let (status, text) = cf_sync_http_request(app, "DELETE", &url, &token, None).await?;
    if status == 403 {
      return Err("房间口令校验失败（403）：当前口令无法清空该房间".to_string());
    }
    if status == 429 {
      return Err(cf_sync_429_message());
    }
    if status == 404 || status == 405 {
      return Err("Worker 还是旧版（不支持清空房间），请先在 Cloudflare 重新部署最新的 scripts/cloudflare-sync-worker.js".to_string());
    }
    if !(200..300).contains(&status) {
      let detail: String = text.chars().take(160).collect();
      return Err(format!("清空云端房间数据失败（HTTP {status}）{detail}"));
    }
    self.cf_sync_rt.last_applied_remote_at_ms.store(0, Ordering::SeqCst);
    self.cf_sync_rt.last_pushed_exported_at_ms.store(0, Ordering::SeqCst);
    // 清空后不让推送循环马上把本机状态重新传上去：把当前版本记为“已对齐”。
    let cur_ver = super::store_mutation_version();
    self
      .cf_sync_rt
      .last_pushed_mutation_version
      .store(cur_ver, Ordering::SeqCst);
    {
      let mut locked = self.inner.lock().await;
      locked.store.settings.cf_sync.last_applied_remote_at_ms = 0;
      let _ = locked.persist_metadata();
      locked.notice = Some("已清空云端房间数据（本机数据未受影响）".to_string());
    }
    let gen_id = self.cf_sync_rt.generation.load(Ordering::SeqCst);
    self.cf_sync_rt.update_status(gen_id, |st| {
      st.last_remote_exported_at_ms = 0;
      st.last_sync_at_ms = now_ms();
      st.last_error = None;
    });
    let snap = self.get_snapshot().await;
    self.emit_snapshot(app, &snap);
    Ok(snap)
  }

  /// v36.2：保存 6 项独立同步内容勾选（推送与拉取共用同一套持久化选择，默认全开）。
  /// v38：`chat_media_kinds` 为图片/附件 6 个细分类型勾选（None = 全开，兼容旧前端）。
  #[allow(clippy::too_many_arguments)]
  pub async fn cf_sync_set_content(
    self: &Arc<Self>,
    app: &AppHandle,
    accounts_and_cookies: bool,
    proxies: bool,
    settings: bool,
    group_defs: bool,
    chat_text: bool,
    chat_media: bool,
    chat_media_kinds: Option<crate::storage::ChatMediaKinds>,
  ) -> Result<ManagerSnapshot, String> {
    // v38：核心同步（账号与登录态 / 代理与代理池 / 群聊名单与配置）锁定开启，软件设置与界面偏好恒不同步（settings 恒 false）。
    let next = crate::storage::SyncContentSelection {
      accounts_and_cookies: true,
      proxies: true,
      settings: false,
      group_defs: true,
      chat_text,
      chat_media,
      chat_media_kinds,
    };
    let _ = (accounts_and_cookies, proxies, settings, group_defs);
    {
      let mut locked = self.inner.lock().await;
      let prev = locked.store.settings.cf_sync.content.clone();
      locked.store.settings.cf_sync.content = next;
      if let Err(err) = locked.persist_metadata() {
        locked.store.settings.cf_sync.content = prev;
        return Err(err);
      }
    }
    let snap = self.get_snapshot().await;
    self.emit_snapshot(app, &snap);
    Ok(snap)
  }

  /// v36.2：云端占用面板数据——GET /v1/room/<roomId>/meta（不返回密文）。
  pub async fn cf_sync_room_meta(self: &Arc<Self>, app: &AppHandle) -> Result<CfRoomMeta, String> {
    let cfg = {
      let locked = self.inner.lock().await;
      locked.store.settings.cf_sync.clone()
    };
    let pass = cfg.passphrase.trim().to_string();
    if cfg.url.trim().is_empty() || pass.chars().count() < 4 {
      return Err("请先填写 Cloudflare Worker 地址与房间加密口令".to_string());
    }
    let base = normalize_cf_sync_base_url(&cfg.url)?;
    let room_id = cf_sync_room_id(&pass);
    let token = cf_sync_room_token(&pass);
    cf_fetch_room_meta(app, &base, &room_id, &token).await
  }

  /// v36.2：推送前每类内容预估体积（字节）。
  /// v38（H4）：不再做 7 次全量打包 + 加密——只打包 / 加密全量 1 次得到整包大小，
  /// 其余 6 类按同一份 payload 的序列化字节数直接估算（千字节级误差，秒开不卡）。
  pub async fn cf_sync_estimate_sizes(self: &Arc<Self>, app: &AppHandle) -> Result<CfSyncEstimate, String> {
    use crate::storage::SyncContentSelection as S;
    let raw_pass = {
      let locked = self.inner.lock().await;
      locked.store.settings.cf_sync.passphrase.trim().to_string()
    };
    let pass = if raw_pass.chars().count() >= 4 {
      raw_pass
    } else {
      "helm-estimate-pass".to_string()
    };
    let all = S::default();
    let (mut payload, _) = self.build_sync_bundle_payload_with_selection(app, &all, None).await?;
    if all.chat_media {
      self.attach_embedded_media_blobs(&mut payload).await;
    } else {
      payload.sync_media_blobs.clear();
    }
    // 6 类内容的明文字节数估算（对同一份 payload 按字段序列化统计，不再反复打包 / 加密）。
    let cats = crate::sync_bundle::estimate_sync_payload_categories(&payload);
    // v38：图片/附件 6 个细分类型的估算字节数。
    let media_kinds = crate::sync_bundle::estimate_chat_media_kind_bytes(&payload);
    // 整包仅真实加密 1 次（在 spawn_blocking 里）得到与推送口径一致的密文长度。
    let pass_owned = pass.clone();
    let full_len = tokio::task::spawn_blocking(move || {
      crate::sync_bundle::encrypt_sync_bundle(&payload, &pass_owned)
    })
    .await
    .map_err(|e| format!("估算同步包体积失败: {e}"))??
    .len() as u64;
    Ok(CfSyncEstimate {
      accounts_and_cookies: cats[0],
      proxies: cats[1],
      settings: cats[2],
      group_defs: cats[3],
      chat_text: cats[4],
      chat_media: cats[5],
      media_image: media_kinds[0],
      media_video: media_kinds[1],
      media_audio: media_kinds[2],
      media_word: media_kinds[3],
      media_ppt: media_kinds[4],
      media_excel: media_kinds[5],
      media_pdf: media_kinds[6],
      media_archive: media_kinds[7],
      media_other: media_kinds[8],
      total_bytes: full_len,
      chunk_count: ((full_len as usize + CF_SYNC_CHUNK_CHARS - 1) / CF_SYNC_CHUNK_CHARS).max(1) as u32,
      chunk_chars: CF_SYNC_CHUNK_CHARS as u32,
    })
  }
}

/// v36.2：读取云端房间 meta（云端占用面板）。
async fn cf_fetch_room_meta(
  app: &AppHandle,
  base: &str,
  room_id: &str,
  token: &str,
) -> Result<CfRoomMeta, String> {
  let url = format!("{base}/v1/room/{room_id}/meta");
  let (status, text) = cf_sync_http_request(app, "GET", &url, token, None).await?;
  if status == 403 {
    return Err("房间口令校验失败（403）：两台设备请填写完全相同的房间加密口令".to_string());
  }
  if status == 429 {
    return Err(cf_sync_429_message());
  }
  if status == 404 || status == 405 {
    return Err(
      "Worker 还是旧版（不支持云端占用 / 分段同步），请先在 Cloudflare 重新部署最新的 scripts/cloudflare-sync-worker.js"
        .to_string(),
    );
  }
  if !(200..300).contains(&status) {
    return Err(format!(
      "读取云端占用信息失败（HTTP {status}）{}",
      cf_short_detail(&text)
    ));
  }
  let value: serde_json::Value =
    serde_json::from_str(&text).map_err(|_| "Worker 返回的占用信息不是合法 JSON".to_string())?;
  let u64_of = |k: &str| value.get(k).and_then(|v| v.as_u64()).unwrap_or(0);
  let s_of = |k: &str| {
    value
      .get(k)
      .and_then(|v| v.as_str())
      .unwrap_or("")
      .to_string()
  };
  let total_chars = u64_of("totalChars").max(u64_of("ciphertextLength")).max(u64_of("totalBytes"));
  Ok(CfRoomMeta {
    has_snapshot: value.get("hasSnapshot").and_then(|v| v.as_bool()).unwrap_or(false),
    total_bytes: u64_of("totalBytes").max(total_chars),
    ciphertext_length: u64_of("ciphertextLength").max(total_chars),
    total_chars,
    chunk_count: u64_of("chunkCount") as u32,
    chunk_chars: u64_of("chunkChars") as u32,
    generation: u64_of("generation"),
    updated_at: u64_of("updatedAt"),
    device_id: s_of("deviceId"),
    device_name: s_of("deviceName"),
    platform: s_of("platform"),
    upload_in_progress: value.get("uploadInProgress").and_then(|v| v.as_bool()).unwrap_or(false),
  })
}

/// v35.2：只读探测房间是否已存在且口令匹配（Worker `?check=1` 模式，绝不占用 / 登记新房间）。
async fn cf_room_exists_with_token(app: &AppHandle, base: &str, room_id: &str, token: &str) -> bool {
  let url = format!("{base}/v1/room/{room_id}?check=1");
  match cf_sync_http_request(app, "GET", &url, token, None).await {
    Ok((status, _)) => (200..300).contains(&status),
    Err(_) => false,
  }
}

/// v36.2：HTTP 拉取远端最新密文（先 GET /meta 拿大小与代号 → 逐块 GET /chunk/<gen>/<i> 拼装；
/// 旧版 Worker 没有 /meta 或 /chunk 时回退整包 GET `/v1/room/<roomId>`），并解密。没有远端快照时返回 Ok(None)。
async fn cf_fetch_remote_payload_with_pass(
  app: &AppHandle,
  base: &str,
  room_id: &str,
  token: &str,
  passphrase: &str,
) -> Result<Option<crate::sync_bundle::SyncBundlePayload>, String> {
  let Some(ciphertext) = cf_fetch_remote_ciphertext(app, base, room_id, token).await? else {
    return Ok(None);
  };
  // v35.4（H2）：细化解密失败报错——只有明确是 AEAD 认证失败（口令错误 / 密文损坏）时才提示口令可能不一致，
  // 其它格式 / 版本 / 解压 / 解析类失败按「坏包或版本不兼容」如实报告，避免一律误报为「房间加密口令不一致」。
  // v38（H4）：解密（base64 + PBKDF2 + AES-GCM + 可能 gzip 解压 + JSON 解析）放进 spawn_blocking。
  let pass_owned = passphrase.to_string();
  let decrypt_res = tokio::task::spawn_blocking(move || {
    crate::sync_bundle::decrypt_sync_bundle(&ciphertext, &pass_owned)
  })
  .await
  .map_err(|e| format!("远端实时同步包解密中断: {e}"))?;
  let payload = decrypt_res.map_err(|err| {
    if err == "同步口令错误或备份文件已损坏" {
      "远端实时同步包解密失败：房间加密口令可能不一致，或云端同步包损坏/校验失败（请确认两端房间口令完全一致；若仍失败可重新推送一次或清空云端房间后重试）".to_string()
    } else {
      format!("远端实时同步包解密失败（同步包损坏或格式/版本不兼容）: {err}")
    }
  })?;
  Ok(Some(payload))
}

/// v36.2：先查 /meta 再逐块拉取拼装；旧 Worker 回退整包。
async fn cf_fetch_remote_ciphertext(
  app: &AppHandle,
  base: &str,
  room_id: &str,
  token: &str,
) -> Result<Option<String>, String> {
  let meta_url = format!("{base}/v1/room/{room_id}/meta");
  for _attempt in 0..2 {
    let (status, text) = cf_sync_http_request(app, "GET", &meta_url, token, None).await?;
    if status == 403 {
      return Err("房间口令校验失败（403）：两台设备请填写完全相同的房间加密口令".to_string());
    }
    if status == 429 {
      return Err(cf_sync_429_message());
    }
    if status == 404 || status == 405 {
      // 旧版 Worker 没有 /meta：直接走整包 GET。
      return cf_fetch_whole_ciphertext(app, base, room_id, token).await;
    }
    if !(200..300).contains(&status) {
      return Err(format!(
        "查询云端占用信息失败（HTTP {status}）{}",
        cf_short_detail(&text)
      ));
    }
    let value: serde_json::Value =
      serde_json::from_str(&text).map_err(|_| "Worker 返回的 meta 不是合法 JSON".to_string())?;
    if !value.get("hasSnapshot").and_then(|v| v.as_bool()).unwrap_or(false) {
      return Ok(None);
    }
    let generation = value.get("generation").and_then(|v| v.as_u64()).unwrap_or(0);
    let chunk_count = value.get("chunkCount").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
    let total_chars = value
      .get("totalChars")
      .and_then(|v| v.as_u64())
      .or_else(|| value.get("ciphertextLength").and_then(|v| v.as_u64()))
      .unwrap_or(0) as usize;
    if chunk_count == 0 {
      return Ok(None);
    }
    if chunk_count > CF_SYNC_MAX_CHUNKS {
      return Err(format!("云端同步包分块数异常（{chunk_count} 块），已超过上限"));
    }
    let mut out = String::with_capacity(total_chars);
    let mut stale = false;
    for i in 0..chunk_count {
      let url = format!("{base}/v1/room/{room_id}/chunk/{generation}/{i}");
      let (st, body) = cf_sync_http_request(app, "GET", &url, token, None).await?;
      if st == 403 {
        return Err("房间口令校验失败（403）：两台设备请填写完全相同的房间加密口令".to_string());
      }
      if st == 429 {
        return Err(cf_sync_429_message());
      }
      if st == 409 {
        // 拉取期间云端换了新代号：重新查一次 meta 再拉。
        stale = true;
        break;
      }
      if st == 404 || st == 405 {
        // 理论上不会发生（meta 成功而 chunk 不支持）：回退整包。
        return cf_fetch_whole_ciphertext(app, base, room_id, token).await;
      }
      if !(200..300).contains(&st) {
        return Err(format!(
          "拉取云端分块 {i}/{chunk_count} 失败（HTTP {st}）{}",
          cf_short_detail(&body)
        ));
      }
      let chunk_value: serde_json::Value = serde_json::from_str(&body)
        .map_err(|_| format!("云端分块 {i} 应答不是合法 JSON"))?;
      let chunk = chunk_value
        .get("chunk")
        .and_then(|v| v.as_str())
        .unwrap_or("");
      if chunk.is_empty() && total_chars > 0 {
        return Err(format!("云端分块 {i}/{chunk_count} 内容为空，无法拼装"));
      }
      out.push_str(chunk);
    }
    if stale {
      continue;
    }
    if total_chars > 0 && cf_str_total_chars(&out) != total_chars {
      return Err(format!(
        "云端分块拼装长度不一致（期望 {total_chars}，实际 {}）",
        cf_str_total_chars(&out)
      ));
    }
    return Ok(Some(out));
  }
  Err("云端同步包在拉取过程中被反复替换，请稍后重试".to_string())
}

/// 旧版整包 GET（兼容旧 Worker）。
async fn cf_fetch_whole_ciphertext(
  app: &AppHandle,
  base: &str,
  room_id: &str,
  token: &str,
) -> Result<Option<String>, String> {
  let url = format!("{base}/v1/room/{room_id}");
  let (status, text) = cf_sync_http_request(app, "GET", &url, token, None).await?;
  if status == 403 {
    return Err("房间口令校验失败（403）：两台设备请填写完全相同的房间加密口令".to_string());
  }
  if status == 429 {
    return Err(cf_sync_429_message());
  }
  if !(200..300).contains(&status) {
    return Err(format!(
      "拉取实时同步包失败（HTTP {status}）{}",
      cf_short_detail(&text)
    ));
  }
  let value: serde_json::Value =
    serde_json::from_str(&text).map_err(|_| "Worker 返回内容不是合法 JSON".to_string())?;
  let ciphertext = value
    .get("ciphertext")
    .and_then(|v| v.as_str())
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(ToString::to_string);
  Ok(ciphertext)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn room_id_and_token_match_reference_vectors() {
    let pass = "helm-room-pass";
    assert_eq!(cf_sync_room_id(pass), "4e8fea6d18594456e6b8ad4d");
    assert_eq!(
      cf_sync_room_token(pass),
      "9cd58fcfc87782357b97c4cf37b20197a0752ab27d8730070a2060d88ce1f44d"
    );
    // 去掉首尾空白后派生结果一致（两端复制粘贴带空格也能对上）。
    assert_eq!(cf_sync_room_id("  helm-room-pass  "), cf_sync_room_id(pass));
    assert_eq!(cf_sync_room_token("\thelm-room-pass\n"), cf_sync_room_token(pass));
    // 不同口令 → 房间 ID 与令牌都不同。
    assert_ne!(cf_sync_room_id("another-pass"), cf_sync_room_id(pass));
    assert_ne!(cf_sync_room_token("another-pass"), cf_sync_room_token(pass));
    assert_eq!(cf_sync_room_id(pass).len(), 24);
    assert_eq!(cf_sync_room_token(pass).len(), 64);
  }

  #[test]
  fn normalize_worker_base_url_rules() {
    assert_eq!(
      normalize_cf_sync_base_url(" https://Helm-Sync.Example.workers.dev/ "),
      Ok("https://helm-sync.example.workers.dev".to_string())
    );
    assert_eq!(
      normalize_cf_sync_base_url("https://example.com/sync/"),
      Ok("https://example.com/sync".to_string())
    );
    assert_eq!(
      normalize_cf_sync_base_url("http://127.0.0.1:8787"),
      Ok("http://127.0.0.1:8787".to_string())
    );
    assert!(normalize_cf_sync_base_url("http://example.com").is_err());
    assert!(normalize_cf_sync_base_url("ftp://example.com").is_err());
    assert!(normalize_cf_sync_base_url("   ").is_err());
    assert!(normalize_cf_sync_base_url("not a url").is_err());
  }

  #[test]
  fn ws_url_uses_wss_and_query_token() {
    let url = cf_sync_ws_url(
      "https://helm-sync.example.workers.dev",
      "4e8fea6d18594456e6b8ad4d",
      "9cd58fcfc87782357b97c4cf37b20197a0752ab27d8730070a2060d88ce1f44d",
      "dev-1",
    );
    assert!(url.starts_with("wss://helm-sync.example.workers.dev/v1/ws?"));
    assert!(url.contains("room=4e8fea6d18594456e6b8ad4d"));
    assert!(url.contains("token=9cd58fcfc87782357b97c4cf37b20197a0752ab27d8730070a2060d88ce1f44d"));
    assert!(url.contains("deviceId=dev-1"));
    let local = cf_sync_ws_url("http://127.0.0.1:8787", "r", "t", "d");
    assert!(local.starts_with("ws://127.0.0.1:8787/v1/ws?"));
  }
}
