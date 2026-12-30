import { Dialog as D } from "@base-ui/react/dialog";
import { Menu as M } from "@base-ui/react/menu";
import { Select as Sel } from "@base-ui/react/select";
import { Switch as Sw } from "@base-ui/react/switch";
import { CheckIcon, ChevronsUpDownIcon, XIcon } from "lucide-react";
import { useRef, type ComponentProps, type CSSProperties, type MouseEvent, type ReactNode } from "react";
import { cn } from "../lib/utils";

/** A press counts once: while what it started still runs, more presses do nothing. */
function useOnce(f?: (e: MouseEvent<HTMLButtonElement>) => unknown) {
  const busy = useRef(false);
  return (e: MouseEvent<HTMLButtonElement>) => {
    if (busy.current) return;
    const r = f?.(e);
    if (!(r instanceof Promise)) return;
    busy.current = true;
    void r.catch(() => {}).finally(() => (busy.current = false));
  };
}

type Look = "solid" | "soft" | "ghost" | "danger";
export function Button({ look = "soft", small, className, onClick, ...p }: ComponentProps<"button"> & { look?: Look; small?: boolean }) {
  const press = useOnce(onClick);
  return (
    <button
      type="button"
      {...p}
      onClick={press}
      className={cn(
        "inline-flex shrink-0 select-none items-center justify-center gap-2 whitespace-nowrap rounded-[9px] font-medium transition-[background,color,transform,opacity] duration-150 active:scale-[0.97] disabled:pointer-events-none disabled:opacity-45 [&_svg]:size-4 [&_svg]:shrink-0",
        small ? "h-8 px-2.5 text-[13px]" : "h-9 px-3.5",
        "pointer-coarse:min-h-11",
        look === "solid" && "bg-ink text-ink-foreground hover:opacity-88",
        look === "soft" && "border bg-card hover:bg-[color-mix(in_srgb,var(--card),var(--foreground)_6%)]",
        look === "ghost" && "text-muted-foreground hover:bg-accent hover:text-foreground",
        look === "danger" && "text-bad hover:bg-[color-mix(in_srgb,var(--bad)_12%,transparent)]",
        className,
      )}
    />
  );
}

export function IconButton({ label, className, onClick, ...p }: ComponentProps<"button"> & { label: string }) {
  const press = useOnce(onClick);
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      {...p}
      onClick={press}
      className={cn("inline-grid size-8 shrink-0 place-items-center rounded-[9px] text-muted-foreground transition-[background,color,transform] duration-150 hover:bg-accent hover:text-foreground active:scale-[0.94] disabled:pointer-events-none disabled:opacity-40 pointer-coarse:size-11 [&_svg]:size-4", className)}
    />
  );
}

export function Modal({ open, onClose, title, children, wide }: { open: boolean; onClose: () => void; title: string; children: ReactNode; wide?: boolean }) {
  return (
    <D.Root open={open} onOpenChange={(o) => !o && onClose()}>
      <D.Portal>
        <D.Backdrop className="veil fixed inset-0 z-40 bg-black/35" />
        <D.Popup className={cn("pop scroll fixed z-50 rounded-2xl border bg-popover p-5 shadow-2xl outline-none max-sm:inset-x-0 max-sm:bottom-0 max-sm:max-h-[88dvh] max-sm:rounded-b-none max-sm:pb-[calc(1.25rem+env(safe-area-inset-bottom))] sm:inset-0 sm:m-auto sm:h-fit sm:max-h-[86dvh]", wide ? "sm:w-[640px]" : "sm:w-[460px]")}>
          <div className="mb-4 flex items-start justify-between gap-4">
            <D.Title className="text-lg font-semibold">{title}</D.Title>
            <D.Close render={<IconButton label="Close" className="-mt-1 -mr-1" />}>
              <XIcon />
            </D.Close>
          </div>
          {children}
        </D.Popup>
      </D.Portal>
    </D.Root>
  );
}

export function Menu({ trigger, children }: { trigger: React.ReactElement; children: ReactNode }) {
  return (
    <M.Root>
      <M.Trigger render={trigger} />
      <M.Portal>
        <M.Positioner sideOffset={6} align="end" className="z-50">
          <M.Popup className="pop min-w-44 rounded-xl border bg-popover p-1 shadow-xl outline-none">{children}</M.Popup>
        </M.Positioner>
      </M.Portal>
    </M.Root>
  );
}
export function MenuItem({ danger, className, ...p }: ComponentProps<typeof M.Item> & { danger?: boolean }) {
  return <M.Item {...p} className={cn("flex h-8 cursor-pointer select-none items-center gap-2.5 rounded-lg px-2.5 outline-none data-highlighted:bg-accent pointer-coarse:h-11 [&_svg]:size-4 [&_svg]:text-muted-foreground", danger && "text-bad [&_svg]:text-bad", className as string)} />;
}

export function Select({ value, options, onChange, label, format = (x) => x, className }: { value: string; options: string[]; onChange: (v: string) => void; label: string; format?: (v: string) => string; className?: string }) {
  return (
    <Sel.Root value={value} onValueChange={(v) => v !== null && onChange(v as string)}>
      <Sel.Trigger aria-label={label} className={cn("flex h-9 w-full min-w-0 items-center justify-between gap-2 rounded-[9px] border bg-card px-3 text-left hover:bg-[color-mix(in_srgb,var(--card),var(--foreground)_4%)] pointer-coarse:h-11", className)}>
        <span className="truncate">{format(value)}</span>
        <ChevronsUpDownIcon className="size-3.5 shrink-0 text-muted-foreground" />
      </Sel.Trigger>
      <Sel.Portal>
        <Sel.Positioner sideOffset={5} alignItemWithTrigger={false} className="z-[60]">
          <Sel.Popup className="pop scroll max-h-[min(340px,var(--available-height))] min-w-(--anchor-width) rounded-xl border bg-popover p-1 shadow-xl outline-none">
            {options.map((o) => (
              <Sel.Item key={o} value={o} className="flex h-8 cursor-pointer select-none items-center justify-between gap-4 rounded-lg px-2.5 outline-none data-highlighted:bg-accent pointer-coarse:h-11">
                <Sel.ItemText>{format(o)}</Sel.ItemText>
                <Sel.ItemIndicator>
                  <CheckIcon className="size-3.5" />
                </Sel.ItemIndicator>
              </Sel.Item>
            ))}
          </Sel.Popup>
        </Sel.Positioner>
      </Sel.Portal>
    </Sel.Root>
  );
}

export function Switch({ on, onChange, label }: { on: boolean; onChange: (v: boolean) => void; label: string }) {
  return (
    <Sw.Root checked={on} onCheckedChange={onChange} aria-label={label} className="relative inline-block h-[22px] w-9 shrink-0 align-middle rounded-full bg-[color-mix(in_srgb,var(--foreground)_24%,transparent)] transition-colors duration-200 data-checked:bg-good">
      <Sw.Thumb className="block size-[18px] translate-x-0.5 rounded-full bg-white shadow transition-transform duration-200 ease-drawer data-checked:translate-x-4" />
    </Sw.Root>
  );
}

export function Segments<T extends string>({ value, options, onChange, label }: { value: T; options: [T, string][]; onChange: (v: T) => void; label: string }) {
  return (
    <div role="radiogroup" aria-label={label} className="flex max-w-full min-w-0 overflow-x-auto rounded-[10px] bg-accent p-0.5 [scrollbar-width:none]">
      {options.map(([v, text]) => (
        <button key={v} type="button" role="radio" aria-checked={v === value} onClick={() => onChange(v)} className={cn("h-8 flex-1 whitespace-nowrap rounded-lg px-3 max-sm:px-2 text-[13px] font-medium text-muted-foreground transition-colors duration-150 pointer-coarse:h-10", v === value && "bg-card text-foreground shadow-sm dark:bg-[color-mix(in_srgb,var(--card),var(--foreground)_16%)]")}>
          {text}
        </button>
      ))}
    </div>
  );
}

export function Field({ label, hint, children }: { label: string; hint?: string; children: ReactNode }) {
  return (
    <div role="group" aria-label={label} className="grid min-w-0 gap-1.5">
      <div aria-hidden className="text-[13px] font-medium">{label}</div>
      {children}
      {hint && <p className="text-[13px] text-muted-foreground">{hint}</p>}
    </div>
  );
}
export function Input({ className, ...p }: ComponentProps<"input">) {
  return <input {...p} className={cn("h-9 w-full min-w-0 rounded-[9px] border bg-card px-3 outline-none placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/30 max-sm:text-base pointer-coarse:h-11", className)} />;
}

export function Slider({ label, value, min, max, step, unit, onChange }: { label: string; value: number; min: number; max: number; step: number; unit?: string; onChange: (v: number) => void }) {
  const fill = { "--fill": `${((value - min) / (max - min || 1)) * 100}%` } as CSSProperties;
  return (
    <label className="grid gap-0.5">
      <span className="flex justify-between text-[13px]">
        <span>{label}</span>
        <span className="text-muted-foreground">
          {+value.toFixed(2)}
          {unit}
        </span>
      </span>
      <input type="range" style={fill} min={min} max={max} step={step} value={value} onChange={(e) => onChange(+e.target.value)} />
    </label>
  );
}

export function Bar({ value, className }: { value: number; className?: string }) {
  return (
    <div className={cn("h-1.5 overflow-hidden rounded-full bg-accent", className)}>
      <div className="h-full origin-left rounded-full bg-filament transition-transform duration-700 ease-out" style={{ transform: `scaleX(${Math.min(1, Math.max(0, value))})` }} />
    </div>
  );
}
