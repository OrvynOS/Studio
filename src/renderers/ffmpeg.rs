//! ffmpeg from an args array. Files are named, never pathed: {in:clip.mp4} is an input file of the
//! render, {out:video.mp4} an output. Anything that could reach outside the render (absolute or
//! parent paths, URLs and protocols, filters that open files) is refused, on top of the sandbox.

use std::path::Path;

use anyhow::{bail, Context, Result};

use super::Ctx;
use crate::spec::{valid_name, Ffmpeg};
use crate::{config, sandbox};

/// Options that read or write files by themselves, or reach the network.
const BLOCKED_OPTIONS: &[&str] = &["-attach", "-dump_attachment", "-filter_script", "-filter_complex_script", "-/filter", "-/filter_complex", "-passlogfile", "-vstats_file", "-progress", "-report", "-sdp_file", "-init_hw_device", "-protocol_whitelist", "-protocol_blacklist", "-safe"];
/// Filters and options (followed by `=`) that open files, run commands or listen on sockets.
const BLOCKED_KEYS: &[&str] = &["movie", "amovie", "sendcmd", "asendcmd", "zmq", "azmq", "ladspa", "lv2", "frei0r", "lensfun", "subtitles", "ass", "textfile", "fontfile", "filename", "stats_file", "stats", "vidstabdetect", "vidstabtransform"];
const PROTOCOLS: &[&str] = &["file", "pipe", "concat", "subfile", "tcp", "udp", "http", "https", "rtmp", "rtp", "srt", "data", "crypto", "async", "cache", "fd", "unix", "tee"];

fn words(s: &str) -> impl Iterator<Item = (usize, &str)> {
    let b = s.as_bytes();
    let mut i = 0;
    std::iter::from_fn(move || {
        while i < b.len() && !(b[i].is_ascii_alphanumeric() || b[i] == b'_') {
            i += 1;
        }
        if i >= b.len() {
            return None;
        }
        let start = i;
        while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
            i += 1;
        }
        Some((i, &s[start..i]))
    })
}

/// Replace {in:name}/{out:name}; return the args and the outputs named.
fn substitute(arg: &str, dir: &Path, outputs: &mut Vec<String>) -> Result<(String, String)> {
    let mut out = String::new();
    let mut bare = String::new();
    let mut rest = arg;
    while let Some(start) = rest.find('{') {
        let (before, after) = rest.split_at(start);
        out.push_str(before);
        bare.push_str(before);
        let Some(end) = after.find('}') else {
            out.push_str(after);
            bare.push_str(after);
            rest = "";
            break;
        };
        let inner = &after[1..end];
        match inner.split_once(':') {
            Some(("in", name)) if valid_name(name) => {
                if !dir.join(name).is_file() {
                    bail!("{{in:{name}}} isn't one of the render's files");
                }
                out.push_str(name);
            }
            Some(("out", name)) if valid_name(name) => {
                outputs.push(name.to_string());
                out.push_str(&format!("out/{name}"));
            }
            _ => {
                out.push_str(&after[..=end]);
                bare.push_str(&after[..=end]);
            }
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    bare.push_str(rest);
    Ok((out, bare))
}

pub fn prepare_args(args: &[String], dir: &Path) -> Result<Vec<String>> {
    let mut outputs = Vec::new();
    let mut result = Vec::new();
    for (i, arg) in args.iter().enumerate() {
        let n = i + 1;
        if BLOCKED_OPTIONS.contains(&arg.to_ascii_lowercase().as_str()) {
            bail!("option {arg} isn't allowed");
        }
        let (real, bare) = substitute(arg, dir, &mut outputs)?;
        let lower = bare.to_ascii_lowercase();
        for (end, word) in words(&lower) {
            if BLOCKED_KEYS.contains(&word) && lower[end..].trim_start().starts_with('=') {
                bail!("argument {n} uses a filter or option that reads files; pass files as {{in:name}} inputs instead");
            }
            if PROTOCOLS.contains(&word) && lower[end..].starts_with(':') {
                bail!("argument {n} names a protocol; only {{in:...}} and {{out:...}} files are allowed");
            }
        }
        if lower.contains("://") {
            bail!("argument {n} names a protocol; only {{in:...}} and {{out:...}} files are allowed");
        }
        let b = bare.as_bytes();
        let path_like = bare.contains("..")
            || (0..b.len()).any(|j| {
                let at_start = j == 0 || b" =:,'\"".contains(&b[j - 1]);
                at_start && (b[j] == b'/' || b[j] == b'\\' || (j + 2 < b.len() && b[j].is_ascii_alphabetic() && b[j + 1] == b':' && (b[j + 2] == b'/' || b[j + 2] == b'\\')))
            });
        if path_like {
            bail!("argument {n} contains a path; use {{in:name}} or {{out:name}}");
        }
        result.push(real);
    }
    if outputs.is_empty() {
        bail!("name at least one output as {{out:name}}");
    }
    Ok(result)
}

pub fn render(spec: &Ffmpeg, ctx: &mut Ctx) -> Result<()> {
    let ffmpeg = config::get().ffmpeg.clone().context("ffmpeg isn't installed on this worker")?;
    let args = prepare_args(&spec.args, &ctx.dir)?;
    let mut all: Vec<&str> = vec!["-hide_banner", "-nostdin", "-y", "-loglevel", "warning"];
    all.extend(args.iter().map(String::as_str));
    let o = sandbox::run_ok("ffmpeg", &sandbox::wrap_for(&ctx.dir, false), &ffmpeg, &all, &ctx.dir, ctx.remaining(), &[])?;
    if !o.stderr.trim().is_empty() {
        ctx.log.push(format!("ffmpeg warnings:\n{}", reel::proc::tail(&o.stderr, 8)));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(args: &[&str]) -> String {
        let dir = std::env::temp_dir();
        match prepare_args(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>(), &dir) {
            Ok(_) => "accepted".into(),
            Err(e) => e.to_string(),
        }
    }

    #[test]
    fn refuses_escapes() {
        assert!(check(&["-i", "/etc/passwd", "{out:x.mp4}"]).contains("path"));
        assert!(check(&["-i", "C:\\secrets.txt", "{out:x.mp4}"]).contains("path"));
        assert!(check(&["-i", "{in:../x}", "{out:x.mp4}"]).contains("path"));
        assert!(check(&["-i", "https://example.com/a.mp4", "{out:x.mp4}"]).contains("protocol"));
        assert!(check(&["-i", "concat:a|b", "{out:x.mp4}"]).contains("protocol"));
        assert!(check(&["-vf", "movie=secret.png", "{out:x.mp4}"]).contains("reads files"));
        assert!(check(&["-vf", "drawtext=textfile=k.txt", "{out:x.mp4}"]).contains("reads files"));
        assert!(check(&["-attach", "x", "{out:x.mp4}"]).contains("isn't allowed"));
        assert!(check(&["-f", "lavfi", "-i", "testsrc2", "x.mp4"]).contains("{out:name}"));
    }

    #[test]
    fn allows_ordinary_work() {
        assert_eq!(check(&["-f", "lavfi", "-i", "testsrc2=size=640x360:rate=30:duration=1", "-vf", "scale=320:-2,fps=30000/1001", "{out:x.mp4}"]), "accepted");
        assert_eq!(check(&["-vf", "drawtext=text='Hi':font=Inter:fontsize=40", "{out:x.mp4}"]), "accepted");
    }
}
