use super::*;
const MAX_JSON: usize = 1024 * 1024;
pub(super) struct Request {
    pub packet: Vec<u8>,
    pub sources: Vec<Value>,
    pub args: Value,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    id: String,
    asset: Option<String>,
    artifact: Option<String>,
    document: Option<String>,
    sha256: Option<String>,
}
pub(super) fn packet(db: &Db, p: &Project, t: &Tool, method: &str, a: &Value) -> Result<Request> {
    let args = a.get("args").cloned().unwrap_or(json!({}));
    ensure!(args.is_object(), "tool arguments must be an object");
    let mut files = vec![];
    let mut names = Set::new();
    let mut blobs = Vec::new();
    let mut sources = vec![];
    let refs: Vec<Source> = serde_json::from_value(a.get("files").cloned().unwrap_or(json!([])))?;
    ensure!(refs.len() <= 8, "at most eight inputs");
    for f in &refs {
        ensure!(names.insert(id(&f.id)?), "duplicate input {}", f.id);
        let (mime, data, reference) = match (&f.asset, &f.artifact, &f.document) {
            (Some(key), None, None) => {
                let source = p.assets.get(key).context("missing source asset")?;
                ensure!(source.bytes <= vm::MAX_PACKET, "asset too large");
                let ty = match source.format.as_str() {
                    "wav" => WAV,
                    "png" => PNG,
                    _ => DATA,
                };
                (
                    ty.to_owned(),
                    crate::assets::bytes(&db.root, source)?,
                    json!({"asset":key,"digest":source.digest,
                    "author":source.author,"license":source.license,"distribute":source.distribute}),
                )
            }
            (None, Some(key), None) => {
                let artifact = evidence::descriptor(db, key)?;
                ensure!(
                    artifact["bytes"].as_u64().unwrap_or(u64::MAX) <= vm::MAX_PACKET as u64,
                    "artifact too large"
                );
                (
                    artifact.text("kind")?.to_owned(),
                    evidence::bytes(db, &artifact)?,
                    json!({"artifact":key,"digest":artifact["digest"],"revision":artifact["revision"]}),
                )
            }
            (None, None, Some(key)) => {
                let doc = p.documents.get(key).context("missing editable document")?;
                (
                    JSON.to_string(),
                    serde_json::to_vec(&doc["value"])?,
                    json!({"document":key,"digest":doc["digest"]}),
                )
            }
            _ => bail!("each input requires exactly one asset, artifact or document"),
        };
        ensure!(
            t.inputs.contains(&mime),
            "undeclared input MIME {mime} for {}",
            f.id
        );
        let hash = sha(&data);
        ensure!(
            f.sha256.as_ref().is_none_or(|h| h == &hash),
            "input digest mismatch for {}",
            f.id
        );
        let desc = json!({"id":f.id,"mime":mime,"bytes":data.len(),"sha256":hash});
        ensure!(
            data.len() + blobs.len() <= vm::MAX_PACKET,
            "combined inputs exceed 32 MiB"
        );
        sources.push(json!({"file":desc,"origin":reference}));
        files.push(desc);
        blobs.extend_from_slice(&data);
    }
    let meta = serde_json::to_vec(&json!({"version":1,"method":method,"args":args,"files":files}))?;
    let n = 4 + meta.len() + blobs.len();
    ensure!(
        meta.len() <= MAX_JSON && n <= vm::MAX_PACKET,
        "expected metadata under 1 MiB, total under 32 MiB"
    );
    let mut packet = Vec::with_capacity(n);
    packet.extend_from_slice(&(meta.len() as u32).to_le_bytes());
    packet.extend_from_slice(&meta);
    packet.extend_from_slice(&blobs);
    Ok(Request {
        args,
        packet,
        sources,
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Response {
    version: u32,
    report: Option<Value>,
    error: Option<String>,
    #[serde(default)]
    files: Vec<Output>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Output {
    id: String,
    mime: String,
    bytes: usize,
}
type Products<'a> = Map<String, (&'a str, &'a [u8])>;
pub(super) fn decode<'a>(packet: &'a [u8], t: &'a Tool) -> Result<(Value, Products<'a>)> {
    let size = u32::from_le_bytes(packet.get(..4).context("short reply")?.try_into()?) as usize;
    ensure!(
        size <= MAX_JSON && size + 4 <= packet.len(),
        "invalid authoring header length"
    );
    let header: Response = serde_json::from_slice(&packet[4..4 + size])?;
    ensure!(
        header.version == 1 && header.files.len() <= 8,
        "expected authoring ABI 1 and at most eight products"
    );
    if let Some(reason) = header.error {
        bail!(
            "package reported: {}",
            reason.chars().take(4096).collect::<String>()
        )
    }
    let report = header.report.context("missing tool report")?;
    ensure!(report.is_object(), "package report must be an object");
    let mut raw = &packet[4 + size..];
    let mut files = Map::new();
    for f in header.files {
        let mime = t
            .outputs
            .iter()
            .find(|m| m.as_str() == f.mime)
            .context("undeclared output MIME")?
            .as_str();
        ensure!(
            f.bytes > 0 && raw.len() >= f.bytes,
            "invalid output length for {}",
            f.id
        );
        let (data, rest) = raw.split_at(f.bytes);
        match mime {
            JSON => {
                let _: Value = serde_json::from_slice(data)?;
            }
            PNG => {
                crate::image::Image::decode(data)?;
            }
            WAV => {
                crate::audio::budget::pcm(data)?;
            }
            DATA => {}
            _ => bail!("unsupported output {mime}"),
        }
        ensure!(
            files.insert(id(&f.id)?.to_owned(), (mime, data)).is_none(),
            "duplicate product {}",
            f.id
        );
        raw = rest;
    }
    ensure!(
        raw.is_empty(),
        "trailing bytes after last authoring product"
    );
    Ok((report, files))
}
