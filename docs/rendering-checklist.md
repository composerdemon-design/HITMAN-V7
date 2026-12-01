# Rendering checklist (NVIDIA, Series S profile)

One PC: GeForce RTX 5080 16 GB, 32 GB RAM, Windows 11. The release build, run with
`Play-VIctory.cmd`'s switches (Series S profile). Only what a run on this tree showed
is written here; findings from other trees are leads until seen again here.

Statuses: **Working** (no change needed), **Confirmed broken**, **Under
investigation**, **Root cause identified**, **Fix implemented**, **Gameplay
validated**, **Untested**. "Seen" means in the player's recording or screenshot of a
run, or in that run's log; the run is named.

Rules for this list: an item is verified before it is touched; a fix is the smallest
that does it, in a commit of its own, and is taken back if it costs something that
worked. What works is left alone.

Checkpoint: tag `checkpoint-2026-11-26` (the download, mouse support, the wave-wide
safeguard).

## Before anything else

| Item | Status | What is known |
|---|---|---|
| A run after the first looks wrong: colours in bands, the sun a black disc, the water white, patches of noise | **Confirmed broken** | Runs peppa-series-s-mouse and peppa-mouse-no-overlay (bad) against peppa-series-s and peppa-mouse-fresh-pipelines (good), the same executable in the last three. With `cache-pareto\pipelines` renamed away before the start the picture is right. Narrowed (run peppa-library-kept-lists-dropped): with `host-pipelines.bin` kept (2,242 pipelines loaded from it) and `early-pipelines.txt` and `slow-pipelines.txt` moved away, the picture is right from the start, for 36 minutes. So it is the lists (the title pipelines started at creation, during loading), not the compiled pipelines. Why starting them early costs the picture is not known. What the logs of two bad and three good runs say (first 150 s): the bad ones start 1,997 and 2,057 title pipelines at creation and have them all made within seconds, the good ones 19 (the confirmed scene and bake producers); the host pipeline is made from the same shaders and state either way (`make.rs`), so it is when, not what; warnings are alike in kind and number. Parked with its workaround in place: the two lists are moved away before every run, and no item below is judged from a run that had them. |

## Kept as they are

| Item | Status | What is known |
|---|---|---|
| Mouths and faces move in cutscenes | **Working** | The player, run peppa-series-s (a face mid-word). `pipeline/make.rs` `scene_input` prepares the head programs at creation; not to be touched. |
| Mouse and keyboard as the stand-in pad | **Gameplay validated** | Commit 26a4c6a; the player, run peppa-series-s-mouse. |
| Frame rate | **Working** | 21-25 fps in the world, 3,300-5,000 draws a frame, 25-27 GB private (runs peppa-series-s, peppa-mouse-fresh-pipelines). The figure later changes are held against. Over 36 minutes (run peppa-library-kept-lists-dropped): 13 fps at the median of 199 samples in the world, 4-10 in the town at night at 7,500 draws and more. |
| A long session | **Working** once | Run peppa-library-kept-lists-dropped: 36 minutes, through the boat, the island on foot, the seaplane, the town at night and several cutscenes; no error line, closed by the player. Private memory grew from 26 GB to 35.4 GB, with 0.7 GB of RAM free at the least and 68.1 GB committed: outside this phase, and what would end a longer session. |

## Lighting and environment

| Item | Status | What is known |
|---|---|---|
| Sun, its rays and its glitter on the water | **Working** | Recording of run peppa-series-s (boat scene). Black only in runs with the leftover pipeline cache. |
| Sky and clouds | **Working** | Same recording. Seams: not looked for. |
| Whites too bright, white haze, shadows black | **Root cause identified** (two causes) | (1) The burnt-out white is added after the layer. The layer's own captures of what it presents (diagnostics build, `VICTORY_CAPTURE`, 533 frames of run dump-base) have a blue sky with clouds and no clipping in every shot, while pictures of the same run's window taken from outside (PrintWindow) have a white sky (at-145 against frames 2627 and 2915). Windows has Auto HDR on for this executable (`HKCU\Software\Microsoft\DirectX\UserGpuPreferences`: `AutoHDREnable=2097` for target\release\victory.exe and target\diag\victory.exe, global `AutoHDREnable=1`) and HDR on for a monitor (`HDREnabled=1`). Not changed: a Windows display setting, the player's to try (Settings > System > Display > Graphics > victory.exe > Auto HDR off, or HDR off). Whether the player's eyes see what the captures show is not known. So pictures of the window cannot judge brightness; the layer's captures can. (2) Shade black: the ray activation left out, fixed in f394542 (next row). Rejected: the ambient stand-in as the cause of the white (the sky is as white with it off, run ambient-off). Not needed any more: the exposure read-backs (`VICTORY_WALLS_TRACE=1` would log them). |
| Blocks of screen tiles gone wrong | **Fix implemented** (f394542), remainder **Under investigation** | Cause: `CS_ScreenProbes_ActivateRays` was left out whenever the structure builder is off (`pipeline/make.rs` `left_out`, in the download). The screen probes then kept what their memory held, and tiles that straddle a silhouette showed it as stair-stepped blocks about 16 pixels wide (the probes are 80x45 over 1280x720). It builds up: the first world frames are clean (frames 1517-1545 of run dump-base), the blocks are there 250 frames later. With the program running (`VICTORY_ACTIVATE_RAYS=1`, then the fixed build): run activate-rays still had some (shirt, railing, ground, patches in the sky at-170), runs activate-rays-2 and fix-default none in the pictures looked at. Rejected, each by a run: leftovers in the diffuse-light image (run ambient-constant: `VICTORY_AMBIENT=constant:0.3` overwrites every pixel of it and the blocks stay); the left-out ray-tracing resolve (run rt-resolve: blocks as strong); read, not run: the stand-in's own passes disturbing the list's state (root signature, pipeline and tables are set again). Left: (a) whether stair-step blocks remain in longer play; (b) a white dotted patch of blocks beside the house's flood lamp (fix-default at-195, ambient-off at-170): another fault, suspected the lens flares' scan programs in the approximate form (`lens_flares:CS_ScanMip0-3`: 3c196d81eca7ff15, acf14a70f37fb012, f79824724d8e2daf, f0aa2b1e79275592), not tested. |
| Plants magenta | **Fix implemented** (f394542) for what the test scene shows; far vegetation **Untested** since | Same cause as the blocks: with the ray activation left out the probes' memory lit the blind magenta and the palms and bushes purple (base-1, base-2 at-170, rt-resolve at-245); with it running the blind is cream and the plants green (activate-rays, activate-rays-2, fix-default). The neon islands from the seaplane and the town at night have not been seen again with the fix: that needs the player's session. Rejected for this scene: the ambient stand-in (magenta with it off). Not shown: the kept-texture lead (`VICTORY_KEEP_SHOWN=0` gave five white pictures, unexplained, one run). Read and measured on the descriptor heap: the host heap has the title's slots 0-737,854, then 262,144 slots for per-draw tables, then the null slot 999,999, and shaders clamp indices only to 999,999, so an index from 737,855 on would read another draw's table, not null. The title does write view records up to slot 1,245,182 (a counter, taken out again), but those pages change every frame: its own per-draw tables, which the host makes afresh. In six dumped frames every heap index a draw named was below 737,855, the highest 733,178: 4,677 slots of margin in this scene. Whether a bigger place goes past is not known; if it does, wrong textures there are this, and the remedy (remapping indices) is a change of architecture. |
| Haze by day on the island | **Under investigation** | Same recording (about 7 minutes in): grey patches of haze over the middle distance, and the seaplane's take-off nearly white. Whether the scene has smoke and overcast of its own is not known. |
| Night streets, interiors, cutscene faces at night | **Working** as far as seen | Same recording: street lamps, headlights, a kitchen, two close-ups. Looked at in small stills only. |
| A vehicle's shadow comes out as a staircase of dark square tiles | **Reproduced**, cause not known | The player's session of 2026-11-26 with the fixed build (8d2d75c), a parking lot by day, pictures of the window in `D:\Games\victory-logs\2026-11-26_23-04-41\shots-burst1` (`shot-23-15-34-09.jpg`, `shot-23-15-31-96.jpg`, enlarged in `crop-van-tiles.png`). Under a parked van the ground is lit where its shadow should lie, and along that shadow a chain of squares is in shade, each a whole tile of about 16 pixels of the 1280x720 picture, the ground's texture seen in them: whole tiles shaded right, the tiles a shadow's edge crosses left lit. It moves with the camera and the vehicle (the player: "black tiles with moving shadows"). The shadows of trees, poles, buildings and the player are drawn to the pixel in the same pictures, so the tiled shadow pass works for those. Read in that run's log, nothing run for it: the title binds `cascadeshadows_classify` (`CS_ShadowTileClassify`, `CS_ShadowTileBalanceRTCost`, `CS_WriteRasterClassificationResults`, `CS_ShadowUnifiedClearRaster`), `cascadeshadows_processing` (minimum and maximum of the shadow maps), 18 forms of `cascadeshadows_rendering:CS_ShadowRenderTiled*`, `rtdirectionalshadows:CS_RTDistantShadowTrace*_Tiled`, `shadowmask:CS_TraceShadowRays_Checkerboard` and `sr_tracing:CS_RaytraceShadows_Mixed`; every one of them translated and has a host pipeline (the four programs that did not translate in that run are the two water ones and two of `vfx_triangleClip`). So nothing of the shadows is dropped for want of a pipeline. Two readings, neither shown: (a) the tiles an edge crosses are handed to the ray-traced shadows (the title balances a ray-tracing cost over tiles), which find nothing without the structures; (b) the pass that works a tile to the pixel reads a shadow map without the moving objects, while the tiles' classes come from one with them. Dumped since (run dump-shadow-2, diagnostics build of 20cb678, `VICTORY_THIN=0`, the save of 23:18; `D:\Games\victory-logs\capture\dump-shadow`): it is not the vehicles. Frame 1602 (`frame-1602.png`, the layer's own capture) has the staircase along the shadow's edge on the player's chest and arm, run dump-shadow `at-195.jpg` along the house's shadow on the ground, and the Series X profile shows the same (`2026-11-26_23-32-27_peppa-series-x-play\shots`). So it is the stair-step blocks of the row above, seen where a shadow's edge moves over the picture. The frame's order (`frame-1602-ops.txt`): `CS_ShadowTileClassify` 3629, `CS_ShadowTileBalanceRTCost` 3666, `CS_CalcRasterClassificationListCounts` 3671, `CS_CopyShadowTileCounts` 3677, which writes the 800 bytes at title address 0x97435fa40, then in another list the 18 `CS_ShadowRenderTiled*` (3888-3991) and the four `CS_RTDistantShadowTrace*_Tiled` (3831-3850), every one an indirect dispatch of one record whose groups are read from those 800 bytes, 32 bytes apart. None is dropped. So the tiles a shadow's edge crosses are worked by dispatches whose size the card computed a moment before, and reading (a) is out for the near shadows (the near ray-traced programs are not bound, only the distant ones). Suspected, not shown: those counts reach the dispatches stale. Two places in this tree can do that, both of the launcher's settings: `VICTORY_INDIRECT_BATCH=2` clamps the records of many indirect executions together at the first of them and, unlike `=1`, goes on after a dispatch that may have written arguments until the title waits (`draw.rs` `buffers_written`, `synced`); and title memory is copied over the host copy at a list's submission (`shadow.rs` `refresh`) with the copy back on a thread of its own (`VICTORY_RELAY=2`, `VICTORY_RELAY_COPY=1`). Run since, each once from that save unless said (folders under `D:\Games\victory-logs\bench`, `sheet.jpg` in each; the scene after loading goes another way every run, so one run a setting is a weak comparison and only a staircase seen counts): the staircase is there with `VICTORY_INDIRECT_BATCH=1` (shadow-batch-1, at-110, at-155 to at-200), with `VICTORY_RELAY_COPY=0` (shadow-relay-copy-0, at-200 to at-230; in that run the player's head is in pieces besides, see Torn geometry), with `VICTORY_RELAY=1` (shadow-relay-1, at-110), with `VICTORY_RELAY=0` (two runs: none in the eleven pictures of shadow-relay-0, plain in shadow-relay-0-b at-95, at-125, at-245; half the frame rate, 8 against 16 fps), and with `CS_ShadowTileBalanceRTCost` skipped (diagnostics build, `VICTORY_SKIP_PIPELINES=7b2c3c1db2298f44`, shadow-skip-balance at-95, at-125, at-170). No indirect record ran empty for want of its list's budget in any of these logs (0.00 a frame). **Rejected**, then: stale counts by the batch clamp, the relay in either stage, the copy queue, tiles handed to ray tracing by the cost balance, the budget. What the dumped frame shows instead: the shadow mask itself (`frame-1602-91-0x1864b179a50-1280x720-f61.png`) has the staircase: on the lit side of the edge across the player's chest the mask is worked to the pixel, on the other side whole tiles hold one value, and the border between runs along tile edges. So tiles next to an edge are taken for tiles wholly in shade (or wholly lit) and never worked to the pixel: the sorting of tiles is wrong at edges, not the passes after it. Where it was seen: under and beside the house on stilts, on the player under its roof, under vehicles; not in the shadows of trees on open ground in the same runs (those are of leaves, which may be sorted another way: not looked at). Not looked at yet: whether the reduced minimum and maximum of the shadow maps that the sorting reads (`cascadeshadows_processing:CS_ComputeMinMax`, the three `CS_MinMaxDilate`, `CS_MinMaxGenerateMipMaps`; 80x320 targets 0x1864b17ced0 and 0x1864b17d5d0) are right and of the same frame as the maps; the translation of `CS_ShadowTileClassify` itself (one thread a tile, 64 a group). In `CS_ShadowTileClassify`'s table two buffer views and two unordered views resolve to nothing in every dumped frame, with and without the fault on screen: taken for slots the program's form leaves unused, not shown. Compared on 2026-11-27 with Belobug's tree (`D:\Games\VIctory-Belobug-AMD-a-publier`, built in a copy `D:\Games\belobug-build` with the `host.rs` of its zip, diagnostics build, its launcher's settings, Series S, cache `cache-belobug`, same save): its second run (belobug-series-s-2, `crop-230.png`, `four.png`) has the house's shadow on the ground and the shadow on the player's back with smooth edges, no staircase and no black ground, at 3.5 fps against 16 here, with a torn slab of geometry and wrong textures on cap and shorts; its first run had the head missing. So the cause is among what that tree does otherwise. Its differences (an agent's reading of the diffs): no `left_out` at all (the ray-tracing resolve runs), `VICTORY_INDIRECT_REST` on by default, another rule for buffer views off their copy's elements, texture uploads in the same submission, no memory gating of texture uploads by default, and a translator that differs in wave and lane handling (LDS flag regions, partial final groups, no wave-wide default) and translates 31 containers more (25,694 against 25,663: the water's volumetrics and `shadowmask:CS_TraceShadowRays_*` among them). Tried here since, one run each: `VICTORY_RT_RESOLVE=1` (ours-rt-resolve-1): staircase as before (at-95, at-110, at-185 to at-215), **rejected**; `VICTORY_INDIRECT_REST=1` (ours-indirect-rest-1): the run stayed on the deck's cutscene with the deck black, no staircase seen in it, **not conclusive**. Left: repeat that one, then the translator's differences for the cascade shadow programs. Next: read the classify and min/max programs' instructions against their translation, and dump those two targets' values for a frame with the fault (the dump's pictures are normalised and tell nothing of the values). |
| Black patches on the ground | **Seen**, not looked into | Same session, the yard and the road by the player's house (`shots\shot-23-10-34.jpg`, `shot-23-10-45.jpg`): pitch-black blobs with dotted edges on the dirt road and the asphalt, at the same place in the world from shot to shot, where nothing stands to cast a shadow. Could be puddles or wet ground with nothing mirrored in them (the hits of the mirrored rays are not resolved, see Ray tracing); a guess from pictures. Seen larger since: in runs shadow-base (at-125 to at-215) and shadow-relay-0-b (at-140 to at-230, at-275, at-285) most of the sand around the house is black while the tyre tracks, the grass and everything standing on it are lit, and it comes back by itself (shadow-base at-230). So one layer of the ground's material goes missing for a time; which, and why, not looked at. Not there in the other runs of that night from the same save. The Series X profile (`2026-11-26_23-32-27_peppa-series-x-play`, three minutes): a sharper picture, the same shadow staircase, 5 to 9 fps, 28.2 GB private with no free memory and 67.9 GB committed (the page file grown), the player's head missing in the one picture looked at. |
| Ambient occlusion, bloom, exposure, particles, weather | **Untested** | Not looked at closely yet. |

## Ray tracing

| Item | Status | What is known |
|---|---|---|
| The title's ray tracing | **Confirmed broken** (off by configuration) | The title builds its structures with compute programs of its own and walks them in its shaders; nothing here goes through the host's DXR. The builder is off unless `VICTORY_BVH_BUILDER=1` (`pipeline.rs`: unproven, its stages run all or none), and without it the resolve programs (`CS_RaytracingResolve`, about 1,000) and `CS_ScreenProbes_ActivateRays` are left out (`pipeline/make.rs`). None of the three switches is set by the launcher. The title loads its ray-tracing packs. |
| What is dropped a frame for lack of a pipeline, and the indirect executions dropped | **Root cause identified** | The diagnostics build names the reasons (frames of run dump-base): 276 times "shades ray-tracing hits without BVH, left out" (the resolve), once the ray activation (before f394542), 56 times "a stage of the ray-tracing structure builder, which is off"; nothing else. With `VICTORY_RT_RESOLVE=1` the indirect executions dropped fall from about 914 a frame to 2 (run rt-resolve), with no change to the picture's faults, a black picture for the first 95 s while about 1,000 pipelines are made, and 1.3 GB more memory: left out as it is. So what is dropped is ray-tracing work that has nothing to shade without the builder, apart from the ray activation, which runs again. |
| Moving it onto the host's DXR | not begun | A change of architecture: asks for approval first. |

## Water

| Item | Status | What is known |
|---|---|---|
| Surface, waves, wake, reflections in the boat scene | **Working** | Recording of run peppa-series-s; no tile missing. |
| Volumetrics under the surface (`water_shading:CS_TransmissionVolumetrics_Tiled`, `_Tiled_LocalLights`) | **Confirmed broken** | "no wave32 lowering for this wave64 program" in every run's log; one dispatch a frame each dropped. What the picture loses is not established: the surface looks right without them. |
| The same in the exact form (`VICTORY_WAVE_WIDE=1`, or the two alone with `VICTORY_WAVE_WIDE_ONLY=5dc3b25986622949,6f225b641c5b0708`) | **Under investigation**; one change tried and taken back | All five `CS_TransmissionVolumetrics*` translate, validate and make pipelines on this card in that form. The water gets its volume and colour, and rectangles of it come out grey or dark (run water-pair-before, `at-120.jpg`; the player's screenshot of run peppa-wave-wide; the same in avatarmanz's tree). Read in the code and the two programs' instructions (an agent's reading, not run): in the march loop a mask is applied and the region behind it skipped when no lane is left (`s_cbranch_execz`, Tiled 0x2da8, LocalLights 0x4d24); inside is a loop whose exit test sits in a skip of its own; `ir::without_skips` leaves the outer skip out and the wave-wide form is built on that, so with no lane in the mask the loop would run to its limit of 4,096 rounds and end the program for the whole group before its final stores. Tried on that reading: skips around loops kept for the programs named by `VICTORY_WAVE_WIDE_ONLY` (a unit test of it and all 282 of `victory-shader` passed; the patch is kept as `handoff/water-loops-kept-attempt.patch`). Run water-pair-after: the rectangles are there as before (`at-145.jpg`, `at-170.jpg`), the largest at the same place on the screen as in the run before although the camera is another (about x 770-955, y 400-475 of the 1920x1080 picture), others elsewhere. So the change was taken back (the tree is as committed), and that reading is not confirmed: either the loop is not what leaves the tiles, or the kept skip was not the base the form was made from (not looked at: `VICTORY_WAVE_WHY=1` says which). A patch that stays at one place on the screen whatever is seen there speaks for which tiles are worked (the list of tiles, its count, the order of the two host waves in a group) rather than for what the water is there. Next: `VICTORY_WAVE_WHY=1` on the two containers; a frame dump with `VICTORY_THIN=0` of the tile list and the programs' targets; the second reading (the group's shared minimum and maximum set only when thread 0 is live). The switch stays unset. |
| Underwater, foam, colour and transparency elsewhere | **Untested** | |

## Shaders that do not run

| Item | Status | What is known |
|---|---|---|
| `vfx_triangleClip:CS_DefragHeap_ComputeRelocations`, `CS_CollectTriangles_Meshlets` | **Confirmed broken** | 64-lane programs in thread groups of 128 and 1,024: no form for 32 lanes, with or without `VICTORY_WAVE_WIDE`. What they draw is not known. |
| 206 containers that do not translate with the wave-wide form, 226 without (of 25,889) | **Under investigation** | Mostly `GS_VoxelizeGeneric` ("an address in an SGPR that is no root parameter") and `shadowmask:CS_TraceShadowRays_Full` / `_Half` ("a descriptor read only as data"). Which of them the title asks for in play is not known. |
| Indirect executions dropped, 380-950 a frame in the world | **Root cause identified** | The left-out ray-tracing resolve: see Ray tracing above. |
| Device methods 0x218 and 0x1c8 | **Untested** here | The title goes without those pipelines (logged). Looked at only if a confirmed fault leads there. |

## Textures, materials, geometry

| Item | Status | What is known |
|---|---|---|
| Textures and surfaces that come late or stay coarse ("shaders not loading", the player) | **Root cause identified** | Not the pipelines: none is waiting to be made in the world (run peppa-window-1080, "0 being made" in every report). The card's memory is full: the system gives the title 13.1 GB of the card's 16, it has 11.7-11.9 GB in use, and the log says "textures picked by index: the card has no room for more; they wait" (71 lines in four minutes) and, with 2.8 GB of RAM free, "host memory pressure: limiting texture prefetch". Other programs held 3.8 GB of the card at that moment (the desktop's compositor 2.3 GB, a browser, a recorder, a camera tool). No fix made: what the title's copies need on the card is memory work, outside this phase; closing other programs gives the title more of the card. With the borderless window over 3840x2160 the title has 13.2 GB in use of a 13.2 GB budget four minutes in and 103 "no room" lines, against 11.7-11.9 GB and 71 lines with the 1920x1080 window at the same age (one run each, not the same scenes). |
| Wrong contents on some surfaces in some runs | **Confirmed broken** (seen in two runs, cause not known) | Run long-fix, from 180 s to its end: the far water a tall band of noise, the umbrella and the table with noise for a texture (`at-180.jpg`, `at-420.jpg`, `at-900.jpg`); the same build at the same camera and age in run fix-default is right. Run fix-430: the ladder and a piece of railing black in three shots. Not in the control without the ray activation (one run of seven minutes), so the fix is not cleared of it by more than the kind of fault: whole textures, not light. Free RAM was 0.4 GB in both. Leads, none tested: the kept-texture rule and the uploads ahead (`VICTORY_KEEP_SHOWN`, `VICTORY_UPLOAD_AHEAD`), the card's memory being full. |
| Geometry torn into huge triangles | **Under investigation** (not reproduced; needs a long session) | The 19:42 run, the town at night (pictures 20:00:16 and 20:00:31): giant faces from the pickup's cab across a third of the picture; gone before and after. 30.5-30.9 GB private, 1.1-1.7 GB free. Read in the code since (file and line in `handoff/phase2-notes.md`): with `VICTORY_RELAY_COPY=1` the fetch runs on a copy queue of its own, unordered against later submissions, and can bring back a later flight's half-written bytes, which are merged into title memory and sent up again over the card's right ones (`host/torn.rs`; the ignored test in `host/upcheck.rs` shows it: "without VICTORY_FETCH_CHECK=1 most are wrong"). Mesh vertex streams are root views, and stale bytes there are named as a cause of "exploded triangles" (`draw.rs`). Two silent paths under memory pressure give wrong vertices too: a root view left unset when a host copy cannot be made (`draw.rs` 1790), and a late copy from the PC's side when an upload buffer cannot be made (`host.rs` 4295). That run's log has neither warning ("no shared buffer", "no upload buffer"), which leaves the relay copy as the lead. The refused pipeline 7f61193d2c0e5f22 (0x8007000E) is refused in the 36-minute run too, where nothing tore: unlikely the cause. Next, in a session of the player's: `VICTORY_FETCH_CHECK=1` (it counts and repairs; its line "fetched pieces checked per frame" needs `VICTORY_LOG=info`; 3-4 ms per 96 MB hashed); if the tearing stays away and its second number is above 0, then `VICTORY_RELAY_COPY=0` as the control. |
| Skin, hair, clothes, buildings, far models, flicker, tiling | **Untested** | |

## Cutscenes

| Item | Status | What is known |
|---|---|---|
| Blur, depth of field, fringes in the opening | **Untested** | No recording of the opening on a clean cache in this tree. (In avatarmanz's tree the blur was made whole and focused wrongly; not known here.) |
| Motion blur, temporal anti-aliasing | **Untested** | |

## Interface

| Item | Status | What is known |
|---|---|---|
| Subtitles, objective text, button prompts | **Working** | Recording of run peppa-series-s. |
| Pause menu's map | **Working** | Same recording. |
| Small map in play | **Working** as far as seen | In the town it shows roads and the route (run peppa-library-kept-lists-dropped). On open water it is a plain panel with its markers, which may be all there is to show there. |
| Main menu, photo mode | **Untested** | |
| The window's size | **Gameplay validated** | `VICTORY_WINDOW=1920x1080`: the title's window is made with a picture of that many pixels of the screen (`lifecycle.rs`), measured 1920x1080 on a 3840x2160 screen at 150 %, where the title's own window is 1280x720 scaled units and its picture stretched twice. The player: the picture shows (run peppa-window-1080). A window resized from outside while the title started stayed white. `VICTORY_WINDOW=borderless`: no frame, over the whole main screen (measured 3840x2160 at 0,0); the player: looks right (run peppa-borderless). The picture is the title's, stretched: the Series S profile renders no more for a larger window. |

## Programs without an exact 32-lane form that play uses

Of the 1,302 compute programs bound in this tree's runs here: four do not translate by
default (the water's volumetrics) and 19 run in the approximate form (each host wave
answering for its half of a 64-lane wave): `indirect_light_probes` (three),
`lens_flares:CS_ScanMip0-3`, `scattering_transmittance_system` (two),
`ptfx_CS_lightAtlas_Sprite` and `_Trail`, `tiled_lighting:CS_ClusterLightsWorldSpace`,
`shadowmask:CS_GenerateShadowMasks_HairOnly`,
`sr_denoising:CS_TemporalResolve2_Opaque_FrameStatistics`,
`sr_tracing:CS_DeferredFallbacksAlpha_SkyProbe`,
`firevbuffer:CS_EntityFireResolve_Scalarized`,
`vfx_proj_decal_vbuffer:CS_ProjDecalResolve_Vectorized`,
`water_interaction_foam:CS_DisturbersContribution`,
`shader_binning_utils:CS_GenerateShaderBinOffsets`. None is shown to cause a fault
seen. `VICTORY_WAVE_WIDE_ONLY` gives named ones the exact form.

## Plan, in order

One change a run, each against a run without it, same place in the game. Done on
2026-11-26: the ambient settings' test, the tile blocks' cause, the magenta in the test
scene, the reasons for dropped work, the brightness (found outside the layer).

1. The player's session with the fixed build (f394542): the walk by day, the seaplane,
   the town at night. Whether the neon islands and the night's magenta plants are gone,
   and whether stair-step blocks remain. Not reachable by the unattended runs.
2. Brightness: the player tries Auto HDR off for victory.exe (Windows setting) and says
   whether the white sky and haze go.
3. The white dotted blocks beside lamps: one run with
   `VICTORY_WAVE_WIDE_ONLY=3c196d81eca7ff15,acf14a70f37fb012,f79824724d8e2daf,f0aa2b1e79275592`
   (the lens flares' scan programs in the exact form), against a run without.
4. Textures that come out wrong in some runs (see Textures): a run with
   `VICTORY_KEEP_SHOWN=0` repeated with the diagnostics build's own captures, then
   `VICTORY_UPLOAD_AHEAD=0`, one at a time.
5. Remaining stair-step blocks: a frame dump with `VICTORY_THIN=0` (with thin recording
   the dump of a frame is incomplete), following the screen probes' images.
6. Torn geometry: `VICTORY_FETCH_CHECK=1` in a long session (see its row).
7. Water volumetrics: `VICTORY_WAVE_WHY=1` on the two programs, then a frame dump of
   the tile list (see the Water rows).
8. The cutscenes' blur and the opening: not seen on a clean cache in this tree.
9. Triangle clipping (two programs, groups of 128 and 1,024): translator work, once
   something seen points at them.
10. Ray tracing's structure builder: unproven and may crash; asks for approval. Research
    below.

Parked with a workaround: the saved pipeline lists. Outside this phase: the card's
memory and the PC's.

## Ray tracing: what is there and what is missing (read, nothing run)

From `docs/fork-ray-tracing.md` and the code. The title does not use a ray-tracing API:
traversal is compute code over its own structures (64-byte nodes in the console GPU's
format), 52 builder programs build and refit the dynamic ones every frame, and only the
per-node test is an instruction (`image_bvh64_intersect_ray`), which this tree emulates
in DXIL and tests against a reference (`victory-shader/src/bvh.rs`). So the host's DXR
does not fit: the layer never sees the geometry behind the structures, and the traversal
lives in 64 of the title's programs. What exists: the builder programs translate, title
memory by raw address from shaders, 59 of 64 trace programs. What is missing or open, in
that document's words: dynamic structures overlap each other (the title reads a new
structure's compacted size one or two frames late and our submissions land later still;
waiting for them did not mend it and costs 20 ms a frame); five shadow-mask trace
programs do not translate; the builder costs some 40 ms of the card's time a frame in a
room; a partly working builder wrote garbage bounds and crashed the title, hence the
all-or-none rule and `VICTORY_BVH_BUILDER=1` staying off. Without it: the ray activation
runs (f394542), the resolve of hits is left out, and `VICTORY_AMBIENT` stands in for the
light. Nothing here was switched on.

## No Noxes repository

None on this PC (D:\ and the user folders searched). Compared instead: the old tree
(`Downloads\VIctory-7900XTX-main`) and `D:\Games\Avatarmanz\VIctory-7900XTX-main`.
Neither leaves out the ray activation: that skip is peppa's own. Avatarmanz's
`ambient.rs` has more (a clock-based settling of the slow mean,
`VICTORY_AMBIENT_SETTLE`, and a light probe); not taken over, nothing seen asks for it.

## Tools here

The D3D12 debug layer is installed (`VICTORY_D3D12_DEBUG=1` with `victory translate
--pipelines`). PIX and Nsight are not. A frame capture needs the diagnostics build:
`VICTORY_CAPTURE=<folder>` saves what the layer presents (the measure for brightness),
`VICTORY_CAPTURE_WORLD=1`, `VICTORY_CAPTURE_WORLD_ALSO=<frames>` and
`VICTORY_DUMP_TARGETS=1` dump a frame's targets and its operations with the reason of
each drop. With `VICTORY_THIN=1` such a dump is incomplete (list calls are translated
after the present and counted to a later frame): use `VICTORY_THIN=0` for one.

Tests on this card (release, `victory-gpu`, `victory-shader`, `victory-hle`,
2026-11-26): all pass but two of `victory-gpu`,
`indirect::tests::host_list_budget_starts_empty_at_each_submission` and
`warp_batch_charges_every_execution`. Both fail the same way on the untouched
download and pass with `VICTORY_INDIRECT_REST=1`: this tree's default no longer lets
one oversized record spend its list's budget, and the two tests still expect it to.
Left as they are.

Unattended runs: `D:\Games\peppa-bench.ps1` (outside this repository) runs a setting
on a copy of the saves, brought into the world by `VICTORY_KEYS`, with pictures of the
window and frame figures, and closes the game; `D:\Games\bench-sheet.ps1` makes a sheet
of a run's pictures. Allowed by the player on 2026-11-26.

## Unattended runs, 2026-11-26

Same copy of the save, same keys, the deck of the player's house by day (a cutscene
that goes round several cameras, so equal runs differ in which shot is on screen: the
draws a frame run from 5,400 to 11,600 and the frame rate with them). Medians from
110 s on unless said. Folders under `D:\Games\victory-logs\bench`. No error line in
any run; all closed by the script with exit 0.

| Run | Setting | s | fps | ms | draws | indirect dropped | private max GB | free min GB |
|---|---|---|---|---|---|---|---|---|
| `11-26_20-21-20_base-1` | the launcher's | 201 | 22.1 | 46.1 | 5948 | 914 | 24.80 | 0.53 |
| `11-26_20-59-20_base-2` | the launcher's | 201 | 19.3 | 52.2 | 6428 | 914 | 24.87 | 0.56 |
| `11-26_20-25-03_ambient-off` | `VICTORY_AMBIENT`, `_AIR` unset | 201 | 22.4 | 44.7 | 6124 | 921 | 24.83 | 0.50 |
| `11-26_20-28-28_keep-shown-0` | `VICTORY_KEEP_SHOWN=0` | 201 | 21.2 | 47.1 | 6280 | 911 | 24.69 | 0.76 |
| `11-26_20-41-40_ambient-constant` | `VICTORY_AMBIENT=constant:0.3` | 200 | 15.8 | 63.4 | 5994 | 930 | 25.30 | 0.23 |
| `11-26_20-45-16_activate-rays` | `VICTORY_ACTIVATE_RAYS=1` | 201 | 18.9 | 52.9 | 8009 | 879 | 25.41 | 0.36 |
| `11-26_21-02-45_activate-rays-2` | `VICTORY_ACTIVATE_RAYS=1` | 202 | 22.2 | 45.1 | 6243 | 928 | 25.12 | 0.60 |
| `11-26_20-48-47_rt-resolve` | `VICTORY_RT_RESOLVE=1` (from 200 s) | 302 | 20.9 | 48.1 | 5725 | 2 | 26.15 | 0.59 |
| `11-26_20-54-21_dump-base` | diagnostics build, frame dump (from 150 s) | 280 | 17.1 | 58.4 | 7699 | 897 | 25.14 | 0.58 |
| `11-26_21-07-29_fix-default` | the fixed build (f394542) | 202 | 18.0 | 61.8 | 9459 | 914 | 25.11 | 0.63 |
| `11-26_21-11-16_long-fix` | the fixed build, 15.5 minutes | 931 | 19.8 | 50.4 | 6873 | 914 | 26.39 | 0.42 |
| `11-26_21-26-58_control-no-activate-430` | fixed build, `VICTORY_ACTIVATE_RAYS=0` | 431 | 20.7 | 48.5 | 6245 | 921 | 25.05 | 0.65 |
| `11-26_21-34-29_fix-430` | the fixed build | 430 | 18.8 | 53.9 | 6257 | 928 | 25.44 | 0.38 |
| `11-26_21-41-54_water-pair-before` | fixed build, `VICTORY_WAVE_WIDE_ONLY` for the water pair | 202 | 20.7 | 48.4 | 6353 | 926 | 25.37 | 0.50 |
| `11-26_21-52-21_water-pair-after` | the same with the change that was taken back | 200 | 18.3 | 54.7 | 4334 | 930 | 24.60 | 0.27 |

What they showed (pictures `at-<seconds>.jpg` in each folder, `sheet.jpg` in some):

- Before and after f394542: `base-2\at-170.jpg` (dark house, purple palms, black blocks)
  and `control-no-activate-430\sheet.jpg` (dark house, magenta blind, blocks, in every
  shot for seven minutes) against `activate-rays-2\at-95.jpg`, `at-145.jpg`,
  `at-170.jpg` and `fix-430\sheet.jpg` (the house teal and lit, the blind cream, plants
  green, in every shot for seven minutes).
- Frame rate and memory with the fix: the same within the spread of equal runs (without:
  22.1, 19.3, 20.7 fps; with: 18.9, 22.2, 18.0, 19.8, 18.8, at draws from 6,243 to
  9,459). Private memory at most 0.3 to 0.6 GB higher in the fixed runs of equal length
  (25.1-25.4 against 24.8-25.1 GB); 26.4 GB after 15.5 minutes. The measuring is coarse:
  other work ran on the PC during some runs (ambient-constant's 15.8 fps is that).
- Stability: 15.5 minutes with the fix, no error, no warning of a new kind, closed
  cleanly; idle on the deck, the cutscene's cameras going round. Not play.
- `ambient-constant`: the blocks stay with every pixel of the diffuse-light image
  overwritten.
- `rt-resolve`: blocks and magenta as before; black picture at 95 s.
- `water-pair-before`, `water-pair-after`: the water blue with its volume in both, the
  grey rectangles in both (see Water). In the run before, stair-step blocks on the shirt
  and under the railing too (`at-120.jpg`): the fix does not end them in every run.
- `keep-shown-0`: five pure white pictures, no error in the log. Not explained.
- Seen once and not explained, run `long-fix` from 180 s on: the far water as a tall
  band of noise and the umbrella and table with noise for a texture
  (`long-fix\at-180.jpg`, `at-420.jpg`, `at-900.jpg`). Not in `fix-default` at the same
  camera and age, nor in `fix-430` or the control. In `fix-430` the ladder and a piece of
  railing are black in three shots. See Textures.

## Night of 2026-11-27: the baseline on branch `belobug-translator`

What is built on now: peppa's layer with Belobug's `victory-shader` (655b2dc, tag
`baseline-2026-11-27-smooth-shadows`), then peppa's translation of the face network and of the
head's skinning brought back (c305897), the title's output size as switches (ca60f6f) and the
wave-wide form for named programs (fcb7b76). Saved builds and their launchers:
`D:\Games\victory-baselines\2026-11-27_smooth-shadows` and `2026-11-27b_faces`.

| Item | Status | What is known |
|---|---|---|
| Shadow tiles (the staircase) | **Gameplay validated** on the baseline, with a condition | Smooth with Belobug's translator and the pipeline cache folder moved aside before the start (runs split-belobug-translator-1, face-head-port, pipeline-wait-20s; the player's sessions of 01:42, 01:46 and after). A start that reuses the folder of the run before has them again (the player's session of 01:40, same build). All runs of peppa's own translator that night reused its folder, so they say nothing of that translator alone: not run. Offline the two translators differ on 128 of 25,700 containers; peppa's gives four `cascadeshadows_rendering:CS_ShadowRenderTiled*PPPC` the approximate form where Belobug's `ir.rs` (far-jump early-outs, scalar copies through phis) finds an exact one, and with that file alone in peppa's translator the four come out as Belobug's, yet a run of it with the reused folder had the tiles (patch in `handoff`). Why a reused pipeline library spoils the shadows is **not known**: the library names a pipeline by its translated code and state, so a loaded one should be the one made. |
| Head missing | **Root cause identified**, workaround in the launcher | With the pipeline cache started empty the ped skinning programs' pipelines were ready 22 to 28 s after their first use in the runs without a head (face-port, face-head-port) and at once in a run with one (mem-reference); their work is dropped till then and not done again. With `VICTORY_PIPELINE_WAIT_MS=20000` (a draw waits that long for its pipeline; the default is half a second) the head was there (pipeline-wait-20s and the player). One run each way. |
| Mouths | **Gameplay validated** by the player (run pipeline-wait-20s) | c305897: the 65 `compute_graph_ops` programs and the four `bvh_skinning:CSComputeSkinningPedBlendShapes*` translate again as peppa's translator emits them (offline, byte for byte). |
| Render size | **Rejected** on Series S, Series X unusable | Series S stops itself seconds in with `VICTORY_FFX_SCALE=1.0` and with `VICTORY_OUTPUT=2560x1440` (0x80000003). Series X at `VICTORY_OUTPUT=1920x1080` runs (11 to 15 fps, 26.8 GB) but lays its interface out for 4K: oversized (the player's screenshot). |
| Memory | **Under investigation** | 26 GB private, under 1 GB free, 60 GB committed in play. `VICTORY_LEVELS_ON_DEMAND` unset gave 22.5 GB against 26.7 in runs of four minutes and no difference in the player's session of 02:14 (26.4 GB): the short runs had not loaded as much. Left unset in the launchers; no saving claimed. |
| Frame time | measured, nothing changed | In the world 62 ms a frame at the median of the player's session of 01:46: 42 ms preparing (copies 19 ms for 120 MB), 14 ms copying back; the layer's clock has the card with nothing queued 29 ms of it, the driver's tool says 99 % busy: the two do not agree. |
| Water's colour | **Fix implemented** behind a switch, defect left | `VICTORY_WAVE_WIDE_ONLY=5dc3b25986622949,6f225b641c5b0708` on the baseline: the water is turquoise with its depth (runs water-wide-only, water-loops-1024, water-lds-init), with dark rectangles on it. Without the switch the card refuses the two pipelines (64 lanes) and the water has no volume. |
| Water's dark rectangles | **Under investigation** | The buffer is 80x45, worked in groups of 8x8 threads taken from a list; a dark patch is a group or the half of one that is one host wave (192 px wide at 1920, 96 or 192 high). **Rejected** by runs: the loop limit (with 1,024 rounds instead of 4,096 the patches are as before); the group's minimum and maximum being set only when its first thread is on water (`v_cmpx` at 0x224, `ds_write2_b32` at 0x230; forced for that thread, the patches are as before, also in groups whose first tile is water). Read in the translated code of the Tiled program: the set, the two atomics and the read of that minimum and maximum each stand between group barriers, in the console's order. The same patches with peppa's translator (runs water-pair-before, -after of 2026-11-26). Other forks: fxceless/victory-fork's README of 2026-11-27 names the same two programs, says the form "gives the water its colour but leaves dark patches" and has them under investigation; none has a fix. Next: a test that runs the translated program against a reference on a group with lanes off in one half. Both diagnostics are patches in `handoff`. |
| Black ground | **Seen**, not looked into | In some starts only; not in the baseline's runs of that night except the player's "a little black". |

Added the same night, after reading the other forks' notes (fxceless/victory-fork has
`VICTORY_SHADER_OPT=127` blackening its water): run water-opt-31, the baseline with
`VICTORY_WAVE_WIDE_ONLY` for the two water programs and `VICTORY_SHADER_OPT=31` (every clean-up
pass but `FIRST`, the one that lets a first-lane read of a two-half program skip asking which
half has a lane). The dark rectangles are gone from the open water in its two pictures of the
water (`at-140.jpg`, `at-155.jpg`); a few faint lighter patches are left at the picture's left
edge and flat strips under the islands. One run, another camera than the runs before it: an
improvement seen, not a proof. Both settings are in the launcher of `2026-11-27b_faces` now.
Next for it: the same view with and without, and `FIRST`'s test of "every lane is in EXEC" read
against the water programs' first-lane reads.

Frame rate, same night. Belobug's own build with its five renderer patches on
(`VICTORY_PORT_CONSTANTS`, `_DESCRIPTORS`, `_CBV`, `_GUARD`, `_JOURNAL`; run belobug-ports-on):
1.8 fps, 1,147 ms user and 264 ms kernel of processor time a frame on all threads: **rejected**
as a way to a faster frame on this PC. A smaller output on Series S (`VICTORY_OUTPUT=1280x720`,
run res-output-720, the saved build): the title divides by zero 50 s in (0xC0000094): **rejected**;
with the two larger sizes refused before, Series S renders at 1280x720 and nothing else. What a
frame is made of in the player's session of 01:46 (4,800 draws, 46.7 ms): the thread that
prepares submissions works 43.7 ms of it (copies of title memory 14.8 ms for 96 MB, the
descriptor records 10.4 ms for 257,000 slots looked at, buffer views 6.0 ms), and the card is
busy about 39 ms by the layer's clock. Both are over the 33 ms of 30 fps, so both have to come
down; no switch that does either is known. Next: a timeline of one frame with the diagnostics
build (`timeline.rs`, `docs/replay.md`) to rank what that thread does.

The timeline (run timeline, diagnostics build, `VICTORY_TIMELINE=180+230,3`; 19.2 fps at the
median, files in `D:\Games\victory-logs\timeline`). At 180 s, 48.6 ms a frame: the
`victory-submit` thread ran 42.7 ms and waited 9.2; the title's Present stood 24.3 ms behind
it; the card is 4 to 13 ms of the chain that decides the frame. That thread per frame, by the
layer's own line: 15.9 ms in the lists' steps (refreshes 12.0 in 35 flushes of 7,402, 6,396 of
them known to copy nothing), 5.9 copies in the card's memory, 3.8 waiting for the heaps'
records, 3.3 asking the write watch, 3.0 planning steps done on the card. The card is not the
limit; this one thread is, and it has to come from 43 ms to under 30 for 30 fps.

`VICTORY_INPLACE=1` on the saved build (run inplace-1, mouse on, `VICTORY_INPLACE_MB=1024`):
71 windows, 336 MB in place, 486 asks turned down (view memory). Preparing fell from about 39
to 25 to 27 ms at 5,000 draws; the picture was right (head, shadows). But 0.7 submissions a
frame were refused by the steps on the card and stood 40 to 45 ms for the flights: 77 to 82 ms
a frame, 12 to 13 fps. **Rejected as it is.** With `holder` allowed to read title memory in
place (run inplace-card-reads, diagnostics build; `handoff/inplace-card-reads-attempt.patch`,
not committed): 1.0 refused a frame, 82 ms, 7.8 fps, and the reason named: "a copy at its
place in a list writes what it reads, or reads or writes what it writes", for a fill of 0xf0
bytes of the constants ring at 0x992738280 under shader writes declared over 0xbd0 bytes. The
saved build's own run has the same refusal in 0.06 of its frames (1 to 5 ms a frame). Why in
place makes it every frame is **not known**. The two runs had the mouse on and other views, so
their frame rates compare only roughly; the waits per frame are the finding. Not run:
`VICTORY_PLACED_ORDER=1`, the switch written for this refusal (tests only behind it). Report
for review: `handoff/chatgpt-fps-report.md`.

The last run of it, controlled (the saved build both times, the mouse ignored, the same save,
seconds 95 to 150 of each; both windows were closed at about 150 s). Run ctl-saved: 18.8 fps,
53.2 ms a frame, preparing 37.7, the submit thread 48.3, waiting for the card 0.4, no
submission refused, 6,676 draws; 21.3 GB private, 0.2 GB free at the least, 55 GB committed.
Run inplace-placed-order (`VICTORY_INPLACE=1`, `VICTORY_PLACED_ORDER=1`; 72 windows, 348 MB in
place): 11.7 fps, 94.1 ms, preparing 34.9, the submit thread 82, waiting for the card 35.6,
0.3 to 0.6 submissions refused a frame, 6,991 draws; memory the same. The switch does not end
the refusal, and in place saves 3 ms of preparing here. **Rejected; title memory in place is
parked.** Nothing of it is in the code.

Refreshes of host copies, the same day (the timeline's seven frames at 180 s, read with
scripts; nothing of this is in the code). The refreshes that copy nothing are not where the
time is: of 60 ms a frame of refreshing on all threads, 32 are waits, 23 of them for the
guards' one lock (`watch::guards` under `watch::writes` under `Shadow::update_free`); the
longest refresh of each flush is half of the flushes' time on the submit thread, and half of a
long one is that wait. All threads wait 60 ms a frame for that lock in 353 waits: the title's
write faults 35 ms, the refreshes' threads 20. **Rejected:** looking again for 100
microseconds before sleeping for it (`VICTORY_GUARD_SPIN`, run ab-guard-spin, `VICTORY_AB` at
15 s, the mouse on): 50.0 ms a frame on against 49.3 off, refreshes 13.7 against 13.0, waits
9.9 against 8.8. The waits are behind work done under the lock, not behind sleeping; reverted.
Belobug's tree has that lock rewritten for readers (`VICTORY_PORT_GUARD`, some 2,000 changed
lines of `watch.rs` with its other ports). Its own build with that switch alone in `VICTORY_AB`
(run ab-belobug-port-guard) ran at 2 to 4 frames a second whatever the switch, with four
phases that count: **nothing learned** of the switch, and why that build is that slow with
its ports off was not looked into. Open: port that rewrite behind its switch and measure it
here, or leave the refreshes.

The guards' lock itself, measured (run lock-holds: the diagnostics build with each taking's
line, holding and wait noted; the patch is `handoff/guards-lock-profile-and-keep-attempt.patch`,
not committed). Per frame of 66 ms: 2,361 takings, 11.2 ms held in all, 70.9 ms waited. By
where: the write-fault handler 797 takings, 5 microseconds held each (4.1 ms), 33.4 ms waited;
`guard`'s main pass 264 takings, 17 microseconds each (4.4 ms, the changes of protection in
it), 3.5 waited, and its taking again after each run of blocks 144, 1.6 ms held; `guard`'s
look whether all is clean 264 takings, a microsecond each, 14.0 ms waited; `publish` 263
takings, 0.2 microseconds each, 10.4 ms waited. Rare holdings of 22 and 36 ms in `guard`.
The lock is held a sixth of the time and waited for six times as long as it is held: the
waits are the many short takings queued behind each other, the title's faults most of all.
**Rejected:** keeping the lock from `guard`'s look into its main pass where no hole is to be
asked about (`VICTORY_GUARD_KEEP`, run ab-guard-keep, closed at 129 s): in the same view of
5,830 to 5,900 draws 61.5 ms a frame at the mean and 51.1 at the median with it, 49.8 and 49.2
(48.3, 47.5) in the phases without on either side. One phase with it only, and worse: reverted.
The player saw a full white screen in that run and closed it; no picture was taken and the log
has nothing the other runs do not have, so whether the change caused it is **not known**.
What is left needs each block to have its own claim, so that faults and refreshes of other
blocks do not wait for each other, which is Belobug's rewrite; its notes give the submitting
thread 2.5 to 4.5 ms of these waits. **Parked**: no small change to this lock gains anything.

Descriptors (step 4, same day). The heaps' records are looked at by a thread of their own
(`victory-heap-sync`, `VICTORY_HEAP_SYNC_ASIDE`), beside the submitting one: 12 to 17 ms a frame
there (asking the watch 2.4 to 3.7, reading and comparing 2.3 to 2.7, making 5.0), with helper
threads. Why so many slots: the title's frame allocator puts draws' tables, constants and list
nodes in that heap's memory, so 230 to 350 of its 64 KiB pages change a frame, 2,048 records
each: 275,000 to 412,000 looked at, of them 10,400 new ones made (a third of those with no
view), 12,000 to 36,000 left to the draws' own tables and 7,000 to 16,000 waiting for a draw.
Only changed records are made already. What the submitting thread waits for it: 1.8 to 3.1 ms
a frame (runs lock-holds, ab-guard-spin; the timeline 2.8, mostly two waits of 6 and 7.6 ms in
seven frames): the most any change here can take off a frame. **Rejected:** early rounds every
2 ms instead of 4 (`VICTORY_HEAP_SYNC_EARLY`, run ab-heap-early-2, `VICTORY_AB` at 15 s, mouse
on): median frame 51.7 against 51.8 ms, the submitting thread's wait 2.3 against 2.8, the pass
10.1 against 13.0 ms; the means differ by one heavy phase. Belobug's answer is renderer port
#2: patching the title's six stores into the heap so they mark their slots, in place of the
watch's pages (`port_descriptors.rs`, with loader patches of the title's code): no small
change. **Parked.**

The submitting thread as a whole (read, nothing changed; `handoff/submit-architecture-findings.md`).
In the timeline it is in spans 98 % of the frame, its six helpers 20 % each, the lists'
threads 56 %, the relay 39 %. Its stages in order, per frame: planning the steps done on the
card 3.0 to 8.2 ms, asking the write watch 3.3 to 4.6, the title's bytes under flights' writes
1.8 to 2.7, refreshes 12 to 13, the lists' other steps 4 to 6, copies in the card's memory 5.9
to 10.7, waiting for the heaps' records 1.8 to 3.8, sending 1.1 to 1.5. Not needed one after
the other: the planning and the asking (neither reads what the other writes), and a
submission's end (the list for the card's copies once their bytes are taken, the heaps'
records, the sending) against the next one's beginning. Proposed, not made: the planning beside
the asking on a kept thread (3 to 4.5 ms a frame, a hundred lines behind a switch); the end on
a thread of its own (5 to 8 ms more, the flights' bookkeeping changed: not without approval).

Paging (run paging-2, the saved build, counters every 2 s; closed at 121 s): in the 20 s after
the world came, 362 MB read from disk (3,200 pages a second at the median), none written, 660
MB available, 4 % of the page file in use. Later not measured.

Belobug's build, measured again; the earlier verdicts on it are **withdrawn**. The runs
belobug-ports-on (1.8 fps, the five ports "rejected") and ab-belobug-port-guard had its shader
cache cold: 1,170 shaders translated in thirty seconds of the first, 20 s a frame waited for
pipelines in the second; they say nothing of the ports. With the cache warm and the ports off
(run belobug-warm-off, 30 shaders translated after 150 s, the same view each frame for want of
a mouse): 4.8 fps, 208.8 ms a frame at 5,700 draws, the submitting thread 42.4 ms and preparing
34.5 as ours, but the lists' calls 1,567 ms a frame on all threads where ours are 173 to 230:
that build is held back by the lists' translation here, why is **not known**. The ports on
(run belobug-warm-on) was closed by the player at 105 s; over seconds 70 to 106 of both, with
pipelines still being made: preparing 53.8 ms against 75.3, refreshes 12.4 against 19.5, copies
in the card's memory 11.4 against 15.3, waits for the guards 0.2 against 12.8, the heaps'
records waited for 0 against 11.3 ms (9,829 draws against 9,072). A sign that the ports take a
quarter off the preparing; no steady-state figure. The trees: Belobug's has 18 files and 47
switches ours has not; ours has `hooks.rs` and seven switches its has not (`VICTORY_MOUSE`,
`VICTORY_WINDOW`, `VICTORY_NO_WATCHDOG`, `VICTORY_RT_RESOLVE`, `VICTORY_ACTIVATE_RAYS` and the
two of the wave-wide form); 79 files differ, 50 of them in `victory-gpu`. No common ancestor is
at hand.

## The renderer ports on branch `exp/renderer-ports` (night of 2026-11-27 to 28)

Where they come from. Both repositories were fetched with their history (remotes `belobug`,
`peppa-up`). Our download is peppa's commit 135add8. The five ports are commits of
Belobug's line (ports 1, 2, 5, 6, 7, 2026-11-25 and 26); peppa's main took 1, 2 and 6 again
(188410d to a0c0a32) on top of its heap-records work. Picked onto our hybrid, each with `-x`:
port 1 (three commits, clean); peppa's five heap-records commits that port 2 is written on
(773488b to f83e6dd, clean; `VICTORY_SYNC_IN_PLACE` is on by default with them); port 2 (two
commits, the loader's module list by hand) and Belobug's later fix of it (4ad8527); port 6 (six
commits, clean); port 5 (3920dc2, three small conflicts; its translator side was in our
`victory-shader` already). **Port 7 is not in**: it turns the write journal into parts
whatever the switch says, conflicts in six places with our `watch.rs`, and its author's own
figure for it is 0.7 ms (45.6 to 44.9 ms); peppa did not take it either. The branch builds;
`belobug-translator` and the saved build are as they were.

How it was measured. Diagnostics builds of both branches kept as
`D:\Games\victory-baselines\exp-ports\base-diag.exe` and `exp-diag.exe`; no input, the save's
house interior; each run's reports of the one view of 5,700 to 5,860 draws picked by
`D:\Games\bench-view.ps1` (the idle camera comes 115 s after the world, and a key every 20 s
moves the view another way each run: runs k-*). Medians, ms a frame:

| Configuration (runs) | Frame | fps | Preparing | Refreshes | Guards' waits | Heap pass | Lists' calls |
|---|---|---|---|---|---|---|---|
| `belobug-translator` (p-base) | 50.3 | 19.9 | 37.6 | 12.7 | 5.8 | 12.1 | 189 |
| The branch, every port off (q-exp-off, k-exp-off) | 48.5, 48.0 | 20.8 | 35.7, 35.9 | 12.3, 12.7 | 6.2, 7.3 | 10.7, 11.2 | 179, 177 |
| Port 6 `VICTORY_PORT_GUARD` (q-guard, k-guard) | 47.2, 48.7 | 21.2, 20.5 | 34.8, 34.8 | 10.7, 10.8 | 0.8, 1.5 | 11.3, 11.1 | 176, 177 |
| Port 2 `VICTORY_PORT_DESCRIPTORS` (q-desc, k-desc) | 48.4, 47.5 | 20.7, 21.1 | 36.6, 35.3 | 13.6, 12.8 | 8.2, 6.4 | 8.0, 8.4 | 181, 174 |
| Ports 6 and 2 (v-guard-desc) | 48.2 | 21.0 | 33.5 | 10.9 | 1.2 | 9.0 | 175 |
| Port 6 with `VICTORY_FILL_TITLE=2`, `VICTORY_PLACED_ORDER=1` (v-recipe-a) | 48.4 | 20.7 | 35.4 | 11.3 | 2.3 | 12.0 | 178 |
| Port 1 `VICTORY_PORT_CONSTANTS` (v-const, another view of 7,700 draws) | 157 | 6.3 | 29 | | | | |
| Ports 1 and 5 (v-const-cbv-warm) | 139.8 | 7.2 | 29.2 | 11.1 | 9.1 | 12.5 | 177 |

- Every port off against the baseline: **the same** within a run's spread (and 1.5 ms less
  preparing, the heap-records commits'); the lists' calls as before.
- Port 6: **Gameplay validated in runs, a small gain**: the waits for the guards go (6 to 7 ms
  of all threads to about 1), refreshes 1.8 ms less, preparing 1 to 3 ms less; the frame 0 to
  2 ms. The picture right in its captures.
- Port 2: the heap pass 3 to 4 ms less on its own thread, the frame not: **no gain**, left off.
- Port 1: **Rejected**: preparing falls and the frame is three times as long (the card reads
  the constants out of title memory); peppa's README has 126 ms for it on the same card.
- Port 5: **Rejected here**: none of the title's constant buffers is taken in place (9,700 a
  frame "not on 16 bytes"), so it adds nothing to port 1's cost.
- Memory the same in all (18 to 20 GB private, 54 to 55 GB committed, 8 to 9.5 GB on the card).

What peppa's main has by now (129 commits since our download, README of 2026-11-27): on an
RTX 5080 in a house interior 42.5 ms a frame (23.5 fps), with `VICTORY_BURY_ASIDE=1` (-23 ms
at the mean there), `VICTORY_FILL_TITLE=2`, `VICTORY_PORT_GUARD=1`, `VICTORY_LAND_ASIDE=1`,
`VICTORY_PLACED_ORDER=1`, `VICTORY_SKIP_WC_BACK=1`, `VICTORY_MERGE_SUBMISSIONS=1`, mimalloc;
it has the tiled cascade shadows translated exactly on 32-lane cards and the faces moving in
its own translator, and no mouse and no `VICTORY_WINDOW` (ours).

Peppa's main run on this PC, as a figure only (worktree `D:\Games\peppa-upstream`, branch
`exp/upstream-plus-ours`: its main 3a437ac with our mouse and the two `VICTORY_WINDOW` commits
picked on, all three clean; its own shader cache `cache-pareto`). The same house view of 5,700
to 5,900 draws, medians:

| What (run) | Frame | fps | Submit thread | Preparing | Refreshes | Copy-back | Picture in the captures |
|---|---|---|---|---|---|---|---|
| Our baseline (p-base) | 50.3 | 19.9 | 47.3 | 37.6 | 12.7 | 16.1 | right |
| Its launcher's settings, cache cold (u-warm) | 36.4 | 27.4 | 27.8 | 20.0 | 5.0 | 6.1 | head missing, dark |
| The same, cache warm (u-recipe) | 33 to 45 | 30.0 | 28.3 | 23.2 | 6.9 | 6.1 | head there; a blotched patch at the window; the picture in a part of the window |
| With `VICTORY_WINDOW=borderless` (u-ours) | 41.7 | 24.6 | 27.3 | 23.1 | 6.3 | 6.2 | head and walls black, floor magenta |
| And `VICTORY_PIPELINE_WAIT_MS=20000` (u-ours-wait) | 35.5 | 28.3 | 27.4 | 20.0 | 5.0 | 5.9 | head and face right; room too dark, textures blotched |
| Our launcher's settings with its six processor-side switches (u-ours-clean) | 42.1 | 23.9 | 39.2 | 29.4 | 11.8 | 14.6 | **right** |
| That with `VICTORY_RENDER_SCALE=0.6666667`, `VICTORY_OWN_UPSCALER=1` (u-ours-e2) | 37.6 | 26.7 | 30.1 | 24.0 | 5.6 | 9.6 | right, softer; haze and speckles in one capture |
| That with `VICTORY_SKIP_WC_BACK`, `_KEEP`, `VICTORY_CARD_BUFFERS_MB=2048`, `VICTORY_FETCH_CHECK` instead (u-ours-e1) | 48.3 (two reports) | | 36.9 | 33.4 | 12.7 | 12.7 | not looked at |

The six switches: `VICTORY_BURY_ASIDE`, `VICTORY_LAND_ASIDE`, `VICTORY_PORT_GUARD`,
`VICTORY_PLACED_ORDER`, `VICTORY_FILL_TITLE=2`, `VICTORY_MERGE_SUBMISSIONS`. Memory with its
launcher's settings 27 to 28 GB private, nothing free, 14.7 to 15.0 GB on the card; with ours
24 to 26 GB and 11.6 to 12.2 GB. A release build of that branch and a launcher are kept as
`D:\Games\victory-baselines\2026-11-28_upstream-candidate` (run cand-release: five captures
indoors right; 35 to 36 ms at 3,500 draws, 45 to 46 at 7,900, where the baseline has 43.5 and
52.9). **Not checked**: shadows outdoors with its translator, water, mouths, a long session.
The idle camera stayed in the room in every run of that night.

| Item | Status | What is known |
|---|---|---|
| Full white picture | **Fix validated** 2026-11-27: the layer drew into the wrong window (see the end of this file). Before that: **Seen**, signature found, cause **not known** | Two of the last eight starts (runs ab-guard-keep, a diagnostics build, and paging-2, the saved build unchanged; captures in `D:\Games\victory-logs\capture\white-screen`). In a good start the draws dropped without a host pipeline are 1,300 to 2,200 a frame for 5 to 10 s when the world comes and about 300 after; in a white one they stay at 1,300 to 1,600 to the end, with none being made. The refused and untranslated pipelines are the usual seven. **Corrected the same morning:** that count is no sign of it: nearly all of it is the ray-tracing builder's stages and hit shading, left out on purpose, in good starts as much. Three white starts of thirteen by then (wall-1 the third), white from the world's first seconds (255 everywhere, the interface too); a good start is right nine seconds in (wait-not-shared). **Rejected** as the cause: draws dropped with their pipeline being made. Every start drops them when the world comes (95,000 and 142,000 draws in runs dump-1 and dump-2, 20 to 120 ms a frame waited of the 20 s: shared, the first thread to wait takes the whole budget and the others drop at once; not shared, 23 s were waited in all and the budget was gone); with one time by the clock for all threads (`VICTORY_PIPELINE_WAIT_WALL=1`, `handoff/pipeline-wait-wall-deadline.patch`, not committed) 28 were dropped, the world came 16 to 26 s later, and the picture was white all the same. The title's and the runtime's lines are the same kinds in white and good starts. Six starts with the targets dumped (`VICTORY_DUMP_TARGETS`) were good or closed before the world: no white one caught. Next: a white start with a frame's targets dumped. |

## The base from 2026-11-27: peppa's current code (branch `exp/upstream-plus-ours`)

Everything above this section describes the hybrid on `belobug-translator` unless it says
otherwise. From here on the work goes on peppa's main of 2026-11-27 (3a437ac) with our own
commits on top. The hybrid's validated build (`D:\Games\victory-baselines\2026-11-27b_faces`)
and its branch stay as they are, as the fall-back.

The player's two starts of the kept release build
(`D:\Games\victory-baselines\2026-11-28_upstream-candidate`, pipelines folder aside, no
scripted keys; logs `2026-11-27_11-01-03_candidate-play` and `2026-11-27_11-04-54_candidate-play`):

| Item | Status | What is known |
|---|---|---|
| Shadows outdoors with peppa's own translator | **Right** (player, 2026-11-27) | "Yes, smooth" after 3.5 minutes outdoors. Belobug's translator (655b2dc) is not needed on this code. |
| The layer's own upscaler at 2/3 scale (`-Upscaler`) | **Rejected** (player, 2026-11-27) | "the quality looks realy bad". No gain outdoors either: 43 to 73 ms at 8,000 to 9,700 draws, where the start without it has 47 to 54 ms. The 37.6 ms of run u-ours-e2 held for the room alone. |
| Frame outdoors, no upscaler | Measured in play | World after 70 s. 36 to 39 ms at 4,000 to 5,700 draws, 47 to 54 ms at 8,000 to 9,500 (the hybrid: 52.9 ms at 7,900). Seven reports of 73 to 190 ms spread over the session with preparation at 28 to 36 ms through them; where that time goes is **not looked at**. No errors in either log. |
| Water, mouths in dialogue, a long session, the white picture | **Not checked** on this code | |

What of ours is on the branch: the mouse (bcb4294), `VICTORY_WINDOW` with borderless
(be8001d, 7c9c983), the diagnostics naming why a pipeline's work is dropped (4cdf100, after
the kept release build), this checklist.

What stays behind, and why:

- Belobug's translator (655b2dc), the faces on it (c305897), the wave-wide form for named
  programs (bfd474e, d80882c, fcb7b76): they belong to the swapped translator. Peppa's own
  draws the shadows, the head and the face right here.
- The output size and render scale switches from Belobug's tree (ca60f6f): this code presents
  1920x1080 by itself, as the hybrid does with `VICTORY_OUTPUT=1920x1080` (both logs:
  "presenting to a window width=1920 height=1080"), and has its own `VICTORY_RENDER_SCALE`
  and `VICTORY_OWN_UPSCALER`. The inner render size of the two builds was **not compared**.
- The ray activation without the structure builder (f394542): research, off by default.
- Of the hybrid launcher's settings the candidate's launcher does not set `VICTORY_OUTPUT`,
  `VICTORY_WAVE_WIDE_ONLY` (neither exists here), `VICTORY_SHADER_OPT=31` and
  `VICTORY_LEVELS_ON_DEMAND=1`.

Belobug's public repository had nothing newer than 2026-11-26 when fetched on 2026-11-27
(a-publier 4eb6cfd, main 4f62c2a, rx9070xt cd8dfc0). That a-publier is 110 commits past the
archive the player downloaded (main at 190a686), and it was never run here: the build
measured the night before (`D:\Games\belobug-build`) is an older copy, 244 files differ.

Belobug's a-publier 4eb6cfd as it is (worktree `D:\Games\belobug-latest`, release build; our
bench settings with its launcher's `VICTORY_TITLE_PRIORITIES=0` and ports 2, 6 and 7 on,
cache `cache-belobug`), two runs in the house on 2026-11-27:

| Run | What it did |
|---|---|
| belobug-new | 300 s. From 110 s frames of 3 to 20 s (median 0.3 fps) with 1,061 shaders translated in that time; 155 to 270 ms in its last seconds at 2,000 to 11,000 draws. Picture at 290 s there. |
| belobug-new-2 | 1,283 shaders translated again, one report (6.8 s a frame), then ended by itself at 103 s with 0xC0000005; the title's crash record has frame 757, 69 s of game time. Why the first run's translations did not serve the second is **not looked at**. |

**No steady figure**, and not handed to the player. Its README has 532 to 545 ms a frame on
an RTX 3090 with a warm cache. Its translator has 14 commits since the one in the hybrid: the
exact tiled cascade shadows (peppa's main has the same commit), workarounds for AMD's
compiler, port 5, and about seven proofs and fixes for 32-lane cards; none imported.

`VICTORY_SKIP_WC_BACK=1` with `VICTORY_SKIP_WC_KEEP=1048576` (peppa's README: -3.9 ms),
flipped every 10 s in one run of the diagnostics build with the six switches on (run u-wc-ab,
2026-11-27). The player played through it (outdoors, then the gun shop; 358 shaders
translated from 110 s on), so the views changed between phases:

- The submitting thread worked 30.6 ms in the reports inside "on" phases against 34.3 ms
  inside "off" ones (7 and 8 reports); preparing alike (29.6 and 29.7 ms).
- The frame is **not told apart**: each phase against its two neighbours, mean -6.6 ms,
  median +0.4 ms, 5 of 17 below zero.
- In the shop (2,400 to 2,750 draws) all six phases, on and off, have 33.3 to 34.0 ms: the
  title's own 30 fps.
- Two captures right (outdoors by day; the shop with the clerk's face and a subtitle).
- Memory in that run: 27.1 GB private, 0.3 GB free at the least, 12.9 GB on the card.

**Not adopted yet**: no frame figure in a fixed view, and the switch was among peppa's
settings with which the room came out too dark.

The player's first session on this code (log `2026-11-27_11-01-03`, `stats.csv`): 0.4 to 0.9 GB
of RAM free all through the world, the game 21 to 24 GB private with a working set of 19 to
20 GB; with the game closed other programs hold about 12 GB of the 32. In steady views the
submitting thread worked 35 to 41 ms a frame and the card had work queued 97 to 98 % of the
time; in the slow reports (73 to 150 ms) the thread worked 31 to 39 ms as ever, and in most of
them the card stood idle 40 to 95 ms a frame: the title was not submitting. Whether paging
does that is **not known**; `play-victory.ps1` now writes what was paged in per sample
(`paged_in_mb`).

`VICTORY_SKIP_WC_BACK=1` with `VICTORY_SKIP_WC_KEEP=1048576`: **rejected** (2026-11-27). The
player's session of the release build with it on (log `2026-11-27_11-42-53`, 322 s): "Something
was off", "shadows felt off"; in the first session of the same build without it the player
called them smooth. By views of the same weight against the
player's first session without it (reports from 110 s):

| Draws a frame | Without (n) | With (n) | The submitting thread | Copying back |
|---|---|---|---|---|
| 5,500 to 7,500 | 51.0 ms (6) | 50.3 ms (10) | 35.1 and 35.5 ms | 14.1 and 9.5 ms |
| 7,500 to 10,000 | 50.6 ms (11) | 50.3 ms (14) | 37.9 and 34.4 ms | 15.4 and 10.3 ms |

The switch takes 5 ms off the copying back and 3.5 ms off the thread in heavy views, and the
frame stays where it was. Under 3,500 draws the session has 33.3 ms (12 reports): the
title's 30 fps.

Paging in that session (`stats.csv`, `paged_in_mb` per 10 s sample, the whole PC): 1 to 2 MB
in the menus; 30 to 380 MB in every sample in the world, with 0.2 to 1.0 GB of RAM free. The
game grew from 20.0 to 27.1 GB private in four minutes with a working set of 22 GB. Committed
memory of the PC reached 62.7 GB in run u-wc-ab, where its limit is 63.5 GB. Whether the slow
frames are that paging is **not shown** by 10 s samples.

### Interior light and the title's ray tracing on this code (2026-11-27)

The player's picture of the house's main room (release build, `VICTORY_ACTIVATE_RAYS=1`, run
lit-activate): speckled bluish-white patches on the floor where the window's light falls, the
table top burnt out, blocky noise on the glass tank, the rest dark. The same speckle is in the
capture of that room without the switch (run cand-release, at-120), so the ray activation alone
does not take it away. On this code that program is left out unless `VICTORY_ACTIVATE_RAYS=1`
is set (`pipeline/make.rs` `left_out`); in the hybrid it runs by default (f394542). The
launcher does not set it; whether it changes the picture here is **not compared** (the player
moved on in the run).

The title's own ray tracing, `VICTORY_BVH_BUILDER=1`, approved by the player for a test
("Ray tracing test"), release build with the launcher's settings:

| Run | What happened |
|---|---|
| lit-builder | The title ended at 48 s of game time (frame 693, 0xC0000005 in its own image) while the save loaded and 1,413 shaders had been translated; the player saw its window white. |
| lit-builder-2 | Ran 317 s; 2,574 more shaders translated in it, frames of seconds until 180 s. From 181 s: 52 to 120 ms a frame at 5,200 to 10,500 draws (median about 70), the submitting thread 37 to 56 ms (preparing 34 to 46, 123 to 157 MB of copies), the card 47 to 96 % busy. 322 dispatches that build and 17 that read a frame, 816 MB of title memory by address in 14 arenas. Dropped for want of a pipeline: 1 a frame (1,300 to 2,000 without the builder). Memory 30.0 GB private, committed 62.9 GB of the PC's 63.5. |

The player: "ray tracing work". Captures outdoors right but for a few black squares on the
dock (at-140); **no capture of the room** with it. No steady figure yet: the run was still
translating.

The builder on in the diagnostics build (run rt-diag, 1,166 shaders translated from 110 s, the
player playing; whole run 82.5 ms at 8,140 draws). Four reports at 8,150 draws against four of
run u-wc-ab at 9,400 without it: the frame 67.6 against 55.6 ms; the submitting thread 44.0
against 38.8 ms, of it asking the write watch 8.0 against 3.8 and the refreshes 14.7 against
13.8; copying back 17.3 against 15.1; the lists' calls 238 against 220 ms on all threads. What
the card spends on building and tracing is **not split out**. The launcher has `-RayTracing`.

### Step 8: what decides the frame outdoors, and the memory (2026-11-27)

Runs out-base and out-base-2: the diagnostics build with the launcher's settings, the outdoor
save (`bench-data-seed`, the jetty and the lake), shaders and cache warm, no ray tracing,
`VICTORY_TIMELINE=120+155+185,60` with `VICTORY_TIMELINE_ALL=1`, `D:\Games\bench-sampler.ps1`
every second. Both were closed at about 190 s (the third timeline is missing).

The chain that decides each frame (the timeline's own "by cause", 59 frames each):

| On the chain, ms a frame | 120 s (35 to 63 ms, mean 44) | 155 s (30 to 199 ms) |
|---|---|---|
| The title's threads outside our calls | 7.5 | 7.5 |
| Refreshes of copies and textures (title memory into ours) | 7.7 | 5.5 |
| The submitting thread's stages, its list calls and sending | about 7.7 | about 5.5 |
| Hand-overs: a job for another thread, work spread, woken not yet running, waits | about 7.9 | about 6 |
| The card running submissions | 3.1 | 2.1 |
| `GetWriteWatch` | 1.2 | 0.9 |
| The title's `XMemMapPhysicalPages` and `CopyPageMappings` | under 0.1 | 13.8 |

Every frame over 70 ms (74, 113, 114, 153, 199 ms) has the title's page mappings on its chain
for 36 to 163 ms: 3,209 such calls in the 3 s window, 2,342 ms in them on all threads, 818 ms
of it waiting. `xmem.rs` names the mechanism (runs stream-1 and -2): each mapping waits for the
process's one address-space lock, which every protection change takes too. Our guards changed
protections for 7.9 ms a frame in this run (709 blocks made read-only, 545 faults opened, 216
`GetWriteWatch` calls a frame). Paging is **not** what makes the slow frames: 75 and 140 MB
paged in during the two worst reports, 430 to 504 MB during reports of 42 ms.

Memory (the diagnostics build's map every 30 s, runs u-wc-ab and rt-diag): the private bytes
are the title's heaps 3.1 GB, heap segments 0.5, windows of title memory 2.7, other private
allocations of 1 MB and more 8.0 (seven of 1 GB: 5.5 GB), and write-combined memory shared with
the card. That last grows from 2.2 to 13.0 GB in four minutes (64 MB blocks 81 to 128, 32 MB
blocks 92 to 121) with 2.5 GB of it in memory: the growth, and nearly all that goes to the page
file. Which pool makes those blocks is **not found yet**.

The overlay in the outdoor capture shows the processor at 91 °C.

The layer's work on the card, read through for a "GPU-driven" proposal (2026-11-27, nothing
changed): no translated list is kept from frame to frame; copies, fills, gathers and compares
on the card, indirect executions with a clamp pass and the relay are there and on. Switches in
the tree that aim at what the timeline measured and were **not tried** here:
`VICTORY_GUARD_HOT=<ms>`, `VICTORY_GUARD_BITS=1` (protection changes),
`VICTORY_REFRESH_STAMP=1`, `VICTORY_QUIET_WINDOWS=1`, `VICTORY_COLD_SKIP=1`,
`VICTORY_UP_QUEUE=1` (refreshes and what goes up), `VICTORY_FAST_CORES` (hand-overs). The
write-combined memory that grows is not the textures' staging (0.5 GB), the lists' scratch
(0.26 GB) or the textures (the card's); by its block sizes the submissions' send buffers
(`host/send.rs`, powers of two from 8 MB) are the candidate, **not confirmed**. Report:
`handoff/chatgpt-report-step8-gpu-driven.md`.

Switch tests and the two counters (2026-11-27, runs ab-guards-2, ab-refresh-2, ab-upload-2;
outdoor save, diagnostics build, two switches flipped every 15 s; report
`handoff/chatgpt-report-switch-tests.md`). Lists: 204 to 219 a frame, 37 to 49 % word for word
as one of the frame before, holding 0.3 to 0.7 % of the words: caching them is **not
justified**. Write-combined memory by owner: lists' scratch chunks 2.7 to 3.0 GB (13 to 30 GB
made and let go in five minutes), texture staging 0.5 to 0.8, send buffers 0.3 to 0.45, and
9.3 to 9.8 GB **not made by our upload calls**, growing with the host lists kept (686 to 1,650):
likely the driver's memory behind them, not confirmed. `VICTORY_GUARD_HOT=400` and
`VICTORY_GUARD_BITS` change no protection count and no frame time; `VICTORY_REFRESH_STAMP`,
`VICTORY_QUIET_WINDOWS` and `VICTORY_UP_QUEUE` are within noise; `VICTORY_COLD_SKIP` has a
better tail (p99 156 against 240 ms) on heavier views, **not proven**. The player saw magenta
shade in trees during the last run; `VICTORY_ACTIVATE_RAYS` is not set by the launcher.
White picture: three of seven starts from the outdoor save, each after a run that ended
normally; the three after a forced end were right.

Step 9B (2026-11-27, runs mem-pool-on-2, mem-pool-off, ab-coldskip, trees-activate-3; report
`handoff/chatgpt-report-step9b.md`). Host lists alive 1,646 with the pool (223 idle, 254 kept by
the translating threads, about 1,170 in flights), 1,721 made in all: no leak. With
`VICTORY_LIST_POOL=0` 1,430 alive, 539,004 made, 85 ms a frame against 46, write-combined
memory without our owner 7.3 GB against 9.7, private 22.9 GB against 27.8. Our scratch chunks
hold 249 MB by our own count while 2.5 to 2.7 GB stays committed where they were: memory let
go by us is kept under us (the runtime or the driver); 16.9 to 22 GB of upload buffers are made
and let go in five to six minutes. `VICTORY_COLD_SKIP` alone in 30 s phases: 6.2 against 6.6 ms
per 1,000 draws, neighbours disagree, **not proven**. `VICTORY_ACTIVATE_RAYS=1` in the
candidate's launcher: plants in shade green in seven captures. White picture: five of five
starts after a normal end, none after a forced one; bench runs now end forced (`-Kill`).

Scratch chunks kept (ae114b0, 5d7efc6, 2026-11-27): the spare was dropped whole every second
under pressure (always, here); now kept to the keep-freed limit unless commit is critically
low. 4,638 chunks made in five minutes against 17,408, paging 16 against 33 MB/s, peak commit
63.6 against 64.6 GB, median frame as it was, p95 84 against 98 ms in the in-run comparison;
the write-combined total under us unchanged (13.4 GB). White picture: 9 of 21 starts from the
outdoor save; 6 of 7 after a normal end, 1 of 8 after a forced one, 4 of 5 after a rebuild of
the executable; no file written at a normal end but the pipeline library, which every start
moves aside. Report and the design for deferring guard re-arming:
`handoff/chatgpt-report-step10.md`.

White picture, three isolation starts (2026-11-27, runs w0 to w3, release build): white after a
normal end and a wait of 120 s; white after a normal end from a copy of the executable in
another folder; right after a forced end. Over the day's starts of the outdoor save: 9 of 11
white after a normal end, 2 of 13 after a forced one. Not the cleanup's time, not the
executable's path, not the start's speed; white from the menus on. Cause **not known**.

`VICTORY_GUARD_DEFER` (a written block rests 33 ms while a mapping of title memory is under
way): **rejected**, not in the tree (`handoff/guard-defer-attempt.patch`). Run
ab-guard-defer-play, the player moving, 13 phases on and 14 off: the title's mapping calls 217
against 341 us each (589,852 and 511,178 calls, 128 and 174 s in them), but the frame 55.6 ms at
6,563 draws against 53.6 at 7,132, p95 109 against 105, 169 against 128 MB refreshed a frame,
protections and faults as they were. Run ab-guard-defer, nothing streaming: 39 against 44 us a
call, frames alike. While the player moves the title spends about a thread's whole time in
mapping calls; two thirds of their cost stays with the guards out of the way. Report:
`handoff/chatgpt-report-step11.md`.

Peppa pull request 24 adopted (2026-11-27, found by the PR reviewer; commits 954a6ab, 4e5dce5,
ab940db, 2555a47, 291eca3, 9b2dfe8, 255acff, 8b0869c cherry-picked from b226ec1..13ed564): the
first-slice compare fix (always on), the light stand-in's `VICTORY_AMBIENT_SETTLE`, `_MAGENTA`,
`_CHROMA`, `_FLOOR`, `_REFLECT` (off by default), `VICTORY_RT_RESOLVE=0` with the builder, a
sparse-read crash fix. Its author's setting (`VICTORY_AMBIENT=1.25`, `_REFLECT=2`,
`_MAGENTA=1`, `_FLOOR=0.05`, `_CHROMA=1`) in the house, release build, runs light-pr24-1 to -5:
the living room's floor wood-coloured with no white speckle, the room lamp-lit (load 2, at-140);
the next room's floor still with bluish-white patches at its far end (load 2, at-100). Load 2
had the player's head see-through (hair and eyes only) in both captures of him; load 4 drew
heads and faces right; the same build without the setting (light-pr24-off) drew his head from
behind. Loads 1, 3 and 5 white. Whether the setting does anything to the head is **not known**:
left to the player's eyes. Build and launcher: `D:\Games\victory-baselines\2026-11-27c_light`
(`-NoLight` leaves the setting out).

The player on peppa PR 24's light setting (2026-11-27, build `2026-11-27c_light`, a played
session): "Floors and interiors look good", "dark rooms are better", "the players head look
good". **Kept** in that launcher. The player also saw "some geometry problem happening with the
shaders": what and where **not yet told**.

Same-page skip (Belobug pull request 443's idea, adapted to `map_alias` and
`XMemMapPhysicalPages`, `VICTORY_MAP_SAME`): **rejected**, not in the tree
(`handoff/map-same-attempt.patch`). Played run ab-map-same-play: 2 of 65,536 mapping changes
asked would have shown what was shown already. The title's mapping while the player moves, by
system call (run mem-free-play-2): 2,252 unmappings a second at 92 us, 2,818 mappings at 46 us,
192 ms a second waiting for our own `physical()` lock, 1.17 pages a call. The player's brief
"geometry problem" (two pictures): the title's untextured low-detail stand-ins and texture
regions not yet there, while 1,000 to 5,800 textures picked by index wait and up to 30,000 are
passed over unmapped: streaming late, not the light setting.

Belobug pull request 536 (b291d05, a list waits for an upload ahead still being taken) and
peppa commit 7ec8ddf (bedd271, the resource's minimum LOD kept when unbacked mips are hidden)
adopted 2026-11-27 on the reviewer's finding, with the player's approval. Played run
streamfix-play against mem-free-play-2 (same settings, the player moving outdoors), medians by
draws: 1,500 to 5,000: 34.6 ms (24 reports) against 56.0 (13); 5,000 to 7,500: 42.8 (10)
against 55.2 (25); over 7,500: 63.2 (16) against 71.6 (11); reports over 100 ms 3 against 6,
but one stall of 2.2 s. Textures waiting at a time: median 2,714 against 3,030. The player:
interiors look good; "performance issues"; the flat-coloured people still there. Kept: no
regression seen, frame not worse (one run each, scenes differ).

`VICTORY_MAP_THREADS` 8 against our launcher's 1, flipped every 10 s while the player moved
(run ab-map-threads-play-3, 11 phases against 12): pages mapped 1,025 against 763 a second,
time in mapping 917 against 1,437 ms a second, our lock waited 284 against 427 ms a second,
textures waiting for their memory 4,491 against 5,227; but the frame 9.47 against 8.18 ms per
1,000 draws (66.3 ms at 7,001 against 66.1 at 8,083), p99 402 against 294. More mapping costs
the frame here: **1 stays**. The reviewer: nothing upstream measured to shorten texture arrival
on NVIDIA; the queue's slots wait for their memory (the title's mapping), not for the pass.

Performance phase (2026-11-27, ray tracing off, house view of bench-data-seed-2, bench-perf.ps1):
baseline run perf-base-2 (ChatGPT closed, sampler every 5 s): 37.7 ms median (26.5 fps), 1 %
low 13.3 fps, p99 67 ms at 5,777 draws; CPU 4.38 GHz effective (all cores), 12 cores used by the
game, card 100 % busy, 24.8 GB private, 11.4 GB video memory. (perf-base, an earlier run with
ChatGPT open and the sampler every second: 47.9 ms, view moved: not comparable.) Thread
placement in the timeline of run out-base-2: the title's threads ran only on logical processors
0 to 13 (P-cores), eight of its busiest only on 0 to 7 (four P-cores and their SMT siblings),
never on the E-cores; our submit, relay and wide threads sat on P-cores 0 to 15 with them; our
list threads used the E-cores for 42 to 48 % of their spans. **The player's head** was missing
its skin (hair, eyes, teeth only) in all three captures of perf-base-2 (as in light-pr24-2), not
in perf-base, light-pr24-4 or the player's session: per load, cause **not known**; seen only on
builds with peppa PR 24.

Performance phase, existing switches (2026-11-27, bench-perf runs, diagnostics build):
`VICTORY_FAST_CORES=0` 40.3 ms at 5,352 draws against the default's 37.7 at 5,777 (1 % low 11.5
against 13.3 fps): **rejected**, 2 stays. `VICTORY_WIDE_PRIORITY` and `VICTORY_COLD_SKIP` flipped
every 15 s in one run (perf-ab-prio-cold, the player moving outdoors, 15 phases): priority on
44.6 ms at 6,632 draws against 44.6 at 6,581; cold skip on 44.9 at 6,167 against 44.3 at 7,104:
**no gain**, both stay off. Reviewer's check (2026-11-27): nothing upstream with a measured gain
on a hybrid Intel CPU; peppa lists thin LTO as "tried without a gain" on its RTX 5080.

The reflection cap and the face (runs perf-base-2, perf-fast0, perf-nolight, perf-noreflect,
perf-reflect-wide): with peppa PR 24's five settings the player's face skin is missing in the
idle camera's close-ups (3 of 3 loads; hair, eyes, teeth there); with `VICTORY_AMBIENT_REFLECT`
unset, or at 100000 (the pass runs and clamps nothing), the face is whole and the floor's white
is back. So the clamp's result takes the skin away, not the pass's place in the list. Build
`2026-11-27d_light-face` (saved at the player's word) leaves `VICTORY_AMBIENT_MAGENTA` out;
whether that is enough is **not confirmed** by a capture of the face. The overlay showed the
processor at 100 C in run perf-noreflect.

Series X profile at the player's wish (run perf-seriesx, 2026-11-27, same view and settings as
perf-base-2): the title renders and presents 3840x2160; 67.7 ms median (14.8 fps) at 7,129 draws
against Series S's 37.7 ms at 5,777, 1 % low 0.8 fps, p99 935 ms; private memory 30.8 GB, video
memory 14.7 GB, the PC's commit up to 68.1 GB (the page file grew past the 63.5 GB limit seen
before). The card stood idle 50 to 80 ms a frame (38 to 48 % busy) while its own share grew to
6 to 8 ms a frame: the time goes to stalls and memory, not to the card. The player: "looks
better".

Peppacodes' unmerged "windows in place" (peppa branch nvidia/windows-inplace: ffebe94, 7addafb,
b44ed00, 7321b3c), tried 2026-11-27 on the player's word on branch `exp/windows-inplace`
(one conflict in `shadow.rs`, both sides kept). Its guard opens nothing under 2.3 GB free RAM;
Series X here has about 0.3 GB, so the run set `VICTORY_WINDOWS_INPLACE_FREE_MB=0` and
`_CLOSE_MB=0` (outside what its author tried). Run perf-seriesx-inplace against perf-seriesx:
3 windows of 12 MB opened in all; 61.1 ms at 8,225 draws against 67.7 at 9,277 (7.4 against
7.3 ms per 1,000 draws), private 31.5 against 30.8 GB, commit left 1.5 to 2.2 GB; the player
moved in that run. **No gain shown**; it barely engages on this PC. Not on the working branch.

Thin LTO with one codegen unit (Belobug pull request 96), a `diag-lto` profile against the plain
diagnostics build of the same code (2026-11-27, Series S, house view): plain run perf-plain-s
34.9 to 42.1 ms over 8 phases (38.6 at 5,659 draws, 42.1 at 6,647); the LTO run perf-lto-s was
closed at 150 s after one phase: 43.8 ms at 5,549 draws. With peppa's own "tried without a gain"
on the RTX 5080, **dropped**; the profile is not kept.

White picture at start: **cause found, fix validated** (2026-11-27). Excluded first, with a
diagnostics switch that showed one display plane alone (run white-planes-2; the switch is not
kept, `handoff/white-planes-diagnostic.patch`): white with the scene alone, the overlay alone
and both. Then the game's windows were listed from outside (`D:\Games\window-list.ps1`). Started
from a terminal, the process owns two visible top-level windows: the title's (`sgaWindowClass`,
3840x2160, white background brush) and the terminal's `PseudoConsoleWindow` of no size. In good
starts the title's window was in front and carried the layer's caption; in the white start the
console's window was in front and carried the caption. `title_window()` took the first visible
window of the process, so the swap chain was made for the console's window and the title's
window showed its own white background. Fix: a window without a picture area is passed over (a
minimised one still counts). Six starts of the outdoor save, each after a normal end (the kind
after which 9 of 11 came up white): none white (runs white-fix-1 to 6); in white-fix-3 the
console's window was in front and the picture came up right in the title's window. Upstream:
peppa main 14d8e9d and Belobug main 4f62c2a hold the old code; nothing in the review queues;
none used.

Memory performance, fixed house view (diagnostics build, Series S, 3-minute runs, 2026-11-27,
`D:\Games\bench-suite-step14.ps1`; median of the 10 s phases from 90 s on):

| Setting | Median ms | Runs |
|---|---|---|
| Neither (`VICTORY_GRAPHICS_WATCHED=0`) | 45.8, 44.9, 44.2, 43.5 | gw2-off, s14-gwoff-a/b, s14-prev-c |
| Write-watched graphics blocks (default now) | 44.4, 45.4, 40.7 | gw2-on, s14-base-a/b |
| Windows in card memory alone | 39.3 | s14-baronly-a |
| Both (`VICTORY_WINDOWS_BAR_MB=3072`) | 36.3, 34.9, 37.7 | s14-bar-a/b, s14-comb-c |
| Outdoors: neither / both | 41.9 / 36.7 (p99 66 / 50) | s14-out-prev / s14-out-comb |
| `VICTORY_FAST_CORES=3` (with write-watched blocks) | 42.8, 41.5 | s14-fc3-a/b |

- Write-watched graphics blocks (Belobug pull request 503, port of Marvisak 3053; adopted with
  an off switch): **validated** as a processor saving. The 20 MB block (allocator 128) is no
  longer copied whole (5.3-5.7 ms a frame before) nor sent up; the submitting thread prepares
  26-30 ms against 31-32. Frame median alone: small and within the spread of runs.
- Windows in card memory, `VICTORY_WINDOWS_BAR_MB=3072` (existing switch, set in the launcher,
  not the program's default): **validated**. 4-9 ms a frame less, p99 and slowest 1 % better,
  no log error. Cost: card memory 13.6-13.8 GB of a 15.2 GB budget; needs resizable BAR; not
  checked in long play.
- `VICTORY_FAST_CORES=3`: **no gain** beyond the spread; one of its two runs showed black
  patches on a wall (s14-fc3-b, not repeated). Not adopted. Thin LTO (pull request 96) was
  tested earlier without gain and was not repeated.
- The player's face skin missing in close-ups was seen with the write-watched blocks on
  (gw2-on) and off (s14-gwoff-a, perf-base-2): not caused by them. Not seen in the five runs
  with windows in card memory; too few to call it changed.
- Not checked: the black round object of the shop's back room with the blocks unwatched.
