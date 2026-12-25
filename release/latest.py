"""Writes latest.json, which tells an installed Plinth where the newest version is and proves that it is ours.
Usage: latest.py <folder with everything built> <version> <address of the files> <where to write it> [names]
With "names" the addresses use the names of a release (release/collect.sh), otherwise those of the build."""
import datetime, json, pathlib, sys

# How the file is called when it is built, how in a release, and which installed Plinth takes it. The first of a system
# is also for one that does not know how it was installed.
KINDS = [
    ("Plinth_*-setup.exe", "Plinth-Windows-Setup.exe", ["windows-x86_64-nsis", "windows-x86_64"]),
    ("Plinth_*.msi", "Plinth-Windows.msi", ["windows-x86_64-msi"]),
    ("Plinth_*.AppImage", "Plinth-Linux.AppImage", ["linux-x86_64-appimage", "linux-x86_64"]),
    ("Plinth_*.deb", "Plinth-Linux-Ubuntu-Debian.deb", ["linux-x86_64-deb"]),
    ("Plinth-*.rpm", "Plinth-Linux-Fedora.rpm", ["linux-x86_64-rpm"]),
    # One app for both kinds of Mac.
    ("Plinth.app.tar.gz", "Plinth-Mac-Update.tar.gz", ["darwin-aarch64-app", "darwin-aarch64", "darwin-x86_64-app", "darwin-x86_64"]),
]

def latest(folder, version, address, released):
    """The text of latest.json, and which systems have no signed file in the folder."""
    platforms, missing = {}, []
    for built, name, keys in KINDS:
        found = [f for f in pathlib.Path(folder).rglob(built + ".sig")]
        if len(found) != 1:
            missing.append(name); continue
        where = name if released else found[0].relative_to(folder).as_posix().removesuffix(".sig")
        for k in keys: platforms[k] = {"signature": found[0].read_text().strip(), "url": f"{address}/{where}"}
    now = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    return {"version": version, "notes": "", "pub_date": now, "platforms": platforms}, missing

if __name__ == "__main__":
    folder, version, address, to = sys.argv[1:5]
    said, missing = latest(folder, version, address, "names" in sys.argv[5:])
    if missing: sys.exit("No signed update for: " + ", ".join(missing))
    pathlib.Path(to).write_text(json.dumps(said, indent=1), encoding="utf8")
