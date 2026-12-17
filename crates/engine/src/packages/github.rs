//! Explicit, read-only GitHub transport. Credentials belong to the developer's
//! existing gh session. No token or arbitrary URL is a package argument.
use super::*;
use bundle::{MAX_ARCHIVE, MAX_INDEX, Release};
use std::{
    io::Read,
    process::{Command, Stdio},
    sync::mpsc::sync_channel,
    time::Duration,
};

pub trait Transport {
    fn get(&self, path: &str, accept: &str, limit: usize) -> Result<Vec<u8>>;
}
pub struct Gh;
impl Transport for Gh {
    fn get(&self, path: &str, accept: &str, limit: usize) -> Result<Vec<u8>> {
        let mut child = Command::new("gh")
            .args([
                "api",
                "--hostname",
                "github.com",
                "--method",
                "GET",
                path,
                "--header",
                &format!("Accept: {accept}"),
            ])
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .context("install the GitHub CLI or supply a local mirror")?;
        let pipe = child
            .stdout
            .take()
            .context("cannot read GitHub CLI output")?;
        let (tx, rx) = sync_channel(1);
        std::thread::spawn(move || {
            let mut body = Vec::new();
            let sent = pipe
                .take(limit as u64 + 1)
                .read_to_end(&mut body)
                .map(|_| body);
            let _ = tx.send(sent);
        });
        let result = rx.recv_timeout(Duration::from_secs(45));
        if !matches!(&result,Ok(Ok(bytes)) if bytes.len()<=limit) {
            let _ = child.kill();
        }
        let status = child.wait()?;
        let data = result.context("GitHub read timed out")??;
        ensure!(data.len() <= limit, "GitHub object exceeds package bounds");
        ensure!(
            status.success(),
            "GitHub read failed. Verify the repository, pinned revision and local gh access"
        );
        Ok(data)
    }
}
pub fn repository(source: &str) -> Result<String> {
    let path = source
        .strip_prefix("github:")
        .or_else(|| source.strip_prefix("https://github.com/"))
        .context("use github:owner/repository or https://github.com/owner/repository")?;
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, repo) = path.split_once('/').context("expected owner/repository")?;
    ensure!(
        (1..=39).contains(&owner.len())
            && owner
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && (1..=100).contains(&repo.len())
            && !repo.starts_with('.')
            && repo
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b)),
        "unsupported GitHub repository name"
    );
    Ok(format!("{owner}/{repo}"))
}
pub fn commit(s: &str) -> Result<&str> {
    ensure!(
        s.len() == 40
            && s.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
        "pin a full lowercase 40-hex commit"
    );
    Ok(s)
}
pub struct Remote<'a> {
    pub repo: &'a str,
    pub commit: &'a str,
    pub prefix: &'a str,
    pub transport: &'a dyn Transport,
}
impl Remote<'_> {
    pub fn file(&self, path: &str, max: usize) -> Result<Vec<u8>> {
        let path = bundle::relative(path)?;
        let root = if self.prefix.is_empty() {
            String::new()
        } else {
            format!("{}/", bundle::relative(self.prefix)?)
        };
        let endpoint = format!(
            "repos/{}/contents/{root}{path}?ref={}",
            self.repo, self.commit
        );
        self.transport
            .get(&endpoint, "application/vnd.github.raw+json", max)
    }
    pub fn release(&self, item: &Release) -> Result<Vec<u8>> {
        item.check_coordinates()?;
        let endpoint = format!("repos/{}/releases/tags/{}", self.repo, item.tag);
        let info: Value = serde_json::from_slice(&self.transport.get(
            &endpoint,
            "application/vnd.github+json",
            MAX_INDEX,
        )?)?;
        ensure!(
            info["tag_name"] == item.tag && info["draft"] == false,
            "missing published release"
        );
        let mut assets = info["assets"]
            .as_array()
            .context("release assets unavailable")?
            .iter()
            .filter(|v| v["name"] == item.asset());
        let asset = assets
            .next()
            .context("missing per-plugin release archive")?;
        ensure!(
            assets.next().is_none() && asset["size"] == item.bytes,
            "ambiguous release archive or size mismatch"
        );
        let id = asset["id"].as_u64().context("invalid release asset ID")?;
        let bytes = self.transport.get(
            &format!("repos/{}/releases/assets/{id}", self.repo),
            "application/octet-stream",
            MAX_ARCHIVE.min(item.bytes),
        )?;
        ensure!(
            bytes.len() == item.bytes && bundle::sha(&bytes) == item.sha256,
            "release integrity mismatch"
        );
        Ok(bytes)
    }
}
