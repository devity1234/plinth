import * as THREE from "three";

/** Paint on one triangle: 0 is bare, 1 the first painted colour. Split ones have a part at each corner and one in the middle. */
type Node = number | [Node, Node, Node, Node];
export type PaintFile = { colours: string[]; faces: Record<string, string> };
export type Hit = { face: number; at: THREE.Vector3; normal: THREE.Vector3 };
type State = { faces: Map<number, Node>; colours: string[] };

/** The edge of a spot is this fine, in mm. A printed line is about as wide. */
const FINE = 0.4;

/** Paints on the triangles of a model and keeps the painted parts as a mesh of their own to draw on top. */
export class Painter {
  readonly geometry = new THREE.BufferGeometry();
  private now: State = { faces: new Map(), colours: [] };
  private past: State[] = [];
  private count: number;
  /** Middle and radius of each triangle, to skip the far ones quickly. */
  private round: Float32Array;
  private facing: Float32Array;
  private next?: Int32Array;
  private drawn = new Map<number, { node: Node; data: Float32Array }>();
  private size = 0;

  constructor(private pos: Float32Array, private nor: Float32Array) {
    this.count = pos.length / 9;
    this.round = new Float32Array(this.count * 4);
    this.facing = new Float32Array(this.count * 3);
    const [a, b, c, m, n] = Array.from({ length: 5 }, () => new THREE.Vector3());
    for (let i = 0; i < this.count; i++) {
      this.corners(i, a, b, c);
      m.copy(a).add(b).add(c).divideScalar(3);
      const r = Math.sqrt(Math.max(m.distanceToSquared(a), m.distanceToSquared(b), m.distanceToSquared(c)));
      this.round.set([m.x, m.y, m.z, r], i * 4);
      THREE.Triangle.getNormal(a, b, c, n);
      this.facing.set([n.x, n.y, n.z], i * 3);
    }
  }
  private corners(i: number, a: THREE.Vector3, b: THREE.Vector3, c: THREE.Vector3) {
    a.fromArray(this.pos, i * 9);
    b.fromArray(this.pos, i * 9 + 3);
    c.fromArray(this.pos, i * 9 + 6);
  }

  get colours(): readonly string[] {
    return this.now.colours;
  }
  get canUndo() {
    return this.past.length > 0;
  }

  /** What is under the pointer. */
  hit(ray: THREE.Ray): Hit | null {
    const { origin: o, direction: d } = ray, r = this.round;
    const [a, b, c, p] = Array.from({ length: 4 }, () => new THREE.Vector3());
    let best = Infinity, face = -1;
    const at = new THREE.Vector3();
    for (let i = 0; i < this.count; i++) {
      const x = r[i * 4] - o.x, y = r[i * 4 + 1] - o.y, z = r[i * 4 + 2] - o.z, k = r[i * 4 + 3];
      const along = x * d.x + y * d.y + z * d.z;
      if (along - k > best || x * x + y * y + z * z - along * along > k * k + 1e-3) continue;
      this.corners(i, a, b, c);
      if (!ray.intersectTriangle(a, b, c, false, p)) continue;
      const far = p.distanceTo(o);
      if (far < best) [best, face] = [far, (at.copy(p), i)];
    }
    if (face < 0) return null;
    const normal = new THREE.Vector3().fromArray(this.facing, face * 3);
    return { face, at, normal: normal.dot(d) > 0 ? normal.negate() : normal };
  }

  /** The number a colour paints with. Room is made by letting go of colours nothing is painted with; null when all are in use. */
  slot(colour: string, room: number): number | null {
    const has = this.now.colours.indexOf(colour);
    if (has >= 0) return has + 1;
    const used = this.used(), free = this.now.colours.findIndex((_, i) => !used.has(i + 1));
    const i = free >= 0 ? free : this.now.colours.length;
    if (i >= room) return null;
    this.now.colours = Object.assign([...this.now.colours], { [i]: colour });
    return i + 1;
  }
  private used() {
    const s = new Set<number>();
    const look = (n: Node) => void (typeof n === "number" ? s.add(n) : n.forEach(look));
    this.now.faces.forEach(look);
    return s;
  }

  /** Remembers how it looks now, for undo. */
  mark() {
    this.past.push({ faces: new Map(this.now.faces), colours: this.now.colours });
    if (this.past.length > 60) this.past.shift();
  }
  undo() {
    this.now = this.past.pop() ?? this.now;
  }
  clear() {
    this.mark();
    this.now.faces = new Map();
  }

  /** A round spot, only on what faces the same way, so the back of a thin wall stays clean. */
  dab({ at, normal }: Pick<Hit, "at" | "normal">, r: number, colour: number) {
    const k = this.round, f = this.facing;
    const [a, b, c] = Array.from({ length: 3 }, () => new THREE.Vector3());
    for (let i = 0; i < this.count; i++) {
      const x = k[i * 4] - at.x, y = k[i * 4 + 1] - at.y, z = k[i * 4 + 2] - at.z, far = r + k[i * 4 + 3];
      if (x * x + y * y + z * z > far * far) continue;
      if (f[i * 3] * normal.x + f[i * 3 + 1] * normal.y + f[i * 3 + 2] * normal.z < 0.1) continue;
      this.corners(i, a, b, c);
      const old = this.now.faces.get(i) ?? 0;
      this.put(i, old, cover(old, a, b, c, at, r, colour));
    }
  }
  private put(i: number, old: Node, n: Node) {
    if (n === old) return;
    if (n === 0) this.now.faces.delete(i);
    else this.now.faces.set(i, n);
  }

  /**
   * Fills the flat area under the pointer. Where that is already this colour it reaches on over soft bends, and then
   * over the whole part. Shapes without flat areas start with the soft bends.
   */
  fill(face: number, colour: number) {
    const all = this.areaOf(Array.from({ length: this.count }, (_, i) => i));
    for (const bend of [0.9995, 0.86, -2]) {
      const part = this.reach(face, bend);
      if (bend > 0.99 && this.areaOf(part) < all * 0.01) continue;
      if (part.every((i) => (this.now.faces.get(i) ?? 0) === colour)) continue;
      for (const i of part) this.put(i, this.now.faces.get(i) ?? 0, colour);
      return;
    }
  }
  private areaOf(list: number[]) {
    const [a, b, c] = Array.from({ length: 3 }, () => new THREE.Vector3());
    return list.reduce((s, i) => (this.corners(i, a, b, c), s + b.sub(a).cross(c.sub(a)).length() / 2), 0);
  }
  /** Every triangle that can be reached without crossing an edge sharper than `bend` (the cosine of the angle). */
  private reach(from: number, bend: number) {
    const next = (this.next ??= this.neighbours()), f = this.facing, seen = new Uint8Array(this.count), out = [from];
    seen[from] = 1;
    for (let q = 0; q < out.length; q++) {
      const i = out[q];
      for (let e = 0; e < 3; e++) {
        const j = next[i * 3 + e];
        if (j < 0 || seen[j] || f[i * 3] * f[j * 3] + f[i * 3 + 1] * f[j * 3 + 1] + f[i * 3 + 2] * f[j * 3 + 2] < bend) continue;
        seen[j] = 1;
        out.push(j);
      }
    }
    return out;
  }
  private neighbours() {
    const ids = new Map<number, number>(), id = new Uint32Array(this.count * 3), p = this.pos;
    for (let i = 0; i < id.length; i++) {
      // Corners closer than 5 microns are the same one. Three numbers of 17 bits fit in one key.
      const key = [0, 1, 2].reduce((k, c) => k * 131072 + ((Math.round(p[i * 3 + c] * 200) + 65536) & 131071), 0);
      let n = ids.get(key);
      if (n === undefined) ids.set(key, (n = ids.size));
      id[i] = n;
    }
    const edges = new Map<number, number>(), next = new Int32Array(id.length).fill(-1);
    for (let i = 0; i < id.length; i++) {
      const a = id[i], b = id[i - (i % 3) + ((i + 1) % 3)], key = Math.min(a, b) * ids.size + Math.max(a, b);
      const other = edges.get(key);
      if (other === undefined) edges.set(key, i);
      else {
        next[i] = (other / 3) | 0;
        next[other] = (i / 3) | 0;
        edges.delete(key);
      }
    }
    return next;
  }

  /** What the engine saves: only the colours that are really used, numbered again. */
  save(): PaintFile {
    const used = [...this.used()].filter((n) => n > 0).sort((a, b) => a - b);
    const faces: Record<string, string> = {};
    for (const [i, n] of this.now.faces) faces[i] = write(n, (c) => (c ? used.indexOf(c) + 1 : 0));
    return { colours: used.map((n) => this.now.colours[n - 1]), faces };
  }
  load(p: PaintFile | null) {
    this.now = { faces: new Map(Object.entries(p?.faces ?? {}).filter(([i]) => +i < this.count).map(([i, code]) => [+i, read(code)])), colours: [...(p?.colours ?? [])] };
    this.past = [];
    this.drawn.clear();
  }
  /** Other colours in the same places. */
  recolour(colours: readonly string[]) {
    this.now.colours = [...colours];
  }

  /** Brings the drawn paint up to date. Only triangles that changed are cut up again. */
  draw() {
    let n = 0;
    for (const [i, node] of this.now.faces) {
      if (typeof node === "number") n++;
      else {
        let d = this.drawn.get(i);
        if (d?.node !== node) this.drawn.set(i, (d = { node, data: this.pieces(i, node) }));
        n += d.data.length / 19;
      }
    }
    const g = this.geometry;
    if (n > this.size) {
      // Room to grow, so a long stroke doesn't ask for new memory at every step.
      this.size = Math.ceil(n * 1.6) + 256;
      g.dispose();
      for (const name of ["position", "normal", "color"]) g.setAttribute(name, new THREE.BufferAttribute(new Float32Array(this.size * 9), 3));
    }
    g.setDrawRange(0, n * 3);
    if (!n) return;
    const [pos, nor, col] = ["position", "normal", "color"].map((k) => g.attributes[k] as THREE.BufferAttribute);
    const paint = this.now.colours.map((c) => new THREE.Color(c));
    let at = 0;
    const colour = (c: number) => {
      const { r, g, b } = paint[c - 1] ?? paint[0];
      for (let k = 0; k < 9; k += 3) (col.array[at + k] = r), (col.array[at + k + 1] = g), (col.array[at + k + 2] = b);
      at += 9;
    };
    for (const [i, node] of this.now.faces) {
      if (typeof node === "number") {
        for (let k = 0; k < 9; k++) (pos.array[at + k] = this.pos[i * 9 + k]), (nor.array[at + k] = this.nor[i * 9 + k]);
        colour(node);
        continue;
      }
      const d = this.drawn.get(i)!.data;
      for (let q = 0; q < d.length; q += 19) {
        for (let k = 0; k < 9; k++) (pos.array[at + k] = d[q + k]), (nor.array[at + k] = d[q + 9 + k]);
        colour(d[q + 18]);
      }
    }
    for (const a of [pos, nor, col]) {
      a.clearUpdateRanges();
      a.addUpdateRange(0, at);
      a.needsUpdate = true;
    }
  }
  /** The painted pieces of one triangle: 9 numbers of place, 9 of shading and the colour each. */
  private pieces(i: number, node: Node) {
    const out: number[] = [];
    const at = (from: Float32Array) => [0, 3, 6].map((k) => new THREE.Vector3().fromArray(from, i * 9 + k));
    const walk = (n: Node, p: THREE.Vector3[], s: THREE.Vector3[]) => {
      if (n === 0) return;
      if (typeof n === "number") return void out.push(...p.flatMap((v) => v.toArray()), ...s.flatMap((v) => v.toArray()), n);
      const ps = quarter(p[0], p[1], p[2]), ss = quarter(s[0], s[1], s[2]);
      n.forEach((x, k) => walk(x, ps[k], ss[k]));
    };
    walk(node, at(this.pos), at(this.nor));
    return Float32Array.from(out);
  }
}

const quarter = (a: THREE.Vector3, b: THREE.Vector3, c: THREE.Vector3) => {
  const mid = (p: THREE.Vector3, q: THREE.Vector3) => p.clone().add(q).multiplyScalar(0.5);
  const ab = mid(a, b), bc = mid(b, c), ca = mid(c, a);
  return [[a, ab, ca], [ab, b, bc], [bc, c, ca], [ab, bc, ca]];
};

const flat = new THREE.Triangle(), near = new THREE.Vector3();
/** Paints the part of a triangle inside a ball. Gives the same node back when nothing changed. */
function cover(n: Node, a: THREE.Vector3, b: THREE.Vector3, c: THREE.Vector3, at: THREE.Vector3, r: number, colour: number): Node {
  if (n === colour) return n;
  const rr = r * r;
  if (flat.set(a, b, c).closestPointToPoint(at, near).distanceToSquared(at) > rr) return n;
  if (a.distanceToSquared(at) <= rr && b.distanceToSquared(at) <= rr && c.distanceToSquared(at) <= rr) return colour;
  if (Math.max(a.distanceToSquared(b), b.distanceToSquared(c), c.distanceToSquared(a)) < FINE * FINE) return near.copy(a).add(b).add(c).divideScalar(3).distanceToSquared(at) <= rr ? colour : n;
  const old = typeof n === "number" ? ([n, n, n, n] as Node[]) : n;
  const parts = quarter(a, b, c).map((t, i) => cover(old[i], t[0], t[1], t[2], at, r, colour)) as [Node, Node, Node, Node];
  if (parts.every((p, i) => p === old[i])) return n;
  return typeof parts[0] === "number" && parts.every((p) => p === parts[0]) ? parts[0] : parts;
}

// The same notation as crates/engine/src/paint.rs, which explains it.
function write(n: Node, number: (c: number) => number): string {
  if (typeof n !== "number") return n.map((p) => write(p, number)).join("") + "3";
  const c = number(n), s = c && c + 1;
  return s < 3 ? (s << 2).toString(16).toUpperCase() : `${(s - 3).toString(16).toUpperCase()}C`;
}
function read(code: string): Node {
  let at = code.length;
  const digit = () => parseInt(code[--at], 16);
  const node = (): Node => {
    const d = digit();
    if ((d & 3) === 3) {
      const [m, c, b, a] = [node(), node(), node(), node()];
      return [a, b, c, m];
    }
    const s = d >> 2 === 3 ? 3 + digit() : d >> 2;
    return Math.max(0, s - 1);
  };
  return node();
}
