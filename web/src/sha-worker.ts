import { hashBlob } from "./lib/sha256";

export type Hashed = { done: number } | { hash: string } | { error: string };

/** Hashes a scan away from the page, so the progress keeps moving while a large one is checked. */
onmessage = async (e: MessageEvent<Blob>) => {
  const say = (m: Hashed) => (postMessage as (m: Hashed) => void)(m);
  try {
    say({ hash: await hashBlob(e.data, (done) => say({ done })) });
  } catch (x) {
    say({ error: String(x) });
  }
};
