import fs from "node:fs";
import path from "node:path";
import { compile } from "json-schema-to-typescript";

/**
 * Generate TypeScript interfaces from contract JSON schemas using
 * json-schema-to-typescript with AJV-style pre-resolution of URN $ref.
 *
 * @param {string} rootDir - Read-only authoritative input root.
 * @param {string} outputRoot - Destination root (private staging for checks).
 */
export async function generateTypes(rootDir, outputRoot = rootDir) {
  const contractsDir = path.join(rootDir, "contracts");

  // ---------------------------------------------------------------------------
  // 1. Load all schemas that have $id fields into a URN map
  // ---------------------------------------------------------------------------
  const urnSchemaFiles = [
    path.join(contractsDir, "context.schema.json"),
    path.join(contractsDir, "cockpit-catalog.schema.json"),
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
      if (!(part in current)) {
        throw new Error(
          `Cannot navigate pointer /${parts.join("/")} — property "${part}" does not exist`,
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
      file: path.join(contractsDir, "context.schema.json"),
      title: "ContextSnapshot",
    },
    {
      file: path.join(contractsDir, "cockpit-catalog.schema.json"),
      title: "CockpitCatalogPage",
    },
    {
      file: path.join(contractsDir, "checklist-action.schema.json"),
      title: "ChecklistAction",
    },
    {
      file: path.join(contractsDir, "stream-frame.schema.json"),
      title: "StreamFrame",
    },
    {
      file: path.join(contractsDir, "unified-state.schema.json"),
      title: "UnifiedState",
    },
    {
      file: path.join(contractsDir, "schemas", "telemetry-payload.schema.json"),
      title: "TelemetryPayload",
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

  const nativeSchema = JSON.parse(
    fs.readFileSync(
      path.join(contractsDir, "native-client.schema.json"),
      "utf8",
    ),
  );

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
    if (
      title === "UnifiedState" &&
      raw.properties?.context?.$ref === "urn:kiki:context#/$defs/snapshot"
    ) {
      // Reuse the named owner instead of creating a second tuple-expanded
      // projection of the same bounded snapshot contract.
      resolved.properties.context = { tsType: "ContextSnapshot" };
    }

    if (title) {
      resolved.title = title;
    }

    // Shared context envelopes contain several bounded result families. Their
    // runtime schemas enforce caps; tuple unions obscure the reusable TS types.
    const options =
      title === "ContextSnapshot"
        ? { ...jstsOptions, ignoreMinAndMaxItems: true }
        : jstsOptions;
    const ts = await compile(resolved, title, options);
    generatedBlocks.push(ts.trim());
  }

  // JSTS drops object fields when allOf contains validation-only conditionals.
  // Preserve the base shape and expand finite enum conditions from the owner.
  // Numeric bounds and null-dependent invariants remain codec assertions.
  function nativeTypeShape(node) {
    if (node == null || typeof node !== "object") return node;
    if (Array.isArray(node)) return node.map(nativeTypeShape);
    const { allOf, ...base } = node;
    if (allOf) {
      if (!allOf.every((rule) => rule.if && rule.then))
        throw new Error("Unsupported native type projection");
      const conditional = allOf.find((rule) => {
        const conditions = Object.entries(rule.if.properties ?? {});
        if (conditions.length !== 1 || !rule.else) return false;
        const [key, condition] = conditions[0];
        return (
          Object.hasOwn(condition, "const") && base.properties?.[key]?.enum
        );
      });
      if (conditional) {
        const [[key, condition]] = Object.entries(conditional.if.properties);
        return {
          oneOf: base.properties[key].enum.map((value) => {
            const branch =
              value === condition.const ? conditional.then : conditional.else;
            const properties = structuredClone(base.properties);
            for (const [name, constraint] of Object.entries(branch.properties))
              properties[name] = { ...properties[name], ...constraint };
            properties[key] = { const: value };
            return nativeTypeShape({ ...base, properties });
          }),
        };
      }
    }
    return Object.fromEntries(
      Object.entries(base).map(([key, value]) => [key, nativeTypeShape(value)]),
    );
  }

  for (const [direction, title] of [
    ["client", "NativeClientMessage"],
    ["server", "NativeServerMessage"],
  ]) {
    const resolved = nativeTypeShape(
      fullyResolve(nativeSchema.definitions[direction], nativeSchema),
    );
    resolved.title = title;
    generatedBlocks.push((await compile(resolved, title, jstsOptions)).trim());
  }

  // ---------------------------------------------------------------------------
  // 5. Post-process: combine, rename, deduplicate
  // ---------------------------------------------------------------------------
  let combined = generatedBlocks.join("\n\n");

  // Rename map: JSTS-generated name -> desired name
  const renameMap = [["Op", "DcsBiosDeltaOp"]];

  // Types to remove entirely (JSTS artifacts from unreachableDefinitions)
  const typesToRemove = new Set(["CallabilityEntry1"]);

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
  // 5b. Structural type supplements
  //
  // These types cannot be expressed as standalone named exports by JSTS due to
  // JSON Schema / codegen limitations. They are declared explicitly here — not
  // as fallbacks but as intentional supplements derived from schema semantics.
  // ---------------------------------------------------------------------------

  /** @type {Array<{ name: string; definition: string; reason: string }>} */
  const structuralSupplements = [
    {
      name: "PowerState",
      definition: "export type PowerState = NonNullPowerState | null;",
      reason:
        "oneOf [ref, null] produces an anonymous union — JSTS cannot name it",
    },
    {
      name: "StateCommsFrame",
      definition:
        "export type StateCommsFrame = StateFrame & {\n  payload: StateCommsPayload;\n};",
      reason:
        "discriminated union variant — JSTS does not produce named intersection types",
    },
    {
      name: "StateDeltaFrame",
      definition:
        "export type StateDeltaFrame = StateFrame & {\n  payload: StateDeltaPayload;\n};",
      reason:
        "discriminated union variant — JSTS does not produce named intersection types",
    },
  ];

  const supplementLines = [];
  for (const { name, definition } of structuralSupplements) {
    if (!seenExports.has(name)) {
      supplementLines.push(definition);
      seenExports.add(name);
    }
  }
  if (supplementLines.length > 0) {
    combined += `\n\n${supplementLines.join("\n\n")}`;
  }

  // Add banner
  const banner =
    "/* This file is auto-generated by scripts/codegen/generate-types.js. Do not edit. */";
  const output = `${banner}\n\n${combined.trim()}\n`;

  // ---------------------------------------------------------------------------
  // 6. Write output (rio + desktop)
  // ---------------------------------------------------------------------------
  const outputTargets = [
    path.join(outputRoot, "rio", "src", "contracts"),
    path.join(outputRoot, "desktop", "src", "contracts"),
  ];
  for (const outDir of outputTargets) {
    fs.mkdirSync(outDir, { recursive: true });
    fs.writeFileSync(path.join(outDir, "generated-types.ts"), output);
  }
}
