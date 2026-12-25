import { loadCachedMedia } from "./ipc";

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
  while (mediaUrlCache.size > MEDIA_URL_CACHE_MAX) {
    const oldest = mediaUrlCache.keys().next().value as string | undefined;
    if (oldest === undefined) break;
    const oldUrl = mediaUrlCache.get(oldest);
    mediaUrlCache.delete(oldest);
    mediaTextPreviewCache.delete(oldest);
    if (oldUrl) {
      try {
        URL.revokeObjectURL(oldUrl);
      } catch {
        // ignore
      }
    }
  }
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
}
