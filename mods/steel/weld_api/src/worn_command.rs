//! `/weld worn`: what you wear in the extra slots (step9k.md). `/weld worn of <player>` says it of someone else, and `clear [slot]` empties them, for
//! ops (`weld_api.command.weld.worn.of`).

use steel_utils::translations;
use text_components::TextComponent;

use crate::command::brigadier::{ArgumentType, CommandNodeBuilder, CommandSyntaxError, SuggestionsBuilder};
use crate::command::execution::{
    CommandSource, SteelArgumentType, SteelCommandContext, SteelCommandRuntime, SteelSuggestionContext, argument, literal, suggest_list,
};
use crate::player::Player;

use super::commands::red;
use super::settings_command::say;
use super::worn;

type Context = SteelCommandContext<CommandSource>;

pub(super) fn worn() -> CommandNodeBuilder<CommandSource, SteelCommandRuntime> {
    let slot = argument("slot", ArgumentType::greedy_string())
        .suggests(|_: &SteelSuggestionContext<'_, CommandSource>, builder: &mut SuggestionsBuilder<'_>| {
            suggest_list(builder, worn::slots().defs.iter().map(|d| d.name.clone()).collect::<Vec<_>>());
        })
        .executes(|ctx: &Context| clear(ctx, Some(ctx.string("slot")?.trim())));
    let player = argument("player", SteelArgumentType::player())
        .executes(|ctx: &Context| {
            let player = ctx.player("player")?;
            say(ctx.source(), &format!("{} wears:", player.gameprofile.name()));
            Ok(show(ctx, &player))
        })
        .then(literal("clear").executes(|ctx: &Context| clear(ctx, None)).then(slot));
    literal("worn")
        .executes(|ctx: &Context| {
            let player = ctx.source().player().ok_or_else(|| CommandSyntaxError::dynamic(TextComponent::from(&translations::PERMISSIONS_REQUIRES_PLAYER)))?;
            Ok(show(ctx, player))
        })
        .then(literal("of").then(player))
}

fn show(ctx: &Context, player: &Player) -> i32 {
    let lines = worn::lines(player);
    for line in &lines {
        ctx.source().send_success(line, false);
    }
    i32::try_from(lines.len()).unwrap_or(i32::MAX)
}

fn clear(ctx: &Context, slot: Option<&str>) -> Result<i32, CommandSyntaxError> {
    let player = ctx.player("player")?;
    let n = worn::clear(&player, slot).map_err(red)?;
    say(ctx.source(), &format!("Took {n} item{} from what {} wears", if n == 1 { "" } else { "s" }, player.gameprofile.name()));
    Ok(i32::try_from(n).unwrap_or(i32::MAX))
}
