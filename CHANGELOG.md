# Changelog

HITMAN-V7 is a fork of VIctory for NVIDIA RTX cards (see README.md).

**How to read it:**
- Newest first.
- "Off unless set" means the switch changes nothing until you set it.
- Figures come from an RTX 5080 at 4K output with DLSS Quality and no frame generation, unless a line says otherwise.

## V7.1.1 (2026-12-03)

The program is built from this snapshot and is on the Releases page as `victory.exe`. The game itself runs as in V7.1 +
warm-up, except the crash fix for texture copies below (on; `VICTORY_COPY_THROUGH=0` turns it off): everything else new
below is off unless set, or is a script or a test. The program was rebuilt on 2026-12-03 with that fix and one more
counter; the version stays V7.1.1.

### Fixed
- **A run ending with "a host command list did not close":** the game copies some textures between compressed formats
  of different families with the same block size (BC3 into BC7), which the console does as a byte copy but Direct3D 12
  refuses. Such a copy now goes through a buffer, bytes unchanged; every other copy is recorded as before. Seen twice
  in play (2026-12-02 and 2026-12-03); tested with a BC3 to BC7 copy over three levels under the debug layer. In play
  so far: no crash and no new debug-layer errors in a 4-minute run, where that copy did not come up.
  `VICTORY_COPY_THROUGH=0`: as before.
- **"Doesn't launch" with no reason:** a double-clicked `Play-V7.cmd` closed its window on any error. Every error now
  stays on screen until a key is pressed: no game dump found, no `victory.exe` in `target\release`, or the game ending
  with an error (its exit code is shown; send the lines above with your report). `HITMAN_NO_PAUSE=1` skips the pause.

### Added
- **The startup progress line** in the program itself (`VICTORY_STARTUP_PROGRESS`, set by `Play-V7.cmd` for the
  panel). Earlier release programs did not write it, so the panel fell back to the game's log.
- **Diagnostics, off unless set:**
  - `VICTORY_GPU_SAMPLE`: the card's gaps between lists in sampled frames, and lists that no sum counts;
  - `VICTORY_GAP_LOG_MS=<ms>`: logs a present that comes after a gap longer than that;
  - `VICTORY_ALIAS_COUNT=1`: counts the game's page-mapping copies that change nothing (counts only, nothing skipped).
- **A test** of one buffer seen at three addresses (one read-only) across a fence: what the CPU writes reaches the card,
  and what the card writes reaches every address after the fence.

## V7.1 + warm-up, startup panel (2026-12-03)

### Added
- **An optional launcher window** (`Launcher-V7.cmd` → `tools\HITMAN-X-Launcher.ps1`):
  - The choices: Preload shaders, and Frame generation 2x. Play runs `Play-V7.cmd` with `fg` / `nowarmup nopanel`.
  - Nothing is forced: `Play-V7.cmd` alone is unchanged.
  - Steps and errors go to `%TEMP%\HITMAN-X\launcher.log`.
- **The HITMAN-X startup panel** (`tools\startup-panel.ps1`), started by `Play-V7.cmd`. Turn it off with
  `Play-V7.cmd nopanel`.
- **What it shows:**
  - "Preparing shaders..." with a moving bar until the total is known;
  - then the integer percentage and "ready / total pipelines ready";
  - only listed pipelines that have a host pipeline count as ready, cache hits included. A started pipeline is not a
    ready one. Failures are shown apart.
- **When it closes:**
  - when every listed pipeline is ready or failed;
  - when the warm-up has gone quiet with the game showing frames (the rest are made in the game);
  - after 3 minutes at the latest;
  - at once without a list.
  - If the game ends first, it says so with the exit code.
- **The game's side** (`VICTORY_STARTUP_PROGRESS=<file>`, off unless set):
  - one line, replaced at most every 100 ms: total, started, ready, failed, frames, idle time;
  - each key is counted once;
  - nothing changes in the game when the switch is unset.
- **Tests:** `tools\startup-panel.test.ps1` runs the panel against mocked progress in twelve cases: cached, zero-work,
  partial, failed, early exit, another run's file, nothing matched, a loading pause, stuck, log fallback, no signal, and a
  game that never starts.

## V7.1 + warm-up (2026-12-03)

### Added
- **Pipeline warm-up** (`VICTORY_EARLY_LIST`, on in `Play-V7.cmd`; turn it off with `Play-V7.cmd nowarmup`).
  - The 1,965 pipelines listed in `early-keys.txt` are made while the title starts, instead of at their first draw.
  - Only keys are kept. No compiled pipeline library is kept between starts.
  - Results, from two pairs with it off and on, same route:

    | | Off | On |
    |---|---|---|
    | Loading | 74 s | 64 s |
    | Freezes over 1 s | 2.9-4.6 s a session | 0-3.5 s a session |
    | p99 frame | 196-215 ms | 129-200 ms |
    | Hitches over 100 ms | 72-80 a minute | 47-76 a minute |
    | Median frame | ~48-50 ms | unchanged |
    | Memory | | unchanged |

- **Key recording** (`VICTORY_EARLY_LIST_SAVE=<file>`, off unless set).
  - Writes the keys a session used.
  - Also writes `<file>.waits.txt`: how long the draws waited for each pipeline, and how long it took to make.
- **Diagnostics,** all off unless set:
  - `VICTORY_GPU_SAMPLE=<s>`: one frame every `s` seconds, with every command timed on the card. It ranks the 30
    heaviest programs and names the start, the closing steps and the state preludes of each list.
  - `VICTORY_HEAVY_LISTS`: also counts how each heavy list's indirect draws are clamped.
  - Two benchmark tests (ignored by default): the floor cost of an indirect mesh draw, and the cost of a list boundary.

### Found (measured with the tools above)
- **Freezes:**
  - 84 % of freeze time was draws waiting for pipelines the driver was still compiling;
  - 1 % was storage reads.
  - The warm-up targets the first.
- **Card time:**
  - The title's own commands are 33-34 ms of a sampled frame, with no single hotspot (the heaviest program is
    1.1 ms).
  - The layer's recording costs under 0.2 µs an indirect draw: argument clamps, root constants and pipeline binds
    together.
  - Closing the lists costs at most ~2.7 ms a frame.
- **Long frames over 250 ms:**
  - The title's main thread waits on a fence that the layer signals after the card's writes are copied back.
  - The worst traced frame (598 ms) was the main thread blocked on a Windows memory-manager lock, while a large-page
    rebuild walked the layer's many views of title memory with RAM nearly full.
  - Not fixed yet.
- **Flat or blurry near roads:**
  - The terrain's virtual-texture feedback image is cleared every frame and never written, so no pages are requested.
  - What should write it is not found yet.

### Not adopted (tested)
- A larger warm-up list of 3,120 keys: p99 302 against 143 ms, and +1.3 GB.
- Helper-lane wave operations (Shader Model 6.7) for the vehicle shaders: no speed gain and no visible change.
  The code stays in, opt-in.

## V7.1 (2026-12-02)

- **Hitman-X HUD,** with Off, Play, Benchmark and Diagnostics views (`VICTORY_HUD`, F3 to cycle).
  - Play is the default.
  - Diagnostics shows each reading with its unit and window, 60-second graphs, and the machine's CPU, RAM and GPU
    names.
  - Cost at 4K: 13-15 µs a frame on the presenting thread.
- **Finer refresh path** (`VICTORY_TAKE_FINE=1`, still off by default): its dirty ranges now go up sorted and joined.
- **Diagnostics,** off unless set:
  - heavy-list timing (`VICTORY_HEAVY_LISTS`);
  - buffer lock timing (`VICTORY_BUFFERS_TIMING`);
  - PIX and Nsight markers (`VICTORY_MARKERS`, `VICTORY_PIX`).

## V7 (2026-12-01)

- **Shaders on NVIDIA:** max, min and med3 in exact host float forms (`VICTORY_HOST_FLOAT`, from foxhound).
- **Particle emitters** from models are translated instead of dropped (`VICTORY_EMITTERS_WIDE`, from foxhound).
- **Shadow rays** with no acceleration structure count as occluded, which fixes the grid of white dots in the shade
  (from trustno1's VIctory-NVIDIA).
- **Tearing presents** where Windows allows them (`VICTORY_TEARING`).
- **Pads without XInput** work through the joystick driver (`VICTORY_JOYSTICK`).
- **Closing the window** ends the game cleanly.

## V6 (2026-11-30)

- 32 MiB texture allocation blocks below 20 GiB of card memory (0.3-0.6 GB less in blocks).
- Versions before V6 brought DLSS and frame generation through NVIDIA's Streamline, with Reflex. The fixes taken from
  other forks are credited in README.md.

## Known issues

- **Long frames over 250 ms,** about 7-12 a minute: see "Found" above.
- **Near roads stay flat** in the city: the virtual-texture feedback above.
- **With frame generation:**
  - textures can go missing when card memory is full;
  - a hold at 71.4 ms (14 fps) happens mostly with RTSS or MSI Afterburner open.
- **Native 4K (DLAA)** crashes at start. Use DLSS Quality.
- **Ray tracing** is off.

## Next

- Time the layer's own lists on the card: about 8-11 ms a frame of card work sits outside the title's commands.
- Find what writes the terrain feedback image (the flat roads).
- A warm-up list built from real play, limited to the pipelines whose first use waited long.
- A design for the long frames: fewer views of title memory, and when the CPU-pacing fence may be signalled.
- Bring the FP16 rounding fix and the mesh lane-count fix onto this line.
