---
default: patch
---

Panic logs now keep the raw frame addresses beside the resolved symbols, so a crash can be symbolized offline against the released build's debug info even when that build's symbols are not installed on the machine that crashed
