// A gateway that listens on one address of the machine and not on loopback:
// what its workers report still gets there.
import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { networkInterfaces } from 'node:os';
import { test } from 'node:test';
import { openBrowser, startGateway, until } from './harness.mjs';

const address = Object.values(networkInterfaces()).flat().find(at => at.family === 'IPv4' && !at.internal)?.address;

test('a worker reports to a gateway bound to one LAN address', { skip: address ? false : 'no address but loopback here' }, async t => {
  const gateway = await startGateway({ host: address, env: base => ({ TENDLY_ADDR: new URL(base).host }) });
  t.after(() => gateway.stop());
  const { port } = new URL(gateway.base);
  await assert.rejects(fetch(`http://127.0.0.1:${port}/api/health`), 'it does not listen on loopback');
  const { api, close } = await openBrowser(gateway);
  t.after(close);
  // Without the token it is as closed as anywhere else.
  assert.equal((await fetch(`${gateway.base}/api/sessions`)).status, 401);
  const workspace = await api('/workspaces', { name: 'Shop', root_path: gateway.workspace });
  const profile = await api('/endpoint-profiles', { name: 'Claude', provider: 'claude_code', environment: { FIXTURE_ENDPOINT: { kind: 'literal', value: '1' } } });
  const brain = await api('/orchestrator/brains', { provider: 'claude_code', endpoint_profile_id: profile.id });
  const call = (id, name, args) => api(`/sessions/${id}/conversation/message`, {
    id: randomUUID(),
    target_ref: { kind: 'session', id },
    content: `tendly-call ${JSON.stringify({ name, arguments: args })}`,
  });
  const views = async () => (await api(`/orchestrator/requirements?brain_session_id=${brain.id}`)).requirements ?? [];
  // The super agent's plan and its worker's report both come in through the address they were given.
  await call(brain.id, 'tendly_ticket', { action: 'plan', title: 'Total', tickets: [{
    key: 'T', title: 'Total', task: 'Look into it', provider: 'claude_code', endpoint_id: profile.id, deliverable: 'conclusion',
    workspace: 'Shop', acceptance: [{ label: 'Read by the person', kind: 'person' }],
  }] });
  await until(async () => (await views()).length, 20000, 'the plan');
  await api(`/orchestrator/requirements/${(await views())[0].requirement.id}/approve`, null);
  let ticket;
  await until(async () => (ticket = (await views())[0].tickets[0]).session_id && ticket.activity === 'idle', 30000, 'its worker');
  await call(ticket.session_id, 'tendly_report', { state: 'progress', summary: 'Heard' });
  await until(async () => (await api(`/sessions/${ticket.session_id}/reports`)).reports.some(report => report.summary === 'Heard'), 20000, 'its report');
});
