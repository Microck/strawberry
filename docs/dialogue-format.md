# Local dialogue sections

The Rust tokenizer reads one bounded section from a local UTF-8
dialogue file. It preserves text, physical line breaks, portrait
directives, and the ordering and visibility of numeric scene cues.
Other markup is retained as data. It does not evaluate substitutions
or trigger functions, format speech, or decide page timing.

No original dialogue is bundled. Repository tests use invented text.
