import type { Post, Shelf } from "../src/lib/gallery";

export const BASE = import.meta.env.BASE_URL;
export const by = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;
export const shelf = async (): Promise<Shelf> => {
  const r = await fetch(`${BASE}gallery.json`);
  if (!r.ok) throw new Error("no gallery");
  return r.json();
};

/** Makes an element. Words from other people only ever go in as text. */
export function el<K extends keyof HTMLElementTagNameMap>(tag: K, set: Partial<Omit<HTMLElementTagNameMap[K], "style">> & { style?: string } = {}, ...inside: (Node | string)[]) {
  const e = document.createElement(tag), { style, ...rest } = set;
  if (style) e.style.cssText = style;
  Object.assign(e, rest);
  e.append(...inside);
  return e;
}

export const card = (p: Post) =>
  el("li", {}, el("a", { href: `${BASE}gallery/${p.n}/` },
    el("span", { className: "frame" }, el("img", { src: `${BASE}gallery/${p.n}/picture.webp`, alt: p.title, loading: "lazy", width: 500, height: 500 })),
    el("q", {}, p.prompt),
    el("span", { className: "by" }, el("span", {}, `${p.title}, by ${p.author}`), ...(p.likes ? [el("span", { ariaLabel: `${p.likes} likes` }, `♥ ${p.likes.toLocaleString("en")}`)] : [])),
  ));

export const release: Promise<{ version: string; sizes: Record<string, number> }> = fetch(`${BASE}release.json`).then((r) => r.json());
release.catch(() => {});
/** Whether the newest release can do something that came with this version. */
export const since = (v: string) => release.then((r) => r.version.localeCompare(v, "en", { numeric: true }) >= 0, () => false);
/** Shows what is marked with data-from once that version is out, so the site never promises what nobody can download. */
export async function reveal() {
  for (const e of document.querySelectorAll<HTMLElement>("[data-from]")) e.hidden = !(await since(e.dataset.from!));
}

export async function copy(b: HTMLButtonElement, text: string) {
  const was = b.textContent;
  await navigator.clipboard.writeText(text);
  b.textContent = "Copied";
  setTimeout(() => (b.textContent = was), 1600);
}
