/**
 * Helm Cloudflare 实时同步 Worker（v35，单文件，可直接粘贴到 Cloudflare Dashboard → Workers 部署）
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
 *        GET  /v1/room/<roomId>              HTTP 拉取最新密文（无快照时 ciphertext = null）
 *        POST /v1/room/<roomId>              HTTP 推送最新密文（body: { ciphertext, updatedAt, deviceId, deviceName, platform }）
 *        DELETE /v1/room/<roomId>            v35.2 清空房间数据（需房间 token 校验；保留 proof 防止他人抢占房间）
 *
 *   v35.2 分块存储：Durable Object SQLite 存储单值上限约 8MB，超过 CHUNK_CHARS（2MB 字符）的密文
 *   拆成多块逐块写入，另存 manifest（块数 / 总长度 / 元数据）；GET 时按 manifest 拼接还原。
 *   v35.4（H2）代号分块：每次推送使用单调递增的 generation（代号），新块写到 chunk:<gen>:<i>，
 *   全部新块写完后再原子切换 manifest，最后清理旧代号块。中断/并发拉取时 manifest 始终指向
 *   一份完整快照，彻底避免新旧块混包。仍兼容读取 v35.2 的 chunk:i 与旧版单值 ciphertext。
 *   另对 403 口令校验失败做滑动窗口限流（60 秒内 8 次）。
 *        GET  /v1/ws?room=<roomId>&token=... WebSocket 长连接：欢迎/有新快照时推送 { type: "updated", updatedAt, deviceId }，
 *                                            客户端收到后再走 HTTP 拉取密文（避免 WebSocket 单帧 1MiB 限制）
 *        WebSocket 客户端→服务端：{ type: "hello", deviceId }、{ type: "ping" }
 *        WebSocket 服务端→客户端：{ type: "welcome", updatedAt, deviceId, deviceName, platform, hasSnapshot }
 *                                 { type: "updated", updatedAt, deviceId, deviceName, platform }
 *                                 { type: "pong" }
 *   4. 绑定与迁移见 `scripts/cloudflare-sync-wrangler.toml`（Durable Object 绑定名 `HELM_SYNC_ROOM`，
 *      类名 `HelmSyncRoom`，免费套餐需使用 new_sqlite_classes）。
 */

const ROOM_ID_RE = /^[a-f0-9]{24}$/;
const ROOM_TOKEN_RE = /^[a-f0-9]{64}$/;
const MAX_BODY_BYTES = 66 * 1024 * 1024;
const MAX_CIPHERTEXT_CHARS = 64 * 1024 * 1024;
// v35.2：单块 2MB 字符（UTF-8 约 2MB），远低于 Durable Object SQLite 约 8MB 的 key+value 上限。
const CHUNK_CHARS = 2 * 1024 * 1024;
const MAX_CHUNKS = Math.ceil(MAX_CIPHERTEXT_CHARS / CHUNK_CHARS);
const MANIFEST_KEY = "manifest";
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
  "Access-Control-Allow-Methods": "GET, POST, DELETE, OPTIONS",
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
  const m = url.pathname.match(/^\/v1\/room\/([a-f0-9]{24})$/);
  if (m) room = m[1];
  if (!room) room = (url.searchParams.get("room") || "").trim().toLowerCase();
  const headerToken = (request.headers.get("x-helm-room-token") || "").trim().toLowerCase();
  const queryToken = (url.searchParams.get("token") || "").trim().toLowerCase();
  return { room, token: headerToken || queryToken };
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
        version: 3,
        chunkChars: CHUNK_CHARS,
        hint: "Helm Cloudflare 实时同步 Worker 运行中；请在 Helm 同步设置里填写本 Worker 地址与房间加密口令。",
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
    if (!isWs && request.method !== "GET" && request.method !== "POST" && request.method !== "DELETE") {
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
        if (total > MAX_CIPHERTEXT_CHARS) return { ciphertext: "", ...meta, broken: true };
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
      const state = await this.loadState();
      server.send(
        JSON.stringify({
          type: "welcome",
          room,
          updatedAt: state.updatedAt,
          deviceId: state.deviceId,
          deviceName: state.deviceName,
          platform: state.platform,
          hasSnapshot: Boolean(state.ciphertext),
        })
      );
      return new Response(null, { status: 101, webSocket: client });
    }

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
      if (ciphertext.length > MAX_CIPHERTEXT_CHARS) {
        return json(413, { ok: false, error: "ciphertext_too_large" });
      }
      const updatedAt = Number.isFinite(body.updatedAt) ? Math.floor(body.updatedAt) : 0;
      const deviceId = typeof body.deviceId === "string" ? body.deviceId.slice(0, 80) : "";
      const deviceName = typeof body.deviceName === "string" ? body.deviceName.slice(0, 120) : "";
      const platform = typeof body.platform === "string" ? body.platform.slice(0, 32) : "";
      const prevManifest = await this.ctx.storage.get(MANIFEST_KEY);
      const prevHasManifest = prevManifest && typeof prevManifest === "object";
      const prevChunks = prevHasManifest
        ? Math.max(0, Math.floor(Number(prevManifest.chunkCount) || 0))
        : 0;
      const prevHasGen =
        prevHasManifest && prevManifest.generation !== undefined && prevManifest.generation !== null;
      const prevGenPrefix = prevHasGen ? `chunk:${String(prevManifest.generation)}:` : "chunk:";
      const chunkCount = Math.max(1, Math.ceil(ciphertext.length / CHUNK_CHARS));
      if (chunkCount > MAX_CHUNKS) {
        return json(413, { ok: false, error: "ciphertext_too_large" });
      }
      // v35.4（H2）：单调递增代号（至少比上一代大 1，也至少是当前毫秒时间戳）。
      const prevGenNum = prevHasGen ? Number(prevManifest.generation) : 0;
      let generation = Math.max(Date.now(), Number.isFinite(prevGenNum) ? prevGenNum + 1 : 0);
      if (!Number.isSafeInteger(generation) || generation <= 0) generation = Date.now();
      const genPrefix = `chunk:${generation}:`;
      // 1) 先把新代号的全部块写完（此阶段 manifest 仍指向旧快照，GET 永远读到完整旧快照）。
      for (let i = 0; i < chunkCount; i++) {
        const part = ciphertext.slice(i * CHUNK_CHARS, (i + 1) * CHUNK_CHARS);
        await this.ctx.storage.put(`${genPrefix}${i}`, part);
      }
      // 2) 全部新块写完后，再原子切换 manifest（单次 put）指向新代号。
      await this.ctx.storage.put(MANIFEST_KEY, {
        version: 3,
        generation,
        chunkCount,
        totalChars: ciphertext.length,
        updatedAt,
        deviceId,
        deviceName,
        platform,
      });
      // 3) 最后清理旧代号块、中断残留的其它代号块与旧版单值快照，释放 Durable Object 存储。
      const staleKeys = [];
      for (let i = 0; i < prevChunks; i++) staleKeys.push(`${prevGenPrefix}${i}`);
      staleKeys.push("ciphertext", "updatedAt", "deviceId", "deviceName", "platform");
      try {
        if (typeof this.ctx.storage.list === "function") {
          const listed = await this.ctx.storage.list({ prefix: "chunk:" });
          for (const key of listed.keys()) {
            if (!key.startsWith(genPrefix)) staleKeys.push(key);
          }
        }
      } catch {
        // 列目录失败时仍按旧 manifest 清理
      }
      try {
        const uniqueStale = [...new Set(staleKeys)];
        if (uniqueStale.length) await this.ctx.storage.delete(uniqueStale);
      } catch {
        // 清理失败不影响本次写入结果
      }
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
