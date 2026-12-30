# Building and packaging Verity 0.1.3

## Build dependencies

Build on Linux x86-64. Use stable Rust 1.90 or later with Cargo, C++ development tools, Make, pkg-config, CMake, Python 3.11+, binutils and Qt 6.4+ with Core, GUI, Widgets, SVG, Network, DBus and the platform plugins. Match the Qt GUI private headers to that build of Qt. Provide libxcb and its headers for X11 activation, libwayland-client 1.20+, `wayland-scanner` and wayland-protocols (stable xdg-shell and staging xdg-activation). These build dependencies are also required on an X11 build machine. The optional GUI test driver needs Qt Test. Release qualification used Rust 1.101 and Qt 6.4.2 / 6.12.1. Minimum versions are build constraints, not a full compiler test matrix.

- Debian 12 build root — `build-essential`, `pkg-config`, `cmake`, `lld`, `qt6-base-dev`, `qt6-base-private-dev`, `libwayland-dev`, `libwayland-bin`, `libxcb1-dev`, `wayland-protocols`, `qt6-base-dev-tools`, `qmake6`, `qt6-svg-dev`, `qt6-qpa-plugins`, `qt6-wayland`, `qt6-xdgdesktopportal-platformtheme`, `python3`, `desktop-file-utils`, `appstream`. Supply a sufficiently recent Rust toolchain separately.
- Arch — use `base-devel` plus the dependencies and build dependencies in [PKGBUILD.in](../packaging/arch/PKGBUILD.in). For `make check` include rustfmt, Clippy, desktop-file-utils and AppStream.
- Select the Qt 6 qmake executable if multiple versions are installed. Run all development and packaging commands as a regular user. CXX-Qt compiles the native bridge and UI. No QML engine, browser or separate Rust service is required at runtime.

```sh
cargo fetch --locked --target x86_64-unknown-linux-gnu
make build
make test
make check
./target/release/verity --version
```

Use `cargo test --locked -p verity-core` for the headless core. A fresh build needs access to the locked dependencies or an existing Cargo cache. After fetching, `CARGO_NET_OFFLINE=true` keeps Cargo offline. `make check` includes fmt, Clippy, desktop entry and offline AppStream validation.

## Stage without installing

```sh
stage=$(mktemp -d)
make stage DESTDIR="$stage"
"$stage/usr/bin/verity" --version
```

Run `python3 -IB tests/launcher.py` with desktop-file-utils to validate both launcher variants. The optional desktop specification version is omitted for older validators. The AppImage still exposes the application version in `X-AppImage-Version`.

The default prefix is `/usr`. The staging tree includes the executable, desktop entry, scalable and raster icons, AppStream metadata, notices, documentation and a public key. Use a fresh output directory. Override `BINARY` for an existing production binary built elsewhere. The `ui-tests` feature is for test builds only.

## Build the release formats

Build from a reviewed checkout. Keep package outputs and caches outside input directories. The scripts reject existing destinations. Create new directories for a new build.

```sh
out=$(mktemp -d)
make source OUT="$out"
```

The source tarball `verity-0.1.3.tar.gz` and `PKGBUILD` are a pair. The recipe contains the tarball's SHA-256. In a clean Arch build environment, keep the verified files together, inspect the recipe and run `makepkg` with dependencies already available. It runs the core tests. The result is `verity-0.1.3-1-x86_64.pkg.tar.zst`. There is no automatic installation.

Use a clean Debian 12 amd64 build environment for the baseline portable and native builds. Avoid `-march=native`. The Debian and Arch release builds select LLD explicitly. The Rust 1.101 x86-64 toolchain used here includes LLD. On other toolchains ensure `ld.lld` is available. This prevents CXX-Qt from selecting the deprecated gold linker. Install the build tools in the build environment only. Additional tooling includes `squashfs-tools`, `dpkg-dev`, `rpm` with rpmbuild, and OpenSSL 3. Preserve system package copyright files in that environment.

```sh
export RUSTFLAGS="-C link-arg=-fuse-ld=lld"
make build
make appimage OUT="$out"
make packages OUT="$out"
```

- **AppImage** — `Verity-0.1.3-x86_64.AppImage` uses a pinned Type 2 runtime and a compressed AppDir. The builder checks the CPU and libc baseline, copies an explicit Qt plugin set, resolves libraries, records their package owners and embeds the release identity. Glibc, graphics drivers, Fontconfig and Expat remain host components. Use `--appimage-extract-and-run` if the FUSE mount is unavailable. No automatic system integration.
- **DEB** — `verity_0.1.3-1_amd64.deb` declares the Qt 6.4 libraries including the time64 alternatives. Install the appropriate desktop platform plugins.
- **RPM** — `verity-0.1.3-1.x86_64.rpm` uses generated ELF dependencies and the same tested binary. The RPM spec consumes a staged binary tree. On a distribution with different dependency names, check the resolver before installing.
- **Flatpak** — deliberately deferred for Verity. A confined build cannot generally inspect host package ownership, observe running host AppImages, coordinate free-standing executables and replace arbitrary selected user files. Granting blanket home and host execution would undermine the intended sandbox. An eventual monitor-only edition would need its own advertised feature set. Detection of a Vocum Flatpak is implemented independently.

The portable target builds `verity-restart` from the same locked workspace as the GUI, stages it under `usr/libexec`, checks its ELF requirements and binds its SHA-256 to the outer AppImage. Both the launcher identity and the helper binding are inside the publisher-signed bytes. Repackage and sign the entire release if either binary changes. A loose helper beside a native executable has no role. DEB, RPM and Arch packages contain only the desktop program and normal resources. Their upgrade path remains the package manager.

Assemble corresponding sources for the exact packages bundled in the image. `--fetch` retrieves missing files from the locked [source inventory](source-files.tsv). Omit it with a complete local cache. The script reads the embedded package list and checks the source identities, sizes and hashes. A changed baseline requires a reviewed inventory update.

```sh
cache=$(mktemp -d)
python3 -IB packaging/appimage/component_sources.py --out "$out" --cache "$cache" --fetch
python3 -IB packaging/appimage/component_sources.py --out "$out" --cache "$cache" --verify
```

Distribute `Verity-0.1.3-third-party-sources.tar` with the matching AppImage. After changing Rust dependencies, refresh `resources/licenses/rust-notices.txt` with `python3 -IB tools/notices.py` and review the license inventory. [Third-party information](../THIRD_PARTY.md) explains replacement of the dynamically linked Qt libraries.

## Install or remove a native package

These commands are for users who choose a native package on a **mutable** host after [verifying the file](SECURITY.md#verify-a-release). Use only the row that matches your distribution. Review the package manager's proposed changes first. If a dependency or signature policy is unsatisfied, stop and use the portable edition. Never disable a system signature policy.

| Distribution | Install from the folder containing the verified file | Remove |
| --- | --- | --- |
| Arch and compatible pacman systems | `sudo pacman -U ./verity-0.1.3-1-x86_64.pkg.tar.zst` | `sudo pacman -R verity` |
| Compatible Debian or Ubuntu | `sudo apt install ./verity_0.1.3-1_amd64.deb` | `sudo apt remove verity` |
| Compatible Fedora | `sudo dnf install ./verity-0.1.3-1.x86_64.rpm` | `sudo dnf remove verity` |

Never run the GUI as root. Start `verity` or use the application menu. Remove startup entries and unlink applications first when uninstalling. Distribution transactions are performed by the user and the native manager. Verity itself issues no installation commands for these packages. For Bazzite, Silverblue, Kinoite and other image-based systems prefer the user-space AppImage. No system layering is required.

## Release integrity

Keep `Cargo.lock`, the version-specific release header, public key, version, manifests, notes and screenshots in the source archive. Build and test each artifact, verify the source inventory and review loadable plugins. The publisher signs the exact tested image metadata and the complete SHA-256 inventory with Verity's dedicated release identity. Include `updates-v1.json`, `updates-v1.json.sig`, `SHA256SUMS` and `SHA256SUMS.sig` along with the image, sidecar, packages, recipe and sources. Run the [full verifier](SECURITY.md#verify-a-release) on the final folder and check that its image is byte-identical to the tested one. Rebuilds require fresh signatures. A local development build is not a publisher release.
