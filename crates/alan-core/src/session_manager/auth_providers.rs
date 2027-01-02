use super::*;

/// v35.3：「我已登录，同步 Cookie / 切协议」探测到的账号元数据（用于 apply_detected_metadata）。
#[derive(Clone)]
struct LoginProbeMeta {
    identity: Option<String>,
    avatar: Option<String>,
    quota_text: Option<String>,
    quota_percent: Option<u8>,
    quota_detail: Option<QuotaDetail>,
}

impl SessionManager {
    pub(super) async fn read_multi_host_cookie_header(
        &self,
        app: &AppHandle,
        key: &AccountKey,
        hosts: Vec<String>,
    ) -> Result<String, String> {
        #[cfg(target_os = "macos")]
        {
            let parsed_uuid =
                Uuid::parse_str(&key.uuid).map_err(|_| "无效的账号 UUID".to_string())?;
            let _guard = self.protocol_cookie_read_lock.lock().await;
            let format_specs = |specs: Vec<platform::ImportedCookieSpec>| {
                specs
                    .into_iter()
                    .filter(|c| !c.name.trim().is_empty())
                    .map(|c| format!("{}={}", c.name.trim(), c.value))
                    .collect::<Vec<_>>()
                    .join("; ")
            };
            let mut res = Err("uninitialized".to_string());
            for (idx, delay_ms) in [0u64, 250, 500].iter().enumerate() {
                if *delay_ms > 0 {
                    tokio::time::sleep(std::time::Duration::from_millis(*delay_ms)).await;
                }
                res = platform::read_macos_cookie_specs_for_hosts(app, parsed_uuid, hosts.clone())
                    .await
                    .map(format_specs);
                if res.as_ref().map_or(false, |h| !h.trim().is_empty()) || idx == 2 {
                    break;
                }
            }
            let base_key = base_account_key(key);
            if let Ok(ref header) = res {
                if !header.trim().is_empty() {
                    if let Ok(mut cache) = self.windows_protocol_cookie_cache.lock() {
                        cache.insert(base_key, (header.clone(), now_ms()));
                    }
                    return Ok(header.clone());
                }
            }
            let now = now_ms();
            if let Ok(cache) = self.windows_protocol_cookie_cache.lock() {
                if let Some((cached, ts)) = cache.get(&base_key) {
                    if now.saturating_sub(*ts) < PROTOCOL_COOKIE_CACHE_TTL_MS
                        && !cached.trim().is_empty()
                    {
                        return Ok(cached.clone());
                    }
                }
            }
            if let Err(ref err) = res {
                crate::observability::log_event(
                    "WARN",
                    "cookie",
                    &format!(
                        "read_multi_host_cookie_header({}): {err}",
                        key.provider_id.as_str()
                    ),
                );
            }
            return res;
        }
        #[cfg(windows)]
        {
            // V1.1.5：Cue / 小豆改与 Hark / Muse / Dot / Gemini 同源——直接从本地磁盘（profiles/{uuid}/fp-chromium）
            // 解密读取登录 Cookie，零 WebView2、零隐藏 Chrome。读到认证 Cookie 就写入协议 Cookie 缓存并返回；
            // 读不到先看缓存，仍没有则返回清晰中文引导，绝不再拉起内嵌 WebView2 报错。
            let _ = hosts;
            let base_key = base_account_key(key);
            let entry_url = if key.provider_id.is_cue() {
                "https://cue.im/login".to_string()
            } else if key.provider_id.is_xiaodou() {
                "https://www.doubao.com/".to_string()
            } else {
                resolve_provider(&key.provider_id)
                    .map(|s| s.info.entry_url.clone())
                    .unwrap_or_default()
            };
            crate::fp_browser::set_app_handle(app);
            let fresh = crate::fp_browser::protocol_cookie_header(
                &base_key.uuid,
                base_key.provider_id.as_str(),
                &entry_url,
            )
            .await;
            if let Some(header) = fresh.filter(|h| {
                !h.trim().is_empty() && crate::protocol_client::cookie_header_has_auth(h)
            }) {
                if let Ok(mut cache) = self.windows_protocol_cookie_cache.lock() {
                    cache.insert(base_key.clone(), (header.clone(), now_ms()));
                }
                crate::protocol_client::register_protocol_cookie_owner(&header, &base_key.uuid);
                return Ok(header);
            }
            let now = now_ms();
            if let Ok(cache) = self.windows_protocol_cookie_cache.lock() {
                if let Some((cached, ts)) = cache.get(&base_key) {
                    if now.saturating_sub(*ts) < PROTOCOL_COOKIE_CACHE_TTL_MS
                        && !cached.trim().is_empty()
                    {
                        return Ok(cached.clone());
                    }
                }
            }
            return Err(
                "未在本地磁盘读取到登录态，请在外部指纹浏览器登录后点「同步 Cookie」".to_string(),
            );
        }
        #[cfg(mobile)]
        {
            let _ = hosts;
            let spec = resolve_provider(&key.provider_id)
                .ok_or_else(|| "未找到对应的服务配置".to_string())?;
            let urls = Self::collect_provider_cookie_urls(&spec)
                .into_iter()
                .map(|u| u.to_string())
                .collect::<Vec<_>>();
            let specs =
                platform::mobile::export_profile_cookies(app, &key.uuid, spec.cookie_hosts(), urls)
                    .await?;
            return Ok(specs
                .into_iter()
                .filter(|c| !c.name.trim().is_empty())
                .map(|c| format!("{}={}", c.name.trim(), c.value))
                .collect::<Vec<_>>()
                .join("; "));
        }
        #[cfg(not(any(target_os = "macos", windows, mobile)))]
        {
            let _ = (app, key, hosts);
            Ok(String::new())
        }
    }

    pub(super) async fn read_cue_cookie_header_for_key(
        &self,
        app: &AppHandle,
        key: &AccountKey,
    ) -> Result<String, String> {
        let base_key = base_account_key(key);
        let res = self
            .read_multi_host_cookie_header(
                app,
                &base_key,
                vec![
                    "cue.im".to_string(),
                    "manus.im".to_string(),
                    "api.manus.im".to_string(),
                ],
            )
            .await;
        if let Ok(ref header) = res {
            // v34：登记「Cue 会话 token → 账号 uuid」，协议端据此按 uuid + FP # 派生该账号唯一的固定 x-client-id
            crate::protocol_cue::register_cue_cookie_account(header, &base_key.uuid);
        }
        res
    }

    pub(super) async fn read_xiaodou_cookie_header_for_key(
        &self,
        app: &AppHandle,
        key: &AccountKey,
    ) -> Result<String, String> {
        self.read_multi_host_cookie_header(
            app,
            key,
            vec![
                "doubao.com".to_string(),
                "www.doubao.com".to_string(),
                "api-normal.doubao.com".to_string(),
                "accounts.doubao.com".to_string(),
            ],
        )
        .await
    }

    #[cfg(desktop)]
    pub(super) async fn ensure_xiaodou_webview_cookies(&self, app: &AppHandle, key: &AccountKey) {
        if !key.provider_id.is_xiaodou() {
            return;
        }
        let hosts = vec![
            "doubao.com".to_string(),
            "www.doubao.com".to_string(),
            "api-normal.doubao.com".to_string(),
            "accounts.doubao.com".to_string(),
        ];
        #[cfg(target_os = "macos")]
        let all_specs = {
            let Ok(parsed_uuid) = Uuid::parse_str(&key.uuid) else {
                return;
            };
            platform::read_macos_cookie_specs_for_hosts(app, parsed_uuid, hosts)
                .await
                .unwrap_or_default()
        };
        #[cfg(windows)]
        let all_specs = self
            .read_windows_cookie_specs_for_hosts(app, key, hosts)
            .await
            .unwrap_or_default();
        #[cfg(not(any(target_os = "macos", windows)))]
        let all_specs: Vec<platform::ImportedCookieSpec> = Vec::new();

        let missing = crate::protocol_xiaodou::collect_missing_xiaodou_root_cookies(&all_specs);
        if missing.is_empty() {
            return;
        }
        let Some((proxy_raw, profile_dir)) = ({
            let locked = self.inner.lock().await;
            locked
                .store
                .accounts
                .iter()
                .find(|a| a.provider_id == key.provider_id && a.uuid == key.uuid)
                .map(|a| {
                    (
                        a.proxy_url.clone().unwrap_or_default(),
                        locked.app_data_dir.join("profiles").join(&key.uuid),
                    )
                })
        }) else {
            return;
        };
        let Ok(entry_url) = Url::parse("https://www.doubao.com/") else {
            return;
        };
        let _ = self
            .write_imported_cookies_to_store(
                app,
                key,
                &entry_url,
                &proxy_raw,
                &profile_dir,
                &missing,
                &[],
            )
            .await;
    }

    pub(super) fn clear_pending_cue_login(&self, uuid: &str) {
        #[cfg(any(desktop, target_os = "android"))]
        if let Ok(mut state) = self.cue_login_state.lock() {
            state.nonces.retain(|_, pending| pending.uuid != uuid);
        }
        #[cfg(not(any(desktop, target_os = "android")))]
        {
            let _ = uuid;
        }
        crate::fp_browser::close_auth_window(uuid);
    }

    pub(super) fn clear_pending_hark_login(&self, uuid: &str) {
        if let Ok(mut state) = self.hark_login_state.lock() {
            state.nonces.retain(|_, pending| pending.uuid != uuid);
        }
        crate::fp_browser::close_auth_window(uuid);
    }

    pub(super) async fn apply_cue_token_and_verify(
        self: &Arc<Self>,
        app: &AppHandle,
        raw_uuid: &str,
        token: &str,
    ) -> Result<ManagerSnapshot, String> {
        let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
        let key = AccountKey {
            provider_id: ProviderId::cue(),
            uuid: uuid.clone(),
        };
        self.clear_pending_cue_login(&uuid);
        let clean_tok = token.trim();
        if clean_tok.is_empty() {
            return Err("Cue 登录 Token 为空".to_string());
        }

        let (proxy_url, proxy_raw, profile_dir) = {
            let locked = self.inner.lock().await;
            let acc = locked
                .store
                .accounts
                .iter()
                .find(|a| a.provider_id == key.provider_id && a.uuid == key.uuid)
                .ok_or_else(|| "未找到对应的 Cue 账号".to_string())?;
            let proxy_url = Self::resolve_account_effective_proxy(&locked.store, acc)?;
            (
                proxy_url,
                acc.proxy_url.clone().unwrap_or_default(),
                locked.app_data_dir.join("profiles").join(&key.uuid),
            )
        };

        let cookie_header = format!("cue_session_id={clean_tok}; session_id={clean_tok}");
        // v34：先把「本次登录 token → 账号 uuid」登记好，check_session 里的 x-client-id 才能按 uuid + FP # 派生
        crate::protocol_cue::register_cue_cookie_account(&cookie_header, &uuid);
        let identity =
            match crate::protocol_cue::check_session(proxy_url.as_ref(), &cookie_header).await {
                crate::protocol_client::ProtocolOutcome::Ok(id) => id,
                crate::protocol_client::ProtocolOutcome::NeedsAuth(msg)
                | crate::protocol_client::ProtocolOutcome::FallbackWebView(msg) => {
                    return Err(msg);
                }
                crate::protocol_client::ProtocolOutcome::NeedsApproval { approval, .. } => {
                    return Err(approval.summary);
                }
            };

        let entry_url =
            Url::parse("https://cue.im/").map_err(|_| "Cue 入口地址无效".to_string())?;
        let specs = crate::protocol_cue::build_cue_cookie_specs(clean_tok);
        let clear_hosts = resolve_provider(&ProviderId::cue())
            .map(|s| s.cookie_hosts())
            .unwrap_or_default();
        self.write_imported_cookies_to_store(
            app,
            &key,
            &entry_url,
            &proxy_raw,
            &profile_dir,
            &specs,
            &clear_hosts,
        )
        .await?;

        let resolved_id = identity.email.or(identity.name);
        let _ = self
            .apply_detected_metadata(
                app,
                key.clone(),
                0,
                resolved_id,
                None,
                identity.avatar,
                Some(
                    identity
                        .quota_text
                        .unwrap_or_else(|| "协议已连接".to_string()),
                ),
                identity.quota_percent,
                identity.quota_detail,
            )
            .await;
        #[cfg(target_os = "macos")]
        self.refresh_account_cookie_expiry(app, key.clone(), true)
            .await;

        let snap = {
            let mut locked = self.inner.lock().await;
            #[cfg(not(target_os = "macos"))]
            if let Some(target) = locked
                .store
                .accounts
                .iter_mut()
                .find(|a| a.provider_id == key.provider_id && a.uuid == key.uuid)
            {
                target.cookie_expires_at_ms = Some(now_ms() + 90 * 86_400 * 1000);
                target.cookie_session_only = false;
                locked.persist_or_notify(MessageWrites::Unchanged);
            }
            if locked.cue_browser_waiting_uuid.as_deref() == Some(key.uuid.as_str()) {
                locked.cue_browser_waiting_uuid = None;
            }
            #[cfg(desktop)]
            if let Some(entry) = locked.warm_pool.remove(&key) {
                Self::close_warm_entry(app, entry);
            }
            #[cfg(desktop)]
            Self::apply_desktop_layout_locked(app, &locked);
            locked.account_page_errors.remove(&key);
            locked.notice = Some("Cue 登录成功，已接入原生协议通道".to_string());
            Self::snapshot_from_locked(&locked)
        };
        #[cfg(mobile)]
        {
            let next_seq = self.current_seq.load(Ordering::SeqCst);
            let _ = crate::platform::mobile::close_active_session(app, next_seq).await;
        }
        self.emit_snapshot(app, &snap);
        Ok(snap)
    }

    #[cfg(desktop)]
    pub(super) async fn ensure_cue_listener(
        self: &Arc<Self>,
        app: &AppHandle,
    ) -> Result<(), String> {
        let app_data_dir = { self.inner.lock().await.app_data_dir.clone() };
        let mgr = Arc::clone(self);
        let app_handle = app.clone();
        platform::ensure_cue_callback_listener(&app_data_dir, move |callback_url| {
            let mgr_inner = Arc::clone(&mgr);
            let app_inner = app_handle.clone();
            async move {
                mgr_inner
                    .handle_cue_desktop_callback(&app_inner, &callback_url)
                    .await;
            }
        })
        .await
    }

    async fn resolve_cue_callback_token(
        &self,
        uuid: &str,
        callback_url: &str,
        expected_nonce: Option<&str>,
    ) -> Result<String, String> {
        match crate::protocol_cue::extract_cue_callback_credential(callback_url, expected_nonce)? {
            crate::protocol_cue::CueCallbackCredential::SessionToken(tok) => Ok(tok),
            crate::protocol_cue::CueCallbackCredential::LoginCode(code) => {
                let proxy_url = {
                    let locked = self.inner.lock().await;
                    locked
                        .store
                        .accounts
                        .iter()
                        .find(|a| a.provider_id.is_cue() && a.uuid == uuid)
                        .map(|acc| Self::resolve_account_effective_proxy(&locked.store, acc))
                        .transpose()?
                        .flatten()
                };
                crate::protocol_cue::exchange_login_code_for_token(proxy_url.as_ref(), &code).await
            }
        }
    }

    #[cfg(any(desktop, target_os = "android"))]
    pub(crate) async fn handle_cue_desktop_callback(
        self: &Arc<Self>,
        app: &AppHandle,
        callback_url: &str,
    ) {
        let Ok(url) = Url::parse(callback_url.trim()) else {
            return;
        };
        if !matches!(url.scheme(), "cue" | "cuedev") {
            return;
        }
        let nonce = url
            .query_pairs()
            .find(|(key, _)| key == "nonce")
            .map(|(_, v)| v.into_owned());
        // v39.7.3：关闭 Cue 登录回调的模糊兜底——不再吃「唯一一条 nonce」、不再用 cue_browser_waiting_uuid、
        // 也不再猜「全库仅 1 个未登录 Cue 账号」；必须精确匹配回调里的 nonce，匹配不到就提示并直接 return。
        let (pending, expected_nonce) = {
            let mut state = self.cue_login_state.lock().unwrap();
            let now = std::time::Instant::now();
            state.nonces.retain(|_, p| p.expires_at > now);
            match nonce.as_ref().and_then(|n| state.nonces.remove(n.as_str())) {
                Some(p) => (Some(p), nonce.clone()),
                None => (None, None),
            }
        };

        let (target_uuid, expired, waiter) = if let Some(p) = pending {
            (
                p.uuid,
                p.expires_at <= std::time::Instant::now(),
                Some(p.waiter),
            )
        } else {
            let snap = {
                let mut locked = self.inner.lock().await;
                locked.notice = Some(
                    "收到 Cue 授权回调，但未匹配到待登录账号，请在对应 Cue 账号下重试或粘贴 Token"
                        .to_string(),
                );
                Self::snapshot_from_locked(&locked)
            };
            self.emit_snapshot(app, &snap);
            return;
        };

        let res = if expired {
            Err("等待浏览器授权超过 10 分钟，请重新登录".to_string())
        } else {
            match self
                .resolve_cue_callback_token(&target_uuid, callback_url, expected_nonce.as_deref())
                .await
            {
                Ok(token) => {
                    self.apply_cue_token_and_verify(app, &target_uuid, &token)
                        .await
                }
                Err(err) => Err(err),
            }
        };
        // v11：授权回调已到达（无论成功失败），关闭内嵌的协议授权指纹浏览器窗口。
        crate::fp_browser::close_auth_window(&target_uuid);
        #[cfg(desktop)]
        platform::focus_main_window(app);

        if let Err(ref err_msg) = res {
            let key = AccountKey {
                provider_id: ProviderId::cue(),
                uuid: target_uuid.clone(),
            };
            let snap = {
                let mut locked = self.inner.lock().await;
                if locked.cue_browser_waiting_uuid.as_deref() == Some(target_uuid.as_str()) {
                    locked.cue_browser_waiting_uuid = None;
                }
                locked.account_page_errors.insert(key, err_msg.clone());
                locked.notice = Some(err_msg.clone());
                #[cfg(desktop)]
                Self::apply_desktop_layout_locked(app, &locked);
                Self::snapshot_from_locked(&locked)
            };
            self.emit_snapshot(app, &snap);
        }

        if let Some(w) = waiter {
            let _ = w.send(res);
        }
    }

    pub async fn cancel_cue_browser_waiting(
        self: &Arc<Self>,
        app: &AppHandle,
        raw_uuid: &str,
    ) -> Result<ManagerSnapshot, String> {
        let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
        crate::fp_browser::close_auth_window(&uuid);
        #[cfg(any(desktop, target_os = "android"))]
        {
            let mut state = self.cue_login_state.lock().unwrap();
            state.nonces.retain(|_, pending| pending.uuid != uuid);
        }
        let snap = {
            let mut locked = self.inner.lock().await;
            if locked.cue_browser_waiting_uuid.as_deref() == Some(uuid.as_str()) {
                locked.cue_browser_waiting_uuid = None;
            }
            locked.notice = None;
            #[cfg(desktop)]
            Self::apply_desktop_layout_locked(app, &locked);
            Self::snapshot_from_locked(&locked)
        };
        self.emit_snapshot(app, &snap);
        Ok(snap)
    }

    pub(super) async fn handle_hark_oauth_callback(
        self: &Arc<Self>,
        app: &AppHandle,
        payload: platform::HarkOAuthCallbackPayload,
    ) {
        let Some(nonce) = payload.nonce.as_deref() else {
            return;
        };
        let entry = self.hark_login_state.lock().unwrap().nonces.remove(nonce);
        let Some(PendingHarkLogin {
            uuid,
            verifier,
            region,
            expires_at,
            ..
        }) = entry
        else {
            return;
        };
        if expires_at <= std::time::Instant::now() {
            self.finish_hark_oauth_error(
                app,
                &uuid,
                "等待浏览器授权超过 10 分钟，请重新登录".to_string(),
            )
            .await;
            return;
        }

        if let Some(code) = payload
            .code
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let proxy_result = {
                let locked = self.inner.lock().await;
                locked
                    .store
                    .accounts
                    .iter()
                    .find(|a| a.provider_id.is_hark() && a.uuid == uuid)
                    .map(|acc| Self::resolve_account_effective_proxy(&locked.store, acc))
                    .transpose()
            };
            let proxy_url = match proxy_result {
                Ok(proxy) => proxy.flatten(),
                Err(err) => {
                    self.finish_hark_oauth_error(app, &uuid, err).await;
                    return;
                }
            };
            let region = region.as_deref().or(payload.region.as_deref());
            match crate::protocol_hark::redeem_hark_desktop_code(
                proxy_url.as_ref(),
                code,
                &verifier,
                region,
            )
            .await
            {
                Ok(cookies_json) => {
                    match self
                        .import_account_cookies(app, "hark", &uuid, &cookies_json)
                        .await
                    {
                        Ok(_) => {
                            crate::fp_browser::close_auth_window(&uuid);
                            let snap = {
                                let mut locked = self.inner.lock().await;
                                if locked.hark_browser_waiting_uuid.as_deref()
                                    == Some(uuid.as_str())
                                {
                                    locked.hark_browser_waiting_uuid = None;
                                }
                                #[cfg(desktop)]
                                {
                                    locked.notice = None;
                                    Self::apply_desktop_layout_locked(app, &locked);
                                }
                                #[cfg(mobile)]
                                {
                                    locked.notice =
                                        Some("Hark Google 登录成功，正在打开账号…".to_string());
                                }
                                Self::snapshot_from_locked(&locked)
                            };
                            self.emit_snapshot(app, &snap);
                            #[cfg(desktop)]
                            platform::focus_main_window(app);
                            #[cfg(mobile)]
                            {
                                let _ = self
                                    .switch_account_internal(
                                        app,
                                        AccountKey {
                                            provider_id: ProviderId::hark(),
                                            uuid,
                                        },
                                        false,
                                    )
                                    .await;
                            }
                        }
                        Err(err) => self.finish_hark_oauth_error(app, &uuid, err).await,
                    }
                }
                Err(err) => self.finish_hark_oauth_error(app, &uuid, err).await,
            }
            return;
        }

        if let Some(raw_cookie) = payload
            .cookie
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            match self
                .import_account_cookies(app, "hark", &uuid, raw_cookie)
                .await
            {
                Ok(_) => {
                    crate::fp_browser::close_auth_window(&uuid);
                    #[cfg(desktop)]
                    {
                        let snap = {
                            let mut locked = self.inner.lock().await;
                            if locked.hark_browser_waiting_uuid.as_deref() == Some(uuid.as_str()) {
                                locked.hark_browser_waiting_uuid = None;
                                Self::apply_desktop_layout_locked(app, &locked);
                            }
                            Self::snapshot_from_locked(&locked)
                        };
                        self.emit_snapshot(app, &snap);
                        platform::focus_main_window(app);
                    }
                    #[cfg(mobile)]
                    {
                        let snap = {
                            let mut locked = self.inner.lock().await;
                            if locked.hark_browser_waiting_uuid.as_deref() == Some(uuid.as_str()) {
                                locked.hark_browser_waiting_uuid = None;
                            }
                            locked.notice = Some("Hark Google 登录成功，正在打开账号…".to_string());
                            Self::snapshot_from_locked(&locked)
                        };
                        self.emit_snapshot(app, &snap);
                        let _ = self
                            .switch_account_internal(
                                app,
                                AccountKey {
                                    provider_id: ProviderId::hark(),
                                    uuid,
                                },
                                false,
                            )
                            .await;
                    }
                }
                Err(err) => self.finish_hark_oauth_error(app, &uuid, err).await,
            }
            return;
        }

        if let Some(err) = payload.error {
            self.finish_hark_oauth_error(app, &uuid, format!("Hark 授权失败: {err}"))
                .await;
        }
    }

    pub(super) async fn finish_hark_oauth_error(&self, app: &AppHandle, uuid: &str, msg: String) {
        crate::fp_browser::close_auth_window(uuid);
        let snap = {
            let mut locked = self.inner.lock().await;
            if locked.hark_browser_waiting_uuid.as_deref() == Some(uuid) {
                locked.hark_browser_waiting_uuid = None;
                #[cfg(desktop)]
                Self::apply_desktop_layout_locked(app, &locked);
            }
            locked.notice = Some(msg);
            Self::snapshot_from_locked(&locked)
        };
        self.emit_snapshot(app, &snap);
        #[cfg(desktop)]
        platform::focus_main_window(app);
    }

    #[cfg(desktop)]
    pub(super) async fn trigger_hark_browser_login_from_webview(
        self: &Arc<Self>,
        app: &AppHandle,
        uuid: &str,
        oauth_url: &str,
    ) {
        let provider = url::Url::parse(oauth_url)
            .ok()
            .and_then(|u| {
                u.query_pairs()
                    .find(|(k, _)| k == "provider")
                    .map(|(_, v)| v.to_string())
            })
            .unwrap_or_else(|| "google".to_string());

        let proxy_url = {
            let locked = self.inner.lock().await;
            locked
                .store
                .accounts
                .iter()
                .find(|a| a.provider_id.is_hark() && a.uuid == uuid)
                .and_then(|acc| {
                    Self::resolve_account_effective_proxy(&locked.store, acc)
                        .ok()
                        .flatten()
                })
        };

        let mgr_cb = Arc::clone(self);
        let app_cb = app.clone();
        let port = match platform::ensure_hark_callback_listener(move |payload| {
            let mgr = Arc::clone(&mgr_cb);
            let app_inner = app_cb.clone();
            async move {
                mgr.handle_hark_oauth_callback(&app_inner, payload).await;
            }
        })
        .await
        {
            Ok(p) => p,
            Err(err) => {
                let snap = {
                    let mut locked = self.inner.lock().await;
                    locked.notice = Some(err);
                    Self::snapshot_from_locked(&locked)
                };
                self.emit_snapshot(app, &snap);
                return;
            }
        };

        let started = match crate::protocol_hark::start_hark_desktop_oauth(
            proxy_url.as_ref(),
            &provider,
            Some(port),
        )
        .await
        {
            Ok(s) => s,
            Err(err) => {
                let snap = {
                    let mut locked = self.inner.lock().await;
                    if locked.hark_browser_waiting_uuid.as_deref() == Some(uuid) {
                        locked.hark_browser_waiting_uuid = None;
                        Self::apply_desktop_layout_locked(app, &locked);
                    }
                    locked.notice = Some(err);
                    Self::snapshot_from_locked(&locked)
                };
                self.emit_snapshot(app, &snap);
                return;
            }
        };

        let (nonce, browser_url) = self
            .hark_login_state
            .lock()
            .unwrap()
            .register(uuid, started);

        {
            let mut locked = self.inner.lock().await;
            locked.hark_browser_waiting_uuid = Some(uuid.to_string());
            locked.notice = None;
            Self::apply_desktop_layout_locked(app, &locked);
            let snap = Self::snapshot_from_locked(&locked);
            drop(locked);
            self.emit_snapshot(app, &snap);
        }

        let res = self
            .open_account_auth_browser(app, uuid, browser_url, None)
            .await;
        if let Err(err) = res {
            self.hark_login_state.lock().unwrap().nonces.remove(&nonce);
            self.finish_hark_oauth_error(app, uuid, err).await;
        }
    }

    pub async fn reopen_hark_browser_login(
        self: &Arc<Self>,
        app: &AppHandle,
        raw_uuid: &str,
    ) -> Result<ManagerSnapshot, String> {
        let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
        #[cfg(any(desktop, target_os = "android"))]
        let url = self
            .hark_login_state
            .lock()
            .unwrap()
            .browser_url(&uuid)
            .ok_or_else(|| "Hark 授权已失效，请返回登录页重试".to_string())?;
        #[cfg(desktop)]
        {
            self.open_account_auth_browser(app, &uuid, url, None)
                .await?;
        }
        #[cfg(target_os = "android")]
        platform::mobile::open_auth_tab(app, &url).await?;
        #[cfg(target_os = "ios")]
        {
            let proxy = {
                let locked = self.inner.lock().await;
                let account = locked
                    .store
                    .accounts
                    .iter()
                    .find(|account| account.provider_id.is_hark() && account.uuid == uuid)
                    .ok_or_else(|| "未找到对应的 Hark 账号".to_string())?;
                Self::resolve_account_effective_proxy(&locked.store, account)?
            };
            self.authenticate_hark_on_ios(app, &uuid, "google", proxy.as_ref())
                .await;
        }
        Ok(self.get_snapshot().await)
    }

    pub async fn cancel_hark_browser_waiting(
        &self,
        app: &AppHandle,
        raw_uuid: &str,
    ) -> Result<ManagerSnapshot, String> {
        let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
        crate::fp_browser::close_auth_window(&uuid);
        {
            let mut state = self.hark_login_state.lock().unwrap();
            state.nonces.retain(|_, pending| pending.uuid != uuid);
        }
        let snap = {
            let mut locked = self.inner.lock().await;
            if locked.hark_browser_waiting_uuid.as_deref() == Some(uuid.as_str()) {
                locked.hark_browser_waiting_uuid = None;
            }
            locked.notice = None;
            #[cfg(desktop)]
            Self::apply_desktop_layout_locked(app, &locked);
            Self::snapshot_from_locked(&locked)
        };
        self.emit_snapshot(app, &snap);
        Ok(snap)
    }

    #[cfg(desktop)]
    pub(super) async fn handle_external_google_oauth(
        self: &Arc<Self>,
        app: &AppHandle,
        key: AccountKey,
        view_instance_id: u64,
        oauth_url: String,
    ) {
        if key.provider_id.is_hark() {
            self.trigger_hark_browser_login_from_webview(app, &key.uuid, &oauth_url)
                .await;
        } else if key.provider_id.is_muse() {
            self.trigger_muse_external_google_oauth(app, key, view_instance_id, oauth_url)
                .await;
        } else {
            self.open_account_login_in_browser(app, &key, view_instance_id)
                .await;
        }
    }

    #[cfg(desktop)]
    pub(super) async fn trigger_muse_external_google_oauth(
        &self,
        app: &AppHandle,
        key: AccountKey,
        view_instance_id: u64,
        oauth_url: String,
    ) {
        let valid_https = Url::parse(&oauth_url)
            .map(|u| u.scheme() == "https")
            .unwrap_or(false);
        if !valid_https {
            self.open_account_login_in_browser(app, &key, view_instance_id)
                .await;
            return;
        }

        {
            let locked = self.inner.lock().await;
            let matches = locked
                .active_slot
                .as_ref()
                .map(|s| s.account_key == key && s.view_instance_id == view_instance_id)
                .unwrap_or(false);
            if !matches {
                return;
            }
        }

        let open_res = self
            .open_account_external_browser(&key.uuid, oauth_url.clone(), None)
            .await;

        let snap_opt = {
            let mut locked = self.inner.lock().await;
            let matches = locked
                .active_slot
                .as_ref()
                .map(|s| s.account_key == key && s.view_instance_id == view_instance_id)
                .unwrap_or(false);
            if !matches {
                None
            } else {
                locked.notice = Some(match open_res {
          Ok(()) => "已在系统浏览器打开 Google 授权页；完成授权后本页连接器状态会自动同步（如回调页提示登录，请在系统浏览器登录同一 Muse 账号）".to_string(),
          Err(err) => format!("拉起系统浏览器完成 Google 授权失败：{err}"),
        });
                Some(Self::snapshot_from_locked(&locked))
            }
        };

        if let Some(snap) = snap_opt {
            self.emit_snapshot(app, &snap);
        }
    }

    /// 在「按账号独立」的外部指纹浏览器中打开登录授权页（Cue、Hark、Muse、Dot、Gemini 等协议外部授权）：
    /// 传入当前账号自己的 uuid、资料目录（读取 `.fp_seed_override`）与绑定代理，
    /// 确保同一账号（如 Cue）每次点授权登录都恢复同一个指纹种子 + 同一个资料目录（account-<uuid>）
    /// + 同一个代理，且不会触碰电脑默认浏览器环境。
    #[cfg(desktop)]
    pub(super) async fn open_account_external_browser(
        &self,
        uuid: &str,
        url: String,
        profile_dir_override: Option<&std::path::Path>,
    ) -> Result<(), String> {
        let (profile_dir, proxy_url) = {
            let locked = self.inner.lock().await;
            let proxy = locked
                .store
                .accounts
                .iter()
                .find(|a| a.uuid == uuid)
                .and_then(|acc| {
                    Self::resolve_account_effective_proxy(&locked.store, acc)
                        .ok()
                        .flatten()
                });
            let dir = profile_dir_override
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| locked.app_data_dir.join("profiles").join(uuid));
            (dir, proxy)
        };
        let uuid_owned = uuid.to_string();
        tokio::task::spawn_blocking(move || {
            platform::open_external_browser_for_account(
                &url,
                &uuid_owned,
                Some(profile_dir.as_path()),
                proxy_url.as_ref(),
            )
        })
        .await
        .map_err(|e| format!("拉起指纹浏览器失败: {e}"))?
    }

    /// v11：在「内嵌贴靠」的按账号独立指纹浏览器中打开登录授权页（Cue / Hark / Dot / Gemini 等
    /// 协议账号外部授权）。Windows 上由 fp_browser::open_auth_window 用该账号的
    /// 独立资料目录 account-<uuid> + 指纹种子 + 代理拉起 `--app` 授权窗口并登记为
    /// `auth:<uuid>` 授权实例，前端授权等待页把它内嵌到「代理池 + FP #种子号 + 换新指纹 + 弹出大窗」
    /// 顶栏下方；未安装指纹内核时回退到 v10 的独立外部窗口/系统浏览器路径。
    #[cfg(desktop)]
    pub(super) async fn open_account_auth_browser(
        &self,
        app: &AppHandle,
        uuid: &str,
        url: String,
        profile_dir_override: Option<&std::path::Path>,
    ) -> Result<(), String> {
        #[cfg(windows)]
        {
            let (profile_dir, proxy_url, provider_id, timezone, launch_lang) = {
                let locked = self.inner.lock().await;
                let account = locked.store.accounts.iter().find(|a| a.uuid == uuid);
                let proxy = account.and_then(|acc| {
                    Self::resolve_account_effective_proxy(&locked.store, acc)
                        .ok()
                        .flatten()
                });
                let dir = profile_dir_override
                    .map(|p| p.to_path_buf())
                    .unwrap_or_else(|| locked.app_data_dir.join("profiles").join(uuid));
                let provider_id = account.map(|a| a.provider_id.as_str().to_string());
                let timezone = account.and_then(|a| a.timezone.clone());
                let launch_lang = account.and_then(|a| a.launch_lang.clone());
                (dir, proxy, provider_id, timezone, launch_lang)
            };
            let app_owned = app.clone();
            let uuid_owned = uuid.to_string();
            let url_owned = url.clone();
            let opened = tokio::task::spawn_blocking(move || {
                crate::fp_browser::open_auth_window(
                    &app_owned,
                    &uuid_owned,
                    &url_owned,
                    Some(profile_dir.as_path()),
                    proxy_url.as_ref(),
                    provider_id.as_deref(),
                    timezone.as_deref(),
                    launch_lang.as_deref(),
                )
            })
            .await
            .map_err(|e| format!("拉起授权指纹浏览器失败: {e}"))?;
            match opened {
                Ok(true) => return Ok(()),
                Ok(false) => {}
                Err(err) => return Err(err),
            }
        }
        #[cfg(not(windows))]
        let _ = app;
        self.open_account_external_browser(uuid, url, profile_dir_override)
            .await
    }

    pub async fn start_cue_browser_login(
        self: &Arc<Self>,
        app: &AppHandle,
        raw_uuid: &str,
    ) -> Result<ManagerSnapshot, String> {
        // v35.2（I2）：iOS 纯协议纵深加固——内部 helper 自身也拒绝任何网页登录流程（不只靠主 IPC 双锁）。
        if cfg!(target_os = "ios") {
            let _ = (self, app, raw_uuid);
            return Err(crate::platform::IOS_PROTOCOL_ONLY_MESSAGE.to_string());
        }
        let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
        {
            let locked = self.inner.lock().await;
            if !locked
                .store
                .accounts
                .iter()
                .any(|a| a.provider_id.is_cue() && a.uuid == uuid)
            {
                return Err("未找到对应的 Cue 账号".to_string());
            }
        }

        let nonce = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());

        #[cfg(any(target_os = "macos", windows, target_os = "ios", target_os = "android"))]
        let auth_url = {
            let scheme = if cfg!(desktop) { "cuedev" } else { "cue" };
            format!(
        "https://cue.im/login?from=desktop&type=signIn&desktopAgents=1&nonce={nonce}&redirectUrl=https%3A%2F%2Fcue.im%2Flogin-success%3FdesktopAgents%3D1%26agentsScheme%3D{scheme}%26nonce%3D{nonce}"
      )
        };

        #[cfg(target_os = "ios")]
        {
            let callback_url =
                platform::mobile::authenticate_web_session(app, &auth_url, "cue", false).await?;
            let token = self
                .resolve_cue_callback_token(&uuid, &callback_url, Some(&nonce))
                .await?;
            return self.apply_cue_token_and_verify(app, &uuid, &token).await;
        }

        #[cfg(any(target_os = "macos", windows, target_os = "android"))]
        {
            #[cfg(desktop)]
            self.ensure_cue_listener(app).await?;
            let (waiter, receiver) = tokio::sync::oneshot::channel();
            {
                let mut state = self.cue_login_state.lock().unwrap();
                let now = std::time::Instant::now();
                state
                    .nonces
                    .retain(|_, pending| pending.expires_at > now && pending.uuid != uuid);
                state.nonces.insert(
                    nonce.clone(),
                    PendingCueLogin {
                        uuid: uuid.clone(),
                        expires_at: now + BROWSER_LOGIN_TIMEOUT,
                        waiter,
                    },
                );
            }
            #[cfg(desktop)]
            let open_res: Result<(), String> = self
                .open_account_auth_browser(app, &uuid, auth_url.clone(), None)
                .await;
            #[cfg(target_os = "android")]
            let open_res = platform::mobile::open_auth_tab(app, &auth_url).await;
            if let Err(err) = open_res {
                self.cue_login_state.lock().unwrap().nonces.remove(&nonce);
                return Err(err);
            }
            let snap = {
                let mut locked = self.inner.lock().await;
                locked.cue_browser_waiting_uuid = Some(uuid.clone());
                locked.notice = None;
                #[cfg(desktop)]
                Self::apply_desktop_layout_locked(app, &locked);
                Self::snapshot_from_locked(&locked)
            };
            self.emit_snapshot(app, &snap);

            let mgr_bg = Arc::clone(self);
            let app_bg = app.clone();
            let uuid_bg = uuid.clone();
            let nonce_bg = nonce.clone();
            tauri::async_runtime::spawn(async move {
                let timed_out = matches!(
                    tokio::time::timeout(BROWSER_LOGIN_TIMEOUT, receiver).await,
                    Err(_)
                );
                mgr_bg
                    .cue_login_state
                    .lock()
                    .unwrap()
                    .nonces
                    .remove(&nonce_bg);
                if timed_out {
                    let snap = {
                        let mut locked = mgr_bg.inner.lock().await;
                        if locked.cue_browser_waiting_uuid.as_deref() == Some(uuid_bg.as_str()) {
                            locked.cue_browser_waiting_uuid = None;
                            locked.notice =
                                Some("等待浏览器授权超过 10 分钟，请重新登录".to_string());
                            #[cfg(desktop)]
                            Self::apply_desktop_layout_locked(&app_bg, &locked);
                            Some(Self::snapshot_from_locked(&locked))
                        } else {
                            None
                        }
                    };
                    crate::fp_browser::close_auth_window(&uuid_bg);
                    if let Some(snap) = snap {
                        mgr_bg.emit_snapshot(&app_bg, &snap);
                    }
                }
            });
            return Ok(snap);
        }

        #[cfg(not(any(target_os = "macos", windows, target_os = "ios", target_os = "android")))]
        {
            let _ = (app, nonce);
            Err("当前平台请点击「打开系统浏览器登录」，登录后粘贴 Token 或 Cookie".to_string())
        }
    }

    pub async fn import_cue_token_or_cookies(
        self: &Arc<Self>,
        app: &AppHandle,
        raw_uuid: &str,
        raw_input: &str,
    ) -> Result<ManagerSnapshot, String> {
        let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
        let trimmed = raw_input.trim();
        if trimmed.starts_with("cue://") || trimmed.starts_with("cuedev://") {
            let tok = self
                .resolve_cue_callback_token(&uuid, trimmed, None)
                .await?;
            return self.apply_cue_token_and_verify(app, &uuid, &tok).await;
        }
        if let Some(cred) = crate::protocol_cue::extract_cue_credential_from_input(raw_input) {
            let tok = match cred {
                crate::protocol_cue::CueCallbackCredential::SessionToken(tok) => tok,
                crate::protocol_cue::CueCallbackCredential::LoginCode(code) => {
                    let proxy_url = {
                        let locked = self.inner.lock().await;
                        locked
                            .store
                            .accounts
                            .iter()
                            .find(|a| a.provider_id.is_cue() && a.uuid == uuid)
                            .map(|acc| Self::resolve_account_effective_proxy(&locked.store, acc))
                            .transpose()?
                            .flatten()
                    };
                    crate::protocol_cue::exchange_login_code_for_token(proxy_url.as_ref(), &code)
                        .await?
                }
            };
            return self.apply_cue_token_and_verify(app, &uuid, &tok).await;
        }
        if raw_input
            .trim()
            .to_ascii_lowercase()
            .contains("cue.im/login-success")
        {
            return Err("该 login-success 链接本身不包含授权 token 或 login_code，请在页面点「打开 Cue」回传，或粘贴包含 token=/login_code= 的回调地址 / Cookie 中的 cue_session_id".to_string());
        }

        let key = AccountKey {
            provider_id: ProviderId::cue(),
            uuid: uuid.clone(),
        };
        let spec =
            resolve_provider(&ProviderId::cue()).ok_or_else(|| "未找到 Cue 配置".to_string())?;
        let specs = platform::parse_imported_cookies(
            raw_input,
            "cue.im",
            &spec.allowed_hosts,
            (now_ms() / 1000) as i64,
        )?;
        let token = specs
            .iter()
            .find(|c| {
                c.name.eq_ignore_ascii_case("cue_session_id")
                    || c.name.eq_ignore_ascii_case("session_id")
            })
            .map(|c| c.value.clone())
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| "未在导入内容中找到 Cue 的 cue_session_id / session_id".to_string())?;

        let _ = key;
        self.import_account_cookies(app, "cue", &uuid, raw_input)
            .await?;
        self.apply_cue_token_and_verify(app, &uuid, &token).await
    }

    pub(crate) fn stop_cue_realtime_listener(&self, uuid: &str) -> bool {
        if let Ok(mut map) = self.cue_listeners.lock() {
            if let Some(tx) = map.remove(uuid) {
                let _ = tx.send(true);
                return true;
            }
        }
        false
    }

    pub(crate) async fn acquire_cue_ws_turn(
        &self,
        raw_uuid: &str,
    ) -> tokio::sync::OwnedMutexGuard<()> {
        let base_uuid = base_account_key(&AccountKey {
            provider_id: ProviderId::cue(),
            uuid: raw_uuid.to_string(),
        })
        .uuid;
        let arc = {
            let mut locks = self.cue_account_turn_locks.lock().unwrap();
            Arc::clone(
                locks
                    .entry(base_uuid.clone())
                    .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
            )
        };
        let guard = arc.lock_owned().await;
        let stopped_listener = self.stop_cue_realtime_listener(&base_uuid);
        let stopped_watcher = self.cancel_group_cue_watcher_for_account(&base_uuid);
        if stopped_listener || stopped_watcher {
            tokio::time::sleep(std::time::Duration::from_millis(220)).await;
        }
        guard
    }

    /// v31.8：确保一批 Agent id 的显示名都在动态缓存里；遇到未知 id 时自动调用一次 ListAgentsV2 刷新。
    pub(super) async fn ensure_cue_agent_names_known(
        self: &Arc<Self>,
        app: &AppHandle,
        uuid: &str,
        cookie_header: Option<&str>,
        proxy_url: Option<&url::Url>,
        agent_ids: &HashSet<String>,
    ) {
        if agent_ids.is_empty() {
            return;
        }
        // 先把账号本地已存的 Cue Agent 列表写进缓存（离线也能显示人名）。
        {
            let locked = self.inner.lock().await;
            if let Some(acc) = locked
                .store
                .accounts
                .iter()
                .find(|a| a.provider_id.is_cue() && a.uuid == uuid)
            {
                crate::protocol_cue::cache_cue_agent_names(&acc.cue_agents);
            }
        }
        let unknown = agent_ids
            .iter()
            .any(|id| crate::protocol_cue::cached_cue_agent_name(id).is_none());
        if !unknown {
            return;
        }
        let Some(cookie) = cookie_header.filter(|c| !c.trim().is_empty()) else {
            return;
        };
        if crate::protocol_cue::extract_cue_token(cookie).is_none() {
            return;
        }
        match crate::protocol_cue::list_cue_agents(proxy_url, cookie).await {
            crate::protocol_client::ProtocolOutcome::Ok(remote) => {
                crate::protocol_cue::cache_cue_agent_names(&remote);
                self.apply_remote_cue_agents(app, uuid, remote).await;
            }
            _ => {}
        }
    }

    pub(super) async fn merge_cue_remote_messages(
        self: &Arc<Self>,
        app: &AppHandle,
        uuid: &str,
        cookie_header: Option<&str>,
        proxy_url: Option<&url::Url>,
        thread_url: Option<String>,
        remote_msgs: Vec<crate::protocol_cue::CueRemoteMessage>,
        latest_event_id: Option<String>,
        only_assistant_push: bool,
    ) {
        // v31.8：先补全这批消息的 Agent 发送者名（未知 id 自动刷新 ListAgentsV2）。
        let mut remote_msgs = remote_msgs;
        // V1.1.16（第 11 项）：清空水位线 —— 历史同步 / 实时推送回补合并时，跳过 created_ms <= cleared_at_ms 的旧消息，
        // 清空前的记录绝不再被自动合并回来（不动远端数据）。
        let cleared_cutoff_ms = {
            let locked = self.inner.lock().await;
            crate::cache_guard::cleared_at_ms(
                &locked.app_data_dir,
                &crate::cache_guard::direct_watermark_key("cue", uuid),
            )
        };
        if cleared_cutoff_ms > 0 {
            remote_msgs.retain(|m| m.created_at_ms == 0 || m.created_at_ms > cleared_cutoff_ms);
        }
        // v35.2（P2）：同一帧 / 同一批收到的多条回复按 created_at_ms 稳定排序后再合并下发，
        // 不再让消息 ID 字典序决定展示顺序（实时推送与历史同步共用）。
        remote_msgs.sort_by_key(|m| m.created_at_ms);
        let need_ids: HashSet<String> = remote_msgs
            .iter()
            .filter(|m| m.role == "assistant" && m.sender_name.is_none())
            .filter_map(|m| m.sender_agent_id.clone())
            .collect();
        if !need_ids.is_empty() {
            self.ensure_cue_agent_names_known(app, uuid, cookie_header, proxy_url, &need_ids)
                .await;
            for m in remote_msgs.iter_mut() {
                if m.role == "assistant" && m.sender_name.is_none() {
                    if let Some(id) = m.sender_agent_id.as_deref() {
                        m.sender_name = crate::protocol_cue::cached_cue_agent_name(id);
                    }
                }
            }
        }
        // v31.12：绝不把原始短 hex id 当发送者名字。
        for m in remote_msgs.iter_mut() {
            if m.role == "assistant"
                && m.sender_name
                    .as_deref()
                    .is_some_and(crate::protocol_cue::looks_like_raw_cue_id)
            {
                m.sender_name = m
                    .sender_agent_id
                    .as_deref()
                    .and_then(crate::protocol_cue::cached_cue_agent_name);
            }
        }
        let mut prepared = Vec::with_capacity(remote_msgs.len());
        for m in remote_msgs {
            let media = if !m.attachments.is_empty() {
                crate::protocol_cue::convert_attachments_to_media(
                    proxy_url,
                    cookie_header.unwrap_or_default(),
                    &m.content,
                    m.attachments.clone(),
                )
                .await
            } else {
                crate::protocol_client::extract_markdown_media(&m.content)
            };
            prepared.push((m, media));
        }

        let key = AccountKey {
            provider_id: ProviderId::cue(),
            uuid: uuid.to_string(),
        };
        let (snap_opt, notify_msg, desktop_action_target, acc_tz) = {
            let mut locked = self.inner.lock().await;
            let Some(acc) = locked
                .store
                .accounts
                .iter()
                .find(|a| a.provider_id == key.provider_id && a.uuid == key.uuid)
            else {
                return;
            };
            if acc.auth_state != AuthState::Authenticated {
                return;
            }
            if Self::is_active_cue_role_custom(acc) {
                return;
            }
            let alias = acc.alias.clone();
            let acc_tz = acc.timezone.clone();
            let cue_agents_snapshot = acc.cue_agents.clone();
            let active_agent_uid_snapshot = acc.active_cue_agent_uid.clone();

            let has_inflight = self
                .direct_inflight_cancels
                .lock()
                .map(|m| m.keys().any(|(p, u, _)| p.is_cue() && u == uuid))
                .unwrap_or(false);

            let pos = locked.store.cue_direct_chats.iter().position(|c| {
                c.provider_id.as_ref().unwrap_or(&ProviderId::cue()) == &key.provider_id
                    && c.account_uuid == uuid
            });
            let pos = match pos {
                Some(p) => p,
                None => {
                    if prepared.is_empty() && thread_url.is_none() && latest_event_id.is_none() {
                        return;
                    }
                    locked.store.cue_direct_chats.push(CueDirectChatRecord {
                        provider_id: None,
                        account_uuid: uuid.to_string(),
                        thread_url: None,
                        last_remote_event_id: None,
                        active_topic_id: None,
                        active_topic_title: None,
                        archived_topics: Vec::new(),
                        messages: Vec::new(),
                    });
                    locked.store.cue_direct_chats.len() - 1
                }
            };

            // v31.14：按远端 session（thread_url）精准路由到所属话题（当前话题或归档话题），
            // 绝不把别的会话历史混进当前激活话题（群聊 ↔ 1v1 ↔ 另一个 1v1 双向隔离）。
            let slot: Option<(bool, Option<usize>)> = {
                let chat = &locked.store.cue_direct_chats[pos];
                let target_session = thread_url
                    .as_deref()
                    .and_then(crate::protocol_cue::extract_session_uid_from_url);
                let active_session = chat
                    .thread_url
                    .as_deref()
                    .and_then(crate::protocol_cue::extract_session_uid_from_url);
                if target_session.is_none() {
                    Some((true, None))
                } else if active_session.is_some() && active_session == target_session {
                    Some((true, None))
                } else if let Some(ti) = chat.archived_topics.iter().position(|t| {
                    t.thread_url
                        .as_deref()
                        .and_then(crate::protocol_cue::extract_session_uid_from_url)
                        == target_session
                }) {
                    Some((false, Some(ti)))
                } else if active_session.is_none() {
                    let active_prof = active_agent_uid_snapshot
                        .as_deref()
                        .and_then(|aid| cue_agents_snapshot.iter().find(|p| p.agent_uid == aid))
                        .or_else(|| cue_agents_snapshot.iter().find(|p| !p.is_channel))
                        .or_else(|| cue_agents_snapshot.first());
                    match active_prof {
                        Some(p) if p.is_channel => {
                            let sid = p.session_uid.trim();
                            if !sid.is_empty() && Some(sid) == target_session.as_deref() {
                                Some((true, None))
                            } else {
                                None
                            }
                        }
                        Some(p) => {
                            let sid = p.session_uid.trim();
                            if sid.is_empty() || Some(sid) == target_session.as_deref() {
                                Some((true, None))
                            } else {
                                None
                            }
                        }
                        None => Some((true, None)),
                    }
                } else {
                    None
                }
            };
            let Some(slot) = slot else {
                // 这批消息属于其他/未知会话（例如切换标签前发出的旧请求晚到），直接丢弃，绝不写入当前话题。
                return;
            };
            let owner_topic_id: Option<String> = {
                let chat = &locked.store.cue_direct_chats[pos];
                if slot.0 {
                    chat.active_topic_id.clone()
                } else {
                    slot.1
                        .and_then(|i| chat.archived_topics.get(i))
                        .map(|t| t.id.clone())
                }
            };
            let owner_profile_name: Option<String> = owner_topic_id
                .as_deref()
                .and_then(|tid| tid.strip_prefix("cue-agent-"))
                .and_then(|uid| cue_agents_snapshot.iter().find(|p| p.agent_uid == uid))
                .map(|p| p.name.clone())
                .filter(|s| !s.trim().is_empty() && !crate::protocol_cue::looks_like_raw_cue_id(s));
            let other_topic_remote_ids: HashSet<String> = {
                let chat = &locked.store.cue_direct_chats[pos];
                let mut ids = HashSet::new();
                if !slot.0 {
                    for m in &chat.messages {
                        if let Some(rid) = m.remote_id.clone() {
                            ids.insert(rid);
                        }
                    }
                }
                for (i, t) in chat.archived_topics.iter().enumerate() {
                    if !slot.0 && Some(i) == slot.1 {
                        continue;
                    }
                    for m in &t.messages {
                        if let Some(rid) = m.remote_id.clone() {
                            ids.insert(rid);
                        }
                    }
                }
                ids
            };

            let mut dirty = false;
            let mut notify_msg: Option<(String, String)> = None;
            let mut desktop_action_target: Option<(String, String)> = None;
            let chat = &mut locked.store.cue_direct_chats[pos];
            let CueDirectChatRecord {
                thread_url: active_thread_url,
                last_remote_event_id: active_last_event,
                messages: active_messages,
                archived_topics,
                ..
            } = chat;
            let (msgs, owner_thread, owner_last): (
                &mut Vec<GroupChatMessage>,
                &mut Option<String>,
                &mut Option<String>,
            ) = if slot.0 {
                (active_messages, active_thread_url, active_last_event)
            } else {
                let t = &mut archived_topics[slot.1.unwrap()];
                (
                    &mut t.messages,
                    &mut t.thread_url,
                    &mut t.last_remote_event_id,
                )
            };
            if let Some(tu) = thread_url.filter(|s| !s.trim().is_empty()) {
                if owner_thread.as_deref() != Some(tu.as_str()) {
                    *owner_thread = Some(tu);
                    dirty = true;
                }
            }
            if !has_inflight {
                if let Some(eid) = latest_event_id.filter(|s| !s.trim().is_empty()) {
                    if owner_last.as_deref() != Some(eid.as_str()) {
                        *owner_last = Some(eid);
                        dirty = true;
                    }
                }
            }
            let fallback_assistant_name =
                owner_profile_name.clone().unwrap_or_else(|| alias.clone());

            if !has_inflight && !prepared.is_empty() {
                let local_empty = msgs.is_empty();
                let min_local_ts = msgs
                    .iter()
                    .map(|m| m.created_at_ms)
                    .filter(|t| *t > 0)
                    .min();
                let total = prepared.len();
                let start_idx = if local_empty && total > 30 {
                    total - 30
                } else {
                    0
                };
                // v31.16：Cue 远端 ev_ts 与本机时钟可能存在几秒到几分钟的偏差。
                // 历史同步时，先用「已匹配上的本地消息 ↔ 远端消息」估算时钟偏移中位数，
                // 把远端时间换算到本地时间轴后再顺序插入；实时推送（only_assistant_push）不走偏移校正，直接追加到对话末尾。
                let history_offset_ms: i64 = if only_assistant_push || msgs.is_empty() {
                    0
                } else {
                    // v39.7.5：时钟偏移估算优先只拿 user 消息的匹配对：
                    // user 消息的本地时间就是真实发送时间；而 assistant 本地时间多是「发送占位时刻」，
                    // 比真实回复时间早一个生成时长，拿它算偏移会系统性偏负，把后续回复换算到提问之前。
                    let mut offsets: Vec<i64> = Vec::new();
                    let mut assistant_offsets: Vec<i64> = Vec::new();
                    for (m, _) in prepared.iter().skip(start_idx) {
                        if m.created_at_ms == 0 {
                            continue;
                        }
                        let remote_ts = m.created_at_ms as i64;
                        let clean = m.content.trim();
                        let matched_ts = msgs
                            .iter()
                            .find(|lm| lm.remote_id.as_deref() == Some(m.id.as_str()))
                            .map(|lm| lm.created_at_ms)
                            .or_else(|| {
                                if clean.is_empty() {
                                    return None;
                                }
                                msgs.iter()
                                    .find(|lm| {
                                        let lt = lm.content.trim();
                                        lm.role == m.role
                                            && lm.created_at_ms.abs_diff(m.created_at_ms) <= 180_000
                                            && !lt.is_empty()
                                            && (lt == clean
                                                || (lt.len() >= 12
                                                    && (clean.starts_with(lt)
                                                        || lt.starts_with(clean))))
                                    })
                                    .map(|lm| lm.created_at_ms)
                            });
                        if let Some(local_ts) = matched_ts {
                            let offset = local_ts as i64 - remote_ts;
                            if offset.abs() <= 86_400_000 {
                                if m.role == "user" {
                                    offsets.push(offset);
                                } else {
                                    assistant_offsets.push(offset);
                                }
                            }
                        }
                    }
                    if offsets.is_empty() {
                        offsets = assistant_offsets;
                    }
                    if offsets.is_empty() {
                        0
                    } else {
                        offsets.sort_unstable();
                        offsets[offsets.len() / 2]
                    }
                };
                let mut skip_custom_role_reply = false;

                for (m, media) in prepared.into_iter().skip(start_idx) {
                    let clean_text = m.content.trim().to_string();
                    if m.role == "user" {
                        let is_custom_tag = clean_text.starts_with("[角色设定]")
                            || clean_text.starts_with("[角色设定：")
                            || other_topic_remote_ids.contains(&m.id);
                        skip_custom_role_reply = is_custom_tag;
                        if is_custom_tag {
                            continue;
                        }
                    } else if m.role == "assistant"
                        && (other_topic_remote_ids.contains(&m.id) || skip_custom_role_reply)
                    {
                        continue;
                    }
                    if only_assistant_push && m.role != "assistant" {
                        continue;
                    }
                    if clean_text.is_empty() && media.is_empty() {
                        continue;
                    }
                    // v31.16：历史同步把远端 ev_ts 换算到本地时间轴（实时推送不做偏移，只保持单调递增）。
                    let m_cmp_ts: u64 = if m.created_at_ms == 0 {
                        0
                    } else if only_assistant_push {
                        m.created_at_ms
                    } else {
                        (m.created_at_ms as i64 + history_offset_ms).max(0) as u64
                    };

                    if let Some(existing) = msgs
                        .iter_mut()
                        .find(|lm| lm.remote_id.as_deref() == Some(m.id.as_str()))
                    {
                        // v31.5（需求 10）：群聊多成员发言时，若远端事件带发送成员名则同步到本地气泡 sender_name。
                        if m.role == "assistant" {
                            if let Some(name) = m
                                .sender_name
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                            {
                                if existing.sender_name != name {
                                    existing.sender_name = name.to_string();
                                    dirty = true;
                                }
                            }
                        }
                        if existing.status == GroupReplyStatus::Done
                            && !clean_text.is_empty()
                            && clean_text != existing.content.trim()
                            && clean_text.len() >= existing.content.trim().len()
                        {
                            existing.content = clean_text.clone();
                            if !media.is_empty() {
                                existing.media = media;
                            }
                            if only_assistant_push
                                && m.role == "assistant"
                                && !crate::desktop_tools::parse_desktop_action_blocks(
                                    &existing.content,
                                )
                                .is_empty()
                            {
                                desktop_action_target =
                                    Some((existing.id.clone(), existing.content.clone()));
                            }
                            dirty = true;
                        }
                        continue;
                    }

                    if let Some(min_ts) = min_local_ts {
                        if m_cmp_ts > 0 && m_cmp_ts.saturating_add(60_000) < min_ts {
                            continue;
                        }
                    }

                    let matched_local = msgs.iter_mut().find(|lm| {
                        if lm.role != m.role {
                            return false;
                        }
                        // v31.12：assistant 气泡即使已有 remote_id（流式阶段用的是 messageEventId，历史/推送可能用事件 id），
                        // 内容相同且时间接近时也视为同一条，避免重复气泡。user 消息仍只匹配尚无 remote_id 的本地发言。
                        if lm.remote_id.is_some()
                            && (m.role != "assistant"
                                || lm.remote_id.as_deref() == Some(m.id.as_str()))
                        {
                            return false;
                        }
                        if m_cmp_ts > 0 && lm.created_at_ms.abs_diff(m_cmp_ts) > 180_000 {
                            return false;
                        }
                        let lt = lm.content.trim();
                        if lt.is_empty() {
                            return false;
                        }
                        lt == clean_text
                            || (lt.len() >= 12
                                && (clean_text.starts_with(lt) || lt.starts_with(&clean_text)))
                    });
                    if let Some(lm) = matched_local {
                        lm.remote_id = Some(m.id);
                        if m.role == "assistant" {
                            if let Some(name) = m
                                .sender_name
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                            {
                                if lm.sender_name != name {
                                    lm.sender_name = name.to_string();
                                }
                            }
                        }
                        if lm.status == GroupReplyStatus::Done
                            && clean_text.len() > lm.content.trim().len()
                        {
                            lm.content = clean_text;
                        }
                        if !media.is_empty() && lm.media.is_empty() {
                            lm.media = media;
                        }
                        dirty = true;
                        continue;
                    }

                    if m.role == "assistant" {
                        if let Some(err_idx) = msgs.iter().rposition(|lm| {
                            lm.role == "assistant"
                                && lm.remote_id.is_none()
                                && lm.status == GroupReplyStatus::Error
                        }) {
                            let prev_user_ts = msgs[..err_idx]
                                .iter()
                                .rev()
                                .find(|u| u.role == "user")
                                .map(|u| u.created_at_ms)
                                .unwrap_or(0);
                            if m_cmp_ts == 0 || m_cmp_ts.saturating_add(5_000) >= prev_user_ts {
                                let preview = Self::format_notification_preview(
                                    &clean_text,
                                    !media.is_empty(),
                                    self.ui_english.load(Ordering::Relaxed),
                                );
                                if !clean_text.is_empty() || !media.is_empty() {
                                    notify_msg = Some((format!("Cue · {alias}"), preview));
                                }
                                let target = &mut msgs[err_idx];
                                target.status = GroupReplyStatus::Done;
                                target.content = clean_text;
                                target.error = None;
                                target.stage_label = None;
                                target.media = media;
                                target.remote_id = Some(m.id);
                                if let Some(name) = m
                                    .sender_name
                                    .as_deref()
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                {
                                    target.sender_name = name.to_string();
                                }
                                dirty = true;
                                continue;
                            }
                        }
                    }

                    if only_assistant_push
                        && m.role == "assistant"
                        && (!clean_text.is_empty() || !media.is_empty())
                    {
                        let preview = Self::format_notification_preview(
                            &clean_text,
                            !media.is_empty(),
                            self.ui_english.load(Ordering::Relaxed),
                        );
                        notify_msg = Some((format!("Cue · {alias}"), preview));
                    }

                    // v31.16：实时推送 / 本轮回复直接追加到对话末尾并保证时间单调递增（绝不再倒插到更早消息上面）；
                    // 历史同步按校正偏移落位，按顺序插入到已有消息之间，绝不重排现有对话。
                    let raw_ts = if m.created_at_ms > 0 {
                        m.created_at_ms
                    } else {
                        now_ms()
                    };
                    let mut created_at_ms = if only_assistant_push {
                        let last_ts = msgs.iter().map(|lm| lm.created_at_ms).max().unwrap_or(0);
                        raw_ts.max(last_ts.saturating_add(1))
                    } else if msgs.is_empty() {
                        raw_ts
                    } else {
                        (raw_ts as i64 + history_offset_ms).max(0) as u64
                    };
                    // V1.1.18（B4）：确保每条消息生成唯一 id —— 空远端 id 用 uuid 兑底，
                    // 同 id 已被占用（不同远端事件撞名）时加短 uuid 后缀，绝不产生重复消息 id。
                    let remote_key = m.id.trim().to_string();
                    let local_msg_id = if remote_key.is_empty() {
                        format!("cue-ev-{}", uuid::Uuid::new_v4().hyphenated())
                    } else {
                        let base = format!("cue-{remote_key}");
                        if msgs.iter().any(|lm| lm.id == base) {
                            format!(
                                "cue-{remote_key}-{}",
                                &uuid::Uuid::new_v4().simple().to_string()[..8]
                            )
                        } else {
                            base
                        }
                    };
                    if only_assistant_push
                        && m.role == "assistant"
                        && !crate::desktop_tools::parse_desktop_action_blocks(&clean_text)
                            .is_empty()
                    {
                        desktop_action_target = Some((local_msg_id.clone(), clean_text.clone()));
                    }
                    let new_msg = GroupChatMessage {
                        id: local_msg_id,
                        role: m.role.clone(),
                        sender: if m.role == "assistant" {
                            Some(key.clone())
                        } else {
                            None
                        },
                        sender_name: if m.role == "assistant" {
                            m.sender_name
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_string)
                                .unwrap_or_else(|| fallback_assistant_name.clone())
                        } else {
                            "我".to_string()
                        },
                        content: clean_text,
                        created_at_ms,
                        status: GroupReplyStatus::Done,
                        targets: if m.role == "user" {
                            vec![key.clone()]
                        } else {
                            Vec::new()
                        },
                        error: None,
                        stage_label: None,
                        hop_depth: 0,
                        auto_routed_channel: None,
                        media,
                        pending_approval: None,
                        remote_id: if remote_key.is_empty() {
                            None
                        } else {
                            Some(m.id.clone())
                        },
                        note_actions: Vec::new(),
                        reply_to_id: None,
                        task: None,
                    };
                    if only_assistant_push {
                        msgs.push(new_msg);
                    } else {
                        // v39.7.5：因果顺序保护——历史同步的 assistant 回复不得落到本地最后一条用户提问之前/之上：
                        // 时间戳至少 = 该提问时间+1，插入位也至少在该提问之后（修“对方回复跑到提问上方 / 时间错乱”）。
                        if m.role == "assistant" {
                            if let Some(ui) = msgs.iter().rposition(|lm| lm.role == "user") {
                                let floor = msgs[ui].created_at_ms.saturating_add(1);
                                if created_at_ms < floor {
                                    created_at_ms = floor;
                                }
                            }
                        }
                        let mut insert_pos = msgs
                            .iter()
                            .position(|lm| lm.created_at_ms > created_at_ms)
                            .unwrap_or(msgs.len());
                        if m.role == "assistant" {
                            if let Some(ui) = msgs.iter().rposition(|lm| lm.role == "user") {
                                insert_pos = insert_pos.max(ui + 1);
                            }
                        }
                        let mut new_msg = new_msg;
                        new_msg.created_at_ms = created_at_ms;
                        msgs.insert(insert_pos, new_msg);
                    }
                    dirty = true;
                }

                if Self::reconcile_cue_messages(msgs) {
                    dirty = true;
                }
                // v31.16：不再整段 msgs.sort_by_key(created_at_ms) 重排——新消息已在上面按
                // 「实时追加 / 历史偏移校正后顺序插入」落位，已有对话的相对顺序保持不变。
            }

            if !dirty {
                return;
            }
            if locked.persist().is_err() {
                return;
            }
            self.mark_store_dirty();
            (
                Some(Self::snapshot_from_locked(&locked)),
                notify_msg,
                desktop_action_target,
                acc_tz,
            )
        };

        if let Some(snap) = snap_opt {
            self.emit_snapshot(app, &snap);
            if let Some((title, body)) = notify_msg {
                self.notify_ai_reply(
                    app,
                    "direct",
                    title,
                    body,
                    Some("cue".to_string()),
                    Some(uuid.to_string()),
                    None,
                )
                .await;
            }
            if let Some((mid, raw_reply)) = desktop_action_target {
                let mgr_act = Arc::clone(self);
                let app_act = app.clone();
                let key_act = key.clone();
                let proxy_act = proxy_url.cloned();
                tauri::async_runtime::spawn(async move {
                    mgr_act
                        .handle_direct_reply_desktop_actions(
                            &app_act, &key_act, &proxy_act, &acc_tz, "", &mid, &raw_reply,
                        )
                        .await;
                });
            }
        }
    }

    /// V1.1.22（第 8 项）：Cue 单聊「严格绑定」的 thread_url —— 只认当前激活 Cue Agent profile 自己的 session_uid
    /// （Cue 群聊频道必须是该频道自己的 session；自定义角色 / 首次未同步时只认已有绑定里的明确 session）。
    /// 拿不到明确 session 时返回 None —— 调用方直接跳过/报错，绝不走 ListAgentsV2 兜底猜会话（防单聊 ↔ 群聊串台）。
    pub(super) fn strict_cue_direct_thread_locked(locked: &InnerState, uuid: &str) -> Option<String> {
        let acc = locked
            .store
            .accounts
            .iter()
            .find(|a| a.provider_id.is_cue() && a.uuid == uuid)?;
        let chat = locked.store.cue_direct_chats.iter().find(|c| {
            c.provider_id.as_ref().unwrap_or(&ProviderId::cue()) == &ProviderId::cue()
                && c.account_uuid == uuid
        });
        let chat_thread = chat.and_then(|c| c.thread_url.clone());
        let chat_sid = crate::protocol_cue::strict_session_uid_from_thread(chat_thread.as_deref());
        let active_prof = acc
            .active_cue_agent_uid
            .as_deref()
            .and_then(|aid| acc.cue_agents.iter().find(|p| p.agent_uid == aid))
            .or_else(|| acc.cue_agents.iter().find(|p| !p.is_channel))
            .or_else(|| acc.cue_agents.first());
        if let Some(p) = active_prof {
            let sid = p.session_uid.trim();
            if p.is_channel {
                if sid.is_empty() || chat_sid.as_deref() != Some(sid) {
                    return None;
                }
                return chat_thread;
            }
            if !p.is_custom && !sid.is_empty() {
                if chat_sid.as_deref() == Some(sid) {
                    return chat_thread;
                }
                return Some(crate::protocol_cue::thread_url_for_session_uid(sid));
            }
            return if chat_sid.is_some() { chat_thread } else { None };
        }
        if chat_sid.is_some() {
            chat_thread
        } else {
            None
        }
    }

    pub async fn sync_cue_direct_messages(self: &Arc<Self>, app: &AppHandle, raw_uuid: &str) {
        let Some(uuid) = normalize_uuid(raw_uuid) else {
            return;
        };
        let key = AccountKey {
            provider_id: ProviderId::cue(),
            uuid: uuid.clone(),
        };
        let (proxy_url, bound_thread_url) = {
            let locked = self.inner.lock().await;
            let Some(acc) = locked
                .store
                .accounts
                .iter()
                .find(|a| a.provider_id == key.provider_id && a.uuid == key.uuid)
            else {
                return;
            };
            if acc.auth_state != AuthState::Authenticated {
                return;
            }
            if Self::is_active_cue_role_custom(acc) {
                return;
            }
            let Ok(proxy) = Self::resolve_account_effective_proxy(&locked.store, acc) else {
                return;
            };
            // V1.1.22（第 8 项）：严格按「当前激活 Cue Agent 自己的 session_uid」拉取（拿不到明确绑定直接跳过，
            // 绝不让 resolve_session_uid 兜底到主 1v1 会话把别的会话历史串进当前话题）。
            let bound_thread = Self::strict_cue_direct_thread_locked(&locked, &uuid);
            if bound_thread.is_none() {
                return;
            }
            (proxy, bound_thread)
        };
        let cookie_header = self
            .read_cue_cookie_header_for_key(app, &key)
            .await
            .unwrap_or_default();
        if crate::protocol_cue::extract_cue_token(&cookie_header).is_none() {
            return;
        }
        match crate::protocol_cue::fetch_session_messages(
            proxy_url.as_ref(),
            &cookie_header,
            bound_thread_url.as_deref(),
        )
        .await
        {
            crate::protocol_client::ProtocolOutcome::Ok((_, thread_url, msgs, latest_id)) => {
                self.merge_cue_remote_messages(
                    app,
                    &uuid,
                    Some(&cookie_header),
                    proxy_url.as_ref(),
                    Some(thread_url),
                    msgs,
                    latest_id,
                    false,
                )
                .await;
            }
            crate::protocol_client::ProtocolOutcome::NeedsAuth(_) => {
                self.apply_logged_out_state(app, key, 0).await;
            }
            _ => {}
        }
    }

    pub(crate) fn ensure_cue_realtime_listener(self: &Arc<Self>, app: &AppHandle, uuid: String) {
        if self
            .group_cue_watchers
            .lock()
            .ok()
            .is_some_and(|w| w.keys().any(|(u, _)| u == &uuid))
        {
            return;
        }
        if self
            .cue_account_turn_locks
            .lock()
            .ok()
            .and_then(|locks| locks.get(&uuid).cloned())
            .is_some_and(|m| m.try_lock().is_err())
        {
            return;
        }
        let (cancel_rx, tx_exit) = {
            let Ok(mut map) = self.cue_listeners.lock() else {
                return;
            };
            if let Some(existing) = map.get(&uuid) {
                if !existing.is_closed() && !*existing.borrow() {
                    return;
                }
            }
            let (tx, rx) = tokio::sync::watch::channel(false);
            let tx_exit = tx.clone();
            map.insert(uuid.clone(), tx);
            (rx, tx_exit)
        };

        let mgr = Arc::clone(self);
        let app_h = app.clone();
        tauri::async_runtime::spawn(async move {
            let backoffs = [3u64, 6, 15, 30];
            let mut fail_idx = 0usize;
            loop {
                if *cancel_rx.borrow() {
                    break;
                }
                let key = AccountKey {
                    provider_id: ProviderId::cue(),
                    uuid: uuid.clone(),
                };
                let (
                    proxy_url,
                    timezone,
                    bound_thread_url,
                    last_remote_event_id,
                    session_not_ready,
                ) = {
                    let locked = mgr.inner.lock().await;
                    let Some(acc) = locked
                        .store
                        .accounts
                        .iter()
                        .find(|a| a.provider_id == key.provider_id && a.uuid == key.uuid)
                    else {
                        break;
                    };
                    if acc.auth_state != AuthState::Authenticated {
                        break;
                    }
                    if Self::is_active_cue_role_custom(acc) {
                        break;
                    }
                    let Ok(proxy) = Self::resolve_account_effective_proxy(&locked.store, acc)
                    else {
                        break;
                    };
                    let tz = acc.timezone.clone().or_else(|| {
                        acc.proxy_pool_id.as_deref().and_then(|pid| {
                            locked
                                .store
                                .proxy_pools
                                .iter()
                                .find(|p| p.id == pid)
                                .and_then(|p| p.timezone.clone())
                        })
                    });
                    let chat = locked.store.cue_direct_chats.iter().find(|c| {
                        c.provider_id.as_ref().unwrap_or(&ProviderId::cue()) == &key.provider_id
                            && c.account_uuid == uuid
                    });
                    // V1.1.22（第 8 项）：单聊实时监听只订阅「当前激活 Cue Agent 自己的明确会话」（严格解析，
                    // 拿不到明确 session 就停，绝不 fallback 到账号主 1v1 会话启动监听）。
                    let thread = Self::strict_cue_direct_thread_locked(&locked, &uuid);
                    let not_ready = thread.is_none();
                    (
                        proxy,
                        tz,
                        thread,
                        chat.and_then(|c| c.last_remote_event_id.clone()),
                        not_ready,
                    )
                };
                if session_not_ready {
                    let _ = tx_exit.send(true);
                    break;
                }

                let cookie_header = mgr
                    .read_cue_cookie_header_for_key(&app_h, &key)
                    .await
                    .unwrap_or_default();
                if crate::protocol_cue::extract_cue_token(&cookie_header).is_none() {
                    break;
                }

                mgr.sync_cue_direct_messages(&app_h, &uuid).await;

                let (fresh_thread, fresh_last_id) = {
                    let locked = mgr.inner.lock().await;
                    let chat = locked.store.cue_direct_chats.iter().find(|c| {
                        c.provider_id.as_ref().unwrap_or(&ProviderId::cue()) == &key.provider_id
                            && c.account_uuid == uuid
                    });
                    (
                        Self::strict_cue_direct_thread_locked(&locked, &uuid).or(bound_thread_url),
                        chat.and_then(|c| c.last_remote_event_id.clone())
                            .or(last_remote_event_id),
                    )
                };

                let (ev_tx, mut ev_rx) = tokio::sync::mpsc::unbounded_channel();
                let mgr_ev = Arc::clone(&mgr);
                let app_ev = app_h.clone();
                let uuid_ev = uuid.clone();
                let ck_ev = cookie_header.clone();
                let px_ev = proxy_url.clone();
                let fwd_task = tauri::async_runtime::spawn(async move {
                    while let Some((t_url, latest_id, batch)) = ev_rx.recv().await {
                        mgr_ev
                            .merge_cue_remote_messages(
                                &app_ev,
                                &uuid_ev,
                                Some(&ck_ev),
                                px_ev.as_ref(),
                                Some(t_url),
                                batch,
                                latest_id,
                                true,
                            )
                            .await;
                    }
                });

                let outcome = crate::protocol_cue::run_cue_session_listener(
                    proxy_url.as_ref(),
                    &cookie_header,
                    timezone.as_deref(),
                    fresh_thread.as_deref(),
                    fresh_last_id.as_deref(),
                    cancel_rx.clone(),
                    ev_tx,
                )
                .await;
                let _ = fwd_task.await;

                match outcome {
                    crate::protocol_cue::CueListenerOutcome::Stopped => break,
                    crate::protocol_cue::CueListenerOutcome::NeedsAuth(_) => {
                        mgr.apply_logged_out_state(&app_h, key, 0).await;
                        break;
                    }
                    crate::protocol_cue::CueListenerOutcome::Disconnected(_) => {
                        let secs = backoffs[fail_idx.min(backoffs.len() - 1)];
                        fail_idx = fail_idx.saturating_add(1);
                        // v34：重连退避改为带随机浮动的间隔（±25%），避免固定重连节拍
                        let wait_ms =
                            crate::protocol_client::jitter_around_ms(secs * 1000, secs * 250);
                        let mut rx_wait = cancel_rx.clone();
                        tokio::select! {
                          _ = tokio::time::sleep(std::time::Duration::from_millis(wait_ms)) => {}
                          _ = rx_wait.changed() => {
                            if *rx_wait.borrow() {
                              break;
                            }
                          }
                        }
                    }
                }
            }
            if let Ok(mut map) = mgr.cue_listeners.lock() {
                if map.get(&uuid).is_some_and(|tx| *tx.borrow()) {
                    map.remove(&uuid);
                }
            }
        });
    }

    pub async fn refresh_cue_account_status(
        self: &Arc<Self>,
        app: &AppHandle,
        raw_uuid: &str,
    ) -> Result<ManagerSnapshot, String> {
        let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
        let key = AccountKey {
            provider_id: ProviderId::cue(),
            uuid: uuid.clone(),
        };
        let (proxy_url, was_authenticated, auth_updated_at_ms) = {
            let locked = self.inner.lock().await;
            let acc = locked
                .store
                .accounts
                .iter()
                .find(|a| a.provider_id == key.provider_id && a.uuid == key.uuid)
                .ok_or_else(|| "未找到对应的 Cue 账号".to_string())?;
            (
                Self::resolve_account_effective_proxy(&locked.store, acc)?,
                acc.auth_state == AuthState::Authenticated,
                acc.auth_updated_at_ms,
            )
        };
        let cookie_header = match self.read_cue_cookie_header_for_key(app, &key).await {
            Ok(hdr) => hdr,
            Err(_) => return Ok(self.get_snapshot().await),
        };
        if cookie_header.trim().is_empty()
            || crate::protocol_cue::extract_cue_token(&cookie_header).is_none()
        {
            if was_authenticated || now_ms().saturating_sub(auth_updated_at_ms) <= 120_000 {
                let mut locked = self.inner.lock().await;
                locked.notice = Some("暂未读取到最新登录 Cookie，请稍后重试".to_string());
                let snap = Self::snapshot_from_locked(&locked);
                drop(locked);
                self.emit_snapshot(app, &snap);
                return Ok(snap);
            }
            self.apply_logged_out_state(app, key, 0).await;
            return Ok(self.get_snapshot().await);
        }

        match crate::protocol_cue::check_session(proxy_url.as_ref(), &cookie_header).await {
            crate::protocol_client::ProtocolOutcome::Ok(identity) => {
                let resolved_id = identity.email.or(identity.name);
                let _ = self
                    .apply_detected_metadata(
                        app,
                        key.clone(),
                        0,
                        resolved_id,
                        None,
                        identity.avatar,
                        Some(
                            identity
                                .quota_text
                                .unwrap_or_else(|| "协议已连接".to_string()),
                        ),
                        identity.quota_percent,
                        identity.quota_detail,
                    )
                    .await;
                #[cfg(target_os = "macos")]
                self.refresh_account_cookie_expiry(app, key, true).await;
                #[cfg(not(target_os = "macos"))]
                let _ = &key;
                if let crate::protocol_client::ProtocolOutcome::Ok(remote_agents) =
                    crate::protocol_cue::list_cue_agents(proxy_url.as_ref(), &cookie_header).await
                {
                    self.apply_remote_cue_agents(app, &uuid, remote_agents)
                        .await;
                }
                self.ensure_cue_realtime_listener(app, uuid.clone());
                let mgr_sync = Arc::clone(self);
                let app_sync = app.clone();
                let uuid_sync = uuid.clone();
                tauri::async_runtime::spawn(async move {
                    mgr_sync
                        .sync_cue_direct_messages(&app_sync, &uuid_sync)
                        .await;
                });
            }
            crate::protocol_client::ProtocolOutcome::NeedsAuth(_) => {
                self.stop_cue_realtime_listener(&uuid);
                self.apply_logged_out_state(app, key, 0).await;
            }
            crate::protocol_client::ProtocolOutcome::FallbackWebView(err) => {
                let mut locked = self.inner.lock().await;
                locked.notice = Some(err);
                let snap = Self::snapshot_from_locked(&locked);
                drop(locked);
                self.emit_snapshot(app, &snap);
            }
            crate::protocol_client::ProtocolOutcome::NeedsApproval { .. } => {}
        }
        Ok(self.get_snapshot().await)
    }

    pub async fn logout_cue_account(
        self: &Arc<Self>,
        app: &AppHandle,
        raw_uuid: &str,
    ) -> Result<ManagerSnapshot, String> {
        self.clear_account_data(app, "cue", raw_uuid).await
    }

    pub(super) fn merge_remote_cue_agents(
        existing: &[crate::storage::CueAgentProfile],
        remote: Vec<crate::storage::CueAgentProfile>,
    ) -> Vec<crate::storage::CueAgentProfile> {
        let mut merged = Vec::with_capacity(remote.len() + existing.len());
        for mut item in remote {
            if let Some(prev) = existing.iter().find(|e| e.agent_uid == item.agent_uid) {
                if item.role_prompt.is_none() {
                    item.role_prompt = prev.role_prompt.clone();
                }
            }
            merged.push(item);
        }
        // v31.14：本地自定义角色与已同步到的群聊（is_channel）在远端列表偶发缺失时都保留，
        // 避免一次 ListAgentGroups 抖动就把当前激活的群聊从列表里删掉、把 active 悄悄重置回 1v1 Cue。
        for keep in existing.iter().filter(|e| e.is_custom || e.is_channel) {
            if !merged.iter().any(|m| m.agent_uid == keep.agent_uid) {
                merged.push(keep.clone());
            }
        }
        merged
    }

    pub(super) fn is_active_cue_role_custom(acc: &AccountRecord) -> bool {
        acc.active_cue_agent_uid
            .as_deref()
            .and_then(|aid| acc.cue_agents.iter().find(|p| p.agent_uid == aid))
            .or_else(|| acc.cue_agents.first())
            .is_some_and(|p| p.is_custom)
    }

    pub(super) fn format_cue_role_prompt(
        prof: &crate::storage::CueAgentProfile,
        content: &str,
    ) -> Option<String> {
        let rp = prof.role_prompt.as_deref().map(str::trim).unwrap_or("");
        if prof.is_custom {
            if rp.is_empty() {
                Some(format!(
                    "[角色设定：{}]\n请严格以「{}」身份独立回答以下消息。\n\n[用户消息]\n{content}",
                    prof.name, prof.name
                ))
            } else {
                Some(format!(
                    "[角色设定：{}]\n{rp}\n\n[用户消息]\n{content}",
                    prof.name
                ))
            }
        } else if !rp.is_empty() {
            Some(format!("[角色设定]\n{rp}\n\n[用户消息]\n{content}"))
        } else {
            None
        }
    }

    pub(super) async fn apply_remote_cue_agents(
        &self,
        app: &AppHandle,
        uuid: &str,
        remote: Vec<crate::storage::CueAgentProfile>,
    ) {
        if remote.is_empty() {
            return;
        }
        let snap_opt = {
            let mut locked = self.inner.lock().await;
            // v31.14：所有跨字段操作都分阶段借用（先只读 account + chats 计算，再分别写 account 与 chat），
            // 避免同一把 MutexGuard 上同时持有两个 &mut 借用。
            let (cur_agents, cur_active) = match locked
                .store
                .accounts
                .iter()
                .find(|a| a.provider_id.is_cue() && a.uuid == uuid)
            {
                Some(acc) => (acc.cue_agents.clone(), acc.active_cue_agent_uid.clone()),
                None => return,
            };
            crate::protocol_cue::cache_cue_agent_names(&remote);
            let next = Self::merge_remote_cue_agents(&cur_agents, remote);
            let mut next_active = cur_active.clone();
            let mut active_was_missing = next_active
                .as_deref()
                .is_none_or(|aid| !next.iter().any(|p| p.agent_uid == aid));
            // v31.14：当前激活话题 cue-agent-{uid} 若仍存在于列表里，则以话题为准锁定 active（比 active 字段更真实，
            // 避免旧状态/异常重置把 active 指到 1v1 Cue 而界面仍显示群聊消息）。
            let active_topic_uid: Option<String> = locked
                .store
                .cue_direct_chats
                .iter()
                .find(|c| {
                    c.provider_id.as_ref().unwrap_or(&ProviderId::cue()) == &ProviderId::cue()
                        && c.account_uuid == uuid
                })
                .and_then(|c| {
                    c.active_topic_id
                        .as_deref()
                        .and_then(|id| id.strip_prefix("cue-agent-"))
                        .map(str::to_string)
                })
                .filter(|uid| next.iter().any(|p| p.agent_uid.as_str() == uid.as_str()));
            if let Some(topic_uid) = active_topic_uid {
                if next_active.as_deref() != Some(topic_uid.as_str()) {
                    next_active = Some(topic_uid);
                    active_was_missing = false;
                }
            } else if active_was_missing {
                next_active = next
                    .iter()
                    .find(|p| !p.is_channel)
                    .or_else(|| next.first())
                    .map(|p| p.agent_uid.clone());
            }
            if cur_agents == next && cur_active == next_active {
                None
            } else {
                let rebind_prof: Option<crate::storage::CueAgentProfile> = if active_was_missing {
                    next_active
                        .as_deref()
                        .and_then(|aid| next.iter().find(|p| p.agent_uid == aid))
                        .cloned()
                } else {
                    None
                };
                {
                    if let Some(acc) = locked
                        .store
                        .accounts
                        .iter_mut()
                        .find(|a| a.provider_id.is_cue() && a.uuid == uuid)
                    {
                        acc.cue_agents = next;
                        acc.active_cue_agent_uid = next_active.clone();
                    }
                }
                // v31.14：若激活 Agent 真的变了（原 Agent 已不存在），同步把直聊话题绑定到新 Agent，
                // 保证 active_cue_agent_uid 与 active_topic_id 永远一致，绝不出现「话题是群聊、界面却是 1v1 Cue」。
                if let Some(prof) = rebind_prof {
                    if let Some(chat) = locked.store.cue_direct_chats.iter_mut().find(|c| {
                        c.provider_id.as_ref().unwrap_or(&ProviderId::cue()) == &ProviderId::cue()
                            && c.account_uuid == uuid
                    }) {
                        Self::bind_cue_chat_to_role(chat, &prof);
                    }
                }
                locked.persist_or_notify(MessageWrites::Unchanged);
                self.mark_store_dirty();
                Some(Self::snapshot_from_locked(&locked))
            }
        };
        if let Some(snap) = snap_opt {
            self.emit_snapshot(app, &snap);
        }
    }

    pub async fn sync_cue_agents(
        &self,
        app: &AppHandle,
        raw_uuid: &str,
    ) -> Result<ManagerSnapshot, String> {
        let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
        let key = AccountKey {
            provider_id: ProviderId::cue(),
            uuid: uuid.clone(),
        };
        let proxy_url = {
            let locked = self.inner.lock().await;
            let acc = locked
                .store
                .accounts
                .iter()
                .find(|a| a.provider_id == key.provider_id && a.uuid == key.uuid)
                .ok_or_else(|| "未找到对应的 Cue 账号".to_string())?;
            Self::resolve_account_effective_proxy(&locked.store, acc)?
        };
        let cookie_header = self.read_cue_cookie_header_for_key(app, &key).await?;
        if cookie_header.trim().is_empty()
            || crate::protocol_cue::extract_cue_token(&cookie_header).is_none()
        {
            return Err("暂未读取到有效的 Cue 登录 Cookie，请稍后重试".to_string());
        }
        match crate::protocol_cue::list_cue_agents(proxy_url.as_ref(), &cookie_header).await {
            crate::protocol_client::ProtocolOutcome::Ok(remote) => {
                self.apply_remote_cue_agents(app, &uuid, remote).await;
                let snap = {
                    let mut locked = self.inner.lock().await;
                    let count = locked
                        .store
                        .accounts
                        .iter()
                        .find(|a| a.provider_id.is_cue() && a.uuid == uuid)
                        .map(|a| a.cue_agents.len())
                        .unwrap_or(0);
                    locked.notice =
                        Some(format!("已同步 Cue Agent/角色/群聊列表（共 {count} 个）"));
                    Self::snapshot_from_locked(&locked)
                };
                self.emit_snapshot(app, &snap);
                Ok(snap)
            }
            crate::protocol_client::ProtocolOutcome::NeedsAuth(m) => {
                self.apply_logged_out_state(app, key, 0).await;
                Err(m)
            }
            crate::protocol_client::ProtocolOutcome::FallbackWebView(m) => Err(m),
            crate::protocol_client::ProtocolOutcome::NeedsApproval { .. } => {
                Err("Cue 需要授权确认".to_string())
            }
        }
    }

    pub async fn select_cue_agent(
        self: &Arc<Self>,
        app: &AppHandle,
        raw_uuid: &str,
        raw_agent_uid: &str,
    ) -> Result<ManagerSnapshot, String> {
        let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
        let agent_uid = raw_agent_uid.trim().to_string();
        if agent_uid.is_empty() {
            return Err("无效的 Cue Agent 标识".to_string());
        }
        self.stop_cue_realtime_listener(&uuid);

        let (is_custom_target, snap) = {
            let mut locked = self.inner.lock().await;
            let acc_idx = locked
                .store
                .accounts
                .iter()
                .position(|a| a.provider_id.is_cue() && a.uuid == uuid)
                .ok_or_else(|| "未找到对应的 Cue 账号".to_string())?;
            let target_agent = locked.store.accounts[acc_idx]
                .cue_agents
                .iter()
                .find(|p| p.agent_uid == agent_uid)
                .cloned()
                .ok_or_else(|| "未找到目标 Cue Agent / 角色".to_string())?;

            locked.store.accounts[acc_idx].active_cue_agent_uid =
                Some(target_agent.agent_uid.clone());

            let chat_pos = locked
                .store
                .cue_direct_chats
                .iter()
                .position(|c| {
                    c.provider_id.as_ref().unwrap_or(&ProviderId::cue()) == &ProviderId::cue()
                        && c.account_uuid == uuid
                })
                .unwrap_or_else(|| {
                    locked.store.cue_direct_chats.push(CueDirectChatRecord {
                        provider_id: None,
                        account_uuid: uuid.clone(),
                        thread_url: None,
                        last_remote_event_id: None,
                        active_topic_id: None,
                        active_topic_title: None,
                        archived_topics: Vec::new(),
                        messages: Vec::new(),
                    });
                    locked.store.cue_direct_chats.len() - 1
                });

            let agents_for_cache = locked.store.accounts[acc_idx].cue_agents.clone();
            let chat = &mut locked.store.cue_direct_chats[chat_pos];
            Self::bind_cue_chat_to_role(chat, &target_agent);
            // v31.12：切换时立刻刷新 Agent 名称缓存（agent_uid / session_uid -> name），避免气泡回落成原始短 id。
            crate::protocol_cue::cache_cue_agent_names(&agents_for_cache);

            locked.persist_metadata()?;
            self.mark_store_dirty();
            locked.notice = Some(format!(
                "已切换 Cue {}：{}",
                if target_agent.is_channel {
                    "群聊"
                } else {
                    "角色"
                },
                target_agent.name
            ));
            (target_agent.is_custom, Self::snapshot_from_locked(&locked))
        };

        if !is_custom_target {
            self.ensure_cue_realtime_listener(app, uuid.clone());
            let mgr_sync = Arc::clone(self);
            let app_sync = app.clone();
            let uuid_sync = uuid.clone();
            // v31.12：历史同步与额度刷新全部放到后台，不阻塞切换（UI 先用本地缓存秒切）。
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(30)).await;
                mgr_sync
                    .sync_cue_direct_messages(&app_sync, &uuid_sync)
                    .await;
                let _ = mgr_sync
                    .refresh_cue_account_status(&app_sync, &uuid_sync)
                    .await;
            });
        }
        // v31.12：invoke 直接返回 snapshot，不再额外 emit 一次（减少大快照二次序列化/重绘卡顿）。
        Ok(snap)
    }

    pub async fn save_cue_custom_role(
        self: &Arc<Self>,
        app: &AppHandle,
        raw_uuid: &str,
        role_id: Option<&str>,
        raw_name: &str,
        raw_session_uid: Option<&str>,
        raw_role_prompt: Option<&str>,
    ) -> Result<ManagerSnapshot, String> {
        let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
        let name: String = raw_name.trim().chars().take(48).collect();
        if name.is_empty() {
            return Err("角色名称不能为空".to_string());
        }
        let role_prompt = raw_role_prompt
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(2000).collect::<String>());
        let clean_role_id = role_id.map(str::trim).filter(|s| !s.is_empty());

        let resolved_agent_uid: String;
        let snap = {
            let mut locked = self.inner.lock().await;
            let fallback_session = locked
                .store
                .cue_direct_chats
                .iter()
                .find(|c| {
                    c.provider_id.as_ref().unwrap_or(&ProviderId::cue()) == &ProviderId::cue()
                        && c.account_uuid == uuid
                })
                .and_then(|c| c.thread_url.as_deref())
                .and_then(crate::protocol_cue::extract_session_uid_from_url);

            let acc = locked
                .store
                .accounts
                .iter_mut()
                .find(|a| a.provider_id.is_cue() && a.uuid == uuid)
                .ok_or_else(|| "未找到对应的 Cue 账号".to_string())?;

            let target_uid = clean_role_id
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("custom-role-{}", Uuid::new_v4().simple()));
            resolved_agent_uid = target_uid.clone();

            let session_uid = raw_session_uid
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .and_then(|s| {
                    crate::protocol_cue::extract_session_uid_from_url(s)
                        .or_else(|| Some(s.to_string()))
                })
                .or_else(|| {
                    acc.active_cue_agent_uid.as_deref().and_then(|aid| {
                        acc.cue_agents
                            .iter()
                            .find(|p| p.agent_uid == aid)
                            .map(|p| p.session_uid.clone())
                    })
                })
                .or_else(|| acc.cue_agents.first().map(|p| p.session_uid.clone()))
                .or(fallback_session)
                .unwrap_or_default();

            if session_uid.is_empty() {
                return Err("请先同步 Cue Agent 或发送一条消息以绑定基础会话 ID".to_string());
            }

            if let Some(existing) = acc
                .cue_agents
                .iter_mut()
                .find(|p| p.agent_uid == target_uid)
            {
                existing.name = name;
                existing.session_uid = session_uid;
                existing.role_prompt = role_prompt;
            } else {
                acc.cue_agents.push(crate::storage::CueAgentProfile {
                    agent_uid: target_uid,
                    session_uid,
                    name,
                    description: Some("自定义角色".to_string()),
                    avatar_url: None,
                    icon_type: None,
                    icon: None,
                    is_manus: false,
                    is_custom: true,
                    is_channel: false,
                    role_prompt,
                });
            }
            locked.persist_metadata()?;
            self.mark_store_dirty();
            Self::snapshot_from_locked(&locked)
        };
        let _ = snap;
        self.select_cue_agent(app, &uuid, &resolved_agent_uid).await
    }

    pub async fn delete_cue_custom_role(
        self: &Arc<Self>,
        app: &AppHandle,
        raw_uuid: &str,
        raw_role_id: &str,
    ) -> Result<ManagerSnapshot, String> {
        let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
        let role_id = raw_role_id.trim();
        let deleted_topic_id = format!("cue-agent-{role_id}");
        let (next_active_to_select, snap) = {
            let mut locked = self.inner.lock().await;
            let acc = locked
                .store
                .accounts
                .iter_mut()
                .find(|a| a.provider_id.is_cue() && a.uuid == uuid)
                .ok_or_else(|| "未找到对应的 Cue 账号".to_string())?;
            let was_active = acc.active_cue_agent_uid.as_deref() == Some(role_id);
            acc.cue_agents
                .retain(|p| !(p.is_custom && p.agent_uid == role_id));
            let next_active = if was_active {
                acc.active_cue_agent_uid = acc.cue_agents.first().map(|p| p.agent_uid.clone());
                acc.active_cue_agent_uid.clone()
            } else {
                None
            };
            if let Some(chat) = locked.store.cue_direct_chats.iter_mut().find(|c| {
                c.provider_id.as_ref().unwrap_or(&ProviderId::cue()) == &ProviderId::cue()
                    && c.account_uuid == uuid
            }) {
                chat.archived_topics.retain(|t| t.id != deleted_topic_id);
                if was_active && chat.active_topic_id.as_deref() == Some(deleted_topic_id.as_str())
                {
                    chat.active_topic_id = None;
                    chat.active_topic_title = None;
                    chat.last_remote_event_id = None;
                    chat.messages.clear();
                }
            }
            let removed_role_key = AccountKey {
                provider_id: ProviderId::cue(),
                uuid: format_cue_role_uuid(&uuid, role_id),
            };
            for group in &mut locked.store.group_chats {
                group.members.retain(|m| m != &removed_role_key);
                group
                    .member_roles
                    .retain(|mr| mr.member != removed_role_key);
                group
                    .thread_bindings
                    .retain(|tb| tb.member != removed_role_key);
                if group.commander.as_ref() == Some(&removed_role_key) {
                    group.commander = group.members.first().cloned();
                }
            }
            locked.persist_metadata()?;
            self.mark_store_dirty();
            (next_active, Self::snapshot_from_locked(&locked))
        };
        if let Some(next_uid) = next_active_to_select {
            return self.select_cue_agent(app, &uuid, &next_uid).await;
        }
        self.emit_snapshot(app, &snap);
        Ok(snap)
    }

    /// v31.10：取 Cue 账号的 (uuid, 代理, Cookie 头)，供远端建 Agent / 群成员管理 RPC 复用。
    pub(super) async fn cue_rpc_context(
        &self,
        app: &AppHandle,
        raw_uuid: &str,
    ) -> Result<(String, Option<url::Url>, String), String> {
        let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
        let key = AccountKey {
            provider_id: ProviderId::cue(),
            uuid: uuid.clone(),
        };
        let proxy_url = {
            let locked = self.inner.lock().await;
            let acc = locked
                .store
                .accounts
                .iter()
                .find(|a| a.provider_id == key.provider_id && a.uuid == key.uuid)
                .ok_or_else(|| "未找到对应的 Cue 账号".to_string())?;
            Self::resolve_account_effective_proxy(&locked.store, acc)?
        };
        let cookie_header = self.read_cue_cookie_header_for_key(app, &key).await?;
        if cookie_header.trim().is_empty()
            || crate::protocol_cue::extract_cue_token(&cookie_header).is_none()
        {
            return Err("暂未读取到有效的 Cue 登录 Cookie，请稍后重试".to_string());
        }
        Ok((uuid, proxy_url, cookie_header))
    }

    async fn emit_cue_notice_snapshot(&self, app: &AppHandle, notice: String) -> ManagerSnapshot {
        let mut locked = self.inner.lock().await;
        locked.notice = Some(notice);
        let snap = Self::snapshot_from_locked(&locked);
        drop(locked);
        self.emit_snapshot(app, &snap);
        snap
    }

    /// v31.10（需求 1）：`+ 角色` 在 Cue 远端创建独立 Agent（CreateAgentV2 + UpdateAgent），
    /// 刷新列表后自动切换到新 Agent；写失败如实返回错误，绝不伪造成功。
    pub async fn create_cue_remote_agent(
        self: &Arc<Self>,
        app: &AppHandle,
        raw_uuid: &str,
        raw_name: &str,
        raw_instruction: Option<&str>,
    ) -> Result<ManagerSnapshot, String> {
        let name: String = raw_name.trim().chars().take(48).collect();
        if name.is_empty() {
            return Err("角色名称不能为空".to_string());
        }
        let instruction = raw_instruction
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(2000).collect::<String>());
        let (uuid, proxy_url, cookie_header) = self.cue_rpc_context(app, raw_uuid).await?;
        let prof = match crate::protocol_cue::create_cue_remote_agent(
            proxy_url.as_ref(),
            &cookie_header,
            &name,
            instruction.as_deref(),
        )
        .await
        {
            crate::protocol_client::ProtocolOutcome::Ok(p) => p,
            crate::protocol_client::ProtocolOutcome::NeedsAuth(m) => {
                let key = AccountKey {
                    provider_id: ProviderId::cue(),
                    uuid: uuid.clone(),
                };
                self.apply_logged_out_state(app, key, 0).await;
                return Err(m);
            }
            crate::protocol_client::ProtocolOutcome::FallbackWebView(m) => return Err(m),
            crate::protocol_client::ProtocolOutcome::NeedsApproval { .. } => {
                return Err("Cue 创建 Agent 需要授权确认".to_string())
            }
        };
        // 刷新 ListAgentsV2 / ListAgentGroups：让新建 Agent 拥有真实 id/session 并进入列表
        match crate::protocol_cue::list_cue_agents(proxy_url.as_ref(), &cookie_header).await {
            crate::protocol_client::ProtocolOutcome::Ok(mut remote) => {
                if !remote.iter().any(|p| p.agent_uid == prof.agent_uid) {
                    remote.push(prof.clone());
                }
                self.apply_remote_cue_agents(app, &uuid, remote).await;
            }
            _ => {
                // 列表刷新失败也要把新建的 Agent 写入本地，保证能立刻切换与看到
                let snap_opt = {
                    let mut locked = self.inner.lock().await;
                    if let Some(acc) = locked
                        .store
                        .accounts
                        .iter_mut()
                        .find(|a| a.provider_id.is_cue() && a.uuid == uuid)
                    {
                        if !acc.cue_agents.iter().any(|p| p.agent_uid == prof.agent_uid) {
                            acc.cue_agents.push(prof.clone());
                        }
                        locked.persist_or_notify(MessageWrites::Unchanged);
                        self.mark_store_dirty();
                        Some(Self::snapshot_from_locked(&locked))
                    } else {
                        None
                    }
                };
                if let Some(s) = snap_opt {
                    self.emit_snapshot(app, &s);
                }
            }
        }
        self.select_cue_agent(app, &uuid, &prof.agent_uid).await?;
        let snap = self
            .emit_cue_notice_snapshot(
                app,
                format!("已在 Cue 远端创建并切换新 Agent：{}（独立会话）", prof.name),
            )
            .await;
        Ok(snap)
    }

    /// v31.10（需求 2）：读取 Cue 群聊成员（GetAgentGroup）。
    pub async fn get_cue_group_members(
        &self,
        app: &AppHandle,
        raw_uuid: &str,
        raw_group_id: &str,
    ) -> Result<crate::storage::CueGroupMembersView, String> {
        let group_id = raw_group_id.trim();
        if group_id.is_empty() {
            return Err("无效的群聊标识".to_string());
        }
        let (uuid, proxy_url, cookie_header) = self.cue_rpc_context(app, raw_uuid).await?;
        let fallback_name = {
            let locked = self.inner.lock().await;
            locked
                .store
                .accounts
                .iter()
                .find(|a| a.provider_id.is_cue() && a.uuid == uuid)
                .and_then(|a| {
                    a.cue_agents
                        .iter()
                        .find(|p| p.agent_uid == group_id)
                        .map(|p| p.name.clone())
                })
                .unwrap_or_default()
        };
        match crate::protocol_cue::fetch_cue_group_members(
            proxy_url.as_ref(),
            &cookie_header,
            group_id,
            &fallback_name,
        )
        .await
        {
            crate::protocol_client::ProtocolOutcome::Ok(v) => Ok(v),
            crate::protocol_client::ProtocolOutcome::NeedsAuth(m) => {
                let key = AccountKey {
                    provider_id: ProviderId::cue(),
                    uuid: uuid.clone(),
                };
                self.apply_logged_out_state(app, key, 0).await;
                Err(m)
            }
            crate::protocol_client::ProtocolOutcome::FallbackWebView(m) => Err(m),
            crate::protocol_client::ProtocolOutcome::NeedsApproval { .. } => {
                Err("Cue 读取群成员需要授权确认".to_string())
            }
        }
    }

    /// v31.10（需求 2）：向 Cue 群聊添加成员（BatchAddAgentGroupMember），成功后刷新群聊列表。
    pub async fn add_cue_group_members(
        &self,
        app: &AppHandle,
        raw_uuid: &str,
        raw_group_id: &str,
        raw_agent_ids: Vec<String>,
    ) -> Result<ManagerSnapshot, String> {
        let group_id = raw_group_id.trim().to_string();
        if group_id.is_empty() {
            return Err("无效的群聊标识".to_string());
        }
        let agent_ids: Vec<String> = raw_agent_ids
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if agent_ids.is_empty() {
            return Err("请选择要添加的 Agent".to_string());
        }
        let (uuid, proxy_url, cookie_header) = self.cue_rpc_context(app, raw_uuid).await?;
        match crate::protocol_cue::batch_add_cue_group_members(
            proxy_url.as_ref(),
            &cookie_header,
            &group_id,
            &agent_ids,
        )
        .await
        {
            crate::protocol_client::ProtocolOutcome::Ok(failed) => {
                if !failed.is_empty() {
                    let _ = self.sync_cue_agents(app, &uuid).await;
                    let detail = failed
                        .iter()
                        .map(|(id, err)| {
                            if err.is_empty() {
                                id.clone()
                            } else {
                                format!("{id}（{err}）")
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("；");
                    return Err(format!("部分成员添加失败：{detail}"));
                }
            }
            crate::protocol_client::ProtocolOutcome::NeedsAuth(m) => {
                let key = AccountKey {
                    provider_id: ProviderId::cue(),
                    uuid: uuid.clone(),
                };
                self.apply_logged_out_state(app, key, 0).await;
                return Err(m);
            }
            crate::protocol_client::ProtocolOutcome::FallbackWebView(m) => return Err(m),
            crate::protocol_client::ProtocolOutcome::NeedsApproval { .. } => {
                return Err("Cue 添加群成员需要授权确认".to_string())
            }
        }
        let _ = self.sync_cue_agents(app, &uuid).await?;
        Ok(self
            .emit_cue_notice_snapshot(app, format!("已向群聊添加 {} 位成员", agent_ids.len()))
            .await)
    }

    /// v31.10（需求 2）：从 Cue 群聊移出成员（RemoveAgentFromAgentGroup），成功后刷新群聊列表。
    pub async fn remove_cue_group_member_cmd(
        &self,
        app: &AppHandle,
        raw_uuid: &str,
        raw_group_id: &str,
        raw_agent_id: &str,
    ) -> Result<ManagerSnapshot, String> {
        let group_id = raw_group_id.trim().to_string();
        let agent_id = raw_agent_id.trim().to_string();
        if group_id.is_empty() || agent_id.is_empty() {
            return Err("无效的群聊或成员标识".to_string());
        }
        let (uuid, proxy_url, cookie_header) = self.cue_rpc_context(app, raw_uuid).await?;
        match crate::protocol_cue::remove_cue_group_member(
            proxy_url.as_ref(),
            &cookie_header,
            &group_id,
            &agent_id,
        )
        .await
        {
            crate::protocol_client::ProtocolOutcome::Ok(()) => {}
            crate::protocol_client::ProtocolOutcome::NeedsAuth(m) => {
                let key = AccountKey {
                    provider_id: ProviderId::cue(),
                    uuid: uuid.clone(),
                };
                self.apply_logged_out_state(app, key, 0).await;
                return Err(m);
            }
            crate::protocol_client::ProtocolOutcome::FallbackWebView(m) => return Err(m),
            crate::protocol_client::ProtocolOutcome::NeedsApproval { .. } => {
                return Err("Cue 移出群成员需要授权确认".to_string())
            }
        }
        let _ = self.sync_cue_agents(app, &uuid).await?;
        Ok(self
            .emit_cue_notice_snapshot(app, "已从群聊移出成员".to_string())
            .await)
    }

    /// v31.10（需求 2）：修改 Cue 群聊名称（UpdateAgentGroup），成功后刷新群聊列表。
    pub async fn rename_cue_agent_group(
        &self,
        app: &AppHandle,
        raw_uuid: &str,
        raw_group_id: &str,
        raw_name: &str,
    ) -> Result<ManagerSnapshot, String> {
        let group_id = raw_group_id.trim().to_string();
        let name: String = raw_name.trim().chars().take(48).collect();
        if group_id.is_empty() {
            return Err("无效的群聊标识".to_string());
        }
        if name.is_empty() {
            return Err("群名不能为空".to_string());
        }
        let (uuid, proxy_url, cookie_header) = self.cue_rpc_context(app, raw_uuid).await?;
        match crate::protocol_cue::rename_cue_agent_group(
            proxy_url.as_ref(),
            &cookie_header,
            &group_id,
            &name,
        )
        .await
        {
            crate::protocol_client::ProtocolOutcome::Ok(()) => {}
            crate::protocol_client::ProtocolOutcome::NeedsAuth(m) => {
                let key = AccountKey {
                    provider_id: ProviderId::cue(),
                    uuid: uuid.clone(),
                };
                self.apply_logged_out_state(app, key, 0).await;
                return Err(m);
            }
            crate::protocol_client::ProtocolOutcome::FallbackWebView(m) => return Err(m),
            crate::protocol_client::ProtocolOutcome::NeedsApproval { .. } => {
                return Err("Cue 修改群名需要授权确认".to_string())
            }
        }
        let _ = self.sync_cue_agents(app, &uuid).await?;
        Ok(self
            .emit_cue_notice_snapshot(app, format!("已修改群名为：{name}"))
            .await)
    }

    pub async fn start_xiaodou_qr_login(
        &self,
        raw_uuid: &str,
    ) -> Result<XiaodouQrStartResult, String> {
        let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
        let proxy_url = {
            let locked = self.inner.lock().await;
            let acc = locked
                .store
                .accounts
                .iter()
                .find(|a| a.provider_id.is_xiaodou() && a.uuid == uuid)
                .ok_or_else(|| "未找到对应的小豆账号".to_string())?;
            Self::resolve_account_effective_proxy(&locked.store, acc)?
        };
        let qr = crate::protocol_xiaodou::create_qr_login(proxy_url.as_ref()).await?;
        Ok(XiaodouQrStartResult {
            token: qr.token,
            qr_data_url: qr.qr_data_url,
            expire_time: qr.expire_time,
        })
    }

    pub async fn poll_xiaodou_qr_login(
        self: &Arc<Self>,
        app: &AppHandle,
        raw_uuid: &str,
        token: &str,
    ) -> Result<XiaodouQrPollResult, String> {
        let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
        let key = AccountKey {
            provider_id: ProviderId::xiaodou(),
            uuid: uuid.clone(),
        };
        let (proxy_url, proxy_raw, profile_dir) = {
            let locked = self.inner.lock().await;
            let acc = locked
                .store
                .accounts
                .iter()
                .find(|a| a.provider_id.is_xiaodou() && a.uuid == uuid)
                .ok_or_else(|| "未找到对应的小豆账号".to_string())?;
            let proxy_url = Self::resolve_account_effective_proxy(&locked.store, acc)?;
            (
                proxy_url,
                acc.proxy_url.clone().unwrap_or_default(),
                locked.app_data_dir.join("profiles").join(&uuid),
            )
        };
        match crate::protocol_xiaodou::poll_qr_login(proxy_url.as_ref(), token).await {
            crate::protocol_xiaodou::XiaodouQrPollOutcome::New => Ok(XiaodouQrPollResult {
                status: "new".to_string(),
                message: None,
                snapshot: None,
            }),
            crate::protocol_xiaodou::XiaodouQrPollOutcome::Scanned => Ok(XiaodouQrPollResult {
                status: "scanned".to_string(),
                message: None,
                snapshot: None,
            }),
            crate::protocol_xiaodou::XiaodouQrPollOutcome::Expired => Ok(XiaodouQrPollResult {
                status: "expired".to_string(),
                message: Some("二维码已过期，请刷新后重试".to_string()),
                snapshot: None,
            }),
            crate::protocol_xiaodou::XiaodouQrPollOutcome::Refused => Ok(XiaodouQrPollResult {
                status: "refused".to_string(),
                message: Some("已在手机端取消本次扫码登录".to_string()),
                snapshot: None,
            }),
            crate::protocol_xiaodou::XiaodouQrPollOutcome::Error(err) => Ok(XiaodouQrPollResult {
                status: "error".to_string(),
                message: Some(err),
                snapshot: None,
            }),
            crate::protocol_xiaodou::XiaodouQrPollOutcome::Confirmed { cookies } => {
                let cookie_hdr = cookies
                    .iter()
                    .map(|c| format!("{}={}", c.name, c.value))
                    .collect::<Vec<_>>()
                    .join("; ");
                if crate::protocol_xiaodou::extract_xiaodou_session(&cookie_hdr).is_none() {
                    return Ok(XiaodouQrPollResult {
                        status: "error".to_string(),
                        message: Some(
                            "扫码已确认，但未获取到有效小豆会话 Cookie，请重试或粘贴 Cookie"
                                .to_string(),
                        ),
                        snapshot: None,
                    });
                }
                let entry_url = Url::parse("https://www.doubao.com/")
                    .map_err(|_| "小豆地址无效".to_string())?;
                let clear_hosts = resolve_provider(&ProviderId::xiaodou())
                    .map(|s| s.cookie_hosts())
                    .unwrap_or_default();
                let win_cold_summary = self
                    .write_imported_cookies_to_store(
                        app,
                        &key,
                        &entry_url,
                        &proxy_raw,
                        &profile_dir,
                        &cookies,
                        &clear_hosts,
                    )
                    .await?;
                #[cfg(desktop)]
                if let Some(summary) = win_cold_summary {
                    self.apply_cookie_expiry_summary(app, &key, summary).await;
                }
                #[cfg(not(desktop))]
                let _ = win_cold_summary;
                let snap = self
                    .refresh_lightweight_account_status(app, key, true)
                    .await?;
                Ok(XiaodouQrPollResult {
                    status: "confirmed".to_string(),
                    message: None,
                    snapshot: Some(snap),
                })
            }
        }
    }

    pub async fn logout_xiaodou_account(
        self: &Arc<Self>,
        app: &AppHandle,
        raw_uuid: &str,
    ) -> Result<ManagerSnapshot, String> {
        if let Some(uuid) = normalize_uuid(raw_uuid) {
            let mut locked = self.inner.lock().await;
            locked.xiaodou_sms_pre_cookies.remove(&uuid);
        }
        self.clear_account_data(app, "xiaodou", raw_uuid).await
    }

    pub async fn send_xiaodou_sms_code(
        &self,
        raw_uuid: &str,
        mobile: &str,
    ) -> Result<XiaodouSmsSendResponse, String> {
        let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
        let proxy_url = {
            let locked = self.inner.lock().await;
            let acc = locked
                .store
                .accounts
                .iter()
                .find(|a| a.provider_id.is_xiaodou() && a.uuid == uuid)
                .ok_or_else(|| "未找到对应的小豆账号".to_string())?;
            Self::resolve_account_effective_proxy(&locked.store, acc)?
        };
        let sent = crate::protocol_xiaodou::send_sms_code(proxy_url.as_ref(), mobile).await?;
        {
            let mut locked = self.inner.lock().await;
            if sent.session_cookies.is_empty() {
                locked.xiaodou_sms_pre_cookies.remove(&uuid);
            } else {
                locked
                    .xiaodou_sms_pre_cookies
                    .insert(uuid, sent.session_cookies);
            }
        }
        Ok(XiaodouSmsSendResponse {
            retry_after_secs: sent.retry_after_secs,
            message: "验证码已发送，请查收短信".to_string(),
        })
    }

    pub async fn login_xiaodou_sms_code(
        self: &Arc<Self>,
        app: &AppHandle,
        raw_uuid: &str,
        mobile: &str,
        code: &str,
    ) -> Result<ManagerSnapshot, String> {
        let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
        let key = AccountKey {
            provider_id: ProviderId::xiaodou(),
            uuid: uuid.clone(),
        };
        let (proxy_url, proxy_raw, profile_dir, pre_cookies) = {
            let locked = self.inner.lock().await;
            let acc = locked
                .store
                .accounts
                .iter()
                .find(|a| a.provider_id.is_xiaodou() && a.uuid == uuid)
                .ok_or_else(|| "未找到对应的小豆账号".to_string())?;
            let proxy_url = Self::resolve_account_effective_proxy(&locked.store, acc)?;
            let pre = locked
                .xiaodou_sms_pre_cookies
                .get(&uuid)
                .cloned()
                .unwrap_or_default();
            (
                proxy_url,
                acc.proxy_url.clone().unwrap_or_default(),
                locked.app_data_dir.join("profiles").join(&uuid),
                pre,
            )
        };
        let res = crate::protocol_xiaodou::verify_sms_login(
            proxy_url.as_ref(),
            mobile,
            code,
            &pre_cookies,
        )
        .await?;
        {
            let mut locked = self.inner.lock().await;
            locked.xiaodou_sms_pre_cookies.remove(&uuid);
        }
        let entry_url =
            Url::parse("https://www.doubao.com/").map_err(|_| "小豆地址无效".to_string())?;
        let clear_hosts = resolve_provider(&ProviderId::xiaodou())
            .map(|s| s.cookie_hosts())
            .unwrap_or_default();
        let win_cold_summary = self
            .write_imported_cookies_to_store(
                app,
                &key,
                &entry_url,
                &proxy_raw,
                &profile_dir,
                &res.cookies,
                &clear_hosts,
            )
            .await?;
        #[cfg(desktop)]
        if let Some(summary) = win_cold_summary {
            self.apply_cookie_expiry_summary(app, &key, summary).await;
        }
        #[cfg(not(desktop))]
        let _ = win_cold_summary;
        self.refresh_lightweight_account_status(app, key, true)
            .await
    }

    pub async fn open_xiaodou_sso_login(
        self: &Arc<Self>,
        app: &AppHandle,
        raw_uuid: &str,
    ) -> Result<ManagerSnapshot, String> {
        // v35.2（I2）：iOS 纯协议纵深加固——内部 helper 自身也拒绝小豆网页 SSO 登录（不只靠主 IPC 双锁）。
        if cfg!(target_os = "ios") {
            let _ = (self, app, raw_uuid);
            return Err(crate::platform::IOS_PROTOCOL_ONLY_MESSAGE.to_string());
        }
        let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
        let parsed_uuid = Uuid::parse_str(&uuid).map_err(|err| format!("非法 UUID: {err}"))?;
        let key = AccountKey {
            provider_id: ProviderId::xiaodou(),
            uuid: uuid.clone(),
        };
        let sso_url = Url::parse("https://accounts.doubao.com/")
            .map_err(|_| "小豆认证地址无效".to_string())?;
        let spec =
            resolve_provider(&key.provider_id).ok_or_else(|| "未找到对应的服务配置".to_string())?;

        let (proxy_url, timezone, profile_dir, account) = {
            let locked = self.inner.lock().await;
            let acc = locked
                .store
                .accounts
                .iter()
                .find(|a| a.provider_id == key.provider_id && a.uuid == key.uuid)
                .ok_or_else(|| "未找到对应的小豆账号".to_string())?
                .clone();
            let proxy_url = Self::resolve_account_effective_proxy(&locked.store, &acc)?;
            let profile_dir = locked.app_data_dir.join("profiles").join(&uuid);
            (proxy_url, acc.timezone.clone(), profile_dir, acc)
        };

        #[cfg(desktop)]
        {
            let _ = account;
            let label = format!("xiaodou-sso-{uuid}");
            if let Some(existing) = app.get_webview_window(&label) {
                let _ = existing.unminimize();
                let _ = existing.show();
                let _ = existing.set_focus();
                return Ok(self.get_snapshot().await);
            }
            let _ = std::fs::create_dir_all(&profile_dir);

            let spec_nav = spec.clone();
            let mut builder =
                tauri::WebviewWindowBuilder::new(app, &label, tauri::WebviewUrl::External(sso_url))
                    .title("小豆 · 手机号验证码登录")
                    .inner_size(460.0, 660.0)
                    .resizable(true)
                    .center()
                    .disable_drag_drop_handler()
                    .on_navigation(move |nav_url| {
                        matches!(
                            classify_top_level_url(&spec_nav, nav_url, true),
                            NavigationDecision::AllowBlank | NavigationDecision::AllowHttps
                        )
                    });

            if let Some(ref tz) = timezone {
                builder =
                    builder.initialization_script(platform::build_timezone_override_init_js(tz));
            }

            #[cfg(target_os = "macos")]
            {
                let _ = &profile_dir;
                builder = builder
          .data_store_identifier(*parsed_uuid.as_bytes())
          .user_agent("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15");
            }

            #[cfg(not(target_os = "macos"))]
            {
                let _ = &parsed_uuid;
                builder = builder.data_directory(profile_dir.clone());
            }

            #[cfg(windows)]
            if let Some(ref upstream) = proxy_url {
                let effective = crate::proxy_bridge::resolve_local_http_proxy(upstream)?;
                builder = if effective.port().is_some() {
                    builder.proxy_url(effective)
                } else {
                    builder
                        .additional_browser_args(&platform::windows_proxy_browser_args(&effective))
                };
            }

            let popup = builder
                .build()
                .map_err(|err| format!("打开小豆官方认证窗口失败: {err}"))?;
            let _ = popup.show();
            let _ = popup.set_focus();

            #[cfg(target_os = "macos")]
            if let Some(wv) = app.get_webview(&label) {
                let _ = platform::configure_desktop_proxy(&wv, proxy_url.clone()).await;
            }

            #[cfg(not(target_os = "macos"))]
            let _ = &proxy_url;

            let mgr = Arc::clone(self);
            let app_bg = app.clone();
            let label_bg = label.clone();
            let key_bg = key.clone();
            tauri::async_runtime::spawn(async move {
                for _ in 0..500 {
                    // v34：小豆浏览器登录轮询间隔由固定 1200ms 改为带随机浮动的 850–1550ms
                    tokio::time::sleep(std::time::Duration::from_millis(
                        crate::protocol_client::jitter_around_ms(1200, 350),
                    ))
                    .await;
                    if app_bg.get_webview_window(&label_bg).is_none() {
                        break;
                    }
                    #[cfg(windows)]
                    let cookie_hdr_opt = if let Some(wv) = app_bg.get_webview(&label_bg) {
                        if let Ok(doubao_url) = Url::parse("https://www.doubao.com/") {
                            Self::read_windows_webview_cookies(wv, doubao_url)
                                .await
                                .ok()
                                .map(|(h, _)| h)
                        } else {
                            None
                        }
                    } else {
                        mgr.read_xiaodou_cookie_header_for_key(&app_bg, &key_bg)
                            .await
                            .ok()
                    };
                    #[cfg(not(windows))]
                    let cookie_hdr_opt = mgr
                        .read_xiaodou_cookie_header_for_key(&app_bg, &key_bg)
                        .await
                        .ok();

                    if let Some(hdr) = cookie_hdr_opt {
                        if crate::protocol_xiaodou::extract_xiaodou_session(&hdr).is_some() {
                            if let Some(w) = app_bg.get_webview_window(&label_bg) {
                                let _ = w.close();
                            }
                            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                            let _ = mgr
                                .refresh_lightweight_account_status(&app_bg, key_bg.clone(), true)
                                .await;
                            break;
                        }
                    }
                }
            });

            return Ok(self.get_snapshot().await);
        }

        #[cfg(mobile)]
        {
            let _ = (parsed_uuid, profile_dir);
            let caps = crate::platform::mobile::check_capabilities(app).await?;
            if !caps.multi_profile_supported {
                return Err("当前设备系统 WebView 不支持独立会话隔离".to_string());
            }
            let resolved_mobile_proxy = proxy_url
                .as_ref()
                .map(crate::proxy_bridge::resolve_local_http_proxy)
                .transpose()?
                .map(|url| platform::format_account_proxy(&url));
            let expected_seq = self.current_seq.fetch_add(1, Ordering::SeqCst) + 1;
            let view_instance_id = self.view_counter.fetch_add(1, Ordering::SeqCst);
            let desktop_bridge_script = {
                let mut locked = self.inner.lock().await;
                locked.active_slot = Some(ActiveSessionSlot {
                    account_key: key.clone(),
                    view_instance_id,
                    switch_seq: expected_seq,
                    committed: false,
                });
                let remote_hosts = Self::collect_online_remote_control_hosts(&locked);
                if remote_hosts.is_empty() {
                    None
                } else {
                    Some(
                        crate::desktop_tools::build_mobile_webview_desktop_bridge_js(&remote_hosts),
                    )
                }
            };
            let timezone_init_script = Self::build_mobile_session_init_script(
                timezone.as_deref(),
                self.auto_approve.load(Ordering::SeqCst),
            );
            let payload = crate::platform::mobile::OpenMobileAccountPayload {
                provider_id: account.provider_id.as_str().to_string(),
                provider_name: spec.info.short_name,
                uuid: account.uuid.clone(),
                alias: account.alias.clone(),
                auto_alias: account.auto_alias,
                entry_url: sso_url.to_string(),
                allowed_hosts: spec.allowed_hosts,
                proxy_url: resolved_mobile_proxy,
                timezone,
                timezone_init_script,
                desktop_bridge_script,
                switch_seq: expected_seq,
                view_instance_id,
                is_cold_start: false,
            };
            if let Err(err) = crate::platform::mobile::open_account_session(app, payload).await {
                let mut locked = self.inner.lock().await;
                if locked.active_slot.as_ref().is_some_and(|s| {
                    s.switch_seq == expected_seq && s.view_instance_id == view_instance_id
                }) {
                    locked.active_slot = None;
                }
                return Err(format!("打开小豆官方认证页失败: {err}"));
            }

            let mgr = Arc::clone(self);
            let app_bg = app.clone();
            let key_bg = key.clone();
            tauri::async_runtime::spawn(async move {
                for _ in 0..400 {
                    // v34：小豆移动端认证轮询间隔由固定 1500ms 改为带随机浮动的 1100–1900ms
                    tokio::time::sleep(std::time::Duration::from_millis(
                        crate::protocol_client::jitter_around_ms(1500, 400),
                    ))
                    .await;
                    let still_active = {
                        let locked = mgr.inner.lock().await;
                        locked.active_slot.as_ref().is_some_and(|s| {
                            s.switch_seq == expected_seq && s.view_instance_id == view_instance_id
                        })
                    };
                    if !still_active {
                        break;
                    }
                    if let Ok(hdr) = mgr
                        .read_xiaodou_cookie_header_for_key(&app_bg, &key_bg)
                        .await
                    {
                        if crate::protocol_xiaodou::extract_xiaodou_session(&hdr).is_some() {
                            let _ = crate::platform::mobile::close_active_session(
                                &app_bg,
                                expected_seq,
                            )
                            .await;
                            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                            let _ = mgr
                                .refresh_lightweight_account_status(&app_bg, key_bg.clone(), true)
                                .await;
                            break;
                        }
                    }
                }
            });

            return Ok(self.get_snapshot().await);
        }

        #[cfg(not(any(desktop, mobile)))]
        {
            let _ = (
                app,
                parsed_uuid,
                sso_url,
                spec,
                proxy_url,
                timezone,
                profile_dir,
                account,
            );
            Err("当前平台不支持打开小豆认证窗口".to_string())
        }
    }

    pub async fn check_xiaodou_login_status(
        self: &Arc<Self>,
        app: &AppHandle,
        raw_uuid: &str,
    ) -> Result<ManagerSnapshot, String> {
        let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
        let key = AccountKey {
            provider_id: ProviderId::xiaodou(),
            uuid,
        };
        self.refresh_lightweight_account_status(app, key, true)
            .await
    }

    pub(super) fn cancel_pending_dot_oauth_for_uuid(&self, uuid: &str) {
        let mut guard = self.dot_oauth_pending.lock().unwrap();
        if guard.as_ref().is_some_and(|p| p.uuid == uuid) {
            if let Some(mut pending) = guard.take() {
                if let Some(tx) = pending.cancel_tx.take() {
                    let _ = tx.send(());
                }
            }
        }
        drop(guard);
        crate::fp_browser::close_auth_window(uuid);
    }

    pub(super) fn take_all_pending_dot_oauth(&self) {
        let mut guard = self.dot_oauth_pending.lock().unwrap();
        if let Some(mut pending) = guard.take() {
            if let Some(tx) = pending.cancel_tx.take() {
                let _ = tx.send(());
            }
        }
    }

    pub(super) async fn apply_dot_oauth_credentials(
        self: &Arc<Self>,
        app: &AppHandle,
        uuid: &str,
        creds: crate::protocol_dot::DotOAuthCredentials,
        notice_msg: &str,
    ) -> Result<ManagerSnapshot, String> {
        crate::fp_browser::close_auth_window(uuid);
        let key = AccountKey {
            provider_id: ProviderId::dot(),
            uuid: uuid.to_string(),
        };
        let (profile_dir, proxy_url, bound_thread_url) = {
            let locked = self.inner.lock().await;
            let Some(acc) = locked
                .store
                .accounts
                .iter()
                .find(|a| a.provider_id == key.provider_id && a.uuid == key.uuid)
            else {
                return Err("未找到对应的 ChatGPT Dot 账号".to_string());
            };
            let proxy_url = Self::resolve_account_effective_proxy(&locked.store, acc)?;
            let bound_thread_url = locked
                .store
                .cue_direct_chats
                .iter()
                .find(|c| {
                    c.provider_id.as_ref().unwrap_or(&ProviderId::cue()) == &key.provider_id
                        && c.account_uuid == uuid
                })
                .and_then(|c| c.thread_url.clone());
            (
                locked.app_data_dir.join("profiles").join(uuid),
                proxy_url,
                bound_thread_url,
            )
        };

        crate::protocol_dot::save_oauth_credentials(&profile_dir, &creds)?;
        let sess = creds.to_session_info().with_profile_dir(&profile_dir);
        let (dot_avatar, dot_quota) = tokio::join!(
            crate::protocol_dot::fetch_dot_avatar_data_url(
                proxy_url.as_ref(),
                &sess,
                bound_thread_url.as_deref(),
            ),
            crate::protocol_dot::fetch_dot_quota(proxy_url.as_ref(), &sess),
        );
        let resolved_id = sess.email.or(sess.display_name);

        {
            let mut locked = self.inner.lock().await;
            if locked.dot_browser_waiting_uuid.as_deref() == Some(uuid) {
                locked.dot_browser_waiting_uuid = None;
                locked.dot_oauth_authorize_url = None;
            }
            if let Some(target) = locked
                .store
                .accounts
                .iter_mut()
                .find(|a| a.provider_id == key.provider_id && a.uuid == key.uuid)
            {
                target.auth_updated_at_ms = now_ms();
            }
            locked.persist_or_notify(MessageWrites::Unchanged);
        }
        self.mark_store_dirty();
        self.schedule_auth_cloud_push(app);

        let _ = self
            .apply_detected_metadata(
                app,
                key,
                0,
                resolved_id,
                None,
                dot_avatar.or(sess.avatar_url),
                dot_quota.summary,
                dot_quota.remaining_percent,
                dot_quota.detail,
            )
            .await;

        let snap = {
            let mut locked = self.inner.lock().await;
            locked.notice = Some(notice_msg.to_string());
            Self::snapshot_from_locked(&locked)
        };
        self.emit_snapshot(app, &snap);
        Ok(snap)
    }

    pub(super) fn format_dot_oauth_callback_html(ok: bool, title: &str, detail: &str) -> String {
        let accent = if ok { "#10a37f" } else { "#ef4444" };
        let safe_title = title
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let safe_detail = detail
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        format!(
      "<!doctype html><html><head><meta charset=\"utf-8\"><title>{safe_title}</title><style>body{{font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',sans-serif;background:#f8fafc;color:#0f172a;display:flex;align-items:center;justify-content:center;min-height:100vh;margin:0;padding:20px}}.card{{background:#fff;border:1px solid #e2e8f0;border-radius:14px;padding:24px 28px;max-width:420px;box-shadow:0 10px 30px rgba(15,23,42,.08);text-align:center}}.dot{{width:12px;height:12px;border-radius:999px;background:{accent};display:inline-block;margin-bottom:10px}}h1{{font-size:18px;margin:0 0 8px}}p{{font-size:13.5px;color:#475569;line-height:1.5;margin:0}}</style></head><body><div class=\"card\"><span class=\"dot\"></span><h1>{safe_title}</h1><p>{safe_detail}</p></div></body></html>"
    )
    }

    pub async fn start_dot_browser_login(
        self: &Arc<Self>,
        app: &AppHandle,
        raw_uuid: &str,
    ) -> Result<ManagerSnapshot, String> {
        let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
        let proxy_url = {
            let locked = self.inner.lock().await;
            let acc = locked
                .store
                .accounts
                .iter()
                .find(|a| a.provider_id.is_dot() && a.uuid == uuid)
                .ok_or_else(|| "未找到对应的 ChatGPT Dot 账号".to_string())?;
            Self::resolve_account_effective_proxy(&locked.store, acc)?
        };

        self.take_all_pending_dot_oauth();

        let mut listener_opt: Option<(tokio::net::TcpListener, u16)> = None;
        let mut last_bind_err = String::new();
        for port in crate::protocol_dot::DOT_OAUTH_PORTS {
            match tokio::net::TcpListener::bind(("127.0.0.1", port)).await {
                Ok(l) => {
                    listener_opt = Some((l, port));
                    break;
                }
                Err(e) => {
                    last_bind_err = format!("127.0.0.1:{port}: {e}");
                }
            }
        }
        let (listener, port) = listener_opt.ok_or_else(|| {
      format!("无法监听本机 OAuth 回调端口 (1455/1457)，请先关闭占用端口的程序（如 Codex CLI）后重试：{last_bind_err}")
    })?;

        let redirect_uri = format!(
            "http://localhost:{port}{}",
            crate::protocol_dot::DOT_OAUTH_CALLBACK_PATH
        );
        let (code_verifier, code_challenge) = crate::protocol_dot::generate_pkce_pair();
        let oauth_state = crate::protocol_dot::generate_oauth_state();
        let auth_url = crate::protocol_dot::build_oauth_authorize_url(
            &redirect_uri,
            &code_challenge,
            &oauth_state,
        );

        let (cancel_tx, mut cancel_rx) = tokio::sync::oneshot::channel::<()>();
        {
            let mut guard = self.dot_oauth_pending.lock().unwrap();
            *guard = Some(DotOAuthPending {
                uuid: uuid.clone(),
                state: oauth_state.clone(),
                code_verifier: code_verifier.clone(),
                redirect_uri: redirect_uri.clone(),
                auth_url: auth_url.clone(),
                cancel_tx: Some(cancel_tx),
            });
        }

        let snap = {
            let mut locked = self.inner.lock().await;
            locked.dot_browser_waiting_uuid = Some(uuid.clone());
            locked.dot_oauth_authorize_url = Some(auth_url.clone());
            locked.notice = None;
            Self::snapshot_from_locked(&locked)
        };
        self.emit_snapshot(app, &snap);

        let mgr_task = Arc::clone(self);
        let app_task = app.clone();
        let uuid_task = uuid.clone();
        let expected_state = oauth_state.clone();
        let verifier_task = code_verifier.clone();
        let redirect_task = redirect_uri.clone();
        let proxy_task = proxy_url.clone();
        tauri::async_runtime::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(600);
            loop {
                let accept_res = tokio::select! {
                  _ = &mut cancel_rx => break,
                  _ = tokio::time::sleep_until(deadline) => {
                    {
                      let mut guard = mgr_task.dot_oauth_pending.lock().unwrap();
                      if guard.as_ref().is_some_and(|p| p.uuid == uuid_task && p.state == expected_state) {
                        *guard = None;
                      }
                    }
                    let mut locked = mgr_task.inner.lock().await;
                    if locked.dot_browser_waiting_uuid.as_deref() == Some(uuid_task.as_str()) {
                      locked.dot_browser_waiting_uuid = None;
                      locked.dot_oauth_authorize_url = None;
                      locked.notice = Some("OpenAI 浏览器授权等待超时（10 分钟），可重新点击登录".to_string());
                      let s = Self::snapshot_from_locked(&locked);
                      drop(locked);
                      mgr_task.emit_snapshot(&app_task, &s);
                    }
                    crate::fp_browser::close_auth_window(&uuid_task);
                    break;
                  }
                  res = listener.accept() => res,
                };
                let Ok((mut stream, _)) = accept_res else {
                    break;
                };
                let mut buf = [0u8; 8192];
                let Ok(n) = stream.read(&mut buf).await else {
                    continue;
                };
                if n == 0 {
                    continue;
                }
                let req_text = String::from_utf8_lossy(&buf[..n]);
                let first_line = req_text.lines().next().unwrap_or("");
                let req_target = first_line.split_whitespace().nth(1).unwrap_or("/");
                let Ok(parsed_req) = Url::parse(&format!("http://localhost:{port}{req_target}"))
                else {
                    let _ = stream
                        .write_all(
                            b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\nBad Request",
                        )
                        .await;
                    continue;
                };
                if parsed_req.path() != crate::protocol_dot::DOT_OAUTH_CALLBACK_PATH {
                    let _ = stream
                        .write_all(b"HTTP/1.1 404 Not Found\r\nConnection: close\r\n\r\n")
                        .await;
                    continue;
                }

                let mut code_opt: Option<String> = None;
                let mut state_opt: Option<String> = None;
                let mut err_opt: Option<String> = None;
                for (k, v) in parsed_req.query_pairs() {
                    if k == "code" && !v.trim().is_empty() {
                        code_opt = Some(v.trim().to_string());
                    } else if k == "state" && !v.trim().is_empty() {
                        state_opt = Some(v.trim().to_string());
                    } else if (k == "error_description" || k == "error") && !v.trim().is_empty() {
                        err_opt = Some(v.trim().to_string());
                    }
                }

                if let Some(err_msg) = err_opt {
                    let html =
                        Self::format_dot_oauth_callback_html(false, "OpenAI 授权未完成", &err_msg);
                    let resp = format!(
            "HTTP/1.1 400 Bad Request\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            html.len(),
            html
          );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                    let mut locked = mgr_task.inner.lock().await;
                    if locked.dot_browser_waiting_uuid.as_deref() == Some(uuid_task.as_str()) {
                        locked.dot_browser_waiting_uuid = None;
                        locked.dot_oauth_authorize_url = None;
                        locked.notice = Some(format!("OpenAI 授权失败: {err_msg}"));
                        let s = Self::snapshot_from_locked(&locked);
                        drop(locked);
                        mgr_task.emit_snapshot(&app_task, &s);
                    }
                    crate::fp_browser::close_auth_window(&uuid_task);
                    break;
                }

                let state_ok = state_opt.as_deref() == Some(expected_state.as_str());
                let Some(code) = code_opt.filter(|_| state_ok) else {
                    let html = Self::format_dot_oauth_callback_html(
                        false,
                        "授权校验失败",
                        "回调缺少授权码或 state 不匹配，请返回「Alan」重新发起登录。",
                    );
                    let resp = format!(
            "HTTP/1.1 400 Bad Request\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            html.len(),
            html
          );
                    let _ = stream.write_all(resp.as_bytes()).await;
                    let _ = stream.shutdown().await;
                    continue;
                };

                let exchange_res = crate::protocol_dot::exchange_oauth_code(
                    proxy_task.as_ref(),
                    &code,
                    &verifier_task,
                    &redirect_task,
                )
                .await;
                match exchange_res {
                    Ok(creds) => {
                        let html = Self::format_dot_oauth_callback_html(
                            true,
                            "授权成功，可关闭此标签页",
                            "已完成 ChatGPT Dot 凭据同步，请返回「Alan」继续对话。",
                        );
                        let resp = format!(
              "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
              html.len(),
              html
            );
                        let _ = stream.write_all(resp.as_bytes()).await;
                        let _ = stream.shutdown().await;
                        {
                            let mut guard = mgr_task.dot_oauth_pending.lock().unwrap();
                            if guard
                                .as_ref()
                                .is_some_and(|p| p.uuid == uuid_task && p.state == expected_state)
                            {
                                *guard = None;
                            }
                        }
                        let _ = mgr_task
                            .apply_dot_oauth_credentials(
                                &app_task,
                                &uuid_task,
                                creds,
                                "ChatGPT Dot 授权登录成功",
                            )
                            .await;
                        break;
                    }
                    Err(err) => {
                        let html =
                            Self::format_dot_oauth_callback_html(false, "换取登录凭据失败", &err);
                        let resp = format!(
              "HTTP/1.1 502 Bad Gateway\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
              html.len(),
              html
            );
                        let _ = stream.write_all(resp.as_bytes()).await;
                        let _ = stream.shutdown().await;
                        let mut locked = mgr_task.inner.lock().await;
                        if locked.dot_browser_waiting_uuid.as_deref() == Some(uuid_task.as_str()) {
                            locked.dot_browser_waiting_uuid = None;
                            locked.dot_oauth_authorize_url = None;
                            locked.notice = Some(err);
                            let s = Self::snapshot_from_locked(&locked);
                            drop(locked);
                            mgr_task.emit_snapshot(&app_task, &s);
                        }
                        break;
                    }
                }
            }
        });

        #[cfg(desktop)]
        {
            let open_url = auth_url.clone();
            self.open_account_auth_browser(app, &uuid, open_url, None)
                .await?;
        }
        #[cfg(mobile)]
        {
            if let Err(err) = platform::mobile::open_external_url(app, &auth_url).await {
                return Err(err);
            }
        }

        Ok(self.get_snapshot().await)
    }

    pub async fn cancel_dot_browser_login(
        &self,
        app: &AppHandle,
        raw_uuid: &str,
    ) -> Result<ManagerSnapshot, String> {
        let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
        self.cancel_pending_dot_oauth_for_uuid(&uuid);
        let snap = {
            let mut locked = self.inner.lock().await;
            if locked.dot_browser_waiting_uuid.as_deref() == Some(uuid.as_str()) {
                locked.dot_browser_waiting_uuid = None;
                locked.dot_oauth_authorize_url = None;
            }
            Self::snapshot_from_locked(&locked)
        };
        self.emit_snapshot(app, &snap);
        Ok(snap)
    }

    pub async fn complete_dot_oauth_callback(
        self: &Arc<Self>,
        app: &AppHandle,
        raw_uuid: &str,
        raw_input: &str,
    ) -> Result<ManagerSnapshot, String> {
        let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
        let proxy_url = {
            let locked = self.inner.lock().await;
            let acc = locked
                .store
                .accounts
                .iter()
                .find(|a| a.provider_id.is_dot() && a.uuid == uuid)
                .ok_or_else(|| "未找到对应的 ChatGPT Dot 账号".to_string())?;
            Self::resolve_account_effective_proxy(&locked.store, acc)?
        };
        let parsed = crate::protocol_dot::parse_manual_callback_input(raw_input)?;
        let creds = match parsed {
            crate::protocol_dot::DotManualCallbackInput::AccessToken(token) => {
                crate::protocol_dot::credentials_from_tokens(token, None, None, None)
            }
            crate::protocol_dot::DotManualCallbackInput::AuthCode { code, state } => {
                let pending = {
                    let guard = self.dot_oauth_pending.lock().unwrap();
                    guard.as_ref().filter(|p| p.uuid == uuid).map(|p| {
                        (
                            p.state.clone(),
                            p.code_verifier.clone(),
                            p.redirect_uri.clone(),
                        )
                    })
                }
                .ok_or_else(|| {
                    "当前没有进行中的 OAuth 授权会话，请先点击「打开系统浏览器登录」".to_string()
                })?;
                if let Some(ref st) = state {
                    if st != &pending.0 {
                        return Err(
                            "回调链接中的 state 与当前授权会话不匹配，请使用本次打开的链接"
                                .to_string(),
                        );
                    }
                }
                crate::protocol_dot::exchange_oauth_code(
                    proxy_url.as_ref(),
                    &code,
                    &pending.1,
                    &pending.2,
                )
                .await?
            }
        };
        self.cancel_pending_dot_oauth_for_uuid(&uuid);
        self.apply_dot_oauth_credentials(app, &uuid, creds, "已导入 ChatGPT Dot 授权凭据")
            .await
    }

    pub async fn logout_dot_account(
        self: &Arc<Self>,
        app: &AppHandle,
        raw_uuid: &str,
    ) -> Result<ManagerSnapshot, String> {
        if let Some(uuid) = normalize_uuid(raw_uuid) {
            self.cancel_pending_dot_oauth_for_uuid(&uuid);
        }
        self.clear_account_data(app, "dot", raw_uuid).await
    }

    pub(super) fn cancel_pending_gemini_browser_login(&self) {
        let mut guard = self
            .gemini_browser_pending
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut cancelled_uuid: Option<String> = None;
        if let Some(mut pending) = guard.take() {
            cancelled_uuid = Some(pending.uuid.clone());
            if let Some(tx) = pending.cancel_tx.take() {
                let _ = tx.send(());
            }
        }
        drop(guard);
        if let Some(u) = cancelled_uuid {
            crate::fp_browser::close_auth_window(&u);
        }
    }

    pub(super) fn cancel_pending_gemini_browser_login_for_uuid(&self, uuid: &str) {
        let mut guard = self
            .gemini_browser_pending
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if guard.as_ref().is_some_and(|p| p.uuid == uuid) {
            if let Some(mut pending) = guard.take() {
                if let Some(tx) = pending.cancel_tx.take() {
                    let _ = tx.send(());
                }
            }
        }
        drop(guard);
        crate::fp_browser::close_auth_window(uuid);
    }

    pub async fn start_gemini_browser_login(
        self: &Arc<Self>,
        app: &AppHandle,
        raw_uuid: &str,
    ) -> Result<ManagerSnapshot, String> {
        let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
        #[cfg(not(desktop))]
        {
            let _ = (app, uuid);
            return Err("移动端暂不支持自动拉起外部浏览器，请展开下方导入 Cookie 接入".to_string());
        }
        #[cfg(desktop)]
        {
            let profile_dir = {
                let locked = self.inner.lock().await;
                let _acc = locked
                    .store
                    .accounts
                    .iter()
                    .find(|a| a.provider_id.is_gemini() && a.uuid == uuid)
                    .ok_or_else(|| "未找到对应的 Gemini 账号".to_string())?;
                locked.app_data_dir.join("profiles").join(&uuid)
            };

            self.cancel_pending_gemini_browser_login();

            let mut monitor =
        crate::protocol_gemini::desktop_browser_login::SystemBrowserLoginMonitor::capture_baseline()
          .await;
            let login_url =
                crate::protocol_gemini::desktop_browser_login::GEMINI_BROWSER_LOGIN_URL.to_string();

            let mut bridge_tab_id: Option<i64> = None;
            let mut bridge_open_notice: Option<String> = None;
            if self.browser_bridge.has_connected_client() {
                match self.browser_bridge.gemini_open_login(&login_url).await {
                    Ok(tid) => {
                        bridge_tab_id = Some(tid);
                    }
                    Err(err) => {
                        bridge_open_notice = Some(err);
                    }
                }
            }

            if bridge_tab_id.is_none() {
                let open_url = login_url.clone();
                self.open_account_auth_browser(app, &uuid, open_url, Some(profile_dir.as_path()))
                    .await?;
            }

            let can_auto_monitor = bridge_tab_id.is_some()
                || self.browser_bridge.has_connected_client()
                || monitor.has_monitorable_browsers();

            let (cancel_tx, mut cancel_rx) = tokio::sync::oneshot::channel::<()>();
            {
                let mut guard = self
                    .gemini_browser_pending
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                *guard = Some(GeminiBrowserLoginPending {
                    uuid: uuid.clone(),
                    cancel_tx: Some(cancel_tx),
                });
            }

            let snap = {
                let mut locked = self.inner.lock().await;
                locked.gemini_browser_waiting_uuid = Some(uuid.clone());
                locked.notice = if let Some(msg) = bridge_open_notice {
                    Some(msg)
                } else if can_auto_monitor {
                    None
                } else {
                    Some("已在系统默认浏览器打开 Google 账号选择页；macOS 限制第三方应用直接读取 Chrome 目录，请启用「Alan浏览器伴侣」扩展以自动回填 Cookie，或登录后点击下方「手动粘贴 Cookie」".to_string())
                };
                Self::snapshot_from_locked(&locked)
            };
            self.emit_snapshot(app, &snap);

            let mgr_task = Arc::clone(self);
            let app_task = app.clone();
            let uuid_task = uuid.clone();
            tauri::async_runtime::spawn(async move {
                let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(600);
                let mut import_failures: u8 = 0;
                let mut wait_psidts_rounds: u8 = 0;
                let mut bridge_poll_err_notified = false;
                loop {
                    tokio::select! {
                      _ = &mut cancel_rx => {
                        break;
                      }
                      _ = tokio::time::sleep(std::time::Duration::from_millis(1200)) => {
                        if tokio::time::Instant::now() >= deadline {
                          {
                            let mut guard = mgr_task.gemini_browser_pending.lock().unwrap_or_else(|e| e.into_inner());
                            if guard.as_ref().is_some_and(|p| p.uuid == uuid_task) {
                              *guard = None;
                            }
                          }
                          let snap_timeout = {
                            let mut locked = mgr_task.inner.lock().await;
                            if locked.gemini_browser_waiting_uuid.as_deref() == Some(uuid_task.as_str()) {
                              locked.gemini_browser_waiting_uuid = None;
                            }
                            locked.notice = Some("等待系统浏览器 Gemini 登录超时，请重新点击登录或手动粘贴 Cookie".to_string());
                            Self::snapshot_from_locked(&locked)
                          };
                          crate::fp_browser::close_auth_window(&uuid_task);
                          mgr_task.emit_snapshot(&app_task, &snap_timeout);
                          break;
                        }

                        let mut captured_opt = None;
                        if bridge_tab_id.is_some() || mgr_task.browser_bridge.has_connected_client() {
                          match mgr_task.browser_bridge.gemini_poll_login(bridge_tab_id).await {
                            Ok(crate::browser_bridge::GeminiBridgePollResult::Captured(c)) => {
                              captured_opt = Some(c);
                            }
                            Ok(crate::browser_bridge::GeminiBridgePollResult::TabClosed) => {
                              bridge_tab_id = None;
                            }
                            Ok(crate::browser_bridge::GeminiBridgePollResult::Pending) => {}
                            Err(err) => {
                              if !bridge_poll_err_notified && !monitor.has_monitorable_browsers() {
                                bridge_poll_err_notified = true;
                                let snap_warn = {
                                  let mut locked = mgr_task.inner.lock().await;
                                  locked.notice = Some(err);
                                  Self::snapshot_from_locked(&locked)
                                };
                                mgr_task.emit_snapshot(&app_task, &snap_warn);
                              }
                            }
                          }
                        }

                        if captured_opt.is_none() {
                          match monitor.poll().await {
                            Ok(Some(c)) => {
                              captured_opt = Some(c);
                            }
                            Ok(None) => {}
                            Err(err) => {
                              if !mgr_task.browser_bridge.has_connected_client() {
                                {
                                  let mut guard = mgr_task.gemini_browser_pending.lock().unwrap_or_else(|e| e.into_inner());
                                  if guard.as_ref().is_some_and(|p| p.uuid == uuid_task) {
                                    *guard = None;
                                  }
                                }
                                let snap_err = {
                                  let mut locked = mgr_task.inner.lock().await;
                                  if locked.gemini_browser_waiting_uuid.as_deref() == Some(uuid_task.as_str()) {
                                    locked.gemini_browser_waiting_uuid = None;
                                  }
                                  locked.notice = Some(err);
                                  Self::snapshot_from_locked(&locked)
                                };
                                crate::fp_browser::close_auth_window(&uuid_task);
                                mgr_task.emit_snapshot(&app_task, &snap_err);
                                break;
                              }
                            }
                          }
                        }

                        let Some(captured) = captured_opt else {
                          continue;
                        };

                        if !crate::protocol_gemini::desktop_browser_login::cookies_json_has_psidts(&captured.cookies_json)
                          && wait_psidts_rounds < 2
                        {
                          wait_psidts_rounds = wait_psidts_rounds.saturating_add(1);
                          tokio::time::sleep(std::time::Duration::from_millis(
                            crate::protocol_client::jitter_around_ms(1500, 350),
                          ))
                          .await;
                          continue;
                        }

                        crate::protocol_gemini::save_persisted_auth_user_for_psid(
                          &profile_dir,
                          &captured.psid,
                          captured.auth_user,
                        );

                        match mgr_task
                          .import_account_cookies(&app_task, "gemini", &uuid_task, &captured.cookies_json)
                          .await
                        {
                          Ok(mut imported_snap) => {
                            let is_authed = imported_snap
                              .accounts
                              .iter()
                              .find(|a| a.provider_id.is_gemini() && a.uuid == uuid_task)
                              .is_some_and(|a| a.auth_state == AuthState::Authenticated);
                            if is_authed {
                              {
                                let mut guard = mgr_task.gemini_browser_pending.lock().unwrap_or_else(|e| e.into_inner());
                                if guard.as_ref().is_some_and(|p| p.uuid == uuid_task) {
                                  *guard = None;
                                }
                              }
                              imported_snap = {
                                let mut locked = mgr_task.inner.lock().await;
                                if locked.gemini_browser_waiting_uuid.as_deref() == Some(uuid_task.as_str()) {
                                  locked.gemini_browser_waiting_uuid = None;
                                }
                                locked.notice = Some("已从系统浏览器自动导入 Gemini 登录凭据".to_string());
                                Self::snapshot_from_locked(&locked)
                              };
                              crate::fp_browser::close_auth_window(&uuid_task);
                              mgr_task.emit_snapshot(&app_task, &imported_snap);
                              break;
                            }
                            import_failures = import_failures.saturating_add(1);
                            if import_failures >= 3 {
                              {
                                let mut guard = mgr_task.gemini_browser_pending.lock().unwrap_or_else(|e| e.into_inner());
                                if guard.as_ref().is_some_and(|p| p.uuid == uuid_task) {
                                  *guard = None;
                                }
                              }
                              let snap_fail = {
                                let mut locked = mgr_task.inner.lock().await;
                                if locked.gemini_browser_waiting_uuid.as_deref() == Some(uuid_task.as_str()) {
                                  locked.gemini_browser_waiting_uuid = None;
                                }
                                Self::snapshot_from_locked(&locked)
                              };
                              crate::fp_browser::close_auth_window(&uuid_task);
                              mgr_task.emit_snapshot(&app_task, &snap_fail);
                              break;
                            }
                          }
                          Err(err) => {
                            import_failures = import_failures.saturating_add(1);
                            if import_failures >= 3 {
                              {
                                let mut guard = mgr_task.gemini_browser_pending.lock().unwrap_or_else(|e| e.into_inner());
                                if guard.as_ref().is_some_and(|p| p.uuid == uuid_task) {
                                  *guard = None;
                                }
                              }
                              let snap_err = {
                                let mut locked = mgr_task.inner.lock().await;
                                if locked.gemini_browser_waiting_uuid.as_deref() == Some(uuid_task.as_str()) {
                                  locked.gemini_browser_waiting_uuid = None;
                                }
                                locked.notice = Some(format!("Gemini 自动回填 Cookie 失败: {err}"));
                                Self::snapshot_from_locked(&locked)
                              };
                              crate::fp_browser::close_auth_window(&uuid_task);
                              mgr_task.emit_snapshot(&app_task, &snap_err);
                              break;
                            }
                          }
                        }
                      }
                    }
                }
            });

            Ok(snap)
        }
    }

    pub async fn cancel_gemini_browser_login(
        &self,
        app: &AppHandle,
        raw_uuid: &str,
    ) -> Result<ManagerSnapshot, String> {
        let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
        self.cancel_pending_gemini_browser_login_for_uuid(&uuid);
        let snap = {
            let mut locked = self.inner.lock().await;
            if locked.gemini_browser_waiting_uuid.as_deref() == Some(uuid.as_str()) {
                locked.gemini_browser_waiting_uuid = None;
            }
            Self::snapshot_from_locked(&locked)
        };
        self.emit_snapshot(app, &snap);
        Ok(snap)
    }

    /// v35.3：「我已登录，同步 Cookie / 切协议」——不重开 / 不重启 / 不关闭任何独立浏览器窗口，
    /// 直接在后台只读读取该账号 Moltskin 浏览器资料目录（协议授权窗口 account-<uuid> 与账号独立窗口 profiles/<uuid>/fp-chromium）
    /// 里的最新 Cookie，立即用平台接口做登录态探测：
    /// - 已登录成功：把 Cookie 合并回写账号存储 + 协议 Cookie 缓存，标记为已登录，并自动切入协议界面
    ///   （Cue 走 apply_cue_token_and_verify；Hark / Muse 自动切到协议模式；Dot / Gemini / 小豆 直接亮登录态）；
    /// - 未登录：不改账号状态，返回清晰的内联提示。
    pub async fn sync_login_cookies_and_probe(
        self: &Arc<Self>,
        app: &AppHandle,
        raw_provider: &str,
        raw_uuid: &str,
    ) -> Result<LoginCookieSyncResult, String> {
        // v35.4（M3）：iOS 端纯协议单锁——绝不提供网页 / 资料目录 Cookie 读取入口，立即返回统一提示。
        if cfg!(target_os = "ios") {
            return Err(crate::platform::IOS_PROTOCOL_ONLY_MESSAGE.to_string());
        }
        // v35.4（M3）：非 Windows 平台没有 Moltskin 资料目录 Cookie 读取 / DPAPI 解密能力，直接报错不重试。
        #[cfg(not(windows))]
        {
            return Err("「我已登录，同步 Cookie / 切协议」仅支持 Windows 桌面端".to_string());
        }
        let provider_id =
            ProviderId::parse(raw_provider).ok_or_else(|| "无效的服务标识".to_string())?;
        let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
        let key = AccountKey {
            provider_id: provider_id.clone(),
            uuid: uuid.clone(),
        };
        let protocol_capable = provider_id.is_cue()
            || provider_id.is_hark()
            || provider_id.is_muse()
            || provider_id.is_dot()
            || provider_id.is_gemini()
            || provider_id.is_xiaodou();
        if !protocol_capable {
            return Err("该账号不支持协议登录态探测".to_string());
        }
        let (proxy_url, profile_dir, entry_url, bound_thread_url) = {
            let locked = self.inner.lock().await;
            let acc = locked
                .store
                .accounts
                .iter()
                .find(|a| a.provider_id == key.provider_id && a.uuid == key.uuid)
                .ok_or_else(|| "未找到对应的账号记录".to_string())?;
            let proxy_url = Self::resolve_account_effective_proxy(&locked.store, acc)?;
            let spec =
                resolve_provider(&provider_id).ok_or_else(|| "未找到对应的服务配置".to_string())?;
            let bound_thread_url = locked
                .store
                .cue_direct_chats
                .iter()
                .find(|c| {
                    c.provider_id.as_ref().unwrap_or(&ProviderId::cue()) == &key.provider_id
                        && c.account_uuid == key.uuid
                })
                .and_then(|c| c.thread_url.clone());
            (
                proxy_url,
                locked.app_data_dir.join("profiles").join(&uuid),
                spec.info.entry_url.clone(),
                bound_thread_url,
            )
        };

        let dot_oauth_ready =
            provider_id.is_dot() && crate::protocol_dot::has_oauth_credentials(&profile_dir);
        let mut cookie_header = String::new();
        let mut cookie_specs: Vec<platform::ImportedCookieSpec> = Vec::new();
        if !dot_oauth_ready {
            // 1) 后台只读读取 Moltskin 资料目录里的 Cookie；Chromium 的 Cookies SQLite 是批量刷盘的，
            // 登录刚完成时可能还没写盘，所以短暂重试几次（绝不接触/重开/关闭浏览器窗口）。
            let mut read_err = String::new();
            for attempt in 0..7u32 {
                match crate::fp_browser::read_login_cookies_from_disk(
                    &profile_dir,
                    &uuid,
                    provider_id.as_str(),
                    &entry_url,
                ) {
                    Ok((hdr, specs, _source)) => {
                        cookie_header = hdr;
                        cookie_specs = specs;
                        break;
                    }
                    Err(err) => {
                        read_err = err;
                        if attempt < 6 {
                            tokio::time::sleep(std::time::Duration::from_millis(350)).await;
                        }
                    }
                }
            }
            if cookie_header.trim().is_empty() {
                return Ok(LoginCookieSyncResult {
                    snapshot: self.get_snapshot().await,
                    logged_in: false,
                    message: format!(
            "尚未读取到登录 Cookie：{read_err}。请确认已在浏览器窗口完成登录，等几秒后再点一次。"
          ),
                });
            }
        }

        // 2) 立刻用最新 Cookie 做登录态探测（探测失败不改账号状态）。
        let cue_token = if provider_id.is_cue() {
            crate::protocol_cue::extract_cue_token(&cookie_header)
        } else {
            None
        };
        let probe: Result<LoginProbeMeta, String> = if provider_id.is_cue() {
            match cue_token.as_deref() {
        Some(token) => {
          crate::protocol_cue::register_cue_cookie_account(
            &format!("cue_session_id={token}; session_id={token}"),
            &uuid,
          );
          let header = format!("cue_session_id={token}; session_id={token}");
          match crate::protocol_cue::check_session(proxy_url.as_ref(), &header).await {
            crate::protocol_client::ProtocolOutcome::Ok(identity) => Ok(LoginProbeMeta {
              identity: identity.email.or(identity.name),
              avatar: identity.avatar,
              quota_text: identity.quota_text,
              quota_percent: identity.quota_percent,
              quota_detail: identity.quota_detail,
            }),
            crate::protocol_client::ProtocolOutcome::NeedsAuth(msg)
            | crate::protocol_client::ProtocolOutcome::FallbackWebView(msg) => Err(msg),
            crate::protocol_client::ProtocolOutcome::NeedsApproval { approval, .. } => {
              Err(approval.summary)
            }
          }
        }
        None => Err("未在浏览器 Cookie 中找到 Cue 登录凭据（cue_session_id），请确认已在授权窗口完成登录".to_string()),
      }
        } else if provider_id.is_hark() {
            match crate::protocol_hark::fetch_account_status(proxy_url.as_ref(), &cookie_header)
                .await
            {
                crate::protocol_client::ProtocolOutcome::Ok(st) => Ok(LoginProbeMeta {
                    identity: st.email.or(st.name),
                    avatar: None,
                    quota_text: st.quota_text,
                    quota_percent: st.quota_percent,
                    quota_detail: st.quota_detail,
                }),
                crate::protocol_client::ProtocolOutcome::NeedsAuth(msg)
                | crate::protocol_client::ProtocolOutcome::FallbackWebView(msg) => Err(msg),
                crate::protocol_client::ProtocolOutcome::NeedsApproval { approval, .. } => {
                    Err(approval.summary)
                }
            }
        } else if provider_id.is_muse() {
            match crate::protocol_muse::fetch_account_status(proxy_url.as_ref(), &cookie_header)
                .await
            {
                crate::protocol_client::ProtocolOutcome::Ok(st) => Ok(LoginProbeMeta {
                    identity: None,
                    avatar: None,
                    quota_text: st.quota_text,
                    quota_percent: st.quota_percent,
                    quota_detail: st.quota_detail,
                }),
                crate::protocol_client::ProtocolOutcome::NeedsAuth(msg)
                | crate::protocol_client::ProtocolOutcome::FallbackWebView(msg) => Err(msg),
                crate::protocol_client::ProtocolOutcome::NeedsApproval { approval, .. } => {
                    Err(approval.summary)
                }
            }
        } else if provider_id.is_xiaodou() {
            match crate::protocol_xiaodou::fetch_account_status(proxy_url.as_ref(), &cookie_header)
                .await
            {
                crate::protocol_client::ProtocolOutcome::Ok(st) => Ok(LoginProbeMeta {
                    identity: st.name.or(st.mobile),
                    avatar: st.avatar_url,
                    quota_text: st.quota_text,
                    quota_percent: st.quota_percent,
                    quota_detail: st.quota_detail,
                }),
                crate::protocol_client::ProtocolOutcome::NeedsAuth(msg)
                | crate::protocol_client::ProtocolOutcome::FallbackWebView(msg) => Err(msg),
                crate::protocol_client::ProtocolOutcome::NeedsApproval { approval, .. } => {
                    Err(approval.summary)
                }
            }
        } else if provider_id.is_gemini() {
            match crate::protocol_gemini::resolve_session_info(
                &profile_dir,
                &uuid,
                proxy_url.as_ref(),
                &cookie_header,
                true,
            )
            .await
            {
                crate::protocol_client::ProtocolOutcome::Ok(st) => Ok(LoginProbeMeta {
                    identity: st.email.or(st.display_name),
                    avatar: st.avatar_url,
                    quota_text: None,
                    quota_percent: None,
                    quota_detail: None,
                }),
                crate::protocol_client::ProtocolOutcome::NeedsAuth(msg)
                | crate::protocol_client::ProtocolOutcome::FallbackWebView(msg) => Err(msg),
                crate::protocol_client::ProtocolOutcome::NeedsApproval { approval, .. } => {
                    Err(approval.summary)
                }
            }
        } else {
            match crate::protocol_dot::resolve_session_info(
                &profile_dir,
                proxy_url.as_ref(),
                &cookie_header,
            )
            .await
            {
                crate::protocol_client::ProtocolOutcome::Ok(st) => {
                    let (dot_avatar, dot_quota) = tokio::join!(
                        crate::protocol_dot::fetch_dot_avatar_data_url(
                            proxy_url.as_ref(),
                            &st,
                            bound_thread_url.as_deref(),
                        ),
                        crate::protocol_dot::fetch_dot_quota(proxy_url.as_ref(), &st),
                    );
                    Ok(LoginProbeMeta {
                        identity: st.email.or(st.display_name),
                        avatar: dot_avatar.or(st.avatar_url),
                        quota_text: dot_quota.summary,
                        quota_percent: dot_quota.remaining_percent,
                        quota_detail: dot_quota.detail,
                    })
                }
                crate::protocol_client::ProtocolOutcome::NeedsAuth(msg)
                | crate::protocol_client::ProtocolOutcome::FallbackWebView(msg) => Err(msg),
                crate::protocol_client::ProtocolOutcome::NeedsApproval { approval, .. } => {
                    Err(approval.summary)
                }
            }
        };
        let meta = match probe {
            Ok(meta) => meta,
            Err(msg) => {
                return Ok(LoginCookieSyncResult {
                    snapshot: self.get_snapshot().await,
                    logged_in: false,
                    message: format!(
                        "尚未检测到登录成功：{msg}。请确认已在浏览器窗口完成登录后再点一次。"
                    ),
                });
            }
        };

        // 3) 已登录成功：Cue 走完整的 token 校验 + 回写（同时清理等待态、关闭授权窗、设置提示）。
        if provider_id.is_cue() {
            let token = cue_token.unwrap_or_default();
            match self.apply_cue_token_and_verify(app, &uuid, &token).await {
                Ok(snap) => {
                    let logged_in = snap
                        .accounts
                        .iter()
                        .find(|a| a.provider_id == key.provider_id && a.uuid == key.uuid)
                        .is_some_and(|a| a.auth_state == AuthState::Authenticated);
                    return Ok(LoginCookieSyncResult {
                        snapshot: snap,
                        logged_in,
                        message: if logged_in {
                            "已同步登录 Cookie，并切换到协议界面".to_string()
                        } else {
                            "Cookie 已同步，但 Cue 登录态校验未通过，请重试".to_string()
                        },
                    });
                }
                Err(err) => {
                    return Ok(LoginCookieSyncResult {
                        snapshot: self.get_snapshot().await,
                        logged_in: false,
                        message: format!("Cue 登录态校验未通过：{err}"),
                    });
                }
            }
        }

        // 4) 其余平台：合并回写 Cookie（只合并绝不清空）→ 标记已登录 → 写入协议请求头缓存 → 清理等待态并关闭授权窗。
        #[cfg(windows)]
        {
            let _ = self
                .sync_cookies_to_account(
                    app,
                    provider_id.as_str(),
                    &uuid,
                    cookie_specs.clone(),
                    false,
                )
                .await;
        }
        #[cfg(not(windows))]
        let _ = &cookie_specs;
        if !cookie_header.trim().is_empty() {
            crate::protocol_client::register_protocol_cookie_owner(&cookie_header, &uuid);
            if let Ok(mut cache) = self.windows_protocol_cookie_cache.lock() {
                cache.insert(key.clone(), (cookie_header.clone(), now_ms()));
            }
        }

        // v35.4（M6）：Hark / Muse 同步 Cookie 成功后，登录态写入 + lightweight_chat=true + 等待态清理 + 关闭授权窗
        // 全部合并在同一轮，期间绝不 emit 中间快照，最后只发一次 emit_snapshot，消除「先闪一下网页卡再切协议」。
        if provider_id.is_hark() || provider_id.is_muse() {
            let (became_authenticated, should_push_auth) = {
                let mut locked = self.inner.lock().await;
                let (_, became_authenticated, _needs_cookie_check, _fg_title, should_push_auth) =
                    Self::apply_detected_metadata_locked(
                        &mut locked,
                        &key,
                        0,
                        meta.identity.clone(),
                        None,
                        meta.avatar.clone(),
                        meta.quota_text.clone(),
                        meta.quota_percent,
                        meta.quota_detail.clone(),
                    );
                if let Some(acc) = locked
                    .store
                    .accounts
                    .iter_mut()
                    .find(|a| a.provider_id == key.provider_id && a.uuid == key.uuid)
                {
                    acc.lightweight_chat = true;
                }
                #[cfg(desktop)]
                {
                    if let Some(entry) = locked.warm_pool.remove(&key) {
                        Self::close_warm_entry(app, entry);
                    }
                    Self::apply_desktop_layout_locked(app, &locked);
                }
                locked.pending_open_urls.remove(&key);
                if locked.hark_browser_waiting_uuid.as_deref() == Some(uuid.as_str()) {
                    locked.hark_browser_waiting_uuid = None;
                }
                if locked.cue_browser_waiting_uuid.as_deref() == Some(uuid.as_str()) {
                    locked.cue_browser_waiting_uuid = None;
                }
                if locked.dot_browser_waiting_uuid.as_deref() == Some(uuid.as_str()) {
                    locked.dot_browser_waiting_uuid = None;
                    locked.dot_oauth_authorize_url = None;
                }
                if locked.gemini_browser_waiting_uuid.as_deref() == Some(uuid.as_str()) {
                    locked.gemini_browser_waiting_uuid = None;
                }
                // 登录态写入与 lightweight_chat=true 两次写盘合为一次持久化。
                locked.persist_or_notify(MessageWrites::Unchanged);
                self.mark_store_dirty();
                (became_authenticated, should_push_auth)
            };
            if became_authenticated {
                self.invalidate_windows_protocol_cookie_cache(&base_account_key(&key));
            }
            if should_push_auth {
                self.mark_store_dirty();
                self.schedule_auth_cloud_push(app);
            }
            if provider_id.is_hark() {
                self.clear_pending_hark_login(&uuid);
            } else {
                crate::fp_browser::close_auth_window(&uuid);
            }
            let snap = {
                let mut locked = self.inner.lock().await;
                locked.notice = Some("已同步登录 Cookie，并切换到协议界面".to_string());
                Self::snapshot_from_locked(&locked)
            };
            self.emit_snapshot(app, &snap);
            self.check_and_alert_account_health(app, &key).await;
            let logged_in = snap
                .accounts
                .iter()
                .find(|a| a.provider_id == key.provider_id && a.uuid == key.uuid)
                .is_some_and(|a| a.auth_state == AuthState::Authenticated);
            return Ok(LoginCookieSyncResult {
                snapshot: snap,
                logged_in,
                message: if logged_in {
                    "已同步登录 Cookie，并切换到协议界面".to_string()
                } else {
                    "Cookie 已同步，但登录态校验未通过，请重试".to_string()
                },
            });
        }

        let _ = self
            .apply_detected_metadata(
                app,
                key.clone(),
                0,
                meta.identity,
                None,
                meta.avatar,
                meta.quota_text,
                meta.quota_percent,
                meta.quota_detail,
            )
            .await;
        // 清理该账号的「等待授权登录」状态（Cue/Hark/Dot/Gemini）。
        {
            let mut locked = self.inner.lock().await;
            if locked.cue_browser_waiting_uuid.as_deref() == Some(uuid.as_str()) {
                locked.cue_browser_waiting_uuid = None;
            }
            if locked.hark_browser_waiting_uuid.as_deref() == Some(uuid.as_str()) {
                locked.hark_browser_waiting_uuid = None;
            }
            if locked.dot_browser_waiting_uuid.as_deref() == Some(uuid.as_str()) {
                locked.dot_browser_waiting_uuid = None;
                locked.dot_oauth_authorize_url = None;
            }
            if locked.gemini_browser_waiting_uuid.as_deref() == Some(uuid.as_str()) {
                locked.gemini_browser_waiting_uuid = None;
            }
            locked.persist_or_notify(MessageWrites::Unchanged);
            self.mark_store_dirty();
        }
        match provider_id.as_str() {
            "hark" => self.clear_pending_hark_login(&uuid),
            "cue" => self.clear_pending_cue_login(&uuid),
            "dot" => self.cancel_pending_dot_oauth_for_uuid(&uuid),
            "gemini" => self.cancel_pending_gemini_browser_login_for_uuid(&uuid),
            _ => crate::fp_browser::close_auth_window(&uuid),
        }

        let snap = {
            let mut locked = self.inner.lock().await;
            locked.notice = Some("已同步登录 Cookie，并切换到协议界面".to_string());
            Self::snapshot_from_locked(&locked)
        };
        self.emit_snapshot(app, &snap);
        let logged_in = snap
            .accounts
            .iter()
            .find(|a| a.provider_id == key.provider_id && a.uuid == key.uuid)
            .is_some_and(|a| a.auth_state == AuthState::Authenticated);
        Ok(LoginCookieSyncResult {
            snapshot: snap,
            logged_in,
            message: if logged_in {
                "已同步登录 Cookie，并切换到协议界面".to_string()
            } else {
                "Cookie 已同步，但登录态校验未通过，请重试".to_string()
            },
        })
    }
}
