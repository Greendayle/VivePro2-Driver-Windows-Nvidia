# Windows support (experimental)

The driver can replace HTC's `viveVR` OpenVR driver on Windows while SteamVR's lighthouse driver continues to provide tracking and DirectMode presentation. VIVE Console does not need to run during normal use.

Tested with SteamVR 2.19.7, a wired Vive Pro 2, and an AMD Radeon RX 7800 XT. SteamVR Home and Beat Saber were exercised at 2448x1224 and 4896x2448, both at 120 Hz.

## What the Windows port provides

- Native HTC lens-distortion loading and per-eye/RGB distortion.
- Headset codec, brightness, and panel-power initialization.
- DirectMode 009 through SteamVR's lighthouse component.
- Resolution and refresh-rate selection in SteamVR settings, plus a real-time brightness slider.
- Panel ready/standby handling and clean HID worker shutdown.
- An installer (Inno Setup) that registers the replacement without replacing HTC or SteamVR binaries, plus a Start Menu switcher for moving between this driver and HTC's `viveVR`.

Runtime refresh-rate switching, eye-tracked foveation, and hidden-area mesh generation are not implemented.

## Requirements

Installing the prebuilt `Setup.exe` (recommended) requires:

- SteamVR and HTC VIVEDriver installed.
- One UAC prompt: the installer writes to Program Files and toggles the HTC service.

Building from source additionally requires Rust with the MSVC toolchain, Visual Studio C++ build tools, and PowerShell.

Keep VIVEDriver installed even when its runtime service is disabled. It provides the HTC device software and a driver to restore later.

## Install

### Prebuilt installer (recommended)

Run `VivePro2-Driver-Setup-<version>.exe` from the GitHub Releases page (CI builds it on version tags). It shows the GPL-2.0 license and an overview of what it will do, then:

- Installs to `C:\Program Files\VivePro2-Driver` by default; the destination page lets you pick another folder.
- Stops SteamVR, copies the driver, and registers it with SteamVR through `vrpathreg`.
- Disables HTC's VIVE Runtime Service so it cannot capture the headset.
- Adds the Start Menu entry **Vive Pro 2 Driver Switcher**.
- Ends with an information screen about the Start Menu switcher; click Finish to exit.

Uninstalling (Windows Settings → Apps) stops SteamVR, restores HTC's `viveVR` registration, re-enables the VIVE Runtime Service, and removes the installation folder.

### Build from source

```powershell
powershell -ExecutionPolicy Bypass -File dist/build-windows.ps1
powershell -ExecutionPolicy Bypass -File dist/install.ps1
```

`install.ps1` self-elevates, stops SteamVR, copies the package to `C:\Program Files\VivePro2-Driver` (override with `-Target`), and registers it with SteamVR through `vrpathreg`. It does not touch the HTC service — run `dist/vive-runtime.ps1` from Administrator PowerShell once (see below). The installation directory also contains `install.ps1`, `vive-runtime.ps1`, and `switch-gui.exe` for later maintenance.

## Switching between drivers

The Start Menu entry **Vive Pro 2 Driver Switcher** (or `switch-gui.exe` in the installation directory) opens a small window that reports which `viveVR` driver is currently registered and the state of HTC's VIVE Runtime Service, and switches between this driver and HTC's. Switching stops SteamVR, re-registers the chosen driver, and disables or re-enables the HTC service as needed. The window self-elevates (one UAC prompt) and logs every step.

It can also set the display resolution mode (a combo of modes 0–5, the current mode is shown in the status panel). Applying a mode writes `vivepro2.resolution` in `Steam\config\steamvr.vrsettings`; the new mode is applied when SteamVR starts. SteamVR is **only stopped when it is running** — you are warned first (including that VR applications will be closed) — and when it is not running the setting is simply written for the next start. The switcher never launches SteamVR itself. Switching from a DSC mode (4/5) down to a low mode (0–3) shows the linkbox-power-cycle warning described under Known limitations.

## Prevent VIVE Console from capturing the headset

`VIVE Runtime Service` starts HTC's server and compositor when the link box appears. Leaving it active while using the replacement can produce black output, synchronization errors, or color corruption.

Run this command once from **Administrator PowerShell**:

```powershell
powershell -ExecutionPolicy Bypass -File dist/vive-runtime.ps1
```

This stops HTC runtime processes and disables the service, including across link-box power cycles and reboots. It does not stop or disable SteamVR. The `Setup.exe` installer and the switcher perform this step automatically; the manual command is only needed for source installs.

## Recommended Windows settings

Disable **Hardware-Accelerated GPU Scheduling (HAGS)** in Windows graphics settings and reboot after changing it. On the tested AMD system, HAGS produced repeated GPU-fence failures and substantially more compositor signal-thread timeouts.

The driver's installed defaults contain only `vivepro2.*` settings; they do not override global SteamVR or per-application sections. If you need the tested async-reprojection workaround, set `"steamvr"` `disableAsync` and `disableAsyncCompositor` to `true` and `motionSmoothing` to `false` in `C:\Program Files (x86)\Steam\config\steamvr.vrsettings`, optionally adding per-application `disableAsync` sections.

Leave VIVE Console closed and start SteamVR normally. The current HAGS and HTC runtime state can be checked in PowerShell:

```powershell
Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\GraphicsDrivers' -Name HwSchMode
Get-Service 'VIVE Runtime Service'
```

`HwSchMode = 1` means HAGS is disabled in the stored configuration.

## Display modes

Change **SteamVR Settings → Vive Pro 2 → Resolution and refresh rate**, then restart SteamVR. Runtime refresh-rate changes are deliberately not advertised.

| ID | Resolution | Refresh rate |
| --- | --- | --- |
| 0 | 2448x1224 | 90 Hz |
| 1 | 2448x1224 | 120 Hz |
| 2 | 3264x1632 | 90 Hz |
| 3 | 3680x1836 | 90 Hz |
| 4 | 4896x2448 | 90 Hz |
| 5 | 4896x2448 | 120 Hz |

Modes 1 and 5 received the most Windows testing. Mode 5 has four times as many pixels as mode 1 and increases application GPU load. Frame-timing captures showed that random reprojection was linked to compositor scheduling and the asynchronous reprojection path; changing render scale did not reliably remove it. The default async-bypass configuration is the effective control for this symptom.

Microphone noise cancellation uses the `vivepro2.noiseCancel` setting documented in `README.md`. Display brightness is controlled live by the SteamVR brightness slider. Playback volume, microphone mute, the configurable volume limit, and Sound Boost are available in the Vive Pro 2 menu and through the headset buttons.

HTC's automatic brightness is content-driven: its compositor measures scene luminance and sends private control properties to its driver. A compatible replacement therefore needs a DirectMode texture-luminance sampler; the headset's thermal ADC and basic status reports do not provide that input.

For image-stretch A/B testing, set `vivepro2.useStockDisplay` to `true` and restart SteamVR. This returns the underlying lighthouse driver's stock display component (stock lighthouse directly, or the stock display proxied by openhouse); `false` restores the replacement's projection and distortion path and is the default. Start with native mode 4 or 5 because the delegated component also controls display dimensions. A null component safely selects the custom display. No openhouse fork is required.

## DirectMode architecture

The replacement supplies display geometry, lens distortion, and headset configuration. SteamVR's lighthouse driver supplies tracking, poses, swap textures, and `IVRDriverDirectModeComponent_009`.

HTC's native 5K setup identifies the display as **VID 0xD222 / PID 0xAA04**, even though the HID JSON contains AA02. The replacement overrides the OpenVR EDID properties to AA04 before compositor initialization. Modes 4 and 5 use **DSC version 17, 8 slices, and outputBpp 128 (8 bpp)**, matching HTC's compositor. The mode-selection sequence is also the same: `wireless,0` → `dtd,MODE` → `chipreset`. HTC's 120 Hz setup uses 0.008333 seconds from vsync to photons, matching the replacement.

The AA04 build was verified at native 5K/120 Hz: all 3,721 captured frames were presented exactly once, with six dropped frames and no late render starts or compositor updates.

The Linux DRM patches do not need a Windows rewrite. Non-desktop classification is supplied by the OpenVR display/direct-mode interfaces; DisplayID type-VII timing parsing belongs to the Windows GPU vendor driver, which already enumerates the tested modes; and the fixed DSC parameters are supplied through OpenVR properties 2110–2112. The headset EDID already contains the timing and DSC data—the Linux patches fixed kernel consumers of that data. A user-mode OpenVR driver cannot patch the Windows WDDM/EDID parser, and an EDID registry override would duplicate existing data rather than fix a vendor parser.

`native/diagnostics/directmode009-proxy` is a separate diagnostic experiment for HTC's older DirectMode 007 interface. It is not required by the replacement and is not installed by `dist/install.ps1`.

`native/diagnostics/hvr-init-probe` contains initialization and compositor-protocol probes used during reverse engineering. These diagnostics are also unnecessary for normal use.

## Parity scope

Current feature priorities are:

1. **High:** motion compensation/async presentation correctness.
2. **Available:** headset volume, mute, volume limiting, and Sound Boost in SteamVR's Vive Pro 2 menu.
3. **Planned:** eye tracking, eye-tracked foveation, and hidden-area mesh support.
4. **Lower priority:** opt-in automatic brightness.

VIVE Console integration is covered by native replacement settings and is not a separate goal. Wireless is also absent upstream, telemetry is optional, and firmware-update/recovery tooling is not an active parity target.

## Known limitations

- Windows support remains experimental; some dropped frames and compositor signal-thread warnings remain. Async reprojection is not disabled by the driver defaults; set `steamvr.disableAsync` (or a per-application `disableAsync` section) in `steamvr.vrsettings` if you need that workaround.
- A display-mode change requires a SteamVR restart.
- **Modes 4 and 5 (DSC) are not yank-proof.** Power-cycling the link box or unplugging the HMD cable during a DSC session leaves the headset black; tracking can stay alive. Recovery is a SteamVR restart. Modes 0–3 recover in place after a reconnect, which makes them the safer daily choice if you disconnect the headset.
- **Switching from a DSC mode (4/5) down to a low mode (0–3) can require a link box power-cycle.** After a DSC session the HMD's video bridge latches in DSC operation; low modes then stay black and no software-side fix is known (SteamVR restarts do not help, and HTC's own runtime cannot clear it either). A link box power-cycle restores all modes. Switching low → DSC is unaffected.
- SteamVR Home can be significantly more demanding at 4896x2448 than at 2448x1224.
- Vive Console and HTC OpenXR utilities require the HTC runtime service to be restored.
- The SRanipal package contains Vive Pro Eye APIs, but eye tracking and foveated rendering are not integrated into this OpenVR driver.

## Restore HTC's driver and VIVE Console

If you installed with `Setup.exe`, simply uninstall it: it stops SteamVR, restores HTC's `viveVR` registration, and re-enables the service for you. For source installs, close SteamVR, then run from the repository:

```powershell
powershell -ExecutionPolicy Bypass -File dist/vive-runtime.ps1 -Enable
powershell -ExecutionPolicy Bypass -File dist/install.ps1 -Restore
```

Run the first command from **Administrator PowerShell**. It restores `VIVE Runtime Service` to Automatic startup. The second command registers HTC's `viveVR` driver again. Start VIVE Console and allow its normal startup sequence to complete before using SteamVR with HTC's driver.
