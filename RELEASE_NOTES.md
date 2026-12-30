![Verity 0.1.1](https://raw.githubusercontent.com/iruixos/Verity/release-0.1.1/docs/readme-header-0.1.1.png)

# Verity 0.1.1

Stable · `release-0.1.1` · Linux x86-64

## What’s new

- The tray icon shows an **orange up arrow** for ready updates or a **yellow caution sign** when you need to review something. If both apply, the caution sign takes priority. Hover for the update count.
- **Update all** appears only when there are eligible updates. A magenta-to-orange button opens the application manager. Silver, orange and green cards show installed apps, updates and apps that are up to date.
- **History** starts with compact summaries. Open an entry to see the path, verification results and any error. Opening a failed entry clears its alert and keeps the record.
- **Settings** keeps each release channel visible. Expand an app for check schedules, pauses and installation options. The animated iruixos box follows your desktop’s motion preference automatically.
- Choose **System**, **12-hour** or **24-hour** under **Settings → General → Time format**. System is the default.

## Fixes

- **Show** can restore a running Vocum window from its tray on Btrfs systems where the AppImage supervisor and mount have different process trees. Verity verifies the running copy before requesting focus.
- Settings keeps the selected heading highlighted when the last two sections fit on screen together.

## Upgrading

Quit the running copy of Verity before opening the new one. For the portable edition, verify `Verity-0.1.1-x86_64.AppImage` using the signed checksum inventory. Keep your existing installation method and location. If you use Gear Lever, replace the existing entry there. For a native package, use your package manager. Existing settings and history carry over.

[Installation and verification](https://github.com/iruixos/Verity/blob/release-0.1.1/README.md#get-started) · [Compatibility](https://github.com/iruixos/Verity/blob/release-0.1.1/docs/COMPATIBILITY.md)
