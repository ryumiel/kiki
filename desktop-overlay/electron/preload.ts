import { contextBridge, ipcRenderer } from "electron";

export type OverlayPayload =
  | { kind: "subtitle"; text: string; severity?: string }
  | { kind: "comms_card"; intent: string; status: string; correctedLine?: string; blockedReason?: string }
  | { kind: "checklist"; title: string; status: string; currentStep: string; nextStep?: string }
  | { kind: "warning"; text: string; priority: string };

contextBridge.exposeInMainWorld("jarvis", {
  onOverlayPayload: (callback: (payload: OverlayPayload) => void) => {
    ipcRenderer.on("overlay-payload", (_event, payload) => callback(payload));
  },
  onCoreStatus: (callback: (status: { connected: boolean }) => void) => {
    ipcRenderer.on("core-status", (_event, status) => callback(status));
  },
  toggleOverlay: () => {
    ipcRenderer.send("toggle-overlay");
  },
});
