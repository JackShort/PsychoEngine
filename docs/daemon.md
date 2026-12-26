# Local daemon

`pe daemon` serves the operation registry to other processes of the same OS user. A CLI or MCP client started with `--socket` (or `ENGINE_SOCKET`) sends its requests to the daemon instead of running them in its own process. The daemon holds the root and grant limits. A client that connects through it cannot widen them.

| Host | Endpoint | Address |
| --- | --- | --- |
| macOS, Linux | Unix socket | An absolute path, for example `/tmp/pe/engine.sock` |
| Windows | Named pipe | `\\.\pipe\NAME`, for example `\\.\pipe\psychoengine-dev` |

```sh
pe daemon --socket /tmp/pe/engine.sock --root /work/games --grants read,stage
pe --socket /tmp/pe/engine.sock session.list
pe mcp --socket /tmp/pe/engine.sock
```

```bat
pe daemon --socket \\.\pipe\psychoengine-dev --root C:\work\games --grants read,stage
pe --socket \\.\pipe\psychoengine-dev session.list
```

Configure `--root` and `--grants` on the daemon. A client that passes `--socket` together with its own root or a narrowed grant list is refused before it connects. If the daemon runs with `--actor NAME`, clients pass the same `--actor`; a request for another actor is answered with an error.

`pe serve` takes the same addresses with `--socket`, also together with `--http PORT`. On Windows it then looks at both channels in turn, so a call over the pipe can wait up to 16 ms while a web connection is open, and a new web connection waits as long.

## Several projects

One service answers for all projects of its user. `session.open` names the folder with its full path, and from then on the session tells which project a request is about, so no other request has to name it:

```sh
pe --socket /tmp/pe/engine.sock session.open '{"project":"/work/games/island"}'
pe --socket /tmp/pe/engine.sock project.inspect '{"session":"ID"}'
```

- **Any later service finds a session again.** The user's state folder has a small file for each one, `sessions/ID.json`, with the path of its project. `session.list` tells the sessions of all projects, or with `project` those of one.
- **Projects do not touch each other.** Each has its own history, jobs and games. If a folder is gone, requests with its sessions get `project_gone` with the path, and all others go on.
- **Nobody has to close a project.** It closes five minutes after its last use, and the next request of one of its sessions opens it again. Use is a request, a page of it over HTTP, or somebody who waits for an answer. While a build or a game runs, it stays open. A project with a run, or with a game that has ended, stays for 30 minutes, because the service has both only in memory. When a project opens again, the service takes in what somebody has changed in its files meanwhile, as at its start.
- **Sixteen projects** are open at once at most. For one more, the one that nobody has used for longest closes. If all of them have something to do, `session.open` answers `too_many_projects`.
- **Two builds and four games** run at once at most, for all projects together.
- **One service for each project.** The first one that opens it can change it, until it closes the project or ends. A second one can open and read it, and has what the first one saves within about a second. Its answers of `session.open` and `session.attach` say `"projectInUse":true`, and it refuses every change and every build with `project_in_use`, before anything of it runs. With `dryRun` it still shows what an edit would do.
- **When the first service ends**, the second one takes over within about a second, also if the first was killed. Until then the sessions of the second one are only in memory. They are saved when it takes over, and are lost if it ends before that. A project with such a session closes after 30 minutes without use.
- **`pe serve --project DIR`** opens one at the start, which stays open. It answers requests that name neither a project nor a session. Without it, an empty project in memory does, and nothing of that is kept.
- **`pe serve --root DIR`** only uses projects in that folder. Any other gets `outside_root`.
- **A batch of MCP** is for one session. One that mixes projects gets `mixed_batch`, and nothing of it is run.

## Commands over HTTP

`pe serve --http PORT` gives out the files of a folder and takes commands at `http://127.0.0.1:PORT/api/rpc` and `/api/mcp`. Any website that is open in a browser on the same computer can send requests to that address, so the service checks each one:

| Request | What it needs |
| --- | --- |
| All of them | `Host` is `127.0.0.1:PORT` or `localhost:PORT` |
| Commands: everything under `/api` except `GET /api/status` | Also `Authorization: Bearer TOKEN`, and an `Origin` that is this address or missing |
| Commands with a body | Also `Content-Type: application/json` |

Anything else gets 403, or 415 for the wrong type of body, and nothing is done.

**The token** is new for each start. The first line that `pe serve` prints holds it as `token`. Keep that line to yourself: with the token a program can do everything that the service may. With `--quiet` nothing is printed.

**The page at `/` gets it too**, as `<meta name="pe-token">`, and no other answer does. Its scripts read it from there and send it with their commands. Another website can neither read that page nor show it in a frame. A program on the same computer can read it, so the token keeps out websites, not the programs and users of that computer.

```sh
curl http://127.0.0.1:4178/api/rpc -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" -d '{"api":1,"id":1,"op":"daemon.status","args":{}}'
```

## Playing tick by tick

`run.start` plays a revision of the project in the service itself, and only when it is told to: `run.input` sends an input for a tick, `run.step` plays ticks and `run.seek` goes to any tick that was played. The same inputs always give the same game.

```sh
pe run.start '{"session":"...","requestKey":"first-try"}'
pe run.step '{"session":"...","run":"run_1","ticks":60,"requestKey":"one-second"}'
pe play.actors '{"session":"...","run":"run_1","near":[0,1,0],"radius":5}'
```

- **Looking.** `play.inspect` shows the state, the interface, the camera, the controls and the contacts of the tick, `play.actors` the actors with their bodies, and `physics.query` asks with a ray, a moving solid or an overlap. `play.why` tells why an actor stands still or falls, and `scene.audit` finds what floats, overlaps or is in the way ([scene queries](scene-queries.md)). `run.events` and `run.query` list what happened. Nothing of that changes the run.
- **Trying.** `run.snapshot` keeps a run as it is, with the inputs that are still to come, and `run.restore` brings it back. `run.fork` makes a second run from a tick. With `experiment: true` it is only a try, and `run.recording` refuses it.
- **Changing it meanwhile.** `run.reload` goes on in another revision of the project, as a running game does. What was moved in the project goes to its new place, and the rest goes on as it moves. With `poseMode` `authored` everything starts anew where the project has it, and with `bakeSettled` everything stays where it lies. The answer names every body that was moved (`steps`) and everything that waits for the next start (`kept`). If the revision does not fit, the run stays as it was, and the error is `restart_required`, `migration_rejected` or `project_not_playable`. Going back past the change brings the old revision back, and `patches` lists them all.
- **Trying what would happen.** `run.intervene` changes an experiment at its last tick, for example `{"gravity":[0,-1.62,0]}` or `{"actors":{"crate":{"velocity":[0,5,0]}}}`. It takes `gravity`, `actors`, `state`, `camera` and the `wind` and `rain` of `weather`, all of them or none. A run that is no experiment refuses it with `fork_required`. `run.interventions` lists what was changed. A variant of `run.sweep` takes a list of them, such as `{"interventions":[{"tick":60,"changes":{"gravity":[0,0,0]}}]}`.
- **Comparing.** `state.diff` plays two runs from their start and names the first tick and the first field that differ. `trace.explain` tells why an input was accepted or rejected.
- **Measuring.** `run.measure` reads values over any ticks that were played, such as `{"entity":"crate","field":"/translation/1"}` or `{"field":"/state/score"}`, and gives the extremes, the mean and the first tick that passes a test. `run.until` plays until an event or a value comes. `run.sweep` plays variants of a run with other seeds, inputs or interventions and measures each. All of them together play 144,000 ticks at most, since nobody else gets an answer meanwhile.
- **Following.** `run.subscribe` remembers a place in a run, and `run.wait` tells what has come since. It answers at once, with `timed_out` if there is nothing, because a run only moves when a client moves it. `stream_gap` means that the run went back.
- **Two clients, one run.** With `expectedTick` a change fails with `tick_conflict` if somebody else has moved the run. `version` counts the changes, and `stream` how often the run went back.
- **Nothing of it is saved.** Runs and snapshots live in the memory of the service. They end with it, with `session.close`, and with `run.stop` or `run.forget`. A session keeps at most 64 snapshots and 64 subscriptions.

## A build to give away

`build.create` starts a job, and `job.wait` tells its build. `lacks` in the result names what the build is without, each with a `path` and a sentence. `pe pack` answers the same. If a file that the build needs is missing or damaged, nothing is built, and `project_not_buildable` names every such file. Then:

- **`build.verify`** reads every file of the build, also the compressed copies, and compares it with the digest that it was made with.
- **`export.web`** copies the build to a new folder beneath `dist`, which any file server can offer. Without `build` it takes the newest one of the revision. The folder appears at once and whole, and nothing that is there already is replaced. `deliveryProfile` and `maxFileBytes` refuse a build with a file that is too large for the host (see [delivery](delivery.md)).
- **`publish.plan`** lists the files with type, digest and size, and tells how to go back to an earlier build. Nothing is uploaded.

The service reads the whole build for each of them, and nobody else gets an answer meanwhile. A build has no player yet, so all that a browser shows is an empty page. The models, textures and sky of its scenes are missing too, and so are the screens of its interface. `export.web` and `publish.plan` say so in `warnings`.

## Running games

`runtime.open` runs a revision of the project in a player of its own, without a window, and answers when it runs. Then `runtime.attach` and `runtime.query` tell its tick, state and digest while it goes on, and `runtime.close` ends it. The service needs the [desktop player](native-player.md) in `target/native`, or its path in `PSYCHOENGINE_PLAYER_BIN`.

- **Nobody else waits.** The service answers other requests while a game starts or thinks. Only in a batch a game cannot be asked.
- **Four games** run at once at most, for all projects together.
- **A game never outlives its service.** Each player holds a connection to it and ends when that does. It also ends after 30 minutes in which nobody asked it anything.
- **Each end has a reason,** and every later question to that game gets it again:

| Code | What happened |
| --- | --- |
| `project_not_playable` | The project has parts that cannot be played yet. The message names them |
| `no_live_player` | There is no player, or no service that could hold a game |
| `live_start_failed` | The player could not start, or ended before the game ran. With its exit code and last words |
| `live_start_timeout` | The game did not run after 120 seconds. Its player was stopped |
| `live_no_answer` | No answer for 30 seconds. The player still runs, so it can be asked again |
| `live_ended` | The player ended, also in the middle of a question. With its exit code and last words |
| `live_garbled` | The player sent something that is no answer, and was stopped |
| `live_idle`, `live_closed`, `live_service_ended` | Nobody asked for 30 minutes, somebody closed it, or the service ended |

A start that failed is not kept, so the same request with the same `requestKey` tries again.

### Changing a running game

Open a game with `controls: true` and attach to it with `access: "control"`. `runtime.apply` then sends it another revision, without a build. The game takes all of it between two ticks, or nothing, and goes on.

```sh
pe runtime.preflight '{"session":"...","fromRevision":"...","revision":"..."}'
pe runtime.apply '{"session":"...","attachment":"...","revision":"...","fromRevision":"...","requestKey":"raise-crate"}'
```

- `runtime.preflight` tells the same without a game: what would change, what speaks against it, and what only counts from the next start.
- What the revision moved jumps to its new place and stands still there. Everything else goes on where the game has it.
- `poseMode: "authored"` takes all places from the project. `"bakeSettled"` leaves everything where it came to rest, and `bakedOps` holds the operations for `scene.patch` that write that down.
- `kept` names what differs and has no effect yet: the seed, the length of the game, the state it starts with, the camera of the scene, and whether an object that is there already is seen.
- `rollback` holds the arguments of a `runtime.apply` that goes back to the old revision. Time does not go back with it.
- With `fromRevision` or `expectedTick` the change only counts if the game is still there.
- After `live_no_answer`, send the same request with the same `requestKey` again. It tells what the game said, and changes nothing twice.

| Code | Why the game was left as it was |
| --- | --- |
| `incompatible_live_update` | The change cannot be taken over. The detail has the places, and `restartRequired` tells whether a new start would take it |
| `live_revision_changed`, `live_tick_passed` | The game runs another revision, or is at another tick |
| `live_game_over` | The game has come to its end |
| `runtime_read_only` | The game was opened, or the attachment made, only to look |
| `live_change_on_its_way` | The same request was sent before, and the game has not answered yet |

## A process that stays

A single command such as `pe run.step` ends after its call, and a large world takes seconds to open. So a command on a run that waited half a second or longer for its world starts a process that stays. Later commands on runs go to it by themselves and find the world open. There is nothing to set up, and the answers are the same.

- One process serves all projects and sessions of a user. Another engine binary gets its own, and so does a command with other variables that start with `ENGINE_`, `PSYCHOENGINE_`, `PE_`, `PHYSICS_` or `VFX_`.
- Each command brings its own actor, `--root`, grants and state folder. The process holds nothing but open worlds. It takes one only if the journal still has the same revision and the same ledger for the run. For a run of a sealed build, it also checks the build's world and program against the seal in every call.
- It keeps up to 16 runs and lets the oldest go first. Large projects reach the limit of about 1 GiB earlier, which is an estimate from the size of their text. With a very large game the process took 750 MB for one run and 1.35 GB for five.
- It ends five minutes after its last call. `pe daemon` and `pe mcp` close a world that long after its last use too.
- You can end it at any time. On macOS and Linux its number is in `/tmp/pe-<user id>/*.lock`, and on Windows it is the program `engine-resident.exe`. A command that was waiting runs by itself then, and one that was already saved gives its receipt. A command also runs by itself if the process answers with a general error, such as a folder that it may not read.
- A command that is stopped while it waits leaves its run as it was, unless the step was already saved.
- `ENGINE_RESIDENT=0` keeps every command in its own process. `ENGINE_RESIDENT=1` starts the process after quick commands too. Tests that `cargo test` starts have 0.

The host of a [live game](live.md) sends all its calls to this process, because starting an engine takes longer than most of them. `engine __stay` starts the process if there is none and prints where it listens and what each request has to bring. If it is gone, the host runs the call as a command of its own and looks for a new one meanwhile.

On Windows:

- It runs from a copy of the engine in `%LOCALAPPDATA%\PsychoEngine\resident`, because Windows does not replace a program that runs. So a build or an update of the engine works while it stays. The copy is as large as the engine. The next engine that leaves a process removes it.
- It listens on a named pipe that only its user can open. A command with administrator rights neither asks such a process nor leaves one, because that would do the work of commands without these rights.
- It has no window, holds no output, input or folder of the command that started it, and outlives its console.
- Some callers put a command in a job and wait until every process in it has ended, as `Start-Process -Wait` does in PowerShell. If such a job lets no process out, the one that stays ends as soon as it is alone there.

`run.profile`, `run.measure`, `run.sweep`, `run.wait`, `play.bindings` and `state.diff` always run in the command itself.

## What was checked on Windows

The named pipe ran on Windows 11 on 2026-12-21, with a build made there with MSVC. These passed:

- creating the pipe, accepting a connection and answering a request
- a second daemon on the same name being refused, and the name being free again after the first one is killed
- twelve clients at once, each getting its own answers
- a silent client not holding up others
- a 136 KB response, larger than the 64 KiB pipe buffer, arriving whole
- a project outside the daemon's `--root` being refused
- `tests/e2e/agent.py --socket --browser` through the pipe

The process that stays between commands was checked on 2026-12-24. It inherits no handle of its caller, shows no window, leaves the engine free to be built anew, ends when it is alone in a job that it cannot leave, and `Start-Process -Wait` returned after 2.2 s in PowerShell 5.1 and 2.5 s in 7. A command that is stopped leaves its run as it was. `crates/pe/tests/resident.rs` repeats all but the window and PowerShell.

Not checked: that a second Windows account is refused, commands of an elevated prompt, which neither use nor leave such a process, a daemon and a client at different integrity levels (elevated and not), and the binary cross-compiled from a Mac. To check the second account, start the daemon with the `bat` line above and run the client line as another user. It must fail.

## Protocol

One connection carries one request and one response. Each is a single line of JSON ending in `\n`.

```json
{"api":"<ENGINE_API>","id":"42-1","actor":"local","schema":"<digest>","op":"session.list","args":{}}
```

```json
{"api":"<ENGINE_API>","id":"42-1","actor":"local","schema":"<digest>","result":{"sessions":[]}}
```

- `id` is a string or number and is echoed. `actor` must match the daemon's actor.
- `schema` is optional in a request. If present and stale, the response carries the `schema_changed` fault so the client can refresh `describe` and `sdk.types`.
- A failed operation returns `error` instead of `result`, with the same `code` and `message` the CLI prints.
- A request line may be at most 64 MiB, as may the input of a CLI command. The error for a larger one names the operation that takes the most room and what to do instead. A client reads at most 128 MiB of response.
- A connection that sends nothing, sends more than 64 MiB or sends something other than JSON gets `{"error":"invalid envelope"}`.
- The daemon serves 128 connections at once. It drops further connections without answering. A worker gives up on a read or a write after 30 seconds. A client waits up to 720 seconds for the response.

The protocol is `crates/engine/src/transport/protocol.rs`. It is written against `Read + Write` and names no socket and no pipe: `serve` is the daemon half of a connection and `exchange` is the client half. `transport/unix.rs` and `transport/pipe.rs` only bind, accept and connect, then pass their stream to those two functions. The protocol tests run both halves against an in-memory stream, including one byte per read and write, so they need no operating system endpoint.

## Who can connect

The OS user is the boundary on both hosts.

**Unix.** The socket file is created with mode `0600`. Put it in a directory other users cannot replace. The daemon refuses to bind over an existing path.

**Windows.** The daemon builds one security descriptor and applies it to every pipe instance:

```
O:<user SID>D:P(A;;GA;;;<user SID>)
```

The process user owns the pipe and holds the only access entry. `P` marks the list as protected, so no entry is inherited and the default read access for Everyone is absent. In addition:

- The first instance is created with `FILE_FLAG_FIRST_PIPE_INSTANCE`. If the name already exists, the daemon stops instead of joining a pipe someone else created.
- The daemon opens the next instance before it serves the current one. The name therefore always has a live instance carrying this descriptor, and creating a further instance needs access that only the user has.
- `PIPE_REJECT_REMOTE_CLIENTS` refuses connections from other machines. The address check accepts only the local `\\.\pipe\` namespace, never `\\server\pipe\`.
- The client reads the owner of the pipe it opened and refuses to send anything unless the owner is its own user. It connects at identification level, so a pipe server cannot act with the client's identity.

A pipe name has no path separators or control characters, and the full address is at most 256 characters.

## Tests

The protocol, the connection cap, the pipe address check and the descriptor text, plus the host's own endpoint end to end:

```sh
./scripts/with-env cargo test --locked -p engine --lib transport::
```

Cross-compile the Windows CLI and inspect the result without running it (see [cross-build](cross-build.md)):

```sh
./scripts/with-env python3 -B scripts/cross_build.py \
  --target windows-x64 --output target/windows-x64/pe.exe --jobs 2 --bootstrap
./scripts/with-env python3 -B tests/unit/cross_build.py --inspect windows-x64 target/windows-x64/pe.exe
```

The caller flow over a real Unix socket, against a built CLI. It builds a web game, so it needs the web player first, and it waits at most 65 seconds per build, which a debug engine does not meet:

```sh
./scripts/with-env scripts/wasm.sh web
./scripts/with-env cargo build --locked --release -p pe
./scripts/with-env python3 tests/e2e/agent.py --socket --engine target/release/engine
```

Full workspace:

```sh
./scripts/with-env cargo test --locked --workspace --no-fail-fast
```
