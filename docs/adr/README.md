commit 212d780c8d8f3968111557f1fd319a6bb15a0e28
Author: Gwang Yoon Hwang <ryumiel@gmail.com>
Date:   Fri Apr 3 21:38:39 2026

    docs: add desktop UI reorganization roadmap and ADR-015 gauge tuning
    
    Add two new specification documents:
    
    - Desktop UI and API surface reorganization roadmap item covering
      pilot-workflow modes, domain-scoped events, and store split
    - ADR-015 proposing gauge denormalization tuning infrastructure with
      hot-reload LUTs and CLI calibration tooling

diff --git a/docs/adr/README.md b/docs/adr/README.md
index d6b42ef..98ddfa2 100644
--- a/docs/adr/README.md
+++ b/docs/adr/README.md
@@ -16,6 +16,7 @@ Accepted architecture and design decisions live here. Use ADRs for durable choic
 | [ADR-012](adr-012-cors-middleware.md) | Accepted | Deny-all CORS middleware as outermost HTTP layer to block browser-based confused deputy attacks. |
 | [ADR-013](adr-013-dedicated-audio-websocket.md) | Accepted | Separate audio frames to dedicated :7202 WebSocket to eliminate head-of-line blocking on the control connection. |
 | [ADR-014](adr-014-vr-overlay-shm-multi-reader-protocol.md) | Accepted | Replace the VR overlay SPSC SHM transport with a coherent multi-reader frame publication protocol for OpenXR and preview. |
+| [ADR-015](adr-015-gauge-denormalization-tuning.md) | Proposed | Hot-reload gauge LUTs at runtime with CLI tuning commands and standalone calibration workflow. |
 
 ## Usage Rules
 
