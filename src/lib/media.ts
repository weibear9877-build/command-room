import { cacheMediaUrlToCache, loadCachedMedia } from "./ipc";
import { isTextFile, textLooksBinary } from "./attachments";

// ================= v33.2：协议聊天媒体卡片拖拽（软件内附件 / Windows 原生拖出） =================

/** v33.2：媒体卡片拖拽载荷（软件内拖到输入框附件 / 拖到 Windows 外部转 OLE 文件拖放）。 */
export interface HelmMediaDragPayload {
  localPath: string;
  url: string;
  name: string;
  mimeType: string;
  kind: string;
  providerId: string;
  accountUuid: string;
}

/** v33.2：远程外链 → 已拉进本地缓存的文件名（下好后即可秒拖 / 秒挂附件）。 */
const cachedByUrl = new Map<string, string>();

export function rememberCachedMediaUrl(url: string, cacheFile: string): void {
  const key = url.trim();
  if (key && cacheFile.trim()) {
    cachedByUrl.set(key, cacheFile.trim());
    // v39.7.5：远程外链→缓存文件映射也有上限（只保留最近 200 条），绝不只进不出。
    while (cachedByUrl.size > 200) {
      const oldest = cachedByUrl.keys().next().value as string | undefined;
      if (oldest === undefined) break;
      cachedByUrl.delete(oldest);
    }
  }
}

export function lookupCachedMediaUrl(url: string): string {
  return cachedByUrl.get(url.trim()) ?? "";
}

/** v39.3：判断附件是否应按「文本文件」内联发送（与 Composer 选文件共用同一套严格类型判定，不再用裸 xml 子串）。 */
export function isTextLikeAttachment(name: string, mimeType: string, providerId: string): boolean {
  if (providerId === "muse") return false;
  return isTextFile({ name, type: mimeType });
}

export interface ResolvedDragAttachment {
  name: string;
  mimeType: string;
  size: number;
  isBinary: boolean;
  textContent?: string;
  dataBase64?: string;
  localPath: string;
}

/** v33.2：把媒体卡片拖拽载荷解析成可挂入输入框的附件数据。
 *  - 已有本地缓存（localPath）：直接 load_cached_media 读内容；
 *  - 纯远程外链：带所属账号 Cookie / 代理由后端拉进媒体缓存（cache_media_url_to_cache）并记住映射，之后可秒拖。 */
export async function resolveDragAttachment(
  payload: HelmMediaDragPayload,
  targetProviderId: string
): Promise<ResolvedDragAttachment | null> {
  let cacheFile = (payload.localPath ?? "").trim() || lookupCachedMediaUrl(payload.url ?? "");
  let res;
  if (cacheFile) {
    res = await loadCachedMedia(cacheFile);
  } else {
    const url = (payload.url ?? "").trim();
    if (!url || !(/^https?:\/\//i.test(url) || url.startsWith("data:"))) return null;
    res = await cacheMediaUrlToCache({
      url,
      suggestedName: payload.name || "附件",
      providerId: payload.providerId || null,
      accountUuid: payload.accountUuid || null,
    });
    cacheFile = res.filename;
    rememberCachedMediaUrl(url, cacheFile);
  }
  const name = (payload.name ?? "").trim() || res.filename || "附件";
  const mimeType = res.mimeType || payload.mimeType || "application/octet-stream";
  const textLike = isTextLikeAttachment(name, mimeType, targetProviderId);
  // v39.3：即使类型像文本，若后端预览文本本身是乱码（含 U+FFFD/控制字符/二进制汤），一律改走二进制附件上传。
  if (textLike && res.textContent != null && !textLooksBinary(res.textContent)) {
    return {
      name,
      mimeType: mimeType || "text/plain",
      size: res.sizeBytes || 0,
      isBinary: false,
      textContent: res.textContent,
      localPath: cacheFile,
    };
  }
  return {
    name,
    mimeType,
    size: res.sizeBytes || 0,
    isBinary: true,
    dataBase64: res.dataBase64,
    localPath: cacheFile,
  };
}

/**
 * v32.2 memory: every cached media file used to stay in these two maps (and its blob: URL / text
 * preview) for the whole lifetime of a long-running session. They are now LRU-bounded: the least
 * recently used entries are revoked (URL.revokeObjectURL) and dropped once the cap is exceeded.
 */
const MEDIA_URL_CACHE_MAX = 30;
const MEDIA_TEXT_PREVIEW_CACHE_MAX = 200;

const mediaUrlCache = new Map<string, string>();
const mediaPending = new Map<string, Promise<string>>();
export const mediaTextPreviewCache = new Map<string, string | null>();
// v35.2：引用计数——屏幕上正在显示的媒体（已挂载的 <img>/<video>/<audio>）被 retain，卸载时 release；
// LRU 淘汰只挑引用计数为 0 的旧项，绝不会 revoke 正在显示的 blob URL（修长对话图片变破图）。
const mediaRefCounts = new Map<string, number>();

/** v35.2：组件挂载 / 使用某个缓存媒体时 +1 引用，避免被 LRU 提前 revoke。 */
export function retainMediaBlobUrl(cacheFile: string): void {
  const key = cacheFile.trim();
  if (!key) return;
  mediaRefCounts.set(key, (mediaRefCounts.get(key) ?? 0) + 1);
}

/** v35.2：组件卸载 / 不再使用该媒体时 -1 引用（引用归零后才会被 LRU 淘汰）。 */
export function releaseMediaBlobUrl(cacheFile: string): void {
  const key = cacheFile.trim();
  if (!key) return;
  const next = (mediaRefCounts.get(key) ?? 0) - 1;
  if (next > 0) {
    mediaRefCounts.set(key, next);
    return;
  }
  mediaRefCounts.delete(key);
  evictUnreferencedMediaUrls();
}

function revokeMediaEntry(key: string): void {
  const oldUrl = mediaUrlCache.get(key);
  mediaUrlCache.delete(key);
  mediaTextPreviewCache.delete(key);
  mediaRefCounts.delete(key);
  if (oldUrl) {
    try {
      URL.revokeObjectURL(oldUrl);
    } catch {
      // ignore
    }
  }
}

/** v35.2：只在超出上限时淘汰“引用计数为 0”的最旧项；全部在用则宁可暂时超限也不破图。 */
function evictUnreferencedMediaUrls(): void {
  if (mediaUrlCache.size <= MEDIA_URL_CACHE_MAX) return;
  for (const key of Array.from(mediaUrlCache.keys())) {
    if (mediaUrlCache.size <= MEDIA_URL_CACHE_MAX) break;
    if ((mediaRefCounts.get(key) ?? 0) > 0) continue;
    revokeMediaEntry(key);
  }
}

/** Move an entry to the most-recently-used end of the Map (Map preserves insertion order). */
function touch<K, V>(map: Map<K, V>, key: K, value: V): void {
  if (map.has(key)) map.delete(key);
  map.set(key, value);
}

function setMediaTextPreview(cacheFile: string, text: string): void {
  touch(mediaTextPreviewCache, cacheFile, text);
  while (mediaTextPreviewCache.size > MEDIA_TEXT_PREVIEW_CACHE_MAX) {
    const oldest = mediaTextPreviewCache.keys().next().value as string | undefined;
    if (oldest === undefined) break;
    mediaTextPreviewCache.delete(oldest);
  }
}

function putMediaUrl(cacheFile: string, url: string): void {
  touch(mediaUrlCache, cacheFile, url);
  // v35.2：超出上限时只淘汰未被引用的最旧项（正在屏幕上的媒体不会被 revoke）。
  evictUnreferencedMediaUrls();
}

/** Loads a cached local media file via the backend (load_cached_media) into a blob: URL. */
export function getOrCreateMediaBlobUrl(cacheFile: string): Promise<string> {
  const cached = mediaUrlCache.get(cacheFile);
  if (cached) {
    touch(mediaUrlCache, cacheFile, cached);
    return Promise.resolve(cached);
  }
  const pending = mediaPending.get(cacheFile);
  if (pending) return pending;
  const p = loadCachedMedia(cacheFile)
    .then((payload) => {
      const bin = atob(payload.dataBase64);
      const bytes = new Uint8Array(bin.length);
      for (let i = 0; i < bin.length; i += 1) bytes[i] = bin.charCodeAt(i);
      const blob = new Blob([bytes], { type: payload.mimeType || "application/octet-stream" });
      const url = URL.createObjectURL(blob);
      putMediaUrl(cacheFile, url);
      if (payload.textContent != null) setMediaTextPreview(cacheFile, payload.textContent);
      return url;
    })
    .finally(() => {
      mediaPending.delete(cacheFile);
    });
  mediaPending.set(cacheFile, p);
  return p;
}

export function peekCachedMediaUrl(cacheFile: string): string | undefined {
  const url = mediaUrlCache.get(cacheFile);
  if (url) touch(mediaUrlCache, cacheFile, url);
  return url;
}

/** v39.7.5：切换会话时释放不再需要的媒体缓存——只淘汰引用计数为 0 的旧 blob URL（当前屏幕仍在显示的图片绝不破坏），
 *  并把文本预览缓存收紧到最近 20 条，避免长时间使用后旧会话的图片解码与预览文本一直常驻内存。 */
export function trimMediaCachesForChatSwitch(): void {
  for (const key of Array.from(mediaUrlCache.keys())) {
    if (mediaUrlCache.size <= 8) break;
    if ((mediaRefCounts.get(key) ?? 0) > 0) continue;
    revokeMediaEntry(key);
  }
  if (mediaTextPreviewCache.size > 20) {
    const keys = Array.from(mediaTextPreviewCache.keys());
    for (const k of keys.slice(0, keys.length - 20)) mediaTextPreviewCache.delete(k);
  }
}

/** v32.2: drop every cached blob URL (e.g. before reloading / logging a profile out). */
export function clearMediaBlobCache(): void {
  for (const url of mediaUrlCache.values()) {
    try {
      URL.revokeObjectURL(url);
    } catch {
      // ignore
    }
  }
  mediaUrlCache.clear();
  mediaTextPreviewCache.clear();
  mediaPending.clear();
  mediaRefCounts.clear();
}
