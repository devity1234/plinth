//! Everything that is saved to disk or sent to the interface.

use crate::{checks::{Check, Stats}, mesh::V3};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub type Time = DateTime<Utc>;

/// Which AI answers: a subscription, one of its models and how hard it thinks.
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Pick {
    pub provider: String,
    pub model: String,
    #[serde(default)]
    pub effort: Option<String>,
}

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    /// Let the AI choose between the two.
    Auto,
    Cad,
    Blender,
    /// A file the user dropped in; there is no script behind it.
    Import,
}

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Working,
    /// Passed every check and is sliced. Nothing more happens until the user has looked at it and approved.
    Approve,
    /// Approved and sliced: may be printed.
    Ready,
    /// A check still fails; the user decides.
    Review,
    Failed,
    Cancelled,
}

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum StageState {
    Idle,
    Running,
    Passed,
    Failed,
    Skipped,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Stage {
    pub id: String,
    pub state: StageState,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub checks: Vec<Check>,
}

pub const STAGES: [&str; 5] = ["model", "mesh", "print", "angles", "slice"];

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Issue {
    /// 1-based numbers into render::VIEWS.
    #[serde(default)]
    pub views: Vec<usize>,
    pub problem: String,
    #[serde(default)]
    pub fix: String,
}

/// A number the script exposes, so a design can be resized without asking the AI.
#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Param {
    pub key: String,
    #[serde(default)]
    pub label: String,
    pub value: f64,
    pub min: f64,
    pub max: f64,
    #[serde(default)]
    pub step: Option<f64>,
}

/// What the person cares about most. The AI designs for it and picks print settings that serve it.
#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Goal {
    /// Exactly the settings the person chose, nothing tuned.
    #[default]
    Normal,
    Mix,
    Plastic,
    Time,
    Strong,
}

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SliceOptions {
    #[serde(default)]
    pub goal: Goal,
    /// The AI picks the plastic, from what is loaded where that is known.
    #[serde(default)]
    pub auto_material: bool,
    /// The AI picks the colour too, until the person does.
    #[serde(default)]
    pub auto_colour: bool,
    /// The person changed layers, infill, walls or the inside themselves, so the AI leaves those alone.
    #[serde(default)]
    pub by_hand: bool,
    /// Air inside, with thin branches only where a top surface needs holding up.
    #[serde(default)]
    pub hollow: bool,
    /// Lines around the outside. 0 is what the layer profile says.
    #[serde(default)]
    pub walls: u8,
    /// Orca profile names.
    pub machine: String,
    pub material: String,
    pub quality: String,
    #[serde(default = "default_infill")]
    pub infill: u8,
    /// None lets the overhang check decide.
    #[serde(default)]
    pub supports: Option<bool>,
    #[serde(default = "default_colour")]
    pub colour: String,
    /// Every part of a build gets a plate of its own.
    #[serde(default)]
    pub apart: bool,
    /// The AI may colour areas of its own accord. Otherwise only when it is asked for colours.
    #[serde(default)]
    pub several: bool,
}
fn default_infill() -> u8 {
    15
}
fn default_colour() -> String {
    "#2F6FDE".into()
}

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Slice {
    pub options: SliceOptions,
    pub minutes: u32,
    pub grams: f32,
    pub metres: f32,
    pub cost: f32,
    pub layers: u32,
    pub supports: bool,
}

/// One plate of a print that takes several, with its own files in plates/1, plates/2 and so on.
#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Plate {
    pub parts: u32,
    pub minutes: u32,
    pub grams: f32,
    pub layers: u32,
    /// What lies on it, by name.
    #[serde(default)]
    pub names: Vec<String>,
    /// Set when all of it has one colour: 0 is the model's own, 1 the first painted one.
    #[serde(default)]
    pub ink: Option<u8>,
}

/// How something that is printed in parts goes together.
#[derive(Clone, Serialize, Deserialize, Debug, Default)]
pub struct Parts {
    pub parts: u32,
    pub pins: u32,
    /// Places where two parts meet without room for a pin.
    pub plain: u32,
    pub plates: Vec<Plate>,
    #[serde(default)]
    pub list: Vec<Item>,
    #[serde(default)]
    pub steps: Vec<Step>,
}
/// One part, and where its triangles are in together.stl, which shows everything in its place.
#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Item {
    pub name: String,
    /// The plate it is printed on, from 1.
    pub plate: u32,
    pub from: u32,
    pub count: u32,
    #[serde(default)]
    pub ink: Option<u8>,
}
/// One thing to do when putting it together.
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Step {
    /// Numbers of the parts that are put on together.
    pub moves: Vec<u32>,
    /// Which way they move. All zeros is where a group begins.
    pub into: V3,
    #[serde(default)]
    pub how: String,
}

/// One audited dimensional measurement on a fitted model.
#[derive(Clone, Serialize, Deserialize, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct DimItem {
    pub label: String,
    pub measured_mm: Option<f32>,
    pub target: String,
    pub status: String, // "ok" | "warn" | "fail"
    pub detail: String,
}

/// Room between a device and the model around it, in mm per side. Negative is pressed together, None is open.
#[derive(Clone, Serialize, Deserialize, Debug, Default)]
#[serde(default)]
pub struct Fitted {
    pub name: String,
    pub case: bool,
    pub sides: Option<f32>,
    pub ends: Option<f32>,
    /// The corner that is furthest off.
    pub corners: Option<f32>,
    /// Between the back and the rim over the screen, together.
    pub thick: Option<f32>,
    /// How far the rim reaches over the edge.
    pub rim: f32,
    #[serde(rename = "scorePct", default)]
    pub score_pct: Option<u8>,
    #[serde(rename = "verdict", default)]
    pub verdict: Option<String>,
    #[serde(rename = "innerMm", default)]
    pub inner_mm: Option<[f32; 3]>,
    #[serde(rename = "outerMm", default)]
    pub outer_mm: Option<[f32; 3]>,
    #[serde(rename = "targetMm", default)]
    pub target_mm: Option<[f32; 3]>,
    #[serde(rename = "cameraLipMm", default)]
    pub camera_lip_mm: Option<f32>,
    #[serde(rename = "screenRaisedMm", default)]
    pub screen_raised_mm: Option<f32>,
    #[serde(rename = "dims", default)]
    pub dims: Vec<DimItem>,
}

/// A part the AI planned, with its triangles in model.stl. They are in the order in which they go together.
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Component {
    pub name: String,
    #[serde(default)]
    pub from: u32,
    pub count: u32,
    /// The side that lies on the plate.
    #[serde(default)]
    pub down: Option<V3>,
    /// Which way it moves when it is put on. None: it is not joined to anything.
    #[serde(default)]
    pub into: Option<V3>,
    #[serde(default)]
    pub how: String,
    #[serde(default)]
    pub colour: Option<String>,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ScanRef {
    pub session_id: String,
    pub goal: String,
    pub mode: String,
    pub reference_id: String,
    pub revision: String,
    pub phase: String,
    pub percent: u8,
    #[serde(default)]
    pub preview_revision: Option<String>,
    #[serde(default)]
    pub audit_summary: Option<Value>,
    #[serde(default)]
    pub requires_owner_action: bool,
    #[serde(default)]
    pub shared: bool,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Version {
    #[serde(default, skip_serializing_if="Option::is_none")]
    pub scan: Option<ScanRef>,
    pub n: u32,
    pub parent: Option<u32>,
    /// What the user asked for in this version.
    pub prompt: String,
    pub kind: Kind,
    pub engine: Engine,
    pub pick: Option<Pick>,
    pub created_at: Time,
    pub status: Status,
    pub stages: Vec<Stage>,
    pub attempt: u32,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub params: Vec<Param>,
    pub stats: Option<Stats>,
    #[serde(default)]
    pub issues: Vec<Issue>,
    pub options: SliceOptions,
    /// Colours painted onto parts of the model. Where they go is in paint.json.
    #[serde(default)]
    pub paint: Vec<String>,
    /// Why the AI picked these print settings.
    #[serde(default)]
    pub why: String,
    /// For several plates this is all of them together.
    pub slice: Option<Slice>,
    /// The parts of a build, as designed. Empty for something in one piece.
    #[serde(default)]
    pub build: Vec<Component>,
    /// The devices it has to fit, and how much room was measured around them.
    #[serde(default)]
    pub fits: Vec<Fitted>,
    /// Only the rim of a case, to try the fit before printing all of it.
    #[serde(default)]
    pub rim: bool,
    /// Set when it is printed in parts, because it was designed that way or does not fit the printer in one go.
    #[serde(default)]
    pub parts: Option<Parts>,
    /// The user looked at the model and said yes. Without this it never gets into a print queue.
    #[serde(default)]
    pub approved: bool,
    /// Goes to this printer's queue once it is approved.
    pub auto_print: Option<String>,
    #[serde(default)]
    pub images: Vec<String>,
    #[serde(default)]
    pub log: Vec<String>,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Prompt,
    Edit,
    Remix,
    Resize,
    Import,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Origin {
    pub design: String,
    pub version: u32,
    pub title: String,
}

/// Where a model from the web came from, so its maker stays credited.
#[derive(Clone, Serialize, Deserialize, Debug, Default)]
pub struct Source {
    pub url: String,
    pub site: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub license: String,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Design {
    pub id: String,
    pub title: String,
    pub created_at: Time,
    pub updated_at: Time,
    pub remixed_from: Option<Origin>,
    #[serde(default)]
    pub source: Option<Source>,
    #[serde(default)]
    pub starred: bool,
    pub versions: Vec<Version>,
}

// ---------------------------------------------------------------- printers

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(tag = "via", rename_all = "lowercase")]
pub enum Link {
    /// Snapmaker U1 (or any Klipper printer) on this network.
    Lan { url: String, #[serde(default)] key: String },
    /// Snapmaker U1 through the user's Snapmaker account.
    Cloud { serial: String, device: String },
    /// Snapmaker 2.0 (A150, A250, A350) on this network.
    Sm2 { host: String, #[serde(default)] token: String },
    /// Pretend printer for trying things out.
    Virtual,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Printer {
    pub id: String,
    pub name: String,
    pub link: Link,
    pub machine: String,
    /// Toolhead that holds the filament to use, 0-based.
    #[serde(default)]
    pub tool: u8,
    /// The user confirmed the plate is empty. Nothing starts without this.
    #[serde(default)]
    pub plate_clear: bool,
    /// The job that answer was given for.
    #[serde(default)]
    pub clear_for: Option<String>,
    /// What it held when it was last on, so its colours are known while it is off.
    #[serde(default)]
    pub spools: Vec<Filament>,
}

#[derive(Clone, Serialize, Deserialize, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Live {
    /// offline, idle, printing, paused, done, cancelled, error
    pub state: String,
    pub message: String,
    pub file: String,
    pub progress: f32,
    pub elapsed: u32,
    pub layer: Option<u32>,
    pub layers: Option<u32>,
    pub nozzles: Vec<[f32; 2]>,
    pub bed: Option<[f32; 2]>,
    /// What each toolhead holds, where the printer knows.
    pub filaments: Vec<Filament>,
}

#[derive(Clone, Serialize, Deserialize, Debug, Default, PartialEq)]
pub struct Filament {
    pub material: String,
    pub brand: String,
    pub colour: String,
    pub loaded: bool,
}

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum JobState {
    Waiting,
    Sending,
    Printing,
    Done,
    Failed,
    Cancelled,
}

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: String,
    pub design: String,
    pub version: u32,
    /// Which plate of a print that takes several, from 1. None is a print in one go.
    #[serde(default)]
    pub plate: Option<u32>,
    /// The parts on that plate, by name.
    #[serde(default)]
    pub parts: Vec<String>,
    pub title: String,
    pub printer: String,
    pub state: JobState,
    pub added_at: Time,
    pub started_at: Option<Time>,
    pub ended_at: Option<Time>,
    /// Name of the file on the printer; how a running print is matched to its job.
    pub file: String,
    pub minutes: u32,
    pub grams: f32,
    #[serde(default)]
    pub sent: f32,
    #[serde(default)]
    pub error: Option<String>,
}

// ---------------------------------------------------------------- settings

#[derive(Clone, Serialize, Deserialize, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// Who does the all-angle check. None: the AI that made the model, in a fresh conversation.
    pub reviewer: Option<Pick>,
    pub max_attempts: u32,
    /// Let other devices on this network (iPhone, laptop) connect with the pairing link.
    pub remote: bool,
    #[serde(default)]
    pub web_scan_enabled: bool,
    #[serde(default)]
    pub web_scan_origin: Option<String>,
    pub price_per_kg: f32,
    pub currency: String,
    pub defaults: SliceOptions,
    pub slicer_path: Option<String>,
    pub blender_path: Option<String>,
    /// Look for newer versions of Plinth.
    pub updates: bool,
    /// Start Plinth together with the computer, so phones and the queue find it. The desktop app sees to it.
    pub autostart: bool,
    /// The ntfy channel for messages to the phone. None is off.
    pub phone_messages: Option<String>,
    /// Let the AI look at running prints through the camera and pause one that has gone wrong.
    pub watch_prints: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            reviewer: None,
            max_attempts: 4,
            remote: false,
            web_scan_enabled: false,
            web_scan_origin: None,
            price_per_kg: 20.0,
            currency: "$".into(),
            defaults: SliceOptions {
                goal: Goal::Mix,
                auto_material: true,
                auto_colour: true,
                by_hand: false,
                hollow: false,
                walls: 0,
                machine: "Snapmaker U1 (0.4 nozzle)".into(),
                material: "Snapmaker PLA SnapSpeed @U1 0.4 nozzle".into(),
                quality: "0.20mm Standard @Snapmaker U1 (0.4 nozzle)".into(),
                infill: 15,
                supports: None,
                colour: default_colour(),
                apart: false,
                several: false,
            },
            slicer_path: None,
            blender_path: None,
            updates: true,
            autostart: false,
            phone_messages: None,
            watch_prints: false,
        }
    }
}

/// Everything printed so far. Kept apart from the queue, whose finished prints can be cleared.
#[derive(Clone, Copy, Serialize, Deserialize, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Totals {
    pub prints: u32,
    pub minutes: f64,
    pub grams: f64,
}
impl Totals {
    pub fn add(&mut self, j: &Job) {
        // How long it really took, where that is known.
        let took = j.started_at.zip(j.ended_at).map_or(j.minutes as f64, |(a, b)| (b - a).num_seconds() as f64 / 60.0);
        (self.prints, self.minutes, self.grams) = (self.prints + 1, self.minutes + took, self.grams + j.grams as f64);
    }
}

#[derive(Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Saved {
    /// The key of the window on this computer.
    pub token: String,
    /// The key in the pairing code. A new one locks out every device that was paired with the old one.
    pub phone_token: String,
    pub totals: Option<Totals>,
    pub settings: Settings,
    pub printers: Vec<Printer>,
    pub queue: Vec<Job>,
}

/// One message to every open window.
pub fn event(kind: &str, data: impl Serialize) -> String {
    let data = serde_json::to_value(data).unwrap_or(Value::Null);
    serde_json::json!({ "type": kind, "data": data }).to_string()
}
