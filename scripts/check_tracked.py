"""Reject accidental commits of reference data before using CI artifacts."""
import subprocess
from pathlib import Path

ALLOWED = {
    ".gitignore", ".github/workflows/ci.yml", "Cargo.toml", "Cargo.lock",
    "rust-toolchain.toml", "README.md", "AGENTS.md", "CONTRIBUTING.md",
    "docs/parity.md", "docs/trace-v1.md",
    "src/lib.rs", "src/main.rs", "tests/parity.rs", "tests/fixtures/same.tsv",
    "tests/fixtures/changed.tsv", "scripts/check_tracked.py",
    "scripts/check_reference.py", "scripts/test_check_reference.py",
    "scripts/work_queue.py", "scripts/test_work_queue.py",
    "scripts/generate_horizontal_oracle.py", "src/movement.rs", "tests/horizontal.rs",
    "tests/oracles/horizontal-source.tsv", "docs/horizontal-oracle.md",
    "src/map.rs", "tests/map_decode.rs", "docs/map-import.md",
    "src/terrain.rs", "tests/terrain.rs", "docs/room-terrain.md",
    "src/vertical.rs", "tests/vertical.rs", "docs/vertical-oracle.md",
    "src/locomotion.rs", "tests/locomotion.rs", "docs/locomotion-oracle.md",
    "src/room_collision.rs", "tests/room_collision.rs", "docs/one-way-terrain.md",
    "src/room_run.rs", "src/room_transitions.rs",
    "src/room_strawberry.rs", "src/room_water.rs",
    "src/room_reflection_swim.rs",
    "src/room_swap.rs", "src/swap_block.rs",
    "src/room_ordinary_dash.rs", "src/room_epilogue_intro.rs",
    "src/room_old_site_heart.rs", "src/old_site_heart_preview.rs",
    "src/old_site_c_preview.rs", "src/old_site_registration.rs", "src/preview_pause_save.rs",
    "src/room_farewell_intro.rs", "docs/farewell-preview.md",
    "src/core_heart_gate.rs", "src/core_b_closed_preview.rs",
    "src/core_runtime_session.rs",
    "src/farewell_opening_camera.rs",
    "src/room_temple_theo.rs",
    "src/room_summit_intro.rs",
    "src/room_summit_passage.rs",
    "src/room_temple_phone.rs", "src/room_booster.rs", "src/room_temple_gate.rs", "src/room_temple_crystal.rs", "tests/room_run.rs", "docs/room-replay.md",
    "src/atlas.rs", "tests/atlas.rs", "docs/atlas-format.md",
    "src/sdl_terrain.rs", "src/sdl_frontend.rs", "src/sdl_dialogue.rs", "docs/debug-viewport.md",
    "src/tileset.rs", "tests/tileset.rs", "docs/tileset-format.md",
    "src/climb.rs", "tests/climb.rs", "docs/climb-kinematics.md",
    "src/dialogue.rs", "tests/dialogue.rs", "docs/dialogue-format.md",
    "src/font.rs", "tests/font.rs",
    "docs/port-progress.svg", "scripts/render_progress.py",
    "src/story.rs", "docs/story-replay.md", "src/bridge.rs",
    "src/dash.rs", "tests/dash.rs", "docs/ordinary-dash.md",
    "src/spikes.rs", "tests/spikes.rs", "src/spring.rs", "src/zip_mover.rs", "tests/zip_mover.rs", "src/crumble.rs", "src/refill.rs",
    "src/falling.rs", "docs/falling-blocks.md",
    "src/campaign.rs", "tests/campaign_cold_cli.rs", "src/dream_path.rs", "src/pursuit.rs",
    "src/sdl_audio.rs", "src/sdl_menu.rs", "src/sdl_gameplay_pad.rs", "src/switch_gate.rs",
    "src/phone_scene.rs",
    "src/room_lock.rs",
    "src/dust_spinner.rs",
    "src/resort_lobby.rs",
    "src/resort_clutter.rs",
    "src/resort_roof.rs",
    "src/resort_pursuit.rs",
    "src/cloud.rs", "src/booster.rs", "src/ridge_gate.rs", "src/ridge_mover.rs",
    "src/ridge_gondola.rs", "src/ridge_breath.rs", "src/ridge_first_page.rs", "src/ridge_npc.rs",
    "docs/cloud-motion.md",
    "src/travel_platform.rs",
    "docs/travel-platform.md",
    "src/wind.rs",
    "docs/wind-motion.md",
}

def main():
    names = {p.decode() for p in subprocess.check_output(["git", "ls-files", "-z"]).split(b"\0") if p}
    if names - ALLOWED:
        raise SystemExit("Unapproved tracked paths: " + ", ".join(sorted(names - ALLOWED)))
    for name in sorted(names):
        path = Path(name)
        if path.is_symlink() or path.stat().st_size > 250_000:
            raise SystemExit(f"Unexpected link or oversized file: {name}")
        if name.startswith("tests/fixtures/") and not path.read_bytes().startswith(
            b"strawberry-trace-v1\tsynthetic\t" + b"0" * 64 + b"\t"
        ):
            raise SystemExit(f"Fixture is not marked synthetic: {name}")
        if name.startswith("tests/oracles/") and not path.read_bytes().startswith(
            b"# strawberry-source-oracle-v1 horizontal NormalUpdate\n"
        ):
            raise SystemExit(f"Unknown source-oracle provenance: {name}")

if __name__ == "__main__":
    main()
