import { defineConfig, mergeConfig } from "vite";
import desktopConfig from "../vite.config";

export default defineConfig(async (environment) =>
  mergeConfig(await desktopConfig(environment), {
    // Discover the E2E-only import before the first page, avoiding a hot reload.
    optimizeDeps: { include: ["@tauri-apps/api/mocks"] },
  }),
);
