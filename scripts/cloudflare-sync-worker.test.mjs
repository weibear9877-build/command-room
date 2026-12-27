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

function makeRequest(method, url, { token, body, contentType } = {}) {
  const headers = new Headers();
  if (token) headers.set("x-helm-room-token", token);
  if (contentType) headers.set("content-type", contentType);
  if (url.includes("/v1/ws")) headers.set("upgrade", "websocket");
  const rawBody = body === undefined || body === null ? "" : String(body);
  return {
    method,
    url,
    headers,
    json: async () => JSON.parse(rawBody),
    text: async () => rawBody,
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
              delete: async (keys) => {
                if (Array.isArray(keys)) {
                  for (const k of keys) store.delete(k);
                } else if (typeof keys === "string") {
                  store.delete(keys);
                }
                return true;
              },
              list: async (opts = {}) => {
                const prefix = typeof opts?.prefix === "string" ? opts.prefix : "";
                const out = new Map();
                for (const [k, v] of store.entries()) {
                  if (prefix && !k.startsWith(prefix)) continue;
                  out.set(k, v);
                }
                return out;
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

// ---------------- v35.2：分块存储 / DELETE 清空房间 / 失败限流 ----------------

function bigCiphertext(chars) {
  // 用可校验的重复模式构造大密文，方便比对拼接结果是否逐字一致。
  const unit = "0123456789abcdefABCDEF+-_";
  let out = "";
  while (out.length < chars) out += unit;
  return out.slice(0, chars);
}

test("v35.2/v35.4 chunked storage splits >2MB ciphertext, GET reassembles verbatim, old generation chunks cleaned", async () => {
  const env = makeRoomEnv();
  const big = bigCiphertext(5 * 1024 * 1024 + 123); // 5MB+ → 3 块
  const post = await worker.fetch(
    makeRequest("POST", `${BASE}/v1/room/${ROOM}`, {
      token: TOKEN_A,
      body: JSON.stringify({ ciphertext: big, updatedAt: 500, deviceId: "dev-a", deviceName: "PC-A", platform: "windows" }),
    }),
    env
  );
  assert.equal(post.status, 200);
  const postBody = await post.json();
  assert.equal(postBody.ok, true);
  assert.equal(postBody.chunks, 3);
  assert.ok(Number.isSafeInteger(postBody.generation) && postBody.generation > 0);

  const store = env.HELM_SYNC_ROOM._rooms.get(ROOM).store;
  // 每块单独一行，且单块远低于 SQLite 8MB 单值上限；旧单值 ciphertext 键已不存在。
  assert.equal(store.has("ciphertext"), false);
  assert.equal(store.has("manifest"), true);
  const manifest = store.get("manifest");
  assert.equal(manifest.chunkCount, 3);
  assert.equal(manifest.totalChars, big.length);
  assert.equal(manifest.generation, postBody.generation);
  for (let i = 0; i < 3; i++) {
    const part = store.get(`chunk:${manifest.generation}:${i}`);
    assert.equal(typeof part, "string");
    assert.ok(part.length <= 2 * 1024 * 1024, "chunk must stay <= 2MB chars");
  }
  // v35.4：新代号分块不再写旧的无代号 chunk:i 键。
  assert.equal(store.has("chunk:0"), false);

  const get = await worker.fetch(
    makeRequest("GET", `${BASE}/v1/room/${ROOM}`, { token: TOKEN_A }),
    env
  );
  const body = await get.json();
  assert.equal(body.hasSnapshot, true);
  assert.equal(body.ciphertext.length, big.length);
  assert.equal(body.ciphertext, big);
  assert.equal(body.updatedAt, 500);

  // 再推一份更小的（1 块）→ 代号递增，旧代号的 3 块全部被清理
  const small = bigCiphertext(1024 * 1024);
  const post2 = await worker.fetch(
    makeRequest("POST", `${BASE}/v1/room/${ROOM}`, {
      token: TOKEN_A,
      body: JSON.stringify({ ciphertext: small, updatedAt: 600, deviceId: "dev-a" }),
    }),
    env
  );
  assert.equal(post2.status, 200);
  const post2Body = await post2.json();
  assert.equal(post2Body.chunks, 1);
  assert.ok(post2Body.generation > postBody.generation, "generation must increase monotonically");
  const manifest2 = store.get("manifest");
  assert.equal(manifest2.generation, post2Body.generation);
  assert.equal(store.has(`chunk:${manifest2.generation}:0`), true);
  for (let i = 0; i < 3; i++) {
    assert.equal(store.has(`chunk:${postBody.generation}:${i}`), false);
  }
  const get2 = await worker.fetch(
    makeRequest("GET", `${BASE}/v1/room/${ROOM}`, { token: TOKEN_A }),
    env
  );
  assert.equal((await get2.json()).ciphertext, small);
});

test("v35.4 interrupted/concurrent write never mixes chunks: manifest still points to the last complete generation", async () => {
  const env = makeRoomEnv();
  const first = bigCiphertext(3 * 1024 * 1024); // gen1: 2 块
  await worker.fetch(
    makeRequest("POST", `${BASE}/v1/room/${ROOM}`, {
      token: TOKEN_A,
      body: JSON.stringify({ ciphertext: first, updatedAt: 1000, deviceId: "dev-a" }),
    }),
    env
  );
  const store = env.HELM_SYNC_ROOM._rooms.get(ROOM).store;
  const gen1 = store.get("manifest").generation;

  // 模拟一次被中断的新推送：新代号的第 0 块写进去了，第 1 块没写完，manifest 还没切换。
  store.set("chunk:999999999999:0", "HALF_WRITTEN_NEW_GENERATION");
  store.set("chunk:999999999999:1", "INCOMPLETE");

  const get = await worker.fetch(
    makeRequest("GET", `${BASE}/v1/room/${ROOM}`, { token: TOKEN_A }),
    env
  );
  const body = await get.json();
  assert.equal(body.hasSnapshot, true);
  assert.equal(body.ciphertext, first, "GET must ignore orphan generation chunks and return the intact snapshot");
  assert.equal(store.get("manifest").generation, gen1);

  // 下一次成功推送会把残缺代号块一并清理，manifest 切到新代号。
  const second = bigCiphertext(1024 * 1024);
  const res = await worker.fetch(
    makeRequest("POST", `${BASE}/v1/room/${ROOM}`, {
      token: TOKEN_A,
      body: JSON.stringify({ ciphertext: second, updatedAt: 2000, deviceId: "dev-b" }),
    }),
    env
  );
  assert.equal(res.status, 200);
  const gen2 = store.get("manifest").generation;
  assert.ok(gen2 > gen1);
  assert.equal(store.has("chunk:999999999999:0"), false);
  assert.equal(store.has("chunk:999999999999:1"), false);
  for (let i = 0; i < 3; i++) {
    assert.equal(store.has(`chunk:${gen1}:${i}`), false);
  }
  const get2 = await worker.fetch(
    makeRequest("GET", `${BASE}/v1/room/${ROOM}`, { token: TOKEN_A }),
    env
  );
  assert.equal((await get2.json()).ciphertext, second);
});

test("v35.4 manifest pointing at an incomplete generation returns no snapshot (never half ciphertext)", async () => {
  const env = makeRoomEnv();
  await worker.fetch(
    makeRequest("GET", `${BASE}/v1/room/${ROOM}`, { token: TOKEN_A }),
    env
  );
  const store = env.HELM_SYNC_ROOM._rooms.get(ROOM).store;
  store.set("manifest", {
    version: 3,
    generation: 123456,
    chunkCount: 2,
    totalChars: 400,
    updatedAt: 50,
    deviceId: "dev-a",
    deviceName: "",
    platform: "windows",
  });
  store.set("chunk:123456:0", "A".repeat(200));
  const get = await worker.fetch(
    makeRequest("GET", `${BASE}/v1/room/${ROOM}`, { token: TOKEN_A }),
    env
  );
  const body = await get.json();
  assert.equal(body.hasSnapshot, false);
  assert.equal(body.ciphertext, null);
});

test("v35.4 legacy v35.2 chunk:i manifest (no generation) stays readable and upgrades on next POST", async () => {
  const env = makeRoomEnv();
  await worker.fetch(
    makeRequest("GET", `${BASE}/v1/room/${ROOM}`, { token: TOKEN_A }),
    env
  );
  const store = env.HELM_SYNC_ROOM._rooms.get(ROOM).store;
  store.set("manifest", {
    version: 2,
    chunkCount: 2,
    totalChars: 6,
    updatedAt: 80,
    deviceId: "old-dev",
    deviceName: "OLD",
    platform: "windows",
  });
  store.set("chunk:0", "ABC");
  store.set("chunk:1", "DEF");
  const get = await worker.fetch(
    makeRequest("GET", `${BASE}/v1/room/${ROOM}`, { token: TOKEN_A }),
    env
  );
  const body = await get.json();
  assert.equal(body.hasSnapshot, true);
  assert.equal(body.ciphertext, "ABCDEF");

  const post = await worker.fetch(
    makeRequest("POST", `${BASE}/v1/room/${ROOM}`, {
      token: TOKEN_A,
      body: JSON.stringify({ ciphertext: "NEWDATA", updatedAt: 90, deviceId: "new-dev" }),
    }),
    env
  );
  assert.equal(post.status, 200);
  const gen = store.get("manifest").generation;
  assert.ok(gen > 0);
  assert.equal(store.has("chunk:0"), false);
  assert.equal(store.has("chunk:1"), false);
  const get2 = await worker.fetch(
    makeRequest("GET", `${BASE}/v1/room/${ROOM}`, { token: TOKEN_A }),
    env
  );
  assert.equal((await get2.json()).ciphertext, "NEWDATA");
});

test("v35.2 legacy single-key snapshot remains readable after upgrade", async () => {
  const env = makeRoomEnv();
  // 先直接往模拟存储里塞旧版单值数据（模拟升级前 Worker 写入的快照）
  await worker.fetch(
    makeRequest("GET", `${BASE}/v1/room/${ROOM}`, { token: TOKEN_A }),
    env
  );
  const store = env.HELM_SYNC_ROOM._rooms.get(ROOM).store;
  store.set("ciphertext", "LEGACY_SINGLE_KEY_BLOB");
  store.set("updatedAt", 42);
  store.set("deviceId", "old-dev");
  store.set("deviceName", "OLD-PC");
  store.set("platform", "windows");
  const get = await worker.fetch(
    makeRequest("GET", `${BASE}/v1/room/${ROOM}`, { token: TOKEN_A }),
    env
  );
  const body = await get.json();
  assert.equal(body.hasSnapshot, true);
  assert.equal(body.ciphertext, "LEGACY_SINGLE_KEY_BLOB");
  assert.equal(body.updatedAt, 42);
});

test("v35.2 DELETE /v1/room requires room token and clears chunks/manifest but keeps proof", async () => {
  const env = makeRoomEnv();
  const big = bigCiphertext(3 * 1024 * 1024);
  await worker.fetch(
    makeRequest("POST", `${BASE}/v1/room/${ROOM}`, {
      token: TOKEN_A,
      body: JSON.stringify({ ciphertext: big, updatedAt: 700, deviceId: "dev-a" }),
    }),
    env
  );
  // 错误口令不能清空
  const bad = await worker.fetch(
    makeRequest("DELETE", `${BASE}/v1/room/${ROOM}`, { token: TOKEN_B }),
    env
  );
  assert.equal(bad.status, 403);

  const del = await worker.fetch(
    makeRequest("DELETE", `${BASE}/v1/room/${ROOM}`, { token: TOKEN_A }),
    env
  );
  assert.equal(del.status, 200);
  assert.equal((await del.json()).cleared, true);

  const get = await worker.fetch(
    makeRequest("GET", `${BASE}/v1/room/${ROOM}`, { token: TOKEN_A }),
    env
  );
  const body = await get.json();
  assert.equal(body.hasSnapshot, false);
  assert.equal(body.ciphertext, null);
  const store = env.HELM_SYNC_ROOM._rooms.get(ROOM).store;
  assert.equal(store.has("manifest"), false);
  assert.equal([...store.keys()].some((k) => k.startsWith("chunk:")), false);
  // proof 保留：另一口令仍然进不来（房间不会被抢占）
  const other = await worker.fetch(
    makeRequest("GET", `${BASE}/v1/room/${ROOM}`, { token: TOKEN_B }),
    env
  );
  assert.equal(other.status, 403);
});

test("v35.2 rate limits repeated wrong-token attempts (429 after 8 failures within window)", async () => {
  const env = makeRoomEnv();
  await worker.fetch(
    makeRequest("POST", `${BASE}/v1/room/${ROOM}`, {
      token: TOKEN_A,
      body: JSON.stringify({ ciphertext: "SEED", updatedAt: 1, deviceId: "dev-a" }),
    }),
    env
  );
  for (let i = 0; i < 8; i++) {
    const r = await worker.fetch(
      makeRequest("GET", `${BASE}/v1/room/${ROOM}`, { token: TOKEN_B }),
      env
    );
    assert.equal(r.status, 403);
  }
  const blocked = await worker.fetch(
    makeRequest("GET", `${BASE}/v1/room/${ROOM}`, { token: TOKEN_B }),
    env
  );
  assert.equal(blocked.status, 429);
  const body = await blocked.json();
  assert.equal(body.error, "too_many_failed_attempts");
  assert.ok(body.retryAfterMs > 0);
  // 正确口令在窗口期内也先被限流挡住（防止继续猜测）；清空失败计数后恢复
  const correctDuring = await worker.fetch(
    makeRequest("GET", `${BASE}/v1/room/${ROOM}`, { token: TOKEN_A }),
    env
  );
  assert.equal(correctDuring.status, 429);
  const store = env.HELM_SYNC_ROOM._rooms.get(ROOM).store;
  store.set("failWindowStart", Date.now() - 61 * 1000);
  const correctAfter = await worker.fetch(
    makeRequest("GET", `${BASE}/v1/room/${ROOM}`, { token: TOKEN_A }),
    env
  );
  assert.equal(correctAfter.status, 200);
  const okBody = await correctAfter.json();
  assert.equal(okBody.ciphertext, "SEED");
});

test("v35.2 read-only ?check=1 probe never claims a new room", async () => {
  const env = makeRoomEnv();
  // 空房间：返回 404 且绝不登记 proof（不能因为探测就把新手口令的房间占掉）
  const probeNew = await worker.fetch(
    makeRequest("GET", `${BASE}/v1/room/${ROOM}?check=1`, { token: TOKEN_A }),
    env
  );
  assert.equal(probeNew.status, 404);
  const store = env.HELM_SYNC_ROOM._rooms.get(ROOM).store;
  assert.equal(store.has("proof"), false);

  // 推送后房间建立 proof → check 用正确口令返回 200，错误口令 403
  await worker.fetch(
    makeRequest("POST", `${BASE}/v1/room/${ROOM}`, {
      token: TOKEN_A,
      body: JSON.stringify({ ciphertext: "EXISTING_ROOM", updatedAt: 900, deviceId: "dev-a" }),
    }),
    env
  );
  const probeOk = await worker.fetch(
    makeRequest("GET", `${BASE}/v1/room/${ROOM}?check=1`, { token: TOKEN_A }),
    env
  );
  assert.equal(probeOk.status, 200);
  assert.equal((await probeOk.json()).exists, true);
  const probeBad = await worker.fetch(
    makeRequest("GET", `${BASE}/v1/room/${ROOM}?check=1`, { token: TOKEN_B }),
    env
  );
  assert.equal(probeBad.status, 403);
});

// ---------------- v36.2：双向真·分段同步（meta / chunk / upload init-put-commit） ----------------

async function chunkedUpload(env, token, ciphertext, meta = {}) {
  const chunkChars = 2 * 1024 * 1024;
  const total = ciphertext.length;
  const chunkCount = Math.max(1, Math.ceil(total / chunkChars));
  const init = await worker.fetch(
    makeRequest("POST", `${BASE}/v1/room/${ROOM}/upload/init`, {
      token,
      contentType: "application/json",
      body: JSON.stringify({
        totalChars: total,
        chunkCount,
        updatedAt: meta.updatedAt ?? 1000,
        deviceId: meta.deviceId ?? "dev-a",
        deviceName: meta.deviceName ?? "PC-A",
        platform: meta.platform ?? "windows",
      }),
    }),
    env
  );
  const initBody = await init.json();
  assert.equal(init.status, 200, JSON.stringify(initBody));
  assert.equal(initBody.ok, true);
  assert.equal(initBody.chunkCount, chunkCount);
  const gen = initBody.generation;
  for (let i = 0; i < chunkCount; i++) {
    const part = ciphertext.slice(i * chunkChars, (i + 1) * chunkChars);
    const put = await worker.fetch(
      makeRequest("PUT", `${BASE}/v1/room/${ROOM}/upload/${gen}/${i}`, {
        token,
        contentType: "text/plain",
        body: part,
      }),
      env
    );
    const putBody = await put.json();
    assert.equal(put.status, 200, JSON.stringify(putBody));
    assert.equal(putBody.length, part.length);
  }
  const commit = await worker.fetch(
    makeRequest("POST", `${BASE}/v1/room/${ROOM}/upload/${gen}/commit`, { token, contentType: "application/json", body: "{}" }),
    env
  );
  const commitBody = await commit.json();
  assert.equal(commit.status, 200, JSON.stringify(commitBody));
  assert.equal(commitBody.ok, true);
  return { generation: gen, chunkCount, commitBody };
}

test("v36.2 meta returns usage info without ciphertext and chunked download reassembles verbatim", async () => {
  const env = makeRoomEnv();
  const big = bigCiphertext(5 * 1024 * 1024 + 321); // 3 块
  const up = await chunkedUpload(env, TOKEN_A, big, { updatedAt: 2222, deviceId: "dev-a", deviceName: "PC-A", platform: "windows" });
  assert.equal(up.chunkCount, 3);

  const metaRes = await worker.fetch(makeRequest("GET", `${BASE}/v1/room/${ROOM}/meta`, { token: TOKEN_A }), env);
  assert.equal(metaRes.status, 200);
  const meta = await metaRes.json();
  assert.equal(meta.ok, true);
  assert.equal(meta.hasSnapshot, true);
  assert.equal(meta.totalBytes, big.length);
  assert.equal(meta.ciphertextLength, big.length);
  assert.equal(meta.chunkCount, 3);
  assert.equal(meta.chunkChars, 2 * 1024 * 1024);
  assert.equal(meta.generation, up.generation);
  assert.equal(meta.updatedAt, 2222);
  assert.equal(meta.deviceId, "dev-a");
  assert.equal(meta.deviceName, "PC-A");
  assert.equal(meta.platform, "windows");
  assert.equal("ciphertext" in meta, false, "meta must never return ciphertext");
  assert.equal("chunk" in meta, false);

  // 逐块下载拼装，逐字一致
  const parts = [];
  for (let i = 0; i < meta.chunkCount; i++) {
    const res = await worker.fetch(
      makeRequest("GET", `${BASE}/v1/room/${ROOM}/chunk/${meta.generation}/${i}`, { token: TOKEN_A }),
      env
    );
    assert.equal(res.status, 200);
    const b = await res.json();
    assert.equal(b.ok, true);
    assert.equal(b.index, i);
    assert.equal(b.generation, meta.generation);
    assert.ok(b.chunk.length <= 2 * 1024 * 1024);
    parts.push(b.chunk);
  }
  const assembled = parts.join("");
  assert.equal(assembled.length, big.length);
  assert.equal(assembled, big);

  // 旧版整包 GET 仍能读到同一份快照（兼容旧客户端）
  const legacy = await worker.fetch(makeRequest("GET", `${BASE}/v1/room/${ROOM}`, { token: TOKEN_A }), env);
  assert.equal((await legacy.json()).ciphertext, big);

  // 错误的代号 → 409 generation_mismatch
  const wrongGen = await worker.fetch(
    makeRequest("GET", `${BASE}/v1/room/${ROOM}/chunk/${meta.generation - 1}/0`, { token: TOKEN_A }),
    env
  );
  assert.equal(wrongGen.status, 409);
  const wrongGenBody = await wrongGen.json();
  assert.equal(wrongGenBody.error, "generation_mismatch");
  assert.equal(wrongGenBody.generation, meta.generation);

  // 越界索引 → 404
  const outOfRange = await worker.fetch(
    makeRequest("GET", `${BASE}/v1/room/${ROOM}/chunk/${meta.generation}/${meta.chunkCount}`, { token: TOKEN_A }),
    env
  );
  assert.equal(outOfRange.status, 404);

  // 口令错误 → 403
  const forbidden = await worker.fetch(makeRequest("GET", `${BASE}/v1/room/${ROOM}/meta`, { token: TOKEN_B }), env);
  assert.equal(forbidden.status, 403);
  const forbiddenChunk = await worker.fetch(
    makeRequest("GET", `${BASE}/v1/room/${ROOM}/chunk/${meta.generation}/0`, { token: TOKEN_B }),
    env
  );
  assert.equal(forbiddenChunk.status, 403);
});

test("v36.2 empty room meta reports no snapshot", async () => {
  const env = makeRoomEnv();
  const metaRes = await worker.fetch(makeRequest("GET", `${BASE}/v1/room/${ROOM}/meta`, { token: TOKEN_A }), env);
  assert.equal(metaRes.status, 200);
  const meta = await metaRes.json();
  assert.equal(meta.hasSnapshot, false);
  assert.equal(meta.totalBytes, 0);
  assert.equal(meta.chunkCount, 0);
  assert.equal(meta.generation, 0);
});

test("v36.2 chunked upload atomically switches manifest and cleans old generation + upload records", async () => {
  const env = makeRoomEnv();
  const first = bigCiphertext(3 * 1024 * 1024); // gen1: 2 块
  const up1 = await chunkedUpload(env, TOKEN_A, first, { updatedAt: 100 });
  const store = env.HELM_SYNC_ROOM._rooms.get(ROOM).store;
  assert.equal(store.get("manifest").generation, up1.generation);
  assert.equal(store.get("manifest").version, 4);

  const second = bigCiphertext(1024 * 100 + 7); // gen2: 1 块
  const up2 = await chunkedUpload(env, TOKEN_A, second, { updatedAt: 200 });
  assert.ok(up2.generation > up1.generation, "generation must be monotonic");
  assert.equal(store.get("manifest").generation, up2.generation);
  for (let i = 0; i < 2; i++) {
    assert.equal(store.has(`chunk:${up1.generation}:${i}`), false, "old generation chunks must be cleaned");
  }
  assert.equal(store.has(`chunk:${up2.generation}:0`), true);
  assert.equal([...store.keys()].some((k) => k.startsWith("upload:")), false, "upload records cleaned after commit");

  const meta = await (await worker.fetch(makeRequest("GET", `${BASE}/v1/room/${ROOM}/meta`, { token: TOKEN_A }), env)).json();
  assert.equal(meta.generation, up2.generation);
  assert.equal(meta.totalChars, second.length);
  assert.equal(meta.updatedAt, 200);
  const chunk = await (await worker.fetch(makeRequest("GET", `${BASE}/v1/room/${ROOM}/chunk/${up2.generation}/0`, { token: TOKEN_A }), env)).json();
  assert.equal(chunk.chunk, second);
});

test("v36.2 commit rejects incomplete / mismatched-chunk uploads and keeps the last complete snapshot", async () => {
  const env = makeRoomEnv();
  const intact = bigCiphertext(2 * 1024 * 1024 + 50); // 2 块
  const upFirst = await chunkedUpload(env, TOKEN_A, intact, { updatedAt: 10 });
  const store = env.HELM_SYNC_ROOM._rooms.get(ROOM).store;

  // 开始新上传但只写第 0 块（缺第 1 块）→ commit 失败，manifest 仍指向旧快照
  const next = bigCiphertext(3 * 1024 * 1024 + 10);
  const init = await (
    await worker.fetch(
      makeRequest("POST", `${BASE}/v1/room/${ROOM}/upload/init`, {
        token: TOKEN_A,
        contentType: "application/json",
        body: JSON.stringify({ totalChars: next.length, chunkCount: 2, updatedAt: 20, deviceId: "dev-b" }),
      }),
      env
    )
  ).json();
  // chunkCount mismatch (3 MB needs 2 chunks; 2 chunks of 2MB cover 4MB ok) → still expect chunks for 3MB+10
  const part0 = next.slice(0, 2 * 1024 * 1024);
  const put0 = await worker.fetch(
    makeRequest("PUT", `${BASE}/v1/room/${ROOM}/upload/${init.generation}/0`, { token: TOKEN_A, contentType: "text/plain", body: part0 }),
    env
  );
  assert.equal(put0.status, 200);
  const commit = await worker.fetch(
    makeRequest("POST", `${BASE}/v1/room/${ROOM}/upload/${init.generation}/commit`, { token: TOKEN_A }),
    env
  );
  assert.equal(commit.status, 409);
  const commitBody = await commit.json();
  assert.equal(commitBody.error, "upload_incomplete");
  assert.deepEqual(commitBody.missing, [1]);
  assert.equal(store.get("manifest").generation, upFirst.generation, "manifest must still point at the complete snapshot");

  // 读到的仍是完整旧快照
  const whole = await (await worker.fetch(makeRequest("GET", `${BASE}/v1/room/${ROOM}`, { token: TOKEN_A }), env)).json();
  assert.equal(whole.ciphertext, intact);

  // 单块长度校验：非末块必须正好 2MB
  const badLen = await worker.fetch(
    makeRequest("PUT", `${BASE}/v1/room/${ROOM}/upload/${init.generation}/0`, { token: TOKEN_A, contentType: "text/plain", body: "short" }),
    env
  );
  assert.equal(badLen.status, 400);
  assert.equal((await badLen.json()).error, "chunk_length_mismatch");

  // 超长块 → 413
  const tooBig = await worker.fetch(
    makeRequest("PUT", `${BASE}/v1/room/${ROOM}/upload/${init.generation}/0`, {
      token: TOKEN_A,
      contentType: "text/plain",
      body: "A".repeat(2 * 1024 * 1024 + 1),
    }),
    env
  );
  assert.equal(tooBig.status, 413);

  // 未知代号上传 → 404
  const unknown = await worker.fetch(
    makeRequest("PUT", `${BASE}/v1/room/${ROOM}/upload/12345/0`, { token: TOKEN_A, contentType: "text/plain", body: "x" }),
    env
  );
  assert.equal(unknown.status, 404);

  // 之后一次成功分段上传会清理残缺代号与孤儿块
  const upNext = await chunkedUpload(env, TOKEN_A, next, { updatedAt: 30 });
  assert.ok(upNext.generation > upFirst.generation);
  assert.equal(store.has(`chunk:${init.generation}:0`), false, "orphan partial upload chunks must be cleaned");
  for (let i = 0; i < 2; i++) assert.equal(store.has(`chunk:${upFirst.generation}:${i}`), false);
  const meta = await (await worker.fetch(makeRequest("GET", `${BASE}/v1/room/${ROOM}/meta`, { token: TOKEN_A }), env)).json();
  assert.equal(meta.generation, upNext.generation);
  assert.equal(meta.totalChars, next.length);
});

test("v36.2 upload init no longer enforces the old 64MB whole-package cap (only sane single-chunk limits)", async () => {
  const env = makeRoomEnv();
  const total = 100 * 1024 * 1024 + 123; // 100MB+ → 51 块
  const init = await worker.fetch(
    makeRequest("POST", `${BASE}/v1/room/${ROOM}/upload/init`, {
      token: TOKEN_A,
      contentType: "application/json",
      body: JSON.stringify({ totalChars: total, updatedAt: 1, deviceId: "dev-a" }),
    }),
    env
  );
  assert.equal(init.status, 200);
  const initBody = await init.json();
  assert.equal(initBody.ok, true);
  assert.equal(initBody.chunkCount, Math.ceil(total / (2 * 1024 * 1024)));
  assert.ok(initBody.generation > 0);

  // 超过 512MB 总上限 → 413
  const tooBig = await worker.fetch(
    makeRequest("POST", `${BASE}/v1/room/${ROOM}/upload/init`, {
      token: TOKEN_A,
      contentType: "application/json",
      body: JSON.stringify({ totalChars: 600 * 1024 * 1024, updatedAt: 1 }),
    }),
    env
  );
  assert.equal(tooBig.status, 413);

  // 缺 totalChars → 400
  const missing = await worker.fetch(
    makeRequest("POST", `${BASE}/v1/room/${ROOM}/upload/init`, {
      token: TOKEN_A,
      contentType: "application/json",
      body: JSON.stringify({ updatedAt: 1 }),
    }),
    env
  );
  assert.equal(missing.status, 400);
});

test("v36.2 chunk downloads work for legacy single-key snapshots (generation 0) and DELETE clears upload records", async () => {
  const env = makeRoomEnv();
  await worker.fetch(makeRequest("GET", `${BASE}/v1/room/${ROOM}`, { token: TOKEN_A }), env);
  const store = env.HELM_SYNC_ROOM._rooms.get(ROOM).store;
  store.set("ciphertext", "LEGACY_SINGLE_KEY_BLOB");
  store.set("updatedAt", 42);
  store.set("deviceId", "old-dev");
  store.set("deviceName", "OLD-PC");
  store.set("platform", "windows");

  const meta = await (await worker.fetch(makeRequest("GET", `${BASE}/v1/room/${ROOM}/meta`, { token: TOKEN_A }), env)).json();
  assert.equal(meta.hasSnapshot, true);
  assert.equal(meta.generation, 0);
  assert.equal(meta.totalChars, "LEGACY_SINGLE_KEY_BLOB".length);
  assert.equal(meta.chunkCount, 1);
  const chunk = await (await worker.fetch(makeRequest("GET", `${BASE}/v1/room/${ROOM}/chunk/0/0`, { token: TOKEN_A }), env)).json();
  assert.equal(chunk.chunk, "LEGACY_SINGLE_KEY_BLOB");

  // 开始一次上传留下 upload 记录后 DELETE 房间 → upload 记录也一并清理
  await worker.fetch(
    makeRequest("POST", `${BASE}/v1/room/${ROOM}/upload/init`, {
      token: TOKEN_A,
      contentType: "application/json",
      body: JSON.stringify({ totalChars: 100, updatedAt: 1 }),
    }),
    env
  );
  await worker.fetch(makeRequest("DELETE", `${BASE}/v1/room/${ROOM}`, { token: TOKEN_A }), env);
  assert.equal(store.has("manifest"), false);
  assert.equal(store.has("ciphertext"), false);
  assert.equal([...store.keys()].some((k) => k.startsWith("upload:") || k.startsWith("chunk:")), false);
});
