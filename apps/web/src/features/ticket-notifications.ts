import { shallowRef, type InjectionKey, type Ref } from "vue";
import { approvalCommand, permissionKey, permissionTarget, type PermissionRequest } from "./chat-approvals";
import type { BrainSummary, ReportState, RequirementStatus, StallKind, TicketStage } from "./orchestrator";

export interface TicketNoticeState {
  approvals?: PermissionRequest[];
  id: string;
  requirement_id: string;
  requirement_title: string;
  key: string;
  stage: TicketStage;
  activity?: string | null;
  report?: ReportState | null;
  start_failed?: boolean;
  quota?: boolean;
  worker_quota?: boolean;
  stall?: StallKind | null;
  acceptance_failed?: boolean;
  acceptance_running?: boolean;
  follow_up_to?: string;
}

export interface RequirementNoticeState {
  id: string;
  title: string;
  status: RequirementStatus;
  acceptance_failed?: boolean;
}

const copy = {
  approval: { title: "{key} needs approval: {request}", icon: "shield", tone: "warn", action: "View" },
  review: { title: "{key} ready for acceptance", icon: "clipboard", tone: "wait", action: "Open to accept" },
  blocked: { title: "{key} blocked", icon: "shield", tone: "warn", action: "View" },
  quota: { title: "{key} blocked: quota exhausted", icon: "shield", tone: "warn", action: "View" },
  endpoint: { title: "{key} blocked", icon: "shield", tone: "warn", action: "Change endpoint" },
  endpointQuota: { title: "{key} blocked: quota exhausted", icon: "shield", tone: "warn", action: "Change endpoint" },
  failed: { title: "{key} acceptance failed", icon: "close", tone: "danger", action: "View" },
  followUp: { title: "{key} follow-up fix drafted", icon: "clipboard", tone: "warn", action: "View" },
  requirementFailed: { title: "Acceptance failed", icon: "close", tone: "danger", action: "View" },
  done: { title: "Requirement complete", icon: "check", tone: "ok", action: "View" },
} as const;

export interface TicketUpdate {
  id: string;
  brainId: string;
  requirementId?: string;
  approval?: PermissionRequest;
  requirementTitle: string;
  ticketId?: string;
  key?: string;
  kind: keyof typeof copy;
}

function ticketKind(ticket: TicketNoticeState): TicketUpdate["kind"] | undefined {
  if (ticket.stage === "draft" && ticket.follow_up_to) return "followUp";
  if (ticket.stage === "queued" && ticket.start_failed) return ticket.quota ? "endpointQuota" : "endpoint";
  if (ticket.stage !== "running" && ticket.stage !== "review") return;
  if (ticket.acceptance_failed) return "failed";
  if (ticket.stall) return ticket.stall === "quota" ? "endpointQuota" : "endpoint";
  if (ticket.worker_quota) return "quota";
  if (ticket.report === "blocked" || ticket.report === "failed") return ticket.quota ? "quota" : "blocked";
  if (
    ticket.stage === "review" &&
    !ticket.acceptance_running &&
    ticket.activity !== "working" &&
    ticket.activity !== "starting"
  )
    return "review";
}

type Snapshot = Pick<BrainSummary, "session" | "ticket_notices" | "requirement_notices" | "approvals">;
export function ticketUpdates(brains: readonly Snapshot[]): TicketUpdate[] {
  return brains.flatMap(brain => {
    const brainId = brain.session.id;
    const updates: TicketUpdate[] = [];
    for (const approval of brain.approvals ?? []) {
      updates.push({ id: permissionKey(approval), brainId, requirementTitle: "", approval, kind: "approval" });
    }
    for (const ticket of brain.ticket_notices ?? []) {
      if (ticket.approvals?.length) {
        for (const approval of ticket.approvals)
          updates.push({
            id: permissionKey(approval),
            brainId,
            requirementId: ticket.requirement_id,
            requirementTitle: ticket.requirement_title,
            ticketId: ticket.id,
            key: ticket.key,
            approval,
            kind: "approval",
          });
        continue;
      }
      const kind = ticketKind(ticket);
      if (kind)
        updates.push({
          id: ticket.id,
          brainId,
          requirementId: ticket.requirement_id,
          requirementTitle: ticket.requirement_title,
          ticketId: ticket.id,
          key: ticket.key,
          kind,
        });
    }
    for (const requirement of brain.requirement_notices ?? []) {
      const kind =
        requirement.status === "done"
          ? "done"
          : requirement.status === "active" && requirement.acceptance_failed
            ? "requirementFailed"
            : undefined;
      if (kind)
        updates.push({
          id: requirement.id,
          brainId,
          requirementId: requirement.id,
          requirementTitle: requirement.title,
          kind,
        });
    }
    return updates;
  });
}

export function ticketNotificationContext(visibility: DocumentVisibilityState, activeBrain?: string) {
  return visibility === "visible"
    ? ({ channel: "page", watchedBrain: activeBrain } as const)
    : ({ channel: "desktop", watchedBrain: undefined } as const);
}

export function isTicketToastDismissSwipe(start: { x: number; y: number }, end: { x: number; y: number }) {
  const rise = start.y - end.y;
  return rise >= 28 && rise > Math.abs(end.x - start.x);
}

export function ticketUpdatesOutsideBrain(updates: readonly TicketUpdate[], watchedBrain?: string) {
  return updates.filter(update => update.brainId !== watchedBrain);
}

export function newTicketUpdates(
  before: readonly TicketUpdate[],
  after: readonly TicketUpdate[],
  watchedBrain?: string,
): TicketUpdate[] {
  const previous = new Map(before.map(update => [update.id, update.kind]));
  return ticketUpdatesOutsideBrain(after, watchedBrain).filter(update => previous.get(update.id) !== update.kind);
}

/**
 * What became news since each super agent was last seen. One seen for the
 * first time brings its whole history (every finished requirement), so only
 * its pending approvals are news: the page may be ready before the first
 * answer. One missing from an answer (archived, a short read) is remembered,
 * so its history is not announced again when it comes back.
 */
export function createTicketUpdateTracker() {
  const seen = new Map<string, TicketUpdate[]>();
  let current: TicketUpdate[] = [];
  return {
    current: (): readonly TicketUpdate[] => current,
    take(brains: readonly Snapshot[], watchedBrain?: string) {
      current = ticketUpdates(brains);
      const updates = newTicketUpdates([...seen.values()].flat(), current, watchedBrain).filter(
        update => update.approval || seen.has(update.brainId),
      );
      // An approval still pending when its super agent comes back needs its toast again.
      for (const [id, before] of seen)
        seen.set(
          id,
          before.filter(update => !update.approval),
        );
      for (const { session } of brains)
        seen.set(
          session.id,
          current.filter(update => update.brainId === session.id),
        );
      return updates;
    },
    reset() {
      seen.clear();
      current = [];
    },
  };
}

type Translate = (key: string, values?: Record<string, string | number>) => string;

export function ticketNoticeCopy(update: TicketUpdate, t: Translate) {
  const { title, action, icon, tone } = copy[update.kind];
  const chars = Array.from(update.requirementTitle.replace(/\s+/g, " ").trim());
  const subtitle = chars.length > 72 ? `${chars.slice(0, 71).join("")}…` : chars.join("");
  const request = update.approval;
  const target = request && permissionTarget(request).replace(/\s+/g, " ").trim();
  const targetChars = Array.from(target ?? "");
  const long = targetChars.length > 120;
  const shortTarget = long ? `${targetChars.slice(0, 119).join("")}…` : target;
  return {
    title: t(title, {
      key: update.key ?? (request ? t("Super agent") : ""),
      ...(request ? { request: shortTarget || t(request.title) } : {}),
    }),
    subtitle,
    action: t(action),
    icon,
    tone,
    /** Not all of what is to be allowed is in the title, so it is not allowed from here. */
    clipped: !!request && (long || approvalCommand(request).clipped),
  };
}

export function ticketBatchCopy(updates: readonly TicketUpdate[], t: Translate) {
  if (updates.length === 1) return ticketNoticeCopy(updates[0]!, t);
  return {
    title: t("{count} ticket updates", { count: updates.length }),
    subtitle: "",
    action: t("View"),
    icon: "clipboard",
    tone: updates.some(update => copy[update.kind].tone === "danger") ? "danger" : "wait",
    clipped: false,
  };
}

/** What the toast says of `updates`: an approval first and alone, as it is answered there. */
export function ticketToastCopy(updates: readonly TicketUpdate[], t: Translate) {
  const approval = updates.find(update => update.approval);
  return ticketBatchCopy(approval ? [approval] : updates, t);
}

export const ticketToastTarget = Symbol() as InjectionKey<Ref<HTMLElement | undefined>>;

export function createTicketNoticeQueue() {
  const pending = shallowRef<TicketUpdate[]>([]);
  const expires = new Map<string, ReturnType<typeof setTimeout>>();
  let held = false;
  function remove(id: string) {
    clearTimeout(expires.get(id));
    expires.delete(id);
    pending.value = pending.value.filter(update => update.id !== id);
  }
  function clear() {
    for (const update of pending.value) remove(update.id);
  }
  function reconcile(current: readonly TicketUpdate[], watchedBrain: string | undefined) {
    const kinds = new Map(current.map(update => [update.id, update.kind]));
    for (const update of pending.value) {
      if (update.brainId === watchedBrain || kinds.get(update.id) !== update.kind) remove(update.id);
    }
  }
  function add(updates: readonly TicketUpdate[]) {
    pending.value = [...pending.value, ...updates];
    expire();
  }
  function expire() {
    if (held) return;
    for (const { id, kind } of pending.value)
      if (kind === "done" && !expires.has(id))
        expires.set(
          id,
          setTimeout(() => remove(id), 4000),
        );
  }
  /** While the pointer or the focus is on the toasts nothing expires; after it, each has its whole time again. */
  function hold(on: boolean) {
    held = on;
    if (!on) return expire();
    for (const timer of expires.values()) clearTimeout(timer);
    expires.clear();
  }
  return { pending, remove, clear, reconcile, add, hold };
}
