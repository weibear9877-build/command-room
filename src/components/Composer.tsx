import { useCallback, useEffect, useRef, useState } from "react";
import type { DirectUploadAttachment } from "../types";
import { readFileAsBase64 } from "../lib/format";
import { Icon } from "./Icons";
import { t } from "../i18n";

interface DraftFile {
  id: string;
  name: string;
  mimeType: string;
  size: number;
  isBinary: boolean;
  textContent?: string;
  dataBase64?: string;
}

const draftTexts: Record<string, string> = {};
const draftFiles: Record<string, DraftFile[]> = {};
let fileSeq = 0;

const TEXT_EXT = /\.(txt|md|markdown|json|jsonl|csv|tsv|log|xml|yaml|yml|js|jsx|ts|tsx|css|html|htm|py|sh|ini|conf|toml)$/i;

function isTextFile(file: File): boolean {
  if (file.type.startsWith("text/")) return true;
  if (/json|xml|javascript|typescript|x-yaml|yml/.test(file.type)) return true;
  return TEXT_EXT.test(file.name);
}

export interface ComposerProps {
  draftKey: string;
  providerId: string;
  placeholder: string;
  sending: boolean;
  compact?: boolean;
  disabled?: boolean;
  onSend: (text: string, attachments: DirectUploadAttachment[]) => void | Promise<void>;
  onError?: (message: string) => void;
}

export function Composer({ draftKey, providerId, placeholder, sending, compact, disabled, onSend, onError }: ComposerProps) {
  const [text, setText] = useState(() => draftTexts[draftKey] ?? "");
  const [files, setFiles] = useState<DraftFile[]>(() => draftFiles[draftKey] ?? []);
  const taRef = useRef<HTMLTextAreaElement | null>(null);
  const fileRef = useRef<HTMLInputElement | null>(null);
  const keyRef = useRef(draftKey);
  const composingRef = useRef(false);

  // swap draft when the chat key changes
  useEffect(() => {
    if (keyRef.current !== draftKey) {
      keyRef.current = draftKey;
      setText(draftTexts[draftKey] ?? "");
      setFiles(draftFiles[draftKey] ?? []);
    }
  }, [draftKey]);

  const updateText = (next: string) => {
    setText(next);
    draftTexts[draftKey] = next;
  };
  const updateFiles = (next: DraftFile[]) => {
    setFiles(next);
    draftFiles[draftKey] = next;
  };

  const autoResize = useCallback(() => {
    const el = taRef.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, compact ? 110 : 180)}px`;
  }, [compact]);

  useEffect(() => {
    autoResize();
  }, [text, autoResize]);

  const addFiles = async (incoming: File[]) => {
    if (!incoming.length) return;
    const cur = [...(draftFiles[draftKey] ?? [])];
    const remaining = Math.max(0, 6 - cur.length);
    if (remaining === 0) {
      onError?.(t("最多附加 6 个文件"));
      return;
    }
    const picked = incoming.slice(0, remaining);
    for (const file of picked) {
      try {
        if (file.size > 50 * 1024 * 1024) {
          onError?.(t("「{0}」超过 50MB，已跳过", file.name));
          continue;
        }
        const textLike = providerId !== "muse" && isTextFile(file);
        if (textLike) {
          const content = await file.text();
          cur.push({
            id: `f${++fileSeq}`,
            name: file.name,
            mimeType: file.type || "text/plain",
            size: file.size,
            isBinary: false,
            textContent: content,
          });
        } else {
          const b64 = await readFileAsBase64(file);
          cur.push({
            id: `f${++fileSeq}`,
            name: file.name,
            mimeType: file.type || "application/octet-stream",
            size: file.size,
            isBinary: true,
            dataBase64: b64.base64,
          });
        }
      } catch {
        onError?.(t("读取文件「{0}」失败", file.name));
      }
    }
    updateFiles(cur);
  };

  const submit = async () => {
    if (sending || disabled) return;
    const base = (draftTexts[draftKey] ?? "").trim();
    const picked = draftFiles[draftKey] ?? [];
    if (!base && picked.length === 0) return;
    const textFiles = providerId === "muse" ? [] : picked.filter((f) => !f.isBinary && f.textContent != null);
    const binFiles = picked.filter((f) => (providerId === "muse" ? true : f.isBinary));
    const attachBlock = textFiles
      .map((f) => {
        const ext = f.name.includes(".") ? f.name.split(".").pop()!.toLowerCase() : "text";
        return `${t("[附件: {0}]", f.name)}\n\`\`\`${ext}\n${(f.textContent ?? "").trimEnd()}\n\`\`\``;
      })
      .join("\n\n");
    const content = [base, attachBlock].filter(Boolean).join("\n\n");
    const attachments: DirectUploadAttachment[] = binFiles
      .filter((f) => f.dataBase64 != null)
      .map((f) => ({
        name: f.name,
        mimeType: f.mimeType,
        dataBase64: f.dataBase64!,
        size: f.size,
      }));
    updateText("");
    updateFiles([]);
    if (taRef.current) taRef.current.style.height = "";
    try {
      await onSend(content, attachments);
    } catch (err) {
      // restore draft on failure
      updateText(base);
      updateFiles(picked);
      throw err;
    }
  };

  return (
    <div className={`composer ${compact ? "compact" : ""}`}>
      <input
        ref={fileRef}
        type="file"
        multiple
        hidden
        onChange={(ev) => {
          const list = Array.from(ev.target.files ?? []);
          ev.target.value = "";
          void addFiles(list);
        }}
      />
      {files.length > 0 ? (
        <div className="composer-tray">
          {files.map((f) => (
            <span key={f.id} className="composer-chip" title={f.name}>
              <span className="composer-chip-name">{f.name}</span>
              <button
                type="button"
                className="composer-chip-x"
                onClick={() => updateFiles((draftFiles[draftKey] ?? []).filter((x) => x.id !== f.id))}
                aria-label={t("移除附件")}
              >
                <Icon name="close" size={10} strokeWidth={2.4} />
              </button>
            </span>
          ))}
        </div>
      ) : null}
      <div className="composer-row">
        <button
          type="button"
          className="composer-attach"
          title={t("附加图片或文件（≤ 50MB 直接上传，最多 6 个）")}
          disabled={disabled}
          onClick={() => fileRef.current?.click()}
        >
          <Icon name="plus" size={17} strokeWidth={2.2} />
        </button>
        <div className="composer-box">
          <textarea
            ref={taRef}
            className="composer-input"
            rows={1}
            value={text}
            placeholder={placeholder}
            onChange={(ev) => updateText(ev.target.value)}
            onCompositionStart={() => {
              composingRef.current = true;
            }}
            onCompositionEnd={() => {
              composingRef.current = false;
            }}
            onKeyDown={(ev) => {
              if (ev.key === "Enter" && !ev.shiftKey && !composingRef.current && !ev.nativeEvent.isComposing) {
                ev.preventDefault();
                void submit().catch(() => {});
              }
            }}
            onPaste={(ev) => {
              const imgs = Array.from(ev.clipboardData?.files ?? []).filter((f) => f.type.startsWith("image/"));
              if (imgs.length > 0) {
                ev.preventDefault();
                void addFiles(imgs);
              }
            }}
          />
        </div>
        <button type="button" className="composer-send" title={t("发送（Enter）")} onClick={() => void submit().catch(() => {})}>
          {sending ? <span className="send-pulse" /> : <Icon name="send" size={15} strokeWidth={2.2} />}
          <span>{sending ? t("发送中…") : t("发送")}</span>
        </button>
      </div>
    </div>
  );
}

export function clearDraft(draftKey: string): void {
  draftTexts[draftKey] = "";
  draftFiles[draftKey] = [];
}
