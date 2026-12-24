//! Routers of the tools about new characters ([`crate::tools::npc`]).

use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{ErrorData, tool, tool_router};

use doctor_toolkit::npc::CharacterSpec;

use crate::server::Server;
use crate::tools;

#[tool_router(router = characters_read_router, vis = "pub(crate)")]
impl Server {
    #[tool(
        description = "The characters of the game a new one can be made after: designer name, \
                       kind, name on screen, health, weapon, look. With `character`: what that \
                       one wears and the items of his preset; with `slot`, too, the clothes or \
                       heads he can wear there.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn character_bases(
        &self,
        params: Parameters<tools::npc::CharacterBasesParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("character_bases", move |k| {
            tools::npc::character_bases(k, params.0)
        })
        .await
    }

    #[tool(
        description = "Check a character without the game: his parts and materials, the \
                       animation files, the text of his name, the stream of his place, whether \
                       there is ground under his feet, his conversation. Each item is ok, \
                       problem or not_checked with the reason.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn check_character(
        &self,
        params: Parameters<tools::npc::CheckCharacterParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("check_character", move |k| {
            tools::npc::check_character(k, params.0)
        })
        .await
    }
}

#[tool_router(router = characters_edit_router, vis = "pub(crate)")]
impl Server {
    #[tool(
        description = "Make a new character after one of the game (`character_bases`): name in \
                       the languages of the game, look, role (passer-by, standing, trader, \
                       enemy, crew member), place, health, weapon. One undoable operation; the \
                       answer has `anchors`, the messages and GUIDs his conversation or a \
                       mission is tied to. check_character looks at the result.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn create_character(
        &self,
        params: Parameters<CharacterSpec>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("create_character", move |k| {
            tools::npc::create_character(k, params.0)
        })
        .await
    }
}
