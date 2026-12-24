"""Drives the installed desktop app on Fedora through its own API, with a virtual display and a virtual printer."""
import json, os, pathlib, shutil, subprocess, sys, time, urllib.error, urllib.request
OUT = pathlib.Path(os.environ["OUT"]); HOME = pathlib.Path.home(); DATA = HOME / ".local/share/Plinth"; bad = []
def ok(name, good, more=""):
    print("PASS" if good else "FAIL", name, more, flush=True)
    if not good: bad.append(name)
def api(path, method="GET", body=None, wait=600):
    token = json.loads((DATA / "app.json").read_text())["token"]
    r = urllib.request.Request("http://127.0.0.1:7337/api" + path, method=method, data=None if body is None else json.dumps(body).encode(), headers={"Authorization": "Bearer " + token, "Content-Type": "application/json"})
    try: return json.loads(urllib.request.urlopen(r, timeout=wait).read() or b"{}")
    except urllib.error.HTTPError as e: return {"error": json.loads(e.read() or b"{}").get("error", str(e))}
def until(f, seconds, step=0.5):
    end = time.time() + seconds
    while time.time() < end:
        try:
            r = f()
            if r: return r
        except (OSError, KeyError, StopIteration, ValueError): pass
        time.sleep(step)
def shot(name): subprocess.run(["import", "-window", "root", str(OUT / f"{name}.png")])
def click(x, y): subprocess.run(["xdotool", "mousemove", str(x), str(y), "click", "1"]); time.sleep(1.5)
log = open(OUT / "plinth.log", "w")
def launch(): return subprocess.Popen(["plinth"], stdout=log, stderr=log)

app = launch(); state = until(lambda: api("/state"), 30)
ok("the app starts", bool(state) and app.poll() is None)
if not state: sys.exit(1)
time.sleep(6); shot("1-first-start")
ok("the window survived its first seconds", app.poll() is None and not (DATA / "starting").exists())
ok("a second start only shows the first", launch().wait(20) == 0 and app.poll() is None)
ok("nothing is connected yet", not any(p["ready"] for p in api("/providers")))

# The real installers and the real sign-in pages, up to the point where a person has to sign in.
def sign_in(id): return next((c for c in api("/state")["connecting"] if c["id"] == id and (c["url"] or c["error"])), None)
for id in ("claude", "codex", "antigravity"): api(f"/providers/{id}/connect", "POST")
time.sleep(3); shot("2-connecting")
for id, exe in (("claude", "claude"), ("codex", "codex"), ("antigravity", "agy")):
    c = until(lambda: sign_in(id), 180) or {}
    ok(f"{id}: one press installs it and opens the sign-in page", bool(c.get("url")), str(c)[:330])
time.sleep(2); shot("3-sign-in")
opened = pathlib.Path("/tmp/opened"); pages = opened.read_text() if opened.exists() else ""
for id, host in (("claude", "claude"), ("codex", "openai"), ("antigravity", "google")): ok(f"{id}: the page opened by itself", host in pages)
print("     a wrong code gives:", api("/providers/claude/code", "POST", {"code": "wrong#code"})); time.sleep(8); print("    ", [c for c in api("/state")["connecting"] if c["id"] == "claude"])
for id in ("claude", "codex", "antigravity"): api(f"/providers/{id}/connect", "DELETE")
time.sleep(1); left = subprocess.run(["pgrep", "-fa", "(claude|codex|agy).*login"], capture_output=True, text=True).stdout
ok("cancel stops the sign-in", not api("/state")["connecting"] and not left, left)

# From here a stand-in answers instead of a paid subscription.
codex = HOME / ".local/bin/codex"; codex.unlink(missing_ok=True); shutil.copy("/srv/plinth/standin-codex", codex); shutil.rmtree(HOME / ".codex", ignore_errors=True)
api("/providers/codex/connect", "POST")
row = until(lambda: next((p for p in api("/providers") if p["id"] == "codex" and p["ready"]), None), 30)
ok("after signing in the models are there", bool(row), str(row)[:200])

subprocess.Popen(["true"]); t = time.time()
import threading
r = {}; jobs = [threading.Thread(target=lambda i=i: r.update({i: api(f"/tools/{i}/install", "POST")})) for i in ("slicer", "cad")]
[j.start() for j in jobs]; [j.join() for j in jobs]
tools = {x["id"]: x["path"] for x in api("/state")["tools"]}
ok("both programs install with one press", all(tools[i] for i in ("slicer", "cad")), f"{time.time() - t:.0f} s {r}")
b = subprocess.run(["blender", "--version"], capture_output=True, text=True)
if b.returncode: print("SKIP Blender: Fedora's own package does not start here:", b.stderr.strip()[:200]); tools["blender"] = None
else: ok("Blender is there", bool(tools["blender"]), b.stdout.splitlines()[0])
have = set(pathlib.Path("/srv/plinth/packages").read_text().split())
for name in ("slicer", "blender"):
    if not tools[name]: continue
    libs = subprocess.run(["ldd", os.path.realpath(tools[name])], capture_output=True, text=True).stdout.splitlines()
    missing = [l.split()[0] for l in libs if "not found" in l]
    paths = [l.split("=> ")[1].split()[0] for l in libs if "=> /" in l]
    owners = set(subprocess.run(["rpm", "-qf", *[p for p in paths if str(DATA) not in p]], capture_output=True, text=True).stdout.split("\n"))
    ok(f"{name}: everything it needs came with the line", not missing, str(missing) + " only in the test: " + str([o for o in owners - have if o and " " not in o]))

pick = {"provider": "codex", "model": "test", "effort": "low"}
printer = api("/printers", "POST", {"link": {"via": "virtual"}, "name": "Virtual"}); printer = api("/state")["app"]["printers"][0]
def version(id): return next(d for d in api("/state")["designs"] if d["id"] == id)["versions"][-1]
def make(prompt):
    d = api("/designs", "POST", {"prompt": prompt, "pick": pick}); id = d.get("id") or d.get("design") or api("/state")["designs"][0]["id"]
    t = time.time(); v = until(lambda: (lambda v: v["status"] != "working" and v)(version(id)), 240) or version(id)
    ok(f"“{prompt}”: built, checked three times, sliced, and waits for a yes", v["status"] == "approve" and bool(v["slice"]) and not v["approved"], f"{v['status']} {time.time() - t:.0f} s {[(s['id'], s['state']) for s in v['stages']]} {v['error'] or ''} {(v['slice'] or {}).get('minutes')} min")
    if v["status"] != "approve": print("     ", v["log"][-12:])
    return id
clip = make("a cable clip"); pebble = make("a pebble") if tools["blender"] else None
time.sleep(1); click(120, 192); click(420, 300); time.sleep(4); shot("4-design")
ok("nothing prints without a yes", not api("/state")["app"]["queue"])
print("     approve:", api(f"/designs/{clip}/1/approve", "POST", {"printOn": printer["id"]})); time.sleep(3)
ok("approved, but it still waits for an empty plate", [j["state"] for j in api("/state")["app"]["queue"]] == ["waiting"])
api(f"/printers/{printer['id']}/clear", "POST", {"clear": True})
ok("it prints on the virtual printer", bool(until(lambda: any(j["state"] == "printing" for j in api("/state")["app"]["queue"]), 40)))
click(120, 154); time.sleep(4); shot("5-queue")

click(120, 78); time.sleep(8)
def cpu():
    n = 0
    for p in pathlib.Path("/proc").glob("[0-9]*"):
        try:
            if any(k in (p / "comm").read_text() for k in ("plinth", "WebKit")): f = (p / "stat").read_text().rsplit(")", 1)[1].split(); n += int(f[11]) + int(f[12])
        except OSError: pass
    return n
a = cpu(); time.sleep(10); used = (cpu() - a) / os.sysconf("SC_CLK_TCK") * 10
print(f"     while printing, the app uses {used:.0f}% of one core (no graphics card here)")
app.terminate(); ok("it closes", app.wait(15) is not None)
app = launch(); s = until(lambda: api("/state"), 30); ok("designs survive a restart", bool(s) and len(s["designs"]) >= 1); time.sleep(5); shot("6-restart"); app.terminate()
print("FAILED: " + ", ".join(bad) if bad else "ALL PASSED"); sys.exit(bool(bad))
