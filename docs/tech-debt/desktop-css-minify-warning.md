# Desktop CSS Minify Warning

## Status

Accepted debt

## Affected Modules

- `desktop/`
- frontend build pipeline

## Impact

`npm run build` for the desktop frontend succeeds but still emits an esbuild CSS
minify warning about an unexpected `}`. Because the production build remains
green, this warning can blend into normal output and make future styling or
bundling regressions harder to spot during validation.

## Why It Exists

The warning predates the structured desktop error work and was left in place
because it does not currently block shipping artifacts. The error-boundary PR
kept the warning visible rather than bundling an unrelated CSS cleanup into the
same change.

## Suggested Cleanup Direction

Track the warning to the generated CSS source and either fix the offending rule
or adjust the build pipeline so the warning is eliminated or elevated more
clearly. Once resolved, keep `npm run build` warning-free so future frontend
validation has a clean baseline.

## Cleanup Trigger

Address this when touching the desktop CSS bundle, build tooling, or any PR that
needs a clean production-build signal for frontend validation.

## Priority

Low

## Related Docs

- [desktop package.json](../../desktop/package.json)
