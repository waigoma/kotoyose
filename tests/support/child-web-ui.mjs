import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import { installFakeDom } from './fake-dom.mjs';
import { loadChild } from './child-modules.mjs';
const { text: strings } = await import('/js/text.js');

const asset = (name) => readFileSync(new URL(`../../child-app/src/web/${name}`, import.meta.url), 'utf8');
const html = asset('index.html');
const scripts = readdirSync(new URL('../../child-app/src/web/js', import.meta.url), { recursive: true })
  .filter((name) => name.endsWith('.js')).map((name) => asset(`js/${name}`));
const declarationCardScript = asset('js/providers/declaration-card.js');
const emptyPolicy = {
  workspace_roots: [], adapters: [], mcp: {}, logins: [], codex_sandbox_max: 'workspace-write', local_llm: {},
  session_import_sources: [], session_import_origin_hint: null,
};
const status = {
  link: { connection: 'connected', runner: false, work: 0 },
  enrolled: true,
  name: 'test-desktop',
  version: 'test',
  runner_bytes: 0,
};
const emptyComponents = { providers: [], installed: [], };

async function browser(reply, clipboard = [], { hash = '#open-code', storage = new Map() } = {}) {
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
      ? element.all('fieldset').filter((node) => node.className.split(' ').includes('mcp-entry'))
      : query(selector);
    return element;
  };
  const elements = new Map();
  const markup = new Map();
  const stack = [];
  const voidTags = new Set(['input', 'link', 'meta']);
  // Build the Child's static element tree so visibility and disabled selectors track the real layout.
  for (const [raw, closing, tag, attributes] of html.matchAll(/<(\/?)([a-z][a-z0-9]*)\b([^>]*)>/g)) {
    if (closing) {
      assert.equal(stack.pop()?.tag, tag, raw);
      continue;
    }
    const node = tag === 'body' ? document.body : document.createElement(tag);
    node.dataset = {};
    for (const [, name, value = ''] of attributes.matchAll(/([\w-]+)(?:="([^"]*)")?/g)) {
      node.setAttribute(name, value);
      if (name.startsWith('data-')) node.dataset[name.slice(5)] = value;
      if (name === 'class') node.className = value;
      if (name === 'open') node.open = true;
      if (name === 'id') {
        node.id = value;
        elements.set(value, node);
      }
    }
    stack.at(-1)?.append(node);
    if (!voidTags.has(tag) && !raw.endsWith('/>')) stack.push(node);
    markup.set(node, node.dataset);
  }
  const tabs = [...markup.keys()].filter((node) => node.tag === 'button' && node.dataset.page);
  const select = (page) => {
    const tab = tabs.find((node) => node.dataset.page === page);
    assert.ok(tab, page);
    return tab.fire('click');
  };
  const progress = elements.get('update-progress');
  Object.defineProperty(progress, 'value', {
    get: () => Number(progress.getAttribute('value') ?? 0),
    set: (value) => { progress.attributes.value = String(value); },
  });
  const form = elements.get('policy-form');
  Object.defineProperty(form, 'elements', {
    get: () => ['input', 'select', 'textarea'].flatMap((tag) => form.all(tag)),
  });
  const intervals = new Map();
  const requests = [];
  const policyBodies = [];
  const timeouts = [];
  const location = { hash, pathname: '/' };
  document.visibilityState = 'visible';
  document.getElementById = (id) => elements.get(id);
  document.dispatchEvent = (event) => document.fire(event.type, event);
  document.querySelectorAll = (selector) => {
    if (selector === 'button[data-page]') return tabs;
    if (selector === '.page') return [...markup.keys()].filter((node) => node.className.split(' ').includes('page'));
    if (selector.startsWith('[data-')) {
      const key = selector.slice(6, -1);
      return [...markup].filter(([, data]) => Object.hasOwn(data, key)).map(([node]) => node);
    }
    if (selector.includes(' ')) {
      return selector.split(', ').flatMap((part) => {
        const [parent, tag] = part.split(' ');
        return document.body.all(parent).flatMap((node) => node.all(tag));
      });
    }
    return [];
  };
  let timerId = 0;

  Object.defineProperty(globalThis, 'navigator', {
    configurable: true,
    value: { clipboard: { writeText: async (value) => { clipboard.push(value); } } },
  });
  Object.assign(globalThis, {
    location,
    sessionStorage: {
      getItem: (key) => storage.get(key) ?? null,
      setItem: (key, value) => { storage.set(key, String(value)); },
      removeItem: (key) => { storage.delete(key); },
    },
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
        [statusCode, data] = await reply(request);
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

  const { declarationCards, selectPage } = await loadChild();
  return {
    elements, intervals, location, requests, timeouts, policyBodies, storage,
    go: (page) => selectPage(page),
    current: () => tabs.find((node) => node.getAttribute('aria-current') === 'page')?.dataset.page,
    answerDialog: (accepted) => {
      const dialog = document.body.children.find((node) => node.className === 'confirm-dialog-root');
      assert.ok(dialog, 'confirmation dialog is open');
      return dialog.all('button')[Number(accepted)].fire('click');
    },
    declarations: declarationCards,
    select,
    showProviders: () => select('providers'),
    providerButton: (name) => elements.get('provider-list').all('button')
      .find((button) => button.all('span').find((node) => node.className === 'provider-list-product').textContent === name),
    showOverview: () => select('overview'),
    visible: (id) => {
      for (let node = elements.get(id); node; node = node.parentElement) {
        if (node.hidden) return false;
        if (node.parentElement?.tag === 'details' && !node.parentElement.open && node.tag !== 'summary') return false;
      }
      return true;
    },
    visibility: (value) => {
      document.visibilityState = value;
      document.fire('visibilitychange');
    },
  };
}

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

const findButton = (card, label) => card.all('button').find((item) => item.textContent === label);
const cardResult = (card) => card.all('p').find((item) => item.className === 'component-result');

export { asset, browser, cardResult, component, declarationCardScript, emptyComponents, emptyPolicy, findButton, html, insideDetails, policyRead, scripts, status, strings };
