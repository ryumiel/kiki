import { defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    globalSetup: ["rio/tests/global-setup.ts"],
    include: [
      "rio/src/core/core-peer-build.test.ts",
      "rio/src/core/portable-products.test.ts",
      "rio/src/core/state-client.integration.test.ts",
      "rio/src/core/unified-state-artifact.test.ts",
      "rio/src/core/unified-state-fixture.test.ts",
      "rio/src/transport/native-client.test.ts",
      "rio/tests/e2e/ios-host.test.ts",
      "rio/tests/e2e/ipc-chain.test.ts",
      "rio/tests/e2e/native-build-capture.test.ts",
      "rio/tests/e2e/native-build-environment.test.ts",
      "rio/tests/e2e/native-endpoint-diagnostics.test.ts",
      "rio/tests/e2e/native-training-playback.test.ts",
    ],
  },
});
