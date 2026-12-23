import { ref, shallowReadonly } from "vue";

/** How long a client may take to say it runs at the depth it was asked for. */
export const EFFORT_WAIT = 8000;

/**
 * The thinking depth on its way to the client.
 *
 * The server takes a depth at once and the client answers later, on the event
 * stream. Until then `wanted` is what the control shows, so the thumb stays
 * where it was let go; it goes when the client runs at that depth, or when it
 * does not and the control falls back to the depth that is really in effect.
 *
 * One choice travels at a time and the newest wins: a level let go on
 * meanwhile is sent once the one before has its answer, and that answer, good
 * or bad, is not shown.
 */
export function createEffortCommit(options: {
  /** Ask for a depth; "" is the default. Rejects when the server refuses it. */
  send: (stop: string) => Promise<unknown>;
  /** The depth in effect as the client reports it; "" is the default. */
  current: () => string;
  /** The client runs at the depth last chosen. */
  done?: (stop: string) => void;
  /** It does not, and why: what was thrown or reported, or nothing when no answer came. */
  failed: (cause?: unknown) => void;
  wait?: number;
}) {
  const wanted = ref<string>();
  let flight: { stop: string; sent: boolean; end: (failure?: { cause?: unknown }) => void } | undefined;
  let run = 0;
  let waiting: (() => void)[] = [];

  function attempt(stop: string) {
    return new Promise<{ cause?: unknown } | undefined>(resolve => {
      const timer = setTimeout(() => own.end({}), options.wait ?? EFFORT_WAIT);
      const own = {
        stop,
        sent: false,
        end(failure?: { cause?: unknown }) {
          clearTimeout(timer);
          if (flight === own) flight = undefined;
          resolve(failure);
        },
      };
      flight = own;
      options.send(stop).then(
        () => {
          own.sent = true;
          if (flight === own) changed();
        },
        (cause: unknown) => own.end({ cause }),
      );
    });
  }
  async function drain(own: number) {
    while (wanted.value !== undefined) {
      const stop = wanted.value;
      const failure = await attempt(stop);
      if (own !== run) return;
      if (wanted.value !== stop) continue;
      if (failure) options.failed(failure.cause);
      else options.done?.(stop);
      wanted.value = undefined;
    }
    release();
  }
  function release() {
    const waiters = waiting;
    waiting = [];
    for (const done of waiters) done();
  }
  function pick(stop: string) {
    const idle = wanted.value === undefined;
    if (idle && stop === options.current()) return;
    wanted.value = stop;
    if (idle) void drain(run);
  }
  /** The depth the client reports may have changed. */
  function changed() {
    if (flight?.sent && options.current() === flight.stop) flight.end();
  }
  /** The client reported an error while a depth was on its way to it. */
  function refused(cause: string) {
    flight?.end({ cause });
  }
  /** Another session, or none: nothing on its way concerns this view any more. */
  function reset() {
    run++;
    wanted.value = undefined;
    flight?.end();
    release();
  }
  /** Once nothing is on its way, so that a message goes out at the depth shown. */
  function settled(): Promise<void> {
    return wanted.value === undefined ? Promise.resolve() : new Promise(done => waiting.push(done));
  }
  return { wanted: shallowReadonly(wanted), pick, changed, refused, reset, settled };
}
