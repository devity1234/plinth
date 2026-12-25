import { REPO } from "../src/lib/gallery";
import type { Scene } from "../src/studio-scene";
import { BASE, by, card, copy, el, shelf } from "./common";

// ------------------------------------------------ the print on the first screen

/** Prompts that were really given to Plinth, and what the slicer made of the result. */
const PRINTS: { file: string; name: string; prompt: string; colour: string; two?: true }[] = [
  { file: "organiser", name: "Desk organiser", prompt: "A desk organiser made of honeycomb cells in different heights for pens, clips and sticky notes", colour: "#E39A1F" },
  { file: "coaster", name: "Coaster", prompt: "A round drink coaster with a bee on it", colour: "#2F6FDE", two: true },
  { file: "stand", name: "Phone stand", prompt: "A phone stand for my iPhone 16 Pro Max with a slot for the charging cable", colour: "#1F9D6B" },
  { file: "pot", name: "Plant pot", prompt: "A pot for a small succulent that looks like a low-poly mountain, with a drip tray", colour: "#D8412F" },
];
const SPOOLS = [["#E39A1F", "Yellow"], ["#D8412F", "Red"], ["#2F6FDE", "Blue"], ["#1F9D6B", "Green"], ["#F2F3F3", "White"]];
const stage = by("stage"), at = by<HTMLInputElement>("at"), prompt = by("prompt"), layer = by("layer");
const calm = matchMedia("(prefers-reduced-motion: reduce)").matches;
let scene: Scene | null = null, now = 0, playing = false, seen = true, turn = 0;
/** The lines on the plate, and whether they were sliced for two spools. */
let lines = { url: "", two: false }, filament = "";

function paint(hex: string) {
  filament = hex;
  document.documentElement.style.setProperty("--filament", hex);
  scene?.setColour(hex);
  for (const i of by("spools").querySelectorAll("input")) i.checked = i.value === hex;
}
/** The second spool stands out from the first one. */
const spools = () => (lines.two ? [filament, filament === "#F2F3F3" ? "#2A2F33" : "#F2F3F3"] : null);
const run = () => scene?.setMoment({ live: false, at: now, playing: playing && seen });

async function type(text: string, mine: number) {
  if (calm) return void (prompt.textContent = text);
  prompt.classList.add("typing");
  for (let i = 1; i <= text.length && mine === turn; i++) {
    prompt.textContent = text.slice(0, i);
    await new Promise((r) => setTimeout(r, 16));
  }
  if (mine === turn) prompt.classList.remove("typing");
}

async function show(p: (typeof PRINTS)[number], typed = true) {
  const mine = ++turn;
  for (const b of by("picks").children) b.setAttribute("aria-pressed", String(b.textContent === p.name));
  paint(p.colour);
  playing = false;
  const [body] = await Promise.all([
    fetch(`${BASE}prints/${p.file}.bin.gz`).then((r) => new Response(r.body!.pipeThrough(new DecompressionStream("gzip"))).blob()),
    typed ? type(p.prompt, mine) : (prompt.textContent = p.prompt),
  ]);
  if (mine !== turn || !scene) return;
  URL.revokeObjectURL(lines.url);
  lines = { url: URL.createObjectURL(body), two: !!p.two };
  now = 0;
  await scene.loadPrint(lines.url, spools());
  if (mine !== turn) return;
  // Someone who doesn't want motion gets the finished print, and can still move through it.
  [now, playing] = calm ? [1, false] : [0, true];
  run();
}

by("spools").append(...SPOOLS.map(([hex, name]) => el("label", { title: name }, el("input", { type: "radio", name: "spool", value: hex, ariaLabel: name, onchange: () => { paint(hex); if (lines.two) void scene?.loadPrint(lines.url, spools()).then(run); } }), el("i", { style: `--c:${hex}` }))));
by("picks").append(...PRINTS.map((p) => el("button", { type: "button", onclick: () => void show(p) }, p.name)));
at.oninput = () => { playing = false; now = +at.value / 1000; run(); };

async function start() {
  const { Scene } = await import("../src/studio-scene");
  scene = new Scene(stage);
  // On a wide screen the prompt lies over the view, so the plate moves up into what is left.
  const wide = matchMedia("(min-width: 861px)"), lift = () => scene!.setLift(wide.matches ? by("maker").offsetHeight + 24 : 0);
  lift();
  wide.addEventListener("change", lift);
  // Scrolling belongs to the page here, not to the 3D view.
  stage.addEventListener("wheel", (e) => e.stopPropagation(), { capture: true });
  scene.onPlay = (f, l, layers) => {
    now = f;
    at.value = String(Math.round(f * 1000));
    at.style.setProperty("--fill", `${f * 100}%`);
    layer.textContent = f >= 1 ? "Finished" : `Layer ${l} of ${layers}`;
  };
  // Nothing is drawn while it is scrolled away.
  new IntersectionObserver(([e]) => { seen = e.isIntersecting; run(); }).observe(stage);
  matchMedia("(prefers-color-scheme: dark)").addEventListener("change", () => scene!.theme());
  await show(PRINTS[0], false);
}
paint(PRINTS[0].colour);
// Without 3D the page still says everything; only the picture is missing.
start().catch(() => { by("run").hidden = by("picks").hidden = true; stage.append(el("img", { className: "still", src: `${BASE}pictures/still.webp`, alt: "" })); });

// ------------------------------------------------ gallery and downloads

// The section only shows once there is something in it.
shelf().then((s) => {
  by("newest").append(...s.posts.sort((a, b) => b.at.localeCompare(a.at)).slice(0, 4).map(card));
  by("made").hidden = !s.posts.length;
}, () => {});

const os = (() => {
  const u = navigator.userAgent;
  if (/android/i.test(u)) return "android";
  // An iPad says it is a Mac, but no Mac has a touch screen.
  if (/iphone|ipad/i.test(u) || (/mac/i.test(u) && navigator.maxTouchPoints > 1)) return "ios";
  if (/windows/i.test(u)) return "windows";
  if (/mac/i.test(u)) return "mac";
  if (/fedora/i.test(u)) return "fedora";
  return /ubuntu|debian|mint/i.test(u) ? "linux" : /linux/i.test(u) ? "otherlinux" : "";
})();
const NAMES: Record<string, string> = { windows: "Windows", mac: "Mac", linux: "Ubuntu", android: "Android" };
const link = (file: string) => `${REPO}/releases/latest/download/${file}`;
for (const a of document.querySelectorAll<HTMLAnchorElement>("[data-file]")) a.href = link(a.dataset.file!);
const mine = document.querySelector<HTMLElement>(`[data-os="${os}"]`);
if (mine) {
  mine.classList.add("yours");
  by("files").prepend(mine);
}
// iPhones, Fedora and unknown systems need a word of explanation first, so there the button leads to the list.
if (NAMES[os]) Object.assign(by("get"), { textContent: `Download for ${NAMES[os]}`, href: mine!.querySelector<HTMLAnchorElement>("[data-file]")!.href });
else by("others").hidden = true;
by<HTMLButtonElement>("copy").onclick = (e) => void copy(e.currentTarget as HTMLButtonElement, by("line").textContent!);
fetch(`${BASE}release.json`).then((r) => r.json()).then((r: { version: string; sizes: Record<string, number> }) => {
  by("version").textContent = `Version ${r.version}. Every app was installed and opened on its own system first, the phone apps on simulated phones.`;
  for (const a of document.querySelectorAll<HTMLAnchorElement>("#files [data-file]")) {
    const size = r.sizes[a.dataset.file!];
    if (size) a.append(` (${size < 1e6 ? "under 1" : Math.round(size / 1e6)} MB)`);
  }
}).catch(() => {});
