import { ArrowUpIcon, BoxIcon, PaperclipIcon, PrinterIcon, SlidersHorizontalIcon, SquareIcon, XIcon } from "lucide-react";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { api, attempt, focusComposer, go, setPick, takeFiles, parts, toast, use } from "./lib/store";
import { follow, linkIn, shell } from "./lib/links";
import type { Design, Engine, Options, Version } from "./lib/types";
import { cn } from "./lib/utils";
import { ModelPicker } from "./ModelPicker";
import { GOALS, goals, Slicing } from "./Slicing";
import { ComposerControl, ComposerControlIcon } from "./t3/ComposerControl";
import { composerMainSurfaceClassName, ComposerSurface } from "./t3/ComposerSurface";
import { Button, Menu, MenuItem, Modal } from "./ui/kit";

const ENGINES: Record<"auto" | "cad" | "blender", [string, string]> = {
  auto: ["Best tool", "Picks for you"],
  cad: ["Exact part", "CAD, for things that must fit"],
  blender: ["Sculpted", "Blender, for figures and organic shapes"],
};

export function Composer({ design, version }: { design?: Design; version?: Version }) {
  const { draft, images, remix, pick, printers, fetching } = parts("draft", "images", "remix", "pick", "printers", "fetching");
  const [engine, setEngine] = useState<"auto" | "cad" | "blender">("auto");
  // Where it goes once the user approves it. Nothing prints before that.
  const [printOn, setPrintOn] = useState<string | null | undefined>(undefined);
  const [sending, setSending] = useState(false);
  // Print settings for this one design. Null: what it was made with, or the ones from Settings.
  const [own, setOwn] = useState<Options | null>(null);
  const [tuning, setTuning] = useState(false);
  const usual = use((s) => s.settings?.defaults);
  const options = own ?? version?.options ?? usual;
  const area = useRef<HTMLTextAreaElement>(null);
  const files = useRef<HTMLInputElement>(null);
  const editing = !!design && !!version;
  const target = printers.find((p) => p.id === (printOn === undefined ? (editing ? null : printers[0]?.id) : printOn));
  const link = linkIn(draft);
  const working = version?.status === "working";

  useEffect(() => {
    setPrintOn(undefined);
    setOwn(null);
  }, [design?.id, version?.n]);
  useLayoutEffect(() => {
    const t = area.current!;
    t.style.height = "0";
    t.style.height = `${Math.min(t.scrollHeight, 190)}px`;
  }, [draft]);

  const send = async () => {
    const prompt = draft.trim();
    if (link) return follow(link);
    if (!prompt || sending) return;
    if (!pick) return toast("Connect an AI subscription first. You find it on “New design” and in Settings.", true);
    setSending(true);
    const r = await attempt(() =>
      api<{ id: string; version: number }>("/designs", "POST", {
        prompt,
        pick,
        engine: engine as Engine,
        images,
        printOn: target?.id ?? null,
        options: own,
        from: editing ? { design: design.id, version: version.n, remix } : null,
      }),
    );
    setSending(false);
    if (r) {
      use.setState({ draft: "", images: [] });
      setOwn(null);
      go({ name: "studio", design: r.id, version: r.version });
    }
  };

  return (
    <ComposerSurface.Shell>
      <ComposerSurface.Host>
        <div className={composerMainSurfaceClassName()}>
          {editing && (
            <div className="flex items-center gap-1 px-2.5 pt-2.5 max-sm:pt-1.5">
              {([false, true] as const).map((r) => (
                <button key={String(r)} type="button" aria-pressed={remix === r} onClick={() => { use.setState({ remix: r }); focusComposer(); }} className={cn("h-7 rounded-lg px-2.5 text-[13px] font-medium text-muted-foreground transition-colors hover:text-foreground pointer-coarse:h-10", remix === r && "bg-accent text-foreground")}>
                  {r ? "Remix as new" : `Edit version ${version.n}`}
                </button>
              ))}
            </div>
          )}
          {images.length > 0 && (
            <div className="flex gap-2 overflow-x-auto px-3.5 pt-3.5">
              {images.map((src, i) => (
                <div key={i} className="relative shrink-0">
                  <img src={src} alt={`Reference ${i + 1}`} className="size-16 rounded-xl border object-cover" />
                  <button type="button" aria-label={`Remove reference ${i + 1}`} onClick={() => use.setState({ images: images.filter((_, k) => k !== i) })} className="absolute -top-1.5 -right-1.5 grid size-5 place-items-center rounded-full bg-ink text-ink-foreground after:absolute after:-inset-2">
                    <XIcon className="size-3" />
                  </button>
                </div>
              ))}
            </div>
          )}
          <textarea
            id="composer"
            ref={area}
            rows={1}
            value={draft}
            aria-label={editing ? "What to change" : "What to print"}
            onChange={(e) => use.setState({ draft: e.target.value })}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) {
                e.preventDefault();
                void send();
              }
            }}
            onPaste={(e) => {
              const pasted = [...e.clipboardData.files];
              if (pasted.length) {
                e.preventDefault();
                void takeFiles(pasted);
              }
            }}
            placeholder={editing ? (remix ? "What should the remix be?" : "Say what to change, like “more aggressive”") : "Describe something to print, or paste a link to a model"}
            className="scroll block min-h-[52px] w-full resize-none bg-transparent px-4 pt-3.5 max-sm:min-h-0 max-sm:pt-2 pb-1.5 text-[15px] leading-relaxed outline-none placeholder:text-muted-foreground max-sm:text-base"
          />
          <div className="flex items-center gap-0.5 px-2 pb-2">
            <input ref={files} type="file" multiple hidden accept={shell === "ios" ? undefined : "image/*,.stl,.obj,.3mf,.zip"} onChange={(e) => { void takeFiles([...(e.target.files ?? [])]); e.target.value = ""; }} />
            <ComposerControl className="size-8 shrink-0" aria-label="Add a picture or a model" title="Add a picture or a model" onClick={() => files.current?.click()}>
              <ComposerControlIcon icon={PaperclipIcon} />
            </ComposerControl>
            <ModelPicker value={pick} onChange={(p) => p && setPick(p)} />
            {!editing && (
              <Menu
                trigger={
                  <ComposerControl className="h-8 gap-2 px-2.5 text-sm text-foreground/80" aria-label={`Made with: ${ENGINES[engine][0]}`} title="How the model is made">
                    <ComposerControlIcon icon={BoxIcon} />
                    <span className="hidden @[34rem]/composer-surface:inline">{ENGINES[engine][0]}</span>
                  </ComposerControl>
                }
              >
                {(Object.keys(ENGINES) as (keyof typeof ENGINES)[]).map((k) => (
                  <MenuItem key={k} onClick={() => setEngine(k)} className="h-auto py-1.5">
                    <span className="grid">
                      <span className={cn(k === engine && "font-semibold")}>{ENGINES[k][0]}</span>
                      <span className="text-[13px] text-muted-foreground">{ENGINES[k][1]}</span>
                    </span>
                  </MenuItem>
                ))}
              </Menu>
            )}
            {options && (
              <Menu
                trigger={
                  <ComposerControl className="h-8 gap-2 px-2.5 text-sm text-foreground/80" aria-label={`Optimize for: ${GOALS[options.goal][0]}`} title="What the print is optimized for">
                    <ComposerControlIcon icon={SlidersHorizontalIcon} />
                    <span className="hidden @[40rem]/composer-surface:inline">{GOALS[options.goal][0]}</span>
                  </ComposerControl>
                }
              >
                {goals.map((g) => (
                  <MenuItem key={g} onClick={() => setOwn({ ...options, goal: g, byHand: false })} className="h-auto py-1.5">
                    <span className="grid">
                      <span className={cn(g === options.goal && "font-semibold")}>{GOALS[g][0]}</span>
                      <span className="text-[13px] text-muted-foreground">{GOALS[g][1]}</span>
                    </span>
                  </MenuItem>
                ))}
                <MenuItem onClick={() => setTuning(true)} className="mt-1 rounded-t-none border-t">Plastic, layers and more</MenuItem>
              </Menu>
            )}
            {printers.length > 0 && (
              <Menu
                trigger={
                  <ComposerControl className={cn("h-8 min-w-0 gap-2 px-2.5 text-sm", target ? "text-foreground" : "text-muted-foreground")} title="What happens when you approve it" aria-label={target ? `Prints on ${target.name} after you approve it` : "Does not print yet"}>
                    <ComposerControlIcon icon={PrinterIcon} />
                    <span className="hidden truncate @[34rem]/composer-surface:inline">{target ? "Print once I approve" : "Don't print yet"}</span>
                  </ComposerControl>
                }
              >
                {printers.map((p) => (
                  <MenuItem key={p.id} onClick={() => setPrintOn(p.id)}>
                    <span className={cn(p.id === target?.id && "font-semibold")}>Print on {p.name}</span>
                  </MenuItem>
                ))}
                <MenuItem onClick={() => setPrintOn(null)}>
                  <span className={cn(!target && "font-semibold")}>Don't print yet</span>
                </MenuItem>
              </Menu>
            )}
            <div className="ml-auto flex shrink-0 items-center gap-1.5 pl-1">
              {working && !draft.trim() ? (
                <SendButton label="Stop" onClick={() => attempt(() => api(`/designs/${design!.id}/${version!.n}/cancel`, "POST"))}>
                  <SquareIcon className="size-3 fill-current" />
                </SendButton>
              ) : (
                <SendButton label={link ? "Get this model" : editing ? (remix ? "Remix" : "Make the change") : "Make it"} disabled={!draft.trim() || sending || fetching} onClick={send}>
                  <ArrowUpIcon className="size-4.5" strokeWidth={2.4} />
                </SendButton>
              )}
            </div>
          </div>
        </div>
      </ComposerSurface.Host>
      {options && (
        <Modal open={tuning} onClose={() => setTuning(false)} title={editing ? "Print settings for this change" : "Print settings for this design"}>
          <Slicing value={options} onChange={setOwn} fresh={!version || options.goal !== version.options.goal} />
          <div className="mt-5 flex justify-end gap-2">
            {own && <Button look="ghost" onClick={() => setOwn(null)}>Reset</Button>}
            <Button look="solid" onClick={() => setTuning(false)}>Done</Button>
          </div>
        </Modal>
      )}
    </ComposerSurface.Shell>
  );
}

function SendButton({ label, ...p }: React.ComponentProps<"button"> & { label: string }) {
  return <button type="button" aria-label={label} title={label} {...p} className="relative grid size-8 place-items-center rounded-full bg-ink text-ink-foreground transition-[transform,opacity] duration-150 hover:scale-105 active:scale-95 disabled:pointer-events-none disabled:opacity-30 pointer-coarse:size-10" />;
}
