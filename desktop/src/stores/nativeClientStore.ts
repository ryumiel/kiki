import { createStore } from "zustand/vanilla";
import type { NativeStateEnvelope } from "../contracts/NativeStateEnvelope";
import type { NativeStateIdentity } from "../contracts/NativeStateIdentity";

export function sameNativeSource(
  a: NativeStateIdentity,
  b: NativeStateIdentity,
) {
  return (
    a.target_id === b.target_id &&
    a.worker_instance_id === b.worker_instance_id &&
    a.rio_attachment_id === b.rio_attachment_id &&
    a.connection_id === b.connection_id &&
    a.subscription_id === b.subscription_id
  );
}

interface NativeClientProjection {
  envelope: NativeStateEnvelope | null;
  unavailable: string | null;
  paused: boolean;
}

export function createNativeClientStore() {
  const store = createStore<NativeClientProjection>()(() => ({
    envelope: null,
    unavailable: null,
    paused: false,
  }));
  return {
    subscribe: store.subscribe,
    getState: store.getState,
    publish(envelope: NativeStateEnvelope) {
      const current = store.getState().envelope;
      if (
        current &&
        sameNativeSource(current.identity, envelope.identity) &&
        current.revision >= envelope.revision
      )
        return;
      store.setState({ envelope, unavailable: null, paused: false });
    },
    pause() {
      store.setState({ paused: true });
    },
    clear(unavailable: string | null = null) {
      store.setState({ envelope: null, unavailable, paused: false });
    },
  };
}

export const nativeClientStore = createNativeClientStore();
