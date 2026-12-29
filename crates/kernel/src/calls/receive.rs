//! Takes an answer that comes in pieces, a batch for each frame.

use super::*;

pub(super) async fn receive<T>(
    cx: &AsyncApp,
    replies: impl Stream<Item = Result<Reply>>,
    chunk: fn(&mut Reply) -> Option<Vec<T>>,
    mut on_batch: impl FnMut(Vec<T>, &mut App),
) -> Result<Reply> {
    pin_mut!(replies);
    let mut next = replies.next().await;
    loop {
        let frame = cx.background_executor().timer(blocking::FRAME);
        pin_mut!(frame);
        let mut batch = Vec::new();
        let done = loop {
            let mut reply = match next.take() {
                Some(Ok(reply)) => reply,
                Some(Err(error)) => break Some(Err(error)),
                None => break Some(Err(closed())),
            };
            let Some(rows) = chunk(&mut reply) else {
                break Some(match reply {
                    Reply::Cancelled => Err(Error::Cancelled),
                    Reply::Refused(message) => Err(Error::said(message)),
                    reply => Ok(reply),
                });
            };
            batch.extend(rows);
            if batch.len() >= BATCH_ITEMS {
                (&mut frame).await;
                break None;
            }
            match select(&mut frame, replies.next()).await {
                Either::Left(_) => break None,
                Either::Right((reply, _)) => next = reply,
            }
        };
        if !batch.is_empty() {
            if done.is_some() {
                frame.await;
            }
            cx.update(|cx| on_batch(batch, cx));
        }
        if let Some(result) = done {
            return result;
        }
        next = replies.next().await;
    }
}
