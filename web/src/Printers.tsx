import { CameraIcon, EllipsisIcon, PauseIcon, PencilIcon, PlayIcon, PlusIcon, Trash2Icon } from "lucide-react";
import { useCallback, useEffect, useState } from "react";
import { api, attempt, use } from "./lib/store";
import { Camera, sees } from "./Camera";
import type { Link, Live, Printer } from "./lib/types";
import { cn, duration, inkOn } from "./lib/utils";
import { describe, Empty, PlateCheck } from "./Queue";
import { Bar, Button, Field, IconButton, Input, Menu, MenuItem, Modal, Segments, Select } from "./ui/kit";
import { Page } from "./ui/Page";

export function Printers() {
  const printers = use((s) => s.printers);
  const [adding, setAdding] = useState(false);
  return (
    <Page title="Printers" extra={printers.length > 0 && <Button look="solid" onClick={() => setAdding(true)}><PlusIcon />Add a printer</Button>}>
      {printers.length === 0 && <Empty text="Connect your Snapmaker over your own network or through your Snapmaker account. There is also a virtual printer for trying things out without using plastic." button="Add a printer" onClick={() => setAdding(true)} />}
      <div className="grid gap-5">{printers.map((p) => <Card key={p.id} p={p} />)}</div>
      <Add open={adding} onClose={() => setAdding(false)} />
    </Page>
  );
}

const where = (l: Link) => (l.via === "lan" ? `On your network at ${new URL(l.url).hostname}` : l.via === "cloud" ? `Snapmaker account, ${l.serial}` : l.via === "sm2" ? `On your network at ${l.host}` : "Pretend printer, runs about 60 times faster");

function Card({ p }: { p: Printer }) {
  const live = use((s) => s.live[p.id]);
  const [machines, setMachines] = useState<string[]>([]);
  const [eye, setEye] = useState(false);
  const [edit, setEdit] = useState(false);
  const [remove, setRemove] = useState(false);
  const [name, setName] = useState(p.name);
  const old = p.link.via === "lan" ? new URL(p.link.url).host : p.link.via === "sm2" ? p.link.host : null;
  const [address, setAddress] = useState(old ?? "");
  const running = live?.state === "printing" || live?.state === "paused";
  const sending = use((s) => s.queue.some((j) => j.printer === p.id && j.state === "sending"));
  useEffect(() => void (edit && api<string[]>("/machines").then(setMachines).catch(() => {})), [edit]);

  return (
    <article className="overflow-hidden rounded-2xl border bg-card">
      <header className="flex items-start justify-between gap-3 p-5 pb-4">
        <div className="min-w-0">
          <h2 className="flex items-center gap-2.5 text-lg font-semibold">
            <span className="truncate">{p.name}</span>
            <span className={cn("flex shrink-0 items-center gap-1.5 text-[13px] font-medium", live?.state === "error" ? "text-bad" : live && live.state !== "offline" ? "text-good" : "text-muted-foreground")}>
              <span className="size-2 rounded-full bg-current" />{describe(live)}
            </span>
          </h2>
          <p className="text-[13px] text-muted-foreground">{where(p.link)}</p>
        </div>
        <div className="flex">
          {sees(p) && <IconButton label={eye ? "Hide camera" : "Show camera"} aria-pressed={eye} onClick={() => setEye(!eye)}><CameraIcon /></IconButton>}
          <Menu trigger={<IconButton label="More"><EllipsisIcon /></IconButton>}>
            <MenuItem onClick={() => { setName(p.name); setAddress(old ?? ""); setEdit(true); }}><PencilIcon />Change</MenuItem>
            <MenuItem danger onClick={() => setRemove(true)}><Trash2Icon />Remove</MenuItem>
          </Menu>
        </div>
      </header>
      {eye && <div className="px-5 pb-4"><Camera p={p} /></div>}
      {running && (
        <div className="px-5 pb-4">
          <div className="mb-2 flex justify-between gap-4"><span className="truncate">{live.file.replace(/\.gcode$/i, "")}</span><span>{Math.floor(live.progress * 100)}%, {duration(live.elapsed / 60)} so far</span></div>
          <Bar value={live.progress} />
          <div className="mt-3"><Button small onClick={() => attempt(() => api(`/printers/${p.id}/${live.state === "paused" ? "resume" : "pause"}`, "POST"))}>{live.state === "paused" ? <PlayIcon /> : <PauseIcon />}{live.state === "paused" ? "Carry on" : "Pause"}</Button></div>
        </div>
      )}
      {live && live.nozzles.length > 0 && <Heads p={p} live={live} />}
      {!running && !sending && <div className="border-t"><PlateCheck p={p} live={live} /></div>}

      <Modal open={edit} onClose={() => setEdit(false)} title="Change printer">
        <div className="grid gap-4">
          <Field label="Name"><Input aria-label="Name" value={name} onChange={(e) => setName(e.target.value)} /></Field>
          {old !== null && <Field label="Address" hint="Change it when the printer has moved to another one on your network."><Input aria-label="Address" autoCapitalize="off" autoCorrect="off" value={address} onChange={(e) => setAddress(e.target.value)} /></Field>}
          <Field label="Model and nozzle" hint="New designs for this printer are sliced for this."><Select label="Model and nozzle" value={p.machine} options={machines.length ? machines : [p.machine]} onChange={(machine) => attempt(() => api(`/printers/${p.id}`, "PATCH", { machine }))} /></Field>
          <Button look="solid" onClick={async () => { if (await attempt(() => api(`/printers/${p.id}`, "PATCH", { name, address: address !== old ? address : undefined }))) setEdit(false); }}>Save</Button>
        </div>
      </Modal>
      <Modal open={remove} onClose={() => setRemove(false)} title={`Remove ${p.name}?`}>
        <p className="mb-5 text-muted-foreground">Prints waiting for it leave the queue. Nothing on the printer changes.</p>
        <div className="flex justify-end gap-2"><Button onClick={() => setRemove(false)}>Keep it</Button><Button look="danger" onClick={() => attempt(() => api(`/printers/${p.id}`, "DELETE"), "Removed")}>Remove printer</Button></div>
      </Modal>
    </article>
  );
}

/** What each toolhead holds. Choosing one makes Plinth print with it. */
function Heads({ p, live }: { p: Printer; live: Live }) {
  const several = live.nozzles.length > 1;
  return (
    <div className="border-t p-5">
      {several && <p className="mb-2.5 text-[13px] text-muted-foreground">Plinth prints with the plastic and colour a design needs. When several fit, it takes the one you pick here.</p>}
      <div className="grid grid-cols-4 gap-2 max-sm:grid-cols-2">
        {live.nozzles.map(([t, goal], i) => {
          const f = live.filaments[i];
          const known = f?.loaded && /^#[0-9a-f]{6}$/i.test(f.colour);
          const on = several && p.tool === i;
          return (
            <button key={i} type="button" disabled={!several} aria-pressed={on} onClick={() => attempt(() => api(`/printers/${p.id}`, "PATCH", { tool: i }))} className={cn("rounded-xl border p-1.5 text-left transition-colors enabled:hover:bg-accent", on && "border-ink outline-1 outline-ink")}>
              <span className={cn("flex h-12 items-end rounded-lg px-2.5 pb-1.5 text-[13px] font-medium", !known && "border border-dashed text-muted-foreground")} style={known ? { background: f.colour, color: inkOn(f.colour) } : undefined}>
                {f?.loaded ? f.material : live.filaments.length ? "Empty" : `Head ${i + 1}`}
              </span>
              <span className="flex justify-between px-1 pt-1.5 text-[13px] text-muted-foreground"><span className="truncate">{f?.loaded && f.brand ? f.brand : `Head ${i + 1}`}</span><span className={cn(goal > 0 && "text-warn")}>{Math.round(t)}°</span></span>
            </button>
          );
        })}
      </div>
      {live.bed && <p className="mt-3 text-[13px] text-muted-foreground">Plate {Math.round(live.bed[0])}°{live.bed[1] > 0 && `, heating to ${Math.round(live.bed[1])}°`}</p>}
    </div>
  );
}

type Found = { kind: "lan" | "sm2"; address: string; name: string; model: string };
type Account = { email: string | null; devices: { serial: string; device: string; name: string; model: string }[]; problem: string | null };

function Add({ open, onClose }: { open: boolean; onClose: () => void }) {
  const [tab, setTab] = useState<"lan" | "cloud" | "virtual">("lan");
  const [busy, setBusy] = useState(false);
  const add = useCallback(async (link: object, name = "") => {
    setBusy(true);
    const ok = await attempt(() => api("/printers", "POST", { link, name }), "Printer added");
    setBusy(false);
    if (ok) onClose();
  }, [onClose]);
  return (
    <Modal open={open} onClose={onClose} title="Add a printer" wide>
      <Segments label="How to connect" value={tab} onChange={setTab} options={[["lan", "Your network"], ["cloud", "Snapmaker account"], ["virtual", "Virtual"]]} />
      <div className="mt-5">
        {tab === "lan" && <Lan add={add} busy={busy} />}
        {tab === "cloud" && <Cloud add={add} busy={busy} />}
        {tab === "virtual" && (
          <div className="grid justify-items-start gap-4">
            <p className="text-muted-foreground">Behaves like a Snapmaker U1, only faster and without plastic. Good for trying the whole path from an idea to a finished print.</p>
            <Button look="solid" disabled={busy} onClick={() => add({ via: "virtual" })}>Add virtual printer</Button>
          </div>
        )}
      </div>
    </Modal>
  );
}

type AddFn = (link: object, name?: string) => Promise<void>;

function Lan({ add, busy }: { add: AddFn; busy: boolean }) {
  const have = use((s) => s.printers);
  const [found, setFound] = useState<Found[] | null>(null);
  const [address, setAddress] = useState("");
  const [kind, setKind] = useState<"lan" | "sm2">("lan");
  const look = useCallback(() => {
    setFound(null);
    api<Found[]>("/printers/discover").then(setFound).catch(() => setFound([]));
  }, []);
  useEffect(look, [look]);
  const link = (k: string, a: string) => (k === "sm2" ? { via: "sm2", host: a, token: "" } : { via: "lan", url: a, key: "" });
  const known = (f: Found) => have.some((p) => (p.link.via === "lan" && p.link.url.includes(`//${f.address}:`)) || (p.link.via === "sm2" && p.link.host === f.address));
  return (
    <div className="grid gap-6">
      <div>
        <div className="mb-2 flex items-center justify-between"><p className="font-medium">{found === null ? "Looking for printers" : found.length ? "Found on your network" : "No printer found"}</p>{found && <Button small look="ghost" onClick={look}>Look again</Button>}</div>
        {found === null && <div className="h-1.5 overflow-hidden rounded-full bg-accent"><div className="extruding h-full rounded-full bg-filament" /></div>}
        {found?.length === 0 && <p className="text-muted-foreground">Check that the printer is on and on the same Wi-Fi. You can also type its address, which it shows in its network settings.</p>}
        <ul className="grid gap-1.5">
          {found?.map((f) => (
            <li key={f.address} className="flex items-center justify-between gap-3 rounded-xl border px-3.5 py-2.5">
              <span className="min-w-0"><span className="block truncate font-medium">{f.name}</span><span className="block truncate text-[13px] text-muted-foreground">{f.model} at {f.address}</span></span>
              {known(f) ? <span className="text-[13px] text-muted-foreground">Added</span> : <Button small look="solid" disabled={busy} onClick={() => add(link(f.kind, f.address), f.name)}>Add</Button>}
            </li>
          ))}
        </ul>
      </div>
      <form className="grid gap-3 border-t pt-5" onSubmit={(e) => { e.preventDefault(); void add(link(kind, address)); }}>
        <Segments label="Printer" value={kind} onChange={setKind} options={[["lan", "U1"], ["sm2", "2.0 (A150, A250, A350)"]]} />
        <div className="flex gap-2"><Input aria-label="Address" placeholder="192.168.1.50" value={address} onChange={(e) => setAddress(e.target.value)} /><Button type="submit" look="solid" disabled={!address.trim() || busy}>{busy ? "Connecting" : "Connect"}</Button></div>
        <p className="text-[13px] text-muted-foreground">{kind === "sm2" ? "Confirm the connection on the printer's own screen when it asks." : "Turn on LAN mode on the printer if it refuses to connect."}</p>
      </form>
    </div>
  );
}

function Cloud({ add, busy }: { add: AddFn; busy: boolean }) {
  const [account, setAccount] = useState<Account | null>(null);
  const [email, setEmail] = useState("");
  const [code, setCode] = useState("");
  const [sent, setSent] = useState(false);
  const [china, setChina] = useState(false);
  const [wait, setWait] = useState(false);
  const load = () => attempt(() => api<Account>("/cloud")).then((a) => a && setAccount(a));
  useEffect(() => void load(), []);
  const go = async (f: () => Promise<unknown>) => {
    setWait(true);
    const ok = await attempt(f);
    setWait(false);
    return ok !== undefined;
  };
  if (!account) return <p className="text-muted-foreground">One moment</p>;
  if (account.email)
    return (
      <div className="grid gap-4">
        <div className="flex items-center justify-between gap-3"><span className="truncate">{account.email}</span><Button small look="ghost" onClick={() => go(() => api("/cloud/signout", "POST")).then(load)}>Sign out</Button></div>
        {account.problem && <p className="text-bad">{account.problem}</p>}
        {!account.problem && !account.devices.length && <p className="text-muted-foreground">No printer is linked to this account. Link it in the Snapmaker app first.</p>}
        <ul className="grid gap-1.5">
          {account.devices.map((d) => (
            <li key={d.serial} className="flex items-center justify-between gap-3 rounded-xl border px-3.5 py-2.5">
              <span className="min-w-0"><span className="block truncate font-medium">{d.name}</span><span className="block truncate text-[13px] text-muted-foreground">{d.model}</span></span>
              <Button small look="solid" disabled={busy} onClick={() => add({ via: "cloud", serial: d.serial, device: d.device }, d.name)}>Add</Button>
            </li>
          ))}
        </ul>
      </div>
    );
  return (
    <form className="grid gap-4" onSubmit={async (e) => {
      e.preventDefault();
      if (!sent) { if (await go(() => api("/cloud/code", "POST", { email, china }))) setSent(true); }
      else if (await go(() => api("/cloud/signin", "POST", { email, code, china }))) void load();
    }}>
      <p className="text-muted-foreground">Print from anywhere through your Snapmaker account. Works with the U1. Snapmaker has no official way in for other apps, so this can stop working if they change something. Your own network is the safer choice at home.</p>
      <Segments label="Region" value={china ? "cn" : "world"} onChange={(v) => setChina(v === "cn")} options={[["world", "Everywhere else"], ["cn", "Mainland China"]]} />
      <Field label="Email of your Snapmaker account"><Input aria-label="Email" type="email" autoComplete="email" required value={email} onChange={(e) => { setEmail(e.target.value); setSent(false); }} /></Field>
      {sent && <Field label="Code from the email"><Input aria-label="Code" inputMode="numeric" autoComplete="one-time-code" autoFocus required value={code} onChange={(e) => setCode(e.target.value)} /></Field>}
      <Button type="submit" look="solid" disabled={wait || !email || (sent && !code)}>{sent ? "Sign in" : "Email me a code"}</Button>
    </form>
  );
}
