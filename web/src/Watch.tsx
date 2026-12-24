import { PauseIcon, PlayIcon, XIcon } from "lucide-react";
import { lazy, Suspense, useEffect, useReducer, useRef, useState, type CSSProperties, type RefObject } from "react";
import type { Live } from "./lib/types";
import { cn, countdown, duration, num } from "./lib/utils";
import type { Moment } from "./studio-scene";
import { Button, IconButton } from "./ui/kit";
import type { Play } from "./Viewer";

export const Viewer = lazy(() => import("./Viewer"));

/** Starts from what the slicer planned and trusts the printer's own pace more the further it gets. */
export function secondsLeft(minutes: number, l?: Live): number | null {
  const p = l?.progress ?? 0;
  const planned = minutes * 60 * (1 - p);
  if (!l?.elapsed || p < 0.03) return minutes ? planned : null;
  const seen = (l.elapsed * (1 - p)) / p;
  return minutes ? planned * (1 - p) + seen * p : seen;
}

/** Ticks every second and only jumps when the printer disagrees by more than a moment. */
export function Countdown({ minutes, live, big }: { minutes: number; live?: Live; big?: boolean }) {
  const [, tick] = useReducer((x: number) => x + 1, 0);
  const end = useRef(0);
  useEffect(() => {
    const t = setInterval(tick, 1000);
    return () => clearInterval(t);
  }, []);
  const left = secondsLeft(minutes, live);
  if (left === null) return <>{big ? "–:––" : "Working out the time"}</>;
  const now = Date.now(), want = now + left * 1000;
  if (live?.state === "paused" || Math.abs(end.current - want) > 20000) end.current = want;
  const text = countdown((end.current - now) / 1000);
  if (!big) return <>{text}</>;
  // Every digit gets the same room, so the numbers don't dance while they count.
  return <span role="timer" aria-label={`${text} left`}>{[...text].map((c, i) => <span key={i} aria-hidden className={cn("inline-block text-center", c !== ":" && "w-[.56em]")}>{c}</span>)}</span>;
}

export type Tick = RefObject<Play | null>;

/** Plays the sliced print from the first line to the last. */
export function Player({ minutes, moment, onMoment, tick }: { minutes: number; moment: Extract<Moment, { live: false }> | null; onMoment: (m: Extract<Moment, { live: false }> | null) => void; tick: Tick }) {
  const [now, setNow] = useState<[number, number, number]>([0, 0, 0]);
  const at = useRef(0);
  useEffect(() => {
    tick.current = (f, layer, layers) => {
      at.current = f;
      setNow([f, layer, layers]);
      if (f >= 1) onMoment({ live: false, at: 1, playing: false });
    };
    return () => void (tick.current = null);
  }, [onMoment]);
  if (!moment)
    return <Button className="pointer-events-auto rounded-full shadow-sm" onClick={() => { setNow([0, 0, 0]); onMoment({ live: false, at: 0, playing: true }); }}><PlayIcon />Watch it print</Button>;
  const f = moment.playing ? now[0] : moment.at;
  return (
    <div className="pointer-events-auto flex w-full max-w-(--chat-content-max-width) items-center gap-2 rounded-2xl border bg-card py-1.5 pr-1.5 pl-2 shadow-sm">
      <IconButton label={moment.playing ? "Pause" : "Play"} onClick={() => onMoment({ live: false, at: moment.playing ? at.current : moment.at >= 1 ? 0 : moment.at, playing: !moment.playing })}>{moment.playing ? <PauseIcon /> : <PlayIcon />}</IconButton>
      <input type="range" aria-label="Point in the print" className="min-w-0 flex-1" style={{ "--fill": `${f * 100}%` } as CSSProperties} min={0} max={1} step={0.001} value={f} onChange={(e) => onMoment({ live: false, at: +e.target.value, playing: false })} />
      <span className="w-36 shrink-0 text-right text-[13px] text-muted-foreground max-sm:w-auto">{duration(minutes * f)}<span className="max-sm:hidden">{now[2] > 0 && `, layer ${num(now[1])} of ${num(now[2])}`}</span></span>
      <IconButton label="Show the whole model" onClick={() => onMoment(null)}><XIcon /></IconButton>
    </div>
  );
}

/** The print as it grows on the printer right now. */
export function LiveView({ url, print, colour, tools, plate, live, className }: { url: string | null; print: string | null; colour: string; tools?: string[] | null; plate: [number, number]; live?: Live; className?: string }) {
  const running = live?.state === "printing" || live?.state === "paused";
  return (
    <div className={cn("relative bg-bench", className)}>
      <Suspense>
        <Viewer url={url} colour={colour} plate={plate} built={running ? Math.max(0.01, live.progress) : 0} print={print} tools={tools} moment={running && print ? { live: true, progress: live.progress, layer: live.layer } : null} />
      </Suspense>
    </div>
  );
}
