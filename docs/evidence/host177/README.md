# Development host 177

These checks use an unpinned local build. Both the [native workflow](native.json) and [view measurements](views.json) record the same executable hash. The older [Core 176](../sdk176/README.md) pin remains unchanged.

## Native authoring on macOS

An approved guest can send its last acknowledgement and close before the launcher reads the reply. On Darwin, changing socket timeouts after that close could fail with EINVAL. The host now configures only its own socket endpoint as nonblocking before launching the guest and checks one deadline throughout the exchange. A regression test writes the acknowledgement before dropping the peer, checks the exact reply, then tests truncated and trailing bytes.

The [native workflow](native.json) completed 147 requests, including 39 expected denials. It exercised CLI, MCP and Psychoscript, staged changes and rollback, guest faults and portable substitution. The [browser replay](browser.json) used the same build `8622c8b0dd15ed70a3bb`. See [the fixture](../../../tests/native_extensions.py).

## Optional actor views

Four new blank projects each ran 48 ticks with 240 scripted sphere actors. In the stationary variant, the root updates the tick field only. The moving variant reads every translation, advances 0.03125 m and writes every position. The [test](../../../tests/actor-views.py) compares all final positions, native replay, browser Wasm and instrumented versus uninstrumented play. Chromium 147 ran the simulation without a GPU. The table reports total input bytes and measured dispatch times in milliseconds, including the SDK adapter.

| Work and projection | Bytes | Native p50 / p95 | Browser p50 / p95 |
|---|---:|---:|---:|
| Stationary, full | 6,371,328 | 0.888 / 5.012 | 1.1 / 1.4 |
| Stationary, none | 29,424 | 0.020 / 0.075 | 0.1 / 0.3 |
| Moving, full | 6,439,368 | 0.919 / 1.111 | 1.4 / 1.9 |
| Moving, translation | 1,612,452 | 0.379 / 0.400 | 0.9 / 2.2 |

The narrow views reduced input by 99.5% and 75.0%. Moving browser p95 increased in this short run on shared hardware. Browser timings can round to zero. These measurements say nothing about frame rate, controller animation or GPU cost. [Individual phases](views.json) include transfer into the VM, handler invocation, detach, leave and the author's logic span. [Source and evidence hashes](sources.json) identify the local records and the copies with private values removed.

```sh
python3 -B tests/actor-views.py --client target/client --browser --out target/views.json
python3 -B tests/native_extensions.py --out target/native-guest-test
node tests/native-extensions.mjs target/native-guest-test
```
