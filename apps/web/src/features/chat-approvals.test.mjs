import { test } from "node:test";
import assert from "node:assert/strict";
import {
  approvalBody,
  approvalChoices,
  approvalCommand,
  approvalRecord,
  approvalTarget,
  approvalTitle,
  APPROVAL_TITLES,
  DECISION_LABEL,
  permissionTarget,
} from "./chat-approvals.ts";
import { translate } from "../i18n/index.ts";
import { pastedFileName } from "./attachment-state.ts";
import { statusLabel } from "./chat-format.ts";

test("a request offers only the choices the pane can give, in the client order", () => {
  assert.deepEqual(approvalChoices({ choices: ["decline", "accept", "amend", "accept_session"] }), [
    "decline",
    "accept",
    "accept_session",
  ]);
  assert.deepEqual(approvalChoices({ choices: [] }), []);
  assert.equal(DECISION_LABEL.cancel, "Cancel turn");
});

test("a request's JSON splits into the reason and the rest, and other text stays as it is", () => {
  assert.deepEqual(approvalBody('{"reason":"Run the tests","command":"pnpm test","cwd":null}'), {
    reason: "Run the tests",
    detail: '{\n  "command": "pnpm test"\n}',
  });
  assert.deepEqual(approvalBody('{"reason":"  ","command":"ls"}'), {
    reason: undefined,
    detail: '{\n  "command": "ls"\n}',
  });
  assert.deepEqual(approvalBody('{"reason":"Only this"}'), { reason: "Only this", detail: undefined });
  for (const text of ["Run ls?", "[1,2]", "null", ""]) assert.equal(approvalBody(text), undefined, text);
});

test("a request's title says what allowing it does; a client's own words and unknown tools stay", () => {
  assert.equal(approvalTitle("Allow Bash?"), "Allow this command to run?");
  assert.equal(approvalTitle("Approve native command"), "Allow this command to run?");
  assert.equal(approvalTitle("Allow Edit?"), "Allow changes to this file?");
  assert.equal(translate(approvalTitle("Allow Bash?"), "zh-CN"), "允许执行这条命令？");
  for (const own of ["Allow Bash to remove output?", "Allow Deploy?", "Allow mcp__docs__write?", "Allow toString?", ""])
    assert.equal(approvalTitle(own), own);
  for (const title of APPROVAL_TITLES) assert.notEqual(translate(title, "zh-CN"), title, title);
});

/** As `approval_scope` in the server cuts it. */
const cut = command => (command.length > 600 ? `${command.slice(0, 599).toWellFormed()}…` : command);
const long = `echo ${"a".repeat(620)} && rm -rf ~/projects`;

test("a long command is read whole from the client's own request, its end included", () => {
  assert.doesNotMatch(cut(long), /rm -rf/);
  for (const [client, text] of Object.entries({
    claude: { input: { command: long, description: "x" } },
    codex: { command: long, cwd: "/repo" },
    antigravity: { tool: "Run", input: { CommandLine: long } },
  })) {
    const request = { text: JSON.stringify(text), scope: { access: "execute", command: cut(long) } };
    assert.deepEqual(approvalCommand(request), { text: long, clipped: false }, client);
    assert.equal(approvalTarget(request), long, client);
    assert.equal(permissionTarget(request), long, client);
  }
  const words = ["bash", "-lc", long];
  const joined = { text: JSON.stringify({ command: words }), scope: { command: cut(words.join(" ")) } };
  assert.deepEqual(approvalCommand(joined), { text: words.join(" "), clipped: false });
  const emoji = `echo ${"a".repeat(593)}🦊 && rm -rf x`;
  assert.equal(
    approvalCommand({ text: JSON.stringify({ command: emoji }), scope: { command: cut(emoji) } }).text,
    emoji,
  );
});

test("a long command the request does not hold whole is said to be cut", () => {
  const scope = { access: "execute", command: cut(long) };
  for (const text of [
    "Run it?",
    JSON.stringify({ input: { command: long } }).slice(0, 500),
    "{}",
    '{"command":"other"}',
  ])
    assert.deepEqual(approvalCommand({ text, scope }), { text: scope.command, clipped: true }, text);
  assert.deepEqual(approvalCommand({ text: "{}", scope: { command: "echo …" } }), { text: "echo …", clipped: true });
  // One that ends in "…" itself is whole when the request says the same.
  const own = { text: '{"input":{"command":"echo …"}}', scope: { command: "echo …" } };
  assert.deepEqual(approvalCommand(own), { text: "echo …", clipped: false });
  assert.deepEqual(approvalCommand({ text: "{}" }), { text: "", clipped: false });
});

test("a command cut before its key was hidden is shorter than the cut, and still read whole or said to be cut", () => {
  const key = "fake-key-0123456789-0123456789-0123456789";
  const hide = text => text.replaceAll(key, "[redacted]");
  const command = `KEY=${key} ${long}`;
  const scope = { access: "execute", command: hide(cut(command)) };
  assert.ok(scope.command.length < 600 && !scope.command.includes("rm -rf"));
  const request = { text: hide(JSON.stringify({ input: { command } })), scope };
  assert.deepEqual(approvalCommand(request), { text: hide(command), clipped: false });
  assert.equal(permissionTarget(request), hide(command));
  assert.deepEqual(approvalCommand({ text: "{}", scope }), { text: scope.command, clipped: true });
});

test("a request names its command, file or address, and nothing when it does not say", () => {
  assert.equal(approvalTarget({ text: "{}", scope: { command: "rm -rf dist" } }), "rm -rf dist");
  assert.equal(approvalTarget({ text: '{"input":{"file_path":"src/a.ts","content":"x"}}' }), "src/a.ts");
  assert.equal(approvalTarget({ text: '{"input":{"url":"https://example.invalid"}}' }), "https://example.invalid");
  assert.equal(approvalTarget({ text: '{"server":"docs","message":"Run search?"}' }), "Run search?");
  for (const text of ['{"permissions":{"network":true}}', "Delete it?", "null", "[1]", ""])
    assert.equal(approvalTarget({ text }), "", text);
});

test("the conversation's record of a request keeps what it was about, and never says it was allowed", () => {
  const item = { title: "Allow Bash?", text: "{}", scope: { access: "execute", command: "rm -rf dist\n  .cache" } };
  assert.deepEqual(approvalRecord({ ...item, resolved: false }), {
    label: "Allow this command to run?",
    target: "rm -rf dist .cache",
  });
  assert.deepEqual(approvalRecord({ ...item, resolved: true }), {
    label: "Run a command",
    target: "rm -rf dist .cache",
  });
  assert.deepEqual(approvalRecord({ title: "Allow Deploy?", text: "{}", resolved: true }), {
    label: "Allow Deploy?",
    target: "",
  });
});

test("a pasted screenshot is named by when it was pasted; a named file keeps its name", () => {
  const now = new Date("2026-10-15T08:09:10.123Z");
  assert.equal(pastedFileName("image.png", "image/png", now), "pasted-2026-10-15T08-09-10.png");
  assert.equal(pastedFileName("", "image/svg+xml", now), "pasted-2026-10-15T08-09-10.svgxml");
  assert.equal(pastedFileName("", "", now), "pasted-2026-10-15T08-09-10.bin");
  assert.equal(pastedFileName("notes.txt", "text/plain", now), "notes.txt");
});

test("the status line shows the most pressing state", () => {
  const idle = {
    preview: false,
    booting: false,
    loading: false,
    awaitingApproval: false,
    working: false,
    disconnected: false,
    structured: true,
  };
  assert.equal(statusLabel(idle), "Ready for your next idea");
  assert.equal(statusLabel({ ...idle, structured: false }), "Native client session");
  assert.equal(statusLabel({ ...idle, disconnected: true, structured: false }), "View disconnected");
  assert.equal(statusLabel({ ...idle, working: true, disconnected: true }), "Agent is working");
  assert.equal(statusLabel({ ...idle, awaitingApproval: true, working: true }), "Waiting for your approval");
  assert.equal(statusLabel({ ...idle, loading: true, awaitingApproval: true }), "Loading conversation…");
  assert.equal(statusLabel({ ...idle, booting: true, loading: true }), "Starting {provider}…");
  assert.equal(statusLabel({ ...idle, preview: true, booting: true }), "Read-only UI preview");
});
