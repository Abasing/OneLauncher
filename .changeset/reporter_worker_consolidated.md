---
default: patch
---

Moved the report service worker (crash and feedback intake) into reporter/ in this repository from the standalone onelauncher-reporter repo, so the launcher and its reporting backend are reviewed and released together. Endpoints and behavior are unchanged.
