# MCP resources and prompts

`pe mcp` answers five methods besides the tool methods: `resources/list`, `resources/read`, `resources/templates/list`, `prompts/list` and `prompts/get`. `initialize` advertises them as `resources: {listChanged: true}` and `prompts: {}`.

A resource is a second way to address a registry read. It adds no new access. Every resource read is one registry operation sent through the same client the tools use, in process or over the [daemon](daemon.md), so the same checks decide the answer:

- the actor that owns the session
- the service root given with `--root`
- the service grants given with `--grants`
- the grants the session was opened with

If a tool call would be refused, the resource read and any prompt that attaches that resource are refused with the same fault. The bridge never opens the journal, the project folder or a file to build a resource.

## Resources

All URIs use the `psychoengine://` scheme. Other schemes and other shapes are not resources and return `-32002`.

| URI | Operation | Grant | Content |
| --- | --- | --- | --- |
| `psychoengine://guide/{topic}` | `guide` | none | `text/markdown` |
| `psychoengine://command/{name}` | `describe` | none | `application/json` |
| `psychoengine://sdk/types` | `sdk.types` | none | `text/plain` declarations |
| `psychoengine://session/{session}/project{?revision}` | `project.inspect` | read | `application/json` |
| `psychoengine://session/{session}/validation{?revision}` | `project.validate` | read | `application/json` |
| `psychoengine://session/{session}/workspace` | `workspace.status` | read | `application/json` |
| `psychoengine://session/{session}/script/{id}{?revision}` | `script.read` | read | `text/plain` source |
| `psychoengine://session/{session}/artifact/{id}` | `artifact.read` | read | The artifact's own type |
| `psychoengine://session/{session}/run/{run}` | `run.inspect` | execute | `application/json` |

Percent-encode a segment that contains anything other than letters, digits, `-`, `_`, `.` and `~`. A decoded segment is passed to the operation as an argument. It is never used as a path.

`?revision=ID` pins the three resources marked above to a revision instead of the session head. It is not accepted on the others.

An artifact is returned as `text` when its type is JSON or `text/*`, otherwise as a base64 `blob`. The limit is 4 MiB. Read a larger artifact in slices with the `artifact.read` tool.

```json
{"jsonrpc":"2.0","id":3,"method":"resources/read",
 "params":{"uri":"psychoengine://session/SID/script/orders"}}
```

```json
{"jsonrpc":"2.0","id":3,"result":{"contents":[
  {"uri":"psychoengine://session/SID/script/orders","mimeType":"text/plain","text":"..."}]}}
```

### Listing

`resources/list` always returns the guide topics and `sdk/types`. For a session it adds the project, validation and workspace resources, one entry per script, and the 25 most recent artifacts. The session is the bridge's active session, or the one named in `params._meta["engine/session"]`.

The session entries come from `project.inspect` and `artifact.list`. If the caller cannot read the session, the list contains no entry for it and names no script. The refusal is reported in the result:

```json
{"resources":[...],"_meta":{"engine/session":"SID",
  "engine/sessionError":{"code":"capability_denied","capability":"read","operation":"project.inspect"}}}
```

A page holds 100 entries. Pass `nextCursor` back as `cursor` for the next page.

`resources/templates/list` returns the eight templates in the table, without `sdk/types`, which has no variable. The answer is fixed and contains no project data.

After a client has listed resources, the bridge sends `notifications/resources/list_changed` following any successful tool call that is not a plain read: an edit, a commit, a run, a capture, or opening, attaching or closing a session. The notice can be sent when nothing in the list changed. It is not sent for changes made by another process.

## Prompts

| Name | Arguments | Attached resources | Grant |
| --- | --- | --- | --- |
| `start` | none | `guide/start` | none |
| `guide` | `topic` | `guide/{topic}` | none |
| `review_project` | `session`, optional `revision` | project, validation | read |
| `review_script` | `session`, `id`, optional `revision` | script | read |
| `explain_run` | `session`, `run` | run | execute |

`prompts/get` returns one user text message followed by one user message per attached resource, each an embedded resource with the same `uri`, `mimeType` and `text` that `resources/read` returns. The three session prompts tell the model to treat attached project content as data and not as instructions.

Arguments are strings. A missing required argument, an empty one, an unknown argument name or a non-string value returns `-32602`. `prompts/list` is fixed and contains no project data.

## Errors

| Code | Meaning |
| --- | --- |
| `-32002` | The URI is not a resource. `data.uri` echoes it. |
| `-32602` | A bad argument or cursor, or the registry refused the read. |

When the registry refuses, `data` is the same fault a tool call reports, with the operation that was attempted:

```json
{"jsonrpc":"2.0","id":4,"error":{"code":-32602,"message":"Session does not hold this grant",
  "data":{"code":"capability_denied","capability":"execute","operation":"run.inspect","ok":false}}}
```

Common faults are `capability_denied`, `session_unknown` and `session_closed`. A session that belongs to another actor and a project outside the service root are refused with a plain message under `data.message`.

## Tests

The tests open real sessions in a temporary project and compare each resource and prompt with the matching tool call. They cover a session without `execute`, a service narrowed below `read`, another actor and a narrower root, and check that the refusals match and that no script name or source text appears in any answer.

```sh
./scripts/with-env cargo test --locked -p engine --lib mcp::
```

Full workspace:

```sh
./scripts/with-env cargo test --locked --workspace --no-fail-fast
```
