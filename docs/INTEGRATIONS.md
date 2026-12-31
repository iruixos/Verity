# Integration audit

Scope as of 30 December 2026. The catalog is deliberately closed. The application derives install candidates from official public release data and verifies them against publisher evidence. Do not construct a download URL from a display version. The full list of accepted tag formats is in [catalog.rs](../crates/core/src/catalog.rs). [Release validation](../crates/core/src/releases.rs) and [version eligibility](../crates/core/src/plan.rs) are separate checks.

## Sources and observed releases

| Project | Initial source audit | Public GitHub result at refresh | Coordinated release tag |
| --- | --- | --- | --- |
| LinkWatch | [main](https://github.com/iruixos/LinkWatch/tree/4c6d7974468b8afb76a03e740a3b3e5e95bac761) | [1.1.2](https://github.com/iruixos/LinkWatch/releases/tag/release-1.1.2) | `release-1.1.2` |
| Vocum | [beta/1.3](https://github.com/iruixos/Vocum/tree/4cbcfe58ea308040862a4a5b2ba1a6a12dc57231) | [1.3.0](https://github.com/iruixos/Vocum/releases/tag/release-1.3.0) | `beta-1.3.0-16` and `release-1.3.0` |
| DiskLens | [main](https://github.com/iruixos/DiskLens/tree/045b079477d27cc0c5655020961864257ba0fd0c) | [1.1.1](https://github.com/iruixos/DiskLens/releases/tag/release-1.1.1) | `release-1.1.1` |
| Verity | [0.1.4 source](https://github.com/iruixos/Verity/tree/db7c234b1bba90b23feab56c72ee9643ca8474cb) | [0.1.4](https://github.com/iruixos/Verity/releases/tag/release-0.1.4) | `release-0.1.5` |

For Vocum 1.3.0, isolated transactions used the signed stable upload folder with a local release response. Verity upgraded Beta 16 portable and v3 and 1.2.4 v3, rejected corrupted downloads, preserved launchers, cleared linked preview permission on return to stable and honoured downgrade holds across a restart. These tests used disposable homes.

An anonymous GitHub check also verified and installed the published portable Vocum 1.3.0 into a temporary home without launching it.

The Verity 0.1.4 audit matched all 12 public asset digests to the local release. The companion audit matched all 46 files in the three companion upload inventories. An empty list and a failed lookup are different states. A locally signed build can be recognized before publication. It cannot be downloaded through Verity until its corresponding public release and required assets are available. No fallback to similarly named projects. Checks for the executable, desktop ID and package name covered the development host, the Arch repositories and AUR, Debian 12, Ubuntu 24.04, Fedora 44 and the iruixos namespace. No conflicting exact package or desktop ID surfaced in the checked scope. This is a point-in-time check.

## Discovery and ownership

Inspect up to 1,024 entries per discovery directory, including `~/Applications`, `~/AppImages`, user desktop entries and login shortcuts. Also inspect Verity's own destinations and explicitly selected files. Treat paths in launchers as hints. Do not interpret arbitrary Exec fields as commands. Handle Gear Lever separately. Record each distinct installation. When the digest, package metadata or identity cannot be proved, show the uncertainty and decline automatic changes. A filename alone does not prove a version.

| Installation | Evidence and scope | Action |
| --- | --- | --- |
| Verity-managed AppImage | Recorded path under XDG data, authenticated build digest, file identity and trusted launcher/icon locations | Review, update, select approved version, launch, [uninstall and restore](UNINSTALL.md) |
| Standalone AppImage | Known bytes, allowed edition, safe user-owned file and location, no competing owner or updater transaction | Review in place, uninstall and restore to the original path when eligible. |
| [Gear Lever](GEAR-LEVER.md) | Known image, audited manager version, unambiguous original launcher, folder and live inventory | Manager-mediated replacement or removal under review. Reintegrate backups in Gear Lever. |
| Unlinked AppImage | Path in Gear Lever data without a matching original launcher | Inspect the file, restore integration in Gear Lever or review an eligible migration. No in-place changes. |
| Other external integration | Desktop, path and ownership evidence | Retain original manager |
| Package, Flatpak, manual checkout, unknown | Version if reliable, installation identity and original owner where available | Monitor or refer to original manager. No replacement or invented package commands. |
| Verity | Running build's compile-time version, `org.iruixos.verity.desktop`, AppImage and package evidence including `/usr/bin/verity` | [Update and restart](ARCHITECTURE.md#updating-verity) for the verified, running AppImage only. Use the original package manager for native packages. |

**LinkWatch** — `org.iruixos.linkwatch.desktop` and its beta variant, startup and installer code point to `$XDG_DATA_HOME/iruixos-linkwatch[-beta]/linkwatch-launch`. Read a single literal `VERSION` in `linkwatch/core.py` without importing it. Source installs stay manual. The traffic helper is separate. Portable x86-64 requires glibc 2.36, desktop graphics, GLib 2.74+, Fontconfig and Expat. The system-Qt image also needs audited system Python/PySide6 modules. The optimized v3 image needs a capable CPU and glibc 2.44.

**Vocum** — `vocum.desktop`, `/usr/bin/vocum` and the published pacman and RPM metadata identify `vocum`. Read the actual owning package's version and revision, and inspect the binary architecture. For Flatpak, query the user and system installations separately for `com.iruixos.Vocum`, keeping branch and architecture. The system-libraries AppImage stays under Vocum's own updater. The audited 1.2 stable v3 build requires glibc 2.43, NVIDIA CUDA support and PipeWire with WirePlumber. The audited 1.3.0 portable and v3 AppImages, including the signed stable build, require glibc 2.39 and audio support. Stable carries the shared update protocol from Beta 16. Verity keeps the signed edition and checks the public release before offering an install or a version change. Vocum 1.3.0 supports Cadence on the CPU. Temporal requires compatible NVIDIA hardware. The portable image works on baseline x86-64 CPUs, while v3 requires x86-64-v3. Detecting the driver device does not verify GPU capabilities.

**DiskLens** — `assets/disklens.desktop` uses `disklens`. Match known native binaries by hash where available and leave native and extracted trees alone. The managed x86-64 AppImage needs glibc 2.39+, Landlock ABI 3+, seccomp and desktop graphics. Separate administration helper packages are outside Verity's install scope. Verity never enables an admin service or asks for root.

Compatibility checks are conservative. Unknown platform or library details can disable an edition. Discovery is bounded to avoid home-directory crawls. An unrecognized file, custom Flatpak installation root or atypical launcher may require manual review. A user can select a path, but cannot override the publisher or ownership checks.

## Multiple installations

The same policy applies to all four apps. The comparison view shows the discovered paths, editions, versions and available launcher or identical-file hints. A stale version string or a filename containing “beta” cannot overrule a verified digest. Comparing installations never runs them. A filter stored per application restricts tracking to a specific location. It does not move or delete an image, remove a desktop entry, switch an external manager or mark a competing copy safe for replacement. A missing choice requires a new decision. For Verity, the single-copy preference always follows the running instance.

When a copy is running, **Show** requests its existing window. Exact process and desktop integration rules appear in [Running applications](ARCHITECTURE.md#running-applications). An app that stays in the tray after closing its window remains active. **Installation options** distinguishes keeping an existing method from [migration with a shared profile](MIGRATION.md).

Verity remembers the running outer AppImage's digest for this session. Another file is identified as the same build only by a matching digest. If the running outer file disappears and another copy remains, the next scan lists the remaining copy without duplicating the detached process. The session warning asks the user to quit and relaunch. This check grants no installation authority. A launcher's version text cannot identify different bytes.

**Verity** uses the `release-X.Y.Z` stable tag and the x86-64 AppImage. Its SHA-256 must appear in a valid Verity update manifest. A release cannot include a manifest for its own final bytes inside the image. The monitor saves the signed record when it checks the current release. If a newer version is already available on first use, it can also request the running version’s own tag to identify the installed bytes. An expired record can identify a file but cannot approve a target. The new version must have live, valid evidence including its signed inventory, checksum sidecar and GitHub digests. Source builds and older Verity versions cannot act as in-app update clients.

## Older builds

The bundled [publisher records](../resources/manifests) cover 137 signed AppImage targets in 65 manifests, plus six historical targets in two separate signed lists. Detection has broader coverage than version selection. Only a digest in the audited selection set can be chosen as a historical destination. Current authorization, live assets, edition, platform, channel and release status still have to agree. Conflicting records disable that candidate.

| App | Audited version-selection boundary |
| --- | --- |
| LinkWatch | 1.1.1–1.1.2. System Qt or v3 for 1.0.6–1.0.10, 1.1.0 and the audited 1.1.0 betas. Older portable builds had Fontconfig compatibility problems. |
| Vocum | 1.2.3–1.2.4 v3, 1.3.0 stable and Betas 12–16 portable or v3 |
| DiskLens | 1.0.0, audited 1.1.0 betas and release candidates, 1.1.0 revision 2 and 1.1.1. The superseded 1.1.0 revision 1 is absent from the current tag. |

The publisher also approved these **exact pre-updater files** in the signed `verity-compat-v1.json` lists.

- LinkWatch 1.0.0 system Qt, 1.0.2 system Qt, 1.0.2 v3.
- Vocum 1.2.0, 1.2.1 and 1.2.2, all v3.

Each entry was reconciled with the original local release bytes, GitHub asset digest and published checksum. The signed record binds the asset IDs and checksum evidence. Both lists expire **25 June 2027 at 00:00 UTC**. The installer refuses a changed or absent asset and applies the [same transaction safeguards](SECURITY.md) as for newer builds. Historical releases were left intact. Older programs cannot implement newer preferences. See [coordination and holds](COORDINATION.md).

## Adding an integration

Audit the canonical repository, signing identity, version grammar, release packaging, local ownership and minimum runtime first. Add a typed catalog entry, read-only discovery and negative tests before any write adapter. Require independent evidence for each target and a reversible, user-approved transaction. Keep native package operations outside the generic installer. Refresh examples and the compatibility matrix from actual observations.
