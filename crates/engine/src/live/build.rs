//! One verified manifest snapshot for development resource changes.
use super::*;
pub struct Snapshot {
    pub path: PathBuf,
    pub seal: String,
    pub revision: String,
    pub project: world::Project,
    pub manifest: Value,
}
impl Snapshot {
    pub fn read(db: &Db, build: &str, verify: bool) -> Result<Self> {
        let (path, bytes) = jobs::manifest(db, build)?;
        let seal = pack::sha(&bytes);
        if verify {
            let verified = pack::verify(&path)?;
            ensure!(
                verified["manifestSha256"] == seal,
                "build seal changed during preflight"
            );
        }
        let manifest: Value = serde_json::from_slice(&bytes)?;
        ensure!(manifest["build"] == build, "wrong build ID");
        let revision: String = db.sql.query_row(
            "select revision from builds where id=? order by created desc limit 1",
            [build],
            |row| row.get(0),
        )?;
        let project = store::read(&db.sql, &revision)?;
        ensure!(
            manifest["project"] == project.game.id,
            "build project mismatch"
        );
        Ok(Self {
            path,
            seal,
            revision,
            project,
            manifest,
        })
    }
}
