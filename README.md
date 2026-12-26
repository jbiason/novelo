# Novelo

Personal notes, written like a microblog. Each note is a short post, and you
continue a thought by following up on it, so notes grow into threads instead of
being filed in folders.

Every note is a plain Markdown file in one folder, with its properties in the
format Obsidian uses. There is no database.

**Status:** early development. It can be used on your own machine. There is no
login yet, so it can't be opened from anywhere else.

## Using it

Each [release](https://github.com/jbiason/novelo/releases) has a program for
Linux on x86-64, which doesn't need anything else installed. Extract it and run
`./novelo`. Or, to build it from the source:

```sh
cargo run --release
```

Then open <http://127.0.0.1:8085>. Notes are kept in
`~/.local/share/novelo/notes/`, unless you say otherwise:

| Option | Variable | In `~/.config/novelo/novelo.toml` |
|---|---|---|
| `--notes-dir` | `NOVELO_NOTES_DIR` | `notes_dir = "/path/to/notes"` |
| `--listen` | `NOVELO_LISTEN` | `listen = "127.0.0.1:8085"` |

While writing a note, <kbd>Ctrl</kbd>+<kbd>Enter</kbd> saves it.

Notes can also be changed with any editor, but Novelo only reads them when it
starts. Deleted notes go to `.trash/`, inside the folder with the notes.

## Layout

- `core/` (`novelo-core`): note files, threads, visibility and search. It knows
  nothing about any interface.
- `web/` (`novelo-web`): the web interface, which is the `novelo` program.

For how it works and why, see [ARCHITECTURE.md](ARCHITECTURE.md).

## Development

```sh
cargo test
cargo clippy --all-targets
python3 web/tests/browser.py target/debug/novelo    # needs Firefox
cargo run --release --example measure    # time 10,000 notes
```

`web/assets/htmx.min.js` is [htmx](https://htmx.org) 2.0.11, unchanged.

To make a release, change `version` in `Cargo.toml`, build, so `Cargo.lock` has
it too, and commit both. Then push a tag with that version, such as `v0.1.0`:
GitHub tests it, builds it and publishes the release.

## License

AGPL-3.0-or-later. See [LICENSE](LICENSE).
