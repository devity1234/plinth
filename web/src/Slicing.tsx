import { useEffect } from "react";
import { loadChoices, use } from "./lib/store";
import type { Options } from "./lib/types";
import { plain } from "./lib/utils";
import { Field, Segments, Select, Slider } from "./ui/kit";

export const SWATCHES = ["#2F6FDE", "#E2DEDB", "#1F2326", "#E72F1D", "#F08A24", "#F2C230", "#3FA35B", "#1FA6A0", "#8B5CD6", "#E77FA8", "#6F4C2F", "#9AA3A9"];

/** Machine, plastic, layer height, infill, supports and colour. */
export function Slicing({ value, onChange }: { value: Options; onChange: (o: Options) => void }) {
  const choices = use((s) => s.choices[value.machine]);
  const slicer = use((s) => s.tools.find((t) => t.id === "slicer")?.path);
  useEffect(() => void (slicer && loadChoices(value.machine).catch(() => {})), [value.machine, slicer]);
  const set = (o: Partial<Options>) => onChange({ ...value, ...o });
  return (
    <div className="grid gap-4">
      <Field label="Plastic">
        <Select label="Plastic" value={value.material} options={choices?.materials ?? [value.material]} format={plain} onChange={(material) => set({ material })} />
      </Field>
      <Field label="Layers">
        <Select label="Layers" value={value.quality} options={choices?.qualities ?? [value.quality]} format={plain} onChange={(quality) => set({ quality })} />
      </Field>
      <Slider label="Infill" unit="%" value={value.infill} min={0} max={100} step={5} onChange={(infill) => set({ infill })} />
      <Field label="Supports">
        <Segments label="Supports" value={value.supports === null ? "auto" : value.supports ? "on" : "off"} options={[["auto", "If needed"], ["on", "Always"], ["off", "Never"]]} onChange={(v) => set({ supports: v === "auto" ? null : v === "on" })} />
      </Field>
      <Colour value={value.colour} onChange={(colour) => set({ colour })} />
    </div>
  );
}

export function Colour({ value, onChange }: { value: string; onChange: (hex: string) => void }) {
  return (
    <Field label="Colour on screen">
      <div className="flex flex-wrap gap-1.5">
        {SWATCHES.map((c) => (
          <button key={c} type="button" aria-label={`Colour ${c}`} aria-pressed={c === value.toUpperCase()} onClick={() => onChange(c)} className="size-7 rounded-full border border-black/15 transition-transform hover:scale-110 active:scale-95 aria-pressed:outline-2 aria-pressed:outline-offset-2 aria-pressed:outline-foreground pointer-coarse:size-9" style={{ background: c }} />
        ))}
        <label title="Pick any colour" className="relative size-7 overflow-hidden rounded-full border bg-[conic-gradient(#e33,#fd3,#3c6,#3bd,#53e,#e3a,#e33)] pointer-coarse:size-9">
          <input type="color" aria-label="Pick any colour" value={value} onChange={(e) => onChange(e.target.value.toUpperCase())} className="absolute inset-0 size-full cursor-pointer opacity-0" />
        </label>
      </div>
    </Field>
  );
}
