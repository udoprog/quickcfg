#!/bin/sh
# Installs the latest prebuilt quickcfg (`qc`) into ${QUICKCFG_INSTALL_DIR:-$HOME/.local/bin}.
#
#   curl -fsSL https://udoprog.github.io/quickcfg/install.sh | sh
#
# QUICKCFG_VERSION pins a release (its tag, e.g. 0.6.3) instead of the latest.
# Windows is not supported by this script; download the zip from the releases
# or run `cargo install quickcfg`.

set -eu

repo="udoprog/quickcfg"
api="https://api.github.com/repos/$repo/releases"

say() {
    printf '%s\n' "quickcfg-install: $*"
}

die() {
    printf '%s\n' "quickcfg-install: error: $*" >&2
    exit 1
}

# Prints the <arch>-<os> pair for this machine, or fails.
detect_platform() {
    os=$(uname -s)
    machine=$(uname -m)

    case "$os" in
    Linux) os=linux ;;
    Darwin) os=macos ;;
    MINGW* | MSYS* | CYGWIN*) die "this script does not support Windows; use the zip from https://github.com/$repo/releases or cargo install quickcfg" ;;
    *) die "no prebuilt qc for $machine-$os" ;;
    esac

    case "$machine" in
    x86_64 | amd64) arch=x86_64 ;;
    aarch64 | arm64) arch=aarch64 ;;
    *) die "no prebuilt qc for $machine-$os" ;;
    esac

    # The platforms releases are built for.
    case "$arch-$os" in
    x86_64-linux | aarch64-macos) ;;
    *) die "no prebuilt qc for $arch-$os" ;;
    esac

    printf '%s\n' "$arch-$os"
}

# Reads a URL to stdout, or to the file given as the second argument.
fetch() {
    if command -v curl >/dev/null 2>&1; then
        if [ $# -gt 1 ]; then
            curl -fsSL -o "$2" "$1"
        else
            curl -fsSL "$1"
        fi
    elif command -v wget >/dev/null 2>&1; then
        if [ $# -gt 1 ]; then
            wget -q -O "$2" "$1"
        else
            wget -q -O - "$1"
        fi
    else
        die "need curl or wget"
    fi
}

# Picks the download URL ending in -<platform>.tar.gz from release JSON on stdin.
pick_asset() {
    grep -o '"browser_download_url": *"[^"]*"' |
        sed 's/^[^:]*: *"//; s/"$//' |
        grep -e "-$1\\.tar\\.gz\$" |
        head -n 1
}

# main
command -v tar >/dev/null 2>&1 || die "need tar"

platform=$(detect_platform)
dir=${QUICKCFG_INSTALL_DIR:-$HOME/.local/bin}

if [ -n "${QUICKCFG_VERSION:-}" ]; then
    release_url="$api/tags/$QUICKCFG_VERSION"
else
    release_url="$api/latest"
fi

say "looking up release ${QUICKCFG_VERSION:-latest}"
release=$(fetch "$release_url") || die "could not read $release_url"
url=$(printf '%s\n' "$release" | pick_asset "$platform") || true
[ -n "$url" ] || die "no prebuilt qc for $platform in release ${QUICKCFG_VERSION:-latest}"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT INT TERM

say "downloading $url"
fetch "$url" "$tmp/qc.tar.gz" || die "download failed"
tar -xzf "$tmp/qc.tar.gz" -C "$tmp" qc || die "archive has no qc binary"

mkdir -p "$dir"
mv "$tmp/qc" "$dir/qc"
chmod +x "$dir/qc"
say "installed $dir/qc"

case ":$PATH:" in
*":$dir:"*) ;;
*) say "warning: $dir is not on your PATH; add it to your shell profile" ;;
esac
