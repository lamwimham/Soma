// Contract checks for the vendored Lucide/Phosphor interface icon set.
import assert from 'node:assert/strict';
import { readFileSync, existsSync } from 'node:fs';

const root = new URL('../', import.meta.url);
const read = (path) => readFileSync(new URL(path, root), 'utf8');

const requiredKeys = [
  'alert',
  'arrow',
  'back',
  'check',
  'chevronDown',
  'clock',
  'close',
  'collapse',
  'control',
  'dock',
  'expand',
  'exitFullscreen',
  'file',
  'fileFilled',
  'folderChange',
  'folderClosed',
  'folderOpen',
  'fullscreen',
  'guide',
  'maximizeConversation',
  'panelClose',
  'guideSmall',
  'plus',
  'refresh',
  'restoreConversation',
  'split',
  'terminal',
  'tool',
  'workbench',
];
const phosphorKeys = new Set(['fileFilled', 'folderClosed', 'folderOpen']);

assert.ok(existsSync(new URL('ui/icons.js', root)), 'ui/icons.js must exist');

const source = read('ui/icons.js');
const model = await import(`data:text/javascript;base64,${Buffer.from(source).toString('base64')}`);
const icons = model.ICONS;
assert.ok(icons && typeof icons === 'object', 'ui/icons.js must export ICONS');

for (const key of requiredKeys) {
  const markup = icons[key];
  assert.equal(typeof markup, 'string', `${key} must be a string`);
  assert.ok(markup.startsWith('<svg'), `${key} must start with <svg`);
  assert.ok(markup.includes('aria-hidden="true"'), `${key} must be decorative and aria-hidden`);
  if (phosphorKeys.has(key)) {
    assert.ok(markup.includes('viewBox="0 0 256 256"'), `${key} must use the Phosphor 256 viewBox`);
    assert.ok(markup.includes('fill="currentColor"'), `${key} must be a filled Phosphor icon`);
  } else {
    assert.ok(markup.includes('viewBox="0 0 24 24"'), `${key} must use the Lucide 24 viewBox`);
    assert.ok(markup.includes('stroke="currentColor"'), `${key} must be a Lucide line icon`);
    assert.ok(markup.includes('stroke-width="2"'), `${key} must keep the Lucide 2px stroke`);
    assert.ok(!markup.includes('class="lucide'), `${key} must not carry vendor CSS classes`);
  }
}

// These controls need visibly distinct Lucide glyphs instead of old lookalikes.
const distinctGlyphs = {
  control: 'M9.671 4.136',
  guide: 'M12 5v16',
  guideSmall: 'M12 5v16',
  split: 'M12 2v20',
  fullscreen: 'M21 16v5h-5',
  exitFullscreen: 'M9 19.8V15',
  panelClose: 'm8 9 3 3-3 3',
  maximizeConversation: 'M15 3h6v6',
  restoreConversation: 'm14 10 7-7',
};
for (const [key, marker] of Object.entries(distinctGlyphs)) {
  assert.ok(icons[key].includes(marker), `${key} must use the distinct Lucide glyph (${marker})`);
}

assert.ok(source.includes('Lucide Icons 1.96.0') && source.includes('ISC'), 'icons.js must record Lucide version and license');
assert.ok(source.includes('Phosphor Icons 2.1.1') && source.includes('MIT'), 'icons.js must record Phosphor version and license');

// Every icon referenced from the UI scripts must exist in the vendored set.
const workbench = await import(`data:text/javascript;base64,${Buffer.from(read('ui/workbench.js')).toString('base64')}`);
for (const tab of workbench.WORKBENCH_TABS) {
  assert.ok(icons[tab.icon], `workbench tab icon ${tab.icon} must exist`);
}

for (const file of ['ui/app.js', 'ui/shell.js', 'ui/dom.js', 'ui/workbench.js']) {
  const text = read(file);
  for (const match of text.matchAll(/setIcon\([^,]+,\s*'([A-Za-z0-9_]+)'/g)) {
    assert.ok(icons[match[1]], `${file} references missing icon ${match[1]}`);
  }
  for (const match of text.matchAll(/icon:\s*'([A-Za-z0-9_]+)'/g)) {
    assert.ok(icons[match[1]], `${file} references missing icon ${match[1]}`);
  }
}

const dom = read('ui/dom.js');
assert.ok(!dom.includes('export const ICONS'), 'ui/dom.js must not keep the hand-drawn icon table');
assert.ok(dom.includes("from './icons.js'"), 'ui/dom.js must import the vendored icons');

const html = read('ui/index.html');
const inlineSvgs = [...html.matchAll(/<svg\b[\s\S]*?<\/svg>/g)].map((match) => match[0]);
assert.ok(inlineSvgs.length >= 10, 'index.html should keep its static inline icons');
for (const svg of inlineSvgs) {
  assert.ok(
    svg.includes('viewBox="0 0 24 24"') || svg.includes('viewBox="0 0 256 256"'),
    `unexpected inline icon viewBox: ${svg.slice(0, 120)}`,
  );
  assert.ok(svg.includes('aria-hidden="true"'), 'inline icons must be aria-hidden');
  assert.ok(
    svg.includes('class="lucide') || svg.includes('viewBox="0 0 256 256"'),
    'inline icons must come from Lucide or the filled Phosphor set',
  );
}
assert.ok(!html.includes('lucide-sprout'), 'brand and hero marks must use the Soma mascot asset');
assert.ok(existsSync(new URL('ui/logo.png', root)), 'ui/logo.png must exist');
assert.ok((html.match(/src="logo\.png"/g) || []).length >= 4, 'brand, hero, boot, and setup marks must use logo.png');
assert.ok(html.includes('lucide-settings'), 'header settings must use the distinct Lucide settings glyph');
assert.ok(html.includes('lucide-panel-right-open'), 'header Workbench expand must use Lucide panel-right-open');
assert.ok(html.includes('M216,72H131.31'), 'workspace folder chip must use the Phosphor folder fill');

const notices = read('THIRD_PARTY_NOTICES.md');
assert.ok(notices.includes('Lucide Icons') && notices.includes('ISC License'), 'notices must include Lucide ISC text');
assert.ok(notices.includes('Phosphor Icons') && notices.includes('MIT License'), 'notices must include Phosphor MIT text');
assert.ok(notices.includes('1.96.0') && notices.includes('2.1.1'), 'notices must record vendored versions');

console.log(`${requiredKeys.length} interface icon checks passed`);
