import { afterEach, test } from "node:test";
import assert from "node:assert/strict";
import { explainError } from "./explain-error.ts";
import { ApiConnectionError, ApiError, refusal } from "./api.ts";
import { serverText } from "./server-text.ts";
import { translate, useI18n } from "../i18n/index.ts";

afterEach(() => useI18n().setLocale("zh-CN"));
const say = (cause, options) => explainError("保存 a.txt", cause, options).text;

test("a known cause says what to do next, and the original words are kept as they came", () => {
  for (const [cause, next] of [
    [new ApiError("Authentication required", 401), /登录已失效/],
    [new ApiError("Permission denied (os error 13)", 403), /检查文件或文件夹的权限/],
    [new ApiError("symlink writes are not allowed", 403), /不允许这样做，具体原因见原文/],
    [new ApiError("No space left on device (os error 28)", 500), /磁盘满了/],
    [
      new ApiError("fatal: could not resolve\nssh: connect to host box port 22: Operation timed out", 400),
      /连不上远程仓库/,
    ],
    [
      new ApiError("fatal: unable to access 'https://x.invalid/': Could not resolve host: x.invalid", 400),
      /连不上远程仓库/,
    ],
    [new ApiError("git@box: Permission denied (publickey).", 400), /远程仓库拒绝了访问/],
    [new ApiError('The tailnet could not be read: Tailscale is "Stopped".', 409), /Tailscale 还没连上/],
  ]) {
    const { text, original } = explainError("保存 a.txt", cause);
    assert.match(text, /^没能保存 a\.txt。/, original);
    assert.match(text, next, original);
    assert.equal(original, cause.message);
  }
});

test("an unknown cause is not guessed at", () => {
  for (const cause of [
    new ApiError("database is locked", 500),
    new ApiError("The tailnet could not be read: stopped", 409),
    new ApiError("remote: error: no space left on device\n ! [remote rejected] main -> main", 400),
    "odd",
  ])
    assert.equal(say(cause), "没能保存 a.txt。");
});

test("a write nobody answered is not said to have failed; a read is", () => {
  const late = new DOMException("The operation timed out.", "TimeoutError");
  for (const cause of [new ApiConnectionError("PUT"), late, new ApiError("Git command timed out", 504)])
    assert.match(say(cause), /^没能确认是否成功：保存 a\.txt。.*先看看现在的状态/);
  assert.match(say(new ApiConnectionError("GET")), /^没能保存 a\.txt。连不上 Tendly/);
  assert.match(say(late, { reads: true }), /^没能保存 a\.txt。等了很久没有回应/);
});

test("English reads as sentences", () => {
  useI18n().setLocale("en");
  assert.equal(explainError("save a.txt", new ApiError("odd", 500)).text, "Could not save a.txt.");
  assert.match(
    explainError("save a.txt", new ApiError("disk full", 500)).text,
    /^Could not save a\.txt\. The disk is full/,
  );
});

test("the native process limit is said in the page's language wherever it comes up", () => {
  const source = "At most 32 native chat processes can run at once (32 running: 7 idle, 25 working)";
  const said = /已有 32 个客户端进程在运行（其中 7 个空闲），上限是 32 个/;
  assert.match(refusal(source), said);
  assert.match(
    serverText(source, (key, values) => translate(key, "zh-CN", values)),
    said,
  );
  assert.match(refusal("At most 8 native chat processes can run at once (8 running: 8 working)"), /其中 0 个空闲/);
  assert.equal(refusal(`${source} and more`), `${source} and more`);
});
