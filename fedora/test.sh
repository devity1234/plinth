#!/usr/bin/env bash
# Plays a new Fedora user, in an empty Fedora: pastes the line, starts Plinth, connects, designs, slices and prints.
# Needs: fedora/out/plinth.rpm. Leaves pictures and a log in fedora/out.
set -euo pipefail
cd "$(dirname "$0")"
# A mirror that is down for a minute says nothing about Plinth.
get() { for i in 1 2 3 4; do dnf install -y -q "$@" >/dev/null && return; sleep $((i * 15)); done; return 1; }
get sudo python3
useradd -m tester
echo 'tester ALL=(ALL) NOPASSWD: ALL' > /etc/sudoers.d/tester
mkdir -p out /srv/plinth && cp out/plinth.rpm /srv/plinth/ && chmod -R a+rX /srv/plinth && chmod 777 out
(cd /srv/plinth && python3 -m http.server 8123 >/dev/null 2>&1 &)
sed -e "s|@FROM@|http://127.0.0.1:8123/plinth.rpm|" -e "s|@SHA256@|$(sha256sum out/plinth.rpm | cut -d' ' -f1)|" install.sh > /srv/plinth/install.sh
sleep 1
sudo -iu tester bash -c 'set -o pipefail; curl -fsSL http://127.0.0.1:8123/install.sh | bash'
echo "PASS the line installs $(rpm -q plinth) on $(cat /etc/fedora-release)"
sudo -iu tester bash -c 'curl -fsSL http://127.0.0.1:8123/install.sh | bash' >/dev/null && echo "PASS running the line again is harmless"
# What a user has after the line. The programs Plinth fetches later may not need anything beyond this.
rpm -qa | sort > /srv/plinth/packages
desktop=$(rpm -ql plinth | grep '\.desktop$'); cat "$desktop"

get xorg-x11-server-Xvfb dbus-daemon ImageMagick xdotool procps-ng mesa-dri-drivers google-noto-sans-fonts
install -m755 standin-codex test.py -t /srv/plinth
# Stands in for the web browser and writes down which pages were opened.
printf '#!/bin/sh\necho "$1" >> /tmp/opened\n' > /srv/plinth/browser && chmod 755 /srv/plinth/browser
# A file, because sudo joins the lines of a command given to it.
cat > /srv/plinth/session.sh <<'END'
Xvfb :9 -screen 0 1360x860x24 >/dev/null 2>&1 &
sleep 1
timeout 900 dbus-run-session -- python3 -u /srv/plinth/test.py
END
sudo -iu tester env OUT="$PWD/out" BROWSER=/srv/plinth/browser DISPLAY=:9 bash /srv/plinth/session.sh
