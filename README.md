# Karasu Setup

The Windows installer of the Karasu apps, as one downloaded exe that installs, updates, repairs and removes an app. Its first app is [Karasu DPI](https://github.com/trgtefecngz/karasu-dpi).

- One window, or silent commands with a JSON result
- A new version is complete and checked on the disk before the old one is touched; a journal leads back, or to the end, when the work is cut short
- Removal deletes only files the app's definition names, never follows links, and can keep the settings
- No scripts, no downloads, no temporary folders
- Folders come from Windows itself, not from the environment or the registry

The setups are not signed, so Windows shows an "unknown publisher" notice. Compare the SHA-256 published with a release.

## Folders

| Folder | What |
| --- | --- |
| `core/` | All the work: install, repair, remove, the package format, and what is trusted |
| `setup/` | The window (Slint) and the command line |
| `pack/` | Makes one setup exe out of a definition, the app's files and an icon |
| `sample/` | A harmless app and its definition, to try things with |
| `docs/` | Design rules, the definition format and exit codes, in Turkish |

## Build

Windows 10 or 11, 64 bit, with Rust and the MSVC build tools.

```powershell
cargo test
cargo test -p karasu-setup --features trial
cargo run --release -p karasu-pack -- --definition app.toml --files folder --icon app.ico --out out
```

`scripts/make-trial.ps1` makes two sample setups that need no administrator rights and work only in a folder beside themselves; `node scripts/check-trial.mjs` runs them from end to end.

## Silent use

`--install`, `--repair` or `--uninstall [--delete-settings]`, together with `--silent`. Settings are kept unless `--delete-settings` is given. Exit code 0 means done, 3010 done after a restart; the others are listed in [docs/README.md](docs/README.md).

## License

[AGPL-3.0-only](LICENSE). The licences of the libraries used are in [THIRD_PARTY_NOTICES.txt](THIRD_PARTY_NOTICES.txt).
