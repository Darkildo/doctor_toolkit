//! Local opt-in only. A copy of the game is not a copy of Documents.
use super::*;
use doctor_toolkit::play::profiles::story::{self, Binding, Entry};

fn invalid(key: &str) -> Error {
    Error::InvalidArgument(tr(key).into())
}

#[cfg(windows)]
fn windows_folders() -> Result<(PathBuf, PathBuf)> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, ptr::null_mut};
    use windows_sys::Win32::UI::Shell::{
        CSIDL_LOCAL_APPDATA, CSIDL_PERSONAL, CSIDL_PROFILE, SHGetFolderPathW,
    };
    fn folder(id: u32) -> Option<PathBuf> {
        let mut buf = [0; 260];
        // SAFETY: SHGetFolderPathW writes at most MAX_PATH code units.
        let hr =
            unsafe { SHGetFolderPathW(null_mut(), id as i32, null_mut(), 0, buf.as_mut_ptr()) };
        if hr != 0 {
            return None;
        }
        let n = buf.iter().position(|&x| x == 0)?;
        std::fs::canonicalize(OsString::from_wide(&buf[..n])).ok()
    }
    let documents = folder(CSIDL_PERSONAL).ok_or_else(|| invalid("story.account_error"))?;
    let profile = folder(CSIDL_PROFILE).ok_or_else(|| invalid("story.account_error"))?;
    let local = folder(CSIDL_LOCAL_APPDATA).ok_or_else(|| invalid("story.account_error"))?;
    if documents != profile.join("Documents") || local != profile.join("AppData/Local") {
        return Err(invalid("story.account_error"));
    }
    Ok((documents, local))
}

#[cfg(unix)]
fn wine_documents(prefix: &Path, normal: Option<&Path>) -> Result<PathBuf> {
    let fail = || invalid("story.prefix_error");
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(fail)?;
    let normal_paths = [
        normal.map(PathBuf::from),
        std::env::var_os("WINEPREFIX").map(PathBuf::from),
        Some(home.join(".wine")),
    ];
    if !prefix.is_absolute()
        || prefix.canonicalize().ok().as_deref() != Some(prefix)
        || normal_paths
            .iter()
            .flatten()
            .any(|p| p.canonicalize().is_ok_and(|dir| dir == prefix))
        || prefix.join("dosdevices/c:").canonicalize().ok() != Some(prefix.join("drive_c"))
    {
        return Err(fail());
    }
    // Require both registry entries and the actual C: mount to agree.
    let registry = std::fs::read_to_string(prefix.join("user.reg")).map_err(|_| fail())?;
    let mut personal = registry
        .lines()
        .filter_map(|s| s.strip_prefix("\"Personal\"="));
    let path = personal
        .next()
        .and_then(|s| s.strip_prefix(r#""C:\\users\\"#))
        .and_then(|s| s.strip_suffix(r#"\\Documents""#))
        .ok_or_else(fail)?;
    if path.is_empty()
        || path.contains(['\\', '/', ':'])
        || matches!(path, "." | ".." | "Public")
        || personal.next() != Some(r#"str(2):"%USERPROFILE%\\Documents""#)
        || personal.next().is_some()
    {
        return Err(fail());
    }
    let documents = prefix.join("drive_c/users").join(path).join("Documents");
    // A private-looking folder can still be the target of an ordinary
    // Wine profile's Documents link. Check that direction as well.
    let shared = normal_paths.iter().flatten().any(|dir| {
        std::fs::read_dir(dir.join("drive_c/users"))
            .into_iter()
            .flatten()
            .flatten()
            .any(|account| {
                account
                    .path()
                    .join("Documents")
                    .canonicalize()
                    .is_ok_and(|p| p == documents)
            })
    });
    if shared
        || !documents.is_dir()
        || documents.canonicalize().ok().as_ref() != Some(&documents)
        || home.join("Documents").canonicalize().ok().as_ref() == Some(&documents)
    {
        return Err(fail());
    }
    Ok(documents)
}

fn resolve(method: &mut LaunchMethod, test: Option<&Path>) -> Result<PathBuf> {
    match (method, test) {
        #[cfg(windows)]
        (LaunchMethod::Direct, None) => windows_folders().map(|(d, _)| d),
        #[cfg(unix)]
        (LaunchMethod::Wine { prefix, .. }, Some(dir)) => {
            let documents = wine_documents(dir, prefix.as_deref())?;
            *prefix = Some(dir.to_owned());
            Ok(documents)
        }
        _ => Err(invalid("diagnostic.method")),
    }
}

fn local_data(documents: &Path, prefix: Option<&Path>) -> Result<PathBuf> {
    #[cfg(windows)]
    {
        let _ = prefix;
        let (expected, local) = windows_folders()?;
        if expected != documents {
            return Err(invalid("story.changed"));
        }
        Ok(local)
    }
    #[cfg(unix)]
    {
        let fail = || invalid("story.prefix_error");
        let account = documents.parent().ok_or_else(fail)?;
        let name = account
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(fail)?;
        let registry = std::fs::read_to_string(prefix.ok_or_else(fail)?.join("user.reg"))
            .map_err(|_| fail())?;
        let mut paths = registry
            .lines()
            .filter_map(|s| s.strip_prefix("\"Local AppData\"="));
        let expected = format!(r#""C:\\users\\{name}\\AppData\\Local""#);
        if paths.next() != Some(expected.as_str())
            || paths.next() != Some(r#"str(2):"%USERPROFILE%\\AppData\\Local""#)
            || paths.next().is_some()
        {
            return Err(fail());
        }
        let local = account.join("AppData/Local");
        if !local.is_dir() || local.canonicalize().ok().as_deref() != Some(&local) {
            return Err(fail());
        }
        Ok(local)
    }
}

impl BrowserApp {
    pub(super) fn test_method(&self, profile: &TestProfile) -> Result<LaunchMethod> {
        let mut method = self
            .profile_method(&profile.installation)
            .ok_or_else(|| invalid("diagnostic.method"))?;
        if let Some(binding) = &profile.story {
            let docs = resolve(&mut method, binding.prefix.as_deref())?;
            if docs != binding.documents {
                return Err(invalid("story.changed"));
            }
            if let Some(sandbox) = &binding.sandbox
                && local_data(&docs, binding.prefix.as_deref())? != sandbox.local
            {
                return Err(invalid("story.changed"));
            }
        }
        if enabled(profile)
            && let LaunchMethod::Wine { dll_overrides, .. } = &mut method
        {
            *dll_overrides = Some("dinput8=n,b;d3d9=b".into());
        }
        Ok(method)
    }
}

pub(super) fn enabled(profile: &TestProfile) -> bool {
    profile.story.as_ref().is_some_and(|b| b.live.enabled)
}

/// Keep native modules out of reusable copies and saved build archives.
pub(super) fn storage(profile: &TestProfile, mut options: StorageOptions) -> StorageOptions {
    if enabled(profile) || profile.story.as_ref().is_some_and(|b| b.sandbox.is_some()) {
        options.reuse = false;
    }
    options
}

/// Run only after staging and archiving approved data in a disposable copy.
pub(super) fn prepare(
    dir: &tempfile::TempDir,
    profile: &TestProfile,
) -> Result<Option<doctor_toolkit::live::ModuleInstall>> {
    use doctor_toolkit::live::{self, ModuleInstall};
    if let Some(binding) = &profile.story
        && let Some(sandbox) = &binding.sandbox
    {
        sandbox.redirect_copy(&binding.documents, dir, &profile.installation)?;
    }
    let Some(binding) = profile.story.as_ref().filter(|b| b.live.enabled) else {
        return Ok(None);
    };
    let root = dir.path();
    if root.canonicalize().ok() == profile.installation.canonicalize().ok()
        || live::loader::offered(root).is_none()
        || ["scripts", "plugins", "_doctor_toolkit/live"]
            .iter()
            .any(|d| root.join(d).symlink_metadata().is_ok())
    {
        return Err(invalid("story.live_loader"));
    }
    let file = live::module_binary().ok_or_else(|| invalid("live.no_module"))?;
    let module = std::fs::read(&file).map_err(|e| Error::io(&file, e))?;
    let install = ModuleInstall::write(root, &module, &binding.live.config())?;
    if !root.join("dinput8.dll").is_file() {
        return Err(invalid("story.live_loader"));
    }
    Ok(Some(install))
}

fn supported(entries: &[Entry]) -> bool {
    let mut names = std::collections::BTreeSet::new();
    !entries.is_empty()
        && entries.len() <= story::MAX_ROWS
        && entries.iter().all(|e| {
            e.player.title == entries[0].player.title
                && names.insert(e.player.name.trim().to_lowercase())
        })
}

/// Keep the exact player identity; never reuse an old menu index.
pub(super) fn verify(profile: &TestProfile) -> Result<Option<super::super::resume::Target>> {
    let Some(binding) = &profile.story else {
        return Ok(None);
    };
    let entries = binding.entries()?;
    let Some(player) = &binding.resume else {
        return Ok(None);
    };
    let index = entries
        .iter()
        .position(|e| &e.player == player && !e.languages.is_empty())
        .filter(|_| supported(&entries))
        .ok_or_else(|| invalid("story.changed"))?;
    Ok(Some(super::super::resume::Target {
        index,
        rows: entries.len(),
    }))
}

// Scope the translation to the EXE check. A linked file in Documents
// or an incompatible game version needs a different remedy.
fn check_private_exe(root: &Path) -> Result<()> {
    story::Sandbox::supported(root).map_err(|error| {
        if matches!(error, Error::InvalidArgument(_))
            && let Some(path) = story::Sandbox::linked_executable(root)
        {
            return Error::InvalidArgument(trf("story.linked_exe", &[("path", &path.display())]));
        }
        error
    })
}

fn message(error: Error) -> String {
    match error {
        Error::InvalidArgument(text) => text,
        other => other.to_string(),
    }
}

#[derive(Default)]
pub(super) struct Setup {
    bind_error: Option<String>,
    read_error: Option<String>,
    list: Option<(PathBuf, Vec<Entry>)>,
    #[cfg(windows)]
    confirmed: bool,
}

impl Setup {
    fn bind(
        &mut self,
        app: &BrowserApp,
        profile: &mut TestProfile,
        prefix: Option<PathBuf>,
        private: bool,
        source: Option<&Path>,
    ) -> Result<()> {
        let mut method = app
            .profile_method(&profile.installation)
            .ok_or_else(|| invalid("diagnostic.method"))?;
        let documents = resolve(&mut method, prefix.as_deref())?;
        let sandbox = if private {
            if !play::game_processes().is_empty() {
                return Err(invalid("diagnostic.busy"));
            }
            check_private_exe(&profile.installation)?;
            let local = local_data(&documents, prefix.as_deref())?;
            Some(story::Sandbox::create(&documents, &local, source)?)
        } else {
            None
        };
        let binding = Binding {
            sandbox,
            prefix,
            documents,
            resume: None,
            live: Default::default(),
        };
        self.accept(profile, binding)
    }

    fn accept(&mut self, profile: &mut TestProfile, binding: Binding) -> Result<()> {
        self.list = Some((binding.folder(), binding.entries()?));
        profile.story = Some(binding);
        self.bind_error = None;
        self.read_error = None;
        Ok(())
    }

    fn update_list(&mut self, binding: &Binding, entries: Result<Vec<Entry>>) {
        match entries {
            Ok(entries) => {
                self.list = Some((binding.folder(), entries));
                self.read_error = None;
            }
            Err(error) => {
                self.list = None;
                self.read_error = Some(message(error));
            }
        }
    }

    fn choose(
        &mut self,
        ui: &mut egui::Ui,
        app: &BrowserApp,
        profile: &mut TestProfile,
    ) -> Result<()> {
        ui.weak(tr("story.scope"));
        let blank = ui.button(tr("story.private_empty")).clicked();
        let import = ui.button(tr("story.private_copy")).clicked();
        if blank || import {
            #[cfg(unix)]
            let prefix = {
                let Some(dir) = rfd::FileDialog::new()
                    .set_title(tr("story.prefix"))
                    .pick_folder()
                else {
                    return Ok(());
                };
                Some(dir.canonicalize().map_err(|e| Error::io(&dir, e))?)
            };
            #[cfg(windows)]
            let prefix = None;
            let source = if import {
                let Some(dir) = rfd::FileDialog::new()
                    .set_title(tr("story.private_source"))
                    .pick_folder()
                else {
                    return Ok(());
                };
                if dir.is_symlink() {
                    return Err(invalid("story.changed"));
                }
                Some(dir.canonicalize().map_err(|e| Error::io(&dir, e))?)
            } else {
                None
            };
            self.bind(app, profile, prefix, true, source.as_deref())?;
        }
        ui.weak(tr("story.legacy"));
        #[cfg(windows)]
        {
            ui.checkbox(&mut self.confirmed, tr("story.confirm"));
            if ui
                .add_enabled(self.confirmed, egui::Button::new(tr("story.bind")))
                .clicked()
            {
                self.bind(app, profile, None, false, None)?;
            }
        }
        #[cfg(unix)]
        if ui.button(tr("story.prefix")).clicked()
            && let Some(prefix) = rfd::FileDialog::new().pick_folder()
        {
            self.bind(
                app,
                profile,
                Some(prefix.canonicalize().map_err(|e| Error::io(&prefix, e))?),
                false,
                None,
            )?;
        }
        Ok(())
    }

    pub(super) fn ui(&mut self, ui: &mut egui::Ui, app: &BrowserApp, profile: &mut TestProfile) {
        // Keep feedback beside the action that failed, independently of
        // errors from checking, saving or running the whole test profile.
        let result = self.choose(ui, app, profile);
        let failed = result.is_err();
        if let Err(error) = result {
            self.bind_error = Some(message(error));
        }
        if let Some(text) = &self.bind_error {
            let response = ui.colored_label(
                doctor_toolkit_mods::theme::status(ui, doctor_toolkit_mods::BAD),
                text,
            );
            if failed {
                response.scroll_to_me(Some(egui::Align::Center));
            }
        }
        if profile.story.is_none() {
            ui.weak(tr("story.default"));
            return;
        }
        if ui.button(tr("story.reset")).clicked() {
            profile.story = None;
            *self = Self::default();
            return;
        }
        if ui.button(tr("story.read")).clicked() {
            let binding = profile.story.as_ref().unwrap();
            self.update_list(
                binding,
                app.test_method(profile).and_then(|_| binding.entries()),
            );
        }
        if let Some(text) = &self.read_error {
            ui.colored_label(
                doctor_toolkit_mods::theme::status(ui, doctor_toolkit_mods::BAD),
                text,
            );
        }
        let binding = profile.story.as_mut().unwrap();
        ui.label(binding.folder().display().to_string());
        if let Some(sandbox) = &binding.sandbox {
            ui.label(sandbox.local.join(sandbox.name()).display().to_string());
            ui.weak(tr("story.private_hint"));
        }
        ui.checkbox(&mut binding.live.enabled, tr("story.live_enable"));
        if binding.live.enabled {
            ui.checkbox(&mut binding.live.writes, tr("live.writes"))
                .on_hover_text(tr("live.writes_hint"));
            ui.weak(tr("story.live_hint"));
        } else {
            binding.live.writes = false;
        }
        ui.selectable_value(&mut binding.resume, None, tr("story.manual"));
        if let Some((_, entries)) = self
            .list
            .as_ref()
            .filter(|(dir, _)| dir == &binding.folder())
        {
            let supported = supported(entries);
            if !supported {
                ui.weak(tr("story.unsupported"));
            }
            for entry in entries {
                let langs = entry
                    .languages
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ");
                let label = format!(
                    "{} · {} · {}",
                    entry.player.name,
                    entry.player.id,
                    if langs.is_empty() {
                        tr("story.none")
                    } else {
                        &langs
                    }
                );
                if ui
                    .add_enabled(
                        supported && !entry.languages.is_empty(),
                        egui::Button::selectable(
                            binding.resume.as_ref() == Some(&entry.player),
                            label,
                        ),
                    )
                    .clicked()
                {
                    binding.resume = Some(entry.player.clone());
                    profile.start = play::start::StartOptions {
                        windowed: Some(true),
                        resolution: profile
                            .start
                            .resolution
                            .filter(|&s| story::supported_resolution(s))
                            .or(Some((1024, 768))),
                        ..Default::default()
                    };
                }
            }
        }
        ui.weak(tr("story.limit"));
    }
}

pub(super) fn camera(ui: &mut egui::Ui, app: &mut BrowserApp, profile: &mut TestProfile) {
    let Some(level) = app.panel_level.and_then(|id| app.levels.get(&id)) else {
        return;
    };
    let Some(game) = &app.game else { return };
    let eye = level.camera().eye;
    let streams: std::collections::BTreeSet<_> = level
        .streams_with_objects()
        .into_iter()
        .filter_map(|i| play::start::top_level_stream(&game.streams().get(i)?.stream_name()))
        .collect();
    let stream = match streams.len() {
        1 => streams.first(),
        _ => profile
            .start
            .streams
            .first()
            .filter(|s| streams.contains(*s)),
    };
    let Some(stream) = stream.cloned() else {
        ui.weak(tr("play.here_no_stream"));
        return;
    };
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("story.camera"));
        ui.weak(&stream);
        match app.spawns(&stream) {
            None => {
                ui.spinner();
            }
            Some(Err(error)) => {
                ui.weak(error);
            }
            Some(Ok(points)) => {
                if let Some((point, distance)) = play::start::nearest_spawn(points, eye) {
                    if ui
                        .button(format!("{} · {distance:.0} m", tr("play.here_use_nearest")))
                        .clicked()
                    {
                        profile.start.streams = vec![stream.clone()];
                        profile.start.spawn = Some(point.guid.to_string());
                        if let Some(story) = &mut profile.story {
                            story.resume = None;
                        }
                    }
                } else {
                    ui.weak(tr("play.here_no_points"));
                }
            }
        }
    });
}

#[test]
fn linked_executable_feedback_ends_with_the_successful_binding() {
    use std::fs;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let exe = root.join("godfather2.exe");
    fs::write(&exe, b"fixture").unwrap();
    let wrong_build = check_private_exe(&root).unwrap_err();
    assert_eq!(
        wrong_build.to_string(),
        story::Sandbox::supported(&root).unwrap_err().to_string()
    );
    fs::hard_link(&exe, root.join("other-name")).unwrap();
    let error = message(check_private_exe(&root).unwrap_err());
    assert_eq!(error, trf("story.linked_exe", &[("path", &exe.display())]));
    for lang in ["ru", "en"] {
        let table = doctor_toolkit_mods::i18n::table(lang).unwrap();
        assert!(table.strings["story.linked_exe"].contains("{path}"));
    }

    let mut setup = Setup {
        bind_error: Some(error),
        ..Default::default()
    };
    let mut profile = TestProfile {
        installation: root.clone(),
        name: "test".into(),
        mods: vec![],
        start: Default::default(),
        story: None,
    };
    // Binding a separate test account does not use a private EXE.
    let mut binding = Binding {
        documents: root.join("Documents"),
        sandbox: None,
        prefix: None,
        resume: None,
        live: Default::default(),
    };
    assert!(setup.accept(&mut profile, binding.clone()).is_err());
    assert!(setup.bind_error.is_some() && profile.story.is_none());
    fs::create_dir(&binding.documents).unwrap();
    binding.documents = binding.documents.canonicalize().unwrap();
    setup.accept(&mut profile, binding).unwrap();
    assert!(setup.bind_error.is_none() && setup.list.is_some());
    let bound = profile.story.as_ref().unwrap();
    setup.update_list(bound, Err(invalid("story.changed")));
    assert!(setup.read_error.is_some() && setup.list.is_none());
    setup.update_list(bound, bound.entries());
    assert!(setup.read_error.is_none() && setup.list.is_some());
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn only_a_dedicated_prefix_with_private_documents() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let docs = root.join("drive_c/users/test/Documents");
        fs::create_dir_all(&docs).unwrap();
        fs::create_dir(root.join("dosdevices")).unwrap();
        symlink("../drive_c", root.join("dosdevices/c:")).unwrap();
        let registry = br#""Personal"="C:\\users\\test\\Documents"
"Personal"=str(2):"%USERPROFILE%\\Documents"
"#;
        fs::write(root.join("user.reg"), registry).unwrap();
        assert_eq!(wine_documents(&root, None).unwrap(), docs);
        assert!(wine_documents(&root, Some(&root)).is_err());
        let ordinary = tempfile::tempdir().unwrap();
        let other = ordinary.path().join("drive_c/users/other");
        fs::create_dir_all(&other).unwrap();
        symlink(&docs, other.join("Documents")).unwrap();
        assert!(wine_documents(&root, Some(ordinary.path())).is_err());
        fs::remove_dir(&docs).unwrap();
        symlink(&root, &docs).unwrap();
        assert!(wine_documents(&root, None).is_err());
        fs::remove_file(&docs).unwrap();
        fs::create_dir(&docs).unwrap();
        assert!(local_data(&docs, Some(&root)).is_err());
        let local = docs.parent().unwrap().join("AppData/Local");
        fs::create_dir_all(&local).unwrap();
        let data = String::from_utf8_lossy(registry)
            .replace("Personal", "Local AppData")
            .replace("Documents", r"AppData\\Local");
        fs::write(root.join("user.reg"), data).unwrap();
        assert_eq!(local_data(&docs, Some(&root)).unwrap(), local);
        fs::write(root.join("user.reg"), b"").unwrap();
        assert!(wine_documents(&root, None).is_err());
    }
    #[test]
    #[ignore = "requires local test Documents from Wine"]
    fn saved_profiles() {
        let dir = PathBuf::from(std::env::var_os("GF2_MENU_FIXTURES").unwrap());
        for (folder, rows) in [("saves", 1), ("two", 2)] {
            let entries = story::inspect(&dir.join(folder).join("Documents")).unwrap();
            assert_eq!(entries.len(), rows);
            assert_eq!(entries[0].player.name, "bench");
            assert!(entries[0].languages.contains("EN"));
        }
    }
}

#[test]
fn live_is_per_binding_and_disables_reuse_without_touching_originals() {
    let installation = tempfile::tempdir().unwrap();
    let copy = tempfile::tempdir().unwrap();
    let path = installation.path().join("dinput8.dll");
    std::fs::write(&path, b"personal").unwrap();
    let options = StorageOptions {
        reuse: true,
        archive: true,
    };
    let mut profile = TestProfile {
        name: "test".into(),
        installation: installation.path().into(),
        mods: vec![],
        start: Default::default(),
        story: None,
    };
    assert_eq!(storage(&profile, options), options);
    assert!(prepare(&copy, &profile).unwrap().is_none());
    profile.story = Some(Binding {
        documents: installation.path().into(),
        prefix: None,
        resume: None,
        sandbox: None,
        live: doctor_toolkit::live::LiveOptions {
            enabled: true,
            writes: false,
        },
    });
    assert_eq!(
        storage(&profile, options),
        StorageOptions {
            reuse: false,
            archive: true
        }
    );
    assert!(prepare(&installation, &profile).is_err());
    std::fs::write(copy.path().join("dinput8.dll"), b"conflicting").unwrap();
    assert!(prepare(&copy, &profile).is_err());
    assert_eq!(std::fs::read(path).unwrap(), b"personal");
}

#[test]
#[ignore = "requires local toolkit loader and Live module"]
fn disposable_live_copy_restores_after_cancellation_and_clean_run() {
    use doctor_toolkit::live;
    let installation = tempfile::tempdir().unwrap();
    let copy = tempfile::tempdir().unwrap();
    let original = installation.path().join("dinput8.dll");
    std::fs::write(&original, b"original loader").unwrap();
    let mut profile = TestProfile {
        name: "test".into(),
        installation: installation.path().into(),
        mods: vec![],
        start: Default::default(),
        story: Some(Binding {
            documents: installation.path().into(),
            prefix: None,
            sandbox: None,
            resume: None,
            live: live::LiveOptions {
                enabled: true,
                writes: false,
            },
        }),
    };
    for cancel in [true, false] {
        let copy = tempfile::tempdir().unwrap();
        let module = prepare(&copy, &profile).unwrap().unwrap();
        assert!(live::installed(copy.path()));
        assert!(!module.config().writes);
        assert!(copy.path().join("dinput8.dll").is_file());
        if cancel {
            drop(module)
        } else {
            module.restore().unwrap();
        }
        assert!(!live::installed(copy.path()));
        assert!(!copy.path().join("dinput8.dll").exists());
    }
    profile.story.as_mut().unwrap().live = Default::default();
    assert!(prepare(&copy, &profile).unwrap().is_none());
    assert!(!live::installed(copy.path()));
    assert_eq!(std::fs::read(original).unwrap(), b"original loader");
}
