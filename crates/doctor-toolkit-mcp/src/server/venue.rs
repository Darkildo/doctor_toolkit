//! Routers of the tools about new venues ([`crate::tools::venue`]) and new
//! districts ([`crate::tools::district`]).

use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{ErrorData, tool, tool_router};

use doctor_toolkit::level::new_district::DistrictPlan;
use doctor_toolkit::level::new_venue::VenuePlan;

use super::Server;
use crate::tools;

#[tool_router(router = venue_read_router, vis = "pub(super)")]
impl Server {
    #[tool(
        description = "Check a portable city expansion project (version 1, level and 1–32 BlockSpec recipes). Returns bounds, shared edges, reservations, conflicts and source triangle counts. Existing workspace zones are checked when a workspace is open. Terrain is sampled on creation.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn preview_city(
        &self,
        params: Parameters<doctor_toolkit::level::city::Project>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("preview_city", move |k| {
            tools::district::preview_city(k, params.0)
        })
        .await
    }

    #[tool(
        description = "Preview pinned businesses, shelters and mission objectives for a city and its separate campaign recipe. With no workspace only the recipes are checked. Inspect city.conflicts and strategy_checked before recording.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn preview_city_campaign(
        &self,
        params: Parameters<tools::district::CityCampaignParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("preview_city_campaign", move |k| {
            tools::district::preview_city_campaign(k, params.0)
        })
        .await
    }

    #[tool(
        description = "Generate a deterministic city block on a flat rectangle from a BlockSpec. \
                       Returns spec, lots and warnings. Copy any edited lots to spec.pins, then \
                       call create_block with that spec to record the layout. Commercial lots \
                       reserve space only. Terrain and other streams are not checked here.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn preview_block(
        &self,
        params: Parameters<doctor_toolkit::level::block::BlockSpec>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("preview_block", move |_| {
            tools::district::preview_block(params.0)
        })
        .await
    }

    #[tool(
        description = "The venues of a city a new one can be made after: number, name, crime \
                       ring, income, the point in front of the door. `all` lists the others \
                       too, with the reason.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn venue_patterns(
        &self,
        params: Parameters<tools::venue::VenuePatternsParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("venue_patterns", move |k| {
            tools::venue::venue_patterns(k, params.0)
        })
        .await
    }

    #[tool(
        description = "Check a venue without the game: its record, income and owner, the \
                       building, the host that can be intimidated, the name in every language, \
                       the marker of Don's View, the interior, the doors, the ground at the entrance. Each \
                       item is ok, problem or not_checked with the reason.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn check_venue(
        &self,
        params: Parameters<tools::venue::CheckVenueParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("check_venue", move |k| {
            tools::venue::check_venue(k, params.0)
        })
        .await
    }

    #[tool(
        description = "Check a new district without the game: a cell of the world grid loads \
                       it, its land has the collision cars and people need, its graphs are \
                       sound and lie on it, no land of the city is there already.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn check_district(
        &self,
        params: Parameters<tools::district::CheckDistrictParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("check_district", move |k| {
            tools::district::check_district(k, params.0)
        })
        .await
    }
}

#[tool_router(router = venue_edit_router, vis = "pub(super)")]
impl Server {
    #[tool(
        description = "Apply the exact project from preview_city in one workspace undo step. Each block keeps its own stream. Set join_edges to join streets and sidewalks at shared edges of at least 40 m. Business sites and banks do not create strategy venues. Does not deploy to game files.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn create_city(
        &self,
        params: Parameters<doctor_toolkit::level::city::Project>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("create_city", move |k| {
            tools::district::create_city(k, params.0)
        })
        .await
    }

    #[tool(
        description = "Install the exact project and campaign recipes from preview_city_campaign in one workspace undo step. Specify existing only to attach to matching installed shells. New fronts participate in the family war. Mission completion requests an autosave in game. Use a separate profile. No deployment or direct save edits.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn create_city_campaign(
        &self,
        params: Parameters<tools::district::CityCampaignParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("create_city_campaign", move |k| {
            tools::district::create_city_campaign(k, params.0)
        })
        .await
    }

    #[tool(
        description = "Build the city block from preview_block.spec as one undoable workspace edit. \
                       Omit stream for new land with a ring road on water. Set stream for buildings \
                       only on an empty flat site. Verify surrounding geometry and street connections \
                       in the editor. Business reservations do not create venues.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn create_block(
        &self,
        params: Parameters<tools::district::CreateBlockParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("create_block", move |k| {
            tools::district::create_block(k, params.0)
        })
        .await
    }

    #[tool(
        description = "Make a new venue after one of the same city (`venue_patterns`): the \
                       building with collision, interior and people at `entrance`, name in the \
                       languages of the game, owner, income, guards, crime ring, neighbours, a \
                       host to intimidate with a name and words of his own, the marker of Don's \
                       View. The building is moved, not turned. One undoable operation; \
                       check_venue looks at the result.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn create_venue(
        &self,
        params: Parameters<VenuePlan>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("create_venue", move |k| {
            tools::venue::create_venue(k, params.0)
        })
        .await
    }

    #[tool(
        description = "Make new land for a city: flat pieces `land` (or a `model` file) with \
                       collision, `roads` drawn on it with traffic, pavements and `walks` for \
                       passers-by, a net for people who find their own way, a cell of the world \
                       grid that loads it. Heights are those of the land: points of roads and \
                       walks are [x, z]. Choose a place with no land (the sea); `connect` joins \
                       its roads and pavements with graphs of the city. One undoable operation; \
                       check_district looks at the result.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn create_district(
        &self,
        params: Parameters<DistrictPlan>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("create_district", move |k| {
            tools::district::create_district(k, params.0)
        })
        .await
    }
}
