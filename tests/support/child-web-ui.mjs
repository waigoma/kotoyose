import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import { installFakeDom, FakeElement } from './fake-dom.mjs';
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
  const location = { hash, pathname: '/' };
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
    elements, intervals, location, requests, timeouts, policyBodies, storage,
    answerDialog: (accepted) => {
      const dialog = document.body.children.find((node) => node.className === 'confirm-dialog-root');
      assert.ok(dialog, 'confirmation dialog is open');
      return dialog.all('button')[Number(accepted)].fire('click');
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
