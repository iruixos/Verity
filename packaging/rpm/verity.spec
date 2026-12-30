# Binary repack of the separately built, tested Linux x86-64 release.
Name:           verity
Version:        @VERSION@
Release:        1
Summary:        Tray utility for iruixos application releases
License:        MIT
URL:            https://iruixos.com
Source0:        verity-%{version}-linux-x86_64.tar.gz
ExclusiveArch:  x86_64
Requires:       xdg-utils
Requires:       hicolor-icon-theme
Recommends:     qt6-qtwayland
# Keep the tested binary identical to the Debian package.
%global debug_package %{nil}
%global __os_install_post %{nil}
%global _build_id_links none

%description
Monitor releases for LinkWatch, Vocum, DiskLens and Verity.
Review compatible AppImage installations and updates from the tray.
Verity leaves system packages under package-manager control.

%prep
%setup -q -n verity-%{version}-linux-x86_64

%build

%install
mkdir -p %{buildroot}
cp -a usr %{buildroot}/

%check
%{buildroot}/usr/bin/verity --version

%files
/usr/bin/verity
/usr/share/applications/org.iruixos.verity.desktop
/usr/share/metainfo/org.iruixos.verity.metainfo.xml
/usr/share/icons/hicolor/*/apps/org.iruixos.verity.*
%license /usr/share/licenses/verity
%doc /usr/share/doc/verity
/usr/share/verity
