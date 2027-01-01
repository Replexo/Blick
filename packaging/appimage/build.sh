#!/bin/sh
# Builds dist/Blick-<version>-<arch>.AppImage inside the arch image
#
# The AppImage carries everything it runs on, the C library included, so it
# starts on any Linux system, also older ones. quick-sharun from the Anylinux
# AppImages project finds and bundles the libraries:
# https://github.com/pkgforge-dev/Anylinux-AppImages
#
# Needs the Arch package of the same version in dist/, from arch/build.sh.
set -eu
cd /src
version=$(sed -n "s/^  version: '\(.*\)',/\1/p" meson.build)
arch=$(uname -m)

pacman -Syu --noconfirm --needed wget patchelf binutils strace xorg-server-xvfb librsvg gst-libav gst-plugins-bad-libs \
    libraw poppler-glib \
    tesseract-data-spa tesseract-data-fra tesseract-data-deu tesseract-data-por \
    tesseract-data-rus tesseract-data-pol tesseract-data-tur
pacman -U --noconfirm "$(ls /src/dist/blick-"$version"-*-"$arch".pkg.tar.zst | head -1)"

# Slimmed-down Mesa from the same project, after all other installs so
# pacman does not replace it; full Mesa pulls in LLVM
anylinux=aa92aa9f1b79435788fc075ddd783e796f80b530
wget -q "https://raw.githubusercontent.com/pkgforge-dev/Anylinux-AppImages/$anylinux/useful-tools/get-debloated-pkgs.sh" \
    -O /tmp/get-debloated-pkgs.sh
echo "d215f7676785f1a1bb8784e69085d66c1df81488ef31f1ba7198325a5be05130  /tmp/get-debloated-pkgs.sh" | sha256sum -c
sh /tmp/get-debloated-pkgs.sh --add-mesa --prefer-nano

work=/tmp/appimage
rm -rf "$work"
mkdir -p "$work"
cd "$work"

# File managers and the AppImage catalog need a PNG icon
rsvg-convert -w 256 -h 256 /usr/share/icons/hicolor/scalable/apps/io.github.Replexo.Blick.svg \
    -o "$work/io.github.Replexo.Blick.png"

# A fixed version, checked against its checksum
wget -q "https://raw.githubusercontent.com/pkgforge-dev/Anylinux-AppImages/$anylinux/useful-tools/quick-sharun.sh" \
    -O quick-sharun
echo "5dc2d685ffadefd4c17f5ab40da5432e99dd7b0fd85aa3dcee32aca331bcc126  quick-sharun" | sha256sum -c
chmod +x quick-sharun

export ARCH="$arch"
export ICON="$work/io.github.Replexo.Blick.png"
export DESKTOP=/usr/share/applications/io.github.Replexo.Blick.desktop
export OUTNAME="Blick-$version-$arch.AppImage"
export OUTPATH=/src/dist
export UPINFO="gh-releases-zsync|Replexo|Blick|latest|Blick-*$arch.AppImage.zsync"
export DEPLOY_GTK=1 DEPLOY_GSTREAMER=1 DEPLOY_GLYCIN=1
# LibRaw and Poppler are only loaded for RAW photos and PDF files, so they
# are named here
./quick-sharun /usr/bin/blick /usr/bin/bwrap \
    /usr/lib/libraw_r.so.* /usr/lib/libpoppler-glib.so.*

# Language data for text recognition, found through TESSDATA_PREFIX
# Blick reads text with Tesseract's neural network only. The data files also
# hold the older engine, five times the size, so just the parts for the
# network are kept. The orientation data (osd) is for the older engine too.
rm -f AppDir/share/tessdata/*.traineddata
mkdir -p AppDir/share/tessdata
for lang in eng spa fra deu por rus pol tur; do
    parts=$(mktemp -d)
    combine_tessdata -u "/usr/share/tessdata/$lang.traineddata" "$parts/$lang."
    find "$parts" -type f ! -name '*.lstm*' ! -name '*.version' \
        ! -name '*.config' ! -name '*.unicharambigs' -delete
    combine_tessdata "$parts/$lang."
    mv "$parts/$lang.traineddata" AppDir/share/tessdata/
    rm -r "$parts"
done
echo 'TESSDATA_PREFIX=${SHARUN_DIR}/share/tessdata' >> AppDir/.env

# Place names for photos with GPS data. libgweather looks for its database
# at a fixed system path and aborts if it is missing, so it is bundled and
# pointed to here.
mkdir -p AppDir/share/gweather-locations
cp /usr/lib/gweather-locations/Locations.bin AppDir/share/gweather-locations/
echo 'LIBGWEATHER_LOCATIONS_PATH=${SHARUN_DIR}/share/gweather-locations/Locations.bin' >> AppDir/.env

# Keep a laptop's NVIDIA card asleep: GStreamer's NVIDIA plugins probe CUDA
# when the plugins are scanned, and GTK's Vulkan renderer opens every GPU.
# OpenGL draws on the default one, the built-in GPU on such laptops.
find AppDir \( -name 'libgstnvcodec.so' -o -name 'libgstcuda*.so' -o -name 'libgstvulkan.so' \) -print -delete
echo 'GSK_RENDERER=gl' >> AppDir/.env
# Files for translating programs, not for running them
rm -rf AppDir/share/gettext

# There is no D-Bus service to start an AppImage, and launchers that copy
# the desktop file would try one
sed -i '/^DBusActivatable=/d' AppDir/*.desktop

# Packed as SquashFS by upstream appimagetool with the official runtime:
# the AppImage catalog and most desktop tools read only SquashFS, while
# quick-sharun's own packer makes DwarFS. Both are fixed versions, checked
# against their checksums.
case "$arch" in
    x86_64)
        tool_sum=ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
        runtime_sum=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d ;;
    aarch64)
        tool_sum=f0837e7448a0c1e4e650a93bb3e85802546e60654ef287576f46c71c126a9158
        runtime_sum=00cbdfcf917cc6c0ff6d3347d59e0ca1f7f45a6df1a428a0d6d8a78664d87444 ;;
    *) echo "No appimagetool for $arch" >&2; exit 1 ;;
esac
wget -q "https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-$arch.AppImage" -O appimagetool
echo "$tool_sum  appimagetool" | sha256sum -c
wget -q "https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-$arch" -O runtime
echo "$runtime_sum  runtime" | sha256sum -c
chmod +x appimagetool
mkdir -p "$OUTPATH"
# No FUSE in the container: the tool unpacks itself and runs
# The strongest compression takes longer to pack but unpacks as fast. Larger
# blocks would be smaller still, but slow down the launch.
APPIMAGE_EXTRACT_AND_RUN=1 ./appimagetool --runtime-file runtime -u "$UPINFO" \
    --mksquashfs-opt=-Xcompression-level --mksquashfs-opt=22 \
    AppDir "$OUTPATH/$OUTNAME"
# The .zsync for delta updates lands next to the tool
mv ./*.zsync "$OUTPATH"/
