export type ProviderId = string;
export type AuthState = "unknown" | "authenticated" | "logged_out";
export type ThemeMode = "system" | "light" | "dark";

export interface AccountKey {
  providerId: ProviderId;
  uuid: string;
}

export interface ProviderInfo {
  id: ProviderId;
  name: string;
  shortName: string;
  enabled: boolean;
  statusText: string;
  entryUrl: string;
  homepageUrl: string;
  callbackOrigins: string[];
  verifiedMethods: string[];
  isCustom?: boolean;
  /** v35.4：该平台允许的域名（内置平台只读展示用）。 */
  allowedHosts?: string[];
}

export type CloudSyncProvider =
  | "webdav"
  | "http"
  | "cloudflare"
  | "github_gist"
  | "self_hosted"
  | "google_drive";

export interface SelfHostedSyncStatus {
  connected: boolean;
  connecting: boolean;
  latestSeq: number;
  lastError: string | null;
}

/** v38：聊天图片与附件的 9 个细分类型勾选（缺省 / 旧配置视为全开，向后兼容）。 */
export interface ChatMediaKinds {
  image: boolean;
  video: boolean;
  audio: boolean;
  word: boolean;
  ppt: boolean;
  excel: boolean;
  pdf: boolean;
  archive: boolean;
  other: boolean;
}

/** v36.2：Cloudflare 同步 6 项独立内容勾选（推送与拉取共用同一套持久化选择）；v38：新增图片/附件细分勾选。 */
export interface SyncContentSelection {
  accountsAndCookies: boolean;
  proxies: boolean;
  settings: boolean;
  groupDefs: boolean;
  chatText: boolean;
  chatMedia: boolean;
  /** v38：图片 / 视频 / 音频 / Word / PPT / Excel / PDF / 压缩包 / 其他附件（缺省 = 全开）。 */
  chatMediaKinds?: ChatMediaKinds | null;
}

/** v36.2：云端占用面板数据（GET /meta，不含密文）。 */
export interface CfRoomMeta {
  hasSnapshot: boolean;
  totalBytes: number;
  ciphertextLength: number;
  totalChars: number;
  chunkCount: number;
  chunkChars: number;
  generation: number;
  updatedAt: number;
  deviceId: string;
  deviceName: string;
  platform: string;
  uploadInProgress?: boolean;
}

/** v36.2：推送前每类内容预估体积（字节）。 */
export interface CfSyncEstimate {
  accountsAndCookies: number;
  proxies: number;
  settings: number;
  groupDefs: number;
  chatText: number;
  chatMedia: number;
  /** v38：图片 / 视频 / 音频 / Word / PPT / Excel / PDF / 压缩包 / 其他附件 的预估字节数。 */
  mediaImage: number;
  mediaVideo: number;
  mediaAudio: number;
  mediaWord: number;
  mediaPpt: number;
  mediaExcel: number;
  mediaPdf: number;
  mediaArchive: number;
  mediaOther: number;
  totalBytes: number;
  chunkCount: number;
  chunkChars: number;
}

/** v35：Cloudflare Worker 实时同步（Windows / iOS 通用）持久化配置。 */
export interface CfSyncConfig {
  enabled: boolean;
  url: string;
  passphrase: string;
  /** v36.2：6 项独立内容勾选（缺省 = 全开，与旧版行为一致）。 */
  content?: SyncContentSelection;
}

/** v35：Cloudflare Worker 实时同步运行状态。 */
export interface CfSyncStatus {
  enabled: boolean;
  connecting: boolean;
  connected: boolean;
  roomId: string;
  lastSyncAtMs: number;
  lastRemoteExportedAtMs: number;
  lastPushAtMs: number;
  lastError?: string | null;
}

/** v35：云端同步请求配置（与后端 CloudSyncRequestConfig 对应）。 */
export interface CloudSyncRequestConfig {
  provider: CloudSyncProvider;
  url?: string;
  username?: string;
  password?: string;
  filename?: string | null;
  authHeaderName?: string;
  authToken?: string;
  gistId?: string;
  slotId?: string;
  syncRealtimeEnabled?: boolean;
  gdriveClientId?: string;
  gdriveClientSecret?: string;
  gdriveRefreshToken?: string;
}

export interface GoogleDriveAuthResult {
  refreshToken: string;
  email?: string | null;
  message: string;
}

export interface SelfHostedDeviceInfo {
  deviceId: string;
  deviceName: string;
  platform: string;
  createdAtMs: number;
  lastSeenMs: number;
  current: boolean;
}

export interface BrowserBridgeConfig {
  enabled: boolean;
  port: number;
  token: string;
  maxAgentSteps: number;
  requireApprovalForSensitive: boolean;
}

export interface BrowserBridgeStatus {
  supported: boolean;
  enabled: boolean;
  running: boolean;
  port: number;
  connectedClients: number;
  lastError: string | null;
  extensionDir: string | null;
}

export interface BrowserBridgeUpdateResponse {
  snapshot: ManagerSnapshot;
  status: BrowserBridgeStatus;
}

export type ImChannelKind = "wechat_ilink" | "qq_bot";
export type ImChannelTargetKind = "group" | "direct";
export type ImChannelReplyMode = "summary" | "all";

export interface ImChannelConfig {
  id: string;
  name: string;
  kind: ImChannelKind;
  enabled: boolean;
  targetKind: ImChannelTargetKind;
  targetGroupId?: string | null;
  targetAccount?: AccountKey | null;
  replyMode: ImChannelReplyMode;
  allowAllSenders: boolean;
  allowedSenders: string[];
  wechatBaseUrl: string;
  wechatBotToken: string;
  wechatBotId: string;
  wechatUserId: string;
  wechatUpdatesBuf: string;
  qqAppId: string;
  qqClientSecret: string;
  qqSandbox: boolean;
}

export interface ImChannelRuntimeStatus {
  id: string;
  running: boolean;
  connected: boolean;
  stateLabel: string;
  lastError: string | null;
  lastInboundAtMs: number | null;
  lastSenderId: string | null;
  handledCount: number;
}

export interface ImChannelSaveResponse {
  snapshot: ManagerSnapshot;
  statuses: ImChannelRuntimeStatus[];
}

export interface ImWechatQrStartResult {
  qrcode: string;
  qrSvgDataUrl: string;
  qrcodeUrl: string;
  baseUrl: string;
}

export interface ImWechatQrPollResult {
  status: string;
  botToken: string | null;
  botId: string | null;
  userId: string | null;
  baseUrl: string | null;
  message: string | null;
}

export interface WebDavConfig {
  provider?: CloudSyncProvider;
  url: string;
  username: string;
  password: string;
  filename: string;
  authHeaderName?: string;
  authToken?: string;
  gistId?: string;
  slotId?: string;
  autoSyncEnabled?: boolean;
  autoPullOnStartup?: boolean;
  autoPushOnAuth?: boolean;
  autoPullOnResume?: boolean;
  autoPushIntervalMins?: number;
  autoIncludeProxy?: boolean;
  autoIncludeFullConfig?: boolean;
  syncDeviceId?: string;
  syncEventsCursor?: number;
  syncRealtimeEnabled?: boolean;
  syncPassphrase?: string;
  gdriveClientId?: string;
  gdriveClientSecret?: string;
  gdriveRefreshToken?: string;
  lastSyncAtMs?: number;
  lastRemoteExportedAtMs?: number;
  lastSyncStatus?: string;
}

export interface DirectChatTopic {
  id: string;
  title: string;
  threadUrl?: string | null;
  lastRemoteEventId?: string | null;
  updatedAtMs: number;
  messages: GroupChatMessage[];
}

export interface PromptTemplate {
  id: string;
  shortcut: string;
  title: string;
  content: string;
}

export interface CustomProviderRecord {
  id: string;
  name: string;
  shortName: string;
  entryUrl: string;
  allowedHosts: string[];
  createdAtMs: number;
}

export interface NotificationClickTarget {
  kind: "direct" | "group" | "test" | string;
  providerId: string | null;
  accountUuid: string | null;
  groupId: string | null;
}

export interface RelayProxyConfig {
  enabled: boolean;
  poolId?: string | null;
  nodeId?: string | null;
  manualUrl?: string | null;
  bypassTun?: boolean;
  enableIpv6?: boolean;
}

export type ComputerUseApprovalMode = "always_ask" | "auto_gui_ask_shell" | "auto_all";

export interface ComputerUseSettings {
  enabled: boolean;
  approvalMode: ComputerUseApprovalMode;
  maxSteps: number;
  appBlocklist: string[];
  appAllowlist: string[];
  allowRemoteControl?: boolean;
  serializeShellAndFile?: boolean;
  localBrainAgentId?: string | null;
  localBrainAgentKeys?: string[];
}

export interface DesktopQueueStatus {
  busy: boolean;
  activeTool: string | null;
  activeCaller: string | null;
  waitingCount: number;
}

export interface RemoteHostPresence {
  deviceId: string;
  deviceName: string;
  platform: string;
  remoteControlEnabled: boolean;
  hostedAgentIds: string[];
  lastSeenMs: number;
}

export interface DesktopPermissionStatus {
  screenRecording: boolean;
  accessibility: boolean;
  platform: string;
}

export interface DesktopControlProgressPayload {
  active: boolean;
  step: number;
  maxSteps: number;
  action: string;
  targetName: string;
}

export type McpTransportKind = "stdio" | "http";

export interface McpServerConfig {
  id: string;
  name: string;
  enabled: boolean;
  transport: McpTransportKind;
  command: string;
  args: string[];
  url: string;
  bearerToken?: string;
}

export interface LocalMcpServerConfig {
  enabled: boolean;
  port: number;
  token: string;
}

export interface LocalMcpStatus {
  supported: boolean;
  enabled: boolean;
  running: boolean;
  port: number;
  token: string;
  endpoint: string;
  lastError?: string | null;
}

export interface McpDiscoveredToolInfo {
  name: string;
  description: string;
}

export interface McpToolTestResult {
  ok: boolean;
  tools: McpDiscoveredToolInfo[];
  error?: string | null;
}

export type GatewayRoutingStrategy = "round_robin" | "failover";

export interface LocalGatewayPool {
  id: string;
  name: string;
  modelAlias: string;
  enabled: boolean;
  strategy: GatewayRoutingStrategy;
  accountKeys: string[];
}

export interface LocalGatewayConfig {
  enabled: boolean;
  port: number;
  allowLan: boolean;
  apiKey: string;
  pools: LocalGatewayPool[];
}

export interface LocalGatewayStatus {
  supported: boolean;
  enabled: boolean;
  running: boolean;
  port: number;
  allowLan: boolean;
  apiKey: string;
  baseUrl: string;
  lanUrls: string[];
  activePools: number;
  totalRequests: number;
  lastError?: string | null;
}

export interface LocalGatewayPoolTestResult {
  ok: boolean;
  accountLabel?: string | null;
  replyPreview?: string | null;
  latencyMs: number;
  error?: string | null;
}

export interface AppSettings {
  minimizeToTray: boolean;
  preventSleep?: boolean;
  telemetryEnabled?: boolean;
  globalShortcut: string;
  autoApprove: boolean;
  isolateSameProxyKeepAlive: boolean;
  maxWarmDesktopViews?: number;
  idleReclaimMins?: number;
  silentSyncIntervalMins: number;
  enableProtocolTransport?: boolean;
  uiZoomPercent?: number;
  downloadDirectory?: string;
  replyNotificationEnabled?: boolean;
  replySoundEnabled?: boolean;
  replySoundPreset?: string;
  replySoundVolume?: number;
  replySoundCustomName?: string | null;
  replySoundCustomDataUrl?: string | null;
  notifyOnlyWhenBackground?: boolean;
  /** v36.2：本地消息提醒总开关（新回复提示 / 本地通知 / 轻量震动）。 */
  localReplyNotifyEnabled?: boolean;
  aiNoteAccessEnabled?: boolean;
  relayProxy?: RelayProxyConfig;
  webdav?: WebDavConfig;
  browserBridge?: BrowserBridgeConfig;
  computerUse?: ComputerUseSettings;
  imChannels?: ImChannelConfig[];
  mcpServers?: McpServerConfig[];
  localMcp?: LocalMcpServerConfig;
  localGateway?: LocalGatewayConfig;
  providerOrder?: string[];
  translationEngine?: string;
  translationTargetLang?: string;
  translationSecondaryLang?: string;
  translationMuseUuids?: string[];
  domesticDirectEnabled?: boolean;
  domesticDirectRules?: string;
  /** v35：Cloudflare Worker 实时同步配置。 */
  cfSync?: CfSyncConfig;
  /** v35.3：每个平台的「浏览器启动语言」（providerId → "en" | "system"）。未设置的平台走默认：AI 协议平台英文，其他跟随系统。 */
  providerLaunchLang?: Record<string, string>;
  /** v36：每个平台的「浏览器环境」（providerId → 手机预设 / 手动微调）；缺省 = 桌面（默认）*/ 
  providerBrowserEnv?: Record<string, BrowserEnvConfig>;
}

/** v36：平台级「浏览器环境」配置（管理账号与平台 → 浏览器环境）。 */
export interface BrowserEnvConfig {
  mode: "mobile" | "desktop" | string;
  preset?: string | null;
  platform?: string | null;
  webgl?: string | null;
  screen?: string | null;
  concurrency?: number | null;
  memory?: number | null;
  userAgent?: string | null;
}

/** v36.1：手机屏幕规格变体（来自 Moltskin 官方 chromium_presets 的 screen_window_pairs）。 */
export interface MobileScreenVariant {
  /** `--moltskin-screen-metrics`：如 412x915x24@2.625|412x915 */
  screenMetrics: string;
  /** `--window-size`：如 412,915 */
  windowSize: string;
}

/** v36.1：一套手机指纹预设（在「设置 → 手机指纹内核」集中管理）。 */
export interface MobileKernelPreset {
  id: string;
  label: string;
  /** 是否来自 Moltskin-Browser 官方 chromium_presets.py（显示「官方」徽标）。 */
  official: boolean;
  /** 是否内置预设（可「恢复内置默认」找回）。 */
  builtin: boolean;
  /** builtin / official / manual */
  source: string;
  platform: string;
  webglVendor: string;
  webglRenderer: string;
  webgpuVendor: string;
  webgpuArchitecture: string;
  screenMetrics: string;
  windowSize: string;
  concurrency: number;
  memory: number;
  /** 留空 = 自动按 platform 与内核主版本生成官方缩减 UA */
  userAgent: string;
  variants: MobileScreenVariant[];
}

/** v36.1：手机指纹内核集中配置（fp_mobile_kernel.json）。 */
export interface MobileKernelConfig {
  defaultPresetId: string;
  presets: MobileKernelPreset[];
}

/** v36.1：「获取官方推荐」结果（仅用户手动点击时联网读取一次）。 */
export interface OfficialPresetFetchResult {
  presets: MobileKernelPreset[];
  fetchedAtMs: number;
  sourceUrl: string;
  note: string;
}

/** v36：Pickle 协议请求头高级设置（按账号覆盖）。 */
export interface PickleHeaderPair {
  name: string;
  value: string;
}

export interface PickleHeaderAdvanced {
  xClientVersion?: string | null;
  xClientBuild?: string | null;
  userAgent?: string | null;
  acceptLanguage?: string | null;
  extraHeaders?: PickleHeaderPair[];
}

/** v36：Pickle 客户端 Build 按账号锁定。 */
export interface PickleBuildLock {
  iosBuild: string;
  androidBuild: string;
  lockedAtMs: number;
}

export interface PickleHeaderPreviewEntry {
  name: string;
  value: string;
  source: string;
}

export interface PickleEffectiveHeadersResp {
  headers: PickleHeaderPreviewEntry[];
  profile: string;
  effectiveBuild: string;
  latestIosBuild: string;
  latestAndroidBuild: string;
  apiBase: string;
  fetchedAtMs: number;
  lockedAtMs: number;
}

export interface PickleSmsSendResult {
  expiresIn: number;
  region: string;
  message: string;
}

export interface PickleInviteCheck {
  ok: boolean;
  code: string;
  message: string;
  httpStatus?: number | null;
}

export type AppearanceDensity = "comfortable" | "compact";

export interface AppearanceConfig {
  accent: string;
  density: AppearanceDensity;
  reduceMotion: boolean;
  performanceMode: boolean;
}

export interface AiReplyNotificationPayload {
  kind: "direct" | "group" | "alert" | "test";
  title: string;
  body: string;
  providerId: string | null;
  accountUuid: string | null;
  groupId: string | null;
  playSound: boolean;
  showPopup: boolean;
  onlyWhenBackground: boolean;
  windowFocused?: boolean;
}

export interface ProxyTestResult {
  ok: boolean;
  latencyMs: number;
  statusCode: number | null;
  targetHost: string;
  usedProxy: boolean;
  message: string;
  exitIp?: string;
  exitLocation?: string;
  timezone?: string;
  routeLabel?: string;
}

export interface QuotaDetail {
  planLabel: string;
  planValue: string;
  planSubtext: string | null;
  planUsedPercent: number | null;
  extraLabel: string | null;
  extraValue: string | null;
  extraSubtext: string | null;
  extraUsedPercent: number | null;
}

export interface SubscriptionNode {
  id: string;
  name: string;
  protocol: string;
  server: string;
  port: number;
  outbound: unknown;
  enabled: boolean;
}

export interface ProxyPool {
  id: string;
  name: string;
  proxies: string[];
  timezone: string | null;
  subscriptionUrl?: string | null;
  nodeFilter?: string | null;
  subscriptionNodes?: SubscriptionNode[];
  subscriptionUpdatedAtMs?: number | null;
  bypassTun?: boolean;
  dynamicRotating?: boolean;
}

export interface CueAgentProfile {
  agentUid: string;
  sessionUid: string;
  name: string;
  description?: string | null;
  avatarUrl?: string | null;
  /** v31.9：Cue 官方头像类型（ICON_TYPE_URL / ICON_TYPE_CHARACTER）与角色描述符（background/shape/face）。 */
  iconType?: string | null;
  icon?: string | null;
  isManus: boolean;
  isCustom?: boolean;
  isChannel?: boolean;
  rolePrompt?: string | null;
}

/** v31.10：Cue 群成员（GetAgentGroup 响应的 agents 详情）。 */
export interface CueGroupMemberInfo {
  agentId: string;
  name: string;
  email?: string | null;
  iconType?: string | null;
  icon?: string | null;
  sessionUid?: string | null;
  joinedOrder?: number | null;
}

/** v31.10：Cue 群成员管理视图（群名 + 当前成员列表）。 */
export interface CueGroupMembersView {
  groupId: string;
  name: string;
  members: CueGroupMemberInfo[];
}

export interface AccountRecord {
  providerId: ProviderId;
  uuid: string;
  alias: string;
  createdAtMs: number;
  autoAlias: boolean;
  proxyUrl: string | null;
  proxyViaRelay?: boolean;
  proxyPoolId?: string | null;
  proxyPoolNodeId?: string | null;
  proxySessionNonce?: string | null;
  timezone: string | null;
  avatarUrl: string | null;
  quotaText: string | null;
  quotaPercent: number | null;
  quotaDetail: QuotaDetail | null;
  authState: AuthState;
  cookieExpiresAtMs: number | null;
  cookieSessionOnly: boolean;
  lightweightChat?: boolean;
  cueAgents?: CueAgentProfile[];
  activeCueAgentUid?: string | null;
  /** v35.5：账号级「语言」五档设置（None/空 = 跟随平台设置）。 */
  launchLang?: string | null;
  /** v36：账号级「浏览器环境」覆盖：null = 跟随平台默认；"desktop" / "mobile"。 */
  browserEnv?: string | null;
  /** v36：Pickle 客户端画像（按账号独立绑定，绝不自动切换）："ios"（默认）/ "android"。 */
  pickleProfile?: string | null;
  pickleHeaders?: PickleHeaderAdvanced | null;
  pickleInvite?: string | null;
  pickleWaitState?: string | null;
  pickleBuildLock?: PickleBuildLock | null;
  picklePhone?: string | null;
}

export interface ConflictItem {
  uuid: string;
  providers: ProviderId[];
}

export type GroupReplyStatus =
  | "queued"
  | "sending"
  | "streaming"
  | "waiting_approval"
  | "done"
  | "needs_auth"
  | "error";

export interface GroupSharedSkill {
  id: string;
  name: string;
  description: string;
  content: string;
  enabled: boolean;
}

export interface GroupMemberRole {
  member: AccountKey;
  role: string;
  cueAgentUid?: string | null;
  workNote?: string;
  workNoteUpdatedAtMs?: number;
}

export type GroupTaskCardStatus = "todo" | "in_progress" | "blocked" | "done";

export interface TaskDeliverable {
  id: string;
  kind: "file" | "image" | "url" | "text" | string;
  label: string;
  pathOrUrl: string;
  fromMember?: AccountKey | null;
  fromName: string;
  createdAtMs: number;
}

export interface GroupTaskCard {
  id: string;
  title: string;
  status: GroupTaskCardStatus;
  rootUserMsgId?: string | null;
  currentOwner?: AccountKey | null;
  currentOwnerName: string;
  stepLabel: string;
  hopCount: number;
  templateId?: string | null;
  templateStepIndex?: number | null;
  deliverables?: TaskDeliverable[];
  lastError?: string | null;
  createdAtMs: number;
  updatedAtMs: number;
  lastNudgedAtMs?: number | null;
  escalatedAtMs?: number | null;
}

export interface GroupRelayTemplateStep {
  member: AccountKey;
  stagePrompt: string;
  expectedDeliverable: string;
}

export interface GroupRelayTemplate {
  id: string;
  name: string;
  description: string;
  steps: GroupRelayTemplateStep[];
  createdAtMs: number;
  updatedAtMs: number;
}

export interface GroupAutomationConfig {
  stallRemindEnabled: boolean;
  stallRemindMins: number;
  stallEscalateMins: number;
  dndEnabled: boolean;
  dndStart: string;
  dndEnd: string;
  dailyReportEnabled: boolean;
  dailyReportTime: string;
  dailyReportUseBrain: boolean;
  dailyReportPushIm: boolean;
  lastDailyReportDate?: string | null;
}

export type GroupWorkflowMode = "parallel" | "review" | "a2a_relay" | "commander";

export interface GroupThreadBinding {
  member: AccountKey;
  threadUrl: string;
  updatedAtMs: number;
}

export type ExternalAgentKind = "openai_api" | "local_cli";

export interface ExternalAgentRecord {
  id: string;
  kind: ExternalAgentKind;
  name: string;
  baseUrl: string;
  apiKey: string;
  model: string;
  command: string;
  args: string[];
  workdir: string | null;
  createdAtMs: number;
  providerPreset?: string;
  supportsVision?: boolean;
  enableComputerUse?: boolean;
  hostDeviceId?: string | null;
  hostDeviceName?: string | null;
}

export interface SiteAdapterConfig {
  id: string;
  name: string;
  hostPatterns: string[];
  composerSelectors: string[];
  sendButtonSelectors: string[];
  stopButtonSelectors: string[];
  messageListSelectors: string[];
  assistantMessageSelectors: string[];
  newChatSelectors: string[];
  newChatUrl: string | null;
  threadUrlPatterns: string[];
  transientStatusWords: string[];
  chatApiPatterns: string[];
  preferEnterSubmit: boolean;
  asyncAgent?: boolean;
}

export interface SiteAdaptersSnapshot {
  adapters: SiteAdapterConfig[];
  overridePath: string;
  hasOverrides: boolean;
  overrideJson: string;
}

export interface GroupMediaAttachment {
  kind: "image" | "video" | "audio" | "document" | "file" | string;
  url: string;
  mimeType?: string | null;
  name?: string | null;
  localPath?: string | null;
  textPreview?: string | null;
  sizeBytes?: number | null;
  syncBlobSha256?: string | null;
}

export interface CachedMediaPayload {
  filename: string;
  mimeType: string;
  sizeBytes: number;
  dataBase64: string;
  textContent?: string | null;
}

export interface DirectApprovalOption {
  label: string;
  decision: string;
  destructive: boolean;
}

export interface DirectApprovalRequest {
  provider: string;
  approvalId: string;
  conversationId?: string | null;
  dispatchId?: string | null;
  displayHint?: string | null;
  messageRevision?: number | null;
  inputMode?: "password" | "text" | string | null;
  inputPlaceholder?: string | null;
  summary: string;
  options: DirectApprovalOption[];
}

export interface DirectUploadAttachment {
  name: string;
  mimeType: string;
  dataBase64: string;
  size: number;
  localPath?: string;
  extractedText?: string;
}

export interface PickedLocalAttachment {
  name: string;
  mimeType: string;
  size: number;
  isBinary: boolean;
  textContent?: string;
  dataBase64?: string;
  previewDataUrl?: string;
  localPath?: string;
}

export type AiNoteActionKind = "create" | "append" | "replace" | "delete" | "read";

export type AiNoteActionStatus =
  | "executed"
  | "pending_approval"
  | "rejected"
  | "undone"
  | "error";

export interface AiNoteActionRecord {
  id: string;
  kind: AiNoteActionKind;
  status: AiNoteActionStatus;
  noteId?: string | null;
  title: string;
  content?: string;
  tags?: string[];
  pinned?: boolean | null;
  summary?: string | null;
  error?: string | null;
}

export interface GroupChatMessage {
  id: string;
  role: "user" | "assistant" | string;
  sender: AccountKey | null;
  senderName: string;
  content: string;
  createdAtMs: number;
  status: GroupReplyStatus;
  targets: AccountKey[];
  error: string | null;
  stageLabel?: string | null;
  hopDepth?: number;
  autoRoutedChannel?: string | null;
  media?: GroupMediaAttachment[];
  pendingApproval?: DirectApprovalRequest | null;
  noteActions?: AiNoteActionRecord[];
  replyToId?: string | null;
  task?: {
    userMsgId: string;
    kind: "reply" | "a2a_relay" | "commander_plan" | "commander_worker" | "commander_summary";
    submissionUnconfirmed?: boolean;
    dotReceipt?: object;
    awaitDispatch?: boolean;
    hasDispatch?: boolean;
  };
}

export interface GroupChatRecord {
  id: string;
  name: string;
  members: AccountKey[];
  createdAtMs: number;
  messages: GroupChatMessage[];
  sharedContext: string;
  sharedSkills: GroupSharedSkill[];
  memberRoles: GroupMemberRole[];
  workflowMode?: GroupWorkflowMode;
  maxRelayHops?: number;
  commander?: AccountKey | null;
  threadBindings?: GroupThreadBinding[];
  crossMemberContext?: boolean;
  allowRelayReturn?: boolean;
  maxRevisitsPerMember?: number;
  taskCards?: GroupTaskCard[];
  relayTemplates?: GroupRelayTemplate[];
  automation?: GroupAutomationConfig;
}

export interface NoteRecord {
  id: string;
  title: string;
  content: string;
  tags?: string[];
  pinned: boolean;
  sourceLabel?: string | null;
  createdAtMs: number;
  updatedAtMs: number;
}

export interface CueDirectChatRecord {
  providerId?: ProviderId | null;
  accountUuid: string;
  threadUrl?: string | null;
  activeTopicId?: string | null;
  activeTopicTitle?: string | null;
  archivedTopics?: DirectChatTopic[];
  messages: GroupChatMessage[];
}

/** v31.9：Cue 流式回复的「输入中」状态行（按账号 uuid，与每条 Agent 气泡解耦）。 */
export interface CueStreamTyping {
  names: string[];
  anchorMsgId: string;
}

export interface CloudAccountSnapshot {
  loggedIn: boolean;
  serverUrl: string;
  userId: string;
  username: string;
  deviceId: string;
  plan: string;
  planExpiresAtMs: number;
  maxDevices: number;
  loggedInAtMs: number;
  isOfficial: boolean;
}

export interface CloudAccountDevicesResponse {
  username: string;
  plan: string;
  planExpiresAtMs: number;
  maxDevices: number;
  devices: SelfHostedDeviceInfo[];
}

export interface ProLicenseStatusSnapshot {
  enforced: boolean;
  active: boolean;
  mode: "licensed" | "preview" | "locked" | string;
  deviceId: string;
  plan?: string | null;
  subject?: string | null;
  expiresAtMs?: number | null;
  features: string[];
  error?: string | null;
  policyNotice?: string | null;
}

export interface AccountPageError {
  providerId: ProviderId;
  uuid: string;
  message: string;
}

export interface ManagerSnapshot {
  stateVersion?: number;
  platform: string;
  providers: ProviderInfo[];
  accounts: AccountRecord[];
  selectedProviderId: ProviderId;
  activeAccount: AccountKey | null;
  switchingAccount: AccountKey | null;
  warmAccounts: AccountKey[];
  lastCommitted: AccountKey | null;
  pendingCleanup: AccountKey[];
  conflicts: ConflictItem[];
  notice: string | null;
  modalActive: boolean;
  settings: AppSettings;
  globalShortcutActive: boolean;
  globalShortcutError: string | null;
  groupChats: GroupChatRecord[];
  historyStarts?: Record<string, number>;
  activeGroupId: string | null;
  externalAgents: ExternalAgentRecord[];
  cueDirectChats?: CueDirectChatRecord[];
  cueStreamTyping?: Record<string, CueStreamTyping>;
  proxyPools?: ProxyPool[];
  accountErrors?: AccountPageError[];
  cueBrowserWaitingUuid?: string | null;
  harkBrowserWaitingUuid?: string | null;
  dotBrowserWaitingUuid?: string | null;
  dotOauthAuthorizeUrl?: string | null;
  geminiBrowserWaitingUuid?: string | null;
  /** v36：Pickle 谷歌授权（Stytch PKCE）等待中的账号。 */
  pickleBrowserWaitingUuid?: string | null;
  officialRelayUrl?: string | null;
  officialServerUrl?: string | null;
  protocolCaptureEnabled?: boolean;
  customProviders?: CustomProviderRecord[];
  promptTemplates?: PromptTemplate[];
  notes?: NoteRecord[];
  selfHostedSyncStatus?: SelfHostedSyncStatus;
  /** v35：Cloudflare Worker 实时同步运行状态。 */
  cfSyncStatus?: CfSyncStatus;
  localDeviceId?: string;
  localDeviceName?: string;
  remoteHosts?: RemoteHostPresence[];
  remoteControlSyncAllowed?: boolean;
  cloudAccount?: CloudAccountSnapshot;
}

export interface UpdateCheckResult {
  currentVersion: string;
  latestVersion: string;
  hasUpdate: boolean;
  releaseNotes: string;
  pubDate: string | null;
  downloadUrl: string | null;
  sha256: string | null;
  filename: string | null;
  size: number | null;
  releasePageUrl: string;
}

export interface UpdateProgressEvent {
  stage: string;
  downloaded: number;
  total: number | null;
  percent: number | null;
  message: string;
}

export interface InstallUpdateOutcome {
  status: string;
  message: string;
}

export interface DownloadNoticeEvent {
  id: number;
  filename: string;
  status: "started" | "completed" | "failed";
  error?: string | null;
}

export interface ExportSyncBundleResponse {
  filename: string;
  savedPath: string | null;
  downloadId: number | null;
  bundleJson: string;
  accountCount: number;
  cookieAccountCount: number;
}

export interface SyncImportSummary {
  addedAccounts: number;
  updatedAccounts: number;
  importedCookieAccounts: number;
  skippedCookieAccounts: number;
  mergedGroups: number;
  mergedExternalAgents: number;
  mergedProxyPools?: number;
  mergedMcpServers?: number;
  restoredAppConfig?: boolean;
  /** v35：本次导入后生效的电脑端指纹内核版本（iOS 沿用为协议请求头版本）。 */
  syncedChromeVersion?: string | null;
  /** v35：是否从同步包中采纳了电脑端的 Google Drive 授权配置。 */
  adoptedGoogleDrive?: boolean;
}

export interface SpecialThanksItem {
  name: string;
  avatarDataUrl?: string | null;
  note?: string | null;
}

export interface SpecialThanksInfo {
  title: string;
  subtitle: string;
  footerTip: string;
  updatedAt?: string | null;
  qq: SpecialThanksItem[];
  wechat: SpecialThanksItem[];
  alipay: SpecialThanksItem[];
  binance: SpecialThanksItem[];
  source: string;
}

export interface ImportSyncBundleResponse {
  snapshot: ManagerSnapshot;
  summary: SyncImportSummary;
}

export interface LanSyncShareInfo {
  mode?: "lan" | "relay";
  relayUrl?: string | null;
  address: string;
  passphrase: string;
  syncUri: string;
  qrSvg: string;
  expiresAtMs: number;
  maxDownloads: number;
  accountCount: number;
  cookieAccountCount: number;
}

export interface ScanQrResult {
  content: string;
  cancelled: boolean;
}

export interface CloudSyncTestResult {
  ok: boolean;
  remoteUrl: string;
  fileExists: boolean;
  resolvedGistId?: string | null;
  message: string;
}

export interface CloudSyncPushResult {
  remoteUrl: string;
  resolvedGistId?: string | null;
  accountCount: number;
  cookieAccountCount: number;
  sizeBytes: number;
}

export interface CloudSyncConfigQrResult {
  configUri: string;
  qrSvg: string;
}

export interface WebDavTestResult {
  ok: boolean;
  remoteUrl: string;
  fileExists: boolean;
  message: string;
}

export interface WebDavPushResult {
  remoteUrl: string;
  accountCount: number;
  cookieAccountCount: number;
  sizeBytes: number;
}

export interface CommunityQrInfo {
  title: string;
  subtitle: string;
  qrDataUrl: string | null;
  wechatQrDataUrl: string | null;
  qr2DataUrl?: string | null;
  wechatQr2DataUrl?: string | null;
  wechatId: string;
  qqGroup2?: string;
  telegramUrl: string;
  groupTip: string;
  githubUrl: string;
  updatedAt: string | null;
  source: string;
}

export interface DiagnosticPreview {
  reportServerConfigured: boolean;
  platform: string;
  appVersion: string;
  osInfo: string;
  logLines: number;
  byteSize: number;
  meta: Record<string, unknown>;
  logsPreview: string;
}

export interface DiagnosticSubmitResult {
  reportId: string | null;
  uploaded: boolean;
  savedLocalPath: string | null;
  logLines: number;
  byteSize: number;
  message: string;
}

// ---------- v32.0 light shell: payload types used by the new frontend ----------

export interface ProxyPoolNodeTestResult {
  nodeId?: string;
  proxy: string;
  ok: boolean;
  latencyMs: number;
  message: string;
}

export interface ProxyPoolNodeTestProgressPayload {
  nodeId?: string;
  label?: string;
  ok: boolean;
  latencyMs: number;
  message: string;
}

export interface AccountProxyHealthResult {
  providerId: ProviderId;
  uuid: string;
  configured: boolean;
  ok: boolean;
  latencyMs: number | null;
  message: string;
  routeLabel?: string;
  exitIp?: string;
  exitLocation?: string;
}

export interface FpKernelStatus {
  installed: boolean;
  path?: string | null;
  dir?: string | null;
  supported?: boolean;
  version?: string | null;
  asset_tag?: string | null;
  pinned_version?: string | null;
  needs_upgrade?: boolean;
}

export interface FpKernelUpdateInfo {
  currentVersion?: string | null;
  currentAssetTag?: string | null;
  currentLabel: string;
  releaseTag: string;
  releaseName: string;
  releaseUrl: string;
  publishedAt: string;
  notes: string;
  assetName?: string | null;
  assetVersion?: string | null;
  assetTag?: string | null;
  downloadUrl?: string | null;
  sizeBytes: number;
  sha256?: string | null;
  updateAvailable: boolean;
}

export interface InstalledKernelInfo {
  name: string;
  path: string;
  exePath: string;
  version?: string | null;
  assetTag?: string | null;
  label: string;
  sizeBytes: number;
  active: boolean;
  inUse: boolean;
  isMoltskin: boolean;
}

export interface InstalledKernelList {
  activeName: string;
  activePath: string;
  activeVersion?: string | null;
  activeLabel: string;
  kernels: InstalledKernelInfo[];
}

export interface FpCacheClearResult {
  freedBytes: number;
  skipped: number;
  accounts: number;
}

export interface OldKernelDirInfo {
  name: string;
  path: string;
  sizeBytes: number;
  current: boolean;
  inUse: boolean;
}

export interface OldKernelScan {
  currentName: string;
  currentPath: string;
  currentSizeBytes: number;
  oldDirs: OldKernelDirInfo[];
  oldTotalBytes: number;
  legacyDataDir?: OldKernelDirInfo | null;
  legacyDataBytes: number;
  protected: string[];
}

export interface OldKernelRemoveResult {
  removed: OldKernelDirInfo[];
  skipped: OldKernelDirInfo[];
  freedBytes: number;
  scan: OldKernelScan;
}

// ---------- v33.1: default window layout / unified browser UI style / sidebar proxy latency ----------

/** v33.1：全局「默认窗口位置与大小」（设置 → 指纹内核）。 */
export interface FpWindowLayoutPref {
  forceLayout: boolean;
  width: number;
  height: number;
  positionMode: "center" | "manual";
  x: number;
  y: number;
  stagger: boolean;
  step: number;
}

/** v33.1：被受保护键护栏拒绝的自定义配置项。 */
export interface FpRejectedUiKey {
  key: string;
  reason: string;
}

/** v33.1：保存「统一浏览器界面样式」的结果。 */
export interface FpBrowserUiSaveResult {
  overrides: Record<string, unknown>;
  rejected: FpRejectedUiKey[];
}

/** v33.1：「从任意账号复制样式」的可选账号。 */
export interface FpUiStyleAccount {
  uuid: string;
  name: string;
  configured: boolean;
}

/** v33.1：「统一浏览器界面样式」面板初始状态。 */
export interface FpBrowserUiPrefsState {
  overrides: Record<string, unknown>;
  accounts: FpUiStyleAccount[];
}

/** v33.1：「读取为模板」结果（点路径键 → 值）。 */
export interface FpUiTemplateResult {
  overrides: Record<string, unknown>;
}

/** v33.1：「保存并应用到全部账号」结果。 */
export interface FpBrowserUiApplyResult {
  updated: number;
  skipped: number;
  total: number;
  running: string[];
  rejected: FpRejectedUiKey[];
}

/** v33.1：侧栏账号行代理延迟徽标。 */
export interface AccountProxyLatency {
  providerId: string;
  uuid: string;
  status: "ok" | "fail" | "pending" | "direct";
  latencyMs: number | null;
}

// ---------- v33.2: running web windows / native file drag / protocol media cache management ----------

/** v33.2：后端 `fp-running-changed` 事件载荷（当前正在运行的独立网页窗口账号 UUID）。 */
export interface FpRunningUuidsEvent {
  uuids: string[];
}

/** v33.2：「协议缓存」单分类统计。 */
export interface MediaCacheCategoryStats {
  count: number;
  bytes: number;
}

/** v33.2：「协议缓存」面板总览。 */
export interface MediaCacheOverview {
  dir: string;
  defaultDir: string;
  isCustom: boolean;
  maxFiles: number;
  maxSizeMb: number;
  totalFiles: number;
  totalBytes: number;
  image: MediaCacheCategoryStats;
  document: MediaCacheCategoryStats;
  other: MediaCacheCategoryStats;
  migratedFiles: number;
  migrateFailedFiles: number;
}

/** v33.2：「协议缓存」明细文件。 */
export interface MediaCacheFileItem {
  filename: string;
  ext: string;
  category: "image" | "document" | "other" | string;
  mimeType: string;
  sizeBytes: number;
  modifiedMs: number;
}

export interface FpAccountState {
  uuid: string;
  seed: number;
  customSeed: boolean;
  detached: boolean;
  running: boolean;
}

export interface FpKernelProgressPayload {
  stage: string;
  downloaded?: number;
  total?: number;
  percent?: number;
  message?: string;
}

export interface UpdateProgressEvent {
  stage: string;
  downloaded: number;
  total: number | null;
  percent: number | null;
  message: string;
}

export interface XiaodouQrStartResult {
  token: string;
  qrDataUrl: string;
  expireTime: number;
}

export interface XiaodouQrPollResult {
  status: "new" | "scanned" | "confirmed" | "expired" | "refused" | "error";
  message?: string | null;
  snapshot?: ManagerSnapshot | null;
}

export interface OptimizeBackgroundResult {
  convertedToProtocol: number;
  closedChrome: number;
  closedWarmViews: number;
  snapshot: ManagerSnapshot;
}

/** v35.3：「我已登录，同步 Cookie / 切协议」结果（登录成功自动切协议；未登录返回内联提示）。 */
export interface LoginCookieSyncResult {
  snapshot: ManagerSnapshot;
  loggedIn: boolean;
  message: string;
}
