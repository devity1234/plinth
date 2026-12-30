// audit_heatmap.bin, version 1: an 80 byte header, a float per triangle corner in mm, then a byte of flags per corner.
// The corners are in the order of the triangles in model.stl.

export type Metric = "absolute" | "signed" | "clearance_error";
export type Heatmap = { metric: Metric; triangles: number; corners: number; modelSha: string; referenceSha: string; values: Float32Array; flags: Uint8Array };

export const FLAG = { observed: 1, synthetic: 2, unknown: 4, outside: 8 };
const METRICS: Metric[] = ["absolute", "signed", "clearance_error"];

export type Band = { to: number; colour: string; label: string };
export const BANDS: Band[] = [
  { to: 0.25, colour: "#10b981", label: "≤ 0.25" },
  { to: 0.6, colour: "#f59e0b", label: "0.25–0.6" },
  { to: 1.5, colour: "#f97316", label: "0.6–1.5" },
  { to: Infinity, colour: "#ef4444", label: "> 1.5" },
];
/** For signed values: the model under the scan, or a gap tighter than asked. */
export const UNDER: Band[] = [BANDS[0], { to: 0.6, colour: "#22d3ee", label: "0.25–0.6" }, { to: 1.5, colour: "#3b82f6", label: "0.6–1.5" }, { to: Infinity, colour: "#8b5cf6", label: "> 1.5" }];
export const UNKNOWN = "#64748b";
export const SYNTHETIC = "#6366f1";
/** Surface of a part that does not have to fit anything. */
export const OUTSIDE = "#cbd5e1";

/** The colour of one deviation. */
export function colourOf(mm: number, metric: Metric): string {
  const bands = metric !== "absolute" && mm < 0 ? UNDER : BANDS, far = Math.abs(mm);
  return bands.find((b) => far <= b.to)!.colour;
}

const hex = (b: ArrayBuffer, from: number) => Array.from(new Uint8Array(b, from, 32), (x) => x.toString(16).padStart(2, "0")).join("");

export function parseHeatmap(buffer: ArrayBuffer): Heatmap {
  const bad = () => new Error("The heatmap file is damaged");
  if (buffer.byteLength < 80) throw bad();
  const v = new DataView(buffer);
  if (v.getUint32(0, false) !== 0x504c4841) throw bad();
  if (v.getUint16(4, true) !== 1) throw new Error("The heatmap is from a newer Plinth");
  const metric = METRICS[v.getUint16(6, true)], triangles = v.getUint32(8, true), corners = v.getUint32(12, true);
  if (!metric || corners !== triangles * 3 || buffer.byteLength !== 80 + corners * 5) throw bad();
  // The file is little endian, as every device that can show this is.
  return { metric, triangles, corners, modelSha: hex(buffer, 16), referenceSha: hex(buffer, 48), values: new Float32Array(buffer, 80, corners), flags: new Uint8Array(buffer, 80 + corners * 4, corners) };
}
