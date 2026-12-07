# klug-help

The one layout every klugutils product's key help follows
([docs/plans/help-across-products.md](../../docs/plans/help-across-products.md)).
A product builds a `Help` from its own binding and command tables when the
help opens, so the help cannot drift from the keys.

- `Section::ORDER`: **Type** (palettes, command lines, searches) first, then
  **Shared keys (leader: X)**, then **<Product> keys**, grouped by mode or
  screen. Rows come out in that order whatever order they were added in.
- `Common`: the keys every product has, worded once here (`this help (type
  to filter)`, `focus <noun> left / down / up / right`, `go to <noun>
  1-9`, ...). Only the leader differs between products.
- `join_keys` folds `alt+h`, `alt+j`, ... into `alt+h/j/k/l` and a digit run
  into `alt+1-9`; `expand_keys` reads a fold back, and `Help::covers(key)`
  is what a product's test asks of every binding in its table.
- `Help::filter(query)`: rows whose section title, group, keys or text hold
  every word typed, any case.
- `Help::lines()` / `Help::render(width)`: the laid-out help and its
  plain-text picture.

No dependencies. Use it from a product as
`klug-help = { path = "../../shared/klug-help" }` (adjust for a nested
crate). Gates, from this folder: `cargo fmt --check`,
`cargo clippy --all-targets --offline -- -D warnings`, `cargo test --offline`.
