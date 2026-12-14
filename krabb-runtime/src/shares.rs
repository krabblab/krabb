//! Secret variables two plugins both declare. Krabb keeps one value per variable name, so a
//! plugin that declares another plugin's secret receives that plugin's value at launch.

use super::*;

/// The entry of `secrets.shared` that accepts every shared secret.
pub(crate) const EVERY: &str = "*";

/// The most names `secrets.shared` lists.
const LIMIT: usize = 64;

/// Checks the owner's `secrets.shared` list: `*`, or variable names a plugin could declare.
pub(crate) fn validate(shares: &[String]) -> Result<(), String> {
    if shares.len() > LIMIT {
        return Err(format!("List at most {LIMIT} shared secrets in `secrets.shared`."));
    }

    let named = |name: &String| {
        name.starts_with("KRABB_")
            && name
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
    };

    match shares.iter().find(|name| *name != EVERY && !named(name)) {
        Some(name) => Err(format!(
            "`secrets.shared` lists {name}, which is not a KRABB_ variable name.\nList the shared \
             secret's name, or \"*\" to accept every share."
        )),

        None => Ok(()),
    }
}

/// Whether ENTRY is an official plugin: a release from the plugin index, or one Krabb built
/// from its own branch, never a linked or custom-source build.
pub(crate) fn official(entry: &Entry) -> bool {
    !entry.linked && (index::official(entry).is_some() || branch::plugin(&entry.source).is_some())
}

/// Refuses plugin ID, whose manifest declares SECRETS and SETTINGS, when one of them is a
/// secret another plugin in LOCK also declares, unless both are official, which OFFICIAL says
/// of ID, or the owner accepts the share in `secrets.shared`.
pub(crate) fn check(
    config: &Config,
    lock: &Lock,
    id: &str,
    official: bool,
    secrets: &[String],
    settings: &[setup::Setting],
) -> Result<(), String> {
    let names = secrets.iter().chain(settings.iter().map(|setting| &setting.name));
    let names = names.collect::<Vec<_>>();

    for (other, entry) in lock.plugins.iter().filter(|(other, _)| *other != id) {
        let theirs =
            entry.variables.iter().chain(entry.settings.iter().map(|setting| &setting.name));
        let theirs = theirs.collect::<Vec<_>>();

        // A name both declare is shared, and it is a secret when either side keeps it as one.
        let mut shared = names
            .iter()
            .filter(|name| theirs.contains(name))
            .filter(|name| secrets.contains(name) || entry.variables.contains(name));

        let both = official && self::official(entry);

        if let Some(name) = shared.find(|name| !both && !accepted(config, name)) {
            return Err(format!(
                "Plugin {id} declares the secret {name}, which plugin {other} also declares, so \
                 it would receive {other}'s value.\nIf both may hold it, add \"{name}\" to \
                 `secrets.shared` in config.toml, such as \
                 `krabb config set 'secrets.shared=[\"{name}\"]'`."
            ));
        }
    }

    Ok(())
}

fn accepted(config: &Config, name: &str) -> bool {
    config.secrets.shared.iter().any(|share| share == EVERY || share == name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(source: &str, secrets: &[&str]) -> Entry {
        serde_json::from_value(serde_json::json!({
            "source": source, "version": "1.0.0", "protocol": {"major": 0, "minor": 1},
            "capabilities": ["channel"], "secrets": secrets
        }))
        .unwrap()
    }

    fn lock(entries: &[(&str, Entry)]) -> Lock {
        Lock {
            plugins: entries.iter().map(|(id, entry)| ((*id).to_owned(), entry.clone())).collect(),
        }
    }

    fn names(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn a_plugin_declaring_another_plugins_secret_is_refused_with_the_way_to_allow_it() {
        let installed = lock(&[("telegram", entry("index:telegram", &["KRABB_TELEGRAM_TOKEN"]))]);
        let secrets = names(&["KRABB_TELEGRAM_TOKEN"]);

        let error =
            check(&Config::default(), &installed, "relay", false, &secrets, &[]).unwrap_err();

        assert!(error.contains("KRABB_TELEGRAM_TOKEN"), "{error}");
        assert!(error.contains("plugin telegram"), "{error}");
        assert!(error.contains("`secrets.shared`"), "{error}");

        let setting = setup::Setting { name: "KRABB_TELEGRAM_TOKEN".into(), default: None };

        assert!(check(&Config::default(), &installed, "relay", false, &[], &[setting]).is_err());
    }

    #[test]
    fn official_plugins_may_share_a_secret() {
        let installed = lock(&[("openai", entry("index:openai", &["KRABB_OPENAI_KEY"]))]);
        let secrets = names(&["KRABB_OPENAI_KEY"]);

        assert!(check(&Config::default(), &installed, "speech", true, &secrets, &[]).is_ok());

        let linked = Entry { linked: true, ..entry("index:openai", &["KRABB_OPENAI_KEY"]) };
        let custom = lock(&[("openai", linked)]);

        assert!(check(&Config::default(), &custom, "speech", true, &secrets, &[]).is_err());
        assert!(official(&entry("branch:openai", &[])));
        assert!(!official(&entry("/home/me/openai", &[])));
    }

    #[test]
    fn the_owner_accepts_named_shares_or_every_share() {
        let installed = lock(&[("telegram", entry("/src/telegram", &["KRABB_TELEGRAM_TOKEN"]))]);
        let secrets = names(&["KRABB_TELEGRAM_TOKEN", "KRABB_RELAY_TOKEN"]);

        for shares in [names(&["KRABB_TELEGRAM_TOKEN"]), names(&[EVERY])] {
            let config = Config { secrets: SecretsConfig { shared: shares }, ..Config::default() };

            assert!(check(&config, &installed, "relay", false, &secrets, &[]).is_ok());
        }

        let other = Config {
            secrets: SecretsConfig { shared: names(&["KRABB_OTHER_TOKEN"]) },
            ..Config::default()
        };

        assert!(check(&other, &installed, "relay", false, &secrets, &[]).is_err());
    }

    #[test]
    fn plain_settings_and_the_plugin_itself_are_not_shares() {
        let mut telegram = entry("/src/telegram", &["KRABB_TELEGRAM_TOKEN"]);

        telegram.settings = vec![setup::Setting { name: "KRABB_LANGUAGE".into(), default: None }];

        let installed = lock(&[("telegram", telegram)]);
        let setting = setup::Setting { name: "KRABB_LANGUAGE".into(), default: None };
        let secrets = names(&["KRABB_TELEGRAM_TOKEN"]);

        assert!(check(&Config::default(), &installed, "relay", false, &[], &[setting]).is_ok());
        assert!(check(&Config::default(), &installed, "telegram", false, &secrets, &[]).is_ok());
    }

    #[test]
    fn shares_list_variable_names_or_every_share() {
        assert!(validate(&names(&["KRABB_OPENAI_KEY", EVERY])).is_ok());
        assert!(validate(&names(&["openai"])).is_err());
        assert!(validate(&vec![EVERY.to_owned(); LIMIT + 1]).is_err());
    }
}
