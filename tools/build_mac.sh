#!/usr/bin/env bash
# Builds Asteroid Client on Horizon nightly-2026-12-28 (0ee5716, the commit horizon-mod.toml pins)
# into the separate test instance "asteroid-test", so the player's own instance keeps its version.
# Needs a launcher newer than 0.2.108. Prints the result and any compile errors.
HERE="$(cd "$(dirname "$0")/.." && pwd)"
LAUNCHER="${LAUNCHER:-/Applications/Horizon.app/Contents/MacOS/horizon-launcher}"
"$LAUNCHER" native-build --trust-native-code --instance "${INSTANCE:-asteroid-test}" \
  --version nightly-2026-12-28-0ee5716 "$HERE/asteroid-client"
echo "exit=$?"
