//! What the pages of events ask about the cups of this server.

use serde_json::{Value, json};

use super::answers::{Query, last};
use super::cups::Cup;
use super::rooms::DAILY;
use super::tracks::now;
use super::{Server, clubs};

/// How long before a cup its room can be joined for it.
const DOORS_OPEN: u64 = 15 * 60;

/// Answer what comes after `meet.trackmania.nadeo.club/api/` in an address.
pub fn answer(server: &Server, account: &str, parts: &[&str], query: &Query) -> Option<Value> {
    let cup = |id: &str| {
        let id: usize = id.parse().ok()?;
        clubs::cups(server).into_iter().find(|cup| cup.id() == id)
    };
    Some(match *parts {
        ["me", "competitions", ref rest @ ..] => {
            let cups = clubs::cups(server).into_iter();
            // Only the page of those that are on asks for `current`.
            let cups = cups.filter(|cup| rest.is_empty() || !cup.is_over());
            let cups = cups.filter(|cup| query.is_wanted(&cup.name()));
            let cups: Vec<Value> = cups.map(|cup| clubs::event(&cup)).collect();
            json!({ "clubCompetitionsCount": cups.len(), "clubCompetitions": query.part(cups) })
        }
        ["me", "matches"] => json!({ "matches": [] }),
        ["competitions", "activityId", id] => details(server, account, &cup(id)?),
        ["competitions", id, "leaderboard"] => {
            query.part(places(server, &cup(id)?, "participant", |_| true)).into()
        }
        ["competitions", id, "leaderboard", "participants"] => {
            let wanted = query.all("participants");
            let places = places(server, &cup(id)?, "participant", |account| wanted.contains(&account));
            json!({ "competitionId": cup(id)?.id(), "zone": "", "results": places })
        }
        ["competitions", id, "participants", _, "matches"] => cup(id).map(|_| json!([]))?,
        ["competitions", id, "rounds"] => json!([round(&cup(id)?)]),
        ["challenges", id] => {
            let cup = cup(id)?;
            let status = if cup.is_over() { "COMPLETED" } else { "INIT" };
            json!({
                "id": cup.id(),
                "name": cup.name(),
                "startDate": cup.start.to_string(),
                "endDate": cup.end().to_string(),
                "status": status,
            })
        }
        ["challenges", id, "leaderboard"] => {
            let cup = cup(id)?;
            standings(&cup, query.part(places(server, &cup, "player", |_| true)))
        }
        ["challenges", id, "leaderboard", "players"] => {
            let (cup, wanted) = (cup(id)?, query.all("players"));
            standings(&cup, places(server, &cup, "player", |account| wanted.contains(&account)))
        }
        _ => return None,
    })
}

fn standings(cup: &Cup, places: Vec<Value>) -> Value {
    json!({
        "challengeId": cup.id(),
        "cardinal": cup.ranking().len(),
        "scoreUnit": "time",
        "results": places,
    })
}

/// The places of some players, who are called `name` in the answer.
fn places(server: &Server, cup: &Cup, name: &str, is_wanted: impl Fn(&str) -> bool) -> Vec<Value> {
    let ranking = cup.ranking().into_iter().enumerate();
    let wanted = ranking.filter(|(_, (account, _))| is_wanted(account));
    let place = |(at, (account, time)): (usize, (String, u32))| {
        let zone = server.store.player(&account).map(|player| last(&player.zone).to_owned());
        json!({ name: account, "score": time, "rank": at + 1, "zone": zone.unwrap_or_default() })
    };
    wanted.map(place).collect()
}

/// The ten minutes of a cup, and how to join them.
fn qualification(cup: &Cup) -> Value {
    let is_open = (cup.start - DOORS_OPEN..cup.end()).contains(&now());
    let servers = match is_open {
        true => json!([{ "position": 0, "joinLink": format!("#join={DAILY}") }]),
        false => json!([]),
    };
    json!({
        "id": cup.id(),
        "name": cup.name(),
        "startDate": cup.start.to_string(),
        "endDate": cup.end().to_string(),
        "isCompleted": cup.is_over(),
        "servers": servers,
    })
}

fn round(cup: &Cup) -> Value {
    json!({
        "id": 0,
        "name": cup.name(),
        "position": 0,
        "status": if cup.is_over() { "COMPLETED" } else { "PENDING" },
        "startDate": cup.start.to_string(),
        "endDate": cup.end().to_string(),
        "nbMatches": 0,
        "qualifierChallenge": qualification(cup),
    })
}

fn details(server: &Server, account: &str, cup: &Cup) -> Value {
    let track = server.tracks.get(&cup.track).and_then(|track| track.header.name.clone());
    let track = track.map(|name| format!(" on {name}")).unwrap_or_default();
    let mut event = clubs::event(cup);
    event["externalRegistrationUrl"] = json!("");
    event["competition"] = json!({
        "id": cup.id(),
        "leaderboardId": cup.id(),
        "name": cup.name(),
        "description": format!("Ten minutes{track}, and the fastest wins. There are no knockout rounds."),
        "registrationStart": "",
        "registrationEnd": "",
        "startDate": cup.start.to_string(),
        "endDate": cup.end().to_string(),
        "rulesUrl": "",
        "logoUrl": "",
        "nbPlayers": cup.ranking().len(),
        "liveId": "",
        "matchesGenerationDate": "",
    });
    json!({
        "clubCompetition": event,
        "rounds": [round(cup)],
        // Everybody may take part without asking before.
        "participant": { "participant": account },
        "currentMatchLiveId": "",
        "currentQualifierChallenge": if cup.is_over() { json!({}) } else { qualification(cup) },
        "isRegistrationOngoing": false,
    })
}
