// Metrology-grade dimensional sizing audit card for phone cases and fitted parts.
import { AlertTriangleIcon, ApertureIcon, CheckIcon, ChevronDownIcon, RulerIcon, SmartphoneIcon, XIcon } from "lucide-react";
import { useState } from "react";
import type { DimItem, Fitted } from "./lib/types";
import { cn } from "./lib/utils";

type FitVerdict = "pass" | "warn" | "fail";

const VERDICT_META: Record<FitVerdict, { label: string; pill: string; ring: string; Icon: typeof CheckIcon }> = {
  pass: {
    label: "Perfect Fit",
    pill: "text-good bg-[color-mix(in_srgb,var(--good)_13%,transparent)]",
    ring: "stroke-good",
    Icon: CheckIcon,
  },
  warn: {
    label: "Check Fit",
    pill: "text-warn bg-[color-mix(in_srgb,var(--warn)_14%,transparent)]",
    ring: "stroke-warn",
    Icon: AlertTriangleIcon,
  },
  fail: {
    label: "Out of Spec",
    pill: "text-bad bg-[color-mix(in_srgb,var(--bad)_13%,transparent)]",
    ring: "stroke-bad",
    Icon: XIcon,
  },
};

const DOT_TONE: Record<DimItem["status"], { dot: string; text: string; row: string; label: string }> = {
  ok: {
    dot: "bg-good",
    text: "text-foreground",
    row: "",
    label: "Within spec",
  },
  warn: {
    dot: "bg-warn",
    text: "text-warn",
    row: "bg-[color-mix(in_srgb,var(--warn)_7%,transparent)]",
    label: "Warning",
  },
  fail: {
    dot: "bg-bad",
    text: "text-bad",
    row: "bg-[color-mix(in_srgb,var(--bad)_7%,transparent)]",
    label: "Out of spec",
  },
};

function fmtMm(x: number): string {
  return Math.abs(x) < 0.005 ? "0.00" : x.toFixed(2);
}

function fmtSignedMm(x: number): string {
  if (Math.abs(x) < 0.005) return "0.00 mm";
  return `${x > 0 ? "+" : "−"}${Math.abs(x).toFixed(2)} mm`;
}

function isClearanceLike(item: DimItem): boolean {
  const t = item.target.trim();
  if (t.includes("±") || /^[+\-−]?0\./.test(t)) return true;
  const l = item.label;
  if (/\b(back|thick|width|height|opening|cutout|port|usb|button|action|vol|camera control)\b/i.test(l)) return false;
  return /\b(left|right|top|bottom|side|end|corner|gap|clearance|offset|play)\b/i.test(l);
}

function fmtDimMeasured(item: DimItem): string {
  const v = item.measuredMm;
  if (v === null || v === undefined || !Number.isFinite(v)) return "–";
  if (Math.abs(v) < 0.005) return "0.00 mm";
  if (v < 0) return `−${Math.abs(v).toFixed(2)} mm`;
  if (isClearanceLike(item) && v < 5) return `+${v.toFixed(2)} mm`;
  return `${v.toFixed(2)} mm`;
}

function resolveVerdict(f: Fitted): FitVerdict | null {
  if (f.verdict === "pass" || f.verdict === "warn" || f.verdict === "fail") return f.verdict;
  if (f.dims && f.dims.length > 0) {
    if (f.dims.some((d) => d.status === "fail")) return "fail";
    if (f.dims.some((d) => d.status === "warn")) return "warn";
    return "pass";
  }
  if (typeof f.scorePct === "number" && Number.isFinite(f.scorePct)) {
    return f.scorePct >= 85 ? "pass" : f.scorePct >= 60 ? "warn" : "fail";
  }
  return null;
}

export function FitAuditCard({ fits, className }: { fits: Fitted[]; className?: string }) {
  if (!fits || fits.length === 0) return null;
  return (
    <div className={cn("grid gap-3", className)}>
      {fits.map((f, idx) => (
        <SingleFitAudit key={`${f.name}-${idx}`} f={f} />
      ))}
    </div>
  );
}

function SingleFitAudit({ f }: { f: Fitted }) {
  const verdict = resolveVerdict(f);
  const dims = f.dims ?? [];
  const hasScore = typeof f.scorePct === "number" && Number.isFinite(f.scorePct);
  const hasBoxDims = !!(f.targetMm || f.innerMm || f.outerMm);
  const hasScreenLip = (f.screenRaisedMm !== null && f.screenRaisedMm !== undefined) || f.rim > 0;
  const hasCameraGuard = f.cameraLipMm !== null && f.cameraLipMm !== undefined;
  const hasGuards = hasScreenLip || hasCameraGuard;
  const hasDims = dims.length > 0;
  const isLegacyOnly = !hasScore && !hasBoxDims && !hasDims && !verdict;

  const okCount = dims.filter((d) => d.status === "ok").length;
  const warnCount = dims.filter((d) => d.status === "warn").length;
  const failCount = dims.filter((d) => d.status === "fail").length;

  return (
    <section
      aria-label={`${f.name} — Sizing Audit`}
      className="overflow-hidden rounded-2xl border bg-card"
    >
      <header className="flex items-center gap-2 border-b px-3.5 py-2.5">
        <RulerIcon className="size-4 shrink-0 text-muted-foreground" />
        <h3 className="min-w-0 flex-1 truncate text-[13.5px] font-semibold">
          {f.name} — Sizing Audit
        </h3>
        {!hasScore && verdict && <VerdictBadge verdict={verdict} />}
        {isLegacyOnly && (
          <span className="shrink-0 rounded-full bg-accent px-2 py-0.5 text-[11px] font-medium text-muted-foreground">
            Measured
          </span>
        )}
      </header>

      <div className="grid gap-3.5 p-3.5">
        {(hasScore || (verdict && (hasDims || hasBoxDims))) && (
          <HeroSummary
            name={f.name}
            score={hasScore ? f.scorePct! : null}
            verdict={verdict ?? "pass"}
            total={dims.length}
            okCount={okCount}
            warnCount={warnCount}
            failCount={failCount}
          />
        )}

        {hasBoxDims && <DimSummary f={f} />}

        {hasGuards && <GuardPills f={f} hasScreenLip={hasScreenLip} hasCameraGuard={hasCameraGuard} />}

        {hasDims && (
          <DimTable
            dims={dims}
            warnCount={warnCount}
            failCount={failCount}
          />
        )}

        {!hasBoxDims && !hasDims && <LegacyClearances f={f} />}
      </div>
    </section>
  );
}

function VerdictBadge({ verdict }: { verdict: FitVerdict }) {
  const { label, pill, Icon } = VERDICT_META[verdict];
  return (
    <span className={cn("inline-flex shrink-0 items-center gap-1 rounded-full px-2 py-0.5 text-[12px] font-semibold", pill)}>
      <Icon className="size-3.5 shrink-0" />
      {label}
    </span>
  );
}

function ScoreRing({ score, verdict, name }: { score: number; verdict: FitVerdict; name: string }) {
  const clamped = Math.min(100, Math.max(0, score));
  const display = Math.round(clamped);
  const R = 22;
  const C = 2 * Math.PI * R;
  const share = clamped / 100;
  const { ring } = VERDICT_META[verdict];
  return (
    <div
      role="meter"
      aria-label={`${name} sizing score`}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={display}
      aria-valuetext={`${display}%`}
      className="relative size-14 shrink-0"
    >
      <svg viewBox="0 0 56 56" className="size-full -rotate-90" aria-hidden>
        <circle cx="28" cy="28" r={R} fill="none" strokeWidth="4.5" className="stroke-accent" />
        {share > 0 && (
          <circle
            cx="28"
            cy="28"
            r={R}
            fill="none"
            strokeWidth="4.5"
            strokeLinecap="round"
            strokeDasharray={`${share * C} ${C}`}
            className={cn("transition-[stroke-dasharray] duration-700", ring)}
          />
        )}
      </svg>
      <div className="absolute inset-0 grid place-items-center">
        <span className="text-[15px] leading-none font-semibold tabular-nums">
          {display}
          <span className="text-[10px] font-medium text-muted-foreground">%</span>
        </span>
      </div>
    </div>
  );
}

function HeroSummary({
  name,
  score,
  verdict,
  total,
  okCount,
  warnCount,
  failCount,
}: {
  name: string;
  score: number | null;
  verdict: FitVerdict;
  total: number;
  okCount: number;
  warnCount: number;
  failCount: number;
}) {
  const summaryLine =
    total > 0
      ? failCount > 0
        ? `${failCount} out of spec${warnCount > 0 ? ` · ${warnCount} to check` : ""} · ${okCount}/${total} OK`
        : warnCount > 0
          ? `${warnCount} ${warnCount === 1 ? "dimension" : "dimensions"} to check · ${okCount}/${total} OK`
          : `All ${total} ${total === 1 ? "dimension" : "dimensions"} within spec`
      : verdict === "pass"
        ? "Clearances and geometry within spec"
        : verdict === "warn"
          ? "Close tolerances — review before printing"
          : "One or more dimensions out of tolerance";

  return (
    <div className="flex items-center gap-3">
      {score !== null && <ScoreRing score={score} verdict={verdict} name={name} />}
      <div className="min-w-0 flex-1">
        {score !== null && (
          <div className="mb-1 flex flex-wrap items-center gap-1.5">
            <VerdictBadge verdict={verdict} />
            <span className="rounded-full border px-2 py-0.5 text-[11px] font-medium text-muted-foreground tabular-nums">
              {Math.round(Math.min(100, Math.max(0, score)))} / 100
            </span>
          </div>
        )}
        <p className="text-[12px] text-muted-foreground tabular-nums">{summaryLine}</p>
      </div>
    </div>
  );
}

function DimSummary({ f }: { f: Fitted }) {
  const cols: { label: string; vec?: [number, number, number] | null }[] = [
    { label: "Device Spec", vec: f.targetMm },
    { label: f.case ? "Case Cavity" : "Part Cavity", vec: f.innerMm },
    { label: f.case ? "Case Outer" : "Part Outer", vec: f.outerMm },
  ];
  return (
    <dl className="grid grid-cols-3 gap-px overflow-hidden rounded-xl border bg-border">
      {cols.map(({ label, vec }) => {
        const full = vec ? `${fmtMm(vec[0])} × ${fmtMm(vec[1])} × ${fmtMm(vec[2])} mm` : "Not measured";
        return (
          <div
            key={label}
            title={`${label}: ${full}`}
            aria-label={`${label}: ${full}`}
            className="min-w-0 bg-card px-2 py-2"
          >
            <dt className="truncate text-[10.5px] font-medium text-muted-foreground">{label}</dt>
            {vec ? (
              <dd className="mt-1.5 grid gap-0.5 tabular-nums">
                {(
                  [
                    ["W", vec[0]],
                    ["H", vec[1]],
                    ["D", vec[2]],
                  ] as const
                ).map(([axis, val]) => (
                  <div key={axis} className="flex items-baseline justify-between gap-1 text-[11.5px] leading-tight">
                    <span className="text-[10px] font-medium text-muted-foreground">{axis}</span>
                    <span className="font-semibold text-foreground">
                      {fmtMm(val)}
                      <span className="ml-0.5 text-[9.5px] font-normal text-muted-foreground/75">mm</span>
                    </span>
                  </div>
                ))}
              </dd>
            ) : (
              <dd className="mt-2 text-[13px] font-medium text-muted-foreground tabular-nums">–</dd>
            )}
          </div>
        );
      })}
    </dl>
  );
}

function GuardPills({
  f,
  hasScreenLip,
  hasCameraGuard,
}: {
  f: Fitted;
  hasScreenLip: boolean;
  hasCameraGuard: boolean;
}) {
  const raised = f.screenRaisedMm;
  const rim = f.rim;
  const cam = f.cameraLipMm;

  return (
    <div className="flex flex-wrap gap-2">
      {hasScreenLip && (
        <div className="flex min-w-[130px] flex-1 items-center gap-2 rounded-xl border bg-accent/55 px-2.5 py-1.5">
          <SmartphoneIcon className="size-3.5 shrink-0 text-muted-foreground" />
          <div className="min-w-0">
            <span className="block text-[10.5px] leading-tight text-muted-foreground">Screen lip</span>
            <span className="block truncate text-[12.5px] font-semibold tabular-nums">
              {raised !== null && raised !== undefined ? (
                <>
                  {fmtMm(raised)} mm
                  {rim > 0 && (
                    <span className="ml-1 text-[11px] font-normal text-muted-foreground">
                      ({fmtMm(rim)} rim)
                    </span>
                  )}
                </>
              ) : (
                <>
                  {fmtMm(rim)} mm
                  <span className="ml-1 text-[11px] font-normal text-muted-foreground">rim</span>
                </>
              )}
            </span>
          </div>
        </div>
      )}

      {hasCameraGuard && (
        <div className="flex min-w-[130px] flex-1 items-center gap-2 rounded-xl border bg-accent/55 px-2.5 py-1.5">
          <ApertureIcon className="size-3.5 shrink-0 text-muted-foreground" />
          <div className="min-w-0">
            <span className="block text-[10.5px] leading-tight text-muted-foreground">Camera guard</span>
            <span className="block truncate text-[12.5px] font-semibold tabular-nums">
              {fmtMm(cam!)} mm
              <span className="ml-1 text-[11px] font-normal text-muted-foreground">lip</span>
            </span>
          </div>
        </div>
      )}
    </div>
  );
}

function DimTable({
  dims,
  warnCount,
  failCount,
}: {
  dims: DimItem[];
  warnCount: number;
  failCount: number;
}) {
  const [open, setOpen] = useState(true);

  return (
    <div className="border-t pt-3">
      <button
        type="button"
        aria-expanded={open}
        onClick={() => setOpen((o) => !o)}
        className="flex w-full items-center justify-between gap-2 text-left"
      >
        <span className="flex min-w-0 items-center gap-1.5">
          <span className="text-[12.5px] font-semibold">Dimension checks</span>
          <span className="rounded-full bg-accent px-1.5 py-0.5 text-[10.5px] font-medium text-muted-foreground tabular-nums">
            {dims.length}
          </span>
        </span>
        <span className="flex shrink-0 items-center gap-1.5 text-[11px] tabular-nums">
          {failCount > 0 && <span className="font-semibold text-bad">{failCount} fail</span>}
          {warnCount > 0 && <span className="font-semibold text-warn">{warnCount} warn</span>}
          <ChevronDownIcon
            className={cn(
              "size-3.5 text-muted-foreground transition-transform duration-200",
              open && "rotate-180",
            )}
          />
        </span>
      </button>

      <div className={cn("grid transition-[grid-template-rows] duration-300 ease-drawer", open ? "grid-rows-[1fr]" : "grid-rows-[0fr]")}>
        <div className="min-h-0 overflow-hidden" inert={!open}>
          <div className="mt-2 overflow-hidden rounded-xl border">
            <div className="flex items-center justify-between gap-2 border-b bg-accent/55 px-2.5 py-1.5 text-[10px] font-medium tracking-[0.04em] text-muted-foreground uppercase">
              <span>Feature</span>
              <span className="flex items-center gap-2">
                <span className="min-w-[56px] text-right">Measured</span>
                <span className="w-[78px] text-right">Target</span>
              </span>
            </div>
            <ul className="divide-y">
              {dims.map((item, i) => (
                <DimRow key={`${item.label}-${i}`} item={item} />
              ))}
            </ul>
          </div>
        </div>
      </div>
    </div>
  );
}

function DimRow({ item }: { item: DimItem }) {
  const tone = DOT_TONE[item.status] ?? DOT_TONE.ok;
  const measured = fmtDimMeasured(item);
  const showDetail =
    (item.status === "warn" || item.status === "fail" || measured === "–") &&
    item.detail.trim().length > 0;

  return (
    <li
      title={item.detail || undefined}
      className={cn("px-2.5 py-1.5", tone.row)}
    >
      <div className="flex items-baseline justify-between gap-2">
        <span className="flex min-w-0 items-center gap-2">
          <span
            aria-label={tone.label}
            title={tone.label}
            className={cn("size-2 shrink-0 rounded-full", tone.dot)}
          />
          <span className="truncate text-[12px] font-medium text-foreground">
            {item.label}
          </span>
        </span>
        <span className="flex shrink-0 items-baseline gap-2 tabular-nums">
          <span className={cn("min-w-[56px] text-right text-[12px] font-semibold", tone.text)}>
            {measured === "–" && item.status === "ok" ? "OK" : measured}
          </span>
          <span
            title={item.target}
            className="w-[78px] truncate text-right text-[11px] text-muted-foreground"
          >
            {item.target || "–"}
          </span>
        </span>
      </div>
      {showDetail && (
        <p
          className={cn(
            "mt-0.5 pl-4 text-[11.5px] leading-snug break-words",
            item.status === "fail"
              ? "text-bad"
              : item.status === "warn"
                ? "text-warn"
                : "text-muted-foreground",
          )}
        >
          {item.detail}
        </p>
      )}
    </li>
  );
}

function LegacyClearances({ f }: { f: Fitted }) {
  const rows: [string, number | null | undefined][] = [
    ["Sides", f.sides],
    ["Top & bottom", f.ends],
    ["Corners", f.corners],
    ["Back & screen depth", f.thick],
  ];
  return (
    <div className="grid gap-2">
      <dl className="divide-y overflow-hidden rounded-xl border text-[12.5px]">
        {rows.map(([label, val]) => (
          <div key={label} className="flex items-baseline justify-between gap-3 px-2.5 py-1.5">
            <dt className="text-muted-foreground">{label}</dt>
            <dd className="font-semibold tabular-nums">
              {val === null || val === undefined ? (
                <span className="font-normal text-muted-foreground">open</span>
              ) : (
                fmtSignedMm(val)
              )}
            </dd>
          </div>
        ))}
      </dl>
      <p className="text-[11.5px] text-muted-foreground">
        Legacy per-side clearance summary. Rebuild this version for a full per-feature dimensional audit.
      </p>
    </div>
  );
}
