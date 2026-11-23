import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { runInNewContext } from 'node:vm';

const asset = (name) => readFileSync(new URL(`../child-app/src/web/${name}`, import.meta.url), 'utf8');
const script = asset('app.js');
const providersScript = asset('providers.js');
const emptyPolicy = {
  workspace_roots: [], adapters: [], mcp: {}, logins: [], codex_sandbox_max: 'workspace-write',
};
const status = {
  link: { connection: 'connected', runner: false, work: 0 },
  enrolled: true,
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

  append(...children) {
    for (const child of children) {
      if (child instanceof Element) {
        child.remove();
        child.parentElement = this;
      }
      this.children.push(child);
    }
  }
  remove() {
    if (this.parentElement) {
      this.parentElement.children = this.parentElement.children.filter((child) => child !== this);
      this.parentElement = undefined;
    }
  }
  replaceChildren(...children) {
    for (const child of [...this.children]) if (child instanceof Element) child.remove();
    this.children = [];
    this.append(...children);
  }
  setAttribute(name, value) { this.attributes.set(name, value); }
  removeAttribute(name) { this.attributes.delete(name); }
  toggleAttribute(name, enabled) {
    if (enabled) this.setAttribute(name, '');
    else this.removeAttribute(name);
  }
  addEventListener(name, callback) { this.listeners.set(name, callback); }
  querySelectorAll(tag) {
    return this.children.flatMap((child) => child instanceof Element
      ? [...(child.tagName === tag ? [child] : []), ...child.querySelectorAll(tag)]
      : []);
  }
}

function browser(reply) {
  const elements = new Map(Array.from(asset('index.html').matchAll(/\bid="([^"]+)"/g),
    ([, id]) => [id, new Element()]));
  elements.get('closed').hidden = true;
  elements.get('policy-inputs').disabled = true;
  elements.get('home-enrollment').append(elements.get('enroll-form'));
  const pageIds = ['home', 'providers', 'workspace', 'settings'];
  const pages = pageIds.map((id) => Object.assign(elements.get(id), { id, hidden: id !== 'home' }));
  const tabs = pageIds.map((page) => Object.assign(new Element(), { dataset: { page } }));
  const select = (page) => tabs.find((tab) => tab.dataset.page === page).listeners.get('click')();
  const intervals = new Map();
  const requests = [];
  const timeouts = [];
  const location = { hash: '#open-code', pathname: '/' };
  const document = new Element();
  document.visibilityState = 'visible';
  document.getElementById = (id) => elements.get(id);
  document.createElement = (tagName) => Object.assign(new Element(), { tagName });
  document.querySelectorAll = (selector) => {
    if (selector === 'nav button') return tabs;
    if (selector === '.page') return pages;
    return [];
  };
  let timerId = 0;

  runInNewContext(script + providersScript, {
    document,
    location,
    history: { replaceState: () => { location.hash = ''; } },
    setInterval: (callback, milliseconds) => {
      intervals.set(++timerId, { callback, milliseconds });
      return timerId;
    },
    clearInterval: (id) => intervals.delete(id),
    setTimeout: (callback) => timeouts.push(callback),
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
    elements, intervals, location, requests, timeouts,
    showWorkspace: () => select('workspace'),
    showProviders: () => select('providers'),
    showHome: () => select('home'),
    showSettings: () => select('settings'),
    visibility: (value) => {
      document.visibilityState = value;
      document.listeners.get('visibilitychange')();
    },
  };
}

const flush = () => new Promise((resolve) => setImmediate(resolve));

test('a visible Workspace tab heartbeats every minute and stops when hidden or closed', async () => {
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
  ui.showWorkspace();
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


test('Home switches between enrollment, connected, reconnecting, and stopped', async () => {
  let current = { ...status, enrolled: false, link: { connection: 'unregistered' } };
  const ui = browser(({ path }) => {
    if (path === '/api/session') return [200, { token: 'session-token', start_page: 'home' }];
    assert.equal(path, '/api/status');
    return [200, current];
  });
  const get = (id) => ui.elements.get(id);
  await flush();
  assert.equal(get('home').hidden, false);
  assert.equal(get('home-enrollment').hidden, false);
  assert.equal(get('enrollment-reason').hidden, true);
  assert.equal(get('enroll-submit').textContent, 'Enroll');
  assert.equal(get('connected-card').hidden, true);
  assert.equal(get('reconnecting-card').hidden, true);
  assert.equal(get('re-enroll').hidden, true);

  current = { ...status, runner_bytes: 5 * 1048576, link: {
    ...status.link, host: 'desktop.example:9443', host_version: 'host-test', runner: true,
  } };
  const [heartbeat] = ui.intervals.values();
  await heartbeat.callback();
  assert.equal(get('home-enrollment').hidden, true);
  assert.equal(get('connected-card').hidden, false);
  assert.equal(get('host').textContent, 'Connected to desktop.example:9443');
  assert.equal(get('versions').textContent, 'Child test · Host host-test');
  assert.equal(get('memory').textContent, '5.0 MiB');
  assert.equal(get('last-error').hidden, true);
  assert.equal(get('re-enroll').hidden, false);
  assert.equal(get('enroll-form').parentElement, get('settings-enrollment'));

  current = { ...status, link: { connection: 'waiting', error: 'Host is offline.' } };
  await heartbeat.callback();
  assert.equal(get('reconnecting-card').hidden, false);
  assert.equal(get('reconnect-reason').textContent, 'Host is offline.');
  assert.equal(get('connected-card').hidden, true);

  current = { ...status, link: { connection: 'stopped', error: 'child revoked' } };
  await heartbeat.callback();
  assert.equal(get('home-enrollment').hidden, false);
  assert.equal(get('reconnecting-card').hidden, true);
  assert.equal(get('connected-card').hidden, true);
  assert.equal(get('re-enroll').hidden, true);
  assert.equal(get('enrollment-reason').hidden, false);
  assert.equal(get('enrollment-reason').textContent, 'child revoked');
  assert.equal(get('enroll-submit').textContent, 'Enroll again');
  assert.equal(get('enroll-form').parentElement, get('home-enrollment'));
  assert.match(asset('index.html'), /id="enrollment-reason"[^>]*role="alert"[^>]*>[\s\S]*?<form id="enroll-form"/);
});

test('Settings fetches logs when opened and displays the text verbatim', async () => {
  const line = '2026-11-23 0:00:00 +00:00:00 connection stopped: child revoked';
  const ui = browser(({ path }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/settings') return [200, { revision: 'test', autostart: null }];
    assert.equal(path, '/api/logs');
    return [200, [line]];
  });
  await flush();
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
    ...Array.from((script + providersScript).matchAll(/\btext\.([a-zA-Z]+)\b/g), ([, key]) => key),
  ];
  for (const key of new Set(keys)) {
    assert.ok((typeof strings[key] === 'string' && strings[key]) || typeof strings[key] === 'function' || key === 'loginInstructions', key);
  }
  const japanese = /[\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Han}]/u;
  const installer = readFileSync(new URL('../child-app/installer/setup.nsi', import.meta.url), 'utf8');
  const rust = ['messages', 'web', 'components', 'tray', 'autostart', 'parts', 'policy', 'state'].map((name) =>
    readFileSync(new URL(`../child-app/src/${name}.rs`, import.meta.url), 'utf8').split('#[cfg(test)]')[0]);
  for (const source of [html, script, providersScript, asset('style.css'), installer, ...rust]) {
    assert.doesNotMatch(source.replace(/^\s*(?:;|\/\/).*$/gm, '').replace(/\/\*[^]*?\*\//g, ''), japanese);
  }
});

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

const policyRead = (policy = emptyPolicy, revision = 'original') =>
  ({ revision, policy, available_adapters: ['claude.agent-sdk'], warnings: [] });

test('Providers collapses package details and runs CLI version checks only on Check', async () => {
  const ui = browser(({ path }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/components' || path === '/api/components/check') return [200, component];
    if (path === '/api/policy') return [200, policyRead()];
    if (path === '/api/login/status/claude') return [200, { state: 'logged_out' }];
    assert.fail(path);
  });
  await flush();
  ui.showProviders();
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
  assert.equal(ui.elements.get('component-rows').querySelectorAll('details')[0].open, false);
  ui.elements.get('refresh-components').onclick();
  await flush();
  assert.equal(ui.requests.filter(({ path }) => path === '/api/components/check').length, 1);
});

test('provider toggles save driver and quota names independently of a Workspace draft', async () => {
  let policy = { ...emptyPolicy, adapters: ['custom.driver'], logins: ['Anthropic', 'grok'] };
  let revision = 'original';
  let conflict = false;
  const ui = browser(({ path, method, body }) => {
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
  ui.elements.get('policy-form').oninput();
  ui.showProviders();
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
  assert.equal(ui.elements.get('codex-sandbox').value, 'read-only');
  ui.elements.get('policy-form').onsubmit({ preventDefault() {} });
  await flush();
  assert.equal(policy.codex_sandbox_max, 'read-only');
  assert.deepEqual(policy.adapters, ['custom.driver', 'claude.agent-sdk']);
  ui.showHome();
  ui.showWorkspace();
  await flush();
  assert.equal(ui.elements.get('codex-sandbox').value, 'read-only');
});

test('login checks once on entering Providers and polls only the active login', async () => {
  let progresses = 0;
  const ui = browser(({ path, method, body }) => {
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
  cards.querySelectorAll('button').find((button) => button.textContent === 'Log in').listeners.get('click')();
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
  ui.showHome();
  ui.showProviders();
  await flush();
  assert.equal(checkCount(), 2);
});

test('authorization code can be retried and login can be cancelled', async () => {
  const prompt = { state: 'running', url: 'https://claude.ai/authorize', needs_code: true };
  let view = prompt;
  const ui = browser(({ path, method, body, authorization }) => {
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
    .find((button) => button.textContent === text).listeners.get('click')();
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
