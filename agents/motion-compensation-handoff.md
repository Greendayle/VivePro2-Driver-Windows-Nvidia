# Motion compensation / frame synthesis — offline architecture hand-off

**Status:** the CPU reference, D3D11 compute backends, and pass-through DirectMode 009 adapter
are implemented and compile for Windows. Seven Windows tests, including synthetic D3D11
device execution and pixel readback, pass under Wine. No HMD or native SteamVR presentation
has validated the live frame-flow model. The direction remains a vendor-neutral synthesis core
using OpenXR's `XR_EXT_frame_synthesis` contract, with OpenVR compatibility retained.

## Executive summary

HTC's supplied runtime contains two vendor-specific motion-estimation paths:

- NVIDIA Optical Flow (NvOF), through D3D11 and D3D12.
- AMD LiquidVR, through `amdlvr64.dll` and its `ALVRInit` factory. **`ALVR` in these
  classes means AMD LiquidVR, not the open-source ALVR streaming project.**

Reimplementing both vendor SDK paths is unnecessary for the first replacement. OpenXR SDK
1.1.65 provides `XR_EXT_frame_synthesis`, a multi-vendor application/runtime contract with
motion-vector and depth swapchains, pose delta, vector scaling, and relaxed application
frame intervals. Use that contract for the internal input model and for a future OpenXR
front end. The synthesis algorithm and presentation scheduler remain our responsibility.

OpenXR is not a drop-in repair for OpenVR async presentation. OpenVR applications still
need the existing SteamVR/DirectMode correctness work, and OpenXR applications can only use
the extension when the active runtime actually implements it.

## 1. HTC setting and IPC path

Reference binaries under `VIVEDriver/App/ViveVRRuntime/ViveVR/`.

### Server

`ViveVRServer.exe`, function `0x140029b80`:

- Stores the flag in server object offset `+0x36cc`.
- Builds a six-byte payload: two-byte `0x100a`, followed by a 32-bit flag.
- Sends it to the compositor through server object `+0x3638`.
- Logs `Send MotionCompensationFlag to compositor %d`.

Callers are at `0x14002635b`, `0x14005383f`, and `0x140053d36`. The generic internal
command handler also has a `DisableMC` debug command path.

The compositor receive handler is **not yet identified**. A raw `0x100a` immediate search
did not find a switch case; the two-byte value may be a wire header rather than a direct
C++ switch discriminant. Do not assume the six-byte payload is a stable public protocol.

### Compositor state

Relevant RTTI classes in `ViveVRCompositor.exe`:

- `Motion::IMotionCompensationHandler`
- `Motion::D3D11MotionCompensationHandler`
- `Motion::D3D12MotionCompensationHandler`
- `Motion::IMotionEstimator`
- `Motion::ALVRMotionEstimator` (AMD LiquidVR)
- `Motion::D3D12MotionEstimator`

There is also a `DisplaySettingHandler` string and a large `DisplaySetting` configuration
path. Mapping the wire flag to the handler's mode field is still open.

## 2. Recovered vtables

Recovered by parsing MSVC RTTI type descriptors, complete object locators, and vtable
back-pointers. Addresses are image VAs with the default image base.

| Class | vtable | Slots |
|---|---|---|
| `IMotionCompensationHandler` | `0x1401bb200` | `0x1400b1bd0`, `0x14016cf44`, `0x14016cf44` |
| `D3D11MotionCompensationHandler` | `0x1401b8800` | `0x1400aa5e0`, `0x1400ab830`, `0x1400abba0` |
| `D3D12MotionCompensationHandler` | `0x1401b8b88` | `0x1400ae3b0`, `0x1400ab830`, `0x1400aed10` |
| `ALVRMotionEstimator` | `0x1401b8928` | `0x1400ac4d0`, `0x1400acc20`, `0x1400ad3b0`, `0x1400acf00` |
| `D3D12MotionEstimator` | `0x1401b8bd0` | `0x1400af180`, `0x1400af2c0`, `0x1400b0290`, `0x1400b0140` |

Rizin/rz-ghidra names the third handler slot `virtual_16` (byte offset 0x10), consistent
with three virtual methods including destruction/cleanup. Method names beyond that are
inferred from behavior and should not be treated as original symbols.

## 3. Vendor-specific initialization

### AMD LiquidVR

`ViveVRCompositor.exe`, `0x1400ac990`:

1. Loads `amdlvr64.dll`.
2. Resolves `ALVRInit` and initializes a factory.
3. Creates an AMD LiquidVR D3D11 device.
4. Creates a compute context and fence.
5. Creates **two motion estimators**, one per eye, using the configured width/height.
6. Queries each estimator's capabilities and rejects insufficient input dimensions.

The estimator keeps a double-buffer selector at object offset `+0x220`. Its execute method
accepts four texture-like arguments, binds internal resources, and toggles that selector.
One path computes a dimension with `width * 0.03125` (1/32) and performs a fence wait.
The exact semantic names of the four inputs are not yet proven; likely candidates must be
checked against call sites rather than guessed from argument order.

### NVIDIA

Embedded source/assertion strings identify NVIDIA's NvOF SDK files and APIs:

- `NvOFD3D11.cpp`, `NvOFD3D12.cpp`, `NvOFD3DCommon.cpp`.
- `nvOFGetSurfaceFormat*D3D11/D3D12`.
- `nvOFGetCaps`, `nvOFInit`, `nvOFExecute`, and `nvOFExecuteD3D12`.
- Input/output format negotiation, output grid sizes, ROI support, and D3D12 fences.

The compositor checks optical-flow support and a minimum driver version. Reusing the NvOF
SDK is possible as a later optimization, but should not define the replacement's input
format or scheduling contract.

## 4. Handler frame-flow observations

### D3D11 execute (`0x1400abba0`)

- Runs its motion-vector processing when handler mode at `+0x10` equals `4`.
- Uses a frame/eye selector at `+0x104`.
- Processes two eyes in a loop.
- Maps/copies estimator output, then unmaps it.
- Uses dimensions rounded up to 16-pixel blocks.
- Updates per-eye texture resources through a helper at `0x1400a9ed0`.

This is evidence for block-based motion-vector postprocessing and double-buffered per-eye
resources. It is not yet evidence for the complete final image-synthesis sequence.

### D3D12 execute (`0x1400aed10`)

- Selects an estimator using the same frame/eye selector at `+0x104`.
- Calls its virtual execute method with several per-frame resources and a shared helper
  object returned by `0x1400b1710`.

The final color/depth/motion-vector composition and presentation call still need to be
traced from these handlers' callers.

## 5. Shader/procedure inventory

No standalone shader files were shipped in the compositor Resources directory. Relevant
procedures are embedded in the executable:

| String | VA | Likely role (to verify) |
|---|---:|---|
| `DepthMapGenerator` | `0x1401c97a0` | Depth conversion/reprojection procedure |
| `DepthMap` | `0x1401c97d8` | Depth resource |
| `InitialMotionVector` | `0x1401ba7d0` | Camera/depth-derived initial vectors |
| `MotionEstimator` | `0x1401c9698` | Vector estimation/refinement |
| `LeftMotionVector` / `RightMotionVector` | `0x1401d1ad8` / `0x1401d1ae9` | Per-eye output/debug views |
| `MotionVectors[0]` / `[1]` | several | Per-eye shader resource bindings |
| `EnableContentDepth` | `0x14017fef8` | Application content-depth enable |
| `Show Motion Vectors: %d` | `0x140187710` | Diagnostic visualization |

Next RE step: identify the procedures containing these strings, recover their constant
buffer layouts, and determine whether source HLSL, DXBC, or only debug names are embedded.

## 6. OpenXR vendor-neutral contract

Provided SDK: `openxr-sdk`, OpenXR 1.1.65.

`XR_EXT_frame_synthesis` (`include/openxr/openxr.h:6770-6802`) extends each
`XrCompositionLayerProjectionView` with:

- `motionVectorSubImage`.
- `motionVectorScale` and `motionVectorOffset`.
- `appSpaceDeltaPose`.
- `depthSubImage`.
- `minDepth`, `maxDepth`, `nearZ`, and `farZ`.
- `XR_FRAME_SYNTHESIS_INFO_USE_2D_MOTION_VECTOR_BIT_EXT`.
- `XR_FRAME_SYNTHESIS_INFO_REQUEST_RELAXED_FRAME_INTERVAL_BIT_EXT`.

`XrFrameSynthesisConfigViewEXT` reports the recommended motion-vector image dimensions.
`XR_FB_space_warp` is deprecated by this extension. `XR_KHR_composition_layer_depth` and
`XR_MSFT_composition_layer_reprojection` provide simpler intermediate depth-reprojection
options.

The supplied HTC `ViveOpenXR.dll` advertises `XR_KHR_composition_layer_depth`; no
`XR_EXT_frame_synthesis` or `XR_FB_space_warp` extension string was found. A couple of FB
space-warp structure-name strings exist, but do not establish extension support.

## 7. Recommended architecture

Use a vendor-neutral internal frame structure mirroring `XrFrameSynthesisInfoEXT`:

```text
FrameSynthesisInput {
    color[2], optional depth[2], optional app_motion_vectors[2],
    rendered_view_pose[2], target_view_pose[2], app_space_delta_pose,
    projection and depth conventions,
    rendered_display_time, target_display_time,
    flags { has_depth, has_app_motion_vectors, use_2d_motion_vectors,
            request_relaxed_frame_interval }
}
```

Components:

1. **Synthesis core:** vendor-neutral compute shaders. Start with D3D11 because the current
   Windows OpenVR path uses shared D3D textures and the test GPU is AMD. Keep D3D12/Vulkan
   behind the same interface.
2. **Motion-vector source:** consume application vectors when supplied. Add camera/depth
   vector generation as the first fallback. Optical-flow estimation is a later optional
   fallback for applications without depth/vectors.
3. **Scheduler:** owns relaxed application cadence, target display times, history, and
   exactly-once presentation accounting. Keep this separate from the shader algorithm.
4. **OpenVR adapter:** preserves current applications. OpenVR supplies color, optional
   depth, projection, and pose; it does not supply the full OpenXR frame-synthesis contract.
5. **OpenXR adapter:** advertises `XR_EXT_frame_synthesis` only after swapchain formats,
   timing, and presentation are implemented. An API layer alone cannot reliably add the
   relaxed-frame-interval behavior to an unaware runtime.

This keeps the OpenXR data model without requiring a full OpenXR runtime rewrite before
the algorithm and scheduler can be tested.

## 8. Offline implementation sequence

1. Define `FrameSynthesisInput` and strict pose/depth/vector conventions.
2. Recover the remaining HTC call chain and embedded shader layouts where useful.
3. Implement a standalone D3D11 compute prototype with synthetic and recorded frames.
4. Test pure camera rotation, translation with depth, disocclusion, missing depth, and
   history reset numerically.
5. Add frame scheduling with synthetic timestamps; test relaxed cadence and history resets.
6. Only then connect the prototype to DirectMode 009 behind a disabled-by-default switch.
7. Add the OpenXR adapter after the core and scheduler pass offline tests.

## 9. Headset-gated validation

- End-to-end photon latency and actual scanout cadence.
- Judder, ghosting, disocclusion artifacts, and comfort.
- Lens distortion/timewarp interaction.
- Real application frame misses and recovery.
- Async flags and presentation counters matching the selected mode.
- GPU-specific formats, synchronization, and driver behavior.

## Immediate next action

Recover the D3D11 handler's callers and the four estimator input semantics, while defining
the OpenXR-shaped standalone input API in parallel. This produces the integration boundary
and a shader prototype without depending on HMD availability.

## 10. Existing native contracts and offline reference implementation

### OpenXR-MotionCompensation repository

`OpenXR-MotionCompensation` is an OpenXR API layer for **motion-rig pose
compensation**. It modifies `xrLocateViews`, `xrLocateSpace`, and related poses to cancel
physical simulator movement. It does not implement frame synthesis, depth reprojection,
or optical flow. Its `.cs` files are C# IPC declarations, not compute shaders.

Reusable components include the OpenXR API-layer dispatch framework and the MIT-licensed
D3D11/D3D12 swapchain, shared-texture, and fence plumbing originally written by Matthieu
Bucchianeri. The repository root is LGPL-2.1 while several graphics/framework files carry
MIT notices, so reuse must preserve the per-file licenses.

### OpenVR 2.18.4 native motion submission

Current `openvr` headers provide a native SteamVR path:

- `VRTextureWithMotion_t`, extending pose + color + depth with a motion-vector texture and
  application-space delta.
- `Submit_TextureWithMotion = 0x200 | Submit_TextureWithPoseAndDepth`.
- `Submit_FrameDiscontinuity` to prevent synthesis across history resets.
- `steamvr.appMotionVectors`, depth-reprojection, motion-smoothing, and reference-alignment
  settings.

OpenVR's application-space delta is the inverse of OpenXR's `appSpaceDeltaPose`.
SteamVR's built-in motion smoothing is therefore the preferred implementation on runtimes
that support these submissions correctly. The driver defaults contain only `vivepro2.*`
settings and deliberately do not override `steamvr.appMotionVectors` or other global/app
SteamVR options; set those in `steamvr.vrsettings` when testing.

The Rust OpenVR bindings were updated with these contracts. Their pre-existing pose/depth
Rust structs omitted C++ base subobjects; those layouts were corrected and 64-bit sizes
are checked at compile time (`WithMotion` = 200 bytes).

### CPU reference crate

`crates/frame-synthesis` is an executable, hardware-independent reference model:

- `Image<Color>` and normalized top-left UV conventions.
- `Mat4` clip/world transforms.
- Application motion-vector sampling with scale/offset and bilinear color sampling.
- Depth/pose fallback using forward splatting, a target depth buffer, nearest-color
  disocclusion filling, and explicit uncovered-pixel accounting.
- A relaxed application/synthesis scheduler with history-discontinuity reset.
- `src/main.rs` exercises identity reprojection, translated camera depth, application
  vectors, disocclusion filling, relaxed cadence, and history reset without a headset.

Run:

```sh
cargo run -p frame-synthesis
```

This is a correctness model, not a production compositor. Forward splatting and bounded
nearest-hole filling are intentionally simple. It does not yet estimate optical flow for
independently moving objects, perform lens-distortion-aware warping, or access D3D shared
textures. The D3D11 backend should reproduce the reference outputs before replacing the
nearest-hole heuristic with a higher-quality filter.

### Revised implementation order

1. Validate native SteamVR motion smoothing and `Submit_TextureWithMotion` on the live
   runtime before duplicating its algorithm.
2. Use the CPU reference to define adapter semantics and regression cases.
3. Implement D3D11 compute behind the same input contract for runtimes needing a fallback.
4. Reuse the MIT OpenXR layer graphics plumbing where applicable, preserving notices.
5. Keep audio controls, hidden-area/inverse distortion, and automatic brightness as
   separate modules; none should be coupled to the frame-synthesis scheduler.

## 11. Initial production backend (2026-12-22)

### D3D11 scene processing

`crates/frame-synthesis/src/d3d11.rs` now provides scene-processing backends over a
caller-owned `ID3D11Device` and immediate `ID3D11DeviceContext`:

- `D3d11MotionVectorSynthesizer` accepts color and motion-vector SRVs plus an output UAV.
  Embedded HLSL compiles through `D3DCompile` as `cs_5_0`; 8x8 compute groups use normalized
  top-left UVs, point-sampled vectors, motion scale/offset, bilinear color sampling, and
  transparent black outside the source. The 32-byte constant-buffer layout is checked at
  compile time. No texture allocation occurs per frame.
- `D3d11DepthPoseVectorGenerator` (`d3d11/depth_pose.rs`) accepts source depth, row-major
  rendered-world-from-clip and target-clip-from-world matrices, a caller-owned R32_UINT target
  depth buffer, and a final motion-vector UAV. Its first two dispatches forward-splat source
  samples, atomically select minimum target depth, and write backward `sourceUv - targetUv`
  vectors. A third dispatch copies covered vectors and fills holes up to 16 pixels away while
  preserving the nearest covered source UV. Scratch motion is cached and reallocated only when
  dimensions change; the scratch SRV and final UAV are separate resources. Equal-depth vector
  collisions remain order-dependent and need more coverage if real content exposes them.
- `CompletionQuery` uses `D3D11_QUERY_EVENT` and `D3D11_ASYNC_GETDATA_DONOTFLUSH` for
  nonblocking completion polling.
- `D3d11LuminanceSampler` samples at most a 128x128 grid into a 256-bin log2-luminance
  histogram (range -16 through +16) using linear RGB coefficients. Four staging buffers and
  event queries form a nonblocking readback ring. `try_read` returns newly completed
  measurements; `latest_measurement` exposes the most recent result. Queue saturation is
  reported as `ReadbackQueueFull` rather than forcing a CPU/GPU stall.

The luminance backend is a measurement primitive only. It is not connected to panel
brightness and does not yet implement smoothing, target exposure, night limits, or user
policy. Input SRVs must expose linear color; an sRGB-view conversion policy must be explicit
at integration.

The compute calls clear the SRV/UAV/constant-buffer/sampler/shader slots they use after each
dispatch. Before live integration with a shared immediate context, either save and restore
the previous compute state or establish exclusive context ownership and synchronization.
Clearing state alone does not preserve a caller's prior bindings.

All shader entry points compiled through Wine's `D3DCompile`. Seven Windows tests pass under
Wine with `--test-threads=1`, including actual D3D11 device execution and readback:

- application-vector translation, bilinear source sampling, and transparent out-of-bounds pixels;
- depth/pose translation matching every pixel of the CPU reference, including disocclusion fill,
  with explicit generated-vector and target-depth-bit assertions;
- asynchronous luminance submission, event-query completion, histogram readback, and reduction.

Run Windows tests serially because parallel Wine shader compiler calls were unstable. The first
Wine invocation immediately after rebuilding occasionally exits with status 53; rerunning the
same test executable succeeds. These tests validate synthetic resources, not native SteamVR
presentation or headset behavior.

### DirectMode 009 boundary

The Rust OpenVR bindings now advertise `IVRDriverDirectModeComponent_009` and include typed
swap-texture, per-eye submission, throttling, and frame-timing payloads. Compile-time 64-bit
sizes include `SubmitLayerPerEye_t` = 152 bytes. The added 009 pose-prediction field was
missing from the previous 008 Rust/C++ mirror.

`bin/driver-vivevr/src/driver/direct_mode.rs` wraps the existing lighthouse/openhouse
DirectMode component and forwards its complete lifecycle. `HmdDriver::GetComponent` returns
this adapter only when the underlying component exists. This establishes the future frame
interception point while leaving swap-texture ownership and presentation with the current
implementation. Scene processing is not enabled.

A key API constraint: DirectMode 009 `SubmitLayerPerEye_t` contains color, optional depth,
projection, rendered pose, and pose prediction time, but **no application motion-vector
texture**. Therefore:

- application-vector synthesis must hook the compositor's texture-with-motion submission
  path before DirectMode submission, or use a compositor plugin;
- the DirectMode adapter's native fallback must generate camera vectors from depth/pose;
- simply enabling the current application-vector shader inside `SubmitLayer` cannot work.

### Next integration steps

1. Trace or hook the compositor's `Submit_TextureWithMotion` path to preserve application
   vectors and frame-discontinuity flags.
2. Add shared-texture open/cache, per-eye pose prediction, history invalidation, and
   presentation accounting to the adapter. Keep processing disabled until these are complete.
3. Expand synthetic coverage with pure rotation, nonuniform-depth collisions, invalid depth,
   scratch resizing, and recorded frames before live integration.
4. Validate native SteamVR motion smoothing first on hardware, then A/B any replacement
   against it. Presentation timing, latency, visual correctness, and async behavior remain
   headset/GPU-runtime gated.
