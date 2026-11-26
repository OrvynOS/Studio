//! A stand-in for a GPU model, for tests and for trying a worker without a GPU: it reads the job
//! the way a real model adapter does and writes believable outputs.
//! - world-3d: `scene.ply` (Gaussian splats: a coloured sphere of points).
//! - world-video / long-video: an MP4 as long as the job asks (ffmpeg's test pattern) at the
//!   size it asks for.
//!
//! Usage (as a model's command): studio-mock-model {job} {out} [path to ffmpeg]

use std::io::Write;
use std::path::Path;
use std::process::Command;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (job, out) = (args.get(1).map(String::as_str).unwrap_or("job.json"), args.get(2).map(String::as_str).unwrap_or("out"));
    let raw: serde_json::Value = serde_json::from_slice(&std::fs::read(job).expect("job.json")).expect("job.json is JSON");
    let renderer = raw["renderer"].as_str().unwrap_or("");
    let j = &raw["job"];
    std::fs::create_dir_all(out).unwrap();
    println!("mock model {} for {renderer}", j["model"].as_str().unwrap_or("?"));
    if renderer == "world-3d" {
        splats(&Path::new(out).join("scene.ply"), 2000);
        println!("wrote scene.ply");
        return;
    }
    let seconds: f64 = j["actions"].as_array().into_iter().flatten().chain(j["segments"].as_array().into_iter().flatten()).map(|s| s["seconds"].as_f64().unwrap_or(0.0)).sum::<f64>().max(1.0);
    let (w, h) = (j["width"].as_u64().unwrap_or(640), j["height"].as_u64().unwrap_or(360));
    let ffmpeg = args.get(3).cloned().or_else(|| std::env::var("FFMPEG_PATH").ok()).unwrap_or_else(|| "ffmpeg".into());
    let st = Command::new(ffmpeg)
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", &format!("testsrc2=size={w}x{h}:rate=24:duration={seconds}"), "-c:v", "libx264", "-pix_fmt", "yuv420p"])
        .arg(Path::new(out).join("world.mp4"))
        .status()
        .expect("ffmpeg");
    assert!(st.success(), "ffmpeg failed");
    println!("wrote world.mp4 ({seconds}s)");
}

/// A binary little-endian PLY of Gaussian splats, laid out like the ones 3DGS tools write.
fn splats(path: &Path, n: usize) {
    let props = ["x", "y", "z", "f_dc_0", "f_dc_1", "f_dc_2", "opacity", "scale_0", "scale_1", "scale_2", "rot_0", "rot_1", "rot_2", "rot_3"];
    let mut f = std::fs::File::create(path).unwrap();
    let mut head = format!("ply\nformat binary_little_endian 1.0\nelement vertex {n}\n");
    for p in props {
        head.push_str(&format!("property float {p}\n"));
    }
    head.push_str("end_header\n");
    f.write_all(head.as_bytes()).unwrap();
    for i in 0..n {
        // A Fibonacci sphere.
        let t = i as f32 / n as f32;
        let (y, r) = (1.0 - 2.0 * t, (1.0 - (1.0 - 2.0 * t).powi(2)).sqrt());
        let a = i as f32 * 2.399_963;
        let v = [r * a.cos(), y, r * a.sin(), t, 0.5, 1.0 - t, 2.0, -4.0, -4.0, -4.0, 1.0, 0.0, 0.0, 0.0];
        for x in v {
            f.write_all(&x.to_le_bytes()).unwrap();
        }
    }
}
