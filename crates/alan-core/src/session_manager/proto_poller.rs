//! V1.1.12：统一增量拉取调度器（第 9 / 10 / 11 项合并实现，不含 Pickle）
//!
//! 全部拉取路径（发后 +30s / +90s 静默补拉、长尾每 5 分钟巡检最长 1 小时、切回会话 / 手动刷新、
//! 平时没发消息时的低频主动轮询、连续发消息打断前补拉）共用本模块同一套：
//!   1. 单会话并发锁（同一账号同一时刻只会有一次远端拉取，绝不并发重复请求）；
//!   2. 去重表（本机消息 remote_id + 规范化正文 + 静态 seen_ids，防流式/补拉/轮询重复插入）；
//!   3. 真实时间戳 + 同轮因果顺序插入（提问在前、回复在后，绝不整段 sort_by_key）；
//!   4. 429 指数退避与错峰节拍。

use super::*;
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

/// 拉取原因（决定是否受退避/节流限制）
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum PullReason {
    /// 发消息后的 +30s / +90s 与长尾巡检
    Followup,
    /// 用户主动点「立刻与网页同步拉取」/ 切回会话（绕过轮询间隔）
    Manual,
    /// 平时没发消息时的低频主动轮询
    Proactive,
    /// 连续发消息打断前补拉一次远端已落库部分
    Interrupted,
}

/// V1.1.16（第 11 项）：平时自动轮询 / 默认「↻」同步严守 72 小时（3 天）硬上限；
/// 只有用户在 `↻ ▾` 菜单里主动选「找回最近 1/3/5 天」或「恢复全部」的那一次手动同步才临时放宽。
pub(super) const PULL_WINDOW_CAP_MS: u64 = 3 * 24 * 3600 * 1000;

/// 计算本轮拉取的时间下界（floor_ms）：
/// - None（自动轮询 / 默认 ↻）：now − 72h；
/// - Some(ms)（用户主动找回 N 天）：now − ms；
/// - Some(0)（恢复全部）：0，以远端接口实际返回为准。
fn override_floor_ms(window_override_ms: Option<u64>, now: u64) -> u64 {
    match window_override_ms {
        Some(0) => 0,
        Some(ms) => now.saturating_sub(ms),
        None => now.saturating_sub(PULL_WINDOW_CAP_MS),
    }
}

/// V1.1.23（第 1 项）：解析本次拉取是否「强制覆盖同步」。
/// 只有「强制覆盖同步」（红字，二次确认后）才允许放行删除墓碑 / 清空水位线 / 媒体黑名单并突破 3 天硬限制；
/// - 新调用方显式传 `force_restore_all = true`；
/// - 兼容旧 IPC：`window_ms = Some(0)` 旧语义为「恢复全部」→ 等价强制覆盖。
fn resolve_force_restore_all(force_restore_all: bool, window_override_ms: Option<u64>) -> bool {
    force_restore_all || matches!(window_override_ms, Some(0))
}

/// V1.1.23（第 1 项）：非强制覆盖时把任何 window_override 收敛进 3 天硬上限（绝不突破 72h）。
fn capped_window_override_ms(window_override_ms: Option<u64>) -> Option<u64> {
    match window_override_ms {
        Some(0) | None => None,
        Some(ms) => Some(ms.min(PULL_WINDOW_CAP_MS)),
    }
}

/// V1.1.23（第 1 项）：本轮拉取时间下界 —— 强制覆盖同步 = 0（全部历史），否则严守 3 天硬上限。
fn effective_floor_ms(force_all: bool, window_override_ms: Option<u64>, now: u64) -> u64 {
    if force_all {
        0
    } else {
        override_floor_ms(capped_window_override_ms(window_override_ms), now)
    }
}

#[derive(Clone)]
pub(super) struct FollowupWatcher {
    pub key: AccountKey,
    pub assistant_msg_id: String,
    pub next_due_ms: u64,
    pub deadline_ms: u64,
    /// 0 = 待 +30s；1 = 待 +90s；>=2 = 长尾每 5 分钟
    pub quick_round: u8,
    pub timezone: Option<String>,
    pub thread_url: Option<String>,
    pub dot_profile_dir: PathBuf,
    pub dot_meta: Option<crate::protocol_dot::DotFollowupMeta>,
}

#[derive(Default)]
struct ChatBook {
    last_pull_ms: u64,
    last_proactive_ms: u64,
    backoff_until_ms: u64,
    fail_streak: u32,
    /// 已从远端见过的 remote_id（与消息内 remote_id 双保险，上限 500）
    seen_ids: VecDeque<String>,
}

struct PollerState {
    watchers: HashMap<String, FollowupWatcher>,
    books: HashMap<String, ChatBook>,
    locks: HashMap<String, Arc<tokio::sync::Mutex<()>>>,
}

fn poller_state() -> &'static Mutex<PollerState> {
    static S: OnceLock<Mutex<PollerState>> = OnceLock::new();
    S.get_or_init(|| {
        Mutex::new(PollerState {
            watchers: HashMap::new(),
            books: HashMap::new(),
            locks: HashMap::new(),
        })
    })
}

fn chat_key_of(key: &AccountKey) -> String {
    format!("{}:{}", key.provider_id.as_str(), key.uuid)
}

fn chat_lock(key: &AccountKey) -> Arc<tokio::sync::Mutex<()>> {
    let mut st = poller_state().lock().unwrap_or_else(|e| e.into_inner());
    let k = chat_key_of(key);
    st.locks
        .entry(k)
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

fn fnv1a(s: &str) -> u64 {
    let mut h: u64 = 1469598103934665603;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(1099511628211);
    }
    h
}

/// 规范化正文（去零宽字符、压缩空白）：仅用于去重/包含判定，绝不写回正文。
pub(super) fn norm_text(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .filter(|c| !matches!(*c, '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{feff}'))
        .collect();
    cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 过渡语 / 兜底气泡判定（未结案：需要继续长尾巡检）
pub(super) fn is_unresolved_reply(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() {
        return true;
    }
    if t == crate::protocol_client::DELIVERED_NO_REPLY_TEXT || t == "已送达无回复" {
        return true;
    }
    if t.chars().count() > 48 {
        return false;
    }
    const KEYS: &[&str] = &[
        "稍等",
        "正在",
        "马上",
        "我查",
        "查一下",
        "处理中",
        "稍后",
        "请稍候",
        "我现在就",
        "我来",
        "开始查",
        "我去",
        "好的，我",
        "好的,我",
        "收到，我",
        "收到,我",
        "明白，我",
        "明白,我",
        "这就",
        "立刻",
        "待会",
        "一会儿",
        "马上回来",
        "我先",
        "正在处理",
        "马上好",
    ];
    KEYS.iter().any(|k| t.contains(k))
}

/// 内容是否为短过渡语（可被后续完整回复原地替换）
fn is_partial_or_stub(text: &str) -> bool {
    is_unresolved_reply(text)
}

pub(crate) fn register_followup_watcher(
    key: AccountKey,
    assistant_msg_id: String,
    timezone: Option<String>,
    thread_url: Option<String>,
    dot_profile_dir: PathBuf,
    dot_meta: Option<crate::protocol_dot::DotFollowupMeta>,
) {
    let now = now_ms();
    let ck = chat_key_of(&key);
    let mut st = poller_state().lock().unwrap_or_else(|e| e.into_inner());
    st.watchers.insert(
        ck,
        FollowupWatcher {
            key,
            assistant_msg_id,
            next_due_ms: now.saturating_add(30_000),
            deadline_ms: now.saturating_add(3_600_000),
            quick_round: 0,
            timezone,
            thread_url,
            dot_profile_dir,
            dot_meta,
        },
    );
}

pub(crate) fn cancel_watcher(chat_key: &str) {
    let mut st = poller_state().lock().unwrap_or_else(|e| e.into_inner());
    st.watchers.remove(chat_key);
}

/// 单条远端候选消息
#[derive(Clone)]
struct RemoteCandidate {
    remote_id: Option<String>,
    role: String, // "user" | "assistant"
    text: String,
    media: Vec<GroupMediaAttachment>,
    created_ms: u64,
}

#[derive(Default, Clone)]
pub(super) struct PullStats {
    pub added_user: usize,
    pub added_assistant: usize,
    pub rate_limited: bool,
    /// V1.1.13：Muse 429 冷却剩余秒数（>0 时气泡/提示直接给友好冷却倒计时）
    pub rate_limit_wait_secs: u64,
    pub failed: bool,
    pub chat_alive: bool,
    pub user_newer_after_anchor: bool,
    pub latest_assistant_text: String,
    /// 本轮因节流/退避/本机正在输出而跳过（不是会话消失，也不是失败）
    pub skipped: bool,
}

impl PullStats {
    fn dead() -> Self {
        Self::default()
    }
    fn skip() -> Self {
        Self {
            skipped: true,
            chat_alive: true,
            ..Self::default()
        }
    }
}

fn outcome_rate_limited(msg: &str) -> bool {
    let l = msg.to_ascii_lowercase();
    l.contains("429") || l.contains("too many requests") || l.contains("rate limit")
}

/// 按真实时间戳 + 同轮因果顺序插入（与 cloud_sync::insert_message_causal 同规则）
fn insert_msg_causal(live: &mut Vec<GroupChatMessage>, mut msg: GroupChatMessage) {
    let ts = msg.created_at_ms;
    let mut pos = live
        .iter()
        .position(|m| m.created_at_ms > ts)
        .unwrap_or(live.len());
    if msg.role == "assistant" {
        while pos < live.len() && live[pos].role == "user" && live[pos].created_at_ms >= ts {
            pos += 1;
        }
    } else {
        while pos > 0 && live[pos - 1].role == "assistant" && live[pos - 1].created_at_ms >= ts {
            pos -= 1;
        }
    }
    if pos > 0 && live[pos - 1].created_at_ms >= msg.created_at_ms {
        msg.created_at_ms = live[pos - 1].created_at_ms.saturating_add(1);
    }
    live.insert(pos, msg);
}

fn find_chat_pos(store: &crate::storage::AccountsStoreFile, key: &AccountKey) -> Option<usize> {
    store.cue_direct_chats.iter().position(|c| {
        c.provider_id.as_ref().unwrap_or(&ProviderId::cue()) == &key.provider_id
            && c.account_uuid == key.uuid
    })
}

impl SessionManager {
    /// 统一增量拉取入口：所有路径（补拉 / 长尾 / 切回刷新 / 主动轮询 / 打断补拉）都走这里。
    pub(super) async fn proto_pull_chat(
        self: &Arc<Self>,
        app: &AppHandle,
        key: &AccountKey,
        reason: PullReason,
        anchor_msg_id: Option<&str>,
        hint_thread_url: Option<&str>,
        hint_timezone: Option<&str>,
        window_override_ms: Option<u64>,
        force_restore_all: bool,
    ) -> PullStats {
        if key.provider_id.is_pickle() {
            return PullStats::skip();
        }
        // V1.1.23（第 1 项）：仅「强制覆盖同步」放行墓碑 / 清空水位线 / 黑名单 + 突破 3 天硬限制
        let force_all = resolve_force_restore_all(force_restore_all, window_override_ms);
        let ck = chat_key_of(key);
        let lock = chat_lock(key);
        let _serial = lock.lock().await;
        let now = now_ms();

        // 1) 并发节流 + 429 退避
        {
            let mut ps = poller_state().lock().unwrap_or_else(|e| e.into_inner());
            let book = ps.books.entry(ck.clone()).or_default();
            if reason != PullReason::Manual
                && reason != PullReason::Interrupted
                && now < book.backoff_until_ms
            {
                return PullStats::skip();
            }
            let min_gap = match reason {
                PullReason::Manual | PullReason::Interrupted => 800,
                _ => 5_000,
            };
            if reason != PullReason::Manual
                && book.last_pull_ms > 0
                && now.saturating_sub(book.last_pull_ms) < min_gap
            {
                return PullStats::skip();
            }
            // 即便手动刷新也做极短节流，防连点重复打同一接口（按钮端同样会禁用连点）
            if reason == PullReason::Manual
                && book.last_pull_ms > 0
                && now.saturating_sub(book.last_pull_ms) < 800
            {
                return PullStats::skip();
            }
            book.last_pull_ms = now;
            if reason == PullReason::Proactive {
                book.last_proactive_ms = now;
            }
        }

        // 2) 收集上下文（不持锁做网络）
        struct Ctx {
            proxy_url: Option<Url>,
            timezone: Option<String>,
            thread_url: Option<String>,
            dot_profile_dir: PathBuf,
            dot_meta: Option<crate::protocol_dot::DotFollowupMeta>,
            last_ts: u64,
            last_remote_id: Option<String>,
            alias: String,
            /// V1.1.16（第 11 项）：本会话 cleared_at_ms 清空水位线
            cleared_at_ms: u64,
            /// V1.1.19（第 5 项）：本机删除墓碑（消息 id / rid:<remote_id>），自动轮询与默认同步跳过，绝不复活
            tombstones: HashSet<String>,
        }
        let ctx = {
            let locked = self.inner.lock().await;
            let Some(acc) = locked
                .store
                .accounts
                .iter()
                .find(|a| a.provider_id == key.provider_id && a.uuid == key.uuid)
            else {
                return PullStats::dead();
            };
            if acc.auth_state != AuthState::Authenticated {
                return PullStats::dead();
            }
            let Some(pos) = find_chat_pos(&locked.store, key) else {
                return PullStats::dead();
            };
            let chat = &locked.store.cue_direct_chats[pos];
            let in_flight = chat.messages.iter().any(|m| {
                m.role == "assistant"
                    && matches!(
                        m.status,
                        GroupReplyStatus::Queued
                            | GroupReplyStatus::Sending
                            | GroupReplyStatus::Streaming
                            | GroupReplyStatus::WaitingApproval
                    )
            });
            if in_flight && reason != PullReason::Interrupted {
                return PullStats::skip();
            }
            let proxy_url = match Self::resolve_account_effective_proxy(&locked.store, acc) {
                Ok(p) => p,
                Err(_) => return PullStats::dead(),
            };
            let timezone = acc
                .timezone
                .clone()
                .filter(|t| !t.trim().is_empty())
                .or_else(|| {
                    acc.proxy_pool_id.as_deref().and_then(|pid| {
                        locked
                            .store
                            .proxy_pools
                            .iter()
                            .find(|p| p.id == pid)
                            .and_then(|p| p.timezone.clone())
                    })
                })
                .or_else(|| hint_timezone.map(str::to_string));
            let thread_url = if key.provider_id.is_cue() {
                // V1.1.22（第 8 项）：Cue 单聊轮询严格只拉「当前激活 Agent 自己的明确 session」——缺绑定直接跳过，绝不兜底猜会话
                Self::strict_cue_direct_thread_locked(&locked, &key.uuid)
            } else {
                chat
                    .thread_url
                    .clone()
                    .or_else(|| hint_thread_url.map(str::to_string))
            };
            if key.provider_id.is_cue() && thread_url.is_none() {
                return PullStats::skip();
            }
            let last_ts = chat
                .messages
                .iter()
                .map(|m| m.created_at_ms)
                .max()
                .unwrap_or(0);
            let last_remote_id = chat.messages.iter().rev().find_map(|m| m.remote_id.clone());
            let dot_profile_dir = locked.app_data_dir.join("profiles").join(&key.uuid);
            let dot_meta = if key.provider_id.is_dot() {
                let room_id =
                    crate::protocol_dot::extract_dot_room_id_from_thread_url(thread_url.as_deref());
                room_id.map(|rid| crate::protocol_dot::DotFollowupMeta {
                    room_id: rid,
                    sent_msg_id: last_remote_id.clone(),
                    sent_req_id: String::new(),
                    dot_member_user_ids: std::collections::HashSet::new(),
                    baseline_msg_ids: std::collections::HashSet::new(),
                    initial_remote_ids: Vec::new(),
                })
            } else {
                None
            };
            let cleared_at_ms = crate::cache_guard::cleared_at_ms(
                &locked.app_data_dir,
                &crate::cache_guard::direct_watermark_key(key.provider_id.as_str(), &key.uuid),
            );
            let tombstones: HashSet<String> =
                locked.local_deleted_message_ids.iter().cloned().collect();
            Ctx {
                proxy_url,
                timezone,
                thread_url,
                dot_profile_dir,
                dot_meta,
                last_ts,
                last_remote_id,
                alias: acc.alias.clone(),
                cleared_at_ms,
                tombstones,
            }
        };
        let _ = &ctx.dot_profile_dir;

        let cookie_header = self
            .read_protocol_cookie_header_for_key(app, key)
            .await
            .unwrap_or_default();
        if cookie_header.trim().is_empty() && !key.provider_id.is_dot() {
            return PullStats::dead();
        }

        // V1.1.13：Muse 发消息优先，后台轮询/自动补拉让路——
        // 同账号正在发送/等待回复，或处于 429 冷却期时，后台主动轮询与自动补拉直接静默跳过，绝不抢隧道、不撞网关。
        if key.provider_id.is_muse() {
            if let Some(secs) = crate::protocol_muse::muse_cooldown_remaining_secs(&cookie_header) {
                if matches!(reason, PullReason::Manual | PullReason::Interrupted) {
                    return PullStats {
                        rate_limited: true,
                        rate_limit_wait_secs: secs,
                        chat_alive: true,
                        ..PullStats::default()
                    };
                }
                return PullStats::skip();
            }
            if matches!(reason, PullReason::Followup | PullReason::Proactive)
                && crate::protocol_muse::muse_account_busy(&cookie_header)
            {
                return PullStats::skip();
            }
        }

        // 3) 统一远端拉取（每轮只发这一份请求）
        // 时间线硬约束：平时（自动轮询 / 默认手动同步）所有远端拉取窗口绝不超过最近 3 天（72 小时）；
        // V1.1.16（第 11 项）：只有用户主动从 `↻ ▾` 菜单选了「找回 1/3/5 天」或「恢复全部」的那一次手动同步才临时放宽。
        let floor_ms = effective_floor_ms(force_all, window_override_ms, now_ms());
        // 清空水位线：默认（自动轮询 / 立即同步 / 最近 3 天）跳过 created_ms <= cleared_at_ms 的旧消息；仅强制覆盖同步放行。
        let cleared_cutoff_ms = if force_all { 0 } else { ctx.cleared_at_ms };
        // V1.1.14：手动点「↻ 同步」时强制从 floor_ms 全量补拉，绝不因本地刚发过消息（last_ts 跳到当前）而假报无新消息；
        // 自动后台轮询仍沿用 last_ts.max(floor_ms)，只拉新增。
        let effective_since_ms = effective_pull_since_ms(reason, ctx.last_ts, floor_ms);
        let (candidates, rate_limited, fetch_failed) = self
            .fetch_direct_remote_candidates(
                key,
                ctx.proxy_url.as_ref(),
                &cookie_header,
                ctx.timezone.as_deref(),
                ctx.thread_url.as_deref(),
                &ctx.dot_profile_dir,
                ctx.dot_meta.as_ref(),
                effective_since_ms,
            )
            .await;

        if rate_limited || fetch_failed {
            let mut ps = poller_state().lock().unwrap_or_else(|e| e.into_inner());
            let book = ps.books.entry(ck.clone()).or_default();
            book.fail_streak = book.fail_streak.saturating_add(1);
            let wait_ms = if rate_limited {
                let exp = book.fail_streak.min(5) as u32;
                30_000u64.saturating_mul(1u64 << (exp - 1)).min(600_000)
            } else {
                15_000u64
                    .saturating_mul(book.fail_streak.min(4) as u64)
                    .min(120_000)
            };
            book.backoff_until_ms = now_ms().saturating_add(wait_ms);
            return PullStats {
                rate_limited,
                rate_limit_wait_secs: if rate_limited && key.provider_id.is_muse() {
                    crate::protocol_muse::muse_cooldown_remaining_secs(&cookie_header).unwrap_or(0)
                } else {
                    0
                },
                failed: true,
                ..PullStats::default()
            };
        } else {
            let mut ps = poller_state().lock().unwrap_or_else(|e| e.into_inner());
            let book = ps.books.entry(ck.clone()).or_default();
            book.fail_streak = 0;
            book.backoff_until_ms = 0;
        }

        // 4) 文本/媒体清洗（不持锁）
        let mut prepared: Vec<RemoteCandidate> = Vec::new();
        for mut c in candidates {
            if c.media.is_empty() {
                c.text = crate::protocol_client::strip_internal_widget_tags(&c.text);
            } else {
                let (clean_text, cached_media) = self
                    .process_reply_text_and_media_ex(
                        c.text.clone(),
                        c.media.clone(),
                        &key.provider_id,
                        ctx.proxy_url.as_ref(),
                        &cookie_header,
                        force_all,
                    )
                    .await;
                c.text = clean_text;
                c.media = cached_media;
            }
            if c.text.trim().is_empty() && c.media.is_empty() {
                continue;
            }
            prepared.push(c);
        }
        if prepared.is_empty() {
            // 没有新内容：静默返回，但把是否已结案的最新正文告诉调度器
            let locked = self.inner.lock().await;
            let latest = locked
                .store
                .cue_direct_chats
                .iter()
                .find(|c| {
                    c.provider_id.as_ref().unwrap_or(&ProviderId::cue()) == &key.provider_id
                        && c.account_uuid == key.uuid
                })
                .and_then(|c| c.messages.iter().rev().find(|m| m.role == "assistant"))
                .map(|m| m.content.clone())
                .unwrap_or_default();
            let alive = locked
                .store
                .accounts
                .iter()
                .any(|a| a.provider_id == key.provider_id && a.uuid == key.uuid);
            return PullStats {
                chat_alive: alive,
                latest_assistant_text: latest,
                ..PullStats::default()
            };
        }

        // 5) 再次持锁：去重 + 原地补全/替换 + 因果插入
        let mut to_emit: Option<ManagerSnapshot> = None;
        let mut new_assistant: Vec<String> = Vec::new();
        let mut stats = PullStats::default();
        {
            let mut locked = self.inner.lock().await;
            let Some(acc_idx) = locked
                .store
                .accounts
                .iter()
                .position(|a| a.provider_id == key.provider_id && a.uuid == key.uuid)
            else {
                return PullStats::dead();
            };
            let alias = locked.store.accounts[acc_idx].alias.clone();
            let Some(pos) = find_chat_pos(&locked.store, key) else {
                return PullStats::dead();
            };
            stats.chat_alive = true;
            let chat = &mut locked.store.cue_direct_chats[pos];
            // 选择锚点消息所在列表（当前会话或归档话题）
            let anchor_in_active = anchor_msg_id
                .map(|aid| chat.messages.iter().any(|m| m.id == aid))
                .unwrap_or(true);
            let anchor_in_topic_idx = if anchor_in_active {
                None
            } else {
                chat.archived_topics.iter().position(|t| {
                    t.messages
                        .iter()
                        .any(|m| m.id == anchor_msg_id.unwrap_or(""))
                })
            };
            if !anchor_in_active && anchor_in_topic_idx.is_none() && anchor_msg_id.is_some() {
                return PullStats::dead();
            }
            let live_msgs: &mut Vec<GroupChatMessage> = if let Some(tidx) = anchor_in_topic_idx {
                &mut chat.archived_topics[tidx].messages
            } else {
                &mut chat.messages
            };
            if let Some(aid) = anchor_msg_id {
                if let Some(apos) = live_msgs.iter().position(|m| m.id == aid) {
                    if live_msgs[apos + 1..].iter().any(|m| m.role == "user") {
                        stats.user_newer_after_anchor = true;
                        stats.latest_assistant_text = live_msgs
                            .iter()
                            .rev()
                            .find(|m| m.role == "assistant")
                            .map(|m| m.content.clone())
                            .unwrap_or_default();
                        return stats;
                    }
                }
            }
            let mut appended = false;
            let mut replaced_any = false;

            let floor_check_ms = effective_floor_ms(force_all, window_override_ms, now_ms());
            for cand in prepared {
                // 窗口硬约束：客户端落库前再严格过滤一次（默认超过 3 天的历史消息一律不插入、不弹通知）
                if cand.created_ms > 0 && cand.created_ms < floor_check_ms {
                    continue;
                }
                // V1.1.16（第 11 项）：清空水位线 —— 清空前的旧消息默认绝不捞回
                if cleared_cutoff_ms > 0
                    && cand.created_ms > 0
                    && cand.created_ms <= cleared_cutoff_ms
                {
                    continue;
                }
                let role = if cand.role == "user" {
                    "user"
                } else {
                    "assistant"
                };
                let is_user = role == "user";
                let norm_cand = norm_text(&cand.text);
                let rid = cand.remote_id.clone();

                // 红线 1：绝对零重复 —— remote_id 已存在（含静态去重表）
                if let Some(ref r) = rid {
                    let in_msgs = live_msgs
                        .iter()
                        .any(|m| m.remote_id.as_deref() == Some(r.as_str()));
                    let in_seen = {
                        let ps = poller_state().lock().unwrap_or_else(|e| e.into_inner());
                        ps.books
                            .get(&ck)
                            .is_some_and(|b| b.seen_ids.iter().any(|x| x == r))
                    };
                    // V1.1.23（第 1 项）：只有「强制覆盖同步」才忽略内存里的 seen_ids 拦截（放行已删 / 已清空消息）
                    let block_by_seen = in_seen && !force_all;
                    if in_msgs || block_by_seen {
                        // 若本机该 remote_id 的消息正文比远端短（被打断的半截 / 兜底）→ 原地补全为远端全文
                        if !is_user && !norm_cand.is_empty() {
                            if let Some(m) = live_msgs
                                .iter_mut()
                                .find(|m| m.remote_id.as_deref() == Some(r.as_str()))
                            {
                                let norm_old = norm_text(&m.content);
                                if norm_old != norm_cand
                                    && (norm_cand.contains(&norm_old)
                                        || is_partial_or_stub(&m.content))
                                {
                                    m.content = cand.text.clone();
                                    if !cand.media.is_empty() && m.media.is_empty() {
                                        m.media = cand.media.clone();
                                    }
                                    m.status = GroupReplyStatus::Done;
                                    m.error = None;
                                    m.stage_label = None;
                                    replaced_any = true;
                                    appended = true;
                                }
                            }
                        }
                        continue;
                    }
                }

                if is_user {
                    // 用户消息：同会话同角色 + 规范化正文 + 时间窗（±5 分钟或最近 6 条用户消息）去重
                    let dup = live_msgs
                        .iter()
                        .rev()
                        .filter(|m| m.role == "user")
                        .take(6)
                        .any(|m| {
                            let no = norm_text(&m.content);
                            if no.is_empty() || no != norm_cand {
                                return false;
                            }
                            cand.created_ms == 0
                                || m.created_at_ms == 0
                                || (cand.created_ms.max(m.created_at_ms)
                                    - cand.created_ms.min(m.created_at_ms))
                                    <= 300_000
                        });
                    if dup {
                        continue;
                    }
                } else {
                    // 助手消息：先看能否原地替换兜底 / 半截正文
                    if cand.text.trim().is_empty() && cand.media.is_empty() {
                        continue;
                    }
                    // (a) 明文兜底（收到，主人）或过渡语占位：保留在锚点位置原地替换为完整全文
                    let replacement_idx = if anchor_msg_id.is_some() {
                        live_msgs.iter().position(|m| {
                            m.role == "assistant"
                                && Some(m.id.as_str()) == anchor_msg_id
                                && (m.content.trim()
                                    == crate::protocol_client::DELIVERED_NO_REPLY_TEXT
                                    || m.content.trim().is_empty()
                                    || is_partial_or_stub(&m.content))
                        })
                    } else {
                        None
                    };
                    if let Some(ri) = replacement_idx {
                        let m = &mut live_msgs[ri];
                        let norm_old = norm_text(&m.content);
                        if m.content.trim() == crate::protocol_client::DELIVERED_NO_REPLY_TEXT
                            || m.content.trim().is_empty()
                            || norm_cand.starts_with(&norm_old)
                            || is_partial_or_stub(&m.content)
                        {
                            m.content = cand.text.clone();
                            if !cand.media.is_empty() {
                                m.media = cand.media.clone();
                            }
                            if rid.is_some() {
                                m.remote_id = rid.clone();
                            }
                            m.status = GroupReplyStatus::Done;
                            m.error = None;
                            m.stage_label = None;
                            m.pending_approval = None;
                            replaced_any = true;
                            appended = true;
                            new_assistant.push(m.content.clone());
                            continue;
                        }
                    }
                    // (b) 无锚点（主动轮询 / 刷新）：若最新助手消息是兜底/过渡语/其正文为远端全文的前缀 → 原地替换
                    let last_asst_idx = live_msgs.iter().rposition(|m| m.role == "assistant");
                    if let Some(li) = last_asst_idx {
                        let m = &live_msgs[li];
                        let norm_old = norm_text(&m.content);
                        let is_partial = is_partial_or_stub(&m.content)
                            || (!norm_old.is_empty()
                                && norm_cand.starts_with(&norm_old)
                                && norm_cand.len() > norm_old.len());
                        if is_partial
                            && m.status != GroupReplyStatus::Streaming
                            && (norm_old != norm_cand || m.remote_id.is_none())
                            && (norm_old.is_empty()
                                || norm_cand.starts_with(&norm_old)
                                || m.content.trim()
                                    == crate::protocol_client::DELIVERED_NO_REPLY_TEXT
                                || is_partial_or_stub(&m.content))
                        {
                            let m = &mut live_msgs[li];
                            m.content = cand.text.clone();
                            if !cand.media.is_empty() {
                                m.media = cand.media.clone();
                            }
                            if rid.is_some() {
                                m.remote_id = rid.clone();
                            }
                            m.status = GroupReplyStatus::Done;
                            m.error = None;
                            m.stage_label = None;
                            replaced_any = true;
                            appended = true;
                            new_assistant.push(m.content.clone());
                            continue;
                        }
                    }
                    // (c) 严格零重复：同角色规范化正文完全相同 / 互相包含（已存在则跳过）
                    let text_known = !norm_cand.is_empty()
                        && live_msgs.iter().any(|m| {
                            if m.role != "assistant" {
                                return false;
                            }
                            let norm_old = norm_text(&m.content);
                            !norm_old.is_empty()
                                && (norm_old == norm_cand || norm_old.contains(&norm_cand))
                        });
                    if text_known {
                        continue;
                    }
                }

                let msg_id = match rid.as_deref() {
                    Some(r) => format!(
                        "{}-{}-{r}",
                        key.provider_id.as_str(),
                        if is_user { "pu" } else { "fu" }
                    ),
                    None => format!(
                        "{}-{}-{}",
                        key.provider_id.as_str(),
                        if is_user { "pu" } else { "fu" },
                        uuid::Uuid::new_v4().hyphenated()
                    ),
                };
                if live_msgs.iter().any(|m| m.id == msg_id) {
                    continue;
                }
                // V1.1.23（第 1 项）：自动轮询 / 立即同步 / 最近 3 天一律遵守本机删除墓碑；只有「强制覆盖同步」放行
                if !force_all
                    && crate::session_manager::tombstone_contains(
                        &ctx.tombstones,
                        &msg_id,
                        rid.as_deref(),
                    )
                {
                    continue;
                }
                // 红线 2：真实时间戳（远端给 0 时才用 now）+ 因果顺序插入
                let created_at_ms = if cand.created_ms > 0 {
                    cand.created_ms
                } else {
                    now_ms()
                };
                let new_msg = GroupChatMessage {
                    id: msg_id.clone(),
                    role: role.to_string(),
                    sender: if is_user { None } else { Some(key.clone()) },
                    sender_name: if is_user {
                        "我".to_string()
                    } else {
                        alias.clone()
                    },
                    content: cand.text.clone(),
                    created_at_ms,
                    status: GroupReplyStatus::Done,
                    targets: Vec::new(),
                    error: None,
                    stage_label: None,
                    hop_depth: 0,
                    auto_routed_channel: None,
                    media: cand.media.clone(),
                    pending_approval: None,
                    remote_id: rid.clone(),
                    note_actions: Vec::new(),
                    reply_to_id: None,
                    task: None,
                };
                insert_msg_causal(live_msgs, new_msg);
                appended = true;
                if is_user {
                    stats.added_user += 1;
                } else {
                    stats.added_assistant += 1;
                    if !cand.text.trim().is_empty() {
                        new_assistant.push(cand.text.clone());
                    }
                }
            }

            // 记录 seen_ids（上限 500）
            {
                let mut ps = poller_state().lock().unwrap_or_else(|e| e.into_inner());
                let book = ps.books.entry(ck.clone()).or_default();
                for m in live_msgs.iter().filter_map(|m| m.remote_id.clone()) {
                    if !book.seen_ids.iter().any(|x| x == &m) {
                        book.seen_ids.push_back(m);
                    }
                }
                while book.seen_ids.len() > 500 {
                    book.seen_ids.pop_front();
                }
            }
            let _ = replaced_any;
            stats.latest_assistant_text = live_msgs
                .iter()
                .rev()
                .find(|m| m.role == "assistant")
                .map(|m| m.content.clone())
                .unwrap_or_default();
            if appended && locked.persist().is_ok() {
                self.mark_store_dirty();
                to_emit = Some(Self::snapshot_from_locked(&locked));
            }
        }
        if let Some(snap) = to_emit {
            self.emit_snapshot(app, &snap);
        }
        // 静默上屏后弹通知（仅对新增/补全的助手回复）
        if let Some(text) = new_assistant.last() {
            let preview = Self::format_notification_preview(text, false, false);
            let title = if ctx.alias.trim().is_empty() {
                resolve_provider(&key.provider_id)
                    .map(|spec| spec.info.short_name)
                    .unwrap_or_else(|| key.provider_id.as_str().to_string())
            } else {
                ctx.alias.clone()
            };
            self.notify_ai_reply(
                app,
                "direct",
                title,
                preview,
                Some(key.provider_id.as_str().to_string()),
                Some(key.uuid.clone()),
                None,
            )
            .await;
        }
        stats
    }

    /// 连续发消息打断后的补拉（绕过 in-flight 跳过与节流）
    pub(super) async fn proto_pull_chat_after_interrupt(
        self: &Arc<Self>,
        app: &AppHandle,
        key: &AccountKey,
    ) -> PullStats {
        self.proto_pull_chat(app, key, PullReason::Interrupted, None, None, None, None, false)
            .await
    }

    /// 统一远端候选拉取（每轮只发一次请求；返回 候选列表 / 是否 429 / 是否失败）
    #[allow(clippy::too_many_arguments)]
    async fn fetch_direct_remote_candidates(
        &self,
        key: &AccountKey,
        proxy_url: Option<&Url>,
        cookie_header: &str,
        timezone: Option<&str>,
        thread_url: Option<&str>,
        dot_profile_dir: &Path,
        dot_meta: Option<&crate::protocol_dot::DotFollowupMeta>,
        since_ms: u64,
    ) -> (Vec<RemoteCandidate>, bool, bool) {
        use crate::protocol_client::ProtocolOutcome;
        let mut out: Vec<RemoteCandidate> = Vec::new();
        let mut rate_limited = false;
        let mut failed = false;
        let mut handle_err = |m: &str, failed: &mut bool, rl: &mut bool| {
            if outcome_rate_limited(m) {
                *rl = true;
            }
            *failed = true;
        };
        if key.provider_id.is_cue() {
            match crate::protocol_cue::fetch_session_messages(proxy_url, cookie_header, thread_url)
                .await
            {
                ProtocolOutcome::Ok((_, _, msgs, _)) => {
                    for m in msgs {
                        // V1.1.15：Cue 可能先发文字、再单独补发一张纯图片消息（content 为空、只有 attachments）。
                        // 以前这里 `content.is_empty() → continue` 且 `media: Vec::new()` 把补发的图片整条扔掉；
                        // 现在先用 Cue 自己的附件转换（与首轮拉取同一套：鉴权 Cookie 只发给 Cue 域 / 图片内联成 data URL），
                        // 纯图消息照常保留并带入候选，随后由统一的媒体缓存落盘。
                        let media = if m.attachments.is_empty() {
                            Vec::new()
                        } else {
                            crate::protocol_cue::convert_attachments_to_media(
                                proxy_url,
                                cookie_header,
                                &m.content,
                                m.attachments.clone(),
                            )
                            .await
                        };
                        if m.content.trim().is_empty() && media.is_empty() {
                            continue;
                        }
                        if m.created_at_ms > 0 && m.created_at_ms.saturating_add(3_000) < since_ms {
                            continue;
                        }
                        out.push(RemoteCandidate {
                            remote_id: Some(m.id),
                            role: if m.role == "user" {
                                "user".to_string()
                            } else {
                                "assistant".to_string()
                            },
                            text: m.content,
                            media,
                            created_ms: m.created_at_ms,
                        });
                    }
                }
                ProtocolOutcome::NeedsAuth(_) => failed = true,
                ProtocolOutcome::FallbackWebView(m) => {
                    handle_err(&m, &mut failed, &mut rate_limited)
                }
                _ => {}
            }
        } else if key.provider_id.is_muse() {
            let sid =
                thread_url.and_then(crate::protocol_muse::parse_muse_session_id_from_thread_url);
            // V1.1.16（第 13 项）：Muse 多条同步 —— 一次同步拿回本轮全部 assistant 消息（每条各自 remote_id 防重），
            // 不再像旧版只拿回拼成一条的 1 条消息。
            match crate::protocol_muse::sync_session_replies_since(
                proxy_url,
                cookie_header,
                sid.as_deref(),
                since_ms,
            )
            .await
            {
                ProtocolOutcome::Ok(list) => {
                    for (reply, created_at_ms, remote_id, role) in list {
                        if (!reply.text.trim().is_empty() || !reply.media.is_empty())
                            && created_at_ms > 0
                            && created_at_ms.saturating_add(3_000) >= since_ms
                        {
                            out.push(RemoteCandidate {
                                remote_id,
                                role: if role == "user" {
                                    "user".to_string()
                                } else {
                                    "assistant".to_string()
                                },
                                text: reply.text,
                                media: reply.media,
                                created_ms: created_at_ms,
                            });
                        }
                    }
                }
                ProtocolOutcome::NeedsAuth(_) => failed = true,
                ProtocolOutcome::FallbackWebView(m) => {
                    handle_err(&m, &mut failed, &mut rate_limited)
                }
                _ => {}
            }
        } else if key.provider_id.is_hark() {
            // V1.1.23（第 2 项）：Hark 同时透传用户消息（role = user）与助手消息（role = assistant）
            match crate::protocol_hark::fetch_recent_messages_with_roles(
                proxy_url,
                cookie_header,
                thread_url,
                timezone,
            )
            .await
            {
                ProtocolOutcome::Ok(list) => {
                    for (id, role, text, created_at_ms) in list {
                        if text.trim().is_empty() {
                            continue;
                        }
                        if created_at_ms > 0 && created_at_ms.saturating_add(3_000) < since_ms {
                            continue;
                        }
                        out.push(RemoteCandidate {
                            remote_id: Some(id),
                            role: if role == "user" {
                                "user".to_string()
                            } else {
                                "assistant".to_string()
                            },
                            text,
                            media: Vec::new(),
                            created_ms: created_at_ms,
                        });
                    }
                }
                ProtocolOutcome::NeedsAuth(_) => failed = true,
                ProtocolOutcome::FallbackWebView(m) => {
                    handle_err(&m, &mut failed, &mut rate_limited)
                }
                _ => {}
            }
        } else if key.provider_id.is_dot() {
            if let Some(meta) = dot_meta {
                // V1.1.23（第 2 项）：Dot 房间接口确实返回 user / assistant 两种角色，一并透传
                match crate::protocol_dot::fetch_room_dot_messages_for_sync(
                    dot_profile_dir,
                    proxy_url,
                    cookie_header,
                    meta,
                )
                .await
                {
                    ProtocolOutcome::Ok(list) => {
                        for m in list {
                            if m.text.trim().is_empty() && m.media.is_empty() {
                                continue;
                            }
                            if m.created_at_ms > 0
                                && m.created_at_ms.saturating_add(3_000) < since_ms
                            {
                                continue;
                            }
                            out.push(RemoteCandidate {
                                remote_id: Some(m.id),
                                role: if m.role == "user" {
                                    "user".to_string()
                                } else {
                                    "assistant".to_string()
                                },
                                text: m.text,
                                media: m.media,
                                created_ms: m.created_at_ms,
                            });
                        }
                    }
                    ProtocolOutcome::NeedsAuth(_) => failed = true,
                    ProtocolOutcome::FallbackWebView(m) => {
                        handle_err(&m, &mut failed, &mut rate_limited)
                    }
                    _ => {}
                }
            }
        } else if key.provider_id.is_xiaodou() {
            let cid = thread_url
                .and_then(crate::protocol_xiaodou::parse_xiaodou_conv_id_from_thread_url)
                .unwrap_or_default();
            let since_sec = ((since_ms / 1000) as i64) - 3;
            match crate::protocol_xiaodou::fetch_followup_assistant_messages(
                proxy_url,
                cookie_header,
                &cid,
                since_sec,
            )
            .await
            {
                ProtocolOutcome::Ok(list) => {
                    for (id, role, text, media, created_at_ms) in list {
                        if text.trim().is_empty() && media.is_empty() {
                            continue;
                        }
                        if created_at_ms > 0 && created_at_ms.saturating_add(3_000) < since_ms {
                            continue;
                        }
                        out.push(RemoteCandidate {
                            remote_id: Some(id),
                            role: if role == "user" {
                                "user".to_string()
                            } else {
                                "assistant".to_string()
                            },
                            text,
                            media,
                            created_ms: created_at_ms,
                        });
                    }
                }
                ProtocolOutcome::NeedsAuth(_) => failed = true,
                ProtocolOutcome::FallbackWebView(m) => {
                    handle_err(&m, &mut failed, &mut rate_limited)
                }
                _ => {}
            }
        }
        // Gemini：暂无历史回读 RPC，安全返回空（不视为失败）
        let empty = out.is_empty();
        (out, rate_limited, failed && empty)
    }

    /// 启动统一调度器：每 5 秒一拍，处理到期的补拉 watcher + 低频主动轮询（错峰）
    pub(crate) fn spawn_proto_poll_scheduler(self: &Arc<Self>, app: AppHandle) {
        let mgr = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(tokio::time::Duration::from_secs(8)).await;
            loop {
                tokio::time::sleep(tokio::time::Duration::from_secs(5)).await;
                // V1.1.13：每拍回收闲置超过 150 秒（或总存活超 10 分钟）的 Muse 单账号 Noise WS 活连接，自动关闭释放
                // （当前屏幕可见槽位里正在展示的 Muse 账号持续保活，不回收；约每 45 秒做一次轻量心跳检查）
                crate::protocol_muse::reap_muse_ws_pool();
                crate::protocol_muse::heartbeat_onscreen_muse_pool().await;
                proto_poll_scheduler_tick(&mgr, &app).await;
            }
        });
    }
}

async fn proto_poll_scheduler_tick(mgr: &Arc<SessionManager>, app: &AppHandle) {
    let now = now_ms();
    // ---------- 1) 到期 watcher：+30s / +90s / 每 5 分钟长尾（最长 1 小时） ----------
    let due: Vec<(String, FollowupWatcher)> = {
        let ps = poller_state().lock().unwrap_or_else(|e| e.into_inner());
        ps.watchers
            .iter()
            .filter(|(_, w)| w.next_due_ms <= now)
            .map(|(k, w)| (k.clone(), w.clone()))
            .collect()
    };
    for (ck, w) in due.into_iter().take(3) {
        #[cfg(desktop)]
        if let Some(win) = app.get_window("main") {
            if !win.is_visible().unwrap_or(true) {
                // 窗口隐到托盘：本轮不拉，推迟 60 秒（不计入轮次）
                let mut ps = poller_state().lock().unwrap_or_else(|e| e.into_inner());
                if let Some(entry) = ps.watchers.get_mut(&ck) {
                    entry.next_due_ms = now_ms().saturating_add(60_000);
                }
                continue;
            }
        }
        let stats = mgr
            .proto_pull_chat(
                app,
                &w.key,
                PullReason::Followup,
                Some(&w.assistant_msg_id),
                w.thread_url.as_deref(),
                w.timezone.as_deref(),
                None,
                false,
            )
            .await;
        let t = now_ms();
        let mut ps = poller_state().lock().unwrap_or_else(|e| e.into_inner());
        let Some(entry) = ps.watchers.get_mut(&ck) else {
            continue;
        };
        if stats.skipped
            || (stats.failed
                && !stats.user_newer_after_anchor
                && stats.latest_assistant_text.is_empty())
        {
            // 暂时跳过（节流 / 退避 / 本机正在输出 / 网络短暂失败）：推迟 30 秒再试，不丢 watcher
            entry.next_due_ms = t.saturating_add(30_000);
            continue;
        }
        if !stats.chat_alive || stats.user_newer_after_anchor {
            ps.watchers.remove(&ck);
            continue;
        }
        let latest = stats.latest_assistant_text.trim().to_string();
        let unresolved = latest.is_empty() || is_unresolved_reply(&latest);
        // 拉到真正的最终回复 → 立即停止
        if stats.added_assistant > 0 && !unresolved {
            ps.watchers.remove(&ck);
            continue;
        }
        if t >= entry.deadline_ms {
            ps.watchers.remove(&ck);
            continue;
        }
        if entry.quick_round == 0 {
            entry.quick_round = 1;
            entry.next_due_ms = t.saturating_add(60_000);
        } else if entry.quick_round == 1 {
            if !unresolved {
                ps.watchers.remove(&ck);
                continue;
            }
            entry.quick_round = 2;
            entry.next_due_ms = t.saturating_add(300_000);
        } else if !unresolved {
            ps.watchers.remove(&ck);
        } else {
            entry.quick_round = entry.quick_round.saturating_add(1);
            if entry.quick_round > 14 {
                ps.watchers.remove(&ck);
            } else {
                entry.next_due_ms = t.saturating_add(300_000);
            }
        }
    }

    // ---------- 2) 全协议主动消息轮询（不发消息也能收到对方主动发来的消息） ----------
    let (enabled, interval_secs, keys) = {
        let locked = mgr.inner.lock().await;
        let s = &locked.store.settings;
        let enabled = s.protocol_poll_enabled;
        let interval_secs = s.protocol_poll_interval_secs.clamp(60, 900);
        let keys: Vec<AccountKey> = locked
            .store
            .accounts
            .iter()
            .filter(|a| a.auth_state == AuthState::Authenticated)
            .filter(|a| {
                a.provider_id.is_muse()
                    || a.provider_id.is_hark()
                    || a.provider_id.is_cue()
                    || a.provider_id.is_dot()
                    || a.provider_id.is_xiaodou()
            })
            .map(|a| AccountKey {
                provider_id: a.provider_id.clone(),
                uuid: a.uuid.clone(),
            })
            .collect();
        (enabled, interval_secs, keys)
    };
    if !enabled {
        return;
    }
    let t = now_ms();
    let mut polled_account = false;
    for key in keys {
        if polled_account {
            break;
        }
        let ck = chat_key_of(&key);
        let (has_watcher, due) = {
            let ps = poller_state().lock().unwrap_or_else(|e| e.into_inner());
            let has_w = ps.watchers.contains_key(&ck);
            let last = ps.books.get(&ck).map(|b| b.last_proactive_ms).unwrap_or(0);
            // 错峰：每个账号按 uuid 哈希得到 0..(interval/2) 的固定偏移，避免同一秒齐发
            let stagger = (fnv1a(&key.uuid) % (interval_secs * 1000 / 2 + 1)) as u64;
            let due = last == 0 || t.saturating_sub(last) >= interval_secs * 1000 + stagger;
            (has_w, due)
        };
        if has_watcher || !due {
            continue;
        }
        let _ = mgr
            .proto_pull_chat(app, &key, PullReason::Proactive, None, None, None, None, false)
            .await;
        // 每拍最多主动轮询 1 个账号，自然错峰
        polled_account = true;
    }
    // ---------- 3) 群聊主动消息轮询（同样低频错峰，每拍最多 1 个群） ----------
    let group_ids: Vec<String> = {
        let locked = mgr.inner.lock().await;
        locked
            .store
            .group_chats
            .iter()
            .filter(|g| !g.thread_bindings.is_empty())
            .map(|g| g.id.clone())
            .collect()
    };
    for gid in group_ids {
        let ck = format!("group:{gid}");
        let due = {
            let ps = poller_state().lock().unwrap_or_else(|e| e.into_inner());
            let last = ps.books.get(&ck).map(|b| b.last_proactive_ms).unwrap_or(0);
            let stagger = (fnv1a(&gid) % (interval_secs * 1000 / 2 + 1)) as u64;
            last == 0 || t.saturating_sub(last) >= interval_secs * 1000 + stagger
        };
        if !due {
            continue;
        }
        let _ = mgr
            .proto_pull_group(app, &gid, PullReason::Proactive, None, false)
            .await;
        break;
    }
}

fn named_lock(key: &str) -> Arc<tokio::sync::Mutex<()>> {
    let mut st = poller_state().lock().unwrap_or_else(|e| e.into_inner());
    st.locks
        .entry(key.to_string())
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

impl SessionManager {
    /// V1.1.12：协议群聊增量拉取（手动同步 / 主动轮询共用同一调度器、去重表与因果排序，不含 Pickle、72 小时窗口）
    pub(super) async fn proto_pull_group(
        self: &Arc<Self>,
        app: &AppHandle,
        group_id: &str,
        reason: PullReason,
        window_override_ms: Option<u64>,
        force_restore_all: bool,
    ) -> PullStats {
        if group_id.trim().is_empty() {
            return PullStats::dead();
        }
        let force_all = resolve_force_restore_all(force_restore_all, window_override_ms);
        let ck = format!("group:{group_id}");
        let lock = named_lock(&ck);
        let _serial = lock.lock().await;
        let now = now_ms();
        {
            let mut ps = poller_state().lock().unwrap_or_else(|e| e.into_inner());
            let book = ps.books.entry(ck.clone()).or_default();
            if reason != PullReason::Manual && now < book.backoff_until_ms {
                return PullStats::skip();
            }
            let min_gap = if reason == PullReason::Manual {
                800
            } else {
                5_000
            };
            if book.last_pull_ms > 0 && now.saturating_sub(book.last_pull_ms) < min_gap {
                return PullStats::skip();
            }
            book.last_pull_ms = now;
            if reason == PullReason::Proactive {
                book.last_proactive_ms = now;
            }
        }
        // 收集群成员绑定与上次时间戳（有成员正在输出时跳过，避免与流式写入冲突）
        let (bindings, last_ts, last_remote_by_member, group_alive, cleared_at_ms, tombstones) = {
            let locked = self.inner.lock().await;
            let Some(g) = locked.store.group_chats.iter().find(|g| g.id == group_id) else {
                return PullStats::dead();
            };
            let in_flight = g.messages.iter().any(|m| {
                matches!(
                    m.status,
                    GroupReplyStatus::Queued
                        | GroupReplyStatus::Sending
                        | GroupReplyStatus::Streaming
                        | GroupReplyStatus::WaitingApproval
                )
            });
            if in_flight {
                return PullStats::skip();
            }
            let last_ts = g
                .messages
                .iter()
                .map(|m| m.created_at_ms)
                .max()
                .unwrap_or(0);
            let mut by_member: HashMap<String, String> = HashMap::new();
            for m in g.messages.iter().rev() {
                if let (Some(s), Some(rid)) = (m.sender.as_ref(), m.remote_id.as_ref()) {
                    by_member
                        .entry(s.uuid.clone())
                        .or_insert_with(|| rid.clone());
                }
            }
            let bindings: Vec<(AccountKey, String)> = g
                .thread_bindings
                .iter()
                .filter(|b| !b.thread_url.trim().is_empty())
                .filter(|b| {
                    !b.member.provider_id.is_pickle()
                        && (b.member.provider_id.is_muse()
                            || b.member.provider_id.is_hark()
                            || b.member.provider_id.is_cue()
                            || b.member.provider_id.is_dot()
                            || b.member.provider_id.is_xiaodou())
                })
                // V1.1.22（第 8 项）：Cue 成员只认「专属群会话」——binding 的 session 必须等于该成员自己的
                // Cue 角色/群专属 Agent profile 的 session_uid；旧版兜底写脏成 1v1 单聊会话的绑定直接跳过，
                // 绝不把 Cue 单聊里的回复拉进群聊（Hark muse工作群 串台根因之一）。
                .filter(|b| {
                    if b.member.provider_id.is_cue() {
                        Self::is_valid_group_cue_binding_locked(&locked, g, &b.member, &b.thread_url)
                    } else {
                        true
                    }
                })
                .map(|b| (b.member.clone(), b.thread_url.clone()))
                .collect();
            let cleared_at_ms = crate::cache_guard::cleared_at_ms(
                &locked.app_data_dir,
                &crate::cache_guard::group_watermark_key(group_id),
            );
            let tombstones: HashSet<String> =
                locked.local_deleted_message_ids.iter().cloned().collect();
            (
                bindings,
                last_ts,
                by_member,
                true,
                cleared_at_ms,
                tombstones,
            )
        };
        if !group_alive || bindings.is_empty() {
            return PullStats {
                chat_alive: group_alive,
                ..PullStats::default()
            };
        }
        let floor_ms = effective_floor_ms(force_all, window_override_ms, now_ms());
        // 清空水位线：默认（自动轮询 / 立即同步 / 最近 3 天）跳过清空前的旧消息；仅强制覆盖同步放行。
        let cleared_cutoff_ms = if force_all { 0 } else { cleared_at_ms };
        // V1.1.14：群聊同样 —— 手动「↻ 同步」强制 floor_ms 全量窗口，自动轮询沿用增量窗口
        let effective_since = effective_pull_since_ms(reason, last_ts, floor_ms);
        let mut collected: Vec<(AccountKey, String, RemoteCandidate)> = Vec::new();
        let mut rate_limited = false;
        let mut any_failed = false;
        for (member, thread_url) in bindings {
            let base = base_account_key(&member);
            let ctx = {
                let locked = self.inner.lock().await;
                let Some(acc) = locked
                    .store
                    .accounts
                    .iter()
                    .find(|a| a.provider_id == base.provider_id && a.uuid == base.uuid)
                else {
                    continue;
                };
                if acc.auth_state != AuthState::Authenticated {
                    continue;
                }
                let proxy = match Self::resolve_account_effective_proxy(&locked.store, acc) {
                    Ok(p) => p,
                    Err(_) => continue,
                };
                let tz = acc.timezone.clone().filter(|t| !t.trim().is_empty());
                let dot_profile_dir = locked.app_data_dir.join("profiles").join(&base.uuid);
                let alias = if acc.alias.trim().is_empty() {
                    acc.provider_id.as_str().to_string()
                } else {
                    acc.alias.clone()
                };
                (proxy, tz, dot_profile_dir, alias)
            };
            let (proxy, tz, dot_profile_dir, alias) = ctx;
            let cookie = self
                .read_protocol_cookie_header_for_key(app, &base)
                .await
                .unwrap_or_default();
            if cookie.trim().is_empty() && !base.provider_id.is_dot() {
                continue;
            }
            // V1.1.13：该 Muse 成员正处于 429 冷却期或正在发消息/等回复时，本轮静默跳过不抢隧道
            if base.provider_id.is_muse() && crate::protocol_muse::muse_background_blocked(&cookie)
            {
                continue;
            }
            let dot_meta = if base.provider_id.is_dot() {
                crate::protocol_dot::extract_dot_room_id_from_thread_url(Some(thread_url.as_str()))
                    .map(|rid| crate::protocol_dot::DotFollowupMeta {
                        room_id: rid,
                        sent_msg_id: last_remote_by_member.get(&base.uuid).cloned(),
                        sent_req_id: String::new(),
                        dot_member_user_ids: std::collections::HashSet::new(),
                        baseline_msg_ids: std::collections::HashSet::new(),
                        initial_remote_ids: Vec::new(),
                    })
            } else {
                None
            };
            let (cands, rl, failed) = self
                .fetch_direct_remote_candidates(
                    &base,
                    proxy.as_ref(),
                    &cookie,
                    tz.as_deref(),
                    Some(thread_url.as_str()),
                    &dot_profile_dir,
                    dot_meta.as_ref(),
                    effective_since,
                )
                .await;
            if rl {
                rate_limited = true;
            }
            if failed {
                any_failed = true;
            }
            for c in cands {
                if c.role == "assistant" {
                    collected.push((base.clone(), alias.clone(), c));
                }
            }
        }
        if rate_limited || (any_failed && collected.is_empty()) {
            let mut ps = poller_state().lock().unwrap_or_else(|e| e.into_inner());
            let book = ps.books.entry(ck.clone()).or_default();
            book.fail_streak = book.fail_streak.saturating_add(1);
            let wait = if rate_limited {
                30_000u64
                    .saturating_mul(1u64 << (book.fail_streak.min(5) as u32 - 1))
                    .min(600_000)
            } else {
                15_000u64
                    .saturating_mul(book.fail_streak.min(4) as u64)
                    .min(120_000)
            };
            book.backoff_until_ms = now_ms().saturating_add(wait);
            return PullStats {
                rate_limited,
                failed: true,
                chat_alive: true,
                ..PullStats::default()
            };
        } else {
            let mut ps = poller_state().lock().unwrap_or_else(|e| e.into_inner());
            let book = ps.books.entry(ck.clone()).or_default();
            book.fail_streak = 0;
            book.backoff_until_ms = 0;
        }
        if collected.is_empty() {
            return PullStats {
                chat_alive: true,
                ..PullStats::default()
            };
        }
        let mut prepared: Vec<(AccountKey, String, RemoteCandidate)> = Vec::new();
        for (member, alias, mut c) in collected {
            if c.media.is_empty() {
                c.text = crate::protocol_client::strip_internal_widget_tags(&c.text);
            } else {
                let (clean_text, cached) = self
                    .process_reply_text_and_media_ex(
                        c.text.clone(),
                        c.media.clone(),
                        &member.provider_id,
                        None,
                        "",
                        force_all,
                    )
                    .await;
                c.text = clean_text;
                c.media = cached;
            }
            if c.text.trim().is_empty() && c.media.is_empty() {
                continue;
            }
            prepared.push((member, alias, c));
        }
        if prepared.is_empty() {
            return PullStats {
                chat_alive: true,
                ..PullStats::default()
            };
        }
        let mut stats = PullStats {
            chat_alive: true,
            ..PullStats::default()
        };
        let mut to_emit: Option<ManagerSnapshot> = None;
        let mut new_texts: Vec<String> = Vec::new();
        {
            let mut locked = self.inner.lock().await;
            let Some(g) = locked
                .store
                .group_chats
                .iter_mut()
                .find(|g| g.id == group_id)
            else {
                return PullStats::dead();
            };
            let floor_check = effective_floor_ms(force_all, window_override_ms, now_ms());
            let mut appended = false;
            for (member, alias, c) in prepared {
                if c.created_ms > 0 && c.created_ms < floor_check {
                    continue;
                }
                // V1.1.16（第 11 项）：清空水位线 —— 清空前的旧消息默认绝不捞回
                if cleared_cutoff_ms > 0 && c.created_ms > 0 && c.created_ms <= cleared_cutoff_ms {
                    continue;
                }
                let norm_cand = norm_text(&c.text);
                if let Some(ref rid) = c.remote_id {
                    if g.messages
                        .iter()
                        .any(|m| m.remote_id.as_deref() == Some(rid.as_str()))
                    {
                        continue;
                    }
                }
                // 同一成员 + 同角色 + 规范化正文完全相同视为重复
                let dup = !norm_cand.is_empty()
                    && g.messages.iter().any(|m| {
                        m.role == "assistant"
                            && m.sender.as_ref().is_some_and(|s| {
                                s.provider_id == member.provider_id && s.uuid == member.uuid
                            })
                            && norm_text(&m.content) == norm_cand
                    });
                if dup {
                    continue;
                }
                // 兜底/半截正文原地补全为远端全文
                let replace_idx = g.messages.iter().rposition(|m| {
                    m.role == "assistant"
                        && m.sender.as_ref().is_some_and(|s| {
                            s.provider_id == member.provider_id && s.uuid == member.uuid
                        })
                        && (m.content.trim() == crate::protocol_client::DELIVERED_NO_REPLY_TEXT
                            || is_partial_or_stub(&m.content))
                });
                if let Some(ri) = replace_idx {
                    let m = &mut g.messages[ri];
                    let norm_old = norm_text(&m.content);
                    if norm_old.is_empty()
                        || norm_cand.starts_with(&norm_old)
                        || is_partial_or_stub(&m.content)
                    {
                        m.content = c.text.clone();
                        if !c.media.is_empty() {
                            m.media = c.media.clone();
                        }
                        if c.remote_id.is_some() {
                            m.remote_id = c.remote_id.clone();
                        }
                        m.status = GroupReplyStatus::Done;
                        m.error = None;
                        m.stage_label = None;
                        appended = true;
                        stats.added_assistant += 1;
                        new_texts.push(m.content.clone());
                        continue;
                    }
                }
                let msg_id = match c.remote_id.as_deref() {
                    Some(rid) => format!("{}-gfu-{rid}", member.provider_id.as_str()),
                    None => format!(
                        "{}-gfu-{}",
                        member.provider_id.as_str(),
                        uuid::Uuid::new_v4().hyphenated()
                    ),
                };
                if g.messages.iter().any(|m| m.id == msg_id) {
                    continue;
                }
                // V1.1.23（第 1 项）：自动轮询 / 立即同步 / 最近 3 天一律遵守删除墓碑；只有「强制覆盖同步」放行
                if !force_all
                    && crate::session_manager::tombstone_contains(
                        &tombstones,
                        &msg_id,
                        c.remote_id.as_deref(),
                    )
                {
                    continue;
                }
                let new_msg = GroupChatMessage {
                    id: msg_id,
                    role: "assistant".to_string(),
                    sender: Some(member.clone()),
                    sender_name: alias,
                    content: c.text.clone(),
                    created_at_ms: if c.created_ms > 0 {
                        c.created_ms
                    } else {
                        now_ms()
                    },
                    status: GroupReplyStatus::Done,
                    targets: Vec::new(),
                    error: None,
                    stage_label: None,
                    hop_depth: 0,
                    auto_routed_channel: None,
                    media: c.media.clone(),
                    pending_approval: None,
                    remote_id: c.remote_id.clone(),
                    note_actions: Vec::new(),
                    reply_to_id: None,
                    task: None,
                };
                insert_msg_causal(&mut g.messages, new_msg);
                appended = true;
                stats.added_assistant += 1;
                new_texts.push(c.text.clone());
            }
            if appended && locked.persist().is_ok() {
                self.mark_store_dirty();
                to_emit = Some(Self::snapshot_from_locked(&locked));
            }
        }
        if let Some(snap) = to_emit {
            self.emit_snapshot(app, &snap);
        }
        if let Some(text) = new_texts.last() {
            let preview = Self::format_notification_preview(text, false, false);
            self.notify_ai_reply(
                app,
                "group",
                "群聊".to_string(),
                preview,
                None,
                None,
                Some(group_id.to_string()),
            )
            .await;
        }
        stats
    }
}

/// 供 lib.rs 命令调用：手动「立刻与网页同步拉取」一个协议群聊
pub(crate) async fn refresh_group_chat_incremental_cmd(
    mgr: &Arc<SessionManager>,
    app: &AppHandle,
    group_id: &str,
    window_override_ms: Option<u64>,
    force_restore_all: bool,
) -> Result<serde_json::Value, String> {
    let stats = mgr
        .proto_pull_group(app, group_id, PullReason::Manual, window_override_ms, force_restore_all)
        .await;
    let added = stats.added_assistant + stats.added_user;
    Ok(serde_json::json!({
      "added": added,
      "addedAssistant": stats.added_assistant,
      "addedUser": stats.added_user,
      "rateLimited": stats.rate_limited,
      "failed": stats.failed,
      "skipped": stats.skipped,
      "chatAlive": stats.chat_alive,
      "message": if stats.skipped {
        "正在同步中或刚刚已同步过，请稍后再试".to_string()
      } else if stats.rate_limited {
        if stats.rate_limit_wait_secs > 0 {
          format!("Muse 限流冷却中（约 {} 秒后可重试）", stats.rate_limit_wait_secs)
        } else {
          "对方接口限流（HTTP 429），已自动退避，请稍后再试".to_string()
        }
      } else if stats.failed && added == 0 {
        "拉取失败（登录态或网络异常），请检查账号状态后重试".to_string()
      } else if added > 0 {
        "已同步，新增消息".to_string()
      } else if !stats.chat_alive {
        "未找到该群聊".to_string()
      } else {
        "已与网页端同步，无新消息".to_string()
      },
    }))
}

/// 供 lib.rs 命令调用：手动「立刻与网页同步拉取」一个协议单聊（绕过轮询间隔，统一走 proto_pull_chat）
pub(crate) async fn refresh_direct_chat_incremental_cmd(
    mgr: &Arc<SessionManager>,
    app: &AppHandle,
    provider_id: &str,
    uuid: &str,
    window_override_ms: Option<u64>,
    force_restore_all: bool,
) -> Result<serde_json::Value, String> {
    let pid = ProviderId::parse(provider_id).ok_or_else(|| "无效的服务标识".to_string())?;
    if pid.is_pickle() {
        return Err("该会话不支持拉取同步".to_string());
    }
    let uuid_norm = normalize_uuid(uuid).ok_or_else(|| "无效的账号 UUID".to_string())?;
    let key = AccountKey {
        provider_id: pid,
        uuid: uuid_norm,
    };
    let stats = mgr
        .proto_pull_chat(
            app,
            &key,
            PullReason::Manual,
            None,
            None,
            None,
            window_override_ms,
            force_restore_all,
        )
        .await;
    let added = stats.added_assistant + stats.added_user;
    Ok(serde_json::json!({
      "added": added,
      "addedAssistant": stats.added_assistant,
      "addedUser": stats.added_user,
      "rateLimited": stats.rate_limited,
      "failed": stats.failed,
      "skipped": stats.skipped,
      "chatAlive": stats.chat_alive,
      "message": if stats.skipped {
        "正在同步中或刚刚已同步过，请稍后再试".to_string()
      } else if stats.rate_limited {
        if stats.rate_limit_wait_secs > 0 {
          format!("Muse 限流冷却中（约 {} 秒后可重试）", stats.rate_limit_wait_secs)
        } else {
          "对方接口限流（HTTP 429），已自动退避，请稍后再试".to_string()
        }
      } else if stats.failed && added == 0 {
        "拉取失败（登录态或网络异常），请检查账号状态后重试".to_string()
      } else if added > 0 {
        "已同步，新增消息".to_string()
      } else if !stats.chat_alive {
        "未找到对应会话或账号未登录".to_string()
      } else {
        "已与网页端同步，无新消息".to_string()
      },
    }))
}

/// 供 lib.rs 命令调用：保存主动轮询设置
pub(crate) async fn save_protocol_poll_settings_cmd(
    mgr: &Arc<SessionManager>,
    enabled: bool,
    interval_secs: u64,
) -> Result<serde_json::Value, String> {
    let interval = interval_secs.clamp(60, 900);
    let mut locked = mgr.inner.lock().await;
    locked.store.settings.protocol_poll_enabled = enabled;
    locked.store.settings.protocol_poll_interval_secs = interval;
    locked
        .persist()
        .map_err(|e| format!("保存主动轮询设置失败：{e}"))?;
    Ok(serde_json::json!({ "enabled": enabled, "intervalSecs": interval }))
}

/// V1.1.13 追加（1:1 复刻真网页版 Muse）：同步「当前屏幕可见槽位里正在展示的 Muse 账号」——
/// 这些账号的 Noise WS 复用通道持续保活不回收（切走/关闭/不在屏幕立即恢复 150s 空闲回收）。
pub(crate) async fn set_onscreen_muse_accounts_cmd(
    mgr: &Arc<SessionManager>,
    app: &AppHandle,
    uuids: Vec<String>,
) -> Result<serde_json::Value, String> {
    let mut tags: Vec<String> = Vec::new();
    for uuid in uuids.into_iter().take(8) {
        let clean = normalize_uuid(&uuid).unwrap_or_else(|| uuid.trim().to_string());
        if clean.is_empty() {
            continue;
        }
        let key = AccountKey {
            provider_id: ProviderId::muse(),
            uuid: clean,
        };
        if let Ok(cookie) = mgr.read_protocol_cookie_header_for_key(app, &key).await {
            let tag = crate::protocol_muse::muse_cookie_tag(&cookie);
            if !tag.is_empty() && !tags.contains(&tag) {
                tags.push(tag);
            }
        }
    }
    let count = tags.len();
    crate::protocol_muse::set_onscreen_muse_tags(tags);
    Ok(serde_json::json!({ "onscreenMuseCount": count }))
}

/// V1.1.14：聊天拉取起点计算（纯函数，便于单测）。
/// - 手动点击「↻ 同步」(PullReason::Manual)：强制使用 3 天前窗口 floor_ms（依靠既有去重与因果排序保证零重复、不倒挂）；
/// - 自动后台轮询：使用 max(last_ts, floor_ms)。
fn effective_pull_since_ms(reason: PullReason, last_ts: u64, floor_ms: u64) -> u64 {
    match reason {
        PullReason::Manual => floor_ms,
        _ => last_ts.max(floor_ms),
    }
}

#[cfg(test)]
mod pull_window_tests {
    use super::*;

    #[test]
    fn manual_uses_three_day_floor_even_when_last_ts_is_recent() {
        let now = 1_700_000_000_000u64;
        let floor = now - 3 * 86_400_000;
        // 用户刚在本地发过消息 → last_ts 接近 now
        assert_eq!(
            effective_pull_since_ms(PullReason::Manual, now - 1_000, floor),
            floor
        );
        // 即便 last_ts 早于 floor，手动也用 floor
        assert_eq!(
            effective_pull_since_ms(PullReason::Manual, floor - 99_000, floor),
            floor
        );
    }

    #[test]
    fn auto_uses_last_ts_when_newer_than_floor() {
        let now = 1_700_000_000_000u64;
        let floor = now - 3 * 86_400_000;
        let last = now - 60_000;
        assert_eq!(
            effective_pull_since_ms(PullReason::Proactive, last, floor),
            last
        );
        assert_eq!(
            effective_pull_since_ms(PullReason::Proactive, floor - 5_000, floor),
            floor
        );
    }

    #[test]
    fn normal_sync_never_exceeds_three_day_cap() {
        let now = 1_700_000_000_000u64;
        let floor3 = now - PULL_WINDOW_CAP_MS;
        // 仅「立即同步」（window=None）与「最近 3 天」：严守 3 天硬上限
        assert_eq!(effective_floor_ms(false, None, now), floor3);
        assert_eq!(
            effective_floor_ms(false, Some(PULL_WINDOW_CAP_MS), now),
            floor3
        );
        // 即便旧调用硬塞 7 / 30 天或 0（全部），非强制路径一律收敛为 3 天，不再突破上限
        assert_eq!(
            effective_floor_ms(false, Some(30 * 24 * 3600 * 1000), now),
            floor3
        );
        assert_eq!(effective_floor_ms(false, Some(0), now), floor3);
    }

    #[test]
    fn force_restore_all_is_the_only_way_to_bypass_window_and_tombstones() {
        let now = 1_700_000_000_000u64;
        // 显式 force=true：唯一放行墓碑 / 清空水位线 / 3 天硬限制，floor=0（全部历史）
        assert!(resolve_force_restore_all(true, None));
        assert_eq!(effective_floor_ms(true, None, now), 0);
        // 旧 IPC 兼容：window_ms=Some(0) 旧语义「恢复全部」等价强制覆盖
        assert!(resolve_force_restore_all(false, Some(0)));
        // 普通「最近 3 天」绝不放行墓碑
        assert!(!resolve_force_restore_all(false, Some(PULL_WINDOW_CAP_MS)));
        assert!(!resolve_force_restore_all(false, None));
    }
}
