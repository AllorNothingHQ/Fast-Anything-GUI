// The confirm dialog of static/app.js, with a small stand-in for the browser and the server.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import vm from 'node:vm';

const read = (name) => readFileSync(new URL('../static/' + name, import.meta.url), 'utf8');
const script = read('app.js');
const ids = [...read('index.html').matchAll(/ id="([^"]+)"/g)].map((m) => m[1]);

/** Load the page. `diffExit` is the exit code of every diff job. */
async function page({ args, diffExit = 0 }) {
  const node = () => ({
    style: {}, hidden: false, disabled: false, textContent: '', value: '', children: [],
    append(...c) { this.children.push(...c); },
    replaceChildren(...c) { this.children = c; },
    setAttribute() {}, focus() {}, addEventListener() {},
  });
  const nodes = new Map(ids.map((id) => [id, node()]));
  const dialogs = [];
  const runs = [];
  const dialog = nodes.get('confirm');
  dialog.addEventListener = (_, done) => { dialog.closed = done; };
  // The user presses Run whenever the button allows it.
  dialog.showModal = () => {
    const ready = nodes.get('confirm-yes')?.disabled !== true;
    dialogs.push({
      ready, note: nodes.get('confirm-note').textContent, diffShown: !nodes.get('confirm-diff').hidden,
    });
    if (ready) dialog.returnValue = 'yes';
    setImmediate(() => dialog.closed());
  };
  const isDiff = (run) => (run.raw ?? run.form.command).startsWith('diff');
  const answers = {
    '/api/state': () => ({ signedIn: false, claimed: true }),
    '/api/preview': () => ({ args, confirm: true }),
    '/api/run': (body) => { runs.push(body); return { id: runs.length, args }; },
    '/api/jobs': () => ({ jobs: [] }),
  };
  const context = vm.createContext({
    document: { getElementById: (id) => nodes.get(id) ?? null, createElement: node, body: node() },
    localStorage: { getItem: () => null, setItem() {} },
    setTimeout, encodeURIComponent,
    fetch: async (path, options) => {
      const job = /^\/api\/job\/(\d+)/.exec(path);
      const data = job
        ? { revision: 1, lines: [], exit: isDiff(runs[job[1] - 1]) ? diffExit : 0 }
        : answers[path](options && JSON.parse(options.body));
      return { ok: true, json: async () => data };
    },
  });
  vm.runInContext(script, context);
  const flag = (name, value) => ({ name, value, help: '' });
  context.list = [
    ['apply', 'apply'], ['diff', 'read'], ['undo', 'undo'], ['scan', 'run'],
  ].map(([name, impact]) => [name, {
    name, impact, flags: [flag('session', 'ID'), flag('attempt', 'ID'), flag('cwd', 'PATH'), flag('json', null)],
  }]);
  vm.runInContext('commands = new Map(list)', context);
  const launch = async (body) => {
    context.body = body;
    await vm.runInContext('launch(body)', context);
    return {
      dialog: dialogs.at(-1),
      diffs: runs.filter(isDiff),
      started: runs.filter((r) => !isDiff(r)).length,
    };
  };
  return { launch, answers, runs };
}

const form = { command: 'apply', cwd: '/p', values: { attempt: 'a1', session: '' }, switches: [] };
const formArgs = ['apply', '--attempt', 'a1', '--cwd', '/p'];

test('apply can run after a good diff', async () => {
  const { dialog, diffs, started } = await (await page({ args: formArgs })).launch({ form });
  assert.equal(diffs.length, 1);
  assert.ok(dialog.diffShown && dialog.ready);
  assert.equal(started, 1);
});

test('apply cannot run after a failed diff', async () => {
  for (const diffExit of [1, 3, 130]) {
    const { dialog, started } = await (await page({ args: formArgs, diffExit })).launch({ form });
    assert.ok(dialog.diffShown, 'the error is shown');
    assert.equal(dialog.ready, false, `Run is off after exit ${diffExit}`);
    assert.match(dialog.note, /diff failed/i);
    assert.equal(started, 0);
  }
});

test('a failed diff does not block the next command', async () => {
  const p = await page({ args: formArgs, diffExit: 1 });
  await p.launch({ form });
  p.answers['/api/preview'] = () => ({ args: ['undo'], confirm: true });
  const { dialog, started } = await p.launch({ form: { command: 'undo', cwd: '/p', values: {} } });
  assert.equal(dialog.ready, true);
  assert.equal(started, 1);
});

test('a typed apply shows the diff of the same patch', async () => {
  const typed = [
    [['apply'], 'diff'],
    [['apply', '--attempt', 'a1', '--json'], 'diff "--attempt" "a1"'],
    [['--cwd', 'C:\\my app', 'apply', '--session=s1'], 'diff "--cwd" "C:\\my app" "--session=s1"'],
    [['apply', '--cwd', 'a"b\'c'], `diff "--cwd" "a"'"'"b'c"`],
  ];
  for (const [args, raw] of typed) {
    const { dialog, diffs, started } = await (await page({ args })).launch({ form, raw: args.join(' ') });
    assert.deepEqual(diffs.map((d) => d.raw), [raw]);
    assert.equal(diffs[0].form.cwd, '/p');
    assert.ok(dialog.diffShown && dialog.ready);
    assert.match(dialog.note, /changes files/);
    assert.equal(started, 1);
  }
});

test('a typed apply cannot run after a failed diff', async () => {
  const args = ['--cwd', '/other', 'apply'];
  const { dialog, started } = await (await page({ args, diffExit: 1 })).launch({ form, raw: args.join(' ') });
  assert.equal(dialog.ready, false);
  assert.equal(started, 0);
});

test('other typed commands get no diff', async () => {
  for (const args of [['scan', '--session', 'apply'], ['scan', '--', 'apply'], ['--session', 'apply', 'undo']]) {
    const { dialog, diffs, started } = await (await page({ args })).launch({ form, raw: args.join(' ') });
    assert.equal(diffs.length, 0);
    assert.equal(dialog.diffShown, false);
    assert.equal(started, 1);
  }
});
