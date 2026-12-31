# Verity architecture

## Decision on 29 December 2026

Use Rust for policy, GitHub, scheduling, detection, state and filesystem changes. Use CXX-Qt 0.10 with Qt 6 Widgets, Qt DBus and the Wayland client library for presentation. Both candidates built with Rust 1.101, CXX-Qt and Qt 6.12.1 on CachyOS x86-64. The more portable widget shell won the prototype. The installed applications already use Qt Widgets in C++ (DiskLens and Vocum) and PySide6 (LinkWatch).

Three fresh process launches per build alternated on one isolated virtual KWin 6.8.4 Wayland output with software rendering. KDE's actual StatusNotifierWatcher registered the items. A small D-Bus host exercised Activate, repeated activation, the exported native menu, opening the manager during a simulated 420 ms Rust check, the updated tooltip and explicit quit. No network or actual updates. The observer sampled the watcher every 5 ms. Reopen measures the D-Bus round trip, not time to visible pixels. Numbers describe stubs with a warm filesystem cache.

| Measurement | Qt Widgets | Qt Quick / QML |
| --- | --- | --- |
| Start to tray registration | 25.86–26.10 ms | 25.90–25.99 ms |
| Warm activation | 0.15–0.17 ms | 0.14–0.20 ms |
| Hidden RSS / PSS in KiB | 52,744–52,860 / 8,638–8,660 | 52,704–52,964 / 8,629–8,697 |
| Compact RSS / PSS in KiB | 65,400–65,532 / 13,985–13,991 | 75,616–76,132 / 16,869–17,019 |
| Manager PSS in KiB | 18,418–19,127 | 20,983–21,091 |
| During check PSS in KiB | 18,416–19,125 | 20,982–21,089 |
| Stripped bytes / ldd lines | 382,776 / 45 | 383,320 / 78 |

No measurable process CPU ticks over 1.05 seconds hidden per trial. Main-thread context switches varied from 0 to 4. These are short samples, not system wakeup measurements. The software Quick backend is a test setting. The widget build avoids packaging a QML import tree, a second rendering stack and Python. Native keyboard, accessibility and dialog support can coexist with custom brand styling. CXX-Qt generates the CXX bridge and drives native compilation. The shell has no policy or HTTP client.

[Slint 1.19.1](https://slint.dev/get-started) with [ksni 0.4](https://docs.rs/ksni/latest/ksni/trait.Tray.html) is a plausible Wayland and X11 alternative. Its licensing options, accessibility and the extra event loop/host integration including XEmbed need separate work. This comparison is qualitative. Stock Tauri adds a browser runtime and its [Linux tray events](https://v2.tauri.app/learn/system-tray/) are a poor fit. [QSystemTrayIcon](https://doc.qt.io/qt-6/qsystemtrayicon.html) covers StatusNotifierItem and XEmbed. [CXX-Qt](https://kdab.github.io/cxx-qt/book/) keeps the UI boundary small.

## Tray placement and activation

On X11, QSystemTrayIcon supplies tray geometry. The compact panel follows the hosting screen and repositions when the content or work area changes. Ordinary Wayland top levels are compositor-positioned. A tray icon belongs to the host, so it cannot serve as a Qt popup parent. For Wayland hosts with suitable placement support, Verity uses two small adapters.

- [Notifier](../crates/desktop/ui/notifier.cpp) exports StatusNotifierItem and a D-Bus menu backed by the same native actions. The public Qt tray activation signal omits the host's click coordinates. This adapter retains them, handles watcher changes and filters requests for hidden or disabled items. No installation can be approved by the tray protocol.
- [DesktopWindows](../crates/desktop/ui/anchor.cpp) uses a Wayland layer surface for the compact panel on compatible compositors. It requests on-demand keyboard interaction, reserves no additional workspace and uses the output and edge nearest the activation. On Plasma the button centre estimates the panel thickness. Floating, hidden or unusually shaped panels can change that estimate. Activation tokens and the xdg toplevel icon protocol improve focus and branding where available. The manager remains a normal desktop window. Qt platform resources are obtained through a small version-dependent header boundary, so build against headers matching Qt.

A launch from a file manager or Gear Lever, a forwarded invocation and a menu action can all lack the coordinates supplied by [StatusNotifierItem.Activate](https://specifications.freedesktop.org/status-notifier-item/0.1/status-notifier-item.html). With a compatible Plasma session the shell then asks for [Plasma tray widget geometry](https://develop.kde.org/docs/plasma/scripting/api/) using a single constant, read-only query. No user data goes into the script. The request is asynchronous, does not start Plasma and expires after 250 ms. Only bounded replies matching an attached screen can place the surface. Verity uses the tray group's centre in this case. A newer request takes precedence. X11 can use the pointer near an edge at the time of an actual tray click.

Where placement or host support is absent, the Qt tray, compositor placement and single-instance launcher paths preserve access. The menu includes a compact-panel action for hosts that suppress primary activation. Verity never forces XWayland or polls the pointer.

## Production design

Normal operation uses one desktop process. A reviewed self-update briefly starts a separate Rust helper. The per-user Qt local socket accepts only activation modes. A subsequent launch presents the requested surface in the existing instance. A compact top-level and a separate manager share the same Rust controller. Windows are created when needed. A missing tray does not make the app unreachable. Startup in the background can be opted into separately from opening a normal window.

```text
Qt tray, compact panel, manager, dialogs
         ↓ typed choices                  ↑ snapshots, progress and results
CXX-Qt bridge  → bounded command queue    ← event queue + socket wakeup
         ↓
Rust monitor thread
    ├── catalog, release parsing, GitHub transport, signed evidence
    ├── Linux discovery, ownership, host requirements, launch
    ├── controller, schedule, shared preferences, XDG persistence
    └── plan, approval, download, verification, filesystem transaction
```

- [Desktop](../crates/desktop/src/main.rs) uses CXX-Qt's build integration and a small CXX bridge. A bounded 32-entry command channel and 64-entry event channel apply backpressure. A nonblocking Unix socket pair wakes Qt through QSocketNotifier. Cancellation and shutdown flags are independent of the queue. Production builds omit the Qt Test driver.
- [Native shell](../crates/desktop/ui/shell.cpp) owns the Qt event loop, activation, tray icon, menu, accessible actions, D-Bus notifications and login1 resume signal. A settings watcher observes the local API. The [Settings portal](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Settings.html) supplies live desktop appearance and reduced-motion hints, with a fallback for older desktops. Explicit user themes take precedence. The box in About animates on interaction only.
- [Controller](../crates/core/src/controller.rs) serializes scans, checks, version choice and filesystem operations on the monitor thread. It waits for work or the next deadline. Manual mode, pauses, app-specific linked schedules, deduplication and a short throttle limit repeated requests. A batch takes a policy snapshot per reviewed item, then revalidates each independently. One failed item cannot authorize a different one.
- [GitHub](../crates/core/src/github.rs) uses ureq and rustls against public GitHub endpoints, without a token or configured proxy. Stable uses `/releases/latest`. Preview mode reads at most three pages of 100 releases, with a 3 MiB cap per page. Drafts are excluded. The client sends conditional requests, reuses valid cached data on HTTP 304, respects rate-limit resets and reports stale or unavailable data. Scheduled transient failures have up to three retries starting at one minute with exponential backoff and jitter. The approval path makes a fresh request.
- [Linux adapters](../crates/core/src/linux) identify real host capabilities and ownership. The distribution name is informational. The package database decides ownership. Native query commands are read-only. New installations always use explicit per-user destinations. Host subprocesses do not inherit Verity's portable library search path.
- [Installations](../crates/core/src/install) are driven by regenerated, typed plans. Downloads use trusted release metadata, bounded I/O, explicit cancellation and independent verification. Verity uses a journal, no-clobber file creation and atomic exchange for direct changes. [Gear Lever](GEAR-LEVER.md) retains responsibility for its own writes. [Security](SECURITY.md) describes failure recovery. [Coordination](COORDINATION.md) covers cooperating updaters. The GUI cannot choose executable commands, trust roots or arbitrary asset URLs.

## Companion removal and recovery

[Uninstall](../crates/core/src/install/uninstall) is a local transaction independent of migration, version selection and downloading. On the worker thread, a fresh discovery builds a review for one application path. The UI receives the list, backup path, available profile choice and a single-use token. A typed review distinguishes removal after migration, uninstall and restore. Cancelling or using the wrong token cannot start a transaction.

Under the install lock the worker checks the installation, desktop entries, app activity, publisher evidence, updater state and shared preferences again. File identity includes the device, inode, mode, size and change time. A private record identifies each reviewed file by role and original path. Direct moves use the same filesystem, kernel no-replace semantics and file locks. On a failed step the worker attempts reversal in reverse order and reports any conflicts. Interrupted or partial backups require inspection. For eligible Gear Lever entries a verified copy precedes the owner's own removal operation.

Recovery scans receipts on demand. History has its own retention limit and clearing it leaves recovery files alone. The restore plan independently resolves each role's target, verifies the signed image, rejects occupied paths and checks the profile for conflicts. It moves the application last, checks the restored files and verifies rediscovery. See [the user guide](UNINSTALL.md) and [trust boundaries](SECURITY.md#uninstall-backups).

## Updating Verity

[AxiOM’s desktop updater](https://github.com/darkharasho/axiom/blob/e537a756d728d93425a0233ce8645219bfea09d2/electron/ipc-handlers.ts#L989-L1038) illustrates the user flow of closing and reopening the application. Verity uses its own signed release format, Linux ownership checks and Qt event loop. The [restart module](../crates/core/src/install/restart) is separate from direct companion installation, migration and version switching.

1. **Review.** The controller builds a plan for exactly the currently running, authenticated outer AppImage. The review token is single-use and must include explicit consent to restart. A batch places this plan last. A cancellation or an earlier error under the default stop-on-error policy skips it.
2. **Stage.** The worker refreshes the selected release and verifies the manifest, inventory, sidecar, GitHub digests, image and embedded identity. It calls the verified image with `--version` through an open descriptor, preserving the [AppImage launch mode](https://docs.appimage.org/packaging-guide/environment-variables.html). The manager remains available until preparation succeeds.
3. **Transfer.** The desktop authenticates the packaged helper against a SHA-256 value inside the signed outer image, copies it to a sealed memory file and starts it outside the old mount. A private socket pair carries a bounded review record. The helper checks its parent, inherits the transaction lock, rebuilds the plan from local evidence and acknowledges readiness. Only a clean Qt exit releases the final approval. Linux process descriptors and file locks guard the handoff. No recurring helper, public update socket or general command executor is installed.
4. **Replace.** After the old process and runtime exit, the helper repeats the identity, policy, channel, launcher and ownership checks. A standalone update exchanges files atomically in one directory. The manager adapter delegates integrated images to Gear Lever. The helper verifies the installed bytes and the manager’s result before starting the same path with `--manager`.
5. **Confirm.** The successor reaches the GUI event loop, inspects the installed file against signed receipts and loads the user’s settings and history. A random, single-use abstract Unix socket connects it to the helper. The helper validates the peer’s user, executable, process ancestry, version and digest, records the result, unlocks and exits. The new window displays the result. If the trial exits early, the helper can restore the authenticated prior image through the same method and reopen it once.

A successful version probe alone cannot confirm GUI startup. An ambiguous change, a slow process still using the image, or lost manager evidence stops rollback. A later manual launch can [reconcile an interruption](SECURITY.md#updating-the-running-appimage) without replaying approval. A desktop that terminates an entire launch group with its initial process can interrupt the helper. The portable edition requires a Linux host permitting the process, executable memory file, locking and filesystem operations above.

## Tray state and history

The panel, manager and context menu use the controller’s eligible count for **Update all**. A pending release may still need an external manager, a closed app or a separate review. Such releases remain visible in the list.

| Tray appearance | Condition in priority order |
| --- | --- |
| Yellow caution sign | Separate review, an unread failure, a visible login or recovery warning, shared settings error, missing tracked copy or unresolved installed version after a fresh check |
| Orange up arrow | At least one eligible update and no attention condition |
| Verity mark | No remaining alert or ready update |

Both tray paths draw the indicator into the normal Verity icon. The StatusNotifierItem remains `Active` and publishes the image in `IconPixmap`. A warning no longer requests `NeedsAttention`, which can animate the icon on Plasma. No timer changes the image. New artwork and tooltip text have separate change signals. The panel and menu still expose the reason for the warning.

For [desktop notifications](https://specifications.freedesktop.org/notification/latest/icons-and-images.html), Verity renders the original unbadged mark at 96 × 96 and supplies the pixels as an `image-data` hint. The D-Bus structure carries width, height, row stride, alpha, sample depth, channel count and straight RGBA bytes. Tray images instead use network-order ARGB. Sending the pixels avoids dependencies on an icon theme or temporary mount path. An empty icon-name argument avoids a second generic icon. The `desktop-entry` hint stays `org.iruixos.verity` and the default action opens Applications. If D-Bus delivery fails and the Qt tray supports messages, it receives the same bundled mark. Desktop policy controls placement and retention.

The Rust history store numbers entries in insertion order. The newest sequence survives clearing and truncation, so a delayed click cannot acknowledge a newer failure that arrived in the same second. Opening a failed row records its acknowledgement. A new failure replaces the previous alert for that same application and destination. A successful retry resolves it. A skipped or cancelled operation, an unrelated success or a change on another copy leaves it pending. Pre-0.1.1 entries default to read. These flags affect presentation only.

## Spectrum appearance

The [Qt palette](../crates/desktop/ui/theme.cpp) uses the iruixos Spectrum Theme Control surfaces, logo gradient and primary action gradient. The named highlight and link pairs come from the five `IruixosSpectrum*.colors` schemes. Verity carries these colours locally, so the appearance works without Plasma or an installed theme.

| Accent | Selection and switch | Link and action text |
| --- | --- | --- |
| Blue | `#1c9ad7` | `#7ec5e8` |
| Purple | `#b674df` | `#d5b0ed` |
| Pink | `#fa419f` | `#fc93c8` |
| Coral | `#ff6479` | `#ffa7b3` |
| Tangerine | `#ff853e` | `#ffb991` |

New profiles use Spectrum with Purple trim. Reading an existing file with an omitted theme retains its earlier System behaviour. An explicit saved choice always wins. Spectrum applies the orange, pink, purple and blue stops from the iruixos Plasma logo gradient to Verity’s existing vector paths. Theme changes refresh the window icon, Wayland toplevel artwork, tray states and notification pixels. Other themes use the original mark. The installed desktop files and companion artwork stay unchanged.

Only System follows desktop colour changes. Every theme continues to honour reduced motion. The Rust controller accepts named choices only. It stores the Spectrum accent separately. A Spectrum profile uses `theme: Dark` with `spectrum: true` in the existing schema, so 0.1.2 can open the profile without discarding the other preferences. Older versions can drop the extra fields when saving. The controller presents the single effective theme to the UI. No application-specific policy or desktop colour file is changed.

## Running applications

[AxiOM’s running-state loop](https://github.com/darkharasho/axiom/blob/e537a756d728d93425a0233ce8645219bfea09d2/electron/ipc-handlers.ts#L1077-L1114) was a useful reference for changing the frequency of checks after a state change. Verity needs to distinguish multiple verified editions and keep a hidden tray inexpensive. It uses the following Linux mechanisms.

1. [Activity](../crates/core/src/linux/activity.rs) tracks child handles immediately. It can also associate a same-user executable by device and inode, or match the outer AppImage's whole-file supervisor lock and a matching descendant. A shared lock alone is insufficient. The controller refreshes before launch, prefers the selected running copy and checks for an already running sibling. It never decides installation safety from the display indicator.
2. [Process watches and activation](../crates/desktop/ui/activity.cpp) use Linux pidfds with Qt socket notifiers. Exit triggers a refresh and two short follow-ups for restarts. A visible manager or panel checks for externally started applications every five seconds. Hidden sessions use a 15-second fallback only while a watched process lacks a pidfd. No helper daemon is installed. Process IDs are session-only. The app does not read other processes’ environment variables or command lines.
3. **Show** contacts the LinkWatch local socket after checking the instance lock, peer UID and PID, or sends Vocum's activation request to the matching unique D-Bus owner. On KDE Wayland it checks a KWin Window Runner activation result against process, class, window type and UUID. X11 uses the window manager's EWMH activation request for a matching PID. Only an explicit user action requests focus. If a window is still opening Verity can retry once. An unsuccessful Show never falls back to starting a new instance.

A forwarded request can arrive without a Wayland activation token. For an already visible but inactive manager on Plasma, Verity first asks Qt to activate the window. If it remains behind another client, the shell requests its own verified normal window through KWin. This covers the Qt 6.4 portable build.

The compositor has the last word on focus. Process visibility, older images, unsupported supervisors, custom wrappers or missing activation services can limit recognition. Closing a main window may leave a tray app running. Updates remain subject to independent file, ownership, busy and updater checks.

![Three running companion apps in an isolated Plasma session](images/running.png)

On Btrfs the kernel can report the filesystem device in `/proc/locks` and a subvolume device for the same file in `stat`. An inode number alone is ambiguous. Verity checks the same-user supervisor’s file descriptors, requires the exact target device and inode on the open file, and confirms the complete shared lock in that descriptor’s `fdinfo`. It can then recognise the GUI under that supervisor even when the FUSE process has no children. The existing executable and activation identity checks still apply.

## Responsive layouts

A view refresh replaces the widget tree. If a visible button is down, the shell defers the refresh until the press finishes. The retry belongs to that button, so navigation can dispose of it. This preserves mouse and AT-SPI activation during an inventory refresh without a permanent timer.

On the manager and compact panel, one Qt grid determines the column positions for all visible applications. Launch and review actions have independent cells. Name and version share the first text line, while method and channel share the second. Long versions can wrap. The status icon, text and actions are centred vertically. A narrow window switches to the compact row and an icon sidebar. Very small desktops also simplify the summary and split settings actions across lines. At 100% the manager requests a 948 × 676 content area, accounting for larger fonts and the usable screen. Settings and oversized lists can scroll. The panel measures its contents before opening. A shared choice widget uses measured rows to show complete menus within the available display. A history longer than the physical display can still scroll.

The installer presents each edition as a keyboard-accessible button. Choosing it reveals the matching review. Changing edition clears the selected target and any acknowledgement. Only approval can start the transaction. Review windows measure the visible content at its final width. Short confirmations use their wrapped text and buttons to set a fixed size, with Cancel focused. Initial size hints protect manager and review windows for 1.4 seconds against a compositor restoring the same saved rectangle to several windows. Normal resizing resumes afterwards.

On Wayland, the compact panel can be a layer surface. On the portable Qt runtime, a native tooltip for that surface could appear as a separate top-level window and take focus. Verity renders delayed plain-text hints as mouse-transparent labels inside the panel. Hints close when the pointer leaves, the panel hides or the user scrolls.

Settings expands three smaller sidebar links, or a section menu when the window is narrow. The scroll position and focused section determine the active heading, including when two sections fit at the bottom. A save acknowledgement temporarily shares the subtitle space. Rebuilding the view preserves scroll position, keyboard focus and expanded rows across consecutive state events, scaling and message expiry. Each app group uses its official icon once. The separate release selector remains usable with checks collapsed. History creates selectable detail widgets when expanded.

Time format is a local UI preference. A single Qt formatter uses local time and the desktop locale for the date, with the native short format by default or an explicit 12-hour or 24-hour clock. Stored timestamps, pause deadlines, check intervals and signed metadata are unchanged. Existing settings default to System. Desktop motion hints still apply to the animated credit and section navigation.

The independent tray and manager settings select 100%, 125%, 150%, 175% or 200% in addition to desktop scaling. Text, icons, spacing, hit areas and layout thresholds follow the active window. The UI driver checks the coordinates in both themes and exercises both settings separately.

## Production measurements

An optimized 0.1.0 qualification build ran in an isolated two-output KWin 6.8.4 Wayland session with software rendering, a real KDE watcher, AT-SPI and temporary profiles. The portable result includes extract-and-run overhead. These single warm-cache observations illustrate cost, not release guarantees. A mounted image, real GPU, disk cache, installed app count and desktop services can change the results.

| Process | Registration | Hidden PSS | First panel visible to AT-SPI | Reopen | Manager PSS |
| --- | ---: | ---: | ---: | ---: | ---: |
| Native Qt 6.12.1 | 31.05 ms | 15,727 KiB | 13.28 ms | 10.17 ms | 23,189 KiB |
| Portable Qt 6.4.2 | 154.90 ms | 32,333 KiB | 29.45 ms | 12.09 ms | 61,107 KiB |

Each process spent 60 seconds hidden with no additional CPU ticks. The native main thread had two context switches and the portable main thread had one. Ending PSS values were 15,727 KiB and 32,336 KiB respectively. The interval excluded scheduled network work. PSS apportions shared libraries across processes. The trial does not estimate long-term battery life, power consumption or memory usage under a large file scan.

![About with keyboard focus on the iruixos website control](images/about-focus.png)
