import react from "@vitejs/plugin-react";
import { defineConfig } from "vite";

// @ts-expect-error process is a nodejs global
const host = process.env.TAURI_DEV_HOST;

// Test-only overrides leave the ordinary Tauri development defaults intact.
function qualificationPort(name: string): number | undefined {
  // @ts-expect-error process is a nodejs global
  const value = process.env[name];
  if (value === undefined) return undefined;
  const port = Number(value);
  if (!Number.isInteger(port) || port < 1 || port > 65535)
    throw new Error(`Invalid ${name}`);
  return port;
}
const frontendPort = qualificationPort("KIKI_E2E_FRONTEND_PORT");
const hmrPort = qualificationPort("KIKI_E2E_HMR_PORT");

// https://vite.dev/config/
export default defineConfig(async () => ({
  plugins: [
    react(),
    {
      name: "exclude-settings-preview",
      configureServer(server) {
        server.middlewares.use((req, res, next) => {
          let path: string;
          try {
            path = decodeURIComponent(req.url?.split("?")[0] ?? "").replaceAll(
              "\\",
              "/",
            );
          } catch {
            res.statusCode = 400;
            res.end();
            return;
          }
          if (/(?:^|\/)(?:preview|test-support)(?:\/|$)/i.test(path)) {
            res.statusCode = 404;
            res.end(
              "Development preview is available only through its separate entry.",
            );
            return;
          }
          next();
        });
      },
      generateBundle(_options, bundle) {
        const modules = Array.from(this.getModuleIds(), (id) =>
          id.replace(/\\/g, "/"),
        );
        for (const id of modules) {
          if (/(?:^|\/)(?:preview|test-support)\//.test(id)) {
            this.error("Preview module reached the production graph: " + id);
          }
        }
        for (const path of [
          "/src/components/settings/RuntimeSettingsView.tsx",
          "/src/components/DcsObservationScreen.tsx",
        ]) {
          if (!modules.some((id) => id.endsWith(path))) {
            this.error(
              "Product screen missing from the production graph: " + path,
            );
          }
        }
        const entries = [];
        for (const output of Object.values(bundle)) {
          if (output.type === "chunk" && output.isEntry)
            entries.push(output.name);
          if (/preview|scenario|fake/i.test(output.fileName)) {
            this.error(
              "Preview output in the production bundle: " + output.fileName,
            );
          }
        }
        if (entries.length !== 1 || entries[0] !== "index") {
          this.error(
            "Expected only the index entry, got: " + entries.join(", "),
          );
        }
      },
    },
  ],

  test: {
    exclude: ["e2e/specs/**", "node_modules/**"],
    environment: "jsdom",
  },

  clearScreen: false,
  // 2. tauri expects a fixed port, fail if that port is not available
  server: {
    port: frontendPort ?? 1420,
    strictPort: true,
    host: frontendPort ? "127.0.0.1" : host || false,
    hmr: hmrPort
      ? {
          protocol: "ws",
          host: "127.0.0.1",
          port: hmrPort,
          clientPort: hmrPort,
        }
      : host
        ? {
            protocol: "ws",
            host,
            port: 1421,
          }
        : undefined,
    watch: {
      // 3. tell Vite to ignore watching Tauri build artifacts
      ignored: ["**/target/**"],
    },
  },
}));
