import { Popover } from "@base-ui/react/popover";
import { CheckIcon, ChevronDownIcon, RefreshCwIcon, SearchIcon } from "lucide-react";
import { useState, type ReactElement } from "react";
import { attempt, loadProviders, use } from "./lib/store";
import type { Model, Pick, Provider } from "./lib/types";
import { cn } from "./lib/utils";
import { ConnectButton, ConnectStatus } from "./Connect";
import { ComposerControl } from "./t3/ComposerControl";
import { EffortGlyph } from "./t3/EffortGlyph";
import { AntigravityIcon, ClaudeAI, OpenAI, type Icon } from "./t3/Icons";
import { IconButton } from "./ui/kit";

const ICONS: Record<string, Icon> = { claude: ClaudeAI, codex: OpenAI, antigravity: AntigravityIcon };
const EFFORT: Record<string, string> = { none: "None", minimal: "Minimal", low: "Low", medium: "Medium", high: "High", xhigh: "Extra high", max: "Max", ultra: "Ultra" };
export const effortName = (e: string) => EFFORT[e] ?? e[0].toUpperCase() + e.slice(1);
export const ProviderIcon = ({ id, className }: { id: string; className?: string }) => {
  const I = ICONS[id] ?? OpenAI;
  return <I className={cn("size-4", className)} aria-hidden />;
};

const find = (ps: Provider[] | null, p: Pick | null) => ps?.find((x) => x.id === p?.provider)?.models.find((m) => m.id === p?.model);

/** Every model of every subscription on the computer, and how hard it should think. */
export function ModelPicker({ value, onChange, trigger, none }: { value: Pick | null; onChange: (p: Pick | null) => void; trigger?: ReactElement; none?: string }) {
  const providers = use((s) => s.providers);
  const [open, setOpen] = useState(false);
  const [tab, setTab] = useState<string | null>(null);
  const [text, setText] = useState("");
  const model = find(providers, value);
  const shown = providers?.find((p) => p.id === (tab ?? value?.provider)) ?? providers?.[0];
  const hits = (m: Model) => `${m.name} ${m.id}`.toLowerCase().includes(text.toLowerCase());
  const groups = text ? (providers ?? []).filter((p) => p.ready) : shown ? [shown] : [];
  const efforts = model?.efforts ?? [];
  const level = value?.effort ? efforts.indexOf(value.effort) + 1 : 0;

  const choose = (p: Provider, m: Model) => {
    const keep = value?.effort && m.efforts.includes(value.effort) ? value.effort : m.efforts.includes(m.defaultEffort ?? "") ? m.defaultEffort : (m.efforts[0] ?? null);
    onChange({ provider: p.id, model: m.id, effort: keep });
  };

  return (
    <Popover.Root open={open} onOpenChange={(o) => { setOpen(o); if (o) { setTab(null); setText(""); } }}>
      <Popover.Trigger
        render={
          trigger ?? (
            <ComposerControl className="h-8 min-w-0 shrink gap-2 px-2.5 text-sm text-foreground/80 hover:text-foreground" aria-label="Choose the model and how hard it thinks" />
          )
        }
      >
        {value ? <ProviderIcon id={value.provider} className="shrink-0" /> : null}
        <span className="min-w-0 truncate">{model?.name ?? none ?? (providers ? "Choose a model" : "Finding models")}</span>
        {level > 0 && (
          <span className="flex shrink-0 items-center gap-1.5 text-muted-foreground">
            <EffortGlyph count={efforts.length} filled={level} />
            <span className="hidden @[30rem]/composer-surface:inline">{effortName(value!.effort!)}</span>
          </span>
        )}
        <ChevronDownIcon className="size-3.5 shrink-0 opacity-60" />
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Positioner sideOffset={8} align="start" collisionPadding={10} className="z-[60]">
          <Popover.Popup className="pop flex w-[min(540px,calc(100vw-20px))] overflow-hidden rounded-2xl border bg-popover shadow-2xl outline-none max-sm:flex-col">
            <div className="flex shrink-0 gap-1 border-r bg-[color-mix(in_srgb,var(--popover),var(--foreground)_3%)] p-1.5 max-sm:border-r-0 max-sm:border-b sm:flex-col">
              {providers?.map((p) => (
                <button key={p.id} type="button" title={p.name} aria-label={p.name} aria-pressed={p.id === shown?.id && !text} onClick={() => { setTab(p.id); setText(""); }} className={cn("relative grid size-10 place-items-center rounded-xl transition-colors hover:bg-accent", p.id === shown?.id && !text && "bg-accent", !p.ready && "opacity-45")}>
                  <ProviderIcon id={p.id} className="size-5" />
                </button>
              ))}
              <IconButton label="Look for subscriptions again" className="size-10 sm:mt-auto max-sm:ml-auto" onClick={() => attempt(() => loadProviders(true))}>
                <RefreshCwIcon className={cn(!providers && "animate-spin")} />
              </IconButton>
            </div>
            <div className="flex min-w-0 flex-1 flex-col">
              <label className="flex h-11 shrink-0 items-center gap-2.5 border-b px-3.5">
                <SearchIcon className="size-4 text-muted-foreground" />
                <input value={text} onChange={(e) => setText(e.target.value)} placeholder="Search models" aria-label="Search models" className="w-full bg-transparent outline-none placeholder:text-muted-foreground max-sm:text-base" />
              </label>
              <div className="scroll h-72 p-1.5 max-sm:h-60">
                {none && !text && (
                  <Row active={!value} onClick={() => { onChange(null); setOpen(false); }} title={none} about="A fresh conversation with the model that made the design" />
                )}
                {groups.map((p) => (
                  <div key={p.id}>
                    {!text && (
                      <div className="flex justify-between px-2.5 pt-1.5 pb-1 text-[13px] text-muted-foreground">
                        <span>{p.name}</span>
                        <span>{p.plan}</span>
                      </div>
                    )}
                    {!p.ready && <div className="grid justify-items-start gap-3 px-2.5 py-2"><ConnectStatus p={p} className="w-full" /><ConnectButton p={p} /></div>}
                    {p.ready && p.models.filter(hits).map((m) => <Row key={m.id} active={value?.provider === p.id && value.model === m.id} onClick={() => choose(p, m)} title={m.name} about={m.about} old={m.older} icon={text ? p.id : undefined} />)}
                  </div>
                ))}
                {!providers && <p className="px-2.5 py-6 text-center text-muted-foreground">Looking for your subscriptions</p>}
              </div>
              {efforts.length > 0 && value && (
                <div className="border-t p-2.5">
                  <div className="mb-1.5 flex justify-between px-1 text-[13px]">
                    <span className="text-muted-foreground">Reasoning</span>
                    <span className="font-medium">{value.effort ? effortName(value.effort) : "Default"}</span>
                  </div>
                  <div role="radiogroup" aria-label="Reasoning" className="flex gap-1">
                    {efforts.map((e, i) => (
                      <button key={e} type="button" role="radio" aria-checked={value.effort === e} aria-label={effortName(e)} title={effortName(e)} onClick={() => onChange({ ...value, effort: e })} className={cn("grid h-9 flex-1 place-items-center rounded-lg text-muted-foreground transition-colors hover:bg-accent hover:text-foreground pointer-coarse:h-11", value.effort === e && "bg-ink text-ink-foreground hover:bg-ink hover:text-ink-foreground")}>
                        <EffortGlyph count={efforts.length} filled={i + 1} />
                      </button>
                    ))}
                  </div>
                </div>
              )}
            </div>
          </Popover.Popup>
        </Popover.Positioner>
      </Popover.Portal>
    </Popover.Root>
  );
}

function Row({ active, onClick, title, about, old, icon }: { active: boolean; onClick: () => void; title: string; about?: string; old?: boolean; icon?: string }) {
  return (
    <button type="button" onClick={onClick} className={cn("flex w-full items-center gap-2.5 rounded-lg px-2.5 py-1.5 text-left transition-colors hover:bg-accent pointer-coarse:py-2.5", active && "bg-accent")}>
      {icon && <ProviderIcon id={icon} className="shrink-0" />}
      <span className="min-w-0 flex-1">
        <span className={cn("block truncate font-medium", old && "font-normal")}>{title}</span>
        {about && !old && <span className="block truncate text-[13px] text-muted-foreground">{about}</span>}
      </span>
      {active && <CheckIcon className="size-4 shrink-0" />}
    </button>
  );
}
