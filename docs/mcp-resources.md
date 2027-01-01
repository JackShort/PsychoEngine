# MCP resources and prompts

`pe mcp` answers five methods besides the tool methods: `resources/list`, `resources/read`, `resources/templates/list`, `prompts/list` and `prompts/get`. `initialize` advertises them as `resources: {listChanged: true}` and `prompts: {}`. Over a socket or HTTP there is no way to tell a client something that it did not ask for, so there `listChanged` is `false`, for the tools too.

A resource is a second way to address a registry read. It adds no new access. Every resource read is one registry operation sent through the same client the tools use, in process or over the [daemon](daemon.md), so the same checks decide the answer:

- the actor that owns the session
- the service root given with `--root`
- the service grants given with `--grants`
- the grants the session was opened with

If a tool call would be refused, the resource read is refused with the same fault. The bridge never opens the history, the project folder or a file to build a resource.

## Resources

All URIs use the `psychoengine://` scheme. Other schemes and other shapes are not resources and return `-32002`.

| URI | Operation | Grant | Content |
| --- | --- | --- | --- |
| `psychoengine://guide/{topic}` | `guide` | none | `text/markdown` |
| `psychoengine://command/{name}` | `describe` | none | `application/json` |
| `psychoengine://sdk/types` | `sdk.types` | none | `text/plain` declarations |
| `psychoengine://session/{session}/project` | `project.inspect` | read | `application/json` |
| `psychoengine://session/{session}/validation` | `project.validate` | read | `application/json` |
| `psychoengine://session/{session}/script/{id}` | `script.read` | read | `text/plain` source |
| `psychoengine://session/{session}/artifact/{id}` | `artifact.read` | read | `application/json`, the reply of `artifact.read` |

Write a space in a guide topic as `%20`, as in `psychoengine://guide/baked%20light`. A segment is passed to the operation as an argument. It is never used as a path. The project, validation and script resources show the session's head. Read another revision with the tools.

An artifact comes as the reply of `artifact.read` with its default slice. Read a larger artifact in slices with the `artifact.read` tool.

```json
{"jsonrpc":"2.0","id":3,"method":"resources/read",
 "params":{"uri":"psychoengine://session/SID/script/orders"}}
```

```json
{"jsonrpc":"2.0","id":3,"result":{"contents":[
  {"uri":"psychoengine://session/SID/script/orders","mimeType":"text/plain","text":"..."}]}}
```

### Listing

`resources/list` always returns the guide topics and `sdk/types`. For a session it adds the project and validation resources and one entry per script. The session is the bridge's active session, or the one named in `params._meta["engine/session"]`.

The session entries come from `project.inspect`. If the caller cannot read the session, the list contains no entry for it and names no script. The answer has all entries on one page.

A client that asked for the list gets `notifications/resources/list_changed` when a call opens, attaches or closes the session, or adds or removes a script. An edit that leaves the list as it was sends nothing.

`resources/templates/list` returns the templates of `guide`, `project` and `script`. The answer is fixed and contains no project data.

## Prompts

| Name | What it asks for |
| --- | --- |
| `author-scene` | Inspect the project and edit it with `scene.patch` |
| `run-qa` | Check the open project with `qa.check` and report each problem with its place |

`prompts/get` takes the `name` and returns one user text message that asks for this workflow. A request without a name, with a name that is not in the list, or with arguments returns `-32602`, since the prompts take none. `prompts/list` is fixed and contains no project data.

## Errors

| Code | Meaning |
| --- | --- |
| `-32002` | The URI is not a resource. `data.uri` echoes it. |
| `-32602` | A missing argument, or the registry refused the read. |

When the registry refuses, `data` is the same fault a tool call reports, with the operation that was attempted:

```json
{"jsonrpc":"2.0","id":4,"error":{"code":-32602,"message":"No such local session for this actor",
  "data":{"ok":false,"operation":"project.inspect","code":"session_unknown",
    "message":"No such local session for this actor","detail":{"session":"SID"},"session":"SID"}}}
```

Common faults are `capability_denied`, `session_unknown` and `session_closed`. A session that belongs to another actor and a project outside the service root are refused with a plain message under `data.message`.

## Tests

The tests list and read resources over JSON-RPC, ask for one that does not exist and check that a call without the grant is refused.

```sh
./scripts/with-env venom test --release packages/engine/src/engine_tests.blood
./scripts/with-env venom test --release targets/pe/src/pe_tests.blood
```

Full workspace:

```sh
./scripts/check.sh
```
