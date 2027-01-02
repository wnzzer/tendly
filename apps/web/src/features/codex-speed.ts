import { computed, onBeforeUnmount, onMounted, ref, watch } from "vue";
import { errorMessage, json, request, sessionPath } from "./api";

/** A Codex session's Fast, as the server holds it. */
export interface Speed {
  fast: boolean;
  supported: boolean | null;
  /** The endpoint does not say whether it has Fast. */
  unstated: boolean;
  /** Codex drops Fast from the requests of a model it does not know. */
  unknown_model: boolean;
  /** The endpoint's model list could not be read. */
  unread: boolean;
  /** Why the last turn was Standard though Fast was chosen for it. */
  unsent?: string;
  sent_fast: boolean | null;
  failed: boolean;
  configuration_revision: number;
  busy: boolean;
}

/**
 * Whether there is a Fast to switch. A list that could not be read says nothing
 * against it, so the switch stays and the reason stands beside it.
 */
export const offersFast = (speed: Speed) => speed.supported !== false || speed.unread;

/** Why Fast would not be sent. */
export function fastRefusal(why: { unknownModel?: boolean; unread?: boolean }): string {
  if (why.unknownModel) return "Codex does not know this model, so Fast would not be sent.";
  if (why.unread) return "This endpoint's model list could not be read, so Fast would not be sent.";
  return "Fast unavailable for this client or model.";
}

/** What the running turn, or the one before, asked for. */
export function speedRequested(speed: Speed | undefined): string {
  if (!speed) return "";
  if (speed.busy && speed.sent_fast != null)
    return speed.sent_fast ? "Fast requested this turn." : "This turn uses Standard.";
  if (speed.busy) return "";
  if (speed.sent_fast) return "Fast requested last turn.";
  return speed.unsent ? "The last turn used Standard; Fast was not sent." : "";
}

/**
 * Reads and changes a session's Fast. Without a session it asks nothing.
 * `refresh` is counted up by whoever hears that it may have changed.
 */
export function useCodexSpeed(from: {
  sessionId: () => string | undefined;
  /** The session's configuration: with another one, what is on its way no longer counts. */
  revision?: () => number | undefined;
  ticketId?: () => string | undefined;
  refresh: () => number | undefined;
}) {
  const live = ref<Speed>();
  /** The choice on its way to the server. */
  const choosing = ref<boolean>();
  const saving = computed(() => choosing.value !== undefined);
  const error = ref("");
  let generation = 0;
  let mounted = false;
  let refreshPending = false;
  const path = (id: string) => sessionPath(id) + "/conversation/speed";
  async function refresh() {
    const id = from.sessionId();
    if (!mounted || !id) return;
    if (saving.value) {
      refreshPending = true;
      return;
    }
    const own = ++generation;
    try {
      const result = await request<Speed>(path(id));
      if (own === generation) {
        live.value = result;
        error.value = "";
      }
    } catch (cause) {
      if (own === generation) error.value = errorMessage(cause);
    }
  }
  async function choose(fast: boolean) {
    const id = from.sessionId();
    if (!id || !live.value || saving.value) return;
    const own = ++generation;
    choosing.value = fast;
    try {
      const result = await request<Speed>(
        path(id),
        json("PUT", {
          fast,
          configuration_revision: live.value.configuration_revision,
          ticket_id: from.ticketId?.(),
        }),
      );
      if (own === generation) {
        live.value = result;
        error.value = "";
      }
    } catch (cause) {
      if (own === generation) error.value = errorMessage(cause);
    } finally {
      if (own === generation) {
        choosing.value = undefined;
        if (refreshPending && !error.value) void refresh();
        refreshPending = false;
      }
    }
  }
  onMounted(() => {
    mounted = true;
    void refresh();
  });
  onBeforeUnmount(() => {
    mounted = false;
    ++generation;
  });
  watch(from.refresh, refresh);
  watch([from.sessionId, () => from.revision?.()], ([id], [previous]) => {
    ++generation;
    refreshPending = false;
    choosing.value = undefined;
    error.value = "";
    // The same session goes on showing what it had until the answer is there.
    if (id !== previous) live.value = undefined;
    void refresh();
  });
  return { live, choosing, saving, error, refresh, choose };
}
