const assert = require("node:assert/strict");
const { test } = require("node:test");
const { scenarios } = require("./state-transitions.json");

const CODE_LIFETIME_MS = 5 * 60 * 1000;

// Reference fixture only. This models an atomic commit boundary without
// specifying a Rio storage format or exercising a production pairing owner.
function replay(steps) {
  let now = 0;
  let committed = { code: null, installations: [] };
  let state = structuredClone(committed);

  function commit(nextState, result, failCommit) {
    if (failCommit === true) return "commitFailed";
    committed = structuredClone(nextState);
    state = nextState;
    return result;
  }

  function activeCode() {
    return state.code !== null && now < state.code.expiresAtMs
      ? state.code.label
      : null;
  }

  function apply(step) {
    switch (step.action) {
      case "issue":
        return commit(
          {
            ...state,
            code: { label: step.code, expiresAtMs: now + CODE_LIFETIME_MS },
          },
          "issued",
          step.failCommit,
        );
      case "redeem": {
        const redeemableCode = activeCode();
        if (
          redeemableCode === null ||
          step.verifierAccepted !== true ||
          redeemableCode !== step.code
        ) {
          return "rejected";
        }
        return commit(
          {
            code: null,
            installations: [...state.installations, step.installation],
          },
          "paired",
          step.failCommit,
        );
      }
      case "revoke":
        return commit(
          {
            ...state,
            installations: state.installations.filter(
              (id) => id !== step.installation,
            ),
          },
          "revoked",
          step.failCommit,
        );
      case "restart":
        state = structuredClone(committed);
        return "restarted";
      default:
        assert.fail(`Unknown fixture action ${step.action}`);
    }
  }

  for (const [index, step] of steps.entries()) {
    const label = `step ${index + 1}, ${step.action} at ${step.atMs} ms`;
    assert.ok(Number.isSafeInteger(step.atMs) && step.atMs >= now, label);
    now = step.atMs;
    assert.equal(apply(step), step.result, label);
    assert.equal(activeCode(), step.activeCode, label);
    assert.deepEqual(
      [...state.installations].sort(),
      [...step.installations].sort(),
      label,
    );
  }
}

assert.ok(scenarios.length > 0, "The fixture must contain scenarios");
for (const { name, steps } of scenarios) {
  test(name, () => {
    assert.ok(steps.length > 0, "The scenario must contain steps");
    replay(steps);
  });
}
