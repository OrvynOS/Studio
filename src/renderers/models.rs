//! GPU model renderers: open world and video models installed on a GPU worker.
//!
//! - `world-3d`: an image (or a prompt) → a 3D scene (Gaussian splats `.ply`, or a mesh `.glb`),
//!   plus previews (Lyra 1.0, HunyuanWorld 1.0).
//! - `world-video`: an image + a path of keys ("w for 2 s, then right") → a video walking through
//!   the world (YUME, HY-WorldPlay, Hunyuan-GameCraft).
//! - `long-video`: a timeline of prompts → one long video that follows them (Helios, LongLive).
//!
//! The worker's operator installs each model (its repo at a pinned commit, its weights) and lists
//! it in `STUDIO_MODELS_FILE`:
//!
//! ```json
//! { "lyra": { "renderer": "world-3d", "command": ["python", "/models/lyra/run.py", "{job}", "{out}"] } }
//! ```
//!
//! Studio writes the job (`job.json`: the checked spec, plus `actions.json` / `segments.json` for
//! paths and timelines), runs the command in the sandbox with no network, on the worker's GPU,
//! within the tier's deadline, and checks every output. Placeholders are filled as separate
//! arguments (never through a shell). The agent only supplies data; commands are the operator's.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};

use super::Ctx;
use crate::{config, sandbox};

/// One installed model.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ModelDef {
    pub renderer: String,
    pub command: Vec<String>,
    /// Shown in capabilities (what it is, its licence).
    #[serde(default)]
    pub about: Option<String>,
}

pub const MODEL_RENDERERS: &[&str] = &["world-3d", "world-video", "long-video"];

/// Which renderer each known model serves (others can be added by the operator).
pub fn known(renderer: &str) -> &'static [&'static str] {
    match renderer {
        "world-3d" => &["lyra", "hunyuanworld"],
        "world-video" => &["yume", "worldplay", "gamecraft"],
        "long-video" => &["helios", "longlive"],
        _ => &[],
    }
}

pub fn installed(renderer: &str) -> Vec<String> {
    let c = config::get();
    if c.class != "gpu" {
        return vec![];
    }
    c.models.iter().filter(|(_, m)| m.renderer == renderer).map(|(k, _)| k.clone()).collect()
}

/// A step of a world-video path: keys held for some seconds.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Step {
    /// One or more of w a s d (move), up down left right (look), space (jump), joined with "+".
    pub keys: String,
    pub seconds: f64,
    /// Optional: what happens in this stretch (models that take text events).
    #[serde(default)]
    pub caption: Option<String>,
}

/// A stretch of a long video and its prompt.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Segment {
    pub prompt: String,
    pub seconds: f64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ModelJob {
    pub model: String,
    #[serde(default)]
    pub prompt: Option<String>,
    /// An input file (by name) to start from.
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default)]
    pub actions: Vec<Step>,
    #[serde(default)]
    pub segments: Vec<Segment>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    #[serde(default)]
    pub fps: Option<u32>,
    #[serde(default)]
    pub seed: Option<i64>,
    /// Model-specific options (numbers, strings, booleans only), passed through in job.json.
    #[serde(default)]
    pub options: BTreeMap<String, serde_json::Value>,
    #[serde(default, skip_serializing)]
    pub files: Vec<crate::spec::InputFile>,
}

const KEYS: &[&str] = &["w", "a", "s", "d", "up", "down", "left", "right", "space", "none"];

impl ModelJob {
    pub fn seconds(&self) -> f64 {
        self.actions.iter().map(|a| a.seconds).sum::<f64>() + self.segments.iter().map(|s| s.seconds).sum::<f64>()
    }

    /// Checks before anything runs.
    pub fn check(&self, renderer: &str) -> Result<()> {
        ensure!(!self.model.is_empty() && self.model.len() <= 40 && self.model.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'), "model is a short lowercase name");
        ensure!(self.prompt.as_ref().is_none_or(|p| p.len() <= 4000), "the prompt is at most 4000 characters");
        ensure!(self.image.as_ref().is_none_or(|i| self.files.iter().any(|f| f.name() == i)), "image must name one of the files");
        ensure!(self.options.len() <= 20 && self.options.values().all(|v| v.is_number() || v.is_string() || v.is_boolean()) && self.options.values().all(|v| v.as_str().is_none_or(|s| s.len() <= 200)), "options are up to 20 numbers, short strings or booleans");
        ensure!(self.width.is_none_or(|w| (128..=3840).contains(&w)) && self.height.is_none_or(|h| (128..=3840).contains(&h)), "width and height are 128–3840");
        ensure!(self.fps.is_none_or(|f| (1..=60).contains(&f)), "fps is 1–60");
        match renderer {
            "world-3d" => {
                ensure!(self.image.is_some() || self.prompt.is_some(), "give an image (or a prompt) to build the world from");
                ensure!(self.actions.is_empty() && self.segments.is_empty(), "world-3d takes no actions or segments");
            }
            "world-video" => {
                ensure!(self.image.is_some(), "give the image the world starts from");
                ensure!(!self.actions.is_empty() && self.actions.len() <= 200, "give 1–200 steps of keys");
                for a in &self.actions {
                    ensure!(a.seconds > 0.0 && a.seconds <= 60.0, "each step lasts 0–60 seconds");
                    ensure!(a.keys.split('+').all(|k| KEYS.contains(&k.trim())), "keys are {} (joined with +)", KEYS.join(", "));
                    ensure!(a.caption.as_ref().is_none_or(|c| c.len() <= 500), "captions are at most 500 characters");
                }
            }
            "long-video" => {
                ensure!(!self.segments.is_empty() && self.segments.len() <= 100, "give 1–100 segments");
                for s in &self.segments {
                    ensure!(s.seconds > 0.0 && s.seconds <= 300.0 && (3..=2000).contains(&s.prompt.len()), "each segment: a prompt (3–2000 chars) and 0–300 seconds");
                }
            }
            _ => bail!("unknown model renderer {renderer}"),
        }
        Ok(())
    }
}

/// The command's arguments with placeholders filled (each placeholder is a whole argument or part of one).
fn fill(command: &[String], job: &ModelJob, ctx: &Ctx) -> Vec<String> {
    let w = job.width.unwrap_or(ctx.limits.max_width.min(1280));
    let h = job.height.unwrap_or(ctx.limits.max_height.min(720));
    let vars: [(&str, String); 11] = [
        ("{job}", "job.json".into()),
        ("{out}", "out".into()),
        ("{image}", job.image.clone().unwrap_or_default()),
        ("{prompt}", job.prompt.clone().unwrap_or_default()),
        ("{seconds}", format!("{}", job.seconds())),
        ("{width}", w.to_string()),
        ("{height}", h.to_string()),
        ("{fps}", job.fps.unwrap_or(24).to_string()),
        ("{seed}", job.seed.unwrap_or(0).to_string()),
        ("{actions}", "actions.json".into()),
        ("{segments}", "segments.json".into()),
    ];
    command
        .iter()
        .map(|a| {
            let mut s = a.clone();
            for (k, v) in &vars {
                s = s.replace(k, v);
            }
            s
        })
        .collect()
}

pub fn render(renderer: &str, job: &ModelJob, ctx: &mut Ctx) -> Result<()> {
    let c = config::get();
    ensure!(c.class == "gpu", "{renderer} needs a GPU worker");
    let Some(def) = c.models.get(&job.model).filter(|m| m.renderer == renderer) else {
        let have = installed(renderer);
        bail!("model {} isn't installed for {renderer} on this worker{}", job.model, if have.is_empty() { String::new() } else { format!(" (installed: {})", have.join(", ")) });
    };
    if renderer != "world-3d" && job.seconds() > ctx.limits.max_video_seconds {
        bail!("{}s of video is longer than this tier's {}s", job.seconds(), ctx.limits.max_video_seconds);
    }
    ctx.fit(job.width.unwrap_or(0) as f64, job.height.unwrap_or(0) as f64, "the output")?;
    std::fs::write(ctx.dir.join("job.json"), serde_json::to_vec_pretty(&serde_json::json!({ "renderer": renderer, "job": job, "limits": ctx.limits }))?)?;
    std::fs::write(ctx.dir.join("actions.json"), serde_json::to_vec(&job.actions)?)?;
    std::fs::write(ctx.dir.join("segments.json"), serde_json::to_vec(&job.segments)?)?;
    let args = fill(&def.command, job, ctx);
    let program = PathBuf::from(args.first().context("the model's command is empty")?);
    let rest: Vec<&str> = args[1..].iter().map(String::as_str).collect();
    let gpu = std::env::var("CUDA_VISIBLE_DEVICES").unwrap_or("0".into());
    let env = [("CUDA_VISIBLE_DEVICES", gpu), ("ORVYN_MAX_WIDTH", ctx.limits.max_width.to_string()), ("ORVYN_MAX_HEIGHT", ctx.limits.max_height.to_string()), ("ORVYN_MAX_SECONDS", ctx.limits.max_video_seconds.to_string())];
    let o = sandbox::run_ok(&format!("the {} model", job.model), &sandbox::wrap_for(&ctx.dir, false), &program, &rest, &ctx.dir, ctx.remaining(), &env)?;
    ctx.log.push(reel::proc::tail(&String::from_utf8_lossy(&o.stdout), 8));
    // What each renderer must deliver.
    let made: Vec<String> = std::fs::read_dir(&ctx.out)?.flatten().filter_map(|e| e.path().extension().map(|x| x.to_string_lossy().to_ascii_lowercase())).collect();
    match renderer {
        "world-3d" => ensure!(made.iter().any(|x| x == "ply" || x == "glb"), "the {} model wrote no 3D scene (.ply or .glb)", job.model),
        _ => ensure!(made.iter().any(|x| x == "mp4"), "the {} model wrote no MP4", job.model),
    }
    ctx.log.push(format!("{} file(s) from {}", made.len(), job.model));
    Ok(())
}
