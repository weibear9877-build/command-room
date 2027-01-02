import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import type { AccountRecord, CueAgentProfile, CueGroupMembersView, ManagerSnapshot } from "../types";
import * as api from "../lib/ipc";
import { acceptSnapshot, notifyInlineError, setCueAvatarPref, useStore } from "../lib/store";
import { localizeAccountAlias } from "../lib/quota";
import {
  CUE_AVATAR_PRESETS,
  CUE_MASCOT_COLORS,
  CUE_MASCOT_FACES,
  CUE_MASCOT_SHAPES,
  buildCueMascotDataUrl,
  cueMascotComboPref,
  lookupCueAgentAvatarPref,
  parseCueMascotComboPref,
  readCueTabs,
  readImageFileAsAvatarDataUrl,
  resolveCueAgentAvatar,
  writeCueTabs,
  type CueOpenTab,
} from "../lib/cue";
import { Icon } from "./Icons";
import { appPortalTarget, SafeAvatarImg, Spinner } from "./common";
import { t, tBackend } from "../i18n";

export function CueAgentAvatar({
  prefs,
  uid,
  name,
  isManus,
  official,
  size = 22,
}: {
  prefs: Record<string, string>;
  uid?: string | null;
  name?: string | null;
  isManus?: boolean;
  official?: { iconType?: string | null; icon?: string | null; avatarUrl?: string | null };
  size?: number;
}) {
  const av = resolveCueAgentAvatar(prefs, uid, name, isManus, official);
  if (av.kind === "img") {
    const initial = Array.from((name ?? "").trim())[0]?.toUpperCase() || "A";
    return (
      <SafeAvatarImg
        src={av.src ?? ""}
        className="cue-agent-avatar-img"
        style={{ width: size, height: size }}
        fallback={
          <span className="cue-avatar-initial" style={{ background: "#9aa0a6", width: size, height: size, fontSize: size * 0.46 }}>
            {initial}
          </span>
        }
      />
    );
  }
  if (av.kind === "emoji")
    return (
      <span className="cue-avatar-emoji" style={{ background: av.bg, width: size, height: size, fontSize: size * 0.55 }}>
        {av.emoji}
      </span>
    );
  return (
    <span className="cue-avatar-initial" style={{ background: av.bg, width: size, height: size, fontSize: size * 0.46 }}>
      {av.initial}
    </span>
  );
}

interface AvatarPickerState {
  uid: string;
  name: string;
  /** v39.7：标题里展示的昵称（账号级换头像时传账号备注名；不传则用 name / uid）。 */
  displayName?: string;
}

export function CueAvatarPicker({
  state,
  onClose,
}: {
  state: AvatarPickerState;
  onClose: () => void;
}) {
  const prefs = useStore((s) => s.cueAvatarPrefs);
  const current = lookupCueAgentAvatarPref(prefs, state.uid, state.name);
  const combo = parseCueMascotComboPref(current);
  const [mascot, setMascot] = useState(() => combo ?? { color: "#5f9fe8", shape: 1, face: 1 });
  const [urlDraft, setUrlDraft] = useState("");
  const fileRef = useRef<HTMLInputElement | null>(null);
  const pick = (value: string) => {
    setCueAvatarPref(state.uid, state.name, value);
    onClose();
  };
  return (
    <div className="cue-avatar-picker" onMouseDown={(ev) => ev.stopPropagation()}>
      <div className="cue-avatar-picker-head">
        <span>{t("选择「{0}」的头像", state.displayName ?? (state.name || state.uid))}</span>
        <button type="button" className="mini-link" onClick={onClose}>
          {t("关闭")}
        </button>
      </div>
      <div className="cue-avatar-presets">
        {CUE_AVATAR_PRESETS.map((p) => {
          const active = current === p.id || (p.id === "cue" && !current && state.name.trim().toLowerCase() === "cue");
          return (
            <button
              key={p.id}
              type="button"
              className={`cue-avatar-preset-btn ${active ? "active" : ""}`}
              title={p.label}
              onClick={() => pick(p.id)}
            >
              <span className="cue-avatar-preset-img">
                {p.img ? (
                  <img src={p.img} alt="" loading="lazy" decoding="async" draggable={false} />
                ) : (
                  <span className="cue-avatar-emoji" style={{ background: p.bg ?? "#3b82f6" }}>
                    {p.emoji}
                  </span>
                )}
              </span>
              <span className="cue-avatar-preset-label">{p.label}</span>
            </button>
          );
        })}
      </div>
      <div className="cue-mascot-combo">
        <div className="cue-mascot-combo-head">
          <span className="cue-mascot-combo-title">{t("官方吉祥物 DIY · 底色 / 身形 / 表情")}</span>
          <span className="cue-mascot-combo-preview">
            <img src={buildCueMascotDataUrl(mascot.color, mascot.shape, mascot.face)} alt="" loading="lazy" decoding="async" draggable={false} />
          </span>
          <button
            type="button"
            className="btn sm primary"
            onClick={() => pick(cueMascotComboPref(mascot.color, mascot.shape, mascot.face))}
          >
            {t("用这个")}
          </button>
        </div>
        <div className="cue-mascot-combo-row">
          <span className="cue-mascot-row-label">{t("底色")}</span>
          <div className="cue-mascot-color-row">
            {CUE_MASCOT_COLORS.map((c) => (
              <button
                key={c.color}
                type="button"
                className={`cue-mascot-color-chip ${mascot.color.toLowerCase() === c.color.toLowerCase() ? "active" : ""}`}
                title={`${c.label}${c.official ? " · 官方色" : ""}`}
                style={{ background: c.color }}
                onClick={() => setMascot((m) => ({ ...m, color: c.color }))}
              />
            ))}
          </div>
        </div>
        <div className="cue-mascot-combo-row">
          <span className="cue-mascot-row-label">{t("身形")}</span>
          <div className="cue-mascot-grid">
            {CUE_MASCOT_SHAPES.map((sp) => (
              <button
                key={sp.idx}
                type="button"
                className={`cue-mascot-chip ${mascot.shape === sp.idx ? "active" : ""}`}
                title={sp.label}
                onClick={() => setMascot((m) => ({ ...m, shape: sp.idx }))}
              >
                <img src={buildCueMascotDataUrl(mascot.color, sp.idx, mascot.face)} alt="" loading="lazy" decoding="async" draggable={false} />
              </button>
            ))}
          </div>
        </div>
        <div className="cue-mascot-combo-row">
          <span className="cue-mascot-row-label">{t("表情")}</span>
          <div className="cue-mascot-grid">
            {CUE_MASCOT_FACES.map((fc) => (
              <button
                key={fc.idx}
                type="button"
                className={`cue-mascot-chip ${mascot.face === fc.idx ? "active" : ""}`}
                title={fc.label}
                onClick={() => setMascot((m) => ({ ...m, face: fc.idx }))}
              >
                <img src={buildCueMascotDataUrl(mascot.color, mascot.shape, fc.idx)} alt="" loading="lazy" decoding="async" draggable={false} />
              </button>
            ))}
          </div>
        </div>
      </div>
      <div className="cue-avatar-picker-custom">
        <input
          className="input"
          type="text"
          placeholder={t("粘贴图片 URL 或 data:image…")}
          value={urlDraft}
          onChange={(ev) => setUrlDraft(ev.target.value)}
        />
        <button
          type="button"
          className="btn sm"
          disabled={!urlDraft.trim()}
          onClick={() => pick(`img:${urlDraft.trim()}`)}
        >
          {t("用链接")}
        </button>
        <input
          ref={fileRef}
          type="file"
          accept="image/*"
          hidden
          onChange={(ev) => {
            const f = ev.target.files?.[0];
            ev.target.value = "";
            if (!f) return;
            void readImageFileAsAvatarDataUrl(f)
              .then((dataUrl) => pick(`img:${dataUrl}`))
              .catch(() => {});
          }}
        />
        <button type="button" className="btn sm" onClick={() => fileRef.current?.click()}>
          {t("上传图片")}
        </button>
        {current ? (
          <button
            type="button"
            className="btn sm"
            onClick={() => {
              setCueAvatarPref(state.uid, state.name, "");
              onClose();
            }}
          >
            {t("恢复默认")}
          </button>
        ) : null}
      </div>
    </div>
  );
}

/**
 * v39.7：Cue 头像弹窗（桌面侧栏 / 会话顶栏 + iOS 消息与通讯录点击 Cue 账号头像打开）。
 * 第一步列出该账号下每个 Cue Agent（各自头像独立），点任意 Agent 进入 CueAvatarPicker
 * （预设 + 官方吉祥物 DIY + 图片 URL / 上传），保存写入 cueAvatarPrefs[agentUid]——
 * 每个 Agent 独立设置、独立保存、互不串扰，绝不再写账号级 acct:<uuid>。
 * 通过 portal 挂到 .app 直接子级，双端自适应不裁切。
 */
export function CueAgentAvatarModal({ acc, onClose }: { acc: AccountRecord; onClose: () => void }) {
  const liveAcc =
    useStore((s) => s.snapshot?.accounts.find((a) => a.providerId === acc.providerId && a.uuid === acc.uuid)) ?? acc;
  const prefs = useStore((s) => s.cueAvatarPrefs);
  const [selected, setSelected] = useState<{ uid: string; name: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState("");
  const agents = useMemo(
    () => (liveAcc.cueAgents ?? []).filter((a) => !a.isChannel && (a.agentUid ?? "").trim() !== ""),
    [liveAcc.cueAgents]
  );
  useEffect(() => {
    const onKey = (ev: KeyboardEvent) => {
      if (ev.key !== "Escape") return;
      if (selected) setSelected(null);
      else onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose, selected]);
  const target = appPortalTarget();
  if (!target) return null;
  const syncAgents = async () => {
    if (busy) return;
    setBusy(true);
    setErr("");
    try {
      acceptSnapshot(await api.syncCueAgents(liveAcc.uuid));
    } catch (e) {
      setErr(String(e));
    } finally {
      setBusy(false);
    }
  };
  return createPortal(
    <div
      className="cue-avatar-modal-scrim"
      onMouseDown={(ev) => {
        if (ev.target === ev.currentTarget) onClose();
      }}
    >
      <div
        className="cue-avatar-modal-card"
        role="dialog"
        aria-modal="true"
        aria-label={selected ? t("选择「{0}」的头像", selected.name) : t("选择要换头像的 Agent")}
      >
        {selected ? (
          <>
            <button type="button" className="mini-link cue-agent-picker-back" onClick={() => setSelected(null)}>
              ‹ {t("返回 Agent 列表")}
            </button>
            <CueAvatarPicker state={{ uid: selected.uid, name: selected.name, displayName: selected.name }} onClose={onClose} />
          </>
        ) : (
          <div className="cue-agent-avatar-list">
            <div className="cue-agent-avatar-list-head">
              <span>{t("选择「{0}」的 Agent 头像", localizeAccountAlias(liveAcc.alias))}</span>
              <button type="button" className="mini-link" onClick={onClose}>
                {t("关闭")}
              </button>
            </div>
            <div className="cue-agent-avatar-list-sub">{t("每个 Cue Agent 的头像独立保存、互不影响")}</div>
            {agents.length === 0 ? (
              <div className="cue-agent-avatar-empty">
                <span>{t("还没有拉取到该 Cue 账号的 Agent 列表")}</span>
                <button type="button" className="btn sm" disabled={busy} onClick={() => void syncAgents()}>
                  {busy ? t("同步中…") : t("同步 Agent")}
                </button>
              </div>
            ) : (
              agents.map((ag) => (
                <button
                  key={ag.agentUid}
                  type="button"
                  className="cue-agent-avatar-row"
                  onClick={() => setSelected({ uid: ag.agentUid, name: ag.name })}
                >
                  <CueAgentAvatar
                    prefs={prefs}
                    uid={ag.agentUid}
                    name={ag.name}
                    isManus={ag.isManus}
                    official={{ iconType: ag.iconType, icon: ag.icon, avatarUrl: ag.avatarUrl }}
                    size={34}
                  />
                  <span className="cue-agent-avatar-row-name">{ag.name}</span>
                  <span className="cue-agent-avatar-row-tag">{ag.isCustom ? t("自定义") : ag.isManus ? "Manus" : "Agent"}</span>
                  <span className="cue-agent-avatar-row-action">{t("换头像")} ›</span>
                </button>
              ))
            )}
            {err ? <div className="cue-agent-avatar-err">{err}</div> : null}
          </div>
        )}
      </div>
    </div>,
    target
  );
}

function CueGroupMembersModal({
  acc,
  cueAgents,
  groupId,
  groupName,
  onClose,
}: {
  acc: AccountRecord;
  cueAgents: CueAgentProfile[];
  groupId: string;
  groupName: string;
  onClose: () => void;
}) {
  const prefs = useStore((s) => s.cueAvatarPrefs);
  const [view, setView] = useState<CueGroupMembersView | null>(null);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [renameDraft, setRenameDraft] = useState(groupName);
  const seqRef = useRef(0);

  const load = useCallback(async () => {
    const seq = ++seqRef.current;
    setLoading(true);
    try {
      const v = await api.getCueGroupMembers(acc.uuid, groupId);
      if (seq === seqRef.current) {
        setView(v);
        setRenameDraft(v.name || groupName);
        setError("");
      }
    } catch (err) {
      if (seq === seqRef.current) setError(String(err));
    } finally {
      if (seq === seqRef.current) setLoading(false);
    }
  }, [acc.uuid, groupId, groupName]);

  useEffect(() => {
    void load();
  }, [load]);

  const members = view?.members ?? [];
  const memberIds = new Set(members.map((m) => m.agentId));
  const candidates = cueAgents.filter((a) => !a.isChannel && !a.isCustom && a.agentUid && !memberIds.has(a.agentUid));

  const add = async (agentId: string) => {
    if (busy) return;
    setBusy(true);
    try {
      acceptSnapshot(await api.addCueGroupMembers(acc.uuid, groupId, [agentId]));
      await load();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };
  const remove = async (agentId: string) => {
    if (busy || members.length <= 1) return;
    setBusy(true);
    try {
      acceptSnapshot(await api.removeCueGroupMember(acc.uuid, groupId, agentId));
      await load();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };
  const rename = async () => {
    if (busy || !renameDraft.trim()) return;
    setBusy(true);
    try {
      acceptSnapshot(await api.renameCueAgentGroup(acc.uuid, groupId, renameDraft.trim()));
      await load();
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="modal-scrim" onMouseDown={(ev) => ev.target === ev.currentTarget && onClose()}>
      <div className="modal-card promo-modal gm-modal" role="dialog" aria-modal="true">
        <div className="gm-head">
          <div className="gm-title">
            {t("群成员管理")}
            {view?.name ? ` · ${view.name}` : ""}
          </div>
          <button type="button" className="mini-link" onClick={onClose}>
            {t("关闭")}
          </button>
        </div>
        <div className="gm-rename">
          <input
            className="input"
            maxLength={48}
            placeholder={t("群聊名称")}
            value={renameDraft}
            disabled={busy || !view}
            onChange={(ev) => setRenameDraft(ev.target.value)}
          />
          <button type="button" className="btn sm" disabled={busy || !view || !renameDraft.trim()} onClick={() => void rename()}>
            {t("改群名")}
          </button>
        </div>
        {error ? <div className="inline-error">{tBackend(error)}</div> : null}
        <div className="gm-body">
          {loading && !view ? (
            <div className="gm-empty">{t("正在读取群成员…")}</div>
          ) : (
            <>
              <div className="gm-section">
                <div className="gm-section-title">
                  {t("当前成员（{0}）", members.length)}
                  {loading ? <span className="gm-refreshing">{t("刷新中…")}</span> : null}
                </div>
                <div className="gm-list">
                  {members.length === 0 ? <div className="gm-empty">{t("未读取到群成员")}</div> : null}
                  {members.map((m) => {
                    const local = cueAgents.find((a) => a.agentUid === m.agentId);
                    const name = (m.name || "").trim() && m.name !== m.agentId ? m.name : local?.name || m.name || m.agentId;
                    const sub = [m.email || "", m.sessionUid || ""].filter(Boolean).join(" · ") || m.agentId;
                    return (
                      <div key={m.agentId} className="gm-row">
                        <span className="gm-avatar">
                          <CueAgentAvatar
                            prefs={prefs}
                            uid={m.agentId}
                            name={name}
                            isManus={local?.isManus}
                            official={{ iconType: m.iconType ?? local?.iconType, icon: m.icon ?? local?.icon, avatarUrl: local?.avatarUrl }}
                            size={26}
                          />
                        </span>
                        <span className="gm-meta">
                          <span className="gm-name">{name}</span>
                          <span className="gm-sub" title={sub}>
                            {sub}
                          </span>
                        </span>
                        <button
                          type="button"
                          className="btn sm"
                          disabled={busy || members.length <= 1}
                          title={members.length <= 1 ? t("群聊至少保留 1 位成员") : t("移出群聊成员")}
                          onClick={() => void remove(m.agentId)}
                        >
                          {t("移出")}
                        </button>
                      </div>
                    );
                  })}
                </div>
              </div>
              <div className="gm-section">
                <div className="gm-section-title">{t("添加成员")}</div>
                <div className="gm-list">
                  {candidates.length === 0 ? <div className="gm-empty">{t("所有 Cue Agent 都已在群里")}</div> : null}
                  {candidates.map((a) => (
                    <div key={a.agentUid} className="gm-row">
                      <span className="gm-avatar">
                        <CueAgentAvatar
                          prefs={prefs}
                          uid={a.agentUid}
                          name={a.name}
                          isManus={a.isManus}
                          official={{ iconType: a.iconType, icon: a.icon, avatarUrl: a.avatarUrl }}
                          size={26}
                        />
                      </span>
                      <span className="gm-meta">
                        <span className="gm-name">{a.name}</span>
                        <span className="gm-sub">{a.isManus ? "Manus" : "Agent"}</span>
                      </span>
                      <button type="button" className="btn sm primary" disabled={busy} onClick={() => void add(a.agentUid)}>
                        {t("添加")}
                      </button>
                    </div>
                  ))}
                </div>
              </div>
            </>
          )}
        </div>
        <div className="gm-foot">{t("成员变动会实时写入 Cue 服务器，并自动刷新群聊列表。")}</div>
      </div>
    </div>
  );
}

export function CueHeaderBar({ acc, snapshot }: { acc: AccountRecord; snapshot: ManagerSnapshot }) {
  const cueAgents = acc.cueAgents ?? [];
  const cueAgentDirectory = cueAgents;
  const chat = (snapshot.cueDirectChats ?? []).find((c) => (c.providerId ?? "cue") === "cue" && c.accountUuid === acc.uuid);
  const cueTopicAgentUid = (() => {
    const tid = chat?.activeTopicId ?? "";
    return tid.startsWith("cue-agent-") ? tid.slice("cue-agent-".length) : "";
  })();
  const activeCueUid = (() => {
    if (cueTopicAgentUid && cueAgents.some((a) => a.agentUid === cueTopicAgentUid)) return cueTopicAgentUid;
    if (acc.activeCueAgentUid && cueAgents.some((a) => a.agentUid === acc.activeCueAgentUid)) return acc.activeCueAgentUid;
    return cueAgents.find((a) => !a.isChannel)?.agentUid ?? cueAgents[0]?.agentUid ?? "";
  })();
  const activeCueProfile = cueAgents.find((a) => a.agentUid === activeCueUid);
  const activeIsGroup = Boolean(activeCueProfile?.isChannel);

  const [tabs, setTabs] = useState<CueOpenTab[]>(() => readCueTabs("cue", acc.uuid));
  const tabsAccRef = useRef(acc.uuid);
  const [menuOpen, setMenuOpen] = useState<"agent" | "group" | null>(null);
  const [avatarPicker, setAvatarPicker] = useState<AvatarPickerState | null>(null);
  const [gm, setGm] = useState<{ groupId: string; name: string } | null>(null);
  const [roleOpen, setRoleOpen] = useState(false);
  const [roleName, setRoleName] = useState("");
  const [rolePrompt, setRolePrompt] = useState("");
  const [busy, setBusy] = useState(false);
  const menuRef = useRef<HTMLDivElement | null>(null);

  // reload tabs when switching Cue account
  useEffect(() => {
    if (tabsAccRef.current !== acc.uuid) {
      tabsAccRef.current = acc.uuid;
      setTabs(readCueTabs("cue", acc.uuid));
    }
  }, [acc.uuid]);

  // keep tab names/types synced & ensure active tab is visible
  useEffect(() => {
    setTabs((prev) => {
      let next = prev;
      if (cueAgents.length > 0) {
        const map = new Map(cueAgents.map((a) => [a.agentUid, a]));
        next = next
          .filter((tab) => map.has(tab.uid))
          .map((tab) => {
            const live = map.get(tab.uid)!;
            if (live.name === tab.name && Boolean(live.isChannel) === tab.isChannel) return tab;
            return { uid: tab.uid, name: live.name || tab.name, isChannel: Boolean(live.isChannel) };
          });
      }
      if (activeCueProfile && !next.some((tab) => tab.uid === activeCueProfile.agentUid)) {
        next = [...next, { uid: activeCueProfile.agentUid, name: activeCueProfile.name, isChannel: Boolean(activeCueProfile.isChannel) }];
      }
      const same = next.length === prev.length && next.every((x, i) => x.uid === prev[i].uid && x.name === prev[i].name && x.isChannel === prev[i].isChannel);
      if (same) return prev;
      writeCueTabs("cue", acc.uuid, next);
      return next;
    });
  }, [cueAgents, activeCueProfile, acc.uuid]);

  useEffect(() => {
    if (!menuOpen && !avatarPicker) return;
    const close = (ev: MouseEvent) => {
      const target = ev.target as HTMLElement | null;
      if (menuRef.current && target && menuRef.current.contains(target)) return;
      if (target?.closest(".cue-avatar-picker")) return;
      setMenuOpen(null);
      setAvatarPicker(null);
    };
    window.addEventListener("mousedown", close);
    return () => window.removeEventListener("mousedown", close);
  }, [menuOpen, avatarPicker]);

  const selectAgent = async (agentUid: string) => {
    if (busy) return;
    setMenuOpen(null);
    setBusy(true);
    try {
      acceptSnapshot(await api.selectCueAgent(acc.uuid, agentUid));
    } catch (err) {
      notifyInlineError(err);
    } finally {
      setBusy(false);
    }
  };

  const closeTab = (uid: string) => {
    const next = tabs.filter((tab) => tab.uid !== uid);
    setTabs(next);
    writeCueTabs("cue", acc.uuid, next);
    if (uid === activeCueUid) {
      const fallback =
        next.find((tab) => !tab.isChannel)?.uid || next[0]?.uid || cueAgents.find((a) => !a.isChannel)?.agentUid || "";
      if (fallback) void selectAgent(fallback);
    }
  };

  const syncAgents = async () => {
    if (busy) return;
    setBusy(true);
    try {
      acceptSnapshot(await api.syncCueAgents(acc.uuid));
    } catch (err) {
      notifyInlineError(err);
    } finally {
      setBusy(false);
    }
  };

  const createRole = async () => {
    if (busy || !roleName.trim()) return;
    setBusy(true);
    try {
      acceptSnapshot(await api.createCueRemoteAgent(acc.uuid, roleName.trim(), rolePrompt.trim() || null));
      setRoleName("");
      setRolePrompt("");
      setRoleOpen(false);
    } catch (err) {
      notifyInlineError(err);
    } finally {
      setBusy(false);
    }
  };

  const deleteRole = async (roleId: string) => {
    if (busy) return;
    setBusy(true);
    try {
      acceptSnapshot(await api.deleteCueCustomRole(acc.uuid, roleId));
    } catch (err) {
      notifyInlineError(err);
    } finally {
      setBusy(false);
    }
  };

  const prefs = useStore((s) => s.cueAvatarPrefs);
  const regularAgents = cueAgents.filter((a) => !a.isChannel);
  const groupAgents = cueAgents.filter((a) => a.isChannel);
  const agentByUid = useMemo(() => new Map(cueAgents.map((a) => [a.agentUid, a])), [cueAgents]);

  return (
    <div className="cue-bar" ref={menuRef}>
      <div className="cue-tabs" role="tablist" aria-label={t("已打开的 Agent / 群聊")}>
        {tabs.map((tab) => {
          const tabActive = tab.uid === activeCueUid;
          const live = agentByUid.get(tab.uid);
          return (
            <span key={tab.uid} className={`cue-tab ${tab.isChannel ? "is-group" : "is-agent"} ${tabActive ? "active" : ""}`}>
              <span className="cue-tab-avatar">
                {tab.isChannel ? (
                  <Icon name="group" size={12} />
                ) : (
                  <CueAgentAvatar
                    prefs={prefs}
                    uid={tab.uid}
                    name={tab.name}
                    isManus={live?.isManus}
                    official={{ iconType: live?.iconType, icon: live?.icon, avatarUrl: live?.avatarUrl }}
                    size={16}
                  />
                )}
              </span>
              <button type="button" className="cue-tab-main" title={t("切换到 {0}", tab.name)} onClick={() => void selectAgent(tab.uid)}>
                {tab.name}
              </button>
              <button type="button" className="cue-tab-close" title={t("关闭标签")} onClick={() => closeTab(tab.uid)}>
                <Icon name="close" size={10} strokeWidth={2.4} />
              </button>
            </span>
          );
        })}
      </div>
      <div className={`cue-capsules${menuOpen ? " menu-open" : ""}`}>
        <div className="cue-menu-wrap">
          <button
            type="button"
            className={`cue-pill ${menuOpen === "agent" ? "open" : ""} ${!activeIsGroup && activeCueProfile ? "current" : ""}`}
            onClick={() => {
              setAvatarPicker(null);
              setMenuOpen(menuOpen === "agent" ? null : "agent");
            }}
          >
            <Icon name="agent" size={13} />
            <span>Agent</span>
            <span className="cue-caret">▾</span>
          </button>
          {menuOpen === "agent" ? (
            <div className="cue-dropdown" role="menu">
              {regularAgents.length === 0 ? (
                <div className="cue-menu-empty">{t("未拉取 Agent，点右侧同步或直接发送自动创建")}</div>
              ) : (
                regularAgents.map((ag) => {
                  const active = ag.agentUid === activeCueUid;
                  const kindTag = ag.isCustom ? t("自定义") : ag.isManus ? "Manus" : "Agent";
                  return (
                    <div key={ag.agentUid} className={`cue-menu-item ${active ? "active" : ""}`}>
                      <button
                        type="button"
                        className="cue-avatar-btn"
                        title={t("点击更换该 Agent 头像")}
                        onClick={(ev) => {
                          ev.stopPropagation();
                          setAvatarPicker({ uid: ag.agentUid, name: ag.name });
                        }}
                      >
                        <CueAgentAvatar
                          prefs={prefs}
                          uid={ag.agentUid}
                          name={ag.name}
                          isManus={ag.isManus}
                          official={{ iconType: ag.iconType, icon: ag.icon, avatarUrl: ag.avatarUrl }}
                          size={22}
                        />
                      </button>
                      <button type="button" className="cue-menu-item-btn" title={ag.rolePrompt || ag.description || ag.name} onClick={() => void selectAgent(ag.agentUid)}>
                        <span className="cue-menu-name">{ag.name}</span>
                        <span className="cue-tag">{kindTag}</span>
                      </button>
                      {ag.isCustom ? (
                        <button type="button" className="cue-agent-del" title={t("删除自定义 Agent")} onClick={() => void deleteRole(ag.agentUid)}>
                          <Icon name="close" size={11} strokeWidth={2.4} />
                        </button>
                      ) : null}
                    </div>
                  );
                })
              )}
            </div>
          ) : null}
        </div>
        <div className="cue-menu-wrap">
          <button
            type="button"
            className={`cue-pill ${menuOpen === "group" ? "open" : ""} ${activeIsGroup ? "current" : ""}`}
            onClick={() => {
              setAvatarPicker(null);
              setMenuOpen(menuOpen === "group" ? null : "group");
            }}
          >
            <Icon name="group" size={13} />
            <span>Agent群聊</span>
            <span className="cue-caret">▾</span>
          </button>
          {menuOpen === "group" ? (
            <div className="cue-dropdown" role="menu">
              {groupAgents.length === 0 ? (
                <div className="cue-menu-empty">{t("还没有建好的群聊")}</div>
              ) : (
                groupAgents.map((ag) => (
                  <div key={ag.agentUid} className={`cue-menu-item ${ag.agentUid === activeCueUid ? "active" : ""}`}>
                    <button type="button" className="cue-menu-item-btn" title={ag.description || ag.name} onClick={() => void selectAgent(ag.agentUid)}>
                      <span className="cue-menu-name">{ag.name}</span>
                      <span className="cue-tag">{t("群聊")}</span>
                    </button>
                    <button
                      type="button"
                      className="btn sm cue-gm-manage"
                      onClick={() => {
                        setMenuOpen(null);
                        setGm({ groupId: ag.agentUid, name: ag.name });
                      }}
                    >
                      {t("管理")}
                    </button>
                  </div>
                ))
              )}
            </div>
          ) : null}
        </div>
        <button type="button" className="cue-pill soft" disabled={busy} onClick={() => void syncAgents()} title={t("同步 Cue 远端 Agent 与群聊列表")}>
          <Icon name="sync" size={13} />
          <span>{t("同步 Agent")}</span>
        </button>
        <button
          type="button"
          className="cue-pill primary"
          disabled={busy}
          onClick={() => setRoleOpen((v) => !v)}
        >
          <Icon name="plus" size={13} strokeWidth={2.2} />
          <span>{roleOpen ? t("收起") : t("增加Agent")}</span>
        </button>
      </div>

      {avatarPicker ? (
        <CueAvatarPicker
          state={avatarPicker}
          onClose={() => setAvatarPicker(null)}
        />
      ) : null}

      {roleOpen ? (
        <div className="cue-role-composer">
          <div className="cue-role-row">
            <input
              className="input"
              maxLength={48}
              placeholder={t("Agent 名称（如：产品经理 / 审计员）")}
              value={roleName}
              disabled={busy}
              onChange={(ev) => setRoleName(ev.target.value)}
            />
          </div>
          <div className="cue-role-hint">
            {t("将在 Cue 远端新建独立 Agent（拥有自己的 agent_uid / 会话），创建成功后自动同步并切换到新 Agent，不再复用当前会话、回复不会混在一起。")}
          </div>
          <textarea
            className="textarea"
            rows={2}
            maxLength={2000}
            placeholder={t("Agent 指令（选填，例如：请始终站在严谨代码审计角度指出边界隐患与性能瓶颈）")}
            value={rolePrompt}
            disabled={busy}
            onChange={(ev) => setRolePrompt(ev.target.value)}
          />
          <div className="cue-role-actions">
            <button type="button" className="btn sm" onClick={() => setRoleOpen(false)}>
              {t("取消")}
            </button>
            <button type="button" className="btn sm primary" disabled={busy || !roleName.trim()} onClick={() => void createRole()}>
              {t("创建并切换")}
            </button>
          </div>
        </div>
      ) : null}

      {gm ? (
        <CueGroupMembersModal acc={acc} cueAgents={cueAgentDirectory} groupId={gm.groupId} groupName={gm.name} onClose={() => setGm(null)} />
      ) : null}
    </div>
  );
}

export { Spinner };
