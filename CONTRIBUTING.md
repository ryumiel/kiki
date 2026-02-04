# Contributing to Jarvis

Thank you for contributing! This project follows the AFDS v1 governance rules.

## Documentation and Conventions

Please refer to [AGENTS.md](AGENTS.md) for detailed instructions on:
- Golden Path (end-to-end flow)
- Setup, run, and test commands
- Commit message conventions (Conventional Commits)
- Repository map and documentation process

## PR Checklist (Documentation)

Before submitting a Pull Request, please ensure you have completed the following documentation tasks:

- **Interface changed?**
  - Update authoritative JSON schemas in `shared/contracts/`.
  - Update WebSocket protocol and message definitions in `docs/ipc/`.
  - Update relevant end-to-end tests in `tests/e2e/`.
- **Docs or code moved?**
  - Update [MAP.md](MAP.md) to reflect the new locations.
- **New module added?**
  - Add breadcrumb documentation in the module's parent directory or relevant overview file.
- **New tricky logic?**
  - Add a deep dive note in the `.context/` directory and link it from the primary documentation.

## Third-Party Code

The `third_party/` directory contains submodules (e.g., `dcs-bios`) which have their own contributing guides. Do not apply these project rules to those submodules; follow their respective upstream guidelines.
