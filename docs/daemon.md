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

## The Windows named pipe was never run

The named-pipe endpoint was written on macOS. It compiles and links for `x86_64-pc-windows-gnu`, and nothing more has been checked. **No part of `crates/engine/src/transport/pipe.rs` has been executed on Windows or under an emulator.** That covers:

- creating the pipe, accepting a connection and answering a request
- the security descriptor: that Windows accepts it and that another account is in fact refused
- the client's owner check, and its wait when every pipe instance is busy
- the read and write timeouts, which poll a non-blocking pipe handle
- a response larger than the 64 KiB pipe buffer
- the response surviving the daemon closing its handle straight after writing
- a daemon and a client running at different integrity levels (elevated and not)

What does run on every host is the protocol layer described next, including the address check and the text of the security descriptor. Validate the endpoint on Windows before relying on it. A first pass is the three `bat` lines above from two terminals, then the same client line from a second user account, which must fail.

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
- A request line may be at most 2 MiB. A client reads at most 8 MiB of response.
- A connection that sends nothing, sends more than 2 MiB or sends something other than JSON gets `{"error":"invalid envelope"}`.
- The daemon serves 16 connections at once. It drops further connections without answering. A worker gives up on a read or a write after 30 seconds. A client waits up to 720 seconds for the response.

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

The protocol, the connection cap, the pipe address check and the descriptor text, plus the Unix socket end to end:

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
./scripts/with-env cargo build --locked --release -p engine
./scripts/with-env python3 tests/e2e/agent.py --socket --engine target/release/engine
```

Full workspace:

```sh
./scripts/with-env cargo test --locked --workspace --no-fail-fast
```
