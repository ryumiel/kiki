import type { Socket } from "node:net";
import { encodeNativeClient } from "./native-client";

type Kind = "control" | "media";
type Item = {
  bytes: Buffer;
  kind: Kind;
  completion: boolean;
  operationId?: string;
  outputId?: number;
};

/** Bounded FIFO writer. The accounting includes queued and Node-owned bytes. */
export class NativeWriter {
  private queue: Item[] = [];
  private controlBytes = 0;
  private mediaBytes = 0;
  private completions = 0;
  private blocked = false;
  private blockedTimer: ReturnType<typeof setTimeout> | null = null;
  private failed = false;

  constructor(
    private readonly socket: Socket,
    private readonly onFailure: (reason: string) => void,
  ) {
    socket.on("drain", () => {
      this.blocked = false;
      if (this.blockedTimer) clearTimeout(this.blockedTimer);
      this.blockedTimer = null;
      this.flush();
    });
    socket.on("error", () => this.fail("output_closed"));
  }

  get pendingCompletions(): number {
    return this.completions;
  }

  send(message: unknown, kind: Kind = "control"): boolean {
    if (this.failed || this.socket.destroyed) return false;
    let bytes: Buffer;
    try {
      bytes = encodeNativeClient("server", message);
    } catch {
      this.fail("output_invalid");
      return false;
    }
    const nextControl =
      this.controlBytes + (kind === "control" ? bytes.length : 0);
    const nextMedia = this.mediaBytes + (kind === "media" ? bytes.length : 0);
    const completion =
      (message as { type?: unknown }).type === "hello_reply" ||
      (message as { type?: unknown }).type === "reply" ||
      (message as { type?: unknown }).type === "outcomes_snapshot";
    if (
      nextControl > 128 * 1024 ||
      nextMedia > 384 * 1024 ||
      nextControl + nextMedia > 512 * 1024 ||
      (completion && this.completions >= 16)
    ) {
      this.fail("output_capacity");
      return false;
    }
    if (kind === "control") this.controlBytes = nextControl;
    else this.mediaBytes = nextMedia;
    if (completion) this.completions++;
    const record = message as { operation_id?: string; output_id?: number };
    this.queue.push({
      bytes,
      kind,
      completion,
      operationId: record.operation_id,
      outputId: record.output_id,
    });
    this.flush();
    return true;
  }

  purgeOutput(operationId: string, outputId: number): void {
    this.queue = this.queue.filter((item) => {
      if (
        item.kind !== "media" ||
        item.operationId !== operationId ||
        item.outputId !== outputId
      )
        return true;
      this.mediaBytes -= item.bytes.length;
      return false;
    });
  }

  close(): void {
    this.failed = true;
    if (this.blockedTimer) clearTimeout(this.blockedTimer);
    this.blockedTimer = null;
    this.queue = [];
    this.socket.destroy();
  }

  private flush(): void {
    while (!this.blocked && this.queue.length && !this.failed) {
      const item = this.queue.shift();
      if (!item) break;
      const wrote = this.socket.write(item.bytes, () => {
        if (item.kind === "control") this.controlBytes -= item.bytes.length;
        else this.mediaBytes -= item.bytes.length;
        if (item.completion) this.completions--;
      });
      if (!wrote) {
        this.blocked = true;
        this.blockedTimer = setTimeout(
          () => this.fail("output_blocked"),
          5_000,
        );
        this.blockedTimer.unref();
      }
    }
  }

  private fail(reason: string): void {
    if (this.failed) return;
    this.failed = true;
    if (this.blockedTimer) clearTimeout(this.blockedTimer);
    this.blockedTimer = null;
    this.onFailure(reason);
  }
}
