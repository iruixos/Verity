![Verity 0.1.2](https://raw.githubusercontent.com/iruixos/Verity/release-0.1.2/docs/readme-header-0.1.2.png)

# Verity 0.1.2

Stable · `release-0.1.2` · Linux x86-64

## Update and restart

Starting with this version, you can install future Verity updates from the tray or application manager. Choose **Review** beside Verity, check the version and destination, then choose **Update and restart**. Verity reopens the manager with your existing settings and history.

- A standalone AppImage keeps its path. For a supported Gear Lever installation, Gear Lever replaces the existing entry.
- **Update all and restart** handles your other apps first. Scheduled checks never install an update or restart Verity.
- Verity verifies the publisher signatures, download and build identity, then tests the new build before closing. A temporary helper waits for the running copy to exit.
- If the new build exits during startup, Verity tries to restore and reopen the previous verified copy. Open **History** to see the result and backup location.

## Installing 0.1.2

**0.1.0 and 0.1.1 need one manual upgrade.** Choose **Quit Verity** first. Verify `Verity-0.1.2-x86_64.AppImage` using the signed checksum inventory. Keep the same path and filename for a standalone image. If you use Gear Lever, replace the existing entry there. Reopen Verity and check **About**.

Native packages continue to use your distribution’s package manager. Unverified copies and unsupported integrations remain available for monitoring.

[Installation and verification](https://github.com/iruixos/Verity/blob/release-0.1.2/README.md#get-started) · [Compatibility](https://github.com/iruixos/Verity/blob/release-0.1.2/docs/COMPATIBILITY.md) · [Gear Lever](https://github.com/iruixos/Verity/blob/release-0.1.2/docs/GEAR-LEVER.md)
