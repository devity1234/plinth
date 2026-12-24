import { CheckIcon } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { api, attempt, cameraUrl, use } from "./lib/store";
import type { Printer } from "./lib/types";
import { cn } from "./lib/utils";
import { Button, Modal } from "./ui/kit";

/** Only a printer on this network shows its camera to other apps. */
export const sees = (p: Printer) => p.link.via === "lan" || p.link.via === "virtual";
export const plateIsEmpty = (p: Printer, clear = true) => attempt(() => api(`/printers/${p.id}/clear`, "POST", { clear }));

/** What the printer's camera sees now, a new picture every second. Click it for a larger one. */
export function Camera({ p, className }: { p: Printer; className?: string }) {
  const [large, setLarge] = useState(false);
  return (
    <>
      <button type="button" title="Larger" aria-label={`Show the camera of ${p.name} larger`} onClick={() => setLarge(true)} className={cn("block w-full cursor-zoom-in overflow-hidden rounded-xl bg-black", className)}><Picture p={p} /></button>
      <Modal open={large} onClose={() => setLarge(false)} title={p.name} wide><div className="overflow-hidden rounded-xl bg-black"><Picture p={p} /></div></Modal>
    </>
  );
}

function Picture({ p }: { p: Printer }) {
  const [tick, setTick] = useState(0);
  const [state, setState] = useState<"wait" | "ok" | "bad">("wait");
  const timer = useRef(0);
  useEffect(() => () => clearTimeout(timer.current), []);
  const again = (s: "ok" | "bad", ms: number) => {
    setState(s);
    timer.current = window.setTimeout(() => setTick((t) => t + 1), ms);
  };
  return (
    <span className="relative block min-h-24">
      {/* An old picture would show a plate that may not be empty any more, so without an answer there is none. */}
      {state !== "ok" && <span className="absolute inset-0 grid place-items-center p-4 text-center text-[13px] text-white/75">{state === "bad" ? "The camera does not answer. Trying again." : "Waiting for the camera"}</span>}
      <img src={cameraUrl(p.id, tick)} alt={`Camera of ${p.name}`} className={cn("block w-full", state !== "ok" && "invisible")} onLoad={() => again("ok", 1000)} onError={() => again("bad", 4000)} />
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
