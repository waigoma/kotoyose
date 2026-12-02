import { byId } from './view.js';
import { closed } from './session.js';

export let activePage = 'connection';
function showMenu(open) {
  byId('sidebar').classList.toggle('is-menu-open', open);
  byId('menu').setAttribute('aria-expanded', String(open));
}

let tabs;
let onSelect;
let beforeLeave;
export async function selectPage(page) {
  if (closed) return;
  const changed = page !== activePage;
  const pending = changed && beforeLeave(activePage);
  if (pending && (!(await pending) || closed)) return;
  activePage = page;
  document.querySelectorAll('.page').forEach((section) => { section.hidden = section.id !== page; });
  for (const item of tabs) {
    if (item.dataset.page === page) item.setAttribute('aria-current', 'page');
    else item.removeAttribute('aria-current');
  }
  showMenu(false);
  onSelect(page, changed);
}

export function bindNavigation(handler, guard) {
  onSelect = handler;
  beforeLeave = guard;
  tabs = [...document.querySelectorAll('button[data-page]')];
  for (const tab of tabs) tab.addEventListener('click', () => selectPage(tab.dataset.page));
  byId('menu').onclick = () => showMenu(byId('menu').getAttribute('aria-expanded') !== 'true');
}
