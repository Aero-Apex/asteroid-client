#!/usr/bin/env python3
"""Keeps src/corz_live.rs true: the modules and settings of corz.rs that some code acts on.

corz.rs lists every name CorzClient has. A name nothing reads would be a switch that does
nothing, so core.rs shows only what is in corz_live.rs. Run it after giving one of them code:
    python3 tools/check_settings.py          says whether the file is up to date
    python3 tools/check_settings.py --write  rewrites it
"""
import pathlib, re, sys

SRC = pathlib.Path(__file__).resolve().parent.parent / "asteroid-client" / "src"
corz = (SRC / "corz.rs").read_text()
code = "".join(p.read_text() for p in sorted(SRC.rglob("*.rs")) if p.name not in ("corz.rs", "corz_live.rs"))
aliases = {a.lower(): b for a, b in re.findall(r'^    \("([^"]+)", "([^"]+)"\)', corz, re.M)}
reads = set(re.findall(r'\bs\.[bnct]\(\s*"([^"]+)",\s*"([^"]+)"', code))

body = corz[corz.index("pub fn settings_for"):corz.index("pub fn extra_defs")]
listed = set()
for part in re.split(r'\n        "(?=[a-z0-9_]+" => )', body)[1:]:
    mid = part.split('"')[0]
    name = aliases.get(mid) or aliases.get(mid.replace("_", ""))
    listed |= {(name, s) for s in re.findall(r'\b[bnct]\("([^"]+)"', part) if name}
extra = {}
for part in re.split(r'\bm\("', corz[corz.index("pub fn extra_defs"):corz.index("pub fn report")])[1:]:
    extra[part.split('"')[0]] = re.findall(r'\b[bnct]\("([^"]+)"', part)
listed |= {(m, s) for m, ss in extra.items() for s in ss}
live = sorted(listed & reads)
# SafeAnchor only prints that it did nothing.
modules = sorted(m for m in extra if f's.on("{m}")' in code and m != "SafeAnchor")
live = [(m, s) for m, s in live if m != "SafeAnchor"]

out = "// Made by tools/check_settings.py: what of corz.rs's list has code behind it.\n"
out += "pub static MODULES: &[&str] = &[\n" + "".join(f'    "{m}",\n' for m in modules) + "];\n"
out += "pub static SETTINGS: &[(&str, &str)] = &[\n" + "".join(f'    ("{m}", "{s}"),\n' for m, s in live) + "];\n"
missing = sorted((m, s) for m, s in reads if m in extra and (m, s) not in listed)
if missing:
    print("read by the code but not in the table (they always read as 0 or off):", missing)
target = SRC / "corz_live.rs"
if "--write" in sys.argv:
    target.write_text(out)
same = target.exists() and target.read_text() == out
print(f"{len(modules)} of {len(extra)} modules and {len(live)} of {len(listed)} settings have code;",
      "up to date" if same else "corz_live.rs is out of date (run with --write)")
sys.exit(bool(missing) or not same)
