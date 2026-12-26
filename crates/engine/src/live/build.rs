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
    pub fn read(db: &Db, build: &str) -> Result<Self> {
        Self::sealed(db, build, |_| Ok(None))
    }
    /// The build that is to take the place of `old`. If a running game has checked the files of
    /// `old`, only those that differ are read. The page checks whatever it loads by itself.
    pub fn next(db: &Db, build: &str, old: &Self) -> Result<Self> {
        let known = old.manifest.text("build").and_then(|from| is_checked(db, from))?;
        Self::sealed(db, build, |path| {
            Ok(Some(if known { pack::verify_beside(path, &old.manifest)? } else { pack::verify(path)? }))
        })
    }
    fn sealed(db: &Db, build: &str, check: impl Fn(&std::path::Path) -> Result<Option<Value>>) -> Result<Self> {
        let (path, bytes) = jobs::manifest(db, build)?;
        let seal = pack::sha(&bytes);
        if let Some(verified) = check(&path)? {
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
/// Note that this game was opened or changed with a build whose files are all in order.
pub(super) fn checked(db: &Db, game: &str, build: &str) -> Result<()> {
    db.sql.execute("insert or ignore into development_checks values(?,?)", [game, build])?;
    Ok(())
}
fn is_checked(db: &Db, build: &str) -> Result<bool> {
    // A project may never have had a live game.
    db.sql.execute_batch(JOURNAL)?;
    Ok(db.sql.query_row(
        "select exists(select 1 from development_checks c join development_games g on g.id=c.game
         where c.build=? and g.state in ('starting','running'))",
        [build],
        |row| row.get(0),
    )?)
}
