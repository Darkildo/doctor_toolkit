//! Routers of the tools about music, sounds of levels and tables of voice
//! lines ([`crate::tools::sounds`]).

use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{ErrorData, tool, tool_router};

use crate::server::Server;
use crate::tools;

#[tool_router(router = sounds_read_router, vis = "pub(crate)")]
impl Server {
    #[tool(
        description = "The music and radio of the game as its scripts list them: songs of every \
                       station by day and night, advertisements, news, lines of the DJs, music of \
                       buildings, the music of fights with its marks. edit_music changes them \
                       (`--allow-edits`).",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn music(
        &self,
        params: Parameters<tools::sounds::MusicParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("music", move |k| tools::sounds::music(k, params.0))
            .await
    }

    #[tool(
        description = "Write a table (CSV) of the voice lines of the game — line, voice, length, \
                       texts by language, an empty column for the recording — into the output \
                       folder, to fill in for a dub or a translation. voice_import takes it back.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn voice_table(
        &self,
        params: Parameters<tools::sounds::VoiceTableParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("voice_table", move |k| {
            tools::sounds::voice_table(k, params.0)
        })
        .await
    }
}

#[tool_router(router = sounds_edit_router, vis = "pub(crate)")]
impl Server {
    #[tool(
        description = "Change the music or the radio: replace a recording (the lengths in the \
                       scripts follow), add one to a list, take one out, or add a radio station \
                       to a city. `music` shows the lists. One undoable operation.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn edit_music(
        &self,
        params: Parameters<tools::sounds::EditMusicParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("edit_music", move |k| {
            tools::sounds::edit_music(k, params.0)
        })
        .await
    }

    #[tool(
        description = "Add a sound to a level: the recording, its sound in a bank (or a streamed \
                       one) and the object that plays it at a place — always, on a message, or \
                       while the player is in a box. Without a file it plays a sound the game \
                       has. One undoable operation.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn add_level_sound(
        &self,
        params: Parameters<doctor_toolkit::level_sound::LevelSound>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("add_level_sound", move |k| {
            tools::sounds::add_level_sound(k, params.0)
        })
        .await
    }

    #[tool(
        description = "Put a table of voice lines (voice_table) and a folder of recordings into \
                       the workspace as one operation: sounds and subtitles. The answer says \
                       what is missing; `check` only reports.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn voice_import(
        &self,
        params: Parameters<tools::sounds::VoiceImportParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("voice_import", move |k| {
            tools::sounds::voice_import(k, params.0)
        })
        .await
    }
}
