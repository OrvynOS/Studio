//! The renderers. Each works in its render's directory (`dir`, inputs there) and writes its
//! outputs to `dir/out`, within the tier's limits and the render's deadline.

pub mod code;
pub mod diagram;
pub mod ffmpeg;
pub mod html;
pub mod models;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{bail, Result};

use crate::spec::Limits;

pub struct Ctx {
    pub dir: PathBuf,
    pub out: PathBuf,
    pub limits: Limits,
    pub deadline: Instant,
    pub log: Vec<String>,
}

impl Ctx {
    pub fn remaining(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now()).max(Duration::from_secs(1))
    }

    pub fn fit(&self, width: f64, height: f64, what: &str) -> Result<()> {
        if width > self.limits.max_width as f64 || height > self.limits.max_height as f64 {
            bail!("{what} is {width}x{height}; this tier renders up to {}x{}", self.limits.max_width, self.limits.max_height);
        }
        Ok(())
    }
}
