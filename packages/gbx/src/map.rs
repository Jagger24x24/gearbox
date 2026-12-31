use anyhow::{Result, bail, ensure};
use serde::Serialize;

use crate::container::Container;
use crate::reader::{NodeRef, Reader};

mod blocks;
mod embedded;
mod header;
mod items;
mod lightmap;
pub mod media;
mod metadata;

pub use blocks::{BLOCK_SIZE, Block, block_variant};
pub use embedded::{EmbeddedData, EmbeddedFile, EmbeddedItemModel};
pub use header::MapHeader;
pub use items::Item;
pub use lightmap::{AirBlock, AirLight, Lightmap, Patch};

pub const CLASS_MAP: u32 = 0x0304_3000;
const CLASS_COLLECTOR_LIST: u32 = 0x0301_B000;
const CLASS_PARAMETERS: u32 = 0x0305_B000;
const CLASS_WAYPOINT: u32 = 0x2E00_9000;
#[derive(Debug, Default, Serialize)]
pub struct Map {
    pub uid: Option<String>,
    pub name: Option<String>,
    pub author: Option<String>,
    pub decoration: Option<String>,
    pub collection: Option<String>,
    pub decoration_collection: Option<String>,
    pub player_model: Option<String>,
    pub build_version: Option<String>,
    pub flags: Option<u32>,
    pub size: [i32; 3],
    pub author_time_ms: Option<i32>,
    /// The gold, silver and bronze times, when all are set.
    pub medal_times_ms: Option<[u32; 3]>,
    #[serde(skip)]
    pub author_ghost: Option<crate::replay::Ghost>,
    pub author_clones: Vec<AuthorClone>,
    pub clones_enabled: bool,
    pub lap_race: bool,
    pub laps: u32,
    pub blocks: Vec<Block>,
    pub baked_blocks: Vec<Block>,
    pub items: Vec<Item>,
    /// The checksums of the pictures that blocks and items show, by their path.
    #[serde(skip)]
    pub outside_files: OutsideFiles,
    pub embedded: EmbeddedData,
    pub palette: ColorPalette,
    /// The time of day the author set, from 0 at midnight to 1, instead of the decoration's.
    pub day_time: Option<f32>,
    /// The flights of the camera before the race.
    pub intro: Vec<media::CameraFlight>,
    /// The flights of the camera after a match.
    pub podium: Vec<media::CameraFlight>,
    /// What starts when a car gets somewhere during the race.
    #[serde(skip)]
    pub clips: Vec<(media::Clip, media::Trigger)>,
    /// How finely the places of the clips divide a block.
    #[serde(skip)]
    pub cells_per_block: [i32; 3],
    /// The light that the game computed for the map, if it did and its layout is known.
    #[serde(skip)]
    pub lightmap: Option<Lightmap>,
}

/// What the colors of blocks and items look like, by the game's number for it.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct ColorPalette(pub u8);

impl ColorPalette {
    /// The name in the game's color tables, where maps from before there were others are Classic.
    pub fn name(self) -> &'static str {
        const NAMES: [&str; 13] = [
            "Classic", "Stunt", "Red", "Orange", "Yellow", "Lime", "Green", "Cyan", "Blue", "Purple", "Pink",
            "White", "Black",
        ];
        NAMES.get(usize::from(self.0)).copied().unwrap_or(NAMES[0])
    }
}

/// The files outside of the map that it uses, by their path.
pub type OutsideFiles = std::collections::BTreeMap<String, OutsideFile>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OutsideFile {
    /// The SHA-256 of the content.
    pub checksum: [u8; 32],
    /// Where to download it, or empty.
    pub url: String,
}

/// The color the author gave to a block or an item.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub enum MapColor {
    #[default]
    Default,
    White,
    Green,
    Blue,
    Red,
    Black,
}

impl MapColor {
    fn from_byte(byte: u8) -> Self {
        match byte {
            1 => Self::White,
            2 => Self::Green,
            3 => Self::Blue,
            4 => Self::Red,
            5 => Self::Black,
            _ => Self::Default,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct AuthorClone {
    pub offset_ms: i32,
    pub speed: f32,
}

#[derive(Debug, Clone, Serialize)]
pub struct Waypoint {
    pub tag: Option<String>,
    pub order: i32,
}

impl Map {
    pub(crate) fn read_parameters_node(&mut self, r: &mut Reader) -> Result<()> {
        node(r, CLASS_PARAMETERS, |r| parameters(r, self))
    }

    pub fn parse(file: &[u8]) -> Result<Self> {
        let c = Container::parse(file)?;
        ensure!(c.class_id == CLASS_MAP, "not a map (class 0x{:08X})", c.class_id);
        let header = MapHeader::identity(c.header_chunk(0x0304_3003))?;
        let mut map =
            Map { uid: header.uid, author: header.author_login, name: header.name, ..Default::default() };
        let mut r = Reader::new(&c.body);
        r.chunks("CGameCtnChallenge", |r, id, _| {
            match id {
                0x0304_300D => map.player_model = r.ident()?[0].clone(),
                0x0304_3011 => {
                    node(r, CLASS_COLLECTOR_LIST, |r| {
                        r.chunks("CGameCtnCollectorList", |r, id, _| {
                            ensure!(id == 0x0301_B000, "unexpected chunk");
                            for _ in 0..r.len()? {
                                r.ident()?;
                                r.i32()?;
                            }
                            Ok(true)
                        })
                    })?;
                    map.read_parameters_node(r)?;
                    r.i32()?;
                }
                0x0304_3018 => {
                    map.lap_race = r.bool32()?;
                    map.laps = r.u32()?;
                }
                0x0304_301F => {
                    let [uid, collection, author] = r.ident()?;
                    let name = r.string()?;
                    map.uid = map.uid.take().or(uid);
                    map.collection = collection;
                    map.author = map.author.take().or(author);
                    map.name = map.name.take().or(Some(name));
                    let [decoration, decoration_collection, _] = r.ident()?;
                    map.decoration = decoration;
                    map.decoration_collection = decoration_collection;
                    map.size = [r.i32()?, r.i32()?, r.i32()?];
                    r.bool32()?;
                    let version = r.u32()?;
                    ensure!(version == 6, "block data version {version}");
                    map.blocks = blocks::read(r, &mut map.outside_files)?;
                }
                0x0304_3022 => {
                    map.flags = Some(r.u32()?);
                }
                0x0304_3024 => {
                    r.pack_desc()?;
                }
                0x0304_3025 => r.skip(16)?,
                0x0304_3026 => media::node(r)?,
                0x0304_3028 => {
                    if r.bool32()? {
                        r.skip(1 + 36 + 12 + 12)?;
                    }
                    r.string()?;
                }
                0x0304_302A => {
                    r.bool32()?;
                }
                0x0304_3040 => map.items = items::read(r, map.blocks.len(), &mut map.outside_files)?,
                0x0304_3044 => (map.clones_enabled, map.author_clones) = metadata::read(r)?,
                0x0304_3048 => {
                    ensure!(r.u32()? == 0, "baked blocks version");
                    ensure!(r.u32()? == 6, "baked blocks block version");
                    map.baked_blocks = blocks::read(r, &mut map.outside_files)?;
                }
                0x0304_3049 => {
                    let version = r.u32()?;
                    map.intro = media::flights(r)?;
                    map.podium = media::flights(r)?;
                    map.clips = media::group(r)?;
                    // The clips after the race, and in newer versions the one that always plays.
                    media::group(r)?;
                    if version >= 2 {
                        media::flights(r)?;
                    }
                    if version >= 1 {
                        map.cells_per_block = [r.i32()?, r.i32()?, r.i32()?];
                    }
                }
                0x0304_3051 => {
                    ensure!(r.u32()? == 0, "map build-version chunk version");
                    r.id()?;
                    map.build_version = Some(r.string()?);
                }
                0x0304_3054 => map.embedded = embedded::read(r)?,
                0x0304_305B => {
                    let objects = map.blocks.len() + map.baked_blocks.len() + map.items.len();
                    map.lightmap = lightmap::read(r, objects).unwrap_or_default();
                }
                0x0304_305F => {
                    ensure!(r.u32()? == 0, "free blocks version");
                    for b in map.blocks.iter_mut().chain(map.baked_blocks.iter_mut()).filter(|b| b.is_free())
                    {
                        b.free = Some((r.vec3()?, r.vec3()?));
                    }
                }
                0x0304_3062 => {
                    ensure!(r.u32()? == 0, "map colors version");
                    let blocks = map.blocks.iter_mut().chain(&mut map.baked_blocks).map(|b| &mut b.color);
                    for color in blocks.chain(map.items.iter_mut().map(|item| &mut item.color)) {
                        *color = MapColor::from_byte(r.u8()?);
                    }
                }
                0x0304_3063 => {
                    ensure!(r.u32()? == 0, "item animation phase version");
                    for item in &mut map.items {
                        item.anim_phase = r.u8()?;
                    }
                }
                0x0304_3056 => {
                    ensure!(r.u32()? == 3, "day time version");
                    r.u32()?;
                    let time = r.u32()?;
                    map.day_time = (time != u32::MAX).then_some(time as f32 / 65536.0);
                    // Whether the time passes, and how long a day is.
                    r.skip(12)?;
                }
                0x0304_306C => {
                    ensure!(r.u32()? == 0, "color palette version");
                    map.palette = ColorPalette(r.u8()?);
                }
                _ => return Ok(false),
            }
            Ok(true)
        })?;
        Ok(map)
    }
}

fn node(r: &mut Reader, class: u32, body: impl FnOnce(&mut Reader) -> Result<()>) -> Result<()> {
    match r.node_ref()? {
        NodeRef::Null | NodeRef::Shared(_) => Ok(()),
        NodeRef::New(got) => {
            ensure!(got == class, "expected node 0x{class:08X}, got 0x{got:08X}");
            body(r)
        }
    }
}

fn author_ghost(r: &mut Reader, ghost: &mut Option<crate::replay::Ghost>) -> Result<()> {
    if let NodeRef::New(class) = r.node_ref()? {
        ensure!(class == crate::replay::CLASS_GHOST, "unexpected author ghost class {class:#x}");
        *ghost = Some(crate::replay::ghost(r)?);
    }
    Ok(())
}

fn parameters(r: &mut Reader, map: &mut Map) -> Result<()> {
    r.chunks("CGameCtnChallengeParameters", |r, id, _| {
        match id {
            0x0305_B000 => r.skip(32)?,
            0x0305_B001 => {
                for _ in 0..4 {
                    r.string()?;
                }
            }
            0x0305_B002 => r.skip(64)?,
            0x0305_B003 => r.skip(24)?,
            0x0305_B004 => {
                map.medal_times_ms = medal_times(r)?;
                map.author_time_ms = r.opt_i32()?;
                r.u32()?;
            }
            0x0305_B005 => r.skip(12)?,
            0x0305_B006 => {
                let n = r.len()?;
                r.skip(n * 4)?;
            }
            0x0305_B007 => r.skip(4)?,
            0x0305_B008 => r.skip(8)?,
            0x0305_B00A => {
                r.string()?;
                map.medal_times_ms = medal_times(r)?;
                map.author_time_ms = r.opt_i32()?;
                r.skip(8)?;
            }
            0x0305_B00D => author_ghost(r, &mut map.author_ghost)?,
            0x0305_B00F => author_ghost(&mut r.encapsulated()?, &mut map.author_ghost)?,
            _ => return Ok(false),
        }
        Ok(true)
    })
}

/// The times are written from bronze to gold.
fn medal_times(r: &mut Reader) -> Result<Option<[u32; 3]>> {
    let [bronze, silver, gold] = [r.u32()?, r.u32()?, r.u32()?];
    Ok(Some([gold, silver, bronze]).filter(|times| !times.contains(&u32::MAX)))
}

fn waypoint_property(r: &mut Reader) -> Result<Waypoint> {
    let mut w = Waypoint { tag: None, order: 0 };
    r.chunks("CGameWaypointSpecialProperty", |r, id, _| {
        match id {
            0x2E00_9000 => match r.u32()? {
                1 => {
                    let spawn = r.i32()?;
                    w.tag = Some(if spawn != 0 { "Spawn" } else { "Checkpoint" }.into());
                    w.order = r.i32()?;
                }
                2 => {
                    w.tag = Some(r.string()?);
                    w.order = r.i32()?;
                }
                v => bail!("waypoint version {v}"),
            },
            _ => return Ok(false),
        }
        Ok(true)
    })?;
    Ok(w)
}
