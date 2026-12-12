import {
  type EventCallback,
  listen,
  type UnlistenFn,
} from "@tauri-apps/api/event";

export function createListenerScope(onDispose?: () => void) {
  const unlisteners: UnlistenFn[] = [];
  let disposed = false;

  async function dispose() {
    if (disposed) return;
    disposed = true;
    onDispose?.();
    await Promise.all(
      unlisteners.map(async (unlisten) => {
        try {
          await unlisten();
        } catch (error) {
          console.warn("Failed to remove event listener", error);
        }
      }),
    );
  }

  async function subscribe<T>(channel: string, handler: EventCallback<T>) {
    try {
      unlisteners.push(
        await listen<T>(channel, (event) => {
          if (!disposed) handler(event);
        }),
      );
    } catch (error) {
      await dispose();
      throw error;
    }
  }

  return {
    subscribe,
    cleanup: () => {
      void dispose();
    },
  };
}
