use anyhow::{Result, ensure};

use super::{CLASS_MAP, Map};
use crate::{Container, reader::Reader};

#[derive(Clone, Debug, Default)]
pub struct MapHeader {
    pub uid: Option<String>,
    pub name: Option<String>,
    pub environment: Option<String>,
    pub author_login: Option<String>,
    pub author_name: Option<String>,
    pub author_time_ms: Option<u32>,
    /// Like `TrackMania\\TM_Race`.
    pub map_type: Option<String>,
    /// The gold, silver and bronze times, when all are set.
    pub medal_times_ms: Option<[u32; 3]>,
    pub thumbnail: Option<Vec<u8>>,
    /// What the author wrote about the map.
    pub comments: String,
}

impl MapHeader {
    pub(super) fn identity(chunk: Option<&[u8]>) -> Result<Self> {
        let mut h = Self::default();
        if let Some(c) = chunk {
            let mut r = Reader::new(c);
            r.u8()?;
            let [uid, env, login] = r.ident()?;
            h.uid = uid;
            h.environment = env;
            h.author_login = login;
            h.name = Some(r.string()?);
        }
        Ok(h)
    }

    pub fn read(file: &[u8]) -> Result<Self> {
        let (class, chunks) = Container::header(file)?;
        ensure!(class == CLASS_MAP, "not a map (class 0x{class:08X})");
        let chunk = |id: u32| chunks.iter().find(|c| c.0 == id).map(|c| c.1);
        let mut h = Self::identity(chunk(0x0304_3003))?;
        if let Some(c) = chunk(0x0304_3002) {
            let mut r = Reader::new(c);
            if r.u8()? >= 1 {
                r.u32()?;
                h.medal_times_ms = super::medal_times(&mut r)?;
                h.author_time_ms = Some(r.u32()?).filter(|t| *t != u32::MAX);
            }
        }
        if let Some(c) = chunk(0x0304_3005) {
            let description = Reader::new(c).string()?;
            let kind = description.split_once("maptype=\"").and_then(|(_, rest)| rest.split_once('"'));
            h.map_type = kind.map(|(kind, _)| kind.into());
        }
        if let Some(c) = chunk(0x0304_3008) {
            let mut r = Reader::new(c);
            r.u32()?;
            r.u32()?;
            r.string()?;
            h.author_name = Some(r.string()?).filter(|s| !s.is_empty());
        }
        if let Some(c) = chunk(0x0304_3007) {
            let mut r = Reader::new(c);
            if r.u32()? != 0 {
                let n = r.u32()? as usize;
                r.skip("<Thumbnail.jpg>".len())?;
                if n > 0 {
                    h.thumbnail = Some(r.bytes(n)?.to_vec());
                }
                r.skip("</Thumbnail.jpg><Comments>".len())?;
                h.comments = r.string()?;
            }
        }
        Ok(h)
    }

    /// Read it from the map's body when the header is empty, as in the maps inside replays.
    pub fn read_or_parse(file: &[u8]) -> Result<Self> {
        let header = Self::read(file)?;
        if header.uid.is_some() {
            return Ok(header);
        }
        let map = Map::parse(file)?;
        Ok(Self {
            uid: map.uid,
            name: map.name,
            environment: map.collection,
            author_login: map.author,
            author_time_ms: map.author_time_ms.and_then(|time| time.try_into().ok()),
            medal_times_ms: map.medal_times_ms,
            ..header
        })
    }
}
