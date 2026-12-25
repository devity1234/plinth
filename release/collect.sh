#!/usr/bin/env bash
# Gives the built apps names that never change, so links to the newest version keep working.
# Usage: release/collect.sh <folder with everything built> <version tag> <owner/repo>
set -euo pipefail
from=$1; tag=$2; repo=$3; out=dist-release; version=${tag#v}
mkdir -p "$out"
take() {
  # Exactly one file, and of this version: a leftover from an older build must never be published.
  mapfile -t found < <(find "$from" -type f -name "$1")
  [ "${#found[@]}" = 1 ] || { echo "Expected one $1, found ${#found[@]}: ${found[*]:-}"; exit 1; }
  cp -v "${found[0]}" "$out/$2"
}
take "Plinth_${version}_*-setup.exe" Plinth-Windows-Setup.exe
take "Plinth_${version}_*.msi" Plinth-Windows.msi
take "Plinth_${version}_*.dmg" Plinth-Mac.dmg
take "Plinth_${version}_*.AppImage" Plinth-Linux.AppImage
take "Plinth_${version}_*.deb" Plinth-Linux-Ubuntu-Debian.deb
take "Plinth-${version}-*.rpm" Plinth-Linux-Fedora.rpm
take "Plinth-Android.apk" Plinth-Android.apk
take "Plinth-iPhone-unsigned.ipa" Plinth-iPhone-unsigned.ipa
take "Plinth.app.tar.gz" Plinth-Mac-Update.tar.gz
python3 release/latest.py "$from" "$version" "https://github.com/$repo/releases/download/$tag" "$out/latest.json" names
(cd extension && zip -qr "../$out/Plinth-Browser-Extension.zip" .)
sed -e "s|@FROM@|https://github.com/$repo/releases/download/$tag/Plinth-Linux-Fedora.rpm|" \
    -e "s|@SHA256@|$(sha256sum "$out/Plinth-Linux-Fedora.rpm" | cut -d' ' -f1)|" fedora/install.sh > "$out/install-fedora.sh"
(cd "$out" && sha256sum -- * > SHA256SUMS.txt && cat SHA256SUMS.txt)
