//! No identity provider is needed for local play. These identities are labels
//! assigned by one trusted host, not proof of a person's identity.
use super::*;
use std::collections::BTreeMap as Map;

pub struct LocalServices;
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct State {
    identities: Map<String, String>,
    lobbies: Map<String, Lobby>,
    releases: Map<String, Value>,
    scores: Map<String, Map<String, i64>>,
    saves: Map<String, Map<String, Save>>,
    conflicts: Map<String, Conflict>,
}
#[derive(Serialize, Deserialize)]
struct Lobby {
    host: String,
    build: String,
    players: Vec<Option<String>>,
    closed: bool,
}
#[derive(Serialize, Deserialize, Clone)]
struct Save {
    version: u32,
    device: String,
    data: Value,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Conflict {
    profile: String,
    slot: String,
    base: u32,
    observed: u32,
    device: String,
    incoming: Value,
    resolved_by: Option<String>,
}
impl State {
    fn identity(&self, profile: &str) -> Result<&str> {
        self.identities
            .get(profile)
            .map(|x| x.as_str())
            .context("register this local profile first")
    }
    fn lobby(&mut self, lobby: &str) -> Result<&mut Lobby> {
        self.lobbies
            .get_mut(lobby)
            .filter(|l| !l.closed)
            .context("unknown or closed lobby")
    }
    fn current(&self, profile: &str, slot: &str) -> Option<&Save> {
        self.saves.get(profile)?.get(slot)
    }
    fn apply(
        &mut self,
        id: &str,
        change: &Change,
        package: Option<&Value>,
    ) -> Result<ServiceResult> {
        use Change::*;
        let result = match change {
            Identity { profile, display } => {
                self.identities.insert(profile.clone(), display.clone());
                json!({"profile":profile,"registered":true})
            }
            Lobby {
                lobby,
                host,
                seats,
                build,
            } => {
                self.identity(host)?;
                ensure!(!self.lobbies.contains_key(lobby), "choose a new lobby ID");
                let mut players = vec![None; *seats as usize];
                players[0] = Some(host.clone());
                self.lobbies.insert(
                    lobby.clone(),
                    self::Lobby {
                        host: host.clone(),
                        build: build.clone(),
                        players,
                        closed: false,
                    },
                );
                json!({"lobby":lobby,"seat":0})
            }
            Join {
                lobby,
                profile,
                seat,
            } => {
                self.identity(profile)?;
                let l = self.lobby(lobby)?;
                ensure!(
                    !l.players.iter().flatten().any(|p| p == profile),
                    "profile already seated"
                );
                let cell = l
                    .players
                    .get_mut(*seat as usize)
                    .context("seat outside lobby")?;
                ensure!(cell.is_none(), "seat already taken");
                *cell = Some(profile.clone());
                json!({"lobby":lobby,"seat":seat})
            }
            Leave { lobby, profile } => {
                let l = self.lobby(lobby)?;
                ensure!(*profile != l.host, "close a lobby before removing its host");
                let index = l
                    .players
                    .iter()
                    .position(|p| p.as_ref() == Some(profile))
                    .context("profile is not seated")?;
                l.players[index] = None;
                json!({"lobby":lobby,"released":index})
            }
            Close { lobby, host } => {
                let l = self.lobby(lobby)?;
                ensure!(
                    *host == l.host,
                    "only the registered host can close this lobby"
                );
                l.closed = true;
                json!({"lobby":lobby,"closed":true})
            }
            Publish { channel, base, .. } => {
                let current = self
                    .releases
                    .get(channel)
                    .map(|v| v.int("version", 0))
                    .transpose()?
                    .unwrap_or(0);
                ensure!(
                    *base == current,
                    "channel advanced, inspect its current version"
                );
                let mut published = package
                    .context("publish requires a checked export")?
                    .clone();
                published["version"] = json!(current + 1);
                self.releases.insert(channel.clone(), published.clone());
                published
            }
            Score {
                profile,
                board,
                points,
            } => {
                self.identity(profile)?;
                let best = self
                    .scores
                    .entry(board.clone())
                    .or_default()
                    .entry(profile.clone())
                    .or_insert(*points);
                *best = (*best).max(*points);
                json!({"profile":profile,"board":board,"best":best})
            }
            Save {
                profile,
                slot,
                device,
                base,
                data,
            } => {
                self.identity(profile)?;
                let current = self.current(profile, slot);
                let version = current.map(|v| v.version).unwrap_or(0);
                ensure!(
                    *base <= version,
                    "base version is newer than the stored save"
                );
                if current.is_some_and(|s| s.data == *data) {
                    json!({"version":version,"changed":false})
                } else if *base != version {
                    self.conflicts.insert(
                        id.into(),
                        self::Conflict {
                            profile: profile.clone(),
                            slot: slot.clone(),
                            base: *base,
                            observed: version,
                            device: device.clone(),
                            incoming: data.clone(),
                            resolved_by: None,
                        },
                    );
                    return Ok(ServiceResult::Conflict(
                        json!({"conflict":id,"base":base,"version":version}),
                    ));
                } else {
                    self.saves.entry(profile.clone()).or_default().insert(
                        slot.clone(),
                        self::Save {
                            version: version + 1,
                            device: device.clone(),
                            data: data.clone(),
                        },
                    );
                    json!({"version":version+1,"changed":true})
                }
            }
            Resolve {
                conflict,
                version,
                keep,
            } => {
                let c = self
                    .conflicts
                    .get_mut(conflict)
                    .context("unknown save conflict")?;
                ensure!(c.resolved_by.is_none(), "conflict already resolved");
                let head = self
                    .saves
                    .get_mut(&c.profile)
                    .and_then(|s| s.get_mut(&c.slot))
                    .context("missing current save")?;
                ensure!(
                    head.version == *version,
                    "save advanced, review the conflict again"
                );
                if matches!(keep, Choice::Incoming) {
                    head.device = c.device.clone();
                    head.data = c.incoming.clone();
                    head.version += 1;
                }
                c.resolved_by = Some(id.into());
                json!({"version":head.version,"keep":keep,"conflict":conflict})
            }
        };
        Ok(ServiceResult::Committed(result))
    }
}
impl ServiceAdapter for LocalServices {
    fn name(&self) -> &'static str {
        "local-v1"
    }
    fn apply(
        &self,
        operation: &str,
        change: &Change,
        package: Option<&Value>,
        state: &mut Value,
    ) -> Result<ServiceResult> {
        let mut db: State = serde_json::from_value(state.take())?;
        let result = db.apply(operation, change, package)?;
        *state = serde_json::to_value(db)?;
        Ok(result)
    }
    fn read(&self, query: &Query, state: &Value) -> Result<Value> {
        use Query::*;
        let db: State = serde_json::from_value(state.clone())?;
        Ok(match query {
            Summary => json!({"localOnly":true,"automaticUpload":false,"recordingSharing":false,
                "profiles":db.identities.len(),"lobbies":db.lobbies.values().filter(|l|!l.closed).count(),
                "channels":db.releases.len(),"boards":db.scores.len(),"saves":db.saves.values().map(|s|s.len()).sum::<usize>(),
                "conflicts":db.conflicts.iter().filter(|(_,v)|v.resolved_by.is_none()).map(|(k,_)|k).collect::<Vec<_>>()}),
            Identity { profile } => json!({"profile":profile,"display":db.identity(profile)?}),
            Lobby { lobby } => json!(db.lobbies.get(lobby).context("unknown lobby")?),
            Lobbies => {
                json!({"rooms":db.lobbies.iter().filter(|(_,l)|!l.closed).map(|(id,l)|json!({
                "lobby":id,"build":l.build,"host":l.host,"seats":l.players.len(),
                "available":l.players.iter().enumerate().filter(|(_,p)|p.is_none()).map(|(i,_)|i).collect::<Vec<_>>()
            })).collect::<Vec<_>>()})
            }
            Channel { channel } => db.releases.get(channel).context("unknown channel")?.clone(),
            Leaders { board, limit } => {
                let limit = limit.unwrap_or(10);
                ensure!((1..=100).contains(&limit), "request 1 to 100 scores");
                let mut rows = db
                    .scores
                    .get(board)
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>();
                rows.sort_by(|(ka, a), (kb, b)| b.cmp(a).then_with(|| ka.cmp(kb)));
                json!({"board":board,"total":rows.len(),"leaders":rows.into_iter().take(limit as usize).enumerate().map(|(i,(profile,points))|{
                    json!({"rank":i+1,"profile":profile,"display":db.identities.get(profile),"points":points})
                }).collect::<Vec<_>>()})
            }
            Save { profile, slot } => {
                db.identity(profile)?;
                match db.current(profile, slot) {
                    Some(save) => json!(save),
                    None => json!({"version":0,"data":null}),
                }
            }
            Conflict { conflict } => {
                let entry = db.conflicts.get(conflict).context("unknown conflict")?;
                json!({"proposal":entry,"current":db.current(&entry.profile,&entry.slot)})
            }
            Pending | Operation { .. } => bail!("queue queries belong to the host"),
        })
    }
}
