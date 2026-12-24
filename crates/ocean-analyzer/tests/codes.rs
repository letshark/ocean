//! The codes `ocean.toml` meets, locked: in `fixtures/codes.txt` what the
//! checks can report (Mago's analyzer codes, the linter rules Ocean runs,
//! Ocean's lints), in `fixtures/codes-not-run.txt` the linter rules that
//! do not run in Ocean. A Mago upgrade that adds, removes, renames, or
//! switches on or off a code fails here, so the change is seen; a rename
//! gets a line in `levels::RENAMED`, so a configuration naming the old
//! code is told the new one.

use ocean_analyzer::levels::{RENAMED, known_codes, not_run_codes, switched_off};

fn compare(locked: &str, now: &[&str], file: &str) {
    let locked: Vec<&str> = locked.lines().collect();
    let added: Vec<&&str> = now.iter().filter(|code| !locked.contains(code)).collect();
    let removed: Vec<&&str> = locked.iter().filter(|code| !now.contains(code)).collect();
    assert!(
        added.is_empty() && removed.is_empty(),
        "{file}: added: {added:?}\nremoved: {removed:?}\nthe list now ({} codes):\n{}",
        now.len(),
        now.join("\n")
    );
}

#[test]
fn the_reported_codes_are_the_locked_list() {
    compare(
        include_str!("fixtures/codes.txt"),
        &known_codes(),
        "codes.txt",
    );
}

#[test]
fn the_rules_that_do_not_run_are_the_locked_list() {
    compare(
        include_str!("fixtures/codes-not-run.txt"),
        &not_run_codes(),
        "codes-not-run.txt",
    );
    for code in switched_off() {
        assert!(not_run_codes().contains(code), "{code} runs");
    }
}

#[test]
fn a_rename_leads_from_an_unknown_code_to_a_known_one() {
    let known = known_codes();
    for (old, new) in RENAMED {
        assert!(!known.contains(old), "{old} is known again");
        assert!(known.contains(new), "{new} is not known");
    }
}
