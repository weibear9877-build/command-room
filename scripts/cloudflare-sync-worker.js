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

const JSON_HEADERS = {
  "Content-Type": "application/json; charset=utf-8",
  "Cache-Control": "no-store",
  "X-Content-Type-Options": "nosniff",
};

const CORS_HEADERS = {
  "Access-Control-Allow-Origin": "*",
  "Access-Control-Allow-Methods": "GET, POST, OPTIONS",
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
        version: 1,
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
    if (!isWs && request.method !== "GET" && request.method !== "POST") {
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
    const allowed = await this.verifyOrClaimToken(token);
    if (!allowed) {
      return json(403, { ok: false, error: "room_token_mismatch" });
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
      await this.ctx.storage.put({
        ciphertext,
        updatedAt,
        deviceId,
        deviceName,
        platform,
      });
      this.broadcast(
        { type: "updated", updatedAt, deviceId, deviceName, platform },
        deviceId
      );
      return json(200, { ok: true, updatedAt, size: ciphertext.length });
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
