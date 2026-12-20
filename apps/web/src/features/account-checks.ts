import { onScopeDispose, reactive, ref } from "vue";
import { useI18n } from "../i18n";
import { usageBackoffSeconds, type AccountView } from "./account-ui";
import { errorMessage, json, providerLabel, request } from "./api";
import { accountQuotas } from "./balance-store";

type Action = "usage" | "refresh";
// Both screens share in-flight work and retry windows, including across a
// settings navigation. Only mounted screens receive the completed view.
const pending = reactive(new Map<string, Action>());
const cooldown = reactive(new Map<string, number>());
const refusals = new Map<string, number>();
const errors = reactive(new Map<string, { message: string; checkedAt?: string }>());
const listeners = new Set<(view: AccountView) => void>();
const now = ref(Date.now());
let timer: ReturnType<typeof setInterval> | undefined;

function wait(id: string) {
  return Math.max(0, Math.ceil(((cooldown.get(id) ?? 0) - now.value) / 1000));
}
function defer(id: string, seconds: number) {
  now.value = Date.now();
  cooldown.set(id, now.value + seconds * 1000);
  timer ??= setInterval(() => {
    now.value = Date.now();
    for (const [key, until] of cooldown) if (until <= now.value) cooldown.delete(key);
    if (!cooldown.size) {
      clearInterval(timer);
      timer = undefined;
    }
  }, 1000);
}

function source(view: AccountView) {
  return view.provider === "gemini" ? "Gemini (agy)" : providerLabel(view.provider);
}

// A later server observation supersedes a transport failure in this tab.
function requestError(view: AccountView) {
  const error = errors.get(view.id);
  return error?.checkedAt === view.checked_at ? error?.message : undefined;
}
function isStale(view?: AccountView) {
  return !!view && (view.quota_refresh?.stale || !!requestError(view) || view.usage?.availability === "query_failed");
}

/** The retained figures can have a different source from the failed check. */
function failure(view: AccountView) {
  const { t } = useI18n();
  const error = requestError(view) || view.error;
  const lastError = view.quota_refresh?.last_error;
  if (!error && lastError && (view.usage?.availability === "cached" || !view.usage))
    return source(view) + " · " + t("The last check failed: {error}", { error: t(lastError) });
  if (error) return source(view) + " · " + t(error);
  if (view.usage?.availability === "query_failed" || view.status === "error")
    return t("{provider} quota check failed. Check the server network or proxy.", { provider: source(view) });
  return "";
}

async function check(account: AccountView, action: Action) {
  const { id } = account;
  // agy uses the same command for both controls. Claude's sign-in status
  // and Codex's regular reads don't spend a rationed usage check.
  const usage = action === "usage" || account.provider === "gemini";
  if (pending.has(id) || (usage && wait(id))) return;
  pending.set(id, action);
  errors.delete(id);
  let view: AccountView;
  try {
    view = await request<AccountView>(`/accounts/${encodeURIComponent(id)}/${action}`, json("POST", {}));
  } catch (cause) {
    if (usage) defer(id, 60);
    errors.set(id, { message: errorMessage(cause), checkedAt: account.checked_at });
    return;
  } finally {
    pending.delete(id);
  }
  accountQuotas.byProfile[view.profile_id] = view;
  if (usage) {
    const count = view.usage?.availability === "rate_limited" ? (refusals.get(id) ?? 0) + 1 : 0;
    if (count) refusals.set(id, count);
    else refusals.delete(id);
    defer(id, usageBackoffSeconds(count, view.usage?.retry_after_seconds));
  }
  for (const receive of listeners) receive(view);
  return view;
}

export function useAccountChecks(receive: (view: AccountView) => void) {
  listeners.add(receive);
  onScopeDispose(() => listeners.delete(receive));
  return { pending, wait, check, failure, isStale, requestError };
}
