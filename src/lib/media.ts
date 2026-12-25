import { loadCachedMedia } from "./ipc";

const mediaUrlCache = new Map<string, string>();
const mediaPending = new Map<string, Promise<string>>();
export const mediaTextPreviewCache = new Map<string, string | null>();

/** Loads a cached local media file via the backend (load_cached_media) into a blob: URL. */
export function getOrCreateMediaBlobUrl(cacheFile: string): Promise<string> {
  const cached = mediaUrlCache.get(cacheFile);
  if (cached) return Promise.resolve(cached);
  const pending = mediaPending.get(cacheFile);
  if (pending) return pending;
  const p = loadCachedMedia(cacheFile)
    .then((payload) => {
      const bin = atob(payload.dataBase64);
      const bytes = new Uint8Array(bin.length);
      for (let i = 0; i < bin.length; i += 1) bytes[i] = bin.charCodeAt(i);
      const blob = new Blob([bytes], { type: payload.mimeType || "application/octet-stream" });
      const url = URL.createObjectURL(blob);
      mediaUrlCache.set(cacheFile, url);
      if (payload.textContent != null) mediaTextPreviewCache.set(cacheFile, payload.textContent);
      return url;
    })
    .finally(() => {
      mediaPending.delete(cacheFile);
    });
  mediaPending.set(cacheFile, p);
  return p;
}

export function peekCachedMediaUrl(cacheFile: string): string | undefined {
  return mediaUrlCache.get(cacheFile);
}
