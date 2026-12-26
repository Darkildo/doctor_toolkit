//! Read the actual world grid cells for the roots of the loaded zones.
//! The WGI resources do not take part in the model loader's overrides.
use super::super::{LevelView, Side, Workspace};
use crate::render::math::Aabb;
use doctor_toolkit::{
    game::GameInstance,
    resource::wgi::{TYPE_WGI, WorldGrid},
    workspace::{Blob, PayloadStore, ResourceKey},
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::mpsc::{self, Receiver, TryRecvError};

#[derive(Default)]
pub(super) struct Cells {
    pub bounds: Vec<Aabb>,
    pub errors: usize,
}

#[derive(Default)]
pub(in crate::level_view) struct Grids {
    pub(super) cells: Cells,
    pending: Option<Receiver<Cells>>,
    side: Option<Side>,
    pub(in crate::level_view) edited: bool,
}

impl Grids {
    pub(in crate::level_view) fn loading(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn poll(&mut self) -> bool {
        let Some(rx) = &self.pending else {
            return false;
        };
        match rx.try_recv() {
            Ok(cells) => self.cells = cells,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => self.cells.errors += 1,
        }
        self.pending = None;
        true
    }
}

impl LevelView {
    pub(super) fn request_grids(&mut self, ws: Option<&Workspace>) {
        if self.overlays.grids.side == Some(self.side) {
            return;
        }
        let Some(level) = self.level.as_ref() else {
            return;
        };
        let streams: BTreeSet<_> = level.streams.iter().copied().collect();
        let roots: BTreeSet<String> = self
            .catalog
            .zones
            .iter()
            .filter(|z| streams.contains(&z.stream))
            .map(|z| z.level().to_owned())
            .collect();
        let game = level.source.game.clone();
        let mut edits = BTreeMap::new();
        if let Some(ws) = ws {
            for change in ws
                .changes()
                .filter(|c| c.key.type_id == TYPE_WGI && roots.contains(&c.key.stream))
            {
                let blob = match self.side {
                    Side::Game => (!change.is_added()).then(|| change.original.clone()),
                    Side::Edited => (!change.removed).then(|| change.payload.clone()),
                };
                edits.insert(change.key.clone(), blob);
            }
        }
        let store = ws.map(|w| w.store().clone());
        let ctx = self.ctx.clone();
        let (tx, rx) = mpsc::channel();
        self.overlays.grids = Grids {
            pending: Some(rx),
            edited: !edits.is_empty(),
            side: Some(self.side),
            ..Default::default()
        };
        std::thread::spawn(move || {
            let cells = read(&game, roots, edits, store);
            if tx.send(cells).is_ok() {
                ctx.request_repaint();
            }
        });
    }
}

fn read(
    game: &GameInstance,
    roots: BTreeSet<String>,
    edits: BTreeMap<ResourceKey, Option<Blob>>,
    store: Option<PayloadStore>,
) -> Cells {
    let mut cells = Cells::default();
    for root in roots {
        let Some(index) = game.find_stream(&root) else {
            continue;
        };
        let Ok(stream) = game.open_stream(index) else {
            cells.errors += 1;
            continue;
        };
        for (resource, entry) in stream.layout().resources.iter().enumerate() {
            if entry.header.type_id == TYPE_WGI
                && !edits.contains_key(&ResourceKey::new(&root, &entry.header))
            {
                cells.add(stream.resource_data(resource));
            }
        }
    }
    if let Some(store) = store {
        for blob in edits.into_values().flatten() {
            cells.add(store.get(&blob));
        }
    }
    cells
}

impl Cells {
    fn add(&mut self, bytes: doctor_toolkit::Result<Vec<u8>>) {
        let Ok(grid) = bytes.and_then(|data| WorldGrid::parse(&data)) else {
            self.errors += 1;
            return;
        };
        for cell in grid.cells {
            if cell.has_box() {
                let min = std::array::from_fn(|i| cell.box_min[i]);
                let max = std::array::from_fn(|i| cell.box_max[i]);
                if min.iter().chain(&max).all(|n| n.is_finite()) {
                    self.bounds.push(Aabb { min, max });
                }
            }
        }
    }
}
