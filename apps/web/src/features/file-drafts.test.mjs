// One file in two panes: every order of typing, saving, the file changed on
// the host, reloading, giving the draft up, stepping to another tab and back,
// and answers that come late, against the rules in file-drafts.ts. The host is
// made up here; everything else is the code the pane runs (`openDraft`).
import { test } from "node:test";
import assert from "node:assert/strict";
import { Worker, isMainThread, parentPort, workerData } from "node:worker_threads";
import { toRaw } from "vue";
import { fileDraft, openDraft, typedIn } from "./file-drafts.ts";

/** Steps after each start. 6 takes minutes: for a change to the rules, by hand. */
const DEPTH = Number(process.env.TENDLY_DRAFT_DEPTH ?? 5);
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
/** Two panes on one file, and what a person knows of it: what they typed, gave up and what the host ever had. */
class World {
  constructor(when) {
    this.when = when;
    this.disk = "0";
    this.wrote = new Set(["0"]);
    this.requests = [];
    this.letters = 0;
    this.clock = 0;
    this.typedAt = -1;
    this.gaveUpAt = -1;
    this.draft = { ...FRESH };
    this.panes = [undefined, undefined];
  }
  text() {
    return { content: this.disk, version: `v:${this.disk}` };
  }
  write(text) {
    this.disk = text;
    this.wrote.add(text);
    // The watch on the folder tells every pane there is, whoever wrote.
    for (const pane of this.panes) void pane?.pane.check();
  }
  send(kind, handle) {
    return new Promise((resolve, reject) => {
      let outcome;
      const run = () => {
        try {
          const value = handle();
          outcome = () => resolve(value);
        } catch (cause) {
          outcome = () => reject(cause);
        }
      };
      if (this.when[kind] === "early") run();
      this.requests.push(() => {
        if (!outcome) run();
        outcome();
      });
    });
  }
  show(at) {
    const state = { loading: false, saving: false, confirming: false };
    const pane = openDraft(
      this.draft,
      {
        read: () => this.send("read", () => this.text()),
        save: (content, version) =>
          this.send("save", () => {
            if (version !== `v:${this.disk}`) throw "changed";
            this.write(content);
            return { content, version: `v:${content}` };
          }),
        refusal: cause => (cause === "changed" ? cause : undefined),
      },
      { state, started() {}, taken() {}, saved() {}, failed: cause => assert.fail(String(cause)) },
    );
    this.panes[at] = { pane, state };
  }
  dirty() {
    return this.draft.content !== this.draft.original;
  }
  /** What can be done now, as the pane's buttons and keys allow it. */
  steps() {
    const steps = ["disk"];
    for (const at of PANES) {
      const shown = this.panes[at];
      if (!shown) {
        steps.push(`back ${at}`);
        continue;
      }
      steps.push(`away ${at}`);
      const { state } = shown;
      if (!state.loading && this.draft.loaded) steps.push(`type ${at}`);
      if (!state.loading && !state.saving) {
        steps.push(`reload ${at}`);
        if (this.dirty()) steps.push(`save ${at}`);
      }
      if (state.confirming) steps.push(`discard ${at}`);
    }
    for (let index = 0; index < this.requests.length; index++) steps.push(`answer ${index}`);
    return steps;
  }
  async take(step) {
    const [what, which] = step.split(" "),
      shown = this.panes[which],
      before = this.draft.content;
    this.clock++;
    if (what === "disk") this.write(`${this.disk}D${++this.letters}`);
    else if (what === "back") this.show(which);
    else if (what === "away") {
      shown.pane.close();
      this.panes[which] = undefined;
    } else if (what === "type") {
      this.draft.content += `t${++this.letters}`;
      typedIn(this.draft);
      this.typedAt = this.clock;
    } else if (what === "save") void shown.pane.save();
    else if (what === "reload") {
      // Without changes there is nothing to ask about; the click itself is the word.
      if (!this.dirty()) this.gaveUpAt = this.clock;
      shown.pane.reload();
    } else if (what === "discard") {
      this.gaveUpAt = this.clock;
      this.asked = this.clock;
      shown.pane.discard();
    } else if (what === "answer") this.requests.splice(Number(which), 1)[0]();
    const typed = this.draft.content;
    if (what !== "type") await settle();
    // 1. Typed since the last word to give it up, and never on the host: it stays.
    const old = what === "type" ? typed : before;
    if (this.draft.content !== old && !this.wrote.has(old) && this.typedAt > this.gaveUpAt)
      assert.fail(`lost ${old}, shows ${this.draft.content}`);
  }
  /** Every answer in, the first or the last sent first. */
  async finish(last) {
    for (let i = 0; this.requests.length; i++) {
      assert.ok(i < 100, "asks for ever");
      await this.take(`answer ${last ? this.requests.length - 1 : 0}`);
    }
  }
  check() {
    const { content, version } = this.draft,
      states = this.panes.filter(Boolean).map(({ state }) => state);
    // With no pane on it nobody looks; it is looked at when one opens.
    if (!states.length) return;
    for (const state of states) assert.ok(!state.loading && !state.saving, "still busy");
    // 2. Given up and not typed in since: gone, and not asked about again.
    if (this.asked > this.typedAt) {
      assert.equal(this.dirty(), false, "given up, and still there");
      assert.ok(!states.some(state => state.confirming), "given up, and asked about again");
    }
    // 3. The mark, the text and the host agree, and a draft on an old version says so in every pane.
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

// In threads of their own: beside each other, and without the test runner's
// tracking of every promise, which takes most of the time.
if (isMainThread) {
  const run = data =>
    new Promise((resolve, reject) =>
      new Worker(new URL(import.meta.url), { workerData: data, execArgv: ["--import", "tsx"] })
        .on("message", resolve)
        .on("error", reject),
    );
  test(`two panes on one file, every order of ${DEPTH} steps`, { timeout: 3600000 }, async t => {
    const results = await Promise.all(HOSTS.map(run));
    const wrong = results.flatMap(result => result.wrong);
    assert.deepEqual(wrong, [], wrong.join("\n"));
    const orders = results.reduce((sum, result) => sum + result.orders, 0);
    assert.ok(orders > 1000, "it went through them");
    t.diagnostic(`${orders} orders`);
  });
} else {
  const all = { orders: 0, wrong: [] };
  for (const start of Object.keys(STARTS)) {
    const { orders, wrong } = await everyOrder(workerData, start, DEPTH);
    all.orders += orders;
    all.wrong.push(...wrong);
  }
  parentPort.postMessage(all);
}
