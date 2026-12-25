//! Routers of the tools about new cars ([`crate::tools::car`]).

use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{ErrorData, tool, tool_router};

use crate::server::Server;
use crate::tools;

#[tool_router(router = cars_read_router, vis = "pub(crate)")]
impl Server {
    #[tool(
        description = "The cars of the game a new one can be made after: name, template, stream \
                       of the model, mass, radius of the wheels. With `traffic` (a level): the \
                       lists of cars its districts use, their cars and free cells.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn car_bases(
        &self,
        params: Parameters<tools::car::CarBasesParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("car_bases", move |k| tools::car::car_bases(k, params.0))
            .await
    }

    #[tool(
        description = "Check a car without the game: its model and the meshes of its parts, the \
                       bones and points its template names, the places and the radius of its \
                       wheels, its collision. Each item is ok, problem or not_checked with the \
                       reason.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn check_car(
        &self,
        params: Parameters<tools::car::CheckCarParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("check_car", move |k| tools::car::check_car(k, params.0))
            .await
    }
}

#[tool_router(router = cars_edit_router, vis = "pub(crate)")]
impl Server {
    #[tool(
        description = "Make a new car with its own model after one of the game (`car_bases`). The \
                       file has an object for each part: body, hood, trunk, door_fl, doorwin_fl, \
                       wheel_fl, wheel_fr, wheel_kl, wheel_kr and so on, others go to the body; \
                       it faces +Z, its left side is +X, the ground is Y = 0. Wheels, hinges, \
                       seats, collision and the dented look follow the model. `places` puts cars \
                       into the world, `traffic` into the lists of the districts. One undoable \
                       operation; `dry_run` only tells. check_car looks at the result.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn create_car(
        &self,
        params: Parameters<tools::car::CreateCarParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("create_car", move |k| tools::car::create_car(k, params.0))
            .await
    }
}
