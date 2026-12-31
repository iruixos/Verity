# Qualification and tests

The Rust suite is offline by default. It uses an injectable HTTP transport, isolated state and real filesystem operations. Additional tests are ignored until explicitly selected. Release files, desktop services and the three other source trees are external inputs. All installer QA uses disposable profiles. Do not point tests at your real installation, desktop bus or application data.

## Repeat the checks

From the repository root with the [build dependencies](PACKAGING.md) available, run the commands below. These use the default Cargo target directory. Adapt the binary paths if you set `CARGO_TARGET_DIR`.

```sh
make test
make check
python3 -IB tests/signing.py
cargo build --locked -p verity --features ui-tests
shots=$(mktemp -d)
python3 -IB tests/ui.py target/debug/verity "$shots"
VERITY_ISOLATED_PORTAL=1 dbus-run-session -- python3 -IB tests/appearance.py "$PWD/target/debug/verity"
VERITY_ISOLATED_PORTAL=1 dbus-run-session -- python3 -IB tests/appearance.py "$PWD/target/debug/verity" --legacy
```

Use the Qt Test driver strictly in a disposable profile. It is excluded from the normal release. The portable signature tests use disposable identities and deliberately tampered data. The appearance tests need dbus-python and PyGObject in an isolated session. They exercise both Settings portal variants, change events and local overrides.

For the coordination test, point `VERITY_PEER_SOURCES` at a parent containing the reviewed `LinkWatch`, `DiskLens`, `Vocum` (1.3.0 stable) and `Vocum-beta` (Beta 16) source trees. Each needs its matching `packaging/updater/coordination.py`. Include the original `packaging/updater/supervisor.py` files used by the companion tests. Use a real known package-owned path for the ownership test inside a disposable distribution root.

```sh
cargo test --locked -p verity-core --test peers -- --ignored --nocapture
VERITY_TEST_OWNED=/usr/bin/dpkg cargo test --locked -p verity-core --test ownership -- --ignored
```

For local transaction rehearsals set `VERITY_TEST_ARTIFACTS` to a directory of verified fixtures. Include the exact GitHub release JSON as `release.json` and matching signed manifests, inventories, sidecars and binary assets in each historical subdirectory. No asset should be created by renaming a different file.

| Directories | Contents |
| --- | --- |
| `linkwatch-old`, `linkwatch-new` | LinkWatch 1.1.0 and 1.1.1 |
| `linkwatch-1.0.0`, `linkwatch-1.0.2` | Historical LinkWatch images and published checksums |
| `disklens-old`, `disklens` | DiskLens 1.0.0 and 1.1.0 revision 2 including native executables |
| `vocum-old`, `vocum`, `vocum-preview` | Vocum 1.2.3, 1.2.4 and 1.3.0 Beta 15 |
| `vocum-1.2.0`, `vocum-1.2.1`, `vocum-1.2.2` | Historical Vocum v3 images and published checksums |
| `LinkWatch`, `DiskLens`, `Vocum` | Signed upload sets for 1.1.2, 1.1.1 and 1.3.0 Beta 16, respectively |
| `stable/Vocum` | Signed 1.3.0 stable upload set with all three AppImages, inventories and signatures |

```sh
cargo test --locked -p verity-core --test rehearse -- --ignored --nocapture
python3 -IB tests/ui.py target/debug/verity "$shots" --fixtures "$VERITY_TEST_ARTIFACTS" --installed
python3 -IB tests/ui.py target/debug/verity "$shots" --fixtures "$VERITY_TEST_ARTIFACTS" --installed --offline
```

The Vocum rehearsal upgrades Beta 16 portable and v3 and 1.2.4 v3 to stable, rejects damaged payloads, moves backwards, reopens state and verifies the hold. It also checks profile separation and explicit selection of 1.3.0. The offline tests exercise real signatures with a local transport. To test [Gear Lever](GEAR-LEVER.md), run `python3 -IB tests/gear.py` with the same verified fixtures. This requires the audited system Flatpak, bubblewrap and an unprivileged session with user namespaces. The harness creates a private home and session bus and uses read-only runtime mounts. It seeds empty profiles, then checks real manager upgrades and downgrades, launcher identity, backups, version holds, migration and separately confirmed manager removal for all three apps.

These tests exercise verified bytes without launching the installed images. The rehearsals simulate supported hardware to cover the transaction logic. Assets and time-limited evidence can age. An expired authorization must fail. Refresh the fixtures after reviewing the release evidence. Never turn off verification to pass a test.

The following test explicitly uses public GitHub and downloads data into a temporary directory. It does not run those downloads. Expect public versions to change over time.

```sh
cargo test --locked -p verity-core --test public -- --ignored --nocapture --test-threads=1
```

UI transaction tests also require explicit network access. Supply `--fixtures` and one of `--transaction install`, `--transaction batch`, `--transaction downgrade` or `--transaction migrate` to `tests/ui.py` in a disposable environment. Keep the offline fixture set above unchanged. For the online UI tests use a second fixture set with `linkwatch-new` and `disklens` populated from the *current* stable release including the matching `release.json`. At qualification those were 1.1.2 and 1.1.1. Recheck these assumptions when new releases appear. The older rehearsal set intentionally refers to the preceding versions. Migration checks the retained source and unchanged settings, cancels an initial removal review, then verifies removal and the private backup after separate approval.

## Layout checks

The offscreen Qt Test build captures both themes with and without launch controls, internal and external updates, long beta versions, multiple copies, navigation, filters, settings, confirmation and About. The mixed-app scenario uses display-only example data. The test checks a shared grid's logical columns, name and version alignment, status and action centres, metadata baselines and horizontal overflow. It also checks the initial window against the usable screen. The manager is then deliberately resized for the other captures.

For additional passes, repeat the `tests/ui.py` command above with `QT_SCALE_FACTOR=1.5`, `QT_SCALE_FACTOR=2` or `VERITY_TEST_FONT_PX=21`, using a fresh capture directory per run. The last variable only applies to the UI test build. The default 2× offscreen case leaves 384 × 350 logical pixels for the manager. Compact navigation and scrolling keep the controls accessible in that case.

Use `--screen 1920x1080` to capture the regular driver at a chosen offscreen size. For a five-row inventory, run the command below with offline fixtures.

```sh
python3 -IB tests/ui.py target/debug/verity "$shots" --fixtures "$VERITY_TEST_ARTIFACTS" --layout 1366x768
```

This exercise checks that Applications, About and the panel fit at normal size where space permits, tests dropdown geometry and verifies reversible duplicate tracking. Both window scales run through 100%, 125%, 150%, 175% and 200%, including a mixed pair and saved choices. Runs covered 800 × 600, 1366 × 768, 1920 × 1080, 2560 × 1600 and 3440 × 1440. The Debian Qt 6.4.2 build repeated 1366 × 768 and 1920 × 1080. The driver also checks the name of the active heading, one icon per application, keyboard and mouse changes, scroll position and focus after rapid saves and acknowledgement expiry. The mixed fixture exercises running indicators on both themes.

## Desktop runs

Use a dedicated offline test root or VM. For X11 provide Xvfb, Openbox, xdotool, X11 utilities and trayer or stalonetray. In that root, set `VERITY_ISOLATED_X11=1` and run `python3 -IB tests/x11.py /absolute/path/to/verity --edge bottom`. Repeat with top, left, right and none. Pass the absolute AppImage path to test extraction. In a guest with real FUSE use `--fuse` to require and observe a mount.

For KWin 6, use an isolated KDE test environment with kded6, the StatusNotifierWatcher module, D-Bus, AT-SPI, dbus-python, PyGObject and Qt tools. Include `kdialog` for the foreground test. Run `bash tests/wayland.sh /new/log/directory /absolute/path/to/verity /absolute/path/to/Verity-0.1.5-x86_64.AppImage`. Set `VERITY_TEST_FRACTIONAL=1` for the fractional scaling scenario and `VERITY_IDLE_SECONDS=60` for a one-minute hidden sample per build. The harness creates its own home, runtime directory, bus and two virtual outputs. It checks the actual watcher with a test host, disabled menu events, pixmaps, pause actions and KWin-reported frame geometry at two activation points. A foreground regression test places a different process with “Verity” in its title above the visible manager, forwards `--manager` and confirms the original PID becomes active. A separate full Plasma session exercised each panel edge and the application icon. On X11 the trayer test checks clearance as well as visibility. Timings are described in the [architecture decision](ARCHITECTURE.md).

The AppImage pass also points a temporary login shortcut at a missing file in the test home. It checks Cancel, session dismissal, reviewed repair, reviewed opt-out and the ordinary startup switch. The Rust tests cover stale entries, changed settings, symlinks and a changed running AppImage. The desktop-entry test validates native desktop actions and the portable launcher separately.

For a window restoration regression test, use a throwaway Plasma profile at 125% Verity scale. Restore the same small and oversized rectangles to all Verity windows. Start Settings directly and open the edition list for LinkWatch. Check that the three cards fit, each reveals its own details, **Change edition** clears approval and **Quit** stays compact after the restore retry. Hover across check, settings, close and the manager button. Check the compositor’s window and focus events. In the isolated Qt 6.4 trial, eight pointer moves and a long hover produced one panel with no extra top-level, popup or focus events.

### Repeat launch and close

Run `bash tests/launch.sh /absolute/path/to/ui-test-binary /absolute/path/to/LinkWatch-1.1.1-x86_64.AppImage` in the isolated X11 root with `VERITY_ISOLATED_X11=1`. This launches a real, verified fixture. The test checks the selected copy, a competing copy, a misleading launcher, the running lock and both **Show** buttons targeting the original window.

The separate Plasma exercise used an offline process namespace, temporary home, KWin’s virtual output, AT-SPI and signed LinkWatch 1.1.2 system-Qt, DiskLens 1.1.1 and Vocum 1.3.0 Beta 16 system-libraries AppImages. Each Show action had to return focus to the original window with the same PID. Terminating each private process restored Launch. Repeating the trial with all three executables started outside Verity exercised external discovery. Closing just DiskLens’s first-run dialog kept it marked running. Closing its main window restored Launch. These trials exercise process handling and window focus. They do not certify the apps' hardware features.

## Uninstall and restore

Use the private profile, signed companion fixtures and UI test build above. The test must have a temporary home, an isolated process namespace and no other copies of the apps running.

```sh
cargo test --locked -p verity-core --lib -- uninstall file_reviews
cargo test --locked -p verity-core --test rehearse -- --ignored authenticated_uninstall_and_restore --nocapture
python3 -IB tests/ui.py target/debug/verity "$shots/uninstall" --fixtures "$VERITY_TEST_ARTIFACTS" --uninstall --spectrum --screen 1440x1000
python3 -IB tests/gear.py --uninstall
```

Use `VERITY_TEST_UNINSTALL=/path/to/fixtures bash tests/wayland.sh /new/log/directory /absolute/path/to/Verity-0.1.5-x86_64.AppImage` for the release binary in a private KWin environment. This drives the real controls through AT-SPI and restarts between uninstall and restore. The offscreen driver also forces an inventory refresh between mouse press and release, then repeats with an animated button press. Include the system-Qt LinkWatch 1.1.2 image and its publisher proof in `LinkWatch/` inside the fixture directory.

Test all three companions with their profiles retained and archived. Reopen local state offline and verify application, menu, icon, settings, both LinkWatch databases and sidecars where applicable. Test stale consent, active locks, another copy, edited or shared launchers, tampered records, changed bytes, an occupied destination and failure after earlier successful moves. Clearing History must preserve the backup. The Gear Lever scenario checks that ambiguous duplicates are refused, the manager performs removal and a verified private copy remains.

## Appearance and notification coverage

An absent settings file starts in Spectrum with Purple trim. Check existing System, Light, Dark and Spectrum profiles, including an older file missing the theme field. Run the KWin test above both normally and with `VERITY_TEST_SPECTRUM=1`. Check notification pixels, tray artwork, theme switches, original artwork restoration and the steady warning badge.

`make check` measures theme contrast, including all five Spectrum accents, the gradient buttons and progress indicator. The regular offscreen driver opens the Appearance menu, selects each named accent, switches away and back, and captures the tray, manager, About and restart dialogs. Run the layout and alert cases in Spectrum as well.

```sh
python3 -IB tests/ui.py target/debug/verity "$shots/spectrum" --spectrum --fixtures "$VERITY_TEST_ARTIFACTS" --layout 1366x768
python3 -IB tests/ui.py target/debug/verity "$shots/alerts" --spectrum --alerts
```

- In an isolated profile, select Spectrum, restart and check the saved selection. A 0.1.2 copy opening that profile should use Dark and retain update settings. The portal tests change the system scheme while Spectrum is selected.
- In the isolated X11 setup, add `--notification` to the bottom-edge run to test a synthetic reminder with the session bus disconnected. The Qt XEmbed balloon should open Applications when clicked. On the bundled Qt 6.4 runtime also check that the logo and dark text remain visible on the light balloon.
- The Wayland test above validates the registered notification image, D-Bus identity, default action and once-per-release behaviour. It samples the normal icon while a warning persists and checks `Active`, the yellow badge and empty attention properties.
- On Plasma, repeat with a standalone AppImage, a Gear Lever entry and a native build. Trigger a test update and inspect the popup and the notification centre at 100% and fractional scale in dark and light appearances. Allow history for unregistered applications in the test profile if necessary. Look for a single Verity mark and a steady tray triangle. Activate the notification and check that Applications opens in the original process.

## 0.1.2 restart coverage

The core tests bind restart approval to the reviewed plan, require Verity last in a batch, check signature and inventory failures and exercise cancellation, interrupted exchanges, retained backups, substituted files and failed-build suppression. The Qt driver also opens and cancels standalone and Gear Lever reviews in both themes. Its historical version numbers illustrate the dialog only. Older production versions cannot initiate an in-app update.

For an end-to-end test, use an **offline disposable** Debian 12 AppImage build root with the locked dependencies cached. Supply a fresh output path outside the checkout and a separate writable Cargo target. The fixture builder creates two test-only versions in a temporary source copy. It uses a disposable signing identity and replaces the HTTP transport only in that copy. Never distribute a fixture or place it in a release directory.

```sh
export CARGO_NET_OFFLINE=true
export CARGO_TARGET_DIR=/work/fixture-target
python3 -IB tests/restart_fixture.py /work/restart-fixtures
```

Mount the resulting folder read-only in the isolated KDE test environment above. With the signed companion fixtures available in `VERITY_TEST_ARTIFACTS`, run each scenario in a fresh session.

```sh
export VERITY_TEST_RESTART=/inputs/restart-fixtures
for scenario in good batch mixed blocked choices corrupt withdrawn probe crash
do
  VERITY_TEST_SCENARIO="$scenario" bash tests/wayland.sh "/out/$scenario" \
    "$VERITY_TEST_RESTART/old/Verity-0.0.71-x86_64.AppImage" || exit 1
done
```

The harness uses AT-SPI, the real watcher and the normal confirmation controls. It checks cancellation, version changes, paths, preferences, backup contents, process exit, tray registration, History, rollback and suppression of a failed digest. The mixed case upgrades LinkWatch before Verity. The blocked case holds the earlier image lock. The withdrawal, changed choice, corruption and failed probe cases must preserve the original running process. The crash fixture passes the version probe but exits during GUI startup.

The Gear Lever variant additionally requires the isolated Flatpak test environment used in `tests/gear.py`, the sentinel `/.verity-gear-fixture`, a private `/home/test` and `VERITY_TEST_RESTART_GEAR=1`. Repeat good and crash there. Separately exercise real FUSE mounts in a disposable guest. Verify that the old mount is released, one new mount appears on success or rollback, and no mount remains after Quit. Test settings continuity by opening 0.1.1 and 0.1.2 in sequence with the same private profile.

## 0.1.1 regression coverage

Run the additional checks with the same disposable test root and a fresh capture directory.

```sh
python3 -IB tests/ui.py target/debug/verity "$shots" --alerts --screen 1920x1080
```

- **Tray and History** — Read an unrelated successful entry, then expand a failure. Check acknowledgement on disk, independent expansion, visible focus, and transitions among normal, ready, mixed and review-only states. The native Wayland test also checks the hidden batch menu ID, attention pixmaps, login dismissal and the simulated self-monitor notification.
- **Settings** — The standard UI run checks collapsed channels, independent app expansion, linking and pauses. The layout run changes time format from the keyboard and with the pointer, checks saved settings, and verifies the active section when two sections fit at the bottom. The alert run checks midnight, noon, evening and the system default. It compares the visible and accessible History timestamps for the same event under both clock preferences in the active locale. Portal tests check the animated credit directly.
- **Btrfs and Vocum** — In an isolated KWin test root, set `VERITY_TEST_VOCUM` to the path of the original portable Vocum 1.3.0 Beta 16 AppImage and run `tests/wayland.sh` with a fresh log directory on a Btrfs subvolume and one Verity binary. This selects a separate test that **executes the peer**. The test matches the copied bytes to the pinned catalog digest, extracts into temporary storage and starts its own AppRun. The outer image and supervisor are separate, as with a detached mount. Closing the window leaves Vocum in its tray. Invoking Show in Verity’s compact panel must return focus to the original GUI PID. Terminating that fixture must restore Launch. A real FUSE mount and audio processing are outside this test. For the additional mounted scenario, use a disposable FUSE-capable guest with glibc 2.39 or newer, Python 3, OpenSSL, a session bus and a tray. Store the portable Beta 16 on a Btrfs subvolume, enable its minimize-to-tray preference and launch it outside Verity. Check that its session bus owner stays alive after closing the window. Open the mounted Verity AppImage, choose **Show Vocum** and confirm the same PID owns the newly focused window.
- **Appearance** — `tests/contrast.py` samples the gradients for both themes, including hover and pressed states. The driver renders native-size tray samples against light and dark backgrounds.

## 0.1.0 evidence and coverage

| Cases | What was exercised |
| --- | --- |
| D01–D05 | Empty, unknown and spoofed files, source parsing, multiple copies, unsafe paths, separate user/system Flatpak rows. Isolated Arch pacman detection of Vocum 1.2.4, Fedora user Flatpak and real package ownership queries. |
| V01–V06 | Numeric comparisons, beta ordering, prefixes, unknown tags, package revisions and a preview ahead of stable. A change to an earlier version requires a separate explicit choice. |
| R01–R07 | Transport fixtures for drafts, channels, pagination, ETag/304, stale cache, errors, 403/429, retries and coalescing. Public unauthenticated checks found the expected feeds. Verity had no published stable release. Empty feeds and failed requests have separate tests. |
| A01–A05 | Bad or duplicate assets, unsupported edition, length, signature, digest, redirect, stale approval, policy races and target changes. Authenticated 131 catalog targets and six separately approved historical targets. |
| I01–I07 | Isolated no-clobber, lock, cancellation, atomic exchange, recovery, backup retention and per-item failures. A real batch deliberately held a lock on the first copy and updated the second. Ownership probes include pacman, dpkg and RPM. |
| U01–U06 | Native tray and login entry, keyboard traversal, small and scaled surfaces, contrast calculations, notification deduplication, cache/settings damage, plain text and local history. Native notifications use simulated release events. Real login and user screen-reader acceptance remain open. |
| T01–T07 | Native registration, repeated activation, menu actions, Escape, close/reopen, quit, fallback, shared state, multi-output fractional KWin and launcher selection. Two real LinkWatch copies and a malformed Exec fixture in a disposable session tested launch selection. Physical mixed-DPI coverage remains open. |
| N01–N06 | Fresh installs with real release bytes and disposable XDG paths, target collisions, rollback, cancellation, launcher/icon creation and exclusion from Update all. The refresh exercised LinkWatch 1.1.2, Vocum 1.2.4 v3 and DiskLens 1.1.1. |
| Shared choices and version changes | Rust/Python round trips for each peer, watched channel changes, simultaneous policy edits, manual-only checks, all seven pauses, per-copy holds, signed peer round trips and a live LinkWatch 1.1.2 to 1.0.2 system-Qt downgrade, hold, resume and return to 1.1.2. |
| Installation changes | Reject private, path-specific, mismatched and unknown profiles. Test cancellation, changed files, locks, policy changes, no-clobber, shared preferences and a separate old-copy decision. |
| Running and placement | Normal and forced exits, Show across duplicate rows, process identity, direct and forwarded Plasma launch, tray activation and panel clearance. |
| Packaging | Desktop and AppStream validation, image contents and baseline, isolated package payloads, Debian and Fedora package transactions in diskless guests, unprivileged FUSE guest plus extract-and-run, signed inventory and matching source checks. See [compatibility](COMPATIBILITY.md) for scope. |

The default suite had 82 passing core tests during qualification. Additional environment-dependent checks are intentionally separate. Dark and light text samples met 4.5:1, with measured minima of 6.27:1 and 5.33:1 respectively for the tested combinations. Control boundaries and focus samples were checked at 3:1. The small drop-down chevron measured 4.06:1 on the dark control and 3.10:1 on the light control. These calculations and accessibility-tree checks do not substitute for a user accessibility review.
