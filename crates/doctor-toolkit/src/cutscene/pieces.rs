//! What a shot is made of, as data: the metamodel that names an actor's
//! parts database, the bank with one clip, the `trinity_seq_master` with the
//! commands. Every piece is laid out as in the shots of the game
//! (`docs/formats/cutscenes.md` §10).

use super::spec::{Action, ActorSpec, CameraKeySpec, DEFAULT_FOCAL, ShotSpec, bad};
use crate::Result;
use crate::create::guid_bytes;
use crate::hash::sdbm;
use crate::resource::anim::{AnimBank, bone_set};
use crate::resource::anim_encode::EncodedClip;
use crate::resource::anim_image::{BankImage, Block, SHARED_PROPORTIONS};
use crate::resource::rcb::Rig;
use crate::resource::trinity::{
    Command, CurveKey, Curves, FixedText, Guid, PositionKey, RotationKey, SeqBlock, SeqMaster,
};

/// Name hash of the banks of every shot of the game.
const SHOT_BANK: u32 = 0x5DFF_C851;
/// Width by height the cameras of the game's shots are made with.
const ASPECT: f32 = 1.778;
/// Words of `0x205`: 0 starts the clip at once and the others are not read
/// (0x00840880). In the game the second is the frame of the cut-scene the shot
/// begins at, the third ticks of blending (8 is what the engine takes anyway).
const ANIM_WORDS: [u32; 5] = [0, 0, 8, 1, 0];

/// A metamodel with one `PartedModelPart`: what an actor that wears parts of
/// the database `assembly` shows. `guids` are those of its state and part.
pub(super) fn actor_model(id: u32, assembly: &str, guids: [[u32; 4]; 2]) -> Vec<u8> {
    // The records have fixed places; the strings follow them.
    const PROPERTIES: u32 = 0x98;
    const PROPERTY_LIST: u32 = 0xE0;
    const PART: u32 = 0xEC;
    const PART_LIST: u32 = 0x110;
    const STRINGS: u32 = 0x114;
    let mut pool: Vec<u8> = vec![0];
    let mut text = |s: &str| {
        let at = STRINGS + pool.len() as u32;
        pool.extend_from_slice(s.as_bytes());
        pool.push(0);
        at
    };
    let state = text("State");
    let lod = text("lod1");
    let part = text("PartedModelPart");
    let assembly_name = text("Assembly");
    let assembly = text(assembly);
    let lod_index = text("LodIndex");
    let skeleton = text("Skeleton");
    let this_lod = text("this_lod1");
    pool.resize(pool.len().next_multiple_of(4), 0);
    let mut words: Vec<u32> = vec![
        u32::from_le_bytes(*b"ldMM"),
        14,
        STRINGS + pool.len() as u32,
        0,
    ];
    words.extend([id; 4]);
    words.extend([0xF3F2_1004, id, id, 0, u32::MAX]);
    // Where the tables are: states, properties and parts; then how many
    // entries each of the seven has, two in a word.
    words.extend([0, 0x68, 0, PROPERTIES, 0, PART, 0, 0, 0]);
    words.extend([1 << 16, 3 << 16, 1 << 16, 0]);
    // The state: it shows the part always.
    words.extend([sdbm(b"state"), state, lod]);
    words.extend(guids[0]);
    words.extend([0, 1 << 16, PART_LIST, 0, 1]);
    for (n, (value, name, kind)) in [
        (assembly, assembly_name, 8),
        (0, lod_index, 2),
        (this_lod, skeleton, 8),
    ]
    .into_iter()
    .enumerate()
    {
        let hash = [0xC143_93C6, 0x5CEE_3451, 0xC0DD_788D][n];
        words.extend([value, name, part, n as u32, hash, kind]);
    }
    words.extend([0, 1, 2].map(|n| PROPERTIES + 0x18 * n));
    debug_assert_eq!(words.len() as u32 * 4, PART);
    debug_assert_eq!(PROPERTY_LIST, PART - 12);
    words.extend([0xB104_15AA, part, part]);
    words.extend(guids[1]);
    words.extend([PROPERTY_LIST, 3 | 2 << 16, PART]);
    let mut out: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    out.extend_from_slice(&pool);
    out
}

/// A bank with one clip: clip `clip` of bank `source` under the name `name`,
/// as every actor of the game's shots has one. Clip events (steps, sounds)
/// are left out; whose proportions the clip has goes along.
pub(super) fn clip_bank(
    source: &[u8],
    clip: usize,
    name: &str,
    looping: Option<bool>,
) -> Result<Vec<u8>> {
    let image = BankImage::parse(source)?;
    let from = image
        .clips
        .get(clip)
        .ok_or_else(|| bad(format!("the bank has no clip {clip}")))?;
    let correction = image.correction(clip).unwrap_or(SHARED_PROPORTIONS);
    let mut bank = BankImage {
        hash: SHOT_BANK,
        skeleton: image.skeleton,
        words: [0, 0, 0, 1],
        node_count: 0,
        entries: Vec::new(),
        event_objects: Vec::new(),
        graph: Block::default(),
        clips: Vec::new(),
        tail: Block::default(),
    };
    let record = from.record_like(sdbm(name.to_ascii_lowercase().as_bytes()));
    let clip = bank.add_clip(
        record,
        &EncodedClip {
            streams: from.streams.clone(),
            format: from.format(),
            frames: from.frames(),
            ..EncodedClip::default()
        },
    )?;
    if let Some(looping) = looping {
        bank.clips[clip].set_looping(looping);
    }
    bank.add_entry(name, clip, 0, correction)?;
    bank.encode()
}

/// Checks that the only clip of `bank` decodes with the bones of `rigs`.
pub(super) fn check_bank(bank: &[u8], rigs: &[Rig]) -> Result<()> {
    let parsed = AnimBank::parse(bank)?;
    for clip in &parsed.clips {
        let bones = bone_set(rigs, clip.bone_set)
            .ok_or_else(|| bad(format!("bone set {:08x} is in no rig", clip.bone_set)))?;
        clip.decode(bank, bones)?;
    }
    Ok(())
}

/// Rotation of `yaw` degrees about the vertical.
pub fn yaw_quaternion(yaw: f32) -> [f32; 4] {
    let (s, c) = (yaw.to_radians() * 0.5).sin_cos();
    [0.0, s, 0.0, c]
}

/// The path and the lens of the camera from its keys, the curves smooth
/// through the inner keys.
pub fn camera_curves(keys: &[CameraKeySpec]) -> (Curves, Vec<CurveKey>) {
    let mut curves = Curves::default();
    let mut lens = Vec::new();
    let mut before = None;
    let mut focal = None;
    for key in keys {
        let values = key.values(before);
        for (curve, v) in curves.iter_mut().zip(values) {
            curve.push(CurveKey::flat(key.time, v));
        }
        let f = key.focal_length.or(focal).unwrap_or(DEFAULT_FOCAL);
        if focal != Some(f) || lens.is_empty() {
            // The lens stays as it was up to the key before.
            if let (Some(old), Some(last)) = (focal, lens.last())
                && let Some(prev) = keys.iter().rev().find(|k| k.time < key.time)
                && {
                    let last: &CurveKey = last;
                    prev.time > last.time
                }
            {
                lens.push(CurveKey::flat(prev.time, old));
            }
            lens.push(CurveKey::flat(key.time, f));
        }
        focal = Some(f);
        before = Some(values);
    }
    for curve in &mut curves {
        smooth(curve);
    }
    (curves, lens)
}

/// Tangents along the line through the neighbours of every inner key; the
/// ends stay flat, so that the camera starts and stops softly.
fn smooth(curve: &mut [CurveKey]) {
    for i in 1..curve.len().saturating_sub(1) {
        let (a, b) = (curve[i - 1], curve[i + 1]);
        let here = curve[i].value;
        // A key that is a turning point keeps its flat tangent.
        if (here - a.value) * (b.value - here) <= 0.0 {
            continue;
        }
        let frames = (b.time - a.time) * crate::resource::trinity::CURVE_FRAME_RATE;
        let angle = ((b.value - a.value) / frames.max(1e-3)).atan();
        curve[i].in_tangent = angle;
        curve[i].out_tangent = angle;
    }
}

/// An actor of a shot as its commands see him.
pub(super) struct Cast<'a> {
    pub guid: Guid,
    pub spec: &'a ActorSpec,
    pub clip: String,
}

/// The commands that create `actor`, place him and start his clip: the first
/// goes to the head of the shot, the others to time 0.
pub(super) fn actor_commands(shot: &str, actor: &Cast<'_>) -> [Command; 3] {
    let spec = actor.spec;
    let mut positions = vec![PositionKey {
        time: 0.0,
        position: spec.position,
    }];
    let mut rotations = vec![RotationKey {
        time: 0.0,
        rotation: yaw_quaternion(spec.yaw),
    }];
    for key in &spec.path {
        positions.push(PositionKey {
            time: key.time,
            position: key.position,
        });
        rotations.push(RotationKey {
            time: key.time,
            rotation: yaw_quaternion(key.yaw),
        });
    }
    let name = format!("{}_{}", scene_of(shot), spec.name);
    [
        Command::ActorCreate {
            actor: actor.guid,
            name: FixedText::new(name.chars().take(31).collect::<String>()),
            flags: [0; 3],
            position: spec.position,
            reserved: 0,
        },
        Command::ActorAnim {
            actor: actor.guid,
            clip: FixedText::new(actor.clip.clone()),
            speed: spec.clip.speed,
            params: ANIM_WORDS,
        },
        Command::ActorTransform {
            actor: actor.guid,
            positions,
            rotations,
        },
    ]
}

/// The part of a shot name before its last `_`.
fn scene_of(shot: &str) -> &str {
    shot.rsplit_once('_').map_or(shot, |(scene, _)| scene)
}

impl Action {
    /// The commands of a shot that do it.
    pub fn commands(&self) -> Vec<Command> {
        match self {
            // As the shots of the game do: the colour at once, then back.
            Self::FadeIn { seconds, color } => fade_in(*seconds, *color),
            _ => vec![self.command()],
        }
    }

    fn command(&self) -> Command {
        let script = |kind: u8, text: String| Command::Script {
            kind,
            capacity: 0,
            text: FixedText::new(text),
            trailer: 0,
        };
        match self {
            Self::Message(m) => script(1, m.trim().to_owned()),
            Self::Hour(t) => script(0, format!("changeTime {}", t.trim())),
            Self::TimeScale(s) => script(3, format!("setTimeScale {s:?}")),
            Self::ShadowRanges([a, b, c, d]) => {
                script(2, format!("setShadowRanges {a:?} {b:?} {c:?} {d:?}"))
            }
            Self::RestoreShadows => script(2, "restoreShadowRanges".into()),
            Self::FadeOut { seconds, color } => Command::Fade {
                mode: 1,
                seconds: *seconds,
                color: *color,
            },
            Self::FadeIn { seconds, color } => Command::Fade {
                mode: 0,
                seconds: *seconds,
                color: *color,
            },
        }
    }
}

/// The picture at once in `color` and back within `seconds`.
fn fade_in(seconds: f32, color: [f32; 4]) -> Vec<Command> {
    let fade = |mode, seconds| Command::Fade {
        mode,
        seconds,
        color,
    };
    vec![fade(1, 0.0), fade(0, seconds)]
}

/// Seconds from the start of a shot within which a fade opens it; the
/// game's first shots have it at 0 and 1/30 s.
const OPENING_WITHIN: f32 = 0.1;

/// Whether the shot brings the picture back when it starts. The game turns
/// the picture black when the stream of the first shot is not loaded yet
/// (the second time a cut-scene plays) and leaves it so: the first shots of
/// the game all open with such a fade.
pub(super) fn opens(block: &SeqBlock) -> bool {
    let times = block.times();
    (block.commands.iter().zip(times))
        .any(|(c, t)| t <= OPENING_WITHIN && matches!(c, Command::Fade { mode: 0, .. }))
}

/// Takes the opening fade out of a shot; empty when it has none.
pub(super) fn take_opening(block: &mut SeqBlock) -> Vec<Command> {
    if !opens(block) {
        return Vec::new();
    }
    let mut out = Vec::new();
    loop {
        let times = block.times();
        let at = (block.commands.iter().zip(times))
            .position(|(c, t)| t <= OPENING_WITHIN && matches!(c, Command::Fade { .. }));
        match at.and_then(|i| block.remove_command(i)) {
            Some(fade) => out.push(fade),
            None => return out,
        }
    }
}

/// The opening of a first shot that is given none.
pub(super) fn default_opening() -> Vec<Command> {
    fade_in(0.5, [0.0, 0.0, 0.0, 1.0])
}

/// The source path the shots of the game name themselves by; the resource id
/// and the name of the shot's stream come from it.
pub fn shot_path(scene: &str, shot: &str) -> String {
    format!(r"x:\assets\igcs\{scene}\source\{shot}.xml")
}

/// The `trinity_seq_master` of a shot.
pub(super) fn sequence(scene: &str, name: &str, spec: &ShotSpec, cast: &[Cast<'_>]) -> SeqMaster {
    let mut create = Vec::new();
    // `(time, command)`, those of one time in this order.
    let mut timed: Vec<(f32, Command)> = Vec::new();
    for actor in cast {
        let [made, anim, place] = actor_commands(name, actor);
        create.push(made);
        timed.push((0.0, anim));
        timed.push((0.0, place));
    }
    create.push(Command::CameraCreate {
        camera: 0,
        flags: 0,
        aspect: ASPECT,
    });
    let (curves, lens) = camera_curves(&spec.camera);
    timed.push((0.0, Command::CameraCurves { camera: 0, curves }));
    timed.push((
        0.0,
        Command::CameraFov {
            camera: 0,
            keys: lens,
        },
    ));
    for command in &spec.commands {
        let time = command.time.min(spec.seconds);
        timed.extend(command.what.commands().into_iter().map(|c| (time, c)));
    }
    timed.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut commands = create;
    let mut now = 0.0f32;
    // Every command has its own wait before it, as in the game's shots.
    for (time, command) in timed {
        commands.push(Command::Wait {
            seconds: (time - now).max(0.0),
        });
        now = now.max(time);
        commands.push(command);
    }
    commands.push(Command::Wait {
        seconds: (spec.seconds - now).max(0.0),
    });
    let block = format!("trSeq_{name}");
    let path = shot_path(scene, name);
    SeqMaster {
        blocks: vec![SeqBlock {
            version: 4,
            hash: SeqMaster::block_hash(&path, &block),
            transform: [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            name: FixedText::new(block),
            duration: spec.seconds,
            commands,
        }],
        path: FixedText::new(path),
    }
}

/// The GUID of a resource as an attribute stores it.
pub(super) fn resource_guid(id: u32) -> crate::resource::simgroup::Guid {
    crate::resource::simgroup::Guid(guid_bytes(&[id; 4]))
}
