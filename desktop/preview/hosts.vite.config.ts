import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

// Separate graph from the passive preview and from ordinary development URLs.
const root = decodeURIComponent(new URL(".", import.meta.url).pathname).replace(
  /^\/([A-Za-z]:)/,
  "$1",
);
export default defineConfig({
  root,
  plugins: [react()],
  optimizeDeps: { include: ["@tauri-apps/api/mocks"] },
  server: { host: "127.0.0.1", port: 1436, strictPort: true },
  build: { write: false, rollupOptions: { input: `${root}hosts.html` } },
});
