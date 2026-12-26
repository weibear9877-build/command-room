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
/// Worker 端单份密文上限（字符数，约 64MB）。
pub const CF_SYNC_MAX_CIPHERTEXT_CHARS: usize = 64 * 1024 * 1024;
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
              let cur_ver = mgr.store_mutation_version.load(Ordering::SeqCst);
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
    let local_ver_before = mgr.store_mutation_version.load(Ordering::SeqCst);
    let pushed_ver_before = self.last_pushed_mutation_version.load(Ordering::SeqCst);
    // 写入前再次校验 generation（拉取/解密期间可能已停止或重配同步）。
    if self.generation.load(Ordering::SeqCst) != gen_id {
      return false;
    }
    match mgr.apply_sync_bundle(app, payload, true, true).await {
      Ok(_res) => {
        self.last_applied_remote_at_ms.store(remote_at, Ordering::SeqCst);
        Self::persist_last_applied_remote(&mgr, remote_at).await;
        let after_ver = mgr.store_mutation_version.load(Ordering::SeqCst);
        // v35.2（Y3/Y4）：合并结果 = 远端新增 ∪ 本地未推变更，不能在合并后把当前版本标成“已推送”。
        // 只要本次合并带来了变化、或合并前本地还有未推送的变更，就把版本号推进一格并清掉已推送标记，
        // 让 WS 推送循环（/ 手动同步）主动把并集回推到 Worker，两端最终一致。
        let has_local_delta = after_ver != local_ver_before
          || (local_ver_before != 0 && local_ver_before != pushed_ver_before);
        if has_local_delta {
          mgr.store_mutation_version.fetch_add(1, Ordering::SeqCst);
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

  /// 打包本机最新同步包 → AES-256-GCM 加密 → HTTP POST 到 Worker。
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
    let target_ver = mgr.store_mutation_version.load(Ordering::SeqCst);
    let (mut payload, _cookie_count) = match mgr
      .build_sync_bundle_payload(app, true, None, true, true)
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
    // v35.2：把电脑端本地上传的小体积图片/文档（单个 ≤4MB）随同步包一起带给手机端。
    mgr.attach_embedded_media_blobs(&mut payload).await;
    let exported_at = payload.exported_at_ms;
    let encrypted = match crate::sync_bundle::encrypt_sync_bundle(&payload, pass) {
      Ok(v) => v,
      Err(err) => {
        self.update_status(gen_id, |st| {
          st.last_error = Some(format!("加密实时同步包失败: {err}"));
        });
        return;
      }
    };
    if encrypted.chars().count() > CF_SYNC_MAX_CIPHERTEXT_CHARS {
      self.update_status(gen_id, |st| {
        st.last_error = Some("同步包超过 64MB 上限，无法通过实时同步推送".to_string());
      });
      return;
    }
    let previous_pushed_at = self.last_pushed_exported_at_ms.load(Ordering::SeqCst);
    // 先记下这次推送的 exportedAt，防止 Worker 广播早于 HTTP 响应到达时把自己刚推的快照当成远端合并回来。
    self.last_pushed_exported_at_ms.store(exported_at, Ordering::SeqCst);
    let body = serde_json::json!({
      "ciphertext": encrypted,
      "updatedAt": exported_at,
      "deviceId": device_id,
      "deviceName": crate::self_hosted_sync::default_device_name(),
      "platform": crate::platform::current_platform_name(),
    })
    .to_string();
    let url = format!("{base}/v1/room/{room_id}");
    match cf_sync_http_request(app, "POST", &url, token, Some(body)).await {
      Ok((status, text)) if (200..300).contains(&status) => {
        self.last_pushed_exported_at_ms.store(exported_at, Ordering::SeqCst);
        self.last_pushed_mutation_version.store(target_ver, Ordering::SeqCst);
        self.update_status(gen_id, |st| {
          st.last_push_at_ms = now_ms();
          st.last_sync_at_ms = now_ms();
          st.last_error = None;
        });
        let _ = text;
      }
      Ok((403, _)) => {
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
      Ok((429, _)) => {
        self
          .last_pushed_exported_at_ms
          .store(previous_pushed_at, Ordering::SeqCst);
        self.update_status(gen_id, |st| {
          st.last_error = Some(cf_sync_429_message());
        });
        mgr.emit_current_snapshot(app).await;
      }
      Ok((status, text)) => {
        self
          .last_pushed_exported_at_ms
          .store(previous_pushed_at, Ordering::SeqCst);
        let detail: String = text.chars().take(160).collect();
        self.update_status(gen_id, |st| {
          st.last_error = Some(format!("上传实时同步包失败（HTTP {status}）{detail}"));
        });
        mgr.emit_current_snapshot(app).await;
      }
      Err(err) => {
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

/// HTTP 请求封装：桌面端走 reqwest（rustls），移动端走系统网络（原生 URLSession / OkHttp）。
async fn cf_sync_http_request(
  app: &AppHandle,
  method: &str,
  url: &str,
  token: &str,
  body: Option<String>,
) -> Result<(u16, String), String> {
  let mut headers = HashMap::new();
  headers.insert("X-Helm-Room-Token".to_string(), token.to_string());
  headers.insert("Content-Type".to_string(), "application/json".to_string());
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
    let cur_ver = self.store_mutation_version.load(Ordering::SeqCst);
    let pushed_ver = self.cf_sync_rt.last_pushed_mutation_version.load(Ordering::SeqCst);
    let need_push = !applied
      || (cur_ver != 0 && cur_ver != pushed_ver)
      || (applied && self.cf_sync_rt.last_pushed_mutation_version.load(Ordering::SeqCst) == 0 && cur_ver != 0);
    let mut pushed_at = 0u64;
    if need_push {
      let (mut payload, _) = self
        .build_sync_bundle_payload(app, true, None, true, true)
        .await?;
      self.attach_embedded_media_blobs(&mut payload).await;
      let exported_at = payload.exported_at_ms;
      let encrypted = crate::sync_bundle::encrypt_sync_bundle(&payload, &pass)?;
      let body = serde_json::json!({
        "ciphertext": encrypted,
        "updatedAt": exported_at,
        "deviceId": device_id,
        "deviceName": crate::self_hosted_sync::default_device_name(),
        "platform": crate::platform::current_platform_name(),
      })
      .to_string();
      let url = format!("{base}/v1/room/{room_id}");
      let (status, text) = cf_sync_http_request(app, "POST", &url, &token, Some(body)).await?;
      if status == 403 {
        return Err("房间口令校验失败（403）：Worker 里该房间已被另一口令占用".to_string());
      }
      if status == 429 {
        return Err(cf_sync_429_message());
      }
      if !(200..300).contains(&status) {
        let detail: String = text.chars().take(160).collect();
        return Err(format!("推送实时同步包失败（HTTP {status}）{detail}"));
      }
      self
        .cf_sync_rt
        .last_pushed_exported_at_ms
        .store(exported_at, Ordering::SeqCst);
      self
        .cf_sync_rt
        .last_pushed_mutation_version
        .store(self.store_mutation_version.load(Ordering::SeqCst), Ordering::SeqCst);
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
    let cur_ver = self.store_mutation_version.load(Ordering::SeqCst);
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
}

/// v35.2：只读探测房间是否已存在且口令匹配（Worker `?check=1` 模式，绝不占用 / 登记新房间）。
async fn cf_room_exists_with_token(app: &AppHandle, base: &str, room_id: &str, token: &str) -> bool {
  let url = format!("{base}/v1/room/{room_id}?check=1");
  match cf_sync_http_request(app, "GET", &url, token, None).await {
    Ok((status, _)) => (200..300).contains(&status),
    Err(_) => false,
  }
}

/// HTTP GET 远端最新密文并用房间口令解密；没有远端快照时返回 Ok(None)。
async fn cf_fetch_remote_payload_with_pass(
  app: &AppHandle,
  base: &str,
  room_id: &str,
  token: &str,
  passphrase: &str,
) -> Result<Option<crate::sync_bundle::SyncBundlePayload>, String> {
  let url = format!("{base}/v1/room/{room_id}");
  let (status, text) = cf_sync_http_request(app, "GET", &url, token, None).await?;
  if status == 403 {
    return Err("房间口令校验失败（403）：两台设备请填写完全相同的房间加密口令".to_string());
  }
  if status == 429 {
    return Err(cf_sync_429_message());
  }
  if !(200..300).contains(&status) {
    let detail: String = text.chars().take(160).collect();
    return Err(format!("拉取实时同步包失败（HTTP {status}）{detail}"));
  }
  let value: serde_json::Value =
    serde_json::from_str(&text).map_err(|_| "Worker 返回内容不是合法 JSON".to_string())?;
  let ciphertext = value
    .get("ciphertext")
    .and_then(|v| v.as_str())
    .map(str::trim)
    .filter(|s| !s.is_empty());
  let Some(ciphertext) = ciphertext else {
    return Ok(None);
  };
  // v35.4（H2）：细化解密失败报错——只有明确是 AEAD 认证失败（口令错误 / 密文损坏）时才提示口令可能不一致，
  // 其它格式 / 版本 / 解压 / 解析类失败按「坏包或版本不兼容」如实报告，避免一律误报为「房间加密口令不一致」。
  let payload = crate::sync_bundle::decrypt_sync_bundle(ciphertext, passphrase).map_err(|err| {
    if err == "同步口令错误或备份文件已损坏" {
      "远端实时同步包解密失败：房间加密口令可能不一致，或云端同步包损坏/校验失败（请确认两端房间口令完全一致；若仍失败可重新推送一次或清空云端房间后重试）".to_string()
    } else {
      format!("远端实时同步包解密失败（同步包损坏或格式/版本不兼容）: {err}")
    }
  })?;
  Ok(Some(payload))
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
