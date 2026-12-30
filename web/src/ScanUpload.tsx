// Sending a scan bundle: the drop area, the progress, and the page behind a one-time link.
// Nothing here may import the store; the link page runs without pairing.
import { AlertTriangleIcon, CheckIcon, FileArchiveIcon, LockIcon, UploadIcon } from "lucide-react";
import { StrictMode, useEffect, useState } from "react";
import { createRoot } from "react-dom/client";
import { create } from "zustand";
import { cancelScan, phaseIndex, PHASES, uploadScanBundle, type ScanManifest, type ScanSession, type ScanUploadState, type UploadOptions, type UploadStage } from "./lib/scan-transfer";
import type { ScanGoal, ScanMode } from "./lib/types";
import { cn, num } from "./lib/utils";
import { Button } from "./ui/kit";

export const GOAL_NAMES: Record<ScanGoal, string> = { clone_mesh: "Exact clone", clone_cad: "CAD clone", build_around: "Build around it" };
export const MODE_NAMES: Record<ScanMode, string> = { object: "Object", area: "Area", macro: "Small detail" };
const size = (bytes: number) => (bytes < 1e6 ? `${num(bytes / 1e3)} KB` : `${num(bytes / 1e6, 1)} MB`);

/** The whole run on one bar, with a notch where each part of it begins, and the parts spelled out under it. */
export function ScanPhases({ percent, phase, detail, state = "running" }: { percent: number; phase: string; detail?: string; state?: "running" | "waiting" | "failed" | "done" }) {
  const at = state === "done" ? PHASES.length : phaseIndex(phase, percent);
  const shown = state === "done" ? 100 : Math.floor(Math.min(100, Math.max(0, percent)));
  return (
    <div>
      <div className="flex items-baseline justify-between gap-3">
        <p className="text-[2rem] leading-none font-semibold tabular-nums [font-stretch:90%]">{shown}<span className="ml-0.5 text-lg text-muted-foreground">%</span></p>
        <p className={cn("min-w-0 truncate text-[13px] font-medium", state === "failed" && "text-bad", state === "waiting" && "text-warn", state === "done" && "text-good")}>{state === "done" ? "Complete" : (PHASES[Math.min(at, PHASES.length - 1)]?.label ?? phase)}</p>
      </div>
      <div role="progressbar" aria-label="Scan progress" aria-valuemin={0} aria-valuemax={100} aria-valuenow={shown} className="relative mt-2.5 h-1.5 overflow-hidden rounded-full bg-accent">
        <div className={cn("h-full origin-left rounded-full transition-transform duration-500 ease-out", state === "failed" ? "bg-bad" : "bg-filament")} style={{ transform: `scaleX(${shown / 100})` }} />
        {PHASES.slice(1).map((p) => <span key={p.label} aria-hidden className="absolute inset-y-0 w-px bg-background/80" style={{ left: `${p.from}%` }} />)}
      </div>
      {detail && <p className="mt-2 text-[13px] break-words text-muted-foreground" aria-live="polite">{detail}</p>}
      <ol className="mt-2.5 flex flex-wrap gap-x-3 gap-y-1 text-[11px] font-medium">
        {PHASES.map((p, i) => (
          <li key={p.label} aria-current={i === at ? "step" : undefined} className={cn("flex items-center gap-1 text-muted-foreground/70", i < at && "text-muted-foreground", i === at && "text-foreground")}>
            {i < at ? <CheckIcon className="size-3 text-good" /> : <span aria-hidden className={cn("size-1.5 rounded-full border border-current", i === at && "bg-current", i === at && state === "running" && "animate-pulse")} />}
            {p.label}
          </li>
        ))}
      </ol>
    </div>
  );
}

// ---- the one upload of this window. It goes on while the window that started it is closed.

type Target = { base: string; token: string; paired?: UploadOptions["paired"] };
type Upload = { file: File; target: Target; state: ScanUploadState; manifest?: ScanManifest; session?: ScanSession; error?: string; stop: AbortController };
export const useUpload = create<{ job: Upload | null }>(() => ({ job: null }));

/** Before the computer has the whole bundle, closing the page would lose what was sent. */
export const stillSending = (s: UploadStage) => s === "reading" || s === "checking" || s === "connecting" || s === "sending";

export function startUpload(file: File, target: Target) {
  const was = useUpload.getState().job;
  was?.stop.abort();
  // A one-time link is exchanged once, so every later try uses what it got. A paired window can always start over.
  const session = was && was.target.token === target.token && (!target.paired || was.file === file) ? was.session : undefined;
  const stop = new AbortController();
  useUpload.setState({ job: { file, target, stop, session, state: { stage: "reading", percent: 0, phase: "Transfer", detail: "Reading the scan", sent: 0, total: file.size } } });
  const set = (change: Partial<Upload>) => useUpload.setState((s) => (s.job?.stop === stop ? { job: { ...s.job, ...change } } : s));
  void uploadScanBundle(target.base, target.token, file, { signal: stop.signal, session, paired: target.paired, onSession: (session) => set({ session }), onManifest: (manifest) => set({ manifest }) }, (state) => set({ state })).catch((e: Error) => {
    if (!stop.signal.aborted) set({ error: e.message });
  });
}

function cancel() {
  const job = useUpload.getState().job;
  if (!job) return;
  job.stop.abort();
  if (job.session && !job.session.receipt) void cancelScan(job.target.base, job.session);
  // A link's session is kept, so picking a file again says why it can't be used.
  useUpload.setState({ job: job.target.paired ? null : { ...job, error: undefined, state: { ...job.state, stage: "cancelled", detail: "" } } });
}

export function ScanUploader({ base, token, paired, onOpen }: Target & { onOpen?: (design: string, version: number) => void }) {
  const job = useUpload((s) => s.job);
  const [over, setOver] = useState(false);
  // A second file does not push aside one that is still on its way.
  const take = (f?: File | null) => f && !(job && !job.error && stillSending(job.state.stage)) && startUpload(f, { base, token, paired });
  const drag = {
    // Stopped here so the window behind does not also take the file as a model.
    onDragOver: (e: React.DragEvent) => { e.preventDefault(); e.stopPropagation(); setOver(true); },
    onDragLeave: () => setOver(false),
    onDrop: (e: React.DragEvent) => { e.preventDefault(); e.stopPropagation(); setOver(false); take(e.dataTransfer.files[0]); },
  };
  const picker = <input type="file" accept=".zip,application/zip,application/x-zip-compressed" className="sr-only" onChange={(e) => { take(e.target.files?.[0]); e.target.value = ""; }} />;

  if (!job)
    return (
      <label {...drag} className={cn("grid cursor-pointer justify-items-center gap-2 rounded-2xl border-2 border-dashed px-5 py-9 text-center transition-colors focus-within:border-ring hover:bg-accent", over && "border-ring bg-accent")}>
        <UploadIcon className="size-6 text-muted-foreground" />
        <span className="font-medium">Drop a scan bundle here</span>
        <span className="text-[13px] text-muted-foreground">or choose the .zip the scanner exported, up to 512 MB</span>
        {picker}
      </label>
    );

  const { state: s, manifest: m, error } = job;
  const failed = !!error || s.stage === "failed" || s.stage === "cancelled";
  const arrived = !!s.receipt;
  return (
    <div {...drag} className={cn("rounded-2xl border bg-card p-4", over && "border-ring")}>
      <div className="mb-4 flex items-center gap-3">
        <FileArchiveIcon className="size-5 shrink-0 text-muted-foreground" />
        <div className="min-w-0 flex-1">
          <p className="truncate font-medium">{job.file.name}</p>
          <p className="truncate text-[13px] text-muted-foreground tabular-nums">{s.stage === "sending" ? `${size(s.sent)} of ${size(s.total)}` : size(job.file.size)}{m && ` · ${GOAL_NAMES[m.buildGoal]} · ${m.device.model}`}</p>
        </div>
        {stillSending(s.stage) && !error && <Button small look="ghost" onClick={cancel}>Cancel</Button>}
      </div>

      <ScanPhases percent={s.percent} phase={s.phase} detail={error ? undefined : s.stage === "cancelled" ? "Cancelled. Nothing was kept." : s.detail} state={failed ? "failed" : s.stage === "review" ? "waiting" : s.stage === "done" ? "done" : "running"} />

      {error && <p role="alert" className="mt-3 flex gap-2 text-[13px] text-bad"><AlertTriangleIcon className="mt-0.5 size-3.5 shrink-0" />{error}</p>}
      {s.stage === "review" && <p className="mt-3 rounded-xl bg-[color-mix(in_srgb,var(--warn)_11%,transparent)] p-3 text-[13px]">{paired ? "It waits for your OK. Open it to look and approve." : "The scan arrived. It now waits for the owner of the computer to approve it."}</p>}
      {s.stage === "done" && !paired && <p className="mt-3 text-[13px] text-muted-foreground">The model is ready on the computer. You can close this page.</p>}

      <div className="mt-4 flex flex-wrap gap-2 empty:hidden">
        {arrived && onOpen && <Button small look="solid" onClick={() => onOpen(s.receipt!.designId, s.receipt!.version)}>Open in Studio</Button>}
        {error && <Button small look="solid" onClick={() => startUpload(job.file, { base, token, paired })}>Try again</Button>}
        {(paired || (!arrived && s.stage !== "cancelled")) && !(stillSending(s.stage) && !error) && (
          <label className="inline-flex h-8 cursor-pointer items-center rounded-[9px] px-2.5 text-[13px] font-medium text-muted-foreground focus-within:outline-2 focus-within:outline-ring hover:bg-accent hover:text-foreground pointer-coarse:h-11">
            {paired ? "Send another" : "Choose the file again"}{picker}
          </label>
        )}
      </div>
    </div>
  );
}

// ---- the page behind a one-time link

const LOGO = (
  <svg viewBox="0 0 512 512" className="size-11" aria-hidden>
    <rect width="512" height="512" rx="116" fill="#20262b" />
    <g fill="none" strokeLinecap="round" strokeWidth="34"><path d="M112 384h288" stroke="#8d979f" /><path d="M160 330h192M172 276h168M188 222h136M208 168h96" stroke="#f3f5f6" /><path d="M232 114h48" stroke="#4d8dff" /></g>
  </svg>
);

function UploadPage({ token }: { token: string | null }) {
  const stage = useUpload((s) => s.job?.state.stage);
  const failed = useUpload((s) => !!s.job?.error);
  const busy = !!stage && stillSending(stage) && !failed;
  useEffect(() => {
    if (!busy) return;
    const f = (e: BeforeUnloadEvent) => e.preventDefault();
    addEventListener("beforeunload", f);
    return () => removeEventListener("beforeunload", f);
  }, [busy]);
  const open = location.protocol === "http:" && !/^(localhost|127\.0\.0\.1)$/.test(location.hostname);
  return (
    <div className="scroll h-dvh bg-bench">
      <main className="grid min-h-full place-items-center px-4 pt-[max(2rem,env(safe-area-inset-top))] pb-[max(2rem,env(safe-area-inset-bottom))]">
        <div className="w-full max-w-md">
          {LOGO}
          <h1 className="mt-5 text-2xl font-semibold">Plinth Web Scan Uploader</h1>
          <p className="mt-2 mb-5 text-muted-foreground">Send one 3D scan to the computer that gave you this link. It can't see or change anything else there.</p>
          {token ? <ScanUploader base={location.origin} token={token} /> : (
            <div className="rounded-2xl border bg-card p-5">
              <p className="flex items-center gap-2 font-medium"><AlertTriangleIcon className="size-4 text-warn" />This page needs a fresh link</p>
              <p className="mt-1 text-[13px] text-muted-foreground">A link works once and is taken out of the address as soon as it opens, so reloading loses it. Ask for a new one, under Settings in Plinth.</p>
            </div>
          )}
          <p className={cn("mt-4 flex gap-2 text-[13px] text-muted-foreground", open && "text-warn")}>
            {open ? <AlertTriangleIcon className="mt-0.5 size-3.5 shrink-0" /> : <LockIcon className="mt-0.5 size-3.5 shrink-0" />}
            {open ? "This connection is not encrypted: others on this network could read the scan and the link. Only go on if you trust the network." : "Keep this page open until the bar passes Transfer. A broken connection picks up where it stopped."}
          </p>
        </div>
      </main>
    </div>
  );
}

export function mountUpload(token: string | null) {
  const dark = matchMedia("(prefers-color-scheme: dark)");
  const theme = () => (document.documentElement.dataset.theme = dark.matches ? "dark" : "light");
  theme();
  dark.addEventListener("change", theme);
  document.title = "Send a scan to Plinth";
  createRoot(document.getElementById("root")!).render(<StrictMode><UploadPage token={token} /></StrictMode>);
}
