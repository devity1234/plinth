import QRCode from "qrcode";
import { useEffect, useState, type ReactNode } from "react";
import { api, applyTheme, attempt, install, loadProviders, parts, toast, type Theme, use } from "./lib/store";
import { phone, tellPhone } from "./lib/links";
import type { Settings as All } from "./lib/types";
import { ConnectButton, ConnectStatus } from "./Connect";
import { ModelPicker, ProviderIcon } from "./ModelPicker";
import { Slicing } from "./Slicing";
import { Button, Input, Segments, Select, Switch } from "./ui/kit";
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

      <p className="mt-10 text-[13px] text-muted-foreground">The composer and the model picker come from <a className="underline underline-offset-2" href="https://github.com/pingdotgg/t3code" target="_blank" rel="noreferrer">T3 Code</a>, used under the MIT licence.</p>
    </Page>
  );
}

function Defaults({ s }: { s: All }) {
  const [o, setO] = useState(s.defaults);
  useEffect(() => setO(s.defaults), [s.defaults]);
  // Sliders and the colour field fire on every step; save once they rest.
  useEffect(() => {
    if (JSON.stringify(o) === JSON.stringify(s.defaults)) return;
    const t = setTimeout(() => void save({ defaults: o }), 400);
    return () => clearTimeout(t);
  }, [o]);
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
  useEffect(() => {
    if (on) api<{ url: string }>("/pairing").then(async (p) => { setLink(p.url); setQr(await QRCode.toDataURL(p.url, { margin: 1, width: 360 })); }).catch((e: Error) => toast(e.message, true));
  }, [on]);
  return (
    <Group title="Phone and other devices">
      <Line label="Let other devices connect" about="iPhone, iPad or another computer. This computer does the work with its own subscriptions, at home or away over Tailscale.">
        <Switch label="Let other devices connect" on={on} onChange={(remote) => save({ remote })} />
      </Line>
      {on && qr && (
        <div className="flex items-center gap-5 py-4 max-sm:flex-col max-sm:items-start">
          <img src={qr} alt="Pairing code" className="size-40 rounded-xl border bg-white" />
          <div className="grid gap-3">
            <p>Scan this in the Plinth app on your phone. You can add several computers there; it uses whichever is on. Without the app, scan it with the camera and use Plinth in the browser.</p>
            <p className="text-[13px] text-muted-foreground">Anyone with this code can use your printers, so only share it with people you trust.</p>
            <Button small className="justify-self-start" onClick={() => attempt(() => navigator.clipboard.writeText(link), "Link copied")}>Copy link</Button>
          </div>
        </div>
      )}
    </Group>
  );
}

function Text({ label, value, onSave, className }: { label: string; value: string; onSave: (v: string) => void; className?: string }) {
  const [text, setText] = useState(value);
  useEffect(() => setText(value), [value]);
  return <Input aria-label={label} className={className} value={text} onChange={(e) => setText(e.target.value)} onBlur={() => text !== value && onSave(text)} onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()} />;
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
