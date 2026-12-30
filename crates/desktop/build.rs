use cxx_qt_build::CxxQtBuilder;

use std::path::{Path, PathBuf};
use std::process::Command;

// Generate private client interfaces. The compositor is probed at runtime.
// xdg-shell supplies the popup type referenced by the layer-shell protocol.
fn wayland(out: &Path) {
    let dir = Command::new("pkg-config")
        .args(["--variable=pkgdatadir", "wayland-protocols"])
        .output()
        .expect("pkg-config is required");
    assert!(dir.status.success(), "install wayland-protocols");
    let protocols = Path::new(std::str::from_utf8(&dir.stdout).unwrap().trim());
    let mut c = cc::Build::new();
    for xml in [
        protocols.join("stable/xdg-shell/xdg-shell.xml"),
        protocols.join("staging/xdg-activation/xdg-activation-v1.xml"),
        PathBuf::from("protocols/wlr-layer-shell-unstable-v1.xml"),
        PathBuf::from("protocols/xdg-toplevel-icon-v1.xml"),
    ] {
        println!("cargo:rerun-if-changed={}", xml.display());
        let name = xml.file_stem().unwrap().to_string_lossy();
        for (option, ext) in [("client-header", "h"), ("private-code", "c")] {
            let dest = out.join(format!("{name}.{ext}"));
            let status = Command::new("wayland-scanner")
                .arg(option)
                .arg(&xml)
                .arg(&dest)
                .status()
                .expect("wayland-scanner is required");
            assert!(status.success(), "failed to generate {name}.{ext}");
            if ext == "c" {
                c.file(dest);
            }
        }
    }
    c.cargo_metadata(false).compile("verity_wayland");
}

fn main() {
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    wayland(&out);
    // Qt 6.4 has no public way to obtain a widget's wl_surface. Keep the
    // version-matched QPA include confined to the Wayland adapter.
    let installation = qt_build_utils::QtBuild::new(vec!["Gui".to_owned()]).expect("Qt 6");
    let version = installation.version().to_string();
    let gui = installation
        .include_paths()
        .into_iter()
        .flat_map(|base| [base.join("QtGui"), base])
        .map(|p| p.join(&version).join("QtGui"))
        .find(|p| p.join("qpa/qplatformnativeinterface.h").is_file())
        .expect("install the private Qt 6 base development headers");
    for dir in [
        "ui",
        "src",
        "ui.qrc",
        "../../resources",
        "../../LICENSE",
        "../../CHANGELOG.md",
    ] {
        println!("cargo:rerun-if-changed={dir}");
    }
    let mut qt = CxxQtBuilder::new()
        .file("src/main.rs")
        .qt_module("Widgets")
        .qt_module("Gui")
        .qt_module("Svg")
        .qt_module("DBus")
        .qt_module("Network")
        .include_dir("ui")
        .include_dir(&out)
        .include_dir(gui)
        .qrc("ui.qrc")
        .cpp_files([
            "ui/shell.h",
            "ui/anchor.cpp",
            "ui/notifier.h",
            "ui/notifier.cpp",
            "ui/shell.cpp",
            "ui/activity.cpp",
            "ui/theme.cpp",
            "ui/views.cpp",
            "ui/dialogs.cpp",
            "ui/brandcredit.cpp",
        ]);
    if cfg!(feature = "ui-tests") {
        // SAFETY: a private preprocessor flag only selects the test driver.
        qt = unsafe {
            qt.qt_module("Test")
                .cpp_file("ui/driver.cpp")
                .cc_builder(|cc| {
                    cc.define("VERITY_UI_TESTS", None)
                        .define("QT_GUI_LIB", None)
                        .define("QT_WIDGETS_LIB", None);
                })
        };
    }
    qt.build();
    // Keep the generated protocol definitions after the C++ consumers for
    // one-pass linkers, including the reference Debian toolchain.
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=verity_wayland");
    println!("cargo:rustc-link-lib=wayland-client");
    println!("cargo:rustc-link-lib=xcb");
}
