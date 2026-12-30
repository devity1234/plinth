// The scan side of a version: how far it is, what it waits for, and how close the model came to the scan.
import { AlertTriangleIcon, CheckIcon, CircleHelpIcon, CrosshairIcon, RefreshCwIcon, ScanLineIcon, ShieldCheckIcon, ShieldQuestionIcon, XIcon } from "lucide-react";
import { useEffect, useState, type ReactNode } from "react";
import { BANDS, FLAG, OUTSIDE, parseHeatmap, SYNTHETIC, UNDER, UNKNOWN, type Heatmap, type Metric } from "./lib/heatmap";
import { fetchAudit, fetchHeatmap, resumeScan, ScanError, type AuditAnswer } from "./lib/scans";
import { sha256Hex } from "./lib/sha256";
import { attempt, use } from "./lib/store";
import type { AuditMeasure, AuditReport, Design, FeatureComparison, FitReport, ScanRef, Vec3, Verdict, Version } from "./lib/types";
import { cn, num } from "./lib/utils";
import { ModelPicker } from "./ModelPicker";
import { GOAL_NAMES, MODE_NAMES, ScanPhases } from "./ScanUpload";
import { Button, IconButton, Segments, Switch } from "./ui/kit";

// ---- what the engine measured

export type Audit = { answer?: AuditAnswer; report: AuditReport | null; error?: string; again: () => void };

/** The audit of a version once it has a model, asked for again whenever something about it changes. */
export function useAudit(design?: Design, version?: Version): Audit {
  const scan = version?.scan;
  const heard = use((s) => {
    const e = scan ? s.activeScans[scan.sessionId] : undefined;
    return e && (e.type === "audit" || e.type === "done") ? `${e.runId} ${e.type}` : "";
  });
  const model = design && version && scan && version.stages[0].state === "passed" ? `${design.id}/${version.n}/${version.attempt}/${scan.revision}` : "";
  const key = model && `${model} ${version!.status} ${version!.stages.map((s) => s.state)} ${JSON.stringify(scan!.auditSummary)} ${heard}`;
  const [got, setGot] = useState<{ model: string; answer?: AuditAnswer; error?: string }>({ model: "" });
  const [turn, setTurn] = useState(0);
  useEffect(() => {
    if (!key) return;
    const stop = new AbortController();
    let timer = 0, tries = 0;
    const ask = async () => {
      try {
        const answer = await fetchAudit(design!.id, version!.n, stop.signal);
        setGot({ model, answer });
        if (answer.status === "pending" && ++tries < 200) timer = window.setTimeout(ask, answer.retryAfter * 1000);
      } catch (e) {
        if (!stop.signal.aborted) setGot({ model, error: (e as Error).message });
      }
    };
    void ask();
    return () => {
      stop.abort();
      clearTimeout(timer);
    };
  }, [key, turn]);
  // What was said about another model never shows on this one.
  const mine = got.model === model && !!model;
  const answer = mine ? got.answer : undefined;
  return { answer, report: answer?.status === "ready" ? answer.report : null, error: mine ? got.error : undefined, again: () => setTurn((t) => t + 1) };
}

export type HeatData = { data: Heatmap | null; loading: boolean; error?: string };

/** The deviations of the model, fetched once someone wants to see them and checked against the report. */
export function useHeatmap(report: AuditReport | null, wanted: boolean): HeatData {
  const map = report?.heatmap;
  const key = wanted && map ? `${map.url} ${map.sha256} ${report!.modelSha256}` : "";
  const [got, setGot] = useState<{ key: string; data?: Heatmap; error?: string }>({ key: "" });
  useEffect(() => {
    if (!key || got.key === key && got.data) return;
    const stop = new AbortController();
    void (async () => {
      try {
        const file = await fetchHeatmap(map!.url, stop.signal);
        if (map!.sha256 && (await sha256Hex(file)) !== map!.sha256) throw new ScanError("The heatmap arrived damaged");
        const data = parseHeatmap(file);
        if (data.modelSha !== report!.modelSha256 || data.referenceSha !== report!.referenceSha256) throw new ScanError("The heatmap does not belong to this audit");
        setGot({ key, data });
      } catch (e) {
        if (!stop.signal.aborted) setGot({ key, error: (e as Error).message });
      }
    })();
    return () => stop.abort();
  }, [key]);
  const mine = key && got.key === key;
  return { data: mine ? (got.data ?? null) : null, loading: !!key && !mine, error: mine ? got.error : undefined };
}

// ---- the legend

const mm = (x: number | null | undefined, digits = 2) => (x === null || x === undefined ? "–" : num(x, digits));
const signed = (x: number | null | undefined, digits = 2) => (x === null || x === undefined ? "–" : `${x > 0 ? "+" : x < 0 ? "−" : ""}${num(Math.abs(x), digits)}`);
const pct = (x: number | null | undefined) => (x === null || x === undefined ? "–" : `${num(x, 1)}%`);

/** The scale runs to here; everything further is the last colour. */
const END = 1.75;
const Scale = () => (
  <div>
    <div aria-hidden className="flex h-2 overflow-hidden rounded-full">
      {BANDS.map((b, i) => {
        const from = i ? BANDS[i - 1].to : 0;
        return <span key={b.to} title={`${b.label} mm`} style={{ background: b.colour, width: `${((Math.min(b.to, END) - from) / END) * 100}%` }} />;
      })}
    </div>
    <div className="relative mt-1 h-3.5 text-[10px] text-muted-foreground tabular-nums">
      {([[0, "0.0mm"], [0.5, "0.5mm"], [1, "1.0mm"], [1.5, "1.5mm+"]] as const).map(([at, text]) => (
        <span key={text} className={cn("absolute top-0", at === 1.5 ? "-translate-x-1/3" : at > 0 && "-translate-x-1/2")} style={{ left: `${(at / END) * 100}%` }}>{text}</span>
      ))}
    </div>
  </div>
);
const Key = ({ colour, striped, children }: { colour: string; striped?: boolean; children: ReactNode }) => (
  <span className="flex items-center gap-1.5">
    <span aria-hidden className="size-2.5 rounded-[3px]" style={{ background: striped ? `repeating-linear-gradient(45deg, ${colour} 0 2px, color-mix(in srgb, ${colour} 40%, white) 2px 4px)` : colour }} />
    {children}
  </span>
);

export function HeatLegend({ metric = "absolute", data, className }: { metric?: Metric; data?: Heatmap | null; className?: string }) {
  const outside = data?.flags.some((f) => f & FLAG.outside);
  return (
    <div className={className}>
      <Scale />
      <div className="mt-1.5 flex flex-wrap gap-x-3 gap-y-1 text-[11px] text-muted-foreground">
        <Key colour={UNKNOWN}>Unknown, never seen</Key>
        <Key colour={SYNTHETIC} striped>Inferred or repaired</Key>
        {metric !== "absolute" && <Key colour={UNDER[2].colour}>{metric === "signed" ? "Cool colours: under the scan" : "Cool colours: tighter than asked"}</Key>}
        {outside && <Key colour={OUTSIDE}>Outside the fit area</Key>}
      </div>
    </div>
  );
}

// ---- the card

export type HeatView = HeatData & { on: boolean; /** Whether it is on screen, and fits the model there. */ shown: boolean; mismatch: boolean; /** Why it can't be shown right now. */ blocked: string | null; toggle: (on: boolean) => void };
export type GhostView = { on: boolean; blocked: string | null; toggle: (on: boolean) => void };

type Props = { design: Design; version: Version; audit: Audit; heat: HeatView; ghost: GhostView; marked: Vec3 | null; onMark: (at: Vec3 | null) => void };

export function ScanAudit({ version: v, audit, heat, ghost, marked, onMark }: Props) {
  const scan = v.scan!;
  const live = use((s) => s.activeScans[scan.sessionId]);
  const working = v.status === "working";
  const stopped = v.status === "failed" || v.status === "cancelled";
  const needsOwner = !!scan.requiresOwnerAction && !working;
  // An event from before a retry says nothing about the run that goes on now.
  const now = live && !(working && (live.type === "done" || live.type === "failed" || live.type === "cancelled")) ? live : undefined;
  const r = audit.report;
  return (
    <section aria-label="1:1 scan and metrology audit" className="mb-5 overflow-hidden rounded-2xl border bg-card">
      <header className="flex items-center gap-2.5 border-b px-3.5 py-2.5">
        <ScanLineIcon className="size-4 shrink-0 text-muted-foreground" />
        <h3 className="min-w-0 flex-1 truncate font-semibold">1:1 Scan audit</h3>
        <span className="shrink-0 rounded-full bg-accent px-2 py-0.5 text-[11px] font-medium">{GOAL_NAMES[scan.goal]}</span>
        <span className="shrink-0 text-[11px] text-muted-foreground">{MODE_NAMES[scan.mode]}</span>
      </header>
      <div className="grid gap-4 p-3.5">
        {(working || needsOwner || stopped) && (
          <ScanPhases percent={now?.percent ?? scan.percent} phase={now?.phase ?? scan.phase} detail={working ? (now?.detail || undefined) : undefined} state={stopped ? "failed" : needsOwner ? "waiting" : "running"} />
        )}
        {needsOwner && <OwnerAction scan={scan} />}
        {r ? (
          <Report report={r} heat={heat} marked={marked} onMark={onMark} />
        ) : (
          !working && !needsOwner && <NoReport audit={audit} passed={v.stages[0].state === "passed"} />
        )}
        <div className="grid gap-3 border-t pt-3.5 first:border-t-0 first:pt-0">
          {r?.heatmap && (
            <div className="grid gap-2">
              <Toggle label="Deviation heatmap" about={heat.blocked ?? heat.error ?? (heat.mismatch ? "It belongs to another version of this model" : heat.loading ? "Loading the measurements" : "Colours the model by its distance to the scan")} bad={!!heat.error || heat.mismatch} on={heat.shown || (heat.on && heat.loading)} disabled={!!heat.blocked} onChange={heat.toggle} />
              {heat.shown && <HeatLegend metric={r.heatmap.metric} data={heat.data} />}
            </div>
          )}
          <Toggle label="Ghost reference scan" about={ghost.blocked ?? "Draws the raw scan over the model, in the same place"} on={ghost.on && !ghost.blocked} disabled={!!ghost.blocked} onChange={ghost.toggle} />
        </div>
      </div>
    </section>
  );
}

function Toggle({ label, about, bad, on, disabled, onChange }: { label: string; about: string; bad?: boolean; on: boolean; disabled?: boolean; onChange: (on: boolean) => void }) {
  return (
    <label className={cn("flex items-center justify-between gap-3", disabled && "pointer-events-none opacity-55")}>
      <span className="min-w-0"><span className="block font-medium">{label}</span><span className={cn("block text-[12px] text-muted-foreground", bad && "text-bad")}>{about}</span></span>
      <Switch label={label} on={on} onChange={(x) => !disabled && onChange(x)} />
    </label>
  );
}

function NoReport({ audit, passed }: { audit: Audit; passed: boolean }) {
  const text = audit.error ?? (!passed ? "The audit runs once there is a model to compare with the scan." : audit.answer?.status === "stale" ? "The model changed after it was measured. The audit runs again with the next check." : audit.answer?.status === "absent" ? "This model has not been measured against the scan." : "Measuring the model against the scan…");
  return (
    <p className="flex items-start gap-2 text-[13px] text-muted-foreground" role="status">
      <span className="min-w-0 flex-1">{text}</span>
      {passed && audit.answer?.status !== "pending" && <IconButton label="Look for the audit again" className="-my-1 pointer-coarse:size-9" onClick={audit.again}><RefreshCwIcon /></IconButton>}
    </p>
  );
}

/** A scan from a web link waits here: nothing of it reaches an AI, or runs, before the owner says so. */
function OwnerAction({ scan }: { scan: ScanRef }) {
  const usual = use((s) => s.pick);
  const [pick, setPick] = useState(usual);
  const [provider, setProvider] = useState(false);
  const [script, setScript] = useState(false);
  const [sent, setSent] = useState(false);
  const scripted = scan.goal !== "clone_mesh";
  const ready = scripted ? provider && script : true;
  const go = async () => {
    setSent(true);
    const ok = await attempt(() => resumeScan(scan.sessionId, { revision: scan.revision, allowProvider: provider, allowScript: script, pick: provider ? (pick ?? usual) : null }).then(() => true), "Approved. Carrying on.");
    if (!ok) setSent(false);
  };
  return (
    <div className="rounded-xl border border-warn/35 bg-[color-mix(in_srgb,var(--warn)_9%,transparent)] p-3">
      <p className="flex items-center gap-2 font-medium"><AlertTriangleIcon className="size-4 text-warn" />Waiting for your OK</p>
      <p className="mt-1 text-[13px] break-words text-muted-foreground">{scan.shared ? "This scan came in through a web link. " : ""}Look at the preview and the request first.</p>
      <div className="mt-3 grid gap-2.5 text-[13px]">
        <label className="flex items-center justify-between gap-3">
          <span>Let the AI see this scan<span className="block text-muted-foreground">Uses your subscription</span></span>
          <Switch label="Let the AI see this scan" on={provider} onChange={setProvider} />
        </label>
        <label className="flex items-center justify-between gap-3">
          <span>Run the code the AI writes<span className="block text-muted-foreground">{scripted ? "Needed to rebuild it. It runs on this computer without a sandbox." : "Not needed for an exact clone"}</span></span>
          <Switch label="Run the code the AI writes" on={script} onChange={setScript} />
        </label>
        {provider && <div className="flex items-center justify-between gap-3"><span className="text-muted-foreground">Which AI</span><ModelPicker value={pick ?? usual} onChange={(p) => p && setPick(p)} /></div>}
      </div>
      <div className="mt-3 flex flex-wrap items-center gap-2">
        <Button small look="solid" disabled={sent || !ready} onClick={go}>{provider || scripted ? "Approve & Run AI Rebuild" : "Run the checks without AI"}</Button>
        {!ready && <span className="text-[12px] text-muted-foreground">Turn both on to rebuild</span>}
      </div>
    </div>
  );
}

const VERDICT: Record<Verdict, [string, string, typeof CheckIcon]> = {
  pass: ["Pass", "text-good bg-[color-mix(in_srgb,var(--good)_13%,transparent)]", CheckIcon],
  fail: ["Fail", "text-bad bg-[color-mix(in_srgb,var(--bad)_13%,transparent)]", XIcon],
  inconclusive: ["Inconclusive", "text-warn bg-[color-mix(in_srgb,var(--warn)_14%,transparent)]", CircleHelpIcon],
};

function Gauge({ score, verdict, label }: { score: number | null; verdict: Verdict; label: string }) {
  const R = 40, C = 2 * Math.PI * R, share = score === null ? 0 : Math.min(100, Math.max(0, score)) / 100;
  return (
    <div role="meter" aria-label={label} aria-valuemin={0} aria-valuemax={100} aria-valuenow={score ?? undefined} aria-valuetext={score === null ? "No score" : `${Math.floor(share * 100)}%`} className="relative size-24 shrink-0">
      <svg viewBox="0 0 96 96" className="size-full -rotate-90" aria-hidden>
        <circle cx="48" cy="48" r={R} fill="none" strokeWidth="7" className="stroke-accent" />
        {share > 0 && <circle cx="48" cy="48" r={R} fill="none" strokeWidth="7" strokeLinecap="round" strokeDasharray={`${share * C} ${C}`} className={cn("transition-[stroke-dasharray] duration-700", verdict === "pass" ? "stroke-good" : verdict === "fail" ? "stroke-bad" : "stroke-warn")} />}
      </svg>
      <div className="absolute inset-0 grid content-center justify-items-center">
        {/* Rounded down, so it never claims more than was measured. */}
        <span className="text-2xl leading-none font-semibold tabular-nums">{score === null ? "–" : Math.floor(share * 100)}<span className="text-xs text-muted-foreground">{score !== null && "%"}</span></span>
      </div>
    </div>
  );
}

const Stat = ({ label, value, unit }: { label: string; value: string; unit?: string }) => (
  <div className="min-w-0 bg-card px-2.5 py-2">
    <dt className="truncate text-[11px] text-muted-foreground">{label}</dt>
    <dd className="truncate text-[15px] font-semibold tabular-nums">{value}{unit && value !== "–" && <span className="ml-0.5 text-[11px] font-medium text-muted-foreground">{unit}</span>}</dd>
  </div>
);
const Grid = ({ children }: { children: ReactNode }) => <dl className="grid grid-cols-3 gap-px overflow-hidden rounded-xl border bg-border">{children}</dl>;

function Measures({ m, uncertainty }: { m: AuditMeasure; uncertainty: number | null }) {
  const s = m.symmetric, b = m.boundsMm;
  return (
    <>
      <Grid>
        <Stat label="Mean error" value={mm(s.meanMm)} unit="mm" />
        <Stat label="P95 error" value={mm(s.p95Mm)} unit="mm" />
        <Stat label="Max Hausdorff" value={mm(m.sampledHausdorffMm)} unit="mm" />
        <Stat label="Within ±0.5mm" value={pct(s.within05Pct)} />
        <Stat label="Volume Δ" value={m.volumeDeltaPct === null ? "–" : `${signed(m.volumeDeltaPct, 1)}%`} />
        <Stat label="Uncertainty" value={uncertainty === null ? "unknown" : `±${mm(uncertainty)}`} unit={uncertainty === null ? undefined : "mm"} />
        <Stat label="ΔX size" value={signed(m.deltaSizeMm?.[0])} unit="mm" />
        <Stat label="ΔY size" value={signed(m.deltaSizeMm?.[1])} unit="mm" />
        <Stat label="ΔZ size" value={signed(m.deltaSizeMm?.[2])} unit="mm" />
      </Grid>
      <table className="w-full text-[12px] tabular-nums">
        <thead className="text-muted-foreground"><tr className="text-right [&>th]:font-normal"><th className="text-left">Direction</th><th>±0.5 mm</th><th>±1 mm</th><th>P95</th><th>Known</th></tr></thead>
        <tbody>
          {([["Scan → model", m.refToModel], ["Model → scan", m.modelToRef]] as const).map(([name, x]) => (
            <tr key={name} className="text-right"><td className="text-left font-medium">{name}</td><td>{pct(x.within05Pct)}</td><td>{pct(x.within10Pct)}</td><td>{mm(x.p95Mm)}</td><td>{pct(x.knownAreaPct)}</td></tr>
          ))}
        </tbody>
      </table>
      {b && <p className="text-[12px] text-muted-foreground">The true Hausdorff distance lies between {mm(b[0])} and {mm(b[1])} mm; the value above comes from samples.</p>}
    </>
  );
}

function Report({ report: r, marked, onMark }: { report: AuditReport; heat: HeatView; marked: Vec3 | null; onMark: (at: Vec3 | null) => void }) {
  const [view, setView] = useState<"raw" | "rigid">("raw");
  const aligned = view === "rigid" && r.rigid?.measured ? r.rigid.measured : null;
  const shown = aligned ?? r.raw;
  const [word, tone, Icon] = VERDICT[r.verdict];
  const fit = r.kind === "fit";
  const checked = r.physicalVerification === "independently_checked";
  return (
    <div className="grid gap-3.5">
      <div className="flex items-center gap-3.5">
        <Gauge score={fit ? (r.fit?.scorePct ?? null) : r.scorePct} verdict={r.verdict} label={fit ? "Fit score" : "1:1 accuracy score"} />
        <div className="min-w-0">
          <p className="font-medium">{fit ? "Fit score" : "1:1 accuracy score"}</p>
          <div className="mt-1 flex flex-wrap gap-1.5">
            <span className={cn("inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[12px] font-semibold", tone)}><Icon className="size-3.5" />{word}</span>
            <span title={checked ? "A measurement taken apart from the scan agrees" : "Nothing apart from the scan confirms the size. Check it with calipers."} className="inline-flex items-center gap-1 rounded-full border px-2 py-0.5 text-[12px] font-medium text-muted-foreground">
              {checked ? <ShieldCheckIcon className="size-3.5 text-good" /> : <ShieldQuestionIcon className="size-3.5" />}{checked ? "Physically checked" : "Not physically verified"}
            </span>
          </div>
          <p className="mt-1.5 text-[12px] text-muted-foreground">{fit ? `Share of the fit area within ±${mm(r.toleranceMm)} mm of the wanted gap` : `Agreement with the observed scan within ±${mm(r.toleranceMm)} mm`}</p>
        </div>
      </div>

      {r.fit && <Fit fit={r.fit} />}

      {r.rigid?.measured && <Segments<"raw" | "rigid"> label="Which alignment to show" value={view} onChange={setView} options={[["raw", "As built"], ["rigid", "Best fit (ICP)"]]} />}
      {aligned && <p className="text-[12px] text-muted-foreground">A diagnostic: the model moved onto the scan first, with {pct(r.rigid!.overlapPct)} overlap. The verdict and score always use it as built.</p>}
      {shown ? <Measures m={shown} uncertainty={r.uncertaintyMm} /> : <p className="text-[13px] text-muted-foreground">There were no measurements to take: the scan or the model is not complete enough.</p>}

      {r.issues.length > 0 && (
        <div>
          <p className="mb-1.5 text-[13px] font-semibold">{r.issues.length} {r.issues.length === 1 ? "issue" : "issues"}</p>
          <ul className="grid gap-1">
            {r.issues.map((i, k) => (
              <Spot key={k} at={i.atMm} marked={marked} onMark={onMark}>
                <AlertTriangleIcon className="mt-0.5 size-3.5 shrink-0 text-warn" />
                <span className="min-w-0 flex-1"><span className="block break-words">{i.detail}</span><span className="block text-[11px] text-muted-foreground">{i.code.replaceAll("_", " ").toLowerCase()}{i.featureId && ` · ${i.featureId}`}</span></span>
              </Spot>
            ))}
          </ul>
        </div>
      )}
      <Features all={r.features} tolerance={r.toleranceMm} marked={marked} onMark={onMark} />
    </div>
  );
}

/** Holes, pockets and pins. The engine judges those by size and place; flat faces count through the distances above. */
function Features({ all, tolerance, marked, onMark }: { all: FeatureComparison[]; tolerance: number; marked: Vec3 | null; onMark: (at: Vec3 | null) => void }) {
  const off = (f: FeatureComparison) => f.errorMm === null || f.errorMm > tolerance;
  const round = all.filter((f) => f.target.radiusMm !== null).sort((a, b) => Number(off(b)) - Number(off(a)));
  if (!round.length) return null;
  return (
    <div>
      <p className="mb-1.5 text-[13px] font-semibold">Holes and round details</p>
      <ul className="grid gap-1">{round.map((f) => <Feature key={f.id} f={f} off={off(f)} marked={marked} onMark={onMark} />)}</ul>
    </div>
  );
}

function Fit({ fit: f }: { fit: FitReport }) {
  const share = (n: number) => (f.error.samples ? pct((100 * n) / f.error.samples) : "–");
  return (
    <>
      <Grid>
        <Stat label="Wanted gap" value={mm(f.requestedClearanceMm)} unit="mm" />
        <Stat label="Smallest gap" value={signed(f.minimumSampleGapMm)} unit="mm" />
        <Stat label="Mean gap error" value={mm(f.error.meanMm)} unit="mm" />
        <Stat label="P95 gap error" value={mm(f.error.p95Mm)} unit="mm" />
        <Stat label="Too tight" value={share(f.tightSamples)} />
        <Stat label="Loose or apart" value={share(f.looseSamples)} />
      </Grid>
      <p className="text-[12px] text-muted-foreground">
        {f.insertion === "sampled_clear" ? "It slides into place at the points checked." : f.insertion === "blocked" ? <span className="text-bad">Something is in the way when it is put on.</span> : "Whether it can be put on was not checked."}
        {f.penetrationSamples > 0 && <span className="text-bad"> The two shapes overlap at {f.penetrationSamples.toLocaleString("en")} points.</span>}
      </p>
    </>
  );
}

/** A line about one place on the model; pressing it shows the place. */
function Spot({ at, marked, onMark, children }: { at?: number[] | null; marked: Vec3 | null; onMark: (at: Vec3 | null) => void; children: ReactNode }) {
  const p = at?.length === 3 ? (at as Vec3) : null;
  const on = !!p && marked === p;
  return (
    <li>
      <button type="button" disabled={!p} aria-pressed={p ? on : undefined} onClick={() => onMark(on ? null : p)} className="block w-full rounded-lg bg-accent px-2.5 py-2 text-left text-[13px] transition-shadow enabled:hover:ring-1 enabled:hover:ring-ring/40 aria-pressed:ring-2 aria-pressed:ring-ring">
        <span className="flex items-start gap-2">{children}{p && <CrosshairIcon className="mt-0.5 size-3.5 shrink-0 text-muted-foreground" />}</span>
        {p && <span className="mt-1 block pl-5.5 font-mono text-[11px] text-muted-foreground tabular-nums">X {mm(p[0], 1)} · Y {mm(p[1], 1)} · Z {mm(p[2], 1)} mm</span>}
      </button>
    </li>
  );
}

const KINDS = { plane: "Face", hole: "Hole", pocket: "Pocket", cylinder: "Pin" };

function Feature({ f, off, marked, onMark }: { f: FeatureComparison; off: boolean; marked: Vec3 | null; onMark: (at: Vec3 | null) => void }) {
  const width = (r: number | null | undefined) => (r == null ? "missing" : mm(2 * r));
  return (
    <Spot at={f.target.centerMm} marked={marked} onMark={onMark}>
      {off ? <XIcon aria-label="Off" className="mt-0.5 size-3.5 shrink-0 text-bad" /> : <CheckIcon aria-label="Within tolerance" className="mt-0.5 size-3.5 shrink-0 text-good" />}
      <span className="flex min-w-0 flex-1 flex-wrap justify-between gap-x-3">
        <span className="font-medium">{KINDS[f.target.kind]} ⌀ {width(f.target.radiusMm)} → {width(f.measured?.radiusMm)}{f.measured && " mm"}</span>
        {f.errorMm !== null && <span className={cn("tabular-nums", off && "text-bad")}>off by {mm(f.errorMm)} mm</span>}
      </span>
    </Spot>
  );
}
