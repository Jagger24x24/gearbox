use crate::reader::{NodeRef, Reader};
use crate::record::{self, RecordData};
use crate::replay::{self, CLASS_GHOST};
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::Arc;

/// Where a camera of a clip is, and how it looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct CameraView {
    pub position: [f32; 3],
    /// Pitch, yaw and roll in radians.
    pub angles: [f32; 3],
    /// In degrees, from the bottom to the top.
    pub fov: f32,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct CameraKey {
    /// Seconds since the clip began.
    pub time: f32,
    pub view: CameraView,
    /// Neither fixed to a car nor looking at one.
    pub is_free: bool,
    pub anchor: Option<Anchor>,
}

/// The recorded car that a camera is fixed to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Anchor {
    /// Counted from 1.
    pub car: usize,
    /// Whether the camera turns with it.
    pub turns: bool,
}

/// How fast a camera passes a key between two others.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Curve {
    /// As if all keys were equally far apart in time.
    Even,
    /// By the time between them.
    Timed,
}

/// One flight of the camera.
#[derive(Clone, Debug, Serialize)]
pub struct CameraFlight {
    pub curve: Curve,
    pub keys: Vec<CameraKey>,
}

/// How something flat moves over the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Move {
    /// Seconds since the clip began.
    pub time: f32,
    /// From the middle of the screen, whose edges are at 1.
    pub place: [f32; 2],
    /// In radians.
    pub turn: f32,
    pub scale: [f32; 2],
    pub opacity: f32,
    /// Smaller ones are in front.
    pub depth: f32,
}

/// The part of a clip in which something happens. All times are in seconds since the clip began.
#[derive(Clone, Debug)]
pub enum Block {
    Camera(CameraFlight),
    /// The camera that the player chose, behind a recorded car counted from 1, or behind the own one.
    OwnCamera {
        from: f32,
        to: f32,
        car: Option<usize>,
    },
    Image {
        file: String,
        moves: Vec<Move>,
    },
    Text {
        text: String,
        color: [f32; 3],
        moves: Vec<Move>,
    },
    /// The icon of a control, as a key or as a part of a controller.
    Control {
        action: String,
        is_controller: bool,
        moves: Vec<Move>,
    },
    /// A color over everything, with its strength at each time.
    Fade {
        color: [f32; 3],
        keys: Vec<[f32; 2]>,
    },
    /// Flat ones have their corners on the screen, others in the world.
    Triangles {
        is_flat: bool,
        times: Vec<f32>,
        corners: Vec<Vec<[f32; 3]>>,
        colors: Vec<[f32; 4]>,
        faces: Vec<[usize; 3]>,
    },
    /// A recorded drive. Its record starts at a time of the game, which [`Block::Time`] may bend.
    Drive {
        record: Arc<RecordData>,
        from: f32,
        to: f32,
        starts: f32,
    },
    /// Slow motion and pauses: the time of the game at each time of the clip.
    Time {
        keys: Vec<[f32; 2]>,
    },
}

#[derive(Clone, Debug, Default)]
pub struct Track {
    pub blocks: Vec<Block>,
    /// Go on with the last picture after the end of the last block.
    pub keeps_playing: bool,
    pub repeats: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Clip {
    pub name: String,
    pub tracks: Vec<Track>,
    pub stops_outside: bool,
    pub stops_at_respawn: bool,
}

/// What must be true besides the place of the car.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Condition {
    #[default]
    None,
    RaceTimeBelow,
    RaceTimeAbove,
    AlreadyTriggered,
    SpeedBelow,
    SpeedAbove,
    NotTriggeredYet,
    MostPlays,
    RandomOnce,
    Random,
}

impl Condition {
    fn from_number(number: i32) -> Result<Self> {
        let all = [
            Self::None,
            Self::RaceTimeBelow,
            Self::RaceTimeAbove,
            Self::AlreadyTriggered,
            Self::SpeedBelow,
            Self::SpeedAbove,
            Self::NotTriggeredYet,
            Self::MostPlays,
            Self::RandomOnce,
            Self::Random,
        ];
        let place = usize::try_from(number).ok().and_then(|number| all.get(number));
        place.copied().with_context(|| format!("media condition {number}"))
    }
}

/// Where a clip starts.
#[derive(Clone, Debug, Default)]
pub struct Trigger {
    pub condition: Condition,
    pub value: f32,
    /// In cells that are smaller than a block.
    pub cells: Vec<[i32; 3]>,
}

/// Everything in a clip or in a group of them, so far.
#[derive(Default)]
pub(crate) struct Found {
    moves: Vec<Move>,
    record: Option<Arc<RecordData>>,
    /// All records by their number in the file, for clips that share one.
    records: HashMap<u32, Arc<RecordData>>,
    blocks: Vec<Block>,
    tracks: Vec<Track>,
    clips: Vec<Clip>,
    triggered: Vec<(Clip, Trigger)>,
}

pub(crate) fn node(r: &mut Reader) -> Result<()> {
    read(r, &mut Found::default())
}

/// The clips of a group, each with where it starts.
pub(crate) fn group(r: &mut Reader) -> Result<Vec<(Clip, Trigger)>> {
    let mut found = Found::default();
    read(r, &mut found)?;
    Ok(found.triggered)
}

/// The flights of the camera in a clip.
pub(crate) fn flights(r: &mut Reader) -> Result<Vec<CameraFlight>> {
    let mut found = Found::default();
    read(r, &mut found)?;
    let blocks = found.clips.into_iter().flat_map(|clip| clip.tracks).flat_map(|track| track.blocks);
    Ok(blocks
        .filter_map(|block| match block {
            Block::Camera(flight) => Some(flight),
            _ => None,
        })
        .collect())
}

fn read(r: &mut Reader, found: &mut Found) -> Result<()> {
    let index = r.peek_u32().unwrap_or_default();
    let class = match r.node_ref()? {
        NodeRef::Null => return Ok(()),
        NodeRef::Shared(_) => {
            found.record = found.records.get(&index).cloned();
            return Ok(());
        }
        NodeRef::New(class) => class,
    };
    if class == replay::CLASS_ENT_RECORD_DATA {
        let record = Arc::new(record::parse_node_chunks(r)?);
        found.records.insert(index, record.clone());
        found.record = Some(record);
        return Ok(());
    }
    if class == CLASS_GHOST {
        replay::ghost(r)?;
        return Ok(());
    }
    r.chunks("MediaTracker", |r, id, _| {
        match (class, id) {
            (0x0307_9000, 0x0307_9002) => {
                list(r, found)?;
                let name = r.string()?;
                found.end_clip(name);
                r.bool32()?;
            }
            (0x0307_9000, 0x0307_9003 | 0x0307_9005) => {
                list(r, found)?;
                let name = r.string()?;
                found.end_clip(name);
            }
            (0x0307_9000, 0x0307_9007 | 0x0307_900A..=0x0307_900C) => {
                r.u32()?;
            }
            (0x0307_9000, 0x0307_9008) => {
                r.f32()?;
            }
            (0x0307_9000, 0x0307_9009) => {
                r.string()?;
            }
            (0x0307_9000, 0x0307_900D) => {
                let version = r.u32()?;
                ensure!(version <= 1, "media clip version {version}");
                list(r, found)?;
                let name = r.string()?;
                let clip = found.end_clip(name);
                clip.stops_outside = r.bool32()?;
                r.bool32()?;
                clip.stops_at_respawn = r.bool32()?;
                r.string()?;
                r.f32()?;
                r.i32()?;
            }
            (0x0307_8000, 0x0307_8001) => {
                r.string()?;
                list(r, found)?;
                r.i32()?;
                let blocks = std::mem::take(&mut found.blocks);
                found.tracks.push(Track { blocks, ..Default::default() });
            }
            (0x0307_8000, 0x0307_8002 | 0x0307_8003) => {
                r.bool32()?;
            }
            (0x0307_8000, 0x0307_8004) => {
                r.bool32()?;
                r.bool32()?;
            }
            (0x0307_8000, 0x0307_8005) => {
                let version = r.u32()?;
                ensure!(version <= 1, "media track version {version}");
                let keeps_playing = r.bool32()?;
                r.bool32()?;
                let repeats = r.bool32()?;
                if let Some(track) = found.tracks.last_mut() {
                    (track.keeps_playing, track.repeats) = (keeps_playing, repeats);
                }
                if version >= 1 {
                    r.f32()?;
                    r.f32()?;
                }
            }
            (0x0307_A000, 0x0307_A001..=0x0307_A003) => {
                let version = id & 0xFFF;
                found.clips.clear();
                list(r, found)?;
                let clips = std::mem::take(&mut found.clips);
                let mut triggers = Vec::new();
                for _ in 0..r.len()? {
                    let mut trigger = Trigger::default();
                    if version >= 2 {
                        for _ in 0..4 {
                            r.i32()?;
                        }
                    }
                    if version >= 3 {
                        trigger.condition = Condition::from_number(r.i32()?)?;
                        trigger.value = r.f32()?;
                    }
                    if version != 2 {
                        for _ in 0..r.len()? {
                            trigger.cells.push([r.i32()?, r.i32()?, r.i32()?]);
                        }
                    }
                    triggers.push(trigger);
                }
                found.triggered = clips.into_iter().zip(triggers).collect();
            }
            (0x030A_2000, 0x030A_2006) => {
                let version = 6 + r.u32()?;
                ensure!((6..=10).contains(&version), "custom camera key version {version}");
                let mut keys = Vec::new();
                for _ in 0..r.len()? {
                    let time = r.f32()?;
                    r.i32()?;
                    let turns = r.bool32()?;
                    let anchor = r.i32()?;
                    r.bool32()?;
                    let target = r.i32()?;
                    let view = CameraView { position: r.vec3()?, angles: r.vec3()?, fov: r.f32()? };
                    r.vec3()?;
                    if version >= 7 {
                        r.f32()?;
                    }
                    for _ in 0..2 {
                        r.vec3()?;
                        r.vec3()?;
                        if version >= 10 {
                            r.i32()?;
                        }
                        r.f32()?;
                        r.vec3()?;
                        if version >= 7 {
                            r.f32()?;
                        }
                    }
                    let is_free = anchor < 0 && target < 0;
                    let anchor = car_number(anchor).map(|car| Anchor { car, turns });
                    keys.push(CameraKey { time, view, is_free, anchor });
                    if version == 8 {
                        r.i32()?;
                        r.i32()?;
                    }
                    if version >= 10 {
                        r.i32()?;
                    }
                }
                found.blocks.push(Block::Camera(CameraFlight { curve: Curve::Timed, keys }));
            }
            (0x030A_1000, 0x030A_1000..=0x030A_1003) => {
                let version = if id == 0x030A_1003 { r.u32()? } else { id & 0xFFF };
                ensure!(version <= 5, "path camera key version {version}");
                let mut keys = Vec::new();
                for _ in 0..r.len()? {
                    let time = r.f32()?;
                    let view = CameraView { position: r.vec3()?, angles: r.vec3()?, fov: r.f32()? };
                    if version >= 3 {
                        r.f32()?;
                    }
                    let turns = r.bool32()?;
                    let anchor = r.i32()?;
                    r.bool32()?;
                    let target = r.i32()?;
                    let is_free = anchor < 0 && target < 0;
                    let anchor = car_number(anchor).map(|car| Anchor { car, turns });
                    keys.push(CameraKey { time, view, is_free, anchor });
                    r.vec3()?;
                    r.f32()?;
                    floats(r, 4)?;
                    if version >= 4 {
                        r.i32()?;
                        r.i32()?;
                    }
                }
                found.blocks.push(Block::Camera(CameraFlight { curve: Curve::Even, keys }));
            }
            (0x0308_4000, 0x0308_4007) => {
                let version = r.u32()?;
                ensure!(version <= 4, "game camera version {version}");
                let (from, to) = (r.f32()?, r.f32()?);
                if version < 2 {
                    r.id()?;
                } else {
                    r.i32()?;
                }
                let car = car_number(r.i32()?);
                found.blocks.push(Block::OwnCamera { from, to, car });
                r.vec3()?;
                r.vec3()?;
                floats(r, 5)?;
                r.bool32()?;
                r.bool32()?;
                r.bool32()?;
                if version >= 1 {
                    r.f32()?;
                }
                if version >= 3 {
                    r.i32()?;
                }
            }
            (0x030A_0000, 0x030A_0000) => {
                for _ in 0..r.len()? {
                    r.f32()?;
                    r.u8()?;
                    floats(r, 9)?;
                }
            }
            (0x030A_0000, 0x030A_0001) => {
                let version = r.u32()?;
                ensure!(version <= 1, "orbital camera version {version}");
                for _ in 0..r.len()? {
                    r.f32()?;
                    r.u8()?;
                    floats(r, 3)?;
                    r.vec3()?;
                    floats(r, 3)?;
                    r.i32()?;
                    if version >= 1 {
                        for _ in 0..4 {
                            r.i32()?;
                        }
                    }
                }
            }
            (0x0319_9000, 0x0319_9000) => {
                let version = r.u32()?;
                ensure!(version <= 2, "fog key version {version}");
                for _ in 0..r.len()? {
                    floats(r, 4)?;
                    if version >= 1 {
                        r.f32()?;
                        r.vec3()?;
                    }
                    if version >= 2 {
                        floats(r, 2)?;
                    }
                }
            }
            (0x0308_5000, 0x0308_5000) => {
                let mut keys = Vec::new();
                for _ in 0..r.len()? {
                    keys.push([r.f32()?, r.f32()?]);
                    r.f32()?;
                }
                found.blocks.push(Block::Time { keys });
            }
            (0x0312_8000, 0x0312_8000..=0x0312_8002) => {
                for _ in 0..r.len()? {
                    floats(r, 4)?;
                }
            }
            (0x030A_8000, 0x030A_8001) => {
                let text = r.string()?;
                read(r, found)?;
                let moves = std::mem::take(&mut found.moves);
                found.blocks.push(Block::Text { text, color: [1.0; 3], moves });
            }
            (0x030A_8000, 0x030A_8002) => {
                let written = r.vec3()?;
                if let Some(Block::Text { color, .. }) = found.blocks.last_mut() {
                    *color = written;
                }
            }
            (0x030A_8000, 0x030A_8003) => {
                r.f32()?;
            }
            (0x030A_5000, 0x030A_5000) => {
                read(r, found)?;
                let file = r.pack_desc()?;
                let moves = std::mem::take(&mut found.moves);
                found.blocks.push(Block::Image { file, moves });
            }
            (0x030A_5000, 0x030A_5001) => {
                r.f32()?;
            }
            (0x0701_0000, 0x0701_0001 | 0x0701_0002 | 0x0701_0004 | 0x0701_0005) => {
                let version = id & 0xFFF;
                for _ in 0..r.len()? {
                    let mut key = Move {
                        time: r.f32()?,
                        place: [r.f32()?, r.f32()?],
                        turn: r.f32()?,
                        scale: [r.f32()?, r.f32()?],
                        opacity: r.f32()?,
                        depth: 0.0,
                    };
                    if version >= 2 {
                        key.depth = r.f32()?;
                    }
                    found.moves.push(key);
                    if version >= 3 {
                        floats(r, 4)?;
                    }
                }
                r.bool32()?;
                if version >= 4 {
                    r.i32()?;
                    r.bool32()?;
                }
                if version >= 5 {
                    r.bool32()?;
                }
            }
            (0x030A_4000, 0x030A_4000) => {
                for _ in 0..r.len()? {
                    floats(r, 3)?;
                }
            }
            (0x030A_9000, 0x030A_9000) => {
                floats(r, 2)?;
            }
            (0x030A_B000, 0x030A_B000) => {
                let mut keys = Vec::new();
                for _ in 0..r.len()? {
                    keys.push([r.f32()?, r.f32()?]);
                }
                found.blocks.push(Block::Fade { color: r.vec3()?, keys });
                r.f32()?;
            }
            (0x0308_0000, 0x0308_0000..=0x0308_0003) => {
                for _ in 0..r.len()? {
                    floats(r, 29)?;
                }
            }
            (0x0304_B000 | 0x0304_C000, 0x0302_9001) => {
                let mut times = Vec::new();
                for _ in 0..r.len()? {
                    times.push(r.f32()?);
                }
                ensure!(r.len()? == times.len(), "triangle key count differs");
                let count = r.len()?;
                let mut corners = Vec::new();
                for _ in 0..times.len() {
                    corners.push((0..count).map(|_| r.vec3()).collect::<Result<_>>()?);
                }
                let mut colors = Vec::new();
                for _ in 0..r.len()? {
                    colors.push([r.f32()?, r.f32()?, r.f32()?, r.f32()?]);
                }
                let mut faces = Vec::new();
                for _ in 0..r.len()? {
                    let face = [r.u32()?, r.u32()?, r.u32()?].map(|corner| corner as usize);
                    ensure!(face.iter().all(|corner| *corner < count), "a triangle without corners");
                    faces.push(face);
                }
                let is_flat = class == 0x0304_C000;
                found.blocks.push(Block::Triangles { is_flat, times, corners, colors, faces });
                for _ in 0..3 {
                    r.i32()?;
                }
                r.f32()?;
                for _ in 0..3 {
                    r.i32()?;
                }
            }
            (0x0329_F000, 0x0329_F000) => {
                let version = r.u32()?;
                ensure!((4..=11).contains(&version), "entity media version {version}");
                found.record = None;
                read(r, found)?;
                let skipped = r.f32()?;
                for _ in 0..r.len()? {
                    r.i32()?;
                }
                r.u32()?;
                r.bool32()?;
                r.u32()?;
                r.u32()?;
                if version < 6 {
                    r.vec3()?;
                }
                if version >= 11 {
                    r.i32()?;
                }
                r.ident()?;
                r.vec3()?;
                for _ in 0..r.len()? {
                    r.pack_desc()?;
                }
                if r.bool32()? {
                    replay::skip_badge(r)?;
                }
                if version >= 11 {
                    r.string()?;
                }
                let mut times = Vec::new();
                for _ in 0..r.len()? {
                    times.push(r.f32()?);
                    r.i32()?;
                    if version >= 6 {
                        r.f32()?;
                        r.i32()?;
                        r.i32()?;
                        r.f32()?;
                        if version >= 9 {
                            r.f32()?;
                        }
                    }
                }
                if version == 5 {
                    r.f32()?;
                }
                if version >= 7 {
                    r.string()?;
                }
                if version >= 8 {
                    r.i32()?;
                }
                if version >= 10 {
                    r.i32()?;
                    r.i32()?;
                }
                if let (Some(record), &[from, .., to]) = (found.record.take(), &times[..]) {
                    found.blocks.push(Block::Drive { record, from, to, starts: from - skipped });
                }
            }
            (0x0329_F000, 0x0329_F002) => {
                r.string()?;
            }
            (0x0312_9000, 0x0312_9000 | 0x0308_5000) => {
                for _ in 0..r.len()? {
                    floats(r, 2)?;
                }
            }
            (0x0318_6000, 0x0318_6000) => {
                r.pack_desc()?;
            }
            (0x0318_6000, 0x0318_6001) => {
                for _ in 0..r.len()? {
                    floats(r, 2)?;
                }
            }
            (0x0312_6000, 0x0312_6000..=0x0312_6002) => {
                let version = id & 0xFFF;
                for _ in 0..r.len()? {
                    floats(r, 3)?;
                    if version >= 1 {
                        r.i32()?;
                    }
                    if version >= 2 {
                        r.vec3()?;
                    }
                }
            }
            (0x0308_4000, 0x0308_4000) => floats(r, 3)?,
            (0x0308_4000, 0x0308_4001) => floats(r, 4)?,
            (0x0308_4000, 0x0308_4003..=0x0308_4006) => {
                r.f32()?;
                r.f32()?;
                r.id()?;
                r.i32()?;
                if id >= 0x0308_4004 {
                    floats(r, 11)?;
                }
                if id >= 0x0308_4005 {
                    r.bool32()?;
                }
                if id >= 0x0308_4006 {
                    r.bool32()?;
                }
            }
            (0x0309_F000, 0x030A_1000) => simple_camera_keys(r)?,
            (0x0309_F000, 0x030A_1001) => {
                r.i32()?;
            }
            (0x0309_F000, 0x030A_1002) => {
                let version = r.u32()?;
                ensure!(version <= 2, "simple camera version {version}");
                simple_camera_keys(r)?;
                r.i32()?;
                r.i32()?;
                if version >= 2 {
                    r.bool32()?;
                }
            }
            (0x0302_4000, 0x0302_4000) => keys(r, 3)?,
            (0x0308_1000, 0x0308_1001) => keys(r, 4)?,
            (0x0308_2000, 0x0308_2000)
            | (0x0313_3000, 0x0313_3000)
            | (0x0314_5000, 0x0314_5000)
            | (0x0338_B000, 0x0338_B000) => floats(r, 2)?,
            (0x0308_3000, 0x0308_3001) => keys(r, 3)?,
            (0x030A_6000, 0x030A_6000) => keys(r, 2)?,
            (0x030A_6000, 0x030A_6001) => keys(r, 3)?,
            (0x030A_7000, 0x030A_7001) => {
                r.pack_desc()?;
                keys(r, 3)?;
            }
            (0x030A_7000, 0x030A_7002) => {
                r.i32()?;
                r.bool32()?;
            }
            (0x030A_7000, 0x030A_7003) => {
                let version = r.u32()?;
                ensure!(version <= 2, "sound version {version}");
                r.i32()?;
                r.bool32()?;
                r.bool32()?;
                if version >= 1 {
                    r.bool32()?;
                }
                if version >= 2 {
                    r.bool32()?;
                    r.i32()?;
                }
            }
            (0x030A_7000, 0x030A_7004) => {
                r.pack_desc()?;
                let version = r.u32()?;
                ensure!(version <= 1, "sound key version {version}");
                keys(r, if version >= 1 { 6 } else { 3 })?;
            }
            (0x030B_1000, 0x030B_1000) => {
                read(r, found)?;
                let moves = std::mem::take(&mut found.moves);
                found.blocks.push(Block::Control { action: String::new(), is_controller: false, moves });
            }
            (0x030B_1000, 0x030B_1002) => {
                let name = r.string()?;
                if let Some(Block::Control { action, .. }) = found.blocks.last_mut() {
                    *action = name;
                }
            }
            (0x030B_1000, 0x030B_1003) => {
                // Whether it is held. The moves already show that.
                for _ in 0..r.len()? {
                    r.bool32()?;
                }
            }
            (0x030B_1000, 0x030B_1004) => {
                let flag = r.u8()? != 0;
                if let Some(Block::Control { is_controller, .. }) = found.blocks.last_mut() {
                    *is_controller = flag;
                }
            }
            (0x030C_0000, 0x030C_0000) => {
                let version = r.u32()?;
                floats(r, 2)?;
                if version >= 1 {
                    r.f32()?;
                }
            }
            (0x030E_5000, 0x030E_5001) => {
                floats(r, 2)?;
                read(r, found)?;
                r.f32()?;
            }
            (0x030E_5000, 0x030E_5002) => {
                let version = r.u32()?;
                if version >= 3 {
                    keys(r, 2)?;
                } else {
                    floats(r, 2)?;
                }
                read(r, found)?;
                r.f32()?;
                r.bool32()?;
                r.bool32()?;
                r.bool32()?;
            }
            (0x030E_B000, 0x030E_B000) | (0x0316_5000, 0x0316_5000) | (0x0316_D000, 0x0316_D000) => {
                r.u32()?;
                keys(r, 2)?;
            }
            (0x0312_7000, 0x0312_7000..=0x0312_7004) => keys(r, 5)?,
            (0x0312_A000, 0x0312_A001) => {
                r.u32()?;
                floats(r, 2)?;
                r.string()?;
            }
            (0x0313_3000, 0x0313_3001) | (0x0338_B000, 0x0338_B001) => {
                r.i32()?;
            }
            (0x0313_9000, 0x0313_9000) => floats(r, 2)?,
            (0x0313_9000, 0x0313_9001) => {
                floats(r, 12)?;
                r.u8()?;
                floats(r, 3)?;
                r.pack_desc()?;
            }
            (0x0316_1000, 0x0316_1000) => {
                let version = r.u32()?;
                r.string()?;
                if version == 0 {
                    floats(r, 2)?;
                }
                keys(r, 4)?;
            }
            (0x0316_6000, 0x0316_6000) => {
                r.u32()?;
                floats(r, 5)?;
            }
            (0x0316_C000, 0x0316_C000) => {
                let version = r.u32()?;
                r.i32()?;
                keys(r, 4)?;
                if version >= 1 {
                    r.i32()?;
                }
            }
            (0x0317_2000, 0x0317_2000) => {
                let version = r.u32()?;
                ensure!(version <= 2, "coloring version {version}");
                if version >= 2 {
                    r.i32()?;
                }
                for _ in 0..r.len()? {
                    floats(r, if version >= 1 { 3 } else { 2 })?;
                    if version >= 2 {
                        r.skip(2)?;
                    }
                }
                if version >= 1 {
                    r.i32()?;
                }
            }
            (0x0318_8000, 0x0318_8000) => {
                r.u32()?;
                keys(r, 4)?;
            }
            (0x0319_5000, 0x0319_5000) => {
                r.u32()?;
                floats(r, 3)?;
                r.string()?;
            }
            (0x031A_A000, 0x031A_A000) => {
                floats(r, 2)?;
                for _ in 0..r.len()? {
                    r.pack_desc()?;
                }
                keys(r, 18)?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    })
    .with_context(|| format!("embedded node class 0x{class:08X}"))
}

impl Found {
    fn end_clip(&mut self, name: String) -> &mut Clip {
        let tracks = std::mem::take(&mut self.tracks);
        self.clips.push(Clip { name, tracks, ..Default::default() });
        self.clips.last_mut().unwrap()
    }
}

/// The car that a camera belongs to. The player's own one has no number.
fn car_number(number: i32) -> Option<usize> {
    usize::try_from(number).ok().filter(|&number| number > 0)
}

fn list(r: &mut Reader, found: &mut Found) -> Result<()> {
    let version = r.u32()?;
    ensure!(version == 10, "media node list version {version}");
    for _ in 0..r.len()? {
        read(r, found)?;
    }
    Ok(())
}

fn simple_camera_keys(r: &mut Reader) -> Result<()> {
    for _ in 0..r.len()? {
        r.f32()?;
        r.u8()?;
        floats(r, 15)?;
    }
    Ok(())
}

fn keys(r: &mut Reader, words: usize) -> Result<()> {
    for _ in 0..r.len()? {
        floats(r, words)?;
    }
    Ok(())
}

fn floats(r: &mut Reader, count: usize) -> Result<()> {
    for _ in 0..count {
        r.f32()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reader::FACADE;

    #[test]
    fn an_input_icon_holds_its_animation() {
        let block = [1, 0x030B_1000, 0x030B_1000];
        let animation = [2, 0x0701_0000, 0x0701_0005, 1];
        let key = [1.0_f32.to_bits(); 12];
        let words = [&block[..], &animation, &key, &[1, 0, 0, 1, FACADE], &[FACADE]].concat();
        let bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        let mut reader = Reader::new(&bytes);
        let mut found = Found::default();
        read(&mut reader, &mut found).unwrap();
        assert_eq!(reader.remaining(), 0);
        let [Block::Control { moves, .. }] = &found.blocks[..] else { panic!("no control") };
        assert_eq!(moves[0].opacity, 1.0);
    }

    #[test]
    fn slow_motion_holds_the_time_of_the_game() {
        let keys = [0.0_f32, 0.0, 1.0, 4.0, 2.0, 1.0].map(f32::to_bits);
        let words = [&[1, 0x0308_5000, 0x0308_5000, 2][..], &keys, &[FACADE]].concat();
        let bytes: Vec<u8> = words.iter().flat_map(|word| word.to_le_bytes()).collect();
        let mut found = Found::default();
        read(&mut Reader::new(&bytes), &mut found).unwrap();
        let [Block::Time { keys }] = &found.blocks[..] else { panic!("no time") };
        assert_eq!(keys[..], [[0.0, 0.0], [4.0, 2.0]]);
    }
}
