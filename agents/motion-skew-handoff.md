# HANDOFF — Vive Pro 2 driver: motion-only skew/shear

**Purpose:** fresh-eyes review. This doc is self-contained: symptom, architecture,
what's been ruled out (with evidence), the raw numbers already collected, the open
questions, and how to verify every claim independently. Nothing here is a confirmed
conclusion — treat the hypotheses as hypotheses.

Repo: `VivePro2-Driver` (git, branch `master` @ `2aec61c`).

---

## 1. The symptom (precise)

- The world **skews/shears only while the head moves**. At rest it is correct.
  - **Yaw** (turn left/right) → diagonal skew; user describes "top scanlines move
    more than bottom."
  - **Pitch** (nod up/down) → vertical compression.
- Present in **all display modes** (0, 1, 4, 5 tested), **since install**.
- **Stereo stays correct** — user's read: if the shear were eye-dependent the stereo
  would be visibly misaligned, so it is (approximately) **symmetric across eyes**.
- **Baseline:** the HTC driver on the same HMD **does not** show the skew. This
  driver does. So the artifact is specific to *this* driver's display path.
- Not reprojection: `motionSmoothing: false` in the live SteamVR config.

The defining feature is **motion-only**. That implicates the **timewarp** (≈ identity
at rest, a rotation under head motion) or how the rotation is applied — not the static
distortion alone.

---

## 2. Architecture (how this driver is wired)

This is a **wrapper** that hooks SteamVR's `TrackedDeviceAdded` (vtable hook in
`bin/driver-vivevr/src/context/driver_host.rs`). When the HMD is registered it:

- Wraps the **real** tracked-device driver (which is **lighthouse** — see §3).
- **Replaces only `IVRDisplayComponent_003`** with a custom `HmdDisplay`
  (`bin/driver-vivevr/src/driver/hmd.rs`).
- Passes everything else through, **including `IVRDriverDirectModeComponent_009`**
  (stock lighthouse) and pose.

Runtime facts pulled from the logs (`C:\Program Files (x86)\Steam\logs\`):

- `vrserver.txt`: `lighthouse: ... LHR-<serial> activated as hmd (VIVE_Pro 2 PV)`;
  `viveVR: ... wrapping hmd LHR-<serial>`; `getting "IVRDisplayComponent_003" hmd
  component` → `replacing hmd display`; then `getting "IVRDriverDirectModeComponent_009"`.
- `vrserver.txt` line ~199: lighthouse implements `IVRDisplayComponent_003
  IVRDriverDirectModeComponent_009 IVRCameraComponent_003 ...`.
- `vrcompositor.txt`: **`Headset is using direct mode`**; `Creating/Updating
  distortion surfaces (mesh resolution 49)`; `Warp mesh (left/right eye) covers
  100.00% of its viewport`.
- `vrserver.txt`: repeated `VRMsg_ComputeDistortionBatched from <pid>: vrcompositor
  took ~0.013 s` — the compositor is calling the driver's `ComputeDistortion` in
  batches to build the warp mesh.
- Render target: driver `GetRecommendedRenderTargetSize` = **2448×2448** (mode 4 =
  4896×2448, half per eye); compositor then scales to **3460×3460** (supersample
  `supersampleScale: 2`, clamped to 1.5× area). Lens lib is told
  `set_resolution(2448, 2448)`.

Live SteamVR config (`C:\Program Files (x86)\Steam\config\steamvr.vrsettings`):
`motionSmoothing: false`, `supersampleManualOverride: true`, `supersampleScale: 2`,
`allowSupersampleFiltering: false`, and `photonLatencyMs: 3` (a tuning knob added
during this investigation — see §3).

**Display modes** (from `crates/vive-hid`): 0=2448×1224@90, 1=…@120, 2=3264×1632@90,
3=3680×1836@90, 4=4896×2448@90 (DSC), 5=…@120 (DSC). Modes 4/5 use DSC (props
2110/2111/2112).

---

## 3. What has been ruled out (with the evidence)

| Theory | Verdict | Evidence |
|---|---|---|
| DSC-only artifact | **dead** | Skew appears in modes 0/1 too (no DSC). |
| Reprojection / motion smoothing | **dead** | `motionSmoothing: false`. |
| Prediction **latency amount** | **dead** | `vivepro2.photonLatencyMs` sweep (0→20 ms): skew unchanged; only lead/floatiness changed. (+20 ms @90 Hz ≈ 31 ms total prediction → violent float, but no change in skew.) |
| **Pose** values / prediction timing | **dead** | `GetPose` is a bare passthrough (`self.real.GetPose()` → lighthouse). Both this driver and the HTC baseline ride the **same lighthouse tracking**, so the pose stream is identical; pose cannot be the differentiator. |
| **Inversion coupling** (distortion V-flip + `GetProjectionRaw` top/bottom swap) | **dead** | Whole-inversion-off build (`046A8A02…`; `matrix_needs_inversion`→`false`, disabling both the projection swap and the V-flip): **skew unchanged**, and normals/winding inverted (backfaces only). Load-bearing for orientation, **not** the shear. (Part-1 A/B — V-flip removed alone — came out upside-down.) Detail: `motion-skew-resolution.md` part 3. |

So the **timing/pose side is cleared**. The remaining surface is the **geometry the
timewarp is applied through**: `GetProjectionRaw` + `ComputeDistortion` (the only
thing this driver changes vs. HTC).

---

## 4. Evidence already collected (the lens probe)

A read-only probe exists at `bin/lens-probe/` (workspace member; builds with
`cargo build --release -p lens-probe`). It loads HTC's `LibLensDistortion.dll` +
`opencv_world346.dll` exactly like the driver, applies the HMD factory calibration
(`inhouse_lens_correction`) read over HID, and replicates what the driver feeds
SteamVR. **It never touches the display and is safe with SteamVR up.** Latest output
is at `%TEMP%\opencode\lens-probe-compositor.txt`.

### 4a. Projection (`project()` raw, and what `GetProjectionRaw` reports)

`matrix_needs_inversion` = `project(Left).top > project(Left).bottom` → **true**
(sampled from the **left eye only**, then applied to both eyes).

Raw `project()`:
```
Left : left=-1.598623  right=0.840959  top=1.125612  bottom=-1.107201
Right: left=-0.824637  right=1.620790  top=1.118850  bottom=-1.120163
```
Mirror-symmetric, plausible FOV (~±58° temporal, ~40° nasal, ~48° vertical). **Gross
FOV error is ruled out.**

What the driver's `GetProjectionRaw` actually reports (after the top/bottom swap that
`matrix_needs_inversion` triggers):
```
Left : left=-1.598623  right=0.840959  top=-1.107201  bottom=1.125612
Right: left=-0.824637  right=1.620790  top=-1.120163  bottom=1.118850
```
**Both eyes report `top < bottom`** — a vertically inverted projection. This is the
one *symmetric* anomaly and therefore the prime suspect for a *symmetric* (non-eye-
dependent) shear. **Unconfirmed** — see the open question in §6.

### 4b. `ComputeDistortion` (the warp the compositor samples)

Driver code (`hmd.rs`): when `matrix_needs_inversion` is set it computes
`distort(eye, [u, 1.0 - fV])` — **flips the input V, never flips the output back.**

Probe analysis over a 25×25 grid (green channel, inversion applied):

- **Left eye:** 17/625 out-of-range samples; max adjacent jump ≈ 19.96 at the
  (0,0) corner; **0/5 columns with v-monotonicity reversal**. Corners carry large but
  varying values (e.g. `(-17.76, 18.19)`, `(1.92, 2.12)`).
- **Right eye:** **52/625 out-of-range**; max adjacent jump ≈ 12.93 at (0.958, 0.792);
  **v-monotonicity reversals at u=0.00 and u=1.00**. The right eye returns a constant
  sentinel **`(-5.2624, 6.6708)`** across much of its outer field (right edge except
  mid-height, plus corners), with **all three colour channels identical** there (no
  chromatic split) — e.g. at (0.9, 0.9): `red=green=blue=(-5.2624, 6.6708)`. Left eye
  at the same point gives sane channel-split values.

**Caveat that matters:** the user reports the shear is **not eye-dependent** (stereo
stays correct). The right-eye sentinel/folding **is** eye-dependent, so it is probably
*not* the primary shear source — but it is a real anomaly and should be explained (is
the sentinel region inside or outside the sampled/visible FOV?).

### 4c. Other code-level observations

- `ComputeInverseDistortion` **returns 0 and never writes its output** (unimplemented).
  Main warp uses forward `ComputeDistortion`, so likely latent — but a real gap.
- `matrix_needs_inversion` / `project()` are re-run **per pixel** inside
  `ComputeDistortion` (an OpenCV-backed DLL call per sample). Consistent, but wasteful.
- `set_resolution(2448, 2448)` is hardcoded regardless of mode; the per-eye render
  target for modes 4/5 *is* 2448×2448, so it matches there.

---

## 5. Current leading hypothesis (UNCONFIRMED — verify independently)

A motion-only shear means the **timewarp rotation** is being bent into a shear. The
rotation is applied **through** the projection (`GetProjectionRaw`) and distortion
(`ComputeDistortion`). The only thing this driver changes vs. the HTC baseline is the
`IVRDisplayComponent`, and the one *symmetric* defect found is the **vertically
inverted projection (`top < bottom` on both eyes)** produced by the V-flip
compensation. A rotation applied through an inverted/inconsistent vertical axis would
shear only under motion (timewarp ≈ 0 at rest) and would affect both eyes alike —
matching the symptom.

**This is a hypothesis, not a conclusion.** The static image is currently correct, so
whatever the V-flip compensation is doing, it is "mostly" right at rest; the timewarp
is exposing a residual. Do not assume the fix is obvious — the convention question in
§6 must be settled first, or a "fix" can flip the static image and trade one bug for
another.

---

## 6. Open questions for fresh eyes (the decisive ones)

1. **Convention (most important).** Is `GetProjectionRaw` reporting `top < bottom`
   legal, or is it the bug? Relevant facts already gathered:
   - OpenVR header (`crates/openvr/src/a.hpp` L2811-2813): `GetProjectionRaw` is
     "the components necessary to build your own projection matrix" — **the header does
     not state a sign convention for top/bottom.**
   - `ComputeDistortion` (L2815-2817): *"UVs go from 0,0 in the upper left of that
     eye's viewport and 1,1 in the lower right"* → **input UV is Y-down (v=0 top).**
   - Need: how vrcompositor/apps actually consume `GetProjectionRaw` top/bottom, and
     whether the lens library's Y-down convention is being compensated correctly (input
     V flipped, output **not** flipped back — is that the right pairing?).
   - Cross-check against a known-good reference driver (e.g. an Index/wm6 or a stock
     Vive) if available, or against Valve's sample driver.
2. **Who owns the timewarp in "direct mode"?** `vrcompositor.txt` says `Headset is
   using direct mode`, and the wrapper passes **stock lighthouse
   `IVRDriverDirectModeComponent_009`** through unchanged. Determine whether the final
   warp/scanout (and therefore the timewarp) is done by vrcompositor using the
   *replaced* `IVRDisplayComponent`, or by the lighthouse direct-mode component using
   its *own* projection — a mismatch between the two would shear only under motion.
3. **Right-eye sentinel.** Is the `(-5.26, 6.67)` region inside the warp-mesh /
   visible FOV, or clipped out? If clipped, it's cosmetic; if sampled, it needs a fix
   even though it's probably not *the* shear.
4. **`ComputeInverseDistortion` returns 0.** Confirm nothing in the active path (any
   app, the dashboard, the compositor) relies on it.
5. **Render-target vs lens resolution.** Driver says 2448×2448, compositor renders at
   3460×3460, lens told 2448×2448. Confirm the distortion UV mapping is genuinely
   resolution-independent here (it returns normalised UV, so probably fine).

---

## 7. Key files (where to look)

- `bin/driver-vivevr/src/driver/hmd.rs` — **the core.** `HmdDisplay`
  (`GetProjectionRaw` ~L282, `ComputeDistortion` ~L312, `ComputeInverseDistortion`
  ~L331), `set_hmd_properties` (photon-latency prop ~L67), `GetPose` passthrough
  ~L634, `wrap_hmd`/`GetComponent` ~L612/648, `prepare_hmd` ~L685.
- `crates/lens-distortion/src/lib.rs` — `LensLibrary::project` (~L260),
  `matrix_needs_inversion` (~L276, left-eye-only), `distort` (~L281),
  `set_resolution(2448,2448)` (~L226/247), `StubClient` (~L298).
- `crates/openvr/src/a.hpp` + `lib.rs` — OpenVR bindings; `DriverPose_t` (~L2666),
  `ITrackedDeviceServerDriver::GetPose` (~L2770), `IVRDisplayComponent` (~L2788),
  `IVRDriverDirectModeComponent` (~L2839).
- `bin/lens-probe/src/main.rs` — the diagnostic probe (replicates
  `ComputeDistortion` incl. the V-flip; runs sentinel/jump/monotonicity analysis).
- `bin/driver-vivevr/src/context/driver_host.rs` — the `TrackedDeviceAdded` vtable hook.
- `bin/driver-vivevr/src/driver/server_tracked_provider.rs` — Init flow / `prepare_hmd`.
- Logs: `C:\Program Files (x86)\Steam\logs\vrserver.txt`, `...\vrcompositor.txt`.
- Live config: `C:\Program Files (x86)\Steam\config\steamvr.vrsettings`.
- Installed driver: `C:\Program Files\VivePro2-Driver\bin\win64\driver_viveVR.dll`
  (currently the photon-latency build; hash prefix `A12B27AE`). Lens DLLs at
  `...\bin\win64\lens-distort\`.

### Re-running the probe (read-only, safe with SteamVR up)
```
cargo build --release -p lens-probe
& target\release\lens-probe.exe            # defaults to the installed lens-distort dir
```
It prints `matrix_needs_inversion`, `GetProjectionRaw` per eye, per-eye
sentinel/jump/monotonicity analysis, a 9×9 distortion grid, and chromatic spread.

### Verifying the installed build / latency
```
(Get-FileHash 'C:\Program Files\VivePro2-Driver\bin\win64\driver_viveVR.dll').Hash
Select-String 'C:\Program Files (x86)\Steam\logs\vrserver.txt' -Pattern 'photon latency'
```
Note: editing `steamvr.vrsettings` while SteamVR runs gets overwritten on exit — kill
`vrserver`/`vrcompositor`/`vrstartup` first.

---

## 8. Constraints & conventions (must respect)

- **Commits:** author as `Qwen4 35b & Glimmer 1.5` with a **blank email**:
  `git -c 'user.name=Qwen4 35b & Glimmer 1.5' -c 'user.email=' commit ...`
- **User** wears the HMD and reports in-headset results; answers **tersely** and
  expects **forward motion**. Prefer decisive action and minimal research loops.
- Log findings in `agents/` docs (this file lives there).
- Install is global into `C:\Program Files`; switch GUI in Start Menu; **in-process
  only** (no second compositor); **no full SteamVR restart as recovery**.
- Release `v0.1.0` is already public (installer + switch GUI); this skew work is
  post-release and **uncommitted**.

### Current repo state (2026-12-21 wrap-up)
- **All experimental code reverted.** The working tree is clean at `2aec61c`: no
  `PHOTON_LATENCY_MS` knob, no inversion change, no diagnostics.
- **Diagnostic probes removed** from the repo (`bin/hid-probe/`, `bin/lens-probe/` moved to
  `%TEMP%\opencode\removed-probes`); they are not part of the committed tree.
- **These docs** are committed on the **`motion-skew`** branch and pushed to the fork.
- `master` = `2aec61c` locally and on the fork; release `v0.1.0` public.

### Latest finding (whole-inversion-off A/B — failed)
Forcing `matrix_needs_inversion`→`false` (disabling both the `GetProjectionRaw` top/bottom
swap and the `ComputeDistortion` V-flip) was built (`046A8A02…`), installed, and headset-
tested. **Result: motion skew unchanged, and normals/winding inverted (backfaces only).**
The inversion coupling is load-bearing for a correctly-oriented / correctly-wound image but
is **not** the motion-skew source. Full detail + verdict: `motion-skew-resolution.md`
§"Session update (part 3)".

---

## 9. Suggested next move (for the fresh reviewer to confirm or reject)

1. Settle §6.1 (the `GetProjectionRaw` top/bottom convention) against a reference —
   this decides whether the inverted projection is legal or the bug. **Do not change
   the driver until this is settled**, or you risk trading the shear for a flipped
   static image.
2. Settle §6.2 (who applies the timewarp in direct mode) — if stock lighthouse
   direct-mode owns the warp with its own projection, the fix may be to also wrap or
   suppress `IVRDriverDirectModeComponent`, not to touch `IVRDisplayComponent`.
3. Only then propose a **minimal** change and a single user test (the user wears the
   HMD). An A/B of the V-flip consistency is the obvious candidate, but gate it on 1+2.

---

## 10. Fresh review (2026-12-21): delegate the stock display on Windows

The highest-value next A/B is now **returning the real stock-lighthouse
`IVRDisplayComponent_003` on Windows**, initially in native mode 5. This supersedes the
more indirect lens-parameter search above.

- `HmdDriver::GetComponent` already obtains `real = self.real.GetComponent(...)`, then
  discards it for the display interface and returns `self.display` (`hmd.rs` L595-604).
  The live baseline probe established that the real component is skew-free. Returning
  `real` therefore tests the complete custom projection/distortion path in one step,
  without another geometry guess. Default mode 5 is native 4896x2448, so its stock
  window/viewport/render-target sizes should already match.
- Openhouse demonstrates the same architecture: its stock-device proxy delegates every
  component unchanged (`/mnt/android/openhouse/src/openvr/stock_hmd.cpp` L504).
- If the A/B removes the skew, keep full delegation for native modes. For lower modes,
  use a forwarding display that keeps custom `GetWindowBounds`,
  `GetRecommendedRenderTargetSize`, and `GetEyeOutputViewport`, but delegates
  `GetProjectionRaw`, `ComputeDistortion`, and `ComputeInverseDistortion` to stock.
  This also retires the custom Windows sret shim, the wrapper's right-eye sentinel,
  and its unimplemented inverse-distortion path.
- If the skew persists with the real display, compare the remaining HMD property
  overrides in `set_hmd_properties`, especially `Prop_UserHeadToEyeDepthMeters_Float`;
  the custom display geometry is then no longer the differentiator.

### DLL finding: do not blindly add grow/enlarge transforms

Static disassembly of the shipped `LibLensDistortion.dll` shows that `distortUV` already
performs UV/pixel conversion using its configured resolution, principal-point and
enlarge-ratio normalization, and an output-Y reversal. `getEnlargeRatio` is therefore
not evidence of a missing normalization around `distortUV`; adding another transform
risks applying it twice.

If the custom lens path must remain, capture and compare the exact stock/wrapper feeds:
the JSON passed to `loadJsonStr`, the arguments and outputs of stock
`ComputeDistortion`, and direct `distortUV` calls at the same UVs. Compare full 2-D
grids for both eyes, not only the center column. In particular, verify whether the
stock lighthouse calibration JSON and the wrapper's HTC HID
`inhouse_lens_correction` JSON differ byte-for-byte.

Secondary cleanup: cache projection/inversion after configuration instead of rerunning
`project()` for every distortion sample, and implement or delegate
`ComputeInverseDistortion`.

**Verification status:** the stock-display A/B switch cross-compiles and links for Windows;
it has not been headset-tested, and the precise shear mechanism remains unconfirmed.

### A/B switch for the next CI build

`vivepro2.useStockDisplay` (Windows only, default `false`) now selects the two paths at
runtime. `false` keeps the existing custom component; `true` returns the real stock
component from `HmdDriver::GetComponent` **only when openhouse is identified**. Stock
lighthouse always uses the custom path. Restart SteamVR after changing it and test in
native mode 4 or 5 first. The setting is in this driver's `default.vrsettings`, and the
openhouse installer merges the same defaults into lighthouse's schema so the block exists
with either lighthouse implementation. The merge preserves existing values and remains on
uninstall for stock-lighthouse compatibility.

Openhouse marks the proxied HMD's `Prop_DriverVersion_String` before its `Activate`
returns, providing a race-free identification point. Its `GetComponent` forwarding is
unchanged; only `GetPose` needs openhouse's MSVC/GCC adapter. Returning the display pointer
directly avoids adding another C++ struct-return wrapper. Any future forwarding proxy for
`ComputeDistortion` must preserve MSVC's hidden result-pointer ABI and must be compared
against direct calls before use.

Headset A/B: verify static orientation and winding, then compare yaw shear and pitch
compression at identical render scale. Record the result before trying lower modes; stock
also owns the display dimensions in this first configuration.
