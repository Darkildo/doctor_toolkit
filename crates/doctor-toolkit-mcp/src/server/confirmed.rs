use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{ErrorData, tool, tool_router};

use super::Server;
use crate::tools::confirmed as ops;

#[tool_router(router = preview_router, vis = "pub(super)")]
impl Server {
    #[tool(
        description = "Preview permanently forgetting the oldest applied workspace operations. Reports the undo range and unused payloads, keeps current edits and redo. With --allow-edits returns a single-use preview_id for forget_history.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn preview_forget_history(
        &self,
        params: Parameters<ops::HistoryParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let previews = self.previews.clone();
        self.run("preview_forget_history", move |kit| {
            ops::preview_forget_history(kit, &previews, params.0)
        })
        .await
    }

    #[tool(
        description = "List DemographicRegion traffic limits under level. Preview cars or pedestrians for an exact region GUID and period (day, night, both, weather, all). Inherited maxima (-1) and disabled maxima (0) stay unchanged. A complete preview of one changing region returns a single-use preview_id with --allow-edits.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn traffic_density(
        &self,
        params: Parameters<ops::TrafficParams>,
    ) -> Result<CallToolResult, ErrorData> {
        let previews = self.previews.clone();
        self.run("traffic_density", move |kit| {
            ops::traffic_density(kit, &previews, params.0)
        })
        .await
    }
}

#[tool_router(router = confirm_router, vis = "pub(super)")]
impl Server {
    #[tool(
        description = "Irreversible. Ask the user after preview_forget_history. Pass its preview_id and confirm=true to forget exactly those operations. confirm=false cancels. Any changed history or estimate requires a new preview.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn forget_history(
        &self,
        params: Parameters<ops::Confirmation>,
    ) -> Result<CallToolResult, ErrorData> {
        let previews = self.previews.clone();
        self.run("forget_history", move |kit| {
            ops::forget_history(kit, &previews, params.0)
        })
        .await
    }

    #[tool(
        description = "Confirm exactly one region's traffic_density preview with preview_id and confirm=true. False cancels. Records one undoable workspace change after rechecking district and limits. Game files stay untouched.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn set_traffic_density(
        &self,
        params: Parameters<ops::Confirmation>,
    ) -> Result<CallToolResult, ErrorData> {
        let previews = self.previews.clone();
        self.run("set_traffic_density", move |kit| {
            ops::set_traffic_density(kit, &previews, params.0)
        })
        .await
    }
}
