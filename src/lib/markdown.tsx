import React, { Fragment } from "react";
import { openExternalUrl } from "./ipc";
import { isSafeExternalHttpUrl } from "./format";

/** v31.17：剥离 Muse 内部 UI 占位标签 [[hatch_widget:...]]（含换行收尾空行清理）。 */
export function stripInternalWidgetTags(text: string): string {
  if (!text || !text.includes("[[hatch_widget:")) return text;
  let out = "";
  let rest = text;
  while (true) {
    const start = rest.indexOf("[[hatch_widget:");
    if (start < 0) {
      out += rest;
      break;
    }
    out += rest.slice(0, start);
    const after = rest.indexOf("]]", start);
    if (after < 0) break;
    rest = rest.slice(after + 2);
    rest = rest.replace(/^\s*\n/, "");
  }
  return out.replace(/\n{3,}/g, "\n\n").trimEnd();
}

export function stripNoteActionBlocksForDisplay(text: string): string {
  return text
    .replace(/```\s*(?:note_action|note-action|noteaction)\b[^\n]*\r?\n[\s\S]*?```/gi, "")
    .replace(/\n{3,}/g, "\n\n")
    .trim();
}

const INLINE_RE = /(`[^`\n]+`)|(\*\*[^*\n]+\*\*)|(\*[^*\n]+\*)|(\[[^\]\n]+\]\((https?:\/\/[^)\s]+)\))/g;

function renderInline(text: string, keyPrefix: string): React.ReactNode[] {
  const nodes: React.ReactNode[] = [];
  let last = 0;
  let idx = 0;
  for (const m of text.matchAll(INLINE_RE)) {
    const start = m.index ?? 0;
    if (start > last) nodes.push(renderPlain(text.slice(last, start), `${keyPrefix}-t${idx}`));
    if (m[1]) {
      nodes.push(
        <code key={`${keyPrefix}-c${idx}`} className="md-code">
          {m[1].slice(1, -1)}
        </code>
      );
    } else if (m[2]) {
      nodes.push(<strong key={`${keyPrefix}-b${idx}`}>{renderInline(m[2].slice(2, -2), `${keyPrefix}-b${idx}`)}</strong>);
    } else if (m[3]) {
      nodes.push(<em key={`${keyPrefix}-i${idx}`}>{m[3].slice(1, -1)}</em>);
    } else if (m[4]) {
      const labelMatch = m[4].match(/^\[([^\]]+)\]\((https?:\/\/[^)\s]+)\)$/);
      if (labelMatch) {
        const label = labelMatch[1];
        const url = labelMatch[2];
        nodes.push(
          <a
            key={`${keyPrefix}-a${idx}`}
            href={url}
            className="md-link"
            onClick={(e) => {
              e.preventDefault();
              if (isSafeExternalHttpUrl(url)) void openExternalUrl(url).catch(() => {});
            }}
          >
            {label}
          </a>
        );
      }
    }
    last = start + m[0].length;
    idx += 1;
  }
  if (last < text.length) nodes.push(renderPlain(text.slice(last), `${keyPrefix}-t${idx}`));
  return nodes;
}

function renderPlain(text: string, keyPrefix: string): React.ReactNode {
  if (!text.includes("@")) return text;
  // Highlight @mentions lightly without changing text layout.
  const parts = text.split(/(@[\w\u4e00-\u9fff·\-]{1,24})/g);
  return parts.map((part, i) =>
    part.startsWith("@") && part.length > 1 ? (
      <span key={`${keyPrefix}-m${i}`} className="md-mention">
        {part}
      </span>
    ) : (
      <Fragment key={`${keyPrefix}-p${i}`}>{part}</Fragment>
    )
  );
}

function renderInlineWithBreaks(text: string, keyPrefix: string): React.ReactNode[] {
  const lines = text.split("\n");
  const out: React.ReactNode[] = [];
  lines.forEach((line, i) => {
    if (i > 0) out.push(<br key={`${keyPrefix}-br${i}`} />);
    out.push(...renderInline(line, `${keyPrefix}-l${i}`));
  });
  return out;
}

/** Lightweight safe markdown renderer (no dangerouslySetInnerHTML). */
// v39.6.5：渲染结果 LRU 缓存。全部调用方都用默认 keyPrefix "md"，
// 内部链接 onClick 只调用模块级稳定函数 openExternalUrl，返回的 React 元素树只读，按 content 缓存安全。
// v39.7.4：上限 500 → 120；单条超过 32 KB（16384 个 UTF-16 字符）不缓存——
// 防止一篇长文档 / 长输出永久钉死几 MB 的 React 元素树撑爆 WebView JS 堆。
const MARKDOWN_CACHE_LIMIT = 120;
const MARKDOWN_CACHE_MAX_LENGTH = 16384;
const markdownCache = new Map<string, React.ReactNode>();

export function renderMarkdown(content: string, keyPrefix = "md"): React.ReactNode {
  if (!content) return null;
  if (keyPrefix !== "md") return renderMarkdownUncached(content, keyPrefix);
  const cacheable = content.length <= MARKDOWN_CACHE_MAX_LENGTH;
  if (cacheable) {
    const hit = markdownCache.get(content);
    if (hit !== undefined) {
      // 命中时删旧插新，维持 LRU 顺序。
      markdownCache.delete(content);
      markdownCache.set(content, hit);
      return hit;
    }
  }
  const rendered = renderMarkdownUncached(content, keyPrefix);
  if (cacheable) {
    markdownCache.set(content, rendered);
    if (markdownCache.size > MARKDOWN_CACHE_LIMIT) {
      const oldest = markdownCache.keys().next().value;
      if (oldest !== undefined) markdownCache.delete(oldest);
    }
  }
  return rendered;
}

function renderMarkdownUncached(content: string, keyPrefix: string): React.ReactNode {
  if (!content) return null;
  const blocks: React.ReactNode[] = [];
  const fenceRe = /```([^\n`]*)\n([\s\S]*?)```/g;
  let last = 0;
  let bIdx = 0;
  for (const m of content.matchAll(fenceRe)) {
    const start = m.index ?? 0;
    if (start > last) blocks.push(renderTextBlocks(content.slice(last, start), `${keyPrefix}-bt${bIdx}`));
    const lang = (m[1] || "").trim();
    blocks.push(
      <pre key={`${keyPrefix}-code${bIdx}`} className="md-pre" data-lang={lang || undefined}>
        <code>{m[2].replace(/\n$/, "")}</code>
      </pre>
    );
    last = start + m[0].length;
    bIdx += 1;
  }
  if (last < content.length) blocks.push(renderTextBlocks(content.slice(last), `${keyPrefix}-bt${bIdx}`));
  return <>{blocks}</>;
}

function renderTextBlocks(text: string, keyPrefix: string): React.ReactNode {
  const lines = text.split("\n");
  const out: React.ReactNode[] = [];
  let listBuf: string[] = [];
  let ordered = false;
  let listKey = 0;
  const flushList = () => {
    if (listBuf.length === 0) return;
    const items = listBuf.map((li, i) => <li key={`${keyPrefix}-li${listKey}-${i}`}>{renderInline(li, `${keyPrefix}-li${listKey}-${i}`)}</li>);
    out.push(
      ordered ? (
        <ol key={`${keyPrefix}-ol${listKey}`} className="md-list">
          {items}
        </ol>
      ) : (
        <ul key={`${keyPrefix}-ul${listKey}`} className="md-list">
          {items}
        </ul>
      )
    );
    listBuf = [];
    listKey += 1;
  };
  lines.forEach((raw, i) => {
    const line = raw.replace(/\s+$/, "");
    const ul = line.match(/^\s*[-*•]\s+(.*)$/);
    const ol = line.match(/^\s*\d+[.)]\s+(.*)$/);
    if (ul || ol) {
      const isOl = Boolean(ol);
      if (listBuf.length > 0 && isOl !== ordered) flushList();
      ordered = isOl;
      listBuf.push((ul ? ul[1] : ol![1]) || "");
      return;
    }
    flushList();
    if (!line.trim()) {
      out.push(<div key={`${keyPrefix}-gap${i}`} className="md-gap" />);
      return;
    }
    const h = line.match(/^(#{1,6})\s+(.*)$/);
    if (h) {
      out.push(
        <div key={`${keyPrefix}-h${i}`} className={`md-heading md-h${Math.min(h[1].length, 4)}`}>
          {renderInline(h[2], `${keyPrefix}-h${i}`)}
        </div>
      );
      return;
    }
    const quote = line.match(/^\s*>\s?(.*)$/);
    if (quote) {
      out.push(
        <div key={`${keyPrefix}-q${i}`} className="md-quote">
          {renderInline(quote[1], `${keyPrefix}-q${i}`)}
        </div>
      );
      return;
    }
    if (/^\s*([-*_])\1{2,}\s*$/.test(line)) {
      out.push(<hr key={`${keyPrefix}-hr${i}`} className="md-hr" />);
      return;
    }
    out.push(
      <div key={`${keyPrefix}-p${i}`} className="md-p">
        {renderInlineWithBreaks(line, `${keyPrefix}-p${i}`)}
      </div>
    );
  });
  flushList();
  return <>{out}</>;
}
