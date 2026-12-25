//! What a Windows export needs beyond copying the player: a file icon and
//! version details inside the program, and file names Windows can hold.
//!
//! Resources go in a section of their own at the end of the file, laid out as
//! the PE format specification describes. No code or data of the player moves.
use super::{u16_at, u32_at};
use anyhow::{Context, Result, ensure};
use image::RgbaImage;
use std::collections::BTreeMap;

const ICON: Id = Id::Number(3);
const ICON_GROUP: Id = Id::Number(14);
const VERSION_INFO: Id = Id::Number(16);
const MANIFEST: Id = Id::Number(24);
const ENGLISH: u32 = 0x409;
const RESOURCES: usize = 2;
const CERTIFICATES: usize = 4;
/// The subsystem of a program that opens no console.
pub const WINDOWED: u16 = 2;

/// Device names Windows reserves in every folder, with any extension.
pub fn reserved(name: &str) -> bool {
    let base = name.split('.').next().unwrap_or(name).trim_end().to_ascii_lowercase();
    matches!(base.as_str(), "con" | "prn" | "aux" | "nul")
        || ["com", "lpt"].iter().any(|device| base.strip_prefix(device).is_some_and(|n| matches!(n, "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")))
}
/// Refuse a set of relative paths that Windows would rename, merge or reject.
pub fn check_names<'a>(names: impl Iterator<Item = &'a str>) -> Result<()> {
    let mut seen = BTreeMap::new();
    for name in names {
        let bad = |why: &str| format!("Windows cannot hold the game file {name:?}: {why}. Rename the asset or level it comes from");
        for part in name.split('/') {
            ensure!(!reserved(part), bad("part of its path is a device name"));
            ensure!(!part.ends_with(['.', ' ']), bad("part of its path ends in a dot or space"));
            ensure!(!part.chars().any(|c| c < ' ' || r#"<>:"|?*\"#.contains(c)), bad("its path has a character that is not allowed"));
        }
        // The full path has 260 characters. Leave some for the player's folder.
        ensure!(name.encode_utf16().count() <= 180, bad("its path is longer than 180 characters"));
        if let Some(other) = seen.insert(name.to_lowercase(), name) {
            anyhow::bail!("Windows does not tell the game files {other:?} and {name:?} apart. Rename one");
        }
    }
    Ok(())
}

/// What Explorer and Task Manager show for a game.
pub struct Brand<'a> {
    pub name: &'a str,
    pub executable: &'a str,
    pub version: &'a str,
    pub company: Option<&'a str>,
    pub copyright: Option<&'a str>,
    pub icon: &'a RgbaImage,
}
/// The player with a game's icon and name in it. The same input gives the same bytes.
pub fn branded(player: &[u8], brand: &Brand) -> Result<Vec<u8>> {
    let header = Header::read(player)?;
    let mut tree = header.resources(player)?;
    let (group, images) = icon(brand.icon)?;
    for kind in [ICON, ICON_GROUP, VERSION_INFO] {
        tree.remove(&kind);
    }
    let leaf = |data| BTreeMap::from([(ENGLISH, data)]);
    tree.insert(ICON, images.into_iter().enumerate().map(|(i, data)| (Id::Number(i as u32 + 1), leaf(data))).collect());
    tree.insert(ICON_GROUP, BTreeMap::from([(Id::Number(1), leaf(group))]));
    tree.insert(VERSION_INFO, BTreeMap::from([(Id::Number(1), leaf(version(brand)))]));
    // Microsoft's linker already put it in. A player that a Mac built has none.
    let manifest = || BTreeMap::from([(Id::Number(1), leaf(include_bytes!("../../../desktop/player.manifest").to_vec()))]);
    tree.entry(MANIFEST).or_insert_with(manifest);
    header.append(player, &tree)
}
/// Whether a program carries a signature. Not whether Windows trusts it.
pub fn signed(program: &[u8]) -> bool {
    Header::read(program).is_ok_and(|h| h.directory(program, CERTIFICATES) != (0, 0))
}
pub fn subsystem(program: &[u8]) -> Option<u16> {
    u16_at(program, u32_at(program, 60)? as usize + 24 + 68)
}

/// Resource names sort before numbers, as the loader's search expects.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Id {
    Name(Vec<u16>),
    Number(u32),
}
/// Type, then name, then language.
type Tree = BTreeMap<Id, BTreeMap<Id, BTreeMap<u32, Vec<u8>>>>;

struct Header {
    /// Offset of the optional header, which holds the sizes and directories.
    optional: usize,
    /// Offset of the section table and the number of sections.
    table: usize,
    sections: usize,
    section_align: u32,
    file_align: u32,
}
impl Header {
    fn read(data: &[u8]) -> Result<Self> {
        (|| {
            let pe = u32_at(data, 60)? as usize;
            let optional = pe.checked_add(24)?;
            let header = Self {
                optional,
                table: optional + u16_at(data, pe + 20)? as usize,
                sections: u16_at(data, pe + 6)? as usize,
                section_align: u32_at(data, optional + 32)?,
                file_align: u32_at(data, optional + 36)?,
            };
            let directories = u32_at(data, optional + 108)?;
            let whole = data.len() >= header.table + 40 * header.sections && header.sections > 0;
            (u16_at(data, optional)? == 0x20b && directories == 16 && whole && header.section_align.is_power_of_two() && header.file_align.is_power_of_two()).then_some(header)
        })()
        .context("the Windows player has a damaged header")
    }
    fn directory(&self, data: &[u8], index: usize) -> (u32, u32) {
        let at = self.optional + 112 + 8 * index;
        (u32_at(data, at).unwrap_or(0), u32_at(data, at + 4).unwrap_or(0))
    }
    /// The bytes loaded at an address.
    fn mapped<'a>(&self, data: &'a [u8], address: u32) -> Option<&'a [u8]> {
        (0..self.sections).find_map(|i| {
            let at = self.table + 40 * i;
            let (start, size, from) = (u32_at(data, at + 12)?, u32_at(data, at + 16)?, u32_at(data, at + 20)?);
            let inside = address.checked_sub(start).filter(|o| *o < size)?;
            data.get(from as usize + inside as usize..from as usize + size as usize)
        })
    }
    /// Resources a linker already put in the program, such as a manifest.
    fn resources(&self, data: &[u8]) -> Result<Tree> {
        let (address, size) = self.directory(data, RESOURCES);
        if address == 0 || size == 0 {
            return Ok(Tree::new());
        }
        let base = self.mapped(data, address).context("the Windows player's resources are damaged")?;
        fn entries(base: &[u8], at: usize) -> Option<Vec<(Id, u32)>> {
            let count = u16_at(base, at + 12)? as usize + u16_at(base, at + 14)? as usize;
            (0..count)
                .map(|i| {
                    let (id, to) = (u32_at(base, at + 16 + 8 * i)?, u32_at(base, at + 20 + 8 * i)?);
                    let id = if id >> 31 == 1 {
                        let from = (id & 0x7fff_ffff) as usize;
                        Id::Name((0..u16_at(base, from)? as usize).map(|k| u16_at(base, from + 2 + 2 * k)).collect::<Option<_>>()?)
                    } else {
                        Id::Number(id)
                    };
                    Some((id, to))
                })
                .collect()
        }
        let folder = |to: u32| (to >> 31 == 1).then_some((to & 0x7fff_ffff) as usize);
        (|| {
            let mut tree = Tree::new();
            for (kind, to) in entries(base, 0)? {
                for (name, to) in entries(base, folder(to)?)? {
                    for (language, to) in entries(base, folder(to)?)? {
                        let Id::Number(language) = language else { return None };
                        let (from, size) = (u32_at(base, to as usize)?, u32_at(base, to as usize + 4)? as usize);
                        let bytes = self.mapped(data, from)?.get(..size)?.to_vec();
                        tree.entry(kind.clone()).or_default().entry(name.clone()).or_default().insert(language, bytes);
                    }
                }
            }
            Some(tree)
        })()
        .context("the Windows player's resources are damaged")
    }
    /// The program with these resources in one more section.
    fn append(&self, data: &[u8], tree: &Tree) -> Result<Vec<u8>> {
        ensure!(self.directory(data, CERTIFICATES) == (0, 0), "the Windows player is signed, and adding the game's icon would break the signature. Use an unsigned player and sign the exported program");
        let row = self.table + 40 * self.sections;
        let mut first = u32_at(data, self.optional + 60).context("damaged header")? as usize;
        let mut end = 0;
        for i in 0..self.sections {
            let at = self.table + 40 * i;
            let field = |k| u32_at(data, at + k).unwrap_or(0);
            // Windows refuses a gap between sections. The size in memory
            // counts, not the padded size in the file.
            let size = if field(8) == 0 { field(16) } else { field(8) };
            end = end.max(field(12).saturating_add(size));
            if field(20) != 0 {
                first = first.min(field(20) as usize);
            }
        }
        ensure!(row + 40 <= first && data[row..row + 40].iter().all(|b| *b == 0), "the Windows player's header has no room for a resource section");
        let address = end.checked_next_multiple_of(self.section_align).context("the Windows player is too large")?;
        let body = encode(tree, address);
        let mut out = data.to_vec();
        pad(&mut out, self.file_align as usize);
        let from = u32::try_from(out.len()).context("the Windows player is too large")?;
        out.extend_from_slice(&body);
        pad(&mut out, self.file_align as usize);
        let stored = out.len() as u32 - from;
        let mut put = |at: usize, value: u32| out[at..at + 4].copy_from_slice(&value.to_le_bytes());
        put(row + 8, body.len() as u32);
        put(row + 12, address);
        put(row + 16, stored);
        put(row + 20, from);
        // Initialized data, readable.
        put(row + 36, 0x4000_0040);
        put(self.optional + 8, u32_at(data, self.optional + 8).unwrap_or(0) + stored);
        put(self.optional + 56, (address + body.len() as u32).next_multiple_of(self.section_align));
        // Only drivers and boot programs need a checksum. Zero says there is none.
        put(self.optional + 64, 0);
        put(self.optional + 112 + 8 * RESOURCES, address);
        put(self.optional + 116 + 8 * RESOURCES, body.len() as u32);
        // The section that this one takes the place of keeps its contents under another name.
        for at in (self.table..row).step_by(40).filter(|at| &data[*at..at + 8] == b".rsrc\0\0\0") {
            out[at..at + 8].copy_from_slice(b".oldrsrc");
        }
        out[row..row + 5].copy_from_slice(b".rsrc");
        let count = self.optional - 18;
        out[count..count + 2].copy_from_slice(&(self.sections as u16 + 1).to_le_bytes());
        Ok(out)
    }
}
fn pad(out: &mut Vec<u8>, to: usize) {
    out.resize(out.len().next_multiple_of(to), 0);
}
/// A resource section: three levels of directories, the entries that locate
/// each item, the names, then the items.
fn encode(tree: &Tree, address: u32) -> Vec<u8> {
    let row = |entries: usize| 16 + 8 * entries;
    let names: Vec<_> = tree.values().flatten().collect();
    let items: Vec<&Vec<u8>> = names.iter().flat_map(|(_, languages)| languages.values()).collect();
    let second = row(tree.len());
    let third = second + tree.values().map(|n| row(n.len())).sum::<usize>();
    let entries = third + names.iter().map(|(_, languages)| row(languages.len())).sum::<usize>();
    let mut strings = entries + 16 * items.len();
    let mut text = vec![];
    let mut out = vec![];
    fn directory(out: &mut Vec<u8>, ids: &[&Id], strings: &mut usize, text: &mut Vec<u8>, mut to: impl FnMut(usize) -> u32) {
        let named = ids.iter().filter(|id| matches!(id, Id::Name(_))).count();
        out.extend_from_slice(&[0; 12]);
        out.extend_from_slice(&(named as u16).to_le_bytes());
        out.extend_from_slice(&((ids.len() - named) as u16).to_le_bytes());
        for (i, id) in ids.iter().enumerate() {
            let id = match id {
                Id::Number(n) => *n,
                Id::Name(name) => {
                    let at = *strings;
                    text.extend_from_slice(&(name.len() as u16).to_le_bytes());
                    text.extend(name.iter().flat_map(|c| c.to_le_bytes()));
                    *strings += 2 + 2 * name.len();
                    at as u32 | 1 << 31
                }
            };
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&to(i).to_le_bytes());
        }
    }
    let branch = |at: &mut usize, size: usize| {
        let here = *at as u32 | 1 << 31;
        *at += size;
        here
    };
    let (mut at, sizes) = (second, tree.values().map(|n| row(n.len())).collect::<Vec<_>>());
    directory(&mut out, &tree.keys().collect::<Vec<_>>(), &mut strings, &mut text, |i| branch(&mut at, sizes[i]));
    let mut at = third;
    for level in tree.values() {
        let sizes: Vec<_> = level.values().map(|l| row(l.len())).collect();
        directory(&mut out, &level.keys().collect::<Vec<_>>(), &mut strings, &mut text, |i| branch(&mut at, sizes[i]));
    }
    let mut at = entries as u32;
    for (_, languages) in &names {
        let ids: Vec<_> = languages.keys().map(|l| Id::Number(*l)).collect();
        directory(&mut out, &ids.iter().collect::<Vec<_>>(), &mut strings, &mut text, |_| {
            at += 16;
            at - 16
        });
    }
    let mut data = strings.next_multiple_of(8);
    for item in &items {
        for value in [address + data as u32, item.len() as u32, 0, 0] {
            out.extend_from_slice(&value.to_le_bytes());
        }
        data = (data + item.len()).next_multiple_of(8);
    }
    out.extend_from_slice(&text);
    for item in items {
        pad(&mut out, 8);
        out.extend_from_slice(item);
    }
    out
}

/// An icon directory and its images, 16 to 256 pixels. The largest is a PNG
/// and the rest are bitmaps, which every reader of icons takes.
fn icon(source: &RgbaImage) -> Result<(Vec<u8>, Vec<Vec<u8>>)> {
    const SIDES: [u32; 9] = [16, 20, 24, 32, 40, 48, 64, 128, 256];
    let mut group = vec![0, 0, 1, 0, SIDES.len() as u8, 0];
    let mut images = vec![];
    for (i, side) in SIDES.into_iter().enumerate() {
        let image = crate::pack::scaled(source, side);
        let data = if side == 256 { crate::pack::png_bytes(&image)? } else { bitmap(&image) };
        // One plane, 32 bits. A side of 0 means 256.
        group.extend_from_slice(&[side as u8, side as u8, 0, 0, 1, 0, 32, 0]);
        group.extend_from_slice(&(data.len() as u32).to_le_bytes());
        group.extend_from_slice(&(i as u16 + 1).to_le_bytes());
        images.push(data);
    }
    Ok((group, images))
}
/// A bitmap as icons hold it: rows from the bottom, colour then a mask.
fn bitmap(image: &RgbaImage) -> Vec<u8> {
    let (w, h) = image.dimensions();
    let mut out = vec![];
    // The height covers the colours and the mask.
    for value in [40, w, h * 2, 1 | 32 << 16, 0, 0, 0, 0, 0, 0] {
        out.extend_from_slice(&value.to_le_bytes());
    }
    for row in image.rows().rev() {
        out.extend(row.flat_map(|p| [p[2], p[1], p[0], p[3]]));
    }
    for row in image.rows().rev() {
        let mut bits = vec![0u8; w.div_ceil(32) as usize * 4];
        for (x, _) in row.enumerate().filter(|(_, p)| p[3] < 128) {
            bits[x / 8] |= 0x80 >> (x % 8);
        }
        out.extend(bits);
    }
    out
}

/// One block of a version resource, whose parts each start on four bytes.
fn block(key: &str, value: &[u8], text: bool, children: &[Vec<u8>]) -> Vec<u8> {
    let length = if text { value.len() / 2 } else { value.len() };
    let mut out = vec![0, 0];
    out.extend_from_slice(&(length as u16).to_le_bytes());
    out.extend_from_slice(&(text as u16).to_le_bytes());
    out.extend(wide(key));
    pad(&mut out, 4);
    out.extend_from_slice(value);
    for child in children {
        pad(&mut out, 4);
        out.extend_from_slice(child);
    }
    let whole = (out.len() as u16).to_le_bytes();
    out[..2].copy_from_slice(&whole);
    out
}
fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16().filter(|c| *c != 0).chain([0]).flat_map(u16::to_le_bytes).collect()
}
fn version(brand: &Brand) -> Vec<u8> {
    let mut parts = brand.version.split(['.', '-']).map_while(|p| p.parse::<u16>().ok()).chain([0; 4]);
    let mut pair = || (parts.next().unwrap_or(0) as u32) << 16 | parts.next().unwrap_or(0) as u32;
    let (high, low) = (pair(), pair());
    let mut fixed = vec![];
    // Signature, structure version, file version, product version, flag mask,
    // flags, Windows NT, application, subtype and an unused date.
    for value in [0xfeef_04bd, 0x1_0000, high, low, high, low, 0x3f, 0, 0x4_0004, 1, 0, 0, 0u32] {
        fixed.extend_from_slice(&value.to_le_bytes());
    }
    let name: String = brand.name.chars().take(200).collect();
    let strings = [
        ("CompanyName", brand.company),
        ("FileDescription", Some(name.as_str())),
        ("FileVersion", Some(brand.version)),
        ("LegalCopyright", brand.copyright),
        ("OriginalFilename", Some(brand.executable)),
        ("ProductName", Some(&name)),
        ("ProductVersion", Some(brand.version)),
    ];
    let strings: Vec<_> = strings
        .into_iter()
        .filter_map(|(key, value)| Some(block(key, &wide(value?), true, &[])))
        .collect();
    // English, in Unicode.
    let table = block("040904B0", &[], true, &strings);
    let translation = block("Translation", &0x04b0_0409u32.to_le_bytes(), false, &[]);
    block("VS_VERSION_INFO", &fixed, false, &[block("StringFileInfo", &[], true, &[table]), block("VarFileInfo", &[], true, &[translation])])
}
