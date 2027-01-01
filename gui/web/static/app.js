'use strict';
const $ = (id) => document.getElementById(id);
const el = (tag, props = {}, ...children) => {
  const node = Object.assign(document.createElement(tag), props);
  node.append(...children);
  return node;
};
const GROUPS = [
  ['Measure', ['inspect', 'init', 'scan', 'context', 'plan']],
  ['Optimize', ['optimize', 'go', 'prepare', 'verify']],
  ['Monitor', ['check', 'size', 'resources', 'leaks', 'service', 'guard', 'investigate']],
  ['Review', ['pr', 'studio', 'status', 'history', 'report', 'diff', 'apply', 'undo']],
  ['Setup', ['doctor', 'languages', 'demo', 'mcp']],
];
const RAW = 'raw';
let commands = new Map();
let current = 'inspect';
let job = null;
/** Values typed per command, kept while you switch between them. */
const drafts = {};

async function api(path, body) {
  const options = body === undefined ? {} : {
    method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body),
  };
  const response = await fetch(path, options);
  const data = await response.json().catch(() => ({}));
  if (!response.ok) {
    if (response.status === 401 && !$('app').hidden) location.reload();
    throw new Error(data.error || response.statusText);
  }
  return data;
}

async function start() {
  const state = await api('/api/state');
  if (!state.signedIn) return gate(state);
  const catalog = await api('/api/catalog');
  commands = new Map(catalog.commands.map((c) => [c.name, c]));
  $('app').hidden = false;
  $('version').textContent = 'v' + state.version;
  $('cwd').value = localStorage.getItem('cwd') || state.root;
  nav();
  show(current);
  const running = (await listJobs()).filter((j) => j.exit === null).pop();
  if (running) follow(running.id, running.label);
}

/** Fill the list of runs, so an earlier one can be watched again. */
async function listJobs() {
  const { jobs } = await api('/api/jobs');
  const select = $('jobs');
  select.replaceChildren(...jobs.slice().reverse().map((j) => el('option', {
    value: j.id,
    textContent: `${j.exit === null ? 'Running' : EXITS[j.exit] ?? 'Exit ' + j.exit} · ${j.label}`,
  })));
  select.hidden = jobs.length < 2;
  if (job !== null) select.value = String(job);
  select.onchange = () => {
    const picked = jobs.find((j) => j.id === Number(select.value));
    follow(picked.id, picked.label);
  };
  return jobs;
}

function gate(state) {
  const claim = !state.claimed;
  $('gate').hidden = false;
  $('gate-title').textContent = claim ? 'Set your password' : 'Sign in';
  $('gate-note').textContent = claim
    ? 'First login for ' + state.username + '. At least 12 characters.' : '';
  $('code-row').hidden = !claim;
  $('repeat-row').hidden = !claim;
  $('name-row').hidden = claim;
  $('username').value = state.username || '';
  $('password').autocomplete = claim ? 'new-password' : 'current-password';
  $('gate').onsubmit = async (event) => {
    event.preventDefault();
    const password = $('password').value;
    try {
      if (claim && password !== $('repeat').value) throw new Error('The passwords differ.');
      await api(claim ? '/api/setup' : '/api/login',
        claim ? { code: $('code').value, password } : { username: $('username').value, password });
      location.reload();
    } catch (error) {
      $('gate-error').textContent = error.message;
    }
  };
}

function nav() {
  const words = $('search').value.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const matches = (name) => {
    const c = commands.get(name);
    const text = [name, c.title, ...c.flags.map((f) => f.name + ' ' + f.help)].join(' ').toLowerCase();
    return words.every((w) => text.includes(w));
  };
  const button = (name, label) => {
    const b = el('button', { type: 'button', textContent: label, onclick: () => show(name) });
    if (name === current) b.setAttribute('aria-current', 'page');
    return b;
  };
  const list = $('commands');
  list.replaceChildren();
  const listed = new Set(GROUPS.flatMap(([, names]) => names));
  const groups = [...GROUPS, ['Other', [...commands.keys()].filter((n) => !listed.has(n))]];
  for (const [title, names] of groups) {
    const found = names.filter((n) => commands.has(n) && matches(n));
    if (found.length) list.append(el('h4', { textContent: title }), ...found.map((n) => button(n, n)));
  }
  list.append(el('h4', { textContent: 'Terminal' }), button(RAW, 'Type any command'),
    el('button', { type: 'button', textContent: 'Keyboard menu', onclick: () => launch({ menu: true }) }));
}

function draft() {
  return (drafts[current] ??= { values: {}, switches: [], workload: '', positional: '', raw: '' });
}

function field(label, help, input) {
  return el('label', { className: 'field' }, label, input, el('small', { textContent: help }));
}

function text(value, set, multiline, placeholder = '') {
  const input = el(multiline ? 'textarea' : 'input', { value, placeholder, spellcheck: false });
  input.oninput = () => { set(input.value); preview(); };
  return input;
}

function show(name) {
  current = name;
  const c = commands.get(name);
  const d = draft();
  const fields = $('fields');
  fields.replaceChildren();
  $('form-error').textContent = '';
  $('examples').hidden = !c?.examples.length;
  if (name === RAW) {
    $('title').textContent = 'Type any command';
    $('about').textContent = 'The same words you type after fast-anything in a terminal.';
    $('usage').textContent = 'fast-anything …';
    fields.append(field('Arguments', 'Quotes group words. Put -- before a workload command.',
      text(d.raw, (v) => { d.raw = v; }, false, 'scan --quick -- node bench.mjs')));
  } else {
    $('title').textContent = name;
    $('about').textContent = c.title;
    $('usage').textContent = 'fast-anything ' + c.usage;
    if (name === 'demo') {
      const select = el('select', {}, ...['', 'memory', 'speed', 'cpu', 'leaks', 'resources', 'matrix']
        .map((v) => el('option', { value: v, textContent: v || '(default)' })));
      select.value = d.positional;
      select.onchange = () => { d.positional = select.value; preview(); };
      fields.append(field('Example', 'A built-in example that runs in a copy.', select));
    }
    if (c.workload) {
      fields.append(field('Command to measure (after --)', 'For example: node bench.mjs',
        text(d.workload, (v) => { d.workload = v; }, false)));
    }
    for (const f of c.flags.filter((f) => f.name !== 'cwd')) {
      if (f.value) {
        fields.append(field(`--${f.name} ${f.value}`, f.help,
          text(d.values[f.name] ?? '', (v) => { d.values[f.name] = v; }, f.name === 'also')));
      } else {
        const box = el('input', { type: 'checkbox', checked: d.switches.includes(f.name) });
        box.onchange = () => {
          d.switches = d.switches.filter((s) => s !== f.name);
          if (box.checked) d.switches.push(f.name);
          preview();
        };
        fields.append(el('label', { className: 'field check' }, box, '--' + f.name,
          el('small', { textContent: f.help })));
      }
    }
    $('examples').querySelector('ul').replaceChildren(
      ...c.examples.map((e) => el('li', {}, el('code', { textContent: 'fast-anything ' + e }))));
  }
  nav();
  preview();
}

function request() {
  const d = draft();
  const form = {
    command: current, cwd: $('cwd').value, values: d.values, switches: d.switches,
    workload: d.workload, positional: d.positional,
  };
  return current === RAW ? { form, raw: d.raw } : { form };
}

const quoted = (args) => 'fast-anything ' + args.map((a) => (/[\s"']/.test(a) ? `"${a}"` : a)).join(' ');

let previewTurn = 0;
async function preview() {
  const turn = ++previewTurn;
  let line = '', error = '';
  try {
    line = quoted((await api('/api/preview', request())).args);
  } catch (e) {
    error = e.message;
  }
  if (turn !== previewTurn) return;
  $('preview').textContent = line;
  $('form-error').textContent = error;
}

function paint(pre, lines) {
  const atEnd = pre.scrollHeight - pre.scrollTop - pre.clientHeight < 40;
  pre.replaceChildren(...lines.flatMap((line) => [
    ...line.map((s) => {
      const span = el('span', { textContent: s.text });
      if (s.color) span.style.color = `rgb(${s.color.join(',')})`;
      if (s.bold) span.style.fontWeight = '700';
      return span;
    }),
    '\n',
  ]));
  if (atEnd) pre.scrollTop = pre.scrollHeight;
}

const plain = (lines) => lines.map((l) => l.map((s) => s.text).join('')).join('\n');
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

/** Run a command to the end without showing it, for the diff before apply. */
async function quietly(form, raw) {
  const { id } = await api('/api/run', { form, raw, confirmed: true });
  for (;;) {
    const state = await api(`/api/job/${id}?seen=0`);
    if (state.exit !== null) return state;
    await sleep(300);
  }
}

/** The command in an argument list, and the options that pick its patch. Options may come first. */
function typed(args) {
  const takesValue = new Set([...commands.values()].flatMap((c) => c.flags)
    .filter((f) => f.value).map((f) => '--' + f.name));
  const end = args.indexOf('--');
  const own = end < 0 ? args : args.slice(0, end);
  let name;
  const patch = [];
  for (let i = 0; i < own.length; i++) {
    const words = takesValue.has(own[i]) ? own.slice(i, i + 2) : [own[i]];
    if (!own[i].startsWith('-')) name ??= own[i];
    else if (/^--(cwd|session|attempt)(=|$)/.test(own[i])) patch.push(...words);
    i += words.length - 1;
  }
  return { name, patch };
}

/** Quote a word so that the server splits it back into the same word. */
const word = (text) => `"${text.replaceAll('"', `"'"'"`)}"`;

async function confirmRun(body, args) {
  const { name, patch } = typed(args);
  const c = commands.get(name);
  $('confirm-args').textContent = quoted(args);
  $('confirm-note').textContent = name === 'apply'
    ? 'This changes files in your project. Review the diff below.'
    : name === 'undo' ? 'This restores files changed by an earlier apply.'
    : c?.impact === 'run' || body.raw !== undefined
      ? 'Project code runs with the permissions of this server. Use trusted projects.' : '';
  const diff = $('confirm-diff');
  diff.hidden = true;
  $('confirm-yes').disabled = false;
  if (name === 'apply') {
    const { lines, exit } = await quietly(body.form, ['diff', ...patch.map(word)].join(' '));
    paint(diff, lines);
    diff.hidden = false;
    if (exit !== 0) {
      $('confirm-yes').disabled = true;
      $('confirm-note').textContent = 'The diff failed, so this command cannot run. The message is below.';
    }
  }
  const dialog = $('confirm');
  dialog.returnValue = 'no';
  dialog.showModal();
  await new Promise((done) => dialog.addEventListener('close', done, { once: true }));
  return dialog.returnValue === 'yes';
}

async function launch(body) {
  body.form ??= { command: current, cwd: $('cwd').value };
  localStorage.setItem('cwd', $('cwd').value);
  $('form-error').textContent = '';
  try {
    if (!body.menu) {
      const { args, confirm } = await api('/api/preview', body);
      if (confirm) {
        if (!(await confirmRun(body, args))) return;
        body.confirmed = true;
      }
    }
    const { id, args } = await api('/api/run', body);
    follow(id, body.menu ? 'keyboard menu' : quoted(args));
  } catch (error) {
    $('form-error').textContent = error.message;
  }
}

const EXITS = {
  0: 'Done', 1: 'Error', 3: 'No verified change, or a limit was not met', 130: 'Cancelled',
};

async function follow(id, label) {
  job = id;
  let seen = 0;
  const running = (on) => { $('cancel').disabled = $('kill').disabled = !on; };
  running(true);
  $('links').replaceChildren();
  $('screen').textContent = '';
  $('screen').focus();
  listJobs().catch(() => {});
  while (job === id) {
    const state = await api(`/api/job/${id}?seen=${seen}`).catch((e) => ({ error: e.message }));
    if (job !== id) return;
    if (state.error) { $('status').textContent = state.error; break; }
    seen = state.revision;
    if (state.lines) paint($('screen'), state.lines);
    if (state.exit !== null) {
      $('status').textContent = `${EXITS[state.exit] ?? 'Exit ' + state.exit} · ${label}`;
      links(plain(state.lines));
      listJobs().catch(() => {});
      break;
    }
    $('status').textContent = 'Running · ' + label;
    await sleep(350);
  }
  if (job === id) running(false);
}

/** Buttons for report files named in the output. */
function links(output) {
  // Long paths wrap over two lines, so search the text with line breaks removed.
  const joined = output.replace(/\n\s*/g, '');
  const found = new Set(joined.match(
    /(?:[A-Za-z]:\\|~[\\/]|\/)[^\s"'<>|]*?(?:report\.html|studio\.html|report\.json|PROOF\.md)/g) ?? []);
  $('links').replaceChildren(...[...found].map((path) => el('a', {
    href: '/api/report?path=' + encodeURIComponent(path), target: '_blank', rel: 'noopener',
    textContent: 'Open ' + path.split(/[\\/]/).pop(),
  })));
}

const KEYS = {
  Enter: '\r', Escape: '\x1b', Backspace: '\x7f', Tab: '\t',
  ArrowUp: '\x1b[A', ArrowDown: '\x1b[B', ArrowRight: '\x1b[C', ArrowLeft: '\x1b[D',
  Home: '\x1b[H', End: '\x1b[F', PageUp: '\x1b[5~', PageDown: '\x1b[6~',
};
$('screen').addEventListener('keydown', (event) => {
  if (job === null || $('cancel').disabled || event.metaKey || event.altKey) return;
  let keys = KEYS[event.key];
  if (event.ctrlKey) {
    // Ctrl+C with a selection copies text, as in Windows Terminal.
    if (event.key === 'c' && String(getSelection())) return;
    keys = /^[a-z]$/i.test(event.key)
      ? String.fromCharCode(event.key.toLowerCase().charCodeAt(0) - 96) : undefined;
  } else if (!keys && event.key.length === 1) keys = event.key;
  if (keys === undefined) return;
  event.preventDefault();
  api(`/api/job/${job}/keys`, { keys }).catch(() => {});
});

$('form').onsubmit = (event) => { event.preventDefault(); launch(request()); };
$('search').oninput = nav;
$('cwd').oninput = preview;
$('cancel').onclick = () => api(`/api/job/${job}/cancel`, {});
$('kill').onclick = () => api(`/api/job/${job}/kill`, {});
$('signout').onclick = async () => { await api('/api/logout', {}); location.reload(); };

async function browse(path) {
  const data = await api('/api/folders?path=' + encodeURIComponent(path));
  $('picker-path').textContent = data.path;
  const row = (label, target) => el('li', {}, el('button', {
    type: 'button', textContent: label, onclick: () => browse(target),
  }));
  $('picker-list').replaceChildren(
    ...(data.parent ? [row('.. (up)', data.parent)] : []),
    ...data.folders.map((f) => row(f.name, f.path)));
}
$('browse').onclick = async () => {
  await browse($('cwd').value).catch(() => browse(''));
  $('picker').returnValue = 'no';
  $('picker').showModal();
};
$('picker').addEventListener('close', () => {
  if ($('picker').returnValue !== 'yes') return;
  $('cwd').value = $('picker-path').textContent;
  preview();
});

start().catch((error) => { document.body.textContent = error.message; });
