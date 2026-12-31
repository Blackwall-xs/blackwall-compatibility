# Blackwall Compatibility

Blackwall Compatibility is the compatibility engine of Blackwall. It is a
Windows D3D12 compatibility runtime that runs the game the player owns. It
ships as a command-line program, `bwcompat.exe`, with an in-game overlay (F1),
a translated renderer path and an optional native path built from the player's
own game files.

Blackwall Compatibility is part of Blackwall and is licensed under
GPL-3.0-or-later. See `LICENSE`.

## Repositories

- [Blackwall-xs/blackwall-core](https://github.com/Blackwall-xs/blackwall-core): Core title runner, HLE shims, and tests.
- [Blackwall-xs/blackwall-lilith](https://github.com/Blackwall-xs/blackwall-lilith): Lilith desktop launcher (`lilith-launcher.exe`).
- [Blackwall-xs/blackwall-compatibility](https://github.com/Blackwall-xs/blackwall-compatibility): This compatibility runtime (`bwcompat.exe`).

## Features

- Translated D3D12 path for the game's console programs.
- Optional native path: prepares a PC program, shader pack and pipeline list
  from the player's own files.
- Shader preparation before play, shader cache, frame pacing, FPS caps and
  frame generation options.
- In-game overlay and settings menu with per-game and global options.
- Controller, audio, HDR, ray tracing and upscaler options.
- Linux launch scripts under `linux/` (experimental, Wine or Proton).

## Requirements

- Windows 10 or 11, x64.
- Rust 1.98.1 (`rust-toolchain.toml`), Visual Studio C++ build tools with the
  Windows SDK and `dxc.exe` for shader builds.
- A Direct3D 12 capable GPU and driver.
- Your own copy of the game. No game files are included.

## Build

```powershell
cargo build --release --features native-pack -p bwcompat --bin bwcompat
```

The executable is written to `target\release\bwcompat.exe`. `native-pack` lets `bwcompat.exe` make `render.pack` from the player's own game files on the native path. This fast build uses ThinLTO. For a shipped build with Fat LTO run `cargo build --profile dist --features native-pack -p bwcompat --bin bwcompat` (output in `target\dist\bwcompat.exe`). See `docs/build-performance.md` for the build script, x86-64-v3, PGO and tuning switches.

The native path is a separate workspace. Build its library and maker first:

```powershell
cargo build --release --locked --manifest-path native/Cargo.toml -p bwcompat-native-app --lib
cargo build --release --locked --manifest-path native/Cargo.toml -p bwcompat-native-app --bin bwcompat-native
```

Then build `bwcompat.exe` with the native files embedded:

```powershell
$env:BWCOMPAT_NATIVE_DIR = "native\target\release"
$env:BWCOMPAT_NATIVE_D3D12 = "D3D12\D3D12Core.dll"
cargo build --profile dist --features native-pack -p bwcompat --bin bwcompat
```

`BWCOMPAT_NATIVE_DIR` must contain `bwcompat_native.dll` and
`bwcompat-native.exe`. `BWCOMPAT_NATIVE_D3D12` is Microsoft's
`D3D12Core.dll` 1.620; `scripts\get-runtimes.ps1 -Components D3D12` downloads
the verified file. Without `BWCOMPAT_NATIVE_DIR` the classic runtime still
builds, but the native path needs an existing `native\` folder beside
`bwcompat.exe`.

## Run

```powershell
bwcompat.exe --help
```

Put the compiled shaders from `target\shader-replace` beside the executable
or in a `shader-replace` folder. For the full release layout, put
`bwcompat.exe` beside `shader-replace/`, `native/`, `scripts/`, `licenses/`,
`README.md`, `LICENSE` and `CREDITS.md`. The Windows release zip from the
launcher repository has this layout.

To download and verify the official optimised runtimes (D3D12, DLSS,
Streamline, MFG, FSR, XeSS, SDL3 and optional DLSS RR/INT8/VIrage) into the
runtime folder:

```powershell
pwsh scripts\get-runtimes.ps1 -Destination "<runtime-folder>"
```

For Linux, see `linux/README.md`.

## Layout

| Path | Contents |
|---|---|
| `apps/bwcompat` | Command-line runtime (`bwcompat.exe`) |
| `crates/` | Engine crates: loader, GPU translation, shader toolchain, HLE, mod manager, ultrawide, pack format |
| `native/` | Native path: game program builder, renderer, input, sound, overlay, in-game menus and locale files |
| `shaders/` | Prepared shader replacements and native shader builds |
| `scripts/` | Build and runtime download scripts |
| `licenses/` | Third-party licence texts shipped with the release |
| `third-party/` | Third-party sources and licence texts |
| `linux/` | Linux launch, setup and build scripts |

Internal crate names and environment variables use the `bwcompat` prefix
(for example `bwcompat-*` crates and `BWCOMPAT_*` settings). The command-line
program is `bwcompat.exe`.

## Configuration

Settings can come from the in-game overlay or the environment. Examples:

- `BWCOMPAT_BUILD_ID`: build identifier embedded in the binary.
- `BWCOMPAT_ENGINE`: `native`, `classic` or `auto`.
- `BWCOMPAT_RUNNER`: `proton` or `wine` for the Linux scripts.
- `BWCOMPAT_SHADER_REPLACE`, `BWCOMPAT_FRAME_RATE`, `BWCOMPAT_FSR_PATH`,
  `BWCOMPAT_DLSS_PATH`: runtime options used by the engine.

Run `bwcompat.exe --help` for command-line options.

## Credits

Blackwall Compatibility is based on Tequila v1.0.0 and is made with
improvements from other projects. See `ATTRIBUTION.md` and `CREDITS.md` for the
list.

## Legal

This repository contains no game files, keys or proprietary runtime DLLs. Use
it only with a game you own. Third-party licences are kept beside their code
and in `licenses/`.
