import { text } from '../text.js';

export const loginBadges = {
  logged_in: ['positive', text.loggedIn],
  logged_out: ['warning', text.loggedOut],
  login_required: ['warning', text.loginExpired],
  failed: ['negative', text.overviewLoginFailed],
  running: ['positive', text.loginStarting],
  cancelled: ['', text.loginCancelled],
  unknown: ['', text.loginUnknown],
};

export function providerBadge({ offer, unavailable, cliAvailable, checkLogin }, state) {
  if (unavailable) return ['', text.providerNotAvailable];
  if (offer && !offer.is_native && offer.status !== 'approved') return ['warning', text.providerApproval];
  if (Object.hasOwn(loginBadges, state)) return loginBadges[state];
  if (state === 'checking') return ['', text.checkingLogin];
  if (!cliAvailable) return ['', text.providerNotInstalled];
  if (checkLogin && !state) return ['', text.checkingLogin];
  return ['', checkLogin ? text.loginUnknown : text.providerReady];
}

const loginAttention = new Set(['login_required', 'failed']);

export function loginNeedsAttention(row, state) {
  return row.checkLogin && loginAttention.has(state);
}

export function needsAttention(row, state) {
  const { offer, unavailable } = row;
  return !unavailable && (loginNeedsAttention(row, state)
    || Boolean(offer && !offer.is_native && offer.status !== 'approved'));
}

export function providerGroup(row, state) {
  const { cliAvailable, checkLogin } = row;
  if (needsAttention(row, state)) return 'needsAttention';
  return cliAvailable && (!checkLogin || state === 'logged_in') ? 'providerReady' : 'providerNotSetUp';
}
