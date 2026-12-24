import { MinusIcon, PlusIcon } from "lucide-react";
import { useState } from "react";
import { api, attempt, go, use } from "./lib/store";
import type { Design, Version } from "./lib/types";
import { cn, duration, num } from "./lib/utils";
import { Button, IconButton, Modal } from "./ui/kit";

export function PrintDialog({ design, version, open, onClose }: { design: Design; version: Version; open: boolean; onClose: () => void }) {
  const printers = use((s) => s.printers);
  const live = use((s) => s.live);
  const queue = use((s) => s.queue);
  const [chosen, setChosen] = useState("");
  const [copies, setCopies] = useState(1);
  const s = version.slice;
  const p = printers.find((x) => x.id === chosen) ?? printers.find((x) => x.machine === s?.options.machine) ?? printers[0];
  if (!s) return null;
  const fits = p?.machine === s.options.machine;
  const ahead = queue.filter((j) => j.printer === p?.id && ["waiting", "sending", "printing"].includes(j.state)).length;

  const add = async () => {
    const ok = await attempt(() => api("/queue", "POST", { design: design.id, version: version.n, printer: p.id, copies }), "Added to the queue");
    if (ok) {
      onClose();
      go({ name: "queue" });
    }
  };
  const reslice = async () => {
    const ok = await attempt(() => api(`/designs/${design.id}/${version.n}/slice`, "POST", { ...s.options, machine: p.machine }), `Slicing for ${p.name}`);
    if (ok) onClose();
  };

  return (
    <Modal open={open} onClose={onClose} title={`Print ${design.title}`}>
      {!p ? (
        <div className="grid gap-4">
          <p>Add a printer first. You can also add a virtual one to try everything out.</p>
          <Button look="solid" onClick={() => { onClose(); go({ name: "printers" }); }}>Add a printer</Button>
        </div>
      ) : (
        <div className="grid gap-5">
          <div className="grid gap-1.5">
            {printers.map((x) => (
              <button key={x.id} type="button" onClick={() => setChosen(x.id)} aria-pressed={x.id === p.id} className={cn("flex items-center justify-between gap-3 rounded-xl border px-3.5 py-2.5 text-left transition-colors hover:bg-accent", x.id === p.id && "border-ink bg-accent")}>
                <span className="font-medium">{x.name}</span>
                <span className="text-[13px] text-muted-foreground">{live[x.id]?.state === "offline" ? "Offline" : live[x.id]?.state === "printing" ? "Printing" : "Free"}</span>
              </button>
            ))}
          </div>
          <div className="flex items-center justify-between">
            <span>Copies</span>
            <span className="flex items-center gap-1">
              <IconButton label="One less" disabled={copies <= 1} onClick={() => setCopies(copies - 1)}><MinusIcon /></IconButton>
              <span className="w-8 text-center font-medium">{copies}</span>
              <IconButton label="One more" disabled={copies >= 50} onClick={() => setCopies(copies + 1)}><PlusIcon /></IconButton>
            </span>
          </div>
          <p className="text-muted-foreground">
            {duration(s.minutes * copies)} and {num(s.grams * copies, 1)} g in total. {(version.parts?.plates.length ?? 0) > 1 ? `It takes ${version.parts!.plates.length} plates${copies > 1 ? " per copy" : ""}, and` : "Each copy is its own print, and"} Plinth waits until you confirm the plate is empty before each one.
            {ahead > 0 && ` ${ahead} ${ahead === 1 ? "print is" : "prints are"} ahead of it.`}
          </p>
          {fits ? (
            <Button look="solid" onClick={add}>Add to queue</Button>
          ) : (
            <div className="grid gap-2">
              <p className="text-warn">This was sliced for a {s.options.machine}. {p.name} needs its own file.</p>
              <Button look="solid" onClick={reslice}>Slice for {p.name}</Button>
            </div>
          )}
        </div>
      )}
    </Modal>
  );
}
