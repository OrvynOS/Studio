//! Signed file links: HMAC-SHA256 over `<render>/<name>:<expires>` with the shared key. The API
//! makes them (orvyn-core's studio::file_link); the worker checks them.

use hmac::{Hmac, Mac};
use sha2::Sha256;

pub fn sign(key: &str, render_id: &str, name: &str, expires: i64) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(key.as_bytes()).expect("any key length");
    mac.update(format!("{render_id}/{name}:{expires}").as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

pub fn verify(key: &str, render_id: &str, name: &str, expires: i64, signature: &str) -> bool {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(i64::MAX);
    if expires < now {
        return false;
    }
    let Ok(given) = hex::decode(signature) else { return false };
    let mut mac = Hmac::<Sha256>::new_from_slice(key.as_bytes()).expect("any key length");
    mac.update(format!("{render_id}/{name}:{expires}").as_bytes());
    mac.verify_slice(&given).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links() {
        let exp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64 + 600;
        let sig = sign("k".repeat(32).as_str(), "rabc12345", "video.mp4", exp);
        assert!(verify(&"k".repeat(32), "rabc12345", "video.mp4", exp, &sig));
        assert!(!verify(&"k".repeat(32), "rabc12345", "other.mp4", exp, &sig));
        assert!(!verify(&"k".repeat(32), "rabc12345", "video.mp4", 1000, &sign(&"k".repeat(32), "rabc12345", "video.mp4", 1000)));
        assert!(!verify(&"x".repeat(32), "rabc12345", "video.mp4", exp, &sig));
    }
}
