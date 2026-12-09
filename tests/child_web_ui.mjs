import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { flush } from './support/fake-dom.mjs';
import { asset, browser, component, emptyComponents, emptyPolicy, findButton, html, policyRead, scripts, status, strings } from './support/child-web-ui.mjs';

test('account_menu_lists_settings_and_stop', async () => {
  const ui = await browser(({ path, body }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/policy') return [200, policyRead()];
    if (path === '/api/status') return [200, status];
    assert.equal(path, '/api/action');
    assert.deepEqual(body, { restart: false, interrupt: false });
    return [200, { message: 'Stopping Kotoyose Child.' }];
  });
  await flush();
  const get = (id) => ui.elements.get(id);
  const account = get('account-button');
  assert.equal(ui.visible('account-menu'), false);
  account.onclick();
  assert.equal(account.getAttribute('aria-expanded'), 'true');
  assert.deepEqual(get('account-menu').all('button').filter(({ hidden }) => !hidden)
    .map(({ textContent }) => textContent), ['Settings', 'Stop app']);
  await get('menu-settings').fire('click');
  assert.equal(ui.visible('settings'), true);
  assert.equal(get('settings-title').textContent, 'Connection');
  assert.equal(account.getAttribute('aria-expanded'), 'false');
  await get('settings-back').fire('click');
  assert.equal(ui.visible('overview'), true);
  account.onclick();
  await get('menu-stop').onclick({ currentTarget: get('menu-stop') });
  assert.equal(get('action-message').textContent, 'Stopping Kotoyose Child.');
  assert.equal(account.disabled, true);
});

test('account menu Escape works with focus outside and only while open', async () => {
  const ui = await browser(({ path }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/policy') return [200, policyRead()];
    assert.equal(path, '/api/status');
    return [200, status];
  });
  await flush();
  const account = ui.elements.get('account-button');
  document.body.focus();
  account.onclick();
  let prevented = 0;
  const escape = () => document.fire('keydown', {
    target: document.activeElement, key: 'Escape',
    preventDefault() { prevented += 1; },
    stopPropagation() { this.stopped = true; },
  });
  await escape();
  assert.equal(prevented, 1);
  assert.equal(ui.visible('account-menu'), false);
  assert.equal(document.activeElement, account);
  await escape();
  assert.equal(prevented, 1);
});

test('restart_to_update_when_restart_needed', async () => {
  const offer = { version: '1.2.1', build_id: 'test-build', sha256: 'digest', size: 100 };
  let needsRestart = false;
  let update = { offer, phase: 'idle' };
  const ui = await browser(({ path, body }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/policy') return [200, policyRead()];
    if (path === '/api/action') {
      assert.deepEqual(body, { restart: true, interrupt: false });
      return [200, { message: 'Restarting.' }];
    }
    assert.equal(path, '/api/status');
    return [200, { ...status, can_update: true, restart_needed: needsRestart, update }];
  });
  await flush();
  ui.elements.get('account-button').onclick();
  const restart = ui.elements.get('menu-restart-update');
  assert.equal(ui.visible('menu-restart-update'), false);
  needsRestart = true;
  update = { offer, phase: 'deferred' };
  await ui.intervals.values().next().value.callback();
  assert.equal(ui.visible('menu-restart-update'), true);
  assert.equal(restart.textContent, 'Restart to update');
  update = { offer: null, phase: 'idle' };
  await ui.intervals.values().next().value.callback();
  assert.equal(ui.visible('menu-restart-update'), true);
  await restart.onclick({ currentTarget: restart });
  assert.equal(ui.requests.filter(({ path }) => path === '/api/action').length, 1);
  assert.equal(ui.requests.some(({ path }) => path === '/api/update'), false);
  assert.equal(ui.elements.get('account-button').disabled, true);
});

test('active updates hide both restart actions even when a restart is needed', async () => {
  for (const phase of ['downloading', 'verifying', 'waiting', 'installing']) {
    const offer = { version: '1.2.1', sha256: 'digest', size: 100 };
    const ui = await browser(({ path }) => {
      if (path === '/api/session') return [200, { token: 'session-token' }];
      if (path === '/api/components') return [200, emptyComponents];
      if (path === '/api/policy') return [200, policyRead()];
      if (path === '/api/update') return [200, new ReadableStream({ start(controller) { controller.close(); } })];
      assert.equal(path, '/api/status');
      return [200, { ...status, can_update: true, restart_needed: true, update: { offer, phase } }];
    });
    await flush();
    ui.elements.get('account-button').onclick();
    assert.equal(ui.visible('menu-restart-update'), false, phase);
    assert.equal(ui.visible('overview-update'), false, phase);
  }
});

test('settings_sections_show_only_their_controls', async () => {
  const ui = await browser(({ path }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/status') return [200, status];
    if (path === '/api/settings') return [200, { revision: 'settings', autostart: true }];
    if (path === '/api/policy') return [200, policyRead()];
    if (path === '/api/logs') return [200, []];
    assert.equal(path, '/api/host-mcp');
    return [200, { enabled: true, catalog: { offers: [] }, approved: {} }];
  });
  await flush();
  const sections = [
    ['connection', 'Connection', 'settings-connection-card'],
    ['updates', 'Updates', 'update-card'],
    ['startup', 'Startup', 'idle-form', 'autostart-form'],
    ['sandbox', 'Sandbox', 'codex-sandbox'],
    ['folders', 'Workspaces', 'roots'],
    ['local-llms', 'Local LLMs', 'local-llm'],
    ['mcp', 'MCP servers', 'mcp-list', 'mcp'],
    ['session-history', 'Session history', 'session-import-sources', 'session-import-origin-hint'],
    ['logs', 'Logs', 'log-panel'],
  ];
  const controls = sections.flatMap(([, , ...ids]) => ids);
  for (const [section, title, ...visibleIds] of sections) {
    await ui.select(['folders', 'mcp'].includes(section) ? section : 'settings/' + section);
    await flush();
    assert.equal(ui.elements.get('settings-title').textContent, title);
    assert.ok(ui.elements.get('settings-lead').textContent.length > 0);
    assert.deepEqual(controls.filter(ui.visible), visibleIds, title);
    assert.equal(ui.visible('save-policy'), sections.slice(3, 8).some(([key]) => key === section));
  }
});

test('policy_sections_share_one_save_and_revision', async () => {
  let revision = 'one';
  let policy = emptyPolicy;
  const writes = [];
  const ui = await browser(({ path, method, body }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/status') return [200, status];
    assert.equal(path, '/api/policy');
    if (method === 'GET') return [200, policyRead(policy, revision)];
    writes.push(body);
    policy = body.policy;
    revision += '-saved';
    return [200, { revision, warnings: [] }];
  });
  await flush();
  const get = (id) => ui.elements.get(id);
  const save = get('save-policy');
  const form = get('policy-form');
  const readCount = () => ui.requests.filter(({ path, method }) => path === '/api/policy' && method === 'GET').length;
  const startupReads = readCount();
  assert.equal(save.getAttribute('form'), form.id);
  await ui.select('settings/sandbox');
  await flush();
  assert.equal(save.disabled, true);
  get('codex-sandbox').value = 'read-only';
  await form.fire('change');
  assert.equal(save.disabled, false);
  assert.equal(ui.visible('policy-unsaved'), true);
  await ui.select('folders');
  assert.equal(ui.visible('policy-unsaved'), true);
  await get('roots').all('button')[0].fire('click');
  get('roots').all('input')[0].value = '/workspace';
  await ui.select('settings/session-history');
  get('session-import-origin-hint').value = 'work';
  await form.fire('change');
  await form.onsubmit({ preventDefault() {} });
  assert.equal(writes[0].revision, 'one');
  assert.equal(writes[0].policy.codex_sandbox_max, 'read-only');
  assert.deepEqual(writes[0].policy.workspace_roots, ['/workspace']);
  assert.equal(writes[0].policy.session_import_origin_hint, 'work');
  assert.equal(ui.visible('policy-unsaved'), false);

  await ui.select('settings/sandbox');
  get('codex-sandbox').value = 'workspace-write';
  await form.fire('change');
  await form.onsubmit({ preventDefault() {} });
  assert.equal(writes[1].revision, 'one-saved');
  assert.equal(readCount() - startupReads, 1);
});

test('closed_session_disables_every_control', async () => {
  let open = true;
  const ui = await browser(({ path }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/components') return [200, component];
    if (path === '/api/status') return open ? [200, status] : [401, {}];
    if (path === '/api/policy') return [200, policyRead({ ...emptyPolicy, workspace_roots: ['/workspace'] })];
    if (path === '/api/login/status/claude') return [200, { state: 'logged_in' }];
    assert.fail(path);
  });
  await flush();
  await ui.select('folders');
  await flush();
  const get = (id) => ui.elements.get(id);
  get('account-button').onclick();
  const button = ui.providerButton('Claude Code');
  assert.equal(button.disabled, false);
  open = false;
  await ui.intervals.values().next().value.callback();
  assert.equal(ui.visible('closed'), true);
  assert.equal(button.disabled, true);
  assert.equal(ui.visible('account-menu'), false);
  assert.equal(ui.intervals.size, 0);
  for (const id of ['sidebar', 'overview', 'providers', 'settings']) {
    for (const tag of ['button', 'input', 'select', 'textarea']) {
      assert.ok(get(id).all(tag).every(({ disabled }) => disabled), `${id} ${tag}`);
    }
  }
  assert.ok(get('settings').all('summary').every(({ inert }) => inert));
  await ui.showOverview();
  assert.equal(ui.visible('settings'), true);
});

test('a visible policy section heartbeats every minute and stops when hidden or closed', async () => {
  let sessionOpen = true;
  const ui = await browser(({ path }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/policy') {
      return [200, { revision: 'original', policy: emptyPolicy, available_adapters: [], warnings: [] }];
    }
    assert.equal(path, '/api/status');
    return sessionOpen ? [200, status] : [401, {}];
  });
  await flush();
  assert.equal(ui.location.hash, '');
  assert.deepEqual(ui.requests[0], {
    path: '/api/session', method: 'POST', authorization: undefined,
    credentials: 'omit', body: { code: 'open-code' },
  });
  ui.select('folders');
  await flush();
  ui.elements.get('policy-form').fire('input');
  const policyReads = ui.requests.filter(({ path }) => path === '/api/policy').length;
  const [interval] = ui.intervals.values();
  assert.equal(interval.milliseconds, 60_000);
  await interval.callback();
  assert.deepEqual(ui.requests.at(-1), {
    path: '/api/status', method: 'GET', authorization: 'Bearer session-token',
    credentials: 'omit', body: undefined,
  });
  assert.equal(ui.requests.filter(({ path }) => path === '/api/policy').length, policyReads);

  ui.visibility('hidden');
  assert.equal(ui.intervals.size, 0);
  ui.visibility('visible');
  await flush();
  assert.equal(ui.intervals.size, 1);
  sessionOpen = false;
  await ui.intervals.values().next().value.callback();
  assert.equal(ui.intervals.size, 0);
  assert.equal(ui.elements.get('closed').hidden, false);
  ui.visibility('visible');
  assert.equal(ui.intervals.size, 0);
});

test('a broken policy shows its error and allows a fresh save using its revision', async () => {
  const ui = await browser(({ path, method }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/status') return [200, status];
    assert.equal(path, '/api/policy');
    return method === 'GET'
      ? [200, {
        error: 'Invalid policy file',
        revision: 'broken-file-revision',
        policy: emptyPolicy,
        available_adapters: [],
        warnings: [],
      }]
      : [200, { revision: 'repaired-file-revision', warnings: ['Drive root warning'] }];
  });
  await flush();
  ui.select('folders');
  await flush();
  assert.equal(ui.elements.get('policy-load-error').textContent, 'Invalid policy file');
  assert.equal(ui.elements.get('policy-inputs').disabled, false);
  ui.elements.get('policy-form').onsubmit({ preventDefault() {} });
  await flush();
  assert.deepEqual(ui.requests.at(-1).body, {
    revision: 'broken-file-revision', policy: emptyPolicy,
  });
  assert.equal(ui.elements.get('policy-load-error').textContent, '');
  assert.equal(ui.elements.get('policy-warnings').textContent, 'Drive root warning');
});

test('Workspace editors send the exact legacy policy request body', async () => {
  const mcp = { command: 'old', description: null, args: ['old', 'old'], env: { A: '', B: '', C: '', D: '' },
    headers: { Accept: 'application/json' } };
  const policy = { ...emptyPolicy, workspace_roots: ['/old'], mcp: { tool: mcp },
    local_llm: { ollama: { url: 'http://localhost:8000/v1', models: ['old'] } } };
  const ui = await browser(({ path, method }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/status') return [200, status];
    assert.equal(path, '/api/policy');
    return method === 'GET' ? [200, policyRead(policy)] : [200, { revision: 'saved', warnings: [] }];
  });
  await flush();
  ui.select('folders');
  await flush();
  const fill = (id, values) => {
    const inputs = ui.elements.get(id).all('input');
    assert.equal(inputs.length, values.length);
    values.forEach((value, index) => { inputs[index].value = value; });
  };
  fill('roots', ['/work dir']);
  fill('mcp', ['tool', '', 'node', '', '--flag', ' KEY ', 'secret:literal', '__proto__', '***', 'EMPTY', '', '', 'blank']);
  fill('local-llm', ['ollama', 'http://localhost:11434/v1', 'qwen3:4b']);
  ui.elements.get('policy-form').onsubmit({ preventDefault() {} });
  await flush();
  const legacyPolicy = {
    ...policy,
    workspace_roots: ['/work dir'],
    mcp: { tool: { ...mcp, command: 'node', args: ['', '--flag'],
      env: { ' KEY ': 'secret:literal', ['__proto__']: '***', EMPTY: '', '': 'blank' } } },
    local_llm: { ollama: { url: 'http://localhost:11434/v1', models: ['qwen3:4b'] } },
  };
  assert.deepEqual(ui.policyBodies, [JSON.stringify({ revision: 'original', policy: legacyPolicy })]);
});

test('leaving_unsaved_policy_asks', async () => {
  const ui = await browser(({ path }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/status') return [200, status];
    assert.equal(path, '/api/policy');
    return [200, policyRead()];
  });
  await flush();
  ui.select('folders');
  await flush();
  const roots = ui.elements.get('roots');
  await roots.all('button')[0].fire('click');
  await flush();
  const [draft] = roots.all('input');
  draft.value = '/draft';
  const before = ui.requests.length;
  for (const action of [ui.elements.get('reload-policy').onclick, () => ui.select('overview')]) {
    const pending = action();
    await ui.answerDialog(false);
    await pending;
    assert.equal(ui.requests.length, before);
    assert.equal(ui.elements.get('settings').hidden, false);
    assert.equal(ui.current(), 'folders');
    assert.equal(roots.all('input')[0].value, '/draft');
  }
  const stop = ui.elements.get('menu-stop');
  const stopping = stop.onclick({ currentTarget: stop });
  await ui.answerDialog(false);
  await stopping;
  assert.equal(roots.all('input')[0].value, '/draft');
  assert.equal(ui.requests.length, before);
  const leaving = ui.select('overview');
  await ui.answerDialog(true);
  await leaving;
  assert.equal(ui.elements.get('settings').hidden, true);
  assert.equal(roots.all('input').length, 0);
});

test('Workspace edits and clears the Local LLM allowlist', async () => {
  const local = { url: 'http://127.0.0.1:11434/v1', models: ['qwen3:4b'] };
  const ui = await browser(({ path, method }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/status') return [200, status];
    assert.equal(path, '/api/policy');
    return method === 'GET'
      ? [200, { revision: 'one', policy: { ...emptyPolicy, local_llm: { ollama: local } }, available_adapters: [], warnings: [] }]
      : [200, { revision: 'two', warnings: [] }];
  });
  await flush();
  ui.select('settings/local-llms');
  await flush();
  const list = ui.elements.get('local-llm');
  const [existing] = list.children;
  assert.deepEqual(existing.all('input').map((input) => input.value),
    ['ollama', local.url, 'qwen3:4b']);
  existing.children[1].fire('click');
  ui.elements.get('add-local-llm').onclick();
  const [id, url, model] = list.all('input');
  id.value = 'studio';
  url.value = 'http://[::1]:1234/v1';
  model.value = 'loaded-model';
  const save = () => ui.elements.get('policy-form').onsubmit({ preventDefault() {} });
  save();
  await flush();
  assert.deepEqual(ui.requests.at(-1).body.policy.local_llm,
    { studio: { url: url.value, models: [model.value] } });
  list.children[0].children[1].fire('click');
  save();
  await flush();
  assert.deepEqual(ui.requests.at(-1).body.policy.local_llm, {});
});


test('overview_shows_connection_warnings_and_enrollment', async () => {
  let current = { ...status, enrolled: false, link: { connection: 'unregistered' } };
  const ui = await browser(({ path }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/policy') return [200, policyRead()];
    assert.equal(path, '/api/status');
    return [200, current];
  });
  const get = (id) => ui.elements.get(id);
  await flush();
  assert.equal(get('overview').hidden, false);
  assert.equal(get('connection-enrollment').hidden, false);
  assert.equal(get('enrollment-reason').hidden, true);
  assert.equal(get('enroll-submit').textContent, 'Enroll');
  assert.equal(get('connection-card').hidden, true);
  assert.equal(get('connection-state').textContent, 'Not enrolled');
  assert.equal(get('connection-dot').className, 'dot');
  assert.equal(get('account-name').textContent, 'Not enrolled');
  assert.equal(get('re-enroll').hidden, true);

  current = { ...status, runner_bytes: 5 * 1048576, link: {
    ...status.link, host: 'desktop.example:9443', host_version: 'host-test', runner: true,
  } };
  const poll = () => ui.intervals.values().next().value.callback();
  await poll();
  assert.equal(get('overview').hidden, false);
  assert.equal(get('connection-state').textContent, 'Connected to desktop.example:9443');
  assert.equal(get('connection-state').getAttribute('title'), 'Connected to desktop.example:9443');
  assert.equal(get('connection-dot').className, 'dot positive');
  assert.equal(get('account-name').textContent, 'test-desktop');
  assert.equal(get('account-tile').textContent, 'T');
  assert.equal(get('account-menu-name').textContent, 'test-desktop');
  assert.equal(get('account-version').textContent, 'Child vtest · Host desktop.example:9443');
  assert.equal(get('connection-enrollment').hidden, true);
  assert.equal(get('connection-card').hidden, true);
  assert.equal(get('settings-connection-summary').textContent, 'Connected · desktop.example:9443');
  assert.equal(get('versions').textContent, 'Child vtest · Host vhost-test');
  assert.equal(get('memory').textContent, '5.0 MiB');
  assert.equal(get('last-error').hidden, true);
  assert.equal(get('re-enroll').hidden, false);
  assert.equal(get('enroll-form').parentElement, get('settings-enrollment'));

  current = { ...status, link: { connection: 'waiting', error: 'Host is offline.' } };
  await poll();
  assert.equal(get('connection-state').textContent, 'Reconnecting');
  assert.equal(get('connection-dot').className, 'dot warning');
  assert.equal(get('connection-card').hidden, false);
  assert.equal(get('last-error').textContent, 'Host is offline.');

  current = { ...status, link: { connection: 'stopped', error: 'child revoked' } };
  ui.showProviders();
  await poll();
  assert.equal(get('overview').hidden, false);
  assert.equal(get('connection-state').textContent, 'Not connected');
  assert.equal(get('connection-dot').className, 'dot negative');
  assert.equal(get('connection-enrollment').hidden, false);
  assert.equal(get('connection-card').hidden, true);
  assert.equal(get('re-enroll').hidden, true);
  assert.equal(get('enrollment-reason').hidden, false);
  assert.equal(get('enrollment-reason').textContent, 'child revoked');
  assert.equal(get('enrollment-reason').querySelector('p').getAttribute('role'), 'alert');
  assert.equal(get('enroll-submit').textContent, 'Enroll again');
  assert.equal(get('overview-enrollment-title').textContent, 'Not connected');
  assert.equal(get('overview-enrollment-detail').textContent, 'Enroll this child to connect to a host and run turns.');
  assert.equal(get('overview-connection').textContent, 'Enroll');
  get('overview-connection').onclick();
  assert.equal(document.activeElement, get('child-name'));
  assert.equal(ui.visible('overview'), true);
  assert.equal(get('enroll-form').parentElement, get('connection-enrollment'));
  assert.match(html, /id="enrollment-reason"[^>]*>[\s\S]*?<form id="enroll-form"/);
});

test('initial landing is Overview for every link state', async () => {
  for (const connection of ['connected', 'trying', 'waiting', 'stopped']) {
    const ui = await browser(({ path }) => {
      if (path === '/api/session') return [200, { token: 'session-token' }];
      if (path === '/api/status') return [200, { ...status, link: { ...status.link, connection } }];
      if (path === '/api/policy') return [200, policyRead()];
      if (path === '/api/components') return [200, emptyComponents];
      assert.fail(path);
    });
    await flush();
    const stopped = connection === 'stopped';
    assert.equal(ui.elements.get('providers').hidden, true, connection);
    assert.equal(ui.elements.get('overview').hidden, false, connection);
    assert.equal(ui.elements.get('connection-enrollment').hidden, !stopped, connection);
  }
});

test('status recovery keeps the selected page and new enrollment needs open Overview', async () => {
  const stopped = { ...status, link: { connection: 'stopped' } };
  let current = status;
  const ui = await browser(({ path }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, current];
    if (path === '/api/policy') return [200, policyRead()];
    if (path === '/api/components') return [200, emptyComponents];
    assert.fail(path);
  });
  const poll = async () => {
    await ui.intervals.values().next().value.callback();
    await flush();
  };
  const visible = (page) => !ui.elements.get(page).hidden;

  await flush();
  ui.select('folders');
  current = stopped;
  await poll();
  assert.equal(visible('overview'), true);

  current = status;
  await poll();
  assert.equal(visible('overview'), true);
  assert.equal(ui.elements.get('connection-enrollment').hidden, true);

  current = stopped;
  await poll();
  ui.select('folders');
  await poll();
  assert.equal(visible('settings'), true);

  current = status;
  await poll();
  assert.equal(visible('settings'), true);
});

test('successful enrollment hides the enrollment form and updates the connection state', async () => {
  let enrolled = false;
  const ui = await browser(({ path, body }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') {
      return [200, enrolled ? status : { ...status, enrolled: false, link: { connection: 'unregistered' } }];
    }
    if (path === '/api/policy') return [200, policyRead()];
    if (path === '/api/components') return [200, emptyComponents];
    assert.equal(path, '/api/enroll');
    if (body.code === 'invalid') return [400, { error: 'Invalid code' }];
    assert.equal(body.code, 'valid');
    enrolled = true;
    return [200, { message: 'Enrolled' }];
  });
  const get = (id) => ui.elements.get(id);
  const submit = async (code) => {
    get('enroll-code').value = code;
    get('enroll-form').onsubmit({ preventDefault() {}, submitter: get('enroll-submit') });
    await flush();
  };

  await flush();
  await submit('invalid');
  assert.equal(get('overview').hidden, false);
  assert.equal(get('enroll-message').textContent, 'Invalid code');
  await submit('valid');
  assert.equal(get('overview').hidden, false);
  assert.equal(get('providers').hidden, true);
  assert.equal(get('connection-enrollment').hidden, true);
  assert.equal(get('connection-state').textContent, 'Connected');
  assert.equal(get('overview-enrollment').hidden, true);
  assert.equal(get('enroll-code').value, '');
});

test('Settings fetches logs on demand and exposes the Windows repair log folder', async () => {
  const line = '2026-11-23 0:00:00 +00:00:00 connection stopped: child revoked';
  const ui = await browser(({ path, method }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/policy') return [200, policyRead()];
    if (path === '/api/settings') return [200, { revision: 'test', autostart: null, can_open_logs: true }];
    if (path === '/api/open-logs') {
      assert.equal(method, 'POST');
      return [200, {}];
    }
    assert.equal(path, '/api/logs');
    return [200, [line]];
  });
  await flush();
  ui.select('settings/logs');
  await flush();
  assert.equal(ui.elements.get('log-panel').open, true);
  assert.equal(ui.requests.filter(({ path }) => path === '/api/logs').length, 1);
  assert.equal(ui.elements.get('logs').textContent, line);
  assert.equal(ui.elements.get('repair-log-hint').hidden, false);
  const openFolder = ui.elements.get('open-logs');
  assert.equal(openFolder.hidden, false);
  await openFolder.onclick({ currentTarget: openFolder });
  assert.equal(ui.requests.at(-1).path, '/api/open-logs');
});

test('opening Logs clears the shared message once and keeps a load error', async () => {
  let finishSettings;
  const ui = await browser(({ path }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/policy') return [200, policyRead()];
    if (path === '/api/settings') return new Promise((resolve) => { finishSettings = resolve; });
    assert.equal(path, '/api/logs');
    return [500, { error: 'Could not load logs.' }];
  });
  await flush();
  const message = ui.elements.get('logs-message');
  const toggle = message.toggleAttribute;
  let resets = 0;
  message.toggleAttribute = (name, enabled) => {
    if (name === 'data-error' && !enabled) resets += 1;
    toggle(name, enabled);
  };
  await ui.select('settings/logs');
  await flush();
  assert.equal(resets, 1);
  assert.equal(message.textContent, 'Could not load logs.');
  finishSettings([200, { revision: 'test', autostart: null, can_open_logs: true }]);
  await flush();
  assert.equal(message.textContent, 'Could not load logs.');
  assert.equal(ui.elements.get('open-logs').hidden, false);
});

test('Workspace approves and revokes the reviewed host MCP version', async () => {
  const fingerprint = 'a'.repeat(64);
  const version = 'b'.repeat(64);
  let approved = {};
  const ui = await browser(({ path, method, body }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/policy') return [200, policyRead()];
    assert.equal(path, '/api/host-mcp');
    if (method === 'POST') {
      assert.deepEqual(body, { fingerprint, name: 'search', version, approve: !approved.search });
      approved = body.approve ? { search: version } : {};
      return [200, { saved: true }];
    }
    return [200, { enabled: true, approved, catalog: {
      fingerprint, offers: [{ name: 'search', description: 'Search documents', tools: ['lookup'], version }],
    } }];
  });
  await flush();
  ui.select('mcp');
  await flush();
  assert.equal(ui.visible('host-mcp-offers'), true);
  const button = () => ui.elements.get('host-mcp-offers').all('button')[0];
  assert.equal(button().textContent, 'Approve this version');
  button().fire('click');
  await flush();
  assert.equal(button().textContent, 'Revoke approval');
  button().fire('click');
  await flush();
  assert.equal(button().textContent, 'Approve this version');
});

const mcpFixture = async ({ policy = emptyPolicy, host = { enabled: false }, posts = [] } = {}) => {
  const ui = await browser(({ path, method, body }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/policy') return method === 'GET' ? [200, policyRead(policy)] : [200, { revision: 'saved', warnings: [] }];
    assert.equal(path, '/api/host-mcp');
    if (method === 'POST') {
      posts.push(body);
      return [200, { saved: true }];
    }
    return [200, host];
  });
  await flush();
  await ui.select('mcp');
  await flush();
  return ui;
};
const mcpEntries = (ui) => ui.elements.get('mcp-list').all('button').filter((node) => node.className === 'mcp-list-button');
const mcpNames = (ui) => mcpEntries(ui).map((node) => node.all('span')[0].textContent);
const mcpEditor = (ui) => ui.elements.get('mcp').all('fieldset').find((node) => !node.hidden);

test('MCP servers list local entries and host offers beside one editor', async () => {
  const fingerprint = 'a'.repeat(64);
  const version = 'b'.repeat(64);
  const policy = { ...emptyPolicy, mcp: {
    alpha: { command: 'node', args: [], env: {} },
    beta: { command: 'python', args: ['-m', 'beta'], env: {}, description: 'Beta tool' },
  } };
  const ui = await mcpFixture({ policy, host: {
    enabled: true, approved: {}, catalog: { fingerprint, offers: [{ name: 'search', description: 'Search docs', tools: ['lookup'], version }] },
  } });
  const headings = ui.elements.get('mcp-list').all('h3').map(({ textContent }) => textContent);
  assert.deepEqual(headings, ['On this child', 'From the host']);
  assert.deepEqual(mcpNames(ui), ['alpha', 'beta', 'search']);
  assert.equal(mcpEntries(ui)[0].getAttribute('aria-current'), 'true');
  assert.deepEqual(mcpEditor(ui).all('div').filter((node) => node.className === 'prop-label').map(({ textContent }) => textContent),
    ['Name', 'Description', 'Command', 'Arguments', 'Environment']);
  assert.equal(ui.visible('host-mcp-offers'), false);
  await mcpEntries(ui)[1].fire('click');
  assert.equal(mcpEditor(ui).all('input')[0].value, 'beta');
  assert.equal(mcpEditor(ui).all('input')[1].value, 'Beta tool');
  assert.equal(mcpEntries(ui)[1].getAttribute('aria-current'), 'true');
  await mcpEntries(ui)[2].fire('click');
  assert.equal(mcpEditor(ui), undefined);
  assert.equal(ui.visible('host-mcp-offers'), true);
  assert.match(ui.elements.get('host-mcp-offers').textContent, /Search docs/);
});

test('the MCP editor pane shows a hint and a create action while nothing exists', async () => {
  const ui = await mcpFixture();
  assert.equal(ui.visible('mcp-placeholder'), true);
  assert.equal(ui.elements.get('mcp-placeholder-text').textContent, 'No MCP servers yet.');
  assert.equal(ui.visible('add-mcp-empty'), true);
  assert.equal(ui.visible('add-mcp'), true);
  assert.equal(ui.visible('policy-hint'), true);
  ui.elements.get('add-mcp-empty').onclick();
  assert.equal(mcpEntries(ui).length, 1);
  assert.equal(ui.visible('mcp-placeholder'), false);
  for (const page of ['folders', 'settings/sandbox']) {
    await ui.select(page);
    await flush();
    assert.equal(ui.visible('add-mcp'), false, page);
  }
});

test('the MCP editor pane returns to the empty hint after the last entry is removed', async () => {
  const ui = await mcpFixture({ policy: { ...emptyPolicy, mcp: { alpha: { command: 'node', args: [], env: {} } } } });
  assert.equal(ui.visible('mcp-placeholder'), false);
  await mcpEditor(ui).all('button').filter((node) => node.textContent === 'Remove').at(-1).fire('click');
  assert.equal(ui.visible('mcp-placeholder'), true);
  assert.equal(ui.elements.get('mcp-placeholder-text').textContent, 'No MCP servers yet.');
});

test('the From the host group appears only while host MCP is enabled', async () => {
  const ui = await mcpFixture({ policy: { ...emptyPolicy, mcp: { alpha: { command: 'node', args: [], env: {} } } } });
  assert.deepEqual(ui.elements.get('mcp-list').all('h3').map(({ textContent }) => textContent), ['On this child']);
  assert.deepEqual(mcpNames(ui), ['alpha']);
});

test('New MCP server adds an entry and selects it under the name typed', async () => {
  const ui = await mcpFixture();
  assert.equal(ui.elements.get('add-mcp').textContent, 'New MCP server');
  ui.elements.get('add-mcp').onclick();
  const [name, , command] = mcpEditor(ui).all('input');
  assert.equal(mcpEntries(ui).length, 1);
  name.value = 'docs';
  await name.fire('input');
  assert.deepEqual(mcpNames(ui), ['docs']);
  assert.equal(mcpEntries(ui)[0].getAttribute('aria-current'), 'true');
  command.value = 'npx';
  assert.equal(ui.elements.get('policy-unsaved').hidden, false);
});

test('Remove one of three, edit another, add one, and Save keeps every remaining entry', async () => {
  const policy = { ...emptyPolicy, workspace_roots: ['/work'], mcp: {
    one: { command: 'node', args: [], env: {} },
    two: { command: 'npm', args: ['run'], env: { A: '1' } },
    three: { command: 'python', args: [], env: {} },
  } };
  const ui = await mcpFixture({ policy });
  await mcpEntries(ui)[0].fire('click');
  await mcpEditor(ui).all('button').filter((node) => node.textContent === 'Remove').at(-1).fire('click');
  assert.deepEqual(mcpNames(ui), ['two', 'three']);
  await mcpEntries(ui)[1].fire('click');
  mcpEditor(ui).all('input')[2].value = 'py';
  ui.elements.get('add-mcp').onclick();
  const added = mcpEditor(ui).all('input');
  added[0].value = 'four';
  added[2].value = 'node';
  await ui.elements.get('policy-form').onsubmit({ preventDefault() {} });
  await flush();
  assert.equal(ui.policyBodies.length, 1);
  const saved = JSON.parse(ui.policyBodies[0]).policy.mcp;
  assert.deepEqual(Object.keys(saved), ['two', 'three', 'four']);
  assert.deepEqual(saved.two, { command: 'npm', args: ['run'], env: { A: '1' }, description: null });
  assert.equal(saved.three.command, 'py');
  assert.equal(saved.four.command, 'node');
});

test('the list search filters entries by name without marking the policy edited', async () => {
  const policy = { ...emptyPolicy, mcp: {
    alpha: { command: 'node', args: [], env: {} },
    beta: { command: 'node', args: [], env: {} },
    gamma: { command: 'node', args: [], env: {} },
  } };
  const ui = await mcpFixture({ policy });
  const search = ui.elements.get('mcp-search');
  const typed = () => ({ bubbles: true, stopPropagation() { this.stopped = true; } });
  search.value = 'ta';
  await search.fire('input', typed());
  assert.deepEqual(mcpNames(ui), ['beta']);
  assert.equal(ui.elements.get('policy-unsaved').hidden, true);
  search.value = '';
  await search.fire('input', typed());
  assert.deepEqual(mcpNames(ui), ['alpha', 'beta', 'gamma']);
});

test('Enter in the MCP search does not submit the policy form', async () => {
  const policy = { ...emptyPolicy, mcp: { alpha: { command: 'node', args: [], env: {} } } };
  const ui = await mcpFixture({ policy });
  const enter = { key: 'Enter', bubbles: true, defaultPrevented: false, preventDefault() { this.defaultPrevented = true; } };
  await ui.elements.get('mcp-search').fire('keydown', enter);
  assert.equal(enter.defaultPrevented, true);
});

test('a host offer editor shows its status and Approve posts the reviewed version', async () => {
  const fingerprint = 'a'.repeat(64);
  const version = 'b'.repeat(64);
  const posts = [];
  let approved = {};
  const ui = await browser(({ path, method, body }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/policy') return [200, policyRead()];
    assert.equal(path, '/api/host-mcp');
    if (method === 'POST') {
      posts.push(body);
      approved = body.approve ? { search: version } : {};
      return [200, { saved: true }];
    }
    return [200, { enabled: true, approved, catalog: { fingerprint, offers: [{ name: 'search', description: 'Search docs', tools: ['lookup'], version }] } }];
  });
  await flush();
  await ui.select('mcp');
  await flush();
  assert.match(ui.elements.get('host-mcp-offers').textContent, /needs approval/);
  const approve = ui.elements.get('host-mcp-offers').all('button')[0];
  assert.equal(approve.textContent, 'Approve this version');
  await approve.fire('click');
  await flush();
  assert.deepEqual(posts, [{ fingerprint, name: 'search', version, approve: true }]);
  assert.match(ui.elements.get('host-mcp-offers').textContent, /approved/);
  assert.equal(ui.elements.get('host-mcp-offers').all('button')[0].textContent, 'Revoke approval');
});

test('a host offer without a description renders no stray text', async () => {
  const ui = await browser(({ path }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/policy') return [200, policyRead()];
    return [200, { enabled: true, approved: {}, catalog: { fingerprint: 'a'.repeat(64), offers: [{ name: 'search', description: '', tools: [], version: 'b'.repeat(64) }] } }];
  });
  await flush();
  await ui.select('mcp');
  await flush();
  assert.doesNotMatch(ui.elements.get('host-mcp-offers').textContent, /null/);
});

test('local MCP editor inputs carry their field names and each editor has a heading', async () => {
  const policy = { ...emptyPolicy, mcp: { alpha: { command: 'node', args: [], env: {} } } };
  const ui = await mcpFixture({ policy });
  const [name, description, command] = mcpEditor(ui).all('input');
  assert.deepEqual([name, description, command].map((node) => node.getAttribute('aria-label')), ['Name', 'Description', 'Command']);
  assert.equal(mcpEditor(ui).all('h2')[0].textContent, 'alpha');
  assert.equal(ui.elements.get('mcp-search').placeholder, 'Search MCP servers…');
});

test('selecting an MCP entry keeps keyboard focus on its list row', async () => {
  const policy = { ...emptyPolicy, mcp: {
    alpha: { command: 'node', args: [], env: {} },
    beta: { command: 'node', args: [], env: {} },
  } };
  const ui = await mcpFixture({ policy });
  mcpEntries(ui)[1].focus();
  await mcpEntries(ui)[1].fire('click');
  const focused = document.activeElement;
  assert.equal(focused.className, 'mcp-list-button');
  assert.equal(focused.all('span')[0].textContent, 'beta');
  assert.equal(focused.getAttribute('aria-current'), 'true');
});

test('host offers stay usable when the policy fails to load', async () => {
  const fingerprint = 'a'.repeat(64);
  const version = 'b'.repeat(64);
  const posts = [];
  const ui = await browser(({ path, method, body }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/policy') return [500, { error: 'Policy unavailable.' }];
    assert.equal(path, '/api/host-mcp');
    if (method === 'POST') {
      posts.push(body);
      return [200, { saved: true }];
    }
    return [200, { enabled: true, approved: {}, catalog: { fingerprint, offers: [{ name: 'search', description: 'Search docs', tools: ['lookup'], version }] } }];
  });
  await flush();
  await ui.select('mcp');
  await flush();
  const inside = (node, id) => {
    for (let current = node; current; current = current.parentElement) if (current === ui.elements.get(id)) return true;
    return false;
  };
  assert.equal(ui.elements.get('policy-inputs').disabled, true);
  assert.equal(ui.elements.get('mcp-inputs').disabled, true);
  assert.equal(ui.elements.get('add-mcp').disabled, true);
  assert.equal(inside(ui.elements.get('mcp-search'), 'policy-inputs'), false);
  const approve = ui.elements.get('host-mcp-offers').all('button')[0];
  assert.equal(inside(approve, 'policy-inputs'), false);
  assert.equal(inside(approve, 'mcp-inputs'), false);
  assert.equal(approve.disabled, false);
  await approve.fire('click');
  await flush();
  assert.deepEqual(posts, [{ fingerprint, name: 'search', version, approve: true }]);
});

test('Workspace shows a published stdio command as information only', async () => {
  const fingerprint = 'a'.repeat(64);
  const version = 'b'.repeat(64);
  const ui = await browser(({ path, method }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/policy') return [200, policyRead()];
    assert.equal(path, '/api/host-mcp');
    assert.equal(method, 'GET');
    return [200, {
      enabled: true, approved: {}, catalog: {
        fingerprint, offers: [{
          name: 'files', description: 'Host files', tools: ['write'], version,
          command: '/opt/kotoyose/host-only-stdio',
        }],
      },
    }];
  });
  await flush();
  ui.select('mcp');
  await flush();
  const details = ui.elements.get('host-mcp-offers').textContent;
  assert.match(details, /\/opt\/kotoyose\/host-only-stdio/);
  assert.match(details, /does not run it/);
});

test('Workspace shows stdio args, cwd, and env names without secret values', async () => {
  const fingerprint = 'a'.repeat(64);
  const version = 'b'.repeat(64);
  const ui = await browser(({ path, method }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/policy') return [200, policyRead()];
    assert.equal(path, '/api/host-mcp');
    assert.equal(method, 'GET');
    return [200, {
      enabled: true, approved: {}, catalog: {
        fingerprint, offers: [{
          name: 'files', description: 'Host files', tools: ['write'], version,
          command: '/opt/kotoyose/host-only-stdio',
          args: ['--serve', '--root', '/var/lib/kotoyose'],
          cwd: '/srv/host-files',
          env_names: ['TOKEN', 'VISIBLE'],
          env: { TOKEN: 'secret-value-must-not-appear' },
        }],
      },
    }];
  });
  await flush();
  ui.select('mcp');
  await flush();
  const details = ui.elements.get('host-mcp-offers').textContent;
  assert.match(details, /--serve/);
  assert.match(details, /\/srv\/host-files/);
  assert.match(details, /TOKEN/);
  assert.match(details, /VISIBLE/);
  assert.doesNotMatch(details, /secret-value-must-not-appear/);
});

test('Workspace shows all tools and a version-changed marker', async () => {
  const fingerprint = 'a'.repeat(64);
  const version = 'b'.repeat(64);
  const previous = 'c'.repeat(64);
  const ui = await browser(({ path, method }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/policy') return [200, policyRead()];
    assert.equal(path, '/api/host-mcp');
    assert.equal(method, 'GET');
    return [200, {
      enabled: true, approved: { search: previous }, catalog: {
        fingerprint, offers: [{ name: 'search', description: 'Search documents', tools: [], all_tools: true, version }],
      },
    }];
  });
  await flush();
  ui.select('mcp');
  await flush();
  const details = ui.elements.get('host-mcp-offers').textContent;
  assert.match(details, /All tools/);
  assert.match(details, /Version changed/);
});

test('Workspace shows Kotoyose delegation and the delegate names', async () => {
  const fingerprint = 'a'.repeat(64);
  const version = 'b'.repeat(64);
  const delegates = [...Array.from({ length: 65 }, (_, index) => `reader-${index}`), 'long-delegate-'.repeat(50)];
  const ui = await browser(({ path, method }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/policy') return [200, policyRead()];
    assert.equal(path, '/api/host-mcp');
    assert.equal(method, 'GET');
    return [200, {
      enabled: true, approved: {}, catalog: {
        fingerprint, offers: [{
          name: 'kotoyose', description: 'Kotoyose delegation', tools: delegates, all_tools: false, version,
        }],
      },
    }];
  });
  await flush();
  ui.select('mcp');
  await flush();
  const details = ui.elements.get('host-mcp-offers').textContent;
  assert.match(details, /Kotoyose delegation/);
  assert.ok(details.includes(`Delegates: ${delegates.join(', ')}`));
});

test('all settings copy resolves from the English string table', () => {
  const html = asset('index.html');
  const withoutMarkup = html.replace(/<!--[^]*?-->/g, '').replace(/<[^>]+>/g, '');
  assert.equal(withoutMarkup.trim(), '');
  const keys = [
    ...Array.from(html.matchAll(/data-(?:text|aria)="([^"]+)"/g), ([, key]) => key),
    ...Array.from((scripts.join('\n')).matchAll(/\btext\.(?!js\b)([a-zA-Z]+)\b/g), ([, key]) => key),
  ];
  for (const key of new Set(keys)) {
    assert.ok((typeof strings[key] === 'string' && strings[key]) || typeof strings[key] === 'function', key);
  }
  const japanese = /[\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Han}]/u;
  const installer = readFileSync(new URL('../child-app/installer/setup.nsi', import.meta.url), 'utf8');
  const rust = ['messages', 'web', 'components', 'tray', 'autostart', 'parts', 'policy', 'state'].map((name) =>
    readFileSync(new URL(`../child-app/src/${name}.rs`, import.meta.url), 'utf8').split('#[cfg(test)]')[0]);
  for (const source of [html, ...scripts, asset('style.css'), installer, ...rust]) {
    assert.doesNotMatch(source.replace(/^\s*(?:;|\/\/).*$/gm, '').replace(/\/\*[^]*?\*\//g, ''), japanese);
  }
});

test('a CLI-only catalog row shows its pin and manual login without package controls', async () => {
  let installed = false;
  const provider = {
    id: 'example', name: 'Example', initial: 'E', tone: 'cli', driver: 'cli.acp',
    packages: [], aliases: [], local_login: false, quota: false,
    managed: { version: '1.2.3' }, login: { cli_name: 'Example', command: ['example', 'sign-in'] },
  };
  const ui = await browser(({ path }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/components' || path === '/api/components/check') return [200, {
      ...component, providers: [provider],
      installed: [{ id: provider.id, system_cli: installed, managed_available: true }],
    }];
    if (path === '/api/policy') return [200, policyRead()];
    assert.fail(path);
  });
  await flush();
  ui.showProviders();
  await flush();
  const rows = ui.elements.get('component-rows');
  assert.ok(rows.all('p').some((p) => p.textContent === 'Child turns are not enabled for this provider.'));
  assert.ok(rows.all('p').some((p) => p.textContent.includes('example sign-in')));
  assert.ok(rows.all('p').some((p) => p.textContent === '1.2.3'));
  assert.equal(findButton(rows, 'Install'), undefined);
  assert.equal(rows.all('input').length, 0);

  installed = true;
  await ui.elements.get('refresh-components').onclick();
  assert.equal(findButton(rows, 'Install'), undefined);
  assert.equal(findButton(rows, 'Remove'), undefined);
});

test('native provider cards keep CLI status and policy without package Install, Repair, or Remove controls', async () => {
  const providers = ['claude', 'codex'].map((id) => ({
    ...component.providers[0], id, name: id === 'claude' ? 'Claude' : 'Codex',
    driver: id === 'claude' ? 'claude.agent-sdk' : 'codex.app-server',
    login: { cli_name: id, command: [id, 'login'], status: ['status'] },
  }));
  let installed = false;
  const ui = await browser(({ path }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/policy') {
      return [200, { ...policyRead(), available_adapters: ['claude.agent-sdk', 'codex.app-server'] }];
    }
    if (path.startsWith('/api/login/status/')) {
      return [200, { state: 'unsupported', message: 'Log in using the provider CLI in a terminal, then retry.' }];
    }
    if (path === '/api/components' || path === '/api/components/check') return [200, {
      providers, native_runtime: true,
      installed: providers.map(({ id }) => ({
        id, system_cli: installed, system_version: installed ? '2.0.0' : null,
        turns_supported: true,
        managed_available: false,
      })),
    }];
    assert.fail(path);
  });
  await flush();
  ui.showProviders();
  await flush();
  const rows = ui.elements.get('component-rows');
  const detail = () => rows.all('article')[0];
  const select = async (name) => {
    await ui.providerButton(name).fire('click');
    assert.equal(detail().all('h2')[0].textContent, name);
    return detail();
  };
  const copy = (card) => ['p', 'span', 'summary', 'li']
    .flatMap((tag) => card.all(tag).filter((node) => !node.hidden).map((node) => node.textContent));
  assert.equal(detail().all('h2')[0].textContent, 'Claude Code');
  assert.equal(ui.elements.get('provider-list').all('details').some((node) => node.className === 'unavailable-providers'), false);
  for (const name of ['Claude Code', 'Codex']) {
    const card = await select(name);
    assert.ok(copy(card).includes('CLI not installed'));
    assert.ok(copy(card).includes('Official CLI not found on PATH. Install it in a terminal, then click Check all.'));
    assert.equal(copy(card).some((line) => /SDK|Child turns are not enabled/.test(line)), false);
    for (const label of ['Install', 'Repair', 'Remove', 'Update']) assert.equal(findButton(card, label), undefined);
    assert.equal(card.all('input').length, 2);
  }

  assert.equal(ui.requests.filter(({ path }) => path === '/api/components/check').length, 0);
  installed = true;
  await ui.elements.get('refresh-components').onclick();
  assert.equal(ui.requests.filter(({ path }) => path === '/api/components/check').length, 1);
  for (const name of ['Claude Code', 'Codex']) {
    const card = await select(name);
    assert.equal(copy(card).includes('CLI not installed'), false);
    assert.ok(copy(card).some((line) => line.includes('System CLI · 2.0.0')));
    assert.equal(copy(card).some((line) => /SDK|Bundled CLI|Use the installed CLI/.test(line)), false);
    for (const label of ['Install', 'Repair', 'Remove', 'Update']) assert.equal(findButton(card, label), undefined);
    assert.equal(card.all('input').length, 2);
  }
});

test('provider toggles save driver and quota names after discarding a Workspace draft', async () => {
  let policy = { ...emptyPolicy, adapters: ['custom.driver'], logins: ['Anthropic', 'grok'] };
  let revision = 'original';
  let conflict = false;
  const ui = await browser(({ path, method, body }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/components') return [200, component];
    if (path === '/api/login/status/claude') return [200, { state: 'logged_out' }];
    assert.equal(path, '/api/policy');
    if (method === 'GET') return [200, policyRead(policy, revision)];
    assert.equal(body.revision, revision);
    if (conflict) return [409, { error: 'The file changed.' }];
    policy = body.policy;
    revision += '-saved';
    return [200, { revision, warnings: [] }];
  });
  await flush();
  ui.select('settings/sandbox');
  await flush();
  ui.elements.get('codex-sandbox').value = 'read-only';
  ui.elements.get('policy-form').fire('input');
  const leaving = ui.showProviders();
  await ui.answerDialog(true);
  await leaving;
  await flush();
  const [adapter, quota] = ui.elements.get('component-rows').all('input');
  assert.equal(adapter.checked, false);
  assert.equal(quota.checked, true);
  adapter.checked = true;
  adapter.onchange();
  await flush();
  assert.deepEqual(policy.adapters, ['custom.driver', 'claude.agent-sdk']);
  assert.equal(policy.codex_sandbox_max, 'workspace-write');
  quota.checked = false;
  quota.onchange();
  await flush();
  assert.deepEqual(policy.logins, ['grok']);
  quota.checked = true;
  quota.onchange();
  await flush();
  assert.deepEqual(policy.logins, ['grok', 'claude']);
  conflict = true;
  adapter.checked = false;
  adapter.onchange();
  await flush();
  assert.equal(adapter.checked, true);
  assert.equal(ui.elements.get('provider-policy-message').textContent, 'The file changed.');

  conflict = false;
  ui.select('settings/sandbox');
  await flush();
  assert.equal(ui.elements.get('codex-sandbox').value, 'workspace-write');
  ui.elements.get('codex-sandbox').value = 'read-only';
  ui.elements.get('policy-form').onsubmit({ preventDefault() {} });
  await flush();
  assert.equal(policy.codex_sandbox_max, 'read-only');
  assert.deepEqual(policy.adapters, ['custom.driver', 'claude.agent-sdk']);
  ui.showOverview();
  ui.select('settings/sandbox');
  await flush();
  assert.equal(ui.elements.get('codex-sandbox').value, 'read-only');
});

test('login checks on session start and Providers revisit and polls only the active login', async () => {
  let progresses = 0;
  const ui = await browser(({ path, method, body }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/policy') return [200, policyRead()];
    if (path === '/api/components') return [200, component];
    if (path === '/api/login/status/claude') {
      assert.equal(method, 'POST');
      return [200, progresses === 2 ? { state: 'logged_in' } : { state: 'login_required', command: 'claude auth login' }];
    }
    if (path === '/api/login/claude' && method === 'POST') {
      assert.deepEqual(body, {});
      return [200, { state: 'running' }];
    }
    assert.equal(path, '/api/login/claude');
    return [200, ++progresses === 1
      ? { state: 'running', url: 'https://claude.ai/authorize', needs_code: true }
      : { state: 'succeeded' }];
  });
  await flush();
  ui.showProviders();
  await flush();
  const checkCount = () => ui.requests.filter(({ path }) => path === '/api/login/status/claude').length;
  assert.equal(checkCount(), 1);
  await ui.intervals.values().next().value.callback();
  assert.equal(checkCount(), 1);
  const cards = ui.elements.get('component-rows');
  assert.match(cards.textContent, /Login expired/);
  assert.doesNotMatch(cards.textContent, /claude auth login/);
  const login = cards.all('button').find((button) => button.textContent === 'Log in');
  assert.match(login.className, /btn-primary/);
  login.fire('click');
  await flush();
  ui.timeouts.shift()();
  await flush();
  assert.equal(cards.all('a')[0].href, 'https://claude.ai/authorize');
  assert.equal(cards.all('form').length, 1);
  ui.timeouts.shift()();
  await flush();
  assert.equal(cards.all('form').length, 0);
  assert.ok(cards.all('span').some((span) => span.textContent === 'Logged in'));
  assert.equal(ui.timeouts.length, 0);
  assert.equal(checkCount(), 2);
  ui.showOverview();
  ui.showProviders();
  await flush();
  assert.equal(checkCount(), 3);
});

test('failed web login shows the terminal command below the failure message', async () => {
  const failure = 'CLI login failed. Start a new login to retry.';
  const ui = await browser(({ path, method }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/policy') return [200, policyRead()];
    if (path === '/api/components') return [200, component];
    if (path === '/api/login/status/claude') return [200, { state: 'logged_out' }];
    assert.equal(path, '/api/login/claude');
    return method === 'POST'
      ? [200, { state: 'running' }]
      : [200, { state: 'failed', message: failure, command: 'claude auth login' }];
  });
  await flush();
  ui.showProviders();
  await flush();
  const cards = ui.elements.get('component-rows');
  cards.all('button').find((button) => button.textContent === 'Log in').fire('click');
  await flush();
  ui.timeouts.shift()();
  await flush();
  assert.deepEqual(cards.all('p').map((p) => p.textContent).filter((copy) =>
    copy === failure || copy.includes('claude auth login')), [
    failure,
    'Run claude auth login in a terminal to sign in.',
  ]);
});

test('authorization code can be retried and login can be cancelled', async () => {
  const prompt = { state: 'running', url: 'https://claude.ai/authorize', needs_code: true };
  let view = prompt;
  const ui = await browser(({ path, method, body, authorization }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/policy') return [200, policyRead()];
    if (path === '/api/components') return [200, component];
    if (path === '/api/login/status/claude') return [200, { state: 'logged_out' }];
    if (path === '/api/login/claude/code') {
      assert.equal(body.code, 'wrong-code');
      view = { ...prompt, needs_code: false };
      return [200, null];
    }
    assert.equal(path, '/api/login/claude');
    if (method === 'POST') return [200, { state: 'running' }];
    if (method === 'DELETE') {
      assert.equal(authorization, 'Bearer session-token');
      assert.equal(body, undefined);
      return [200, { state: 'cancelled' }];
    }
    return [200, view];
  });
  await flush();
  ui.showProviders();
  await flush();
  const cards = ui.elements.get('component-rows');
  const click = (text) => cards.all('button')
    .find((button) => button.textContent === text).fire('click');
  const poll = async () => {
    ui.timeouts.shift()();
    await flush();
  };
  click('Log in');
  await flush();
  assert.ok(cards.all('button').some((button) => button.textContent === 'Cancel'));
  await poll();
  const [form] = cards.all('form');
  const [input] = form.all('input');
  input.value = ' wrong-code ';
  form.onsubmit({ preventDefault() {} });
  await flush();
  assert.equal(input.value, '');
  await poll();
  assert.equal(cards.all('form').length, 0);
  view = prompt;
  await poll();
  assert.equal(cards.all('form').length, 1);
  click('Cancel');
  await flush();
  assert.ok(cards.all('span').some((span) => span.textContent === 'Login cancelled'));
  assert.equal(cards.all('form').length, 0);
  await poll();
  assert.equal(ui.timeouts.length, 0);
});

test('the installer defaults to the base runtime and sign-in, with an optional finish-page launch', () => {
  const installer = readFileSync(new URL('../child-app/installer/setup.nsi', import.meta.url), 'utf8');
  assert.match(installer, /^!insertmacro MUI_LANGUAGE "English"$/m);
  assert.match(installer, /^InstallDir "\$\{PRODUCT_ROOT\}"$/m);
  assert.match(installer, /^!define PRODUCT_ROOT "\$LOCALAPPDATA\\Programs\\\$\{PRODUCT\}"$/m);
  assert.match(installer, /^RequestExecutionLevel user$/m);
  assert.match(installer, /^!insertmacro MUI_PAGE_DIRECTORY$/m);
  assert.match(installer, /^Section "Core runtime" SEC_BASE\s+SectionIn RO\s+SectionEnd$/m);
  assert.match(installer, /^Section "Start at sign-in" SEC_AUTOSTART\s+SectionEnd$/m);
  assert.deepEqual(Array.from(installer.matchAll(/^Section "([^"]+)" SEC_/gm), ([, name]) => name),
    ['Core runtime', 'Start at sign-in']);
  assert.doesNotMatch(installer, /NOCLAUDE|UnselectSection|MUI_FINISHPAGE_RUN_NOTCHECKED/);
  assert.match(installer, /^!define MUI_FINISHPAGE_RUN_TEXT "Launch now"$/m);
  assert.match(installer, /Setup cannot install in the drive root/);
  assert.match(installer, /exceed Windows path limits/);
  assert.match(installer, /No uninstalls it, then installs in the folder you chose/);
  assert.match(installer, /kotoyose-child-app\.exe/);
  assert.match(installer, /kotoyose-child-background\.exe/);
});

test('a reload keeps the Settings session and a refused token asks to reopen Settings', async () => {
  const reply = ({ path }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/policy') return [200, policyRead()];
    assert.equal(path, '/api/status');
    return [200, status];
  };
  const first = await browser(reply);
  await flush();
  assert.equal(first.storage.get('kotoyose-child-session'), 'session-token');

  const reloaded = await browser(reply, [], { hash: '', storage: first.storage });
  await flush();
  assert.equal(reloaded.requests.some(({ path }) => path === '/api/session'), false);
  assert.equal(reloaded.requests.find(({ path }) => path === '/api/status')?.authorization, 'Bearer session-token');
  assert.equal(reloaded.elements.get('closed').hidden, true);

  const refused = await browser(({ path }) => (path === '/api/session' ? [500, {}] : [401, {}]), [],
    { hash: '', storage: first.storage });
  await flush();
  assert.equal(refused.elements.get('closed').hidden, false);
  assert.equal(first.storage.has('kotoyose-child-session'), false);

  const fresh = await browser(reply, [], { hash: '', storage: new Map() });
  await flush();
  assert.equal(fresh.requests.length, 0);
  assert.equal(fresh.elements.get('closed').hidden, false);
});

test('overview_lists_login_problems_with_log_in', async () => {
  const providers = [component.providers[0], { ...component.providers[0], id: 'codex', name: 'Codex' }];
  const installed = [component.installed[0], { ...component.installed[0], id: 'codex' }];
  const ui = await browser(({ path, method }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/policy') return [200, policyRead()];
    if (path === '/api/components') return [200, { providers, installed }];
    assert.equal(method, 'POST');
    if (path === '/api/login/status/claude') return [200, { state: 'login_required' }];
    assert.equal(path, '/api/login/status/codex');
    return [200, { state: 'failed', message: 'The local sign-in check failed.' }];
  });
  await flush();
  const get = (id) => ui.elements.get(id);
  const cards = get('overview-login-problems').all('article');
  assert.deepEqual(cards.map((card) => card.all('h3')[0].textContent),
    ['Claude Code — login expired', 'Codex — login failed']);
  assert.match(cards[1].textContent, /The local sign-in check failed/);
  assert.equal(get('provider-attention-count').textContent, '2');
  await findButton(cards[1], 'Log in').fire('click');
  assert.equal(ui.visible('providers'), true);
  const row = ui.providerButton('Codex');
  assert.equal(row.getAttribute('aria-current'), 'true');
  assert.equal(get('component-rows').all('h2')[0].textContent, 'Codex');
  assert.equal(globalThis.document.activeElement, row);
  assert.equal(ui.requests.filter(({ path }) => path.startsWith('/api/login/status/')).length, 2);
});

test('Overview links to Updates for an idle offer, then restarts a deferred update', async () => {
  const offer = { version: '2.4.1', build_id: 'abcd1234567', sha256: 'digest', size: 100 };
  let currentOffer = null;
  let canUpdate = true;
  let phase = 'idle';
  const ui = await browser(({ path, body }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') {
      return [200, { ...status, can_update: canUpdate, restart_needed: phase === 'deferred', update: { offer: currentOffer, phase } }];
    }
    if (path === '/api/policy') return [200, policyRead()];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/action') {
      assert.deepEqual(body, { restart: true, interrupt: false });
      return [200, { message: 'Restarting.' }];
    }
    assert.equal(path, '/api/update');
    return [200, new ReadableStream({
      start(controller) {
        controller.enqueue(new TextEncoder().encode(JSON.stringify({ offer, phase: 'installing' }) + '\n'));
        controller.close();
      },
    })];
  });
  await flush();
  const get = (id) => ui.elements.get(id);
  const tick = () => ui.intervals.values().next().value.callback();
  assert.equal(ui.visible('overview-update'), false);
  assert.equal(ui.visible('overview-attention'), false);

  currentOffer = offer;
  canUpdate = false;
  await tick();
  assert.equal(ui.visible('overview-update'), false);
  assert.equal(ui.visible('overview-attention'), false);

  canUpdate = true;
  await tick();
  const action = get('overview-restart');
  assert.equal(ui.visible('overview-attention'), true);
  assert.equal(ui.visible('overview-update'), true);
  assert.equal(get('overview-update-title').textContent, 'Update available — v2.4.1 (abcd123)');
  assert.equal(get('overview-update-detail').textContent, 'Download and install it from Updates.');
  assert.equal(action.textContent, 'Open Updates');
  await action.onclick({ currentTarget: action });
  assert.equal(ui.current(), 'settings/updates');
  assert.equal(ui.visible('update-card'), true);
  assert.equal(get('settings-title').textContent, 'Updates');
  assert.equal(ui.requests.some(({ path }) => path === '/api/action' || path === '/api/update'), false);
  await get('settings-back').fire('click');
  await flush();

  phase = 'deferred';
  await tick();
  assert.equal(ui.visible('overview-update'), true);
  assert.equal(get('overview-update-title').textContent, 'Update ready — v2.4.1');
  assert.equal(get('overview-update-detail').textContent, 'Downloaded and verified. Nothing is running.');
  assert.equal(action.textContent, 'Restart to update');
  await action.onclick({ currentTarget: action });
  await flush();
  assert.equal(ui.requests.filter(({ path }) => path === '/api/action').length, 1);
  assert.equal(ui.visible('overview-update'), false);
});

test('overview_shows_enrollment_when_not_enrolled', async () => {
  const ui = await browser(({ path }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, { ...status, enrolled: false, link: { connection: 'unregistered' } }];
    if (path === '/api/policy') return [200, policyRead()];
    assert.equal(path, '/api/components');
    return [200, emptyComponents];
  });
  await flush();
  assert.equal(ui.visible('overview-enrollment'), true);
  assert.equal(ui.visible('enroll-form'), true);
  assert.equal(ui.elements.get('overview-enrollment-title').textContent, 'Not enrolled');
  const enroll = ui.elements.get('overview-connection');
  assert.equal(enroll.textContent, 'Enroll');
  enroll.onclick();
  assert.equal(ui.visible('overview'), true);
  assert.equal(globalThis.document.activeElement, ui.elements.get('child-name'));
});

test('overview_providers_summary_and_check_all', async () => {
  let state = 'login_required';
  let connected = true;
  const ui = await browser(({ path, method, body }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return connected ? [200, status] : [401, {}];
    if (path === '/api/policy') return [200, policyRead({
      ...emptyPolicy, adapters: ['claude.agent-sdk'], logins: ['Anthropic'],
    })];
    if (path === '/api/components' || path === '/api/components/check') return [200, component];
    if (path === '/api/provider-declarations') return [200, { offers: [{
      id: 'cursor-cli', display_name: 'Cursor', capability: 'read', status: 'approved', installed: false,
    }] }];
    assert.equal(path, '/api/login/status/claude');
    assert.equal(method, 'POST');
    assert.deepEqual(body, {});
    return [200, { state }];
  });
  await flush();
  const get = (id) => ui.elements.get(id);
  const list = get('overview-provider-rows');
  assert.deepEqual(list.all('li').map(({ textContent }) => textContent),
    ['Claude CodeAnthropicLogin expiredUsed here · Shares quota', 'CursorNot installedOffered by host']);
  const check = get('overview-check-all');
  assert.equal(check.textContent, 'Check all');
  state = 'logged_in';
  const refreshing = check.onclick();
  assert.equal(check.disabled, true);
  await refreshing;
  await flush();
  assert.equal(check.disabled, false);
  assert.match(list.textContent, /Claude CodeAnthropicLogged in/);
  assert.equal(get('overview-attention').hidden, true);
  assert.equal(get('provider-attention-count').hidden, true);
  assert.deepEqual(ui.requests.filter(({ path }) => path.startsWith('/api/components')
    || path === '/api/provider-declarations' || path.startsWith('/api/login/status/')).map(({ path, method }) => [method, path]),
  [
    ['GET', '/api/components'], ['GET', '/api/provider-declarations'], ['POST', '/api/login/status/claude'],
    ['GET', '/api/components/check'], ['GET', '/api/provider-declarations'], ['POST', '/api/login/status/claude'],
  ]);
  connected = false;
  await ui.intervals.values().next().value.callback();
  assert.equal(list.children.length, 0);
  assert.equal(get('component-rows').children.length, 0);
  assert.equal(check.disabled, true);
});

test('overview_runner_and_versions', async () => {
  let current = { ...status, version: '2.4.0', runner_bytes: 5 * 1048576, link: {
    ...status.link, runner: true, host_version: 'v2.4.1',
  } };
  const ui = await browser(({ path }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, current];
    if (path === '/api/policy') return [200, policyRead()];
    assert.equal(path, '/api/components');
    return [200, emptyComponents];
  });
  await flush();
  const get = (id) => ui.elements.get(id);
  assert.equal(get('runner').textContent, 'Idle');
  assert.equal(get('memory').textContent, '5.0 MiB');
  assert.equal(get('versions').textContent, 'Child v2.4.0 · Host v2.4.1');
  current = { ...current, runner_bytes: null, link: { ...current.link, work: 1 } };
  await ui.intervals.values().next().value.callback();
  assert.equal(get('runner').textContent, 'Busy');
  assert.equal(get('memory').textContent, 'Memory usage unavailable');
});

test('a slow provider login check leaves another provider free to log in', async () => {
  const providers = [component.providers[0], { ...component.providers[0], id: 'codex', name: 'Codex' }];
  const installed = [component.installed[0], { ...component.installed[0], id: 'codex' }];
  const slowCheck = Promise.withResolvers();
  const ui = await browser(({ path }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/policy') return [200, policyRead()];
    if (path === '/api/components') return [200, { providers, installed }];
    if (path === '/api/login/status/claude') return slowCheck.promise;
    if (path === '/api/login/status/codex') return [200, { state: 'login_required' }];
    assert.equal(path, '/api/login/codex');
    return [200, { state: 'running' }];
  });
  await flush();
  await ui.showProviders();
  const detail = () => ui.elements.get('component-rows').all('article')[0];
  assert.equal(detail().all('h2')[0].textContent, 'Codex');
  await ui.providerButton('Claude Code').fire('click');
  assert.match(detail().textContent, /Checking…/);
  assert.equal(detail().all('fieldset')[0].disabled, true);
  await ui.providerButton('Codex').fire('click');
  const codex = detail();
  assert.equal(codex.all('fieldset')[0].disabled, false);
  const logIn = findButton(codex, 'Log in');
  assert.equal(logIn.disabled, false);
  await logIn.fire('click');
  await flush();
  assert.ok(ui.requests.some(({ path }) => path === '/api/login/codex'));
  slowCheck.resolve([500, { error: 'The login check failed.' }]);
  await flush();
  assert.equal(ui.elements.get('components-message').textContent, 'The login check failed.');
});

test('overview offers to restart after an installed update without a deferred download', async () => {
  const ui = await browser(({ path, body }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, { ...status, restart_needed: true, update: { phase: 'idle' } }];
    if (path === '/api/policy') return [200, policyRead()];
    if (path === '/api/components') return [200, emptyComponents];
    assert.equal(path, '/api/action');
    assert.deepEqual(body, { restart: true, interrupt: false });
    return [200, { message: 'Restarting.' }];
  });
  await flush();
  assert.equal(ui.visible('overview-update'), true);
  assert.equal(ui.elements.get('overview-update-detail').textContent, 'Restart to finish applying the installed update.');
  const restart = ui.elements.get('overview-restart');
  assert.equal(restart.textContent, 'Restart to update');
  await restart.onclick({ currentTarget: restart });
  assert.ok(ui.requests.some(({ path }) => path === '/api/action'));
});

async function providerLayoutFixture({ pending = false } = {}) {
  const providers = [
    component.providers[0],
    { ...component.providers[0], id: 'codex', name: 'Codex' },
    { ...component.providers[0], id: 'example', name: 'Example', local_login: false, login: undefined },
  ];
  const installed = providers.map(({ id }) => ({
    id, turns_supported: true, system_cli: id !== 'example',
  }));
  const ui = await browser(({ path }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/policy') return [200, policyRead()];
    if (pending && path === '/api/provider-declarations') return [200, { offers: [{
      id: 'example-build', display_name: 'Example Build', sha256: 'ab'.repeat(32), capability: 'read', status: 'pending',
    }] }];
    if (path === '/api/components') return [200, { providers, installed }];
    if (path === '/api/login/status/claude') return [200, { state: 'logged_in' }];
    assert.equal(path, '/api/login/status/codex');
    return [200, { state: 'login_required' }];
  });
  await flush();
  await ui.showProviders();
  return ui;
}

test('providers_grouped_by_attention_ready_not_set_up', async () => {
  const ui = await providerLayoutFixture({ pending: true });
  const groups = ui.elements.get('provider-list').all('section');
  assert.deepEqual(groups.map((group) => [
    group.all('h2')[0].textContent,
    group.all('button').map((button) => button.all('span').find((node) => node.className === 'provider-list-product').textContent),
  ]), [['Needs attention', ['Codex', 'Example Build']], ['Ready', ['Claude Code']], ['Not set up', ['Example']]]);
  assert.equal(ui.elements.get('provider-attention-count').textContent, '2');
  assert.equal(ui.providerButton('Codex').getAttribute('aria-current'), 'true');
  assert.equal(ui.elements.get('component-rows').all('h2')[0].textContent, 'Codex');
});

test('selecting_a_provider_shows_its_detail', async () => {
  const ui = await providerLayoutFixture();
  const detail = ui.elements.get('component-rows');
  await ui.providerButton('Claude Code').fire('click');
  assert.equal(ui.providerButton('Codex').getAttribute('aria-current'), null);
  const current = ui.elements.get('provider-list').all('button')
    .filter((button) => button.getAttribute('aria-current') === 'true');
  assert.deepEqual(current, [ui.providerButton('Claude Code')]);
  assert.equal(globalThis.document.activeElement, ui.providerButton('Claude Code'));
  assert.deepEqual(detail.all('h2').map((heading) => heading.textContent), ['Claude Code']);
  assert.equal(ui.providerButton('Claude Code').all('small')[0].textContent, 'Anthropic');
  assert.equal(detail.all('small')[0].textContent, 'Anthropic');
  assert.equal(detail.all('span').find((node) => node.className === 'row-sub mono').textContent, 'claude.agent-sdk');
  assert.ok(findButton(detail, 'Re-login'));
  assert.match(detail.textContent, /From the hostNo declarations have been offered/);
  assert.equal(findButton(detail, 'Log in'), undefined);
  await ui.showOverview();
  await ui.showProviders();
  await flush();
  assert.equal(ui.providerButton('Claude Code').getAttribute('aria-current'), 'true');
  assert.deepEqual(detail.all('h2').map((heading) => heading.textContent), ['Claude Code']);
});

const navReply = ({ path, method }) => {
  if (path === '/api/session') return [200, { token: 'session-token' }];
  if (path === '/api/components') return [200, emptyComponents];
  if (path === '/api/status') return [200, status];
  if (path === '/api/policy') return [200, policyRead()];
  assert.equal(path, '/api/host-mcp');
  return [200, { enabled: false }];
};
const pagesIn = (name) => [...html.match(new RegExp(`<nav id="${name}"[\\s\\S]*?</nav>`))[0].matchAll(/data-page="([^"]+)"/g)]
  .map(([, page]) => page);

test('folders_and_mcp_are_main_nav_pages_not_settings', async () => {
  const ui = await browser(navReply);
  await flush();
  assert.deepEqual(pagesIn('main-nav'), ['overview', 'providers', 'mcp', 'folders']);
  const nav = ui.elements.get('main-nav');
  const navItems = (section) => section.all('button').map(({ dataset, textContent }) =>
    [dataset.page, textContent]);
  assert.deepEqual(nav.children.map((group) => [
    group.all('div').find((node) => node.className === 'nav-section-label')?.textContent,
    navItems(group),
  ]), [
    [undefined, [['overview', 'Overview']]],
    ['Models', [['providers', 'Providers']]],
    ['Library', [['mcp', 'MCP servers'], ['folders', 'Workspaces']]],
  ]);
  assert.deepEqual(pagesIn('settings-nav'), [
    'settings/connection', 'settings/updates', 'settings/startup',
    'settings/sandbox', 'settings/local-llms', 'settings/session-history', 'settings/logs',
  ]);
  await ui.select('folders');
  await flush();
  assert.equal(ui.current(), 'folders');
  assert.equal(ui.visible('main-nav'), true);
  assert.equal(ui.visible('settings-nav'), false);
  assert.equal(ui.visible('settings'), true);
  assert.equal(ui.visible('policy-actions'), true);
  assert.equal(ui.elements.get('settings-title').textContent, 'Workspaces');
  assert.equal(ui.visible('roots'), true);
  assert.equal(ui.visible('mcp-list'), false);
  await ui.select('mcp');
  await flush();
  assert.equal(ui.current(), 'mcp');
  assert.equal(ui.elements.get('settings-title').textContent, 'MCP servers');
  assert.equal(ui.visible('roots'), false);
  assert.equal(ui.visible('mcp'), true);
  assert.equal(ui.visible('policy-actions'), true);
});

test('workspace Browse buttons have accessible names that follow their row numbers', async () => {
  const ui = await browser((request) => request.path === '/api/policy'
    ? [200, policyRead({ ...emptyPolicy, workspace_roots: ['/work', '/srv/demo'] })]
    : navReply(request));
  await flush();
  await ui.select('folders');
  await flush();
  const roots = ui.elements.get('roots');
  const browseButtons = () => roots.all('button').filter((item) => item.textContent === 'Browse…');
  const [first, second] = browseButtons();
  const labels = ['Browse folders for workspace folder 1', 'Browse folders for workspace folder 2'];
  assert.deepEqual(browseButtons().map((item) => item.getAttribute('aria-label')), labels);

  const down = roots.all('button').find((item) => item.getAttribute('aria-label') === 'Move down');
  await down.fire('click');
  assert.deepEqual(browseButtons(), [second, first]);
  assert.deepEqual(browseButtons().map((item) => item.getAttribute('aria-label')), labels);
});

test('choosing a workspace folder updates only its row and marks the policy dirty', async () => {
  const ui = await browser((request) => {
    if (request.path === '/api/policy') {
      return [200, policyRead({ ...emptyPolicy, workspace_roots: ['/work', '/srv/demo'] })];
    }
    if (request.path === '/api/folders?path=%2Fwork') {
      assert.equal(request.authorization, 'Bearer session-token');
      return [200, {
        path: '/work', parent: '/', directories: [{ name: 'demo', path: '/work/demo' }],
        truncated: false,
      }];
    }
    if (request.path === '/api/folders?path=%2Fwork%2Fdemo') {
      return [200, { path: '/work/demo', parent: '/work', directories: [], truncated: false }];
    }
    return navReply(request);
  });
  await flush();
  await ui.select('folders');
  await flush();
  const roots = ui.elements.get('roots');
  const browse = roots.all('button').filter((item) => item.textContent === 'Browse…');
  const values = () => roots.all('input').map((item) => item.value);
  assert.equal(browse.length, 2);
  const choosing = browse[0].fire('click');
  await flush();
  const [dialog] = document.body.all('dialog');
  assert.ok(dialog);
  assert.match(dialog.textContent, /on this machine/);
  await findButton(dialog, 'demo').fire('click');
  assert.equal(dialog.all('input')[0].value, '/work/demo');
  assert.deepEqual(values(), ['/work', '/srv/demo']);
  assert.equal(ui.visible('policy-unsaved'), false);
  const choose = findButton(dialog, 'Choose this folder');
  assert.equal(choose.disabled, false);
  await choose.fire('click');
  await choosing;
  await flush();
  assert.equal(dialog.isConnected, false);
  assert.deepEqual(values(), ['/work/demo', '/srv/demo']);
  assert.equal(ui.visible('policy-unsaved'), true);
  assert.equal(ui.elements.get('save-policy').disabled, false);
});

test('workspace Browse opens at home for an unusable saved path and dismissing preserves the policy', async () => {
  for (const [draft, attempted, dismissal] of [
    ['~/work', [], 'Cancel'],
    ['work', [], 'Escape'],
    ['/work/missing', ['/api/folders?path=%2Fwork%2Fmissing'], '✕'],
  ]) {
    const ui = await browser((request) => {
      if (request.path === '/api/policy') {
        return [200, policyRead({ ...emptyPolicy, workspace_roots: [draft] })];
      }
      if (attempted.includes(request.path)) return [404, { error: 'directory does not exist' }];
      if (request.path === '/api/folders') {
        return [200, { path: '/work', parent: '/', directories: [], truncated: false }];
      }
      return navReply(request);
    });
    await flush();
    await ui.select('folders');
    await flush();
    const roots = ui.elements.get('roots');
    const browse = findButton(roots, 'Browse…');
    assert.ok(browse);
    const choosing = browse.fire('click');
    await flush();
    const [dialog] = document.body.all('dialog');
    assert.ok(dialog);
    assert.equal(dialog.all('input')[0].value, '/work');
    assert.deepEqual(ui.requests.map(({ path }) => path).filter((path) => path.startsWith('/api/folders')),
      [...attempted, '/api/folders']);
    if (dismissal === 'Escape') {
      await dialog.fire('keydown', { key: 'Escape', stopPropagation() {}, preventDefault() {} });
    } else {
      await findButton(dialog, dismissal).fire('click');
    }
    await choosing;
    assert.equal(dialog.isConnected, false);
    assert.equal(roots.all('input')[0].value, draft);
    assert.equal(ui.visible('policy-unsaved'), false);
  }
});

test('legacy settings/mcp and settings/folders keys open the main-nav pages', async () => {
  const ui = await browser(navReply);
  await flush();
  await ui.go('settings/folders');
  await flush();
  assert.equal(ui.current(), 'folders');
  assert.equal(ui.visible('roots'), true);
  await ui.go('settings/mcp');
  await flush();
  assert.equal(ui.current(), 'mcp');
  assert.equal(ui.elements.get('settings-title').textContent, 'MCP servers');
  assert.equal(ui.visible('roots'), false);
  await ui.go('settings/connection');
  await flush();
  assert.equal(ui.current(), 'settings/connection');
  assert.equal(ui.visible('settings-nav'), true);
  await ui.elements.get('settings-back').fire('click');
  await flush();
  assert.equal(ui.current(), 'mcp');
});

test('unsaved policy edits move freely between folders, MCP, and Settings policy pages but ask before leaving', async () => {
  const ui = await browser(navReply);
  await flush();
  await ui.select('folders');
  await flush();
  await ui.elements.get('roots').all('button')[0].fire('click');
  await flush();
  ui.elements.get('roots').all('input')[0].value = '/draft';
  await ui.elements.get('policy-form').fire('change');
  assert.equal(ui.visible('policy-unsaved'), true);
  await ui.select('mcp');
  assert.equal(ui.current(), 'mcp');
  await ui.select('settings/sandbox');
  assert.equal(ui.current(), 'settings/sandbox');
  assert.equal(ui.visible('policy-unsaved'), true);
  const leaving = ui.select('overview');
  await ui.answerDialog(false);
  await leaving;
  assert.equal(ui.current(), 'settings/sandbox');
  const staying = ui.select('providers');
  await ui.answerDialog(true);
  await staying;
  assert.equal(ui.current(), 'providers');
  assert.equal(ui.visible('policy-unsaved'), false);
});

test('every Child page shares one centred width and the overview keeps no private width', () => {
  const css = asset('style.css');
  assert.match(css, /^\.child \.page \{ width: 100%; max-width: 1280px; margin-inline: auto; \}$/m);
  assert.doesNotMatch(css, /#overview \{[^}]*max-width/);
  assert.doesNotMatch(css, /^#(?:settings|providers|folders|mcp)\s*\{[^}]*max-width/m);
  assert.match(css, /^\.child \.main \{ max-width: calc\(1280px \+ 64px\); \}$/m);
});

test('the Child MCP list scrolls in its own column with a sticky search on desktop only', () => {
  const css = asset('style.css');
  const desktop = css.match(/@media \(min-width: 960px\) \{([\s\S]*?)^\}/m)?.[1] ?? '';
  assert.match(desktop, /#mcp-list \{[^}]*overflow-y: auto;/);
  assert.match(desktop, /\.mcp-list > \.entity-list-search \{[^}]*position: sticky;/);
  assert.doesNotMatch(css.replace(desktop, ''), /\.mcp-list > \.entity-list-search \{[^}]*position: sticky;/);
});

test('sidebar foot truncates the connection text inside the sidebar and keeps the full text in a title', async () => {
  const css = asset('style.css');
  assert.match(css, /^\.child \.sidebar-foot, \.child \.account-trigger, \.child \.account-status, \.child \.account-identity \{ min-width: 0; \}$/m);
  assert.match(css, /^\.child #account-name, \.child #connection-state \{ overflow: hidden; text-overflow: ellipsis; white-space: nowrap; \}$/m);
  const ui = await browser(({ path }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/policy') return [200, policyRead()];
    if (path === '/api/status') return [200, { ...status, link: { ...status.link, host: 'host.example.test:8443' } }];
    assert.equal(path, '/api/host-mcp');
    return [200, { enabled: false }];
  });
  await flush();
  const state = ui.elements.get('connection-state');
  assert.equal(state.textContent, 'Connected to host.example.test:8443');
  assert.equal(state.getAttribute('title'), 'Connected to host.example.test:8443');
});

test("desktop Providers keeps its header and messages outside the pane scroll areas", () => {
  assert.match(asset('style.css'), /^\.providers-layout \{[^}]*grid-template-columns: minmax\(0, 220px\) minmax\(0, 1fr\);/m);
  const desktop = asset('style.css').match(/@media \(min-width: 960px\) \{([\s\S]*?)^\}/m)?.[1] ?? '';
  assert.match(desktop, /\.child \.main:has\(> #providers:not\(\[hidden\]\)\)\s*\{[^}]*height: 100dvh;[^}]*overflow: hidden;/);
  assert.match(desktop, /#providers\s*\{[^}]*display: flex;[^}]*flex-direction: column;/);
  assert.match(desktop, /\.providers-layout\s*\{[^}]*flex: 1;[^}]*min-height: 0;/);
  assert.match(desktop, /#provider-list,\s*#component-rows\s*\{[^}]*min-height: 0;[^}]*overflow-y: auto;/);
});
