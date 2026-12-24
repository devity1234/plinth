"""Opens an installed Plinth the way a person would. With "full" it also gets the programs, checks and slices a model,
and prints it on the virtual printer after a yes. Usage: desktop.py opens|full [keep] -- <command that starts Plinth>"""
import os, pathlib, struct, subprocess, sys, time
from lib import *

at = sys.argv.index("--"); full, keep, command = "full" in sys.argv[1:at], "keep" in sys.argv[1:at], sys.argv[at + 1:]

def shot(name):
    path = str(OUT / f"{name}.png")
    if os.name == "nt":
        from PIL import ImageGrab
        ImageGrab.grab().save(path)
    else: subprocess.run(["screencapture", "-x", path] if sys.platform == "darwin" else ["import", "-window", "root", path])

def window():
    """There is a window called Plinth and it reacts."""
    if os.name == "nt":
        import ctypes
        u = ctypes.windll.user32; u.FindWindowW.restype = ctypes.c_void_p; w = ctypes.c_void_p(u.FindWindowW(None, "Plinth"))
        return bool(w.value) and bool(u.IsWindowVisible(w)) and not u.IsHungAppWindow(w)
    if sys.platform == "darwin": return subprocess.run(["pgrep", "-x", "plinth"], capture_output=True).returncode == 0
    return subprocess.run(["xdotool", "search", "--onlyvisible", "--name", "^Plinth$"], capture_output=True).returncode == 0

def box(w, d, h):
    P = [(x, y, z) for x in (0, w) for y in (0, d) for z in (0, h)]
    F = [(0, 1, 3), (0, 3, 2), (4, 6, 7), (4, 7, 5), (0, 4, 5), (0, 5, 1), (2, 3, 7), (2, 7, 6), (0, 2, 6), (0, 6, 4), (1, 5, 7), (1, 7, 3)]
    return b"\0" * 80 + struct.pack("<I", 12) + b"".join(struct.pack("<12fH", 0, 0, 0, *P[a], *P[b], *P[c], 0) for a, b, c in F)

def bring(name, stl):
    edge = "plinthtest"
    body = f'--{edge}\r\nContent-Disposition: form-data; name="file"; filename="{name}"\r\nContent-Type: model/stl\r\n\r\n'.encode() + stl + f"\r\n--{edge}--\r\n".encode()
    return api("/import", "POST", body, f"multipart/form-data; boundary={edge}")

tag = "full" if full else "opens"
log = open(OUT / f"{tag}.log", "w")
started = time.time(); app = subprocess.Popen(command, stdout=log, stderr=log)
if not ok("Plinth starts", until(lambda: api("/state")["app"], 60), f"{time.time() - started:.1f} s"): shot(f"{tag}-failed"); verdict()
ok("its window opens", until(window, 30)); time.sleep(10); shot(f"{tag}-1-start")
ok("the window still reacts after ten seconds", window() and api("/state").get("app"))

if full:
    for id in ("slicer", "cad"):
        t = time.time(); said = api(f"/tools/{id}/install", "POST")
        ok(f"one press installs {id}", next(x for x in api("/state")["tools"] if x["id"] == id)["path"], f"{time.time() - t:.0f} s {said}")
    api("/printers", "POST", {"link": {"via": "virtual"}, "name": "Virtual printer"}); printer = api("/state")["app"]["printers"][0]["id"]
    def version(id): return next(d for d in api("/state")["designs"] if d["id"] == id)["versions"][-1]
    def queue(): return [j["state"] for j in api("/state")["app"]["queue"]]
    for name, size, plates in (("Small box.stl", (40, 30, 20), 1), ("Long shelf.stl", (600, 120, 20), 2)):
        said = bring(name, box(*size)); id = said.get("ids", [None])[0]
        if not ok(f"{name}: comes in", id, said): continue
        t = time.time(); v = until(lambda: (lambda v: v["status"] != "working" and v)(version(id)), 300) or version(id)
        ok(f"{name}: checked, sliced, and waits for a yes", v["status"] == "approve" and v["slice"] and not v["approved"], f"{time.time() - t:.0f} s {v['status']} {[(s['id'], s['state']) for s in v['stages']]} {v['error'] or ''}")
        if plates == 1: first = id
        else: ok(f"{name}: too long for the printer, so it comes in parts", v.get("parts"), v.get("parts"))
    ok("nothing prints without a yes", not queue())
    said = api(f"/designs/{first}/1/approve", "POST", {"printOn": printer}); time.sleep(4)
    ok("approved, but it waits for an empty plate", queue() == ["waiting"], (said, queue()))
    api(f"/printers/{printer}/clear", "POST", {"clear": True})
    ok("then it prints", until(lambda: "printing" in queue(), 60), queue())
    time.sleep(3); shot("full-2-printing")

if not keep:
    if sys.platform == "darwin": subprocess.run(["pkill", "-x", "plinth"])
    elif os.name == "nt": subprocess.run(["taskkill", "/F", "/T", "/IM", "plinth.exe"], capture_output=True)
    else: app.terminate(); subprocess.run(["pkill", "-x", "plinth"])
    gone = lambda: not window()
    ok("it closes", until(gone, 20))
verdict()
