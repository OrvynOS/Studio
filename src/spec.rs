//! What a render asks for. The API (orvyn-core) sends specs as they
//! are; this worker checks them before running anything.

use anyhow::{bail, ensure, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const RENDERERS: &[&str] = &["diagram", "html-still", "design-review", "ffmpeg", "html-video", "reel", "manim", "blender", "ai-video", "world-3d", "world-video", "long-video"];

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Limits {
    pub max_render_seconds: u64,
    pub max_video_seconds: f64,
    pub max_width: u32,
    pub max_height: u32,
    pub max_output_mb: f64,
}

#[derive(Debug, Deserialize)]
pub struct RenderRequest {
    pub renderer: String,
    pub spec: Value,
    pub limits: Limits,
}

/// A file name inside a render: letters, digits, . _ - (no paths, no leading dot).
pub fn valid_name(n: &str) -> bool {
    let b = n.as_bytes();
    !b.is_empty() && b.len() <= 100 && b[0].is_ascii_alphanumeric() && b.iter().all(|c| c.is_ascii_alphanumeric() || b"._-".contains(c))
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum InputFile {
    Inline { name: String, content: String },
    Remote { name: String, url: String },
    /// A file on this machine (local workers only: STUDIO_LOCAL_ROOT, e.g. Vyn desktop's workspace).
    Local { name: String, path: String },
}

impl InputFile {
    pub fn name(&self) -> &str {
        match self {
            InputFile::Inline { name, .. } | InputFile::Remote { name, .. } | InputFile::Local { name, .. } => name,
        }
    }
}

fn check_files(files: &[InputFile]) -> Result<()> {
    ensure!(files.len() <= 40, "at most 40 files");
    for f in files {
        ensure!(valid_name(f.name()), "file name {:?}: letters, digits, . _ - only (no paths)", f.name());
        match f {
            InputFile::Inline { content, .. } => ensure!(content.len() <= 2_000_000, "{} is over 2 MB inline", f.name()),
            InputFile::Remote { url, .. } => ensure!(url.starts_with("https://") && url.len() <= 2000, "{}: inputs must be https URLs", f.name()),
            InputFile::Local { .. } => ensure!(crate::config::get().local_root.is_some(), "{}: local files are only accepted by a local Studio", f.name()),
        }
    }
    Ok(())
}

fn entry_default() -> String {
    "index.html".into()
}
fn one() -> f64 {
    1.0
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct DiagramElement {
    pub id: Option<String>,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    #[serde(default = "w160")]
    pub w: f64,
    #[serde(default = "h80")]
    pub h: f64,
    pub label: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
    pub points: Option<Vec<[f64; 2]>>,
    pub stroke: Option<String>,
    pub fill: Option<String>,
    #[serde(rename = "fontSize")]
    pub font_size: Option<f64>,
    pub dashed: Option<bool>,
}
fn w160() -> f64 {
    160.0
}
fn h80() -> f64 {
    80.0
}

#[derive(Clone, Debug, Deserialize)]
pub struct Diagram {
    pub width: u32,
    pub height: u32,
    #[serde(default = "sketch")]
    pub style: String,
    pub background: Option<String>,
    pub elements: Vec<DiagramElement>,
    #[serde(default = "diagram_name")]
    pub name: String,
}
fn sketch() -> String {
    "sketch".into()
}
fn diagram_name() -> String {
    "diagram".into()
}

#[derive(Clone, Debug, Deserialize)]
pub struct Viewport {
    pub width: u32,
    pub height: u32,
    #[serde(default = "one")]
    pub scale: f64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HtmlStill {
    #[serde(default)]
    pub files: Vec<InputFile>,
    #[serde(default = "entry_default")]
    pub entry: String,
    pub viewports: Vec<Viewport>,
    #[serde(default)]
    pub full_page: bool,
    #[serde(default = "still_name")]
    pub name: String,
}
fn still_name() -> String {
    "still".into()
}

#[derive(Clone, Debug, Deserialize)]
pub struct DesignReview {
    #[serde(default)]
    pub files: Vec<InputFile>,
    #[serde(default = "entry_default")]
    pub entry: String,
    pub url: Option<String>,
    #[serde(default = "widths")]
    pub widths: Vec<u32>,
}
fn widths() -> Vec<u32> {
    vec![375, 768, 1440]
}

#[derive(Clone, Debug, Deserialize)]
pub struct Ffmpeg {
    #[serde(default)]
    pub files: Vec<InputFile>,
    pub args: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct HtmlVideo {
    #[serde(default)]
    pub files: Vec<InputFile>,
    #[serde(default = "entry_default")]
    pub entry: String,
    pub width: u32,
    pub height: u32,
    #[serde(default = "fps30")]
    pub fps: u32,
    pub seconds: f64,
    pub audio: Option<String>,
    #[serde(default = "video_name")]
    pub name: String,
}
fn fps30() -> u32 {
    30
}
fn video_name() -> String {
    "video.mp4".into()
}

/// A Reel film (crates/reel): the page mounts a film; size, length and audio come from it.
#[derive(Clone, Debug, Deserialize)]
pub struct Reel {
    #[serde(default)]
    pub files: Vec<InputFile>,
    #[serde(default = "entry_default")]
    pub entry: String,
    #[serde(default = "film_name")]
    pub name: String,
    pub from: Option<f64>,
    pub to: Option<f64>,
}
fn film_name() -> String {
    "film.mp4".into()
}

#[derive(Clone, Debug, Deserialize)]
pub struct Manim {
    #[serde(default)]
    pub files: Vec<InputFile>,
    #[serde(default = "scene_py")]
    pub entry: String,
    pub scene: String,
    #[serde(default = "quality_m")]
    pub quality: String,
}
fn scene_py() -> String {
    "scene.py".into()
}
fn quality_m() -> String {
    "m".into()
}

#[derive(Clone, Debug, Deserialize)]
pub struct Blender {
    #[serde(default)]
    pub files: Vec<InputFile>,
    #[serde(default = "scene_py")]
    pub entry: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct AiVideo {
    pub prompt: String,
    pub seconds: f64,
    pub width: u32,
    pub height: u32,
    pub seed: Option<i64>,
    #[serde(default, skip_serializing)]
    pub files: Vec<InputFile>,
}

pub enum Spec {
    Diagram(Diagram),
    HtmlStill(HtmlStill),
    DesignReview(DesignReview),
    Ffmpeg(Ffmpeg),
    HtmlVideo(HtmlVideo),
    Reel(Reel),
    Manim(Manim),
    Blender(Blender),
    AiVideo(AiVideo),
    /// world-3d, world-video, long-video: an installed GPU model.
    Model(&'static str, crate::renderers::models::ModelJob),
}

fn color_ok(c: &Option<String>) -> bool {
    c.as_ref().is_none_or(|c| {
        let hex = c.strip_prefix('#').is_some_and(|h| (3..=8).contains(&h.len()) && h.chars().all(|x| x.is_ascii_hexdigit()));
        hex || c == "transparent" || (3..=20).contains(&c.len()) && c.chars().all(|x| x.is_ascii_lowercase())
    })
}

/// Parse and check a spec for `renderer`.
pub fn parse(renderer: &str, raw: Value) -> Result<Spec> {
    let p = |e: serde_json::Error| anyhow::anyhow!("invalid {renderer} spec: {e}");
    Ok(match renderer {
        "diagram" => {
            let d: Diagram = serde_json::from_value(raw).map_err(p)?;
            ensure!((100..=4000).contains(&d.width) && (100..=4000).contains(&d.height), "diagram size must be 100–4000px");
            ensure!(!d.elements.is_empty() && d.elements.len() <= 300, "1–300 elements");
            ensure!(valid_name(&d.name), "invalid name");
            ensure!(d.style == "sketch" || d.style == "clean", "style is sketch or clean");
            ensure!(color_ok(&d.background), "background must be a colour");
            for e in &d.elements {
                ensure!(["rect", "ellipse", "diamond", "text", "arrow", "line"].contains(&e.kind.as_str()), "unknown element type {}", e.kind);
                ensure!(color_ok(&e.stroke) && color_ok(&e.fill), "colours are #hex or a name");
                ensure!(e.label.as_ref().is_none_or(|l| l.len() <= 400), "labels are at most 400 characters");
                ensure!(e.points.as_ref().is_none_or(|p| p.len() <= 50), "at most 50 points");
            }
            Spec::Diagram(d)
        }
        "html-still" => {
            let s: HtmlStill = serde_json::from_value(raw).map_err(p)?;
            check_files(&s.files)?;
            ensure!(valid_name(&s.entry) && valid_name(&s.name), "invalid entry or name");
            ensure!(!s.viewports.is_empty() && s.viewports.len() <= 8, "1–8 viewports");
            for v in &s.viewports {
                ensure!((200..=3840).contains(&v.width) && (200..=3840).contains(&v.height) && (1.0..=3.0).contains(&v.scale), "viewports are 200–3840px at 1–3x");
            }
            Spec::HtmlStill(s)
        }
        "design-review" => {
            let s: DesignReview = serde_json::from_value(raw).map_err(p)?;
            check_files(&s.files)?;
            ensure!(valid_name(&s.entry), "invalid entry");
            ensure!(s.url.as_ref().is_none_or(|u| u.starts_with("https://") && u.len() <= 2000), "url must be https");
            ensure!(!s.widths.is_empty() && s.widths.len() <= 5 && s.widths.iter().all(|w| (280..=2560).contains(w)), "1–5 widths of 280–2560px");
            Spec::DesignReview(s)
        }
        "ffmpeg" => {
            let s: Ffmpeg = serde_json::from_value(raw).map_err(p)?;
            check_files(&s.files)?;
            ensure!(!s.args.is_empty() && s.args.len() <= 200 && s.args.iter().all(|a| a.len() <= 4000), "1–200 arguments");
            Spec::Ffmpeg(s)
        }
        "html-video" => {
            let s: HtmlVideo = serde_json::from_value(raw).map_err(p)?;
            check_files(&s.files)?;
            ensure!(valid_name(&s.entry) && valid_name(&s.name), "invalid entry or name");
            ensure!((64..=3840).contains(&s.width) && (64..=3840).contains(&s.height), "64–3840px");
            ensure!((1..=60).contains(&s.fps) && s.seconds > 0.0 && s.seconds <= 3600.0, "fps 1–60, seconds up to 3600");
            ensure!(s.audio.as_ref().is_none_or(|a| valid_name(a)), "invalid audio name");
            Spec::HtmlVideo(s)
        }
        "reel" => {
            let s: Reel = serde_json::from_value(raw).map_err(p)?;
            check_files(&s.files)?;
            ensure!(valid_name(&s.entry) && valid_name(&s.name) && s.name.ends_with(".mp4"), "invalid entry, or name isn't *.mp4");
            Spec::Reel(s)
        }
        "manim" => {
            let s: Manim = serde_json::from_value(raw).map_err(p)?;
            check_files(&s.files)?;
            ensure!(valid_name(&s.entry), "invalid entry");
            ensure!(!s.scene.is_empty() && s.scene.len() <= 80 && s.scene.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !s.scene.starts_with(|c: char| c.is_ascii_digit()), "scene is a class name");
            ensure!(["l", "m", "h", "k"].contains(&s.quality.as_str()), "quality is l, m, h or k");
            Spec::Manim(s)
        }
        "blender" => {
            let s: Blender = serde_json::from_value(raw).map_err(p)?;
            check_files(&s.files)?;
            ensure!(valid_name(&s.entry), "invalid entry");
            Spec::Blender(s)
        }
        "ai-video" => {
            let s: AiVideo = serde_json::from_value(raw).map_err(p)?;
            check_files(&s.files)?;
            ensure!((3..=4000).contains(&s.prompt.len()) && s.seconds >= 1.0 && s.seconds <= 60.0, "prompt 3–4000 chars, 1–60 seconds");
            ensure!((256..=3840).contains(&s.width) && (256..=3840).contains(&s.height), "256–3840px");
            Spec::AiVideo(s)
        }
        "world-3d" | "world-video" | "long-video" => {
            let s: crate::renderers::models::ModelJob = serde_json::from_value(raw).map_err(p)?;
            check_files(&s.files)?;
            let r = crate::renderers::models::MODEL_RENDERERS.iter().find(|r| **r == renderer).copied().unwrap_or("world-3d");
            s.check(r)?;
            Spec::Model(r, s)
        }
        other => bail!("unknown renderer {other}"),
    })
}

impl Spec {
    pub fn files(&self) -> &[InputFile] {
        match self {
            Spec::Diagram(_) => &[],
            Spec::HtmlStill(s) => &s.files,
            Spec::DesignReview(s) => &s.files,
            Spec::Ffmpeg(s) => &s.files,
            Spec::HtmlVideo(s) => &s.files,
            Spec::Reel(s) => &s.files,
            Spec::Manim(s) => &s.files,
            Spec::Blender(s) => &s.files,
            Spec::AiVideo(s) => &s.files,
            Spec::Model(_, s) => &s.files,
        }
    }
}
