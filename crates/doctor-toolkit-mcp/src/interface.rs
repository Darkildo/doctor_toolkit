//! Routers of the tools about menus, screens and the HUD
//! ([`crate::tools::screens`]).

use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{ErrorData, tool, tool_router};

use crate::server::Server;
use crate::tools;

#[tool_router(router = screens_read_router, vis = "pub(crate)")]
impl Server {
    #[tool(
        description = "The interface of the game (Flash movies in apx files): menus, screens, the \
                       HUD. `what`: `list` the movies; `show` one as JSON: clips, frames, texts, \
                       pictures, exported names, scripts as text; `picture`: a frame drawn as PNG \
                       with the places of its instances (scripts do not run); `check`: missing \
                       pictures, clips and frames, letters no font draws, texts longer than \
                       their fields.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn screens(
        &self,
        params: Parameters<tools::screens::ScreensParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("screens", move |k| tools::screens::screens(k, params.0))
            .await
    }
}

#[tool_router(router = screens_edit_router, vis = "pub(crate)")]
impl Server {
    #[tool(
        description = "Change and add menus, screens and HUD elements. `do`: `menu_item` (a new \
                       item of the pause menu that opens a screen or runs a script), \
                       `hud_element` (a text on the HUD that follows health, money, an \
                       expression, or a counter that messages change), `screen` (a new screen \
                       with a heading, a text and buttons, opened by its tag or by a message), \
                       `words` (the texts of a field in every language), `edit` (a list of edits \
                       of one movie: clip, text, picture, box, place, move, remove, set_text, \
                       frames, label, script, replace_script). One undoable operation with its \
                       diff; look at the result with `screens`.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn edit_screens(
        &self,
        params: Parameters<tools::screens::EditScreensParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("edit_screens", move |k| {
            tools::screens::edit_screens(k, params.0)
        })
        .await
    }
}
