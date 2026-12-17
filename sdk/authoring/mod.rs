//! Portable package authoring ABI v1. Include this module in a Wasm cdylib.
//! The host enters an empty VM for each request. No allocations survive it.
use serde_json::{Value, json};
use std::collections::BTreeMap;
pub type Files<'a> = BTreeMap<String, &'a [u8]>;
pub struct Product {
    pub id: String,
    pub mime: String,
    pub data: Vec<u8>,
}
impl Product {
    pub fn new(id: &str, mime: &str, data: Vec<u8>) -> Self {
        Self {
            id: id.into(),
            mime: mime.into(),
            data,
        }
    }
}
pub type Reply = Result<(Value, Vec<Product>), String>;
pub type Handler = fn(&str, &Value, &Files) -> Reply;
pub fn interpret(packet: &[u8], tool: Handler) -> Reply {
    let size: u32 =
        u32::from_le_bytes(packet.get(..4).ok_or("missing header")?.try_into().unwrap());
    let end = 4usize.checked_add(size as usize).ok_or("bad header size")?;
    let meta: Value = serde_json::from_slice(packet.get(4..end).ok_or("truncated header")?)
        .map_err(|e| e.to_string())?;
    if meta["version"] != 1 {
        return Err("expected ABI 1".into());
    }
    let mut bytes = &packet[end..];
    let mut files = Files::new();
    for input in meta["files"].as_array().ok_or("files")? {
        let len =
            usize::try_from(input["bytes"].as_u64().ok_or("bytes")?).map_err(|_| "file size")?;
        let id = input["id"].as_str().ok_or("id")?;
        files.insert(id.to_owned(), bytes.get(..len).ok_or("truncated input")?);
        bytes = &bytes[len..];
    }
    if !bytes.is_empty() {
        return Err("trailing package bytes".into());
    }
    tool(
        meta["method"].as_str().ok_or("method")?,
        &meta["args"],
        &files,
    )
}
pub fn reply(v: Reply) -> Vec<u8> {
    let (head, files) = match v {
        Ok((report, products)) => {
            let meta = products
                .iter()
                .map(|p| json!({"id":p.id,"mime":p.mime,"bytes":p.data.len()}))
                .collect::<Vec<_>>();
            (json!({"version":1,"files":meta,"report":report}), products)
        }
        Err(error) => (json!({"version":1,"error":error}), vec![]),
    };
    let data = serde_json::to_vec(&head).unwrap();
    let mut out = (data.len() as u32).to_le_bytes().to_vec();
    out.extend(data);
    for p in files {
        out.extend(p.data)
    }
    out
}
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn alloc(size: u32) -> u32 {
    let bytes = vec![0u8; size as usize];
    Box::into_raw(bytes.into_boxed_slice()) as *mut u8 as u32
}

/// # Safety
/// Use this only with an input block returned by this instance's alloc.
#[cfg(target_arch = "wasm32")]
pub unsafe fn run(ptr: u32, size: u32, handler: Handler) -> u64 {
    let bytes = unsafe { std::slice::from_raw_parts(ptr as *const u8, size as usize) };
    let out = reply(interpret(bytes, handler));
    let len = out.len() as u64;
    let data = Box::into_raw(out.into_boxed_slice()) as *mut u8 as u32;
    (len << 32) | u64::from(data)
}
