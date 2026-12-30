import { AskPlate } from "./Camera";
import { BoxesIcon, CompassIcon, LayersIcon, PlusIcon, PrinterIcon, ScanLineIcon, SlidersHorizontalIcon, type LucideIcon } from "lucide-react";
import { AnimatePresence, motion } from "motion/react";
import { Fragment, useEffect, useRef, useState, type CSSProperties } from "react";
import { attempt, busy, focusComposer, go, newest, pair, pictured, takeFiles, parts, use, wants, type View } from "./lib/store";
import { openScanner } from "./lib/links";
import { cn } from "./lib/utils";
import { Find } from "./Find";
import { Library } from "./Library";
import { Printers } from "./Printers";
import { describe, Queue } from "./Queue";
import { ScanActivity } from "./ScanActivity";
import { ScanModal } from "./ScanShareModal";
import { Settings } from "./Settings";
import { Beads, Studio, Thumb } from "./Studio";
import { NewVersion } from "./Update";
import { Countdown } from "./Watch";
import { Bar, Button, Input } from "./ui/kit";

const PLACES: [View["name"], string, LucideIcon][] = [["studio", "New design", PlusIcon], ["find", "Find models", CompassIcon], ["queue", "Queue", LayersIcon], ["library", "Library", BoxesIcon], ["printers", "Printers", PrinterIcon], ["settings", "Settings", SlidersHorizontalIcon]];

export function App() {
  const link = use((s) => s.link);
  const view = use((s) => s.view);
  const known = use((s) => s.settings !== null);

  useEffect(() => {
    const f = (e: KeyboardEvent) => {
      // Not under an open question: the page behind it would change unseen.
      if (!(e.ctrlKey || e.metaKey) || document.querySelector("[role=dialog]")) return;
      if (e.key === "k" || e.key === "n") { e.preventDefault(); go({ name: "studio" }); focusComposer(); }
      const i = "123456".indexOf(e.key);
      if (i >= 0 && !e.shiftKey && !e.altKey) { e.preventDefault(); go({ name: PLACES[i][0] } as View); }
    };
    addEventListener("keydown", f);
    return () => removeEventListener("keydown", f);
  }, []);

  if (link === "unpaired" || (link !== "open" && !known)) return <Connect />;
  return (
    <div className="flex h-dvh pt-[env(safe-area-inset-top)] pr-[env(safe-area-inset-right)] pl-[env(safe-area-inset-left)] max-md:flex-col md:pb-[env(safe-area-inset-bottom)]">
      <Side view={view} />
      <main className="relative min-h-0 min-w-0 flex-1">
        {view.name === "studio" && <Studio id={view.design} n={view.version} />}
        {view.name === "find" && <Find tab={view.tab} />}
        {view.name === "queue" && <Queue />}
        {view.name === "library" && <Library />}
        {view.name === "printers" && <Printers />}
        {view.name === "settings" && <Settings />}
        {link !== "open" && <p role="status" className="absolute inset-x-0 top-0 z-30 bg-warn py-1.5 text-center text-[13px] font-medium text-background">Connection lost. Trying again.</p>}
      </main>
      <ScanActivity floating />
      <Tabs view={view} />
      <Drop />
      <Upload />
      <ScanModal />
      <AskPlate />
      <Toasts />
    </div>
  );
}

/** An open design belongs to the library, not to "New design". */
const here = (v: View, name: View["name"]) => v.name === name && !(v.name === "studio" && v.design);

function useWaiting() {
  return use((s) => s.queue.filter((j) => j.state === "waiting" || busy(j)).length);
}

function Side({ view }: { view: View }) {
  const designs = use((s) => s.designs);
  const waiting = useWaiting();
  const recent = Object.values(designs).sort((a, b) => b.updatedAt.localeCompare(a.updatedAt)).slice(0, 30);
  return (
    <nav aria-label="Main" className="flex w-60 shrink-0 flex-col border-r max-md:hidden">
      <div className="flex items-center gap-2.5 px-5 pt-5 pb-4">
        <img src="/icon.svg" alt="" className="size-6" />
        <span className="text-[17px] font-semibold [font-stretch:90%]">Plinth</span>
      </div>
      <div className="grid gap-0.5 px-2.5">
        {PLACES.map(([name, label, Icon]) => {
          const on = here(view, name);
          return (
            <button key={name} type="button" aria-current={on ? "page" : undefined} onClick={() => { go({ name } as View); if (name === "studio") focusComposer(); }} className={cn("flex h-9 items-center gap-2.5 rounded-[9px] px-2.5 text-left font-medium text-muted-foreground transition-colors duration-150 hover:bg-accent hover:text-foreground", on && "bg-accent text-foreground")}>
              <Icon className="size-4" />{label}
              {name === "queue" && waiting > 0 && <span className="ml-auto text-[13px] text-foreground">{waiting}</span>}
            </button>
          );
        })}
      </div>
      <div className="px-2.5 pt-2.5">
        <button type="button" onClick={openScanner} className="flex h-9 w-full items-center gap-2.5 rounded-[9px] border bg-card px-2.5 text-left font-medium transition-colors duration-150 hover:bg-[color-mix(in_srgb,var(--card),var(--foreground)_6%)]">
          <ScanLineIcon className="size-4" />Scan 3D<span className="ml-auto text-[11px] font-medium text-muted-foreground">1:1</span>
        </button>
      </div>
      <div className="scroll mt-5 min-h-0 flex-1 px-2.5 pb-3">
        {recent.length > 0 && <p className="px-2.5 pb-1.5 text-[13px] text-muted-foreground">Recent</p>}
        {recent.map((d) => {
          const v = newest(d);
          const on = view.name === "studio" && view.design === d.id;
          return (
            <button key={d.id} type="button" aria-current={on ? "page" : undefined} onClick={() => go({ name: "studio", design: d.id })} style={{ "--filament": v.options.colour } as CSSProperties} className={cn("flex h-10 w-full items-center gap-2.5 rounded-[9px] px-1.5 text-left transition-colors duration-150 hover:bg-accent", on && "bg-accent")}>
              <Thumb design={d} version={pictured(d)} className="size-7 rounded-md" />
              <span className="min-w-0 flex-1 truncate">{d.title}</span>
              {v.status === "working" && <Beads version={v} className="mr-1" />}
              {wants(v) && <span title={wants(v)!} className="mr-1.5 size-2 rounded-full bg-warn" />}
            </button>
          );
        })}
      </div>
      <ScanActivity />
      <NewVersion />
      <NowPrinting />
    </nav>
  );
}

function NowPrinting() {
  const { printers, live, queue, designs } = parts("printers", "live", "queue", "designs");
  return (
    <div className="shrink-0 divide-y border-t">
      {printers.map((p) => {
        const l = live[p.id];
        const j = queue.find((x) => x.printer === p.id && busy(x));
        const colour = j && designs[j.design]?.versions.find((v) => v.n === j.version)?.options.colour;
        const running = l?.state === "printing" || l?.state === "paused";
        const next = !p.plateClear && !running && l && !["offline", "error"].includes(l.state) && queue.some((x) => x.printer === p.id && x.state === "waiting");
        return (
          <button key={p.id} type="button" onClick={() => go({ name: "queue" })} style={{ "--filament": colour ?? "var(--muted-foreground)" } as CSSProperties} className="block w-full px-5 py-3 text-left transition-colors hover:bg-accent">
            <span className="flex justify-between gap-2 text-[13px]"><span className="truncate font-medium">{p.name}</span><span className={cn("shrink-0 text-muted-foreground", next && "text-warn")}>{running ? `${Math.floor(l.progress * 100)}%` : next ? "Plate empty?" : describe(l)}</span></span>
            {running && <><Bar value={l.progress} className="mt-2" />{j && <span className="mt-1.5 block truncate text-[13px] text-muted-foreground">{j.title}, <Countdown minutes={j.minutes} live={l} /> left</span>}</>}
          </button>
        );
      })}
    </div>
  );
}

function Tabs({ view }: { view: View }) {
  const waiting = useWaiting();
  return (
    <nav aria-label="Main" className="flex shrink-0 border-t bg-background pb-[env(safe-area-inset-bottom)] md:hidden">
      {PLACES.map(([name, label, Icon]) => (
        <Fragment key={name}>
          <button type="button" aria-current={here(view, name) ? "page" : undefined} onClick={() => go({ name } as View)} className={cn("relative grid h-14 min-w-0 flex-1 place-items-center content-center gap-0.5 text-[11px] font-medium text-muted-foreground", here(view, name) && "text-foreground")}>
            <span className="relative"><Icon className="size-5" />{name === "queue" && waiting > 0 && <span className="absolute -top-1 left-3.5 rounded-full bg-ink px-1.5 text-[11px] leading-4 text-ink-foreground">{waiting}</span>}</span>
            {name === "studio" ? "New" : name === "find" ? "Find" : label}
          </button>
          {/* Next to “New”: the other way to start a design. */}
          {name === "studio" && (
            <button type="button" onClick={openScanner} className="grid h-14 min-w-0 flex-1 place-items-center content-center gap-0.5 text-[11px] font-semibold whitespace-nowrap text-foreground">
              <span className="grid h-5 w-9 place-items-center rounded-full bg-ink text-ink-foreground"><ScanLineIcon className="size-3.5" /></span>
              Scan 3D
            </button>
          )}
        </Fragment>
      ))}
    </nav>
  );
}

/** A large model on its way from a phone to the computer. */
function Upload() {
  const part = use((s) => s.uploading);
  if (part === null) return null;
  return (
    <div role="status" className="fixed inset-x-0 top-[calc(env(safe-area-inset-top)+0.9rem)] z-[70] mx-auto w-64 rounded-xl border bg-card px-4 py-3 shadow-lg">
      <p className="mb-2 text-[13px]">{part < 1 ? "Sending the model" : "Reading the model"}</p>
      <Bar value={part} />
    </div>
  );
}

/** Drop anywhere in the window. */
function Drop() {
  const [over, setOver] = useState(false);
  const depth = useRef(0);
  useEffect(() => {
    const files = (e: DragEvent) => e.dataTransfer?.types.includes("Files");
    // The scan window takes its own files.
    const enter = (e: DragEvent) => { if (files(e) && !use.getState().scanOpen) { depth.current++; setOver(true); } };
    const leave = (e: DragEvent) => { if (files(e) && --depth.current <= 0) { depth.current = 0; setOver(false); } };
    const move = (e: DragEvent) => { if (files(e)) e.preventDefault(); };
    const drop = (e: DragEvent) => {
      if (!files(e)) return;
      e.preventDefault();
      depth.current = 0;
      setOver(false);
      if (!use.getState().scanOpen) void takeFiles([...e.dataTransfer!.files]);
    };
    addEventListener("dragenter", enter); addEventListener("dragleave", leave); addEventListener("dragover", move); addEventListener("drop", drop);
    return () => { removeEventListener("dragenter", enter); removeEventListener("dragleave", leave); removeEventListener("dragover", move); removeEventListener("drop", drop); };
  }, []);
  return (
    <AnimatePresence>
      {over && (
        <motion.div initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={{ duration: 0.15 }} className="pointer-events-none fixed inset-0 z-[80] grid place-items-center bg-background/85 p-6">
          <div className="grid size-full place-items-center rounded-3xl border-2 border-dashed border-ink/40 text-center">
            <div><p className="text-3xl font-semibold">Drop it on the plate</p><p className="mt-2 text-muted-foreground">STL, OBJ and 3MF models get checked and sliced. Pictures become references.</p></div>
          </div>
        </motion.div>
      )}
    </AnimatePresence>
  );
}

function Toasts() {
  const toasts = use((s) => s.toasts);
  return (
    <div aria-live="polite" className="pointer-events-none fixed inset-x-0 top-[calc(env(safe-area-inset-top)+0.9rem)] z-[90] flex flex-col items-center gap-2 px-4">
      <AnimatePresence>
        {toasts.map((t) => (
          <motion.button layout type="button" key={t.id} initial={{ opacity: 0, y: -14, scale: 0.96 }} animate={{ opacity: 1, y: 0, scale: 1 }} exit={{ opacity: 0, scale: 0.96 }} transition={{ type: "spring", stiffness: 500, damping: 38 }} onClick={() => use.setState((s) => ({ toasts: s.toasts.filter((x) => x.id !== t.id) }))} className={cn("pointer-events-auto max-w-lg rounded-xl px-4 py-2.5 text-left shadow-lg", t.bad ? "bg-bad text-background" : "bg-ink text-ink-foreground")}>
            {t.text}
          </motion.button>
        ))}
      </AnimatePresence>
    </div>
  );
}

function Connect() {
  const link = use((s) => s.link);
  const [text, setText] = useState("");
  const waiting = link !== "unpaired";
  return (
    <div className="grid h-dvh place-items-center bg-bench p-6">
      <div className="w-full max-w-sm">
        <img src="/icon.svg" alt="" className="mb-5 size-12" />
        <h1 className="text-2xl font-semibold">{waiting ? "Connecting to Plinth" : "Connect to your computer"}</h1>
        <p className="mt-2 mb-5 text-muted-foreground">{waiting ? "If this takes long, check that Plinth is open on your computer and both are on the same network." : "Open Plinth on your computer, go to Settings, turn on “Let other devices connect” and scan the code. Or paste the link here."}</p>
        <form className="grid gap-2.5" onSubmit={(e) => { e.preventDefault(); void attempt(async () => pair(text)); }}>
          <Input aria-label="Pairing link" placeholder="http://192.168.1.20:7337/#pair=…" value={text} onChange={(e) => setText(e.target.value)} autoCapitalize="off" autoCorrect="off" />
          <Button type="submit" look={waiting ? "soft" : "solid"} className="h-11" disabled={!text.trim()}>Connect</Button>
        </form>
      </div>
      <Toasts />
    </div>
  );
}
