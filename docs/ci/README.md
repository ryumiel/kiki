# CI

Bucket index for `docs/ci/`: the CI pipeline's architecture and operating notes — what runs, when it runs, and what to do when a job misbehaves ([AFDS §5.12](../guidelines/documentation-standard.md)). This file lists exactly the bucket's files, alphabetically by filename. The workflow definitions themselves are authoritative and live in [.github/workflows/](../../.github/workflows/).

| Document | What it covers |
|---|---|
| [lfs-bandwidth-optimization.md](lfs-bandwidth-optimization.md) | How the pipeline seeds and reuses the Git LFS cache instead of pulling objects in every job |
| [pipeline-architecture.md](pipeline-architecture.md) | The jobs the CI and documentation workflows run, what triggers them, and how they are gated |
