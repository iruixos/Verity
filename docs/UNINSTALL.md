# Uninstall and restore

Verity 0.1.4 can remove one verified copy of LinkWatch, Vocum or DiskLens at a time. You can use this without first installing a replacement. For a change of installation method, see [Migration](MIGRATION.md).

## Remove one copy

1. Quit the application, including any tray process and updater. Verity will never terminate it for you.
2. Open **Applications**. If there are duplicates, use **Compare copies** to check the path, edition, owner and launcher. Select the name of the copy you want to remove. If you previously hid that copy, choose **Track all copies** first.
3. Select **Uninstall…**. Verify the app, version, method, exact paths and private backup location. **Cancel** has initial focus. You can still leave without making any changes.
4. Leave **Keep settings and data** checked to reuse your profile on a later installation. When the option is available, clearing it adds the listed files to the backup. Changing this choice updates the size estimate and clears the confirmation.
5. Check **I’ve reviewed these files** and choose **Uninstall**. Wait for the result. Check **History** for the original path, outcome and backup location.

![Uninstall review with settings retained](images/uninstall.png)

Version holds, shared update choices, channel, pause and tracking preferences remain in Verity. If you removed the only tracked copy, use **Compare copies** to review any other locations. You can select a different copy or switch to tracking all of them.

## What can change

| Selected copy | Removal and recovery |
| --- | --- |
| Verity-managed AppImage | Move the verified application into a private backup with its unchanged Verity menu entry, icon and any recognised login entry. Restore the reviewed files in Verity. |
| Standalone AppImage | Move the verified application and any recognised login entry. Restore to the same location. Custom shortcuts that reference it need manual review first. |
| Integrated [Gear Lever AppImage](GEAR-LEVER.md) | Turn off the companion’s login startup first. Verity saves and verifies a copy. Gear Lever removes the original entry, launcher, icon and its own update preferences. It may delete the original file if trash is unavailable. Reintegrate the saved copy in Gear Lever. |
| Native package, Flatpak, source tree, unlinked Gear Lever record or unknown owner | Use the original software manager. Verity leaves the files alone. |
| Verity itself | Unlink coordinated checks and review **Start at login** and **Application menu**. Quit Verity. Remove it through the method used to install it. See [native package instructions](PACKAGING.md#install-or-remove-a-native-package). |

Verity checks the owner, local signed release evidence, file identity, updater state, running processes and shortcuts again before applying changes. A filename or displayed version cannot establish ownership. An edited or shared shortcut, inaccessible entry, link, competing update, new copy or changed file can stop an operation. Review the location shown in the message, rescan and start again. Do not run Verity as root.

## Settings and application data

Archiving profile files is optional. Verity only offers it for an eligible single copy with known, private files. Gear Lever entries, multiple detected copies, portable AppImage profiles and ambiguous or unsafe paths keep their data in place. A copy outside Verity’s discovery locations can also share settings. Keep the profile if in doubt.

| Application | Files eligible for the optional move |
| --- | --- |
| LinkWatch | `settings.json` in the `iruixos-linkwatch` config directory, plus `events.sqlite3` and `activity.sqlite3` in the corresponding state directory. Includes present `-wal`, `-shm` and `-journal` files. The separate preview profile uses `iruixos-linkwatch-beta`. |
| Vocum | `Vocum/Vocum.conf` or `Vocum/VocumBeta.conf` under the config directory, according to the verified build. |
| DiskLens | `iruixos-disklens.conf` under the config directory. |

Defaults are `~/.config` and `~/.local/state`. Verity follows the XDG locations for this user. The exact paths appear before confirmation. Verity never sweeps a directory, removes helper packages, deletes exports, changes system services or resets shared update policies. Only supported LinkWatch and Vocum login entries that exactly match the app-generated template and selected executable can move with it. Other startup entries stay under their original owner’s control.

## Get a copy back

Choose **History → Backups**. On narrow screens use the folder button labelled **Uninstall backups**. Backups are listed independently of History. Clearing History or restarting Verity leaves them available.

![Backups with the original location and restore action](images/backups.png)

- **Managed or standalone** — Choose **Restore…**, check the paths, confirm and choose **Restore**. Verity authenticates the image using a trusted release record, checks every saved file and moves the app back last. It verifies the result with a rescan. It never launches the restored app automatically. The files leave the backup and the entry disappears from the list.
- **Gear Lever** — Choose **Open folder** and use **Gear Lever** to integrate a copy of the saved AppImage again. Keep the backup until you have verified the new entry. Gear Lever’s previous integration preferences may need to be set again.
- **Conflict, missing files or interrupted operation** — Inspect the original folder and **All backups** before taking further action. Keep both copies if uncertain. Restore requires empty destinations, the original parent directories and trusted build evidence. If the evidence is unavailable, check releases again. Newer data or another installation sharing archived settings must be resolved separately. Verity never merges databases.

Backups live under `$XDG_STATE_HOME/org.iruixos.verity/uninstalled/`, normally `~/.local/state/org.iruixos.verity/uninstalled/`. Each removal has a private directory with a receipt and checksum. Its files can include sensitive application history. Keep them private. A local backup still consumes space and shares the disk’s failure risk. For permanent removal, use **Open folder**, verify the exact backup and delete only that backup yourself when you no longer need it.

Direct moves require the same filesystem within your home. Cross-device moves, unsupported filesystems and files larger than 512 MiB can prevent automatic handling. Gear Lever is a separate operation and can leave a backup even when its removal fails. Inspect its current entry before reintegrating anything. The app never turns a failed verification into permission to delete a file.

[Install and update](../README.md) · [Verification and local data](SECURITY.md) · [Compatibility](COMPATIBILITY.md)
