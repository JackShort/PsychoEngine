//! Canonicalize single-part OpenEXR attribute order. The encoder stores
//! additional attributes in a randomized map. Equal pixels and metadata can
//! otherwise yield different file hashes on a sparse repeat of one frame.
//! Every field keeps its complete encoded bytes. The header length, offset
//! table, chunk order and compressed ZIP/PIZ payload stay untouched.

pub(super) fn canonical(bytes: &mut [u8]) -> Result<(), &'static str> {
    const MAGIC: [u8; 4] = [0x76, 0x2f, 0x31, 0x01];
    if bytes.len() < 9 || bytes[..4] != MAGIC || bytes[4] != 2 || bytes[5] & 8 != 0 {
        return Err("expected a single-part OpenEXR 2 file");
    }
    let header = bytes.get(8..).ok_or("missing EXR header")?;
    let mut entries = Vec::new();
    let mut end = 0;
    while header.get(end).is_some_and(|v| *v != 0) {
        if end > 1024 * 1024 || entries.len() >= 1024 {
            return Err("oversized EXR header");
        }
        let start = end;
        let name = field(header, &mut end)?;
        field(header, &mut end)?;
        let size = header
            .get(end..end + 4)
            .ok_or("truncated EXR attribute size")?;
        let length = u32::from_le_bytes(size.try_into().unwrap()) as usize;
        end = (end + 4)
            .checked_add(length)
            .filter(|n| *n <= header.len() && *n <= 1024 * 1024)
            .ok_or("invalid EXR attribute extent")?;
        entries.push((name, &header[start..end]));
    }
    if entries.is_empty() || header.get(end) != Some(&0) {
        return Err("unterminated EXR header");
    }
    entries.sort_unstable_by(|a, b| a.0.cmp(b.0));
    if entries.windows(2).any(|v| v[0].0 == v[1].0) {
        return Err("duplicate EXR attribute");
    }
    let mut ordered = Vec::with_capacity(end);
    for (_, raw) in entries {
        ordered.extend_from_slice(raw);
    }
    bytes[8..8 + end].copy_from_slice(&ordered);
    Ok(())
}

fn field<'a>(header: &'a [u8], i: &mut usize) -> Result<&'a [u8], &'static str> {
    let next = header.get(*i..).ok_or("missing EXR attribute field")?;
    let n = next
        .iter()
        .take(256)
        .position(|v| *v == 0)
        .filter(|v| *v > 0)
        .ok_or("invalid EXR attribute field")?;
    *i += n + 1;
    Ok(&next[..n])
}

#[cfg(test)]
mod tests {
    use super::*;
    fn file(attributes: &[&[u8]]) -> Vec<u8> {
        let mut bytes = vec![0x76, 0x2f, 0x31, 0x01, 2, 0, 0, 0];
        for a in attributes {
            bytes.extend_from_slice(a);
            bytes.extend_from_slice(b"\0int\0\x04\0\0\0\0\x19\0\x80");
        }
        bytes.extend_from_slice(b"\0unaltered chunks");
        bytes
    }
    #[test]
    fn canonicalization_is_stable_and_opaque_to_attribute_values() {
        let mut a = file(&[b"filmFrame", b"channels", b"displayExposure"]);
        let b = file(&[b"channels", b"displayExposure", b"filmFrame"]);
        canonical(&mut a).unwrap();
        assert_eq!(a, b);
        canonical(&mut a).unwrap();
        assert_eq!(a, b);
    }
    #[test]
    fn malformed_fields_fail_before_mutation() {
        let mut bad = file(&[b"filmFrame", b"filmFrame"]);
        let original = bad.clone();
        assert!(canonical(&mut bad).is_err());
        assert_eq!(original, bad);
        for n in 0..bad.len() - 17 {
            assert!(canonical(&mut bad[..n]).is_err());
        }
    }
}
