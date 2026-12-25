// What a focused text field may look like, measured in the browser. The rule
// (docs/ui-design.md, 输入框聚焦): the outermost visible border of the field
// changes colour, all the way round, and nothing else does. `checkFields`
// applies it to every field a page shows, so a field added later is checked
// without being named here.

/**
 * Fields the rule does not fit, each with why. Everything else is checked;
 * a selector here must keep its reason.
 */
export const EXCEPTIONS = [
  { selector: '.xterm-helper-textarea', why: 'the terminal keeps it off screen to receive keys; its cursor shows the focus' },
  { selector: '.wterm-surface textarea', why: 'the other terminal renderer does the same' },
  { selector: '.code-surface > textarea.code-editor', why: 'a file fills its whole pane, like the terminal: the pane is marked as selected, and there is no box to colour' },
];

/** Runs in the page: puts `fieldFocus` on the window. */
function install(exceptions) {
  if (window.fieldFocus) return;
  const FIELDS =
    'input:not([type=checkbox],[type=radio],[type=range],[type=file],[type=button],[type=submit],[type=reset],[type=image],[type=color],[type=hidden]), textarea, select, [contenteditable]:not([contenteditable=false])';
  const SIDES = ['Top', 'Right', 'Bottom', 'Left'];
  const canvas = document.createElement('canvas').getContext('2d', { willReadFrequently: true });
  const colors = new Map();
  const rgba = color => {
    if (!colors.has(color)) colors.set(color, painted(color));
    return colors.get(color);
  };
  const painted = color => {
    canvas.clearRect(0, 0, 1, 1);
    canvas.fillStyle = color;
    canvas.fillRect(0, 0, 1, 1);
    const [r, g, b, a] = canvas.getImageData(0, 0, 1, 1).data;
    return [r, g, b, a / 255];
  };
  const over = (top, under) => top.slice(0, 3).map((value, i) => value * top[3] + under[i] * (1 - top[3])).concat(1);
  /** The colour behind an element's border: its own background over its ancestors'. */
  const ground = element => {
    const layers = [];
    for (let node = element; node; node = node.parentElement) {
      const color = rgba(getComputedStyle(node).backgroundColor);
      layers.push(color);
      if (color[3] > 0.99) break;
    }
    return layers.reduceRight((under, layer) => over(layer, under), [255, 255, 255, 1]);
  };
  const luminance = color => {
    const [r, g, b] = color.slice(0, 3).map(value => ((value /= 255) <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4));
    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
  };
  const contrast = (a, b) => {
    const [high, low] = [luminance(a), luminance(b)].sort((x, y) => y - x);
    return (high + 0.05) / (low + 0.05);
  };
  const name = element => {
    const label = element.getAttribute('aria-label') || element.getAttribute('placeholder') || element.getAttribute('name') || '';
    const classes = [...element.classList].slice(0, 2).map(part => '.' + part).join('');
    return `${element.tagName.toLowerCase()}${classes}${label ? ` "${label.slice(0, 24)}"` : ''}`;
  };
  const place = element => {
    const parents = [];
    for (let node = element.parentElement; node && parents.length < 3; node = node.parentElement) if (node.classList.length) parents.unshift('.' + node.classList[0]);
    return `${parents.join(' ')} ${name(element)}`.trim();
  };
  const look = element => {
    const style = getComputedStyle(element);
    const outlined = style.outlineStyle !== 'none' && parseFloat(style.outlineWidth) > 0 && rgba(style.outlineColor)[3] > 0.02;
    return {
      border: SIDES.map(side => {
        const width = parseFloat(style[`border${side}Width`]);
        const color = rgba(style[`border${side}Color`]);
        return width && style[`border${side}Style`] !== 'none' && color[3] > 0.02 ? `${width}px ${color.map(value => +value.toFixed(2)).join(',')}` : '';
      }),
      outline: outlined ? `${style.outlineWidth} ${style.outlineColor}` : '',
      shadow: style.boxShadow === 'none' ? '' : style.boxShadow,
      widths: SIDES.map(side => style[`border${side}Width`]).join(' '),
      corners: ['TopLeft', 'TopRight', 'BottomRight', 'BottomLeft'].map(at => style[`border${at}Radius`]).join(' | '),
      // As painted, so the same colour written another way is no change.
      background: `${rgba(style.backgroundColor)} ${style.backgroundImage}`,
      // An icon is drawn in one of these.
      ink: `${rgba(style.color)} fill ${style.fill} stroke ${style.stroke}`,
      opacity: style.opacity,
    };
  };
  /** What of a look the focus must leave alone, wherever it is. */
  const STEADY = { widths: 'border width', corners: 'corners', background: 'background', ink: 'text or icon colour', opacity: 'opacity' };
  const altered = (now, was) => Object.keys(STEADY).filter(key => now[key] !== was[key]).map(key => `${STEADY[key]}: ${was[key]} → ${now[key]}`);
  const rect = element => {
    const { left, top, right, bottom, width, height } = element.getBoundingClientRect();
    return { left, top, right, bottom, width, height };
  };
  const moved = (a, b) => ['left', 'top', 'width', 'height'].some(key => Math.abs(a[key] - b[key]) > 0.5);
  const shown = element => element.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true, contentVisibilityAuto: true }) && element.getClientRects().length > 0;
  /** The box a person takes for the field: the nearest one, from the field out, with a border on all four sides. */
  const frameOf = field => {
    for (let node = field; node && node !== document.body; node = node.parentElement) if (look(node).border.every(Boolean)) return node;
  };
  /** The next box out that could hold `element` where it cuts its content off. */
  function* clippers(element) {
    let position = getComputedStyle(element).position;
    for (let node = element.parentElement; node && node !== document.documentElement; node = node.parentElement) {
      if (element.closest(':modal, :popover-open') && !node.closest(':modal, :popover-open')) return;
      const style = getComputedStyle(node);
      const holds = style.transform !== 'none' || style.filter !== 'none' || style.backdropFilter !== 'none' || /paint|layout|strict|content/.test(style.contain) || style.containerType !== 'normal';
      if (position === 'fixed' && !holds) continue;
      if (position === 'absolute' && style.position === 'static' && !holds) continue;
      if (style.overflowX !== 'visible' || style.overflowY !== 'visible') yield node;
      position = style.position;
    }
  }
  const held = new Map();
  window.fieldFocus = {
    clippers, rgba, over, ground, contrast,
    /** Marks and names each field on show that can take the focus. */
    list() {
      const modals = [...document.querySelectorAll(':modal, [aria-modal=true]')].filter(shown);
      const front = modals.at(-1);
      return [...document.querySelectorAll(FIELDS)]
        .filter(field => shown(field) && !field.disabled && !field.closest('[inert], [aria-hidden=true]') && (!front || front.contains(field)))
        .filter(field => field.parentElement?.closest('[contenteditable]:not([contenteditable=false])') === null)
        .filter(field => !exceptions.some(({ selector }) => field.matches(selector)))
        .map(field => {
          field.dataset.focusCheck ??= String((window.fieldFocusCount = (window.fieldFocusCount ?? 0) + 1));
          return { id: field.dataset.focusCheck, name: place(field), select: field.tagName === 'SELECT' };
        });
    },
    /** Selects the field's pane, as a click on its edge would. A selected pane may bring its file panel and move everything, which is not the field's doing. */
    selectPane(id) {
      const pane = document.querySelector(`[data-focus-check="${id}"]`)?.closest('[data-pane-id]');
      if (!pane || pane.classList.contains('is-selected')) return false;
      pane.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true }));
      return true;
    },
    /** Focuses the control before the field in its dialog or pane, or after it; for the first field, the dialog or pane itself. */
    beside(id, before) {
      const field = document.querySelector(`[data-focus-check="${id}"]`);
      const around = field.closest('dialog, [role=dialog], [data-pane-id]') ?? document.body;
      const stops = [...around.querySelectorAll('a[href], button, input, select, textarea, summary, [tabindex], [contenteditable]:not([contenteditable=false])')]
        .filter(element => element === field || (element.tabIndex >= 0 && !element.disabled && shown(element) && !element.closest('[inert]')));
      const next = stops[stops.indexOf(field) + (before ? -1 : 1)] ?? (before ? around : undefined);
      if (next === around && !around.hasAttribute('tabindex')) around.tabIndex = -1;
      next?.focus({ preventScroll: true });
      return !!next && document.activeElement === next;
    },
    /** Whether the field holds the focus, the way the keyboard gives it. */
    holds(id) {
      const field = document.querySelector(`[data-focus-check="${id}"]`);
      return !!field && document.activeElement === field && field.matches(':focus-visible');
    },
    /** The page as it looks with nothing focused. */
    rest(id) {
      const field = document.querySelector(`[data-focus-check="${id}"]`);
      if (!field) return false;
      document.activeElement?.blur();
      if (!field.isConnected) return false;
      field.scrollIntoView({ block: 'center', inline: 'nearest', behavior: 'instant' });
      const looks = new Map(), rects = new Map();
      for (const element of document.querySelectorAll('body *')) {
        looks.set(element, look(element));
      }
      for (let node = field; node && node !== document.body; node = node.parentElement) rects.set(node, rect(node));
      held.set(id, { looks, rects });
      return true;
    },
    /** Where the field's box is, for a picture; at rest its border may be transparent. */
    frame(id) {
      const field = document.querySelector(`[data-focus-check="${id}"]`);
      return field && rect(field.closest('.field-box') ?? frameOf(field) ?? field);
    },
    /** What is wrong with the field now that it holds the focus. */
    focused(id) {
      const field = document.querySelector(`[data-focus-check="${id}"]`);
      const problems = [];
      if (!field || document.activeElement !== field) return { problems: ['it did not take the focus'] };
      const { looks, rects } = held.get(id);
      const frame = frameOf(field);
      if (!frame) return { problems: ['nothing around it has a visible border on all four sides'] };
      const now = look(frame), before = looks.get(frame);
      if (!before) return { problems: [`its box ${name(frame)} was not there before the focus`] };
      const outer = rect(frame);
      const says = frame === field ? 'its border' : `its box ${name(frame)}`;

      if (new Set(now.border).size !== 1) problems.push(`${says} is not the same on all four sides: ${now.border.join(' | ')}`);
      if (now.border.some((side, i) => side === before.border[i])) problems.push(`${says} does not change on every side (${before.border.join(' | ')} → ${now.border.join(' | ')})`);
      const line = rgba(getComputedStyle(frame).borderTopColor), back = ground(frame);
      const seen = contrast(over(line, back), back);
      if (seen < 3) problems.push(`${says} is hard to see: ${seen.toFixed(2)}:1 against its background`);
      if (now.outline) problems.push(`${says} also has an outline: ${now.outline}`);
      if (now.shadow !== before.shadow) problems.push(`${says} also gets a shadow: ${now.shadow}`);
      for (const change of altered(now, before)) problems.push(`${says} changes more than its colour, ${change}`);

      // Nothing inside the box, or around it, shows the focus as well.
      const inside = [...frame.querySelectorAll('*')];
      for (const element of inside) {
        const { outline, shadow, border } = look(element), was = looks.get(element);
        const own = element.contains(field) || field.contains(element);
        if (outline && (own || outline !== was?.outline)) problems.push(`${name(element)} inside it has an outline: ${outline}`);
        if (shadow && (own || (was && shadow !== was.shadow))) problems.push(`${name(element)} inside it has a shadow: ${shadow}`);
        if (was && border.some((side, i) => side !== was.border[i])) problems.push(`${name(element)} inside it changes its border`);
        // An editor marks the line the caret is on, which a click moves.
        if (was && !element.matches('.cm-line, .cm-gutterElement')) for (const change of altered(look(element), was)) problems.push(`${name(element)} inside it changes its ${change}`);
      }
      for (let node = frame.parentElement; node && node !== document.body; node = node.parentElement) {
        const { outline, shadow, border } = look(node), was = looks.get(node), at = rect(node);
        if (outline && outline !== was?.outline) problems.push(`${name(node)} around it gets an outline`);
        // A pane marks itself as the selected one; a box drawn close round the field is a second frame.
        const close = outer.left - at.left < 24 && at.right - outer.right < 24 && outer.top - at.top < 24 && at.bottom - outer.bottom < 24;
        if (close && border.every(Boolean)) problems.push(`it is a box in a box: ${name(node)} has a border too`);
        if (close && was && (shadow !== was.shadow || border.some((side, i) => side !== was.border[i]))) problems.push(`${name(node)} around it changes too`);
        if (close && was) for (const change of altered(look(node), was)) problems.push(`${name(node)} around it changes its ${change}`);
      }

      for (const node of [field, frame]) if (rects.get(node) && moved(rects.get(node), rect(node))) problems.push(`${name(node)} moves or changes size: ${JSON.stringify(rects.get(node))} → ${JSON.stringify(rect(node))}`);

      // The whole line is on show: not cut off by a scroller, the window or a neighbour.
      for (const node of clippers(frame)) {
        const box = node.getBoundingClientRect(), style = getComputedStyle(node);
        const left = box.left + node.clientLeft, top = box.top + node.clientTop;
        const cut = [];
        if (style.overflowX !== 'visible' && (outer.left < left - 0.5 || outer.right > left + node.clientWidth + 0.5)) cut.push('sideways');
        if (style.overflowY !== 'visible' && outer.height <= node.clientHeight && (outer.top < top - 0.5 || outer.bottom > top + node.clientHeight + 0.5)) cut.push('above or below');
        if (cut.length) problems.push(`${says} is cut off ${cut.join(' and ')} by ${name(node)}`);
      }
      if (outer.left < -0.5 || outer.right > innerWidth + 0.5) problems.push(`${says} leaves the window`);
      const covered = new Set();
      // Between the corners: the points of a rounded one are not on the line.
      const corner = Math.min(parseFloat(getComputedStyle(frame).borderTopLeftRadius) || 0, outer.width / 2, outer.height / 2) + 1;
      for (const at of [0, 0.5, 1]) {
        const x = outer.left + corner + (outer.width - 2 * corner) * at, y = outer.top + corner + (outer.height - 2 * corner) * at;
        for (const [px, py] of [[x, outer.top + 0.5], [x, outer.bottom - 0.5], [outer.left + 0.5, y], [outer.right - 0.5, y]]) {
          if (px < 0 || py < 0 || px >= innerWidth || py >= innerHeight) continue;
          const hit = document.elementFromPoint(px, py);
          if (hit && !frame.contains(hit) && !hit.contains(frame)) covered.add(name(hit));
        }
      }
      if (covered.size) problems.push(`${says} is covered by ${[...covered].join(', ')}`);

      // One line of things in one box: they share its middle.
      if (frame !== field && outer.height <= 56) {
        const middle = outer.top + outer.height / 2;
        for (const child of frame.children) {
          const box = child.getBoundingClientRect(), style = getComputedStyle(child);
          if (!box.width || !shown(child) || style.position === 'absolute') continue;
          if (Math.abs(box.top + box.height / 2 - middle) > 1.5) problems.push(`${name(child)} is ${(box.top + box.height / 2 - middle).toFixed(1)}px off the middle of its box`);
        }
      }
      return { problems: [...new Set(problems)], frame: name(frame), rect: outer };
    },
  };
}

/** Runs in the page: what the keyboard has focused, and what is wrong with its ring if it is a button or link in `within`. */
function ring(within) {
  const element = document.activeElement;
  if (!element || element === document.body || element.id === 'focus-start') return { end: true };
  const seen = element.dataset.ringSeen;
  element.dataset.ringSeen = '1';
  if (seen) return { end: true };
  if (!element.matches(`${within} :is(button, summary, a[href])`)) return {};
  const { clippers, rgba, over, ground, contrast } = window.fieldFocus;
  const style = getComputedStyle(element), label = (element.getAttribute('aria-label') || element.textContent).trim().slice(0, 24);
  const width = style.outlineStyle === 'none' ? 0 : parseFloat(style.outlineWidth), wrong = [];
  if (!width) return { ring: true, wrong: [`${label}: no ring`] };
  const offset = parseFloat(style.outlineOffset), color = rgba(style.outlineColor);
  // Drawn inwards it lies on the button, outwards on what is behind it.
  const back = ground(offset < 0 ? element : element.parentElement);
  const visible = contrast(over(color, back), back);
  // The palette's own ring is 2.6:1 on a grey fill; this is for one that is transparent or lost.
  if (visible < 2) wrong.push(`${label}: its ring cannot be seen, ${style.outlineColor} is ${visible.toFixed(2)}:1`);
  const room = Math.max(0, width + offset), at = element.getBoundingClientRect();
  for (const node of clippers(element)) {
    const box = node.getBoundingClientRect(), left = box.left + node.clientLeft, top = box.top + node.clientTop;
    if (at.left - room < left - 0.5 || at.top - room < top - 0.5 || at.right + room > left + node.clientWidth + 0.5 || at.bottom + room > top + node.clientHeight + 0.5) wrong.push(`${label}: its ring is cut off by .${node.classList[0]}`);
  }
  return { ring: true, wrong };
}
/**
 * Presses Tab from the top of the page to its end, and checks the keyboard's
 * focus ring on each button and link in `within` it comes by. `reach` names
 * controls Tab has to come by; one it does not is wrong, never focused by hand.
 */
export async function checkRings(page, within, { reach = [] } = {}) {
  await page.evaluate(install, EXCEPTIONS);
  const style = await page.addStyleTag({ content: STILL });
  // Tab goes on from here, whatever had the focus before.
  await page.evaluate(() => {
    const start = document.createElement('span');
    start.id = 'focus-start'; start.tabIndex = -1; start.style.cssText = 'position:fixed;top:0;left:0';
    document.body.prepend(start);
    start.focus();
  });
  const wrong = [];
  let checked = 0, ended = false;
  for (let press = 0; press < 300 && !ended; press++) {
    await page.keyboard.press('Tab');
    const found = await page.evaluate(ring, within);
    ended = !!found.end;
    if (found.ring) { checked++; wrong.push(...found.wrong); }
  }
  if (!ended) wrong.push('Tab did not come to the end of the page');
  wrong.push(...await page.evaluate(reach => reach.filter(selector => !document.querySelector(`:is(${selector})[data-ring-seen]`)).map(selector => `Tab does not reach ${selector}`), reach));
  await page.evaluate(() => {
    document.getElementById('focus-start')?.remove();
    for (const element of document.querySelectorAll('[data-ring-seen]')) delete element.dataset.ringSeen;
  });
  await style.evaluate(element => element.remove());
  return { wrong, checked };
}

/** Runs in the page: where to click a field; at its far end if it can hold tags, which have a button of their own. */
const inTheText = element => ({ x: element.isContentEditable ? element.clientWidth - 8 : Math.min(element.clientWidth / 2, 60), y: element.clientHeight / 2 });

/** Nothing moves while it is measured. */
const STILL = '*, *::before, *::after { transition: none !important; animation: none !important; caret-color: transparent !important; scroll-behavior: auto !important; }';

/** Waits until the field has kept its place for a while. */
async function settled(page, id) {
  let last = '', same = 0;
  for (let turn = 0; turn < 40 && same < 4; turn++) {
    const now = await page.evaluate(id => {
      const places = [];
      for (let node = document.querySelector(`[data-focus-check="${id}"]`); node; node = node.parentElement) { const { x, y, width, height } = node.getBoundingClientRect(); places.push([x, y, width, height]); }
      return JSON.stringify(places);
    }, id);
    same = now === last ? same + 1 : 0;
    last = now;
    await page.waitForTimeout(50);
  }
}

/**
 * Checks every field on `page`, focused with the mouse and with the keyboard,
 * in the light and the dark theme. Returns what is wrong, one line each, and
 * the fields it looked at. `shot({ name, theme, rect, state, wrong })` may take
 * a picture: of the field at rest (state 'blur') and focused ('focus').
 */
export async function checkFields(page, { themes = ['light', 'dark'], within, shot } = {}) {
  await page.evaluate(install, EXCEPTIONS);
  const style = await page.addStyleTag({ content: STILL });
  const wrong = [], checked = new Map();
  const kept = await page.evaluate(() => document.documentElement.dataset.theme);
  for (const theme of themes) {
    await page.evaluate(value => { document.documentElement.dataset.theme = value; }, theme);
    const fields = await page.evaluate(() => window.fieldFocus.list());
    for (const { id, name, select } of fields) {
      const field = page.locator(`[data-focus-check="${id}"]`);
      if (within && !(await field.evaluate((element, selector) => !!element.closest(selector), within).catch(() => false))) continue;
      // What it looks like at rest is taken before anything focuses it, so a
      // shift that only the first focus makes, and that then stays, shows up.
      if (await page.evaluate(id => window.fieldFocus.selectPane(id), id) || !checked.has(id)) await settled(page, id);
      for (const how of ['mouse', 'keyboard']) {
        const report = problem => wrong.push(`${name}: ${problem} (${theme}, ${how})`);
        await page.mouse.move(0, 0); // nothing is hovered, at rest or focused
        if (!(await page.evaluate(id => window.fieldFocus.rest(id), id))) { report('gone once the focus left it'); continue; }
        if (how === 'mouse' && shot) {
          const rect = await page.evaluate(id => window.fieldFocus.frame(id), id);
          if (rect) await shot({ name, theme, state: 'blur', rect });
        }
        // Neither way falls back on focus(): a field a click or Tab does not reach is wrong.
        if (how === 'keyboard') {
          let there = false;
          for (const before of [true, false]) {
            if (there || !(await page.evaluate(([id, before]) => window.fieldFocus.beside(id, before), [id, before]))) continue;
            // A radio button on the way takes a Tab of its own.
            for (let press = 0; press < 4 && !there; press++) {
              await page.keyboard.press(before ? 'Tab' : 'Shift+Tab');
              there = await page.evaluate(id => window.fieldFocus.holds(id), id);
            }
          }
          if (!there) { report('Tab does not reach it'); continue; }
        } else if (select) {
          // A click opens a native select's own list, which is not the page's.
          await field.focus();
        } else {
          const missed = await field.click({ timeout: 5000, position: await field.evaluate(inTheText) }).then(() => {}, error => error.message.split('\n')[0]);
          if (missed) { report(`a click does not reach it: ${missed}`); continue; }
          await page.mouse.move(0, 0);
        }
        if (!checked.has(id)) await settled(page, id);
        const { problems, rect } = await page.evaluate(id => window.fieldFocus.focused(id), id);
        problems.forEach(report);
        if (how === 'mouse') checked.set(id, name);
        if (rect && (how === 'mouse' || problems.length)) await shot?.({ name, theme, state: 'focus', rect, wrong: problems.length > 0 });
      }
    }
  }
  await page.evaluate(value => { if (value) document.documentElement.dataset.theme = value; else delete document.documentElement.dataset.theme; }, kept);
  await style.evaluate(element => element.remove());
  return { wrong, checked: [...checked.values()] };
}
