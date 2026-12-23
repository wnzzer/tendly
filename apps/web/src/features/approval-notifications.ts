import { routed, sessionPath } from "./api";
import { desktopNotifications, notificationSupport, notifyDesktop } from "./attention";
import { approvalChoices, permissionLabel } from "./chat-approvals";
import { ticketNoticeCopy, type TicketUpdate } from "./ticket-notifications";

export async function notifyDesktopApproval(
  update: TicketUpdate,
  t: Parameters<typeof ticketNoticeCopy>[1],
  open: () => void,
) {
  const approval = update.approval;
  if (!approval || !desktopNotifications.value || notificationSupport() !== "granted") return;
  const { title, subtitle, clipped } = ticketNoticeCopy(update, t);
  const tag = `tendly-permission-${update.id}`;
  const openPanel = () => notifyDesktop(title, subtitle, tag, open);
  if (!navigator.serviceWorker) return openPanel();
  try {
    const worker = await navigator.serviceWorker.register("/approval-notifications.js");
    const installing = worker.installing ?? worker.waiting;
    if (!worker.active && installing && installing.state !== "activated") {
      await new Promise<void>((resolve, reject) => {
        const changed = () => {
          if (installing.state !== "activated" && installing.state !== "redundant") return;
          installing.removeEventListener("statechange", changed);
          if (installing.state === "activated") resolve();
          else reject(new Error("Notification worker could not start"));
        };
        installing.addEventListener("statechange", changed);
        changed();
      });
    }
    const query = new URLSearchParams({ orchestrator: "1" });
    if (update.requirementId) query.set("requirement", update.requirementId);
    if (update.ticketId) query.set("ticket", update.ticketId);
    await worker.showNotification(title, {
      body: subtitle,
      tag,
      data: {
        path: `/api${routed(sessionPath(approval.session_id))}/conversation/approval`,
        requestId: approval.id,
        href: `/session/${encodeURIComponent(update.brainId)}?${query}`,
      },
      actions: approvalChoices(approval)
        .filter(action => (action === "accept" && !clipped) || action === "decline")
        .map(action => ({ action, title: t(permissionLabel(action)) })),
    } as NotificationOptions);
  } catch {
    openPanel();
  }
}
