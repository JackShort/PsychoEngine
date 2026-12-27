//! Decode streamed geometry away from the frame worker. Use exactly the same
//! reader and validation as desktop. Only the renderer touches GPU objects.
use super::Renderer;
use crate::{JsResult, err, stream::{PageReader, ReadyPage}};
use std::sync::{OnceLock, mpsc::{Receiver, SyncSender, sync_channel, TryRecvError}};
use wasm_bindgen::prelude::wasm_bindgen;

type Output = Result<ReadyPage, String>;
struct Decode {
    reader: PageReader,
    bytes: Vec<u8>,
    reply: SyncSender<Output>,
}
static QUEUE: OnceLock<SyncSender<Decode>> = OnceLock::new();

#[wasm_bindgen]
pub fn pe_page_run() {
    let (tx, rx) = sync_channel::<Decode>(24);
    if QUEUE.set(tx).is_err() {
        return;
    }
    for job in rx {
        let _ = job.reply.try_send(job.reader.read(&job.bytes));
    }
}

#[wasm_bindgen]
pub struct PendingPage(Receiver<Output>);

#[wasm_bindgen]
impl Renderer {
    /// None falls back to the ordinary, synchronous player path.
    #[wasm_bindgen(js_name = preparePage)]
    pub fn prepare_page(&self, id: u32, bytes: Vec<u8>) -> Option<PendingPage> {
        let queue = QUEUE.get()?;
        let reader = self.steady.world.reader(id).ok()?;
        let (reply, receive) = sync_channel(1);
        queue.try_send(Decode { reader, bytes, reply }).ok()?;
        Some(PendingPage(receive))
    }

    /// Check the current level's page digest before putting the result on the GPU.
    #[wasm_bindgen(js_name = uploadPage)]
    pub fn upload_page(&mut self, job: &PendingPage) -> JsResult<bool> {
        let ready = match job.0.try_recv() {
            Ok(result) => result.map_err(err)?,
            Err(TryRecvError::Empty) => return Ok(false),
            Err(TryRecvError::Disconnected) => return Err(err("Page worker stopped")),
        };
        let id = ready.id();
        self.steady.world.install_ready(&self.queue, ready).map_err(err)?;
        self.page_ready(id);
        Ok(true)
    }
}
