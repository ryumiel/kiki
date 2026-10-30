import assert from "node:assert/strict";
import { test } from "node:test";
import {
  collectWorkspaceFeatures,
  discoverNativeSources,
  loadOwnership,
  validateExecution,
  validateOwnership,
} from "./ci-coverage.mjs";

const checkoutContext = loadOwnership();
// The consumer's reviewed headless startup regression adds #[cfg(unix)].
// Keep this source fixture explicit: the guard's own older checkout has only
// the Windows branch. Unioning the fixture preserves every discovered source;
// production validation still rejects any missing or unknown source owner.
const headlessPath = "crates/kiki-headless/src/main.rs";
const integrationSources = [...checkoutContext.sources];
for (const source of discoverNativeSources(
  [headlessPath],
  () => `
  #[cfg(unix)]
  #[test]
  fn sigint_during_startup_is_retained_until_shutdown() {}
`,
)) {
  if (
    !integrationSources.some(
      (s) => s.path === source.path && s.platform === source.platform,
    )
  )
    integrationSources.push(source);
}
const baseline = { ...checkoutContext, sources: integrationSources };
const clone = () => structuredClone(baseline);
const apple = "apple-macos-desktop-tests";
const checkout = "a".repeat(40);
function injected(context = baseline) {
  const c = context.manifest.configurations.find((v) => v.id === apple);
  const { id: _id, lane: _lane, ...configuration } = structuredClone(c);
  const o = context.manifest.obligations.find((v) => v.id === apple);
  return {
    ...configuration,
    checkout,
    suites: [
      {
        obligation: o.id,
        kind: o.kind,
        inventory: [...o.expectedTests],
        outcomes: Object.fromEntries(
          o.expectedTests.map((name) => [
            name,
            context.manifest.exclusions.some(
              (e) => e.obligation === o.id && e.test === name,
            )
              ? "ignored"
              : "ok",
          ]),
        ),
      },
    ],
  };
}

test("integration source fixture ownership is explicit; pending configurations never qualify", () => {
  const result = validateOwnership(
    baseline.manifest,
    baseline.metadata,
    baseline.sources,
  );
  assert.equal(result.ownership, "valid");
  assert(result.pending.includes("windows-workspace"));
  assert(result.pending.includes("linux-portable-coverage"));
  assert(result.pending.includes("apple-ios-library-tests"));
  assert.throws(
    () => validateExecution(baseline, "windows-workspace", {}, checkout),
    /Unqualified/,
  );
  assert.throws(
    () => validateExecution(baseline, "apple-ios-library-tests", {}, checkout),
    /Unqualified/,
  );
  const result2 = validateExecution(baseline, apple, injected(), checkout);
  assert.equal(result2.execution, "valid");
  assert.equal(result2.laneQualified, false);
});

test("headless Unix startup regression requires both pending platform owners without execution credit", () => {
  const result = validateOwnership(
    baseline.manifest,
    baseline.metadata,
    baseline.sources,
  );
  for (const [platform, configuration] of [
    ["linux", "linux-portable-coverage"],
    ["macos", "apple-macos-products"],
  ]) {
    assert(result.pending.includes(configuration));
    const c = clone();
    const o = c.manifest.obligations.find((v) => v.id === configuration);
    assert(
      o.sourceAnchors.some(
        (s) => s.path === headlessPath && s.platform === platform,
      ),
    );
    o.sourceAnchors = o.sourceAnchors.filter(
      (s) => !(s.path === headlessPath && s.platform === platform),
    );
    assert.throws(
      () => validateOwnership(c.manifest, c.metadata, c.sources),
      /Missing native source owner/,
    );
    assert.throws(
      () => validateExecution(baseline, configuration, {}, checkout),
      /Unqualified configuration/,
    );
  }
});

test("a new workspace member or target is unassigned even when the old crate names remain", () => {
  for (const mutate of [
    (c) => {
      const p = structuredClone(c.metadata.packages[0]);
      p.id = "new-member";
      p.name = "new-member";
      c.metadata.packages.push(p);
      c.metadata.workspace_members.push(p.id);
    },
    (c) => {
      c.metadata.packages[0].targets.push({
        name: "new-native-test",
        kind: ["test"],
      });
    },
  ]) {
    const c = clone();
    mutate(c);
    assert.throws(
      () => validateOwnership(c.manifest, c.metadata, c.sources),
      /Unassigned/,
    );
  }
});

test("removed native lane, platform source and declared/resolved feature owners fail static validation", () => {
  for (const mutate of [
    (m) => {
      m.configurations.find((c) => c.id === apple).lane = "windows-native";
    },
    (m) => {
      m.obligations.find((o) => o.id === apple).sourceAnchors.pop();
    },
    (m) => {
      for (const o of m.obligations)
        o.featureOwners = o.featureOwners.filter(
          (f) => f !== "kiki-runtime/gamepad",
        );
    },
    (m) => {
      m.obligations.find((o) => o.id === apple).featureOwners = m.obligations
        .find((o) => o.id === apple)
        .featureOwners.filter((f) => f !== "kiki-speech/vosk-recognition");
    },
  ]) {
    const c = clone();
    mutate(c.manifest);
    assert.throws(() => validateOwnership(c.manifest, c.metadata, c.sources));
  }
  const c = clone();
  c.sources.push({
    path: "crates/kiki-runtime/src/new_native.rs",
    platform: "windows",
  });
  assert.throws(
    () => validateOwnership(c.manifest, c.metadata, c.sources),
    /Missing native source owner/,
  );
});

test("Cargo test, doctest and required-feature selection changes cannot hide behind unchanged target names", () => {
  for (const mutate of [
    (target) => {
      target.test = false;
    },
    (target) => {
      target.doctest = true;
    },
    (target) => {
      target["required-features"] = ["vosk-recognition"];
    },
  ]) {
    const c = clone();
    const target = c.metadata.packages
      .find((p) => p.name === "kiki-desktop")
      .targets.find((t) => t.name === "kiki-desktop");
    mutate(target);
    assert.throws(
      () => validateOwnership(c.manifest, c.metadata, c.sources),
      /Changed Cargo test/,
    );
  }
});

test("obligation target policy must exactly match its validated configuration for imported and pending inventories", () => {
  for (const id of [apple, "apple-ios-library-tests"]) {
    for (const mutate of [
      (target) => {
        target.doctest = { invalid: true };
      },
      (target) => {
        target.test = "yes";
      },
      (target) => {
        target.requiredFeatures = null;
      },
      (target) => {
        target.doctest = !target.doctest;
      },
      (target) => {
        target.requiredFeatures = ["vosk-recognition"];
      },
    ]) {
      const c = clone();
      mutate(c.manifest.obligations.find((o) => o.id === id).cargoTarget);
      assert.throws(
        () => validateOwnership(c.manifest, c.metadata, c.sources),
        /Obligation target policy/,
      );
    }
  }
});

test("removing one expected native member and outcome fails even when every family survives", () => {
  const actual = injected();
  // A non-family binding-export test demonstrates why family/count-only proof is insufficient.
  const removed = "audio_status::export_bindings_audiostatussnapshot";
  actual.suites[0].inventory = actual.suites[0].inventory.filter(
    (n) => n !== removed,
  );
  delete actual.suites[0].outcomes[removed];
  assert.throws(
    () => validateExecution(baseline, apple, actual, checkout),
    /expected test member/,
  );
  const c = clone();
  c.manifest.obligations.find((o) => o.id === apple).expectedTests =
    actual.suites[0].inventory;
  assert.throws(
    () => validateOwnership(c.manifest, c.metadata, c.sources),
    /Changed expected test selection/,
  );
});

test("missing suite, unexpected member, duplicate identity and incomplete/failed/neutral outcomes are rejected", () => {
  for (const mutate of [
    (a) => {
      a.suites = [];
    },
    (a) => {
      a.suites.push(a.suites[0]);
    },
    (a) => {
      a.suites[0].inventory.push("test_placeholder");
    },
    (a) => {
      a.suites[0].inventory.push(a.suites[0].inventory[0]);
    },
    (a) => {
      delete a.suites[0].outcomes[a.suites[0].inventory[0]];
    },
    ...["FAILED", "skipped", "cancelled", "neutral", "ignored"].map(
      (value) => (a) => {
        a.suites[0].outcomes[a.suites[0].inventory[0]] = value;
      },
    ),
  ]) {
    const a = injected();
    mutate(a);
    assert.throws(() => validateExecution(baseline, apple, a, checkout));
  }
});

test("unknown/empty exclusions, all-ignored witnesses and placeholder-only execution cannot pass", () => {
  for (const field of ["owner", "reason", "alternativeEvidence", "revisit"]) {
    const c = clone();
    c.manifest.exclusions[0][field] = " ";
    assert.throws(() => validateOwnership(c.manifest, c.metadata, c.sources));
  }
  const c = clone();
  c.manifest.exclusions[0].test = "unknown";
  assert.throws(
    () => validateOwnership(c.manifest, c.metadata, c.sources),
    /Unknown excluded test/,
  );
  const allIgnored = clone();
  const o = allIgnored.manifest.obligations.find((v) => v.id === apple);
  for (const name of o.expectedTests.filter((n) =>
    n.startsWith(o.requiredFamilies[0]),
  ))
    allIgnored.manifest.exclusions.push({
      obligation: o.id,
      test: name,
      owner: "#387",
      reason: "injected",
      alternativeEvidence: "injected",
      revisit: "injected",
    });
  assert.throws(
    () =>
      validateOwnership(
        allIgnored.manifest,
        allIgnored.metadata,
        allIgnored.sources,
      ),
    /Ignored-only/,
  );
  for (const inventory of [[], ["placeholder::no_op"]]) {
    const a = injected();
    a.suites[0].inventory = inventory;
    a.suites[0].outcomes = {};
    assert.throws(() => validateExecution(baseline, apple, a, checkout));
  }
});

test("changed target/features/profile/build context and stale/zero checkout are rejected", () => {
  for (const mutate of [
    (a) => {
      a.target = "aarch64-apple-ios-sim";
    },
    (a) => {
      a.defaultFeatures = true;
    },
    (a) => {
      a.enabledFeatures.push("kiki-desktop/vosk-recognition");
    },
    (a) => {
      a.packages.push("kiki-runtime");
    },
    (a) => {
      a.profile = "dev";
    },
    (a) => {
      a.cargoTargets = [];
    },
    (a) => {
      a.resolvedWorkspaceFeatures[0].context = "test";
    },
    (a) => {
      a.resolvedWorkspaceFeatures.find(
        (f) => f.package === "kiki-runtime",
      ).features = [];
    },
    (a) => {
      a.checkout = "b".repeat(40);
    },
    (a) => {
      a.suites[0].kind = "compile-link";
    },
  ]) {
    const a = injected();
    mutate(a);
    assert.throws(() => validateExecution(baseline, apple, a, checkout));
  }
  assert.throws(
    () => validateExecution(baseline, apple, injected(), "0".repeat(40)),
    /expected checkout/,
  );
});

test("strict schema, empty witnesses, duplicate owners and unknown metadata features are rejected", () => {
  for (const mutate of [
    (m) => {
      m.version = 2;
    },
    (m) => {
      m.unknown = true;
    },
    (m) => {
      m.configurations.push(m.configurations[0]);
    },
    (m) => {
      m.obligations[0].featureOwners.push("kiki-runtime/unknown");
    },
    (m) => {
      m.obligations[0].sourceAnchors.push(m.obligations[0].sourceAnchors[0]);
    },
    (m) => {
      m.obligations.find((o) => o.id === apple).requiredFamilies = [];
    },
    (m) => {
      m.obligations.find((o) => o.id === apple).expectedTests = [];
    },
    (m) => {
      m.obligations.find((o) => o.id === apple).evidence = {
        state: "pending",
        reason: "",
      };
    },
  ]) {
    const c = clone();
    mutate(c.manifest);
    assert.throws(() => validateOwnership(c.manifest, c.metadata, c.sources));
  }
});

test("Cargo artifact collection preserves transitive features/build contexts and rejects conflicting records", () => {
  const p = baseline.metadata.packages.find((v) => v.name === "kiki-runtime");
  const record = (test, features) => ({
    reason: "compiler-artifact",
    package_id: p.id,
    target: { kind: ["lib"], name: "kiki_runtime" },
    profile: { test },
    features,
  });
  const compile = [
    record(false, ["gamepad", "audio-hardware"]),
    record(true, ["audio-hardware", "gamepad"]),
  ];
  const got = collectWorkspaceFeatures(
    compile.map(JSON.stringify).join("\n"),
    baseline.metadata,
  );
  assert.equal(got.length, 2);
  assert.deepEqual(
    got.map((r) => r.context),
    ["build", "test"],
  );
  assert.deepEqual(got[0].features, ["audio-hardware", "gamepad"]);
  assert.throws(
    () =>
      collectWorkspaceFeatures(
        [compile[0], record(false, [])].map(JSON.stringify).join("\n"),
        baseline.metadata,
      ),
    /Conflicting/,
  );
  assert.throws(
    () => collectWorkspaceFeatures("", baseline.metadata),
    /No workspace/,
  );
});

test("tracked Rust cfg discovery observes source/platform ownership without claiming branch execution", () => {
  const sources = discoverNativeSources(
    ["crates/example/src/lib.rs", "docs/example.md"],
    () => `
    // #[cfg(windows)] ignored comment
    #[cfg(any(unix, target_os = "ios"))] fn native() {}
  `,
  );
  assert.deepEqual(sources.map((s) => s.platform).sort(), [
    "ios",
    "linux",
    "macos",
  ]);
});
