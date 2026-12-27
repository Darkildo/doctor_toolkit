//! The view registry: how the details of a resource are shown.
//!
//! A resource view is a type that implements [`ResourceViewer`] and is listed
//! once in [`REGISTRY`] with a function that loads it for a resource. When a
//! resource is opened (in the Details panel or in its own tab), every entry is
//! asked in order; each one that returns a viewer is shown, top to bottom,
//! followed by the hex view unless a viewer hides it.
//!
//! Adding a view:
//!
//! 1. Write the view in its own module (`foo_view.rs`): a struct with the
//!    state of one opened resource.
//! 2. Implement [`ResourceViewer`] for it: `show` draws it and may return a
//!    [`ViewAction`] (record new data in the workspace, import a texture, …).
//! 3. Add `pub const VIEW: ViewEntry = ViewEntry { id: "foo", load };` to the
//!    module, where `load` returns `None` for resources the view does not
//!    handle (check [`ViewSource::type_id`] first, it is cheap).
//! 4. Add `crate::foo_view::VIEW` to [`REGISTRY`].
//!
//! The view never writes to the workspace or the game itself: the app records
//! the returned action, then loads the views of the resource again from the
//! workspace (keeping what [`ResourceViewer::state`] returned).
//!
//! **Unsaved edits.** Views are loaded again after every edit anywhere in the
//! editor, so a view with a buffer must not own the only copy of what the
//! user typed. A view whose resource did not change stays as it is
//! ([`load_all`]); when it did change, [`ResourceViewer::draft`] of the old
//! view goes to [`ResourceViewer::restore_draft`] of the new one, which puts
//! the edits on the new version and names those that meet a change made
//! elsewhere ([`Carried`]). A view with edits that gives no draft is kept
//! instead of being loaded again: nothing typed is dropped without a word.
//!
//! **A view in a tab** (stage 56). A resource opened in its own tab is an
//! asset editor in the manner of Unreal Engine: a bar of tools over the
//! editor, the editor in the rest of the tab and the properties of what is
//! selected in it in the shared Details panel. A view says how it fits a tab
//! with [`ResourceViewer::tab_body`] (fill the tab, scroll with the others,
//! or nothing but its tools), adds its tools with
//! [`ResourceViewer::toolbar`] and shows the selection with
//! [`ResourceViewer::inspector`]; [`ViewContext::place`] tells where it is
//! drawn and [`ViewContext::details`] whether Details shows its inspector
//! (then the view leaves its own side column out).

use std::any::Any;
use std::path::PathBuf;
use std::rc::Rc;

use doctor_toolkit::export::gltf::AssetSource;
use doctor_toolkit::game::{GameInstance, StreamFile};
use doctor_toolkit::level::{Overrides, Side};
use doctor_toolkit::resource::lh2::StringTable;
use doctor_toolkit::resource::texture::TexturePair;
use doctor_toolkit::workspace::{ResourceKey, Status, Workspace};
use doctor_toolkit_mods::i18n::tr;

use crate::render::Gpu;

/// Every resource view, in the order they are shown.
pub const REGISTRY: &[ViewEntry] = &[
    crate::wizard_view::VIEW,
    crate::external_view::VIEW,
    crate::model_view::VIEW,
    crate::movie_view::VIEW,
    crate::apx_view::VIEW,
    crate::resource_view::VIEW,
    crate::anim_view::VIEW,
    crate::script_view::VIEW,
    crate::character_view::VIEW,
    crate::logic_view::VIEW,
    crate::texture_view::VIEW,
    crate::text_view::VIEW,
    crate::cutscene_view::VIEW,
    crate::dialogue_view::VIEW,
    crate::sound_table_view::VIEW,
    crate::material_view::VIEW,
    crate::document_view::VIEW,
];

/// One registered view.
pub struct ViewEntry {
    /// Stable name of the view; keeps the state of a view across reloads.
    pub id: &'static str,
    /// Loads the view for a resource; `None` when it does not apply.
    pub load: fn(&mut ViewSource<'_>) -> Option<Box<dyn ResourceViewer>>,
}

/// Editable text only. Compiled code, save actions and view state never come
/// from the recovery file. The document records its resource digest separately.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum RecoveryEdit {
    Strings(Vec<(u32, Vec<String>)>),
    Lua {
        recorded_sha256: String,
        source: String,
    },
    Document(String),
    Material {
        values: Vec<(String, String)>,
        this_stream_only: bool,
    },
    Graph {
        recorded: String,
        source: String,
        pins: Option<(u32, String, String)>,
    },
}

impl RecoveryEdit {
    pub fn preview(&self) -> String {
        match self {
            Self::Strings(rows) => rows
                .iter()
                .map(|(hash, texts)| format!("{hash:08x}  {}", texts.join(" / ")))
                .collect::<Vec<_>>()
                .join("\n"),
            Self::Lua { source, .. } | Self::Document(source) => source.clone(),
            Self::Material {
                values,
                this_stream_only,
            } => {
                let mut lines = vec![
                    doctor_toolkit_mods::i18n::tr(if *this_stream_only {
                        "recovery.one"
                    } else {
                        "recovery.all"
                    })
                    .to_owned(),
                ];
                lines.extend(values.iter().map(|(name, text)| format!("{name} = {text}")));
                lines.join("\n")
            }
            Self::Graph { source, pins, .. } => match pins {
                Some((id, param, text)) => format!("#{id} {param}\n{text}\n\n{source}"),
                None => source.clone(),
            },
        }
    }
}

/// The view of one resource.
pub trait ResourceViewer: Any {
    fn reading(&self) -> Option<crate::reading::Reading> {
        None
    }
    fn resume_reading(&mut self, _place: crate::reading::Reading) {}

    /// Draws the view. `cx.status` takes a message for the status bar.
    fn show(&mut self, ui: &mut egui::Ui, cx: &mut ViewContext<'_>) -> Option<ViewAction>;

    /// The view fills the panel: the hex view is loaded on request only.
    fn hides_hex(&self) -> bool {
        false
    }

    /// The view holds edits that are not recorded yet.
    fn has_unsaved_edits(&self) -> bool {
        false
    }

    /// Optional durable counterpart of the in-memory draft.
    fn recovery_edit(&self) -> Option<RecoveryEdit> {
        None
    }

    /// Recorded counterpart of an edit for comparison, and whether the
    /// edit is compatible with this view. The resource bytes are checked too.
    fn recovery_compare(&self, _edit: &RecoveryEdit) -> Option<(String, bool)> {
        None
    }

    /// Called only on a fresh view after the user accepts recovery.
    fn recover(&mut self, _edit: &RecoveryEdit) -> bool {
        false
    }

    /// Transfer the editable data to another view of the same kind while
    /// retaining view-local controls. Return false to transfer the whole
    /// viewer instead.
    fn transfer_draft(&mut self, _to: &mut dyn ResourceViewer) -> bool {
        false
    }

    /// The edits that are not recorded yet, with what they were made on, for
    /// [`Self::restore_draft`] of the view loaded for a newer version of the
    /// resource; `None` without such edits.
    fn draft(&self) -> Option<Box<dyn Any>> {
        None
    }

    /// Puts the edits of [`Self::draft`] on the version this view shows.
    /// Edits the version has already (they were just recorded) are dropped,
    /// edits of what was changed elsewhere are put in and named.
    fn restore_draft(&mut self, _draft: Box<dyn Any>) -> Carried {
        Carried::default()
    }

    /// What records the unsaved edits ("Save" of the question about them);
    /// the error says why they cannot be recorded as they are.
    fn save_draft(&mut self) -> Result<Vec<ViewAction>, String> {
        Ok(Vec::new())
    }

    /// Whether the view shows more than its own resource (textures of a
    /// model, strings of a dialogue): it is then loaded again after every
    /// change, otherwise only when its resource changed.
    fn depends_on_others(&self) -> bool {
        true
    }

    /// Selection and similar state to carry over when the resource is loaded
    /// again after an edit.
    fn state(&self) -> Option<Box<dyn Any>> {
        None
    }

    /// Takes back what [`Self::state`] returned, from the view before the reload.
    fn restore(&mut self, _state: Box<dyn Any>) {}

    /// How the view takes part in a tab of its own (stage 56).
    fn tab_body(&self) -> TabBody {
        TabBody::Scroll
    }

    /// Tools of the view on the bar of its tab (stage 56).
    fn toolbar(&mut self, _ui: &mut egui::Ui, _cx: &mut ViewContext<'_>) -> Option<ViewAction> {
        None
    }

    /// Whether [`Self::inspector`] has something to show.
    fn has_inspector(&self) -> bool {
        false
    }

    /// The properties of what is selected in the view, for the Details
    /// panel (stage 56).
    fn inspector(&mut self, _ui: &mut egui::Ui, _cx: &mut ViewContext<'_>) -> Option<ViewAction> {
        None
    }

    /// Switches a view that was just opened in a tab to a part of it
    /// ([`ViewAction::OpenInTab`]): `graph` for the animation graph of a bank.
    fn set_mode(&mut self, _mode: &str) {}

    /// Frames the selection (F, also when the pointer is not over the
    /// view); true when the view did.
    fn frame_selection(&mut self) -> bool {
        false
    }

    /// The keys of the view for the "?" of its tab: (keys, text key of what
    /// they do).
    fn keys(&self) -> &'static [(&'static str, &'static str)] {
        &[]
    }
}

/// How the unsaved edits of a view fit the version loaded now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Carried {
    /// Edits of what was changed elsewhere too: they are in the view, and
    /// recording them replaces the other change.
    pub conflicts: Vec<String>,
    /// Edits with no place in the new version, with what was typed.
    pub lost: Vec<String>,
}

impl Carried {
    pub fn is_whole(&self) -> bool {
        self.conflicts.is_empty() && self.lost.is_empty()
    }

    pub fn add(&mut self, other: Self) {
        for (list, more) in [
            (&mut self.conflicts, other.conflicts),
            (&mut self.lost, other.lost),
        ] {
            for item in more {
                if !list.contains(&item) {
                    list.push(item);
                }
            }
        }
    }
}

/// One value of three versions: what the edit was made on, the edit, and the
/// value now. The edited value unless it was not edited; the flag says that
/// it was changed elsewhere too.
pub fn merge<T: PartialEq + Clone>(base: &T, mine: &T, now: &T) -> (T, bool) {
    if mine == base {
        (now.clone(), false)
    } else {
        (mine.clone(), now != base && now != mine)
    }
}

/// [`merge`] of the items of a list. Items added at the end by one side are
/// kept; `None` when both added or one took some away.
pub fn merge_list<T: PartialEq + Clone>(
    base: &[T],
    mine: &[T],
    now: &[T],
) -> Option<(Vec<T>, bool)> {
    if mine == base || mine == now {
        return Some((now.to_vec(), false));
    }
    if now == base {
        return Some((mine.to_vec(), false));
    }
    let n = base.len();
    if mine.len() < n || now.len() < n || (mine.len() > n && now.len() > n) {
        return None;
    }
    let mut conflict = false;
    let mut out: Vec<T> = (0..n)
        .map(|i| {
            let (value, both) = merge(&base[i], &mine[i], &now[i]);
            conflict |= both;
            value
        })
        .collect();
    out.extend_from_slice(&mine[n..]);
    out.extend_from_slice(&now[n..]);
    Some((out, conflict))
}

/// How a view takes part in a tab of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabBody {
    /// The editor fills the tab under the bar of tools.
    Fill,
    /// The view scrolls with the other views of the resource.
    Scroll,
    /// The view is only its tools on the bar (wizards, external editors).
    Toolbar,
}

/// Where a view is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Place {
    /// In the Details panel (or a panel of a wizard): narrow, scrolls.
    #[default]
    Details,
    /// In the resource's own tab.
    Tab,
}

/// What the wizard of voice lines is started with
/// ([`ViewAction::RecordVoice`]).
#[derive(Debug, Clone)]
pub struct VoiceRequest {
    /// The chatter set of the speaker, when it is known.
    pub speaker: Option<ResourceKey>,
    pub event: String,
    /// `(language, text)`.
    pub subtitles: Vec<(String, String)>,
}

/// What a view asks the app to do.
pub enum ViewAction {
    /// Record new data for the shown resource.
    SaveData { data: Vec<u8>, label: String },
    /// Compile a text for the shown script and record both.
    SaveScript { text: String, label: String },
    /// Record an edited string table for the shown resource.
    SaveStrings(StringTable),
    /// Add a string named `name` to the shown table, or to the tables of
    /// every language (`everywhere`).
    AddString {
        name: String,
        text: String,
        everywhere: bool,
        /// Texts of single languages (code, text), with `everywhere`.
        translations: Vec<(String, String)>,
    },
    /// Give entries of the string tables new texts in every table and
    /// language of the game that has them, as one operation (stage 103).
    EditStrings(Vec<doctor_toolkit::text::StringEdit>),
    /// Import an image file over a texture of the stream.
    ImportTexture { pair: TexturePair, path: PathBuf },
    /// Open the shown SimGroup in the logic graph editor.
    OpenLogicGraph { object: Option<usize> },
    /// Record an edit that touches other resources or files (string tables
    /// of every language, speech in the archives): `run` makes it on the
    /// workspace, as one or more undoable operations.
    Apply { label: String, run: WorkspaceEdit },
    /// Open another resource.
    Open { stream: usize, resource: usize },
    /// Export the resource, open it in another program and import its saves.
    OpenExternal {
        clip: Option<usize>,
        format: doctor_toolkit::external::Format,
    },
    /// Stop watching the working file of a resource.
    Unlink(ResourceKey),
    /// Start a wizard (`retexture`, `model`, `outfit`, `texts`, `params`,
    /// `place`) for the shown resource.
    StartWizard(&'static str),
    /// Start the wizard of voice lines for a line of a dialogue.
    RecordVoice(VoiceRequest),
    /// Show the lines of this dialogue on a scale of time.
    LineTimes(String),
    /// Open the shown resource in its own tab, in a mode of its views
    /// ([`ResourceViewer::set_mode`]).
    OpenInTab(Option<&'static str>),
    /// Open the cut-scene of the shown shot in the level view (stage 62).
    OpenInLevel,
    /// Open the import of a recording for sound `number` of the shown bank.
    ImportSound { number: u32 },
    /// Open a page of the Sound window (`banks`, `events`, `config`,
    /// `mixes`), with this mix chosen (stage 103).
    OpenSound {
        page: &'static str,
        mix: Option<String>,
    },
}

impl ViewAction {
    /// The action writes into the workspace.
    pub fn records(&self) -> bool {
        match self {
            Self::SaveData { .. }
            | Self::SaveScript { .. }
            | Self::SaveStrings(_)
            | Self::AddString { .. }
            | Self::EditStrings(_)
            | Self::ImportTexture { .. }
            | Self::Apply { .. } => true,
            Self::OpenLogicGraph { .. }
            | Self::Open { .. }
            | Self::OpenExternal { .. }
            | Self::Unlink(_)
            | Self::StartWizard(_)
            | Self::LineTimes(_)
            | Self::RecordVoice(_)
            | Self::OpenInTab(_)
            | Self::OpenInLevel
            | Self::ImportSound { .. }
            | Self::OpenSound { .. } => false,
        }
    }
}

/// An edit a view hands to the app, see [`ViewAction::Apply`].
pub type WorkspaceEdit =
    Box<dyn FnOnce(&GameInstance, &mut Workspace) -> doctor_toolkit::Result<()> + Send>;

/// What a view can use while it is drawn.
pub struct ViewContext<'a> {
    /// The status bar message; set it to report what happened.
    pub status: &'a mut String,
    /// Resources linked to working files of other programs.
    pub links: &'a [crate::external_view::LinkInfo],
    /// Where the view is drawn (stage 56).
    pub place: Place,
    /// In a tab: the shared Details panel is open and shows the view's
    /// [`ResourceViewer::inspector`], so the view leaves its own side
    /// column out.
    pub details: bool,
    /// The play head of the cut-scene in the level view (stage 62): a
    /// cut-scene view of the same cut-scene follows it.
    pub cursor: Option<crate::cutscene_view::SharedCursor>,
}

impl ViewContext<'_> {
    /// The view is drawn in its own tab.
    pub fn in_tab(&self) -> bool {
        self.place == Place::Tab
    }
}

/// The resources a model is drawn with, with the edits of the workspace and
/// without them.
#[derive(Debug, Clone, Default)]
pub struct Sides {
    pub edited: Overrides,
    pub game: Overrides,
    /// Counts the times the game files were replaced: what was read from
    /// them before is old.
    pub files: u64,
}

impl Sides {
    /// `before` gives the data already read for an earlier state.
    pub fn of(game: &GameInstance, ws: Option<&Workspace>, before: &Self) -> Self {
        let side = |side, before| Overrides::of(game, ws, side, &[], Some(before), |_| None);
        Self {
            edited: side(Side::Edited, &before.edited),
            game: side(Side::Game, &before.game),
            files: before.files,
        }
    }
}

/// Where a view loads its resource from: the stream, and the workspace
/// version of resources the workspace changes.
pub struct ViewSource<'a> {
    pub game: &'a GameInstance,
    /// Index of the stream in the game.
    pub stream_index: usize,
    pub stream: &'a StreamFile,
    /// The resource opened.
    pub index: usize,
    pub type_id: u32,
    pub workspace: Option<&'a Workspace>,
    pub ws_status: Option<&'a Status>,
    /// What the workspace shows instead of the game's data, and the game's
    /// data where the workspace has written its files.
    pub sides: &'a Rc<Sides>,
    /// Materials and textures across the game, for models.
    pub assets: &'a mut dyn AssetSource,
    /// The 3D renderer; `None` when the window runs on OpenGL.
    pub gpu: Option<&'a Gpu>,
    /// The index of the resources of the game, when it is ready.
    pub resources: Option<&'a std::sync::Arc<doctor_toolkit::game::ResourceIndex>>,
}

impl ViewSource<'_> {
    /// Workspace key of resource `index` of the stream.
    pub fn key(&self, index: usize) -> Option<ResourceKey> {
        let header = self.stream.layout().resources.get(index)?.header;
        Some(ResourceKey::new(
            &self.game.streams()[self.stream_index].stream_name(),
            &header,
        ))
    }

    /// The workspace version of resource `index`; `None` when the editor
    /// shows the game's data for it.
    pub fn edited(&self, index: usize) -> Option<Result<Vec<u8>, String>> {
        let ws = self.workspace?;
        let key = self.key(index)?;
        if ws.change(&key).is_some() {
            return ws.data(&key).map_err(|e| e.to_string()).transpose();
        }
        // Removed from the workspace but still in the game: the workspace has the original.
        if self
            .ws_status
            .is_some_and(|s| s.pending_reverts.contains(&key))
        {
            let file = &self.game.streams()[self.stream_index];
            let original = StreamFile::open(self.game.original_path(file));
            return Some(
                original
                    .and_then(|s| {
                        let i = key.find_in(s.layout()).ok_or_else(|| {
                            doctor_toolkit::Error::InvalidArgument(
                                tr("docs.not_in_original").into(),
                            )
                        })?;
                        s.resource_data(i)
                    })
                    .map_err(|e| e.to_string()),
            );
        }
        None
    }

    /// Data of resource `index` as the editor shows it.
    pub fn data(&self, index: usize) -> Result<Vec<u8>, String> {
        match self.edited(index) {
            Some(data) => data,
            None => self.stream.resource_data(index).map_err(|e| e.to_string()),
        }
    }

    /// The game's original data of a resource the workspace changes.
    pub fn original(&self, index: usize) -> Option<Vec<u8>> {
        self.workspace?
            .original_data(&self.key(index)?)
            .ok()
            .flatten()
    }
}

/// The views of a resource, by their names in [`REGISTRY`].
pub type Views = Vec<(&'static str, Box<dyn ResourceViewer>)>;

/// What of the views loaded before is still true.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Unchanged {
    /// The data of the resource itself.
    pub own: bool,
    /// Everything else a view can show.
    pub others: bool,
}

/// Loads every registered view of a resource. Views in `previous` that show
/// what they showed (`unchanged`) stay as they are; the others give their
/// state and their unsaved edits to the views that replace them.
pub fn load_all(
    source: &mut ViewSource<'_>,
    mut previous: Views,
    unchanged: Unchanged,
) -> (Views, Carried) {
    let mut views: Views = Vec::new();
    let mut carried = Carried::default();
    for entry in REGISTRY {
        let old = previous
            .iter()
            .position(|(id, _)| *id == entry.id)
            .map(|i| previous.swap_remove(i).1);
        let old = match old {
            Some(old) if unchanged.own && (unchanged.others || !old.depends_on_others()) => {
                views.push((entry.id, old));
                continue;
            }
            old => old,
        };
        let unsaved = old.as_ref().is_some_and(|v| v.has_unsaved_edits());
        let new = (entry.load)(source);
        match (new, old) {
            (Some(mut new), Some(old)) => {
                if let Some(state) = old.state() {
                    new.restore(state);
                }
                match old.draft() {
                    Some(draft) => carried.add(new.restore_draft(draft)),
                    // The view cannot hand its edits over: it stays.
                    None if unsaved => {
                        if !unchanged.own {
                            carried.conflicts.push(tr("draft.whole").to_owned());
                        }
                        new = old;
                    }
                    None => {}
                }
                views.push((entry.id, new));
            }
            (Some(new), None) => views.push((entry.id, new)),
            // The new version does not read: the edits stay where they are.
            (None, Some(old)) if unsaved => {
                carried.conflicts.push(tr("draft.whole").to_owned());
                views.push((entry.id, old));
            }
            (None, _) => {}
        }
    }
    (views, carried)
}

#[cfg(test)]
mod tests {
    use super::{REGISTRY, merge, merge_list};

    #[test]
    fn lists_merge_by_item_and_keep_additions() {
        let base = [1, 2];
        assert_eq!(merge_list(&base, &base, &[1, 9]), Some((vec![1, 9], false)));
        assert_eq!(
            merge_list(&base, &[5, 2, 7], &[1, 9]),
            Some((vec![5, 9, 7], false))
        );
        assert_eq!(
            merge_list(&base, &[5, 2], &[6, 2]),
            Some((vec![5, 2], true))
        );
        assert_eq!(merge_list(&base, &[1, 2, 7], &[1, 2, 8]), None);
        assert_eq!(merge_list(&base, &[1], &[1, 9]), None);
    }

    #[test]
    fn a_value_is_merged_with_a_change_made_elsewhere() {
        assert_eq!(merge(&1, &1, &2), (2, false), "not edited");
        assert_eq!(merge(&1, &3, &1), (3, false), "changed only here");
        assert_eq!(merge(&1, &3, &3), (3, false), "just recorded");
        assert_eq!(merge(&1, &3, &2), (3, true));
    }

    #[test]
    fn view_ids_are_unique() {
        let mut ids: Vec<&str> = REGISTRY.iter().map(|e| e.id).collect();
        ids.sort_unstable();
        let before = ids.len();
        ids.dedup();
        assert_eq!(before, ids.len(), "two views share an id");
    }
}
