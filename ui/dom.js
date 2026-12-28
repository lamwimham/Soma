/* Shared DOM helpers and inline SVG icons for the Soma desktop UI. */

export const ICONS = {
  check:
    '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m3.2 8.3 3 3 6.6-7"/></svg>',
  alert:
    '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M8 2.2 1.8 13.3h12.4z"/><path d="M8 6.2v3.2M8 11.5h.01"/></svg>',
  arrow:
    '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 8h10M9.5 4.5 13 8l-3.5 3.5"/></svg>',
  tool:
    '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M9.8 4.4 11.5 2.7l1.8 1.8-1.7 1.7"/><path d="m7.4 6.8 1.8 1.8"/><path d="m2.6 13.4 4.4-4.4"/><path d="m5.4 2.7 3.3 3.3"/></svg>',
  workbench:
    '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round" aria-hidden="true"><rect x="1.7" y="2.7" width="12.6" height="10.6" rx="2"/><path d="M10.3 2.7v10.6"/></svg>',
  control:
    '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" aria-hidden="true"><path d="M2.3 4.8h5.5M11 4.8h2.7M2.3 11.2h2.2M7.7 11.2h6"/><circle cx="9.6" cy="4.8" r="1.4"/><circle cx="6.1" cy="11.2" r="1.4"/></svg>',
  collapse:
    '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m9.5 3.5-4.5 4.5 4.5 4.5"/></svg>',
  expand:
    '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m6.5 3.5 4.5 4.5-4.5 4.5"/></svg>',
  chevronDown:
    '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m4 6 4 4 4-4"/></svg>',
  back:
    '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12.5 8h-9M7 3.5 2.5 8 7 12.5"/></svg>',
  guide:
    '<svg viewBox="0 0 56 56" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="28" cy="28" r="22"/><path d="m36.5 19.5-5.2 13.3-9.8 3.8 5.2-13.3z"/><circle cx="28" cy="28" r="1.6" fill="currentColor" stroke="none"/></svg>',
  guideSmall:
    '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="8" cy="8" r="6"/><path d="m10.5 5.5-1.5 3.5-3.5 1.5 1.5-3.5z"/></svg>',
  close:
    '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><path d="m4 4 8 8M12 4l-8 8"/></svg>',
  split:
    '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linejoin="round" aria-hidden="true"><rect x="1.7" y="2.7" width="12.6" height="10.6" rx="2"/><path d="M8 2.7v10.6" stroke-linecap="round"/></svg>',
  plus:
    '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true"><path d="M8 3.2v9.6M3.2 8h9.6"/></svg>',
  fullscreen:
    '<svg viewBox="0 0 16 16" fill="currentColor" aria-hidden="true"><path d="M2.332 10.4054V13.1681C2.33229 13.444 2.55605 13.6681 2.83203 13.6681H5.49512V14.6681H2.83203C2.00376 14.6681 1.33229 13.9963 1.33203 13.1681V10.4054H2.33203ZM14.6689 13.1681C14.6687 13.996 13.9968 14.6676 13.1689 14.6681H10.4951V13.6681H13.1689C13.4445 13.6676 13.6687 13.4437 13.1689 13.1681V10.4054H14.6689V13.1681ZM13.1689 1.33118C13.9969 1.33163 14.6688 2.00315 14.6689 2.83118V5.4054H13.6689V2.83118C13.6688 2.55544 13.4446 2.33162 13.1689 2.33118H10.4951V1.33118H13.1689ZM5.49512 2.33118H2.83203C2.55598 2.33118 2.33218 2.55516 2.33203 2.83118V5.4054H1.33203V2.83118C1.33218 2.00288 2.00369 1.33118 2.83203 1.33118H5.49512V2.33118Z"/></svg>',
  exitFullscreen:
    '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M9 2.5V6C9 6.26522 9.10536 6.51957 9.29289 6.70711C9.48043 6.89464 9.73478 7 10 7H13.5"/><path d="M7 13.5V10C7 9.73478 6.89464 9.48043 6.70711 9.29289C6.51957 9.10536 6.26522 9 6 9H2.5"/></svg>',
  folderClosed:
    '<svg viewBox="0 0 16 16" fill="currentColor" aria-hidden="true"><path d="M1.9 4.1c0-.7.55-1.25 1.25-1.25h3.05c.33 0 .65.13.88.37l.98 1.03h5.79c.7 0 1.25.56 1.25 1.25v6.4c0 .69-.56 1.25-1.25 1.25H3.15c-.7 0-1.25-.56-1.25-1.25z"/></svg>',
  folderOpen:
    '<svg viewBox="0 0 16 16" fill="currentColor" aria-hidden="true"><path d="M1.9 4.1c0-.7.55-1.25 1.25-1.25h3.05c.33 0 .65.13.88.37l.98 1.03h5.09c.65 0 1.2.51 1.25 1.16l-.16.09H4.03c-.63 0-1.18.43-1.33 1.04L1.9 10.2zm2.2 4.28h10.1c.55 0 .95.53.83 1.06l-.86 3.66c-.14.6-.67 1.02-1.28 1.02H3.15c-.7 0-1.25-.56-1.25-1.25 0-.12.02-.24.05-.35l.87-3.1c.14-.5.6-.84 1.28-.84z"/></svg>',
  file:
    '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linejoin="round" aria-hidden="true"><path d="M3.6 1.9h5.2l3.6 3.6v8.6H3.6z"/><path d="M8.8 1.9v3.6h3.6"/></svg>',
  fileFilled:
    '<svg viewBox="0 0 16 16" fill="currentColor" aria-hidden="true"><path d="M3.6 1.9h5.2L12.4 5.5v8.6H3.6zm4.7.6V6h3.5z" fill-rule="evenodd" clip-rule="evenodd"/></svg>',
  clock:
    '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="8" cy="8" r="5.8"/><path d="M8 4.8V8l2.2 1.4"/></svg>',
  refresh:
    '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M13.1 8a5.1 5.1 0 1 1-1.49-3.6"/><path d="M13.4 2.6v2.8h-2.8"/></svg>',
  dock:
    '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="1.7" y="2.7" width="12.6" height="10.6" rx="2"/><path d="M10.3 2.7v10.6"/><path d="M7.8 8H3.6M5.2 6.4 3.6 8l1.6 1.6"/></svg>',
  folderChange:
    '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.3" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M1.9 4.1c0-.7.55-1.25 1.25-1.25h3.05c.33 0 .65.13.88.37l.98 1.03h3.4c.69 0 1.25.56 1.25 1.25v.5"/><path d="M1.9 5.6v6.1c0 .69.56 1.25 1.25 1.25h7.3"/><path d="M12.2 9.4v3.4M10.7 11.3l1.5 1.5 1.5-1.5"/></svg>',
};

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
