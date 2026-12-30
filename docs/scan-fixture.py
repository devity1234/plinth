"""Write a synthetic 10 x 20 x 30 mm Plinth v1 scan ZIP. Python 3 standard library."""

import hashlib
import json
import struct
import sys
import zipfile
from pathlib import Path


def bundle(path):
    vertices = [(x, y, z) for z in (0, 30) for y in (0, 20) for x in (0, 10)]
    faces = [
        ((0, 0, -1), (0, 2, 3, 1)),
        ((0, 0, 1), (4, 5, 7, 6)),
        ((0, -1, 0), (0, 1, 5, 4)),
        ((0, 1, 0), (2, 6, 7, 3)),
        ((-1, 0, 0), (0, 4, 6, 2)),
        ((1, 0, 0), (1, 3, 7, 5)),
    ]
    data = bytearray(struct.pack("<80sI", b"Plinth v1 synthetic metric box", 12))
    for normal, (a, b, c, d) in faces:
        for i, j, k in ((a, b, c), (a, c, d)):
            data.extend(struct.pack("<12fH", *normal, *vertices[i], *vertices[j], *vertices[k], 0))
    manifest = {
        "schemaVersion": 1,
        "captureId": "00000000000040008000000000000001",
        "capturedAt": "2026-12-30T00:00:00Z",
        "device": {"platform": "ios", "model": "Synthetic fixture", "osVersion": "fixture-v1"},
        "sensors": [],
        "mode": "object",
        "buildGoal": "clone_mesh",
        "prompt": "Keep the box at its measured dimensions.",
        "world": "right_handed_m",
        "gravity": [0, 0, -1],
        "bounds": {"min": [-0.001, -0.001, -0.001], "max": [0.011, 0.021, 0.031]},
        "caliper": {"pointA": [0, 0, 0], "pointB": [0, 0, 0.03], "knownMm": 30},
        "coverage": {"azimuthBins": 1, "elevationBins": 1, "hits": [0],
                     "validDepthFraction": None, "trackingFraction": None},
        "keyframes": [],
        "meshes": [{
            "path": "f000001.stl",
            "metersPerUnit": 0.001,
            "meshToWorld": {"translationM": [0, 0, 0], "quaternionXyzw": [0, 0, 0, 1]},
        }],
        "files": [{"path": "f000001.stl", "bytes": len(data), "sha256": hashlib.sha256(data).hexdigest()}],
    }
    with zipfile.ZipFile(path, "x") as archive:
        archive.writestr(zipfile.ZipInfo("scan.json"), json.dumps(manifest, indent=2).encode())
        archive.writestr(zipfile.ZipInfo("f000001.stl"), data)
    print("X-Bundle-SHA256:", hashlib.sha256(path.read_bytes()).hexdigest())


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit("Usage: python docs/scan-fixture.py <new-output-file.zip>")
    bundle(Path(sys.argv[1]))
