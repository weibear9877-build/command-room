use super::*;

// ================= v34：「选代理即自动设为代理的时区，不允许留空」 =================

/// 最近一次真实「代理 URL → 出口 IP 时区」探测结果缓存（进程内）。测试代理 / 后台探测都会写入，
/// 选代理或切换代理时优先使用它，其次才用关键词兜底。
fn proxy_exit_timezone_cache() -> &'static std::sync::Mutex<HashMap<String, String>> {
  static CACHE: std::sync::OnceLock<std::sync::Mutex<HashMap<String, String>>> =
    std::sync::OnceLock::new();
  CACHE.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

/// 记录一次出口 IP 时区探测结果（只接受合法 IANA 时区，如 Asia/Tokyo）。
fn remember_proxy_exit_timezone(proxy: &str, tz: Option<&str>) {
  let key = proxy.trim();
  let clean = tz.map(str::trim).unwrap_or("");
  if key.is_empty() || clean.is_empty() {
    return;
  }
  if let Ok(Some(valid)) = platform::parse_account_timezone(clean) {
    if let Ok(mut guard) = proxy_exit_timezone_cache().lock() {
      if guard.len() > 1024 {
        guard.clear();
      }
      guard.insert(key.to_string(), valid);
    }
  }
}

fn cached_proxy_exit_timezone(proxy: &str) -> Option<String> {
  let key = proxy.trim();
  if key.is_empty() {
    return None;
  }
  proxy_exit_timezone_cache()
    .lock()
    .ok()
    .and_then(|guard| guard.get(key).cloned())
}

/// v34：给某账号按其当前代理 / 代理池节点推导一个非空的 IANA 时区：
/// ① 该账号生效代理最近一次出口 IP 探测到的真实时区
/// ② 代理池自身已配置/已同步的时区
/// ③ 节点名 / 池名 / 代理地址关键词兜底（日本/JP→Asia/Tokyo、新加坡/SG→Asia/Singapore …）
/// 账号没有配代理（直连）时返回 None。
fn auto_timezone_for_account(store: &AccountsStoreFile, acc: &AccountRecord) -> Option<String> {
  let pool_id = acc
    .proxy_pool_id
    .as_deref()
    .map(str::trim)
    .filter(|s| !s.is_empty());
  let direct_proxy = acc
    .proxy_url
    .as_deref()
    .map(str::trim)
    .filter(|s| !s.is_empty());
  if pool_id.is_none() && direct_proxy.is_none() {
    return None;
  }
  let resolved = SessionManager::resolve_account_effective_proxy(store, acc)
    .ok()
    .flatten();
  if let Some(ref u) = resolved {
    if let Some(tz) = cached_proxy_exit_timezone(u.as_str()) {
      return Some(tz);
    }
  }
  let mut hints: Vec<String> = Vec::new();
  if let Some(pid) = pool_id {
    if let Some(pool) = store.proxy_pools.iter().find(|p| p.id == pid) {
      if let Some(nid) = acc
        .proxy_pool_node_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
      {
        if let Some(node) = pool.subscription_nodes.iter().find(|n| n.id == nid) {
          hints.push(node.name.clone());
        }
        if let Some(raw) = nid.strip_prefix("manual:") {
          hints.push(raw.to_string());
        }
        if let Some(local) = crate::singbox_sidecar::get_pool_local_nodes(&pool.id)
          .into_iter()
          .find(|n| n.node_id == nid)
        {
          hints.push(local.name);
        }
      }
      if let Some(tz) = pool
        .timezone
        .as_deref()
        .and_then(|t| platform::parse_account_timezone(t).ok().flatten())
      {
        return Some(tz);
      }
      hints.push(pool.name.clone());
      for p in pool.proxies.iter().take(8) {
        hints.push(p.clone());
      }
      for n in pool.subscription_nodes.iter().filter(|n| n.enabled).take(20) {
        hints.push(n.name.clone());
      }
    }
  }
  if let Some(p) = direct_proxy {
    hints.push(p.to_string());
  }
  if let Some(ref u) = resolved {
    hints.push(u.to_string());
  }
  let refs: Vec<&str> = hints.iter().map(|s| s.as_str()).collect();
  platform::guess_timezone_from_proxy_hints(&refs)
}

impl SessionManager {
  /// v34：选代理即自动设时区 —— 后台立即探测该账号当前代理的真实出口 IP 时区（probe_proxy_exit_ip），
  /// 返回合法 IANA 时区后落盘覆盖（只在该账号的代理未变、且当前时区仍为空 / 仍是本次写入的兜底值时；
  /// 用户期间手动改过别的时区则保留用户选择）。
  pub(super) fn spawn_proxy_timezone_probe(
    self: &Arc<Self>,
    app: &AppHandle,
    provider_id: ProviderId,
    uuid: String,
    expected_tz: Option<String>,
  ) {
    let mgr = Arc::clone(self);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
      // 等等刚切换的代理 / 本地 sing-box 路由就绪
      tokio::time::sleep(std::time::Duration::from_millis(1200)).await;
      let proxy_str = {
        let locked = mgr.inner.lock().await;
        let Some(acc) = locked
          .store
          .accounts
          .iter()
          .find(|a| a.provider_id == provider_id && a.uuid == uuid)
        else {
          return;
        };
        match SessionManager::resolve_account_effective_proxy(&locked.store, acc) {
          Ok(Some(u)) => u.to_string(),
          _ => return,
        }
      };
      if proxy_str.trim().is_empty() {
        return;
      }
      let Some((_ip, _loc, Some(tz))) = platform::probe_proxy_exit_ip(&proxy_str).await else {
        return;
      };
      let Ok(Some(real_tz)) = platform::parse_account_timezone(&tz) else {
        return;
      };
      remember_proxy_exit_timezone(&proxy_str, Some(&real_tz));
      let mut locked = mgr.inner.lock().await;
      let found = {
        let store = &locked.store;
        store
          .accounts
          .iter()
          .position(|a| a.provider_id == provider_id && a.uuid == uuid)
          .map(|idx| {
            let acc = &store.accounts[idx];
            let same_proxy = SessionManager::resolve_account_effective_proxy(store, acc)
              .ok()
              .flatten()
              .map(|u| u.to_string() == proxy_str)
              .unwrap_or(false);
            (idx, same_proxy, acc.timezone.clone())
          })
      };
      let Some((idx, same_proxy, cur_tz)) = found else {
        return;
      };
      if !same_proxy {
        return;
      }
      let cur_matches = match cur_tz.as_deref() {
        None => true,
        Some(cur) => {
          cur == real_tz.as_str()
            || expected_tz.as_deref().map(|e| e == cur).unwrap_or(false)
        }
      };
      if !cur_matches || cur_tz.as_deref() == Some(real_tz.as_str()) {
        return;
      }
      locked.store.accounts[idx].timezone = Some(real_tz.clone());
      let _ = locked.persist_metadata();
      let snap = Self::snapshot_from_locked(&locked);
      drop(locked);
      mgr.emit_snapshot(&app, &snap);
    });
  }

  /// v34：启动时自愈 —— 账号配了代理/代理池但 timezone 为空时，立刻按代理自动补全（关键词兜底），
  /// 并后台立即探测真实出口 IP 时区精准覆盖，确保「有代理就不允许时区留空」。
  pub(super) async fn normalize_proxy_account_timezones(self: &Arc<Self>, app: &AppHandle) {
    let mut pending: Vec<(ProviderId, String, Option<String>)> = Vec::new();
    let snap_opt = {
      let mut locked = self.inner.lock().await;
      let store_snapshot = locked.store.clone();
      let mut updates: Vec<(usize, String)> = Vec::new();
      for (idx, acc) in locked.store.accounts.iter().enumerate() {
        let has_proxy = acc
          .proxy_pool_id
          .as_deref()
          .is_some_and(|s| !s.trim().is_empty())
          || acc
            .proxy_url
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        if !has_proxy {
          continue;
        }
        if acc
          .timezone
          .as_deref()
          .map(str::trim)
          .is_some_and(|s| !s.is_empty())
        {
          continue;
        }
        if let Some(tz) = auto_timezone_for_account(&store_snapshot, acc) {
          updates.push((idx, tz));
        }
      }
      for (idx, tz) in &updates {
        locked.store.accounts[*idx].timezone = Some(tz.clone());
        pending.push((
          locked.store.accounts[*idx].provider_id.clone(),
          locked.store.accounts[*idx].uuid.clone(),
          Some(tz.clone()),
        ));
      }
      if updates.is_empty() {
        None
      } else {
        let _ = locked.persist_metadata();
        Some(Self::snapshot_from_locked(&locked))
      }
    };
    if let Some(snap) = snap_opt {
      self.emit_snapshot(app, &snap);
    }
    for (provider_id, uuid, expected_tz) in pending {
      self.spawn_proxy_timezone_probe(app, provider_id, uuid, expected_tz);
    }
  }

  pub async fn select_provider(
    self: &Arc<Self>,
    app: &AppHandle,
    raw_provider: &str,
  ) -> Result<ManagerSnapshot, String> {
    let provider_id = ProviderId::parse(raw_provider).ok_or_else(|| "无效的服务标识".to_string())?;
    let next_seq = self.current_seq.fetch_add(1, Ordering::SeqCst) + 1;

    #[cfg(desktop)]
    let warm_restore = {
      let mut locked = self.inner.lock().await;
      let spec = resolve_provider(&provider_id)
        .ok_or_else(|| "未找到对应的服务配置".to_string())?;
      locked.active_group_id = None;
      locked.selected_provider_id = provider_id.clone();
      self.hide_foreground_slot(app, next_seq, &mut locked).await;
      if spec.info.enabled && locked.conflicts.is_empty() {
        locked
          .last_active_per_provider
          .get(&provider_id)
          .cloned()
          .filter(|k| {
            locked
              .warm_pool
              .get(k)
              .map(|e| e.paint_ready)
              .unwrap_or(false)
              && locked
                .store
                .accounts
                .iter()
                .any(|a| a.provider_id == k.provider_id && a.uuid == k.uuid)
          })
      } else {
        None
      }
    };

    #[cfg(desktop)]
    if let Some(restore_key) = warm_restore {
      return self.switch_account_internal(app, restore_key, false).await;
    }

    #[cfg(not(desktop))]
    {
      let mut locked = self.inner.lock().await;
      let _ = resolve_provider(&provider_id)
        .ok_or_else(|| "未找到对应的服务配置".to_string())?;
      locked.active_group_id = None;
      locked.selected_provider_id = provider_id;
      self.hide_foreground_slot(app, next_seq, &mut locked).await;
      return Ok(Self::snapshot_from_locked(&locked));
    }

    #[cfg(desktop)]
    Ok(self.get_snapshot().await)
  }

  #[allow(clippy::too_many_arguments)]
  pub async fn add_account(
    self: &Arc<Self>,
    app: &AppHandle,
    raw_provider: &str,
    raw_alias: &str,
    raw_proxy_url: Option<&str>,
    raw_timezone: Option<&str>,
    raw_cookies: Option<&str>,
    raw_proxy_pool_id: Option<&str>,
    raw_proxy_pool_node_id: Option<&str>,
    proxy_via_relay: Option<bool>,
    raw_launch_lang: Option<&str>,
    raw_browser_env: Option<&str>,
  ) -> Result<ManagerSnapshot, String> {
    let (snap_opt, _, _, _) = self
      .add_account_inner(
        app,
        raw_provider,
        raw_alias,
        raw_proxy_url,
        raw_timezone,
        raw_cookies,
        raw_proxy_pool_id,
        raw_proxy_pool_node_id,
        proxy_via_relay,
        true,
        raw_launch_lang,
        raw_browser_env,
      )
      .await?;
    crate::observability::record_feature("account.create");
    Ok(snap_opt.unwrap_or(self.get_snapshot().await))
  }

  #[allow(clippy::too_many_arguments)]
  pub(crate) async fn add_account_inner(
    self: &Arc<Self>,
    app: &AppHandle,
    raw_provider: &str,
    raw_alias: &str,
    raw_proxy_url: Option<&str>,
    raw_timezone: Option<&str>,
    raw_cookies: Option<&str>,
    raw_proxy_pool_id: Option<&str>,
    raw_proxy_pool_node_id: Option<&str>,
    proxy_via_relay: Option<bool>,
    switch_and_sync: bool,
    raw_launch_lang: Option<&str>,
    raw_browser_env: Option<&str>,
  ) -> Result<(Option<ManagerSnapshot>, AccountKey, String, bool), String> {
    let provider_id = ProviderId::parse(raw_provider).ok_or_else(|| "无效的服务标识".to_string())?;
    let spec = resolve_provider(&provider_id)
      .ok_or_else(|| "未找到对应的服务配置".to_string())?;
    if !spec.info.enabled {
      return Err(format!("{} 当前待接入，暂不支持添加内嵌账号", spec.info.name));
    }
    let trimmed = raw_alias.trim();
    let (alias, auto_alias) = if trimmed.is_empty() {
      if provider_id.is_custom() {
        let fallback_name = spec.info.short_name.trim();
        (
          if fallback_name.is_empty() {
            "自定义账号".to_string()
          } else {
            fallback_name.to_string()
          },
          false,
        )
      } else {
        ("待登录账号".to_string(), true)
      }
    } else {
      (trimmed.to_string(), false)
    };
    let clean_pool_id = raw_proxy_pool_id
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .map(ToString::to_string);
    let clean_pool_node_id = if clean_pool_id.is_some() {
      raw_proxy_pool_node_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
    } else {
      None
    };
    let proxy_url = if clean_pool_id.is_some() {
      None
    } else {
      platform::parse_account_proxy(raw_proxy_url.unwrap_or_default())?
        .map(|url| platform::format_account_proxy(&url))
    };
    let effective_via_relay = clean_pool_id.is_none()
      && proxy_url.is_some()
      && proxy_via_relay.unwrap_or(false);
    let timezone = platform::parse_account_timezone(raw_timezone.unwrap_or_default())?;
    // v35.5：账号级「浏览器启动语言」（None / 空 = 跟随平台默认设置）。
    let launch_lang = raw_launch_lang
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .map(crate::fp_browser::normalize_provider_launch_lang);
    // v39.4：新建账号时可直接带上「浏览器环境」（mobile / desktop），在新建即拉起浏览器前先落库 + 同步内存表，
    // 保证新建账号选「手机」第一次打开就是竖屏手机窗（不会先按桌面宽窗拉起）。
    let browser_env = raw_browser_env
      .map(|raw| crate::fp_browser::normalize_browser_env_mode(raw))
      .filter(|m| {
        m.as_str() == crate::fp_browser::BROWSER_ENV_MOBILE
          || m.as_str() == crate::fp_browser::BROWSER_ENV_DESKTOP
      });
    let mut proxy_raw = proxy_url.clone().unwrap_or_default();
    // v34：新建账号时若自动补了代理时区，记下 (provider, uuid, 兜底时区) 以便稍后后台探测真实出口 IP 时区
    let mut created_tz_probe: Option<(ProviderId, String, Option<String>)> = None;

    let cookie_raw_opt = raw_cookies
      .map(|s| s.trim())
      .filter(|s| !s.is_empty());

    let (parsed_cookie_specs, cookie_hint, url_opt, cookie_hosts) = {
      let hosts = spec.cookie_hosts();
      if let Some(raw_ck) = cookie_raw_opt {
        let url = Url::parse(&spec.info.entry_url).map_err(|_| "服务入口地址无效".to_string())?;
        let default_host = url
          .host_str()
          .ok_or_else(|| "服务入口域名无效".to_string())?
          .to_string();
        let specs = platform::parse_imported_cookies(
          raw_ck,
          &default_host,
          &hosts,
          (now_ms() / 1000) as i64,
        )?;
        let hint = platform::extract_identity_hint_from_cookies(&specs);
        (Some(specs), hint, Some(url), hosts)
      } else {
        (None, None, None, hosts)
      }
    };

    let (created_key, profile_dir) = {
      let mut locked = self.inner.lock().await;
      if !locked.conflicts.is_empty() {
        return Err("请先处理 UUID 归属冲突后再新增账号".to_string());
      }

      let uuid = loop {
        let candidate = Uuid::new_v4().hyphenated().to_string();
        let used_in_accounts = locked.store.accounts.iter().any(|a| a.uuid == candidate);
        let used_in_cleanup = locked.store.pending_cleanup.iter().any(|k| k.uuid == candidate);
        if !used_in_accounts && !used_in_cleanup {
          break candidate;
        }
      };

      let initial_auth = if provider_id.is_custom() {
        AuthState::Authenticated
      } else if parsed_cookie_specs.is_some() {
        AuthState::Unknown
      } else {
        AuthState::LoggedOut
      };

      if let Some(ref pid) = clean_pool_id {
        if !locked.store.proxy_pools.iter().any(|p| &p.id == pid) {
          return Err("所选代理池不存在".to_string());
        }
      }

      let mut new_record = AccountRecord {
        provider_id: provider_id.clone(),
        uuid: uuid.clone(),
        alias,
        created_at_ms: now_ms(),
        auto_alias,
        proxy_url,
        proxy_via_relay: effective_via_relay,
        proxy_pool_id: clean_pool_id.clone(),
        proxy_pool_node_id: clean_pool_node_id.clone(),
        proxy_session_nonce: None,
        timezone,
        avatar_url: None,
        quota_text: None,
        quota_percent: None,
        quota_detail: None,
        auth_state: initial_auth,
        auth_updated_at_ms: if initial_auth == AuthState::Authenticated {
          now_ms()
        } else {
          0
        },
        cookie_expires_at_ms: None,
        cookie_session_only: false,
        // v35.2（I1）：iOS 纯协议——新建账号时 Hark / Muse 也立即置 lightweight_chat=true，
        // 不再等下次重启才被 enforce_ios_protocol_only 修正（避免新建后短暂出现网页态/模式不一致）。
        lightweight_chat: provider_id.is_xiaodou()
          || provider_id.is_dot()
          || provider_id.is_pickle()
          || (cfg!(target_os = "ios") && (provider_id.is_hark() || provider_id.is_muse())),
        cue_agents: Vec::new(),
        active_cue_agent_uid: None,
        launch_lang: launch_lang.clone(),
        browser_env: browser_env.clone(),
        pickle_profile: None,
        pickle_headers: None,
        pickle_invite: None,
        pickle_wait_state: None,
        pickle_build_lock: None,
        pickle_phone: None,
      };
      // v34：「选代理即自动设为代理的时区，不允许留空」——未手填时区而配了代理时，立即按代理/代理池自动推导时区，
      // 并在随后后台立即探测该代理的真实出口 IP 时区来精准覆盖。
      let manual_tz_in_add = new_record.timezone.is_some();
      let has_proxy_in_add = new_record.proxy_pool_id.is_some()
        || new_record.proxy_url.is_some()
        || new_record.proxy_via_relay;
      if !manual_tz_in_add && has_proxy_in_add {
        new_record.timezone = auto_timezone_for_account(&locked.store, &new_record);
        created_tz_probe = Some((
          new_record.provider_id.clone(),
          new_record.uuid.clone(),
          new_record.timezone.clone(),
        ));
      }
      if new_record.proxy_pool_id.is_some() {
        if let Ok(Some(eff)) = Self::resolve_account_effective_proxy(&locked.store, &new_record) {
          proxy_raw = eff.to_string();
        }
      }
      locked.store.accounts.push(new_record);
      if let Err(err) = locked.persist_metadata() {
        locked.store.accounts.pop();
        return Err(err);
      }
      // v39.4：账号落库后立即同步「浏览器环境」内存表，随后新建即拉起时 resolve_mobile_env_args 能立刻读到。
      Self::sync_browser_env_overrides_locked(&locked);
      self.mark_store_dirty();
      locked.selected_provider_id = provider_id.clone();
      let dir = locked.app_data_dir.join("profiles").join(&uuid);
      (AccountKey { provider_id, uuid }, dir)
    };

    let needs_singbox_sync = effective_via_relay || clean_pool_id.is_some();
    if needs_singbox_sync {
      let _ = self.sync_singbox_runtime(app).await;
      if clean_pool_id.is_some() {
        let locked = self.inner.lock().await;
        if let Some(acc) = locked
          .store
          .accounts
          .iter()
          .find(|a| a.provider_id == created_key.provider_id && a.uuid == created_key.uuid)
        {
          if let Ok(Some(eff)) = Self::resolve_account_effective_proxy(&locked.store, acc) {
            proxy_raw = eff.to_string();
          }
        }
      }
    }
    if let Some((pid, uid, expected_tz)) = created_tz_probe {
      self.spawn_proxy_timezone_probe(app, pid, uid, expected_tz);
    }

    if let (Some(specs), Some(url)) = (parsed_cookie_specs.as_ref(), url_opt.as_ref()) {
      let write_res = self
        .write_imported_cookies_to_store(
          app,
          &created_key,
          url,
          &proxy_raw,
          &profile_dir,
          specs,
          &cookie_hosts,
        )
        .await;
      let win_cold_summary = match write_res {
        Ok(summary) => summary,
        Err(err) => {
          let mut locked = self.inner.lock().await;
          locked.cookie_identity_hints.remove(&created_key);
          locked
            .store
            .accounts
            .retain(|a| !(a.provider_id == created_key.provider_id && a.uuid == created_key.uuid));
          locked.persist_or_notify(MessageWrites::Unchanged);
          return Err(err);
        }
      };

      if created_key.provider_id.is_muse() {
        crate::protocol_muse::invalidate_account_caches(&created_key.uuid);
      }

      if let Some(hint) = cookie_hint {
        let mut locked = self.inner.lock().await;
        locked.cookie_identity_hints.insert(created_key.clone(), hint);
      }

      #[cfg(desktop)]
      if let Some(summary) = win_cold_summary {
        self.apply_cookie_expiry_summary(app, &created_key, summary).await;
      }
      #[cfg(not(desktop))]
      let _ = win_cold_summary;

      if created_key.provider_id.is_cue() {
        let _ = self.refresh_cue_account_status(app, &created_key.uuid).await;
      } else if created_key.provider_id.is_xiaodou() || created_key.provider_id.is_dot() {
        let _ = self
          .refresh_lightweight_account_status(app, created_key.clone(), false)
          .await;
      } else if created_key.provider_id.is_hark() || created_key.provider_id.is_muse() {
        // v27（问题 #2）：新建带 Cookie 导入的 Hark/Muse 账号立即校验登录态，不再停在 AuthState::Unknown。
        let _ = self
          .refresh_lightweight_account_status_after_sync(app, created_key.clone())
          .await;
        #[cfg(desktop)]
        if win_cold_summary.is_none() {
          self
            .refresh_account_cookie_expiry(app, created_key.clone(), true)
            .await;
        }
      } else {
        #[cfg(desktop)]
        if win_cold_summary.is_none() {
          self
            .refresh_account_cookie_expiry(app, created_key.clone(), true)
            .await;
        }
      }

      let resolved_alias = {
        let locked = self.inner.lock().await;
        locked
          .store
          .accounts
          .iter()
          .find(|a| a.provider_id == created_key.provider_id && a.uuid == created_key.uuid)
          .map(|a| a.alias.clone())
          .unwrap_or_else(|| "待登录账号".to_string())
      };

      if switch_and_sync {
        self.schedule_auth_cloud_push(app);
        let _ = self.switch_account_internal(app, created_key.clone(), false).await?;
        // v33.0 路线B：新建账号「创建并打开」= 用户明确要打开网页 → 显式拉起一次它的独立原生窗口（纯协议服务自动跳过）。
        #[cfg(windows)]
        {
          let _ = self
            .ensure_fp_account_running(app, created_key.provider_id.as_str(), created_key.uuid.as_str(), true)
            .await;
        }
        let snap = {
          let mut locked = self.inner.lock().await;
          locked.notice = Some("已通过 Cookie 添加一个账号".to_string());
          Self::snapshot_from_locked(&locked)
        };
        self.emit_snapshot(app, &snap);
        return Ok((Some(snap), created_key, resolved_alias, needs_singbox_sync));
      }

      return Ok((None, created_key, resolved_alias, needs_singbox_sync));
    }

    let resolved_alias = {
      let locked = self.inner.lock().await;
      locked
        .store
        .accounts
        .iter()
        .find(|a| a.provider_id == created_key.provider_id && a.uuid == created_key.uuid)
        .map(|a| a.alias.clone())
        .unwrap_or_else(|| "待登录账号".to_string())
    };
    if switch_and_sync {
      // v31.4：回退 v31.3 的「新建账号直开纯原生大窗」（用户原话：「同时不用单独大窗登录了 因为不是大窗问题」）。
      // 新建账号点「创建并打开」恢复直接贴靠进单屏，配合 fp_browser 的 1 秒零 CDP 原生 F5 首启轻推秒出页面；
      // 手动「弹出大窗 / 收回贴靠」的纯原生大窗能力仍完整保留。
      let _ = self.switch_account_internal(app, created_key.clone(), false).await?;
      // v33.0 路线B：新建账号「创建并打开」是用户明确要打开网页 → 显式拉起一次独立原生窗口。
      #[cfg(windows)]
      {
        let _ = self
          .ensure_fp_account_running(app, created_key.provider_id.as_str(), created_key.uuid.as_str(), true)
          .await;
      }
      Ok((Some(self.get_snapshot().await), created_key, resolved_alias, needs_singbox_sync))
    } else {
      Ok((None, created_key, resolved_alias, needs_singbox_sync))
    }
  }

  #[allow(clippy::too_many_arguments)]
  pub async fn test_account_proxy(
    &self,
    app: &AppHandle,
    raw_provider: &str,
    raw_proxy_url: &str,
    account_uuid: Option<&str>,
    proxy_pool_id: Option<&str>,
    proxy_pool_node_id: Option<&str>,
    proxy_via_relay: Option<bool>,
  ) -> Result<ProxyTestResult, String> {
    let provider_id = ProviderId::parse(raw_provider).ok_or_else(|| "无效的服务标识".to_string())?;
    let entry_url = resolve_provider(&provider_id)
      .ok_or_else(|| "未找到对应的服务配置".to_string())?
      .info
      .entry_url;

    let clean_pool_id = proxy_pool_id.map(str::trim).filter(|s| !s.is_empty());
    let clean_pref_node_id = proxy_pool_node_id.map(str::trim).filter(|s| !s.is_empty());
    let pool_probe = if let Some(pool_id) = clean_pool_id {
      let probe_uuid = account_uuid
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("probe000");

      enum PoolProbeResolution {
        Candidate((String, String, bool, Url)),
        TempSubNode {
          pool_name: String,
          node: SubscriptionNode,
          bypass_tun: bool,
          enable_ipv6: bool,
        },
        NeedsRuntimeSync,
      }

      let resolve_candidate = |store: &AccountsStoreFile| -> Result<Option<(String, String, bool, Url)>, String> {
        let acc = store
          .accounts
          .iter()
          .find(|a| a.provider_id == provider_id && a.uuid == probe_uuid);
        let resolved = Self::resolve_account_pool_route_candidates(
          store,
          pool_id,
          probe_uuid,
          provider_id.as_str(),
          acc.map(|a| a.alias.as_str()),
          acc.and_then(|a| a.proxy_session_nonce.as_deref()),
          clean_pref_node_id,
          true,
        )?;
        Ok(resolved.map(|(pool_name, candidates, active_idx, pinned, _)| {
          let (_, node_name, candidate_url) = candidates[active_idx].clone();
          (pool_name, node_name, pinned, candidate_url)
        }))
      };

      let first_try = {
        let locked = self.inner.lock().await;
        if let Some(item) = resolve_candidate(&locked.store)? {
          PoolProbeResolution::Candidate(item)
        } else {
          let pool = locked
            .store
            .proxy_pools
            .iter()
            .find(|p| p.id == pool_id)
            .ok_or_else(|| "所选代理池不存在".to_string())?;
          if let Some(pref_id) = clean_pref_node_id {
            if let Some(reason) = crate::singbox_sidecar::get_skipped_pool_node_reason(pool_id, pref_id) {
              return Err(format!("所选节点未通过 sing-box 校验：{reason}"));
            }
            if let Some(sub_node) = pool.subscription_nodes.iter().find(|n| n.id == pref_id) {
              if !sub_node.enabled {
                return Err("所选节点当前未启用，请先在代理池中勾选并保存".to_string());
              }
              PoolProbeResolution::TempSubNode {
                pool_name: pool.name.clone(),
                node: sub_node.clone(),
                bypass_tun: pool.bypass_tun,
                enable_ipv6: locked.store.settings.relay_proxy.enable_ipv6,
              }
            } else {
              return Err("所选指定节点不在当前代理池中，请重新选择或保存代理池".to_string());
            }
          } else if pool.subscription_nodes.iter().any(|n| n.enabled) {
            PoolProbeResolution::NeedsRuntimeSync
          } else {
            return Err("所选代理池内没有可用节点（如已勾选订阅节点请先保存代理池）".to_string());
          }
        }
      };

      match first_try {
        PoolProbeResolution::Candidate(item) => Some(item),
        PoolProbeResolution::TempSubNode {
          pool_name,
          node,
          bypass_tun,
          enable_ipv6,
        } => {
          let route_tag = format!("池「{}」· {} (固定)", pool_name, node.name);
          return crate::singbox_sidecar::probe_subscription_node_temp(
            app,
            &node,
            &entry_url,
            bypass_tun,
            enable_ipv6,
            &route_tag,
          )
          .await;
        }
        PoolProbeResolution::NeedsRuntimeSync => {
          self.sync_singbox_runtime(app).await?;
          let locked = self.inner.lock().await;
          let Some(item) = resolve_candidate(&locked.store)? else {
            return Err("所选代理池内没有可用节点（如已勾选订阅节点请先保存代理池）".to_string());
          };
          Some(item)
        }
      }
    } else {
      None
    };

    if let Some((pool_name, node_name, pinned, candidate_url)) = pool_probe {
      let route_tag = format!(
        "池「{}」· {} ({})",
        pool_name,
        node_name,
        if pinned { "固定" } else { "自动" }
      );
      let proxy_str = candidate_url.to_string();
      let (res, exit_info) = tokio::join!(
        platform::test_account_proxy(&entry_url, &proxy_str),
        platform::probe_proxy_exit_ip(&proxy_str)
      );
      let mut result = res?;
      result.route_label = Some(route_tag.clone());
      if let Some((ip, loc, tz)) = exit_info {
        let loc_part = loc
          .as_ref()
          .map(|l| format!(" ({l})"))
          .unwrap_or_default();
        // v29（问题 #6）：绿色探测结果框里直接展示出口 IP 的时区（如 · 时区 Asia/Tokyo）。
        let tz_part = tz
          .as_deref()
          .map(str::trim)
          .filter(|s| !s.is_empty())
          .map(|t| format!(" · 时区 {t}"))
          .unwrap_or_default();
        result.exit_ip = Some(ip.clone());
        result.exit_location = loc;
        // v34：记住这次真实出口 IP 时区，选代理/切代理时优先采用
        remember_proxy_exit_timezone(&proxy_str, tz.as_deref());
        result.timezone = tz;
        result.message = format!("{route_tag} · {} · 出口 {ip}{loc_part}{tz_part}", result.message);
      } else {
        result.message = format!("{route_tag} · {}", result.message);
      }
      return Ok(result);
    }

    let (resolved, probe_session_nonce) = {
      let locked = self.inner.lock().await;
      let acc_match = account_uuid
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|uid| {
          locked
            .store
            .accounts
            .iter()
            .find(|a| a.provider_id == provider_id && a.uuid == uid)
        });
      let nonce = acc_match.and_then(|a| a.proxy_session_nonce.clone());
      let resolved = platform::resolve_proxy_url_template_with_session(
        raw_proxy_url,
        provider_id.as_str(),
        acc_match.map(|a| a.uuid.as_str()).unwrap_or("probe000"),
        acc_match.map(|a| a.alias.as_str()).or(Some("probe")),
        nonce.as_deref(),
        true,
      );
      (resolved, nonce)
    };
    let _ = probe_session_nonce;

    if proxy_via_relay.unwrap_or(false) && !resolved.trim().is_empty() {
      let (relay_spec, enable_ipv6) = {
        let locked = self.inner.lock().await;
        (
          crate::singbox_sidecar::resolve_relay_outbound(
            &locked.store.settings.relay_proxy,
            &locked.store.proxy_pools,
          ),
          locked.store.settings.relay_proxy.enable_ipv6,
        )
      };
      let relay_spec =
        relay_spec.ok_or_else(|| "请先在「代理池」中启用并配置全局前置线路代理".to_string())?;
      return crate::singbox_sidecar::probe_chained_proxy_temp(
        app,
        &relay_spec,
        &resolved,
        &entry_url,
        enable_ipv6,
      )
      .await;
    }

    let (res, exit_info) = tokio::join!(
      platform::test_account_proxy(&entry_url, &resolved),
      platform::probe_proxy_exit_ip(&resolved)
    );
    let mut result = res?;
    if let Some((ip, loc, tz)) = exit_info {
      let loc_part = loc
        .as_ref()
        .map(|l| format!(" ({l})"))
        .unwrap_or_default();
      // v29（问题 #6）：绿色探测结果框里直接展示出口 IP 的时区（如 · 时区 Asia/Tokyo）。
      let tz_part = tz
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|t| format!(" · 时区 {t}"))
        .unwrap_or_default();
      result.exit_ip = Some(ip.clone());
      result.exit_location = loc;
      // v34：记住这次真实出口 IP 时区，选代理/切代理时优先采用
      remember_proxy_exit_timezone(&resolved, tz.as_deref());
      result.timezone = tz;
      result.message = format!("{} · 出口 {ip}{loc_part}{tz_part}", result.message);
    }
    Ok(result)
  }

  #[allow(clippy::too_many_arguments)]
  pub async fn update_account_settings(
    self: &Arc<Self>,
    app: &AppHandle,
    raw_provider: &str,
    raw_uuid: &str,
    raw_alias: &str,
    raw_proxy_url: Option<&str>,
    raw_timezone: Option<&str>,
    raw_proxy_pool_id: Option<&str>,
    raw_proxy_pool_node_id: Option<&str>,
    proxy_via_relay: Option<bool>,
    raw_launch_lang: Option<&str>,
  ) -> Result<ManagerSnapshot, String> {
    let provider_id = ProviderId::parse(raw_provider).ok_or_else(|| "无效的服务标识".to_string())?;
    let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
    let alias = raw_alias.trim();
    if alias.is_empty()
      && raw_timezone.is_none()
      && raw_proxy_pool_id.is_none()
      && (raw_proxy_url.is_none() || !platform::SUPPORTS_ACCOUNT_PROXY)
    {
      return Err("账号别名不能为空".to_string());
    }
    let proxy_update = raw_proxy_url.map(platform::parse_account_proxy).transpose()?;
    let timezone_update = raw_timezone.map(platform::parse_account_timezone).transpose()?;

    let mut locked = self.inner.lock().await;
    let spec = resolve_provider(&provider_id)
      .ok_or_else(|| "未找到对应的服务配置".to_string())?;
    let index = locked
      .store
      .accounts
      .iter()
      .position(|a| a.provider_id == provider_id && a.uuid == uuid)
      .ok_or_else(|| "未找到匹配的账号记录".to_string())?;
    let mut updated = locked.store.accounts[index].clone();
    if !alias.is_empty() {
      updated.alias = alias.to_string();
      updated.auto_alias = false;
    }
    // v35.5：账号级「浏览器启动语言」（None / 空 = 本次不修改，保持原设置 / 平台默认）。
    if let Some(raw_lang) = raw_launch_lang.map(str::trim).filter(|s| !s.is_empty()) {
      updated.launch_lang = Some(crate::fp_browser::normalize_provider_launch_lang(raw_lang));
    }

    if let Some(raw_pid) = raw_proxy_pool_id {
      let clean_pid = raw_pid.trim();
      if clean_pid.is_empty() {
        updated.proxy_pool_id = None;
        updated.proxy_pool_node_id = None;
        if let Some(proxy) = proxy_update {
          updated.proxy_url = proxy.map(|url| platform::format_account_proxy(&url));
        }
      } else {
        if !locked.store.proxy_pools.iter().any(|p| p.id == clean_pid) {
          return Err("所选代理池不存在".to_string());
        }
        updated.proxy_pool_id = Some(clean_pid.to_string());
        updated.proxy_url = None;
        if let Some(raw_nid) = raw_proxy_pool_node_id {
          let clean_nid = raw_nid.trim();
          updated.proxy_pool_node_id = if clean_nid.is_empty() {
            None
          } else {
            Some(clean_nid.to_string())
          };
        }
      }
    } else if let Some(proxy) = proxy_update {
      updated.proxy_url = proxy.map(|url| platform::format_account_proxy(&url));
      if updated.proxy_url.is_some() {
        updated.proxy_pool_id = None;
        updated.proxy_pool_node_id = None;
      }
    } else if let Some(raw_nid) = raw_proxy_pool_node_id {
      if updated.proxy_pool_id.is_some() {
        let clean_nid = raw_nid.trim();
        updated.proxy_pool_node_id = if clean_nid.is_empty() {
          None
        } else {
          Some(clean_nid.to_string())
        };
      }
    }

    if let Some(via) = proxy_via_relay {
      updated.proxy_via_relay = via && updated.proxy_pool_id.is_none() && updated.proxy_url.is_some();
    } else if updated.proxy_pool_id.is_some() || updated.proxy_url.is_none() {
      updated.proxy_via_relay = false;
    }

    if let Some(tz) = timezone_update.clone() {
      updated.timezone = tz;
    }
    let proxy_changed = updated.proxy_url != locked.store.accounts[index].proxy_url
      || updated.proxy_via_relay != locked.store.accounts[index].proxy_via_relay
      || updated.proxy_pool_id != locked.store.accounts[index].proxy_pool_id
      || updated.proxy_pool_node_id != locked.store.accounts[index].proxy_pool_node_id;
    // v34：「选代理就自动设为代理的时区，不允许留空」：
    //  - 换了代理 / 代理池 / 固定节点 → 不管本次带没带时区，都改为新代理推导出的时区；
    //  - 代理没变但时区为空、或本次被清空（界面选「跟随代理」）→ 按当前代理自动补全；
    //  - 用户刻意手动填了非空时区且代理未变 → 保留用户选择。
    let account_has_proxy = updated
      .proxy_pool_id
      .as_deref()
      .is_some_and(|s| !s.trim().is_empty())
      || updated
        .proxy_url
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
      || updated.proxy_via_relay;
    let user_manual_tz = timezone_update.clone().flatten().is_some();
    let mut auto_tz_applied = false;
    if account_has_proxy && (proxy_changed || updated.timezone.is_none()) {
      updated.timezone = auto_timezone_for_account(&locked.store, &updated);
      auto_tz_applied = !user_manual_tz || proxy_changed;
    }
    let timezone_changed = updated.timezone != locked.store.accounts[index].timezone;
    if (proxy_changed || timezone_changed) && !locked.conflicts.is_empty() {
      return Err("请先处理 UUID 归属冲突后再修改代理或时区".to_string());
    }
    if updated == locked.store.accounts[index] {
      return Ok(Self::snapshot_from_locked(&locked));
    }
    let previous = std::mem::replace(&mut locked.store.accounts[index], updated);
    if let Err(err) = locked.persist_metadata() {
      locked.store.accounts[index] = previous;
      return Err(err);
    }
    // v34：自动推导的时区只是兜底，后台立即探测该代理的真实出口 IP 时区来精准覆盖
    if auto_tz_applied && account_has_proxy {
      let expected_tz = locked.store.accounts[index].timezone.clone();
      self.spawn_proxy_timezone_probe(
        app,
        provider_id.clone(),
        uuid.clone(),
        expected_tz,
      );
    }

    #[cfg(desktop)]
    if proxy_changed || timezone_changed {
      let key = AccountKey {
        provider_id: provider_id.clone(),
        uuid: uuid.clone(),
      };
      let native_stage = Self::uses_native_direct_stage(&locked.store.accounts[index]);
      let was_active = locked.active_slot.as_ref().is_some_and(|slot| slot.account_key == key);
      locked.prewarm_failed.remove(&key);
      if let Some(entry) = locked.warm_pool.remove(&key) {
        Self::close_warm_entry(app, entry);
      }
      if was_active && !native_stage {
        let next_seq = self.current_seq.fetch_add(1, Ordering::SeqCst) + 1;
        self.hide_foreground_slot(app, next_seq, &mut locked).await;
        locked.notice = None;
        let account = locked.store.accounts[index].clone();
        let app_data_dir = locked.app_data_dir.clone();
        let view_instance_id = self.view_counter.fetch_add(1, Ordering::SeqCst);
        drop(locked);
        let _ = self.sync_singbox_runtime(app).await;
        return self
          .open_desktop_session(app, account, app_data_dir, next_seq, view_instance_id, false)
          .await;
      } else {
        Self::apply_desktop_layout_locked(app, &locked);
      }
    }

    if let Some(slot) = &locked.active_slot {
      if slot.committed && slot.account_key.provider_id == provider_id && slot.account_key.uuid == uuid {
        let title = format!("{} · {}", spec.info.short_name, locked.store.accounts[index].alias);
        #[cfg(desktop)]
        if let Some(main_win) = app.get_window("main") {
          let _ = main_win.set_title(&title);
        }
        #[cfg(mobile)]
        {
          let _ = crate::platform::mobile::update_account_title(app, slot.switch_seq, &title).await;
        }
      }
    }

    let snap = Self::snapshot_from_locked(&locked);
    drop(locked);
    if proxy_changed {
      let _ = self.sync_singbox_runtime(app).await;
    }
    // v28（问题 #4）：时区改为经 Moltskin 159 `TZ` 环境变量按进程生效（启动时注入），
    // 修改时区后若该账号指纹内核正在屏上运行，立即重启使其用新时区生效。
    #[cfg(windows)]
    if timezone_changed
      && crate::fp_browser::is_running(&uuid)
      && crate::fp_browser::is_account_pinned_on_stage(&uuid)
    {
      let _ = crate::fp_browser::sleep_account_sync(&uuid);
      let single_screen = crate::fp_browser::split_mode() <= 1;
      let _ = self
        .ensure_fp_account_running(app, provider_id.as_str(), &uuid, single_screen)
        .await;
      let _ = app.emit("fp-layout-resync", serde_json::json!({ "uuid": uuid }));
      return Ok(self.get_snapshot().await);
    }
    Ok(snap)
  }

  pub async fn fetch_subscription_nodes(
    &self,
    source: &str,
  ) -> Result<Vec<SubscriptionNode>, String> {
    crate::singbox_sidecar::fetch_subscription_nodes(source).await
  }

  #[allow(clippy::too_many_arguments)]
  pub async fn save_proxy_pool(
    &self,
    app: &AppHandle,
    pool_id: Option<&str>,
    raw_name: &str,
    raw_proxies: &[String],
    raw_timezone: Option<&str>,
    account_keys: &[AccountKey],
    subscription_url: Option<&str>,
    node_filter: Option<&str>,
    subscription_nodes: Option<Vec<SubscriptionNode>>,
    bypass_tun: bool,
    dynamic_rotating: bool,
    enable_ipv6: Option<bool>,
  ) -> Result<ManagerSnapshot, String> {
    let name = raw_name.trim();
    if name.is_empty() {
      return Err("代理池名称不能为空".to_string());
    }
    let has_nonempty_manual = raw_proxies
      .iter()
      .any(|l| !l.trim().is_empty() && !l.trim().starts_with('#'));
    let sub_nodes = subscription_nodes.unwrap_or_default();
    let has_active_sub = sub_nodes.iter().any(|n| n.enabled);
    if !has_nonempty_manual && !has_active_sub {
      return Err("请至少输入一条有效代理地址，或拉取并勾选至少 1 个订阅节点".to_string());
    }
    let proxies = if has_nonempty_manual {
      Self::expand_proxy_pool_entries(raw_proxies)?
    } else {
      Vec::new()
    };
    #[cfg(mobile)]
    if has_active_sub {
      let effective_ipv6 = if let Some(v) = enable_ipv6 {
        v
      } else {
        self.inner.lock().await.store.settings.relay_proxy.enable_ipv6
      };
      crate::singbox_sidecar::validate_subscription_nodes(&sub_nodes, effective_ipv6).await?;
    }
    let timezone = raw_timezone
      .map(platform::parse_account_timezone)
      .transpose()?
      .flatten();
    // v34：新建/保存代理池时若没有手填时区，按池名 / 节点名 / 代理地址关键词兜底推导一个时区，
    // 绑定账号时（账号自身时区为空）直接写入，保证「配了代理池就不允许时区留空」。
    let pool_hint_tz: Option<String> = timezone.clone().or_else(|| {
      let mut hints: Vec<String> = Vec::new();
      hints.push(name.to_string());
      for p in proxies.iter().take(8) {
        hints.push(p.clone());
      }
      for n in sub_nodes.iter().filter(|n| n.enabled).take(20) {
        hints.push(n.name.clone());
      }
      let refs: Vec<&str> = hints.iter().map(|s| s.as_str()).collect();
      platform::guess_timezone_from_proxy_hints(&refs)
    });
    let target_set: HashSet<(ProviderId, String)> = account_keys
      .iter()
      .map(|k| (k.provider_id.clone(), k.uuid.clone()))
      .collect();

    let (resolved_id, prev_pool, prev_account_bindings, prev_enable_ipv6, snap) = {
      let mut locked = self.inner.lock().await;
      let resolved_id = pool_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| Uuid::new_v4().to_string());
      let prev_pool = locked
        .store
        .proxy_pools
        .iter()
        .find(|p| p.id == resolved_id)
        .cloned();
      let prev_enable_ipv6 = locked.store.settings.relay_proxy.enable_ipv6;
      let ipv6_changed = enable_ipv6.is_some_and(|v| v != prev_enable_ipv6);
      if let Some(v) = enable_ipv6 {
        locked.store.settings.relay_proxy.enable_ipv6 = v;
      }

      let clean_sub_url = subscription_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
      let clean_filter = node_filter
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
      let sub_updated_ms = if !sub_nodes.is_empty() {
        Some(now_ms())
      } else {
        None
      };

      let pool = ProxyPool {
        id: resolved_id.clone(),
        name: name.to_string(),
        proxies: proxies.clone(),
        timezone: timezone.clone(),
        subscription_url: clean_sub_url,
        node_filter: clean_filter,
        subscription_nodes: sub_nodes,
        subscription_updated_at_ms: sub_updated_ms,
        bypass_tun,
        dynamic_rotating,
        updated_at_ms: now_ms(),
      };
      let prev_dynamic_rotating = prev_pool.as_ref().map(|p| p.dynamic_rotating);
      if let Some(pos) = locked.store.proxy_pools.iter().position(|p| p.id == resolved_id) {
        locked.store.proxy_pools[pos] = pool;
      } else {
        locked.store.proxy_pools.push(pool);
      }

      let mut affected_keys = Vec::new();
      let mut prev_account_bindings = Vec::new();
      let pool_snapshot = locked
        .store
        .proxy_pools
        .iter()
        .find(|p| p.id == resolved_id)
        .cloned();
      let node_exists_in_pool = |node_id: &str| -> bool {
        let Some(ref pl) = pool_snapshot else {
          return false;
        };
        if let Some(raw_manual) = node_id.strip_prefix("manual:") {
          return pl.proxies.iter().any(|p| p == raw_manual);
        }
        pl.subscription_nodes
          .iter()
          .any(|n| n.enabled && n.id == node_id)
      };
      for acc in &mut locked.store.accounts {
        let key_tuple = (acc.provider_id.clone(), acc.uuid.clone());
        let should_bind = target_set.contains(&key_tuple);
        let was_bound = acc.proxy_pool_id.as_deref() == Some(resolved_id.as_str());
        let orig_binding = (
          acc.provider_id.clone(),
          acc.uuid.clone(),
          acc.proxy_pool_id.clone(),
          acc.proxy_pool_node_id.clone(),
          acc.proxy_url.clone(),
          acc.timezone.clone(),
        );
        let mut modified_fields = false;
        if should_bind {
          let mut changed = false;
          if !was_bound {
            acc.proxy_pool_id = Some(resolved_id.clone());
            acc.proxy_pool_node_id = None;
            acc.proxy_url = None;
            if acc.timezone.is_none() {
              // v34：紧绑代理池时账号时区为空 → 自动写入池时区（手填值优先，其次关键词兜底）
              acc.timezone = pool_hint_tz.clone();
            }
            changed = true;
            modified_fields = true;
          } else if let Some(ref pinned_id) = acc.proxy_pool_node_id {
            if !node_exists_in_pool(pinned_id) {
              acc.proxy_pool_node_id = None;
              changed = true;
              modified_fields = true;
            }
          }
          if !changed && prev_dynamic_rotating.is_some_and(|prev| prev != dynamic_rotating) {
            changed = true;
          }
          if changed || (ipv6_changed && acc.proxy_via_relay) {
            affected_keys.push(AccountKey {
              provider_id: acc.provider_id.clone(),
              uuid: acc.uuid.clone(),
            });
          }
        } else if was_bound {
          acc.proxy_pool_id = None;
          acc.proxy_pool_node_id = None;
          modified_fields = true;
          affected_keys.push(AccountKey {
            provider_id: acc.provider_id.clone(),
            uuid: acc.uuid.clone(),
          });
        } else if ipv6_changed && acc.proxy_via_relay {
          affected_keys.push(AccountKey {
            provider_id: acc.provider_id.clone(),
            uuid: acc.uuid.clone(),
          });
        }
        if modified_fields {
          prev_account_bindings.push(orig_binding);
        }
      }

      locked.persist_metadata()?;
      self.mark_store_dirty();

      let evict_urls: Vec<Option<Url>> = locked
        .store
        .accounts
        .iter()
        .filter(|a| {
          a.proxy_pool_id.as_deref() == Some(resolved_id.as_str())
            || affected_keys
              .iter()
              .any(|k| k.provider_id == a.provider_id && k.uuid == a.uuid)
        })
        .map(|a| Self::resolve_account_effective_proxy(&locked.store, a).ok().flatten())
        .collect();
      for u in &evict_urls {
        crate::protocol_client::evict_protocol_http_client(u.as_ref());
      }

      #[cfg(desktop)]
      for key in affected_keys {
        locked.prewarm_failed.remove(&key);
        if let Some(entry) = locked.warm_pool.remove(&key) {
          Self::close_warm_entry(app, entry);
        }
      }
      #[cfg(not(desktop))]
      let _ = app;

      let snap = Self::snapshot_from_locked(&locked);
      (
        resolved_id,
        prev_pool,
        prev_account_bindings,
        prev_enable_ipv6,
        snap,
      )
    };

    if let Err(err) = self.sync_singbox_runtime(app).await {
      let rollback_snap = {
        let mut locked = self.inner.lock().await;
        if let Some(old_pool) = prev_pool {
          if let Some(pos) = locked.store.proxy_pools.iter().position(|p| p.id == resolved_id) {
            locked.store.proxy_pools[pos] = old_pool;
          } else {
            locked.store.proxy_pools.push(old_pool);
          }
        } else {
          locked.store.proxy_pools.retain(|p| p.id != resolved_id);
        }
        locked.store.settings.relay_proxy.enable_ipv6 = prev_enable_ipv6;
        for (pid, uuid, old_pool_id, old_node_id, old_proxy_url, old_tz) in prev_account_bindings {
          if let Some(acc) = locked
            .store
            .accounts
            .iter_mut()
            .find(|a| a.provider_id == pid && a.uuid == uuid)
          {
            acc.proxy_pool_id = old_pool_id;
            acc.proxy_pool_node_id = old_node_id;
            acc.proxy_url = old_proxy_url;
            acc.timezone = old_tz;
          }
        }
        locked.persist_or_notify(MessageWrites::Unchanged);
        Self::snapshot_from_locked(&locked)
      };
      let _ = self.sync_singbox_runtime(app).await;
      self.emit_snapshot(app, &rollback_snap);
      return Err(err);
    }
    #[cfg(desktop)]
    {
      let locked = self.inner.lock().await;
      Self::sync_bound_pool_routes(&locked.store, &resolved_id);
    }
    #[cfg(mobile)]
    let _ = resolved_id;
    Ok(snap)
  }

  pub async fn rotate_account_proxy_session(
    self: &Arc<Self>,
    app: &AppHandle,
    raw_provider: &str,
    raw_uuid: &str,
  ) -> Result<ManagerSnapshot, String> {
    let provider_id =
      ProviderId::parse(raw_provider).ok_or_else(|| "无效的服务标识".to_string())?;
    let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
    let next_nonce: String = Uuid::new_v4().simple().to_string().chars().take(10).collect();

    let mut locked = self.inner.lock().await;
    let index = locked
      .store
      .accounts
      .iter()
      .position(|a| a.provider_id == provider_id && a.uuid == uuid)
      .ok_or_else(|| "未找到匹配的账号记录".to_string())?;

    let old_effective = Self::resolve_account_effective_proxy(&locked.store, &locked.store.accounts[index])
      .ok()
      .flatten();
    locked.store.accounts[index].proxy_session_nonce = Some(next_nonce);
    let alias = locked.store.accounts[index].alias.clone();

    locked.persist_metadata()?;
    self.mark_store_dirty();

    crate::protocol_client::evict_protocol_http_client(old_effective.as_ref());
    if let Some(ref pid) = locked.store.accounts[index].proxy_pool_id.clone() {
      Self::sync_bound_pool_routes(&locked.store, pid);
    } else if let Ok(Some(new_eff)) =
      Self::resolve_account_effective_proxy(&locked.store, &locked.store.accounts[index])
    {
      crate::protocol_client::evict_protocol_http_client(Some(&new_eff));
    }

    let notice_text = format!("已为「{alias}」刷新代理会话 IP");
    let key = AccountKey {
      provider_id: provider_id.clone(),
      uuid: uuid.clone(),
    };

    #[cfg(desktop)]
    {
      let native_stage = Self::uses_native_direct_stage(&locked.store.accounts[index]);
      let was_active = locked
        .active_slot
        .as_ref()
        .is_some_and(|slot| slot.account_key == key);
      locked.prewarm_failed.remove(&key);
      if let Some(entry) = locked.warm_pool.remove(&key) {
        Self::close_warm_entry(app, entry);
      }
      if was_active && !native_stage {
        let next_seq = self.current_seq.fetch_add(1, Ordering::SeqCst) + 1;
        self.hide_foreground_slot(app, next_seq, &mut locked).await;
        locked.notice = Some(notice_text);
        let account = locked.store.accounts[index].clone();
        let app_data_dir = locked.app_data_dir.clone();
        let view_instance_id = self.view_counter.fetch_add(1, Ordering::SeqCst);
        drop(locked);
        let _ = self.sync_singbox_runtime(app).await;
        return self
          .open_desktop_session(app, account, app_data_dir, next_seq, view_instance_id, false)
          .await;
      }
      Self::apply_desktop_layout_locked(app, &locked);
    }
    #[cfg(not(desktop))]
    let _ = (&key, app);

    locked.notice = Some(notice_text);
    Ok(Self::snapshot_from_locked(&locked))
  }

  pub async fn delete_proxy_pool(
    &self,
    app: &AppHandle,
    pool_id: &str,
  ) -> Result<ManagerSnapshot, String> {
    let snap = {
      let mut locked = self.inner.lock().await;
      locked.store.proxy_pools.retain(|p| p.id != pool_id);
      if locked.store.settings.relay_proxy.pool_id.as_deref() == Some(pool_id) {
        locked.store.settings.relay_proxy.pool_id = None;
        locked.store.settings.relay_proxy.node_id = None;
        if locked
          .store
          .settings
          .relay_proxy
          .manual_url
          .as_deref()
          .is_none_or(|s| s.trim().is_empty())
        {
          locked.store.settings.relay_proxy.enabled = false;
        }
      }
      let mut affected_keys = Vec::new();
      for acc in &mut locked.store.accounts {
        if acc.proxy_pool_id.as_deref() == Some(pool_id) {
          acc.proxy_pool_id = None;
          acc.proxy_pool_node_id = None;
          affected_keys.push(AccountKey {
            provider_id: acc.provider_id.clone(),
            uuid: acc.uuid.clone(),
          });
        }
      }
      locked.persist_metadata()?;
      self.mark_store_dirty();
      #[cfg(desktop)]
      for key in affected_keys {
        locked.prewarm_failed.remove(&key);
        if let Some(entry) = locked.warm_pool.remove(&key) {
          Self::close_warm_entry(app, entry);
        }
      }
      #[cfg(not(desktop))]
      let _ = app;
      Self::snapshot_from_locked(&locked)
    };

    let _ = self.sync_singbox_runtime(app).await;
    Ok(snap)
  }

  pub async fn update_relay_proxy_settings(
    &self,
    app: &AppHandle,
    enabled: bool,
    pool_id: Option<&str>,
    node_id: Option<&str>,
    manual_url: Option<&str>,
    bypass_tun: Option<bool>,
    enable_ipv6: Option<bool>,
  ) -> Result<ManagerSnapshot, String> {
    let clean_pool_id = pool_id
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .map(ToString::to_string);
    let clean_node_id = if clean_pool_id.is_some() {
      node_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
    } else {
      None
    };
    let clean_manual_url = if let Some(raw) = manual_url.map(str::trim).filter(|s| !s.is_empty()) {
      let parsed = platform::parse_account_proxy(raw)?
        .ok_or_else(|| "前置线路代理地址无效".to_string())?;
      Some(platform::format_account_proxy(&parsed))
    } else {
      None
    };

    if enabled && clean_pool_id.is_none() && clean_manual_url.is_none() {
      return Err("启用前置线路中转时，请选择代理池节点或填写有效代理地址".to_string());
    }

    let snap = {
      let mut locked = self.inner.lock().await;
      if let Some(ref pid) = clean_pool_id {
        if !locked.store.proxy_pools.iter().any(|p| &p.id == pid) {
          return Err("所选前置代理池不存在".to_string());
        }
      }
      let next_bypass = bypass_tun.unwrap_or(locked.store.settings.relay_proxy.bypass_tun);
      let next_ipv6 = enable_ipv6.unwrap_or(locked.store.settings.relay_proxy.enable_ipv6);
      let next_cfg = crate::storage::RelayProxyConfig {
        enabled,
        pool_id: clean_pool_id,
        node_id: clean_node_id,
        manual_url: clean_manual_url,
        bypass_tun: next_bypass,
        enable_ipv6: next_ipv6,
      };
      if enabled
        && crate::singbox_sidecar::resolve_relay_outbound(&next_cfg, &locked.store.proxy_pools)
          .is_none()
      {
        return Err("所选前置线路节点无效或当前代理池暂无可用节点".to_string());
      }
      let prev = locked.store.settings.relay_proxy.clone();
      locked.store.settings.relay_proxy = next_cfg;
      if let Err(err) = locked.persist_metadata() {
        locked.store.settings.relay_proxy = prev;
        return Err(err);
      }
      self.mark_store_dirty();
      #[cfg(desktop)]
      {
        let affected_keys: Vec<AccountKey> = locked
          .store
          .accounts
          .iter()
          .filter(|a| a.proxy_via_relay)
          .map(|a| AccountKey {
            provider_id: a.provider_id.clone(),
            uuid: a.uuid.clone(),
          })
          .collect();
        for key in affected_keys {
          locked.prewarm_failed.remove(&key);
          if let Some(entry) = locked.warm_pool.remove(&key) {
            Self::close_warm_entry(app, entry);
          }
        }
      }
      locked.notice = Some(if enabled {
        "已保存并启用全局前置线路中转代理".to_string()
      } else {
        "已关闭全局前置线路中转代理".to_string()
      });
      Self::snapshot_from_locked(&locked)
    };

    self.sync_singbox_runtime(app).await?;
    self.emit_snapshot(app, &snap);
    Ok(snap)
  }

  pub async fn test_proxy_pool(
    &self,
    app: &AppHandle,
    raw_provider: &str,
    raw_proxies: &[String],
    subscription_nodes: Option<Vec<SubscriptionNode>>,
    bypass_tun: bool,
    enable_ipv6: Option<bool>,
  ) -> Result<Vec<ProxyPoolNodeTestResult>, String> {
    crate::observability::record_feature("proxy_pool.test");
    let has_nonempty_manual = raw_proxies
      .iter()
      .any(|l| !l.trim().is_empty() && !l.trim().starts_with('#'));
    let sub_nodes = subscription_nodes.unwrap_or_default();
    let has_active_sub = sub_nodes.iter().any(|n| n.enabled);
    if !has_nonempty_manual && !has_active_sub {
      return Err("请至少输入一条有效代理地址或勾选至少 1 个订阅节点".to_string());
    }
    let effective_ipv6 = if let Some(v) = enable_ipv6 {
      v
    } else {
      self.inner.lock().await.store.settings.relay_proxy.enable_ipv6
    };
    #[cfg(mobile)]
    crate::singbox_sidecar::validate_subscription_nodes(&sub_nodes, effective_ipv6).await?;
    let proxies = if has_nonempty_manual {
      Self::expand_proxy_pool_entries(raw_proxies)?
    } else {
      Vec::new()
    };
    let provider_id =
      ProviderId::parse(raw_provider).ok_or_else(|| "无效的服务标识".to_string())?;
    let pid_str = provider_id.as_str().to_string();
    let probe_entry_url: String = resolve_provider(&provider_id)
      .map(|spec| spec.info.entry_url.to_string())
      .unwrap_or_else(|| "https://www.gstatic.com/generate_204".to_string());
    // V1.1.10：出口地区 / 时区探针 —— 成功节点补上 exitIp / exitLocation / timezone，界面展示 JP/US/SG 等地区并联动时区/语言。
    async fn probe_exit_geo(proxy: &str) -> (Option<String>, Option<String>, Option<String>) {
      match tokio::time::timeout(std::time::Duration::from_secs(6), platform::probe_proxy_exit_ip(proxy)).await {
        Ok(Some((ip, loc, tz))) => (Some(ip), loc, tz),
        _ => (None, None, None),
      }
    }
    fn append_geo_msg(msg: &str, exit_ip: &Option<String>, exit_location: &Option<String>, tz: &Option<String>) -> String {
      let mut out = msg.to_string();
      if let Some(loc) = exit_location.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        out.push_str(&format!(" · 出口 {loc}"));
      }
      if let Some(ip) = exit_ip.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        out.push_str(&format!(" ({ip})"));
      }
      if let Some(tz) = tz.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        out.push_str(&format!(" · 时区 {tz}"));
      }
      out
    }
    // v25.2：手动节点同样并发 8、单节点 6s 截止，避免个别死节点卡住整批
    let sem = Arc::new(tokio::sync::Semaphore::new(8));
    let mut tasks = Vec::with_capacity(proxies.len());
    for proxy in proxies {
      let resolved = platform::resolve_proxy_url_template(&proxy, &pid_str, "probe000", Some("probe"));
      let permit_sem = Arc::clone(&sem);
      tasks.push(tokio::spawn(async move {
        let _permit = permit_sem.acquire_owned().await;
        let probe_res = match tokio::time::timeout(
          std::time::Duration::from_secs(8),
          platform::test_proxy_node_latency(&resolved),
        )
        .await
        {
          Ok(inner) => inner,
          Err(_) => Err("测速超时".to_string()),
        };
        match probe_res {
          Ok(res) => {
            let (exit_ip, exit_location, timezone) = if res.ok {
              probe_exit_geo(&resolved).await
            } else {
              (None, None, None)
            };
            let message = if res.ok {
              append_geo_msg(&res.message, &exit_ip, &exit_location, &timezone)
            } else {
              res.message
            };
            ProxyPoolNodeTestResult {
              node_id: None,
              proxy,
              ok: res.ok,
              latency_ms: res.latency_ms,
              message,
              exit_ip,
              exit_location,
              timezone,
            }
          }
          Err(err) => ProxyPoolNodeTestResult {
            node_id: None,
            proxy,
            ok: false,
            latency_ms: 0,
            message: err,
            exit_ip: None,
            exit_location: None,
            timezone: None,
          },
        }
      }));
    }
    let mut results = Vec::with_capacity(tasks.len());
    for task in tasks {
      if let Ok(item) = task.await {
        results.push(item);
      }
    }

    if has_active_sub {
      let sub_res = crate::singbox_sidecar::test_subscription_nodes_temp(
        app,
        &sub_nodes,
        bypass_tun,
        effective_ipv6,
      )
      .await?;
      // V1.1.10：对测速成功的订阅节点补探出口地区 / 时区（复用单节点探针，最多 6 路并行，避免拖慢整批）。
      let node_map: HashMap<String, SubscriptionNode> = sub_nodes.iter().map(|n| (n.id.clone(), n.clone())).collect();
      let geo_sem = Arc::new(tokio::sync::Semaphore::new(6));
      let mut geo_tasks = Vec::new();
      for (node_id, _label, outcome) in &sub_res {
        if outcome.is_err() {
          continue;
        }
        let Some(node) = node_map.get(node_id).cloned() else { continue };
        let permit_sem = Arc::clone(&geo_sem);
        let app_c = app.clone();
        let entry = probe_entry_url.clone();
        let tag = format!("节点({})", node.name);
        let nid = node_id.clone();
        geo_tasks.push(tokio::spawn(async move {
          let _permit = permit_sem.acquire_owned().await;
          let geo = match tokio::time::timeout(
            std::time::Duration::from_secs(9),
            crate::singbox_sidecar::probe_subscription_node_temp(&app_c, &node, &entry, bypass_tun, effective_ipv6, &tag),
          )
          .await
          {
            Ok(Ok(pr)) => Some((pr.exit_ip, pr.exit_location, pr.timezone)),
            _ => None,
          };
          (nid, geo)
        }));
      }
      let mut geo_map: HashMap<String, (Option<String>, Option<String>, Option<String>)> = HashMap::new();
      for t in geo_tasks {
        if let Ok((nid, Some(g))) = t.await {
          geo_map.insert(nid, g);
        }
      }
      for (node_id, label, outcome) in sub_res {
        match outcome {
          Ok((ms, msg)) => {
            let (exit_ip, exit_location, timezone) = geo_map.remove(&node_id).unwrap_or((None, None, None));
            let message = append_geo_msg(&msg, &exit_ip, &exit_location, &timezone);
            results.push(ProxyPoolNodeTestResult {
              node_id: Some(node_id),
              proxy: label,
              ok: true,
              latency_ms: ms,
              message,
              exit_ip,
              exit_location,
              timezone,
            });
          }
          Err(err) => results.push(ProxyPoolNodeTestResult {
            node_id: Some(node_id),
            proxy: label,
            ok: false,
            latency_ms: 0,
            message: err,
            exit_ip: None,
            exit_location: None,
            timezone: None,
          }),
        }
      }
    }
    Ok(results)
  }

  pub async fn check_accounts_proxy_health(
    &self,
    raw_provider: &str,
  ) -> Result<Vec<AccountProxyHealthResult>, String> {
    let provider_id =
      ProviderId::parse(raw_provider).ok_or_else(|| "无效的服务标识".to_string())?;
    let spec = resolve_provider(&provider_id)
      .ok_or_else(|| "未找到对应的服务配置".to_string())?;
    let entry_url = spec.info.entry_url;

    let (accounts, pools, relay_enabled) = {
      let locked = self.inner.lock().await;
      let accs = locked
        .store
        .accounts
        .iter()
        .filter(|a| a.provider_id == provider_id)
        .cloned()
        .collect::<Vec<_>>();
      (
        accs,
        locked.store.proxy_pools.clone(),
        locked.store.settings.relay_proxy.enabled,
      )
    };

    let mut unique_proxies = HashSet::new();
    for acc in &accounts {
      if let Some(pid) = acc.proxy_pool_id.as_deref() {
        if let Some(pool) = pools.iter().find(|p| p.id == pid) {
          for p in &pool.proxies {
            unique_proxies.insert(platform::resolve_proxy_url_template_with_session(
              p,
              acc.provider_id.as_str(),
              &acc.uuid,
              Some(&acc.alias),
              acc.proxy_session_nonce.as_deref(),
              true,
            ));
          }
          for u in crate::singbox_sidecar::get_pool_local_proxies(&pool.id) {
            unique_proxies.insert(u.to_string());
          }
          continue;
        }
      }
      if acc.proxy_pool_id.is_none() && acc.proxy_via_relay && relay_enabled {
        if let Some(chained) = crate::singbox_sidecar::get_chained_account_proxy(&acc.uuid) {
          unique_proxies.insert(chained.to_string());
          continue;
        }
      }
      if let Some(p) = acc.proxy_url.as_deref() {
        unique_proxies.insert(platform::resolve_proxy_url_template_with_session(
          p,
          acc.provider_id.as_str(),
          &acc.uuid,
          Some(&acc.alias),
          acc.proxy_session_nonce.as_deref(),
          true,
        ));
      }
    }

    let mut tasks = Vec::with_capacity(unique_proxies.len());
    #[cfg(mobile)]
    let health_limit = Arc::new(tokio::sync::Semaphore::new(8));
    for proxy in unique_proxies {
      let target = entry_url.clone();
      #[cfg(mobile)]
      let health_limit = Arc::clone(&health_limit);
      tasks.push(tokio::spawn(async move {
        #[cfg(mobile)]
        let _permit = health_limit.acquire_owned().await;
        let (test_res, exit_info) = tokio::join!(
          platform::test_account_proxy(&target, &proxy),
          platform::probe_proxy_exit_ip(&proxy)
        );
        let res = match test_res {
          Ok(r) => (r.ok, Some(r.latency_ms), r.message),
          Err(e) => (false, None, e),
        };
        let exit_ip = exit_info.map(|(ip, _, _)| ip);
        (proxy, (res.0, res.1, res.2, exit_ip))
      }));
    }

    let mut result_map: HashMap<String, (bool, Option<u64>, String, Option<String>)> = HashMap::new();
    for task in tasks {
      if let Ok((proxy, res)) = task.await {
        result_map.insert(proxy, res);
      }
    }

    let mut out = Vec::with_capacity(accounts.len());
    for acc in accounts {
      if let Some(pid) = acc.proxy_pool_id.as_deref() {
        if let Some(pool) = pools.iter().find(|p| p.id == pid) {
          let sb_nodes = crate::singbox_sidecar::get_pool_local_nodes(&pool.id);
          if let Some(node_id) = acc
            .proxy_pool_node_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
          {
            let (matched_name, proxy_key) = if let Some(manual_raw) = node_id.strip_prefix("manual:") {
              if pool.proxies.iter().any(|p| p == manual_raw) {
                let resolved = platform::resolve_proxy_url_template_with_session(
                  manual_raw,
                  acc.provider_id.as_str(),
                  &acc.uuid,
                  Some(&acc.alias),
                  acc.proxy_session_nonce.as_deref(),
                  true,
                );
                (Some(manual_raw.to_string()), Some(resolved))
              } else {
                (None, None)
              }
            } else {
              let node = sb_nodes.iter().find(|n| n.node_id == node_id);
              (
                node.map(|n| n.name.clone()),
                node.map(|n| n.url.to_string()),
              )
            };
            let (ok, latency_ms, message, exit_ip) = proxy_key
              .as_deref()
              .and_then(|k| result_map.get(k))
              .cloned()
              .unwrap_or((false, None, "绑定的代理池或指定节点不可用".to_string(), None));
            out.push(AccountProxyHealthResult {
              provider_id: acc.provider_id,
              uuid: acc.uuid,
              configured: true,
              ok,
              latency_ms,
              message,
              route_label: matched_name.map(|name| format!("{} · {} (固定)", pool.name, name)),
              exit_ip,
            });
            continue;
          }
          let mut best_ms: Option<u64> = None;
          let mut ok_count = 0usize;
          let mut total_nodes = pool.proxies.len();
          let mut first_err = None;
          let mut pool_exit_ip: Option<String> = None;
          for p in &pool.proxies {
            let resolved_p = platform::resolve_proxy_url_template_with_session(
              p,
              acc.provider_id.as_str(),
              &acc.uuid,
              Some(&acc.alias),
              acc.proxy_session_nonce.as_deref(),
              true,
            );
            if let Some((ok, ms, msg, exit_ip)) = result_map.get(&resolved_p) {
              if *ok {
                ok_count += 1;
                if pool_exit_ip.is_none() {
                  pool_exit_ip = exit_ip.clone();
                }
                if let Some(m) = ms {
                  best_ms = Some(best_ms.map_or(*m, |prev| prev.min(*m)));
                }
              } else if first_err.is_none() {
                first_err = Some(msg.clone());
              }
            }
          }
          let mut ordered_names: Vec<String> =
            Vec::with_capacity(pool.proxies.len() + sb_nodes.len());
          let mut ordered_ids: Vec<String> =
            Vec::with_capacity(pool.proxies.len() + sb_nodes.len());
          for p in &pool.proxies {
            ordered_ids.push(format!("manual:{p}"));
            ordered_names.push(p.clone());
          }
          for n in &sb_nodes {
            ordered_ids.push(n.node_id.clone());
            ordered_names.push(n.name.clone());
            if let Some((ok, ms, msg, exit_ip)) = result_map.get(n.url.as_str()) {
              if *ok {
                ok_count += 1;
                if pool_exit_ip.is_none() {
                  pool_exit_ip = exit_ip.clone();
                }
                if let Some(m) = ms {
                  best_ms = Some(best_ms.map_or(*m, |prev| prev.min(*m)));
                }
              } else if first_err.is_none() {
                first_err = Some(msg.clone());
              }
            }
          }
          total_nodes += sb_nodes.len();
          let route_label = if ordered_names.is_empty() {
            None
          } else {
            let clean_pref = acc
              .proxy_pool_node_id
              .as_deref()
              .map(str::trim)
              .filter(|s| !s.is_empty());
            let (idx, pinned) = match clean_pref.and_then(|pref| {
              ordered_ids.iter().position(|id| id == pref)
            }) {
              Some(i) => (i, true),
              None => (
                crate::proxy_bridge::hash_pool_node_index(&acc.uuid, ordered_names.len()),
                false,
              ),
            };
            Some(format!(
              "{} · {} ({})",
              pool.name,
              ordered_names[idx],
              if pinned { "固定" } else { "自动" }
            ))
          };
          let ok = ok_count > 0;
          let route_prefix = route_label
            .as_ref()
            .map(|r| format!("[{r}] "))
            .unwrap_or_default();
          let message = if ok {
            format!(
              "{route_prefix}代理池「{}」可用 ({}/{} 节点 · {}ms)",
              pool.name,
              ok_count,
              total_nodes,
              best_ms.unwrap_or(0)
            )
          } else {
            format!(
              "{route_prefix}代理池「{}」全部节点不可用：{}",
              pool.name,
              first_err.unwrap_or_else(|| "连接失败".to_string())
            )
          };
          out.push(AccountProxyHealthResult {
            provider_id: acc.provider_id,
            uuid: acc.uuid,
            configured: true,
            ok,
            latency_ms: best_ms,
            message,
            route_label,
            exit_ip: pool_exit_ip,
          });
          continue;
        }
      }
      if acc.proxy_pool_id.is_none() && acc.proxy_via_relay && relay_enabled {
        if let Some(chained) = crate::singbox_sidecar::get_chained_account_proxy(&acc.uuid) {
          let (ok, latency_ms, message, exit_ip) = result_map
            .get(chained.as_str())
            .cloned()
            .unwrap_or((false, None, "中转链式代理未检测到状态".to_string(), None));
          out.push(AccountProxyHealthResult {
            provider_id: acc.provider_id,
            uuid: acc.uuid,
            configured: true,
            ok,
            latency_ms,
            message,
            route_label: Some("中转 → 落地代理".to_string()),
            exit_ip,
          });
          continue;
        }
      }
      if let Some(raw_proxy) = acc.proxy_url.as_deref() {
        let resolved_single = platform::resolve_proxy_url_template_with_session(
          raw_proxy,
          acc.provider_id.as_str(),
          &acc.uuid,
          Some(&acc.alias),
          acc.proxy_session_nonce.as_deref(),
          true,
        );
        let (ok, latency_ms, message, exit_ip) = result_map
          .get(&resolved_single)
          .cloned()
          .unwrap_or((false, None, "未检测到代理状态".to_string(), None));
        out.push(AccountProxyHealthResult {
          provider_id: acc.provider_id,
          uuid: acc.uuid,
          configured: true,
          ok,
          latency_ms,
          message,
          route_label: None,
          exit_ip,
        });
      } else {
        out.push(AccountProxyHealthResult {
          provider_id: acc.provider_id,
          uuid: acc.uuid,
          configured: false,
          ok: true,
          latency_ms: None,
          message: "未配置独立代理（使用系统网络）".to_string(),
          route_label: None,
          exit_ip: None,
        });
      }
    }
    Ok(out)
  }

  pub async fn copy_account_cookie(
    &self,
    app: &AppHandle,
    raw_provider: &str,
    raw_uuid: &str,
  ) -> Result<(), String> {
    let provider_id = ProviderId::parse(raw_provider).ok_or_else(|| "无效的服务标识".to_string())?;
    let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
    let key = AccountKey {
      provider_id: provider_id.clone(),
      uuid,
    };
    let locked = self.inner.lock().await;
    if !locked.conflicts.is_empty() {
      return Err("存在 UUID 归属冲突，请先完成归属裁决".to_string());
    }
    if locked.store.pending_cleanup.contains(&key)
      || !locked.store.accounts.iter().any(|account| {
        account.provider_id == key.provider_id && account.uuid == key.uuid
      })
    {
      return Err("账号归属核对失败，未找到可用的账号".to_string());
    }
    let spec = resolve_provider(&provider_id)
      .ok_or_else(|| "未找到对应的服务配置".to_string())?;
    if !spec.info.enabled {
      return Err("该服务尚未开放应用内嵌".to_string());
    }
    let url = Url::parse(&spec.info.entry_url).map_err(|_| "服务入口地址无效".to_string())?;

    #[cfg(target_os = "macos")]
    {
      drop(locked);
      let uuid = Uuid::parse_str(&key.uuid).map_err(|_| "账号资料标识无效".to_string())?;
      let specs =
        platform::read_macos_cookie_specs_for_hosts(app, uuid, spec.cookie_hosts()).await?;
      if specs.is_empty() {
        return Err("该账号暂无可复制的 Cookie，请先登录".to_string());
      }
      if let Ok((_, summary)) = platform::read_macos_cookies_for_url(app, uuid, url).await {
        self.apply_cookie_expiry_summary(app, &key, summary).await;
      }
      let json = platform::format_exported_cookies_json(&specs, (now_ms() / 1000) as i64);
      platform::write_cookie_clipboard(app, json).await
    }
    #[cfg(windows)]
    {
      let allowed_hosts = spec.cookie_hosts();
      let profile_dir = locked.app_data_dir.join("profiles").join(&key.uuid);
      drop(locked);
      // v24：优先直接从该账号的 148 指纹内核实时读取最新 Cookie（带 CDP 用 Network.getAllCookies；
      // 零 CDP 用完整磁盘解密快照），不再依赖先点左边会话/刷新同步到 WebView2 缓存。
      let live_specs =
        crate::fp_browser::live_cookie_specs(&profile_dir, &key.uuid, provider_id.as_str()).await;
      let (specs, used_live) = match live_specs {
        Some(s) if !s.is_empty() => (s, true),
        _ => (
          self
            .read_windows_cookie_specs_for_hosts(app, &key, allowed_hosts)
            .await?,
          false,
        ),
      };
      if specs.is_empty() {
        return Err("该账号暂无可复制的 Cookie，请先登录".to_string());
      }
      if !used_live {
        if let Ok((_, summary)) = self.read_windows_cookies_for_url(app, &key, url).await {
          self.apply_cookie_expiry_summary(app, &key, summary).await;
        }
      }
      let json = platform::format_exported_cookies_json(&specs, (now_ms() / 1000) as i64);
      platform::write_cookie_clipboard(app, json).await
    }
    #[cfg(mobile)]
    {
      drop(locked);
      let urls = Self::collect_provider_cookie_urls(&spec)
        .into_iter()
        .map(|u| u.to_string())
        .collect::<Vec<_>>();
      let mobile_specs = platform::mobile::export_profile_cookies(
        app,
        &key.uuid,
        spec.cookie_hosts(),
        urls,
      )
      .await?;
      if mobile_specs.is_empty() {
        return Err("该账号暂无可复制的 Cookie，请先登录".to_string());
      }
      let specs: Vec<platform::ImportedCookieSpec> = mobile_specs
        .into_iter()
        .map(|c| platform::ImportedCookieSpec {
          name: c.name,
          value: c.value,
          domain: c.domain,
          path: c.path,
          secure: c.secure,
          http_only: c.http_only,
          same_site: c.same_site,
          max_age_secs: c.max_age_secs,
        })
        .collect();
      let json = platform::format_exported_cookies_json(&specs, (now_ms() / 1000) as i64);
      platform::mobile::copy_profile_cookie(app, &key.uuid, url.as_str(), Some(json)).await
    }
    #[cfg(not(any(target_os = "macos", windows, mobile)))]
    {
      drop(locked);
      let _ = (app, url);
      Err("当前平台不支持复制 Cookie".to_string())
    }
  }

  pub(super) fn invalidate_windows_protocol_cookie_cache(&self, key: &AccountKey) {
    if let Ok(mut cache) = self.windows_protocol_cookie_cache.lock() {
      cache.remove(key);
    }
  }

  #[cfg(windows)]
  pub(super) async fn read_windows_webview_cookies(
    webview: tauri::Webview,
    url: Url,
  ) -> Result<(String, platform::CookieExpirySummary), String> {
    let task = tauri::async_runtime::spawn_blocking(move || {
      let current_ms = now_ms();
      let cookies = webview
        .cookies_for_url(url)
        .map_err(|_| "读取账号 Cookie 失败".to_string())?;
      let mut pairs = Vec::with_capacity(cookies.len());
      let mut metas = Vec::with_capacity(cookies.len());
      for cookie in &cookies {
        let (session_only, expires_at_ms) = match cookie.expires_datetime() {
          None => (true, None),
          Some(dt) => match platform::unix_secs_i64_to_ms(dt.unix_timestamp()) {
            Some(exp) if exp > current_ms => (false, Some(exp)),
            _ => continue,
          },
        };
        let name = cookie.name().to_string();
        metas.push(platform::CookieMeta {
          name: name.clone(),
          http_only: cookie.http_only().unwrap_or(false),
          session_only,
          expires_at_ms,
        });
        pairs.push(format!("{}={}", cookie.name(), cookie.value()));
      }
      let header = pairs.join("; ");
      let summary = platform::summarize_cookie_expiry(&metas, current_ms);
      Ok((header, summary))
    });
    tokio::time::timeout(std::time::Duration::from_secs(12), task)
      .await
      .map_err(|_| "读取账号 Cookie 超时".to_string())?
      .map_err(|_| "读取账号 Cookie 中断".to_string())?
  }

  #[cfg(windows)]
  pub(super) async fn resolve_or_create_windows_cookie_webview(
    &self,
    app: &AppHandle,
    key: &AccountKey,
    label_prefix: &str,
  ) -> Result<Option<(PathBuf, Uuid, tauri::Webview, Option<tokio::sync::OwnedSemaphorePermit>)>, String> {
    let uuid = Uuid::parse_str(&key.uuid).map_err(|_| "账号资料标识无效".to_string())?;
    let (profile_dir, existing, proxy) = {
      let locked = self.inner.lock().await;
      let p_dir = locked.app_data_dir.join("profiles").join(&key.uuid);
      let existing_wv = locked
        .warm_pool
        .get(key)
        .and_then(|entry| app.get_webview(&entry.webview_label));
      let proxy_opt = if existing_wv.is_some() {
        None
      } else {
        let account = locked
          .store
          .accounts
          .iter()
          .find(|account| account.provider_id == key.provider_id && account.uuid == key.uuid)
          .ok_or_else(|| "未找到可用的账号".to_string())?;
        Self::resolve_account_effective_proxy(&locked.store, account)?
      };
      (p_dir, existing_wv, proxy_opt)
    };

    if let Some(webview) = existing {
      return Ok(Some((profile_dir, uuid, webview, None)));
    }
    if !profile_dir.is_dir() {
      return Ok(None);
    }

    let permit = Arc::clone(&self.windows_cookie_read_semaphore)
      .acquire_owned()
      .await
      .map_err(|_| "Cookie 读取队列不可用".to_string())?;
    {
      let locked = self.inner.lock().await;
      if let Some(webview) = locked
        .warm_pool
        .get(key)
        .and_then(|entry| app.get_webview(&entry.webview_label))
      {
        return Ok(Some((profile_dir, uuid, webview, None)));
      }
    }

    let window = app.get_window("main").ok_or_else(|| "主窗口不存在".to_string())?;
    let (position, size) = Self::initial_hidden_child_rect(&window);
    let instance_id = self.view_counter.fetch_add(1, Ordering::SeqCst);
    let webview = platform::create_windows_account_webview(&window, &profile_dir, position, size, || {
      let builder = tauri::webview::WebviewBuilder::new(
        format!("{label_prefix}-{instance_id}"),
        tauri::WebviewUrl::External("about:blank".parse().expect("valid blank url")),
      )
      .data_directory(profile_dir.clone())
      .on_navigation(|url| url.as_str() == "about:blank")
      .focused(false);
      platform::with_windows_account_proxy(builder, proxy.as_ref(), &app.config().identifier)
    }).await?;
    let _ = webview.hide();
    Ok(Some((profile_dir, uuid, webview, Some(permit))))
  }

  #[cfg(windows)]
  pub(super) async fn read_windows_cookies_for_url(
    &self,
    app: &AppHandle,
    key: &AccountKey,
    url: Url,
  ) -> Result<(String, platform::CookieExpirySummary), String> {
    let Some((profile_dir, uuid, webview, permit)) = self
      .resolve_or_create_windows_cookie_webview(app, key, "cookie")
      .await?
    else {
      return Err("该账号暂无可复制的 Cookie，请先登录".to_string());
    };

    let result = async {
      platform::verify_desktop_profile_binding(&webview, uuid, &profile_dir).await?;
      Self::read_windows_webview_cookies(webview.clone(), url).await
    }
    .await;
    if permit.is_some() {
      let _ = webview.close();
    }
    drop(permit);
    result
  }

  #[cfg(windows)]
  pub(super) async fn read_windows_cookie_specs_for_hosts(
    &self,
    app: &AppHandle,
    key: &AccountKey,
    allowed_hosts: Vec<String>,
  ) -> Result<Vec<platform::ImportedCookieSpec>, String> {
    // v29（问题 #2）：指纹内核启用后，后台 Cookie 同步不再回写共享 WebView2；
    // 此处优先从 fp-chromium 实时读取该账号最新 Cookie（带 CDP 走 CDP，零 CDP 读磁盘解密），
    // 按 allowed_hosts 过滤返回，保证 Cue / 小豆等仍读请求头的协议账号能拿到最新登录态。
    // （账号网页窗口正钉在舞台上显示时不走 CDP，避免接触可见窗口的 Turnstile。）
    let profile_dir_hint = {
      let locked = self.inner.lock().await;
      locked.app_data_dir.join("profiles").join(&key.uuid)
    };
    if crate::fp_browser::resolve_chrome(&profile_dir_hint).is_some()
      && !(crate::fp_browser::is_running(&key.uuid)
        && crate::fp_browser::is_account_pinned_on_stage(&key.uuid))
    {
      if let Some(specs) = crate::fp_browser::live_cookie_specs(
        &profile_dir_hint,
        &key.uuid,
        key.provider_id.as_str(),
      )
      .await
      {
        let filtered: Vec<platform::ImportedCookieSpec> = specs
          .into_iter()
          .filter(|c| {
            let host = c.domain.trim().trim_start_matches('.').to_ascii_lowercase();
            !host.is_empty()
              && (allowed_hosts.is_empty()
                || allowed_hosts
                  .iter()
                  .any(|allowed| crate::providers::host_matches(&host, allowed)))
          })
          .collect();
        if !filtered.is_empty() {
          return Ok(filtered);
        }
      }
    }
    let Some((profile_dir, uuid, webview, permit)) = self
      .resolve_or_create_windows_cookie_webview(app, key, "sync-cookie")
      .await?
    else {
      return Ok(Vec::new());
    };

    let result = async {
      platform::verify_desktop_profile_binding(&webview, uuid, &profile_dir).await?;
      platform::read_windows_cookie_specs(&webview, allowed_hosts).await
    }
    .await;

    if permit.is_some() {
      let _ = webview.close();
    }
    drop(permit);
    result
  }

  pub(super) async fn write_imported_cookies_to_store(
    &self,
    app: &AppHandle,
    key: &AccountKey,
    url: &Url,
    proxy_raw: &str,
    profile_dir: &Path,
    specs: &[platform::ImportedCookieSpec],
    clear_hosts: &[String],
  ) -> Result<Option<platform::CookieExpirySummary>, String> {
    #[cfg(target_os = "macos")]
    {
      let _ = (url, proxy_raw, profile_dir);
      let parsed_uuid = Uuid::parse_str(&key.uuid).map_err(|_| "账号资料标识无效".to_string())?;
      platform::write_macos_cookies_to_store(app, parsed_uuid, specs, clear_hosts).await?;
      let seeded_header = specs
        .iter()
        .filter(|c| !c.name.trim().is_empty())
        .map(|c| format!("{}={}", c.name.trim(), c.value))
        .collect::<Vec<_>>()
        .join("; ");
      if let Ok(mut cache) = self.windows_protocol_cookie_cache.lock() {
        let cache_key = base_account_key(key);
        if seeded_header.is_empty() {
          cache.remove(&cache_key);
        } else {
          cache.insert(cache_key, (seeded_header, now_ms()));
        }
      }
      return Ok(None);
    }

    #[cfg(all(desktop, not(target_os = "macos")))]
    {
      let _ = url;
      let parsed_uuid = Uuid::parse_str(&key.uuid).map_err(|_| "账号资料标识无效".to_string())?;
      // v29（问题 #1）：指纹内核启用时，同时把显式导入的 Cookie 放进按 uuid 的待注入队列，
      // 让该账号的 fp-chromium 启动/刷新时经 cdp_bootstrap 只注入这批属于自己的 Cookie
      // （不再从共享 WebView2 读回）；WebView2 存储照旧写入，保证 Cue / 小豆等仍读 WebView2 的
      // 协议请求头与云备份得到保持。
      #[cfg(windows)]
      {
        if crate::fp_browser::resolve_chrome(profile_dir).is_some() {
          crate::fp_browser::set_pending_imported_cookies(&key.uuid, specs);
        }
      }
      #[cfg(not(windows))]
      let tauri_cookies = specs
        .iter()
        .map(platform::imported_cookie_to_tauri)
        .collect::<Result<Vec<_>, _>>()?;

      let existing_wv = {
        let locked = self.inner.lock().await;
        locked
          .warm_pool
          .get(key)
          .and_then(|entry| app.get_webview(&entry.webview_label))
      };

      let (wv, created_temp) = match existing_wv {
        Some(wv) => (wv, false),
        None => {
          let proxy = platform::parse_account_proxy(proxy_raw)?;
          let window = app.get_window("main").ok_or_else(|| "主窗口不存在".to_string())?;
          let instance_id = self.view_counter.fetch_add(1, Ordering::SeqCst);
          let build = || tauri::webview::WebviewBuilder::new(
            format!("cookie-import-{instance_id}"),
            tauri::WebviewUrl::External("about:blank".parse().expect("valid blank url")),
          )
          .on_navigation(|nav_url| nav_url.as_str() == "about:blank")
          .focused(false)
          .data_directory(profile_dir.to_path_buf());
          let (position, size) = Self::initial_hidden_child_rect(&window);
          #[cfg(windows)]
          let temp_wv = platform::create_windows_account_webview(&window, profile_dir, position, size, || {
            platform::with_windows_account_proxy(build(), proxy.as_ref(), &app.config().identifier)
          }).await?;
          #[cfg(not(windows))]
          let temp_wv = window
            .add_child(build(), position, size)
            .map_err(|_| "无法创建 Cookie 导入视图，请重试".to_string())?;
          let _ = temp_wv.hide();
          (temp_wv, true)
        }
      };

      let apply_res: Result<Option<platform::CookieExpirySummary>, String> = async {
        platform::verify_desktop_profile_binding(&wv, parsed_uuid, profile_dir).await?;
        #[cfg(windows)]
        platform::write_windows_cookie_specs(&wv, specs, clear_hosts).await?;
        #[cfg(not(windows))]
        {
          if !clear_hosts.is_empty() {
            if let Ok(existing_cookies) = wv.cookies() {
              for old in existing_cookies {
                if let Some(dom) = old.domain() {
                  let clean_dom = dom.trim_start_matches('.').to_ascii_lowercase();
                  let matched = clear_hosts.iter().any(|h| {
                    let ch = h.trim().trim_start_matches('.').to_ascii_lowercase();
                    !ch.is_empty() && (clean_dom == ch || clean_dom.ends_with(&format!(".{ch}")))
                  });
                  if matched {
                    let _ = wv.delete_cookie(old);
                  }
                }
              }
            }
          }
          for cookie in tauri_cookies {
            wv.set_cookie(cookie)
              .map_err(|err| format!("写入 Cookie 失败: {err}"))?;
          }
        }
        tokio::time::sleep(std::time::Duration::from_millis(350)).await;
        #[cfg(windows)]
        {
          if created_temp {
            if let Ok((_, summary)) = Self::read_windows_webview_cookies(wv.clone(), url.clone()).await
            {
              return Ok(Some(summary));
            }
          }
        }
        Ok(None)
      }
      .await;

      if created_temp {
        let _ = wv.close();
      }
      if apply_res.is_ok() {
        let seeded_header = specs
          .iter()
          .filter(|c| !c.name.trim().is_empty())
          .map(|c| format!("{}={}", c.name.trim(), c.value))
          .collect::<Vec<_>>()
          .join("; ");
        if let Ok(mut cache) = self.windows_protocol_cookie_cache.lock() {
          let cache_key = base_account_key(key);
          if seeded_header.is_empty() {
            cache.remove(&cache_key);
          } else {
            cache.insert(cache_key, (seeded_header, now_ms()));
          }
        }
      }
      apply_res
    }

    #[cfg(mobile)]
    {
      let _ = (proxy_raw, profile_dir);
      let headers = specs
        .iter()
        .map(platform::imported_cookie_to_set_cookie_header)
        .collect::<Vec<_>>();
      let mobile_specs = specs
        .iter()
        .map(|s| platform::mobile::MobileImportedCookie {
          name: s.name.clone(),
          value: s.value.clone(),
          domain: s.domain.clone(),
          path: s.path.clone(),
          secure: s.secure,
          http_only: s.http_only,
          same_site: s.same_site.clone(),
          max_age_secs: s.max_age_secs,
        })
        .collect::<Vec<_>>();
      platform::mobile::import_profile_cookies(
        app,
        &key.uuid,
        url.as_str(),
        headers,
        mobile_specs,
        clear_hosts.to_vec(),
      )
      .await?;
      let seeded_header = specs
        .iter()
        .filter(|c| !c.name.trim().is_empty())
        .map(|c| format!("{}={}", c.name.trim(), c.value))
        .collect::<Vec<_>>()
        .join("; ");
      if let Ok(mut cache) = self.windows_protocol_cookie_cache.lock() {
        let cache_key = base_account_key(key);
        if seeded_header.is_empty() {
          cache.remove(&cache_key);
        } else {
          cache.insert(cache_key, (seeded_header, now_ms()));
        }
      }
      Ok(None)
    }

    #[cfg(not(any(desktop, mobile)))]
    {
      let _ = (self, app, key, url, proxy_raw, profile_dir, specs);
      Err("当前平台不支持导入 Cookie".to_string())
    }
  }

  pub async fn import_account_cookies(
    self: &Arc<Self>,
    app: &AppHandle,
    raw_provider: &str,
    raw_uuid: &str,
    raw_cookies: &str,
  ) -> Result<ManagerSnapshot, String> {
    let provider_id = ProviderId::parse(raw_provider).ok_or_else(|| "无效的服务标识".to_string())?;
    let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
    if provider_id.is_pickle() {
      return Err(
        "Pickle 使用独立协议会话，请用登录弹窗的短信验证码或谷歌授权登录（不支持 Cookie 导入）"
          .to_string(),
      );
    }
    let key = AccountKey {
      provider_id: provider_id.clone(),
      uuid: uuid.clone(),
    };

    let (spec, url, default_host, proxy_raw, profile_dir) = {
      let locked = self.inner.lock().await;
      if !locked.conflicts.is_empty() {
        return Err("存在 UUID 归属冲突，请先完成归属裁决".to_string());
      }
      if locked.store.pending_cleanup.contains(&key) {
        return Err("该账号正在清理缓存，请稍后再试".to_string());
      }
      let account = locked
        .store
        .accounts
        .iter()
        .find(|a| a.provider_id == key.provider_id && a.uuid == key.uuid)
        .ok_or_else(|| "未找到对应的账号记录".to_string())?;
      let spec = resolve_provider(&provider_id)
        .ok_or_else(|| "未找到对应的服务配置".to_string())?;
      if !spec.info.enabled {
        return Err("该服务尚未开放应用内嵌".to_string());
      }
      let url = Url::parse(&spec.info.entry_url).map_err(|_| "服务入口地址无效".to_string())?;
      let default_host = url
        .host_str()
        .ok_or_else(|| "服务入口域名无效".to_string())?
        .to_string();
      let effective_proxy_raw = Self::resolve_account_effective_proxy(&locked.store, account)
        .ok()
        .flatten()
        .and_then(|u| crate::proxy_bridge::resolve_local_http_proxy(&u).ok().or(Some(u)))
        .map(|u| u.to_string())
        .unwrap_or_default();
      (
        spec,
        url,
        default_host,
        effective_proxy_raw,
        locked.app_data_dir.join("profiles").join(&key.uuid),
      )
    };

    let cookie_hosts = spec.cookie_hosts();
    let specs = platform::parse_imported_cookies(
      raw_cookies,
      &default_host,
      &cookie_hosts,
      (now_ms() / 1000) as i64,
    )?;
    let cookie_hint = platform::extract_identity_hint_from_cookies(&specs);

    let win_cold_summary = self
      .write_imported_cookies_to_store(
        app,
        &key,
        &url,
        &proxy_raw,
        &profile_dir,
        &specs,
        &cookie_hosts,
      )
      .await?;
    crate::observability::record_feature("account.import_cookie");
    Self::clear_translate_thread_cache_for_account(&provider_id, &uuid);
    if provider_id.is_muse() {
      crate::protocol_muse::invalidate_account_caches(&uuid);
    }
    if provider_id.is_gemini() {
      crate::protocol_gemini::clear_persisted_state(&profile_dir, &uuid);
    }
    if provider_id.is_hark() {
      self.clear_pending_hark_login(&uuid);
    }

    #[cfg(desktop)]
    {
      let (was_active, was_warm, dot_protocol_mode, xiaodou_protocol_mode) = {
        let mut locked = self.inner.lock().await;
        if provider_id.is_hark() && locked.hark_browser_waiting_uuid.as_deref() == Some(uuid.as_str()) {
          locked.hark_browser_waiting_uuid = None;
        }
        if provider_id.is_gemini() && locked.gemini_browser_waiting_uuid.as_deref() == Some(uuid.as_str()) {
          locked.gemini_browser_waiting_uuid = None;
        }
        locked.account_page_errors.remove(&key);
        locked.prewarm_failed.remove(&key);
        locked.cookie_checked_at.remove(&key);
        if let Some(hint) = cookie_hint {
          locked.cookie_identity_hints.insert(key.clone(), hint);
        }
        let mut dot_protocol_mode = false;
        let mut xiaodou_protocol_mode = false;
        if let Some(target) = locked
          .store
          .accounts
          .iter_mut()
          .find(|a| a.provider_id == key.provider_id && a.uuid == key.uuid)
        {
          dot_protocol_mode = target.provider_id.is_dot() || target.provider_id.is_gemini();
          xiaodou_protocol_mode = target.provider_id.is_xiaodou() && target.lightweight_chat;
          target.auth_state = if provider_id.is_custom() {
            AuthState::Authenticated
          } else {
            AuthState::Unknown
          };
          target.auth_updated_at_ms = now_ms();
          target.cookie_expires_at_ms = None;
          target.cookie_session_only = false;
        }
        locked.persist_or_notify(MessageWrites::Unchanged);
        self.mark_store_dirty();
        let active = locked
          .active_slot
          .as_ref()
          .is_some_and(|s| s.account_key == key);
        let warm = locked.warm_pool.contains_key(&key);
        (active, warm, dot_protocol_mode, xiaodou_protocol_mode)
      };

      if provider_id.is_cue() {
        let snap = self.refresh_cue_account_status(app, &uuid).await?;
        self.schedule_auth_cloud_push(app);
        return Ok(snap);
      }
      if xiaodou_protocol_mode || dot_protocol_mode {
        let snap = self.refresh_lightweight_account_status(app, key, true).await?;
        self.schedule_auth_cloud_push(app);
        return Ok(snap);
      }
      if provider_id.is_hark() || provider_id.is_muse() {
        // v27（问题 #2）：导入 Cookie 后立即按最新 Cookie 校验 Hark/Muse 登录态（不再停在 Unknown，
        // 首登/导入后自动出现绿点与「协议 | 网页」切换）。
        let _ = self
          .refresh_lightweight_account_status_after_sync(app, key.clone())
          .await;
      }

      if was_active || was_warm {
        let _ = self.reload_account(app, raw_provider, raw_uuid).await?;
        self.schedule_auth_cloud_push(app);
        let snap = {
          let mut locked = self.inner.lock().await;
          locked.notice = Some("已通过 Cookie 更新账号登录态并刷新页面".to_string());
          Self::snapshot_from_locked(&locked)
        };
        self.emit_snapshot(app, &snap);
        return Ok(snap);
      }

      if !provider_id.is_custom() {
        if let Some(summary) = win_cold_summary {
          self.apply_cookie_expiry_summary(app, &key, summary).await;
        } else {
          self.refresh_account_cookie_expiry(app, key.clone(), true).await;
        }
      }

      self.schedule_auth_cloud_push(app);
      let snap = {
        let mut locked = self.inner.lock().await;
        locked.notice = Some("已通过 Cookie 更新账号登录态，点击账号即可加载".to_string());
        Self::snapshot_from_locked(&locked)
      };
      self.emit_snapshot(app, &snap);
      Ok(snap)
    }

    #[cfg(mobile)]
    {
      let _ = win_cold_summary;
      if provider_id.is_cue() {
        let snap = self.refresh_cue_account_status(app, &uuid).await?;
        self.schedule_auth_cloud_push(app);
        return Ok(snap);
      }
      if provider_id.is_xiaodou() || provider_id.is_dot() {
        let snap = self.refresh_lightweight_account_status(app, key, true).await?;
        self.schedule_auth_cloud_push(app);
        return Ok(snap);
      }
      if provider_id.is_hark() || provider_id.is_muse() {
        // v27（问题 #2）：移动端同样在导入 Cookie 后立即刷新 Hark/Muse 登录态。
        let _ = self
          .refresh_lightweight_account_status_after_sync(app, key.clone())
          .await;
      }
      let snap = {
        let mut locked = self.inner.lock().await;
        locked.account_page_errors.remove(&key);
        if let Some(hint) = cookie_hint {
          locked.cookie_identity_hints.insert(key.clone(), hint);
        }
        if let Some(target) = locked
          .store
          .accounts
          .iter_mut()
          .find(|a| a.provider_id == key.provider_id && a.uuid == key.uuid)
        {
          target.auth_state = if provider_id.is_custom() {
            AuthState::Authenticated
          } else {
            AuthState::Unknown
          };
          target.auth_updated_at_ms = now_ms();
          target.cookie_expires_at_ms = None;
          target.cookie_session_only = false;
        }
        locked.persist_or_notify(MessageWrites::Unchanged);
        self.mark_store_dirty();
        locked.notice = Some("已通过 Cookie 更新账号登录态，点击账号即可进入".to_string());
        Self::snapshot_from_locked(&locked)
      };
      self.schedule_auth_cloud_push(app);
      self.emit_snapshot(app, &snap);
      Ok(snap)
    }

    #[cfg(not(any(desktop, mobile)))]
    {
      let _ = (win_cold_summary, cookie_hint);
      Err("当前平台不支持导入 Cookie".to_string())
    }
  }

  /// 将指纹浏览器（fingerprint-chromium）通过 CDP 读到的最新 Cookie 回写到该账号的
  /// 导入 Cookie 存储（Windows WebView2 隔离资料目录 + 协议 Cookie 缓存），
  /// 并刷新认证状态与通知；这样用户在指纹浏览器里完成新登录后直接点「协议聊天」即可用最新登录态。
  /// 返回 Ok(true) 表示已成功写入非空 Cookie。
  #[cfg(windows)]
  pub(crate) async fn sync_cookies_to_account(
    self: &Arc<Self>,
    app: &AppHandle,
    raw_provider: &str,
    raw_uuid: &str,
    incoming: Vec<platform::ImportedCookieSpec>,
    authoritative: bool,
  ) -> Result<bool, String> {
    let provider_id = ProviderId::parse(raw_provider).ok_or_else(|| "无效的服务标识".to_string())?;
    let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
    let key = AccountKey {
      provider_id: provider_id.clone(),
      uuid: uuid.clone(),
    };
    let spec = resolve_provider(&provider_id).ok_or_else(|| "未找到对应的服务配置".to_string())?;
    if !spec.info.enabled {
      return Err("该服务尚未开放应用内嵌".to_string());
    }
    let cookie_hosts = spec.cookie_hosts();
    let mut filtered: Vec<platform::ImportedCookieSpec> = Vec::new();
    for cookie in incoming {
      let host = cookie
        .domain
        .trim()
        .trim_start_matches('.')
        .to_ascii_lowercase();
      if cookie.name.trim().is_empty() || cookie.value.is_empty() || host.is_empty() {
        continue;
      }
      if !cookie_hosts.is_empty()
        && !cookie_hosts
          .iter()
          .any(|allowed| crate::providers::host_matches(&host, allowed))
      {
        continue;
      }
      if cookie.max_age_secs.is_some_and(|secs| secs <= 0) {
        continue;
      }
      let mut clean = cookie;
      clean.name = clean.name.trim().to_string();
      clean.domain = clean.domain.trim().to_ascii_lowercase();
      if clean.path.trim().is_empty() {
        clean.path = "/".to_string();
      }
      if let Some(max_age) = clean.max_age_secs {
        clean.max_age_secs = Some(max_age.clamp(1, 365 * 86_400));
      }
      filtered.push(clean);
    }
    if filtered.is_empty() {
      return Ok(false);
    }
    let mut dedup = std::collections::BTreeMap::new();
    for cookie in filtered {
      dedup.insert(
        (cookie.name.clone(), cookie.domain.clone(), cookie.path.clone()),
        cookie,
      );
    }
    let filtered: Vec<platform::ImportedCookieSpec> = dedup.into_values().collect();
    // v23：非权威来源（本地 SQLite 解密快照）必须含至少一个认证类 Cookie 才允许回写，
    // 且下面写入时绝不清空/删除已有 Cookie，只做合并（AddOrUpdateCookie）。
    if !authoritative
      && !filtered
        .iter()
        .any(|c| platform::is_auth_cookie_name(&c.name))
    {
      return Ok(false);
    }

    let (url, proxy_raw, profile_dir) = {
      let locked = self.inner.lock().await;
      if !locked.conflicts.is_empty() {
        return Err("存在 UUID 归属冲突，请先完成归属裁决".to_string());
      }
      if locked.store.pending_cleanup.contains(&key) {
        return Err("该账号正在清理缓存，请稍后再试".to_string());
      }
      let account = locked
        .store
        .accounts
        .iter()
        .find(|a| a.provider_id == key.provider_id && a.uuid == key.uuid)
        .ok_or_else(|| "未找到对应的账号记录".to_string())?;
      let url = Url::parse(&spec.info.entry_url).map_err(|_| "服务入口地址无效".to_string())?;
      let effective_proxy_raw = Self::resolve_account_effective_proxy(&locked.store, account)
        .ok()
        .flatten()
        .and_then(|u| crate::proxy_bridge::resolve_local_http_proxy(&u).ok().or(Some(u)))
        .map(|u| u.to_string())
        .unwrap_or_default();
      (
        url,
        effective_proxy_raw,
        locked.app_data_dir.join("profiles").join(&key.uuid),
      )
    };

    let cookie_hint = platform::extract_identity_hint_from_cookies(&filtered);
    // v23：clear_hosts 传空 → 写入只合并/覆盖同 key Cookie，严禁清空既有登录态；
    // 即使本次快照不完整或只读到噪声 Cookie，也不会把旧的有效登录 Cookie 删掉。
    // v27（问题 #2）：WebView2 回写失败（如写入校验失败）不得阻塞后续流程：
    // 记录 WARN 后仍清协议缓存、更新指纹并触发 refresh_auth_after_cookie_sync（协议侧直读 fp-chromium）。
    // v29（问题 #2）：指纹内核启用时，跳过向共享 about:blank WebView2 回写 Cookie
    // （避开跨进程卡顿与跨账号 Cookie 污染）；协议缓存失效、指纹更新与登录态刷新照常执行。
    let skip_shared_webview_write = crate::fp_browser::resolve_chrome(&profile_dir).is_some();
    let win_cold_summary = if skip_shared_webview_write {
      crate::observability::log_event(
        "INFO",
        "cookie",
        &format!(
          "指纹内核已启用：跳过向共享 WebView2 回写 Cookie（{} / {uuid}，{} 条）",
          provider_id.as_str(),
          filtered.len()
        ),
      );
      None
    } else {
      match self
        .write_imported_cookies_to_store(
          app,
          &key,
          &url,
          &proxy_raw,
          &profile_dir,
          &filtered,
          &[],
        )
        .await
      {
        Ok(summary) => summary,
        Err(err) => {
          crate::observability::log_event(
            "WARN",
            "cookie",
            &format!(
              "WebView2 Cookie 回写失败（{} / {uuid}）：{err}；已跳过回写并继续以 fp-chromium/协议缓存同步登录态",
              provider_id.as_str()
            ),
          );
          None
        }
      }
    };
    self.invalidate_windows_protocol_cookie_cache(&base_account_key(&key));
    Self::clear_translate_thread_cache_for_account(&provider_id, &uuid);
    if provider_id.is_muse() {
      crate::protocol_muse::invalidate_account_caches(&uuid);
    }
    if provider_id.is_hark() {
      self.clear_pending_hark_login(&uuid);
    }
    if let Some(summary) = win_cold_summary {
      self.apply_cookie_expiry_summary(app, &key, summary).await;
    }

    let snap = {
      let mut locked = self.inner.lock().await;
      locked.account_page_errors.remove(&key);
      locked.prewarm_failed.remove(&key);
      locked.cookie_checked_at.remove(&key);
      if let Some(hint) = cookie_hint {
        locked.cookie_identity_hints.insert(key.clone(), hint);
      }
      if let Some(target) = locked
        .store
        .accounts
        .iter_mut()
        .find(|a| a.provider_id == key.provider_id && a.uuid == key.uuid)
      {
        // v31.5（根因修复 #4/#6）：后台 Cookie 同步只做「合并/覆盖同 key Cookie」，不再把已登录账号
        // 无条件降级成 Unknown——之前每次都把 Authenticated 重置成 Unknown，导致网页在线聊天时
        // 左栏与分屏顶栏状态点反复变灰、「协议 | 网页」分段控件反复消失/重现（闪屏），
        // 并让「按分类 / 一键全转协议」因 auth_state != Authenticated 跳过这些账号而毫无效果。
        // 仅当账号尚未登录（Unknown/LoggedOut）时才保留 Unknown 等待异步登录态校验升级。
        let prev_auth = target.auth_state;
        target.auth_state = if provider_id.is_custom() || prev_auth == AuthState::Authenticated {
          AuthState::Authenticated
        } else {
          AuthState::Unknown
        };
        if prev_auth != AuthState::Authenticated {
          target.auth_updated_at_ms = now_ms();
          target.cookie_expires_at_ms = None;
          target.cookie_session_only = false;
        }
      }
      locked.persist_or_notify(MessageWrites::Unchanged);
      self.mark_store_dirty();
      Self::snapshot_from_locked(&locked)
    };
    // v27（问题 #3）：后台自动 Cookie 同步完全静默，只写 INFO 日志，不再往顶条提示（避免顶条/进度闪烁）。
    crate::observability::log_event(
      "INFO",
      "cookie",
      &format!(
        "已自动同步指纹浏览器最新 Cookie（{} 条）到协议聊天登录态（{} / {uuid}）",
        filtered.len(),
        provider_id.as_str()
      ),
    );
    self.emit_snapshot(app, &snap);
    self.schedule_auth_cloud_push(app);
    Ok(true)
  }

  pub async fn remove_account(
    &self,
    app: &AppHandle,
    raw_provider: &str,
    raw_uuid: &str,
  ) -> Result<ManagerSnapshot, String> {
    let provider_id = ProviderId::parse(raw_provider).ok_or_else(|| "无效的服务标识".to_string())?;
    let uuid = normalize_uuid(raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
    let key = AccountKey {
      provider_id: provider_id.clone(),
      uuid: uuid.clone(),
    };
    if provider_id.is_cue() {
      self.stop_cue_realtime_listener(&uuid);
      self.clear_pending_cue_login(&uuid);
    }
    if provider_id.is_hark() {
      self.clear_pending_hark_login(&uuid);
    }
    if provider_id.is_dot() {
      self.cancel_pending_dot_oauth_for_uuid(&uuid);
      self.cancel_dot_watchers_for_account(&uuid);
    }
    self.invalidate_windows_protocol_cookie_cache(&key);
    Self::clear_translate_thread_cache_for_account(&provider_id, &uuid);
    // v24：删除账号时彻底清理该账号的 148 内核会话/Cookie/授权窗口资料，避免旧登录态复活。
    #[cfg(windows)]
    crate::fp_browser::purge_account_kernel_session(&uuid);

    let (closed_desktop_view, removed_via_relay, profile_dir_for_dot) = {
      let mut locked = self.inner.lock().await;
      if !locked.conflicts.is_empty() {
        return Err("存在 UUID 归属冲突，请先完成归属裁决".to_string());
      }
      let idx = locked
        .store
        .accounts
        .iter()
        .position(|a| a.provider_id == provider_id && a.uuid == uuid)
        .ok_or_else(|| "账号归属核对失败，未找到该账号".to_string())?;

      let previous = locked.store.clone();
      let removed_via_relay = locked.store.accounts.remove(idx).proxy_via_relay;
      locked.store.cue_direct_chats.retain(|chat| {
        chat.account_uuid != uuid || chat.provider_id.as_ref().unwrap_or(&ProviderId::cue()) != &provider_id
      });
      for group in &mut locked.store.group_chats {
        group
          .members
          .retain(|m| base_account_key(m) != key);
        group
          .member_roles
          .retain(|mr| base_account_key(&mr.member) != key);
        group
          .thread_bindings
          .retain(|tb| base_account_key(&tb.member) != key);
        if group.commander.as_ref().is_some_and(|c| base_account_key(c) == key) {
          group.commander = group.members.first().cloned();
        }
      }
      if locked.store.last_committed.as_ref() == Some(&key) {
        locked.store.last_committed = None;
      }
      if !locked.store.pending_cleanup.contains(&key) {
        locked.store.pending_cleanup.push(key.clone());
      }
      if let Err(error) = locked.persist_metadata() {
        locked.store = previous;
        return Err(error);
      }
      drop(previous);
      self.mark_store_dirty();
      // v39.7（第 13 项）：记入本机已删清单——云同步合并时不再把本机删掉的账号补回来（不影响另一端；本机清单不随同步包发送）。
      let deleted_account_key = format!("{}:{}", provider_id.as_str(), uuid);
      let _ = Self::save_local_deleted_items(&mut locked, &[], &[deleted_account_key]);
      #[cfg(desktop)]
      locked
        .group_context_synced
        .retain(|(_, k), _| base_account_key(k) != key);
      locked
        .group_member_context_ids
        .retain(|(_, k), _| base_account_key(k) != key);
      if locked.last_active_per_provider.get(&provider_id) == Some(&key) {
        locked.last_active_per_provider.remove(&provider_id);
      }
      locked.account_page_errors.remove(&key);
      locked.cookie_identity_hints.remove(&key);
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
      if provider_id.is_gemini() && locked.gemini_browser_waiting_uuid.as_deref() == Some(uuid.as_str()) {
        self.cancel_pending_gemini_browser_login_for_uuid(&uuid);
        locked.gemini_browser_waiting_uuid = None;
      }
      let active_matches = locked
        .active_slot
        .as_ref()
        .map(|s| s.account_key == key)
        .unwrap_or(false);
      if active_matches {
        let next_seq = self.current_seq.fetch_add(1, Ordering::SeqCst) + 1;
        self.hide_foreground_slot(app, next_seq, &mut locked).await;
      }

      #[cfg(desktop)]
      {
        locked.prewarm_failed.remove(&key);
        locked.cookie_checked_at.remove(&key);
        let closed = if let Some(warm_entry) = locked.warm_pool.remove(&key) {
          Self::close_warm_entry(app, warm_entry);
          Self::apply_desktop_layout_locked(app, &locked);
          true
        } else {
          false
        };
        let pdir = locked.app_data_dir.join("profiles").join(&uuid);
        (closed, removed_via_relay, pdir)
      }
      #[cfg(not(desktop))]
      {
        let pdir = locked.app_data_dir.join("profiles").join(&uuid);
        (false, removed_via_relay, pdir)
      }
    };

    if provider_id.is_dot() {
      crate::protocol_dot::clear_oauth_credentials(&profile_dir_for_dot);
    }

    if closed_desktop_view {
      tokio::time::sleep(std::time::Duration::from_millis(120)).await;
    }

    if self.delete_profile_for_key(app, &uuid).await.is_ok() {
      let mut locked = self.inner.lock().await;
      locked.store.pending_cleanup.retain(|k| k != &key);
      locked.persist_or_notify(MessageWrites::Unchanged);
    }

    if removed_via_relay {
      let _ = self.sync_singbox_runtime(app).await;
    }
    Ok(self.get_snapshot().await)
  }

  pub async fn reorder_accounts(
    &self,
    raw_provider: &str,
    ordered_uuids: Vec<String>,
  ) -> Result<ManagerSnapshot, String> {
    let provider_id = ProviderId::parse(raw_provider).ok_or_else(|| "无效的服务标识".to_string())?;
    let mut locked = self.inner.lock().await;
    if !locked.conflicts.is_empty() {
      return Err("存在 UUID 归属冲突，请先处理冲突后再调整顺序".to_string());
    }

    let slot_indices: Vec<usize> = locked
      .store
      .accounts
      .iter()
      .enumerate()
      .filter_map(|(idx, acc)| (acc.provider_id == provider_id).then_some(idx))
      .collect();

    if ordered_uuids.len() != slot_indices.len() {
      return Err("账号数量变化，请刷新后重试".to_string());
    }

    let existing_by_uuid: HashMap<String, usize> = slot_indices
      .iter()
      .map(|&idx| (locked.store.accounts[idx].uuid.clone(), idx))
      .collect();

    let mut seen = HashSet::with_capacity(ordered_uuids.len());
    let mut reordered = Vec::with_capacity(ordered_uuids.len());
    for raw_uuid in ordered_uuids {
      let uuid = normalize_uuid(&raw_uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
      if !seen.insert(uuid.clone()) {
        return Err("存在重复的账号排序项".to_string());
      }
      let &src_idx = existing_by_uuid
        .get(&uuid)
        .ok_or_else(|| "账号列表已变更，请刷新后重试".to_string())?;
      reordered.push(locked.store.accounts[src_idx].clone());
    }

    let unchanged = slot_indices
      .iter()
      .zip(reordered.iter())
      .all(|(&idx, record)| locked.store.accounts[idx].uuid == record.uuid);
    if unchanged {
      return Ok(Self::snapshot_from_locked(&locked));
    }

    let previous = locked.store.accounts.clone();
    for (slot_idx, record) in slot_indices.into_iter().zip(reordered.into_iter()) {
      locked.store.accounts[slot_idx] = record;
    }
    if let Err(err) = locked.persist_metadata() {
      locked.store.accounts = previous;
      return Err(err);
    }
    self.mark_store_dirty();

    Ok(Self::snapshot_from_locked(&locked))
  }

  pub async fn reorder_providers(
    &self,
    ordered_provider_ids: Vec<String>,
  ) -> Result<ManagerSnapshot, String> {
    if ordered_provider_ids.is_empty() {
      return Err("服务排序列表不能为空".to_string());
    }
    let valid_ids: Vec<String> = all_provider_infos()
      .into_iter()
      .map(|p| p.id.as_str().to_string())
      .collect();
    let valid_set: HashSet<&str> = valid_ids.iter().map(String::as_str).collect();
    let mut seen = HashSet::with_capacity(ordered_provider_ids.len());
    let mut next_order = Vec::with_capacity(valid_ids.len());
    for raw_id in ordered_provider_ids {
      let id = raw_id.trim().to_ascii_lowercase();
      if id.is_empty() || !valid_set.contains(id.as_str()) {
        return Err("无效的服务标识".to_string());
      }
      if !seen.insert(id.clone()) {
        return Err("存在重复的服务排序项".to_string());
      }
      next_order.push(id);
    }

    let mut locked = self.inner.lock().await;
    for existing in &locked.store.settings.provider_order {
      if valid_set.contains(existing.as_str()) && seen.insert(existing.clone()) {
        next_order.push(existing.clone());
      }
    }
    for id in valid_ids {
      if seen.insert(id.clone()) {
        next_order.push(id);
      }
    }

    if locked.store.settings.provider_order == next_order {
      return Ok(Self::snapshot_from_locked(&locked));
    }
    let previous = std::mem::replace(&mut locked.store.settings.provider_order, next_order);
    if let Err(err) = locked.persist_metadata() {
      locked.store.settings.provider_order = previous;
      return Err(err);
    }
    self.mark_store_dirty();
    Ok(Self::snapshot_from_locked(&locked))
  }

  pub async fn reorder_group_chats(
    &self,
    ordered_group_ids: Vec<String>,
  ) -> Result<ManagerSnapshot, String> {
    let mut locked = self.inner.lock().await;
    let total = locked.store.group_chats.len();
    if ordered_group_ids.len() != total {
      return Err("群聊数量已变化，请刷新后重试".to_string());
    }
    let idx_by_id: HashMap<String, usize> = locked
      .store
      .group_chats
      .iter()
      .enumerate()
      .map(|(idx, g)| (g.id.clone(), idx))
      .collect();
    let mut seen = HashSet::with_capacity(total);
    let mut reordered = Vec::with_capacity(total);
    for raw_id in ordered_group_ids {
      let id = raw_id.trim().to_string();
      if id.is_empty() || !seen.insert(id.clone()) {
        return Err("存在无效或重复的群聊排序项".to_string());
      }
      let &src_idx = idx_by_id
        .get(&id)
        .ok_or_else(|| "群聊列表已变更，请刷新后重试".to_string())?;
      reordered.push(locked.store.group_chats[src_idx].clone());
    }

    let unchanged = locked
      .store
      .group_chats
      .iter()
      .zip(reordered.iter())
      .all(|(cur, next)| cur.id == next.id);
    if unchanged {
      return Ok(Self::snapshot_from_locked(&locked));
    }

    let previous = std::mem::replace(&mut locked.store.group_chats, reordered);
    if let Err(err) = locked.persist_metadata() {
      locked.store.group_chats = previous;
      return Err(err);
    }
    self.mark_store_dirty();
    Ok(Self::snapshot_from_locked(&locked))
  }

  /// v27（问题 #5）：「优化后台」——保留主屏活跃账号（当前单窗 / 2/4 分屏 / 置顶舞台 / 弹出大窗 / 协议授权窗口），
  /// 其余非活跃账号：已登录的 Hark/Muse 优先切换为原生协议模式（lightweight_chat=true，持久化），
  /// 然后结束所有非活跃账号的指纹浏览器 chrome.exe（含隐藏协议兜底内核）并关闭非活跃后台 WebView2。
  /// v31（需求 4）：可选 `provider_filter`——`Some("hark" | "muse")` 时只处理该分类的非主屏账号；
  /// `None` 时处理全部分类（原行为）。
  pub async fn optimize_background_chromium(
    self: &Arc<Self>,
    app: &AppHandle,
    provider_filter: Option<&str>,
    provider_filters: Option<&[String]>,
  ) -> Result<OptimizeBackgroundResult, String> {
    // v31.1：支持全部分类 + 自定义分类列表：
    //   - `provider_filters`（非空）优先，按列表里的多个分类 ID 一并处理（如「自定义分类列表」）；
    //   - 否则回退单个 `provider_filter`；都为空 = 全部分类原行为；
    //   - 仅 Hark/Muse 有内置协议会话（转为 lightweight_chat）；其他分类（Cue / 自定义站点如 momo 等）
    //     没有内置协议引擎，只安全关闭其非主屏后台 chrome.exe / 网页视图释放内存，绝不把网页号标成失效或损坏。
    let mut filter_set: Option<HashSet<String>> = None;
    if let Some(list) = provider_filters {
      let mut cleaned: HashSet<String> = HashSet::new();
      for raw in list {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
          continue;
        }
        let pid = ProviderId::parse(trimmed)
          .ok_or_else(|| format!("无效的分类标识：{trimmed}"))?;
        cleaned.insert(pid.as_str().to_string());
      }
      if !cleaned.is_empty() {
        filter_set = Some(cleaned);
      }
    }
    if filter_set.is_none() {
      if let Some(raw) = provider_filter.map(str::trim).filter(|s| !s.is_empty()) {
        let pid = ProviderId::parse(raw).ok_or_else(|| "无效的服务标识".to_string())?;
        let mut set: HashSet<String> = HashSet::new();
        set.insert(pid.as_str().to_string());
        filter_set = Some(set);
      }
    }
    let filter: Option<HashSet<String>> = filter_set;
    let mut active_uuids: HashSet<String> = crate::fp_browser::active_stage_uuids()
      .into_iter()
      .map(|u| u.trim().to_string())
      .filter(|u| !u.is_empty())
      .collect();
    {
      let locked = self.inner.lock().await;
      if let Some(slot) = &locked.active_slot {
        let clean = slot.account_key.uuid.trim();
        if !clean.is_empty() {
          active_uuids.insert(clean.to_string());
        }
      }
    }

    let mut converted_to_protocol = 0usize;
    let mut closed_warm_views = 0usize;
    let mut sleep_targets: Vec<String> = Vec::new();
    #[cfg(desktop)]
    let mut warm_to_close: Vec<WarmDesktopEntry> = Vec::new();

    {
      let mut locked = self.inner.lock().await;
      let mut changed = false;
      for acc in locked.store.accounts.iter_mut() {
        let clean = acc.uuid.trim().to_string();
        if clean.is_empty() || active_uuids.contains(&clean) {
          continue;
        }
        if let Some(set) = &filter {
          if !set.contains(acc.provider_id.as_str()) {
            continue;
          }
        }
        if (acc.provider_id.is_hark() || acc.provider_id.is_muse())
          && (acc.auth_state == AuthState::Authenticated || acc.lightweight_chat)
          && !acc.lightweight_chat
        {
          acc.lightweight_chat = true;
          converted_to_protocol += 1;
          changed = true;
        }
        sleep_targets.push(clean);
      }
      if changed {
        locked.persist_metadata()?;
        self.mark_store_dirty();
      }
      // 清掉对应范围非活跃账号的待打开 URL（转协议或关闭后台后不再需要自动重开）。
      locked.pending_open_urls.retain(|k, _| {
        active_uuids.contains(&base_account_key(k).uuid)
          || filter
            .as_ref()
            .is_some_and(|set| !set.contains(k.provider_id.as_str()))
      });
      // 关闭非活跃账号的后台 WebView2（warm_pool）。
      #[cfg(desktop)]
      {
        let mut remove_keys: Vec<AccountKey> = Vec::new();
        for key in locked.warm_pool.keys() {
          if filter
            .as_ref()
            .is_some_and(|set| !set.contains(key.provider_id.as_str()))
          {
            continue;
          }
          let base_uuid = base_account_key(key).uuid;
          if active_uuids.contains(&base_uuid) {
            continue;
          }
          remove_keys.push(key.clone());
          if !base_uuid.is_empty() && !sleep_targets.iter().any(|u| u == &base_uuid) {
            sleep_targets.push(base_uuid);
          }
        }
        for key in remove_keys {
          if let Some(entry) = locked.warm_pool.remove(&key) {
            warm_to_close.push(entry);
            closed_warm_views += 1;
          }
        }
        if closed_warm_views > 0 {
          Self::apply_desktop_layout_locked(app, &locked);
        }
      }
    }

    // 先结束所有非活跃账号的 chrome.exe（含隐藏协议兜底内核），再关闭其后台 WebView2（close_warm_entry
    // 内部会再调 close_account，先 sleep 可保证 closed_chrome 计数准确）。
    let mut closed_chrome = 0usize;
    let mut seen: HashSet<String> = HashSet::new();
    for uuid in sleep_targets {
      if !seen.insert(uuid.clone()) {
        continue;
      }
      if let Ok(true) = crate::fp_browser::sleep_account(&uuid) {
        closed_chrome += 1;
      }
    }

    #[cfg(desktop)]
    for entry in warm_to_close {
      Self::close_warm_entry(app, entry);
    }

    let snap = {
      let mut locked = self.inner.lock().await;
      locked.notice = Some(format!(
        "已优化后台：{} 个账号转为协议模式，结束 {} 个后台内核，关闭 {} 个后台网页视图",
        converted_to_protocol, closed_chrome, closed_warm_views
      ));
      Self::snapshot_from_locked(&locked)
    };
    self.emit_snapshot(app, &snap);
    Ok(OptimizeBackgroundResult {
      converted_to_protocol,
      closed_chrome,
      closed_warm_views,
      snapshot: snap,
    })
  }

}

// ================= v33.1：侧栏账号行代理延迟徽标（按唯一代理节点去重、低频后台探测） =================

/// 单节点延迟探测缓存项。
#[derive(Clone, Debug)]
struct NodeLatencyProbe {
  ok: bool,
  latency_ms: Option<u64>,
  checked_at_ms: u64,
}

/// 延迟缓存最大新鲜期（毫秒）：v33.2 统一改为 5 分钟，超过则下次查询时在后台重新探测（低频，不阻塞 UI）。
const NODE_LATENCY_FRESH_MS: u64 = 300_000;
/// 单次查询最多新排队的唯一节点探测数（防止订阅池上百节点瞬间大量请求）。
const NODE_LATENCY_MAX_PROBE_PER_PASS: usize = 24;
/// 全局最多 4 个节点同时在测（绝不按账号数量并发 N 次）。
const NODE_LATENCY_MAX_CONCURRENCY: usize = 4;

fn node_latency_cache() -> &'static std::sync::Mutex<HashMap<String, NodeLatencyProbe>> {
  static CACHE: std::sync::OnceLock<std::sync::Mutex<HashMap<String, NodeLatencyProbe>>> =
    std::sync::OnceLock::new();
  CACHE.get_or_init(|| std::sync::Mutex::new(HashMap::new()))
}

fn node_latency_inflight() -> &'static std::sync::Mutex<HashSet<String>> {
  static INFLIGHT: std::sync::OnceLock<std::sync::Mutex<HashSet<String>>> =
    std::sync::OnceLock::new();
  INFLIGHT.get_or_init(|| std::sync::Mutex::new(HashSet::new()))
}

fn node_latency_semaphore() -> &'static Arc<tokio::sync::Semaphore> {
  static SEM: std::sync::OnceLock<Arc<tokio::sync::Semaphore>> = std::sync::OnceLock::new();
  SEM.get_or_init(|| Arc::new(tokio::sync::Semaphore::new(NODE_LATENCY_MAX_CONCURRENCY)))
}

fn node_latency_inflight_count() -> &'static std::sync::atomic::AtomicUsize {
  static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
  &COUNT
}

/// 延迟缓存键：普通节点按解析后的代理 URL 全局去重；带 `{rand}` 随机模板的代理每次解析都不同，
/// 用「账号 + 原始模板」做稳定键，避免缓存键每次调用都漂移导致反复探测。
fn latency_cache_key(acc_uuid: &str, raw_template: &str, resolved: &str) -> String {
  if raw_template.contains("{rand}") || raw_template.contains("{RAND}") {
    format!("tmpl:{acc_uuid}:{raw_template}")
  } else {
    format!("url:{resolved}")
  }
}

/// 每个账号当前生效代理延迟的轻量结果（供侧栏「协议 / 网页」右侧小徽标）。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountProxyLatency {
  pub provider_id: String,
  pub uuid: String,
  /// "ok"（测得延迟，latency_ms 有值）| "fail"（超时/失败）| "pending"（首次探测中）| "direct"（无代理/直连）
  pub status: String,
  pub latency_ms: Option<u64>,
}

struct AccountLatencyPlan {
  provider_id: String,
  uuid: String,
  direct: bool,
  keys: Vec<String>,
}

impl SessionManager {
  /// v33.1：侧栏账号行代理延迟 —— 读取缓存并只在后台异步补齐过期/缺失的唯一节点探测，立即返回当前快照（绝不阻塞）。
  /// 按「唯一代理节点」去重（同一节点被多个账号共用只测一次）；轮换代理池账号取池内节点最优延迟（与代理池测速口径一致）。
  /// 探测完成后 emit `fp-proxy-latency` 事件通知前端轻量刷新一次。
  pub async fn get_account_proxy_latencies(
    self: &Arc<Self>,
    app: &AppHandle,
    force: bool,
  ) -> Vec<AccountProxyLatency> {
    let (accounts, pools, relay_enabled) = {
      let locked = self.inner.lock().await;
      (
        locked.store.accounts.clone(),
        locked.store.proxy_pools.clone(),
        locked.store.settings.relay_proxy.enabled,
      )
    };

    let mut plans: Vec<AccountLatencyPlan> = Vec::with_capacity(accounts.len());
    let mut target_urls: HashMap<String, String> = HashMap::new();
    for acc in &accounts {
      let prov = acc.provider_id.as_str();
      let mut keys: Vec<String> = Vec::new();
      let mut has_proxy_config = false;
      if let Some(pool_id) = acc.proxy_pool_id.as_deref() {
        has_proxy_config = true;
        if let Some(pool) = pools.iter().find(|p| p.id == pool_id) {
          let pinned = acc
            .proxy_pool_node_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
          if let Some(node_id) = pinned {
            if let Some(manual_raw) = node_id.strip_prefix("manual:") {
              if pool.proxies.iter().any(|p| p == manual_raw) {
                let resolved = platform::resolve_proxy_url_template_with_session(
                  manual_raw,
                  prov,
                  &acc.uuid,
                  Some(&acc.alias),
                  acc.proxy_session_nonce.as_deref(),
                  true,
                );
                let key = latency_cache_key(&acc.uuid, manual_raw, &resolved);
                target_urls.entry(key.clone()).or_insert(resolved);
                keys.push(key);
              }
            } else if let Some(node) = crate::singbox_sidecar::get_pool_local_nodes(&pool.id)
              .iter()
              .find(|n| n.node_id == node_id)
            {
              let url = node.url.to_string();
              let key = format!("node:{}:{}", pool.id, node_id);
              target_urls.entry(key.clone()).or_insert(url);
              keys.push(key);
            }
          } else {
            // 轮换代理池：池内全部节点（手动节点 + 订阅本地节点）各测一次（全局去重缓存）。
            for p in &pool.proxies {
              let resolved = platform::resolve_proxy_url_template_with_session(
                p,
                prov,
                &acc.uuid,
                Some(&acc.alias),
                acc.proxy_session_nonce.as_deref(),
                true,
              );
              let key = latency_cache_key(&acc.uuid, p, &resolved);
              target_urls.entry(key.clone()).or_insert(resolved);
              keys.push(key);
            }
            for n in crate::singbox_sidecar::get_pool_local_nodes(&pool.id) {
              let key = format!("node:{}:{}", pool.id, n.node_id);
              target_urls.entry(key.clone()).or_insert(n.url.to_string());
              keys.push(key);
            }
          }
        }
      } else if acc.proxy_via_relay && relay_enabled {
        has_proxy_config = true;
        if let Some(chained) = crate::singbox_sidecar::get_chained_account_proxy(&acc.uuid) {
          let url = chained.to_string();
          let key = format!("url:{url}");
          target_urls.entry(key.clone()).or_insert(url);
          keys.push(key);
        } else if let Some(p) = acc
          .proxy_url
          .as_deref()
          .map(str::trim)
          .filter(|s| !s.is_empty())
        {
          let resolved = platform::resolve_proxy_url_template_with_session(
            p,
            prov,
            &acc.uuid,
            Some(&acc.alias),
            acc.proxy_session_nonce.as_deref(),
            true,
          );
          let key = latency_cache_key(&acc.uuid, p, &resolved);
          target_urls.entry(key.clone()).or_insert(resolved);
          keys.push(key);
        }
      } else if let Some(p) = acc
        .proxy_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
      {
        has_proxy_config = true;
        let resolved = platform::resolve_proxy_url_template_with_session(
          p,
          prov,
          &acc.uuid,
          Some(&acc.alias),
          acc.proxy_session_nonce.as_deref(),
          true,
        );
        let key = latency_cache_key(&acc.uuid, p, &resolved);
        target_urls.entry(key.clone()).or_insert(resolved);
        keys.push(key);
      }
      keys.sort();
      keys.dedup();
      plans.push(AccountLatencyPlan {
        provider_id: prov.to_string(),
        uuid: acc.uuid.clone(),
        direct: !has_proxy_config,
        keys,
      });
    }

    // 触发过期/缺失的节点探测（后台异步，最多 NODE_LATENCY_MAX_PROBE_PER_PASS 个新排队）。
    // v33.2：force=true（侧栏「立即测速」按钮）时跳过 5 分钟缓存、不受单次上限限制地对全部节点重测一遍。
    let now = now_ms();
    let mut to_probe: Vec<(String, String)> = Vec::new();
    let max_probe = if force {
      target_urls.len().max(NODE_LATENCY_MAX_PROBE_PER_PASS)
    } else {
      NODE_LATENCY_MAX_PROBE_PER_PASS
    };
    {
      let mut cache = node_latency_cache().lock().unwrap_or_else(|e| e.into_inner());
      let mut inflight = node_latency_inflight().lock().unwrap_or_else(|e| e.into_inner());
      for (key, url) in &target_urls {
        let fresh = !force
          && cache
            .get(key)
            .map(|e| now.saturating_sub(e.checked_at_ms) < NODE_LATENCY_FRESH_MS)
            .unwrap_or(false);
        if fresh || inflight.contains(key) {
          continue;
        }
        if to_probe.len() >= max_probe {
          break;
        }
        // force：清掉旧结果，让本次返回的列表先显示「测速中…」（pending），探测完成后由事件刷新为新数值。
        if force {
          cache.remove(key);
        }
        inflight.insert(key.clone());
        to_probe.push((key.clone(), url.clone()));
      }
    }
    if !to_probe.is_empty() {
      let count = to_probe.len();
      node_latency_inflight_count().fetch_add(count, std::sync::atomic::Ordering::SeqCst);
      for (key, url) in to_probe {
        let app_c = app.clone();
        tokio::spawn(async move {
          let permit = node_latency_semaphore().acquire().await.ok();
          let probe_res = tokio::time::timeout(
            std::time::Duration::from_secs(8),
            platform::test_proxy_node_latency(&url),
          )
          .await;
          let probe = match probe_res {
            Ok(Ok(r)) if r.ok => NodeLatencyProbe {
              ok: true,
              latency_ms: Some(r.latency_ms.max(1)),
              checked_at_ms: now_ms(),
            },
            _ => NodeLatencyProbe {
              ok: false,
              latency_ms: None,
              checked_at_ms: now_ms(),
            },
          };
          {
            let mut cache = node_latency_cache().lock().unwrap_or_else(|e| e.into_inner());
            cache.insert(key.clone(), probe);
          }
          {
            let mut inflight = node_latency_inflight().lock().unwrap_or_else(|e| e.into_inner());
            inflight.remove(&key);
          }
          drop(permit);
          if node_latency_inflight_count().fetch_sub(1, std::sync::atomic::Ordering::SeqCst) == 1 {
            let _ = app_c.emit("fp-proxy-latency", serde_json::json!({ "ts": now_ms() }));
          }
        });
      }
    }

    // 用当前缓存拼出每个账号的轻量结果。
    let cache = node_latency_cache().lock().unwrap_or_else(|e| e.into_inner());
    let mut out = Vec::with_capacity(plans.len());
    for plan in &plans {
      if plan.direct {
        out.push(AccountProxyLatency {
          provider_id: plan.provider_id.clone(),
          uuid: plan.uuid.clone(),
          status: "direct".to_string(),
          latency_ms: None,
        });
        continue;
      }
      if plan.keys.is_empty() {
        // v35.1：账号已配置代理（订阅池 / 链式代理）但本地 sing-box 端口尚未就绪（get_pool_local_nodes 为空）
        // 时先返回 "pending"（前端显示 `--`），不标红「超时」；等 sing-box 就绪后 backend 会 emit
        // fp-proxy-latency(force) 自动补测刷新成真实毫秒数。
        out.push(AccountProxyLatency {
          provider_id: plan.provider_id.clone(),
          uuid: plan.uuid.clone(),
          status: "pending".to_string(),
          latency_ms: None,
        });
        continue;
      }
      let mut best: Option<u64> = None;
      let mut any_missing = false;
      for key in &plan.keys {
        match cache.get(key) {
          Some(e) if e.ok => {
            let ms = e.latency_ms.unwrap_or(0);
            best = Some(best.map_or(ms, |b| b.min(ms)));
          }
          Some(_) => {}
          None => any_missing = true,
        }
      }
      let (status, latency_ms) = match best {
        Some(ms) => ("ok".to_string(), Some(ms)),
        None if any_missing => ("pending".to_string(), None),
        None => ("fail".to_string(), None),
      };
      out.push(AccountProxyLatency {
        provider_id: plan.provider_id.clone(),
        uuid: plan.uuid.clone(),
        status,
        latency_ms,
      });
    }
    out
  }
}
