# Keeping or changing an installation

Open **Applications**, click the name of an existing companion app and choose **Installation options**. Review the exact file, version, owner and settings locations. Use **Compare copies** if you see more than one. A version in a filename or a desktop shortcut can be stale.

## Keep the current method

This is the default. Verity keeps checking releases for the detected installation. For an eligible standalone AppImage it can review an update in place. For a supported [Gear Lever installation](GEAR-LEVER.md), Gear Lever performs the replacement. Package managers, other installers and unsupported formats retain their own update procedures. Use **Link update settings** separately to [coordinate schedules and release choices](COORDINATION.md).

## Move to a Verity-managed copy

1. Back up the app’s settings and data. Quit the app, including any background tray instance. Resume checks, release version holds and choose **Track all copies** if needed. Select the matching stable or preview channel and **Check now**.
2. Open **Installation options → Install with Verity**. Check the original path, publisher, edition, release, settings and new destination in the review. If the migration would change profiles, editions or move to an older build, Verity stops. Changing versions is a separate operation.
3. Approve the download. Verity verifies the new AppImage and creates a separate launcher and icon under your XDG data directory. The original is still installed. Migration cannot run as part of **Update all**.
4. Close the original before starting the new copy. Use the new copy’s **Launch** action. Check your settings and data. Re-save any login preference that still starts the original. Review shortcuts, panel pins and independent updater settings. A newer app can change the shared data format the first time it runs.
5. Choose **Keep both** or open **Previous installation** from the result. You can return later via the old copy’s details. Removing the old copy requires a second review and explicit confirmation. If you are unsure, leave both installed.

![Installation options for a verified standalone copy in a temporary test home](images/installation-options.png)

## What happens to my settings?

For a verified x86-64 Vocum 1.3.0 pacman or RPM package, the migration review selects the baseline portable AppImage. The older 1.2.4 package maps to v3. Existing AppImages retain their signed edition. Switching from a beta to stable changes profiles and is separate from installation migration.

Verity uses a new installation that reads the **same** profile. It never opens a settings or database file to merge or rewrite it. It does not copy credentials. The locations below use the normal defaults for `XDG_CONFIG_HOME` and `XDG_STATE_HOME`. The review displays the resolved paths.

| Source with an audited profile | Shared data | Original removal |
| --- | --- | --- |
| LinkWatch AppImage | `~/.config/iruixos-linkwatch/settings.json` and `~/.local/state/iruixos-linkwatch/events.sqlite3`. Independent previews use `iruixos-linkwatch-beta`. | Eligible standalone or Gear Lever procedure below |
| Vocum AppImage or verified x86-64 pacman/RPM installation | `~/.config/Vocum/Vocum.conf` or `VocumBeta.conf` | AppImage procedure or original package manager |
| DiskLens AppImage or recognized x86-64 native binary | `~/.config/iruixos-disklens.conf` | AppImage procedure or original installer |

These are candidate profiles. Verity still needs an authenticated, compatible current or newer non-historical target and a supported host. A path-specific LinkWatch preview, a portable `.home` or `.config` folder, an active updater, a file or launcher collision, an unrecognized owner or a sandbox can block migration. Flatpak profiles, arbitrary source trees and custom environments lack a verified transfer route. The same applies if you keep data in a custom location Verity cannot identify. Keep those installations with their original manager. Verity itself has a separate [update and restart](ARCHITECTURE.md#updating-verity) flow for the current AppImage. It cannot migrate itself between owners.

## Review and recover the original

Verity rechecks the identities of both copies, the managed launcher and icon, the relevant update choices, file locks and existing shortcuts. A desktop or login shortcut still referring to the previous copy can block removal. Review it in the owning app or desktop. Verity cannot discover every external script that refers to a file.

- **Standalone AppImage** — Verity retires the selected regular file to a private `.verity-retired` directory beside it and removes execute permission. The backup includes the image digest in its name. No existing backup is overwritten.
- **Eligible Gear Lever installation** — Verity saves a verified private image backup under `$XDG_STATE_HOME/org.iruixos.verity/gear-lever/`. The audited Gear Lever build must confirm one unique, idle, integrated entry and remove its image, launcher and icon. Conflicting files and shared icons block this operation.
- **Unlinked AppImage, native package or manual install** — Review the old file and its owner yourself. Use the original manager where applicable, leave the shared settings in place, then **Rescan**. Verity never runs a system uninstall command.

**History** records each outcome separately. The backup is an image only. If a manager operation is interrupted, inspect both paths before retrying. To restore a retired file, verify its digest against the signed record, ensure its original location is free, then restore the file and owner execute permission. Reintegrate a verified Gear Lever backup through Gear Lever. A backup of the old image cannot restore databases or undo changes made by a newer app.

## Remove a companion without migrating

To remove a supported copy without installing another one, use **Applications → app name → Uninstall…**. The separate [uninstall review](UNINSTALL.md) lists the files, backup size and profile choice. Migration still reuses the existing profile, checks the replacement first and requests separate approval to retire the previous copy.
