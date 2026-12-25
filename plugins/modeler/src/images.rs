//! PNG files that decals name. A build reads them from the project once and
//! keeps the bytes by content, so an old revision still shows its old picture.
//! Inside a document a picture is called `badge.png@1a2b3c4d5e6f`, so new
//! content counts as a change to the part that shows it.
use super::Record;
use engine::{assets, error::fault, project};
use anyhow::{Result, ensure};
use crate::kernel::doc::Doc;
use serde_json::json;
use std::{collections::BTreeMap, path::Path};

const MAX_IMAGE: u64 = 16 * 1024 * 1024;

pub struct Images<'a> {
    root: &'a Path,
    /// The digest behind each name the recipe itself uses.
    own: BTreeMap<String, String>,
    /// The digest behind each full name.
    stored: BTreeMap<String, String>,
    found: BTreeMap<String, Vec<u8>>,
    /// Pictures whose file is different now.
    stale: Vec<String>,
}
fn names(doc: &Doc) -> impl Iterator<Item = &String> {
    doc.parts.iter().flat_map(|p| &p.decals).filter_map(|d| d.image.as_ref())
}
fn key(name: &str, digest: &str) -> String {
    format!("{name}@{}", &digest[..12])
}
impl<'a> Images<'a> {
    /// With `fresh`, names are looked up in the project again.
    pub fn new(root: &'a Path, record: Option<&Record>, fresh: bool) -> Self {
        let mut stored = BTreeMap::new();
        let mut own = BTreeMap::new();
        if let Some(r) = record {
            stored.extend(r.images.iter().map(|(n, d)| (key(n, d), d.clone())));
            stored.extend(r.kept.values().flat_map(|k| k.images.clone()));
            if !fresh {
                own = r.images.clone();
            }
        }
        Self { root, own, stored, found: BTreeMap::new(), stale: vec![] }
    }
    /// Find the pictures a recipe names and give them their full names.
    pub fn resolve(&mut self, doc: &mut Doc) -> Result<()> {
        for name in doc.parts.iter_mut().flat_map(|p| &mut p.decals).filter_map(|d| d.image.as_mut()) {
            if let Some(digest) = self.own.get(name).cloned() {
                let old = key(name, &digest);
                self.load(&old)?;
                let now = project::local(self.root, name).ok().and_then(|f| std::fs::read(f).ok());
                if now.is_some_and(|b| world::digest(&b) != digest) && !self.stale.contains(name) {
                    self.stale.push(name.clone());
                }
                *name = old;
            } else {
                let bytes = self.read(name)?;
                let digest = world::digest(&bytes);
                let full = key(name, &digest);
                self.own.insert(name.clone(), digest.clone());
                self.stored.insert(full.clone(), digest);
                self.found.insert(full.clone(), bytes);
                *name = full;
            }
        }
        Ok(())
    }
    /// Make the pictures of a restored part ready. They have full names.
    pub fn include(&mut self, piece: &Doc) -> Result<()> {
        names(piece).try_for_each(|n| self.load(n))
    }
    /// Digests of the pictures of `piece`, by full name.
    pub fn digests(&self, piece: &Doc) -> BTreeMap<String, String> {
        names(piece).filter_map(|n| Some((n.clone(), self.stored.get(n)?.clone()))).collect()
    }
    /// Take over what another revision knows about pictures.
    pub fn adopt(&mut self, known: &BTreeMap<String, String>) {
        self.stored.extend(known.clone());
    }
    /// The pictures the recipe itself uses, for the asset record.
    pub fn used(&self, own: &Doc) -> BTreeMap<String, String> {
        self.own.iter().filter(|(n, d)| names(own).any(|x| *x == key(n, d))).map(|(n, d)| (n.clone(), d.clone())).collect()
    }
    /// Write every picture seen beside the assets.
    pub fn persist(&self) -> Result<()> {
        self.found.values().try_for_each(|b| assets::persist(self.root, &world::digest(b), b))
    }
    fn load(&mut self, full: &str) -> Result<()> {
        if self.found.contains_key(full) {
            return Ok(());
        }
        let bytes = self.stored.get(full).map(|d| assets::kept(self.root, d, "png"));
        let Some(Ok(bytes)) = bytes else {
            let name = full.rsplit_once('@').map_or(full, |x| x.0);
            return fault(
                "picture_lost",
                &format!("The stored copy of {name} is missing from this project."),
                json!({"fix":format!("Copy .engine/blobs or assets/data from where the model was built, or pass source or path to use {name} as it is now.")}),
            );
        };
        self.found.insert(full.to_owned(), bytes);
        Ok(())
    }
    fn read(&self, name: &str) -> Result<Vec<u8>> {
        let file = project::local(self.root, name);
        let size = file.as_ref().ok().and_then(|f| std::fs::metadata(f).ok()).filter(std::fs::Metadata::is_file).map(|m| m.len());
        let (Ok(file), Some(size)) = (file, size) else {
            return fault(
                "picture_missing",
                &format!("A decal shows {name}, and the project has no such file."),
                json!({"fix":"Give a path from the project folder, such as \"assets/logo.png\", and put the PNG there first."}),
            );
        };
        if size > MAX_IMAGE {
            return fault(
                "picture_too_large",
                &format!("{name} is {:.1} MiB. A decal's picture may be 16 MiB.", size as f64 / (1024. * 1024.)),
                json!({"fix":"Save it smaller. 1024 pixels across is plenty for most decals."}),
            );
        }
        let bytes = std::fs::read(file)?;
        ensure!(bytes.len() as u64 <= MAX_IMAGE, "{name} changed while it was read");
        Ok(bytes)
    }
    /// The pictures one document shows, by full name.
    pub fn of(&self, doc: &Doc) -> BTreeMap<String, Vec<u8>> {
        names(doc).filter_map(|n| Some((n.clone(), self.found.get(n)?.clone()))).collect()
    }
    pub fn notice(&self) -> Option<String> {
        (!self.stale.is_empty()).then(|| {
            format!("{} changed since this recipe was given. The model keeps the old picture. Pass source or path to use the new one.", self.stale.join(", "))
        })
    }
}
