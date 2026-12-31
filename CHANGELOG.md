# Changelog - Blackwall Compatibility

## 1.0.0

- Ported the Tequila v1.0.0 runtime improvements: native PC renderer,
  shader-replace pack, RenoDX.4 HDR, full ultrawide and custom resolutions,
  PS5 Pro ray tracing profile, LOD and anti-pop-in work, VRAM governor and
  launcher/runtime setting parity.
- F10 settings menu is keyboard-only: mouse clicks, hover, wheel and FOV drag
  were removed to stop mouse conflicts with the game and TrueKeys.
- Launcher settings sync writes new keys into an existing `settings.ini`
  without the Windows file-lock error.
- Compatibility F10 crowd/traffic density and draw scale values round-trip with
  the launcher.
- Fixed the `antilag2` setting category in the F10 menu.

## Release package

The Windows release zip contains:

- `bwcompat.exe`: the classic runtime with the native renderer binaries
  embedded.
- `shader-replace/`: compiled shader replacements used by the classic and
  native renderers.
- `native/`: the native renderer builder (`bwcompat-native.exe`), its library
  (`bwcompat_native.dll`) and Microsoft's `D3D12Core.dll`.
- `scripts/get-runtimes.ps1`: downloads and verifies the official D3D12, DLSS,
  Streamline, MFG, FSR, XeSS, SDL3 and VIrage files.
- `licenses/`: third-party licence texts.
