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

The 2026-10-31 root audit under Node 24.22.2/npm 11.19.1 reports eight
low-severity affected packages and zero moderate, high or critical package
findings. These are propagated package counts, not independent advisories.
All eight package findings derive from the KaTeX advisory below. Reproduce
with `npm audit --package-lock-only --audit-level=moderate --json` at the
repository root: it exits 0 because the remaining package findings are below
that threshold. No audit threshold, ignore, CI/hook behavior or other
dependency surface is changed. Audit metadata does not inventory code embedded
in browser bundles; the sanitizer findings below remain separate evidence.

## Current Tooling Graph

The [root manifest](../../package.json) and lockfile own exact constraints
and resolutions. Relevant consumers are:

| Consumer | Resolution | Dependency consequence |
| --- | --- | --- |
| Mermaid CLI | 11.17.1 | Supports the Puppeteer 25 peer and supplies renderer/layout/font dependencies. |
| Mermaid | 11.17.2 | Updates the diagram/configuration parsers; its embedded sanitizer still needs remediation below. |
| Puppeteer / core / browsers | 25.16.0 / 25.16.0 / 3.2.6 | Replaces the old extract-zip and FTP/proxy acquisition chains. Chrome and chrome-headless-shell ZIP downloads use native extraction tools or an optional yauzl fallback; modern-tar handles tar-format archives. This does not establish arbitrary-archive safety. |
| chromium-bidi → Zod | 157.0.8090-0 → 4.6.7 | Removes the installed graph's older constrained-collection validation finding. |
| markdownlint-cli2 / markdownlint | 0.24.0 / 0.42.0 | Updates Markdown/YAML/TOML parsing; the RE2JS patch override below repairs the parent's pinned regex dependency. |
| markdown-it / smol-toml | 15.0.3 / 1.9.1 | Removes the older parser findings from the installed graph. |
| js-yaml | 4.3.2 and linter-local 5.4.3 | Repairs the shared 4.x parser while respecting the linter's separate major version. |
| DOMPurify | 3.4.17 | Repairs installed package metadata; it does not replace embedded renderer copies. |
| KaTeX | 0.16.47 | Remains affected under the owning parents' 0.16 constraints. |

These are root development-tool dependencies. Core telemetry and intent
execution, Rio voice/WebSocket/IPC handling, desktop/Tauri settings and
commands, audio callbacks and Windows VR consumers do not acquire these
versions through their own dependency graphs. Root contract codegen remains
build-time exposure: it reads repository JSON schemas through
json-schema-to-typescript and its YAML-capable reference parser. The JSON
entry points alone do not demonstrate attacker-controlled YAML execution.

## Remaining KaTeX Audit Chain

[GHSA-238p-pmpm-9mq7](https://github.com/advisories/GHSA-238p-pmpm-9mq7)
covers KaTeX versions before 0.18.2. It requires existing prototype pollution
to bypass trust restrictions; no Kiki exploit chain is established here.

Root paths include Mermaid CLI → KaTeX, Mermaid CLI → Mermaid → KaTeX,
and markdownlint-cli2 → markdownlint → micromark-extension-math → KaTeX.
Layout packages' Mermaid peer dependencies also propagate the finding.
Repository diagrams and Markdown math reach these tooling consumers. The
eight reported package names are KaTeX, Mermaid, Mermaid CLI, layout-elk,
layout-tidy-tree, markdownlint-cli2, markdownlint and micromark-extension-math.

Disposition: the repository maintainer owns a supported parent-stack update
that permits repaired KaTeX. Version 0.18.2 is outside current 0.16 parent
constraints; no incompatible KaTeX override is installed. Review at the next
root tooling refresh, relevant parent release, before release qualification,
and immediately if a reachable prototype-pollution chain or new applicable
critical finding is established. Passing the moderate audit threshold does not
waive this debt.

## Browser-Bundled Sanitizers

Mermaid CLI 11.17.1's `src/index.js` resolves and imports
`mermaid/dist/mermaid.esm.mjs` and
`@mermaid-js/mermaid-zenuml/dist/mermaid-zenuml.esm.mjs` in the browser.
Following their actual relative module imports finds:

| Loaded entry | Embedded DOMPurify | Source evidence in the installed package |
| --- | --- | --- |
| Mermaid 11.17.2 ESM | 3.4.12 | `dist/chunks/mermaid.esm/chunk-AHS5MEEA.mjs` |
| mermaid-zenuml 0.2.2 ESM | 3.2.5 | `dist/chunks/mermaid-zenuml.esm/zenuml-definition-H5KMDA2O.mjs` |

The separately installed DOMPurify 3.4.17 does not replace those bundled
copies. Inspect the CLI-selected entry points after upgrades; inspecting only
IIFE files or installed package metadata is insufficient for this CLI version.

The embedded findings have distinct preconditions:

- [GHSA-cg2g-xh64-v4q7](https://github.com/advisories/GHSA-cg2g-xh64-v4q7)
  covers 3.4.4–3.4.16, including the Mermaid ESM copy. This critical advisory
  requires `SAFE_FOR_TEMPLATES`, DOM-returning/in-place sanitization of an
  attached shadow root, and downstream template evaluation. ZenUML's 3.2.5
  copy is outside this advisory's stated range, which does not establish
  general sanitizer safety.
- [GHSA-mrv2-3pqr-j5jr](https://github.com/advisories/GHSA-mrv2-3pqr-j5jr)
  covers versions through 3.4.16, including both copies. It requires in-place
  sanitization and a hook that detaches another subtree while event handlers
  remain active.
- [GHSA-c6gr-qvv4-5v3f](https://github.com/advisories/GHSA-c6gr-qvv4-5v3f)
  also covers both copies through 3.4.16. It requires XHTML parser mode and
  SVG animation/attribute allowlisting. All three advisories list 3.4.17 as
  patched.

The validator supplies diagram strings and Puppeteer configuration without
passing Mermaid's `--configFile` or custom DOMPurify settings. The inspected
Mermaid sanitizer call sites use defaults or `FORBID_TAGS` for text and
`ADD_TAGS`, `ADD_ATTR` and `HTML_INTEGRATION_POINTS` for final SVG output;
link hooks adjust attributes rather than detach subtrees. ZenUML sanitizes
parsed comment HTML with default options. These observed call sites do not
establish the specific template/shadow-root/in-place/XHTML preconditions above.
Diagram-supplied configuration and other bundled paths are not proven harmless
by this inspection or ordinary corpus rendering. No exploit reproduction or
comprehensive bundled-sanitizer audit is claimed.

Disposition: retain high-priority renderer debt despite the passing npm audit
threshold. The repository maintainer owns upstream Mermaid/ZenUML releases
with repaired embedded sanitizers and verification of their actual loaded
modules and advisory preconditions. Reassess immediately when such a release
is available and before release qualification; do not use npm audit's package
counts as evidence that this critical embedded finding is absent.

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

Supported root parent updates repair the installed parser, browser-acquisition
and protocol chains while retaining low-severity KaTeX findings and the
separately embedded sanitizers. The linter's exact regex pin requires a
removable patch override. A passing audit threshold alone cannot retire this
record because it omits the embedded copies and still reports KaTeX debt.

## Suggested Cleanup Direction

1. Inspect supported Mermaid/ZenUML releases and their actual browser ESM
   dependency closures for patched sanitizers; verify advisory preconditions
   separately from ordinary diagram corpus rendering.
2. Adopt supported parent versions that permit repaired KaTeX, preserving
   declared package constraints instead of forcing an incompatible leaf major.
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

High: renderer bundles retain an affected sanitizer covered by a critical
advisory even though installed-package audit metadata passes the configured
moderate threshold. KaTeX and temporary override cleanup also remain active.

## Related Docs

- [Dependency audit guideline](../guidelines/dependency-audit-guideline.md)
- [Getting started and validation](../getting-started.md)
- [Root tooling baseline](../../package.json)
