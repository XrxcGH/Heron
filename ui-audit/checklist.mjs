// The UI checklist: every rule a release must meet, in one place.
//   node ui-audit/checklist.mjs           writes the wiki page to ui-audit/report/UI-checklist.md
//
// `by` says who checks it:
//   script: rule names from the audit, which fail the build on GitHub by themselves
//   test:   the app's own tests must cover it, because it needs made-up mail or a made-up fault
//   person: only someone looking can judge it
// Items with `when` start to apply once that part of the app exists.
import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const script = (...rules) => ({ by: 'script', rules });
const test = { by: 'test' };
const person = { by: 'person' };

export const CHECKLIST = {
  'Spacing and padding': [
    ['S1', 'Every padding, margin, and gap comes from the spacing tokens: 4, 8, 12, 16, 20, 24, and 32 px, or 2 px inside a small control.', script('source')],
    ['S2', 'Left and right padding match, within 1 px, in every bar, card, button, field, menu item, and badge.', script('padding-sides')],
    ['S3', 'Top and bottom padding match, within 1 px, in every bar and control.', script('padding-ends')],
    ['S4', 'Items alike in a row or column have equal gaps, within 1 px.', script('even-gaps')],
    ['S5', 'Related things sit close together, and groups have more space between them than inside them.', person],
    ['S6', 'No large empty area sits beside content that is cut or scrolling.', person],
  ],
  'Alignment and centering': [
    ['A1', 'Text and icons sit in the middle of every button, tab, and badge: within 1.5 px sideways, and 1 px up or down for icons.', script('center-sideways', 'center-upright')],
    ['A2', 'Things side by side in a bar share one middle line.', script('row-aligned')],
    ['A3', 'Controls side by side have the same height.', script('same-height')],
    ['A4', 'Left edges in a column are either equal or clearly different, never a few pixels apart.', script('shared-edge')],
    ['A5', 'Dialogs sit in the middle of the window.', script('dialog-centered')],
    ['A6', 'Every icon, dot, letter tile, and picture is in line with the text beside it, within 1 px.', script('icon-in-line')],
    ['A7', 'Nothing looks off-center to the eye, even where the numbers are right.', person],
  ],
  'Fit and overflow': [
    ['F1', 'Nothing scrolls sideways, at any window size from 480 px wide, or at 320 px for people who zoom in.', script('scroll-sideways')],
    ['F2', 'No letters are cut at any edge. Text that must be shortened ends in an ellipsis and keeps enough room to recognize it.', script('text-cut')],
    ['F3', 'Shortened text outside a list row has the full text in a tooltip. A list row opens to show it.', script('cut-has-tooltip')],
    ['F4', 'Text never covers other text.', script('text-overlap')],
    ['F5', 'No control is partly cut off.', script('control-cut')],
    ['F6', 'Menus, lists of suggestions, and dialogs stay inside the window.', script('popup-inside')],
    ['F7', 'All of this holds with very long names, words with no spaces, right-to-left text, emoji, and stacked accents.', script('text-cut', 'text-overlap', 'scroll-sideways')],
    ['F8', 'All of this holds with wider letter, word, and line spacing (WCAG 1.4.12).', script('text-cut', 'text-overlap', 'control-cut')],
    ['F9', 'Going from a wide window to a narrow one and back restores every pane.', script('panes-come-back')],
    ['F10', 'In a short window, only the body of a dialog scrolls. Its title and buttons stay in view.', person],
    ['F12', 'All of this holds with words half as long again, as in many other languages.', script('text-cut', 'text-overlap', 'control-cut')],
    ['F13', 'Nothing lies over a part of a control, where a click would miss it.', script('control-covered')],
    ['F11', 'A bar that runs out of room drops detail in a planned order, and never hides a warning.', person],
  ],
  'Text and type': [
    ['T1', 'Text is at least 11 px at 100 percent text size.', script('text-size')],
    ['T2', 'Text sizes, fonts, and colors come from the tokens only.', script('source')],
    ['T3', 'Text can grow to 200 percent, through the app or through Windows, with nothing lost.', person],
    ['T4', 'Lines of reading text stay under about 75 characters.', person],
    ['T5', 'Numbers in a column use digits of equal width.', person],
    ['T6', 'Fonts ship with the app, and so do their licenses.', script('no-outside-requests')],
    ['T7', 'Text under 20 px has a whole size in every density and text size, because it is sharper.', script('whole-text-size')],
  ],
  'Color and contrast': [
    ['C1', 'Text has a contrast of at least 4.5 to 1, or 3 to 1 when large. This includes placeholders and chosen colors.', script('contrast-text')],
    ['C2', 'Unavailable controls stay readable, at 3 to 1 or more.', script('contrast-text')],
    ['C3', 'Icons and the edges of fields have a contrast of at least 3 to 1.', script('contrast-control')],
    ['C4', 'Color is never the only sign. There is also a word, letter, icon, pattern, or shape.', person],
    ['C5', 'Each color has one job. An accent never looks like a tab, an account, or a warning. The default accent and the People tab are both gray on purpose.', person],
    ['C6', 'Default tab colors differ clearly, also for people with color blindness, unless each has its own icon and word.', person],
    ['C7', 'No raw color outside the token file, and no stock blue, indigo, or violet from a design library.', script('source')],
    ['C8', 'No gradient from blue to purple. About 60 percent is background, 30 percent surfaces, and 10 percent accent. This is a guide, and colors a person chose do not count.', person],
    ['C9', 'Light and dark set the same tokens.', script('source')],
    ['C10', 'All four Windows contrast themes work. What is selected, focused, or unread is still clear.', person],
    ['C12', 'In contrast themes, no text disappears into the color behind it, also when it is selected or focused.', script('text-shows')],
    ['C11', 'The window never flashes the wrong mode when it opens.', person],
  ],
  'States': [
    ['V1', 'Pointing at something, pressing it, or selecting it never moves or resizes anything.', script('no-jump')],
    ['V2', 'Loading, empty, failed, and offline each look different and say what is true. Nothing claims to be empty before it was checked.', test],
    ['V3', 'An empty screen says what it is and what to do next.', person],
    ['V4', 'An unavailable control says why, also to keyboard and screen reader users.', person],
    ['V5', 'Unread, selected, focused, and pointed-at rows differ from each other in every combination.', person],
    ['V6', 'Fast work shows no loading sign. Wait about 300 ms first.', test],
    ['V7', 'An update never closes a menu, takes focus, or moves what someone is reading.', test, 'live mail'],
    ['V8', 'No screen shows a word such as "undefined" or "NaN".', script('placeholder-text')],
  ],
  'Keyboard and focus': [
    ['K1', 'Everything that works with a mouse works with the keyboard.', person],
    ['K2', 'Focus is always easy to see, whole, and on screen.', script('focus-visible')],
    ['K3', 'Escape closes the top menu or dialog, and focus goes back to what opened it.', script('escape-closes', 'focus-returns')],
    ['K4', 'Tab stays inside an open dialog, and can always leave everything else.', script('focus-stays')],
    ['K5', 'After an archive, move, or delete, a neighbor is selected and focus stays in the list.', test, 'mail actions'],
    ['K6', 'Shortcuts of one letter are off by default and do nothing while someone types.', test, 'shortcuts'],
    ['K7', 'Every drag has a menu item or a button that does the same.', person],
  ],
  'Screen readers': [
    ['R1', 'No accessibility violations in axe for WCAG 2.2 A and AA and its best practices.', script('axe')],
    ['R2', 'A button that opens a menu says whether it is open.', script('expanded-is-true')],
    ['R3', 'NVDA and Narrator can read, move through, open, and leave the list. Record the versions.', person],
    ['R4', 'New results, sends, and errors are announced once, without moving focus.', test],
    ['R5', 'A list says the true position and total, also while most rows are not drawn.', test],
    ['R6', 'No button or link sits inside a list row that is an option.', script('option-is-plain')],
  ],
  'Pointer and motion': [
    ['P1', 'Everything to click is at least 24 by 24 px, in every density and text size.', script('target-size')],
    ['P2', 'When the system asks for less motion, nothing slides or loops.', script('less-motion')],
    ['P3', 'Motion is short, and nothing flashes more than three times a second.', person],
  ],
  'Settings and customization': [
    ['U1', 'Every choice in Settings passes this whole list alone.', script('settings-stay')],
    ['U2', 'Very light, very dark, and very bright accents pass too, in both modes.', script('contrast-text', 'contrast-control')],
    ['U3', 'Every choice shows at once and is still there after a restart.', script('settings-stay')],
    ['U4', 'Every setting can be put back to its default, alone and all together.', test],
    ['U5', 'Two accounts never look the same: the letter, color, or pattern differs.', test],
    ['U6', 'Every pane order works, with each pane hidden in turn, and hidden panes are easy to bring back.', person],
  ],
  'Dialogs, errors, and messages': [
    ['D1', 'An error says what happened and what to do next, and stays until it is seen.', person],
    ['D2', 'What can be undone happens at once and offers Undo. What cannot be undone asks first, with the safe answer focused.', test, 'mail actions'],
    ['D3', 'The button names the action, such as "Delete forever", not "OK".', person],
    ['D4', 'A short message never covers a control or content someone needs.', person],
    ['D5', 'Leaving a form or a draft never loses what was typed.', test, 'writing mail'],
  ],
  'Email': [
    ['E1', 'Wherever mail from several accounts is mixed, each item names its account.', person],
    ['E2', 'The From account is always in view while writing, and a reply uses the account that got the message.', test, 'writing mail'],
    ['E3', 'The real address of a sender is shown, with a warning when the name looks like another address.', test, 'real mail'],
    ['E4', 'Text from mail cannot reorder or hide anything around it, such as a date or the real ending of a file name.', test, 'real mail'],
    ['E5', 'A message with no subject, sender, or date shows plain words instead.', test],
    ['E6', 'HTML mail cannot run anything, cover the app, or scroll the window sideways. It is readable in dark mode.', test, 'real mail'],
    ['E7', 'Each send has one clear state: draft, waiting, sending, sent, failed, or may have been sent.', test, 'sending'],
    ['E8', 'New mail does not move the row under the pointer.', test, 'live mail'],
    ['E9', 'A preview shows the real pages, sheets, slides, or model, and says so when the layout is approximate. A bad file closes only its preview.', test, 'file previews'],
  ],
  'Writing': [
    ['W1', 'American English spelling and correct grammar in the app, the documents, and code comments.', script('writing', 'source')],
    ['W2', 'The Oxford comma in every list of three or more.', script('writing', 'source')],
    ['W3', 'No em or en dashes, and no hyphen used as one.', script('writing', 'source')],
    ['W4', 'Sentence case for titles, buttons, menus, and labels.', script('writing')],
    ['W5', 'No exclamation points, emoji, "e.g.", "i.e.", or "etc." in the app.', script('writing')],
    ['W6', 'Plain words, with no filler, stock phrases, or technical terms people do not know.', script('writing')],
    ['W7', 'One name for each thing and each action, everywhere.', person],
    ['W8', 'A person has read every new piece of text aloud. A script misses some grammar, such as "Heron keep your mail".', person],
    ['W9', 'Counts are right for zero, one, and many, as in "1 conversation".', test],
  ],
  'Windows and release': [
    ['Z1', 'The app is sharp and complete at 100, 125, 150, and 200 percent display scaling.', script('text-cut', 'control-cut')],
    ['Z2', 'It works snapped to half and a quarter of the screen, and after moving to a screen with other scaling.', person],
    ['Z3', 'It never writes an error to the console, and never contacts anything outside the app by itself.', script('no-errors', 'no-outside-requests')],
    ['Z4', 'The installed app opens on a clean Windows account, closes fully, and can be removed.', person],
    ['Z5', 'The icon is clear at 16, 24, 32, and 48 px on light and dark taskbars.', person],
    ['Z6', 'Pictures load, and every link goes somewhere real.', script('picture-loads')],
    ['Z7', 'The inbox opens within 2 seconds and scrolls without stutter with 100,000 messages.', person],
  ],
};

export const ITEMS = Object.entries(CHECKLIST).flatMap(([section, list]) => list.map(([id, text, how, when]) => ({ id, section, text, ...how, when })));

export function markdown() {
  const who = { script: 'Script', test: 'App test', person: 'Person' };
  const count = (by) => ITEMS.filter((i) => i.by === by).length;
  return [
    `Every release must meet all ${ITEMS.length} rules. ${count('script')} are checked by script on GitHub for every push, ${count('test')} by the app's own tests, and ${count('person')} by a person before each release.`,
    '',
    'A rule marked "From" starts to apply when that part of the app exists. This page is written by `ui-audit/checklist.mjs`, so change it there.',
    ...Object.entries(CHECKLIST).flatMap(([section, list]) => ['', `## ${section}`, '', '| Rule | What must be true | Checked by |', '|---|---|---|', ...list.map(([id, text, how, when]) => `| ${id} | ${text}${when ? ` From: ${when}.` : ''} | ${who[how.by]}${how.rules ? `: ${how.rules.map((r) => `\`${r}\``).join(', ')}` : ''} |`)]),
    '',
  ].join('\n');
}

if (import.meta.main) {
  const out = join(import.meta.dirname, 'report');
  mkdirSync(out, { recursive: true });
  writeFileSync(join(out, 'UI-checklist.md'), markdown());
  console.log(`Wrote ${ITEMS.length} rules to ui-audit/report/UI-checklist.md`);
}
