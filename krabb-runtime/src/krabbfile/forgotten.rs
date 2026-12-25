//! Remembers the approvals that imports forgot or somebody removed, so no Krabbfile brings them
//! back.

use super::plan::holds;
use super::*;

const FILE: &str = "data/forgotten-approvals.json";

/// How many are remembered, and how many bytes they may take. The oldest go first, and Krabb still
/// asks before it does what one of them allowed.
const LIMIT: usize = 500;
const BYTES: usize = 1024 * 1024;

type Error = Box<dyn std::error::Error + Send + Sync>;

/// An approval that is gone, and whether somebody removed it, which no undo takes back.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct Gone {
    rule: Rule,
    removed: bool,
}

pub(super) fn load(root: &Path) -> Result<Vec<Rule>, Error> {
    Ok(entries(root)?.into_iter().map(|gone| gone.rule).collect())
}

/// The approvals that somebody removed.
pub(super) fn by_people(root: &Path) -> Result<Vec<Rule>, Error> {
    let removed = entries(root)?.into_iter().filter(|gone| gone.removed);

    Ok(removed.map(|gone| gone.rule).collect())
}

fn entries(root: &Path) -> Result<Vec<Gone>, Error> {
    let path = root.join(FILE);

    let Some(bytes) = krabb_file::load(&path, LOCK_LIMIT)? else {
        return Ok(Vec::new());
    };

    serde_json::from_slice(&bytes).map_err(|_| {
        format!(
            "The list of forgotten approvals is unreadable: {}\nFix it, or remove it to let a \
             Krabbfile bring them back.",
            path.display()
        )
        .into()
    })
}

/// Those of RULES that are not remembered yet, by their ID.
pub(super) fn unknown(root: &Path, rules: &[Rule]) -> Result<Vec<String>, Error> {
    let known = load(root)?;

    Ok(rules.iter().filter(|rule| !holds(&known, rule)).map(|rule| rule.id.clone()).collect())
}

/// Remembers RULES as the newest.
pub(super) fn remember(root: &Path, rules: &[Rule]) -> Result<(), Error> {
    change(root, |known| {
        for rule in rules {
            if !known.iter().any(|gone| same(&gone.rule, rule)) {
                known.push(Gone { rule: rule.clone(), removed: false });
            }
        }
    })
}

/// Remembers that somebody removed RULE.
pub(crate) fn removed(root: &Path, rule: Rule) -> Result<(), Error> {
    change(root, |known| {
        known.retain(|gone| !same(&gone.rule, &rule));
        known.push(Gone { rule, removed: true });
    })
}

/// Forgets again what an import that is undone had remembered.
pub(super) fn take_back(root: &Path, ids: &[String]) -> Result<(), Error> {
    change(root, |known| known.retain(|gone| gone.removed || !ids.contains(&gone.rule.id)))
}

/// Notes that somebody allowed RULE again, so a Krabbfile may bring it from now on.
pub(crate) fn allowed_again(root: &Path, rule: &Rule) -> Result<(), Error> {
    change(root, |known| known.retain(|gone| !same(&gone.rule, rule)))
}

/// Drops the RULES in force, which somebody may have written into the settings again.
pub(super) fn in_force(root: &Path, rules: &[Rule]) -> Result<(), Error> {
    change(root, |known| known.retain(|gone| !holds(rules, &gone.rule)))
}

fn same(one: &Rule, other: &Rule) -> bool {
    holds(std::slice::from_ref(one), other)
}

fn change(root: &Path, change: impl FnOnce(&mut Vec<Gone>)) -> Result<(), Error> {
    // The daemon and an import may change the list at the same time.
    let _lock = metadata_lock(root)?;
    let before = entries(root)?;
    let mut rules = before.clone();

    change(&mut rules);
    bound(&mut rules)?;

    if rules == before {
        return Ok(());
    }

    let path = root.join(FILE);

    if rules.is_empty() {
        krabb_migrations::recovery::remove(&path)?;
    } else {
        krabb_file::save(path, serde_json::to_vec_pretty(&rules)?)?;
    }

    Ok(())
}

fn bound(rules: &mut Vec<Gone>) -> Result<(), Error> {
    let mut bytes = 0;
    let mut kept = 0;

    for rule in rules.iter().rev().take(LIMIT) {
        bytes += serde_json::to_vec_pretty(rule)?.len();

        if bytes > BYTES {
            break;
        }

        kept += 1;
    }

    rules.drain(..rules.len() - kept);

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(command: String) -> Rule {
        let args = serde_json::json!({"command": command});

        Rule::new("tui", "shell_run", &args, crate::access::Role::Owner).unwrap()
    }

    #[test]
    fn the_list_stays_small_and_loses_the_oldest_first() {
        let root = crate::tests::test_root("forgotten-bound");

        std::fs::create_dir_all(root.join("data")).unwrap();

        let rules = (0..LIMIT + 3).map(|n| rule(format!("cargo {n}"))).collect::<Vec<_>>();

        remember(&root, &rules).unwrap();

        assert_eq!(load(&root).unwrap(), rules[3..]);

        let long =
            (0..LIMIT).map(|n| rule(format!("{n} {}", "x".repeat(4000)))).collect::<Vec<_>>();

        remember(&root, &long).unwrap();

        let kept = load(&root).unwrap();
        let size = std::fs::metadata(root.join(FILE)).unwrap().len();

        assert!(kept.len() > 200 && size <= BYTES as u64 + BYTES as u64 / 100, "{size}");
        assert_eq!(kept, long[LIMIT - kept.len()..]);

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn allowing_again_ends_the_memory_of_it() {
        let root = crate::tests::test_root("forgotten-again");

        crate::init_at(&root).unwrap();

        let rules = ["cargo fmt", "cargo doc"].map(|command| rule(command.into()));

        remember(&root, &rules).unwrap();
        crate::access::rules::save(&root, &rule("cargo fmt".into())).unwrap();

        assert_eq!(load(&root).unwrap(), rules[1..]);

        crate::access::rules::save(&root, &rules[1]).unwrap();

        assert!(!root.join(FILE).exists());

        // Removing one is the newest word again, and no undo takes it back.

        assert!(crate::access::rules::forget(&root, &rules[1].id).unwrap());

        take_back(&root, &[rules[1].id.clone()]).unwrap();

        assert_eq!(load(&root).unwrap(), rules[1..]);
        assert_eq!(by_people(&root).unwrap(), rules[1..]);

        let _ = std::fs::remove_dir_all(root);
    }
}
