/**
 * v39.3：附件 / 剪贴板类型判定与附件卡片摘要清洗（纯逻辑，单测覆盖）。
 *
 * 根因回顾：
 * 1) 旧版 `isTextFile()` 用 `/json|xml|javascript|typescript|x-yaml|yml/.test(file.type)`，
 *    而 `.docx` / `.xlsx` / `.pptx` 的官方 MIME
 *    `application/vnd.openxmlformats-officedocument.*` 里正好含 `xml` 子串，
 *    导致二进制 ZIP 被 `file.text()` 读成乱码直接塞进聊天框（所有协议 / 群聊 / 拖入 / + / 粘贴）。
 * 2) 旧版 `MessageList` 直接渲染 `item.textPreview`，二进制文档的乱码预览也会被画进附件卡片。
 *
 * 本模块提供：
 * - `isTextFile`：明确二进制后缀黑名单 → 强二进制 MIME → 精确文本 MIME → 文本后缀 → 未知后缀/无 MIME 作为文本候选；
 * - `sniffBytesLookBinary` / `textLooksBinary`：4KB 字节嗅探 + 文本乱码启发式，未知/伪装文件强制走二进制附件上传；
 * - `sanitizeDocSnippet`：附件卡片 `media-doc-snippet` 摘要清洗（二进制/乱码返回空串不渲染）；
 * - `pickClipboardFiles`：`Ctrl+V` / iOS 长按粘贴时从 `files` + `items` 去重收集全部文件。
 */

/** 字节嗅探读取的前缀长度（文件头部 4KB）。 */
export const SNIFF_BYTES = 4096;

/** 明确的二进制黑名单后缀：凡命中一律返回 false（走二进制附件上传，绝不按文本读取）。 */
export const BINARY_FILE_EXTS: ReadonlySet<string> = new Set([
  // 办公文档（ZIP / OLE 复合二进制）
  "pdf", "doc", "docx", "docm", "dot", "dotx", "xls", "xlsx", "xlsm", "xlsb", "ppt", "pptx", "pptm", "pps", "ppsx",
  // 压缩包
  "zip", "rar", "7z", "tar", "gz", "tgz", "bz2", "tbz2", "xz", "zst", "lz4",
  // 图片
  "png", "jpg", "jpeg", "jfif", "gif", "webp", "bmp", "ico", "heic", "heif", "avif", "tif", "tiff", "svgz",
  "psd", "ai", "sketch", "fig",
  // 音视频
  "mp3", "wav", "m4a", "ogg", "oga", "flac", "aac", "wma", "opus", "mp4", "mov", "mkv", "avi", "webm", "flv",
  "wmv", "m4v", "3gp", "mpg", "mpeg",
  // 可执行 / 安装包 / 磁盘镜像 / 数据库
  "exe", "dll", "msi", "msp", "dmg", "ipa", "apk", "aab", "deb", "rpm", "appimage", "bin", "dat", "db", "sqlite",
  "sqlite3", "mdb", "accdb", "iso", "img", "pak",
  // 字体 / 字节码 / 其它二进制
  "woff", "woff2", "ttf", "otf", "eot", "wasm", "class", "jar", "pyc", "pyo", "o", "obj", "pdb", "so", "dylib",
  "epub", "mobi", "pages", "numbers", "key", "parquet", "avro",
]);

/** 明确的文本后缀（仍会做 4KB 字节嗅探 + 全文乱码兜底，防二进制伪装成 .txt）。 */
export const TEXT_FILE_EXTS: ReadonlySet<string> = new Set([
  "txt", "text", "md", "markdown", "mdx", "rst", "adoc", "log",
  "json", "jsonl", "ndjson", "json5", "csv", "tsv", "xml", "yaml", "yml", "toml", "ini", "conf", "cfg", "env",
  "properties", "js", "jsx", "mjs", "cjs", "ts", "tsx", "css", "scss", "sass", "less", "html", "htm", "xhtml",
  "vue", "svelte", "py", "rb", "php", "lua", "pl", "r", "go", "rs", "java", "kt", "kts", "swift", "c", "h", "cc",
  "cpp", "cxx", "hpp", "cs", "m", "mm", "scala", "dart", "sql", "sh", "bash", "zsh", "fish", "bat", "cmd", "ps1",
  "psm1", "gradle", "srt", "vtt", "tex", "bib",
]);

/** 精确的纯文本 MIME 白名单（绝不再用裸 `xml` / `json` 等子串匹配）。 */
const TEXT_MIME_TYPES: ReadonlySet<string> = new Set([
  "application/json",
  "application/x-json",
  "application/ld+json",
  "application/jsonl",
  "application/x-ndjson",
  "application/xml",
  "application/xhtml+xml",
  "application/atom+xml",
  "application/rss+xml",
  "application/soap+xml",
  "application/javascript",
  "application/x-javascript",
  "application/ecmascript",
  "application/typescript",
  "application/x-typescript",
  "application/x-yaml",
  "application/yaml",
  "application/x-sh",
  "application/x-shellscript",
  "application/x-bash",
  "application/x-zsh",
  "application/x-toml",
  "application/toml",
  "application/x-ini",
  "application/sql",
  "application/csv",
  "application/tab-separated-values",
  "application/x-markdown",
  "application/markdown",
  "application/x-httpd-php",
  "application/x-python-code",
  "application/x-perl",
  "application/x-ruby",
  "application/x-subrip",
]);

/** 强二进制 MIME（优先于文本后缀判定，例如 .ts 也可能是 video/mp2t）。 */
const STRONG_BINARY_MIME_TYPES: ReadonlySet<string> = new Set([
  "application/pdf",
  "application/zip",
  "application/x-zip-compressed",
  "application/gzip",
  "application/x-gzip",
  "application/x-rar-compressed",
  "application/vnd.rar",
  "application/x-7z-compressed",
  "application/x-tar",
  "application/x-bzip2",
  "application/x-xz",
  "application/zstd",
  "application/wasm",
  "application/x-msdownload",
  "application/x-msi",
  "application/vnd.android.package-archive",
  "application/x-apple-diskimage",
  "application/x-executable",
  "application/x-sharedlib",
  "application/x-mach-binary",
  "application/epub+zip",
]);

export interface FileLikeInfo {
  name?: string | null;
  type?: string | null;
}

/** 取小写后缀（不含点）；无后缀 / 隐藏文件返回空串。 */
export function fileExtension(name?: string | null): string {
  const base = String(name ?? "").trim().split(/[\\/]/).pop() ?? "";
  const idx = base.lastIndexOf(".");
  if (idx <= 0 || idx === base.length - 1) return "";
  return base.slice(idx + 1).toLowerCase();
}

export function isBinaryExtension(name?: string | null): boolean {
  return BINARY_FILE_EXTS.has(fileExtension(name));
}

export function isTextExtension(name?: string | null): boolean {
  return TEXT_FILE_EXTS.has(fileExtension(name));
}

export function normalizeMime(raw?: string | null): string {
  return String(raw ?? "").split(";")[0].trim().toLowerCase();
}

/** 精确匹配真正的文本 MIME（`text/*` 天然是文本；结构化 `+json` / `+xml` 只认 `+` 后缀）。 */
export function isTextMimeType(raw?: string | null): boolean {
  const m = normalizeMime(raw);
  if (!m) return false;
  if (m.startsWith("text/")) return true;
  if (TEXT_MIME_TYPES.has(m)) return true;
  if (/^application\/[a-z0-9.+-]*\+json$/.test(m)) return true;
  if (/^application\/[a-z0-9.-]+\+xml$/.test(m)) return true;
  return false;
}

function isGenericMime(m: string): boolean {
  return (
    !m ||
    m === "application/octet-stream" ||
    m === "binary/octet-stream" ||
    m === "application/unknown" ||
    m === "unknown/unknown" ||
    m === "application/x-unknown"
  );
}

function isStrongBinaryMime(raw?: string | null): boolean {
  const m = normalizeMime(raw);
  if (!m) return false;
  if (m.startsWith("image/") || m.startsWith("video/") || m.startsWith("audio/") || m.startsWith("font/")) {
    return true;
  }
  return STRONG_BINARY_MIME_TYPES.has(m);
}

/**
 * v39.3：严格类型判定——该文件是否应按「文本」读取并内联发送。
 * 1. 二进制黑名单后缀（.docx / .xlsx / .pptx / .pdf / .zip ...）→ 直接 false；
 * 2. 强二进制 MIME（image/* video/* audio/* font/* pdf/zip/...）→ false；
 * 3. 精确文本 MIME（text/*、application/json、application/xml、application/javascript ...）→ true；
 * 4. 明确文本后缀（.txt/.md/.json/.xml/.csv ...）→ true；
 * 5. 其它（openxmlformats / msword 等明确非文本 MIME）→ false；
 * 6. 未知后缀 / 无 MIME / application/octet-stream → 文本候选（由 `sniffBytesLookBinary` 4KB 嗅探最终决定）。
 */
export function isTextFile(file?: FileLikeInfo | null): boolean {
  if (!file) return false;
  const name = String(file.name ?? "");
  const mime = normalizeMime(file.type);
  if (isBinaryExtension(name)) return false;
  if (isStrongBinaryMime(mime)) return false;
  if (isTextMimeType(mime)) return true;
  if (isTextExtension(name)) return true;
  if (isGenericMime(mime)) return true;
  return false;
}

/**
 * v39.3：4KB 字节嗅探——包含 NUL 空字节、非法 UTF-8 / U+FFFD 替换符或高比例控制字符（排除 \t\r\n）
 * 一律视为二进制，强制走二进制附件上传（isBinary: true, dataBase64）。
 */
export function sniffBytesLookBinary(input?: Uint8Array | ArrayBuffer | null): boolean {
  if (!input) return false;
  const bytes = ArrayBuffer.isView(input)
    ? new Uint8Array(input.buffer, input.byteOffset, input.byteLength)
    : new Uint8Array(input);
  const len = Math.min(bytes.length, SNIFF_BYTES);
  if (len === 0) return false;
  let start = 0;
  if (len >= 3 && bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf) start = 3;
  let control = 0;
  for (let i = start; i < len; i += 1) {
    const b = bytes[i];
    if (b === 0) return true;
    if ((b < 0x20 && b !== 0x09 && b !== 0x0a && b !== 0x0d) || b === 0x7f) control += 1;
  }
  const scanned = len - start;
  if (scanned <= 0) return false;
  if (control > 0 && (control >= 8 || control / scanned > 0.02)) return true;
  // 严格 UTF-8 解码（允许文件超过 4KB 时在截断处少 1–3 个不完整尾字节）
  const text = decodeUtf8Prefix(bytes.subarray(0, len), len >= SNIFF_BYTES);
  if (text == null) return true;
  if (text.includes("\uFFFD")) return true;
  return false;
}

function decodeUtf8Prefix(bytes: Uint8Array, truncated: boolean): string | null {
  const maxTrim = truncated ? Math.min(3, bytes.length) : 0;
  for (let trim = 0; trim <= maxTrim; trim += 1) {
    const end = bytes.length - trim;
    try {
      return new TextDecoder("utf-8", { fatal: true }).decode(bytes.subarray(0, end));
    } catch {
      // 可能在多字节字符中间被 4KB 截断，尝试少 1–3 个尾字节
    }
  }
  return null;
}

export async function readBlobBytes(blob: Blob): Promise<Uint8Array> {
  const anyBlob = blob as Blob & { arrayBuffer?: () => Promise<ArrayBuffer> };
  if (typeof anyBlob.arrayBuffer === "function") {
    return new Uint8Array(await anyBlob.arrayBuffer());
  }
  return await new Promise<Uint8Array>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(new Uint8Array(reader.result as ArrayBuffer));
    reader.onerror = () => reject(new Error("读取文件失败"));
    reader.readAsArrayBuffer(blob);
  });
}

/** 只读取文件头部（默认 4KB）做二进制嗅探，避免把大文件整个读进内存。 */
export async function readFileHeadBytes(file: Blob, maxBytes: number = SNIFF_BYTES): Promise<Uint8Array> {
  const head = file.size > maxBytes && typeof file.slice === "function" ? file.slice(0, maxBytes) : file;
  return readBlobBytes(head);
}

function isCjkCp(cp: number): boolean {
  return (
    (cp >= 0x3400 && cp <= 0x4dbf) ||
    (cp >= 0x4e00 && cp <= 0x9fff) ||
    (cp >= 0xf900 && cp <= 0xfaff) ||
    (cp >= 0x3040 && cp <= 0x30ff) ||
    (cp >= 0xac00 && cp <= 0xd7af) ||
    (cp >= 0x20000 && cp <= 0x2fa1f)
  );
}

/**
 * v39.3：文本乱码启发式（用于附件摘要 / 全文兜底）：
 * - `\uFFFD` 替换符、NUL、控制字符（\x00-\x08 \x0B \x0C \x0E-\x1F \x7F）、C1 控制符、私用区/非字符 → 二进制；
 * - 可选打印 ASCII「乱码汤」：字符很多但几乎无空白、符号占比异常高 → 二进制。
 */
export function textLooksBinary(raw?: string | null): boolean {
  if (!raw) return false;
  const text = raw.charCodeAt(0) === 0xfeff ? raw.slice(1) : raw;
  const sample = text.length > 32768 ? text.slice(0, 32768) : text;
  let total = 0;
  let control = 0;
  let bad = 0;
  let cjk = 0;
  let alnum = 0;
  let space = 0;
  let symbol = 0;
  let other = 0;
  for (const ch of sample) {
    const cp = ch.codePointAt(0)!;
    total += 1;
    if (cp === 0) return true;
    if (cp === 0xfffd) return true;
    if ((cp < 0x20 && cp !== 0x09 && cp !== 0x0a && cp !== 0x0d) || cp === 0x7f || (cp >= 0x80 && cp <= 0x9f)) {
      control += 1;
      continue;
    }
    if (
      (cp >= 0xd800 && cp <= 0xdfff) ||
      (cp >= 0xe000 && cp <= 0xf8ff) ||
      (cp >= 0xfdd0 && cp <= 0xfdef) ||
      (cp & 0xfffe) === 0xfffe ||
      cp === 0xfeff
    ) {
      bad += 1;
      continue;
    }
    if (cp <= 0x7e) {
      if (cp === 0x20 || cp === 0x09 || cp === 0x0a || cp === 0x0d) space += 1;
      else if ((cp >= 0x30 && cp <= 0x39) || (cp >= 0x41 && cp <= 0x5a) || (cp >= 0x61 && cp <= 0x7a)) alnum += 1;
      else symbol += 1;
      continue;
    }
    if (isCjkCp(cp)) {
      cjk += 1;
      continue;
    }
    if ((cp >= 0x3000 && cp <= 0x303f) || (cp >= 0xff01 && cp <= 0xff5e) || cp === 0x200b || cp === 0x200c || cp === 0x200d) {
      // 中文标点 / 全角标点 / 零宽连接符：中性
      continue;
    }
    if (
      (cp >= 0x00a0 && cp <= 0x024f) ||
      (cp >= 0x0370 && cp <= 0x052f) ||
      (cp >= 0x2000 && cp <= 0x206f) ||
      cp >= 0x1f000
    ) {
      other += 1;
      continue;
    }
    bad += 1;
  }
  if (total === 0) return false;
  if (control > 0 && (control >= 8 || control / total > 0.02)) return true;
  if (bad > 0 && bad / total > 0.1) return true;
  if (cjk > 0 && cjk / total >= 0.15) return false;
  const nonSpace = total - space;
  if (nonSpace >= 24) {
    const symbolRatio = symbol / nonSpace;
    const alnumRatio = alnum / nonSpace;
    // 乱码汤：符号占比过半且字母/数字极少（如 `;i4l><|?4$}~=xQ0!...`）；
    // 不用「无空白 + 符号>18%」的宽规则，避免误伤压缩后的 JSON / 单行代码。
    if (symbolRatio > 0.5 && alnumRatio < 0.35) return true;
    if (space === 0 && symbolRatio > 0.35 && alnumRatio < 0.45) return true;
  }
  return false;
}

/** v39.3：二进制文档的 `textPreview` 只有确证是可读文本（有正常词句/空格或中文）才允许显示。 */
export function looksReadableSnippet(raw?: string | null): boolean {
  const s = String(raw ?? "").replace(/^\uFEFF/, "").trim();
  if (!s) return false;
  if (textLooksBinary(s)) return false;
  const sample = s.length > 1024 ? s.slice(0, 1024) : s;
  let total = 0;
  let cjk = 0;
  let letters = 0;
  let spaces = 0;
  let other = 0;
  for (const ch of sample) {
    const cp = ch.codePointAt(0)!;
    total += 1;
    if (isCjkCp(cp)) cjk += 1;
    else if ((cp >= 0x30 && cp <= 0x39) || (cp >= 0x41 && cp <= 0x5a) || (cp >= 0x61 && cp <= 0x7a)) letters += 1;
    else if (cp === 0x20 || cp === 0x09 || cp === 0x0a || cp === 0x0d) spaces += 1;
    else if (cp > 0x7e) other += 1;
  }
  if (total === 0) return false;
  if (cjk >= 2 && (cjk + letters) / total >= 0.4) return true;
  if (letters < 4) return false;
  if (spaces === 0) return false;
  const nonSpace = total - spaces;
  if (nonSpace <= 0) return false;
  if (letters / nonSpace < 0.35) return false;
  if (total >= 30 && spaces / total < 0.04) return false;
  if (other / total > 0.25) return false;
  return true;
}

export interface DocSnippetItem {
  name?: string | null;
  mimeType?: string | null;
  kind?: string | null;
}

/**
 * v39.3：附件卡片 `.media-doc-snippet` 摘要清洗（单聊 + 群聊 + 历史 + 实时，Windows + iOS 全部共用）。
 * - 任何 `\uFFFD` / 控制字符 / 乱码汤 → 返回 ""（不渲染 `.media-doc-snippet`）；
 * - PDF / DOCX / XLSX / PPTX / ZIP / 音视频 / 图片 / 可执行等二进制文件：
 *   只有预览确实是可读文本摘要才保留，否则返回 ""。
 */
export function sanitizeDocSnippet(item: DocSnippetItem | null | undefined, rawPreview?: string | null, maxLen = 140): string {
  const raw = String(rawPreview ?? "").replace(/^\uFEFF/, "").trim();
  if (!raw) return "";
  if (textLooksBinary(raw)) return "";
  const name = item?.name ?? "";
  const mime = normalizeMime(item?.mimeType);
  const binaryFile =
    isBinaryExtension(name) ||
    isStrongBinaryMime(mime) ||
    (Boolean(mime) && !isTextMimeType(mime) && !isGenericMime(mime));
  if (binaryFile && !looksReadableSnippet(raw)) return "";
  return raw.slice(0, maxLen);
}

export interface ClipboardItemLike {
  kind?: string;
  type?: string;
  getAsFile?: () => File | null;
}

export interface ClipboardDataLike {
  files?: ArrayLike<File> | null;
  items?: ArrayLike<ClipboardItemLike> | null;
}

/**
 * v39.3：`Ctrl+V` / iOS 长按「粘贴」——从 `clipboardData.files` 与 `clipboardData.items`（kind === "file"）
 * 去重收集全部文件（截图、Word、PDF、Excel、PPT、TXT、Markdown、JSON、压缩包…）。
 * 同一文件同时出现在 files 和 items 时按 `name|size|type` 去重；纯文本剪贴板返回空数组（不干扰正常粘贴文字）。
 */
export function pickClipboardFiles(clipboardData?: ClipboardDataLike | null): File[] {
  if (!clipboardData) return [];
  const out: File[] = [];
  const seenKeys = new Set<string>();
  const seenObjects = new Set<unknown>();
  const add = (f: File | null | undefined) => {
    if (!f) return;
    // 某些 WebView 对纯文本复制会附带一个 0 字节匿名占位文件——忽略，避免拦截文字粘贴
    if (!f.name && !f.type && !f.size) return;
    if (seenObjects.has(f)) return;
    const sig = `${f.name ?? ""}|${f.size ?? 0}|${f.type ?? ""}`;
    if (seenKeys.has(sig)) return;
    seenObjects.add(f);
    seenKeys.add(sig);
    out.push(f);
  };
  try {
    for (const f of Array.from(clipboardData.files ?? [])) add(f);
  } catch {
    // ignore
  }
  try {
    for (const it of Array.from(clipboardData.items ?? [])) {
      if (!it || it.kind !== "file") continue;
      try {
        add(it.getAsFile?.() ?? null);
      } catch {
        // ignore
      }
    }
  } catch {
    // ignore
  }
  return out;
}
