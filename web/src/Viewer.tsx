import { useEffect, useRef, useState } from "react";
import { use } from "./lib/store";
import { Scene, type Moment } from "./studio-scene";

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
};

export default function Viewer({ url, colour, plate, built = 1, print = null, tools = null, moment = null, onPlay, angle = null, lift = 0 }: Props) {
  const host = useRef<HTMLDivElement>(null);
  const scene = useRef<Scene | null>(null);
  const [problem, setProblem] = useState("");
  const theme = use((s) => s.theme);
  const paint = tools?.join() ?? "";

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
    scene.current?.load(url).catch(() => current && setProblem("The model could not be loaded"));
    return () => void (current = false);
  }, [url]);
  // Without the lines the model alone is still worth showing, so this fails quietly.
  useEffect(() => void scene.current?.loadPrint(print, paint ? paint.split(",") : null).catch(() => {}), [print, paint]);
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
