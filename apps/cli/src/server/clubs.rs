//! The club that everybody on the server is in, with its campaigns, rooms and cups.

use anyhow::{Result, ensure};
use serde_json::{Value, json};

use super::answers::Query;
use super::cups::{self, Cup};
use super::rooms::{self, Rooms};
use super::tracks::{Campaign, Kind, now};
use super::{Server, days};

/// Its number, which no other club has.
const CLUB: usize = 999_999_999;
/// The game's scripts cut off what is longer, colors included.
const LONGEST_TAG: usize = 64;
/// One of the looks that the game has for clubs.
const THEME: &str = "racing";
/// The room of the day's track has this number, and those of the campaigns the ones after it.
const FIRST_ROOM: usize = 1000;

/// What the owner of the server calls it.
pub struct Club {
    pub name: String,
    pub tag: String,
}

impl Default for Club {
    fn default() -> Self {
        Self { name: "This server".into(), tag: "HERE".into() }
    }
}

/// A tag that the game can show.
pub fn tag(text: &str) -> Result<String> {
    let text = text.trim();
    ensure!(
        (1..=LONGEST_TAG).contains(&text.chars().count()) && !text.contains(char::is_control),
        "a tag needs 1 to {LONGEST_TAG} letters"
    );
    Ok(text.into())
}

/// The script's request to wear the tag of a club, or to take it off again.
pub fn toggle_tag(server: &Server, account: &str, address: &str) -> Option<Value> {
    let club = address.strip_prefix("club/")?.strip_suffix("/tag")?;
    if !is_own(club) {
        return None;
    }
    if let Err(error) = server.store.toggle_tag(account) {
        eprintln!("keeping a club tag: {error:#}");
        return None;
    }
    about(server, account)
}

/// Which clubs matter to a player.
fn about(server: &Server, account: &str) -> Option<Value> {
    let player = server.store.player(account)?;
    let club = if player.wears_tag { CLUB } else { 0 };
    Some(json!({
        "accountId": account,
        "pinnedClub": CLUB,
        "tagClubId": club,
        "tag": server.tag_of(&player),
    }))
}

pub fn is_own(club: &str) -> bool {
    club.parse() == Ok(CLUB)
}

/// Answer what comes after `token/club/` in an address.
pub fn answer(server: &Server, account: &str, parts: &[&str], query: &Query) -> Option<Value> {
    Some(match *parts {
        [] => clubs(server, query),
        ["mine"] => clubs(server, query),
        ["player", "info"] => about(server, account)?,
        // Without a list, the records of a track that has none would count as an error.
        ["player-vip", "map", _] | [_, "vip", "map", _] => json!({ "accountIdList": [] }),
        ["activity-featured"] => json!([]),
        ["map-review"] => json!({ "clubMapReviewList": [], "maxPage": 0, "itemCount": 0 }),
        ["bucket", _, "all"] => json!({ "clubBucketList": [], "maxPage": 0, "itemCount": 0 }),
        ["campaign"] => campaigns(server, query),
        ["room"] => {
            let rooms = rooms(server).into_iter().filter(|(_, name, _)| query.is_wanted(name));
            let rooms = rooms.map(|(number, ..)| number).collect();
            let shown = query.part::<usize>(rooms).into_iter();
            let shown: Vec<Value> = shown.filter_map(|number| room(server, number)).collect();
            json!({ "itemCount": rooms_count(server, query), "maxPage": 1, "clubRoomList": shown })
        }
        ["competition"] => {
            let cups = cups(server).into_iter().filter(|cup| query.is_wanted(&cup.name()));
            let cups: Vec<Value> = cups.map(|cup| competition(server, &cup)).collect();
            json!({ "itemCount": cups.len(), "clubCompetitionList": query.part(cups) })
        }
        [club, ref rest @ ..] if is_own(club) => own(server, account, rest, query)?,
        _ => return None,
    })
}

fn own(server: &Server, account: &str, parts: &[&str], query: &Query) -> Option<Value> {
    Some(match *parts {
        [] => club(server),
        ["member"] => {
            let members: Vec<Value> = server.store.accounts().iter().map(|account| member(account)).collect();
            json!({ "itemCount": members.len(), "maxPage": 1, "clubMemberList": query.part(members) })
        }
        ["member", other] => {
            server.store.player(if other.is_empty() { account } else { other })?;
            let mut member = member(other);
            member["clubId"] = json!(CLUB);
            member
        }
        ["activity"] => {
            // Everything is active here.
            let all = if query.get("active") == "0" { Vec::new() } else { activities(server) };
            json!({ "itemCount": all.len(), "maxPage": 1, "activityList": query.part(all) })
        }
        ["folder"] => json!({ "itemCount": 0, "activityList": [] }),
        ["campaign"] => campaigns(server, query),
        // The room of the day's track has to have a campaign too, as those without one count as the weekly shorts.
        ["campaign", id] if id.parse() == Ok(FIRST_ROOM) => {
            let day = days::today(server)?;
            let only = Campaign {
                kind: Kind::Own,
                id: day.season,
                name: rooms::DAILY_NAME.into(),
                lasts: [day.start, day.end],
                tracks: vec![day.track],
            };
            campaign(server, FIRST_ROOM - 1, &only)
        }
        ["campaign", id] => {
            let number = id.parse::<usize>().ok()?.checked_sub(1)?;
            campaign(server, number, server.tracks.campaigns.get(number)?)
        }
        ["room", id] => room(server, id.parse().ok()?)?,
        _ => return None,
    })
}

fn clubs(server: &Server, query: &Query) -> Value {
    let is_shown = query.is_wanted(&server.club.name) && query.number("offset").unwrap_or(0) == 0;
    let clubs: Vec<Value> = is_shown.then(|| club(server)).into_iter().collect();
    json!({ "clubCount": clubs.len(), "maxPage": 1, "clubList": clubs })
}

fn club(server: &Server) -> Value {
    let count = server.store.accounts().len();
    let mut club = json!({
        "id": CLUB,
        "name": server.club.name,
        "tag": server.club.tag,
        "description": format!("Everybody who plays here is a member. That makes {count}."),
        "authorAccountId": "",
        "creationTimestamp": 0,
        "editionTimestamp": 0,
        "popularityLevel": 0,
        "state": "public",
        "verified": false,
        "logoUrl": "",
        "decalSponsor4x1Url": "",
    });
    for part in ["icon", "decal", "background", "vertical", "screen8x1", "screen16x1"] {
        club[format!("{part}Url")] = json!("");
        club[format!("{part}Theme")] = json!(THEME);
    }
    // Nothing could be read in front of that one.
    club["backgroundTheme"] = json!("");
    club
}

fn member(account: &str) -> Value {
    json!({ "accountId": account, "role": "Member", "creationTimestamp": 0, "vip": false })
}

fn activities(server: &Server) -> Vec<Value> {
    let own = server.tracks.campaigns.iter().enumerate().filter(|(_, campaign)| campaign.kind == Kind::Own);
    let campaigns = own.map(|(number, campaign)| (number + 1, campaign.name.clone(), "campaign", number + 1));
    let rooms =
        rooms(server).into_iter().map(|(number, name, _)| (number, name, "room", campaign_of(number)));
    let cups = cups(server).into_iter().map(|cup| (cup.id(), cup.name(), "competition", cup.id()));
    let all = rooms.chain(campaigns).chain(cups).enumerate();
    let describe = |(position, (id, name, kind, external)): (usize, (usize, String, &str, usize))| {
        json!({
            "id": id,
            "name": name,
            "activityType": kind,
            "externalId": external,
            "position": position,
            "public": true,
            "active": true,
            "mediaTheme": "",
            "mediaUrl": "",
            "password": false,
            "featured": false,
            "clubId": CLUB,
            "creatorAccountId": "",
            "latestEditorAccountId": "",
            "folderId": 0,
        })
    };
    all.map(describe).collect()
}

fn campaigns(server: &Server, query: &Query) -> Value {
    let own = server.tracks.campaigns.iter().enumerate();
    let own = own.filter(|(_, campaign)| campaign.kind == Kind::Own && query.is_wanted(&campaign.name));
    let own: Vec<Value> = own.map(|(number, own)| campaign(server, number, own)).collect();
    json!({ "itemCount": own.len(), "maxPage": 1, "clubCampaignList": query.part(own) })
}

fn campaign(server: &Server, number: usize, campaign: &Campaign) -> Value {
    let mut described = campaign.describe(number);
    if campaign.kind == Kind::Own {
        described["clubId"] = json!(CLUB);
    }
    json!({
        "clubId": CLUB,
        "clubName": server.club.name,
        "clubDecalUrl": "",
        "campaignId": number + 1,
        "activityId": number + 1,
        "publicationTimestamp": 0,
        "mediaUrl": "",
        "mediaTheme": "",
        "name": campaign.name,
        "campaign": described,
        "popularityLevel": 0,
        "trophies": false,
        "creatorAccountId": "",
        "latestEditorAccountId": "",
    })
}

/// The numbers of the club's rooms, their names, and what the server calls them.
fn rooms(server: &Server) -> Vec<(usize, String, String)> {
    let campaigns = server.tracks.campaigns.iter().enumerate();
    let campaigns =
        campaigns.filter(|(_, campaign)| campaign.kind != Kind::Learn).map(|(number, campaign)| {
            (FIRST_ROOM + 1 + number, campaign.name.clone(), rooms::of_campaign(number, campaign.kind))
        });
    let daily = (FIRST_ROOM, rooms::DAILY_NAME.to_owned(), rooms::DAILY.to_owned());
    [daily].into_iter().chain(campaigns).collect()
}

/// The campaign that a room plays.
fn campaign_of(room: usize) -> usize {
    if room == FIRST_ROOM { FIRST_ROOM } else { room - FIRST_ROOM }
}

fn rooms_count(server: &Server, query: &Query) -> usize {
    rooms(server).iter().filter(|(_, name, _)| query.is_wanted(name)).count()
}

/// What the server calls a room of the club.
pub fn room_of(server: &Server, number: usize) -> Option<String> {
    rooms(server).into_iter().find(|(known, ..)| *known == number).map(|(.., room)| room)
}

fn room(server: &Server, number: usize) -> Option<Value> {
    let (_, name, room) = rooms(server).into_iter().find(|(known, ..)| *known == number)?;
    let tracks = Rooms::tracks(server, &room);
    let (count, current) = server.rooms.visitors(&room);
    Some(json!({
        "id": number,
        "clubId": CLUB,
        "clubName": server.club.name,
        // The scripts then ask this server how to join, and don't look for one with this name.
        "nadeo": true,
        "campaignId": campaign_of(number),
        "playerServerLogin": "",
        "activityId": number,
        "mediaUrl": "",
        "mediaTheme": "",
        "name": name,
        "popularityLevel": 0,
        "creationTimestamp": 0,
        "password": false,
        "creatorAccountId": "",
        "latestEditorAccountId": "",
        "room": {
            "id": number,
            "name": name,
            "region": "",
            "serverAccountId": "",
            "maxPlayers": gearbox_lan::server::MOST_PLAYERS,
            "playerCount": count,
            "maps": tracks,
            "script": "TrackMania/TM_TimeAttack_Online.Script.txt",
            "scalable": false,
            "shufflePlaylist": false,
            "creationTimestamp": 0,
            "scriptSettings": {},
            "serverInfo": {
                "joinLink": "",
                "playerCount": count,
                "currentMapUid": current.unwrap_or_default(),
                "starting": false,
            },
        },
    }))
}

/// The cup that is on or comes next, then those of the past.
pub fn cups(server: &Server) -> Vec<Cup> {
    let past = server.cups.all();
    let next = days::today(server).and_then(|day| cups::next(&day, now()));
    let next = next.filter(|next| past.iter().all(|cup| cup.start != next.start));
    next.into_iter().chain(past).collect()
}

fn competition(server: &Server, cup: &Cup) -> Value {
    json!({
        "creatorAccountId": "",
        "competitionId": cup.id(),
        "mediaUrl": "",
        "id": cup.id(),
        "clubId": CLUB,
        "clubName": server.club.name,
        "name": cup.name(),
    })
}

/// The cup as the pages of events want to know it.
pub fn event(cup: &Cup) -> Value {
    json!({
        "creator": "",
        "activityId": cup.id(),
        "clubId": CLUB,
        "maxPlayers": gearbox_lan::server::MOST_PLAYERS,
        "type": "MANUAL",
        "name": cup.name(),
        "logoUrl": "",
        "verticalUrl": "",
        "competitionId": cup.id(),
    })
}
