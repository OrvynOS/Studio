//! Each render's programs run through a wrapper. On Linux with bubblewrap: their own namespaces, no
//! network (unless asked), the filesystem read-only, their own /tmp and /proc, every other render
//! hidden, and only this render's directory writable.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use reel::proc::{tail, Wrap};

use crate::config;

/// The wrapper for programs working in `dir`.
pub fn wrap_for(dir: &Path, network: bool) -> Wrap {
    let c = config::get();
    let Some(bwrap) = &c.bwrap else { return Wrap::none() };
    let d = dir.as_os_str().to_owned();
    let data = c.data_dir.as_os_str().to_owned();
    let mut prefix: Vec<std::ffi::OsString> = vec![bwrap.clone().into_os_string(), "--die-with-parent".into(), "--new-session".into(), "--unshare-all".into()];
    if network {
        prefix.push("--share-net".into());
    }
    for a in [["--ro-bind", "/", "/"], ["--dev", "/dev", ""], ["--proc", "/proc", ""], ["--tmpfs", "/tmp", ""]] {
        prefix.extend(a.iter().filter(|s| !s.is_empty()).map(Into::into));
    }
    // GPU workers: the fresh /dev above has no GPU, so pass the NVIDIA and DRI devices through
    // (models, Blender and AI video need them; nothing else is exposed).
    if c.class == "gpu" {
        for dev in gpu_devices() {
            prefix.extend(["--dev-bind".into(), dev.clone().into(), dev.into()]);
        }
    }
    // Hide every render (and anything else in the data dir), then expose this one.
    prefix.extend(["--tmpfs".into(), data, "--bind".into(), d.clone(), d.clone(), "--chdir".into(), d, "--".into()]);
    Wrap { prefix, env: Vec::new() }
}

/// /dev/nvidia* (nvidia0…, nvidiactl, nvidia-uvm, nvidia-modeset…) and /dev/dri, where present.
fn gpu_devices() -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir("/dev")
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with("nvidia"))
        .map(|n| format!("/dev/{n}"))
        .collect();
    if Path::new("/dev/nvidia-caps").is_dir() && !out.iter().any(|d| d == "/dev/nvidia-caps") {
        out.push("/dev/nvidia-caps".into());
    }
    if Path::new("/dev/dri").is_dir() {
        out.push("/dev/dri".into());
    }
    out.sort();
    out
}

pub struct Output {
    pub ok: bool,
    pub timed_out: bool,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

/// Run to completion with a deadline; output kept up to 64 MB.
pub fn run(wrap: &Wrap, program: &Path, args: &[&str], cwd: &Path, timeout: Duration, env: &[(&str, String)]) -> Result<Output> {
    let args: Vec<std::ffi::OsString> = args.iter().map(Into::into).collect();
    let mut cmd: Command = wrap.command(program, &args, cwd);
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| anyhow::anyhow!("couldn't start {}: {e}", program.display()))?;
    let mut out = child.stdout.take().unwrap();
    let mut err = child.stderr.take().unwrap();
    let t_out = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = std::io::Read::read_to_end(&mut std::io::Read::take(&mut out, 64 << 20), &mut v);
        v
    });
    let t_err = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = std::io::Read::read_to_end(&mut std::io::Read::take(&mut err, 1 << 20), &mut v);
        String::from_utf8_lossy(&v).into_owned()
    });
    let until = Instant::now() + timeout;
    let mut timed_out = false;
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break Some(s);
        }
        if Instant::now() >= until {
            timed_out = true;
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let stdout = t_out.join().unwrap_or_default();
    let stderr = t_err.join().unwrap_or_default();
    Ok(Output { ok: status.is_some_and(|s| s.success()), timed_out, stdout, stderr })
}

/// Run and fail with the program's last lines if it fails.
pub fn run_ok(what: &str, wrap: &Wrap, program: &Path, args: &[&str], cwd: &Path, timeout: Duration, env: &[(&str, String)]) -> Result<Output> {
    let o = run(wrap, program, args, cwd, timeout, env)?;
    if o.timed_out {
        bail!("{what} ran past this tier's render time");
    }
    if !o.ok {
        let text = if o.stderr.trim().is_empty() { String::from_utf8_lossy(&o.stdout).into_owned() } else { o.stderr.clone() };
        bail!("{what} failed:\n{}", tail(&text, 16));
    }
    Ok(o)
}
