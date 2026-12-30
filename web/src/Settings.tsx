import QRCode from "qrcode";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { api, applyTheme, attempt, backupUrl, install, loadProviders, onThisComputer, parts, toast, type Theme, use } from "./lib/store";
import { form, SITE } from "./lib/gallery";
import { openScanner, phone, shell, tellPhone } from "./lib/links";
import type { Settings as All } from "./lib/types";
import { copy } from "./lib/utils";
import { ConnectButton, ConnectStatus } from "./Connect";
import { ModelPicker, ProviderIcon } from "./ModelPicker";
import { ShareLink } from "./ScanShareModal";
import { Slicing } from "./Slicing";
import { Button, Input, Modal, Segments, Select, Switch } from "./ui/kit";
import { UpdateButton } from "./Update";
import { Page } from "./ui/Page";

const save = (change: Partial<All>) => attempt(() => api("/settings", "PATCH", change));

export function Settings() {
  const { settings: s, theme, providers, tools, installing } = parts("settings", "theme", "providers", "tools", "installing");
  const [machines, setMachines] = useState<string[]>([]);
  const slicer = tools.find((t) => t.id === "slicer")?.path;
  useEffect(() => void (slicer && api<string[]>("/machines").then(setMachines).catch(() => {})), [slicer]);
  if (!s) return null;
  return (
    <Page title="Settings">
      <Group title="Look">
        <Line label="Theme" about="System follows your computer or phone.">
          <Segments<Theme> label="Theme" value={theme} onChange={applyTheme} options={[["system", "System"], ["light", "Light"], ["dark", "Dark"]]} />
        </Line>
      </Group>

      <Group title="AI" about="Plinth works with the subscriptions you already pay for. Press Connect and sign in on the page that opens. It needs no keys.">
        {providers?.map((p) => (
          <Line key={p.id} label={<span className="flex items-center gap-2.5"><ProviderIcon id={p.id} />{p.name}</span>} about={p.ready ? undefined : <ConnectStatus p={p} className="mt-1" />}>
            {p.ready ? <span className="text-[13px] text-good">{p.plan || "Connected"}</span> : <ConnectButton p={p} />}
          </Line>
        ))}
        <Line label="Subscriptions" about={providers ? undefined : "Looking"}><Button small onClick={() => attempt(() => loadProviders(true))}>Look again</Button></Line>
        <Line label="Who checks every angle" about="Judges the pictures from all 18 sides.">
          <ModelPicker value={s.reviewer} none="Same as the maker" onChange={(reviewer) => save({ reviewer })} />
        </Line>
        <Line label="Tries before it asks you" about="How often Plinth repairs a model that fails a check.">
          <Segments label="Tries" value={String(s.maxAttempts)} onChange={(v) => save({ maxAttempts: +v })} options={["1", "2", "4", "6"].map((x) => [x, x])} />
        </Line>
      </Group>

      <Group title="New designs" about="What a new design starts with. You can change it for each one.">
        <Line label="Printer model"><Select label="Printer model" className="w-72 max-sm:w-full" value={s.defaults.machine} options={machines.length ? machines : [s.defaults.machine]} onChange={async (machine) => {
          const c = await attempt(() => api<{ materials: string[]; qualities: string[] }>(`/choices?machine=${encodeURIComponent(machine)}`));
          if (c) void save({ defaults: { ...s.defaults, machine, material: c.materials.find((m) => /PLA/.test(m)) ?? c.materials[0], quality: c.qualities.find((q) => /0\.20?mm/.test(q)) ?? c.qualities[0] } });
        }} /></Line>
        <div className="py-4"><Defaults s={s} /></div>
        <Line label="Price of plastic" about="For one kilogram.">
          <span className="flex gap-1.5"><Text label="Currency" value={s.currency} className="w-14 text-center" onSave={(currency) => save({ currency })} /><Text label="Price per kilogram" value={String(s.pricePerKg)} className="w-24" onSave={(v) => (Number(v) >= 0 && v.trim() ? save({ pricePerKg: Number(v) }) : toast("Type a number", true))} /></span>
        </Line>
      </Group>

      <Group title="Programs" about="What Plinth uses to build and slice.">
        {tools.map((t) => (
          <Line key={t.id} label={t.name} about={installing[t.id] && !t.path ? installing[t.id] : t.purpose}>
            {t.path ? <span className="text-[13px] text-good">Installed</span> : t.installable ? <Button small look="solid" disabled={!!installing[t.id]} onClick={() => install(t.id, t.name)}>Install</Button> : <a href="https://www.blender.org/download/" target="_blank" rel="noreferrer" className="text-[13px] underline underline-offset-2">Get it from blender.org</a>}
          </Line>
        ))}
      </Group>

      <Phone on={s.remote} />
      <Scanner s={s} />
      <Group title="While you are away">
        <Messages topic={s.phoneMessages} />
        <Line label="Watch my prints" about="After 5 minutes and then every 12, your AI looks at the print through the camera. If it has clearly gone wrong, Plinth pauses it and tells you. Works with printers on your own network and uses some of your AI subscription.">
          <Switch label="Watch my prints" on={s.watchPrints} onChange={(watchPrints) => save({ watchPrints })} />
        </Line>
      </Group>
      <Group title="This Plinth">
        <Version look={s.updates} />
        {shell === "desktop" && <Line label="Start with this computer" about="Plinth waits in the background, so your phone and the queue can always use it."><Switch label="Start with this computer" on={s.autostart} onChange={(autostart) => save({ autostart })} /></Line>}
        <Copies />
        <Help />
      </Group>

      <p className="mt-10 text-[13px] text-muted-foreground">The composer and the model picker come from <a className="underline underline-offset-2" href="https://github.com/pingdotgg/t3code" target="_blank" rel="noreferrer">T3 Code</a>, used under the MIT licence.</p>
    </Page>
  );
}

function Defaults({ s }: { s: All }) {
  const [o, setO] = useState(s.defaults);
  useEffect(() => setO(s.defaults), [s.defaults]);
  // Sliders and the colour field fire on every step; save once they rest, or when the page closes before that.
  const late = useRef<(() => void) | null>(null);
  useEffect(() => {
    if (JSON.stringify(o) === JSON.stringify(s.defaults)) return void (late.current = null);
    late.current = () => { late.current = null; void save({ defaults: o }); };
    const t = setTimeout(late.current, 400);
    return () => clearTimeout(t);
  }, [o]);
  useEffect(() => () => late.current?.(), []);
  return <Slicing value={o} onChange={setO} fresh />;
}

function Phone({ on }: { on: boolean }) {
  return phone ? <Computers /> : <Pairing on={on} />;
}

/** On a phone: which computer does the work. */
function Computers() {
  const computer = use((s) => s.computer);
  return (
    <Group title="Your computers">
      <Line label={computer ? `Working on ${computer}` : "Working on your computer"} about="It uses the AI subscriptions of that computer. When it is off, this phone switches to another one you added that is on.">
        <Button small onClick={() => tellPhone("add")}>Add another computer</Button>
      </Line>
    </Group>
  );
}

function Pairing({ on }: { on: boolean }) {
  const [link, setLink] = useState("");
  const [qr, setQr] = useState("");
  const [anew, setAnew] = useState(false);
  const [turn, setTurn] = useState(0);
  useEffect(() => {
    if (on) api<{ url: string }>("/pairing").then(async (p) => { setLink(p.url); setQr(await QRCode.toDataURL(p.url, { margin: 1, width: 360 })); }).catch((e: Error) => toast(e.message, true));
  }, [on, turn]);
  return (
    <Group title="Phone and other devices">
      <Modal open={anew} onClose={() => setAnew(false)} title="Make a new code?">
        <p className="mb-5 text-muted-foreground">Every phone and browser that is paired now is locked out until it scans the new code. Do this if you lost a phone or shared the code with someone.</p>
        <div className="flex justify-end gap-2"><Button onClick={() => setAnew(false)}>Keep this one</Button><Button look="solid" onClick={() => { setAnew(false); void attempt(async () => { await api("/pairing", "POST"); setTurn(turn + 1); }, "The old code no longer works"); }}>Make a new code</Button></div>
      </Modal>
      <Line label="Let other devices connect" about="iPhone, iPad or another computer. This computer does the work with its own subscriptions, at home or away over Tailscale.">
        <Switch label="Let other devices connect" on={on} onChange={(remote) => save({ remote })} />
      </Line>
      {on && qr && (
        <div className="flex items-center gap-5 py-4 max-sm:flex-col max-sm:items-start">
          <img src={qr} alt="Pairing code" className="size-40 rounded-xl border bg-white" />
          <div className="grid gap-3">
            <p>Scan this in the Plinth app on your phone. You can add several computers there; it uses whichever is on. Without the app, scan it with the camera and use Plinth in the browser.</p>
            <p className="text-[13px] text-muted-foreground">Anyone with this code can use your printers, so only share it with people you trust.</p>
            <div className="flex flex-wrap gap-2">
              <Button small onClick={() => attempt(() => copy(link), "Link copied")}>Copy link</Button>
              {onThisComputer() && <Button small look="ghost" onClick={() => setAnew(true)}>Make a new code</Button>}
            </div>
          </div>
        </div>
      )}
    </Group>
  );
}

/** Scanning with a phone, and the one-time links that let any browser hand in a scan. */
function Scanner({ s }: { s: All }) {
  const on = !!s.webScanEnabled;
  // The engine takes changes to these from this computer only, and needs the address before it turns uploads on.
  const here = onThisComputer();
  return (
    <Group title="3D Scanner & Web Uploads" about="Scan a real object and get it back 1:1. The Plinth phone apps scan with their own sensors; a link takes a scan from a browser.">
      <Line label="Scan an object" about={phone ? "Opens the scanner on this phone." : "From a phone, or from a scan bundle on this computer."}><Button small onClick={openScanner}>Scan 3D</Button></Line>
      {here && (
        <>
          <Line label="Address for the links" about={<>An https address, from a tunnel or your own domain, that forwards to <span className="whitespace-nowrap">http://127.0.0.1:7338</span> on this computer and keeps the host name.</>}>
            <Text label="Address for the links" value={s.webScanOrigin ?? ""} className="w-72 max-sm:w-full" placeholder="https://scan.example.com" onSave={(v) => {
              if (!v.trim()) return void save({ webScanOrigin: null, webScanEnabled: false });
              const u = URL.canParse(v.trim()) ? new URL(v.trim()) : null;
              // Only the address of a host: the engine compares it with where a request says it comes from.
              if (u?.protocol === "https:" && u.pathname === "/" && !u.search && !u.hash && !u.username) void save({ webScanOrigin: u.origin });
              else toast("Type an https address without a path, like https://scan.example.com", true);
            }} />
          </Line>
          <Line label="Web scan uploads" about={s.webScanOrigin ? "Lets a one-time link send one scan. It can't see your designs or printers. Needs “Let other devices connect”." : "Add the address for the links first."}>
            <span className={s.webScanOrigin ? undefined : "pointer-events-none opacity-55"} inert={!s.webScanOrigin}>
              <Switch label="Web scan uploads" on={on} onChange={(webScanEnabled) => save(webScanEnabled ? { webScanEnabled, remote: true } : { webScanEnabled })} />
            </span>
          </Line>
        </>
      )}
      {on && s.remote && <div className="py-4"><ShareLink /></div>}
    </Group>
  );
}

/** Phones only wake up for messages from a server. ntfy is a free one that needs no account. */
function Messages({ topic }: { topic: string | null }) {
  const [qr, setQr] = useState("");
  const link = topic && `https://ntfy.sh/${topic}`;
  useEffect(() => void (link && QRCode.toDataURL(link, { margin: 1, width: 300 }).then(setQr)), [link]);
  return (
    <>
      <Line label="Messages on your phone" about="When a print is done, stops, or needs your yes. They go through ntfy.sh, a free service, and hold the name of the design and the printer.">
        <Switch label="Messages on your phone" on={!!topic} onChange={(on) => attempt(() => api("/messages", "POST", { on }))} />
      </Line>
      {link && (
        <div className="flex items-center gap-5 py-4 max-sm:flex-col max-sm:items-start">
          {qr && <img src={qr} alt="Code for the channel" className="size-32 rounded-xl border bg-white max-sm:hidden" />}
          <div className="grid gap-3">
            <p>Install the free <a className="underline underline-offset-2" href="https://ntfy.sh" target="_blank" rel="noreferrer">ntfy</a> app on your phone. {phone ? "Then open the channel below and subscribe to it." : "Then add this channel there: scan the code, or type the name."}</p>
            <p className="font-mono text-[13px] break-all select-text">{topic}</p>
            <div className="flex flex-wrap gap-2">
              <Button small onClick={() => attempt(() => api("/messages/test", "POST"), "Sent. It should be on your phone.")}>Send a test</Button>
              <a href={link} target="_blank" rel="noreferrer" className="inline-flex h-8 items-center rounded-[9px] px-2.5 text-[13px] font-medium text-muted-foreground hover:bg-accent hover:text-foreground pointer-coarse:h-11">Open the channel</a>
            </div>
          </div>
        </div>
      )}
    </>
  );
}

function Version({ look }: { look: boolean }) {
  const { version, release } = parts("version", "release");
  const [busy, setBusy] = useState(false);
  const ask = async () => {
    setBusy(true);
    const r = await attempt(() => api<{ version: string } | null>("/update/look", "POST").then((r) => ({ r })));
    setBusy(false);
    if (r && !r.r) toast("This is the newest version");
  };
  return (
    <>
      <Line label={`Version ${version}`} about={release ? `Version ${release.version} is out.` : undefined}>{release ? <UpdateButton /> : <Button small disabled={busy} onClick={ask}>{busy ? "Looking" : "Look for a new one"}</Button>}</Line>
      <Line label="Tell me about new versions" about="Asks GitHub twice a day. Nothing is installed until you say so."><Switch label="Tell me about new versions" on={look} onChange={(updates) => save({ updates })} /></Line>
    </>
  );
}

/** All designs in one file, and back. */
function Copies() {
  const [file, setFile] = useState<File | null>(null);
  const [busy, setBusy] = useState(false);
  const back = async () => {
    const form = new FormData();
    form.append("file", file!);
    setBusy(true);
    const r = await attempt(() => api<{ came: number; here: number }>("/backup", "POST", form));
    setBusy(false);
    setFile(null);
    if (r) toast(r.came ? `${r.came} ${r.came === 1 ? "design is" : "designs are"} back${r.here ? `, ${r.here} ${r.here === 1 ? "was" : "were"} here already` : ""}` : "All of them are here already");
  };
  return (
    <Line label="Your designs" about="Save all of them with every version in one file, for a new computer or just in case.">
      <span className="flex gap-2">
        <a href={backupUrl()} download className="inline-flex h-8 items-center rounded-[9px] border bg-card px-2.5 text-[13px] font-medium hover:bg-accent pointer-coarse:h-11">Save a copy</a>
        <label className="inline-flex h-8 cursor-pointer items-center rounded-[9px] px-2.5 text-[13px] font-medium text-muted-foreground focus-within:outline-2 focus-within:outline-ring hover:bg-accent hover:text-foreground pointer-coarse:h-11">Bring one back<input type="file" accept=".zip,application/zip" className="sr-only" onChange={(e) => { setFile(e.target.files?.[0] ?? null); e.target.value = ""; }} /></label>
      </span>
      <Modal open={!!file} onClose={() => !busy && setFile(null)} title="Bring these designs back?">
        <p className="mb-5 text-muted-foreground">Designs from {file?.name} that are not here yet are added. Nothing you have now changes. Only use a copy you made yourself: designs hold small programs that Plinth runs when you change them.</p>
        <div className="flex justify-end gap-2"><Button disabled={busy} onClick={() => setFile(null)}>Cancel</Button><Button look="solid" disabled={busy} onClick={back}>{busy ? "Bringing them back" : "Bring them back"}</Button></div>
      </Modal>
    </Line>
  );
}

function Help() {
  const [text, setText] = useState<string | null>(null);
  return (
    <Line label="Something is wrong?" about={<>Report it, or ask on <a className="underline underline-offset-2" href={SITE} target="_blank" rel="noreferrer">Plinth's website</a>.</>}>
      <Button small onClick={() => attempt(async () => setText((await api<{ text: string }>("/report")).text))}>Report a problem</Button>
      <Modal wide open={text !== null} onClose={() => setText(null)} title="Report a problem">
        <p className="mb-3 text-muted-foreground">These notes help to find the cause. Home addresses, mail addresses and keys are taken out. Read them, take out what you don't want to share, then paste them into the form. The form is public.</p>
        <textarea aria-label="Notes" rows={11} className="w-full rounded-xl border bg-accent p-3 font-mono text-xs outline-none focus-visible:border-ring" value={text ?? ""} onChange={(e) => setText(e.target.value)} />
        <div className="mt-4 flex flex-wrap justify-end gap-2">
          <Button onClick={() => attempt(() => copy(text ?? ""), "Copied. Paste it into the form.")}>Copy the notes</Button>
          <a href={form("problem")} target="_blank" rel="noreferrer" className="inline-flex h-9 items-center rounded-[9px] bg-ink px-3.5 font-medium text-ink-foreground hover:opacity-88 pointer-coarse:h-11">Open the form</a>
        </div>
      </Modal>
    </Line>
  );
}

function Text({ label, value, onSave, className, placeholder }: { label: string; value: string; onSave: (v: string) => void; className?: string; placeholder?: string }) {
  const [text, setText] = useState(value);
  useEffect(() => setText(value), [value]);
  return <Input aria-label={label} placeholder={placeholder} className={className} value={text} onChange={(e) => setText(e.target.value)} onBlur={() => text !== value && onSave(text)} onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()} />;
}
function Group({ title, about, children }: { title: string; about?: string; children: ReactNode }) {
  return (
    <section className="mb-9">
      <h2 className="text-base font-semibold">{title}</h2>
      {about && <p className="text-[13px] text-muted-foreground">{about}</p>}
      <div className="mt-2 divide-y border-y">{children}</div>
    </section>
  );
}
function Line({ label, about, children }: { label: ReactNode; about?: ReactNode; children: ReactNode }) {
  return (
    <div className="flex items-center justify-between gap-x-8 gap-y-2 py-3 max-sm:flex-wrap">
      <div className="min-w-0"><div className="font-medium">{label}</div>{about && <div className="text-[13px] text-muted-foreground">{about}</div>}</div>
      <div className="shrink-0 max-sm:max-w-full max-sm:shrink">{children}</div>
    </div>
  );
}
