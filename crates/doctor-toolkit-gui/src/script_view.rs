//! Editor for Lua scripts (`lua`): decompiled source with syntax colours,
//! compile errors at their line, and saving into the workspace.

use std::any::Any;

use doctor_toolkit::resource::lua::{self, Chunk, Comparison, CompileError, TYPE_LUA, opcodes};
use doctor_toolkit::script::check::{self, Globals, Unknown, Use};
use doctor_toolkit::script::source::{self, Origin};
use doctor_toolkit::workspace::{ResourceKey, Workspace};
use doctor_toolkit_mods::i18n::{tr, trf, trn};
use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, FontId, RichText, TextStyle};

use crate::views::RecoveryEdit;
use crate::views::{
    Carried, ResourceViewer, ViewAction, ViewContext, ViewEntry, ViewSource, merge,
};

pub const VIEW: ViewEntry = ViewEntry { id: "script", load };

pub struct ScriptView {
    state: Result<Script, String>,
}

struct Script {
    /// The resource as it is recorded.
    data: Vec<u8>,
    chunk: Chunk,
    /// The text of the script as it is recorded: the author's when the
    /// workspace keeps it, else the decompiled one.
    recorded: String,
    /// Where that text comes from.
    origin: Origin,
    /// A text that is kept, but of other bytecode.
    of_other: Option<String>,
    /// Names scripts define, and what the script used of unknown ones.
    globals: Globals,
    had_unknown: Vec<Unknown>,
    /// What `source` uses and the game does not have.
    unknown: Vec<Unknown>,
    /// The data differs from the game's original (an edit in the workspace).
    edited: bool,
    source: String,
    /// The source came from a file: it does not depend on how exactly the
    /// script was decompiled.
    loaded: bool,
    /// Result of compiling `source`, refreshed when it changes.
    check: Result<Vec<u8>, CompileError>,
    checked: String,
    listing: Option<String>,
    show_listing: bool,
    /// Error line the editor last scrolled to.
    scrolled_to: Option<u32>,
    reading: crate::reading::Reading,
}

/// The source as edited, with the one it was made from.
struct Draft {
    base: String,
    mine: String,
    /// What `mine` compiles to: the data of the resource once it is saved.
    compiled: Option<Vec<u8>>,
    /// `mine` came from a file of the user's (see [`Script::can_replace`]).
    loaded: bool,
}

fn load(source: &mut ViewSource<'_>) -> Option<Box<dyn ResourceViewer>> {
    if source.type_id != TYPE_LUA {
        return None;
    }
    let data = source.data(source.index);
    let original = source
        .edited(source.index)
        .and_then(|_| source.original(source.index));
    let kept = source.workspace.zip(source.key(source.index));
    let stream = source.game.streams()[source.stream_index].stream_name();
    // The check of names is a help: without the scripts of the game it knows
    // the functions of the engine alone.
    let globals =
        Globals::of_game(source.game, source.workspace, Some(&stream)).unwrap_or_default();
    let mut view = ScriptView::from_data(data, original, kept, globals);
    // Self-test: `DOCTOR_TOOLKIT_GUI_LUA=<file.lua>` puts that text in the editor.
    if let Some(path) = std::env::var_os("DOCTOR_TOOLKIT_GUI_LUA")
        && let Ok(script) = &mut view.state
        && let Ok(text) = std::fs::read_to_string(path)
    {
        script.source = text;
        script.loaded = true;
    }
    Some(Box::new(view))
}

impl ResourceViewer for ScriptView {
    /// The editor fills its tab (stage 56).
    fn tab_body(&self) -> crate::views::TabBody {
        crate::views::TabBody::Fill
    }

    fn show(&mut self, ui: &mut egui::Ui, cx: &mut ViewContext<'_>) -> Option<ViewAction> {
        self.show_editor(ui, cx.status)
    }

    fn hides_hex(&self) -> bool {
        true
    }

    fn has_unsaved_edits(&self) -> bool {
        self.state.as_ref().is_ok_and(|s| s.source != s.recorded)
    }

    fn reading(&self) -> Option<crate::reading::Reading> {
        Some(self.state.as_ref().ok()?.reading.clone())
    }

    fn resume_reading(&mut self, place: crate::reading::Reading) {
        if let Ok(script) = &mut self.state {
            script.reading = place.resume();
        }
    }

    fn recovery_edit(&self) -> Option<RecoveryEdit> {
        let script = self.state.as_ref().ok()?;
        self.has_unsaved_edits().then(|| RecoveryEdit::Lua {
            recorded_sha256: doctor_toolkit::workspace::store::sha256_hex(
                script.recorded.as_bytes(),
            ),
            source: script.source.clone(),
        })
    }

    fn recovery_compare(&self, edit: &RecoveryEdit) -> Option<(String, bool)> {
        let RecoveryEdit::Lua {
            recorded_sha256, ..
        } = edit
        else {
            return None;
        };
        let script = self.state.as_ref().ok()?;
        // Workspace source may have changed without changing the bytecode.
        let hash = doctor_toolkit::workspace::store::sha256_hex(script.recorded.as_bytes());
        Some((script.recorded.clone(), hash == *recorded_sha256))
    }

    fn recover(&mut self, edit: &RecoveryEdit) -> bool {
        let (RecoveryEdit::Lua { source, .. }, Ok(script)) = (edit, &mut self.state) else {
            return false;
        };
        script.source.clone_from(source);
        // A recovery file is not explicit permission to replace lossy decompilation.
        script.loaded = false;
        true
    }

    fn draft(&self) -> Option<Box<dyn Any>> {
        let script = self.state.as_ref().ok()?;
        if script.source == script.recorded {
            return None;
        }
        let current = script.checked == script.source;
        Some(Box::new(Draft {
            base: script.recorded.clone(),
            mine: script.source.clone(),
            compiled: script.check.as_ref().ok().filter(|_| current).cloned(),
            loaded: script.loaded,
        }))
    }

    fn restore_draft(&mut self, draft: Box<dyn Any>) -> Carried {
        let mut carried = Carried::default();
        let Ok(draft) = draft.downcast::<Draft>() else {
            return carried;
        };
        match &mut self.state {
            // Saved: this is the text that is recorded.
            Ok(script) if draft.mine == script.recorded => {}
            // Or its bytecode is, by a program that keeps no texts.
            Ok(script)
                if script.origin != Origin::Kept
                    && draft.base != script.recorded
                    && draft.compiled.as_ref() == Some(&script.data) => {}
            Ok(script) => {
                let (source, conflict) = merge(&draft.base, &draft.mine, &script.recorded);
                if conflict {
                    carried.conflicts.push(script.chunk.source());
                }
                script.loaded = draft.loaded && source == draft.mine;
                script.source = source;
            }
            Err(_) => carried.lost.push(draft.mine),
        }
        carried
    }

    fn save_draft(&mut self) -> Result<Vec<ViewAction>, String> {
        let script = self.state.as_mut().map_err(|e| e.clone())?;
        script.refresh_check();
        if !script.can_replace() {
            return Err(tr("lua.not_exact").to_owned());
        }
        match &script.check {
            Ok(_) => Ok(script.save().into_iter().collect()),
            Err(e) => Err(trf(
                "lua.error",
                &[("line", &e.line), ("message", &e.message)],
            )),
        }
    }

    fn depends_on_others(&self) -> bool {
        false
    }

    fn state(&self) -> Option<Box<dyn Any>> {
        let script = self.state.as_ref().ok()?;
        Some(Box::new(script.show_listing))
    }

    fn restore(&mut self, state: Box<dyn Any>) {
        if let (Ok(show), Ok(script)) = (state.downcast::<bool>(), &mut self.state) {
            script.show_listing = *show;
        }
    }
}

impl ScriptView {
    /// A view of `data`; `original` is the game's version when `data` is an
    /// edit, `kept` where a text of the script may be.
    fn from_data(
        data: Result<Vec<u8>, String>,
        original: Option<Vec<u8>>,
        kept: Option<(&Workspace, ResourceKey)>,
        globals: Globals,
    ) -> Self {
        let state = data.and_then(|data| {
            let chunk = Chunk::parse(&data).map_err(|e| e.to_string())?;
            let text = match &kept {
                Some((ws, key)) => source::text(Some(ws), key, &data),
                None => source::decompiled(&data),
            }
            .map_err(|e| e.to_string())?;
            let first = original.as_deref().and_then(|o| Chunk::parse(o).ok());
            let had_unknown = check::unknown(first.as_ref().unwrap_or(&chunk), &globals);
            let unknown = check::new_ones(check::unknown(&chunk, &globals), &had_unknown);
            let source = text.text;
            let name = chunk.main.source.clone().unwrap_or_default();
            let check =
                lua::compile(source.as_bytes(), &name, chunk.number_size).map(|c| c.to_bytes());
            Ok(Script {
                edited: original.is_some_and(|o| o != data),
                data,
                chunk,
                recorded: source.clone(),
                origin: text.origin,
                of_other: text.of_other,
                globals,
                had_unknown,
                unknown,
                checked: source.clone(),
                source,
                loaded: false,
                check,
                listing: None,
                show_listing: false,
                scrolled_to: None,
                reading: Default::default(),
            })
        });
        Self { state }
    }

    fn show_editor(&mut self, ui: &mut egui::Ui, status: &mut String) -> Option<ViewAction> {
        let script = match &mut self.state {
            Ok(script) => script,
            Err(error) => {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    trf("lua.cannot_read", &[("error", &error)]),
                );
                return None;
            }
        };
        script.refresh_check();
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            ui.strong(script.chunk.source());
            ui.label(
                RichText::new(trf(
                    "lua.info",
                    &[
                        ("size", &script.chunk.number_size),
                        (
                            "functions",
                            &trn(
                                "lua.functions",
                                script.chunk.main.function_count() as u64,
                                &[],
                            ),
                        ),
                        (
                            "instructions",
                            &trn(
                                "lua.instructions",
                                script.chunk.main.instruction_count() as u64,
                                &[],
                            ),
                        ),
                    ],
                ))
                .weak(),
            );
        });
        ui.horizontal_wrapped(|ui| {
            let (text, colour) = match &script.origin {
                Origin::Kept => (tr("lua.kept"), crate::app::theme::good(ui)),
                Origin::Decompiled(Comparison::Identical) => {
                    (tr("lua.identical"), crate::app::theme::good(ui))
                }
                Origin::Decompiled(Comparison::SameCode) => {
                    (tr("lua.same_code"), crate::app::theme::good(ui))
                }
                Origin::Decompiled(Comparison::Different(_)) => {
                    (tr("lua.different"), ui.visuals().warn_fg_color)
                }
            };
            ui.colored_label(colour, text);
            if let Origin::Decompiled(Comparison::Different(why)) = &script.origin {
                ui.label(RichText::new(why).weak());
            }
            if script.edited {
                ui.colored_label(crate::app::theme::edited(ui), tr("lua.edited"));
            }
        });
        if let Some(kept) = &script.of_other {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(ui.visuals().warn_fg_color, tr("lua.of_other"));
                if ui
                    .button(tr("lua.take_kept"))
                    .on_hover_text(tr("lua.take_kept_hint"))
                    .clicked()
                {
                    script.source = kept.clone();
                    script.loaded = true;
                }
            });
        }
        let unsaved = script.source != script.recorded;
        ui.horizontal(|ui| {
            let can_save = unsaved && script.check.is_ok() && script.can_replace();
            if ui
                .add_enabled(can_save, egui::Button::new(tr("lua.save")))
                .on_hover_text(tr("lua.save_hint"))
                .on_disabled_hover_text(if script.can_replace() {
                    tr("lua.save_hint")
                } else {
                    tr("lua.not_exact")
                })
                .clicked()
            {
                action = script.save();
            }
            if ui
                .add_enabled(unsaved, egui::Button::new(tr("lua.revert")))
                .on_hover_text(tr("lua.revert_hint"))
                .clicked()
            {
                script.source = script.recorded.clone();
                script.loaded = false;
            }
            if ui.button(tr("lua.export")).clicked() {
                let name = lua::file_name(&script.chunk.source()).to_owned();
                if let Some(path) = rfd::FileDialog::new()
                    .set_file_name(if name.is_empty() { "script.lua" } else { &name })
                    .add_filter(tr("lua.filter"), &["lua"])
                    .save_file()
                {
                    *status = match std::fs::write(&path, &script.source) {
                        Ok(()) => trf("resource.saved", &[("path", &path.display())]),
                        Err(e) => trf(
                            "resource.cannot_save",
                            &[("path", &path.display()), ("error", &e)],
                        ),
                    };
                }
            }
            if ui.button(tr("lua.load")).clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .add_filter(tr("lua.filter"), &["lua"])
                    .pick_file()
            {
                match std::fs::read(&path) {
                    Ok(bytes) => {
                        script.source = String::from_utf8_lossy(&bytes).into_owned();
                        script.loaded = true;
                        *status = trf("lua.loaded", &[("path", &path.display())]);
                    }
                    Err(e) => {
                        *status = trf(
                            "lua.cannot_read_file",
                            &[("path", &path.display()), ("error", &e)],
                        )
                    }
                }
            }
            ui.toggle_value(&mut script.show_listing, tr("lua.bytecode"));
        });
        let error_line = match &script.check {
            Ok(_) => {
                if unsaved {
                    ui.colored_label(crate::app::theme::good(ui), tr("lua.compiles"));
                }
                None
            }
            Err(e) => {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    trf("lua.error", &[("line", &e.line), ("message", &e.message)]),
                );
                Some(e.line)
            }
        };
        for name in script.unknown.iter().take(MAX_UNKNOWN) {
            unknown_label(ui, name);
        }
        ui.separator();
        if script.show_listing {
            let listing = script
                .listing
                .get_or_insert_with(|| opcodes::listing(&script.chunk.main));
            egui::ScrollArea::both()
                .id_salt("lua_listing")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(listing.as_str()).monospace()).extend());
                });
            return action;
        }
        // Bring a new error into view once.
        let scroll_to = error_line.filter(|&l| script.scrolled_to != Some(l));
        script.scrolled_to = error_line;
        code_editor(
            ui,
            &mut script.source,
            error_line,
            scroll_to,
            &mut script.reading,
        );
        action
    }
}

impl Script {
    /// Records the source; `None` while it does not compile.
    fn save(&self) -> Option<ViewAction> {
        let name = lua::file_name(&self.chunk.source()).to_owned();
        self.check.as_ref().ok()?;
        Some(ViewAction::SaveScript {
            text: self.source.clone(),
            label: trf("lua.edit_label", &[("name", &name)]),
        })
    }

    /// The text in the editor may replace the script: it is the whole script,
    /// decompiled exactly, or a file of the user's.
    fn can_replace(&self) -> bool {
        self.loaded || !matches!(self.origin, Origin::Decompiled(Comparison::Different(_)))
    }

    fn refresh_check(&mut self) {
        if self.source == self.checked {
            return;
        }
        let name = self.chunk.main.source.clone().unwrap_or_default();
        self.check =
            lua::compile(self.source.as_bytes(), &name, self.chunk.number_size).map(|chunk| {
                let found = check::unknown(&chunk, &self.globals);
                self.unknown = check::new_ones(found, &self.had_unknown);
                chunk.to_bytes()
            });
        self.checked = self.source.clone();
    }
}

/// The most unknown names shown above a text.
const MAX_UNKNOWN: usize = 6;

/// A name the game does not have, with its line.
pub(crate) fn unknown_label(ui: &mut egui::Ui, unknown: &Unknown) {
    let key = match unknown.how {
        Use::Call => "lua.unknown_call",
        Use::Index => "lua.unknown_index",
        Use::Read => "lua.unknown_read",
    };
    let text = trf(key, &[("line", &unknown.line), ("name", &unknown.name)]);
    ui.colored_label(ui.visuals().warn_fg_color, text);
}

/// A code editor with line numbers; `error_line` is highlighted.
pub(crate) fn editor(
    ui: &mut egui::Ui,
    source: &mut String,
    error_line: Option<u32>,
    scroll_to: Option<u32>,
) {
    code_editor(ui, source, error_line, scroll_to, &mut Default::default());
}

fn code_editor(
    ui: &mut egui::Ui,
    source: &mut String,
    error_line: Option<u32>,
    scroll_to: Option<u32>,
    reading: &mut crate::reading::Reading,
) {
    let font = TextStyle::Monospace.resolve(ui.style());
    let lines = source.lines().count().max(1) + usize::from(source.ends_with('\n'));
    let dark = ui.visuals().dark_mode;
    // Wide enough for the longest line (no wrapping) and at least the panel.
    let longest = source.lines().map(|l| l.chars().count()).max().unwrap_or(0) as f32;
    let char_width = ui.ctx().fonts_mut(|f| f.glyph_width(&font, '0'));
    let width = (longest + 2.0) * char_width;
    let width = width.max(ui.available_width() - 60.0);
    let mut area = egui::ScrollArea::both()
        .id_salt("lua_source")
        .auto_shrink([false, false]);
    if let Some(line) = scroll_to {
        let row = ui.ctx().fonts_mut(|f| f.row_height(&font));
        area = area.vertical_scroll_offset(line.saturating_sub(5) as f32 * row);
    }
    let output = reading.scroll(area).show(ui, |ui| {
        ui.horizontal_top(|ui| {
            let numbers: String = (1..=lines).map(|n| format!("{n:>5}\n")).collect();
            ui.add(
                egui::Label::new(
                    RichText::new(numbers)
                        .font(font.clone())
                        .color(ui.visuals().weak_text_color()),
                )
                .selectable(false),
            );
            let mut layouter = |ui: &egui::Ui, text: &dyn egui::TextBuffer, _wrap: f32| {
                let job = highlight(text.as_str(), &font, dark, error_line);
                ui.ctx().fonts_mut(|f| f.layout_job(job))
            };
            reading.edit(
                ui,
                egui::TextEdit::multiline(source)
                    .code_editor()
                    .desired_width(width)
                    .desired_rows(lines)
                    .lock_focus(true)
                    .margin(egui::Margin::ZERO)
                    .layouter(&mut layouter),
                None,
            );
        });
    });
    reading.offset = output.state.clamped_offset().into();
}

#[derive(Clone, Copy, PartialEq)]
enum Token {
    Plain,
    Keyword,
    String,
    Number,
    Comment,
}

const KEYWORDS: [&str; 21] = [
    "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "if", "in", "local",
    "nil", "not", "or", "repeat", "return", "then", "true", "until", "while",
];

/// Splits Lua source into coloured runs (a simple scanner, not the compiler's lexer).
fn tokens(text: &str) -> Vec<(usize, usize, Token)> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let long_end = |from: usize| text[from..].find("]]").map_or(b.len(), |p| from + p + 2);
    while i < b.len() {
        let start = i;
        let c = b[i];
        let kind = if c == b'-' && b.get(i + 1) == Some(&b'-') {
            i = if text[i + 2..].starts_with("[[") {
                long_end(i + 4)
            } else {
                text[i..].find('\n').map_or(b.len(), |p| i + p)
            };
            Token::Comment
        } else if c == b'[' && b.get(i + 1) == Some(&b'[') {
            i = long_end(i + 2);
            Token::String
        } else if c == b'"' || c == b'\'' {
            i += 1;
            while i < b.len() && b[i] != c && b[i] != b'\n' {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            i = (i + 1).min(b.len());
            Token::String
        } else if c.is_ascii_digit() {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'.') {
                i += 1;
            }
            Token::Number
        } else if c.is_ascii_alphabetic() || c == b'_' {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            if KEYWORDS.contains(&&text[start..i]) {
                Token::Keyword
            } else {
                Token::Plain
            }
        } else {
            i += text[i..].chars().next().map_or(1, char::len_utf8);
            Token::Plain
        };
        out.push((start, i.min(b.len()), kind));
    }
    out
}

fn highlight(text: &str, font: &FontId, dark: bool, error_line: Option<u32>) -> LayoutJob {
    let colour = |t: Token| match (t, dark) {
        (Token::Plain, true) => Color32::from_gray(220),
        (Token::Plain, false) => Color32::from_gray(30),
        (Token::Keyword, true) => Color32::from_rgb(197, 134, 192),
        (Token::Keyword, false) => Color32::from_rgb(140, 40, 150),
        (Token::String, true) => Color32::from_rgb(206, 145, 120),
        (Token::String, false) => Color32::from_rgb(160, 60, 20),
        (Token::Number, true) => Color32::from_rgb(181, 206, 168),
        (Token::Number, false) => Color32::from_rgb(30, 120, 60),
        (Token::Comment, true) => Color32::from_rgb(106, 153, 85),
        (Token::Comment, false) => Color32::from_rgb(80, 120, 60),
    };
    // Byte range of the line with the error.
    let error_range = error_line.and_then(|line| {
        let mut start = 0;
        for (n, l) in text.split_inclusive('\n').enumerate() {
            if n + 1 == line as usize {
                return Some(start..start + l.len());
            }
            start += l.len();
        }
        None
    });
    let mut job = LayoutJob::default();
    for (start, end, kind) in tokens(text) {
        let mut cuts = vec![start, end];
        if let Some(r) = &error_range {
            for p in [r.start, r.end] {
                if p > start && p < end {
                    cuts.push(p);
                }
            }
        }
        cuts.sort_unstable();
        for w in cuts.windows(2) {
            let (a, b) = (w[0], w[1]);
            if a == b {
                continue;
            }
            let mut format = TextFormat::simple(font.clone(), colour(kind));
            if error_range.as_ref().is_some_and(|r| r.contains(&a)) {
                format.background = Color32::from_rgba_unmultiplied(220, 40, 40, 70);
            }
            job.append(&text[a..b], 0.0, format);
        }
    }
    job.wrap.max_width = f32::INFINITY;
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scanner_covers_the_text() {
        let text = "local s = \"a\\\"b\" -- note\nx = [[long]] + 0.5 end";
        let toks = tokens(text);
        assert_eq!(toks.first().map(|t| t.0), Some(0));
        assert_eq!(toks.last().map(|t| t.1), Some(text.len()));
        for w in toks.windows(2) {
            assert_eq!(w[0].1, w[1].0);
        }
        let kinds: Vec<Token> = toks.iter().map(|t| t.2).collect();
        assert!(kinds.contains(&Token::Keyword));
        assert!(kinds.contains(&Token::String));
        assert!(kinds.contains(&Token::Comment));
        assert!(kinds.contains(&Token::Number));
    }

    /// A09-02: the source typed in goes to the version recorded elsewhere;
    /// a script changed there as well is a conflict, and the source stays.
    #[test]
    fn a_draft_is_kept_and_a_changed_script_is_a_conflict() {
        let compiled = |text: &str| lua::compile_for_game(text.as_bytes(), b"@t.lua").unwrap();
        let view =
            |text: &str| ScriptView::from_data(Ok(compiled(text)), None, None, Globals::default());
        let mut edited = view("x = 1");
        assert!(edited.draft().is_none());
        edited.state.as_mut().unwrap().source = "x = 2".into();
        let mut same = view("x = 1");
        assert!(same.restore_draft(edited.draft().unwrap()).is_whole());
        assert_eq!(same.state.as_ref().unwrap().source, "x = 2");
        assert_eq!(same.save_draft().unwrap().len(), 1);
        let mut other = view("x = 3");
        assert!(!other.restore_draft(edited.draft().unwrap()).is_whole());
        assert_eq!(other.state.as_ref().unwrap().source, "x = 2");
    }

    /// A script that did not decompile exactly is not saved from its text,
    /// Save All included; a file with the whole script is.
    #[test]
    fn an_inexact_script_is_saved_only_from_a_file() {
        let data = lua::compile_for_game(b"x = 1", b"@t.lua").unwrap();
        let inexact = |source: &str| {
            let mut view = ScriptView::from_data(Ok(data.clone()), None, None, Globals::default());
            let script = view.state.as_mut().unwrap();
            script.origin = Origin::Decompiled(Comparison::Different("a test".into()));
            script.source = source.into();
            view
        };
        let mut typed = inexact("x = 2");
        assert!(typed.save_draft().is_err());
        typed.state.as_mut().unwrap().loaded = true;
        assert_eq!(typed.save_draft().unwrap().len(), 1);
        let mut again = inexact("x = 1");
        again.state.as_mut().unwrap().source = again.state.as_ref().unwrap().recorded.clone();
        assert!(again.restore_draft(typed.draft().unwrap()).is_whole());
        assert_eq!(again.save_draft().unwrap().len(), 1);
    }

    #[test]
    fn recovery_checks_lua_source_even_when_bytecode_matches() {
        let data = lua::compile_for_game(b"x = 1", b"@t.lua").unwrap();
        let view = || ScriptView::from_data(Ok(data.clone()), None, None, Globals::default());
        let mut edited = view();
        edited.state.as_mut().unwrap().source = "x = ".into();
        let edit = edited.recovery_edit().unwrap();
        let mut fresh = view();
        assert!(fresh.recovery_compare(&edit).unwrap().1);
        assert!(fresh.recover(&edit));
        assert_eq!(fresh.state.as_ref().unwrap().source, "x = ");
        assert!(fresh.save_draft().is_err());
        fresh
            .state
            .as_mut()
            .unwrap()
            .recorded
            .push_str("-- changed");
        assert!(!fresh.recovery_compare(&edit).unwrap().1);
    }
}
