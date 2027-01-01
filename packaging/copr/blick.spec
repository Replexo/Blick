# Fedora COPR recipe: builds the tagged release from GitHub
Name:           blick
Version:        1.6
Release:        1%{?dist}
Summary:        View and edit images
License:        GPL-3.0-or-later
URL:            https://github.com/Replexo/Blick
Source0:        %{url}/archive/refs/tags/v%{version}.tar.gz#/blick-%{version}.tar.gz

# Cargo downloads the crates while building, so the COPR project needs
# "Enable internet access during builds" switched on
BuildRequires:  git
BuildRequires:  gcc
BuildRequires:  gcc-c++
BuildRequires:  clang
BuildRequires:  pkgconf-pkg-config
BuildRequires:  meson
BuildRequires:  ninja-build
BuildRequires:  gettext
BuildRequires:  itstool
BuildRequires:  desktop-file-utils
BuildRequires:  libappstream-glib
BuildRequires:  cargo
BuildRequires:  rust
BuildRequires:  glib2-devel
BuildRequires:  gtk4-devel
BuildRequires:  libadwaita-devel
BuildRequires:  libshumate-devel
BuildRequires:  libgweather4-devel
BuildRequires:  libseccomp-devel
BuildRequires:  libheif-devel
BuildRequires:  lcms2-devel
BuildRequires:  fontconfig-devel
BuildRequires:  libsoup3-devel
BuildRequires:  libarchive-devel
BuildRequires:  tesseract-devel
BuildRequires:  leptonica-devel
BuildRequires:  gstreamer1-devel
BuildRequires:  gstreamer1-plugins-base-devel

Obsoletes:      glance-viewer
Obsoletes:      glance < 1.2
Requires:       gtk4 >= 4.20
Requires:       libadwaita >= 1.8
Requires:       libshumate
Requires:       glycin-loaders
Requires:       libheif
Requires:       bubblewrap
Requires:       tesseract
Requires:       tesseract-langpack-eng
Requires:       gstreamer1-plugins-base
Requires:       gstreamer1-plugins-good
Requires:       gstreamer1-plugin-gtk4
Recommends:     gstreamer1-plugin-libav
Recommends:     /usr/bin/ffmpeg
Recommends:     LibRaw poppler-glib
Recommends:     tesseract-langpack-spa tesseract-langpack-fra tesseract-langpack-deu
Recommends:     tesseract-langpack-por tesseract-langpack-rus tesseract-langpack-pol
Recommends:     tesseract-langpack-tur

%description
Blick is an image viewer based on GNOME Loupe that adds adjusting,
markup, resizing and text recognition.

%prep
%autosetup -n Blick-%{version}

%build
meson setup build . --prefix=%{_prefix} --buildtype=release -Dupdate_check=true
meson compile -C build

%install
DESTDIR=%{buildroot} meson install -C build
mkdir -p %{buildroot}%{_datadir}/licenses/blick
install -Dm644 ./COPYING.md %{buildroot}%{_datadir}/licenses/blick/COPYING.md
%find_lang blick --with-gnome --all-name

%files -f blick.lang
%{_datadir}/licenses/blick/
%{_bindir}/blick
%{_datadir}/applications/*.desktop
%{_datadir}/metainfo/*.xml
%{_datadir}/icons/hicolor/*/apps/*
%{_datadir}/glib-2.0/schemas/*.xml
%{_datadir}/dbus-1/services/*.service

%changelog
* Thu Nov 12 2026 Replexo <196697396+Replexo@users.noreply.github.com> - 1.2-1
- See https://github.com/Replexo/Blick/releases

* Tue Nov 10 2026 Replexo <196697396+Replexo@users.noreply.github.com> - 1.1-1
- See https://github.com/Replexo/Blick/releases

* Tue Nov 10 2026 Replexo <196697396+Replexo@users.noreply.github.com> - 1.0-1
- See https://github.com/Replexo/Blick/releases
