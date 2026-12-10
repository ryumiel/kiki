import assert from "node:assert/strict";
import { spawn, spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import { once } from "node:events";
import {
  closeSync,
  mkdirSync,
  mkdtempSync,
  openSync,
  readFileSync,
  statSync,
  writeFileSync,
} from "node:fs";
import http from "node:http";
import net from "node:net";
import { tmpdir } from "node:os";
import { isAbsolute, join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { pathToFileURL } from "node:url";
import { createIntentDefinitionValidator } from "./validate-intent-contracts.mjs";

async function allocatePorts() {
  const listeners = [];
  try {
    for (let n = 0; n < 3; n++) {
      const server = net.createServer();
      listeners.push(server);
      server.listen(0, "127.0.0.1");
      await once(server, "listening");
    }
    return listeners.map((server) => server.address().port);
  } finally {
    await Promise.all(
      listeners.map((server) => new Promise((done) => server.close(done))),
    );
  }
}

function requestStatus(port, resource, token) {
  return new Promise((done, reject) => {
    const request = http.get(
      {
        hostname: "127.0.0.1",
        port,
        path: resource,
        headers: token ? { Authorization: `Bearer ${token}` } : {},
        timeout: 500,
      },
      (response) => {
        let body = "";
        response.on("data", (chunk) => {
          body += chunk;
        });
        response.on("error", reject);
        response.on("end", () => {
          try {
            done({ status: response.statusCode, body });
          } catch (error) {
            reject(error);
          }
        });
      },
    );
    request.on("timeout", () => request.destroy(new Error("health timeout")));
    request.on("error", reject);
  });
}

function groupAlive(pid) {
  try {
    process.kill(-pid, 0);
    return true;
  } catch (error) {
    if (error.code === "ESRCH") return false;
    throw error;
  }
}

export async function nativeSmoke({
  name,
  executable,
  args = [],
  diagnostics,
  workspace,
  appTerminator,
  timeoutMs = 30_000,
}) {
  assert(
    typeof workspace === "string" && isAbsolute(workspace),
    "An explicit absolute checkout workspace is required",
  );
  let resourceContext = workspace;
  try {
    assert(statSync(workspace).isDirectory());
    resourceContext = "kiki-rio";
    assert(statSync(join(workspace, "kiki-rio")).isDirectory());
    // Match the checked-out catalog inputs used by RuntimeWiring's speech stage.
    const resources = [
      "_grammar_tokens.json",
      "_recipient_map.json",
      ...[
        "atc",
        "awacs",
        "carrier",
        "flight",
        "groundcrew",
        "jtac",
        "tanker",
      ].map((name) => `common/${name}.json`),
      "f-14/jester.json",
    ];
    const schema = JSON.parse(
      readFileSync(
        new URL("../contracts/intent-definition.schema.json", import.meta.url),
        "utf8",
      ),
    );
    const validateCatalog = createIntentDefinitionValidator(schema);
    const recipientClasses = new Set(schema.properties.recipient_class.enum);
    for (const resource of resources) {
      resourceContext = resource;
      // Preserve numeric lexemes: JSON.parse otherwise rounds u64 boundaries and
      // erases the integer/float distinction required by serde's unsigned types.
      const numericSources = new WeakMap();
      const doc = JSON.parse(
        readFileSync(join(workspace, "contracts/intents", resource), "utf8"),
        function (key, value, context) {
          if (typeof value === "number") {
            const fields = numericSources.get(this) ?? new Map();
            fields.set(key, context.source);
            numericSources.set(this, fields);
          }
          return value;
        },
      );
      assert(
        doc && typeof doc === "object" && !Array.isArray(doc),
        "Expected an object",
      );
      if (resource === "_grammar_tokens.json") {
        // GrammarTokens in kiki-speech/src/grammar.rs denies unknown fields.
        const fields = [
          "cue_words",
          "slot_introducers",
          "number_words",
          "recipient_role_tokens",
          "recipient_nickname_tokens",
          "known_callsigns",
        ];
        assert(
          Object.keys(doc).length === fields.length &&
            fields.every((field) => Object.hasOwn(doc, field)),
          "Expected exactly the GrammarTokens fields",
        );
        for (const field of fields)
          assert(
            Array.isArray(doc[field]) &&
              doc[field].every((token) => typeof token === "string"),
            `${field} must be a string array`,
          );
      } else if (resource === "_recipient_map.json") {
        // RecipientMapFile in kiki-speech/src/recipient_resolver.rs contains
        // four maps of the RecipientClass variants also declared by the schema.
        const fields = [
          "callsigns",
          "role_tokens",
          "nickname_tokens",
          "class_keywords",
        ];
        assert(
          Object.keys(doc).length === fields.length &&
            fields.every((field) => Object.hasOwn(doc, field)),
          "Expected exactly the RecipientMapFile fields",
        );
        for (const field of fields) {
          const values = doc[field];
          assert(
            values && typeof values === "object" && !Array.isArray(values),
            `${field} must be a recipient map`,
          );
          assert(
            Object.values(values).every((value) => recipientClasses.has(value)),
            `${field} must contain RecipientClass values`,
          );
        }
      } else {
        const findings = validateCatalog(doc);
        assert.equal(findings.length, 0, findings.join("; "));
        // RawIntentEntry and DirectCommand in kiki-core/src/intents/catalog.rs
        // require unsigned integer kinds; the shared validator checks the rest,
        // including DirectCommand.value's finite f64 shape.
        const requireUnsigned = (owner, field, maximum) => {
          const source = numericSources.get(owner)?.get(field);
          assert(
            typeof source === "string" &&
              /^(0|[1-9][0-9]*)$/.test(source) &&
              BigInt(source) <= maximum,
            `${field} must be an unsigned integer no greater than ${maximum}`,
          );
        };
        for (const intent of doc.intents) {
          for (const [field, maximum] of [
            ["cooldown_seconds", 0xffffffffffffffffn],
            ["vaicom_message_id", 0xffffffffn],
          ])
            if (Object.hasOwn(intent, field))
              requireUnsigned(intent, field, maximum);
          if (intent.direct_command)
            for (const field of ["device", "command"])
              requireUnsigned(intent.direct_command, field, 0xffffffffn);
          for (const field of ["sequence", "key_sequence"])
            for (let index = 0; index < (intent[field]?.length ?? 0); index++)
              requireUnsigned(intent[field], String(index), 255n);
        }
      }
    }
  } catch (cause) {
    throw new Error(
      `Invalid checkout workspace or required runtime resource ${resourceContext}: ${cause.message}`,
      {
        cause,
      },
    );
  }
  const allocation = mkdtempSync(join(tmpdir(), "kiki-apple-smoke-"));
  const data = join(allocation, "data");
  mkdirSync(data);
  const [controlPort, statePort, audioPort] = await allocatePorts();
  const env = {
    PATH: process.env.PATH,
    HOME: allocation,
    TMPDIR: process.env.TMPDIR ?? tmpdir(),
    KIKI_DATA_DIR: data,
    KIKI_IPC_TOKEN: randomBytes(32).toString("hex"),
    CORE_BIND_ADDR: "127.0.0.1",
    CORE_WS_PORT: String(controlPort),
    CORE_HTTP_PORT: String(statePort),
    CORE_AUDIO_WS_PORT: String(audioPort),
    RUST_LOG: "info",
    KIKI_DISABLE_JOYSTICK_LISTENER: "1",
  };
  const stdout = openSync(join(diagnostics, `${name}.stdout.log`), "wx");
  const stderr = openSync(join(diagnostics, `${name}.stderr.log`), "wx");
  const child = spawn(executable, args, {
    cwd: workspace,
    env,
    detached: true,
    stdio: ["ignore", stdout, stderr],
  });
  closeSync(stdout);
  closeSync(stderr);
  let exit;
  let spawnError;
  const onError = (error) => {
    spawnError = error;
  };
  const onExit = (code, signal) => {
    exit = { code, signal };
  };
  child.once("error", onError);
  child.once("exit", onExit);
  const record = {
    name,
    executable,
    allocation,
    pid: child.pid,
    endpoints: { controlPort, statePort, audioPort },
    startedAt: new Date().toISOString(),
  };
  let cancellation;
  const cancel = (signal) => {
    cancellation = signal;
  };
  const onInt = () => cancel("SIGINT");
  const onTerm = () => cancel("SIGTERM");
  process.on("SIGINT", onInt);
  process.on("SIGTERM", onTerm);
  const check = () => {
    if (spawnError) throw spawnError;
    assert(!cancellation, `Smoke cancelled: ${cancellation}`);
    assert(!exit, `Early exit before readiness: ${JSON.stringify(exit)}`);
  };
  const failures = [];
  try {
    writeFileSync(
      join(diagnostics, `${name}.json`),
      JSON.stringify(record, null, 2),
    );
    const deadline = Date.now() + timeoutMs;
    for (;;) {
      check();
      assert(
        Date.now() < deadline,
        "Native application health readiness timed out",
      );
      try {
        const health = await requestStatus(statePort, "/health");
        assert.equal(health.status, 200);
        record.health = JSON.parse(health.body);
        assert.equal(record.health.status, "ok");
        assert.equal(typeof record.health.uptime_seconds, "number");
        assert.equal(
          (await requestStatus(statePort, "/v1/state")).status,
          401,
          "Native runtime must reject unauthenticated state",
        );
        assert.equal(
          (await requestStatus(statePort, "/v1/state", env.KIKI_IPC_TOKEN))
            .status,
          200,
          "Readiness must belong to this attempt's token",
        );
        record.authenticatedReadiness = true;
        break;
      } catch (error) {
        if (error.code !== "ECONNREFUSED" && error.message !== "health timeout")
          throw error;
        await delay(50);
      }
    }
    check();
    if (appTerminator) {
      const result = spawnSync(appTerminator, [String(child.pid), executable], {
        encoding: "utf8",
        timeout: 5_000,
      });
      writeFileSync(
        join(diagnostics, `${name}.termination.log`),
        `${result.stdout ?? ""}${result.stderr ?? ""}`,
      );
      assert(
        !result.error && result.status === 0,
        "Normal AppKit termination failed",
      );
    } else child.kill("SIGINT");
    const stopped = Date.now() + 10_000;
    while (!exit && Date.now() < stopped && !cancellation) await delay(50);
    assert(!cancellation, "Smoke cancelled during cleanup");
    assert.deepEqual(
      exit,
      { code: 0, signal: null },
      "Native app did not exit normally",
    );
    const quiescent = Date.now() + 3_000;
    while (groupAlive(child.pid) && Date.now() < quiescent) await delay(25);
    assert(
      !groupAlive(child.pid),
      "Owned descendants remain after native shutdown",
    );
  } catch (error) {
    failures.push(error);
    record.operationError = error.stack ?? String(error);
  } finally {
    try {
      if (child.pid && groupAlive(child.pid)) {
        process.kill(-child.pid, "SIGKILL");
        const deadline = Date.now() + 3_000;
        // Observe our child's reap before probing: an exited leader still needs
        // a separate group-absence verdict, but must not remain a zombie here.
        while (!exit && !spawnError && Date.now() < deadline) await delay(25);
        while (groupAlive(child.pid) && Date.now() < deadline) await delay(25);
        assert(
          !groupAlive(child.pid),
          "Cannot prove owned process group cleanup",
        );
      }
      record.cleanup =
        "Owned process group absent; private data retained for diagnostics";
    } catch (error) {
      failures.push(error);
      record.cleanupError = error.stack ?? String(error);
      record.cleanup = "Owned process group absence unproved";
    } finally {
      // A failed spawn reports asynchronously, including when the initial write
      // failed first. Keep our error observer until that notification arrives.
      if (!child.pid && !spawnError) await delay(0);
      process.off("SIGINT", onInt);
      process.off("SIGTERM", onTerm);
      child.off("error", onError);
      child.off("exit", onExit);
      record.exit = exit ?? null;
      record.finishedAt = new Date().toISOString();
      record.success = failures.length === 0;
      try {
        writeFileSync(
          join(diagnostics, `${name}.json`),
          JSON.stringify(record, null, 2),
        );
      } catch (error) {
        failures.push(error);
        record.success = false;
      }
    }
  }
  if (failures.length === 1) throw failures[0];
  if (failures.length > 1)
    throw new AggregateError(
      failures,
      failures.map((error) => error.message).join("; "),
    );
  return record;
}

async function main() {
  assert.equal(process.platform, "darwin");
  assert.equal(process.arch, "arm64");
  const [target, diagnostics, workspace] = process.argv
    .slice(2)
    .map((path) => resolve(path));
  assert(target && diagnostics && workspace);
  const records = [];
  for (const name of ["kiki-cli", "kiki-headless"])
    records.push(
      await nativeSmoke({
        name,
        executable: join(target, name),
        diagnostics,
        workspace,
      }),
    );
  const app = join(target, "bundle/macos/Kiki.app/Contents");
  const identity = spawnSync(
    "/usr/libexec/PlistBuddy",
    ["-c", "Print:CFBundleExecutable", join(app, "Info.plist")],
    { encoding: "utf8" },
  );
  assert.equal(
    identity.status,
    0,
    "Cannot read packaged app executable identity",
  );
  const binary = identity.stdout.trim();
  assert(
    binary && !/[\\/]/.test(binary) && !binary.includes(".."),
    "Invalid app executable identity",
  );
  records.push(
    await nativeSmoke({
      name: "macos-app",
      executable: join(app, "MacOS", binary),
      diagnostics,
      workspace,
      appTerminator: join(diagnostics, "app-terminate"),
    }),
  );
  console.log(JSON.stringify(records));
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(resolve(process.argv[1])).href
)
  await main();
