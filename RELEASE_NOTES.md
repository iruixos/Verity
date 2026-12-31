![Verity 0.1.4](https://raw.githubusercontent.com/iruixos/Verity/release-0.1.4/docs/readme-header-0.1.4.png)

# Verity 0.1.4

Stable · `release-0.1.4` · Linux x86-64

## Uninstall an app and keep a way back

Open **Applications**, select the copy of LinkWatch, Vocum or DiskLens you want to remove and choose **Uninstall…**. Quit the app first, including its tray process. Review the version, installation method, file paths and backup size before confirming.

- **Keep settings and data** starts checked. When Verity can identify a private profile for a single installation, you can move the listed settings and data into the backup too. Shared and uncertain profiles stay in place.
- **History → Backups** lists uninstall backups, even after you clear History. Choose **Restore…** to return an eligible AppImage and its files to their original locations. Verity checks the signed build again and refuses to overwrite anything.
- **Gear Lever** removes eligible integrations through its own tools after Verity saves a verified copy. Use Gear Lever to integrate the saved image again. Packages, Flatpaks, unverified copies and Verity itself stay with their original installer.

Backups are private, local files. They still use disk space. [See exactly what moves and how to recover it](https://github.com/iruixos/Verity/blob/release-0.1.4/docs/UNINSTALL.md).

![Reviewing a LinkWatch uninstall with settings kept](https://raw.githubusercontent.com/iruixos/Verity/release-0.1.4/docs/images/uninstall.png)

## Button presses during refresh

An inventory refresh could interrupt a click while you were opening History or another page. Verity now lets the button press finish before it refreshes the view, including activation through assistive technology.

## Spectrum by default

New profiles start with the iruixos **Spectrum** palette and **Purple** accent. Upgrading keeps your saved theme and accent. Spectrum now colours Verity’s logo in the panel, manager, window icons, tray and notifications. Selecting System, Light or Dark restores the original magenta-to-orange mark. Choose a theme under **Settings → General → Appearance**.

## Installing or updating

- **0.1.2 or 0.1.3 AppImage** — Choose **Check now**, then **Review** beside Verity. On eligible installations confirm **Update and restart**.
- **0.1.0 or 0.1.1, or another installation method** — Quit Verity and update through the current installer. Replace an integrated AppImage in Gear Lever. Use your distribution’s package manager for native packages.
- **First installation** — Download `Verity-0.1.4-x86_64.AppImage`, `SHA256SUMS` and `SHA256SUMS.sig`. Verify the signature and checksum before running the AppImage.

[Installation](https://github.com/iruixos/Verity/blob/release-0.1.4/README.md#get-started) · [Verification](https://github.com/iruixos/Verity/blob/release-0.1.4/docs/SECURITY.md#verify-a-release) · [Compatibility](https://github.com/iruixos/Verity/blob/release-0.1.4/docs/COMPATIBILITY.md) · [Gear Lever](https://github.com/iruixos/Verity/blob/release-0.1.4/docs/GEAR-LEVER.md)
