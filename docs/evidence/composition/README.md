# Plugin composition and controller checks

These tests used local development builds on Apple Silicon. The independent plugin developer retains responsibility for individual package features and for the eventual nine-package acceptance runs. The records below answer separate compatibility questions.

| Record | What ran | Result |
|---|---|---|
| [Registry](registry.json) | Three tutorial releases in the core repository. Packages were staged locally, installed with individual grants and exported one dependency graph at a time. | All passed independent examples, seek and save restoration. No uploads. |
| [Seven packages](mixed.json) | Frozen 174 package sources in a fresh project on the 176 development build. Each hook was capped at the lower of its declared limit and 1,750,000 fuel. | The original 23,320,000 reservation became 13,620,000 within the 16,000,000 limit. Encoded modules occupied 758,704 bytes. All 16 native and Wasm states matched. |
| [Nine synthetic guests](synthetic.json) | Nine independent source modules exercised the larger encoded capacity and tighter test budgets. | All 13 states matched. The final guest deliberately exceeded its cap in a separate run. The first tick failed with the entire starting state intact. The release pins survived budget edits and rollback. |
| [Controller subjects](subjects.json) | An observer guest bound to 24 actors in a duel and then to one actor in a walk. | Both 62-state runs matched. Previous and current poses, failed-tick rollback, deletion and restoration of the original project tree passed. |

A reservation is a ceiling per fixed tick. Actual work depends on entities, queries, GPU passes and project stimulus. The seven-package test checks a blank project for 15 ticks. It does not qualify full gameplay loads, final plugin releases or GPU performance. The nine synthetic guests are independent test programs.

## Repeat with other packages

Use [the registry workflow](../../../PLUGINS.md) to stage reviewed releases and compare exported combinations. Record the reviewed root set and any project limits in [the combination plan](../../../compositions.json). The [budget](../../plugin-budgets.md) and [controller](../../passive-plugins.md) guides give commands for the synthetic tests. Supply the same pinned engine and player to every step.
