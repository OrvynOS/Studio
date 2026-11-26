//! GPU model renderers end to end, with the stand-in model (studio-mock-model) installed the way an
//! operator installs a real one (STUDIO_MODELS_FILE): jobs are checked before anything runs, the
//! model gets job.json/actions.json/segments.json, outputs are checked (a real PLY, a real MP4),
//! tier limits hold, and a model that isn't installed or delivers nothing is reported clearly.
//! Needs ffmpeg (FFMPEG_PATH / FFPROBE_PATH, or on PATH).

use orvyn_studio::{config, pipeline, spec::Limits};
use serde_json::json;

fn studio() -> Limits {
    Limits { max_render_seconds: 600, max_video_seconds: 60.0, max_width: 1920, max_height: 1080, max_output_mb: 500.0 }
}

#[tokio::test(flavor = "multi_thread")]
async fn model_renderers() {
    let data = std::env::temp_dir().join(format!("orvyn-studio-models-{}", std::process::id()));
    std::fs::create_dir_all(&data).unwrap();
    let mock = env!("CARGO_BIN_EXE_studio-mock-model");
    let models = data.join("models.json");
    let ff = std::env::var("FFMPEG_PATH").unwrap_or_else(|_| "ffmpeg".into());
    std::fs::write(
        &models,
        serde_json::to_vec(&json!({
            "lyra": { "renderer": "world-3d", "command": [mock, "{job}", "{out}"], "about": "stand-in" },
            "yume": { "renderer": "world-video", "command": [mock, "{job}", "{out}", ff] },
            "helios": { "renderer": "long-video", "command": [mock, "{job}", "{out}", ff] },
            // Installed, but writes nothing useful.
            "longlive": { "renderer": "long-video", "command": [mock, "missing-job.json", "{out}"] }
        }))
        .unwrap(),
    )
    .unwrap();
    unsafe {
        std::env::set_var("STUDIO_KEY", "studio-test-key-0123456789abcdef0123456789");
        std::env::set_var("DATA_DIR", &data);
        std::env::set_var("STUDIO_CLASS", "gpu");
        std::env::set_var("STUDIO_MODELS_FILE", &models);
        std::env::set_var("STUDIO_UNSAFE_NO_SANDBOX", "yes");
    }
    config::set(config::Config::from_env().unwrap());
    let c = config::get();
    if c.ffmpeg.is_none() || c.ffprobe.is_none() {
        eprintln!("skipped: needs ffmpeg and ffprobe");
        return;
    }
    let caps = config::capabilities(c);
    for r in ["world-3d", "world-video", "long-video"] {
        assert!(caps.available.contains(&r), "{r}: {:?}", caps.missing);
    }
    assert_eq!(caps.models["long-video"], vec!["helios".to_string(), "longlive".to_string()]);

    // A small PNG to start from (any valid image).
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAFklEQVR4nGP4z8DAwMDAxMDAwMDAAAANBAEBvlAjWQAAAABJRU5ErkJggg==";
    let image = json!({ "name": "start.png", "content": format!("data:image/png;base64,{png}") });

    // ---- world-3d ----
    let w = pipeline::render("world-3d", json!({ "model": "lyra", "image": "start.png", "files": [image] }), studio()).await;
    assert!(w.ok, "world-3d: {:?} {}", w.error, w.log);
    let ply = w.files.iter().find(|f| f.name == "scene.ply").expect("scene.ply");
    assert!(ply.check.ok && ply.check.notes.iter().any(|n| n.contains("2000 Gaussian splats")), "{:?}", ply.check.notes);

    // ---- world-video: a walk ----
    let v = pipeline::render(
        "world-video",
        json!({ "model": "yume", "image": "start.png", "prompt": "a misty pine forest at dawn", "width": 640, "height": 360,
                "actions": [{ "keys": "w", "seconds": 2 }, { "keys": "w+right", "seconds": 1.5 }, { "keys": "none", "seconds": 0.5 }], "files": [image] }),
        studio(),
    )
    .await;
    assert!(v.ok, "world-video: {:?} {}", v.error, v.log);
    let mp4 = v.files.iter().find(|f| f.name == "world.mp4").expect("world.mp4");
    assert!(mp4.check.ok, "{:?}", mp4.check.notes);
    assert!(v.log.contains("4s"), "the model got the path's length: {}", v.log);

    // ---- long-video: a timeline ----
    let l = pipeline::render("long-video", json!({ "model": "helios", "segments": [{ "prompt": "a lighthouse at night, waves", "seconds": 3 }, { "prompt": "dawn breaks over the lighthouse", "seconds": 3 }] }), studio()).await;
    assert!(l.ok && l.files.iter().any(|f| f.name == "world.mp4" && f.check.ok), "long-video: {:?}", l.error);

    // ---- refused before running ----
    let checks = [
        ("world-video", json!({ "model": "yume", "image": "start.png", "actions": [{ "keys": "jump", "seconds": 1 }], "files": [image] }), "keys are"),
        ("world-video", json!({ "model": "yume", "actions": [{ "keys": "w", "seconds": 1 }] }), "image the world starts from"),
        ("world-3d", json!({ "model": "lyra", "image": "nope.png" }), "image must name one of the files"),
        ("long-video", json!({ "model": "helios", "segments": [] }), "1–100 segments"),
        ("world-3d", json!({ "model": "lyra", "prompt": "x", "options": { "cmd": { "rm": "-rf" } } }), "options are"),
        ("world-video", json!({ "model": "veo", "image": "start.png", "actions": [{ "keys": "w", "seconds": 1 }], "files": [image] }), "isn't installed"),
    ];
    for (r, spec, want) in checks {
        let x = pipeline::render(r, spec, studio()).await;
        assert!(!x.ok && x.error.as_deref().unwrap_or("").contains(want), "{r}: expected {want:?}, got {:?}", x.error);
    }

    // ---- tier limits ----
    let mut short = studio();
    short.max_video_seconds = 3.0;
    let too_long = pipeline::render("long-video", json!({ "model": "helios", "segments": [{ "prompt": "the sea, slowly", "seconds": 5 }] }), short).await;
    assert!(!too_long.ok && too_long.error.unwrap().contains("longer than this tier"), "tier");

    // ---- a model that delivers nothing ----
    let broken = pipeline::render("long-video", json!({ "model": "longlive", "segments": [{ "prompt": "the sea, slowly", "seconds": 2 }] }), studio()).await;
    assert!(!broken.ok, "a failing model is an error");
    eprintln!("model renderers: ok");
}

#[test]
fn ply_checks() {
    use orvyn_studio::checks::check_ply;
    let good = b"ply\nformat ascii 1.0\nelement vertex 2\nproperty float x\nproperty float y\nproperty float z\nend_header\n0 0 0\n1 1 1\n";
    assert!(check_ply(good).ok);
    assert!(!check_ply(b"ply\nformat ascii 1.0\nelement vertex 0\nproperty float x\nend_header\n").ok);
    let mut cut = b"ply\nformat binary_little_endian 1.0\nelement vertex 10\nproperty float x\nend_header\n".to_vec();
    cut.extend([0u8; 12]);
    assert!(!check_ply(&cut).ok, "short binary data is caught");
    assert!(!check_ply(b"solid not a ply").ok);
}
