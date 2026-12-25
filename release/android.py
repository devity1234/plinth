"""Installs the app on an Android emulator, pairs it with the Plinth running on this computer, and uses it a little."""
import re, subprocess, sys, time, xml.etree.ElementTree as xml
from lib import *

def adb(*a, **k): return subprocess.run(["adb", *a], capture_output=True, text=True, errors="replace", **k).stdout
def shell(line): return adb("shell", line)
def shot(name): (OUT / f"android-{name}.png").write_bytes(subprocess.run(["adb", "exec-out", "screencap", "-p"], capture_output=True).stdout)
def press(n):
    a = [int(x) for x in re.findall(r"\d+", n.get("bounds"))]; shell(f"input tap {(a[0] + a[2]) // 2} {(a[1] + a[3]) // 2}")
def seen():
    """Everything on the screen, also inside the page. Android refuses while something moves, so ask again."""
    for _ in range(5):
        if "dumped" in shell("uiautomator dump /sdcard/ui.xml 2>&1"):
            try: nodes = list(xml.fromstring(shell("cat /sdcard/ui.xml")).iter("node"))
            except xml.ParseError: continue
            hung = next((n.get("text") for n in nodes if "isn't responding" in n.get("text", "").replace("\u2019", "'")), "")
            # The emulator's own start screen likes to hang and puts a question over everything. About Plinth it would be a real failure.
            if not hung or hung.startswith("Plinth"): return nodes
            print("  the emulator says:", hung); press(next(n for n in nodes if n.get("text") == "Wait"))
        time.sleep(1)
    return []
def words(): return " | ".join(t for n in seen() for t in (n.get("text"), n.get("content-desc")) if t)
def tap(what):
    """By the id of a button of the app, or the words on something in the page."""
    press(next(n for n in seen() if n.get("resource-id", "").endswith("/" + what) or (n.get("text") or n.get("content-desc") or "").startswith(what)))
def alive(): return shell("pidof studio.plinth").strip()
def page(): return until(lambda: any(w in words() for w in ("New design", "Describe something", "What are we printing")), 60, 1)

paired = "opens" not in sys.argv
sdk = shell("getprop ro.build.version.sdk").strip(); print("Android", shell("getprop ro.build.version.release").strip(), "SDK", sdk)
adb("logcat", "-c")
shell("settings put global hide_error_dialogs 1")
ok("installs", "Success" in adb("install", "-r", "Plinth-Android.apk")); print(re.findall(r"version(?:Name|Code)=\S+", shell("dumpsys package studio.plinth")))
shell("am start -W -n studio.plinth/.MainActivity"); time.sleep(5); shot("1-first-start")
ok("opens and asks for a computer", alive() and until(lambda: "Connect to your computer" in words(), 30), "")
if paired:
    # 10.0.2.2 is how an emulator calls the computer it runs on.
    tap("pairUrlInput"); time.sleep(1); shell(f"input text 'http://10.0.2.2:7337/#pair={token()}'"); shell("input keyevent 66"); time.sleep(1)
    if not ok("pairs, and Plinth's page shows", page()): print("  on screen:", words()[:600])
    time.sleep(3); shot("2-paired"); print("  on screen:", words()[:400])
    shell("settings put system accelerometer_rotation 0"); shell("settings put system user_rotation 1"); time.sleep(4); shot("3-sideways")
    ok("survives being turned", alive() and page()); shell("settings put system user_rotation 0"); time.sleep(3)
    shell("input keyevent 3"); time.sleep(3); shell("am start -W -n studio.plinth/.MainActivity"); ok("comes back from the background", page())
    shell("am force-stop studio.plinth"); shell("am start -W -n studio.plinth/.MainActivity"); ok("remembers the computer after a restart", page()); shot("4-again")
    tap("Find"); time.sleep(3); shell("input keyevent 4"); ok("Back returns to the start", page())
    tap("Find"); time.sleep(3); shot("5-find"); tap("Other sites"); time.sleep(2); tap("Printables"); ok("a model site opens inside the app", until(lambda: "Close" in words(), 20)); time.sleep(8); shot("6-site")
    tap("Close"); ok("and closes again", until(lambda: "Look around" in words(), 30, 1))
    shell("cmd uimode night yes"); time.sleep(4); shot("7-dark"); ok("follows dark mode without closing", alive())
    shell("am start -a android.intent.action.SEND -t text/plain --es android.intent.extra.TEXT https://makerworld.com/en/models/1 -n studio.plinth/.MainActivity"); time.sleep(5); shot("8-shared")
    ok("takes a shared link without closing", alive())
crash = [l for l in adb("logcat", "-d", "-b", "crash").splitlines() if "studio.plinth" in l]
ok("never crashed", not crash, "\n".join(crash[:20]))
(OUT / "android.log").write_text(adb("logcat", "-d"), encoding="utf8"); verdict()
