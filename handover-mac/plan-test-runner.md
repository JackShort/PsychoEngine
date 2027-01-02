# Plan, line A: a test run that shows its progress, and a limit that counts work

## 1. One reporter (commit 1, points 1 to 3)
- `compiler/runner/progress.blood` (new)
  - `TestNews`: what a route says: tests selected, a phase, a test begins, a test ends, a block can't be built.
  - `TestProgress`: a pure state machine. It is fed news with a clock value and answers the lines that are due.
    It reads no clock, prints nothing and starts nothing, so its tests use a clock of their own.
  - service `TestWatch` with the layers `Silent` (default, tests) and `Live(sink)`. A service, because the run is
    spread over some fifteen functions that already name what they need, and a test can put its own layer in.
- `compiler/drive/test_run/exec/watch.blood` (new): a thread that owns the reporter, takes the news from a
  channel, wakes on its own while the main thread checks, compiles or links, and writes the lines to stderr.
  Off for `--json`, `--list`, `--last`. It has stopped before the answer is printed.
- Rules: nothing in the first 10 s; a failure from then on at once (one from before, at 10 s); otherwise one line
  every 15 s with phase, counts and the tests that run for more than 30 s.
- Children tell when they begin and end:
  - `std.sys.run_capture_batch_each(cmds, width, on_start, on_done)`: the batch window calls back with the raw
    bytes of each child; `run_batch_each` decodes on top of it. POSIX and Windows.
  - the two test workers send a small packet per case before their reply (protocol key goes up).
- A sweep over the settled verdicts after each group tells whatever a callback didn't (interpreter, refusals, cache).

## 2. A block that can't be built (commit 2, point 6)
`cohort.blood`: the emit step answers why it failed. A cause that hits every test (linker, missing library,
compiler or disk fault) refuses the whole block and the run stops building that block's tests; a cause that
lies in one member (can't be closed or lowered alone) still goes to single builds. Both are told at once.

## 3. Processor time (commit 3, point 5)
- `std/sys/work_limit.blood` (new): `WorkLimit { cpu_ns, waits }` on `Command`; `work_look` decides from
  (clock, waited, processor time) whether a child goes on. Pure.
- A child is looked at only once the clock without its waits has passed the limit, so quick tests cost nothing.
  It is stopped when its processor time has passed the limit as well, or at the long clock limit
  (ten times the limit). A test with many threads therefore never dies earlier than today.
- Processor time of a child and all it started, the highest of all looks:
  - macOS: `proc_pid_rusage` (own time and that of reaped children, mach units) over the process group and the
    children by parent id (`proc_listpids`).
  - Linux: `/proc/<pid>/stat` (utime, stime, cutime, cstime), one pass, group and parent id.
  - Windows: the job object that each batch child sits in, `JobObjectBasicAccountingInformation`.
  - not to be had: the clock counts, as today; the docs and the report of the timeout say so.
- Interpreter: processor time of its thread.
- `TestOutcome.Timeout` and the text of a timeout: computed, waited, on the clock.

## 4. `std.test.waiting` (commit 4, point 4)
The runner gives each child a file name in `BLOOD_TEST_WAITS`. `waiting { .. }` appends one line when it starts and
one when it stops (monotonic clock, which all processes of a machine share). The runner reads it when it looks
at a child that has passed its limit, and for the line about long tests. Works from processes that the test starts.
Waits count for at most an hour, so an endless wait still ends.

## Files
std/sys.blood, std/sys/process.blood, std/sys/process/spawn.blood, std/sys/win_process/batch.blood,
std/sys/work_limit.blood, std/test/waiting.blood; compiler/runner/{progress,test_exec,selected_test_exec}.blood;
compiler/dev/{cases,packet,news}.blood, compiler/dev_arm64/channel.blood, compiler/dev_x64/{channel,worker}.blood;
compiler/eval/test_runner.blood; compiler/drive_core (TestOutcome); compiler/drive/test_run/exec/*;
env_knobs.blood; docs (guide/testing.md, CLI help), releases/migrations; tests beside each.

## Measured
`venom test compiler/runner` answered from the cache, ten runs each, before and after.
