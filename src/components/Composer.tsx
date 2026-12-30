import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { DirectUploadAttachment } from "../types";
import { readFileAsBase64 } from "../lib/format";
import {
  isTextFile,
  pickClipboardFiles,
  readFileHeadBytes,
  sniffBytesLookBinary,
  textLooksBinary,
  type ClipboardDataLike,
} from "../lib/attachments";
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

/**
 * v39.3：把选中的文件转成待发附件——文本只用于真正的纯文本（且通过 4KB 字节嗅探 + 全文兜底），
 * 二进制 / 未知伪装文件一律走 `isBinary: true` + `dataBase64` 上传。
 * Muse 沿用原逻辑：全部按二进制附件上传。
 */
async function buildDraftFile(file: File, providerId: string): Promise<DraftFile> {
  const name = file.name || "附件";
  const declaredMime = file.type || "";
  const binaryMime = declaredMime || "application/octet-stream";
  const toBinary = async (): Promise<DraftFile> => {
    const b64 = await readFileAsBase64(file);
    return { id: `f${++fileSeq}`, name, mimeType: binaryMime, size: file.size, isBinary: true, dataBase64: b64.base64 };
  };
  if (providerId === "muse" || !isTextFile({ name, type: declaredMime })) {
    return toBinary();
  }
  // 文本候选：先读头部 4KB 嗅探——含 \0、非法 UTF-8 / U+FFFD、高比例控制字符一律强制二进制附件上传。
  let head: Uint8Array | null = null;
  try {
    head = await readFileHeadBytes(file);
  } catch {
    head = null;
  }
  if (head && sniffBytesLookBinary(head)) {
    return toBinary();
  }
  const content = await file.text();
  // 全文兜底：即使头部干净，正文若出现乱码也强制二进制上传（绝不把二进制当纯文本发）。
  if (textLooksBinary(content)) {
    return toBinary();
  }
  return {
    id: `f${++fileSeq}`,
    name,
    mimeType: declaredMime || "text/plain",
    size: file.size,
    isBinary: false,
    textContent: content,
  };
}

/** v39.6.5：群聊 @ 候选成员（普通群聊来自成员列表；Cue 频道群聊来自群成员接口）。 */
export interface MentionCandidate {
  id: string;
  label: string;
  sub?: string;
}

/** v39.6.5：光标前是否正处于「@关键词」输入中（位于行首或空白之后，关键词不含空白与 @，最多 24 字）。 */
function matchMentionQuery(text: string, caret: number): { start: number; query: string } | null {
  const before = text.slice(0, caret);
  const m = before.match(/(?:^|\s)@([^\s@]{0,24})$/);
  if (!m) return null;
  const query = m[1] ?? "";
  return { start: caret - query.length - 1, query };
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
  /** v39.6.5：输入 @ 时弹出的候选成员列表（普通群聊 / Cue 群聊共用）。 */
  mentionCandidates?: MentionCandidate[];
  /** v39.7.1：外层聊天面板把「任意位置拖入的本地文件」交给当前输入框——由 Composer 在这里登记 addFiles 处理函数
   *  （按面板实例隔离，分屏多开时绝不会串到另一个账号的输入框）。 */
  dropHandlerRef?: { current: ((files: File[]) => void) | null };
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

export function Composer({ draftKey, providerId, placeholder, sending, compact, disabled, isIos, quote, onCancelQuote, mentionCandidates, dropHandlerRef, onSend, onError }: ComposerProps) {
  const [text, setText] = useState(() => draftTexts[draftKey] ?? "");
  const [files, setFiles] = useState<DraftFile[]>(() => draftFiles[draftKey] ?? []);
  const [listening, setListening] = useState(false);
  // v39.7.1：附件读取中计数（拖拽 / 粘贴 / + 选文件不卡 UI；读取中显示提示，发送前先等读取完成）。
  const [readingCount, setReadingCount] = useState(0);
  const readingCountRef = useRef(0);
  const readingTasksRef = useRef<Promise<void>[]>([]);
  const submitGateRef = useRef(false);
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
      setMention(null);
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

  // v39.6.5：群聊 @ 候选成员弹窗——输入/光标变化时同步匹配状态，候选最多展示 8 条。
  const [mention, setMention] = useState<{ start: number; query: string; index: number } | null>(null);
  const syncMention = useCallback(
    (nextText: string, caret: number) => {
      if (!mentionCandidates || mentionCandidates.length === 0) {
        setMention((prev) => (prev ? null : prev));
        return;
      }
      const hit = matchMentionQuery(nextText, caret);
      if (!hit) {
        setMention((prev) => (prev ? null : prev));
        return;
      }
      setMention((prev) =>
        prev && prev.start === hit.start && prev.query === hit.query ? prev : { start: hit.start, query: hit.query, index: 0 }
      );
    },
    [mentionCandidates]
  );
  const mentionList = useMemo(() => {
    if (!mention || !mentionCandidates || mentionCandidates.length === 0) return [];
    const q = mention.query.trim().toLowerCase();
    const matched = q
      ? mentionCandidates.filter(
          (c) => c.label.toLowerCase().includes(q) || (c.sub ?? "").toLowerCase().includes(q)
        )
      : mentionCandidates;
    return matched.slice(0, 8);
  }, [mention, mentionCandidates]);
  const mentionOpen = mention !== null && mentionList.length > 0;
  const mentionActiveIndex = mentionOpen && mention ? Math.min(mention.index, mentionList.length - 1) : 0;
  useEffect(() => {
    if (!mentionCandidates || mentionCandidates.length === 0) setMention((prev) => (prev ? null : prev));
  }, [mentionCandidates]);
  const insertMention = useCallback(
    (cand: MentionCandidate) => {
      if (!mention) return;
      const el = taRef.current;
      const cur = el ? el.value : draftTexts[keyRef.current] ?? "";
      const caret = el ? el.selectionStart ?? cur.length : cur.length;
      const start = Math.min(mention.start, caret);
      const before = cur.slice(0, start);
      const after = cur.slice(caret);
      const insertion = `@${cand.label} `;
      const next = before + insertion + after;
      updateText(next);
      setMention(null);
      const nextCaret = before.length + insertion.length;
      window.requestAnimationFrame(() => {
        const ta = taRef.current;
        if (!ta) return;
        ta.focus();
        try {
          ta.setSelectionRange(nextCaret, nextCaret);
        } catch {
          /* ignore */
        }
      });
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [mention, draftKey]
  );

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
    // v39.7：无占位文字后，空输入保持清爽单行高度（rows=1 原生高度）；有文字时才按 scrollHeight 自适应增高。
    if (!el.value) {
      el.style.height = "";
      return;
    }
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, compact ? 110 : 180)}px`;
  }, [compact]);

  useEffect(() => {
    autoResize();
  }, [text, autoResize]);

  // v39.3：拖入 / + 选择 / 粘贴（Ctrl+V / iOS 长按粘贴）全部走这一套；每个文件独立 await 后再合并到最新草稿，
  // 避免并发添加时互相覆盖，也避免 files+items 重复或超 6 个上限。
  // v39.7.1：拖拽 / 复制文件不卡——先让出一帧把刚松手/粘贴的 UI 渲染出来，再逐个让出事件循环读取；
  // 每个文件读完都基于最新的 draftFiles 合并，期间在输入框上方显示「读取中…」，发送前会等读取完成防止漏发。
  const addFiles = async (incoming: File[]) => {
    if (!incoming.length) return;
    if ((draftFiles[draftKey] ?? []).length >= 6) {
      onError?.(t("最多附加 6 个文件"));
      return;
    }
    const yieldFrame = () => new Promise<void>((resolve) => window.setTimeout(resolve, 0));
    await yieldFrame();
    const batchStart = readingTasksRef.current.length;
    for (const file of incoming) {
      if ((draftFiles[draftKey] ?? []).length >= 6) break;
      readingCountRef.current += 1;
      setReadingCount(readingCountRef.current);
      const task = (async () => {
        try {
          if (file.size > 50 * 1024 * 1024) {
            onErrorRef.current?.(t("「{0}」超过 50MB，已跳过", file.name));
            return;
          }
          // 逐个文件之间再让出一帧事件循环，多个大文件也不把 UI 卡死。
          await yieldFrame();
          const next = await buildDraftFile(file, providerId);
          const latest = draftFiles[draftKey] ?? [];
          if (latest.length >= 6) return;
          updateFiles([...latest, next]);
        } catch {
          onErrorRef.current?.(t("读取文件「{0}」失败", file.name));
        } finally {
          readingCountRef.current = Math.max(0, readingCountRef.current - 1);
          setReadingCount(readingCountRef.current);
        }
      })();
      readingTasksRef.current.push(task);
    }
    // 本批读取任务全部完成后，从「读取中」队列里移除（submit 只需等待仍在读取中的任务）。
    const batch = readingTasksRef.current.slice(batchStart);
    void Promise.all(batch).then(() => {
      readingTasksRef.current = readingTasksRef.current.filter((t) => !batch.includes(t));
    });
  };

  // v39.7.1：把「拖入文件 → 加入待发附件」的处理函数登记到外层传入的 ref（每次渲染刷新，始终指向最新的 addFiles）。
  useEffect(() => {
    if (!dropHandlerRef) return;
    dropHandlerRef.current = (incoming: File[]) => {
      void addFiles(incoming);
    };
    return () => {
      dropHandlerRef.current = null;
    };
  });

  const submit = async () => {
    if (sending || disabled || submitGateRef.current) return;
    // v39：点发送时先收尾正在进行的语音听写，并把最新识别结果落进草稿再读取。
    flushVoiceText();
    if (listeningRef.current) {
      listeningRef.current = false;
      setListening(false);
      void stopVoiceDictation().catch(() => {});
    }
    // v39.7.1：还有附件正在读取中 → 先等全部读取完成再发送，避免漏发附件（期间防止重复点击发送）。
    if (readingCountRef.current > 0) {
      submitGateRef.current = true;
      try {
        await Promise.all(readingTasksRef.current.slice());
      } finally {
        submitGateRef.current = false;
      }
      if (sending || disabled) return;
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
    setMention(null);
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
      onPaste={(ev) => {
        // v39.3：Ctrl+V / iOS 长按「粘贴」支持任意文件（截图、Word、PDF、Excel、PPT、TXT、压缩包…）。
        // files + items 去重收集；纯文本剪贴板（没有文件）完全不拦截，照常粘贴文字。
        const pasted = pickClipboardFiles(ev.clipboardData as unknown as ClipboardDataLike | null);
        if (pasted.length === 0) return;
        ev.preventDefault();
        void addFiles(pasted);
      }}
      onDragStart={(ev) => ev.preventDefault()}
      onDragOver={(ev) => {
        if (ev.dataTransfer?.types?.includes("Files")) ev.preventDefault();
      }}
      onDrop={(ev) => {
        const fl = ev.dataTransfer?.files;
        if (fl && fl.length > 0) {
          // v39.7.1：ev.preventDefault() 会随冒泡告知外层聊天面板「已由输入框处理」，避免同一批文件被添加两次。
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
      {files.length > 0 || readingCount > 0 ? (
        <div className="composer-tray">
          {readingCount > 0 ? (
            <span className="composer-chip composer-reading-chip" role="status" aria-live="polite">
              <span className="composer-chip-name">{t("读取中…")}</span>
              <span>{readingCount}</span>
            </span>
          ) : null}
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
          {mentionOpen ? (
            <div className="mention-popup" role="listbox" aria-label={t("候选成员")}>
              {mentionList.map((c, i) => (
                <button
                  key={c.id}
                  type="button"
                  role="option"
                  aria-selected={i === mentionActiveIndex}
                  className={`mention-item${i === mentionActiveIndex ? " active" : ""}`}
                  onMouseDown={(ev) => ev.preventDefault()}
                  onMouseEnter={() => setMention((prev) => (prev ? { ...prev, index: i } : prev))}
                  onClick={() => insertMention(c)}
                >
                  <span className="mention-item-label">{c.label}</span>
                  {c.sub ? <span className="mention-item-sub">{c.sub}</span> : null}
                </button>
              ))}
            </div>
          ) : null}
          <textarea
            ref={taRef}
            className="composer-input"
            rows={1}
            value={text}
            placeholder={placeholder}
            onChange={(ev) => {
              const next = ev.target.value;
              updateText(next);
              const composing = composingRef.current || Boolean((ev.nativeEvent as { isComposing?: boolean }).isComposing);
              if (!composing) syncMention(next, ev.target.selectionStart ?? next.length);
            }}
            onSelect={(ev) => {
              if (composingRef.current) return;
              const el = ev.currentTarget;
              syncMention(el.value, el.selectionStart ?? el.value.length);
            }}
            onCompositionStart={() => {
              composingRef.current = true;
            }}
            onCompositionEnd={(ev) => {
              composingRef.current = false;
              const el = ev.currentTarget;
              syncMention(el.value, el.selectionStart ?? el.value.length);
            }}
            onKeyDown={(ev) => {
              if (composingRef.current || ev.nativeEvent.isComposing) return;
              // v39.6.5：@ 候选弹窗打开时，方向键移动高亮、Enter/Tab 选人（而不是发送）、Escape 关闭。
              if (mentionOpen) {
                if (ev.key === "ArrowDown") {
                  ev.preventDefault();
                  setMention((prev) =>
                    prev ? { ...prev, index: (mentionActiveIndex + 1) % mentionList.length } : prev
                  );
                  return;
                }
                if (ev.key === "ArrowUp") {
                  ev.preventDefault();
                  setMention((prev) =>
                    prev
                      ? { ...prev, index: (mentionActiveIndex - 1 + mentionList.length) % mentionList.length }
                      : prev
                  );
                  return;
                }
                if (ev.key === "Escape") {
                  ev.preventDefault();
                  setMention(null);
                  return;
                }
                if (ev.key === "Enter" || ev.key === "Tab") {
                  ev.preventDefault();
                  insertMention(mentionList[mentionActiveIndex]);
                  return;
                }
              }
              if (ev.key === "Enter" && !ev.shiftKey) {
                ev.preventDefault();
                void submit().catch(() => {});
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
