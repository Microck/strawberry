"""Render the README's function treemap from local Rust source, not game data."""
import argparse
from collections import Counter
import json
import os
import re
from pathlib import Path
import subprocess
import tempfile
from xml.sax.saxutils import escape

# Green means reference-tested in the linked scope, not full-function parity.
# Unlisted functions in preview modules are blue; unassessed tooling is gray.
CHECKED = {
    "atlas": ("atlas-format", "decode region"),
    "bridge": ("one-way-terrain", "step"),
    "climb": ("climb-kinematics", "begin step"),
    "cloud": ("cloud-motion", "step"),
    "crumble": ("ordinary-dash", "step"),
    "dash": ("ordinary-dash", "advance"),
    "dream_path": ("ordinary-dash", "advance"),
    "dust_spinner": ("debug-viewport", "center step"),
    "dialogue": ("dialogue-format", "tokenize_section tokenize_line plan_portrait_dialogue compile_reveal_page advance"),
    "font": ("dialogue-format", "from_xml measure"),
    "locomotion": ("locomotion-oracle", "step_with_posture integrate_velocity"),
    "map": ("map-import", "rest take array byte short text resolved expanded value node decode"),
    "movement": ("horizontal-oracle", "linux_140_horizontal_speed horizontal_speed toward"),
    "pursuit": ("ordinary-dash", "step"),
    "phone_scene": ("ordinary-dash", "observe next_walk"),
    "refill": ("ordinary-dash", "advance touch"),
    "resort_clutter": ("debug-viewport", "step"),
    "resort_roof": ("debug-viewport", "cue drive"),
    "ridge_breath": ("room-replay", "step"),
    "ridge_gondola": ("room-replay", "advance advance_far place_rider walk_to"),
    "room_collision": ("one-way-terrain", "from_room blocks_posture append_intact_bridge"),
    "room_run": ("room-replay", "step_with_grip step_gondola step_with_lifecycle advance_lifecycle step_dream_flight step_dream_mirror advance_dream_paths nearest_spawn epilogue_cabin_arrival"),
    "room_transitions": ("room-replay", "side_exit side_neighbor enter_side_room step_up_handoff step_down_handoff step_horizontal_handoff"),
    "spikes": ("ordinary-dash", "touches"),
    "spring": ("ordinary-dash", "catches"),
    "room_swap": ("room-replay", "advance_swap_blocks"),
    "room_temple_gate": ("room-replay", "advance_temple_descent"),
    "room_temple_theo": ("room-replay", "observe_temple_badeline_intro step_temple_badeline_intro finish_temple_badeline_intro_dialogue temple_badeline_second_locked temple_badeline_second_dialogue finish_temple_badeline_second_dialogue temple_badeline_third_locked shadow_reached"),
    "room_epilogue_intro": ("room-replay", "begin_inside advance textbox_ready"),
    "sdl_dialogue": ("room-replay", "cabin_reveal_gate cabin_boundary second_badeline_can_skip second_badeline_reveal_tick"),
    "swap_block": ("room-replay", "dash step"),
    "switch_gate": ("ordinary-dash", "step solid"),
    "zip_mover": ("ordinary-dash", "step travel boost"),
    "story": ("story-replay", "load sample drive settle"),
    "terrain": ("room-terrain", "read from_room tile_is_solid overlaps"),
    "tileset": ("tileset-format", "decode rule"),
    "travel_platform": ("travel-platform", "step"),
    "vertical": ("vertical-oracle", "update_fall_cap update_velocity move_axis"),
    "wind": ("wind-motion", "step"),
}
PREVIEWS = set(CHECKED) | {"campaign", "lib", "resort_lobby", "resort_clutter", "resort_pursuit", "room_lock", "room_ordinary_dash", "sdl_audio", "sdl_dialogue", "sdl_frontend", "sdl_menu", "sdl_terrain"}
PALETTE = {
    "checked": ("#26bd42", "#16802d", "Reference-tested"),
    "partial": ("#4e95e8", "#285587", "In progress"),
    "unassessed": ("#3b4454", "#262e3b", "Not assessed"),
}

# Keep generation within the tracked-file and automatic publishing guards.
MAX_SVG_BYTES = 250_000


def collect(root):
    functions = {}
    sources = {}
    with tempfile.TemporaryDirectory(prefix="strawberry-rustdoc-") as target:
        # The pinned rustdoc's machine-readable output is unstable. This
        # environment is scoped to the regeneration subprocess, not CI/builds.
        for index, package in enumerate((["--lib"], ["--bin", "strawberry-parity"])):
            output_dir = Path(target) / str(index)
            env = dict(os.environ, RUSTC_BOOTSTRAP="strawberry_parity",
                       CARGO_TARGET_DIR=str(output_dir))
            subprocess.run(
                ["cargo", "rustdoc", "--locked", "--offline", "--all-features", *package, "--",
                 "-Z", "unstable-options", "--output-format", "json", "--document-private-items"],
                cwd=root, env=env, check=True, stdout=subprocess.DEVNULL,
            )
            data = json.loads((output_dir / "doc/strawberry_parity.json").read_text())
            if data["format_version"] != 37:
                raise ValueError("unexpected rustdoc schema; check the pinned toolchain")
            for item in data["index"].values():
                fn = item["inner"].get("function")
                span = item["span"]
                if item["crate_id"] or not span or not fn or not fn["has_body"]:
                    continue
                path = Path(span["filename"])
                if path.parent != Path("src") or path.suffix != ".rs":
                    continue
                start = span["begin"][0]
                end = span["end"][0]
                # Derived methods point at the derive attribute, not at an
                # authored function. Exclude them and any compiler-only items.
                if path not in sources:
                    sources[path] = (root / path).read_text().splitlines()
                name = item["name"]
                pattern = r'^\s*(?:(?:pub(?:\([^)]*\))?|async|const|unsafe|extern(?:\s+"[^"]+")?)\s+)*fn\s+'
                if re.match(pattern + re.escape(name) + r"\b", sources[path][start - 1]):
                    functions[path.stem, start, end] = name
    # Two crates can expose the same function; source span is its identity.
    selected = {name: set(spec[1].split()) for name, spec in CHECKED.items()}
    for stem, names in selected.items():
        found = {name for (mod, _, _), name in functions.items() if mod == stem}
        if missing := names - found:
            raise ValueError(f"{stem}: evidence names no longer present: {sorted(missing)}")
    rows = []
    for (stem, start, end), name in sorted(functions.items()):
        status = "checked" if name in selected.get(stem, ()) else (
            "partial" if stem in PREVIEWS else "unassessed"
        )
        evidence = f" · evidence: docs/{CHECKED[stem][0]}.md" if status == "checked" else ""
        rows.append((end - start + 1, f"{stem}::{name} (src/{stem}.rs:{start}){evidence}", status))
    return rows


def pack(items, x, y, w, h):
    """Split a rectangle in proportion to lines; retain source order."""
    if len(items) == 1:
        yield (items[0], x, y, w, h)
        return
    total = sum(row[0] for row in items)
    n = 1
    weight = items[0][0]
    while n < len(items) - 1 and abs(total / 2 - weight - items[n][0]) < abs(total / 2 - weight):
        weight += items[n][0]
        n += 1
    fraction = weight / total
    if w >= h:
        left = w * fraction
        yield from pack(items[:n], x, y, left, h)
        yield from pack(items[n:], x + left, y, w - left, h)
    else:
        upper = h * fraction
        yield from pack(items[:n], x, y, w, upper)
        yield from pack(items[n:], x, y + upper, w, h - upper)


# Use compact presentation attributes rather than stylesheet rules so the
# generated image also works with SVG renderers that ignore embedded CSS.
GRADIENT_IDS = {"checked": "c", "partial": "p", "unassessed": "u"}


def svg_decimal(value):
    """Serialize the existing three-decimal coordinate without redundant digits."""
    return format(value, ".3f").rstrip("0").rstrip(".")


def render(rows):
    if not rows or any(n <= 0 for n, _, _ in rows):
        raise ValueError("expected nonempty, positive-weight units")
    counts = Counter(status for _, _, status in rows)
    stats = f"{len(rows)} functions · {sum(row[0] for row in rows):,} source lines"
    summary = ", ".join(f"{counts[key]} {p[2].lower()}" for key, p in PALETTE.items())
    out = [f'''<svg xmlns="http://www.w3.org/2000/svg" width="860" height="722" viewBox="0 0 860 722" role="img" aria-labelledby="title description">
  <title id="title">Strawberry function progress</title>
  <desc id="description">{summary}. Area represents source lines, not full-game completion.</desc>
  <defs>
    <clipPath id="mosaic"><rect x="26" y="34" width="808" height="638" rx="8"/></clipPath>''']
    for key, (bright, dark, _) in PALETTE.items():
        out.append(f'''    <radialGradient id="{GRADIENT_IDS[key]}" cx="48%" cy="44%" r="66%">
      <stop stop-color="{bright}"/><stop offset="1" stop-color="{dark}"/>
    </radialGradient>''')
    out.append('''  </defs>
  <rect x=".5" y=".5" width="859" height="721" rx="15" fill="#121824" stroke="#29354a"/>
  <text x="26" y="23" fill="#a8b8ce" font-family="system-ui, sans-serif" font-size="12">Units</text>
  <text x="834" y="23" text-anchor="end" fill="#a8b8ce" font-family="system-ui, sans-serif" font-size="12">Sized by Rust source lines</text>
  <g clip-path="url(#mosaic)" stroke="#101822" stroke-opacity=".70" stroke-width=".75" fill="url(#u)">''')
    for (lines, label, status), x, y, w, h in pack(rows, 26, 34, 808, 638):
        tip = escape(f"{label} · {lines} source lines · {PALETTE[status][2]}")
        x, y, w, h = map(svg_decimal, (x, y, w, h))
        fill = "" if status == "unassessed" else f' fill="url(#{GRADIENT_IDS[status]})"'
        out.append(f'<rect x="{x}" y="{y}" width="{w}" height="{h}"{fill}><title>{tip}</title></rect>')
    out.append('''  </g>
  <rect x="26" y="34" width="808" height="638" rx="8" fill="none" stroke="#29354a"/>
  <g fill="#a8b8ce" font-family="system-ui, sans-serif" font-size="12">''')
    for x, (_, (bright, _, description)) in zip([26, 161, 265], PALETTE.items()):
        out.append(f'    <rect x="{x}" y="690" width="10" height="10" rx="3" fill="{bright}"/><text x="{x+16}" y="699">{description}</text>')
    out.append(f'    <text x="834" y="699" text-anchor="end">{stats}</text>\n  </g>\n</svg>')
    return "\n".join(out) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1])
    parser.add_argument("--output", type=Path)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    output = args.output or args.root / "docs/port-progress.svg"
    art = render(collect(args.root.resolve())).encode("utf-8")
    if len(art) > MAX_SVG_BYTES:
        raise SystemExit(f"Port treemap is {len(art)} bytes; publish limit is {MAX_SVG_BYTES} bytes.")
    if args.check:
        if output.read_bytes() != art:
            raise SystemExit("Port treemap is stale; regenerate it.")
    else:
        output.write_bytes(art)


if __name__ == "__main__":
    main()
