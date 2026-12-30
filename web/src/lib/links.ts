import { api, attempt, go, toast, use, type View } from "./store";
import type { Page } from "./types";

type Told = { scan: true } | Record<string, unknown>;
type Native = { __PLINTH__?: { shell?: "desktop" | "ios" }; webkit?: { messageHandlers?: { plinth?: { postMessage(m: Told): void } } }; PlinthAndroid?: { add?(): void; lost?(): void; browse?(url: string): void; scan?(): void } };
const native = window as Native;
/** Whether a model site can open inside Plinth, where the site's own buttons are caught. */
export const shell = native.PlinthAndroid?.browse ? "android" : native.__PLINTH__?.shell === "desktop" || native.__PLINTH__?.shell === "ios" ? native.__PLINTH__.shell : undefined;
export const phone = shell === "ios" || !!native.PlinthAndroid;

/** Tells the phone app to pair one more computer, or that this one is gone and another may be on. */
export function tellPhone(what: "add" | "lost") {
  if (native.PlinthAndroid) native.PlinthAndroid[what]?.();
  else if (shell === "ios") native.webkit?.messageHandlers?.plinth?.postMessage({ [what]: true });
}

/** The phone apps scan with their own sensors. Everywhere else a window opens that takes a scan from a phone or a file. */
export function openScanner() {
  if (native.PlinthAndroid?.scan) native.PlinthAndroid.scan();
  else if (shell === "ios") native.webkit?.messageHandlers?.plinth?.postMessage({ scan: true });
  else use.setState({ scanOpen: true });
}

// Said again at every failed try: the other computer may only wake up later.
use.subscribe((s, was) => { if (s.misses !== was.misses || (s.link !== was.link && s.link === "unpaired")) tellPhone("lost"); });

// Where an open design was opened from, so Back leads there again.
let from: View = { name: "studio" };
const onDesign = (v: View) => v.name === "studio" && !!v.design;
use.subscribe((s, was) => { if (s.view !== was.view && onDesign(s.view) && !onDesign(was.view)) from = was.view; });

/** The address, when the text is nothing but a link. */
export function linkIn(text: string): string | null {
  const t = text.trim();
  if (/\s/.test(t)) return null;
  if (/^[a-z][a-z0-9-]*:\/\/\S+$/i.test(t)) return t;
  return /^(www\.|makerworld\.com\/|(www\.)?printables\.com\/|(www\.)?thingiverse\.com\/)\S+$/i.test(t) ? `https://${t}` : null;
}

/** A link to a file becomes a design; a link to a page shows what the page is about. */
export async function follow(url: string, page?: string) {
  const { pick, fetching } = use.getState();
  if (fetching) return;
  use.setState({ fetching: true });
  const r = await attempt(() => api<{ page?: Page; ids?: string[] }>("/link", "POST", { url, page, pick }));
  use.setState({ fetching: false });
  if (r?.page) use.setState({ page: r.page, view: { name: "find", tab: "web" } });
  if (r?.ids) landed(r.ids);
}

export function landed(ids: string[]) {
  if (ids.length > 1) toast(`${ids.length} models from that file. Each is its own design.`);
  use.setState({ page: null, draft: "" });
  go({ name: "studio", design: ids[0] });
}

/** Opens a model site where Plinth can catch its download and "open in slicer" buttons. */
export function openSite(url: string) {
  if (shell === "ios") native.webkit?.messageHandlers?.plinth?.postMessage({ browse: url });
  else if (shell === "android") native.PlinthAndroid?.browse?.(url);
  else if (shell === "desktop") void attempt(() => api("/browse", "POST", { url }));
  else open(url, "_blank", "noreferrer");
}

/** The Back button of Android: closes what is open, then returns to where the design was opened, then to the start. False when there is nothing left. */
function back() {
  if (document.querySelector("[role=dialog], [role=menu], [role=listbox]")) {
    (document.activeElement ?? document.body).dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    return true;
  }
  // The painting tools and the preview close themselves first.
  if (!dispatchEvent(new Event("plinth-back", { cancelable: true }))) return true;
  const { view } = use.getState();
  if (view.name === "studio" && !view.design) return false;
  go(onDesign(view) ? from : { name: "studio" });
  return true;
}

// The phone apps call these, for example when a button was caught in their browser.
Object.assign(window, { plinthCaught: (url: string, page?: string) => void follow(url, page), plinthLanded: landed, plinthBack: back });
