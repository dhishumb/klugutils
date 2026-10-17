# Built-in themes

Ghostty-format colour files embedded into `ply-config` with `include_str!`,
so `[theme] preset = "Tokyo Night"` and the `themes` picker work on a
machine with no Ghostty install. The files are copied unchanged from the
Ghostty.app bundle (`Contents/Resources/ghostty/themes`, Ghostty 1.3.1),
which generates them from
[iTerm2-Color-Schemes](https://github.com/mbadolato/iTerm2-Color-Schemes)
(MIT). A few are renamed to the name people type: `TokyoNight` →
`Tokyo Night`, `iTerm2 Solarized Dark` → `Solarized Dark`,
`Everforest Dark Hard` → `Everforest Dark`, `GitHub Dark Default` →
`GitHub Dark`.

Adding one: drop the file here and add a line to `BUILTIN_THEMES` in
`src/lib.rs`. A theme that only you want goes in `~/.ply/themes/` instead
and needs no rebuild.
