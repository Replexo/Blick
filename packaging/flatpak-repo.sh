#!/bin/sh
# Adds a Flatpak bundle to the signed Flatpak repository on GitHub Pages, so
# `flatpak update` finds new releases:
#
#   packaging/flatpak-repo.sh dist/1.5.1/Blick-1.5.1-x86_64.flatpak
#
# The repository lives on the gh-pages branch, served at
# https://replexo.github.io/Blick/. The script commits there; push the branch
# afterwards with `git push origin gh-pages`.
set -eu
bundle=$(realpath "$1")
key=${BLICK_GPG_KEY:-9DCEBFCDF438111955EA7642081F5C841DA67E37}
url=https://replexo.github.io/Blick/repo/
cd "$(dirname "$0")/.."
pages=$(mktemp -d)
trap 'git worktree remove --force "$pages"' EXIT

if git show-ref -q refs/heads/gh-pages || git fetch -q origin gh-pages:gh-pages 2>/dev/null; then
    git worktree add -q "$pages" gh-pages
else
    git worktree add -q --orphan -b gh-pages "$pages"
fi

[ -d "$pages/repo" ] || ostree init --mode=archive-z2 --repo="$pages/repo"
# Git keeps no empty folders, which ostree needs
mkdir -p "$pages/repo/refs/remotes" "$pages/repo/refs/mirrors" "$pages/repo/tmp" "$pages/repo/extensions"
flatpak build-import-bundle --gpg-sign="$key" "$pages/repo" "$bundle"
flatpak build-update-repo --gpg-sign="$key" --generate-static-deltas --prune \
    --prune-depth=2 --title=Blick "$pages/repo"

gpgkey=$(gpg --export "$key" | base64 -w0)
cat > "$pages/blick.flatpakrepo" <<EOF
[Flatpak Repo]
Title=Blick
Url=$url
Homepage=https://github.com/Replexo/Blick
Comment=Blick, a photo and video library and editor
Icon=https://raw.githubusercontent.com/Replexo/Blick/main/data/icons/hicolor/scalable/apps/io.github.Replexo.Blick.svg
GPGKey=$gpgkey
EOF
cat > "$pages/io.github.Replexo.Blick.flatpakref" <<EOF
[Flatpak Ref]
Name=io.github.Replexo.Blick
Branch=master
Title=Blick
Url=$url
SuggestRemoteName=blick
RuntimeRepo=https://dl.flathub.org/repo/flathub.flatpakrepo
IsRuntime=false
GPGKey=$gpgkey
EOF
# Served as plain files, without Jekyll
touch "$pages/.nojekyll"

git -C "$pages" add -A
git -C "$pages" commit -q -m "Flatpak repository: $(basename "$bundle")"
echo "Committed to gh-pages; push it with: git push origin gh-pages"
