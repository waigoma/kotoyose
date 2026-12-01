import { text } from './text.js';
import { byId, message } from './view.js';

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

export function closeSession() {
  token = '';
  closed = true;
  document.dispatchEvent(new Event('child-session-closed'));
  document.querySelectorAll('main button, main input, main select, main textarea').forEach((control) => {
    control.disabled = true;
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
  if (!response.ok) throw new Error(result.error || text.httpError(response.status));
  return result;
}

async function openSession() {
  const code = location.hash.slice(1);
  history.replaceState(null, '', location.pathname);
  if (!code) {
    disconnected();
    return;
  }
  try {
    const session = await request('session', { code });
    token = session.token;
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
