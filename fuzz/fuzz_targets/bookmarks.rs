//! `bookmarks.toml` and `quickmarks`, the two files Ermine reads back on every start, plus
//! the folder operations of the `ermine://bookmarks` page on what was read.
//!
//! Invariants: nothing panics; what Ermine writes it reads back unchanged (after the one
//! normalisation of `added` dates on the first write); every bookmark's folder is listed.

#![no_main]

use ermine_core::urlmarks::{Bookmarks, Quickmarks};
use libfuzzer_sys::fuzz_target;

fn check_folders(b: &Bookmarks, what: &str) {
    let folders: std::collections::HashSet<&String> = b.folders().iter().collect();
    for m in b.iter() {
        assert!(
            m.folder.is_empty() || folders.contains(&m.folder),
            "{what}: {:?} is in unlisted folder {:?}",
            m.url,
            m.folder
        );
    }
}

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };

    let (q, _) = Quickmarks::parse(text);
    let (q2, errors) = Quickmarks::parse(&q.to_text());
    assert!(
        errors.is_empty(),
        "quickmarks written then refused: {errors:?}"
    );
    assert_eq!(q, q2);

    let Ok((b, _)) = Bookmarks::from_toml(text) else {
        return;
    };
    check_folders(&b, "read");
    let (b2, warnings) =
        Bookmarks::from_toml(&b.to_toml()).expect("bookmarks.toml written then refused");
    assert!(warnings.is_empty(), "written then warned: {warnings:?}");
    let strip = |b: &Bookmarks| {
        b.iter()
            .map(|m| (m.url.clone(), m.title.clone(), m.folder.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(strip(&b), strip(&b2));
    assert_eq!(b.folders(), b2.folders());
    let (b3, _) = Bookmarks::from_toml(&b2.to_toml()).expect("second write refused");
    assert_eq!(b2, b3);

    // The page's operations, with names taken from the input itself.
    let names: Vec<String> = text.lines().rev().take(3).map(str::to_string).collect();
    let mut m = b2;
    let folders: Vec<String> = m.folders().to_vec();
    let urls: Vec<String> = m.iter().map(|x| x.url.clone()).collect();
    for (i, name) in names.iter().enumerate() {
        if let Some(f) = folders.get(i) {
            let _ = m.rename_folder(f, name);
            check_folders(&m, "rename_folder");
            let _ = m.delete_folder(name);
            check_folders(&m, "delete_folder");
        }
        if let Some(u) = urls.get(i) {
            let _ = m.move_to(u, name);
            check_folders(&m, "move_to");
        }
        let _ = m.add(name, name, name, "", true);
        check_folders(&m, "add");
        let _ = m.count_in(name);
        let _ = m.subfolders(name).count();
    }
    let (again, _) = Bookmarks::from_toml(&m.to_toml()).expect("edited bookmarks refused");
    assert_eq!(strip(&again), strip(&m));
});
