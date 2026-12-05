# Installing Ermine

Build Ermine from source and install it with `scripts/install.sh`. Supported: macOS on
Apple silicon, and Linux on x86_64 with X11 (Wayland desktops run it through XWayland;
Arch is the tested distribution).

## Prerequisites

### macOS

```sh
xcode-select --install                                           # compiler and SDK
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh   # Rust (rustup)
brew install cmake ninja                                         # CEF's C++ wrapper
```

### Arch Linux

```sh
sudo pacman -S --needed base-devel rust cmake ninja
sudo pacman -S --needed alsa-lib at-spi2-core cairo dbus expat glib2 glibc libcups \
  libgcc libx11 libxcb libxcomposite libxdamage libxext libxfixes libxkbcommon \
  libxkbcommon-x11 libxrandr libxcursor libxi mesa nspr nss pango systemd-libs
```

The second command installs the run-time libraries: what `libcef.so` links against, plus
`libxkbcommon-x11`, `libxcursor` and `libxi`, which the window code loads at run time. A desktop install has
most of them.
For headless or GPU-less machines add `vulkan-swrast` (see
[TROUBLESHOOTING.md](TROUBLESHOOTING.md#linux-the-window-stays-black-or-does-not-open)).

Ermine keeps its store key, saved logins and (since 3.6.0, on any desktop) Chromium's
cookie key in the Secret Service: install `libsecret` (for `secret-tool`) and run one,
unlocked at login, such as GNOME Keyring (`gnome-keyring`, unlocked by PAM through your
display manager, or started from `~/.xinitrc`). Without one the store stays closed (no
history, no sessions) and cookies fall back to Chromium's fixed key
([SECURITY.md](SECURITY.md#your-data-on-disk)). A keyring that is locked when Ermine starts
is not asked (no unlock dialog): that run keeps no history, sessions, saved logins or
cookies, and the statusbar says so; `ermine store unlock` in a terminal unlocks it. Under dwm or another window manager that keeps
Alt for itself, Ermine's pane chords are Ctrl+Alt ([GUIDE.md](GUIDE.md#tabs-and-panes)).

### Debian and Ubuntu (untested)

Derived from the Arch list, with Ubuntu 24.04 package names:

```sh
sudo apt install build-essential cmake ninja-build pkg-config libglib2.0-dev
sudo apt install libnss3 libnspr4 libatk1.0-0t64 libatk-bridge2.0-0t64 libatspi2.0-0t64 \
  libcups2t64 libdbus-1-3 libasound2t64 libcairo2 libpango-1.0-0 libexpat1 libudev1 \
  libx11-6 libx11-xcb1 libxcb1 libxcomposite1 libxdamage1 libxext6 libxfixes3 libxrandr2 \
  libxcursor1 libxi6 libxkbcommon0 libxkbcommon-x11-0 libgbm1
```

Install Rust with rustup (the distribution's `rustc` is often too old). Ubuntu 24.04
blocks the user namespaces Chromium's sandbox needs; if pages crash at once, run
`sudo sysctl -w kernel.apparmor_restrict_unprivileged_userns=0`.

Ermine needs a recent stable Rust (edition 2024 with let chains: 1.88 or newer);
`rustup update` gets one.

## Build and install

```sh
git clone https://github.com/dhishumb/ermine.git
cd ermine
git checkout "$(git tag --sort=-v:refname | head -1)"   # the newest release, or stay on main
cargo xtask bundle --release   # builds bundle/Ermine.app (macOS) or bundle/ (Linux)
./scripts/install.sh           # installs it
ermine --version
```

`./scripts/install.sh` runs `cargo xtask bundle --release` itself when you skip that step.
The first build downloads CEF, Chromium as a library (about 200 MB, 1.5 GB unpacked on
Linux), into `target/`. To keep one download across clones and `cargo clean`, set
`CEF_PATH` to a directory; the build then uses (and fills)
`$CEF_PATH/<cef version>/cef_<os>_<arch>`. Keep it set for `cargo xtask bundle` too.

### What gets installed

| Platform | Where | What |
|---|---|---|
| macOS | `/Applications/Ermine.app` (or `~/Applications` if that is not writable) | the app with Chromium inside |
| macOS | `~/.local/bin/ermine`, `~/.local/bin/ermine-cli` | launchers for the terminal |
| Linux | `~/.local/lib/ermine/` | the binary, `libcef.so`, Chromium's resources |
| Linux | `~/.local/bin/ermine`, `~/.local/bin/ermine-cli` | symlinks |
| Linux | `~/.local/share/applications/ermine.desktop` | desktop entry (offers to open http and https links) |
| both | `~/.ermine/` | your home directory, created empty (first install only) |

The script warns when `~/.local/bin` is not on your `PATH` or when another `ermine` comes
first. `./scripts/install.sh --help` prints the options:

| Variable | Effect |
|---|---|
| `SKIP_BUILD=1` | install `bundle/` as it is, without building |
| `ERMINE_BUNDLE=DIR` | install the bundle in `DIR` (an extracted release tarball: `.`) |
| `PREFIX=/usr/local` | launchers in `$PREFIX/bin` (Linux: bundle in `$PREFIX/lib`); default `~/.local` |
| `APP_DIR=~/Applications` | macOS: where `Ermine.app` goes (default `/Applications` when writable, else `~/Applications`; `ERMINE_APP_DIR` is the old name) |
| `SIGN_IDENTITY=NAME` | macOS: the signing identity (default `klugutils-codesign` when this Mac has it, else `ermine-codesign`) |
| `ERMINE_DIR=~/somewhere` | the home directory to create |
| `ERMINE_SKIP_CODESIGN=1` | macOS: leave the bundle unsigned |
| `ERMINE_CODESIGN_CERT=NAME` | macOS: sign with this identity (wins over `SIGN_IDENTITY`) |
| `ERMINE_FORCE=1` | replace the bundle even though that copy of Ermine is running and could not be restarted |
| `ERMINE_NO_RESTART=1` | do not restart a running Ermine: stop instead, as before 1.4 |

### Code signing on macOS

macOS remembers privacy permissions (camera, microphone, the Downloads folder) per code
signature. An unsigned build looks like a new app after every install and asks again. So
the installer signs the bundle with a self-signed identity, `ermine-codesign`, which it
creates in your login keychain on the first install. Creating it asks once for your login
password (to trust the certificate) and needs a logged-in GUI session; over SSH, sign in at
the Mac or use `ERMINE_SKIP_CODESIGN=1`. Later installs reuse it.
`codesign -dv /Applications/Ermine.app 2>&1 | grep Authority` shows the signature.

Its private key is usable by `codesign` only (imported with `-T /usr/bin/codesign`;
`codesign` asks once, "Always Allow"): the Keychain item that holds the store's key
trusts what this identity signs, so no other program may sign with it. An identity an
install before 2.0 made is usable by every program: open Keychain Access, find the
`ermine-codesign` private key, and under Access Control keep only `codesign`.

Before it replaces anything, the installer reads the store's key with the new build
(`ermine store unlock`), and Chromium's cookie key with it: without an Apple team ID macOS
ties each item to each build, so the first read of every new version asks, once per item
(up to two dialogs, "ermine wants to use your confidential information stored in
dev.dhishumb.ermine": the store key `db-key` and the cookie key `cookies`). Choose Always
Allow (it asks for your login password); then Ermine's own start never asks. The upgrade
from 1.x shows none: 2.0 makes both items itself. The browser never shows the store's
dialog: a build the Keychain does not trust yet opens with history and sessions off and
says to run `ermine store unlock` in a terminal.

## Upgrading

Ermine can stay open. The installer first stages the new bundle next to the installed one
(`.Ermine.app.new`) and signs it, then proves the new build reads the store key (above);
`ermine store unlock` also tries a pending migration (a 1.x history) on an encrypted copy
and prints what it will move, e.g. `dry run: history.sqlite (5321 visits, 2210 pages), 2
sessions -> store.db`. If the new build cannot read the key, nothing is replaced and the
running Ermine keeps running. Otherwise, when the installed copy is running on your home
directory, the installer swaps it:

1. it asks the running Ermine (over RPC, with its `ermine-cli`) to save every window to
   the session `_upgrade` and quit, and waits for it to exit (15 s at most);
2. it moves the old bundle aside (`.Ermine.app.prev`) and the new one in;
3. it starts the new version detached from the terminal, which reopens the same windows
   where they were, with their tabs, panes, layouts and current tabs, and deletes
   `_upgrade`;
4. it asks the new Ermine whether its store opened, and reports, e.g. `restarted Ermine
   1.18.2 → 2.0.0 with 2 windows, 9 tabs; its store is open`. If the store did not open
   (or the new Ermine does not answer within 30 s), it quits the new Ermine, puts the old
   bundle back, starts the old version on the same windows and stops with an error. The
   old bundle is deleted once the check passed.

Before a migration moves the plain 1.x files in and deletes them, Ermine keeps them,
encrypted with the store's key, as `~/.ermine/store.db.pre-2.0.0`.

Private tabs are never saved, so they close (the installer says so). Pages reload, so
form input that was not submitted is lost, as with `:restart`. Window positions and sizes
are restored when the running version saved them, which 1.4 and later do; upgrading from
1.3 restores the windows and tabs at default positions. If the running Ermine does not
answer or does not exit in time, the installer kills nothing, replaces nothing and stops
(Chromium starts helper processes from the installed bundle, so it cannot be replaced
under a running browser); its windows are then still saved in `_upgrade`
(`ermine ':session-load --force --delete _upgrade'`). `ERMINE_NO_RESTART=1` gives the old
behaviour: stop when Ermine runs.

```sh
cd ermine
git pull                       # or: git fetch && git checkout vX.Y.Z
./scripts/install.sh --upgrade # build and replace the bundle; ~/.ermine is not touched
ermine --check-config          # names removed or changed in the new version
```

`SKIP_BUILD=1 ./scripts/install.sh --upgrade` installs an existing `bundle/` without
rebuilding. Read the release's `CHANGELOG.md` section, especially its "Upgrading" part.

## A release tarball instead (macOS)

Releases publish a macOS arm64 tarball only; Linux builds from source as above. The
repository is private, so downloads need the GitHub CLI logged in (`gh auth login`):

```sh
VERSION=$(gh release view --repo dhishumb/ermine --json tagName -q .tagName | tr -d v)
TRIPLE=aarch64-apple-darwin
gh release download v$VERSION --repo dhishumb/ermine -p "*$TRIPLE.tar.gz*"
shasum -a 256 -c ermine-$VERSION-$TRIPLE.tar.gz.sha256
tar xzf ermine-$VERSION-$TRIPLE.tar.gz
cd ermine-$VERSION-$TRIPLE
ERMINE_BUNDLE=. ./scripts/install.sh            # or --upgrade
```

## Where your data lives

Everything Ermine keeps is in `~/.klugutils/data/ermine/`, or in `$ERMINE_DIR` if you set
it. (Moving an old `~/.ermine/` there, `install.sh --migrate`, ended with klugutils tag
`last-migrate`: while `~/.ermine/` is a real folder and the new one is missing, every
install mode refuses, changing nothing, and says `ermine: moving files from the old folder
ended with klugutils tag last-migrate. Check out that tag, run ./klug update there, then
come back to main.`) In it: `config.toml`
and `autoconfig.toml`, `bookmarks.toml`, `quickmarks`, `store.db` (history and sessions,
encrypted; the key is in your keychain), `userscripts/`, `greasemonkey/`, `ermine.log`, and
Chromium's profile (cookies, storage, cache) under `cache/`. It is not XDG. Upgrades never
touch it, except that 2.0's first start moves a plain `history.sqlite` and `sessions/`
into `store.db`. To take it to another Mac, see
[SECURITY.md](SECURITY.md#moving-to-a-new-mac).

## Uninstalling

macOS:

```sh
rm -rf /Applications/Ermine.app ~/.local/bin/ermine ~/.local/bin/ermine-cli
security delete-identity -c ermine-codesign   # the signing identity, if you want it gone
security delete-generic-password -s dev.dhishumb.ermine -a db-key   # the store's key
```

Linux:

```sh
rm -rf ~/.local/lib/ermine ~/.local/bin/ermine ~/.local/bin/ermine-cli \
  ~/.local/share/applications/ermine.desktop
```

`rm -rf ~/.ermine` removes your settings, bookmarks, history and profile too.
