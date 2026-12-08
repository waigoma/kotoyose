import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { flush } from './support/fake-dom.mjs';
import { browser, cardResult, component, declarationCardScript, emptyComponents, emptyPolicy, findButton, insideDetails, policyRead, status } from './support/child-web-ui.mjs';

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
  const cards = rows.all('article');
  assert.equal(cards.length, 1);
  assert.equal(cards[0].all('h2')[0].textContent, 'Claude Code');
  assert.equal(insideDetails(findButton(cards[0], 'Review approval')), false);
  assert.equal(findButton(cards[0], 'Repair'), undefined);
  const unavailable = ui.elements.get('provider-list').all('details').find((node) => node.className === 'unavailable-providers');
  assert.equal(unavailable.open, false);
  assert.match(unavailable.all('summary')[0].textContent, /Not available on this child/);
  assert.match(unavailable.all('li')[0].textContent, /Cursor/);
  const notice = ui.elements.get('host-declarations');
  assert.equal(notice.all('p')[0].textContent, 'provider storage ACL grants access outside the current user');
  assert.equal(notice.all('p')[0].getAttribute('data-error'), '');
  assert.equal(notice.all('h2').length, 0);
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
    assert.deepEqual(rows.all('article').map((card) =>
      card.all('h2')[0].textContent), ['Grok Build']);
    const unavailable = ui.elements.get('provider-list').all('details')
      .find((node) => node.className === 'unavailable-providers');
    assert.match(unavailable.all('summary')[0].textContent, /Not available on this child/);
    const names = unavailable.all('li').map((node) => node.textContent);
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
  await ui.showProviders();
  await flush();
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
  await ui.showProviders();
  await flush();
  const card = () => ui.elements.get('component-rows').all('article')[0];
  const click = (label) => findButton(card(), label).fire('click');
  await ui.providerButton('Grok Build').fire('click');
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
  await ui.providerButton('Other Build').fire('click');
  assert.equal(cardResult(card()).textContent, '');
  await ui.providerButton('Grok Build').fire('click');
  assert.equal(cardResult(card()).textContent, 'Succeeded. The managed CLI was installed.');
  assert.equal(ui.elements.get('components-message').textContent, '');
  assert.equal(findButton(card(), 'Install'), undefined);
  assert.equal(card().all('input')[0].disabled, false);
  assert.ok(findButton(card(), 'Log in'));
  assert.doesNotMatch(card().textContent, /Run grok login in a terminal to sign in\./);
  click('Log in');
  await flush();
  ui.timeouts.shift()();
  await flush();
  assert.equal(card().all('a')[0].href, 'https://auth.x.ai/device');
  assert.ok(card().all('p').some((item) => item.textContent.includes('ABCD-1234')));
  assert.equal(card().all('form').length, 0);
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
  await ui.showProviders();
  await flush();
  const card = () => ui.elements.get('component-rows').all('article')[0];
  const click = (label) => findButton(card(), label).fire('click');
  const review = findButton(card(), 'Review approval');
  assert.equal(insideDetails(review), false);
  assert.match(review.className, /\bbtn-primary\b/);
  assert.equal(findButton(card(), 'Approve write'), undefined);
  assert.equal(findButton(card(), 'Approve MCP'), undefined);
  assert.ok(card().all('p').some((p) => /work folder.*without network.*home folder.*Read stays available/.test(p.textContent)));
  await click('Review approval');
  assert.equal(insideDetails(findButton(card(), 'Approve write')), true);
  await click('Approve write');
  assert.deepEqual(approvals, [{ sha256, capability: 'read' }, { sha256, capability: 'write' }]);
  assert.ok(card().all('p').some((p) => p.textContent === 'Approved capability write'));
  assert.equal(findButton(card(), 'Approve write'), undefined);
  if (maximum === 'mcp') {
    assert.ok(card().all('p').some((p) => /only the MCP servers you register under Settings › MCP servers/.test(p.textContent)));
    await click('Approve MCP');
    assert.deepEqual(approvals.at(-1), { sha256, capability: 'mcp' });
    assert.ok(card().all('p').some((p) => p.textContent === 'Approved capability mcp'));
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
  await ui.showProviders();
  await flush();
  const card = () => ui.elements.get('component-rows').all('article')[0];
  assert.ok(card().all('label').some((node) => node.textContent.includes(`I understand ${name} will run with my rights on this PC.`)));
  const confirm = card().all('input')[0];
  const approve = findButton(card(), 'Approve unrestricted');
  const review = findButton(card(), 'Review unrestricted approval');
  assert.ok(card().all('p').some((p) => p.textContent.includes('the work folder are not enforced')));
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
  assert.ok(card().all('p').some((p) => !p.hidden && p.textContent.endsWith('Review 1.')));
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
  await ui.showProviders();
  await flush();
  const card = ui.elements.get('component-rows').all('article')[0];
  const enable = card.all('input').find((node) => node.type === 'checkbox');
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
  await ui.showProviders();
  await flush();
  const card = () => ui.elements.get('component-rows').all('article')[0];
  assert.equal(findButton(card(), 'Use on this child'), undefined);
  assert.ok(card().all('span').some((item) => item.textContent === 'In use'));
  const disable = card().all('div').find((node) => node.className === 'checks').all('input')[0];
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
  await ui.showProviders();
  await flush();
  const card = ui.elements.get('component-rows').all('article')[0];
  const preview = card.all('pre').find((node) => node.textContent === command);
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
    assert.ok(card.all('fieldset').includes(update.parentElement.parentElement));
    assert.equal(install, undefined);
  } else {
    assert.equal(panel.tag, 'div');
    assert.equal(install.closest('section').all('h3')[0].textContent, 'Install');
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
  await ui.showProviders();
  await flush();
  const card = () => ui.elements.get('component-rows').all('article')[0];
  const notice = ui.elements.get('host-declarations');
  assert.equal(notice.all('p')[0].textContent, 'Previous catalog error');
  assert.ok(findButton(card(), 'Approve installer'));
  assert.equal(findButton(card(), 'Install (Official)'), undefined);
  assert.ok(card().all('p').some((item) => item.textContent.includes('without a pinned SHA-256')));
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
  assert.equal(notice.all('p').length, 0);
  await findButton(card(), 'Log in').fire('click');
  await flush();
  assert.equal(login, 'logged_in');
  assert.ok(findButton(card(), 'Re-login'));
  const enable = card().all('div').find((node) => node.className === 'checks').all('input')[0];
  enable.checked = true;
  await enable.onchange();
  await flush();
  assert.deepEqual(policy.adapters, [driver]);
  assert.ok(card().all('span').some((item) => item.textContent === 'In use'));
  const disable = card().all('div').find((node) => node.className === 'checks').all('input')[0];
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
  ui.select('settings/updates');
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
  assert.equal(get('menu-restart-update').hidden, true);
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
  assert.equal(get('menu-restart-update').hidden, false);
  assert.match(get('update-state').textContent, /Select Restart/);
  const restart = () => get('menu-restart-update').onclick({ currentTarget: get('menu-restart-update') });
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
    ui.select('settings/updates');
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
  assert.equal(get('menu-restart-update').hidden, true);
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
  ui.select('settings/session-history');
  await flush();

  const boxes = ui.elements.get('session-import-sources').all('input');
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
  ui.showOverview();
  ui.select('settings/session-history');
  await flush();
  const reloaded = ui.elements.get('session-import-sources').all('input');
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
  await ui.showProviders();
  await flush();
  const card = () => ui.elements.get('component-rows').all('article')[0];
  const panel = () => card().all('div').find((node) => node.className === 'unrestricted-review');
  assert.equal(panel().hidden, true);
  await findButton(card(), 'Review unrestricted approval').fire('click');
  assert.match(cardResult(card()).textContent, /Confirmation unavailable/);
  assert.equal(Boolean(ui.declarations.get('grok-build').confirming), false);
  await findButton(card(), 'Review unrestricted approval').fire('click');
  const review = panel();
  assert.equal(review.hidden, false);
  assert.equal(review.all('p')[0].className, 'unrestricted-warning');
  assert.equal(review.all('p')[0].textContent, 'Runs with your rights.');
  const checkbox = review.all('input')[0];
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
  await ui.showProviders();
  await flush();
  const rows = ui.elements.get('component-rows');
  assert.equal(rows.all('article').length, 0);
  const group = ui.elements.get('provider-list').all('details').find((node) => node.className === 'unavailable-providers');
  assert.equal(group.all('summary')[0].textContent, 'Not available on this child');
  assert.deepEqual(group.all('li').map((node) => node.textContent), ['Cursor — Not available on windows-x64.']);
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
  const names = ui.elements.get('provider-list').all('button').map((button) => button.all('span').find((node) => node.className === 'provider-list-product').textContent);
  for (const { display_name: name } of offers) {
    assert.equal(names.filter((title) => title === name).length, 1, `${name} listed once`);
    await ui.providerButton(name).fire('click');
    assert.equal(ui.elements.get('component-rows').all('h2')[0].textContent, name);
    assert.ok(findButton(ui.elements.get('component-rows'), 'Review approval'));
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
      await ui.showProviders();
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
  const card = () => ui.elements.get('component-rows').all('article')[0];
  ui.showProviders();
  await flush();
  assert.match(card().textContent, /Run example sign-in in a terminal to sign in\./);

  assert.equal(findButton(card(), 'Log in'), undefined);

  state = 'logged_in';
  ui.showOverview();
  ui.showProviders();
  await flush();
  assert.match(card().textContent, /Logged in/);
  assert.doesNotMatch(card().textContent, /example sign-in/);
  assert.equal(findButton(card(), 'Re-login'), undefined);
  state = 'failed';
  ui.showOverview();
  ui.showProviders();
  await flush();
  assert.match(card().textContent, /Could not check local login\./);
  assert.ok(card().all('span').some(({ className }) => className === 'dot negative'));
  assert.equal(findButton(card(), 'Log in'), undefined);
  assert.equal(ui.requests.some(({ path }) => path === '/api/login/status/unchecked'), false);
});

test('an installed non-native declaration with status checking shows read-only login status', async () => {
  const ui = await browser(({ path }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/policy') return [200, policyRead()];
    if (path === '/api/provider-declarations') return [200, { offers: [{
      id: 'cursor-cli', display_name: 'Cursor', sha256: 'ab'.repeat(32), capability: 'read',
      status: 'approved', installed: true, is_native: false, local_login: false, status_check: true,
    }] }];
    if (path === '/api/login/status/cursor-cli') return [200, { state: 'failed' }];
    if (path === '/api/provider-declarations/cursor-cli/check') return [200, {}];
    assert.fail(path);
  });
  await ui.showProviders();
  await flush();
  const card = () => ui.elements.get('component-rows').all('article')[0];
  const checks = () => ui.requests.filter(({ path }) => path === '/api/login/status/cursor-cli');
  assert.equal(checks().length, 1);
  assert.match(card().textContent, /Could not check local login\./);
  assert.ok(card().all('span').some(({ className }) => className === 'dot negative'));
  assert.equal(findButton(card(), 'Log in'), undefined);
  assert.equal(findButton(card(), 'Re-login'), undefined);
  await findButton(card(), 'Check').fire('click');
  await flush();
  assert.equal(checks().length, 1);
  assert.match(card().textContent, /Could not check local login\./);
});

test('detail_keeps_login_install_use_and_declaration_actions', async () => {
  const id = 'example-cli';
  const sha256 = 'ab'.repeat(32);
  let offer = {
    id, display_name: 'Example', sha256, status: 'pending', capability: 'read', quota_provider: 'example',
    can_install: false, local_login: true,
  };
  let policy = emptyPolicy;
  const ui = await browser(({ path, method, body }) => {
    if (path === '/api/session') return [200, { token: 'session-token' }];
    if (path === '/api/status') return [200, status];
    if (path === '/api/components') return [200, emptyComponents];
    if (path === '/api/policy') {
      if (method === 'POST') policy = body.policy;
      return [200, { ...policyRead(policy), available_adapters: [id] }];
    }
    if (path === '/api/login/status/example-cli') return [200, { state: 'logged_in' }];
    if (path === '/api/login/example-cli') {
      return [200, { state: method === 'DELETE' ? 'cancelled' : 'running' }];
    }
    if (path === '/api/provider-declarations') return [200, { offers: [offer] }];
    if (path === '/api/provider-declarations/example-cli') {
      offer = { ...offer, status: method === 'DELETE' ? 'pending' : 'approved', can_install: method === 'POST' };
    } else if (path === '/api/provider-declarations/example-cli/install') {
      offer = { ...offer, installed: true, can_install: false, can_update: true, detected_version: '1.2.3', resolved_path: '/local/example' };
    } else {
      assert.ok(['/api/provider-declarations/example-cli/check', '/api/provider-declarations/example-cli/update'].includes(path), path);
    }
    return [200, { offers: [offer] }];
  });
  await flush();
  await ui.showProviders();
  const detail = ui.elements.get('component-rows');
  const section = (label) => detail.all('section').find((node) => node.all('h3')[0]?.textContent === label);
  const click = async (label, action) => {
    const button = findButton(section(label), action);
    assert.ok(button && !button.disabled, action);
    await button.fire('click');
    await flush();
  };

  await click('From the host', 'Review approval');
  await click('Install', 'Install');
  assert.match(section('Install').textContent, /1\.2\.3/);
  await click('Install', 'Check');
  await click('Install', 'Update');
  for (const action of ['check', 'update']) {
    assert.ok(ui.requests.some(({ path, method }) => path === `/api/provider-declarations/${id}/${action}` && method === 'POST'));
  }
  await click('Login', 'Re-login');
  await click('Login', 'Cancel');
  assert.ok(findButton(section('Login'), 'Log in'));
  for (const [input, label] of section('On this child').all('label').map((node) => [node.all('input')[0], node.textContent])) {
    assert.ok(['Run turns here', 'Share quota with host'].includes(label), label);
    input.checked = true;
    await input.onchange();
    await flush();
  }
  assert.deepEqual(policy.adapters, [id]);
  assert.deepEqual(policy.logins, ['example']);
  assert.match(section('From the host').textContent, /Approved/);
  await click('From the host', 'Revoke');
  assert.ok(findButton(section('From the host'), 'Review approval'));
});
