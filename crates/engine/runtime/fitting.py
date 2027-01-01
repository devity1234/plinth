"""Exact shapes of real devices, and cases that fit them. Used by model scripts through device(...) and case(...).

A device lies on its back: x is its width, y its height with the top at +y, and z its thickness, with the back at z = 0
and the screen looking up. Everything is made of lofts: stacks of rings, where a ring is a closed row of straight and
curved pieces. Both engines build the same rings, build123d with true curves and Blender with many short lines.
"""

import json
import math
import os

STIFF = {"PLA", "PETG", "ABS", "ASA", "PC", "PA", "PET"}
# Extra room per side for what a plastic shrinks, as a share of the length, and for how exactly it prints, in mm.
ROOM = {"TPU": (0.0015, 0.0, 0.0), "PLA": (0.0015, 0.15, 0.18), "PETG": (0.002, 0.12, 0.16)}


def table():
    with open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "devices.json"), encoding="utf8") as f:
        return json.load(f)


def simple(s):
    return "".join(c for c in s.lower().replace("galaxy", "") if c.isalnum())


def find(name):
    known = [d for d in table() if "corner" in d]
    for d in known:
        if simple(d["name"]) == simple(str(name)):
            return d
    raise SystemExit("The exact shape of %r is not known. Known are: %s" % (name, ", ".join(d["name"] for d in known)))


# ---- rings

def corner(a, p, grow, n=9):
    """A quarter of the outline, from the right side to the top: distances from the corner of its box, and it bends
    evenly from straight to curved like the glass of a phone does. p = 2 is a circle."""
    many = []
    for i in range(401):
        t = math.pi / 2 * i / 400
        c, s = max(math.cos(t), 0.0) ** (2 / p), max(math.sin(t), 0.0) ** (2 / p)
        nx, ny = c ** (p - 1), s ** (p - 1)
        k = math.hypot(nx, ny)
        many.append((a * (c - 1) + grow * nx / k, a * (s - 1) + grow * ny / k))
    long = [0.0]
    for u, v in zip(many, many[1:]):
        long.append(long[-1] + math.dist(u, v))
    out, j = [], 0
    for i in range(n):
        want = long[-1] * i / (n - 1)
        while j < 399 and long[j + 1] < want:
            j += 1
        k = min(max((want - long[j]) / max(long[j + 1] - long[j], 1e-9), 0.0), 1.0)
        out.append(tuple(many[j][m] + (many[j + 1][m] - many[j][m]) * k for m in (0, 1)))
    return out


def outline(w, h, a, p, grow=0.0, n=9):
    """Eight pieces around a rounded rectangle, counter-clockwise from the lower right."""
    a = min(a, w / 2, h / 2)
    q = corner(a, p, grow, n)
    ne = [(w / 2 + x, h / 2 + y) for x, y in q]
    nw = [(-x, y) for x, y in reversed(ne)]
    sw = [(-x, -y) for x, y in ne]
    se = [(x, -y) for x, y in reversed(ne)]
    return [se, [se[-1], ne[0]], ne, [ne[-1], nw[0]], nw, [nw[-1], sw[0]], sw, [sw[-1], se[0]]]


def lift(ring, to):
    return [[to(*p) for p in piece] for piece in ring]


def flat(z):
    return lambda x, y: (x, y, z)


class Kernel:
    """Turns lists of rings into solids and joins or cuts them."""

    def __init__(self, blender):
        self.blender = blender

    def loft(self, rings):
        # A straight piece without length is left out, everywhere.
        gone = {i for i in range(len(rings[0])) if all(len(r[i]) == 2 and math.dist(*r[i]) < 1e-6 for r in rings)}
        rings = [[piece for i, piece in enumerate(r) if i not in gone] for r in rings]
        if self.blender:
            return self.mesh([[p for piece in r for p in piece[:-1]] for r in rings])
        from build123d import Edge, Face, Vector, Wire, loft
        faces = []
        for r in rings:
            edges = []
            for i, piece in enumerate(r):
                if len(piece) == 2:
                    edges.append(Edge.make_line(*piece))
                    continue
                edges.append(Edge.make_spline([Vector(*p) for p in piece], tangents=[self.along(r, i, 0), self.along(r, i, 1)]))
            faces.append(Face(Wire(edges)))
        return loft(faces, ruled=True)

    @staticmethod
    def along(r, i, end):
        """Which way a curve starts or ends: along the axis it is closest to, because it runs into a straight side."""
        from build123d import Vector
        a, b = (r[i][0], r[i][1]) if end == 0 else (r[i][-2], r[i][-1])
        d = [y - x for x, y in zip(a, b)]
        k = max(range(3), key=lambda m: abs(d[m]))
        return Vector(*[math.copysign(1, d[m]) if m == k else 0 for m in range(3)])

    def mesh(self, rings):
        import bmesh
        import bpy
        b = bmesh.new()
        rows = [[b.verts.new(p) for p in r] for r in rings]
        for low, high in zip(rows, rows[1:]):
            for i in range(len(low)):
                j = (i + 1) % len(low)
                b.faces.new((low[i], low[j], high[j], high[i]))
        b.faces.new(list(reversed(rows[0])))
        b.faces.new(rows[-1])
        bmesh.ops.triangulate(b, faces=b.faces)
        bmesh.ops.recalc_face_normals(b, faces=b.faces)
        me = bpy.data.meshes.new("fit")
        b.to_mesh(me)
        b.free()
        o = bpy.data.objects.new("fit", me)
        bpy.context.scene.collection.objects.link(o)
        return o

    def join(self, a, b):
        return self.both(a, b, "UNION") if self.blender else a + b

    def cut(self, a, b):
        return self.both(a, b, "DIFFERENCE") if self.blender else a - b

    def both(self, a, b, how):
        import bpy
        b.hide_render = True   # used up: whatever is still visible at the end is taken for the model
        for solver in ("MANIFOLD", "EXACT"):
            m = a.modifiers.new("fit", "BOOLEAN")
            m.operation, m.object = how, b
            try:
                m.solver = solver
            except TypeError:   # Blender before 4.5 only has the slower one
                a.modifiers.remove(m)
                continue
            me = bpy.data.meshes.new_from_object(a.evaluated_get(bpy.context.evaluated_depsgraph_get()))
            a.modifiers.remove(m)
            if len(me.polygons):
                a.data = me
                return a
            bpy.data.meshes.remove(me)
        raise SystemExit("The shape could not be cut to fit the device")


# ---- devices

def profile(d, grow=0.0):
    """The edge of the device seen from the side, from back to front: height and how far in from the widest place."""
    side = [tuple(p) for p in d["side"]]
    if grow == 0:
        return side
    out = []
    for i, (z, i0) in enumerate(side):
        (za, ia), (zb, ib) = side[max(i - 1, 0)], side[min(i + 1, len(side) - 1)]
        # Outwards is towards less inset; the edge runs up from back to front.
        dz, di = zb - za, ib - ia
        k = math.hypot(dz, di) or 1.0
        out.append((z + grow * di / k, i0 - grow * dz / k))
    return out


def body(k, d, grow=0.0, long=0.0, thick=0.0, base=0.0, n=9):
    """The device itself, larger by `grow` on every side, `long` more at the top and bottom and `thick` more in front."""
    w, h, t = d["size"]
    a, p = d["corner"]
    rows = profile(d, grow)
    low, high = min(-max(grow, 0.0), rows[0][0]), max(t + max(grow, 0.0), rows[-1][0])
    rows = ([(low, rows[0][1])] if rows[0][0] - low > 1e-4 else []) + rows + ([(high, rows[-1][1])] if high - rows[-1][0] > 1e-4 else [])
    # All the extra thickness goes in the middle, so back and front keep their curves.
    rows = [(z + (thick if z > t / 2 else 0.0), i) for z, i in rows]
    return k.loft([lift(outline(w, h + 2 * long, a, p, -i, n), flat(z + base)) for z, i in rows])


def pill(k, at, normal, w, h, r, lofts):
    """A rounded hole through a wall. `lofts` are pairs of distance along the normal and extra size there. None may lie
    exactly on a surface of the case: CAD sometimes leaves a skin there."""
    x0, y0, z0 = at
    to = {"x": lambda s: lambda u, v: (x0 + s, y0 + u, z0 + v), "y": lambda s: lambda u, v: (x0 - u, y0 + s, z0 + v), "z": lambda s: lambda u, v: (x0 + u, y0 + v, z0 + s)}[normal]
    return k.loft([lift(outline(w + 2 * g, h + 2 * g, max(min(r + g, (w + 2 * g) / 2, (h + 2 * g) / 2), 0.2), 2.0), to(s)) for s, g in lofts])


def make_case(k, d, plastic, wall, back, lip, above, fit, buttons, rim=False):
    """Returns the case, everything that has to stay empty, and what was decided."""
    w, h, t = d["size"]
    stiff = plastic in STIFF
    share, room, deep = ROOM.get(plastic, ROOM["PETG"] if stiff else ROOM["TPU"])
    gx, gy = w / 2 * share + room + fit, h / 2 * share + room + fit
    # A hard edge has to snap over the phone, so it can only reach in a little.
    lip = min(lip if lip is not None else 1.1, 0.5 if stiff else d.get("glass", 1.0) + 0.6)
    a, p = d["corner"]
    top = back + t + deep + above
    ring = lambda g, z, n=9: lift(outline(w, h + 2 * (gy - gx), a, p, g, n), flat(z))
    out = gx + wall
    foot = min(0.8, wall * 0.5)
    shell = k.loft([ring(out - foot, 0), ring(out, foot), ring(out, top - 0.5), ring(out - 0.5, top)])
    # The larger body also grew down and up. The phone lies on the back of the case itself, so only `deep` is left above it.
    inside = body(k, d, gx, gy - gx, deep - 2 * gx, back + gx)
    clear = [inside, k.loft([ring(-lip, back + t / 2), ring(-lip, top - 0.4), ring(-lip + 0.6, top + 0.2)])]
    if rim:
        # A band of the back stays. It holds the walls together where the buttons are, and the phone lies on it like in the case.
        clear.append(k.loft([ring(-4.0, -1.0), ring(-4.0, back + t / 2 + 0.5)]))
    side = lambda s: 1 if s == "right" else -1
    mid = back + t / 2 + deep / 2

    cam = d.get("camera")
    if cam:
        # The drawing already includes the slope around the camera, so it needs hardly any room.
        m = 0.4 + room
        x0, x1 = cam["x"] - cam["w"] / 2 - m, cam["x"] + cam["w"] / 2 + m
        y0, y1 = cam["y"] - cam["h"] / 2 - m, cam["y"] + cam["h"] / 2 + m
        # Wider towards the outside, but a camera close to the edge must leave three lines of plastic to print there.
        left = min(w / 2 + x0, w / 2 - x1, h / 2 - y1 + gy - gx) + out - foot
        c = max(min(back - 0.3, 1.2, left - 1.2), 0.2)
        clear.append(pill(k, ((x0 + x1) / 2, (y0 + y1) / 2, 0), "z", x1 - x0, y1 - y0, cam["r"] + m, [(-1.0, c), (-0.05, c), (c, 0.0), (back + gx + 1.0, 0.0)]))

    covered, bumps = [], []
    for b in d.get("buttons", []):
        s, y, z = side(b["side"]), b["y"], back + b.get("z", t / 2)
        face, skin = s * (w / 2 + gx), s * (w / 2 + out)
        soft = buttons == "covered" and not stiff and not b.get("open")
        camera_control = bool(b.get("open")) and b["name"] == "Camera Control"
        if soft:
            # A thin wall that bends: a pocket behind it with a roof that prints by itself, a bump to feel outside and
            # one inside that reaches the button.
            left, high = 0.8, min(b.get("h", 3.0) + 2.6, t - 1.6)
            pocket = pill(k, (face - s * 0.6, y, z), "x", b["length"] + 4.0, high, 0.8, [(0.0, 0.0), (s * 0.65, 0.0), (s * (0.6 + wall - left), 0.05 - (wall - left))])
            gap = wall - left + gx - (b.get("rise", 0.4) + 0.1)
            if gap > 0.1:
                inner = pill(k, (skin - s * (left + gap), y, z), "x", max(b["length"] - 1.0, 2.0), 1.6, 0.8, [(0.0, 0.0), (s * (gap + 0.3), 0.3)])
                pocket = k.cut(pocket, inner)
            covered.append(pocket)
            bumps.append(pill(k, (skin - s * 0.3, y, z), "x", b["length"] + 1.0, 2.6, 1.3, [(0.0, 0.5), (s * 0.3, 0.5), (s * 0.9, -0.1)]))
        elif stiff:
            # Open to the top: a hard case has no lip to keep there, and the slot needs no bridge.
            extra = 7.0 if camera_control else 6.0
            low = max(z - (3.4 if camera_control else 3.0), 0.8)
            flare = wall + (1.4 if camera_control else 1.0)
            clear.append(pill(k, (face - s, y, (low + top + 3) / 2), "x", b["length"] + extra, top + 3 - low, 2.0, [(0.0, 0.0), (s * 1.05, 0.0), (s * (wall + 2.0), flare)]))
        elif camera_control:
            # Capacitive sapphire sensor on iPhone 16/17/18: wide finger recess (>= length + 6 mm) with a generous
            # >=49° self-supporting outer chamfer so a thumb slides cleanly across the sensor without supports.
            wide = b["length"] + 6.8
            high = min(b.get("h", 3.03) + 2.6, t - 2.0)
            low_z, high_z = max(z - high / 2, 0.9), min(z + high / 2, top - 0.9)
            z_mid, high = (low_z + high_z) / 2, high_z - low_z
            outer_flare = max(min(wall * 1.05, 1.8, low_z - 0.9, top - 0.9 - high_z), 0.4)
            chamfer_start = max(wall - outer_flare / 1.15, 0.25)
            end_flare = outer_flare * (wall + 1.0 - chamfer_start) / max(wall - chamfer_start, 0.2)
            clear.append(pill(k, (face - s, y, z_mid), "x", wide, high, high / 2, [(0.0, 0.0), (s * (1.0 + chamfer_start), 0.0), (s * (wall + 2.0), end_flare)]))
        else:
            high = min(b.get("h", 3.0) + 2.6, t - 2.0)
            clear.append(pill(k, (face - s, y, z), "x", b["length"] + 4.0, high, high / 2, [(0.0, 0.0), (s * (1.0 + wall * 0.4), 0.0), (s * (wall + 2.0), min(wall * 0.6 + 1.0, 1.4))]))

    for hole in d.get("holes", []):
        s = 1 if hole.get("end") == "top" else -1
        face = s * (h / 2 + gy)
        plug = hole.get("plug")
        if plug:
            # Clear Apple's 12.4 × 6.5 mm connector shroud cleanly in both TPU and stiff plastics.
            wide, high = max(hole["w"] + 5.4, 14.4), 7.6
            rad = 2.0
        else:
            wide, high = hole["w"] + 2.0, min(hole.get("h", 1.5) + 1.8, t - 2.0)
            rad = high / 2
        z = back + hole.get("z", t / 2)
        # Wider towards the outside, but a bridge of plastic stays above and below, also on a thin phone.
        low, over = max(z - high / 2, 0.6), min(z + high / 2, top - 0.6)
        z, high = (low + over) / 2, over - low
        rad = min(rad, high / 2)
        flare = max(min(wall + 0.7, 1.4 if plug else 1.6, low - 0.6, top - 0.6 - over), 0.0)
        clear.append(pill(k, (hole["x"], face - s, z), "y", wide, high, rad, [(0.0, 0.0), (s * 1.3, 0.0), (s * (wall + 2.0), flare)]))

    if stiff:
        # Slits next to the corners let the sides bend while the phone clicks in.
        for x in (-1, 1):
            for y in (-1, 1):
                clear.append(k.loft([lift(outline(0.8, wall + 4, 0.1, 2.0), lambda u, v, z=z: (x * (w / 2 - a - 1) + u, y * (h / 2 + gy) + v, z)) for z in (back + 1.6, top + 1)]))
                clear.append(k.loft([lift(outline(wall + 4, 0.8, 0.1, 2.0), lambda u, v, z=z: (x * (w / 2 + gx) + u, y * (h / 2 - a - 1) + v, z)) for z in (back + 1.6, top + 1)]))

    for b in bumps:
        shell = k.join(shell, b)
    clear += covered
    for c in clear:
        shell = k.cut(shell, c)
    return shell, clear, {"room": [round(gx, 3), round(gy, 3), round(deep, 3)], "lip": round(lip, 2), "back": back, "wall": wall, "above": above}


def back_area(k, d, border, back):
    """The outline of the back, `border` in from the edge, without the camera and a rim around it."""
    w, h, t = d["size"]
    a, p = d["corner"]
    area = k.loft([lift(outline(w, h, a, p, -min(border, a * 0.6)), flat(z)) for z in (-1.0, back + 0.4)])
    cam = d.get("camera")
    if cam:
        area = k.cut(area, pill(k, (cam["x"], cam["y"], 0), "z", cam["w"] + 2 * border + 2, cam["h"] + 2 * border + 2, cam["r"] + border, [(-2.0, 0.0), (back + 2.0, 0.0)]))
    return area
