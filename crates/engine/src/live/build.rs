//! One verified manifest snapshot for development resource changes.
use super::*;
pub(crate) struct Snapshot {
    pub(crate) path: PathBuf,
    pub(crate) seal: String,
    pub(crate) revision: String,
    pub(crate) project: world::Project,
    pub(crate) manifest: Value,
}
impl Snapshot {
    pub(crate) fn read(db: &Db, build: &str, verify: bool) -> Result<Self> {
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
