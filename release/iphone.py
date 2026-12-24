"""Runs the app in an iPhone simulator, pairs it with the Plinth running on this Mac, and opens it again.
Usage: iphone.py <Plinth.app for the simulator>"""
import json, os, subprocess, sys, time
from pathlib import Path
from lib import *

def sim(*a, **k): return subprocess.run(["xcrun", "simctl", *a], capture_output=True, text=True, **k)
def shot(name): sim("io", phone, "screenshot", str(OUT / f"iphone-{name}.png"))
def talks():
    """The page inside the app holds a connection to Plinth. So does the Mac app, but only programs of the phone run from a simulator folder."""
    pids = subprocess.run(["lsof", "-nPt", "-iTCP:7337", "-sTCP:ESTABLISHED"], capture_output=True, text=True).stdout.split()
    return any("CoreSimulator" in subprocess.run(["ps", "-o", "command=", "-p", p], capture_output=True, text=True).stdout for p in pids)
def running(): return "studio.plinth.ios" in sim("spawn", phone, "launchctl", "list").stdout
def crashes():
    """Why the app closed by itself, from the reports macOS writes."""
    for f in sorted(Path.home().glob("Library/Logs/DiagnosticReports/Plinth*.ips")):
        r = json.loads(f.read_text(errors="replace").split("\n", 1)[1])
        if "CoreSimulator" not in r.get("procPath", ""): continue
        print("CRASH", f.name, r.get("exception"), r.get("termination"), r.get("asi"))
        for x in r["threads"][r.get("faultingThread", 0)]["frames"][:25]: print("   ", r["usedImages"][x["imageIndex"]].get("name"), x.get("symbol"), x.get("sourceFile"), x.get("sourceLine"))
        return

phones = [d for name, ds in json.loads(sim("list", "devices", "available", "-j").stdout)["devices"].items() if "iOS" in name for d in ds if d["name"].startswith("iPhone")]
phone = (next((d for d in phones if d["name"] == "iPhone 16 Pro Max"), None) or phones[-1])["udid"]
print("Phone:", next(d["name"] for d in phones if d["udid"] == phone))
sim("boot", phone); sim("bootstatus", phone, "-b", timeout=600)
r = sim("install", phone, sys.argv[1]); ok("installs", r.returncode == 0, r.stderr[:300])
def start(**env): return sim("launch", "--terminate-running-process", phone, "studio.plinth.ios", env={**os.environ, **env})
r = start(); time.sleep(8); shot("1-first-start"); ok("opens", r.returncode == 0 and running(), r.stdout + r.stderr[:300])
start(SIMCTL_CHILD_PLINTH_PAIR=f"http://127.0.0.1:7337/#pair={token()}")
ok("pairs, and Plinth's page connects", until(talks, 60)); time.sleep(15); shot("2-paired")
sim("terminate", phone, "studio.plinth.ios"); until(lambda: not talks(), 15)
start(); ok("remembers the computer after a restart", until(talks, 60)); time.sleep(12); shot("3-again")
sim("ui", phone, "appearance", "dark"); time.sleep(12); shot("4-dark")
ok("is still open", running()); time.sleep(5); crashes(); verdict()
