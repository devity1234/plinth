import { AlertTriangleIcon, CheckIcon, ChevronDownIcon, ChevronLeftIcon, ChevronRightIcon, CopyPlusIcon, DownloadIcon, EllipsisIcon, GlobeIcon, PaintbrushIcon, PrinterIcon, PuzzleIcon, RotateCcwIcon, ScanLineIcon, StarIcon, Trash2Icon, XIcon } from "lucide-react";
import { Suspense, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, useSyncExternalStore, type CSSProperties, type ReactNode } from "react";
import { Composer } from "./Composer";
import { ConnectButton, ConnectStatus } from "./Connect";
import { FitAuditCard } from "./FitAuditCard";
import { openScanner } from "./lib/links";
import { scanPreviewUrl } from "./lib/scans";
import { api, attempt, authHeaders, busy, fileUrl, focusComposer, go, inkOf, install, loadChoices, modelUrl, newest, paintUrl, pathUrl, startRemix, togetherUrl, use } from "./lib/store";
import type { Check, Design, Fitted, Job, Options, Parts, Stage, StageState, Vec3, Version } from "./lib/types";
import { ago, cn, duration, num, plain, plateOf } from "./lib/utils";
import { effortName, ProviderIcon } from "./ModelPicker";
import { PaintBar, Spools } from "./PaintBar";
import { PrintDialog } from "./PrintDialog";
import { Publish } from "./Publish";
import { HeatLegend, ScanAudit, useAudit, useHeatmap } from "./ScanAuditPanel";
import { Colour, GOALS, Slicing, useLoaded } from "./Slicing";
import { Button, IconButton, Menu, MenuItem, Modal, Select, Slider } from "./ui/kit";
import type { Brush, Guide, Moment, Scene } from "./studio-scene";
import type { Angle, Play } from "./Viewer";
import { Countdown, Player, Viewer } from "./Watch";

const NAMES: Record<string, [string, string]> = {
  model: ["Shape", "The AI writes the model and builds it"],
  mesh: ["Solid", "Closed, no holes, nothing loose"],
  print: ["Printable", "Fits, stands, walls thick enough"],
  angles: ["Every angle", "The AI looks at it from 18 sides"],
  slice: ["Slice", "Turned into layers for your printer"],
  approve: ["Your OK", "Nothing prints before you approve it"],
  printing: ["Print", "Starts when the plate is empty"],
};
// The same directions the engine takes its pictures from.
const ANGLES: Angle[] = [[0, 8], [45, 8], [90, 8], [135, 8], [180, 8], [225, 8], [270, 8], [315, 8], [0, 90], [45, 40], [135, 40], [225, 40], [315, 40], [45, -35], [135, -35], [225, -35], [315, -35], [0, -90]].map(([turn, tilt]) => ({ turn, tilt }));

const IDEAS = ["A phone stand with a slot for the charging cable", "A small dragon asleep on a pile of books", "A wall hook that holds two pairs of headphones", "A planter shaped like a low-poly fox"];

const roomy = matchMedia("(min-width: 1024px)");
const whenRoomy = (f: () => void) => { roomy.addEventListener("change", f); return () => roomy.removeEventListener("change", f); };
/** Whether the panel stands next to the model. Decided here and not in the styles, so there is only ever one composer. */
const useRoomy = () => useSyncExternalStore(whenRoomy, () => roomy.matches);

export function Studio({ id, n }: { id?: string; n?: number }) {
  const design = use((s) => (id ? s.designs[id] : undefined));
  const defaults = use((s) => s.settings?.defaults);
  const queue = use((s) => s.queue);
  const version = design && (design.versions.find((v) => v.n === n) ?? newest(design));
  const [angle, setAngle] = useState<Angle | null>(null);
  const [colour, setColour] = useState<string | null>(null);
  const wide = useRoomy();
  const foot = useRef<HTMLDivElement>(null);
  const [lift, setLift] = useState(150);
  const [preview, setPreview] = useState<Extract<Moment, { live: false }> | null>(null);
  // On a phone the question takes the place of the composer until the person wants a change.
  const [changing, setChanging] = useState(false);
  // Of a model in parts: the plate to look at, or null for the whole thing.
  const [chosen, setChosen] = useState<number | null | undefined>();
  // Putting the parts together: the step on screen, or null.
  const [step, setStep] = useState<number | null>(null);
  const [painting, setPainting] = useState(false);
  const [brush, setBrush] = useState<Brush | null>(null);
  const scene = useRef<Scene | null>(null);
  const stopPainting = useCallback(() => { setPainting(false); setBrush(null); }, []);
  const tick = useRef<Play | null>(null);
  const onPlay = useCallback<Play>((...x) => tick.current?.(...x), []);
  // Of a scan: the deviation colours, the raw scan drawn over the model, and the spot the audit points at.
  const [heatOn, setHeatOn] = useState(false);
  const [ghostOn, setGhostOn] = useState(false);
  const [mark, setMark] = useState<Vec3 | null>(null);
  const [heatState, setHeatState] = useState<"on" | "mismatch" | null>(null);
  const scan = version?.scan;
  const audit = useAudit(design, version);
  const scanRev = use((s) => (scan ? s.activeScans[scan.sessionId]?.previewRevision : undefined)) ?? scan?.previewRevision;

  useEffect(() => {
    const o = new ResizeObserver(() => setLift(foot.current?.offsetHeight ?? 150));
    if (foot.current) o.observe(foot.current);
    return () => o.disconnect();
  }, [!design]);
  useEffect(() => { setAngle(null); setColour(null); setPreview(null); setChanging(false); setChosen(undefined); setStep(null); setHeatOn(false); setGhostOn(false); setMark(null); setHeatState(null); stopPainting(); }, [id, n]);
  // Someone else, on a phone perhaps, may start work on this version meanwhile.
  useEffect(() => { if (version?.status === "working") stopPainting(); }, [version?.status]);

  // The Back button of a phone leaves painting or the preview before it leaves the design.
  useEffect(() => {
    if (!painting && !preview && step === null) return;
    const f = (e: Event) => { e.preventDefault(); if (painting) stopPainting(); else { setPreview(null); setStep(null); } };
    addEventListener("plinth-back", f);
    return () => removeEventListener("plinth-back", f);
  }, [painting, !preview, step === null]);

  // A print on several plates has several jobs: the one that runs counts, then the next one.
  const jobs = version ? queue.filter((j) => j.design === id && j.version === version.n) : [];
  const job = jobs.find(busy) ?? jobs.find((j) => j.state === "waiting") ?? jobs.at(-1);
  const printing = job?.state === "printing" ? job : undefined;
  const now = use((s) => (printing ? s.live[printing.printer] : undefined));
  const plates = version?.status !== "working" && version?.slice ? version.parts?.plates : undefined;
  // Until someone picks a plate it is the one on the printer. The whole thing has no lines to watch, only a plate has.
  const wish = chosen === undefined ? (printing?.plate ?? null) : chosen;
  // Slicing it again can leave fewer plates than there were.
  const pick = plates && (wish && wish <= plates.length ? wish : null);
  const plate = plates && preview && !pick ? 1 : pick;
  const onIt = !!now && (printing!.plate ?? null) === (plate ?? null);
  const steps = version?.status !== "working" && version?.slice ? (version.parts?.steps ?? []) : [];
  const at = step === null || !steps.length ? null : Math.min(step, steps.length - 1);
  const guide = useMemo(() => (at === null ? null : guideTo(version!, at)), [version, at]);
  const lines = !guide && version?.slice && (onIt || preview) ? pathUrl(design!, version, plate) : null;
  const moment: Moment | null = onIt ? { live: true, progress: now.progress, layer: now.layer } : version?.slice ? preview : null;
  // While it prints, the picture shows how far the real thing is.
  const built = onIt ? Math.max(0.01, now!.progress) : 1;
  const hasModel = !!version && version.stages[0].state === "passed";
  // Only the attempt number can change the file behind an address, so it is part of it.
  // An edit shows what it started from, faintly, until its own model is there.
  const before = !hasModel && version?.status === "working" ? design!.versions.find((v) => v.n === version.parent && v.stages[0].state === "passed") : undefined;
  const source = hasModel ? version : before;
  // Until there is a model, the reconstruction of the scan is what there is to look at.
  const scanOnly = !hasModel && !!scan && scanRev != null;
  const url = guide ? togetherUrl(design!, version!) : scanOnly ? scanPreviewUrl(design!.id, version!.n, scanRev) : source ? modelUrl(design!, source, plate) : null;
  // Heatmap and ghost are measured on the whole model as it is, so they step aside for everything that changes it.
  const unfit = !hasModel ? "Needs a model first" : painting ? "Not while painting" : onIt ? "Not while it prints" : null;
  const whole = !unfit && !plate && !guide && !preview;
  const heatData = useHeatmap(audit.report, heatOn && !unfit);
  const heated = heatOn && whole;
  const showWhole = () => { setPreview(null); setStep(null); setChosen(null); };
  const reference = ghostOn && whole && scan ? { url: scanPreviewUrl(design!.id, version!.n, scanRev ?? scan.revision), headers: authHeaders() } : null;
  const scanCard = version?.scan && (
    <ScanAudit
      design={design!}
      version={version}
      audit={audit}
      heat={{ ...heatData, on: heatOn, shown: heated && heatState === "on", mismatch: heated && heatState === "mismatch", blocked: unfit, toggle: (on) => { if (on) showWhole(); setHeatOn(on); } }}
      ghost={{ on: ghostOn && whole, blocked: unfit, toggle: (on) => { if (on) showWhole(); setGhostOn(on); } }}
      marked={mark}
      onMark={(at) => { if (at) { showWhole(); stopPainting(); } setMark(at); }}
    />
  );
  const options = version?.options ?? defaults;
  // A plate that is all one colour prints from one spool, whatever the rest of the model has.
  const ink = !guide && version ? inkOf(version, plate) : null;
  const paint = useMemo(() => (hasModel && !guide && ink === null && version.paint.length ? { url: paintUrl(design!, version, plate), colours: version.paint } : null), [hasModel, design?.id, version, plate, ink, !guide]);
  const shown = (ink && ink !== version?.options.colour ? ink : colour) ?? options?.colour ?? "#2F6FDE";

  return (
    <div className="flex h-full min-h-0 max-lg:flex-col" style={{ "--filament": shown } as CSSProperties}>
      <section className="relative min-w-0 flex-1 bg-bench max-lg:h-[42dvh] max-lg:flex-none data-painting:max-lg:h-auto data-painting:max-lg:flex-1" data-painting={painting || undefined} style={design ? undefined : { height: "100%" }}>
        <Suspense>
          <Viewer url={url} colour={shown} plate={plateOf(options?.machine ?? "")} built={scanOnly ? 1 : before ? 0 : built} print={lines} tools={paint && [shown, ...paint.colours]} moment={moment} onPlay={onPlay} angle={angle} lift={design ? lift : 0} paint={scanOnly ? null : paint} brush={brush} scene={scene} guide={guide} headers={scanOnly ? authHeaders() : undefined} digest={!!scan && !scanOnly} heatmap={heated ? heatData.data : null} onHeat={setHeatState} reference={reference} mark={whole ? mark : null} />
        </Suspense>
        {design && version && !painting && <Versions design={design} version={version} />}
        {!design && <Welcome />}
        {scanOnly && <p className="pointer-events-none absolute top-[4.25rem] left-3 flex items-center gap-2 rounded-full border bg-card/90 px-3 py-1 text-[12px] font-medium shadow-sm"><ScanLineIcon className="size-3.5" />Scan preview, not the model yet</p>}
        {heated && heatState === "on" && audit.report?.heatmap && (
          <div className="pointer-events-none absolute top-[4.25rem] right-3 w-52 rounded-xl border bg-card/90 p-2.5 shadow-sm max-lg:w-48">
            <p className="mb-1.5 text-[11px] font-semibold">Distance to the scan, mm</p>
            <HeatLegend metric={audit.report.heatmap.metric} data={heatData.data} className="max-lg:[&>div+div]:hidden" />
          </div>
        )}
        {design && (
          <div ref={foot} className="pointer-events-none absolute inset-x-0 bottom-0 px-4 pt-3 pb-4 max-lg:px-3 max-lg:pb-3">
            {painting && version ? <PaintBar v={version} base={`/designs/${design.id}/${version.n}`} scene={scene} onBrush={setBrush} onClose={stopPainting} /> : <>
            {plates && <Plates plates={plates} value={guide ? "guide" : (plate ?? null)} guide={steps.length > 1} onChange={(p) => { setPreview(null); if (p === "guide") return setStep(0); setStep(null); setChosen(p); }} />}
            <div className="flex justify-center lg:mb-3">
              {guide ? <Together v={version!} at={at!} onChange={setStep} /> : printing && now ? (
                <p className="flex items-baseline gap-3 rounded-full border bg-card px-4 py-1.5 shadow-sm">
                  <span className="text-lg font-semibold"><Countdown big minutes={printing.minutes} live={now} /></span>
                  <span className="text-[13px] text-muted-foreground">{now.state === "paused" ? "paused" : "left"}{now.layer && now.layers ? `, layer ${num(now.layer)} of ${num(now.layers)}` : ""}</span>
                </p>
              ) : version?.slice && version.status !== "working" && <Player key={plate} minutes={plates && plate ? plates[plate - 1].minutes : version.slice.minutes} moment={preview} onMoment={setPreview} tick={tick} />}
            </div>
            {wide && <div className="pointer-events-auto"><Composer design={design} version={version} /></div>}
            </>}
          </div>
        )}
      </section>
      {design && version && (
        <>
          <Panel key={`${design.id}/${version.n}`} scanCard={scanCard} wide={wide} design={design} version={version} job={job} onAngle={(i) => setAngle({ ...ANGLES[i] })} onColour={setColour} painting={painting} onPaint={() => { setPreview(null); setChosen(null); setStep(null); setPainting(true); }} onTogether={() => { setPreview(null); setStep(0); }} />
          {!wide && <div className={cn("shrink-0 border-t bg-background", painting && "hidden")}>
            {version.status === "approve" && version.slice && !changing ? <Approve key={version.slice.options.machine} v={version} base={`/designs/${design.id}/${version.n}`} onChange={() => { setChanging(true); focusComposer(); }} /> : <div className="p-2.5"><Composer design={design} version={version} /></div>}
          </div>}
        </>
      )}
    </div>
  );
}

/** What one step of the guide shows. Parts that are being put together on their own are shown alone until they join the rest. */
function guideTo(v: Version, at: number): Guide {
  const { list, steps } = v.parts!;
  const heaps: number[][] = [];
  let there: number[] = [];
  for (const s of steps.slice(0, at + 1)) {
    if (s.into.every((x) => !x)) {
      there = [];
      heaps.push([...s.moves]);
      continue;
    }
    // A finished group goes onto what came before it. New parts go onto what is on screen.
    if (heaps.length > 1 && heaps.at(-1)!.includes(s.moves[0])) heaps.pop();
    there = [...(heaps.at(-1) ?? [])];
    heaps.at(-1)?.push(...s.moves);
  }
  // The last step also brings back what is not joined to anything, like a lid.
  if (at === steps.length - 1) there = list.map((_, i) => i).filter((i) => !steps[at].moves.includes(i));
  const colour = (ink: number | null) => (ink ? (v.paint[ink - 1] ?? v.options.colour) : v.options.colour);
  return { items: list.map((x) => ({ from: x.from, count: x.count, colour: colour(x.ink) })), there, moves: steps[at].moves, into: steps[at].into };
}

/** Walks through putting the parts together. */
function Together({ v, at, onChange }: { v: Version; at: number; onChange: (step: number | null) => void }) {
  const { list, steps } = v.parts!;
  const s = steps[at], names = s.moves.map((i) => list[i]?.name);
  const what = names.length > 2 ? `${names.length} parts` : names.join(" and ");
  const begins = s.into.every((x) => !x);
  return (
    <div className="pointer-events-auto flex w-full max-w-(--chat-content-max-width) items-center gap-1.5 rounded-2xl border bg-card p-1.5 shadow-sm" role="group" aria-label="Put it together">
      <IconButton label="Step back" disabled={at === 0} onClick={() => onChange(at - 1)}><ChevronLeftIcon /></IconButton>
      <div className="min-w-0 flex-1 py-0.5 text-center" aria-live="polite">
        <p className="font-medium text-balance">{begins ? (at ? `Now take ${what}` : `Start with ${what}`) : what}</p>
        <p className="text-[13px] text-balance text-muted-foreground">{s.how || (begins ? `Step ${at + 1} of ${steps.length}` : "Put it on")}{(s.how || !begins) && `. Step ${at + 1} of ${steps.length}`}</p>
      </div>
      {at < steps.length - 1 ? <IconButton label="Next step" onClick={() => onChange(at + 1)}><ChevronRightIcon /></IconButton> : <IconButton label="Done" onClick={() => onChange(null)}><CheckIcon /></IconButton>}
    </div>
  );
}

/** The whole model, one plate of its parts the way they will print, or how they go together. */
function Plates({ plates, value, guide, onChange }: { plates: Parts["plates"]; value: number | null | "guide"; guide: boolean; onChange: (plate: number | null | "guide") => void }) {
  const show: [number | null | "guide", string][] = [[null, "Whole"], ...(guide ? [["guide", "Put it together"] as ["guide", string]] : []), ...plates.map((_, i): [number, string] => [i + 1, `Plate ${i + 1}`])];
  return (
    <div className="mb-2 flex justify-center">
      <div role="radiogroup" aria-label="What to show" className="pointer-events-auto flex max-w-full gap-0.5 overflow-x-auto rounded-full border bg-card p-1 shadow-sm [scrollbar-width:none]">
        {show.map(([p, name]) => (
          <button key={name} type="button" role="radio" aria-checked={p === value} title={typeof p === "number" ? plates[p - 1].names.join(", ") : undefined} onClick={() => onChange(p)} className="h-7 shrink-0 rounded-full px-3 text-[13px] font-medium text-muted-foreground transition-colors hover:text-foreground aria-checked:bg-accent aria-checked:text-foreground pointer-coarse:h-9">{name}</button>
        ))}
      </div>
    </div>
  );
}

function Welcome() {
  return (
    <div className="scroll pointer-events-none absolute inset-0">
    <div className="flex min-h-full flex-col items-center justify-end px-4 pt-6 pb-[max(1.25rem,6vh)]">
      <h1 className="mb-5 text-center text-[clamp(1.7rem,4vw,2.5rem)] leading-tight font-semibold">What are we printing?</h1>
      <Setup />
      <div className="pointer-events-auto w-full"><Composer /></div>
      <button type="button" onClick={openScanner} className="pointer-events-auto mt-3.5 flex min-h-10 max-w-full items-center gap-2 rounded-full border bg-card py-1.5 pr-4 pl-3.5 shadow-sm transition-[background,transform] hover:bg-[color-mix(in_srgb,var(--card),var(--foreground)_5%)] active:scale-[0.98] pointer-coarse:min-h-11">
        <ScanLineIcon className="size-4 shrink-0" /><span className="font-semibold whitespace-nowrap">Scan 3D</span><span className="truncate text-[13px] text-muted-foreground">Copy a real object 1:1</span>
      </button>
      <div className="pointer-events-auto mt-3.5 flex max-w-(--chat-content-max-width) flex-wrap justify-center gap-1.5 max-sm:hidden">
        {IDEAS.map((t) => (
          <button key={t} type="button" onClick={() => { use.setState({ draft: t }); focusComposer(); }} className="rounded-full border bg-card/80 px-3 py-1.5 text-[13px] text-muted-foreground transition-colors hover:text-foreground">{t}</button>
        ))}
      </div>
    </div>
    </div>
  );
}

/** First start: the two programs Plinth fetches by itself. */
function Setup() {
  const tools = use((s) => s.tools);
  const installing = use((s) => s.installing);
  const providers = use((s) => s.providers);
  // Blender is only needed for figures, so it does not hold up the first start.
  const missing = tools.filter((t) => t.id !== "blender" && t.installable && !t.path);
  const unconnected = providers && !providers.some((p) => p.ready) ? providers : [];
  if (!missing.length && !unconnected.length) return null;
  const busy = missing.some((t) => installing[t.id]);
  return (
    <div className="pointer-events-auto mb-3 w-full max-w-(--chat-content-max-width) divide-y rounded-2xl border bg-card px-4">
      {unconnected.length > 0 && (
        <div className="grid gap-2.5 py-3.5">
          <p className="font-medium">Connect a subscription you have</p>
          {unconnected.map((p) => (
            <div key={p.id} className="flex items-start justify-between gap-4">
              <div className="flex min-w-0 gap-2.5"><ProviderIcon id={p.id} className="mt-1 shrink-0" /><div className="min-w-0"><p>{p.name}</p><ConnectStatus p={p} /></div></div>
              <ConnectButton p={p} />
            </div>
          ))}
        </div>
      )}
      {missing.length > 0 && (
        <div className="flex items-center justify-between gap-4 py-3.5">
          <div className="min-w-0">
            <p className="font-medium">Get ready to print</p>
            {missing.map((t) => <p key={t.id} className="truncate text-[13px] text-muted-foreground">{t.name}: {installing[t.id] || t.purpose.toLowerCase()}</p>)}
          </div>
          <Button look="solid" disabled={busy} onClick={() => missing.forEach((t) => void install(t.id, t.name))}>{busy ? "Installing" : missing.length > 1 ? "Install both" : "Install"}</Button>
        </div>
      )}
    </div>
  );
}

function Versions({ design, version }: { design: Design; version: Version }) {
  return (
    <div className="absolute inset-x-0 top-0 flex gap-1.5 overflow-x-auto p-3 pr-6 [scrollbar-width:none]" role="tablist" aria-label="Versions">
      {design.versions.map((v) => (
        <button key={v.n} type="button" role="tab" aria-selected={v.n === version.n} title={v.prompt || (v.scan ? "Scanned" : "Dropped in")} onClick={() => go({ name: "studio", design: design.id, version: v.n })} className={cn("flex h-11 shrink-0 items-center gap-2 rounded-xl border bg-card/70 pr-3 pl-1.5 text-left text-[13px] text-muted-foreground transition-colors hover:bg-card", v.n === version.n && "bg-card text-foreground shadow-sm")}>
          <Thumb design={design} version={v} className="size-8 rounded-lg" />
          <span className="max-w-36 truncate">
            <span className="font-medium">{v.n}</span> {v.scan && (v.kind === "import" || v.kind === "prompt") ? "Scanned" : v.kind === "import" ? "Dropped in" : v.kind === "prompt" ? "First version" : v.prompt}
          </span>
        </button>
      ))}
    </div>
  );
}

export function Thumb({ design, version, className }: { design: Design; version: Version; className?: string }) {
  const done = version.stages[0].state === "passed";
  return (
    <span className={cn("grid shrink-0 place-items-center overflow-hidden bg-bench", className)}>
      {done ? <img src={fileUrl(design.id, version.n, "thumb.png", `&a=${version.attempt}${version.scan?.revision ?? ""}${version.stages[1].state}${version.options.colour.slice(1)}${version.paint.length ? version.paint.map((c) => c.slice(1)).join("") + (version.slice?.grams ?? "") : ""}`)} alt="" loading="lazy" className="size-full object-contain" onError={(e) => (e.currentTarget.style.visibility = "hidden")} onLoad={(e) => (e.currentTarget.style.visibility = "")} /> : <Beads version={version} className="w-1/2" />}
    </span>
  );
}

/** The pipeline as a tiny stack of layers. */
export function Beads({ version, className }: { version: Version; className?: string }) {
  return (
    <span className={cn("grid w-6 gap-[3px]", className)} aria-hidden>
      {version.stages.map((s) => <Bead key={s.id} state={s.state} thin />)}
    </span>
  );
}
function Bead({ state, thin, fill }: { state: StageState; thin?: boolean; fill?: number }) {
  return (
    <span className={cn("block overflow-hidden rounded-full bg-[color-mix(in_srgb,var(--foreground)_10%,transparent)]", thin ? "h-[3px]" : "h-[7px]")}>
      <span
        className={cn("block h-full rounded-full", state === "running" && fill === undefined && "extruding", (state === "running" || state === "passed") && "bg-filament", state === "failed" && "bg-bad")}
        style={fill !== undefined ? { transform: `scaleX(${fill})`, transformOrigin: "left", transition: "transform .8s ease-out" } : undefined}
      />
    </span>
  );
}

function Panel({ scanCard, wide, design, version: v, job, onAngle, onColour, painting, onPaint, onTogether }: { scanCard: ReactNode; wide: boolean; design: Design; version: Version; job?: Job; onAngle: (i: number) => void; onColour: (c: string | null) => void; painting: boolean; onPaint: () => void; onTogether: () => void }) {
  const [print, setPrint] = useState(false);
  const [remove, setRemove] = useState(false);
  const [publish, setPublish] = useState(false);
  const [anyway, setAnyway] = useState(false);
  const live = use((s) => (job ? s.live[job.printer] : undefined));
  const sent = use((s) => (job ? s.sending[job.id] : 0));
  const slicer = use((s) => s.tools.find((t) => t.id === "slicer")?.path);
  const working = v.status === "working";
  const base = `/designs/${design.id}/${v.n}`;
  const fix = () => {
    use.setState({ remix: false, draft: `Fix this: ${v.issues.map((i) => i.problem).join(" ") || v.stages.filter((s) => s.state === "failed").flatMap((s) => s.checks.filter((c) => c.level === "fail").map((c) => c.detail)).join(" ") || v.error || ""}` });
    focusComposer();
  };
  const okStage: Stage = { id: "approve", state: v.approved ? "passed" : v.status === "approve" ? "running" : "idle", detail: v.approved ? "Approved" : v.status === "approve" ? "Waiting for you" : "", checks: [] };
  const plates = v.parts && v.parts.plates.length > 1 ? v.parts.plates.length : 0;
  const where = job?.plate && plates ? `Plate ${job.plate} of ${plates}: ` : "";
  const printStage: Stage = {
    id: "printing",
    state: !job ? "idle" : busy(job) ? "running" : job.state === "done" ? "passed" : job.state === "failed" ? "failed" : "idle",
    detail: !job ? "" : where + (job.state === "printing" ? `${Math.round((live?.progress ?? 0) * 100)}%${live?.layer && live.layers ? `, layer ${num(live.layer)} of ${num(live.layers)}` : ""}` : job.state === "sending" ? `Sending the file, ${Math.round((sent ?? 0) * 100)}%` : job.state === "waiting" ? "Waiting in the queue" : job.state === "done" ? "Printed" : job.state === "failed" ? (job.error ?? "Failed") : "stopped"),
    checks: [],
  };

  const approve = v.slice && v.status === "approve" && <Approve key={v.slice.options.machine} v={v} base={base} onChange={focusComposer} />;
  const printBar = v.slice && v.status === "ready" && (
    <footer className="shrink-0 border-t p-5 max-lg:mb-5 max-lg:rounded-xl max-lg:border max-lg:p-3.5">
      <Facts slice={v.slice} />
      <Button look="solid" className="h-11 w-full text-[15px]" onClick={() => setPrint(true)}><PrinterIcon />{job && ["waiting", "sending", "printing"].includes(job.state) ? "Print another" : "Print"}</Button>
    </footer>
  );

  return (
    <aside className={cn("flex w-[372px] shrink-0 flex-col border-l bg-background max-lg:min-h-0 max-lg:w-full max-lg:flex-1 max-lg:border-l-0", painting && "max-lg:hidden")}>
      <div className="scroll min-h-0 flex-1 p-5 max-lg:p-4">
        <header className="mb-5">
          <div className="flex items-start gap-1">
            <Title design={design} />
            <IconButton label={design.starred ? "Remove star" : "Star"} aria-pressed={design.starred} onClick={() => attempt(() => api(`/designs/${design.id}`, "PATCH", { starred: !design.starred }))}>
              <StarIcon className={cn(design.starred && "fill-warn text-warn")} />
            </IconButton>
            <Menu trigger={<IconButton label="More"><EllipsisIcon /></IconButton>}>
              <MenuItem onClick={() => startRemix(design.id, v.n)}><CopyPlusIcon />Remix as new design</MenuItem>
              {!working && <MenuItem onClick={() => attempt(() => api(`${base}/retry`, "POST"), "Starting over")}><RotateCcwIcon />{v.engine === "import" ? "Check again" : "Make it again"}</MenuItem>}
              {v.stages[0].state === "passed" && <Save design={design} v={v} file="model.stl">Save model (STL)</Save>}
              {v.slice && !v.parts && <Save design={design} v={v} file="print.gcode">Save printer file (G-code)</Save>}
              {v.slice && v.parts?.plates.map((_, i) => <Save key={i} design={design} v={v} file={`plates/${i + 1}/print.gcode`}>Save plate {i + 1} (G-code)</Save>)}
              {v.stages[0].state === "passed" && v.engine !== "import" && <Save design={design} v={v} file="model.py">Save script (Python)</Save>}
              {v.slice && v.kind !== "import" && <MenuItem onClick={() => setPublish(true)}><GlobeIcon />Publish to the gallery</MenuItem>}
              <MenuItem danger onClick={() => setRemove(true)}><Trash2Icon />Delete design</MenuItem>
            </Menu>
          </div>
          {v.prompt && <p className="mt-1.5 text-muted-foreground">{v.prompt}</p>}
          {v.images.length > 0 && <div className="mt-2.5 flex gap-1.5">{v.images.map((f) => <img key={f} src={fileUrl(design.id, v.n, f)} alt="Reference" className="size-12 rounded-lg border object-cover" />)}</div>}
          <p className="mt-2 flex flex-wrap items-center gap-x-2.5 gap-y-1 text-[13px] text-muted-foreground">
            {v.pick && v.kind !== "import" && <By v={v} />}
            <span>{ago(v.createdAt)}</span>
            {design.source && <a href={design.source.url} target="_blank" rel="noreferrer" className="underline underline-offset-2 hover:text-foreground">{design.source.site}{design.source.author && `, by ${design.source.author}`}</a>}
            {design.source?.license && <span>Licence: {design.source.license}</span>}
            {design.remixedFrom && <button type="button" className="underline underline-offset-2 hover:text-foreground" onClick={() => go({ name: "studio", design: design.remixedFrom!.design, version: design.remixedFrom!.version })}>from {design.remixedFrom.title}</button>}
          </p>
        </header>

        {scanCard}
        {!wide && printBar}
        <ol className="grid grid-cols-1 gap-3.5">
          {[...v.stages, okStage, printStage].map((s) => (
            <StageRow key={s.id} stage={s} v={v} design={design} fill={s.id === "printing" && job?.state === "printing" ? (live?.progress ?? 0) : undefined} onAngle={onAngle} />
          ))}
        </ol>

        {v.status === "review" && !v.scan?.requiresOwnerAction && (
          <Notice title="A check still fails" text={`Plinth tried ${v.attempt} ${v.attempt === 1 ? "time" : "times"}. Look at the model${v.scan ? " and the scan audit" : ""}, then decide. It won't print unless you approve it.`}>
            <Button small look="solid" onClick={fix}>Describe a fix</Button>
            <Button small onClick={() => (v.scan ? setAnyway(true) : attempt(() => api(`${base}/approve`, "POST", {}), "Approved. Slicing it now."))}>Approve it anyway</Button>
          </Notice>
        )}
        {(v.status === "failed" || v.status === "cancelled") && (
          <Notice title={v.status === "failed" ? "This version stopped" : "You stopped this version"} text={v.error ?? "Nothing was printed."}>
            {/* A model that passed its checks is not thrown away because the slicer failed. */}
            <Button small look="solid" onClick={() => attempt(() => (v.stages[4].state === "failed" || (v.stages[3].state === "passed" && !v.slice) ? api(`${base}/slice`, "POST", v.options) : api(`${base}/retry`, "POST")))}>Try again</Button>
            {v.stages[3].state !== "idle" && !slicer && <Button small onClick={() => go({ name: "settings" })}>Install the slicer</Button>}
          </Notice>
        )}

        {v.parts && !working && <InParts design={design} v={v} p={v.parts} onTogether={onTogether} />}
        {!working && v.fits.length > 0 && <FitAuditCard fits={v.fits} className="mt-5" />}
        {!working && v.fits.some((f) => f.case) && <Snug v={v} base={base} design={design} f={v.fits.find((f) => f.case)!} />}
        {v.notes && <Section title="Notes from the AI"><p className="whitespace-pre-line text-muted-foreground">{v.notes}</p></Section>}
        {v.params.length > 0 && !working && <Sizes v={v} base={base} design={design} />}
        {v.stages[2].state !== "idle" && !working && <Paint v={v} base={base} onColour={onColour} onPaint={painting ? undefined : onPaint} />}
        {v.stages[2].state !== "idle" && !working && <Reslice id={design.id} v={v} base={base} />}
        {v.log.length > 0 && (
          <Section title="What was fixed on the way">
            <ul className="grid gap-1.5 text-[13px] text-muted-foreground">{v.log.map((l, i) => <li key={i}>{l}</li>)}</ul>
          </Section>
        )}
      </div>

      {/* Approving now would print it without the paint that is not saved yet. */}
      {!painting && wide && (approve || printBar)}
      <PrintDialog design={design} version={v} open={print} onClose={() => setPrint(false)} />
      <Publish design={design} version={v} open={publish} onClose={() => setPublish(false)} />
      <Modal open={anyway} onClose={() => setAnyway(false)} title="Approve a model that misses the scan?">
        <p className="mb-5 text-muted-foreground">It did not pass as a 1:1 copy. A part that has to fit something may not. The audit stays with this version.</p>
        <div className="flex justify-end gap-2">
          <Button onClick={() => setAnyway(false)}>Go back</Button>
          <Button look="danger" onClick={() => { setAnyway(false); void attempt(() => api(`${base}/approve`, "POST", {}), "Approved. Slicing it now."); }}>Approve anyway</Button>
        </div>
      </Modal>
      <Modal open={remove} onClose={() => setRemove(false)} title={`Delete ${design.title}?`}>
        <p className="mb-5 text-muted-foreground">This deletes {design.versions.length === 1 ? "the model" : `all ${design.versions.length} versions`} and the files on this computer. It can't be undone.</p>
        <div className="flex justify-end gap-2">
          <Button onClick={() => setRemove(false)}>Keep it</Button>
          <Button look="danger" onClick={async () => { if (await attempt(() => api(`/designs/${design.id}`, "DELETE"), "Deleted")) go({ name: "library" }); }}>Delete design</Button>
        </div>
      </Modal>
    </aside>
  );
}

/** How tight a case sits, as measured on the finished model, and a small print to try it. */
function Snug({ v, base, design, f }: { v: Version; base: string; design: Design; f: Fitted }) {
  const rows: [string, number | null | undefined][] = [["Sides", f.sides], ["Top and bottom", f.ends], ["Corners", f.corners]];
  const say = (x: number) => (Math.abs(x) < 0.005 ? "touching" : `${num(Math.abs(x), 2)} mm ${x > 0 ? "of room" : "pressed"}`);
  const start = async () => {
    const r = await attempt(() => api<{ version: number }>(`${base}/rim`, "POST"), "Making the fit test");
    if (r) go({ name: "studio", design: design.id, version: r.version });
  };
  return (
    <Section title={`Fit on the ${f.name}`}>
      <dl className="grid gap-1">
        {rows.map(([k, x]) => <div key={k} className="flex justify-between gap-3"><dt className="text-muted-foreground">{k}</dt><dd>{x == null ? "open" : say(x)}</dd></div>)}
      </dl>
      <p className="mt-2 text-[13px] text-muted-foreground">Measured on this model, per side.{!v.rim && v.stages[4].state === "passed" && " Every printer and spool is a little different, so try the rim before you print the whole case."}</p>
      {!v.rim && v.stages[4].state === "passed" && <Button small className="mt-3" onClick={start}>Make a fit test</Button>}
    </Section>
  );
}

/** What comes off the printer, plate by plate, and how it goes together. */
function InParts({ design, v, p, onTogether }: { design: Design; v: Version; p: Parts; onTogether: () => void }) {
  const printer = use((s) => s.printers.find((x) => x.id === v.autoPrint && x.machine === v.slice?.options.machine) ?? s.printers.find((x) => x.machine === v.slice?.options.machine));
  const queue = use((s) => s.queue);
  if (p.parts < 2) return <Section title="Turned to fit"><p className="text-muted-foreground">It is longer than the plate, so it lies at an angle to fit in one piece.</p></Section>;
  const jobs = (plate: number) => queue.filter((j) => j.design === design.id && j.version === v.n && (j.plate ?? 1) === plate);
  const done = (plate: number) => jobs(plate).some((j) => j.state === "done");
  const printed = p.plates.filter((_, i) => done(i + 1)).length;
  const state = (plate: number) => (jobs(plate).some(busy) ? "printing now" : jobs(plate).some((j) => j.state === "waiting") ? "in the queue" : done(plate) ? "printed" : "");
  const add = (plate: number) => attempt(() => api("/queue", "POST", { design: design.id, version: v.n, printer: printer!.id, copies: 1, plate }), "Added to the queue");
  return (
    <Section title={printed ? `Parts: ${printed} of ${p.plates.length} ${p.plates.length === 1 ? "plate" : "plates"} printed` : "Made in parts"} extra={p.steps.length > 1 && <Button small look="ghost" onClick={onTogether}><PuzzleIcon />Put it together</Button>}>
      <p className="text-muted-foreground">
        {v.build.length > 0 ? `The AI planned it as ${p.parts} parts, so each one prints flat and clean and they fit together.` : `It is bigger than your printer, so it prints as ${p.parts} parts on ${p.plates.length} ${p.plates.length === 1 ? "plate" : "plates"}.`}{" "}
        {p.pins > 0 ? `${p.pins} ${p.pins === 1 ? "pin prints" : "pins print"} with them. Push the pins into the holes to line the parts up, with a drop of glue to keep them together.` : v.build.length ? "" : "Glue them together where they meet."}
        {p.plain > 0 && (p.pins > 0 || v.build.length > 0) && ` ${p.plain} ${p.plain === 1 ? "joint is" : "joints are"} too thin for a pin and only ${p.plain === 1 ? "needs" : "need"} glue.`}
      </p>
      <ul className="mt-2 divide-y">
        {p.plates.map((x, i) => {
          const now = state(i + 1), ink = inkOf(v, i + 1);
          return (
            <li key={i} className="flex items-center gap-3 py-2.5">
              {v.paint.length > 0 && <span aria-hidden className="size-3.5 shrink-0 rounded-full border border-black/15 dark:border-white/25" style={{ background: ink ?? `linear-gradient(135deg, ${v.options.colour} 50%, ${v.paint[0]} 50%)` }} />}
              <div className="min-w-0 flex-1">
                <p>{x.names.length ? x.names.join(", ") : x.parts ? `${x.parts} ${x.parts === 1 ? "part" : "parts"}` : "Pins"}</p>
                <p className="text-[13px] text-muted-foreground">{p.plates.length > 1 && `Plate ${i + 1}, `}{duration(x.minutes)}, {num(x.grams, 1)} g{now && <span className={cn(now === "printed" && "text-good")}>, {now}</span>}</p>
              </div>
              {v.status === "ready" && p.plates.length > 1 && printer && (!now || now === "printed") && <Button small onClick={() => add(i + 1)} aria-label={`Print plate ${i + 1}${now ? " again" : ""}`}>{now ? "Again" : "Print"}</Button>}
            </li>
          );
        })}
      </ul>
      {v.params.some((x) => x.key === "fit") && <p className="mt-2 text-[13px] text-muted-foreground">Try two parts before you print the rest. If they are too tight or too loose, change the room between parts under Sizes.</p>}
    </Section>
  );
}

/** The one question Plinth always asks. */
function Approve({ v, base, onChange }: { v: Version; base: string; onChange: () => void }) {
  const printers = use((s) => s.printers);
  const live = use((s) => s.live);
  const [on, setOn] = useState(v.autoPrint);
  const [sent, setSent] = useState(false);
  const p = printers.find((x) => x.id === on) ?? printers.find((x) => x.machine === v.slice!.options.machine) ?? printers[0];
  const approve = async (printOn: string | null) => {
    setSent(true);
    const other = printOn && p.machine !== v.slice!.options.machine;
    if (!(await attempt(() => api(`${base}/approve`, "POST", { printOn }), printOn ? (other ? `Approved. Slicing it for ${p.name}, then it joins the queue.` : `Approved. It is in the queue for ${p.name}.`) : "Approved"))) return setSent(false);
    const free = printOn && ["idle", "done", "cancelled"].includes(live[p.id]?.state ?? "");
    if (free && !other && !p.plateClear) use.setState({ asking: p.id });
  };
  return (
    <footer className="shrink-0 border-t p-5 max-lg:border-t-0 max-lg:p-4 max-lg:pt-3">
      <div className="flex items-baseline justify-between gap-3 max-lg:mb-2.5">
        <p className="text-base font-semibold">Print this?</p>
        <Brief slice={v.slice!} />
      </div>
      <p className="mt-0.5 mb-3 max-lg:hidden text-[13px] text-muted-foreground">Every check passed. Turn it around, watch it print, then decide.</p>
      <div className="max-lg:hidden"><Facts slice={v.slice!} /></div>
      {printers.length > 1 && <Select label="Printer" className="mb-2" value={p.id} options={printers.map((x) => x.id)} format={(id) => printers.find((x) => x.id === id)?.name ?? ""} onChange={setOn} />}
      {/* A phone needs the room for the model and its story, so there it is one row. */}
      <div className="grid gap-2 max-lg:flex">
        {p && <Button look="solid" className="h-11 w-full min-w-0 text-[15px] max-lg:w-auto max-lg:flex-1 max-lg:px-3" disabled={sent} onClick={() => approve(p.id)}><CheckIcon className="max-lg:hidden" /><span className="truncate">Approve and print</span></Button>}
        <div className={cn("flex gap-2", !p && "max-lg:flex-1")}>
          <Button look={p ? "soft" : "solid"} className="flex-1 max-lg:h-11 max-lg:px-3" disabled={sent} onClick={() => approve(null)}>{p ? <><span className="max-lg:hidden">Approve, print later</span><span className="lg:hidden">Later</span></> : "Approve"}</Button>
          <Button className="flex-1 max-lg:h-11 max-lg:px-3" onClick={() => { use.setState({ remix: false }); onChange(); }}>Change it</Button>
        </div>
      </div>
    </footer>
  );
}

function Brief({ slice: s }: { slice: NonNullable<Version["slice"]> }) {
  const currency = use((x) => x.settings?.currency ?? "$");
  return <p className="flex gap-3 text-[13px] font-medium whitespace-nowrap text-muted-foreground lg:hidden"><span>{duration(s.minutes)}</span><span>{num(s.grams, 1)} g</span><span>{currency}{s.cost.toFixed(2)}</span></p>;
}
function Facts({ slice: s }: { slice: NonNullable<Version["slice"]> }) {
  const currency = use((x) => x.settings?.currency ?? "$");
  return (
    <dl className="mb-3 grid grid-cols-3 text-[13px] text-muted-foreground">
      <Fact label="Time" value={duration(s.minutes)} />
      <Fact label="Plastic" value={`${num(s.grams, 1)} g`} />
      <Fact label="Cost" value={`${currency}${s.cost.toFixed(2)}`} />
    </dl>
  );
}
const Fact = ({ label, value }: { label: string; value: string }) => <div><dt>{label}</dt><dd className="text-base font-medium text-foreground">{value}</dd></div>;

function Save({ design, v, file, children }: { design: Design; v: Version; file: string; children: ReactNode }) {
  return <MenuItem render={<a href={fileUrl(design.id, v.n, file, "&download=1")} download />}><DownloadIcon />{children}</MenuItem>;
}

function By({ v }: { v: Version }) {
  const name = use((s) => s.providers?.find((p) => p.id === v.pick!.provider)?.models.find((m) => m.id === v.pick!.model)?.name) ?? v.pick!.model;
  return <span className="flex items-center gap-1.5"><ProviderIcon id={v.pick!.provider} className="size-3.5" />{name}{v.pick!.effort && `, ${effortName(v.pick!.effort).toLowerCase()}`}</span>;
}

function Title({ design }: { design: Design }) {
  const [text, setText] = useState(design.title);
  useEffect(() => setText(design.title), [design.title]);
  const box = useRef<HTMLTextAreaElement>(null);
  // Not every browser fits a text field to its text by itself.
  useLayoutEffect(() => {
    if (CSS.supports("field-sizing", "content")) return;
    box.current!.style.height = "0";
    box.current!.style.height = `${box.current!.scrollHeight}px`;
  }, [text]);
  const save = () => (text.trim() && text !== design.title ? attempt(() => api(`/designs/${design.id}`, "PATCH", { title: text })) : setText(design.title));
  return (
    <textarea ref={box} aria-label="Name" rows={1} value={text} onChange={(e) => setText(e.target.value.replace(/\n/g, ""))} onBlur={save} onKeyDown={(e) => { if (e.key === "Enter") { e.preventDefault(); e.currentTarget.blur(); } if (e.key === "Escape") setText(design.title); }} className="-ml-1.5 field-sizing-content min-w-0 flex-1 resize-none rounded-lg bg-transparent px-1.5 text-xl leading-snug font-semibold [font-stretch:92%] outline-none hover:bg-accent focus:bg-accent" />
  );
}

function Notice({ title, text, children }: { title: string; text: string; children: ReactNode }) {
  return (
    <div className="mt-5 rounded-xl border border-warn/35 bg-[color-mix(in_srgb,var(--warn)_9%,transparent)] p-3.5">
      <p className="flex items-center gap-2 font-medium"><AlertTriangleIcon className="size-4 text-warn" />{title}</p>
      <p className="mt-1 text-[13px] break-words text-muted-foreground">{text}</p>
      <div className="mt-3 flex flex-wrap gap-2">{children}</div>
    </div>
  );
}

function Section({ title, children, extra }: { title: string; children: ReactNode; extra?: ReactNode }) {
  return (
    <section className="mt-6 border-t pt-5">
      <div className="mb-3 flex items-center justify-between"><h3 className="font-semibold">{title}</h3>{extra}</div>
      {children}
    </section>
  );
}

function StageRow({ stage: s, v, design, fill, onAngle }: { stage: Stage; v: Version; design: Design; fill?: number; onAngle: (i: number) => void }) {
  const [name, about] = NAMES[s.id];
  const views = use((x) => x.views);
  const seen = s.id === "angles" && (s.state === "passed" || s.state === "failed" || s.detail.startsWith("Looking"));
  const more = s.checks.length > 0 || seen;
  const [open, setOpen] = useState<boolean | null>(null);
  const shown = more && (open ?? s.state === "failed");
  const flagged = new Set(v.issues.flatMap((i) => i.views));
  return (
    <li className="min-w-0">
      <button type="button" disabled={!more} aria-expanded={more ? shown : undefined} onClick={() => setOpen(!shown)} className="block w-full cursor-default text-left enabled:cursor-pointer">
        <Bead state={s.state} fill={fill} />
        <span className="mt-1.5 flex items-baseline gap-2">
          <span className={cn("shrink-0 font-medium", s.state === "idle" && "text-muted-foreground")}>{name}</span>
          <span className={cn("min-w-0 flex-1 text-[13px] text-muted-foreground", s.id === "angles" && !shown ? "truncate" : "", s.state === "failed" && "text-bad")}>{s.detail || (s.state === "skipped" ? "Skipped" : s.state === "idle" ? about : "")}</span>
          {s.state === "passed" && <CheckIcon className="size-3.5 shrink-0 self-center text-good" />}
          {s.state === "failed" && <XIcon className="size-3.5 shrink-0 self-center text-bad" />}
          {more && <ChevronDownIcon className={cn("size-3.5 shrink-0 self-center text-muted-foreground transition-transform duration-200", shown && "rotate-180")} />}
        </span>
      </button>
      {s.id === "model" && s.state === "running" && <Writing of={`${design.id}/${v.n}`} />}
      <div className={cn("grid transition-[grid-template-rows] duration-300 ease-drawer", shown ? "grid-rows-[1fr]" : "grid-rows-[0fr]")}>
        <div className="min-h-0 overflow-hidden" inert={!shown}>
          {s.checks.length > 0 && <ul className="mt-2 grid gap-1.5">{s.checks.map((c) => <CheckLine key={c.name} c={c} />)}</ul>}
          {seen && shown && (
            <>
              {v.issues.length > 0 && <ul className="mt-2 grid gap-2 text-[13px]">{v.issues.map((i, k) => <li key={k} className="rounded-lg bg-accent px-2.5 py-2"><span className="block">{i.problem}</span>{i.fix && <span className="block text-muted-foreground">{i.fix}</span>}</li>)}</ul>}
              <div className="mt-2.5 grid grid-cols-6 gap-1 p-0.5">
                {ANGLES.map((_, i) => (
                  <button key={i} type="button" title={views[i]} aria-label={`Look at it: ${views[i]}`} onClick={() => onAngle(i)} className={cn("overflow-hidden rounded-md border bg-white transition-transform hover:scale-105 active:scale-95", flagged.has(i + 1) && "outline-2 outline-bad")}>
                    <img loading="lazy" src={fileUrl(design.id, v.n, `views/view${i + 1}.png`, `&a=${v.attempt}`)} alt="" className="aspect-square w-full object-cover" />
                  </button>
                ))}
              </div>
            </>
          )}
        </div>
      </div>
    </li>
  );
}

function CheckLine({ c }: { c: Check }) {
  return (
    <li className="flex gap-2 text-[13px]">
      {c.level === "ok" ? <CheckIcon className="mt-0.5 size-3.5 shrink-0 text-good" /> : c.level === "warn" ? <AlertTriangleIcon className="mt-0.5 size-3.5 shrink-0 text-warn" /> : <XIcon className="mt-0.5 size-3.5 shrink-0 text-bad" />}
      <span><span className="font-medium">{c.name}</span> <span className="text-muted-foreground">{c.detail}</span></span>
    </li>
  );
}

function Writing({ of }: { of: string }) {
  const text = use((s) => s.stream[of]);
  const box = useRef<HTMLPreElement>(null);
  useEffect(() => { if (box.current) box.current.scrollTop = 1e6; }, [text]);
  if (!text) return null;
  return <pre ref={box} className="mt-2 max-h-24 overflow-hidden rounded-lg bg-accent px-2.5 py-2 font-mono text-[11px] leading-relaxed whitespace-pre-wrap text-muted-foreground [mask-image:linear-gradient(transparent,black_45%)]">{text.slice(-900)}</pre>;
}

function Sizes({ v, base, design }: { v: Version; base: string; design: Design }) {
  const start = useMemo(() => Object.fromEntries(v.params.map((p) => [p.key, p.value])), [v.params]);
  const [now, setNow] = useState(start);
  const changed = v.params.some((p) => now[p.key] !== p.value);
  const apply = async () => {
    const r = await attempt(() => api<{ version: number }>(`${base}/resize`, "POST", now));
    if (r) go({ name: "studio", design: design.id, version: r.version });
  };
  return (
    <Section title="Sizes">
      <div className="grid gap-2.5">
        {v.params.map((p) => <Slider key={p.key} label={p.label || p.key} value={now[p.key]} min={p.min} max={p.max} step={p.step || (p.max - p.min) / 100} onChange={(x) => setNow({ ...now, [p.key]: x })} />)}
      </div>
      {changed && (
        <div className="mt-3 flex gap-2">
          <Button small look="solid" onClick={apply}>Build at these sizes</Button>
          <Button small look="ghost" onClick={() => setNow(start)}>Reset</Button>
        </div>
      )}
    </Section>
  );
}

/** Changes a colour at once: another one prints with the same lines. Painted areas have their own. */
function Paint({ v, base, onColour, onPaint }: { v: Version; base: string; onColour: (c: string | null) => void; onPaint?: () => void }) {
  const machine = v.options.machine;
  const heads = use((s) => s.choices[machine]?.heads ?? 1);
  const slicer = use((s) => s.tools.find((t) => t.id === "slicer")?.path);
  useEffect(() => void (slicer && loadChoices(machine).catch(() => {})), [machine, slicer]);
  // -1 is the model's own colour, then the painted ones.
  const [spot, setSpot] = useState(-1);
  const at = spot < v.paint.length ? spot : -1;
  const saved = at < 0 ? v.options.colour : v.paint[at];
  const [now, setNow] = useState(saved);
  useEffect(() => setNow(saved), [saved, at]);
  // The colour field fires on every step; save once it rests, or when the design closes before that.
  const late = useRef<(() => void) | null>(null);
  useEffect(() => {
    if (now === saved) return void (late.current = null);
    if (at < 0) onColour(now);
    late.current = () => { late.current = null; void attempt(() => api(`${base}/colour`, "POST", { colour: now, spot: at < 0 ? null : at })).then(() => onColour(null)); };
    const t = setTimeout(late.current, 350);
    return () => clearTimeout(t);
  }, [now]);
  useEffect(() => () => late.current?.(), []);
  const loaded = useLoaded(machine, v.options.material, v.autoPrint);
  const all = [v.options.colour, ...v.paint];
  const missing = all.some((c) => !loaded.some((f) => alike(f.colour, c)));
  return (
    <Section title="Colour" extra={heads > 1 && v.stats && <Button small look="ghost" disabled={!onPaint} onClick={onPaint}><PaintbrushIcon />{v.paint.length ? "Change the paint" : "Paint areas"}</Button>}>
      {v.paint.length > 0 && (
        <div role="radiogroup" aria-label="Which colour to change" className="mb-3 flex flex-wrap gap-1.5">
          {all.map((c, i) => (
            <button key={i} type="button" role="radio" aria-checked={i - 1 === at} onClick={() => setSpot(i - 1)} className="flex h-8 items-center gap-2 rounded-full border pr-3 pl-1.5 text-[13px] font-medium transition-colors hover:bg-accent aria-checked:border-foreground aria-checked:bg-accent pointer-coarse:h-11">
              <span className="size-5 rounded-full border border-black/15 dark:border-white/25" style={{ background: i - 1 === at ? now : c }} />{i ? (v.paint.length > 1 ? `Paint ${i}` : "Paint") : "Model"}
            </button>
          ))}
        </div>
      )}
      <Colour value={now} machine={machine} material={v.options.material} printer={v.autoPrint} onChange={setNow} />
      {loaded.length > 0 && (loaded.length < all.length ? <Spools need={all.length} have={loaded.length} plastic={loaded[0].material} className="mt-2.5" /> : missing && <p className="mt-2.5 text-[13px] text-muted-foreground">{all.length > 1 ? "Not every colour here is" : "This colour is not"} in your printer any more. Pick one that is, or Plinth prints with the closest one.</p>)}
      {v.paint.length > 0 && <p className="mt-2.5 text-[13px] text-muted-foreground">Paint you add by hand stays with this version. If you change the shape, the new version starts without it.</p>}
    </Section>
  );
}
/** Close enough that nobody would call it another colour. */
function alike(a: string, b: string) {
  const n = (h: string) => [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16));
  const [p, q] = [n(a), n(b)];
  return p.reduce((s, x, i) => s + Math.abs(x - q[i]), 0) < 90;
}

function Reslice({ id, v, base }: { id: string; v: Version; base: string }) {
  const [o, setO] = useState<Options>(v.options);
  useEffect(() => setO(v.options), [v.options]);
  const [open, setOpen] = useState(false);
  const changed = JSON.stringify(o) !== JSON.stringify(v.options);
  return (
    <Section title="How it prints" extra={<Button small look="ghost" onClick={() => setOpen(!open)}>{open ? "Hide" : "Change"}</Button>}>
      {!open ? (
        <div className="text-muted-foreground">
          <p><span className="font-medium text-foreground">{GOALS[v.options.goal][0]}.</span> {plain(v.options.material)}, {plain(v.options.quality)}, {v.options.hollow ? "hollow inside" : `${v.options.infill}% infill`}{v.options.walls > 0 && `, ${v.options.walls} walls`}{v.slice?.supports ? ", with supports" : ""}</p>
          {v.why && <p className="mt-1.5">{v.why}</p>}
        </div>
      ) : (
        <>
          <Slicing value={o} onChange={setO} colour={false} parts={(v.parts?.parts ?? 0) > 1} />
          {changed && (
            <div className="mt-4 flex gap-2">
              <Button small look="solid" onClick={async () => { const r = await attempt(() => api<{ version?: number }>(`${base}/slice`, "POST", o), "Slicing again"); if (r?.version) go({ name: "studio", design: id, version: r.version }); }}>Slice with these</Button>
              <Button small look="ghost" onClick={() => setO(v.options)}>Reset</Button>
            </div>
          )}
        </>
      )}
    </Section>
  );
}
