use std::path::PathBuf;

use super::*;

fn installed(names: &'static [&'static str]) -> impl Fn(&str) -> Option<PathBuf> {
    move |name| names.contains(&name).then(|| PathBuf::from("/usr/bin").join(name))
}

#[cfg(not(target_os = "macos"))]
#[test]
fn packages_rule_names_only_the_installed_package_managers() {
    let rule = rule("krabb", Elevation::Packages, installed(&["apt-get", "apt"])).unwrap().unwrap();

    assert!(
        rule.ends_with("krabb ALL=(root) NOPASSWD: /usr/bin/apt-get, /usr/bin/apt\n"),
        "{rule}"
    );

    assert!(rule.contains("Krabb asks before each admin command unless an Always allow rule"));
}

#[cfg(not(target_os = "macos"))]
#[test]
fn services_rule_adds_only_starting_stopping_and_restarting() {
    let rule =
        rule("krabb", Elevation::Services, installed(&["dnf", "systemctl"])).unwrap().unwrap();

    assert!(
        rule.ends_with(
            "NOPASSWD: /usr/bin/dnf, /usr/bin/systemctl start *, /usr/bin/systemctl stop *, \
             /usr/bin/systemctl restart *\n"
        ),
        "{rule}"
    );
}

#[cfg(target_os = "macos")]
#[test]
fn macos_rules_name_only_roots_helper() {
    let written = rule("krabb", Elevation::Services, installed(&["launchctl"])).unwrap().unwrap();

    assert!(
        written.ends_with(
            "krabb ALL=(root) NOPASSWD: \
             /Library/PrivilegedHelperTools/it.airscript.krabb.elevate --krabb-sudo\n"
        ),
        "{written}"
    );

    assert_eq!(rule("krabb", Elevation::None, installed(&[])).unwrap(), None);
}

#[cfg(not(target_os = "macos"))]
#[test]
fn full_rule_allows_any_command() {
    let rule = rule("krabb", Elevation::Full, installed(&[])).unwrap().unwrap();

    assert!(rule.ends_with("krabb ALL=(ALL) NOPASSWD: ALL\n"), "{rule}");
}

#[cfg(not(target_os = "macos"))]
#[test]
fn no_rule_without_a_level_or_a_program() {
    assert_eq!(rule("krabb", Elevation::None, installed(PACKAGES)).unwrap(), None);
    assert_eq!(rule("krabb", Elevation::Packages, installed(&[])).unwrap(), None);
}

#[test]
fn user_names_that_could_change_the_rule_are_refused() {
    for user in ["", "ALL", "root ALL=(ALL) NOPASSWD: ALL\nx", "%admin", "a b", "1user"] {
        assert!(rule(user, Elevation::Full, installed(&[])).is_err(), "{user:?}");
    }

    assert!(rule("_krabb-2", Elevation::Full, installed(&[])).is_ok());
}

#[test]
fn listing_counts_only_rules_without_a_password() {
    assert!(listed("User krabb may run:\n    (root) NOPASSWD: /usr/bin/apt\n"));
    assert!(!listed("User krabb may run:\n    (ALL : ALL) ALL\n"));
}
