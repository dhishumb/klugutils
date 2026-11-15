//! JSON helpers: the order-preserving pretty printer (body editor `=` /
//! `:w`, the response view), syntax-error positions and tree-free path
//! lookups (the `.` filter, asserts). They live in `kludge_buffer::json`
//! now, shared with the Cloud tab's detail viewer; this module keeps the
//! old paths (`crate::json::pretty`, ...) working.

pub(crate) use kludge_buffer::json::{Index, error_at, pretty, value_range};
