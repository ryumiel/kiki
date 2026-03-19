import fs from "node:fs";
import path from "node:path";
import { compile } from "json-schema-to-typescript";

/**
 * Generate TypeScript interfaces from contract JSON schemas using
 * json-schema-to-typescript with AJV-style pre-resolution of URN $ref.
 *
 * @param {string} rootDir - Absolute path to the repository root.
 */
export async function generateTypes(rootDir) {
  const contractsDir = path.join(rootDir, "contracts");

  // ---------------------------------------------------------------------------
  // 1. Load all schemas that have $id fields into a URN map
  // ---------------------------------------------------------------------------
  const urnSchemaFiles = [
    path.join(contractsDir, "schemas", "telemetry-payload.schema.json"),
    path.join(contractsDir, "schemas", "state-comms-payload.schema.json"),
    path.join(contractsDir, "schemas", "state-delta-payload.schema.json"),
    path.join(contractsDir, "schemas", "callability-entry.schema.json"),
    path.join(contractsDir, "dcs-bios-delta.schema.json"),
  ];

  /** @type {Map<string, object>} */
  const urnMap = new Map();
  for (const file of urnSchemaFiles) {
    const schema = JSON.parse(fs.readFileSync(file, "utf8"));
    if (schema.$id) {
      urnMap.set(schema.$id, schema);
    }
  }

  // ---------------------------------------------------------------------------
  // 2. $ref resolution helpers
  // ---------------------------------------------------------------------------

  function resolvePointer(obj, pointer) {
    const parts = pointer.split("/").filter(Boolean);
    let current = obj;
    for (const part of parts) {
      if (current == null || typeof current !== "object") {
        throw new Error(
          `Cannot navigate pointer /${parts.join("/")} — hit non-object at "${part}"`,
        );
      }
      current = current[part];
    }
    return current;
  }

  /**
   * Fully resolve ALL $ref (both URN and local) in a schema node.
   * Used when inlining external schemas whose $defs won't be in scope.
   */
  function fullyResolve(node, rootSchema, visited = new Set()) {
    if (node == null || typeof node !== "object") return node;
    if (Array.isArray(node))
      return node.map((item) => fullyResolve(item, rootSchema, visited));

    if (typeof node.$ref === "string") {
      const ref = node.$ref;

      if (ref.startsWith("#")) {
        const key = `local:${ref}`;
        if (visited.has(key)) throw new Error(`Circular local $ref: ${ref}`);
        const nv = new Set(visited);
        nv.add(key);
        const resolved = resolvePointer(rootSchema, ref.slice(1));
        return fullyResolve(structuredClone(resolved), rootSchema, nv);
      }

      const [baseUrn, fragment] = ref.split("#");
      if (!urnMap.has(baseUrn)) throw new Error(`Unresolved URN $ref: ${ref}`);
      const key = `urn:${ref}`;
      if (visited.has(key)) throw new Error(`Circular $ref: ${ref}`);
      const nv = new Set(visited);
      nv.add(key);
      const ext = urnMap.get(baseUrn);
      const resolved = fragment ? resolvePointer(ext, fragment) : ext;
      return fullyResolve(structuredClone(resolved), ext, nv);
    }

    const result = {};
    for (const [key, value] of Object.entries(node)) {
      if (key === "$id") continue;
      result[key] = fullyResolve(value, rootSchema, visited);
    }
    return result;
  }

  /**
   * Resolve only URN $ref nodes. Local #/ refs are preserved so JSTS
   * can produce named types from $defs.
   */
  function resolveUrnRefs(node) {
    if (node == null || typeof node !== "object") return node;
    if (Array.isArray(node)) return node.map(resolveUrnRefs);

    if (typeof node.$ref === "string" && !node.$ref.startsWith("#")) {
      const ref = node.$ref;
      const [baseUrn, fragment] = ref.split("#");
      if (!urnMap.has(baseUrn)) throw new Error(`Unresolved URN $ref: ${ref}`);
      const ext = urnMap.get(baseUrn);
      const resolved = fragment ? resolvePointer(ext, fragment) : ext;
      // Fully resolve the external schema (its local refs won't be in scope)
      return fullyResolve(structuredClone(resolved), ext, new Set());
    }

    const result = {};
    for (const [key, value] of Object.entries(node)) {
      if (key === "$id") continue;
      result[key] = resolveUrnRefs(value);
    }
    return result;
  }

  // ---------------------------------------------------------------------------
  // 3. Schema generation list
  //
  // Order matters: earlier schemas' types win during deduplication.
  // stream-frame is first because it generates the most named sub-types
  // (TelemetryFrame, StateFrame, EventFrame, StatusFrame, plus inlined
  //  TelemetryPayload, StateDeltaPayload, DcsBiosDelta, StateCommsPayload).
  // ---------------------------------------------------------------------------

  const schemasToGenerate = [
    {
      file: path.join(contractsDir, "stream-frame.schema.json"),
      title: "StreamFrame",
    },
    {
      file: path.join(contractsDir, "unified-state.schema.json"),
      title: "UnifiedState",
    },
    {
      file: path.join(contractsDir, "dcs-bios-delta.schema.json"),
      title: "DcsBiosDelta",
    },
    {
      file: path.join(contractsDir, "schemas", "callability-entry.schema.json"),
      title: "CallabilityEntry",
    },
    {
      file: path.join(contractsDir, "capability-snapshot.schema.json"),
      title: "CapabilitySnapshot",
    },
    {
      file: path.join(contractsDir, "capability-delta.schema.json"),
      title: "CapabilityDelta",
    },
    {
      file: path.join(contractsDir, "capability-request.schema.json"),
      title: "CapabilityRequest",
    },
  ];

  const jstsOptions = {
    bannerComment: "",
    additionalProperties: false,
    strictIndexSignatures: true,
    unreachableDefinitions: true,
  };

  // ---------------------------------------------------------------------------
  // 4. Generate types from each schema
  // ---------------------------------------------------------------------------
  const generatedBlocks = [];

  for (const { file, title } of schemasToGenerate) {
    const raw = JSON.parse(fs.readFileSync(file, "utf8"));
    const resolved = resolveUrnRefs(raw);

    if (title) {
      resolved.title = title;
    }

    const ts = await compile(resolved, title, jstsOptions);
    generatedBlocks.push(ts.trim());
  }

  // ---------------------------------------------------------------------------
  // 5. Post-process: combine, rename, deduplicate
  // ---------------------------------------------------------------------------
  let combined = generatedBlocks.join("\n\n");

  // Rename map: JSTS-generated name -> desired name
  const renameMap = [
    ["SnapshotKinematics", "KinematicsState"],
    ["SnapshotFlightControls", "FlightControlsState"],
    ["SnapshotArmament", "ArmamentState"],
    ["SnapshotWarnings", "WarningsState"],
    ["Op", "DcsBiosDeltaOp"],
  ];

  // Types to remove entirely (JSTS artifacts from unreachableDefinitions)
  const typesToRemove = new Set(["CallabilityEntry1", "GearState1"]);

  for (const [from, to] of renameMap) {
    if (from !== to) {
      combined = combined.replace(new RegExp(`\\b${from}\\b`, "g"), to);
    }
  }

  // Deduplicate: keep only the first export of each type name.
  // We track brace depth to correctly skip multi-line blocks.
  const seenExports = new Set();
  const lines = combined.split("\n");
  const dedupedLines = [];
  let skipBlock = false;
  let braceDepth = 0;

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];

    if (skipBlock) {
      for (const ch of line) {
        if (ch === "{") braceDepth++;
        if (ch === "}") braceDepth--;
      }
      if (braceDepth <= 0) skipBlock = false;
      continue;
    }

    const exportMatch = line.match(/^export (?:interface|type) (\w+)/);
    if (exportMatch) {
      const name = exportMatch[1];
      if (seenExports.has(name) || typesToRemove.has(name)) {
        // Remove any immediately preceding JSDoc block from output
        while (dedupedLines.length > 0) {
          const last = dedupedLines[dedupedLines.length - 1];
          if (last.trim() === "") {
            dedupedLines.pop();
            continue;
          }
          if (last.trimStart().startsWith("*/")) {
            // Walk backwards through the JSDoc block
            dedupedLines.pop();
            while (dedupedLines.length > 0) {
              const jl = dedupedLines.pop();
              if (jl.trimStart().startsWith("/**")) break;
            }
            break;
          }
          break;
        }
        // Determine if this is a multi-line block or single-line type alias
        braceDepth = 0;
        for (const ch of line) {
          if (ch === "{") braceDepth++;
          if (ch === "}") braceDepth--;
        }
        if (braceDepth > 0) {
          skipBlock = true;
        }
        // Also skip single-line type aliases (type X = ...; on one line)
        // and multi-line type aliases (type X =\n  | ...; spanning lines until ;)
        if (braceDepth === 0) {
          // Check if it's a multi-line type alias (no { but doesn't end with ;)
          if (!line.trimEnd().endsWith(";")) {
            // Skip lines until we find one ending with ;
            skipBlock = true;
            // Override braceDepth tracking — use semicolon detection
            while (i + 1 < lines.length) {
              i++;
              if (lines[i].trimEnd().endsWith(";")) break;
            }
            skipBlock = false;
          }
        }
        continue;
      }
      seenExports.add(name);
    }

    dedupedLines.push(line);
  }

  combined = dedupedLines.join("\n");

  // Clean up multiple consecutive blank lines
  combined = combined.replace(/\n{3,}/g, "\n\n");

  // ---------------------------------------------------------------------------
  // 5b. Add type aliases for inline schema types not produced as named exports
  // ---------------------------------------------------------------------------
  const additionalTypes = [];

  function addIfMissing(name, definition) {
    if (!seenExports.has(name)) {
      console.warn(
        `Warning: type "${name}" not generated by JSTS, using hardcoded fallback`,
      );
      additionalTypes.push(definition);
      seenExports.add(name);
    }
  }

  addIfMissing(
    "SnapshotState",
    "export interface SnapshotState {\n  kinematics: KinematicsState;\n  phase: string;\n  phase_confidence: number;\n}",
  );

  addIfMissing(
    "EngineState",
    "export interface EngineState {\n  left?: EngineData;\n  right?: EngineData;\n}",
  );

  addIfMissing(
    "EngineData",
    "export interface EngineData {\n  rpm_pct?: number | null;\n  tit_c?: number | null;\n  ff_kgs?: number | null;\n  rpm_indicated?: number | null;\n  tit_indicated?: number | null;\n  nozzle_pos?: number | null;\n  afterburner_zone?: number | null;\n  afterburner_l?: boolean | null;\n  afterburner_r?: boolean | null;\n}",
  );

  addIfMissing(
    "FuelState",
    "export interface FuelState {\n  total_lbs?: number | null;\n  internal_kg?: number | null;\n  external_kg?: number | null;\n  bingo_lbs?: number | null;\n  warn_bingo?: boolean | null;\n  warn_fuel_low_l?: boolean | null;\n  warn_fuel_low_r?: boolean | null;\n}",
  );

  addIfMissing(
    "SystemsState",
    "export interface SystemsState {\n  hyd_press_comb?: number | null;\n  hyd_press_fly?: number | null;\n  gen_l_sw?: boolean | null;\n  gen_r_sw?: boolean | null;\n  emerg_gen_sw?: boolean | null;\n  afcs_pitch?: boolean | null;\n  afcs_roll?: boolean | null;\n  master_caution?: boolean | null;\n  master_arm?: boolean | null;\n  gun_rate_high?: boolean | null;\n  gun_rate_low?: boolean | null;\n}",
  );

  addIfMissing(
    "IdentityState",
    "export interface IdentityState {\n  aircraft_type?: string | null;\n  pilot_name?: string | null;\n  mission_start_s?: number | null;\n}",
  );

  addIfMissing(
    "WeaponStation",
    "export interface WeaponStation {\n  index: number;\n  count: number;\n  weapon_name?: string | null;\n}",
  );

  addIfMissing(
    "SourceEpoch",
    "export interface SourceEpoch {\n  dcsBios: number;\n  vaicom: number;\n  dcsLua: number;\n}",
  );

  addIfMissing(
    "FlightPhaseName",
    'export type FlightPhaseName =\n  | "startup"\n  | "taxi"\n  | "takeoff"\n  | "enroute"\n  | "bfm"\n  | "refuel"\n  | "approach"\n  | "landing"\n  | "shutdown";',
  );

  addIfMissing(
    "TelemetryPhase",
    "export interface TelemetryPhase {\n  name: FlightPhaseName;\n  confidence: number;\n}",
  );

  addIfMissing(
    "NonNullPowerState",
    'export type NonNullPowerState = "unknown" | "unpowered" | "running";',
  );

  addIfMissing(
    "PowerState",
    "export type PowerState = NonNullPowerState | null;",
  );

  addIfMissing(
    "DeltaChecksum",
    "export interface DeltaChecksum {\n  algo: string;\n  value: string;\n}",
  );

  addIfMissing(
    "StatusKind",
    'export type StatusKind =\n  | "resync_required"\n  | "source_connected"\n  | "source_stale"\n  | "source_epoch_changed";',
  );

  addIfMissing(
    "StateCommsFrame",
    "export type StateCommsFrame = StateFrame & {\n  payload: StateCommsPayload;\n};",
  );

  addIfMissing(
    "StateDeltaFrame",
    "export type StateDeltaFrame = StateFrame & {\n  payload: StateDeltaPayload;\n};",
  );

  if (additionalTypes.length > 0) {
    combined += `\n\n${additionalTypes.join("\n\n")}`;
  }

  // Add banner
  const banner =
    "/* This file is auto-generated by scripts/codegen/generate-types.js. Do not edit. */";
  const output = `${banner}\n\n${combined.trim()}\n`;

  // ---------------------------------------------------------------------------
  // 6. Write output
  // ---------------------------------------------------------------------------
  const outDir = path.join(rootDir, "rio", "src", "contracts");
  fs.mkdirSync(outDir, { recursive: true });
  fs.writeFileSync(path.join(outDir, "generated-types.ts"), output);
}
