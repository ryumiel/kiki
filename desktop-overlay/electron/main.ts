import { app, BrowserWindow, ipcMain, Tray, Menu, nativeImage } from "electron";
import * as path from "path";
import WebSocket from "ws";

let mainWindow: BrowserWindow | null = null;
let tray: Tray | null = null;
let coreSocket: WebSocket | null = null;
let isOverlayVisible = true;

const CORE_WS_URL = process.env.CORE_WS_URL ?? "ws://127.0.0.1:7200";

function createWindow(): void {
  const { screen } = require("electron");
  const primaryDisplay = screen.getPrimaryDisplay();
  const { width: screenWidth } = primaryDisplay.workAreaSize;

  mainWindow = new BrowserWindow({
    width: 400,
    height: 600,
    x: screenWidth - 420,
    y: 100,
    transparent: true,
    frame: false,
    alwaysOnTop: true,
    skipTaskbar: true,
    focusable: false,
    resizable: false,
    webPreferences: {
      nodeIntegration: false,
      contextIsolation: true,
      preload: path.join(__dirname, "preload.js"),
    },
  });

  mainWindow.setIgnoreMouseEvents(true, { forward: true });

  if (process.env.NODE_ENV === "development") {
    mainWindow.loadURL("http://localhost:5173");
  } else {
    mainWindow.loadFile(path.join(__dirname, "../renderer/index.html"));
  }

  mainWindow.on("closed", () => {
    mainWindow = null;
  });
}

function createTray(): void {
  const icon = nativeImage.createEmpty();
  tray = new Tray(icon);

  const contextMenu = Menu.buildFromTemplate([
    {
      label: "Show/Hide Overlay",
      click: () => {
        toggleOverlay();
      },
    },
    { type: "separator" },
    {
      label: "Quit",
      click: () => {
        app.quit();
      },
    },
  ]);

  tray.setToolTip("Jarvis Overlay");
  tray.setContextMenu(contextMenu);
}

function toggleOverlay(): void {
  if (!mainWindow) return;

  isOverlayVisible = !isOverlayVisible;
  if (isOverlayVisible) {
    mainWindow.show();
  } else {
    mainWindow.hide();
  }
}

function connectToCore(): void {
  coreSocket = new WebSocket(CORE_WS_URL);

  coreSocket.on("open", () => {
    console.log("[Overlay] Connected to core");
    sendToRenderer("core-status", { connected: true });
  });

  coreSocket.on("message", (data) => {
    try {
      const message = JSON.parse(data.toString());
      if (message.type === "overlay") {
        sendToRenderer("overlay-payload", message.payload);
      }
    } catch (error) {
      console.error("[Overlay] Failed to parse message:", error);
    }
  });

  coreSocket.on("close", () => {
    console.log("[Overlay] Disconnected from core");
    sendToRenderer("core-status", { connected: false });
    setTimeout(connectToCore, 5000);
  });

  coreSocket.on("error", (error) => {
    console.error("[Overlay] WebSocket error:", error.message);
  });
}

function sendToRenderer(channel: string, data: unknown): void {
  if (mainWindow?.webContents) {
    mainWindow.webContents.send(channel, data);
  }
}

app.whenReady().then(() => {
  createWindow();
  createTray();
  connectToCore();

  app.on("activate", () => {
    if (BrowserWindow.getAllWindows().length === 0) {
      createWindow();
    }
  });
});

app.on("window-all-closed", () => {
  if (process.platform !== "darwin") {
    app.quit();
  }
});

ipcMain.on("toggle-overlay", () => {
  toggleOverlay();
});
