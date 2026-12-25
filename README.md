# Novelo

Personal notes, written like a microblog. Each note is a short post, and you
continue a thought by following up on it, so notes grow into threads instead of
being filed in folders.

Every note is a plain Markdown file in one folder, with its properties in the
format Obsidian uses. There is no database.

**Status:** early development. The core library reads, writes and searches
notes, but there is no interface yet, so there is nothing to run.

## Layout

- `core/` (`novelo-core`): note files, threads, visibility and search. It knows
  nothing about any interface.

## Development

```sh
cargo test
cargo clippy --all-targets
cargo run --release --example measure    # time 10,000 notes
```

## License

AGPL-3.0-or-later. See [LICENSE](LICENSE).
