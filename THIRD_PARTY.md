# Third-party software

Verity's own source is distributed under the [MIT license](LICENSE). Dependencies retain their own copyright and license terms. The official Verity, LinkWatch, Vocum, DiskLens and iruixos artwork identifies its respective project. The animated box control and parts of the portable packaging workflow derive from the MIT-licensed iruixos applications.

## Rust

[Cargo.lock](Cargo.lock) records exact dependency versions and checksums. The [Rust notices](resources/licenses/rust-notices.txt) include build dependencies as well as linked code for the Linux x86-64 target. Identical texts are grouped. A copy is installed at `usr/share/licenses/verity/rust-notices.txt`. The [generator](tools/notices.py) operates on a fetched locked checkout.

## Wayland protocols

The build generates client bindings from the [wlroots layer-shell v1 definition](https://github.com/swaywm/wlr-protocols/blob/master/unstable/wlr-layer-shell-unstable-v1.xml), the [xdg-toplevel-icon v1 definition](https://gitlab.freedesktop.org/wayland/wayland-protocols/-/tree/main/staging/xdg-toplevel-icon), and the system wayland-protocols definitions for xdg-shell and xdg-activation. The first two definitions are included in [protocols](crates/desktop/protocols) for older build hosts. The layer-shell argument named `namespace` is renamed `app_namespace` for C++ compatibility. Wire signatures are unchanged. [Notices](resources/licenses/wayland-protocols.txt) are shipped with the binary packages.

## Qt and portable libraries

Verity dynamically links Qt 6. Native packages use the system libraries. The AppImage contains a selected set of Debian libraries and Qt plugins, with package copyright files in `usr/share/licenses` and package-to-source mapping in `usr/share/doc/verity/PORTABLE-PACKAGES.tsv`. Refer to those files for applicable terms including LGPL licenses. The portable package keeps the host graphics stack, glibc, Fontconfig and Expat external.

Matching source files, including Debian patch sets, are distributed alongside the AppImage as `Verity-0.1.0-third-party-sources.tar`. [Source inventory](docs/source-files.tsv) lists paths, sizes, SHA-256 and retrieval URLs. For Debian sources, extract the tar, then use `dpkg-source -x` on the relevant `.dsc` alongside its listed source parts. Follow the corresponding package's build instructions. [Packaging instructions](docs/PACKAGING.md) describe verification and assembly.

You can replace dynamically linked libraries with compatible modified versions. From a private empty directory, run the verified image with `--appimage-extract`. Replace the corresponding library or plugin in `squashfs-root/usr/lib` or the Qt plugin directory, retaining the ABI and filenames. Run `./squashfs-root/AppRun` to test. You can also rebuild Verity against your own compatible Qt installation. Reverse engineering for debugging modifications to LGPL-covered libraries is permitted. Locally modified builds no longer match the publisher signature.

## AppImage runtime

The pinned x86-64 [Type 2 runtime](https://github.com/AppImage/type2-runtime/commit/fedfad51acc2860b2916a1eef32ba4a500ff31ef) has SHA-256 `617aa77314d57c8b8e4fae9c3f0b35af7b30d5529cb69e98f64f92510ed98a46`. The [runtime notices](packaging/appimage/runtime-licenses) and [source records](resources/licenses/runtime-sources.tsv) accompany the build inputs. The component source archive includes the pinned runtime sources and its listed dependencies. Use the runtime project's build instructions to relink a modified runtime and update the local runtime pin in the package builder before rebuilding. Preserve notices when redistributing.

A local build is independent of the official release. Do not represent modified files as publisher-signed.
