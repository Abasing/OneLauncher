---
default: patch
---

Fixed the Windows startup hang that froze the machine: on GPUs whose OpenGL driver wedges (Intel HD 4600-class), the freya framebuffer probe spun in an unbounded `glGetError` drain before the first frame presented, leaving a white window, a pegged core and an unresponsive tray. The probe now bounds the drain and falls back to readback presenting. CI also runs the test suite on Windows now, so the Windows-only code paths (WGL present, tray, named-pipe IPC) are exercised before a build ships.
