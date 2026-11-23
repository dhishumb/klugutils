# Test fixtures

## vault-1.2.0.yoink

A Yoink 1.2.0 vault, written by 1.2.0's own `yoink_core::vault::save`
(the code at klugutils commit cca88f8, `products/yoink` v1.2.0), under the
test master password `fixture-password-1` at 1.2.0's Argon2id costs
(64 MiB, 3 passes, 1 lane). It is test data only: nobody uses this
password for anything.

What it holds (`src/migrate.rs` tests check every field):

| id | category | title | fields |
|---|---|---|---|
| `11111111-…` | Login | github | username `pat`, password `s3cret-test`, url `https://github.com`, tags `work`, `code` |
| `22222222-…` | CreditCard | amex | holder `Pat Example`, number `3782 822463 10005` (Amex's public test number), expiry `12/29`, cvv `1234` |
| `33333333-…` | SecureNote | wifi | notes `home: hunter2`, tags `home` |

Settings: idle lock 600 s, clipboard clear 20 s, no custom categories.
Timestamps are fixed (2025-11-23, with nanoseconds) so the migration's
field-by-field check covers them.

Made with this program, added as `examples/make_fixture.rs` to an
extracted copy of the 1.2.0 `yoink-core` and run once:

    cargo run --release --example make_fixture -p yoink-core -- vault-1.2.0.yoink

(the program is `make_fixture.rs.txt` beside this file; `.txt` so cargo does not build it).

## recovery.pub

An age X25519 recipient nobody holds the secret half of (Issei's test
fixture, copied). `.cargo/config.toml` points `DHISHUMB_RECOVERY_PUB` at it
under cargo, so no test reads the user's real `recovery.pub`.
