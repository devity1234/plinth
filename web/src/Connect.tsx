import { useState } from "react";
import { api, attempt, onThisComputer, use } from "./lib/store";
import type { Provider } from "./lib/types";
import { cn } from "./lib/utils";
import { Button, Input } from "./ui/kit";

const start = (id: string) => attempt(() => api(`/providers/${id}/connect`, "POST"));

/** What is going on with a subscription that is being connected, or why it is not. */
export function ConnectStatus({ p, className }: { p: Provider; className?: string }) {
  const c = use((s) => s.connecting[p.id]);
  const [code, setCode] = useState("");
  if (p.ready) return null;
  const waiting = c && !c.error;
  return (
    <div className={cn("grid justify-items-start gap-2 text-[13px] text-muted-foreground", className)}>
      <p className={cn(c?.error && "text-bad")} role="status">{c?.error ?? (waiting && c.url && !onThisComputer() ? "Sign in on the page that opened on the computer Plinth runs on" : c?.text) ?? p.problem}</p>
      {waiting && c.url && (onThisComputer() || c.code) && <a href={c.url} target="_blank" rel="noreferrer" className="underline underline-offset-2">No page? Open it here</a>}
      {waiting && c.code && (
        <form className="flex w-full max-w-80 gap-1.5" onSubmit={(e) => { e.preventDefault(); void attempt(() => api(`/providers/${p.id}/code`, "POST", { code })).then(() => setCode("")); }}>
          <Input aria-label={`Code from the ${p.name} sign-in page`} placeholder="Code, if the page shows one" value={code} onChange={(e) => setCode(e.target.value)} className="min-w-0 flex-1 text-foreground" />
          <Button type="submit" small disabled={!code.trim()}>Send</Button>
        </form>
      )}
    </div>
  );
}

/** One press: fetches the subscription's program if it is missing, then opens its sign-in page. */
export function ConnectButton({ p }: { p: Provider }) {
  const c = use((s) => s.connecting[p.id]);
  if (p.ready) return null;
  if (c && !c.error) return <Button small onClick={() => attempt(() => api(`/providers/${p.id}/connect`, "DELETE"))}>Cancel</Button>;
  return <Button small look="solid" aria-label={`Connect ${p.name}`} onClick={() => start(p.id)}>{c?.error ? "Try again" : "Connect"}</Button>;
}
