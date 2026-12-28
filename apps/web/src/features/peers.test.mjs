import test from "node:test";
import assert from "node:assert/strict";
import {
  GRANTS,
  GRANT_LABELS,
  GRANT_NOTES,
  INVITE_LINK_LABELS,
  foundAction,
  inviteLinks,
  lacksLan,
  looksLikeAddress,
  looksLikeInvite,
  opensWindow,
  pairProblem,
  pairReason,
  peerState,
  reachedAt,
  readyToPair,
  remoteState,
  routeNotes,
  REMOTE_STATE_LABELS,
  sidebarMachine,
  splitInvite,
  ticketFromHash,
  ticketsLine,
  unusedAddresses,
} from "./peers.ts";
import { zhCN } from "../i18n/index.ts";

test("a sign-in link from a paired machine carries its ticket in the fragment", () => {
  assert.equal(ticketFromHash("#tendly-ticket=tdt_abc"), "tdt_abc");
  assert.equal(ticketFromHash("tendly-ticket=tdt_abc&x=1"), "tdt_abc");
  assert.equal(ticketFromHash("#tendly-ticket=%20%20"), null);
  assert.equal(ticketFromHash("#tendly-token=abc"), null, "a token is not a ticket");
  assert.equal(ticketFromHash(""), null);
});

test("only a link with an invite code in it is offered for pairing", () => {
  assert.equal(looksLikeInvite("https://box.tail1.ts.net/#tendly-pair=AB12CD34EF56"), true);
  assert.equal(looksLikeInvite("  http://192.168.0.5:28789/settings/machines#tendly-pair=X  "), true);
  assert.equal(looksLikeInvite("https://box.tail1.ts.net/"), false);
  assert.equal(
    looksLikeInvite("https://box.tail1.ts.net/?tendly-pair=X"),
    false,
    "the code travels in the fragment only",
  );
  assert.equal(looksLikeInvite("AB12CD34EF56"), false);
  assert.equal(looksLikeInvite(""), false);
});

test("pairing asks the server once there is an invite link, or an address and a code", () => {
  assert.equal(readyToPair("https://box.tail1.ts.net/#tendly-pair=AB12", ""), true);
  assert.equal(readyToPair("192.168.0.5:28789", "AB12"), true);
  assert.equal(readyToPair("192.168.0.5:28789", "  "), false);
  assert.equal(readyToPair("  ", "AB12"), false);
});

test("an invite link comes apart into the address to call and its code", () => {
  assert.deepEqual(splitInvite("http://192.168.0.5:28789/#tendly-pair=AB12CD34EF56"), {
    address: "http://192.168.0.5:28789",
    code: "AB12CD34EF56",
  });
  assert.deepEqual(splitInvite("https://box.tail1.ts.net/#tendly-pair=AB12"), {
    address: "https://box.tail1.ts.net",
    code: "AB12",
  });
  assert.equal(splitInvite("https://box:8443/#tendly-pair=A1").address, "https://box:8443");
  assert.equal(splitInvite("http://[fd7a:115c::1]:28789/#tendly-pair=A1").address, "http://[fd7a:115c::1]:28789");
  assert.equal(splitInvite("http://box:1/settings/machines?x=1#tendly-pair=A1&y=2").address, "http://box:1");
  assert.deepEqual(splitInvite(" \n http://box:1/#tendly-pair=A1\t "), { address: "http://box:1", code: "A1" });
});

test("what is not an invite link with a code is left as it was typed", () => {
  for (const text of [
    "http://box:1/#tendly-pair=",
    "http://box:1/#tendly-pair=%20",
    "http://box:1/",
    "http://box:1/?tendly-pair=A1",
    "192.168.0.5:28789",
    "localhost:28789/#tendly-pair=A1",
    "http://box:1/#tendly-pair=A1 and more words",
    "AB12CD34EF56",
    "",
  ])
    assert.equal(splitInvite(text), null, text);
});

test("the code is asked for once what is typed has got as far as a host", () => {
  for (const text of ["192.", "box:28789", "http://box.", "https://a.b", "[fd7a:", "localhost:"])
    assert.equal(looksLikeAddress(text), true, text);
  for (const text of ["", " ", "h", "http", "http:", "http://", "https://box", "box", ".", ":1", "AB12CD34EF56"])
    assert.equal(looksLikeAddress(text), false, text);
});

test("a failed pairing points at the field to put right, in both languages", () => {
  const field = message => {
    const { field, title } = pairProblem(message);
    assert.ok(zhCN[title], `missing translation: ${title}`);
    return field;
  };
  assert.equal(
    field("192.168.0.5: That invite is not valid. It may have expired or been used; make a new one."),
    "code",
  );
  assert.equal(field("That is not an invite code"), "code");
  assert.equal(field("The link and the code are from different invites"), "code");
  assert.equal(field("box cannot be reached: nothing answered at its address."), "address");
  assert.equal(field("That is not a link to Tendly"), "address");
  assert.equal(field("That machine is paired already. Remove it first to pair again."), "address");
  assert.equal(field("That invite is from this machine. Use it on the other one."), "address");
  assert.equal(field("box: it answered 404 Not Found; is that Tendly, and up to date?"), "address");
  assert.equal(field("The two machines run different versions of Tendly. Update both, then pair again."), undefined);
});

test("a known reason for a failed pairing is said in the page's language, an unknown one as the server said it", () => {
  for (const message of [
    "192.168.0.5: That invite is not valid. It may have expired or been used; make a new one.",
    "That link has no invite code in it",
    "The link and the code are from different invites",
    "That is not an invite code",
    "That is not a link to Tendly",
    "Give the other machine's address or invite link",
    "That invite is from this machine. Use it on the other one.",
    "That is this machine.",
    "That machine is paired already. Remove it first to pair again.",
    "The other machine could not reach this one back. Turn on Remote access here first.",
    "That machine runs a different version of Tendly. Update both, then pair again.",
    "box: The two machines run different versions of Tendly. Update both, then pair again.",
    "That machine's answer was not readable",
    "box: It is not signed in to the same Tailscale account as this machine, so pairing takes an invite: make one in this machine's Settings → Machines.",
    "box no longer recognises this machine. Remove it here and pair again.",
    "box cannot be reached: it did not answer in time",
    "box.ts.net cannot be reached: its tailnet name is unknown to this machine. Start Tailscale here and sign in to the same tailnet, then try again.",
    "box cannot be reached: its name could not be found. Check the address, and that this machine can reach that network.",
    "box cannot be reached: nothing answered at its address. Check that Tendly is running there with Remote access on.",
    "box cannot be reached: nothing answered at its address. Check that Tendly is running there and reachable from this network.",
    "box: it answered 404 Not Found; is that Tendly, and up to date?",
    "box: something at its address answered 502, so Tendly is likely not running behind it. Start Tendly there.",
  ])
    assert.ok(zhCN[pairReason(message)], `not said in Chinese: ${message}`);
  assert.equal(pairReason("box: disk full"), "box: disk full");
});

test("every grant is named and explained, in both languages, from least to most", () => {
  assert.deepEqual([...GRANTS], ["view", "spawn", "control"]);
  for (const grant of GRANTS) {
    for (const text of [GRANT_LABELS[grant], GRANT_NOTES[grant]]) {
      assert.ok(text, grant);
      assert.ok(zhCN[text], `missing translation: ${text}`);
    }
  }
});

test("a machine on the tailnet pairs in one click only when it is the same account's", () => {
  const machine = {
    name: "box",
    url: "https://box.tail1.ts.net/",
    os: "linux",
    tendly: true,
    version: "0.1.106",
    pairs: true,
    paired: false,
    mine: true,
  };
  assert.equal(foundAction(machine), "pair");
  assert.equal(foundAction({ ...machine, mine: false }), "invite", "someone else's needs an invite");
  assert.equal(foundAction({ ...machine, pairs: false }), "update");
  assert.equal(foundAction({ ...machine, paired: true, pairs: false }), "paired", "paired wins over everything");
});

const session = (id, extra = {}) => ({
  id,
  title: `task ${id}`,
  provider: "claude_code",
  status: "stopped",
  workspace_id: "w1",
  branch: null,
  activity: "stopped",
  ...extra,
});

test("a session there is waiting, working, idle or stopped, whether it is a chat or a terminal", () => {
  assert.equal(remoteState(session("a", { activity: "waiting_for_approval", status: "running" })), "waiting");
  assert.equal(remoteState(session("a", { activity: "working", status: "running" })), "working");
  assert.equal(remoteState(session("a", { activity: "idle", status: "running" })), "idle");
  assert.equal(
    remoteState(session("a", { status: "running" })),
    "idle",
    "an older one does not say, so nothing is claimed",
  );
  assert.equal(
    remoteState(session("a", { provider: "terminal", status: "running" })),
    "open",
    "it says only that it runs",
  );
  assert.equal(remoteState(session("a", { provider: "terminal" })), "stopped");
  assert.equal(remoteState(session("a", { status: "waiting" })), "waiting");
  assert.equal(remoteState(session("a")), "stopped");
  assert.equal(remoteState(session("a", { status: "failed" })), "failed", "as for the sessions here");
  assert.equal(zhCN[REMOTE_STATE_LABELS.failed], "失败");
});

test("the sidebar shows what needs you first, a few at a time, and the search narrows it", () => {
  const machine = {
    id: "m",
    name: "box-there",
    granted: "control",
    online: true,
    workspaces: [
      { id: "w1", name: "shop" },
      { id: "w2", name: "docs" },
    ],
    sessions: [
      session("1"),
      session("2", { activity: "working", status: "running" }),
      session("3", { workspace_id: "w2" }),
      session("4", { activity: "waiting_for_approval", status: "running" }),
      session("5", { temporary: true, status: "running" }),
    ],
  };
  const all = sidebarMachine(machine);
  assert.deepEqual(
    all.rows.map(row => row.id),
    ["4", "2", "1", "3"],
    "waiting, working, then newest first; no temporary",
  );
  assert.deepEqual([all.waiting, all.working, all.more, all.hidden], [1, 1, 0, false]);
  assert.equal(all.rows[3].workspace, "docs");
  assert.deepEqual(
    sidebarMachine(machine, "", 2).rows.map(row => row.id),
    ["4", "2"],
  );
  assert.equal(sidebarMachine(machine, "", 2).more, 2);
  assert.deepEqual(
    sidebarMachine(machine, "DOCS").rows.map(row => row.id),
    ["3"],
    "by workspace, ignoring case",
  );
  assert.deepEqual(
    sidebarMachine(machine, "task 1").rows.map(row => row.id),
    ["1"],
  );
  assert.equal(sidebarMachine(machine, "box").rows.length, 4, "the machine's own name shows it all");
  assert.equal(sidebarMachine(machine, "nothing").hidden, true);
});

test("a machine is shown at the address it is reached at, and what that is", () => {
  const said = (url, via) => {
    const at = reachedAt({ url, via });
    return at && zhCN[at.key].replace("{host}", at.host);
  };
  assert.equal(said("http://192.168.0.5:28789/", "lan"), "内网 192.168.0.5");
  assert.equal(said("https://box.tail1.ts.net/", "tailnet"), "Tailscale box.tail1.ts.net");
  assert.equal(said("https://tendly.example.com/", "other"), "tendly.example.com");
  // Not answering, or from an older server: the address alone.
  assert.equal(said("http://192.168.0.5:28789/"), "192.168.0.5:28789");
  assert.equal(said(null), null);
});

test("an invite shows every link it came with, and says why there is no LAN one", () => {
  const at = (kind, url) => ({ kind, url, link: `${url}#tendly-pair=AB12CD34EF56` });
  const lan = at("lan", "http://192.168.0.5:28789/"),
    tailnet = at("tailnet", "https://mac.tail1.ts.net/"),
    set = at("public", "https://tendly.example.com/");
  const invite = (links, loopback_only) => ({
    ...links[0],
    code: "AB12CD34EF56",
    expires_in: 600,
    links,
    loopback_only,
  });
  assert.deepEqual(inviteLinks(invite([lan, tailnet], false)), [lan, tailnet]);
  assert.equal(lacksLan(invite([tailnet], true)), true);
  assert.equal(lacksLan(invite([tailnet], false)), false, "it listens, on no LAN: that is not the reason");
  assert.equal(lacksLan(invite([lan, tailnet], false)), false);
  assert.equal(lacksLan(invite([set, tailnet], true)), false, "one was set on purpose");
  // An older server.
  const { url, link } = lan;
  const older = { url, link, code: "AB12CD34EF56", expires_in: 600 };
  assert.deepEqual(inviteLinks(older), [{ url, link }]);
  assert.equal(lacksLan(older), false);
  for (const label of Object.values(INVITE_LINK_LABELS)) assert.ok(zhCN[label], label);
});

test("why a machine is reached over Tailscale is said only when it is known", () => {
  const said = peer => routeNotes(peer).map(note => zhCN[note]);
  assert.deepEqual(said({ loopback_only: true, back_by_tailnet: false }), ["它只监听本机，内网连不到。"]);
  assert.deepEqual(said({ back_by_tailnet: true }), [
    "这台电脑没有监听内网，对方会经 Tailscale 或这台电脑建立的连接使用它。",
  ]);
  assert.deepEqual(said({}), []);
});

test("an address that did not do is named with why, whether the machine is reached another way or not", () => {
  const unused = [{ url: "http://192.168.0.5:28789/", via: "lan", problem: "it did not answer in time" }];
  const [other] = unusedAddresses({ online: true, unused });
  assert.deepEqual(other, {
    key: "{address} is not used: {why}",
    at: { key: "LAN {host}", host: "192.168.0.5" },
    problem: "it did not answer in time",
  });
  const [tried] = unusedAddresses({ online: false, unused });
  assert.equal(tried.key, "Also tried {address}: {why}");
  const [same] = unusedAddresses({
    online: false,
    unused,
    problem: "box cannot be reached: it did not answer in time",
  });
  assert.equal(same.key, "Also tried {address}: the same", "one reason for both is said once");
  for (const { key } of [other, tried, same]) assert.ok(zhCN[key], key);
  assert.deepEqual(unusedAddresses({ online: true }), [], "an older server says nothing of it");
});

test("a machine that did not prove itself has that said once, not again for its tickets", () => {
  const problem = "box cannot be reached: what answers at its address does not hold this pairing";
  const line = ticketsLine(
    { online: false, problem, tickets_problem: "box could not be verified: what answers" },
    t => t,
  );
  assert.deepEqual(line, { ok: false, text: "Takes no tickets now: it is out of reach" });
});

test("a machine that waits to be allowed or updated is not shown as away", () => {
  assert.equal(peerState({ online: true, link: "confirm" }), "online");
  assert.equal(peerState({ online: false, link: "waiting" }), "one-way");
  assert.equal(peerState({ online: null, link: "old" }), "one-way");
  assert.equal(peerState({ online: false, link: null }), "offline");
  // An older server says nothing of it.
  assert.equal(peerState({ online: false }), "offline");
  assert.equal(peerState({ online: null }), "one-way");
});

test("its window is offered only where a browser has an address to go to", () => {
  assert.equal(opensWindow({ url: null }), false);
  assert.equal(opensWindow({ url: null, tailnet_url: "https://mac.tail1.ts.net/" }), true);
  assert.equal(opensWindow({ url: "http://192.168.0.5:28789/" }), true);
});
