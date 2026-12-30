// Getting a scan into a paired Plinth: a one-time link for a phone, or a bundle picked right here.
import { CopyIcon, SmartphoneIcon } from "lucide-react";
import QRCode from "qrcode";
import { useEffect, useReducer, useState } from "react";
import { openScanner, phone } from "./lib/links";
import { createShare, keepShare, revokeShare, useShare } from "./lib/scans";
import { api, apiBase, apiToken, attempt, go, onThisComputer, use } from "./lib/store";
import type { ScanGoal } from "./lib/types";
import { cn, copy, countdown } from "./lib/utils";
import { GOAL_NAMES, ScanUploader, startUpload } from "./ScanUpload";
import { Button, Modal, Select, Switch } from "./ui/kit";

const LIFE: Record<string, string> = { "600": "10 minutes", "1800": "30 minutes", "3600": "1 hour" };

/** Makes, shows and revokes the link that lets one browser send one scan. */
export function ShareLink({ compact }: { compact?: boolean }) {
  const settings = use((s) => s.settings);
  const share = useShare((s) => s.share);
  const [qr, setQr] = useState("");
  const [life, setLife] = useState("600");
  const [goal, setGoal] = useState("any");
  const [coach, setCoach] = useState(false);
  const [busy, setBusy] = useState(false);
  const [, tick] = useReducer((x: number) => x + 1, 0);
  const left = share ? (share.expires - Date.now()) / 1000 : 0;

  useEffect(() => {
    setQr("");
    if (share) void QRCode.toDataURL(share.url, { margin: 1, width: 360 }).then(setQr);
  }, [share?.url]);
  useEffect(() => {
    if (!share) return;
    const t = setInterval(() => (Date.now() >= share.expires ? keepShare(null) : tick()), 1000);
    return () => clearInterval(t);
  }, [share]);

  if (!onThisComputer()) return <p className="text-[13px] text-muted-foreground">One-time links are made on the computer Plinth runs on, so that only its owner can hand them out.</p>;
  // The engine won't turn web uploads on without an address for the links.
  if (!settings?.webScanOrigin)
    return (
      <div className="grid justify-items-start gap-2.5">
        <p className="text-[13px] text-muted-foreground">Web uploads need an https address that leads to this computer, from a tunnel or your own domain. Add it in Settings under “3D Scanner &amp; Web Uploads”.</p>
        <Button small onClick={() => { use.setState({ scanOpen: false }); go({ name: "settings" }); }}>Open Settings</Button>
      </div>
    );
  if (!settings.remote || !settings.webScanEnabled)
    return (
      <div className="grid justify-items-start gap-2.5">
        <p className="text-[13px] text-muted-foreground">Web uploads are off. Turning them on also turns on “Let other devices connect”, which a phone needs to reach this computer.</p>
        <Button small look="solid" onClick={() => attempt(() => api("/settings", "PATCH", { remote: true, webScanEnabled: true }))}>Turn on web uploads</Button>
      </div>
    );

  const make = async () => {
    setBusy(true);
    const s = await attempt(() => createShare({ expiresInSec: +life, allowCoach: coach, ...(goal !== "any" && { buildGoal: goal as ScanGoal }) }));
    setBusy(false);
    if (s) keepShare(s);
  };
  const revoke = async () => {
    if (await attempt(() => revokeShare(share!.shareId).then(() => true), "The link no longer works")) keepShare(null);
  };

  if (share)
    return (
      <div className={cn("flex gap-4", compact ? "flex-col items-center text-center" : "items-center max-sm:flex-col max-sm:items-start")}>
        {qr ? <img src={qr} alt="Code for the one-time upload link" className="size-40 shrink-0 rounded-xl border bg-white" /> : <div className="size-40 shrink-0 rounded-xl border bg-accent" />}
        <div className={cn("grid min-w-0 gap-2", compact && "w-full justify-items-center")}>
          <p className="text-[13px]">Scan with a camera. It takes one scan and then stops working.</p>
          <p className="w-full truncate font-mono text-[11px] text-muted-foreground select-text" title={share.url}>{share.url}</p>
          <p className="text-[13px] text-muted-foreground">Expires in <span role="timer" className="font-medium text-foreground tabular-nums">{countdown(left)}</span></p>
          <div className={cn("flex flex-wrap gap-2", compact && "justify-center")}>
            <Button small onClick={() => attempt(() => copy(share.url), "Link copied")}><CopyIcon />Copy link</Button>
            <Button small look="danger" onClick={revoke}>Revoke</Button>
          </div>
        </div>
      </div>
    );

  return (
    <div className="grid gap-2.5">
      <div className="grid grid-cols-2 gap-2">
        <Select label="How long the link works" value={life} options={Object.keys(LIFE)} format={(v) => LIFE[v]} onChange={setLife} />
        <Select label="What to make of the scan" value={goal} options={["any", ...Object.keys(GOAL_NAMES)]} format={(v) => (v === "any" ? "As scanned" : GOAL_NAMES[v as ScanGoal])} onChange={setGoal} />
      </div>
      <label className="flex items-center justify-between gap-3 text-[13px]">
        <span>Let your AI coach the capture<span className="block text-muted-foreground">Uses your subscription. It never builds anything without your OK.</span></span>
        <Switch label="Let your AI coach the capture" on={coach} onChange={setCoach} />
      </label>
      <Button look="solid" disabled={busy} onClick={make}>{busy ? "Making the link" : "Make a one-time link"}</Button>
    </div>
  );
}

/** The window behind “Scan 3D” where there are no sensors to scan with. */
export function ScanModal() {
  const open = use((s) => s.scanOpen);
  const dropped = use((s) => s.scanFile);
  const pick = use((s) => s.pick);
  const close = () => use.setState({ scanOpen: false });
  // A bundle that was dropped onto the window is sent right away, once.
  useEffect(() => {
    if (!dropped) return;
    use.setState({ scanFile: null });
    startUpload(dropped, { base: apiBase(), token: apiToken(), paired: { pick, allowCoach: false } });
  }, [dropped]);
  const show = (design: string, version: number) => { close(); go({ name: "studio", design, version }); };
  return (
    <Modal wide open={open} onClose={close} title="Scan with a phone or upload a scan">
      <div className="grid gap-5 sm:grid-cols-2">
        <section>
          <h3 className="mb-1 flex items-center gap-2 font-semibold"><SmartphoneIcon className="size-4" />From a phone</h3>
          <p className="mb-3 text-[13px] text-muted-foreground">{phone ? "Use this phone's own sensors." : "The Plinth app scans with LiDAR or depth sensors. Any browser can send an exported scan."}</p>
          {phone ? <Button look="solid" className="w-full" onClick={() => { close(); openScanner(); }}>Open the scanner</Button> : <ShareLink compact />}
        </section>
        <section>
          <h3 className="mb-1 font-semibold">From this {phone ? "phone" : "computer"}</h3>
          <p className="mb-3 text-[13px] text-muted-foreground">A scan bundle with its scan.json inside.</p>
          <ScanUploader base={apiBase()} token={apiToken()} paired={{ pick, allowCoach: false }} onOpen={show} />
        </section>
      </div>
    </Modal>
  );
}
