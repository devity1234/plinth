import { form, talkOf, type Request, type Shelf } from "../src/lib/gallery";
import { BASE, by, card, copy, el, reveal, shelf, since } from "./common";

const search = by<HTMLInputElement>("search"), order = by<HTMLSelectElement>("order"), note = by("note");
/** Whether Plinth can take a prompt from a link. */
let makes = false;
let all: Shelf | null = null, tab: "things" | "wishes" = location.hash === "#requests" ? "wishes" : "things";

function wish(r: Request) {
  const said = `${r.title}. ${r.text}`, made = r.made.flatMap((n) => all!.posts.filter((p) => p.n === n));
  return el("li", {},
    el("div", {}, el("h3", {}, r.title), el("p", { className: "soft" }, r.text),
      el("p", { className: "small soft" }, el("a", { href: talkOf(r.n) }, `Number ${r.n}, from ${r.author}`), r.likes ? `, ♥ ${r.likes.toLocaleString("en")}` : "", ...made.flatMap((p) => [". Made: ", el("a", { href: `${BASE}gallery/${p.n}/` }, p.title)]))),
    makes ? el("a", { className: "button plain", href: `plinth://make?prompt=${encodeURIComponent(said)}` }, "Make this in Plinth")
      : el("button", { type: "button", className: "button plain", onclick: (e) => void copy(e.currentTarget as HTMLButtonElement, said) }, "Copy as a prompt"));
}

function draw() {
  for (const t of ["things", "wishes"] as const) {
    by(t).hidden = t !== tab;
    by(`t-${t}`).setAttribute("aria-selected", String(t === tab));
  }
  if (!all) return;
  const q = search.value.trim().toLowerCase(), hit = (...s: string[]) => s.some((x) => x.toLowerCase().includes(q));
  const k = order.value as "at" | "likes" | "minutes";
  const sorted = <T extends { likes: number; at: string }>(l: T[]) => l.sort((a, b) => (k === "likes" ? b.likes - a.likes : 0) || b.at.localeCompare(a.at));
  const posts = sorted(all.posts.filter((p) => hit(p.title, p.prompt, p.author)));
  if (k === "minutes") posts.sort((a, b) => a.minutes - b.minutes);
  const wishes = sorted(all.requests.filter((r) => hit(r.title, r.text)));
  by("shelf").replaceChildren(...posts.map(card));
  by("list").replaceChildren(...wishes.map(wish));
  const n = tab === "things" ? posts.length : wishes.length;
  by("list").hidden = !wishes.length;
  note.hidden = n > 0;
  if (!n) note.replaceChildren(q ? `Nothing here has "${search.value.trim()}" in it.` : tab === "things" ? "The first designs are being checked and will be here soon. Until then, ask for something you would like to see. " : "Nobody is waiting for anything right now. ", ...(!q ? [el("a", { href: form("request") }, "Ask for something")] : []));
}

search.oninput = order.onchange = draw;
for (const t of ["things", "wishes"] as const) by(`t-${t}`).onclick = () => { tab = t; history.replaceState(null, "", t === "wishes" ? "#requests" : location.pathname); draw(); };
void reveal();
void since("0.5.0").then((yes) => { makes = yes; draw(); });
shelf().then((s) => { all = s; draw(); }, () => (note.textContent = "The gallery did not load. Try again in a moment."));
draw();
