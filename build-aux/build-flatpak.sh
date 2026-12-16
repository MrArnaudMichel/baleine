#!/bin/sh
# Build Baleine as a Flatpak, install it for the current user and write
# baleine.flatpak (a single-file bundle that can be shared).
#
#   build-aux/build-flatpak.sh            build + install + bundle
#   build-aux/build-flatpak.sh --no-install
set -eu
cd "$(dirname "$0")/.."

MANIFEST=build-aux/fr.arnaudmichel.baleine.json
APP_ID=fr.arnaudmichel.baleine
JOBS="${JOBS:-$(( $(nproc) / 2 > 0 ? $(nproc) / 2 : 1 ))}"

# Runtime, SDK and Rust extension from Flathub (no-op when already present).
flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
flatpak install --user --noninteractive flathub \
    org.gnome.Platform//51 org.gnome.Sdk//51 org.freedesktop.Sdk.Extension.rust-stable//26.08

INSTALL=--install
[ "${1:-}" = "--no-install" ] && INSTALL=

flatpak-builder --user $INSTALL --force-clean --ccache --jobs="$JOBS" \
    --state-dir=.flatpak-builder --repo=repo build-dir "$MANIFEST"
flatpak build-bundle repo baleine.flatpak "$APP_ID"
echo "Bundle written to $(pwd)/baleine.flatpak"
[ -n "$INSTALL" ] && echo "Run it with: flatpak run $APP_ID"
