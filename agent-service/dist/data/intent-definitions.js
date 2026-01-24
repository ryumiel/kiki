"use strict";
var __importDefault = (this && this.__importDefault) || function (mod) {
    return (mod && mod.__esModule) ? mod : { "default": mod };
};
Object.defineProperty(exports, "__esModule", { value: true });
exports.loadIntentDefinitions = void 0;
const fs_1 = require("fs");
const path_1 = __importDefault(require("path"));
const repoRoot = path_1.default.resolve(__dirname, "../../..");
const intentsPath = path_1.default.join(repoRoot, "shared", "contracts", "intent-definitions.json");
const loadIntentDefinitions = () => {
    const raw = (0, fs_1.readFileSync)(intentsPath, "utf8");
    return JSON.parse(raw);
};
exports.loadIntentDefinitions = loadIntentDefinitions;
