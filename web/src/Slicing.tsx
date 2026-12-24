import { useEffect, useState } from "react";
import { api, loadChoices, use } from "./lib/store";
import type { Goal, Options } from "./lib/types";
import { plain } from "./lib/utils";
import { Field, Segments, Select, Slider } from "./ui/kit";

export const SWATCHES = ["#2F6FDE", "#E2DEDB", "#1F2326", "#E72F1D", "#F08A24", "#F2C230", "#3FA35B", "#1FA6A0", "#8B5CD6", "#E77FA8", "#6F4C2F", "#9AA3A9"];

export const GOALS: Record<Goal, [name: string, about: string]> = {
  mix: ["Mix", "Less plastic and less time, still solid"],
  plastic: ["Save plastic", "Hollow inside, for the lowest cost"],
  time: ["Save time", "Thicker layers, done sooner"],
  strong: ["Strong", "More walls, for parts that carry weight"],
  normal: ["No optimization", "Your settings, exactly as they are"],
};
export const goals = Object.keys(GOALS) as Goal[];
const AUTO = "auto";

/** What the print is optimized for, then plastic, layers, infill, walls, supports and colour. */
export function Slicing({ value: given, onChange, colour = true, fresh = false }: { value: Options; onChange: (o: Options) => void; colour?: boolean; /** Not used for a design yet, so the goal still decides what these are. */ fresh?: boolean }) {
  const [aimed, setAimed] = useState<Options | null>(null);
  const loose = fresh && given.goal !== "normal" && !given.byHand;
  useEffect(() => {
    let current = true;
    if (loose) api<Options>("/aim", "POST", given).then((o) => current && setAimed(o)).catch(() => {});
    return () => void (current = false);
  }, [loose, given.goal, given.machine]);
  const value: Options = loose && aimed?.goal === given.goal ? { ...given, quality: aimed.quality, infill: aimed.infill, walls: aimed.walls, hollow: aimed.hollow } : given;
  const choices = use((s) => s.choices[value.machine]);
  const slicer = use((s) => s.tools.find((t) => t.id === "slicer")?.path);
  useEffect(() => void (slicer && loadChoices(value.machine).catch(() => {})), [value.machine, slicer]);
  const set = (o: Partial<Options>) => onChange({ ...value, ...o });
  // Once a person sets one of these themselves, the AI no longer changes them.
  const own = (o: Partial<Options>) => set({ ...o, byHand: true });
  const aim = async (goal: Goal) => {
    const next = { ...value, goal, byHand: false };
    onChange(await api<Options>("/aim", "POST", next).catch(() => next));
  };
  const tuned = value.goal !== "normal" && !value.byHand;
  return (
    <div className="grid gap-4">
      <Field label="Optimize for" hint={`${GOALS[value.goal][1]}. ${tuned ? "The AI fine-tunes the settings below for each design." : value.goal === "normal" ? "" : "You changed the settings below, so the AI keeps them."}`}>
        <Select label="Optimize for" value={value.goal} options={goals} format={(g) => GOALS[g as Goal][0]} onChange={(g) => void aim(g as Goal)} />
      </Field>
      <Field label="Plastic" hint={value.autoMaterial ? "The AI picks the plastic that suits the design, and prefers what is loaded." : undefined}>
        <Select label="Plastic" value={value.autoMaterial ? AUTO : value.material} options={[AUTO, ...(choices?.materials ?? [value.material])]} format={(m) => (m === AUTO ? (value.autoMaterial ? `Auto (now ${plain(value.material)})` : "Auto") : plain(m))} onChange={(m) => set(m === AUTO ? { autoMaterial: true } : { autoMaterial: false, material: m })} />
      </Field>
      <Field label="Layers">
        <Select label="Layers" value={value.quality} options={choices?.qualities ?? [value.quality]} format={plain} onChange={(quality) => own({ quality })} />
      </Field>
      <Field label="Inside">
        <Segments label="Inside" value={value.hollow ? "hollow" : "filled"} options={[["filled", "Filled"], ["hollow", "Hollow"]]} onChange={(v) => own({ hollow: v === "hollow" })} />
      </Field>
      <Slider label={value.hollow ? "Branches that hold up the top" : "Infill"} unit="%" value={value.infill} min={0} max={100} step={1} onChange={(infill) => own({ infill })} />
      <Field label="Walls">
        <Segments label="Walls" value={String(value.walls)} options={[["0", "Standard"], ["2", "2"], ["3", "3"], ["4", "4"], ["6", "6"]]} onChange={(v) => own({ walls: +v })} />
      </Field>
      <Field label="Supports">
        <Segments label="Supports" value={value.supports === null ? "auto" : value.supports ? "on" : "off"} options={[["auto", "If needed"], ["on", "Always"], ["off", "Never"]]} onChange={(v) => set({ supports: v === "auto" ? null : v === "on" })} />
      </Field>
      {colour && (
        <Field label="Colour" hint={value.autoColour ? "The AI picks one that suits the design, from what is loaded." : undefined}>
          <Colour value={value.autoColour ? "" : value.colour} machine={value.machine} onAuto={() => set({ autoColour: true })} onChange={(colour) => set({ colour, autoColour: false })} />
        </Field>
      )}
    </div>
  );
}

/** What the printer holds right now, or only the spools of one plastic. */
export function useLoaded(machine: string, material?: string) {
  const printer = use((s) => s.printers.find((p) => p.machine === machine)?.id);
  const held = use((s) => (printer ? s.live[printer]?.filaments : undefined));
  // “PETG” fits “Snapmaker PETG-CF @U1”, the way the engine matches them.
  const words = material?.split("@")[0].toUpperCase().split(/[ -]/);
  return (held ?? []).filter((f) => f.loaded && f.material && (!words || words.includes(f.material.toUpperCase().split(/[ -]/)[0])));
}

/** Colours to pick from: first what the printer holds, then the usual ones, then any. */
export function Colour({ value, machine, material, onChange, onAuto }: { value: string; machine: string; /** Only offer spools of this plastic. */ material?: string; onChange: (hex: string) => void; onAuto?: () => void }) {
  const loaded = useLoaded(machine, material);
  const dot = (c: string, name: string) => (
    <button key={name} type="button" aria-label={name} title={name} aria-pressed={c.toUpperCase() === value.toUpperCase()} onClick={() => onChange(c.toUpperCase())} className="size-7 rounded-full border border-black/15 transition-transform hover:scale-110 active:scale-95 aria-pressed:outline-2 aria-pressed:outline-offset-2 aria-pressed:outline-foreground dark:border-white/25 pointer-coarse:size-9" style={{ background: c }} />
  );
  return (
    <div className="grid gap-2.5">
      {loaded.length > 0 && (
        <div className="flex flex-wrap items-center gap-1.5">
          {loaded.map((f, i) => dot(f.colour, `${f.material} in your printer${loaded.filter((x) => x.material === f.material).length > 1 ? `, ${i + 1}` : ""}`))}
          <span className="ml-1 text-[13px] text-muted-foreground">in your printer</span>
        </div>
      )}
      <div className="flex flex-wrap gap-1.5">
        {onAuto && <button type="button" aria-pressed={!value} onClick={onAuto} className="h-7 rounded-full border px-3 text-[13px] font-medium transition-colors hover:bg-accent aria-pressed:border-foreground aria-pressed:bg-accent pointer-coarse:h-9">Auto</button>}
        {SWATCHES.map((c) => dot(c, `Colour ${c}`))}
        <label title="Pick any colour" className="relative size-7 overflow-hidden rounded-full border bg-[conic-gradient(#e33,#fd3,#3c6,#3bd,#53e,#e3a,#e33)] pointer-coarse:size-9">
          <input type="color" aria-label="Pick any colour" value={value || "#2F6FDE"} onChange={(e) => onChange(e.target.value.toUpperCase())} className="absolute inset-0 size-full cursor-pointer opacity-0" />
        </label>
      </div>
    </div>
  );
}
