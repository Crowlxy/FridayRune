# Rune dependency snapshot

Source: https://github.com/anomalyco/rune/tree/5cbe0f9c7a6f9e47b21dd338f25277be0951e1a1/crates/rune (MIT).

This directory carries the Rune library source, build script and shaders. Workspace
dependencies in Cargo.toml are made explicit. Rune sibling crates use the
original pinned Git revision. Friday excludes this package from its workspace.
Upstream standalone examples and test fixtures are omitted.

Windows: transparent surfaces now bypass the video-layer alpha transition policy.
A refused alpha transition stays latched until a new surface configures the policy.
