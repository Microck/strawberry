# Scripted room entry

`replay-story` takes the same arguments and input codes as
`replay-climb`. It adds a `scripted` column and recognizes the first
prologue encounter from the local room's NPC data. Ordinary player
inputs stop after the encounter takes control, and the actor settles
against the authored floor.

The replay does not yet pace or display dialogue. The ordinary room
and climb replays do not opt into scenes.

Private comparison with two original Linux runs matched 946 updates,
including scene entry and the initial settled pause while dialogue waits.
No original recordings, dialogue, or timing fixtures are bundled.

For trace verification, `m` and `r` deliver the scene's two movement
cues in order while it is active. The first stops near its target;
the second stops at the exact authored exit position. The final
`e` marker returns control and marks the scene finished. These are
test markers, not normal player inputs or a substitute for dialogue.

Two separate native confirm trials returned control at the authored
exit. With their callback ticks supplied to `replay-story`, all 2,642
and 2,675 updates matched respectively through both walks and 61 ticks
after the finish marker. This checks movement and state, not the
textbox renderer or independently reproduced cue timing.

Two further native runs walked into the fourth prologue room after
the scene. Independent Rust replays matched 2,531 and 2,535 updates,
respectively, from the checkpoint through the third right-side handoff.
With the intact bridge spans loaded, all 2,628 and 2,632 updates
in the two recorded route segments match. Neither segment validates
the falling planks, death, respawn, or the end of the prologue.

## Forsaken City campfire dialogue

The City preview reads the authored end-room trigger, bonfire and English
campfire dialogue from the supplied local game content. After the trigger
takes control, the player approaches the bonfire, turns, and speaks. Enter
advances the two pages, with the original movement cue between them.

A native Linux CelesteTAS recording matched 1,161 position and velocity
updates through the approach, the two cue walks, and the rest before the
second page when the first cue was supplied at its measured frame. This
comparison does not measure text reveal timing. The preview also draws the
locally supplied campfire, Madeline’s rest poses, and the bird; 334 compared
bird positions match the original within 0.001 pixel.

After the final page closes, the preview uses the original-shaped spotlight
wipe and loads the locally supplied City results illustration, including its
ordered parallax layers and localized heading. Return to the preview start
with R. The results preview does not load the chapter-select menu, persist a
clear, or reproduce music, stats, and camera/heading animation pixel for pixel.
