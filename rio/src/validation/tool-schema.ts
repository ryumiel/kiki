import type { ErrorObject } from "ajv";
import Ajv2020 from "ajv/dist/2020";
import addFormats from "ajv-formats";

const { loadSchema } = require("../../scripts/load-schema");

export type ToolSchemaValidator = {
  validateRequest: (payload: unknown) => boolean;
  validateResponse: (payload: unknown) => boolean;
  requestErrors: () => string[];
  responseErrors: () => string[];
};

const formatErrors = (errors: ErrorObject[] | null | undefined): string[] =>
  errors?.map((error) => `${error.instancePath} ${error.message}`) ?? [];

export const createToolSchemaValidator = (): ToolSchemaValidator => {
  const ajv = new Ajv2020({ allErrors: true });
  addFormats(ajv);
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
  addFormats(ajv);
  ajv.addSchema(loadSchema("schemas/telemetry-payload.schema.json"));
  const validate = ajv.compile(loadSchema("unified-state.schema.json"));
  return (payload: unknown) => validate(payload) as boolean;
};
