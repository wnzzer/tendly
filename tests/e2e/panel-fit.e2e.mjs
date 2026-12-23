// What a narrow ticket panel must still fit, measured in the page: the status
// line at its head is one row however much is on it, a ticket under review
// tells its round and minutes without being cut.
//
// The tickets are real (a brain plans them, the Claude fixture runs them), but
// a review in its second round and a full machine are not states a fixture
// reaches, so the page's reads of the ledger, the scheduler settings and the
// token sums are rewritten on their way in. Nothing is written to the gateway
// for it.
//
// TENDLY_E2E_SHOTS=1 also writes docs/assets/ui-refresh/fix150-*.png.
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { join, resolve } from 'node:path';
import { test } from 'node:test';
import { openBrowser, setLayout, startGateway, until } from './harness.mjs';

const SHOTS = process.env.TENDLY_E2E_SHOTS ? resolve(import.meta.dirname, '../../docs/assets/ui-refresh') : '';
const ago = minutes => new Date(Date.now() - minutes * 60000).toISOString();
const verdict = n => ({ session_id: `00000000-0000-0000-0000-00000000000${n}`, verdict: 'blocking', summary: `第 ${n} 轮：发现 ${n} 个需要修的问题`, issues: [`问题 ${n}-A：边界条件未处理`], suggestions: [], reviewed_head: 'abc1234', at: ago(30 - n) });

/** What the page is told instead of what the gateway holds; `busy` is the worst the line has to carry. */
function rewrite(context, state) {
  const json = async (route, change) => { const response = await route.fetch(); const body = await response.json(); await route.fulfill({ response, json: change(body) ?? body }); };
  return Promise.all([
    context.route(/\/api\/orchestrator\/settings$/, route => route.request().method() !== 'GET' ? route.continue() : json(route, settings => {
      settings.slots = 4;
      settings.paused = state.busy;
      settings.slots_in_use = { total: 3, by_endpoint: {}, tickets: ['A-1', 'A-2', 'A-3'].map(key => ({ id: key, key, title: key, requirement_id: 'other', endpoint_id: null, work: 'worker' })) };
      settings.native_chats = { running: state.busy ? 30 : 9, limit: 32, activity: { working: 3, idle: state.busy ? 27 : 6 } };
    })),
    context.route(/\/api\/orchestrator\/requirements\?/, route => json(route, body => {
      for (const ticket of body.requirements.flatMap(view => view.tickets)) {
        if (ticket.key === 'INT5') Object.assign(ticket, { // its report accepted, the reviewer in round 2 for seven minutes
          stage: 'review', review_report_confirmed: true,
          acceptance: [{ kind: 'review', label: '独立复审', met: false, status: 'running', checked_at: ago(7.5), review_retry: { rounds: [verdict(1)], repair_attempts: 1 }, verifier: verdict(1) }],
        });
        if (ticket.key === 'CLEAN-OLD') Object.assign(ticket, { // blocked again in round 2, repairs used up
          stage: 'review',
          acceptance: [{ kind: 'review', label: '独立复审', met: false, status: 'failed', checked_at: ago(3), review_retry: { rounds: [verdict(1), verdict(2)], repair_attempts: 2, repair_stopped: '自动修复已用尽' }, verifier: verdict(2) }],
        });
        if (ticket.key === 'CLEAN-NOW') Object.assign(ticket, { stage: 'delivered', activity: 'working', run: { turn_started_at: ago(2), tool: 'Bash' } });
      }
    })),
    context.route(/\/api\/orchestrator\/usage\?/, route => json(route, body => {
      const since = new URL(route.request().url()).searchParams.get('since');
      const spent = [867_000_000, 3_700_000, 659_000, 210_000];
      Object.keys(body.tickets).forEach((id, index) => {
        const total = spent[index] ?? 1000;
        body.tickets[id] = { available: true, input: total, output: 0, cached: 0, total, today: { since, available: true, total: index ? 0 : 65_000_000, undated: index ? 0 : 1 }, sessions: 1, measured_sessions: 1, unmeasured: [] };
      });
    })),
  ]);
}

/** The status line as laid out: its items' boxes, and whether any left the row or the line. */
const lineBox = page => page.evaluate(() => {
  const line = document.querySelector('.panel-status .status-line');
  const edge = line.getBoundingClientRect();
  const items = [...line.querySelectorAll(':scope > .status-item')].map(item => ({ text: item.innerText.replace(/\s+/g, ' ').trim(), box: item.getBoundingClientRect() }));
  return {
    text: items.map(item => item.text).join(' · '),
    width: Math.round(edge.width),
    tightness: Number(line.dataset.tightness),
    rows: new Set(items.map(item => Math.round(item.box.top + item.box.height / 2))).size,
    escaped: items.filter(item => item.box.right > edge.right + 0.5 || item.box.left < edge.left - 0.5).map(item => item.text),
    height: Math.round(edge.height),
    tallest: Math.round(Math.max(...items.map(item => item.box.height))),
  };
});

test('a narrow ticket panel keeps its status on one row and a review short', async t => {
  const gateway = await startGateway();
  t.after(() => gateway.stop());
  const browser = await openBrowser(gateway);
  t.after(() => browser.close());
  const { api } = browser;
  const claude = await api('/endpoint-profiles', { name: 'Claude fixture', provider: 'claude_code', environment: { FIXTURE_ENDPOINT: { kind: 'literal', value: '1' } } });
  await api('/workspaces', { name: 'E2E', root_path: gateway.workspace });
  const brain = await api('/orchestrator/brains', { provider: 'claude_code', endpoint_profile_id: claude.id });
  const spec = (key, title) => ({ key, title, task: 'Release step', provider: 'claude_code', endpoint_id: claude.id, deliverable: 'conclusion', workspace: 'E2E' });
  await api(`/sessions/${brain.id}/conversation/message`, {
    id: randomUUID(), target_ref: { kind: 'session', id: brain.id },
    content: `tendly-call ${JSON.stringify({ name: 'tendly_ticket', arguments: { action: 'plan', title: '0.1.150：右侧工单面板汇总卡精简与视觉优化', tickets: [
      spec('INT5', '集成 0.1.150 的 5 个分支'), spec('CLEAN-OLD', '回收旧测试实例与已合并工作树'),
      spec('CLEAN-NOW', '立即腾磁盘：清理临时目录'), spec('REL150', '发布 0.1.150（直推 main，Check 全绿）'),
    ] } })}`,
  });
  let requirement;
  await until(async () => (requirement = (await api(`/orchestrator/requirements?brain_session_id=${brain.id}`)).requirements?.[0]), 20000, 'the plan');
  const id = requirement.requirement.id;
  await api(`/orchestrator/requirements/${id}/approve`, null);
  let tickets;
  await until(async () => (tickets = (await api(`/orchestrator/requirements/${id}`)).tickets).every(ticket => ticket.session_id && ticket.activity === 'idle'), 40000, 'every worker to start and finish its first turn');
  const idOf = key => tickets.find(ticket => ticket.key === key).id;
  await setLayout(api, { type: 'pane', id: 'orchestrator', kind: 'orchestrator', title: 'Super agent', metadata: { brain_session_id: brain.id } });

  const LOOKS = [
    { name: 'desktop', viewport: { width: 1440, height: 900 } },
    { name: 'mobile', viewport: { width: 390, height: 844 }, phone: true },
    // The narrowest phone still sold: nothing is photographed there, the row only has to hold.
    { name: 'small', viewport: { width: 320, height: 640 }, phone: true, measureOnly: true },
  ];
  for (const look of LOOKS) {
    for (const scheme of look.measureOnly ? ['light'] : ['light', 'dark']) {
      const state = { busy: true };
      const context = await browser.browser.newContext({
        viewport: look.viewport, locale: 'zh-CN', colorScheme: scheme,
        ...(look.phone ? { isMobile: true, hasTouch: true, deviceScaleFactor: 2 } : { deviceScaleFactor: 2 }),
      });
      t.after(() => context.close());
      await rewrite(context, state);
      await context.request.post(gateway.base + '/api/auth', { headers: { 'X-Tendly-Client': 'web' }, data: { token: gateway.token } });
      const page = await context.newPage();
      const errors = [];
      page.on('pageerror', error => errors.push(error.message));
      const shot = async (name, target = page) => { if (SHOTS && !look.measureOnly) { await page.waitForTimeout(300); await target.screenshot({ path: join(SHOTS, `fix150-${name}-${look.name}-${scheme}.png`) }); } };
      const where = `${look.name} ${scheme}`;
      const openPanel = async () => {
        await page.goto(gateway.base);
        if (look.phone) await page.locator('button', { hasText: /^工单/ }).first().click();
        await page.locator('.panel-status [data-slots]').waitFor();
        await page.locator(`[data-ticket="${idOf('INT5')}"] .tr-st.review`).waitFor();
        await page.locator('.panel-status .tokens, .panel-status [data-native-warning]').first().waitFor();
        await page.evaluate(() => document.fonts.ready);
        await page.waitForTimeout(400);
      };
      const drawer = page.locator('.orch-drawer');

      // 1. Everything at once: dispatch paused, the native processes near their limit.
      await openPanel();
      const busy = await lineBox(page);
      t.diagnostic(`${where} busy: ${busy.width}px, tightness ${busy.tightness}: ${busy.text}`);
      assert.equal(busy.rows, 1, `${where}: the status line is one row (${busy.text})`);
      assert.deepEqual(busy.escaped, [], `${where}: nothing runs past the line`);
      assert.equal(busy.height, busy.tallest, `${where}: the line is as tall as one item`);
      // The warnings stay, whatever else gave way.
      assert.match(busy.text, /进程 30\/32/, where);
      assert.match(busy.text, /^(工作中 )?3\/4( 已暂停)? · \+1( 不占槽)? · /, where); // the count is whole, and who works without a slot beside it
      assert.match(await page.locator('[data-native-warning]').getAttribute('title'), /^原生进程 30\/32\n已接近上限/);

      // 2. A review reads short and whole; the sentence it stands for is its hover.
      const review = page.locator(`[data-ticket="${idOf('INT5')}"] .tr-st.review`);
      assert.equal((await review.innerText()).trim(), '复审 2 · 7m', where);
      assert.equal(await review.getAttribute('title'), '已认可·等复审 · 复审中 · 第 2 轮 · 已 7 分钟 · 修复第 1 轮', where);
      assert.equal(await review.locator('svg.tr-st-mark').count(), 1, `${where}: a check stands for the accepted report`);
      const blocked = page.locator(`[data-ticket="${idOf('CLEAN-OLD')}"] .tr-st.review`);
      assert.equal((await blocked.innerText()).trim(), '复审 2 阻塞', where);
      assert.equal(await blocked.getAttribute('title'), '复审第 2 轮仍阻塞 · 修复第 2 轮', where);
      for (const word of [review, blocked]) {
        const cut = await word.evaluate(element => ({ clipped: element.scrollWidth > element.clientWidth + 1, right: element.getBoundingClientRect().right, row: element.closest('.tr').getBoundingClientRect().right }));
        assert.ok(!cut.clipped && cut.right <= cut.row + 0.5, `${where}: the review word is not cut`);
      }
      // The row is still one line, and its title keeps room beside the word.
      const title = await page.locator(`[data-ticket="${idOf('INT5')}"] .tr-title`).evaluate(element => element.getBoundingClientRect().width);
      assert.ok(title >= (look.measureOnly ? 30 : 60), `${where}: the title keeps ${Math.round(title)}px`);
      await shot('panel', look.phone ? page : drawer);

      // 3. What the line dropped is in the panel the slots open.
      await page.locator('.panel-status [data-slots]').click();
      const panel = (await page.locator('.slots-popover').innerText()).replace(/\s+/g, ' ');
      assert.match(panel, /Token 872M 今天 65M\+/, where);
      assert.match(panel, /原生进程 30\/32/, where);
      await shot('popover', look.phone ? page : drawer);
      await page.keyboard.press('Escape');

      // 4. An ordinary day: nothing to warn of, so the sums have the room.
      state.busy = false;
      await openPanel();
      const calm = await lineBox(page);
      t.diagnostic(`${where} calm: ${calm.width}px, tightness ${calm.tightness}: ${calm.text}`);
      assert.equal(calm.rows, 1, `${where}: the calm line is one row (${calm.text})`);
      assert.deepEqual(calm.escaped, [], where);
      assert.doesNotMatch(calm.text, /进程/, where);
      if (!look.measureOnly) assert.match(calm.text, /872M tok/, `${where}: the token sum fits when nothing warns`);
      await shot('panel-calm', look.phone ? page : drawer);
      state.busy = true;

      // English words are longer; the row holds all the same, and the warnings are still on it.
      if (scheme === 'light') {
        await page.evaluate(() => localStorage.setItem('tendly.locale', 'en'));
        await page.goto(gateway.base);
        if (look.phone) await page.locator('button', { hasText: /^Tickets/ }).first().click();
        await page.locator('.panel-status [data-native-warning]').waitFor();
        await page.evaluate(() => document.fonts.ready);
        await page.waitForTimeout(400);
        const english = await lineBox(page);
        t.diagnostic(`${where} en: ${english.width}px, tightness ${english.tightness}: ${english.text}`);
        assert.equal(english.rows, 1, `${where}: the English line is one row (${english.text})`);
        assert.deepEqual(english.escaped, [], `${where}: nothing runs past the English line`);
        assert.match(english.text, /Native( chats)? 30\/32/, where);
        await page.evaluate(() => localStorage.setItem('tendly.locale', 'zh-CN'));
      }

      assert.deepEqual(errors, [], where);
      await context.close();
    }
  }
});
