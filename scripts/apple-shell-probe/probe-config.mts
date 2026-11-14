import { renameSync, writeFileSync } from "node:fs";
import {
  defineConfig,
  mergeConfig,
} from "../../desktop/node_modules/vite/dist/node/index.js";
import base from "../../desktop/vite.config";
export default defineConfig(async () =>
  mergeConfig(await base(), {
    server: {
      fs: {
        allow: [
          new URL("../../desktop/", import.meta.url).pathname,
          new URL(".", import.meta.url).pathname,
        ],
      },
    },
    plugins: [
      {
        name: "qualification-probe",
        enforce: "pre",
        transform(code, id) {
          if (!id.endsWith("/desktop/src/core/invoke.ts")) return;
          if (!code.includes("return await invoke<T>(command, args);"))
            throw new Error(
              "Qualification IPC hook no longer matches invoke.ts",
            );
          return code.replace(
            "return await invoke<T>(command, args);",
            "return await (window.qualificationInvoke?.(command, args, () => invoke<T>(command, args)) ?? invoke<T>(command, args));",
          );
        },
        transformIndexHtml() {
          return [
            {
              tag: "script",
              attrs: {
                type: "module",
                src: `/@fs${new URL("probe.ts", import.meta.url).pathname}`,
              },
            },
          ];
        },
        configureServer(server) {
          server.middlewares.use("/540-observation", (req, res, next) => {
            if (req.method !== "POST") return next();
            const chunks: Buffer[] = [];
            let size = 0;
            req.on("data", (part: Buffer) => {
              size += part.length;
              if (size <= 8192) chunks.push(part);
            });
            req.on("end", () => {
              if (
                size > 8192 ||
                req.headers.origin !== "http://localhost:1420"
              ) {
                res.writeHead(403).end();
                return;
              }
              const body = Buffer.concat(chunks).toString("utf8");
              let event: { control?: boolean; kind?: string };
              try {
                event = JSON.parse(body);
                if (!event || typeof event !== "object") throw new Error();
              } catch {
                res.writeHead(400).end();
                return;
              }
              console.log(JSON.stringify(event));
              if (event.control) {
                if (!["small", "large", "burst"].includes(event.kind ?? "")) {
                  res.writeHead(400).end();
                  return;
                }
                const path = process.env.KIKI_SHELL_CONTROL;
                if (!path) throw new Error("Missing fixture control path");
                const staging = `${path}.next`;
                writeFileSync(staging, body);
                renameSync(staging, path);
              }
              res.end();
            });
          });
        },
      },
    ],
  }),
);
