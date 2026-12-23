//! The order the user gives to the folders of the list. Folders exist only as the name each entry
//! carries; here is just how they are arranged.

use std::collections::BTreeSet;

/// The folders in the user's order; those never arranged go at the end, by name. Entries without
/// a folder (an empty name) are left out.
pub fn ordered<'a>(names: impl IntoIterator<Item = &'a str>, order: &[String]) -> Vec<&'a str> {
    let names: BTreeSet<&str> = names.into_iter().filter(|n| !n.is_empty()).collect();
    let mut names: Vec<&str> = names.into_iter().collect();
    names.sort_by_key(|n| order.iter().position(|o| o == n).unwrap_or(usize::MAX));
    names
}

/// Puts `name` before or after `target`. `all` are the folders there are, as they are shown.
/// Says whether anything changed.
pub fn place(
    order: &mut Vec<String>,
    all: &[String],
    name: &str,
    target: &str,
    after: bool,
) -> bool {
    if name == target || !all.iter().any(|f| f == name) {
        return false;
    }
    let mut next: Vec<String> = all.iter().filter(|f| *f != name).cloned().collect();
    let Some(to) = next.iter().position(|f| f == target) else {
        return false;
    };
    next.insert(to + usize::from(after), name.to_owned());
    if next == all {
        return false;
    }
    *order = next;
    true
}

/// A folder has a new name: it keeps its place.
pub fn rename(order: &mut [String], from: &str, to: &str) {
    if let Some(name) = order.iter_mut().find(|f| *f == from) {
        to.clone_into(name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owned(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| (*n).to_owned()).collect()
    }

    #[test]
    fn new_folders_go_at_the_end_by_name() {
        let order = owned(&["work", "gone", "home"]);
        let names = ["zoo", "home", "", "art", "work", "home"];
        assert_eq!(ordered(names, &order), ["work", "home", "art", "zoo"]);
        assert_eq!(ordered(names, &[]), ["art", "home", "work", "zoo"]);
    }

    #[test]
    fn a_folder_goes_before_or_after_another() {
        let all = owned(&["a", "b", "c"]);
        let mut order = Vec::new();
        assert!(place(&mut order, &all, "c", "a", false));
        assert_eq!(order, ["c", "a", "b"]);
        let all = order.clone();
        assert!(place(&mut order, &all, "c", "a", true));
        assert_eq!(order, ["a", "c", "b"]);
        // Where it already was, or next to nothing.
        let all = order.clone();
        assert!(!place(&mut order, &all, "c", "a", true));
        assert!(!place(&mut order, &all, "c", "c", true));
        assert!(!place(&mut order, &all, "c", "x", true));
        assert!(!place(&mut order, &all, "x", "a", true));
        assert_eq!(order, ["a", "c", "b"]);
    }

    #[test]
    fn a_renamed_folder_keeps_its_place() {
        let mut order = owned(&["b", "a"]);
        rename(&mut order, "b", "z");
        rename(&mut order, "x", "y");
        assert_eq!(ordered(["a", "z"], &order), ["z", "a"]);
    }
}
