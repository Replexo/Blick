# Release packages

```sh
./packaging/build.sh              # all of them
./packaging/build.sh deb appimage # some of them
```

Packages land in `dist/`, with a `SHA256SUMS` file that the update checker uses to verify downloads. Upload both to the GitHub release.

| Package | Built in | Recipe |
|---|---|---|
| `.deb` | Docker, Ubuntu 25.10 | `deb/` |
| `.rpm` | Docker, Fedora 43 | `rpm/` |
| `.pkg.tar.zst` | Docker, Arch Linux | `arch/` |
| `.AppImage` | Docker, Arch Linux, with quick-sharun and appimagetool | `appimage/` |

The Docker images are built on the first run and cached; Cargo downloads are kept in `packaging/.cargo-cache`. The deb, rpm and AppImage are built with the update checker on. The Arch package keeps it off, since pacman updates it.

The AppImage bundles every library it needs, the C library included, with [quick-sharun](https://github.com/pkgforge-dev/Anylinux-AppImages), so it runs on older systems too. It is built from the Arch package, so build `arch` before `appimage`. It is packed as SquashFS with upstream [appimagetool](https://github.com/AppImage/appimagetool) and the official runtime, since the AppImage catalog and most desktop tools can't read DwarFS.

Nix users build and run it from the flake at the top of the repository, which follows nixpkgs' recipe for Loupe; the recipe is `nix/package.nix`, and the update checker stays off since Nix updates it:

```sh
nix run github:Replexo/Blick
nix profile install github:Replexo/Blick
```

The Flatpak bundle is built from `build-aux/flatpak/io.github.Replexo.Blick.json`. `flatpak-repo.sh` adds each new bundle to the signed Flatpak repository on the gh-pages branch, which GitHub Pages serves for `flatpak update`. Keep the update checker off in the Flathub manifest: Flathub doesn't allow apps to update themselves.

The Ubuntu PPA gets each tagged release with `ppa/upload.sh VERSION "summary"`, which vendors the crates, builds a signed source package per Ubuntu release in Docker and uploads it to Launchpad. Fedora's COPR builds `copr/blick.spec` from the tag on GitHub.
