# Go Review Checks

Use the [common review priorities](code-review-guideline.md),
[testing guideline](testing-guideline.md) and
[Go Code Review Comments](https://go.dev/wiki/CodeReviewComments) when reviewing Kiki
Rio.

## Package boundaries

Keep one module under `kiki-rio/`. The entry point selects configuration, starts the
listener and reports the exit result. Internal packages follow responsibility and
dependency direction.

Check wire changes against the root [contract registry](../../contracts/README.md) and
shared fixtures. Apply the thin-entrypoint and boundary principles from the
[Rust build guidelines](rust-build-and-crate-boundaries.md).

## Errors

Return errors from external input, connection and provider operations. Preserve
inspectable causes with wrapping when a caller needs to distinguish them. Use
`errors.Is` or `errors.As` for those decisions.

Map state conflicts to wire results such as `busy` and `not_ready` in the protocol
handler. Keep credentials, prompts and microphone contents out of errors and logs. See
the [Rust review checks](review-rust.md) for the repository's error propagation
principle.

## Goroutine lifetime

Identify who starts each goroutine, cancels it, releases blocked I/O and joins it.

Check service, conversation and attachment lifetimes separately. Disconnect retires
attachment media while the service owns the open conversation. Test shutdown with an
open connection and prove completion through return signals.

## PCM ownership

Check ownership at capture, decode, provider input and output. With a serial reader,
send distinct consecutive chunks and verify the earlier bytes survive reuse.

When a producer hands a slice to another goroutine, verify exclusive ownership or a
copy before the backing array is reused. In that case, hold the first chunk across the
next read and compare both sample sequences.
