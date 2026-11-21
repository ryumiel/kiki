import type { ConfigurationCommit } from "../src/contracts/ConfigurationCommit";
import type { ConfigurationResource } from "../src/contracts/ConfigurationResource";
import type { ConfigurationUpdate } from "../src/contracts/ConfigurationUpdate";
import type { SettingsRead } from "../src/contracts/SettingsRead";
import type { SettingsOperations } from "../src/core/settingsHost";

export function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((accept, fail) => {
    resolve = accept;
    reject = fail;
  });
  return { promise, resolve, reject };
}

/** Scripted replies only; consumption order is asserted and there is no transport. */
export function runtimeSettingsFake() {
  const reads: Promise<SettingsRead>[] = [];
  const saves: Promise<ConfigurationCommit>[] = [];
  const details: { revision: string; reply: Promise<ConfigurationCommit[]> }[] =
    [];
  const updates: ConfigurationUpdate[] = [];
  const violations: string[] = [];
  function unexpected(message: string): never {
    violations.push(message);
    throw new Error(message);
  }
  function resource(value: ConfigurationResource) {
    if (value.resource !== "runtime_settings")
      unexpected("Unsupported preview resource");
  }
  function take<T>(queue: T[], operation: string): T {
    const next = queue.shift();
    if (!next) unexpected(`Unexpected preview operation: ${operation}`);
    return next;
  }
  const forbidden = async (): Promise<never> => {
    unexpected("Unsupported preview operation");
  };
  const adapter: SettingsOperations = {
    async read(value) {
      resource(value);
      return take(reads, "read");
    },
    async update(value) {
      resource(value.resource);
      if (
        value.document.kind !== "runtime_settings" ||
        !value.expected_revision
      )
        unexpected("Invalid preview update");
      updates.push(structuredClone(value));
      return take(saves, "update");
    },
    async applicationDetail(value, revision) {
      resource(value);
      const next = take(details, "applicationDetail");
      if (next.revision !== revision) unexpected("Unexpected preview revision");
      return next.reply;
    },
    applicationState: forbidden,
    credentialStatus: forbidden,
    replaceCredential: forbidden,
    removeCredential: forbidden,
  };
  return {
    adapter,
    updates,
    read: (reply: Promise<SettingsRead>) => reads.push(reply),
    save: (reply: Promise<ConfigurationCommit>) => saves.push(reply),
    detail: (revision: string, reply: Promise<ConfigurationCommit[]>) =>
      details.push({ revision, reply }),
    assertConsumed() {
      if (violations.length) throw new Error(violations.join("; "));
      if (reads.length || saves.length || details.length)
        throw new Error("Unused preview replies");
    },
  };
}
