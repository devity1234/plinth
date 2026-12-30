import "./styles.css";

// A one-time upload link opens a page of its own. It is chosen before the pairing store is even loaded,
// so a stranger with a link never touches the key or opens the line to the computer.
if (location.pathname.replace(/\/+$/, "") === "/upload" || location.hash.startsWith("#scan=")) {
  const token = /[#&]scan=([\w-]+)/.exec(location.hash)?.[1] ?? null;
  // Out of the address and the history at once.
  if (location.hash) history.replaceState(null, "", location.pathname);
  void import("./ScanUpload").then((m) => m.mountUpload(token));
} else {
  // The phone apps may call these as soon as the page has loaded, which can be before Plinth has. They wait.
  const page = window as unknown as Record<string, (...a: unknown[]) => void>;
  const early: [string, unknown[]][] = [];
  for (const name of ["plinthCaught", "plinthLanded"]) page[name] = (...a) => void early.push([name, a]);
  void import("./start").then((m) => {
    m.start();
    for (const [name, a] of early) page[name](...a);
  });
}
