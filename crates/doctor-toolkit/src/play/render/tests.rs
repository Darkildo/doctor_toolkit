use std::fs;

use super::*;

/// A PE header like the game's: `Characteristics` 0x0103.
fn pe() -> Vec<u8> {
    let mut d = vec![0u8; 0x400];
    d[..2].copy_from_slice(b"MZ");
    d[0x3C..0x40].copy_from_slice(&0x100u32.to_le_bytes());
    d[0x100..0x104].copy_from_slice(b"PE\0\0");
    d[0x100 + 22..0x100 + 24].copy_from_slice(&0x0103u16.to_le_bytes());
    d
}

#[test]
fn large_address_aware_flag() {
    let exe = pe();
    assert_eq!(is_large_address_aware(&exe), Some(false));
    let flagged = with_large_address_aware(&exe).unwrap();
    assert_eq!(is_large_address_aware(&flagged), Some(true));
    assert_eq!(&flagged[0x116..0x118], &0x0123u16.to_le_bytes());
    // Only those two bytes differ.
    let diff = exe.iter().zip(&flagged).filter(|(a, b)| a != b).count();
    assert_eq!(diff, 1);
    assert!(with_large_address_aware(b"not a PE").is_err());
    assert_eq!(is_large_address_aware(b"MZ"), None);
}

#[test]
fn options_make_the_module_configuration() {
    let o = GraphicsOptions::default();
    assert!(o.is_default() && !o.wants_module());
    assert_eq!(o.config(), RenderConfig::default());
    let o = GraphicsOptions {
        module: true,
        fps: 5,
        fov: 75,
        fxaa: true,
        sharpen: 400,
        draw_merge: true,
        laa: true,
        ..Default::default()
    };
    let c = o.config();
    assert!(c.draw_merge == 1 && c.draws() && !RenderConfig::default().draws());
    // Clamped like the module does.
    assert_eq!((c.fps, c.fov, c.sharpen), (10, 75, 100));
    assert!(c.fxaa && c.time_of_day && c.memory_log == 30);
    let json = serde_json::to_string(&o).unwrap();
    assert_eq!(serde_json::from_str::<GraphicsOptions>(&json).unwrap(), o);
    // Older settings without the section.
    assert_eq!(
        serde_json::from_str::<GraphicsOptions>("{}").unwrap(),
        GraphicsOptions::default()
    );
}

#[test]
fn install_for_a_launch_and_take_away() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let c = RenderConfig {
        fps: 60,
        ..Default::default()
    };
    let install = RenderInstall::write(root, b"MZ render", &c).unwrap();
    assert_eq!(
        fs::read(root.join("scripts/doctor_render.asi")).unwrap(),
        b"MZ render"
    );
    assert_eq!(
        RenderConfig::parse(&fs::read_to_string(root.join("scripts/doctor_render.cfg")).unwrap()),
        c
    );
    assert!(!permanent(root));
    fs::write(root.join("scripts/doctor_render.log"), "log").unwrap();
    assert!(install.restore().unwrap());
    assert!(!root.join("scripts").exists());
    assert_eq!(last_log(root).unwrap(), "log");

    // A player's own module: kept by a launch, refused for another.
    fs::create_dir_all(root.join("scripts")).unwrap();
    fs::write(root.join("scripts/keep.asi"), "x").unwrap();
    install_permanent(root, b"MZ own", &c).unwrap();
    assert!(permanent(root));
    assert!(RenderInstall::write(root, b"MZ render", &c).is_err());
    assert!(!restore_stale(root).unwrap());
    assert!(root.join("scripts/doctor_render.asi").is_file());
    assert!(uninstall_permanent(root).unwrap());
    assert!(!root.join("scripts/doctor_render.asi").exists());
    assert!(root.join("scripts/keep.asi").is_file());

    // A crash of the toolkit: the next launch takes it away, and a changed
    // configuration stays.
    let install = RenderInstall::write(root, b"MZ render", &c).unwrap();
    std::mem::forget(install);
    fs::write(root.join("scripts/doctor_render.cfg"), "fps=30").unwrap();
    assert!(restore_stale(root).unwrap());
    assert!(!root.join("scripts/doctor_render.asi").exists());
    assert!(root.join("scripts/doctor_render.cfg").is_file());
}

/// `doctor_render.cfg` without the module is the player's (R03).
#[test]
fn a_configuration_of_the_player_comes_back() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let cfg = root.join("scripts/doctor_render.cfg");
    fs::create_dir_all(root.join("scripts")).unwrap();
    fs::write(&cfg, "fov=90").unwrap();
    let c = RenderConfig::default();
    let install = RenderInstall::write(root, b"MZ render", &c).unwrap();
    assert_eq!(fs::read_to_string(&cfg).unwrap(), c.to_text());
    assert!(install.restore().unwrap());
    assert_eq!(fs::read_to_string(&cfg).unwrap(), "fov=90");
    std::mem::forget(RenderInstall::write(root, b"MZ render", &c).unwrap());
    assert!(restore_stale(root).unwrap());
    assert_eq!(fs::read_to_string(&cfg).unwrap(), "fov=90");
    assert!(!root.join("scripts/doctor_render.asi").exists());
}

#[test]
fn laa_only_where_the_executable_is_ours_to_start() {
    assert!(
        laa_problem(&LaunchMethod::Wine {
            prefix: None,
            wine: None,
            dll_overrides: None
        })
        .is_none()
    );
    assert!(laa_problem(&LaunchMethod::Direct).is_none());
    assert!(laa_problem(&LaunchMethod::Steam { app_id: 1 }).is_some());
    assert!(laa_problem(&LaunchMethod::Lutris { game: "gf2".into() }).is_some());
}

#[test]
fn plans_point_at_the_mirror() {
    let mut plan = LaunchPlan {
        program: "wine".into(),
        args: vec![
            "explorer".into(),
            "/desktop=x,1x1".into(),
            "/games/gf2/godfather2.exe".into(),
        ],
        env: Vec::new(),
        dir: "/games/gf2".into(),
        detached: false,
    };
    retarget(
        &mut plan,
        Path::new("/games/gf2"),
        Path::new("/cache/m/game"),
    );
    // As paths: on Windows the last separator is another one.
    assert_eq!(
        Path::new(&plan.args[2]),
        Path::new("/cache/m/game/godfather2.exe")
    );
    assert_eq!(plan.args[0], "explorer");
    assert_eq!(plan.dir, Path::new("/cache/m/game"));
    let mut direct = LaunchPlan {
        program: "/games/gf2/godfather2.exe".into(),
        args: Vec::new(),
        env: Vec::new(),
        dir: "/games/gf2".into(),
        detached: false,
    };
    retarget(&mut direct, Path::new("/games/gf2"), Path::new("/m"));
    assert_eq!(Path::new(&direct.program), Path::new("/m/godfather2.exe"));
}

#[cfg(unix)]
#[test]
fn mirror_with_a_flagged_copy_leaves_the_game_alone() {
    let (dir, game) = crate::workspace::tests::fake_game();
    let root = game.root().to_path_buf();
    fs::write(root.join("godfather2.exe"), pe()).unwrap();
    fs::create_dir_all(root.join("scripts")).unwrap();
    fs::write(root.join("scripts/doctor_live.asi"), "live").unwrap();
    let before = fs::read(root.join("godfather2.exe")).unwrap();
    let mirror_dir = dir.path().join("../mirror-test-laa");
    let mirror = LaaMirror::build(&game, &mirror_dir).unwrap();
    let exe = mirror.root().join("godfather2.exe");
    assert!(!fs::symlink_metadata(&exe).unwrap().file_type().is_symlink());
    assert_eq!(is_large_address_aware(&fs::read(&exe).unwrap()), Some(true));
    // Everything else is a link to the game.
    let live = mirror.root().join("scripts/doctor_live.asi");
    assert!(
        fs::symlink_metadata(&live)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(fs::read(root.join("godfather2.exe")).unwrap(), before);
    // The module's log, written next to the module in the mirror, comes
    // back to the game's scripts/ for its launch to take away.
    fs::write(mirror.root().join("scripts/doctor_live.log"), "log").unwrap();
    mirror.finish(&root).unwrap();
    assert!(!mirror_dir.exists());
    assert_eq!(
        fs::read_to_string(root.join("scripts/doctor_live.log")).unwrap(),
        "log"
    );
}

/// The mirror of hard links (Windows without Developer Mode): what the game
/// writes in place is a copy, given back afterwards; a file changed in the
/// game folder meanwhile stays.
#[test]
fn a_mirror_of_hard_links_keeps_the_originals_and_gives_settings_back() {
    use super::super::links::{self, LinkKind};
    use super::super::overlay::{Overlay, Streams};
    let (dir, game) = crate::workspace::tests::fake_game();
    let root = game.root().to_path_buf();
    let reports = crate::crash::dir(&root);
    fs::create_dir_all(&reports).unwrap();
    for (rel, data) in [
        ("godfather2.exe", pe()),
        ("scripts/doctor_live.asi", b"live".to_vec()),
        ("imgui.ini", b"old".to_vec()),
        ("GL.ini", b"old".to_vec()),
    ] {
        fs::create_dir_all(root.join(rel).parent().unwrap()).unwrap();
        fs::write(root.join(rel), data).unwrap();
    }
    fs::write(reports.join("crash-1.txt"), "earlier").unwrap();
    fs::write(reports.join("crash-1.dmp"), "earlier").unwrap();
    let mirror_dir = dir.path().with_extension("mirror-hard");
    let overlay = Overlay::build_linked(
        &game,
        None,
        None,
        &mirror_dir,
        Streams::Rebuilt,
        &[LinkKind::Hard],
    )
    .unwrap();
    let mirror = LaaMirror::flagged(&game, overlay).unwrap();
    let in_mirror = |rel: &str| mirror.root().join(rel);
    assert!(links::same_file(
        &in_mirror("scripts/doctor_live.asi"),
        &root.join("scripts/doctor_live.asi")
    ));
    assert_eq!(fs::read(root.join("godfather2.exe")).unwrap(), pe());
    // Written in place by the game: the original does not change yet.
    fs::write(in_mirror("imgui.ini"), "new").unwrap();
    assert_eq!(fs::read(root.join("imgui.ini")).unwrap(), b"old");
    fs::write(in_mirror("GL.ini"), "of the game").unwrap();
    let file = fs::File::create(root.join("GL.ini")).unwrap();
    file.set_modified(std::time::SystemTime::UNIX_EPOCH)
        .unwrap();
    let new_report = crate::crash::dir(mirror.root()).join("crash-2.txt");
    fs::write(new_report, "new").unwrap();
    mirror.finish(&root).unwrap();
    assert!(!mirror_dir.exists());
    let read = |p: PathBuf| fs::read_to_string(p).unwrap();
    assert_eq!(read(root.join("imgui.ini")), "new");
    assert_eq!(read(root.join("GL.ini")), "", "changed there meanwhile");
    assert_eq!(read(reports.join("crash-1.txt")), "earlier");
    assert_eq!(read(reports.join("crash-1.dmp")), "earlier");
    assert_eq!(read(reports.join("crash-2.txt")), "new");
    assert_eq!(read(root.join("scripts/doctor_live.asi")), "live");
}

#[test]
fn old_launch_settings_and_explicit_radii() {
    let mut o: GraphicsOptions = serde_json::from_str(r#"{"module":true}"#).unwrap();
    assert_eq!(o.config().world_radius, streaming::STOCK);
    assert_eq!(o.config().world_keep, streaming::KEEP);
    o.world_radius = [250, 400, 1500];
    o.world_keep = 8;
    assert_eq!(o.config().world_radius, o.world_radius);
    assert_eq!(o.config().world_keep, 8);
    o.world_radius[0] = 255;
    o.world_keep = 11;
    assert_eq!(o.config().world_radius, streaming::STOCK);
    assert_eq!(o.config().world_keep, streaming::KEEP);
}

#[test]
fn distant_shadow_experiment_runs_only_without_merging() {
    use doctor_toolkit_live::render::shadow::Mode;
    let mut o = GraphicsOptions {
        module: true,
        reduce_shadows: true,
        ..Default::default()
    };
    let c = o.config();
    assert!(c.draws() && c.draw_log > 0);
    assert_eq!(c.shadow_test, Mode::Last);
    assert_eq!(RenderConfig::parse(&c.to_text()), c);
    o.draw_merge = true;
    assert_eq!(o.config().shadow_test, Mode::Off);
    assert_eq!(
        RenderConfig::parse("shadow_test=last").shadow_test,
        Mode::Off
    );
    assert_eq!(
        RenderConfig::parse("shadow_test=last\ndraw_log=8\ndraw_filter=1").shadow_test,
        Mode::Off
    );
}

/// A launch that was stopped has left its crash report in the mirror: the
/// next one takes the mirror away, not the report.
#[test]
fn the_reports_of_a_stopped_launch_outlive_its_mirror() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let Some(mirror) = laa_dir(root) else {
        return;
    };
    let name = "crash-20261116-125500.txt";
    let from = crate::crash::dir(&mirror.join("game"));
    fs::create_dir_all(&from).unwrap();
    fs::write(from.join(name), "a report").unwrap();
    assert!(remove_stale_mirror(root).unwrap());
    assert!(!mirror.exists());
    let kept = crate::crash::dir(root).join(name);
    assert_eq!(fs::read_to_string(kept).unwrap(), "a report");
    assert!(!remove_stale_mirror(root).unwrap());
}
