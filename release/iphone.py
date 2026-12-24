"""Runs the app in an iPhone simulator, pairs it with the Plinth running on this Mac, and opens it again.
Usage: iphone.py <Plinth.app for the simulator>"""
import json, os, subprocess, sys, time
from lib import *

def sim(*a, **k): return subprocess.run(["xcrun", "simctl", *a], capture_output=True, text=True, **k)
def shot(name): sim("io", phone, "screenshot", str(OUT / f"iphone-{name}.png"))
def talks():
    """The page inside the app holds a connection to Plinth. Browser processes on the phone are called com.apple.WebKit."""
    return any("WebKit" in l or l.startswith("com.apple") for l in subprocess.run(["lsof", "-nP", "-iTCP:7337", "-sTCP:ESTABLISHED"], capture_output=True, text=True).stdout.splitlines())

phones = [d for name, ds in json.loads(sim("list", "devices", "available", "-j").stdout)["devices"].items() if "iOS" in name for d in ds if d["name"].startswith("iPhone")]
phone = (next((d for d in phones if d["name"] == "iPhone 16 Pro Max"), None) or phones[-1])["udid"]
print("Phone:", next(d["name"] for d in phones if d["udid"] == phone))
sim("boot", phone); sim("bootstatus", phone, "-b", timeout=600)
r = sim("install", phone, sys.argv[1]); ok("installs", r.returncode == 0, r.stderr[:300])
def start(**env): return sim("launch", "--terminate-running-process", phone, "studio.plinth.ios", env={**os.environ, **env})
r = start(); ok("opens", r.returncode == 0, r.stdout + r.stderr[:300]); time.sleep(8); shot("1-first-start")
start(SIMCTL_CHILD_PLINTH_PAIR=f"http://127.0.0.1:7337/#pair={token()}")
ok("pairs, and Plinth's page connects", until(talks, 60)); time.sleep(8); shot("2-paired")
sim("terminate", phone, "studio.plinth.ios"); until(lambda: not talks(), 15)
start(); ok("remembers the computer after a restart", until(talks, 60)); time.sleep(5); shot("3-again")
sim("ui", phone, "appearance", "dark"); time.sleep(4); shot("4-dark")
running = lambda: "studio.plinth.ios" in sim("spawn", phone, "launchctl", "list").stdout
ok("is still open", running()); verdict()
