---
checked: 2026-12-07
covers:
  - crates/kernel/src/blocking.rs
---
# kernel::blocking

## Purpose
The one way the kernel and the app call blocking core: jobs run on a pool of plain threads, never
on the UI thread or GPUI's executors, and resolve back on the UI thread. `QueryId` ties a job to
core's cancellable op ids. Every `Resource` load and named call ends here.

## Public API
- `run(cx, f) -> Task<R>`: runs `f` on the pool; the task resolves on the UI thread with its
  result, then reloads the `Settings` snapshot if core's revision moved.
- `stream(cx, f, on_batch) -> Task<R>`: `f` gets a sink; items reach `on_batch` in order, at most
  one batch per `FRAME`; the task resolves with `f`'s result after the last batch.
- `save(cx, f) -> Task<R>`: `run` for what the app keeps on disk, on one thread of its own: one after
  another, and the quit waits for all of it, 20 s at most (`Saves`). A save waits for no other save.
- `run_as(cx, ask, f)`: `run`, in a lane of its own when `f` asks a forge.
- `QueryId::new(cx)`: a fresh core op id (`AppState::ops`); `id` is what the job passes to
  `core.op`. Dropping the handle cancels the op.
- `THREADS` (16) and `FRAME` (16 ms).

## Flow
1. `submit` starts the pool on first use: 16 threads named `core-<i>` share one queue. At most
   `ASKS` (4) of them ask a forge at a time, the newest request first, so that a forge that does
   not answer leaves threads for the rest.
2. `run` sends the job wrapped in `catch_unwind` and awaits its answer on the UI thread.
3. A panic in the job resumes on the UI thread (`blocking.rs:60`).
4. After each job, `settings::refresh` reloads the snapshot when `AppState::revision` changed,
   unless the app is closing, so a job that wrote settings needs no extra call.
5. `stream` runs `f` through `run`; the UI side takes the first item plus everything already
   queued, hands the batch over, then waits a frame.
6. `QueryId` cancels on drop: a local one sets core's cancel flag (and aborts a wake handle for
   host requests, `calls.rs`); a remote one signals the host request to stop (`calls.rs`).

## Gotchas
- Dropping a `run` task does not stop the job; only a `QueryId` the job honors does. Dropping a
  `stream` task stops the batches, not `f`.
- At most 16 jobs run at once; a job that blocks for minutes holds a thread, and further jobs queue.
- An op id is registered when made, so a cancel before the job starts still counts; core removes
  it in `AppState::op`. A `QueryId` whose job never calls `op` leaves its flag in `Ops`.
- The job is `Send + 'static`: clone `crate::core(cx)` and what it needs before `run`.

## Tests
- `crates/kernel/src/blocking.rs`: `runs_off_the_ui_thread_and_resumes_on_it`,
  `runs_sixteen_jobs_at_once`, `streams_every_item_in_order_and_then_the_result`,
  `a_few_jobs_ask_a_forge_at_a_time_and_the_newest_goes_first`,
  `saves_go_in_order_and_the_quit_waits_for_them`,
  `a_panic_in_the_job_resumes_on_the_ui_thread`, `a_dropped_query_id_cancels_its_query`.
- `cargo test -p detached-kernel blocking::`.
