import { text } from '../text.js';
import { byId, message } from '../view.js';
import { api, operate } from '../session.js';
import { activePage, selectPage } from '../main.js';
import { enrollmentNeeded, refreshStatus, statusRequest } from '../status.js';

export async function confirmInterruption() {
  const link = await refreshStatus();
  if (!link.work) return false;
  return window.confirm(text.confirmInterrupt(link.work)) ? true : null;
}

byId('refresh-status').onclick = (event) => operate('status-message', event.currentTarget, refreshStatus);

byId('enroll-form').onsubmit = (event) => {
  event.preventDefault();
  operate('enroll-message', event.submitter, async () => {
    const interrupt = await confirmInterruption();
    if (interrupt === null) return;
    const code = byId('enroll-code');
    message('enroll-message', text.enrolling);
    try {
      const result = await api('enroll', { code: code.value, name: byId('child-name').value, interrupt });
      message('enroll-message', result.message);
      await statusRequest?.catch(() => {});
      await refreshStatus();
      if (activePage === 'connection' && !enrollmentNeeded) {
        selectPage('providers');
      }
    } finally {
      code.value = '';
    }
  });
};
