import { test } from "node:test";
import assert from "node:assert/strict";
import { readdirSync } from "node:fs";
import { markupOf, sourceText, styleOf } from "../source-text.mjs";

const here = name => new URL(name, import.meta.url);

// A scoped rule reaches only the root of a child component, so a section that
// is its own component (the disk settings) had rows with no layout at all.
test("a preference's row is styled by one shared sheet, not by the panel's scoped styles", () => {
  assert.match(sourceText(here("../styles.css")), /^@import url\("\.\/features\/preference-rows\.css"\);$/m);
  const shared = styleOf(here("./preference-rows.css"));
  assert.match(shared, /^\.preference-row\{[^}]*display:flex/m);
  assert.match(shared, /^\.preference-row :is\(select,input\[type="number"\]\)\{[^}]*border:1px solid var\(--line\)/m);
  assert.match(shared, /^\.preference-row small\{[^}]*display:block/m);
  // A folded group's summary is a row too: no native marker, and its chevron turns.
  assert.match(shared, /^details\[open\]>summary\.preference-row>svg\{transform:rotate\(90deg\)\}/m);

  for (const name of readdirSync(here("./")).filter(name => name.endsWith(".vue"))) {
    const uses = /class="[^"]*\bpreference-row\b/.test(markupOf(here(`./${name}`)));
    const defines = /(^|[,}\n])\.preference-row[ .:>{\[]/.test(styleOf(here(`./${name}`)));
    assert.ok(!defines, `${name} leaves .preference-row to preference-rows.css`);
    if (uses) assert.ok(["PreferencesPanel.vue", "DiskReclaimSettings.vue"].includes(name), `${name} uses the rows`);
  }
});

test("the disk settings lay their lists out as blocks under the shared rows", () => {
  const markup = markupOf(here("./DiskReclaimSettings.vue"));
  const style = styleOf(here("./DiskReclaimSettings.vue"));
  // Path and figure are separate elements, parted by the layout rather than run together.
  assert.match(markup, /<span class="disk-path" :title="reading\.path">/);
  assert.match(markup, /<span :class="\['disk-figure', \{low: reading\.low\}\]">/);
  assert.match(style, /^\.disk-list>li,\.disk-group summary\{[^}]*display:flex[^}]*gap:var\(--space-3\)/m);
  assert.match(style, /^\.disk-figure\{[^}]*flex:none[^}]*white-space:nowrap/m);
  // The directories Tendly does not manage: folded by parent, and only the first few until asked.
  assert.match(markup, /v-for="entry in shown"/);
  assert.match(markup, /v-if="entries\.length ?> UNMANAGED_SHOWN"/);
});
