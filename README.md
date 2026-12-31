<h1 align="center">
  <img src="docs/readme-header-0.1.5.png" alt="Verity 0.1.5" width="100%" />
</h1>

<p align="center">
  <strong>Install, update and uninstall iruixos apps from your Linux system tray.</strong>
</p>

<p align="center">
  <a href="https://iruixos.com/"><img src="https://img.shields.io/badge/website-iruixos.com-00a884?style=flat-square" alt="Visit iruixos.com" /></a>
  <a href="https://github.com/iruixos/Verity/releases/latest"><img src="https://img.shields.io/github/v/release/iruixos/Verity?style=flat-square&amp;color=00a884&amp;display_name=release" alt="Latest Verity release" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/iruixos/Verity?style=flat-square&amp;color=f07832" alt="MIT license" /></a>
  <a href="https://github.com/iruixos/Verity/releases"><img src="https://img.shields.io/github/downloads/iruixos/Verity/total?style=flat-square&amp;color=00a884" alt="Total downloads of GitHub release assets" /></a>
</p>

<p align="center">
  <img src="docs/images/panel.png" alt="Verity tray panel in Spectrum showing four up-to-date applications" width="382" />
</p>

Verity checks [LinkWatch](https://github.com/iruixos/LinkWatch), [Vocum](https://github.com/iruixos/Vocum), [DiskLens](https://github.com/iruixos/DiskLens) and itself for new releases. Review a single update, approve several together or install a missing app.

**Stable · 0.1.5 · Linux x86-64**

**New in 0.1.5** — [Link Vocum 1.3.0](docs/COORDINATION.md) to share update checks with Verity. The version chooser now includes the stable portable and v3 editions. Moving from Beta 16? Vocum keeps separate audio profiles, so check your microphone settings when you open stable.

[Get started](#get-started) · [Updating Verity](#updating-verity) · [Release notes](RELEASE_NOTES.md) · [Compatibility](docs/COMPATIBILITY.md) · [Security](docs/SECURITY.md) · [Build and packaging](docs/PACKAGING.md)

## Get started

The primary download is **`Verity-0.1.5-x86_64.AppImage`**. Use the [official releases](https://github.com/iruixos/Verity/releases) and the `release-0.1.5` tag. Choose a permanent folder you own on an executable filesystem. A typical location is `~/Applications`. The image bundles Qt and targets glibc 2.36 or newer. It needs a graphical session, the usual system graphics libraries and a working certificate store.

1. Download the AppImage, `SHA256SUMS` and `SHA256SUMS.sig` into an empty folder.
2. Verify the [publisher signature and the exact file](docs/SECURITY.md#verify-a-release). A checksum alone is insufficient.
3. From that folder, run as your regular desktop user.

```sh
chmod u+x ./Verity-0.1.5-x86_64.AppImage
./Verity-0.1.5-x86_64.AppImage
```

No FUSE support? Run `./Verity-0.1.5-x86_64.AppImage --appimage-extract-and-run`. Temporary storage must permit execution. On immutable systems, keep the image and managed apps in your home directory. Leave system packages with their package manager.

**Optional desktop shortcut** — In Settings, choose **Application menu → Add** and review the paths. Remove the shortcut before moving the image to a different path. Start at login is separate and off by default. Enable it from the copy you want to keep, after moving or integrating the AppImage. If the desktop has no tray, reopen the image or shortcut to reach the running instance.

**Native packages** — The same release includes an Arch package, a DEB and an RPM. Verify the chosen file as above, then use the matching system package manager on a compatible, mutable distribution. See [native installation and removal](docs/PACKAGING.md#install-or-remove-a-native-package). Choose one installation method for Verity. There is no Verity Flatpak in this build.

## Updating Verity

**Coming from 0.1.0 or 0.1.1?** Use **Quit Verity** and update once through your existing installation method. For a standalone AppImage, verify the new download and keep the same path, including the filename, so shortcuts still work. For Gear Lever, replace the existing entry there. Reopen Verity and check **About**. Your settings and history carry over.

Starting with **0.1.2**, an eligible running AppImage can install a newer signed release and reopen the manager.

1. Choose **Check now**, then **Review** beside Verity. Check the version, owner and full destination path. Only the copy you opened can update itself.
2. Choose **Update and restart**. Verity downloads and checks the new build while the current one stays open. If you chose **Update all and restart**, the other applications go first.
3. Verity closes, replaces the standalone image or asks [Gear Lever](docs/GEAR-LEVER.md) to replace its entry, then reopens. **History** shows the result and the location of the saved previous image.

If the new build exits during startup, Verity tries to restore and reopen the verified previous copy. If the manager does not reopen, launch the same path once and check History. Leave any recovery files in place if Verity asks you to review them. [How recovery works](docs/SECURITY.md#updating-the-running-appimage)

No scheduled check installs an update. A package, unverified file or unsupported integration stays with its original manager. The version picker and migration tools are for companion applications.

## Using Verity

- Activate the tray icon to toggle the compact panel. The context menu also opens the panel and the full manager. Some desktops only display the menu. On Plasma Wayland, Verity uses the tray click position. When you launch from Dolphin, Gear Lever or a shortcut, it also looks up the panel's tray area. X11 uses tray geometry where available. Other Wayland sessions may use compositor placement.
- Open the manager for **All** applications, installation details, **History**, **Settings** and **About**. Select a detected copy to inspect its path and owner or launch it. Use the file chooser for AppImages outside the usual folders.
- Choose **Launch** beside a verified app. A running copy has a green dot, a **Running** label in the wide manager and a **Show** button. Show asks for the existing window even if you select a second copy. On desktops that block activation, use the app’s tray icon or the window switcher. Quit the app before changing versions.
- **Install** opens a review. When there are several builds, select a card with a click, Space or Enter. Check the requirements, version and destination. **Change edition** returns to the choices. **Review** opens the update decision for an existing copy. **Update all** appears only when at least one copy is eligible. It opens a review of those copies together. Confirm before downloading. Watch progress or cancel. Companion apps stay closed until you launch them. Restarting Verity requires explicit approval.
- Stable is the default. Choose **Pre-release** per application to include previews. Returning to Stable changes the feed. It does not silently replace a newer preview with an older stable build.
- Verity checks hourly by default. Choose a different interval or manual mode, enable login startup, or turn off notifications. Pauses apply to scheduled checks and reminders. You can still make a deliberate one-time check. Offline results retain their last known time. Downloading an installation or update requires a fresh check. Local uninstall and restore can work offline with the required signed records.
- Open **Settings** to jump to **General**, **Release channels and installations** or **Downloads and verification**. On a narrow screen use the Settings menu. Under **Release channels and installations**, choose a channel directly. Select an app’s name or chevron to reveal its checks, pause controls and installation options. Saving keeps your place.
- Under **Settings → General → Time format**, choose **System** (the default), **12-hour** or **24-hour**. This changes the clock throughout Verity. Dates and time zones stay local.
- In **Settings**, set **Tray window scale** and **Main window scale** independently to 100%, 125%, 150%, 175% or 200%. These apply on top of desktop scaling. The manager opens with room for the Applications list and About where space allows. Long settings, large text and small displays can still require scrolling.
- Under **Settings → General → Appearance**, choose **Spectrum** (the default for new profiles), **System**, **Light** or **Dark**. Spectrum uses the indigo surfaces and gradients of the iruixos Plasma theme on any supported desktop. The tray, windows and notifications use the Spectrum logo until you switch back to another theme. Choose **Blue**, **Purple** (default), **Pink**, **Coral** or **Tangerine** under **Spectrum accent**. The selection applies to Verity alone and survives switching themes.
- Use Tab, Shift+Tab, Space and Enter to navigate. Escape dismisses the panel. F5 checks releases, Ctrl+, opens settings, Ctrl+W closes the window, and Ctrl+Q quits Verity. In About, focus or hover over the animated iruixos box and activate it to visit [iruixos.com](https://iruixos.com). The box stays still when the desktop requests reduced motion.

![Management window with installation status and available actions](docs/images/manager.png)

Screenshots show example installations and releases in a private test profile.

### Tray indicators

![Normal Verity icon, orange update arrow and yellow attention triangle at common tray sizes on dark and light backgrounds](docs/images/tray-icons.png)

| Icon | What to do |
| --- | --- |
| Verity mark | Open the panel to see the last check and individual release status. |
| Orange up arrow | Review the available updates. Use **Update all** to review eligible copies together. |
| Yellow caution sign | Open the panel to check for a separate review, failed action, missing tracked copy or settings warning. The steady triangle takes priority over the arrow. |

Update notifications include the Verity logo, even for a standalone AppImage. Select the notification to open Applications. The desktop controls how long the popup stays visible and whether to keep it in notification history.

The tooltip includes the number of updates and how many are ready. **View history** takes you to the newest unread failure. Expand a History entry with a click, Space or Enter to see the file path, verification result and any error. Opening a failed entry acknowledges its alert and preserves the record. A successful retry on that copy also clears the alert. Other warnings stay visible until handled.

## Uninstall and restore

1. Quit the companion app, including its tray icon. In **Applications**, select its name. If there are several copies, compare their paths and menu entries first.
2. Choose **Uninstall…** and check the exact version, files and backup size. **Keep settings and data** starts checked. Clear it only if you also want the listed profile files moved into the backup. Shared or uncertain profiles stay in place.
3. Confirm the file list, then select **Uninstall**. The result appears in History. To undo a supported move, open **History → Backups → Restore…**. Verity verifies the saved build and refuses to overwrite existing files.

This works with eligible LinkWatch, Vocum and DiskLens AppImages. Gear Lever handles removal and reintegration of its own entries. Verity itself, native packages and Flatpaks must be removed through the original installation method. Backups remain on disk after you clear History. See [file locations, limits and manual recovery](docs/UNINSTALL.md).

![Uninstall backups in History](docs/images/backups.png)

## Choose who manages updates

Verity can replace an identified, compatible, user-owned AppImage in place. For [eligible Gear Lever copies](docs/GEAR-LEVER.md), review the exact path and permission changes. Verity verifies the download and saves a backup, then Gear Lever performs the replacement. Other external managers, package-owned copies, Flatpaks, source trees and uncertain installations stay with their owner. See the reason in the app details. Verity never elevates privileges, starts an admin helper or replaces a file while its application is running.

**Installation options** in a detected app's details lets you keep its current method or [move to a Verity-managed copy](docs/MIGRATION.md). Compatible installations reuse the same settings and data. Back them up before opening a newer version. Check the new copy before you separately review removal of the original. Native packages stay under their package manager’s control.

**Unlinked AppImage** means Gear Lever retained a record without a matching menu entry. Check the path with **Open folder**. You can reopen the file in Gear Lever to restore integration. Verity leaves this original untouched.

**Compare copies** appears when Verity finds multiple installations of the same application. Compare versions, editions, locations, owners and menu entries. Open the folder or Gear Lever to investigate. Choose **Track only this copy** to limit offers and reminders. For Verity itself, select **Track running copy**. These choices leave the files and launchers intact. **Track all copies** reverses the filter. If your chosen location disappears, Verity asks you to choose again. For duplicates outside the migration workflow, select **Uninstall…** on an eligible copy or use its original installer.

Expand the app under **Settings → Release channels and installations** and choose **Link settings** to share checks with LinkWatch 1.1.2, Vocum 1.3.0 (stable or Beta 16) or DiskLens 1.1.1. Review the initial settings. After linking, edits made in either app apply to both. Verity performs the automatic checks, so keep it running. Unlink before removing Verity to restore independent checks. [Read the coordination guide](docs/COORDINATION.md) for schedules, pauses and older versions.

**Pause** one app or all apps for 6 hours, 12 hours, one day, one week, two weeks, one calendar month or until manually resumed. **Keep this version** holds a particular installation until you choose **Resume updates**. Snoozing a reminder and ignoring an offered release are separate local controls.

**Change versions** from a companion app’s installation details. Back up app data, close the app and review the exact release, edition and path. Downgrading can leave newer settings or databases unreadable. A selected version stays on hold. An older build with no updater can be upgraded later from Verity. Only audited versions with current publisher evidence and matching live assets are offered. See [integration coverage](docs/INTEGRATIONS.md).

![Light appearance](docs/images/light.png)

## Run from source

Use Linux, a recent stable Rust toolchain with Cargo, Qt 6.4 or newer with matching private development headers, SVG, DBus and platform plugins, Wayland development tools and protocols, libxcb headers, a C++ compiler, pkg-config and Make. See [build dependencies](docs/PACKAGING.md) for details.

```sh
make build
make test
./target/release/verity --manager
```

The default invocation opens the compact panel. Other options are `--compact`, `--settings`, `--background`, `--version` and `--help`. Login startup uses `--background`. Starting another copy normally activates the first one.

## Privacy and troubleshooting

Checks use public GitHub endpoints. Verity uses no account or telemetry. Local settings, records and downloads follow the [XDG layout](docs/SECURITY.md#local-data). Clearing History does not remove backups or installed software. If a release cannot be verified, keep your existing installation. Check connectivity, the clock, the selected channel, and the compatibility reason before retrying.

If **Start at login** points to another copy, the login shortcut and the running app use different paths. This can happen after integrating a downloaded AppImage in Gear Lever. Use **×** to dismiss the banner for this session. The explanation stays in **Settings → General**. **Review** shows the shortcut, its target and the running AppImage. Choose **Use this copy** to start the current image at sign-in, **Turn off** to remove the reviewed shortcut, or **Cancel** to leave it alone. Edited or unrecognized shortcuts must be managed in your desktop’s startup settings.

If the running file itself was removed or replaced, choose **Quit Verity** and launch the copy you want. Closing the manager can leave the previous process running. A second launch normally activates that process.

When reporting an issue, include Verity's version, distribution, desktop, display server, chosen installation method and the visible error. Remove usernames and private paths. Never attach wallet contents, keys or recovery files.

[Architecture and performance](docs/ARCHITECTURE.md) · [Tests](docs/TESTING.md) · [Changes](CHANGELOG.md) · [MIT license](LICENSE) · [Third-party notices](THIRD_PARTY.md)
