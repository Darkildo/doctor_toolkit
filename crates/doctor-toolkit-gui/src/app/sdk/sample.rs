//! Create a stand-alone example, build the known template in a private
//! directory and inspect the actual PE exports without loading a DLL.
use doctor_toolkit::mods::native::{self, PLATFORM_ABI};
use doctor_toolkit_mods::i18n::{tr, trf};
use object::read::{ExportTarget, NameOrOrdinal, Object, pe::PeFile32};
use std::{
    fs,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::Command,
};

pub(super) const GNU: &str = "i686-pc-windows-gnu";
pub(super) const MSVC: &str = "i686-pc-windows-msvc";

#[derive(Clone, Debug)]
pub(super) struct Sample {
    pub dir: PathBuf,
    pub name: String,
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn template(name: &str) -> Vec<(&'static str, String)> {
    let version = env!("CARGO_PKG_VERSION");
    vec![
        (
            "Cargo.toml",
            format!(
                r#"[package]
name = "sdk-example"
version = "0.1.0"
edition = "2024"
publish = false

[workspace]
members = ["sdk"]

[lib]
name = "sdk_example"
crate-type = ["cdylib"]

[dependencies]
doctor-toolkit-sdk = {{ path = "sdk" }}

[package.metadata.doctor]
module = "{name}.asi"
platform_abi = {PLATFORM_ABI}
"#
            ),
        ),
        (
            "src/lib.rs",
            include_str!("example.rs.in")
                .replace("@NAME@", name)
                .replace("@ABI@", &PLATFORM_ABI.to_string()),
        ),
        (
            "sdk/Cargo.toml",
            format!(
                r#"[package]
name = "doctor-toolkit-sdk"
version = "{version}"
edition = "2024"
license = "GPL-3.0-only"
publish = false

[lib]
name = "doctor_sdk"
"#
            ),
        ),
        (
            "sdk/src/lib.rs",
            include_str!("../../../../doctor-toolkit-sdk/src/lib.rs").into(),
        ),
        (
            "sdk/src/abi.rs",
            include_str!("../../../../doctor-toolkit-sdk/src/abi.rs").into(),
        ),
        (
            "sdk/include/doctor_sdk.h",
            include_str!("../../../../doctor-toolkit-sdk/include/doctor_sdk.h").into(),
        ),
        ("LICENSE", include_str!("../../../../../LICENSE").into()),
    ]
}

fn write_new(path: &Path, data: &[u8]) -> Result<(), String> {
    let mut file = fs::File::create_new(path).map_err(err)?;
    file.write_all(data).map_err(err)?;
    file.sync_all().map_err(err)
}

pub(super) fn create(parent: &Path, name: &str) -> Result<Sample, String> {
    if !native::is_module_name(&format!("{name}.asi")) {
        return Err(tr("sdk.name_error").into());
    }
    let dir = parent.join(name);
    fs::create_dir(&dir).map_err(err)?;
    for folder in ["src", "sdk", "sdk/src", "sdk/include"] {
        fs::create_dir(dir.join(folder)).map_err(err)?;
    }
    for (path, text) in template(name) {
        write_new(&dir.join(path), text.as_bytes())?;
    }
    Ok(Sample {
        dir,
        name: name.into(),
    })
}

pub(super) fn tail(path: &Path) -> Result<String, String> {
    let mut f = fs::File::open(path).map_err(err)?;
    let len = f.metadata().map_err(err)?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(32768)))
        .map_err(err)?;
    let mut buf = Vec::new();
    f.take(32768).read_to_end(&mut buf).map_err(err)?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

fn cargo(dir: &Path, args: &[&str]) -> Result<(), String> {
    let log = dir.join("build.log");
    let file = fs::File::create(&log).map_err(err)?;
    let status = Command::new("cargo")
        .current_dir(dir)
        .env("CARGO_TARGET_DIR", dir.join("target"))
        .env_remove("CARGO_BUILD_TARGET")
        .args(args)
        .arg("--offline")
        .stdout(file.try_clone().map_err(err)?)
        .stderr(file)
        .status()
        .map_err(|e| format!("cargo {} — {e}", args.join(" ")))?;
    if !status.success() {
        return Err(format!(
            "cargo {} ({status})\n{}",
            args.join(" "),
            tail(&log)?
        ));
    }
    Ok(())
}

fn inspect(bytes: &[u8]) -> Result<(), String> {
    native::check_module(bytes)?;
    let pe = PeFile32::parse(bytes).map_err(err)?;
    let mut expected = vec![b"doctor_mod_abi".as_slice(), b"doctor_mod_init".as_slice()];
    for export in pe.exports().map_err(err)? {
        let export = export.map_err(err)?;
        if let NameOrOrdinal::Name(name) = export.name()
            && matches!(export.target(), ExportTarget::Address { .. })
        {
            expected.retain(|&s| s != name);
        }
    }
    if let Some(name) = expected.first() {
        return Err(trf(
            "sdk.missing",
            &[("name", &String::from_utf8_lossy(name))],
        ));
    }
    Ok(())
}

fn verify_abi(abi: i64) -> Result<(), String> {
    if abi != i64::from(PLATFORM_ABI) {
        return Err(trf(
            "sdk.mismatch",
            &[("abi", &abi), ("expected", &PLATFORM_ABI)],
        ));
    }
    Ok(())
}

pub(super) fn build(sample: &Sample, target: &str) -> Result<PathBuf, String> {
    if !matches!(target, GNU | MSVC) {
        return Err(tr("sdk.target").into());
    }
    let raw = fs::read_to_string(sample.dir.join("Cargo.toml")).map_err(err)?;
    let manifest: toml::Value = toml::from_str(&raw).map_err(err)?;
    verify_abi(
        manifest
            .get("package")
            .and_then(|v| v.get("metadata"))
            .and_then(|v| v.get("doctor"))
            .and_then(|v| v.get("platform_abi"))
            .and_then(|v| v.as_integer())
            .ok_or(tr("sdk.changed"))?,
    )?;
    // Cargo never runs in a user-selected path. Avoid picking up extra
    // build scripts, symlinks, .cargo/config or unreviewed local changes.
    let temp = tempfile::tempdir().map_err(err)?;
    let work = create(temp.path(), &sample.name)?;
    for (file, expected) in template(&sample.name) {
        let path = sample.dir.join(file);
        let meta = fs::symlink_metadata(&path).map_err(err)?;
        if !meta.is_file()
            || meta.len() != expected.len() as u64
            || fs::read(&path).map_err(err)? != expected.as_bytes()
        {
            return Err(tr("sdk.changed").into());
        }
    }
    cargo(&work.dir, &["test", "--lib", "--workspace"])?;
    cargo(
        &work.dir,
        &["build", "--locked", "--release", "--target", target],
    )?;
    let data = fs::read(
        work.dir
            .join("target")
            .join(target)
            .join("release/sdk_example.dll"),
    )
    .map_err(err)?;
    inspect(&data)?;
    let file = format!("{}.asi", sample.name);
    let native =
        native::ModNative::of_modules(&[(file.clone(), data.clone())], Some(PLATFORM_ABI), true)
            .map_err(err)?;
    native.validate().map_err(err)?;
    let out = tempfile::Builder::new()
        .prefix("build-")
        .tempdir_in(&sample.dir)
        .map_err(err)?;
    write_new(&out.path().join(&file), &data)?;
    Ok(out.keep().join(file))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sample_refuses_overwrites_foreign_sources_and_mismatched_versions() {
        let tmp = tempfile::tempdir().unwrap();
        for name in ["../bad", "aux", "doctor_platform", ""] {
            assert!(create(tmp.path(), name).is_err());
        }
        let sample = create(tmp.path(), "hello").unwrap();
        assert!(create(tmp.path(), "hello").is_err());
        let src = sample.dir.join("src/lib.rs");
        fs::write(&src, "edited").unwrap();
        assert!(build(&sample, GNU).is_err());
        assert_eq!(fs::read_to_string(src).unwrap(), "edited");
        assert!(verify_abi(PLATFORM_ABI as i64 + 1).is_err());
        assert!(inspect(b"doctor_mod_abi doctor_mod_init").is_err());
    }
    #[test]
    #[ignore = "requires the i686 Rust standard library and MinGW"]
    fn builds_a_real_example_and_checks_the_export_table() {
        let tmp = tempfile::tempdir().unwrap();
        let sample = create(tmp.path(), "hello_sdk").unwrap();
        let file = build(&sample, GNU).unwrap();
        let mut bytes = fs::read(&file).unwrap();
        inspect(&bytes).unwrap();
        let needle = b"doctor_mod_init";
        for i in 0..bytes.len() - needle.len() {
            if bytes[i..].starts_with(needle) {
                bytes[i] = b'_';
            }
        }
        bytes.extend(needle);
        assert!(inspect(&bytes).is_err());
    }
}
