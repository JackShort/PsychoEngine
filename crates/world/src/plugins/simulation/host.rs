use super::*;
use contract::Op;
use guest::Call;
use memory::Window;
use wire::key;

impl Call<'_> {
    pub(super) fn visit(&mut self, n: usize) -> Result<()> {
        let used = &mut self.effects.cost.iterated;
        if n > 1_048_576 - *used as usize {
            return Err("extension row visit budget exceeded".into());
        }
        *used += n as u32;
        Ok(())
    }
    pub(super) fn dispatch(&mut self, op: Op, args: [u32; 5], data: &mut [u8]) -> Result<i32> {
        let cost = &mut self.effects.cost;
        if cost.host_calls >= self.program.limits.host_calls {
            return Err("extension host call budget exceeded".into());
        }
        cost.host_calls += 1;
        let mut mem = Window {
            data,
            used: cost.transfer_bytes,
        };
        let result = self.host(op, args, &mut mem)?;
        self.effects.cost.transfer_bytes = mem.used;
        Ok(result)
    }
    fn host(&mut self, op: Op, [a, b, c, d, e]: [u32; 5], mem: &mut Window<'_>) -> Result<i32> {
        match op {
            Op::Frame => mem.one(
                a,
                wire::Frame {
                    tick: self.view.tick,
                    dt: 1. / crate::HZ as f32,
                    gravity: self.view.physics.config().effective_gravity(),
                },
            ),
            Op::Seed => Ok(self.view.seed as i32),
            Op::Navigation => self.navigation([a,b,c,d,e], mem),
            Op::Move => self.move_batch([a,b,c,d,e], mem),
            Op::Movement => self.movement([a,b,c,d,e], mem),
            Op::SoundCursor => {
                use crate::audio::Status;
                const _: () = assert!(wire::SOUND_FRACTIONS == crate::audio::FRACTIONS);
                self.visit(self.view.sounds.len())?;
                let Some(row) = self.view.sounds.token(a) else { return Ok(0) };
                let mut flags = 0;
                for (yes, bit) in [
                    (row.playing(), wire::SOUND_PLAYING),
                    (row.status == Status::Paused || row.frozen && !row.ended(), wire::SOUND_PAUSED),
                    (row.ended(), wire::SOUND_ENDED),
                    (row.looping, wire::SOUND_LOOP),
                    (row.status == Status::Stopped, wire::SOUND_STOPPED),
                    (row.frozen, wire::SOUND_FROZEN),
                ] {
                    if yes { flags |= bit }
                }
                mem.one(b, wire::SoundCursor {
                    version:wire::SOUND_VERSION, tick:row.tick, instance:a, cue:key(&row.cue),
                    source_sample:row.source_sample, source_rate:row.source_rate,
                    frames:row.frames, rate:row.rate as f32, flags, generation:row.generation,
                    revision:row.revision, sample_remainder:row.sample_remainder,
                })
            }
            Op::Members => {
                self.visit(self.instance.components.len())?;
                let filter = if a == 0 {
                    None
                } else {
                    Some(self.program.component(a)?.0)
                };
                let ids = self
                    .instance
                    .components
                    .iter()
                    .filter(|(_, data)| filter.is_none_or(|name| data.contains_key(name)))
                    .skip(d as usize)
                    .take(c as usize)
                    .map(|(n, _)| key(n))
                    .collect::<Vec<_>>();
                mem.put(b, &ids)
            }
            Op::GetBatch => self.get_batch([a,b,c,d,e],mem),
            Op::Get | Op::GetRange | Op::Set | Op::SetPrefix => {
                let write = matches!(op, Op::Set | Op::SetPrefix);
                if write {
                    self.mutable()?;
                }
                let entity = self.entity(a)?;
                let (component, layout) = self.program.component(b)?;
                let (name, field) = layout.field(c)?;
                let span = (op == Op::GetRange).then(|| field.range(e)).transpose()?;
                let Some(initial) = self
                    .instance
                    .components
                    .get(entity)
                    .and_then(|data| data.get(component))
                else {
                    if !write {
                        return Ok(0);
                    }
                    return Err(format!("{entity}: missing {component}"));
                };
                let row = (a, b, c);
                if write {
                    let mut fill = self.effects.cost.zero_fill_bytes;
                    let (value, result) = if op == Op::SetPrefix {
                        let count = field.prefix_words(e)?;
                        // Bound expansion even when a guest repeatedly clears a large
                        // array without transferring a single byte of linear memory.
                        fill += ((field.words() - count) * 4) as u32;
                        if fill > 4 * 1024 * 1024 {
                            return Err("set_prefix zero fill exceeds 4 MiB per invocation".into());
                        }
                        let words = if count == 0 { Vec::new() } else { mem.take::<u32>(d, count)? };
                        (field.decode_prefix(&words, self.symbols)?, 1)
                    } else {
                        (field.decode(&mem.words(d, e, field)?, self.symbols)?, e as i32)
                    };
                    let update = (entity.to_owned(), component.to_owned(), name.to_owned(), value);
                    self.effects.writes.insert(row, update);
                    self.effects.cost.zero_fill_bytes = fill;
                    return Ok(result);
                }
                if span.is_none() && e as usize != field.words() {
                    return Err(format!("expected {} words", field.words()));
                }
                if span.as_ref().is_some_and(|v| v.is_empty()) {
                    return Ok(1);
                }
                let value = self.effects.writes.get(&row).map_or_else(|| &initial[name], |v| &v.3);
                let words = &mut self.effects.read_buffer;
                words.clear();
                field.append_words(value, Some(self.symbols), span, words)?;
                let copied = mem.put(d, words)?;
                Ok(if op == Op::GetRange { 1 } else { copied })
            }
            Op::Bone => self.bone([a,b,c,d,e],mem),
            Op::JointRead => self.joint_read([a,b,c,d,e],mem),
            Op::JointWrite => self.joint_write([a,b,c,d,e],mem),
            Op::Pose => {
                let actor = self.entity(a)?;
                let Some(p) = self.view.poses.get(actor) else {
                    return Ok(0);
                };
                mem.one(
                    b,
                    wire::Pose {
                        translation: p.translation,
                        rotation: p.rotation,
                        scale: p.scale,
                    },
                )
            }
            Op::Param => {
                let method = self.method.ok_or("param only available inside methods")?;
                let (name, field) = method.params.field(a)?;
                mem.field(b, c, field, &self.args[name], self.symbols)
            }
            Op::Result => {
                self.output()?;
                let method = self.method.ok_or("result only available inside methods")?;
                let (name, field) = method.results.field(a)?;
                if self.effects.result.get(name).is_some() {
                    return Err(format!("result {name} already assigned"));
                }
                self.effects.result[name] = field.decode(&mem.words(b, c, field)?, self.symbols)?;
                Ok(c as i32)
            }
            Op::Config | Op::PreviousConfig => {
                let bytes = if op == Op::Config {
                    self.program.input.as_slice()
                } else if let Some(previous) = self.previous_input {
                    previous
                } else {
                    return Ok(0);
                };
                if b == 0 {return Ok(bytes.len() as i32)}
                if (b as usize) < bytes.len() {return Err("config destination too small".into())}
                mem.put(a,bytes)
            }
            Op::Publish | Op::Channel => {
                if op == Op::Publish {
                    self.mutable()?;
                }
                let binding = self.program.channels.get(&a).ok_or("undeclared channel")?;
                let (id, max) = (&binding.id, binding.max);
                if op == Op::Publish {
                    if c > max {
                        return Err(format!("channel {id} exceeds {max} bytes"));
                    }
                    let data = mem.take::<u8>(b, c as usize)?;
                    if self
                        .program
                        .providers
                        .atmosphere
                        .as_ref()
                        .is_some_and(|p| p.channel == *id)
                    {
                        crate::climate::field::Field::decode(&data)?;
                    }
                    if let Some(stream) = self.program.lights.as_ref().filter(|s| s.channel == *id) {
                        stream.decode(&data)?;
                    }
                    for (name, window) in &binding.terrain {
                        window.validate(&data).map_err(|e| format!("channel {id} terrain {name}: {e}"))?;
                    }
                    self.effects.channels.insert(
                        id.clone(),
                        Published {
                            tick: self.view.tick,
                            data: Bytes(Arc::new(data)),
                        },
                    );
                    Ok(c as i32)
                } else if let Some(data) = self
                    .effects
                    .channels
                    .get(id)
                    .or_else(|| self.instance.channels.get(id))
                {
                    if c == 0 {
                        return Ok(data.data.0.len() as i32);
                    }
                    if data.data.0.len() > c as usize {
                        return Err(format!("channel {id} destination too small"));
                    }
                    mem.put(b, &data.data.0[..])
                } else {
                    Ok(0)
                }
            }
            _ => self.scene(op, [a, b, c, d, e], mem),
        }
    }
}
