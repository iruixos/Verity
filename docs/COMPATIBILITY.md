# Linux compatibility

**Qualification date 30 December 2026 · Verity 0.1.5 · x86-64**

“Tested” covers the specific scenario shown in the table. “Partial” means only the listed components were exercised. “Untested” means a proposed route only. A successful package extraction does not establish installation, upgrade or removal on the host. No complete distribution and physical desktop combination has received unrestricted end-to-end certification.

## Verity 0.1.5

| Environment or operation | Status | Scope |
| --- | --- | --- |
| Vocum 1.3.0 stable | Tested in isolation | Public feed and verified portable download. Local signed Beta 16 portable and v3 and 1.2.4 v3 upgrades to stable, downgrade holds after restart, explicit version changes, damaged downloads, uninstall and restore. |
| Shared choices | Tested in isolation | Rust and the update modules from Vocum stable and Beta 16, LinkWatch 1.1.2 and DiskLens 1.1.1. Both directions, pauses, stale saves and version holds. |
| Desktop and presentation | Tested in isolation | Qt 6.4.2 and 6.12.1 builds. Temporary profiles, scaled layouts, KWin Wayland, tray activation and recovery from a failed restart. |
| Gear Lever 4.6.2 | Partial | Real Flatpak in separate offline homes. Replacement, rollback and removal with matching identities. Vocum Beta and Vocum have different names, so an in-place switch between them is unavailable. |
| Native Vocum installation | Partial | The migration planner selects portable for verified 1.3.0 x86-64 pacman and RPM packages. Actual native profile migration remains untested. Removal stays with the package manager. |
| Verity 0.1.4 → 0.1.5 | Pending publication for the live path | Offline checks are separate from downloading the final release through GitHub. |
| Full physical desktops, immutable systems and network homes | Untested for 0.1.5 | See the distribution and desktop tables for earlier, narrower tests. |

## Verity 0.1.4

| Scenario | Validation | Scope |
| --- | --- | --- |
| Managed AppImages | Tested in isolation | LinkWatch 1.1.2, Vocum 1.3.0 Beta 16 and DiskLens 1.1.1. Signed local inputs, uninstall, offline restart, restore, profile retention and optional profile archive. |
| Standalone AppImages | Partial | File identity, permissions, ownership, changed contents, locks, collisions and rollback in disposable directories. Custom launchers, portable profiles and other filesystems have additional restrictions. |
| Gear Lever 4.6.2 | Tested in isolation | The audited Flatpak removed all three test companions through its own interface. Verified private backups and ambiguous-copy refusal. Reintegration uses Gear Lever. Other versions remain unqualified. |
| KDE Wayland | Tested in isolation | Virtual KWin outputs, StatusNotifierWatcher and AT-SPI. Checked activation, notifications, steady badges, scaling, uninstall and restore. Desktop icon caches and physical panels can vary. |
| X11 and FUSE | Tested in isolation | Debian 12 Openbox, XEmbed and no tray. Extraction mode and diskless FUSE guest. Rehearsed self-update and failure recovery with disposable identities. |
| Debian 12 and Fedora 44 | Tested in isolation | Local APT and DNF5 transactions, package ownership, verification, unprivileged X11 launch, reinstall and removal in diskless guests. Full distribution desktops remain untested. |
| Arch package on CachyOS | Partial | Local package build, metadata, archive inventory and executable in an isolated test session. Clean physical Arch and derivative installations remain untested. |
| Plasma on a physical system, other desktop shells, immutable hosts, non-local home directories | Untested for 0.1.4 | Use the distribution and desktop tables below as guidance. A missing tray falls back to the manager. System and package-owned files remain with their owners. |
| Public 0.1.3 → 0.1.4 upgrade | Tested in isolation | Standalone and Gear Lever copies found, downloaded and verified the release, reopened the manager with one tray icon and retained the previous image and preferences. |

## Verity 0.1.3

| Scenario | Validation | Scope |
| --- | --- | --- |
| Spectrum and interface scaling | Tested in isolation | The Qt test driver exercised five accents, switching themes, keyboard focus, menus, saved choices and independent window scales. Desktop preference tests used both portal APIs. |
| KDE Plasma Wayland | Tested in isolation | Real Plasma shell on virtual KWin outputs. Checked the notification logo in popups and retained history, activation, tray artwork and a steady caution badge. Plasma may omit history for unregistered applications under its default policy. |
| X11 notifications | Tested in isolation | The bundled Qt 6.4 XEmbed fallback showed the Verity mark and opened Applications on click with no session bus and with a bus lacking a notification service. A desktop without either a tray or a notification service can still use the manager. |
| AppImage restart | Tested in isolation | Temporary standalone copies and the audited Gear Lever Flatpak, offline release fixtures and startup failure recovery. The live 0.1.2 to 0.1.3 update needs the public release. |
| Debian 12 and Fedora 44 packages | Tested in isolation | APT and DNF5 installation, package ownership and file verification, X11 activation, reinstall and removal in diskless guests. These tests do not qualify the full GNOME or KDE desktops on those distributions. |
| Arch package | Partial | Local recipe build, package metadata, file inventory and a Wayland run with the packaged executable on Qt 6.12 on a CachyOS host. A clean Arch installation remains untested. |
| Non-Plasma notification centres, immutable hosts and physical multi-monitor setups | Untested for this revision | Placement, history retention and rendering depend on the host. The manager remains available without a tray. |

## Verity 0.1.2

| Scenario | Validation | Scope |
| --- | --- | --- |
| Standalone restart on KWin Wayland | Tested in isolation | Real Qt, StatusNotifierWatcher, a private desktop bus and disposable signed AppImages in extraction mode. Single, batch, companion-first and early exit recovery. |
| Gear Lever 4.6.2 on Wayland | Tested in isolation | The [audited Flatpak](GEAR-LEVER.md) replaced and restored an integrated test entry through its own CLI. Other revisions remain unqualified. |
| Debian 12 X11 / Openbox | Tested in isolation | Both extraction and a real FUSE mount in a diskless guest, including a new manager process and recovery after an early exit. |
| Public update from 0.1.2 to a later release | Untested | At 0.1.2 qualification, restart trials used disposable identities and a local release feed. 0.1.1 requires one manual upgrade. |
| Native packages, immutable system files and other managers | External updates | Verity never replaces these. An eligible user-owned AppImage on an image-based OS still needs host testing. |
| Other desktops and filesystems | Untested for self-update | A session that terminates the whole application group at exit may interrupt the handoff. Some security policies block executable memory files or process inspection. Use the original method if in-app replacement is unavailable. |

## Earlier coverage

For **0.1.1** the repeated checks cover the CachyOS build, an isolated Debian 12 build root, Qt 6.4 and 6.12, virtual KWin Wayland, X11 with and without a tray, linked settings and the reviewed Gear Lever Flatpak. A top-panel Plasma test at 125% used all three running companion apps. A diskless Debian 12 guest ran Verity through real FUSE mounts as a regular user, both with an X11 tray and without one.

The **Vocum Beta 16** regression was checked two ways. KWin Wayland used a Btrfs subvolume with an extracted supervisor running separately from Verity. A second, diskless X11 test used two real FUSE mounts and a fresh Btrfs subvolume. That test used Debian 12 tools with glibc 2.41 from Debian 13 because the portable Vocum build requires glibc 2.39 or later. Both tests restored the original hidden Vocum window. The mixed guest is a focused activation test. It does not establish Vocum compatibility with stock Debian 12 or validate microphone filtering.

The tables below also retain **0.1.0** evidence. In particular, full desktop shells other than KDE, guest package transactions and additional distribution roots are earlier trials. Treat those as historical coverage until repeated with the new build. No row implies testing every desktop, architecture or package on a distribution.

## Distributions

| Environment | Validation | Scope and preferred route |
| --- | --- | --- |
| CachyOS, Qt 6.12.1 | Tested development host and isolated desktop scenarios | Native builds and Rust tests. Virtual KWin and Plasma sessions, native and portable UI, authenticated downloads into disposable profiles. No host installation. |
| Debian 12 amd64, Qt 6.4.2 | Tested baseline build and runtime scenarios | Portable and native builds, X11 tray and fallback, nested Wayland, FUSE guest and extract-and-run. In a diskless Debian guest, APT installed and reinstalled the DEB. X11 with and without a tray, package ownership, desktop validation and purge passed. |
| Arch Linux x86-64 | Partial | Isolated package database, pacman owner and real Vocum version, Qt build and X11. Check local package policy before installation. |
| Ubuntu 24.04 amd64 | Partial | Debian-format payload and Qt/X11 in a clean distribution root. Package manager transactions and Ubuntu desktop integration remain untested. |
| Fedora 44 x86-64 | Partial | Fedora 44 userspace in a diskless guest with a Debian kernel. DNF5 install, RPM verification and ownership, X11 launch and reactivation, reinstall and removal. Separately detected a user Flatpak of Vocum. No Fedora Workstation session. |
| EndeavourOS, Manjaro | Untested | Prefer AppImage. Arch recipe or package only where versions and package policy permit. |
| Kubuntu | Untested | AppImage or compatible DEB. Neither Ubuntu library tests nor isolated Plasma tests cover the combined system. |
| Linux Mint, Pop!_OS | Untested | AppImage on compatible releases or a DEB where dependencies resolve. COSMIC requires a desktop trial. |
| openSUSE Leap / Tumbleweed | Untested | AppImage where glibc and graphics meet the baseline. RPM dependency names and installation need local validation. |
| Bazzite | Untested | User-owned AppImage. Distribution and OSTree detection have fixture coverage only. Check executable home mounts and FUSE or extraction. |
| Fedora Kinoite, Silverblue | Untested | Use the AppImage outside a sandbox. No layering, host escape or system tree writes. |
| Other glibc Linux | Untested | Check CPU, glibc, graphics, desktop platform, filesystem, session bus and trust store. Build from source if appropriate. |
| musl-only, glibc older than 2.36, non-x86-64 | Outside portable qualification | No compatible Verity AppImage established. The application installation catalog currently allows Linux x86-64 only. |

## Desktop and display server

| Session | Validation | Observed behaviour |
| --- | --- | --- |
| KDE Plasma 6.8.4 / KWin Wayland | Tested isolated scenarios | Actual StatusNotifierWatcher and Plasma panel, all four panel edges, activation and dismissal, menu, manager, notifications, simulated new release, explicit quit. Two virtual KWin outputs with fractional scaling. Raised the same running LinkWatch, Vocum and DiskLens processes. |
| X11 Openbox + trayer | Tested isolated scenarios | XEmbed at four edges, repeated toggle, Escape, manager, single-instance commands and trayless launch. Also tested a mounted AppImage inside a diskless guest. |
| GNOME Shell 43, Mutter and Weston 10 Wayland | Partial | Isolated launcher, compact panel, dismissal, manager, About, settings and quit. Use the launcher if the shell has no tray host. No specific extension required or certified. |
| Xfce and MATE X11 | Partial | Real panel applets in isolated sessions. Reopen from the launcher if a notification area is unavailable. |
| Cinnamon X11 | Partial | XEmbed activation, repeat activation, dismissal, context menu and manager, plus launcher path. |
| KDE X11, GNOME X11, Cinnamon Wayland, Xfce Wayland, COSMIC | Untested | Native host when supported. Reopen from the menu, the AppImage or `verity --compact`. |
| Other desktops | Untested | Requires a working Qt platform plugin. Full functionality remains reachable through the manager when no tray is present. |

## Practical limits

- Plasma Wayland supplied usable tray coordinates and layer-shell support in the virtual tests. On a 1366 × 840 display with a 46-pixel Plasma panel on each edge in turn, the five-row popover opened five logical pixels from each panel. Direct and forwarded launches on a 3440 × 1440 virtual Plasma display used tray widget geometry on all four edges. A real click supplies a more precise icon location. Other hosts can supply approximate coordinates or none. Without compatible layer-shell support the compositor places the window. On X11 Verity uses available tray geometry. Host support for hover, middle click, messages and badges varies.
- A virtual Plasma session exercised the Remember Window Positions extension with a 598 × 363 or 1272 × 949 saved size and a 675 × 509 Settings restoration at 125% Verity scaling. Advisory size hints cannot override all tiling or forced window rules. Small screens and high zoom can still require scrolling.
- Closing the window can leave monitoring active. Explicitly quit from the panel or manager. A missing tray is announced in the UI. Reopen the launcher or use `--manager` or `--settings`. Desktop notifications require a working session service.
- Distribution detection reads os-release and OSTree/variant markers. All automatic writes target user space on every distribution. A package manager database, external app manager, sandbox, unsafe ownership, read-only or no-exec mount, missing atomic operations or an incompatible edition can prevent an install. No sudo or system package fallback.
- [Gear Lever](GEAR-LEVER.md) has separate qualification. The audited Flatpak manager can replace eligible AppImages in its own folder. This does not authorize changing a Flatpak application or installing a manager.
- **Show** depends on process visibility, desktop focus policy and an activation mechanism. X11 repeat activation was exercised with Openbox and LinkWatch. On Wayland outside KDE, LinkWatch and Vocum can use app-specific activation where supported. Use the switcher or the app’s tray icon if the desktop blocks focus. A detached or unrecognized process may be invisible to Verity.
- [Profile migration](MIGRATION.md) and previous-copy removal were exercised for standalone LinkWatch and for all three audited Gear Lever fixtures. The routes from native Vocum and DiskLens are covered by profile selection tests only. Native removal stays with the original owner.
- Companion apps have their **own** CPU, library, kernel and hardware requirements. A working Verity AppImage does not imply that a given Vocum, DiskLens or LinkWatch edition can run. See the [adapter audit](INTEGRATIONS.md).
- Remaining qualification includes physical panels and mixed-DPI displays, real sleep/resume and login cycles, a screen-reader user trial, long idle power measurements, native package trials on full workstations, a clean immutable desktop and hardware-specific companion functions. See [test details](TESTING.md).
