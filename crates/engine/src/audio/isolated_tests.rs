//! The decoder runs in a child process. These tests start the test binary as
//! that child (see `command`), so they cover the real request and answer.
use super::*;

/// Serves one request when a parent test starts this binary as the audio child.
#[test]
fn child() {
    if std::env::var_os("PE_AUDIO_CHILD").is_some() {
        serve().unwrap();
    }
}

/// Packs Vorbis fields least significant bit first.
#[derive(Default)]
struct Bits {
    bytes: Vec<u8>,
    used: u32,
}
impl Bits {
    fn put(&mut self, value: u32, width: u32) -> &mut Self {
        for i in 0..width {
            if self.used % 8 == 0 {
                self.bytes.push(0);
            }
            *self.bytes.last_mut().unwrap() |= (((value >> i) & 1) as u8) << (self.used % 8);
            self.used += 1;
        }
        self
    }
}

fn crc(data: &[u8]) -> u32 {
    let mut crc = 0u32;
    for &byte in data {
        crc ^= u32::from(byte) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 { (crc << 1) ^ 0x04c1_1db7 } else { crc << 1 };
        }
    }
    crc
}

fn page(out: &mut Vec<u8>, flags: u8, sequence: u32, packets: &[&[u8]]) {
    let mut lacing = vec![];
    for packet in packets {
        lacing.extend(std::iter::repeat_n(255u8, packet.len() / 255));
        lacing.push((packet.len() % 255) as u8);
    }
    let start = out.len();
    out.extend(b"OggS\0");
    out.push(flags);
    out.extend(0u64.to_le_bytes());
    out.extend(7u32.to_le_bytes());
    out.extend(sequence.to_le_bytes());
    out.extend([0; 4]);
    out.push(lacing.len() as u8);
    out.extend(&lacing);
    for packet in packets {
        out.extend(*packet);
    }
    let sum = crc(&out[start..]);
    out[start + 22..start + 26].copy_from_slice(&sum.to_le_bytes());
}

/// An Ogg Vorbis stream whose setup header holds the one codebook `book`
/// writes, followed by one audio packet. Nothing after the codebook is read
/// before the decoder stops.
fn vorbis(book: impl Fn(&mut Bits)) -> Vec<u8> {
    let mut ident = vec![1];
    ident.extend(b"vorbis");
    ident.extend(0u32.to_le_bytes());
    ident.push(1);
    ident.extend(22050u32.to_le_bytes());
    ident.extend([0; 12]);
    ident.extend([0xb8, 1]);
    let mut comment = vec![3];
    comment.extend(b"vorbis");
    comment.extend([0; 8]);
    comment.push(1);
    let mut bits = Bits::default();
    bits.put(0, 8);
    book(&mut bits);
    let mut setup = vec![5];
    setup.extend(b"vorbis");
    setup.extend(&bits.bytes);
    let mut out = vec![];
    page(&mut out, 2, 0, &[&ident]);
    page(&mut out, 0, 1, &[&comment, &setup]);
    page(&mut out, 4, 2, &[&[0]]);
    out
}

/// A codebook with entries and codeword lengths, no lookup table.
fn lengths(bits: &mut Bits, dimensions: u32, lens: &[u32]) {
    bits.put(0x564342, 24).put(dimensions, 16).put(lens.len() as u32, 24).put(0, 1).put(0, 1);
    for &len in lens {
        bits.put(len - 1, 5);
    }
}

fn message<T>(result: Result<T>) -> String {
    result.err().map(|e| format!("{e:#}")).unwrap_or_default()
}

/// symphonia 0.5.5 panics on both: the Ogg demuxer asserts on a lookup table
/// of zero dimensions, and the Vorbis codec indexes before its codeword table
/// when lengths 1, 1 and 32 overfill the tree. Each ends the child only.
#[test]
fn a_recording_that_panics_the_decoder_fails_the_import_only() {
    let demuxer = vorbis(|bits| {
        lengths(bits, 0, &[1, 1]);
        bits.put(1, 4).put(0, 32).put(0, 32).put(0, 4).put(0, 1);
    });
    let codec = vorbis(|bits| {
        lengths(bits, 1, &[1, 1, 32]);
        bits.put(0, 4);
    });
    let folder = std::env::temp_dir().join(format!("engine-isolated-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    for (name, bytes) in [("demuxer.ogg", demuxer), ("codec.ogg", codec)] {
        let stopped = |told: String| assert!(told.starts_with(STOPPED) && told.contains("panicked at"), "{name}: {told}");
        stopped(message(crate::media::audio(bytes.clone(), name, &json!({}))));
        let path = folder.join(name);
        std::fs::write(&path, &bytes).unwrap();
        stopped(message(stream::import(&path, "ogg", &json!({}))));
    }
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn decoder_errors_and_frames_cross_the_process_boundary() {
    let plain = message(crate::media::audio(b"not a recording".to_vec(), "clip.mp3", &json!({})));
    assert!(!plain.is_empty() && !plain.starts_with(STOPPED), "{plain}");
    let request = frame(None, &json!({"kind":"memory"}), b"abc").unwrap();
    let (header, payload) = unframe(&request, None).unwrap();
    assert_eq!((header, payload), (json!({"kind":"memory"}), &b"abc"[..]));
    for cut in 0..request.len() {
        assert!(unframe(&request[..cut], None).is_err(), "{cut}");
    }
    let mut status = 9;
    let answer = [b"noise before ".as_slice(), &frame(Some(1), &json!("bad"), &[]).unwrap(), b" noise after"].concat();
    let start = answer.windows(MAGIC.len()).position(|w| w == MAGIC).unwrap();
    assert_eq!(unframe(&answer[start..], Some(&mut status)).unwrap().0, json!("bad"));
    assert_eq!(status, 1);
}
