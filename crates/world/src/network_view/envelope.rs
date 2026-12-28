//! A WebSocket media push can exceed the size of the game state. The bridge
//! can validate its prefix and pass through bytes without copying the payload.
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
};

pub const HEADER_BYTES: usize = 8;

pub fn media_header(prefix: &[u8], size: usize) -> Option<(u32, u16, usize)> {
    let [a, b, c, d, e, f, g, h, ..] = *prefix else {
        return None;
    };
    let id = u32::from_be_bytes([a, b, c, d]);
    let status = u16::from_be_bytes([e, f]);
    let offset = HEADER_BYTES + u16::from_be_bytes([g, h]) as usize;
    (offset <= size).then_some((id, status, offset))
}

/// WebTransport's certificate pin is the whole SHA-256 digest. Mirrors
/// forgiving base64 padding and ASCII whitespace accepted by browsers.
pub fn certificate(text: &str) -> Option<[u8; 32]> {
    let clean = text
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect::<String>();
    if !matches!(clean.len(), 43 | 44) {
        return None;
    }
    STANDARD
        .decode(&clean)
        .or_else(|_| STANDARD_NO_PAD.decode(clean))
        .ok()?
        .try_into()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn media_boundaries_and_pin_sizes() {
        let prefix = [0, 0, 0, 9, 0, 200, 0, 3];
        assert_eq!(media_header(&prefix, 11), Some((9, 200, 11)));
        assert_eq!(media_header(&prefix, 10), None);
        assert_eq!(media_header(&prefix[..7], usize::MAX), None);
        let pin = [7u8; 32];
        assert_eq!(certificate(&STANDARD.encode(pin)), Some(pin));
        assert_eq!(certificate(&STANDARD_NO_PAD.encode(pin)), Some(pin));
        assert!(certificate(&STANDARD.encode([0u8; 31])).is_none());
    }
}
