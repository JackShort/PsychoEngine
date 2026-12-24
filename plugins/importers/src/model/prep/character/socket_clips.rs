//! Optional socket animation. A socket already follows the reference rig,
//! so its donor contributes only pure weight tracks on retained shape nodes.
//! Track ranges are repacked instead of copying unrelated clips and markers.
use super::*;

#[derive(Default)]
pub(super) struct Tracks {
    clips: Vec<Clip>,
    keys: Vec<Key>,
}
pub(super) struct Capacity {
    names: BTreeSet<String>,
    clips: usize,
    keys: usize,
}
impl Capacity {
    pub fn new(body: &Imported, skeleton: &Skeleton) -> Self {
        Self {
            names: skeleton.actions.keys().cloned().collect(),
            clips: body.model.rig.clips.len(),
            keys: body.stream.keys.len(),
        }
    }
    pub fn reserve(&mut self, added: &Tracks) {
        self.names
            .extend(added.clips.iter().map(|c| c.name.clone()));
        self.clips += added.clips.len();
        self.keys += added.keys.len();
    }
    pub fn select(&self, donor: &Imported, part: &Part, groups: &MorphGroups) -> Result<Tracks> {
        let mut out = Tracks::default();
        ensure!(
            part.clips.is_empty() || part.socket.is_some(),
            "part.clips requires a socket"
        );
        ensure!(
            self.clips + part.clips.len() <= MAX_CLIPS,
            "socket clips exceed character clip budget"
        );
        for (source, name) in &part.clips {
            id(name)?;
            ensure!(
                !self.names.contains(name) && !out.clips.iter().any(|c| &c.name == name),
                "socket clip or action {name} already exists"
            );
            let rig = &donor.model.rig;
            let clip = rig
                .clip_index(source)
                .map(|i| &rig.clips[i])
                .with_context(|| format!("missing socket donor clip {source}"))?;
            ensure!(
                !clip.channels.is_empty(),
                "empty socket donor clip {source}"
            );
            let mut channels = vec![];
            for ch in &clip.channels {
                ensure!(
                    matches!(ch.path, Path::Weights(_)) && groups.contains_key(&ch.node),
                    "socket clip {source} must contain only weight tracks on selected pieces"
                );
                let count = ch.count as usize * if ch.curve == Curve::Cubic { 3 } else { 1 };
                ensure!(
                    self.keys + out.keys.len() + count <= NATIVE_MAX_KEYS,
                    "too many socket keys"
                );
                let first = out.keys.len() as u32;
                out.keys
                    .extend_from_slice(&donor.stream.keys[ch.first as usize..][..count]);
                channels.push(Channel {
                    node: ch.node,
                    path: ch.path,
                    curve: ch.curve,
                    first,
                    count: ch.count,
                });
            }
            out.clips.push(Clip {
                name: name.clone(),
                length: clip.length,
                channels,
            });
        }
        Ok(out)
    }
}
impl Tracks {
    pub fn install(
        self,
        source: &mut Source,
        kit: &mut Skeleton,
        mapping: &BTreeMap<usize, usize>,
    ) -> Result<()> {
        let base = source.keys.len() as u32;
        source.keys.extend(self.keys);
        for mut clip in self.clips {
            for channel in &mut clip.channels {
                channel.node = *mapping
                    .get(&channel.node)
                    .context("missing socket target group")?;
                channel.first += base;
            }
            kit.actions.insert(clip.name.clone(), clip.name.clone());
            source.rig.clips.push(clip);
        }
        Ok(())
    }
}
