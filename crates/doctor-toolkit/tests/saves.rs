//! Synthetic examples and game saves of The Godfather II (PC 1.0.789.0).
//!
//! The synthetic tests always run. To include real saves, point
//! `EARS_GF2_SAVES` at a directory containing copies of test saves.
//! The corpus test searches its subdirectories and uses file size to
//! identify candidate files. No save files are in the repository.
//!
//! ```sh
//! EARS_GF2_SAVES=/path/to/copies cargo test -p doctor-toolkit --test saves
//! ```

use std::path::{Path, PathBuf};

use doctor_toolkit::save::{self, CHUNKS, Content, SaveFile, view};

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect(&path, out);
        } else if std::fs::metadata(&path).unwrap().len() == save::FILE_SIZE as u64 {
            out.push(path);
        }
    }
}

#[test]
fn every_save_parses_and_every_known_chunk_decodes() {
    let Some(dir) = std::env::var_os("EARS_GF2_SAVES") else {
        return;
    };
    let mut files = Vec::new();
    collect(Path::new(&dir), &mut files);
    assert!(
        !files.is_empty(),
        "EARS_GF2_SAVES has no file of {} bytes",
        save::FILE_SIZE
    );
    for path in &files {
        let data = std::fs::read(path).unwrap();
        let name = path.display();
        let file = SaveFile::parse(&data).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(file.checksums.ok(), "{name}: checksums");
        assert_eq!(
            (file.version, file.capacity, file.mask),
            (6, 0x40000, 0xB),
            "{name}"
        );
        // The play time of block 1 is the one of the header.
        let s = file.play_seconds;
        assert_eq!(
            file.play_time,
            format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60),
            "{name}"
        );
        // An autosave has `Auto:` before the name.
        assert!(
            file.description.ends_with(&format!(
                "{} - {} - {}",
                file.profile, file.city, file.play_time
            )),
            "{name}: {}",
            file.description
        );
        // The chunks fill the used size exactly, and the rest is zero.
        let last = file.chunks.last().unwrap();
        let end = last.offset + 12 + last.data.len().next_multiple_of(4);
        assert_eq!(
            end,
            data.len() - 0x40000 + file.used as usize,
            "{name}: used size"
        );
        assert!(
            data[end..].iter().all(|&b| b == 0),
            "{name}: bytes after the chunks"
        );
        // Every save has the same 25 chunks, each known.
        assert_eq!(file.chunks.len(), CHUNKS.len(), "{name}");
        for chunk in &file.chunks {
            assert!(
                save::chunk_info(chunk.id).is_some(),
                "{name}: chunk {:08x}",
                chunk.id
            );
            let content = chunk
                .content()
                .unwrap_or_else(|e| panic!("{name}: chunk {}: {e}", chunk.name()));
            match content {
                Content::Families(f) => {
                    assert_eq!(f.version, 9, "{name}");
                    assert_eq!(f.families.len(), 6, "{name}");
                    assert_eq!(f.families[0].name.0, save::CORLEONE, "{name}");
                    assert_eq!(f.families[0].money, save::MONEY_ELSEWHERE, "{name}");
                    assert!(f.families[0].books.is_some(), "{name}");
                    for family in &f.families {
                        assert!(
                            view::hashed_name(family.name.0).is_some(),
                            "{name}: {}",
                            family.name
                        );
                    }
                }
                Content::Buildings(b) => {
                    assert_eq!(b.version, 7, "{name}");
                    for building in &b.buildings {
                        assert!(
                            building.owner.0 == 0 || view::hashed_name(building.owner.0).is_some(),
                            "{name}: owner {} of building {}",
                            building.owner,
                            building.id
                        );
                    }
                }
                Content::Cities(c) => {
                    // Three cities; a game started with `-stream` saves
                    // only the loaded one.
                    assert!(!c.is_empty(), "{name}");
                    for city in &c {
                        let known = view::hashed_name(city.name.0);
                        assert!(
                            matches!(known, Some("cuba" | "florida" | "newyork")),
                            "{name}: city {}",
                            city.name
                        );
                    }
                }
                Content::PlayerFamily(f) => assert_eq!(f.version, 4, "{name}"),
                Content::Safehouses(s) => assert_eq!(s.len(), 25, "{name}"),
                Content::Jobs(j) => {
                    assert_eq!(j.version, 2, "{name}");
                    assert_eq!(j.details.len(), j.jobs.len(), "{name}");
                    for (guid, details) in j.jobs.iter().zip(&j.details) {
                        assert_eq!(*guid, details.guid, "{name}");
                        assert!(
                            details.roles.iter().all(|role| role.flags & 4 == 0),
                            "{name}"
                        );
                    }
                }
                Content::Mobface(m) => assert_eq!(m.looks.len(), 8, "{name}"),
                Content::Raw => panic!("{name}: undecoded chunk {}", chunk.name()),
                _ => {}
            }
        }
        // A save built from the chunks has the same chunks at the same
        // places. The bytes differ in the strings of the header (the
        // localised title, `Auto:` of an autosave) and in the padding after
        // a chunk of odd size, which the game does not clear.
        let chunks: Vec<_> = file.chunks.iter().map(|c| (c.id, c.data.clone())).collect();
        let built = save::build(
            &file.profile,
            &file.city,
            file.play_seconds,
            file.mask,
            &chunks,
        )
        .unwrap();
        let again = SaveFile::parse(&built).unwrap();
        assert!(again.checksums.ok(), "{name}: rebuilt checksums");
        assert!(again.chunks == file.chunks, "{name}: rebuilt chunks");
        assert_eq!(again.used, file.used, "{name}: rebuilt used size");
        assert!(!view::full_text(&file, None).is_empty());
    }
    println!("{} save(s)", files.len());
}

#[test]
fn accepted_jobs_keep_both_guids_roles_rewards_and_following_people() {
    // Two accepted jobs, then one PersonOfInfluence. Give each job
    // different lookup and inner GUIDs on purpose: the reader must retain both.
    let mut data = vec![0; 16 + 2 * 0xC0 + 20];
    data[..8].copy_from_slice(&[2, 0, 0xA1, 0xB2, 2, 0, 1, 0]);
    for (i, seed) in [0x10, 0x40].into_iter().enumerate() {
        let start = 16 + i * 0xC0;
        let record = &mut data[start..start + 0xC0];
        record[..16].fill(seed);
        record[16..32].fill(seed + 1);
        record[32..36].copy_from_slice(&0x10003u32.to_le_bytes());
        for (role, offset) in [0x24, 0x4C, 0x74].into_iter().enumerate() {
            let item = &mut record[offset..offset + 40];
            item[0] = 2;
            item[4..20].fill(seed + role as u8);
            item[20] = seed + 2;
            let position = [1.5f32, -2.0, f32::from(seed) + role as f32];
            for (xyz, value) in item[24..36].chunks_exact_mut(4).zip(position) {
                xyz.copy_from_slice(&value.to_le_bytes());
            }
            item[36] = seed + 3;
        }
        record[0x9C..0xA0].copy_from_slice(&0x8DA8_826Fu32.to_le_bytes());
        record[0xA0..0xB0].fill(seed + 4);
        record[0xB0..].fill(seed + 5);
    }
    data[400..416].fill(0xAB);
    data[416] = 7;
    for end in [0, 15, 16, 207, 208, 399, 400, 419] {
        assert!(save::state::jobs(&data[..end]).is_err());
    }
    let bytes = save::build("bench", "New York", 7, 11, &[(0xC8ED_3B85, data)]).unwrap();
    let file = SaveFile::parse(&bytes).unwrap();
    let chunk = file.chunk_named("jobs").unwrap();
    let Content::Jobs(jobs) = chunk.content().unwrap() else {
        panic!("jobs chunk");
    };
    assert_eq!(jobs.jobs.len(), 2);
    assert_eq!(jobs.details.len(), 2);
    assert_eq!(jobs.jobs[0].0, [0x10; 16]);
    assert_eq!(jobs.details[0].guid.0, [0x11; 16]);
    let second = &jobs.details[1];
    assert_eq!(second.flags, 0x10003);
    assert_eq!(view::hashed_name(second.city.0), Some("newyork"));
    assert_eq!(second.roles[0].npc.0, [0x40; 16]);
    assert_eq!(second.roles[1].position, [1.5, -2.0, 65.0]);
    assert_eq!(second.roles[2].building, 0x43);
    assert_eq!(second.roles[2].venue, 0x42);
    assert_eq!(second.roles[2].flags, 2);
    assert_eq!(second.selected_reward.0, [0x44; 16]);
    assert_eq!(second.reward_override.0, [0x45; 16]);
    assert_eq!(jobs.people[0].guid.0, [0xAB; 16]);
    assert_eq!(jobs.people[0].flags, 7);
    let json = view::to_json(&file, &[chunk]);
    let old = &json["content"]["jobs"]["jobs"];
    assert_eq!(old["version"], 2);
    assert_eq!(old["jobs"][1], "40".repeat(16));
    assert_eq!(old["people"][0]["flags"], 7);
    assert_eq!(old["details"][1]["roles"][2]["position"][2], 66.0);
    let rebuilt = save::build(
        "bench",
        "New York",
        7,
        11,
        &[(chunk.id, chunk.data.clone())],
    )
    .unwrap();
    assert_eq!(bytes, rebuilt);
}

#[test]
fn dialogue_word_records_and_appearance_keep_the_hex_view() {
    let mut appearance = vec![0u8; 12 + 8 * 4];
    appearance[0] = 17;
    appearance[4] = 1;
    appearance[8] = 0x80;
    appearance[40] = 9;
    let mut records = vec![0u8; 40];
    records[20..36].fill(0xAA);
    records[36..].copy_from_slice(&12345u32.to_le_bytes());
    assert!(save::state::challenges(&[]).unwrap().is_empty());
    assert!(save::state::challenges(&records[..39]).is_err());
    assert!(save::state::appearance(&appearance[..43]).is_err());
    assert!(save::state::first_success(&[0; 3]).is_err());
    assert!(save::state::first_success(&[0; 5]).is_err());
    let chunks = [
        (0x87E0_3A5D, appearance),
        (0xC14C_90E8, records),
        (0x2592_0C72, 0xA55A_1234u32.to_le_bytes().to_vec()),
    ];
    let bytes = save::build("bench", "New York", 0, 11, &chunks).unwrap();
    let file = SaveFile::parse(&bytes).unwrap();
    let json = view::to_json(&file, &file.chunks.iter().collect::<Vec<_>>());
    let content = &json["content"];
    assert_eq!(content["first-success"]["hex"], "34125aa5");
    assert_eq!(content["first-success"]["first-success"], 0xA55A_1234u32);
    assert_eq!(content["root"]["root"][1]["best"], 12345);
    assert_eq!(content["root"]["hex"].as_str().unwrap().len(), 80);
    let face = &content["mobface"]["mobface"];
    assert_eq!(face["layout"], 17);
    assert_eq!(face["edited_faces"], 1);
    assert_eq!(face["edited_clothes"], 128);
    assert_eq!(face["looks"][7][0], 9);
    assert_eq!(content["mobface"]["hex"].as_str().unwrap().len(), 88);
    assert!(view::full_text(&file, None).contains("12345"));
}
