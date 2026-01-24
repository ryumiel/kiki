"use strict";
var __importDefault = (this && this.__importDefault) || function (mod) {
    return (mod && mod.__esModule) ? mod : { "default": mod };
};
Object.defineProperty(exports, "__esModule", { value: true });
exports.loadChecklists = void 0;
const fs_1 = require("fs");
const path_1 = __importDefault(require("path"));
const repoRoot = path_1.default.resolve(__dirname, "../../..");
const checklistsPath = path_1.default.join(repoRoot, "shared", "contracts", "checklists.json");
const loadChecklists = () => {
    const raw = (0, fs_1.readFileSync)(checklistsPath, "utf8");
    return JSON.parse(raw);
};
exports.loadChecklists = loadChecklists;
