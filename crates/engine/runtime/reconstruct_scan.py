"""Optional vectorized preprocessing. Rust owns integration and extraction."""
import json
import sys
from pathlib import Path
import numpy as np

def bilateral(z, w):
    sigma = np.maximum(0.5, z * 0.006)
    total = np.zeros_like(z)
    mass = np.zeros_like(z)
    src = np.pad(z, 2)
    weights = np.pad(w, 2)
    h, width = z.shape
    for y in range(5):
        for x in range(5):
            sl = np.s_[y:y+h, x:x+width]
            other = src[sl]
            dz = (other - z) / sigma
            a = weights[sl] * np.exp(-0.5 * (dz**2 + ((x-2)**2 + (y-2)**2) / 2.25))
            a[(other <= 0) | (np.abs(dz) > 3)] = 0
            total += a * other
            mass += a
    return np.divide(total, mass, out=np.zeros_like(z), where=(mass > 0) & (z > 0) & (w > 0))

def run():
    scale = float(sys.argv[1])
    for frame in json.loads(Path("scan.json").read_bytes())["keyframes"]:
        if "depth" not in frame or frame["tracking"] != "normal":
            continue
        d = frame["depth"]
        k = d["intrinsics"]
        shape = (k["height"], k["width"])
        z = np.fromfile(d["path"], dtype="<u2").reshape(shape).astype(float)
        z[z == 65535] = 0
        z *= scale * d["unitMm"]
        if "confidence" in d:
            c = d["confidence"]
            w = np.fromfile(c["path"], dtype="u1").reshape(shape).astype(float)
            w = w * 0.5 if c["encoding"] == "arkit_012" else (w / 255)**2
        else:
            w = np.full(shape, 0.35)
        bilateral(z, w).astype("<f8").tofile(d["path"] + ".filtered")

if __name__ == "__main__":
    run()
