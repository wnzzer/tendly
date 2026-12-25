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

test("a push the remote did not take says why, and offers to pull only when that puts it right", () => {
  const push = line => new ApiError(`To https://x.invalid/a.git\n${line}\nerror: failed to push some refs`, 409);
  for (const line of [
    "!\trefs/heads/main:refs/heads/main\t[rejected] (fetch first)",
    "!\trefs/heads/main:refs/heads/main\t[rejected] (non-fast-forward)",
    " ! [rejected]        main -> main (fetch first)",
  ]) {
    const { text, remedy, original } = explainError("推送到 origin/main", push(line));
    assert.equal(text, "没能推送到 origin/main。远程有新的提交，先拉取再推送。");
    assert.equal(remedy, "pull");
    assert.match(original, /rejected/);
  }
  for (const [line, next] of [
    ["!\ta:a\t[remote rejected] (protected branch hook declined)", /受保护/],
    [
      "remote: GitLab: You are not allowed to push code to protected branches on this project.\n!\ta:a\t[remote rejected] (pre-receive hook declined)",
      /受保护/,
    ],
    [
      "ERROR: Permission to a/b.git denied to someone.\nfatal: Could not read from remote repository.",
      /没有这个仓库的写权限/,
    ],
    [
      "remote: You are not allowed to push code to this project.\nfatal: unable to access 'https://x.invalid/': The requested URL returned error: 403",
      /没有这个仓库的写权限/,
    ],
  ]) {
    const { text, remedy } = explainError("推送", push(line));
    assert.match(text, next);
    assert.equal(remedy, undefined, line);
  }
  // A rule of the remote's own, a lease that is out of date, a tag that is there: not told apart, so not guessed at.
  for (const line of [
    "remote: error: denying non-fast-forward refs/heads/main\n!\ta:a\t[remote rejected] (non-fast-forward)",
    "!\ta:a\t[remote rejected] (pre-receive hook declined)",
    "!\ta:a\t[rejected] (stale info)",
    "!\tv1:v1\t[rejected] (already exists)",
  ]) {
    const { text, remedy } = explainError("推送", push(line));
    assert.equal(text, "没能推送。", line);
    assert.equal(remedy, undefined);
  }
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
