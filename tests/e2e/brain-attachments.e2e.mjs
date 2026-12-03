import assert from 'node:assert/strict';
import { readFile, realpath } from 'node:fs/promises';
import { join, relative, sep } from 'node:path';
import { test } from 'node:test';
import { openBrowser, setLayout, startGateway, until } from './harness.mjs';

const png = Buffer.from(
  'iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAIAAACQkWg2AAAAF0lEQVR4nGP8z0AaYCJR/aiGUQ1DSAMAQC4BH2bjRnMAAAAASUVORK5CYII=',
  'base64',
);
test('super agent attaches clipboard and mobile images and sends both native payloads', async t => {
  const gateway = await startGateway();
  t.after(() => gateway.stop());
  t.diagnostic(`Isolated gateway ${gateway.base}`);
  for (const provider of ['codex', 'claude_code']) {
    const mobile = provider === 'claude_code';
    const browser = await openBrowser(gateway, mobile ? { width: 390, height: 844 } : undefined);
    try {
      if (!mobile) await browser.api('/workspaces', { name: 'E2E', root_path: gateway.workspace });
      const profile = await browser.api('/endpoint-profiles', {
        name: provider + ' fixture',
        provider,
        environment: { FIXTURE_ENDPOINT: { kind: 'literal', value: '1' } },
      });
      const brain = await browser.api('/orchestrator/brains', { provider, endpoint_profile_id: profile.id });
      await setLayout(browser.api, {
        type: 'pane',
        id: 'orchestrator',
        kind: 'orchestrator',
        title: 'Super agent',
        metadata: { brain_session_id: brain.id },
      });
      const page = await browser.newPage();
      await browser.context.grantPermissions(['clipboard-read', 'clipboard-write'], { origin: gateway.base });
      await page.goto(gateway.base);
      const pane = page.locator('.orch-chat');
      const input = pane.locator('textarea[data-pane-input]');
      await input.click();
      const attach = pane.locator('.chat-attach');
      assert.equal(await attach.isVisible(), true);
      if (!mobile) {
        await page.evaluate(async data => {
          const bytes = Uint8Array.from(atob(data), c => c.charCodeAt(0));
          await navigator.clipboard.write([
            new ClipboardItem({ 'image/png': new Blob([bytes], { type: 'image/png' }) }),
          ]);
        }, png.toString('base64'));
        await input.press('ControlOrMeta+v');
      } else {
        const choose = page.waitForEvent('filechooser');
        await attach.click();
        await (await choose).setFiles({ name: 'phone.png', mimeType: 'image/png', buffer: png });
      }
      const chips = pane.locator('.chat-attachments li');
      await chips.first().waitFor();
      const transfer = await page.evaluateHandle(data => {
        const transfer = new DataTransfer();
        transfer.items.add(
          new File([Uint8Array.from(atob(data), c => c.charCodeAt(0))], 'dropped.png', { type: 'image/png' }),
        );
        return transfer;
      }, png.toString('base64'));
      await input.dispatchEvent('drop', { dataTransfer: transfer });
      await until(async () => (await chips.count()) === 2, 10000, 'paste or picker plus drop');
      await pane.locator('button.chat-send:not(.chat-stop):not([disabled])').click();
      const images = pane.locator('.chat-attached-images img');
      await until(
        async () =>
          (await images.count()) === 2 &&
          (await images.evaluateAll(items => items.every(img => img.complete && img.naturalWidth > 0))),
        15000,
        'two loaded previews',
      );
      const events = async () => (await browser.api('/sessions/' + brain.id + '/conversation')).events;
      await until(
        async () => (await events()).some(event => event.type === 'turn' && event.status === 'completed'),
        15000,
        'conversation completed',
      );
      const frames = (await readFile(join(gateway.home, 'clients.log'), 'utf8')).trim().split('\n').map(JSON.parse);
      if (mobile) {
        const content = frames.find(frame => frame.type === 'user' && Array.isArray(frame.message?.content))?.message
          .content;
        assert.ok(content, 'native client received a message');
        assert.match(content[0].text, /Attached files in this working directory:/);
        assert.equal(content.length, 3);
        for (const image of content.slice(1)) assert.deepEqual(Buffer.from(image.source.data, 'base64'), png);
      } else {
        const content = frames.find(frame => frame.method === 'turn/start')?.params.input;
        assert.ok(content, 'native client received a message');
        assert.match(content[0].text, /Attached files in this working directory:/);
        assert.equal(content.length, 3);
        const brainsDir = await realpath(join(gateway.home, 'state', 'brains'));
        for (const image of content.slice(1)) {
          assert.equal(image.type, 'localImage');
          const [brainDir, attachmentDir] = relative(brainsDir, image.path).split(sep);
          assert.match(brainDir, /^[0-9a-f-]{36}$/);
          assert.equal(attachmentDir, '.tendly-files');
          const saved = await readFile(image.path);
          assert.deepEqual(saved.subarray(0, 8), png.subarray(0, 8));
          if (image.path.includes('dropped-')) assert.deepEqual(saved, png);
        }
      }
      t.diagnostic(
        `${provider}: ${mobile ? 'mobile file picker' : 'clipboard paste'}, drop, preview and native payload passed`,
      );
    } finally {
      await browser.close();
    }
  }
});
