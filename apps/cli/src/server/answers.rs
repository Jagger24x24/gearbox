//! What the server says to the questions that the game's scripts have for Nadeo.

use gearbox_gbx::map::MapHeader;
use gearbox_platform::sites;
use serde_json::{Map, Value, json};

use super::store::Rank;
use super::tracks::{Campaign, Kind, id_of, is_uid, now};
use super::{Server, clubs, days, events, rooms};

const LIVE: &str = "live-services.trackmania.nadeo.live/api/";
const MEETS: [&str; 2] = ["meet.trackmania.nadeo.club/api/", "meet.trackmania.nadeo.live/api/"];
const RECORDS: &str = "prod.trackmania.core.nadeo.online/v2/mapRecords/by-account/";
const NAMES: &str = "api.trackmania.com/api/display-names";
const TAGS: &str = "prod.trackmania.core.nadeo.online/accounts/clubTags/";
const FILES: &str = "core.trackmania.nadeo.live/maps/";
/// Where the runs of players are.
const GHOSTS: &str = "core.trackmania.nadeo.live/mapRecords/";
const PICTURES: &str = "trackmania-prod-media-s3.cdn.ubi.com/";
const WORLD: &str = "World";
/// The most that is told at once.
const MOST: usize = 100;

pub enum Content {
    Json(Value),
    File(Vec<u8>),
}

/// The part of an address after the question mark.
pub struct Query {
    /// As it came.
    text: String,
    pairs: Vec<(String, String)>,
}

impl Query {
    pub fn parse(text: &str) -> Self {
        let pair = |part: &str| {
            let (name, value) = part.split_once('=').unwrap_or((part, ""));
            Some((sites::decode(name)?, sites::decode(value)?))
        };
        Self { text: text.into(), pairs: text.split('&').filter_map(pair).collect() }
    }

    pub fn get(&self, name: &str) -> &str {
        self.pairs.iter().find(|(known, _)| known == name).map_or("", |(_, value)| value)
    }

    pub fn number(&self, name: &str) -> Option<usize> {
        self.get(name).parse().ok()
    }

    /// All values of a list, whose name ends with `[]`.
    pub fn all(&self, name: &str) -> Vec<&str> {
        let is_known = |known: &str| known.strip_suffix("[]").unwrap_or(known) == name;
        self.pairs.iter().filter(|(known, _)| is_known(known)).map(|(_, value)| &**value).collect()
    }

    /// Whether something has the name that is searched for.
    pub fn is_wanted(&self, name: &str) -> bool {
        name.to_lowercase().contains(&self.get("name").to_lowercase())
    }

    /// The part of a longer list that is asked for.
    pub fn part<T>(&self, list: Vec<T>) -> Vec<T> {
        let length = self.number("length").unwrap_or(MOST).min(MOST);
        list.into_iter().skip(self.number("offset").unwrap_or(0)).take(length).collect()
    }
}

/// Answer a question, given without its `https://`, or nothing if the server doesn't know about it.
pub fn answer(server: &Server, account: &str, address: &str, query: &Query) -> Option<Content> {
    let json = match address {
        RECORDS => records(server, query)?,
        NAMES => names(server, query),
        TAGS => tags(server, query),
        _ if address.starts_with(FILES) => return file(server, &address[FILES.len()..]),
        _ if address.starts_with(GHOSTS) => ghost(server, &address[GHOSTS.len()..])?,
        _ if address.starts_with(PICTURES) => return server.nadeo.as_ref()?.ask(address).map(Content::File),
        _ if let Some(path) = MEETS.iter().find_map(|site| address.strip_prefix(site)) => {
            meet(server, account, address, path, query)?
        }
        _ => live(server, account, address.strip_prefix(LIVE)?, query)?,
    };
    Some(Content::Json(json))
}

fn file(server: &Server, path: &str) -> Option<Content> {
    let (id, kind) = path.split_once('/')?;
    let Some(track) = server.tracks.by_id(id) else {
        let content = server.nadeo.as_ref()?.ask(&format!("{FILES}{path}"))?;
        if kind == "file"
            && let Some(uid) = MapHeader::read(&content).ok().and_then(|header| header.uid)
            && let Err(error) = server.tracks.keep(&uid, &content)
        {
            eprintln!("keeping {uid}: {error:#}");
        }
        return Some(Content::File(content));
    };
    match kind {
        "file" => server.tracks.read(&track).ok().map(Content::File),
        "thumbnail.jpg" => track.picture().map(Content::File),
        _ => None,
    }
}

/// The run behind a record, for the player to drive again beside their own car.
fn ghost(server: &Server, path: &str) -> Option<Value> {
    let (track, account) = path.strip_suffix("/replay")?.split_once('.')?;
    let player = server.store.player(account)?;
    let run = server.store.run(track, account)?;
    Some(json!({ "name": player.name, "zone": player.zone, "run": run }))
}

fn names(server: &Server, query: &Query) -> Value {
    let accounts = query.pairs.iter().filter(|(name, _)| name == "accountId[]").take(MOST);
    let mut names = Map::new();
    let mut unknown = Vec::new();
    for (_, account) in accounts {
        match server.store.player(account) {
            Some(player) => _ = names.insert(account.clone(), player.name.into()),
            None => unknown.push(format!("accountId[]={account}")),
        }
    }
    // Those who made Nadeo's tracks aren't players here.
    if let Some(nadeo) = server.nadeo.as_ref().filter(|_| !unknown.is_empty())
        && let Some(answer) = nadeo.ask(&format!("{NAMES}?{}", unknown.join("&")))
        && let Ok(Value::Object(others)) = serde_json::from_slice(&answer)
    {
        names.extend(others);
    }
    Value::Object(names)
}

/// The club tags of those who wear one.
fn tags(server: &Server, query: &Query) -> Value {
    let mut tags = Vec::new();
    let mut unknown = Vec::new();
    for account in query.get("accountIdList").split(',').take(MOST) {
        let Some(player) = server.store.player(account) else {
            unknown.push(account);
            continue;
        };
        if player.wears_tag {
            tags.push(json!({ "accountId": account, "clubTag": server.club.tag }));
        }
    }
    // Players in Nadeo's rankings aren't here.
    if let Some(nadeo) = server.nadeo.as_ref().filter(|_| !unknown.is_empty())
        && let Some(answer) = nadeo.ask(&format!("{TAGS}?accountIdList={}", unknown.join(",")))
        && let Ok(Value::Array(others)) = serde_json::from_slice(&answer)
    {
        tags.extend(others);
    }
    Value::Array(tags)
}

fn records(server: &Server, query: &Query) -> Option<Value> {
    let track = server.tracks.by_id(query.get("mapId"))?;
    let record = |account: &str| {
        let record = server.store.record(&track.uid, account)?;
        Some(json!({
            "accountId": account,
            "filename": "",
            "gameMode": "TimeAttack",
            "gameModeCustomData": "",
            "mapId": track.id,
            "mapRecordId": id_of(&format!("record {} {account}", track.uid)),
            "medal": track.medal(record.time),
            "recordScore": { "time": record.time, "score": 0, "respawnCount": 0 },
            "timestamp": record.since,
            "url": format!("https://{GHOSTS}{}.{account}/replay", track.uid),
        }))
    };
    Some(query.get("accountIdList").split(',').take(MOST).filter_map(record).collect())
}

fn live(server: &Server, account: &str, path: &str, query: &Query) -> Option<Value> {
    let parts: Vec<&str> = path.split('/').collect();
    if is_nadeos(&parts)
        && let Some(nadeo) = &server.nadeo
        && let Some(list) = nadeo.list(&format!("{LIVE}{path}?{}", query.text))
    {
        let own = matches!(parts[..], ["token", "club", ..])
            .then(|| clubs::answer(server, account, &parts[2..], query));
        return Some(with_own(list, own.flatten()));
    }
    Some(match parts[..] {
        ["campaign", "official"] => campaigns(server, Kind::Season, query),
        ["campaign", "learn"] => campaigns(server, Kind::Learn, query),
        ["token", "club", ref rest @ ..] => clubs::answer(server, account, rest, query)?,
        ["token", "campaign", "month"] => {
            days::months(server, &query.text, query.number("offset").unwrap_or(0), now())
        }
        ["token", "channel", room] => rooms::channel(server, room)?,
        ["token", "channel", room, "grid"] => rooms::schedule(server, room)?,
        ["campaign", _] => json!({ "itemCount": 0, "campaignList": [] }),
        ["token", "map", "get-multiple"] => {
            let uids = query.get("mapUidList");
            // Somebody plays a single one, and only looks at many.
            if !uids.contains(',') {
                server.track(uids);
            }
            let uids: Vec<&str> = uids.split(',').filter(|uid| is_uid(uid)).take(MOST).collect();
            let unknown: Vec<&str> =
                uids.iter().copied().filter(|uid| server.tracks.get(uid).is_none()).collect();
            let nadeo = server.nadeo.as_ref();
            let others = nadeo.map(|nadeo| nadeo.describe(&unknown)).unwrap_or_default();
            let describe = |uid: &&str| {
                server.tracks.get(uid).map(|track| track.describe()).or_else(|| others.get(*uid).cloned())
            };
            let maps: Vec<Value> = uids.iter().filter_map(describe).collect();
            json!({ "itemCount": maps.len(), "mapList": maps })
        }
        ["token", "map", "favorite"] => json!({ "itemCount": 0, "mapList": [] }),
        ["token", "map", uid] => server.track(uid)?.describe(),
        ["token", "leaderboard", "trophy"] => {
            json!({ "accountId": account, "countPoint": 0, "echelon": 0, "zones": [] })
        }
        ["token", "leaderboard", "group", ref rest @ ..] => ranking(server, account, rest, query)?,
        _ => return None,
    })
}

/// Answer a question about events. Those of Nadeo can only be looked at.
fn meet(server: &Server, account: &str, address: &str, path: &str, query: &Query) -> Option<Value> {
    let parts: Vec<&str> = path.split('/').collect();
    let own = events::answer(server, account, &parts, query);
    own.or_else(|| {
        let nadeo = server.nadeo.as_ref().filter(|_| is_nadeos(&parts))?;
        nadeo.list(&format!("{address}?{}", query.text))
    })
}

fn of_kind(server: &Server, kind: Kind) -> impl Iterator<Item = (usize, &Campaign)> {
    server.tracks.campaigns.iter().enumerate().filter(move |(_, campaign)| campaign.kind == kind)
}

/// Whether it is about what Nadeo offers to everybody. Which clubs and events the owner of the account
/// is in is nobody else's business.
fn is_nadeos(parts: &[&str]) -> bool {
    match *parts {
        ["token", "club", "mine"] | ["token", "club", "player" | "player-vip", ..] => false,
        ["token", "campaign", "month"] | ["token", "club", _, "member", _] => false,
        ["token", "club", club, ..] => !clubs::is_own(club),
        ["campaign", _] | ["token", "campaign", ..] | ["token", "club"] => true,
        ["token", "splashscreen", ..] => true,
        ["competitions" | "challenges" | "rounds" | "matches", ..] => true,
        ["matchmaking", _, "division", ..] => true,
        _ => false,
    }
}

/// Put what the server has itself in front of a list of Nadeo's.
fn with_own(mut list: Value, own: Option<Value>) -> Value {
    const LISTS: [&str; 4] = ["clubList", "clubRoomList", "clubCampaignList", "clubCompetitionList"];
    let mut own = own.unwrap_or_default();
    for name in LISTS {
        let [own, others] =
            [&mut own, &mut list].map(|list| list.get_mut(name).and_then(Value::as_array_mut));
        if let (Some(own), Some(others)) = (own, others) {
            others.splice(0..0, own.drain(..));
        }
    }
    list
}

fn campaigns(server: &Server, kind: Kind, query: &Query) -> Value {
    let known: Vec<Value> =
        of_kind(server, kind).map(|(number, campaign)| campaign.describe(number)).collect();
    json!({ "itemCount": known.len(), "campaignList": query.part(known) })
}

fn ranking(server: &Server, account: &str, parts: &[&str], query: &Query) -> Option<Value> {
    let zone = server.store.player(account)?.zone;
    let zones = || zones(&zone).filter(|zone| *zone == WORLD || !is_true(query.get("onlyWorld")));
    // The time of a run that is still on its way.
    let coming = |name: &str| query.number(name).filter(|&time| time > 0).map(|time| (account, time as u32));
    let on_track = |group: &str, uid: &str, time: Option<(&str, u32)>| {
        let own = |rank: &Rank| rank.account == account;
        let score =
            server.store.ranking(uid, WORLD, time).iter().find(|rank| own(rank)).map(|rank| rank.record.time);
        let place = |zone: &str| {
            let ranks = server.store.ranking(uid, zone, time);
            place_in(zone, ranks.iter().position(own), ranks.len())
        };
        json!({ "groupUid": group, "mapUid": uid, "score": score.unwrap_or(0), "zones": zones().map(place).collect::<Vec<_>>() })
    };
    let tops =
        |group: &str, uid: &str, part: &dyn Fn(Vec<Value>) -> Vec<Value>, time: Option<(&str, u32)>| {
            let top = |zone: &str| {
                let ranks = server.store.ranking(uid, zone, time);
                let ranks = ranks.iter().enumerate().map(|(at, rank)| describe(at, rank)).collect();
                json!({ "zoneId": id_of(zone), "zoneName": last(zone), "top": part(ranks) })
            };
            json!({ "groupUid": group, "mapUid": uid, "tops": zones().map(top).collect::<Vec<_>>() })
        };
    Some(match *parts {
        [group] => {
            let tracks = tracks_of(server, group);
            let points = |zone: &str| points(server, &tracks, zone);
            let own = points(WORLD).into_iter().find(|(other, ..)| other == account);
            let place = |zone: &str| {
                let points = points(zone);
                place_in(zone, points.iter().position(|(other, ..)| other == account), points.len())
            };
            json!({
                "groupUid": group,
                "sp": own.map_or(0, |(_, _, points)| points).to_string(),
                "zones": zones().map(place).collect::<Vec<_>>(),
            })
        }
        [group, "top"] => {
            let tracks = tracks_of(server, group);
            let top = |zone: &str| {
                let ranks = points(server, &tracks, zone).into_iter().enumerate();
                let ranks = ranks.map(|(at, (account, home, points))| {
                    json!({
                        "accountId": account,
                        "zoneId": id_of(&home),
                        "zoneName": last(&home),
                        "position": at + 1,
                        "sp": points.to_string(),
                    })
                });
                json!({ "zoneId": id_of(zone), "zoneName": last(zone), "top": query.part(ranks.collect()) })
            };
            json!({ "groupUid": group, "tops": zones().map(top).collect::<Vec<_>>() })
        }
        [group, "club", club] => {
            let points = if clubs::is_own(club) {
                points(server, &tracks_of(server, group), WORLD)
            } else {
                Vec::new()
            };
            let place = points.iter().position(|(other, ..)| other == account);
            let sp = place.map_or(0, |place| points[place].2).to_string();
            json!({ "groupUid": group, "clubId": number(club), "sp": sp, "position": position(place) })
        }
        [group, "club", club, "top"] => {
            // The members of other clubs aren't known, but everybody here is in the own one.
            let mut all = if clubs::is_own(club) {
                ranking(server, account, &[group, "top"], query)?
            } else {
                json!({})
            };
            let top = all["tops"][0]["top"].take();
            let length = top.as_array().map_or(0, Vec::len);
            json!({ "groupUid": group, "clubId": number(club), "length": length, "top": if top.is_null() { json!([]) } else { top } })
        }
        [group, "map", "club", club] => {
            let place =
                |uid: &String| Some((uid.clone(), in_club(server, account, [group, uid, club], None)));
            let uids = tracks_of(server, group);
            let driven = uids.iter().filter(|uid| server.store.record(uid, account).is_some());
            Value::Object(driven.filter_map(place).collect())
        }
        [group, "map"] => {
            let uids = tracks_of(server, group).into_iter();
            let time = |uid: &str| coming(&format!("scores[{uid}]"));
            let driven =
                uids.filter(|uid| time(uid).is_some() || server.store.record(uid, account).is_some());
            Value::Object(
                driven.map(|uid| (uid.clone(), on_track(group, &uid, time(&uid)))).collect::<Map<_, _>>(),
            )
        }
        [group, "map", uid] => on_track(group, uid, coming("score")),
        [group, "map", uid, "top"] => tops(group, uid, &|ranks| query.part(ranks), None),
        [group, "map", uid, "surround", before, after] => {
            let [before, after]: [usize; 2] = [before.parse().ok()?, after.parse().ok()?];
            let around = |ranks: Vec<Value>| match ranks.iter().position(|rank| rank["accountId"] == account)
            {
                Some(own) => {
                    let first = own.saturating_sub(before.min(MOST));
                    ranks.into_iter().take(own + after.min(MOST) + 1).skip(first).collect()
                }
                None => Vec::new(),
            };
            tops(group, uid, &around, coming("score"))
        }
        [group, "map", uid, "club", club] => in_club(server, account, [group, uid, club], coming("score")),
        [group, "map", uid, "club", club, ref part @ ..] => {
            let mut all = match clubs::is_own(club) {
                true => ranking(server, account, &[&[group, "map", uid], part].concat(), query)?,
                false => json!({ "tops": [{ "top": [] }] }),
            };
            json!({
                "groupUid": group,
                "mapUid": uid,
                "clubId": number(club),
                "length": if clubs::is_own(club) { server.store.ranking(uid, WORLD, None).len() } else { 0 },
                "top": all["tops"][0]["top"].take(),
            })
        }
        [group, "map", uid, "medals"] => json!({ "groupUid": group, "mapUid": uid, "medals": [] }),
        [group, "map", uid, "level"] => json!({ "groupUid": group, "mapUid": uid, "levels": [] }),
        _ => return None,
    })
}

/// Somebody's place on a track among the members of a club.
fn in_club(
    server: &Server,
    account: &str,
    [group, uid, club]: [&str; 3],
    coming: Option<(&str, u32)>,
) -> Value {
    let ranks = if clubs::is_own(club) { server.store.ranking(uid, WORLD, coming) } else { Vec::new() };
    let place = ranks.iter().position(|rank| rank.account == account);
    json!({
        "groupUid": group,
        "mapUid": uid,
        "clubId": number(club),
        "score": place.map_or(0, |place| ranks[place].record.time),
        "position": position(place),
    })
}

/// The number of a place, where 0 is none.
fn position(at: Option<usize>) -> usize {
    at.map_or(0, |at| at + 1)
}

fn number(text: &str) -> i32 {
    text.parse().unwrap_or_default()
}

fn is_true(text: &str) -> bool {
    matches!(text, "true" | "1" | "True")
}

/// The tracks of a campaign.
fn tracks_of(server: &Server, group: &str) -> Vec<String> {
    let own = server.tracks.campaigns.iter().find(|campaign| campaign.id == group);
    let own = own.map(|campaign| campaign.tracks.clone());
    let own = own.or_else(|| days::track_of(server, group).map(|track| vec![track]));
    own.or_else(|| server.nadeo.as_ref()?.campaign(group)).unwrap_or_default()
}

/// Everybody of a zone with their zone and points in a campaign, best first. A track gives
/// a point for driving it, and one for everybody in the world who is slower.
fn points(server: &Server, tracks: &[String], zone: &str) -> Vec<(String, String, usize)> {
    let mut points: Vec<(String, String, usize)> = Vec::new();
    for uid in tracks {
        let ranks = server.store.ranking(uid, WORLD, None);
        let count = ranks.len();
        for (at, rank) in ranks.into_iter().enumerate() {
            match points.iter_mut().find(|(account, ..)| *account == rank.account) {
                Some((.., points)) => *points += count - at,
                None => points.push((rank.account, rank.zone, count - at)),
            }
        }
    }
    points.retain(|(_, home, _)| zones(home).any(|outer| outer == zone));
    points.sort_by_key(|(.., points)| std::cmp::Reverse(*points));
    points
}

fn describe(at: usize, rank: &Rank) -> Value {
    json!({
        "accountId": rank.account,
        "zoneId": id_of(&rank.zone),
        "zoneName": last(&rank.zone),
        "position": at + 1,
        "score": rank.record.time,
        "timestamp": rank.record.since,
    })
}

fn place_in(zone: &str, at: Option<usize>, length: usize) -> Value {
    json!({
        "zoneId": id_of(zone),
        "zoneName": last(zone),
        "ranking": { "position": position(at), "length": length },
    })
}

/// `World|Asia|Japan` is in `World`, in `World|Asia` and in itself.
fn zones(zone: &str) -> impl Iterator<Item = &str> {
    zone.match_indices('|').map(|(end, _)| &zone[..end]).chain([zone])
}

pub fn last(zone: &str) -> &str {
    zone.rsplit('|').next().unwrap_or(zone)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn questions_are_taken_apart() {
        let query = Query::parse("mapUidList=a%2Cb&length=2&offset=1&scores[a]=5&onlyWorld=true");
        assert_eq!(query.get("mapUidList"), "a,b");
        assert_eq!(query.number("scores[a]"), Some(5));
        assert_eq!(query.part(vec![1, 2, 3, 4]), [2, 3]);
        assert_eq!(Query::parse("").part(vec![1]), [1]);
        assert_eq!(Query::parse("length=99999999").part(vec![0; 500]).len(), MOST);
    }

    #[test]
    fn zones_are_inside_of_each_other() {
        assert_eq!(
            zones("World|Asia|Japan").collect::<Vec<_>>(),
            ["World", "World|Asia", "World|Asia|Japan"]
        );
        assert_eq!(zones("World").collect::<Vec<_>>(), ["World"]);
        assert_eq!(last("World|Asia|Japan"), "Japan");
    }
}
