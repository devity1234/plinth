import { create } from "zustand";
import { useShallow } from "zustand/react/shallow";
import type { Choices, Connecting, Design, Job, Live, Page, Pick, Printer, Provider, Settings, Tool, Version } from "./types";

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
  home = { base: u.origin, token };
  localStorage.setItem(KEY, JSON.stringify(home));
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

/** False on a phone or another computer, where a sign-in page could not reach Plinth. */
export const onThisComputer = () => /^https?:\/\/(127\.0\.0\.1|localhost)\b/.test(home?.base ?? "");

export const fileUrl = (d: string, n: number, name: string, extra = "") => `${home?.base}/api/files/${d}/${n}/${name}?token=${home?.token}${extra}`;
/** Changes whenever a version is sliced again, so the browser never shows a file from before. */
const cut = (v: Version) => `&a=${v.attempt}-${v.slice?.minutes}-${v.slice?.grams}-${v.slice?.layers}`;
/** The model, or one plate of a model in parts. */
export const modelUrl = (d: Design, v: Version, plate?: number | null) => (plate ? fileUrl(d.id, v.n, `plates/${plate}/model.stl`, cut(v)) : fileUrl(d.id, v.n, "model.stl", `&a=${v.attempt}`));
/** The painted areas. Slicing follows every change to them, so its result tells old paint from new. */
export const paintUrl = (d: Design, v: Version, plate?: number | null) => fileUrl(d.id, v.n, plate ? `plates/${plate}/paint.json` : "paint.json", cut(v));
/** The lines of a sliced version, or of whatever a printer is printing right now. */
export const pathUrl = (d: Design, v: Version, plate?: number | null) => `${home?.base}/api/designs/${d.id}/${v.n}/path?token=${home?.token}${cut(v)}${plate ? `&plate=${plate}` : ""}`;
export const printerPathUrl = (printer: string, file: string) => `${home?.base}/api/printers/${printer}/path?token=${home?.token}&f=${encodeURIComponent(file)}`;
export const cameraUrl = (printer: string, tick: number) => `${home?.base}/api/printers/${printer}/camera?token=${home?.token}&t=${tick}`;

// ---- what is on screen

export type View = { name: "studio"; design?: string; version?: number } | { name: "find" } | { name: "queue" } | { name: "library" } | { name: "printers" } | { name: "settings" };
export type Toast = { id: number; text: string; bad?: boolean };
export type Theme = "system" | "light" | "dark";

type State = {
  link: "connecting" | "open" | "lost" | "unpaired";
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
  /** The printer whose plate has to be checked right now. */
  asking: string | null;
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
  asking: null,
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
  setTimeout(() => use.setState((s) => ({ toasts: s.toasts.filter((t) => t.id !== id) })), bad ? 8000 : 4000);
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

type App = { settings: Settings; printers: Printer[]; queue: Job[] };

async function load() {
  const s = await api<{ app: App; designs: Design[]; live: Record<string, Live>; tools: Tool[]; connecting: Connecting[]; views: string[]; computer: string }>("/state");
  use.setState({ ...s.app, designs: Object.fromEntries(s.designs.map((d) => [d.id, d])), live: s.live, tools: s.tools, connecting: Object.fromEntries(s.connecting.map((c) => [c.id, c])), views: s.views, computer: s.computer, link: "open" });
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
    load().then(async () => { if (!use.getState().providers) await loadProviders(); }).catch(() => ws.close());
  };
  ws.onmessage = (m) => on(JSON.parse(m.data));
  ws.onclose = () => {
    if (socket !== ws) return;
    // The browser hides why a socket was refused; asking once over HTTP tells "not paired" from "not running".
    if (use.getState().link !== "unpaired") use.setState({ link: use.getState().link === "open" ? "lost" : use.getState().link });
    api("/pairing").catch(() => {});
    setTimeout(() => socket === ws && connect(), Math.min(8000, 500 * 2 ** retry++));
  };
}
document.addEventListener("visibilitychange", () => {
  if (!document.hidden && socket?.readyState !== WebSocket.OPEN) connect();
});

function on(e: { type: string; data: any }) {
  const d = e.data;
  switch (e.type) {
    case "app":
      return use.setState(d as App);
    case "design":
      return use.setState((s) => ({ designs: { ...s.designs, [d.id]: d } }));
    case "removed":
      return use.setState((s) => {
        const { [d as string]: _, ...designs } = s.designs;
        return { designs, view: s.view.name === "studio" && s.view.design === d ? { name: "studio" } : s.view };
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
    case "reload":
      return void load();
  }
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
    } else if (/\.(stl|obj|3mf)$/i.test(f.name)) {
      const form = new FormData();
      const { pick } = use.getState();
      if (pick) form.append("pick", JSON.stringify(pick));
      form.append("file", f);
      const r = await attempt(() => api<{ ids: string[] }>("/import", "POST", form));
      if (r && r.ids.length > 1) toast(`${r.ids.length} models from that file. Each is its own design.`);
      if (r) go({ name: "studio", design: r.ids[0] });
    } else toast(`${f.name} can't be used. Drop an STL, OBJ or 3MF model, or a picture.`, true);
  }
}

/** The version to show as a picture: the newest one that has a model. */
export const pictured = (d: Design): Version => [...d.versions].sort((a, b) => b.n - a.n).find((v) => v.stages[0].state === "passed") ?? newest(d);
export const newest = (d: Design): Version => d.versions.reduce((a, b) => (b.n > a.n ? b : a));
/** One word for a version that needs the person. */
export const wants = (v: Version) => (v.status === "approve" ? "Ready to approve" : v.status === "review" ? "Needs a look" : null);
export const busy = (j: Job) => j.state === "printing" || j.state === "sending";
