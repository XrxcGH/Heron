# Security

## Reporting a problem

Please report security problems privately, not in a public issue. Open this repository's **Security** tab and choose **Report a vulnerability**. We aim to reply within 7 days.

Never include a real password, sign-in token, or private message in a report.

## What Heron is designed to resist

Heron is in early development and does not handle real mail yet. [The design](https://github.com/XrxcGH/Heron/wiki/Design) sets these goals:

- **Hostile messages.** Email is cleaned, shown without scripts, and kept away from the rest of the app.
- **A copied file or a stolen disk.** Stored mail, its search index, and attachments are encrypted.
- **A watched or altered connection.** Passwords go only over a verified, encrypted connection.
- **A middleman.** There is no Heron server.

Heron does not protect against someone using the unlocked computer, or a harmful program running as the same user.

## Supported versions

Only the latest release gets fixes. There is no release yet.
