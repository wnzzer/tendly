// A cold start with slow answers: the sidebar's workspaces are drawn where they
// will stay. Every frame's place of the "Workspaces" heading is recorded, from
// before the page's own script runs; comparing places, not times, keeps a busy
// machine from failing it.
//
// TENDLY_E2E_SHOTS=/some/dir also saves pictures of the sidebar as it loads.
import { after, before, test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdir } from 'node:fs/promises';
import { join } from 'node:path';
import { endpointFor, openBrowser, seed, startGateway, until } from './harness.mjs';

const SHOTS = process.env.TENDLY_E2E_SHOTS;
const SIZES = {
  desktop: { viewport: { width: 1280, height: 860 } },
  phone: { viewport: { width: 390, height: 844 }, isMobile: true, hasTouch: true, deviceScaleFactor: 2 },
};
/** What answers late, and by how much: each part of the sidebar's head last in turn. */
const SLOW = {
  'all a second late': () => 1000,
  'super agents last': path => (path.includes('/orchestrator/brains') ? 1600 : 500),
  'workspaces last': path => (path.includes('/orchestrator/brains') ? 300 : 1500),
};
const gateways = [];
/** A gateway with a workspace, and a super agent if asked for. */
async function start({ agent, workspace = true }) {
  const gateway = await startGateway(), browser = await openBrowser(gateway);
  gateways.push({ gateway, browser });
  if (workspace) await seed(browser.api, gateway, ['claude_code', 'claude_code']);
  if (agent) await browser.api('/orchestrator/brains', { provider: 'codex', endpoint_profile_id: (await endpointFor(browser.api, 'codex')).id });
  return { gateway, browser };
}
let withAgent, without, empty;
before(async () => {
  if (SHOTS) await mkdir(SHOTS, { recursive: true });
  [withAgent, without, empty] = await Promise.all([start({ agent: true }), start({ agent: false }), start({ agent: false, workspace: false })]);
});
after(async () => { for (const { gateway, browser } of gateways) { await browser.close(); await gateway.stop(); } });

/** A browser that has never been here, on `on`'s gateway; each `load()` is a cold start. */
async function visitor(on, size) {
  const context = await on.browser.browser.newContext({ locale: 'zh-CN', reducedMotion: 'reduce', ...SIZES[size] });
  await context.request.post(on.gateway.base + '/api/auth', { headers: { 'X-Tendly-Client': 'web' }, data: { token: on.gateway.token } });
  await context.addInitScript(() => {
    window.places = [];
    const look = () => {
      const label = document.querySelector('.workspace-group-label');
      const nav = document.querySelector('.workspace-sidebar .sa');
      if (label && nav) {
        // From the sidebar's own top: a phone's drawer may still be sliding in.
        const at = Math.round(label.getBoundingClientRect().top - nav.getBoundingClientRect().top);
        if (window.places.at(-1) !== at) window.places.push(at);
      }
      requestAnimationFrame(look);
    };
    look();
  });
  return {
    context,
    async load(slow, name) {
      const page = await context.newPage();
      await page.route(/\/api\//, async route => {
        await new Promise(done => setTimeout(done, slow(new URL(route.request().url()).pathname)));
        await route.continue().catch(() => {});
      });
      const agents = page.waitForResponse(/\/api\/orchestrator\/brains$/), workspaces = page.waitForResponse(/\/api\/workspaces$/);
      await page.goto(on.gateway.base);
      if (SHOTS && name) { await page.waitForTimeout(700); await page.screenshot({ path: join(SHOTS, `${name}-loading.png`) }); }
      await Promise.all([agents, workspaces]);
      await until(() => page.evaluate(() => window.places.length > 0), 15000, 'the heading');
      // Long enough for a late row to push it: every answer is in, and drawn.
      await page.waitForTimeout(700);
      if (SHOTS && name) await page.screenshot({ path: join(SHOTS, `${name}-loaded.png`) });
      const places = await page.evaluate(() => window.places);
      const rows = await page.locator('.sa-brain').count(), held = await page.locator('.sa-reserved').count();
      // What lies between the super agent's part and the heading: nothing but the search field.
      const gap = await page.evaluate(() => {
        const box = selector => document.querySelector(selector)?.getBoundingClientRect();
        const search = box('.workspace-group-search'), above = search ?? box('.workspace-group-label');
        return Math.round(above.top - box('.workspace-sidebar .sa').bottom);
      });
      await page.close();
      return { places, rows, held, gap };
    },
  };
}

for (const size of Object.keys(SIZES)) {
  for (const [what, on, rows] of [['a super agent', () => withAgent, 1], ['no super agent ever', () => without, 0]])
    test(`${size}, ${what}: the workspaces never move, the first time or after`, async () => {
      const moved = {};
      // Each in a browser of its own, side by side: a slow start is mostly waiting.
      await Promise.all(Object.entries(SLOW).map(async ([slow, delay]) => {
        // First with nothing to go by, then with what the first start left.
        const fresh = await visitor(on(), size);
        const name = slow === 'all a second late' ? `${size}-${rows ? 'agent' : 'none'}` : undefined;
        try {
          for (const visit of ['first', 'again']) {
            const { places, rows: shown, held, gap } = await fresh.load(delay, name && `${name}-${visit}`);
            if (places.length !== 1) moved[`${slow}, ${visit}`] = places;
            assert.equal(shown, rows, 'the super agent has its row');
            assert.equal(held, 0, 'no room is held once everything is in');
            assert.ok(gap <= 12, `no empty space is left under the super agent (${gap}px)`);
          }
        } finally { await fresh.context.close(); }
      }));
      assert.deepEqual(moved, {}, 'where the heading was, when it was in more than one place');
    });
}

test('a page without workspaces holds no room for the search field either', async () => {
  const fresh = await visitor(empty, 'desktop');
  try {
    for (const visit of ['first', 'again']) {
      const { places, gap } = await fresh.load(() => 600);
      assert.equal(places.length, 1, `${visit}: ${places}`);
      assert.ok(gap <= 12, `${visit}: ${gap}px`);
    }
  } finally { await fresh.context.close(); }
});

test('a super agent list that fails, or never answers, does not keep the workspaces away', async () => {
  for (const answer of [route => route.fulfill({ status: 500, json: { error: 'no' } }), () => {}]) {
    const { context } = await visitor(without, 'desktop');
    try {
      const page = await context.newPage();
      await page.route(/\/api\/orchestrator\/brains$/, answer);
      await page.goto(without.gateway.base);
      await page.locator('section.workspace-group').waitFor({ timeout: 15000 });
    } finally { await context.close(); }
  }
});
