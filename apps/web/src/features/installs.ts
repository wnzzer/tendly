import { ref } from "vue";
import { request } from "./api";

/** One entry of GET /api/installs (crates/server/src/packages.rs). */
export interface InstallStep {
  /** False before anything arrives, and once it all has and is being put in place. */
  downloading: boolean;
  received: number;
  /** Absent when the server it comes from did not say. */
  total: number | null;
}

/** Nothing has been asked for yet: the package is still being looked up. */
export const lookingUp = (step: InstallStep | undefined) => !step || (!step.downloading && !step.received);

/** How much of the bar to fill, or undefined when that is not known. */
export function installPercent(step: InstallStep): number | undefined {
  if (lookingUp(step)) return undefined;
  if (!step.downloading) return 100;
  return step.total ? Math.min(100, Math.floor((step.received / step.total) * 100)) : undefined;
}

export const megabytes = (bytes: number) => (bytes / 1e6).toFixed(1);

/**
 * Follows one install while `work` runs. A check that fails is skipped: the
 * install itself is what answers for errors.
 */
export function useInstallProgress(intervalMs = 500) {
  const step = ref<InstallStep>();
  async function follow<T>(name: string, work: Promise<T>): Promise<T> {
    let over = false;
    const timer = setInterval(async () => {
      try {
        const found = (await request<Record<string, InstallStep>>("/installs"))[name];
        if (!over && found) step.value = found;
      } catch {
        /* The next one may answer. */
      }
    }, intervalMs);
    try {
      return await work;
    } finally {
      over = true;
      clearInterval(timer);
      step.value = undefined;
    }
  }
  return { step, follow };
}
