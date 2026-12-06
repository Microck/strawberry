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
