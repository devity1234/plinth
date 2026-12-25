import { useEffect, useState } from "react";
import { form } from "./lib/gallery";
import { api, attempt, packageUrl } from "./lib/store";
import type { Design, Version } from "./lib/types";
import { Button, Field, Input, Modal } from "./ui/kit";

const AREA = "w-full resize-y rounded-[9px] border bg-card px-3 py-2 outline-none focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/30";

/** Hands a design in for the public gallery. Shows everything that becomes public before anything leaves the computer. */
export function Publish({ design, version, open, onClose }: { design: Design; version: Version; open: boolean; onClose: () => void }) {
  const [words, setWords] = useState<{ title: string; prompt: string; about: string } | null>(null);
  const [problem, setProblem] = useState("");
  const [saved, setSaved] = useState(false);
  useEffect(() => {
    if (!open) return;
    setWords(null); setProblem(""); setSaved(false);
    api<{ title: string; prompt: string; about: string }>(`/designs/${design.id}/${version.n}/card`).then((c) => setWords({ title: c.title, prompt: c.prompt, about: c.about }), (e: Error) => setProblem(e.message));
  }, [open]);
  const set = (change: Partial<NonNullable<typeof words>>) => setWords((w) => w && { ...w, ...change });

  const save = () => attempt(async () => {
    const url = packageUrl(design, version, words!);
    // Asked for once before, because a link that fails would only show an empty page.
    const r = await fetch(url);
    if (!r.ok) throw new Error((await r.json().catch(() => ({}))).error ?? "The package could not be made");
    await r.arrayBuffer();
    Object.assign(document.createElement("a"), { href: url, download: "" }).click();
    setSaved(true);
  });

  return (
    <Modal open={open} onClose={onClose} title="Publish to the gallery">
      {problem ? <div className="grid gap-4"><p>{problem}</p><Button className="justify-self-end" onClick={onClose}>Close</Button></div>
        : !words ? <p className="text-muted-foreground">Getting it ready</p>
        : saved ? (
          <div className="grid gap-4">
            <p>The package is in your downloads. Now open the form on GitHub, drop the package into it and press Create. You need a free GitHub account, and your name there is shown with your design.</p>
            <p className="text-muted-foreground">Somebody looks at it first. After that it shows up in the gallery and on the website.</p>
            <div className="flex flex-wrap justify-end gap-2">
              <Button onClick={() => setSaved(false)}>Back</Button>
              <a href={form("gallery", { title: words.title })} target="_blank" rel="noreferrer" className="inline-flex h-9 items-center rounded-[9px] bg-ink px-3.5 font-medium text-ink-foreground hover:opacity-88 pointer-coarse:h-11">Open the form</a>
            </div>
          </div>
        ) : (
          <form className="grid gap-4" onSubmit={(e) => { e.preventDefault(); void save(); }}>
            <Field label="Name"><Input aria-label="Name" maxLength={80} value={words.title} onChange={(e) => set({ title: e.target.value })} /></Field>
            <Field label="Prompt" hint="Take out anything private. Everyone will be able to read this."><textarea aria-label="Prompt" rows={4} maxLength={4000} className={AREA} value={words.prompt} onChange={(e) => set({ prompt: e.target.value })} /></Field>
            <Field label="Anything to add?" hint="How it turned out, or a tip for printing it."><textarea aria-label="Anything to add?" rows={2} maxLength={1000} className={AREA} value={words.about} onChange={(e) => set({ about: e.target.value })} /></Field>
            <p className="text-[13px] text-muted-foreground">Public are the model, a picture, these words, the AI you used, and the print time, plastic and colours. Everyone may print, change and share it if they name you (CC BY 4.0).</p>
            <div className="flex justify-end gap-2"><Button onClick={onClose}>Cancel</Button><Button type="submit" look="solid" disabled={!words.title.trim() || !words.prompt.trim()}>Save the package</Button></div>
          </form>
        )}
    </Modal>
  );
}
