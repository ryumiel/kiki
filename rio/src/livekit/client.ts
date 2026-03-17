import type { LiveKitConfig } from "./config";

export type LiveKitClientState = "idle" | "connected" | "error";

export class LiveKitClient {
  private state: LiveKitClientState = "idle";
  private lastError: string | null = null;

  constructor(private readonly config: LiveKitConfig) {}

  getStatus(): { state: LiveKitClientState; error: string | null } {
    return { state: this.state, error: this.lastError };
  }

  async connect(): Promise<void> {
    try {
      this.state = "connected";
      this.lastError = null;
      void this.config;
    } catch (error) {
      this.state = "error";
      this.lastError = error instanceof Error ? error.message : "Unknown error";
    }
  }

  async disconnect(): Promise<void> {
    this.state = "idle";
  }
}
