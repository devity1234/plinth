export type Pick = { provider: string; model: string; effort?: string | null };
export type Engine = "auto" | "cad" | "blender" | "import";
export type StageState = "idle" | "running" | "passed" | "failed" | "skipped";
export type Check = { name: string; level: "ok" | "warn" | "fail"; detail: string };
export type Stage = { id: string; state: StageState; detail: string; checks: Check[] };
export type Param = { key: string; label: string; value: number; min: number; max: number; step?: number | null };
/** What the person cares about most. */
export type Goal = "normal" | "mix" | "plastic" | "time" | "strong";
export type Options = { goal: Goal; autoMaterial: boolean; autoColour: boolean; /** The AI may use more than one colour. */ several: boolean; byHand: boolean; hollow: boolean; walls: number; machine: string; material: string; quality: string; infill: number; supports: boolean | null; colour: string; /** One part on every plate, instead of as many as fit. */ apart: boolean };
export type Slice = { options: Options; minutes: number; grams: number; metres: number; cost: number; layers: number; supports: boolean };
/** Something that prints in parts, spread over plates that print one after the other. `ink` is the colour everything on it has: 0 the model's, 1 the first painted one. */
export type Parts = { parts: number; pins: number; plain: number; plates: { parts: number; minutes: number; grams: number; layers: number; names: string[]; ink: number | null }[]; list: Item[]; steps: Step[] };
/** A part and its triangles in together.stl, where everything is in its place. */
export type Item = { name: string; plate: number; from: number; count: number; ink: number | null };
/** `into` is the way these parts move when they are put on. All zeros is where a group begins. */
export type Step = { moves: number[]; into: [number, number, number]; how: string };
/** One measured dimensional check on a fitted part or phone case. */
export type DimItem = {
  label: string;
  measuredMm?: number | null;
  target: string;
  status: "ok" | "warn" | "fail";
  detail: string;
};
/** Room around a device in mm per side. Negative is pressed together, null is open. */
export type Fitted = {
  name: string;
  case: boolean;
  sides?: number | null;
  ends?: number | null;
  corners?: number | null;
  thick?: number | null;
  rim: number;
  scorePct?: number | null;
  verdict?: "pass" | "warn" | "fail" | null;
  innerMm?: [number, number, number] | null;
  outerMm?: [number, number, number] | null;
  targetMm?: [number, number, number] | null;
  cameraLipMm?: number | null;
  screenRaisedMm?: number | null;
  dims?: DimItem[];
};
export type Status = "working" | "approve" | "ready" | "review" | "failed" | "cancelled";
export type Version = {
  n: number; parent: number | null; prompt: string; kind: "prompt" | "edit" | "remix" | "resize" | "import"; engine: Engine; pick: Pick | null;
  createdAt: string; status: Status; stages: Stage[]; attempt: number; notes: string; params: Param[];
  stats: { size: [number, number, number]; volumeCm3: number; triangles: number; needsSupports: boolean } | null;
  issues: { views: number[]; problem: string; fix: string }[]; options: Options; paint: string[]; why: string; slice: Slice | null; /** The parts the AI planned. Empty for one piece. */ build: { name: string }[]; fits: Fitted[]; /** Only the rim of a case, to try the fit. */ rim: boolean; parts: Parts | null; approved: boolean; autoPrint: string | null; images: string[]; log: string[]; error: string | null;
  /** Set when the version comes from a 3D scan. */
  scan?: ScanRef | null;
};
export type Design = { id: string; title: string; createdAt: string; updatedAt: string; remixedFrom: { design: string; version: number; title: string } | null; source: Source | null; starred: boolean; versions: Version[] };
export type Source = { url: string; site: string; title: string; author: string; license: string };
/** What a model site says about a model. */
export type Page = { url: string; site: string; title: string; cover: string; author: string; license: string; minutes: number | null; grams: number | null };
export type Link = { via: "lan"; url: string; key: string } | { via: "cloud"; serial: string; device: string } | { via: "sm2"; host: string; token: string } | { via: "virtual" };
export type Printer = { id: string; name: string; link: Link; machine: string; tool: number; plateClear: boolean; /** What it held when it last answered. */ spools: Filament[] };
export type Filament = { material: string; brand: string; colour: string; loaded: boolean };
export type Live = { state: string; message: string; file: string; progress: number; elapsed: number; layer: number | null; layers: number | null; nozzles: [number, number][]; bed: [number, number] | null; filaments: Filament[] };
export type JobState = "waiting" | "sending" | "printing" | "done" | "failed" | "cancelled";
export type Job = { id: string; design: string; version: number; plate: number | null; /** The names of what lies on that plate. */ parts: string[]; title: string; printer: string; state: JobState; addedAt: string; startedAt: string | null; endedAt: string | null; file: string; minutes: number; grams: number; sent: number; error: string | null };
export type Settings = { reviewer: Pick | null; maxAttempts: number; remote: boolean; pricePerKg: number; currency: string; defaults: Options; slicerPath: string | null; blenderPath: string | null; updates: boolean; autostart: boolean; phoneMessages: string | null; watchPrints: boolean; /** Whether one-time links may take a scan from a browser. */ webScanEnabled?: boolean; /** The https address those links use, for a tunnel or a domain. */ webScanOrigin?: string | null };
export type Totals = { prints: number; minutes: number; grams: number };
/** A newer Plinth. */
export type Release = { version: string; notes: string };
export type Tool = { id: string; name: string; purpose: string; path: string | null; installable: boolean };
export type Model = { id: string; name: string; about: string; older: boolean; efforts: string[]; defaultEffort: string | null };
/** A subscription being connected: what it is doing, its sign-in page, and what went wrong. */
export type Connecting = { id: string; text: string; url: string | null; code: boolean; error: string | null };
export type Provider = { id: string; name: string; ready: boolean; plan?: string; problem?: string; models: Model[] };
export type Choices = { machine: string; materials: string[]; qualities: string[]; heads: number };

// ---- 3D scans. The shapes follow docs/scan-architecture.md and docs/scan-v1.schema.json.

export type ScanGoal = "clone_mesh" | "clone_cad" | "build_around";
export type ScanMode = "object" | "area" | "macro";
export type Vec3 = [number, number, number];
export type Verdict = "pass" | "fail" | "inconclusive";
export type PhysicalVerification = "unverified" | "independently_checked";
export type AuditSummary = { verdict: Verdict; scorePct: number | null; physicalVerification?: PhysicalVerification };
export type ScanRef = {
  sessionId: string; goal: ScanGoal; mode: ScanMode; referenceId: string;
  /** Changes whenever the reconstruction does, unlike the attempt number, which starts over after a retry. */
  revision: string;
  phase: string;
  /** 0 to 100 over the whole run, from the first byte sent to the sliced model. */
  percent: number;
  previewRevision?: string | null;
  auditSummary?: AuditSummary | null;
  /** Waiting for the owner, for example before a web upload may use their AI subscription. */
  requiresOwnerAction?: boolean;
  /** It came in through a one-time link. */
  shared?: boolean;
};
export type ScanEventType = "progress" | "preview" | "audit" | "done" | "review" | "failed" | "cancelled" | "reset";
export type ScanProgressEvent = {
  /** The scan session. */
  id: string;
  designId?: string | null; version?: number | null; runId: string; seq: number; phase: string; percent: number; attempt: number; detail: string; previewRevision?: string | null;
  /** The name of the event on the stream. */
  type?: ScanEventType;
};
/** Measurements of one direction. Null where the engine could not measure. */
export type AuditStats = {
  samples: number; areaMm2: number; knownAreaPct: number | null; meanMm: number | null; rmsMm: number | null; p50Mm: number | null; p95Mm: number | null; maxSampleMm: number | null; within05Pct: number | null; within10Pct: number | null;
};
export type AuditMeasure = {
  refToModel: AuditStats; modelToRef: AuditStats; symmetric: AuditStats;
  /** Model minus scan along X, Y and Z. */
  deltaSizeMm: Vec3; volumeDeltaPct: number | null; sampledHausdorffMm: number;
  /** Lower and upper bound of the true Hausdorff distance. */
  boundsMm: [number, number] | null;
};
export type AuditIssue = { code: string; featureId?: string | null; atMm?: number[] | null; detail: string };
/** A flat face or a round detail found on a surface. */
export type ScanFeature = { id: string; kind: "plane" | "hole" | "pocket" | "cylinder"; centerMm: Vec3; axis: Vec3; radiusMm: number | null; areaMm2: number; rmsMm: number; lengthMm: number | null };
/** A detail of the scan and the nearest one of its kind on the model. `errorMm` is the larger of the move and the size change. */
export type FeatureComparison = { id: string; target: ScanFeature; measured: ScanFeature | null; errorMm: number | null };
/** How a part built around a scanned object fits it. */
export type FitReport = {
  scorePct: number | null; requestedClearanceMm: number; minimumSampleGapMm: number | null;
  /** How far the gap is from the wanted one. */
  error: AuditStats;
  tightSamples: number; looseSamples: number; penetrationSamples: number; supportedAreaMm2: number;
  insertion: "sampled_clear" | "blocked" | "unverified";
};
export type AuditReport = {
  schemaVersion: 1; kind: "clone" | "fit"; verdict: Verdict; modelSha256: string; referenceSha256: string; policySha256: string; runId: string; toleranceMm: number; scorePct: number | null;
  raw: AuditMeasure | null;
  /** After a small best-fit move. Only to find the cause of an error; it never changes the verdict. */
  rigid: { matrixRowMajor: number[]; overlapPct: number; measured: AuditMeasure | null } | null;
  uncertaintyMm: number | null; physicalVerification: PhysicalVerification; features: FeatureComparison[]; fit: FitReport | null; issues: AuditIssue[];
  heatmap: { url: string; corners: number; metric: "absolute" | "signed" | "clearance_error"; sha256: string } | null;
};
export type CoachResponse = { completeness: number; quality: number; missingAngles: string[]; warnings: string[]; coachingTip: string; readyToFinish: boolean };
/** A one-time link that lets one browser send one scan. */
export type ScanShare = { shareId: string; url: string; expiresAt: string | number };
