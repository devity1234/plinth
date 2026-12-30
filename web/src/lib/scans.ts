// The scan API for a paired window. The upload itself is in scan-transfer.ts, which the upload page can use without pairing.
import { create } from "zustand";
import { failure, ScanError } from "./scan-transfer";
import { apiBase, authHeaders } from "./store";
import type { AuditReport, Pick, ScanGoal, ScanShare } from "./types";

export { uploadScanBundle, followScan, cancelScan, ScanError } from "./scan-transfer";

/** Not the store's `api`: a 401 or 403 here can mean "not from this device", which must not unpair the window. */
async function request(path: string, method = "GET", body?: unknown, signal?: AbortSignal): Promise<Response> {
  const url = `${apiBase()}/api${path}`;
  try {
    return await fetch(url, { method, signal, cache: "no-store", headers: { ...authHeaders(), ...(body !== undefined && { "Content-Type": "application/json" }) }, body: body === undefined ? undefined : JSON.stringify(body) });
  } catch (e) {
    if (signal?.aborted) throw e;
    throw new ScanError("Can't reach Plinth on your computer", 0, "", true);
  }
}
async function call<T>(path: string, method: string, body?: unknown): Promise<T> {
  const r = await request(path, method, body);
  const data = await r.json().catch(() => ({}));
  if (!r.ok) {
    if (data.code && data.code !== "UNAUTHORIZED") throw failure(r.status, data);
    throw new ScanError(data.error ?? (r.status === 404 ? "This version of Plinth on the computer can't do that yet" : r.status === 401 || r.status === 403 ? "That can only be done on the computer Plinth runs on" : "That did not work"), r.status, data.code, !!data.retryable);
  }
  return data as T;
}

export const createShare = (o: { expiresInSec: number; allowCoach: boolean; buildGoal?: ScanGoal }) => call<ScanShare>("/scans/shares", "POST", o);
export const revokeShare = (shareId: string) => call<void>(`/scans/shares/${shareId}`, "DELETE");
/** The owner's yes to a scan that waits for it. `revision` is the one they looked at. */
export const resumeScan = (sessionId: string, o: { revision: string; allowProvider: boolean; allowScript: boolean; pick?: Pick | null }) =>
  call<{ designId?: string; version?: number }>(`/scans/${sessionId}/resume`, "POST", { ...o, pick: o.pick ?? undefined });

export type AuditAnswer = { status: "ready"; report: AuditReport } | { status: "pending"; retryAfter: number } | { status: "absent" } | { status: "stale" };
export async function fetchAudit(designId: string, n: number, signal?: AbortSignal): Promise<AuditAnswer> {
  const r = await request(`/designs/${designId}/${n}/audit`, "GET", undefined, signal);
  if (r.status === 202) return { status: "pending", retryAfter: Math.max(1, Number(r.headers.get("Retry-After")) || 3) };
  if (r.status === 404) return { status: "absent" };
  if (r.status === 409) return { status: "stale" };
  if (!r.ok) throw new ScanError((await r.json().catch(() => ({}))).error ?? "The audit could not be read", r.status);
  return { status: "ready", report: await r.json() };
}

/** The reference scan of a version. It needs `authHeaders()`; the key never goes into this address. */
export const scanPreviewUrl = (designId: string, n: number, rev: string) => `${apiBase()}/api/designs/${designId}/${n}/scan-preview?rev=${encodeURIComponent(rev)}`;

/** The bytes of a heatmap. The address comes from the report, and the key only ever goes to our own computer. */
export async function fetchHeatmap(url: string, signal?: AbortSignal): Promise<ArrayBuffer> {
  const at = new URL(/^(https?:|\/api\/)/.test(url) ? url : `/api/${url.replace(/^\//, "")}`, apiBase() || location.origin);
  if (at.origin !== new URL(apiBase() || location.origin).origin) throw new ScanError("The heatmap points somewhere else");
  const r = await fetch(at, { headers: authHeaders(), signal, cache: "no-store" });
  if (!r.ok) throw new ScanError(r.status === 409 ? "The heatmap belongs to an older model" : "The heatmap could not be loaded", r.status);
  return r.arrayBuffer();
}

/** The link on screen, shared by every place that shows it. Only in memory: it is a key. */
export const useShare = create<{ share: (ScanShare & { expires: number }) | null }>(() => ({ share: null }));
export function keepShare(s: ScanShare | null) {
  if (!s) return useShare.setState({ share: null });
  const t = typeof s.expiresAt === "number" ? (s.expiresAt < 1e12 ? s.expiresAt * 1000 : s.expiresAt) : Date.parse(s.expiresAt);
  useShare.setState({ share: { ...s, expires: Number.isFinite(t) ? t : Date.now() + 600_000 } });
}
