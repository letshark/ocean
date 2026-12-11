//! The codes `ocean.toml` can set, locked in `fixtures/codes.txt`: Mago's
//! analyzer and linter codes of the pinned version, and Ocean's lints. A
//! Mago upgrade that adds, removes or renames a code fails here, so the
//! change is seen; a rename gets a line in `levels::RENAMED`, so a
//! configuration naming the old code is told the new one.

use ocean_analyzer::levels::{RENAMED, known_codes};

#[test]
fn the_known_codes_are_the_locked_list() {
    let locked: Vec<&str> = include_str!("fixtures/codes.txt").lines().collect();
    let known = known_codes();
    let added: Vec<&&str> = known.iter().filter(|code| !locked.contains(code)).collect();
    let removed: Vec<&&str> = locked.iter().filter(|code| !known.contains(code)).collect();
    assert!(
        added.is_empty() && removed.is_empty(),
        "added: {added:?}\nremoved: {removed:?}\nthe list now ({} codes):\n{}",
        known.len(),
        known.join("\n")
    );
}

#[test]
fn a_rename_leads_from_an_unknown_code_to_a_known_one() {
    let known = known_codes();
    for (old, new) in RENAMED {
        assert!(!known.contains(old), "{old} is known again");
        assert!(known.contains(new), "{new} is not known");
    }
}
