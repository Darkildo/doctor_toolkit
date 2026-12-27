use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{ErrorData, tool, tool_router};

use super::Server;
use crate::tools::quality as ops;

#[tool_router(router = quality_read_router, vis = "pub(super)")]
impl Server {
    #[tool(
        description = "Preview current city streaming budgets and experimental outdoor LOD distance caps. Optional preset and overrides are checked without writing.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn world_grid_quality(
        &self,
        params: Parameters<ops::SettingsParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("world_grid_quality", move |k| {
            ops::world_grid_quality(k, params.0)
        })
        .await
    }

    #[tool(
        description = "Capture the last 120 present intervals and current memory counters into server slot A or B. Compare only matching live game conditions, without resetting counters or writing to the game.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn live_compare(
        &self,
        params: Parameters<ops::CompareParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("live_compare", move |k| ops::live_compare(k, params.0))
            .await
    }
}

#[tool_router(router = quality_edit_router, vis = "pub(super)")]
impl Server {
    #[tool(
        description = "Record streaming budgets and experimental distance caps in one undoable workspace edit. Preset stock restores original PC values. Never applies to game files.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn set_world_grid_quality(
        &self,
        params: Parameters<ops::SettingsParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("set_world_grid_quality", move |k| {
            ops::set_world_grid_quality(k, params.0)
        })
        .await
    }
}
