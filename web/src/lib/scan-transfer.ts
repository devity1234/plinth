// Sends a scan bundle and follows what the computer makes of it. Nothing here may import the store:
// the upload page runs on a one-time link and must never touch the pairing key.
import { sha256Hex, hashBlob } from "./sha256";
import { manifestText } from "./zip";
import type { Pick, ScanEventType, ScanGoal, ScanMode, ScanProgressEvent } from "./types";

const CHUNK = 8 << 20;
export const MAX_BYTES = 512 << 20;

export type ScanManifest = { schemaVersion: 1; captureId: string; device: { platform: "ios" | "android"; model: string; osVersion: string }; sensors: string[]; mode: ScanMode; buildGoal: ScanGoal; prompt: string };
export type ScanSession = { id: string; captureId: string; token: string; chunkBytes: number; maxBytes: number; /** Set once the computer has the whole bundle. */ receipt?: ScanReceipt };
export type ScanReceipt = { id: string; designId: string; version: number; state?: string };
export type UploadStage = "reading" | "checking" | "connecting" | "sending" | "processing" | "review" | "done" | "failed" | "cancelled";
export type ScanUploadState = {
  stage: UploadStage;
  /** 0 to 100 over the whole run. Sending is the first 15. */
  percent: number;
  phase: string;
  detail: string;
  sent: number;
  total: number;
  receipt?: ScanReceipt;
};
export type UploadOptions = {
  signal?: AbortSignal;
  /** From an earlier try with the same file. A one-time link can only be exchanged once. */
  session?: ScanSession;
  onSession?: (s: ScanSession) => void;
  onManifest?: (m: ScanManifest) => void;
  /** Only a paired computer or phone may say which AI to use. */
  paired?: { pick?: Pick | null; allowCoach?: boolean };
};

export class ScanError extends Error {
  constructor(message: string, public status = 0, public code = "", public retryable = false) {
    super(message);
  }
}

type Body = Record<string, any>;
type Answer = { status: number; body: Body; retryAfter: number };

/** The engine answers with a code; these are the words for it. */
const SAYS: Record<string, string> = {
  UNAUTHORIZED: "This link is not valid any more. Ask for a new one.",
  SESSION_EXPIRED: "This upload has expired. Ask for a new link.",
  SESSION_NOT_FOUND: "The computer no longer has this upload. Ask for a new link.",
  SCAN_LIMIT: "The computer is busy with other scans",
  SIZE_LIMIT: "This scan is too large",
  STORAGE_UNAVAILABLE: "The computer could not save the scan",
  UPLOAD_BUSY: "The last part is still arriving",
  UPLOAD_TIMEOUT: "The connection was too slow",
  OFFSET_CONFLICT: "The computer has different data for this upload",
  CHUNK_DIGEST_MISMATCH: "A part of the file arrived damaged",
  CAPTURE_CONFLICT: "This capture was already sent with other settings",
  INVALID_BUNDLE: "The scan could not be read. Make it again.",
  INVALID_SESSION: "The computer can't use this scan. Update the app that made it.",
  EXPECTED_SCAN_BUNDLE: "That is not a scan bundle",
  SHARE_SCOPE: "This link was made for another kind of scan",
  USDZ_DECODER_REQUIRED: "The computer needs Blender to read this scan. Install it in Plinth's settings.",
  WEB_SCAN_DISABLED: "Web uploads are off, or this isn't the computer Plinth runs on",
  HTTPS_ORIGIN_REQUIRED: "Set the https address for links in Settings first",
  APPROVAL_REQUIRED: "Allow both, and connect an AI, to rebuild this scan",
  INVALID_PROVIDER: "That AI is not ready. Pick another one.",
  REVISION_CONFLICT: "The scan has changed. Look at it again before you approve it.",
  ALREADY_COMMITTED: "The computer already has this scan",
  STALE_AUDIT: "The model changed after it was measured",
};

export function failure(status: number, body: Body): ScanError {
  const code = typeof body.code === "string" ? body.code : "";
  const fallback = status === 401 || status === 403 ? SAYS.UNAUTHORIZED : status === 410 ? SAYS.SESSION_EXPIRED : status === 413 ? SAYS.SIZE_LIMIT : status === 404 ? "This computer does not take scans. Update Plinth on it." : "The computer did not accept the scan";
  // A damaged part is worth sending again; a missing decoder stays missing however often it is asked.
  const retryable = code === "CHUNK_DIGEST_MISMATCH" || (code !== "USDZ_DECODER_REQUIRED" && (body.retryable ?? [0, 408, 425, 429, 500, 502, 503, 504].includes(status)));
  return new ScanError(SAYS[code] ?? (typeof body.error === "string" ? body.error : fallback), status, code, retryable);
}

async function call(url: string, token: string, init: RequestInit = {}): Promise<Answer> {
  let r: Response;
  try {
    r = await fetch(url, { ...init, headers: { ...init.headers, Authorization: `Bearer ${token}` }, cache: "no-store" });
  } catch (e) {
    if (init.signal?.aborted) throw e;
    return { status: 0, body: { error: "Can't reach the computer" }, retryAfter: 0 };
  }
  return { status: r.status, body: await r.json().catch(() => ({})), retryAfter: Number(r.headers.get("Retry-After")) || 0 };
}

const wait = (ms: number, signal?: AbortSignal) =>
  new Promise<void>((ok, no) => {
    if (signal?.aborted) return no(signal.reason);
    const stop = () => { clearTimeout(t); no(signal!.reason); };
    const t = setTimeout(() => { signal?.removeEventListener("abort", stop); ok(); }, ms);
    signal?.addEventListener("abort", stop, { once: true });
  });
/** Longer after every failure, and never two waiting clients in step. */
const backoff = (n: number, retryAfter = 0) => Math.max(retryAfter * 1000, Math.min(15000, 500 * 2 ** n) * (0.5 + Math.random() / 2));

export async function readManifest(file: Blob): Promise<ScanManifest> {
  let m: ScanManifest;
  try {
    m = JSON.parse(await manifestText(file));
  } catch (e) {
    throw e instanceof SyntaxError ? new ScanError("The scan.json in this bundle can't be read") : e;
  }
  if (m?.schemaVersion !== 1) throw new ScanError("This scan was made for another version of Plinth");
  if (!/^[a-f0-9]{32}$/.test(m.captureId) || !m.device || !m.mode || !m.buildGoal) throw new ScanError("The scan.json in this bundle is incomplete");
  return m;
}

function hashInWorker(file: Blob, onProgress: (done: number) => void, signal?: AbortSignal): Promise<string> {
  let w: Worker;
  try {
    w = new Worker(new URL("../sha-worker.ts", import.meta.url), { type: "module" });
  } catch {
    return hashBlob(file, onProgress, signal);
  }
  return new Promise<string>((ok, no) => {
    const stop = () => no(signal!.reason);
    signal?.addEventListener("abort", stop, { once: true });
    // Without a worker it still works, only the page is slower while it does.
    w.onerror = () => hashBlob(file, onProgress, signal).then(ok, no);
    w.onmessage = ({ data }) => {
      if ("done" in data) return onProgress(data.done);
      signal?.removeEventListener("abort", stop);
      if ("hash" in data) ok(data.hash);
      else no(new ScanError("The file could not be read"));
    };
    w.postMessage(file);
  }).finally(() => w.terminate());
}

/** One range of the bundle. XMLHttpRequest because fetch can't say how much of an upload has left. */
function send(url: string, body: ArrayBuffer, headers: Record<string, string>, onBytes: (n: number) => void, signal?: AbortSignal) {
  return new Promise<Answer>((ok, no) => {
    if (signal?.aborted) return no(signal.reason);
    const r = new XMLHttpRequest();
    let idle = 0;
    const alive = () => { clearTimeout(idle); idle = window.setTimeout(() => r.abort(), 60_000); };
    const stop = () => r.abort();
    r.open("POST", url);
    for (const [k, v] of Object.entries(headers)) r.setRequestHeader(k, v);
    r.responseType = "json";
    r.upload.onprogress = (e) => { alive(); onBytes(e.loaded); };
    r.onload = () => ok({ status: r.status, body: r.response ?? {}, retryAfter: Number(r.getResponseHeader("Retry-After")) || 0 });
    r.onerror = r.onabort = () => (signal?.aborted ? no(signal.reason) : ok({ status: 0, body: { error: "The connection dropped" }, retryAfter: 0 }));
    r.onloadend = () => { clearTimeout(idle); signal?.removeEventListener("abort", stop); };
    signal?.addEventListener("abort", stop, { once: true });
    alive();
    r.send(body);
  });
}

const receiptOf = (id: string, b: Body): ScanReceipt | undefined => {
  const r = b.receipt ?? b;
  return typeof r?.designId === "string" ? { id, designId: r.designId, version: r.version ?? 1, state: r.state } : undefined;
};
/** The progress inside a status answer, however the engine nests it. */
const snapshotOf = (b: Body): Body | null => [b.progress, b.snapshot, b].find((x) => x && typeof x.percent === "number") ?? null;

// ---- following along

export type ScanPhase = { label: string; from: number };
/** What happens to a scan, with the share of the bar each part starts at. */
export const PHASES: ScanPhase[] = [{ label: "Transfer", from: 0 }, { label: "Validate", from: 15 }, { label: "TSDF Fusion", from: 20 }, { label: "Cleanup", from: 45 }, { label: "AI 1:1 Model", from: 55 }, { label: "1:1 Audit", from: 80 }, { label: "Slice", from: 90 }];
const WORDS: RegExp[] = [/transfer|upload|receiv/, /valid|manifest/, /fus|tsdf|reconstruct|normali/, /clean|feature|repair|extract/, /model|design|build|retry|mesh|print|\bai\b/, /audit|metrolog|deviat|angle/, /slic/];

/** Which of PHASES a run is in. The engine's word for it wins over the number. */
export function phaseIndex(phase: string, percent: number): number {
  if (percent >= 100) return PHASES.length;
  const word = phase.toLowerCase();
  for (let i = WORDS.length - 1; i >= 0; i--) if (WORDS[i].test(word)) return i;
  return PHASES.reduce((at, p, i) => (percent >= p.from ? i : at), 0);
}

const ENDS = new Set<string>(["done", "failed", "cancelled"]);

/** Reads the event stream of one scan until it ends, and picks it up again when the line drops. */
export async function followScan(base: string, token: string, id: string, onEvent: (e: ScanProgressEvent) => void, signal?: AbortSignal) {
  let last = "", tries = 0;
  while (!signal?.aborted) {
    const line = new AbortController();
    const stop = () => line.abort();
    signal?.addEventListener("abort", stop, { once: true });
    // The engine says something at least every 15 s, so silence means a dead line.
    let quiet = 0;
    const alive = () => { clearTimeout(quiet); quiet = window.setTimeout(stop, 45_000); };
    try {
      alive();
      const r = await fetch(`${base}/api/scans/${id}/events`, { headers: { Authorization: `Bearer ${token}`, Accept: "text/event-stream", ...(last && { "Last-Event-ID": last }) }, signal: line.signal, cache: "no-store" });
      if ([401, 403, 404, 410].includes(r.status)) throw failure(r.status, await r.json().catch(() => ({})));
      if (!r.ok || !r.body) throw new ScanError("No progress yet", r.status, "", true);
      const reader = r.body.getReader(), text = new TextDecoder();
      let buf = "", type = "", data: string[] = [];
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        alive();
        buf += text.decode(value, { stream: true });
        // A lone \r at the end may be half of a \r\n.
        for (let m; (m = /\r\n|\r(?!$)|\n/.exec(buf)); ) {
          const row = buf.slice(0, m.index);
          buf = buf.slice(m.index + m[0].length);
          if (row) {
            const colon = row.indexOf(":");
            const field = colon < 0 ? row : row.slice(0, colon), val = colon < 0 ? "" : row.slice(colon + 1).replace(/^ /, "");
            if (field === "data") data.push(val);
            else if (field === "event") type = val;
            else if (field === "id") last = val;
            continue;
          }
          if (data.length) {
            let e: Body | null = null;
            try { e = JSON.parse(data.join("\n")); } catch { /* one bad event is not worth the stream */ }
            const snap = e && snapshotOf(e);
            if (snap) {
              tries = 0;
              onEvent({ ...(snap as ScanProgressEvent), id, type: (type || "progress") as ScanEventType });
              if (ENDS.has(type)) return;
            }
          }
          type = "";
          data = [];
        }
        if (buf.length > 1 << 20) buf = "";
      }
    } catch (e) {
      if (signal?.aborted) return;
      if (e instanceof ScanError && !e.retryable) throw e;
    } finally {
      clearTimeout(quiet);
      signal?.removeEventListener("abort", stop);
    }
    await wait(backoff(tries++), signal).catch(() => {});
  }
}

// ---- sending

/**
 * Sends a bundle in 8 MiB ranges, picking up where it left off after anything that can pass.
 * Resolves once the computer has all of it; `onProgress` keeps hearing from it until the model is done.
 */
export async function uploadScanBundle(base: string, token: string, file: Blob, opts: UploadOptions, onProgress: (s: ScanUploadState) => void): Promise<ScanReceipt> {
  const { signal } = opts;
  let state: ScanUploadState = { stage: "reading", percent: 0, phase: "Transfer", detail: "Reading the scan", sent: 0, total: file.size };
  const say = (change: Partial<ScanUploadState>) => {
    const next = { ...state, ...change };
    next.percent = Math.max(state.percent, Math.min(100, next.percent));
    onProgress((state = next));
  };
  say({});
  if (file.size > MAX_BYTES) throw new ScanError("A scan can be at most 512 MB");
  const manifest = await readManifest(file);
  opts.onManifest?.(manifest);

  say({ stage: "checking", detail: "Checking the file" });
  const whole = await hashInWorker(file, (done) => say({ detail: `Checking the file, ${Math.floor((done / file.size) * 100)}%` }), signal);

  say({ stage: "connecting", detail: "Connecting" });
  let session = opts.session;
  const again = !!session;
  if (session && session.captureId !== manifest.captureId) throw new ScanError("This link is taken by another scan. Ask for a new link to send this one.");
  if (!session) {
    const { captureId, device, sensors, mode, buildGoal, prompt } = manifest;
    const r = await call(`${base}/api/scans/session`, token, {
      method: "POST",
      signal,
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ schemaVersion: 1, captureId, device, sensors, mode, buildGoal, prompt, expectedBytes: file.size, ...(opts.paired?.pick && { pick: opts.paired.pick }), ...(opts.paired && { allowCoach: !!opts.paired.allowCoach }) }),
    });
    if (r.status !== 200 && r.status !== 201) throw failure(r.status, r.body);
    session = { id: r.body.id, captureId, token: r.body.sessionToken ?? token, chunkBytes: r.body.chunkBytes || CHUNK, maxBytes: r.body.maxBytes || MAX_BYTES };
    opts.onSession?.(session);
    if (file.size > session.maxBytes) throw new ScanError("This computer takes smaller scans only");
  }
  const { id, chunkBytes } = session, key = session.token;
  const status = () => call(`${base}/api/scans/${id}`, key, { signal });

  let offset = 0, receipt = session.receipt;
  // A paired repeat of the same capture, or a second try, may be partly or wholly there already.
  const sync = async () => {
    const r = await status();
    if (r.status === 200) {
      receipt = receiptOf(id, r.body) ?? receipt;
      const next = r.body.nextOffset ?? r.body.received;
      if (typeof next === "number") offset = next;
    } else if ([401, 403, 410].includes(r.status)) throw failure(r.status, r.body);
  };
  if (again || opts.paired) await sync();

  for (let tries = 0, conflicts = 0; !receipt; ) {
    signal?.throwIfAborted();
    // Everything arrived but the answer was lost: the last range again gets the same receipt.
    if (offset >= file.size) offset = Math.floor((file.size - 1) / chunkBytes) * chunkBytes;
    const end = Math.min(offset + chunkBytes, file.size);
    const body = await file.slice(offset, end).arrayBuffer();
    const at = offset;
    const sending = (n: number) => say({ stage: "sending", phase: "Transfer", detail: "Sending the scan", sent: at + Math.min(n, end - at), percent: (15 * (at + Math.min(n, end - at))) / file.size });
    sending(0);
    const r = await send(`${base}/api/scans/${id}/upload`, body, { Authorization: `Bearer ${key}`, "Content-Type": "application/octet-stream", "Content-Range": `bytes ${at}-${end - 1}/${file.size}`, "X-Bundle-SHA256": whole, "X-Chunk-SHA256": await sha256Hex(body) }, sending, signal);
    if (r.status === 202 && (receipt = receiptOf(id, r.body))) break;
    if (r.status === 200 && typeof r.body.nextOffset === "number") {
      offset = r.body.nextOffset;
      tries = 0;
      sending(end - at);
    } else if (r.status === 409 && ++conflicts <= 8) {
      if (typeof r.body.nextOffset === "number") offset = r.body.nextOffset;
      else await sync();
    } else {
      const e = failure(r.status, r.body);
      if (!e.retryable || tries >= 8) throw e;
      say({ detail: `${e.message}. Trying again` });
      await wait(backoff(tries++, r.retryAfter), signal);
      await sync();
    }
  }
  session.receipt = receipt;
  opts.onSession?.(session);
  say({ stage: "processing", sent: file.size, percent: 15, phase: "Validate", detail: "The computer has the scan", receipt });

  void followScan(base, key, id, (e) => {
    const stage: UploadStage = e.type === "done" || e.percent >= 100 ? "done" : e.type === "failed" ? "failed" : e.type === "cancelled" ? "cancelled" : e.type === "review" ? "review" : "processing";
    say({ stage, percent: e.percent, phase: e.phase, detail: e.detail ?? "", receipt });
  }, signal).catch((e: Error) => !signal?.aborted && say({ detail: `${e.message} The scan arrived; follow it on the computer.` }));
  return receipt;
}

/** Gives up an upload the computer has not committed yet, and lets it clean up. */
export const cancelScan = (base: string, s: ScanSession) => call(`${base}/api/scans/${s.id}`, s.token, { method: "DELETE" });
