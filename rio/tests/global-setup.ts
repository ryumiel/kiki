import type { TestProject } from "vitest/node";

// Vitest records selected paths before global setup, before creating test
// workers. Focused unit/contract runs do not need an E2E peer.
const { preparePeerForTests } = require("../../scripts/prepare-core-peer.cjs");
export default function setup(project: TestProject) {
  preparePeerForTests(project.vitest.state.getPaths());
}
