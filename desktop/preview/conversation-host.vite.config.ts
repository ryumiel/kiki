import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

const path = (name: string) =>
  decodeURIComponent(new URL(name, import.meta.url).pathname).replace(
    /^\/([A-Za-z]:)/,
    "$1",
  );
export default defineConfig({
  root: path("."),
  plugins: [react()],
  resolve: {
    alias: ["core", "window", "webviewWindow", "event"].map((name) => ({
      find: `@tauri-apps/api/${name}`,
      replacement: path("../test-support/conversationTransport.ts"),
    })),
  },
  build: {
    write: false,
    rollupOptions: { input: path("conversation-host.html") },
  },
  server: { host: "127.0.0.1", port: 1439, strictPort: true },
});
