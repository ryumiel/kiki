import type { TestProject } from "vitest/node";

const {
  preparePeerForTests,
} = require("../../../scripts/prepare-core-peer.cjs");

export default function setup(project: TestProject) {
  preparePeerForTests(project.vitest.state.getPaths());
}
