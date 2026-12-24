import type { Session } from "@tendly/protocol";
import type { useI18n } from "../i18n";
import { clientLabel } from "./clients";
import type { MaybeEntry } from "./row-menu";
import type { SessionActions } from "./session-actions-context";
import { isEphemeralSession, isSessionArchived, resumeCommand } from "./session-list";

type Translate = ReturnType<typeof useI18n>["t"];
/** What a session's menu can do where it is shown; what is left out is not offered. */
export interface SessionMenuActions {
  open?: () => unknown;
  info?: () => unknown;
  rename?: () => unknown;
  environment?: () => unknown;
  keep?: () => unknown;
  archive?: (archived: boolean) => unknown;
  remove?: () => unknown;
  /** A super agent: archiving and deleting it ask about its tickets in a dialog of their own. */
  brain?: boolean;
  archiveSupported?: boolean;
  archiveBusy?: boolean;
  keepBusy?: boolean;
  deleteBusy?: boolean;
}

/**
 * A session's menu, the same in the sidebar, the session page, its tab, its
 * own "⋯" and the super agent's list.
 */
export function sessionMenu(session: Session, actions: SessionMenuActions, t: Translate): MaybeEntry[] {
  return [...sessionMenuMain(session, actions, t), "-", sessionMenuDelete(session, actions, t)];
}

/** Everything but deleting, for a menu that adds items of its own before the end. */
export function sessionMenuMain(session: Session, actions: SessionMenuActions, t: Translate): MaybeEntry[] {
  const archived = isSessionArchived(session),
    command = resumeCommand(session),
    nativeId = session.provider === "terminal" ? undefined : session.provider_session_id;
  const copies: MaybeEntry[] = [
    !!command && { id: "copy-command", label: t("Copy resume command"), icon: "clipboard", copy: command },
    !!nativeId &&
      session.provider !== "terminal" && {
        id: "copy-id",
        label: t("Copy {client} session ID", { client: clientLabel(session.provider) }),
        icon: "clipboard",
        copy: nativeId,
      },
  ];
  const { archive, keep } = actions;
  return [
    !!actions.open && { id: "open", label: t("Open session"), icon: "layout", run: actions.open },
    !!actions.info && { id: "info", label: t("Run information"), icon: "info", run: actions.info },
    // Two copies of the same session, so one row: the menu had grown a line per thing to copy.
    ...(command && nativeId ? [{ id: "copy", label: t("Copy"), icon: "clipboard", items: copies }] : copies),
    !!actions.rename && { id: "rename", label: t("Rename session"), icon: "edit", run: actions.rename },
    !!actions.environment && {
      id: "environment",
      label: t("Session environment"),
      icon: "settings",
      run: actions.environment,
    },
    !!keep &&
      isEphemeralSession(session) && {
        id: "keep",
        label: t("Keep this session"),
        icon: "save",
        off: actions.keepBusy && t("Saving…"),
        run: keep,
      },
    !!archive && {
      id: "archive",
      label: t(archived ? "Restore session" : "Archive session"),
      icon: archived ? "restore" : "archive",
      title: t(
        archived
          ? "Restore this session to its workspace list."
          : "Archive hides this session from workspace lists without stopping it.",
      ),
      off:
        actions.archiveSupported === false
          ? t("Upgrade the backend to archive sessions.")
          : actions.archiveBusy && t("Saving…"),
      run: () => archive(!archived),
    },
  ];
}

/**
 * The server deletes a temporary session, or one already archived out of its
 * workspace list; any other says what to do first.
 */
export function sessionMenuDelete(session: Session, actions: SessionMenuActions, t: Translate): MaybeEntry {
  const { remove, brain } = actions;
  if (!remove) return undefined;
  const allowed = brain || isEphemeralSession(session) || isSessionArchived(session);
  return {
    id: "delete",
    label: t("Delete session…"),
    icon: "trash",
    danger: true,
    off: allowed ? actions.deleteBusy && t("Deleting…") : t("Archive it first; then it can be deleted."),
    confirm: brain
      ? undefined
      : {
          text: t("Delete {session}? Its record and conversation are removed and cannot be restored.", {
            session: session.title,
          }),
          label: t("Delete permanently"),
        },
    run: remove,
  };
}

/** The same, done by App (session-actions-context.ts): for a place that shows a session without holding it. */
export function appSessionActions(session: Session, app: SessionActions, brain = false): SessionMenuActions {
  return {
    open: () => app.open(session),
    info: () => app.info(session.id),
    rename: () => app.rename(session.id),
    environment: () => app.environment(session.id),
    keep: () => app.keep(session.id),
    archive: archived => app.archive(session, archived),
    remove: () => app.delete(session),
    brain,
    ...app.state?.(session.id),
    keepBusy: app.keepBusy?.(session.id),
  };
}
