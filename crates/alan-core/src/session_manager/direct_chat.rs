use super::*;

/// v39.7.2：Hark / Muse 协议轮次硬超时兜底——足够正常长回复，但任何死卡（连接挂起 / 半开流 / 服务端不结束）
/// 都必定退出并把气泡落成真实超时报错，绝不让占位气泡永远停在「思考中… / sending」。
const HARK_PROTOCOL_TURN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(150);
const MUSE_PROTOCOL_TURN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(180);

fn protocol_turn_timeout_outcome(
    provider_label: &str,
    secs: u64,
) -> crate::protocol_client::ProtocolOutcome<crate::protocol_client::ProtocolReply> {
    crate::protocol_client::ProtocolOutcome::FallbackWebView(format!(
        "{provider_label} 协议等待回复超时（{secs} 秒），请稍后重试或切回网页会话"
    ))
}

/// v39.7.4：直聊本轮流式正文的「静默收尾」跟踪状态（由 prog_rx 转发任务写入，主 select 读取）。
#[derive(Default)]
struct DirectStreamSilence {
    /// 本轮收到的最新一份非空累计正文。
    text: Option<String>,
    /// 最近一次「文本长度增长」的时间（还没吐出任何字时为 None）。
    last_growth_at: Option<std::time::Instant>,
    /// 已见过的最大字符数，用于判定是否有新字符增长。
    max_chars: usize,
}

/// v39.7.4：全部 7 个协议的公用静默兜底：已吐出非空回复正文后连续 8 秒无新字符增长 → 返回当前累计正文，
/// 主 select 直接按正常 ProtocolOutcome::Ok(reply) 收尾落 Done（不再挂「输入中… 停止」）；
/// 还没吐出任何字时永远不触发，让正常思考 / 工具调用继续等到原有超时。
const DIRECT_STREAM_SILENCE_SECS: u64 = 8;

async fn wait_direct_stream_silence(
    state: std::sync::Arc<std::sync::Mutex<DirectStreamSilence>>,
    idle: std::time::Duration,
) -> String {
    loop {
        let wait = {
            let st = match state.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            match (&st.text, st.last_growth_at) {
                (Some(text), Some(at)) => {
                    let elapsed = at.elapsed();
                    if elapsed >= idle {
                        return text.clone();
                    }
                    Some(idle - elapsed)
                }
                _ => None,
            }
        };
        match wait {
            Some(remaining) => tokio::time::sleep(remaining).await,
            // 尚未收到任何非空文本：小步轮询等待 fwd 任务写入（不持锁、不阻塞）。
            None => tokio::time::sleep(std::time::Duration::from_millis(150)).await,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) enum ResolvedBrainTarget {
    Protocol {
        account: AccountRecord,
        proxy_url: Option<Url>,
        timezone: Option<String>,
    },
    External(ExternalAgentRecord),
}

enum DirectOutcomeData {
    Protocol {
        target_key: AccountKey,
        proxy_url: Option<Url>,
        timezone: Option<String>,
        cookie_header: String,
        outcome: crate::protocol_client::ProtocolOutcome<crate::protocol_client::ProtocolReply>,
    },
    External {
        external_agent: ExternalAgentRecord,
        result: Result<String, String>,
    },
}

fn local_brain_display_name() -> &'static str {
    if cfg!(mobile) {
        "本机内置大脑"
    } else {
        "内置大脑"
    }
}

impl SessionManager {
    fn is_local_usable_external_agent(
        store: &AccountsStoreFile,
        ext: &ExternalAgentRecord,
    ) -> bool {
        if cfg!(not(desktop)) && ext.kind == ExternalAgentKind::LocalCli {
            return false;
        }
        let local_dev_id = store.settings.webdav.sync_device_id.trim();
        if let Some(hid) = ext
            .host_device_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if !local_dev_id.is_empty() && hid != local_dev_id {
                return false;
            }
            if local_dev_id.is_empty() && cfg!(mobile) {
                return false;
            }
        }
        true
    }

    fn resolve_protocol_brain_target(
        store: &AccountsStoreFile,
        raw_pid: &str,
        raw_uuid: &str,
    ) -> Option<ResolvedBrainTarget> {
        let pid = ProviderId::parse(raw_pid)?;
        let norm_uuid = normalize_uuid(raw_uuid)?;
        let acc = store.accounts.iter().find(|a| {
            a.provider_id == pid && a.uuid == norm_uuid && a.auth_state != AuthState::LoggedOut
        })?;
        let proxy_url = Self::resolve_account_effective_proxy(store, acc)
            .ok()
            .flatten();
        let timezone = acc.timezone.clone().or_else(|| {
            acc.proxy_pool_id.as_deref().and_then(|pool_id| {
                store
                    .proxy_pools
                    .iter()
                    .find(|p| p.id == pool_id)
                    .and_then(|p| p.timezone.clone())
            })
        });
        Some(ResolvedBrainTarget::Protocol {
            account: acc.clone(),
            proxy_url,
            timezone,
        })
    }

    pub(crate) fn resolve_local_brain_targets(
        store: &AccountsStoreFile,
    ) -> Vec<ResolvedBrainTarget> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for raw in &store.settings.computer_use.local_brain_agent_keys {
            let Some((prefix, id)) = raw.split_once(':') else {
                continue;
            };
            let prefix = prefix.trim();
            let id = id.trim();
            if id.is_empty() {
                continue;
            }
            if matches!(prefix, "api" | "cli") {
                if let Some(ext) = store.external_agents.iter().find(|e| e.id == id) {
                    if Self::is_local_usable_external_agent(store, ext)
                        && seen.insert(format!("ext:{}", ext.id))
                    {
                        out.push(ResolvedBrainTarget::External(ext.clone()));
                    }
                }
            } else if let Some(target) = Self::resolve_protocol_brain_target(store, prefix, id) {
                if let ResolvedBrainTarget::Protocol { ref account, .. } = target {
                    let dedup = format!("{}:{}", account.provider_id.as_str(), account.uuid);
                    if seen.insert(dedup) {
                        out.push(target);
                    }
                }
            }
        }
        let fallback_ids = [
            store.settings.computer_use.local_brain_agent_id.as_deref(),
            Some(crate::storage::local_brain_channel_uuid()),
        ];
        for bid_opt in fallback_ids {
            let Some(bid) = bid_opt else {
                continue;
            };
            if let Some(ext) = store.external_agents.iter().find(|e| e.id == bid) {
                if Self::is_local_usable_external_agent(store, ext)
                    && seen.insert(format!("ext:{}", ext.id))
                {
                    out.push(ResolvedBrainTarget::External(ext.clone()));
                }
            }
        }
        out
    }

    fn prepare_direct_external_or_brain_send(
        locked: &InnerState,
        key: &AccountKey,
    ) -> Result<
        (
            String,
            Option<ExternalAgentRecord>,
            Option<String>,
            Vec<ResolvedBrainTarget>,
        ),
        String,
    > {
        let ext_opt = locked
            .store
            .external_agents
            .iter()
            .find(|e| e.account_key() == *key)
            .cloned();
        if crate::storage::is_local_brain_channel_key(key) {
            let brain_targets = Self::resolve_local_brain_targets(&locked.store);
            let alias = ext_opt
                .as_ref()
                .map(|e| e.name.clone())
                .unwrap_or_else(|| local_brain_display_name().to_string());
            if brain_targets.len() == 1 {
                if let ResolvedBrainTarget::External(single_ext) = &brain_targets[0] {
                    let target_dev = Self::resolve_remote_target_for_external(locked, single_ext);
                    return Ok((alias, Some(single_ext.clone()), target_dev, Vec::new()));
                }
            }
            if !brain_targets.is_empty() {
                return Ok((alias, None, None, brain_targets));
            }
            if let Some(ext) = ext_opt {
                let target_dev = Self::resolve_remote_target_for_external(locked, &ext);
                return Ok((alias, Some(ext), target_dev, Vec::new()));
            }
            return Err("请先配置内置大脑模型或选择已登录的 Agent 账号".to_string());
        }
        let ext = ext_opt.ok_or_else(|| "未找到对应的 API / CLI 成员配置".to_string())?;
        let target_dev = Self::resolve_remote_target_for_external(locked, &ext);
        Ok((ext.name.clone(), Some(ext), target_dev, Vec::new()))
    }

    #[cfg(desktop)]
    #[cfg_attr(not(has_local_extensions), allow(dead_code))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn run_gateway_protocol_turn(
        self: &Arc<Self>,
        app: &AppHandle,
        target_key: &AccountKey,
        proxy_url: Option<Url>,
        timezone: Option<String>,
        prompt: &str,
        attachments: &[crate::protocol_client::DirectUploadAttachment],
        progress_tx: Option<tokio::sync::mpsc::UnboundedSender<String>>,
    ) -> crate::protocol_client::ProtocolOutcome<crate::protocol_client::ProtocolReply> {
        if target_key.provider_id.is_pickle() {
            let (options, tz) = {
                let locked = self.inner.lock().await;
                let options = locked
                    .store
                    .accounts
                    .iter()
                    .find(|a| a.provider_id.is_pickle() && a.uuid == target_key.uuid)
                    .map(Self::pickle_options_from_account)
                    .unwrap_or_default();
                (options, timezone.clone())
            };
            crate::protocol_pickle::set_account_options(&target_key.uuid, options.clone());
            let _channel_guard = self.acquire_account_protocol_channel(target_key).await;
            return crate::protocol_pickle::send_and_stream_reply(
                proxy_url.as_ref(),
                &target_key.uuid,
                tz.as_deref(),
                &options,
                prompt,
                attachments,
                None,
                progress_tx,
            )
            .await;
        }
        let dot_profile_dir = {
            let locked = self.inner.lock().await;
            locked.app_data_dir.join("profiles").join(&target_key.uuid)
        };
        let cookie_header = match self
            .read_protocol_cookie_header_for_key(app, target_key)
            .await
        {
            Ok(c) => c,
            Err(hint) => {
                if target_key.provider_id.is_dot()
                    && crate::protocol_dot::has_oauth_credentials(&dot_profile_dir)
                {
                    String::new()
                } else {
                    return crate::protocol_client::ProtocolOutcome::NeedsAuth(hint);
                }
            }
        };
        let has_dot_auth = target_key.provider_id.is_dot()
            && (crate::protocol_dot::has_oauth_credentials(&dot_profile_dir)
                || crate::protocol_dot::has_dot_auth_cookie(&cookie_header));
        if cookie_header.trim().is_empty() && !has_dot_auth {
            return crate::protocol_client::ProtocolOutcome::NeedsAuth(
                "未检测到该账号的有效登录状态，请先完成登录".to_string(),
            );
        }

        let _channel_guard = self.acquire_account_protocol_channel(target_key).await;
        let initial_outcome = if target_key.provider_id.is_hark() {
            match tokio::time::timeout(
                HARK_PROTOCOL_TURN_TIMEOUT,
                crate::protocol_hark::send_and_poll_reply(
                    proxy_url.as_ref(),
                    &cookie_header,
                    timezone.as_deref(),
                    prompt,
                    attachments,
                    None,
                    progress_tx.clone(),
                    None,
                ),
            )
            .await
            {
                Ok(outcome) => outcome,
                Err(_) => {
                    eprintln!("[direct] Hark protocol turn hard-timeout after 150s (gateway)");
                    protocol_turn_timeout_outcome("Hark", 150)
                }
            }
        } else if target_key.provider_id.is_muse() {
            match tokio::time::timeout(
                MUSE_PROTOCOL_TURN_TIMEOUT,
                self.send_muse_side_chat_with_tracking(
                    target_key,
                    "Alan网关旁聊",
                    proxy_url.as_ref(),
                    &cookie_header,
                    prompt,
                    attachments,
                    progress_tx.clone(),
                    None,
                ),
            )
            .await
            {
                Ok(outcome) => outcome,
                Err(_) => {
                    eprintln!("[direct] Muse protocol turn hard-timeout after 180s (gateway)");
                    protocol_turn_timeout_outcome("Muse", 180)
                }
            }
        } else if target_key.provider_id.is_cue() {
            let _cue_guard = self.acquire_cue_ws_turn(&target_key.uuid).await;
            crate::protocol_cue::send_and_stream_reply(
                proxy_url.as_ref(),
                &cookie_header,
                timezone.as_deref(),
                prompt,
                None,
                progress_tx.clone(),
            )
            .await
        } else if target_key.provider_id.is_xiaodou() {
            crate::protocol_xiaodou::send_and_stream_reply(
                proxy_url.as_ref(),
                &cookie_header,
                prompt,
                true,
                progress_tx.clone(),
                None,
            )
            .await
        } else if target_key.provider_id.is_gemini() {
            crate::protocol_gemini::send_and_stream_reply(
                &dot_profile_dir,
                &target_key.uuid,
                proxy_url.as_ref(),
                &cookie_header,
                prompt,
                attachments,
                None,
                progress_tx.clone(),
                None,
            )
            .await
        } else if target_key.provider_id.is_dot() {
            match crate::protocol_dot::send_and_stream_reply_with_meta(
                &dot_profile_dir,
                proxy_url.as_ref(),
                &cookie_header,
                prompt,
                None,
                progress_tx.clone(),
                None,
                false,
                timezone.as_deref(),
            )
            .await
            {
                crate::protocol_client::ProtocolOutcome::Ok(res) => {
                    crate::protocol_client::ProtocolOutcome::Ok(res.reply)
                }
                crate::protocol_client::ProtocolOutcome::NeedsAuth(m) => {
                    crate::protocol_client::ProtocolOutcome::NeedsAuth(m)
                }
                crate::protocol_client::ProtocolOutcome::FallbackWebView(m) => {
                    crate::protocol_client::ProtocolOutcome::FallbackWebView(m)
                }
                crate::protocol_client::ProtocolOutcome::NeedsApproval {
                    partial_text,
                    thread_url,
                    approval,
                } => crate::protocol_client::ProtocolOutcome::NeedsApproval {
                    partial_text,
                    thread_url,
                    approval,
                },
            }
        } else {
            crate::protocol_client::ProtocolOutcome::FallbackWebView(
                "本地网关仅支持协议账号（Muse / Hark / Cue / 小豆 / Dot）".to_string(),
            )
        };

        let outcome = auto_resolve_protocol_approvals(
            &target_key.provider_id,
            proxy_url.as_ref(),
            &cookie_header,
            None,
            &self.auto_approve,
            true,
            initial_outcome,
            progress_tx,
        )
        .await;
        if matches!(
            outcome,
            crate::protocol_client::ProtocolOutcome::NeedsAuth(_)
        ) {
            self.invalidate_windows_protocol_cookie_cache(&base_account_key(target_key));
        }
        outcome
    }
    pub(super) fn uses_native_direct_stage(acc: &AccountRecord) -> bool {
        acc.provider_id.is_pickle()
            || acc.provider_id.is_cue()
            || acc.provider_id.is_dot()
            || acc.provider_id.is_gemini()
            || (acc.provider_id.is_xiaodou() && (!cfg!(desktop) || acc.lightweight_chat))
            || (acc.auth_state == AuthState::Authenticated
                && (acc.provider_id.is_hark() || acc.provider_id.is_muse())
                && (acc.lightweight_chat || cfg!(target_os = "ios")))
    }

    pub(crate) async fn read_protocol_cookie_header_for_key(
        &self,
        app: &AppHandle,
        key: &AccountKey,
    ) -> Result<String, String> {
        if key.provider_id.is_pickle() {
            return Err(
        "Pickle 使用独立协议会话（Bearer 登录链），无需 Cookie；请在登录弹窗用短信或谷歌授权登录"
          .to_string(),
      );
        }
        if key.provider_id.is_cue() {
            return self.read_cue_cookie_header_for_key(app, key).await;
        }
        if key.provider_id.is_xiaodou() {
            return self.read_xiaodou_cookie_header_for_key(app, key).await;
        }
        let spec =
            resolve_provider(&key.provider_id).ok_or_else(|| "未找到对应的服务配置".to_string())?;
        #[cfg(target_os = "macos")]
        {
            let url =
                Url::parse(&spec.info.entry_url).map_err(|_| "服务入口地址无效".to_string())?;
            let parsed_uuid =
                Uuid::parse_str(&key.uuid).map_err(|_| "无效的账号 UUID".to_string())?;
            let _guard = self.protocol_cookie_read_lock.lock().await;
            let mut res = Err("uninitialized".to_string());
            for (idx, delay_ms) in [0u64, 250, 500].iter().enumerate() {
                if *delay_ms > 0 {
                    tokio::time::sleep(std::time::Duration::from_millis(*delay_ms)).await;
                }
                res = platform::read_macos_cookies_for_url(app, parsed_uuid, url.clone())
                    .await
                    .map(|(header, _)| header);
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
                    &format!("read_protocol_cookie({}): {err}", key.provider_id.as_str()),
                );
            }
            return res;
        }
        #[cfg(windows)]
        {
            let _ = &self.protocol_cookie_read_lock;
            // 点击/进入协议聊天前，若该账号的指纹浏览器正在运行，先立即拉一次最新 Cookie 回写，
            // 确保在指纹浏览器里刚登录完就点协议聊天也能直接用上最新登录态。
            crate::fp_browser::set_app_handle(app);
            if crate::fp_browser::is_external(&key.uuid) {
                crate::fp_browser::flush_cookie_sync(&key.uuid).await;
            }
            let url =
                Url::parse(&spec.info.entry_url).map_err(|_| "服务入口地址无效".to_string())?;
            let entry_url_str = spec.info.entry_url.clone();
            let provider_str = key.provider_id.as_str().to_string();
            // v23：优先直接读取 fp-chromium 内核里的最新完整 Cookie 构造请求头（带 CDP 走 CDP；零 CDP 仅用
            // 完整磁盘解密快照），不再依赖 WebView2 存储来回倒一手，避开 v22 的损坏覆盖链路。
            let mut fresh: Option<String> = None;
            // v29（问题 #2）：指纹内核启用后后台同步不再回写共享 WebView2；除 Cue / 小豆（已在函数开头单独处理）
            // 外的所有账号都先直接读 fp-chromium 内最新 Cookie（零 CDP 只读磁盘解密）；读不到认证 Cookie 时
            // 再回落原有 WebView2 读取路径（自动兼容未接内核的环境）。
            if !key.provider_id.is_cue() && !key.provider_id.is_xiaodou() {
                fresh = crate::fp_browser::protocol_cookie_header(
                    &key.uuid,
                    &provider_str,
                    &entry_url_str,
                )
                .await;
                // v39.7.3：关闭自动拉起隐藏 chrome.exe 兜底（原 rescue_protocol_cookie_header）——
                // 未运行的账号由 protocol_cookie_header 直接走 app_data_dir/profiles/{uuid} 的磁盘解密读 Cookie，
                // 不再为了抓 Cookie 偷偷起 chrome.exe 打断用户浏览器会话。
            }
            if let Some(header) = fresh.filter(|h| {
                !h.trim().is_empty() && crate::protocol_client::cookie_header_has_auth(h)
            }) {
                if let Ok(mut cache) = self.windows_protocol_cookie_cache.lock() {
                    cache.insert(key.clone(), (header.clone(), now_ms()));
                }
                crate::protocol_client::register_protocol_cookie_owner(&header, &key.uuid);
                return Ok(header);
            }
            let in_warm_pool = {
                let locked = self.inner.lock().await;
                locked.warm_pool.contains_key(key)
            };
            if !in_warm_pool {
                let now = now_ms();
                if let Ok(cache) = self.windows_protocol_cookie_cache.lock() {
                    if let Some((header, ts)) = cache.get(key) {
                        if now.saturating_sub(*ts) < PROTOCOL_COOKIE_CACHE_TTL_MS
                            && !header.trim().is_empty()
                        {
                            crate::protocol_client::register_protocol_cookie_owner(
                                header, &key.uuid,
                            );
                            return Ok(header.clone());
                        }
                    }
                }
            }
            // v39.7.3：只保留一次临时 WebView2 读 Cookie（信号量并发=1，读完立刻 close），
            // 已删除原来「空结果 250ms 后再拉一次 read_windows_cookies_for_url」的二次起重试。
            let res = self
                .read_windows_cookies_for_url(app, key, url)
                .await
                .map(|(header, _)| header);
            if let Ok(ref header) = res {
                if !header.trim().is_empty() {
                    if let Ok(mut cache) = self.windows_protocol_cookie_cache.lock() {
                        cache.insert(key.clone(), (header.clone(), now_ms()));
                    }
                    crate::protocol_client::register_protocol_cookie_owner(header, &key.uuid);
                    return Ok(header.clone());
                }
            }
            let now = now_ms();
            if let Ok(cache) = self.windows_protocol_cookie_cache.lock() {
                if let Some((cached, ts)) = cache.get(key) {
                    if now.saturating_sub(*ts) < PROTOCOL_COOKIE_CACHE_TTL_MS
                        && !cached.trim().is_empty()
                    {
                        crate::protocol_client::register_protocol_cookie_owner(cached, &key.uuid);
                        return Ok(cached.clone());
                    }
                }
            }
            if let Err(ref err) = res {
                crate::observability::log_event(
                    "WARN",
                    "cookie",
                    &format!("read_protocol_cookie({}): {err}", key.provider_id.as_str()),
                );
            }
            // v39.7.3：磁盘解密与临时 WebView2 都没有拿到有效登录态 Cookie 时，给出清晰引导提示，
            // 而不是返回空串让上层只看到模糊的「请先完成登录」。
            return Err("未读取到该账号的有效登录 Cookie：请打开该账号网页窗口点「我已登录，同步 Cookie / 切协议」，或重新登录后再试".to_string());
        }
        #[cfg(mobile)]
        {
            let urls = Self::collect_provider_cookie_urls(&spec)
                .into_iter()
                .map(|u| u.to_string())
                .collect::<Vec<_>>();
            let _guard = self.protocol_cookie_read_lock.lock().await;
            let mut res = platform::mobile::export_profile_cookies(
                app,
                &key.uuid,
                spec.cookie_hosts(),
                urls.clone(),
            )
            .await
            .map(|specs| {
                specs
                    .into_iter()
                    .filter(|c| !c.name.trim().is_empty())
                    .map(|c| format!("{}={}", c.name.trim(), c.value))
                    .collect::<Vec<_>>()
                    .join("; ")
            });
            if res.as_ref().map_or(true, |h| h.trim().is_empty()) {
                tokio::time::sleep(std::time::Duration::from_millis(
                    crate::protocol_client::jitter_around_ms(250, 90),
                ))
                .await;
                res = platform::mobile::export_profile_cookies(
                    app,
                    &key.uuid,
                    spec.cookie_hosts(),
                    urls,
                )
                .await
                .map(|specs| {
                    specs
                        .into_iter()
                        .filter(|c| !c.name.trim().is_empty())
                        .map(|c| format!("{}={}", c.name.trim(), c.value))
                        .collect::<Vec<_>>()
                        .join("; ")
                });
            }
            if let Ok(ref header) = res {
                if !header.trim().is_empty() {
                    if let Ok(mut cache) = self.windows_protocol_cookie_cache.lock() {
                        cache.insert(key.clone(), (header.clone(), now_ms()));
                    }
                    return Ok(header.clone());
                }
            }
            let now = now_ms();
            if let Ok(cache) = self.windows_protocol_cookie_cache.lock() {
                if let Some((cached, ts)) = cache.get(key) {
                    if now.saturating_sub(*ts) < PROTOCOL_COOKIE_CACHE_TTL_MS
                        && !cached.trim().is_empty()
                    {
                        return Ok(cached.clone());
                    }
                }
            }
            return res;
        }
        #[cfg(not(any(target_os = "macos", windows, mobile)))]
        {
            let _ = (
                app,
                spec,
                &self.protocol_cookie_read_lock,
                &self.windows_protocol_cookie_cache,
            );
            Err("当前平台暂不支持协议 Cookie 读取".to_string())
        }
    }

    pub(super) fn is_direct_thread_url(provider_id: &ProviderId, raw_url: &str) -> bool {
        if provider_id.is_pickle() {
            return false;
        }
        let Ok(u) = Url::parse(raw_url.trim()) else {
            return false;
        };
        if provider_id.is_gemini() {
            return u.scheme() == "gemini" && u.host_str().is_some();
        }
        if u.scheme() != "https" {
            return false;
        }
        let host = u.host_str().unwrap_or("").to_ascii_lowercase();
        let path = u.path();
        if provider_id.is_hark() {
            return (host == "app.hark.com" || host.ends_with(".hark.com"))
                && path.starts_with("/chat/")
                && path.len() > 6;
        }
        if provider_id.is_muse() {
            return (host == "muse.ai" || host.ends_with(".muse.ai"))
                && ((path.starts_with("/c/") && path.len() > 3)
                    || (path.starts_with("/chat/") && path.len() > 6)
                    || (path.starts_with("/hatch/") && path.len() > 7));
        }
        if provider_id.is_cue() {
            return (host == "cue.im"
                || host.ends_with(".cue.im")
                || host == "manus.im"
                || host.ends_with(".manus.im"))
                && ((path.starts_with("/app/") && path.len() > 5)
                    || (path.starts_with("/task/") && path.len() > 6)
                    || (path.starts_with("/chat/") && path.len() > 6));
        }
        if provider_id.is_xiaodou() {
            return (host == "doubao.com" || host.ends_with(".doubao.com"))
                && path.starts_with("/chat/")
                && path.len() > 6;
        }
        if provider_id.is_dot() {
            return (host == "chatgpt.com" || host.ends_with(".chatgpt.com"))
                && ((path.starts_with("/dots/") && path.len() > 6)
                    || (path.starts_with("/c/") && path.len() > 3));
        }
        false
    }

    pub(super) fn build_muse_direct_prompt(
        messages: &[GroupChatMessage],
        latest_user_content: &str,
    ) -> Option<String> {
        let history: Vec<String> = messages
            .iter()
            .rev()
            .filter(|m| m.status == GroupReplyStatus::Done && !m.content.trim().is_empty())
            .take(6)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .map(|m| {
                let speaker = if m.role == "user" { "用户" } else { "助手" };
                let snippet = m.content.trim().chars().take(600).collect::<String>();
                format!("{}: {}", speaker, snippet)
            })
            .collect();
        if history.is_empty() {
            None
        } else {
            Some(format!(
        "以下是同一会话中的近期上下文，请承接语境继续回复用户最新问题：\n{}\n\n用户最新问题：{}",
        history.join("\n"),
        latest_user_content
      ))
        }
    }

    pub async fn refresh_lightweight_account_status(
        self: &Arc<Self>,
        app: &AppHandle,
        key: AccountKey,
        emit_notice: bool,
    ) -> Result<ManagerSnapshot, String> {
        self.refresh_lightweight_account_status_inner(app, key, emit_notice, false)
            .await
    }

    /// v24：Cookie 自动同步成功后立即刷新登录态（绕过 120 秒宽限并允许短暂重试），
    /// 覆盖所有支持 Cookie 的网页类别，确保登录后立即亮绿点并出现「协议 | 网页」切换。
    pub async fn refresh_lightweight_account_status_after_sync(
        self: &Arc<Self>,
        app: &AppHandle,
        key: AccountKey,
    ) -> Result<ManagerSnapshot, String> {
        let mut snap = self
            .refresh_lightweight_account_status_inner(app, key.clone(), false, true)
            .await?;
        for _ in 0..2 {
            let authed = {
                let locked = self.inner.lock().await;
                locked
                    .store
                    .accounts
                    .iter()
                    .find(|a| a.provider_id == key.provider_id && a.uuid == key.uuid)
                    .map(|a| a.auth_state == AuthState::Authenticated)
                    .unwrap_or(false)
            };
            if authed {
                break;
            }
            // v34：刷新重试等待由固定 1200ms 改为带随机浮动的 950–1650ms
            let wait_ms = crate::protocol_client::jitter_around_ms(1200, 350);
            tokio::time::sleep(tokio::time::Duration::from_millis(wait_ms)).await;
            snap = self
                .refresh_lightweight_account_status_inner(app, key.clone(), false, true)
                .await?;
        }
        Ok(snap)
    }

    async fn refresh_lightweight_account_status_inner(
        self: &Arc<Self>,
        app: &AppHandle,
        key: AccountKey,
        emit_notice: bool,
        from_cookie_sync: bool,
    ) -> Result<ManagerSnapshot, String> {
        let (proxy_url, profile_dir, bound_thread_url, was_authenticated, auth_updated_at_ms) = {
            let locked = self.inner.lock().await;
            let acc = locked
                .store
                .accounts
                .iter()
                .find(|a| a.provider_id == key.provider_id && a.uuid == key.uuid)
                .ok_or_else(|| "未找到对应的账号记录".to_string())?
                .clone();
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
                Self::resolve_account_effective_proxy(&locked.store, &acc)?,
                locked.app_data_dir.join("profiles").join(&key.uuid),
                bound_thread_url,
                acc.auth_state == AuthState::Authenticated,
                acc.auth_updated_at_ms,
            )
        };
        if key.provider_id.is_pickle() {
            return self
                .refresh_pickle_lightweight_status(app, key, emit_notice)
                .await;
        }
        let mut cookie_header = match self.read_protocol_cookie_header_for_key(app, &key).await {
            Ok(hdr) => hdr,
            Err(err) => {
                let mut locked = self.inner.lock().await;
                if emit_notice {
                    locked.notice = Some(err);
                }
                let snap = Self::snapshot_from_locked(&locked);
                drop(locked);
                self.emit_snapshot(app, &snap);
                return Ok(snap);
            }
        };
        if cookie_header.trim().is_empty() && from_cookie_sync {
            // v24：刚写入 WebView2 的 Cookie 可能尚未就绪，短暂重读一次；仍为空则保持现状，绝不误标登出。
            tokio::time::sleep(tokio::time::Duration::from_millis(
                crate::protocol_client::jitter_around_ms(300, 90),
            ))
            .await;
            if let Ok(hdr) = self.read_protocol_cookie_header_for_key(app, &key).await {
                cookie_header = hdr;
            }
        }
        if cookie_header.trim().is_empty()
            && (from_cookie_sync
                || was_authenticated
                || now_ms().saturating_sub(auth_updated_at_ms) <= 120_000)
        {
            let allow_dot_oauth = key.provider_id.is_dot()
                && crate::protocol_dot::has_oauth_credentials(&profile_dir);
            if !allow_dot_oauth {
                let mut locked = self.inner.lock().await;
                if emit_notice && !from_cookie_sync {
                    locked.notice = Some("暂未读取到最新登录 Cookie，请稍后重试".to_string());
                }
                let snap = Self::snapshot_from_locked(&locked);
                drop(locked);
                if emit_notice && !from_cookie_sync {
                    self.emit_snapshot(app, &snap);
                }
                return Ok(snap);
            }
        }
        // v28（问题 #3）：Cookie 同步触发的校验中，账号仍为 Unknown 且当前 Cookie 里没有任何认证 Cookie 时，
        // 暂不调用服务接口判定登出（Chromium 可能还在把刚登录的 Cookie 刷入磁盘），
        // 避免提前变红显示「登录态失效，请重登」。
        if from_cookie_sync
            && !was_authenticated
            && !crate::protocol_client::cookie_header_has_auth(&cookie_header)
        {
            let locked = self.inner.lock().await;
            let still_unknown = locked
                .store
                .accounts
                .iter()
                .find(|a| a.provider_id == key.provider_id && a.uuid == key.uuid)
                .map(|a| a.auth_state == AuthState::Unknown)
                .unwrap_or(false);
            if still_unknown {
                return Ok(Self::snapshot_from_locked(&locked));
            }
        }

        if key.provider_id.is_hark() {
            match crate::protocol_hark::fetch_account_status(proxy_url.as_ref(), &cookie_header)
                .await
            {
                crate::protocol_client::ProtocolOutcome::Ok(st) => {
                    let resolved_id = st.email.or(st.name);
                    let _ = self
                        .apply_detected_metadata(
                            app,
                            key.clone(),
                            0,
                            resolved_id,
                            None,
                            None,
                            st.quota_text,
                            st.quota_percent,
                            st.quota_detail,
                        )
                        .await;
                    #[cfg(target_os = "macos")]
                    self.refresh_account_cookie_expiry(app, key.clone(), emit_notice)
                        .await;
                    let mut locked = self.inner.lock().await;
                    if emit_notice {
                        locked.notice = Some("已同步 Hark 轻量协议状态与额度".to_string());
                    }
                    let snap = Self::snapshot_from_locked(&locked);
                    drop(locked);
                    self.emit_snapshot(app, &snap);
                    Ok(snap)
                }
                crate::protocol_client::ProtocolOutcome::NeedsAuth(msg) => {
                    self.apply_logged_out_state(app, key, 0).await;
                    let mut locked = self.inner.lock().await;
                    if emit_notice {
                        locked.notice = Some(msg);
                    }
                    let snap = Self::snapshot_from_locked(&locked);
                    drop(locked);
                    self.emit_snapshot(app, &snap);
                    Ok(snap)
                }
                crate::protocol_client::ProtocolOutcome::FallbackWebView(err) => {
                    // v31.5（根因修复 #4/#6）：网页在线聊天时 Cookie 同步触发的临时校验失败（代理/网络波动等，
                    // 非登录失效），只要刚同步到的 Cookie 带认证段就保持/恢复 Authenticated，避免账号被卡成
                    // Unknown 灰色点而隐藏『协议 | 网页』按钮、并被批量转协议跳过。
                    if from_cookie_sync
                        && crate::protocol_client::cookie_header_has_auth(&cookie_header)
                    {
                        let _ = self
                            .apply_detected_metadata(
                                app,
                                key.clone(),
                                0,
                                None,
                                None,
                                None,
                                None,
                                None,
                                None,
                            )
                            .await;
                    }
                    let mut locked = self.inner.lock().await;
                    if emit_notice {
                        locked.notice = Some(err);
                    }
                    let snap = Self::snapshot_from_locked(&locked);
                    drop(locked);
                    self.emit_snapshot(app, &snap);
                    Ok(snap)
                }
                crate::protocol_client::ProtocolOutcome::NeedsApproval { .. } => {
                    Ok(self.get_snapshot().await)
                }
            }
        } else if key.provider_id.is_muse() {
            let mut outcome =
                crate::protocol_muse::fetch_account_status(proxy_url.as_ref(), &cookie_header)
                    .await;
            if matches!(
                outcome,
                crate::protocol_client::ProtocolOutcome::NeedsAuth(_)
            ) && was_authenticated
            {
                self.invalidate_windows_protocol_cookie_cache(&base_account_key(&key));
                if let Ok(fresh_cookie) = self.read_protocol_cookie_header_for_key(app, &key).await
                {
                    if !fresh_cookie.trim().is_empty() && fresh_cookie != cookie_header {
                        outcome = crate::protocol_muse::fetch_account_status(
                            proxy_url.as_ref(),
                            &fresh_cookie,
                        )
                        .await;
                    }
                }
            }
            match outcome {
                crate::protocol_client::ProtocolOutcome::Ok(st) => {
                    let _ = self
                        .apply_detected_metadata(
                            app,
                            key.clone(),
                            0,
                            None,
                            None,
                            None,
                            st.quota_text,
                            st.quota_percent,
                            st.quota_detail,
                        )
                        .await;
                    #[cfg(target_os = "macos")]
                    self.refresh_account_cookie_expiry(app, key.clone(), emit_notice)
                        .await;
                    let mut locked = self.inner.lock().await;
                    if emit_notice {
                        locked.notice = Some("已同步 Muse 轻量协议状态与额度".to_string());
                    }
                    let snap = Self::snapshot_from_locked(&locked);
                    drop(locked);
                    self.emit_snapshot(app, &snap);
                    Ok(snap)
                }
                crate::protocol_client::ProtocolOutcome::NeedsAuth(msg) => {
                    self.apply_logged_out_state(app, key, 0).await;
                    let mut locked = self.inner.lock().await;
                    if emit_notice {
                        locked.notice = Some(msg);
                    }
                    let snap = Self::snapshot_from_locked(&locked);
                    drop(locked);
                    self.emit_snapshot(app, &snap);
                    Ok(snap)
                }
                crate::protocol_client::ProtocolOutcome::FallbackWebView(err) => {
                    // v31.5（根因修复 #4/#6）：同 Hark——网页在线时临时校验失败不把账号卡成 Unknown。
                    if from_cookie_sync
                        && crate::protocol_client::cookie_header_has_auth(&cookie_header)
                    {
                        let _ = self
                            .apply_detected_metadata(
                                app,
                                key.clone(),
                                0,
                                None,
                                None,
                                None,
                                None,
                                None,
                                None,
                            )
                            .await;
                    }
                    let mut locked = self.inner.lock().await;
                    if emit_notice {
                        locked.notice = Some(err);
                    }
                    let snap = Self::snapshot_from_locked(&locked);
                    drop(locked);
                    self.emit_snapshot(app, &snap);
                    Ok(snap)
                }
                crate::protocol_client::ProtocolOutcome::NeedsApproval { .. } => {
                    Ok(self.get_snapshot().await)
                }
            }
        } else if key.provider_id.is_xiaodou() {
            match crate::protocol_xiaodou::fetch_account_status(proxy_url.as_ref(), &cookie_header)
                .await
            {
                crate::protocol_client::ProtocolOutcome::Ok(st) => {
                    let resolved_id = st.name.or(st.mobile);
                    let _ = self
                        .apply_detected_metadata(
                            app,
                            key.clone(),
                            0,
                            resolved_id,
                            None,
                            st.avatar_url,
                            st.quota_text,
                            st.quota_percent,
                            st.quota_detail,
                        )
                        .await;
                    #[cfg(target_os = "macos")]
                    self.refresh_account_cookie_expiry(app, key.clone(), emit_notice)
                        .await;
                    let mut locked = self.inner.lock().await;
                    if emit_notice {
                        locked.notice = Some("已同步小豆协议状态与额度".to_string());
                    }
                    let snap = Self::snapshot_from_locked(&locked);
                    drop(locked);
                    self.emit_snapshot(app, &snap);
                    Ok(snap)
                }
                crate::protocol_client::ProtocolOutcome::NeedsAuth(msg) => {
                    self.apply_logged_out_state(app, key, 0).await;
                    let mut locked = self.inner.lock().await;
                    if emit_notice {
                        locked.notice = Some(msg);
                    }
                    let snap = Self::snapshot_from_locked(&locked);
                    drop(locked);
                    self.emit_snapshot(app, &snap);
                    Ok(snap)
                }
                crate::protocol_client::ProtocolOutcome::FallbackWebView(err) => {
                    let mut locked = self.inner.lock().await;
                    if emit_notice {
                        locked.notice = Some(err);
                    }
                    let snap = Self::snapshot_from_locked(&locked);
                    drop(locked);
                    self.emit_snapshot(app, &snap);
                    Ok(snap)
                }
                crate::protocol_client::ProtocolOutcome::NeedsApproval { .. } => {
                    Ok(self.get_snapshot().await)
                }
            }
        } else if key.provider_id.is_gemini() {
            match crate::protocol_gemini::resolve_session_info(
                &profile_dir,
                &key.uuid,
                proxy_url.as_ref(),
                &cookie_header,
                true,
            )
            .await
            {
                crate::protocol_client::ProtocolOutcome::Ok(st) => {
                    let resolved_id = st.email.or(st.display_name);
                    let _ = self
                        .apply_detected_metadata(
                            app,
                            key.clone(),
                            0,
                            resolved_id,
                            None,
                            st.avatar_url,
                            None,
                            None,
                            None,
                        )
                        .await;
                    let mut locked = self.inner.lock().await;
                    if emit_notice {
                        locked.notice =
                            Some("已验证 Gemini 登录 Cookie 并同步账号状态".to_string());
                    }
                    let snap = Self::snapshot_from_locked(&locked);
                    drop(locked);
                    self.emit_snapshot(app, &snap);
                    Ok(snap)
                }
                crate::protocol_client::ProtocolOutcome::NeedsAuth(msg) => {
                    self.apply_logged_out_state(app, key, 0).await;
                    let mut locked = self.inner.lock().await;
                    if emit_notice {
                        locked.notice = Some(msg);
                    }
                    let snap = Self::snapshot_from_locked(&locked);
                    drop(locked);
                    self.emit_snapshot(app, &snap);
                    Ok(snap)
                }
                crate::protocol_client::ProtocolOutcome::FallbackWebView(err) => {
                    let mut locked = self.inner.lock().await;
                    if emit_notice {
                        locked.notice = Some(err);
                    }
                    let snap = Self::snapshot_from_locked(&locked);
                    drop(locked);
                    self.emit_snapshot(app, &snap);
                    Ok(snap)
                }
                crate::protocol_client::ProtocolOutcome::NeedsApproval { .. } => {
                    Ok(self.get_snapshot().await)
                }
            }
        } else if key.provider_id.is_dot() {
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
                    let resolved_id = st.email.or(st.display_name);
                    let _ = self
                        .apply_detected_metadata(
                            app,
                            key.clone(),
                            0,
                            resolved_id,
                            None,
                            dot_avatar.or(st.avatar_url),
                            dot_quota.summary,
                            dot_quota.remaining_percent,
                            dot_quota.detail,
                        )
                        .await;
                    #[cfg(target_os = "macos")]
                    self.refresh_account_cookie_expiry(app, key.clone(), emit_notice)
                        .await;
                    let mut locked = self.inner.lock().await;
                    if emit_notice {
                        locked.notice = Some("已同步 ChatGPT Dot 协议状态与额度信息".to_string());
                    }
                    let snap = Self::snapshot_from_locked(&locked);
                    drop(locked);
                    self.emit_snapshot(app, &snap);
                    Ok(snap)
                }
                crate::protocol_client::ProtocolOutcome::NeedsAuth(msg) => {
                    self.apply_logged_out_state(app, key, 0).await;
                    let mut locked = self.inner.lock().await;
                    if emit_notice {
                        locked.notice = Some(msg);
                    }
                    let snap = Self::snapshot_from_locked(&locked);
                    drop(locked);
                    self.emit_snapshot(app, &snap);
                    Ok(snap)
                }
                crate::protocol_client::ProtocolOutcome::FallbackWebView(err) => {
                    let mut locked = self.inner.lock().await;
                    if emit_notice {
                        locked.notice = Some(err);
                    }
                    let snap = Self::snapshot_from_locked(&locked);
                    drop(locked);
                    self.emit_snapshot(app, &snap);
                    Ok(snap)
                }
                crate::protocol_client::ProtocolOutcome::NeedsApproval { .. } => {
                    Ok(self.get_snapshot().await)
                }
            }
        } else {
            self.refresh_cue_account_status(app, &key.uuid).await
        }
    }

    pub async fn set_account_lightweight_chat(
        self: &Arc<Self>,
        app: &AppHandle,
        raw_provider: &str,
        raw_uuid: &str,
        enabled: bool,
    ) -> Result<ManagerSnapshot, String> {
        let provider_id =
            ProviderId::parse(raw_provider).ok_or_else(|| "无效的服务标识".to_string())?;
        let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
        if provider_id.is_pickle() {
            if !enabled {
                return Err("Pickle 仅支持原生协议模式，不支持切换到网页模式".to_string());
            }
            return Ok(self.get_snapshot().await);
        }
        if !provider_id.is_hark()
            && !provider_id.is_muse()
            && !provider_id.is_xiaodou()
            && !provider_id.is_dot()
            && !provider_id.is_gemini()
        {
            return Err("仅 Hark、Muse、Gemini 与小豆账号支持切换模式".to_string());
        }
        // v35：iOS 端纯协议单锁——一律不允许切换到网页模式（任何网页聊天 / 网页弹窗都不开）。
        #[cfg(target_os = "ios")]
        if !enabled {
            return Err(crate::platform::IOS_PROTOCOL_ONLY_MESSAGE.to_string());
        }
        if provider_id.is_dot() && !enabled {
            return Err("Dot 仅支持原生协议模式".to_string());
        }
        if provider_id.is_gemini() && !enabled {
            return Err("Gemini 仅支持原生协议模式（避免 Google WebView 风控）".to_string());
        }
        if provider_id.is_xiaodou() && !enabled && !cfg!(desktop) {
            return Err("小豆网页模式仅支持桌面端".to_string());
        }
        let key = AccountKey {
            provider_id: provider_id.clone(),
            uuid: uuid.clone(),
        };
        let (is_active, is_authed, snap) = {
            let mut locked = self.inner.lock().await;
            let idx = locked
                .store
                .accounts
                .iter()
                .position(|a| a.provider_id == provider_id && a.uuid == uuid)
                .ok_or_else(|| "未找到对应的账号记录".to_string())?;
            let changed = locked.store.accounts[idx].lightweight_chat != enabled;
            let mut store_dirty = false;
            if changed {
                locked.store.accounts[idx].lightweight_chat = enabled;
                store_dirty = true;
            }
            let is_active = locked
                .active_slot
                .as_ref()
                .is_some_and(|s| s.account_key == key);
            let is_authed = locked.store.accounts[idx].auth_state == AuthState::Authenticated;
            let alias = locked.store.accounts[idx].alias.clone();
            if enabled {
                #[cfg(desktop)]
                {
                    if let Some(entry) = locked.warm_pool.remove(&key) {
                        if let Some(wv) = app.get_webview(&entry.webview_label) {
                            if let Ok(cur_url) = wv.url() {
                                if Self::is_direct_thread_url(&provider_id, cur_url.as_str()) {
                                    let url_str = cur_url.to_string();
                                    if let Some(chat) =
                                        locked.store.cue_direct_chats.iter_mut().find(|c| {
                                            c.provider_id.as_ref().unwrap_or(&ProviderId::cue())
                                                == &provider_id
                                                && c.account_uuid == uuid
                                        })
                                    {
                                        if chat.thread_url.as_deref() != Some(url_str.as_str()) {
                                            chat.thread_url = Some(url_str);
                                            store_dirty = true;
                                        }
                                    } else {
                                        locked.store.cue_direct_chats.push(CueDirectChatRecord {
                                            provider_id: Some(provider_id.clone()),
                                            account_uuid: uuid.clone(),
                                            thread_url: Some(url_str),
                                            last_remote_event_id: None,
                                            active_topic_id: None,
                                            active_topic_title: None,
                                            archived_topics: Vec::new(),
                                            messages: Vec::new(),
                                        });
                                        store_dirty = true;
                                    }
                                }
                            }
                        }
                        Self::close_warm_entry(app, entry);
                    }
                    if is_active {
                        Self::apply_desktop_layout_locked(app, &locked);
                    }
                }
                locked.pending_open_urls.remove(&key);
                if changed {
                    locked.notice =
                        Some(format!("已为「{}」开启原生轻量单聊，已释放网页视图", alias));
                }
            } else {
                if provider_id.is_dot()
                    && locked.dot_browser_waiting_uuid.as_deref() == Some(uuid.as_str())
                {
                    locked.dot_browser_waiting_uuid = None;
                    locked.dot_oauth_authorize_url = None;
                }
                if let Some(thread_url) = locked
                    .store
                    .cue_direct_chats
                    .iter()
                    .find(|c| {
                        c.provider_id.as_ref().unwrap_or(&ProviderId::cue()) == &provider_id
                            && c.account_uuid == uuid
                    })
                    .and_then(|c| c.thread_url.clone())
                    .filter(|tu| Self::is_direct_thread_url(&provider_id, tu))
                {
                    locked.pending_open_urls.insert(key.clone(), thread_url);
                }
                if changed {
                    locked.notice = Some(format!("已将「{}」切换回网页端模式", alias));
                }
            }
            if store_dirty {
                locked.persist_metadata()?;
            }
            let snap = Self::snapshot_from_locked(&locked);
            (is_active, is_authed, snap)
        };
        if provider_id.is_dot() && !enabled {
            self.cancel_pending_dot_oauth_for_uuid(&uuid);
        }
        if enabled {
            // v27（问题 #5）：开启协议模式后兜底结束该账号的指纹浏览器 chrome.exe，协议模式绝不残留 Chrome。
            let _ = crate::fp_browser::sleep_account(&uuid);
        }
        self.emit_snapshot(app, &snap);
        // v28（问题 #7）：切换协议/网页后同步清理非主屏的 warm_pool WebView2 条目。
        self.sweep_inactive_warm_entries(app).await;
        if !enabled && is_active {
            let snap_after = self.switch_account_internal(app, key.clone(), true).await?;
            // v33.0 路线B：「协议 → 网页」是用户主动要打开网页 —— 后端在这里只拉起这一次独立原生浏览器窗口；
            // attach 只准备隐藏底板、不会再拉第二次（彻底杠绝双拉：关掉窗口后又被补拉出来）。
            #[cfg(windows)]
            {
                let _ = self
                    .ensure_fp_account_running(
                        app,
                        key.provider_id.as_str(),
                        key.uuid.as_str(),
                        true,
                    )
                    .await;
            }
            let _ = snap_after;
            return Ok(self.get_snapshot().await);
        }
        if enabled && (!is_authed || provider_id.is_dot() || provider_id.is_xiaodou()) {
            let _ = self
                .refresh_lightweight_account_status(app, key, false)
                .await;
            return Ok(self.get_snapshot().await);
        }
        Ok(snap)
    }

    pub async fn batch_set_lightweight_chat(
        self: &Arc<Self>,
        app: &AppHandle,
        enabled: bool,
    ) -> Result<ManagerSnapshot, String> {
        // v35：iOS 端纯协议单锁——批量切回网页模式一律拒绝。
        #[cfg(target_os = "ios")]
        if !enabled {
            return Err(crate::platform::IOS_PROTOCOL_ONLY_MESSAGE.to_string());
        }
        let (changed_count, need_switch_key, snap) = {
            let mut locked = self.inner.lock().await;
            let mut target_keys: Vec<(ProviderId, String)> = Vec::new();
            let mut changed_count = 0usize;
            for acc in &mut locked.store.accounts {
                if !acc.provider_id.is_muse() && !acc.provider_id.is_hark() {
                    continue;
                }
                target_keys.push((acc.provider_id.clone(), acc.uuid.clone()));
                if acc.lightweight_chat != enabled {
                    acc.lightweight_chat = enabled;
                    changed_count += 1;
                }
            }
            if enabled {
                for (provider_id, uuid) in &target_keys {
                    let key = AccountKey {
                        provider_id: provider_id.clone(),
                        uuid: uuid.clone(),
                    };
                    locked.pending_open_urls.remove(&key);
                    #[cfg(desktop)]
                    if let Some(entry) = locked.warm_pool.remove(&key) {
                        if let Some(wv) = app.get_webview(&entry.webview_label) {
                            if let Ok(cur_url) = wv.url() {
                                if Self::is_direct_thread_url(provider_id, cur_url.as_str()) {
                                    let url_str = cur_url.to_string();
                                    if let Some(chat) =
                                        locked.store.cue_direct_chats.iter_mut().find(|c| {
                                            c.provider_id.as_ref().unwrap_or(&ProviderId::cue())
                                                == provider_id
                                                && c.account_uuid == *uuid
                                        })
                                    {
                                        chat.thread_url = Some(url_str);
                                    } else {
                                        locked.store.cue_direct_chats.push(CueDirectChatRecord {
                                            provider_id: Some(provider_id.clone()),
                                            account_uuid: uuid.clone(),
                                            thread_url: Some(url_str),
                                            last_remote_event_id: None,
                                            active_topic_id: None,
                                            active_topic_title: None,
                                            archived_topics: Vec::new(),
                                            messages: Vec::new(),
                                        });
                                    }
                                }
                            }
                        }
                        Self::close_warm_entry(app, entry);
                    }
                }
                #[cfg(desktop)]
                Self::apply_desktop_layout_locked(app, &locked);
            } else {
                for (provider_id, uuid) in &target_keys {
                    let key = AccountKey {
                        provider_id: provider_id.clone(),
                        uuid: uuid.clone(),
                    };
                    if let Some(thread_url) = locked
                        .store
                        .cue_direct_chats
                        .iter()
                        .find(|c| {
                            c.provider_id.as_ref().unwrap_or(&ProviderId::cue()) == provider_id
                                && c.account_uuid == *uuid
                        })
                        .and_then(|c| c.thread_url.clone())
                        .filter(|tu| Self::is_direct_thread_url(provider_id, tu))
                    {
                        locked.pending_open_urls.insert(key, thread_url);
                    }
                }
            }
            if changed_count > 0 {
                locked.notice = Some(if enabled {
                    format!("已将 {changed_count} 个账号切换为原生轻量模式")
                } else {
                    format!("已将 {changed_count} 个账号切回网页端模式")
                });
                locked.persist_metadata()?;
                self.mark_store_dirty();
            } else {
                locked.notice = Some("当前没有需要切换的账号".to_string());
            }
            let need_switch_key = if !enabled {
                locked
                    .active_slot
                    .as_ref()
                    .map(|s| s.account_key.clone())
                    .filter(|k| k.provider_id.is_muse() || k.provider_id.is_hark())
            } else {
                None
            };
            (
                changed_count,
                need_switch_key,
                Self::snapshot_from_locked(&locked),
            )
        };
        self.emit_snapshot(app, &snap);
        if let Some(active_key) = need_switch_key {
            if changed_count > 0 {
                return self.switch_account_internal(app, active_key, true).await;
            }
        }
        Ok(snap)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn update_direct_reply(
        self: &Arc<Self>,
        app: &AppHandle,
        provider_id: &ProviderId,
        account_uuid: &str,
        msg_id: &str,
        status: GroupReplyStatus,
        content: Option<String>,
        error: Option<Option<String>>,
        media: Option<Vec<GroupMediaAttachment>>,
        thread_url: Option<String>,
        pending_approval: Option<Option<DirectApprovalRequest>>,
        persist: bool,
    ) {
        let (snap, notify_info) = {
            let mut locked = self.inner.lock().await;
            // v31.9：收到终态时清掉「输入中」行，并把同轮其余流式 Cue 气泡一并落定。
            if matches!(
                status,
                GroupReplyStatus::Done
                    | GroupReplyStatus::Error
                    | GroupReplyStatus::NeedsAuth
                    | GroupReplyStatus::WaitingApproval
            ) {
                locked.cue_stream_typing.remove(account_uuid);
                if provider_id.is_cue() {
                    if let Some(c) = locked.store.cue_direct_chats.iter_mut().find(|c| {
                        c.provider_id.as_ref().unwrap_or(&ProviderId::cue()) == provider_id
                            && c.account_uuid.as_str() == account_uuid
                    }) {
                        // v31.14：只落定「本条回复所在话题」里的同轮流式气泡，绝不动当前激活的别的话题。
                        if let Some(slot) = Self::cue_message_slot(c, msg_id) {
                            if let Some(msgs) = Self::cue_slot_messages_mut(c, slot) {
                                for m in msgs.iter_mut() {
                                    if m.id == msg_id || m.role != "assistant" {
                                        continue;
                                    }
                                    if matches!(
                                        m.status,
                                        GroupReplyStatus::Streaming
                                            | GroupReplyStatus::Sending
                                            | GroupReplyStatus::Queued
                                    ) {
                                        m.stage_label = None;
                                        if m.content.trim().is_empty() && m.remote_id.is_none() {
                                            m.status = GroupReplyStatus::Error;
                                            m.error = Some("已手动停止生成".to_string());
                                        } else {
                                            m.status = GroupReplyStatus::Done;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            let display_alias = locked
                .store
                .accounts
                .iter()
                .find(|a| &a.provider_id == provider_id && a.uuid == account_uuid)
                .map(|a| a.alias.clone())
                .or_else(|| {
                    locked
                        .store
                        .external_agents
                        .iter()
                        .find(|e| provider_id.is_external() && e.id == account_uuid)
                        .map(|e| e.name.clone())
                })
                .unwrap_or_else(|| {
                    if crate::storage::is_local_brain_channel_key(&AccountKey {
                        provider_id: provider_id.clone(),
                        uuid: account_uuid.to_string(),
                    }) {
                        local_brain_display_name().to_string()
                    } else {
                        account_uuid.chars().take(6).collect()
                    }
                });
            let provider_label = resolve_provider(provider_id)
                .map(|s| s.info.short_name)
                .unwrap_or_else(|| {
                    if provider_id.is_external() {
                        "外部 Agent".to_string()
                    } else {
                        provider_id.as_str().to_string()
                    }
                });
            let Some(chat) = locked.store.cue_direct_chats.iter_mut().find(|c| {
                c.provider_id.as_ref().unwrap_or(&ProviderId::cue()) == provider_id
                    && c.account_uuid == account_uuid
            }) else {
                return;
            };
            let new_thread_url = thread_url.filter(|s| !s.trim().is_empty());
            let crate::storage::CueDirectChatRecord {
                messages: active_messages,
                archived_topics,
                thread_url: active_thread_url,
                ..
            } = chat;
            let (msg, owner_thread_url): (&mut GroupChatMessage, &mut Option<String>) =
                if active_messages.iter().any(|m| m.id == msg_id) {
                    let Some(m) = active_messages.iter_mut().find(|m| m.id == msg_id) else {
                        return;
                    };
                    (m, active_thread_url)
                } else {
                    let Some(topic) = archived_topics
                        .iter_mut()
                        .find(|t| t.messages.iter().any(|m| m.id == msg_id))
                    else {
                        return;
                    };
                    let crate::storage::DirectChatTopic {
                        messages: topic_messages,
                        thread_url: topic_thread_url,
                        ..
                    } = topic;
                    let Some(m) = topic_messages.iter_mut().find(|m| m.id == msg_id) else {
                        return;
                    };
                    (m, topic_thread_url)
                };
            let text_only = !persist
                && msg.status == GroupReplyStatus::Streaming
                && status == msg.status
                && !msg.content.trim().is_empty()
                && content.as_ref().is_some_and(|text| !text.trim().is_empty())
                && error.is_none()
                && media.is_none()
                && pending_approval.is_none()
                && new_thread_url.is_none()
                && msg.note_actions.is_empty();
            if let Some(tu) = new_thread_url {
                *owner_thread_url = Some(tu);
            }
            let prev_status = msg.status;
            msg.status = status;
            msg.stage_label = match status {
                GroupReplyStatus::Sending => Some("思考中…".to_string()),
                GroupReplyStatus::Streaming => Some("输入中…".to_string()),
                GroupReplyStatus::WaitingApproval => Some("等待授权…".to_string()),
                _ => None,
            };
            if let Some(txt) = content {
                msg.content = txt;
            }
            if let Some(err_opt) = error {
                msg.error = err_opt;
            }
            if let Some(items) = media {
                msg.media = items;
            }
            if let Some(ap_opt) = pending_approval {
                msg.pending_approval = ap_opt;
            }
            let has_content = !msg.content.trim().is_empty() || !msg.media.is_empty();
            let notify_info = if prev_status != GroupReplyStatus::Done
                && status == GroupReplyStatus::Done
                && msg.role == "assistant"
                && has_content
            {
                let preview = Self::format_notification_preview(
                    &msg.content,
                    !msg.media.is_empty(),
                    self.ui_english.load(Ordering::Relaxed),
                );
                Some((format!("{provider_label} · {display_alias}"), preview))
            } else {
                None
            };
            let msg_id_copy = msg.id.clone();
            let stream_text = text_only.then(|| msg.content.clone());
            let thread_url_copy = owner_thread_url.clone();
            let need_snapshot_for_terminal = persist
                && matches!(
                    status,
                    GroupReplyStatus::Done
                        | GroupReplyStatus::Error
                        | GroupReplyStatus::NeedsAuth
                        | GroupReplyStatus::WaitingApproval
                );
            let sync_candidate =
                if need_snapshot_for_terminal || status == GroupReplyStatus::Streaming {
                    Some(Self::sanitize_sync_message_for_event(msg))
                } else {
                    None
                };
            let direct_sync_item = if need_snapshot_for_terminal {
                locked.last_direct_stream_push_ms.remove(&msg_id_copy);
                sync_candidate.map(|m| (m, thread_url_copy, true))
            } else if status == GroupReplyStatus::Streaming
                && locked.store.settings.webdav.provider == CloudSyncProvider::SelfHosted
                && locked.store.settings.webdav.auto_sync_enabled
                && locked.store.settings.webdav.sync_realtime_enabled
                && locked.store.settings.computer_use.allow_remote_control
                && crate::extensions::is_remote_control_sync_allowed(
                    &locked.store.settings.webdav.url,
                )
            {
                let now = now_ms();
                let last_ts = locked
                    .last_direct_stream_push_ms
                    .get(&msg_id_copy)
                    .copied()
                    .unwrap_or(0);
                if prev_status != GroupReplyStatus::Streaming || now.saturating_sub(last_ts) >= 1500
                {
                    if let Some(m) = sync_candidate {
                        locked.last_direct_stream_push_ms.insert(msg_id_copy, now);
                        Some((m, thread_url_copy, false))
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            };
            if persist {
                if let Err(error) = locked.persist_message(msg_id) {
                    let target = format!("{}:{account_uuid}", provider_id.as_str());
                    if let Some(message) =
                        Self::find_message_mut_locked(&mut locked.store, "direct", &target, msg_id)
                    {
                        message.status = GroupReplyStatus::Error;
                        message.error = Some(error.clone());
                    }
                    locked.notice = Some(error);
                    let snapshot = Self::snapshot_from_locked(&locked);
                    drop(locked);
                    self.emit_snapshot(app, &snapshot);
                    return;
                }
            }
            if let Some((sync_msg, tid, with_media)) = direct_sync_item {
                if persist {
                    self.mark_store_dirty();
                }
                let media_dir = if with_media {
                    Some(locked.app_data_dir.clone())
                } else {
                    None
                };
                Self::spawn_self_hosted_event_push_with_media(
                    app,
                    &locked.store.settings.webdav,
                    &self.self_hosted_rt,
                    media_dir,
                    "direct_message_upsert",
                    format!("{}:{}:{}", provider_id.as_str(), account_uuid, sync_msg.id),
                    crate::self_hosted_sync::SyncEventPayload::DirectMessageUpsert {
                        provider_id: provider_id.clone(),
                        account_uuid: account_uuid.to_string(),
                        thread_url: tid,
                        message: sync_msg,
                    },
                );
            }
            if let Some(text) = stream_text {
                let key = format!("direct:{}:{account_uuid}", provider_id.as_str());
                if Self::emit_stream_text(app, &key, msg_id, &text) {
                    return;
                }
            }
            (Self::snapshot_from_locked(&locked), notify_info)
        };
        self.emit_snapshot(app, &snap);
        if let Some((title, body)) = notify_info {
            self.notify_ai_reply(
                app,
                "direct",
                title,
                body,
                Some(provider_id.as_str().to_string()),
                Some(account_uuid.to_string()),
                None,
            )
            .await;
        }
    }

    /// v31.9：把 Cue 流式快照实时写入聊天记录——每个 Agent 一条独立气泡（名字/内容/状态各自独立），
    /// 并更新「输入中」状态行；不再把多个 Agent 的内容合并进同一占位气泡。
    pub(super) async fn apply_cue_stream_update(
        self: &Arc<Self>,
        app: &AppHandle,
        key: &AccountKey,
        assistant_msg_id: &str,
        update: crate::protocol_cue::CueStreamUpdate,
    ) {
        let (snap, _) = {
            let mut locked = self.inner.lock().await;
            let mut changed = false;
            let account_uuid = key.uuid.clone();
            // 1) 「输入中」状态行（与气泡完全解耦，只存内存）
            let names: Vec<String> = update
                .typing_agent_ids
                .iter()
                .map(|id| {
                    crate::protocol_cue::cached_cue_agent_name(id)
                        .unwrap_or_else(|| id.chars().take(8).collect::<String>())
                })
                .collect();
            if names.is_empty() {
                if locked.cue_stream_typing.remove(&account_uuid).is_some() {
                    changed = true;
                }
            } else {
                let next = CueStreamTyping {
                    names,
                    anchor_msg_id: assistant_msg_id.to_string(),
                };
                let same = locked
                    .cue_stream_typing
                    .get(&account_uuid)
                    .is_some_and(|prev| {
                        prev.names == next.names && prev.anchor_msg_id == next.anchor_msg_id
                    });
                if !same {
                    locked.cue_stream_typing.insert(account_uuid.clone(), next);
                    changed = true;
                }
            }
            // 2) 每个 Agent 一条独立气泡
            // v31.14：严格按「本轮锚点消息所在话题」写入（当前话题或归档话题）——
            // 切换 Cue 标签/Agent 后，后台流式收尾仍各归各的话题，绝不把群聊回复写进 1v1 Cue 话题、也不把 1v1 回复写进群聊话题。
            let account_chat_owner = locked.store.cue_direct_chats.iter().find(|c| {
                c.provider_id.as_ref().unwrap_or(&ProviderId::cue()) == &key.provider_id
                    && c.account_uuid == key.uuid
            });
            let owner_slot =
                account_chat_owner.and_then(|chat| Self::cue_message_slot(chat, assistant_msg_id));
            let owner_topic_id = account_chat_owner
                .and_then(|chat| owner_slot.and_then(|slot| Self::cue_slot_topic_id(chat, slot)));
            let owner_topic_title = account_chat_owner.and_then(|chat| match owner_slot {
                Some((true, _)) => chat.active_topic_title.clone(),
                Some((false, Some(i))) => chat.archived_topics.get(i).map(|t| t.title.clone()),
                _ => None,
            });
            // 发送者名字兜底：只取锚点话题对应的 Agent/群聊名（绝不是当前激活 Agent、账号邮箱或短 hex）。
            let owner_profile_name: Option<String> = owner_topic_id
                .as_deref()
                .and_then(|tid| tid.strip_prefix("cue-agent-"))
                .and_then(|uid| {
                    locked
                        .store
                        .accounts
                        .iter()
                        .find(|a| a.provider_id.is_cue() && a.uuid == key.uuid)
                        .and_then(|acc| acc.cue_agents.iter().find(|p| p.agent_uid == uid))
                        .map(|p| p.name.clone())
                })
                .filter(|s| !s.trim().is_empty() && !crate::protocol_cue::looks_like_raw_cue_id(s));
            if let Some(chat) = locked.store.cue_direct_chats.iter_mut().find(|c| {
                c.provider_id.as_ref().unwrap_or(&ProviderId::cue()) == &key.provider_id
                    && c.account_uuid == key.uuid
            }) {
                if let Some(slot) = owner_slot {
                    let (base_ts, anchor_name) = {
                        let msgs = if slot.0 {
                            &chat.messages
                        } else {
                            slot.1
                                .and_then(|i| chat.archived_topics.get(i))
                                .map(|t| &t.messages)
                                .unwrap_or(&chat.messages)
                        };
                        let anchor = msgs.iter().find(|m| m.id == assistant_msg_id);
                        (
                            anchor.map(|m| m.created_at_ms).unwrap_or_else(now_ms),
                            anchor.map(|m| m.sender_name.clone()).unwrap_or_default(),
                        )
                    };
                    let anchor_name_clean = {
                        let s = anchor_name.trim();
                        if !s.is_empty()
                            && !s.contains('@')
                            && !crate::protocol_cue::looks_like_raw_cue_id(s)
                        {
                            Some(s.to_string())
                        } else {
                            None
                        }
                    };
                    let topic_title_clean = owner_topic_title.clone().filter(|s| {
                        !s.trim().is_empty()
                            && !s.contains('@')
                            && !crate::protocol_cue::looks_like_raw_cue_id(s)
                    });
                    let fallback_name = owner_profile_name
                        .clone()
                        .or(topic_title_clean)
                        .or(anchor_name_clean)
                        .unwrap_or_else(|| "助手".to_string());
                    if let Some(msgs) = Self::cue_slot_messages_mut(chat, slot) {
                        for (idx, bubble) in update.bubbles.iter().enumerate() {
                            if bubble.remote_id.trim().is_empty() {
                                continue;
                            }
                            let target = msgs
                                .iter()
                                .position(|m| {
                                    m.remote_id.as_deref() == Some(bubble.remote_id.as_str())
                                })
                                .or_else(|| {
                                    if idx == 0 {
                                        msgs.iter().position(|m| m.id == assistant_msg_id)
                                    } else {
                                        None
                                    }
                                });
                            let sender_name = bubble
                                .sender_name
                                .clone()
                                .filter(|s| {
                                    !s.trim().is_empty()
                                        && !s.contains('@')
                                        && !crate::protocol_cue::looks_like_raw_cue_id(s)
                                })
                                .or_else(|| {
                                    bubble
                                        .sender_agent_id
                                        .as_deref()
                                        .and_then(crate::protocol_cue::cached_cue_agent_name)
                                })
                                .or_else(|| owner_profile_name.clone());
                            let status = if bubble.done {
                                GroupReplyStatus::Done
                            } else {
                                GroupReplyStatus::Streaming
                            };
                            match target {
                                Some(pos) => {
                                    let m = &mut msgs[pos];
                                    let mut msg_changed = false;
                                    if m.remote_id.as_deref() != Some(bubble.remote_id.as_str()) {
                                        m.remote_id = Some(bubble.remote_id.clone());
                                        msg_changed = true;
                                    }
                                    if !bubble.text.trim().is_empty() && m.content != bubble.text {
                                        m.content = bubble.text.clone();
                                        msg_changed = true;
                                    }
                                    if let Some(n) = sender_name {
                                        if m.sender_name != n {
                                            m.sender_name = n;
                                            msg_changed = true;
                                        }
                                    }
                                    if m.status != status {
                                        m.status = status;
                                        m.stage_label = if status == GroupReplyStatus::Streaming {
                                            Some("输入中…".to_string())
                                        } else {
                                            None
                                        };
                                        msg_changed = true;
                                    }
                                    if msg_changed {
                                        changed = true;
                                    }
                                }
                                None => {
                                    // v31.16：本轮实时流式收到的 Agent 气泡直接追加到对话末尾；
                                    // 时间不小于锚点、也不小于前一条消息（单调递增），绝不再按远端 ev_ts 倒插到用户提问之前。
                                    let prev_max_ts =
                                        msgs.iter().map(|m| m.created_at_ms).max().unwrap_or(0);
                                    let bubble_ts = if bubble.created_at_ms > 0 {
                                        bubble.created_at_ms
                                    } else {
                                        base_ts.saturating_add(idx as u64)
                                    };
                                    let created_at_ms =
                                        bubble_ts.max(base_ts).max(prev_max_ts.saturating_add(1));
                                    msgs.push(GroupChatMessage {
                                        // V1.1.18（B4）：同 id 撞名时加短 uuid 后缀，保证消息 id 唯一。
                                        id: {
                                            let base = format!("cue-{}", bubble.remote_id);
                                            if msgs.iter().any(|m| m.id == base) {
                                                format!(
                                                    "cue-{}-{}",
                                                    bubble.remote_id,
                                                    &uuid::Uuid::new_v4().simple().to_string()[..8]
                                                )
                                            } else {
                                                base
                                            }
                                        },
                                        role: "assistant".to_string(),
                                        sender: Some(key.clone()),
                                        sender_name: sender_name
                                            .unwrap_or_else(|| fallback_name.clone()),
                                        content: bubble.text.clone(),
                                        created_at_ms,
                                        status,
                                        targets: Vec::new(),
                                        error: None,
                                        stage_label: if status == GroupReplyStatus::Streaming {
                                            Some("输入中…".to_string())
                                        } else {
                                            None
                                        },
                                        hop_depth: 0,
                                        auto_routed_channel: None,
                                        media: Vec::new(),
                                        pending_approval: None,
                                        remote_id: Some(bubble.remote_id.clone()),
                                        note_actions: Vec::new(),
                                        reply_to_id: None,
                                        task: None,
                                    });
                                    changed = true;
                                }
                            }
                        }
                    }
                }
            }
            let snap = if changed {
                Some(Self::snapshot_from_locked(&locked))
            } else {
                None
            };
            (snap, changed)
        };
        if let Some(snap) = snap {
            self.emit_snapshot(app, &snap);
        }
    }

    pub async fn send_cue_direct_message(
        self: &Arc<Self>,
        app: &AppHandle,
        raw_uuid: &str,
        raw_content: &str,
    ) -> Result<ManagerSnapshot, String> {
        self.send_direct_message(app, "cue", raw_uuid, raw_content, None)
            .await
    }

    pub async fn send_direct_message(
        self: &Arc<Self>,
        app: &AppHandle,
        raw_provider: &str,
        raw_uuid: &str,
        raw_content: &str,
        attachments: Option<Vec<crate::protocol_client::DirectUploadAttachment>>,
    ) -> Result<ManagerSnapshot, String> {
        let provider_id =
            ProviderId::parse(raw_provider).ok_or_else(|| "无效的服务标识".to_string())?;
        if !provider_id.is_cue()
            && !provider_id.is_hark()
            && !provider_id.is_muse()
            && !provider_id.is_xiaodou()
            && !provider_id.is_dot()
            && !provider_id.is_pickle()
            && !provider_id.is_external()
        {
            return Err("该服务暂不支持原生协议单聊".to_string());
        }
        let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
        let content = raw_content.trim().chars().take(60000).collect::<String>();
        let atts = attachments.unwrap_or_default();
        if atts.len() > 6 {
            return Err("单次最多附加 6 个文件".to_string());
        }
        for att in &atts {
            if att.data_base64.trim().is_empty()
                && att
                    .local_path
                    .as_deref()
                    .is_some_and(|p| !p.trim().is_empty())
            {
                continue;
            }
            if att.data_base64.len() > 70_000_000 {
                return Err(format!("文件「{}」体积超过 50MB 限制", att.name));
            }
        }
        if content.is_empty() && atts.is_empty() {
            return Err("请输入要发送的消息内容".to_string());
        }

        let key = AccountKey {
            provider_id: provider_id.clone(),
            uuid: uuid.clone(),
        };
        if provider_id.is_external() {
            let pre_remote_sync = {
                let locked = self.inner.lock().await;
                locked
                    .store
                    .external_agents
                    .iter()
                    .find(|e| e.account_key() == key)
                    .and_then(|ext| Self::resolve_remote_target_for_external(&locked, ext))
                    .map(|_| locked.store.settings.webdav.url.clone())
            };
            if let Some(sync_url) = pre_remote_sync {
                crate::extensions::verify_remote_control_sync_access(app, &sync_url).await?;
            }
        }
        // V1.1.12（第 11 项）：连续发消息打断保护——旧任务取消句柄与被打断的上一轮锚点（在锁内收集，锁外触发）
        let mut interrupted_cancels: Vec<tokio::sync::oneshot::Sender<()>> = Vec::new();
        let mut interrupted_prev_id: Option<String> = None;
        let (
            remote_target_device_id,
            proxy_url,
            timezone,
            external_agent,
            brain_targets,
            bound_thread_url,
            last_remote_event_id,
            context_prompt,
            user_msg_id,
            assistant_msg_id,
            snap,
        ) = {
            let mut locked = self.inner.lock().await;
            let (
                alias,
                proxy_url,
                timezone,
                external_agent,
                brain_targets,
                active_cue_agent,
                remote_target_dev,
            ) = if provider_id.is_external() {
                let (alias, ext_opt, target_dev, brain_targets) =
                    Self::prepare_direct_external_or_brain_send(&locked, &key)?;
                if let Some(ref target_id) = target_dev {
                    let w = &locked.store.settings.webdav;
                    if w.provider != CloudSyncProvider::SelfHosted
                        || !w.auto_sync_enabled
                        || w.auth_token.trim().is_empty()
                        || !locked.self_hosted_sync_status.connected
                    {
                        return Err("请先登录并连接自建实时同步，再向远程电脑发送指令".to_string());
                    }
                    if !crate::extensions::is_remote_control_sync_allowed(&w.url) {
                        return Err(
                            "自建同步服务不支持远程指令控制电脑，请使用官方 Pro 同步服务"
                                .to_string(),
                        );
                    }
                    let now_check = now_ms();
                    let Some(host) = locked.remote_hosts.get(target_id) else {
                        return Err(
                            "目标电脑当前离线，请确认电脑端Alan已启动并连接同步".to_string()
                        );
                    };
                    if now_check.saturating_sub(host.last_seen_ms) > 120_000 {
                        return Err("目标电脑心跳已超时，请确认电脑端Alan保持运行".to_string());
                    }
                    if !host.remote_control_enabled {
                        return Err("目标电脑尚未在设置中开启「允许远程控制」".to_string());
                    }
                    if atts.iter().any(|a| {
                        a.local_path
                            .as_deref()
                            .is_some_and(|p| !p.trim().is_empty())
                    }) {
                        return Err(
                            "远程控电脑任务暂不支持纯本地路径附件，请重新选择 50MB 以内的文件发送"
                                .to_string(),
                        );
                    }
                    let total_b64: usize = atts.iter().map(|a| a.data_base64.len()).sum();
                    if total_b64 > 1_200_000 {
                        return Err("远程控电脑单次附件请控制在 900KB 以内".to_string());
                    }
                }
                (alias, None, None, ext_opt, brain_targets, None, target_dev)
            } else {
                let spec = resolve_provider(&provider_id)
                    .ok_or_else(|| "未找到对应的服务配置".to_string())?;
                let acc = locked
                    .store
                    .accounts
                    .iter()
                    .find(|a| a.provider_id == key.provider_id && a.uuid == key.uuid)
                    .ok_or_else(|| format!("未找到对应的 {} 账号", spec.info.short_name))?
                    .clone();
                if acc.auth_state != AuthState::Authenticated {
                    return Err(format!(
                        "请先完成该 {} 账号的登录授权",
                        spec.info.short_name
                    ));
                }
                let proxy_url = Self::resolve_account_effective_proxy(&locked.store, &acc)?;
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
                let cue_prof = if key.provider_id.is_cue() {
                    acc.active_cue_agent_uid
                        .as_deref()
                        .and_then(|aid| acc.cue_agents.iter().find(|p| p.agent_uid == aid))
                        .or_else(|| acc.cue_agents.iter().find(|p| !p.is_channel))
                        .or_else(|| acc.cue_agents.first())
                        .cloned()
                } else {
                    None
                };
                (
                    acc.alias,
                    proxy_url,
                    timezone,
                    None,
                    Vec::new(),
                    cue_prof,
                    None,
                )
            };

            let user_media = if atts.is_empty() {
                Vec::new()
            } else {
                Self::cache_user_upload_attachments(&locked.app_data_dir, &atts)?
            };
            #[cfg(desktop)]
            let cached_attach_note = if !user_media.is_empty() {
                Self::format_cached_attachment_paths(
                    &locked.app_data_dir,
                    &user_media,
                    locked.store.settings.computer_use.enabled,
                )
            } else {
                None
            };
            let now = now_ms();
            let user_msg_id = Uuid::new_v4().hyphenated().to_string();
            let user_msg = GroupChatMessage {
                id: user_msg_id.clone(),
                role: "user".to_string(),
                sender: None,
                sender_name: "我".to_string(),
                content: content.clone(),
                created_at_ms: now,
                status: GroupReplyStatus::Done,
                targets: vec![key.clone()],
                error: None,
                stage_label: None,
                hop_depth: 0,
                auto_routed_channel: None,
                media: user_media,
                pending_approval: None,
                remote_id: None,
                note_actions: Vec::new(),
                reply_to_id: None,
                task: None,
            };
            let assistant_id = Uuid::new_v4().hyphenated().to_string();
            let assistant_msg = GroupChatMessage {
                id: assistant_id.clone(),
                role: "assistant".to_string(),
                sender: Some(key.clone()),
                sender_name: alias,
                content: String::new(),
                created_at_ms: now.saturating_add(1),
                status: GroupReplyStatus::Sending,
                targets: Vec::new(),
                error: None,
                stage_label: Some(if remote_target_dev.is_some() {
                    "已发送至远程电脑执行…".to_string()
                } else {
                    "思考中…".to_string()
                }),
                hop_depth: 0,
                auto_routed_channel: None,
                media: Vec::new(),
                pending_approval: None,
                remote_id: None,
                note_actions: Vec::new(),
                reply_to_id: None,
                task: None,
            };

            let pos = locked
                .store
                .cue_direct_chats
                .iter()
                .position(|c| {
                    c.provider_id.as_ref().unwrap_or(&ProviderId::cue()) == &key.provider_id
                        && c.account_uuid == uuid
                })
                .unwrap_or_else(|| {
                    locked.store.cue_direct_chats.push(CueDirectChatRecord {
                        provider_id: if key.provider_id.is_cue() {
                            None
                        } else {
                            Some(key.provider_id.clone())
                        },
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
            if key.provider_id.is_cue() {
                if let Some(ref prof) = active_cue_agent {
                    let chat_ref = &mut locked.store.cue_direct_chats[pos];
                    // v31.14：发送前强制让当前话题与该 Agent/群聊 profile 对齐（含 thread_url = 该 profile 自己的 session_uid），
                    // 绝不把群聊消息发到 1v1 会话，也不把 1v1 消息发到群聊会话。
                    Self::bind_cue_chat_to_role(chat_ref, prof);
                }
            }
            let bound_thread = locked.store.cue_direct_chats[pos].thread_url.clone();
            if key.provider_id.is_cue() {
                let active_is_channel = active_cue_agent.as_ref().is_some_and(|p| p.is_channel);
                let bound_has_session = bound_thread
                    .as_deref()
                    .and_then(crate::protocol_cue::extract_session_uid_from_url)
                    .is_some();
                if active_is_channel && !bound_has_session {
                    return Err("该 Cue 群聊会话尚未就绪，请先点「同步 Agent」后再发送".to_string());
                }
                // V1.1.22（第 8 项）：Cue 单聊同样必须用「该 Agent 自己的明确 session」发送；
                // 只有账号本地尚无任何 Agent profile（首次使用）才允许沿旧逻辑首次拉取建立会话，绝不兜底串到别的会话。
                if !bound_has_session && active_cue_agent.is_some() {
                    return Err(
                        "当前 Cue Agent 会话尚未就绪（缺少明确 session 绑定），请点「同步 Agent」或重新选择该 Agent 后重试"
                            .to_string(),
                    );
                }
            }
            let last_remote_event_id = locked.store.cue_direct_chats[pos]
                .last_remote_event_id
                .clone();
            // v38（问题 7）：Muse 直聊不再拼接「以下是同一会话中的近期上下文……」提示词，直接发用户原文输入；
            // 仅自定义外部站点（is_external）保留上下文拼接，群聊上下文不变。
            let mut ctx_prompt = if key.provider_id.is_external() {
                let base_p = if content.is_empty() && !atts.is_empty() {
                    "请查看并处理我上传的附件。"
                } else {
                    content.as_str()
                };
                Self::build_muse_direct_prompt(&locked.store.cue_direct_chats[pos].messages, base_p)
                    .or_else(|| {
                        if content.is_empty() && !atts.is_empty() {
                            Some(base_p.to_string())
                        } else {
                            None
                        }
                    })
            } else if key.provider_id.is_cue() {
                active_cue_agent
                    .as_ref()
                    .and_then(|prof| Self::format_cue_role_prompt(prof, &content))
            } else {
                None
            };
            if locked.store.settings.ai_note_access_enabled {
                let note_prefix = note_agent::build_note_index_prompt(&locked.store.notes);
                let base_user = ctx_prompt.take().unwrap_or_else(|| {
                    if content.is_empty() && !atts.is_empty() {
                        "请查看并处理我上传的附件。".to_string()
                    } else {
                        content.clone()
                    }
                });
                ctx_prompt = Some(format!("{note_prefix}\n\n{base_user}"));
            }
            if !key.provider_id.is_external() {
                if let Some(cu_prefix) = Self::build_context_desktop_prompt(&locked) {
                    let chat_key = format!("direct:{}:{}", key.provider_id.as_str(), uuid);
                    crate::desktop_tools::reset_chat_desktop_session(&chat_key);
                    let base_user = ctx_prompt.take().unwrap_or_else(|| {
                        if content.is_empty() && !atts.is_empty() {
                            "请查看并处理我上传的附件。".to_string()
                        } else {
                            content.clone()
                        }
                    });
                    ctx_prompt = Some(format!("{cu_prefix}\n\n{base_user}"));
                }
            }
            #[cfg(desktop)]
            if let Some(ref attach_note) = cached_attach_note {
                let base_user = ctx_prompt.take().unwrap_or_else(|| {
                    if content.is_empty() && !atts.is_empty() {
                        "请查看并处理我上传的附件。".to_string()
                    } else {
                        content.clone()
                    }
                });
                ctx_prompt = Some(format!("{base_user}\n\n{attach_note}"));
            }
            let sync_user_msg = Self::sanitize_sync_message_for_event(&user_msg);
            // V1.1.12（第 11 项）：先把上一轮仍在输出/排队中的回复立即固化保存（已上屏的半截正文绝不清空、不覆盖）；
            // 空占位气泡直接移除，同时取消旧任务，避免旧轮与新轮相互覆盖或弹出「上轮回复未完成」错误。
            {
                let chat_key_poll = format!("{}:{}", key.provider_id.as_str(), uuid);
                crate::session_manager::proto_poller::cancel_watcher(&chat_key_poll);
                let msgs_prev = &mut locked.store.cue_direct_chats[pos].messages;
                let mut in_flight_ids: Vec<String> = Vec::new();
                let mut keep_flags: Vec<bool> = Vec::with_capacity(msgs_prev.len());
                for m in msgs_prev.iter_mut() {
                    let in_flight = m.role == "assistant"
                        && matches!(
                            m.status,
                            GroupReplyStatus::Queued
                                | GroupReplyStatus::Sending
                                | GroupReplyStatus::Streaming
                                | GroupReplyStatus::WaitingApproval
                        );
                    if in_flight {
                        in_flight_ids.push(m.id.clone());
                        if !m.content.trim().is_empty() {
                            // 固化已实际说出的全部内容
                            m.status = GroupReplyStatus::Done;
                            m.stage_label = None;
                            m.error = None;
                            m.pending_approval = None;
                            keep_flags.push(true);
                        } else {
                            // 尚未输出任何内容：移除空占位，不留红框
                            keep_flags.push(false);
                        }
                    } else {
                        keep_flags.push(true);
                    }
                }
                if keep_flags.iter().any(|k| !*k) {
                    let mut idx = 0usize;
                    msgs_prev.retain(|_| {
                        let keep = keep_flags.get(idx).copied().unwrap_or(true);
                        idx += 1;
                        keep
                    });
                }
                if let Ok(mut map) = self.direct_inflight_cancels.lock() {
                    for mid in in_flight_ids.iter() {
                        if let Some(tx) =
                            map.remove(&(key.provider_id.clone(), uuid.clone(), mid.clone()))
                        {
                            interrupted_cancels.push(tx);
                        }
                    }
                }
                if !in_flight_ids.is_empty() {
                    interrupted_prev_id = in_flight_ids.last().cloned();
                }
            }
            let msgs = &mut locked.store.cue_direct_chats[pos].messages;
            msgs.push(user_msg);
            msgs.push(assistant_msg);
            if let Err(error) = locked.persist_metadata() {
                let messages = &mut locked.store.cue_direct_chats[pos].messages;
                messages.truncate(messages.len() - 2);
                return Err(error);
            }
            if let Some(ref target_dev_id) = remote_target_dev {
                let local_dev_id = locked.store.settings.webdav.sync_device_id.clone();
                Self::spawn_self_hosted_event_push(
                    app,
                    &locked.store.settings.webdav,
                    &self.self_hosted_rt,
                    "remote_task_dispatch",
                    format!(
                        "{}:{}:{}",
                        target_dev_id,
                        key.provider_id.as_str(),
                        assistant_id
                    ),
                    crate::self_hosted_sync::SyncEventPayload::RemoteTaskDispatch {
                        target_device_id: target_dev_id.clone(),
                        source_device_id: local_dev_id,
                        provider_id: key.provider_id.clone(),
                        account_uuid: uuid.clone(),
                        user_msg_id: user_msg_id.clone(),
                        assistant_msg_id: assistant_id.clone(),
                        content: content.clone(),
                        attachments: atts.clone(),
                        created_at_ms: now,
                    },
                );
            } else {
                Self::spawn_self_hosted_event_push_with_media(
                    app,
                    &locked.store.settings.webdav,
                    &self.self_hosted_rt,
                    Some(locked.app_data_dir.clone()),
                    "direct_message_upsert",
                    format!("{}:{}:{}", key.provider_id.as_str(), uuid, sync_user_msg.id),
                    crate::self_hosted_sync::SyncEventPayload::DirectMessageUpsert {
                        provider_id: key.provider_id.clone(),
                        account_uuid: uuid.clone(),
                        thread_url: bound_thread.clone(),
                        message: sync_user_msg,
                    },
                );
            }
            let snap = Self::snapshot_from_locked(&locked);
            (
                remote_target_dev,
                proxy_url,
                timezone,
                external_agent,
                brain_targets,
                bound_thread,
                last_remote_event_id,
                ctx_prompt,
                user_msg_id,
                assistant_id,
                snap,
            )
        };
        // V1.1.12（第 11 项）：锁外立即通知旧任务停止（旧消息已固化 Done，旧任务收尾不会改内容），
        // 并在切换前补拉一次远端已落库部分（上一轮已输出但尚未回传的半截正文），按 remote_id/正文去重后有序上屏。
        if !interrupted_cancels.is_empty() {
            for tx in interrupted_cancels {
                let _ = tx.send(());
            }
            let mgr_prev = Arc::clone(self);
            let app_prev = app.clone();
            let key_prev = key.clone();
            let _ = interrupted_prev_id;
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(tokio::time::Duration::from_millis(350)).await;
                let _ = mgr_prev
                    .proto_pull_chat_after_interrupt(&app_prev, &key_prev)
                    .await;
            });
        }
        if key.provider_id.is_cue() {
            self.cancel_group_cue_watcher_for_account(&key.uuid);
        } else if key.provider_id.is_dot() {
            self.cancel_dot_watchers_for_account(&key.uuid);
        }
        self.emit_snapshot(app, &snap);
        crate::observability::record_feature("chat.direct.send");
        crate::observability::record_feature(&format!("provider.{}", key.provider_id.as_str()));
        if remote_target_device_id.is_none() {
            self.dispatch_direct_turn_with_brain_targets(
                app,
                key,
                proxy_url,
                timezone,
                external_agent,
                brain_targets,
                content,
                atts,
                bound_thread_url,
                last_remote_event_id,
                context_prompt,
                Some(user_msg_id),
                assistant_msg_id,
                true,
            );
        }

        Ok(snap)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn dispatch_direct_turn(
        self: &Arc<Self>,
        app: &AppHandle,
        key: AccountKey,
        proxy_url: Option<Url>,
        timezone: Option<String>,
        external_agent: Option<ExternalAgentRecord>,
        content: String,
        attachments: Vec<crate::protocol_client::DirectUploadAttachment>,
        bound_thread_url: Option<String>,
        last_remote_event_id: Option<String>,
        context_prompt: Option<String>,
        user_msg_id: Option<String>,
        assistant_msg_id: String,
        allow_read_followup: bool,
    ) {
        self.dispatch_direct_turn_with_brain_targets(
            app,
            key,
            proxy_url,
            timezone,
            external_agent,
            Vec::new(),
            content,
            attachments,
            bound_thread_url,
            last_remote_event_id,
            context_prompt,
            user_msg_id,
            assistant_msg_id,
            allow_read_followup,
        );
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_external_target_once(
        mgr: &Arc<Self>,
        #[cfg_attr(not(desktop), allow(unused_variables))] app_handle: &AppHandle,
        #[cfg_attr(not(desktop), allow(unused_variables))] channel_key: &AccountKey,
        #[cfg_attr(not(desktop), allow(unused_variables))] assistant_msg_id: &str,
        ext: &ExternalAgentRecord,
        prompt_to_send: &str,
        attachments: &[crate::protocol_client::DirectUploadAttachment],
        prog_tx: tokio::sync::mpsc::UnboundedSender<String>,
    ) -> Result<String, String> {
        #[cfg_attr(not(desktop), allow(unused_variables))]
        let (cu_settings, mcp_servers) = {
            let guard = mgr.inner.lock().await;
            (
                guard.store.settings.computer_use.clone(),
                guard.store.settings.mcp_servers.clone(),
            )
        };
        match ext.kind {
            ExternalAgentKind::OpenaiApi => {
                #[cfg(desktop)]
                {
                    let include_desktop_tools = ext.enable_computer_use && cu_settings.enabled;
                    let has_enabled_mcp = mcp_servers.iter().any(|s| s.enabled);
                    if include_desktop_tools || has_enabled_mcp {
                        let app_prog_ev = app_handle.clone();
                        let ext_name_ev = ext.name.clone();
                        let prog_tx_loop = prog_tx.clone();
                        let mgr_ap = Arc::clone(mgr);
                        let app_ap = app_handle.clone();
                        let pid_ap = channel_key.provider_id.clone();
                        let uuid_ap = channel_key.uuid.clone();
                        let mid_ap = assistant_msg_id.to_string();
                        let loop_sys = if include_desktop_tools {
                            "你是运行在多智能体管理台中的直连单聊助手，可使用桌面工具协助用户操作电脑，并用清晰结构化的中文回复结果。"
                        } else {
                            "你是运行在多智能体管理台中的直连单聊助手，可直接调用已接入的 MCP 扩展工具协助用户完成任务，并用清晰结构化的中文回复结果。"
                        };
                        let loop_res = crate::group_transport::execute_openai_computer_use_loop(
                            ext,
                            loop_sys,
                            prompt_to_send,
                            attachments,
                            &cu_settings,
                            &mcp_servers,
                            include_desktop_tools,
                            move |step, max_steps, action, partial| {
                                let _ = tauri::Emitter::emit(
                                    &app_prog_ev,
                                    "desktop-control-progress",
                                    crate::desktop_tools::DesktopControlProgress {
                                        active: true,
                                        step,
                                        max_steps,
                                        action,
                                        target_name: ext_name_ev.clone(),
                                    },
                                );
                                if !partial.trim().is_empty() {
                                    let _ = prog_tx_loop.send(partial);
                                }
                            },
                            move |req| {
                                let mgr_in = Arc::clone(&mgr_ap);
                                let app_in = app_ap.clone();
                                let pid_in = pid_ap.clone();
                                let uuid_in = uuid_ap.clone();
                                let mid_in = mid_ap.clone();
                                Box::pin(async move {
                                    let rx = crate::desktop_tools::register_approval_waiter(
                                        req.approval_id.clone(),
                                    );
                                    mgr_in
                                        .update_direct_reply(
                                            &app_in,
                                            &pid_in,
                                            &uuid_in,
                                            &mid_in,
                                            GroupReplyStatus::WaitingApproval,
                                            None,
                                            Some(None),
                                            None,
                                            None,
                                            Some(Some(req)),
                                            true,
                                        )
                                        .await;
                                    Ok(rx.await.unwrap_or_else(|_| "deny".to_string()))
                                })
                            },
                        )
                        .await;
                        let _ = tauri::Emitter::emit(
                            app_handle,
                            "desktop-control-progress",
                            crate::desktop_tools::DesktopControlProgress {
                                active: false,
                                step: 0,
                                max_steps: 0,
                                action: String::new(),
                                target_name: String::new(),
                            },
                        );
                        return loop_res;
                    }
                }
                #[cfg(not(desktop))]
                let _ = (&cu_settings, &mcp_servers);
                crate::group_transport::execute_openai_api_turn_with_attachments(
          ext,
          "你是运行在多智能体管理台中的直连单聊助手，请使用清晰结构化的中文或用户语言直接回复。",
          prompt_to_send,
          attachments,
          move |partial| {
            let _ = prog_tx.send(partial);
          },
        )
        .await
            }
            ExternalAgentKind::LocalCli => {
                #[cfg(desktop)]
                {
                    let cli_prompt = if let Some(doc_block) =
                        crate::doc_extract::format_extracted_documents_block(attachments)
                    {
                        if prompt_to_send.trim().is_empty() {
                            doc_block
                        } else {
                            format!("{prompt_to_send}\n\n{doc_block}")
                        }
                    } else {
                        prompt_to_send.to_string()
                    };
                    crate::group_transport::execute_local_cli_turn(
                        ext,
                        &cli_prompt,
                        move |partial| {
                            let _ = prog_tx.send(partial);
                        },
                    )
                    .await
                }
                #[cfg(not(desktop))]
                {
                    let _ = &prog_tx;
                    Err("移动端暂不支持执行本地 CLI 成员".to_string())
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_protocol_target_once(
        mgr: &Arc<Self>,
        app_handle: &AppHandle,
        target_key: &AccountKey,
        proxy_url: Option<Url>,
        timezone: Option<String>,
        prompt_to_send: &str,
        attachments: &[crate::protocol_client::DirectUploadAttachment],
        bound_thread_url: Option<&str>,
        last_remote_event_id: Option<&str>,
        use_muse_side_chat: bool,
        prog_tx: tokio::sync::mpsc::UnboundedSender<String>,
    ) -> DirectOutcomeData {
        if target_key.provider_id.is_pickle() {
            let options = {
                let locked = mgr.inner.lock().await;
                locked
                    .store
                    .accounts
                    .iter()
                    .find(|a| a.provider_id.is_pickle() && a.uuid == target_key.uuid)
                    .map(Self::pickle_options_from_account)
                    .unwrap_or_default()
            };
            crate::protocol_pickle::set_account_options(&target_key.uuid, options.clone());
            let tz = timezone.clone();
            let _channel_guard = mgr.acquire_account_protocol_channel(target_key).await;
            let outcome = crate::protocol_pickle::send_and_stream_reply(
                proxy_url.as_ref(),
                &target_key.uuid,
                tz.as_deref(),
                &options,
                prompt_to_send,
                attachments,
                bound_thread_url,
                Some(prog_tx.clone()),
            )
            .await;
            return DirectOutcomeData::Protocol {
                target_key: target_key.clone(),
                proxy_url,
                timezone: tz,
                cookie_header: String::new(),
                outcome,
            };
        }
        let dot_profile_dir = {
            let locked = mgr.inner.lock().await;
            locked.app_data_dir.join("profiles").join(&target_key.uuid)
        };
        let cookie_header = match mgr
            .read_protocol_cookie_header_for_key(app_handle, target_key)
            .await
        {
            Ok(c) => c,
            Err(hint) => {
                if target_key.provider_id.is_dot()
                    && crate::protocol_dot::has_oauth_credentials(&dot_profile_dir)
                {
                    String::new()
                } else {
                    return DirectOutcomeData::Protocol {
                        target_key: target_key.clone(),
                        proxy_url,
                        timezone,
                        cookie_header: String::new(),
                        outcome: crate::protocol_client::ProtocolOutcome::NeedsAuth(hint),
                    };
                }
            }
        };
        let has_dot_auth = target_key.provider_id.is_dot()
            && (crate::protocol_dot::has_oauth_credentials(&dot_profile_dir)
                || crate::protocol_dot::has_dot_auth_cookie(&cookie_header));
        if cookie_header.trim().is_empty() && !has_dot_auth {
            return DirectOutcomeData::Protocol {
                target_key: target_key.clone(),
                proxy_url,
                timezone,
                cookie_header: String::new(),
                outcome: crate::protocol_client::ProtocolOutcome::NeedsAuth(
                    "未检测到该账号的有效登录状态，请先完成登录".to_string(),
                ),
            };
        }

        let doc_block_opt = crate::doc_extract::format_extracted_documents_block(attachments);
        let effective_prompt_owned: String;
        let prompt_for_proto: &str = if let Some(doc_block) = doc_block_opt {
            effective_prompt_owned = if prompt_to_send.trim().is_empty() {
                doc_block
            } else {
                format!("{prompt_to_send}\n\n{doc_block}")
            };
            &effective_prompt_owned
        } else {
            prompt_to_send
        };

        let _channel_guard = mgr.acquire_account_protocol_channel(target_key).await;
        let initial_outcome = if target_key.provider_id.is_hark() {
            match tokio::time::timeout(
                HARK_PROTOCOL_TURN_TIMEOUT,
                crate::protocol_hark::send_and_poll_reply(
                    proxy_url.as_ref(),
                    &cookie_header,
                    timezone.as_deref(),
                    prompt_for_proto,
                    attachments,
                    bound_thread_url,
                    Some(prog_tx.clone()),
                    None,
                ),
            )
            .await
            {
                Ok(outcome) => outcome,
                Err(_) => {
                    eprintln!("[direct] Hark protocol turn hard-timeout after 150s");
                    protocol_turn_timeout_outcome("Hark", 150)
                }
            }
        } else if target_key.provider_id.is_muse() {
            if use_muse_side_chat {
                match tokio::time::timeout(
                    MUSE_PROTOCOL_TURN_TIMEOUT,
                    mgr.send_muse_side_chat_with_tracking(
                        target_key,
                        crate::protocol_muse::BRAIN_SIDE_CHAT_TITLE,
                        proxy_url.as_ref(),
                        &cookie_header,
                        prompt_for_proto,
                        attachments,
                        Some(prog_tx.clone()),
                        None,
                    ),
                )
                .await
                {
                    Ok(outcome) => outcome,
                    Err(_) => {
                        eprintln!(
                            "[direct] Muse protocol turn hard-timeout after 180s (side chat)"
                        );
                        protocol_turn_timeout_outcome("Muse", 180)
                    }
                }
            } else {
                match tokio::time::timeout(
                    MUSE_PROTOCOL_TURN_TIMEOUT,
                    mgr.send_muse_protocol_with_tracking(
                        target_key,
                        proxy_url.as_ref(),
                        &cookie_header,
                        prompt_for_proto,
                        attachments,
                        Some(prog_tx.clone()),
                        None,
                    ),
                )
                .await
                {
                    Ok(outcome) => outcome,
                    Err(_) => {
                        eprintln!("[direct] Muse protocol turn hard-timeout after 180s");
                        protocol_turn_timeout_outcome("Muse", 180)
                    }
                }
            }
        } else if target_key.provider_id.is_xiaodou() {
            let clear_ctx = {
                let mut locked = mgr.inner.lock().await;
                locked.xiaodou_pending_clear.remove(target_key)
            };
            crate::protocol_xiaodou::send_and_stream_reply(
                proxy_url.as_ref(),
                &cookie_header,
                prompt_for_proto,
                clear_ctx,
                Some(prog_tx.clone()),
                None,
            )
            .await
        } else if target_key.provider_id.is_gemini() {
            crate::protocol_gemini::send_and_stream_reply(
                &dot_profile_dir,
                &target_key.uuid,
                proxy_url.as_ref(),
                &cookie_header,
                prompt_for_proto,
                attachments,
                bound_thread_url.as_deref(),
                Some(prog_tx.clone()),
                None,
            )
            .await
        } else if target_key.provider_id.is_dot() {
            match crate::protocol_dot::send_and_stream_reply_with_meta(
                &dot_profile_dir,
                proxy_url.as_ref(),
                &cookie_header,
                prompt_for_proto,
                bound_thread_url,
                Some(prog_tx.clone()),
                None,
                false,
                timezone.as_deref(),
            )
            .await
            {
                crate::protocol_client::ProtocolOutcome::Ok(res) => {
                    crate::protocol_client::ProtocolOutcome::Ok(res.reply)
                }
                crate::protocol_client::ProtocolOutcome::NeedsAuth(m) => {
                    crate::protocol_client::ProtocolOutcome::NeedsAuth(m)
                }
                crate::protocol_client::ProtocolOutcome::FallbackWebView(m) => {
                    crate::protocol_client::ProtocolOutcome::FallbackWebView(m)
                }
                crate::protocol_client::ProtocolOutcome::NeedsApproval {
                    partial_text,
                    thread_url,
                    approval,
                } => crate::protocol_client::ProtocolOutcome::NeedsApproval {
                    partial_text,
                    thread_url,
                    approval,
                },
            }
        } else {
            let _cue_guard = mgr.acquire_cue_ws_turn(&target_key.uuid).await;
            match crate::protocol_cue::send_and_stream_reply_with_meta(
                proxy_url.as_ref(),
                &cookie_header,
                timezone.as_deref(),
                prompt_for_proto,
                bound_thread_url,
                last_remote_event_id,
                Some(prog_tx.clone()),
                None,
                None,
            )
            .await
            {
                crate::protocol_client::ProtocolOutcome::Ok(res) => {
                    crate::protocol_client::ProtocolOutcome::Ok(res.reply)
                }
                crate::protocol_client::ProtocolOutcome::NeedsAuth(m) => {
                    crate::protocol_client::ProtocolOutcome::NeedsAuth(m)
                }
                crate::protocol_client::ProtocolOutcome::FallbackWebView(m) => {
                    crate::protocol_client::ProtocolOutcome::FallbackWebView(m)
                }
                crate::protocol_client::ProtocolOutcome::NeedsApproval {
                    partial_text,
                    thread_url,
                    approval,
                } => crate::protocol_client::ProtocolOutcome::NeedsApproval {
                    partial_text,
                    thread_url,
                    approval,
                },
            }
        };
        let outcome = auto_resolve_protocol_approvals(
            &target_key.provider_id,
            proxy_url.as_ref(),
            &cookie_header,
            bound_thread_url,
            &mgr.auto_approve,
            true,
            initial_outcome,
            Some(prog_tx),
        )
        .await;
        DirectOutcomeData::Protocol {
            target_key: target_key.clone(),
            proxy_url,
            timezone,
            cookie_header,
            outcome,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn dispatch_direct_turn_with_brain_targets(
        self: &Arc<Self>,
        app: &AppHandle,
        key: AccountKey,
        proxy_url: Option<Url>,
        timezone: Option<String>,
        external_agent: Option<ExternalAgentRecord>,
        brain_targets: Vec<ResolvedBrainTarget>,
        content: String,
        attachments: Vec<crate::protocol_client::DirectUploadAttachment>,
        bound_thread_url: Option<String>,
        last_remote_event_id: Option<String>,
        context_prompt: Option<String>,
        user_msg_id: Option<String>,
        assistant_msg_id: String,
        allow_read_followup: bool,
    ) {
        let (cancel_tx, mut cancel_rx) = tokio::sync::oneshot::channel::<()>();
        {
            if let Ok(mut map) = self.direct_inflight_cancels.lock() {
                map.insert(
                    (
                        key.provider_id.clone(),
                        key.uuid.clone(),
                        assistant_msg_id.clone(),
                    ),
                    cancel_tx,
                );
            }
        }

        let mgr = Arc::clone(self);
        let app_handle = app.clone();
        let orig_content = content.clone();
        tauri::async_runtime::spawn(async move {
            let cancel_key = (
                key.provider_id.clone(),
                key.uuid.clone(),
                assistant_msg_id.clone(),
            );
            let resolved_targets = if !brain_targets.is_empty() {
                brain_targets
            } else if external_agent.is_none() && crate::storage::is_local_brain_channel_key(&key) {
                let locked = mgr.inner.lock().await;
                Self::resolve_local_brain_targets(&locked.store)
            } else {
                Vec::new()
            };

            if !resolved_targets.is_empty() {
                let (prog_tx, mut prog_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
                let mgr_prog = Arc::clone(&mgr);
                let app_prog = app_handle.clone();
                let pid_prog = key.provider_id.clone();
                let uuid_prog = key.uuid.clone();
                let mid_prog = assistant_msg_id.clone();
                let fwd_handle = tauri::async_runtime::spawn(async move {
                    let mut last_emit = std::time::Instant::now()
                        .checked_sub(std::time::Duration::from_secs(1))
                        .unwrap_or_else(std::time::Instant::now);
                    let mut latest_text: Option<String> = None;
                    while let Some(partial) = prog_rx.recv().await {
                        latest_text = Some(partial);
                        if last_emit.elapsed() >= std::time::Duration::from_millis(120) {
                            if let Some(txt) = latest_text.take() {
                                last_emit = std::time::Instant::now();
                                mgr_prog
                                    .update_direct_reply(
                                        &app_prog,
                                        &pid_prog,
                                        &uuid_prog,
                                        &mid_prog,
                                        GroupReplyStatus::Streaming,
                                        Some(txt),
                                        None,
                                        None,
                                        None,
                                        None,
                                        false,
                                    )
                                    .await;
                            }
                        }
                    }
                    if let Some(txt) = latest_text {
                        mgr_prog
                            .update_direct_reply(
                                &app_prog,
                                &pid_prog,
                                &uuid_prog,
                                &mid_prog,
                                GroupReplyStatus::Streaming,
                                Some(txt),
                                None,
                                None,
                                None,
                                None,
                                false,
                            )
                            .await;
                    }
                });

                let base_prompt = context_prompt.clone().unwrap_or_else(|| content.clone());
                let cu_prefix_for_proto = {
                    let locked = mgr.inner.lock().await;
                    Self::build_context_desktop_prompt(&locked)
                };
                let brain_chat_key = format!("direct:{}:{}", key.provider_id.as_str(), key.uuid);
                let mut final_data: Option<DirectOutcomeData> = None;
                let total_targets = resolved_targets.len();
                let outcome_opt = tokio::select! {
                  _ = &mut cancel_rx => {
                    crate::desktop_tools::trigger_emergency_stop();
                    None
                  }
                  res = async {
                    for (idx, target) in resolved_targets.into_iter().enumerate() {
                      let has_next = idx + 1 < total_targets;
                      let attempt_data = match target {
                        ResolvedBrainTarget::External(ext) => {
                          let r = Self::execute_external_target_once(
                            &mgr,
                            &app_handle,
                            &key,
                            &assistant_msg_id,
                            &ext,
                            &base_prompt,
                            &attachments,
                            prog_tx.clone(),
                          )
                          .await;
                          DirectOutcomeData::External {
                            external_agent: ext,
                            result: r,
                          }
                        }
                        ResolvedBrainTarget::Protocol {
                          account,
                          proxy_url: t_proxy,
                          timezone: t_tz,
                        } => {
                          let t_key = AccountKey {
                            provider_id: account.provider_id.clone(),
                            uuid: account.uuid.clone(),
                          };
                          let proto_prompt = if let Some(ref prefix) = cu_prefix_for_proto {
                            let is_desktop_followup = base_prompt.contains("[本机桌面控制执行结果]");
                            if !is_desktop_followup {
                              crate::desktop_tools::reset_chat_desktop_session(&brain_chat_key);
                            }
                            if base_prompt.contains(prefix.as_str()) {
                              base_prompt.clone()
                            } else {
                              format!("{prefix}\n\n{base_prompt}")
                            }
                          } else {
                            base_prompt.clone()
                          };
                          let use_bound = if t_key.provider_id.is_hark()
                            || t_key.provider_id.is_cue()
                            || t_key.provider_id.is_dot()
                            || t_key.provider_id.is_pickle()
                          {
                            bound_thread_url.as_deref()
                          } else {
                            None
                          };
                          Self::execute_protocol_target_once(
                            &mgr,
                            &app_handle,
                            &t_key,
                            t_proxy,
                            t_tz,
                            &proto_prompt,
                            &attachments,
                            use_bound,
                            None,
                            true,
                            prog_tx.clone(),
                          )
                          .await
                        }
                      };

                      let retry_next = match &attempt_data {
                        DirectOutcomeData::External { result: Ok(_), .. } => false,
                        DirectOutcomeData::External { result: Err(_), .. } => has_next,
                        DirectOutcomeData::Protocol { outcome, .. } => match outcome {
                          crate::protocol_client::ProtocolOutcome::Ok(_)
                          | crate::protocol_client::ProtocolOutcome::NeedsApproval { .. } => false,
                          crate::protocol_client::ProtocolOutcome::NeedsAuth(_)
                          | crate::protocol_client::ProtocolOutcome::FallbackWebView(_) => has_next,
                        },
                      };
                      final_data = Some(attempt_data);
                      if !retry_next {
                        break;
                      }
                    }
                    final_data
                  } => res,
                };
                drop(prog_tx);
                if let Ok(mut map) = mgr.direct_inflight_cancels.lock() {
                    map.remove(&cancel_key);
                }
                let Some(chosen) = outcome_opt else {
                    fwd_handle.abort();
                    let _ = mgr
                        .finalize_cancelled_direct_reply(&app_handle, &key, &assistant_msg_id)
                        .await;
                    return;
                };
                let _ = fwd_handle.await;

                match chosen {
                    DirectOutcomeData::External {
                        external_agent: ext,
                        result,
                    } => match result {
                        Ok(final_text) => {
                            let (clean_text, media) = mgr
                                .process_reply_text_and_media(
                                    final_text,
                                    Vec::new(),
                                    &key.provider_id,
                                    None,
                                    "",
                                )
                                .await;
                            let final_reply_copy = clean_text.clone();
                            mgr.update_direct_reply(
                                &app_handle,
                                &key.provider_id,
                                &key.uuid,
                                &assistant_msg_id,
                                GroupReplyStatus::Done,
                                Some(clean_text),
                                Some(None),
                                if media.is_empty() { None } else { Some(media) },
                                None,
                                Some(None),
                                true,
                            )
                            .await;
                            mgr.handle_direct_reply_note_actions(
                                &app_handle,
                                &key,
                                &None,
                                &None,
                                &Some(ext),
                                &orig_content,
                                &assistant_msg_id,
                                &final_reply_copy,
                                allow_read_followup,
                            )
                            .await;
                        }
                        Err(err) => {
                            mgr.update_direct_reply(
                                &app_handle,
                                &key.provider_id,
                                &key.uuid,
                                &assistant_msg_id,
                                GroupReplyStatus::Error,
                                None,
                                Some(Some(err)),
                                None,
                                None,
                                Some(None),
                                true,
                            )
                            .await;
                        }
                    },
                    DirectOutcomeData::Protocol {
                        target_key,
                        proxy_url: t_proxy,
                        timezone: t_tz,
                        cookie_header,
                        outcome,
                        ..
                    } => match outcome {
                        crate::protocol_client::ProtocolOutcome::Ok(mut reply) => {
                            let (clean_text, cached_media) = mgr
                                .process_reply_text_and_media(
                                    std::mem::take(&mut reply.text),
                                    reply.media,
                                    &target_key.provider_id,
                                    t_proxy.as_ref(),
                                    &cookie_header,
                                )
                                .await;
                            reply.text = clean_text;
                            let media = if cached_media.is_empty() {
                                None
                            } else {
                                Some(cached_media)
                            };
                            let final_reply_copy = reply.text.clone();
                            mgr.update_direct_reply(
                                &app_handle,
                                &key.provider_id,
                                &key.uuid,
                                &assistant_msg_id,
                                GroupReplyStatus::Done,
                                Some(reply.text),
                                Some(None),
                                media,
                                reply.thread_url,
                                Some(None),
                                true,
                            )
                            .await;
                            let has_desktop_actions =
                                !crate::desktop_tools::parse_desktop_action_blocks(
                                    &final_reply_copy,
                                )
                                .is_empty();
                            mgr.handle_direct_reply_note_actions(
                                &app_handle,
                                &key,
                                &t_proxy,
                                &t_tz,
                                &None,
                                &orig_content,
                                &assistant_msg_id,
                                &final_reply_copy,
                                allow_read_followup && !has_desktop_actions,
                            )
                            .await;
                            mgr.handle_direct_reply_desktop_actions(
                                &app_handle,
                                &key,
                                &t_proxy,
                                &t_tz,
                                &orig_content,
                                &assistant_msg_id,
                                &final_reply_copy,
                            )
                            .await;
                        }
                        crate::protocol_client::ProtocolOutcome::NeedsAuth(msg) => {
                            mgr.invalidate_windows_protocol_cookie_cache(&base_account_key(
                                &target_key,
                            ));
                            mgr.update_direct_reply(
                                &app_handle,
                                &key.provider_id,
                                &key.uuid,
                                &assistant_msg_id,
                                GroupReplyStatus::NeedsAuth,
                                None,
                                Some(Some(msg)),
                                None,
                                None,
                                Some(None),
                                true,
                            )
                            .await;
                        }
                        crate::protocol_client::ProtocolOutcome::NeedsApproval {
                            partial_text,
                            thread_url,
                            approval,
                        } => {
                            let partial_opt = if partial_text.trim().is_empty() {
                                None
                            } else {
                                Some(partial_text)
                            };
                            mgr.update_direct_reply(
                                &app_handle,
                                &key.provider_id,
                                &key.uuid,
                                &assistant_msg_id,
                                GroupReplyStatus::WaitingApproval,
                                partial_opt,
                                Some(None),
                                None,
                                thread_url,
                                Some(Some(approval)),
                                true,
                            )
                            .await;
                        }
                        crate::protocol_client::ProtocolOutcome::FallbackWebView(msg) => {
                            crate::observability::log_event(
                                "WARN",
                                "protocol",
                                &format!(
                                    "direct {} FallbackWebView: {msg}",
                                    key.provider_id.as_str()
                                ),
                            );
                            let msg = crate::protocol_client::decorate_local_proxy_refused_message(
                                t_proxy.as_ref(),
                                msg,
                            );
                            mgr.update_direct_reply(
                                &app_handle,
                                &key.provider_id,
                                &key.uuid,
                                &assistant_msg_id,
                                GroupReplyStatus::Error,
                                None,
                                Some(Some(msg)),
                                None,
                                None,
                                Some(None),
                                true,
                            )
                            .await;
                        }
                    },
                }
                return;
            }

            if let Some(ext) = external_agent {
                let (prog_tx, mut prog_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
                let mgr_prog = Arc::clone(&mgr);
                let app_prog = app_handle.clone();
                let pid_prog = key.provider_id.clone();
                let uuid_prog = key.uuid.clone();
                let mid_prog = assistant_msg_id.clone();
                let fwd_handle = tauri::async_runtime::spawn(async move {
                    while let Some(partial) = prog_rx.recv().await {
                        mgr_prog
                            .update_direct_reply(
                                &app_prog,
                                &pid_prog,
                                &uuid_prog,
                                &mid_prog,
                                GroupReplyStatus::Streaming,
                                Some(partial),
                                None,
                                None,
                                None,
                                None,
                                false,
                            )
                            .await;
                    }
                });

                let prompt_to_send = context_prompt.unwrap_or(content);
                let ext_res = tokio::select! {
                  _ = &mut cancel_rx => {
                    crate::desktop_tools::trigger_emergency_stop();
                    None
                  }
                  res = Self::execute_external_target_once(
                    &mgr,
                    &app_handle,
                    &key,
                    &assistant_msg_id,
                    &ext,
                    &prompt_to_send,
                    &attachments,
                    prog_tx.clone(),
                  ) => Some(res),
                };
                drop(prog_tx);
                if let Ok(mut map) = mgr.direct_inflight_cancels.lock() {
                    map.remove(&cancel_key);
                }
                if ext_res.is_none() {
                    fwd_handle.abort();
                    let _ = mgr
                        .finalize_cancelled_direct_reply(&app_handle, &key, &assistant_msg_id)
                        .await;
                    return;
                }
                let _ = fwd_handle.await;
                match ext_res.unwrap() {
                    Ok(final_text) => {
                        let (clean_text, media) = mgr
                            .process_reply_text_and_media(
                                final_text,
                                Vec::new(),
                                &key.provider_id,
                                proxy_url.as_ref(),
                                "",
                            )
                            .await;
                        let final_reply_copy = clean_text.clone();
                        mgr.update_direct_reply(
                            &app_handle,
                            &key.provider_id,
                            &key.uuid,
                            &assistant_msg_id,
                            GroupReplyStatus::Done,
                            Some(clean_text),
                            Some(None),
                            if media.is_empty() { None } else { Some(media) },
                            None,
                            Some(None),
                            true,
                        )
                        .await;
                        mgr.handle_direct_reply_note_actions(
                            &app_handle,
                            &key,
                            &proxy_url,
                            &timezone,
                            &Some(ext),
                            &orig_content,
                            &assistant_msg_id,
                            &final_reply_copy,
                            allow_read_followup,
                        )
                        .await;
                    }
                    Err(err_msg) => {
                        mgr.update_direct_reply(
                            &app_handle,
                            &key.provider_id,
                            &key.uuid,
                            &assistant_msg_id,
                            GroupReplyStatus::Error,
                            None,
                            Some(Some(err_msg)),
                            None,
                            None,
                            Some(None),
                            true,
                        )
                        .await;
                    }
                }
                return;
            }

            let dot_profile_dir = {
                let locked = mgr.inner.lock().await;
                locked.app_data_dir.join("profiles").join(&key.uuid)
            };
            let cookie_header = mgr
                .read_protocol_cookie_header_for_key(&app_handle, &key)
                .await
                .unwrap_or_default();
            let has_dot_auth = key.provider_id.is_dot()
                && (crate::protocol_dot::has_oauth_credentials(&dot_profile_dir)
                    || crate::protocol_dot::has_dot_auth_cookie(&cookie_header));
            let missing_auth = if key.provider_id.is_pickle() {
                false
            } else if key.provider_id.is_dot() {
                !has_dot_auth
            } else {
                cookie_header.trim().is_empty()
                    || (key.provider_id.is_cue()
                        && crate::protocol_cue::extract_cue_token(&cookie_header).is_none())
                    || (key.provider_id.is_xiaodou()
                        && crate::protocol_xiaodou::extract_xiaodou_session(&cookie_header)
                            .is_none())
                    || (key.provider_id.is_gemini()
                        && !crate::protocol_gemini::has_gemini_auth_cookie(&cookie_header))
            };
            if missing_auth {
                if let Ok(mut map) = mgr.direct_inflight_cancels.lock() {
                    map.remove(&cancel_key);
                }
                let hint = if key.provider_id.is_cue() {
                    "缺少 Cue 登录凭据，请重新授权".to_string()
                } else if key.provider_id.is_dot() {
                    "请点击「打开系统浏览器登录」完成 OpenAI 授权".to_string()
                } else if key.provider_id.is_xiaodou() {
                    "缺少小豆（豆包）登录 Cookie，请切回网页登录或导入 Cookie".to_string()
                } else if key.provider_id.is_gemini() {
                    "缺少 Gemini 登录 Cookie（需包含 __Secure-1PSID），请导入 Cookie".to_string()
                } else {
                    "未读取到登录 Cookie，请切回网页端刷新或重新登录".to_string()
                };
                mgr.update_direct_reply(
                    &app_handle,
                    &key.provider_id,
                    &key.uuid,
                    &assistant_msg_id,
                    GroupReplyStatus::NeedsAuth,
                    None,
                    Some(Some(hint)),
                    None,
                    None,
                    Some(None),
                    true,
                )
                .await;
                return;
            }

            let (prog_tx, mut prog_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
            // v39.7.4：本轮流式正文静默跟踪（主 select 与 prog_rx 转发任务共享）。
            let stream_silence =
                std::sync::Arc::new(std::sync::Mutex::new(DirectStreamSilence::default()));
            let silence_prog = std::sync::Arc::clone(&stream_silence);
            let mgr_prog = Arc::clone(&mgr);
            let app_prog = app_handle.clone();
            let pid_prog = key.provider_id.clone();
            let uuid_prog = key.uuid.clone();
            let mid_prog = assistant_msg_id.clone();
            let fwd_handle = tauri::async_runtime::spawn(async move {
                let mut last_emit = std::time::Instant::now()
                    .checked_sub(std::time::Duration::from_secs(1))
                    .unwrap_or_else(std::time::Instant::now);
                let mut latest_text: Option<String> = None;
                while let Some(partial) = prog_rx.recv().await {
                    // v39.7.4：只把非空文本计入静默跟踪；字符数变长才算「有新字符增长」并刷新时间戳。
                    let chars = partial.chars().count();
                    if chars > 0 {
                        if let Ok(mut st) = silence_prog.lock() {
                            if chars > st.max_chars || st.text.is_none() {
                                st.max_chars = st.max_chars.max(chars);
                                st.text = Some(partial.clone());
                                st.last_growth_at = Some(std::time::Instant::now());
                            }
                        }
                    }
                    latest_text = Some(partial);
                    if last_emit.elapsed() >= std::time::Duration::from_millis(120) {
                        if let Some(txt) = latest_text.take() {
                            last_emit = std::time::Instant::now();
                            mgr_prog
                                .update_direct_reply(
                                    &app_prog,
                                    &pid_prog,
                                    &uuid_prog,
                                    &mid_prog,
                                    GroupReplyStatus::Streaming,
                                    Some(txt),
                                    None,
                                    None,
                                    None,
                                    None,
                                    false,
                                )
                                .await;
                        }
                    }
                }
                if let Some(txt) = latest_text {
                    mgr_prog
                        .update_direct_reply(
                            &app_prog,
                            &pid_prog,
                            &uuid_prog,
                            &mid_prog,
                            GroupReplyStatus::Streaming,
                            Some(txt),
                            None,
                            None,
                            None,
                            None,
                            false,
                        )
                        .await;
                }
            });

            // v31.9：Cue 流式阶段按 Agent 实时拆泡（每个 Agent 独立气泡 + 独立「输入中」状态，不合并到群名气泡）。
            let is_cue_turn = key.provider_id.is_cue();
            let (cue_tx, cue_rx) =
                tokio::sync::mpsc::unbounded_channel::<crate::protocol_cue::CueStreamUpdate>();
            let cue_fwd_handle = if is_cue_turn {
                let mgr_cue = Arc::clone(&mgr);
                let app_cue = app_handle.clone();
                let key_cue = key.clone();
                let mid_cue = assistant_msg_id.clone();
                let ck_cue = cookie_header.clone();
                let px_cue = proxy_url.clone();
                let mut cue_rx = cue_rx;
                Some(tauri::async_runtime::spawn(async move {
                    // v31.13：流式快照合并节流——Cue 每个 token 块都会发一份累计 CueStreamUpdate，
                    // 这里按 ~100ms 合并成最新一帧再写状态并广播快照（首帧/终态/通道关闭时立即刷出），
                    // 避免 ManagerSnapshot 每 token 克隆+序列化+整页重绘（WebView2 内存与 CPU 大降）。
                    const CUE_STREAM_COALESCE_MS: u64 = 100;
                    let mut last_flush = std::time::Instant::now()
                        .checked_sub(std::time::Duration::from_millis(CUE_STREAM_COALESCE_MS))
                        .unwrap_or_else(std::time::Instant::now);
                    'outer: loop {
                        let Some(mut upd) = cue_rx.recv().await else {
                            break 'outer;
                        };
                        let mut channel_closed = false;
                        loop {
                            let remaining =
                                std::time::Duration::from_millis(CUE_STREAM_COALESCE_MS)
                                    .saturating_sub(last_flush.elapsed());
                            if remaining.is_zero() {
                                break;
                            }
                            match tokio::time::timeout(remaining, cue_rx.recv()).await {
                                Ok(Some(newer)) => {
                                    // CueStreamUpdate 是累计快照：窗口内只保留最新一帧，无损合并。
                                    upd = newer;
                                }
                                Ok(None) => {
                                    channel_closed = true;
                                    break;
                                }
                                Err(_) => break,
                            }
                        }
                        last_flush = std::time::Instant::now();
                        let need_ids: std::collections::HashSet<String> = upd
                            .bubbles
                            .iter()
                            .filter(|b| b.sender_name.is_none())
                            .filter_map(|b| b.sender_agent_id.clone())
                            .chain(
                                upd.typing_agent_ids
                                    .iter()
                                    .filter(|id| {
                                        crate::protocol_cue::cached_cue_agent_name(id).is_none()
                                    })
                                    .cloned(),
                            )
                            .collect();
                        if !need_ids.is_empty() {
                            mgr_cue
                                .ensure_cue_agent_names_known(
                                    &app_cue,
                                    &key_cue.uuid,
                                    Some(&ck_cue),
                                    px_cue.as_ref(),
                                    &need_ids,
                                )
                                .await;
                            for b in &mut upd.bubbles {
                                if b.sender_name.is_none() {
                                    b.sender_name = b
                                        .sender_agent_id
                                        .as_deref()
                                        .and_then(crate::protocol_cue::cached_cue_agent_name);
                                }
                            }
                        }
                        mgr_cue
                            .apply_cue_stream_update(&app_cue, &key_cue, &mid_cue, upd)
                            .await;
                        if channel_closed {
                            break 'outer;
                        }
                    }
                }))
            } else {
                None
            };

            let mut proxy_url = proxy_url;
            let mut cue_meta: Option<(
                Option<String>,
                Option<String>,
                Option<String>,
                Option<String>,
                Vec<crate::protocol_cue::CueReplyBubble>,
            )> = None;
            let mut dot_followup_meta: Option<crate::protocol_dot::DotFollowupMeta> = None;
            // v39.7：本机内置 sing-box / 代理池路由端口 Connection refused 自愈——重建后重试一次（仅当发送本身失败时）。
            let mut send_attempt_no: u8 = 0;
            let outcome_opt = loop {
                cue_meta = None;
                dot_followup_meta = None;
                // v39.7.4：每次尝试（含代理自愈重试）都从干净的静默状态开始计时。
                if let Ok(mut st) = stream_silence.lock() {
                    *st = DirectStreamSilence::default();
                }
                let attempt_outcome = tokio::select! {
                _ = &mut cancel_rx => None,
                // v39.7.4：已吐出非空回复正文后连续 8 秒无任何新字符增长 → 直接按正常回复收尾，
                // drop 掉仍在死等的协议 Future（不再让用户点「停止」）。未吐字前该分支永不完成。
                silent_text = wait_direct_stream_silence(
                  std::sync::Arc::clone(&stream_silence),
                  std::time::Duration::from_secs(DIRECT_STREAM_SILENCE_SECS),
                ) => {
                  eprintln!(
                    "[direct] protocol stream silent {}s after non-empty text ({} chars), finalize early",
                    DIRECT_STREAM_SILENCE_SECS,
                    silent_text.chars().count()
                  );
                  Some(crate::protocol_client::ProtocolOutcome::Ok(
                    crate::protocol_client::ProtocolReply {
                      text: silent_text,
                      media: Vec::new(),
                      thread_url: bound_thread_url.clone(),
                    },
                  ))
                }
                res = async {
                  let _channel_guard = mgr.acquire_account_protocol_channel(&key).await;
                  let initial_outcome = if key.provider_id.is_hark() {
                    let hark_prompt = context_prompt.as_deref().unwrap_or(&content);
                    match tokio::time::timeout(
                      HARK_PROTOCOL_TURN_TIMEOUT,
                      crate::protocol_hark::send_and_poll_reply(
                        proxy_url.as_ref(),
                        &cookie_header,
                        timezone.as_deref(),
                        hark_prompt,
                        &attachments,
                        bound_thread_url.as_deref(),
                        Some(prog_tx.clone()),
                        None,
                      ),
                    )
                    .await
                    {
                      Ok(outcome) => outcome,
                      Err(_) => {
                        eprintln!("[direct] Hark protocol turn hard-timeout after 150s");
                        protocol_turn_timeout_outcome("Hark", 150)
                      }
                    }
                  } else if key.provider_id.is_muse() {
                    let prompt_to_send = context_prompt.as_deref().unwrap_or(&content);
                    match tokio::time::timeout(
                      MUSE_PROTOCOL_TURN_TIMEOUT,
                      mgr.send_muse_protocol_with_tracking(
                        &key,
                        proxy_url.as_ref(),
                        &cookie_header,
                        prompt_to_send,
                        &attachments,
                        Some(prog_tx.clone()),
                        None,
                      ),
                    )
                    .await
                    {
                      Ok(outcome) => outcome,
                      Err(_) => {
                        eprintln!("[direct] Muse protocol turn hard-timeout after 180s");
                        protocol_turn_timeout_outcome("Muse", 180)
                      }
                    }
                  } else if key.provider_id.is_xiaodou() {
                    let clear_ctx = {
                      let mut locked = mgr.inner.lock().await;
                      locked.xiaodou_pending_clear.remove(&key)
                    };
                    let xd_prompt = context_prompt.as_deref().unwrap_or(&content);
                    crate::protocol_xiaodou::send_and_stream_reply_in_channel(
                      proxy_url.as_ref(),
                      &cookie_header,
                      xd_prompt,
                      clear_ctx,
                      bound_thread_url.as_deref(),
                      false,
                      Some(prog_tx.clone()),
                      None,
                    )
                    .await
                  } else if key.provider_id.is_gemini() {
                    let g_prompt = context_prompt.as_deref().unwrap_or(&content);
                    crate::protocol_gemini::send_and_stream_reply(
                      &dot_profile_dir,
                      &key.uuid,
                      proxy_url.as_ref(),
                      &cookie_header,
                      g_prompt,
                      &attachments,
                      bound_thread_url.as_deref(),
                      Some(prog_tx.clone()),
                      None,
                    )
                    .await
                  } else if key.provider_id.is_dot() {
                    let dot_prompt = context_prompt.as_deref().unwrap_or(&content);
                    match crate::protocol_dot::send_and_stream_reply_with_meta(
                      &dot_profile_dir,
                      proxy_url.as_ref(),
                      &cookie_header,
                      dot_prompt,
                      bound_thread_url.as_deref(),
                      Some(prog_tx.clone()),
                      None,
                      false,
                      timezone.as_deref(),
                    )
                    .await
                    {
                      crate::protocol_client::ProtocolOutcome::Ok(res) => {
                        dot_followup_meta = res.followup_meta;
                        crate::protocol_client::ProtocolOutcome::Ok(res.reply)
                      }
                      crate::protocol_client::ProtocolOutcome::NeedsAuth(m) => {
                        crate::protocol_client::ProtocolOutcome::NeedsAuth(m)
                      }
                      crate::protocol_client::ProtocolOutcome::FallbackWebView(m) => {
                        crate::protocol_client::ProtocolOutcome::FallbackWebView(m)
                      }
                      crate::protocol_client::ProtocolOutcome::NeedsApproval {
                        partial_text,
                        thread_url,
                        approval,
                      } => crate::protocol_client::ProtocolOutcome::NeedsApproval {
                        partial_text,
                        thread_url,
                        approval,
                      },
                    }
                  } else if key.provider_id.is_pickle() {
                    let pick_prompt = context_prompt.as_deref().unwrap_or(&content);
                    let pick_opts = {
                      let locked = mgr.inner.lock().await;
                      locked
                        .store
                        .accounts
                        .iter()
                        .find(|a| a.provider_id.is_pickle() && a.uuid == key.uuid)
                        .map(Self::pickle_options_from_account)
                        .unwrap_or_default()
                    };
                    crate::protocol_pickle::set_account_options(&key.uuid, pick_opts.clone());
                    crate::protocol_pickle::send_and_stream_reply(
                      proxy_url.as_ref(),
                      &key.uuid,
                      timezone.as_deref(),
                      &pick_opts,
                      pick_prompt,
                      &attachments,
                      bound_thread_url.as_deref(),
                      Some(prog_tx.clone()),
                    )
                    .await
                  } else {
                    let _cue_guard = mgr.acquire_cue_ws_turn(&key.uuid).await;
                    let cue_prompt = context_prompt.as_deref().unwrap_or(&content);
                    match crate::protocol_cue::send_and_stream_reply_with_meta_attachments(
                      proxy_url.as_ref(),
                      &cookie_header,
                      timezone.as_deref(),
                      cue_prompt,
                      bound_thread_url.as_deref(),
                      last_remote_event_id.as_deref(),
                      None,
                      Some(cue_tx.clone()),
                      &attachments,
                      None,
                    )
                    .await
                    {
                      crate::protocol_client::ProtocolOutcome::Ok(res) => {
                        // v31.8：Cue 群聊多 Agent 拆气泡——先按 agentId 补全发送者名（未知 id 自动刷新 ListAgentsV2）。
                        let mut bubbles = res.bubbles;
                        let need_ids: std::collections::HashSet<String> = bubbles
                          .iter()
                          .filter(|b| b.sender_name.is_none())
                          .filter_map(|b| b.sender_agent_id.clone())
                          .collect();
                        if !need_ids.is_empty() {
                          mgr
                            .ensure_cue_agent_names_known(
                              &app_handle,
                              &key.uuid,
                              Some(&cookie_header),
                              proxy_url.as_ref(),
                              &need_ids,
                            )
                            .await;
                          for b in &mut bubbles {
                            if b.sender_name.is_none() {
                              b.sender_name = b
                                .sender_agent_id
                                .as_deref()
                                .and_then(crate::protocol_cue::cached_cue_agent_name);
                            }
                          }
                        }
                        let first_bubble = bubbles.first().cloned();
                        let mut placeholder_rid = res.assistant_remote_id.clone();
                        let mut placeholder_name = res.sender_name.clone();
                        let mut reply = res.reply;
                        if let Some(ref fb) = first_bubble {
                          if !fb.text.trim().is_empty() {
                            reply.text = fb.text.clone();
                          }
                          if !fb.media.is_empty() {
                            reply.media = fb.media.clone();
                          }
                          placeholder_rid = Some(fb.remote_id.clone());
                          if fb.sender_name.is_some() {
                            placeholder_name = fb.sender_name.clone();
                          }
                        }
                        cue_meta = Some((
                          res.last_event_id,
                          res.user_remote_id,
                          placeholder_rid,
                          placeholder_name,
                          bubbles,
                        ));
                        crate::protocol_client::ProtocolOutcome::Ok(reply)
                      }
                      crate::protocol_client::ProtocolOutcome::NeedsAuth(m) => {
                        crate::protocol_client::ProtocolOutcome::NeedsAuth(m)
                      }
                      crate::protocol_client::ProtocolOutcome::FallbackWebView(m) => {
                        crate::protocol_client::ProtocolOutcome::FallbackWebView(m)
                      }
                      crate::protocol_client::ProtocolOutcome::NeedsApproval {
                        partial_text,
                        thread_url,
                        approval,
                      } => crate::protocol_client::ProtocolOutcome::NeedsApproval {
                        partial_text,
                        thread_url,
                        approval,
                      },
                    }
                  };
                  auto_resolve_protocol_approvals(
                    &key.provider_id,
                    proxy_url.as_ref(),
                    &cookie_header,
                    bound_thread_url.as_deref(),
                    &mgr.auto_approve,
                    true,
                    initial_outcome,
                    Some(prog_tx.clone()),
                  )
                  .await
                } => Some(res),
                };
                if send_attempt_no == 0 {
                    if let Some(crate::protocol_client::ProtocolOutcome::FallbackWebView(msg)) =
                        attempt_outcome.as_ref()
                    {
                        if crate::protocol_client::looks_like_local_proxy_refused(msg) {
                            if let Some(next_proxy) = mgr
                                .recover_local_proxy_for_retry(
                                    &app_handle,
                                    &key,
                                    proxy_url.as_ref(),
                                )
                                .await
                            {
                                eprintln!("[direct] local sing-box proxy refused, rebuilt and retrying once: {msg}");
                                proxy_url = next_proxy;
                                send_attempt_no = 1;
                                continue;
                            }
                        }
                    }
                }
                break attempt_outcome;
            };

            if let Ok(mut map) = mgr.direct_inflight_cancels.lock() {
                map.remove(&cancel_key);
            }
            // v31.9：关闭流式通道并等流式拆泡任务收尾（cancel 分支同样会结束）。
            // v39.7.4：暂停下发本轮进度后必须显式 drop(prog_tx)——否则 fwd_handle.await 永远等不到 recv() 返回 None，
            // 全部 7 个协议吐完字都会卡在「输入中… 停止」（这是此前通用挂起的根因）。
            drop(prog_tx);
            drop(cue_tx);
            if outcome_opt.is_none() {
                fwd_handle.abort();
                if let Some(h) = cue_fwd_handle {
                    let _ = h.await;
                }
                let _ = mgr
                    .finalize_cancelled_direct_reply(&app_handle, &key, &assistant_msg_id)
                    .await;
                return;
            }
            let _ = fwd_handle.await;
            if let Some(h) = cue_fwd_handle {
                let _ = h.await;
            }

            match outcome_opt.unwrap() {
                crate::protocol_client::ProtocolOutcome::Ok(mut reply) => {
                    let (clean_text, cached_media) = mgr
                        .process_reply_text_and_media(
                            std::mem::take(&mut reply.text),
                            reply.media,
                            &key.provider_id,
                            proxy_url.as_ref(),
                            &cookie_header,
                        )
                        .await;
                    reply.text = clean_text;
                    let media = if cached_media.is_empty() {
                        None
                    } else {
                        Some(cached_media)
                    };
                    if let Some((last_ev_id, user_rid, asst_rid, asst_sender_name, cue_bubbles)) =
                        cue_meta
                    {
                        let mut locked = mgr.inner.lock().await;
                        let mut appended_extra = false;
                        let chat_idx_opt = locked.store.cue_direct_chats.iter().position(|c| {
                            c.provider_id.as_ref().unwrap_or(&ProviderId::cue()) == &key.provider_id
                                && c.account_uuid == key.uuid
                        });
                        if let Some(chat_idx) = chat_idx_opt {
                            // v31.14：先定位锚点消息所在话题（当前话题或归档话题）——切标签后后台完成的群聊/1v1 回复仍各归各的话题。
                            let slot_opt = Self::cue_message_slot(
                                &locked.store.cue_direct_chats[chat_idx],
                                assistant_msg_id.as_str(),
                            );
                            let owner_profile_name: Option<String> = slot_opt
                                .and_then(|slot| {
                                    Self::cue_slot_topic_id(
                                        &locked.store.cue_direct_chats[chat_idx],
                                        slot,
                                    )
                                })
                                .as_deref()
                                .and_then(|tid| tid.strip_prefix("cue-agent-"))
                                .and_then(|uid| {
                                    locked
                                        .store
                                        .accounts
                                        .iter()
                                        .find(|a| a.provider_id.is_cue() && a.uuid == key.uuid)
                                        .and_then(|acc| {
                                            acc.cue_agents.iter().find(|p| p.agent_uid == uid)
                                        })
                                        .map(|p| p.name.clone())
                                })
                                .filter(|s| {
                                    !s.trim().is_empty()
                                        && !crate::protocol_cue::looks_like_raw_cue_id(s)
                                });
                            if let Some(slot) = slot_opt {
                                let clean_sender_name: Option<String> = asst_sender_name
                                    .as_deref()
                                    .map(str::trim)
                                    .filter(|s| {
                                        !s.is_empty()
                                            && !s.contains('@')
                                            && !crate::protocol_cue::looks_like_raw_cue_id(s)
                                    })
                                    .map(str::to_string);
                                let chat = &mut locked.store.cue_direct_chats[chat_idx];
                                if let Some(msgs) = Self::cue_slot_messages_mut(chat, slot) {
                                    // v31.9：把本轮流式阶段已经建好的独立气泡按 remote_id 对齐收尾（内容/发送者/状态 Done）；
                                    // 若流式阶段没来得及创建（极快返回），则按原 v31.8 逻辑补建，绝不重复。
                                    let mut anchor_named_by_bubble = false;
                                    if !cue_bubbles.is_empty() {
                                        let base_ts = msgs
                                            .iter()
                                            .find(|m| m.id == assistant_msg_id)
                                            .map(|m| m.created_at_ms)
                                            .unwrap_or_else(now_ms);
                                        // v31.16：本轮额外气泡的下限时间 = max(锚点占位时间, 本轮用户消息时间)，
                                        // 绝不比用户提问或前一条消息更早（避免远端 ev_ts 时钟差把本轮回复排到提问前面）。
                                        let prev_user_ts = msgs
                                            .iter()
                                            .position(|m| m.id == assistant_msg_id)
                                            .map(|i| {
                                                msgs[..i]
                                                    .iter()
                                                    .rev()
                                                    .find(|m| m.role == "user")
                                                    .map(|m| m.created_at_ms)
                                                    .unwrap_or(0)
                                            })
                                            .unwrap_or(0);
                                        let bubble_floor_ts = base_ts.max(prev_user_ts);
                                        let anchor_fallback_name =
                                            msgs.iter()
                                                .find(|m| m.id == assistant_msg_id)
                                                .map(|m| m.sender_name.clone())
                                                .filter(|s| {
                                                    !s.trim().is_empty()
                          && !s.contains('@')
                          && !crate::protocol_cue::looks_like_raw_cue_id(s)
                                                })
                                                .or_else(|| owner_profile_name.clone())
                                                .unwrap_or_else(|| "助手".to_string());
                                        for (idx, bubble) in cue_bubbles.iter().enumerate() {
                                            if bubble.remote_id.trim().is_empty() {
                                                continue;
                                            }
                                            let clean_name = bubble
                                                .sender_name
                                                .clone()
                                                .filter(|s| {
                                                    !s.trim().is_empty()
                            && !s.contains('@')
                            && !crate::protocol_cue::looks_like_raw_cue_id(s)
                                                })
                                                .or_else(|| {
                                                    bubble.sender_agent_id.as_deref().and_then(
                                                        crate::protocol_cue::cached_cue_agent_name,
                                                    )
                                                })
                                                .or_else(|| owner_profile_name.clone());
                                            let found_remote = msgs.iter().position(|m| {
                                                m.remote_id.as_deref()
                                                    == Some(bubble.remote_id.as_str())
                                            });
                                            if let Some(pos) = found_remote {
                                                let m = &mut msgs[pos];
                                                if !bubble.text.trim().is_empty() {
                                                    m.content = bubble.text.clone();
                                                }
                                                if let Some(n) = clean_name.clone() {
                                                    m.sender_name = n;
                                                    if m.id == assistant_msg_id {
                                                        anchor_named_by_bubble = true;
                                                    }
                                                }
                                                if !bubble.media.is_empty() {
                                                    m.media = bubble.media.clone();
                                                }
                                                m.status = GroupReplyStatus::Done;
                                                m.stage_label = None;
                                                m.error = None;
                                                appended_extra = true;
                                                continue;
                                            }
                                            if idx == 0 {
                                                if let Some(m) = msgs
                                                    .iter_mut()
                                                    .find(|m| m.id == assistant_msg_id)
                                                {
                                                    m.remote_id = Some(bubble.remote_id.clone());
                                                    if !bubble.text.trim().is_empty() {
                                                        m.content = bubble.text.clone();
                                                    }
                                                    if let Some(n) = clean_name.clone() {
                                                        m.sender_name = n;
                                                        anchor_named_by_bubble = true;
                                                    }
                                                    if !bubble.media.is_empty() {
                                                        m.media = bubble.media.clone();
                                                    }
                                                    m.status = GroupReplyStatus::Done;
                                                    m.stage_label = None;
                                                    appended_extra = true;
                                                    continue;
                                                }
                                            }
                                            let prev_max_ts = msgs
                                                .iter()
                                                .map(|m| m.created_at_ms)
                                                .max()
                                                .unwrap_or(0);
                                            let bubble_ts = if bubble.created_at_ms > 0 {
                                                bubble.created_at_ms
                                            } else {
                                                base_ts.saturating_add(idx as u64)
                                            };
                                            let created_at_ms = bubble_ts
                                                .max(bubble_floor_ts)
                                                .max(prev_max_ts.saturating_add(1));
                                            let extra_msg = GroupChatMessage {
                                                // V1.1.18（B4）：同 id 撞名时加短 uuid 后缀，保证消息 id 唯一。
                                                id: {
                                                    let base = format!("cue-{}", bubble.remote_id);
                                                    if msgs.iter().any(|m| m.id == base) {
                                                        format!(
                                                            "cue-{}-{}",
                                                            bubble.remote_id,
                                                            &uuid::Uuid::new_v4()
                                                                .simple()
                                                                .to_string()[..8]
                                                        )
                                                    } else {
                                                        base
                                                    }
                                                },
                                                role: "assistant".to_string(),
                                                sender: Some(key.clone()),
                                                sender_name: clean_name.unwrap_or_else(|| {
                                                    anchor_fallback_name.clone()
                                                }),
                                                content: bubble.text.clone(),
                                                created_at_ms,
                                                status: GroupReplyStatus::Done,
                                                targets: Vec::new(),
                                                error: None,
                                                stage_label: None,
                                                hop_depth: 0,
                                                auto_routed_channel: None,
                                                media: bubble.media.clone(),
                                                pending_approval: None,
                                                remote_id: Some(bubble.remote_id.clone()),
                                                note_actions: Vec::new(),
                                                reply_to_id: None,
                                                task: None,
                                            };
                                            msgs.push(extra_msg);
                                            appended_extra = true;
                                        }
                                    }
                                    if let Some(ref sname) = clean_sender_name {
                                        if !anchor_named_by_bubble {
                                            if let Some(m) =
                                                msgs.iter_mut().find(|m| m.id == assistant_msg_id)
                                            {
                                                m.sender_name = sname.clone();
                                            }
                                        }
                                    }
                                    if Self::reconcile_cue_messages(msgs) {
                                        appended_extra = true;
                                    }
                                    if let Some(ref urid) = user_rid {
                                        if let Some(uid) = user_msg_id.as_deref() {
                                            if let Some(um) = msgs.iter_mut().find(|m| m.id == uid)
                                            {
                                                um.remote_id = Some(urid.clone());
                                            }
                                        }
                                    }
                                    if let Some(rid) = asst_rid {
                                        if let Some(m) =
                                            msgs.iter_mut().find(|m| m.id == assistant_msg_id)
                                        {
                                            m.remote_id = Some(rid);
                                        }
                                    }
                                }
                                if let Some(eid) = last_ev_id {
                                    if slot.0 {
                                        chat.last_remote_event_id = Some(eid);
                                    } else if let Some(i) = slot.1 {
                                        if let Some(topic) = chat.archived_topics.get_mut(i) {
                                            topic.last_remote_event_id = Some(eid);
                                        }
                                    }
                                }
                            }
                        }
                        if appended_extra {
                            let _ = locked.persist_metadata();
                        }
                    }
                    if let Some(ref dmeta) = dot_followup_meta {
                        if dmeta.initial_remote_ids.len() == 1 {
                            let mut locked = mgr.inner.lock().await;
                            if let Some(chat) = locked.store.cue_direct_chats.iter_mut().find(|c| {
                                c.provider_id.as_ref().unwrap_or(&ProviderId::cue())
                                    == &key.provider_id
                                    && c.account_uuid == key.uuid
                            }) {
                                if let Some(m) =
                                    chat.messages.iter_mut().find(|m| m.id == assistant_msg_id)
                                {
                                    m.remote_id = Some(dmeta.initial_remote_ids[0].clone());
                                } else {
                                    for topic in &mut chat.archived_topics {
                                        if let Some(m) = topic
                                            .messages
                                            .iter_mut()
                                            .find(|m| m.id == assistant_msg_id)
                                        {
                                            m.remote_id = Some(dmeta.initial_remote_ids[0].clone());
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    let final_reply_copy = reply.text.clone();
                    let reply_thread_for_followup = reply.thread_url.clone();
                    mgr.update_direct_reply(
                        &app_handle,
                        &key.provider_id,
                        &key.uuid,
                        &assistant_msg_id,
                        GroupReplyStatus::Done,
                        Some(reply.text),
                        Some(None),
                        media,
                        reply.thread_url,
                        Some(None),
                        true,
                    )
                    .await;
                    let has_desktop_actions =
                        !crate::desktop_tools::parse_desktop_action_blocks(&final_reply_copy)
                            .is_empty();
                    if let Some(dmeta) = dot_followup_meta.clone() {
                        if !has_desktop_actions {
                            mgr.spawn_direct_dot_followup_watcher(
                                &app_handle,
                                key.clone(),
                                assistant_msg_id.clone(),
                                dot_profile_dir.clone(),
                                proxy_url.clone(),
                                cookie_header.clone(),
                                timezone.clone(),
                                orig_content.clone(),
                                dmeta,
                            );
                        }
                    }
                    // v39.7.5：全协议 +30s / +90s 静默补拉——收到第 1 条正常回复后触发。
                    // v40（第 2 回合放宽）：本轮落回「收到，主人」零回复兜底时也照样补拉 2 次；
                    // 抓到真回复就原地替换兜底气泡，抓不到则保持原样不动（桌面操作回合一概不触发）。
                    let is_fallback_no_reply =
                        final_reply_copy.trim() == crate::protocol_client::DELIVERED_NO_REPLY_TEXT;
                    let is_normal_reply =
                        !final_reply_copy.trim().is_empty() && !is_fallback_no_reply;
                    if (is_normal_reply || is_fallback_no_reply) && !has_desktop_actions {
                        mgr.spawn_direct_silent_followup(
                            &app_handle,
                            key.clone(),
                            assistant_msg_id.clone(),
                            proxy_url.clone(),
                            cookie_header.clone(),
                            timezone.clone(),
                            reply_thread_for_followup.or_else(|| bound_thread_url.clone()),
                            dot_profile_dir.clone(),
                            dot_followup_meta.clone(),
                        );
                    }
                    mgr.handle_direct_reply_note_actions(
                        &app_handle,
                        &key,
                        &proxy_url,
                        &timezone,
                        &None,
                        &orig_content,
                        &assistant_msg_id,
                        &final_reply_copy,
                        allow_read_followup && !has_desktop_actions,
                    )
                    .await;
                    mgr.handle_direct_reply_desktop_actions(
                        &app_handle,
                        &key,
                        &proxy_url,
                        &timezone,
                        &orig_content,
                        &assistant_msg_id,
                        &final_reply_copy,
                    )
                    .await;
                    let mgr_q = Arc::clone(&mgr);
                    let app_q = app_handle.clone();
                    let key_q = key.clone();
                    tauri::async_runtime::spawn(async move {
                        if key_q.provider_id.is_cue() {
                            let _ = mgr_q.refresh_cue_account_status(&app_q, &key_q.uuid).await;
                        } else {
                            let _ = mgr_q
                                .refresh_lightweight_account_status(&app_q, key_q, false)
                                .await;
                        }
                    });
                }
                crate::protocol_client::ProtocolOutcome::NeedsAuth(msg) => {
                    mgr.invalidate_windows_protocol_cookie_cache(&base_account_key(&key));
                    if key.provider_id.is_cue() {
                        mgr.stop_cue_realtime_listener(&key.uuid);
                    }
                    mgr.update_direct_reply(
                        &app_handle,
                        &key.provider_id,
                        &key.uuid,
                        &assistant_msg_id,
                        GroupReplyStatus::NeedsAuth,
                        None,
                        Some(Some(msg)),
                        None,
                        None,
                        Some(None),
                        true,
                    )
                    .await;
                }
                crate::protocol_client::ProtocolOutcome::NeedsApproval {
                    partial_text,
                    thread_url,
                    approval,
                } => {
                    let partial_opt = if partial_text.trim().is_empty() {
                        None
                    } else {
                        Some(partial_text)
                    };
                    mgr.update_direct_reply(
                        &app_handle,
                        &key.provider_id,
                        &key.uuid,
                        &assistant_msg_id,
                        GroupReplyStatus::WaitingApproval,
                        partial_opt,
                        Some(None),
                        None,
                        thread_url,
                        Some(Some(approval)),
                        true,
                    )
                    .await;
                }
                crate::protocol_client::ProtocolOutcome::FallbackWebView(msg) => {
                    // v39.7：若是本机代理端口拒连，明确提示具体端口（内置 sing-box 已尝试唤醒；外部端口如 7897 未开启一目了然）。
                    let msg = crate::protocol_client::decorate_local_proxy_refused_message(
                        proxy_url.as_ref(),
                        msg,
                    );
                    // V1.1.13：Muse 任何形式的 HTTP 429 统一转成友好中文冷却提示（含剩余秒数），不再只甩冷冰冰的 HTTP 429；
                    // 已有流式正文不覆盖（content 传 None），保留原「重试」按钮。
                    let msg = if key.provider_id.is_muse() {
                        crate::protocol_muse::humanize_muse_error(&cookie_header, msg)
                    } else {
                        msg
                    };
                    mgr.update_direct_reply(
                        &app_handle,
                        &key.provider_id,
                        &key.uuid,
                        &assistant_msg_id,
                        GroupReplyStatus::Error,
                        None,
                        Some(Some(msg)),
                        None,
                        None,
                        Some(None),
                        true,
                    )
                    .await;
                    if key.provider_id.is_cue() {
                        let is_custom = {
                            let locked = mgr.inner.lock().await;
                            locked
                                .store
                                .accounts
                                .iter()
                                .find(|a| a.provider_id == key.provider_id && a.uuid == key.uuid)
                                .is_some_and(Self::is_active_cue_role_custom)
                        };
                        if !is_custom {
                            mgr.sync_cue_direct_messages(&app_handle, &key.uuid).await;
                            mgr.ensure_cue_realtime_listener(&app_handle, key.uuid.clone());
                        }
                    }
                }
            }
        });
    }

    /// v39.7.5：发消息后 +30s / +90s 两次低开销静默补拉历史/回复（Muse / Hark / Cue / Dot / 小豆）。
    /// - 触发条件：仅在已收到第 1 条正常回复之后（调用方已判断）；与「收到，主人」零回复兜底互不冲突；
    /// - 若拉到新的后续消息 → 静默追加到该会话并按 remote_id / 内容去重；若两次都没拉到 → 什么都不做；
    /// - 会话已删除 / 账号已退出 / 用户又新发了消息 / 窗口隐到托盘 → 安全跳过或取消，不泄漏不卡顿。
    /// - Gemini 目前没有可用的历史回读 RPC（StreamGenerate 一次流式结束即落定），回拉为无操作。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn spawn_direct_silent_followup(
        self: &Arc<Self>,
        _app: &AppHandle,
        key: AccountKey,
        assistant_msg_id: String,
        _proxy_url: Option<Url>,
        _cookie_header: String,
        timezone: Option<String>,
        thread_url: Option<String>,
        dot_profile_dir: PathBuf,
        dot_meta: Option<crate::protocol_dot::DotFollowupMeta>,
    ) {
        // V1.1.12（第 9/10 项合并）：统一增量拉取调度器——发后 +30s / +90s 静默补拉 + 长尾每 5 分钟静默巡检（最长 1 小时），
        // 与「切回会话/刷新补拉」「全协议主动消息轮询」共用同一份 since_ms / remote_id / 规范化正文去重表与单会话并发锁。
        let _ = self;
        crate::session_manager::proto_poller::register_followup_watcher(
            key,
            assistant_msg_id,
            timezone,
            thread_url,
            dot_profile_dir,
            dot_meta,
        );
    }

    /// v39.7.5：静默补拉的协议适配层——按平台拉取“可能的后续助手消息”候选列表 (remote_id, text, media, created_ms)。
    #[allow(clippy::too_many_arguments)]
    async fn silent_followup_pull(
        &self,
        key: &AccountKey,
        proxy_url: Option<&Url>,
        cookie_header: &str,
        timezone: Option<&str>,
        thread_url: Option<&str>,
        dot_profile_dir: &Path,
        dot_meta: Option<&crate::protocol_dot::DotFollowupMeta>,
        since_ms: u64,
    ) -> Vec<(Option<String>, String, Vec<GroupMediaAttachment>, u64)> {
        use crate::protocol_client::ProtocolOutcome;
        let mut out: Vec<(Option<String>, String, Vec<GroupMediaAttachment>, u64)> = Vec::new();
        if key.provider_id.is_cue() {
            if let ProtocolOutcome::Ok((_, _, msgs, _)) =
                crate::protocol_cue::fetch_session_messages(proxy_url, cookie_header, thread_url)
                    .await
            {
                for m in msgs {
                    if m.role != "assistant" || m.content.trim().is_empty() {
                        continue;
                    }
                    if m.created_at_ms > 0 && m.created_at_ms.saturating_add(3_000) < since_ms {
                        continue;
                    }
                    out.push((Some(m.id), m.content, Vec::new(), m.created_at_ms));
                }
            }
        } else if key.provider_id.is_muse() {
            let sid =
                thread_url.and_then(crate::protocol_muse::parse_muse_session_id_from_thread_url);
            // V1.1.16（第 13 项）：Muse 多条同步（发后补拉同样拿回本轮全部 assistant 消息，各自真实时间戳 + remote_id 防重）
            if let ProtocolOutcome::Ok(list) = crate::protocol_muse::sync_session_replies_since(
                proxy_url,
                cookie_header,
                sid.as_deref(),
                since_ms,
            )
            .await
            {
                for (reply, created_at_ms, remote_id, role) in list {
                    // V1.1.4：必须带真实 created_at_ms 且晚于本次发送时间（since_ms）；无有效时间戳时绝不把历史旧回复填 0 重塞底部
                    if role != "assistant" {
                        continue;
                    }
                    if (!reply.text.trim().is_empty() || !reply.media.is_empty())
                        && created_at_ms > 0
                        && created_at_ms.saturating_add(3_000) >= since_ms
                    {
                        out.push((remote_id, reply.text, reply.media, created_at_ms));
                    }
                }
            }
        } else if key.provider_id.is_hark() {
            if let ProtocolOutcome::Ok(list) =
                crate::protocol_hark::fetch_recent_assistant_messages(
                    proxy_url,
                    cookie_header,
                    thread_url,
                    timezone,
                )
                .await
            {
                for (id, text, created_at_ms) in list {
                    // V1.1.6（P0）：只有时间戳可信（>0）才按 since_ms 过滤；缺时间戳（0）时不再一律丢弃——
                    // Hark 结构化卡片等真实新回复经常不带时间字段，旧逻辑会把它们误筛掉，锚点永远卡在「收到，主人」。
                    // 0 时间戳候选交给调用方：先按 remote_id / 正文与已有消息去重，只允许替换「收到，主人」或追加新气泡。
                    if created_at_ms > 0 && created_at_ms.saturating_add(3_000) < since_ms {
                        continue;
                    }
                    out.push((Some(id), text, Vec::new(), created_at_ms));
                }
            }
        } else if key.provider_id.is_dot() {
            if let Some(meta) = dot_meta {
                if let ProtocolOutcome::Ok(snap) = crate::protocol_dot::poll_room_dot_messages(
                    dot_profile_dir,
                    proxy_url,
                    cookie_header,
                    meta,
                    false,
                )
                .await
                {
                    for m in snap.messages {
                        if m.text.trim().is_empty() {
                            continue;
                        }
                        if m.created_at_ms > 0 && m.created_at_ms.saturating_add(3_000) < since_ms {
                            continue;
                        }
                        out.push((Some(m.id), m.text, m.media, m.created_at_ms));
                    }
                }
            }
        } else if key.provider_id.is_xiaodou() {
            let cid = thread_url
                .and_then(crate::protocol_xiaodou::parse_xiaodou_conv_id_from_thread_url)
                .unwrap_or_default();
            let since_sec = ((since_ms / 1000) as i64) - 3;
            if let ProtocolOutcome::Ok(list) =
                crate::protocol_xiaodou::fetch_followup_assistant_messages(
                    proxy_url,
                    cookie_header,
                    &cid,
                    since_sec,
                )
                .await
            {
                for (id, role, text, media, created_at_ms) in list {
                    // V1.1.4：保留真实 created_at_ms（create_time 秒 → 毫秒），不再填 0
                    if role != "assistant" {
                        continue;
                    }
                    if created_at_ms > 0 && created_at_ms.saturating_add(3_000) < since_ms {
                        continue;
                    }
                    out.push((Some(id), text, media, created_at_ms));
                }
            }
        }
        // Gemini：目前没有可用的历史回读 RPC（StreamGenerate 一次流式结束即落定），这里安全地返回空。
        out
    }

    pub(super) async fn finalize_cancelled_direct_reply(
        self: &Arc<Self>,
        app: &AppHandle,
        key: &AccountKey,
        msg_id: &str,
    ) -> ManagerSnapshot {
        let snap = {
            let mut locked = self.inner.lock().await;
            let mut sync_cancel_msg: Option<(crate::storage::GroupChatMessage, Option<String>)> =
                None;
            let mut removed_empty_anchor = false;
            // v31.15：Cue 群聊（is_channel）话题 id / thread_url 集合——用于判断本条占位是否属于群聊。
            let (cue_group_topic_ids, cue_group_thread_urls): (Vec<String>, Vec<String>) =
                if key.provider_id.is_cue() {
                    locked
                        .store
                        .accounts
                        .iter()
                        .find(|a| a.provider_id.is_cue() && a.uuid == key.uuid)
                        .map(|acc| {
                            acc.cue_agents
                                .iter()
                                .filter(|p| p.is_channel)
                                .map(|p| {
                                    let tid = format!("cue-agent-{}", p.agent_uid);
                                    let sid = p.session_uid.trim();
                                    let url = if sid.is_empty() {
                                        String::new()
                                    } else {
                                        format!("https://cue.im/chat/{sid}")
                                    };
                                    (tid, url)
                                })
                                .unzip()
                        })
                        .unwrap_or_default()
                } else {
                    (Vec::new(), Vec::new())
                };
            if let Some(chat) = locked.store.cue_direct_chats.iter_mut().find(|c| {
                c.provider_id.as_ref().unwrap_or(&ProviderId::cue()) == &key.provider_id
                    && c.account_uuid == key.uuid
            }) {
                // v31.14：只落定锚点消息所在话题（当前或归档）里的同轮气泡，切标签后取消旧话题也不会误伤/留在错误话题。
                if let Some(slot) = Self::cue_message_slot(chat, msg_id) {
                    let owner_thread = Self::cue_slot_thread_url(chat, slot);
                    // v31.15：Cue 群聊里用户点停止时，完全空的占位气泡直接移除——
                    // 不再落成带群名（sender_name）的「已停止生成」错误气泡。
                    let owner_topic_id = Self::cue_slot_topic_id(chat, slot);
                    let in_cue_group_chat = key.provider_id.is_cue()
                        && (owner_topic_id
                            .as_deref()
                            .is_some_and(|tid| cue_group_topic_ids.iter().any(|g| g == tid))
                            || owner_thread
                                .as_deref()
                                .is_some_and(|url| cue_group_thread_urls.iter().any(|g| g == url)));
                    if let Some(msgs) = Self::cue_slot_messages_mut(chat, slot) {
                        // v31.9：取消时把同一轮所有仍处于流式/思考中的 Cue 气泡（多 Agent 各自气泡）一并落定，避免卡在「输入中…」。
                        let mut remove_empty: Vec<usize> = Vec::new();
                        for (i, msg) in msgs.iter_mut().enumerate() {
                            if msg.role != "assistant" {
                                continue;
                            }
                            if !matches!(
                                msg.status,
                                GroupReplyStatus::Queued
                                    | GroupReplyStatus::Sending
                                    | GroupReplyStatus::Streaming
                                    | GroupReplyStatus::WaitingApproval
                            ) {
                                continue;
                            }
                            let is_anchor = msg.id == msg_id;
                            msg.stage_label = None;
                            msg.pending_approval = None;
                            let completely_empty = msg.content.trim().is_empty()
                                && msg.media.is_empty()
                                && msg.note_actions.is_empty();
                            if is_anchor && in_cue_group_chat && completely_empty {
                                remove_empty.push(i);
                                removed_empty_anchor = true;
                                continue;
                            }
                            if msg.content.trim().is_empty()
                                && msg.media.is_empty()
                                && msg.remote_id.is_none()
                                && !is_anchor
                            {
                                remove_empty.push(i);
                                continue;
                            }
                            if msg.content.trim().is_empty() && is_anchor {
                                msg.status = GroupReplyStatus::Error;
                                msg.error = Some("已手动停止生成".to_string());
                            } else {
                                msg.status = GroupReplyStatus::Done;
                                msg.error = None;
                            }
                            if is_anchor {
                                sync_cancel_msg = Some((
                                    Self::sanitize_sync_message_for_event(msg),
                                    owner_thread.clone(),
                                ));
                            }
                        }
                        for i in remove_empty.into_iter().rev() {
                            msgs.remove(i);
                        }
                        Self::reconcile_cue_messages(msgs);
                    }
                }
                locked.cue_stream_typing.remove(&key.uuid);
            }
            if removed_empty_anchor && sync_cancel_msg.is_none() {
                locked.last_direct_stream_push_ms.remove(msg_id);
                locked.persist_or_notify(MessageWrites::Only(msg_id));
            }
            if let Some((sync_msg, tid)) = sync_cancel_msg {
                locked.last_direct_stream_push_ms.remove(&sync_msg.id);
                locked.persist_or_notify(MessageWrites::Only(msg_id));
                Self::spawn_self_hosted_event_push_with_media(
                    app,
                    &locked.store.settings.webdav,
                    &self.self_hosted_rt,
                    Some(locked.app_data_dir.clone()),
                    "direct_message_upsert",
                    format!("{}:{}:{}", key.provider_id.as_str(), key.uuid, sync_msg.id),
                    crate::self_hosted_sync::SyncEventPayload::DirectMessageUpsert {
                        provider_id: key.provider_id.clone(),
                        account_uuid: key.uuid.clone(),
                        thread_url: tid,
                        message: sync_msg,
                    },
                );
            }
            Self::snapshot_from_locked(&locked)
        };
        self.emit_snapshot(app, &snap);
        snap
    }

    pub async fn cancel_direct_message(
        self: &Arc<Self>,
        app: &AppHandle,
        raw_provider: &str,
        raw_uuid: &str,
        msg_id: &str,
    ) -> Result<ManagerSnapshot, String> {
        let provider_id =
            ProviderId::parse(raw_provider).ok_or_else(|| "无效的服务标识".to_string())?;
        let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
        let key = AccountKey {
            provider_id: provider_id.clone(),
            uuid: uuid.clone(),
        };
        if let Ok(mut map) = self.direct_inflight_cancels.lock() {
            if let Some(tx) = map.remove(&(provider_id.clone(), uuid.clone(), msg_id.to_string())) {
                let _ = tx.send(());
            }
        }
        if provider_id.is_external() {
            let remote_cancel = {
                let locked = self.inner.lock().await;
                locked
                    .store
                    .external_agents
                    .iter()
                    .find(|e| e.account_key() == key)
                    .and_then(|e| Self::resolve_remote_target_for_external(&locked, e))
                    .map(|target_device_id| {
                        (target_device_id, locked.store.settings.webdav.clone())
                    })
            };
            if let Some((target_device_id, webdav)) = remote_cancel {
                crate::extensions::verify_remote_control_sync_access(app, &webdav.url).await?;
                Self::spawn_self_hosted_event_push(
                    app,
                    &webdav,
                    &self.self_hosted_rt,
                    "remote_task_cancel",
                    format!("{}:{}:{}", target_device_id, provider_id.as_str(), msg_id),
                    crate::self_hosted_sync::SyncEventPayload::RemoteTaskCancel {
                        target_device_id,
                        provider_id,
                        account_uuid: uuid,
                        msg_id: msg_id.to_string(),
                    },
                );
            }
        }
        Ok(self
            .finalize_cancelled_direct_reply(app, &key, msg_id)
            .await)
    }

    pub async fn retry_direct_message(
        self: &Arc<Self>,
        app: &AppHandle,
        raw_provider: &str,
        raw_uuid: &str,
        msg_id: &str,
    ) -> Result<ManagerSnapshot, String> {
        let provider_id =
            ProviderId::parse(raw_provider).ok_or_else(|| "无效的服务标识".to_string())?;
        if !provider_id.is_cue()
            && !provider_id.is_hark()
            && !provider_id.is_muse()
            && !provider_id.is_xiaodou()
            && !provider_id.is_dot()
            && !provider_id.is_external()
        {
            return Err("该服务暂不支持原生协议单聊".to_string());
        }
        let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
        let key = AccountKey {
            provider_id: provider_id.clone(),
            uuid: uuid.clone(),
        };
        if provider_id.is_external() {
            let pre_remote_sync = {
                let locked = self.inner.lock().await;
                locked
                    .store
                    .external_agents
                    .iter()
                    .find(|e| e.account_key() == key)
                    .and_then(|ext| Self::resolve_remote_target_for_external(&locked, ext))
                    .map(|_| locked.store.settings.webdav.url.clone())
            };
            if let Some(sync_url) = pre_remote_sync {
                crate::extensions::verify_remote_control_sync_access(app, &sync_url).await?;
            }
        }
        let (
            remote_target_device_id,
            proxy_url,
            timezone,
            external_agent,
            brain_targets,
            content,
            retry_atts,
            bound_thread_url,
            last_remote_event_id,
            context_prompt,
            retry_user_id,
            snap,
        ) = {
            let mut locked = self.inner.lock().await;
            let (proxy_url, timezone, external_agent, brain_targets, remote_target_dev) =
                if provider_id.is_external() {
                    let (_alias, ext_opt, target_dev, brain_targets) =
                        Self::prepare_direct_external_or_brain_send(&locked, &key)?;
                    if let Some(ref target_id) = target_dev {
                        let w = &locked.store.settings.webdav;
                        if w.provider != CloudSyncProvider::SelfHosted
                            || !w.auto_sync_enabled
                            || w.auth_token.trim().is_empty()
                            || !locked.self_hosted_sync_status.connected
                        {
                            return Err(
                                "请先登录并连接自建实时同步，再向远程电脑发送指令".to_string()
                            );
                        }
                        if !crate::extensions::is_remote_control_sync_allowed(&w.url) {
                            return Err(
                                "自建同步服务不支持远程指令控制电脑，请使用官方 Pro 同步服务"
                                    .to_string(),
                            );
                        }
                        let now_check = now_ms();
                        let Some(host) = locked.remote_hosts.get(target_id) else {
                            return Err(
                                "目标电脑当前离线，请确认电脑端Alan已启动并连接同步".to_string()
                            );
                        };
                        if now_check.saturating_sub(host.last_seen_ms) > 120_000 {
                            return Err("目标电脑心跳已超时，请确认电脑端Alan保持运行".to_string());
                        }
                        if !host.remote_control_enabled {
                            return Err("目标电脑尚未在设置中开启「允许远程控制」".to_string());
                        }
                    }
                    (None, None, ext_opt, brain_targets, target_dev)
                } else {
                    let spec = resolve_provider(&provider_id)
                        .ok_or_else(|| "未找到对应的服务配置".to_string())?;
                    let acc = locked
                        .store
                        .accounts
                        .iter()
                        .find(|a| a.provider_id == key.provider_id && a.uuid == key.uuid)
                        .ok_or_else(|| format!("未找到对应的 {} 账号", spec.info.short_name))?
                        .clone();
                    if acc.auth_state != AuthState::Authenticated {
                        return Err(format!(
                            "请先完成该 {} 账号的登录授权",
                            spec.info.short_name
                        ));
                    }
                    let proxy_url = Self::resolve_account_effective_proxy(&locked.store, &acc)?;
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
                    (proxy_url, timezone, None, Vec::new(), None)
                };
            let cue_role_prof = if key.provider_id.is_cue() {
                locked
                    .store
                    .accounts
                    .iter()
                    .find(|a| a.provider_id == key.provider_id && a.uuid == key.uuid)
                    .and_then(|acc| {
                        acc.active_cue_agent_uid
                            .as_deref()
                            .and_then(|aid| acc.cue_agents.iter().find(|p| p.agent_uid == aid))
                            .or_else(|| acc.cue_agents.iter().find(|p| !p.is_channel))
                            .or_else(|| acc.cue_agents.first())
                            .cloned()
                    })
            } else {
                None
            };
            let pos = locked
                .store
                .cue_direct_chats
                .iter()
                .position(|c| {
                    c.provider_id.as_ref().unwrap_or(&ProviderId::cue()) == &key.provider_id
                        && c.account_uuid == uuid
                })
                .ok_or_else(|| "未找到对应的单聊会话记录".to_string())?;
            let msg_idx = locked.store.cue_direct_chats[pos]
                .messages
                .iter()
                .position(|m| m.id == msg_id && m.role == "assistant")
                .ok_or_else(|| "未找到可重试的回复消息".to_string())?;
            if !matches!(
                locked.store.cue_direct_chats[pos].messages[msg_idx].status,
                GroupReplyStatus::Error | GroupReplyStatus::NeedsAuth
            ) {
                return Err("仅支持对失败或待授权的消息点击重试".to_string());
            }
            let user_msg = locked.store.cue_direct_chats[pos].messages[..msg_idx]
                .iter()
                .rev()
                .find(|m| m.role == "user")
                .ok_or_else(|| "找不到该回复对应的用户消息".to_string())?;
            let retry_user_id = user_msg.id.clone();
            let retry_user_media = user_msg.media.clone();
            let retry_atts: Vec<crate::protocol_client::DirectUploadAttachment> =
                Self::load_cached_attachments_from_media(&locked.app_data_dir, &retry_user_media)
                    .into_iter()
                    .map(|(att, _)| att)
                    .collect();
            let prompt = user_msg
                .content
                .trim()
                .chars()
                .take(60000)
                .collect::<String>();
            if prompt.is_empty() && retry_atts.is_empty() {
                return Err("纯附件消息缓存已失效，请重新选择附件发送".to_string());
            }
            #[cfg(desktop)]
            let retry_cached_attach_note = if !retry_user_media.is_empty() {
                Self::format_cached_attachment_paths(
                    &locked.app_data_dir,
                    &retry_user_media,
                    locked.store.settings.computer_use.enabled,
                )
            } else {
                None
            };
            // v38（问题 7）：重试同样不拼接 Muse 近期上下文提示词，直接发用户原文输入（仅 is_external 保留）。
            let mut ctx_prompt = if key.provider_id.is_external() {
                let base_p = if prompt.is_empty() && !retry_atts.is_empty() {
                    "请查看并处理我上传的附件。"
                } else {
                    prompt.as_str()
                };
                Self::build_muse_direct_prompt(
                    &locked.store.cue_direct_chats[pos].messages[..msg_idx],
                    base_p,
                )
                .or_else(|| {
                    if prompt.is_empty() && !retry_atts.is_empty() {
                        Some(base_p.to_string())
                    } else {
                        None
                    }
                })
            } else if key.provider_id.is_cue() {
                cue_role_prof
                    .as_ref()
                    .and_then(|prof| Self::format_cue_role_prompt(prof, &prompt))
            } else {
                None
            };
            if locked.store.settings.ai_note_access_enabled {
                let note_prefix = note_agent::build_note_index_prompt(&locked.store.notes);
                let base_user = ctx_prompt.take().unwrap_or_else(|| {
                    if prompt.is_empty() && !retry_atts.is_empty() {
                        "请查看并处理我上传的附件。".to_string()
                    } else {
                        prompt.clone()
                    }
                });
                ctx_prompt = Some(format!("{note_prefix}\n\n{base_user}"));
            }
            if !key.provider_id.is_external() {
                if let Some(cu_prefix) = Self::build_context_desktop_prompt(&locked) {
                    let chat_key = format!("direct:{}:{}", key.provider_id.as_str(), uuid);
                    crate::desktop_tools::reset_chat_desktop_session(&chat_key);
                    let base_user = ctx_prompt.take().unwrap_or_else(|| {
                        if prompt.is_empty() && !retry_atts.is_empty() {
                            "请查看并处理我上传的附件。".to_string()
                        } else {
                            prompt.clone()
                        }
                    });
                    ctx_prompt = Some(format!("{cu_prefix}\n\n{base_user}"));
                }
            }
            #[cfg(desktop)]
            if let Some(ref attach_note) = retry_cached_attach_note {
                let base_user = ctx_prompt.take().unwrap_or_else(|| {
                    if prompt.is_empty() && !retry_atts.is_empty() {
                        "请查看并处理我上传的附件。".to_string()
                    } else {
                        prompt.clone()
                    }
                });
                ctx_prompt = Some(format!("{base_user}\n\n{attach_note}"));
            }
            if remote_target_dev.is_some() {
                if retry_atts.iter().any(|a| a.data_base64.trim().is_empty()) {
                    return Err(
                        "远程控电脑任务暂不支持纯本地路径附件，请重新选择 50MB 以内的文件发送"
                            .to_string(),
                    );
                }
                let total_b64: usize = retry_atts.iter().map(|a| a.data_base64.len()).sum();
                if total_b64 > 1_200_000 {
                    return Err("远程控电脑单次附件请控制在 900KB 以内".to_string());
                }
            }
            let bound_thread = if key.provider_id.is_cue() {
                // V1.1.22（第 8 项）：重试同样严格绑定「当前激活 Cue Agent 自己的明确 session」，缺绑定直接拒绝重试
                Self::strict_cue_direct_thread_locked(&locked, &uuid)
            } else {
                locked.store.cue_direct_chats[pos].thread_url.clone()
            };
            if key.provider_id.is_cue() {
                if let Some(prof) = cue_role_prof.as_ref() {
                    let sid = prof.session_uid.trim();
                    let bound_sid = crate::protocol_cue::strict_session_uid_from_thread(bound_thread.as_deref());
                    if prof.is_channel && (sid.is_empty() || bound_sid.as_deref() != Some(sid)) {
                        return Err(
                            "该 Cue 群聊会话尚未就绪，请先点「同步 Agent」后再试".to_string()
                        );
                    }
                    if !prof.is_custom
                        && !prof.is_channel
                        && bound_sid.is_some()
                        && !sid.is_empty()
                        && bound_sid.as_deref() != Some(sid)
                    {
                        return Err(
                            "当前话题会话与所选 Agent 不一致，已阻止重试以防串线".to_string()
                        );
                    }
                    if bound_sid.is_none() && !prof.is_custom && !sid.is_empty() {
                        return Err(
                            "当前 Cue Agent 会话尚未就绪（缺少明确 session 绑定），请点「同步 Agent」后重试"
                                .to_string(),
                        );
                    }
                }
            }
            let last_remote_event_id = locked.store.cue_direct_chats[pos]
                .last_remote_event_id
                .clone();
            let target_msg = &mut locked.store.cue_direct_chats[pos].messages[msg_idx];
            target_msg.status = GroupReplyStatus::Sending;
            target_msg.content.clear();
            target_msg.error = None;
            target_msg.stage_label = Some("思考中…".to_string());
            target_msg.media.clear();
            target_msg.pending_approval = None;
            locked.persist()?;
            if let Some(ref target_dev_id) = remote_target_dev {
                let local_dev_id = locked.store.settings.webdav.sync_device_id.clone();
                Self::spawn_self_hosted_event_push(
                    app,
                    &locked.store.settings.webdav,
                    &self.self_hosted_rt,
                    "remote_task_dispatch",
                    format!("{}:{}:{}", target_dev_id, key.provider_id.as_str(), msg_id),
                    crate::self_hosted_sync::SyncEventPayload::RemoteTaskDispatch {
                        target_device_id: target_dev_id.clone(),
                        source_device_id: local_dev_id,
                        provider_id: key.provider_id.clone(),
                        account_uuid: uuid.clone(),
                        user_msg_id: retry_user_id.clone(),
                        assistant_msg_id: msg_id.to_string(),
                        content: prompt.clone(),
                        attachments: retry_atts
                            .iter()
                            .map(|a| crate::protocol_client::DirectUploadAttachment {
                                local_path: None,
                                ..a.clone()
                            })
                            .collect(),
                        created_at_ms: now_ms(),
                    },
                );
            }
            let snap = Self::snapshot_from_locked(&locked);
            (
                remote_target_dev,
                proxy_url,
                timezone,
                external_agent,
                brain_targets,
                prompt,
                retry_atts,
                bound_thread,
                last_remote_event_id,
                ctx_prompt,
                retry_user_id,
                snap,
            )
        };
        if key.provider_id.is_cue() {
            self.cancel_group_cue_watcher_for_account(&key.uuid);
        } else if key.provider_id.is_dot() {
            self.cancel_dot_watchers_for_account(&key.uuid);
        }
        self.emit_snapshot(app, &snap);
        crate::observability::record_feature("chat.direct.send");
        crate::observability::record_feature(&format!("provider.{}", key.provider_id.as_str()));
        if remote_target_device_id.is_none() {
            self.dispatch_direct_turn_with_brain_targets(
                app,
                key,
                proxy_url,
                timezone,
                external_agent,
                brain_targets,
                content,
                retry_atts,
                bound_thread_url,
                last_remote_event_id,
                context_prompt,
                Some(retry_user_id),
                msg_id.to_string(),
                true,
            );
        }
        Ok(snap)
    }

    pub async fn resolve_direct_approval(
        self: &Arc<Self>,
        app: &AppHandle,
        raw_provider: &str,
        raw_uuid: &str,
        msg_id: &str,
        decision: &str,
    ) -> Result<ManagerSnapshot, String> {
        let provider_id =
            ProviderId::parse(raw_provider).ok_or_else(|| "无效的服务标识".to_string())?;
        let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
        let clean_decision = decision.trim().to_string();
        if clean_decision.is_empty() {
            return Err("审批决策参数不能为空".to_string());
        }
        let key = AccountKey {
            provider_id: provider_id.clone(),
            uuid: uuid.clone(),
        };

        let precheck_remote = if provider_id.is_external() {
            let locked = self.inner.lock().await;
            locked
                .store
                .external_agents
                .iter()
                .find(|e| e.account_key() == key)
                .and_then(|e| Self::resolve_remote_target_for_external(&locked, e))
                .map(|_| locked.store.settings.webdav.url.clone())
        } else {
            None
        };
        if let Some(sync_url) = precheck_remote {
            crate::extensions::verify_remote_control_sync_access(app, &sync_url).await?;
        }

        let (is_desktop_approval, desktop_approval_id, desktop_snap_opt, remote_target_opt) = {
            let mut locked = self.inner.lock().await;
            let remote_target = if provider_id.is_external() {
                locked
                    .store
                    .external_agents
                    .iter()
                    .find(|e| e.account_key() == key)
                    .and_then(|e| Self::resolve_remote_target_for_external(&locked, e))
            } else {
                None
            };
            let mut out_res = (false, None, None, None);
            if let Some(pos) = locked.store.cue_direct_chats.iter().position(|c| {
                c.provider_id.as_ref().unwrap_or(&ProviderId::cue()) == &key.provider_id
                    && c.account_uuid == uuid
            }) {
                let found_in_active = locked.store.cue_direct_chats[pos]
                    .messages
                    .iter()
                    .position(|m| m.id == msg_id && m.role == "assistant")
                    .map(|i| (None, i));
                let found_loc = found_in_active.or_else(|| {
                    for (ti, t) in locked.store.cue_direct_chats[pos]
                        .archived_topics
                        .iter()
                        .enumerate()
                    {
                        if let Some(mi) = t
                            .messages
                            .iter()
                            .position(|m| m.id == msg_id && m.role == "assistant")
                        {
                            return Some((Some(ti), mi));
                        }
                    }
                    None
                });
                if let Some((topic_opt, mi)) = found_loc {
                    let is_desktop = {
                        let chat = &locked.store.cue_direct_chats[pos];
                        let m = match topic_opt {
                            Some(ti) => &chat.archived_topics[ti].messages[mi],
                            None => &chat.messages[mi],
                        };
                        m.pending_approval
                            .as_ref()
                            .is_some_and(|ap| ap.provider == "desktop")
                    };
                    if is_desktop {
                        let (ap_id, prev_ap, prev_status, prev_error, prev_stage, resolved_locally) = {
                            let chat = &mut locked.store.cue_direct_chats[pos];
                            let msg_mut = match topic_opt {
                                Some(ti) => &mut chat.archived_topics[ti].messages[mi],
                                None => &mut chat.messages[mi],
                            };
                            let ap_id = msg_mut
                                .pending_approval
                                .as_ref()
                                .map(|ap| ap.approval_id.clone())
                                .unwrap_or_default();
                            let resolved_locally = if remote_target.is_some() {
                                true
                            } else {
                                crate::desktop_tools::resolve_pending_desktop_approval(
                                    &ap_id,
                                    &clean_decision,
                                )
                            };
                            let prev_ap = msg_mut.pending_approval.take();
                            let prev_status = msg_mut.status;
                            let prev_error = msg_mut.error.clone();
                            let prev_stage = msg_mut.stage_label.clone();
                            if resolved_locally {
                                msg_mut.status = GroupReplyStatus::Streaming;
                                msg_mut.error = None;
                                msg_mut.stage_label =
                                    Some(if is_negative_approval_decision(&clean_decision) {
                                        "已拒绝，继续处理…".to_string()
                                    } else {
                                        "已授权，继续执行…".to_string()
                                    });
                            } else {
                                msg_mut.status = GroupReplyStatus::Error;
                                msg_mut.error =
                                    Some("该桌面审批会话已失效，请重新发起请求".to_string());
                            }
                            (
                                ap_id,
                                prev_ap,
                                prev_status,
                                prev_error,
                                prev_stage,
                                resolved_locally,
                            )
                        };
                        if let Err(err) = locked.persist() {
                            let chat = &mut locked.store.cue_direct_chats[pos];
                            let msg_mut = match topic_opt {
                                Some(ti) => &mut chat.archived_topics[ti].messages[mi],
                                None => &mut chat.messages[mi],
                            };
                            msg_mut.pending_approval = prev_ap;
                            msg_mut.status = prev_status;
                            msg_mut.error = prev_error;
                            msg_mut.stage_label = prev_stage;
                            return Err(err);
                        }
                        if resolved_locally {
                            if let Some(ref target_device_id) = remote_target {
                                Self::spawn_self_hosted_event_push(
                  app,
                  &locked.store.settings.webdav,
                  &self.self_hosted_rt,
                  "remote_approval_decision",
                  format!("{}:{}:{}", target_device_id, ap_id, clean_decision),
                  crate::self_hosted_sync::SyncEventPayload::RemoteApprovalDecision {
                    target_device_id: target_device_id.clone(),
                    provider_id: key.provider_id.clone(),
                    account_uuid: uuid.clone(),
                    msg_id: msg_id.to_string(),
                    approval_id: ap_id.clone(),
                    decision: clean_decision.clone(),
                  },
                );
                            }
                        }
                        let snap = Self::snapshot_from_locked(&locked);
                        out_res = (true, Some(ap_id), Some(snap), remote_target);
                    }
                }
            }
            out_res
        };
        if is_desktop_approval {
            if let Some(snap) = desktop_snap_opt {
                self.emit_snapshot(app, &snap);
            }
            let _ = (desktop_approval_id, remote_target_opt);
            return Ok(self.get_snapshot().await);
        }

        let (proxy_url, timezone, orig_content, bound_thread_url, approval, base_text, snap) = {
            let mut locked = self.inner.lock().await;
            let spec =
                resolve_provider(&provider_id).ok_or_else(|| "未找到对应的服务配置".to_string())?;
            let acc = locked
                .store
                .accounts
                .iter()
                .find(|a| a.provider_id == key.provider_id && a.uuid == key.uuid)
                .ok_or_else(|| format!("未找到对应的 {} 账号", spec.info.short_name))?
                .clone();
            if acc.auth_state != AuthState::Authenticated {
                return Err(format!(
                    "请先完成该 {} 账号的登录授权",
                    spec.info.short_name
                ));
            }
            let proxy_url = Self::resolve_account_effective_proxy(&locked.store, &acc)?;
            let timezone = acc.timezone.clone();
            let pos = locked
                .store
                .cue_direct_chats
                .iter()
                .position(|c| {
                    c.provider_id.as_ref().unwrap_or(&ProviderId::cue()) == &key.provider_id
                        && c.account_uuid == uuid
                })
                .ok_or_else(|| "未找到对应的单聊会话记录".to_string())?;
            let bound_thread = if key.provider_id.is_cue() {
                // V1.1.22（第 8 项）：继续授权同样严格绑定当前激活 Cue Agent 自己的会话
                Some(
                    Self::strict_cue_direct_thread_locked(&locked, &uuid).ok_or_else(|| {
                        "当前 Cue Agent 会话尚未就绪（缺少明确 session 绑定），请点「同步 Agent」后重试"
                            .to_string()
                    })?,
                )
            } else {
                locked.store.cue_direct_chats[pos].thread_url.clone()
            };
            let msg_idx = locked.store.cue_direct_chats[pos]
                .messages
                .iter()
                .position(|m| m.id == msg_id && m.role == "assistant")
                .ok_or_else(|| "未找到对应的授权消息".to_string())?;
            let orig_content = locked.store.cue_direct_chats[pos].messages[..msg_idx]
                .iter()
                .rev()
                .find(|m| m.role == "user")
                .map(|m| m.content.clone())
                .unwrap_or_default();
            let approval = locked.store.cue_direct_chats[pos].messages[msg_idx]
                .pending_approval
                .take()
                .ok_or_else(|| "当前消息没有待处理的授权请求".to_string())?;
            let base_text = locked.store.cue_direct_chats[pos].messages[msg_idx]
                .content
                .clone();
            let msg_mut = &mut locked.store.cue_direct_chats[pos].messages[msg_idx];
            msg_mut.status = GroupReplyStatus::Streaming;
            msg_mut.error = None;
            msg_mut.stage_label = Some(if clean_decision.to_ascii_lowercase().contains("deny") {
                "已拒绝，等待回复…".to_string()
            } else {
                "已授权，继续执行…".to_string()
            });
            locked.persist()?;
            let snap = Self::snapshot_from_locked(&locked);
            (
                proxy_url,
                timezone,
                orig_content,
                bound_thread,
                approval,
                base_text,
                snap,
            )
        };
        self.emit_snapshot(app, &snap);

        let (cancel_tx, mut cancel_rx) = tokio::sync::oneshot::channel::<()>();
        {
            if let Ok(mut map) = self.direct_inflight_cancels.lock() {
                map.insert(
                    (
                        key.provider_id.clone(),
                        key.uuid.clone(),
                        msg_id.to_string(),
                    ),
                    cancel_tx,
                );
            }
        }

        let mgr = Arc::clone(self);
        let app_handle = app.clone();
        let mid = msg_id.to_string();
        tauri::async_runtime::spawn(async move {
            let cancel_key = (key.provider_id.clone(), key.uuid.clone(), mid.clone());
            let is_pickle_approval = key.provider_id.is_pickle();
            let cookie_header = if is_pickle_approval {
                String::new()
            } else {
                mgr.read_protocol_cookie_header_for_key(&app_handle, &key)
                    .await
                    .unwrap_or_default()
            };
            if !is_pickle_approval && cookie_header.trim().is_empty() {
                if let Ok(mut map) = mgr.direct_inflight_cancels.lock() {
                    map.remove(&cancel_key);
                }
                mgr.update_direct_reply(
                    &app_handle,
                    &key.provider_id,
                    &key.uuid,
                    &mid,
                    GroupReplyStatus::NeedsAuth,
                    None,
                    Some(Some(
                        "未读取到登录 Cookie，请切回网页端刷新或重新登录".to_string(),
                    )),
                    None,
                    None,
                    Some(None),
                    true,
                )
                .await;
                return;
            }

            let (prog_tx, mut prog_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
            let mgr_prog = Arc::clone(&mgr);
            let app_prog = app_handle.clone();
            let pid_prog = key.provider_id.clone();
            let uuid_prog = key.uuid.clone();
            let mid_prog = mid.clone();
            let base_prog = base_text.clone();
            let fwd_handle = tauri::async_runtime::spawn(async move {
                let mut last_emit = std::time::Instant::now()
                    .checked_sub(std::time::Duration::from_secs(1))
                    .unwrap_or_else(std::time::Instant::now);
                let mut latest_text: Option<String> = None;
                while let Some(partial) = prog_rx.recv().await {
                    let merged = merge_protocol_reply_text(&base_prog, &partial);
                    latest_text = Some(merged);
                    if last_emit.elapsed() >= std::time::Duration::from_millis(120) {
                        if let Some(txt) = latest_text.take() {
                            last_emit = std::time::Instant::now();
                            mgr_prog
                                .update_direct_reply(
                                    &app_prog,
                                    &pid_prog,
                                    &uuid_prog,
                                    &mid_prog,
                                    GroupReplyStatus::Streaming,
                                    Some(txt),
                                    None,
                                    None,
                                    None,
                                    None,
                                    false,
                                )
                                .await;
                        }
                    }
                }
                if let Some(txt) = latest_text {
                    mgr_prog
                        .update_direct_reply(
                            &app_prog,
                            &pid_prog,
                            &uuid_prog,
                            &mid_prog,
                            GroupReplyStatus::Streaming,
                            Some(txt),
                            None,
                            None,
                            None,
                            None,
                            false,
                        )
                        .await;
                }
            });

            let outcome_opt = tokio::select! {
              _ = &mut cancel_rx => None,
              res = async {
                let _channel_guard = mgr.acquire_account_protocol_channel(&key).await;
                let initial_outcome = if key.provider_id.is_pickle() {
                  let options = {
                    let locked = mgr.inner.lock().await;
                    locked
                      .store
                      .accounts
                      .iter()
                      .find(|a| a.provider_id.is_pickle() && a.uuid == key.uuid)
                      .map(Self::pickle_options_from_account)
                      .unwrap_or_default()
                  };
                  crate::protocol_pickle::set_account_options(&key.uuid, options.clone());
                  let room = approval
                    .conversation_id
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| {
                      bound_thread_url
                        .as_deref()
                        .and_then(crate::protocol_pickle::parse_room_from_thread_url)
                    })
                    .unwrap_or_default();
                  crate::protocol_pickle::resolve_approval_and_wait(
                    proxy_url.as_ref(),
                    &key.uuid,
                    timezone.as_deref(),
                    &options,
                    &room,
                    &approval.approval_id,
                    &clean_decision,
                    Some(prog_tx.clone()),
                  )
                  .await
                } else if key.provider_id.is_hark() {
                  let cid = approval
                    .conversation_id
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(ToString::to_string)
                    .or_else(|| bound_thread_url.as_deref().and_then(crate::protocol_hark::parse_hark_cid_from_thread_url))
                    .unwrap_or_default();
                  let did = approval.dispatch_id.as_deref().unwrap_or("");
                  crate::protocol_hark::resolve_approval_and_resume(
                    proxy_url.as_ref(),
                    &cookie_header,
                    &cid,
                    did,
                    &approval.approval_id,
                    &clean_decision,
                    Some(prog_tx.clone()),
                  )
                  .await
                } else if key.provider_id.is_muse() {
                  let muse_sid = bound_thread_url
                    .as_deref()
                    .and_then(crate::protocol_muse::parse_muse_session_id_from_thread_url)
                    .or_else(|| {
                      approval
                        .conversation_id
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string)
                    });
                  mgr
                    .resolve_muse_approval_with_tracking(
                      &key,
                      proxy_url.as_ref(),
                      &cookie_header,
                      muse_sid.as_deref(),
                      &approval.approval_id,
                      &clean_decision,
                      approval.message_revision,
                      approval.allow_always_scope.as_deref(),
                      Some(prog_tx.clone()),
                      !is_negative_approval_decision(&clean_decision),
                    )
                    .await
                } else {
                  crate::protocol_client::ProtocolOutcome::FallbackWebView("该服务暂不支持原地授权确认".to_string())
                };
                auto_resolve_protocol_approvals(
                  &key.provider_id,
                  proxy_url.as_ref(),
                  &cookie_header,
                  bound_thread_url.as_deref(),
                  &mgr.auto_approve,
                  !is_negative_approval_decision(&clean_decision),
                  initial_outcome,
                  Some(prog_tx),
                )
                .await
              } => Some(res),
            };

            if let Ok(mut map) = mgr.direct_inflight_cancels.lock() {
                map.remove(&cancel_key);
            }
            if outcome_opt.is_none() {
                fwd_handle.abort();
                let _ = mgr
                    .finalize_cancelled_direct_reply(&app_handle, &key, &mid)
                    .await;
                return;
            }
            let _ = fwd_handle.await;

            match outcome_opt.unwrap() {
                crate::protocol_client::ProtocolOutcome::Ok(reply) => {
                    let final_text = merge_protocol_reply_text(&base_text, &reply.text);
                    let media = if reply.media.is_empty() {
                        None
                    } else {
                        Some(reply.media)
                    };
                    mgr.update_direct_reply(
                        &app_handle,
                        &key.provider_id,
                        &key.uuid,
                        &mid,
                        GroupReplyStatus::Done,
                        Some(final_text.clone()),
                        Some(None),
                        media,
                        reply.thread_url,
                        Some(None),
                        true,
                    )
                    .await;
                    let has_desktop_actions =
                        !crate::desktop_tools::parse_desktop_action_blocks(&final_text).is_empty();
                    mgr.handle_direct_reply_note_actions(
                        &app_handle,
                        &key,
                        &proxy_url,
                        &timezone,
                        &None,
                        &orig_content,
                        &mid,
                        &final_text,
                        !has_desktop_actions,
                    )
                    .await;
                    mgr.handle_direct_reply_desktop_actions(
                        &app_handle,
                        &key,
                        &proxy_url,
                        &timezone,
                        &orig_content,
                        &mid,
                        &final_text,
                    )
                    .await;
                    let mgr_q = Arc::clone(&mgr);
                    let app_q = app_handle.clone();
                    let key_q = key.clone();
                    tauri::async_runtime::spawn(async move {
                        let _ = mgr_q
                            .refresh_lightweight_account_status(&app_q, key_q, false)
                            .await;
                    });
                }
                crate::protocol_client::ProtocolOutcome::NeedsAuth(msg) => {
                    mgr.invalidate_windows_protocol_cookie_cache(&base_account_key(&key));
                    mgr.update_direct_reply(
                        &app_handle,
                        &key.provider_id,
                        &key.uuid,
                        &mid,
                        GroupReplyStatus::NeedsAuth,
                        None,
                        Some(Some(msg)),
                        None,
                        None,
                        Some(None),
                        true,
                    )
                    .await;
                }
                crate::protocol_client::ProtocolOutcome::NeedsApproval {
                    partial_text,
                    thread_url,
                    approval: next_ap,
                } => {
                    let merged = merge_protocol_reply_text(&base_text, &partial_text);
                    let partial_opt = if merged.trim().is_empty() {
                        None
                    } else {
                        Some(merged)
                    };
                    mgr.update_direct_reply(
                        &app_handle,
                        &key.provider_id,
                        &key.uuid,
                        &mid,
                        GroupReplyStatus::WaitingApproval,
                        partial_opt,
                        Some(None),
                        None,
                        thread_url,
                        Some(Some(next_ap)),
                        true,
                    )
                    .await;
                }
                crate::protocol_client::ProtocolOutcome::FallbackWebView(msg) => {
                    mgr.update_direct_reply(
                        &app_handle,
                        &key.provider_id,
                        &key.uuid,
                        &mid,
                        GroupReplyStatus::Error,
                        None,
                        Some(Some(msg)),
                        None,
                        None,
                        Some(None),
                        true,
                    )
                    .await;
                }
            }
        });

        Ok(snap)
    }

    pub async fn resolve_group_approval(
        self: &Arc<Self>,
        app: &AppHandle,
        group_id: String,
        msg_id: String,
        decision: String,
        input_text: Option<String>,
    ) -> Result<ManagerSnapshot, String> {
        let clean_decision = decision.trim().to_string();
        if clean_decision.is_empty() {
            return Err("审批决策参数不能为空".to_string());
        }

        let (
            approval,
            member_key,
            base_text,
            bound_thread_url,
            proxy_url,
            app_data_dir,
            msg_hop_depth,
            last_user_msg_id,
            last_user_content,
            snap,
        ) = {
            let mut locked = self.inner.lock().await;
            let g_idx = locked
                .store
                .group_chats
                .iter()
                .position(|g| g.id == group_id)
                .ok_or_else(|| "未找到对应的群聊".to_string())?;
            let msg_idx = locked.store.group_chats[g_idx]
                .messages
                .iter()
                .position(|m| m.id == msg_id && m.role == "assistant")
                .ok_or_else(|| "未找到对应的群聊消息".to_string())?;
            let msg_hop_depth = locked.store.group_chats[g_idx].messages[msg_idx].hop_depth;
            let group = &locked.store.group_chats[g_idx];
            let (last_user_msg_id, last_user_content) = group.messages[msg_idx]
                .task
                .as_ref()
                .map(|task| (task.user_msg_id.clone(), task.prompt.clone()))
                .or_else(|| {
                    group.messages[..msg_idx]
                        .iter()
                        .rev()
                        .find(|m| m.role == "user")
                        .map(|m| (m.id.clone(), m.content.clone()))
                })
                .unwrap_or_default();
            let pending_ref = locked.store.group_chats[g_idx].messages[msg_idx]
                .pending_approval
                .as_ref()
                .ok_or_else(|| "当前消息没有待处理的交互或授权请求".to_string())?;
            let member_key = locked.store.group_chats[g_idx].messages[msg_idx]
                .sender
                .clone()
                .ok_or_else(|| "找不到该消息对应的成员".to_string())?;
            let is_webview_bridge =
                pending_ref.provider == "webview_input" || pending_ref.provider == "webview_click";
            let is_desktop_control = pending_ref.provider == "desktop";
            let proxy_url = if is_webview_bridge || is_desktop_control {
                None
            } else {
                let acc = Self::find_group_member_account_locked(&locked, &member_key)
                    .ok_or_else(|| "未找到该成员对应的账号记录".to_string())?
                    .clone();
                if acc.auth_state != AuthState::Authenticated {
                    return Err("请先完成该账号的登录授权".to_string());
                }
                Self::resolve_account_effective_proxy(&locked.store, &acc)?
            };
            if locked.store.group_chats[g_idx].messages[msg_idx]
                .pending_approval
                .as_ref()
                .is_some_and(|ap| ap.provider == "desktop")
            {
                let (prev_ap, prev_status, prev_error) = {
                    let ap_id = locked.store.group_chats[g_idx].messages[msg_idx]
                        .pending_approval
                        .as_ref()
                        .map(|ap| ap.approval_id.clone())
                        .unwrap_or_default();
                    let resolved_desktop = crate::desktop_tools::resolve_pending_desktop_approval(
                        &ap_id,
                        &clean_decision,
                    );
                    let msg_mut = &mut locked.store.group_chats[g_idx].messages[msg_idx];
                    let prev_ap = msg_mut.pending_approval.take();
                    let prev_status = msg_mut.status;
                    let prev_error = msg_mut.error.clone();
                    if resolved_desktop {
                        msg_mut.status = GroupReplyStatus::Streaming;
                        msg_mut.error = None;
                    } else {
                        msg_mut.status = GroupReplyStatus::Error;
                        msg_mut.error = Some("该桌面审批会话已失效，请重新发起请求".to_string());
                    }
                    (prev_ap, prev_status, prev_error)
                };
                if let Err(err) = locked.persist() {
                    let msg_mut = &mut locked.store.group_chats[g_idx].messages[msg_idx];
                    msg_mut.pending_approval = prev_ap;
                    msg_mut.status = prev_status;
                    msg_mut.error = prev_error;
                    return Err(err);
                }
                let snap = Self::snapshot_from_locked(&locked);
                drop(locked);
                self.emit_snapshot(app, &snap);
                return Ok(snap);
            }

            let prev_ap = locked.store.group_chats[g_idx].messages[msg_idx]
                .pending_approval
                .take();
            let approval = prev_ap
                .clone()
                .ok_or_else(|| "当前消息没有待处理的交互或授权请求".to_string())?;
            let base_text = locked.store.group_chats[g_idx].messages[msg_idx]
                .content
                .clone();
            let bound_thread = locked.store.group_chats[g_idx]
                .thread_bindings
                .iter()
                .find(|tb| tb.member == member_key)
                .map(|tb| tb.thread_url.clone());

            let (prev_status, prev_error) = {
                let msg_mut = &mut locked.store.group_chats[g_idx].messages[msg_idx];
                let prev_status = msg_mut.status;
                let prev_error = msg_mut.error.clone();
                msg_mut.status = GroupReplyStatus::Streaming;
                msg_mut.error = None;
                (prev_status, prev_error)
            };
            if let Err(err) = locked.persist() {
                let msg_mut = &mut locked.store.group_chats[g_idx].messages[msg_idx];
                msg_mut.pending_approval = prev_ap;
                msg_mut.status = prev_status;
                msg_mut.error = prev_error;
                return Err(err);
            }
            let snap = Self::snapshot_from_locked(&locked);
            (
                approval,
                member_key,
                base_text,
                bound_thread,
                proxy_url,
                locked.app_data_dir.clone(),
                msg_hop_depth,
                last_user_msg_id,
                last_user_content,
                snap,
            )
        };
        self.emit_snapshot(app, &snap);

        if approval.provider == "webview_input" || approval.provider == "webview_click" {
            let sender_opt = self
                .group_webview_interactions
                .lock()
                .ok()
                .and_then(|mut map| map.remove(&msg_id));
            let Some(tx) = sender_opt else {
                let err_msg = "交互会话已失效，请点击重试或切回网页端处理".to_string();
                self.update_group_message_state(
                    app,
                    &group_id,
                    &msg_id,
                    GroupReplyStatus::Error,
                    None,
                    Some(Some(err_msg.clone())),
                    true,
                )
                .await;
                return Err(err_msg);
            };
            let _ = tx.send((clean_decision, input_text));
            return Ok(self.get_snapshot().await);
        }

        if approval.provider == "desktop" {
            crate::desktop_tools::resolve_pending_desktop_approval(
                &approval.approval_id,
                &clean_decision,
            );
            return Ok(self.get_snapshot().await);
        }

        let mgr = Arc::clone(self);
        let app_handle = app.clone();
        let gid = group_id.clone();
        let mid = msg_id.clone();
        tauri::async_runtime::spawn(async move {
            let base_key = base_account_key(&member_key);
            let cookie_header = mgr
                .read_protocol_cookie_header_for_key(&app_handle, &base_key)
                .await
                .unwrap_or_default();
            if cookie_header.trim().is_empty() {
                mgr.update_group_message_state(
                    &app_handle,
                    &gid,
                    &mid,
                    GroupReplyStatus::NeedsAuth,
                    None,
                    Some(Some(
                        "未读取到登录 Cookie，请切回网页端刷新或重新登录".to_string(),
                    )),
                    true,
                )
                .await;
                return;
            }

            let (prog_tx, mut prog_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
            let mgr_prog = Arc::clone(&mgr);
            let app_prog = app_handle.clone();
            let gid_prog = gid.clone();
            let mid_prog = mid.clone();
            let base_prog = base_text.clone();
            let fwd_handle = tauri::async_runtime::spawn(async move {
                let mut last_emit = std::time::Instant::now()
                    .checked_sub(std::time::Duration::from_secs(1))
                    .unwrap_or_else(std::time::Instant::now);
                let mut latest_text: Option<String> = None;
                while let Some(partial) = prog_rx.recv().await {
                    latest_text = Some(merge_protocol_reply_text(&base_prog, &partial));
                    if last_emit.elapsed() >= std::time::Duration::from_millis(120) {
                        if let Some(txt) = latest_text.take() {
                            last_emit = std::time::Instant::now();
                            let _ = mgr_prog
                                .update_group_message_state(
                                    &app_prog,
                                    &gid_prog,
                                    &mid_prog,
                                    GroupReplyStatus::Streaming,
                                    Some(txt),
                                    None,
                                    false,
                                )
                                .await;
                        }
                    }
                }
                if let Some(txt) = latest_text {
                    let _ = mgr_prog
                        .update_group_message_state(
                            &app_prog,
                            &gid_prog,
                            &mid_prog,
                            GroupReplyStatus::Streaming,
                            Some(txt),
                            None,
                            false,
                        )
                        .await;
                }
            });

            let member_lock = {
                let mut locked = mgr.inner.lock().await;
                Arc::clone(
                    locked
                        .group_member_locks
                        .entry(base_account_key(&member_key))
                        .or_default(),
                )
            };
            let _member_guard = member_lock.lock_owned().await;
            let initial_outcome = if member_key.provider_id.is_hark() {
                let cid = approval
                    .conversation_id
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .map(ToString::to_string)
                    .or_else(|| {
                        bound_thread_url
                            .as_deref()
                            .and_then(crate::protocol_hark::parse_hark_cid_from_thread_url)
                    })
                    .unwrap_or_default();
                let did = approval.dispatch_id.as_deref().unwrap_or("");
                crate::protocol_hark::resolve_approval_and_resume(
                    proxy_url.as_ref(),
                    &cookie_header,
                    &cid,
                    did,
                    &approval.approval_id,
                    &clean_decision,
                    Some(prog_tx.clone()),
                )
                .await
            } else if member_key.provider_id.is_muse() {
                let muse_sid = bound_thread_url
                    .as_deref()
                    .and_then(crate::protocol_muse::parse_muse_session_id_from_thread_url)
                    .or_else(|| {
                        approval
                            .conversation_id
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(ToString::to_string)
                    });
                Box::pin(mgr.resolve_muse_approval_with_tracking(
                    &member_key,
                    proxy_url.as_ref(),
                    &cookie_header,
                    muse_sid.as_deref(),
                    &approval.approval_id,
                    &clean_decision,
                    approval.message_revision,
                    approval.allow_always_scope.as_deref(),
                    Some(prog_tx.clone()),
                    !is_negative_approval_decision(&clean_decision),
                ))
                .await
            } else {
                crate::protocol_client::ProtocolOutcome::FallbackWebView(
                    "该服务暂不支持原地授权确认".to_string(),
                )
            };

            let outcome = Box::pin(auto_resolve_protocol_approvals(
                &member_key.provider_id,
                proxy_url.as_ref(),
                &cookie_header,
                bound_thread_url.as_deref(),
                &mgr.auto_approve,
                !is_negative_approval_decision(&clean_decision),
                initial_outcome,
                Some(prog_tx),
            ))
            .await;
            drop(_member_guard);
            let _ = fwd_handle.await;

            match outcome {
                crate::protocol_client::ProtocolOutcome::Ok(reply) => {
                    if let Some(new_thread) = reply.thread_url {
                        mgr.save_group_thread_url_binding(
                            &app_handle,
                            &gid,
                            &member_key,
                            new_thread,
                        )
                        .await;
                    }
                    if !reply.media.is_empty() {
                        let cached = Self::cache_group_media_attachments(
                            &app_data_dir,
                            &member_key.provider_id,
                            proxy_url.as_ref(),
                            &cookie_header,
                            reply.media,
                        )
                        .await;
                        mgr.update_group_message_media(&app_handle, &gid, &mid, cached)
                            .await;
                    }
                    let final_text = merge_protocol_reply_text(&base_text, &reply.text);
                    let updated_done = mgr
                        .update_group_message_state(
                            &app_handle,
                            &gid,
                            &mid,
                            GroupReplyStatus::Done,
                            Some(final_text.clone()),
                            Some(None),
                            true,
                        )
                        .await;
                    if !updated_done {
                        return;
                    }
                    let mut workflow_resume_mid = mid.clone();
                    if !member_key.provider_id.is_external() {
                        if let Some((followup_prompt, followup_atts, aborted)) = mgr
                            .process_desktop_actions_for_group(
                                &app_handle,
                                &gid,
                                &member_key,
                                &mid,
                                &final_text,
                            )
                            .await
                        {
                            if aborted {
                                let combined = format!("{final_text}\n\n---\n{followup_prompt}");
                                let _ = mgr
                                    .update_group_message_state(
                                        &app_handle,
                                        &gid,
                                        &mid,
                                        GroupReplyStatus::Done,
                                        Some(combined),
                                        Some(None),
                                        true,
                                    )
                                    .await;
                            } else if let Some(followup_msg_id) = mgr
                                .append_group_desktop_followup_message(
                                    &app_handle,
                                    &gid,
                                    &mid,
                                    &member_key,
                                    msg_hop_depth,
                                    "已执行桌面操作，等待继续…",
                                )
                                .await
                            {
                                crate::desktop_tools::push_group_followup_attachments(
                                    followup_msg_id.clone(),
                                    followup_atts,
                                );
                                let _ = Box::pin(mgr.run_group_member_turn_inner(
                                    &app_handle,
                                    &gid,
                                    &member_key,
                                    &followup_msg_id,
                                    &last_user_msg_id,
                                    &last_user_content,
                                    Some(followup_prompt.as_str()),
                                    None,
                                    None,
                                    msg_hop_depth,
                                    false,
                                ))
                                .await;
                                workflow_resume_mid = followup_msg_id;
                            }
                        }
                    }
                    mgr.resume_group_workflow_after_recovery(
                        &app_handle,
                        &gid,
                        &workflow_resume_mid,
                    )
                    .await;
                }
                crate::protocol_client::ProtocolOutcome::NeedsAuth(msg) => {
                    mgr.invalidate_windows_protocol_cookie_cache(&base_account_key(&member_key));
                    mgr.update_group_message_state(
                        &app_handle,
                        &gid,
                        &mid,
                        GroupReplyStatus::NeedsAuth,
                        None,
                        Some(Some(msg)),
                        true,
                    )
                    .await;
                }
                crate::protocol_client::ProtocolOutcome::NeedsApproval {
                    partial_text,
                    thread_url,
                    approval: next_ap,
                } => {
                    if let Some(new_thread) = thread_url {
                        mgr.save_group_thread_url_binding(
                            &app_handle,
                            &gid,
                            &member_key,
                            new_thread,
                        )
                        .await;
                    }
                    let merged = merge_protocol_reply_text(&base_text, &partial_text);
                    let partial_opt = if merged.trim().is_empty() {
                        None
                    } else {
                        Some(merged)
                    };
                    mgr.update_group_message_approval_state(
                        &app_handle,
                        &gid,
                        &mid,
                        GroupReplyStatus::WaitingApproval,
                        partial_opt,
                        Some(None),
                        Some(Some(next_ap)),
                        true,
                    )
                    .await;
                }
                crate::protocol_client::ProtocolOutcome::FallbackWebView(msg) => {
                    mgr.update_group_message_state(
                        &app_handle,
                        &gid,
                        &mid,
                        GroupReplyStatus::Error,
                        None,
                        Some(Some(msg)),
                        true,
                    )
                    .await;
                }
            }
        });

        Ok(snap)
    }

    pub async fn clear_cue_direct_chat(
        self: &Arc<Self>,
        app: &AppHandle,
        raw_uuid: &str,
    ) -> Result<ManagerSnapshot, String> {
        self.clear_direct_chat(app, "cue", raw_uuid).await
    }

    pub(super) fn build_topic_title_from_messages(
        messages: &[crate::storage::GroupChatMessage],
    ) -> String {
        let first_user = messages
            .iter()
            .find(|m| m.role == "user" && !m.content.trim().is_empty())
            .or_else(|| messages.iter().find(|m| !m.content.trim().is_empty()))
            .map(|m| m.content.split_whitespace().collect::<Vec<_>>().join(" "));
        match first_user {
            Some(txt) if !txt.trim().is_empty() => {
                let mut chars = txt.trim().chars();
                let head: String = chars.by_ref().take(24).collect();
                if chars.next().is_some() {
                    format!("{head}…")
                } else {
                    head
                }
            }
            _ => "历史话题".to_string(),
        }
    }

    /// v31.14：Cue 直聊话题定位辅助——先当前话题，再归档话题。
    /// 所有流式/收尾/取消/同步更新都按消息所属话题落盘，彻底避免切换 Cue 标签或 Agent 时把回复串进别的话题
    /// （1v1 ↔ 群聊、1v1 ↔ 另一个 1v1 双向隔离）。
    pub(super) fn cue_message_slot(
        chat: &CueDirectChatRecord,
        msg_id: &str,
    ) -> Option<(bool, Option<usize>)> {
        if msg_id.trim().is_empty() {
            return None;
        }
        if chat.messages.iter().any(|m| m.id == msg_id) {
            return Some((true, None));
        }
        chat.archived_topics
            .iter()
            .enumerate()
            .find(|(_, t)| t.messages.iter().any(|m| m.id == msg_id))
            .map(|(i, _)| (false, Some(i)))
    }

    pub(super) fn cue_slot_messages_mut(
        chat: &mut CueDirectChatRecord,
        slot: (bool, Option<usize>),
    ) -> Option<&mut Vec<GroupChatMessage>> {
        if slot.0 {
            Some(&mut chat.messages)
        } else {
            match slot.1 {
                Some(i) => chat.archived_topics.get_mut(i).map(|t| &mut t.messages),
                None => None,
            }
        }
    }

    pub(super) fn cue_slot_topic_id(
        chat: &CueDirectChatRecord,
        slot: (bool, Option<usize>),
    ) -> Option<String> {
        if slot.0 {
            chat.active_topic_id.clone()
        } else {
            slot.1
                .and_then(|i| chat.archived_topics.get(i))
                .map(|t| t.id.clone())
        }
    }

    pub(super) fn cue_slot_thread_url(
        chat: &CueDirectChatRecord,
        slot: (bool, Option<usize>),
    ) -> Option<String> {
        if slot.0 {
            chat.thread_url.clone()
        } else {
            slot.1
                .and_then(|i| chat.archived_topics.get(i))
                .and_then(|t| t.thread_url.clone())
        }
    }

    /// v31.12：Cue 聊天气泡去重 / 清空空泡（适用于 1v1 与群聊）。
    /// - 清除已定型（Done）但既无正文也无附件的空 assistant 气泡；
    /// - 合并同一轮重复的 assistant 气泡（相同 remote_id，或相同/前缀文本 + 同发送者 + 时间相近）。
    pub(super) fn reconcile_cue_direct_chat(chat: &mut CueDirectChatRecord) -> bool {
        Self::reconcile_cue_messages(&mut chat.messages)
    }

    pub(super) fn reconcile_cue_messages(messages: &mut Vec<GroupChatMessage>) -> bool {
        fn normalize_for_dedup(s: &str) -> String {
            s.split_whitespace().collect::<Vec<_>>().join(" ")
        }
        let mut changed = false;
        // 1) 清除空 Done 气泡
        let before_len = messages.len();
        messages.retain(|m| {
            if m.role != "assistant" || m.status != GroupReplyStatus::Done {
                return true;
            }
            let has_text = !m.content.trim().is_empty();
            let has_media = !m.media.is_empty();
            let has_note_actions = !m.note_actions.is_empty();
            has_text || has_media || has_note_actions
        });
        if messages.len() != before_len {
            changed = true;
        }
        // 2) 合并重复 assistant 气泡
        let mut remove_idx: Vec<usize> = Vec::new();
        for i in 0..messages.len() {
            if remove_idx.contains(&i) {
                continue;
            }
            let (i_role, i_remote, i_text, i_name, i_ts) = {
                let m = &messages[i];
                (
                    m.role.clone(),
                    m.remote_id.clone(),
                    normalize_for_dedup(&m.content),
                    m.sender_name.trim().to_string(),
                    m.created_at_ms,
                )
            };
            if i_role != "assistant" || i_text.is_empty() {
                continue;
            }
            for j in (i + 1)..messages.len() {
                if remove_idx.contains(&j) {
                    continue;
                }
                let (j_role, j_remote, j_text, j_name, j_ts, j_status) = {
                    let m = &messages[j];
                    (
                        m.role.clone(),
                        m.remote_id.clone(),
                        normalize_for_dedup(&m.content),
                        m.sender_name.trim().to_string(),
                        m.created_at_ms,
                        m.status.clone(),
                    )
                };
                if j_role != "assistant" {
                    continue;
                }
                if matches!(
                    j_status,
                    GroupReplyStatus::Sending | GroupReplyStatus::Queued
                ) {
                    continue;
                }
                let same_remote = i_remote.is_some() && i_remote == j_remote;
                let same_text = j_text == i_text
                    || (i_text.chars().count() >= 4 && j_text.starts_with(&i_text))
                    || (j_text.chars().count() >= 4 && i_text.starts_with(&j_text));
                let same_sender = i_name == j_name || i_name.is_empty() || j_name.is_empty();
                let close_ts = i_ts == 0 || j_ts == 0 || i_ts.abs_diff(j_ts) <= 180_000;
                if !(same_remote || (same_text && same_sender && close_ts)) {
                    continue;
                }
                // 保留信息更全的一条（有 remote_id / 有媒体 / 正文更长 / Done）
                let i_media = !messages[i].media.is_empty();
                let j_media = !messages[j].media.is_empty();
                let j_better = (j_remote.is_some() && i_remote.is_none())
                    || (j_media && !i_media)
                    || (j_text.chars().count() > i_text.chars().count());
                if j_better {
                    // 把 i 的附件等补到 j，删除 i
                    if !i_media && j_media {
                        // j already has media
                    }
                    let i_media_items = messages[i].media.clone();
                    if messages[j].media.is_empty() && !i_media_items.is_empty() {
                        messages[j].media = i_media_items;
                    }
                    if messages[j].remote_id.is_none() {
                        messages[j].remote_id = i_remote.clone();
                    }
                    remove_idx.push(i);
                    changed = true;
                    break;
                } else {
                    if !i_media && j_media {
                        let j_media_items = messages[j].media.clone();
                        messages[i].media = j_media_items;
                    }
                    remove_idx.push(j);
                    changed = true;
                }
            }
        }
        if !remove_idx.is_empty() {
            remove_idx.sort_unstable();
            remove_idx.dedup();
            for idx in remove_idx.into_iter().rev() {
                if idx < messages.len() {
                    messages.remove(idx);
                }
            }
        }
        changed
    }

    pub(super) fn bind_cue_chat_to_role(
        chat: &mut CueDirectChatRecord,
        prof: &crate::storage::CueAgentProfile,
    ) {
        let target_topic_id = format!("cue-agent-{}", prof.agent_uid);
        // v31.14：thread_url 一律以该 Agent/群聊 profile 自己的 session_uid 为准，避免旧数据或串线残留把 1v1 会话写进群聊话题。
        let sid = prof.session_uid.trim();
        let expected_thread = if sid.is_empty() {
            None
        } else {
            Some(format!("https://cue.im/chat/{sid}"))
        };
        let expected_sid = expected_thread
            .as_deref()
            .and_then(crate::protocol_cue::extract_session_uid_from_url);
        if chat.active_topic_id.as_deref() != Some(target_topic_id.as_str()) {
            Self::archive_current_direct_topic(chat);
            if let Some(pos) = chat
                .archived_topics
                .iter()
                .position(|t| t.id == target_topic_id)
            {
                let restored = chat.archived_topics.remove(pos);
                chat.active_topic_id = Some(restored.id);
                chat.active_topic_title = Some(prof.name.clone());
                let restored_sid = restored
                    .thread_url
                    .as_deref()
                    .and_then(crate::protocol_cue::extract_session_uid_from_url);
                let sid_mismatch = expected_sid.is_some() && restored_sid != expected_sid;
                chat.thread_url = if sid_mismatch {
                    expected_thread.clone()
                } else {
                    expected_thread.clone().or(restored.thread_url)
                };
                chat.last_remote_event_id = if sid_mismatch {
                    None
                } else {
                    restored.last_remote_event_id
                };
                chat.messages = restored.messages;
            } else {
                chat.active_topic_id = Some(target_topic_id);
                chat.active_topic_title = Some(prof.name.clone());
                chat.thread_url = expected_thread.clone();
                chat.last_remote_event_id = None;
                chat.messages.clear();
            }
        } else if let Some(expected) = expected_thread {
            let cur_sid = chat
                .thread_url
                .as_deref()
                .and_then(crate::protocol_cue::extract_session_uid_from_url);
            if cur_sid != expected_sid {
                chat.thread_url = Some(expected);
                chat.last_remote_event_id = None;
            }
        }
    }

    pub(super) fn archive_current_direct_topic(chat: &mut CueDirectChatRecord) {
        if chat.messages.is_empty() {
            return;
        }
        let topic_id = chat
            .active_topic_id
            .take()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("topic-{}", Uuid::new_v4().simple()));
        let title = chat
            .active_topic_title
            .take()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| Self::build_topic_title_from_messages(&chat.messages));
        let archived = DirectChatTopic {
            id: topic_id.clone(),
            title,
            thread_url: chat.thread_url.take(),
            last_remote_event_id: chat.last_remote_event_id.take(),
            updated_at_ms: now_ms(),
            messages: std::mem::take(&mut chat.messages),
        };
        chat.archived_topics.retain(|t| t.id != topic_id);
        chat.archived_topics.insert(0, archived);
        if chat.archived_topics.len() > 30 {
            chat.archived_topics.truncate(30);
        }
    }

    pub async fn clear_direct_chat(
        self: &Arc<Self>,
        app: &AppHandle,
        raw_provider: &str,
        raw_uuid: &str,
    ) -> Result<ManagerSnapshot, String> {
        let provider_id =
            ProviderId::parse(raw_provider).ok_or_else(|| "无效的服务标识".to_string())?;
        let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
        if provider_id.is_cue() {
            self.stop_cue_realtime_listener(&uuid);
        }
        if provider_id.is_dot() {
            self.cancel_dot_watcher(&format!("direct:{uuid}"));
        }
        let snap = {
            let mut locked = self.inner.lock().await;
            let display_label = if provider_id.is_external() {
                locked
                    .store
                    .external_agents
                    .iter()
                    .find(|e| {
                        e.account_key()
                            == AccountKey {
                                provider_id: provider_id.clone(),
                                uuid: uuid.clone(),
                            }
                    })
                    .map(|e| e.name.clone())
                    .unwrap_or_else(|| {
                        if crate::storage::is_local_brain_channel_key(&AccountKey {
                            provider_id: provider_id.clone(),
                            uuid: uuid.clone(),
                        }) {
                            local_brain_display_name().to_string()
                        } else {
                            "API / CLI".to_string()
                        }
                    })
            } else {
                resolve_provider(&provider_id)
                    .ok_or_else(|| "未找到对应的服务配置".to_string())?
                    .info
                    .short_name
            };
            // V1.1.18（B5）：清空记录时一并收集该会话引用的媒体文件 / URL，稍后删掉本机缓存并拉黑。
            // V1.1.19（第 5 项）：清空时同时把被清空消息的 id / remote_id 写入删除墓碑（local_deleted_items.json）。
            let mut cleared_media_plan: Option<(Vec<String>, Vec<String>, Option<String>)> = None;
            let mut cleared_tombstones: Vec<String> = Vec::new();
            if let Some(chat) = locked.store.cue_direct_chats.iter_mut().find(|c| {
                c.provider_id.as_ref().unwrap_or(&ProviderId::cue()) == &provider_id
                    && c.account_uuid == uuid
            }) {
                let (ref_files, ref_urls) = Self::collect_media_refs(&chat.messages);
                cleared_tombstones =
                    crate::session_manager::tombstone_entries_from_msgs(chat.messages.iter());
                let had_messages = !chat.messages.is_empty();
                Self::archive_current_direct_topic(chat);
                let archived_tid = if had_messages {
                    chat.archived_topics.first().map(|t| t.id.clone())
                } else {
                    None
                };
                chat.active_topic_id = Some(format!("topic-{}", Uuid::new_v4().simple()));
                chat.active_topic_title = None;
                chat.thread_url = None;
                chat.last_remote_event_id = None;
                chat.messages.clear();
                // V1.1.16（第 11 项）：记下本会话 cleared_at_ms 清空水位线 —— 之后自动轮询与默认「↻」同步
                // 跳过 created_ms <= cleared_at_ms 的旧消息，绝不把清空前的记录再捞回来（不动远端数据）。
                crate::cache_guard::set_cleared_at_ms(
                    &locked.app_data_dir,
                    &crate::cache_guard::direct_watermark_key(provider_id.as_str(), &uuid),
                    now_ms(),
                );
                cleared_media_plan = Some((ref_files, ref_urls, archived_tid));
            }
            if !cleared_tombstones.is_empty() {
                let _ = Self::save_local_deleted_items(&mut locked, &cleared_tombstones, &[]);
            }
            // V1.1.18（B5）：刚归档的那批消息不算「其他引用」——只要文件未被其他会话 / 其他归档话题引用，
            // 立即删除 media_cache/ 原文件 + thumbs 缩略图，并写入 media_cache_deleted.json 黑名单。
            if let Some((ref_files, ref_urls, archived_tid)) = cleared_media_plan {
                if !ref_files.is_empty() || !ref_urls.is_empty() {
                    let skip_topic = archived_tid.as_deref().map(|tid| (uuid.as_str(), tid));
                    Self::purge_cleared_media_refs(
                        &locked.store,
                        &locked.app_data_dir,
                        &ref_files,
                        &ref_urls,
                        None,
                        skip_topic,
                    );
                }
            }
            if provider_id.is_xiaodou() {
                locked.xiaodou_pending_clear.insert(AccountKey {
                    provider_id: provider_id.clone(),
                    uuid: uuid.clone(),
                });
            }
            locked.persist_metadata()?;
            self.mark_store_dirty();
            locked.notice = Some(format!("已归档并开启新的 {} 对话", display_label));
            Self::snapshot_from_locked(&locked)
        };
        self.emit_snapshot(app, &snap);
        Ok(snap)
    }

    /// v39.7（第 13 项）：按消息 ID 删除单聊当前对话里的指定消息（只删本机记录；不撤回、不影响远端；
    /// 删掉的 ID 记入本机已删清单 local_deleted_items.json，云同步合并时不再把本机删过的消息补回来）。
    pub async fn delete_direct_messages(
        self: &Arc<Self>,
        app: &AppHandle,
        raw_provider: &str,
        raw_uuid: &str,
        message_ids: Vec<String>,
    ) -> Result<ManagerSnapshot, String> {
        let provider_id =
            ProviderId::parse(raw_provider).ok_or_else(|| "无效的服务标识".to_string())?;
        let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
        let ids: HashSet<String> = message_ids
            .into_iter()
            .map(|id| id.trim().to_string())
            .filter(|id| !id.is_empty())
            .collect();
        if ids.is_empty() {
            return Err("缺少要删除的消息 ID".to_string());
        }
        let snap = {
            let mut locked = self.inner.lock().await;
            let (removed, tombstones): (Vec<String>, Vec<String>) = {
                let Some(chat) = locked.store.cue_direct_chats.iter().find(|c| {
                    c.provider_id.as_ref().unwrap_or(&ProviderId::cue()) == &provider_id
                        && c.account_uuid == uuid
                }) else {
                    return Err("未找到对应的单聊记录".to_string());
                };
                let removed: Vec<String> = chat
                    .messages
                    .iter()
                    .filter(|m| ids.contains(&m.id))
                    .map(|m| m.id.clone())
                    .collect();
                let tombstones = crate::session_manager::tombstone_entries_from_msgs(
                    chat.messages.iter().filter(|m| ids.contains(&m.id)),
                );
                (removed, tombstones)
            };
            if removed.is_empty() {
                Self::snapshot_from_locked(&locked)
            } else {
                let removed_set: HashSet<String> = removed.iter().cloned().collect();
                let backup = {
                    let Some(chat) = locked.store.cue_direct_chats.iter_mut().find(|c| {
                        c.provider_id.as_ref().unwrap_or(&ProviderId::cue()) == &provider_id
                            && c.account_uuid == uuid
                    }) else {
                        return Err("未找到对应的单聊记录".to_string());
                    };
                    let backup = chat.messages.clone();
                    chat.messages.retain(|m| !removed_set.contains(&m.id));
                    backup
                };
                let prev_msg_ledger = locked.local_deleted_message_ids.clone();
                let prev_acc_ledger = locked.local_deleted_account_keys.clone();
                if let Err(err) = Self::save_local_deleted_items(&mut locked, &tombstones, &[]) {
                    if let Some(chat) = locked.store.cue_direct_chats.iter_mut().find(|c| {
                        c.provider_id.as_ref().unwrap_or(&ProviderId::cue()) == &provider_id
                            && c.account_uuid == uuid
                    }) {
                        chat.messages = backup;
                    }
                    return Err(err);
                }
                if let Err(err) = locked.persist_metadata() {
                    if let Some(chat) = locked.store.cue_direct_chats.iter_mut().find(|c| {
                        c.provider_id.as_ref().unwrap_or(&ProviderId::cue()) == &provider_id
                            && c.account_uuid == uuid
                    }) {
                        chat.messages = backup;
                    }
                    locked.local_deleted_message_ids = prev_msg_ledger;
                    locked.local_deleted_account_keys = prev_acc_ledger;
                    let _ = write_local_deleted_items(
                        &locked.app_data_dir,
                        &locked.local_deleted_message_ids.clone(),
                        &locked.local_deleted_account_keys.clone(),
                    );
                    return Err(err);
                }
                self.mark_store_dirty();
                Self::snapshot_from_locked(&locked)
            }
        };
        self.emit_snapshot(app, &snap);
        Ok(snap)
    }

    pub async fn switch_direct_chat_topic(
        self: &Arc<Self>,
        app: &AppHandle,
        raw_provider: &str,
        raw_uuid: &str,
        topic_id: &str,
    ) -> Result<ManagerSnapshot, String> {
        let provider_id =
            ProviderId::parse(raw_provider).ok_or_else(|| "无效的服务标识".to_string())?;
        let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
        if provider_id.is_cue() {
            self.stop_cue_realtime_listener(&uuid);
        }
        if provider_id.is_dot() {
            self.cancel_dot_watcher(&format!("direct:{uuid}"));
        }
        let snap = {
            let mut locked = self.inner.lock().await;
            let chat_idx = locked
                .store
                .cue_direct_chats
                .iter()
                .position(|c| {
                    c.provider_id.as_ref().unwrap_or(&ProviderId::cue()) == &provider_id
                        && c.account_uuid == uuid
                })
                .ok_or_else(|| "未找到对应的直聊记录".to_string())?;
            let (pos, target_id_clone) = {
                let chat = &locked.store.cue_direct_chats[chat_idx];
                let pos = chat
                    .archived_topics
                    .iter()
                    .position(|t| t.id == topic_id)
                    .ok_or_else(|| "未找到目标历史话题".to_string())?;
                (pos, chat.archived_topics[pos].id.clone())
            };
            let role_agent_uid = target_id_clone
                .strip_prefix("cue-agent-")
                .map(str::to_string);
            // v31.14：先在只读阶段确定目标话题对应的 Agent/群聊 profile（避免同时借用 accounts 与 cue_direct_chats）。
            let bind_prof: Option<crate::storage::CueAgentProfile> = if provider_id.is_cue() {
                role_agent_uid.as_deref().and_then(|agent_uid| {
                    locked
                        .store
                        .accounts
                        .iter()
                        .find(|a| a.provider_id.is_cue() && a.uuid == uuid)
                        .and_then(|acc| acc.cue_agents.iter().find(|p| p.agent_uid == agent_uid))
                        .cloned()
                })
            } else {
                None
            };
            let switched_title = {
                let chat = &mut locked.store.cue_direct_chats[chat_idx];
                let target = chat.archived_topics.remove(pos);
                Self::archive_current_direct_topic(chat);
                let switched_title = target.title.clone();
                chat.active_topic_id = Some(target.id);
                chat.active_topic_title = Some(target.title);
                chat.thread_url = target.thread_url;
                chat.last_remote_event_id = target.last_remote_event_id;
                chat.messages = target.messages;
                // v31.14：切换到历史话题后立刻让 thread_url 与该话题 Agent/群聊的 session_uid 对齐（防止旧数据串会话）。
                if let Some(prof) = bind_prof.as_ref() {
                    Self::bind_cue_chat_to_role(chat, prof);
                }
                switched_title
            };
            if let Some(prof) = bind_prof.as_ref() {
                if let Some(acc) = locked
                    .store
                    .accounts
                    .iter_mut()
                    .find(|a| a.provider_id.is_cue() && a.uuid == uuid)
                {
                    if acc.cue_agents.iter().any(|p| p.agent_uid == prof.agent_uid) {
                        acc.active_cue_agent_uid = Some(prof.agent_uid.clone());
                    }
                }
            }
            locked.persist_metadata()?;
            self.mark_store_dirty();
            locked.notice = Some(format!("已切换到话题：{}", switched_title));
            Self::snapshot_from_locked(&locked)
        };
        if provider_id.is_cue() {
            self.ensure_cue_realtime_listener(app, uuid);
        }
        self.emit_snapshot(app, &snap);
        Ok(snap)
    }

    pub async fn delete_direct_chat_topic(
        &self,
        app: &AppHandle,
        raw_provider: &str,
        raw_uuid: &str,
        topic_id: &str,
    ) -> Result<ManagerSnapshot, String> {
        let provider_id =
            ProviderId::parse(raw_provider).ok_or_else(|| "无效的服务标识".to_string())?;
        let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
        let snap = {
            let mut locked = self.inner.lock().await;
            if let Some(chat) = locked.store.cue_direct_chats.iter_mut().find(|c| {
                c.provider_id.as_ref().unwrap_or(&ProviderId::cue()) == &provider_id
                    && c.account_uuid == uuid
            }) {
                if topic_id == "__current__" {
                    chat.messages.clear();
                    chat.thread_url = None;
                    chat.last_remote_event_id = None;
                    chat.active_topic_id = None;
                    chat.active_topic_title = None;
                } else {
                    chat.archived_topics.retain(|t| t.id != topic_id);
                }
                locked.persist_metadata()?;
                self.mark_store_dirty();
            }
            Self::snapshot_from_locked(&locked)
        };
        self.emit_snapshot(app, &snap);
        Ok(snap)
    }

    pub async fn save_prompt_template(
        &self,
        app: &AppHandle,
        id: Option<&str>,
        raw_shortcut: &str,
        raw_title: &str,
        raw_content: &str,
    ) -> Result<ManagerSnapshot, String> {
        let shortcut = raw_shortcut
            .trim()
            .trim_start_matches('/')
            .chars()
            .filter(|c| !c.is_whitespace())
            .take(24)
            .collect::<String>()
            .to_ascii_lowercase();
        let title = raw_title.trim().chars().take(40).collect::<String>();
        let content = raw_content.trim().chars().take(4000).collect::<String>();
        if shortcut.is_empty() {
            return Err("快捷命令不能为空".to_string());
        }
        if title.is_empty() {
            return Err("模板名称不能为空".to_string());
        }
        if content.is_empty() {
            return Err("模板内容不能为空".to_string());
        }
        let clean_id = id.map(str::trim).filter(|s| !s.is_empty());
        let snap = {
            let mut locked = self.inner.lock().await;
            if locked.store.prompt_templates.iter().any(|t| {
                t.shortcut.eq_ignore_ascii_case(&shortcut) && clean_id.is_none_or(|cid| t.id != cid)
            }) {
                return Err(format!("快捷指令 /{shortcut} 已存在"));
            }
            if let Some(target_id) = clean_id {
                if let Some(existing) = locked
                    .store
                    .prompt_templates
                    .iter_mut()
                    .find(|t| t.id == target_id)
                {
                    existing.shortcut = shortcut;
                    existing.title = title;
                    existing.content = content;
                } else {
                    locked.store.prompt_templates.push(PromptTemplate {
                        id: target_id.to_string(),
                        shortcut,
                        title,
                        content,
                    });
                }
            } else {
                locked.store.prompt_templates.push(PromptTemplate {
                    id: format!("tpl-{}", Uuid::new_v4().simple()),
                    shortcut,
                    title,
                    content,
                });
            }
            locked.persist_metadata()?;
            self.mark_store_dirty();
            Self::snapshot_from_locked(&locked)
        };
        self.emit_snapshot(app, &snap);
        Ok(snap)
    }

    pub async fn delete_prompt_template(
        &self,
        app: &AppHandle,
        id: &str,
    ) -> Result<ManagerSnapshot, String> {
        let clean_id = id.trim();
        let snap = {
            let mut locked = self.inner.lock().await;
            let before = locked.store.prompt_templates.len();
            locked.store.prompt_templates.retain(|t| t.id != clean_id);
            if locked.store.prompt_templates.len() != before {
                locked.persist_metadata()?;
                self.mark_store_dirty();
            }
            Self::snapshot_from_locked(&locked)
        };
        self.emit_snapshot(app, &snap);
        Ok(snap)
    }
}
