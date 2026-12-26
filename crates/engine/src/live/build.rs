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
        let next = Self::sealed(db, build, |path| {
            Ok(Some(if known { pack::verify_beside(path, &old.manifest)? } else { pack::verify(path)? }))
        })?;
        if let Some(base) = next.manifest.opt("base") {
            // All but its world are files of a finished build.
            if !is_checked(db, base)? {
                pack::verify(&jobs::locate(db, base)?)?;
            }
            let world = &next.manifest["files"]["world.json"];
            let bytes = fs::read(project::local(&next.path, world.text("path")?)?)?;
            ensure!(world["sha256"] == pack::sha(&bytes), "digest mismatch: world.json of a draft");
        }
        Ok(next)
    }
    fn sealed(db: &Db, build: &str, check: impl Fn(&std::path::Path) -> Result<Option<Value>>) -> Result<Self> {
        let draft = super::draft::find(db, build)?;
        let whole = draft.is_none();
        let (path, bytes) = draft.map_or_else(|| jobs::manifest(db, build), Ok)?;
        let seal = pack::sha(&bytes);
        if whole && let Some(verified) = check(&path)? {
            ensure!(
                verified["manifestSha256"] == seal,
                "build seal changed during preflight"
            );
        }
        let manifest: Value = serde_json::from_slice(&bytes)?;
        ensure!(manifest["build"] == build, "wrong build ID");
        let revision = super::draft::revision(db, build)?;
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
