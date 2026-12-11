# Changelog

## [Unreleased]

### Added

- The `scarp` gem: a gem for each of macOS on Apple silicon and Linux (x86_64, aarch64, glibc 2.35 or later) with the prebuilt `scarp` binary, and a gem of the `ruby` platform that says which platforms have a binary.
- `Scarp.check`, which runs `scarp check --format=json` and returns the document as `Scarp::Result` and the `Data` values under it, with RBS signatures in `sig/`.
- `Scarp.executable` and `Scarp.command_env`, for a tool that runs the binary itself, such as `scarp serve`.
