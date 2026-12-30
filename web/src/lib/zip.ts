// Just enough of ZIP to read a scan's own description before it is sent. The engine checks the archive properly.

const MANIFEST = "scan.json";
const LIMIT = 4 << 20;

type Entry = { method: number; size: number; packed: number; at: number };

const view = async (b: Blob) => new DataView(await b.arrayBuffer());

async function find(file: Blob, name: string): Promise<Entry | null> {
  // The list of files is at the end, behind at most 64 KiB of comment.
  const tail = await view(file.slice(Math.max(0, file.size - 65557)));
  let end = tail.byteLength - 22;
  while (end >= 0 && tail.getUint32(end, true) !== 0x06054b50) end--;
  if (end < 0) throw new Error("This is not a zip file");
  const count = tail.getUint16(end + 10, true), length = tail.getUint32(end + 12, true), start = tail.getUint32(end + 16, true);
  if (count > 6149 || length > 2 << 20 || start + length > file.size) throw new Error("This zip is too large or damaged to be a scan");
  const list = await view(file.slice(start, start + length));
  const text = new TextDecoder();
  for (let i = 0, o = 0; i < count && o + 46 <= list.byteLength; i++) {
    if (list.getUint32(o, true) !== 0x02014b50) throw new Error("This zip is damaged");
    const n = list.getUint16(o + 28, true);
    if (o + 46 + n > list.byteLength) break;
    if (text.decode(new Uint8Array(list.buffer, o + 46, n)) === name) return { method: list.getUint16(o + 10, true), packed: list.getUint32(o + 20, true), size: list.getUint32(o + 24, true), at: list.getUint32(o + 42, true) };
    o += 46 + n + list.getUint16(o + 30, true) + list.getUint16(o + 32, true);
  }
  return null;
}

/** Whether a dropped zip is a scan and not a zip with a model in it. */
export async function isScanBundle(file: Blob): Promise<boolean> {
  return !!(await find(file, MANIFEST).catch(() => null));
}

/** The text of the scan.json in a bundle. */
export async function manifestText(file: Blob): Promise<string> {
  const e = await find(file, MANIFEST);
  if (!e) throw new Error("This zip has no scan.json, so it is not a scan. Export it from the scanner again.");
  if (e.size > LIMIT || e.packed > LIMIT) throw new Error("The scan.json in this bundle is too large");
  const head = await view(file.slice(e.at, e.at + 30));
  if (head.byteLength < 30 || head.getUint32(0, true) !== 0x04034b50) throw new Error("This zip is damaged");
  const from = e.at + 30 + head.getUint16(26, true) + head.getUint16(28, true);
  const packed = file.slice(from, from + e.packed);
  if (e.method === 0) return packed.text();
  if (e.method !== 8) throw new Error("This zip is packed in a way Plinth can't read");
  if (typeof DecompressionStream === "undefined") throw new Error("This browser is too old to read the scan. Update it and try again.");
  const reader = packed.stream().pipeThrough(new DecompressionStream("deflate-raw")).getReader();
  const text = new TextDecoder();
  let out = "", size = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) return out + text.decode();
    // What the zip says about its size is not to be trusted.
    if ((size += value.length) > LIMIT) {
      await reader.cancel();
      throw new Error("The scan.json in this bundle is too large");
    }
    out += text.decode(value, { stream: true });
  }
}
