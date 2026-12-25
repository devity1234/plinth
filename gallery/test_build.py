"""Bad packages, and a stand-in for GitHub. Run: python -m unittest discover -s gallery"""
import hashlib, io, json, struct, tempfile, unittest, zipfile
from pathlib import Path

from PIL import Image

import build

LINK = "https://github.com/user-attachments/files/{}/thing.plinth.zip"
EVIL = '<script>alert(1)</script>"\'><img src=x onerror=1> @N@ ``` @devity1234'


def stl(n=12, size=10.0, bad=None):
    c = [(x, y, z) for x in (0, size) for y in (0, size) for z in (0, size)]
    f = [(0, 1, 3), (0, 3, 2), (4, 6, 7), (4, 7, 5), (0, 4, 5), (0, 5, 1), (2, 3, 7), (2, 7, 6), (0, 2, 6), (0, 6, 4), (1, 5, 7), (1, 7, 3)]
    return bytes(80) + struct.pack("<I", n) + b"".join(struct.pack("<12fH", 0, 0, 0, *(bad or c[a]), *c[b], *c[d], 0) for a, b, d in f)


def png(w=100, h=100):
    b = io.BytesIO()
    Image.new("RGBA", (w, h), "red").save(b, "PNG")
    return b.getvalue()


def package(card=None, drop=(), extra=None, how=zipfile.ZIP_DEFLATED, **files):
    c = {"plinth": 1, "title": "Cube", "prompt": "A cube", "about": "", "ai": "opus", "engine": "CAD", "size": [1, 1, 1], "colours": ["#2F6FDE"], "material": "PLA", "minutes": 75, "grams": 3.2, "remixOf": "", "parts": [], **(card or {})}
    all = {"plinth.json": json.dumps(c).encode(), "model.stl": stl(), "picture.png": png(), **{k.replace("_", "."): v for k, v in files.items()}, **(extra or {})}
    b = io.BytesIO()
    with zipfile.ZipFile(b, "w", how) as z:
        for k, v in all.items():
            if k not in drop:
                z.writestr(k, v)
    return b.getvalue()


def paint(faces, colours=("#F1EFEA",), model=None):
    return json.dumps({"colours": list(colours), "faces": faces, "model": hashlib.sha256(model or stl()).hexdigest()}).encode()


class Packages(unittest.TestCase):
    def test_good(self):
        p = build.check(package(paint_json=paint({"0": "8", "3": "0C", "5": "00083"[::1]}, ("#F1EFEA", "#000000"))))
        self.assertEqual((p["title"], p["size"], p["minutes"], p["paint"]["colours"][0]), ("Cube", [10, 10, 10], 75, "#F1EFEA"))
        self.assertEqual(build.render(p).size, (700, 700))

    def test_bad(self):
        bomb = lambda name: package(extra={name: bytes(build.FILES[name] + 1)})
        sealed = bytearray(package())
        sealed[6] |= 1  # says it is encrypted
        sealed[sealed.index(b"PK\x01\x02") + 8] |= 1
        twice = io.BytesIO()
        with zipfile.ZipFile(twice, "w") as z:
            for name, b in (("plinth.json", b"{}"), ("model.stl", stl()), ("picture.png", png())):
                z.writestr(name, b)
            z.filelist.append(z.filelist[0])
        cases = {
            "not a zip": b"PK nonsense", "empty": b"", "too large": bytes(build.LARGEST + 1), "cut short": package()[:-40], "encrypted": bytes(sealed), "twice": twice.getvalue(),
            "script inside": package(extra={"model.py": b"x"}), "path": package(extra={"../plinth.json": b"{}"}), "folder": package(extra={"a/": b""}), "strange packing": package(how=zipfile.ZIP_LZMA),
            "no model": package(drop=["model.stl"]), "no picture": package(drop=["picture.png"]), "no words": package(drop=["plinth.json"]),
            "bomb model": bomb("model.stl"), "bomb words": bomb("plinth.json"), "bomb paint": bomb("paint.json"), "bomb picture": bomb("picture.png"),
            "stl cut short": package(model_stl=stl()[:-1]), "stl lies": package(model_stl=stl(n=13)), "stl empty": package(model_stl=bytes(84)), "stl text": package(model_stl=b"solid x\nendsolid"),
            "stl nan": package(model_stl=stl(bad=(float("nan"), 0, 0))), "stl inf": package(model_stl=stl(bad=(float("inf"), 0, 0))), "stl huge": package(model_stl=stl(size=5000.0)), "stl flat": package(model_stl=stl(size=0.0)),
            "svg picture": package(picture_png=b"<svg onload=alert(1)>"), "jpg picture": package(picture_png=b"\xff\xd8\xff"), "small picture": package(picture_png=png(2, 2)), "wide picture": package(picture_png=png(5000, 64)),
            "list": package(plinth_json=b"[]"), "not json": package(plinth_json=b"{"), "deep": package(plinth_json=b"[" * 200000), "nan": package(plinth_json=b'{"title":"a","prompt":"b","colours":["#000000"],"minutes":NaN}'),
            "endless": package(plinth_json=b'{"title":"a","prompt":"b","colours":["#000000"],"minutes":1e999}'), "long number": package(plinth_json=b'{"title":"a","prompt":"b","colours":["#000000"],"minutes":1' + b"0" * 400 + b"}"),
            "no title": package({"title": " \u202e "}), "no prompt": package({"prompt": None}), "title is a list": package({"title": ["x"]}), "colour": package({"colours": ["red;background:url(x)"]}), "colour newline": package({"colours": ["#000000\n"]}), "colours": package({"colours": "#000000"}),
            "minutes": package({"minutes": "5"}), "less than none": package({"minutes": -5}), "yes": package({"grams": True}),
            "paint of another": package(paint_json=paint({"0": "8"}, model=b"x")), "paint face": package(paint_json=paint({"12": "8"})), "paint code": package(paint_json=paint({"0": "3"})), "paint word": package(paint_json=paint({"0": "zz"})),
            "paint deep": package(paint_json=paint({"0": "3" * 9000})), "paint left over": package(paint_json=paint({"0": "88"})), "paint colour": package(paint_json=paint({"0": "8"}, ("x",))), "paint missing colour": package(paint_json=paint({"0": "0C"})),
        }
        for name, body in cases.items():
            with self.subTest(name), self.assertRaises(build.Reject) as e:
                build.check(body)
            self.assertNotIn("<", str(e.exception))

    def test_words_and_strange_extras(self):
        p = build.check(package({"title": EVIL, "about": "a\x00\u202eb", "engine": ["x"], "remixOf": "https://evil.example/", "parts": [{"count": 5}]}))
        self.assertEqual((p["about"], p["engine"], p["remixOf"], p["parts"]), ("ab", "", "", []))
        self.assertEqual(len(build.check(package({"parts": [{"name": "Lid", "count": 5, "into": [0, 0, 1]}, {"count": 7}]}))["parts"]), 2)

    def test_attachments(self):
        ok = LINK.format(123)
        self.assertEqual(build.ATTACHMENT.findall(f"[a.zip]({ok})\n{ok}"), [ok, ok])
        for no in ("http://github.com/user-attachments/files/1/a.zip", "https://github.com.evil.example/user-attachments/files/1/a.zip", "https://github.com/user-attachments/files/1/../../x/a.zip", "https://github.com/user-attachments/files/1/a.zip.exe", "https://github.com/user-attachments/files/1/a.zip/../b", "https://evil.example/a.zip"):
            self.assertEqual(build.ATTACHMENT.findall(no), [], no)


class Hub:
    """GitHub, as far as the gallery needs it. The clock moves one second with every call."""
    def __init__(self):
        self.now, self.issues, self.comments, self.events, self.files, self.fetched = 0, {}, {}, {}, {}, 0

    def time(self):
        self.now += 1
        return f"2026-01-01T00:{self.now // 60:02}:{self.now % 60:02}Z"

    def open(self, n, label, body, title="x", by="someone"):
        self.issues[n] = {"number": n, "title": title, "body": body, "labels": [{"name": label}], "user": {"login": by}, "reactions": {"+1": 2}, "created_at": self.time()}
        self.comments[n], self.events[n] = [], []

    def approve(self, n):
        self.issues[n]["labels"].append({"name": "approved"})
        self.events[n].append({"event": "labeled", "label": {"name": "approved"}, "created_at": self.time()})

    def approved(self, n):
        return "approved" in build.names(self.issues[n])

    def every(self, path):
        if "labels=" in path:
            return [i for i in self.issues.values() if path.split("labels=")[1] in build.names(i)]
        _, n, what = path.split("/")
        return getattr(self, what)[int(n)]

    def call(self, method, path, body=None):
        p = path.split("/")
        if method == "POST":
            self.comments[int(p[1])].append({"id": self.now, "user": {"login": build.BOT}, "body": body["body"], "updated_at": self.time()})
        elif method == "PATCH":
            c = next(c for l in self.comments.values() for c in l if c["id"] == int(p[2]))
            c.update(body, updated_at=self.time())
        else:
            i = self.issues[int(p[1])]
            i["labels"] = [x for x in i["labels"] if x["name"] != p[3]]

    def fetch(self, url):
        self.fetched += 1
        if url not in self.files:
            raise build.Reject("gone")
        return self.files[url]

    def sync(self):
        return build.Gallery(self, Path("nowhere"), "https://github.com/x").sync()


class Flow(unittest.TestCase):
    def setUp(self):
        self.hub = Hub()
        self.hub.files = {LINK.format(1): package(), LINK.format(2): package({"title": "Other"}), LINK.format(3): b"junk"}
        self.hub.open(5, "gallery", f"### Your package\n\n[x]({LINK.format(1)})\n\n### Was it a request?\n\n#6")

    def test_only_what_was_approved(self):
        h = self.hub
        g = h.sync()
        self.assertEqual((g.posts, len(g.previews), len(h.comments[5])), ([], 1, 1))
        h.sync()
        self.assertEqual((len(h.comments[5]), h.fetched), (1, 1), "nothing new, nothing to do")
        h.approve(5)
        self.assertEqual([p["n"] for p in h.sync().posts], [5])
        self.assertEqual([p["n"] for p in h.sync().posts], [5], "and it stays")
        h.issues[5]["body"] = LINK.format(2)
        g = h.sync()
        self.assertEqual((g.posts, h.approved(5), len(h.comments[5])), ([], False, 1), "another file needs another look")
        self.assertEqual(h.sync().posts, [])
        h.approve(5)
        self.assertEqual([p["title"] for p in h.sync().posts], ["Other"])
        h.issues[5]["labels"].pop()
        self.assertEqual(h.sync().posts, [], "without the label it is gone")

    def test_a_file_that_changes_behind_its_address(self):
        h = self.hub
        h.sync(); h.approve(5); h.files[LINK.format(1)] = package({"title": "Swapped"})
        self.assertEqual((h.sync().posts, h.approved(5)), ([], False))

    def test_a_label_before_the_check_does_not_count(self):
        h = self.hub
        h.approve(5)
        self.assertEqual((h.sync().posts, h.approved(5)), ([], False))

    def test_a_swap_just_before_the_label(self):
        h = self.hub
        h.sync(); h.issues[5]["body"] = LINK.format(2); h.approve(5)
        self.assertEqual((h.sync().posts, h.approved(5)), ([], False))

    def test_a_forged_comment(self):
        h = self.hub
        h.sync()
        fake = dict(h.comments[5][0], user={"login": "someone"}, id=999)
        h.comments[5] = [fake]
        h.approve(5)
        self.assertEqual((h.sync().posts, h.approved(5)), ([], False))

    def test_bad_ones(self):
        h = self.hub
        for n, body in ((7, LINK.format(3)), (8, "nothing"), (9, LINK.format(1) + " " + LINK.format(2)), (10, LINK.format(404)), (11, None)):
            h.open(n, "gallery", body)
        h.sync()
        for n in (7, 8, 9, 10, 11):
            self.assertIn("can't go into the gallery", h.comments[n][0]["body"])
            h.approve(n)
        self.assertEqual((h.sync().posts, [h.approved(n) for n in (7, 8, 9, 10, 11)]), ([], [False] * 5))

    def test_requests(self):
        h = self.hub
        h.open(6, "request", f"### What should it be?\n\n{EVIL}", title="Request: A hook")
        h.open(12, "request", None)
        self.assertEqual(h.sync().requests, [])
        h.approve(6); h.approve(5); h.approve(12)
        g = h.sync()
        self.assertEqual([(r["title"], r["text"], r["made"], r["likes"]) for r in g.requests], [("A hook", EVIL, [5], 2)])
        h.issues[6]["title"] = "Something rude"
        self.assertEqual((h.sync().requests, h.approved(6)), ([], False))

    def test_words_stay_in_their_frame(self):
        body = build.fence("a\n```\n[x](y) @devity1234\n`````")
        self.assertTrue(body.startswith("``````text\n") and body.endswith("\n``````"))
        h = self.hub
        h.files[LINK.format(1)] = package({"prompt": EVIL, "about": "```\n# big\n````"})
        h.sync()
        self.assertIn("\n`````text\n", h.comments[5][0]["body"])

    def test_the_pages(self):
        h = self.hub
        h.files[LINK.format(1)] = package({"title": EVIL[:70], "prompt": EVIL, "about": EVIL}, paint_json=paint({"0": "8"}))
        h.sync(); h.approve(5)
        with tempfile.TemporaryDirectory() as d:
            d = Path(d)
            pattern = (Path(__file__).parent.parent / "web/site/item.html").read_text(encoding="utf-8")
            (d / "item.html").write_text(pattern, encoding="utf-8")
            build.write(d, h.sync())
            got = (d / "gallery/5/index.html").read_text(encoding="utf-8")
            self.assertEqual(got.count("<script"), pattern.count("<script"))
            self.assertEqual(got.count("<img"), pattern.count("<img"))
            self.assertIn("&lt;script&gt;", got)
            self.assertIn("@N@ ```", got, "their words are not filled in again")
            self.assertFalse((d / "item.html").exists())
            post = json.loads((d / "gallery.json").read_text(encoding="utf-8"))["posts"][0]
            self.assertEqual(set(post), set(build.SHOWN))
            # What people download is a package the check would let in again.
            self.assertEqual(sorted(zipfile.ZipFile(d / "gallery/5/model.zip").namelist()), ["model.stl", "paint.json", "plinth.json"])
            self.assertEqual((d / "gallery/5/picture.webp").read_bytes()[8:12], b"WEBP")


if __name__ == "__main__":
    unittest.main()
