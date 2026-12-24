//! `/weld config`: every mod's settings, to see and to change (design: docs/design/step9e.md, 9e-2). For ops
//! (`weld_api.command.weld`). Built as SteelMC's own commands are, not as a mod's: a mod's command runs inside that mod,
//! from where no other mod can be called.

use serde_json::Value;
use steel_utils::Identifier;
use text_components::TextComponent;
use tokio::sync::oneshot::{self, error::TryRecvError};
use toml_edit::Document;

use crate::command::brigadier::{ArgumentType, CommandNodeBuilder, CommandSyntaxError, SuggestionsBuilder};
use crate::command::execution::{
    CommandResultSuspension, CommandResultSuspensionPoll, CommandSource, CommandSuspensionOrder, SteelCommandContext, SteelCommandRuntime,
    SteelSuggestionContext, argument, literal, suggest_list,
};
use crate::command::registration::CommandRegistration;

use super::commands::red;
use super::lock;
use super::settings_file::{Declared, shown, to_json};
use super::settings_live::{Live, Report, live, shown_text};

pub(crate) const NAME: &str = "weld";
/// A value is cut to this many characters in a mod's list.
const SHORT: usize = 80;

type Builder = CommandNodeBuilder<CommandSource, SteelCommandRuntime>;
type Context = SteelCommandContext<CommandSource>;

/// `/weld config <mod> <setting> set <value>`, if any mod has settings, `/weld locate biome <name>`, `/weld go <dimension>` and `/weld worn`, the one
/// that's for everyone.
pub(crate) fn registration() -> Option<CommandRegistration<CommandSource>> {
    super::registered()?;
    // SteelMC's own tests have none, and count the commands there are.
    let live = Some(live()?).filter(|live| !lock(&live.mods).is_empty());
    let registration = CommandRegistration::new(Identifier::new("weld_api", NAME), move |_| {
        let mut root = literal(NAME).then(super::biome_command::locate()).then(super::biome_command::go());
        if !super::worn::slots().defs.is_empty() {
            root = root.then(super::worn_command::worn());
        }
        match live {
            Some(live) => root.then(config(live)),
            None => root,
        }
    });
    let ops = [vec!["locate"], vec!["go"], vec!["config"], vec!["worn", "of"]];
    let there = |path: &[&str]| match path[0] {
        "config" => live.is_some(),
        "worn" => !super::worn::slots().defs.is_empty(),
        _ => true,
    };
    Some(ops.into_iter().filter(|p| there(p)).fold(registration.default_access(), CommandRegistration::subcommand_permission))
}

fn config(live: &'static Live) -> Builder {
    let mut root = literal("config").executes(move |ctx: &Context| Ok(list_mods(live, ctx.source())));
    for m in lock(&live.mods).iter() {
        let owner = m.owner;
        let names: Vec<String> = m.declared.iter().map(|d| d.spec.name.clone()).collect();
        let setting = argument("setting", ArgumentType::word())
            .suggests(move |_: &SteelSuggestionContext<'_, CommandSource>, builder: &mut SuggestionsBuilder<'_>| suggest_list(builder, names.clone()))
            .executes(move |ctx: &Context| show(live, owner, ctx))
            .then(
                literal("set").then(
                    argument("value", ArgumentType::greedy_string())
                        .suggests(move |_: &SteelSuggestionContext<'_, CommandSource>, builder: &mut SuggestionsBuilder<'_>| suggest_values(live, owner, builder))
                        .executes_suspended(move |ctx: &Context| {
                            let name = ctx.string("setting")?;
                            let new = with(live, owner, name, |d| typed(d, ctx.string("value")?).map_err(red))??;
                            change(live, owner, name, Some(new), ctx)
                        }),
                ),
            )
            .then(literal("reset").executes_suspended(move |ctx: &Context| change(live, owner, ctx.string("setting")?, None, ctx)));
        root = root.then(literal(owner).executes(move |ctx: &Context| Ok(list_settings(live, owner, ctx.source()))).then(setting));
    }
    root
}

pub(super) fn say(source: &CommandSource, line: &str) {
    #[cfg(test)]
    super::commands::tests::note(line);
    source.send_success(&TextComponent::plain(line.to_owned()), false);
}

/// What a `/reload` did to the settings.
pub(crate) fn tell(source: &CommandSource, report: &Report) {
    for line in &report.done {
        say(source, line);
    }
    for line in &report.wrong {
        #[cfg(test)]
        super::commands::tests::note(&format!("red: {line}"));
        source.send_failure(TextComponent::plain(line.clone()));
    }
}

/// Looks at a setting.
fn with<R>(live: &Live, owner: &str, name: &str, f: impl FnOnce(&Declared) -> R) -> Result<R, CommandSyntaxError> {
    let mods = lock(&live.mods);
    let found = mods.iter().find(|m| m.owner == owner).and_then(|m| m.declared.iter().find(|d| d.spec.name == name));
    found.map(f).ok_or_else(|| red(format!("{owner} has no setting `{name}`")))
}

fn list_mods(live: &Live, source: &CommandSource) -> i32 {
    let lines: Vec<String> = lock(&live.mods).iter().map(|m| format!("{} ({})", m.owner, m.declared.len())).collect();
    say(source, &format!("Mods with settings: {}. See one's with /weld config <mod>", lines.join(", ")));
    count(lines.len())
}

fn count(n: usize) -> i32 {
    i32::try_from(n).unwrap_or(i32::MAX)
}

/// `radius = 8`, and what it will be if a change waits.
fn line(d: &Declared, cut: usize) -> String {
    let short = |json: &str| {
        let text = shown_text(json);
        if text.chars().count() > cut { text.chars().take(cut).collect::<String>() + "..." } else { text }
    };
    let next = d.next.as_deref().map(|n| format!(" ({} from the next start)", short(n))).unwrap_or_default();
    format!("{} = {}{next}", d.spec.name, short(&d.value))
}

fn list_settings(live: &Live, owner: &str, source: &CommandSource) -> i32 {
    let lines: Vec<String> =
        lock(&live.mods).iter().find(|m| m.owner == owner).map(|m| m.declared.iter().map(|d| line(d, SHORT)).collect()).unwrap_or_default();
    say(source, &format!("Settings of {owner}:"));
    for l in &lines {
        say(source, &format!("  {l}"));
    }
    count(lines.len())
}

fn show(live: &Live, owner: &str, ctx: &Context) -> Result<i32, CommandSyntaxError> {
    let lines = with(live, owner, ctx.string("setting")?, |d| {
        let mut lines = vec![line(d, usize::MAX)];
        lines.extend(d.spec.help.lines().map(|l| format!("  {}", l.trim_end())));
        let mut notes = d.spec.notes(&d.default, d.waits());
        if d.default.is_object() {
            notes = format!("Default: {}. {notes}", shown(&d.default));
        }
        lines.push(format!("  {}", notes.trim_end()));
        lines
    })?;
    for l in &lines {
        say(ctx.source(), l);
    }
    Ok(1)
}

/// What was typed as a value: TOML; for a text setting the text itself, unless it's quoted.
fn typed(d: &Declared, text: &str) -> Result<Value, String> {
    let text = text.trim();
    if d.default.is_string() && !text.starts_with(['"', '\'']) {
        return Ok(Value::String(text.to_owned()));
    }
    let wrong = |why: &str| format!("`{text}` isn't a value: {why} (one that works: `{}`)", shown(&d.default));
    let doc = Document::parse(format!("v = {text}")).map_err(|e| wrong(e.message().lines().next().unwrap_or_default()))?;
    match doc.as_table().get("v") {
        Some(item) if doc.as_table().len() == 1 => to_json(item).map_err(|e| wrong(&format!("it {e}"))),
        _ => Err(wrong("only one value, on one line")),
    }
}

/// The values a setting allows, when there are few; what's typed before says which setting.
fn suggest_values(live: &Live, owner: &str, builder: &mut SuggestionsBuilder<'_>) {
    let before = &builder.input()[..builder.input().len() - builder.remaining().len()];
    let Some(name) = before.split_whitespace().rev().nth(1) else { return };
    let values = with(live, owner, name, |d| match &d.default {
        Value::Bool(_) => vec!["true".to_owned(), "false".to_owned()],
        _ if !d.spec.one_of.is_empty() => d.spec.one_of.clone(),
        other => vec![other.as_str().map_or_else(|| shown(other), str::to_owned)],
    });
    suggest_list(builder, values.unwrap_or_default());
}

fn change(live: &Live, owner: &'static str, name: &str, new: Option<Value>, ctx: &Context) -> Result<Changing, CommandSyntaxError> {
    let report = live.set(owner, name, new).map_err(|e| {
        #[cfg(test)]
        super::commands::tests::note(&format!("red: {e}"));
        red(e)
    })?;
    Ok(Changing { source: ctx.source().clone(), report })
}

/// A `set` or `reset` waiting for its job. If nobody waits any more, the job still finishes.
struct Changing {
    source: CommandSource,
    report: oneshot::Receiver<Report>,
}

impl CommandResultSuspension for Changing {
    fn order(&self) -> CommandSuspensionOrder {
        CommandSuspensionOrder::Global
    }

    fn poll(&mut self) -> CommandResultSuspensionPoll {
        let report = match self.report.try_recv() {
            Ok(report) => report,
            Err(TryRecvError::Empty) => return CommandResultSuspensionPoll::Pending,
            Err(TryRecvError::Closed) => return CommandResultSuspensionPoll::Ready(Err(red("The change was lost (see the server log)"))),
        };
        for line in &report.done {
            #[cfg(test)]
            super::commands::tests::note(line);
            self.source.send_success(&TextComponent::plain(line.clone()), true);
        }
        CommandResultSuspensionPoll::Ready(if report.wrong.is_empty() {
            Ok(1)
        } else {
            let why = report.wrong.join("\n");
            #[cfg(test)]
            super::commands::tests::note(&format!("red: {why}"));
            Err(red(why))
        })
    }
}
