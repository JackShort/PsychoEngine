//! What the library says when the card refuses something, through its C interface
//! and on every interface that this computer has a card for. Unlike
//! every_shader.rs, this opens the card.
use pe_wgpu::*;
use std::ptr::null;

/// Vulkan, Metal and Direct3D 12, as bits of `pe_wgpu_context_create`.
const INTERFACES: [(u32, &str); 3] = [(1, "Vulkan"), (2, "Metal"), (4, "Direct3D 12")];
/// Places in the report of a stream.
const SHADERS: usize = 3;
const ERRORS: usize = 14;
/// The format of an image in the numbers of a stream.
const RGBA8: u32 = 4;

struct Card(u64);
impl Drop for Card {
    fn drop(&mut self) {
        pe_wgpu_context_destroy(self.0);
    }
}
impl Card {
    fn last_error(&self, room: usize) -> String {
        let mut text = vec![0; room];
        // SAFETY: the pointer and the length are of one vector.
        let n = unsafe { pe_wgpu_context_last_error(self.0, text.as_mut_ptr(), text.len()) };
        text.truncate(n as usize);
        String::from_utf8(text).expect("a whole number of letters")
    }
    /// The report of a stream that is not broken.
    fn run(&self, stream: &Stream) -> [u32; 16] {
        let mut report = [0; 16];
        let (words, payload) = (&stream.words, &stream.payload);
        // SAFETY: the pointers and lengths are of these vectors, and a report is 16 words.
        let done = unsafe { pe_wgpu_execute_stream(self.0, words.as_ptr(), words.len(), payload.as_ptr(), payload.len(), report.as_mut_ptr().cast()) };
        assert_eq!(done, 0);
        report
    }
}

/// Commands as packages/pe-gpu-abi writes them.
#[derive(Default)]
struct Stream {
    words: Vec<u32>,
    payload: Vec<u8>,
}
impl Stream {
    fn put(&mut self, command: u32, operands: &[u32]) {
        self.words.push((operands.len() as u32 + 1) << 16 | command);
        self.words.extend(operands);
    }
    fn bytes(&mut self, bytes: &[u8]) -> [u32; 2] {
        let at = self.payload.len() as u32;
        self.payload.extend(bytes);
        [at, bytes.len() as u32]
    }
    fn shader(&mut self, id: u32, name: &str, code: &str) {
        let ([a, b], [c, d]) = (self.bytes(code.as_bytes()), self.bytes(name.as_bytes()));
        self.put(5, &[id, a, b, c, d]);
    }
}

fn on_every_card(test: impl Fn(&Card)) {
    for (backend, name) in INTERFACES {
        // SAFETY: there is no path and no window.
        match unsafe { pe_wgpu_context_create(backend, 0, 0, null(), 0, 0, 0, 0, 0, 0, 0) } {
            0 => println!("{name}: skipped, no card"),
            id => {
                println!("{name}");
                test(&Card(id));
            }
        }
    }
}

#[test]
fn a_refused_shader_names_its_line_and_the_reason() {
    on_every_card(|card| {
        // One that is no program, and one that wgpu's checks refuse.
        let cases = [
            ("fn f(){}\nfn g(){nonsense}", ["Shader 'light' parsing error: expected assignment", "wgsl:2:16"]),
            ("fn f(){}\n@group(0) @binding(0) var<uniform> a:array<f32,4>;", ["Shader validation error: Global variable [0] 'a' is invalid", "light:2:"]),
        ];
        for (code, wanted) in cases {
            let mut stream = Stream::default();
            stream.shader(1, "light", code);
            let report = card.run(&stream);
            let said = card.last_error(4000);
            println!("{said}");
            assert_eq!((report[SHADERS], report[ERRORS]), (0, 1));
            assert!(wanted.iter().all(|part| said.contains(part)), "{said}");

            // SAFETY: the pointers and lengths are of these texts.
            let done = unsafe { pe_wgpu_compile_wgsl(card.0, "light".as_ptr(), 5, code.as_ptr(), code.len()) };
            assert_eq!((done, card.last_error(4000)), (-2, said.clone()));

            // However little room there is, no letter is cut in two.
            for room in 1..said.len() {
                assert!(said.starts_with(&card.last_error(room)));
            }
            // SAFETY: without room nothing is written.
            assert_eq!(unsafe { pe_wgpu_context_last_error(card.0, std::ptr::null_mut(), 0) }, said.len() as u64);
        }
        let mut stream = Stream::default();
        stream.shader(1, "light", "@fragment fn g()->@location(0) vec4f{return vec4f(1.);}");
        let report = card.run(&stream);
        assert_eq!((report[SHADERS], report[ERRORS]), (1, 0));
    });
}

#[test]
fn a_refused_upload_counts_as_an_error() {
    on_every_card(|card| {
        let mut stream = Stream::default();
        // 16 bytes, and an image of 4 by 4 pixels, both to copy to.
        stream.put(1, &[1, 16, 8, 0, 0]);
        stream.put(2, &[2, 4, 4, 1, 1, 1, RGBA8, 2]);
        assert_eq!(card.run(&stream)[ERRORS], 0);

        // Buffer writes, texture writes and errors of one upload of `len` bytes.
        let upload = |command: u32, to: &[u32], len: usize| {
            let mut stream = Stream::default();
            let bytes = stream.bytes(&vec![7; len]);
            stream.put(command, &[to, &bytes].concat());
            let report = card.run(&stream);
            ([report[6], report[7], report[ERRORS]], card.last_error(4000).replace('\n', " "))
        };
        for (what, (answer, said), why) in [
            ("into the buffer", upload(14, &[1, 4], 12), ""),
            ("behind its end", upload(14, &[1, 8], 12), "buffer of size 16"),
            ("no whole word", upload(14, &[1, 0], 3), "Copy size 3"),
            ("into a buffer that is none", upload(14, &[9, 0], 4), "number 9"),
            ("into the image", upload(15, &[2, 0, 0, 0, 4, 4, 16], 64), ""),
            ("beside the image", upload(15, &[2, 0, 1, 0, 4, 4, 16], 64), "texture of X size 4"),
            ("too few bytes", upload(15, &[2, 0, 0, 0, 4, 4, 16], 60), "buffer of size 60"),
            ("into a buffer as an image", upload(15, &[1, 0, 0, 0, 4, 4, 16], 64), "number 1"),
            ("into its only layer", upload(62, &[2, 0, 0, 0, 0, 4, 4, 1, 16, 4, 0], 64), ""),
            ("into a layer that is none", upload(62, &[2, 0, 0, 0, 1, 4, 4, 1, 16, 4, 0], 64), "texture of Z size 1"),
        ] {
            println!("{what}: {answer:?} {said}");
            let good = match what {
                "into the buffer" => [1, 0, 0],
                "into the image" | "into its only layer" => [0, 1, 0],
                _ => [0, 0, 1],
            };
            assert_eq!(answer, good, "{what}");
            // A good upload leaves the last error as it was.
            assert!(said.contains(why), "{what}: {said}");
        }
    });
}
