use super::{closed, decode_async, invalid, payload};
use crate::remote::within;
use detached_core::error::Result;
use futures::{SinkExt, StreamExt};
use gpui::AsyncApp;
use serde::{Serialize, de::DeserializeOwned};
use std::io::{self, Write};
use std::time::Duration;

const PAGE: usize = 256 * 1024;
const MAX_MESSAGE: usize = 128 * 1024 * 1024;
const IDLE: Duration = Duration::from_secs(12);

struct MessageWriter<'a>(&'a mut Vec<u8>);

impl Write for MessageWriter<'_> {
    fn write(&mut self, chunk: &[u8]) -> io::Result<usize> {
        if chunk.len() > MAX_MESSAGE + 4 - self.0.len() {
            return Err(io::Error::other("paged message is too large"));
        }
        self.0.write(chunk)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) async fn send(
    pipe: &mut futures::channel::mpsc::Sender<Vec<u8>>,
    value: impl Serialize + Send + 'static,
    cx: &AsyncApp,
) -> Result<()> {
    let encode = cx.background_executor().spawn(async move {
        let mut bytes = vec![0; 4];
        serde_json::to_writer(MessageWriter(&mut bytes), &value)?;
        Ok::<_, serde_json::Error>(bytes)
    });
    let mut bytes = encode.await?;
    let len = bytes.len() - 4;
    if len <= PAGE {
        bytes[..4].copy_from_slice(&(len as u32).to_be_bytes());
        return within(cx, IDLE, async {
            pipe.send(bytes).await.map_err(|_| closed())
        })
        .await;
    }
    for (i, part) in bytes[4..].chunks(PAGE).enumerate() {
        let mut frame = Vec::with_capacity(13 + part.len());
        frame.extend_from_slice(&((9 + part.len()) as u32).to_be_bytes());
        frame.push(u8::from(i != 0));
        frame.extend_from_slice(&((len - i * PAGE) as u64).to_be_bytes());
        frame.extend_from_slice(part);
        within(cx, IDLE, async {
            pipe.send(frame).await.map_err(|_| closed())
        })
        .await?;
    }
    Ok(())
}

pub(crate) async fn read<T: DeserializeOwned + Send + 'static>(
    mut frame: Vec<u8>,
    rx: &mut futures::channel::mpsc::Receiver<Vec<u8>>,
    cx: &AsyncApp,
) -> Result<T> {
    let mut bytes = Vec::new();
    let mut expected = None;
    loop {
        let body = payload(&frame)?;
        let Some((&marker @ (0 | 1), page)) = body.split_first() else {
            // Revocation can interrupt a snapshot between pages.
            return decode_async(frame, cx).await;
        };
        let (remaining, data) = page.split_first_chunk::<8>().ok_or_else(invalid)?;
        let remaining = usize::try_from(u64::from_be_bytes(*remaining)).map_err(|_| invalid())?;
        if (marker == 1) != expected.is_some()
            || expected.is_some_and(|n| n != remaining)
            || remaining == 0
            || remaining > MAX_MESSAGE
            || data.len() != remaining.min(PAGE)
        {
            return Err(invalid());
        }
        bytes.extend_from_slice(data);
        if data.len() == remaining {
            return cx
                .background_executor()
                .spawn(async move { serde_json::from_slice(&bytes).map_err(Into::into) })
                .await;
        }
        expected = Some(remaining - data.len());
        frame = within(cx, IDLE, async { rx.next().await.ok_or_else(closed) }).await?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calls::Pipe;
    use futures::FutureExt;
    use gpui::TestAppContext;
    use std::sync::Arc;

    #[gpui::test]
    fn send_caps_the_encoded_json_before_sending_any_pages(cx: &mut TestAppContext) {
        let (mut writer, mut reader) = Pipe::pair();
        let app = cx.read(|cx| cx.to_async());
        let chunk: Arc<str> = "x".repeat(MAX_MESSAGE / 128 - 3).into();
        let mut rows = vec![chunk.clone(); 128];
        cx.foreground_executor().block_test(async {
            let error = send(&mut writer.tx, rows.clone(), &app).await.unwrap_err();
            assert!(error.to_string().contains("paged message is too large"));
            assert!(reader.rx.next().now_or_never().is_none());

            rows[0] = chunk[1..].into();
            let tx = async {
                send(&mut writer.tx, rows, &app).await.unwrap();
                drop(writer);
            };
            let rx = reader
                .rx
                .fold(0, |total, frame| async move { total + frame.len() - 13 });
            assert_eq!(futures::join!(tx, rx).1, MAX_MESSAGE);
        });
    }

    #[gpui::test]
    fn first_page_rejects_oversize_and_keeps_the_idle_deadline_at_the_limit(
        cx: &mut TestAppContext,
    ) {
        let (_writer, mut reader) = Pipe::pair();
        let app = cx.read(|cx| cx.to_async());
        let mut frame = vec![0; 13 + PAGE];
        frame[..4].copy_from_slice(&((9 + PAGE) as u32).to_be_bytes());
        frame[5..13].copy_from_slice(&(MAX_MESSAGE as u64 + 1).to_be_bytes());
        assert!(
            read::<String>(frame.clone(), &mut reader.rx, &app)
                .now_or_never()
                .unwrap()
                .is_err()
        );

        frame[5..13].copy_from_slice(&(MAX_MESSAGE as u64).to_be_bytes());
        let mut read = Box::pin(read::<String>(frame, &mut reader.rx, &app));
        assert!(read.as_mut().now_or_never().is_none());
        cx.executor().advance_clock(IDLE);
        let error = cx.foreground_executor().block_test(read).unwrap_err();
        assert_eq!(
            error.to_string(),
            "The other machine did not answer in time"
        );
    }

    #[gpui::test]
    fn pages_bound_the_wire_and_reject_a_missing_middle(cx: &mut TestAppContext) {
        let (mut writer, mut reader) = Pipe::pair();
        let app = cx.read(|cx| cx.to_async());
        let value = "💬".repeat(PAGE);
        cx.foreground_executor().block_test(async {
            let tx = send(&mut writer.tx, value.clone(), &app);
            let rx = async {
                let mut frames = Vec::new();
                while let Some(frame) = reader.rx.next().await {
                    assert!(frame.len() <= 13 + PAGE);
                    let last = frame.len() < 13 + PAGE;
                    frames.push(frame);
                    if last {
                        break;
                    }
                }
                frames
            };
            let (sent, frames) = futures::join!(tx, rx);
            sent.unwrap();
            assert_eq!(frames.len(), 5);
            let (mut a, mut b) = Pipe::pair();
            a.tx.send(frames[2].clone()).await.unwrap();
            assert!(
                read::<String>(frames[0].clone(), &mut b.rx, &app)
                    .await
                    .is_err()
            );
            assert!(
                read::<String>(frames[1].clone(), &mut b.rx, &app)
                    .await
                    .is_err()
            );
            let mut pages = frames.into_iter();
            let first = pages.next().unwrap();
            for frame in pages {
                a.tx.send(frame).await.unwrap();
            }
            assert_eq!(read::<String>(first, &mut b.rx, &app).await.unwrap(), value);
        });
    }

    #[gpui::test]
    fn pages_decode_on_the_background_executor(cx: &mut TestAppContext) {
        let (mut writer, mut reader) = Pipe::pair();
        let app = cx.read(|cx| cx.to_async());
        let value = "x".repeat(PAGE + 64);
        let frames = cx.foreground_executor().block_test(async {
            let tx = send(&mut writer.tx, value.clone(), &app);
            let rx = async {
                let mut frames = Vec::new();
                while let Some(frame) = reader.rx.next().await {
                    let last = frame.len() < 13 + PAGE;
                    frames.push(frame);
                    if last {
                        break;
                    }
                }
                frames
            };
            let (sent, frames) = futures::join!(tx, rx);
            sent.unwrap();
            frames
        });

        let (mut a, mut b) = Pipe::pair();
        let mut frames = frames.into_iter();
        let first = frames.next().unwrap();
        cx.foreground_executor().block_test(async {
            for frame in frames {
                a.tx.send(frame).await.unwrap();
            }
        });

        let mut decode = Box::pin(read::<String>(first, &mut b.rx, &app));
        assert!(
            decode.as_mut().now_or_never().is_none(),
            "large paged JSON decoded synchronously on the UI thread"
        );
        assert_eq!(cx.foreground_executor().block_test(decode).unwrap(), value);

        let large = "y".repeat(crate::calls::OFFLOAD_DECODE + 64);
        let frame = crate::calls::encode(&large).unwrap();
        let mut wire_decode = Box::pin(decode_async::<String>(frame, &app));
        assert!(
            wire_decode.as_mut().now_or_never().is_none(),
            "large wire frame decoded synchronously on the UI thread"
        );
        assert_eq!(
            cx.foreground_executor().block_test(wire_decode).unwrap(),
            large
        );
    }
}
