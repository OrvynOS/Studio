//! One render, start to finish: a fresh workspace, the inputs, the renderer, then every output
//! checked and hashed. Only the outputs are kept (renders/<id>/out); the workspace is removed.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::Result;
use rand::Rng;
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::checks::{check_output, Check};
use crate::renderers::{self, Ctx};
use crate::spec::{self, Limits, Spec};
use crate::{config, inputs};

#[derive(Serialize)]
pub struct RenderedFile {
    pub name: String,
    pub mime: String,
    pub bytes: u64,
    pub sha256: String,
    pub check: Check,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RenderResult {
    pub id: String,
    pub ok: bool,
    pub renderer: String,
    pub files: Vec<RenderedFile>,
    pub log: String,
    pub error: Option<String>,
    pub duration_ms: u64,
}

fn new_id() -> String {
    let millis = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let mut rng = rand::rng();
    format!("r{}{}", radix36(millis as u64), (0..12).map(|_| char::from_digit(rng.random_range(0..16), 16).unwrap()).collect::<String>())
}

fn radix36(mut n: u64) -> String {
    let mut s = Vec::new();
    loop {
        s.push(char::from_digit((n % 36) as u32, 36).unwrap());
        n /= 36;
        if n == 0 {
            break;
        }
    }
    s.iter().rev().collect()
}

fn sha256_file(path: &Path) -> Result<String> {
    let mut h = Sha256::new();
    let mut f = std::fs::File::open(path)?;
    std::io::copy(&mut f, &mut h)?;
    Ok(hex::encode(h.finalize()))
}

fn run_renderer(spec: &Spec, ctx: &mut Ctx) -> Result<()> {
    match spec {
        Spec::Diagram(s) => renderers::diagram::render(s, ctx),
        Spec::HtmlStill(s) => renderers::html::still(s, ctx),
        Spec::DesignReview(s) => renderers::html::review(s, ctx),
        Spec::Ffmpeg(s) => renderers::ffmpeg::render(s, ctx),
        Spec::HtmlVideo(s) => renderers::html::video(s, ctx),
        Spec::Reel(s) => renderers::html::film(s, ctx),
        Spec::Manim(s) => renderers::code::manim(s, ctx),
        Spec::Blender(s) => renderers::code::blender(s, ctx),
        Spec::AiVideo(s) => renderers::code::ai_video(s, ctx),
        Spec::Model(r, s) => renderers::models::render(r, s, ctx),
    }
}

pub async fn render(renderer: &str, raw: serde_json::Value, limits: Limits) -> RenderResult {
    let c = config::get();
    let id = new_id();
    let started = Instant::now();
    let result = |ok: bool, files: Vec<RenderedFile>, log: &[String], error: Option<String>| RenderResult {
        id: id.clone(),
        ok,
        renderer: renderer.to_string(),
        files,
        log: log.join("\n").chars().take(8000).collect(),
        error,
        duration_ms: started.elapsed().as_millis() as u64,
    };
    let caps = config::capabilities(c);
    if !caps.available.contains(&renderer) {
        let why = caps.missing.get(renderer).cloned().unwrap_or(if spec::RENDERERS.contains(&renderer) { "not installed".into() } else { "unknown renderer".into() });
        return result(false, vec![], &[], Some(format!("{renderer} isn't available on this Studio worker: {why}")));
    }
    let spec = match spec::parse(renderer, raw) {
        Ok(s) => s,
        Err(e) => return result(false, vec![], &[], Some(e.to_string())),
    };
    let root = c.renders_dir.join(&id);
    let dir = root.join("work");
    let kept = root.join("out");
    if let Err(e) = std::fs::create_dir_all(dir.join("out")).and_then(|_| std::fs::create_dir_all(&kept)) {
        return result(false, vec![], &[], Some(format!("couldn't make a workspace: {e}")));
    }
    let deadline = started + Duration::from_secs(limits.max_render_seconds);

    let outcome: Result<(Vec<RenderedFile>, Vec<String>)> = async {
        tokio::time::timeout(deadline.saturating_duration_since(Instant::now()), inputs::write_inputs(&dir, spec.files())).await.map_err(|_| anyhow::anyhow!("downloading the inputs took longer than this tier's render time"))??;
        let (dir2, limits2) = (dir.clone(), limits.clone());
        let (files, log) = tokio::task::spawn_blocking(move || -> Result<(Vec<RenderedFile>, Vec<String>)> {
            let mut ctx = Ctx { out: dir2.join("out"), dir: dir2, limits: limits2, deadline, log: Vec::new() };
            run_renderer(&spec, &mut ctx).map_err(|e| e.context(ctx.log.join("\n")).context("render"))?;
            if Instant::now() > deadline {
                anyhow::bail!("the render took longer than this tier's {}s", ctx.limits.max_render_seconds);
            }
            collect(&ctx.out, &ctx.dir, &ctx.limits).map(|f| (f, ctx.log))
        })
        .await??;
        let total: u64 = files.iter().map(|f| f.bytes).sum();
        if total as f64 > limits.max_output_mb * 1024.0 * 1024.0 {
            anyhow::bail!("outputs total {:.1} MB; this tier allows {} MB per render", total as f64 / 1048576.0, limits.max_output_mb);
        }
        for f in &files {
            std::fs::rename(dir.join("out").join(&f.name), kept.join(&f.name))?;
        }
        Ok((files, log))
    }
    .await;
    let _ = std::fs::remove_dir_all(&dir);
    match outcome {
        Ok((files, log)) => {
            let ok = files.iter().all(|f| f.check.ok);
            result(ok, files, &log, (!ok).then(|| "some outputs failed their checks (see each file's notes)".to_string()))
        }
        Err(e) => {
            let _ = std::fs::remove_dir_all(&root);
            // The renderer's own message first; its log (page errors etc.) after.
            let chain: Vec<String> = e.chain().map(|c| c.to_string()).filter(|s| !s.is_empty() && s != "render").collect();
            let (msg, log): (Vec<_>, Vec<_>) = chain.into_iter().rev().partition(|_| true);
            result(false, vec![], &log, Some(msg.join("\n")))
        }
    }
}

fn collect(out: &Path, cwd: &Path, limits: &Limits) -> Result<Vec<RenderedFile>> {
    let mut names: Vec<PathBuf> = std::fs::read_dir(out)?.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
    names.sort();
    anyhow::ensure!(!names.is_empty(), "the render produced no files");
    anyhow::ensure!(names.len() <= 50, "the render produced {} files; at most 50", names.len());
    names
        .iter()
        .map(|p| {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            anyhow::ensure!(spec::valid_name(&name), "output {name:?} has an invalid name");
            Ok(RenderedFile { mime: reel::mime_of(p).split(';').next().unwrap_or("").to_string(), bytes: std::fs::metadata(p)?.len(), sha256: sha256_file(p)?, check: check_output(p, limits, cwd), name })
        })
        .collect()
}

/// A kept output's path (ids and names are validated, never paths).
pub fn output_path(render_id: &str, name: &str) -> Option<PathBuf> {
    let id_ok = render_id.len() > 8 && render_id.len() <= 41 && render_id.starts_with('r') && render_id[1..].chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    if !id_ok || !spec::valid_name(name) {
        return None;
    }
    let p = config::get().renders_dir.join(render_id).join("out").join(name);
    p.is_file().then_some(p)
}

/// Remove renders older than the retention period.
pub fn sweep() {
    let c = config::get();
    let cutoff = std::time::SystemTime::now() - Duration::from_secs(c.retention_days * 86_400);
    for entry in std::fs::read_dir(&c.renders_dir).into_iter().flatten().flatten() {
        if entry.metadata().and_then(|m| m.modified()).is_ok_and(|t| t < cutoff) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}
