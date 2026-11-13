import { expect, it } from "vitest";
import type { ClientSnapshot } from "../contracts/ClientSnapshot";
import { createNativeClientStore } from "../stores/nativeClientStore";

it("keeps the newest revision for an identity and clears stale projections", () => {
  const store = createNativeClientStore();
  const envelope = {
    identity: {
      target_id: "target",
      worker_instance_id: "worker",
      rio_attachment_id: null,
      connection_id: "connection",
      subscription_id: "subscription",
    },
    revision: 2,
    snapshot: {} as ClientSnapshot,
  };
  store.publish(envelope);
  store.publish({ ...envelope, revision: 1 });
  expect(store.getState().envelope).toBe(envelope);
  store.clear("Unavailable");
  expect(store.getState()).toEqual({
    envelope: null,
    unavailable: "Unavailable",
    paused: false,
  });
  store.publish({ ...envelope, revision: 0 });
  expect(store.getState().envelope?.revision).toBe(0);
  expect(store.getState().unavailable).toBeNull();
});
