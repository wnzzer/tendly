import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";
import vue from "@vitejs/plugin-vue";
import { createSSRApp, nextTick } from "vue";
import { renderToString } from "vue/server-renderer";
import { menuEntries } from "./row-menu.ts";

let server, Sidebar, SessionRow, SessionsPage, i18n;
const workspace = {
  id: "sidebar-workspace",
  name: "Fixture workspace",
  root_path: "/fixture/sidebar",
  created_at: "2026-09-01T00:00:00Z",
};
const session = (id, changes = {}) => ({
  id,
  workspace_id: workspace.id,
  title: `Fixture ${id}`,
  provider: "codex",
  status: "stopped",
  endpoint_profile_id: null,
  provider_session_id: null,
  error: null,
  created_at: "2026-09-01T00:00:00Z",
  updated_at: "2026-09-01T00:00:00Z",
  ...changes,
});
const current = session("current");
const archived = session("archived", { archived_at: "2026-09-12T00:00:00Z", status: "running" });
let renderId = 0;

before(async () => {
  server = await createServer({
    configFile: false,
    root: fileURLToPath(new URL("../../", import.meta.url)),
    plugins: [vue()],
    server: { middlewareMode: true, hmr: false, ws: false },
    appType: "custom",
    optimizeDeps: { noDiscovery: true },
  });
  Sidebar = (await server.ssrLoadModule("/src/features/WorkspaceSidebar.vue")).default;
  SessionRow = (await server.ssrLoadModule("/src/features/SidebarSessionRow.vue")).default;
  SessionsPage = (await server.ssrLoadModule("/src/features/SessionsPage.vue")).default;
  i18n = (await server.ssrLoadModule("/src/i18n/index.ts")).useI18n();
  i18n.setLocale("en");
});
after(async () => {
  await server?.close();
});

async function render(component, props, configure) {
  let state, exposed;
  const wrapper = {
    ...component,
    async setup(props, context) {
      state = component.setup(props, {
        ...context,
        expose(value) {
          exposed = value;
          context.expose(value);
        },
      });
      await configure?.(state);
      return state;
    },
  };
  const html = await renderToString(createSSRApp(wrapper, props));
  return { html, state, exposed };
}
/** A row's right-click and "⋯" menu, by item id; a separator is "-". */
const menuOf = state => menuEntries(state.menuItems());
const itemOf = (state, id) => menuOf(state).find(entry => entry.id === id);
const sidebarProps = changes => ({
  workspaces: [workspace],
  sessions: [current, archived],
  selectedWorkspaceId: workspace.id,
  archiveSupported: true,
  storageKey: `session-sidebar-test-${++renderId}`,
  ...changes,
});

test("All sessions is a page now: the sidebar links to it and lists no library of its own", async t => {
  let requests = 0,
    opened = 0;
  t.mock.method(globalThis, "fetch", async () => {
    requests++;
    throw Error("unexpected request");
  });
  const { html } = await render(Sidebar, sidebarProps({ currentPage: "sessions", onAllSessions: () => opened++ }));
  assert.match(
    html,
    /class="[^"]*workspace-all-sessions-button[^"]*"[^>]*aria-current="page"[^>]*aria-label="All sessions"/,
  );
  assert.doesNotMatch(
    html,
    /workspace-global-nav|sidebar-session-library|all-sessions-list|role="dialog"|data-sidebar-session-id="archived"/,
  );
  assert.equal(requests, 0);
});

test("the session library page filters by archive state and fuzzy query without duplicating rows", async () => {
  const { html, state } = await render(
    SessionsPage,
    { workspaces: [workspace], sessions: [current, archived], archiveSupported: true },
    state => {
      state.archive.value = "archived";
      state.query.value = "fxtr arcvd";
    },
  );
  assert.deepEqual(
    state.filtered.value.map(entry => entry.session.id),
    [archived.id],
  );
  assert.equal((html.match(/<strong[^>]*>Fixture archived<\/strong>/g) ?? []).length, 1);
  for (const label of ["workspace", "provider", "status", "archive state"])
    assert.ok(html.includes(`Filter sessions by ${label}`));
});

test("archive and restore actions emit only reversible metadata intent and reject unsupported or busy attempts", async t => {
  let requests = 0;
  t.mock.method(globalThis, "fetch", async () => {
    requests++;
    throw Error("unexpected request");
  });
  for (const fixture of [current, archived]) {
    const changes = [];
    const { state } = await render(SessionRow, {
      session: fixture,
      archiveSupported: true,
      onArchive: (...args) => changes.push(args),
    });
    const item = itemOf(state, "archive");
    assert.equal(item.label, fixture.archived_at ? "Restore session" : "Archive session");
    assert.ok(!item.off);
    item.run();
    assert.deepEqual(changes, [[fixture, !fixture.archived_at]]);
  }
  for (const props of [{ archiveSupported: false }, { archiveSupported: true, archiveBusy: true }]) {
    const changes = [];
    const { state } = await render(SessionRow, {
      session: current,
      ...props,
      onArchive: (...args) => changes.push(args),
    });
    assert.ok(itemOf(state, "archive").off, "greyed, with the reason");
    state.archiveSession();
    assert.deepEqual(changes, []);
  }
  assert.equal(requests, 0);
});

test("sidebar guards duplicate or unsupported archive intent as well as row controls", async () => {
  for (const props of [{ archiveSupported: false }, { archiveBusyIds: [current.id] }]) {
    const events = [];
    const { state } = await render(
      Sidebar,
      sidebarProps({ ...props, onArchiveSession: (...args) => events.push(args) }),
    );
    state.archiveSession(current, true);
    assert.deepEqual(events, []);
  }
  const events = [];
  const { state } = await render(Sidebar, sidebarProps({ onArchiveSession: (...args) => events.push(args) }));
  state.archiveSession(current, true);
  assert.deepEqual(events, [[current, true]]);
});

test("a row has one menu, opened by its ⋯ or a right-click, in the order every menu has", async () => {
  const environment = [],
    opened = [];
  const { html, state } = await render(SessionRow, {
    session: current,
    archiveSupported: true,
    onEnvironment: id => environment.push(id),
    onOpen: value => opened.push(value),
  });
  assert.ok(html.includes('aria-label="Session actions for Fixture current"'));
  assert.match(html, /data-menu-row/);
  assert.match(html, /<button[^>]*session-more-button[^>]*aria-haspopup="menu"/);
  assert.deepEqual(
    menuOf(state).map(entry => entry.id ?? entry),
    ["open", "info", "rename", "environment", "archive", "-", "delete"],
  );
  itemOf(state, "environment").run();
  assert.deepEqual(environment, [current.id]);
  assert.deepEqual(opened, []);
});

test("session rows expose a rename action without opening or changing the session", async () => {
  const renamed = [];
  const { state } = await render(SessionRow, {
    session: current,
    archiveSupported: true,
    onRename: (...args) => renamed.push(args),
  });
  assert.equal(itemOf(state, "rename").label, "Rename session");
  itemOf(state, "rename").run();
  assert.equal(state.renaming.value, true);
  assert.equal(state.titleDraft.value, current.title);
  state.titleDraft.value = "  Concrete Claude task  ";
  state.submitRename();
  assert.equal(state.renaming.value, false);
  assert.deepEqual(renamed, [[current, "Concrete Claude task"]]);
});

test("revealSession expands and scrolls the matching row while preserving canvas selection and CLI state", async () => {
  const events = [],
    scrolls = [],
    focuses = [];
  const { state, exposed } = await render(
    Sidebar,
    sidebarProps({ onSelectWorkspace: id => events.push(id), onOpenSession: value => events.push(value) }),
  );
  state.query.value = "nonmatching search";
  state.preferences.value.expanded[workspace.id] = false;
  state.sidebarElement.value = {
    querySelector(selector) {
      assert.equal(selector, ".workspace-groups");
      return {
        querySelectorAll() {
          return [
            {
              dataset: { sidebarSessionId: current.id },
              scrollIntoView(options) {
                scrolls.push(options);
              },
              querySelector() {
                return {
                  focus(options) {
                    focuses.push(options);
                  },
                };
              },
            },
          ];
        },
      };
    },
  };
  assert.equal(await exposed.revealSession(current.id), true);
  assert.equal(state.query.value, "");
  assert.equal(state.preferences.value.expanded[workspace.id], true);
  assert.equal(scrolls.length, 1);
  assert.deepEqual(focuses, [{ preventScroll: true }]);
  assert.deepEqual(events, []);
  assert.equal(await exposed.revealSession("missing"), false);
});

test("revealSession sends an archived session to the library page, filtered to archived", async () => {
  const shown = [];
  const { exposed } = await render(Sidebar, sidebarProps({ onShowInSessions: (...args) => shown.push(args) }));
  assert.equal(await exposed.revealSession(archived.id), true);
  assert.deepEqual(shown, [[archived.id, true]]);
});

test("bilingual row actions translate application text but preserve session titles", async () => {
  const title = "Keep original 标题";
  for (const [locale, label] of [
    ["zh-CN", "归档会话"],
    ["en", "Archive session"],
  ]) {
    i18n.setLocale(locale);
    const { html, state } = await render(SessionRow, { session: { ...current, title }, archiveSupported: true });
    assert.equal(itemOf(state, "archive").label, label);
    assert.ok(html.includes(title));
  }
  i18n.setLocale("en");
});

test("delete asks first, and says why a session that is neither archived nor temporary cannot be deleted", async () => {
  const { state: kept } = await render(SessionRow, { session: current, archiveSupported: true });
  assert.equal(itemOf(kept, "delete").off, "Archive it first; then it can be deleted.");
  const deleted = [];
  const { state } = await render(SessionRow, {
    session: archived,
    archiveSupported: true,
    onDelete: value => deleted.push(value),
  });
  const item = itemOf(state, "delete");
  assert.ok(item.danger && !item.off);
  assert.ok(item.confirm.text.includes(archived.title));
  item.run();
  assert.deepEqual(deleted, [archived]);
});

test("select mode archives, restores and deletes only the ticked rows that allow it", async () => {
  const events = [];
  const { state } = await render(
    SessionsPage,
    {
      workspaces: [workspace],
      sessions: [current, archived],
      archiveSupported: true,
      onArchiveSessions: (...args) => events.push(["archive", ...args]),
      onDeleteSessions: list => events.push(["delete", list]),
    },
    state => {
      state.archive.value = "all";
    },
  );
  state.checkAll();
  assert.deepEqual(state.checkedIds.value.sort(), [archived.id, current.id].sort());
  state.invert();
  assert.deepEqual(state.checkedIds.value, []);
  state.checkAll();
  state.bulkArchive(true);
  assert.deepEqual(events.shift(), ["archive", [current], true]);
  await nextTick();
  await nextTick();
  assert.deepEqual(state.checkedIds.value, [], "nothing under way: the choice is let go");
  state.checkAll();
  state.bulkDelete();
  assert.deepEqual(events.shift(), ["delete", [archived]]);
});

test("Claude Code, Codex and pi share identity actions in the sidebar, including the exact native ID", async () => {
  for (const provider of ["claude_code", "codex", "pi"]) {
    const native = `native-${provider}`;
    const { state } = await render(SessionRow, {
      session: session(provider, { provider, provider_session_id: native }),
    });
    for (const id of ["rename", "environment", "copy", "info"]) assert.ok(itemOf(state, id), `${provider}: ${id}`);
    // What to copy (the resume command, the exact native ID) opens from one "Copy" row.
    const copies = itemOf(state, "copy").items;
    assert.equal(copies.find(entry => entry.id === "copy-id").copy, native);
    assert.ok(copies.find(entry => entry.id === "copy-command").copy.endsWith(provider));
  }
  const { state } = await render(SessionRow, { session: current });
  assert.ok(!menuOf(state).some(entry => entry.id?.startsWith("copy")), "a new session has nothing to copy yet");
});

test("a row says what was last asked there, and archives in one step", async () => {
  const { html } = await render(SessionRow, {
    session: session("claude_code", { title: "Claude Code", preview: "why is the build red" }),
    archiveSupported: true,
  });
  assert.ok(html.includes("why is the build red"), "the last thing said tells alike-named rows apart");
  assert.ok(html.includes("session-archive-quick"), "archive sits on the row, not inside its menu");
  assert.ok(html.includes("session-swipe-action"), "and is what a swipe reveals on a phone");
  const { html: bare } = await render(SessionRow, { session: session("claude_code", { title: "Claude Code" }) });
  assert.ok(!bare.includes("workspace-session-preview"), "nothing said yet means no second line");
  assert.ok(!bare.includes("session-archive-quick"), "and no archive where the server cannot");
});

test("a row's state is a badge on the client's icon, and only work under way moves", async () => {
  const states = { starting: "starting", running: "At work", waiting: "Needs you", failed: "failed" };
  const moving = { starting: true, running: true, waiting: false, failed: false };
  for (const [status, label] of Object.entries(states)) {
    const { html } = await render(SessionRow, {
      session: session(status, { status, activity: status === "running" ? "working" : undefined }),
    });
    const badge = html.match(/<span[^>]*class="status-badge ([a-z ]+)"[^>]*>/);
    assert.ok(badge, `${status} has a badge`);
    assert.deepEqual(
      badge[1].split(" ").filter(c => c !== "live"),
      [status],
    );
    assert.equal(badge[1].split(" ").includes("live"), moving[status], `${status} live`);
    assert.ok(badge[0].includes(`aria-label="${label}"`) && badge[0].includes(`title="${label}"`), badge[0]);
    // The badge sits inside the icon's box, and the old trailing dot is gone.
    assert.match(html, /workspace-session-provider[^>]*>.*<svg.*status-badge/s);
    assert.doesNotMatch(html, /state-dot/);
  }
  // Stopped, finished with its client still open, and a terminal wear none: the
  // tooltip tells which, and a stopped one's icon is faint.
  const quiet = async changes => (await render(SessionRow, { session: session("quiet", changes) })).html;
  const stopped = await quiet({ status: "stopped" }),
    idle = await quiet({ status: "running", activity: "idle" }),
    terminal = await quiet({ status: "running", provider: "terminal" });
  for (const html of [stopped, idle, terminal]) assert.doesNotMatch(html, /status-badge|state-dot/);
  assert.match(stopped, /workspace-session-provider codex off/);
  assert.doesNotMatch(idle, /workspace-session-provider codex off/);
  assert.match(idle, /title="[^"]*Nothing under way; its client is still open"/);
  assert.match(terminal, /title="[^"]*a terminal does not say whether it is working"/);
});

test("reviewer sessions in the sidebar are distinguished from ordinary sessions and show their status", async () => {
  const orchestrator = await server.ssrLoadModule("/src/features/orchestrator.ts");
  const previous = orchestrator.knownBrains.value;
  orchestrator.knownBrains.value = [
    {
      session: session("brain-1"),
      running: 0,
      waiting: 0,
      requirements: [],
      worker_session_ids: [],
      ticket_sessions: [
        { session_id: "rv-run", ticket_key: "T-13", role: "reviewer" },
        { session_id: "rv-fail", ticket_key: "T-14", role: "reviewer" },
        { session_id: "rv-stop", ticket_key: "T-15", role: "reviewer" },
      ],
    },
  ];
  try {
    const running = await render(SessionRow, {
      session: session("rv-run", { title: "T-13 · reviewer", status: "running", activity: "working" }),
    });
    assert.match(running.html, /sidebar-session-row[^>]*reviewer/);
    assert.match(running.html, /status-badge review live/);
    assert.match(running.html, /session-ticket-mark reviewer[^>]*>T-13 · Review session</);
    assert.match(running.html, /session-reviewer-status review[^>]*>Reviewing</);

    const done = await render(SessionRow, {
      session: session("rv-run", { title: "T-13 · reviewer", status: "running", activity: "idle" }),
    });
    assert.doesNotMatch(done.html, /status-badge/);
    assert.match(done.html, /session-reviewer-status idle[^>]*>Idle</);

    const failed = await render(SessionRow, {
      session: session("rv-fail", { title: "T-14 · reviewer", status: "failed", error: "HTTP 400" }),
    });
    assert.match(failed.html, /status-badge failed/);
    assert.match(failed.html, /session-reviewer-status danger[^>]*title="HTTP 400"[^>]*>failed</);

    const stopped = await render(SessionRow, {
      session: session("rv-stop", { title: "T-15 · reviewer", status: "stopped", stop_reason: "Idle for 15 min" }),
    });
    assert.match(stopped.html, /status-badge stopped/);
    assert.match(stopped.html, /session-reviewer-status idle[^>]*>Asleep</);
  } finally {
    orchestrator.knownBrains.value = previous;
  }
});

test("the sidebar draws no session until it is known which are the super agent's, and all if that cannot be read", async t => {
  const orchestrator = await server.ssrLoadModule("/src/features/orchestrator.ts");
  const recent = { created_at: new Date().toISOString(), updated_at: new Date().toISOString() };
  const props = sidebarProps({ sessions: [session("current", recent), session("worker", recent)] });
  const saved = globalThis.fetch;
  let answer;
  globalThis.fetch = () => new Promise(resolve => (answer = resolve));
  t.after(() => {
    globalThis.fetch = saved;
    orchestrator.knownBrains.value = [];
  });

  const failing = orchestrator.refreshBrains();
  const waiting = (await render(Sidebar, props)).html;
  assert.doesNotMatch(waiting, /Fixture (current|worker)/);
  assert.doesNotMatch(waiting, /No sessions in this workspace/, "not known to be empty either");
  answer(new Response("{}", { status: 404 }));
  await assert.rejects(failing);
  const without = (await render(Sidebar, props)).html;
  assert.match(without, /Fixture current/);
  assert.match(without, /Fixture worker/, "a server without super agents lists every session");

  const reading = orchestrator.refreshBrains();
  assert.equal(orchestrator.brainsPending.value, true);
  const brain = { session: session("brain"), running: 0, waiting: 0, worker_session_ids: ["worker"] };
  answer(Response.json({ brains: [brain] }));
  await reading;
  assert.equal(orchestrator.brainsPending.value, false);
  const known = (await render(Sidebar, props)).html;
  assert.match(known, /Fixture current/);
  assert.doesNotMatch(known, /Fixture worker/);

  const later = orchestrator.refreshBrains();
  assert.equal(orchestrator.brainsPending.value, false, "only the first answer is waited for");
  answer(Response.json({ brains: [brain] }));
  await later;
});
