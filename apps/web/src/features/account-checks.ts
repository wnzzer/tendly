import { onScopeDispose, reactive, ref } from "vue";
import { usageBackoffSeconds, type AccountView } from "./account-ui";
import { json, request } from "./api";
import { accountQuotas } from "./balance-store";

/** A slow account and a provider's retry window only affect that account. */
export function useAccountChecks() {
  const pending = reactive(new Map<string, "usage" | "refresh">());
  const cooldown = reactive(new Map<string, number>());
  const refusals = new Map<string, number>();
  const now = ref(Date.now());
  let timer: ReturnType<typeof setInterval> | undefined;
  let disposed = false;
  onScopeDispose(() => {
    disposed = true;
    clearInterval(timer);
  });

  function wait(id: string) {
    return Math.max(0, Math.ceil(((cooldown.get(id) ?? 0) - now.value) / 1000));
  }
  function defer(id: string, seconds: number) {
    if (disposed) return;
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
  async function check(id: string, action: "usage" | "refresh") {
    if (pending.has(id) || (action === "usage" && wait(id))) return;
    pending.set(id, action);
    try {
      const view = await request<AccountView>(`/accounts/${encodeURIComponent(id)}/${action}`, json("POST", {}));
      accountQuotas.byProfile[view.profile_id] = view;
      if (action === "usage") {
        const count = view.usage?.availability === "rate_limited" ? (refusals.get(id) ?? 0) + 1 : 0;
        refusals.set(id, count);
        defer(id, usageBackoffSeconds(count, view.usage?.retry_after_seconds));
      }
      return view;
    } catch (cause) {
      if (action === "usage") defer(id, 60);
      throw cause;
    } finally {
      pending.delete(id);
    }
  }
  return { pending, wait, check };
}
