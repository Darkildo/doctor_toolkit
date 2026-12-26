//! All the models of one object in one scene: the mesh of every state of a
//! metamodel (intact, destroyed, far away), each an object named for the
//! state it belongs to ([`crate::import::objects`]). The import reads the
//! names and brings every object back to the mesh it came from.

use super::gltf::{AssetSource, SceneModel};
use crate::game::GameInstance;
use crate::import::{objects, states};
use crate::resource::mesh::{Model, TYPE_MESH, TYPE_MESH_VOLATILE};
use crate::resource::metamodel::MetaModel;
use crate::scene::Scene;
use crate::workspace::Workspace;
use crate::{Error, Result};

/// A mesh of a metamodel under its name in the exported file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateMesh {
    /// `name@State`, or the name alone when the metamodel has one mesh.
    pub object: String,
    /// Ids of its resource in the stream of the metamodel, or of one the
    /// workspace adds there.
    pub mesh: [u32; 4],
}

/// The meshes of metamodel `resource` that are in its stream or added to it
/// by the workspace, each once, under the first state that draws it. Pictures for the minimap are left
/// out; a metamodel without states with a mesh gives the meshes it refers
/// to. The second value names meshes that are not in the stream.
pub fn state_meshes(
    game: &GameInstance,
    workspace: Option<&Workspace>,
    stream: usize,
    resource: usize,
) -> Result<(Vec<StateMesh>, Vec<String>)> {
    let data = current(game, workspace, stream, resource)?;
    let meta = MetaModel::parse(&data)?;
    let (mut out, mut missing): (Vec<StateMesh>, Vec<String>) = Default::default();
    let mut add = |r: usize, tag: Option<(&str, Option<usize>)>| -> Result<()> {
        let ids = meta.resources[r].ids.map(|h| h.0);
        if out.iter().any(|o| o.mesh == ids) {
            return Ok(());
        }
        match load(game, workspace, stream, ids)? {
            Some(model) => out.push(StateMesh {
                object: match tag {
                    Some((state, nth)) => objects::tagged(&model.name, state, nth),
                    None => model.name,
                },
                mesh: ids,
            }),
            None => {
                let id = format!("{:08x}", ids[3]);
                if !missing.contains(&id) {
                    missing.push(id);
                }
            }
        }
        Ok(())
    };
    let states = states::states(&meta, &states::StateChoice::Intact)?;
    for state in &states {
        for (n, &r) in state.meshes.iter().enumerate() {
            let nth = (state.meshes.len() > 1).then_some(n + 1);
            add(r, Some((&state.name, nth)))?;
        }
    }
    if states.is_empty() {
        for (r, reference) in meta.resources.iter().enumerate() {
            if reference.type_id.0 == TYPE_MESH {
                add(r, None)?;
            }
        }
    }
    if let [only] = &mut out[..] {
        only.object = objects::untagged(&only.object);
    }
    Ok((out, missing))
}

/// The scene of every mesh of metamodel `resource` as the workspace has
/// them, with materials, textures and the skeleton from `assets`.
pub fn metamodel_scene(
    game: &GameInstance,
    workspace: Option<&Workspace>,
    stream: usize,
    resource: usize,
    assets: &mut dyn AssetSource,
) -> Result<Scene> {
    let (meshes, missing) = state_meshes(game, workspace, stream, resource)?;
    if meshes.is_empty() {
        return Err(Error::InvalidArgument(
            "the metamodel shows no mesh of its stream".into(),
        ));
    }
    let models: Vec<Model> = meshes
        .iter()
        .filter_map(|m| load(game, workspace, stream, m.mesh).transpose())
        .collect::<Result<_>>()?;
    let named: Vec<SceneModel<'_>> = models
        .iter()
        .zip(&meshes)
        .map(|(model, m)| SceneModel {
            name: m.object.clone(),
            ..SceneModel::new(model)
        })
        .collect();
    let mut scene = crate::scene::game::build(&named, None, &[], assets)?;
    for part in &mut scene.parts {
        // Formats that name parts and not objects (FBX) keep the state too.
        if let Some(tag) = objects::tag_of(&part.object)
            && objects::tag_of(&part.name).is_none()
        {
            part.name = format!("{}{}{tag}", part.name, objects::MARK);
            part.geometry.name.clone_from(&part.name);
        }
    }
    if !missing.is_empty() {
        scene.warnings.push(format!(
            "{} mesh(es) of the metamodel are in other streams and not in the file: {}",
            missing.len(),
            missing.join(", ")
        ));
    }
    Ok(scene)
}

fn current(
    game: &GameInstance,
    workspace: Option<&Workspace>,
    stream: usize,
    resource: usize,
) -> Result<Vec<u8>> {
    match workspace {
        Some(ws) => ws.current_data(game, stream, resource),
        None => game.open_stream(stream)?.resource_data(resource),
    }
}

/// The mesh with these ids as the workspace has it; `None` when neither the
/// stream nor the workspace holds it.
fn load(
    game: &GameInstance,
    workspace: Option<&Workspace>,
    stream: usize,
    ids: [u32; 4],
) -> Result<Option<Model>> {
    let file = game.open_stream(stream)?;
    let layout = file.layout();
    let name = game.streams()[stream].stream_name();
    let find = |type_id: u32, is: &dyn Fn([u32; 4]) -> bool| -> Result<Option<Vec<u8>>> {
        let added = workspace.and_then(|ws| {
            let changes = ws.changes().filter(|c| !c.removed && c.key.stream == name);
            let mut found = changes.filter(|c| c.key.type_id == type_id && is(c.key.ids));
            found.next().map(|c| ws.data(&c.key))
        });
        if let Some(data) = added {
            return data;
        }
        (layout.resources.iter())
            .position(|r| r.header.type_id == type_id && is(r.header.ids))
            .map(|i| current(game, workspace, stream, i))
            .transpose()
    };
    let Some(data) = find(TYPE_MESH, &|i| i == ids)? else {
        return Ok(None);
    };
    let volatile = find(TYPE_MESH_VOLATILE, &|i| i[3] == !ids[3])?.unwrap_or_default();
    Model::parse(&data, &volatile).map(Some)
}
