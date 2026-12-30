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
- [Blackwall-xs/blackwall-lilith](https://github.com/Blackwall-xs/blackwall-lilith): Lilith desktop launcher (`lilith.exe`).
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
  Windows SDK.
- A Direct3D 12 capable GPU and driver.
- Your own copy of the game. No game files are included.

## Build

```powershell
cargo build --release -p bwcompat --bin bwcompat
```

The executable is written to `target\release\bwcompat.exe`. This fast build uses ThinLTO. For a shipped build with Fat LTO run `cargo build --profile dist -p bwcompat --bin bwcompat` (output in `target\dist\bwcompat.exe`). See `docs/build-performance.md` for the build script, x86-64-v3, PGO and tuning switches.

The native path is a separate workspace:

```powershell
cargo build --release --manifest-path native/Cargo.toml -p bwcompat-game
```

## Run

```powershell
bwcompat.exe --help
```

Put the compiled shaders from `target\shader-replace` beside the executable
or in a `shader-replace` folder. For Linux, see `linux/README.md`.

## Layout

| Path | Contents |
|---|---|
| `apps/bwcompat` | Command-line runtime (`bwcompat.exe`) |
| `crates/` | Engine crates: loader, GPU translation, shader toolchain, HLE, mod manager, ultrawide, pack format |
| `native/` | Native path: game program builder, renderer, input, sound, overlay, in-game menus and locale files |
| `shaders/` | Prepared shader replacements and native shader builds |
| `third-party/` | Third-party sources and licence texts |
| `linux/` | Linux launch, setup and build scripts |

Internal crate names and environment variables use the `bwcompat` prefix
(for example `bwcompat-*` crates and `BWCOMPAT_*` settings). The command-line
program is `bwcompat.exe`.

## Configuration

Settings can come from the in-game overlay or the environment. Examples:

- `BWCOMPAT_BUILD_ID`: build identifier embedded in the binary.
- `BWCOMPAT_RUNNER`: `proton` or `wine` for the Linux scripts.
- `BWCOMPAT_SHADER_REPLACE`, `BWCOMPAT_FRAME_RATE`, `BWCOMPAT_FSR_PATH`,
  `BWCOMPAT_DLSS_PATH`: runtime options used by the engine.

Run `bwcompat.exe --help` for command-line options.

## Credits

Blackwall Compatibility is made with improvements from other projects. See
`CREDITS.md` for the list.

## Legal

This repository contains no game files, keys or proprietary runtime DLLs. Use
it only with a game you own. Third-party licences are kept beside their code.
