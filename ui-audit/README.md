# UI audit

Measures the real window against the UI checklist. It needs no person and no AI tool, and it runs on GitHub for every push.

| Command | What it does |
|---|---|
| `npm run audit:ui` | Opens the built app in seven looks and measures every screen. Run `npm run build` first |
| `npm run audit:ui -- --full` | The same in 32 looks, with extreme colors. Every release needs it |
| `npm run check:source` | Finds raw colors and spacing, and checks spelling, grammar, and style |
| `npm run test:audit` | Plants a fault for each page rule and proves that it is caught |
| `npm run check:release` | Fails unless every rule a script cannot check is recorded for this version, with both approvals |

The report and its marked screenshots are in `ui-audit/report/`, which git ignores. A full run also puts a picture of every state in every look in `ui-audit/report/looks/`.

## When a check fails

Fix the app. If the app is right, for example a menu item that keeps room for a check mark, add `data-ui-ok="padding-sides: room for the check mark"` to the element. The reason is required, and every report lists it. There is no list of failures to ignore.

## Changing the rules

- The checklist is in `checklist.mjs`, and `node ui-audit/checklist.mjs` writes the wiki page from it.
- The numbers are in `limits.mjs`, and accepted names and terms are in `words.txt`.
- A new page rule needs a faulty example and a clean one in `self-test.mjs`.
- New screens and dialogs go in `states.mjs`. Find things by role and name, never by class.

## Releases

1. Run `node ui-audit/release-gate.mjs --start` to write an empty record for the version.
2. Go through every rule marked "Person" or "App test", and write `pass` beside it. A rule for a part that does not exist yet can say `not built: ` and what is missing.
3. Whoever prepared the release and a reviewer who did not work on it each write `approved ` and the value of `app` under `approvals`.
4. Commit the record. If the app changes after that, the record is out of date, and the checks and approvals start again.
