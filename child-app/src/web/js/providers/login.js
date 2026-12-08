import { text } from '../text.js';
import { dot } from '../console/components/badge.js';
import { loginBadges } from './status.js';
import { button, element, field, message } from '../view.js';
import { api, closed, operate } from '../session.js';
import { checkProviderLogin, loginStates, observeProviders, setLoginState } from './store.js';

export function createLoginControls(cards, isLoading) {
  const startingLogins = new Set();
  const cancellingLogins = new Set();
  const pollingLogins = new Set();
  const loginStatusText = {
    checking: text.checkingLogin,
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
    for (const { provider, runtime, loginButton, cancelButton } of cards()) {
      const state = loginStates.get(provider.id)?.state;
      const checking = state === 'checking';
      const starting = startingLogins.has(provider.id);
      if (runtime) runtime.disabled = closed || busy || checking || starting || state === 'running';
      if (loginButton) loginButton.disabled = closed || busy || checking || starting;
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
    const showStatus = provider.local_login || card.checkLogin || terminalHint
      || ['checking', 'logged_in', 'login_required', 'failed'].includes(loginStates.get(provider.id)?.state);
    if (!showStatus || view.state === 'unsupported') {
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
    const [tone] = Object.hasOwn(loginBadges, view.state) ? loginBadges[view.state] : [];
    const status = element('div', 'row-status');
    const statusLabel = view.state === 'unknown' && !card.cliAvailable ? text.loginUnavailable : loginStatusText[view.state];
    status.append(dot(tone), element('span', '', view.state === 'login_required' ? statusLabel : terminalHint || statusLabel));
    const line = element('div', 'status-row');
    line.append(status);
    const signedInState = view.state === 'logged_in' || needsLogin;
    if (provider.local_login && (signedInState || (['unknown', 'failed', 'cancelled'].includes(view.state) && card.cliAvailable))) {
      card.loginButton = button(view.state === 'logged_in' ? 'Re-login' : text.logIn, () => startLogin(provider.id));
      if (needsLogin) card.loginButton.className += ' btn-primary';
      line.append(card.loginButton);
    }
    if (provider.local_login && view.state === 'running') {
      card.cancelButton = button(text.cancelLogin, () => cancelLogin(provider.id));
      line.append(card.cancelButton);
    }
    login.replaceChildren(line);
    if (view.state === 'login_required' && !provider.local_login) {
      const guidance = provider.login;
      const hint = guidance?.command?.length
        ? text.loginInstructions(guidance.cli_name, guidance.command.join(' ')) : text.loginTerminalHint;
      login.append(element('p', 'hint', terminalHint || hint));
    }
    if (view.state === 'failed') {
      if (view.message) login.append(element('p', 'hint', view.message));
      const command = view.command || provider.login?.command.join(' ');
      if (command) login.append(element('p', 'hint', text.loginInTerminal(command)));
    }
    if (!provider.local_login || view.state !== 'running' || !view.url) return;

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

  observeProviders((change, provider) => {
    if (change !== 'login') return;
    for (const card of cards()) {
      if (card.provider.id !== provider || !card.login) continue;
      renderLogin(card);
      card.refreshPrimary?.();
    }
    updateControls();
    if (loginStates.get(provider)?.state === 'running') watchLogin(provider);
  });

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
          setLoginState(provider, succeeded ? { state: 'checking' } : view);
        }
      }
    } catch (error) {
      setLoginState(provider, { state: 'failed' });
      message('components-message', error.message, true);
    } finally {
      pollingLogins.delete(provider);
    }
    if (succeeded) await checkProviderLogin(provider);
  }

  function startLogin(provider) {
    if (isLoading() || closed || startingLogins.has(provider)) return;
    startingLogins.add(provider);
    updateControls();
    operate('components-message', null, async () => {
      try {
        setLoginState(provider, await api(`login/${provider}`, {}));
      } catch (error) {
        setLoginState(provider, { state: 'failed' });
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
        setLoginState(provider, await api(`login/${provider}`, undefined, 'DELETE'));
      } finally {
        cancellingLogins.delete(provider);
        updateControls();
      }
    });
  }

  return { loginStates, renderLogin, updateControls };
}
