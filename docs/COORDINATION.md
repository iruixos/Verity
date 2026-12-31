# Shared update choices

## Set up a link

Open **Settings → Release channels and installations**, expand the app and select **Link settings**. Review the proposed schedule and release channel first. Linking is optional. Cooperating AppImages include LinkWatch 1.1.2, Vocum 1.3.0 (stable or Beta 16) and DiskLens 1.1.1. Link each app separately. Keep Verity running while links are active, or enable startup at login.

![Shared update controls in the native settings window](images/linked-settings.png)

- Verity seeds the shared schedule and channel from its current settings. A local interval outside the shared choices becomes six hours. The confirmation shows the proposed schedule. Manual stays manual. Inspect the confirmation before accepting.
- Change the channel or shared schedule in Verity, **LinkWatch → Preferences → Updates**, **Vocum → Settings → Updates**, or the update controls reached from the DiskLens version footer. Apply or save the app's settings. Shared changes are watched while the apps are running and read again before a change to an executable.
- Verity takes over automatic checks for linked apps. A linked app stops its own automatic checks. Manual choices remain available. **Quit Verity** suspends Verity's monitoring. **Unlink settings** in Verity before uninstalling it or when you want the app to handle its own schedule again.
- A timed pause skips routine checks and reminders for one app or the whole suite. Durations are 6 hours, 12 hours, one day, one week, two weeks or one month. The month calculation uses the same UTC time in the next calendar month and clamps to its last day. **Until resumed** has no deadline. Resuming a global pause preserves each individual pause, and vice versa. An explicit manual check remains possible.
- An installation hold applies to that path. It survives restarts and switching versions. Choose **Resume updates** to remove it. A hold doesn't pin other copies of the same app. Snooze (24 hours) and ignoring a specific offer are local Verity reminder choices.

**Compare copies** limits which installations Verity follows. It does not disable a second program's own updater. The channel and check schedule are shared per app when linked. A hold is specific to the selected path. Gear Lever has its own update preferences outside this protocol. Review those independently to avoid concurrent managers.

Use the **Release channels and installations** link under Settings to find all app controls together. On narrow windows use the Settings section menu.

![Settings sections with one icon per application group](images/settings-channels.png)

## Vocum 1.3.0

Stable and Beta 16 share update choices when linked. Updating a linked preview to stable through Verity clears the shared preview preference. To receive previews again, turn them on in either app. Ending a pause and releasing a hold are separate choices.

Vocum stores audio preferences separately in `Vocum/Vocum.conf` for stable and `Vocum/VocumBeta.conf` for beta under your configuration directory. Verity leaves both files in place when switching versions. Check audio and login settings when you first open a different profile.

Portable and v3 copies keep their edition. The system-libraries edition can participate in a link and uses Vocum’s own updater for installation. [Gear Lever](GEAR-LEVER.md) treats Vocum Beta and Vocum as different entries. It cannot replace one with the other in place through Verity.

## Moving between versions

Use the version chooser for a particular eligible installation. The chooser uses the signed, audited catalog and preserves the edition. A user-selected version stays on hold so the next background check cannot undo the decision. Back up data before going backwards. The application may have changed its settings or database format. Verity retains the old executable separately when replacing a file. It does not migrate app data.

When an older release has no updater or cannot read this protocol, Verity still detects it by its verified bytes. Open Verity, resume updates for that copy and review a compatible newer version. The policy lives outside the image. Installing an older executable cannot delete it. If Verity detects a move backwards from an observed build, it records a hold. Copies moved elsewhere have new path identities. Rediscover and review their choices.

Old updaters that predate this protocol can still schedule their own checks or change files independently. Disable their own automatic checks if appropriate. Verity cannot impose settings on those binaries. Do not run two installers on the same copy. Per-file locks, process checks and a final identity check can stop a conflicting operation. Always check the status after an externally initiated change.

## Local API v1

One private directory, no server, port, login token or additional daemon. The Rust implementation is in [coordination.rs](../crates/core/src/coordination.rs). Each participating app carries a compatible `packaging/updater/coordination.py`. Both sides must share the same Unix user, XDG state directory and view of the installation path.

```text
$XDG_STATE_HOME/org.iruixos.verity/coordination-v1/
    verity.json
    linkwatch.json
    vocum.json
    disklens.json
```

The default state root is `~/.local/state`. Only the owner may access the directory (0700) or UTF-8 JSON files (0600). Each document is bounded to 16 KiB. The following is an example after linking.

```json
{
  "schema": 1,
  "app": "LinkWatch",
  "generation": 1,
  "linked": true,
  "automatic": true,
  "interval": 6,
  "include_prereleases": false,
  "holds": [],
  "pause_until": 0
}
```

| Field | Meaning |
| --- | --- |
| `schema`, `app` | Integer 1 and exact official app name matching the file. Unknown fields and unsupported schemas fail validation. |
| `generation` | Positive 32-bit unsigned revision. Missing documents start at generation 0 in memory. |
| `linked` | Opt-in to share the schedule, holds and release channel with the app. Verity itself cannot be linked. |
| `automatic`, `interval` | False means manual. When true, 0 is startup only, otherwise 1, 6, 12 or 24 hours. |
| `include_prereleases` | Include preview releases in addition to stable releases. |
| `holds` | Up to 128 distinct SHA-256 digests of the exact absolute installation path bytes on Linux, written in lowercase hex. Each identifies a location, independent of the executable digest. |
| `pause_until` | 0 means active, 1 means paused indefinitely. Larger values are UTC Unix seconds, bounded to year 9999. |
| `pause_all` | Optional, written on Verity's own document only. Same encoding as `pause_until`. The longer active pause wins. |

Acquire an exclusive nonblocking advisory lock on the directory, reread the expected generation and contents, then replace the file atomically with the next generation. Watch directory events so atomic replacements are visible. Reload on a conflict and request a new user decision. Never hold the lock across a download. Revalidate each approved item separately at commit. Reject unsafe permissions, invalid data and unsupported policies. A missing file is an unlinked default.

The API carries preferences only. A peer cannot submit a URL, executable path, shell command, signature, transaction approval or arbitrary download. Same-user applications are in the same local trust domain. The release verifier independently enforces publisher identity and the user's explicit transaction review.
