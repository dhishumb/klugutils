# Code signing for the Accessibility grant

macOS keys the Accessibility permission to the **code-signing identity**
of the process that asked. An unsigned (ad-hoc) binary has a new identity
every time it is built, so after every `./scripts/install.sh` macOS would
treat `tatamid` as a new app: the checkbox in System Settings → Privacy &
Security → Accessibility stays ticked but no longer applies, the daemon
runs but manages nothing, and you re-tick it after each upgrade.

The fix is a **stable self-signed identity** in your login keychain. Once
it exists, every install signs `tatamid` and `tatami` with it, the grant
is keyed to that identity, and it survives rebuilds. Same mechanism as
plyterm's `ply-codesign`.

From 1.10.0 on macOS the two are signed inside `Tatami.app`: the CLI as
`com.vgupta.tatami.cli`, then the app as `com.vgupta.tatami` (its bundle
id), and `codesign --verify --strict` must pass before the app replaces
the installed one. macOS keeps a bare binary's grant by its path, and
`tccutil reset` cannot clear that row when it goes stale; an app's is
kept by its bundle id, which `tccutil reset Accessibility
com.vgupta.tatami` (or `klug privacy fix tatami`) clears. Moving from the
bare binary to the app costs one grant per Mac.

Cost: free. Time: one password prompt, once.

## The identity is created on the first install

`./scripts/install.sh` creates `tatami-codesign` if it is not there:

- a 2048-bit RSA key and self-signed certificate via `openssl req -x509`,
  with the extension shape Apple's keychain accepts for code signing
  (non-critical `keyUsage = digitalSignature`, `extendedKeyUsage =
  codeSigning`, `basicConstraints = CA:FALSE`);
- bundled as PKCS#12 and imported into the login keychain with
  `security import -T /usr/bin/codesign`: codesign is the only program
  that may use the key, and it asks once, on the first signing (answer
  "Always Allow"). Before 1.3.3 the import added `-A`, which lets every
  app use the key without asking; see "Narrowing an older key" below;
- trusted for code signing with `security add-trusted-cert -r trustRoot
  -p codeSign` in the user domain. This is the step that prompts for your
  password (or Touch ID). Accept it.

Then `codesign --force --sign tatami-codesign --identifier
com.vgupta.tatami` on both binaries. The identifier is also the bundle id
embedded in `tatamid` (`crates/tatamid/Info.plist`), so the Accessibility
list shows "tatamid" rather than a path.

After the first signed install macOS asks for Accessibility once more,
because the identity changed from ad-hoc to yours. That is the last time.

## Opting out

```sh
TATAMI_SKIP_CODESIGN=1 ./scripts/install.sh
```

Unsigned install; Accessibility re-prompts after every rebuild. Fine for
a quick try, tedious for daily use.

## Using your own identity

```sh
TATAMI_CODESIGN_CERT="Developer ID Application: You" ./scripts/install.sh
```

Any identity `security find-identity -p codesigning -v` lists. The
installer never auto-creates a cert with a name other than
`tatami-codesign`.

With no `TATAMI_CODESIGN_CERT`, the identity is `SIGN_IDENTITY` when
set, else klugutils' shared `klugutils-codesign` when the Mac has it
(`klug identity create`), else `tatami-codesign`. Moving from one
identity to another makes macOS forget the Accessibility grant once
(it belongs to the signature); the installer says so, and Tatami
(tatamid before 1.10.0) has to be switched on again. `KLUG_SCRATCH=1` (scratch-HOME tests) signs ad hoc
and never touches the keychain.

## Checking

```sh
security find-identity -p codesigning -v | grep tatami-codesign
codesign -dv ~/.local/bin/tatamid 2>&1 | grep -E 'Identifier|Format|Authority'   # 1.10.0: the app (Format=app bundle)
tatami ping                       # "trusted": true
```

## Troubleshooting

- **`codesign` says "no identity found"** right after creation: the trust
  step was declined or failed. Re-run the installer; it retries the
  trust step without recreating the key.
- **Accessibility is ticked but `tatami ping` says `trusted: false`.**
  The ticked entry belongs to an older identity. Remove `tatamid` from
  the list, run `tatami service restart`, and tick the new prompt.
- **The daemon started from a terminal is trusted, the launchd one is
  not.** From a terminal the grant is attributed to the terminal app.
  The launchd agent runs the binary directly and needs its own entry.
- **Narrowing an older key:** an identity made before 1.3.3 lets any
  app sign with it, and whatever it signs gets tatami's Accessibility
  grant. Keep the certificate (the grant is tied to it) and narrow the
  key once: Keychain Access → login → Keys → the `tatami-codesign`
  private key → Get Info → Access Control → "Confirm before allowing
  access", with only `codesign` in the list → Save Changes. The installer
  cannot tell an old key from a narrowed one without dumping the whole
  keychain, so it does not try.
- **Starting over:** `security delete-identity -c tatami-codesign`, then
  `./scripts/install.sh` creates it again (and macOS prompts for
  Accessibility again, once).

Nothing here leaves your machine; the certificate is self-signed and
lives only in your login keychain.
