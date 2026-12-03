# Root npm tooling advisories

## Affected Modules

- Root [npm dependency graph](../../package-lock.json), separately from the
  Desktop, Rio and Cargo dependency surfaces.
- [Markdown linting](../../scripts/lint-tracked-markdown.mjs),
  [Mermaid rendering](../../scripts/validate-mermaid.mjs) and
  [contract type generation](../../scripts/codegen/generate-types.js).

## Impact

Root tooling processes contributor-controlled repository documents in local
checks and [documentation CI](../../.github/workflows/docs.yml). It is not part
of the shipped Core, audio, Rio, Desktop or VR dependency graph. Developer and
CI execution nevertheless remains an exposure, particularly because the
Mermaid validator launches Chromium without its sandbox.

The root audit under Node 24.22.2 and npm 11.19.1 reports zero installed-package
findings. Reproduce it with
`npm audit --package-lock-only --audit-level=moderate --json` at the repository
root. The browser-bundled sanitizer evidence below comes from inspecting the
modules loaded by the renderer.

## Current Tooling Graph

The [root manifest](../../package.json) and lockfile own exact constraints
and resolutions. Relevant consumers are:

| Consumer | Resolution | Dependency consequence |
| --- | --- | --- |
| Mermaid CLI | 12.2.0 | Supports the Puppeteer 25 peer and supplies renderer and font dependencies. |
| Mermaid | 12.4.1 | Its browser renderer bundles patched KaTeX 0.18.11. |
| Puppeteer / core / browsers | 25.16.0 / 25.16.0 / 3.2.6 | Replaces the old extract-zip and FTP/proxy acquisition chains. Chrome and chrome-headless-shell ZIP downloads use native extraction tools or an optional yauzl fallback; modern-tar handles tar-format archives. This does not establish arbitrary-archive safety. |
| chromium-bidi → Zod | 157.0.8090-0 → 4.6.7 | Removes the installed graph's older constrained-collection validation finding. |
| markdownlint-cli2 / markdownlint | 0.24.0 / 0.42.0 | Updates Markdown/YAML/TOML parsing; the RE2JS patch override below repairs the parent's pinned regex dependency. |
| markdown-it / smol-toml | 15.0.3 / 1.9.1 | Removes the older parser findings from the installed graph. |
| js-yaml | 4.3.2 and linter-local 5.4.3 | Repairs the shared 4.x parser while respecting the linter's separate major version. |
| DOMPurify | 3.5.1 | Installed package version. See below for the browser-bundled copies. |
| KaTeX | 0.18.10 | Satisfies the Mermaid packages and the temporary Markdown math override below. |

These are root development-tool dependencies. Core telemetry and intent
execution, Rio voice/WebSocket/IPC handling, desktop/Tauri settings and
commands, audio callbacks and Windows VR consumers do not acquire these
versions through their own dependency graphs. Root contract codegen remains
build-time exposure: it reads repository JSON schemas through
json-schema-to-typescript and its YAML-capable reference parser. The JSON
entry points alone do not demonstrate attacker-controlled YAML execution.

## Temporary Markdown Math Override

[GHSA-238p-pmpm-9mq7](https://github.com/advisories/GHSA-238p-pmpm-9mq7)
lists KaTeX 0.18.2 as patched. Mermaid CLI and Mermaid accept the installed
0.18.10 through their declared ranges. Mermaid's browser ESM contains KaTeX
0.18.11 in `dist/chunks/mermaid.esm/katex-FPMQW4R3.mjs`.

The Markdown path is markdownlint-cli2 → markdownlint →
micromark-extension-math 3.1.0 → KaTeX. The extension declares KaTeX
`^0.16.0` and uses its `renderToString` API. The root override applies
0.18.10 only to that extension. Markdown inline and display math, Mermaid
SVG math, and the tracked documentation corpus exercise the current consumers.
The repository maintainer owns removing the override when a supported
extension release accepts a patched KaTeX version. Recheck at the next
root tooling review, at relevant upstream releases, and before release
qualification.

## Browser-Bundled Sanitizers

Mermaid CLI 12.2.0's `src/index.js` resolves and imports
`mermaid/dist/mermaid.esm.mjs` and
`@mermaid-js/mermaid-zenuml/dist/mermaid-zenuml.esm.mjs` in the browser.
Following their actual relative module imports finds:

| Loaded entry | Embedded DOMPurify | Source evidence in the installed package |
| --- | --- | --- |
| Mermaid 12.4.1 ESM | 3.4.17 | `dist/chunks/mermaid.esm/chunk-L2MXK2W4.mjs` |
| mermaid-zenuml 1.0.1 ESM | 3.3.1 | `dist/chunks/mermaid-zenuml.esm/zenuml-definition-2HQTZJMR.mjs` |

Inspect the CLI-selected ESM entry points and their imports after upgrades to
establish which sanitizer versions the browser executes.

The embedded findings have distinct preconditions:

- [GHSA-cg2g-xh64-v4q7](https://github.com/advisories/GHSA-cg2g-xh64-v4q7)
  covers 3.4.4–3.4.16. Both CLI-loaded copies are outside that range.
- [GHSA-mrv2-3pqr-j5jr](https://github.com/advisories/GHSA-mrv2-3pqr-j5jr)
  covers versions through 3.4.16, including the ZenUML copy. It requires in-place
  sanitization and a hook that detaches another subtree while event handlers
  remain active.
- [GHSA-c6gr-qvv4-5v3f](https://github.com/advisories/GHSA-c6gr-qvv4-5v3f)
  also covers the ZenUML copy. It requires XHTML parser mode and
  SVG animation/attribute allowlisting. All three advisories list 3.4.17 as
  patched.

The validator supplies diagram strings and Puppeteer configuration without
passing Mermaid's `--configFile` or custom DOMPurify settings. The inspected
Mermaid sanitizer call sites use defaults or `FORBID_TAGS` for text and
`ADD_TAGS`, `ADD_ATTR` and `HTML_INTEGRATION_POINTS` for final SVG output;
link hooks adjust link attributes. The inspected ZenUML comment renderer
converts parsed comment tokens to SVG text and tspan elements. These observed
call sites do not establish the specific template, shadow-root, in-place
sanitization, or XHTML preconditions above.
Diagram-supplied configuration and other bundled paths are not proven harmless
by this inspection or ordinary corpus rendering. No exploit reproduction or
comprehensive bundled-sanitizer audit is claimed.

Disposition: the repository maintainer tracks ZenUML releases with a repaired
embedded sanitizer and verifies the loaded modules and advisory preconditions.
Reassess when such a release is available and before release qualification.

## Temporary RE2JS Patch Override

The root manifest scopes an override to markdownlint → re2js 2.8.7. The full
root path is markdownlint-cli2 0.24.0 → markdownlint 0.42.0 → re2js.
Markdownlint pins 2.8.6 exactly; a normal compatible resolution update cannot
replace that pin. [GHSA-gg6h-894w-4m9c](https://github.com/advisories/GHSA-gg6h-894w-4m9c)
covers 2.2.0 through versions before 2.8.7, and lists 2.8.7 as patched.
The narrow patch override installs repaired code rather than ignoring the
finding or forcing a different major API.

Exposure is root Markdown tooling, not shipped runtime code. The advisory's
quadratic matching behavior requires opt-in lookbehind matching and repeated
matching APIs. The linter consumes contributor-controlled Markdown; this
remediation does not depend on proving that every affected regex API is
reachable. Existing Markdown corpus checks verify the overridden consumer's
ordinary behavior, not exhaustive regex compatibility or security.

The repository maintainer owns removal when a supported markdownlint release
pins a repaired RE2JS version. Recheck at the next root tooling refresh,
relevant upstream release, before release qualification, or immediately on a
new applicable advisory. Do not preserve the override after a normal supported
parent resolution repairs the dependency.

## Why It Exists

The ZenUML renderer still embeds an affected sanitizer. Markdown tooling still
requires scoped overrides for KaTeX and RE2JS until its upstream dependencies
permit the patched versions.

## Suggested Cleanup Direction

1. Inspect supported Mermaid/ZenUML releases and their actual browser ESM
   dependency closures for patched sanitizers; verify advisory preconditions
   separately from ordinary diagram corpus rendering.
2. Remove the Markdown math override when micromark-extension-math accepts
   a patched KaTeX version, then check the Markdown math renderer.
3. Remove the RE2JS override when the linter pins a repaired version, then
   rerun the tracked Markdown corpus and confirm the installed dependency path.
4. Rerun root audit, browser acquisition/rendering, codegen and full local
   validation. Keep independent audit reporting and correctness scheduling
   separate under the existing policy.

## Cleanup Trigger

The repository maintainer owns this entry and the remaining remediation.
Review at least weekly under the audit guideline, at relevant upstream releases
and the next root tooling refresh, before release qualification, and immediately
on new applicable critical findings. Track the remediation through
[issue #400](https://github.com/ryumiel/kiki/issues/400); the original scoped
refresh was [issue #327](https://github.com/ryumiel/kiki/issues/327).
Remove this entry only when remaining chains and embedded findings are resolved
or their durable guidance is transferred to the appropriate owner.

## Priority

High: the ZenUML renderer embeds a sanitizer version covered by advisories.
Temporary Markdown dependency override cleanup remains active.

## Related Docs

- [Dependency audit guideline](../guidelines/dependency-audit-guideline.md)
- [Getting started and validation](../getting-started.md)
- [Root tooling baseline](../../package.json)
