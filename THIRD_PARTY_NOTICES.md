# Third-Party Notices

Vectorin incorporates or adapts the following open-source components:

## 1. Smooth Upload Dropzone
Adapted from "Smooth Upload Dropzone" (`https://transitions.dev/studio.html?id=cUy8TSmfW8b`).

## 2. Heroicons
Upload and checkmark SVG icons from Heroicons (`https://heroicons.com`).
Copyright (c) Tailwind Labs, Inc.
Licensed under the MIT License.

## 3. Vector Tracing Architecture & Editor Design
Vectorin is built with a native multi-core Rust architecture:
- A native multi-core Rust tracing engine (`rayon`).
- A cross-platform Rust HTTP host (`axum` + `rust-embed`).
- Cross-platform font shaping and text-to-Bezier outlines (`fontdb`, `rustybuzz`, `unicode-bidi`).
- Cross-browser file/folder dialogs (`rfd`) with native fallback.
- 5-language localization (Indonesian, English, Arabic RTL, Japanese, Simplified Chinese).
- Optional multi-provider AI Vector assistant with OS keyring integration.

## 4. Rust Crate Dependencies
All Rust dependencies declared in `Cargo.toml` are distributed under their respective open-source licenses (MIT / Apache-2.0 / BSD). Inspect `Cargo.toml` or run `cargo license` for the complete dependency license graph.
