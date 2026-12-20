//! P-PARSE-1..4: shrinking property-based fuzzers for 3D model importers (USD, OBJ, GLB),
//! RFC 6455 WebSocket framing, daemon JSON framing, KTX2 decoding, and package path hygiene.
#![deny(clippy::all)]

use engine::{
    ktx,
    model::pipeline::convert_for_test,
    network::test_hooks::feed_ws_chunks,
    packages::test_hooks::validate_relative_path,
    transport::protocol::{REQUEST_LIMIT, frame},
};
use proptest::prelude::*;
use serde_json::{Map, Value, json};
use std::io::Cursor;

const MINIMAL_USDA: &[u8] = br#"#usda 1.0
(
    metersPerUnit = 1
    upAxis = "Y"
)
def Mesh "Tri" {
    int[] faceVertexCounts = [3]
    int[] faceVertexIndices = [0, 1, 2]
    point3f[] points = [(0, 0, 0), (1, 0, 0), (0, 1, 0)]
    uniform token subdivisionScheme = "none"
}
"#;

const MINIMAL_OBJ: &[u8] = b"o Tri\nv 0 0 0\nv 1 0 0\nv 0 1 0\nvn 0 0 1\nf 1//1 2//1 3//1\n";

fn minimal_glb() -> Vec<u8> {
    let json_chunk = br#"{"asset":{"version":"2.0"},"scenes":[{"nodes":[0]}],"nodes":[{"mesh":0}],"meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],"buffers":[{"byteLength":36}],"bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":36}],"accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]}]}"#;
    let mut json_padded = json_chunk.to_vec();
    while !json_padded.len().is_multiple_of(4) {
        json_padded.push(b' ');
    }
    let mut bin = Vec::with_capacity(36);
    for v in [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0] {
        bin.extend_from_slice(&v.to_le_bytes());
    }
    let total = 12 + 8 + json_padded.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(json_padded.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x4E4F_534Au32.to_le_bytes());
    out.extend_from_slice(&json_padded);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(&0x004E_4942u32.to_le_bytes());
    out.extend_from_slice(&bin);
    out
}

#[derive(Clone, Debug)]
enum ByteEdit {
    FlipBit { pos: usize, bit: u8 },
    Replace { pos: usize, val: u8 },
    Truncate { len: usize },
    Insert { pos: usize, bytes: Vec<u8> },
    Splice { from: usize, to: usize, len: usize },
}

fn byte_edit_strategy() -> impl Strategy<Value = ByteEdit> {
    prop_oneof![
        3 => (0usize..512, 0u8..8).prop_map(|(pos, bit)| ByteEdit::FlipBit { pos, bit }),
        3 => (0usize..512, any::<u8>()).prop_map(|(pos, val)| ByteEdit::Replace { pos, val }),
        2 => (0usize..512).prop_map(|len| ByteEdit::Truncate { len }),
        2 => (0usize..512, proptest::collection::vec(any::<u8>(), 1..16))
            .prop_map(|(pos, bytes)| ByteEdit::Insert { pos, bytes }),
        1 => (0usize..512, 0usize..512, 1usize..32)
            .prop_map(|(from, to, len)| ByteEdit::Splice { from, to, len }),
    ]
}

fn apply_edits(mut buf: Vec<u8>, edits: &[ByteEdit]) -> Vec<u8> {
    for edit in edits {
        match edit {
            ByteEdit::FlipBit { pos, bit } if !buf.is_empty() => {
                let idx = *pos % buf.len();
                buf[idx] ^= 1u8 << (*bit % 8);
            }
            ByteEdit::Replace { pos, val } if !buf.is_empty() => {
                let idx = *pos % buf.len();
                buf[idx] = *val;
            }
            ByteEdit::Truncate { len } => {
                let cut = (*len).min(buf.len());
                buf.truncate(cut);
            }
            ByteEdit::Insert { pos, bytes } => {
                let idx = if buf.is_empty() {
                    0
                } else {
                    *pos % (buf.len() + 1)
                };
                buf.splice(idx..idx, bytes.iter().copied());
            }
            ByteEdit::Splice { from, to, len } if !buf.is_empty() => {
                let a = *from % buf.len();
                let b = *to % buf.len();
                let count = (*len).min(buf.len() - a.max(b));
                let piece = buf[a..a + count].to_vec();
                buf[b..b + count].copy_from_slice(&piece);
            }
            _ => {}
        }
    }
    buf
}

fn json_leaf() -> BoxedStrategy<Value> {
    prop_oneof![
        any::<bool>().prop_map(Value::Bool),
        (-1_000_000i64..=1_000_000).prop_map(|n| json!(n)),
        "\\PC{0,24}".prop_map(Value::String),
        Just(Value::Null),
    ]
    .boxed()
}

fn json_value_strategy() -> BoxedStrategy<Value> {
    json_leaf()
        .prop_recursive(3, 24, 4, |inner| {
            prop_oneof![
                proptest::collection::vec(inner.clone(), 0..4).prop_map(Value::Array),
                proptest::collection::vec(("[a-zA-Z0-9_]{0,10}", inner), 0..4).prop_map(|pairs| {
                    let mut m = Map::new();
                    for (k, v) in pairs {
                        m.insert(k, v);
                    }
                    Value::Object(m)
                }),
            ]
        })
        .boxed()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// P-PARSE-1: shrinking byte mutations on USDA, OBJ, and GLB never panic or crash reader threads.
    #[test]
    fn p_parse_1_model_importers_never_panic_on_mutated_seeds(
        kind in 0u8..3,
        edits in proptest::collection::vec(byte_edit_strategy(), 1..6),
    ) {
        let (name, seed): (&str, Vec<u8>) = match kind {
            0 => ("fuzz.usda", MINIMAL_USDA.to_vec()),
            1 => ("fuzz.obj", MINIMAL_OBJ.to_vec()),
            _ => ("fuzz.glb", minimal_glb()),
        };
        let mutated = apply_edits(seed, &edits);
        if let Err(err) = convert_for_test(name, &mutated, &json!({"allNodes": true})) {
            let msg = format!("{err:#}");
            prop_assert!(
                !msg.contains("stopped unexpectedly"),
                "P-PARSE-1: reader thread panicked on {name}: {msg}"
            );
        }
    }

    /// P-PARSE-2: RFC 6455 incremental FrameParser never panics across arbitrary byte streams and chunk splits.
    #[test]
    fn p_parse_2_ws_frame_parser_resists_arbitrary_chunked_bytes(
        bytes in proptest::collection::vec(any::<u8>(), 0..256),
        splits in proptest::collection::vec(1usize..32, 1..16),
        require_masked in any::<bool>(),
        max_payload in prop_oneof![Just(0usize), Just(16usize), Just(1024usize)],
    ) {
        let mut chunks: Vec<&[u8]> = Vec::new();
        let mut offset = 0usize;
        for step in splits {
            if offset >= bytes.len() {
                break;
            }
            let end = (offset + step).min(bytes.len());
            chunks.push(&bytes[offset..end]);
            offset = end;
        }
        if offset < bytes.len() {
            chunks.push(&bytes[offset..]);
        }
        let _ = feed_ws_chunks(&chunks, max_payload, require_masked);
    }

    /// P-PARSE-3: daemon JSON framing round-trips valid JSON values and KTX2 decoder never panics.
    #[test]
    fn p_parse_3_protocol_frame_roundtrip_and_ktx_no_panic(
        val in json_value_strategy(),
        noise in proptest::collection::vec(any::<u8>(), 0..256),
    ) {
        let mut encoded = serde_json::to_vec(&val).unwrap();
        encoded.push(b'\n');
        let mut cursor = Cursor::new(encoded);
        let decoded = frame(&mut cursor).expect("P-PARSE-3: valid JSON line rejected");
        prop_assert_eq!(decoded, Some(val));
        prop_assert_eq!(frame(&mut cursor).unwrap(), None);

        // Random bytes into protocol::frame and ktx::rgba must never panic.
        let mut noise_cur = Cursor::new(noise.as_slice());
        let _ = frame(&mut noise_cur);
        let _ = ktx::rgba(&noise);
    }

    /// P-PARSE-4: package relative path hygiene fails closed on every unsafe path class.
    #[test]
    fn p_parse_4_package_path_hygiene_fails_closed(raw in "\\PC{0,64}") {
        let result = validate_relative_path(&raw);
        let unsafe_class = raw.is_empty()
            || raw.starts_with('/')
            || raw.contains('\\')
            || raw.contains('\0')
            || raw.contains("..")
            || raw.contains("//")
            || raw.split('/').any(|seg| seg.starts_with('.') || seg.ends_with('.'));
        if unsafe_class {
            prop_assert!(
                result.is_err(),
                "P-PARSE-4: accepted unsafe path {raw:?}"
            );
        }
    }
}

#[test]
fn p_parse_3_oversized_protocol_frame_is_rejected() {
    let mut big = vec![b'a'; (REQUEST_LIMIT as usize) + 8];
    big.push(b'\n');
    let mut cursor = Cursor::new(big);
    assert!(
        frame(&mut cursor).is_err(),
        "P-PARSE-3: oversized request line was not rejected"
    );
}
