/* Shared DOM helpers for the Soma desktop UI. */
import { ICONS } from './icons.js';

export function create(tag, className, value) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (value !== undefined && value !== null) node.textContent = value;
  return node;
}

export function setIcon(node, name) {
  node.innerHTML = ICONS[name] || '';
  return node;
}

export function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}
