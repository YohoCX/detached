use std::cell::Cell;

use detached_core::error::{Error, Result};
use futures::channel::mpsc;
use futures::{SinkExt, StreamExt};
use gpui::AsyncApp;
use serde::{Serialize, de::DeserializeOwned};

use super::{Reply, Response};
use crate::remote::Version;

thread_local!(static COMPACT_BYTES: Cell<bool> = const { Cell::new(false) });

pub(in super::super) const BUFFER: usize = 4;
pub const MAX_FRAME: usize = 32 * 1024 * 1024;

/// The two directions of an ordered byte stream, carrying complete frames.
pub struct Pipe {
    pub tx: mpsc::Sender<Vec<u8>>,
    pub rx: mpsc::Receiver<Vec<u8>>,
}

impl Pipe {
    pub fn pair() -> (Self, Self) {
        let (a_tx, a_rx) = mpsc::channel(BUFFER);
        let (b_tx, b_rx) = mpsc::channel(BUFFER);
        (Self { tx: a_tx, rx: b_rx }, Self { tx: b_tx, rx: a_rx })
    }

    pub(crate) async fn send(&mut self, value: &impl Serialize) -> Result<()> {
        send(&mut self.tx, value).await
    }

    pub(crate) async fn recv<T: DeserializeOwned>(&mut self) -> Result<T> {
        decode(&self.rx.next().await.ok_or_else(closed)?)
    }
}

pub(crate) async fn send(tx: &mut mpsc::Sender<Vec<u8>>, value: &impl Serialize) -> Result<()> {
    tx.send(encode(value)?).await.map_err(|_| closed())
}

pub(crate) fn closed() -> Error {
    Error::Link("The link to the other machine broke off")
}

pub(in super::super) fn response(id: u64, response: Response) -> Result<Reply> {
    (response.id == id)
        .then_some(response.reply)
        .ok_or_else(invalid)
}

pub(crate) fn invalid() -> Error {
    Error::Link("Detached does not understand this request")
}

pub(crate) fn encode(value: &impl Serialize) -> Result<Vec<u8>> {
    let mut bytes = vec![0; 4];
    serde_json::to_writer(&mut bytes, value)?;
    let len = bytes.len() - 4;
    if len > MAX_FRAME {
        return Err(Error::Other("call frame is too large".into()));
    }
    bytes[..4].copy_from_slice(&(len as u32).to_be_bytes());
    Ok(bytes)
}

/// Encodes with base64 byte fields only when `peer` reads them.
pub(crate) fn encode_for(value: &impl Serialize, peer: &Version) -> Result<Vec<u8>> {
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) {
            COMPACT_BYTES.set(self.0);
        }
    }
    let _reset = Reset(COMPACT_BYTES.replace(peer.reads_base64()));
    encode(value)
}

pub(crate) mod bytes {
    use std::fmt;

    use detached_core::base64;
    use serde::de::{SeqAccess, Visitor};
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        if super::COMPACT_BYTES.get() {
            serializer.serialize_str(&base64::encode(bytes))
        } else {
            serializer.collect_seq(bytes)
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        struct Bytes;

        impl<'de> Visitor<'de> for Bytes {
            type Value = Vec<u8>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("base64 string or byte sequence")
            }

            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Vec<u8>, E> {
                base64::decode(v).map_err(E::custom)
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<u8>, A::Error> {
                let mut out = Vec::with_capacity(seq.size_hint().unwrap_or(0));
                while let Some(byte) = seq.next_element()? {
                    out.push(byte);
                }
                Ok(out)
            }
        }

        deserializer.deserialize_any(Bytes)
    }
}

pub(in super::super) fn payload(bytes: &[u8]) -> Result<&[u8]> {
    let (len, body) = bytes.split_first_chunk::<4>().ok_or_else(invalid)?;
    if body.len() != u32::from_be_bytes(*len) as usize || body.len() > MAX_FRAME {
        return Err(invalid());
    }
    Ok(body)
}

pub(crate) fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    serde_json::from_slice(payload(bytes)?).map_err(|_| invalid())
}

/// The same, off the UI thread when there is much of it.
pub(crate) async fn decode_apart<T: DeserializeOwned + Send + 'static>(
    bytes: Vec<u8>,
    cx: &AsyncApp,
) -> Result<T> {
    if bytes.len() <= 64 * 1024 {
        return decode(&bytes);
    }
    let read = async move { decode(&bytes) };
    cx.background_executor().spawn(read).await
}
