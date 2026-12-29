//! Writes a drive as a replay file like the game's own.
//!
//! The file says that Gearbox made it, and that it can't be validated.

use anyhow::{Context, Result};

use crate::inputs::PlayerInputs;
use crate::record::{self, VehicleSample};
use crate::replay::{CLASS_ENT_RECORD_DATA, CLASS_GHOST, CLASS_REPLAY};
use crate::writer::Writer;

/// What files say about the program that made them.
const PROGRAM: &str = "Gearbox";
/// The game's number for the collection that all its cars are in.
const VEHICLES: u32 = 10_003;
const STADIUM: &str = "Stadium";
const GHOST_NODE: u32 = 1;
const RECORD_NODE: u32 = 2;

/// A file that a replay names, such as a skin.
pub struct FileReference {
    /// Below the player's folder, with backslashes.
    pub path: String,
    pub checksum: [u8; 32],
}

/// A finished drive to save.
pub struct Drive<'a> {
    pub map: &'a [u8],
    pub driver: &'a str,
    /// The name of the car.
    pub car: &'a str,
    /// The driver's color, from 0 to 1 for each of red, green and blue.
    pub color: [f32; 3],
    pub skin: Option<FileReference>,
    /// Each checkpoint with the finish last.
    pub checkpoints_ms: &'a [u32],
    pub respawns: u32,
    pub seed: Option<u32>,
    pub inputs: PlayerInputs,
    pub cars: &'a [(i32, VehicleSample)],
}

impl Drive<'_> {
    /// The whole file.
    pub fn to_replay(&self) -> Result<Vec<u8>> {
        let time_ms = *self.checkpoints_ms.last().context("the drive didn't finish")?;
        let header = crate::map::MapHeader::read_or_parse(self.map)?;
        let map_uid = header.uid.as_deref().context("the map has no id")?;

        let mut body = Writer::default();
        body.u32(0x0309_3002);
        body.data(self.map);
        body.u32(0x0309_3014);
        body.u32(10);
        body.u32(1);
        body.u32(GHOST_NODE);
        body.u32(CLASS_GHOST);
        self.write_ghost(&mut body, map_uid, time_ms)?;
        body.zeros(2);
        body.end_node();
        let body = body.into_bytes();
        let packed = lzokay_native::compress(&body)
            .map_err(|error| anyhow::anyhow!("LZO compression failed: {error:?}"))?;

        let mut basic = Writer::default();
        basic.u32(8);
        basic.id(map_uid);
        match header.environment.as_deref().map(str::parse) {
            Some(Ok(number)) => basic.numbered_id(number),
            _ => basic.id(header.environment.as_deref().unwrap_or(STADIUM)),
        }
        basic.id(header.author_login.as_deref().unwrap_or_default());
        basic.u32(time_ms);
        basic.string(self.driver);
        basic.string("");
        basic.bytes(&[0]);
        basic.id("TMStadium");
        // The driver without a login, zone or anything more.
        let mut driver = Writer::default();
        driver.u32(1);
        driver.zeros(2);
        driver.string(self.driver);
        driver.zeros(2);
        let chunks = [
            (0x0309_3000, basic.into_bytes()),
            (0x0309_3001, self.summary(map_uid, &header, time_ms)),
            (0x0309_3002, driver.into_bytes()),
        ];

        let mut file = Writer::default();
        file.bytes(b"GBX\x06\0BUCR");
        file.u32(CLASS_REPLAY);
        file.data(&header_chunks(&chunks));
        file.u32(RECORD_NODE + 1);
        // No files outside of this one.
        file.u32(0);
        file.u32(body.len() as u32);
        file.data(&packed);
        Ok(file.into_bytes())
    }

    /// What lists of replays show, as XML.
    fn summary(&self, map_uid: &str, map: &crate::map::MapHeader, time_ms: u32) -> Vec<u8> {
        let text = |text: &Option<String>| escaped(text.as_deref().unwrap_or_default());
        let xml = format!(
            concat!(
                r#"<header type="replay" exever="{program}" exebuild="{program}" title="TMStadium">"#,
                r#"<map uid="{map_uid}" name="{name}" author="{author}" authorzone=""/>"#,
                r#"<desc envir="{envir}" mood="" maptype="" mapstyle="" displaycost="0" mod="" />"#,
                r#"<playermodel id="{car}"/>"#,
                r#"<times best="{time_ms}" respawns="{respawns}" stuntscore="0" validable="0"/>"#,
                r#"<checkpoints cur="{checkpoints}" /></header>"#
            ),
            program = PROGRAM,
            map_uid = escaped(map_uid),
            name = text(&map.name),
            author = text(&map.author_login),
            envir = map
                .environment
                .as_deref()
                .filter(|name| name.parse::<u32>().is_err())
                .map_or_else(|| STADIUM.into(), escaped),
            car = escaped(self.car),
            time_ms = time_ms,
            respawns = self.respawns,
            checkpoints = self.checkpoints_ms.len(),
        );
        let mut w = Writer::default();
        w.string(&xml);
        w.into_bytes()
    }

    fn write_ghost(&self, w: &mut Writer, map_uid: &str, time_ms: u32) -> Result<()> {
        let mut record = Writer::default();
        record::write_node_chunks(&mut record, time_ms as i32, self.cars)?;

        w.skippable(0x0309_2000, |w| {
            const VERSION: u32 = 9;
            const APPEARANCE: u32 = 1;
            w.u32(VERSION);
            w.u32(APPEARANCE);
            w.id(self.car);
            w.numbered_id(VEHICLES);
            w.id("Nadeo");
            self.color.iter().for_each(|part| w.bytes(&part.to_le_bytes()));
            w.u32(u32::from(self.skin.is_some()));
            if let Some(skin) = &self.skin {
                const FILE_VERSION: u8 = 3;
                w.bytes(&[FILE_VERSION]);
                w.bytes(&skin.checksum);
                w.string(&skin.path);
                w.string("");
            }
            // No badge and no name for it.
            w.zeros(2);
            w.string(self.driver);
            w.zeros(2);
            w.u32(2);
            w.u32(RECORD_NODE);
            w.u32(CLASS_ENT_RECORD_DATA);
            w.bytes(&record.into_bytes());
            // The car is the first and only entity in the record.
            w.u32(1);
            w.u32(0);
            // No letters, zone or club.
            w.zeros(3);
        });
        w.skippable(0x0309_2005, |w| w.u32(time_ms));
        w.skippable(0x0309_2008, |w| w.u32(self.respawns));
        w.skippable(0x0309_200B, |w| {
            w.u32(self.checkpoints_ms.len() as u32);
            for &checkpoint_ms in self.checkpoints_ms {
                w.u32(checkpoint_ms);
                w.u32(0);
            }
        });
        w.u32(0x0309_200F);
        w.string("");
        w.u32(0x0309_2010);
        w.id(map_uid);
        w.skippable(0x0309_201D, |w| {
            w.u32(4);
            w.u32(1);
            w.i32(self.inputs.version);
            w.u32(0);
            w.i32(self.inputs.start_offset_ms.unwrap_or(-1));
            w.u32(self.inputs.ticks as u32);
            w.data(&self.inputs.data);
        });
        w.skippable(0x0309_2025, |w| {
            w.u32(1);
            w.zeros(5);
            w.string(PROGRAM);
            // No checksum of the program, system or processor.
            w.zeros(3);
            w.string("");
            w.u32(self.seed.unwrap_or_default());
            w.u32(0);
        });
        w.end_node();
        Ok(())
    }
}

/// The parts of a header with a table of them in front.
fn header_chunks(chunks: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut w = Writer::default();
    w.u32(chunks.len() as u32);
    for (id, data) in chunks {
        w.u32(*id);
        w.u32(data.len() as u32);
    }
    chunks.iter().for_each(|(_, data)| w.bytes(data));
    w.into_bytes()
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inputs::TickInput;
    use crate::replay::{Driver, Replay};

    /// A map with a header and nothing in it.
    fn map() -> Vec<u8> {
        let mut identity = Writer::default();
        identity.bytes(&[11]);
        identity.id("MapId");
        identity.numbered_id(26);
        identity.id("author");
        identity.string("Tom & Ana");
        let mut file = Writer::default();
        file.bytes(b"GBX\x06\0BUUR");
        file.u32(crate::map::CLASS_MAP);
        file.data(&header_chunks(&[(0x0304_3003, identity.into_bytes())]));
        file.u32(1);
        file.u32(0);
        file.end_node();
        file.into_bytes()
    }

    #[test]
    fn a_saved_drive_is_read_as_it_was() {
        let car = |place: f32| VehicleSample {
            position: [place, 10.0, -5.0],
            rotation: [0.0, 0.6, 0.0, 0.8],
            speed: 50.0,
            velocity: [50.0, 0.0, 0.0],
            gas: 1.0,
            gear: 3,
            wheel_contact: [true, false, true, true],
            wheel_slip: [false, true, false, false],
            wheel_materials: [16; 4],
            is_turbo: true,
            ..Default::default()
        };
        let cars = [(0, car(1.0)), (50, car(3.5))];
        let press = TickInput { steer: -5, gas: true, brake: false };
        let map = map();
        let drive = Drive {
            map: &map,
            driver: "ana",
            car: "CarSport",
            color: [0.0, 0.5, 1.0],
            skin: Some(FileReference { path: "Skins\\A.zip".into(), checksum: [7; 32] }),
            checkpoints_ms: &[40, 90],
            respawns: 1,
            seed: Some(5),
            inputs: PlayerInputs::encode(-1500, &[press; 160], &[153]),
            cars: &cars,
        };
        let file = drive.to_replay().unwrap();
        assert_eq!(Driver::read(&file).unwrap().nickname, "ana");
        let replay = Replay::parse(&file).unwrap();
        assert_eq!(replay.map_uid.as_deref(), Some("MapId"));
        assert_eq!(replay.map_gbx.as_ref(), Some(&map));

        let ghost = &replay.ghosts[0];
        assert_eq!((ghost.race_time_ms, ghost.respawns, ghost.validation_seed), (Some(90), Some(1), Some(5)));
        assert_eq!(ghost.checkpoints_ms, [Some(40), Some(90)]);
        assert_eq!(ghost.player_model.as_deref(), Some("CarSport"));
        assert_eq!(ghost.skins, [("Skins\\A.zip".to_owned(), Some([7; 32]))]);
        assert_eq!(ghost.validate_map_uid.as_deref(), Some("MapId"));
        assert_eq!(ghost.exe_version.as_deref(), Some(PROGRAM));
        assert_eq!(ghost.inputs[0].decode().unwrap().ticks, [press; 160]);

        let read: Vec<_> = ghost.record_entities().flat_map(|entity| &entity.samples).collect();
        assert_eq!(read.iter().map(|sample| sample.time_ms).collect::<Vec<_>>(), [0, 50]);
        let last = read[1].vehicle.as_ref().unwrap();
        assert_eq!((last.position, last.gear, last.is_turbo), ([3.5, 10.0, -5.0], 3, true));
        assert_eq!((last.wheel_contact, last.wheel_slip), (cars[1].1.wheel_contact, cars[1].1.wheel_slip));
        assert!(last.rotation.iter().zip([0.0, 0.6, 0.0, 0.8]).all(|(read, was)| (read - was).abs() < 1e-3));
        assert!((last.speed - 50.0).abs() < 0.05 && last.velocity[0] > 49.9);
    }

    #[test]
    fn a_header_says_who_made_it_and_that_it_is_not_valid() {
        let map = map();
        let drive = Drive {
            map: &map,
            driver: "",
            car: "CarSnow",
            color: [1.0; 3],
            skin: None,
            checkpoints_ms: &[1234],
            respawns: 0,
            seed: None,
            inputs: PlayerInputs::encode(0, &[], &[]),
            cars: &[],
        };
        let file = String::from_utf8_lossy(&drive.to_replay().unwrap()).into_owned();
        assert!(file.contains(r#"exever="Gearbox""#) && file.contains(r#"validable="0""#));
        assert!(file.contains(r#"<map uid="MapId" name="Tom &amp; Ana""#));
        assert!(file.contains(r#"<times best="1234""#));
    }
}
