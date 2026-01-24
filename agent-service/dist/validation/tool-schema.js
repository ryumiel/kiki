"use strict";
var __importDefault = (this && this.__importDefault) || function (mod) {
    return (mod && mod.__esModule) ? mod : { "default": mod };
};
Object.defineProperty(exports, "__esModule", { value: true });
exports.createToolSchemaValidator = void 0;
const _2020_1 = __importDefault(require("ajv/dist/2020"));
const ajv_formats_1 = __importDefault(require("ajv-formats"));
const { loadSchema } = require("../../scripts/load-schema");
const formatErrors = (errors) => errors?.map((error) => `${error.instancePath} ${error.message}`) ?? [];
const createToolSchemaValidator = () => {
    const ajv = new _2020_1.default({ allErrors: true });
    (0, ajv_formats_1.default)(ajv);
    const requestSchema = loadSchema("tool-request.schema.json");
    const responseSchema = loadSchema("tool-response.schema.json");
    const requestValidator = ajv.compile(requestSchema);
    const responseValidator = ajv.compile(responseSchema);
    return {
        validateRequest: (payload) => requestValidator(payload),
        validateResponse: (payload) => responseValidator(payload),
        requestErrors: () => formatErrors(requestValidator.errors),
        responseErrors: () => formatErrors(responseValidator.errors),
    };
};
exports.createToolSchemaValidator = createToolSchemaValidator;
