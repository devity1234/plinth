import { Undo2Icon } from "lucide-react";
import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { api, attempt, toast, use } from "./lib/store";
import type { Version } from "./lib/types";
import { Colour, SWATCHES, useLoaded } from "./Slicing";
import type { Brush, Scene } from "./studio-scene";
import { cn } from "./lib/utils";
import { Button, IconButton, Segments, Slider } from "./ui/kit";

type Tool = "fill" | "brush" | "erase";

/** Said before anyone spends time on it: every colour needs a spool of the same plastic. */
export function Spools({ need, have, plastic, className }: { need: number; have: number; plastic: string; className?: string }) {
  return <p className={cn("text-[13px] text-warn", className)}>{need} colours need {need} spools of {plastic}, and your printer has {have} loaded. Load {need - have === 1 ? "one more" : `${need - have} more`} before you print.</p>;
}

/** The tools for painting on the model. Takes the place of the composer until the person is done. */
export function PaintBar({ v, base, scene, onBrush, onClose }: { v: Version; base: string; scene: RefObject<Scene | null>; onBrush: (b: Brush) => void; onClose: () => void }) {
  const machine = v.options.machine;
  const loaded = useLoaded(machine, v.options.material, v.autoPrint);
  const known = useLoaded(machine, undefined, v.autoPrint).length > 0;
  const heads = use((s) => s.choices[machine]?.heads ?? 4);
  const [tool, setTool] = useState<Tool>("fill");
  const [size, setSize] = useState(8);
  // The first colour in the printer that is not the model's own. There may be none.
  const [colour, setColour] = useState<string | null>(() => v.paint[0] ?? (known ? loaded.map((f) => f.colour.toUpperCase()) : SWATCHES).find((c) => c !== v.options.colour.toUpperCase()) ?? null);
  const [undo, setUndo] = useState(false);
  const [saving, setSaving] = useState(false);
  const touched = useRef(false);

  // Before the next click can happen, not some frames later.
  useLayoutEffect(() => onBrush({ kind: tool === "fill" ? "fill" : "brush", colour: tool === "erase" ? null : colour, size, room: heads - 1 }), [tool, size, colour, heads]);
  useEffect(() => {
    const s = scene.current;
    if (!s) return;
    s.onPaint = (can, full) => {
      setUndo(can);
      touched.current ||= can;
      if (full) toast(`Your printer fits ${heads} colours in one print, and all ${heads} are in use.`);
    };
    return () => void (s.onPaint = undefined);
  }, [heads]);
  useEffect(() => {
    const f = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "z" && !(e.target as HTMLElement).closest?.("input:not([type=range]),textarea")) {
        e.preventDefault();
        scene.current?.undoPaint();
      }
    };
    addEventListener("keydown", f);
    return () => removeEventListener("keydown", f);
  }, []);

  const cancel = () => {
    scene.current?.dropPaint();
    onClose();
  };
  const save = async () => {
    const paint = scene.current?.painter?.save();
    if (!paint || !touched.current) return cancel();
    setSaving(true);
    if (await attempt(() => api(`${base}/paint`, "POST", paint), "Slicing it with your paint")) onClose();
    else setSaving(false);
  };

  return (
    <div role="group" aria-label="Paint" className="pointer-events-auto mx-auto grid w-full max-w-(--chat-content-max-width) gap-3 rounded-2xl border bg-card p-3.5 shadow-sm">
      <div className="flex flex-wrap items-center gap-2">
        <div className="min-w-40 flex-1"><Segments label="Tool" value={tool} options={[["fill", "Fill"], ["brush", "Brush"], ["erase", "Erase"]]} onChange={setTool} /></div>
        <IconButton label="Undo" disabled={!undo} onClick={() => scene.current?.undoPaint()}><Undo2Icon /></IconButton>
        <Button small look="ghost" onClick={() => scene.current?.clearPaint()}>Clear all</Button>
      </div>
      {tool !== "erase" && <Colour value={colour ?? ""} machine={machine} material={v.options.material} printer={v.autoPrint} onChange={setColour} />}
      {tool !== "fill" && <Slider label={tool === "erase" ? "Eraser size" : "Brush size"} unit=" mm" value={size} min={1} max={40} step={0.5} onChange={setSize} />}
      {loaded.length === 1 && <Spools need={2} have={1} plastic={loaded[0].material} />}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <p className="min-w-0 flex-1 basis-52 text-[13px] text-muted-foreground">{tool === "fill" ? "Click an area to fill it. Click it again to spread further. Drag to turn the model." : "Draw on the model. Drag beside it to turn it."}</p>
        <div className="flex gap-2 max-sm:w-full max-sm:*:flex-1">
          <Button onClick={cancel}>Cancel</Button>
          <Button look="solid" disabled={saving} onClick={save}>Done</Button>
        </div>
      </div>
    </div>
  );
}
