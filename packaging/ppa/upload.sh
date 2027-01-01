#!/bin/sh
# Uploads a tagged release to the Launchpad PPA ppa:replexo/blick:
#
#   packaging/ppa/upload.sh 1.5 "Short summary of the release"
#
# Makes a source tree from the tag vVERSION with the Rust crates vendored,
# since Launchpad builds offline, then a signed source package for each
# Ubuntu release below, built and uploaded in an Ubuntu container. Bump
# UPLOAD to upload the same version again after a fix to the packaging;
# DRY_RUN=1 builds the source packages without uploading them.
set -eu
version=$1
summary=$2
upload=${UPLOAD:-1}
key=${BLICK_GPG_KEY:-9DCEBFCDF438111955EA7642081F5C841DA67E37}
# The address Ubuntu packages must name, taken from the signing key
email=$(gpg --list-keys --with-colons "$key" | sed -n '/^uid:/{s/.*<\([^>]*\)>.*/\1/p;q}')
[ -n "$email" ] || { echo "No address on the signing key $key" >&2; exit 1; }
# Ubuntu release and the Rust version its blick builds with
series="resolute:1.93 stonking:1.95"

cd "$(dirname "$0")/../.."
work=$(mktemp -d)
trap 'shred -u "$work/signkey.asc" 2>/dev/null; rm -rf "$work"' EXIT

mkdir "$work/blick-$version"
git archive "v$version" | tar -x -C "$work/blick-$version"
(cd "$work/blick-$version" && mkdir .cargo &&
    cargo vendor --locked --versioned-dirs vendor > .cargo/config.toml)
cp -a packaging/ppa/debian "$work/debian"
gpg --batch --export-secret-keys --armor "$key" > "$work/signkey.asc"
chmod 600 "$work/signkey.asc"

cat > "$work/build.sh" <<EOF
#!/bin/sh
set -eu
export DEBIAN_FRONTEND=noninteractive GNUPGHOME=/tmp/gnupg
apt-get update -qq
apt-get install -y -qq --no-install-recommends devscripts debhelper dpkg-dev \
    gnupg dput-ng python3-distro-info xz-utils ca-certificates >/dev/null
mkdir -m700 -p \$GNUPGHOME && gpg --batch --quiet --import /work/signkey.asc
cd /work
tar --sort=name --owner=0 --group=0 --numeric-owner \
    -cJf blick_$version.orig.tar.xz blick-$version
for pair in $series; do
    series=\${pair%:*}; rust=\${pair#*:}; v=$version-1~ppa$upload~\${series}1
    rm -rf src && cp -a blick-$version src && cp -a debian src/debian
    cd src/debian
    sed "s/@RUST@/\$rust/g; s/@EMAIL@/$email/" control.in > control
    sed "s/@RUST@/\$rust/g" rules.in > rules
    rm control.in rules.in && chmod +x rules
    cat > changelog <<CL
blick (\$v) \$series; urgency=medium

  * $summary

 -- Replexo <$email>  \$(date -R)
CL
    cd ..
    dpkg-buildpackage -S -sa -d -us -uc -i -I >/dev/null 2>&1
    cd ..
    debsign -k$key blick_\${v}_source.changes >/dev/null
    if [ -n "${DRY_RUN:-}" ]; then ls -l blick_\${v}*; else
        dput -u ppa:replexo/blick blick_\${v}_source.changes 2>&1 | grep -E "Uploading|rror"
    fi
done
EOF
docker run --rm -v "$work:/work" ubuntu:26.04 sh /work/build.sh
