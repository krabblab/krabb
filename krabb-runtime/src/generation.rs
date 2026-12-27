//! Resolves the model plugin and asks it for one-off answers and daemon controls.

use super::*;

pub(crate) async fn ask_at(
    ask: Ask,
    root: &Path,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let text = generate_at(ask, root, "cli").await?;

    println!("{}", terminal::printable(&text));
    Ok(())
}

pub(crate) fn model_plugin_at(root: &Path, requested: &str) -> Result<String, PluginError> {
    let lock = load_lock_at(root)?;

    let available = lock
        .plugins
        .iter()
        .filter(|(id, entry)| model_plugin_available(id, entry, root))
        .map(|(id, _)| id.as_str())
        .collect::<Vec<_>>();

    if available.is_empty() {
        return Err(concat!(
            "No intelligence provider is installed and ready. ",
            "Install one with `krabb plugin install <id>` before running `krabb ask`."
        )
        .into());
    }

    if !available.contains(&requested) {
        return Err(format!(
            "Intelligence provider {requested} is unavailable. Ready providers: {}.",
            available.join(", ")
        )
        .into());
    }

    Ok(requested.to_owned())
}

pub(crate) fn model_plugin_available(id: &str, entry: &Entry, root: &Path) -> bool {
    entry.capabilities.iter().any(|capability| capability == "model")
        && binary_at(id, root).is_some()
}

pub(crate) fn session_model(model: Option<String>, root: &Path) -> Result<String, PluginError> {
    let config = load_config_at(root)?;

    config.validate()?;

    Ok(selection::client(&config, "cli", (None, model.as_deref())).1)
}

pub(crate) fn capture_model_selection(
    context: &mut serde_json::Value,
    provider: Option<String>,
    model: Option<String>,
) {
    if let Some(provider) = provider {
        context["provider"] = serde_json::json!(provider);
    }

    if let Some(model) = model.filter(|model| !model.trim().is_empty()) {
        context["model"] = serde_json::json!(model);
    }
}

pub(crate) async fn generate_at(
    ask: Ask,
    root: &Path,
    session: &str,
) -> Result<String, Box<dyn std::error::Error + Send + Sync>> {
    let config = load_config_at(root)?;
    config.validate()?;
    let (provider, model) =
        selection::client(&config, "cli", (ask.provider.as_deref(), ask.model.as_deref()));
    let plugin = model_plugin_at(root, &provider)?;
    let prompt = ask.prompt.join(" ");
    let mut message = Message {
        id: "user".into(),
        session: session.into(),
        role: Role::User,
        sender: Some(session.into()),
        content: vec![Content::Text { text: prompt }],
    };

    if let Some(text) = ask.quote {
        let reply = krabb_core::reply::Reply::quoted(text).unwrap();
        message.content = quote(std::mem::take(&mut message.content), &reply);
    }

    let mut messages = vec![charter("cli", &config)];

    messages.extend(context_at("cli", &root.join("data/system")));
    messages.push(message);

    if let Err(error) = append_installed_memory_context(root, &mut messages, "global").await {
        warn!(
            error = %diagnostic(sentence(error.to_string())),
            "Memory context unavailable for one-shot request, continuing without it."
        );
    }

    Ok(model_at(plugin, model, root, messages).await?.text)
}

async fn append_installed_memory_context(
    root: &Path,
    messages: &mut Vec<Message>,
    scope: &str,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let lock = load_lock_at(root)?;
    let config = load_config_at(root)?;
    let members = composition::installed(&Capability::Memory, &config.plugins, &lock);

    if members.all().next().is_none() {
        return Ok(());
    }

    config
        .validate()
        .map_err(|error| -> Box<dyn std::error::Error + Send + Sync> { error.into() })?;

    let plugins = Plugins { config: Arc::new(config.clone()), ..Plugins::default() };

    for id in members.all() {
        let loaded = load_plugin(root, id, Some(Capability::Memory), false, &config, &plugins);

        // The primary must answer, while an additional plugin that fails to start only
        // leaves its own entries out.
        if let Err(error) = loaded.await {
            if members.primary == Some(id) {
                return Err(error);
            }

            warn!(plugin = %id, error = %diagnostic(sentence(error.to_string())), "An additional memory plugin did not start.");
        }
    }

    let mut call = 1;
    append_memory_context(&plugins, messages, scope, &mut call).await;

    for (_, plugin) in plugins.all().await {
        plugin.stop().await?;
    }

    Ok(())
}

pub(crate) async fn model_at(
    plugin: String,
    model: String,
    root: &Path,
    messages: Vec<Message>,
) -> Result<ModelReply, Box<dyn std::error::Error + Send + Sync>> {
    let path = binary_at(&plugin, root)
        .ok_or_else(|| format!("Plugin binary was not found: {plugin}."))?;

    let config = load_config_at(root)?;

    config
        .validate()
        .map_err(|error| -> Box<dyn std::error::Error + Send + Sync> { error.into() })?;

    let mut process = launch(root, path, &plugin, Some(Capability::Model), false, &config).await?;
    let result = async {
        let workspace = workspace_root_at(root);
        let protocol = process.hello.protocol;
        let request = if process.hello.capabilities.contains(&Capability::Context) {
            context_request(2, &model, &messages, &[], Some(&workspace))?
        } else {
            model_request(2, &model, &messages, &[], Some(&workspace), protocol)?
        };

        let limit = config.limits.reply(TURN_LIMIT);
        let response =
            process.call_stream_timeout_async(request, limit, |_| async { Ok(()) }).await?;
        let value = response.result.ok_or_else(|| {
            response
                .error
                .map_or_else(|| "Empty model response.".to_string(), |error| error.message)
        })?;

        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(serde_json::from_value(value)?)
    }
    .await;

    let stopped = process.stop().await;

    match result {
        Err(error) => Err(error),

        Ok(reply) => {
            stopped?;
            Ok(reply)
        }
    }
}

pub(crate) async fn control_at(
    method: &str,
    params: serde_json::Value,
    root: &Path,
) -> Result<Option<serde_json::Value>, Box<dyn std::error::Error + Send + Sync>> {
    match ipc::call(root, method, params).await {
        Ok(value) => Ok(Some(value)),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound
                    | std::io::ErrorKind::ConnectionRefused
                    | std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::UnexpectedEof
                    | std::io::ErrorKind::TimedOut
            ) =>
        {
            Ok(None)
        }

        Err(error) => Err(error.into()),
    }
}
