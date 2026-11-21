import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

export default defineConfig({
  root: decodeURIComponent(new URL(".", import.meta.url).pathname).replace(
    /^\/([A-Za-z]:)/,
    "$1",
  ),
  plugins: [react()],
  // This entry is for local presentation only, never a distributable application.
  build: { write: false },
  server: { host: "127.0.0.1", port: 1435, strictPort: true },
});
