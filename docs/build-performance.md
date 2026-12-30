# Build profiles and performance builds

## Profiles

| Profile | Command | Link type | Codegen units | Use |
| --- | --- | --- | --- | --- |
| `release` | `cargo build --release -p bwcompat --bin bwcompat` | ThinLTO | 16 | Daily work and fast rebuilds |
| `dist` | `cargo build --profile dist -p bwcompat --bin bwcompat` | Fat LTO | 1 | Shipped or tested artifacts |

ThinLTO links in parallel and keeps cross-crate inlining. It cuts link time
compared with Fat LTO. Use `dist` when a change needs final code quality or
before a release copy to the play folder.

Helper script:

```powershell
.\scripts\build-release.ps1                 # release, ThinLTO
.\scripts\build-release.ps1 -Mode dist      # dist, Fat LTO
.\scripts\build-release.ps1 -CpuV3          # add x86-64-v3
```

## x86-64-v3

`-C target-cpu=x86-64-v3` enables AVX2 and other instruction sets. Run it only
on CPUs with AVX2. Builds made with it crash with an illegal instruction on
older CPUs. The portable release path is the plain build without `-CpuV3`;
the Linux scripts already require v3 (`linux/build.sh`).

## Two-stage PGO

The binary writes its profile before it ends (see `crates/bwcompat-core/src/pgo.rs`),
even when it ends through `TerminateProcess`.

1. Build the instrumented binary. Keep the same `-Mode` and `-CpuV3` switch
   for both stages:
   ```powershell
   .\scripts\build-release.ps1 -Mode dist -Pgo gen
   ```
2. Run a training session that ends normally, with the same build profile and
   the game scene you want to optimize:
   ```powershell
   .\target\dist\bwcompat.exe run --execute "C:\path\to\game.exe"
   ```
   The runtime writes `*.profraw` into `target\pgo\raw`.
3. Build with the merged profile:
   ```powershell
   .\scripts\build-release.ps1 -Mode dist -Pgo use
   ```
   The script finds `llvm-profdata.exe` through `rustc --print sysroot`.
   Install it with `rustup component add llvm-tools-preview` when missing.
   Add `-Cllvm-args=-pgo-warn-missing-function` (the script does this) to see
   functions whose counts did not match.

PGO counts are matched by function name including crate hash and codegen
unit. Do not change `-Mode`, features or `-CpuV3` between gen and use.

## `nv-profile` helper

`bwcompat.exe nv-profile` (alias `nvprofile`) writes the NVIDIA shader heap
setting for this program's driver profile. It reads the user's DXCache folder,
so pass `--dxcache-dir <path>` when elevation changes `LOCALAPPDATA`. Exit
codes: 0 set, 1 failed, 2 needs administrator rights, 3 nothing to do.

## Tuning knobs

Existing switches (see comments at each site):

- `BWCOMPAT_MMCSS_RELAY=1`: register the relay thread with MMCSS (`avrt.dll`).
- `BWCOMPAT_RELAY_CORES=fast|all`: keep submission relay threads on fast cores
  or let them run on any core.
- `BWCOMPAT_ASYNC_RESIDENT`: async residency registration (default on).
- `BWCOMPAT_RESIDENCY_RECLAIM`: residency reclaim path for spilled placed
  memory.
- `BWCOMPAT_MIP_HEAP_INDEX`: indexed rank lookup in the sparse mip heaps.

Native renderer command-relay tuning and worker ranking stay with their
existing knobs; document new ones next to the code that reads them.
