//! HTML → images and video, in headless Chromium (via the reel crate).
//!
//! Pages load from https://studio.local/ (the render's files) and can use, with no network:
//! /lib/gsap/gsap.min.js (and GSAP's plugins), /lib/three/build/three.module.js (and
//! /lib/three/examples/jsm/...), /lib/rough/rough.esm.js, the Orvyn Engine player at
//! /lib/engine/player.js (+ orvyn_engine.wasm), and Reel's runtime at /_reel/reel.js.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use reel::browser::{dir_router, Browser, BrowserOptions, Route};
use reel::render::{capture_video, render_film, Capture, FilmOptions, Limits, VIRTUAL_TIME};
use url::Url;

use super::Ctx;
use crate::spec::{DesignReview, HtmlStill, HtmlVideo, Reel};
use crate::{config, inputs, sandbox};

pub const ORIGIN: &str = "https://studio.local/";

/// /lib/<name>/... → the shipped libraries.
pub fn libs() -> reel::render::Extra {
    let dir = config::get().lib_dir.clone();
    let engine = config::get().engine_dir.clone();
    Arc::new(move |path: &str| {
        let rest = path.strip_prefix("lib/")?;
        let (root, sub) = if let Some(s) = rest.strip_prefix("engine/") {
            (engine.clone(), s)
        } else if let Some(s) = rest.strip_prefix("gsap/") {
            (dir.join("gsap").join("dist"), s)
        } else if let Some(s) = rest.strip_prefix("three/") {
            (dir.join("three"), s)
        } else if let Some(s) = rest.strip_prefix("rough/") {
            (dir.join("roughjs").join("bundled"), s)
        } else {
            return Some(Route::Block);
        };
        Some(reel::inside(&root, sub).map(Route::File).unwrap_or(Route::Block))
    })
}

pub fn launch(ctx: &Ctx, public_web: bool) -> Result<Browser> {
    let c = config::get();
    let chrome = c.chrome.clone().context("Chromium isn't installed on this worker")?;
    let origin = Url::parse(ORIGIN)?;
    let remote: Option<Arc<dyn Fn(&Url) -> bool + Send + Sync>> = if public_web { Some(Arc::new(inputs::public_https)) } else { None };
    let router = dir_router(&ctx.dir, &origin, Some(libs()), remote);
    Browser::launch(BrowserOptions { chrome, profile_dir: ctx.dir.join(".chrome"), cwd: ctx.dir.clone(), timeout: ctx.remaining(), router, wrap: sandbox::wrap_for(&ctx.dir, public_web) })
}

pub fn page_url(entry: &str) -> String {
    format!("{ORIGIN}{}", percent_encoding::utf8_percent_encode(entry, percent_encoding::NON_ALPHANUMERIC))
}

fn open(ctx: &Ctx, entry: &str, width: u32, height: u32, scale: f64, virtual_time: bool, url: Option<&str>) -> Result<Browser> {
    let mut b = launch(ctx, url.is_some())?;
    b.viewport(width, height, scale)?;
    if virtual_time {
        b.before_load(VIRTUAL_TIME)?;
    }
    b.goto(url.map(str::to_string).unwrap_or_else(|| page_url(entry)).as_str(), ctx.remaining().min(Duration::from_secs(60)))?;
    // Pages that finish loading later (a game, a chart fetching data) set window.__reelReady.
    b.evaluate("(async () => { if (window.__reelReady) await Promise.race([window.__reelReady, new Promise((r) => setTimeout(r, 20000))]); return true; })()")?;
    Ok(b)
}

fn report(b: &Browser, ctx: &mut Ctx) {
    let errors = b.errors();
    if !errors.is_empty() {
        ctx.log.push(format!("page errors:\n{}", errors.iter().take(8).cloned().collect::<Vec<_>>().join("\n")));
    }
    let blocked = b.blocked();
    if !blocked.is_empty() {
        ctx.log.push(format!("blocked requests (renders have no network; ship files with the render or use /lib/...):\n{}", blocked.iter().take(8).cloned().collect::<Vec<_>>().join("\n")));
    }
}

pub fn still(spec: &HtmlStill, ctx: &mut Ctx) -> Result<()> {
    for (i, v) in spec.viewports.iter().enumerate() {
        ctx.fit(v.width as f64 * v.scale, v.height as f64 * v.scale, &format!("viewport {}", i + 1))?;
        let mut b = open(ctx, &spec.entry, v.width, v.height, v.scale, false, None)?;
        let png = b.screenshot(None, spec.full_page)?;
        let name = if spec.viewports.len() == 1 { format!("{}.png", spec.name) } else { format!("{}-{}x{}{}.png", spec.name, v.width, v.height, if v.scale > 1.0 { format!("@{}x", v.scale) } else { String::new() }) };
        std::fs::write(ctx.out.join(name), png)?;
        if i == 0 {
            report(&b, ctx);
        }
        b.close();
    }
    Ok(())
}

pub fn video(spec: &HtmlVideo, ctx: &mut Ctx) -> Result<()> {
    let ffmpeg = config::get().ffmpeg.clone().context("ffmpeg isn't installed on this worker")?;
    if ctx.limits.max_video_seconds == 0.0 {
        bail!("video isn't included in this tier");
    }
    if spec.seconds > ctx.limits.max_video_seconds {
        bail!("{}s is longer than this tier's {}s", spec.seconds, ctx.limits.max_video_seconds);
    }
    ctx.fit(spec.width as f64, spec.height as f64, "the video")?;
    if !spec.name.ends_with(".mp4") {
        bail!("html-video writes MP4: name it *.mp4");
    }
    let (w, h) = (spec.width - spec.width % 2, spec.height - spec.height % 2);
    let frames = (spec.seconds * spec.fps as f64).round() as u32;
    let mut b = open(ctx, &spec.entry, w, h, 1.0, true, None)?;
    let audio = match &spec.audio {
        Some(a) => {
            anyhow::ensure!(ctx.dir.join(a).is_file(), "audio {a} isn't one of the render's files");
            Some((vec!["-i".into(), a.into()], "[1:a]anull[aout]".to_string()))
        }
        None => None,
    };
    let started = std::time::Instant::now();
    let out = ctx.out.join(&spec.name);
    capture_video(&mut b, Capture { ffmpeg: &ffmpeg, wrap: &sandbox::wrap_for(&ctx.dir, false), cwd: &ctx.dir, out: &out, fps: spec.fps, from: 0.0, frames, crf: 18, audio, on_frame: None })?;
    ctx.log.push(format!("{frames} frames at {} fps, {w}x{h}, captured in {:.1}s", spec.fps, started.elapsed().as_secs_f64()));
    report(&b, ctx);
    b.close();
    Ok(())
}

/// A Reel film: size, length, audio and captions come from the film itself.
pub fn film(spec: &Reel, ctx: &mut Ctx) -> Result<()> {
    let c = config::get();
    let chrome = c.chrome.clone().context("Chromium isn't installed on this worker")?;
    let ffmpeg = c.ffmpeg.clone().context("ffmpeg isn't installed on this worker")?;
    if ctx.limits.max_video_seconds == 0.0 {
        bail!("video isn't included in this tier");
    }
    let mut o = FilmOptions::new(chrome, ffmpeg, ctx.dir.clone(), spec.entry.clone(), ctx.out.join(&spec.name), ctx.dir.join(".chrome"));
    o.timeout = ctx.remaining();
    o.from = spec.from;
    o.to = spec.to;
    o.origin = Url::parse(ORIGIN)?;
    o.extra = Some(libs());
    o.wrap = sandbox::wrap_for(&ctx.dir, false);
    o.limits = Limits { max_seconds: Some(ctx.limits.max_video_seconds), max_width: Some(ctx.limits.max_width), max_height: Some(ctx.limits.max_height) };
    let r = render_film(&o, None)?;
    ctx.log.push(format!(
        "{}x{} @ {} fps, {} frames, {} audio track(s), {} caption(s), rendered in {:.1}s",
        r.meta.width,
        r.meta.height,
        r.meta.fps,
        r.frames,
        r.meta.audio.len(),
        r.meta.captions.len(),
        r.seconds
    ));
    if !r.errors.is_empty() {
        ctx.log.push(format!("page errors:\n{}", r.errors.join("\n")));
    }
    if !r.blocked.is_empty() {
        ctx.log.push(format!("blocked requests:\n{}", r.blocked.join("\n")));
    }
    Ok(())
}

/// Runs in the page: what a reviewer would flag first, measured.
const REVIEW: &str = r##"(() => {
  const vw = window.innerWidth;
  const out = [];
  const add = (severity, kind, message, where) => out.push({ severity, kind, message, where: where || null });
  const describe = (el) => {
    let s = el.tagName.toLowerCase();
    if (el.id) s += "#" + el.id;
    const cls = typeof el.className === "string" ? el.className.trim().split(/\s+/).filter(Boolean).slice(0, 2) : [];
    if (cls.length) s += "." + cls.join(".");
    const text = (el.innerText || el.getAttribute("aria-label") || el.getAttribute("alt") || "").trim().replace(/\s+/g, " ").slice(0, 40);
    return text ? s + ' "' + text + '"' : s;
  };
  const visible = (el) => { const r = el.getBoundingClientRect(); const cs = getComputedStyle(el); return r.width > 0 && r.height > 0 && cs.visibility !== "hidden" && cs.display !== "none" && Number(cs.opacity) > 0.05; };
  const all = [...document.body.querySelectorAll("*")].filter(visible);
  const overflow = document.documentElement.scrollWidth - vw;
  if (overflow > 1) {
    const wide = all.filter((el) => el.getBoundingClientRect().right > vw + 1).sort((a, b) => b.getBoundingClientRect().right - a.getBoundingClientRect().right).slice(0, 3);
    add("high", "horizontal-scroll", "The page scrolls sideways by " + overflow + "px at " + vw + "px wide.", wide.map(describe).join("; "));
  }
  const parse = (c) => { const m = c.match(/rgba?\(([^)]+)\)/); if (!m) return null; const p = m[1].split(/[ ,\/]+/).filter(Boolean).map(Number); return { r: p[0], g: p[1], b: p[2], a: p.length > 3 ? p[3] : 1 }; };
  const lum = (c) => { const f = (v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : Math.pow((v + 0.055) / 1.055, 2.4); }; return 0.2126 * f(c.r) + 0.7152 * f(c.g) + 0.0722 * f(c.b); };
  const background = (el) => {
    for (let e = el; e; e = e.parentElement) {
      const cs = getComputedStyle(e);
      if (cs.backgroundImage && cs.backgroundImage !== "none") return null;
      const c = parse(cs.backgroundColor);
      if (c && c.a > 0.9) return c;
    }
    return { r: 255, g: 255, b: 255, a: 1 };
  };
  let lowContrast = 0, smallText = 0;
  for (const el of all) {
    const own = [...el.childNodes].some((n) => n.nodeType === 3 && n.textContent.trim().length > 1);
    if (!own) continue;
    const cs = getComputedStyle(el);
    const size = parseFloat(cs.fontSize);
    const bold = Number(cs.fontWeight) >= 700;
    if (size < 12 && smallText < 5) { smallText++; add("medium", "small-text", "Text at " + size + "px is hard to read; use 12px or more (16px for body text).", describe(el)); }
    const fg = parse(cs.color); const bg = background(el);
    if (!fg || !bg) continue;
    const a = fg.a;
    const mixed = { r: fg.r * a + bg.r * (1 - a), g: fg.g * a + bg.g * (1 - a), b: fg.b * a + bg.b * (1 - a) };
    const l1 = lum(mixed), l2 = lum(bg);
    const ratio = (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
    const need = size >= 24 || (bold && size >= 18.66) ? 3 : 4.5;
    if (ratio < need && lowContrast < 8) { lowContrast++; add("high", "contrast", "Contrast " + ratio.toFixed(2) + ":1, below " + need + ":1 (WCAG AA).", describe(el)); }
  }
  let tiny = 0;
  for (const el of all.filter((e) => e.matches("a[href], button, input:not([type=hidden]), select, textarea, [role=button], [onclick]"))) {
    const r = el.getBoundingClientRect();
    if ((r.width < 24 || r.height < 24) && tiny < 6) { tiny++; add("medium", "tap-target", "Tap target " + Math.round(r.width) + "x" + Math.round(r.height) + "px; make it at least 24x24 (44x44 on phones is better).", describe(el)); }
  }
  for (const img of [...document.images]) {
    if (img.complete && img.naturalWidth === 0) add("high", "broken-image", "Image didn't load.", img.currentSrc || img.src);
    else if (!img.hasAttribute("alt")) add("medium", "alt-text", "Image has no alt text.", img.currentSrc || img.src);
  }
  const heads = [...document.querySelectorAll("h1,h2,h3,h4,h5,h6")].filter(visible);
  if (!heads.some((h) => h.tagName === "H1")) add("low", "headings", "No visible h1.", null);
  for (let i = 1; i < heads.length; i++) { const a = +heads[i - 1].tagName[1], b = +heads[i].tagName[1]; if (b > a + 1) { add("low", "headings", "Heading level jumps from h" + a + " to h" + b + ".", describe(heads[i])); break; } }
  for (const el of all.filter((e) => getComputedStyle(e).textOverflow === "ellipsis" || getComputedStyle(e).overflow === "hidden").slice(0, 200)) {
    if (el.scrollWidth > el.clientWidth + 1 && [...el.childNodes].some((n) => n.nodeType === 3 && n.textContent.trim())) { add("low", "clipped-text", "Text is cut off.", describe(el)); break; }
  }
  if (!document.querySelector('meta[name="viewport"]')) add("medium", "viewport", "No viewport meta tag: phones will show a zoomed-out desktop page.", null);
  if (!document.documentElement.lang) add("low", "lang", "The page has no lang attribute.", null);
  if (!document.title.trim()) add("low", "title", "The page has no title.", null);
  return { layoutWidth: vw, height: document.documentElement.scrollHeight, findings: out };
})()"##;

pub fn review(spec: &DesignReview, ctx: &mut Ctx) -> Result<()> {
    let mut widths = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    let mut blocked: Vec<String> = Vec::new();
    for &width in &spec.widths {
        let height = if width < 600 { (width as f64 * 2.1) as u32 } else { (width as f64 * 0.62) as u32 };
        let mut b = open(ctx, &spec.entry, width, height, 1.0, false, spec.url.as_deref())?;
        let mut found = b.evaluate(REVIEW)?;
        found["width"] = serde_json::json!(width);
        std::fs::write(ctx.out.join(format!("review-{width}.png")), b.screenshot(None, true)?)?;
        let list = found["findings"].as_array().cloned().unwrap_or_default();
        let mut counts = std::collections::BTreeMap::<String, usize>::new();
        for f in &list {
            *counts.entry(f["severity"].as_str().unwrap_or("?").to_string()).or_default() += 1;
        }
        let summary: Vec<String> = counts.iter().map(|(k, v)| format!("{v} {k}")).collect();
        ctx.log.push(format!("{width}px: {} findings ({})", list.len(), if summary.is_empty() { "none".into() } else { summary.join(", ") }));
        errors.extend(b.errors());
        blocked.extend(b.blocked());
        widths.push(found);
        b.close();
    }
    errors.dedup();
    blocked.dedup();
    if !errors.is_empty() {
        ctx.log.push(format!("page errors:\n{}", errors.iter().take(6).cloned().collect::<Vec<_>>().join("\n")));
    }
    let report = serde_json::json!({
        "page": spec.url.clone().unwrap_or(spec.entry.clone()),
        "widths": widths,
        "pageErrors": errors.into_iter().take(20).collect::<Vec<_>>(),
        "blockedRequests": blocked.into_iter().take(20).collect::<Vec<_>>(),
    });
    std::fs::write(ctx.out.join("findings.json"), serde_json::to_vec_pretty(&report)?)?;
    Ok(())
}
