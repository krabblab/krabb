//! Guides a first run through composable steps: home, provider, hatch, channel, and service.
//!
//! Each step calls the command it stands for, so `init` adds questions and order, not logic.

use std::path::{Path, PathBuf};

use crate::access::{Elevation, Preset, Role};
use crate::style::{accent, dim};

use crate::cli::{HatchArgs, InitArgs, PluginCommand, PluginInstall, ServiceAction};

type Error = Box<dyn std::error::Error + Send + Sync>;

/// One part of setting up a Krabb, run in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, clap::ValueEnum)]
pub(crate) enum Step {
    Home,
    Provider,
    Preset,
    Hatch,
    Channel,
    Service,
}

const ALL: [Step; 6] =
    [Step::Home, Step::Provider, Step::Preset, Step::Hatch, Step::Channel, Step::Service];

/// The presets init offers, from the least freedom to the most, so Enter picks the safest,
/// each with its one-line promise.
const PRESETS: [(crate::access::Preset, &str); 5] = [
    (Preset::Restricted, "Restricted: chats only, no tools"),
    (Preset::Hardened, "Hardened: reads and browses; asks before any change"),
    (Preset::Standard, "Standard: reads, browses, and edits the workspace; asks for the rest"),
    (Preset::Loose, "Loose: does almost anything; asks before installs, admin, and settings"),
    (
        Preset::Unrestricted,
        "Unrestricted: does anything on this machine without asking, at your risk",
    ),
];

/// The admin levels init offers, none first so Enter keeps Krabb without admin rights.
const ELEVATIONS: [(Elevation, &str); 4] = [
    (Elevation::None, "No: Krabb replies with admin commands for you to run"),
    (
        Elevation::Packages,
        "Packages: install and remove system packages, whose scripts run as root",
    ),
    (Elevation::Services, "Services: packages, plus start, stop, and restart services"),
    (Elevation::Full, "Full: any command as root, which can change anything on this machine"),
];

/// An official plugin a step offers, with the label people choose it by and the key a flag
/// names it with.
struct Offer {
    label: &'static str,
    key: &'static str,
    id: &'static str,
    defaults: &'static [(&'static str, &'static str)],
}

const fn offer(label: &'static str, id: &'static str) -> Offer {
    Offer { label, key: id, id, defaults: &[] }
}

const PROVIDERS: [Offer; 8] = [
    offer("OpenAI", "openai"),
    offer("Anthropic", "anthropic"),
    offer("Gemini", "gemini"),
    offer("OpenRouter", "openrouter"),
    offer("Codex", "codex"),
    Offer {
        label: "Ollama Cloud",
        key: "ollama",
        id: "ollama",
        defaults: &[("KRABB_OLLAMA_HOST", "https://ollama.com")],
    },
    Offer {
        label: "Ollama Local",
        key: "ollama-local",
        id: "ollama",
        defaults: &[("KRABB_OLLAMA_HOST", "http://127.0.0.1:11434")],
    },
    offer("Local Server", "local"),
];

/// Places to talk to a Krabb: the terminal client first, then chat channels.
const PLACES: [Offer; 7] = [
    offer("Terminal", "tui"),
    offer("Telegram", "telegram"),
    offer("Discord", "discord"),
    offer("Slack", "slack"),
    offer("WhatsApp", "whatsapp"),
    offer("Signal", "signal"),
    offer("LINE", "line"),
];

/// Plugins a place installs with it, without a question, so its first chat can already act.
const TUI_APPROVAL_FIX: &str = "The terminal makes no changes, so let it ask first with \
     `krabb config set 'clients.tui.approval=\"prompt\"' --force`.";

const OTHER_HOME_SERVICE: &str = "The background service runs another Krabb home, so replace \
     it with one for this home with `krabb service install --force`.";

const TERMINAL: [Offer; 1] = [offer("Tools", "tools")];

/// Where a person finds the sender ID each channel knows them by.
const SENDERS: [(&str, &str); 6] = [
    ("telegram", "Your numeric user ID, which a bot such as @userinfobot tells you."),
    (
        "discord",
        "Turn on Developer Mode under Settings, Advanced, then right-click your name and choose \
         Copy User ID.",
    ),
    ("slack", "Open your profile, then More, then Copy member ID. It starts with U or W."),
    ("whatsapp", "Your phone number with its country code, digits only, such as 15551234567."),
    (
        "signal",
        "Your own phone number with + and its country code, not the bot's. If you hide your \
         number, it is your account's UUID: the ACI that `signal-cli -a <bot number> \
         listContacts` shows.",
    ),
    ("line", "Your user ID, at the end of Basic settings in the LINE Developers Console."),
];

/// Longest sender ID accepted, well above what any platform issues.
const SENDER_LIMIT: usize = 256;

/// Why a typed sender ID on CHANNEL was refused.
fn form(channel: &str) -> &'static str {
    match channel {
        "telegram" => "A Telegram ID is a number, such as 123456789, and not your @name.",
        "discord" => "A Discord ID is a number of up to 20 digits, and not your name.",
        "whatsapp" => "A WhatsApp ID is your phone number with its country code, digits only.",

        "signal" => {
            "A Signal ID is your phone number with + and its country code, or your account's UUID."
        }

        "slack" => {
            "A Slack member ID starts with U or W, such as U012AB3CD, and is not your @name."
        }

        "line" => "A LINE user ID is U and 32 digits or letters from a to f, and is not your name.",
        _ => "An ID is one word of visible characters.",
    }
}

const YES_SKIP: [&str; 2] = ["Yes", "Skip"];

/// How many listed models a choice shows, so a long catalog stays readable.
const CHOICES: usize = 20;

/// Why a typed model name was refused, matching the rule `/model` applies.
const MODEL: &str = "Model names are one line of 1–256 visible characters without spaces.";

/// How long a provider may take to list its models before setup asks for a name instead.
const LISTING: std::time::Duration = std::time::Duration::from_secs(30);

const SLOW: &str = "The provider took too long to list its models.";

/// Runs `krabb init`: the reset or plain home creation as before, or the guided steps.
pub(crate) async fn run(args: InitArgs, json: bool) -> Result<(), Error> {
    let interactive = !json && crate::agent::interactive();
    let guided = !args.steps.is_empty()
        || args.provider.is_some()
        || args.preset.is_some()
        || args.channel.is_some();

    if args.force || (!guided && !interactive) {
        return crate::home::init(args.force, args.yes, json);
    }

    crate::home::validate_init_flags(args.force, args.yes)?;

    if json {
        return Err("The guided steps talk to people, so run them without --json.".into());
    }

    let steps = plan(&args, interactive)?;

    let mut guide = Guide {
        root: crate::home(),
        color: crate::style::colors(),
        spaced: true,
        named: args.steps.clone(),
        interactive,
        started: false,
        place: (0, steps.len()),
    };

    if interactive {
        println!("Let's set up your Krabb.");
    }

    for (index, step) in steps.into_iter().enumerate() {
        guide.place.0 = index + 1;

        let flow = match step {
            Step::Home => guide.home()?,
            Step::Provider => guide.provider(args.provider.as_deref()).await?,
            Step::Preset => guide.preset(args.preset.as_deref())?,
            Step::Hatch => guide.hatch().await?,
            Step::Channel => guide.channel(args.channel.as_deref()).await?,
            Step::Service => guide.service().await?,
        };

        match flow {
            Flow::Next => {}

            Flow::Stop => {
                guide.gap();
                println!("Setup stopped.");
                println!("Continue any time with `krabb init`.");
                return Ok(());
            }

            Flow::Blocked { why, next } => {
                guide.gap();
                return Err(blocked(why, next).into());
            }
        }
    }

    guide.finish().await
}

/// Which steps to run: named ones, those a flag answers, or all of them in a terminal.
fn plan(args: &InitArgs, interactive: bool) -> Result<Vec<Step>, String> {
    let mut steps = args.steps.clone();

    if args.provider.is_some() {
        steps.push(Step::Provider);
    }

    if args.preset.is_some() {
        steps.push(Step::Preset);
    }

    if args.channel.is_some() {
        steps.push(Step::Channel);
    }

    if steps.is_empty() && interactive {
        steps.extend(ALL);
    }

    if steps.is_empty() {
        steps.push(Step::Home);
    }

    steps.sort();
    steps.dedup();

    if let Some(id) = &args.provider {
        find(&PROVIDERS, id)?;
    }

    if let Some(name) = &args.preset {
        preset(name)?;
    }

    if let Some(id) = args.channel.as_deref().filter(|id| *id != "none") {
        find(&PLACES, id)?;
    }

    if !interactive {
        if steps.contains(&Step::Provider) && args.provider.is_none() {
            return Err("Choose a provider with --provider, such as --provider openai.".into());
        }

        if steps.contains(&Step::Channel) && args.channel.is_none() {
            return Err("Choose where to talk with --channel, such as --channel telegram.".into());
        }

        if steps.contains(&Step::Hatch) {
            return Err("Hatching asks questions, so run `krabb hatch --yes` with your wishes \
                        instead."
                .into());
        }
    }

    Ok(steps)
}

/// A step's title, with its place in the run when the run has several steps.
fn heading(title: &str, (number, total): (usize, usize), color: bool) -> String {
    let title = crate::style::title(title, color);

    match total {
        0 | 1 => title,
        _ => format!("{title} {}", dim(&format!("({number}/{total})"), color)),
    }
}

/// PRESET's one-line promise, as init offers it.
pub(crate) fn promise(preset: Preset) -> &'static str {
    PRESETS.iter().find(|(offered, _)| *offered == preset).map_or("", |(_, line)| *line)
}

/// The preset NAME names.
fn preset(name: &str) -> Result<crate::access::Preset, String> {
    use serde::Deserialize;
    use serde::de::IntoDeserializer;

    let parsed: Result<_, serde::de::value::Error> = Preset::deserialize(name.into_deserializer());

    parsed.map_err(|_| {
        let names = PRESETS.map(|(preset, _)| preset.name());

        format!(
            "Unknown preset {name}, so use one of {}, or {}.",
            names[..names.len() - 1].join(", "),
            names[names.len() - 1]
        )
    })
}

fn find<'a>(offers: &'a [Offer], key: &str) -> Result<&'a Offer, String> {
    offers.iter().find(|offer| offer.key == key).ok_or_else(|| {
        let keys = offers.iter().map(|offer| offer.key).collect::<Vec<_>>();

        format!("Unknown choice {key}, so use one of {}.", keys.join(", "))
    })
}

/// Whether the guide goes on, the person stopped it, or a step cannot finish yet. Only a blocked
/// step ends it with an error, so scripts see that setup is incomplete.
enum Flow {
    Next,
    Stop,
    Blocked { why: &'static str, next: &'static str },
}

/// What Codex needs before it can answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Codex {
    Ready,
    Install,
    SignIn,
    Unsigned,
}

const INSTALL_CODEX: Flow = Flow::Blocked {
    why: "the Codex CLI is not installed",
    next: "Install it from https://developers.openai.com/codex/cli, then run `krabb init` again.",
};

const SIGN_IN_CODEX: Flow = Flow::Blocked {
    why: "Codex is not signed in",
    next: "Sign in with `krabb codex login`, then run `krabb init` again.",
};

/// What Codex needs given whether its CLI is installed, whether it is signed in, and whether a
/// person can sign in here.
fn codex_need(cli: bool, signed_in: bool, interactive: bool) -> Codex {
    match (cli, signed_in, interactive) {
        (false, _, _) => Codex::Install,
        (true, true, _) => Codex::Ready,
        (true, false, true) => Codex::SignIn,
        (true, false, false) => Codex::Unsigned,
    }
}

/// Why hatching must wait for Codex, with the fix, or none when Codex can answer.
fn hatch_wait(need: Codex) -> Option<&'static str> {
    match need {
        Codex::Ready => None,

        Codex::Install => Some(
            "Hatching needs the Codex CLI, so install it from \
             https://developers.openai.com/codex/cli, then run `krabb init hatch`.",
        ),

        Codex::SignIn | Codex::Unsigned => Some(
            "Hatching needs Codex signed in, so run `krabb codex login`, then `krabb init hatch`.",
        ),
    }
}

/// The error a blocked step ends the guide with: why it stopped, then the one next action.
fn blocked(why: &str, next: &str) -> String {
    format!("Setup stopped, because {why}.\n{next}")
}

/// The Codex CLI this shell runs, from `KRABB_CODEX_BINARY` or the search path.
fn codex_binary() -> Option<PathBuf> {
    if let Some(binary) = std::env::var_os("KRABB_CODEX_BINARY") {
        return Some(binary.into());
    }

    crate::service::codex_binary_from_path(&std::env::var("PATH").unwrap_or_default())
}

/// Whether the Codex CLI is installed and signed in, without asking anything.
fn codex_state() -> (bool, bool) {
    let cli = codex_binary().is_some();

    (cli, cli && crate::codex_auth())
}

struct Guide {
    root: PathBuf,
    color: bool,
    /// Whether the last line printed was blank or a section title, so a question needs no gap.
    spaced: bool,
    named: Vec<Step>,
    interactive: bool,
    /// Whether the service step started the service, which may not report running at once.
    started: bool,
    /// The running step's number and how many steps this run has.
    place: (usize, usize),
}

impl Guide {
    fn section(&mut self, title: &str) {
        println!("\n{}", heading(title, self.place, self.color));
        self.spaced = true;
    }

    fn done(&mut self, text: &str) {
        println!("{} {text}", accent("✓", self.color));
        self.spaced = false;
    }

    fn note(&mut self, text: &str) {
        println!("{}", dim(text, self.color));
        self.spaced = false;
    }

    /// Separates a finished step from what comes next with one blank line.
    fn gap(&mut self) {
        if !self.spaced {
            println!();
            self.spaced = true;
        }
    }

    /// Prints the gap before a question and returns the question's line.
    fn question(&mut self, text: &str) -> String {
        self.gap();
        self.spaced = false;

        format!("{text}\n")
    }

    /// Asks a question with a vertical picker, or `None` when the person stops.
    fn ask(&mut self, question: &str, options: &[&str]) -> std::io::Result<Option<usize>> {
        let heading = self.question(question);

        eprint!("{heading}");

        let answer = crate::choice::pick(options, 0)?;

        eprintln!();
        self.spaced = true;
        Ok(answer)
    }

    /// Whether the person named STEP, so a finished step offers a change instead of a skip.
    fn named(&self, step: Step) -> bool {
        self.interactive && self.named.contains(&step)
    }

    fn require_home(&self) -> Result<(), Error> {
        if crate::home::regular_file_present(&crate::home::at(&self.root, "config.toml")) {
            Ok(())
        } else {
            Err("Krabb is not initialized.\nCreate it with `krabb init home`.".into())
        }
    }

    fn home(&mut self) -> Result<Flow, Error> {
        self.section("Home");

        if crate::home::regular_file_present(&crate::home::at(&self.root, "config.toml")) {
            self.done(&format!("Home is ready at {}.", self.root.display()));
        } else {
            crate::home::init_at(&self.root)?;
            self.done(&format!("Created home at {}.", self.root.display()));
        }

        Ok(Flow::Next)
    }

    /// Saves the security preset FLAG names, or asks for one from the least freedom to the most.
    /// A home that already has a preset keeps it unless the step was named.
    fn preset(&mut self, flag: Option<&str>) -> Result<Flow, Error> {
        self.require_home()?;
        self.section("Security");

        let config = crate::load_config_at(&self.root)?;
        let current = config.preset;

        if let Some(current) = current.filter(|_| flag.is_none() && !self.named(Step::Preset)) {
            self.done(&format!("Security preset: {current}."));
            return Ok(Flow::Next);
        }

        let chosen = match flag {
            Some(name) => preset(name)?,
            None if !self.interactive => Role::Owner.preset(),

            None => {
                let mut options = PRESETS.map(|(_, line)| line).to_vec();

                let kept = crate::access::layered(&config, Role::Owner, None).preset;
                let skip = format!("Skip: keep {kept}, the current preset");

                options.push(&skip);

                match self.ask("How much may Krabb do without asking?", &options)? {
                    None => return Ok(Flow::Stop),

                    Some(index) if index == PRESETS.len() => {
                        self.note("Choose a preset later with `krabb init preset`.");
                        return Ok(Flow::Next);
                    }

                    Some(index) => PRESETS[index].0,
                }
            }
        };

        crate::save_setting(&self.root, "preset", chosen.name().into())?;
        self.done(&format!("Security preset: {chosen}."));

        let supported = cfg!(any(target_os = "linux", target_os = "macos", windows));

        match self.interactive && supported && chosen != Preset::Restricted {
            true => self.elevation(chosen),
            false => Ok(Flow::Next),
        }
    }

    /// Asks how much admin power the owner's approved commands get, then sets up what lets them
    /// run: the sudoers rule on Linux and macOS, the admin task on Windows.
    fn elevation(&mut self, preset: Preset) -> Result<Flow, Error> {
        // The most open preset already means full admin rights; asking would let Enter save a
        // lower level that silently overrides it. The owner's role takes it with its full reach,
        // so a level saved on an earlier run cannot override it either.
        let level = if preset == Preset::Unrestricted {
            crate::access::command::save(&self.root, "global", Role::Owner, preset, None)?;
            Elevation::Full
        } else {
            let options = ELEVATIONS.map(|(_, line)| line);

            let level = match self.ask("May approved commands use admin rights?", &options)? {
                None => return Ok(Flow::Stop),
                Some(index) => ELEVATIONS[index].0,
            };

            crate::access::command::save_elevation(&self.root, Role::Owner, level)?;
            level
        };

        self.done(&format!("Owner admin level: {level}."));

        #[cfg(windows)]
        return self.task(level);

        #[cfg(not(windows))]
        self.rule(level)
    }

    /// Shows the sudoers rule LEVEL needs in full and writes it only when the person agrees.
    #[cfg(not(windows))]
    fn rule(&mut self, level: Elevation) -> Result<Flow, Error> {
        let user = crate::access::sudo::user()?;
        let found = crate::access::sudo::system;

        let Some(rule) = crate::access::sudo::rule(&user, level, found)? else {
            if level != Elevation::None {
                self.note("No program this level covers is installed, so sudo needs no rule.");
            }

            return Ok(Flow::Next);
        };

        let path = crate::access::sudo::PATH;
        let question = self.question(&format!("Write this rule to {path}?"));

        eprintln!("{question}{rule}");

        let options = ["Write it now: sudo asks for your password", "Skip"];

        match crate::choice::pick(&options, 0)? {
            None => Ok(Flow::Stop),

            Some(0) => {
                // The helper runs commands only for the programs installed now.
                #[cfg(target_os = "macos")]
                let pins = crate::access::pins::granted(&self.root)?;

                #[cfg(not(target_os = "macos"))]
                let pins = Vec::new();

                crate::access::sudo::install(&rule, level, &pins)?;
                self.done(&format!("Wrote the sudo rule to {path}."));

                Ok(Flow::Next)
            }

            Some(_) => {
                self.note(&format!(
                    "Admin commands reply with the command to run until the rule is in {path}. \
                     Add it later with `krabb init preset`."
                ));

                Ok(Flow::Next)
            }
        }
    }

    /// Registers the task that runs approved admin commands up to LEVEL as SYSTEM, which only an
    /// administrator can do, when the person agrees.
    #[cfg(windows)]
    fn task(&mut self, level: Elevation) -> Result<Flow, Error> {
        let later = "Admin commands reply with the command to run until the task that runs them \
                     is registered. Add it with `krabb init preset` in an administrator terminal.";

        if level == Elevation::None {
            return Ok(Flow::Next);
        }

        if !krabb_process::elevation::elevated() {
            self.note(later);
            return Ok(Flow::Next);
        }

        let question = self.question(&format!(
            "Register the task that runs approved admin commands up to the {level} level?"
        ));

        eprintln!("{question}");

        match crate::choice::pick(&["Register it now", "Skip"], 0)? {
            None => Ok(Flow::Stop),

            Some(0) => {
                let pins = crate::access::pins::granted(&self.root)?;

                crate::access::elevation::install(level, &pins)?;
                self.done("Registered the task that runs approved admin commands.");

                Ok(Flow::Next)
            }

            Some(_) => {
                self.note(later);
                Ok(Flow::Next)
            }
        }
    }

    async fn provider(&mut self, flag: Option<&str>) -> Result<Flow, Error> {
        self.require_home()?;
        self.section("Intelligence");

        if flag.is_none()
            && let Some((current, model)) = configured(&self.root)?
        {
            if !self.named(Step::Provider) {
                self.done(&summary(&current, &model));
                self.overridden(&current, &model)?;
                return self.sign_in(&current).await;
            }

            let question = format!("Change the {current} provider your Krabb thinks with?");

            match self.ask(&question, &["Keep it", "Change its model", "Choose another"])? {
                None => return Ok(Flow::Stop),
                Some(0) => return self.sign_in(&current).await,

                Some(1) => {
                    return match self.sign_in(&current).await? {
                        Flow::Next => self.select(&current).await,
                        flow => Ok(flow),
                    };
                }

                Some(_) => {}
            }
        }

        let offer = match flag {
            Some(id) => find(&PROVIDERS, id)?,

            None => {
                let mut labels = PROVIDERS.iter().map(|offer| offer.label).collect::<Vec<_>>();

                labels.push("Skip");

                match self.ask("Which provider should your Krabb think with?", &labels)? {
                    None => return Ok(Flow::Stop),

                    Some(index) if index == PROVIDERS.len() => {
                        self.note("Add a provider later with `krabb init provider`.");
                        return Ok(Flow::Next);
                    }

                    Some(index) => &PROVIDERS[index],
                }
            }
        };

        match self.install(offer, "provider").await? {
            Flow::Next => {}
            flow => return Ok(flow),
        }

        match self.sign_in(offer.id).await? {
            Flow::Next => self.select(offer.id).await,
            flow => Ok(flow),
        }
    }

    /// Asks for PROVIDER's model, saves both, and says where they apply and when.
    async fn select(&mut self, provider: &str) -> Result<Flow, Error> {
        let config = crate::load_config_at(&self.root)?;
        let (current, model) = global(&config);
        let kept = (current == provider && model != "default").then_some(model);

        let Some(model) = self.model(&config, provider, kept.as_deref()).await? else {
            return Ok(Flow::Stop);
        };

        crate::save_setting(&self.root, "provider", provider.into())?;
        crate::save_setting(&self.root, "model", model.as_str().into())?;

        let applied =
            crate::control_at("config.selection.reload", serde_json::json!({}), &self.root)
                .await?
                .is_some();

        self.done(&summary(provider, &model));

        self.note(&format!(
            "Saved in {} for every conversation without a choice of its own.",
            crate::home::at(&self.root, "config.toml").display()
        ));

        self.overridden(provider, &model)?;

        self.note(if applied {
            "No restart is needed, because the running daemon uses it for new turns."
        } else {
            "No restart is needed, because it applies when the daemon starts."
        });

        Ok(Flow::Next)
    }

    /// Notes when the environment or `clients.cli` makes the CLI use another provider or model.
    fn overridden(&mut self, provider: &str, model: &str) -> Result<(), Error> {
        let config = crate::load_config_at(&self.root)?;
        let (used, used_model) = crate::selection::client(&config, "cli", (None, None));

        if (used.as_str(), used_model.as_str()) != (provider, model) {
            self.note(&format!(
                "KRABB_MODEL_PLUGIN, KRABB_MODEL, or clients.cli make the CLI use {used} with \
                 {used_model} instead."
            ));
        }

        Ok(())
    }

    /// The model to use: one from the provider's list, a typed name, or KEPT on Enter.
    async fn model(
        &mut self,
        config: &crate::Config,
        provider: &str,
        kept: Option<&str>,
    ) -> Result<Option<String>, Error> {
        let keep = kept.unwrap_or("default").to_owned();

        if !self.interactive {
            return Ok(Some(keep));
        }

        self.gap();
        self.note(&format!("Looking up the {provider} models."));
        self.spaced = true;

        let models = match listed(&self.root, config, provider).await {
            Ok(models) => models,

            Err(reason) => {
                self.note(&reason);
                self.spaced = true;
                Vec::new()
            }
        };

        let mut heading = None;

        if !models.is_empty() {
            let first = kept.map_or_else(
                || "Use its default model".to_owned(),
                |model| format!("Keep {model}"),
            );

            let shown = models
                .iter()
                .filter(|model| Some(model.as_str()) != kept)
                .take(CHOICES)
                .collect::<Vec<_>>();

            let mut labels = vec![first.as_str()];

            labels.extend(shown.iter().map(|model| model.as_str()));
            labels.push("Type another model");

            match self.ask("Which model should your Krabb use?", &labels)? {
                None => return Ok(None),
                Some(0) => return Ok(Some(keep)),
                Some(index) if index <= shown.len() => return Ok(Some(shown[index - 1].clone())),

                Some(_) => heading = Some(String::new()),
            }
        }

        let hint = kept.map_or_else(
            || format!("Press Enter to use the {provider} default model."),
            |model| format!("Press Enter to keep {model}."),
        );

        let heading =
            heading.unwrap_or_else(|| self.question("Which model should your Krabb use?"));

        let hint = if models.len() > CHOICES {
            format!("{hint}\nType a part of a name to find it among {} models.", models.len())
        } else {
            hint
        };

        let mut error = None;

        self.spaced = false;

        loop {
            let prompt = match &error {
                Some(error) => format!("{error}\nTry again, or press Esc to stop.\n"),
                None => format!("{heading}{}\n", dim(&hint, self.color)),
            };

            match crate::setup::line(&prompt) {
                Ok(typed) => match typed_model(&typed, &keep) {
                    Ok(model) => {
                        eprintln!();
                        self.spaced = true;

                        let found = matching(&models, &model);

                        if model == keep || found.is_empty() {
                            return Ok(Some(model));
                        }

                        if found.len() > CHOICES {
                            self.note(&format!(
                                "Showing the first {CHOICES} of {} models with {model} in their name.",
                                found.len()
                            ));
                        }

                        let found = &found[..found.len().min(CHOICES)];
                        let typed = format!("Use {model} as typed");
                        let mut labels = found.to_vec();

                        labels.push(&typed);
                        labels.push("Type another model");

                        match self.ask("Which model should your Krabb use?", &labels)? {
                            None => return Ok(None),

                            Some(index) if index < found.len() => {
                                return Ok(Some(found[index].to_owned()));
                            }

                            Some(index) if index == found.len() => return Ok(Some(model)),

                            Some(_) => {
                                error = None;
                                self.spaced = false;
                            }
                        }
                    }

                    Err(problem) => error = Some(problem),
                },

                Err(problem) if problem.to_string() == crate::setup::CANCELLED => return Ok(None),
                Err(problem) if crate::setup::rejected(&problem) => error = Some(MODEL.into()),
                Err(problem) => return Err(problem),
            }
        }
    }

    async fn hatch(&mut self) -> Result<Flow, Error> {
        self.require_home()?;

        self.section("Personality");

        let Some(provider) = ready_provider(&self.root)? else {
            self.note("Hatching needs a provider, so add one with `krabb init provider`.");
            return Ok(Flow::Next);
        };

        if provider == "codex" {
            let (cli, signed_in) = codex_state();

            if let Some(wait) = hatch_wait(codex_need(cli, signed_in, false)) {
                self.note(wait);
                return Ok(Flow::Next);
            }
        }

        if crate::hatch::hatched(&crate::hatch::read(&self.root.join("data/system"))?)
            && !self.named(Step::Hatch)
        {
            self.done("Your Krabb has a personality.");
            return Ok(Flow::Next);
        }

        match self.ask("Give your Krabb a personality now?", &YES_SKIP)? {
            None => Ok(Flow::Stop),

            Some(0) => {
                crate::hatch::run(HatchArgs::default(), &self.root, false).await?;
                self.spaced = false;
                Ok(Flow::Next)
            }

            Some(_) => {
                self.note("Give it one later with `krabb hatch`.");
                Ok(Flow::Next)
            }
        }
    }

    async fn channel(&mut self, flag: Option<&str>) -> Result<Flow, Error> {
        self.require_home()?;

        self.section("Conversations");

        let mut places = installed(&self.root, "channel")?;

        places.extend(installed(&self.root, "client")?);

        if flag.is_none() && !places.is_empty() && !self.named(Step::Channel) {
            self.done(&format!("Your Krabb talks with you through {}.", places.join(", ")));

            for place in &places {
                self.add_companions(place).await?;
            }

            let closed = self.closed()?;

            for place in &closed {
                if let Flow::Stop = self.owner(place)? {
                    return Ok(Flow::Stop);
                }
            }

            if self.closed()? != closed
                && let Flow::Stop = self.reload().await?
            {
                return Ok(Flow::Stop);
            }

            if places.iter().any(|place| place == crate::client::TUI) {
                return self.tui_approval();
            }

            return Ok(Flow::Next);
        }

        let offer = match flag {
            Some("none") => {
                self.note("Add a place to talk later with `krabb init channel`.");
                return Ok(Flow::Next);
            }

            Some(id) => find(&PLACES, id)?,

            None => {
                let labels = PLACES.iter().map(|offer| offer.label).collect::<Vec<_>>();

                match self.ask("Where will you talk to your Krabb?", &labels)? {
                    None => return Ok(Flow::Stop),
                    Some(index) => &PLACES[index],
                }
            }
        };

        let kind = if offer.id == "tui" { "client" } else { "channel" };

        let flow = self.install(offer, kind).await?;

        if !matches!(flow, Flow::Next) {
            return Ok(flow);
        }

        self.add_companions(offer.id).await?;

        if offer.id == crate::client::TUI {
            return self.tui_approval();
        }

        let before = crate::load_config_text(&self.root)?;

        if self.closed()?.iter().any(|id| id == offer.id) {
            let flow = self.owner(offer.id)?;

            // Without an owner the channel stays closed, so its roles have nobody to apply to.
            if !matches!(flow, Flow::Next) || self.closed()?.iter().any(|id| id == offer.id) {
                return Ok(flow);
            }
        }

        if !self.interactive || kind != "channel" {
            return Ok(Flow::Next);
        }

        let flow = self.group_roles(offer.id)?;

        if self.changed(&before)? && !matches!(self.reload().await?, Flow::Next) {
            return Ok(Flow::Stop);
        }

        Ok(flow)
    }

    /// Whether the configuration differs from BEFORE, as read earlier in this step.
    fn changed(&self, before: &Option<String>) -> Result<bool, Error> {
        Ok(crate::load_config_text(&self.root)? != *before)
    }

    /// The installed channels that accept no messages yet.
    fn closed(&self) -> Result<Vec<String>, Error> {
        let config = crate::load_config_at(&self.root)?;

        Ok(crate::admission::closed(&config, &crate::load_lock_at(&self.root)?))
    }

    /// Asks who owns the closed channel ID, which opens it to them alone. Without an answer it
    /// stays closed, and a note names the setting that opens it.
    fn owner(&mut self, id: &str) -> Result<Flow, Error> {
        if !self.interactive {
            self.note(&crate::admission::notice(id));
            return Ok(Flow::Next);
        }

        let help = SENDERS.iter().find(|(channel, _)| *channel == id).map_or("", |(_, help)| *help);

        let heading = self.question(&format!("What is your own ID on {id}?"));

        let hint = format!(
            "Your Krabb answers only its owner there until you allow others.\n{help}\nPress Enter \
             to leave the channel closed."
        );

        let mut error = None;

        let owner = loop {
            let prompt = match error {
                Some(error) => format!("{error}\nTry again, or press Esc to stop.\n"),
                None => format!("{heading}{}\n", dim(&hint, self.color)),
            };

            match crate::setup::line(&prompt) {
                Ok(typed) if typed.trim().is_empty() => break None,

                Ok(typed) => match sender(id, &typed) {
                    Some(owner) => break Some(owner),
                    None => error = Some(form(id)),
                },

                Err(problem) if problem.to_string() == crate::setup::CANCELLED => {
                    return Ok(Flow::Stop);
                }

                Err(problem) if crate::setup::rejected(&problem) => error = Some(form(id)),
                Err(problem) => return Err(problem),
            }
        };

        eprintln!();
        self.spaced = true;

        let Some(owner) = owner else {
            self.note(&crate::admission::notice(id));
            return Ok(Flow::Next);
        };

        crate::save_setting(&self.root, &format!("channels.{id}.owner"), owner.into())?;
        self.done(&format!("Your Krabb answers you on {id}."));

        Ok(Flow::Next)
    }

    /// Offers to restart a running daemon, which reads who may write only when it starts.
    async fn reload(&mut self) -> Result<Flow, Error> {
        let running = crate::control_at("status", serde_json::json!({}), &self.root)
            .await
            .is_ok_and(|answer| answer.is_some());

        if !running {
            return Ok(Flow::Next);
        }

        match self.ask("Restart your Krabb now so this applies?", &["Restart now", "Later"])? {
            None => Ok(Flow::Stop),

            Some(0) => {
                crate::restart::restart_daemon(&self.root).await?;
                self.done("Restarted your Krabb.");
                Ok(Flow::Next)
            }

            Some(_) => {
                self.note("Restart it later, such as with `krabb service restart`.");
                Ok(Flow::Next)
            }
        }
    }

    /// Shows what each role may do in group chats on channel ID, and offers to change one.
    fn group_roles(&mut self, id: &str) -> Result<Flow, Error> {
        let grants = crate::access::command::here(&crate::load_config_at(&self.root)?, id);

        self.note(&format!("In group chats: {}.", crate::access::command::summary(&grants)));

        let roles = [Role::Admin, Role::Member, Role::Guest];
        let mut options = roles.map(|role| role.name()).to_vec();

        options.insert(0, "Keep these defaults");

        let role = match self.ask("Change what a role may do?", &options)? {
            None => return Ok(Flow::Stop),
            Some(0) => return Ok(Flow::Next),
            Some(index) => roles[index - 1],
        };

        let options = PRESETS.map(|(_, line)| line);

        let preset = match self.ask(&format!("What may the {role} role do?"), &options)? {
            None => return Ok(Flow::Stop),
            Some(index) => PRESETS[index].0,
        };

        if let Some(risk) = crate::access::command::risk(role, preset, None) {
            match self.ask(&risk, &["Keep the default", "Give it anyway"])? {
                None => return Ok(Flow::Stop),
                Some(0) => return Ok(Flow::Next),

                Some(_) => {}
            }
        }

        let key = crate::access::command::save(&self.root, id, role, preset, None)?;

        self.done(&format!("Saved {key}: {preset}."));
        self.note("Change roles later with `/access` in the chat or `krabb access set`.");

        Ok(Flow::Next)
    }

    /// Asks whether the TUI asks before changes when a home from before rc.5 saved
    /// `approval = "off"`, which refuses every change the TUI's tools try. Without a terminal it
    /// prints the fix instead. A TUI approval mode of its own is the owner's choice and stays.
    fn tui_approval(&mut self) -> Result<Flow, Error> {
        if !approval_blocks_tui(&crate::load_config_at(&self.root)?) {
            return Ok(Flow::Next);
        }

        if !self.interactive {
            self.note(TUI_APPROVAL_FIX);
            return Ok(Flow::Next);
        }

        let mode = match self.ask(
            "Should your Krabb ask before it makes changes from the terminal?",
            &["Ask first", "Make no changes"],
        )? {
            None => return Ok(Flow::Stop),
            Some(0) => "prompt",
            Some(_) => "off",
        };

        crate::save_setting(&self.root, "clients.tui.approval", mode.into())?;

        if mode == "prompt" {
            self.done("Your Krabb asks before it makes changes from the terminal.");
        } else {
            self.note(TUI_APPROVAL_FIX);
        }

        Ok(Flow::Next)
    }

    /// Installs the plugins that come with the place ID when they are missing, so an earlier
    /// home that already talks through the TUI also gets its workspace tools. A failed install,
    /// such as offline, leaves a note with its fix instead of stopping the guide.
    async fn add_companions(&mut self, id: &str) -> Result<(), Error> {
        for companion in companions(id) {
            if crate::load_lock_at(&self.root)?.plugins.contains_key(companion.id) {
                continue;
            }

            match fetch(companion.id).await {
                Ok(()) => self.done(&format!("Installed {} plugin.", companion.id)),
                Err(error) => self.note(&companion_failed(companion.id, &error.to_string())),
            }
        }

        Ok(())
    }

    async fn service(&mut self) -> Result<Flow, Error> {
        self.require_home()?;
        self.section("Service");

        // Setup runs as the service account there, which cannot manage the system service.
        if krabb_file::system() {
            self.note("Manage the system service with `sudo krabb service start` or `stop`.");
            return Ok(Flow::Next);
        }

        let path = crate::service::service_path();
        let stale = path.is_file() && ours(&path) && self.stale().await;

        self.service_at(&path, stale)
    }

    /// Whether the service runs an earlier daemon, as it does after an install replaced the
    /// binaries under it. Only a running service counts, so a daemon started by hand stays.
    async fn stale(&self) -> bool {
        let running = matches!(
            crate::service::service_manager_state(),
            Ok(crate::service::ServiceState::Active)
        );

        running
            && crate::plugins::runtime_at(&self.root)
                .await
                .ok()
                .flatten()
                .is_some_and(|runtime| runtime.stale())
    }

    /// Installs or starts the service at PATH, and leaves one that runs another home alone. A
    /// STALE service restarts so it runs this build.
    fn service_at(&mut self, path: &Path, stale: bool) -> Result<Flow, Error> {
        let installed = path.is_file();

        if installed && !crate::serves(path, &self.root) {
            self.note(OTHER_HOME_SERVICE);
            return Ok(Flow::Next);
        }

        let (question, options) = if installed {
            ("Replace the background service that is already installed?", ["Keep it", "Replace it"])
        } else {
            ("Keep your Krabb running in the background?", YES_SKIP)
        };

        let write = if installed && !self.named(Step::Service) {
            false
        } else if self.interactive {
            match self.ask(question, &options)? {
                None => return Ok(Flow::Stop),
                Some(0) => !installed,

                Some(_) if !installed => {
                    self.note("The background service stays off.");
                    return Ok(Flow::Next);
                }

                Some(_) => true,
            }
        } else {
            !installed
        };

        let patched = installed && !write && self.find_codex(path)?;

        if write {
            crate::service::install_at(path, installed)?;
        }

        let silent = crate::service::ServiceReport::Silent;

        let restarted = installed && stale && !write && !patched;

        for action in actions(installed && (write || patched || stale)) {
            crate::service::service_action_with(path, *action, silent)?;
        }

        self.started = true;

        if patched {
            self.done("Updated the background service so it finds Codex.");
        }

        if restarted {
            let build = crate::version_label();

            self.done(&format!("Restarted the background service so it runs Krabb {build}."));
        }

        self.done("Your Krabb runs as a background service.");
        Ok(Flow::Next)
    }

    /// Adds the Codex CLI this shell runs to the service at PATH when Codex is the provider and
    /// the service, installed before Codex, could not find it. Returns whether it did.
    fn find_codex(&self, path: &Path) -> Result<bool, Error> {
        if ready_provider(&self.root)?.as_deref() != Some("codex") {
            return Ok(false);
        }

        let Some(binary) = codex_binary() else {
            return Ok(false);
        };

        let Some(environment) = crate::definition::environment(path) else {
            return Ok(false);
        };

        let shell = std::env::vars().collect();

        let Some(environment) = crate::definition::with_codex(&environment, &binary, &shell) else {
            return Ok(false);
        };

        crate::definition::rewrite(path, &environment)
    }

    /// Installs OFFER unless it already is, then asks for its secrets and settings. Cancelling
    /// those questions stops the guide, as cancelling a choice does.
    async fn install(&mut self, offer: &Offer, kind: &str) -> Result<Flow, Error> {
        if crate::load_lock_at(&self.root)?.plugins.contains_key(offer.id) {
            self.done(&format!("The {} {kind} is already installed.", offer.id));
        } else {
            fetch(offer.id).await?;
            self.done(&format!("Installed {} {kind}.", offer.id));
        }

        self.configure(offer).await
    }

    /// Makes sure PROVIDER can answer before the guide goes on. Only Codex needs more than its
    /// plugin: its CLI, signed in with the person's ChatGPT account.
    async fn sign_in(&mut self, provider: &str) -> Result<Flow, Error> {
        if provider != "codex" {
            return Ok(Flow::Next);
        }

        let (cli, signed_in) = codex_state();

        match codex_need(cli, signed_in, self.interactive) {
            Codex::Ready => return Ok(Flow::Next),
            Codex::Install => return Ok(INSTALL_CODEX),
            Codex::Unsigned => return Ok(SIGN_IN_CODEX),

            Codex::SignIn => {}
        }

        self.gap();
        self.note("Sign in to Codex with your ChatGPT account.");

        let login = vec!["codex".to_owned(), "login".to_owned()];
        let finished = crate::external_command_at(login, false, self.root.clone()).await.is_ok();

        self.spaced = false;
        self.gap();

        if !finished || !crate::codex_auth() {
            return Ok(SIGN_IN_CODEX);
        }

        self.done("Codex is signed in.");
        Ok(Flow::Next)
    }

    /// Asks for OFFER's secrets and settings when it has any left to set.
    /// Codex has only optional settings, which `krabb plugin setup codex` changes later.
    async fn configure(&mut self, offer: &Offer) -> Result<Flow, Error> {
        if offer.id == "codex" || !crate::setup::needed(&self.root, offer.id)? {
            return Ok(Flow::Next);
        }

        let later = format!("Set it up later with `krabb plugin setup {}`.", offer.id);

        if !self.interactive {
            self.note(&later);
            return Ok(Flow::Next);
        }

        let defaults = offer
            .defaults
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();

        let options = crate::setup::Options::new(offer.id, defaults, true);

        self.gap();

        match crate::setup::run(options, &self.root, false).await {
            Ok(()) => self.spaced = false,

            Err(error) if error.to_string() == crate::setup::CANCELLED => {
                self.note(&later);
                return Ok(Flow::Stop);
            }

            Err(error) => return Err(error),
        }

        Ok(Flow::Next)
    }

    async fn finish(&mut self) -> Result<(), Error> {
        self.gap();

        let Some(provider) = ready_provider(&self.root)? else {
            println!("{}", closing(Ending::Provider));
            return Ok(());
        };

        let credentials = crate::setup::path(&self.root);
        let key = crate::credentials::key_path(&self.root);

        if !crate::ready_at(&provider, Some(&credentials), &key) {
            println!("{}", closing(Ending::Setup(&provider)));
            return Ok(());
        }

        let running = self.started
            || (crate::home_service(&self.root).is_file()
                && matches!(crate::service_manager_state(), Ok(crate::ServiceState::Active)));

        let status = serde_json::json!({});

        if !running
            && !crate::control_at("status", status, &self.root)
                .await
                .is_ok_and(|answer| answer.is_some())
        {
            println!("{}", closing(Ending::Service));

            return Ok(());
        }

        if running
            && self.interactive
            && let Some(problem) = self.blocker(&provider).await
        {
            println!("{problem}");
            return Ok(());
        }

        let terminal = crate::load_lock_at(&self.root)?.plugins.contains_key("tui");

        println!("{}", closing(Ending::Ready { terminal }));

        Ok(())
    }

    /// Why the running Krabb cannot answer with PROVIDER yet, with the one next step, or none
    /// when the service answers and the provider loaded. Init writes and starts the service just
    /// before this, so a slow start gets the same wait `krabb tui` gives it, even while the
    /// service manager does not report it running yet.
    async fn blocker(&self, provider: &str) -> Option<String> {
        if let Err(error) =
            crate::require_tui_daemon(&self.root, true, crate::DAEMON_STARTUP_CHECKS).await
        {
            return Some(format!("Your Krabb is set up, but it does not answer yet.\n{error}"));
        }

        let status = crate::status::status_at(&self.root).await.ok();

        let states = status.as_ref().and_then(|status| status["plugin_states"].as_array());
        let state = states.and_then(|states| states.iter().find(|state| state["id"] == provider));

        if state.is_some_and(|state| state["state"] == "ready") {
            return None;
        }

        // Only the provider's own state counts here, not the first problem anywhere.
        let next = state
            .and_then(|state| {
                crate::status::next_action(&serde_json::json!({"plugin_states": [state]}))
            })
            .unwrap_or_else(|| "Check every part with `krabb status`.".into());

        Some(format!("Your Krabb is set up, but the {provider} provider is not ready.\n{next}"))
    }
}

/// The plugins installed with the place ID, beyond the place itself.
fn companions(id: &str) -> &'static [Offer] {
    if id == "tui" { &TERMINAL } else { &[] }
}

/// Why the companion plugin ID was not installed, from ERROR's first line, and its fix.
fn companion_failed(id: &str, error: &str) -> String {
    let reason = error.lines().next().unwrap_or_default().trim().trim_end_matches('.');

    let fix = format!("Install it later with `krabb plugin install {id}`.");

    if reason.is_empty() {
        format!("Could not install the {id} plugin.\n{fix}")
    } else {
        format!("Could not install the {id} plugin: {reason}.\n{fix}")
    }
}

/// Whether the service at PATH starts this build's daemon, so a restart brings this build
/// up; a service that starts another installation stays as it is.
fn ours(path: &Path) -> bool {
    let canonical = |path: &Path| std::fs::canonicalize(path).ok();

    let theirs = crate::definition::executable(path).and_then(|theirs| canonical(&theirs));
    let mine = crate::service::daemon_executable().ok().and_then(|mine| canonical(&mine));

    theirs.is_some() && theirs == mine
}

/// The service actions that apply the service step: a stop first when the definition of an
/// installed service or its daemon changed, because only a fresh start reads them, then a
/// start, which does nothing to a service that already runs.
fn actions(changed: bool) -> &'static [ServiceAction] {
    if changed { &[ServiceAction::Stop, ServiceAction::Start] } else { &[ServiceAction::Start] }
}

/// Installs the official plugin ID quietly, through the same path as `krabb plugin install`.
async fn fetch(id: &str) -> Result<(), Error> {
    let install = PluginInstall {
        ids: vec![id.into()],
        source: None,
        revision: None,
        link: false,
        unstable: false,
        yes: true,
        quiet: true,
    };

    crate::plugins::plugin(PluginCommand::Install(install), false).await?;
    Ok(())
}

/// What still keeps the Krabb from answering when the guide ends, checked in this order.
#[derive(Clone, Copy, Debug)]
enum Ending<'a> {
    Provider,
    Setup(&'a str),
    Service,
    Ready { terminal: bool },
}

/// How the guide ends: whether the Krabb can answer, then the one command to run next.
fn closing(ending: Ending<'_>) -> String {
    match ending {
        Ending::Ready { terminal: true } => {
            "Your Krabb is ready.\nChat with it in the terminal with `krabb tui`.".into()
        }

        Ending::Ready { terminal: false } => {
            "Your Krabb is ready.\nCheck every part with `krabb status`.".into()
        }

        Ending::Provider => "Your Krabb is set up, and it needs a provider to answer.\nAdd one \
                             with `krabb init provider`."
            .into(),

        Ending::Setup("codex") => "Your Krabb is set up, and Codex needs a sign-in to answer.\n\
                                   Sign in with `krabb codex login`."
            .into(),

        Ending::Setup(id) => format!(
            "Your Krabb is set up, and the {id} provider needs setup to answer.\nSet it up with \
             `krabb plugin setup {id}`."
        ),

        Ending::Service => "Your Krabb is set up, and it needs the background service to \
                            answer.\nStart it with `krabb init service`."
            .into(),
    }
}

fn summary(provider: &str, model: &str) -> String {
    if model == "default" {
        format!("Your Krabb thinks with the {provider} provider and its default model.")
    } else {
        format!("Your Krabb thinks with the {provider} provider and the {model} model.")
    }
}

/// The sender ID a typed answer names on CHANNEL, or none when its plugin never reports one like
/// it. WhatsApp names senders without the plus sign people write before a phone number.
fn sender(channel: &str, typed: &str) -> Option<String> {
    let typed = typed.trim();

    let typed = match channel {
        "whatsapp" => typed.trim_start_matches('+'),
        _ => typed,
    };

    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());

    let fits = match channel {
        "telegram" | "whatsapp" => digits(typed),
        "discord" => digits(typed) && typed.len() <= 20,

        // A sender who hides their number is named by their account's UUID instead.
        "signal" => typed.strip_prefix('+').is_some_and(digits) || uuid(typed),

        // Slack documents the first letter and shows only capitals, but fixes no length.
        "slack" => typed.strip_prefix(['U', 'W']).is_some_and(|rest| {
            !rest.is_empty()
                && rest.bytes().all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
        }),

        "line" => typed.strip_prefix('U').is_some_and(|rest| {
            rest.len() == 32 && rest.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        }),

        // Marks that only steer the direction or width of text are neither of these.
        _ => typed
            .chars()
            .all(|character| character.is_ascii_graphic() || character.is_alphanumeric()),
    };

    (fits && !typed.is_empty() && typed.len() <= SENDER_LIMIT).then(|| typed.to_owned())
}

fn uuid(text: &str) -> bool {
    let lengths = text.split('-').map(str::len);

    lengths.eq([8, 4, 4, 4, 12])
        && text.bytes().all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
}

/// The model a typed answer names: KEEP for an empty answer, or a valid model name.
fn typed_model(typed: &str, keep: &str) -> Result<String, String> {
    let typed = typed.trim();

    if typed.is_empty() {
        return Ok(keep.to_owned());
    }

    if usable(typed) { Ok(typed.to_owned()) } else { Err(MODEL.into()) }
}

/// Those of MODELS that hold PART, when there are too many to show and PART is none of them.
fn matching<'a>(models: &'a [String], part: &str) -> Vec<&'a str> {
    if models.len() <= CHOICES || models.iter().any(|model| model == part) {
        return Vec::new();
    }

    let part = part.to_lowercase();
    let found = models.iter().filter(|model| model.to_lowercase().contains(&part));

    found.map(String::as_str).collect()
}

/// Whether NAME is safe to show and save as a model, as `/model` requires.
fn usable(name: &str) -> bool {
    crate::selection::validate(None, Some(name)).is_ok() && !name.contains(char::is_whitespace)
}

/// Model ids PROVIDER lists through its `models` command, none when it has no such command, or why they
/// cannot be read.
/// A running daemon answers with the copy it already runs; otherwise the plugin starts briefly.
async fn listed(
    root: &Path,
    config: &crate::Config,
    provider: &str,
) -> Result<Vec<String>, String> {
    let params = serde_json::json!({"plugin": provider});

    // A running daemon that has the plugin answers; only without one does a copy start here.
    match tokio::time::timeout(LISTING, crate::control_at("model.list", params, root)).await {
        Ok(Ok(Some(value))) => {
            return Ok(value["text"].as_str().map(model_ids).unwrap_or_default());
        }

        Ok(Ok(None)) => {}

        Ok(Err(error)) if error.to_string() == crate::ipc::MODEL_NOT_RUNNING => {}

        Ok(Err(error)) if error.to_string() == crate::ipc::NO_MODEL_LIST => return Ok(Vec::new()),
        Ok(Err(error)) => return Err(crate::sentence(error.to_string())),
        Err(_) => return Err(SLOW.into()),
    }

    let Some(path) = crate::binary_at(provider, root) else {
        return Ok(Vec::new());
    };

    let capability = Some(crate::Capability::Model);

    let mut process = crate::launch(root, path, provider, capability, false, config)
        .await
        .map_err(|error| crate::sentence(error.to_string()))?;

    let mut models = Ok(Vec::new());

    if process.hello.commands.iter().any(|command| command.name == provider) {
        let request = krabb_core::types::Request::call(
            1,
            "command",
            serde_json::json!({"name": provider, "args": ["models"]}),
        );

        models = match tokio::time::timeout(LISTING, process.call(request)).await {
            Ok(Ok(response)) => match response.error {
                Some(error) => Err(crate::sentence(error.message)),

                None => {
                    let value = response.result.unwrap_or_default();

                    Ok(value["text"].as_str().map(model_ids).unwrap_or_default())
                }
            },

            Ok(Err(error)) => Err(crate::sentence(error.to_string())),
            Err(_) => Err(SLOW.into()),
        };
    }

    let _ = process.stop().await;

    models
}

/// Reads the indented `id - name` lines a provider's model list prints, keeping usable ids.
pub(crate) fn model_ids(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|line| line.strip_prefix("  "))
        .filter_map(|line| line.split_once(" - "))
        .map(|(id, _)| id.trim())
        .filter(|id| usable(id))
        .map(str::to_owned)
        .collect()
}

/// The provider and model the top-level configuration selects, without environment overrides.
fn global(config: &crate::Config) -> (String, String) {
    crate::selection::resolve(config, (None, None), (None, None), (None, None))
}

/// The provider and model saved in the configuration, when that provider is installed.
fn configured(root: &Path) -> Result<Option<(String, String)>, Error> {
    let config = crate::load_config_at(root)?;

    let (provider, model) = global(&config);

    Ok(crate::model_plugin_at(root, &provider).is_ok().then_some((provider, model)))
}

/// The selected provider when it is installed and ready to answer.
pub(crate) fn ready_provider(root: &Path) -> Result<Option<String>, Error> {
    let config = crate::load_config_at(root)?;
    let (provider, _) = crate::selection::client(&config, "cli", (None, None));

    Ok(crate::model_plugin_at(root, &provider).is_ok().then_some(provider))
}

/// Ids of installed plugins with CAPABILITY.
fn installed(root: &Path, capability: &str) -> Result<Vec<String>, Error> {
    let lock = crate::load_lock_at(root)?;

    Ok(lock
        .plugins
        .iter()
        .filter(|(_, entry)| entry.capabilities.iter().any(|item| item == capability))
        .map(|(id, _)| id.clone())
        .collect())
}

/// Whether the TUI has tools but the home's saved approval mode refuses every change they try.
fn approval_blocks_tui(config: &crate::Config) -> bool {
    let own = config.clients.get(crate::client::TUI).and_then(|client| client.approval.as_deref());

    config.client_tools(crate::client::TUI) && own.is_none() && config.approval == "off"
}

#[cfg(test)]
mod tests;
