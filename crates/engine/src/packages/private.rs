//! Private actor state. Project pins travel with a checkout, local caches never do.
use super::*;
use bundle::{Bundle, MAX_ARCHIVE, Release, checksum, read, sha};
use rusqlite::{Connection, OptionalExtension, params};
use std::time::Duration;

pub struct Vault {
    pub sql: Connection,
    folder: PathBuf,
}
impl Vault {
    pub fn open(service: &Service) -> Result<Self> {
        store::private_dir(&service.state)?;
        let id = service.cache_namespace()?;
        let folder = project::local(&service.state, &format!("packages/{id}"))?;
        store::private_dir(&folder)?;
        store::private_dir(&project::local(&folder, "content")?)?;
        let sql = Connection::open(project::local(&folder, "state.sqlite")?)?;
        sql.busy_timeout(Duration::from_secs(15))?;
        sql.execute_batch("
        PRAGMA synchronous=FULL;
        CREATE TABLE IF NOT EXISTS receipts(
          actor TEXT NOT NULL, operation TEXT NOT NULL, request_key TEXT NOT NULL, input TEXT NOT NULL,
          result TEXT NOT NULL, created INTEGER NOT NULL, PRIMARY KEY(actor,operation,request_key));
        CREATE TABLE IF NOT EXISTS registries(
          name TEXT PRIMARY KEY, source TEXT NOT NULL, digest TEXT NOT NULL, catalog TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS releases(
          registry TEXT NOT NULL,id TEXT NOT NULL, version TEXT NOT NULL, sha256 TEXT NOT NULL,
          PRIMARY KEY(registry,id,version));
        CREATE TABLE IF NOT EXISTS history(
          sequence INTEGER PRIMARY KEY, digest TEXT NOT NULL, pins TEXT NOT NULL, operation TEXT NOT NULL, created INTEGER NOT NULL);
        ")?;
        Ok(Self { sql, folder })
    }
    fn location(&self, digest: &str) -> Result<PathBuf> {
        project::local(&self.folder, &format!("content/{}.zip", checksum(digest)?))
    }
    pub fn save(&self, b: &Bundle) -> Result<()> {
        let path = self.location(&b.release.sha256)?;
        if !path.exists() {
            project::atomic(&path, &b.archive)?
        }
        let bytes = read(&path, MAX_ARCHIVE)?;
        ensure!(
            sha(&bytes) == b.release.sha256,
            "cached release failed integrity check"
        );
        Ok(())
    }
    pub fn load(&self, digest: &str) -> Result<Bundle> {
        let bytes = read(&self.location(digest)?, MAX_ARCHIVE)
            .context("missing immutable release. Re-add a registry with the pinned archive")?;
        ensure!(
            sha(&bytes) == digest,
            "cached release failed integrity check"
        );
        Bundle::open(bytes)
    }
    pub fn read_registry(&self, id: &str) -> Result<Option<(Value, String, catalog::Index)>> {
        let found: Option<(String, String, String)> = self
            .sql
            .query_row(
                "SELECT source,digest,catalog FROM registries WHERE name=?",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        found
            .map(|(source, digest, data)| {
                ensure!(
                    sha(data.as_bytes()) == digest,
                    "registry snapshot has changed"
                );
                let index = catalog::Index::parse(data.as_bytes())?;
                Ok((serde_json::from_str(&source)?, digest, index))
            })
            .transpose()
    }
    pub fn names(&self) -> Result<Vec<String>> {
        let mut stmt = self
            .sql
            .prepare("SELECT name FROM registries ORDER BY name")?;
        Ok(stmt
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }
    pub fn list(&self) -> Result<Value> {
        let mut rows = Vec::new();
        for id in self.names()? {
            if let Some((source, digest, index)) = self.read_registry(&id)? {
                rows.push(json!({"id":id,"source":source,"digest":digest,"releases":index.packages.len()}));
            }
        }
        Ok(json!({"registries":rows,"count":rows.len()}))
    }

    pub fn registry(
        &self,
        id: &str,
        source: &Value,
        index: &catalog::Index,
        a: &Value,
    ) -> Result<Value> {
        let data = index.bytes()?;
        let digest = sha(&data);
        let previous = self.read_registry(id)?;
        if let Some((old_source, old, _)) = &previous {
            if old != &digest || source != old_source {
                ensure!(
                    a.opt("expected") == Some(old.as_str()),
                    "registry changed. Pass its current digest as expected to replace"
                );
            }
        } else {
            ensure!(a.opt("expected").is_none(), "registry does not yet exist");
            ensure!(self.names()?.len() < 32, "registry count limit reached");
        }
        for release in &index.packages {
            self.pin_release(id, release)?;
        }
        self.sql.execute(
            "INSERT OR REPLACE INTO registries VALUES(?,?,?,?)",
            params![id, source.to_string(), digest, std::str::from_utf8(&data)?],
        )?;
        Ok(
            json!({"id":id,"source":source,"digest":digest,"previous":previous.map(|(_,d,_)|d),"releases":index.packages.len()}),
        )
    }
    pub fn pin_release(&self, registry: &str, r: &Release) -> Result<()> {
        self.sql.execute(
            "INSERT OR IGNORE INTO releases VALUES(?,?,?,?)",
            params![registry, r.id, r.version, r.sha256],
        )?;
        let original: String = self.sql.query_row(
            "SELECT sha256 FROM releases WHERE registry=? AND id=? AND version=?",
            params![registry, r.id, r.version],
            |row| row.get(0),
        )?;
        ensure!(
            r.sha256 == original,
            "immutable release {}@{} changed in {registry}. Increment version",
            r.id,
            r.version
        );
        Ok(())
    }
    pub fn remove_registry(&self, id: &str, expected: &str) -> Result<Value> {
        ensure!(
            self.sql.execute(
                "DELETE FROM registries WHERE name=? AND digest=?",
                params![id, expected]
            )? == 1,
            "unknown registry or digest changed"
        );
        Ok(json!({"id":id,"removed":true,"digest":expected}))
    }
    pub fn lock(&self, which: Option<&str>) -> Result<Lock> {
        let found: Option<(String, String)> = if let Some(id) = which {
            self.sql
                .query_row(
                    "SELECT digest,pins FROM history WHERE digest=? ORDER BY sequence DESC LIMIT 1",
                    [checksum(id)?],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?
        } else {
            self.sql
                .query_row(
                    "SELECT digest,pins FROM history ORDER BY sequence DESC LIMIT 1",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?
        };
        if let Some((digest, data)) = found {
            ensure!(
                sha(data.as_bytes()) == digest,
                "global lock integrity mismatch"
            );
            return Ok(serde_json::from_str(&data)?);
        }
        ensure!(
            which.is_none_or(|id| id == sha(b"{}")),
            "unknown global lock"
        );
        Ok(Lock::new())
    }
    pub fn history(&self) -> Result<Vec<Value>> {
        let mut stmt = self.sql.prepare(
            "SELECT digest,operation,created FROM history ORDER BY sequence DESC LIMIT 32",
        )?;
        let mapped=stmt.query_map([],|row|Ok(json!({"digest":row.get::<_,String>(0)?,"operation":row.get::<_,String>(1)?,"created":row.get::<_,i64>(2)?})))?;
        Ok(mapped.collect::<rusqlite::Result<Vec<_>>>()?)
    }
    pub fn record(&self, lock: &Lock, op: &str) -> Result<()> {
        let pins = serde_json::to_string(lock)?;
        self.sql.execute(
            "INSERT INTO history(digest,pins,operation,created) VALUES(?,?,?,?)",
            params![sha(pins.as_bytes()), pins, op, store::now()],
        )?;
        Ok(())
    }
}
