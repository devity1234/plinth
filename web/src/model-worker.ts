import { STLLoader } from "three/addons/loaders/STLLoader.js";
import { toCreasedNormals } from "three/addons/utils/BufferGeometryUtils.js";
import { sha256Hex } from "./lib/sha256";

export type Ask = {
  url: string;
  /** For the files that take the key in a header only. */
  headers?: Record<string, string>;
  /** Where another model was moved to, so both stay where they were to each other. */
  offset?: [number, number, number];
  /** Also say what the file is, to match a heatmap to it. */
  digest?: boolean;
};
export type Ready = { position: Float32Array; normal: Float32Array; offset: [number, number, number]; sha256: string | null } | { error: string };

/** Reads a model and works out its shading away from the page, so a detailed one doesn't freeze the window. */
onmessage = async (e: MessageEvent<Ask>) => {
  const answer = (r: Ready, move: Transferable[] = []) => (postMessage as (m: Ready, t: Transferable[]) => void)(r, move);
  try {
    const r = await fetch(e.data.url, { headers: e.data.headers });
    if (!r.ok) throw new Error(`${r.status}`);
    const file = await r.arrayBuffer();
    const sha256 = e.data.digest ? await sha256Hex(file) : null;
    let g = new STLLoader().parse(file);
    g.deleteAttribute("normal");
    // Keeps every corner in the order of the file, which the heatmap counts on.
    g = toCreasedNormals(g, 0.6);
    g.computeBoundingBox();
    const b = g.boundingBox!;
    // Centred, standing on the plate.
    const offset = e.data.offset ?? [-(b.min.x + b.max.x) / 2, -(b.min.y + b.max.y) / 2, -b.min.z];
    g.translate(...offset);
    const position = g.attributes.position.array as Float32Array, normal = g.attributes.normal.array as Float32Array;
    answer({ position, normal, offset, sha256 }, [position.buffer, normal.buffer]);
  } catch (x) {
    answer({ error: String(x) });
  }
};
