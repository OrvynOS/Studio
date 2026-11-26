//! Renderers that run code the agent wrote (Python for Manim and Blender) or a GPU model's job.
//! They run only inside the bubblewrap sandbox with no network (capabilities refuse otherwise),
//! within the tier's time limit.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

use super::Ctx;
use crate::spec::{AiVideo, Blender, Manim};
use crate::{config, sandbox};

fn require_sandbox(what: &str) -> Result<()> {
    if !config::get().sandboxed() {
        bail!("{what} runs submitted code and needs the sandbox, which this worker doesn't have");
    }
    Ok(())
}

fn find(dir: &Path, name: &str, depth: u32) -> Option<PathBuf> {
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let p = entry.path();
        if p.is_dir() && depth > 0 {
            if let Some(f) = find(&p, name, depth - 1) {
                return Some(f);
            }
        } else if p.file_name().is_some_and(|n| n == name) {
            return Some(p);
        }
    }
    None
}

pub fn manim(spec: &Manim, ctx: &mut Ctx) -> Result<()> {
    let manim = config::get().manim.clone().context("Manim isn't installed on this worker")?;
    require_sandbox("Manim")?;
    let (w, h) = match spec.quality.as_str() {
        "l" => (854.0, 480.0),
        "m" => (1280.0, 720.0),
        "h" => (1920.0, 1080.0),
        _ => (3840.0, 2160.0),
    };
    ctx.fit(w, h, &format!("quality {}", spec.quality))?;
    let q = format!("-q{}", spec.quality);
    sandbox::run_ok("Manim", &sandbox::wrap_for(&ctx.dir, false), &manim, &["render", &q, "--format", "mp4", "--disable_caching", "--media_dir", "media", "-o", "video", &spec.entry, &spec.scene], &ctx.dir, ctx.remaining(), &[])?;
    let video = find(&ctx.dir.join("media").join("videos"), "video.mp4", 6).context("Manim finished but wrote no video (is the scene name right?)")?;
    std::fs::copy(video, ctx.out.join(format!("{}.mp4", spec.scene)))?;
    Ok(())
}

pub fn blender(spec: &Blender, ctx: &mut Ctx) -> Result<()> {
    let c = config::get();
    let blender = c.blender.clone().context("Blender isn't installed on this worker")?;
    require_sandbox("Blender")?;
    // The script gets the output directory after "--" and the tier's limits in the environment.
    let env = [("ORVYN_MAX_WIDTH", ctx.limits.max_width.to_string()), ("ORVYN_MAX_HEIGHT", ctx.limits.max_height.to_string()), ("ORVYN_GPU", if c.class == "gpu" { "1".into() } else { "0".into() })];
    let o = sandbox::run_ok("Blender", &sandbox::wrap_for(&ctx.dir, false), &blender, &["-b", "--factory-startup", "-noaudio", "--python-exit-code", "1", "--python", &spec.entry, "--", "out"], &ctx.dir, ctx.remaining(), &env)?;
    ctx.log.push(reel::proc::tail(&String::from_utf8_lossy(&o.stdout), 6));
    Ok(())
}

pub fn ai_video(spec: &AiVideo, ctx: &mut Ctx) -> Result<()> {
    let c = config::get();
    let (Some(cmd), true) = (&c.ai_video_cmd, c.class == "gpu") else { bail!("no GPU video model on this worker") };
    if spec.seconds > ctx.limits.max_video_seconds {
        bail!("{}s is longer than this tier's {}s", spec.seconds, ctx.limits.max_video_seconds);
    }
    ctx.fit(spec.width as f64, spec.height as f64, "the video")?;
    std::fs::write(ctx.dir.join("job.json"), serde_json::to_vec(spec)?)?;
    // The command is the operator's, configured on the worker; the agent only supplies data.
    let mut parts = cmd.split_whitespace();
    let program = PathBuf::from(parts.next().context("empty STUDIO_AI_VIDEO_CMD")?);
    let mut args: Vec<&str> = parts.collect();
    args.extend(["job.json", "out"]);
    let gpu = std::env::var("CUDA_VISIBLE_DEVICES").unwrap_or("0".into());
    sandbox::run_ok("the video model", &sandbox::wrap_for(&ctx.dir, false), &program, &args, &ctx.dir, ctx.remaining(), &[("CUDA_VISIBLE_DEVICES", gpu)])?;
    let made = std::fs::read_dir(&ctx.out)?.flatten().filter(|e| e.path().extension().is_some_and(|x| x == "mp4")).count();
    if made == 0 {
        bail!("the video model wrote no MP4");
    }
    ctx.log.push(format!("{made} clip(s)"));
    Ok(())
}
