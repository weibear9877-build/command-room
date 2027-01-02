/**
 * v32.0 light shell — typed wrappers over the existing Tauri `invoke` commands.
 * Every command name here MUST exist in src-tauri/build.rs APP_COMMANDS,
 * capabilities/manager.json and lib.rs generate_handler! (ACL 4-table parity).
 */
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  AccountKey,
  AiReplyNotificationPayload,
  AccountProxyHealthResult,
  BrowserBridgeUpdateResponse,
  CachedMediaPayload,
  CueGroupMembersView,
  DirectUploadAttachment,
  DownloadNoticeEvent,
  FpAccountState,
  FpCacheClearResult,
  FpKernelProgressPayload,
  FpKernelStatus,
  FpKernelUpdateInfo,
  GroupChatMessage,
  InstalledKernelList,
  ManagerSnapshot,
  OldKernelRemoveResult,
  OldKernelScan,
  OptimizeBackgroundResult,
  PickedLocalAttachment,
  ProxyPoolNodeTestProgressPayload,
  ProxyPoolNodeTestResult,
  ProxyTestResult,
  SelfHostedDeviceInfo,
  SubscriptionNode,
  UpdateProgressEvent,
  XiaodouQrPollResult,
  XiaodouQrStartResult,
  AccountProxyLatency,
  FpBrowserUiApplyResult,
  FpBrowserUiPrefsState,
  FpBrowserUiSaveResult,
  FpUiTemplateResult,
  FpWindowLayoutPref,
  FpRunningUuidsEvent,
  MediaCacheFileItem,
  MediaCacheOverview,
  CloudSyncRequestConfig,
  CloudSyncPushResult,
  CloudSyncTestResult,
  CloudSyncConfigQrResult,
  ExportSyncBundleResponse,
  ImportSyncBundleResponse,
  GoogleDriveAuthResult,
  LanSyncShareInfo,
  ScanQrResult,
  CfRoomMeta,
  CfSyncEstimate,
  ChatMediaKinds,
  LoginCookieSyncResult,
  BrowserEnvConfig,
  MobileKernelConfig,
  OfficialPresetFetchResult,
  PickleSmsSendResult,
  PickleEffectiveHeadersResp,
  PickleInviteCheck,
} from "../types";

// V1.1.22（单源核心 alan-core）：全部命令统一经唯一 Tauri 命令 `alan_dispatch` 转发到
// `alan_core::dispatch_with_host`（与 Windows Slint 壳 `alan_core::dispatch` 同一张 245 条命令表）。
const call = <T>(cmd: string, args?: Record<string, unknown>) =>
  invoke<T>("alan_dispatch", { cmd, args: args ?? {} });

// ---------- snapshot / state ----------
export const getManagerState = () => call<ManagerSnapshot>("get_manager_state");
// v38：桌面端返回 null（不再为弹窗开关返回整份快照）；移动端仍返回最新快照。
export const setModalActive = (active: boolean) => call<ManagerSnapshot | null>("set_modal_active", { active });
export const setDesktopDrawerOpen = (open: boolean) => call<void>("set_desktop_drawer_open", { open });
export const setDesktopLeftPaneWidth = (args: {
  width: number;
  topOffset?: number;
  rightInset?: number;
  bottomInset?: number;
  viewportWidth?: number;
  viewportHeight?: number;
  measuredViewport?: boolean;
}) => call<void>("set_desktop_left_pane_width", args);
export const setUiZoom = (zoomPercent: number, persist: boolean) =>
  call<ManagerSnapshot>("set_ui_zoom", { zoomPercent, persist });
export const setAppTheme = (mode: string, effectiveDark: boolean) =>
  call<void>("set_app_theme", { mode, effectiveDark });
export const setAppLanguage = (language: string) => call<void>("set_app_language", { language });
export const dismissNotice = () => call<void>("dismiss_notice");
export const windowControl = (action: string, direction: string | null = null) =>
  call<void>("window_control", { action, direction });
export const openExternalUrl = (url: string) => call<void>("open_external_url", { url });

// ---------- providers / accounts ----------
export const selectProvider = (providerId: string) => call<ManagerSnapshot>("select_provider", { providerId });
export const addAccount = (args: {
  providerId: string;
  alias: string;
  proxyUrl?: string;
  timezone?: string;
  rawCookies?: string;
  proxyPoolId?: string;
  proxyPoolNodeId?: string;
  proxyViaRelay?: boolean;
  /** v35.5：账号级「语言」五档设置（system / proxy / en-US / ja-JP / BCP-47 语言码）。 */
  launchLang?: string;
  /** v39.4：新建账号时一并保存「浏览器环境」（mobile / desktop；不传 = 跟随平台默认）。 */
  browserEnv?: string;
}) => call<ManagerSnapshot>("add_account", args);
export const renameAccount = (args: {
  providerId: string;
  uuid: string;
  alias: string;
  proxyUrl?: string;
  timezone?: string;
  proxyPoolId?: string;
  proxyPoolNodeId?: string;
  proxyViaRelay?: boolean;
  /** v35.5：账号级「语言」五档设置（优先于平台级设置）。 */
  launchLang?: string;
}) => call<ManagerSnapshot>("rename_account", args);
export const removeAccount = (providerId: string, uuid: string) =>
  call<ManagerSnapshot>("remove_account", { providerId, uuid });
export const reloadAccount = (providerId: string, uuid: string) =>
  call<ManagerSnapshot>("reload_account", { providerId, uuid });
export const clearAccountData = (providerId: string, uuid: string) =>
  call<ManagerSnapshot>("clear_account_data", { providerId, uuid });
export const switchAccount = (providerId: string, uuid: string) =>
  call<ManagerSnapshot>("switch_account", { providerId, uuid });
export const reorderAccounts = (providerId: string, orderedUuids: string[]) =>
  call<ManagerSnapshot>("reorder_accounts", { providerId, orderedUuids });
export const copyAccountCookie = (providerId: string, uuid: string) =>
  call<void>("copy_account_cookie", { providerId, uuid });
export const importAccountCookies = (providerId: string, uuid: string, rawCookies: string) =>
  call<ManagerSnapshot>("import_account_cookies", { providerId, uuid, rawCookies });
export const setAccountLightweightChat = (providerId: string, uuid: string, enabled: boolean) =>
  call<ManagerSnapshot>("set_account_lightweight_chat", { providerId, uuid, enabled });
export const prewarmAccount = (providerId: string, uuid: string) =>
  call<void>("prewarm_account", { providerId, uuid }).catch(() => {});
/** v35.1：管理账号与平台 —— 编辑自定义站点（名称 / 短名 / 入口地址 / 允许域名）。 */
export const updateCustomProvider = (args: {
  providerId: string;
  name: string;
  shortName?: string | null;
  entryUrl: string;
  allowedHosts?: string[];
  /** v35.5：编辑表单里的「语言」五档设置（system / proxy / en-US / ja-JP / BCP-47 语言码，随站点名称一起保存）。 */
  launchLang?: string | null;
}) => call<ManagerSnapshot>("update_custom_provider", args);
/** v35.5：逐平台设置「语言」五档（system 跟随系统 / proxy 跟随代理 / en-US / ja-JP / 手填 BCP-47），重启永久保留。 */
export const setProviderLaunchLang = (providerId: string, lang: string) =>
  call<ManagerSnapshot>("set_provider_launch_lang", { providerId, lang });

// ---------- v36：Pickle 协议平台（双登录 + 邀请联动 + 请求头高级设置 + 浏览器环境） ----------
export const sendPickleSmsCode = (uuid: string, phone: string, region?: string) =>
  call<PickleSmsSendResult>("send_pickle_sms_code", { uuid, phone, region: region ?? null });
export const loginPickleSmsCode = (uuid: string, phone: string, code: string) =>
  call<ManagerSnapshot>("login_pickle_sms_code", { uuid, phone, code });
export const startPickleBrowserLogin = (uuid: string) =>
  call<ManagerSnapshot>("start_pickle_browser_login", { uuid });
export const cancelPickleBrowserWaiting = (uuid: string) =>
  call<ManagerSnapshot>("cancel_pickle_browser_waiting", { uuid });
export const importPickleCallbackOrToken = (uuid: string, rawInput: string) =>
  call<ManagerSnapshot>("import_pickle_callback_or_token", { uuid, rawInput });
export const logoutPickleAccount = (uuid: string) =>
  call<ManagerSnapshot>("logout_pickle_account", { uuid });
export const refreshPickleAccountStatus = (uuid: string) =>
  call<ManagerSnapshot>("refresh_pickle_account_status", { uuid });
export const setPickleAccountSettings = (args: {
  uuid: string;
  profile?: string | null;
  headersJson?: string | null;
  invite?: string | null;
  inviteClear?: boolean | null;
  browserEnv?: string | null;
  browserEnvClear?: boolean | null;
}) => call<ManagerSnapshot>("set_pickle_account_settings", args);
export const getPickleEffectiveHeaders = (uuid: string) =>
  call<PickleEffectiveHeadersResp>("get_pickle_effective_headers", { uuid });
export const syncPickleLatestBuild = (uuid: string) =>
  call<ManagerSnapshot>("sync_pickle_latest_build", { uuid });
export const verifyPickleInvite = (uuid: string, input: string) =>
  call<PickleInviteCheck>("verify_pickle_invite", { uuid, input });
export const openPickleInviteWindow = (uuid: string, url?: string | null, mobile?: boolean) =>
  call<ManagerSnapshot>("open_pickle_invite_window", { uuid, url: url ?? null, mobile: mobile ?? false });
export const setProviderBrowserEnv = (providerId: string, config: BrowserEnvConfig) =>
  call<ManagerSnapshot>("set_provider_browser_env", { providerId, configJson: JSON.stringify(config) });
export const setAccountBrowserEnv = (providerId: string, uuid: string, env: string) =>
  call<ManagerSnapshot>("set_account_browser_env", { providerId, uuid, env });
/** v36.1：手机指纹内核集中配置（设置 → 手机指纹内核）。 */
export const getMobileKernelConfig = () => call<MobileKernelConfig>("get_mobile_kernel_config");
export const saveMobileKernelConfig = (config: MobileKernelConfig) =>
  call<MobileKernelConfig>("save_mobile_kernel_config", { config });
export const resetMobileKernelConfig = () => call<MobileKernelConfig>("reset_mobile_kernel_config");
export const fetchMoltskinOfficialPresets = () => call<OfficialPresetFetchResult>("fetch_moltskin_official_presets");
/** v35.2：新增自定义平台（站点名称 / 短名 / HTTPS 入口 / 可选允许域名）→ 立即刷新平台列表。 */
export const addCustomProvider = (args: {
  name: string;
  shortName?: string | null;
  entryUrl: string;
  allowedHosts?: string[];
  /** v35.5：新增自定义平台时的「语言」五档设置。 */
  launchLang?: string;
}) => call<ManagerSnapshot>("add_custom_provider", args);
/** v35.1：管理账号与平台 —— 删除自定义站点（同时移除该站点下的账号条目）。 */
export const deleteCustomProvider = (providerId: string) =>
  call<ManagerSnapshot>("delete_custom_provider", { providerId });
export const triggerQuotaSync = () => call<void>("trigger_quota_sync");
export const resolveUuidConflict = (keepProviderId: string, uuid: string) =>
  call<ManagerSnapshot>("resolve_uuid_conflict", { keepProviderId, uuid });
export const testAccountProxy = (args: {
  providerId: string;
  proxyUrl: string;
  accountUuid?: string | null;
  proxyPoolId?: string | null;
  proxyPoolNodeId?: string | null;
  proxyViaRelay?: boolean;
}) => call<ProxyTestResult>("test_account_proxy", args);
export const checkAccountsProxyHealth = (providerId: string) =>
  call<AccountProxyHealthResult[]>("check_accounts_proxy_health", { providerId });
export const rotateAccountProxySession = (providerId: string, uuid: string) =>
  call<ManagerSnapshot>("rotate_account_proxy_session", { providerId, uuid });
export const pickDownloadDirectory = (currentDirectory: string | null) =>
  call<string | null>("pick_download_directory", { currentDirectory });

// ---------- protocol login flows ----------
export const startCueBrowserLogin = (uuid: string) => call<ManagerSnapshot>("start_cue_browser_login", { uuid });
export const cancelCueBrowserWaiting = (uuid: string) =>
  call<ManagerSnapshot>("cancel_cue_browser_waiting", { uuid });
export const importCueTokenOrCookies = (uuid: string, rawInput: string) =>
  call<ManagerSnapshot>("import_cue_token_or_cookies", { uuid, rawInput });
export const refreshCueAccountStatus = (uuid: string) =>
  call<ManagerSnapshot>("refresh_cue_account_status", { uuid });
export const logoutCueAccount = (uuid: string) => call<ManagerSnapshot>("logout_cue_account", { uuid });
export const syncCueAgents = (uuid: string) => call<ManagerSnapshot>("sync_cue_agents", { uuid });
export const selectCueAgent = (uuid: string, agentUid: string) =>
  call<ManagerSnapshot>("select_cue_agent", { uuid, agentUid });
export const createCueRemoteAgent = (uuid: string, name: string, instruction?: string | null) =>
  call<ManagerSnapshot>("create_cue_remote_agent", { uuid, name, instruction: instruction ?? null });
export const deleteCueCustomRole = (uuid: string, roleId: string) =>
  call<ManagerSnapshot>("delete_cue_custom_role", { uuid, roleId });
export const getCueGroupMembers = (uuid: string, groupId: string) =>
  call<CueGroupMembersView>("get_cue_group_members", { uuid, groupId });
export const addCueGroupMembers = (uuid: string, groupId: string, agentIds: string[]) =>
  call<ManagerSnapshot>("add_cue_group_members", { uuid, groupId, agentIds });
export const removeCueGroupMember = (uuid: string, groupId: string, agentId: string) =>
  call<ManagerSnapshot>("remove_cue_group_member", { uuid, groupId, agentId });
export const renameCueAgentGroup = (uuid: string, groupId: string, name: string) =>
  call<ManagerSnapshot>("rename_cue_agent_group", { uuid, groupId, name });

export const reopenHarkBrowserLogin = (uuid: string) =>
  call<ManagerSnapshot>("reopen_hark_browser_login", { uuid });
export const cancelHarkBrowserWaiting = (uuid: string) =>
  call<ManagerSnapshot>("cancel_hark_browser_waiting", { uuid });

export const startDotBrowserLogin = (uuid: string) => call<ManagerSnapshot>("start_dot_browser_login", { uuid });
export const cancelDotBrowserLogin = (uuid: string) => call<ManagerSnapshot>("cancel_dot_browser_login", { uuid });
export const completeDotOauthCallback = (uuid: string, input: string) =>
  call<ManagerSnapshot>("complete_dot_oauth_callback", { uuid, input });
export const logoutDotAccount = (uuid: string) => call<ManagerSnapshot>("logout_dot_account", { uuid });

export const startGeminiBrowserLogin = (uuid: string) =>
  call<ManagerSnapshot>("start_gemini_browser_login", { uuid });
export const cancelGeminiBrowserLogin = (uuid: string) =>
  call<ManagerSnapshot>("cancel_gemini_browser_login", { uuid });
/** v35.3：「我已登录，同步 Cookie / 切协议」——不重开/不重启浏览器窗口，后台读取 Moltskin 资料目录 Cookie 并探测登录态。 */
export const syncLoginCookiesAndProbe = (providerId: string, uuid: string) =>
  call<LoginCookieSyncResult>("sync_login_cookies_and_probe", { providerId, uuid });

export const startXiaodouQrLogin = (uuid: string) => call<XiaodouQrStartResult>("start_xiaodou_qr_login", { uuid });
export const pollXiaodouQrLogin = (uuid: string, token: string) =>
  call<XiaodouQrPollResult>("poll_xiaodou_qr_login", { uuid, token });
export const sendXiaodouSmsCode = (uuid: string, mobile: string) =>
  call<{ ok?: boolean; message?: string | null; [k: string]: unknown }>("send_xiaodou_sms_code", { uuid, mobile });
export const loginXiaodouSmsCode = (uuid: string, mobile: string, code: string) =>
  call<ManagerSnapshot>("login_xiaodou_sms_code", { uuid, mobile, code });
export const openXiaodouSsoLogin = (uuid: string) => call<ManagerSnapshot>("open_xiaodou_sso_login", { uuid });
export const checkXiaodouLoginStatus = (uuid: string) =>
  call<ManagerSnapshot>("check_xiaodou_login_status", { uuid });
export const logoutXiaodouAccount = (uuid: string) => call<ManagerSnapshot>("logout_xiaodou_account", { uuid });

// ---------- direct chat ----------
export const sendDirectMessage = (args: {
  providerId: string;
  uuid: string;
  content: string;
  attachments?: DirectUploadAttachment[];
}) => call<ManagerSnapshot>("send_direct_message", args);
export const cancelDirectMessage = (providerId: string, uuid: string, msgId: string) =>
  call<ManagerSnapshot>("cancel_direct_message", { providerId, uuid, msgId });
export const retryDirectMessage = (providerId: string, uuid: string, msgId: string) =>
  call<ManagerSnapshot>("retry_direct_message", { providerId, uuid, msgId });
export const resolveDirectApproval = (providerId: string, uuid: string, msgId: string, decision: string) =>
  call<ManagerSnapshot>("resolve_direct_approval", { providerId, uuid, msgId, decision });
export const clearDirectChat = (providerId: string, uuid: string) =>
  call<ManagerSnapshot>("clear_direct_chat", { providerId, uuid });
/** v39.7（第 13 项）：按消息 ID 删除单聊当前对话里的指定消息（只删本机，记入本机已删清单不同步给另一端）。 */
export const deleteDirectMessages = (providerId: string, uuid: string, messageIds: string[]) =>
  call<ManagerSnapshot>("delete_direct_messages", { providerId, uuid, messageIds });
export const switchDirectChatTopic = (providerId: string, uuid: string, topicId: string) =>
  call<ManagerSnapshot>("switch_direct_chat_topic", { providerId, uuid, topicId });
export const deleteDirectChatTopic = (providerId: string, uuid: string, topicId: string) =>
  call<ManagerSnapshot>("delete_direct_chat_topic", { providerId, uuid, topicId });
export const exportChatMarkdown = (filename: string, content: string) =>
  call<{ filename: string; savedPath: string | null; downloadId: number | null }>("export_chat_markdown", {
    filename,
    content,
  });

// ---------- group chat ----------
export const selectGroupChat = (groupId: string) => call<ManagerSnapshot>("select_group_chat", { groupId });
export const createGroupChat = (name: string, members: AccountKey[]) =>
  call<ManagerSnapshot>("create_group_chat", { name, members });
export const updateGroupChat = (groupId: string, name: string, members: AccountKey[]) =>
  call<ManagerSnapshot>("update_group_chat", { groupId, name, members });
export const deleteGroupChat = (groupId: string) => call<ManagerSnapshot>("delete_group_chat", { groupId });
export const sendGroupMessage = (args: {
  groupId: string;
  content: string;
  targetMembers: AccountKey[] | null;
  autoChannels: string[] | null;
  attachments?: DirectUploadAttachment[];
  replyToId?: string | null;
}) => call<ManagerSnapshot>("send_group_message", args);
export const retryGroupMessage = (groupId: string, msgId: string, resumeCommander = false, forceRetry = false) =>
  call<ManagerSnapshot>("retry_group_message", { groupId, msgId, resumeCommander, forceRetry });
export const resolveGroupApproval = (groupId: string, msgId: string, decision: string, inputText?: string | null) =>
  call<ManagerSnapshot>("resolve_group_approval", { groupId, msgId, decision, inputText: inputText ?? null });
export const clearGroupMessages = (groupId: string) => call<ManagerSnapshot>("clear_group_messages", { groupId });
/** v39.7（第 13 项）：按消息 ID 删除群聊里的指定消息（只删本机，记入本机已删清单不同步给另一端）。 */
export const deleteGroupMessages = (groupId: string, messageIds: string[]) =>
  call<ManagerSnapshot>("delete_group_messages", { groupId, messageIds });
/** v39.7（第 13 项）：清空本机已删清单（允许下次同步把本机删掉的账号与消息从另一端补回来）。 */
export const clearLocalDeletedItems = () => call<ManagerSnapshot>("clear_local_deleted_items");
export const startGroupNewTopic = (groupId: string, keepSharedContext: boolean) =>
  call<ManagerSnapshot>("start_group_new_topic", { groupId, keepSharedContext });
export const stopGroupRelay = (groupId: string) => call<ManagerSnapshot>("stop_group_relay", { groupId });
export const syncGroupMessageReply = (groupId: string, msgId: string) =>
  call<ManagerSnapshot>("sync_group_message_reply", { groupId, msgId });
export const updateGroupWorkflow = (args: {
  groupId: string;
  workflowMode: string;
  maxRelayHops: number;
  commander: AccountKey | null;
  crossMemberContext?: boolean;
  allowRelayReturn?: boolean;
}) => call<ManagerSnapshot>("update_group_workflow", args);

// ---------- history / media / attachments ----------
export const loadChatHistory = (owner: string, before: number) =>
  call<GroupChatMessage[]>("load_chat_history", { owner, before });
export const loadCachedMedia = (cacheFile: string, maxBytes?: number) =>
  call<CachedMediaPayload>("load_cached_media", maxBytes ? { cacheFile, maxBytes } : { cacheFile });
export const saveCachedMediaToDownloads = (cacheFile: string, suggestedName: string) =>
  call<string>("save_cached_media_to_downloads", { cacheFile, suggestedName });
export const downloadMediaUrlToDownloads = (args: {
  url: string;
  suggestedName: string;
  providerId: string | null;
  accountUuid: string | null;
}) => call<string>("download_media_url_to_downloads", args);
export const pickLocalAttachmentFiles = (maxCount: number) =>
  call<PickedLocalAttachment[]>("pick_local_attachment_files", { maxCount });
export const readClipboardImage = () => call<PickedLocalAttachment | null>("read_clipboard_image");
export const convertHeicToJpeg = (name: string, dataBase64: string) =>
  call<PickedLocalAttachment | null>("convert_heic_to_jpeg", { name, dataBase64 });

// ---------- notes ----------
export const upsertNote = (args: {
  id: string | null;
  title: string;
  content: string;
  tags: string[];
  pinned: boolean;
  sourceLabel?: string | null;
}) => call<ManagerSnapshot>("upsert_note", args);
export const deleteNote = (noteId: string) => call<ManagerSnapshot>("delete_note", { noteId });
export const exportNoteMarkdown = (noteId: string) =>
  call<{ savedPath: string | null }>("export_note_markdown", { noteId });
export const setAiNoteAccess = (enabled: boolean) => call<ManagerSnapshot>("set_ai_note_access", { enabled });
export const resolveAiNoteAction = (
  scope: "direct" | "group",
  targetId: string,
  msgId: string,
  actionId: string,
  approve: boolean
) => call<ManagerSnapshot>("resolve_ai_note_action", { scope, targetId, msgId, actionId, approve });
export const undoAiNoteAction = (scope: "direct" | "group", targetId: string, msgId: string, actionId: string) =>
  call<ManagerSnapshot>("undo_ai_note_action", { scope, targetId, msgId, actionId });

// ---------- proxy pools ----------
export const saveProxyPool = (args: {
  id: string | null;
  name: string;
  rawProxies: string[];
  timezone: string | null;
  accountKeys: AccountKey[];
  subscriptionUrl: string | null;
  nodeFilter: string | null;
  subscriptionNodes: SubscriptionNode[] | null;
  bypassTun: boolean;
  dynamicRotating: boolean;
  enableIpv6: boolean;
}) => call<ManagerSnapshot>("save_proxy_pool", args);
export const deleteProxyPool = (poolId: string) => call<ManagerSnapshot>("delete_proxy_pool", { poolId });
export const testProxyPool = (args: {
  providerId: string;
  rawProxies: string[];
  subscriptionNodes: SubscriptionNode[] | null;
  bypassTun: boolean;
  enableIpv6: boolean;
}) => call<ProxyPoolNodeTestResult[]>("test_proxy_pool", args);
export const fetchSubscriptionNodes = (source: string) =>
  call<SubscriptionNode[]>("fetch_subscription_nodes", { source });
export const importProxyPoolNodesFile = () =>
  call<SubscriptionNode[] | null>("import_proxy_pool_nodes_file");

// ---------- fingerprint kernel ----------
export const checkFpKernelStatus = () => call<FpKernelStatus>("check_fp_kernel_status");
export const installFpKernel = () => call<FpKernelStatus>("install_fp_kernel");
export const importFpKernelZip = () => call<FpKernelStatus | null>("import_fp_kernel_zip");
export const checkFpKernelUpdate = () => call<FpKernelUpdateInfo>("check_fp_kernel_update");
export const installFpKernelUpdate = (args: { downloadUrl: string; assetName: string; sha256?: string | null }) =>
  call<FpKernelStatus>("install_fp_kernel_update", args);
export const clearFpBrowserCache = () => call<FpCacheClearResult>("clear_fp_browser_cache");
export const scanOldFpKernels = () => call<OldKernelScan>("scan_old_fp_kernels");
export const removeOldFpKernels = () => call<OldKernelRemoveResult>("remove_old_fp_kernels");
export const listFpKernels = () => call<InstalledKernelList>("list_fp_kernels");
export const switchFpKernel = (path: string) => call<InstalledKernelList>("switch_fp_kernel", { path });
export const getFpWindowLayoutPref = () => call<FpWindowLayoutPref>("get_fp_window_layout_pref");
export const setFpWindowLayoutPref = (pref: FpWindowLayoutPref) =>
  call<FpWindowLayoutPref>("set_fp_window_layout_pref", { pref });
export const getFpBrowserUiPrefs = () => call<FpBrowserUiPrefsState>("get_fp_browser_ui_prefs");
export const saveFpBrowserUiPrefs = (overrides: Record<string, unknown>) =>
  call<FpBrowserUiSaveResult>("save_fp_browser_ui_prefs", { overrides });
export const extractFpBrowserUiTemplate = (uuid: string) =>
  call<FpUiTemplateResult>("extract_fp_browser_ui_template", { uuid });
export const applyFpBrowserUiPrefsToAll = () => call<FpBrowserUiApplyResult>("apply_fp_browser_ui_prefs_to_all");
export const getAccountProxyLatencies = (force = false) =>
  call<AccountProxyLatency[]>("get_account_proxy_latencies", force ? { force: true } : undefined);

// ---------- v33.2: running web windows / native drag / protocol media cache management ----------
export const listFpRunningUuids = () => call<string[]>("list_fp_running_uuids");
export const startNativeFileDrag = (cacheFile: string, displayName: string | null) =>
  call<string>("start_native_file_drag", { cacheFile, displayName });
export const cacheMediaUrlToCache = (args: {
  url: string;
  suggestedName: string;
  providerId: string | null;
  accountUuid: string | null;
}) =>
  call<CachedMediaPayload>("cache_media_url_to_cache", {
    url: args.url,
    suggestedName: args.suggestedName,
    providerId: args.providerId,
    accountUuid: args.accountUuid,
  });
export const getMediaCacheOverview = () => call<MediaCacheOverview>("get_media_cache_overview");
export const listMediaCacheFiles = (filter = "all") =>
  call<MediaCacheFileItem[]>("list_media_cache_files", { filter });
export const pickMediaCacheDirectory = () => call<string | null>("pick_media_cache_directory");
export const setMediaCacheDirectory = (newDir: string | null) =>
  call<MediaCacheOverview>("set_media_cache_directory", { newDir });
export const updateMediaCacheLimits = (maxFiles: number, maxSizeMb: number) =>
  call<MediaCacheOverview>("update_media_cache_limits", { maxFiles, maxSizeMb });
export const deleteMediaCacheFiles = (filenames: string[]) =>
  call<MediaCacheOverview>("delete_media_cache_files", { filenames });
export const clearMediaCacheCategory = (category: "image" | "document" | "other" | "all") =>
  call<MediaCacheOverview>("clear_media_cache_category", { category });

// ---------- fingerprint browser windows ----------
export const getFpAccountState = (uuid: string, auth = false) =>
  call<FpAccountState>("get_fp_account_state", { uuid, auth: auth ? true : undefined });
export const rotateFpSeed = (providerId: string, uuid: string, authOnly = false) =>
  call<number>("rotate_fp_seed", { providerId, uuid, authOnly: authOnly ? true : undefined });
export const setFpDetached = (args: {
  uuid: string;
  providerId?: string;
  detached: boolean;
  auth?: boolean;
}) => call<boolean>("set_fp_detached", args);
export const setFpSplitLayout = (args: {
  mode: number;
  viewW: number;
  viewH: number;
  slots: Array<{ uuid: string; x: number; y: number; width: number; height: number }>;
  pinnedUuids: string[];
  singleUuid: string | null;
  singleX: number | null;
  singleY: number | null;
  singleWidth: number | null;
  singleHeight: number | null;
}) => call<void>("set_fp_split_layout", args);
export const setFpAuthView = (args: {
  uuid: string;
  visible: boolean;
  x?: number;
  y?: number;
  width?: number;
  height?: number;
  viewW?: number;
  viewH?: number;
}) => call<void>("set_fp_auth_view", args);
export const ensureFpAccountRunning = (providerId: string, uuid: string, singleScreen = false) =>
  call<boolean>("ensure_fp_account_running", {
    providerId,
    uuid,
    singleScreen: singleScreen ? true : undefined,
  });
export const sleepFpAccount = (uuid: string, releaseSingle = false) =>
  call<boolean>("sleep_fp_account", { uuid, releaseSingle: releaseSingle ? true : undefined });

// ---------- settings / misc ----------
export const updateAppSettings = (args: Record<string, unknown>) =>
  call<ManagerSnapshot>("update_app_settings", args as never);
export const updateBrowserBridgeConfig = (args: {
  enabled: boolean;
  port: number;
  maxAgentSteps: number;
  requireApprovalForSensitive: boolean;
  regenerateToken: boolean;
}) => call<BrowserBridgeUpdateResponse>("update_browser_bridge_config", args);
export const testReplyNotification = (enablePopup: boolean) =>
  call<void>("test_reply_notification", { enablePopup, enableSound: false });
export const optimizeBackgroundChromium = (args: { providerId?: string; providerIds?: string[] }) =>
  call<OptimizeBackgroundResult>("optimize_background_chromium", args);
export const accountListDevices = () =>
  call<{ username: string; devices: SelfHostedDeviceInfo[] }>("account_list_devices");
export const accountRevokeDevice = (deviceId: string) =>
  call<SelfHostedDeviceInfo[]>("account_revoke_device", { deviceId });
export const accountLogout = () => call<ManagerSnapshot>("account_logout");
export const revealDownloadedFile = (downloadId: number) =>
  call<void>("reveal_downloaded_file", { downloadId });

// ---------- v35: sync (Cloudflare Worker realtime / Google Drive / LAN / encrypted backup) ----------
export const cfSyncStart = (url: string, passphrase: string) =>
  call<ManagerSnapshot>("cf_sync_start", { url, passphrase });
export const cfSyncStop = () => call<ManagerSnapshot>("cf_sync_stop");
export const cfSyncSyncNow = () => call<ManagerSnapshot>("cf_sync_sync_now");
export const cfSyncClearRoom = () => call<ManagerSnapshot>("cf_sync_clear_room");
/** v36.2：保存 6 项独立同步内容勾选（推送与拉取共用）；v38：新增图片/附件细分勾选 chatMediaKinds。 */
export const cfSyncSetContent = (content: {
  accountsAndCookies: boolean;
  proxies: boolean;
  settings: boolean;
  groupDefs: boolean;
  chatText: boolean;
  chatMedia: boolean;
  chatMediaKinds?: ChatMediaKinds | null;
}) => call<ManagerSnapshot>("cf_sync_set_content", content);
/** v36.2：云端占用面板（/meta，不含密文）。 */
export const cfSyncRoomMeta = () => call<CfRoomMeta>("cf_sync_room_meta");
/** v36.2：推送前每类内容预估体积。 */
export const cfSyncEstimateSizes = () => call<CfSyncEstimate>("cf_sync_estimate_sizes");

export const exportSyncBundle = (args: {
  passphrase: string;
  includeProxy?: boolean;
  accountKeys?: string[] | null;
  includeFullConfig?: boolean;
}) => call<ExportSyncBundleResponse>("export_sync_bundle", args);
export const importSyncBundle = (args: {
  bundleJson: string;
  passphrase: string;
  includeProxy?: boolean;
  includeFullConfig?: boolean;
}) => call<ImportSyncBundleResponse>("import_sync_bundle", args);

export const startLanSyncShare = (args: {
  passphrase?: string | null;
  includeProxy?: boolean;
  accountKeys?: string[] | null;
  includeFullConfig?: boolean;
}) => call<LanSyncShareInfo>("start_lan_sync_share", args);
export const stopLanSyncShare = () => call<void>("stop_lan_sync_share");
export const pullLanSyncShare = (args: {
  address: string;
  passphrase: string;
  includeProxy?: boolean;
  includeFullConfig?: boolean;
}) => call<ImportSyncBundleResponse>("pull_lan_sync_share", args);
export const scanSyncQrCode = () => call<ScanQrResult>("scan_sync_qr_code");
// v39：iOS 输入框语音听写（连续语音转文字，点一下开始、再点一下 / 点发送停止）。
export const startVoiceDictation = () => call<void>("start_voice_dictation");
export const stopVoiceDictation = () => call<void>("stop_voice_dictation");

export const testCloudSync = (config: CloudSyncRequestConfig) =>
  call<CloudSyncTestResult>("test_cloud_sync", { config });
export const pushCloudSync = (args: {
  config: CloudSyncRequestConfig;
  passphrase: string;
  includeProxy?: boolean;
  accountKeys?: string[] | null;
  includeFullConfig?: boolean;
}) => call<CloudSyncPushResult>("push_cloud_sync", args);
export const pullCloudSync = (args: {
  config: CloudSyncRequestConfig;
  passphrase: string;
  includeProxy?: boolean;
  includeFullConfig?: boolean;
}) => call<ImportSyncBundleResponse>("pull_cloud_sync", args);
export const googleDriveOAuthAuthorize = (clientId: string, clientSecret: string) =>
  call<GoogleDriveAuthResult>("google_drive_oauth_authorize", { clientId, clientSecret });
export const updateCloudSyncConfig = (args: {
  config: CloudSyncRequestConfig;
  syncPassphrase: string;
  autoSyncEnabled: boolean;
  autoPullOnStartup: boolean;
  autoPushOnAuth: boolean;
  autoPullOnResume: boolean;
  autoPushIntervalMins: number;
  autoIncludeProxy: boolean;
  autoIncludeFullConfig?: boolean | null;
}) => call<ManagerSnapshot>("update_cloud_sync_config", args);
export const exportCloudSyncConfigQr = (args: {
  config: CloudSyncRequestConfig;
  syncPassphrase: string;
  autoSyncEnabled: boolean;
  autoPullOnStartup: boolean;
  autoPushOnAuth: boolean;
  autoPullOnResume: boolean;
  autoPushIntervalMins: number;
  autoIncludeProxy: boolean;
}) => call<CloudSyncConfigQrResult>("export_cloud_sync_config_qr", args);
export const importCloudSyncConfigUri = (configUri: string, pullNow?: boolean) =>
  call<ManagerSnapshot>("import_cloud_sync_config_uri", { configUri, pullNow: pullNow ?? true });

// ---------- v39.8: 手动与网页端同步（PullReason::Manual 强制 3 天窗口）+ 主动轮询设置 ----------
export type ChatPullSyncResult = {
  added: number;
  addedAssistant: number;
  addedUser: number;
  rateLimited: boolean;
  failed: boolean;
  skipped: boolean;
  chatAlive: boolean;
  message: string;
};
/** v39.8：手动「↻」立即与网页端同步拉取一个协议单聊（默认 3 天窗口，与后端 Unified Poller 同一套去重 / 因果排序）。
 * V1.1.23：force=true 仅用于红字「强制覆盖同步」（唯一放行删除墓碑与 3 天硬限制）。 */
export const refreshDirectChatIncremental = (
  providerId: string,
  uuid: string,
  windowMs?: number | null,
  force?: boolean
) =>
  call<ChatPullSyncResult>("refresh_direct_chat_incremental", {
    providerId,
    uuid,
    windowMs: windowMs ?? null,
    force: force ?? false,
  });
/** v39.8：手动「↻」立即与网页端同步拉取一个协议群聊（默认 3 天窗口）。 */
export const refreshGroupChatIncremental = (groupId: string, windowMs?: number | null, force?: boolean) =>
  call<ChatPullSyncResult>("refresh_group_chat_incremental", {
    groupId,
    windowMs: windowMs ?? null,
    force: force ?? false,
  });
/** V1.1.23（第 1 项）：「从电脑同步」——从已配置的同步通道（Cloudflare / 云盘 / 自建）拉取电脑端数据并合并。
 * windowMs=null → 立即同步（默认 3 天上限）；force=true 仅用于红字「强制覆盖同步」。 */
export const syncFromPhoneNow = (windowMs?: number | null, force?: boolean) =>
  call<{
    source?: string;
    addedAccounts?: number;
    updatedAccounts?: number;
    importedCookieAccounts?: number;
    message: string;
  }>("sync_from_phone_now", { window_ms: windowMs ?? null, force: force ?? false });
/** v39.8：保存全协议主动消息轮询开关 / 间隔（秒，60–900，默认 150）。 */
export const saveProtocolPollSettings = (enabled: boolean, intervalSecs?: number | null) =>
  call<{ enabled: boolean; intervalSecs: number }>("save_protocol_poll_settings", {
    enabled,
    intervalSecs: intervalSecs ?? null,
  });
/** v39.8：同步当前屏幕可见的 Muse 账号（在屏账号的复用隧道持续保活，切走后恢复 150s 空闲回收）。 */
export const setOnscreenMuseAccounts = (uuids: string[]) =>
  call<{ onscreenMuseCount: number }>("set_onscreen_muse_accounts", { uuids });

// ---------- V1.1.23（第 5 项）：内置纯协议隔离邮箱（Outlook / Gmail / 自定义 IMAP） ----------
export type MailAccount = {
  id: string;
  provider: string;
  email: string;
  alias?: string;
  proxyUrl?: string;
  authKind?: string;
  clientId?: string;
  fpSeed?: number;
  createdAt?: number;
  lastSyncAt?: number;
  lastError?: string;
  lastUid?: number;
  unread?: number;
  connected?: boolean;
  imapHost?: string;
  imapPort?: number;
  smtpHost?: string;
  smtpPort?: number;
};
export type MailSummary = {
  uid: number;
  from: string;
  fromAddr: string;
  subject: string;
  dateMs: number;
  dateText: string;
  body: string;
  code: string;
  unread?: boolean;
  messageId?: string;
  folder?: string;
};
export const mailListAccounts = () => call<{ accounts: MailAccount[] }>("mail_list_accounts");
export const mailAddAccount = (args: {
  provider: string;
  email?: string;
  alias?: string;
  proxyUrl?: string;
  authKind?: string;
  clientId?: string;
  clientSecret?: string;
}) => call<{ account: MailAccount; accounts: MailAccount[] }>("mail_add_account", args);
export const mailAddCustomAccount = (args: {
  email: string;
  alias?: string;
  proxyUrl?: string;
  imapHost: string;
  imapPort?: number;
  smtpHost: string;
  smtpPort?: number;
}) =>
  call<{ account: MailAccount; accounts: MailAccount[] }>("mail_add_custom_account", args);
export const mailConnectAppPassword = (id: string, password: string) =>
  call<{ ok: boolean; accounts: MailAccount[] }>("mail_connect_app_password", { id, password });
export const mailRemoveAccount = (id: string) =>
  call<{ accounts: MailAccount[] }>("mail_remove_account", { id });
export const mailRenameAccount = (id: string, alias: string) =>
  call<{ account: MailAccount; accounts: MailAccount[] }>("mail_rename_account", { id, alias });
export const mailListMessages = (id: string) =>
  call<{ messages: MailSummary[] }>("mail_list_messages", { id });
export const mailRefresh = (id: string, onlyNew?: boolean) =>
  call<{ messages: MailSummary[]; newCount: number; newItems: MailSummary[]; accounts: MailAccount[] }>(
    "mail_refresh",
    { id, onlyNew: onlyNew ?? false }
  );
export const mailMarkRead = (id: string, uid: number) =>
  call<{ messages: MailSummary[] }>("mail_mark_read", { id, uid });
export const mailMarkAllRead = (id: string) =>
  call<{ messages: MailSummary[] }>("mail_mark_all_read", { id });
export const mailSend = (args: {
  id: string;
  to: string;
  subject?: string;
  body: string;
  inReplyTo?: string;
}) => call<{ ok: boolean }>("mail_send", args);
export const mailPullFromComputer = () =>
  call<{ source?: string; accounts: number; secrets: number; message: string }>("mail_pull_from_computer");

// ---------- events ----------
type EventMap = {
  "manager-state-changed": ManagerSnapshot;
  "manager-stream-text": [string, string, string];
  "download-event": DownloadNoticeEvent;
  "fp-layout-resync": { uuid: string };
  "fp-auth-redocked": { uuid: string };
  "fp-kernel-progress": FpKernelProgressPayload;
  "fp-proxy-latency": { ts: number; force?: boolean; source?: string };
  "fp-running-changed": FpRunningUuidsEvent;
  "proxy-pool-node-test": ProxyPoolNodeTestProgressPayload;
  "update-progress": UpdateProgressEvent;
  // v39：iOS 输入框语音听写（连续识别，点一下开始 / 再点一下停止）。
  "voice-dictation-text": { text: string; isFinal?: boolean };
  "voice-dictation-state": { listening: boolean; error?: string | null };
  "ai-reply-notify": AiReplyNotificationPayload;
  "notification-open-target": {
    kind: string;
    providerId: string | null;
    accountUuid: string | null;
    groupId: string | null;
  };
};

export function onEvent<K extends keyof EventMap>(
  name: K,
  handler: (payload: EventMap[K]) => void
): Promise<UnlistenFn> {
  return listen<EventMap[K]>(name, (ev) => handler(ev.payload));
}
