"""Runs one AI-written model script and writes the result as an STL in millimetres.

Used two ways with the same arguments:
  python run_model.py -- script.py out.stl info.json overrides.json [base.stl]          (CAD kernel)
  blender -b --factory-startup -P run_model.py -- script.py out.stl info.json overrides.json [base.stl]

The script is checked before it runs: modelling libraries only, no files, no network, no other programs.
That stops accidents and the obvious tricks. It is not a sandbox.
"""

import ast
import builtins
import functools
import json
import os
import struct
import sys

args = sys.argv[sys.argv.index("--") + 1:]
SCRIPT, OUT, INFO, OVERRIDES = args[:4]
BASE = args[4] if len(args) > 4 else None

try:
    import bpy
    IN_BLENDER = True
except ImportError:
    IN_BLENDER = False

ALLOWED = {"math", "random", "itertools", "functools", "typing", "dataclasses", "copy", "collections", "enum", "numpy"}
ALLOWED |= {"bpy", "bmesh", "mathutils"} if IN_BLENDER else {"build123d"}
BANNED_NAMES = {"open", "exec", "eval", "compile", "__import__", "globals", "locals", "vars", "input", "breakpoint",
                "getattr", "setattr", "delattr", "memoryview", "help", "exit", "quit"}
# Attributes that reach files, other programs or Blender's own scripting.
BANNED_ATTRS = {"wm", "app", "utils", "handlers", "script", "text", "texts", "libraries", "filepath", "driver_add", "drivers",
                "tofile", "fromfile", "save", "savez", "savez_compressed", "savetxt", "load", "loadtxt", "genfromtxt",
                "memmap", "ctypeslib", "f2py", "system", "popen", "import_scene", "export_scene", "export_mesh",
                "import_mesh", "sound", "image", "images", "preferences", "extensions", "f_globals", "gi_frame", "distutils"}


def guard(tree):
    for node in ast.walk(tree):
        names = []
        if isinstance(node, ast.Import):
            names = [a.name for a in node.names]
        elif isinstance(node, ast.ImportFrom):
            names = [node.module or ""]
            for a in node.names:
                if a.name in BANNED_ATTRS or a.name.startswith(("export_", "import_", "_")):
                    raise SystemExit("NOT ALLOWED: importing %s" % a.name)
        for n in names:
            if n.split(".")[0] not in ALLOWED:
                raise SystemExit("NOT ALLOWED: import %s. Use only %s" % (n, ", ".join(sorted(ALLOWED))))
        if isinstance(node, ast.Name) and (node.id in BANNED_NAMES or node.id.startswith(("__", "export_", "import_"))):
            raise SystemExit("NOT ALLOWED: %s (line %d)" % (node.id, node.lineno))
        if isinstance(node, ast.Attribute) and (node.attr in BANNED_ATTRS or node.attr.startswith(("__", "export_", "import_"))):
            raise SystemExit("NOT ALLOWED: .%s (line %d)" % (node.attr, node.lineno))


specs = []
overrides = json.load(open(OVERRIDES, encoding="utf8"))


def params(table):
    """params({"height": (60, 20, 120, "Height")}) -> {"height": 60}, with the user's own values put in."""
    out = {}
    for key, spec in table.items():
        value, low, high = spec[:3]
        label = spec[3] if len(spec) > 3 else key.replace("_", " ").capitalize()
        value = min(max(overrides.get(key, value), low), high)
        if all(isinstance(x, int) for x in spec[:3]):
            value = int(round(value))
        specs.append({"key": key, "label": label, "value": value, "min": low, "max": high,
                      "step": 1 if isinstance(value, int) else None})
        out[key] = value
    return out


class Piece:
    """One part of a build that is printed on its own and put together afterwards."""
    __slots__ = ("name", "shape", "down", "into", "how", "colour")


def direction(value, what):
    """"+X" or (1, 0, 0), as a list of three numbers."""
    if value is None:
        return None
    if isinstance(value, str) and len(value) == 2 and value[0] in "+-" and value[1].upper() in "XYZ":
        return [(1.0 if value[0] == "+" else -1.0) if c == value[1].upper() else 0.0 for c in "XYZ"]
    try:
        v = [float(x) for x in value]
        length = sum(x * x for x in v) ** 0.5
        if len(v) == 3 and 1e-6 < length < 1e6:
            return [x / length for x in v]
    except (TypeError, ValueError):
        pass
    raise SystemExit('%s must be a direction like "+X", "-Z" or (0, 0, 1), not %r' % (what, value))


def piece(name, shape, down=None, into=None, how="", colour=None):
    """piece("Trigger", shape, down="-Y", into="-X", how="Drop it onto the pin") for the list called parts."""
    p = Piece()
    p.name = " ".join(str(name).split())[:40]
    if not p.name:
        raise SystemExit("Every piece needs a name")
    p.shape, p.how, p.colour = shape, " ".join(str(how).split())[:200], colour
    p.down, p.into = direction(down, "down of " + p.name), direction(into, "into of " + p.name)
    if colour is not None and not is_colour(colour):
        raise SystemExit("The colour of %s must look like #FFFFFF, not %r" % (p.name, colour))
    return p


def pieces(scope):
    """The list called parts, if the script made a build out of pieces."""
    found = scope.get("parts")
    if not isinstance(found, (list, tuple)) or not any(isinstance(p, Piece) for p in found):
        return []
    if not all(isinstance(p, Piece) for p in found):
        raise SystemExit("Everything in parts must be made with piece(name, shape, ...)")
    if len(found) > 24:
        raise SystemExit("parts has %d pieces; use at most 24" % len(found))
    names = [p.name.lower() for p in found]
    for n in names:
        if names.count(n) > 1:
            raise SystemExit("Two pieces are called %s; give each its own name" % n)
    return list(found)


# What the model has to fit: its name, its shape, whether it is a case for it, and what has to stay empty in that case.
guests = []


def exact():
    """The shapes of real devices. Only read when a script asks for one."""
    sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
    sys.dont_write_bytecode = True
    import fitting
    return fitting, fitting.Kernel(IN_BLENDER)


def quiet(shape):
    """A helper shape that is not part of the model."""
    if IN_BLENDER:
        shape.hide_render = True
    return shape


def device(name, grow=0.0):
    """The exact shape of a phone, on its back with the top at +Y, larger by `grow` on every side."""
    fitting, k = exact()
    return quiet(fitting.body(k, fitting.find(name), float(grow)))


def case(name, wall=1.6, back=1.6, lip=None, above=1.1, fit=0.0, buttons="covered"):
    """A finished case that fits the phone exactly, on its back with its outside on z = 0."""
    fitting, k = exact()
    d = fitting.find(name)
    if guests:
        raise SystemExit("Make one case per script")
    plastic = str(overrides.get("_plastic", "TPU")).upper()
    shell, clear, facts = fitting.make_case(k, d, plastic, min(max(float(wall), 1.2), 4.0), min(max(float(back), 1.0), 4.0), lip, min(max(float(above), 0.3), 4.0), float(fit), buttons, bool(overrides.get("_rim")))
    guests.append({"name": d["name"], "shape": quiet(fitting.body(k, d, base=facts["back"])), "case": True, "clear": [quiet(c) for c in clear], "shell": shell, "facts": facts})
    return shell


def back_area(name, border=4.0, back=1.6):
    """The part of the back of a case that may be cut open: away from the edge and the camera."""
    fitting, k = exact()
    return quiet(fitting.back_area(k, fitting.find(name), float(border), float(back)))


def placed(scope):
    """Everything the model has to fit: from case(...), and from fits = {"iPhone 16 Pro": shape} at its place."""
    wish = scope.get("fits") or {}
    if not isinstance(wish, dict):
        raise SystemExit('fits must look like {"iPhone 16 Pro": shape}')
    fitting = exact()[0] if wish else None
    for name, shape in list(wish.items())[:4]:
        guests.append({"name": fitting.find(name)["name"], "shape": shape, "case": False, "clear": [], "shell": None, "facts": {}})
    return guests


def told():
    return [{"name": g["name"], "case": g["case"]} for g in guests]


def is_colour(c):
    return isinstance(c, str) and len(c) == 7 and c[0] == "#" and all(x in "0123456789abcdefABCDEF" for x in c[1:])


def describe(p, count):
    return {"name": p.name, "count": count, "down": p.down, "into": p.into, "how": p.how, "colour": p.colour}


def write_stl(vertices, triangles, to=None):
    with open(to or OUT, "wb") as f:
        f.write(b"\0" * 80 + struct.pack("<I", len(triangles)))
        for tri in triangles:
            f.write(b"\0" * 12)
            for i in tri:
                f.write(struct.pack("<3f", *vertices[i]))
            f.write(b"\0\0")


def colours(scope):
    """paint = {"#RRGGBB": shape or list of shapes}, checked. Each one is written to paint1.stl, paint2.stl and so on."""
    wish = scope.get("paint") or {}
    if not isinstance(wish, dict):
        raise SystemExit('paint must look like {"#FFFFFF": shape}')
    out = []
    for colour, shapes in list(wish.items())[:8]:
        if not is_colour(colour):
            raise SystemExit("paint colours must look like #FFFFFF, not %r" % (colour,))
        out.append((colour, list(shapes) if isinstance(shapes, (list, tuple)) else [shapes]))
    return out


def solid_of(shape):
    from build123d import Compound, Shape
    if hasattr(shape, "part") and not isinstance(shape, Shape):   # a BuildPart context
        shape = shape.part
    if isinstance(shape, (list, tuple)):
        shape = Compound(children=[solid_of(s) for s in shape])
    return shape


def join_stl(shapes, to, diagonal):
    """Writes shapes one after the other into one file and says how many triangles each has."""
    from build123d import export_stl
    bodies = []
    for s in shapes:
        export_stl(s, "part.stl", tolerance=min(0.05, diagonal / 2000), angular_tolerance=0.15)
        with open("part.stl", "rb") as f:
            bodies.append(f.read()[84:])
        os.remove("part.stl")
    with open(to, "wb") as f:
        f.write(b"\0" * 80 + struct.pack("<I", sum(len(b) for b in bodies) // 50) + b"".join(bodies))
    return [len(b) // 50 for b in bodies]


def emptied(shape):
    """Decoration may not reach into the place of the phone or its openings, and a fit test is only the rim."""
    from build123d import Align, Box, Pos
    for g in guests:
        for c in g["clear"] if shape is not g["shell"] else []:
            shape = shape - c
        if g["case"] and overrides.get("_rim"):
            z = g["facts"]["back"] + 0.3
            shape = shape - Pos(0, 0, z) * Box(900, 900, 90, align=(Align.CENTER, Align.CENTER, Align.MAX))
    return shape


def finish_cad(scope):
    from build123d import export_stl
    build = pieces(scope)
    placed(scope)
    if build:
        solids = []
        for p in build:
            found = [s for s in emptied(solid_of(p.shape)).solids() if s.volume > 0.01]
            if len(found) != 1:
                raise SystemExit("The piece %s is %s; each piece must be one connected solid" % (p.name, "%d separate solids" % len(found) if found else "empty"))
            solids.append(found[0])
        boxes = [s.bounding_box() for s in solids]
        span = [max(getattr(b.max, c) for b in boxes) - min(getattr(b.min, c) for b in boxes) for c in "XYZ"]
        diagonal = sum(x * x for x in span) ** 0.5
        built = [describe(p, n) for p, n in zip(build, join_stl(solids, OUT, diagonal))]
    else:
        shape = scope.get("result")
        if shape is None:
            raise SystemExit("The script must put the finished shape in a variable called result")
        shape = emptied(solid_of(shape))
        if not shape.solids():
            raise SystemExit("result has no solid in it (volume is zero)")
        diagonal = shape.bounding_box().diagonal
        export_stl(shape, OUT, tolerance=min(0.05, diagonal / 2000), angular_tolerance=0.15)
        built = []
    done = []
    for colour, shapes in colours(scope):
        # A new list each time: joining shapes in a compound takes them out of the one they were in.
        solids = [s for x in shapes for s in solid_of(x).solids()]
        if not solids:
            raise SystemExit("The shape for paint %s is not a solid" % colour)
        done.append(colour)
        join_stl(solids, "paint%d.stl" % len(done), diagonal)
    for i, g in enumerate(guests):
        join_stl(solid_of(g["shape"]).solids(), "guest%d.stl" % (i + 1), 200)
    return done, built


def clear_blender():
    for collection in (bpy.data.objects, bpy.data.meshes, bpy.data.curves, bpy.data.metaballs, bpy.data.materials):
        for item in list(collection):
            collection.remove(item)
    s = bpy.context.scene.unit_settings
    s.system, s.scale_length, s.length_unit = "METRIC", 0.001, "MILLIMETERS"   # 1 unit = 1 mm


def finish_blender(scope):
    import bmesh
    scene = bpy.context.scene
    build = pieces(scope)
    placed(scope)
    if bpy.context.object and bpy.context.object.mode != "OBJECT":
        bpy.ops.object.mode_set(mode="OBJECT")
    bpy.context.view_layer.update()
    wanted = scope.get("result")
    if wanted is None:
        wanted = [o for o in scene.objects if o.type in {"MESH", "CURVE", "META", "SURFACE", "FONT"} and not o.hide_render and not o.hide_viewport]
    elif not isinstance(wanted, (list, tuple)):
        wanted = [wanted]
    graph = bpy.context.evaluated_depsgraph_get()

    def gather(objects):
        joined = bmesh.new()
        for o in objects:
            e = o.evaluated_get(graph)
            mesh = e.to_mesh()
            if mesh is None:
                continue
            part = bmesh.new()
            part.from_mesh(mesh)
            part.transform(o.matrix_world)
            if o.matrix_world.determinant() < 0:   # mirrored by a negative scale
                bmesh.ops.reverse_faces(part, faces=part.faces)
            tmp = bpy.data.meshes.new("part")
            part.to_mesh(tmp)
            part.free()
            joined.from_mesh(tmp)
            e.to_mesh_clear()
        return joined

    done = []
    for colour, objects in colours(scope):
        area = gather(objects)
        if not area.faces:
            raise SystemExit("The object for paint %s has no surface" % colour)
        bmesh.ops.triangulate(area, faces=area.faces)
        bmesh.ops.recalc_face_normals(area, faces=area.faces)
        area.verts.index_update()
        done.append(colour)
        write_stl([tuple(v.co) for v in area.verts], [[v.index for v in f.verts] for f in area.faces], "paint%d.stl" % len(done))
        area.free()
    for i, g in enumerate(guests):
        body = gather(list(g["shape"]) if isinstance(g["shape"], (list, tuple)) else [g["shape"]])
        bmesh.ops.triangulate(body, faces=body.faces)
        body.verts.index_update()
        write_stl([tuple(v.co) for v in body.verts], [[v.index for v in f.verts] for f in body.faces], "guest%d.stl" % (i + 1))
        body.free()
    # Gathered before anything is added to the scene for fusing.
    each = [(p, gather(list(p.shape) if isinstance(p.shape, (list, tuple)) else [p.shape])) for p in build] or [(None, gather(wanted))]
    vertices, triangles, built = [], [], []
    for p, joined in each:
        if not joined.faces:
            raise SystemExit("The piece %s is empty" % p.name if p else "The script left no solid objects in the scene")
        v, t = fuse(joined, 450_000 // len(each))
        triangles += [[i + len(vertices) for i in tri] for tri in t]
        vertices += v
        if p:
            built.append(describe(p, len(t)))
    write_stl(vertices, triangles)
    return done, built


def fuse(joined, most):
    """Turns overlapping shapes into one watertight skin. Returns its corners and triangles."""
    import bmesh
    scene = bpy.context.scene
    bmesh.ops.remove_doubles(joined, verts=joined.verts, dist=0.0005)
    joined.verts.index_update()
    islands, seen = 0, set()
    for v in joined.verts:
        if v.index in seen:
            continue
        islands += 1
        stack = [v]
        while stack:
            x = stack.pop()
            if x.index in seen:
                continue
            seen.add(x.index)
            stack.extend(e.other_vert(x) for e in x.link_edges)
        if islands > 1:
            break
    messy = islands > 1 or any(not e.is_manifold for e in joined.edges)
    mesh = bpy.data.meshes.new("result")
    joined.to_mesh(mesh)
    joined.free()
    obj = bpy.data.objects.new("result", mesh)
    scene.collection.objects.link(obj)
    if messy:
        # Overlapping shapes become one solid skin, fine enough not to lose printable detail.
        size = max(obj.dimensions) or max(max(abs(c) for c in v.co) for v in mesh.vertices)
        m = obj.modifiers.new("fuse", "REMESH")
        m.mode, m.voxel_size, m.adaptivity = "VOXEL", max(0.22, size / 420), 0.0
        s = obj.modifiers.new("smooth", "CORRECTIVE_SMOOTH")
        s.iterations, s.use_only_smooth, s.factor = 3, True, 0.5
        bpy.context.view_layer.update()
    e = obj.evaluated_get(bpy.context.evaluated_depsgraph_get())
    count = len(e.data.polygons)
    if count > most:
        d = obj.modifiers.new("lighter", "DECIMATE")
        d.ratio = most / count
        bpy.context.view_layer.update()
        e = obj.evaluated_get(bpy.context.evaluated_depsgraph_get())
    # Fusing rounds a little, so what has to fit exactly is cut out afterwards.
    tools = [c for g in guests for c in g["clear"]]
    low = [g["facts"]["back"] + 0.3 for g in guests if g["case"] and overrides.get("_rim")]
    if tools or low:
        obj = bpy.data.objects.new("exact", bpy.data.meshes.new_from_object(e))
        scene.collection.objects.link(obj)
        if low:
            bpy.ops.mesh.primitive_cube_add(size=1, location=(0, 0, low[0] - 50))
            bpy.context.object.scale = (900, 900, 100)
            bpy.context.view_layer.update()
            tools.append(bpy.context.object)
        # Together first: every cut through the fine skin takes seconds, and between small shapes none.
        k = exact()[1]
        e = k.cut(obj, functools.reduce(k.join, tools))
    final = bmesh.new()
    final.from_mesh(e.data)
    bmesh.ops.triangulate(final, faces=final.faces)
    bmesh.ops.recalc_face_normals(final, faces=final.faces)
    if final.calc_volume(signed=True) < 0:
        bmesh.ops.reverse_faces(final, faces=final.faces)
    final.verts.ensure_lookup_table()
    final.verts.index_update()
    return [tuple(v.co) for v in final.verts], [[v.index for v in f.verts] for f in final.faces]


def main():
    source = open(SCRIPT, encoding="utf8").read()
    tree = ast.parse(source, "model.py")
    guard(tree)
    scope = {"__name__": "model", "params": params, "piece": piece, "device": device, "case": case, "back_area": back_area}
    if IN_BLENDER:
        clear_blender()
        if BASE:
            bpy.ops.wm.stl_import(filepath=BASE)
            scope["base"] = bpy.context.selected_objects[0]
    real_import = builtins.__import__

    def limited_import(name, g=None, l=None, fromlist=(), level=0):
        if g is not None and g.get("__name__") == "model" and name.split(".")[0] not in ALLOWED:
            raise ImportError("only modelling libraries are available")
        return real_import(name, g, l, fromlist, level)

    safe = {k: v for k, v in vars(builtins).items() if k not in BANNED_NAMES}
    safe["__import__"] = limited_import
    scope["__builtins__"] = safe
    exec(compile(tree, "model.py", "exec"), scope)
    done, built = (finish_blender if IN_BLENDER else finish_cad)(scope)
    with open(INFO, "w", encoding="utf8") as f:
        json.dump({"params": specs, "paint": done, "parts": built, "fits": told()}, f)


try:
    main()
except SystemExit as e:
    print("PLINTH_ERROR " + str(e), file=sys.stderr, flush=True)
    os._exit(3)
except BaseException as e:   # the AI gets this text back to fix its script
    import traceback
    where = [f for f in traceback.extract_tb(e.__traceback__) if f.filename == "model.py"]
    line = " (model.py line %d)" % where[-1].lineno if where else ""
    if isinstance(e, SyntaxError):
        line = " (model.py line %s)" % e.lineno
    print("PLINTH_ERROR %s: %s%s" % (type(e).__name__, e, line), file=sys.stderr, flush=True)
    os._exit(3)
sys.stdout.flush()
os._exit(0)
