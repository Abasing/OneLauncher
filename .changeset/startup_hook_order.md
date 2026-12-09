---
default: patch
---

Fix the hook-order panics that crashed the launcher one to three seconds after startup: the home cluster panel, player skin, file drop overlay and onboarding terms screen called some of their hooks only on some renders, so a re-render that took the other branch asked for hook slots the component never mounted. Every hook in those four components now runs on every render, and the skin's custom-texture return reads values only
