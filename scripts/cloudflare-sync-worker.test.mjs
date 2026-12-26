// Helm v35 · cloudflare-sync-worker.js 的本地仿真测试（Node 22，无外部依赖）
// 运行：node --test scripts/cloudflare-sync-worker.test.mjs
// 说明：用最小化的 Durable Object / WebSocketPair / Response 仿真 Cloudflare 运行时，
//       验证路由、房间口令校验（TOFU proof）、HTTP 拉取/推送与 WebSocket 推送广播。
import test from "node:test";
import assert from "node:assert/strict";

class FakeResponse {
  constructor(body, init = {}) {
    this.body = body == null ? null : String(body);
    this.status = init.status ?? 200;
    this.headers = new Headers(init.headers || {});
    this.webSocket = init.webSocket ?? null;
  }
  async json() {
    return JSON.parse(this.body);
  }
  async text() {
    return this.body == null ? "" : this.body;
  }
}
globalThis.Response = FakeResponse;

class FakeSocket {
  constructor() {
    this.peer = null;
    this.attachment = null;
    this.received = [];
    this.closed = false;
  }
  send(data) {
    this.received.push(String(data));
  }
  serializeAttachment(value) {
    this.attachment = value;
  }
  deserializeAttachment() {
    return this.attachment;
  }
  close() {
    this.closed = true;
  }
}

class FakeWebSocketPair {
  constructor() {
    const client = new FakeSocket();
    const server = new FakeSocket();
    client.peer = server;
    server.peer = client;
    this[0] = client;
    this[1] = server;
  }
  [Symbol.iterator]() {
    return [this[0], this[1]][Symbol.iterator]();
  }
}
globalThis.WebSocketPair = FakeWebSocketPair;

function makeRequest(method, url, { token, body } = {}) {
  const headers = new Headers();
  if (token) headers.set("x-helm-room-token", token);
  if (url.includes("/v1/ws")) headers.set("upgrade", "websocket");
  return {
    method,
    url,
    headers,
    json: async () => JSON.parse(body),
  };
}

function makeRoomEnv() {
  const rooms = new Map();
  return {
    HELM_SYNC_ROOM: {
      idFromName(name) {
        return name;
      },
      get(id) {
        if (!rooms.has(id)) {
          const store = new Map();
          const sockets = [];
          const ctx = {
            storage: {
              get: async (key) => {
                if (Array.isArray(key)) {
                  const out = new Map();
                  for (const k of key) {
                    if (store.has(k)) out.set(k, store.get(k));
                  }
                  return out;
                }
                return store.has(key) ? store.get(key) : undefined;
              },
              put: async (keyOrObject, value) => {
                if (typeof keyOrObject === "string") {
                  store.set(keyOrObject, value);
                  return;
                }
                for (const [k, v] of Object.entries(keyOrObject)) store.set(k, v);
              },
            },
            getWebSockets: () => sockets.slice(),
            acceptWebSocket: (ws) => {
              sockets.push(ws);
            },
          };
          const mod = new modRef.HelmSyncRoom(ctx, {});
          rooms.set(id, { mod, sockets, store });
        }
        return rooms.get(id).mod;
      },
      _rooms: rooms,
    },
  };
}

const modRef = await import("./cloudflare-sync-worker.js");
const worker = modRef.default;

const ROOM = "a".repeat(24);
const TOKEN_A = "1".repeat(64);
const TOKEN_B = "2".repeat(64);
const BASE = "https://helm-sync.example.workers.dev";

test("health endpoint responds ok", async () => {
  const env = makeRoomEnv();
  const res = await worker.fetch(makeRequest("GET", `${BASE}/v1/health`), env);
  assert.equal(res.status, 200);
  const body = await res.json();
  assert.equal(body.ok, true);
  assert.equal(body.service, "helm-cf-sync");
});

test("rejects malformed room id / token", async () => {
  const env = makeRoomEnv();
  const badRoom = await worker.fetch(
    makeRequest("GET", `${BASE}/v1/room/zzz`, { token: TOKEN_A }),
    env
  );
  assert.equal(badRoom.status, 400);
  const badToken = await worker.fetch(
    makeRequest("GET", `${BASE}/v1/room/${ROOM}`, { token: "xyz" }),
    env
  );
  assert.equal(badToken.status, 400);
});

test("empty room GET returns hasSnapshot=false and null ciphertext", async () => {
  const env = makeRoomEnv();
  const res = await worker.fetch(
    makeRequest("GET", `${BASE}/v1/room/${ROOM}`, { token: TOKEN_A }),
    env
  );
  assert.equal(res.status, 200);
  const body = await res.json();
  assert.equal(body.ok, true);
  assert.equal(body.hasSnapshot, false);
  assert.equal(body.ciphertext, null);
});

test("POST stores ciphertext, GET returns it, wrong passphrase token gets 403", async () => {
  const env = makeRoomEnv();
  const post = await worker.fetch(
    makeRequest("POST", `${BASE}/v1/room/${ROOM}`, {
      token: TOKEN_A,
      body: JSON.stringify({
        ciphertext: "ENCRYPTED_BLOB_V1",
        updatedAt: 1700000000000,
        deviceId: "dev-a",
        deviceName: "PC-A",
        platform: "windows",
      }),
    }),
    env
  );
  assert.equal(post.status, 200);
  assert.equal((await post.json()).ok, true);

  const get = await worker.fetch(
    makeRequest("GET", `${BASE}/v1/room/${ROOM}`, { token: TOKEN_A }),
    env
  );
  const body = await get.json();
  assert.equal(body.hasSnapshot, true);
  assert.equal(body.ciphertext, "ENCRYPTED_BLOB_V1");
  assert.equal(body.updatedAt, 1700000000000);
  assert.equal(body.deviceId, "dev-a");

  const forbidden = await worker.fetch(
    makeRequest("GET", `${BASE}/v1/room/${ROOM}`, { token: TOKEN_B }),
    env
  );
  assert.equal(forbidden.status, 403);
  const forbiddenPost = await worker.fetch(
    makeRequest("POST", `${BASE}/v1/room/${ROOM}`, {
      token: TOKEN_B,
      body: JSON.stringify({ ciphertext: "X", updatedAt: 1, deviceId: "dev-b" }),
    }),
    env
  );
  assert.equal(forbiddenPost.status, 403);
});

test("websocket welcome + updated broadcast excludes the pushing device + ping/pong", async () => {
  const env = makeRoomEnv();
  await worker.fetch(
    makeRequest("POST", `${BASE}/v1/room/${ROOM}`, {
      token: TOKEN_A,
      body: JSON.stringify({
        ciphertext: "SEED",
        updatedAt: 100,
        deviceId: "dev-a",
        deviceName: "PC-A",
        platform: "windows",
      }),
    }),
    env
  );

  const openSocket = async (deviceId) => {
    const res = await worker.fetch(
      makeRequest("GET", `${BASE}/v1/ws?room=${ROOM}&token=${TOKEN_A}&deviceId=${deviceId}`, {}),
      env
    );
    assert.equal(res.status, 101);
    const room = env.HELM_SYNC_ROOM._rooms.get(ROOM);
    const server = room.sockets[room.sockets.length - 1];
    return { res, server };
  };

  const a = await openSocket("dev-a");
  const b = await openSocket("dev-b");
  const welcomeA = JSON.parse(a.server.received[0]);
  assert.equal(welcomeA.type, "welcome");
  assert.equal(welcomeA.hasSnapshot, true);
  assert.equal(welcomeA.updatedAt, 100);

  // dev-b 的 socket 用 hello 声明设备号（模拟真实客户端）
  await env.HELM_SYNC_ROOM.get(ROOM).webSocketMessage(
    b.server,
    JSON.stringify({ type: "hello", deviceId: "dev-b" })
  );

  // dev-a 用 hello 声明设备号后由 dev-a 推送 → 不应收到自己的 updated
  await env.HELM_SYNC_ROOM.get(ROOM).webSocketMessage(
    a.server,
    JSON.stringify({ type: "hello", deviceId: "dev-a" })
  );
  a.server.received.length = 0;
  b.server.received.length = 0;

  await worker.fetch(
    makeRequest("POST", `${BASE}/v1/room/${ROOM}`, {
      token: TOKEN_A,
      body: JSON.stringify({
        ciphertext: "NEXT",
        updatedAt: 200,
        deviceId: "dev-a",
        deviceName: "PC-A",
        platform: "windows",
      }),
    }),
    env
  );
  assert.equal(a.server.received.length, 0, "sender device should not receive its own update");
  assert.equal(b.server.received.length, 1);
  const updated = JSON.parse(b.server.received[0]);
  assert.equal(updated.type, "updated");
  assert.equal(updated.updatedAt, 200);
  assert.equal(updated.deviceId, "dev-a");

  // ping → pong
  await env.HELM_SYNC_ROOM.get(ROOM).webSocketMessage(
    b.server,
    JSON.stringify({ type: "ping" })
  );
  const pong = JSON.parse(b.server.received[b.server.received.length - 1]);
  assert.equal(pong.type, "pong");

  // WS 口令错误 → 403
  const bad = await worker.fetch(
    makeRequest("GET", `${BASE}/v1/ws?room=${ROOM}&token=${TOKEN_B}`, {}),
    env
  );
  assert.equal(bad.status, 403);
});

test("invalid JSON / missing ciphertext rejected", async () => {
  const env = makeRoomEnv();
  const badJson = await worker.fetch(
    makeRequest("POST", `${BASE}/v1/room/${ROOM}`, { token: TOKEN_A, body: "{oops" }),
    env
  );
  assert.equal(badJson.status, 400);
  const missing = await worker.fetch(
    makeRequest("POST", `${BASE}/v1/room/${ROOM}`, {
      token: TOKEN_A,
      body: JSON.stringify({ updatedAt: 1 }),
    }),
    env
  );
  assert.equal(missing.status, 400);
});
