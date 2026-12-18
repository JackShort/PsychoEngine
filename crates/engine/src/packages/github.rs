//! Explicit, read-only GitHub transport. Uses the developer's existing gh
//! session when available (supporting private repos), falling back to bounded
//! public HTTPS for public repositories when gh is unavailable or unauthenticated.
//! No token or arbitrary URL is ever accepted as a package argument.
use super::*;
use bundle::{MAX_ARCHIVE, MAX_INDEX, Release};
use std::{
    io::Read,
    process::{Command, Stdio},
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc::sync_channel,
    },
    time::Duration,
};

pub trait Transport {
    fn get(&self, path: &str, accept: &str, limit: usize) -> Result<Vec<u8>>;
    fn get_public(&self, _url: &str, _limit: usize) -> Option<Result<Vec<u8>>> {
        None
    }
    fn prefer_public(&self) {}
}

pub(crate) fn read_bounded(mut reader: impl Read, limit: usize) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    reader.by_ref().take(limit as u64 + 1).read_to_end(&mut body)?;
    ensure!(body.len() <= limit, "GitHub object exceeds package bounds");
    Ok(body)
}

fn offline() -> bool {
    matches!(
        std::env::var("PSYCHOENGINE_OFFLINE").ok().as_deref(),
        Some("1" | "true" | "TRUE" | "yes" | "YES")
    )
}

pub struct Gh {
    use_cli: AtomicBool,
    http: OnceLock<ureq::Agent>,
}
impl Default for Gh {
    fn default() -> Self {
        Self {
            use_cli: AtomicBool::new(true),
            http: OnceLock::new(),
        }
    }
}
impl Gh {
    fn agent(&self) -> &ureq::Agent {
        self.http.get_or_init(|| {
            ureq::Agent::config_builder()
                .https_only(true)
                .max_redirects(5)
                .timeout_connect(Some(Duration::from_secs(20)))
                .timeout_global(Some(Duration::from_secs(45)))
                .build()
                .into()
        })
    }
}
impl Transport for Gh {
    fn get(&self, path: &str, accept: &str, limit: usize) -> Result<Vec<u8>> {
        ensure!(!offline(), "GitHub reads are disabled while PSYCHOENGINE_OFFLINE is set");
        if !self.use_cli.load(Ordering::Relaxed) {
            bail!("gh CLI skipped after falling back to public HTTPS");
        }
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
            let _ = tx.send(read_bounded(pipe, limit));
        });
        let result = rx.recv_timeout(Duration::from_secs(45));
        if !matches!(&result, Ok(Ok(_))) {
            let _ = child.kill();
        }
        let status = child.wait()?;
        let data = result.context("GitHub read timed out")??;
        ensure!(
            status.success(),
            "GitHub read failed. Verify the repository, pinned revision and local gh access"
        );
        Ok(data)
    }
    fn get_public(&self, url: &str, limit: usize) -> Option<Result<Vec<u8>>> {
        if offline() {
            return Some(Err(anyhow::anyhow!(
                "GitHub reads are disabled while PSYCHOENGINE_OFFLINE is set"
            )));
        }
        let fetch = || -> Result<Vec<u8>> {
            ensure!(
                url.starts_with("https://raw.githubusercontent.com/")
                    || url.starts_with("https://github.com/"),
                "refused non-GitHub public URL"
            );
            let mut response = self
                .agent()
                .get(url)
                .header(
                    "User-Agent",
                    &format!("PsychoEngine/{}", env!("CARGO_PKG_VERSION")),
                )
                .call()
                .with_context(|| format!("public HTTPS GET {url} failed"))?;
            read_bounded(response.body_mut().as_reader(), limit)
        };
        Some(fetch())
    }
    fn prefer_public(&self) {
        self.use_cli.store(false, Ordering::Relaxed);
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
        match self
            .transport
            .get(&endpoint, "application/vnd.github.raw+json", max)
        {
            Ok(bytes) => Ok(bytes),
            Err(err) => {
                let url = format!(
                    "https://raw.githubusercontent.com/{}/{}/{root}{path}",
                    self.repo, self.commit
                );
                match self.transport.get_public(&url, max) {
                    Some(Ok(bytes)) => {
                        self.transport.prefer_public();
                        Ok(bytes)
                    }
                    Some(Err(public_err)) => bail!(
                        "GitHub read failed ({err}; public HTTPS: {public_err}). Verify the repository and pinned commit, or install/sign in to gh for private repositories"
                    ),
                    None => Err(err),
                }
            }
        }
    }
    pub fn release(&self, item: &Release) -> Result<Vec<u8>> {
        item.check_coordinates()?;
        let limit = MAX_ARCHIVE.min(item.bytes);
        let endpoint = format!("repos/{}/releases/tags/{}", self.repo, item.tag);
        let bytes = match self
            .transport
            .get(&endpoint, "application/vnd.github+json", MAX_INDEX)
        {
            Ok(raw) => {
                let info: Value = serde_json::from_slice(&raw)?;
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
                self.transport.get(
                    &format!("repos/{}/releases/assets/{id}", self.repo),
                    "application/octet-stream",
                    limit,
                )?
            }
            Err(err) => {
                let url = format!(
                    "https://github.com/{}/releases/download/{}/{}",
                    self.repo,
                    item.tag,
                    item.asset()
                );
                match self.transport.get_public(&url, limit) {
                    Some(Ok(bytes)) => {
                        self.transport.prefer_public();
                        bytes
                    }
                    Some(Err(public_err)) => bail!(
                        "GitHub release download failed ({err}; public HTTPS: {public_err}). Verify the release tag, or install/sign in to gh for private repositories"
                    ),
                    None => return Err(err),
                }
            }
        };
        ensure!(
            bytes.len() == item.bytes && bundle::sha(&bytes) == item.sha256,
            "release integrity mismatch"
        );
        Ok(bytes)
    }
}
