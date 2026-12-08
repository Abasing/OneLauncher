---
default: patch
---

Fix the manifest lint failures newer cargo flags by default: drop the unused byteorder, p256, tracing-futures and async-stream workspace dependencies, the unused rand and tokio entries in oneclient_auth and oneclient_discord, the redundant per-crate homepages, and the unused workspace rust-version field
