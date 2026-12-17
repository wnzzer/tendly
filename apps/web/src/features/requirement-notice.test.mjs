import { test } from "node:test";
import assert from "node:assert/strict";
import { effectScope, nextTick, ref, shallowRef } from "vue";
import { useRequirementNotice } from "./requirement-notice.ts";
import { orchestratorPane, paneString, withoutRequirementNotice } from "./pane-context.ts";
import { findNode, updatePane } from "../layout/layout-engine.ts";

/**
 * The saved layout and the super agent's pane over it, wired the way App.vue,
 * WorkspacePane.vue and OrchestratorPane.vue wire them: the pane reads its
 * parameters, shows the requirement, and asks for the parameters to go.
 */
function harness() {
  const layout = shallowRef(orchestratorPane("brain"));
  const pane = () => findNode(layout.value, "orchestrator");
  const shown = [];
  /** The mounted pane's own state: the page asked for, and whether its list has come. */
  const detail = ref();
  const listed = ref(false);
  /** A notice: App.vue's openOrchestrator -> Canvas.openPane. */
  const notice = (requirement, ticket) =>
    (layout.value = updatePane(layout.value, orchestratorPane("brain", requirement, ticket)));
  /** The pane mounted (again): switching back to it, a reload. Its list loads later unless `loaded`. */
  const mount = ({ loaded = true } = {}) => {
    detail.value = undefined;
    listed.value = loaded;
    const scope = effectScope();
    scope.run(() =>
      useRequirementNotice(
        () => ({
          brain: paneString(pane(), "brain_session_id"),
          requirement: paneString(pane(), "requirement_id"),
          ticket: paneString(pane(), "ticket_id"),
        }),
        {
          show: (id, ticket) => {
            detail.value = id;
            shown.push([id, ticket]);
          },
          brainChanged: () => (detail.value = undefined),
          taken: () => {
            const next = withoutRequirementNotice(pane());
            if (next) layout.value = updatePane(layout.value, next);
          },
          rendered: () => (listed.value ? detail.value : undefined),
          asked: () => detail.value,
        },
      ),
    );
    return () => scope.stop();
  };
  return {
    layout,
    pane,
    shown,
    notice,
    mount,
    load: () => (listed.value = true),
    detail: () => detail.value,
    close: () => (detail.value = undefined),
  };
}

test("a notice opens its requirement once: closed, then mounted again, the pane does not reopen it", async () => {
  const h = harness();
  h.notice("req-1", "ticket-1");
  let unmount = h.mount();
  await nextTick();
  assert.deepEqual(h.shown, [["req-1", "ticket-1"]]);
  assert.equal(h.detail(), "req-1");
  assert.equal(paneString(h.pane(), "requirement_id"), undefined, "the saved pane no longer asks for it");
  assert.equal(paneString(h.pane(), "ticket_id"), undefined);
  assert.equal(paneString(h.pane(), "brain_session_id"), "brain", "the brain stays");

  h.close();
  unmount();
  unmount = h.mount();
  await nextTick();
  assert.equal(h.detail(), undefined, "switching back does not pop the old requirement");
  assert.equal(h.shown.length, 1);
  unmount();
});

test("a later notice opens again, even twice in a row for the same requirement", async () => {
  const h = harness();
  const unmount = h.mount();
  await nextTick();
  assert.equal(h.shown.length, 0);

  h.notice("req-1", "ticket-1");
  await nextTick();
  assert.deepEqual(h.shown, [["req-1", "ticket-1"]]);
  h.close();

  h.notice("req-1", "ticket-1");
  await nextTick();
  assert.deepEqual(h.shown.at(-1), ["req-1", "ticket-1"]);
  assert.equal(h.shown.length, 2);
  assert.equal(h.detail(), "req-1");
  assert.equal(paneString(h.pane(), "requirement_id"), undefined);
  unmount();
});

test("taking the notice keeps the page open; only another brain closes it", async () => {
  const h = harness();
  const unmount = h.mount();
  h.notice("req-1");
  await nextTick();
  await nextTick();
  assert.equal(h.detail(), "req-1", "dropping the parameters does not close what they opened");
  h.layout.value = updatePane(h.layout.value, orchestratorPane("other"));
  await nextTick();
  assert.equal(h.detail(), undefined);
  unmount();
});

test("a pane remounted before the requirement's page appeared still opens it, and only then lets it go", async () => {
  const h = harness();
  h.notice("req-1", "ticket-1");
  let unmount = h.mount({ loaded: false });
  await nextTick();
  assert.equal(h.detail(), "req-1");
  assert.equal(paneString(h.pane(), "requirement_id"), "req-1", "kept while the list is still loading");

  // The split folds into a tab group on a resize: the pane unmounts before its list came.
  unmount();
  unmount = h.mount({ loaded: false });
  await nextTick();
  assert.equal(h.detail(), "req-1", "the new pane still opens it");
  assert.equal(paneString(h.pane(), "ticket_id"), "ticket-1");

  h.load();
  await nextTick();
  assert.equal(paneString(h.pane(), "requirement_id"), undefined, "on screen now: the notice is taken");
  assert.equal(paneString(h.pane(), "ticket_id"), undefined);

  h.close();
  unmount();
  unmount = h.mount();
  await nextTick();
  assert.equal(h.detail(), undefined);
  unmount();
});

test("closing the page before it loaded also takes the notice", async () => {
  const h = harness();
  h.notice("req-1");
  const unmount = h.mount({ loaded: false });
  await nextTick();
  h.close();
  await nextTick();
  assert.equal(paneString(h.pane(), "requirement_id"), undefined);
  unmount();
});

test("only a pane that carries a notice changes", () => {
  assert.equal(withoutRequirementNotice(orchestratorPane("brain")), undefined);
  assert.deepEqual(withoutRequirementNotice(orchestratorPane("brain", "r", "t")).metadata, {
    brain_session_id: "brain",
  });
});

test("the super agent's pane, its WorkspacePane and App.vue are wired to drop the notice", async () => {
  const { sourceText } = await import("../source-text.mjs");
  const pane = sourceText(new URL("./OrchestratorPane.vue", import.meta.url));
  const host = sourceText(new URL("./WorkspacePane.vue", import.meta.url));
  const app = sourceText(new URL("../App.vue", import.meta.url));
  assert.match(pane, /useRequirementNotice\(/);
  assert.doesNotMatch(pane, /ref<string \| undefined>\(props\.requirementId\)/, "no page opened from a stale prop");
  assert.match(pane, /emit\("requirementTaken"\)/);
  assert.match(pane, /rendered: \(\) => selected\.value\?\.requirement\.id/, "taken once the page is on screen");
  assert.match(host, /@requirement-taken="emit\('requirementTaken', pane\)"/);
  assert.match(app, /@requirement-taken="requirementTaken"/);
  assert.match(app, /withoutRequirementNotice\(pane\)/);
});
