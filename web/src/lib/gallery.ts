import { useEffect, useState } from "react";

/** Plinth's website. The gallery is a part of it, so both show the same things. */
export const SITE = "https://devity1234.github.io/plinth";
export const REPO = "https://github.com/devity1234/plinth";

export type Post = { n: number; title: string; prompt: string; about: string; author: string; ai: string; engine: string; size: [number, number, number]; colours: string[]; material: string; minutes: number; grams: number; likes: number; at: string; remixOf: string };
export type Request = { n: number; title: string; text: string; author: string; likes: number; at: string; made: number[] };
export type Shelf = { posts: Post[]; requests: Request[] };

export const pictureOf = (p: Post) => `${SITE}/gallery/${p.n}/picture.webp`;
export const pageOf = (p: Post) => `${SITE}/gallery/${p.n}/`;
/** Where likes and comments are: everything in the gallery began as an entry on GitHub. */
export const talkOf = (n: number) => `${REPO}/issues/${n}`;

/** A form on GitHub, filled in as far as Plinth can. */
export const form = (template: string, fields: Record<string, string> = {}) => `${REPO}/issues/new?${new URLSearchParams({ template: `${template}.yml`, ...fields })}`;

let kept: { at: number; shelf: Shelf } | null = null;
async function load(): Promise<Shelf> {
  if (kept && Date.now() - kept.at < 5 * 6e4) return kept.shelf;
  const r = await fetch(`${SITE}/gallery.json`, { signal: AbortSignal.timeout(15000) });
  if (!r.ok) throw new Error();
  const shelf = (await r.json()) as Shelf;
  kept = { at: Date.now(), shelf };
  return shelf;
}

/** The gallery as it is online. `again` asks once more after it did not answer. */
export function useShelf() {
  const [shelf, setShelf] = useState<Shelf | null>(kept?.shelf ?? null);
  const [bad, setBad] = useState(false);
  const [turn, setTurn] = useState(0);
  useEffect(() => {
    let here = true;
    setBad(false);
    load().then((s) => here && setShelf(s), () => here && setBad(true));
    return () => { here = false; };
  }, [turn]);
  return { shelf, bad, again: () => setTurn(turn + 1) };
}
