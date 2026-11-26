//! Diagrams from a short list of shapes, text and arrows: drawn with Rough.js (hand-drawn, or clean
//! with no roughness) in Chromium, saved as SVG and PNG (2x), plus an .excalidraw scene of the same
//! elements so the client can keep editing it in Excalidraw.

use std::collections::HashMap;
use std::time::Duration;

use anyhow::{bail, Result};
use rand::Rng;
use serde_json::{json, Value};

use super::html::{launch, page_url};
use super::Ctx;
use crate::spec::{Diagram, DiagramElement};

#[derive(Clone, Copy)]
struct Box2 {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    shape: Shape,
}

#[derive(Clone, Copy, PartialEq)]
enum Shape {
    Rect,
    Ellipse,
    Diamond,
}

/// Where the line from `b`'s centre towards (tx, ty) leaves the shape.
fn edge_point(b: &Box2, tx: f64, ty: f64) -> [f64; 2] {
    let (cx, cy) = (b.x + b.w / 2.0, b.y + b.h / 2.0);
    let (dx, dy) = (tx - cx, ty - cy);
    if dx == 0.0 && dy == 0.0 {
        return [cx, cy];
    }
    let t = match b.shape {
        Shape::Ellipse => 1.0 / ((dx * dx) / (b.w / 2.0).powi(2) + (dy * dy) / (b.h / 2.0).powi(2)).sqrt(),
        Shape::Diamond => 1.0 / (dx.abs() / (b.w / 2.0) + dy.abs() / (b.h / 2.0)),
        Shape::Rect => (b.w / 2.0 / dx.abs().max(1e-9)).min(b.h / 2.0 / dy.abs().max(1e-9)),
    };
    [cx + dx * t, cy + dy * t]
}

/// Each element with absolute points for arrows and lines (from/to ids resolved to shape edges).
pub fn resolve(d: &Diagram) -> Result<Vec<(DiagramElement, Option<Vec<[f64; 2]>>)>> {
    let mut boxes = HashMap::new();
    for e in &d.elements {
        let shape = match e.kind.as_str() {
            "rect" | "text" => Shape::Rect,
            "ellipse" => Shape::Ellipse,
            "diamond" => Shape::Diamond,
            _ => continue,
        };
        if let Some(id) = &e.id {
            boxes.insert(id.clone(), Box2 { x: e.x, y: e.y, w: e.w, h: e.h, shape });
        }
    }
    d.elements
        .iter()
        .map(|e| {
            if e.kind != "arrow" && e.kind != "line" {
                return Ok((e.clone(), None));
            }
            let pts = if e.from.is_some() || e.to.is_some() {
                let a = e.from.as_ref().map(|id| boxes.get(id).copied().ok_or_else(|| anyhow::anyhow!("{} connects to an unknown id ({id})", e.kind))).transpose()?;
                let b = e.to.as_ref().map(|id| boxes.get(id).copied().ok_or_else(|| anyhow::anyhow!("{} connects to an unknown id ({id})", e.kind))).transpose()?;
                let ac = a.map(|a| [a.x + a.w / 2.0, a.y + a.h / 2.0]).unwrap_or([e.x, e.y]);
                let bc = b.map(|b| [b.x + b.w / 2.0, b.y + b.h / 2.0]).unwrap_or([e.x + e.w, e.y + e.h]);
                vec![a.map(|a| edge_point(&a, bc[0], bc[1])).unwrap_or(ac), b.map(|b| edge_point(&b, ac[0], ac[1])).unwrap_or(bc)]
            } else {
                match &e.points {
                    Some(p) if p.len() >= 2 => p.clone(),
                    _ => vec![[e.x, e.y], [e.x + e.w, e.y + e.h]],
                }
            };
            Ok((e.clone(), Some(pts)))
        })
        .collect()
}

/// The same diagram as an Excalidraw scene (Excalidraw fills in any field it needs on load).
pub fn to_excalidraw(d: &Diagram) -> Result<Value> {
    let resolved = resolve(d)?;
    let sketch = d.style == "sketch";
    let mut rng = rand::rng();
    let mut elements: Vec<Value> = Vec::new();
    let mut base = |id: &str, kind: &str, x: f64, y: f64, w: f64, h: f64, e: &DiagramElement| {
        json!({
            "id": id, "type": kind, "x": x, "y": y, "width": w, "height": h, "angle": 0,
            "strokeColor": e.stroke.clone().unwrap_or("#1e1e1e".into()),
            "backgroundColor": e.fill.clone().unwrap_or("transparent".into()),
            "fillStyle": if sketch { "hachure" } else { "solid" }, "strokeWidth": 2,
            "strokeStyle": if e.dashed == Some(true) { "dashed" } else { "solid" },
            "roughness": if sketch { 1 } else { 0 }, "opacity": 100, "groupIds": [], "frameId": null,
            "roundness": if kind == "rectangle" { json!({ "type": 3 }) } else { Value::Null },
            "seed": rng.random_range(1..i32::MAX), "version": 1, "versionNonce": rng.random_range(1..i32::MAX),
            "isDeleted": false, "boundElements": [], "updated": 1, "link": null, "locked": false,
        })
    };
    let text = |mut v: Value, container: Option<&str>, label: &str, size: f64| {
        v["backgroundColor"] = json!("transparent");
        for (k, val) in [("text", json!(label)), ("originalText", json!(label)), ("fontSize", json!(size)), ("fontFamily", json!(1)), ("textAlign", json!("center")), ("verticalAlign", json!("middle")), ("containerId", json!(container)), ("lineHeight", json!(1.25)), ("autoResize", json!(true))] {
            v[k] = val;
        }
        v
    };
    for (i, (e, pts)) in resolved.iter().enumerate() {
        let id = e.id.clone().unwrap_or(format!("el{i}"));
        let size = e.font_size.unwrap_or(20.0);
        if e.kind == "text" {
            let v = base(&id, "text", e.x, e.y, e.w, e.h, e);
            elements.push(text(v, None, e.label.as_deref().unwrap_or(""), size));
            continue;
        }
        if let Some(p) = pts {
            let [x0, y0] = p[0];
            let rel: Vec<[f64; 2]> = p.iter().map(|[x, y]| [x - x0, y - y0]).collect();
            let (xs, ys): (Vec<f64>, Vec<f64>) = rel.iter().map(|[x, y]| (*x, *y)).unzip();
            let span = |v: &[f64]| v.iter().cloned().fold(f64::MIN, f64::max) - v.iter().cloned().fold(f64::MAX, f64::min);
            let mut el = base(&id, &e.kind, x0, y0, span(&xs), span(&ys), e);
            el["points"] = json!(rel);
            el["lastCommittedPoint"] = Value::Null;
            el["startBinding"] = e.from.as_ref().map(|f| json!({ "elementId": f, "focus": 0, "gap": 4 })).unwrap_or(Value::Null);
            el["endBinding"] = e.to.as_ref().map(|t| json!({ "elementId": t, "focus": 0, "gap": 4 })).unwrap_or(Value::Null);
            el["startArrowhead"] = Value::Null;
            el["endArrowhead"] = if e.kind == "arrow" { json!("arrow") } else { Value::Null };
            for end in [&e.from, &e.to].into_iter().flatten() {
                if let Some(target) = elements.iter_mut().find(|x| x["id"] == *end) {
                    target["boundElements"].as_array_mut().unwrap().push(json!({ "id": id, "type": "arrow" }));
                }
            }
            if let Some(label) = &e.label {
                let m = (p.len() - 1) / 2;
                let (a, b) = (p[m], p[m + 1]);
                let tid = format!("{id}-label");
                let tv = base(&tid, "text", (a[0] + b[0]) / 2.0 - 60.0, (a[1] + b[1]) / 2.0 - size * 0.6, 120.0, size * 1.25, e);
                el["boundElements"].as_array_mut().unwrap().push(json!({ "id": tid, "type": "text" }));
                elements.push(el);
                elements.push(text(tv, Some(&id), label, size));
            } else {
                elements.push(el);
            }
            continue;
        }
        let kind = if e.kind == "rect" { "rectangle" } else { e.kind.as_str() };
        let mut shape = base(&id, kind, e.x, e.y, e.w, e.h, e);
        if let Some(label) = &e.label {
            let tid = format!("{id}-label");
            let tv = base(&tid, "text", e.x + 8.0, e.y + e.h / 2.0 - size * 0.6, e.w - 16.0, size * 1.25, e);
            shape["boundElements"].as_array_mut().unwrap().push(json!({ "id": tid, "type": "text" }));
            elements.push(shape);
            elements.push(text(tv, Some(&id), label, size));
        } else {
            elements.push(shape);
        }
    }
    Ok(json!({ "type": "excalidraw", "version": 2, "source": "https://orvyn.cash", "elements": elements, "appState": { "viewBackgroundColor": d.background.clone().unwrap_or("#ffffff".into()), "gridSize": null }, "files": {} }))
}

const DRAW: &str = r##"
import rough from "/lib/rough/rough.esm.js";
const { spec, els } = JSON.parse(document.getElementById("data").textContent);
const svg = document.getElementById("d");
const rc = rough.svg(svg);
const sketch = spec.style === "sketch";
const font = sketch ? "'Segoe Print','Comic Neue','Comic Sans MS',cursive" : "Inter,'Segoe UI',Helvetica,Arial,sans-serif";
const measure = document.createElement("canvas").getContext("2d");
const NS = "http://www.w3.org/2000/svg";
const opts = (e, seed) => ({ seed, roughness: sketch ? 1.1 : 0, bowing: sketch ? 1 : 0, stroke: e.stroke || "#1e1e1e", strokeWidth: 2, fill: e.fill && e.fill !== "transparent" ? e.fill : undefined, fillStyle: sketch ? "hachure" : "solid", hachureGap: 6, strokeLineDash: e.dashed ? [8, 6] : undefined });
function wrap(text, size, maxWidth) {
  measure.font = size + "px " + font;
  const lines = [];
  for (const para of String(text).split("\n")) {
    let line = "";
    for (const word of para.split(/\s+/)) {
      const next = line ? line + " " + word : word;
      if (line && measure.measureText(next).width > maxWidth) { lines.push(line); line = word; } else line = next;
    }
    lines.push(line);
  }
  return lines;
}
function label(text, cx, cy, size, maxWidth, color, backing) {
  const lines = wrap(text, size, maxWidth);
  const lh = size * 1.25;
  if (backing) {
    measure.font = size + "px " + font;
    const w = Math.max(...lines.map((l) => measure.measureText(l).width)) + 10;
    const r = document.createElementNS(NS, "rect");
    Object.entries({ x: cx - w / 2, y: cy - (lines.length * lh) / 2 - 2, width: w, height: lines.length * lh + 4, fill: spec.background, rx: 3 }).forEach(([k, v]) => r.setAttribute(k, v));
    svg.appendChild(r);
  }
  const t = document.createElementNS(NS, "text");
  t.setAttribute("font-family", font); t.setAttribute("font-size", size); t.setAttribute("fill", color || "#1e1e1e"); t.setAttribute("text-anchor", "middle");
  lines.forEach((l, i) => { const s = document.createElementNS(NS, "tspan"); s.setAttribute("x", cx); s.setAttribute("y", cy - ((lines.length - 1) * lh) / 2 + i * lh + size * 0.35); s.textContent = l; t.appendChild(s); });
  svg.appendChild(t);
}
els.forEach(([e, pts], i) => {
  const seed = i + 1;
  const size = e.fontSize || 20;
  if (e.type === "rect") svg.appendChild(rc.rectangle(e.x, e.y, e.w, e.h, opts(e, seed)));
  else if (e.type === "ellipse") svg.appendChild(rc.ellipse(e.x + e.w / 2, e.y + e.h / 2, e.w, e.h, opts(e, seed)));
  else if (e.type === "diamond") svg.appendChild(rc.polygon([[e.x + e.w / 2, e.y], [e.x + e.w, e.y + e.h / 2], [e.x + e.w / 2, e.y + e.h], [e.x, e.y + e.h / 2]], opts(e, seed)));
  if (pts) {
    svg.appendChild(rc.linearPath(pts, opts(e, seed)));
    if (e.type === "arrow") {
      const [a, b] = [pts[pts.length - 2], pts[pts.length - 1]];
      const ang = Math.atan2(b[1] - a[1], b[0] - a[0]);
      for (const side of [-1, 1]) {
        const h = [b[0] - 14 * Math.cos(ang + side * 0.45), b[1] - 14 * Math.sin(ang + side * 0.45)];
        svg.appendChild(rc.line(b[0], b[1], h[0], h[1], opts(e, seed + 100 + side)));
      }
    }
    if (e.label) {
      const m = Math.floor((pts.length - 1) / 2);
      const [p, q] = [pts[m], pts[m + 1]];
      label(e.label, (p[0] + q[0]) / 2, (p[1] + q[1]) / 2, size * 0.8, 220, e.stroke, true);
    }
  } else if (e.label) label(e.label, e.x + e.w / 2, e.y + e.h / 2, size, Math.max(40, e.w - 16), e.type === "text" ? e.stroke : "#1e1e1e", false);
});
window.__svg = new XMLSerializer().serializeToString(svg);
window.__done = true;
"##;

pub fn render(d: &Diagram, ctx: &mut Ctx) -> Result<()> {
    let resolved = resolve(d)?;
    let bg = d.background.clone().unwrap_or("#ffffff".into());
    let data = json!({ "spec": { "style": d.style, "background": bg }, "els": resolved.iter().map(|(e, p)| json!([e, p])).collect::<Vec<_>>() }).to_string().replace("</", "<\\/");
    let page = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><style>html,body{{margin:0;background:{bg}}}svg{{display:block}}</style></head><body><svg id=\"d\" xmlns=\"http://www.w3.org/2000/svg\" width=\"{w}\" height=\"{h}\" viewBox=\"0 0 {w} {h}\"></svg><script type=\"application/json\" id=\"data\">{data}</script><script type=\"module\">{DRAW}</script></body></html>",
        w = d.width,
        h = d.height
    );
    std::fs::write(ctx.dir.join(".diagram.html"), page)?;
    let mut b = launch(ctx, false)?;
    b.viewport(d.width, d.height, 2.0)?;
    b.goto(&page_url(".diagram.html"), ctx.remaining().min(Duration::from_secs(30)))?;
    let ready = b.evaluate("new Promise((r) => { const t = Date.now(); (function wait() { if (window.__done) r(true); else if (Date.now() - t > 10000) r(false); else setTimeout(wait, 20); })(); })")?;
    if ready != json!(true) {
        let why = b.errors().first().cloned().unwrap_or_default();
        bail!("the diagram didn't draw{}", if why.is_empty() { String::new() } else { format!(": {why}") });
    }
    let svg = b.evaluate("window.__svg")?;
    std::fs::write(ctx.out.join(format!("{}.svg", d.name)), format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n{}\n", svg.as_str().unwrap_or("")))?;
    std::fs::write(ctx.out.join(format!("{}.png", d.name)), b.screenshot(None, false)?)?;
    b.close();
    std::fs::write(ctx.out.join(format!("{}.excalidraw", d.name)), serde_json::to_vec_pretty(&to_excalidraw(d)?)?)?;
    ctx.log.push(format!("{} elements, {}x{} (PNG at 2x)", d.elements.len(), d.width, d.height));
    Ok(())
}
