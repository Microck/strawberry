# Local dialogue sections

The Rust tokenizer reads one bounded section from a local UTF-8
dialogue file. It preserves text, physical line breaks, portrait
directives, and the ordering and visibility of numeric scene cues.
Other markup is retained as data. It does not evaluate substitutions
or trigger functions, format speech, or decide page timing.

No original dialogue is bundled. Repository tests use invented text.

## Portrait page plan

The narrower portrait planner groups a speaker's tokens into a page
and retains standalone scene cues between pages, including whether
a cue is silent. It rejects layouts that put an inline cue inside a
speaker's text instead of silently shifting when the cue runs.

All ten installed versions of the first prologue conversation produced
the same order: 12 planned pages and eight cue occurrences. Two private
Linux 1.4.0.0 captures confirmed the 12 wait pages and four observed
cue boundaries with different confirm timing. This checks ordering only;
text wrapping, reveal timing, camera cues and rendering are not reproduced
by the planner.

## Bitmap font metrics

The local BMFont reader loads line height, page names, glyph rectangles
and offsets, advances, and kerning from generated line-oriented XML.
It does not load or bundle the page images. Glyph and kerning count
attributes are advisory; both installed Renogare sizes have one glyph
more than their header declares.

An independent XML reader and width calculation agreed on all 3,974
glyph records, 2,062 kerning pairs, and 600 width and height probes across
the six installed files. This is a metrics check, not original textbox
wrapping, image loading, font fallback, or rendered layout parity.

## Reveal instructions

The English portrait-page compiler resolves bounded local text
substitutions, emits explicit line breaks and waits, and preserves
basic color and wave directives. It derives glyph delays from reveal
speed, English punctuation and escaped punctuation, keeping unsupported
directives explicit instead of treating them as text.

Both original English node captures match all 516 ordered glyph delays
and three explicit waits across the 12 pages, at exact floating-point
precision. This is a compilation check: no font wrap, frame scheduler,
confirm handling, visual effects or live cutscene playback is implied.

The open-page clock advances those instructions by world update. It
batches very short glyph delays and resumes on the update after a
yield's timer expires. In an original run with no reveal skips, the
clock matched the visible glyph count and the first complete frame
on all 1,197 observed updates across the 12 pages, starting when each
page processed its first glyph or explicit wait. This does not yet
verify the opening fade, page transitions or confirm response.
