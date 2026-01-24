"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
exports.LiveKitClient = void 0;
class LiveKitClient {
    config;
    state = "idle";
    lastError = null;
    constructor(config) {
        this.config = config;
    }
    getStatus() {
        return { state: this.state, error: this.lastError };
    }
    async connect() {
        try {
            this.state = "connected";
            this.lastError = null;
            void this.config;
        }
        catch (error) {
            this.state = "error";
            this.lastError = error instanceof Error ? error.message : "Unknown error";
        }
    }
    async disconnect() {
        this.state = "idle";
    }
}
exports.LiveKitClient = LiveKitClient;
