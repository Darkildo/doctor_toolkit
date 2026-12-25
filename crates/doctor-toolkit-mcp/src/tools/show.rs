//! `show_in_game`: the changes of the workspace put into the running game
//! without a restart of the level ([`doctor_toolkit::live::show`]).

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use doctor_toolkit::live::show::{self, Options, State};

use super::Output;
use super::live::connect_for_write;
use crate::state::{ToolResult, Toolkit, fail};

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct ShowInGameParams {
    /// Only changes whose key (`stream:type:ids`) contains this text; the
    /// others stay as they are in the game [default: every change, and those
    /// undone in the workspace are taken back].
    #[serde(default)]
    pub only: Option<String>,
}

pub fn show_in_game(kit: &Toolkit, p: ShowInGameParams) -> ToolResult<Output> {
    let Some(ws) = kit.workspace()? else {
        return fail("there is no workspace: nothing to show");
    };
    let mut client = connect_for_write(kit)?;
    super::debug::refuse_while_stopped(&mut client)?;
    let report = show::show(&mut client, &kit.game, &ws, &Options { only: p.only })?;
    let items: Vec<Value> = report
        .items
        .iter()
        .map(|i| {
            let mut line = json!(i);
            if let State::Later { why } = i.state {
                line["reason"] = json!(why.text());
            }
            line
        })
        .collect();
    Ok(Output::Json(json!({
        "in_game": report.in_game(),
        "after_level_restart": report.later(),
        "changes": items,
        "standing": report.standing,
        "held_bytes": report.held,
        "note": "`shown` is in the running game now, `later` needs `apply` and the level loaded \
                 again, for the `reason` given. The game files are not changed",
    })))
}
