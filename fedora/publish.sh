#!/usr/bin/env bash
# Puts the finished Fedora app behind the unlisted link. Only the app, never the code.
# Usage: fedora/publish.sh <gist id> <plinth.rpm that passed the Fedora test>
set -euo pipefail
id=$1; rpm=$(realpath "$2"); here=$(cd "$(dirname "$0")" && pwd)
owner=$(gh api "gists/$id" --jq .owner.login)
[ "$(gh api "gists/$id" --jq .public)" = false ] || { echo "That link is public. Use a secret gist."; exit 1; }
from="https://gist.githubusercontent.com/$owner/$id/raw"
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
git clone -q "https://gist.github.com/$id.git" "$tmp/g"; cd "$tmp/g"
cp "$rpm" plinth.rpm
sed -e "s|@FROM@|$from/plinth.rpm|" -e "s|@SHA256@|$(sha256sum plinth.rpm | cut -d' ' -f1)|" "$here/install.sh" > install.sh
sed "s|@FROM@|$from|" "$here/page.md" > README.md
git add -A
git -c user.name="$owner" -c user.email="$owner@users.noreply.github.com" commit -qm "Plinth" && git push -q
echo "curl -fsSL $from/install.sh | bash"
