# Asteroid Client on the Mac: build, test, and the Baritone survival work

Continues `HANDOFF.md`. Everything here was done on an Apple Silicon Mac (macOS 27.2).

## Setup on this Mac

- **Launcher:** Horizon launcher 0.2.65, already installed at `/Applications/Horizon.app`.
  Its command-line tool is `/Applications/Horizon.app/Contents/MacOS/horizon-launcher`.
- **Rust:** the launcher's own toolchain (`horizon-launcher rust install`, Rust 1.99.1),
  in the launcher's data folder. Nothing was installed system-wide.
- **Horizon 66f3981:** the release `nightly-2026-11-05-66f3981` no longer exists
  (`install` says no release has that tag). The commit itself is still on GitHub,
  and `native-build` compiles a mod on the commit it pins. So builds use
  `--version nightly-2026-11-13-9f42064` (installed, for the game files) and the
  launcher fetches and compiles 66f3981's source. `native-mods.json` in each build
  confirms `"horizon": "66f3981…"`.
- **Mixins tool:** `horizon-native.json` pins `"mixins": "5a64af9…"` again. With it,
  the `god-hit` injection applies cleanly (no `E_UNSUPPORTED_MACRO`).
- **Separate instance:** builds go into a new launcher instance, **Asteroid Test**
  (`asteroid-test`). The player's own `horizon` instance and the launcher's
  settings were not changed.
- **Separate game home:** tests run with `HORIZON_HOME=~/asteroid-project/test-home`,
  `HORIZON_NO_AUDIO=1`, `--offscreen`, and `soundCategory_master:0.0`, `maxFps:60`
  in that home's `options.txt`.

## Scripts (in `tools/`)

| Script | What it does |
|---|---|
| `build_mac.sh` | Builds `asteroid-client/` on 66f3981 into `asteroid-test` (performance profile). Prints compile errors. |
| `run_test_mac.sh VERSION_DIR RUN [MIN] [TARGET] [SEED]` | Fresh world in the test home, offscreen and muted. Sets difficulty normal and survival mode, then gives only a diamond pickaxe and 10 bread. Types `.set Baritone DebugLog true` and `#mine diamond TARGET` into the chat box, then runs the monitor. |
| `monitor_mac.py` | Logs health, food, position, diamonds and pickaxe wear (state about every 3 s, inventory every 10 s), plus the mod's and the game's chat and events. Stops at a death, at TARGET diamonds, or at the time limit. Writes `log.jsonl` and `summary.json`. |
| `peek_mac.sh RUN VERSION_DIR [shot]` | Quick look at a running test. |

Results go to `~/asteroid-project/test-runs/<run>/`, together with the mod's debug log.

## What changed in the mod (all in `baritone.rs`, plus one setting in `core.rs`)

The survival layer from the handoff compiled after one fix (`ItemStack::damage` is
`u32`). Testing then turned up these problems, all fixed:

**Stalls (stuck for ever, no death):**
- A snow layer or grass in front of a block took the crosshair, so the block was never
  mined, and the stuck check never fired. Now the thin block is broken first, and
  a block that can't be aimed at doesn't count as progress.
- In a 1-wide shaft, at the top of each jump an ore counted as in reach, so it dug
  mid-air (5× slower), never placed the pillar block, fell, and repeated. Now digging
  starts only when standing, and an ore is given up after 15 s.
- "Place a block, then step up" failed while the player stood partly in that cell
  (the game refuses the block). Now it steps back to the middle first, and walling in
  does the same.
- `place()` reports success when it clicks, even when the game refuses the block.
  New watchdog: 20 s in the same cell on the same step bans that step from later plans.
- A "pillar up" step counted as done mid-jump, before the block was placed. Now it
  counts only when standing on the block.
- Last resort: 2 minutes without mining a block (time spent staying alive excluded),
  and the current targets are skipped.
- A creeper parked outside the wall kept it walled in for ever. After 3 minutes it now
  tunnels away, 16 blocks from the creeper.

**Dangers:**
- Lava: the search never stands where lava touches the body, the floor under the
  feet, or the cell above the head.
- Skeletons: the old rule walked up to a shooter to melee it, which took 11 damage in
  one test. Now any shooter that sees the player gets walled off at once, and the wall
  stays while a shooter is within 14 blocks. After 3 minutes it fights at full health.
- Walling in also starts at 2 melee mobs (was 3) and at health ≤ 12 with anything near
  (was 10). A creeper counts from 7 blocks if it can see the player, or 4 if not.
- Caves: a step with 3 or more open sides at head height costs more, so it prefers
  its own 1×2 tunnels.
- Gravel or sand: one test died ("suffocated in a wall"). It mined a diamond above
  its head, and gravel on that ore fell into the cells the player stood in. The
  dig-out then aimed one block too high. Now it digs out the real eye and feet cells,
  never breaks a block with sand or gravel on top, and never mines an ore above its
  head with sand or gravel on it.
- Never places a block into a cell its own body is in.
- Infested stone: silverfish poured into a shaft and took 5.5 hearts. Now it never
  breaks `infested_*` blocks.

**Other:**
- Planning takes 12 ms per tick (was 5) and stops at 1.5 s (was 3 s). Before, a long
  search meant about 30 s of standing still.
- The ore list sorts only the 64 nearest of the thousands known, each tick.
- New setting `DebugLog` (off by default) writes one line per second to
  `baritone-debug.log` in the mod's data folder: path step, digging, shelter, fight
  and why ores were skipped. New `#debug` command says the same line in chat.

## Test results

See `test-runs/` and the summary in the final report. Health is sampled about every
3 s by the monitor and every 1 s by the debug log. Damage healed between samples
could be missed, but a death could not, since the monitor also reads the game's
death event.

## Not done / still open

- Only Survival on the default settings was tested, on 5 seeds. Not tested: other
  difficulties (hard: hunger can kill), the Nether, servers, or targets other than diamonds.
- Pickaxe wear for 128 diamonds was 640–940 of 1561. Above about 1553 it stops itself
  before the pickaxe breaks.
- Endermen weren't seen in the tests. The mod has no special handling beyond
  "neutral within 3 blocks: fight".
- The build is `performance` profile. The handoff's command used `release`, which is
  not built here.

## Final results (build of commit a76892e, fresh world per seed, 60 min limit)

| Seed | Result | Diamonds | Minutes | Lowest health |
|---|---|---|---|---|
| 31337 | passed | 128 | 17.4 | 16.0 |
| 7 | passed | 130 | 13.8 | 20.0 |
| 2026 | passed | 128 | 20.1 | 14.8 |
| 90210 | passed | 128 | 14.3 | 20.0 |
| 4242 | passed | 128 | 14.7 | 20.0 |

Pickaxe wear at the end: 794–1025 of 1561. No deaths. Raw logs: `test-runs/v8-seed*`.
Earlier runs that died or stalled are kept in `test-runs/` under the prefixes
`pre-*`, `precave-*`, `precreeper-*`, `preshelter-*`, `prespawner-*` and `interrupted-*`.

## v1.1: Horizon 9f42064, Freecam, Fullbright, HUD

- **Horizon 9f42064** (`nightly-2026-11-13-9f42064`): the mod now pins it (`horizon-native.json`,
  `[compatibility]`), mod version 2.2.0. Three hook targets moved file in this Horizon
  (`apply_mouse_look` to `game::pointer_capture`, `mapped_key` and `play_mouse` to
  `game::play_input`); `mob_hit` now also returns the hit point, and there is a new
  `ProjectileKind::DragonFireball` for Trajectories. 9f42064 is the first Horizon whose shader
  packs can use API 0.2.
- **Freecam** is a camera of its own (`native_camera_pose`). The body keeps its game mode and keeps
  sending its movement, so Baritone, KillAura and the rest work with the body while the camera
  looks around: W A S D, Space and Shift move the camera (Ctrl faster), the mouse turns it, and
  neither reaches the body (`native_movement_input`). Turning the body (Baritone, KillAura) never
  turns the camera. The body is drawn once the camera is 1.5 blocks out of its head. Freecam no
  longer holds movement packets back as Blink does.
- **Fullbright** gives full night vision (a `night-vision` hook on `night_vision_intensity`), which
  the lightmap and shader packs (Iris `nightVision`, Horizon packs) brighten from, so it works with
  Complementary and other packs, in caves too.
- **HUD:** the bottom-right lines (Baritone's status, Armor, Facing, XYZ...) move above the hotbar,
  hearts and food when a narrow window would put them over the hotbar.

Tested offscreen on 9f42064: Baritone mined with Freecam on (camera still, body survival, body
didn't move while W and Space were held); KillAura turned the body toward a zombie while the
camera's picture stayed the same; Fullbright lit a sealed cave at midnight; the HUD lines sat
above the hotbar on a 640-wide window. Not tested on a real server or with a real keyboard.

## Builder, ore picker, flying #goto (unreleased, after v1.1)

- **Build a schematic:** `#build <name> [x y z]` (also `#litematica`, `#schematic`, `#schem`) builds a
  `.litematic`, structure `.nbt` or Sponge `.schem` file from `<game dir>/schematics/`. Drop a file on
  the game window and it is copied there. `#schematics` lists them. Blocks are placed layer by layer
  with the item taken from the hotbar, the inventory, or created in creative (`BuildCreativeItems`).
  `BuildClear` clears the spot first, `BuildStrict` requires exact states, `BuildRender` draws the
  outline. Blocks that need aiming (furnaces, doors, hoppers, slabs) are aimed one tick and clicked
  the next. Progress goes to `baritone-debug.log`.
- **Ore picker:** `.xray` (or `.ores`) opens a GUI to choose the ores. Click a block to add or remove
  it; "All ores", "Valuables" and "Clear" are presets; search filters the list. The same picker opens
  for BlockESP, Baritone's Throwaway list and StashFinder's Blocks.
- **Flying #goto:** `#goto` flies with ElytraFly (elytra worn or gliding) and BoatFly (riding a boat).
  It climbs over obstacles, slides sideways under a roof, slows down near the goal and stops with
  "Reached x z (flew)".

Tested offscreen on native-9f42064-1eb661bdd194: the picker opens and a click on coal ore toggles it
(14 chosen → 15). ElytraFly `#goto` 120 blocks away ended 0.7 blocks from the goal ("Reached 128 50
(flew)"). BoatFly `#goto` back ended about 0.7 blocks from the goal ("Reached 8 10 (flew)"). The test
house built in survival with every block state correct. A creative build before the retry fix
placed 244 of 245 blocks; that run was not repeated. Not tested: a real server, a real keyboard, or
flights under dense tree canopy.

## CorzClient 2.0.3 compatibility (unreleased)

The three CorzClient sections and the GUI one describe the state before the port to 26.4.1 at the end
of this file. Since then the modules and settings with no code behind them are hidden, and SafeAnchor
is left out; `src/corz_live.rs` lists what works. The generator scripts they name are not in this repo.

Asteroid now accepts CorzClient's module names and settings. A generated compatibility layer
(`asteroid-client/mixins/asteroid_client/corz.rs`, regenerate with `tools/gen_corz.py`) adds:

- **299 aliases** covering all 149 CorzClient modules (snake_case ids and display names). A name
  typed into `.toggle`, `.set`, `.bind`, `.settings`, `.modules` or `config.txt` resolves to the
  Asteroid module that implements it — e.g. `.toggle aim_assist` toggles `AimAssist`,
  `.set auto_xp ...` reaches `EXPThrower`, `.toggle crystal_pvp_bot` reaches `CrystalAura`.
- **45 new settings-only modules** for CorzClient features with no native equivalent
  (server-economy bots, cosmetics, audio/asset packs, etc.). Their settings are visible in the
  ClickGUI and persist in `config.txt`, but they do not act: Horizon cannot drive another
  server's `/ah`, `/sell`, `/rtp` GUIs or load Java assets.
- **`.corz`** prints the compatibility report.

What is actually implemented comes from the existing Asteroid modules: 38 exact matches and 69
approximate ones. The 42 features
with no portable equivalent are represented by their settings so configs import cleanly.
CorzClient itself has no client-side chat commands, so Asteroid keeps its own `.` / `#` commands.

Build: `native-9f42064-cecf3618bdd3`. Tested offscreen on 9f42064: `.corz` reported 299 aliases /
45 modules; `.toggle aim_assist` turned `AimAssist` on; `.set aim_assist Range 8` changed the real
AimAssist setting; `.toggle AutoAuctionFlipper` turned on a new settings-only module.

## Full CorzClient feature set, native behaviours (unreleased)

The port now covers all 149 CorzClient 2.0.3 features with their exact names, setting names,
types and defaults (`tools/gen_corz.py`, `asteroid-client/mixins/asteroid_client/corz.rs`).
298 aliases map Corz names to the Asteroid module that implements them; matched modules are
augmented with the original settings, so `.settings aim_assist` shows CorzClient's `Mode`,
`Targets`, `Require Mouse Down`, etc. alongside Asteroid's own.

New native behaviours (not stubs): `AutoPot`, `AutoAggroPearl`, `PerfectWindCharge`
(real ballistic aiming and throwing), `AtmosphericParticles`, `FireFly`, `Particles`,
`JumpCircles` (real `ParticleEngine` emissions plus projected HUD markers), `CustomCrosshair`,
`HeatColor`, `FakeStats`, `License` (HUD drawing), `SafeAnchor`, `SwordInspect`, `FakePlayer`
(client-side indicators). At that point 121 features had
behaviour; 28 were settings-only because they need another server's GUIs, Java assets,
network services or packet mutation that Horizon does not expose.

Build: `native-9f42064-39ba16350b23`. Offscreen test enabled all 14 new modules together for
several seconds with movement and mouse look: no errors, no crash, all toggles confirmed.

## CorzClient GUI clone (unreleased)

- **ClickGUI:** `Theme > Gui Style` now has `Corz` (alongside `Asteroid`). Corz style uses the
  344 px panel, a 2 px accent border and a collapsible sidebar (`«` / `»` button, persisted as
  `gui_collapsed` in config.txt). Search sits below the heading so it doesn't overlap the title.
- **HUD cards** (`corz_gui.rs`, the portable part of ShowHUD): Server Info (address, dimension,
  XYZ, FPS, speed, BPS), Keybinds Card, Potions, Resources and a Status card for Flight /
  ElytraFly / BoatFly / Baritone. Corz visual language: 220 px cards, ~0.22 alpha backdrop,
  2.5 px accent stroke, chamfered corners, stock font. All gates are real settings on `HUD`.
- **Multi-word settings:** `.set` now matches the longest known setting name, so CorzClient
  names with spaces work: `.set Theme Gui Style Corz`, `.set HUD Server Info true`,
  `.set HUD Keybinds Card all`.

Build: `native-9f42064-bc1ec2f9c1a0`. Screenshots offscreen (muted, isolated home) confirmed the
narrow pink-accent ClickGUI and the stacked HUD cards. No errors in the game log.

## GUI fidelity + click fix (unreleased)

- The Asteroid-style ClickGUI now follows the reference layout: wide sidebar with category
  icons and the labels Combat / Movement / DonutSMP / Visuals / Misc / Network / Bots,
  General pages Settings / Configs / Theme / Socials, a player footer with an online dot,
  a top bar with the Asteroid logo, time and a search box, and a two-column module grid with
  info markers, red risk diamonds, keybinds, toggles and orange separators.
- Branding is Asteroid Client throughout; `.asteroid` (and `.corz`) print the feature report.
- **Clicks work:** mouse presses arrive through Horizon's `play_mouse` hook, not the key hook;
  the hook now forwards them to the GUI dispatcher. Verified offscreen: clicking a module's
  toggle toggles it (`KillAura ON` / `OFF`).
- The supplied logo has a transparent background already; `tools/make_logo.py` packs it into a
  24x24 ARGB array (`logo.rs`) drawn in the GUI. No image asset is loaded at runtime.
- Build: `native-9f42064-b1378e6b3ddf`. Verified visually with an offscreen screenshot.

## Port to Horizon 26.4.1 nightly ee172b7 (December 2026, v1.2)

The mod is now a flat mod folder: `horizon-mod.toml`, `Cargo.toml`, `src/lib.rs`, with the modules as
`[[native.module]]` rows and the one-function hooks in `src/hooks/` as `[[native.mixin]]` rows. The
older `mixins/asteroid_client/` layout is gone, so paths in the sections above are the old ones.
It needs a launcher that reads this format; launcher 0.2.108 is too old to build it.

Checked in game, offscreen, single player, on `native-ee172b7-9b2baa634bd7`: ClickGUI, combat, world,
movement, BoatFly, Freecam, `#goto`, `#mine`, `#build`, chat and BaseFinder suites. The server round
is in the next section.

- BoatFly holds its floor: it cancels gravity and aims at the seat height, never under `Floor`.
- `#build`: the search measured reach from the middle of a cell and the builder from the player, so it
  could wait for ever between the two. A missing item no longer stops the rest; it says what is
  missing and the command that finishes the build.
- `#goto` over open ground: "cave" cost now needs a roof (sky light under 8), a goal past the loaded
  chunks ends the search at their edge, and the search runs in 2.5 ms slices per tick and frame. The
  same route: 584,192 cells in 1511 ms before, 67,248 in 103 ms after.
- Freecam: the body's sprinting no longer changes the camera's field of view.
- ClickGUI: text with no alpha is drawn opaque; keys don't open screens behind the panel.
- Armour is menu slots 560 to 563 now (was 500 to 503): `core::ARMOR_SLOT`.
- `.say`, Spam and Announcer work in single player. BaseFinder forgets its finds on leaving a world.
- CorzClient modules and settings with no code behind them are hidden. `tools/check_settings.py` finds
  them and writes `src/corz_live.rs` (`--write`). `corz.rs` has been edited by hand since
  `tools/gen_corz.py` made it: running that again would undo the edits.

### On a server (`native-ee172b7-8bc9dbd93baf`)

Checked against a plain Horizon dedicated server (no mod) on 127.0.0.1, with vanilla's default rules.
**Not tested:** servers run by others, Paper or Spigot, anticheat plugins, or real network delay.

- `g.remote.is_some()` does not mean "on a server": single player goes over a connection too, to the
  game's own server. Use `core::on_server`. `g.remote` is right for "does this go over a connection".
- The server kicks whoever goes 80 ticks without sinking more than 0.03125 in a move (a boat: 160).
  BoatFly had nothing against it, and Flight's step down was skipped while Space was held. Now Flight,
  Jetpack, CreativeFlight and BoatFly step down 0.05 on two ticks of every 40 and take the height back;
  servers only. BoatFly rests 0.1 above `Floor` there, so the step ends on the floor, not under it.
- `Game::set_mode` changes only what the window shows. Creative and NoClip now change the mode in the
  world's own server (`extra::set_own_mode`). On a server they say why they can't work and go off;
  GodMode and NoHunger say that they do nothing there.
- ChestSwap puts back the chestplate it took off, else the best one.
- `#mine <block> <count>` picks up the last drop before it ends.
- The ClickGUI's first click after joining from the title screen no longer goes missing.

## Horizon nightly-2026-12-28, 0ee5716 (v1.2.1, December 2026)

A mod with mixins runs on the one build it is pinned to: launcher 0.2.147 leaves v1.2 (pinned to
ee172b7) out of a Dec 28 build without an error ("Checking 0 mods"). Moving the pin needed one source change,
`remote_player_names` lending the names. All 35 mixins apply unchanged.

- The chat with Baritone running: the game's tick throws away a chat box it finds beside another
  screen, so showing it a playing screen left a chat that took no text and no Esc. v1.2 has this.
  `spoof_begin` now sets the box aside and `spoof_end` puts it back.
- After a screen closes the game ignores attacks until the button has been up for a tick. Nuker and
  AutoMine hold it from then on, so typed in chat they did nothing: `core::attack_after_screen`.
- `horizon-ctl chat` now opens the chat as a player does. That is what showed both.

Checked with launcher 0.2.147, offscreen, in single player and on a plain Horizon server on this
machine. The limits are those of the server round above.

## Horizon nightly-2026-12-29, fbf1ec3 (December 2026)

v1.2.1 (pinned to 0ee5716) is left out of this build. Moving the pin needed no source change to compile,
and all 35 mixins apply. There are two builds named nightly-2026-12-28: 0ee5716 and the later a397cae.

- The game now asks for an outline for boats, minecarts, paintings, item frames and other things that are not
  alive. TrueSight shows them, as it says it does; MobEsp outlined them as mobs, so
  `extra::outline_color` lists what is not a mob.
- It has a faster way to draw the player's own body in third person, used only while no mod listens
  for outlines. `lib.rs` listens, so that way is never taken. Not seen in a test: it needs a signed-in skin.
