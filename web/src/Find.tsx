import { ArrowUpRightIcon, LinkIcon, XIcon } from "lucide-react";
import { useState } from "react";
import { Gallery, Requests } from "./Gallery";
import { follow, linkIn, openSite, shell } from "./lib/links";
import { go as open, toast, parts, use } from "./lib/store";
import { duration, num } from "./lib/utils";
import { Button, IconButton, Segments } from "./ui/kit";
import { Page } from "./ui/Page";

const SITES = [
  ["MakerWorld", "https://makerworld.com/en", "makerworld.com"],
  ["Printables", "https://www.printables.com/", "printables.com"],
  ["Thingiverse", "https://www.thingiverse.com/", "thingiverse.com"],
] as const;

type Tab = "gallery" | "requests" | "web";
export function Find({ tab = "gallery" }: { tab?: Tab }) {
  return (
    <Page title="Find models" wide={tab === "gallery"}>
      <div className="mb-6 max-w-md"><Segments<Tab> label="Where to look" value={tab} onChange={(tab) => open({ name: "find", tab })} options={[["gallery", "Gallery"], ["requests", "Requests"], ["web", "Other sites"]]} /></div>
      {tab === "gallery" ? <Gallery /> : tab === "requests" ? <Requests /> : <Web />}
    </Page>
  );
}

/** Models from other sites: by link, or by pressing the site's own button. */
function Web() {
  const [text, setText] = useState("");
  const { page, fetching } = parts("page", "fetching");
  const go = () => {
    const link = linkIn(text);
    if (!link) return toast("Paste the whole link, like https://makerworld.com/en/models/…", true);
    void follow(link).then(() => setText(""));
  };
  return (
    <>
      <form className="flex gap-2" onSubmit={(e) => { e.preventDefault(); go(); }}>
        <label className="flex h-12 min-w-0 flex-1 items-center gap-3 rounded-xl border bg-card px-4 focus-within:border-ring">
          <LinkIcon className="size-4 shrink-0 text-muted-foreground" />
          <input aria-label="Link to a model" value={text} onChange={(e) => setText(e.target.value)} placeholder="Paste a link to a model" autoCapitalize="off" autoCorrect="off" className="w-full min-w-0 bg-transparent text-[15px] outline-none placeholder:text-muted-foreground max-sm:text-base" />
        </label>
        <Button type="submit" look="solid" className="h-12 rounded-xl px-5" disabled={!text.trim() || fetching}>{fetching ? "Getting it" : "Get it"}</Button>
      </form>

      {page && <Found />}

      <h2 className="mt-10 mb-3 text-base font-semibold">Look around</h2>
      <ul className="divide-y overflow-hidden rounded-2xl border bg-card">
        {SITES.map(([name, url, host]) => (
          <li key={name}>
            <button type="button" onClick={() => openSite(url)} className="group flex w-full items-center gap-4 px-5 py-4 text-left transition-colors hover:bg-accent">
              <span className="min-w-0 flex-1"><span className="block text-[15px] font-medium">{name}</span><span className="block text-[13px] text-muted-foreground">{host}</span></span>
              <ArrowUpRightIcon className="size-4 text-muted-foreground transition-transform group-hover:translate-x-0.5 group-hover:-translate-y-0.5" />
            </button>
          </li>
        ))}
      </ul>
      <p className="mt-4 max-w-xl text-muted-foreground">
        {shell
          ? "The site opens inside Plinth. Sign in there once, find something, then press the site's own print or download button. The model lands here, gets the same checks as everything else and waits for your approval."
          : "The site opens in a new tab. Download the model there, then drop the file here. In the Plinth apps for computers and phones, the site's own print button does this for you."}
      </p>
    </>
  );
}

function Found() {
  const p = use((s) => s.page)!;
  const [broken, setBroken] = useState("");
  const about = [p.author && `by ${p.author}`, p.license, p.minutes && `about ${duration(p.minutes)}`, p.grams && `${num(p.grams)} g`].filter(Boolean).join(", ");
  return (
    <section className="mt-6 flex gap-5 rounded-2xl border bg-card p-4 max-sm:flex-col">
      {p.cover && broken !== p.cover && <img src={p.cover} alt="" referrerPolicy="no-referrer" onError={() => setBroken(p.cover)} className="aspect-4/3 w-60 shrink-0 rounded-xl bg-bench object-cover max-sm:w-full" />}
      <div className="flex min-w-0 flex-1 flex-col items-start">
        <div className="flex w-full items-start justify-between gap-2">
          <h2 className="text-lg leading-snug font-semibold">{p.title || p.site}</h2>
          <IconButton label="Close" className="-mt-1 -mr-1" onClick={() => use.setState({ page: null })}><XIcon /></IconButton>
        </div>
        {about && <p className="mt-1 text-[13px] text-muted-foreground">{about}</p>}
        <p className="mt-3 mb-4 text-muted-foreground">{p.site} only gives the file to people who are signed in. {shell ? "Open the page and press its print or download button. Plinth catches it." : "Open the page, download the model and drop the file here."}</p>
        <Button look="solid" className="mt-auto" onClick={() => openSite(p.url)}>Open on {p.site}<ArrowUpRightIcon /></Button>
      </div>
    </section>
  );
}
