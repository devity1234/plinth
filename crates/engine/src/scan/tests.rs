use super::*;
use crate::mesh::*;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, net::SocketAddr};
use tokio_util::sync::CancellationToken;

fn fixture(dir: &std::path::Path) -> (Vec<u8>, schema::Manifest, schema::Request) {
    let path = dir.join("box.zip");
    let exe = if cfg!(windows) { "python" } else { "python3" };
    assert!(std::process::Command::new(exe)
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/scan-fixture.py"))
        .arg(&path)
        .status()
        .unwrap()
        .success());
    let mut zip = schema::archive(&path, false).unwrap();
    let m: schema::Manifest = serde_json::from_reader(zip.by_name("scan.json").unwrap()).unwrap();
    let req = schema::Request {
        capture_id: m.capture_id.clone(),
        schema_version: 1,
        device: m.device.clone(),
        sensors: m.sensors.clone(),
        mode: m.mode.clone(),
        build_goal: m.build_goal.clone(),
        prompt: m.prompt.clone(),
        expected_bytes: None,
        pick: None,
        allow_coach: None,
    };
    (fs::read(path).unwrap(), m, req)
}
#[test]
fn reject_invalid_capture() {
    let dir = tempfile::tempdir().unwrap();
    let (_, m, r) = fixture(dir.path());
    m.validate(&r).unwrap();
    for path in [
        "../f000001.stl",
        "F000001.stl",
        "f000001.STL",
        "f000001.zip",
        "f000001.obj/..",
        "f000001.stl\0",
    ] {
        assert!(!schema::basename(path));
    }
    let mut x = m.clone();
    x.meshes[0].mesh_to_world.quaternion_xyzw[2] = 0.2;
    assert!(x.validate(&r).is_err());
    let mut x = m.clone();
    x.files.push(x.files[0].clone());
    assert!(x.validate(&r).is_err());
    let mut x = m.clone();
    x.bounds.max[1] = x.bounds.min[1];
    assert!(x.validate(&r).is_err());
    let mut x = m.clone();
    x.files[0].sha256 = "abc".into();
    assert!(x.validate(&r).is_err());
    let mut x = serde_json::to_value(m).unwrap();
    x.as_object_mut().unwrap().remove("gravity");
    assert!(serde_json::from_value::<schema::Manifest>(x).is_err());
    assert!(serde_json::from_str::<schema::Bounds>(r#"{"min":[0,0,0],"max":[1,1,1],"min":[0,0,0]}"#).is_err());
}
#[test]
fn tsdf_synthetic_box_front() {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut m, _) = fixture(dir.path());
    m.bounds = schema::Bounds {
        min: [-0.025, -0.025, 0.09],
        max: [0.025, 0.025, 0.11],
    };
    m.gravity = Some([0., 0., -1.]);
    m.caliper = None;
    m.meshes.clear();
    m.keyframes=serde_json::from_value(json!([{"timeUs":0,"tracking":"normal","cameraToWorld":{"translationM":[0,0,0],"quaternionXyzw":[0,0,0,1]},
 "depth":{"path":"f000002.d16","timeUs":0,"source":"lidar","intrinsics":{"width":64,"height":64,"fx":100,"fy":100,"cx":31.5,"cy":31.5},"encoding":"u16le_z","unitMm":1}}])).unwrap();
    fs::write(
        dir.path().join("f000002.d16"),
        (0..4096)
            .flat_map(|i| {
                if (12..52).contains(&(i % 64)) && (12..52).contains(&(i / 64)) {
                    100u16
                } else {
                    0u16
                }
                .to_le_bytes()
            })
            .collect::<Vec<_>>(),
    )
    .unwrap();
    let cal = fusion::Calibration::new(&m);
    let field = fusion::fuse(&m, dir.path(), &cal, &CancellationToken::new()).unwrap();
    assert!(field.mesh.t.len() > 400);
    assert!(field.mesh.v.iter().all(|v| v[2].abs() < 0.0001));
    assert!(field.mesh.t.iter().all(|t| field.mesh.normal(t)[2] < -0.99));
    assert_eq!(field.mesh.t.len(), field.support.len());
    assert_eq!(fusion::confidence(true, 1), 0.5);
    assert_eq!(fusion::confidence(false, 255), 1.);
    m.gravity = Some([0., 0., 1.]);
    let cal = fusion::Calibration::new(&m);
    assert_eq!(fusion::apply(cal.rotation, [0., 0., 1.]), [0., 0., -1.]);
}
#[test]
fn analytic_measurements() {
    let m = Mesh::from_soup(&shapes::cuboid([0.; 3], [10., 20., 30.]));
    let v = features::properties(&m);
    assert_eq!(v["areaMm2"], 2200.);
    assert_eq!(v["volumeCm3"], 6.);
    assert_eq!(v["principalExtentsMm"], json!([30., 20., 10.]));
    let d = tempfile::tempdir().unwrap();
    let sections = features::sections(&m, d.path()).unwrap();
    assert!((sections["sections"][0]["paths"][0]["areaMm2"].as_f64().unwrap() - 200.).abs() < 1e-4);
}
async fn serve(app: Shared, web: bool) -> String {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let router = if web {
        http::router(app, true)
    } else {
        crate::server::router(app)
    };
    tokio::spawn(async move {
        axum::serve(l, router.into_make_service_with_connect_info::<SocketAddr>())
            .await
            .unwrap();
    });
    format!("http://{addr}/api")
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fixture_upload_audit_and_replay() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let (zip, _, r) = fixture(tmp.path());
    let app = App::open(tmp.path().to_owned())?;
    let base = serve(app.clone(), false).await;
    let token = app.saved.lock().token.clone();
    let client = reqwest::Client::new();
    let start = || {
        client
            .post(format!("{base}/scans/session"))
            .bearer_auth(&token)
            .json(&r)
    };
    let response = start().send().await?;
    assert_eq!(response.status(), 201);
    let sid = response.json::<Value>().await?["id"].as_str().unwrap().to_string();
    assert_eq!(start().send().await?.json::<Value>().await?["id"], sid);
    let sha = format!("{:x}", Sha256::digest(&zip));
    let route = format!("{base}/scans/{sid}/upload");
    let upload = |hash: &str| {
        client
            .post(&route)
            .bearer_auth(&token)
            .header("Content-Type", "application/octet-stream")
            .header("Content-Range", format!("bytes 0-{}/{}", zip.len() - 1, zip.len()))
            .header("X-Chunk-SHA256", hash)
            .header("X-Bundle-SHA256", &sha)
            .body(zip.clone())
    };
    assert_eq!(upload(&"0".repeat(64)).send().await?.status(), 422);
    let response = upload(&sha).send().await?;
    let status = response.status();
    let receipt = response.json::<Value>().await?;
    assert_eq!(status, 202, "{receipt}");
    let id = receipt["designId"].as_str().unwrap();
    assert_eq!(upload(&sha).send().await?.json::<Value>().await?, receipt);
    assert_eq!(app.designs.lock().len(), 1);
    let model = format!("{base}/designs/{id}/1");
    assert_eq!(
        client
            .get(format!("{model}/audit?token={token}"))
            .send()
            .await?
            .status(),
        401
    );
    let v = tokio::time::timeout(std::time::Duration::from_secs(120), async {
        loop {
            let v = app.version(id, 1).unwrap();
            if v.status != Status::Working {
                return v;
            }
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        }
    })
    .await?;
    assert!(v.scan.as_ref().unwrap().audit_summary.is_some(), "{:?}", v.error);
    let report = client
        .get(format!("{model}/audit"))
        .bearer_auth(&token)
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    assert_eq!(report["verdict"], "inconclusive", "{report}");
    assert_eq!(report["scorePct"], 100.);
    assert_eq!(report["raw"]["refToModel"]["areaMm2"], 2200.);
    let bin = client
        .get(format!(
            "{model}/audit/heatmap?model={}",
            report["modelSha256"].as_str().unwrap()
        ))
        .bearer_auth(&token)
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    assert_eq!(bin.len(), 260);
    assert_eq!(&bin[..4], b"PLHA");
    let preview = client
        .get(format!("{model}/scan-preview"))
        .bearer_auth(&token)
        .send()
        .await?
        .error_for_status()?
        .bytes()
        .await?;
    assert_eq!(Mesh::read(&preview, "stl")?.bounds(), ([-5., -10., 0.], [5., 10., 30.]));
    assert!(!v.approved && v.auto_print.is_none() && app.saved.lock().queue.is_empty());
    let backup = tmp.path().join("copy.zip");
    crate::backup::save(&app, &backup)?;
    let target = tempfile::tempdir()?;
    let restored = App::open(target.path().into())?;
    assert_eq!(crate::backup::restore(&restored, &backup)?, (1, 0));
    let restored_version = restored.version(id, 1).unwrap();
    assert!(!restored_version.approved && !target.path().join("scan-private").exists());
    ensure_printable(&restored, id, &restored_version)?;
    fs::write(app.folder(id, 1).join("model.stl"), b"changed")?;
    assert_eq!(
        client
            .get(format!("{model}/audit"))
            .bearer_auth(&token)
            .send()
            .await?
            .status(),
        409
    );
    Ok(())
}
#[tokio::test]
async fn scoped_share_and_multipart() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let (zip, _, r) = fixture(tmp.path());
    let app = App::open(tmp.path().into())?;
    app.change(|s| {
        s.settings.remote = true;
        s.settings.web_scan_enabled = true;
        s.settings.web_scan_origin = Some("https://scan.example".into());
    });
    let owner = app.saved.lock().token.clone();
    let base = serve(app.clone(), false).await;
    let public = serve(app.clone(), true).await;
    let c = reqwest::Client::new();
    let share = c
        .post(format!("{base}/scans/shares"))
        .bearer_auth(&owner)
        .json(&json!({}))
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    let invite = share["url"].as_str().unwrap().split_once("#scan=").unwrap().1;
    let create = || {
        c.post(format!("{public}/scans/session"))
            .bearer_auth(invite)
            .header("host", "scan.example")
            .json(&r)
    };
    assert_eq!(
        create()
            .header("origin", "https://wrong.example")
            .send()
            .await?
            .status(),
        401
    );
    let result = create().send().await?.error_for_status()?.json::<Value>().await?;
    let token = result["sessionToken"].as_str().unwrap();
    let sid = result["id"].as_str().unwrap();
    assert_eq!(create().send().await?.status(), 401);
    assert_eq!(
        c.get(format!("{base}/state")).bearer_auth(token).send().await?.status(),
        401
    );
    assert_eq!(
        c.get(format!("{public}/state"))
            .header("host", "scan.example")
            .bearer_auth(&owner)
            .send()
            .await?
            .status(),
        404
    );
    let part = reqwest::multipart::Part::bytes(zip.clone()).file_name("box.zip");
    let receipt = c
        .post(format!("{public}/scans/{sid}/upload"))
        .header("host", "scan.example")
        .bearer_auth(token)
        .header("x-bundle-sha256", format!("{:x}", Sha256::digest(&zip)))
        .multipart(reqwest::multipart::Form::new().part("bundle", part))
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    let design = receipt["designId"].as_str().unwrap();
    assert!(app.version(design, 1).unwrap().scan.unwrap().shared);
    assert_eq!(
        c.delete(format!("{base}/scans/shares/{}", share["shareId"].as_str().unwrap()))
            .bearer_auth(&owner)
            .send()
            .await?
            .status(),
        204
    );
    assert_eq!(
        c.get(format!("{base}/scans/{sid}"))
            .bearer_auth(token)
            .send()
            .await?
            .status(),
        401
    );
    for t in app.running.lock().values() {
        t.cancel();
    }
    Ok(())
}

#[tokio::test]
async fn optional_blender_metric_round_trip() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let app = App::open(tmp.path().into())?;
    let Some(blender) = crate::tools::blender(&app) else {
        return Ok(());
    };
    let (_, mut m, _) = fixture(tmp.path());
    m.meshes[0].path = "f000001.usdz".into();
    m.meshes[0].meters_per_unit = None;
    let script="import bpy, os; bpy.ops.wm.read_factory_settings(use_empty=True); bpy.ops.mesh.primitive_cube_add(size=1,location=(.005,.010,.015)); bpy.context.object.scale=(.01,.02,.03); bpy.ops.wm.usd_export(filepath=os.path.abspath('f000001.usdz'))";
    let output = crate::tools::command(blender)
        .current_dir(tmp.path())
        .args([
            "--background",
            "--factory-startup",
            "--disable-autoexec",
            "--python-exit-code",
            "9",
            "--python-expr",
            script,
        ])
        .output()
        .await?;
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    schema::archive(&tmp.path().join("f000001.usdz"), true)?;
    formats::preprocess(&app, &m, tmp.path()).await?;
    let field = formats::load(&m, tmp.path(), &fusion::Calibration::new(&m), &CancellationToken::new())?;
    for (x, y) in field.mesh.size().into_iter().zip([10., 20., 30.]) {
        assert!((x - y).abs() < 0.001);
    }
    Ok(())
}

#[tokio::test]
async fn local_coach_and_session_cancel() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let (_, _, r) = fixture(tmp.path());
    let app = App::open(tmp.path().into())?;
    let owner = app.saved.lock().phone_token.clone();
    let base = serve(app.clone(), false).await;
    let c = reqwest::Client::new();
    let result = c
        .post(format!("{base}/scans/session"))
        .bearer_auth(&owner)
        .json(&r)
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    let sid = result["id"].as_str().unwrap();
    let telemetry = json!({"seq":4,"timeUs":100,"coverage":{"azimuthBins":2,"elevationBins":1,"hits":[2,0],"trackingFraction":1.0,"validDepthFraction":0.75},"tracking":"normal","blurFraction":0.0,"occlusionFraction":0.25});
    let mut jpeg = std::io::Cursor::new(vec![]);
    image::RgbImage::new(4, 4).write_to(&mut jpeg, image::ImageFormat::Jpeg)?;
    let form = reqwest::multipart::Form::new()
        .text("telemetry", telemetry.to_string())
        .part("snapshot", reqwest::multipart::Part::bytes(jpeg.into_inner()));
    let result = c
        .post(format!("{base}/scans/{sid}/analyze"))
        .bearer_auth(&owner)
        .multipart(form)
        .send()
        .await?
        .error_for_status()?;
    assert_eq!(result.headers()["x-coach-source"], "local");
    assert_eq!(result.headers()["x-coach-seq"], "4");
    let advice = result.json::<Value>().await?;
    assert_eq!(advice["completeness"], 50);
    assert_eq!(advice["quality"], 90);
    assert_eq!(advice["readyToFinish"], false);
    assert_eq!(
        c.delete(format!("{base}/scans/{sid}"))
            .bearer_auth(&owner)
            .send()
            .await?
            .status(),
        204
    );
    assert!(!tmp.path().join("scan-inbox").join(sid).exists());
    Ok(())
}

#[tokio::test]
async fn restart_truncates_uncommitted_tail_and_resumes() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let (_, _, r) = fixture(tmp.path());
    let app = App::open(tmp.path().into())?;
    let base = serve(app.clone(), false).await;
    let token = app.saved.lock().token.clone();
    let client = reqwest::Client::new();
    let sid = client
        .post(format!("{base}/scans/session"))
        .bearer_auth(&token)
        .json(&r)
        .send()
        .await?
        .json::<Value>()
        .await?["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let data = vec![1u8; 8 << 20];
    let sha = format!("{:x}", Sha256::digest(&data));
    let url = format!("{base}/scans/{sid}");
    let send = || {
        client
            .post(format!("{url}/upload"))
            .bearer_auth(&token)
            .header("Content-Type", "application/octet-stream")
            .header("Content-Range", "bytes 0-8388607/8388609")
            .header("X-Bundle-SHA256", "a".repeat(64))
            .header("X-Chunk-SHA256", &sha)
            .body(data.clone())
    };
    for _ in 0..2 {
        let res = send().send().await?.error_for_status()?.json::<Value>().await?;
        assert_eq!(res["nextOffset"], 8388608);
    }
    let path = tmp.path().join("scan-inbox").join(&sid).join("bundle.part");
    fs::OpenOptions::new().write(true).open(&path)?.set_len(8388612)?;
    let recovered = App::open(tmp.path().into())?;
    let base = serve(recovered, false).await;
    assert_eq!(path.metadata()?.len(), 8388608);
    let status = client
        .get(format!("{base}/scans/{sid}"))
        .bearer_auth(&token)
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    assert_eq!(status["nextOffset"], 8388608);
    let mut stream = client
        .get(format!("{base}/scans/{sid}/events"))
        .bearer_auth(&token)
        .send()
        .await?
        .error_for_status()?;
    let bytes = stream.chunk().await?.unwrap();
    assert!(String::from_utf8_lossy(&bytes).contains("event: progress"));
    Ok(())
}

#[test]
fn sphere_depth_tracks_curvature_and_outward_normals() {
    let tmp = tempfile::tempdir().unwrap();
    let (_, mut m, _) = fixture(tmp.path());
    m.caliper = None;
    m.meshes.clear();
    m.bounds = schema::Bounds {
        min: [-0.03, -0.03, 0.07],
        max: [0.03, 0.03, 0.13],
    };
    m.keyframes=serde_json::from_value(json!([{"timeUs":1,"tracking":"normal","cameraToWorld":{"translationM":[0,0,0],"quaternionXyzw":[0,0,0,1]},"depth":{"path":"f000001.d16","timeUs":1,"source":"lidar","intrinsics":{"width":80,"height":80,"fx":150,"fy":150,"cx":39.5,"cy":39.5},"encoding":"u16le_z","unitMm":0.1}}])).unwrap();
    let bytes = (0..6400)
        .flat_map(|i| {
            let x = ((i % 80) as f64 - 39.5) / 150.;
            let y = ((i / 80) as f64 - 39.5) / 150.;
            let a = 1. + x * x + y * y;
            let disc = 10000. - a * 9600.;
            let z = if disc > 0. {
                ((100. - disc.sqrt()) * 10. / a).round() as u16
            } else {
                0
            };
            z.to_le_bytes()
        })
        .collect::<Vec<_>>();
    fs::write(tmp.path().join("f000001.d16"), bytes).unwrap();
    let field = fusion::fuse(&m, tmp.path(), &fusion::Calibration::new(&m), &CancellationToken::new()).unwrap();
    let average = field
        .mesh
        .v
        .iter()
        .map(|&p| (dot(p, p).sqrt() - 20.).abs())
        .sum::<f32>()
        / field.mesh.v.len() as f32;
    assert!(average < 0.4, "{average}");
    let outward = field
        .mesh
        .t
        .iter()
        .filter(|t| dot(field.mesh.tri(t)[0], field.mesh.normal(t)) > 0.)
        .count();
    assert!(outward * 100 > field.mesh.t.len() * 96);
}

#[test]
fn closed_cavity_keeps_its_inward_shell() {
    let mut soup = shapes::cuboid([0.; 3], [20.; 3]);
    soup.extend(shapes::cuboid([5.; 3], [15.; 3]));
    let clean = cleanup::clean(&Mesh::from_soup(&soup), 0.1, false, &[]).unwrap();
    assert!(cleanup::closed(&clean.mesh));
    assert!((clean.mesh.volume().0 - 7000.).abs() < 0.001);
}

#[test]
fn hostile_archives_are_refused_before_extraction() -> anyhow::Result<()> {
    use std::io::Write;
    let tmp = tempfile::tempdir()?;
    for (i, name) in [
        "../f000001.obj",
        "f000001.stl/evil",
        "F000001.stl",
        "f000001.zip",
        "f000001.obj",
    ]
    .into_iter()
    .enumerate()
    {
        let path = tmp.path().join(format!("bad{i}.zip"));
        let mut zip = zip::ZipWriter::new(fs::File::create(&path)?);
        zip.start_file(
            name,
            zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
        )?;
        zip.write_all(&vec![0; 1 << 20])?;
        zip.finish()?;
        assert!(schema::archive(&path, false).is_err());
    }
    Ok(())
}
