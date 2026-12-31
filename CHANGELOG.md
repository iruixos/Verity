# Verity 0.1.5

30 December 2026 · Linux x86-64

- Link Verity with Vocum 1.3.0 stable to share the release channel, check schedule and pauses. Links with Beta 16 still work.
- Recognise all three signed Vocum 1.3.0 AppImages offline. The system-libraries edition continues to use Vocum’s own updater.
- Choose the matching portable or v3 edition of Vocum 1.3.0 when switching versions. A manual selection stays on hold until you resume updates.
- Offer the portable edition when migrating a verified x86-64 Vocum 1.3.0 pacman or RPM installation. The original package stays with its package manager.
- Recognise the signed Verity 0.1.4 AppImage offline.

# Verity 0.1.4

30 December 2026 · Linux x86-64

- Uninstall an eligible LinkWatch, Vocum or DiskLens AppImage from its details. Review the exact files and backup size. Keep settings by default or include the listed private profile in the backup.
- Restore verified files from **History → Backups** without overwriting newer files. Clearing History leaves backups available. Gear Lever controls removal and reintegration of its own entries.
- New profiles start in Spectrum with Purple trim. Existing theme and accent choices carry over. Verity’s own tray, window and notification artwork follows the selected appearance.
- Keep mouse and assistive technology button presses active when the application list refreshes.
- Recognise the signed Verity 0.1.3 AppImage offline.

# Verity 0.1.3

29 December 2026 · Linux x86-64

- Choose **Spectrum** in **Settings → General → Appearance** for the colours of the iruixos Plasma theme. Choose Blue, Purple, Pink, Coral or Tangerine as the accent. Your existing appearance stays selected until you change it.
- The yellow tray triangle stays still while a review or failure needs attention. The tooltip, review actions and orange update arrow keep their existing meanings.
- Update notifications carry the original Verity logo. Standalone AppImages can show the logo in KDE Plasma without an installed theme icon.
- Verity recognises the signed 0.1.2 AppImage offline. When Spectrum is selected, a previous copy can still read your update preferences using Dark.

# Verity 0.1.2

29 December 2026 · Linux x86-64

- Choose **Update and restart** on a verified standalone or supported Gear Lever AppImage. Only the running copy can update itself. Native packages stay with their package managers.
- **Update all and restart** processes companion apps first. Verity rechecks the signed release, installation, settings and available space, then tests startup before closing.
- After the old process exits, a temporary helper saves a verified backup and reopens the application manager. A successful result requires confirmation from the new desktop process. History records the version change and backup path.
- If the new version exits during startup, Verity attempts to restore and reopen the previous build once. An interrupted transaction is checked again on manual launch. A failed startup blocks automatic retry of those bytes.
- Earlier versions require a one-time manual upgrade to 0.1.2.

# Verity 0.1.1

29 December 2026 · Linux x86-64

- **Show** can bring back a hidden Vocum window when the AppImage supervisor and the mounted runtime are separate processes on Btrfs. The fix checks the file behind the lock and the application process before requesting focus.
- A tray up arrow indicates ready updates. A yellow caution sign takes priority for items that need attention, including failed installations and updates that need separate review. Open a failed entry in History to acknowledge it.
- **Update all** appears only when Verity can offer at least one update. The compact panel highlights **Open application manager** with Verity’s magenta-to-orange gradient.
- Silver, orange and green cards distinguish installed apps, updates and current apps. Each card keeps its label, icon and count.
- Expand individual History rows for verification, file paths and messages. Expand an app in Settings for its checks and installation options. Release channels remain available while collapsed.
- Choose **System**, **12-hour** or **24-hour** under **Settings → General → Time format**. The default follows the desktop locale.
- Verity follows desktop motion preferences automatically. The separate Reduce motion switch has been removed.

# Verity 0.1.0

Initial Linux release for x86-64.

- Open the quick panel from the tray or application launcher. Review all installations in the manager.
- Follow LinkWatch, Vocum, DiskLens and Verity on GitHub. Choose Stable or opt into pre-releases for each app.
- Review new installations and individual or batch updates for compatible AppImages. Verity checks the publisher signature, download size, SHA-256 and embedded identity.
- Hand eligible updates and version changes to the audited Gear Lever build. Leave native packages with their manager. Verity tracks its own releases without replacing itself.
- Detect running applications, request their existing window on repeat launch and restore Launch when they exit.
- Keep an external installation or move to a compatible Verity copy using the existing profile. Review the original’s removal as a separate action.
- Distinguish an unlinked Gear Lever record, a moved image, another login target and an unpublished feed.
- Review a moved AppImage’s login shortcut, switch it to the running copy or turn startup off. Dismiss a login notice for the current session.
- Select an edition directly from its card. Review windows fit the selected content and Quit stays compact. Tray hints stay inside the panel.
- Compare duplicates of all four apps. Track one location or restore all copies without removing files.
- Place the compact panel near the tray on supported Wayland and X11 desktops. Set each window's scale independently from 100% to 200%.
- Locate the Plasma tray on direct launch. Jump to Settings sections, find each app by its icon and keep keyboard focus and scroll position after saving.
- See cached results offline, snooze reminders, view local history and opt into startup at login.
- Link per-app update settings, share schedules and pause checks for one app or the whole suite. Choose a timed pause or resume manually.
- Review exact versions, including selected releases before built-in updaters. Keep a copy on hold even after downgrading.
- Add or remove a verified AppImage shortcut from Settings. Reopen the panel from the launcher when a desktop has no tray.
- Choose a light, dark or system appearance. The animated iruixos box in About links to the website and respects reduced motion.
