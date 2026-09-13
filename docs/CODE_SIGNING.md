# Code Signing for TCC Grant Persistence

macOS's privacy framework (TCC — Transparency, Consent, and Control)
gates access to protected folders (Documents, Downloads, Desktop,
iCloud Drive, Library/Containers, removable volumes, etc.) behind a
per-app consent dialog. The grant is keyed to the **code-signing
identity** of the app that asked.

Plyterm.app and the three plyterm binaries are unsigned by default. Every
`./scripts/install.sh` produces fresh binaries with a fresh cdhash,
which TCC sees as a brand-new app — so the previously-granted access
no longer applies, and macOS re-prompts. Result: every `ls
~/Documents`, `cd ~/Downloads`, or `yazi`-into-a-protected-folder
flashes the same consent dialog as if it were the first time.

The fix is a **stable self-signed code-signing identity**. Once that
cert exists in your login keychain, `install.sh` and `macapp.sh`
pick it up automatically and sign the binaries + bundle. TCC keys
the grant to the cert's identity (which never changes), so the
prompt fires once per protected location and stays granted across
every future rebuild.

Cost: free. Time: ~1 minute, one time.

---

## 1. The cert is auto-created on first install

`./scripts/install.sh` creates the `ply-codesign` self-signed cert
on first run if it doesn't already exist:

- Generates a 2048-bit RSA keypair via `openssl req -x509`.
- Bundles it into PKCS#12 and imports it into your **login
  keychain** via `security import`.
- Marks it as trusted for code-signing via
  `security add-trusted-cert -r trustRoot -p codeSign`.

macOS may pop a one-time auth prompt for the trust step — accept
it. After that, every subsequent install signs silently. The cert
lives in your login keychain forever (or until you delete it).
Nothing leaves your machine.

### Skip the auto-create / signing entirely

```sh
PLY_SKIP_CODESIGN=1 ./scripts/install.sh
```

You'll get an unsigned install and TCC will re-prompt on every
rebuild — plyterm still works, you just trade a one-time auth prompt
for a permanent series of TCC dialogs.

### Manual creation (Keychain Access UI)

If you'd rather create the cert yourself (e.g. you don't trust
the openssl + `security` dance, or you want different cert
attributes), use Keychain Access:

1. Open **Keychain Access** (Spotlight → "Keychain Access").
2. Menu: **Keychain Access → Certificate Assistant → Create a
   Certificate…**
3. Fill in:
   - **Name:** `ply-codesign`
   - **Identity Type:** *Self Signed Root*
   - **Certificate Type:** *Code Signing*
4. Click **Create**, then **Continue**, then **Done**.

`install.sh` will detect the existing cert and skip the
auto-create step.

### Override the cert name (optional)

If you already use a different name for code-signing or want to
keep multiple identities, set `PLY_CODESIGN_CERT`:

```sh
export PLY_CODESIGN_CERT="my-custom-name"
./scripts/install.sh --upgrade
```

Both install.sh and macapp.sh honor this env var.

---

## 2. Verify it's wired up

After the cert exists, re-run the installer:

```sh
./scripts/install.sh --upgrade
```

Look for these lines in the output:

```
▸ signing binaries with 'ply-codesign' (TCC grants will persist)…
✓ signed binaries with 'ply-codesign'
…
✓ signed Plyterm.app with 'ply-codesign'
```

If you see "no 'ply-codesign' code-signing identity in your login
keychain" instead, the cert wasn't created or has a different name.
Double-check step 1.

Inspect the signature directly:

```sh
codesign -dv ~/.local/bin/ply 2>&1 | head -5
# Should show: Authority=ply-codesign  (along with format/cdhash)

codesign -dv /Applications/Plyterm.app 2>&1 | head -5
# Same Authority line
```

---

## 3. Grant TCC once

The first time a signed plyterm asks for access to a protected folder,
macOS still prompts. Accept it. The grant now persists.

If you'd rather grant blanket access without the per-folder
prompts, add Plyterm.app to **System Settings → Privacy & Security →
Full Disk Access** once. With a stable signature, the entry survives
rebuilds — without one, you'd have to re-add it after every install.

---

## What this is NOT

- **Notarized**: not run through Apple's notarization service.
  That's a separate (paid) Apple Developer ID workflow. Without
  notarization, macOS Gatekeeper still warns on first launch of a
  freshly-downloaded `.app` from another machine. This setup only
  helps with TCC re-prompts on the *same* machine where the cert
  lives.
- **Trusted by Gatekeeper**: a self-signed cert isn't in Apple's
  trust chain. Other users on other machines would see the
  Gatekeeper dialog. This is local-developer-only signing.
- **A substitute for sandboxing or hardened runtime**: plyterm uses
  `--force --sign` (and `--deep` on the bundle) with no entitlements
  file. Adequate for TCC persistence; not adequate if you ever
  want to ship Plyterm.app via the Mac App Store.

## Troubleshooting

- **"codesign failed" warnings during install**: usually means the
  cert was created but isn't marked as trusted for code signing.
  Open Keychain Access, find the `ply-codesign` cert, double-click
  it, expand **Trust**, and set "Code Signing" to "Always Trust".
- **TCC still re-prompts after signing**: macOS sometimes caches
  the old (unsigned) identity. Try `tccutil reset All com.dhishumb.plyterm`
  to clear plyterm's TCC grants, then re-trigger the prompt.
- **Different cert names**: `security find-identity -p codesigning -v`
  lists every code-signing identity in your login keychain. If you
  used a different name in Keychain Access, set
  `PLY_CODESIGN_CERT=<that-name>` before running install.sh.
