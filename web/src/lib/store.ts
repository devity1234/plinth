import { create } from "zustand";
import { useShallow } from "zustand/react/shallow";
import type { Choices, Connecting, Design, Job, Live, Page, Pick, Printer, Provider, Release, ScanProgressEvent, Settings, Tool, Totals, Version } from "./types";
import { isScanBundle } from "./zip";

// ---- connection: where the engine is and the key to it

type Home = { base: string; token: string; shell?: string };
const KEY = "plinth.home";

function findHome(): Home | null {
  const given = (window as { __PLINTH__?: Home }).__PLINTH__;
  if (given) return given;
  const pair = /[#&]pair=([\w-]+)/.exec(location.hash);
  if (pair) {
    const home = { base: location.origin, token: pair[1] };
    localStorage.setItem(KEY, JSON.stringify(home));
    history.replaceState(null, "", location.pathname);
    return home;
  }
  try {
    return JSON.parse(localStorage.getItem(KEY) ?? "null");
  } catch {
    return null;
  }
}
let home = findHome();

/** Takes the link shown under "Use on your phone" and connects to that computer. */
export function pair(link: string) {
  const u = new URL(link.trim());
  const token = /pair=([\w-]+)/.exec(u.hash)?.[1];
  if (!token) throw new Error("That is not a Plinth pairing link");
  // A page may only talk to the computer it came from, so the browser goes to the other one.
  if (/^http/.test(location.protocol) && !(window as { __PLINTH__?: Home }).__PLINTH__ && u.origin !== location.origin) return void (location.href = u.href);
  home = { base: u.origin, token };
  localStorage.setItem(KEY, JSON.stringify(home));
  use.setState({ link: "connecting", settings: null, designs: {}, providers: null, stream: {}, view: { name: "studio" } });
  connect();
}

export async function api<T = unknown>(path: string, method = "GET", body?: unknown): Promise<T> {
  if (!home) throw new Error("Not connected to a computer");
  const form = body instanceof FormData;
  let r: Response;
  try {
    r = await fetch(`${home.base}/api${path}`, {
      method,
      headers: { Authorization: `Bearer ${home.token}`, ...(body !== undefined && !form ? { "Content-Type": "application/json" } : {}) },
      body: body === undefined ? undefined : form ? body : JSON.stringify(body),
    });
  } catch {
    throw new Error("Can't reach Plinth on your computer");
  }
  const data = await r.json().catch(() => ({}));
  if (!r.ok) {
    if (r.status === 401) use.setState({ link: "unpaired" });
    throw new Error(data.error ?? "That did not work");
  }
  return data;
}

/** For requests that carry the key in a header and never in the address. */
export const apiBase = () => home?.base ?? "";
export const authHeaders = (): Record<string, string> => (home ? { Authorization: `Bearer ${home.token}` } : {});
export const apiToken = () => home?.token ?? "";

/** False on a phone or another computer, where a sign-in page could not reach Plinth. */
export const onThisComputer = () => /^https?:\/\/(127\.0\.0\.1|localhost)\b/.test(home?.base ?? "");

export const fileUrl = (d: string, n: number, name: string, extra = "") => `${home?.base}/api/files/${d}/${n}/${name}?token=${home?.token}${extra}`;
/** Changes whenever a version is sliced again, so the browser never shows a file from before. */
// A scan is reconstructed again without the attempt number having to move.
const rebuilt = (v: Version) => (v.scan ? `&r=${encodeURIComponent(v.scan.revision)}` : "");
const cut = (v: Version) => `&a=${v.attempt}-${v.slice?.minutes}-${v.slice?.grams}-${v.slice?.layers}${rebuilt(v)}`;
/** The model, or one plate of a model in parts. */
export const modelUrl = (d: Design, v: Version, plate?: number | null) => (plate ? fileUrl(d.id, v.n, `plates/${plate}/model.stl`, cut(v)) : fileUrl(d.id, v.n, "model.stl", `&a=${v.attempt}${rebuilt(v)}`));
/** The painted areas. Slicing follows every change to them, so its result tells old paint from new. */
export const paintUrl = (d: Design, v: Version, plate?: number | null) => fileUrl(d.id, v.n, plate ? `plates/${plate}/paint.json` : "paint.json", cut(v));
/** The lines of a sliced version, or of whatever a printer is printing right now. */
/** Every part in its place, for the guide that puts them together. */
export const togetherUrl = (d: Design, v: Version) => fileUrl(d.id, v.n, "together.stl", cut(v));
/** The one colour of a plate, when everything on it has the same. */
export const inkOf = (v: Version, plate?: number | null) => {
  const ink = plate ? v.parts?.plates[plate - 1]?.ink : null;
  return ink == null ? null : ink ? (v.paint[ink - 1] ?? v.options.colour) : v.options.colour;
};
export const pathUrl = (d: Design, v: Version, plate?: number | null) => `${home?.base}/api/designs/${d.id}/${v.n}/path?token=${home?.token}${cut(v)}${plate ? `&plate=${plate}` : ""}`;
export const printerPathUrl = (printer: string, file: string) => `${home?.base}/api/printers/${printer}/path?token=${home?.token}&f=${encodeURIComponent(file)}`;
/** The file to hand in to the gallery, with the words the person chose. */
export const packageUrl = (d: Design, v: Version, words: Record<string, string>) => `${home?.base}/api/designs/${d.id}/${v.n}/package?${new URLSearchParams({ token: home?.token ?? "", ...words })}`;
export const backupUrl = () => `${home?.base}/api/backup?token=${home?.token}`;
export const cameraUrl = (printer: string, tick: number) => `${home?.base}/api/printers/${printer}/camera?token=${home?.token}&t=${tick}`;

// ---- what is on screen

export type View = { name: "studio"; design?: string; version?: number } | { name: "find"; tab?: "gallery" | "requests" | "web" } | { name: "queue" } | { name: "library" } | { name: "printers" } | { name: "settings" };
export type Toast = { id: number; text: string; bad?: boolean };
export type Theme = "system" | "light" | "dark";

type State = {
  link: "connecting" | "open" | "lost" | "unpaired";
  /** How often it tried in vain to reach the computer. */
  misses: number;
  view: View;
  designs: Record<string, Design>;
  printers: Printer[];
  queue: Job[];
  settings: Settings | null;
  live: Record<string, Live>;
  tools: Tool[];
  views: string[];
  /** The name of the computer this window works on. */
  computer: string;
  providers: Provider[] | null;
  sending: Record<string, number>;
  installing: Record<string, string>;
  connecting: Record<string, Connecting>;
  stream: Record<string, string>;
  choices: Record<string, Choices>;
  toasts: Toast[];
  pick: Pick | null;
  theme: Theme;
  /** What is being typed, kept here so other parts of the app can fill it in. */
  draft: string;
  images: string[];
  remix: boolean;
  /** The model page a pasted link led to. */
  page: Page | null;
  fetching: boolean;
  /** How much of a model on its way to the computer is there, 0 to 1. */
  uploading: number | null;
  /** The printer whose plate has to be checked right now. */
  asking: string | null;
  /** The version of the engine, a newer one if there is, whether it can install that, and how far it is with it. */
  version: string;
  release: Release | null;
  installs: boolean;
  updating: { text?: string; error?: string };
  totals: Totals;
  /** The latest progress of every scan heard of since loading, by scan session. */
  activeScans: Record<string, ScanProgressEvent>;
  /** Whether the window for sending a scan is open, and a bundle that was dropped onto Plinth. */
  scanOpen: boolean;
  scanFile: File | null;
};

const saved = <T,>(k: string): T | null => {
  try {
    return JSON.parse(localStorage.getItem(k) ?? "null");
  } catch {
    return null;
  }
};

export const use = create<State>(() => ({
  link: home ? "connecting" : "unpaired",
  misses: 0,
  view: { name: "studio" },
  designs: {},
  printers: [],
  queue: [],
  settings: null,
  live: {},
  tools: [],
  views: [],
  computer: "",
  providers: null,
  sending: {},
  installing: {},
  connecting: {},
  stream: {},
  choices: {},
  toasts: [],
  pick: saved<Pick>("plinth.pick"),
  theme: saved<Theme>("plinth.theme") ?? "system",
  draft: "",
  images: [],
  remix: false,
  page: null,
  fetching: false,
  uploading: null,
  asking: null,
  version: "",
  release: null,
  installs: false,
  updating: {},
  totals: { prints: 0, minutes: 0, grams: 0 },
  activeScans: {},
  scanOpen: false,
  scanFile: null,
}));
/** Several parts of the state at once; a screen that asks for these is not redrawn when anything else changes. */
export const parts = <K extends keyof State>(...keys: K[]) => use(useShallow((s) => Object.fromEntries(keys.map((k) => [k, s[k]])) as { [P in K]: State[P] }));

export const go = (view: View) => use.setState({ view, remix: false });
/** Opens a version with the composer set to start a new design from it. */
export const startRemix = (design: string, version: number) => {
  use.setState({ view: { name: "studio", design, version }, remix: true });
  focusComposer();
};
export const focusComposer = () => setTimeout(() => [...document.querySelectorAll<HTMLElement>("#composer")].find((e) => e.offsetParent)?.focus(), 60);

let toastId = 0;
export function toast(text: string, bad = false) {
  const id = ++toastId;
  use.setState((s) => ({ toasts: [...s.toasts.slice(-3), { id, text, bad }] }));
  setTimeout(() => use.setState((s) => ({ toasts: s.toasts.filter((t) => t.id !== id) })), bad ? 10000 : 4000);
}
/** Runs an action and shows the reason if it fails. */
export async function attempt<T>(f: () => Promise<T>, ok?: string): Promise<T | undefined> {
  try {
    const r = await f();
    if (ok) toast(ok);
    return r;
  } catch (e) {
    toast((e as Error).message, true);
  }
}

export async function install(id: string, name: string) {
  const say = (text: string) => use.setState((s) => ({ installing: { ...s.installing, [id]: text } }));
  say("Starting");
  await attempt(() => api(`/tools/${id}/install`, "POST"), `${name} is ready`);
  say("");
}

export function setPick(pick: Pick) {
  localStorage.setItem("plinth.pick", JSON.stringify(pick));
  use.setState({ pick });
}

const darkQuery = matchMedia("(prefers-color-scheme: dark)");
export function applyTheme(theme = use.getState().theme) {
  localStorage.setItem("plinth.theme", JSON.stringify(theme));
  use.setState({ theme });
  const dark = theme === "dark" || (theme === "system" && darkQuery.matches);
  document.documentElement.dataset.theme = dark ? "dark" : "light";
  // The bars around the page belong to the phone.
  const phone = window as { PlinthAndroid?: { theme?(dark: boolean): void }; webkit?: { messageHandlers?: { plinth?: { postMessage(m: unknown): void } } } };
  phone.PlinthAndroid?.theme?.(dark);
  phone.webkit?.messageHandlers?.plinth?.postMessage({ theme });
}
darkQuery.addEventListener("change", () => applyTheme());

// ---- keeping up with the engine

type App = { settings: Settings; printers: Printer[]; queue: Job[]; totals: Totals };

async function load() {
  const s = await api<{ app: App; designs: Design[]; live: Record<string, Live>; tools: Tool[]; connecting: Connecting[]; views: string[]; computer: string; version: string; release: Release | null; installs: boolean }>("/state");
  use.setState({ ...s.app, designs: Object.fromEntries(s.designs.map((d) => [d.id, d])), live: s.live, tools: s.tools, connecting: Object.fromEntries(s.connecting.map((c) => [c.id, c])), views: s.views, computer: s.computer, version: s.version, release: s.release, installs: s.installs, link: "open", sending: {}, installing: {}, choices: {}, fetching: false, activeScans: {} });
  // After an update the engine is a newer one than this page was made for.
  if (loaded && loaded !== s.version) location.reload();
  loaded = s.version;
  void takeAsked();
}
let loaded = "";

/** A prompt that came with a link from the gallery goes into the composer, in the window on the computer. */
async function takeAsked() {
  if (home?.shell !== "desktop") return;
  const { prompt } = await api<{ prompt: string | null }>("/asked", "POST");
  if (!prompt) return;
  use.setState({ view: { name: "studio" }, remix: false, draft: prompt });
  focusComposer();
}

export async function loadProviders(refresh = false) {
  if (refresh) use.setState({ providers: null });
  takeProviders(await api<Provider[]>(`/providers${refresh ? "?refresh=1" : ""}`));
}
function takeProviders(providers: Provider[]) {
  const { pick } = use.getState();
  const ready = providers.filter((p) => p.ready);
  const valid = pick && ready.some((p) => p.id === pick.provider && p.models.some((m) => m.id === pick.model));
  const first = ready[0]?.models[0];
  use.setState({ providers });
  if (!valid && first) setPick({ provider: ready[0].id, model: first.id, effort: first.defaultEffort });
}

export async function loadChoices(machine: string) {
  if (use.getState().choices[machine]) return;
  const c = await api<Choices>(`/choices?machine=${encodeURIComponent(machine)}`);
  use.setState((s) => ({ choices: { ...s.choices, [machine]: c } }));
}

let socket: WebSocket | null = null;
let retry = 0;

export function connect() {
  if (!home) return;
  const last = socket;
  socket = null;
  last?.close();
  const ws = new WebSocket(`${home.base.replace(/^http/, "ws")}/api/events?token=${home.token}`);
  socket = ws;
  // Load after the stream is open, so no change can fall between the two.
  ws.onopen = () => {
    retry = 0;
    load().then(() => loadProviders()).catch(() => ws.close());
  };
  ws.onmessage = (m) => on(JSON.parse(m.data));
  ws.onclose = () => {
    if (socket !== ws) return;
    // The browser hides why a socket was refused; asking once over HTTP tells "not paired" from "not running".
    use.setState((s) => ({ link: s.link === "open" ? "lost" : s.link, misses: s.misses + 1 }));
    api("/pairing").catch(() => {});
    setTimeout(() => socket === ws && connect(), Math.min(8000, 500 * 2 ** retry++));
  };
}
document.addEventListener("visibilitychange", () => {
  if (document.hidden) return void (hiddenAt = Date.now());
  // After a sleep the line can be dead without the browser knowing it, so a new one is made.
  if (socket?.readyState !== WebSocket.OPEN || Date.now() - hiddenAt > 30_000) connect();
});
let hiddenAt = 0;

function on(e: { type: string; data: any }) {
  const d = e.data;
  switch (e.type) {
    case "app":
      return use.setState(d as App);
    case "design":
      return use.setState((s) => {
        // What the AI wrote is only shown while it writes.
        const over = Object.keys(s.stream).filter((k) => (d as Design).versions.some((v) => k === `${d.id}/${v.n}` && v.stages[0].state !== "running"));
        return { designs: { ...s.designs, [d.id]: d }, ...(over.length && { stream: Object.fromEntries(Object.entries(s.stream).filter(([k]) => !over.includes(k))) }) };
      });
    case "removed":
      return use.setState((s) => {
        const { [d as string]: _, ...designs } = s.designs;
        const activeScans = Object.fromEntries(Object.entries(s.activeScans).filter(([, x]) => x.designId !== d));
        return { designs, activeScans, view: s.view.name === "studio" && s.view.design === d ? { name: "studio" } : s.view };
      });
    case "scanProgress":
      return use.setState((s) => {
        const next = d as ScanProgressEvent, was = s.activeScans[next.id];
        const same = was && was.runId === next.runId;
        if (same && next.seq <= was.seq) return s;
        // Within one run the bar never goes back.
        return { activeScans: { ...s.activeScans, [next.id]: { ...next, percent: same ? Math.max(was.percent, next.percent) : next.percent, previewRevision: next.previewRevision ?? (same ? was.previewRevision : null) } } };
      });
    case "live":
      return use.setState((s) => ({ live: { ...s.live, [d.id]: d.live } }));
    case "sending":
      return use.setState((s) => ({ sending: { ...s.sending, [d.id]: d.sent } }));
    case "stream": {
      const k = `${d.design}/${d.version}`;
      return use.setState((s) => ({ stream: { ...s.stream, [k]: ((s.stream[k] ?? "") + d.text).slice(-6000) } }));
    }
    case "install":
      return use.setState((s) => ({ installing: { ...s.installing, [d.id]: d.text } }));
    case "connect":
      return use.setState((s) => {
        const { [d.id as string]: _, ...connecting } = s.connecting;
        return { connecting: d.done ? connecting : { ...connecting, [d.id]: d } };
      });
    case "providers":
      return takeProviders(d);
    case "tools":
      return use.setState({ tools: d, choices: {} });
    case "finished":
      return toast(d.state === "done" ? `${d.title} finished printing on ${d.printer}` : `${d.title} stopped on ${d.printer}`, d.state === "failed");
    case "approve":
      // Someone looking at it already sees the question.
      return void (use.getState().view.name === "studio" && (use.getState().view as { design?: string }).design === d.id ? 0 : toast(`${d.title} is ready for you to approve`));
    case "fetching":
      return use.setState({ fetching: true });
    case "caught":
      use.setState({ fetching: false });
      // Only the window whose browser caught it jumps there; a phone just sees it appear.
      if ((home?.shell ?? "") !== "desktop") return;
      if (d.error) return toast(d.error, true);
      if (d.ids.length > 1) toast(`${d.ids.length} models from that file. Each is its own design.`);
      return use.setState({ view: { name: "studio", design: d.ids[0] }, page: null, remix: false });
    case "asked":
      return void takeAsked().catch(() => {});
    case "release":
      return use.setState({ release: d });
    case "updating":
      if (d.error) toast(d.error, true);
      return use.setState({ updating: d });
    case "lookout":
      return toast(`${d.title} on ${d.printer}: ${d.problem} ${d.paused ? "Plinth paused it. Have a look, then carry on or stop it." : "Have a look."}`, true);
    case "trouble":
      return toast(d as string, true);
    case "reload":
      return void load();
  }
}

/** Sends a file and says how far it is, because over Wi-Fi a large model takes a while. */
function upload<T>(path: string, form: FormData) {
  return new Promise<T>((ok, no) => {
    const r = new XMLHttpRequest();
    r.open("POST", `${home?.base}/api${path}`);
    r.setRequestHeader("Authorization", `Bearer ${home?.token}`);
    r.responseType = "json";
    r.upload.onprogress = (e) => e.lengthComputable && use.setState({ uploading: e.loaded / e.total });
    r.onload = () => (r.status < 400 ? ok(r.response) : no(new Error(r.response?.error ?? "That did not work")));
    r.onerror = () => no(new Error("Can't reach Plinth on your computer"));
    r.onloadend = () => use.setState({ uploading: null });
    use.setState({ uploading: 0 });
    r.send(form);
  });
}

/** Dropped, pasted or picked files: pictures go to the composer, models go through the checks. */
export async function takeFiles(files: File[]) {
  for (const f of files) {
    if (f.type.startsWith("image/")) {
      const data = await new Promise<string>((ok, no) => {
        const r = new FileReader();
        r.onload = () => ok(r.result as string);
        r.onerror = () => no(r.error);
        r.readAsDataURL(f);
      });
      use.setState((s) => ({ images: [...s.images, data].slice(0, 8) }));
      const v = use.getState().view;
      if (v.name !== "studio") go({ name: "studio" });
      focusComposer();
    } else if (/\.zip$/i.test(f.name) && (await isScanBundle(f))) {
      // A scan goes through its own door, which checks it as a scan.
      use.setState({ scanOpen: true, scanFile: f });
    } else if (/\.(stl|obj|3mf|zip)$/i.test(f.name)) {
      const form = new FormData();
      const { pick } = use.getState();
      if (pick) form.append("pick", JSON.stringify(pick));
      form.append("file", f);
      const r = await attempt(() => upload<{ ids: string[] }>("/import", form));
      if (r && r.ids.length > 1) toast(`${r.ids.length} models from that file. Each is its own design.`);
      if (r) go({ name: "studio", design: r.ids[0] });
    } else toast(`${f.name} can't be used. Drop an STL, OBJ or 3MF model, a zip with one, or a picture.`, true);
  }
}

/** The version to show as a picture: the newest one that has a model. */
export const pictured = (d: Design): Version => [...d.versions].sort((a, b) => b.n - a.n).find((v) => v.stages[0].state === "passed") ?? newest(d);
export const newest = (d: Design): Version => d.versions.reduce((a, b) => (b.n > a.n ? b : a));
/** One word for a version that needs the person. */
export const wants = (v: Version) => (v.status === "approve" ? "Ready to approve" : v.status === "review" ? "Needs a look" : null);
export const busy = (j: Job) => j.state === "printing" || j.state === "sending";
