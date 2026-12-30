import * as THREE from "three";
import { OrbitControls } from "three/addons/controls/OrbitControls.js";
import { colourOf, FLAG, OUTSIDE, SYNTHETIC, UNKNOWN, type Heatmap } from "./lib/heatmap";
import type { Ask, Ready } from "./model-worker";
import { Painter, type Hit, type PaintFile } from "./paint";
import { Print, primer, Toolpath } from "./print-scene";

const css = (name: string) => new THREE.Color(getComputedStyle(document.documentElement).getPropertyValue(name).trim());

/** How far along the print is: what the printer says, or a place in the preview. */
export type Moment = { live: true; progress: number; layer: number | null } | { live: false; at: number; playing: boolean };
/** What the pointer does to the model while the person paints. No colour takes paint off. */
export type Brush = { kind: "fill" | "brush"; colour: string | null; size: number; room: number };
/** One step of putting parts together: what is there already, and what moves in from where. */
export type Guide = { items: { from: number; count: number; colour: string }[]; there: number[]; moves: number[]; into: [number, number, number] };
/** Seconds the preview takes from the first line to the last. */
const PLAY = 24;

/** How a model is read: with what key, and whether its hash is wanted. */
export type Reading = { headers?: Record<string, string>; digest?: boolean };
type Model = { geometry: THREE.BufferGeometry; offset: [number, number, number]; sha256: string | null };

/** The model, ready to draw. The page is never blocked while a detailed one is read. */
function read(url: string, stop: AbortSignal, how: Omit<Ask, "url"> = {}) {
  const w = new Worker(new URL("./model-worker.ts", import.meta.url), { type: "module" });
  return new Promise<Model | null>((ok, no) => {
    stop.onabort = () => ok(null);
    w.onerror = () => no(new Error("the model reader did not start"));
    w.onmessage = ({ data }: MessageEvent<Ready>) => {
      if ("error" in data) return no(new Error(data.error));
      const g = new THREE.BufferGeometry();
      g.setAttribute("position", new THREE.BufferAttribute(data.position, 3));
      g.setAttribute("normal", new THREE.BufferAttribute(data.normal, 3));
      ok({ geometry: g, offset: data.offset, sha256: data.sha256 });
    };
    // A worker reads addresses from its own file, so it needs the full one.
    w.postMessage({ ...how, url: new URL(url, location.href).href } satisfies Ask);
  }).finally(() => w.terminate());
}

/** The build plate with the model on it. Draws only when something changes, so an open window costs nothing. */
export class Scene {
  private renderer: THREE.WebGLRenderer;
  private scene = new THREE.Scene();
  private camera = new THREE.PerspectiveCamera(32, 1, 1, 6000);
  private controls: OrbitControls;
  private plate: THREE.Mesh<THREE.PlaneGeometry, THREE.ShaderMaterial>;
  private sun = new THREE.DirectionalLight(0xffffff, 2.6);
  private below = new THREE.Plane(new THREE.Vector3(0, 0, -1), 0);
  private above = new THREE.Plane(new THREE.Vector3(0, 0, 1), 0);
  private solid = new THREE.MeshStandardMaterial({ roughness: 0.62, side: THREE.DoubleSide, clippingPlanes: [this.below] });
  private ghost = new THREE.MeshStandardMaterial({ transparent: true, opacity: 0.16, depthWrite: false, clippingPlanes: [this.above] });
  /** Paint sits a hair in front of the surface it is on. */
  private coat = new THREE.MeshStandardMaterial({ roughness: 0.62, side: THREE.DoubleSide, vertexColors: true, clippingPlanes: [this.below], polygonOffset: true, polygonOffsetFactor: -2, polygonOffsetUnits: -2 });
  painter: Painter | null = null;
  /** The model that can be painted on. Getting ready for that takes a while for a large one, so it waits until it is needed. */
  private bare: THREE.BufferGeometry | null = null;
  private paint: PaintFile | null = null;
  private brush: Brush | null = null;
  private stroke: { last: Hit | null; down: [number, number]; to: number } | null = null;
  /** Where the pointer is, until the next frame has dealt with it. */
  private pointer: [number, number] | null = null;
  private ring = new THREE.Mesh(new THREE.RingGeometry(0.93, 1, 64), new THREE.MeshBasicMaterial({ transparent: true, opacity: 0.9, depthTest: false, side: THREE.DoubleSide }));
  /** After every stroke. `full` means that no toolhead is left for this colour. */
  onPaint?: (canUndo: boolean, full: boolean) => void;
  private model = new THREE.Group();
  private box = new THREE.Box3(new THREE.Vector3(-45, -45, 0), new THREE.Vector3(45, 45, 60));
  /** The one frame that is waiting to be drawn, 0 when at rest, -1 once closed. */
  private frame = 0;
  private shadow = { of: "", at: 0 };
  /** Pixels drawn per screen pixel: `full` at rest, and less in motion where the graphics card can't keep up. */
  private full = Math.min(devicePixelRatio, 2);
  private sharp = this.full;
  private pace = { frames: 0, sum: 0, whole: 0, fixed: false };
  private until = 0;
  private built = 0;
  private goal = 1;
  private print: Print | null = null;
  private tools: string[] | null = null;
  private moment: Moment | null = null;
  /** Share of the print time on screen. */
  private f = 0;
  /** The place in the preview that `onPlay` heard last. */
  private said = -1;
  private told = { f: 0, at: 0, rate: 0 };
  private before = 0;
  private colour = "#2F6FDE";
  /** The deviation heatmap that was asked for, and its mesh once it fits the model on screen. */
  private heat: Heatmap | null = null;
  private heatMesh: THREE.Mesh | null = null;
  private heatSkin = new THREE.ShaderMaterial({
    side: THREE.DoubleSide,
    uniforms: { synthetic: { value: new THREE.Color(SYNTHETIC) }, pixel: { value: 1 } },
    // Lit softly and without highlights, so a colour reads as the same distance wherever it is.
    vertexShader: `attribute vec3 heat; attribute float inferred; varying vec3 c; varying vec3 n; varying float s;
      void main(){ c = heat; s = inferred; n = normalize(normalMatrix * normal); gl_Position = projectionMatrix * modelViewMatrix * vec4(position, 1.); }`,
    fragmentShader: `uniform vec3 synthetic; uniform float pixel; varying vec3 c; varying vec3 n; varying float s;
      void main(){
        vec3 m = normalize(n) * (gl_FrontFacing ? 1. : -1.);
        float light = .62 + .3 * max(dot(m, normalize(vec3(.35, .55, .75))), 0.) + .14 * m.z;
        // Stripes mark what was filled in and never seen.
        float stripe = step(.5, fract((gl_FragCoord.x + gl_FragCoord.y) / (9. * pixel))) * step(.5, s);
        gl_FragColor = vec4(mix(c, synthetic, stripe * .65) * light, 1.);
        #include <colorspace_fragment>
      }`,
  });
  /** `null` while no heatmap is asked for or the model is not there yet. */
  onHeat?: (state: "on" | "mismatch" | null) => void;
  /** Where the model on screen was moved to from where its file has it, and what that file is. */
  private offset: [number, number, number] | null = null;
  private sha: string | null = null;
  /** The raw scan drawn faintly over the model. */
  private reference = new THREE.Group();
  private wanted: { url: string; headers?: Record<string, string> } | null = null;
  private shownRef = "";
  private readingRef: AbortController | null = null;
  private refSkin = new THREE.ShaderMaterial({
    transparent: true,
    depthWrite: false,
    depthTest: false,
    side: THREE.DoubleSide,
    uniforms: { ink: { value: new THREE.Color("#06b6d4") } },
    // Clear where it faces the eye and bright at its edges, so the model stays readable underneath.
    vertexShader: `varying vec3 n; varying vec3 v;
      void main(){ vec4 p = modelViewMatrix * vec4(position, 1.); v = -p.xyz; n = normalMatrix * normal; gl_Position = projectionMatrix * p; }`,
    fragmentShader: `uniform vec3 ink; varying vec3 n; varying vec3 v;
      void main(){
        float rim = 1. - abs(dot(normalize(n), normalize(v)));
        gl_FragColor = vec4(ink, .05 + .55 * rim * rim * rim);
        #include <colorspace_fragment>
      }`,
  });
  /** A spot the audit points at. */
  private mark = new THREE.Group();
  private marked: [number, number, number] | null = null;
  private guide: Guide | null = null;
  /** The parts as their own objects, and when the last step began. */
  private pieces: THREE.Mesh<THREE.BufferGeometry, THREE.MeshStandardMaterial>[] = [];
  private stepAt = 0;
  onPlay?: (f: number, layer: number, layers: number) => void;
  private flight: { from: THREE.Spherical; to: THREE.Spherical; at: number } | null = null;
  private loading = 0;
  /** Counts the models put on or taken off the plate. */
  private loaded = 0;
  /** Set when the user picks an angle, so a model that finishes loading later doesn't turn it back. */
  private aim: [number, number] | null = null;
  private lift = 0;
  private refit = 0;
  private calm = matchMedia("(prefers-reduced-motion: reduce)").matches;
  private resize: ResizeObserver;

  constructor(private host: HTMLElement) {
    this.renderer = new THREE.WebGLRenderer({ antialias: true, alpha: true, powerPreference: "high-performance" });
    this.renderer.setPixelRatio(this.full);
    this.renderer.localClippingEnabled = true;
    this.renderer.shadowMap.enabled = true;
    this.renderer.shadowMap.type = THREE.PCFShadowMap;
    // The light never moves, so the shadow is only drawn again when the model does.
    this.renderer.shadowMap.autoUpdate = false;
    this.renderer.domElement.className = "block size-full touch-none outline-none";
    host.append(this.renderer.domElement);

    this.camera.up.set(0, 0, 1);
    this.camera.position.set(210, -330, 210);
    this.controls = new OrbitControls(this.camera, this.renderer.domElement);
    this.controls.enableDamping = true;
    this.controls.dampingFactor = 0.09;
    this.controls.addEventListener("change", () => this.wake());
    this.controls.addEventListener("start", () => (this.flight = null));

    this.sun.castShadow = true;
    this.sun.shadow.mapSize.set(2048, 2048);
    this.sun.shadow.radius = 6;
    this.sun.shadow.bias = -0.0006;
    this.sun.shadow.normalBias = 0.4;
    const rim = new THREE.DirectionalLight(0xffffff, 0.9);
    rim.position.set(-200, 260, 120);
    const front = new THREE.DirectionalLight(0xffffff, 0.8);
    front.position.set(-160, -260, 60);
    // Nothing lights the underside of a real print, but here people look at its colours.
    const under = new THREE.DirectionalLight(0xffffff, 0.9);
    under.position.set(90, -120, -260);
    this.scene.add(new THREE.HemisphereLight(0xffffff, 0xc3cbd1, 1.7), this.sun, this.sun.target, rim, front, under, this.model, this.ring, this.reference, this.mark, primer(this.ghost.clone()));
    const target = new THREE.MeshBasicMaterial({ color: "#0ea5e9", depthTest: false, transparent: true, side: THREE.DoubleSide });
    for (const g of [new THREE.RingGeometry(0.72, 1, 40), new THREE.CircleGeometry(0.22, 24)]) {
      const m = new THREE.Mesh(g, target);
      m.renderOrder = 10;
      this.mark.add(m);
    }
    this.mark.visible = false;
    this.heatSkin.uniforms.pixel.value = this.full;
    this.renderer.shadowMap.needsUpdate = true;
    this.ring.visible = false;
    this.ring.renderOrder = 9;
    // On the element around the canvas, so painting is asked before turning.
    for (const [name, f] of this.pointing) host.addEventListener(name, f, true);

    this.plate = new THREE.Mesh(
      new THREE.PlaneGeometry(1, 1),
      new THREE.ShaderMaterial({
        transparent: true,
        uniforms: { size: { value: new THREE.Vector2(270, 270) }, base: { value: new THREE.Color() }, line: { value: new THREE.Color() } },
        vertexShader: `varying vec2 p; uniform vec2 size; void main(){ p = position.xy * size; gl_Position = projectionMatrix * modelViewMatrix * vec4(p, 0., 1.); }`,
        fragmentShader: `varying vec2 p; uniform vec2 size; uniform vec3 base; uniform vec3 line;
          float grid(float s){ vec2 c = p / s; vec2 w = fwidth(c); vec2 g = abs(fract(c - .5) - .5) / w; return (1. - min(min(g.x, g.y), 1.)) * (1. - smoothstep(.15, .5, max(w.x, w.y))); }
          void main(){
            float r = 9.; vec2 q = abs(p) - size * .5 + r; float d = length(max(q, 0.)) + min(max(q.x, q.y), 0.) - r;
            float edge = 1. - smoothstep(0., fwidth(d), d);
            float ink = max(grid(10.) * .22, grid(50.) * .5);
            ink = max(ink, (1. - smoothstep(0., fwidth(d) * 1.4, abs(d + .8))) * .9);
            gl_FragColor = vec4(mix(base, line, ink), edge);
            #include <colorspace_fragment>
          }`,
      }),
    );
    this.plate.frustumCulled = false;
    this.plate.position.z = -0.15;
    const shade = new THREE.Mesh(new THREE.PlaneGeometry(1200, 1200), new THREE.ShadowMaterial({ opacity: 0.28 }));
    shade.receiveShadow = true;
    shade.position.z = -0.05;
    this.scene.add(this.plate, shade);

    this.theme();
    this.resize = new ResizeObserver(() => this.fitWindow());
    this.resize.observe(host);
    this.fitWindow();
    this.look(38, 27, true);
  }

  /** Pixels at the bottom covered by the composer; the model is centred in what is left. */
  setLift(px: number) {
    this.lift = px;
    this.fitWindow();
  }
  private fitWindow() {
    const { clientWidth: w, clientHeight: h } = this.host;
    if (!w || !h) return;
    this.renderer.setSize(w, h, false);
    this.camera.aspect = w / h;
    this.camera.setViewOffset(w, h, 0, this.lift / 2, w, h);
    this.camera.updateProjectionMatrix();
    if (w < 640 && performance.now() < this.refit) {
      const o = this.camera.position.clone().sub(this.controls.target), deg = THREE.MathUtils.radToDeg;
      this.look(deg(Math.atan2(o.x, -o.y)), 90 - deg(Math.acos(o.z / o.length())), true);
    }
    this.wake();
  }

  theme() {
    this.plate.material.uniforms.base.value = css("--plate");
    this.plate.material.uniforms.line.value = css("--plate-line");
    this.wake();
  }
  setPlate(w: number, d: number) {
    this.plate.material.uniforms.size.value.set(w, d);
    this.wake();
  }
  setColour(hex: string) {
    this.colour = hex;
    this.print?.setColour(hex);
    this.solid.color.set(hex);
    this.ghost.color.set(hex);
    this.wake();
  }
  /** 1 shows the model whole, 0 only its outline. */
  setBuilt(x: number) {
    this.goal = x;
    if (this.calm) this.built = x;
    this.wake(1500);
  }

  /** The real lines of the sliced print. `tools` gives a colour per toolhead for prints with several. */
  async loadPrint(url: string | null, tools: string[] | null = null) {
    const turn = ++this.loadingPrint;
    this.dropPrint();
    this.tools = tools;
    if (!url) return;
    const r = await fetch(url);
    if (!r.ok) throw new Error("no toolpath");
    const path = new Toolpath(await r.arrayBuffer());
    if (turn !== this.loadingPrint) return;
    // The model stays on screen until every line is ready.
    const print = new Print(path, this.colour, this.tools);
    this.scene.add(print.group);
    while (print.prepare()) {
      this.wake();
      await new Promise(requestAnimationFrame);
      if (turn === this.loadingPrint) continue;
      this.scene.remove(print.group);
      return print.dispose();
    }
    print.setColour(this.colour);
    this.print = print;
    this.loaded++;
    if (!this.model.children.length) this.measure(path);
    this.said = -1;
    this.setMoment(this.moment);
  }
  private loadingPrint = 0;
  private dropPrint() {
    if (this.print) this.scene.remove(this.print.group);
    this.print?.dispose();
    this.print = null;
    this.wake();
  }
  /** A print from another app has no model, so its lines say how large it is. */
  private measure(p: Toolpath) {
    const r = [0, 0];
    for (let i = 0; i < p.lines * 4; i++) r[i & 1] = Math.max(r[i & 1], Math.abs(p.xy[i]) / 50);
    this.box.set(new THREE.Vector3(-r[0], -r[1], 0), new THREE.Vector3(r[0], r[1], p.z(p.layers - 1)));
    this.light();
    this.look(38, 27);
  }

  /** Null shows the model itself instead of the print. */
  setMoment(m: Moment | null) {
    const first = !this.moment;
    this.moment = m;
    if (m?.live && this.print) {
      const p = this.print.path;
      let f = m.progress;
      // Printers count progress in different ways, but the layer number is certain.
      if (m.layer) f = THREE.MathUtils.clamp(f, p.until(Math.min(m.layer, p.layers) - 2), p.until(Math.min(m.layer, p.layers) - 1));
      const now = performance.now(), gap = now - this.told.at;
      const rate = !first && gap > 100 && gap < 9000 && f > this.told.f ? (f - this.told.f) / gap : this.told.rate;
      this.told = { f, at: now, rate: first ? 0 : this.told.rate * 0.6 + rate * 0.4 };
      if (first) this.f = f;
    } else if (m && !m.live) this.f = m.at;
    this.wake(400);
  }

  /** Turns to a side the user asked for. */
  show(turn: number, tilt: number) {
    this.aim = [turn, tilt];
    this.look(turn, tilt);
  }

  /** Shows how the parts go together, one step at a time. The model on screen has to be the one with every part in its place. */
  setGuide(g: Guide | null) {
    this.guide = g;
    this.stepAt = performance.now();
    this.arrange();
    this.wake(1200);
  }
  private arrange() {
    const g = this.guide;
    if (g && this.bare && !this.pieces.length) {
      for (const { from, count } of g.items) {
        // They share the corners of the whole model and only draw their own.
        const part = new THREE.BufferGeometry();
        for (const name of ["position", "normal"]) part.setAttribute(name, this.bare.attributes[name]);
        part.setDrawRange(from * 3, count * 3);
        const m = new THREE.Mesh(part, new THREE.MeshStandardMaterial({ roughness: 0.62, side: THREE.DoubleSide }));
        m.castShadow = m.receiveShadow = true;
        this.pieces.push(m);
        this.model.add(m);
      }
    }
    if (!g) return this.dropPieces();
    const quiet = css("--plate-line");
    this.pieces.forEach((m, i) => {
      const moves = g.moves.includes(i);
      m.visible = moves || g.there.includes(i);
      m.material.color.set(g.items[i]?.colour ?? this.colour);
      // What is already in place steps back, so the eye goes to the new part.
      if (!moves) m.material.color.lerp(quiet, 0.72);
    });
  }
  private dropPieces() {
    for (const m of this.pieces) {
      this.model.remove(m);
      m.geometry.dispose();
      m.material.dispose();
    }
    this.pieces = [];
  }
  /** Moves the new parts to their place. Returns whether they are still on the way. */
  private slide(now: number) {
    const g = this.guide!, [x, y, z] = g.into, far = this.radius() * 0.75;
    const t = this.calm || !(x || y || z) ? 1 : THREE.MathUtils.clamp((now - this.stepAt - 250) / 900, 0, 1);
    const left = far * (1 - t * t * (3 - 2 * t));
    this.pieces.forEach((m, i) => (g.moves.includes(i) ? m.position.set(-x * left, -y * left, -z * left) : m.position.set(0, 0, 0)));
    return t < 1;
  }

  /** Null takes the heatmap off. It shows as soon as the model it was measured on is on screen. */
  setHeatmap(h: Heatmap | null) {
    this.heat = h;
    this.applyHeat();
  }
  private applyHeat() {
    this.dropHeat();
    const h = this.heat, g = this.bare;
    if (!h || !g) return void this.onHeat?.(null);
    // A colour on the wrong corner would be a wrong measurement, so both the count and the file have to be right.
    if (h.corners !== g.attributes.position.count || h.modelSha !== this.sha) return void this.onHeat?.("mismatch");
    const colour = new Float32Array(h.corners * 3), inferred = new Float32Array(h.corners);
    const made = new Map<string, THREE.Color>();
    for (let i = 0; i < h.corners; i++) {
      const flags = h.flags[i], mm = h.values[i];
      // The engine marks repaired surface as unknown too, so "synthetic" has to be asked first.
      const synthetic = flags & FLAG.synthetic;
      const unknown = flags & FLAG.unknown || !Number.isFinite(mm) || !(flags & FLAG.observed);
      const hex = synthetic ? SYNTHETIC : flags & FLAG.outside ? OUTSIDE : unknown ? UNKNOWN : colourOf(mm, h.metric);
      let c = made.get(hex);
      if (!c) made.set(hex, (c = new THREE.Color(hex)));
      c.toArray(colour, i * 3);
      inferred[i] = synthetic ? 1 : 0;
    }
    const view = new THREE.BufferGeometry();
    for (const name of ["position", "normal"]) view.setAttribute(name, g.attributes[name]);
    view.setAttribute("heat", new THREE.BufferAttribute(colour, 3));
    view.setAttribute("inferred", new THREE.BufferAttribute(inferred, 1));
    this.heatMesh = new THREE.Mesh(view, this.heatSkin);
    this.heatMesh.castShadow = true;
    this.model.add(this.heatMesh);
    this.built = this.goal;
    this.loaded++;
    this.onHeat?.("on");
    this.wake();
  }
  private dropHeat() {
    if (!this.heatMesh) return;
    this.model.remove(this.heatMesh);
    // The corners belong to the model; letting go of them first keeps them on the graphics card.
    this.heatMesh.geometry.deleteAttribute("position");
    this.heatMesh.geometry.deleteAttribute("normal");
    this.heatMesh.geometry.dispose();
    this.heatMesh = null;
    this.loaded++;
    this.wake();
  }

  /** The reference scan over the model, in the same place. Null takes it away. */
  setReference(url: string | null, headers?: Record<string, string>) {
    this.wanted = url ? { url, headers } : null;
    void this.applyReference();
  }
  private async applyReference() {
    const want = this.wanted, offset = this.offset;
    const key = want && offset ? `${want.url} ${offset.join()}` : "";
    if (key === this.shownRef) return;
    this.shownRef = key;
    this.readingRef?.abort();
    for (const m of [...this.reference.children] as THREE.Mesh[]) {
      m.geometry.dispose();
      this.reference.remove(m);
    }
    this.wake();
    if (!key) return;
    const stop = (this.readingRef = new AbortController());
    try {
      const r = await read(want!.url, stop.signal, { headers: want!.headers, offset: offset! });
      if (!r || this.shownRef !== key) return void r?.geometry.dispose();
      const m = new THREE.Mesh(r.geometry, this.refSkin);
      m.renderOrder = 5;
      this.reference.add(m);
      this.wake();
    } catch {
      // Without the scan the model is still worth showing.
      if (this.shownRef === key) this.shownRef = "";
    }
  }

  /** Marks a point, given in the model file's millimetres, and turns to it. Null takes the mark away. */
  setMark(at: [number, number, number] | null) {
    this.marked = at;
    this.placeMark(true);
    this.wake();
  }
  private placeMark(turn: boolean) {
    const at = this.marked, o = this.offset;
    this.mark.visible = !!at && !!o;
    if (!at || !o) return;
    this.mark.position.set(at[0] + o[0], at[1] + o[1], at[2] + o[2]);
    this.mark.scale.setScalar(this.radius() * 0.055);
    if (!turn) return;
    const { x, y, z } = this.mark.position, deg = THREE.MathUtils.radToDeg;
    const flat = Math.hypot(x, y), up = z - this.box.max.z / 2;
    this.aim = [flat > 1 ? deg(Math.atan2(x, -y)) : 38, THREE.MathUtils.clamp(deg(Math.atan2(up, flat)) * 0.9 + 12, -50, 70)];
    this.look(...this.aim);
  }

  private reading: AbortController | null = null;
  async load(url: string | null, how: Reading = {}) {
    const turn = ++this.loading;
    this.aim = null;
    // Paint that arrives from here on is for the new model, not for the one still on screen.
    this.painter = this.bare = null;
    // Someone clicking through versions only waits for the last one.
    this.reading?.abort();
    this.reading = null;
    if (!url) {
      this.clear();
      return;
    }
    const stop = (this.reading = new AbortController());
    const r = await read(url, stop.signal, how);
    if (!r || turn !== this.loading) return void r?.geometry.dispose();
    const g = r.geometry;
    g.computeBoundingBox();
    this.clear();
    this.box.copy(g.boundingBox!);
    const solid = new THREE.Mesh(g, this.solid);
    solid.castShadow = solid.receiveShadow = true;
    this.bare = g;
    this.offset = r.offset;
    this.sha = r.sha256;
    this.model.add(solid, new THREE.Mesh(g, this.ghost));
    if (this.brush) this.ready();
    this.setPaint(this.paint);
    this.loaded++;
    this.light();
    // A new model grows from the plate, the way it will be printed.
    this.built = this.calm || this.guide ? this.goal : 0;
    if (this.guide) {
      this.stepAt = performance.now();
      this.arrange();
    }
    this.look(...(this.aim ?? ([38, 27] as [number, number])));
    this.applyHeat();
    void this.applyReference();
    this.placeMark(false);
    this.wake(1600);
  }

  private ready() {
    const g = this.bare;
    if (this.painter || !g) return;
    this.painter = new Painter(g.attributes.position.array as Float32Array, g.attributes.normal.array as Float32Array);
    const coat = new THREE.Mesh(this.painter.geometry, this.coat);
    coat.receiveShadow = true;
    // Its size changes with every stroke; measuring it each time costs more than drawing it.
    coat.frustumCulled = false;
    this.model.add(coat);
  }
  /** Paint that was saved with the model. */
  setPaint(p: PaintFile | null) {
    this.paint = p;
    if (p && Object.keys(p.faces).length) this.ready();
    if (!this.painter) return;
    this.painter.load(p);
    this.painter.draw();
    this.wake();
  }
  /** Back to the paint that was saved. */
  dropPaint() {
    this.setPaint(this.paint);
  }
  setPaintColours(colours: string[]) {
    if (this.paint) this.paint = { ...this.paint, colours };
    if (!this.painter || this.brush) return;
    this.painter.recolour(colours);
    this.painter.draw();
    this.wake();
  }
  /** Null stops painting. */
  setBrush(b: Brush | null) {
    // On a phone the view grows and shrinks with the painting tools, so the model is fitted to it again.
    if (!b !== !this.brush) this.refit = performance.now() + 600;
    this.brush = b;
    if (b && !this.painter) {
      this.ready();
      this.setPaint(this.paint);
    }
    this.stroke = null;
    this.controls.enabled = true;
    this.renderer.domElement.style.cursor = b ? "crosshair" : "";
    if (b?.kind !== "brush") this.ring.visible = false;
    this.wake();
  }
  undoPaint() {
    this.painter?.undo();
    this.painted();
  }
  clearPaint() {
    this.painter?.clear();
    this.painted();
  }
  private painted(full = false) {
    this.painter?.draw();
    this.onPaint?.(!!this.painter?.canUndo, full);
    this.wake();
  }
  private aimAt([x, y]: [number, number]) {
    const r = this.renderer.domElement.getBoundingClientRect(), c = new THREE.Raycaster();
    c.setFromCamera(new THREE.Vector2(((x - r.left) / r.width) * 2 - 1, 1 - ((y - r.top) / r.height) * 2), this.camera);
    return this.painter?.hit(c.ray) ?? null;
  }
  private pointing: [string, (e: Event) => void][] = [
    ["pointerdown", (e) => {
      const { button, clientX: x, clientY: y, isPrimary, target } = e as PointerEvent, b = this.brush;
      if (!b || !this.painter || button || target !== this.renderer.domElement) return;
      // A second finger means the person wants to turn or zoom, not paint.
      if (!isPrimary) {
        if (this.stroke && b.kind === "brush") this.undoPaint();
        this.controls.enabled = true;
        return void (this.stroke = null);
      }
      const hit = this.aimAt([x, y]);
      if (!hit) return;
      const to = b.colour ? this.painter.slot(b.colour, b.room) : 0;
      if (to === null) return this.onPaint?.(this.painter.canUndo, true);
      this.stroke = { last: null, down: [x, y], to };
      if (b.kind === "fill") return;
      this.controls.enabled = false;
      this.renderer.domElement.setPointerCapture((e as PointerEvent).pointerId);
      this.painter.mark();
      this.pointer = [x, y];
      this.wake();
    }],
    ["pointermove", (e) => {
      if (this.brush?.kind !== "brush") return;
      const { clientX, clientY, pointerType } = e as PointerEvent;
      // A finger has no resting place to show the ring at.
      if (!this.stroke && pointerType === "touch") return;
      this.pointer = [clientX, clientY];
      this.wake();
    }],
    ["pointerup", (e) => {
      const s = this.stroke, { clientX: x, clientY: y } = e as PointerEvent;
      if (!s || !this.brush || !this.painter) return;
      if (this.brush.kind === "fill") {
        // Dragging turns the model; only a click fills.
        const hit = Math.hypot(x - s.down[0], y - s.down[1]) < 6 ? this.aimAt(s.down) : null;
        if (hit) {
          this.painter.mark();
          this.painter.fill(hit.face, s.to);
        }
      } else this.paintTo([x, y]);
      this.stroke = null;
      this.controls.enabled = true;
      this.painted();
    }],
    ["pointercancel", () => {
      this.stroke = null;
      this.controls.enabled = true;
    }],
    ["pointerleave", () => {
      this.ring.visible = false;
      this.wake();
    }],
  ];
  /** One step of the brush: a row of spots from where it was, close enough together to look like a line. */
  private paintTo(p: [number, number]) {
    const hit = this.aimAt(p), b = this.brush!, r = b.size / 2, s = this.stroke;
    this.ring.visible = !!hit;
    if (hit) {
      this.ring.position.copy(hit.at);
      this.ring.quaternion.setFromUnitVectors(new THREE.Vector3(0, 0, 1), hit.normal);
      this.ring.scale.setScalar(r);
    }
    if (!s) return;
    if (hit) {
      const from = s.last?.at ?? hit.at, far = from.distanceTo(hit.at);
      // A long jump is the pointer crossing a gap, not a line over it.
      const steps = far > r * 8 && far > 25 ? 1 : Math.max(1, Math.ceil(far / (r * 0.35)));
      for (let i = 1; i <= steps; i++) this.painter!.dab({ at: from.clone().lerp(hit.at, i / steps), normal: hit.normal }, r, s.to);
      this.painter!.draw();
    }
    s.last = hit;
  }

  private light() {
    const r = this.radius();
    this.sun.position.set(r * 1.6, -r * 1.3, r * 3.2);
    this.sun.target.position.set(0, 0, 0);
    Object.assign(this.sun.shadow.camera, { left: -r * 1.7, right: r * 1.7, top: r * 1.7, bottom: -r * 1.7, near: 1, far: r * 8 });
    this.sun.shadow.camera.updateProjectionMatrix();
  }
  private clear() {
    this.dropPieces();
    this.dropHeat();
    for (const m of [...this.model.children] as THREE.Mesh[]) {
      m.geometry.dispose();
      this.model.remove(m);
    }
    this.painter = this.bare = this.offset = this.sha = null;
    this.mark.visible = false;
    void this.applyReference();
    this.loaded++;
    this.wake();
  }
  private radius = () => Math.max(this.box.getSize(new THREE.Vector3()).length() / 2, 12);

  /** Turns to an angle in degrees: 0 is the front, positive tilt looks from above. */
  private look(turn: number, tilt: number, now = false) {
    const centre = new THREE.Vector3(0, 0, this.box.max.z / 2);
    const usable = Math.max(0.35, 1 - this.lift / (this.host.clientHeight || 1));
    const fov = 2 * Math.atan(Math.tan((this.camera.fov * Math.PI) / 360) * Math.min(this.camera.aspect, usable));
    const dist = (this.radius() / Math.sin(fov / 2)) * 1.12;
    const t = (turn * Math.PI) / 180, e = (Math.min(89.5, Math.max(-89.5, tilt)) * Math.PI) / 180;
    // phi from the z axis, theta around it.
    const to = new THREE.Spherical(dist, Math.PI / 2 - e, t);
    const o = this.camera.position.clone().sub(this.controls.target);
    const from = new THREE.Spherical(o.length(), Math.acos(THREE.MathUtils.clamp(o.z / o.length(), -1, 1)), Math.atan2(o.x, -o.y));
    while (from.theta - to.theta > Math.PI) from.theta -= 2 * Math.PI;
    while (to.theta - from.theta > Math.PI) from.theta += 2 * Math.PI;
    this.controls.target.copy(centre);
    if (now || this.calm) this.place(to);
    else this.flight = { from, to, at: performance.now() };
    this.wake(900);
  }
  private place(s: THREE.Spherical) {
    const { radius: r, phi, theta } = s;
    this.camera.position.set(r * Math.sin(phi) * Math.sin(theta), -r * Math.sin(phi) * Math.cos(theta), r * Math.cos(phi)).add(this.controls.target);
    this.camera.lookAt(this.controls.target);
  }

  private wake(ms = 250) {
    this.until = Math.max(this.until, performance.now() + ms);
    this.frame ||= requestAnimationFrame(this.draw);
  }
  // `frame` stays set until the end. Moving the camera wakes the scene from in here, and if that asked for a frame
  // of its own, every frame would ask for two and the graphics card would drown in them.
  private draw = (now: number) => {
    this.keepUp(now);
    if (this.flight) {
      const x = Math.min(1, (now - this.flight.at) / 700);
      const k = 1 - (1 - x) ** 4;
      const { from: a, to: b } = this.flight;
      this.place(new THREE.Spherical(a.radius + (b.radius - a.radius) * k, a.phi + (b.phi - a.phi) * k, a.theta + (b.theta - a.theta) * k));
      if (x >= 1) this.flight = null;
    } else this.controls.update();
    if (this.pointer && this.brush?.kind === "brush" && this.painter) this.paintTo(this.pointer);
    this.pointer = null;
    this.built += (this.goal - this.built) * 0.075;
    if (Math.abs(this.goal - this.built) < 0.001) this.built = this.goal;
    const watching = !!this.print && !!this.moment;
    if (watching) this.advance(now);
    this.before = now;
    const z = watching ? this.print!.z : this.built >= 1 ? 1e6 : this.built * this.box.max.z;
    this.below.constant = z;
    this.above.constant = -z;
    // While it grows in for the first time there is nothing to compare with, so no ghost.
    const plain = !watching && !this.guide && !this.brush;
    const heated = !!this.heatMesh && plain && this.goal >= 1;
    this.ghost.visible = !heated && (watching ? this.f < 1 : this.goal < 1);
    this.solid.visible = this.coat.visible = !watching && !this.guide && !heated;
    if (this.heatMesh) this.heatMesh.visible = heated;
    this.reference.visible = plain;
    if (this.mark.visible) this.mark.quaternion.copy(this.camera.quaternion);
    const sliding = !!this.guide && this.slide(now);
    if (this.print) this.print.group.visible = watching;
    const late = this.shade(now, watching, sliding);
    this.renderer.render(this.scene, this.camera);
    const moving = watching && (this.moment!.live ? this.told.rate > 0 && now - this.told.at < 6000 : this.moment!.playing && this.f < 1);
    const more = now < this.until || !!this.flight || this.built !== this.goal || moving || sliding || late;
    if (this.frame === -1) return;
    this.frame = more ? requestAnimationFrame(this.draw) : 0;
    if (more) return;
    // The time spent at rest says nothing about speed, and at rest it is always drawn in full.
    this.before = 0;
    if (this.renderer.getPixelRatio() === this.full) return;
    this.renderer.setPixelRatio(this.full);
    this.renderer.render(this.scene, this.camera);
  };

  /** Smooth beats sharp while something moves: when frames keep coming late, fewer pixels are drawn until it stops. */
  private keepUp(now: number) {
    const p = this.pace;
    if (!this.before) p.frames = p.sum = 0;
    else {
      p.frames++;
      // One hiccup counts for little; it takes a run of late frames.
      p.sum += Math.min(now - this.before, 100);
    }
    if (p.frames === 20) {
      const took = p.sum / 20, first = this.full * 0.75;
      p.frames = p.sum = 0;
      if (took > 24 && !p.fixed) {
        // If the first step down changed nothing, pixels are not what it waits for (a phone saving power, say).
        p.fixed = this.sharp === first && took > p.whole * 0.9;
        if (this.sharp === this.full) p.whole = took;
        this.sharp = p.fixed ? this.full : Math.max(this.full * 0.5, this.sharp * 0.75);
      }
    }
    if (this.renderer.getPixelRatio() !== this.sharp) this.renderer.setPixelRatio(this.sharp);
  }

  /** Draws the shadow again if what casts it changed, at most 12 times a second. Returns whether one is still due. */
  private shade(now: number, watching: boolean, sliding: boolean) {
    const of = `${this.loaded} ${watching ? `${this.loadingPrint} ${this.f}` : this.built}${this.guide ? ` ${this.stepAt} ${sliding && now}` : ""}`;
    if (of === this.shadow.of) return false;
    if (now - this.shadow.at < 80) return true;
    this.shadow = { of, at: now };
    this.renderer.shadowMap.needsUpdate = true;
    return false;
  }

  private advance(now: number) {
    const m = this.moment!, step = Math.min(100, now - this.before);
    if (m.live) {
      // Between two reports the nozzle keeps going at the speed seen so far.
      const target = Math.min(1, this.told.f + this.told.rate * Math.min(now - this.told.at, 2500));
      this.f += (target - this.f) * (1 - Math.exp(-step / 260));
    } else if (m.playing) {
      this.f = Math.min(1, this.f + step / 1000 / PLAY);
    }
    this.print!.at(this.f);
    if (!m.live && this.f !== this.said) this.onPlay?.((this.said = this.f), this.print!.layer + 1, this.print!.path.layers);
  }

  destroy() {
    cancelAnimationFrame(this.frame);
    this.frame = -1;
    this.loading++;
    this.loadingPrint++;
    this.reading?.abort();
    this.wanted = null;
    this.onHeat = undefined;
    this.dropPrint();
    for (const [name, f] of this.pointing) this.host.removeEventListener(name, f, true);
    this.resize.disconnect();
    this.controls.dispose();
    this.clear();
    this.scene.traverse((o) => {
      const { geometry, material } = o as THREE.Mesh;
      geometry?.dispose();
      for (const m of [material].flat()) m?.dispose();
      (o as THREE.InstancedMesh).isInstancedMesh && (o as THREE.InstancedMesh).dispose();
    });
    for (const m of [this.solid, this.ghost, this.coat, this.heatSkin, this.refSkin]) m.dispose();
    this.sun.dispose();
    this.renderer.dispose();
    // Browsers only allow a few 3D views at a time and are slow to notice that one is gone.
    this.renderer.forceContextLoss();
    this.renderer.domElement.remove();
  }
}
