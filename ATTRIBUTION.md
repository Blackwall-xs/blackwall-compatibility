# Third-Party & Upstream Attribution

Blackwall Compatibility is free and open-source software distributed under the
GNU General Public License v3.0 or later ([LICENSE](LICENSE)).

Blackwall Compatibility is based on Tequila v1.0.0 by recompdev and Xmarc, and
builds on code and fixes from many upstream open-source projects. The summary
of those projects is in [CREDITS.md](CREDITS.md). Licence texts are kept beside
their code in `third-party/`, `crates/` and `native/third-party/` and copied
into `licenses/` in the release package.

## Upstream projects

- **Tequila** by recompdev and Xmarc (GPL-3.0-or-later): the compatibility
  runtime, native PC renderer, shader translator, overlay and settings system
  that Blackwall Compatibility is based on.
- **VK** - skuzadev and contributors (GPL-3.0-or-later): base runtime, D3D12
  translation layer, shader translator, memory/CPU/audio work and launcher
  foundations.
- **larp-more-better (LMB)** (GPL-3.0-or-later): crash guards, visual safety
  clamps, ray-tracing fixes and optimisation work.
- **Whiskey** - nerofrizzy (GPL-3.0-or-later): performance, streaming, shader
  and submission optimisation work.
- **NEAT** - clemthohere (GPL-3.0-or-later): opt-in raw sun and lamp shadows.
- **Darner** - TrustNo1 and contributors (GPL-3.0-or-later): native runtime
  parts, crash guards, ray reconstruction and pipeline fixes.
- **Hustler** - CoinTosser (GPL-3.0-or-later): native program and LOD work.
- **Fidelity** - 808squigg (GPL-3.0-or-later): texture and exposure fixes.
- **LarpSandwich Native** - MochaMishu (GPL-3.0-or-later): native renderer
  ideas, streaming fades and LOD handling.
- **Beer, Beer RR and Beer-XOF** - Beer-XOF (GPL-3.0-or-later): yellow filter,
  neural rendering levels and raw reflections.
- **COROQ** (GPL-3.0-or-later): scene and ray-tracing rest work.
- **GIN TONIC AMERICA** - ardu01 (GPL-3.0-or-later): haptics and controller
  prompts.
- **PengVIn** (GPL-3.0-or-later): power cable and upscaler fixes.
- **VODKA and Vodka Continued** - ClemEsBot1 and contributors
  (GPL-3.0-or-later): stability and memory fixes.
- **VI-Ultrawide** - outcome: ultrawide support (see
  `licenses/VI-Ultrawide-CREDITS.txt`).
- **RenoDX** - clshortfuse, Carlos Lopez Jr. (MIT): HDR tone mapping.
- **VISE** - letilav0 (MIT), with ViceHook by Ethan Aldrich, Luau by Roblox
  Corporation and Lua.org, PUC-Rio, and Kerosene by ACDevkit and contributors.
- **VIrage** - VIrage-bench (GPL-3.0-or-later): headless benchmark runtime.
- **Suspect**, **Mandy**, **Caipirinha**, **Nerr 7.1 and beef-71**,
  **dualsense-ps5-parity**, **PadLights**, **LarpCity**, **larp-weather-fix**,
  **lmb-sun-shadow-fix** and individual contributors credited in
  [CREDITS.md](CREDITS.md).

## Bundled runtime components

- **Microsoft Direct3D 12 Agility SDK** (Microsoft): `D3D12Core.dll`, see
  `licenses/D3D12-LICENSE.txt`.
- **D3D12 Memory Allocator (D3D12MA)** - AMD (MIT): see
  `licenses/D3D12MA-LICENSE.txt` and `licenses/D3D12MA-NOTICES.txt`.
- **faster-startup** - Zlizz3R (MIT): see `licenses/faster-startup-LICENSE.txt`.
- **libdeflate** - Eric Biggers and Google LLC (MIT): see
  `licenses/libdeflate-LICENSE.txt`.
- **Opus** - Xiph.Org and contributors (BSD-3-Clause): see
  `licenses/opus-LICENSE.txt`.
- **RenoDX** - Carlos Lopez Jr. (MIT): see `licenses/RenoDX-LICENSE.txt`.
- **AMD Anti-Lag 2 SDK** (MIT): `ffx_antilag2_dx12.h` is used under the MIT
  licence.
- **AMD FidelityFX SDK**, **NVIDIA DLSS / Streamline**, **Intel XeSS** and
  **SDL3** are downloaded separately from their publishers by the launcher or
  by `scripts/get-runtimes.ps1`; their own licences are kept with the files.
