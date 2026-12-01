import { el } from './console/core/dom.js';
import { field as formField, textInput } from './console/components/form.js';

export const byId = (id) => document.getElementById(id);

export function message(id, text = '', error = false) {
  const target = byId(id);
  target.textContent = text ?? '';
  target.toggleAttribute('data-error', error);
}

export function show(id, value) {
  const target = byId(id);
  if (target.textContent !== (value ?? '')) target.textContent = value ?? '';
  target.hidden = value == null;
}

export function field(label, value = '', { password = false, required = false, mono = false } = {}) {
  const input = textInput('', {
    type: password ? 'password' : 'text', required, spellcheck: 'false',
    value: undefined,
  }, { mono });
  input.value = value;
  return { label: formField(label, input), input };
}

export function button(label, handler) {
  return el('button', { type: 'button', class: 'btn btn-sm', onclick: handler }, label);
}
