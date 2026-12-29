//! Routers of the tools about the tables of the balance
//! ([`crate::tools::balance`]).

use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{ErrorData, tool, tool_router};

use crate::server::Server;
use crate::tools;

#[tool_router(router = balance_read_router, vis = "pub(crate)")]
impl Server {
    #[tool(
        description = "The balance of the game as tables: weapons (all levels side by side), \
                       explosives and melee, licences, skills, characters and people, crew, \
                       families, venues, rings, prices, vehicles, police, police_rules. Rows are things by \
                       name, columns are numbers with a unit, bounds and whether the meaning is \
                       confirmed. Shows the number now, that of the game, and with `compare` \
                       that of another mod. `csv` gives the table as text.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn balance(
        &self,
        params: Parameters<tools::balance::BalanceParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("balance", move |k| tools::balance::balance(k, params.0))
            .await
    }
}

#[tool_router(router = balance_edit_router, vis = "pub(crate)")]
impl Server {
    #[tool(
        description = "Change cells of the tables of `balance`: a number, a factor or an addition \
                       for every cell chosen by rows and columns, or `revert` to the number of \
                       the game; or a whole table edited as CSV. Bounds are checked, copies of a \
                       number the game keeps elsewhere follow. One undoable operation; `dry_run` \
                       only says.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn set_balance(
        &self,
        params: Parameters<tools::balance::SetBalanceParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("set_balance", move |k| {
            tools::balance::set_balance(k, params.0)
        })
        .await
    }
}
