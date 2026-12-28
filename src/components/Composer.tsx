import { useCallback, useEffect, useRef, useState } from "react";
import type { DirectUploadAttachment } from "../types";
import { readFileAsBase64 } from "../lib/format";
import { resolveDragAttachment, type HelmMediaDragPayload } from "../lib/media";
import { onEvent, startVoiceDictation, stopVoiceDictation } from "../lib/ipc";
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
  /** v39：iOS 端在发送按钮旁显示语音听写麦克风按钮（点一下开始连续识别，再点一下停止）。 */
  isIos?: boolean;
  /** v39.2：当前引用目标（引用全文，不截断；预览条只做 CSS 单行省略显示） */
  quote?: { sender: string; text: string } | null;
  /** v39.2：点预览条右侧 × 取消引用 */
  onCancelQuote?: () => void;
  onSend: (text: string, attachments: DirectUploadAttachment[]) => void | Promise<void>;
  onError?: (message: string) => void;
}

/** v39：把语音听写结果接在用户开始听写前已输入的文字后面（中英混排不乱插空格）。 */
function joinDictationText(base: string, recognized: string): string {
  if (!recognized) return base;
  if (!base) return recognized;
  if (/\s$/.test(base)) return base + recognized;
  const last = base.slice(-1);
  const first = recognized.slice(0, 1);
  if (/[A-Za-z0-9]/.test(last) && /[A-Za-z0-9]/.test(first)) return `${base} ${recognized}`;
  return base + recognized;
}

export function Composer({ draftKey, providerId, placeholder, sending, compact, disabled, isIos, quote, onCancelQuote, onSend, onError }: ComposerProps) {
  const [text, setText] = useState(() => draftTexts[draftKey] ?? "");
  const [files, setFiles] = useState<DraftFile[]>(() => draftFiles[draftKey] ?? []);
  const [listening, setListening] = useState(false);
  const taRef = useRef<HTMLTextAreaElement | null>(null);
  const fileRef = useRef<HTMLInputElement | null>(null);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const keyRef = useRef(draftKey);
  const composingRef = useRef(false);
  const onErrorRef = useRef(onError);
  onErrorRef.current = onError;
  // v39：iOS 语音听写独立于快照——这里只保存「开始听写前已输入的前缀」与最新识别结果。
  const listeningRef = useRef(false);
  const voiceBaseRef = useRef("");
  const voiceLatestRef = useRef("");
  const voiceDirtyRef = useRef(false);
  const voiceTimerRef = useRef<number | null>(null);

  // swap draft when the chat key changes
  useEffect(() => {
    if (keyRef.current !== draftKey) {
      if (listeningRef.current) {
        listeningRef.current = false;
        setListening(false);
        void stopVoiceDictation().catch(() => {});
      }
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

  const applyVoiceText = useCallback((recognized: string) => {
    const k = keyRef.current;
    const next = joinDictationText(voiceBaseRef.current, recognized);
    if ((draftTexts[k] ?? "") !== next) {
      draftTexts[k] = next;
      setText(next);
    }
  }, []);

  const flushVoiceText = useCallback(() => {
    if (voiceTimerRef.current != null) {
      window.clearTimeout(voiceTimerRef.current);
      voiceTimerRef.current = null;
    }
    if (!voiceDirtyRef.current) return;
    voiceDirtyRef.current = false;
    applyVoiceText(voiceLatestRef.current);
  }, [applyVoiceText]);

  // v39：iOS 输入框语音听写——部分结果只更新本输入框自己的草稿状态（不触发 ManagerSnapshot 重建），
  // 并用 ~100ms 合并刷新（节流）让实时文字顺滑不抖。
  useEffect(() => {
    if (!isIos) return;
    let alive = true;
    const unlisteners: Array<() => void> = [];
    const track = (p: Promise<() => void>) => {
      void p.then((fn) => {
        if (alive) unlisteners.push(fn);
        else fn();
      });
    };
    track(
      onEvent("voice-dictation-text", (p) => {
        if (!listeningRef.current) return;
        voiceLatestRef.current = p.text ?? "";
        voiceDirtyRef.current = true;
        if (p.isFinal) {
          flushVoiceText();
          return;
        }
        if (voiceTimerRef.current == null) {
          voiceTimerRef.current = window.setTimeout(() => {
            voiceTimerRef.current = null;
            if (voiceDirtyRef.current) {
              voiceDirtyRef.current = false;
              applyVoiceText(voiceLatestRef.current);
            }
          }, 100);
        }
      })
    );
    track(
      onEvent("voice-dictation-state", (p) => {
        if (p.error) onErrorRef.current?.(p.error);
        if (!p.listening && listeningRef.current) {
          flushVoiceText();
          listeningRef.current = false;
          setListening(false);
        }
      })
    );
    return () => {
      alive = false;
      for (const fn of unlisteners) fn();
      if (voiceTimerRef.current != null) {
        window.clearTimeout(voiceTimerRef.current);
        voiceTimerRef.current = null;
      }
    };
  }, [isIos, applyVoiceText, flushVoiceText]);

  // 离开输入框（切会话 / 关闭聊天页）时停止仍在进行的语音听写。
  useEffect(() => {
    return () => {
      if (listeningRef.current) {
        listeningRef.current = false;
        void stopVoiceDictation().catch(() => {});
      }
    };
  }, []);

  const toggleDictation = async () => {
    if (disabled) return;
    if (listeningRef.current) {
      flushVoiceText();
      listeningRef.current = false;
      setListening(false);
      try {
        await stopVoiceDictation();
      } catch (err) {
        onError?.(String(err));
      }
      return;
    }
    voiceBaseRef.current = draftTexts[keyRef.current] ?? "";
    voiceLatestRef.current = "";
    voiceDirtyRef.current = false;
    listeningRef.current = true;
    setListening(true);
    try {
      await startVoiceDictation();
    } catch (err) {
      listeningRef.current = false;
      setListening(false);
      onError?.(String(err));
    }
  };

  // v33.2：把消息里拖过来的媒体卡片（图片 / 文档 / 其他文件）自动挂为待发送附件。
  const attachMediaPayload = useCallback(
    async (payload: HelmMediaDragPayload) => {
      const cur = [...(draftFiles[draftKey] ?? [])];
      if (cur.length >= 6) {
        onError?.(t("最多附加 6 个文件"));
        return;
      }
      try {
        const res = await resolveDragAttachment(payload, providerId);
        if (!res) {
          onError?.(t("无法读取该文件，无法挂为附件"));
          return;
        }
        if (res.size > 50 * 1024 * 1024) {
          onError?.(t("「{0}」超过 50MB，已跳过", res.name));
          return;
        }
        const next: DraftFile = {
          id: `f${++fileSeq}`,
          name: res.name,
          mimeType: res.mimeType,
          size: res.size,
          isBinary: res.isBinary,
          textContent: res.textContent,
          dataBase64: res.dataBase64,
        };
        updateFiles([...(draftFiles[draftKey] ?? []), next]);
      } catch (err) {
        onError?.(String(err));
      }
    },
    [draftKey, providerId, onError]
  );

  // v33.2：接收 MessageList 媒体卡片拖拽松手事件（软件内任意协议聊天 / 群聊输入框）。
  useEffect(() => {
    const el = rootRef.current;
    if (!el) return;
    const onAttach = (ev: Event) => {
      const detail = (ev as CustomEvent<HelmMediaDragPayload>).detail;
      if (detail) void attachMediaPayload(detail);
    };
    el.addEventListener("helm-attach-media", onAttach as EventListener);
    return () => el.removeEventListener("helm-attach-media", onAttach as EventListener);
  }, [attachMediaPayload]);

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
    // v39：点发送时先收尾正在进行的语音听写，并把最新识别结果落进草稿再读取。
    flushVoiceText();
    if (listeningRef.current) {
      listeningRef.current = false;
      setListening(false);
      void stopVoiceDictation().catch(() => {});
    }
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
    <div
      ref={rootRef}
      className={`composer ${compact ? "compact" : ""}`}
      data-helm-composer="1"
      onDragStart={(ev) => ev.preventDefault()}
      onDragOver={(ev) => {
        if (ev.dataTransfer?.types?.includes("Files")) ev.preventDefault();
      }}
      onDrop={(ev) => {
        const fl = ev.dataTransfer?.files;
        if (fl && fl.length > 0) {
          ev.preventDefault();
          void addFiles(Array.from(fl));
        }
      }}
    >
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
      {/* v39.2：引用预览条——发送者名 + 单行截断摘要（内部保存的是气泡全文）+ 右侧 × 取消 */}
      {quote ? (
        <div className="composer-quote" data-composer-quote="1">
          <span className="composer-quote-accent" aria-hidden="true" />
          <div className="composer-quote-body">
            <span className="composer-quote-sender">
              {t("引用")} · {quote.sender}
            </span>
            <span className="composer-quote-text">{quote.text.replace(/\s+/g, " ").trim()}</span>
          </div>
          <button
            type="button"
            className="composer-quote-x"
            title={t("取消引用")}
            aria-label={t("取消引用")}
            onClick={() => onCancelQuote?.()}
          >
            <Icon name="close" size={11} strokeWidth={2.4} />
          </button>
        </div>
      ) : null}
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
        {isIos ? (
          <button
            type="button"
            className={`composer-mic${listening ? " listening" : ""}`}
            title={listening ? t("停止语音输入") : t("语音输入（点一下开始，再点一下停止）")}
            aria-label={listening ? t("停止语音输入") : t("语音输入")}
            aria-pressed={listening}
            disabled={disabled}
            onClick={() => void toggleDictation()}
          >
            <Icon name="microphone" size={17} strokeWidth={2.0} />
          </button>
        ) : null}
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
