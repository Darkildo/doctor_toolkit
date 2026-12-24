//! The release check and the copies of the player's saves.

use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{ErrorData, tool, tool_router};

use super::Server;
use crate::tools;

#[tool_router(router = release_read_router, vis = "pub(super)")]
impl Server {
    #[tool(
        description = "Can the mod be released? One report over the project, the workspace or a \
                       finished mod `file`: errors (must not be released), warnings and advice, \
                       each with the place, what it does to the player and what to do. Checks \
                       references, dialogues, texts, letters, variables, dependencies, the \
                       description, sources, sizes; installs the mod into a temporary copy of the \
                       game, reads it back, removes it and compares every file. Read-only: the \
                       game is not written and not started.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn release_check(
        &self,
        params: Parameters<tools::release::ReleaseCheckParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("release_check", move |k| {
            tools::release::release_check(k, params.0)
        })
        .await
    }

    #[tool(
        description = "The copies of the player's saves made before launches with mods, the newest \
                       first, and the folders the saves are in. Read-only.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn saves(
        &self,
        params: Parameters<tools::release::SavesParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("saves", move |k| tools::release::saves(k, params.0))
            .await
    }
}

#[tool_router(router = release_game_router, vis = "pub(super)")]
impl Server {
    #[tool(
        description = "Copy the player's saves now, put a copy back (what is there now is copied \
                       first; refused while the game runs) or delete a copy. Putting a copy back \
                       replaces the player's saves: do it only when the person asked for it.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn saves_manage(
        &self,
        params: Parameters<tools::release::SavesManageParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("saves_manage", move |k| {
            tools::release::saves_manage(k, params.0)
        })
        .await
    }
}
