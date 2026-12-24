import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { fileURLToPath } from "node:url";
import { createServer } from "vite";
import vue from "@vitejs/plugin-vue";
import { createSSRApp } from "vue";
import { renderToString } from "vue/server-renderer";
import { menuEntries } from "./row-menu.ts";

let server, Actions;
before(async () => {
  server = await createServer({
    configFile: false,
    root: fileURLToPath(new URL("../../", import.meta.url)),
    plugins: [vue()],
    server: { middlewareMode: true, hmr: false, ws: false },
    appType: "custom",
    optimizeDeps: { noDiscovery: true },
  });
  Actions = (await server.ssrLoadModule("/src/features/TicketRowActions.vue")).default;
  (await server.ssrLoadModule("/src/i18n/index.ts")).useI18n().setLocale("en");
});
after(async () => {
  await server?.close();
});

const open = { id: "open", label: "Open session" };
const answer = { id: "answer", label: "Answer" };
const restart = { id: "restart", label: "Restart" };
const cancel = { id: "cancel", label: "Cancel ticket", danger: true };
const render = props => renderToString(createSSRApp(Actions, { ticketKey: "A", ...props }));

test("a list row keeps no big button: opening its session joins the menu", async () => {
  const html = await render({ quiet: true, actions: { primary: open, menu: [cancel] } });
  assert.doesNotMatch(html, /tr-main|tr-pill/);
  assert.match(html, /class="tr-end quiet"/);
  assert.match(html, /aria-haspopup="menu"/);
});

test("what the person must do stays out as a small pill that says what follows", async () => {
  const html = await render({
    quiet: true,
    hint: "answering resumes it",
    actions: { primary: answer, menu: [open, cancel] },
  });
  assert.match(html, /class="tr-pill answer"[^>]*data-action="answer"[^>]*title="answering resumes it"/);
  assert.doesNotMatch(html, /tr-main/);
});

test("a worker-exited ticket keeps a one-click restart pill on quiet rows too", async () => {
  const html = await render({
    quiet: true,
    hint: "Restart a worker in the same worktree",
    actions: { primary: restart, menu: [open, cancel] },
  });
  assert.match(html, /class="tr-pill restart"[^>]*data-action="restart"/);
  assert.match(html, />Restart</);
  assert.doesNotMatch(html, /tr-main/);
});

test("elsewhere the main action is still a button", async () => {
  const html = await render({ actions: { primary: open, menu: [cancel] } });
  assert.match(html, /tr-main[^"]*" data-action="open"/);
});

test("an approval the row cannot decide inline is a pill that opens the session, not also a menu item", async () => {
  const html = await render({ quiet: true, approval: true, actions: { menu: [open, cancel] } });
  assert.match(html, /class="tr-pill approval"[^>]*data-action="open"/);
  assert.match(html, /Approve…/);
  const plain = await render({ quiet: true, actions: { menu: [open, cancel] } });
  assert.doesNotMatch(plain, /tr-pill/);
});

test("a delivered ticket with an open review shows an inline End review pill on quiet rows", async () => {
  const endReview = { id: "end_review", label: "End review" };
  const html = await render({
    quiet: true,
    hint: "Stop the review still going on after delivery",
    actions: { primary: endReview, menu: [open] },
  });
  assert.match(html, /class="tr-pill end_review"[^>]*data-action="end_review"/);
  assert.match(html, />End review</);
  assert.doesNotMatch(html, /tr-main/);
});

test("a row's menu opens it first, then copies, then changes, and stops it last, in words that never move", async () => {
  const menuOf = async props => {
    let state;
    const component = {
      ...Actions,
      setup(own, context) {
        state = Actions.setup(own, context);
        return state;
      },
    };
    await renderToString(createSSRApp(component, { ticketKey: "A", ...props }));
    return menuEntries(state.menuItems());
  };
  const swap = { id: "swap", label: "Switch endpoint" };
  const ticket = await menuOf({
    title: "Fix it",
    quiet: true,
    actions: { primary: answer, menu: [cancel, swap, open] },
  });
  assert.deepEqual(
    ticket.map(entry => entry.id ?? entry),
    ["details", "answer", "open", "copy-key", "copy-title", "swap", "-", "cancel"],
    "what is on a pill is in the menu as well",
  );
  assert.equal(ticket[3].copy, "A");
  assert.ok(ticket.at(-1).danger);
  const requirement = await menuOf({ title: "Ship it", requirement: true, actions: { menu: [cancel] } });
  assert.deepEqual(
    requirement.map(entry => entry.label ?? entry),
    ["Open requirement", "Copy title", "-", "Cancel ticket"],
  );
});
