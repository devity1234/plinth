import { useState } from "react";
import { SITE } from "./lib/gallery";
import { api, attempt, parts } from "./lib/store";
import { Button } from "./ui/kit";

const LATER = "plinth.later";

/** Installs the new version where Plinth can do that itself, and leads to the download everywhere else. */
export function UpdateButton() {
  const { installs, updating } = parts("installs", "updating");
  const busy = !!updating.text;
  if (!installs) return <a href={`${SITE}/#download`} target="_blank" rel="noreferrer" className="inline-flex h-8 items-center rounded-[9px] bg-ink px-2.5 text-[13px] font-medium text-ink-foreground hover:opacity-88 pointer-coarse:h-11">Get it</a>;
  return <Button small look="solid" disabled={busy} onClick={() => attempt(() => api("/update", "POST"))}>{busy ? "Updating" : "Update now"}</Button>;
}

/** A quiet line in the sidebar. "Later" hides it until there is a version after this one. */
export function NewVersion() {
  const { release, updating } = parts("release", "updating");
  const [later, setLater] = useState(() => localStorage.getItem(LATER));
  if (!release || (later === release.version && !updating.text)) return null;
  return (
    <div role="status" className="shrink-0 border-t px-5 py-3">
      <p className="font-medium">Plinth {release.version} is out</p>
      {updating.text ? <p className="text-[13px] text-muted-foreground">{updating.text}</p> : (
        <div className="mt-2 flex gap-1.5"><UpdateButton /><Button small look="ghost" onClick={() => { localStorage.setItem(LATER, release.version); setLater(release.version); }}>Later</Button></div>
      )}
    </div>
  );
}
