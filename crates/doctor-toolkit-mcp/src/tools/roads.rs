//! `graph_roads`: a vehicle graph from the lines of its roads (stage 89).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;

use doctor_toolkit::level::roads;
use doctor_toolkit::resource::graph::road::RoadPlan;

use super::edit::finish;
use super::{Output, ToolError, ToolResult};
use crate::state::Toolkit;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct GraphRoadsParams {
    /// The stream the graph goes into: one loaded together with the ground
    /// under the roads, of the game or made with `add_stream`.
    pub stream: String,
    #[serde(flatten)]
    pub plan: PlanParam,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct PlanParam {
    /// The roads; may be left out when there are parking places.
    #[serde(default)]
    pub roads: Vec<RoadParam>,
    /// Places where parked cars may stand.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parking: Vec<ParkingParam>,
    /// Longest link in metres; longer stretches get nodes between (default 20).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spacing: Option<f32>,
    /// Points this close are one node: that is how roads meet (default 1 m).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge: Option<f32>,
    /// Where the roads meet vehicle graphs that exist: links both ways, so
    /// that traffic drives over. Without them cars stay on the new roads.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub connect: Vec<ConnectionParam>,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct ParkingParam {
    /// The point of the ground under the middle of the car, `[x, y, z]`.
    pub position: [f32; 3],
    /// Where its front looks, degrees: 0 is +Z, 90 is +X.
    #[serde(default)]
    pub heading: f32,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct RoadParam {
    /// Points on the middle of the road, `[x, y, z]`, on the ground.
    pub points: Vec<[f32; 3]>,
    /// Join the last point with the first one.
    #[serde(default)]
    pub closed: bool,
    /// Cars drive only from the first point to the last.
    #[serde(default)]
    pub one_way: bool,
    /// Lanes in each direction, 1 to 3 (default 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lanes: Option<u8>,
    /// Speed of the cars in m/s (default by the lanes: 6.7, 11.2, 20.1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<f32>,
    /// Ordinary traffic does not drive here, only chasing cars.
    #[serde(default)]
    pub no_traffic: bool,
    /// Chasing cars do not drive here.
    #[serde(default)]
    pub no_chase: bool,
    /// Cars drive here but none appears here.
    #[serde(default)]
    pub no_spawn: bool,
}

#[derive(Debug, Serialize, Deserialize, JsonSchema)]
pub struct ConnectionParam {
    /// A point of the new roads (their nearest node is taken).
    pub point: [f32; 3],
    /// The other vehicle graph: a resource key of type `graph`.
    pub graph: String,
    /// Its node; the one nearest to the point when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<u16>,
}

pub fn graph_roads(kit: &Toolkit, p: GraphRoadsParams) -> ToolResult<Output> {
    let plan: RoadPlan = serde_json::to_value(&p.plan)
        .and_then(serde_json::from_value)
        .map_err(|e| ToolError(format!("the plan of the roads is wrong: {e}")))?;
    let mut access = kit.write_workspace(&format!("graph_roads: {}", p.stream))?;
    let ws = &mut access.ws;
    // New streams of the workspace are streams like the others.
    let game = ws.stage(&kit.game)?;
    let since = ws.head();
    let added = roads::add_roads(&game, kit.resources(), ws, &p.stream, &plan)?;
    let label = format!("Add roads {}", added.key);
    finish(
        ws,
        since,
        &label,
        json!({
            "added": added.key.to_string(),
            "parking": added.parking.iter().map(ToString::to_string).collect::<Vec<_>>(),
            "nodes": added.nodes,
            "links": added.links,
            "connections": added.connections.iter().map(|(own, key, node, length)| json!({
                "node": own, "graph": key.to_string(), "its_node": node, "metres": length,
            })).collect::<Vec<_>>(),
            "streams": added.streams,
        }),
    )
}
