// What a narrow ticket panel must still fit, measured in the page: the status
// line at its head is one row however much is on it, a ticket under review
// tells its round and minutes without being cut, and the disk settings are
// laid out like the preferences around them.
//
// The tickets are real (a brain plans them, the Claude fixture runs them), but
// a review in its second round, a full machine and a short disk are not states
// a fixture reaches, so the page's reads of the ledger, the scheduler settings,
// the token sums and the disk lists are rewritten on their way in. Nothing is
// written to the gateway for it, and a reclaim is never sent.
//
// TENDLY_E2E_SHOTS=1 also writes docs/assets/ui-refresh/fix150-*.png.
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { join, resolve } from 'node:path';
import { test } from 'node:test';
import { openBrowser, setLayout, startGateway, until } from './harness.mjs';

const SHOTS = process.env.TENDLY_E2E_SHOTS ? resolve(import.meta.dirname, '../../docs/assets/ui-refresh') : '';
const GIB = 1024 ** 3;
const TEMP = '/private/var/folders/9s/sq3gj8t10pqfx6hw1b_4qjjh0000gn/T/';
const ago = minutes => new Date(Date.now() - minutes * 60000).toISOString();
const verdict = n => ({ session_id: `00000000-0000-0000-0000-00000000000${n}`, verdict: 'blocking', summary: `第 ${n} 轮：发现 ${n} 个需要修的问题`, issues: [`问题 ${n}-A：边界条件未处理`], suggestions: [], reviewed_head: 'abc1234', at: ago(30 - n) });

/** What the page is told instead of what the gateway holds; `busy` is the worst the line has to carry. */
function rewrite(context, state) {
  const json = async (route, change) => { const response = await route.fetch(); const body = await response.json(); await route.fulfill({ response, json: change(body) ?? body }); };
  return Promise.all([
    context.route(/\/api\/orchestrator\/settings$/, route => route.request().method() !== 'GET' ? route.continue() : json(route, settings => {
      settings.slots = 4;
      settings.paused = state.busy;
      settings.slots_in_use = { total: 3, by_endpoint: {} };
      settings.native_chats = { running: state.busy ? 30 : 9, limit: 32, activity: { working: 3, idle: state.busy ? 27 : 6 } };
      settings.disk_readings = [
        { path: '/Users/kl/cursor/translate', available_bytes: state.busy ? 8 * GIB : 115 * GIB, low: state.busy },
        { path: '/Users/kl/AgentDock', available_bytes: 115 * GIB, low: false },
        { path: '/Volumes/build-cache/tendly', available_bytes: null, low: false },
      ];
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
        if (ticket.key === 'CLEAN-NOW') Object.assign(ticket, { activity: 'working', run: { turn_started_at: ago(2), tool: 'Bash' } });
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
    context.route(/\/api\/orchestrator\/disk\/unmanaged$/, route => route.fulfill({
      json: state.scattered
        ? Array.from({ length: 7 }, (_, index) => `/Volumes/scratch-${index + 1}/tendly-leftover`)
        : ['/Users/kl/.cargo/shared-target', `${TEMP}tendly-agy-check-c6mg3vpf`, `${TEMP}tendly-allow-o1dwiyz4`,
            ...Array.from({ length: 47 }, (_, index) => `${TEMP}tendly-api-${randomish(index)}`)],
    })),
    context.route(/\/api\/orchestrator\/disk\/reclaim$/, route => route.request().method() !== 'GET' ? route.abort() : route.fulfill({
      json: [
        { id: randomUUID(), path: '/Users/kl/AgentDock.worktrees/tendly-demo-1/target', bytes: 9.4 * GIB },
        { id: randomUUID(), path: '/Users/kl/AgentDock.worktrees/tendly-demo-2/target', bytes: 3.1 * GIB },
      ],
    })),
  ]);
}
/** A stable stand-in for the random half of a leftover's name. */
const randomish = index => (0x15f2a32 + index * 0x9e3779b1 >>> 0).toString(16).padStart(8, '0') + '-527b-4f06-9a19-84f157cc147c';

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

test('a narrow ticket panel keeps its status on one row, a review short, and the disk settings laid out', async t => {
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
      const state = { busy: true, scattered: false };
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

      // 1. Everything at once: dispatch paused, the disk short, the native processes near their limit.
      await openPanel();
      const busy = await lineBox(page);
      t.diagnostic(`${where} busy: ${busy.width}px, tightness ${busy.tightness}: ${busy.text}`);
      assert.equal(busy.rows, 1, `${where}: the status line is one row (${busy.text})`);
      assert.deepEqual(busy.escaped, [], `${where}: nothing runs past the line`);
      assert.equal(busy.height, busy.tallest, `${where}: the line is as tall as one item`);
      // The warnings stay, whatever else gave way.
      assert.match(busy.text, /磁盘(空间)?不足/, where);
      assert.match(busy.text, /进程 30\/32/, where);
      assert.match(busy.text, /^1( 工作中)? · 槽位 3\/4/, where);
      assert.equal(await page.locator('[data-disk-warning]').getAttribute('title'), '磁盘空间不足');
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
      assert.doesNotMatch(calm.text, /不足|进程/, where);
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
        assert.match(english.text, /Low disk( space)? · Native( chats)? 30\/32/, where);
        await page.evaluate(() => localStorage.setItem('tendly.locale', 'zh-CN'));
      }

      // 5. The disk settings: rows like the others in the card, lists as blocks, leftovers folded.
      // Tall enough on a desktop that the whole card is in one picture.
      if (!look.phone) await page.setViewportSize({ width: look.viewport.width, height: 1700 });
      await page.goto(gateway.base + '/settings/preferences#super-agent');
      const disk = page.locator('details.disk-settings');
      await disk.locator('> summary').click();
      await disk.locator('[data-disk-unmanaged]').waitFor();
      const laid = await page.evaluate(() => {
        const box = element => element.getBoundingClientRect();
        const style = (element, ...names) => Object.fromEntries(names.map(name => [name, getComputedStyle(element)[name]]));
        const disk = document.querySelector('details.disk-settings');
        const control = ['height', 'borderTopWidth', 'borderTopStyle', 'borderRadius', 'fontSize', 'width'];
        const label = ['fontSize', 'fontWeight', 'color', 'display'];
        return {
          summary: getComputedStyle(disk.querySelector('summary')).display,
          input: style(disk.querySelector('input[type=number]'), ...control),
          select: style(document.querySelector('#super-agent select[data-native-chat-limit]'), ...control),
          strong: style(disk.querySelector('label strong'), ...label),
          otherStrong: style(document.querySelector('#super-agent > .preference-row strong'), ...label),
          small: style(disk.querySelector('label small'), ...label),
          otherSmall: style(document.querySelector('#super-agent > .preference-row small'), ...label),
          readings: [...disk.querySelectorAll('.disk-reading')].map(row => {
            const path = document.createRange(); path.selectNodeContents(row.querySelector('.disk-path'));
            return { gap: box(row.querySelector('.disk-figure')).left - box(path).right, sameRow: box(row.querySelector('.disk-figure')).top < box(path).bottom && box(row.querySelector('.disk-figure')).bottom > box(path).top, text: row.innerText.replace(/\s+/g, ' ') };
          }),
          low: getComputedStyle(disk.querySelector('.disk-figure.low')).color !== getComputedStyle(disk.querySelector('.disk-figure:not(.low)')).color,
          unmanaged: [...disk.querySelectorAll('[data-disk-unmanaged] .disk-list > li')].map(row => row.innerText.replace(/\s+/g, ' ').trim()),
          overflow: document.documentElement.scrollWidth > document.documentElement.clientWidth,
        };
      });
      assert.equal(laid.summary, 'flex', `${where}: the summary is a row, with no native marker`);
      assert.deepEqual(laid.input, laid.select, `${where}: the number field is the same control as the select above it`);
      assert.equal(laid.input.borderTopStyle, 'solid');
      assert.deepEqual(laid.strong, laid.otherStrong, `${where}: labels match the card's other rows`);
      assert.deepEqual(laid.small, laid.otherSmall, `${where}: notes match the card's other rows`);
      assert.equal(laid.readings.length, 3);
      for (const reading of laid.readings) assert.ok(reading.gap >= 8 && reading.sameRow, `${where}: a path and its free space are parted (${reading.text}, gap ${reading.gap})`);
      assert.ok(laid.low, `${where}: the short volume is the warm one`);
      assert.deepEqual(laid.unmanaged, ['/Users/kl/.cargo/shared-target', `${TEMP} 49 个目录`], `${where}: leftovers under one parent are one entry`);
      assert.ok(!laid.overflow, `${where}: the page does not scroll sideways`);
      if (!look.measureOnly) await disk.scrollIntoViewIfNeeded();
      await shot('disk', look.phone ? page : page.locator('#super-agent'));

      // The reclaim preview (never confirmed here), and a folded entry opened onto its names.
      await disk.getByRole('button', { name: '立即回收' }).click();
      await disk.getByRole('button', { name: '确认回收' }).waitFor();
      await disk.locator('.disk-group > summary').click();
      assert.equal(await disk.locator('.disk-names li').count(), 49, where);
      const names = await disk.locator('.disk-names').evaluate(element => ({ scrolls: element.scrollHeight > element.clientHeight, height: element.clientHeight }));
      assert.ok(names.scrolls && names.height < 260, `${where}: the names scroll in a short box`);
      if (!look.measureOnly) await disk.getByRole('button', { name: '确认回收' }).scrollIntoViewIfNeeded();
      await shot('disk-reclaim', look.phone ? page : page.locator('#super-agent'));

      // More than five entries: the first five, and the rest on request.
      state.scattered = true;
      await page.reload();
      await page.locator('details.disk-settings > summary').click();
      const rows = page.locator('[data-disk-unmanaged] .disk-list > li');
      await rows.first().waitFor();
      assert.equal(await rows.count(), 5, where);
      await page.getByRole('button', { name: '显示全部 7 个', exact: true }).click();
      assert.equal(await rows.count(), 7, where);
      await page.locator('[data-disk-unmanaged]').getByRole('button', { name: '收起', exact: true }).click();
      assert.equal(await rows.count(), 5, where);

      assert.deepEqual(errors, [], where);
      await context.close();
    }
  }
});
