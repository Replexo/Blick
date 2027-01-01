# Blick for Nix, built like nixpkgs builds Loupe, which it is forked from
{
  lib,
  stdenv,
  rustPlatform,
  cargo,
  rustc,
  meson,
  ninja,
  pkg-config,
  gettext,
  itstool,
  desktop-file-utils,
  appstream,
  wrapGAppsHook4,
  glib,
  gtk4,
  libadwaita,
  libshumate,
  libgweather,
  libseccomp,
  libheif,
  lcms2,
  fontconfig,
  libsoup_3,
  libarchive,
  tesseract,
  leptonica,
  libraw,
  poppler,
  gst_all_1,
  glycin-loaders,
  bubblewrap,
  src,
  version,
}:

stdenv.mkDerivation {
  pname = "blick";
  inherit version src;

  cargoDeps = rustPlatform.importCargoLock {
    lockFile = src + "/Cargo.lock";
  };

  nativeBuildInputs = [
    cargo
    rustc
    rustPlatform.cargoSetupHook
    # Tesseract and Leptonica bindings are generated with clang
    rustPlatform.bindgenHook
    meson
    ninja
    pkg-config
    gettext
    itstool
    desktop-file-utils
    appstream
    wrapGAppsHook4
  ];

  buildInputs = [
    glib
    gtk4
    libadwaita
    libshumate
    libgweather
    libseccomp
    libheif
    lcms2
    fontconfig
    libsoup_3
    libarchive
    tesseract
    leptonica
    gst_all_1.gstreamer
    gst_all_1.gst-plugins-base
    gst_all_1.gst-plugins-good
    gst_all_1.gst-plugins-bad
    gst_all_1.gst-libav
  ];

  # Nix updates the app, so it doesn't look for new releases itself
  mesonFlags = [ "-Dupdate_check=false" ];

  preFixup = ''
    gappsWrapperArgs+=(
      # Image loaders run sandboxed with bubblewrap
      --prefix XDG_DATA_DIRS : "${glycin-loaders}/share"
      --prefix PATH : "${lib.makeBinPath [ bubblewrap ]}"
      # Language data for text recognition
      --set-default TESSDATA_PREFIX "${tesseract}/share/tessdata"
      # Loaded when a RAW photo or a PDF file is opened
      --prefix LD_LIBRARY_PATH : "${lib.makeLibraryPath [ libraw poppler ]}"
    )
  '';

  meta = {
    description = "Photo and video viewer and editor with a library, based on GNOME's Loupe";
    homepage = "https://github.com/Replexo/Blick";
    license = lib.licenses.gpl3Plus;
    mainProgram = "blick";
    platforms = lib.platforms.linux;
  };
}
