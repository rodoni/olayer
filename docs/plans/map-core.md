# Map Core roadmap

This page tracks **work not yet delivered**, not every possible OGC service variant. For implemented behavior, use the [map guides](../guides/maps/README.md), [terrain guide](../guides/terrain.md), [architecture](../architecture/map-core.md) and [API reference](../reference/map-core.md). Historical Phase 5 decisions and commands remain in Git; the [testing record](../guides/testing.md#phase-5-production-visual-acceptance) contains the dated acceptance evidence.

## Current baseline

| Increment | Status | Boundary |
|---|---|---|
| Map Core foundation and pure WMS/WMTS/WFS/WCS builders | Complete for documented contracts | `olayer-map-core` defines bounded requests, capabilities and response models; it has no network/filesystem I/O. |
| Native and browser providers | Complete for documented service/format subsets | Native Rust uses Map Core directly. Browser providers use TypeScript request adapters aligned with those contracts. Transport, decoding and caches remain in the SDKs. |
| Phase 5: 2D/2.5D/3D integration | **Complete for the bounded contract (2026-11-29)** | Local NOAA-derived 2.5D terrain, high-contrast WMS fixture, four-key WMTS viewport and specific Windows/DX12 release workload. This is not a global-globe, maximum-input or live WCS conformance claim. |
| Phase 6: local wire-v1 compatibility | Complete for local WASM/C/package consumers | Stateless JSON request/capabilities/model operations, generated declarations/header and consumer checks; **no registry publication or release** was performed. |

### Phase 5 approval matrix and delivery split (2026-11-28)

This completed matrix is retained as a compact decision record; it is **not a list of open tasks**. The detailed fixed-scene inputs, screenshots, nine release process IDs, p50/p95 values, NoData rollback and test commands are in the [Phase 5 testing record](../guides/testing.md#phase-5-production-visual-acceptance).

| Gate | Closed result | Explicit limit |
|---|---|---|
| 5A: technical contracts | Native/browser interpretation, NoData, rollback, wire and geometry fixtures passed. | Source-derived NOAA `N60W030` bed/geoid is not a successful live GetCoverage response. |
| 5B-V: visual/depth | Fixed Windows 1280×720 2.5D high-contrast terrain/WMS fixture passed three-way capture, projected-edge and depth/alpha tests. | Real NOAA ColorHillshade contrast is diagnostic; no global/polar or arbitrary-camera assertion. |
| 5B-C: cache | Fake-worker and live Windows WMTS four-key repeat/pan/settle checks passed; CPU/GPU caches are capped at 128. | No zero-churn guarantee for a visible set larger than cache capacity. |
| 5B-P: approved release budgets | Three release runs each for pan, zoom and resize on RTX 4070 SUPER/DX12 passed: worst active frame p95 **16.18 ms ≤16.7 ms**, resize first-present p95 **17.63 ms ≤50 ms**, process peak working set **190,980,096 bytes ≤512 MiB**. | Results apply only to the fixed scene, driver, hardware and workload; CPU-side present intervals are not GPU timings. |
| 5B-F: final gates | Workspace/demo tests, strict Clippy, browser typecheck/tests, relevant pixel fixtures, formatter, docs checker and independent review passed. | Completion of this bounded increment is not package publication or general OGC completeness. |

## Next deliverable: release readiness, not publication

**Status: local compatibility checks pass; remote verification, release identity and publication remain separate.** Implementing the wire-v1 surface did not authorize pushing packages or creating a release. Keep this increment small: do not add service formats, new terrain interpretation or renderer features to a release-compatibility checklist.

1. **Freeze candidate:** select versions, release channel/registries, base commit and exact package artifacts with the release owner; inspect public API/binding inventory and changelog. No registry or credential action before explicit release authorization.
2. **Re-run compatibility consumers:** regenerate/check the C header and WASM declarations; link the external C consumer; build an isolated strict TypeScript package consumer; verify shared Rust/WASM/C request/error fixtures and the appropriate workspace/browser test gates. Any mismatch blocks release rather than being waived by a local SDK test.
3. **Publish only when separately requested:** execute the project's authorized artifact signing/tagging/registry sequence, record artifact identifiers and post-publication consumer checks. If there is no approved channel, credentials or publication request, stop after readiness verification and leave publication **Pending**.

**Local-readiness exit criterion:** the release owner has selected the candidate version, channel/registries and pinned commit; the generated header/declarations and linked C/C++ plus isolated npm consumers pass without contract drift. A green local-readiness gate still **does not authorize** publishing: tagging, signing and registry uploads require a separate explicit request. This deliverable is independent of the optional research backlog below.

### Local preflight record (updated 2026-12-05)

| Check | Observed result / remaining decision |
|---|---|
| Candidate baseline | The local run began from `main`/`origin/main` at `03b8bdbf569327d5f8fc6a72cb2076fe7a0ba7ff`; the explicit authorization to pin and push a non-release preflight commit/tag was received after local verification. GitHub Actions baseline run [#30](https://github.com/rodoni/olayer/actions/runs/46780796145) succeeded on that SHA on 2026-12-02; it does not validate the candidate fixes. CI triggers on pushes to `main` and pull requests targeting `main` (no `workflow_dispatch`); the `gh` CLI is unavailable in this environment. Candidate CI must pass on the pinned preflight commit after push. `olayer-core` declares `0.1.1`; `olayer-map-core`, `olayer-wasm`, `olayer-native`, desktop demo and npm `olayer-sdk` declare `0.1.0`. Wire-v1 remains under **Unreleased** while `0.1.0` has a dated changelog entry; release owner must select versions/channel/registries. Do not silently publish this working tree as `0.1.0`. |
| Native header and ABI | `cargo build -p olayer-native` regenerates the header; `cbindgen` emits C++ `extern "C"` guards. Rust C-ABI tests pass. The expanded external consumer calls request, capabilities and model-validation operations, including caller-buffer capacity/no-partial-write and coded-error behavior. On Windows, MSVC 2022 Community `17.14.37012.4` compiled, linked and ran it as strict C11 (`/W4 /WX`) and C++17 (`/W4 /WX`) against `target/debug/olayer_native.dll`; both passed. CI contains an Ubuntu C++ consumer step whose remote result remains pending. |
| WASM and npm artifacts | `wasm-pack build --target web` regenerated `wasm/pkg`; `wasm-pack test --node` passed 26/26 WASM tests after correcting a boundary test that contradicted Core's half-open DTED tile contract. The Chrome test runner previously skipped these Node-configured tests, so CI now runs Node. `npm run test:package` passes isolated tarball install, strict declarations, ESM/CommonJS initialization, request/capabilities/model/error wire-v1 calls and a packaged `LICENSE` identical to the root BSD 2-Clause notice (confirmed by `npm pack --dry-run --json`). Browser typecheck and full unit suite pass. |
| Remote CI / publication | **Baseline remote CI verified; candidate CI pending; no publication performed.** `origin/main` run #30 succeeded on baseline SHA `03b8bdbf569327d5f8fc6a72cb2076fe7a0ba7ff`; the local C/C++/WASM/npm compatibility changes are not in that run. An annotated `preflight/wire-v1-2026-12-05` tag and push to `main` are authorized only to pin this compatibility candidate and trigger CI; they are not a release tag or publication. Candidate CI must pass; release version/channel remain undecided. No registry upload or artifact signing is authorized by this preflight. |

## Optional future increments — activate one at a time

None of these expands the completed Phase 5 contract automatically. An increment becomes scheduled only after a concrete consuming use case, supported input/source, bounded memory/workload and pass/fail fixture have been agreed. Do not promise universal OGC or global-globe behavior as a single task.

| Candidate | Feasibility gate before implementation | Smallest deliverable and acceptance boundary |
|---|---|---|
| **WCS2 elevation from a named service** | Obtain authoritative coverage metadata and an actual bounded GetCoverage response for the exact tile/band; verify axes/CRS, registration, sample type, unit, vertical datum and NoData. A plausible layer name or the source-derived NOAA subset does not pass. | Add one opt-in declared interpretation to existing adapters; test response decoding, `h = H + N` only when correction identity/sign are verified, missing-cell rejection and atomic rollback in native/browser. Preserve generic scientific coverage as distinct from terrain. If the service is unavailable, deliver only the documented source investigation; do not claim live WCS2 conformance. |
| **World-space altitude placement** | Identify a real world-space entity/caller in the host or demo; current radar targets are screen-space egui overlays. | Use existing browser/native rendered-mesh height helpers at that caller. Test 2.5D/3D placement with offset, NoData/out-of-patch fallback and failed update; do not add controls to screen-space targets. |
| **Expanded globe/polar coverage** | Select one polar/date-line dataset, supported projection, visible extent and hardware target; define mesh/image/cache budgets and seam/occlusion pixel fixtures before modifying rendering. | Add one bounded region or projection increment with browser/native tests and visual acceptance. Full-hemisphere and polar coverage are separate deliverables; do not infer them from local two-patch antimeridian tests. |
| **Coordinated overlay LOD or additional service codecs/styles** | Demonstrate a specific consumer defect or format need and establish aggregate source-sample/triangle/byte limits. | Change one overlay/codec at a time, preserving WFS fill/outline ownership, holes, failed-update rollback and public fixed-grid defaults. Measure performance on a representative workload rather than claiming optimization from an isolated fixture. |

## Altitude follow-ups

Mesh-aware browser/native helpers and the Core's `RelativeToMesh` fallback already exist; see the [terrain contract](../guides/terrain.md). Host-specific object placement and equivalent native-demo controls are **conditional** on an actual world-space placement consumer, as described above.

## Acceptance rules for new increments

Keep `olayer-core` and `olayer-map-core` free of network/filesystem dependencies. Make units, CRS axes, registration, datum and missing samples explicit; bound decoded bytes, samples and retained CPU/GPU resources. A pure request test does not prove transport behavior, and a GPU pixel test does not prove service metadata or production budgets. Before coding, write the exact source/fixture and error, rollback, pixel and performance criteria. Run targeted tests first, then applicable gates: `cargo test --workspace --exclude olayer-desktop-demo`, `cargo clippy --workspace --exclude olayer-desktop-demo --all-targets -- -D warnings`, demo tests when changed, `wasm-pack build --target web` when bindings change, browser typecheck/tests, `cargo fmt --all -- --check`, `python tools/check-docs.py` and `git diff --check`. Record exact outcomes in the [testing guide](../guides/testing.md); do not change a completed milestone's scope to make an unrelated extension appear done.
