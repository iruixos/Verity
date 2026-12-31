# Updating AppImages managed by Gear Lever

Verity can hand a verified replacement to [Gear Lever](https://flathub.org/apps/it.mijorus.gearlever). Gear Lever owns the installed path, launcher and icon. Installing a new app from Verity creates a separate Verity-managed AppImage only when the normal new-install checks allow it. Verity never installs Gear Lever or changes the update source on your behalf.

## Review an existing copy

1. In **Applications**, check the version, edition and owner. If **Compare copies** is available, match the path and menu entry to the one you actually use. A launcher's version field can be stale.
2. Close the companion app. For a Verity update, leave Verity open until it finishes the review and verification. Finish any pending operation in Gear Lever. Make a separate backup of settings and data before downgrading.
3. Use **Review** for an update, or open the copy's details to select another compatible signed version. Review the destination and the manager's effect on the launcher and permissions. Confirm only if the path is correct. Gear Lever regenerates desktop integration and sets the new image to `0755`.
4. Check **History** for the result and previous image location. A version you explicitly selected stays on hold in Verity until resumed. Gear Lever and older built-in updaters do not implement the shared preferences protocol. Review any independent update schedules there.

If Verity cannot safely select the same entry, use **Open Gear Lever** and inspect it there. Renamed launchers, custom command arguments, missing entries, multiple matches, conflicting owners, a running app, other manager builds or an inaccessible path can prevent a handoff. **Track only this copy** filters Verity’s offers. It never turns an ambiguous launcher into a trusted one.

## Updating Verity

Versions before 0.1.2 need one manual replacement in Gear Lever. For subsequent updates, open the integrated entry, then select **Review → Update and restart** in Verity. Check the exact path and launcher. The helper waits for Verity to exit, passes the verified image to Gear Lever and checks the resulting file, launcher and owner before restarting. A startup rollback uses the same manager. Verity never swaps the managed file directly.

A one-off **Launch** from Gear Lever is different from integrating an AppImage. The presence of a Gear Lever record alone cannot authorize an update. If the new version fails and Verity cannot verify the entry, inspect the path and the backup under `~/.local/state/org.iruixos.verity/gear-lever/`. Use Gear Lever for any manual restoration.

## Missing entries and changing method

If the manager still has a record but the launcher is missing or points somewhere else, Verity shows **Unlinked AppImage**. Use **Open folder** to inspect the actual file. A filename containing “beta” cannot identify the release. To restore the link, open the verified file with Gear Lever and review its menu integration. Check startup shortcuts separately. A stale record never gives Verity permission to replace or remove the image.

[Installation options](MIGRATION.md) also offers a separate managed installation for compatible profiles. A later removal review requires the audited manager, a uniquely identified launcher, an exclusive icon and an idle, unambiguous image. In particular, another same-size file or symlink in the folder can block automatic selection. Verity stores a verified backup before requesting removal through Gear Lever, validates its prompt and checks the resulting inventory. There is no direct deletion fallback.

## Audited boundary

The tested manager is the x86-64 stable Flatpak `it.mijorus.gearlever` 4.6.2 at commit `76f4b07aefffc823b3605f9ce11fb9bb9b8beb36e6082ad390408bc7ec778835`. The adapter checks the default user or system installation and invokes that exact ref without network access. A different version requires a fresh audit of the installed CLI and provider. Tests exercised the system installation with an isolated user profile. No host package transactions are involved.

| Existing image | Verified manager exercise |
| --- | --- |
| LinkWatch system Qt | 1.1.1 to 1.1.2 and back |
| DiskLens | 1.1.0 revision 2 to 1.1.1 and back |
| Vocum Beta | 1.3.0 Beta 15 to Beta 16 and back |
| Verity | Update, restart and rollback with disposable signed builds, the real manager and a private profile |

All three companion trials also exercised migration into a new managed location followed by a separately reviewed Gear Lever removal, retaining a verified image backup and the new copy.

The normal version, hardware, edition, asset and [signature rules](SECURITY.md) still apply. The manager requires the same application identity. For example, Vocum Beta and stable Vocum have different names. Pre-updater files authorized by separate historical lists are excluded from this route. Flatpak packages of the companion apps remain externally managed.

## Implementation and recovery

The [AxiOM installer](https://github.com/darkharasho/axiom/blob/e537a756d728d93425a0233ce8645219bfea09d2/electron/installer.ts#L127-L153) provided a useful comparison for launcher handling. The Verity adapter preserves the manager's authority over integrated files. The audit used the deployed `Cli.py` and `AppImageProvider.py`, including a conflict with an existing entry. In this build `--yes --replace` can skip establishing the previous entry and produce an additional installation. Verity therefore checks the actual integration prompts.

- [Discovery and CLI](../crates/core/src/linux/gear.rs) require a known file in the configured folder, one matching original launcher, safe icon destinations, a matching name, desktop ID and path in `--list-installed --json` and an explicit idle state. A config record alone is insufficient.
- [Transfer](../crates/core/src/install/handoff.rs) stages a private verified download and a content-checked backup under `$XDG_STATE_HOME/org.iruixos.verity/gear-lever/`, normally `~/.local/state/org.iruixos.verity/gear-lever/`. Both use `0600`. The helper checks for changes before answering each expected prompt and rechecks the target hash before authorizing replacement.
- Gear Lever performs the actual integration. Verity checks the reported destination, inventory, ownership, permissions and new digest. Unknown output, timeouts, inconsistent inventory or changed files fail the operation. No fallback writes to a managed path.
- This external operation is not atomic. If it was interrupted or its result is uncertain, inspect the file and launcher in Gear Lever and rescan before retrying. Keep the previous image and use the original manager to restore it if necessary. The backup does not include preferences, the old launcher or databases.

The [offline integration test](../tests/gear.py) uses a temporary home, private D-Bus, a network namespace and read-only runtime mounts. It requires the audited Flatpak to be present. See [test fixtures](TESTING.md).

## Uninstall a companion

You can review **Uninstall…** on a supported LinkWatch, Vocum or DiskLens integration without migrating it first. Close the app and turn off its login startup. Verity checks ownership and the unambiguous Gear Lever inventory again, saves a private verified AppImage and asks Gear Lever to remove its entry. If the manager cannot disambiguate two candidates, resolve the duplicate in Gear Lever. Settings and application data stay in place. Gear Lever can remove its own update preferences and may delete the original file if trash is unavailable.

Find the saved copy under **History → Backups**. Inspect the current entry first if the operation stopped partway. Use **Open folder** and Gear Lever to integrate a copy again. Verity never writes a Gear Lever registration from the backup. [Removal and recovery guide](UNINSTALL.md)
