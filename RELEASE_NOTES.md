![Verity 0.1.5](https://raw.githubusercontent.com/iruixos/Verity/release-0.1.5/docs/readme-header-0.1.5.png)

# Verity 0.1.5

Stable · `release-0.1.5` · Linux x86-64

## Share update settings with Vocum 1.3.0

Verity now recognises the stable [Vocum 1.3.0 release](https://github.com/iruixos/Vocum/releases/tag/release-1.3.0) as a partner for shared update checks. You can change the release channel, schedule or pause in either app. Verity handles scheduled checks while the link is active. Installing an update still needs your approval.

To link a compatible AppImage, open **Settings → Release channels and installations**, expand **Vocum** and choose **Link settings…**. Review the proposed choices and confirm. If you already linked Beta 16, that link carries over.

## Moving from the beta

- Open **Applications → Vocum** and check the installation path. Quit Vocum, including its tray process, before approving an update. Eligible portable and v3 AppImages keep their edition.
- Moving from a linked beta to stable through Verity switches shared checks back to **Stable**. You can opt into previews again. Vocum keeps separate stable and beta profiles. Check your microphone, processing and startup choices the first time you open stable.
- Gear Lever treats **Vocum Beta** and **Vocum** as different apps. Review those entries separately in Gear Lever. The system-libraries AppImage uses Vocum’s own updater. Native packages and Flatpaks stay with their package manager.

## Choosing a specific version

**Choose version…** now includes Vocum 1.3.0 for eligible portable and v3 installations with current publisher verification. A manual choice stays on hold until you select **Resume updates** on that copy. Back up your data before downgrading.

Verity also recognises all three signed Vocum 1.3.0 AppImages and the previous Verity 0.1.4 AppImage offline. Downloads still require a fresh release check.

## Installing or updating Verity

- **0.1.2 through 0.1.4 AppImage** — Choose **Check now**, then **Review** beside Verity. On eligible copies, confirm **Update and restart**.
- **Earlier or externally managed installations** — Quit Verity. Replace the AppImage through its original installer or use the package manager that owns it.
- **First installation** — Download `Verity-0.1.5-x86_64.AppImage`, `SHA256SUMS` and `SHA256SUMS.sig`. Verify the signature and checksum before running the AppImage.

[Installation](https://github.com/iruixos/Verity/blob/release-0.1.5/README.md#get-started) · [Verification](https://github.com/iruixos/Verity/blob/release-0.1.5/docs/SECURITY.md#verify-a-release) · [Shared settings](https://github.com/iruixos/Verity/blob/release-0.1.5/docs/COORDINATION.md) · [Compatibility](https://github.com/iruixos/Verity/blob/release-0.1.5/docs/COMPATIBILITY.md)
