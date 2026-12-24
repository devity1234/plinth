import { STLLoader } from "three/addons/loaders/STLLoader.js";
import { toCreasedNormals } from "three/addons/utils/BufferGeometryUtils.js";

export type Ready = { position: Float32Array; normal: Float32Array } | { error: string };

/** Reads a model and works out its shading away from the page, so a detailed one doesn't freeze the window. */
onmessage = async (e: MessageEvent<string>) => {
  const answer = (r: Ready, move: Transferable[] = []) => (postMessage as (m: Ready, t: Transferable[]) => void)(r, move);
  try {
    const r = await fetch(e.data);
    if (!r.ok) throw new Error(`${r.status}`);
    let g = new STLLoader().parse(await r.arrayBuffer());
    g.deleteAttribute("normal");
    g = toCreasedNormals(g, 0.6);
    g.computeBoundingBox();
    const b = g.boundingBox!;
    // Centred, standing on the plate.
    g.translate(-(b.min.x + b.max.x) / 2, -(b.min.y + b.max.y) / 2, -b.min.z);
    const position = g.attributes.position.array as Float32Array, normal = g.attributes.normal.array as Float32Array;
    answer({ position, normal }, [position.buffer, normal.buffer]);
  } catch (x) {
    answer({ error: String(x) });
  }
};
