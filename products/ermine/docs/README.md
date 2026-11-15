# Ermine documentation

In the browser, `:help` opens these pages; start with `ermine://help/cheatsheet`.

## Using Ermine

- [INSTALL.md](INSTALL.md): build from source, install, upgrade, uninstall.
- [CHEATSHEET.md](CHEATSHEET.md): the most useful keys and commands on one page.
- [GUIDE.md](GUIDE.md): the user guide, from the first start to daily use, with the
  features people miss.
- [CONFIG.md](CONFIG.md): `config.toml`, `:set`, per-site settings, bindings, aliases.
- [QUTEBROWSER.md](QUTEBROWSER.md): what is the same and what differs if you come from
  qutebrowser.
- [TROUBLESHOOTING.md](TROUBLESHOOTING.md): logs, config checks and common problems.
- [SECURITY.md](SECURITY.md): what Ermine does for security, how to report a problem, the
  audit of its own layer.

## Reference

Generated from the code (`ERMINE_BLESS_DOCS=1 cargo test -p ermine-core docs`).

- [reference/COMMANDS.md](reference/COMMANDS.md): every command with its arguments.
- [reference/SETTINGS.md](reference/SETTINGS.md): every setting with type, default and values.
- [reference/KEYS.md](reference/KEYS.md): every default key binding, by mode.
- [INTERFACES.md](INTERFACES.md): what stays stable across 1.x.

## Integrations

- [SSO.md](SSO.md): corporate sign-in (Kerberos, client certificates, Entra ID).
- [RPC.md](RPC.md): scripting over the RPC socket, `ermine-cli`, the Python, Node and
  Rust SDKs.

## Developing

- [dev/README.md](dev/README.md): working on Ermine itself.
- [RELEASING.md](RELEASING.md): versions and the release steps.
- [PERFORMANCE.md](PERFORMANCE.md): Ermine's speed and memory numbers, release by
  release, and how `tools/perf.py` takes them.
