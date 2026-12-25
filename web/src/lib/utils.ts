import { clsx, type ClassValue } from "clsx";
import { twMerge } from "tailwind-merge";

export const cn = (...c: ClassValue[]) => twMerge(clsx(c));

/** Browsers only offer the clipboard to pages with https, which a phone at home does not have. */
export async function copy(text: string) {
  if (navigator.clipboard) return navigator.clipboard.writeText(text);
  const t = Object.assign(document.createElement("textarea"), { value: text });
  // Inside an open dialog, because that keeps the focus to itself.
  (document.querySelector("[role=dialog]") ?? document.body).append(t);
  t.select();
  const done = document.execCommand("copy");
  t.remove();
  if (!done) throw new Error("Select the text and copy it yourself");
}

/** Commas up to a million, then a suffix. */
export function num(n: number, digits = 0): string {
  if (Math.abs(n) >= 1e9) return `${+(n / 1e9).toFixed(2)}B`;
  if (Math.abs(n) >= 1e6) return `${+(n / 1e6).toFixed(2)}M`;
  return n.toLocaleString("en-US", { maximumFractionDigits: digits });
}

export function duration(minutes: number): string {
  const m = Math.max(0, Math.round(minutes));
  const d = Math.floor(m / 1440), h = Math.floor((m % 1440) / 60);
  if (d) return `${d}d ${h}h`;
  return h ? `${h}h ${m % 60}m` : `${m}m`;
}

/** "1:04:09", for a countdown. */
export function countdown(seconds: number): string {
  const s = Math.max(0, Math.round(seconds)), two = (n: number) => String(n).padStart(2, "0");
  return s >= 3600 ? `${Math.floor(s / 3600)}:${two(Math.floor(s / 60) % 60)}:${two(s % 60)}` : `${Math.floor(s / 60)}:${two(s % 60)}`;
}

export function ago(iso: string): string {
  const s = (Date.now() - new Date(iso).getTime()) / 1000;
  if (s < 60) return "just now";
  if (s < 3600) return `${Math.floor(s / 60)} min ago`;
  if (s < 86400) return `${Math.floor(s / 3600)} h ago`;
  if (s < 7 * 86400) return `${Math.floor(s / 86400)} d ago`;
  return new Date(iso).toLocaleDateString(undefined, { month: "short", day: "numeric", year: "numeric" });
}

/** "Snapmaker PLA SnapSpeed @U1 0.4 nozzle" -> "Snapmaker PLA SnapSpeed" */
export const plain = (profile: string) => profile.split("@")[0].trim();

/** Black or white, whichever reads better on the colour. */
export function inkOn(hex: string): string {
  const [r, g, b] = [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255).map((c) => (c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4));
  return 0.2126 * r + 0.7152 * g + 0.0722 * b > 0.36 ? "#15191c" : "#ffffff";
}

/** Plate size in mm for the drawing on screen; the checks read the real one from the slicer. */
export function plateOf(machine: string): [number, number] {
  const m = /U1|A150|A250|A350|Artisan|J1/.exec(machine)?.[0] ?? "U1";
  return ({ U1: [270, 270], A150: [160, 160], A250: [230, 250], A350: [320, 350], Artisan: [400, 400], J1: [324, 200] } as Record<string, [number, number]>)[m];
}

export const clock = (at: Date) => {
  const days = Math.round((new Date(at).setHours(0, 0, 0, 0) - new Date().setHours(0, 0, 0, 0)) / 864e5);
  const time = at.toLocaleTimeString(undefined, { hour: "numeric", minute: "2-digit" });
  return days === 0 ? time : days === 1 ? `tomorrow ${time}` : `${at.toLocaleDateString(undefined, { weekday: "short", month: "short", day: "numeric" })}, ${time}`;
};
