import { api, attempt, go, toast, use } from "./store";
import type { Page } from "./types";

/** Which shell this page runs in. A plain browser has none and can't catch a site's own buttons. */
export const shell = (window as { __PLINTH__?: { shell?: "desktop" | "ios" } }).__PLINTH__?.shell;
type Native = { webkit?: { messageHandlers?: { plinth?: { postMessage(m: unknown): void } } } };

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
  if (r?.page) use.setState({ page: r.page, view: { name: "find" } });
  if (r?.ids) landed(r.ids);
}

export function landed(ids: string[]) {
  if (ids.length > 1) toast(`${ids.length} models from that file. Each is its own design.`);
  use.setState({ page: null, draft: "" });
  go({ name: "studio", design: ids[0] });
}

/** Opens a model site where Plinth can catch its download and "open in slicer" buttons. */
export function openSite(url: string) {
  if (shell === "ios") (window as Native).webkit?.messageHandlers?.plinth?.postMessage({ browse: url });
  else if (shell === "desktop") void attempt(() => api("/browse", "POST", { url }));
  else open(url, "_blank", "noreferrer");
}

// The iPhone app calls this when a button was caught in its browser.
Object.assign(window, { plinthCaught: (url: string, page: string) => void follow(url, page), plinthLanded: landed });
