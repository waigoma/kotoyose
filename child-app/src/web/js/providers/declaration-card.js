import { detailSection } from './detail.js';
import { text } from '../text.js';
import { button, checkBox, element, field } from '../view.js';
import { api, closed } from '../session.js';
import { savedPolicy } from '../pages/workspace.js';
import { clearLoginState } from './store.js';

function operationPanel() {
  const panel = element('div', 'form component-operation');
  const result = element('p', 'component-result');
  result.setAttribute('role', 'status');
  const details = element('details', 'component-output');
  details.hidden = true;
  const summary = element('summary', '', text.componentOutput);
  const preview = element('span', 'component-output-preview');
  summary.append(preview);
  const log = element('pre', 'component-output-log');
  log.tabIndex = 0;
  details.append(summary, log);
  panel.append(result, details);
  return { panel, result, details, preview, log };
}

function setOperationResult(operation, ok, reason) {
  operation.result.textContent = ok ? text.componentSuccess(reason) : text.componentFailure(reason);
  operation.result.toggleAttribute('data-error', !ok);
}

async function applyCardChange(operation, task) {
  operation.result.textContent = text.applyingComponent;
  operation.result.removeAttribute('data-error');
  operation.details.open = false;
  operation.details.hidden = true;
  operation.preview.textContent = '';
  operation.log.textContent = '';
  try {
    const { ok, message: reason } = await task();
    setOperationResult(operation, ok, reason);
    return ok;
  } catch (error) {
    setOperationResult(operation, false, error.message);
    return false;
  }
}

function primaryButton(label, action) {
  const control = button(label, action);
  control.className += ' btn-primary';
  return control;
}

function declarationStep(offer, provider, source, loginStates) {
  if (!offer.is_native && offer.status !== 'approved') return declarationApprovalStep(offer);
  if (!offer.installed) return source || (offer.can_install ? 'pinned' : null);
  if (provider.local_login) {
    const state = loginStates.get(provider.id)?.state;
    if (['logged_out', 'login_required', 'failed', 'cancelled', 'unknown'].includes(state)) return 'login';
    if (!state || ['checking', 'running'].includes(state)) return null;
  }
  return savedPolicy?.adapters.includes(provider.driver) ? null : 'use';
}

function declarationApprovalStep(offer) {
  if (offer.capability === 'unrestricted') return 'review-unrestricted';
  if (['read', 'write', 'mcp'].includes(offer.capability)) return 'review';
  return null;
}

function renderDeclarationPrimary(entry, offer, { loginStates }) {
  if (entry.confirming) return;
  const primary = entry.primary;
  primary.replaceChildren();
  const endpoint = `provider-declarations/${offer.id}`;
  const { provider, source } = entry;
  const step = declarationStep(offer, provider, source, loginStates);
  const needsInstallerApproval = offer.is_native && offer.status !== 'approved'
    && ['official', 'pinned'].includes(source);
  const approvalStep = needsInstallerApproval ? declarationApprovalStep(offer) : step;
  const reviewing = approvalStep?.startsWith('review');
  entry.hostState.textContent = offer.status === 'approved' ? text.providerApproved
    : reviewing ? text.providerApproval : text.providerOffered;
  const target = reviewing ? entry.hostSection
    : ({ login: entry.loginSection, use: entry.onChildSection })[step] ?? entry.installSection;
  if (entry.primary.parentElement !== target) target.prepend(entry.stepHint, primary);
  const enabled = savedPolicy?.adapters.includes(provider.driver) ?? false;
  const hint = offer.capability && !enabled && !needsInstallerApproval
    ? text.declarationStep(step) || ((offer.is_native || offer.status === 'approved') && loginStates.get(provider.id)?.state === 'checking'
      ? text.declarationCheckingLogin : '') : '';
  entry.stepHint.textContent = hint;
  const pending = !offer.is_native && offer.status !== 'approved';
  const state = pending ? 'Needs approval' : !offer.installed ? 'Not installed' : enabled ? 'In use' : step === 'login' ? 'Logged out' : 'Ready to enable';
  entry.chip.replaceChildren(element('span', 'dot ' + (enabled ? 'positive' : 'warning')), element('span', '', state));
  if (approvalStep === 'review') {
    primary.append(primaryButton(offer.is_native ? text.declarationApproveInstaller : text.reviewApproval, () => entry.run(
      () => api(endpoint, { sha256: offer.sha256, capability: 'read' }), text.declarationApproved)));
  } else if (approvalStep === 'review-unrestricted') {
    let nonce;
    const reviewPanel = element('div', 'unrestricted-review');
    const warning = textLine('p', 'unrestricted-warning', '');
    warning.hidden = true;
    const confirm = checkBox(text.unrestrictedConfirm(offer.display_name || offer.id), (checked) => {
      approval.disabled = !nonce || !checked;
    });
    const reset = () => {
      nonce = undefined;
      reviewPanel.hidden = true;
      warning.hidden = true;
      confirm.wrapper.hidden = true;
      confirm.input.checked = false;
      approval.hidden = true;
      approval.disabled = true;
      approval.className = approval.className.replace(' btn-primary', '');
      if (!review.className.includes('btn-primary')) review.className += ' btn-primary';
      entry.confirming = false;
    };
    const review = primaryButton(offer.is_native ? text.declarationApproveInstaller : text.reviewUnrestrictedApproval, () => entry.run(async () => {
      reset();
      const challenge = await api(`${endpoint}/confirmation`, { sha256: offer.sha256 });
      entry.confirming = true;
      reviewPanel.hidden = false;
      nonce = challenge.nonce;
      warning.textContent = challenge.warning;
      warning.hidden = false;
      confirm.wrapper.hidden = false;
      approval.hidden = false;
      review.className = review.className.replace(' btn-primary', '');
      if (!approval.className.includes('btn-primary')) approval.className += ' btn-primary';
    }, text.confirmWithin, { reload: false }));
    const approval = button(text.approveUnrestricted, () => {
      if (!nonce || !confirm.input.checked) return undefined;
      return entry.run(() => {
        const confirmation = nonce;
        reset();
        return api(endpoint, { sha256: offer.sha256, capability: 'unrestricted', nonce: confirmation });
      }, text.declarationApproved);
    });
    const reviewActions = element('div', 'actions');
    reviewActions.append(approval, button(text.cancelLogin, reset));
    reviewPanel.append(warning, confirm.wrapper, reviewActions);
    reset();
    primary.append(review, reviewPanel);
  }
  if (step === 'pinned' && !source && offer.can_install) {
    primary.append(primaryButton(text.install, () => entry.run(
      () => api(`${endpoint}/install`, { sha256: offer.sha256 }), text.declarationInstalled)));
  }
  if (!offer.installed && (offer.is_native || offer.status === 'approved')) {
    if (source === 'official' && offer.can_install_official) primary.append(primaryButton(text.declarationInstallOfficial, () => runDeclarationInstaller(entry, endpoint, 'official')));
    if (source === 'pinned' && offer.can_install_pinned) primary.append(primaryButton(text.declarationInstallPinned, () => runDeclarationInstaller(entry, endpoint, 'pinned')));
  }
  primary.disabled = closed || Boolean(entry.operation.busy);
}

function renderDeclarationStatus(entry, endpoint) {
  const { offer } = entry;
  const row = element('div', 'status-row');
  const status = element('div', 'row-status declaration-cli-status');
  if (offer.resolved_path) {
    status.append(element('span', '', offer.detected_version || text.declarationInstalledStatus));
    const badge = text.declarationSourceBadge(offer.active_source);
    if (badge) status.append(element('span', 'declaration-source-badge', badge));
    status.append(element('code', 'mono', offer.resolved_path));
  } else {
    status.append(element('span', '', text.cliNotInstalled));
  }
  row.append(status, button(text.check, () => entry.run(
    () => api(`${endpoint}/check`, {}), text.declarationChecked)));
  if (offer.can_update) row.append(button(text.update, () => runDeclarationInstaller(entry, endpoint, 'update')));
  return row;
}

function officialCommand(command) {
  const preview = element('div', 'declaration-command');
  const code = element('pre', 'mono', command);
  const feedback = element('span', 'hint');
  feedback.setAttribute('role', 'status');
  let resetCopy;
  const copy = button(text.declarationCopy, async () => {
    try {
      await navigator.clipboard.writeText(command);
      feedback.textContent = '';
      copy.textContent = text.declarationCopied;
      clearTimeout(resetCopy);
      resetCopy = setTimeout(() => { copy.textContent = text.declarationCopy; }, 2000);
    } catch {
      feedback.textContent = text.declarationCopyManually;
    }
  });
  preview.append(code, copy, feedback);
  return preview;
}

async function runDeclarationInstaller(entry, endpoint, mode) {
  const { sha256 } = entry.offer;
  const update = mode === 'update';
  const action = update ? 'update' : 'install';
  await entry.run(async () => {
    const result = await api(`${endpoint}/${action}`, update ? { sha256 } : { sha256, mode });
    const { output, previous_version: previous, version } = result;
    const operation = entry.operation;
    if (typeof output === 'string' && output.length) {
      operation.details.hidden = false;
      operation.log.textContent = output;
      operation.preview.textContent = output.replace(/\r?\n$/, '').split(/\r?\n/).slice(-5).join('\n');
    }
    const ok = result.ok !== false;
    const reason = update
      ? (ok ? text.declarationUpdated : text.declarationUpdateFailed)
      : (ok ? text.declarationInstalled : text.declarationInstallFailed);
    return {
      ok,
      message: update && previous && version
        ? `${reason} ${text.declarationVersionTransition(previous, version)}`
        : reason,
    };
  }, undefined, { reloadOnFailure: true });
}

function renderDeclarationSource(entry, endpoint) {
  const { offer } = entry;
  const installer = offer.official_installer;
  const section = element('details', 'form declaration-install-options');
  section.open = entry.source === 'custom';
  section.append(element('summary', '', 'Install options'));
  const label = element('label', 'declaration-source-row');
  const select = element('select', 'input');
  for (const name of ['official', 'pinned', 'custom']) {
    if (name === 'official' && !installer) continue;
    if (name === 'pinned' && !offer.has_pinned_install) continue;
    const option = element('option', '', text.declarationSourceOption(name));
    option.value = name;
    select.append(option);
  }
  label.append(element('span', 'field-label', text.declarationSource), select);
  const mode = element('div', 'form');
  const saveSource = (source, customPath) => entry.run(async () => {
    const view = await api(`${endpoint}/source`, source === 'custom' ? { source, custom_path: customPath } : { source }, 'PUT');
    entry.customPathDraft = undefined;
    return view;
  }, text.declarationSourceSaved);
  const showMode = () => {
    select.value = entry.source;
    entry.pathInput = undefined;
    mode.replaceChildren();
    const actions = element('div', 'actions');
    if (entry.source === 'custom') {
      const form = element('form', 'input-row declaration-path-row');
      const path = field(text.absolutePath, entry.customPathDraft ?? (offer.custom_path || offer.resolved_path || ''), { required: true, mono: true });
      path.input.maxLength = 512;
      entry.pathInput = path.input;
      path.input.oninput = () => { entry.customPathDraft = path.input.value; };
      const save = element('button', 'btn btn-sm', text.declarationSavePath);
      save.type = 'submit';
      form.append(path.label, save);
      form.onsubmit = (event) => {
        event.preventDefault();
        return saveSource('custom', path.input.value);
      };
      mode.append(form);
    } else if (entry.source === 'official') {
      const installPanel = offer.installed ? element('details') : mode;
      if (offer.installed) {
        installPanel.append(element('summary', '', text.declarationInstallCommand));
        mode.append(installPanel);
      }
      installPanel.append(officialCommand(installer.command), element('p', 'hint', text.declarationOfficialNote));
      if (offer.can_install_official) {
        const install = () => runDeclarationInstaller(entry, endpoint, 'official');
        if (offer.installed) installPanel.append(button(text.declarationReinstallOfficial, install));

      }
    } else if (entry.source === 'pinned') {
      const version = offer.artifacts?.[0]?.version || offer.version;
      if (version) mode.append(element('p', 'hint', text.declarationPinnedVersion(version)));
      if (offer.can_install_pinned && !offer.pinned_installed) {
        if (offer.installed) actions.append(button(text.declarationInstallPinned, () => runDeclarationInstaller(entry, endpoint, 'pinned')));
      }
    }
    if (actions.children.length) mode.append(actions);
  };
  select.onchange = async () => {
    if (select.value === 'custom') {
      entry.customPathDraft = offer.custom_path || offer.resolved_path || '';
      entry.source = 'custom';
      section.open = true;
      showMode();
      entry.refreshPrimary();
    } else {
      await saveSource(select.value);
      select.value = entry.source;
    }
  };
  showMode();
  section.append(label, mode);
  if (offer.pinned_present && offer.install_source !== 'pinned') {
    const remove = button(text.declarationRemovePinned, () => entry.run(
      () => api(`${endpoint}/remove-pinned`, { sha256: offer.sha256 }),
      text.declarationPinnedRemoved));
    remove.className += ' btn-danger';
    section.append(element('p', 'hint', text.declarationRemovePinnedHint), remove);
  }
  return section;
}

function declarationSource(offer, draft) {
  if (draft !== undefined || offer.install_source === 'custom') return 'custom';
  if (offer.install_source === 'pinned' && offer.has_pinned_install) return 'pinned';
  if (offer.official_installer) return 'official';
  if (offer.has_pinned_install) return 'pinned';
  return offer.install_source ? 'custom' : null;
}

export function renderDeclarationCard({ offer, provider, checkLogin, cliAvailable }, payload, previous, { login, changeProviderPolicy, reloadDeclaration }) {
  const operation = previous?.operation ?? operationPanel();
  const card = element('article', 'card provider-card');
  const mark = element('span', 'provider-mark is-cli', (offer.display_name || offer.id || '?').slice(0, 1).toUpperCase());
  mark.setAttribute('aria-hidden', 'true');
  const title = element('div', 'provider-title');
  const nameHeading = element('h2', 'card-title', offer.display_name || offer.id || '');
  nameHeading.id = 'provider-detail-title';
  card.setAttribute('aria-labelledby', nameHeading.id);
  title.append(nameHeading, element('span', 'row-sub mono', offer.driver || offer.id || ''));
  const heading = element('div', 'provider-heading');
  heading.append(mark, title);
  const header = element('div', 'card-head');
  header.append(heading);
  const content = element('div', 'card-body form');
  const confirming = previous?.confirming && previous.offer.status === offer.status
    && previous.offer.capability === offer.capability;
  const primary = confirming ? previous.primary : element('fieldset', 'actions');
  const details = element('details');
  details.open = previous?.details?.open ?? false;
  const info = element('div', 'form');
  const offersWrite = offer.capability === 'write' || offer.capability === 'mcp';
  info.append(
    textLine('p', '', offer.publisher || ''),
    textLine('p', 'hint', text.hostFingerprint(payload.host_fingerprint || '')),
    textLine('p', 'hint', text.declarationSha(offer.sha256 || '')),
    textLine('p', '', text.declarationPlatform(offer.platform || '')),
    textLine('p', '', text.declarationBinary(offer.binary || '')),
    textLine('p', '', text.declarationVersion(offer.version || '')),
    textLine('p', '', offer.rights || ''),
  );
  if (offer.approved_capability) info.append(textLine('p', '', text.approvedCapability(offer.approved_capability)));
  if (offersWrite) info.append(textLine('p', '', text.declarationWriteRights));
  if (offer.capability === 'mcp') info.append(textLine('p', '', text.declarationMcpRights));
  if (offer.official_installer?.binary_paths?.length) {
    const paths = element('ul', 'component-details mono');
    for (const path of offer.official_installer.binary_paths) paths.append(element('li', '', path));
    info.append(element('h4', '', text.declarationBinaryPaths), paths);
  }
  for (const artifact of offer.artifacts || []) {
    info.append(textLine('p', '', `${artifact.platform || ''} ${artifact.url || ''} ${artifact.sha256 || ''}`));
  }
  const network = offer.network || {};
  info.append(textLine('p', '', `download ${((network.download_hosts) || []).join(' ')} login ${((network.login_hosts) || []).join(' ')} runtime ${((network.runtime_hosts) || []).join(' ')}`));
  info.append(textLine('p', '', `output_guard_env ${(offer.output_guard_env || []).join(' ')}`));
  const commands = element('ul');
  for (const command of offer.commands || []) {
    const argv = Array.isArray(command.argv) ? command.argv.join(' ') : '';
    commands.append(textLine('li', '', `${command.operation || ''}: ${argv}`));
  }
  info.append(element('h4', '', text.commandsHeading), commands);
  const actions = element('fieldset', 'form');
  const capabilityActions = element('div', 'actions');
  const hostStatus = element('div', 'status-row');
  const hostState = textLine('p', 'row-status', previous?.hostState?.textContent);
  hostStatus.append(hostState);
  const cli = element('fieldset', 'form');
  const source = declarationSource(offer, previous?.customPathDraft);
  const entry = Object.assign(previous ?? {}, {
    provider, offer, operation, actions, primary, cli, details, confirming, source, hostState, declaration: true,
  });
  const endpoint = `provider-declarations/${offer.id}`;
  const getCurrent = () => reloadDeclaration.current(offer.id);
  entry.run = async (request, reason, { reload = true, reloadOnFailure = false } = {}) => {
    if (operation.busy || closed) return;
    operation.busy = true;
    actions.disabled = true;
    primary.disabled = true;
    cli.disabled = true;
    try {
      let view;
      const ok = await applyCardChange(operation, async () => {
        const result = await request();
        if (Array.isArray(result?.offers)) view = result;
        return { ok: result?.ok !== false, message: result?.message ?? reason };
      });
      if (reload && (ok || reloadOnFailure) && !closed) {
        await reloadDeclaration.load(offer.id, view);
      }
    } finally {
      operation.busy = false;
      const current = getCurrent();
      if (current?.operation === operation) {
        current.actions.disabled = closed;
        current.primary.disabled = closed;
        current.cli.disabled = closed;
      }
    }
  };
  const approve = (label, capability) => button(label, () => entry.run(
    () => api(endpoint, { sha256: offer.sha256, capability }), text.declarationApproved));
  if (offer.status === 'approved') {
    hostStatus.append(button(text.revoke, () => entry.run(async () => {
      const view = await api(endpoint, undefined, 'DELETE');
      clearLoginState(provider.id);
      return view;
    }, text.declarationRevoked)));
    if (offersWrite && offer.approved_capability === 'read') capabilityActions.append(approve(text.approveWrite, 'write'));
    if (offer.capability === 'mcp' && ['read', 'write'].includes(offer.approved_capability)) {
      capabilityActions.append(approve(text.approveMcp, 'mcp'));
    }
  }
  details.append(element('summary', '', text.declarationDetails), info);
  if (capabilityActions.children.length) details.append(capabilityActions);
  actions.append(hostStatus, details);
  const adapter = checkBox(text.runTurnsHere, (enable) => changeProviderPolicy(provider, 'adapters', enable));
  entry.adapter = adapter.input;
  entry.quota = undefined;
  entry.login = null;
  const checks = element('div', 'checks');
  checks.append(adapter.wrapper);
  if (offer.quota_provider != null) {
    const quota = checkBox(text.showQuota, (enable) => changeProviderPolicy(provider, 'logins', enable));
    quota.wrapper.title = text.quotaHint;
    checks.append(quota.wrapper);
    entry.quota = quota.input;
  }
  const chip = element('span', 'chip chip-state');
  const stepHint = element('p', 'hint declaration-step');
  Object.assign(entry, { chip, stepHint });
  header.append(chip);
  const pending = !offer.is_native && offer.status !== 'approved';
  if (!pending) cli.append(renderDeclarationStatus(entry, endpoint));
  if (source && !pending) cli.append(renderDeclarationSource(entry, endpoint));
  else entry.pathInput = undefined;
  const panel = element('div', 'form');
  const loginSection = detailSection(text.providerLogin, panel);
  if (checkLogin) {
    Object.assign(entry, { login: panel, cliAvailable, checkLogin });
    login.renderLogin(entry);
  }
  const install = detailSection(text.providerInstall, cli);
  const onChild = detailSection(text.providerOnChild, ...(offer.installed && !pending ? [checks] : []));
  const host = detailSection(text.providerFromHost, actions);
  Object.assign(entry, {
    loginSection: loginSection.body, installSection: install.body,
    onChildSection: onChild.body, hostSection: host.body,
  });
  if (confirming) host.body.prepend(stepHint, primary);
  entry.refreshPrimary = () => renderDeclarationPrimary(entry, offer, login);
  entry.refreshPrimary();
  content.append(loginSection.section, install.section, onChild.section, host.section, operation.panel);
  card.append(header, content);
  actions.disabled = closed || Boolean(operation.busy);
  cli.disabled = closed || Boolean(operation.busy);
  return { card, entry };
}

function textLine(tag, className, value) {
  const node = element(tag, className);
  node.textContent = value || '';
  return node;
}

