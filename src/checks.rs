//! Every output is checked before an agent can deliver it: it opens, it's the kind of file its name
//! says, it's inside the tier's limits, and it isn't blank. The agent sees the notes and can fix
//! and render again; a file that fails can't be delivered (orvyn-core's studio).

use std::io::Read;
use std::path::Path;
use std::time::Duration;

use serde::Serialize;

use crate::config;
use crate::sandbox;
use crate::spec::Limits;

#[derive(Clone, Debug, Serialize)]
pub struct Check {
    pub ok: bool,
    pub notes: Vec<String>,
}

fn pass(notes: Vec<String>) -> Check {
    Check { ok: true, notes }
}
fn fail(mut notes: Vec<String>, why: &str) -> Check {
    notes.push(why.to_string());
    Check { ok: false, notes }
}

pub const ALLOWED: &[&str] = &[
    "mp4", "webm", "mov", "gif", "mp3", "wav", "m4a", "png", "jpg", "jpeg", "webp", "svg", "glb", "gltf", "ply", "obj", "stl", "fbx", "blend", "excalidraw", "json", "txt", "md", "html", "css", "js", "ts",
    "tsx", "srt", "vtt", "zip",
];
const MEDIA: &[&str] = &["mp4", "webm", "mov", "gif", "mp3", "wav", "m4a"];

pub struct Png {
    pub width: u32,
    pub height: u32,
    /// False when every pixel is (nearly) the same colour.
    pub varied: bool,
}

/// Decode enough of a PNG (8-bit, non-interlaced) to measure it.
pub fn read_png(buf: &[u8]) -> Option<Png> {
    if buf.len() < 33 || buf[..4] != [0x89, 0x50, 0x4e, 0x47] {
        return None;
    }
    let be = |at: usize| u32::from_be_bytes(buf[at..at + 4].try_into().unwrap());
    let (width, height, depth, color, interlace) = (be(16), be(20), buf[24], buf[25], buf[28]);
    let channels = match color {
        0 => 1,
        2 => 3,
        4 => 2,
        6 => 4,
        _ => return Some(Png { width, height, varied: true }),
    };
    if depth != 8 || interlace != 0 {
        return Some(Png { width, height, varied: true });
    }
    let mut idat = Vec::new();
    let mut at = 8;
    while at + 8 <= buf.len() {
        let len = be(at) as usize;
        let kind = &buf[at + 4..at + 8];
        if kind == b"IDAT" && at + 8 + len <= buf.len() {
            idat.extend_from_slice(&buf[at + 8..at + 8 + len]);
        }
        if kind == b"IEND" {
            break;
        }
        at += 12 + len;
    }
    let mut raw = Vec::new();
    flate2::read::ZlibDecoder::new(&idat[..]).read_to_end(&mut raw).ok()?;
    let stride = width as usize * channels;
    if raw.len() < (stride + 1) * height as usize {
        return None;
    }
    let mut prev = vec![0u8; stride];
    let mut first: Option<Vec<u8>> = None;
    let step = (((width as f64 * height as f64) / 4_000_000.0).sqrt().ceil() as usize).max(1);
    let mut varied = false;
    for y in 0..height as usize {
        let row_at = y * (stride + 1);
        let filter = raw[row_at];
        let mut line = raw[row_at + 1..row_at + 1 + stride].to_vec();
        for i in 0..stride {
            let a = if i >= channels { line[i - channels] as i32 } else { 0 };
            let b = prev[i] as i32;
            let c = if i >= channels { prev[i - channels] as i32 } else { 0 };
            let add = match filter {
                1 => a,
                2 => b,
                3 => (a + b) >> 1,
                4 => {
                    let p = a + b - c;
                    let (pa, pb, pc) = ((p - a).abs(), (p - b).abs(), (p - c).abs());
                    if pa <= pb && pa <= pc { a } else if pb <= pc { b } else { c }
                }
                _ => 0,
            };
            line[i] = (line[i] as i32 + add) as u8;
        }
        if !varied && y % step == 0 {
            let f = first.get_or_insert_with(|| line[..channels].to_vec()).clone();
            for x in (0..width as usize).step_by(step) {
                let px = &line[x * channels..x * channels + channels];
                if px.iter().zip(&f).any(|(v, w)| (*v as i32 - *w as i32).abs() > 8) {
                    varied = true;
                    break;
                }
            }
        }
        prev = line;
    }
    Some(Png { width, height, varied })
}

fn jpeg_size(buf: &[u8]) -> Option<(u16, u16)> {
    if buf.len() < 4 || buf[0] != 0xff || buf[1] != 0xd8 {
        return None;
    }
    let mut at = 2;
    while at + 9 < buf.len() {
        if buf[at] != 0xff {
            return None;
        }
        let marker = buf[at + 1];
        let len = u16::from_be_bytes([buf[at + 2], buf[at + 3]]) as usize;
        if (0xc0..=0xcf).contains(&marker) && ![0xc4, 0xc8, 0xcc].contains(&marker) {
            return Some((u16::from_be_bytes([buf[at + 7], buf[at + 8]]), u16::from_be_bytes([buf[at + 5], buf[at + 6]])));
        }
        at += 2 + len;
    }
    None
}

pub fn check_glb(buf: &[u8]) -> Check {
    let le = |at: usize| u32::from_le_bytes(buf[at..at + 4].try_into().unwrap());
    if buf.len() < 20 || le(0) != 0x4654_6c67 {
        return fail(vec![], "not a GLB file (no glTF header)");
    }
    if le(4) != 2 {
        return fail(vec![], &format!("glTF version {}; expected 2", le(4)));
    }
    if le(8) as usize != buf.len() {
        return fail(vec![], &format!("header says {} bytes, file has {}", le(8), buf.len()));
    }
    let chunk = le(12) as usize;
    if le(16) != 0x4e4f_534a || 20 + chunk > buf.len() {
        return fail(vec![], "first chunk isn't JSON");
    }
    let Ok(gltf) = serde_json::from_slice::<serde_json::Value>(&buf[20..20 + chunk]) else { return fail(vec![], "its JSON chunk doesn't parse") };
    if gltf["asset"]["version"] != "2.0" {
        return fail(vec![], "asset.version isn't 2.0");
    }
    let n = |k: &str| gltf[k].as_array().map(Vec::len).unwrap_or(0);
    let notes = vec![format!("{} meshes, {} nodes, {} materials, {} animations", n("meshes"), n("nodes"), n("materials"), n("animations"))];
    if n("meshes") == 0 { fail(notes, "no meshes: the model is empty") } else { pass(notes) }
}

fn check_media(path: &Path, limits: &Limits, cwd: &Path) -> Check {
    let c = config::get();
    let (Some(ffprobe), Some(ffmpeg)) = (&c.ffprobe, &c.ffmpeg) else { return fail(vec![], "ffprobe isn't installed to check it") };
    let wrap = reel::proc::Wrap::none();
    let p = path.to_string_lossy();
    let Ok(o) = sandbox::run(&wrap, ffprobe, &["-v", "error", "-show_format", "-show_streams", "-of", "json", &p], cwd, Duration::from_secs(60), &[]) else { return fail(vec![], "ffprobe can't read it") };
    let Ok(info) = serde_json::from_slice::<serde_json::Value>(&o.stdout) else { return fail(vec![], "ffprobe can't read it") };
    let duration: f64 = info["format"]["duration"].as_str().and_then(|d| d.parse().ok()).unwrap_or(0.0);
    let streams = info["streams"].as_array().cloned().unwrap_or_default();
    let video = streams.iter().find(|s| s["codec_type"] == "video");
    let audio = streams.iter().find(|s| s["codec_type"] == "audio");
    let mut note = format!("{duration:.2}s");
    if let Some(v) = video {
        note += &format!(", {} {}x{}", v["codec_name"].as_str().unwrap_or("?"), v["width"], v["height"]);
        if let Some(r) = v["avg_frame_rate"].as_str() {
            note += &format!(" @ {r}");
        }
    }
    note += &match audio {
        Some(a) => format!(", audio {}", a["codec_name"].as_str().unwrap_or("?")),
        None => ", no audio".into(),
    };
    let mut notes = vec![note];
    let mut ok = true;
    if video.is_none() && audio.is_none() {
        return fail(notes, "no video or audio streams");
    }
    if let Some(v) = video {
        if limits.max_video_seconds == 0.0 {
            ok = false;
            notes.push("video isn't included in this tier".into());
        }
        if duration > limits.max_video_seconds + 0.5 {
            ok = false;
            notes.push(format!("longer than this tier's {}s", limits.max_video_seconds));
        }
        if v["width"].as_u64().unwrap_or(0) > limits.max_width as u64 || v["height"].as_u64().unwrap_or(0) > limits.max_height as u64 {
            ok = false;
            notes.push(format!("larger than this tier's {}x{}", limits.max_width, limits.max_height));
        }
        let codec = v["codec_name"].as_str().unwrap_or("");
        if p.ends_with(".mp4") && !["h264", "hevc", "av1"].contains(&codec) {
            notes.push(format!("codec {codec}: some players won't open it (h264 plays everywhere)"));
        }
        let mid = format!("{:.3}", (duration / 2.0).max(0.0));
        if let Ok(f) = sandbox::run(&wrap, ffmpeg, &["-v", "error", "-ss", &mid, "-i", &p, "-frames:v", "1", "-vf", "scale=320:-2", "-f", "image2pipe", "-vcodec", "png", "pipe:1"], cwd, Duration::from_secs(60), &[]) {
            if read_png(&f.stdout).is_some_and(|png| !png.varied) {
                ok = false;
                notes.push("the middle frame is a single flat colour: the video looks blank".into());
            }
        }
    }
    if duration <= 0.0 {
        ok = false;
        notes.push("zero length".into());
    }
    Check { ok, notes }
}

/**
 * A PLY file (point clouds, Gaussian splats, meshes): a well-formed header with at least one
 * vertex, and as many bytes as the header promises (binary) or lines (ASCII).
 */
pub fn check_ply(buf: &[u8]) -> Check {
    let Some(end) = buf.windows(11).position(|w| w == b"end_header\n").map(|i| i + 11) else {
        return fail(vec![], "not a PLY file (no end_header)");
    };
    let head = String::from_utf8_lossy(&buf[..end]);
    let mut lines = head.lines();
    if lines.next() != Some("ply") {
        return fail(vec![], "not a PLY file");
    }
    let mut format = "";
    let mut elements: Vec<(String, u64, u64)> = vec![]; // name, count, bytes per item (binary, fixed-size props)
    let mut variable = false;
    for l in head.lines().skip(1) {
        let t: Vec<&str> = l.split_whitespace().collect();
        match t.as_slice() {
            ["format", f, _] => format = if f.starts_with("binary") { "binary" } else { "ascii" },
            ["element", name, n] => elements.push((name.to_string(), n.parse().unwrap_or(0), 0)),
            ["property", "list", ..] => variable = true,
            ["property", ty, _] => {
                let size = match *ty {
                    "char" | "uchar" | "int8" | "uint8" => 1,
                    "short" | "ushort" | "int16" | "uint16" => 2,
                    "int" | "uint" | "float" | "int32" | "uint32" | "float32" => 4,
                    "double" | "float64" => 8,
                    _ => 0,
                };
                if let Some(e) = elements.last_mut() {
                    e.2 += size;
                }
            }
            _ => {}
        }
    }
    let vertices = elements.iter().find(|e| e.0 == "vertex").map(|e| e.1).unwrap_or(0);
    if vertices == 0 {
        return fail(vec![], "the PLY has no vertices");
    }
    let props = head.lines().filter(|l| l.starts_with("property")).count();
    let splats = head.contains("f_dc_0") && head.contains("opacity");
    let mut notes = vec![format!("{vertices} {}", if splats { "Gaussian splats" } else { "vertices" }), format!("{props} properties")];
    if format == "binary" && !variable {
        let want: u64 = elements.iter().map(|e| e.1 * e.2).sum();
        let have = (buf.len() - end) as u64;
        if have < want {
            return fail(notes, &format!("the file is cut short ({have} of {want} bytes of data)"));
        }
    } else if format == "ascii" {
        let lines = buf[end..].split(|b| *b == b'\n').filter(|l| !l.is_empty()).count() as u64;
        if lines < vertices {
            return fail(notes, "fewer data lines than vertices");
        }
    }
    notes.push(format.to_string());
    pass(notes)
}

pub fn check_output(path: &Path, limits: &Limits, cwd: &Path) -> Check {
    let ext = path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if !ALLOWED.contains(&ext.as_str()) {
        return fail(vec![], &format!("{} isn't a deliverable file type", if ext.is_empty() { "no extension".into() } else { format!(".{ext}") }));
    }
    if size == 0 {
        return fail(vec![], "empty file");
    }
    if MEDIA.contains(&ext.as_str()) {
        return check_media(path, limits, cwd);
    }
    let Ok(buf) = std::fs::read(path) else { return fail(vec![], "unreadable") };
    let kb = format!("{:.1} KB", size as f64 / 1024.0);
    match ext.as_str() {
        "png" => match read_png(&buf) {
            None => fail(vec![], "not a readable PNG"),
            Some(p) => {
                let notes = vec![format!("{}x{}", p.width, p.height)];
                if p.width > limits.max_width * 3 || p.height > (limits.max_height * 3).max(16_000) {
                    fail(notes, "larger than this tier allows")
                } else if !p.varied {
                    fail(notes, "a single flat colour: the image looks blank")
                } else {
                    pass(notes)
                }
            }
        },
        "jpg" | "jpeg" => match jpeg_size(&buf) {
            Some((w, h)) => pass(vec![format!("{w}x{h}")]),
            None => fail(vec![], "not a readable JPEG"),
        },
        "webp" => {
            if buf.len() > 12 && &buf[..4] == b"RIFF" && &buf[8..12] == b"WEBP" { pass(vec![]) } else { fail(vec![], "not a WebP") }
        }
        "svg" => {
            let text = String::from_utf8_lossy(&buf);
            let lower = text.to_ascii_lowercase();
            if !(lower.contains("<svg") && lower.trim_end().ends_with("</svg>")) {
                fail(vec![], "not a complete SVG")
            } else if lower.contains("<script") || has_event_handler(&lower) {
                fail(vec![], "SVG contains scripts or event handlers")
            } else {
                pass(vec![kb])
            }
        }
        "glb" => check_glb(&buf),
        "ply" => check_ply(&buf),
        "excalidraw" | "json" | "gltf" => match serde_json::from_slice::<serde_json::Value>(&buf) {
            Err(_) => fail(vec![], "invalid JSON"),
            Ok(j) if ext == "excalidraw" => {
                let n = j["elements"].as_array().map(Vec::len).unwrap_or(0);
                if j["type"] != "excalidraw" || n == 0 { fail(vec![], "not an Excalidraw scene with elements") } else { pass(vec![format!("{n} elements")]) }
            }
            Ok(_) => pass(vec![]),
        },
        _ => pass(vec![kb]),
    }
}

/// ` onload=`, ` onclick =`… in SVG markup.
fn has_event_handler(lower: &str) -> bool {
    let b = lower.as_bytes();
    (0..b.len().saturating_sub(3)).any(|i| {
        b[i].is_ascii_whitespace() && b[i + 1] == b'o' && b[i + 2] == b'n' && {
            let mut j = i + 3;
            while j < b.len() && b[j].is_ascii_lowercase() {
                j += 1;
            }
            j > i + 3 && b[j..].iter().find(|c| !c.is_ascii_whitespace()) == Some(&b'=')
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glb(json: &str) -> Vec<u8> {
        let mut j = json.as_bytes().to_vec();
        while j.len() % 4 != 0 {
            j.push(b' ');
        }
        let mut out = Vec::new();
        out.extend(0x4654_6c67u32.to_le_bytes());
        out.extend(2u32.to_le_bytes());
        out.extend((20 + j.len() as u32).to_le_bytes());
        out.extend((j.len() as u32).to_le_bytes());
        out.extend(0x4e4f_534au32.to_le_bytes());
        out.extend(j);
        out
    }

    #[test]
    fn glb_checks() {
        assert!(check_glb(&glb(r#"{"asset":{"version":"2.0"},"meshes":[{"primitives":[]}],"nodes":[{"mesh":0}]}"#)).ok);
        assert!(!check_glb(&glb(r#"{"asset":{"version":"2.0"}}"#)).ok);
        assert!(!check_glb(b"hello world, definitely not binary glTF").ok);
    }

    #[test]
    fn svg_handlers() {
        assert!(has_event_handler("<svg onload=\"x()\">"));
        assert!(has_event_handler("<svg\n onclick = 'x'>"));
        assert!(!has_event_handler("<svg><text>online</text></svg>"));
    }
}
