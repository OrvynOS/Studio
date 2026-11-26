//! Worker configuration from the environment, and which renderers this machine can run.

use anyhow::Context as _;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::Serialize;

#[derive(Clone, Debug)]
pub struct Config {
    /// Shared with the API (ORVYN_STUDIO_KEY): authenticates renders and signs file links.
    pub key: String,
    pub port: u16,
    pub data_dir: PathBuf,
    pub renders_dir: PathBuf,
    /// "cpu" or "gpu".
    pub class: String,
    pub concurrency: usize,
    pub queue: usize,
    pub retention_days: u64,
    pub ffmpeg: Option<PathBuf>,
    pub ffprobe: Option<PathBuf>,
    pub chrome: Option<PathBuf>,
    pub manim: Option<PathBuf>,
    pub blender: Option<PathBuf>,
    pub bwrap: Option<PathBuf>,
    /// GPU workers: `<cmd> job.json out/` writes MP4s.
    pub ai_video_cmd: Option<String>,
    /// GPU workers: installed world/video models (STUDIO_MODELS_FILE, JSON: name → { renderer, command }).
    pub models: BTreeMap<String, crate::renderers::models::ModelDef>,
    /// GSAP, three.js and Rough.js, served to pages at /lib/.
    pub lib_dir: PathBuf,
    /// The Orvyn Engine player and wasm, served to pages at /lib/engine/ (game thumbnails).
    pub engine_dir: PathBuf,
    /// Local mode (Vyn desktop): inputs may name files under this folder.
    pub local_root: Option<PathBuf>,
    /// Development only: run code-executing renderers without bubblewrap.
    pub unsafe_no_sandbox: bool,
}

fn env(key: &str) -> Option<String> {
    std::env::var(key).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

/// The first of `candidates` that is an existing path or a program on PATH.
pub fn which(candidates: &[Option<String>]) -> Option<PathBuf> {
    for c in candidates.iter().flatten() {
        let p = Path::new(c);
        if p.components().count() > 1 {
            if p.exists() {
                return Some(p.to_path_buf());
            }
            continue;
        }
        let exts: &[&str] = if cfg!(windows) { &[".exe", ".cmd", ".bat", ""] } else { &[""] };
        for dir in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
            for ext in exts {
                let full = dir.join(format!("{c}{ext}"));
                if full.is_file() {
                    return Some(full);
                }
            }
        }
    }
    None
}

impl Config {
    pub fn from_env() -> anyhow::Result<Config> {
        let key = env("STUDIO_KEY").unwrap_or_default();
        anyhow::ensure!(key.len() >= 32, "STUDIO_KEY (shared with the Orvyn API as ORVYN_STUDIO_KEY) must be at least 32 characters");
        let data_dir = PathBuf::from(env("DATA_DIR").unwrap_or("./data".into()));
        std::fs::create_dir_all(data_dir.join("renders"))?;
        let data_dir = data_dir.canonicalize()?;
        let s = |k: &str| env(k);
        Ok(Config {
            key,
            port: env("PORT").and_then(|p| p.parse().ok()).unwrap_or(8090),
            renders_dir: data_dir.join("renders"),
            data_dir,
            class: if env("STUDIO_CLASS").as_deref() == Some("gpu") { "gpu".into() } else { "cpu".into() },
            concurrency: env("STUDIO_CONCURRENCY").and_then(|v| v.parse().ok()).unwrap_or(1usize).max(1),
            queue: env("STUDIO_QUEUE").and_then(|v| v.parse().ok()).unwrap_or(8),
            retention_days: env("STUDIO_RETENTION_DAYS").and_then(|v| v.parse().ok()).unwrap_or(90),
            ffmpeg: which(&[s("FFMPEG_PATH"), Some("ffmpeg".into())]),
            ffprobe: which(&[s("FFPROBE_PATH"), Some("ffprobe".into())]),
            chrome: s("CHROME_PATH").map(PathBuf::from).filter(|p| p.exists()).or_else(reel::browser::find_chrome),
            manim: which(&[s("MANIM_PATH"), Some("manim".into())]),
            blender: which(&[s("BLENDER_PATH"), Some("blender".into())]),
            bwrap: if cfg!(target_os = "linux") { which(&[Some("bwrap".into())]) } else { None },
            ai_video_cmd: s("STUDIO_AI_VIDEO_CMD"),
            models: match s("STUDIO_MODELS_FILE") {
                Some(f) => serde_json::from_slice(&std::fs::read(&f).with_context(|| format!("reading STUDIO_MODELS_FILE {f}"))?).with_context(|| format!("STUDIO_MODELS_FILE {f} isn't valid: {{ name: {{ renderer, command: [..] }} }}"))?,
                None => BTreeMap::new(),
            },
            lib_dir: s("STUDIO_LIB_DIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/web/node_modules"))),
            engine_dir: s("STUDIO_ENGINE_DIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../orvyn-engine/player/dist"))),
            unsafe_no_sandbox: env("STUDIO_UNSAFE_NO_SANDBOX").as_deref() == Some("yes"),
            local_root: s("STUDIO_LOCAL_ROOT").map(PathBuf::from).and_then(|p| p.canonicalize().ok()),
        })
    }

    pub fn sandboxed(&self) -> bool {
        self.bwrap.is_some() || self.unsafe_no_sandbox
    }
}

static CONFIG: OnceLock<Config> = OnceLock::new();

pub fn set(config: Config) {
    let _ = CONFIG.set(config);
}

pub fn get() -> &'static Config {
    CONFIG.get().expect("config not set")
}

#[derive(Serialize)]
pub struct Capabilities {
    #[serde(rename = "workerClass")]
    pub worker_class: String,
    pub sandbox: &'static str,
    pub available: Vec<&'static str>,
    pub missing: BTreeMap<&'static str, String>,
    /// Installed models per model renderer (world-3d, world-video, long-video).
    pub models: BTreeMap<&'static str, Vec<String>>,
}

pub fn capabilities(c: &Config) -> Capabilities {
    let mut available = Vec::new();
    let mut missing = BTreeMap::new();
    let mut need = |id: &'static str, ok: bool, why: &str| {
        if ok {
            available.push(id);
        } else {
            missing.insert(id, why.to_string());
        }
    };
    let chrome = c.chrome.is_some();
    let ff = c.ffmpeg.is_some() && c.ffprobe.is_some();
    need("diagram", chrome, "Chromium not found (CHROME_PATH)");
    need("html-still", chrome, "Chromium not found (CHROME_PATH)");
    need("design-review", chrome, "Chromium not found (CHROME_PATH)");
    need("ffmpeg", ff, "ffmpeg/ffprobe not found (FFMPEG_PATH, FFPROBE_PATH)");
    need("html-video", chrome && ff, "needs Chromium and ffmpeg");
    need("reel", chrome && ff, "needs Chromium and ffmpeg");
    let code = |tool: &Option<PathBuf>, name: &str| if tool.is_none() { format!("{name} not installed") } else { "runs submitted code: needs the bubblewrap sandbox (bwrap)".into() };
    need("manim", c.manim.is_some() && c.sandboxed(), &code(&c.manim, "manim"));
    need("blender", c.blender.is_some() && c.sandboxed(), &code(&c.blender, "blender"));
    need("ai-video", c.ai_video_cmd.is_some() && c.class == "gpu", "no GPU video model on this worker (STUDIO_AI_VIDEO_CMD on a GPU worker)");
    let mut models = BTreeMap::new();
    for r in crate::renderers::models::MODEL_RENDERERS {
        let have: Vec<String> = c.models.iter().filter(|(_, m)| m.renderer == *r).map(|(k, _)| k.clone()).collect();
        need(r, c.class == "gpu" && !have.is_empty() && c.sandboxed(), if c.class != "gpu" { "needs a GPU worker" } else if have.is_empty() { "no model installed for it (STUDIO_MODELS_FILE)" } else { "runs models: needs the bubblewrap sandbox (bwrap)" });
        models.insert(*r, have);
    }
    Capabilities { worker_class: c.class.clone(), sandbox: if c.bwrap.is_some() { "bubblewrap" } else { "none" }, available, missing, models }
}
