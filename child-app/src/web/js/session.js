import { text } from './text.js';
import { byId, message } from './view.js';

// The tab keeps its session token so a reload stays signed in. The Child forgets every session when
// Settings closes, so a token left in a closed tab is refused and the page asks to reopen Settings.
const STORED_TOKEN = 'kotoyose-child-session';
let token = '';
export let closed = false;
let sessionReady;
let expectedShutdown;

export function startSession(isExpectedShutdown) {
  expectedShutdown = isExpectedShutdown;
  sessionReady = openSession();
  return sessionReady;
}

export function hasSession() {
  return Boolean(token);
}

function remember(value) {
  try {
    if (value) sessionStorage.setItem(STORED_TOKEN, value);
    else sessionStorage.removeItem(STORED_TOKEN);
  } catch {
    // Storage can be unavailable; the session then lasts until the page reloads.
  }
}

function storedToken() {
  try {
    return sessionStorage.getItem(STORED_TOKEN) || '';
  } catch {
    return '';
  }
}

export function closeSession() {
  token = '';
  remember('');
  closed = true;
  document.dispatchEvent(new Event('child-session-closed'));
  document.querySelectorAll('aside button, main button, main input, main select, main textarea, main fieldset').forEach((control) => {
    control.disabled = true;
  });
  document.querySelectorAll('main a, main summary').forEach((control) => {
    control.inert = true;
  });
}

function disconnected() {
  closeSession();
  byId('closed').hidden = expectedShutdown();
}

export async function request(path, data, stream = false, method = data === undefined ? 'GET' : 'POST') {
  const headers = token ? { Authorization: `Bearer ${token}` } : {};
  if (stream) headers.Accept = 'application/x-ndjson';
  let response;
  try {
    response = await fetch(`/api/${path}`, data === undefined ? { method, headers, credentials: 'omit' } : {
      method,
      credentials: 'omit',
      headers: { ...headers, 'Content-Type': 'application/json' },
      body: JSON.stringify(data),
    });
  } catch {
    if (!closed) disconnected();
    throw new Error(text.connectionLost);
  }
  if (response.status === 401 && !closed) disconnected();
  if (response.ok && stream) return response;
  const result = await response.json().catch(() => ({}));
  if (!response.ok) {
    throw Object.assign(new Error(result.error || text.httpError(response.status)), { status: response.status });
  }
  return result;
}

async function openSession() {
  const code = location.hash.slice(1);
  history.replaceState(null, '', location.pathname);
  if (!code) {
    token = storedToken();
    if (!token) disconnected();
    return;
  }
  try {
    const session = await request('session', { code });
    token = session.token;
    remember(token);
  } catch (error) {
    disconnected();
    message('status-message', error.message, true);
  }
}

export async function api(path, data, method) {
  await sessionReady;
  if (!token) throw new Error(text.reopenSettings);
  return request(path, data, false, method);
}

export async function operate(id, target, task) {
  message(id);
  if (target) target.disabled = true;
  try {
    await task();
  } catch (error) {
    if (!expectedShutdown()) message(id, error.message, true);
  } finally {
    if (target && !closed) target.disabled = false;
  }
}
