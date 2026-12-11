//! Remote clients: the named agents they may reach and the bearer tokens that identify them.
//!
//! A remote client, such as an A2A caller, is a `[clients.<id>]` entry with a token and a list
//! of agents. Krabb keeps only a hash of the token, so the configuration never holds a secret.

pub(crate) mod command;

use crate::*;

use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

/// The longest instructions an agent adds to its turns.
pub(crate) const INSTRUCTIONS_LIMIT: usize = 4 * 1024;

/// The most agents one configuration names.
const AGENT_LIMIT: usize = 64;

/// The conversations one remote client keeps unless its `conversations` says otherwise.
const CONVERSATIONS: usize = 10;

const HASH_PREFIX: &str = "sha256:";

/// One refusal for an unknown token, so a caller learns nothing about configured clients.
pub(crate) const UNAUTHORIZED: &str = "The remote client token is not valid.";

pub(crate) const UNGRANTED: &str = "This client may not reach that agent.";

/// Another client's task reads as missing, so a caller cannot learn which task IDs exist.
pub(crate) const MISSING: &str = "Task not found.";

pub(crate) const ENDED: &str = "The task has already ended.";

pub(crate) const IDLE: &str = "The task is not waiting on an approval.";

/// The start of every refusal for a control the task's state does not allow now, such as
/// resuming a task that is still pausing.
pub(crate) const REFUSED: &str = "The task cannot take that now";

/// Another client's conversation reads as missing, like its tasks.
pub(crate) const UNSEEN: &str = "Conversation not found.";

pub(crate) const UNPERMITTED: &str = "This client is not granted that operation.";

pub(crate) const UNKNOWN: &str = "This operation does not exist.";

/// A new conversation would pass the client's limit, and none of its own can make room.
pub(crate) const CROWDED: &str = "This client keeps as many conversations as it may, and none \
                                  is idle to make room. Continue an existing context, or try \
                                  again once a task ends.";

/// The start of every refusal for arguments an operation cannot take.
pub(crate) const INVALID: &str = "The arguments are invalid";

/// The JSON-RPC code a bridge answers for each refusal, so a server can map it to its protocol.
pub(crate) fn code(message: &str) -> i64 {
    match message {
        UNAUTHORIZED => -32001,
        UNGRANTED => -32003,
        MISSING => -32004,
        ENDED | IDLE | CROWDED => -32002,
        _ if message.starts_with(REFUSED) => -32002,
        UNSEEN => -32004,
        UNPERMITTED => -32005,
        UNKNOWN => -32602,
        _ if message.starts_with(INVALID) => -32602,
        _ => -32000,
    }
}

/// What a remote client may do with the agents it may reach.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Grant {
    /// List the agents, and read the tasks the client started.
    Read,

    /// Start tasks and cancel them; it includes `read`, so a client can follow its own tasks.
    Create,

    /// Run read-only conversation commands, such as `/status`, in its own conversations.
    Commands,

    /// Pause, resume and steer the tasks it started.
    Control,
}

impl Grant {
    /// Whether holding this grant also allows OTHER. Each inclusion is named, so a grant added
    /// later is never implied by an existing one.
    fn includes(self, other: Grant) -> bool {
        self == other || matches!((self, other), (Grant::Create, Grant::Read))
    }
}

/// Whether CLIENT holds GRANT. A client that names no grants keeps `read` and `create`, as
/// before grants existed, but nothing added since.
pub(crate) fn holds(client: &ClientConfig, grant: Grant) -> bool {
    let Some(grants) = &client.grants else {
        return matches!(grant, Grant::Read | Grant::Create);
    };

    grants.iter().any(|held| held.includes(grant))
}

/// What a remote client does when a new conversation would pass its limit.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Overflow {
    /// Delete the client's own conversation that changed longest ago and has no work left.
    #[default]
    Evict,

    /// Start no conversation until the client has room.
    Refuse,
}

/// The most conversations CLIENT keeps at once.
pub(crate) fn conversations(client: &ClientConfig) -> usize {
    client.conversations.unwrap_or(CONVERSATIONS)
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Agent {
    pub(crate) provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) instructions: Option<String>,
}

pub(crate) fn validate(
    agents: &BTreeMap<String, Agent>,
    clients: &BTreeMap<String, ClientConfig>,
) -> Result<(), String> {
    if agents.len() > AGENT_LIMIT {
        return Err(format!("Keep at most {AGENT_LIMIT} agents."));
    }

    for (name, agent) in agents {
        if !valid(name) {
            return Err("Agent names must contain lowercase letters, digits, or hyphens.".into());
        }

        selection::validate(Some(&agent.provider), agent.model.as_deref())?;

        let instructions = agent.instructions.as_deref().unwrap_or_default();

        if instructions.len() > INSTRUCTIONS_LIMIT
            || instructions.chars().any(|character| character.is_control() && character != '\n')
        {
            return Err(format!(
                "Agent `{name}` instructions must be visible text of at most \
                 {INSTRUCTIONS_LIMIT} bytes."
            ));
        }
    }

    for (id, client) in clients {
        if let Some(missing) = client.agents.iter().find(|name| !agents.contains_key(*name)) {
            return Err(format!(
                "Client `{id}` lists agent `{missing}`, which is not configured.\nAdd \
                 [agents.{missing}] or remove it from the client."
            ));
        }

        if client.token.is_some() && client::known(id) {
            return Err(format!(
                "`{id}` is a built-in client, so it cannot be a remote client.\nRemove its token, \
                 and give the remote caller a client of its own."
            ));
        }

        if client.token.is_some() && client.worktree {
            return Err(format!(
                "Client `{id}` is a remote client, whose conversations have no isolated \
                 workspace.\nRemove `worktree` from it."
            ));
        }

        if client.grants.is_some() && client.token.is_none() {
            return Err(format!(
                "Client `{id}` has grants but no token, and only remote clients take grants.\nRun \
                 `krabb client token {id}`, or remove its grants."
            ));
        }

        if (client.conversations.is_some() || client.overflow.is_some()) && client.token.is_none() {
            return Err(format!(
                "Client `{id}` limits its conversations but has no token, and only remote clients \
                 take that limit.\nRun `krabb client token {id}`, or remove `conversations` and \
                 `overflow`."
            ));
        }

        if client.conversations.is_some_and(|count| count == 0 || count > state::LIMIT) {
            return Err(format!(
                "Client `{id}` must keep 1 to {} conversations.\nSet `conversations` within that \
                 range.",
                state::LIMIT
            ));
        }

        if client.grants.as_ref().is_some_and(Vec::is_empty) {
            return Err(format!(
                "Client `{id}` has no grants, so it could do nothing.\nGrant it read or create, \
                 or remove its token."
            ));
        }

        if client.token.as_deref().is_some_and(|hash| !stored(hash)) {
            return Err(format!(
                "Client `{id}` has an invalid token.\nRun `krabb client token {id}` to set a new \
                 one."
            ));
        }
    }

    Ok(())
}

/// A new bearer token: 32 random bytes, URL-safe and unpadded.
pub(crate) fn generate() -> Result<String, String> {
    use base64::Engine;

    let mut bytes = [0_u8; 32];

    getrandom::fill(&mut bytes).map_err(|error| format!("Could not create a token: {error}."))?;

    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes))
}

/// What the configuration keeps for TOKEN.
pub(crate) fn hash(token: &str) -> String {
    let digest = Sha256::digest(token.as_bytes());
    let hex = digest.iter().map(|byte| format!("{byte:02x}")).collect::<String>();

    format!("{HASH_PREFIX}{hex}")
}

fn stored(hash: &str) -> bool {
    hash.strip_prefix(HASH_PREFIX).is_some_and(|hex| {
        hex.len() == 64
            && hex.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    })
}

/// The client whose token is TOKEN. Every stored hash is compared in constant time, so the
/// answer does not reveal how much of a token matched.
pub(crate) fn client<'a>(
    clients: &'a BTreeMap<String, ClientConfig>,
    token: &str,
) -> Option<&'a str> {
    if token.is_empty() {
        return None;
    }

    let presented = hash(token);
    let mut found = None;

    for (id, client) in clients {
        let Some(stored) = client.token.as_deref() else {
            continue;
        };

        if bool::from(stored.as_bytes().ct_eq(presented.as_bytes())) {
            found = Some(id.as_str());
        }
    }

    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_remote_client_gets_tools_or_the_shell_only_when_set_even_under_a_preset() {
        let mut config: Config = toml::from_str("preset = 'loose'\n").unwrap();

        config.clients.insert("partner".into(), remote(&[], Some(hash("x"))));
        config.clients.insert("desktop".into(), ClientConfig::default());

        assert!(!config.client_tools("partner") && !config.client_shell("partner"));
        assert!(config.client_tools("desktop") && config.client_shell("desktop"));

        config.clients.get_mut("partner").unwrap().tools = Some(true);

        assert!(config.client_tools("partner") && !config.client_shell("partner"));
    }

    fn agents() -> BTreeMap<String, Agent> {
        BTreeMap::from([(
            "research".into(),
            Agent {
                provider: "openai".into(),
                model: None,
                instructions: Some("Answer with sources.".into()),
            },
        )])
    }

    fn remote(agents: &[&str], token: Option<String>) -> ClientConfig {
        ClientConfig {
            agents: agents.iter().map(|name| (*name).to_owned()).collect(),
            token,
            ..ClientConfig::default()
        }
    }

    #[test]
    fn a_client_finds_itself_only_by_its_own_token() {
        let alpha = generate().unwrap();
        let beta = generate().unwrap();

        let clients = BTreeMap::from([
            ("alpha".to_owned(), remote(&["research"], Some(hash(&alpha)))),
            ("beta".to_owned(), remote(&[], Some(hash(&beta)))),
            ("tui".to_owned(), ClientConfig::default()),
        ]);

        assert_eq!(client(&clients, &alpha), Some("alpha"));
        assert_eq!(client(&clients, &beta), Some("beta"));
        assert_eq!(client(&clients, "guess"), None);
        assert_eq!(client(&clients, ""), None);
        assert_ne!(alpha, beta);
        assert_eq!(alpha.len(), 43);
    }

    #[test]
    fn configuration_names_only_known_agents_and_stored_tokens() {
        let token = hash("secret");

        let granted = BTreeMap::from([("alpha".into(), remote(&["research"], Some(token)))]);

        validate(&agents(), &granted).unwrap();

        let unknown =
            validate(&agents(), &BTreeMap::from([("alpha".into(), remote(&["x"], None))]));

        assert!(unknown.unwrap_err().contains("Add [agents.x]"));

        let raw = validate(
            &agents(),
            &BTreeMap::from([("alpha".into(), remote(&[], Some("plain-token".into())))]),
        );

        assert!(raw.unwrap_err().contains("krabb client token alpha"));

        let builtin = BTreeMap::from([("tui".into(), remote(&[], Some(hash("x"))))]);

        assert!(validate(&agents(), &builtin).unwrap_err().contains("built-in client"));

        let mut isolated = remote(&[], Some(hash("x")));

        isolated.worktree = true;

        let isolated = BTreeMap::from([("alpha".into(), isolated)]);

        assert!(validate(&agents(), &isolated).unwrap_err().contains("Remove `worktree`"));

        let mut named = agents();

        named.insert("Bad Name".into(), named["research"].clone());

        assert!(validate(&named, &BTreeMap::new()).is_err());

        let mut long = agents();

        long.get_mut("research").unwrap().instructions = Some("x".repeat(INSTRUCTIONS_LIMIT + 1));

        assert!(validate(&long, &BTreeMap::new()).is_err());
    }

    #[test]
    fn grants_belong_to_remote_clients_and_create_includes_read() {
        let mut client = remote(&["research"], Some(hash("x")));

        assert!(holds(&client, Grant::Read) && holds(&client, Grant::Create));

        client.grants = Some(vec![Grant::Read]);

        assert!(holds(&client, Grant::Read) && !holds(&client, Grant::Create));

        client.grants = Some(vec![Grant::Create]);

        assert!(holds(&client, Grant::Read) && holds(&client, Grant::Create));

        let config: ClientConfig = toml::from_str("grants = ['read', 'create']\n").unwrap();

        assert_eq!(config.grants, Some(vec![Grant::Read, Grant::Create]));
        assert!(toml::from_str::<ClientConfig>("grants = ['admin']\n").is_err());

        client.grants = Some(Vec::new());

        let empty = validate(&agents(), &BTreeMap::from([("alpha".into(), client.clone())]));

        assert!(empty.unwrap_err().contains("could do nothing"));

        client.grants = Some(vec![Grant::Read]);
        client.token = None;

        let local = validate(&agents(), &BTreeMap::from([("alpha".into(), client)]));

        assert!(local.unwrap_err().contains("only remote clients take grants"));
    }
}
