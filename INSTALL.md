# Installing issei

## From source (the usual path)

```sh
git clone https://github.com/dhishumb/issei.git && cd issei
./scripts/install.sh            # builds release + installs to ~/.local/bin/issei
```

After a `git pull`:

```sh
./scripts/install.sh --upgrade  # replaces only the binary
```

`PREFIX=/usr/local ./scripts/install.sh` installs elsewhere;
`SKIP_BUILD=1` reuses an existing `target/release/issei`.

## From a release tarball (no Rust toolchain)

```sh
tar xzf issei-<version>-<triple>.tar.gz
cd issei-<version>-<triple>
ISSEI_BIN=./issei ./scripts/install.sh
```

## Where things live

`~/.config/issei/` (override with `ISSEI_HOME`):

| Path | What |
|---|---|
| `issei.db` | the store: settings, projects, apps, env values, run history |
| `launch/<project>.json` | last generated debug attach config |
| `logs/issei.log` | the tool's own log |

## Troubleshooting

- **`issei` not found** — add `~/.local/bin` to `PATH`.
- **A crashed run left `.env` files behind** — `issei restore` puts the
  originals back (the TUI offers the same on its next start).
