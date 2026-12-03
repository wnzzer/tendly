import { test } from "node:test";
import assert from "node:assert/strict";
import { suggestionKey } from "./chat-keyboard.ts";
import { markupOf, styleOf } from "../source-text.mjs";

test("the composer marks focus with a firmer neutral edge, not an accent ring, and keeps compact typography", async () => {
  const source = styleOf(new URL("./ChatSessionPane.vue", import.meta.url));
  assert.match(source, /\.chat-composer:focus-within\{border-color:var\(--line-strong\)\}/);
  assert.match(source, /\.chat-composer>textarea:focus-visible\{outline:0/);
  assert.match(source, /\.chat-message :deep\(\.chat-markdown\)\{font-size:var\(--text-md\);line-height:1\.7\}/);
});

test("the composer uses compact desktop controls and restores touch targets on mobile", async () => {
  // Compacted: one rule per line, so a block ends at a line that starts with "}".
  const source = styleOf(new URL("./ChatSessionPane.vue", import.meta.url));
  // The composer is centred under the thread (max-width 48rem); a narrow pane
  // gives it the pane's width less a small gutter.
  assert.match(
    source,
    /\.chat-composer\{width:calc\(100% - 24px\);margin:0 auto 8px;padding:8px 9px max\(5px,env\(safe-area-inset-bottom\)\);border-radius:var\(--radius-md\)\}/,
  );
  // Endpoint and thinking depth are one shared chip control now, not a native
  // select, so their density contract lives with that primitive.
  const chip = styleOf(new URL("./ChipMenu.vue", import.meta.url));
  assert.match(chip, /\.chip-menu>summary\{[^}]*min-height:28px;[^}]*border-radius:var\(--radius-sm\)/);
  assert.match(chip, /@media\(pointer:coarse\)\{\.chip-menu>summary\{min-height:44px/);
  assert.match(
    source,
    /\.chat-send\{width:30px;height:30px;min-width:30px;min-height:0;border-radius:var\(--radius-md\)/,
  );
  assert.match(
    source,
    /\.chat-composer \.chat-attach\{width:30px;height:30px;min-width:30px;min-height:0;border-radius:var\(--radius-md\)\}/,
  );
  // Touch targets follow the pointing device, not the pane width: a narrow pane
  // on a desktop is still a mouse, and a phone needs 44px at any width.
  // Touch sizing lives in one coarse-pointer block, so a second one would
  // split the contract this asserts.
  const blocks = [...source.matchAll(/@media\(pointer:coarse\)\{/g)];
  assert.equal(blocks.length, 1, "touch sizing stays in a single block");
  const coarse = /@media\(pointer:coarse\)\{[\s\S]*?\n\}/.exec(source)[0];
  for (const control of [".chat-composer .chat-send", ".chat-composer .chat-attach"]) {
    assert.ok(coarse.includes(`${control}{width:44px;height:44px;min-width:44px;min-height:44px`), control);
  }
  assert.match(coarse, /\.chat-attachments button\{width:44px;height:44px\}/);
  // The 16px input font belongs to the touch rule; it exists to stop iOS
  // zooming on focus, not because a pane is narrow. Only a real text field can
  // trigger that zoom, so the chip summaries are deliberately not included.
  assert.match(coarse, /\.chat-composer>textarea\{font-size:var\(--input-text\)\}/);
  const width = /@container\(max-width:480px\)\{[\s\S]*?\n\}/.exec(source)[0];
  assert.equal(/min-height:44px|width:44px/.test(width), false, width);
});

test("the working indicator actually animates rather than showing three still dots", async () => {
  const markup = markupOf(new URL("./ChatSessionPane.vue", import.meta.url));
  const source = styleOf(new URL("./ChatSessionPane.vue", import.meta.url));
  // "Agent is working" was a static row for long enough to look frozen. The
  // moving mark is the client's own, so it also says which agent is thinking,
  // and moves the way its shape suits (clients.ts): a lopsided one turning
  // only tumbles, so it hops instead.
  assert.match(markup, /class="chat-working-mark"\s+:data-motion="workingMotion"\s+:provider="session\.provider"/);
  assert.match(source, /\.chat-working-mark\{animation:chat-spin/);
  assert.match(source, /\.chat-working-mark\[data-motion="hop"\]\{animation:chat-mark-hop var\(--beat,/);
  // Eased, not a constant sweep: a linear spin reads as a loading GIF, so the
  // mark surges and settles twice per turn instead.
  const spin = /@keyframes chat-spin\{[\s\S]*?\n\}/.exec(source)[0];
  assert.ok(spin.split("transform:rotate").length - 1 >= 4, spin);
  assert.doesNotMatch(source, /animation:chat-spin [^;]*linear/);
  // The words move with the mark: a wave of letters lifting in the client's
  // colour, on the mark's beat, rather than a grey sweep on a clock of its own.
  assert.match(
    markup,
    /class="chat-working"\s+:data-motion="workingMotion"\s+:style="clientTone\(session\.provider\)"/,
  );
  assert.match(markup, /class="chat-working-letter"\s+aria-hidden="true"/);
  assert.match(source, /\.chat-working-letter\{[^}]*animation:chat-wave var\(--beat\)/);
  assert.match(/@keyframes chat-wave\{[\s\S]*?\n\}/.exec(source)[0], /color:color-mix\(in srgb,var\(--client-ink/);
  // No two keyframes share a name: the later one would silently drive both.
  const names = [...source.matchAll(/@keyframes ([\w-]+)/g)].map(match => match[1]);
  assert.equal(new Set(names).size, names.length, names.join(" "));
  // Motion is opt-out, like every other animation in this pane, the hop
  // included, whose rule would outrank a bare class.
  const reduced = /@media\(prefers-reduced-motion:reduce\)\{[^}]*\}[^@]*/.exec(source)[0];
  assert.match(
    reduced,
    /\.chat-working-mark,\.chat-working-mark\[data-motion="hop"\],\.chat-working-letter\{animation:none\}/,
  );
});

test("an open suggestion list takes the arrows, Tab, Enter and Escape, and nothing else", () => {
  assert.equal(suggestionKey({ key: "ArrowDown" }), "next");
  assert.equal(suggestionKey({ key: "ArrowUp" }), "previous");
  assert.equal(suggestionKey({ key: "Tab" }), "choose");
  assert.equal(suggestionKey({ key: "Enter" }), "choose");
  assert.equal(suggestionKey({ key: "Escape" }), "dismiss");
  assert.equal(suggestionKey({ key: "Enter", shiftKey: true }), undefined, "Shift+Enter is still a new line");
  assert.equal(suggestionKey({ key: "Enter", repeat: true }), undefined, "a held Enter completes nothing");
  assert.equal(suggestionKey({ key: "a" }), undefined);
});
