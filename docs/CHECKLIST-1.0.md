# Before 1.0.0

The gates for 1.0.0 that only you can close: they need the work Mac, your keyboard, your
password or a day of real use. Everything else (the interface audit, the tests, the smoke
test on Linux) runs without you. 1.0.0 removes the deprecated names and promises the rest
of `docs/INTERFACES.md`, so each item below is something that would be expensive to find
broken after that.

Tick an item when it passed; when it did not, write down what you saw next to it.

- [ ] **Entra sign-in at work.** Corporate SSO is why Ermine exists, and the device
  sign-in could only be tested against Microsoft's endpoints from here, not against a
  managed Mac. On the work Mac, open a site that signs in through
  `login.microsoftonline.com` (Outlook, Teams, SharePoint), then open `ermine://sso`.
  *Passed:* the attempt for `login.microsoftonline.com` says *headers attached* and the
  site opened without asking for a password or failing Conditional Access. Anything else
  (*no SSO extension registered*, an *extension error* code): `docs/SSO.md` says what to
  hand IT.

- [ ] **A signed install.** Unsigned bundles get a new identity on every upgrade, so
  macOS forgets the camera, microphone and Downloads grants each time. Creating the
  `ermine-codesign` identity asks for your login password, which no script can type. In a
  terminal, from the source tree: `./scripts/install.sh --upgrade` (without
  `ERMINE_SKIP_CODESIGN`), and enter the password once when asked. Then
  `codesign -dv /Applications/Ermine.app 2>&1 | grep Authority`.
  *Passed:* it prints `Authority=ermine-codesign`, and after granting the camera or
  microphone to a site and the Downloads folder, the next `./scripts/install.sh --upgrade`
  does not ask for them again.

- [ ] **Your config on the work Mac.** 1.0.0 removes the deprecated setting and command
  names, and the work config is the one this repository has never seen. Run
  `ermine --check-config` there (`~/.local/bin/ermine` or
  `/Applications/Ermine.app/Contents/MacOS/ermine`). *Passed:* it ends in `no problems`
  and exits 0. Otherwise fix each line it lists (each says what to write instead) and run
  it again.

- [ ] **A day on panes.** The pane model is new in 0.28 and 1.0.0 freezes its commands
  and keys. Use panes for a working day: the ⌘ table (`⌘d` new pane, `⌘hjkl` focus, `⌘w`
  close a pane, `⌘x` a tab, `⌘⏎` promote, `⌘←`/`⌘→` ratio), `⌘p b` break a pane out,
  `⌘p m` move it into another tab, `:tab-merge`, `⌘z` zoom and back, and a restart
  (`:restart`, or quit with `auto_save.session`) with several panes open. *Passed:*
  nothing surprised you, and the session came back with the same panes in the same tabs.
  Note any chord that did something else.

- [ ] **The work sites.** Some links said "not found" after `f`, and menus swallowed `f`;
  0.27 fixed what test pages copying those component libraries showed, not the sites
  themselves. With 0.27 or later, go back to those pages: follow the links with `f` and
  `F`, open the menus and press `f`, and `gI` into a dropdown's search box. *Passed:* every
  link opens the page a mouse click opens, and `f` labels the open menu. If one still
  fails, note the site, the page and the keys you pressed.

- [ ] **Bookmarks.** Moving the bookmarks over is what makes Ermine the everyday
  browser. Run `:bookmark-import chrome`. If macOS refuses access to Chrome's profile,
  export from `chrome://bookmarks` (⋮ → Export bookmarks) and run
  `:bookmark-import firefox-html ~/Downloads/bookmarks_<date>.html`. *Passed:*
  `ermine://bookmarks` shows Chrome's folders with their bookmarks.

- [ ] **CI on GitHub is green.** The Linux job proves the headless build and the smoke
  test outside megabox, and it only runs once the pushes reach GitHub.
  `gh run list --repo dhishumb/ermine --limit 5`. *Passed:* the newest run on `main` says
  `completed success` for every job.
