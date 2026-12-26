//! Share finished CPU data across level/cutscene loads. Renderer identifiers
//! such as a mesh id are local to the game and are not content identities.
use super::*;
use crate::render::cache::{Cache, Key, digest};
use doctor_toolkit::level::TYPE_TREE;
use doctor_toolkit::resource::material::Material;
use std::sync::LazyLock;

pub(super) type Geometry = (Arc<MeshData>, Uses);
pub(super) static GEOMETRY: LazyLock<Cache<Geometry>> =
    LazyLock::new(|| Cache::new(192 * 1024 * 1024));
pub(super) static TEXTURES: LazyLock<Cache<Arc<TextureData>>> =
    LazyLock::new(|| Cache::new(96 * 1024 * 1024));

/// Per-load name resolution, never reused in a different stream scope.
pub(super) type Materials = Mutex<HashMap<u32, Arc<Resolved>>>;
pub(super) struct Resolved {
    pub mesh: LevelMaterial,
    pub tree: Option<TreeMaterial>,
    key: Key,
}

fn resolve(
    source: &LevelSource,
    assets: &LevelAssets,
    materials: &Materials,
    hash: u32,
) -> Arc<Resolved> {
    if let Some(material) = materials
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&hash)
    {
        return material.clone();
    }
    let bytes = assets.material_data(source, hash);
    let parsed = bytes.as_ref().and_then(|b| Material::parse(b).ok());
    let mesh = LevelMaterial::of(parsed.as_ref());
    let tree = parsed.as_ref().map(TreeMaterial::of);
    // Geometry stores texture bindings, not pixels. Include each binding's
    // resolved version here; pixel content is independently keyed below.
    let bindings: Vec<_> = mesh
        .diffuse
        .into_iter()
        .chain(mesh.world.iter().flat_map(|w| w.textures()))
        .chain(tree.and_then(|m| m.texture))
        .map(|t| texture_key(source, t))
        .collect();
    let key = digest([
        hash.to_le_bytes().as_slice(),
        bytes.as_deref().unwrap_or_default(),
        bytemuck::cast_slice(&bindings),
    ]);
    let value = Arc::new(Resolved { mesh, tree, key });
    materials
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(hash, value.clone());
    value
}

fn size((mesh, uses): &Geometry) -> usize {
    mesh.vertices.capacity() * size_of::<Vertex>()
        + mesh.indices.capacity() * size_of::<u32>()
        + mesh.parts.capacity() * size_of_val_type(&mesh.parts)
        + mesh
            .parts
            .iter()
            .map(|part| {
                part.name.capacity()
                    + part
                        .material
                        .surface
                        .as_ref()
                        .map_or(0, |_| size_of::<Surface>())
            })
            .sum::<usize>()
        + (uses.materials.capacity() + uses.textures.capacity()) * size_of::<u32>()
}

fn size_of_val_type<T>(_: &[T]) -> usize {
    size_of::<T>()
}

pub(super) fn read(
    part: Part,
    source: &LevelSource,
    assets: &LevelAssets,
    materials: &Materials,
) -> Result<Geometry, String> {
    let get = |hash| resolve(source, assets, materials, hash);
    match part {
        Part::Mesh(id) => {
            let (mesh, volatile) = source.mesh_parts(id).map_err(|e| e.to_string())?;
            let model = Model::parse(&mesh, &volatile).map_err(|e| e.to_string())?;
            let raw = digest([b"mesh".as_slice(), &mesh, &volatile]);
            let resolved: Vec<_> = model.records.iter().map(|r| get(r.material_hash)).collect();
            let key = digest(std::iter::once(raw).chain(resolved.iter().map(|r| r.key)));
            if let Some(value) = GEOMETRY.get(&key) {
                return Ok(value);
            }
            let (mesh, uses) = mesh_data(&model, source, &resolved)?;
            let value = (Arc::new(mesh), uses);
            Ok(GEOMETRY.insert(key, size(&value), value))
        }
        Part::Tree(id) => {
            let (_, bytes) = source
                .data(TYPE_TREE, id)
                .ok_or_else(|| format!("treemodel {id:08x} not found"))?;
            let tree = TreeModel::parse(&bytes).map_err(|e| e.to_string())?;
            let raw = digest([b"treemodel".as_slice(), &bytes]);
            let key =
                digest(std::iter::once(raw).chain(tree.materials().map(|hash| get(hash).key)));
            if let Some(value) = GEOMETRY.get(&key) {
                return Ok(value);
            }
            let (data, uses) = tree_data(&tree, source, |hash| get(hash).tree);
            let value = (Arc::new(data), uses);
            Ok(GEOMETRY.insert(key, size(&value), value))
        }
    }
}

pub(super) fn texture(texture: &Texture, limit: u32) -> Option<Arc<TextureData>> {
    let Ok(header) = texture.header.to_bytes() else {
        return texture_data(texture, limit).map(Arc::new);
    };
    let key = digest([header.as_slice(), &texture.data, &limit.to_le_bytes()]);
    if let Some(value) = TEXTURES.get(&key) {
        return Some(value);
    }
    let data = Arc::new(texture_data(texture, limit)?);
    let bytes = data.name.capacity()
        + data.mips.capacity() * size_of::<Vec<u8>>()
        + data.mips.iter().map(Vec::capacity).sum::<usize>();
    Some(TEXTURES.insert(key, bytes, data))
}

#[cfg(test)]
mod tests {
    use super::*;
    use doctor_toolkit::asset_db::Database;
    use doctor_toolkit::hash::crc32;
    use doctor_toolkit::level::{TYPE_MATERIAL, TYPE_MESH_VOLATILE};
    use doctor_toolkit::resource::texture::TYPE_TG4D;
    use doctor_toolkit::testing as mini;

    fn source(game: GameInstance) -> LevelSource {
        let stream = game.find_stream(mini::LEVEL).unwrap();
        let scope = Scope::new(&game, &HashMap::new(), &[stream]);
        let lookup = Lookup::new(&game.build_index(|_| {}).0);
        LevelSource::new(
            Arc::new(game),
            Arc::new(lookup),
            Overrides::default(),
            scope,
        )
    }

    fn model(source: &LevelSource) -> Arc<MeshData> {
        read(
            Part::Mesh(mini::MESH_ID),
            source,
            &LevelAssets::new(source),
            &Materials::default(),
        )
        .unwrap()
        .0
    }

    #[test]
    fn asset_cache_cross_source_geometry_and_dependency_edits() {
        let dir = std::env::temp_dir().join(format!("dt-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let game_dir = dir.join("native");
        std::fs::create_dir_all(&game_dir).unwrap();
        mini::write_game(&game_dir).unwrap();
        let game = GameInstance::open(&game_dir).unwrap();
        let db = Database::build(&game, &dir.join("packed")).unwrap();
        let original = source(game);
        let packed = source(GameInstance::from_database(db));
        let baseline = model(&original);
        assert!(Arc::ptr_eq(&baseline, &model(&packed)));
        let stream = original.scope.streams[0];
        let changed = |kind, id, data: Vec<u8>| {
            let mut edits = Overrides::default();
            edits.insert(kind, id, stream, data);
            model(&original.with_overrides(edits))
        };
        let material = mini::material(mini::MATERIAL_NAME, 0xabcdef);
        let new_material = changed(
            TYPE_MATERIAL,
            crc32(mini::MATERIAL_NAME.as_bytes()),
            material,
        );
        assert!(!Arc::ptr_eq(&baseline, &new_material));
        assert_ne!(baseline.parts[0].material, new_material.parts[0].material);
        let new_texture = changed(TYPE_TG4D, mini::TEXTURE_HASH, vec![4; 8]);
        assert_ne!(baseline.parts[0].material, new_texture.parts[0].material);
        let (_, mut volatile) = original.mesh_parts(mini::MESH_ID).unwrap();
        assert!(!volatile.is_empty());
        volatile[0] ^= 1;
        let new_vertices = changed(TYPE_MESH_VOLATILE, !mini::MESH_ID, volatile);
        assert!(!Arc::ptr_eq(&baseline, &new_vertices));
        assert!(Arc::ptr_eq(&baseline, &model(&original)));
        assert!(geometry_cache_stats().0 > 0);
        drop(original);
        drop(packed);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn asset_cache_decoded_mips_follow_source_and_limit() {
        let mut texture =
            Texture::from_data(&mini::texture_header().to_bytes().unwrap(), vec![0; 8]).unwrap();
        let first = super::texture(&texture, 512).unwrap();
        assert!(Arc::ptr_eq(&first, &super::texture(&texture, 512).unwrap()));
        assert!(!Arc::ptr_eq(
            &first,
            &super::texture(&texture, 128).unwrap()
        ));
        texture.data.fill(255);
        let second = super::texture(&texture, 512).unwrap();
        assert_ne!(first.mips, second.mips);
        assert!(decoded_texture_cache_stats().0 > 0);
    }
}
