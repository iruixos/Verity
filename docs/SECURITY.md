# Verification and local data

## Verify a release

Use an independently trusted copy of the [Verity public key](../packaging/updater/public.pem) and OpenSSL 3. Verify the key fingerprint through a trusted channel before relying on a download. A key and checksum fetched from the same untrusted location as the file cannot establish its origin by themselves.

The SHA-256 of the DER SubjectPublicKeyInfo for 0.1.4 is **`3431e440efb491be90568e15ff2c29f84572f0b9519ef1aa86b44b0033c35e08`**.

In a clean folder containing your download, `SHA256SUMS` and `SHA256SUMS.sig`, set `key` to the public key path. Run the following steps. Stop on any error or fingerprint mismatch.

```sh
key=/path/to/Verity/packaging/updater/public.pem
openssl pkey -pubin -in "$key" -outform DER | sha256sum
```

```sh
openssl pkeyutl -verify -pubin -inkey "$key" -rawin \
    -in SHA256SUMS -sigfile SHA256SUMS.sig &&
sha256sum -c --strict --ignore-missing SHA256SUMS
```

Require a successful Ed25519 verification and an **OK line for the exact file** you intend to use. `--ignore-missing` skips other release files. Reject a missing entry, renamed payload or unexpected file. The inventory signature covers the selected native packages too. It is independent of distribution repository signatures.

For a full mirror, run `python3 -IB sign_updates.py verify-inventory --out /path/to/clean-release-directory` from trusted matching source. This checks the exact manifest, signature, inventory and file set. Keep unrelated files (including the key) outside that directory. The signed AppImage manifest is time limited.

## What the installer trusts

1. The catalog fixes the four repositories, tag grammars, permitted editions, asset rules and separate public keys. Only an explicit review in Verity can approve an install or replacement. An automatic check, a linked preference, a desktop entry and a browser URL grant no write authority.
2. Requests use HTTPS, a fixed GitHub API origin and the expected publisher/repository path. Asset redirects are limited to GitHub's release asset hosts. No user-defined repositories, embedded token, shell command, downloaded script, HTML scraping or execution of an unknown binary to discover its version.
3. The client rechecks a release at approval. It matches product, tag, channel, release, asset name, edition, size, metadata and digest against the app's Ed25519-signed `updates-v1.json`. The detached signature must be exactly 64 bytes. Manifest size is capped at 64 KiB, checksum inventories at 128 KiB and images at 512 MiB. Checksums, sidecars and GitHub asset digests must agree where required. A signed inventory is additionally mandatory for all Verity updates and starting with LinkWatch 1.1.2, DiskLens 1.1.1 and Vocum 1.3.0 Beta 16. Later releases cannot opt out by omitting it.
4. The narrow exception for six historical files uses separately signed publisher lists. [The audit table](INTEGRATIONS.md#older-builds) describes the exact scope. A historical checksum alone cannot authorize a download. An expired signature policy may identify existing bytes without authorizing reinstallation. Keep the system clock accurate. A future release of Verity can refresh historical evidence.
5. Discovery is bounded. System package queries are read-only, use fixed program paths and have time limits. The installer rejects a conflicting manager, unresolved ownership, suspicious path, incompatible runtime, changed identity, conflicting updater transaction, busy copy or invalid settings. It checks the current file again and acquires a local transaction lock. If someone changes the linked choices, the reviewed offer must still match. Each item in a batch is independent.
6. For direct installs and updates, download into a private temporary file on the destination filesystem. Verify the length, SHA-256 and applicable embedded identity before setting executable permissions or publishing a path. The previous copy stays in place on a download failure. New images, launchers and icons are published without overwriting an existing entry. In-place replacements use Linux atomic exchange and retain the original at the backup location shown in History. Filesystems without the required semantics can refuse the operation.
7. A local journal tracks interrupted direct operations. On restart, recovery checks the recorded paths and file identities before changing anything. If recovery cannot identify a file, preserve the files and investigate the diagnostic. Do not delete a pending journal to force an install. Launching a companion app is a separate user action. Verity opens the selected verified image through a descriptor and rechecks its fingerprint.

For [Gear Lever](GEAR-LEVER.md), the audited manager owns the replacement. Verity verifies a private download and a separate backup, checks the exact launcher, inventory and process state, and verifies the result. Manager operations lack the atomic exchange and automatic recovery guarantees of direct transactions. On an uncertain outcome check the launcher and files before retrying.

[Migration](MIGRATION.md) reuses an audited host profile in place. The first approval can create a compatible installation. It cannot uninstall the source. A new review and an additional acknowledgement are needed to retire an eligible previous image. The controller rechecks choices, both identities, launchers, locks and the managed integration. A standalone backup uses a no-replace rename on the original filesystem and mode `0600`. Gear Lever alone removes an eligible integrated copy after backup. Other formats require their original owner. The executable backup excludes user data. If interrupted, check the reviewed backup location and both installations before acting again.

The [activity indicator](ARCHITECTURE.md#running-applications) never grants write access. Its process evidence is local and short-lived. Verity does not execute launcher text. The Plasma placement query is fixed at build time, does not accept arguments from external data and only reads geometry.

Verity does not guarantee that an older program understands newer user data. Back up application data before a version change. A retained image is an executable backup only. There is no automatic backup pruning. Keep a copy of the reported backup path before clearing History.

## Updating the running AppImage

Only the current, publisher-identified x86-64 Verity AppImage in a safe, user-owned home directory can offer **Update and restart**. An existing launcher, matching filename, embedded version or second copy alone is insufficient. Package-owned, read-only and ambiguous paths remain under their original management. A release folder containing both the inventory and update manifest, portable profile directories, a detached image and an unverified manager also block replacement. Keep release archives separate from installed copies.

The new release must be strictly newer, match the reviewed edition and channel, and pass the two pinned Ed25519 signature checks. Its SHA-256 sidecar, signed inventory, manifest and GitHub asset digests must agree. The helper executes only the authenticated image with fixed arguments. Review text is plain text. No persistent file can approve a restart. See the [process and ownership checks](ARCHITECTURE.md#updating-verity).

- **Before closing**, Verity checks the startup version and prepares the helper. Cancelling the review, a changed choice, a failed verification or a failed version probe leaves the current installation in place.
- **After closing**, the helper waits for the old program, verifies the result of replacement and requires a response from the new GUI. Standalone backups are private, non-executable `.verity-*` files beside the AppImage. Gear Lever backups are under the state directory. History identifies the saved path. A later successful update can retire the previous backup only if its recorded identity and bytes still match.
- **If the new program exits early**, the helper tries to restore the previous signed copy through the same method and reopen it once. A failed startup prevents repeated offers of that digest. No automatic rollback runs over an active or unrecognized image.
- **If the desktop stops the helper or power is lost**, reopen the same path and inspect History. Recovery checks the recorded file identities and signatures against what is now running. It can recognize a completed exchange or discard the exact uncommitted temporary file. It cannot authorize another install. Preserve the backup and restart record if the state is unclear. Use your original manager or a separately verified download for manual recovery.

## Uninstall backups

[Uninstall and restore](UNINSTALL.md) are local, single-copy actions. They cannot target Verity, native packages, Flatpaks, unknown owners or active companions. For direct moves the reviewed original must be a regular, singly linked file belonging to the desktop user in a secure location. Recheck the installation, package ownership, locks and file identity before making changes. Never run code from a desktop entry or backup. The audited Gear Lever adapter owns its own removal step.

The private backup directory uses mode `0700`. Directly moved files and the saved Gear Lever image use `0600`. Profile backups can contain personal network history. Keep them private. The receipt checksum detects damage. It does not authenticate software. Restore also requires authenticated build evidence, original file identities, matching bytes and valid, unoccupied destinations. Verity re-derives the exact menu, icon, login and profile paths. Only the verified AppImage regains execution permission. Missing evidence, conflicts and incomplete moves require review.

## Login shortcuts

Startup is optional. Verity uses an XDG autostart desktop entry pointing to the outer AppImage or native executable. Choosing **×** only hides the current login notice for this session. It cannot hide a recovery or detached-image warning.

When the shortcut points elsewhere, the running AppImage can offer a separate review. Verity accepts only the complete generated template in a user-owned regular file. The review binds its bytes, device, inode and change time. Approval rechecks ownership, enabled startup and the running image’s identity. The destination always comes from the process. Verity never executes the old command or edits a Gear Lever launcher.

**Use this copy** exchanges the shortcut with a private file on the same filesystem and checks both files. **Turn off** moves the reviewed entry aside before saving the preference and restores it without overwriting another file if saving fails. Symlinks, foreign contents, stale approvals and unsupported filesystem operations stop the change. Inspect desktop startup settings if Verity cannot verify an entry.

## Local data

Default XDG paths are shown. An absolute XDG override takes precedence. Paths and release activity can identify files on your system.

| Location | Purpose |
| --- | --- |
| `~/.config/org.iruixos.verity/settings.json` | Local preferences, channel choices and explicitly selected locations |
| `~/.config/autostart/org.iruixos.verity.desktop` | Optional login startup |
| `~/.local/state/org.iruixos.verity/` | History (200 entries), notification deduplication, signed build receipts, observed installations, transaction lock and recovery journals |
| `~/.local/state/org.iruixos.verity/restart-v1-<path hash>.json` | Pending restart, backup identity, highest confirmed build and failed startup digest for this path |
| `~/.local/state/org.iruixos.verity/coordination-v1/` | [Shared choices](COORDINATION.md) for cooperating applications |
| `~/.cache/org.iruixos.verity/github-v1.json` | Optional cached API responses, validators and last-known release status |
| `~/.local/state/org.iruixos.verity/uninstalled/` | Private uninstall backups and recovery records, separate from History and the download cache |
| `~/.local/state/org.iruixos.verity/gear-lever/` | Verified prior images from reviewed Gear Lever changes and temporary transfer files |
| `~/.local/share/org.iruixos.verity/apps/<slug>/<App>.AppImage` | New user-space installations |
| `~/.local/share/applications/org.iruixos.verity.<slug>.desktop` | New app's launcher, paired with its matching SVG under `icons/hicolor/scalable/apps` in the data directory |
| `~/.local/share/applications/org.iruixos.verity.desktop` | Optional Verity AppImage menu entry, paired with `org.iruixos.verity.portable.svg` |

Remove the optional menu entry and login startup in Settings before moving Verity. Unlink apps before uninstalling Verity. Clearing the cache does not erase held versions, history, backups or installed apps. Removing a native package leaves user data alone. Review files individually and never delete a whole XDG directory to remove one app.

## Boundaries

Release checks disclose ordinary network metadata including the requested public repository to GitHub. No private credential or device identifier is needed. Offline or rate-limited data may inform the UI but cannot authorize a download. Checks are subject to GitHub availability. Verity does not defend against a compromised desktop user, root, a malicious publisher with the correct signing identity, or a compromised build environment. Treat local software running under your account as trusted. Never run Verity with sudo.

If you suspect a signing issue, stop updates, preserve public filenames, signatures, error messages and digests, and contact the publisher privately via [iruixos](https://iruixos.com). Keep signing materials, application data and recovery passwords out of public issues.
