// A ticket carried through on another machine, between two real gateways: its
// code and report come back and are judged here, one that only concludes, one
// whose start got no answer, one cancelled while it runs, one that names no
// machine, and a machine whose Tendly is too old.
// `TENDLY_E2E_OLD_SERVER` names a build from before tickets ran elsewhere to
// meet; without it this build says there what such a one says.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { after, before, test } from 'node:test';
import { until } from './harness.mjs';
import { BUSY, commit, startRig } from './remote-rig.mjs';

let rig;
before(async () => { rig = await startRig(); }, { timeout: 60000 });
after(() => rig?.close());

const git = (cwd, ...args) => execFileSync('git', args, { cwd, encoding: 'utf8' }).trim();
const sessionsThere = async () => (await rig.theirs.api('/sessions')).length;

test('a ticket for another machine runs there, and its code and report are judged here', async () => {
  const planned = await rig.plan('Export');
  assert.equal(planned.machine, rig.machine);
  const worker = await rig.worker('Export', 'finished');
  assert.ok(worker.checkout_path.startsWith(rig.there.home) || worker.checkout_path.includes('shop'), worker.checkout_path);
  // Its worktree there goes once this is delivered, so what it committed is read before that.
  await commit(worker.checkout_path, 'total.txt');
  const head = git(worker.checkout_path, 'rev-parse', 'HEAD');
  await rig.tool(rig.theirs.api, worker.id, 'tendly_report', { state: 'ready', summary: 'The total is right' });
  await rig.settled('Export', item => item.stage === 'delivered', 'to pass its check here');
  const done = await rig.find('Export');
  assert.equal(done.acceptance[0].status, 'passed');
  assert.equal(git(rig.here.workspace, 'show', `${done.checkout_branch}:total.txt`), '42');
  assert.equal(git(rig.here.workspace, 'rev-parse', done.checkout_branch), head);
  const { reports } = await rig.mine.api(`/sessions/${done.session_id}/reports`);
  assert.ok(reports.some(report => report.state === 'ready' && report.summary === 'The total is right'));
});

test('a ticket that only concludes brings back its report', async () => {
  await rig.plan('Findings', { deliverable: 'conclusion', acceptance: [{ label: 'Read by the person', kind: 'person' }] });
  const worker = await rig.worker('Findings', 'finished');
  await rig.tool(rig.theirs.api, worker.id, 'tendly_report', { state: 'ready', summary: 'It is the cache', detail: 'Three of four calls miss.' });
  await rig.settled('Findings', item => item.stage === 'review', 'to wait for the person');
  const item = await rig.find('Findings');
  const report = (await rig.mine.api(`/sessions/${item.session_id}/reports`)).reports.at(-1);
  assert.deepEqual([report.state, report.summary, report.detail], ['ready', 'It is the cache', 'Three of four calls miss.']);
  await rig.mine.api(`/orchestrator/tickets/${item.id}/acceptance/0`, { met: true, report_id: report.id });
  await rig.settled('Findings', item => item.stage === 'delivered', 'to be delivered');
});

test('a start whose answer is lost is not carried out twice', async () => {
  const count = await sessionsThere(), from = rig.line.asked.length;
  rig.line.lose = ['POST /start'];
  await rig.plan('Lost start');
  const starts = () => rig.line.asked.slice(from).filter(call => call.startsWith('POST ') && call.endsWith('/start')).length;
  await until(() => starts() > 0, 30000, 'the start');
  rig.line.lose = [];
  const worker = await rig.worker('Lost start', 'finished');
  assert.equal(await sessionsThere(), count + 1);
  const told = (await rig.events(rig.theirs.api, worker.id)).filter(event => event.type === 'message' && event.role === 'user' && event.text.includes('Look into it'));
  assert.equal(told.length, 1, 'the task was given once');
  await rig.deliver(rig.theirs.api, worker);
  await rig.settled('Lost start', item => item.stage === 'delivered', 'to be delivered');
});

test('cancelling a ticket at work stops its session there and clears its worktree', async () => {
  const { id } = await rig.plan('Dropped', { task: BUSY });
  const worker = await rig.worker('Dropped');
  assert.ok(existsSync(worker.checkout_path));
  await rig.mine.api(`/orchestrator/tickets/${id}/cancel`, {});
  assert.equal((await rig.find('Dropped')).stage, 'cancelled');
  await until(async () => !['running', 'starting'].includes((await rig.theirs.api(`/sessions/${worker.id}`)).status), 30000, 'its session to stop');
  await until(() => !existsSync(worker.checkout_path), 30000, 'its worktree to go');
});

test('a ticket that names no machine runs here and asks nothing of another', async () => {
  const count = await sessionsThere(), from = rig.line.asked.length;
  await rig.plan('Local', { machine: undefined, endpoint_id: rig.local.id });
  await rig.settled('Local', item => item.session_id && item.activity === 'idle', 'to run here');
  const item = await rig.find('Local');
  assert.deepEqual([item.machine, item.machine_name, item.remote].map(value => value ?? null), [null, null, null]);
  await rig.deliver(rig.mine.api, await rig.mine.api(`/sessions/${item.session_id}`));
  await rig.settled('Local', item => item.stage === 'delivered', 'to be delivered');
  assert.equal(await sessionsThere(), count);
  assert.deepEqual(rig.line.asked.slice(from).filter(call => /prepare|start$/.test(call)), []);
});

test('a machine whose Tendly does not run tickets is refused when the ticket is planned', async t => {
  const old = process.env.TENDLY_E2E_OLD_SERVER;
  const met = old ? await startRig({ old }) : rig;
  if (old) t.after(() => met.close());
  else {
    t.after(() => { rig.line.hello = undefined; });
    rig.line.hello = ({ ticket_runs: _, ...said }) => ({ ...said, version: '0.1.170' });
  }
  const answer = await met.ask('Too old');
  assert.match(answer, /does not run tickets for another machine\. Update Tendly there/);
  assert.equal(await met.find('Too old'), undefined);
});
