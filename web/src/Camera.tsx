import { CheckIcon } from "lucide-react";
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { api, attempt, cameraUrl, use } from "./lib/store";
import type { Printer } from "./lib/types";
import { cn } from "./lib/utils";
import { Button, Modal } from "./ui/kit";

/** Only a printer on this network shows its camera to other apps. */
export const sees = (p: Printer) => p.link.via === "lan" || p.link.via === "virtual";
export const plateIsEmpty = (p: Printer, clear = true) => attempt(() => api(`/printers/${p.id}/clear`, "POST", { clear }));

const whenHidden = (f: () => void) => {
  document.addEventListener("visibilitychange", f);
  return () => document.removeEventListener("visibilitychange", f);
};

/** What the printer's camera sees now, a new picture every second. Click it for a larger one. */
export function Camera({ p, className }: { p: Printer; className?: string }) {
  const [large, setLarge] = useState(false);
  return (
    <>
      <button type="button" title="Larger" aria-label={`Show the camera of ${p.name} larger`} onClick={() => setLarge(true)} className={cn("block w-full cursor-zoom-in overflow-hidden rounded-xl bg-black", className)}><Picture p={p} rest={large} /></button>
      <Modal open={large} onClose={() => setLarge(false)} title={p.name} wide><div className="overflow-hidden rounded-xl bg-black"><Picture p={p} /></div></Modal>
    </>
  );
}

/** `rest` keeps the last picture, for when nobody looks at this one. */
function Picture({ p, rest = false }: { p: Printer; rest?: boolean }) {
  const [tick, setTick] = useState(0);
  const [{ state, of }, setGot] = useState<{ state: "wait" | "ok" | "bad"; of: number }>({ state: "wait", of: -1 });
  const hidden = useSyncExternalStore(whenHidden, () => document.hidden);
  const again = (state: "ok" | "bad") => setGot({ state, of: tick });
  useEffect(() => {
    // The printer is only asked for a new picture once the last one is there and someone can see it.
    if (of !== tick || rest || hidden) return;
    const t = setTimeout(() => setTick(tick + 1), state === "bad" ? 4000 : 1000);
    return () => clearTimeout(t);
  }, [state, of, tick, rest, hidden]);
  return (
    <span className="relative block min-h-24">
      {/* An old picture would show a plate that may not be empty any more, so without an answer there is none. */}
      {state !== "ok" && <span className="absolute inset-0 grid place-items-center p-4 text-center text-[13px] text-white/75">{state === "bad" ? "The camera does not answer. Trying again." : "Waiting for the camera"}</span>}
      <img src={cameraUrl(p.id, tick)} alt={`Camera of ${p.name}`} className={cn("block w-full", state !== "ok" && "invisible")} onLoad={() => again("ok")} onError={() => again("bad")} />
    </span>
  );
}

/** Asked right after someone approves a print, when the printer is free for it. */
export function AskPlate() {
  const p = use((s) => s.printers.find((x) => x.id === s.asking));
  const next = use((s) => s.queue.find((j) => j.printer === s.asking && j.state === "waiting"));
  // It may be answered on a phone, or taken out of the queue, while this is open.
  const open = !!p && !p.plateClear && !!next;
  const close = () => use.setState({ asking: null });
  // Once it closed by itself it is over, so it can't come back for a print added much later.
  const was = useRef(false);
  useEffect(() => {
    if (was.current && !open) close();
    was.current = open;
  }, [open]);
  if (!p) return null;
  return (
    <Modal open={open} onClose={close} title="Is the plate empty?">
      {sees(p) ? <Camera p={p} /> : <p>Have a look at {p.name}. Plinth can only show the camera of a printer on your own network.</p>}
      <p className="mt-3 mb-5 text-muted-foreground">{next?.title} starts as soon as you confirm. Otherwise it waits in the queue.</p>
      <div className="flex justify-end gap-2 max-sm:*:flex-1">
        <Button onClick={close}>Not yet</Button>
        <Button look="solid" onClick={() => { close(); void plateIsEmpty(p); }}><CheckIcon />The plate is empty</Button>
      </div>
    </Modal>
  );
}
