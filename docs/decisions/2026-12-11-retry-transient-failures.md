# A turn that failed on a passing API error goes on by itself

Decided 2026-12-11 for 0.8.9.

An agent left to run alone (Auto or Full, a conductor waiting for workers, a worker, a plan step) stopped
for hours when its API answered "529 Overloaded", dropped the connection or timed out; the owner found it
and typed "continue". A woken conductor whose turn failed that way also spent one of the five wakes of
`inbox::CAP`, and five such failures left it asleep.

## Decided
- `Cause::Transient` in `core::backend`: set by each backend from what its agent reports, never from the
  kernel's reading of text. `backend::transient(status, type, text)` holds the rule: an HTTP status decides
  alone (408 and 5xx except 501), else an error type (`overloaded_error`, `api_error`, `timeout_error`), else
  a few phrases of the CLI's own wording (overloaded, connection error, request timed out, stream idle timeout,
  ECONNRESET, `API Error: 5xx`). Authentication, billing, invalid request, context too long, refusals and
  permission failures carry none of these.
  - Claude: `api_error_status` and `api_error_type` of the result frame, then the text.
  - Codex: `codexErrorInfo` by name (`serverOverloaded`, `internalServerError`, `responseStream*`) or by its
    object key with `httpStatusCode` (`httpConnectionFailed`, `responseTooManyFailedAttempts`); `other` or none by text.
    A `turn/start` error and ACP's error response go by text alone.
- The session retries a transient failure after 30 s, 2 min and 10 min with the go-on prompt, or with the wake
  again when the turn was a woken one with an unread message. The fourth failure in a row stops it with a note;
  a turn that ends otherwise, the owner's prompt or Stop resets the count. The wait shows as a note with the
  time of the next try; the session is busy (working) meanwhile, like a limit wait, and keeps the machine awake.
  A prompt the owner types starts at once and replaces the retry; Stop cancels it.
- It covers every chat session whose turn Detached runs, in any mode, and workers and plan steps: the session
  retries before `Live::finish` returns, so a step's attempt is spent only when the retries are used up. Council
  seats and non-chat kinds keep their own handling.
- A woken turn that fails transiently gives its wake back (`inbox::refund`): the cap counts only turns the agent ran.

## Rejected
- Matching error text in the kernel: breaks the seam rule that nothing above `core::backend` names a provider's wording.
- Retrying at once or at a fixed interval: an overloaded API stays so for minutes; a fixed short delay only burns turns.
- Counting a retry as a crash restart: those reopen the process and are for exits; here the agent is alive.
- Reporting the failure to the plan loop first: a step's attempts feed its patience and hard limit, and the
  agent did nothing in a turn the API refused.
- `is_waiting` for the wait: it means a question for the owner and reads "Waiting for your response".
