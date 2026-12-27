//! Local opt-in only. A copy of the game is not a copy of Documents.
use super::*;
use doctor_toolkit::play::profiles::story::{self, Binding, Entry};

fn invalid(key: &str) -> Error {
    Error::InvalidArgument(tr(key).into())
}

#[cfg(windows)]
fn windows_documents() -> Result<PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, ptr::null_mut};
    use windows_sys::Win32::UI::Shell::{CSIDL_PERSONAL, CSIDL_PROFILE, SHGetFolderPathW};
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
    if documents != profile.join("Documents") {
        return Err(invalid("story.account_error"));
    }
    Ok(documents)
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
        (LaunchMethod::Direct, None) => windows_documents(),
        #[cfg(unix)]
        (LaunchMethod::Wine { prefix, .. }, Some(dir)) => {
            let documents = wine_documents(dir, prefix.as_deref())?;
            *prefix = Some(dir.to_owned());
            Ok(documents)
        }
        _ => Err(invalid("diagnostic.method")),
    }
}

impl BrowserApp {
    pub(super) fn test_method(&self, profile: &TestProfile) -> Result<LaunchMethod> {
        let mut method = self
            .profile_method(&profile.installation)
            .ok_or_else(|| invalid("diagnostic.method"))?;
        if let Some(binding) = &profile.story
            && resolve(&mut method, binding.prefix.as_deref())? != binding.documents
        {
            return Err(invalid("story.changed"));
        }
        Ok(method)
    }
}

/// Keep the exact player identity; never reuse an old menu index.
pub(super) fn verify(profile: &TestProfile) -> Result<Option<super::super::resume::Target>> {
    let Some(binding) = &profile.story else {
        return Ok(None);
    };
    let entries = story::inspect(&binding.documents)?;
    let Some(player) = &binding.resume else {
        return Ok(None);
    };
    let index = entries
        .iter()
        .position(|e| &e.player == player && !e.languages.is_empty())
        .filter(|_| entries.len() <= 2 && entries.iter().all(|e| e.player.title == player.title))
        .ok_or_else(|| invalid("story.changed"))?;
    Ok(Some(super::super::resume::Target {
        index,
        rows: entries.len(),
    }))
}

#[derive(Default)]
pub(super) struct Setup {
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
    ) -> Result<()> {
        let mut method = app
            .profile_method(&profile.installation)
            .ok_or_else(|| invalid("diagnostic.method"))?;
        let documents = resolve(&mut method, prefix.as_deref())?;
        let list = story::inspect(&documents)?;
        self.list = Some((documents.clone(), list));
        profile.story = Some(Binding {
            prefix,
            documents,
            resume: None,
        });
        Ok(())
    }

    pub(super) fn ui(
        &mut self,
        ui: &mut egui::Ui,
        app: &BrowserApp,
        profile: &mut TestProfile,
    ) -> Result<()> {
        ui.weak(tr("story.scope"));
        #[cfg(windows)]
        {
            ui.checkbox(&mut self.confirmed, tr("story.confirm"));
            if ui
                .add_enabled(self.confirmed, egui::Button::new(tr("story.bind")))
                .clicked()
            {
                self.bind(app, profile, None)?;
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
            )?;
        }
        if profile.story.is_none() {
            ui.weak(tr("story.default"));
            return Ok(());
        }
        if ui.button(tr("story.reset")).clicked() {
            profile.story = None;
            self.list = None;
            return Ok(());
        }
        if ui.button(tr("story.read")).clicked() {
            app.test_method(profile)?;
            let dir = &profile.story.as_ref().unwrap().documents;
            self.list = Some((dir.clone(), story::inspect(dir)?));
        }
        let binding = profile.story.as_mut().unwrap();
        ui.label(binding.documents.display().to_string());
        ui.selectable_value(&mut binding.resume, None, tr("story.manual"));
        if let Some((_, entries)) = self
            .list
            .as_ref()
            .filter(|(dir, _)| dir == &binding.documents)
        {
            let supported = !entries.is_empty()
                && entries.len() <= 2
                && entries
                    .iter()
                    .all(|e| e.player.title == entries[0].player.title);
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
                        resolution: Some((1024, 768)),
                        ..Default::default()
                    };
                }
            }
        }
        ui.weak(tr("story.limit"));
        Ok(())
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
