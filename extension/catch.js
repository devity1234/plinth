// Model sites hand a file to a slicer with links like "bambustudio://open?file=...".
// This sends those links to Plinth instead. It runs in the page itself, both in Plinth's own
// browser window and in the browser extension, and touches nothing else.
(() => {
  const SLICER = /^(bambustudio|bambustudioopen|orcaslicer|snapmaker-orca|snapmakerorca|prusaslicer|crealityprintlink|cura|elegooslicer):/i;
  const wanted = (u) => u != null && SLICER.test(String(u));
  let last = 0;
  const send = (u) => {
    // One press can take two of the ways below.
    if (Date.now() - last < 1500) return;
    last = Date.now();
    const page = (() => { try { return top.location.href; } catch { return document.referrer || location.href; } })();
    const to = `plinth://open?file=${encodeURIComponent(fileOf(String(u)))}&page=${encodeURIComponent(page)}`;
    // From a frame, the page around it has to go there: programs can only be opened from the top.
    try { top.location.href = to; } catch { location.href = to; }
  };
  const fileOf = (u) => {
    const rest = /[?&](?:file|url)=(.+)/.exec(u)?.[1] ?? u.replace(/^[^:]+:\/*/, "");
    // Some sites forget to encode the address; then everything after it belongs to it.
    return /^https?:\/\//i.test(rest) ? rest : decodeURIComponent(rest.split("&")[0]);
  };

  addEventListener("click", (e) => {
    const a = e.composedPath().find((x) => x instanceof HTMLAnchorElement);
    if (a && wanted(a.href)) { e.preventDefault(); e.stopImmediatePropagation(); send(a.href); }
  }, true);

  const click = HTMLAnchorElement.prototype.click;
  HTMLAnchorElement.prototype.click = function () { return wanted(this.href) ? send(this.href) : click.call(this); };

  const open = window.open;
  window.open = function (u, ...rest) { return wanted(u) ? (send(u), null) : open.call(window, u, ...rest); };

  const src = Object.getOwnPropertyDescriptor(HTMLIFrameElement.prototype, "src");
  Object.defineProperty(HTMLIFrameElement.prototype, "src", { ...src, set(u) { wanted(u) ? send(u) : src.set.call(this, u); } });
  const attr = Element.prototype.setAttribute;
  Element.prototype.setAttribute = function (k, v) {
    if (this instanceof HTMLIFrameElement && String(k).toLowerCase() === "src" && wanted(v)) return send(v);
    return attr.call(this, k, v);
  };

  // "location.href = ..." can't be replaced, but newer browsers announce it.
  window.navigation?.addEventListener("navigate", (e) => {
    if (wanted(e.destination.url) && e.cancelable) { e.preventDefault(); setTimeout(() => send(e.destination.url)); }
  });
})();
