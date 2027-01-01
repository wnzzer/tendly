import test from "node:test";
import assert from "node:assert/strict";
import {
  browserReaches,
  learnAgents,
  machineAgents,
  openMachineAgent,
  OutOfBrowserReach,
  readKnownAgents,
  saveKnownAgents,
} from "./machine-agents.ts";

const session = (id, role, more = {}) => ({
  id,
  title: `session ${id}`,
  provider: "claude_code",
  status: "running",
  activity: "idle",
  workspace_id: "w",
  branch: null,
  ...(role !== undefined && { role }),
  ...more,
});
const machine = (name, sessions, more = {}) => ({
  id: `id-${name}`,
  name,
  granted: "control",
  online: true,
  workspaces: [],
  sessions,
  ...more,
});
const away = (name, more = {}) => machine(name, [], { online: false, problem: "nothing answered", ...more });
const list = (machines, before = {}) => machineAgents(machines, learnAgents(machines, before));

test("every super agent of every machine has a row, and a machine with none has no room", () => {
  const rows = list([
    machine("box", [session("a", "brain", { activity: "working" }), session("b", null), session("c", "brain")]),
    machine("plain", [session("d", null)]),
    machine("empty", []),
    machine("seen", [session("e", "brain", { activity: "waiting_for_approval" })], { granted: "view" }),
  ]);
  assert.deepEqual(
    rows.map(row => [row.machine.name, row.session?.id, row.online, row.allowed, row.state]),
    [
      ["box", "a", true, true, "working"],
      ["box", "c", true, true, "idle"],
      ["seen", "e", true, false, "waiting"],
    ],
  );
});

test("a machine that went away keeps the rows it had, and one never seen is named once", () => {
  const known = learnAgents([machine("box", [session("a", "brain")]), machine("plain", [session("b", null)])], {});
  const rows = list([away("box"), away("plain"), away("new"), away("caller", { online: null })], known);
  assert.deepEqual(
    rows.map(row => [row.machine.name, row.session?.id, row.online, row.state]),
    [
      ["box", "a", false, undefined],
      ["new", undefined, false, undefined],
    ],
  );
  // No longer paired, it is forgotten.
  assert.deepEqual(learnAgents([], known), {});
});

test("before the machines answer, the rows are last time's and say nothing of how they are", () => {
  const known = learnAgents([machine("box", [session("a", "brain")])], {});
  const [row, ...more] = machineAgents(undefined, known);
  assert.equal(more.length, 0);
  assert.deepEqual([row.session.id, row.online, row.allowed, row.state], ["a", undefined, undefined, undefined]);
});

test("a machine of an older version, which marks none, has its window offered instead", () => {
  const [row, ...more] = list([machine("old", [session("a"), session("b")])]);
  assert.equal(more.length, 0);
  assert.equal(row.older, true);
  assert.equal(row.session, undefined);
});

test("what was seen is kept in the browser, and what is damaged there is left", () => {
  const kept = new Map();
  const storage = { getItem: key => kept.get(key) ?? null, setItem: (key, value) => kept.set(key, value) };
  const known = learnAgents([machine("box", [session("a", "brain")])], {});
  saveKnownAgents(known, storage);
  assert.deepEqual(readKnownAgents(storage), known);
  for (const damaged of ["{", "3", "null", '{"x":{"name":"box"}}', '{"x":{"name":"box","agents":[{}]}}']) {
    kept.set([...kept.keys()][0], damaged);
    assert.deepEqual(readKnownAgents(storage), {});
  }
});

/** The page's own server answers `links` in turn, and the browser gets to the hosts in `within`. */
async function opened(agent, { links, within = [], anyway }) {
  const before = { window: globalThis.window, location: globalThis.location, fetch: globalThis.fetch };
  const asked = [],
    probed = [],
    tab = { opener: {}, location: { href: "" }, closed: false, close: () => (tab.closed = true) };
  globalThis.location = { protocol: "http:", origin: "http://here" };
  globalThis.window = { open: () => tab, location: globalThis.location };
  globalThis.fetch = async (url, init) => {
    if (init?.method === "POST") {
      asked.push(JSON.parse(init.body));
      const link = links.shift();
      return link
        ? Response.json({ url: link })
        : Response.json({ error: "box has no Tailscale address this machine knows of." }, { status: 409 });
    }
    probed.push(String(url));
    if (!within.includes(new URL(url).hostname)) throw new TypeError("Failed to fetch");
    return new Response();
  };
  let problem;
  try {
    await openMachineAgent(agent, anyway);
  } catch (cause) {
    problem = cause;
  } finally {
    Object.assign(globalThis, before);
  }
  return { asked, probed, tab, problem };
}
const box = { key: "k", machine: { id: "m", name: "box" }, session: { id: "s", title: "Planner" } };
const LAN = "http://192.168.0.5:28789/session/s?orchestrator=1#tendly-ticket=tdt_1";
const TAILNET = "https://box.tail1.ts.net/session/s?orchestrator=1#tendly-ticket=tdt_2";

test("it opens on the super agent, and the look beforehand has no ticket in it", async () => {
  const { asked, probed, tab, problem } = await opened(box, { links: [LAN], within: ["192.168.0.5"] });
  assert.equal(problem, undefined);
  assert.deepEqual(asked, [{ session_id: "s", super_agent: true }]);
  assert.deepEqual(probed, ["http://192.168.0.5:28789/api/health"]);
  assert.equal(tab.location.href, LAN);
  assert.equal(tab.opener, null);
});

test("a browser that does not get to its LAN address goes to its Tailscale one", async () => {
  const { asked, tab } = await opened(box, { links: [LAN, TAILNET], within: ["box.tail1.ts.net"] });
  assert.deepEqual(asked[1], { session_id: "s", super_agent: true, over_tailnet: true });
  assert.equal(tab.location.href, TAILNET);
});

test("where the browser gets to none of them the tab is closed, unless the person wants it anyway", async () => {
  for (const links of [[LAN], [LAN, TAILNET]]) {
    const { tab, problem } = await opened(box, { links });
    assert.ok(problem instanceof OutOfBrowserReach);
    assert.deepEqual([tab.closed, tab.location.href], [true, ""]);
  }
  const { tab, probed } = await opened(box, { links: [LAN], anyway: true });
  assert.deepEqual([tab.location.href, probed], [LAN, []]);
});

test("an older version is opened at its first page, without a look it could not answer", async () => {
  const { asked, probed, tab } = await opened(
    { key: "k", machine: box.machine, older: true },
    { links: ["http://192.168.0.5:28789/#tendly-ticket=tdt_3"] },
  );
  assert.deepEqual([asked, probed], [[{}], []]);
  assert.equal(tab.location.href, "http://192.168.0.5:28789/#tendly-ticket=tdt_3");
});

test("a page that may not ask an HTTP address leaves the window to try", async () => {
  assert.equal(await browserReaches(LAN, "https:"), true);
});
