"""What every release test needs: the engine's own API, waiting, and a verdict at the end."""
import json, os, pathlib, sys, time, urllib.error, urllib.request

OUT = pathlib.Path(os.environ.get("OUT", "seen")).resolve(); OUT.mkdir(parents=True, exist_ok=True)
HOST = "http://127.0.0.1:7337"
HOME = pathlib.Path.home()
DATA = pathlib.Path(os.environ["LOCALAPPDATA"]) / "Plinth" if os.name == "nt" else HOME / ("Library/Application Support/Plinth" if sys.platform == "darwin" else ".local/share/Plinth")
bad = []

def ok(name, good, more=""):
    print("PASS" if good else "FAIL", name, more, flush=True)
    if not good: bad.append(name)
    return bool(good)

def token(): return json.loads((DATA / "app.json").read_text(encoding="utf8"))["token"]

def api(path, method="GET", body=None, kind="application/json", wait=900):
    if body is not None and not isinstance(body, bytes): body = json.dumps(body).encode()
    r = urllib.request.Request(HOST + "/api" + path, method=method, data=body, headers={"Authorization": "Bearer " + token(), "Content-Type": kind})
    try: return json.loads(urllib.request.urlopen(r, timeout=wait).read() or b"{}")
    except urllib.error.HTTPError as e: return {"error": e.read().decode(errors="replace") or str(e)}

def until(check, seconds, step=0.5):
    """The first true answer, or None when the time is up. Not being there yet is not an error."""
    end = time.time() + seconds
    while time.time() < end:
        try:
            if r := check(): return r
        except (OSError, KeyError, IndexError, StopIteration, ValueError): pass
        time.sleep(step)

def verdict():
    print("FAILED: " + ", ".join(bad) if bad else "ALL PASSED", flush=True); sys.exit(bool(bad))
