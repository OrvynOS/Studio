//! A render's input files: text written inline, or public https files downloaded here (client
//! footage, images). Every connection goes to an address checked to be public (the checked
//! addresses are the ones dialled, so DNS can't be swapped in between), with a size cap.

use std::net::{IpAddr, SocketAddr};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use futures_util::StreamExt;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use tokio::io::AsyncWriteExt;

use crate::spec::InputFile;

const MAX_DOWNLOAD: u64 = 1 << 30; // 1 GB per file

/// True for addresses on the public internet (not loopback, private, link-local, CGNAT, multicast…).
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            !(a == 0 || a == 10 || a == 127 || a >= 224 || (a == 100 && (64..=127).contains(&b)) || (a == 169 && b == 254) || (a == 172 && (16..=31).contains(&b)) || (a == 192 && (b == 168 || b == 0)) || (a == 198 && (b == 18 || b == 19)))
        }
        IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_public(IpAddr::V4(v4));
            }
            let s = v6.segments();
            !(v6.is_loopback() || v6.is_unspecified() || (s[0] & 0xfe00) == 0xfc00 || (s[0] & 0xffc0) == 0xfe80 || (s[0] & 0xff00) == 0xff00)
        }
    }
}

/// Resolves names and refuses any that has a non-public address.
struct PublicOnly;

impl Resolve for PublicOnly {
    fn resolve(&self, name: Name) -> Resolving {
        Box::pin(async move {
            let host = name.as_str().to_string();
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), 443)).await?.collect();
            if addrs.is_empty() || !addrs.iter().all(|a| is_public(a.ip())) {
                return Err(format!("{host} isn't a public address").into());
            }
            Ok(Box::new(addrs.into_iter()) as Addrs)
        })
    }
}

pub fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .https_only(true)
        .dns_resolver(Arc::new(PublicOnly))
        .redirect(reqwest::redirect::Policy::limited(5))
        .timeout(Duration::from_secs(600))
        .connect_timeout(Duration::from_secs(20))
        .build()?)
}

async fn download(client: &reqwest::Client, url: &str, dest: &Path) -> Result<()> {
    let parsed = url::Url::parse(url)?;
    if let Some(url::Host::Ipv4(ip)) = parsed.host() {
        if !is_public(IpAddr::V4(ip)) {
            bail!("not a public address");
        }
    }
    if let Some(url::Host::Ipv6(ip)) = parsed.host() {
        if !is_public(IpAddr::V6(ip)) {
            bail!("not a public address");
        }
    }
    let res = client.get(url).send().await?.error_for_status()?;
    if res.content_length().is_some_and(|n| n > MAX_DOWNLOAD) {
        bail!("larger than 1 GB");
    }
    let mut file = tokio::fs::File::create(dest).await?;
    let mut seen = 0u64;
    let mut body = res.bytes_stream();
    while let Some(chunk) = body.next().await {
        let chunk = chunk?;
        seen += chunk.len() as u64;
        if seen > MAX_DOWNLOAD {
            bail!("larger than 1 GB");
        }
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    Ok(())
}

pub async fn write_inputs(dir: &Path, files: &[InputFile]) -> Result<()> {
    let mut seen = std::collections::HashSet::new();
    let client = client()?;
    for f in files {
        anyhow::ensure!(seen.insert(f.name().to_string()), "input {} is listed twice", f.name());
        let dest = dir.join(f.name());
        match f {
            InputFile::Inline { content, .. } => tokio::fs::write(&dest, content).await?,
            InputFile::Remote { url, name } => download(&client, url, &dest).await.with_context(|| format!("couldn't fetch input {name}"))?,
            InputFile::Local { path, name } => {
                let root = crate::config::get().local_root.clone().context("local files need a local Studio")?;
                let real = std::path::Path::new(path).canonicalize().with_context(|| format!("input {name}: {path} not found"))?;
                anyhow::ensure!(real.starts_with(&root) && real.is_file(), "input {name}: only files inside {} can be used", root.display());
                tokio::fs::copy(&real, &dest).await.with_context(|| format!("couldn't copy input {name}"))?;
            }
        }
    }
    Ok(())
}

/// Allow a page's request only to public https hosts (design reviews of a live page).
pub fn public_https(url: &url::Url) -> bool {
    if url.scheme() != "https" {
        return false;
    }
    let Some(host) = url.host_str() else { return false };
    use std::net::ToSocketAddrs;
    match (host.trim_matches(|c| c == '[' || c == ']'), 443).to_socket_addrs() {
        Ok(addrs) => {
            let v: Vec<_> = addrs.collect();
            !v.is_empty() && v.iter().all(|a| is_public(a.ip()))
        }
        Err(_) => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_addresses() {
        for ip in ["8.8.8.8", "1.1.1.1", "2606:4700::1111"] {
            assert!(is_public(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["127.0.0.1", "10.0.0.1", "172.16.5.4", "192.168.1.1", "169.254.169.254", "100.64.0.1", "0.0.0.0", "::1", "fd00::1", "fe80::1", "::ffff:127.0.0.1", "224.0.0.1"] {
            assert!(!is_public(ip.parse().unwrap()), "{ip}");
        }
    }
}
