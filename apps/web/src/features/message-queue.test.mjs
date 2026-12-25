import test from "node:test";
import assert from "node:assert/strict";
import { messageQueue, queuedContent } from "./message-queue.ts";

test("queued messages go out in order and each session keeps its own", () => {
  messageQueue.push("a", { id: "1", text: "first" });
  messageQueue.push("a", { id: "2", text: "second" });
  messageQueue.push("b", { id: "3", text: "elsewhere" });
  assert.equal(messageQueue.remove("a", "2").text, "second");
  assert.equal(messageQueue.shift("a").text, "first");
  assert.equal(messageQueue.shift("a"), undefined);
  assert.equal(messageQueue.get("b").length, 1);
});

test("a message waiting mid-turn keeps its attachments, and may be only attachments", () => {
  const file = { path: ".tendly-files/shot.png", name: "shot.png", bytes: 10 };
  assert.equal(queuedContent({ id: "a", text: " look at this " }), "look at this");
  assert.equal(
    queuedContent({ id: "b", text: "look", attachments: [file] }),
    "Attached file in this workspace:\n- .tendly-files/shot.png\n\nlook",
  );
  assert.equal(
    queuedContent({ id: "c", text: "", attachments: [file] }),
    "Attached file in this workspace:\n- .tendly-files/shot.png",
  );
});

test("a message put back holds the queue for the reason given, under the id it had", () => {
  messageQueue.push("held", { id: "2", text: "second" });
  messageQueue.putBack("held", { id: "1", text: "first" }, { why: "refused", reason: "Too long" });
  assert.deepEqual(
    messageQueue.get("held").map(({ id, held }) => [id, held?.why]),
    [
      ["1", "refused"],
      ["2", undefined],
    ],
  );
  // Neither the end of a turn nor going on after a reload settles a refusal.
  messageQueue.turnEnded("held");
  messageQueue.resume("held");
  assert.equal(messageQueue.get("held")[0].held.reason, "Too long");
});

test("a message told of a running turn goes once that has ended", () => {
  messageQueue.putBack("busy", { id: "1", text: "first", retried: true }, { why: "busy" });
  messageQueue.resume("busy");
  assert.equal(messageQueue.get("busy")[0].held.why, "busy");
  messageQueue.turnEnded("busy");
  assert.equal(messageQueue.get("busy")[0].held, undefined);
  assert.equal(messageQueue.get("busy")[0].retried, undefined);
});

test("a queued message that the conversation has is not queued any more", () => {
  for (const id of ["1", "2", "3"]) messageQueue.push("arrived", { id, text: id });
  messageQueue.arrived("arrived", new Set(["1", "3", "elsewhere"]));
  assert.deepEqual(
    messageQueue.get("arrived").map(item => item.id),
    ["2"],
  );
});
