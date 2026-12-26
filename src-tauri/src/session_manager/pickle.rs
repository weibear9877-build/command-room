//! v36：Pickle 协议平台在 SessionManager 上的全部入口（双登录 + 邀请联动 + 等待队列自动复查 + 独立请求头）。

use super::*;
use crate::protocol_pickle::{
  self, PickleAccountOptions, PickleAccountStatus, PickleApiError, PickleInviteCheck,
  PickleSessionOutcome,
};
use crate::storage::PickleHeaderAdvanced;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PickleSmsSendResponse {
  pub expires_in: u64,
  pub region: String,
  pub message: String,
}

/// v36 硬性铁律：手机端（iOS）绝不允许做任何 Pickle 登录。
pub const PICKLE_IOS_NO_LOGIN_MESSAGE: &str =
  "手机端不支持 Pickle 登录，请在电脑端登录后同步（保持电脑端 Helm 在线自动续票）";

static PICKLE_USAGE_WATCHERS: std::sync::OnceLock<std::sync::Mutex<HashSet<String>>> =
  std::sync::OnceLock::new();
static PICKLE_WAITLIST_WATCHERS: std::sync::OnceLock<std::sync::Mutex<HashSet<String>>> =
  std::sync::OnceLock::new();

fn watcher_set(
  cell: &'static std::sync::OnceLock<std::sync::Mutex<HashSet<String>>>,
) -> &'static std::sync::Mutex<HashSet<String>> {
  cell.get_or_init(|| std::sync::Mutex::new(HashSet::new()))
}

/// 温和间隔（6–8 秒 + 抖动）自动复查等待队列。
const PICKLE_WAITLIST_RECHECK_BASE_MS: u64 = 7000;

struct PickleContext {
  uuid: String,
  proxy: Option<Url>,
  timezone: Option<String>,
  options: PickleAccountOptions,
}

impl SessionManager {
  pub(crate) fn pickle_options_from_account(acc: &AccountRecord) -> PickleAccountOptions {
    PickleAccountOptions::new(
      acc.pickle_profile.as_deref(),
      acc.pickle_headers.clone(),
      acc.pickle_build_lock.clone(),
    )
  }

  fn sync_pickle_account_options_locked(locked: &InnerState, uuid: &str) {
    if let Some(acc) = locked
      .store
      .accounts
      .iter()
      .find(|a| a.provider_id.is_pickle() && a.uuid == uuid)
    {
      crate::protocol_pickle::set_account_options(uuid, Self::pickle_options_from_account(acc));
    }
  }

  /// 把平台级 / 账号级「浏览器环境」覆盖同步进 fp_browser 内存表。
  pub(crate) fn sync_browser_env_overrides_locked(locked: &InnerState) {
    crate::fp_browser::set_provider_browser_env_overrides(
      locked.store.settings.provider_browser_env.clone(),
    );
    crate::fp_browser::set_account_browser_env_overrides(
      locked
        .store
        .accounts
        .iter()
        .filter_map(|a| a.browser_env.clone().map(|env| (a.uuid.clone(), env)))
        .collect(),
    );
  }

  async fn pickle_context(&self, uuid: &str) -> Result<PickleContext, String> {
    let locked = self.inner.lock().await;
    let acc = locked
      .store
      .accounts
      .iter()
      .find(|a| a.provider_id.is_pickle() && a.uuid == uuid)
      .ok_or_else(|| "未找到对应的 Pickle 账号".to_string())?;
    let proxy = Self::resolve_account_effective_proxy(&locked.store, acc)?;
    let timezone = acc.timezone.clone().or_else(|| {
      acc.proxy_pool_id.as_deref().and_then(|pid| {
        locked
          .store
          .proxy_pools
          .iter()
          .find(|p| p.id == pid)
          .and_then(|p| p.timezone.clone())
      })
    });
    let options = Self::pickle_options_from_account(acc);
    crate::protocol_pickle::set_account_options(uuid, options.clone());
    crate::protocol_pickle::register_pickle_proxy_hint(uuid, proxy.as_ref());
    Ok(PickleContext {
      uuid: uuid.to_string(),
      proxy,
      timezone,
      options,
    })
  }

  async fn pickle_emit_snapshot_locked(&self, app: &AppHandle) -> ManagerSnapshot {
    let locked = self.inner.lock().await;
    let snap = Self::snapshot_from_locked(&locked);
    drop(locked);
    self.emit_snapshot(app, &snap);
    snap
  }

  // ---------- 短信登录 ----------

  pub async fn send_pickle_sms_code(
    &self,
    raw_uuid: &str,
    phone: &str,
    region: Option<&str>,
  ) -> Result<PickleSmsSendResponse, String> {
    if cfg!(target_os = "ios") {
      return Err(PICKLE_IOS_NO_LOGIN_MESSAGE.to_string());
    }
    let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
    let ctx = self.pickle_context(&uuid).await?;
    let sent = protocol_pickle::request_phone_code(
      &uuid,
      ctx.proxy.as_ref(),
      &ctx.options,
      ctx.timezone.as_deref(),
      phone,
      region,
    )
    .await
    .map_err(|e| e.user_message())?;
    let phone_e164 = protocol_pickle::normalize_phone_e164(phone)?;
    protocol_pickle::put_sms_pending(
      &uuid,
      protocol_pickle::PickleSmsPending {
        pending_id: sent.pending_id.clone(),
        phone: phone_e164,
        region: sent.region.clone(),
        expires_at_ms: now_ms() + sent.expires_in.saturating_mul(1000),
      },
    );
    Ok(PickleSmsSendResponse {
      expires_in: sent.expires_in,
      region: sent.region,
      message: "验证码已发送，请查收短信（10 分钟内有效）".to_string(),
    })
  }

  pub async fn login_pickle_sms_code(
    self: &Arc<Self>,
    app: &AppHandle,
    raw_uuid: &str,
    phone: &str,
    code: &str,
  ) -> Result<ManagerSnapshot, String> {
    if cfg!(target_os = "ios") {
      let _ = (app, raw_uuid, phone, code);
      return Err(PICKLE_IOS_NO_LOGIN_MESSAGE.to_string());
    }
    let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
    let phone_e164 = protocol_pickle::normalize_phone_e164(phone)?;
    let Some(pending) = protocol_pickle::get_sms_pending(&uuid) else {
      return Err("请先点「发送验证码」获取短信验证码".to_string());
    };
    if now_ms() > pending.expires_at_ms {
      protocol_pickle::clear_sms_pending(&uuid);
      return Err(PickleApiError::CodeExpired.user_message());
    }
    if pending.phone != phone_e164 {
      return Err("手机号与发送验证码时不一致，请重新发送验证码".to_string());
    }
    let ctx = self.pickle_context(&uuid).await?;
    let issued = protocol_pickle::verify_phone_code(
      &uuid,
      ctx.proxy.as_ref(),
      &ctx.options,
      ctx.timezone.as_deref(),
      &pending.pending_id,
      code,
    )
    .await
    .map_err(|e| match e {
      PickleApiError::InvalidCode => PickleApiError::InvalidCode.user_message(),
      PickleApiError::CodeExpired => {
        protocol_pickle::clear_sms_pending(&uuid);
        PickleApiError::CodeExpired.user_message()
      }
      other => other.user_message(),
    })?;
    protocol_pickle::clear_sms_pending(&uuid);
    // 铁律：verify 一通过（issued）立刻把 PickleSession 持久化写入 pickle_sessions.json，
    // 哪怕随后 /api/session 发现处于 waitlist / 用户中途关掉 Helm 重开，也不用再收第二次短信码。
    self.pickle_adopt_issued_session(&uuid, &ctx, "sms", &issued).await;
    self
      .apply_pickle_login_session(app, &uuid, Some(phone_e164))
      .await
  }

  /// 保存新登录会话（先尽力吊销本机旧链，绝不吊销手机上的其它会话）。
  async fn pickle_adopt_issued_session(
    &self,
    uuid: &str,
    ctx: &PickleContext,
    method: &str,
    issued: &protocol_pickle::PickleLoginIssued,
  ) {
    if let Some(old) = protocol_pickle::get_session(uuid) {
      if old.login_session_token != issued.login_session_token {
        protocol_pickle::revoke_login_session(
          uuid,
          ctx.proxy.as_ref(),
          &ctx.options,
          ctx.timezone.as_deref(),
          &old.login_session_token,
        )
        .await;
      }
    }
    let profile = protocol_pickle::normalize_pickle_profile(&ctx.options.profile);
    let session = protocol_pickle::session_from_issued(issued, method, &profile);
    protocol_pickle::save_session(uuid, session);
  }

  // ---------- 谷歌授权（Stytch PKCE） ----------

  pub async fn start_pickle_browser_login(
    self: &Arc<Self>,
    app: &AppHandle,
    raw_uuid: &str,
  ) -> Result<ManagerSnapshot, String> {
    if cfg!(target_os = "ios") {
      let _ = (app, raw_uuid);
      return Err(PICKLE_IOS_NO_LOGIN_MESSAGE.to_string());
    }
    let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
    {
      let locked = self.inner.lock().await;
      if !locked
        .store
        .accounts
        .iter()
        .any(|a| a.provider_id.is_pickle() && a.uuid == uuid)
      {
        return Err("未找到对应的 Pickle 账号".to_string());
      }
    }
    let (auth_url, verifier) = protocol_pickle::build_stytch_authorize_url()?;
    let expires_at_ms = now_ms() + 10 * 60 * 1000;
    protocol_pickle::put_browser_pending(&uuid, verifier, expires_at_ms);
    #[cfg(desktop)]
    {
      if let Err(err) = self.open_account_auth_browser(app, &uuid, auth_url, None).await {
        protocol_pickle::clear_browser_pending(&uuid);
        return Err(err);
      }
      let snap = {
        let mut locked = self.inner.lock().await;
        locked.pickle_browser_waiting_uuid = Some(uuid.clone());
        locked.notice = None;
        #[cfg(desktop)]
        Self::apply_desktop_layout_locked(app, &locked);
        Self::snapshot_from_locked(&locked)
      };
      self.emit_snapshot(app, &snap);
      let mgr_bg = Arc::clone(self);
      let app_bg = app.clone();
      let uuid_bg = uuid.clone();
      tauri::async_runtime::spawn(async move {
        tokio::time::sleep(BROWSER_LOGIN_TIMEOUT).await;
        if protocol_pickle::peek_browser_pending_valid(&uuid_bg).is_some() {
          protocol_pickle::clear_browser_pending(&uuid_bg);
          crate::fp_browser::close_auth_window(&uuid_bg);
          let snap = {
            let mut locked = mgr_bg.inner.lock().await;
            if locked.pickle_browser_waiting_uuid.as_deref() == Some(uuid_bg.as_str()) {
              locked.pickle_browser_waiting_uuid = None;
              locked.notice = Some("等待 Pickle 浏览器授权超过 10 分钟，请重新登录".to_string());
              #[cfg(desktop)]
              Self::apply_desktop_layout_locked(&app_bg, &locked);
              Some(Self::snapshot_from_locked(&locked))
            } else {
              None
            }
          };
          if let Some(snap) = snap {
            mgr_bg.emit_snapshot(&app_bg, &snap);
          }
        }
      });
      Ok(snap)
    }
    #[cfg(not(desktop))]
    {
      let _ = auth_url;
      protocol_pickle::clear_browser_pending(&uuid);
      Err("当前平台请使用手机短信验证码登录 Pickle".to_string())
    }
  }

  pub async fn cancel_pickle_browser_waiting(
    self: &Arc<Self>,
    app: &AppHandle,
    raw_uuid: &str,
  ) -> Result<ManagerSnapshot, String> {
    let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
    protocol_pickle::clear_browser_pending(&uuid);
    #[cfg(desktop)]
    crate::fp_browser::close_auth_window(&uuid);
    let snap = {
      let mut locked = self.inner.lock().await;
      if locked.pickle_browser_waiting_uuid.as_deref() == Some(uuid.as_str()) {
        locked.pickle_browser_waiting_uuid = None;
      }
      Self::snapshot_from_locked(&locked)
    };
    self.emit_snapshot(app, &snap);
    Ok(snap)
  }

  pub async fn import_pickle_callback_or_token(
    self: &Arc<Self>,
    app: &AppHandle,
    raw_uuid: &str,
    raw_input: &str,
  ) -> Result<ManagerSnapshot, String> {
    if cfg!(target_os = "ios") {
      let _ = (app, raw_uuid, raw_input);
      return Err(PICKLE_IOS_NO_LOGIN_MESSAGE.to_string());
    }
    let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
    let token = protocol_pickle::parse_stytch_callback_input(raw_input)?;
    let Some(verifier) = protocol_pickle::peek_browser_pending_valid(&uuid).or_else(|| protocol_pickle::take_browser_pending(&uuid)) else {
      return Err(
        "未找到进行中的谷歌授权：请先点「打开独立指纹浏览器登录 Pickle」发起授权，再把回调 URL / Token 粘贴回来".to_string(),
      );
    };
    let ctx = self.pickle_context(&uuid).await?;
    let session_jwt = protocol_pickle::exchange_stytch_token(
      &uuid,
      ctx.proxy.as_ref(),
      &ctx.options,
      ctx.timezone.as_deref(),
      &token,
      &verifier,
    )
    .await
    .map_err(|e| e.user_message())?;
    protocol_pickle::clear_browser_pending(&uuid);
    let outcome = protocol_pickle::login_with_stytch_session(
      &uuid,
      ctx.proxy.as_ref(),
      &ctx.options,
      ctx.timezone.as_deref(),
      &session_jwt,
    )
    .await
    .map_err(|e| e.user_message())?;
    match outcome {
      protocol_pickle::PickleSocialOutcome::Issued(issued) => {
        self.pickle_adopt_issued_session(&uuid, &ctx, "google", &issued).await;
        #[cfg(desktop)]
        crate::fp_browser::close_auth_window(&uuid);
        {
          let mut locked = self.inner.lock().await;
          if locked.pickle_browser_waiting_uuid.as_deref() == Some(uuid.as_str()) {
            locked.pickle_browser_waiting_uuid = None;
          }
        }
        self.apply_pickle_login_session(app, &uuid, None).await
      }
      protocol_pickle::PickleSocialOutcome::PhoneVerificationRequired(_) => Err(
        "该账号需要手机验证：请切到「手机短信」页，用绑定的手机号收验证码登录 Pickle".to_string(),
      ),
    }
  }

  // ---------- 登录后校验 / 等待队列 / 退出 ----------

  async fn apply_pickle_login_session(
    self: &Arc<Self>,
    app: &AppHandle,
    uuid: &str,
    phone: Option<String>,
  ) -> Result<ManagerSnapshot, String> {
    let ctx = self.pickle_context(uuid).await?;
    let report = protocol_pickle::fetch_account_status(
      uuid,
      ctx.proxy.as_ref(),
      &ctx.options.clone(),
      ctx.timezone.as_deref(),
    )
    .await;
    let (snap, authed) = self
      .apply_pickle_probe_report(app, uuid, report, phone)
      .await?;
    if authed {
      self.start_pickle_realtime(app, uuid).await;
      self.schedule_auth_cloud_push(app);
    } else {
      self.spawn_pickle_waitlist_watcher(app, uuid);
    }
    Ok(snap)
  }

  async fn apply_pickle_probe_report(
    self: &Arc<Self>,
    app: &AppHandle,
    uuid: &str,
    report: protocol_pickle::PickleStatusReport,
    phone: Option<String>,
  ) -> Result<(ManagerSnapshot, bool), String> {
    let build_lock = report.build_lock;
    let error_msg = report.error.as_ref().map(|e| e.user_message());
    enum Applied {
      Ready,
      Waitlist(String),
      NeedsAuth(String),
      Failed(String),
    }
    let applied = match report.outcome {
      PickleSessionOutcome::Ready(st) => {
        self.write_pickle_ready_metadata(uuid, &st, build_lock, phone).await;
        Applied::Ready
      }
      PickleSessionOutcome::Waitlist(state) => {
        let mut locked = self.inner.lock().await;
        if let Some(acc) = locked
          .store
          .accounts
          .iter_mut()
          .find(|a| a.provider_id.is_pickle() && a.uuid == uuid)
        {
          acc.pickle_wait_state = Some(state.clone());
          acc.lightweight_chat = true;
          if acc.auth_state == AuthState::LoggedOut {
            acc.auth_state = AuthState::Unknown;
          }
          if let Some(lock) = build_lock {
            acc.pickle_build_lock = Some(lock);
          }
          if let Some(ref p) = phone {
            acc.pickle_phone = Some(p.clone());
          }
        }
        let _ = locked.persist_metadata();
        Self::sync_pickle_account_options_locked(&locked, uuid);
        let _ = locked;
        Applied::Waitlist(state)
      }
      PickleSessionOutcome::NeedsAuth(msg) => Applied::NeedsAuth(msg),
      PickleSessionOutcome::Failed(msg) => Applied::Failed(if msg.trim().is_empty() {
        error_msg.unwrap_or_else(|| "Pickle 状态刷新失败".to_string())
      } else {
        msg
      }),
    };
    let snap = {
      let mut locked = self.inner.lock().await;
      match &applied {
        Applied::Waitlist(state) => {
          locked.notice = Some(format!(
            "Pickle 账号处于等待队列（{state}）：请用邀请链接接受邀请 / 完成手机验证后点「重新检测」，系统也会自动复查"
          ));
        }
        Applied::Ready => {
          locked.notice = None;
        }
        Applied::NeedsAuth(msg) => {
          locked.notice = Some(msg.clone());
        }
        Applied::Failed(msg) => {
          locked.notice = Some(msg.clone());
        }
      }
      Self::snapshot_from_locked(&locked)
    };
    self.emit_snapshot(app, &snap);
    match applied {
      Applied::Ready => Ok((snap, true)),
      Applied::Waitlist(_) => Ok((snap, false)),
      Applied::NeedsAuth(msg) => Err(msg),
      Applied::Failed(msg) => Err(msg),
    }
  }

  async fn write_pickle_ready_metadata(
    self: &Arc<Self>,
    uuid: &str,
    st: &PickleAccountStatus,
    build_lock: Option<crate::storage::PickleBuildLock>,
    phone: Option<String>,
  ) {
    let mut locked = self.inner.lock().await;
    if let Some(acc) = locked
      .store
      .accounts
      .iter_mut()
      .find(|a| a.provider_id.is_pickle() && a.uuid == uuid)
    {
      acc.auth_state = AuthState::Authenticated;
      acc.auth_updated_at_ms = now_ms();
      acc.lightweight_chat = true;
      acc.pickle_wait_state = None;
      acc.quota_text = st.quota_text.clone();
      acc.quota_percent = st.quota_percent;
      acc.quota_detail = st.quota_detail.clone();
      if let Some(avatar) = st.avatar_url.as_ref().filter(|s| !s.trim().is_empty()) {
        acc.avatar_url = Some(avatar.clone());
      }
      if acc.auto_alias || acc.alias.trim().is_empty() || acc.alias == "待登录账号" {
        if let Some(name) = st
          .display_name
          .as_deref()
          .or(st.handle.as_deref())
          .map(str::trim)
          .filter(|s| !s.is_empty())
        {
          acc.alias = name.to_string();
          acc.auto_alias = true;
        }
      }
      if let Some(lock) = build_lock {
        acc.pickle_build_lock = Some(lock);
      }
      if let Some(ref p) = phone {
        acc.pickle_phone = Some(p.clone());
      }
    }
    if locked.pickle_browser_waiting_uuid.as_deref() == Some(uuid) {
      locked.pickle_browser_waiting_uuid = None;
    }
    let _ = locked.persist_metadata();
    Self::sync_pickle_account_options_locked(&locked, uuid);
    drop(locked);
    // v36：把 character_room_id 写进本机会话，供同步短票带给 iOS。
    if !st.character_room_id.trim().is_empty() {
      if let Some(mut sess) = protocol_pickle::get_session(uuid) {
        sess.character_room_id = Some(st.character_room_id.clone());
        sess.updated_at_ms = now_ms();
        protocol_pickle::save_session(uuid, sess);
      }
    }
  }

  /// 等待队列温和自动复查：每 ~6–8 秒（加抖动）查一次 /api/session；激活后自动进入协议聊天，无需重新输验证码。
  fn spawn_pickle_waitlist_watcher(self: &Arc<Self>, app: &AppHandle, uuid: &str) {
    let set = watcher_set(&PICKLE_WAITLIST_WATCHERS);
    if let Ok(mut g) = set.lock() {
      if !g.insert(uuid.to_string()) {
        return;
      }
    }
    let mgr = Arc::clone(self);
    let app_bg = app.clone();
    let uuid_bg = uuid.to_string();
    tauri::async_runtime::spawn(async move {
      loop {
        let wait_ms = crate::protocol_client::jitter_around_ms(PICKLE_WAITLIST_RECHECK_BASE_MS, 1000);
        tokio::time::sleep(std::time::Duration::from_millis(wait_ms)).await;
        if !protocol_pickle::has_session(&uuid_bg) {
          break;
        }
        let still_waiting = {
          let locked = mgr.inner.lock().await;
          locked
            .store
            .accounts
            .iter()
            .find(|a| a.provider_id.is_pickle() && a.uuid == uuid_bg)
            .map(|a| a.pickle_wait_state.is_some() && a.auth_state != AuthState::Authenticated)
            .unwrap_or(false)
        };
        if !still_waiting {
          break;
        }
        let ctx = match mgr.pickle_context(&uuid_bg).await {
          Ok(c) => c,
          Err(_) => break,
        };
        let report = protocol_pickle::fetch_account_status(
          &uuid_bg,
          ctx.proxy.as_ref(),
          &ctx.options.clone(),
          ctx.timezone.as_deref(),
        )
        .await;
        match report.outcome {
          PickleSessionOutcome::Ready(_) => {
            let _ = mgr.apply_pickle_probe_report(&app_bg, &uuid_bg, report, None).await;
            mgr.start_pickle_realtime(&app_bg, &uuid_bg).await;
            mgr.schedule_auth_cloud_push(&app_bg);
            break;
          }
          PickleSessionOutcome::Waitlist(_) => {
            // 仍等待：更新 Build 锁（如有）与档案，不打扰用户。
            if let Some(lock) = report.build_lock {
              let mut locked = mgr.inner.lock().await;
              if let Some(acc) = locked
                .store
                .accounts
                .iter_mut()
                .find(|a| a.provider_id.is_pickle() && a.uuid == uuid_bg)
              {
                acc.pickle_build_lock = Some(lock);
                let _ = locked.persist_metadata();
              }
            }
            continue;
          }
          PickleSessionOutcome::NeedsAuth(_) => break,
          PickleSessionOutcome::Failed(_) => continue,
        }
      }
      if let Ok(mut g) = watcher_set(&PICKLE_WAITLIST_WATCHERS).lock() {
        g.remove(&uuid_bg);
      }
    });
  }

  pub async fn refresh_pickle_account_status(
    self: &Arc<Self>,
    app: &AppHandle,
    raw_uuid: &str,
  ) -> Result<ManagerSnapshot, String> {
    let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
    let ctx = self.pickle_context(&uuid).await?;
    let report = protocol_pickle::fetch_account_status(
      &uuid,
      ctx.proxy.as_ref(),
      &ctx.options.clone(),
      ctx.timezone.as_deref(),
    )
    .await;
    let (snap, authed) = self.apply_pickle_probe_report(app, &uuid, report, None).await?;
    if authed {
      self.start_pickle_realtime(app, &uuid).await;
      self.schedule_auth_cloud_push(app);
    } else {
      self.spawn_pickle_waitlist_watcher(app, &uuid);
    }
    Ok(snap)
  }

  pub async fn logout_pickle_account(
    self: &Arc<Self>,
    app: &AppHandle,
    raw_uuid: &str,
  ) -> Result<ManagerSnapshot, String> {
    let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
    if let Some(sess) = protocol_pickle::get_session(&uuid) {
      if let Ok(ctx) = self.pickle_context(&uuid).await {
        protocol_pickle::revoke_login_session(
          &uuid,
          ctx.proxy.as_ref(),
          &ctx.options,
          ctx.timezone.as_deref(),
          &sess.login_session_token,
        )
        .await;
      }
    }
    protocol_pickle::remove_session(&uuid);
    protocol_pickle::stop_pickle_hub(&uuid);
    protocol_pickle::clear_sms_pending(&uuid);
    protocol_pickle::clear_browser_pending(&uuid);
    protocol_pickle::evict_account_client(&uuid);
    #[cfg(desktop)]
    crate::fp_browser::close_auth_window(&uuid);
    let _ = self.clear_account_data(app, "pickle", raw_uuid).await?;
    let snap = {
      let mut locked = self.inner.lock().await;
      if let Some(acc) = locked
        .store
        .accounts
        .iter_mut()
        .find(|a| a.provider_id.is_pickle() && a.uuid == uuid)
      {
        acc.pickle_wait_state = None;
      }
      if locked.pickle_browser_waiting_uuid.as_deref() == Some(uuid.as_str()) {
        locked.pickle_browser_waiting_uuid = None;
      }
      let _ = locked.persist_metadata();
      Self::snapshot_from_locked(&locked)
    };
    self.emit_snapshot(app, &snap);
    Ok(snap)
  }

  // ---------- 实时额度（SSE usage） ----------

  async fn start_pickle_realtime(self: &Arc<Self>, app: &AppHandle, uuid: &str) {
    let Ok(ctx) = self.pickle_context(uuid).await else {
      return;
    };
    protocol_pickle::ensure_pickle_hub(
      uuid,
      ctx.proxy.clone(),
      ctx.options.clone(),
      ctx.timezone.clone(),
    );
    let set = watcher_set(&PICKLE_USAGE_WATCHERS);
    if let Ok(mut g) = set.lock() {
      if !g.insert(uuid.to_string()) {
        return;
      }
    }
    let mgr = Arc::clone(self);
    let app_bg = app.clone();
    let uuid_bg = uuid.to_string();
    tauri::async_runtime::spawn(async move {
      loop {
        let Some(mut rx) = protocol_pickle::subscribe_pickle_hub(&uuid_bg) else {
          break;
        };
        loop {
          match rx.recv().await {
            Ok(ev) => {
              if let Some((qt, qp, qd)) = protocol_pickle::quota_from_usage_event(&ev) {
                mgr
                  .apply_pickle_quota_update(&app_bg, &uuid_bg, qt, qp, qd)
                  .await;
              }
            }
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
            Err(_) => break,
          }
        }
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        if !protocol_pickle::has_session(&uuid_bg) {
          break;
        }
      }
      if let Ok(mut g) = watcher_set(&PICKLE_USAGE_WATCHERS).lock() {
        g.remove(&uuid_bg);
      }
    });
  }

  async fn apply_pickle_quota_update(
    &self,
    app: &AppHandle,
    uuid: &str,
    quota_text: Option<String>,
    quota_percent: Option<u8>,
    quota_detail: Option<QuotaDetail>,
  ) {
    let snap = {
      let mut locked = self.inner.lock().await;
      let Some(acc) = locked
        .store
        .accounts
        .iter_mut()
        .find(|a| a.provider_id.is_pickle() && a.uuid == uuid)
      else {
        return;
      };
      if acc.auth_state != AuthState::Authenticated {
        return;
      }
      if quota_text.is_some() {
        acc.quota_text = quota_text;
      }
      if quota_percent.is_some() {
        acc.quota_percent = quota_percent;
      }
      if quota_detail.is_some() {
        acc.quota_detail = quota_detail;
      }
      let _ = locked.persist_metadata();
      Self::snapshot_from_locked(&locked)
    };
    self.emit_snapshot(app, &snap);
  }

  // ---------- 账号设置 / 请求头高级设置 / Build 锁 ----------

  #[allow(clippy::too_many_arguments)]
  pub async fn set_pickle_account_settings(self: &Arc<Self>, app: &AppHandle, raw_uuid: &str, profile: Option<String>, headers_json: Option<String>, invite: Option<String>, invite_clear: bool, browser_env: Option<String>, browser_env_clear: bool) -> Result<ManagerSnapshot, String> {
    let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
    let parsed_headers: Option<Option<PickleHeaderAdvanced>> = match headers_json.as_deref().map(str::trim) {
      None => None,
      Some("") | Some("null") => Some(None),
      Some(raw) => {
        let adv: PickleHeaderAdvanced = serde_json::from_str(raw)
          .map_err(|e| format!("协议请求头高级设置格式无效：{e}"))?;
        let clean = protocol_pickle::sanitize_header_advanced(adv)?;
        Some(Some(clean))
      }
    };
    let next_profile = profile
      .as_deref()
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .map(protocol_pickle::normalize_pickle_profile);
    let next_invite = if invite_clear {
      Some(None)
    } else {
      invite
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| Some(s.to_string()))
    };
    let next_browser_env: Option<Option<String>> = if browser_env_clear {
      Some(None)
    } else {
      browser_env
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|raw| {
          let m = crate::fp_browser::normalize_browser_env_mode(raw);
          if m == crate::fp_browser::BROWSER_ENV_DESKTOP || m == crate::fp_browser::BROWSER_ENV_MOBILE {
            Some(m)
          } else {
            None
          }
        })
    };
    let headers_was_set = parsed_headers.is_some();
    let profile_changed = {
      let mut locked = self.inner.lock().await;
      let Some(acc) = locked
        .store
        .accounts
        .iter_mut()
        .find(|a| a.provider_id.is_pickle() && a.uuid == uuid)
      else {
        return Err("未找到对应的 Pickle 账号".to_string());
      };
      let prev_profile = acc.pickle_profile.clone();
      if let Some(p) = next_profile.clone() {
        acc.pickle_profile = Some(p);
      }
      if let Some(h) = parsed_headers {
        acc.pickle_headers = h;
      }
      if let Some(inv) = next_invite {
        acc.pickle_invite = inv;
      }
      if let Some(env) = next_browser_env {
        acc.browser_env = env;
      }
      let changed = acc.pickle_profile != prev_profile;
      let _ = locked.persist_metadata();
      Self::sync_pickle_account_options_locked(&locked, &uuid);
      Self::sync_browser_env_overrides_locked(&locked);
      changed
    };
    if profile_changed || headers_was_set {
      // 画像 / 请求头变化：重建该账号的实时流。
      protocol_pickle::stop_pickle_hub(&uuid);
      let authed = {
        let locked = self.inner.lock().await;
        locked
          .store
          .accounts
          .iter()
          .any(|a| a.provider_id.is_pickle() && a.uuid == uuid && a.auth_state == AuthState::Authenticated)
      };
      if authed {
        self.start_pickle_realtime(app, &uuid).await;
      }
    }
    Ok(self.pickle_emit_snapshot_locked(app).await)
  }

  pub async fn set_account_browser_env(
    self: &Arc<Self>,
    app: &AppHandle,
    raw_provider: &str,
    raw_uuid: &str,
    env: &str,
  ) -> Result<ManagerSnapshot, String> {
    let provider_id = ProviderId::parse(raw_provider).ok_or_else(|| "无效的服务标识".to_string())?;
    let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
    let mode = crate::fp_browser::normalize_browser_env_mode(env);
    let stored = if mode == crate::fp_browser::BROWSER_ENV_DESKTOP || mode == crate::fp_browser::BROWSER_ENV_MOBILE {
      Some(mode)
    } else {
      None
    };
    {
      let mut locked = self.inner.lock().await;
      let Some(acc) = locked
        .store
        .accounts
        .iter_mut()
        .find(|a| a.provider_id == provider_id && a.uuid == uuid)
      else {
        return Err("未找到对应的账号记录".to_string());
      };
      acc.browser_env = stored;
      let _ = locked.persist_metadata();
      Self::sync_browser_env_overrides_locked(&locked);
    }
    Ok(self.pickle_emit_snapshot_locked(app).await)
  }

  pub async fn set_provider_browser_env(
    self: &Arc<Self>,
    app: &AppHandle,
    raw_provider: &str,
    config_json: &str,
  ) -> Result<ManagerSnapshot, String> {
    let provider_id = ProviderId::parse(raw_provider).ok_or_else(|| "无效的服务标识".to_string())?;
    let key = provider_id.as_str().trim().to_ascii_lowercase();
    let trimmed = config_json.trim();
    let mut cfg: crate::storage::BrowserEnvConfig = if trimmed.is_empty() {
      Default::default()
    } else {
      serde_json::from_str(trimmed).map_err(|e| format!("浏览器环境配置格式无效：{e}"))?
    };
    cfg.mode = crate::fp_browser::normalize_browser_env_mode(&cfg.mode);
    let clean_val = |raw: &Option<String>, field: &str| -> Result<Option<String>, String> {
      let Some(v) = raw.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
      };
      if v.to_ascii_lowercase().contains("moltskin") {
        return Err(format!("浏览器环境参数「{field}」不能包含 moltskin"));
      }
      if v.chars().any(|c| c == '\r' || c == '\n' || c == '\0') {
        return Err(format!("浏览器环境参数「{field}」不能包含换行或控制字符"));
      }
      Ok(Some(v.to_string()))
    };
    cfg.platform = clean_val(&cfg.platform, "platform")?;
    cfg.webgl = clean_val(&cfg.webgl, "webgl")?;
    cfg.screen = clean_val(&cfg.screen, "screen")?;
    cfg.user_agent = clean_val(&cfg.user_agent, "userAgent")?;
    if let Some(preset) = cfg.preset.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
      if !crate::fp_browser::MOBILE_ENV_PRESETS.iter().any(|p| p.id == preset) {
        return Err(format!("未知的手机预设：{preset}"));
      }
      cfg.preset = Some(preset.to_string());
    } else {
      cfg.preset = None;
    }
    {
      let mut locked = self.inner.lock().await;
      if !resolve_provider(&provider_id).is_some_and(|s| s.info.enabled) {
        return Err("未找到对应的平台配置".to_string());
      }
      if cfg.mode == crate::fp_browser::BROWSER_ENV_MOBILE {
        locked.store.settings.provider_browser_env.insert(key, cfg);
      } else {
        locked.store.settings.provider_browser_env.remove(&key);
      }
      let _ = locked.persist_metadata();
      Self::sync_browser_env_overrides_locked(&locked);
    }
    Ok(self.pickle_emit_snapshot_locked(app).await)
  }

  pub async fn get_pickle_effective_headers(
    &self,
    raw_uuid: &str,
  ) -> Result<serde_json::Value, String> {
    let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
    let ctx = self.pickle_context(&uuid).await?;
    let profile = protocol_pickle::normalize_pickle_profile(&ctx.options.profile);
    protocol_pickle::ensure_endpoints_fresh(ctx.proxy.as_ref(), &profile).await;
    let ep = protocol_pickle::cached_endpoints();
    let entries = protocol_pickle::preview_effective_headers(&uuid, &ctx.options, ctx.timezone.as_deref());
    let effective_build = protocol_pickle::effective_client_build(&profile, &ctx.options);
    Ok(serde_json::json!({
      "headers": entries,
      "profile": profile,
      "effectiveBuild": effective_build,
      "latestIosBuild": ep.released_build,
      "latestAndroidBuild": ep.released_android_build,
      "apiBase": ep.api_base,
      "fetchedAtMs": ep.fetched_at_ms,
      "lockedAtMs": ctx.options.build_lock.as_ref().map(|l| l.locked_at_ms).unwrap_or(0),
    }))
  }

  pub async fn sync_pickle_latest_build(
    self: &Arc<Self>,
    app: &AppHandle,
    raw_uuid: &str,
  ) -> Result<ManagerSnapshot, String> {
    let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
    let ctx = self.pickle_context(&uuid).await?;
    let profile = protocol_pickle::normalize_pickle_profile(&ctx.options.profile);
    let lock = protocol_pickle::sync_latest_build_lock(ctx.proxy.as_ref(), &profile)
      .await
      .map_err(|e| e.user_message())?;
    {
      let mut locked = self.inner.lock().await;
      let Some(acc) = locked
        .store
        .accounts
        .iter_mut()
        .find(|a| a.provider_id.is_pickle() && a.uuid == uuid)
      else {
        return Err("未找到对应的 Pickle 账号".to_string());
      };
      acc.pickle_build_lock = Some(lock);
      // 手动「同步官网最新 Build」：同时清掉手填的 X-Client-Build 覆盖，让新锁定值生效。
      if let Some(h) = acc.pickle_headers.as_mut() {
        h.x_client_build = None;
      }
      let _ = locked.persist_metadata();
      Self::sync_pickle_account_options_locked(&locked, &uuid);
    }
    Ok(self.pickle_emit_snapshot_locked(app).await)
  }

  // ---------- 邀请链接 / 邀请码 ----------

  pub async fn verify_pickle_invite(
    &self,
    raw_uuid: &str,
    raw_input: &str,
  ) -> Result<PickleInviteCheck, String> {
    let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
    let ctx = self.pickle_context(&uuid).await?;
    let check = protocol_pickle::verify_invite(
      &uuid,
      ctx.proxy.as_ref(),
      &ctx.options,
      ctx.timezone.as_deref(),
      raw_input,
    )
    .await;
    if check.ok {
      let trimmed = raw_input.trim();
      if !trimmed.is_empty() {
        let mut locked = self.inner.lock().await;
        if let Some(acc) = locked
          .store
          .accounts
          .iter_mut()
          .find(|a| a.provider_id.is_pickle() && a.uuid == uuid)
        {
          acc.pickle_invite = Some(trimmed.to_string());
          let _ = locked.persist_metadata();
        }
      }
    }
    Ok(check)
  }

  pub async fn open_pickle_invite_window(
    self: &Arc<Self>,
    app: &AppHandle,
    raw_uuid: &str,
    url: Option<String>,
    mobile: bool,
  ) -> Result<ManagerSnapshot, String> {
    if cfg!(target_os = "ios") {
      let _ = (app, raw_uuid, url, mobile);
      return Err("iOS 端请直接在手机浏览器打开邀请链接（或在手机端用对应手机号接受邀请）".to_string());
    }
    #[cfg(desktop)]
    {
      let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
      let stored_invite = {
        let locked = self.inner.lock().await;
        let acc = locked
          .store
          .accounts
          .iter()
          .find(|a| a.provider_id.is_pickle() && a.uuid == uuid)
          .ok_or_else(|| "未找到对应的 Pickle 账号".to_string())?;
        acc.pickle_invite.clone()
      };
      let raw_target = url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or(stored_invite)
        .unwrap_or_default();
      let target = if raw_target.is_empty() {
        "https://pickle.com/".to_string()
      } else if raw_target.starts_with("http://") || raw_target.starts_with("https://") {
        raw_target
      } else if raw_target.contains("pickle.com") {
        format!("https://{}", raw_target.trim_start_matches('/'))
      } else {
        let code = protocol_pickle::extract_invite_code(&raw_target);
        if code.is_empty() {
          "https://pickle.com/".to_string()
        } else {
          format!("https://pickle.com/invite/{}", code)
        }
      };
      if mobile {
        crate::fp_browser::set_temp_browser_env_override(&uuid, crate::fp_browser::BROWSER_ENV_MOBILE);
      }
      let open_res = self.open_account_auth_browser(app, &uuid, target, None).await;
      if open_res.is_err() {
        crate::fp_browser::set_temp_browser_env_override(&uuid, crate::fp_browser::BROWSER_ENV_DESKTOP);
      }
      open_res?;
      Ok(self.get_snapshot().await)
    }
    #[cfg(not(desktop))]
    {
      let _ = (app, url, mobile);
      Err("当前平台不支持在指纹浏览器打开邀请链接".to_string())
    }
  }
}

impl SessionManager {
  /// v36：桌面端 Pickle 会话保活——启动时立即检查一次，之后每 12 小时巡检一次；
  /// 到期不足 4 天就静默刷新续上新的 7 天（单飞锁防并发），续完即触发同步把新短票推给 iOS。
  pub(super) fn start_pickle_session_keepalive(self: &Arc<Self>, app: AppHandle) {
    let mgr = Arc::clone(self);
    tauri::async_runtime::spawn(async move {
      loop {
        mgr.pickle_keepalive_tick(&app).await;
        tokio::time::sleep(std::time::Duration::from_secs(12 * 3600)).await;
      }
    });
  }

  async fn pickle_keepalive_tick(self: &Arc<Self>, app: &AppHandle) {
    if cfg!(any(target_os = "ios", target_os = "android")) {
      return;
    }
    let targets: Vec<PickleContext> = {
      let locked = self.inner.lock().await;
      locked
        .store
        .accounts
        .iter()
        .filter(|a| {
          a.provider_id.is_pickle()
            && a.auth_state == AuthState::Authenticated
            && protocol_pickle::get_session(&a.uuid)
              .map(|s| !s.passive_access_only && !s.login_session_token.trim().is_empty())
              .unwrap_or(false)
        })
        .filter_map(|acc| {
          let proxy = Self::resolve_account_effective_proxy(&locked.store, acc).ok().flatten();
          let timezone = acc.timezone.clone();
          Some(PickleContext {
            uuid: acc.uuid.clone(),
            proxy,
            timezone,
            options: Self::pickle_options_from_account(acc),
          })
        })
        .collect()
    };
    let mut refreshed = false;
    for ctx in targets {
      // 逐个静默续期；失败（网络 / 代理暂时不可用）等下一轮巡检，不打扰用户。
      if let Ok(true) = protocol_pickle::keepalive_refresh_if_needed(
        &ctx.uuid,
        ctx.proxy.as_ref(),
        &ctx.options,
        ctx.timezone.as_deref(),
      )
      .await
      {
        refreshed = true;
      }
    }
    if refreshed {
      self.schedule_auth_cloud_push(app);
    }
  }

  /// 供 `refresh_lightweight_account_status_inner` 分发：Pickle 走独立协议会话探测。
  pub(super) async fn refresh_pickle_lightweight_status(
    self: &Arc<Self>,
    app: &AppHandle,
    key: AccountKey,
    emit_notice: bool,
  ) -> Result<ManagerSnapshot, String> {
    match self.refresh_pickle_account_status(app, &key.uuid).await {
      Ok(snap) => Ok(snap),
      Err(msg) => {
        let snap = {
          let mut locked = self.inner.lock().await;
          if emit_notice {
            locked.notice = Some(msg);
          }
          Self::snapshot_from_locked(&locked)
        };
        self.emit_snapshot(app, &snap);
        Ok(snap)
      }
    }
  }
}

