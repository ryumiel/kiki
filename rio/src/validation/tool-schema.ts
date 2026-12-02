import type { ErrorObject } from "ajv";
import Ajv2020 from "ajv/dist/2020";
import addFormats from "ajv-formats";

const { loadSchema } = require("../../../scripts/contracts/load-schema.js");

export type ToolSchemaValidator = {
  validateRequest: (payload: unknown) => boolean;
  validateResponse: (payload: unknown) => boolean;
  requestErrors: () => string[];
  responseErrors: () => string[];
};

const formatErrors = (errors: ErrorObject[] | null | undefined): string[] =>
  errors?.map((error) => `${error.instancePath} ${error.message}`) ?? [];

export function createContextEventValidator(): (value: unknown) => boolean {
  const ajv = new Ajv2020({ allErrors: true });
  ajv.addFormat(
    "kiki-context-identifier",
    (text: string) => text.length > 0 && Buffer.byteLength(text, "utf8") <= 128,
  );
  ajv.addSchema(loadSchema("cockpit-catalog.schema.json"));
  const schema = loadSchema("context.schema.json");
  const validate = ajv.compile({
    $schema: schema.$schema,
    $defs: schema.$defs,
    $ref: "#/$defs/contextEvent",
  });
  return (value) => validate(value) as boolean;
}

export const createContextSnapshotValidator = (): ((
  value: unknown,
) => boolean) => {
  const ajv = new Ajv2020({ allErrors: true });
  ajv.addFormat(
    "kiki-context-identifier",
    (text: string) => text.length > 0 && Buffer.byteLength(text, "utf8") <= 128,
  );
  ajv.addSchema(loadSchema("cockpit-catalog.schema.json"));
  const validate = ajv.compile(loadSchema("context.schema.json"));
  return (value) => {
    if (!validate(value)) return false;
    const snapshot =
      value as import("../contracts/generated-types").ContextSnapshot;
    return (
      snapshot.binding.core_instance_id ===
        snapshot.lifecycle.core_instance_id &&
      snapshot.binding.generation === snapshot.lifecycle.generation &&
      snapshot.binding.mission_id === snapshot.lifecycle.mission_id &&
      snapshot.binding.player_revision === snapshot.lifecycle.player_revision &&
      snapshot.reference_revision === snapshot.lifecycle.reference_revision &&
      (snapshot.lifecycle.status !== "active" ||
        snapshot.binding.mission_id !== null)
    );
  };
};

export const createToolSchemaValidator = (): ToolSchemaValidator => {
  const ajv = new Ajv2020({ allErrors: true });
  ajv.addFormat(
    "kiki-context-identifier",
    (text: string) => text.length > 0 && Buffer.byteLength(text, "utf8") <= 128,
  );
  addFormats(ajv);
  ajv.addSchema(loadSchema("cockpit-catalog.schema.json"));
  ajv.addSchema(loadSchema("context.schema.json"));
  const requestSchema = loadSchema("tool-request.schema.json");
  const responseSchema = loadSchema("tool-response.schema.json");
  ajv.addSchema(loadSchema("checklist-action.schema.json"));

  const requestValidator = ajv.compile(requestSchema);
  const responseValidator = ajv.compile(responseSchema);

  return {
    validateRequest: (payload) => requestValidator(payload) as boolean,
    validateResponse: (payload) => responseValidator(payload) as boolean,
    requestErrors: () => formatErrors(requestValidator.errors),
    responseErrors: () => formatErrors(responseValidator.errors),
  };
};

/** Core state baseline validation uses the same canonical schema loader. */
export const createStateSchemaValidator = (): ((
  payload: unknown,
) => boolean) => {
  const ajv = new Ajv2020({ allErrors: true });
  ajv.addFormat(
    "kiki-context-identifier",
    (text: string) => text.length > 0 && Buffer.byteLength(text, "utf8") <= 128,
  );
  addFormats(ajv);
  ajv.addSchema(loadSchema("cockpit-catalog.schema.json"));
  ajv.addSchema(loadSchema("context.schema.json"));
  ajv.addSchema(loadSchema("schemas/telemetry-payload.schema.json"));
  const validate = ajv.compile(loadSchema("unified-state.schema.json"));
  return (payload: unknown) => validate(payload) as boolean;
};
