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
  const pageIds = ['status', 'enrollment', 'policy', 'components', 'settings'];
  const pages = pageIds.map((id) => Object.assign(elements.get(id), { id, hidden: id !== 'status' }));
  const tabs = pageIds.map((page) => Object.assign(new Element(), { dataset: { page } }));
  const select = (page) => tabs.find((tab) => tab.dataset.page === page).listeners.get('click')();
  const intervals = new Map();
  const requests = [];
  const location = { hash: '#open-code', pathname: '/' };
  const document = new Element();
  document.visibilityState = 'visible';
  document.getElementById = (id) => elements.get(id);
  document.createElement = () => new Element();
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
    showComponents: () => select('components'),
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
  assert.equal(ui.elements.get('connection').textContent, 'Disconnected');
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

test('all settings copy resolves from the English string table', () => {
  const html = asset('index.html');
  const withoutMarkup = html.replace(/<!--[^]*?-->/g, '').replace(/<[^>]+>/g, '');
  assert.equal(withoutMarkup.trim(), '');
  const strings = runInNewContext(script.slice(0, script.indexOf('for (const element')) + '\ntext;');
  const keys = [
    ...Array.from(html.matchAll(/data-(?:text|aria)="([^"]+)"/g), ([, key]) => key),
    ...Array.from(script.matchAll(/\btext\.([a-zA-Z]+)\b/g), ([, key]) => key),
    'connected', 'trying', 'waiting', 'unregistered', 'stopped',
  ];
  for (const key of new Set(keys)) {
    assert.ok((typeof strings[key] === 'string' && strings[key]) || typeof strings[key] === 'function' || key === 'providerBrands', key);
  }
  const japanese = /[\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Han}]/u;
  const installer = readFileSync(new URL('../child-app/installer/setup.nsi', import.meta.url), 'utf8');
  const rust = ['messages', 'web', 'components', 'tray', 'autostart', 'parts', 'policy', 'state'].map((name) =>
    readFileSync(new URL(`../child-app/src/${name}.rs`, import.meta.url), 'utf8').split('#[cfg(test)]')[0]);
  for (const source of [html, script, asset('style.css'), installer, ...rust]) {
    assert.doesNotMatch(source.replace(/^\s*(?:;|\/\/).*$/gm, '').replace(/\/\*[^]*?\*\//g, ''), japanese);
  }
});

test('opening Components does not run CLI version checks', async () => {
  const component = {
    providers: [{
      id: 'claude', name: 'Claude', initial: 'A', tone: 'claude', driver: 'claude.agent-sdk',
      packages: ['claude-agent-sdk'],
    }],
    installed: [{
      id: 'claude', packages: { 'claude-agent-sdk': '1' }, system_cli: true, system_version: null,
      bundled_cli: true, choice: 'bundled', turns_supported: true, sdk_importable: true,
    }],
    can_manage_packages: true,
    needs_reinstall: ['claude'],
    error: null,
  };
  const ui = browser(({ path }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/components' || path === '/api/components/check') return [200, component];
    assert.fail(path);
  });
  await flush();
  ui.showComponents();
  await flush();
  assert.equal(ui.requests.filter(({ path }) => path === '/api/components').length, 1);
  assert.equal(ui.requests.some(({ path }) => path === '/api/components/check'), false);
  const labels = [];
  const walk = (node) => {
    if (typeof node === 'string') {
      labels.push(node);
      return;
    }
    if (!node.children.length && node.textContent) labels.push(node.textContent);
    for (const child of node.children) walk(child);
  };
  walk(ui.elements.get('component-rows'));
  assert.ok(labels.includes('Repair'));
  assert.ok(labels.includes('Needs reinstall'));
  ui.elements.get('refresh-components').onclick();
  await flush();
  assert.equal(ui.requests.filter(({ path }) => path === '/api/components/check').length, 1);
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
