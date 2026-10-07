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
of the shipped Core, audio, Rio, Desktop or VR dependency graph, but developer
and CI execution remains a meaningful exposure.

The 2026-10-07 audit after the scoped updates in
[issue #327](https://github.com/ryumiel/kiki/issues/327) reports 24 affected
packages (18 high, three moderate, three low), down from 31. These counts
include propagation through parent packages; they are not counts of independent
advisories. Reproduce the current result with
`npm audit --audit-level=moderate --json` at the repository root. Its nonzero
exit remains visible; this debt entry is not an audit exemption.

The table groups the remaining findings by actual consumer. Paths begin at the
root package unless otherwise stated; the lockfile owns the complete graph.

| Chain and remaining findings | Consumer and exposure | Deferred remediation |
| --- | --- | --- |
| Mermaid CLI → Mermaid: configuration and rendering advisories; Mermaid / markdownlint → KaTeX | Mermaid renders repository Markdown to SVG in Chromium. PR input reaches this tool, and the validator currently launches Chromium without its sandbox. KaTeX's advisory additionally requires prototype pollution or influenced option prototypes. | Mermaid fixes begin at 11.16.1; inspect renderer and bundled dependency changes. KaTeX's fix is 0.18.2, outside the current 0.16 ranges. Validate actual browser bundles, not just the installed dependency graph. |
| Mermaid CLI → Puppeteer/core → browsers → extract-zip | Browser acquisition extracts downloaded archives. This is installation exposure rather than Markdown parsing. | No patched extract-zip version is listed for the reported findings. Puppeteer 25 removes the extraction chain but changes Node and installation requirements. |
| browsers → proxy-agent → pac-proxy-agent → get-uri → basic-ftp | Browser acquisition can process proxy/PAC configuration and remote resources. Ordinary diagram rendering does not prove that FTP paths execute. | A repaired basic-ftp version falls outside get-uri's existing range. Review supported parent upgrades and proxy behavior together. |
| markdownlint-cli2 → globby / micromatch → braces; ZenUML → Tailwind → chokidar / fast-glob / micromatch → braces | Linting uses explicit Git-tracked filenames. Tailwind compiler/watch operations are not invoked by root scripts; their presence is not proof of execution during diagram rendering. Attacker-controlled glob conditions need separate review. | No patched braces version is listed. A linter upgrade alone does not prove removal: 0.23.3 still depends on micromatch 4.0.8. Review replacement parent chains and exposure. |
| markdownlint-cli2 → js-yaml / markdown-it; json-schema-to-typescript and configuration loaders → js-yaml | The linter parses PR Markdown with JSON configuration; contract generation uses repository JSON schemas. YAML parsing findings need their specific input conditions rather than a claim that all documents execute YAML paths. | markdownlint-cli2 0.21.0 pins affected parsers exactly. Its suggested 0.23.3 upgrade changes parser majors and requires Node 22. |
| Mermaid CLI → ZenUML → Tailwind → postcss-selector-parser | Inherited CSS compiler tooling; direct compiler execution is not established by root scripts. | The full fix requires selector-parser 7.1.6, outside the current 6.x parent constraint. Review the owning compiler/renderer stack. |

Scoped lockfile updates remove the installed graph findings for ws, DOMPurify,
ip-address, linkify-it, nanoid, PostCSS and source-map-js. Root ws is used by
Puppeteer's DevTools transport; tracked root code does not import npm ws
directly. DOMPurify's lockfile update does not establish that every published
Mermaid/ZenUML browser bundle has incorporated the repaired code.

## Why It Exists

The narrow update changes seven existing resolutions, with no new packages,
manifest range changes, overrides or audit ignores. A blanket audit fix also
selects Puppeteer 25 and substantially reshapes the graph. Mermaid CLI 11.17.0
permits that peer, but Puppeteer 25 requires Node 22.12 or newer while the
current documentation CI selects Node 20. The suggested markdownlint-cli2
0.23.3 also requires Node 22 and lies outside the declared 0.21 range.

A renderer-only Mermaid update is possible within the declared major range,
but the inspected 11.17.2 resolution adds transitive packages. It remains a
separate scoped candidate with dependency approval and rendering/bundle
verification, rather than being coupled to the browser migration.

## Suggested Cleanup Direction

1. Review the Mermaid renderer update independently, including new transitive
   packages, bundled sanitizers, diagram corpus rendering and KaTeX constraints.
2. Coordinate the browser installer and Markdown linter upgrades with the
   supported Node floor. Obtain approval for dependency additions or CI/hook
   changes before applying them. Check browser downloads, archive extraction,
   proxy configuration, CLI behavior and the tracked Markdown corpus.
3. Reassess unresolved glob and compiler paths against their advisory input
   conditions. Prefer supported parent upgrades over forced incompatible leaf
   overrides. Do not describe a newer but still affected version as a fix.
4. Rerun root audit, documentation/tooling checks and required local validation.
   Remove this entry when the remaining findings are resolved or have a
   separately reviewed evidence-based disposition.

## Cleanup Trigger

Review at the next root tooling refresh or supported Node-version change,
whichever occurs first, and immediately when a supported parent release removes
an affected chain. The owner of that dependency change should recheck advisory
ranges and published browser bundles before claiming remediation. Track follow-up
execution through the repository issue tracker, starting from #327.

## Priority

High: the remaining high-severity installation and document-tooling findings
need explicit follow-up despite their separation from shipped application code.

## Related Docs

- [Dependency audit guideline](../guidelines/dependency-audit-guideline.md)
- [Getting started and validation](../getting-started.md)
- [Mermaid advisory](https://github.com/advisories/GHSA-c4c3-pg64-4m4v)
- [KaTeX advisory](https://github.com/advisories/GHSA-238p-pmpm-9mq7)
- [Archive extraction advisory](https://github.com/advisories/GHSA-jmr9-qjv8-65gv)
- [FTP advisory](https://github.com/advisories/GHSA-c475-qrg2-pj4r)
- [Braces advisory](https://github.com/advisories/GHSA-vfj7-8cjw-p6xm)
- [YAML advisory](https://github.com/advisories/GHSA-2883-xcg3-v3hh)
- [Markdown parser advisory](https://github.com/advisories/GHSA-253c-mchw-3w2r)
- [Selector parser advisory](https://github.com/advisories/GHSA-rj75-hqrm-r3gf)
- [Puppeteer 25 manifest](https://github.com/puppeteer/puppeteer/blob/puppeteer-v25.0.0/packages/puppeteer/package.json)
- [markdownlint-cli2 0.23.3 manifest](https://github.com/DavidAnson/markdownlint-cli2/blob/v0.23.3/package.json)
