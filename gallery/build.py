"""Makes the public gallery out of the issues on GitHub.

Everything people send in is untrusted. It is only ever handled here, never in a shell line. Nothing is shown before the
maintainer puts the label "approved" on it, and only what was checked: a change afterwards takes the label off again.

    python gallery/build.py web/dist-site     needs GITHUB_TOKEN. Safe to run again at any time.
"""
import hashlib, html, io, json, math, os, re, sys, time, unicodedata, urllib.error, urllib.request, zipfile
from pathlib import Path
from urllib.parse import quote

import numpy as np
from PIL import Image, ImageDraw

REPO = "devity1234/plinth"
SITE = "https://devity1234.github.io/plinth"
SEEDS = Path(__file__).parent / "seed"
BOT = "github-actions[bot]"
MB = 1 << 20
LARGEST = 25 * MB
#: What a package may hold, and how large each file may be once unpacked.
FILES = {"plinth.json": MB, "model.stl": 50 * MB, "picture.png": 10 * MB, "paint.json": 20 * MB}
ATTACHMENT = re.compile(r"https://github\.com/user-attachments/files/\d{1,20}/[A-Za-z0-9._%-]{1,200}\.zip(?![A-Za-z0-9._%/-])")
COLOUR = re.compile(r"#[0-9A-Fa-f]{6}")
PAGE = re.compile(re.escape(SITE) + r"/gallery/\d{1,9}/")


class Reject(Exception):
    """Why something can't be in the gallery, in words for the person who sent it. Never holds their own text."""


# ------------------------------------------------ checking what people send

def clean(text, most):
    """Plain text: no control characters, and none that change the direction of the words around them."""
    if not isinstance(text, str):
        raise Reject("The description in the package is damaged.")
    text = text.replace("\r\n", "\n")
    return "".join(c for c in text if c == "\n" or unicodedata.category(c) not in ("Cc", "Cf", "Cs", "Co", "Cn")).strip()[:most].strip()


def line(text, most):
    return " ".join(clean(text, most).split())


def number(x, most):
    if isinstance(x, bool) or not isinstance(x, (int, float)) or not 0 <= x <= most:
        raise Reject("The numbers in the package make no sense.")
    return x


def parse(body):
    def no(_):
        raise ValueError("not a number")
    try:
        got = json.loads(body.decode("utf-8"), parse_constant=no)
    except (ValueError, RecursionError):
        raise Reject("The description in the package is damaged.") from None
    if not isinstance(got, dict):
        raise Reject("The description in the package is damaged.")
    return got


def unpack(body):
    if len(body) > LARGEST:
        raise Reject("The package is larger than 25 MB.")
    try:
        z = zipfile.ZipFile(io.BytesIO(body))
        entries = z.infolist()
        names = [e.filename for e in entries]
        if len(names) != len(set(names)) or not set(names) <= set(FILES):
            raise Reject("There is something in the package that does not belong there. Use the package exactly as Plinth saved it.")
        if not {"plinth.json", "model.stl", "picture.png"} <= set(names):
            raise Reject("Something is missing in the package. Use the package exactly as Plinth saved it.")
        out = {}
        for e in entries:
            if e.flag_bits & 1 or e.compress_type not in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED):
                raise Reject("The package is packed in a way that can't be read.")
            # The size a zip claims can be a lie, so this stops at the limit whatever it says.
            with z.open(e) as f:
                out[e.filename] = f.read(FILES[e.filename] + 1)
            if len(out[e.filename]) > FILES[e.filename]:
                raise Reject("A file in the package is too large.")
        return out
    except (zipfile.BadZipFile, NotImplementedError, EOFError, ValueError, OSError, RuntimeError):
        raise Reject("The package is not a zip file that can be read.") from None
    except Exception as e:
        if isinstance(e, Reject):
            raise
        raise Reject("The package is not a zip file that can be read.") from None


def triangles(stl):
    """The corners of every triangle, or why this is not a model."""
    n = int.from_bytes(stl[80:84], "little") if len(stl) >= 84 else 0
    if n < 4 or len(stl) != 84 + 50 * n:
        raise Reject("The model is not a whole binary STL.")
    t = np.frombuffer(stl, dtype=np.dtype([("normal", "<f4", 3), ("at", "<f4", (3, 3)), ("extra", "<u2")]), offset=84)["at"]
    if not np.isfinite(t).all() or np.abs(t).max() > 1e5:
        raise Reject("The model has corners that are nowhere.")
    size = np.ptp(t.reshape(-1, 3), axis=0)
    if size.min() < 0.2 or size.max() > 2000:
        raise Reject("The model is flat, or larger than 2 metres.")
    return t


def code_ok(code, colours):
    """Paint is one short code per triangle, read from its end. The same notation as crates/engine/src/paint.rs."""
    if not isinstance(code, str) or not re.fullmatch(r"[0-9A-Fa-f]{1,20000}", code):
        return False
    digits, left = iter(int(c, 16) for c in reversed(code)), [0]
    try:
        while left:
            deep, d = left.pop(), next(digits)
            if d & 3 == 3 and deep < 16:
                left += [deep + 1] * 4
            elif d & 3:
                return False
            elif max(0, (3 + next(digits) if d >> 2 == 3 else d >> 2) - 1) > colours:
                return False
    except StopIteration:
        return False
    return next(digits, None) is None


def paint_of(body, model, count):
    p = parse(body)
    colours, faces = p.get("colours"), p.get("faces")
    if not isinstance(colours, list) or not 1 <= len(colours) <= 7 or not all(isinstance(c, str) and COLOUR.fullmatch(c) for c in colours):
        raise Reject("The paint has colours that are none.")
    if not isinstance(faces, dict) or p.get("model") != hashlib.sha256(model).hexdigest():
        raise Reject("The paint belongs to another model.")
    for face, code in faces.items():
        if not re.fullmatch(r"\d{1,8}", face) or int(face) >= count or not code_ok(code, len(colours)):
            raise Reject("The paint is damaged.")
    return {"colours": colours, "faces": faces, "model": p["model"]}


def parts_of(got, count):
    """The parts of a build, only as far as they describe this model."""
    if not isinstance(got, list) or not 2 <= len(got) <= 24:
        return []
    way = lambda v: v if isinstance(v, list) and len(v) == 3 and all(isinstance(x, (int, float)) and abs(x) <= 1 for x in v) else None
    out, start = [], 0
    for c in got:
        if not isinstance(c, dict) or type(c.get("count")) is not int or c["count"] < 1:
            return []
        out.append({"name": line(c.get("name") or "", 40), "from": start, "count": c["count"], "down": way(c.get("down")), "into": way(c.get("into")), "how": line(c.get("how") or "", 200)})
        start += c["count"]
    return out if start == count else []


def picture_of(body):
    """The picture, drawn again from its pixels, so nothing else in the file comes along."""
    try:
        im = Image.open(io.BytesIO(body), formats=["PNG"])
        if not (64 <= im.width <= 4096 and 64 <= im.height <= 4096):
            raise Reject("The picture has to be between 64 and 4096 pixels wide.")
        im = im.convert("RGBA")
    except Reject:
        raise
    except Exception:
        raise Reject("The picture is not a PNG that can be read.") from None
    im.thumbnail((1000, 1000))
    fresh = Image.new("RGBA", im.size)
    fresh.paste(im)
    return fresh


def check(body):
    """A package as a dict of things that are safe to use, or Reject."""
    files = unpack(body)
    c, model = parse(files["plinth.json"]), files["model.stl"]
    t = triangles(model)
    title, prompt = line(c.get("title"), 80), clean(c.get("prompt"), 4000)
    if not title or not prompt:
        raise Reject("It needs a name and the prompt.")
    colours = c.get("colours")
    if not isinstance(colours, list) or not 1 <= len(colours) <= 8 or not all(isinstance(x, str) and COLOUR.fullmatch(x) for x in colours):
        raise Reject("The colours in the package are none.")
    remix = c.get("remixOf") or ""
    return {
        "title": title, "prompt": prompt, "about": clean(c.get("about") or "", 1000),
        "ai": line(c.get("ai") or "", 40), "engine": c.get("engine") if c.get("engine") in ("CAD", "Blender") else "",
        # Measured here, not taken from the package.
        "size": [round(float(x), 1) for x in np.ptp(t.reshape(-1, 3), axis=0)],
        "colours": [x.upper() for x in colours], "material": line(c.get("material") or "", 60),
        "minutes": int(number(c.get("minutes", 0), 1e5)), "grams": round(float(number(c.get("grams", 0), 1e5)), 1),
        "remixOf": remix if isinstance(remix, str) and PAGE.fullmatch(remix) else "",
        "parts": parts_of(c.get("parts"), len(t)), "model": model, "triangles": t,
        "paint": paint_of(files["paint.json"], model, len(t)) if "paint.json" in files else None,
        "picture": picture_of(files["picture.png"]),
    }


def render(post, px=700, budget=6e7, size=700):
    """Draws the model itself, because the picture in a package could show something else."""
    t, light = post["triangles"].astype(np.float64), np.array([0.35, -0.55, 0.76])
    t = t - (t.reshape(-1, 3).min(0) + t.reshape(-1, 3).max(0)) / 2
    a, b = math.radians(35), math.radians(28)
    right, up = np.array([math.cos(a), math.sin(a), 0]), np.array([-math.sin(a) * math.sin(b), math.cos(a) * math.sin(b), math.cos(b)])
    to = np.cross(right, up)
    p = np.stack([t @ right, t @ up, t @ to], -1)
    p[..., 0] -= (p[..., 0].min() + p[..., 0].max()) / 2
    p[..., 1] -= (p[..., 1].min() + p[..., 1].max()) / 2
    p *= 0.46 * px / np.abs(p[..., :2]).max()
    n = np.cross(t[:, 1] - t[:, 0], t[:, 2] - t[:, 0])
    n /= np.maximum(np.linalg.norm(n, axis=1, keepdims=True), 1e-12)
    rgb = np.tile(np.array([int(post["colours"][0][i:i + 2], 16) for i in (1, 3, 5)], float), (len(t), 1))
    for face, code in (post["paint"] or {"faces": {}})["faces"].items():
        k = int(code, 16) // 4 if len(code) == 1 else 0
        if k > 1:
            rgb[int(face)] = [int(post["paint"]["colours"][k - 2][i:i + 2], 16) for i in (1, 3, 5)]
    rgb = np.clip(rgb * (0.42 + 0.62 * np.maximum(n @ light, 0))[:, None] + 14, 0, 255).astype(np.uint8)
    rgb = np.concatenate([rgb, np.full((len(t), 1), 255, np.uint8)], 1)
    # The longest side comes first; dots are laid along it and from it to the corner across.
    side = np.stack([np.linalg.norm(p[:, (i + 1) % 3, :2] - p[:, i, :2], axis=1) for i in range(3)], 1)
    first = side.argmax(1)
    p = p[np.arange(len(p))[:, None], (first[:, None] + np.arange(3)) % 3]
    long = side.max(1)
    e, f = p[:, 1, :2] - p[:, 0, :2], p[:, 2, :2] - p[:, 0, :2]
    across = np.abs(e[:, 0] * f[:, 1] - e[:, 1] * f[:, 0]) / np.maximum(long, 1e-9)
    # Rounded up a little, so that triangles of about the same size are drawn together.
    steps = lambda x: np.ceil(1.3 ** np.ceil(np.log(np.maximum(x * 1.15, 1)) / math.log(1.3))).astype(int) + 1
    s, d = steps(long), steps(across)
    if (cost := float((s * d).sum())) > budget and px > 60:
        return render(post, max(60, int(px * math.sqrt(budget / cost) * 0.8)), budget, size)
    depth, out = np.full(px * px, -np.inf), np.zeros((px * px, 4), np.uint8)
    for ns, nd in {*zip(s.tolist(), d.tolist())}:
        u, v = [x.ravel() for x in np.meshgrid(np.linspace(0, 1, ns), np.linspace(0, 1, nd))]
        w = np.stack([(1 - u) * (1 - v), u * (1 - v), v], 1)
        which = np.nonzero((s == ns) & (d == nd))[0]
        for part in np.array_split(which, max(1, len(which) * len(u) // 2_000_000 + 1)):
            dots = np.einsum("dk,tkc->tdc", w, p[part]).reshape(-1, 3)
            at = np.clip((px / 2 - dots[:, 1]).astype(int), 0, px - 1) * px + np.clip((px / 2 + dots[:, 0]).astype(int), 0, px - 1)
            order = np.argsort(dots[:, 2])
            at, z, face = at[order], dots[order, 2], np.repeat(part, len(u))[order]
            # Of several dots on one pixel the last one written stays: the nearest.
            near = z > depth[at]
            at, z, face = at[near], z[near], face[near]
            depth[at], out[at] = z, rgb[face]
    return Image.fromarray(out.reshape(px, px, 4)).resize((size, size))


# ------------------------------------------------ GitHub

class Api:
    def __init__(self, token):
        self.token = token

    def call(self, method, path, body=None):
        r = urllib.request.Request(f"https://api.github.com/repos/{REPO}/{path}", method=method, data=None if body is None else json.dumps(body).encode(),
                                   headers={"Authorization": f"Bearer {self.token}", "Accept": "application/vnd.github+json", "User-Agent": "plinth-gallery", "Content-Type": "application/json"})
        for turn in range(3):
            try:
                with urllib.request.urlopen(r, timeout=30) as a:
                    return json.loads(a.read() or b"null")
            except urllib.error.HTTPError as e:
                if e.code == 404 and method == "DELETE":
                    return None
                if e.code < 500 or turn == 2:
                    raise
            except OSError:
                if turn == 2:
                    raise
            time.sleep(2 + 3 * turn)

    def every(self, path):
        out, page = [], 1
        while True:
            got = self.call("GET", f"{path}{'&' if '?' in path else '?'}per_page=100&page={page}")
            out += got
            if len(got) < 100:
                return out
            page += 1

    def fetch(self, url):
        """A file somebody attached. Our key is never sent along. A file that is gone is their problem; a GitHub that does
        not answer is ours, and then the site stays as it was."""
        for turn in range(3):
            try:
                with urllib.request.urlopen(urllib.request.Request(url, headers={"User-Agent": "plinth-gallery"}), timeout=30) as a:
                    if not a.url.startswith("https://"):
                        raise Reject("The package can't be downloaded.")
                    return a.read(LARGEST + 1)
            except urllib.error.HTTPError as e:
                if e.code in (403, 404, 410):
                    raise Reject("The package can't be downloaded. Attach it again.") from None
                if turn == 2:
                    raise
            except OSError:
                if turn == 2:
                    raise
            time.sleep(2 + 3 * turn)


# ------------------------------------------------ the comment under an issue

def fence(text):
    """People's words as a block of code. Its frame is longer than any row of backticks in the words."""
    ticks = "`" * max(3, 1 + max((len(m) for m in re.findall("`+", text)), default=0))
    return f"{ticks}text\n{text}\n{ticks}"


def duration(minutes):
    h, m = divmod(minutes, 60)
    return " ".join(x for x in (f"{h:,} h" if h else "", f"{m} min" if m or not h else "") if x)


def plain(x):
    return f"{x:,.1f}".removesuffix(".0")


MAINTAINER = "**For the maintainer:** put the label `approved` on this to publish exactly what is shown here. If it changes later, the label comes off again. Take the label off or close this to remove it from the gallery."


def mark(kind, source, digest):
    return f"<!-- plinth {kind} {source} {digest} -->"


def words_for_post(post, digest, run, wish=0):
    rows = [("Size", " × ".join(plain(x) for x in post["size"]) + " mm"), ("Print time", duration(post["minutes"])), ("Plastic", f"{plain(post['grams'])} g"),
            ("Triangles", f"{len(post['triangles']):,}"), ("Colours", ", ".join(f"`{c}`" for c in post["colours"])), ("sha256", f"`{digest}`"),
            *([("Made for request", f"number {wish}")] if wish else []),
            ("Pictures", f"[open this run]({run}) and look at `previews.png` at the bottom: the model on the left, the picture from the package on the right")]
    said = "\n\n".join(x for x in (post["title"], post["prompt"], post["about"], f"{post['ai']} {post['engine']} {post['material']}".strip()) if x)
    return "Thank you! The package passed the automatic check. Somebody looks at it before it shows up in the gallery.\n\n| | |\n|---|---|\n" + "\n".join(f"| {a} | {b} |" for a, b in rows) + f"\n\nWhat everyone will read:\n\n{fence(said)}\n\n{MAINTAINER}"


def words_for_request(r):
    return f"Thank you! Somebody looks at this before it shows up in the gallery. This is what everyone will read:\n\n{fence(r['title'] + chr(10) * 2 + r['text'])}\n\n{MAINTAINER}"


# ------------------------------------------------ from issues to the gallery

def answer(body, heading):
    """What somebody wrote below a heading of the form."""
    m = re.search(rf"^### {re.escape(heading)}\s*\n(.*?)(?=^### |\Z)", (body or "").replace("\r\n", "\n"), re.S | re.M)
    got = m[1].strip() if m else ""
    return "" if got == "_No response_" else got


def request_of(issue):
    text = clean(answer(issue["body"], "What should it be?"), 1000)
    title = line(re.sub(r"(?i)^\s*request:", "", issue["title"]), 100)
    if not text:
        raise Reject("There is nothing in the field that asks what it should be. Edit this and fill it in.")
    return {"title": title or line(text, 60), "text": text}


class Gallery:
    def __init__(self, api, seeds=SEEDS, run=""):
        self.api, self.seeds, self.run = api, seeds, run
        self.posts, self.requests, self.previews = [], [], []

    def comment_of(self, n):
        """Our own comment. Anyone can write one that looks like it, so only the bot's counts."""
        for c in self.api.every(f"issues/{n}/comments"):
            if (c.get("user") or {}).get("login") == BOT and (m := re.match(r"<!-- plinth (\w+) (\w+) (\w+) -->", c["body"] or "")):
                return c, m.groups()
        return None, None

    def allowed(self, issue, kind, source, digest, words):
        """Whether the maintainer approved exactly this. Writes down what was checked when that is new."""
        n, approved = issue["number"], "approved" in names(issue)
        comment, was = self.comment_of(n)
        fresh = was != (kind, source, digest)
        if fresh:
            body = {"body": f"{mark(kind, source, digest)}\n{words}"}
            if comment:
                self.api.call("PATCH", f"issues/comments/{comment['id']}", body)
            else:
                self.api.call("POST", f"issues/{n}/comments", body)
        if approved and not fresh and digest != "bad":
            put = [e["created_at"] for e in self.api.every(f"issues/{n}/events") if e["event"] == "labeled" and e["label"]["name"] == "approved"]
            # The label only counts for what the comment said at that moment.
            if put and max(put) > comment["updated_at"]:
                return True
        if approved:
            self.api.call("DELETE", f"issues/{n}/labels/approved")
            print(f"#{n}: took the label off, because this is not what was approved")
        return False

    def post(self, issue):
        n, body = issue["number"], issue["body"] or ""
        seed = self.seeds / f"{n}.zip"
        links = [str(seed)] if author(issue) == REPO.split("/")[0] and seed.is_file() else sorted(set(ATTACHMENT.findall(body)))
        wish = re.match(r"\s*#?(\d{1,9})\b", answer(body, "Was it a request?"))
        wish = int(wish[1]) if wish else 0
        source = hashlib.sha256(f"{[Path(x).name if x == str(seed) else x for x in links]} {wish}".encode()).hexdigest()[:32]
        if "approved" not in names(issue) and (was := self.comment_of(n)[1]) and was[:2] == ("post", source):
            return  # Looked at before. An attachment never changes, a new one gets a new address.
        post, digest = None, "bad"
        try:
            if len(links) != 1:
                raise Reject("Drop one package into the form, the file that ends in .plinth.zip. Edit this to add it." if not links else "There is more than one package here. Leave only one.")
            raw = seed.read_bytes() if links == [str(seed)] else self.api.fetch(links[0])
            post, digest = check(raw), hashlib.sha256(raw).hexdigest()
            words = words_for_post(post, digest, self.run, wish)
        except Reject as e:
            words = f"This can't go into the gallery yet. {e}"
        ok = self.allowed(issue, "post", source, digest, words)
        if post and not ok:
            self.previews.append((n, render(post), post["picture"]))
        if ok:
            self.posts.append({**post, "n": n, "author": author(issue), "likes": issue["reactions"]["+1"], "at": issue["created_at"], "wish": wish})

    def request(self, issue):
        r, digest = None, "bad"
        try:
            r = request_of(issue)
            digest = hashlib.sha256(json.dumps(r).encode()).hexdigest()
            words = words_for_request(r)
        except Reject as e:
            words = str(e)
        if self.allowed(issue, "request", "text", digest, words):
            self.requests.append({"n": issue["number"], **r, "author": author(issue), "likes": issue["reactions"]["+1"], "at": issue["created_at"], "made": []})

    def sync(self):
        for kind, take in (("gallery", self.post), ("request", self.request)):
            for issue in self.api.every(f"issues?state=open&labels={kind}"):
                if "pull_request" not in issue and (kind == "gallery" or "gallery" not in names(issue)):
                    take(issue)
        for r in self.requests:
            r["made"] = [p["n"] for p in self.posts if p["wish"] == r["n"]]
        return self


def names(issue):
    return {x["name"] for x in issue["labels"]}


def author(issue):
    login = (issue.get("user") or {}).get("login") or "ghost"
    return login if re.fullmatch(r"[A-Za-z0-9_\[\]-]{1,60}", login) else "ghost"


# ------------------------------------------------ writing the pages

SHOWN = ("n", "title", "prompt", "about", "author", "ai", "engine", "size", "colours", "material", "minutes", "grams", "likes", "at", "remixOf")
CLAUDE = ("opus", "sonnet", "haiku", "fable")


def page(pattern, p):
    e = lambda x: html.escape(str(x), quote=True)
    url = f"{SITE}/gallery/{p['n']}"
    ai = f"Claude {p['ai'].capitalize()}" if p["ai"].lower() in CLAUDE else p["ai"]
    short = " ".join(p["prompt"].split())
    facts = [("Size", e(" × ".join(plain(x) for x in p["size"]) + " mm")), ("Print time", e(duration(p["minutes"])) if p["minutes"] else ""), ("Plastic", e(", ".join(x for x in (f"{plain(p['grams'])} g" if p["grams"] else "", p["material"]) if x))),
             ("Colours", "".join(f'<span class="dot" style="background:{c}" title="{c}"></span>' for c in p["colours"])), ("Made with", e(" and ".join(x for x in (ai, p["engine"]) if x))), ("Likes", f"{p['likes']:,}" if p["likes"] else "")]
    put = {
        "N": p["n"], "TITLE": e(p["title"]), "AUTHOR": e(p["author"]), "PROMPT": e(p["prompt"]), "PROMPT1": e(short if len(short) <= 160 else short[:157] + "..."),
        "ABOUT": f'<p style="white-space:pre-line">{e(p["about"])}</p>' if p["about"] else "", "COLOUR": p["colours"][0], "PAINTED": "yes" if p["paint"] else "no",
        "REMIX": f', built on <a href="{p["remixOf"]}">another design</a>' if p["remixOf"] else "", "ENCODED": f'{quote(f"{url}/model.zip", safe="")}&amp;page={quote(f"{url}/", safe="")}', "ENCODEDPROMPT": quote(p["prompt"], safe=""),
        "FILE": e(slug(p["title"]) + ".zip"), "FACTS": "".join(f"<dt>{a}</dt><dd>{b}</dd>" for a, b in facts if b),
    }
    # In one go, so that words that look like one of these places are left alone.
    return re.sub("@([A-Z0-9]+)@", lambda m: str(put[m[1]]), pattern)


def slug(title):
    return "-".join(re.findall("[A-Za-z0-9]+", title)) or "model"


def write(dist, g):
    pattern = (dist / "item.html").read_text(encoding="utf-8")
    (dist / "item.html").unlink()
    for p in g.posts:
        to = dist / "gallery" / str(p["n"])
        to.mkdir(parents=True)
        (to / "index.html").write_text(page(pattern, p), encoding="utf-8")
        p["picture"].save(to / "picture.webp", quality=86, method=6)
        (to / "model.stl").write_bytes(p["model"])
        card = {"plinth": 1, **{k: p[k] for k in SHOWN if k not in ("n", "likes", "at")}, "parts": p["parts"], "url": f"{SITE}/gallery/{p['n']}/"}
        with zipfile.ZipFile(to / "model.zip", "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
            z.writestr("plinth.json", json.dumps(card, ensure_ascii=False, indent=1))
            # Plinth names a model after its file.
            z.writestr("model.stl", p["model"])
            if p["paint"]:
                z.writestr("paint.json", json.dumps(p["paint"]))
        if p["paint"]:
            (to / "paint.json").write_text(json.dumps(p["paint"]))
    (dist / "gallery.json").write_text(json.dumps({"posts": [{k: p[k] for k in SHOWN} for p in g.posts], "requests": g.requests}, ensure_ascii=False), encoding="utf-8")


def sheet(previews):
    """All new pictures below each other: the model as it is on the left, the picture from the package on the right."""
    out = Image.new("RGB", (1420, 730 * len(previews)), "#eeeeee")
    for i, (n, model, picture) in enumerate(previews):
        picture = picture.copy()
        picture.thumbnail((700, 700))
        out.paste(model, (0, 730 * i + 30), model)
        out.paste(picture, (720, 730 * i + 30), picture)
        ImageDraw.Draw(out).text((8, 730 * i + 8), f"Number {n}", fill="black", font_size=18)
    return out


def main():
    run = f"https://github.com/{REPO}/actions/runs/{int(os.environ.get('GITHUB_RUN_ID', 0))}"
    g = Gallery(Api(os.environ["GITHUB_TOKEN"]), run=run).sync()
    write(Path(sys.argv[1]), g)
    if g.previews:
        # Only so many fit into one picture. The rest is in the packages themselves.
        sheet(g.previews[-40:]).save("previews.png")
    print(f"{len(g.posts)} designs and {len(g.requests)} requests are in the gallery, {len(g.previews)} wait for a look")


if __name__ == "__main__":
    main()
