import { text } from '../text.js';
import { button, element, field, message } from '../view.js';
import { api, closed, operate } from '../session.js';

export function createLoginControls(cards, isLoading) {
  const loginStates = new Map();
  const startingLogins = new Set();
  const cancellingLogins = new Set();
  const pollingLogins = new Set();
  const loginStatusText = {
    checking: text.loading,
    logged_in: text.loggedIn,
    logged_out: text.loggedOut,
    login_required: text.loginExpired,
    running: text.loginStarting,
    cancelled: text.loginCancelled,
    unavailable: text.loginUnavailable,
    failed: text.loginFailed,
    unknown: text.loginUnknown,
  };

  function updateControls() {
    const busy = isLoading();
    const loginBusy = startingLogins.size > 0 || [...loginStates.values()].some((view) => view.state === 'running');
    for (const { provider, runtime, loginButton, primaryLoginButton, cancelButton } of cards()) {
      if (runtime) runtime.disabled = closed || busy || loginBusy;
      if (loginButton) loginButton.disabled = closed || busy || startingLogins.has(provider.id);
      if (primaryLoginButton) primaryLoginButton.disabled = closed || busy || startingLogins.has(provider.id);
      if (cancelButton) cancelButton.disabled = closed || cancellingLogins.has(provider.id);
    }
  }

  function renderLogin(card) {
    const { provider, login } = card;
    const view = loginStates.get(provider.id) ?? { state: 'checking' };
    card.loginButton = null;
    card.cancelButton = null;
    const needsLogin = ['logged_out', 'login_required'].includes(view.state);
    const terminalHint = !provider.local_login && needsLogin && view.command
      ? text.loginInTerminal(view.command) : '';
    if ((!provider.local_login && view.state !== 'logged_in' && view.state !== 'login_required' && !terminalHint) || view.state === 'unsupported') {
      login.replaceChildren();
      if (view.message || view.command) {
        if (view.message) login.append(element('p', 'hint', view.message));
        if (view.command) login.append(element('p', 'hint', text.loginInTerminal(view.command)));
      } else if (provider.login) {
        const { cli_name: name, command } = provider.login;
        login.append(element('p', 'hint', text.loginInstructions(name, command.join(' '))));
      }
      return;
    }
    const dot = element('span', view.state === 'logged_in' ? 'dot positive' : 'dot');
    dot.setAttribute('aria-hidden', 'true');
    const status = element('div', 'row-status');
    const statusLabel = view.state === 'unknown' && !card.cliAvailable ? text.loginUnavailable : loginStatusText[view.state];
    status.append(dot, element('span', '', view.state === 'login_required' ? statusLabel : terminalHint || statusLabel));
    const line = element('div', 'status-row');
    line.append(status);
    const signedInState = view.state === 'logged_in' || needsLogin;
    if (provider.local_login && (signedInState || (['unknown', 'failed', 'cancelled'].includes(view.state) && card.cliAvailable))) {
      card.loginButton = button(view.state === 'logged_in' ? 'Re-login' : text.logIn, () => startLogin(provider.id));
      if (needsLogin) card.loginButton.className += ' btn-primary';
      line.append(card.loginButton);
    }
    if (view.state === 'running') {
      card.cancelButton = button(text.cancelLogin, () => cancelLogin(provider.id));
      line.append(card.cancelButton);
    }
    login.replaceChildren(line);
    if (view.state === 'login_required' && terminalHint && !provider.local_login) {
      login.append(element('p', 'hint', terminalHint));
    }
    if (view.state === 'failed') {
      if (view.message) login.append(element('p', 'hint', view.message));
      const command = view.command || provider.login?.command.join(' ');
      if (command) login.append(element('p', 'hint', text.loginInTerminal(command)));
    }
    if (view.state !== 'running' || !view.url) return;

    if (/^https?:\/\//i.test(view.url)) {
      const link = element('a', 'login-link', text.loginLink);
      link.href = view.url;
      link.target = '_blank';
      link.rel = 'noopener noreferrer';
      login.append(link);
    }
    if (view.device_code) login.append(element('p', 'hint', text.loginDeviceCode(view.device_code)));
    if (view.needs_code) login.append(authorizationForm(provider.id));
  }

  function authorizationForm(provider) {
    const form = element('form', 'input-row login-form');
    form.autocomplete = 'off';
    const code = field(text.authorizationCode, '', { password: true, required: true });
    code.input.maxLength = 512;
    const submit = element('button', 'btn btn-sm', text.submitCode);
    form.append(code.label, submit);
    form.onsubmit = (event) => {
      event.preventDefault();
      operate('components-message', submit, async () => {
        try {
          await api(`login/${provider}/code`, { code: code.input.value.trim() });
        } finally {
          code.input.value = '';
        }
      });
    };
    return form;
  }

  function setLogin(provider, view) {
    if (JSON.stringify(loginStates.get(provider)) === JSON.stringify(view)) return;
    loginStates.set(provider, view);
    for (const card of cards()) {
      if (card.provider.id !== provider || !card.login) continue;
      renderLogin(card);
      card.refreshPrimary?.();
    }
    updateControls();
  }

  async function watchLogin(provider) {
    if (pollingLogins.has(provider)) return;
    pollingLogins.add(provider);
    let succeeded = false;
    try {
      while (!closed && loginStates.get(provider)?.state === 'running') {
        await new Promise((resolve) => setTimeout(resolve, 1000));
        const previous = loginStates.get(provider);
        if (closed || previous?.state !== 'running' || cancellingLogins.has(provider)) continue;
        const view = await api(`login/${provider}`);
        if (loginStates.get(provider) === previous && !cancellingLogins.has(provider)) {
          succeeded = view.state === 'succeeded';
          setLogin(provider, succeeded ? { state: 'checking' } : view);
        }
      }
    } catch (error) {
      setLogin(provider, { state: 'failed' });
      message('components-message', error.message, true);
    } finally {
      pollingLogins.delete(provider);
    }
    if (succeeded) await checkLogin(provider, () => !closed);
  }

  function startLogin(provider) {
    if (isLoading() || closed || startingLogins.has(provider)) return;
    startingLogins.add(provider);
    updateControls();
    operate('components-message', null, async () => {
      try {
        setLogin(provider, await api(`login/${provider}`, {}));
        watchLogin(provider);
      } catch (error) {
        setLogin(provider, { state: 'failed' });
        throw error;
      } finally {
        startingLogins.delete(provider);
        updateControls();
      }
    });
  }

  function cancelLogin(provider) {
    if (closed || cancellingLogins.has(provider)) return;
    cancellingLogins.add(provider);
    updateControls();
    operate('components-message', null, async () => {
      try {
        setLogin(provider, await api(`login/${provider}`, undefined, 'DELETE'));
      } finally {
        cancellingLogins.delete(provider);
        updateControls();
      }
    });
  }

  async function checkLogin(provider, isCurrent) {
    if (pollingLogins.has(provider) || startingLogins.has(provider)) return;
    setLogin(provider, { state: 'checking' });
    try {
      const view = await api(`login/status/${provider}`, {});
      if (!isCurrent()) return;
      setLogin(provider, view);
      if (view.state === 'running') watchLogin(provider);
    } catch (error) {
      if (!isCurrent()) return;
      setLogin(provider, { state: 'failed' });
      message('components-message', error.message, true);
    }
  }

  return { loginStates, renderLogin, startLogin, checkLogin, setLogin, updateControls };
}
