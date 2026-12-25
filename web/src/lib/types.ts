export type Pick = { provider: string; model: string; effort?: string | null };
export type Engine = "auto" | "cad" | "blender" | "import";
export type StageState = "idle" | "running" | "passed" | "failed" | "skipped";
export type Check = { name: string; level: "ok" | "warn" | "fail"; detail: string };
export type Stage = { id: string; state: StageState; detail: string; checks: Check[] };
export type Param = { key: string; label: string; value: number; min: number; max: number; step?: number | null };
/** What the person cares about most. */
export type Goal = "normal" | "mix" | "plastic" | "time" | "strong";
export type Options = { goal: Goal; autoMaterial: boolean; autoColour: boolean; /** The AI may use more than one colour. */ several: boolean; byHand: boolean; hollow: boolean; walls: number; machine: string; material: string; quality: string; infill: number; supports: boolean | null; colour: string };
export type Slice = { options: Options; minutes: number; grams: number; metres: number; cost: number; layers: number; supports: boolean };
/** A model larger than the printer: its parts, spread over plates that print one after the other. */
export type Parts = { parts: number; pins: number; plain: number; plates: { parts: number; minutes: number; grams: number; layers: number }[] };
export type Status = "working" | "approve" | "ready" | "review" | "failed" | "cancelled";
export type Version = {
  n: number; parent: number | null; prompt: string; kind: "prompt" | "edit" | "remix" | "resize" | "import"; engine: Engine; pick: Pick | null;
  createdAt: string; status: Status; stages: Stage[]; attempt: number; notes: string; params: Param[];
  stats: { size: [number, number, number]; volumeCm3: number; triangles: number; needsSupports: boolean } | null;
  issues: { views: number[]; problem: string; fix: string }[]; options: Options; paint: string[]; why: string; slice: Slice | null; parts: Parts | null; approved: boolean; autoPrint: string | null; images: string[]; log: string[]; error: string | null;
};
export type Design = { id: string; title: string; createdAt: string; updatedAt: string; remixedFrom: { design: string; version: number; title: string } | null; source: Source | null; starred: boolean; versions: Version[] };
export type Source = { url: string; site: string; title: string; author: string; license: string };
/** What a model site says about a model. */
export type Page = { url: string; site: string; title: string; cover: string; author: string; license: string; minutes: number | null; grams: number | null };
export type Link = { via: "lan"; url: string; key: string } | { via: "cloud"; serial: string; device: string } | { via: "sm2"; host: string; token: string } | { via: "virtual" };
export type Printer = { id: string; name: string; link: Link; machine: string; tool: number; plateClear: boolean; /** What it held when it last answered. */ spools: Filament[] };
export type Filament = { material: string; brand: string; colour: string; loaded: boolean };
export type Live = { state: string; message: string; file: string; progress: number; elapsed: number; layer: number | null; layers: number | null; nozzles: [number, number][]; bed: [number, number] | null; filaments: Filament[] };
export type JobState = "waiting" | "sending" | "printing" | "done" | "failed" | "cancelled";
export type Job = { id: string; design: string; version: number; plate: number | null; title: string; printer: string; state: JobState; addedAt: string; startedAt: string | null; endedAt: string | null; file: string; minutes: number; grams: number; sent: number; error: string | null };
export type Settings = { reviewer: Pick | null; maxAttempts: number; remote: boolean; pricePerKg: number; currency: string; defaults: Options; slicerPath: string | null; blenderPath: string | null; updates: boolean; autostart: boolean; phoneMessages: string | null; watchPrints: boolean };
export type Totals = { prints: number; minutes: number; grams: number };
/** A newer Plinth. */
export type Release = { version: string; notes: string };
export type Tool = { id: string; name: string; purpose: string; path: string | null; installable: boolean };
export type Model = { id: string; name: string; about: string; older: boolean; efforts: string[]; defaultEffort: string | null };
/** A subscription being connected: what it is doing, its sign-in page, and what went wrong. */
export type Connecting = { id: string; text: string; url: string | null; code: boolean; error: string | null };
export type Provider = { id: string; name: string; ready: boolean; plan?: string; problem?: string; models: Model[] };
export type Choices = { machine: string; materials: string[]; qualities: string[]; heads: number };
