import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";
import type { Heatmap } from "./lib/heatmap";
import { use } from "./lib/store";
import type { PaintFile } from "./paint";
import { Scene, type Brush, type Guide, type Moment } from "./studio-scene";

export type Angle = { turn: number; tilt: number };
export type Play = (f: number, layer: number, layers: number) => void;

type Props = {
  url: string | null;
  colour: string;
  plate: [number, number];
  /** 0 shows only the outline. */
  built?: number;
  /** The sliced print and the point in it to show. Without a moment the model itself is shown. */
  print?: string | null;
  tools?: string[] | null;
  moment?: Moment | null;
  onPlay?: Play;
  angle?: Angle | null;
  lift?: number;
  /** Where the paint of this model is, and its colours, which may change faster. */
  paint?: { url: string; colours: string[] } | null;
  brush?: Brush | null;
  scene?: RefObject<Scene | null>;
  guide?: Guide | null;
  /** How the model file is fetched, for a scan preview that takes the key in a header. */
  headers?: Record<string, string>;
  /** Work out the hash of the model, which a heatmap is matched by. */
  digest?: boolean;
  heatmap?: Heatmap | null;
  onHeat?: (state: "on" | "mismatch" | null) => void;
  /** The raw scan to draw over the model. */
  reference?: { url: string; headers?: Record<string, string> } | null;
  /** A point the audit points at, in the model file's millimetres. */
  mark?: [number, number, number] | null;
};

export default function Viewer({ url, colour, plate, built = 1, print = null, tools = null, moment = null, onPlay, angle = null, lift = 0, paint = null, brush = null, scene: given, guide = null, headers, digest, heatmap = null, onHeat, reference = null, mark = null }: Props) {
  const host = useRef<HTMLDivElement>(null);
  const own = useRef<Scene | null>(null);
  /** The model whose paint is on screen. */
  const painted = useRef<string | null>(null);
  const scene = given ?? own;
  const [problem, setProblem] = useState("");
  const theme = use((s) => s.theme);
  const spools = tools?.join() ?? "";

  useEffect(() => {
    try {
      scene.current = new Scene(host.current!);
    } catch {
      setProblem("This device can't show 3D. Everything else still works.");
    }
    return () => {
      scene.current?.destroy();
      scene.current = null;
    };
  }, []);
  useEffect(() => scene.current?.setLift(lift), [lift]);
  useEffect(() => scene.current?.setColour(colour), [colour]);
  useEffect(() => scene.current?.setPlate(...plate), [plate[0], plate[1]]);
  useEffect(() => scene.current?.setBuilt(built), [built]);
  useEffect(() => {
    let current = true;
    setProblem("");
    scene.current?.load(url, { headers, digest }).catch(() => current && setProblem("The model could not be loaded"));
    return () => void (current = false);
  }, [url, digest]);
  // Ahead of the heatmap, so the first answer is heard.
  useEffect(() => void (scene.current && (scene.current.onHeat = onHeat)), [onHeat]);
  useEffect(() => scene.current?.setHeatmap(heatmap), [heatmap]);
  useEffect(() => scene.current?.setReference(reference?.url ?? null, reference?.headers), [reference?.url]);
  useEffect(() => scene.current?.setMark(mark), [mark]);
  useEffect(() => {
    let current = true;
    // Paint of another model never shows on this one. The same model sliced again keeps its paint until the new one is here.
    if (!paint?.url || painted.current !== url) scene.current?.setPaint(null);
    painted.current = url;
    if (paint?.url) void fetch(paint.url).then((r) => r.json()).then((p: PaintFile) => current && scene.current?.setPaint({ ...p, colours: paint.colours })).catch(() => {});
    return () => void (current = false);
  }, [paint?.url, url]);
  useEffect(() => scene.current?.setPaintColours(paint?.colours ?? []), [paint?.colours.join()]);
  useLayoutEffect(() => scene.current?.setBrush(brush), [brush]);
  // Without the lines the model alone is still worth showing, so this fails quietly.
  useEffect(() => void scene.current?.loadPrint(print, spools ? spools.split(",") : null).catch(() => {}), [print, spools]);
  useEffect(() => scene.current?.setGuide(guide), [guide]);
  useEffect(() => scene.current?.setMoment(moment), [JSON.stringify(moment)]);
  useEffect(() => void (scene.current && (scene.current.onPlay = onPlay)), [onPlay]);
  useEffect(() => {
    if (angle) scene.current?.show(angle.turn, angle.tilt);
  }, [angle]);
  useEffect(() => {
    // The page changes its colours first; the plate follows on the next frame.
    const dark = matchMedia("(prefers-color-scheme: dark)");
    const f = () => requestAnimationFrame(() => scene.current?.theme());
    f();
    dark.addEventListener("change", f);
    return () => dark.removeEventListener("change", f);
  }, [theme]);

  return (
    <div ref={host} className="absolute inset-0" aria-label="3D view of the model. Drag to turn it.">
      {problem && <p className="absolute inset-x-0 top-1/3 text-center text-muted-foreground">{problem}</p>}
    </div>
  );
}
