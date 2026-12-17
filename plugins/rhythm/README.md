# Rhythm window

Use two signed words for the current phase and the width of the timing window. A phase between zero inclusive and the width exclusive returns 1 and emits the offset. Other inputs return 0 without an event.

The dependency on `phase` supplies the deterministic clock. The public [Psychoscript example](examples/use.psy) composes the two guests at tick 65 with a 30-tick period and 6-tick window. It emits the offset 5. Each guest receives only the inputs its caller passes.
