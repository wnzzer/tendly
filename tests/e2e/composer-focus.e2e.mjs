// Sending leaves the composer open: the focus stays, and what is typed while
// the message is on its way is kept, in a session and in a super agent's pane.
import { after, before, test } from 'node:test';
import assert from 'node:assert/strict';
import { openBrowser, paneFor, setLayout, startGateway, until } from './harness.mjs';

let gateway, browser, workspace;
before(async () => {
  gateway = await startGateway();
  browser = await openBrowser(gateway, { width: 1400, height: 900 });
  workspace = await browser.api('/workspaces', { name: 'E2E', root_path: gateway.workspace });
});
after(async () => { await browser?.close(); await gateway?.stop(); });

const focused = input => input.evaluate(node => node === document.activeElement);
const written = input => input.evaluate(node => ('value' in node ? node.value : node.innerText).trim());

const profile = () => browser.api('/endpoint-profiles', { name: 'fixture', provider: 'claude_code', environment: { FIXTURE_ENDPOINT: { kind: 'literal', value: '1' } } });
async function openSession() {
  const session = await browser.api(`/workspaces/${workspace.id}/sessions`, { provider: 'claude_code', title: 'focus', endpoint_profile_id: (await profile()).id, interaction_mode: 'structured' });
  return { session, layout: paneFor('chat', session), pane: '[data-pane-id="chat"]' };
}
async function openBrain() {
  const session = await browser.api('/orchestrator/brains', { provider: 'claude_code', endpoint_profile_id: (await profile()).id });
  return { session, layout: { type: 'pane', id: 'brain', kind: 'orchestrator', title: 'Super agent', metadata: { brain_session_id: session.id } }, pane: '.orch-chat' };
}

for (const [name, open] of [['a session', openSession], ['a super agent', openBrain]]) {
  test(`${name}: typing goes on while a message is sent, and a refused one comes back`, async () => {
    const { session, layout, pane: selector } = await open();
    await setLayout(browser.api, layout);
    const page = await browser.newPage();
    // Each send waits here until the test lets it go on, or refuses it.
    const held = [];
    await page.route(/\/conversation\/(message|steer)$/, route => new Promise(done => held.push(async refuse => {
      if (refuse) await route.fulfill({ status: 409, contentType: 'application/json', body: '{"error":"Refused by the test"}' });
      else await route.continue();
      done();
    })));
    await page.goto(gateway.base);
    const pane = page.locator(selector), input = pane.locator('[data-pane-input]');
    const ready = pane.locator('button.chat-send:not(.chat-stop):not([disabled])');
    const userMessages = async () => (await browser.api(`/sessions/${session.id}/conversation`)).events.filter(event => event.type === 'message' && event.role === 'user').map(event => event.text);
    const inFlight = count => until(() => held.length === count, 10000, `send ${count}`);
    const idle = () => until(async () => (await pane.locator('.chat-delivery, .chat-working, .chat-stop').count()) === 0, 15000, 'the turn to end');

    await input.click();
    await page.keyboard.type('first');
    await ready.waitFor();
    await page.keyboard.press('Enter');
    await page.keyboard.type('sec');
    await inFlight(1);
    assert.equal(await focused(input), true, 'Enter keeps the focus');
    await page.keyboard.type('ond');
    await held[0]();
    await until(async () => (await userMessages()).length === 1, 10000, 'the first message');
    await idle();
    assert.equal(await written(input), 'second');
    assert.equal(await focused(input), true);

    // Sent with the button, and refused: both texts are there.
    await ready.click();
    await inFlight(2);
    assert.equal(await focused(input), true, 'the button leaves the focus where it was');
    await page.keyboard.type('third');
    await held[1](true);
    await until(async () => (await written(input)).replace(/\n+/g, '\n') === 'second\nthird', 10000, 'the refused message to come back');
    assert.equal(await focused(input), true);

    // The person went elsewhere while it was being sent: the focus stays there.
    await ready.waitFor();
    await page.keyboard.press('Enter');
    await inFlight(3);
    await pane.locator('.chat-timeline').first().click({ position: { x: 5, y: 5 } });
    assert.equal(await focused(input), false);
    await held[2](true);
    await until(async () => (await written(input)).startsWith('second'), 10000, 'the text to come back');
    assert.equal(await focused(input), false, 'the focus is not taken back');
    assert.deepEqual(await userMessages(), ['first']);

    // While a turn runs, its own send button leaves the focus too, and goes away once pressed.
    await page.unroute(/\/conversation\/(message|steer)$/);
    await input.click();
    await page.keyboard.press('ControlOrMeta+a');
    await page.keyboard.type('hold');
    await ready.waitFor();
    await page.keyboard.press('Enter');
    await pane.locator('.chat-stop').waitFor();
    await page.keyboard.type('join');
    await pane.locator('.chat-steer-send:not([disabled])').click();
    await page.keyboard.type('after');
    await until(async () => (await userMessages()).includes('join'), 10000, 'the steered message');
    assert.equal(await focused(input), true, 'the steer button leaves the focus where it was');
    assert.equal(await written(input), 'after');
  });
}
