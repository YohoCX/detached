use super::http::LogReply;
use crate::types::JobLogChunk;

pub(super) const LOG_CUT_NOTICE: &str = "[log truncated: exceeded 24 MB, showing tail]\n";

/// The log from `offset`. A running log may end inside a UTF-8 sequence, which the next call reads.
pub(super) fn chunk(log: &[u8], offset: u64, complete: bool, limit: usize) -> JobLogChunk {
    let rest = usize::try_from(offset)
        .ok()
        .and_then(|o| log.get(o..))
        .unwrap_or_default();
    chunk_slice(rest, offset, complete, limit, false)
}

fn chunk_slice(
    rest: &[u8],
    offset: u64,
    complete: bool,
    limit: usize,
    tail_more: bool,
) -> JobLogChunk {
    let mut n = rest.len().min(limit);
    let cut = n < rest.len();
    if cut {
        let from = n.saturating_sub(3);
        if let Some(i) = (from..=n).rev().find(|&i| rest[i] & 0xc0 != 0x80) {
            n = i;
        }
    }
    let more = cut || tail_more;
    if let Some(last) = rest[..n].utf8_chunks().last()
        && std::str::from_utf8(last.invalid()).is_err_and(|e| e.error_len().is_none())
        && (!complete || (more && !cut && n > last.invalid().len()))
    {
        n -= last.invalid().len();
    }
    JobLogChunk {
        text: String::from_utf8_lossy(&rest[..n]).into(),
        next: offset + n as u64,
        complete: complete && !more,
        more,
    }
}

pub(super) fn chunk_reply(
    reply: &LogReply,
    offset: u64,
    complete: bool,
    limit: usize,
) -> JobLogChunk {
    if !reply.truncated {
        let rest = if reply.partial {
            &reply.bytes[..]
        } else {
            usize::try_from(offset)
                .ok()
                .and_then(|o| reply.bytes.get(o..))
                .unwrap_or_default()
        };
        return chunk_slice(rest, offset, complete, limit, reply.partial && reply.more);
    }
    let stream_start = if reply.partial { offset } else { 0 };
    let stream_end = stream_start.saturating_add(reply.read);
    if offset >= stream_end {
        return JobLogChunk {
            text: String::new(),
            next: offset,
            complete,
            more: false,
        };
    }
    let tail_start = stream_end.saturating_sub(reply.bytes.len() as u64);
    if !reply.partial && offset >= tail_start {
        let from = (offset - tail_start) as usize;
        return chunk_slice(&reply.bytes[from..], offset, complete, limit, false);
    }
    let max_body = limit.saturating_sub(LOG_CUT_NOTICE.len());
    let mut tail = if reply.bytes.len() > max_body {
        &reply.bytes[reply.bytes.len() - max_body..]
    } else {
        &reply.bytes[..]
    };
    if let Some(i) = tail.iter().position(|&b| b == b'\n') {
        tail = &tail[i + 1..];
    } else if let Some(i) = tail.iter().position(|&b| b & 0xc0 != 0x80) {
        tail = &tail[i..];
    }
    let mut hold = 0usize;
    if !complete
        && let Some(last) = tail.utf8_chunks().last()
        && std::str::from_utf8(last.invalid()).is_err_and(|e| e.error_len().is_none())
    {
        hold = last.invalid().len();
        tail = &tail[..tail.len() - hold];
    }
    let mut text = String::with_capacity(LOG_CUT_NOTICE.len() + tail.len());
    text.push_str(LOG_CUT_NOTICE);
    text.push_str(&String::from_utf8_lossy(tail));
    JobLogChunk {
        text,
        next: stream_end.saturating_sub(hold as u64),
        complete,
        more: false,
    }
}

pub(super) fn chunk_tail(reply: &LogReply, complete: bool) -> JobLogChunk {
    let start = reply
        .bytes
        .iter()
        .position(|&b| b & 0xc0 != 0x80)
        .unwrap_or(reply.bytes.len());
    JobLogChunk {
        text: String::from_utf8_lossy(&reply.bytes[start..]).into(),
        next: reply.read,
        complete,
        more: false,
    }
}

/// At most the last `limit` bytes of a job's log.
pub(crate) fn tail(
    state: &crate::state::AppState,
    repo: &std::path::Path,
    project: &crate::types::Project,
    id: u64,
    limit: usize,
) -> crate::error::Result<JobLogChunk> {
    super::forge_for(state, repo, project)?.job_log(project, id, None, limit)
}
