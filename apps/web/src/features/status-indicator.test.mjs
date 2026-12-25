import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { BREATHE_SECONDS, STATUS_SHAPE, canMove } from "./status-indicator.ts";
import { sessionBadge } from "./session-badge.ts";
import { ticketBadge } from "./ticket-badge.ts";

const ticket = changes => ({
  id: "t1",
  key: "A",
  title: "Work",
  provider: "claude_code",
  stage: "running",
  session_id: "s1",
  activity: "idle",
  ...changes,
});

test("only running, review and starting can move, and the breathing ones have a period", () => {
  const kinds = Object.keys(STATUS_SHAPE);
  assert.deepEqual(kinds.filter(canMove).sort(), ["review", "running", "starting"]);
  assert.deepEqual(Object.keys(BREATHE_SECONDS).sort(), ["review", "running"]);
});

test("a state looks the same whether a session or a ticket is in it", () => {
  const session = sessionBadge({ status: "running", activity: "working" });
  const worker = ticketBadge(ticket({ activity: "working" }));
  assert.equal(session.kind, worker.kind);
  assert.equal(session.live, true);
  assert.equal(worker.live, true);
  for (const [status, kind] of [
    ["starting", "starting"],
    ["waiting", "waiting"],
    ["failed", "failed"],
  ]) {
    assert.equal(sessionBadge({ status, activity: "working" }).kind, kind);
    assert.ok(kind in STATUS_SHAPE, `${kind} is drawn`);
  }
  assert.equal(sessionBadge({ status: "waiting" }).live, false);
  assert.equal(sessionBadge({ status: "failed" }).live, false);
});

test("every badge a session or ticket can wear is one the shared component draws, and live implies it can move", () => {
  for (const status of ["starting", "running", "waiting", "failed"]) {
    const badge = sessionBadge({ status, activity: "working" });
    assert.ok(badge.kind in STATUS_SHAPE);
    assert.equal(badge.live, canMove(badge.kind));
  }
  for (const stage of ["draft", "queued", "running", "delivered", "cancelled"]) {
    for (const activity of ["idle", "working", "starting"]) {
      const badge = ticketBadge(ticket({ stage, activity }));
      assert.ok(badge.kind in STATUS_SHAPE, badge.kind);
      if (badge.live) assert.ok(canMove(badge.kind), badge.kind);
    }
  }
});

test("the one component owns the breathing and honours reduced motion; no row carries its own", () => {
  const read = file => readFileSync(new URL(file, import.meta.url), "utf8");
  const badge = read("./StatusBadge.vue");
  assert.match(badge, /@keyframes status-breathe/);
  assert.match(badge, /@media \(prefers-reduced-motion: reduce\)[^]*animation: none/);
  for (const file of [
    "./SessionBadge.vue",
    "./TicketStateIcon.vue",
    "./TicketReviewBadge.vue",
    "./TicketPanelSummary.vue",
  ]) {
    const source = read(file);
    assert.match(source, /<StatusBadge/, file);
    assert.doesNotMatch(source, /@keyframes/, `${file} defines no animation of its own`);
  }
  // A session is marked through the one component that asks the one rule, wherever it is listed.
  for (const file of [
    "./SidebarSessionRow.vue",
    "./SessionsPage.vue",
    "./NativeSessionPane.vue",
    "./GitWorktrees.vue",
    "../components/LayoutNode.vue",
    "../App.vue",
  ])
    assert.match(read(file), /<SessionBadge/, file);
});

test("what is over is neutral grey, never green: delivered draws like cancelled and a stopped session", async () => {
  const { sourceText, compactCss } = await import("../source-text.mjs");
  const css = compactCss(sourceText(new URL("./StatusBadge.vue", import.meta.url)).split("<style scoped>")[1]);
  assert.doesNotMatch(css, /var\(--ok\)/, "no state badge uses the success green");
  assert.match(
    css,
    /^\.delivered,\.cancelled,\.stopped\{background:var\(--ground\);color:var\(--faint\);border:1\.5px solid var\(--faint\)\}$/m,
  );
  const ticketBadgeKinds = ["delivered", "cancelled"].map(
    stage => ticketBadge(ticket({ stage, activity: "stopped" })).kind,
  );
  assert.deepEqual(ticketBadgeKinds, ["delivered", "cancelled"]);
  assert.notEqual(STATUS_SHAPE.delivered, STATUS_SHAPE.cancelled, "the glyph still tells delivered from cancelled");
  const pane = sourceText(new URL("./OrchestratorPane.vue", import.meta.url));
  assert.doesNotMatch(pane, /'dt',[^\]]*'ok'/, "a finished requirement's dot is not green either");
});
