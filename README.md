# Heron

An open-source desktop email app for people with several accounts from different providers. Windows first.

> **Early development.** Heron can receive and read mail from your accounts. It cannot send, archive, or delete yet, and it has not been tried with real accounts. Without an account, it shows sample mail, so the window and its layout can be tried.

## What it will do

- Work with any standard IMAP and SMTP account, including Gmail, set up from an address and a sign-in.
- Show clear conversations, and sort people apart from newsletters, promotions, and automated updates.
- Search all mail on the computer, offline.
- Keep mail encrypted on the computer, with no Heron server in between and no usage tracking.

[The design](https://github.com/XrxcGH/Heron/wiki/Design) covers the first version, and [the feature plan](https://github.com/XrxcGH/Heron/wiki/Feature-plan) covers what follows.

## Known limits

- A few messages never show in Heron, and it does not say so: messages larger than 64 MB, messages that the mail server always refuses to send, and messages without a date that can be read. They stay on the server.
- While a mail server keeps a message or a folder back without saying why, mail that you deleted or moved elsewhere can still show in Heron. The status bar says so, and it ends by itself once the server gives everything again.
- A picture that shows in the text of a message cannot be saved as a file.

## Closing the window

Heron keeps running after its window closes, so that mail from your accounts can keep arriving. Its icon is in the tray beside the clock, or behind the small arrow there. Click the icon to open the window again. To stop Heron, right-click the icon and choose Quit, or use the File menu.

## Uninstalling

Uninstalling removes the app and stops it from starting with Windows. Your mail, your settings, and your accounts stay on this computer, so that installing Heron again brings them back.

To delete them too, tick "Delete the application data" while you uninstall. That removes the stored mail and settings, and the entries in Windows Credential Manager whose names begin with "Heron: ". It does not delete mail on your mail server.

Installing a newer version keeps all of it, and Start with Windows stays as you set it. If the installer removes the old version first, do not tick the box there, because it deletes the stored mail.

If you choose to uninstall from within the installer, the entries in Credential Manager stay. Uninstall from the Settings app of Windows to delete them.

## Build it

See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

Apache License 2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE).
