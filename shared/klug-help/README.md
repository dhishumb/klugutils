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

## The drill-down (every product, modelled on Kludge)

1. **Level 0, the hint**: one line that never wraps, ending in the help
   key (`? keys`). `one_line(entries, width, tail, page)` lays `key word`
   entries out two spaces apart; what does not fit goes to further pages
   (`... 1/3` before the tail, a key such as Tab advances `page`), never
   cut; an entry too wide for any page is listed in `dropped`. Products
   with prefix keys show their topics: `topic_line(help, &[(key, topic)],
   ...)` (`p panes  t tabs  ? keys`).
2. **Level 1, topics**: `Help::topics(here)`: `Here: <place>` first, then
   `Type`, `Shared` and the product's groups in table order (a product row
   with no group is under `other`; `topic_of(row)`).
3. **Level 2, a topic's keys**: `Help::topic_rows(topic)`, or as a line,
   `keys_line(help, topic, words, ...)` (each row's word is `words[i]`, or
   `short_word(what)`: the clause before `(`/`,`/`;`/`:`, `a an the to`
   left out, its first two words).
4. **The full help**: `HelpNav` (embed it in the help view): opens on
   Here; `next_topic` / `prev_topic` wrap and clear the filter, `down` /
   `up` / `page_down` / `page_up` / `first` / `last` stop at the ends,
   `type_char` / `type_str` / `backspace` filter across every topic (hits
   name their topic), `clear_or_close()` is `Cleared` then `Closed`;
   `visible(&help)` is what to draw.
5. **Export**: each product prints the same table as `<product> keys
   [--json|--tsv] [query]` (the query through `Help::filter`):
   `Help::to_json(product)` is `{"schema":1,"product":"...","keys":[{"keys",
   "what","topic","section":"type|shared|product"}]}`, `Help::to_tsv()` a
   `keys what topic section` header and one line per row.

No key strings are written by hand in a footer: every line comes from the
product's key table.

No dependencies. Use it from a product as
`klug-help = { path = "../../shared/klug-help" }` (adjust for a nested
crate). Gates, from this folder: `cargo fmt --check`,
`cargo clippy --all-targets --offline -- -D warnings`, `cargo test --offline`.
