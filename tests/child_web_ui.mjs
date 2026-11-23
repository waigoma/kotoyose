import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { runInNewContext } from 'node:vm';

const asset = (name) => readFileSync(new URL(`../child-app/src/web/${name}`, import.meta.url), 'utf8');
const script = asset('app.js');
const emptyPolicy = { workspace_roots: [], adapters: [], mcp: {}, logins: [] };
const status = {
  link: { connection: 'connected', runner: false, work: 0 },
  version: 'test',
  runner_bytes: 0,
};

class Element {
  children = [];
  listeners = new Map();
  attributes = new Map();
  classList = { toggle() {} };
  hidden = false;
  disabled = false;
  textContent = '';

  get childElementCount() { return this.children.length; }
  append(...children) { this.children.push(...children); }
  replaceChildren() { this.children = []; }
  setAttribute(name, value) { this.attributes.set(name, value); }
  removeAttribute(name) { this.attributes.delete(name); }
  toggleAttribute(name, enabled) {
    if (enabled) this.setAttribute(name, '');
    else this.removeAttribute(name);
  }
  addEventListener(name, callback) { this.listeners.set(name, callback); }
  querySelectorAll() { return []; }
}

function browser(reply) {
  const elements = new Map(Array.from(asset('index.html').matchAll(/\bid="([^"]+)"/g),
    ([, id]) => [id, new Element()]));
  elements.get('closed').hidden = true;
  elements.get('policy-inputs').disabled = true;
  const pageIds = ['status', 'enrollment', 'policy', 'settings'];
  const pages = pageIds.map((id) => Object.assign(elements.get(id), { id, hidden: id !== 'status' }));
  const tabs = pageIds.map((page) => Object.assign(new Element(), { dataset: { page } }));
  const select = (page) => tabs.find((tab) => tab.dataset.page === page).listeners.get('click')();
  const intervals = new Map();
  const requests = [];
  const location = { hash: '#open-code', pathname: '/' };
  const document = new Element();
  document.visibilityState = 'visible';
  document.getElementById = (id) => elements.get(id);
  document.querySelectorAll = (selector) => {
    if (selector === 'nav button') return tabs;
    if (selector === '.page') return pages;
    return [];
  };
  let timerId = 0;

  runInNewContext(script, {
    document,
    location,
    history: { replaceState: () => { location.hash = ''; } },
    setInterval: (callback, milliseconds) => {
      intervals.set(++timerId, { callback, milliseconds });
      return timerId;
    },
    clearInterval: (id) => intervals.delete(id),
    fetch: async (path, options) => {
      const request = {
        path,
        method: options.method ?? 'GET',
        authorization: options.headers.Authorization,
        credentials: options.credentials,
        body: options.body && JSON.parse(options.body),
      };
      requests.push(request);
      const [statusCode, data] = reply(request);
      return { status: statusCode, ok: statusCode === 200, json: async () => data };
    },
  });

  return {
    elements, intervals, location, requests,
    showPolicy: () => select('policy'),
    showSettings: () => select('settings'),
    visibility: (value) => {
      document.visibilityState = value;
      document.listeners.get('visibilitychange')();
    },
  };
}

const flush = () => new Promise((resolve) => setImmediate(resolve));

test('a visible policy tab heartbeats every minute and stops when hidden or closed', async () => {
  let sessionOpen = true;
  const ui = browser(({ path }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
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
  ui.showPolicy();
  await flush();
  ui.elements.get('policy-form').oninput();
  const [interval] = ui.intervals.values();
  assert.equal(interval.milliseconds, 60_000);
  await interval.callback();
  assert.deepEqual(ui.requests.at(-1), {
    path: '/api/status', method: 'GET', authorization: 'Bearer session-token',
    credentials: 'omit', body: undefined,
  });
  assert.equal(ui.requests.filter(({ path }) => path === '/api/policy').length, 1);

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
  const ui = browser(({ path, method }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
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
  ui.showPolicy();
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


test('the enrollment tab opens first and log text is displayed verbatim', async () => {
  const line = '2026-11-23 0:00:00 +00:00:00 connection stopped: child revoked';
  const ui = browser(({ path }) => {
    if (path === '/api/session') return [200, { token: 'session-token', start_page: 'enrollment' }];
    if (path === '/api/status') return [200, {
      ...status,
      link: { ...status.link, connection: 'stopped', error: 'child revoked' },
    }];
    if (path === '/api/settings') return [200, { revision: 'test', autostart: null }];
    assert.equal(path, '/api/logs');
    return [200, [line]];
  });
  await flush();
  assert.equal(ui.elements.get('enrollment').hidden, false);
  assert.equal(ui.elements.get('status').hidden, true);
  assert.equal(ui.elements.get('connection').textContent, '接続停止');
  assert.equal(ui.elements.get('error-text').textContent, 'child revoked');

  ui.showSettings();
  await flush();
  assert.equal(ui.requests.some(({ path }) => path === '/api/logs'), false);
  const logPanel = ui.elements.get('log-panel');
  logPanel.open = true;
  logPanel.listeners.get('toggle')({ currentTarget: logPanel });
  await flush();
  assert.equal(ui.elements.get('logs').textContent, line);
});
