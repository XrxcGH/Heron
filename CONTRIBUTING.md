# Contributing to Heron

Thank you for helping. Heron is in early development, so expect things to move.

## Before you start

- Read the [code of conduct](CODE_OF_CONDUCT.md).
- For anything larger than a small fix, open an issue first so we can agree on the approach.
- Report security problems privately, as [SECURITY.md](SECURITY.md) says.

## Set up

You need Windows, Node.js 24.2 or later, and [Rust](https://rustup.rs/). Then:

```sh
npm ci
npm run build
npm run tauri dev
```

The checks run with:

```sh
npm run typecheck
npm test
npm run build
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
npm run check:text
npm run check:source
```

`npm run build` comes before `npm run tauri dev` and `cargo`, because the app includes the files it makes. Once is enough for `npm run tauri dev`. `npm run tauri build` makes the installer, in `target/release/bundle/nsis`.

## Rules for changes

- Keep the checks passing, and add tests with your change.
- Never commit personal detail: real names, addresses, domains, messages, credentials, or anyone's own setup, including in documents, tests, and commit messages. Use `example.com` and made-up mail.
- Heron contacts only what section 2 of [the design](https://github.com/XrxcGH/Heron/wiki/Design) allows. Anything new needs its own decision first.
- Write American English with the Oxford comma, and no em or en dashes in documents or the interface.
- Copy no code from Thunderbird or another project whose license does not fit Apache 2.0.

## Commit messages

One line, `KEYWORD: Sentence-case summary`, where KEYWORD is ADD, UPDATE, FIX, DOCS, TEST, BUILD, REMOVE, or MERGE. For example: `FIX: Keep the selected message in view after a density change`.

## Sign your work (DCO)

Heron uses the [Developer Certificate of Origin](https://developercertificate.org/) instead of a contributor license agreement. Every commit in a pull request from an outside contributor carries a `Signed-off-by:` line with the author's name and email address. `git commit -s` adds it for you. The address must be your private GitHub address, which ends in `users.noreply.github.com`, which is under **Settings > Emails** on GitHub, because the text check refuses any other address. By signing off, you certify that you wrote the change or have the right to submit it under the Apache License 2.0.
