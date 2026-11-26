//! Orvyn Studio with real renders (needs Chromium and ffmpeg: CHROME_PATH, FFMPEG_PATH,
//! FFPROBE_PATH or on PATH):
//! - diagram → SVG, PNG (2x) and an Excalidraw scene whose arrows bind to their shapes;
//! - HTML stills at two viewports; a blank page fails its check; requests to the internet blocked;
//! - HTML video on virtual time is frame-accurate and repeatable;
//! - a Reel film renders with its captions;
//! - tier limits: no video on Basic, too long, too large, too many MB;
//! - ffmpeg generates a clip; design review finds what's wrong with a page;
//! - missing renderers say why; a bad spec is refused before running.

use std::path::PathBuf;

use orvyn_studio::{config, pipeline, spec::Limits};
use serde_json::json;

fn basic() -> Limits {
    Limits { max_render_seconds: 120, max_video_seconds: 0.0, max_width: 2560, max_height: 2560, max_output_mb: 50.0 }
}
fn pro() -> Limits {
    Limits { max_render_seconds: 900, max_video_seconds: 180.0, max_width: 1920, max_height: 1920, max_output_mb: 500.0 }
}

fn read(r: &pipeline::RenderResult, name: &str) -> Vec<u8> {
    std::fs::read(pipeline::output_path(&r.id, name).unwrap_or_else(|| panic!("{name} not kept"))).unwrap()
}

fn summary(r: &pipeline::RenderResult) -> String {
    if r.ok {
        r.files.iter().map(|f| format!("{} ({})", f.name, f.check.notes.join("; "))).collect::<Vec<_>>().join(", ")
    } else {
        r.error.clone().unwrap_or_default()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn studio_renders() {
    if reel::browser::find_chrome().is_none() || std::env::var_os("FFMPEG_PATH").is_none() {
        eprintln!("skipped: needs Chromium and FFMPEG_PATH");
        return;
    }
    let data = std::env::temp_dir().join(format!("orvyn-studio-test-{}", std::process::id()));
    unsafe {
        std::env::set_var("STUDIO_KEY", "studio-test-key-0123456789abcdef0123456789");
        std::env::set_var("DATA_DIR", &data);
    }
    config::set(config::Config::from_env().unwrap());
    let caps = config::capabilities(config::get());
    for r in ["diagram", "html-still", "design-review", "ffmpeg", "html-video", "reel"] {
        assert!(caps.available.contains(&r), "{r} unavailable: {:?}", caps.missing);
    }
    let ffmpeg = config::get().ffmpeg.clone().unwrap();

    // ---- Diagram ----
    let d = pipeline::render(
        "diagram",
        json!({ "width": 760, "height": 300, "style": "sketch", "elements": [
            { "id": "agent", "type": "rect", "x": 30, "y": 100, "w": 180, "h": 90, "label": "Agent", "fill": "#ffd8a8" },
            { "id": "studio", "type": "ellipse", "x": 290, "y": 90, "w": 190, "h": 110, "label": "Orvyn Studio" },
            { "id": "client", "type": "diamond", "x": 560, "y": 85, "w": 170, "h": 120, "label": "Checks pass?" },
            { "type": "arrow", "from": "agent", "to": "studio", "label": "spec" },
            { "type": "arrow", "from": "studio", "to": "client", "label": "files" },
            { "type": "text", "x": 250, "y": 20, "w": 260, "h": 30, "label": "How a creative job is delivered", "fontSize": 22 } ] }),
        basic(),
    )
    .await;
    assert!(d.ok && d.files.len() == 3, "diagram: {}", summary(&d));
    let scene: serde_json::Value = serde_json::from_slice(&read(&d, "diagram.excalidraw")).unwrap();
    let arrows: Vec<_> = scene["elements"].as_array().unwrap().iter().filter(|e| e["type"] == "arrow").collect();
    assert_eq!(arrows[0]["startBinding"]["elementId"], "agent");
    assert_eq!(arrows[1]["endBinding"]["elementId"], "client");
    let png = read(&d, "diagram.png");
    assert_eq!((u32::from_be_bytes(png[16..20].try_into().unwrap()), u32::from_be_bytes(png[20..24].try_into().unwrap())), (1520, 600));
    let svg = String::from_utf8(read(&d, "diagram.svg")).unwrap();
    assert!(svg.contains("Checks pass?") && !svg.contains("<script"));
    assert!(!pipeline::render("diagram", json!({ "width": 200, "height": 200, "elements": [{ "type": "arrow", "from": "nope", "to": "x" }] }), basic()).await.ok);

    // ---- Stills ----
    let card = r##"<!doctype html><html lang="en"><head><meta charset="utf-8"><style>body{margin:0;font:600 48px system-ui;background:linear-gradient(135deg,#111,#3b2a12);color:#f5e6c8;display:grid;place-items:center;height:100vh}</style></head><body><div>Agents that earn</div></body></html>"##;
    let still = pipeline::render("html-still", json!({ "files": [{ "name": "index.html", "content": card }], "viewports": [{ "width": 1200, "height": 630 }, { "width": 1080, "height": 1080 }], "name": "card" }), basic()).await;
    assert!(still.ok && still.files.len() == 2, "stills: {}", summary(&still));
    let blank = pipeline::render("html-still", json!({ "files": [{ "name": "index.html", "content": "<!doctype html><body style='background:#fff'></body>" }], "viewports": [{ "width": 400, "height": 300 }] }), basic()).await;
    assert!(!blank.ok && blank.files[0].check.notes.iter().any(|n| n.contains("blank")), "blank: {}", summary(&blank));
    let net = pipeline::render("html-still", json!({ "files": [{ "name": "index.html", "content": card.replace("</body>", "<script src='https://cdn.example.com/x.js'></script></body>") }], "viewports": [{ "width": 600, "height": 400 }] }), basic()).await;
    assert!(net.ok && net.log.contains("cdn.example.com"), "network: {}", net.log);

    // ---- HTML video on virtual time ----
    let page = r##"<!doctype html><html><head><meta charset="utf-8"><style>body{margin:0;background:#0b0b0b;overflow:hidden}#dot{position:absolute;left:0;top:140px;width:80px;height:80px;border-radius:50%;background:#e7b562}</style><script src="/lib/gsap/gsap.min.js"></script></head><body><div id="dot"></div><script>gsap.to("#dot",{x:560,duration:2,ease:"none"});</script></body></html>"##;
    let v = pipeline::render("html-video", json!({ "files": [{ "name": "index.html", "content": page }], "width": 640, "height": 360, "fps": 30, "seconds": 2 }), pro()).await;
    assert!(v.ok && v.files[0].check.notes[0].starts_with("2.00s, h264 640x360"), "video: {}", summary(&v));
    let dot_x = |t: f64| {
        let p = pipeline::output_path(&v.id, "video.mp4").unwrap();
        let o = std::process::Command::new(&ffmpeg).args(["-v", "error", "-ss", &t.to_string(), "-i"]).arg(&p).args(["-frames:v", "1", "-vf", "crop=640:2:0:180", "-f", "rawvideo", "-pix_fmt", "rgb24", "pipe:1"]).output().unwrap().stdout;
        (0..640).find(|&x| o[x * 3] > 180 && o[x * 3 + 1] > 130 && o[x * 3 + 2] < 140).map(|x| x as i64).unwrap_or(-1)
    };
    let xs = [dot_x(0.0), dot_x(1.0), dot_x(1.9)];
    assert!(xs[0].abs() <= 4 && (xs[1] - 280).abs() <= 12 && (xs[2] - 532).abs() <= 12, "dot at {xs:?}");
    let again = pipeline::render("html-video", json!({ "files": [{ "name": "index.html", "content": page }], "width": 640, "height": 360, "fps": 30, "seconds": 2 }), pro()).await;
    assert_eq!(again.files[0].sha256, v.files[0].sha256, "repeatable");

    // ---- A Reel film ----
    let film = r##"<!doctype html><html><body><script type="module">
      import { film, clip, tween } from "/_reel/reel.js";
      const f = film({ width: 640, height: 360, fps: 24, background: "#101418" });
      f.add(clip({ for: 2, setup: (root) => { const b = document.createElement("div"); b.style.cssText = "position:absolute;top:150px;width:60px;height:60px;background:#59d0a5"; root.append(b); return b; }, draw: (b, { t }) => { b.style.left = tween(t, [0, 2], [0, 500]) + "px"; } }));
      f.captions([{ at: 0, for: 1.5, text: "Made with Reel" }]);
      f.mount();
    </script></body></html>"##;
    let r = pipeline::render("reel", json!({ "files": [{ "name": "index.html", "content": film }], "name": "film.mp4" }), pro()).await;
    assert!(r.ok && r.files.iter().any(|f| f.name == "film.mp4") && r.files.iter().any(|f| f.name == "film.srt") && r.files.iter().any(|f| f.name == "film.vtt"), "reel: {} | {}", summary(&r), r.log);
    assert!(String::from_utf8(read(&r, "film.srt")).unwrap().contains("Made with Reel"));

    // ---- Tier limits ----
    let err = |r: pipeline::RenderResult| r.error.unwrap_or_default();
    assert!(err(pipeline::render("html-video", json!({ "files": [{ "name": "index.html", "content": page }], "width": 640, "height": 360, "seconds": 1 }), basic()).await).contains("isn't included"));
    assert!(err(pipeline::render("html-video", json!({ "files": [{ "name": "index.html", "content": page }], "width": 640, "height": 360, "seconds": 400 }), pro()).await).contains("longer than"));
    assert!(err(pipeline::render("html-video", json!({ "files": [{ "name": "index.html", "content": page }], "width": 3840, "height": 2160, "seconds": 1 }), pro()).await).contains("renders up to"));
    assert!(err(pipeline::render("reel", json!({ "files": [{ "name": "index.html", "content": film }] }), basic()).await).contains("isn't included"));
    let mut tiny = basic();
    tiny.max_output_mb = 0.01;
    assert!(err(pipeline::render("html-still", json!({ "files": [{ "name": "index.html", "content": card }], "viewports": [{ "width": 2400, "height": 2400 }] }), tiny).await).contains("MB"));

    // ---- ffmpeg ----
    let clip = pipeline::render("ffmpeg", json!({ "args": ["-f", "lavfi", "-i", "testsrc2=size=640x360:rate=30:duration=3", "-f", "lavfi", "-i", "sine=frequency=440:duration=3", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest", "{out:clip.mp4}"] }), pro()).await;
    assert!(clip.ok && clip.files[0].check.notes[0].contains("audio aac"), "ffmpeg: {}", summary(&clip));
    assert!(err(pipeline::render("ffmpeg", json!({ "args": ["-i", "/etc/passwd", "{out:x.mp4}"] }), pro()).await).contains("path"));

    // ---- Design review ----
    let flawed = r##"<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Shop</title></head><body style="margin:0;font-family:system-ui"><h1>Shop</h1><h4>Deals</h4><div style="width:1200px;background:#eee">A table far too wide for a phone</div><p style="color:#aaa;background:#fff">Low-contrast grey text.</p><button style="width:16px;height:16px;padding:0">x</button><img src="/missing.png" width="80" height="40"><img src="data:image/gif;base64,R0lGODlhAQABAIAAAP///wAAACH5BAEAAAAALAAAAAABAAEAAAICRAEAOw==" width="40" height="40"><p style="font-size:10px">tiny print</p></body></html>"##;
    let review = pipeline::render("design-review", json!({ "files": [{ "name": "index.html", "content": flawed }], "widths": [375, 1440] }), basic()).await;
    assert!(review.ok, "review: {}", summary(&review));
    let report: serde_json::Value = serde_json::from_slice(&read(&review, "findings.json")).unwrap();
    let kinds: Vec<String> = report["widths"][0]["findings"].as_array().unwrap().iter().map(|f| f["kind"].as_str().unwrap().to_string()).collect();
    for k in ["horizontal-scroll", "contrast", "tap-target", "broken-image", "alt-text", "small-text", "lang", "headings"] {
        assert!(kinds.iter().any(|x| x == k), "review should find {k}: {kinds:?}");
    }
    assert!(!report["widths"][1]["findings"].as_array().unwrap().iter().any(|f| f["kind"] == "horizontal-scroll"));

    // ---- Missing renderers, bad specs ----
    let manim = pipeline::render("manim", json!({ "files": [{ "name": "scene.py", "content": "" }], "scene": "S" }), pro()).await;
    assert!(manim.error.unwrap_or_default().contains("isn't available on this Studio worker"));
    assert!(err(pipeline::render("html-video", json!({ "width": 10 }), pro()).await).starts_with("invalid html-video spec"));
    assert!(err(pipeline::render("remotion", json!({}), pro()).await).contains("unknown renderer"));
    assert!(pipeline::output_path("rabc12345", "../../etc/passwd").is_none());

    let _ = std::fs::remove_dir_all(PathBuf::from(&data));
}
