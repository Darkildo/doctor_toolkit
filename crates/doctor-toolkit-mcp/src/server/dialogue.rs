//! Routers of the conversation tools ([`crate::tools::dialogue`]).

use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{ErrorData, tool, tool_router};

use super::Server;
use crate::tools;

#[tool_router(router = dialogue_read_router, vis = "pub(super)")]
impl Server {
    #[tool(
        description = "Read a conversation (dlg) as a text: who says what in a language, the \
                       answers and where each leads, conditions and variables, who starts it, and \
                       what is wrong with it (no way out, nodes never reached, missing texts and \
                       recordings, unknown variables). With `answers` it is played without the \
                       game. The node numbers are those `dialogue_edit` takes.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn dialogue_read(
        &self,
        params: Parameters<tools::dialogue::DialogueReadParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("dialogue_read", move |k| {
            tools::dialogue::dialogue_read(k, params.0)
        })
        .await
    }
}

#[tool_router(router = dialogue_edit_router, vis = "pub(super)")]
impl Server {
    #[tool(
        description = "Make a new conversation from a script: lines of `player` and `npc` (new \
                       words in every language with a recording, or a speech event of the game), \
                       choices of up to four answers, conditions, results; its stream, tree, \
                       strings, voice lines and the logic object that starts it are recorded as \
                       one undoable operation.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn dialogue_new(
        &self,
        params: Parameters<tools::dialogue::DialogueNewParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("dialogue_new", move |k| {
            tools::dialogue::dialogue_new(k, params.0)
        })
        .await
    }

    #[tool(
        description = "Change the tree of a conversation: add lines, choices, answers, conditions, \
                       assignments and flags, link branches, remove nodes (what led to them is \
                       repaired), move and remove answers. New texts and words get their strings \
                       and voice lines. One undoable operation; the answer names new issues.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn dialogue_edit(
        &self,
        params: Parameters<tools::dialogue::DialogueEditParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("dialogue_edit", move |k| {
            tools::dialogue::dialogue_edit(k, params.0)
        })
        .await
    }

    #[tool(
        description = "Let the logic of a level start a conversation: give it to a character \
                       (CommonNPC), a ChangeNPCSettings or a ChangeDialog, or make a new \
                       ChangeNPCSettings that gives it on a message; the messages the character \
                       sends for the results are set too. One undoable operation.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn dialogue_start(
        &self,
        params: Parameters<tools::dialogue::DialogueStartParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("dialogue_start", move |k| {
            tools::dialogue::dialogue_start(k, params.0)
        })
        .await
    }
}
