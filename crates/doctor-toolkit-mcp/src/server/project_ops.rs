use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{ErrorData, tool, tool_router};

use super::Server;
use crate::tools::project_ops as ops;

#[tool_router(router = project_ops_read_router, vis = "pub(super)")]
impl Server {
    #[tool(
        description = "Search files of the server project (--project) by resource name, ID, path or literal text. Returns snippets, line numbers and unread files.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn project_search(
        &self,
        params: Parameters<ops::SearchParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("project_search", move |k| ops::project_search(k, params.0))
            .await
    }

    #[tool(
        description = "Read the mod base recorded in the server project (--project) and compare it with installed and applied mods.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn project_base(&self) -> Result<CallToolResult, ErrorData> {
        self.run("project_base", ops::project_base).await
    }
}

#[tool_router(router = project_ops_edit_router, vis = "pub(super)")]
impl Server {
    #[tool(
        description = "Record the mods actually written to the game in the server project (--project). Replaces its mod base in project.toml.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn project_base_record(&self) -> Result<CallToolResult, ErrorData> {
        self.run("project_base_record", ops::project_base_record)
            .await
    }
}

#[tool_router(router = project_ops_game_router, vis = "pub(super)")]
impl Server {
    #[tool(
        description = "Arrange installed mods to match the server project base and write them into the stopped game. Keeps the previous arrangement as a set. No force or code approval.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn project_base_apply(&self) -> Result<CallToolResult, ErrorData> {
        self.run("project_base_apply", ops::project_base_apply)
            .await
    }
}
