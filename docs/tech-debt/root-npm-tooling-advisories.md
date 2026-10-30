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

The 2026-10-30 root audit under the declared Node 24.22.2/npm 11.19.1 baseline
reports 18 affected packages: 13 high, two moderate and three low, with no
critical package finding. Before the three scoped resolution updates below,
it reported 21: one critical, 13 high, four moderate and three low, matching
[the independent audit job](https://github.com/ryumiel/kiki/actions/runs/41046099350/job/124030580512).
These are propagated package counts, not independent advisory counts.
Reproduce with `npm audit --package-lock-only --audit-level=moderate --json`
at the repository root. The command still exits 1 with findings; this entry
is not an audit exemption or a claim that browser bundles are repaired.

## Scoped Resolution Updates

Only three existing root lockfile resolutions change, without new packages,
manifest changes, overrides or ignores:

| Dependency | Before | After | Disposition |
| --- | --- | --- | --- |
| DOMPurify | 3.4.16 | 3.4.17 | Removes the installed graph's critical template-sanitization finding and related hook/XHTML findings. Browser-bundled copies remain separate below. |
| ip-address | 10.7.3 | 10.7.5 | Removes the proxy-chain zone-identifier parsing finding, [GHSA-rxp7-6hxx-x8q5](https://github.com/advisories/GHSA-rxp7-6hxx-x8q5). |
| postcss-selector-parser | 6.1.2 | 6.1.5 | Removes both selector-parser findings in the inherited Tailwind compiler chain, [GHSA-w9m9-85wc-3x92](https://github.com/advisories/GHSA-w9m9-85wc-3x92) and [GHSA-rj75-hqrm-r3gf](https://github.com/advisories/GHSA-rj75-hqrm-r3gf). |

The selector-parser fix is available in the parent's existing 6.x range;
a major upgrade is not necessary for these findings. The prior Node 20
compatibility constraint is also obsolete: the root manifest and CI now use
Node 24.22.2. Neither fact establishes compatibility of a broader tooling
refresh.

## Browser-Bundled Sanitizers

The installed DOMPurify 3.4.17 is shared by Mermaid and ZenUML package
metadata, but it does not replace code embedded in their published bundles.
Mermaid CLI 11.12.0's `src/index.js` resolves and injects
`mermaid/dist/mermaid.js` and
`@mermaid-js/mermaid-zenuml/dist/mermaid-zenuml.js` into the browser.
Inspection of those actual IIFE files finds DOMPurify 3.4.0 in Mermaid
11.15.0 and 3.2.5 in mermaid-zenuml 0.2.2. ESM files alone are not the CLI's
browser evidence. Lockfile audit metadata does not inventory these copies.

The DOMPurify findings have distinct preconditions:

- [GHSA-cg2g-xh64-v4q7](https://github.com/advisories/GHSA-cg2g-xh64-v4q7)
  covers versions 3.4.4–3.4.16, with a fix in 3.4.17. It requires
  `SAFE_FOR_TEMPLATES`, DOM-returning/in-place sanitization of an attached
  shadow root, and downstream template evaluation. The observed bundled
  versions are outside that advisory's stated range; this does not establish
  general sanitizer safety.
- [GHSA-mrv2-3pqr-j5jr](https://github.com/advisories/GHSA-mrv2-3pqr-j5jr)
  covers versions through 3.4.16. It requires in-place sanitization and a hook
  that detaches another subtree while event handlers remain active.
- [GHSA-c6gr-qvv4-5v3f](https://github.com/advisories/GHSA-c6gr-qvv4-5v3f)
  also covers versions through 3.4.16. It requires XHTML parser mode and
  SVG animation/attribute allowlisting. Both latter advisories list 3.4.17
  as patched and cover the embedded versions.

The validator supplies diagram strings and Puppeteer configuration, without
passing Mermaid's `--configFile` or custom DOMPurify settings. In the loaded
Mermaid bundle, common text sanitization uses defaults or `FORBID_TAGS`, and
final SVG sanitization uses `ADD_TAGS`, `ADD_ATTR` and
`HTML_INTEGRATION_POINTS`; the inspected hooks adjust link attributes rather
than detach subtrees. ZenUML sanitizes parsed comment HTML with default options
before rendering it. These call sites do not establish the specific
in-place/XHTML preconditions above. Diagram-supplied configuration and other
bundled call paths are not proven harmless by this inspection or ordinary
corpus rendering. No exploit reproduction or comprehensive bundled-sanitizer
audit is claimed.

Disposition: retain renderer-bundle debt, separately from the repaired
installed package. The repository maintainer owns an upstream renderer/ZenUML
refresh with verification of the actual loaded bundles and advisory
preconditions. Review at the next root tooling refresh, before release
qualification, or immediately on an applicable new critical finding.

## Remaining Audit Chains

Paths begin at the root package; the lockfile owns exact resolutions. The
advisory inventory below deduplicates leaf advisories while preserving their
consumer paths. Parent findings such as Puppeteer, proxy-agent, markdownlint
and Mermaid CLI propagate these leaf findings.

| Chain | Consumer and exposure | Disposition and review trigger |
| --- | --- | --- |
| Mermaid CLI → Mermaid 11.15.0 | Repository diagrams reach browser configuration, CSS and diagram parsers. Configuration/architecture prototype pollution, CSS injection and XY/radar denial-of-service findings remain. Specific input conditions differ; normal rendering is not a security proof. | Maintainer-owned renderer refresh; review Mermaid 11.16.1 or newer and actual IIFE dependencies at the next tooling refresh, before release qualification, and when an applicable fix becomes available. |
| Mermaid → KaTeX 0.16.37; markdownlint → micromark-extension-math → KaTeX | Math rendering in diagrams and Markdown tooling. The advisory additionally requires existing prototype pollution to bypass trust restrictions; no such Kiki exploit chain is established. | Maintainer-owned parent-stack refresh. The reported fix is 0.18.2, outside current 0.16 constraints; reassess when parents support it or before release qualification. |
| Mermaid CLI → Puppeteer/core → browsers → extract-zip 2.0.1 | Browser acquisition extracts downloaded archives. This is installation exposure, separate from diagram parsing. Hostile archive/symlink entries are the relevant boundary. | Retain until a supported browser-acquisition parent removes or repairs extraction. Review the parent migration, download provenance and archive behavior at the next refresh and before release qualification; no forced leaf override. |
| browsers → proxy-agent → pac-proxy-agent → get-uri → basic-ftp 5.3.1 | Browser acquisition may process proxy/PAC configuration and remote resources. Presence alone does not prove FTP execution during ordinary diagram rendering. | Maintainer-owned browser/proxy stack refresh; review supported parent constraints and proxy behavior when a compatible fix is available and before release qualification. |
| Puppeteer/core → chromium-bidi 0.11.0 → Zod 3.23.8 | Zod validates WebDriver BiDi protocol inputs with `safeParse`. The memory-exhaustion finding concerns oversized constrained collections. Kiki's validator launches default Chrome/CDP; it does not select BiDi. The browser automation dependency remains affected; this does not prove general unreachability. | Maintain the finding until the owning browser/protocol stack supports repaired Zod (reported fix 4.6.6). Review at the browser refresh or a protocol configuration change, and before release qualification; do not force a Zod major into this pinned consumer. |
| markdownlint-cli2 0.21.0 → js-yaml 4.1.1 / markdown-it 14.1.1; json-schema-to-typescript / ref-parser and cosmiconfig → js-yaml | Linting parses Git-tracked PR Markdown using `.markdownlint.json`; codegen reads repository JSON schemas. Markdown parser CPU exhaustion is relevant to contributor input. YAML merge/omap findings need YAML input; the JSON config/schema entry points alone do not demonstrate their execution. | Maintainer-owned linter/config-loader refresh. The linter pins affected parsers exactly; npm proposes markdownlint-cli2 0.24.0 outside the declared range. Review CLI/parser behavior and all YAML consumer paths at the next refresh and before release qualification. |

### Leaf Advisory Inventory

- Mermaid: [configuration prototype pollution](https://github.com/advisories/GHSA-c4c3-pg64-4m4v),
  [CSS injection](https://github.com/advisories/GHSA-6x64-9x62-f2gx),
  [architecture prototype pollution](https://github.com/advisories/GHSA-3rrr-jr9j-h3q3),
  [XY chart loop](https://github.com/advisories/GHSA-2v8p-3f2j-5mp7),
  [radar denial of service](https://github.com/advisories/GHSA-rhh3-jpg6-66xh).
- KaTeX: [trust bypass after prototype pollution](https://github.com/advisories/GHSA-238p-pmpm-9mq7).
- extract-zip: [symlink path traversal](https://github.com/advisories/GHSA-jmr9-qjv8-65gv)
  and [arbitrary writes through symlinks](https://github.com/advisories/GHSA-7pqw-9j4j-h8q3).
- basic-ftp: [directory-listing parser CPU exhaustion](https://github.com/advisories/GHSA-c475-qrg2-pj4r).
- Zod: [constrained-collection memory exhaustion](https://github.com/advisories/GHSA-mrhx-c7xc-m3w5).
- js-yaml: [repeated merge aliases](https://github.com/advisories/GHSA-h67p-54hq-rp68),
  [merge chains](https://github.com/advisories/GHSA-52cp-r559-cp3m),
  [omap resolution](https://github.com/advisories/GHSA-5p4m-2wfm-xmqj),
  [empty merge sources](https://github.com/advisories/GHSA-2883-xcg3-v3hh).
- markdown-it: [smartquotes replacements](https://github.com/advisories/GHSA-6v5v-wf23-fmfq),
  [unmatched smartquotes](https://github.com/advisories/GHSA-r7fv-28h4-cvq7),
  [inline HTML](https://github.com/advisories/GHSA-vfgh-jcmw-g37q),
  [multiline link references](https://github.com/advisories/GHSA-gfr2-rv44-r23c),
  [linkification](https://github.com/advisories/GHSA-253c-mchw-3w2r).

## Why It Exists

The compatible three-package resolution update removes installed graph
findings without changing parent stacks. A blanket audit fix selects a broader
browser/renderer migration and an out-of-range Markdown linter upgrade.
Those candidates need their own compatibility, transitive-dependency and bundle
review. The Node baseline now permits investigation of newer stacks, but does
not authorize dependency additions or incompatible upgrades.

The remaining findings and embedded sanitizers have temporary maintainer-owned
dispositions above, not permanent ignores or a claim of non-exploitability.
No audit threshold, CI/hook behavior, runtime contract or other dependency
surface changes as part of this triage.

## Suggested Cleanup Direction

1. Evaluate supported Mermaid/ZenUML releases and inspect the exact IIFE files
   loaded by the CLI, not just npm metadata. Render the diagram corpus and
   verify sanitizer and KaTeX preconditions separately.
2. Review the Puppeteer/browser installer/proxy/BiDi migration together,
   including archive extraction, downloaded browser provenance and protocol
   defaults. Obtain approval for dependency additions or incompatible changes.
3. Refresh the Markdown linter and all YAML consumers with a compatible,
   approved parent strategy; run the tracked Markdown corpus and contract
   generation checks. Do not force incompatible leaf versions.
4. Rerun the root audit and full local validation. Keep findings visible in
   the independent audit workflow while correctness scheduling remains
   separate under the existing audit policy.

## Cleanup Trigger

The repository maintainer owns this entry and the remaining remediation.
Review at least weekly under the audit guideline, at the next root tooling
refresh or relevant upstream fix, before release qualification, and immediately
on new applicable critical findings. Track the refreshed triage through
[issue #400](https://github.com/ryumiel/kiki/issues/400); the original scoped
refresh was [issue #327](https://github.com/ryumiel/kiki/issues/327).
Remove this entry only when all remaining chains and embedded-bundle findings
are resolved or their durable guidance is transferred to the appropriate owner.

## Priority

High: installation and contributor-document tooling findings remain actionable,
including embedded sanitizers that lockfile audit metadata does not inventory.

## Related Docs

- [Dependency audit guideline](../guidelines/dependency-audit-guideline.md)
- [Getting started and validation](../getting-started.md)
- [Root tooling baseline](../../package.json)
