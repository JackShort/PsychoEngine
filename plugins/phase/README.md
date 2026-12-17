# Tick phase

Pass a period in simulation ticks as the first signed input word. The result is the simulation tick modulo that period, so a clock with a 30-tick period wraps every half second. Periods of zero or less return −1. The guest only sees the requested input word and the simulation tick.

Call the installed guest with the public Psychoscript example in [examples/use.psy](examples/use.psy). The case at tick 65 returns 5.
