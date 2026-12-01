import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import { test } from 'node:test';
import { installFakeDom, FakeElement, flush } from './support/fake-dom.mjs';
import { loadChild } from './support/child-modules.mjs';
const { text: strings } = await import('/js/text.js');

const asset = (name) => readFileSync(new URL(`../child-app/src/web/${name}`, import.meta.url), 'utf8');
const html = asset('index.html');
const scripts = readdirSync(new URL('../child-app/src/web/js', import.meta.url), { recursive: true })
  .filter((name) => name.endsWith('.js')).map((name) => asset(`js/${name}`));
const declarationCardScript = asset('js/providers/declaration-card.js');
const emptyPolicy = {
  workspace_roots: [], adapters: [], mcp: {}, logins: [], codex_sandbox_max: 'workspace-write', local_llm: {},
  session_import_sources: [], session_import_origin_hint: null,
};
const status = {
  link: { connection: 'connected', runner: false, work: 0 },
  enrolled: true,
  version: 'test',
  runner_bytes: 0,
};
const emptyComponents = { providers: [], installed: [], };

async function browser(reply, clipboard = []) {
  const { document } = installFakeDom();
  const create = document.createElement;
  document.createElement = (tag) => {
    const element = create(tag);
    element.tagName = tag.toUpperCase();
    Object.defineProperty(element, 'lastElementChild', { get: () => element.children.filter((node) => node.tag !== '#text').at(-1) });
    element.insertBefore = (child, before) => {
      element.append(child);
      element.children.pop();
      element.children.splice(element.children.indexOf(before), 0, child);
    };
    element.toggleAttribute = (name, enabled) => {
      if (enabled) element.setAttribute(name, '');
      else element.removeAttribute(name);
    };
    const query = element.querySelectorAll.bind(element);
    element.querySelectorAll = (selector) => selector === '.mcp-entry'
      ? query('fieldset').filter((node) => node.className.split(' ').includes('mcp-entry'))
      : query(selector);
    return element;
  };
  const elements = new Map(Array.from(html.matchAll(/<([a-z][a-z0-9]*)\b[^>]*\bid="([^"]+)"/g),
    ([, tag, id]) => [id, document.createElement(tag)]));
  elements.get('policy-form').append(...['roots', 'mcp', 'local-llm'].map((id) => elements.get(id)));
  const progress = elements.get('update-progress');
  Object.defineProperty(progress, 'value', {
    get: () => Number(progress.getAttribute('value') ?? 0),
    set: (value) => { progress.attributes.value = String(value); },
  });
  elements.get('closed').hidden = true;
  elements.get('policy-inputs').disabled = true;
  elements.get('connection-enrollment').append(elements.get('enroll-form'));
  const tabs = Array.from(html.matchAll(/<button\b[^>]*data-page="([^"]+)"[^>]*>/g), ([markup, page]) => {
    const id = markup.match(/\bid="([^"]+)"/)?.[1];
    return Object.assign(elements.get(id) ?? new FakeElement('button'), { dataset: { page } });
  });
  const pages = tabs.map(({ dataset: { page: id } }) =>
    Object.assign(elements.get(id), { id, hidden: id !== 'connection' }));
  const select = (page) => tabs.find((tab) => tab.dataset.page === page).fire('click');
  const intervals = new Map();
  const requests = [];
  const policyBodies = [];
  const timeouts = [];
  const location = { hash: '#open-code', pathname: '/' };
  document.visibilityState = 'visible';
  document.getElementById = (id) => elements.get(id);
  document.dispatchEvent = (event) => document.fire(event.type, event);
  document.querySelectorAll = (selector) => {
    if (selector === 'button[data-page]') return tabs;
    if (selector === '.page') return pages;
    return [];
  };
  let timerId = 0;

  Object.defineProperty(globalThis, 'navigator', {
    configurable: true,
    value: { clipboard: { writeText: async (value) => { clipboard.push(value); } } },
  });
  Object.assign(globalThis, {
    location,
    TextDecoderStream,
    history: { replaceState: () => { location.hash = ''; } },
    setInterval: (callback, milliseconds) => {
      intervals.set(++timerId, { callback, milliseconds });
      return timerId;
    },
    clearInterval: (id) => intervals.delete(id),
    setTimeout: (callback, milliseconds) => {
      callback.milliseconds = milliseconds;
      timeouts.push(callback);
      return callback;
    },
    clearTimeout: (id) => {
      const index = timeouts.indexOf(id);
      if (index !== -1) timeouts.splice(index, 1);
    },
    fetch: async (path, options) => {
      const request = {
        path,
        method: options.method ?? 'GET',
        authorization: options.headers.Authorization,
        credentials: options.credentials,
        body: options.body && JSON.parse(options.body),
      };
      requests.push(request);
      if (path === '/api/policy' && request.method === 'POST') policyBodies.push(options.body);
      let statusCode;
      let data;
      try {
        [statusCode, data] = reply(request);
      } catch (error) {
        if (request.path === '/api/provider-declarations') {
          [statusCode, data] = [200, { host_fingerprint: '', offers: [] }];
        } else if (request.path === '/api/host-mcp' && request.method === 'GET') {
          [statusCode, data] = [200, { enabled: false }];
        } else {
          throw error;
        }
      }
      return { status: statusCode, ok: statusCode >= 200 && statusCode < 300, json: async () => data, body: data };
    },
  });

  const { declarationCards } = await loadChild();
  return {
    elements, intervals, location, requests, timeouts, policyBodies,
    answerDialog: (accepted) => {
      const dialog = document.body.children.find((node) => node.className === 'confirm-dialog-root');
      assert.ok(dialog, 'confirmation dialog is open');
      return dialog.querySelectorAll('button')[Number(accepted)].fire('click');
    },
    declarations: declarationCards,
    showWorkspace: () => select('workspace'),
    showProviders: () => select('providers'),
    showConnection: () => select('connection'),
    showSettings: () => select('settings'),
    visibility: (value) => {
      document.visibilityState = value;
      document.fire('visibilitychange');
    },
  };
}

test('a visible Workspace tab heartbeats every minute and stops when hidden or closed', async () => {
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
  ui.showWorkspace();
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
  ui.showWorkspace();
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
  ui.showWorkspace();
  await flush();
  const fill = (id, values) => {
    const inputs = ui.elements.get(id).querySelectorAll('input');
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

test('cancelling reload and navigation preserves the Workspace draft and makes no requests', async () => {
  const ui = await browser(({ path }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/status') return [200, status];
    assert.equal(path, '/api/policy');
    return [200, policyRead()];
  });
  await flush();
  ui.showWorkspace();
  await flush();
  const roots = ui.elements.get('roots');
  await roots.querySelectorAll('button')[0].fire('click');
  const [draft] = roots.querySelectorAll('input');
  draft.value = '/draft';
  const before = ui.requests.length;
  for (const action of [ui.elements.get('reload-policy').onclick, ui.showConnection]) {
    const pending = action();
    await ui.answerDialog(false);
    await pending;
    assert.equal(ui.requests.length, before);
    assert.equal(ui.elements.get('workspace').hidden, false);
    assert.equal(roots.querySelectorAll('input')[0].value, '/draft');
  }
  const leaving = ui.showConnection();
  await ui.answerDialog(true);
  await leaving;
  assert.equal(ui.elements.get('workspace').hidden, true);
  assert.equal(roots.querySelectorAll('input').length, 0);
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
  ui.showWorkspace();
  await flush();
  const list = ui.elements.get('local-llm');
  const [existing] = list.children;
  assert.deepEqual(existing.querySelectorAll('input').map((input) => input.value),
    ['ollama', local.url, 'qwen3:4b']);
  existing.children[1].fire('click');
  ui.elements.get('add-local-llm').onclick();
  const [id, url, model] = list.querySelectorAll('input');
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


test('the sidebar opens connection details and tracks enrollment, connection, retries and stop', async () => {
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
  assert.equal(get('connection').hidden, false);
  assert.equal(get('connection-enrollment').hidden, false);
  assert.equal(get('enrollment-reason').hidden, true);
  assert.equal(get('enroll-submit').textContent, 'Enroll');
  assert.equal(get('connection-card').hidden, true);
  assert.equal(get('connection-state').textContent, 'Not enrolled');
  assert.equal(get('connection-dot').className, 'dot');
  assert.equal(get('connection-address').hidden, true);
  assert.equal(get('re-enroll').hidden, true);

  current = { ...status, runner_bytes: 5 * 1048576, link: {
    ...status.link, host: 'desktop.example:9443', host_version: 'host-test', runner: true,
  } };
  const poll = () => ui.intervals.values().next().value.callback();
  await poll();
  assert.equal(get('connection').hidden, false);
  assert.equal(get('connection-state').textContent, 'Connected');
  assert.equal(get('connection-dot').className, 'dot positive');
  assert.equal(get('connection-address').textContent, 'desktop.example:9443');
  assert.equal(get('connection-address').hidden, false);
  assert.equal(get('connection-link').getAttribute('aria-current'), 'page');
  assert.equal(get('connection-enrollment').hidden, true);
  assert.equal(get('connection-card').hidden, false);
  assert.equal(get('connection-summary').textContent, 'Connected · desktop.example:9443');
  assert.equal(get('versions').textContent, 'Child test · Host host-test');
  assert.equal(get('memory').textContent, '5.0 MiB');
  assert.equal(get('last-error').hidden, true);
  assert.equal(get('re-enroll').hidden, false);
  assert.equal(get('enroll-form').parentElement, get('settings-enrollment'));

  current = { ...status, link: { connection: 'waiting', error: 'Host is offline.' } };
  await poll();
  assert.equal(get('connection-state').textContent, 'Reconnecting');
  assert.equal(get('connection-dot').className, 'dot warning');
  assert.equal(get('last-error').textContent, 'Host is offline.');

  current = { ...status, link: { connection: 'stopped', error: 'child revoked' } };
  ui.showProviders();
  await poll();
  assert.equal(get('connection').hidden, false);
  assert.equal(get('connection-state').textContent, 'Not connected');
  assert.equal(get('connection-dot').className, 'dot negative');
  assert.equal(get('connection-enrollment').hidden, false);
  assert.equal(get('connection-card').hidden, false);
  assert.equal(get('re-enroll').hidden, true);
  assert.equal(get('enrollment-reason').hidden, false);
  assert.equal(get('enrollment-reason').textContent, 'child revoked');
  assert.equal(get('enrollment-reason').querySelector('p').getAttribute('role'), 'alert');
  assert.equal(get('enroll-submit').textContent, 'Enroll again');
  assert.equal(get('enroll-form').parentElement, get('connection-enrollment'));
  assert.match(html, /data-page="settings"[\s\S]*?<div class="sidebar-foot">\s*<button[^>]*id="connection-link"/);
  assert.doesNotMatch(html, /data-page="home"/);
  assert.match(html, /id="enrollment-reason"[^>]*>[\s\S]*?<form id="enroll-form"/);
});

test('initial landing uses Providers for enrolled links and enrollment details for stopped links', async () => {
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
    assert.equal(ui.elements.get('providers').hidden, stopped, connection);
    assert.equal(ui.elements.get('connection').hidden, !stopped, connection);
    assert.equal(ui.elements.get('connection-enrollment').hidden, !stopped, connection);
  }
});

test('status recovery keeps the selected page and new enrollment needs open Connection', async () => {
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
  ui.showWorkspace();
  current = stopped;
  await poll();
  assert.equal(visible('connection'), true);

  current = status;
  await poll();
  assert.equal(visible('connection'), true);
  assert.equal(ui.elements.get('connection-enrollment').hidden, true);

  current = stopped;
  await poll();
  ui.showWorkspace();
  await poll();
  assert.equal(visible('workspace'), true);

  current = status;
  await poll();
  assert.equal(visible('workspace'), true);
});

test('enrollment leaves Connection only after the API succeeds', async () => {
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
  assert.equal(get('connection').hidden, false);
  assert.equal(get('enroll-message').textContent, 'Invalid code');
  await submit('valid');
  assert.equal(get('connection').hidden, true);
  assert.equal(get('providers').hidden, false);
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
  ui.showSettings();
  await flush();
  assert.equal(ui.requests.some(({ path }) => path === '/api/logs'), false);
  const logPanel = ui.elements.get('log-panel');
  logPanel.open = true;
  logPanel.fire('toggle', { currentTarget: logPanel });
  await flush();
  assert.equal(ui.elements.get('logs').textContent, line);
  assert.equal(ui.elements.get('repair-log-hint').hidden, false);
  const openFolder = ui.elements.get('open-logs');
  assert.equal(openFolder.hidden, false);
  await openFolder.onclick({ currentTarget: openFolder });
  assert.equal(ui.requests.at(-1).path, '/api/open-logs');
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
  ui.showWorkspace();
  await flush();
  assert.equal(ui.elements.get('host-mcp-card').hidden, false);
  const button = () => ui.elements.get('host-mcp-offers').querySelectorAll('button')[0];
  assert.equal(button().textContent, 'Approve this version');
  button().fire('click');
  await flush();
  assert.equal(button().textContent, 'Revoke approval');
  button().fire('click');
  await flush();
  assert.equal(button().textContent, 'Approve this version');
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
  ui.showWorkspace();
  await flush();
  const details = ui.elements.get('host-mcp-offers').querySelectorAll('p')
    .find((node) => node.className === 'hint host-mcp-details').textContent;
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
  ui.showWorkspace();
  await flush();
  const details = ui.elements.get('host-mcp-offers').querySelectorAll('p')
    .find((node) => node.className === 'hint host-mcp-details').textContent;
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
  ui.showWorkspace();
  await flush();
  const details = ui.elements.get('host-mcp-offers').querySelectorAll('p')
    .find((node) => node.className === 'hint host-mcp-details').textContent;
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
  ui.showWorkspace();
  await flush();
  const details = ui.elements.get('host-mcp-offers').querySelectorAll('p')
    .find((node) => node.className === 'hint host-mcp-details').textContent;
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
  const terminalCopy = 'ターミナルで ${command} を実行してログインしてください';
  for (const source of [html, ...scripts, asset('style.css'), installer, ...rust]) {
    assert.doesNotMatch(source.replace(terminalCopy, '').replace(/^\s*(?:;|\/\/).*$/gm, '').replace(/\/\*[^]*?\*\//g, ''), japanese);
  }
});

const component = {
    providers: [{
      id: 'claude', name: 'Claude', initial: 'A', tone: 'claude', driver: 'claude.agent-sdk',
      packages: ['claude-agent-sdk'], aliases: ['anthropic'], quota: true, local_login: true,
      login: { cli_name: 'Claude Code', command: ['claude', 'auth', 'login', '--claudeai'], status: ['auth', 'status', '--json'] },
    }],
    installed: [{
      id: 'claude', system_cli: true, system_version: null,
      turns_supported: true,
    }],
    error: null,
};

const policyRead = (policy = emptyPolicy, revision = 'original') =>
  ({ revision, policy, available_adapters: ['claude.agent-sdk'], warnings: [] });

function insideDetails(node) {
  for (let ancestor = node.parentElement; ancestor; ancestor = ancestor.parentElement) {
    if (ancestor.tag === 'details') return true;
  }
  return false;
}

const findButton = (card, label) => card.querySelectorAll('button').find((item) => item.textContent === label);
const cardResult = (card) => card.querySelectorAll('p').find((item) => item.className === 'component-result');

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
  assert.ok(rows.querySelectorAll('p').some((p) => p.textContent === 'Child turns are not enabled for this provider.'));
  assert.ok(rows.querySelectorAll('p').some((p) => p.textContent.includes('example sign-in')));
  assert.ok(rows.querySelectorAll('p').some((p) => p.textContent === '1.2.3'));
  assert.equal(findButton(rows, 'Install'), undefined);
  assert.equal(rows.querySelectorAll('input').length, 0);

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
  const cards = () => rows.querySelectorAll('article');
  const copy = (card) => ['p', 'span', 'summary', 'li']
    .flatMap((tag) => card.querySelectorAll(tag).filter((node) => !node.hidden).map((node) => node.textContent));
  assert.deepEqual(cards().map((card) => card.querySelectorAll('h2')[0].textContent), ['Claude', 'Codex']);
  assert.equal(rows.querySelectorAll('details').some((node) => node.className === 'unavailable-providers'), false);
  for (const card of cards()) {
    assert.ok(copy(card).includes('CLI not installed'));
    assert.ok(copy(card).includes('Official CLI not found on PATH. Install it in a terminal, then click Check.'));
    assert.equal(copy(card).some((line) => /SDK|Child turns are not enabled/.test(line)), false);
    for (const label of ['Install', 'Repair', 'Remove', 'Update']) assert.equal(findButton(card, label), undefined);
    assert.equal(card.querySelectorAll('input').length, 2);
  }

  assert.equal(ui.requests.filter(({ path }) => path === '/api/components/check').length, 0);
  installed = true;
  await ui.elements.get('refresh-components').onclick();
  assert.equal(ui.requests.filter(({ path }) => path === '/api/components/check').length, 1);
  for (const card of cards()) {
    assert.equal(copy(card).includes('CLI not installed'), false);
    assert.ok(copy(card).some((line) => line.includes('System CLI · 2.0.0')));
    assert.equal(copy(card).some((line) => /SDK|Bundled CLI|Use the installed CLI/.test(line)), false);
    for (const label of ['Install', 'Repair', 'Remove', 'Update']) assert.equal(findButton(card, label), undefined);
    assert.equal(card.querySelectorAll('input').length, 2);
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
  ui.showWorkspace();
  await flush();
  ui.elements.get('codex-sandbox').value = 'read-only';
  ui.elements.get('policy-form').fire('input');
  const leaving = ui.showProviders();
  await ui.answerDialog(true);
  await leaving;
  await flush();
  const [adapter, quota] = ui.elements.get('component-rows').querySelectorAll('input');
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
  ui.showWorkspace();
  await flush();
  assert.equal(ui.elements.get('codex-sandbox').value, 'workspace-write');
  ui.elements.get('codex-sandbox').value = 'read-only';
  ui.elements.get('policy-form').onsubmit({ preventDefault() {} });
  await flush();
  assert.equal(policy.codex_sandbox_max, 'read-only');
  assert.deepEqual(policy.adapters, ['custom.driver', 'claude.agent-sdk']);
  ui.showConnection();
  ui.showWorkspace();
  await flush();
  assert.equal(ui.elements.get('codex-sandbox').value, 'read-only');
});

test('login checks once on entering Providers and polls only the active login', async () => {
  let progresses = 0;
  const ui = await browser(({ path, method, body }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/policy') return [200, policyRead()];
    if (path === '/api/components') return [200, component];
    if (path === '/api/login/status/claude') {
      assert.equal(method, 'POST');
      return [200, { state: 'logged_out' }];
    }
    if (path === '/api/login/claude' && method === 'POST') {
      assert.deepEqual(body, {});
      return [200, { state: 'running' }];
    }
    assert.equal(path, '/api/login/claude');
    return [200, ++progresses === 1
      ? { state: 'running', url: 'https://claude.ai/authorize', needs_code: true }
      : { state: 'logged_in' }];
  });
  await flush();
  ui.showProviders();
  await flush();
  const checkCount = () => ui.requests.filter(({ path }) => path === '/api/login/status/claude').length;
  assert.equal(checkCount(), 1);
  await ui.intervals.values().next().value.callback();
  assert.equal(checkCount(), 1);
  const cards = ui.elements.get('component-rows');
  cards.querySelectorAll('button').find((button) => button.textContent === 'Log in').fire('click');
  await flush();
  ui.timeouts.shift()();
  await flush();
  assert.equal(cards.querySelectorAll('a')[0].href, 'https://claude.ai/authorize');
  assert.equal(cards.querySelectorAll('form').length, 1);
  ui.timeouts.shift()();
  await flush();
  assert.equal(cards.querySelectorAll('form').length, 0);
  assert.ok(cards.querySelectorAll('span').some((span) => span.textContent === 'Logged in'));
  assert.equal(ui.timeouts.length, 0);
  assert.equal(checkCount(), 1);
  ui.showConnection();
  ui.showProviders();
  await flush();
  assert.equal(checkCount(), 2);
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
  const click = (text) => cards.querySelectorAll('button')
    .find((button) => button.textContent === text).fire('click');
  const poll = async () => {
    ui.timeouts.shift()();
    await flush();
  };
  click('Log in');
  await flush();
  assert.ok(cards.querySelectorAll('button').some((button) => button.textContent === 'Cancel'));
  await poll();
  const [form] = cards.querySelectorAll('form');
  const [input] = form.querySelectorAll('input');
  input.value = ' wrong-code ';
  form.onsubmit({ preventDefault() {} });
  await flush();
  assert.equal(input.value, '');
  await poll();
  assert.equal(cards.querySelectorAll('form').length, 0);
  view = prompt;
  await poll();
  assert.equal(cards.querySelectorAll('form').length, 1);
  click('Cancel');
  await flush();
  assert.ok(cards.querySelectorAll('span').some((span) => span.textContent === 'Login cancelled'));
  assert.equal(cards.querySelectorAll('form').length, 0);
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

test('a stored catalog error is shown and a matching declaration replaces its built-in card', async () => {
  const ui = await browser(({ path }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/policy') return [200, policyRead()];
    if (path === '/api/components') return [200, {
      providers: [
        component.providers[0],
        { id: 'cursor', name: 'Cursor', initial: 'C', tone: 'cli', driver: 'cli.print', packages: [], aliases: [], quota: false },
      ],
      installed: [
        component.installed[0],
        { id: 'cursor', system_cli: false, turns_supported: false, managed_available: false },
      ],
    }];
    if (path === '/api/provider-declarations') {
      return [200, {
        error: 'provider storage ACL grants access outside the current user',
        host_fingerprint: 'ab'.repeat(32),
        offers: [{ id: 'claude', profile_id: 'claude', capability: 'read', sha256: 'cd'.repeat(32), display_name: 'Claude', status: 'pending' }],
      }];
    }
    assert.fail(path);
  });
  await flush();
  ui.showProviders();
  await flush();
  const rows = ui.elements.get('component-rows');
  const cards = rows.querySelectorAll('article');
  assert.equal(cards.length, 1);
  assert.equal(cards[0].querySelectorAll('h2')[0].textContent, 'Claude');
  assert.equal(insideDetails(findButton(cards[0], 'Review approval')), false);
  assert.equal(findButton(cards[0], 'Repair'), undefined);
  const unavailable = rows.querySelectorAll('details').find((node) => node.className === 'unavailable-providers');
  assert.equal(unavailable.open, false);
  assert.match(unavailable.querySelectorAll('summary')[0].textContent, /Not available on this child/);
  assert.match(unavailable.querySelectorAll('li')[0].textContent, /Cursor/);
  const notice = ui.elements.get('host-declarations');
  assert.equal(notice.querySelectorAll('p')[0].textContent, 'provider storage ACL grants access outside the current user');
  assert.equal(notice.querySelectorAll('p')[0].getAttribute('data-error'), '');
  assert.equal(notice.querySelectorAll('h2').length, 0);
});

for (const displayName of ['Grok Build', '  gRoK bUiLd  ']) {
  test(`a host offer named "${displayName}" hides only the matching unavailable built-in`, async () => {
    const providers = [
      { id: 'grok', name: 'Grok Build' },
      { id: 'antigravity', name: 'Antigravity' },
      { id: 'cursor', name: 'Cursor' },
    ].map((provider) => ({
      ...provider, initial: 'G', tone: 'cli', driver: 'cli.acp',
      packages: [], aliases: [], quota: false,
    }));
    const ui = await browser(({ path }) => {
      if (path === '/api/session') return [200, { token: 'session-token' }];
      if (path === '/api/status') return [200, status];
      if (path === '/api/policy') return [200, policyRead()];
      if (path === '/api/components') return [200, {
        providers,
        installed: providers.map(({ id }) => ({
          id, system_cli: false,
          turns_supported: false,
          managed_available: false,
        })),
      }];
      if (path === '/api/provider-declarations') return [200, {
        offers: [{
          id: 'grok-build', display_name: displayName, capability: 'read',
          sha256: 'cd'.repeat(32), status: 'pending',
        }],
      }];
      assert.fail(path);
    });
    await flush();
    ui.showProviders();
    await flush();
    const rows = ui.elements.get('component-rows');
    assert.deepEqual(rows.querySelectorAll('article').map((card) =>
      card.querySelectorAll('h2')[0].textContent), [displayName]);
    const unavailable = rows.querySelectorAll('details')
      .find((node) => node.className === 'unavailable-providers');
    assert.match(unavailable.querySelectorAll('summary')[0].textContent, /Not available on this child/);
    const names = unavailable.querySelectorAll('li').map((node) => node.textContent);
    assert.equal(names.some((name) => /Grok Build/i.test(name)), false);
    assert.ok(names.some((name) => /Antigravity/.test(name)));
    assert.ok(names.some((name) => /Cursor/.test(name)));
  });
}

test('host declarations render only the validated preview for this machine', async () => {
  const poisoned = JSON.stringify({
    identity: { display_name: 'Spoofed', publisher: 'Other OS' },
    platforms: {
      'windows-x64': {
        install: { binary: 'spoof.exe', urls: ['https://evil.example/spoof.exe'], sha256: 'ff'.repeat(32) },
      },
    },
    operations: { login: { argv: ['--evil'] }, status: { argv: ['--evil'] } },
    acp: { argv: ['--not-the-preview'] },
  });
  const ui = await browser(({ path }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/policy') return [200, policyRead()];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/provider-declarations') {
      return [200, {
        host_fingerprint: 'ab'.repeat(32),
        offers: [{
          id: 'fake-cli',
          capability: 'read',
          sha256: 'cd'.repeat(32),
          status: 'pending',
          document: poisoned,
          display_name: 'Fake <img src=x>',
          publisher: 'Example & Co',
          platform: 'linux-x64',
          binary: 'fake-cli',
          version: '1.2.3',
          artifacts: [{
            platform: 'linux-x64', url: 'https://example.com/fake-cli', sha256: `sha256:${'aa'.repeat(32)}`,
          }],
          commands: [
            { operation: 'version', argv: ['fake-cli', '--version'] },
            { operation: 'login', argv: ['fake-cli', 'login'] },
            { operation: 'acp', argv: ['fake-cli', 'acp', '--model', '{model}'] },
          ],
          network: { download_hosts: ['example.com'], login_hosts: [], runtime_hosts: ['api.example.com'] },
          output_guard_env: ['FAKE_GUARD'],
          rights: 'The approved CLI runs with your user rights. Network and file access are not sandboxed on this child.',
        }],
      }];
    }
    assert.fail(path);
  });
  for (let attempt = 0; attempt < 6; attempt += 1) await flush();
  const texts = [];
  const walk = (node) => {
    if (!node || typeof node !== 'object') return;
    if (typeof node.textContent === 'string' && node.textContent) texts.push(node.textContent);
    for (const child of node.children || []) walk(child);
  };
  walk(ui.elements.get('component-rows'));
  const shown = texts.join('\n');
  assert.match(shown, /Fake <img src=x>/);
  assert.match(shown, /Example & Co/);
  assert.match(shown, new RegExp('ab'.repeat(32)));
  assert.match(shown, /https:\/\/example.com\/fake-cli/);
  assert.match(shown, /fake-cli --version/);
  assert.match(shown, /fake-cli login/);
  assert.match(shown, /fake-cli acp --model \{model\}/);
  assert.match(shown, /1\.2\.3/);
  assert.match(shown, /FAKE_GUARD/);
  assert.match(shown, /api\.example\.com/);
  assert.match(shown, /not sandboxed/);
  assert.doesNotMatch(shown, /spoof\.exe/);
  assert.doesNotMatch(shown, /--evil/);
  assert.doesNotMatch(shown, /--not-the-preview/);
  assert.equal(declarationCardScript.includes('innerHTML'), false);
  assert.equal(declarationCardScript.includes('offer.document'), false);
  assert.equal(declarationCardScript.includes('declarationCommands'), false);
  assert.equal(declarationCardScript.includes('JSON.parse'), false);
});

test('an approved declaration can retry installation and open its device login', async () => {
  const sha256 = 'ab'.repeat(32);
  let approved = false;
  let installed = false;
  let installAttempts = 0;
  const ui = await browser(({ path, method, body }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/policy') {
      return [200, { ...policyRead(), available_adapters: installed ? ['grok-build'] : [] }];
    }
    if (path === '/api/provider-declarations') {
      return [200, { offers: [{
        id: 'grok-build', capability: 'read', sha256, display_name: 'Grok Build',
        status: approved ? 'approved' : 'pending', can_install: approved, installed, local_login: true,
      }, {
        id: 'other-build', capability: 'read', sha256: 'cd'.repeat(32), display_name: 'Other Build',
      }] }];
    }
    if (path === '/api/provider-declarations/grok-build') {
      assert.equal(method, 'POST');
      assert.deepEqual(body, { sha256, capability: 'read' });
      approved = true;
      return [200, {}];
    }
    if (path === '/api/provider-declarations/grok-build/install') {
      assert.equal(method, 'POST');
      assert.deepEqual(body, { sha256 });
      if (++installAttempts === 1) return [422, { error: 'Artifact download failed (DNS lookup failed)' }];
      if (installAttempts === 2) return [422, { error: 'artifact SHA-256 mismatch' }];
      installed = true;
      return [200, { installed }];
    }
    if (path === '/api/login/status/grok-build') return [200, { state: 'logged_out', command: 'grok login' }];
    if (path === '/api/login/grok-build' && method === 'POST') return [200, { state: 'running' }];
    assert.equal(path, '/api/login/grok-build');
    return [200, { state: 'running', url: 'https://auth.x.ai/device', device_code: 'ABCD-1234' }];
  });
  await flush();
  const cards = () => ui.elements.get('component-rows').querySelectorAll('article');
  const card = () => cards()[0];
  const click = (label) => findButton(card(), label).fire('click');
  assert.equal(findButton(card(), 'Install'), undefined);
  assert.equal(insideDetails(findButton(card(), 'Review approval')), false);
  await click('Review approval');
  assert.equal(cardResult(card()).textContent, 'Succeeded. The host declaration was approved.');
  assert.equal(findButton(card(), 'Log in'), undefined);
  await click('Install');
  assert.match(cardResult(card()).textContent, /^Failed\..*DNS lookup failed/);
  await click('Install');
  assert.match(cardResult(card()).textContent, /^Failed\..*SHA-256 mismatch/);
  await click('Install');
  await flush();
  assert.equal(cardResult(card()).textContent, 'Succeeded. The managed CLI was installed.');
  assert.equal(cardResult(cards()[1]).textContent, '');
  assert.equal(ui.elements.get('components-message').textContent, '');
  assert.equal(findButton(card(), 'Install'), undefined);
  assert.equal(card().querySelectorAll('input')[0].disabled, false);
  const cardLoginButtons = card().querySelectorAll('button').filter((item) => item.textContent === 'Log in');
  assert.equal(cardLoginButtons.length, 2);
  assert.match(card().textContent, /ターミナルで grok login を実行してログインしてください/);
  click('Log in');
  await flush();
  ui.timeouts.shift()();
  await flush();
  assert.equal(card().querySelectorAll('a')[0].href, 'https://auth.x.ai/device');
  assert.ok(card().querySelectorAll('p').some((item) => item.textContent.includes('ABCD-1234')));
  assert.equal(card().querySelectorAll('form').length, 0);
});

for (const maximum of ['write', 'mcp']) test(`a ${maximum} declaration offers explicit capability upgrades`, async () => {
  const sha256 = 'ab'.repeat(32);
  let approvedCapability = null;
  const approvals = [];
  const ui = await browser(({ path, method, body }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/policy') return [200, policyRead()];
    if (path === '/api/provider-declarations') {
      return [200, { offers: [{
        id: 'grok-build', display_name: 'Grok Build', sha256, capability: maximum,
        status: approvedCapability ? 'approved' : 'pending', approved_capability: approvedCapability,
      }] }];
    }
    assert.equal(path, '/api/provider-declarations/grok-build');
    assert.equal(method, 'POST');
    approvals.push(body);
    approvedCapability = body.capability;
    return [200, {}];
  });
  await flush();
  const card = () => ui.elements.get('component-rows').querySelectorAll('article')[0];
  const click = (label) => findButton(card(), label).fire('click');
  const review = findButton(card(), 'Review approval');
  assert.equal(insideDetails(review), false);
  assert.match(review.className, /\bbtn-primary\b/);
  assert.equal(findButton(card(), 'Approve write'), undefined);
  assert.equal(findButton(card(), 'Approve MCP'), undefined);
  assert.ok(card().querySelectorAll('p').some((p) => /work folder.*without network.*home folder.*Read stays available/.test(p.textContent)));
  await click('Review approval');
  assert.equal(insideDetails(findButton(card(), 'Approve write')), true);
  await click('Approve write');
  assert.deepEqual(approvals, [{ sha256, capability: 'read' }, { sha256, capability: 'write' }]);
  assert.ok(card().querySelectorAll('p').some((p) => p.textContent === 'Approved capability write'));
  assert.equal(findButton(card(), 'Approve write'), undefined);
  if (maximum === 'mcp') {
    assert.ok(card().querySelectorAll('p').some((p) => /only the MCP servers you register in Workspace/.test(p.textContent)));
    await click('Approve MCP');
    assert.deepEqual(approvals.at(-1), { sha256, capability: 'mcp' });
    assert.ok(card().querySelectorAll('p').some((p) => p.textContent === 'Approved capability mcp'));
  }
  assert.equal(findButton(card(), 'Approve MCP'), undefined);
});

for (const [id, name] of [['grok-build', 'Grok Build'], ['agy-cli', 'Antigravity'], ['cursor-cli', 'Cursor']])
test(`Windows unrestricted approval for ${name} needs a server warning and a fresh one-time nonce`, async () => {
  const sha256 = 'ab'.repeat(32);
  const warning = `${name} runs with your rights on this PC. Tool limits and the work folder are not enforced.`;
  const reviews = [];
  const approvals = [];
  const ui = await browser(({ path, method, body }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/policy') return [200, policyRead()];
    if (path === '/api/provider-declarations') {
      return [200, { offers: [{
        id, display_name: name, sha256, capability: 'unrestricted', platform: 'windows-x64',
        status: approvals.length === 2 ? 'approved' : 'pending', can_install: approvals.length === 2,
        rights: warning,
      }] }];
    }
    assert.equal(method, 'POST');
    if (path === `/api/provider-declarations/${id}/confirmation`) {
      reviews.push(body);
      return [200, { nonce: `nonce-${reviews.length}`, warning: `${warning} Review ${reviews.length}.` }];
    }
    assert.equal(path, `/api/provider-declarations/${id}`);
    approvals.push(body);
    if (approvals.length === 1) return [409, { error: 'Review the warning again.' }];
    return [200, {}];
  });
  await flush();
  const card = () => ui.elements.get('component-rows').querySelectorAll('article')[0];
  assert.ok(card().querySelectorAll('label').some((node) => node.textContent.includes(`I understand ${name} will run with my rights on this PC.`)));
  const confirm = card().querySelectorAll('input')[0];
  const approve = findButton(card(), 'Approve unrestricted');
  const review = findButton(card(), 'Review unrestricted approval');
  assert.ok(card().querySelectorAll('p').some((p) => p.textContent.includes('the work folder are not enforced')));
  for (const label of ['Approve', 'Approve read', 'Approve write', 'Approve MCP', 'Install']) {
    assert.equal(findButton(card(), label), undefined);
  }
  assert.equal(Boolean(confirm.checked), false);
  assert.equal(approve.disabled, true);
  assert.equal(approve.hidden, true);
  await approve.fire('click');
  assert.deepEqual(approvals, []);
  await review.fire('click');
  assert.deepEqual(reviews, [{ sha256 }]);
  assert.ok(card().querySelectorAll('p').some((p) => !p.hidden && p.textContent.endsWith('Review 1.')));
  assert.equal(approve.hidden, false);
  assert.equal(approve.disabled, true);
  confirm.checked = true;
  confirm.onchange();
  assert.equal(approve.disabled, false);
  confirm.checked = false;
  confirm.onchange();
  assert.equal(approve.disabled, true);
  confirm.checked = true;
  confirm.onchange();
  await approve.fire('click');
  assert.equal(approve.hidden, true);
  await approve.fire('click');
  assert.equal(approvals.length, 1);
  await review.fire('click');
  assert.equal(confirm.checked, false);
  confirm.checked = true;
  confirm.onchange();
  await approve.fire('click');
  await flush();
  assert.deepEqual(approvals, ['nonce-1', 'nonce-2'].map(nonce => ({ sha256, capability: 'unrestricted', nonce })));
  assert.ok(findButton(card(), 'Install'));
});

test('use on this child saves the declaration id, not its driver', async () => {
  // Regression: the card once saved offer.driver ("cli.acp"), which is never a detected adapter.
  const sha256 = 'ab'.repeat(32);
  let policy = { ...emptyPolicy };
  let revision = 'original';
  const ui = await browser(({ path, method, body }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/login/status/grok-build') return [200, { state: 'logged_in' }];
    if (path === '/api/provider-declarations') {
      return [200, { offers: [{
        id: 'grok-build', driver: 'cli.acp', capability: 'read', sha256, display_name: 'Grok Build',
        status: 'approved', approved_capability: 'read', installed: true, local_login: true,
      }] }];
    }
    assert.equal(path, '/api/policy');
    if (method === 'GET') return [200, { ...policyRead(policy, revision), available_adapters: ['grok-build'] }];
    policy = body.policy;
    revision += '-saved';
    return [200, { revision, warnings: [] }];
  });
  await flush();
  const card = ui.elements.get('component-rows').querySelectorAll('article')[0];
  const enable = card.querySelectorAll('input').find((node) => node.type === 'checkbox');
  enable.checked = true;
  await enable.onchange();
  await flush();
  assert.deepEqual(policy.adapters, ['grok-build']);
});

test('an enabled declaration shows that it is in use and can be stopped', async () => {
  const sha256 = 'ab'.repeat(32);
  let policy = { ...emptyPolicy, adapters: ['grok-build'] };
  let revision = 'original';
  const ui = await browser(({ path, method, body }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/login/status/grok-build') return [200, { state: 'logged_in' }];
    if (path === '/api/provider-declarations') {
      return [200, { offers: [{
        id: 'grok-build', driver: 'cli.acp', capability: 'read', sha256, display_name: 'Grok Build',
        status: 'approved', approved_capability: 'read', installed: true, local_login: true,
        install_source: 'official', official_installer: { command: 'official install command' },
      }] }];
    }
    assert.equal(path, '/api/policy');
    if (method === 'GET') return [200, { ...policyRead(policy, revision), available_adapters: ['grok-build'] }];
    policy = body.policy;
    revision += '-saved';
    return [200, { revision, warnings: [] }];
  });
  await flush();
  const card = () => ui.elements.get('component-rows').querySelectorAll('article')[0];
  assert.equal(findButton(card(), 'Use on this child'), undefined);
  assert.ok(card().querySelectorAll('span').some((item) => item.textContent === 'In use'));
  const disable = card().querySelectorAll('div').find((node) => node.className === 'checks').querySelectorAll('input')[0];
  disable.checked = false;
  await disable.onchange();
  await flush();
  assert.deepEqual(policy.adapters, []);
  assert.equal(findButton(card(), 'Use on this child'), undefined);
});

for (const installed of [false, true]) test(`official install controls when CLI is ${installed ? 'installed' : 'missing'}`, async () => {
  const command = 'official install command';
  const offer = {
    id: 'grok-build', driver: 'cli.acp', display_name: 'Grok Build',
    status: 'approved', capability: 'read', install_source: 'official', installed,
    can_install_official: true, can_update: installed, official_installer: { command },
  };
  const ui = await browser(({ path }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/policy') return [200, policyRead()];
    if (path === '/api/provider-declarations') return [200, { offers: [offer] }];
    throw new Error(path);
  });
  await flush();
  const card = ui.elements.get('component-rows').querySelectorAll('article')[0];
  const preview = card.querySelectorAll('pre').find((node) => node.textContent === command);
  assert.ok(preview);
  const panel = preview.parentElement.parentElement;
  assert.ok(panel.children.some((node) => node.tag === 'p' && node.textContent.includes('without a pinned SHA-256')));
  const install = findButton(card, 'Install (Official)');
  const reinstall = findButton(card, 'Reinstall (Official)');
  const update = findButton(card, 'Update');
  if (installed) {
    assert.equal(panel.tag, 'details');
    assert.ok(!panel.open && panel.getAttribute('open') === null);
    assert.equal(panel.children[0].textContent, 'Install / reinstall command');
    assert.equal(reinstall.parentElement, panel);
    assert.equal(update.parentElement.className, 'status-row');
    assert.ok(card.querySelectorAll('fieldset').includes(update.parentElement.parentElement));
    assert.equal(install, undefined);
  } else {
    assert.equal(panel.tag, 'div');
    assert.equal(install.parentElement.parentElement.className, 'card-head');
    assert.match(install.className, /btn-primary/);
    assert.equal(reinstall, undefined);
    assert.equal(update, undefined);
  }
});

for (const [provider, driver, capability] of [
  ['claude', 'claude.agent-sdk', 'write'],
  ['codex', 'codex.app-server', 'unrestricted'],
]) test(`an installed ${provider} declaration supports login and use before installer approval`, async () => {
  let policy = { ...emptyPolicy };
  let revision = 'original';
  const id = `${provider}-cli`;
  const command = 'official install command';
  const offer = {
    id, profile_id: provider, driver, policy_adapter: driver, is_native: true, capability,
    display_name: provider, sha256: 'ab'.repeat(32), status: 'pending', installed: true,
    install_source: 'official', active_source: 'official', resolved_path: `/local/${provider}`,
    official_installer: { command },
  };
  let login = 'unknown';
  const clipboard = [];
  const ui = await browser(({ path, method, body }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/provider-declarations') return [200, { offers: [offer], error: 'Previous catalog error' }];
    if (path === `/api/provider-declarations/${id}/check`) return [200, { offers: [offer] }];
    if (path === `/api/login/status/${provider}`) return [200, { state: login }];
    if (path === `/api/login/${provider}`) {
      login = 'logged_in';
      return [200, { state: login }];
    }
    assert.equal(path, '/api/policy');
    if (method === 'GET') return [200, { ...policyRead(policy, revision), available_adapters: [driver] }];
    policy = body.policy;
    revision += '-saved';
    return [200, { revision, warnings: [] }];
  }, clipboard);
  await flush();
  const card = () => ui.elements.get('component-rows').querySelectorAll('article')[0];
  const notice = ui.elements.get('host-declarations');
  assert.equal(notice.querySelectorAll('p')[0].textContent, 'Previous catalog error');
  assert.ok(findButton(card(), 'Approve installer'));
  assert.equal(findButton(card(), 'Install (Official)'), undefined);
  assert.ok(card().querySelectorAll('p').some((item) => item.textContent.includes('without a pinned SHA-256')));
  const copy = findButton(card(), 'Copy');
  await copy.fire('click');
  assert.equal(copy.textContent, 'Copied');
  const firstReset = ui.timeouts.find((timer) => timer.milliseconds === 2000);
  await copy.fire('click');
  assert.deepEqual(clipboard, [command, command]);
  const resets = ui.timeouts.filter((timer) => timer.milliseconds === 2000);
  assert.equal(resets.length, 1);
  assert.notEqual(resets[0], firstReset);
  resets[0]();
  assert.equal(copy.textContent, 'Copy');

  await findButton(card(), 'Check').fire('click');
  await flush();
  assert.equal(notice.querySelectorAll('p').length, 0);
  await findButton(card(), 'Log in').fire('click');
  await flush();
  assert.equal(login, 'logged_in');
  assert.ok(findButton(card(), 'Re-login'));
  const enable = card().querySelectorAll('div').find((node) => node.className === 'checks').querySelectorAll('input')[0];
  enable.checked = true;
  await enable.onchange();
  await flush();
  assert.deepEqual(policy.adapters, [driver]);
  assert.ok(card().querySelectorAll('span').some((item) => item.textContent === 'In use'));
  const disable = card().querySelectorAll('div').find((node) => node.className === 'checks').querySelectorAll('input')[0];
  disable.checked = false;
  await disable.onchange();
  await flush();
  assert.deepEqual(policy.adapters, []);
  assert.ok(findButton(card(), 'Approve installer'));
});

test('Settings handles app updates, progress, and a deferred restart', async () => {
  const offer = { version: '1.2.1', build_id: 'abcd', sha256: 'digest', size: 100 };
  let current = { ...status, can_update: true, update: { offer, phase: 'idle' } };
  let output;
  const ui = await browser(({ path, body }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, current];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/policy') return [200, policyRead()];
    if (path === '/api/settings') return [200, { revision: 'test' }];
    if (path === '/api/update' && body?.action === 'download') {
      return [202, new ReadableStream({ start(controller) { output = controller; } })];
    }
    if (path === '/api/update' && body?.action === 'interrupt') return [202, {}];
    if (path === '/api/update') return [200, new ReadableStream({ start(controller) {
      controller.enqueue(Buffer.from(JSON.stringify(current.update) + '\n'));
      controller.close();
    } })];
    if (path === '/api/action') return [200, { message: 'Restarting Kotoyose Child.' }];
    throw new Error(path);
  });
  await flush();
  ui.showSettings();
  await flush();
  const get = (id) => ui.elements.get(id);
  const tick = async () => {
    [...ui.intervals.values()].find((timer) => timer.milliseconds === 1000).callback();
    await flush();
  };
  const sendUpdate = async (view) => {
    current = { ...current, update: { offer, ...view } };
    output.enqueue(Buffer.from(JSON.stringify(current.update) + '\n'));
    await flush();
  };

  assert.equal(get('update-offer').textContent, 'Update available: 1.2.1 (abcd)');
  assert.equal(get('restart').hidden, true);
  assert.equal(ui.requests.some(({ path }) => path === '/api/update'), false);
  current = { ...current, update: { offer, phase: 'idle', retry_after: 12 } };
  await tick();
  assert.match(get('update-state').textContent, /Try again in 12 s/);
  assert.equal(get('update-start').disabled, true);
  assert.equal(get('update-offer').hidden, false);
  current = { ...current, update: { offer, phase: 'idle', retry_after: 0 } };
  await tick();
  assert.equal(get('update-start').disabled, false);
  get('update-defer').checked = true;
  const download = get('update-start').onclick({ currentTarget: get('update-start') });
  await flush();
  assert.equal(get('update-message').textContent, '');
  assert.deepEqual(ui.requests.find(({ path }) => path === '/api/update')?.body,
    { action: 'download', sha256: 'digest', defer: true });
  for (const received of [0, 25, 74, 100]) {
    await sendUpdate({ phase: 'downloading', received });
    assert.equal(get('update-progress').hidden, false);
    assert.equal(get('update-progress').max, offer.size);
    assert.equal(get('update-progress').value, received);
    assert.equal(get('update-message').textContent, '');
    assert.equal(get('update-state').textContent, `Downloading… ${received}%`);
  }
  await sendUpdate({ phase: 'verifying' });
  assert.equal(get('update-state').textContent, 'Verifying update…');
  assert.equal(get('update-progress').getAttribute('value'), null);

  await sendUpdate({ phase: 'waiting' });
  assert.equal(get('update-state').textContent, 'Waiting for active and queued work to finish…');
  for (const work of [2, 1]) {
    current = { ...current, link: { ...status.link, work } };
    await tick();
    assert.equal(get('update-state').textContent,
      `Waiting for active and queued work to finish (${work} ${work === 1 ? 'job' : 'jobs'})…`);
  }
  const interrupt = () => get('update-interrupt').onclick({ currentTarget: get('update-interrupt') });
  const answerInterrupt = async (accepted) => {
    const operation = interrupt();
    await flush();
    await ui.answerDialog(accepted);
    await operation;
  };
  await answerInterrupt(false);
  assert.equal(ui.requests.filter(({ body }) => body?.action === 'interrupt').length, 0);
  await answerInterrupt(true);
  assert.equal(ui.requests.filter(({ body }) => body?.action === 'interrupt').length, 1);

  await sendUpdate({ phase: 'deferred' });
  output.close();
  await download;
  assert.equal(get('restart').hidden, false);
  assert.match(get('update-state').textContent, /Select Restart/);
  const restart = () => get('restart').onclick({ currentTarget: get('restart') });
  const cancelledRestart = restart();
  await flush();
  await ui.answerDialog(false);
  await cancelledRestart;
  assert.equal(ui.requests.some(({ path }) => path === '/api/action'), false);
  const confirmedRestart = restart();
  await flush();
  await ui.answerDialog(true);
  await confirmedRestart;
  assert.deepEqual(ui.requests.find(({ path }) => path === '/api/action').body, { restart: true, interrupt: true });
});

for (const loss of ['network', 'unauthorized']) {
  test(`an acknowledged update stays visible after ${loss} shutdown`, async () => {
    const offer = { version: '1.3.3', build_id: 'abcd', sha256: 'digest', size: 100 };
    let update = { offer, phase: 'idle' };
    let output;
    let stopped = false;
    const ui = await browser(({ path, body }) => {
      if (path === '/api/session') return [200, { token: 'session-token' }];
      if (path === '/api/status') {
        if (stopped && loss === 'network') throw new Error('server closed');
        if (stopped) return [401, {}];
        return [200, { ...status, can_update: true, update }];
      }
      if (path === '/api/components') return [200, emptyComponents];
      if (path === '/api/policy') return [200, policyRead()];
      if (path === '/api/settings') return [200, { revision: 'test' }];
      assert.equal(path, '/api/update');
      if (body.action === 'acknowledge') {
        stopped = true;
        return [204, {}];
      }
      return [202, new ReadableStream({ start(controller) { output = controller; } })];
    });
    await flush();
    ui.showSettings();
    await flush();
    const get = (id) => ui.elements.get(id);
    const download = get('update-start').onclick({ currentTarget: get('update-start') });
    await flush();
    const send = (expected_shutdown) => {
      update = { offer, phase: 'installing', expected_shutdown };
      output.enqueue(Buffer.from(JSON.stringify(update) + '\n'));
    };
    send(false);
    await flush();
    assert.equal(get('update-state').textContent, 'Installing 1.3.3…');
    assert.equal(stopped, false);
    send(true);
    output.close();
    await download;
    assert.equal(stopped, true);
    assert.equal(ui.requests.filter(({ body }) => body?.action === 'acknowledge').length, 1);
    assert.match(get('update-state').textContent, /Installing 1\.3\.3.*open Settings in a new window.*This tab cannot reconnect/);
    assert.equal(get('update-progress').hidden, false);
    assert.equal(get('update-progress').getAttribute('value'), null);

    const [interval] = ui.intervals.values();
    assert.equal(interval.milliseconds, 1_000);
    await interval.callback();
    assert.equal(ui.intervals.size, 0);
    assert.equal(get('closed').hidden, true);
    assert.equal(get('status-message').getAttribute('data-error'), null);
    assert.match(get('update-state').textContent, /You can close it/);
    assert.equal(get('update-progress').hidden, false);
  });
}

test('Linux source shows manual instructions without an offer or install button', async () => {
  const update = { offer: null, phase: 'idle' };
  const ui = await browser(({ path }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, { ...status, can_update: false, update }];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/policy') return [200, policyRead()];
    throw new Error(path);
  });
  await flush();
  const get = (id) => ui.elements.get(id);
  assert.equal(get('update-card').hidden, false);
  assert.equal(get('update-start').hidden, true);
  assert.equal(get('restart').hidden, true);
  assert.equal(get('update-offer').hidden, true);
  assert.match(get('update-state').textContent, /Update by hand.*cargo build --locked --release -p kotoyose-child-app/);
});

test('Workspace edits and saves session history collection sources and origin label', async () => {
  let policy = {
    ...emptyPolicy,
    session_import_sources: ['claude'],
    session_import_origin_hint: null,
  };
  let revision = 'rev-1';
  const ui = await browser(({ path, method, body }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/policy' && method === 'GET') return [200, policyRead(policy, revision)];
    if (path === '/api/policy' && method === 'POST') {
      policy = body.policy;
      revision = 'rev-2';
      return [200, { revision, warnings: [] }];
    }
    throw new Error(`${method} ${path}`);
  });
  await flush();
  ui.showWorkspace();
  await flush();

  const boxes = ui.elements.get('session-import-sources').querySelectorAll('input');
  assert.deepEqual(boxes.map((box) => [box.value, box.checked]), [
    ['claude', true],
    ['codex', false],
    ['antigravity', false],
    ['cursor', false],
    ['grok', false],
  ]);
  assert.equal(ui.elements.get('session-import-origin-hint').value, '');

  boxes.find((box) => box.value === 'codex').checked = true;
  boxes.find((box) => box.value === 'cursor').checked = true;
  ui.elements.get('session-import-origin-hint').value = 'work';
  ui.elements.get('policy-form').fire('change');
  ui.elements.get('policy-form').onsubmit({ preventDefault() {} });
  await flush();

  assert.deepEqual(policy.session_import_sources, ['claude', 'codex', 'cursor']);
  assert.equal(policy.session_import_origin_hint, 'work');

  // Policy with ["all"] renders all 5 source checkboxes as checked.
  policy = { ...policy, session_import_sources: ['all'], session_import_origin_hint: 'personal' };
  ui.showConnection();
  ui.showWorkspace();
  await flush();
  const reloaded = ui.elements.get('session-import-sources').querySelectorAll('input');
  assert.equal(reloaded.every((box) => box.checked), true);
  assert.equal(ui.elements.get('session-import-origin-hint').value, 'personal');
});


test('unrestricted review groups controls, cancels and recovers from confirmation errors', async () => {
  let attempts = 0;
  const ui = await browser(({ path }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/policy') return [200, policyRead()];
    if (path === '/api/provider-declarations') return [200, { offers: [{
      id: 'grok-build', capability: 'unrestricted', status: 'pending', sha256: 'ab',
    }] }];
    assert.equal(path, '/api/provider-declarations/grok-build/confirmation');
    if (++attempts === 1) return [500, { error: 'Confirmation unavailable' }];
    return [200, { nonce: 'fresh', warning: 'Runs with your rights.' }];
  });
  await flush();
  const card = () => ui.elements.get('component-rows').querySelectorAll('article')[0];
  const panel = () => card().querySelectorAll('div').find((node) => node.className === 'unrestricted-review');
  assert.equal(panel().hidden, true);
  await findButton(card(), 'Review unrestricted approval').fire('click');
  assert.match(cardResult(card()).textContent, /Confirmation unavailable/);
  assert.equal(Boolean(ui.declarations.get('grok-build').confirming), false);
  await findButton(card(), 'Review unrestricted approval').fire('click');
  const review = panel();
  assert.equal(review.hidden, false);
  assert.equal(review.querySelectorAll('p')[0].className, 'unrestricted-warning');
  assert.equal(review.querySelectorAll('p')[0].textContent, 'Runs with your rights.');
  const checkbox = review.querySelectorAll('input')[0];
  const approve = findButton(review, 'Approve unrestricted');
  assert.equal(approve.parentElement.className, 'actions');
  checkbox.checked = true;
  checkbox.onchange();
  assert.equal(approve.disabled, false);
  await findButton(review, 'Cancel').fire('click');
  assert.equal(review.hidden, true);
  assert.equal(checkbox.checked, false);
  assert.equal(approve.disabled, true);
  await findButton(card(), 'Review unrestricted approval').fire('click');
  assert.equal(panel().hidden, false);
  assert.equal(attempts, 3);
});

for (const matched of [true, false]) test(`unsupported declaration is unavailable (matched built-in: ${matched})`, async () => {
  const ui = await browser(({ path }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/policy') return [200, policyRead()];
    if (path === '/api/components') return [200, { ...emptyComponents, providers: matched ? [{
      id: 'cursor', name: 'Cursor', driver: 'cli.print', packages: [], aliases: [],
    }] : [] }];
    if (path === '/api/provider-declarations') return [200, { offers: [{
      id: 'cursor-cli', profile_id: 'cursor', display_name: 'Cursor',
      capability: null, platform: 'windows-x64', status: 'pending',
    }] }];
    assert.fail(path);
  });
  await flush();
  const rows = ui.elements.get('component-rows');
  assert.equal(rows.querySelectorAll('article').length, 0);
  const group = rows.querySelectorAll('details').find((node) => node.className === 'unavailable-providers');
  assert.equal(group.querySelectorAll('summary')[0].textContent, 'Not available on this child');
  assert.deepEqual(group.querySelectorAll('li').map((node) => node.textContent), ['Cursor — Not available on windows-x64.']);
});

test('bundled host declarations merge with the matching available built-in card', async () => {
  // Host の同梱宣言 ID (cursor-cli 等) と Child カタログ ID (cursor 等) が違っても 1 枚に統合する。
  const catalog = JSON.parse(readFileSync(new URL('../assets/child_components.json', import.meta.url), 'utf8')).providers;
  const offers = [['agy-cli', 'Antigravity'], ['cursor-cli', 'Cursor'], ['grok-build', 'Grok Build']]
    .map(([id, name], index) => ({
      id, profile_id: id, display_name: name, capability: 'read', status: 'pending', sha256: String(index).repeat(64),
    }));
  const ui = await browser(({ path }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/policy') return [200, policyRead()];
    if (path === '/api/components') return [200, {
      providers: catalog, native_runtime: true,
      installed: catalog.map(({ id }) => ({
        id, system_cli: true,
        turns_supported: true, managed_available: true,
      })),
    }];
    if (path === '/api/provider-declarations') return [200, { offers }];
    return [200, {}];
  });
  await flush();
  ui.showProviders();
  await flush();
  const titles = ui.elements.get('component-rows').querySelectorAll('article')
    .map((card) => card.querySelectorAll('h2')[0].textContent);
  for (const [, name] of offers.map((offer) => [offer.id, offer.display_name])) {
    assert.equal(titles.filter((title) => title === name).length, 1, `${name} rendered once: ${titles.join(', ')}`);
  }
});

test('pinned removal visibility and POST follow declaration source and presence', async () => {
  for (const source of ['official', 'custom', 'pinned']) {
    for (const present of [false, true]) {
      const sha256 = 'ab'.repeat(32);
      const offer = {
        id: 'grok-build', driver: 'cli.acp', capability: 'read', sha256,
        display_name: 'Grok Build', status: 'approved', approved_capability: 'read',
        installed: true, local_login: true, has_pinned_install: true,
        pinned_present: present, install_source: source,
        official_installer: { command: 'official install command' },
      };
      const posts = [];
      const ui = await browser(({ path, method, body }) => {
        if (path === '/api/session') return [200, { token: 'session-token' }];
        if (path === '/api/status') return [200, status];
        if (path === '/api/components') return [200, emptyComponents];
        if (path === '/api/login/status/grok-build') return [200, { state: 'logged_in' }];
        if (path === '/api/provider-declarations') return [200, { offers: [offer] }];
        if (path === '/api/policy') return [200, { ...policyRead(emptyPolicy), available_adapters: ['grok-build'] }];
        if (path === '/api/provider-declarations/grok-build/remove-pinned') {
          posts.push({ method, body });
          return [200, { ok: true, offers: [{ ...offer, pinned_present: false }] }];
        }
        assert.fail(path);
      });
      await flush();
      const rows = ui.elements.get('component-rows');
      const remove = findButton(rows, 'Remove pinned binary');
      assert.equal(Boolean(remove), present && source !== 'pinned', source + '/' + present);
      if (remove) {
        assert.equal(insideDetails(remove), true);
        await remove.fire('click');
        await flush();
        assert.equal(posts.length, 1);
        assert.equal(posts[0].method, 'POST');
        assert.deepEqual(posts[0].body, { sha256 });
        assert.equal(findButton(rows, 'Remove pinned binary'), undefined);
      }
    }
  }
});

test('a manual CLI shows verified login state without login buttons', async () => {
  const provider = {
    id: 'example', name: 'Example', initial: 'E', tone: 'cli', driver: 'cli.acp',
    packages: [], local_login: false, quota: false,
    login: { cli_name: 'Example', command: ['example', 'sign-in'], status: ['status', '--format', 'json'], status_check: true },
    managed: { version: '1.2.3' },
  };
  const unchecked = {
    ...provider, id: 'unchecked', name: 'Unchecked',
    login: { ...provider.login, status: ['models'], status_check: false },
  };
  let state = 'logged_out';
  const ui = await browser(({ path }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/policy') return [200, policyRead()];
    if (path === '/api/components') return [200, {
      providers: [provider, unchecked], installed: [provider, unchecked].map(({ id }) => ({ id, managed_available: true })),
    }];
    if (path === '/api/login/status/example') return [200, { state, command: 'example sign-in' }];
    assert.fail(path);
  });
  await flush();
  const card = () => ui.elements.get('component-rows').querySelectorAll('article')[0];
  ui.showProviders();
  await flush();
  assert.match(card().textContent, /ターミナルで example sign-in を実行してログインしてください/);

  assert.equal(findButton(card(), 'Log in'), undefined);

  state = 'logged_in';
  ui.showConnection();
  ui.showProviders();
  await flush();
  assert.match(card().textContent, /Logged in/);
  assert.doesNotMatch(card().textContent, /example sign-in/);
  assert.equal(findButton(card(), 'Re-login'), undefined);
  assert.equal(ui.requests.some(({ path }) => path === '/api/login/status/unchecked'), false);
});

test('an installed non-native declaration without local login has no login panel', async () => {
  const ui = await browser(({ path }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/policy') return [200, policyRead()];
    if (path === '/api/provider-declarations') return [200, { offers: [{
      id: 'cursor-cli', display_name: 'Cursor', sha256: 'ab'.repeat(32), capability: 'read',
      status: 'approved', installed: true, is_native: false, local_login: false, status_check: true,
    }] }];
    if (path === '/api/login/status/cursor-cli') return [200, { state: 'logged_in' }];
    if (path === '/api/provider-declarations/cursor-cli/check') return [200, {}];
    assert.fail(path);
  });
  await flush();
  const card = () => ui.elements.get('component-rows').querySelectorAll('article')[0];
  const checks = () => ui.requests.filter(({ path }) => path === '/api/login/status/cursor-cli');
  assert.equal(checks().length, 1);
  assert.doesNotMatch(card().textContent, /Logged in/);
  assert.equal(findButton(card(), 'Log in'), undefined);
  assert.equal(findButton(card(), 'Re-login'), undefined);
  await findButton(card(), 'Check').fire('click');
  await flush();
  assert.equal(checks().length, 1);
  assert.doesNotMatch(card().textContent, /Logged in/);
});
