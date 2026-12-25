import { ArrowUpRightIcon, DownloadIcon, HeartIcon, SparklesIcon } from "lucide-react";
import { useState, type CSSProperties } from "react";
import { follow } from "./lib/links";
import { form, pageOf, pictureOf, talkOf, useShelf, type Post, type Request } from "./lib/gallery";
import { focusComposer, go, use } from "./lib/store";
import { ago, duration, num } from "./lib/utils";
import { Button, Modal } from "./ui/kit";

/** Puts a prompt into the composer. The person still looks at it and presses the button. */
export function makeIt(prompt: string) {
  go({ name: "studio" });
  use.setState({ draft: prompt });
  focusComposer();
}

function Waiting({ bad, again }: { bad: boolean; again: () => void }) {
  if (!bad) return <p role="status" className="py-10 text-muted-foreground">Opening the gallery</p>;
  return (
    <div className="grid justify-items-start gap-3 py-8">
      <p className="text-muted-foreground">The gallery can't be reached. It needs the internet.</p>
      <Button onClick={again}>Try again</Button>
    </div>
  );
}
const Likes = ({ n }: { n: number }) => (n > 0 ? <span className="flex shrink-0 items-center gap-1 text-[13px] text-muted-foreground"><HeartIcon className="size-3.5" />{num(n)}</span> : null);

export function Gallery() {
  const { shelf, bad, again } = useShelf();
  const [open, setOpen] = useState<Post | null>(null);
  // Kept while the dialog closes, so it does not go blank on the way out.
  const [last, setLast] = useState<Post | null>(null);
  if (!shelf) return <Waiting bad={bad} again={again} />;
  return (
    <>
      <p className="mb-5 max-w-2xl text-muted-foreground">Things people made in Plinth, with the prompt behind each one. Print it as it is, or use the prompt to make your own. To add yours, open one of your designs and choose Publish.</p>
      {shelf.posts.length === 0 && <p className="py-6 text-muted-foreground">Nothing is here yet.</p>}
      <ul className="grid grid-cols-[repeat(auto-fill,minmax(190px,1fr))] gap-x-4 gap-y-6 max-sm:grid-cols-2 max-sm:gap-x-3">
        {shelf.posts.map((p) => (
          <li key={p.n} style={{ "--filament": p.colours[0] } as CSSProperties}>
            <button type="button" onClick={() => { setLast(p); setOpen(p); }} className="group block w-full rounded-2xl text-left">
              <span className="block aspect-square overflow-hidden rounded-2xl bg-bench"><img src={pictureOf(p)} alt="" loading="lazy" className="size-full object-contain p-3 transition-transform duration-300 ease-drawer group-hover:scale-105" /></span>
              <span className="mt-2.5 flex items-center justify-between gap-2"><span className="truncate font-medium">{p.title}</span><Likes n={p.likes} /></span>
              <span className="block truncate text-[13px] text-muted-foreground">by {p.author}</span>
            </button>
          </li>
        ))}
      </ul>
      <Modal open={!!open} onClose={() => setOpen(null)} title={last?.title ?? ""} wide>{last && <Details p={last} close={() => setOpen(null)} />}</Modal>
    </>
  );
}

function Details({ p, close }: { p: Post; close: () => void }) {
  const fetching = use((s) => s.fetching);
  const facts = [p.size.map((x) => num(x)).join(" × ") + " mm", p.minutes > 0 && duration(p.minutes), p.grams > 0 && `${num(p.grams)} g`, p.material].filter(Boolean).join(", ");
  return (
    <div className="grid gap-4">
      <img src={pictureOf(p)} alt={p.title} className="mx-auto max-h-[38dvh] w-full rounded-xl bg-bench object-contain p-4" />
      <blockquote className="rounded-xl bg-accent px-4 py-3 whitespace-pre-line select-text">{p.prompt}</blockquote>
      {p.about && <p className="whitespace-pre-line">{p.about}</p>}
      <p className="text-[13px] text-muted-foreground">By {p.author}{p.ai && `, made with ${p.ai}`}. {facts}. Everyone may print, change and share it if they name {p.author} (CC BY 4.0).</p>
      <div className="flex flex-wrap gap-2 max-sm:*:flex-1">
        <Button look="solid" disabled={fetching} onClick={() => void follow(pageOf(p)).then(close)}><DownloadIcon />{fetching ? "Getting it" : "Get the model"}</Button>
        <Button onClick={() => { close(); makeIt(p.prompt); }}><SparklesIcon />Use this prompt</Button>
        <a href={talkOf(p.n)} target="_blank" rel="noreferrer" className="inline-flex h-9 items-center justify-center gap-2 rounded-[9px] px-3.5 font-medium whitespace-nowrap text-muted-foreground hover:bg-accent hover:text-foreground pointer-coarse:h-11 [&_svg]:size-4"><HeartIcon />Like or comment</a>
      </div>
    </div>
  );
}

export function Requests() {
  const { shelf, bad, again } = useShelf();
  if (!shelf) return <Waiting bad={bad} again={again} />;
  const posts = new Map(shelf.posts.map((p) => [p.n, p]));
  return (
    <>
      <div className="mb-5 flex flex-wrap items-center justify-between gap-x-8 gap-y-3">
        <p className="max-w-lg text-muted-foreground">Things people would like to have. Make one, publish it, and name the number of the request.</p>
        <a href={form("request")} target="_blank" rel="noreferrer" className="inline-flex h-9 items-center gap-2 rounded-[9px] bg-ink px-3.5 font-medium text-ink-foreground hover:opacity-88 pointer-coarse:h-11">Ask for something<ArrowUpRightIcon className="size-4" /></a>
      </div>
      {shelf.requests.length === 0 && <p className="py-6 text-muted-foreground">Nobody is waiting for anything right now.</p>}
      <ul className="divide-y border-y empty:hidden">{shelf.requests.map((r) => <Wish key={r.n} r={r} made={r.made.map((n) => posts.get(n)).filter((p) => !!p)} />)}</ul>
    </>
  );
}

function Wish({ r, made }: { r: Request; made: Post[] }) {
  return (
    <li className="flex flex-wrap items-center justify-between gap-x-6 gap-y-3 py-4">
      <div className="min-w-0 flex-1 basis-64">
        <p className="font-medium">{r.title}</p>
        <p className="line-clamp-3 whitespace-pre-line text-muted-foreground">{r.text}</p>
        <p className="mt-1 flex flex-wrap items-center gap-x-3 text-[13px] text-muted-foreground">
          <a href={talkOf(r.n)} target="_blank" rel="noreferrer" className="underline-offset-2 hover:underline">Number {r.n}, from {r.author}, {ago(r.at)}</a><Likes n={r.likes} />
          {made.map((p) => <a key={p.n} href={pageOf(p)} target="_blank" rel="noreferrer" className="text-good underline-offset-2 hover:underline">Made: {p.title}</a>)}
        </p>
      </div>
      <Button onClick={() => makeIt(`${r.title}. ${r.text}`.trim())}><SparklesIcon />Make this</Button>
    </li>
  );
}
