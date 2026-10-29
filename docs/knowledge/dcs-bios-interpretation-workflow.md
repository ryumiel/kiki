# Interpreting DCS-BIOS cockpit outputs

This guide records the investigation method used for the F-14B, so a new
control or aircraft can be investigated without repeating the same assumptions.
It concerns external DCS/exporter evidence. The
[adapter architecture](../../crates/kiki-dcs/src/dcs_bios/architecture.md) owns
runtime behavior, the [contract registry](../../contracts/README.md) owns
interface authority, and the [F-14B evidence](f14-gauge-reconstruction.md) owns
the established aircraft-specific mappings and their limits.

## Start with a bounded claim

Choose an aircraft variant, crew station and output, then state what the result
will mean: a displayed quantity, selected setting, literal lamp, control
position, or physical aircraft state. These claims need different evidence.
A fuel counter can show a quantity without proving loaded fuel; a radio selector
can show a channel without proving reception. A momentary button can be pressed
without proving the commanded action completed.

Inventory the installed catalog before searching for new signals. Keep every
output index, including suffixes and separate string/integer outputs. Compare
candidate identifiers with the aircraft profile, and classify duplicates,
composite constituents, animation-only inputs and genuinely missing readings.
An unpromoted raw output is not automatically a missing conversion.

Record the active Saved Games exporter, installed DCS version, aircraft variant,
crew station and relevant livery. A sibling checkout can explain source, but it
does not establish what the running simulator exports. Preserve original source
hashes and local patch provenance before deriving a mapping.

Record deployment separately from interpretation. The F-14 evidence identifies
local exporter fixes used by the inspected installation; a matching profile is
not itself an installer for those fixes. A reproducible release needs the
corresponding exporter changes and installation/rollback instructions as well as
the reconstruction code.

## Trace each representation

The useful chain is:

```text
catalog output -> exporter/helper -> decoded raw value -> draw argument
               -> model animation and visible scale -> interpreted reading
```

Follow it in both directions. Start at the catalog identifier to find the Lua
export declaration and helper implementation; start at the cockpit label to
find its draw binding, animation and artwork. Agreement between these paths is
stronger evidence than either an identifier name or a visually plausible value.

The following are examples of the evidence to collect, not a complete file or
field inventory. The concrete source identities and output definitions live in
the [F-14 runtime profile](../../contracts/aircraft/f-14/gauge-reconstruction.json).
The [F-14 evidence data](f14-gauge-evidence.json) separately preserves validation
narratives, empirical derivations and geometry provenance.

| Evidence | What it establishes |
|---|---|
| Installed JSON catalog | Wire type, output index, address, mask, shift, maximum and string length |
| Aircraft export declaration and helper implementation | Getter source, argument domain, normalization, rounding, inversion and threshold behavior |
| Cockpit draw and clickable/input bindings | Argument identity, control detents and command semantics |
| Model animation, material, UV coordinates and active artwork | Motion direction, transform order, printed scale, numeral order and visibility |
| Aircraft manual, with section/page | Units, operating meaning, effective indication range and simulation limitations |
| Synchronized cockpit observation | What the installed simulation actually displayed for the captured input |

For an exporter that linearly encodes argument range `[a, b]` into integer
maximum `M`, the candidate inverse is `a + raw / M * (b - a)`. Verify that the
helper really uses that encoding before applying it. The result is an argument,
not necessarily an engineering value. A linear argument can drive a nonlinear
scale, a rotating card, a clipped window or a coupled mechanism. Packed enums,
rounded getters and strings require their own decoding.

Keep raw, normalized export fraction, draw coordinate and interpreted reading
separate in evidence. Retain quantization intervals where endpoint or carry
behavior depends on which source values can produce an integer bin.

## Register the visible indication

Use printed ticks and labels to relate geometry to values. Inspect scale
endpoints, direction, nonlinear segments, masks and wrap points. For a moving
scale, identify both the scale and pointer inputs. For attitude or compass
instruments, inspect parent transforms and the fixed reference before deriving
sign or rotation order. A similar-looking instrument at another crew station
can have a reversed animation or different trim geometry.

ModelViewer is useful for comparing controlled argument poses against the
visible scale. Record model, livery, camera and argument values for repeatable
comparisons. An unreadable face can be a camera, material or tone-mapping issue;
it is not evidence that the argument has no effect. A computed projection is
not an occlusion-correct renderer observation. Model poses establish geometry,
not when the live simulation chooses a pose.

Manual limits and printed display limits answer different questions. Preserve a
readable indication outside the normal operating range when its mapping is
supported, and qualify its meaning. Do not invent physical-unit calibration for
a display displacement: the F-14 slip ball, for example, supports projected ball
widths without establishing sideslip angle.

When only empirical observations establish a curve, identify fitted samples,
independent holdout samples, readable precision and any extrapolation. Arithmetic
precision is not instrument accuracy. Source/model evidence can establish a
complete scale without requiring the user to visit every operating point; live
testing should resolve an actual uncertainty rather than repeat established
geometry.

## Check selector order, polarity and lamps

Compare exported indices with draw values and visible labels. Keyboard command
values are inputs to a device, and need not equal its resulting draw values.
For example, command values `-1/+1` do not prove that a binary exported selector
has a signed draw domain. Limited rollers can also use only part of a normalized
range. Do not rescale those raw digits into a different numbering scheme.

Verify each detent in order and identify spring returns, covers, nonfunctional
positions, aliases and variant differences. Use artwork/model registration when
source labels disagree. The F-14 countermeasure load-type roller required that
comparison; copying a keyboard-action label order would have been wrong.

Read the lamp helper itself. An output may represent a threshold, inverted
threshold or a narrow gated animation zone. After the helper has produced a
Boolean, the runtime should interpret that exported Boolean; it should not
apply a second guessed analogue threshold. Multiple independent lamps do not
necessarily form an exclusive mode selector. Missing, dark or conflicting lamps
cannot establish a unique selected mode without supporting behavior evidence.

## Reconstruct counters from the mechanism

First distinguish discrete selector digits from animated drums. Discrete digits
can be combined by verified place values. Animated drums require numeral
registration, rotation direction, a fine-reading scale and carry behavior.

Higher-order drums can legitimately be off center while the lower-order display
is steady and readable. For a registered forward decimal mechanism, the
preceding numeral can be obtained with floor only after selecting a consistent
carry branch using lower-order phase and quantization. Reverse rotation needs
its own coordinate treatment. Neither rounding every drum independently nor
flooring every raw fraction is a general reconstruction rule.

Test both sides of numeral transitions and full wraps, including higher-order
carries. Preserve fractional fine readings where the scale supports them, such
as distance between labelled values. Distinguish ambiguous numeral seams from
ordinary off-center travel. A fixed digit-center tolerance or a fixed final
portion of the lower cycle should not reject an otherwise supported mechanism.

Compare any exporter composite getter with the constituent drums. A disagreement
may expose the getter's independent rounding rather than invalidate the display.
Identify which inputs are required and which are diagnostic. The existing
[counter implementation](../../crates/kiki-dcs/src/dcs_bios/reconstruction/counters.rs)
contains the F-14 conventions and explicit qualifications; reuse it for another
instrument only after establishing matching numeral geometry and mechanism.

## Capture the uncertainty that remains

Use the [capture runbook](../tools/gauge-capture.md) for passive F-14B acquisition.
Keep packet data, source fingerprints, operating conditions, cockpit image/video
references and visible readings together. Include timestamps and uncertainty.
For coupled inputs, confirm that all required inputs were received; latest
completed records do not constitute an atomic simulator snapshot. Receive
timestamps alone do not prove synchronization with an image or detect packet
loss. Zero packets establish no live reading.

Prefer passive observation first. A deliberate control movement or temporary
probe should have a specific question, bounded capture and restoration plan.
Do not infer that an action succeeded from an attempted input. Preserve the
distinction between a live observation, a rendered model comparison, a source
derivation and an estimate transferred from matching geometry.

Keep proprietary source assets in the user's installation. Durable repository
evidence can retain relative paths, hashes, argument bindings, derived tables,
manual citations, reproduction instructions and limitations without copying the
whole aircraft installation. Local investigation captures can support review,
but a future contributor should not need an unavailable session directory to
understand the adopted conversion or its unresolved assumptions.

## Promote with source and receipt checks

Bind each reading to its exact catalog output and required dependencies. Shared
exporter/aircraft checks and instrument-specific asset checks have different
scopes: a changed texture should affect readings that actually depend on that
texture, not unrelated source-defined switches. A changed source fingerprint
calls for comparison and renewed evidence, not merely replacing the expected
hash until checks pass.

Test valid readings and unavailable paths: missing or expired receipts, wrong
aircraft, changed output specifications, missing required assets, invalid indices,
OFF/test context, wraps and quantized boundaries. Keep optional context separate
from required validity. Avoid using absent power/reception knowledge to suppress
a literal readable display unless the interpretation requires it.

Review every restriction against the question it answers. Exact endpoints,
centered drums, old-getter agreement and operational limits have each been too
strict for some F-14 indications. Removing such a restriction does not remove
source compatibility, complete required inputs or ambiguity checks. State the
remaining qualification rather than presenting an estimate as measured truth.

Have an independent reviewer trace the proposed mapping and challenge the sign,
scale, units, dependencies and rejection cases. Resolve findings, rerun affected
tests and review changed conclusions. Offline fixtures prove implementation
behavior; packet replay proves the publication path for inputs present in that
capture. Neither establishes cockpit accuracy by itself. Keep runtime mappings,
guards and consumer qualifications in the runtime profile; keep investigation
narratives and derivations in the aircraft evidence artifact. Join them with
stable channel/source IDs, and use shared qualification/validation references
for repeated text. Update both artifacts and owning implementation documentation
together, then verify
that runtime publication carries raw evidence, interpretation and unavailable
states through consumers.

## Applying the method to another aircraft

The investigation method transfers; the current implementation is F-14B-specific.
[GaugeReconstructor](../../crates/kiki-dcs/src/dcs_bios/reconstruction.rs) embeds
the F-14 profile, loads F-14 source paths, checks F-14B identity and dispatches
reviewed identifier-specific algorithms. The capture wrapper and replay example
also use this implementation. Adding a different JSON file alone does not add
another aircraft, and this guide does not claim a generic profile loader exists.

For another aircraft, establish its exporter/helper contract and source identity
first, then investigate one representative reading end to end. Decide the
required aircraft-selection and profile-loading changes through the repository's
normal interface process. Reuse algorithms only where domain, orientation,
geometry, dependency roles and semantics match. Keep different variants and crew
stations separate until source evidence justifies sharing. Retain an explicit
coverage disposition for supported, qualified, raw-only and unresolved outputs,
so the next investigation starts from evidence rather than from assumptions.
