import { CameraIcon, CheckIcon, GripVerticalIcon, PauseIcon, PlayIcon, RotateCwIcon, Trash2Icon, XIcon } from "lucide-react";
import { Reorder, useDragControls } from "motion/react";
import { useEffect, useState, type CSSProperties, type KeyboardEvent, type ReactNode } from "react";
import { Camera, plateIsEmpty, sees } from "./Camera";
import { api, attempt, go, inkOf, modelUrl, pathUrl, printerPathUrl, use } from "./lib/store";
import type { Job, Live, Printer } from "./lib/types";
import { ago, clock, cn, duration, num, plateOf } from "./lib/utils";
import { Thumb } from "./Studio";
import { Bar, Button, IconButton, Modal } from "./ui/kit";
import { Page } from "./ui/Page";
import { Countdown, LiveView, secondsLeft } from "./Watch";

const act = (p: Printer, what: string) => attempt(() => api(`/printers/${p.id}/${what}`, "POST"));

export function Queue() {
  const printers = use((s) => s.printers);
  const queue = use((s) => s.queue);
  const past = queue.filter((j) => ["done", "failed", "cancelled"].includes(j.state)).reverse();
  const waiting = queue.filter((j) => j.state === "waiting");
  const grams = waiting.reduce((a, j) => a + j.grams, 0);
  const totals = use((s) => s.totals);
  const s = use((s) => s.settings);

  return (
    <Page title="Queue" note={waiting.length ? `${waiting.length} waiting, ${duration(waiting.reduce((a, j) => a + j.minutes, 0))} and ${num(grams)} g of plastic` : undefined}>
      {!printers.length && (
        <Empty text="Add a printer and everything you send to it lines up here." button="Add a printer" onClick={() => go({ name: "printers" })} />
      )}
      <div className="grid gap-8">
        {printers.map((p) => <Lane key={p.id} p={p} />)}
      </div>
      {totals.prints > 0 && (
        <dl className="mt-10 grid grid-cols-[repeat(auto-fit,minmax(130px,1fr))] gap-4 border-y py-4">
          {[["Printed so far", `${num(totals.prints)} ${totals.prints === 1 ? "print" : "prints"}`], ["Print time", duration(totals.minutes)], ["Plastic", totals.grams >= 1000 ? `${num(totals.grams / 1000, 2)} kg` : `${num(totals.grams)} g`], ["Cost", `${s?.currency ?? "$"}${num((totals.grams / 1000) * (s?.pricePerKg ?? 0), 2)}`]].map(([k, v]) => <div key={k}><dt className="text-[13px] text-muted-foreground">{k}</dt><dd className="text-lg font-semibold">{v}</dd></div>)}
        </dl>
      )}
      {past.length > 0 && (
        <section className="mt-8">
          <div className="mb-2 flex items-center justify-between">
            <h2 className="text-base font-semibold">Finished</h2>
            <Button small look="ghost" onClick={() => attempt(() => Promise.all(past.map((j) => api(`/queue/${j.id}`, "DELETE"))))}>Clear list</Button>
          </div>
          <ul className="divide-y">{past.slice(0, 60).map((j) => <Past key={j.id} j={j} />)}</ul>
        </section>
      )}
    </Page>
  );
}

export function Empty({ text, button, onClick }: { text: string; button: string; onClick: () => void }) {
  return (
    <div className="grid justify-items-start gap-4 rounded-2xl border border-dashed px-6 py-10">
      <p className="max-w-md text-[15px]">{text}</p>
      <Button look="solid" onClick={onClick}>{button}</Button>
    </div>
  );
}

function Lane({ p }: { p: Printer }) {
  const live = use((s) => s.live[p.id]);
  const queue = use((s) => s.queue);
  const mine = queue.filter((j) => j.printer === p.id);
  const now = mine.find((j) => j.state === "printing" || j.state === "sending");
  const waiting = mine.filter((j) => j.state === "waiting");
  const running = live?.state === "printing" || live?.state === "paused";
  // Someone started this one on the printer itself or in another app.
  const other = running && !now;

  // While dragging, the list shows the new order before the engine confirms it.
  const [order, setOrder] = useState(waiting);
  const key = waiting.map((j) => j.id).join();
  useEffect(() => setOrder(waiting), [key]);
  const drop = (id: string) => {
    if (order.map((j) => j.id).join() === key) return;
    const next = order[order.findIndex((j) => j.id === id) + 1];
    void attempt(() => api(`/queue/${id}`, "PATCH", { before: next?.id ?? null }));
  };

  let minutes = now ? (secondsLeft(now.minutes, now.state === "printing" ? live : undefined) ?? 0) / 60 : 0;
  return (
    <section>
      <h2 className="mb-3 flex items-baseline gap-2.5 text-base font-semibold">
        {p.name}
        <span className="text-[13px] font-normal text-muted-foreground">{describe(live)}</span>
      </h2>
      <div className="overflow-hidden rounded-2xl border bg-card">
        {now && <Now j={now} p={p} live={live} />}
        {other && <Other p={p} live={live} />}
        {!running && !now && <PlateCheck p={p} live={live} next={waiting[0]} />}
        {order.length > 0 && (
          <Reorder.Group axis="y" values={order} onReorder={setOrder} className="divide-y border-t">
            {order.map((j, i) => {
              minutes += j.minutes;
              return <Waiting key={j.id} j={j} ends={other || live?.state === "offline" ? null : new Date(Date.now() + minutes * 6e4)} onDrop={() => drop(j.id)} onKey={(e) => {
                // The same by keyboard: one place up or down.
                const to = i + (e.key === "ArrowUp" ? -1 : e.key === "ArrowDown" ? 1 : 0);
                if (to === i || !order[to]) return;
                e.preventDefault();
                void attempt(() => api(`/queue/${j.id}`, "PATCH", { before: (to < i ? order[to] : order[to + 1])?.id ?? null }));
              }} />;
            })}
          </Reorder.Group>
        )}
      </div>
    </section>
  );
}

export function describe(l?: Live): string {
  if (!l) return "Connecting";
  return { offline: "Offline", idle: "Ready", printing: "Printing", paused: "Paused", done: "Finished a print", cancelled: "Print was stopped", error: "Needs attention" }[l.state] ?? l.state;
}

function useJob(j: Job) {
  const design = use((s) => s.designs[j.design]);
  const version = design?.versions.find((v) => v.n === j.version);
  return { design, version, open: () => design && go({ name: "studio", design: design.id, version: j.version }), tint: { "--filament": (version && inkOf(version, j.plate)) ?? version?.options.colour } as CSSProperties };
}
function Pic({ j, className }: { j: Job; className?: string }) {
  const { design, version, open } = useJob(j);
  return (
    <button type="button" onClick={open} aria-label={`Open ${j.title}`} className={cn("shrink-0 overflow-hidden rounded-xl", className)}>
      {design && version ? <Thumb design={design} version={version} className="size-full" /> : <span className="block size-full bg-bench" />}
    </button>
  );
}

/** Shared by prints from Plinth and prints someone started elsewhere: the thing itself, growing, and the time left. */
function Running({ title, note, minutes, part, live, children }: { title: ReactNode; note: string; minutes: number; part: number; live?: Live; children?: ReactNode }) {
  const sending = live?.state !== "printing" && live?.state !== "paused";
  return (
    <div className="p-5 max-sm:p-4">
      <div className="flex items-end justify-between gap-4">
        <div className="min-w-0">
          <p className="truncate text-lg font-semibold">{title}</p>
          <p className="text-muted-foreground">{note}</p>
        </div>
        <span className="shrink-0 text-5xl leading-none font-semibold [font-stretch:85%] max-sm:text-4xl">{sending ? `${Math.floor(part * 100)}%` : <Countdown big minutes={minutes} live={live} />}</span>
      </div>
      <Bar value={part} className="mt-4 h-2" />
      <div className="mt-3.5 flex flex-wrap items-center gap-2">
        {children}
        <span className="ml-auto text-[13px] text-muted-foreground">{!sending && `${Math.floor(part * 100)}%`}{!sending && live?.layer != null && live.layers != null && `, layer ${num(live.layer)} of ${num(live.layers)}`}</span>
      </div>
    </div>
  );
}
const doneAt = (minutes: number, live?: Live) => {
  const s = secondsLeft(minutes, live);
  return s === null ? "" : `Done at ${clock(new Date(Date.now() + s * 1000))}`;
};

function Now({ j, p, live }: { j: Job; p: Printer; live?: Live }) {
  const sent = use((s) => s.sending[j.id] ?? 0);
  const { design, version, tint, open } = useJob(j);
  const ink = version ? inkOf(version, j.plate) : null;
  const [stop, setStop] = useState(false);
  const [eye, setEye] = useState(false);
  const paused = live?.state === "paused";
  const sending = j.state === "sending";
  return (
    <div style={tint}>
      {design && version && <LiveView className="h-[min(46dvh,420px)] border-b max-sm:h-72" url={modelUrl(design, version, j.plate)} print={version.slice ? pathUrl(design, version, j.plate) : null} colour={ink ?? version.options.colour} tools={ink === null && version.paint.length ? [version.options.colour, ...version.paint] : null} plate={plateOf(p.machine)} live={sending ? undefined : live} />}
      <Running title={<button type="button" onClick={open} className="hover:underline">{j.title}</button>} note={(sending ? "Sending the file to the printer" : paused ? "Paused" : doneAt(j.minutes, live)) + (j.parts.length > 1 ? `. On this plate: ${j.parts.join(", ")}` : "")} minutes={j.minutes} part={sending ? sent : (live?.progress ?? 0)} live={sending ? undefined : live}>
        {!sending && <Button small onClick={() => act(p, paused ? "resume" : "pause")}>{paused ? <PlayIcon /> : <PauseIcon />}{paused ? "Carry on" : "Pause"}</Button>}
        {sees(p) && <Button small aria-pressed={eye} onClick={() => setEye(!eye)}><CameraIcon />{eye ? "Hide camera" : "Camera"}</Button>}
        <Button small look="danger" onClick={() => setStop(true)}><XIcon />Stop</Button>
      </Running>
      {eye && <div className="px-5 pb-5 max-sm:px-4 max-sm:pb-4"><Camera p={p} /></div>}
      <Modal open={stop} onClose={() => setStop(false)} title={`Stop printing ${j.title}?`}>
        <p className="mb-5 text-muted-foreground">A stopped print can't be continued. The half-finished part stays on the plate.</p>
        <div className="flex justify-end gap-2">
          <Button onClick={() => setStop(false)}>Keep printing</Button>
          <Button look="danger" onClick={() => { setStop(false); void attempt(() => api(`/queue/${j.id}/cancel`, "POST"), "Stopped"); }}>Stop print</Button>
        </div>
      </Modal>
    </div>
  );
}

function Other({ p, live }: { p: Printer; live: Live }) {
  const colours = live.filaments.map((f) => f.colour);
  return (
    <div style={{ "--filament": colours[p.tool] ?? "var(--muted-foreground)" } as CSSProperties}>
      <LiveView className="h-[min(46dvh,420px)] border-b max-sm:h-72" url={null} print={printerPathUrl(p.id, live.file)} colour={colours[p.tool] ?? "#8b959c"} tools={colours.length > 1 ? colours : null} plate={plateOf(p.machine)} live={live} />
      <Running title={live.file.replace(/\.gcode$/i, "") || "Another print"} note={live.state === "paused" ? "Paused" : `${doneAt(0, live) || "Started outside Plinth"}. Your queue waits for it.`} minutes={0} part={live.progress} live={live} />
    </div>
  );
}

export function PlateCheck({ p, live, next }: { p: Printer; live?: Live; next?: Job }) {
  if (!live || live.state === "offline" || live.state === "error")
    return <p className="p-5 text-muted-foreground">{live ? `${live.message || "The printer does not answer"}. Plinth keeps trying.` : "Connecting to the printer"}</p>;
  const asks = !!next && !p.plateClear;
  return (
    <div className="flex flex-wrap items-center gap-x-6 gap-y-3 p-5 max-sm:p-4">
      {asks && sees(p) && <Camera p={p} className="w-64 max-sm:w-full" />}
      <div className="flex min-w-0 flex-1 basis-56 flex-wrap items-center justify-between gap-x-6 gap-y-3">
      <div className="min-w-0">
        <p className="font-medium">{p.plateClear ? (next ? "Starting the next print" : "Nothing is printing") : next ? `Is the plate empty? Then ${next.title} can start.` : "Nothing is printing"}</p>
        <p className="text-[13px] text-muted-foreground">{asks && !sees(p) ? "Have a look at the printer. Plinth can only show its camera on your own network." : "Plinth never starts a print until you confirm that the plate is empty."}</p>
      </div>
      {!next ? null : p.plateClear ? <Button small look="ghost" onClick={() => plateIsEmpty(p, false)}>Wait instead</Button> : <Button look="solid" onClick={() => plateIsEmpty(p)}><CheckIcon />The plate is empty</Button>}
      </div>
    </div>
  );
}

function Waiting({ j, ends, onDrop, onKey }: { j: Job; ends: Date | null; onDrop: () => void; onKey: (e: KeyboardEvent) => void }) {
  const drag = useDragControls();
  return (
    <Reorder.Item value={j} dragListener={false} dragControls={drag} onDragEnd={onDrop} whileDrag={{ scale: 1.01, boxShadow: "0 14px 34px -14px rgb(0 0 0 / .45)", zIndex: 2 }} className="relative flex items-center gap-3 bg-card py-2.5 pr-3 pl-1.5">
      <button type="button" aria-label={`Move ${j.title}`} title="Drag, or press the up and down keys, to change the order" onKeyDown={onKey} onPointerDown={(e) => drag.start(e)} className="grid h-11 w-8 shrink-0 cursor-grab touch-none place-items-center text-muted-foreground active:cursor-grabbing"><GripVerticalIcon className="size-4" /></button>
      <Pic j={j} className="size-11 rounded-lg" />
      <div className="min-w-0 flex-1">
        <p className="truncate font-medium">{j.title}</p>
        <p className="truncate text-[13px] text-muted-foreground">{duration(j.minutes)}, {num(j.grams, 1)} g{j.parts.length > 1 && `. ${j.parts.join(", ")}`}</p>
      </div>
      {ends && <span className="shrink-0 text-[13px] text-muted-foreground max-sm:hidden">done by {clock(ends)}</span>}
      <IconButton label={`Take ${j.title} out of the queue`} onClick={() => attempt(() => api(`/queue/${j.id}`, "DELETE"))}><Trash2Icon /></IconButton>
    </Reorder.Item>
  );
}

function Past({ j }: { j: Job }) {
  const { design } = useJob(j);
  const took = j.startedAt && j.endedAt ? (new Date(j.endedAt).getTime() - new Date(j.startedAt).getTime()) / 6e4 : null;
  return (
    <li className="flex items-center gap-3 py-2.5">
      <Pic j={j} className="size-10 rounded-lg" />
      <div className="min-w-0 flex-1">
        <p className="truncate font-medium">{j.title}</p>
        <p className={cn("truncate text-[13px] text-muted-foreground", j.state === "failed" && "text-bad")}>
          {j.state === "done" ? `Printed${took !== null && took >= 1 ? ` in ${duration(took)}` : ""}` : j.state === "cancelled" ? `Stopped${j.error ? `. ${j.error}` : ""}` : (j.error ?? "Failed")}
          {j.endedAt && j.state !== "failed" && !j.error && `, ${ago(j.endedAt)}`}
        </p>
      </div>
      {design && <IconButton label={`Print ${j.title} again`} onClick={() => attempt(() => api(`/queue/${j.id}/again`, "POST"), "Added to the queue")}><RotateCwIcon /></IconButton>}
      <IconButton label="Remove from this list" onClick={() => attempt(() => api(`/queue/${j.id}`, "DELETE"))}><XIcon /></IconButton>
    </li>
  );
}
