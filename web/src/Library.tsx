import { CopyPlusIcon, SearchIcon, StarIcon } from "lucide-react";
import { useState, type CSSProperties } from "react";
import { go, newest, pictured, startRemix, use, wants } from "./lib/store";
import type { Design } from "./lib/types";
import { ago, cn } from "./lib/utils";
import { Empty } from "./Queue";
import { Beads, Thumb } from "./Studio";
import { IconButton, Segments } from "./ui/kit";
import { Page } from "./ui/Page";

type Show = "all" | "starred" | "printed";

export function Library() {
  const designs = use((s) => s.designs);
  const queue = use((s) => s.queue);
  const [text, setText] = useState("");
  const [show, setShow] = useState<Show>("all");
  const all = Object.values(designs).sort((a, b) => b.updatedAt.localeCompare(a.updatedAt));
  const printed = new Set(queue.filter((j) => j.state === "done").map((j) => j.design));
  const words = text.toLowerCase().split(/\s+/).filter(Boolean);
  const list = all.filter((d) => {
    const hay = `${d.title} ${d.versions.map((v) => v.prompt).join(" ")}`.toLowerCase();
    return words.every((w) => hay.includes(w)) && (show === "all" || (show === "starred" ? d.starred : printed.has(d.id)));
  });

  return (
    <Page wide title="Library" note={all.length ? `${all.length} ${all.length === 1 ? "design" : "designs"}` : undefined}>
      {all.length === 0 ? (
        <Empty text="Everything you make is kept here, with every version, so you can print it again, edit it or remix it." button="Make something" onClick={() => go({ name: "studio" })} />
      ) : (
        <>
          <div className="mb-6 flex flex-wrap gap-3">
            <label className="flex h-9 min-w-56 flex-1 items-center gap-2.5 rounded-[10px] border bg-card px-3 focus-within:border-ring pointer-coarse:h-11">
              <SearchIcon className="size-4 text-muted-foreground" />
              <input value={text} onChange={(e) => setText(e.target.value)} placeholder="Search names and prompts" className="w-full bg-transparent outline-none placeholder:text-muted-foreground max-sm:text-base" />
            </label>
            <Segments label="Show" value={show} onChange={setShow} options={[["all", "All"], ["starred", "Starred"], ["printed", "Printed"]]} />
          </div>
          {list.length === 0 && <p className="py-10 text-muted-foreground">Nothing matches.</p>}
          <ul className="grid grid-cols-[repeat(auto-fill,minmax(210px,1fr))] gap-x-4 gap-y-6 max-sm:grid-cols-2 max-sm:gap-x-3">
            {list.map((d) => <Card key={d.id} d={d} />)}
          </ul>
        </>
      )}
    </Page>
  );
}

function Card({ d }: { d: Design }) {
  const v = newest(d);
  return (
    <li className="group relative" style={{ "--filament": v.options.colour } as CSSProperties}>
      <button type="button" onClick={() => go({ name: "studio", design: d.id })} className="block w-full rounded-2xl text-left">
        <Thumb design={d} version={pictured(d)} className="aspect-square w-full rounded-2xl [&>img]:p-3 [&>img]:transition-transform [&>img]:duration-300 [&>img]:ease-drawer group-hover:[&>img]:scale-105" />
        <span className="mt-2.5 flex items-center gap-2">
          <span className="min-w-0 flex-1 truncate font-medium">{d.title}</span>
          {d.starred && <StarIcon className="size-3.5 shrink-0 fill-warn text-warn" />}
          {v.status === "working" && <Beads version={v} />}
        </span>
        <span className={cn("block truncate text-[13px] text-muted-foreground", (v.status === "failed" || wants(v)) && "text-warn")}>
          {v.status === "working" ? "Being made" : (wants(v) ?? (v.status === "failed" ? "Did not work" : d.versions.length > 1 ? `${d.versions.length} versions, ${ago(d.updatedAt)}` : ago(d.updatedAt)))}
        </span>
      </button>
      {v.stages[0].state === "passed" && (
        <IconButton label={`Remix ${d.title}`} onClick={() => startRemix(d.id, v.n)} className="absolute top-2 right-2 border bg-card text-foreground opacity-0 transition-opacity group-hover:opacity-100 focus-visible:opacity-100 pointer-coarse:opacity-100"><CopyPlusIcon /></IconButton>
      )}
    </li>
  );
}
