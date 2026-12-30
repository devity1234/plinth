//! Capture protocol. Reject invalid files before starting a converter or publishing a design.
use anyhow::{ensure, Result};
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
};
pub type D = [f64; 3];
pub const MAX: u64 = 512 << 20;
fn nullable<'de, T: Deserialize<'de>, S: Deserializer<'de>>(d: S) -> Result<Option<T>, S::Error> {
    Option::deserialize(d)
}
fn present<'de, T: Deserialize<'de>, S: Deserializer<'de>>(d: S) -> Result<Option<T>, S::Error> {
    T::deserialize(d).map(Some)
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Device {
    pub platform: String,
    pub model: String,
    pub os_version: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Bounds {
    pub min: D,
    pub max: D,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Pose {
    pub translation_m: D,
    pub quaternion_xyzw: [f64; 4],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Caliper {
    pub point_a: D,
    pub point_b: D,
    pub known_mm: f64,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub uncertainty_mm: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Coverage {
    pub azimuth_bins: usize,
    pub elevation_bins: usize,
    pub hits: Vec<u16>,
    #[serde(deserialize_with = "nullable")]
    pub valid_depth_fraction: Option<f64>,
    #[serde(deserialize_with = "nullable")]
    pub tracking_fraction: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Fit {
    pub regions: Vec<Bounds>,
    pub clearance_mm: f64,
    pub tolerance_mm: f64,
    #[serde(deserialize_with = "nullable")]
    pub insertion_direction: Option<D>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Asset {
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Intrinsics {
    pub width: usize,
    pub height: usize,
    pub fx: f64,
    pub fy: f64,
    pub cx: f64,
    pub cy: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Confidence {
    pub path: String,
    pub encoding: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Depth {
    pub path: String,
    pub time_us: u64,
    pub source: String,
    pub intrinsics: Intrinsics,
    pub encoding: String,
    pub unit_mm: f64,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub confidence: Option<Confidence>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Rgb {
    pub path: String,
    pub time_us: u64,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub intrinsics: Option<Intrinsics>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub rgb_to_world: Option<Pose>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Frame {
    pub time_us: u64,
    pub tracking: String,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub camera_to_world: Option<Pose>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub depth: Option<Depth>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub rgb: Option<Rgb>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub gravity: Option<D>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub angular_speed_rad_s: Option<f64>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub pressure_pa: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Surface {
    pub path: String,
    pub mesh_to_world: Pose,
    #[serde(deserialize_with = "nullable")]
    pub meters_per_unit: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Manifest {
    pub schema_version: u8,
    pub capture_id: String,
    pub captured_at: String,
    pub device: Device,
    pub sensors: Vec<String>,
    pub mode: String,
    pub build_goal: String,
    pub prompt: String,
    pub world: String,
    #[serde(deserialize_with = "nullable")]
    pub gravity: Option<D>,
    pub bounds: Bounds,
    #[serde(deserialize_with = "nullable")]
    pub caliper: Option<Caliper>,
    pub coverage: Coverage,
    pub keyframes: Vec<Frame>,
    pub meshes: Vec<Surface>,
    pub files: Vec<Asset>,
    #[serde(default, deserialize_with = "present", skip_serializing_if = "Option::is_none")]
    pub fit: Option<Fit>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    pub schema_version: u8,
    pub capture_id: String,
    pub device: Device,
    pub sensors: Vec<String>,
    pub mode: String,
    pub build_goal: String,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pick: Option<crate::model::Pick>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_coach: Option<bool>,
}

pub fn hex(s: &str, n: usize) -> bool {
    s.len() == n && s.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
pub fn goal(s: &str) -> bool {
    matches!(s, "clone_mesh" | "clone_cad" | "build_around")
}
pub fn tracking(s: &str) -> bool {
    matches!(s, "normal" | "limited" | "lost" | "unposed")
}
fn positive(x: f64) -> bool {
    x > 0. && x <= 1e6
}
fn vector(p: D) -> bool {
    p.iter().all(|x| x.abs() <= 1e6)
}
pub fn length(p: D) -> f64 {
    p.iter().map(|v| v * v).sum::<f64>().sqrt()
}
pub fn gravity(p: D) -> bool {
    (length(p) - 1.).abs() <= 1e-4
}
pub fn basename(s: &str) -> bool {
    let Some((a, ext)) = s.split_once('.') else {
        return false;
    };
    a.len() == 7
        && a.starts_with('f')
        && a.as_bytes()[1..].iter().all(u8::is_ascii_digit)
        && matches!(ext, "jpg" | "png" | "d16" | "c8" | "stl" | "obj" | "ply" | "usdz")
}
impl Coverage {
    pub fn valid(&self) -> bool {
        (1..=72).contains(&self.azimuth_bins)
            && (1..=36).contains(&self.elevation_bins)
            && self.hits.len() == self.azimuth_bins * self.elevation_bins
            && [self.valid_depth_fraction, self.tracking_fraction]
                .into_iter()
                .flatten()
                .all(|f| (0.0..=1.).contains(&f))
    }
}
impl Request {
    pub fn valid(&self) -> bool {
        let ios = self.device.platform == "ios";
        self.schema_version == 1
            && hex(&self.capture_id, 32)
            && (ios || self.device.platform == "android")
            && (1..=128).contains(&self.device.model.chars().count())
            && (1..=64).contains(&self.device.os_version.chars().count())
            && self.sensors.iter().collect::<HashSet<_>>().len() == self.sensors.len()
            && self.sensors.iter().all(|s| match s.as_str() {
                "lidar" | "true_depth" | "object_capture" => ios,
                "arcore_raw_depth" => !ios,
                "imu" | "barometer" | "rgb" => true,
                _ => false,
            })
            && matches!(self.mode.as_str(), "object" | "area" | "macro")
            && goal(&self.build_goal)
            && self.prompt.chars().count() <= 8192
            && self.expected_bytes.is_none_or(|n| (1..=MAX).contains(&n))
    }
}
impl Pose {
    fn valid(&self) -> bool {
        vector(self.translation_m)
            && self.quaternion_xyzw.iter().all(|x| x.abs() <= 1.)
            && (self.quaternion_xyzw.iter().map(|x| x * x).sum::<f64>().sqrt() - 1.).abs() <= 1e-4
    }
}
impl Bounds {
    fn valid(&self) -> bool {
        vector(self.min) && vector(self.max) && (0..3).all(|i| self.min[i] < self.max[i])
    }
    pub fn contains(&self, p: D) -> bool {
        (0..3).all(|i| p[i] >= self.min[i] && p[i] <= self.max[i])
    }
}
impl Intrinsics {
    fn valid(&self, max: usize) -> bool {
        (1..=8192).contains(&self.width)
            && (1..=8192).contains(&self.height)
            && self.width * self.height <= max
            && positive(self.fx)
            && positive(self.fy)
            && (-0.5..=self.width as f64).contains(&self.cx)
            && (-0.5..=self.height as f64).contains(&self.cy)
    }
}
impl Manifest {
    pub fn validate(&self, r: &Request) -> Result<()> {
        ensure!(
            r.valid()
                && self.schema_version == 1
                && self.capture_id == r.capture_id
                && self.device == r.device
                && self.sensors == r.sensors
                && self.mode == r.mode
                && self.build_goal == r.build_goal
                && self.prompt == r.prompt,
            "Session mismatch"
        );
        ensure!(
            self.world == "right_handed_m"
                && self.bounds.valid()
                && self.gravity.is_none_or(gravity)
                && self.coverage.valid(),
            "Invalid coordinate frame or coverage"
        );
        ensure!(
            regex::Regex::new(r"^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(\.[0-9]{1,9})?Z$")?
                .is_match(&self.captured_at),
            "Expected UTC timestamp"
        );
        chrono::DateTime::parse_from_rfc3339(&self.captured_at)?;
        if let Some(a) = &self.caliper {
            let d = length([0, 1, 2].map(|i| a.point_b[i] - a.point_a[i]));
            ensure!(
                vector(a.point_a)
                    && vector(a.point_b)
                    && positive(a.known_mm)
                    && a.uncertainty_mm.is_none_or(positive)
                    && d >= 0.0001
                    && (0.25..=4.).contains(&(a.known_mm / (1000. * d))),
                "Invalid scale anchors"
            );
        }
        ensure!(
            self.fit.is_some() == (self.build_goal == "build_around"),
            "Missing or unexpected fit policy"
        );
        if let Some(f) = &self.fit {
            ensure!(
                (1..=16).contains(&f.regions.len())
                    && f.regions.iter().all(|b| b.valid()
                        && (0..3).all(|i| b.max[i] >= self.bounds.min[i] && b.min[i] <= self.bounds.max[i]))
                    && (0.0..=1000.).contains(&f.clearance_mm)
                    && positive(f.tolerance_mm)
                    && f.insertion_direction.is_none_or(|p| vector(p) && length(p) > 1e-8),
                "Invalid fit parameters"
            );
        }
        ensure!(
            (1..=6148).contains(&self.files.len()) && self.meshes.len() <= 4 && self.keyframes.len() <= 2048,
            "Asset limits"
        );
        let mut files = HashMap::new();
        for f in &self.files {
            ensure!(
                basename(&f.path)
                    && hex(&f.sha256, 64)
                    && (1..=MAX).contains(&f.bytes)
                    && files.insert(&f.path, f.bytes).is_none(),
                "Invalid or duplicate file"
            )
        }
        for m in &self.meshes {
            ensure!(
                files.remove(&m.path).is_some()
                    && m.mesh_to_world.valid()
                    && match m.path.split_once('.').unwrap().1 {
                        "stl" | "obj" | "ply" => m.meters_per_unit.is_some_and(positive),
                        "usdz" => m.meters_per_unit.is_none(),
                        _ => false,
                    },
                "Invalid surface"
            );
        }
        let mut last = None;
        let mut times = HashSet::new();
        let mut usable = false;
        for f in &self.keyframes {
            ensure!(
                f.time_us <= 86400000000
                    && last.is_none_or(|t| f.time_us > t)
                    && tracking(&f.tracking)
                    && f.camera_to_world.as_ref().is_none_or(Pose::valid)
                    && f.gravity.is_none_or(gravity)
                    && f.angular_speed_rad_s.is_none_or(|x| (0.0..=1000.).contains(&x))
                    && f.pressure_pa.is_none_or(|x| x > 0. && x <= 200000.)
                    && (f.depth.is_some() || f.rgb.is_some()),
                "Invalid keyframe"
            );
            last = Some(f.time_us);
            if let Some(d) = &f.depth {
                let ar = d.source == "arcore_raw_depth";
                ensure!(
                    f.camera_to_world.is_some()
                        && d.time_us <= 86400000000
                        && times.insert(d.time_us)
                        && d.intrinsics.valid(4_000_000)
                        && d.encoding == "u16le_z"
                        && positive(d.unit_mm)
                        && matches!(d.source.as_str(), "arcore_raw_depth" | "true_depth" | "lidar")
                        && self.sensors.contains(&d.source)
                        && (!ar || d.unit_mm == 1.),
                    "Invalid depth calibration"
                );
                let n = (d.intrinsics.width * d.intrinsics.height) as u64;
                ensure!(
                    d.path.ends_with(".d16") && files.remove(&d.path) == Some(2 * n),
                    "Invalid depth length"
                );
                if let Some(c) = &d.confidence {
                    ensure!(
                        c.path.ends_with(".c8")
                            && files.remove(&c.path) == Some(n)
                            && c.encoding == if ar { "u8_255" } else { "arkit_012" },
                        "Invalid confidence"
                    )
                }
                usable |= f.tracking == "normal";
            }
            if let Some(c) = &f.rgb {
                ensure!(
                    (c.path.ends_with(".jpg") || c.path.ends_with(".png"))
                        && files.remove(&c.path).is_some()
                        && c.time_us <= 86400000000
                        && c.intrinsics.is_some() == c.rgb_to_world.is_some()
                        && c.intrinsics.as_ref().is_none_or(|k| k.valid(24_000_000))
                        && c.rgb_to_world.as_ref().is_none_or(Pose::valid),
                    "Invalid RGB image"
                );
            }
        }
        ensure!(
            files.is_empty() && (usable || !self.meshes.is_empty()),
            "Provide a metric mesh or tracked depth"
        );
        Ok(())
    }
}
pub fn photo(bytes: &[u8], ext: Option<&str>) -> Result<(u32, u32)> {
    let fmt = image::guess_format(bytes)?;
    ensure!(
        matches!(
            (fmt, ext),
            (image::ImageFormat::Png, None | Some("png")) | (image::ImageFormat::Jpeg, None | Some("jpg"))
        ),
        "Image format mismatch"
    );
    let (w, h) = image::ImageReader::with_format(std::io::Cursor::new(bytes), fmt).into_dimensions()?;
    ensure!(
        w > 0 && h > 0 && w <= 8192 && h <= 8192 && w as u64 * h as u64 <= 24_000_000,
        "Image resolution limit"
    );
    Ok((w, h))
}

// Validate the count before ZipArchive allocates its index. V1 excludes split archives,
// ZIP64 directories and archive comments. Duplicate names may be merged by zip.
pub fn archive(path: &Path, usd: bool) -> Result<zip::ZipArchive<File>> {
    let mut f = File::open(path)?;
    let size = f.metadata()?.len();
    ensure!((22..=MAX).contains(&size), "ZIP size");
    f.seek(SeekFrom::End(-22))?;
    let mut end = [0; 22];
    f.read_exact(&mut end)?;
    let count = u16::from_le_bytes(end[10..12].try_into()?) as usize;
    let len = u32::from_le_bytes(end[12..16].try_into()?) as u64;
    let offset = u32::from_le_bytes(end[16..20].try_into()?) as u64;
    ensure!(
        &end[..8] == b"PK\x05\x06\0\0\0\0"
            && end[8..10] == end[10..12]
            && (1..=6149).contains(&count)
            && len <= 4 << 20
            && offset + len + 22 == size
            && end[20..] == [0, 0],
        "Invalid ZIP directory"
    );
    f.seek(SeekFrom::Start(offset))?;
    let mut names = HashSet::new();
    for _ in 0..count {
        let mut h = [0; 46];
        f.read_exact(&mut h)?;
        let word = |i: usize| u16::from_le_bytes([h[i], h[i + 1]]);
        ensure!(
            &h[..4] == b"PK\x01\x02" && word(8) & 1 == 0 && (1..=255).contains(&word(28)),
            "Invalid ZIP entry"
        );
        let mut name = vec![0; word(28) as usize];
        f.read_exact(&mut name)?;
        let s = std::str::from_utf8(&name)?;
        ensure!(
            names.insert(s.to_ascii_lowercase())
                && if usd {
                    s.split('/').all(|v| {
                        !v.is_empty()
                            && !v.starts_with('.')
                            && v.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
                    }) && matches!(
                        s.rsplit('.').next(),
                        Some("usd" | "usdc" | "usda" | "png" | "jpg" | "jpeg")
                    )
                } else {
                    s == "scan.json" || basename(s)
                },
            "Invalid archive path"
        );
        f.seek(SeekFrom::Current(i64::from(word(30)) + i64::from(word(32))))?;
    }
    ensure!(f.stream_position()? == offset + len, "Invalid ZIP length");
    f.rewind()?;
    let mut z = zip::ZipArchive::new(f)?;
    ensure!(z.len() == count, "ZIP count mismatch");
    let mut expanded = 0;
    for i in 0..count {
        let a = z.by_index(i)?;
        expanded += a.size();
        ensure!(
            a.size() <= MAX
                && expanded <= 1 << 30
                && a.size() <= a.compressed_size().saturating_mul(100).max(65536)
                && a.is_file()
                && !a.encrypted()
                && a.unix_mode().is_none_or(|m| matches!(m & 0o170000, 0 | 0o100000))
                && (a.compression() == zip::CompressionMethod::Stored
                    || (!usd && a.compression() == zip::CompressionMethod::Deflated))
                && names.contains(&a.name().to_ascii_lowercase())
                && a.name_raw() == a.name().as_bytes(),
            "Unsupported ZIP entry"
        );
    }
    Ok(z)
}
pub fn unpack(path: &Path, dir: &Path, r: &Request) -> Result<Manifest> {
    let mut z = archive(path, false)?;
    let mut bytes = vec![];
    z.by_name("scan.json")?.take((4 << 20) + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 4 << 20, "Manifest too large");
    let m: Manifest = serde_json::from_slice(&bytes)?;
    m.validate(r)?;
    ensure!(z.len() == 1 + m.files.len(), "Undeclared ZIP entries");
    std::fs::create_dir_all(dir)?;
    let mut buf = [0u8; 65536];
    for asset in &m.files {
        let mut file = z.by_name(&asset.path)?;
        ensure!(file.size() == asset.bytes, "Invalid length");
        let out = dir.join(&asset.path);
        let mut dest = File::create(&out)?;
        let mut sha = Sha256::new();
        let mut n = 0;
        loop {
            let k = file.read(&mut buf)?;
            if k == 0 {
                break;
            }
            n += k as u64;
            ensure!(n <= asset.bytes, "Expansion limit");
            sha.update(&buf[..k]);
            dest.write_all(&buf[..k])?;
        }
        dest.sync_all()?;
        drop(dest);
        ensure!(
            n == asset.bytes && format!("{:x}", sha.finalize()) == asset.sha256,
            "Invalid asset digest"
        );
        match asset.path.split_once('.').unwrap().1 {
            ext @ ("jpg" | "png") => {
                ensure!(n <= 32 << 20, "Image too large");
                let dim = photo(&std::fs::read(out)?, Some(ext))?;
                if let Some(k) = m
                    .keyframes
                    .iter()
                    .filter_map(|f| f.rgb.as_ref())
                    .find(|c| c.path == asset.path)
                    .and_then(|c| c.intrinsics.as_ref())
                {
                    ensure!(dim == (k.width as u32, k.height as u32), "Image dimensions differ");
                }
            }
            "usdz" => {
                archive(&out, true)?;
            }
            "c8" if m.device.platform == "ios" => {
                ensure!(std::fs::read(out)?.iter().all(|&x| x <= 2), "Bad confidence")
            }
            "stl" | "ply" | "obj" => ensure!(n <= 128 << 20, "Mesh size limit"),
            _ => {}
        }
    }
    crate::store::write_atomic(&dir.join("scan.json"), &bytes)?;
    Ok(m)
}
