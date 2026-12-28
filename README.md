# Asteroid Client

An unofficial client mod for [Horizon](https://github.com/horizon-rust/horizon), an unofficial Rust rewrite of
Minecraft: Java Edition 26.4.1. Not made, endorsed or supported by Horizon, Mojang or Microsoft.

Combat, movement, render, world and HUD modules, a ClickGUI, and Baritone-style pathing: `#goto`, `#mine`, and
`#build` for `.litematic` schematics.

## Install

You need a Horizon launcher newer than 0.2.108, and an instance set to **nightly-2026-12-28** (commit `0ee5716`).
The mod is made for exactly that build and does not work on others.

1. In the launcher's **Mods** page choose **Add from GitHub** and paste `https://github.com/Aero-Apex/asteroid-client`.
2. The launcher warns that native mods run with full access to your computer. The source is in this repo.
3. Let it build the mod (under a minute on an M4 Pro), then press Play.

From a terminal: `horizon-launcher mods add-github https://github.com/Aero-Apex/asteroid-client --trust-native-code`,
then `horizon-launcher native-build`.

## Use

Type `.gui` in chat for the ClickGUI. `.t KillAura` turns a module on or off, `.bind Flight g` binds a key,
`.settings Flight` lists its settings, and `#help` lists the pathing commands.

Many servers forbid clients like this and ban for them. Use it in your own worlds or where it is allowed. GodMode,
NoHunger, Creative and NoClip work in single player only.

## In this repo

- `asteroid-client/` is the mod.
- `tools/check_settings.py` finds settings that no code reads. The Mac scripts beside it are from v1.1, except
  `build_mac.sh`.
- `MAC-NOTES.md` has the setup, the test results and what changed.

Module names and behaviour are modelled on Meteor Client and CorzClient; the pathing is modelled on Baritone.
No code from any of them is used.
