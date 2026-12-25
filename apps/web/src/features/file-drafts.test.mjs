// One file in two panes: every order of typing, deleting and typing again,
// an input method composing, saving, the file changed on the host, reloading,
// giving the draft up, stepping to another tab and back, and answers that come
// late, not at all, or after the reload was given up, against the rules in
// file-drafts.ts. The host and the clock are made up here; everything else is
// the code the pane runs (`openDraft`). What was typed, saved and given up is
// kept here as well, and never read from the draft's own marks.
import { test } from "node:test";
import assert from "node:assert/strict";
import { Worker, isMainThread, parentPort, workerData } from "node:worker_threads";
import { toRaw } from "vue";
import { fileDraft, openDraft, setComposing, typedIn } from "./file-drafts.ts";

/** Steps after each start. One more takes minutes: for a change to the rules, by hand. */
const DEPTH = Number(process.env.TENDLY_DRAFT_DEPTH ?? 4);
/** Long orders picked at random, the same ones every time, for what takes more steps than that. */
const WALKS = Number(process.env.TENDLY_DRAFT_WALKS ?? 4000);
const WALK_LENGTH = 24;
const PANES = [0, 1];
const settle = async () => {
  for (let i = 0; i < 12; i++) await null;
};
/**
 * When the host handles a request: as it is sent, with only the answer late,
 * or not before the answer is let through.
 */
const HOSTS = [
  { read: "early", save: "early" },
  { read: "early", save: "late" },
  { read: "late", save: "early" },
  { read: "late", save: "late" },
];
/** A draft as the page makes them. Copied bare: nothing here watches it, and none is kept. */
const FRESH = toRaw(fileDraft("orders", "a.txt"));
/** The limits on reads that are running: `late` lets them pass. */
let timers = new Set();
if (!isMainThread) {
  globalThis.setTimeout = run => {
    const timer = { run };
    timers.add(timer);
    return timer;
  };
  globalThis.clearTimeout = timer => timers.delete(timer);
}
/** Two panes on one file, and what a person knows of it. */
class World {
  constructor(when) {
    this.when = when;
    this.disk = "0";
    this.requests = [];
    this.clock = 0;
    this.typedAt = -1;
    this.asked = -1;
    /** When the text there was last saved, found on the host as it is, or given up. */
    this.settledAt = -1;
    /** The text of the save on its way. */
    this.sending = undefined;
    timers = this.timers = new Set();
    this.draft = { ...FRESH };
    this.panes = [undefined, undefined];
  }
  write(text) {
    this.disk = text;
    // The watch on the folder tells every pane there is, whoever wrote.
    for (const pane of this.panes) void pane?.pane.check();
  }
  send(kind, handle, heard) {
    return new Promise((resolve, reject) => {
      let outcome;
      const run = () => {
        try {
          const value = handle();
          outcome = () => {
            heard(value);
            resolve(value);
          };
        } catch (cause) {
          outcome = () => {
            // Without the file there was nothing to replace what was given up.
            if (cause === "gone") this.asked = -1;
            reject(cause);
          };
        }
      };
      if (this.when[kind] === "early") run();
      this.requests.push({
        kind,
        answer() {
          if (!outcome) run();
          outcome();
        },
        fail: () => reject("offline"),
      });
    });
  }
  show(at) {
    const state = { loading: false, confirming: false };
    const pane = openDraft(
      this.draft,
      {
        read: signal => {
          const sent = this.clock;
          return this.send(
            "read",
            () => {
              if (this.disk === undefined) throw "gone";
              return { content: this.disk, version: `v:${this.disk}` };
            },
            ({ content }) => {
              if (!signal?.aborted) this.heard = { content, sent };
            },
          );
        },
        save: (content, version) => {
          this.crossed ||= this.draft.reloading;
          const typed = this.typedAt;
          this.sending = content;
          return this.send(
            "save",
            () => {
              if (this.disk === undefined) throw "gone";
              if (version !== `v:${this.disk}`) throw "changed";
              this.write(content);
              return { content, version: `v:${content}` };
            },
            () => {
              this.heard = { content, sent: Infinity };
              if (typed === this.typedAt) this.settledAt = this.clock;
            },
          ).finally(() => (this.sending = undefined));
        },
        refusal: cause => (cause === "changed" || cause === "gone" ? cause : undefined),
      },
      { state, started() {}, taken() {}, saved() {}, failed() {} },
    );
    this.panes[at] = { pane, state };
  }
  dirty() {
    return this.draft.content !== this.draft.original;
  }
  /** What can be done now, as the pane's buttons and keys allow it. */
  steps() {
    const steps = [];
    // Someone else's text, a letter that is typed here too, and the file deleted.
    for (const text of ["1", "0x", undefined]) if (text !== this.disk) steps.push(`disk ${text ?? ""}`);
    const { content, loaded, reloading, saving, composing } = this.draft;
    for (const at of PANES) {
      const shown = this.panes[at];
      if (!shown) {
        steps.push(`back ${at}`);
        continue;
      }
      steps.push(`away ${at}`);
      if (loaded && !reloading && composing === undefined) {
        steps.push(`type ${at}`, `compose ${at}`);
        if (content) steps.push(`delete ${at}`);
      }
      if (this.composer === at) steps.push(`commit ${at}`, `cancel ${at}`);
      if (!shown.state.loading && !reloading) steps.push(`reload ${at}`);
      if (this.dirty() && !saving) steps.push(`save ${at}`);
      if (shown.state.confirming && !reloading) steps.push(`discard ${at}`);
    }
    for (let index = 0; index < this.requests.length; index++) steps.push(`answer ${index}`, `fail ${index}`);
    if (this.timers.size) steps.push("late");
    return steps;
  }
  typed(text) {
    this.draft.content = text;
    typedIn(this.draft);
    this.typedAt = this.clock;
  }
  composed() {
    this.composer = undefined;
    setComposing(this.draft, false);
    this.draft.composing = undefined;
  }
  async take(step) {
    timers = this.timers;
    const [what, which] = step.split(" "),
      at = Number(which),
      shown = this.panes[at];
    this.clock++;
    this.heard = undefined;
    let before = this.draft.content;
    // Typed back to this, nothing is left to save.
    const { original } = this.draft,
      known = this.sending ?? original;
    if (what === "disk") this.write(which || undefined);
    else if (what === "back") this.show(at);
    else if (what === "away") {
      if (this.composer === at) this.composed();
      shown.pane.close();
      this.panes[at] = undefined;
    } else if (what === "type") this.typed(before + "x");
    else if (what === "delete") this.typed(before.slice(0, -1));
    else if (what === "compose") {
      this.composer = at;
      setComposing(this.draft, true);
    } else if (what === "commit") {
      this.typed(before + "x");
      before = this.draft.content;
      this.composed();
    } else if (what === "cancel") this.composed();
    else if (what === "save") void shown.pane.save();
    else if (what === "reload") shown.pane.reload();
    else if (what === "discard") {
      this.settledAt = this.clock;
      this.asked = this.clock;
      shown.pane.discard();
    } else if (what === "answer") this.requests.splice(at, 1)[0].answer();
    else if (what === "fail") {
      const [{ kind, fail }] = this.requests.splice(at, 1);
      fail();
      // A save that failed may have gone through: the file is looked at again.
      if (kind === "read") this.failed = this.clock;
    } else if (what === "late") {
      for (const timer of [...this.timers]) {
        this.timers.delete(timer);
        timer.run();
      }
      this.failed = this.clock;
    }
    if (what === "type" || what === "delete") before = this.draft.content;
    await settle();
    // 1. Typed since it was last saved or given up: it stays.
    if (this.draft.content !== before && this.typedAt > this.settledAt && before !== known)
      assert.fail(`lost ${before}, shows ${this.draft.content}`);
    // It is marked as saved by a save, or by a look at the host begun after the typing.
    if (this.draft.original !== original) {
      assert.equal(this.draft.original, this.heard?.content, "taken for the host's text");
      if (this.draft.content === before && before !== original)
        assert.ok(this.heard.sent >= this.typedAt, "marked as saved by an answer from before it was typed");
      if (this.draft.content === this.draft.original) this.settledAt = this.clock;
    }
    assert.ok(!this.crossed, "saved while it was reloaded");
    // Nothing is written over text an input method is still composing.
    if (this.composer !== undefined) assert.equal(this.draft.content, before, "replaced while composing");
    // 2. Locked only while something is on its way that ends it.
    if (this.draft.reloading) assert.ok(this.timers.size, "locked, and nothing ends it");
  }
  /** Every answer in, the first or the last sent first. */
  async finish(last) {
    if (this.composer !== undefined) await this.take(`cancel ${this.composer}`);
    for (let i = 0; this.requests.length; i++) {
      assert.ok(i < 100, "asks for ever");
      await this.take(`answer ${last ? this.requests.length - 1 : 0}`);
    }
  }
  check() {
    const { content, version, loaded, reloading, saving, checking } = this.draft,
      states = this.panes.filter(Boolean).map(({ state }) => state);
    assert.ok(!reloading && !saving && !checking, "still busy");
    assert.equal(this.timers.size, 0, "a limit left running");
    // With no pane on it nobody looks; it is looked at when one opens. Nor is a file that could not be read.
    if (!states.length || !loaded) return;
    for (const state of states) assert.ok(!state.loading, "still reading");
    // Not told what the host has now: the text is kept as it was, which is all there is to say.
    if (this.failed !== undefined) return;
    if (this.disk === undefined) {
      for (const state of states) assert.equal(state.warning, "gone", "the warning");
      return;
    }
    // Given up and not typed in since: gone, and not asked about again.
    if (this.asked > this.typedAt) {
      assert.equal(this.dirty(), false, "given up, and still there");
      assert.ok(!states.some(state => state.confirming), "given up, and asked about again");
    }
    // 3. The mark, the text and the host agree, and a draft on an old version says so in every pane.
    // Typed back to the old version it says so still; not typed in since it was saved, it follows the host.
    if (version === `v:${this.disk}` || this.typedAt <= this.settledAt)
      assert.equal(this.dirty(), content !== this.disk, `mark: ${this.dirty()}, shows ${content}, host ${this.disk}`);
    for (const state of states)
      assert.equal(state.warning, version === `v:${this.disk}` ? undefined : "changed", "the warning");
  }
}
const STARTS = {
  "not read yet": [],
  "as opened": [],
  "with a draft": ["type 0"],
  "about to give a draft up": ["type 0", "reload 0"],
  "a draft given up, the file on its way": ["type 0", "reload 0", "discard 0"],
  "a letter deleted, the save on its way": ["delete 1", "save 1"],
  "a letter deleted, given up, the save on its way": ["delete 1", "save 1", "reload 0", "discard 0"],
  "given up while composing beside it": ["type 0", "reload 0", "compose 1", "discard 0"],
  "a letter typed, the host looked at before it": ["disk 0x", "type 1"],
};
async function play(when, start, steps) {
  const world = new World(when);
  for (const at of PANES) world.show(at);
  await settle();
  if (start !== "not read yet") await world.finish(false);
  for (const step of STARTS[start]) await world.take(step);
  for (const step of steps) await world.take(step);
  return world;
}
const tell = (when, start, steps, cause) =>
  `${start}; host reads ${when.read}, saves ${when.save}: ${steps.join(", ")}\n  ${cause.message}`;
/** Every order of `depth` steps after `start`. From a start alike on both sides, only one of each mirrored pair. */
async function everyOrder(when, start, depth) {
  let orders = 0;
  const wrong = [];
  async function from(steps) {
    let world;
    try {
      world = await play(when, start, steps);
      if (steps.length < depth) {
        const mirrored =
          !STARTS[start].length && !steps.some(step => / [01]$/.test(step) && !step.startsWith("answer"));
        for (const step of world.steps()) {
          if (mirrored && !step.startsWith("answer") && step.endsWith(" 1")) continue;
          await from([...steps, step]);
          if (wrong.length >= 5) return;
        }
        return;
      }
      orders++;
      await world.finish(false);
      world.check();
      const other = await play(when, start, steps);
      if (other.requests.length < 2) return;
      await other.finish(true);
      other.check();
    } catch (cause) {
      wrong.push(tell(when, start, steps, cause));
    }
  }
  await from([]);
  return { orders, wrong };
}

/** A number from 0 to 1, the same series for the same seed. */
function series(seed) {
  return () => {
    seed = (seed + 0x6d2b79f5) | 0;
    let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}
/** One long order, picked at random as it goes. */
async function walk(when, seed) {
  const pick = series(seed),
    steps = [];
  try {
    const world = await play(when, "as opened", []);
    // Half of them with nothing failing: those are held to more at the end.
    const fails = seed % 2 === 0;
    while (steps.length < WALK_LENGTH) {
      const all = world.steps().filter(step => fails || !/^(fail|late)/.test(step));
      const step = all[Math.floor(pick() * all.length)];
      steps.push(step);
      await world.take(step);
    }
    await world.finish(pick() < 0.5);
    world.check();
  } catch (cause) {
    return tell(when, "as opened", steps, cause);
  }
}

// In threads of their own: beside each other, and without the test runner's
// tracking of every promise, which takes most of the time.
if (isMainThread) {
  const run = data =>
    new Promise((resolve, reject) =>
      new Worker(new URL(import.meta.url), { workerData: data, execArgv: ["--import", "tsx"] })
        .on("message", resolve)
        .on("error", reject),
    );
  test(
    `two panes on one file, every order of ${DEPTH} steps, and long ones at random`,
    { timeout: 3600000 },
    async t => {
      const results = await Promise.all(HOSTS.map(run));
      const wrong = results.flatMap(result => result.wrong);
      assert.deepEqual(wrong, [], wrong.join("\n"));
      const orders = results.reduce((sum, result) => sum + result.orders, 0);
      assert.ok(orders > 1000, "it went through them");
      t.diagnostic(`${orders} orders`);
    },
  );
} else {
  const all = { orders: 0, wrong: [] };
  for (const start of Object.keys(STARTS)) {
    const { orders, wrong } = await everyOrder(workerData, start, DEPTH);
    all.orders += orders;
    all.wrong.push(...wrong);
  }
  for (let seed = 0; seed < WALKS && all.wrong.length < 5; seed++) {
    const wrong = await walk(workerData, seed);
    if (wrong) all.wrong.push(wrong);
  }
  parentPort.postMessage(all);
}
