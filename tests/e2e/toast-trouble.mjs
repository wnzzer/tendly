// Whether the toasts are in the way of anything, or anything of them.
// Used by toast-place.e2e.mjs and approval-toast.e2e.mjs.

/** Everything the toasts are over or under that they should not be; empty when all is well. */
export const toastTrouble = page => page.evaluate(() => {
  const shown = element => element.getClientRects().length > 0 && element.checkVisibility({ visibilityProperty: true });
  const all = (selector, within = document) => [...within.querySelectorAll(selector)].filter(shown);
  const box = element => element.getBoundingClientRect();
  // Without room for all of them they scroll: only what shows of one counts.
  const host = element => { const at = element.closest('.toast-host'); return at && getComputedStyle(at).overflowY === 'auto' ? box(at) : undefined; };
  const part = element => {
    const { left, right, top, bottom } = box(element), clip = host(element);
    return clip ? { left, right, top: Math.max(top, clip.top), bottom: Math.min(bottom, clip.bottom) } : { left, right, top, bottom };
  };
  const cross = (a, b) => a.left < b.right - 0.5 && b.left < a.right - 0.5 && a.top < b.bottom - 0.5 && b.top < a.bottom - 0.5;
  const name = element => `${element.tagName.toLowerCase()}.${[...element.classList].join('.')} "${(element.getAttribute('aria-label') || element.innerText || '').trim().slice(0, 20)}"`;
  const every = all('.toast, .ticket-toast'), toasts = every.filter(toast => part(toast).bottom > part(toast).top);
  const dialogs = all('.modal-backdrop > .dialog, .bottom-sheet, dialog[open]');
  const keep = dialogs.length
    ? dialogs.flatMap(dialog => all('button, input, textarea, select', dialog))
    : all('.chat-composer, .chat-composer button, .chat-approval-dock button, [role=alertdialog], .confirmation-bar, .commit-form');
  const view = window.visualViewport, found = [];
  if (!toasts.length) found.push('no toast at all');
  if (!keep.length) found.push('nothing to keep clear of');
  if (!every.some(toast => part(toast).bottom - part(toast).top > box(toast).height - 1)) found.push('none of them is seen whole');
  toasts.forEach((toast, index) => {
    const at = part(toast);
    for (const other of toasts.slice(index + 1)) if (cross(at, part(other))) found.push(`${name(toast)} and ${name(other)} overlap`);
    for (const element of keep) if (!toast.contains(element) && cross(at, box(element))) found.push(`${name(toast)} covers ${name(element)}`);
    if (at.top < view.offsetTop || at.bottom > view.offsetTop + view.height || at.left < 0 || at.right > innerWidth) found.push(`${name(toast)} is off the screen`);
    for (const button of all('button', toast)) {
      const { left, top, width, height } = box(button), x = left + width / 2, y = top + height / 2;
      if (y < at.top || y > at.bottom) continue;
      const hit = document.elementFromPoint(x, y);
      if (!button.contains(hit)) found.push(`${name(button)} is under ${hit && name(hit)}`);
    }
  });
  return found;
});

/** Counts, from now on, how often the toasts are given another place. The answer tells how often so far:
 * a few times for each thing that opens, or they chase themselves. */
export async function countToastMoves(page) {
  await page.evaluate(() => {
    window.toastMoves = 0;
    new MutationObserver(list => { window.toastMoves += list.length; })
      .observe(document.querySelector('.toast-host'), { attributes: true, attributeFilter: ['style'] });
  });
  return () => page.evaluate(() => window.toastMoves);
}
