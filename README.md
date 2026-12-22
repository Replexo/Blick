<p align="center">
  <img src="data/icons/hicolor/scalable/apps/io.github.Replexo.Blick.svg" width="80" height="80" alt="Blick icon">
</p>

<div align="center">

# Blick

**Photo library, video player and photo editor for Linux**

[![Latest release](https://img.shields.io/github/v/release/Replexo/Blick?label=release)](https://github.com/Replexo/Blick/releases/latest)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-blue)](COPYING.md)
[![GTK 4 and libadwaita](https://img.shields.io/badge/GTK%204-libadwaita-4a86cf)](https://gtk.org)

<img src="data/screenshots/preview.webp" width="800" alt="Blick showing its photo library, map, TV shows and dark style, then editing a photo and trimming a video, on Linux">

</div>

Blick is a photo library, video player and photo and video editor for Linux and GNOME. Browse all your photos and videos by year and month, on a map or in albums, watch your films and shows, and annotate, adjust, crop and trim them, all in one window. It is a fork of [Loupe](https://gitlab.gnome.org/GNOME/loupe), the GNOME image viewer, so browsing stays fast, sandboxed and touch-friendly.

Blick runs on any Linux desktop and comes as a Flatpak, an AppImage, and packages for Debian and Ubuntu, Fedora and Arch Linux.

## Features

- **Photo library:** every photo and video by year, month or day, with albums, favourites, On This Day, screenshots, duplicates and a recycle bin.
- **Map and places:** photos on a world map and grouped by the town they were taken in.
- **Phones and cameras:** import new photos from a connected phone, camera or memory card.
- **Films and TV shows:** your own local video files, shown with posters, seasons and episodes; resume where you stopped, and the next episode plays on its own.
- **Video player:** subtitles, audio tracks, chapters, speed and repeat, in the style of GNOME's video player.
- **Photo editor:** markup with shapes, arrows, text, blur and pixelate; brightness, contrast, highlights, shadows and saturation; crop, straighten and perspective.
- **Video editor:** frame-accurate trimming, mute, rotate and smaller copies, plus Crop, Adjust and Markup.
- **Revert to Original:** undo a saved edit later, with undo and redo across every change.
- **Live text:** select and copy text from any image or paused video, offline.
- **Translated** into Spanish, German, French, Brazilian Portuguese, Russian, Polish and Turkish.

<p align="center">
  <img src="data/screenshots/live-text.webp" width="640" alt="Copying text from a photo of a recipe with Blick live text OCR">
</p>

## Install

On Fedora 43 and newer, from [COPR](https://copr.fedorainfracloud.org/coprs/replexo/blick/), with updates:

```sh
sudo dnf copr enable replexo/blick
sudo dnf install blick
```

On Ubuntu 26.04 and newer, from the [PPA](https://launchpad.net/~replexo/+archive/ubuntu/blick), with updates:

```sh
sudo add-apt-repository ppa:replexo/blick
sudo apt install blick
```

On any Linux with Flatpak, with updates through `flatpak update`:

```sh
flatpak install --user https://replexo.github.io/Blick/io.github.Replexo.Blick.flatpakref
```

Or download the file for your system from the [latest release](https://github.com/Replexo/Blick/releases/latest):

| System | File | Install |
|---|---|---|
| Any Linux (Flatpak) | [`Blick-1.5.2-x86_64.flatpak`](https://github.com/Replexo/Blick/releases/latest/download/Blick-1.5.2-x86_64.flatpak) | `flatpak install --user Blick-1.5.2-x86_64.flatpak` |
| Any Linux (AppImage) | [`Blick-1.5.2-x86_64.AppImage`](https://github.com/Replexo/Blick/releases/latest/download/Blick-1.5.2-x86_64.AppImage) | `chmod +x Blick-1.5.2-x86_64.AppImage`, then run it |
| Ubuntu 25.10 and newer | [`blick_1.5.2_amd64.deb`](https://github.com/Replexo/Blick/releases/latest/download/blick_1.5.2_amd64.deb) | `sudo apt install ./blick_1.5.2_amd64.deb` |
| Fedora 43 and newer | [`blick-1.5.2-1.fc43.x86_64.rpm`](https://github.com/Replexo/Blick/releases/latest/download/blick-1.5.2-1.fc43.x86_64.rpm) | `sudo dnf install ./blick-1.5.2-1.fc43.x86_64.rpm` |
| Arch Linux | [`blick-1.5.2-1-x86_64.pkg.tar.zst`](https://github.com/Replexo/Blick/releases/latest/download/blick-1.5.2-1-x86_64.pkg.tar.zst) | `sudo pacman -U blick-1.5.2-1-x86_64.pkg.tar.zst` |

The Flatpak uses the GNOME 51 runtime, which Flatpak downloads from [Flathub](https://flathub.org/setup) if you don't have it yet. Blick is coming to Flathub itself soon, with automatic updates. You can check your download against `SHA256SUMS` on the release page.

To build it yourself instead, see [Build from source](#build-from-source).

## Keyboard shortcuts

| Key | Action |
|---|---|
| <kbd>E</kbd> | Open the editor |
| <kbd>C</kbd> | Crop |
| <kbd>A</kbd> | Select, move and resize markup |
| <kbd>B</kbd> | Brush |
| <kbd>L</kbd> / <kbd>Shift</kbd>+<kbd>L</kbd> | Line / arrow |
| <kbd>R</kbd> / <kbd>O</kbd> | Rectangle / ellipse |
| <kbd>T</kbd> | Text |
| <kbd>E</kbd> (in the editor) | Eraser |
| <kbd>Shift</kbd> while drawing | Squares, circles and lines at 45° steps |
| <kbd>Shift</kbd> while resizing a crop | Keep its shape |
| <kbd>Ctrl</kbd>+<kbd>Z</kbd> / <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Z</kbd> | Undo / redo |
| <kbd>Ctrl</kbd>+<kbd>S</kbd> / <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>S</kbd> | Replace original / save a copy |
| <kbd>Space</kbd> | Play or pause a video |
| <kbd>←</kbd> / <kbd>→</kbd> | Skip a video back or forward ten seconds |
| <kbd>,</kbd> / <kbd>.</kbd> | Previous / next frame of a video |
| <kbd>M</kbd> / <kbd>F</kbd> | Mute / fullscreen a video |

All shortcuts are listed under **Keyboard Shortcuts** in the main menu.

## Build from source

You need GTK 4.20, libadwaita 1.8, libgweather 4, libseccomp, libheif 1.17, libarchive, the glycin loaders, Tesseract 5 with Leptonica, and Rust 1.93 or newer.

```sh
meson setup builddir
ninja -C builddir
ninja -C builddir install
```

To build and install the Flatpak:

```sh
flatpak-builder --user --install --install-deps-from=flathub build-flatpak build-aux/flatpak/io.github.Replexo.Blick.json
```

To build a development version with its own app ID, so it can sit next to an installed release:

```sh
meson setup builddir -Dprofile=dev -Dapp_id_suffix=.Devel
```


### Privacy and network access

Your photos and videos never leave your computer, and there are no accounts or analytics. Blick goes online only to check GitHub for updates, to load map tiles from OpenStreetMap, and to look up posters and episode names, sending only a film's or show's name; Preferences → Privacy turns the lookups off. To keep the Flatpak offline, run `flatpak override --user --unshare=network io.github.Replexo.Blick`. Once Blick is on Flathub, which handles updates itself, the update check and the network access will be removed.

## Contributing

Bug reports and ideas are welcome in the [issue tracker](https://github.com/Replexo/Blick/issues). See [CONTRIBUTING.md](CONTRIBUTING.md) before opening a pull request.

## Credits

- Based on [Loupe](https://gitlab.gnome.org/GNOME/loupe) by Christopher Davis, Sophie Herold and the GNOME contributors.
- Icons from [MingCute Icons](https://www.mingcute.com/) (Apache-2.0) and [coolicons](https://github.com/krystonschwarze/coolicons) (MIT). See `data/COPYING.mingcute` and `data/COPYING.coolicons`.
- The set of markup tools follows [Gradia](https://github.com/AlexanderVanhee/Gradia).
- Text recognition by [Tesseract](https://github.com/tesseract-ocr/tesseract) (Apache-2.0).
- Translations of the viewer come from the Loupe translators.

## License

Blick is free software, released under the [GNU General Public License, version 3 or later](COPYING.md).
