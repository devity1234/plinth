#!/usr/bin/env bash
# Installs Plinth on Fedora, or updates it. Run as yourself; it asks for your password once.
set -euo pipefail

FROM="@FROM@"
SHA256="@SHA256@"

main() {
  if [ "$(id -u)" = 0 ] && [ -z "${PLINTH_AS_ROOT:-}" ]; then
    echo "Run this without sudo. It asks for your password when it needs it."; exit 1
  fi
  if [ ! -r /etc/fedora-release ] || ! command -v dnf >/dev/null; then
    echo "This is the Fedora version of Plinth. It needs Fedora Workstation, KDE or another edition with dnf."; exit 1
  fi
  if [ "$(uname -m)" != x86_64 ]; then
    echo "Plinth for Fedora needs a 64-bit Intel or AMD computer. This one is $(uname -m)."; exit 1
  fi

  tmp=$(mktemp -d)
  trap 'rm -rf "$tmp"' EXIT
  # Fedora's installer runs as another user and has to be able to read it.
  chmod 755 "$tmp"
  echo "Downloading Plinth"
  curl -fL --retry 3 --progress-bar -o "$tmp/plinth.rpm" "$FROM/plinth.rpm"
  if ! echo "$SHA256  $tmp/plinth.rpm" | sha256sum -c --quiet; then
    echo "The download was damaged on the way. Run the line again."; exit 1
  fi

  echo "Installing. Fedora asks for your password."
  # Checked above, so Fedora does not need to know who signed this one file. Everything else is still checked.
  sudo dnf install -y --setopt=localpkg_gpgcheck=0 "$tmp/plinth.rpm"
  # Blender sculpts figures. Plinth works without it, so a problem here does not stop anything.
  command -v blender >/dev/null || sudo dnf install -y blender || echo "Blender could not be installed. Plinth still makes parts, just no sculpted figures."

  echo
  echo "Plinth is ready. Find it in your apps, or run: plinth"
  if [ -n "${WAYLAND_DISPLAY:-}${DISPLAY:-}" ] && [ -z "${PLINTH_NO_START:-}" ]; then
    setsid -f plinth >/dev/null 2>&1 </dev/null || true
  fi
}
# Nothing runs until the whole script has arrived.
main
