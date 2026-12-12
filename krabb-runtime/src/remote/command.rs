//! `krabb client`: the bearer token that lets a remote client reach its agents.

use crate::*;

#[derive(Debug, Subcommand)]
pub(crate) enum Command {
    #[command(about = "Create or replace a remote client's bearer token and print it once.")]
    Token {
        #[arg(help = "The client ID, as in `[clients.<id>]`.")]
        id: String,
    },
}

pub(crate) async fn run(command: Command, root: &Path, json: bool) -> Result<(), PluginError> {
    match command {
        Command::Token { id } => {
            let token = token(root, &id)?;

            if json {
                println!("{}", serde_json::json!({"client": id, "token": token}));
            } else {
                println!("✓ Set a new token for client {id}.");
                println!("{token}");
                println!("Store it now, since Krabb keeps only its hash.");
                println!("Any earlier token for this client no longer works.");
                println!("Restart Krabb with `krabb service restart` so it takes the new token.");
            }
        }
    }

    Ok(())
}

/// Saves the hash of a new token for client ID and returns the token itself.
fn token(root: &Path, id: &str) -> Result<String, PluginError> {
    if !valid(id) || client::known(id) {
        return Err(format!(
            "`{id}` cannot be a remote client.\nUse lowercase letters, digits, or hyphens, and a \
             name other than a built-in client."
        )
        .into());
    }

    let text = load_config_text(root)?
        .ok_or("Krabb has no configuration yet.\nRun `krabb init` first.")?;

    let token = super::generate()?;
    let mut document = text.parse::<toml_edit::DocumentMut>()?;

    let clients = document
        .entry("clients")
        .or_insert_with(|| {
            let mut table = toml_edit::Table::new();

            table.set_implicit(true);
            toml_edit::Item::Table(table)
        })
        .as_table_like_mut()
        .ok_or("The [clients] section is not a table.\nFix config.toml, then try again.")?;

    let client = clients
        .entry(id)
        .or_insert(toml_edit::Item::Table(toml_edit::Table::new()))
        .as_table_like_mut()
        .ok_or_else(|| {
            format!("[clients.{id}] is not a table.\nFix config.toml, then try again.")
        })?;

    client.insert("token", toml_edit::value(super::hash(&token)));

    // The edited file must still be a valid configuration before it replaces the old one.
    let rendered = document.to_string();
    let config: Config = toml::from_str(&rendered)?;

    config.validate().map_err(|error| -> PluginError { error.into() })?;
    secure(crate::home::at(root, "config.toml"), rendered.as_bytes())?;
    info!(client = id, "Remote client token replaced.");

    Ok(token)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_new_token_is_saved_only_as_its_hash_and_replaces_the_old_one() {
        let root = std::env::temp_dir().join(format!("krabb-client-token-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);

        fs::create_dir_all(&root).unwrap();
        secure(crate::home::at(&root, "config.toml"), b"name = \"Krabb\"\n").unwrap();

        let first = token(&root, "partner").unwrap();
        let second = token(&root, "partner").unwrap();
        let saved = fs::read_to_string(crate::home::at(&root, "config.toml")).unwrap();
        let config: Config = toml::from_str(&saved).unwrap();

        assert!(!saved.contains(&first) && !saved.contains(&second));
        assert_eq!(super::super::client(&config.clients, &second), Some("partner"));
        assert_eq!(super::super::client(&config.clients, &first), None);
        assert!(token(&root, "tui").is_err());
        assert!(token(&root, "Bad Id").is_err());

        fs::remove_dir_all(root).unwrap();
    }
}
