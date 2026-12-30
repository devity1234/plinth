// Scans that are on their way, wherever they were sent from. It only offers to open them: a phone that
// uploads something never moves the screen of anyone else.
import { ScanLineIcon } from "lucide-react";
import { go, use } from "./lib/store";
import { cn } from "./lib/utils";
import { stillSending, useUpload } from "./ScanUpload";
import { Bar } from "./ui/kit";

type Item = { key: string; title: string; note: string; percent: number; warn?: boolean; design?: string; open: () => void };

function useScans(): Item[] {
  const designs = use((s) => s.designs);
  const active = use((s) => s.activeScans);
  const job = useUpload((s) => s.job);
  const items: Item[] = [];
  if (job && !job.error && stillSending(job.state.stage)) items.push({ key: "upload", title: job.file.name, note: "Sending", percent: job.state.percent, open: () => use.setState({ scanOpen: true }) });

  const known = new Set<string>();
  for (const d of Object.values(designs))
    for (const v of d.versions) {
      if (!v.scan) continue;
      known.add(v.scan.sessionId);
      const waits = !!v.scan.requiresOwnerAction && v.status !== "working";
      if (!waits && v.status !== "working") continue;
      const percent = waits ? v.scan.percent : (active[v.scan.sessionId]?.percent ?? v.scan.percent);
      items.push({ key: `${d.id}/${v.n}`, title: d.title, note: waits ? "Needs your OK" : "Being rebuilt", percent, warn: waits, design: d.id, open: () => go({ name: "studio", design: d.id, version: v.n }) });
    }
  // Heard of before its design exists.
  for (const e of Object.values(active))
    if (!known.has(e.id) && e.percent < 100 && !["done", "failed", "cancelled"].includes(e.type ?? "")) items.push({ key: e.id, title: "A scan is coming in", note: e.detail || e.phase, percent: e.percent, open: () => (e.designId ? go({ name: "studio", design: e.designId, version: e.version ?? undefined }) : use.setState({ scanOpen: true })) });
  return items.slice(0, 3);
}

/** Lines in the sidebar, or one strip above the tabs on a phone, where there is no sidebar. */
export function ScanActivity({ floating }: { floating?: boolean }) {
  const items = useScans();
  const view = use((s) => s.view);
  if (floating) {
    // Not over the design that shows it already, nor over the window that does.
    const it = items.find((x) => !(view.name === "studio" && view.design && view.design === x.design));
    if (!it) return null;
    return (
      <button type="button" onClick={it.open} className="relative flex h-9 shrink-0 items-center gap-2 border-t bg-card px-4 text-left text-[13px] font-medium md:hidden">
        <span aria-hidden className="absolute -top-px left-0 h-0.5 bg-filament transition-[width] duration-500" style={{ width: `${it.percent}%` }} />
        <ScanLineIcon className={cn("size-4 shrink-0", it.warn && "text-warn")} />
        <span className="min-w-0 flex-1 truncate">{it.title} <span className={cn("text-muted-foreground", it.warn && "text-warn")}>{it.note}</span></span>
        <span className="shrink-0 text-muted-foreground tabular-nums">{Math.floor(it.percent)}%</span>
      </button>
    );
  }
  if (!items.length) return null;
  return (
    <div className="shrink-0 divide-y border-t">
      {items.map((it) => (
        <button key={it.key} type="button" onClick={it.open} title={it.design ? "Open in Studio" : undefined} className="block w-full px-5 py-2.5 text-left transition-colors hover:bg-accent">
          <span className="flex justify-between gap-2 text-[13px]"><span className="truncate font-medium">{it.title}</span><span className="shrink-0 text-muted-foreground tabular-nums">{Math.floor(it.percent)}%</span></span>
          <Bar value={it.percent / 100} className="mt-1.5" />
          <span className={cn("mt-1 block truncate text-[12px] text-muted-foreground", it.warn && "text-warn")}>{it.note}</span>
        </button>
      ))}
    </div>
  );
}
