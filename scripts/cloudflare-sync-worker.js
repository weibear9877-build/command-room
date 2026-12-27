/**
 * Helm Cloudflare 实时同步 Worker（v36.2，单文件，可直接粘贴到 Cloudflare Dashboard → Workers 部署）
 * -------------------------------------------------------------------------------------------
 * 设计原则（零知识）：
 *   1. 同步包（账号配置 / 代理 / Cookie / 内核版本号 / 本地协议聊天记录）全部在客户端本机用
 *      「房间加密口令」派生的密钥做 AES-256-GCM 加密，本 Worker 只保存和转发密文，
 *      服务器、Cloudflare 与任何中间人都看不到明文。
 *   2. 房间口令校验：客户端把「房间口令」在本机做两次域分离 SHA-256，得到
 *        - roomId（24 位小写 hex）：只用于路由到对应的 Durable Object（每个房间一个实例）；
 *        - roomToken（64 位小写 hex）：每次请求通过 `X-Helm-Room-Token` 头（WebSocket 用
 *          `?token=` 查询参数）带上；本 Worker 只保存 `SHA-256(roomToken)` 作为 proof（首次使用时
 *          由第一台设备登记，即 TOFU），之后任何口令不一致的请求一律 403。
 *   3. 接口：
 *        GET  /v1/health                     健康检查
 *        GET  /v1/room/<roomId>/meta         云端占用元信息（hasSnapshot, totalBytes/ciphertextLength,
 *                                            chunkCount, chunkChars, generation, updatedAt, deviceId,
 *                                            deviceName, platform —— 不返回任何密文）
 *        GET  /v1/room/<roomId>/chunk/<gen>/<i>  按 2MB 字符切片返回单块密文
 *        POST /v1/room/<roomId>/upload/init  开始一次分段上传（返回新代号 generation 与总块数）
 *        PUT  /v1/room/<roomId>/upload/<gen>/<i>  上传第 i 块（body 为纯文本块，或 JSON {chunk}）
 *        POST /v1/room/<roomId>/upload/<gen>/commit  写完所有新代号块后原子切换 manifest 并清理旧代号
 *        GET  /v1/room/<roomId>              HTTP 拉取最新整包密文（兼容旧版客户端；无快照时 ciphertext = null）
 *        POST /v1/room/<roomId>              HTTP 推送最新整包密文（兼容旧版客户端；body: { ciphertext, updatedAt, deviceId, deviceName, platform }）
 *        DELETE /v1/room/<roomId>            v35.2 清空房间数据（需房间 token 校验；保留 proof 防止他人抢占房间）
 *
 *   v35.2 分块存储：Durable Object SQLite 存储单值上限约 8MB，超过 CHUNK_CHARS（2MB 字符）的密文
 *   拆成多块逐块写入，另存 manifest（块数 / 总长度 / 元数据）；GET 时按 manifest 拼接还原。
 *   v35.4（H2）代号分块：每次推送使用单调递增的 generation（代号），新块写到 chunk:<gen>:<i>，
 *   全部新块写完后再原子切换 manifest，最后清理旧代号块。中断/并发拉取时 manifest 始终指向
 *   一份完整快照，彻底避免新旧块混包。仍兼容读取 v35.2 的 chunk:i 与旧版单值 ciphertext。
 *   v36.2 分段上传：客户端按 2MB 逐块 PUT → commit，Worker 端不再限制整包 64MB（总容量上限
 *   MAX_CHUNKS × CHUNK_CHARS = 512MB），只做单块校验（每块 ≤ 2MB、非末块必须正好 2MB、末块长度
 *   必须等于剩余长度）；commit 时校验全部块齐全才原子切换 manifest。
 *   另对 403 口令校验失败做滑动窗口限流（60 秒内 8 次），连续失败返回 429。
 *        GET  /v1/ws?room=<roomId>&token=... WebSocket 长连接：欢迎/有新快照时推送 { type: "updated", updatedAt, deviceId }，
 *                                            客户端收到后再走 HTTP 拉取密文/分块（避免 WebSocket 单帧 1MiB 限制）
 *        WebSocket 客户端→服务端：{ type: "hello", deviceId }、{ type: "ping" }
 *        WebSocket 服务端→客户端：{ type: "welcome", updatedAt, deviceId, deviceName, platform, hasSnapshot }
 *                                 { type: "updated", updatedAt, deviceId, deviceName, platform }
 *                                 { type: "pong" }
 *   4. 绑定与迁移见 `scripts/cloudflare-sync-wrangler.toml`（Durable Object 绑定名 `HELM_SYNC_ROOM`，
 *      类名 `HelmSyncRoom`，免费套餐需使用 new_sqlite_classes）。
 */

const ROOM_ID_RE = /^[a-f0-9]{24}$/;
const ROOM_TOKEN_RE = /^[a-f0-9]{64}$/;
// 兼容旧版整包 POST 的请求体保护（Cloudflare 请求体上限 100MB）。新版分段上传每块只有 2MB。
const MAX_BODY_BYTES = 96 * 1024 * 1024;
// v35.2：单块 2MB 字符（UTF-8 约 2MB），远低于 Durable Object SQLite 约 8MB 的 key+value 上限。
const CHUNK_CHARS = 2 * 1024 * 1024;
// v36.2：去掉 64MB 整包硬上限 —— 总容量上限 = 256 块 × 2MB = 512MB；只对单块做严格校验。
const MAX_CHUNKS = 256;
const MAX_TOTAL_CHARS = MAX_CHUNKS * CHUNK_CHARS;
const MANIFEST_KEY = "manifest";
const UPLOAD_PREFIX = "upload:";
// v35.2：口令校验失败限流（每个房间 60 秒内最多 8 次失败，超过返回 429）。
const FAIL_LIMIT = 8;
const FAIL_WINDOW_MS = 60 * 1000;

const JSON_HEADERS = {
  "Content-Type": "application/json; charset=utf-8",
  "Cache-Control": "no-store",
  "X-Content-Type-Options": "nosniff",
};

const CORS_HEADERS = {
  "Access-Control-Allow-Origin": "*",
  "Access-Control-Allow-Methods": "GET, POST, PUT, DELETE, OPTIONS",
  "Access-Control-Allow-Headers": "Content-Type, X-Helm-Room-Token",
};

function json(status, body) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { ...JSON_HEADERS, ...CORS_HEADERS },
  });
}

async function sha256Hex(text) {
  const data = new TextEncoder().encode(text);
  const digest = await crypto.subtle.digest("SHA-256", data);
  return [...new Uint8Array(digest)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

function extractRoomAndToken(request, url) {
  let room = "";
  const m = url.pathname.match(/^\/v1\/room\/([a-f0-9]{24})(?:\/|$)/);
  if (m) room = m[1];
  if (!room) room = (url.searchParams.get("room") || "").trim().toLowerCase();
  const headerToken = (request.headers.get("x-helm-room-token") || "").trim().toLowerCase();
  const queryToken = (url.searchParams.get("token") || "").trim().toLowerCase();
  return { room, token: headerToken || queryToken };
}

/** v36.2：解析 `/v1/room/<roomId>` 之后的子路由（"" = 旧版整包接口）。 */
function parseRoomSubPath(pathname, room) {
  const base = `/v1/room/${room}`;
  if (!pathname.startsWith(base)) return "";
  let rest = pathname.slice(base.length);
  if (rest === "/") rest = "";
  return rest;
}

function parseUploadMeta(body) {
  const rawTotal =
    body && (body.totalChars ?? body.totalBytes ?? body.ciphertextLength ?? body.totalLength);
  const totalChars = Number(rawTotal);
  if (!Number.isFinite(totalChars) || totalChars <= 0) return { error: "total_chars_missing" };
  const total = Math.floor(totalChars);
  if (total > MAX_TOTAL_CHARS) return { error: "ciphertext_too_large" };
  const chunkCount = Math.max(1, Math.ceil(total / CHUNK_CHARS));
  if (body && body.chunkCount !== undefined && body.chunkCount !== null) {
    const declared = Number(body.chunkCount);
    if (!Number.isFinite(declared) || Math.floor(declared) !== chunkCount) {
      return { error: "chunk_count_mismatch", chunkCount };
    }
  }
  return {
    totalChars: total,
    chunkCount,
    updatedAt: Number.isFinite(body?.updatedAt) ? Math.floor(body.updatedAt) : 0,
    deviceId: typeof body?.deviceId === "string" ? body.deviceId.slice(0, 80) : "",
    deviceName: typeof body?.deviceName === "string" ? body.deviceName.slice(0, 120) : "",
    platform: typeof body?.platform === "string" ? body.platform.slice(0, 32) : "",
  };
}

function expectedChunkLength(totalChars, chunkCount, index) {
  if (index < chunkCount - 1) return CHUNK_CHARS;
  return totalChars - index * CHUNK_CHARS;
}

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    if (request.method === "OPTIONS") {
      return new Response(null, { status: 204, headers: CORS_HEADERS });
    }
    if (url.pathname === "/" || url.pathname === "/v1/health") {
      return json(200, {
        ok: true,
        service: "helm-cf-sync",
        version: 4,
        chunkChars: CHUNK_CHARS,
        chunkedUpload: true,
        meta: true,
        maxChunks: MAX_CHUNKS,
        hint: "Helm Cloudflare 实时同步 Worker 运行中（v36.2 分段上传/拉取）；请在 Helm 同步设置里填写本 Worker 地址与房间加密口令。",
        time: Date.now(),
      });
    }
    const isRoomApi = url.pathname === "/v1/room" || url.pathname.startsWith("/v1/room/");
    const isWs = url.pathname === "/v1/ws";
    if (!isRoomApi && !isWs) {
      return json(404, { ok: false, error: "not_found" });
    }
    const { room, token } = extractRoomAndToken(request, url);
    if (!ROOM_ID_RE.test(room)) return json(400, { ok: false, error: "invalid_room_id" });
    if (!ROOM_TOKEN_RE.test(token)) return json(400, { ok: false, error: "invalid_room_token" });
    if (!env || !env.HELM_SYNC_ROOM || typeof env.HELM_SYNC_ROOM.idFromName !== "function") {
      return json(500, { ok: false, error: "durable_object_binding_missing" });
    }
    if (
      !isWs &&
      request.method !== "GET" &&
      request.method !== "POST" &&
      request.method !== "PUT" &&
      request.method !== "DELETE"
    ) {
      return json(405, { ok: false, error: "method_not_allowed" });
    }
    const id = env.HELM_SYNC_ROOM.idFromName(room);
    const stub = env.HELM_SYNC_ROOM.get(id);
    return stub.fetch(request);
  },
};

export class HelmSyncRoom {
  constructor(ctx, env) {
    this.ctx = ctx;
    this.env = env;
  }

  async loadState() {
    const manifest = await this.ctx.storage.get(MANIFEST_KEY);
    if (manifest && typeof manifest === "object") {
      const updatedAt = Number.isFinite(manifest.updatedAt) ? Math.floor(manifest.updatedAt) : 0;
      const meta = {
        updatedAt,
        deviceId: typeof manifest.deviceId === "string" ? manifest.deviceId : "",
        deviceName: typeof manifest.deviceName === "string" ? manifest.deviceName : "",
        platform: typeof manifest.platform === "string" ? manifest.platform : "",
      };
      const chunkCount = Math.max(0, Math.min(MAX_CHUNKS + 4, Math.floor(Number(manifest.chunkCount) || 0)));
      const totalChars = Math.max(0, Math.floor(Number(manifest.totalChars) || 0));
      if (chunkCount === 0) {
        return { ciphertext: "", ...meta, broken: totalChars > 0 };
      }
      // v35.4（H2）：manifest.generation 存在时读取代号分块 chunk:<gen>:<i>；旧版 v35.2 manifest 没有
      // generation，继续读 chunk:<i>，升级无缝兼容。
      const hasGeneration = manifest.generation !== undefined && manifest.generation !== null;
      const genPrefix = hasGeneration ? `chunk:${String(manifest.generation)}:` : "chunk:";
      const keys = [];
      for (let i = 0; i < chunkCount; i++) keys.push(`${genPrefix}${i}`);
      const stored = await this.ctx.storage.get(keys);
      const get = (k) => (stored && stored.get ? stored.get(k) : undefined);
      const parts = [];
      let total = 0;
      for (let i = 0; i < chunkCount; i++) {
        const part = get(`${genPrefix}${i}`);
        if (typeof part !== "string") {
          // 分块不完整（写入中断等）：按“无快照”返回，避免把半份密文交给客户端解密。
          return { ciphertext: "", ...meta, broken: true };
        }
        total += part.length;
        if (total > MAX_TOTAL_CHARS) return { ciphertext: "", ...meta, broken: true };
        parts.push(part);
      }
      return { ciphertext: parts.join(""), ...meta };
    }
    // 兼容旧版单值存储（升级前写入的快照仍可读取）。
    const stored = await this.ctx.storage.get([
      "ciphertext",
      "updatedAt",
      "deviceId",
      "deviceName",
      "platform",
    ]);
    const get = (k) => (stored && stored.get ? stored.get(k) : undefined);
    return {
      ciphertext: get("ciphertext") || "",
      updatedAt: get("updatedAt") || 0,
      deviceId: get("deviceId") || "",
      deviceName: get("deviceName") || "",
      platform: get("platform") || "",
    };
  }

  /** v36.2：读取当前 manifest 的描述信息（不拼接密文，绝不加载分块内容）。 */
  async readManifestInfo() {
    const manifest = await this.ctx.storage.get(MANIFEST_KEY);
    if (manifest && typeof manifest === "object") {
      const chunkCount = Math.max(0, Math.min(MAX_CHUNKS + 4, Math.floor(Number(manifest.chunkCount) || 0)));
      const totalChars = Math.max(0, Math.floor(Number(manifest.totalChars) || 0));
      const hasGeneration = manifest.generation !== undefined && manifest.generation !== null;
      return {
        kind: "manifest",
        hasGeneration,
        generation: hasGeneration ? Number(manifest.generation) || 0 : 0,
        chunkCount,
        totalChars,
        hasSnapshot: chunkCount > 0,
        updatedAt: Number.isFinite(manifest.updatedAt) ? Math.floor(manifest.updatedAt) : 0,
        deviceId: typeof manifest.deviceId === "string" ? manifest.deviceId : "",
        deviceName: typeof manifest.deviceName === "string" ? manifest.deviceName : "",
        platform: typeof manifest.platform === "string" ? manifest.platform : "",
      };
    }
    // 旧版单值快照（ciphertext 单键）：generation = 0，分块请求按 0 号代号切片返回。
    const stored = await this.ctx.storage.get([
      "ciphertext",
      "updatedAt",
      "deviceId",
      "deviceName",
      "platform",
    ]);
    const get = (k) => (stored && stored.get ? stored.get(k) : undefined);
    const ciphertext = typeof get("ciphertext") === "string" ? get("ciphertext") : "";
    return {
      kind: "single",
      hasGeneration: false,
      generation: 0,
      chunkCount: ciphertext ? Math.max(1, Math.ceil(ciphertext.length / CHUNK_CHARS)) : 0,
      totalChars: ciphertext.length,
      hasSnapshot: Boolean(ciphertext),
      updatedAt: Number(get("updatedAt") || 0),
      deviceId: typeof get("deviceId") === "string" ? get("deviceId") : "",
      deviceName: typeof get("deviceName") === "string" ? get("deviceName") : "",
      platform: typeof get("platform") === "string" ? get("platform") : "",
    };
  }

  /** v35.2：口令校验失败限流（滑动窗口）。 */
  async readFailureWindow() {
    const stored = await this.ctx.storage.get(["failCount", "failWindowStart"]);
    const count = Number((stored && stored.get ? stored.get("failCount") : 0) || 0);
    const start = Number((stored && stored.get ? stored.get("failWindowStart") : 0) || 0);
    const now = Date.now();
    if (!start || now - start > FAIL_WINDOW_MS) {
      return { count: 0, start: now, blocked: false, retryAfterMs: 0 };
    }
    return {
      count,
      start,
      blocked: count >= FAIL_LIMIT,
      retryAfterMs: Math.max(0, start + FAIL_WINDOW_MS - now),
    };
  }

  async recordFailure(window) {
    await this.ctx.storage.put({
      failCount: (Number(window.count) || 0) + 1,
      failWindowStart: Number(window.start) || Date.now(),
    });
  }

  async clearFailures() {
    try {
      await this.ctx.storage.delete(["failCount", "failWindowStart"]);
    } catch {
      // 忽略
    }
  }

  /** 房间口令校验：首次使用登记 proof = SHA-256(roomToken)；之后必须一致。 */
  async verifyOrClaimToken(token) {
    const tokenHash = await sha256Hex(token);
    const proof = await this.ctx.storage.get("proof");
    if (!proof) {
      await this.ctx.storage.put("proof", tokenHash);
      return true;
    }
    return proof === tokenHash;
  }

  /** v36.2：分配单调递增的新代号（至少比上一代大 1，也至少是当前毫秒时间戳）。 */
  async allocateGeneration() {
    const prevManifest = await this.ctx.storage.get(MANIFEST_KEY);
    const prevHasGen =
      prevManifest &&
      typeof prevManifest === "object" &&
      prevManifest.generation !== undefined &&
      prevManifest.generation !== null;
    const prevGenNum = prevHasGen ? Number(prevManifest.generation) : 0;
    let generation = Math.max(Date.now(), Number.isFinite(prevGenNum) ? prevGenNum + 1 : 0);
    if (!Number.isSafeInteger(generation) || generation <= 0) generation = Date.now();
    return generation;
  }

  /** v35.4/v36.2：写完全部新代号块后原子切换 manifest，最后按块号清理旧代号（绝不把旧分块值读进内存）。 */
  async switchManifestAndCleanup({ generation, chunkCount, totalChars, updatedAt, deviceId, deviceName, platform, previousGeneration = 0, previousChunkCount = 0 }) {
    await this.ctx.storage.put(MANIFEST_KEY, {
      version: 4,
      generation,
      chunkCount,
      totalChars,
      totalBytes: totalChars,
      updatedAt,
      deviceId,
      deviceName,
      platform,
    });
    const staleKeys = ["ciphertext", "updatedAt", "deviceId", "deviceName", "platform", `${UPLOAD_PREFIX}${generation}`];
    if (previousGeneration > 0 && previousGeneration !== generation && previousChunkCount > 0) {
      for (let i = 0; i < previousChunkCount; i++) staleKeys.push(`chunk:${previousGeneration}:${i}`);
      staleKeys.push(`${UPLOAD_PREFIX}${previousGeneration}`);
    }
    try {
      // 优先使用 SQLite 仅查键名（零 value 内存开销），避免 list() 把旧/新全部大块载入 Worker 128MB 内存！
      const genPrefix = `chunk:${generation}:`;
      if (this.ctx.storage.sql && typeof this.ctx.storage.sql.exec === "function") {
        const rows = this.ctx.storage.sql
          .exec("SELECT key FROM kv WHERE key LIKE ? OR key LIKE ?", "chunk:%", `${UPLOAD_PREFIX}%`)
          .toArray();
        for (const r of rows) {
          const k = r && typeof r.key === "string" ? r.key : "";
          if (k && !k.startsWith(genPrefix)) staleKeys.push(k);
        }
      } else if (typeof this.ctx.storage.list === "function" && chunkCount * CHUNK_CHARS < 8 * 1024 * 1024) {
        const listedChunks = await this.ctx.storage.list({ prefix: "chunk:" });
        for (const key of listedChunks.keys()) {
          if (!key.startsWith(genPrefix)) staleKeys.push(key);
        }
        const listedUploads = await this.ctx.storage.list({ prefix: UPLOAD_PREFIX });
        for (const key of listedUploads.keys()) staleKeys.push(key);
      }
    } catch {
      // 键名枚举失败时仍按已知 previousGeneration 精确删除
    }
    try {
      const uniqueStale = [...new Set(staleKeys)];
      // 分批 delete（每批最多 64 键）避免单批超出限制
      for (let i = 0; i < uniqueStale.length; i += 64) {
        await this.ctx.storage.delete(uniqueStale.slice(i, i + 64));
      }
    } catch {
      // 清理失败不影响本次写入结果
    }
  }

  broadcast(payload, exceptDeviceId) {
    const text = JSON.stringify(payload);
    const sockets =
      typeof this.ctx.getWebSockets === "function" ? this.ctx.getWebSockets() : [];
    for (const ws of sockets) {
      let meta = null;
      try {
        meta = ws.deserializeAttachment ? ws.deserializeAttachment() : null;
      } catch {
        meta = null;
      }
      const dev = meta && typeof meta.deviceId === "string" ? meta.deviceId : "";
      if (exceptDeviceId && dev === exceptDeviceId) continue;
      try {
        ws.send(text);
      } catch {
        // 忽略已断开的连接
      }
    }
  }

  async handleMeta(room) {
    const info = await this.readManifestInfo();
    let uploadInProgress = false;
    try {
      if (typeof this.ctx.storage.list === "function") {
        const pending = await this.ctx.storage.list({ prefix: UPLOAD_PREFIX });
        uploadInProgress = pending.size > 0;
      }
    } catch {
      uploadInProgress = false;
    }
    return json(200, {
      ok: true,
      room,
      hasSnapshot: Boolean(info.hasSnapshot),
      totalBytes: info.totalChars,
      ciphertextLength: info.totalChars,
      totalChars: info.totalChars,
      chunkCount: info.chunkCount,
      chunkChars: CHUNK_CHARS,
      generation: info.generation,
      updatedAt: info.updatedAt,
      deviceId: info.deviceId,
      deviceName: info.deviceName,
      platform: info.platform,
      uploadInProgress,
    });
  }

  async handleChunk(room, gen, index) {
    if (!Number.isSafeInteger(gen) || gen < 0) return json(400, { ok: false, error: "invalid_generation" });
    if (!Number.isSafeInteger(index) || index < 0) return json(400, { ok: false, error: "invalid_chunk_index" });
    const info = await this.readManifestInfo();
    if (!info.hasSnapshot) return json(404, { ok: false, error: "snapshot_missing" });
    if (gen !== info.generation) {
      return json(409, {
        ok: false,
        error: "generation_mismatch",
        generation: info.generation,
        chunkCount: info.chunkCount,
      });
    }
    if (index >= info.chunkCount) return json(404, { ok: false, error: "chunk_out_of_range" });
    let part;
    if (info.kind === "manifest") {
      const key = info.hasGeneration ? `chunk:${gen}:${index}` : `chunk:${index}`;
      part = await this.ctx.storage.get(key);
    } else {
      const whole = await this.ctx.storage.get("ciphertext");
      const text = typeof whole === "string" ? whole : "";
      part = text.slice(index * CHUNK_CHARS, (index + 1) * CHUNK_CHARS);
    }
    if (typeof part !== "string") return json(404, { ok: false, error: "chunk_missing" });
    return json(200, {
      ok: true,
      room,
      generation: gen,
      index,
      chunkCount: info.chunkCount,
      chunkChars: CHUNK_CHARS,
      totalChars: info.totalChars,
      chunk: part,
    });
  }

  async handleUploadInit(room, request) {
    let body = null;
    try {
      body = await request.json();
    } catch {
      return json(400, { ok: false, error: "invalid_json" });
    }
    const parsed = parseUploadMeta(body);
    if (parsed.error) {
      const status = parsed.error === "ciphertext_too_large" ? 413 : 400;
      return json(status, { ok: false, ...parsed });
    }
    const generation = await this.allocateGeneration();
    await this.ctx.storage.put(`${UPLOAD_PREFIX}${generation}`, {
      generation,
      chunkCount: parsed.chunkCount,
      totalChars: parsed.totalChars,
      updatedAt: parsed.updatedAt,
      deviceId: parsed.deviceId,
      deviceName: parsed.deviceName,
      platform: parsed.platform,
      createdAt: Date.now(),
    });
    return json(200, {
      ok: true,
      room,
      generation,
      chunkCount: parsed.chunkCount,
      chunkChars: CHUNK_CHARS,
      totalChars: parsed.totalChars,
    });
  }

  async handleUploadChunk(room, gen, index, request) {
    if (!Number.isSafeInteger(gen) || gen <= 0) return json(400, { ok: false, error: "invalid_generation" });
    if (!Number.isSafeInteger(index) || index < 0) return json(400, { ok: false, error: "invalid_chunk_index" });
    const upload = await this.ctx.storage.get(`${UPLOAD_PREFIX}${gen}`);
    if (!upload || typeof upload !== "object") {
      return json(404, { ok: false, error: "upload_not_found", generation: gen });
    }
    if (index >= upload.chunkCount) {
      return json(400, { ok: false, error: "chunk_out_of_range", chunkCount: upload.chunkCount });
    }
    let chunk = "";
    const contentType = (request.headers.get("content-type") || "").toLowerCase();
    let rawText = "";
    try {
      rawText = typeof request.text === "function" ? await request.text() : "";
    } catch {
      rawText = "";
    }
    if (contentType.includes("application/json")) {
      try {
        const parsed = JSON.parse(rawText);
        chunk = parsed && typeof parsed.chunk === "string" ? parsed.chunk : "";
      } catch {
        return json(400, { ok: false, error: "invalid_json" });
      }
    } else {
      chunk = typeof rawText === "string" ? rawText : "";
    }
    if (typeof chunk !== "string" || chunk.length === 0) {
      return json(400, { ok: false, error: "chunk_missing" });
    }
    if (chunk.length > CHUNK_CHARS) {
      return json(413, { ok: false, error: "chunk_too_large", chunkChars: CHUNK_CHARS });
    }
    const expected = expectedChunkLength(upload.totalChars, upload.chunkCount, index);
    if (chunk.length !== expected) {
      return json(400, {
        ok: false,
        error: "chunk_length_mismatch",
        index,
        expected,
        actual: chunk.length,
      });
    }
    await this.ctx.storage.put(`chunk:${gen}:${index}`, chunk);
    await this.ctx.storage.put(`chunkmeta:${gen}:${index}`, chunk.length);
    return json(200, {
      ok: true,
      room,
      generation: gen,
      index,
      chunkCount: upload.chunkCount,
      length: chunk.length,
    });
  }

  async handleUploadCommit(room, gen) {
    if (!Number.isSafeInteger(gen) || gen <= 0) return json(400, { ok: false, error: "invalid_generation" });
    const upload = await this.ctx.storage.get(`${UPLOAD_PREFIX}${gen}`);
    if (!upload || typeof upload !== "object") {
      return json(404, { ok: false, error: "upload_not_found", generation: gen });
    }
    const chunkCount = Math.max(0, Math.floor(Number(upload.chunkCount) || 0));
    const totalChars = Math.max(0, Math.floor(Number(upload.totalChars) || 0));
    if (chunkCount <= 0 || chunkCount > MAX_CHUNKS || totalChars <= 0 || totalChars > MAX_TOTAL_CHARS) {
      return json(400, { ok: false, error: "invalid_upload_meta" });
    }
    // v36.2.1：零大内存校验！优先读轻量 chunkmeta:<gen>:<i>（仅整数长度），缺失时再逐块单读兜底，
    // 绝不把所有 2MB 分块同时读进 Cloudflare Worker 128MB 内存（否则大包 commit 必爆 HTTP 500）。
    const missing = [];
    let total = 0;
    for (let i = 0; i < chunkCount; i++) {
      const expected = expectedChunkLength(totalChars, chunkCount, i);
      let len = await this.ctx.storage.get(`chunkmeta:${gen}:${i}`);
      if (typeof len !== "number") {
        const part = await this.ctx.storage.get(`chunk:${gen}:${i}`);
        len = typeof part === "string" ? part.length : -1;
      }
      if (len !== expected) {
        missing.push(i);
        continue;
      }
      total += len;
    }
    if (missing.length > 0 || total !== totalChars) {
      return json(409, {
        ok: false,
        error: "upload_incomplete",
        missing,
        expectedTotal: totalChars,
        actualTotal: total,
      });
    }
    const prevInfo = await this.readManifestInfo();
    const updatedAt = Number.isFinite(upload.updatedAt) ? Math.floor(upload.updatedAt) : 0;
    const deviceId = typeof upload.deviceId === "string" ? upload.deviceId.slice(0, 80) : "";
    const deviceName = typeof upload.deviceName === "string" ? upload.deviceName.slice(0, 120) : "";
    const platform = typeof upload.platform === "string" ? upload.platform.slice(0, 32) : "";
    await this.switchManifestAndCleanup({
      generation: gen,
      chunkCount,
      totalChars,
      updatedAt,
      deviceId,
      deviceName,
      platform,
      previousGeneration: prevInfo.hasGeneration ? prevInfo.generation : 0,
      previousChunkCount: prevInfo.chunkCount || 0,
    });
    // 清理本代号的 chunkmeta（轻量键）
    try {
      const metaKeys = [];
      for (let i = 0; i < chunkCount; i++) metaKeys.push(`chunkmeta:${gen}:${i}`);
      for (let i = 0; i < metaKeys.length; i += 64) {
        await this.ctx.storage.delete(metaKeys.slice(i, i + 64));
      }
    } catch {
      // 忽略
    }
    this.broadcast(
      { type: "updated", updatedAt, deviceId, deviceName, platform, size: totalChars },
      deviceId
    );
    return json(200, {
      ok: true,
      room,
      updatedAt,
      size: totalChars,
      totalChars,
      chunks: chunkCount,
      chunkCount,
      generation: gen,
    });
  }

  async fetch(request) {
    const url = new URL(request.url);
    const isWs = url.pathname === "/v1/ws";
    const { room, token } = extractRoomAndToken(request, url);
    if (!ROOM_ID_RE.test(room) || !ROOM_TOKEN_RE.test(token)) {
      return json(400, { ok: false, error: "invalid_room_or_token" });
    }
    // v35.2：只读探测房间是否已存在且口令匹配（?check=1）——绝不占用/登记新房间，
    // 供客户端在设置旧短口令时确认“连的是已有旧房间”从而兼容旧口令不断连。
    if (!isWs && request.method === "GET" && url.searchParams.get("check") === "1") {
      const checkWindow = await this.readFailureWindow();
      if (checkWindow.blocked) {
        return json(429, {
          ok: false,
          error: "too_many_failed_attempts",
          retryAfterMs: checkWindow.retryAfterMs,
        });
      }
      const proof = await this.ctx.storage.get("proof");
      if (!proof) {
        return json(404, { ok: false, error: "room_not_found" });
      }
      const tokenHash = await sha256Hex(token);
      if (proof !== tokenHash) {
        await this.recordFailure(checkWindow);
        return json(403, { ok: false, error: "room_token_mismatch" });
      }
      if (checkWindow.count > 0) await this.clearFailures();
      return json(200, { ok: true, room, exists: true });
    }

    const failWindow = await this.readFailureWindow();
    if (failWindow.blocked) {
      return json(429, {
        ok: false,
        error: "too_many_failed_attempts",
        retryAfterMs: failWindow.retryAfterMs,
      });
    }
    const allowed = await this.verifyOrClaimToken(token);
    if (!allowed) {
      await this.recordFailure(failWindow);
      return json(403, { ok: false, error: "room_token_mismatch" });
    }
    if (failWindow.count > 0) {
      await this.clearFailures();
    }

    if (isWs) {
      const upgrade = (request.headers.get("upgrade") || "").toLowerCase();
      if (upgrade !== "websocket") {
        return json(426, { ok: false, error: "websocket_upgrade_required" });
      }
      const [client, server] = [...new WebSocketPair()];
      const deviceId = (url.searchParams.get("deviceId") || "").trim().slice(0, 80);
      server.serializeAttachment({ deviceId });
      this.ctx.acceptWebSocket(server);
      const info = await this.readManifestInfo();
      server.send(
        JSON.stringify({
          type: "welcome",
          room,
          updatedAt: info.updatedAt,
          deviceId: info.deviceId,
          deviceName: info.deviceName,
          platform: info.platform,
          hasSnapshot: Boolean(info.hasSnapshot),
        })
      );
      return new Response(null, { status: 101, webSocket: client });
    }

    // ---------- v36.2：分段接口（meta / chunk / upload） ----------
    const sub = parseRoomSubPath(url.pathname, room);
    if (sub === "/meta") {
      if (request.method !== "GET") return json(405, { ok: false, error: "method_not_allowed" });
      return this.handleMeta(room);
    }
    if (sub.startsWith("/chunk/")) {
      if (request.method !== "GET") return json(405, { ok: false, error: "method_not_allowed" });
      const m = sub.match(/^\/chunk\/(\d+)\/(\d+)$/);
      if (!m) return json(400, { ok: false, error: "invalid_chunk_route" });
      return this.handleChunk(room, Number(m[1]), Number(m[2]));
    }
    if (sub === "/upload/init") {
      if (request.method !== "POST") return json(405, { ok: false, error: "method_not_allowed" });
      return this.handleUploadInit(room, request);
    }
    if (sub.startsWith("/upload/")) {
      const commitMatch = sub.match(/^\/upload\/(\d+)\/commit$/);
      if (commitMatch) {
        if (request.method !== "POST") return json(405, { ok: false, error: "method_not_allowed" });
        return this.handleUploadCommit(room, Number(commitMatch[1]));
      }
      const chunkMatch = sub.match(/^\/upload\/(\d+)\/(\d+)$/);
      if (chunkMatch) {
        if (request.method !== "PUT") return json(405, { ok: false, error: "method_not_allowed" });
        return this.handleUploadChunk(room, Number(chunkMatch[1]), Number(chunkMatch[2]), request);
      }
      return json(404, { ok: false, error: "not_found" });
    }
    if (sub !== "" && sub !== "/") {
      return json(404, { ok: false, error: "not_found" });
    }

    // ---------- 旧版整包兼容接口 GET/POST/DELETE /v1/room/<roomId> ----------
    if (request.method === "GET") {
      const state = await this.loadState();
      return json(200, {
        ok: true,
        room,
        hasSnapshot: Boolean(state.ciphertext),
        ciphertext: state.ciphertext || null,
        updatedAt: state.updatedAt,
        deviceId: state.deviceId,
        deviceName: state.deviceName,
        platform: state.platform,
      });
    }

    if (request.method === "POST") {
      const len = parseInt(request.headers.get("content-length") || "0", 10);
      if (Number.isFinite(len) && len > MAX_BODY_BYTES) {
        return json(413, { ok: false, error: "payload_too_large" });
      }
      let body = null;
      try {
        body = await request.json();
      } catch {
        return json(400, { ok: false, error: "invalid_json" });
      }
      const ciphertext = body && typeof body.ciphertext === "string" ? body.ciphertext : "";
      if (!ciphertext) return json(400, { ok: false, error: "ciphertext_missing" });
      const chunkCount = Math.max(1, Math.ceil(ciphertext.length / CHUNK_CHARS));
      if (chunkCount > MAX_CHUNKS) {
        return json(413, { ok: false, error: "ciphertext_too_large" });
      }
      const updatedAt = Number.isFinite(body.updatedAt) ? Math.floor(body.updatedAt) : 0;
      const deviceId = typeof body.deviceId === "string" ? body.deviceId.slice(0, 80) : "";
      const deviceName = typeof body.deviceName === "string" ? body.deviceName.slice(0, 120) : "";
      const platform = typeof body.platform === "string" ? body.platform.slice(0, 32) : "";
      const generation = await this.allocateGeneration();
      const genPrefix = `chunk:${generation}:`;
      // 1) 先把新代号的全部块写完（此阶段 manifest 仍指向旧快照，GET 永远读到完整旧快照）。
      for (let i = 0; i < chunkCount; i++) {
        const part = ciphertext.slice(i * CHUNK_CHARS, (i + 1) * CHUNK_CHARS);
        await this.ctx.storage.put(`${genPrefix}${i}`, part);
      }
      // 2) 全部新块写完后，再原子切换 manifest（单次 put）指向新代号。
      // 3) 最后清理旧代号块、中断残留的其它代号块与旧版单值快照，释放 Durable Object 存储。
      await this.switchManifestAndCleanup({
        generation,
        chunkCount,
        totalChars: ciphertext.length,
        updatedAt,
        deviceId,
        deviceName,
        platform,
      });
      this.broadcast(
        { type: "updated", updatedAt, deviceId, deviceName, platform, size: ciphertext.length },
        deviceId
      );
      return json(200, {
        ok: true,
        updatedAt,
        size: ciphertext.length,
        chunks: chunkCount,
        generation,
      });
    }

    if (request.method === "DELETE") {
      // v35.2：清空房间数据（保留 proof，房间仍绑定原口令，防他人抢占）。
      const manifest = await this.ctx.storage.get(MANIFEST_KEY);
      const prevHasManifest = manifest && typeof manifest === "object";
      const prevChunks = prevHasManifest
        ? Math.max(0, Math.min(MAX_CHUNKS + 4, Math.floor(Number(manifest.chunkCount) || 0)))
        : 0;
      const prevHasGen =
        prevHasManifest && manifest.generation !== undefined && manifest.generation !== null;
      const prevGenPrefix = prevHasGen ? `chunk:${String(manifest.generation)}:` : "chunk:";
      const keys = [
        MANIFEST_KEY,
        "ciphertext",
        "updatedAt",
        "deviceId",
        "deviceName",
        "platform",
      ];
      for (let i = 0; i < prevChunks; i++) keys.push(`${prevGenPrefix}${i}`);
      try {
        if (typeof this.ctx.storage.list === "function") {
          const listed = await this.ctx.storage.list({ prefix: "chunk:" });
          for (const key of listed.keys()) keys.push(key);
          const listedUploads = await this.ctx.storage.list({ prefix: UPLOAD_PREFIX });
          for (const key of listedUploads.keys()) keys.push(key);
        }
      } catch {
        // 列目录失败时仍按 manifest 清理
      }
      await this.ctx.storage.delete([...new Set(keys)]);
      this.broadcast({ type: "cleared", by: (url.searchParams.get("deviceId") || "").trim().slice(0, 80) });
      return json(200, { ok: true, cleared: true });
    }

    return json(405, { ok: false, error: "method_not_allowed" });
  }

  async webSocketMessage(ws, message) {
    let text = "";
    if (typeof message === "string") {
      text = message;
    } else if (message instanceof ArrayBuffer) {
      text = new TextDecoder().decode(message);
    } else if (message && typeof message.text === "function") {
      try {
        text = await message.text();
      } catch {
        text = "";
      }
    }
    let msg = null;
    try {
      msg = JSON.parse(text);
    } catch {
      return;
    }
    const type = msg && typeof msg.type === "string" ? msg.type : "";
    if (type === "ping") {
      try {
        ws.send(JSON.stringify({ type: "pong", at: Date.now() }));
      } catch {
        // 忽略
      }
      return;
    }
    if (type === "hello") {
      const deviceId = typeof msg.deviceId === "string" ? msg.deviceId.slice(0, 80) : "";
      try {
        ws.serializeAttachment({ deviceId });
      } catch {
        // 忽略
      }
    }
  }

  async webSocketClose(ws) {
    try {
      ws.close(1000, "closed");
    } catch {
      // 忽略
    }
  }

  async webSocketError(ws) {
    try {
      ws.close(1011, "error");
    } catch {
      // 忽略
    }
  }
}
