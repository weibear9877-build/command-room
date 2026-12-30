import type { AccountKey, GroupChatRecord, ManagerSnapshot } from "../types";
import * as api from "./ipc";
import { acceptSnapshot, confirmAction, notifyInlineError } from "./store";
import { localizeAccountAlias } from "./quota";
import { t } from "../i18n";

/**
 * v39.7.5：群成员一键移出（双端共用，走现有 update_group_chat 接口，零新增 Rust 命令 / 零 ACL 变更）。
 * - 至少保留 1 个成员：只剩最后一人时只弹保护提示，不发请求；
 * - 弹确认框后调用 updateGroupChat(groupId, 群名, 剩余成员)，后端 normalize_group_members 已修复
 *   允许已掉线的老成员继续留在群里（不再卡死踢人）。
 */
export function kickGroupMember(
  snapshot: ManagerSnapshot,
  group: GroupChatRecord,
  member: AccountKey
): void {
  const same = (m: AccountKey) => m.providerId === member.providerId && m.uuid === member.uuid;
  if (!group.members.some(same)) return;
  if (group.members.length <= 1) {
    notifyInlineError(t("群聊至少需要保留 1 个成员，不能继续移出"));
    return;
  }
  const acc = snapshot.accounts.find((a) => a.providerId === member.providerId && a.uuid === member.uuid);
  const name = acc ? localizeAccountAlias(acc.alias) : member.uuid;
  confirmAction(
    t("移出群成员"),
    t("确定将「{0}」移出群聊「{1}」吗？", name, group.name),
    t("移出"),
    true,
    () => {
      const nextMembers = group.members
        .filter((m) => !same(m))
        .map((m) => ({ providerId: m.providerId, uuid: m.uuid }));
      void api
        .updateGroupChat(group.id, group.name, nextMembers)
        .then((snap) => acceptSnapshot(snap))
        .catch((err) => notifyInlineError(err));
    }
  );
}
