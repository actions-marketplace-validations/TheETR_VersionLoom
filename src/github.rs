// VersionLoom by TheETR (https://github.com/TheETR/VersionLoom). MIT License, see LICENSE.

//! The few GitHub REST calls VersionLoom needs, over HTTPS with the workflow's token.
//! Releases and assets are kept as the JSON GitHub returns.

use std::path::Path;

use serde_json::{json, Value};

use crate::sources::request;
use crate::{fail, Result};

/// What publishing needs from GitHub. Implemented by the real API and by an in-memory fake in tests.
pub trait Repo {
    fn repository(&self) -> &str;
    fn has_token(&self) -> bool;
    fn calls(&self) -> usize;
    fn releases(&mut self, include_drafts: bool) -> Result<Vec<Value>>;
    fn latest_tag(&mut self) -> Result<Option<String>>;
    fn tag_exists(&mut self, tag: &str) -> Result<bool>;
    fn download_asset(&mut self, asset: &Value) -> Result<Vec<u8>>;
    fn create_release(&mut self, tag: &str, target: &str, name: &str, body: &str) -> Result<Value>;
    fn edit_release(&mut self, id: u64, fields: Value) -> Result<Value>;
    fn upload_asset(&mut self, release: &Value, path: &Path, name: &str) -> Result<Value>;
    fn rename_asset(&mut self, id: u64, name: &str) -> Result<Value>;
    fn delete_asset(&mut self, id: u64) -> Result<()>;

    fn make_latest(&mut self, id: u64) -> Result<Value> {
        self.edit_release(id, json!({"make_latest": "true"}))
    }

    /// A file of the default branch: (its blob sha, its content), or None if there is no such file.
    fn file(&mut self, path: &str) -> Result<Option<(String, Vec<u8>)>> {
        Err(fail!("cannot read {path} here"))
    }

    /// Commit a new version of a file to the default branch. `sha` is the one `file` returned.
    fn put_file(&mut self, path: &str, content: &[u8], sha: &str, message: &str) -> Result<()> {
        let _ = (content, sha, message);
        Err(fail!("cannot write {path} here"))
    }
}

pub fn id(v: &Value) -> u64 {
    v["id"].as_u64().unwrap_or(0)
}

pub fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

pub fn assets(release: &Value) -> Vec<Value> {
    release["assets"].as_array().cloned().unwrap_or_default()
}

pub(crate) fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub struct GitHub {
    pub repository: String,
    token: String,
    api: String,
    pub calls: usize,
}

impl GitHub {
    pub fn new(repository: &str, token: &str) -> Self {
        GitHub {
            repository: repository.into(),
            token: token.into(),
            api: std::env::var("GITHUB_API_URL").unwrap_or_else(|_| "https://api.github.com".into()),
            calls: 0,
        }
    }

    fn send(&mut self, method: &str, url: &str, accept: &str, kind: Option<&str>, body: Option<&[u8]>, timeout: u64) -> Result<Vec<u8>> {
        self.calls += 1;
        let auth = format!("Bearer {}", self.token);
        let mut headers = vec![("Accept", accept), ("X-GitHub-Api-Version", "2022-11-28")];
        if !self.token.is_empty() {
            headers.push(("Authorization", &auth));
        }
        if let Some(k) = kind {
            headers.push(("Content-Type", k));
        }
        request(method, url, &headers, body, timeout)
    }

    pub fn call(&mut self, method: &str, path: &str, payload: Option<Value>) -> Result<Value> {
        let url = if path.starts_with("https://") { path.to_string() } else { format!("{}/repos/{}/{path}", self.api, self.repository) };
        let data = payload.map(|p| serde_json::to_vec(&p)).transpose()?;
        let kind = data.as_ref().map(|_| "application/json");
        let raw = self.send(method, &url, "application/vnd.github+json", kind, data.as_deref(), 120)?;
        if raw.is_empty() {
            return Ok(Value::Null);
        }
        Ok(serde_json::from_slice(&raw)?)
    }
}

impl Repo for GitHub {
    fn repository(&self) -> &str {
        &self.repository
    }

    fn has_token(&self) -> bool {
        !self.token.is_empty()
    }

    fn calls(&self) -> usize {
        self.calls
    }

    fn releases(&mut self, include_drafts: bool) -> Result<Vec<Value>> {
        let mut found = Vec::new();
        for page in 1.. {
            let batch = self.call("GET", &format!("releases?per_page=100&page={page}"), None)?;
            let list = batch.as_array().cloned().unwrap_or_default();
            let n = list.len();
            found.extend(list.into_iter().filter(|r| include_drafts || r["draft"].as_bool() != Some(true)));
            if n < 100 {
                break;
            }
        }
        Ok(found)
    }

    fn latest_tag(&mut self) -> Result<Option<String>> {
        match self.call("GET", "releases/latest", None) {
            Ok(r) => Ok(r["tag_name"].as_str().map(String::from)),
            Err(e) if e.status() == Some(404) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn tag_exists(&mut self, tag: &str) -> Result<bool> {
        match self.call("GET", &format!("git/ref/tags/{}", encode(tag)), None) {
            Ok(_) => Ok(true),
            Err(e) if e.status() == Some(404) => Ok(false),
            Err(e) => Err(e),
        }
    }

    fn download_asset(&mut self, asset: &Value) -> Result<Vec<u8>> {
        let url = asset["url"].as_str().ok_or_else(|| fail!("asset without url"))?.to_string();
        self.send("GET", &url, "application/octet-stream", None, None, 600)
    }

    fn create_release(&mut self, tag: &str, target: &str, name: &str, body: &str) -> Result<Value> {
        self.call(
            "POST",
            "releases",
            Some(json!({"tag_name": tag, "target_commitish": target, "name": name, "body": body, "draft": true, "make_latest": "false"})),
        )
    }

    fn edit_release(&mut self, id: u64, fields: Value) -> Result<Value> {
        self.call("PATCH", &format!("releases/{id}"), Some(fields))
    }

    fn upload_asset(&mut self, release: &Value, path: &Path, name: &str) -> Result<Value> {
        let base = text(release, "upload_url").split('{').next().unwrap_or("").to_string();
        let url = format!("{base}?name={}", encode(name));
        let kind = if name.ends_with(".jar") {
            "application/java-archive"
        } else if name.ends_with(".txt") {
            "text/plain"
        } else {
            "application/octet-stream"
        };
        let data = std::fs::read(path)?;
        let raw = self.send("POST", &url, "application/vnd.github+json", Some(kind), Some(&data), 600)?;
        Ok(serde_json::from_slice(&raw)?)
    }

    fn rename_asset(&mut self, id: u64, name: &str) -> Result<Value> {
        self.call("PATCH", &format!("releases/assets/{id}"), Some(json!({"name": name})))
    }

    fn delete_asset(&mut self, id: u64) -> Result<()> {
        self.call("DELETE", &format!("releases/assets/{id}"), None).map(|_| ())
    }

    fn file(&mut self, path: &str) -> Result<Option<(String, Vec<u8>)>> {
        let path = path.split('/').map(encode).collect::<Vec<_>>().join("/");
        match self.call("GET", &format!("contents/{path}"), None) {
            Ok(data) => {
                let content = base64_decode(text(&data, "content")).ok_or_else(|| fail!("GitHub sent {path} in a form VersionLoom cannot read"))?;
                Ok(Some((text(&data, "sha").to_string(), content)))
            }
            Err(e) if e.status() == Some(404) => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn put_file(&mut self, path: &str, content: &[u8], sha: &str, message: &str) -> Result<()> {
        let path = path.split('/').map(encode).collect::<Vec<_>>().join("/");
        let mut body = json!({"message": message, "content": base64_encode(content)});
        // A new file has no sha yet.
        if !sha.is_empty() {
            body["sha"] = json!(sha);
        }
        self.call("PUT", &format!("contents/{path}"), Some(body)).map(|_| ())
    }
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Base64 as GitHub sends it: line breaks allowed, padding optional.
pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for c in text.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' | b' ' => continue,
            _ => return None,
        };
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_round_trip() {
        for s in ["", "f", "fo", "foo", "foob", "fooba", "foobar", "| ✓ |\n"] {
            assert_eq!(base64_decode(&base64_encode(s.as_bytes())).unwrap(), s.as_bytes());
        }
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_decode("Zm9v\nYmE=\n").unwrap(), b"fooba");
    }
}
