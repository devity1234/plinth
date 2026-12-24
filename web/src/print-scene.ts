import * as THREE from "three";

/** A sliced print as the engine sends it (see path.rs for the layout). */
export class Toolpath {
  readonly layers: number;
  readonly lines: number;
  private head: DataView;
  readonly xy: Int16Array;
  readonly extra: Uint8Array;
  constructor(buf: ArrayBuffer) {
    const d = new DataView(buf);
    if (d.getUint32(0, false) !== 0x504c5031) throw new Error("not a toolpath");
    this.layers = d.getUint32(4, true);
    this.lines = d.getUint32(8, true);
    this.head = new DataView(buf, 12, this.layers * 16);
    const at = 12 + this.layers * 16;
    this.xy = new Int16Array(buf, at, this.lines * 4);
    this.extra = new Uint8Array(buf, at + this.lines * 8, this.lines * 3);
  }
  z = (l: number) => this.head.getFloat32(l * 16, true);
  thick = (l: number) => this.head.getFloat32(l * 16 + 4, true);
  /** Share of the print time at the end of a layer. */
  until = (l: number) => (l < 0 ? 0 : this.head.getFloat32(l * 16 + 8, true));
  end = (l: number) => (l < 0 ? 0 : this.head.getUint32(l * 16 + 12, true));
  layerAt(f: number) {
    let a = 0, b = this.layers - 1;
    while (a < b) {
      const m = (a + b) >> 1;
      if (this.until(m) < f) a = m + 1;
      else b = m;
    }
    return a;
  }
}

const INSIDE = 2;
/** Infill is hidden by the layers above it, so only the top few layers get theirs drawn. */
const DEEP = 5;
/** Lines that are prepared and sent to the graphics card in one frame. All at once would stop the picture for a moment. */
const BLOCK = 8192;

/**
 * Nothing to see, but it has the same kinds of surface as a print. The graphics card needs a moment to get ready for
 * each kind the first time, so that happens when the view opens and not in the middle of someone looking at it.
 */
export function primer(...also: THREE.Material[]) {
  const g = new THREE.Group(), shape = new THREE.CylinderGeometry(0.5, 0.5, 1, 4, 1, true);
  for (const coloured of [false, true]) {
    const m = new THREE.InstancedMesh(shape, new THREE.MeshStandardMaterial({ roughness: 0.55 }), 1);
    if (coloured) m.setColorAt(0, new THREE.Color());
    g.add(m);
  }
  for (const m of [new THREE.MeshStandardMaterial(), ...also]) g.add(new THREE.Mesh(shape, m));
  // Too small to be seen. Hidden things are not prepared.
  g.scale.setScalar(1e-6);
  g.traverse((m) => { m.frustumCulled = false; m.castShadow = m.receiveShadow = true; });
  return g;
}

/** One real extruded line each, in the order the printer lays them down. */
export class Print {
  readonly group = new THREE.Group();
  layer = -1;
  z = 0;
  private outer: THREE.InstancedMesh[] = [];
  private outerAt: Uint32Array;
  private inner: THREE.InstancedMesh;
  private innerAt = new Uint32Array(0);
  private lengths = new Float32Array(1);
  private nozzle = new THREE.Group();
  private material: THREE.MeshStandardMaterial;
  private bead: THREE.CylinderGeometry;
  private layerOf: Uint32Array;
  private height: Float32Array;
  private thick: Float32Array;

  constructor(readonly path: Toolpath, colour: string, tools: string[] | null) {
    // Four sides with rounded shading look like a round line at this size and cost a third of it.
    this.bead = new THREE.CylinderGeometry(0.5, 0.5, 1, 4, 1, true);
    this.bead.rotateZ(-Math.PI / 2).translate(0.5, 0, 0);
    this.material = new THREE.MeshStandardMaterial({ color: tools ? 0xffffff : colour, roughness: 0.55 });

    this.layerOf = new Uint32Array(path.lines);
    for (let l = 0; l < path.layers; l++) this.layerOf.fill(l, path.end(l - 1), path.end(l));
    this.height = Float32Array.from({ length: path.layers }, (_, l) => path.z(l));
    this.thick = Float32Array.from({ length: path.layers }, (_, l) => path.thick(l));
    let n = 0;
    for (let i = 0; i < path.lines; i++) if (path.extra[i * 3] !== INSIDE) n++;
    this.outerAt = new Uint32Array(n);
    for (let i = 0, k = 0; i < path.lines; i++) if (path.extra[i * 3] !== INSIDE) this.outerAt[k++] = i;
    let most = 0;
    for (let l = 0; l < path.layers; l++) most = Math.max(most, path.end(l) - path.end(Math.max(-1, l - DEEP)));
    this.inner = this.lines(Math.max(most, 1));
    this.paint = tools?.map((t) => new THREE.Color(t));

    const brass = new THREE.MeshStandardMaterial({ color: 0xc8a45a, roughness: 0.35, metalness: 0.7 });
    const steel = new THREE.MeshStandardMaterial({ color: 0x8b959c, roughness: 0.45, metalness: 0.5 });
    const tip = new THREE.Mesh(new THREE.CylinderGeometry(3.4, 0.5, 4, 24), brass);
    const body = new THREE.Mesh(new THREE.CylinderGeometry(4, 4, 7, 6), steel);
    tip.rotation.x = body.rotation.x = Math.PI / 2;
    tip.position.z = 2;
    body.position.z = 7.5;
    this.nozzle.add(tip, body);
    this.nozzle.visible = false;
    this.group.add(this.inner, this.nozzle);
  }
  private lines(room: number) {
    const m = new THREE.InstancedMesh(this.bead, this.material, room);
    m.frustumCulled = false;
    m.castShadow = m.receiveShadow = true;
    m.count = 0;
    return m;
  }
  /** Prepares the next block of lines. Returns whether there are more. */
  prepare(): boolean {
    const from = this.outer.length * BLOCK, to = Math.min(this.outerAt.length, from + BLOCK);
    if (from >= to) return false;
    const m = this.lines(to - from);
    for (let k = from; k < to; k++) {
      this.place(m, k - from, this.outerAt[k]);
      if (this.paint) m.setColorAt(k - from, this.paint[this.path.extra[this.outerAt[k] * 3 + 2]] ?? this.paint[0]);
    }
    this.outer.push(m);
    this.group.add(m);
    return to < this.outerAt.length;
  }
  private paint?: THREE.Color[];

  /** Writes straight into the list the graphics card reads: a print has hundreds of thousands of these. */
  private place(mesh: THREE.InstancedMesh, k: number, i: number) {
    const { xy, extra } = this.path, m = mesh.instanceMatrix.array, o = k * 16;
    const x = xy[i * 4] / 50, y = xy[i * 4 + 1] / 50;
    const dx = xy[i * 4 + 2] / 50 - x, dy = xy[i * 4 + 3] / 50 - y;
    const len = Math.sqrt(dx * dx + dy * dy) || 1e-3, w = extra[i * 3 + 1] / 100;
    const l = this.layerOf[i], h = this.thick[l];
    const ux = dx / len, uy = dy / len, long = len + w * 0.7, wide = w * 1.15;
    // Column by column; the entries left out are always 0.
    m[o] = ux * long;
    m[o + 1] = uy * long;
    m[o + 4] = -uy * wide;
    m[o + 5] = ux * wide;
    m[o + 10] = h * 1.25;
    m[o + 12] = x - ux * w * 0.35;
    m[o + 13] = y - uy * w * 0.35;
    m[o + 14] = this.height[l] - h / 2;
    m[o + 15] = 1;
  }

  setColour(hex: string) {
    if (!this.paint) this.material.color.set(hex);
  }

  /** Shows the print at a share of its time. Returns whether a new layer began. */
  at(f: number): boolean {
    const p = this.path;
    const l = p.layerAt(f), from = p.end(l - 1), to = p.end(l);
    const fresh = l !== this.layer;
    if (fresh) this.enter(l, from, to);
    // A layer without lines, as some printer files have between two others: the nozzle has nowhere to be.
    if (from === to) {
      this.reach(from);
      this.nozzle.visible = false;
      return fresh;
    }
    const t0 = p.until(l - 1), t1 = p.until(l);
    const want = THREE.MathUtils.clamp((f - t0) / (t1 - t0 || 1), 0, 1) * this.lengths[to - from];
    let a = 0, b = to - from;
    while (a < b) {
      const m = (a + b) >> 1;
      if (this.lengths[m + 1] < want) a = m + 1;
      else b = m;
    }
    const i = f >= 1 ? to : from + a;
    this.reach(i);
    const k = Math.min(i, Math.max(to - 1, 0)), part = (want - this.lengths[k - from]) / (this.lengths[k - from + 1] - this.lengths[k - from] || 1);
    const c = (o: number) => p.xy[k * 4 + o] / 50;
    this.nozzle.position.set(c(0) + (c(2) - c(0)) * part, c(1) + (c(3) - c(1)) * part, this.z);
    this.nozzle.visible = f > 0 && f < 1;
    return fresh;
  }

  /** Draws every line before this one. */
  private reach(i: number) {
    const shown = below(this.outerAt, i);
    this.outer.forEach((m, b) => (m.count = Math.max(0, Math.min(BLOCK, shown - b * BLOCK))));
    this.inner.count = below(this.innerAt, i);
  }

  private enter(l: number, from: number, to: number) {
    const p = this.path;
    this.layer = l;
    this.z = p.z(l);
    this.lengths = new Float32Array(to - from + 1);
    for (let i = from; i < to; i++) this.lengths[i - from + 1] = this.lengths[i - from] + Math.hypot(p.xy[i * 4 + 2] - p.xy[i * 4], p.xy[i * 4 + 3] - p.xy[i * 4 + 1]);
    const at: number[] = [];
    for (let i = p.end(l - DEEP); i < to; i++) {
      if (p.extra[i * 3] !== INSIDE) continue;
      this.place(this.inner, at.length, i);
      if (this.paint) this.inner.setColorAt(at.length, this.paint[p.extra[i * 3 + 2]] ?? this.paint[0]);
      at.push(i);
    }
    this.innerAt = Uint32Array.from(at);
    // Only what this layer uses is sent, not the room kept for the fullest one.
    for (const a of [this.inner.instanceMatrix, this.inner.instanceColor]) {
      if (!a) continue;
      a.clearUpdateRanges();
      a.addUpdateRange(0, at.length * a.itemSize);
      a.needsUpdate = true;
    }
  }

  dispose() {
    this.outer.forEach((m) => m.dispose());
    this.inner.dispose();
    this.bead.dispose();
    this.material.dispose();
    for (const m of this.nozzle.children as THREE.Mesh<THREE.BufferGeometry, THREE.Material>[]) {
      m.geometry.dispose();
      m.material.dispose();
    }
  }
}

/** How many entries of a rising list are below x. */
function below(list: Uint32Array, x: number) {
  let a = 0, b = list.length;
  while (a < b) {
    const m = (a + b) >> 1;
    if (list[m] < x) a = m + 1;
    else b = m;
  }
  return a;
}
