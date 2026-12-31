//! What scripts ask the managers of the game for. Most of it takes a while and is a task.

use std::rc::Rc;

use anyhow::Result;
use gearbox_maniascript::{Object, Symbol, Value, json};
use gearbox_platform::sites;

use crate::world::{Wish, World};
use crate::{Answer, Content, Folder, Question};

/// What a request answers that would change something.
const REFUSED: i32 = 403;
/// The title's functions that the program does something for.
const TITLE_WISHES: [&str; 14] = [
    "PlayMap",
    "PlayMapList",
    "PlaySplitScreen",
    "PlayAgainstReplay",
    "JoinServer",
    "EditMap",
    "EditNewMap",
    "EditNewMapFromBaseMap",
    "EditReplay",
    "EditGhosts",
    "EditSkins",
    "CreateServer",
    "PlayMultiOnSameScreen",
    "DiscoverLocalServers",
];

fn text(arguments: &[Value], at: usize) -> Rc<str> {
    arguments.get(at).map(Value::text).unwrap_or_default()
}

/// A request that has this status already, or 0 while its answer is on the way.
fn new_request(world: &mut World, address: &str, status: i32) -> Value {
    world.record(
        "CHttpRequest",
        [
            ("Url", address.into()),
            ("Result", "".into()),
            ("StatusCode", Value::Integer(status)),
            ("IsCompleted", Value::Bool(status != 0)),
        ],
    )
}

pub fn call(world: &mut World, object: Object, name: &str, arguments: &[Value]) -> Result<Value> {
    let class = object.class.as_str();
    match (class, name) {
        ("CHttpManager", "CreateGet") => {
            let address = text(arguments, 0);
            let request = new_request(world, &address, 0);
            let id = request.object().map_or(0, |request| request.id);
            match address.strip_prefix("file://") {
                Some(path) => {
                    let answer = match world.outside.file(path) {
                        Some(bytes) => {
                            Answer { status: 200, body: String::from_utf8_lossy(&bytes).into_owned() }
                        }
                        None => Answer { status: 404, body: String::new() },
                    };
                    answered(world, id, answer);
                }
                None => ask(world, id, Question::Address(address.to_string())),
            }
            Ok(request)
        }
        // The only exception: a server of the user's own lets them into its rooms, and keeps their club tag.
        ("CHttpManager", "CreatePost") if sites::is_order(&text(arguments, 0)) => {
            let address = text(arguments, 0);
            let request = new_request(world, &address, 0);
            let id = request.object().map_or(0, |request| request.id);
            ask(world, id, Question::Order(address.to_string()));
            Ok(request)
        }
        // Nothing of the account is ever changed: whatever isn't only read fails here.
        ("CHttpManager", "CreatePost" | "CreatePostFile" | "CreatePut" | "CreateDelete" | "CreatePatch") => {
            world.miss(format!("CHttpManager.{name}({})", text(arguments, 0)));
            Ok(new_request(world, &text(arguments, 0), REFUSED))
        }
        ("CHttpManager", "IsValidUrl") => {
            let address = text(arguments, 0);
            let starts = ["http://", "https://", "file://"];
            Ok(Value::Bool(starts.iter().any(|start| address.starts_with(start))))
        }
        ("CHttpManager", "Destroy") | (_, "TaskResult_Release") => {
            let id = match arguments.first() {
                Some(Value::Object(object)) => object.id,
                Some(Value::Ident(id)) => *id,
                _ => 0,
            };
            world.records.remove(&id);
            Ok(Value::Null)
        }
        ("CUserV2Manager", "RetrieveDisplayName") => {
            let ids = arguments.last().map(Value::items).unwrap_or_default();
            let task = new_task(world, "CTaskResult_GetDisplayNameResult");
            let ids = ids.iter().map(|id| id.text().to_string()).collect();
            ask(world, task.object().map_or(0, |task| task.id), Question::Names(ids));
            Ok(task)
        }
        ("CUserV2Manager", "FindDisplayName") => {
            Ok(world.outside.known_name(&text(arguments, 0)).unwrap_or_default().into())
        }
        ("CTaskResult_GetDisplayNameResult", "GetDisplayName") => {
            let known = world.field(object.id, "Names").get(&Value::Text(text(arguments, 0))).cloned();
            Ok(known.unwrap_or("".into()))
        }
        ("CUserV2Manager", "Tag_GetClubTagList") => {
            let ids = arguments.last().map(Value::items).unwrap_or_default();
            let ids = ids.iter().map(|id| id.text().to_string()).collect();
            let task = new_task(world, "CTaskResult_ClubTagList");
            ask(world, task.object().map_or(0, |task| task.id), Question::Tags(ids));
            Ok(task)
        }
        ("CTaskResult_ClubTagList", "GetClubTag") => {
            let known = world.field(object.id, "Tags").get(&Value::Text(text(arguments, 0))).cloned();
            Ok(known.unwrap_or("".into()))
        }
        // Who keeps the tag hears of it by an order of its own.
        ("CUserV2Manager", "Tag_SetClubTag") => {
            let tag = text(arguments, 1);
            world.outside.wear_club_tag(&tag);
            for user in ["LocalUser", "MainUser"] {
                world.set_manager(user, &[("ClubTag", (&*tag).into())]);
            }
            let task = new_task(world, "CTaskResult");
            finish(world, task.object().map_or(0, |task| task.id), true);
            Ok(task)
        }
        ("CDataFileMgr", "Map_NadeoServices_GetListFromUid") => {
            let ids = arguments.last().map(Value::items).unwrap_or_default();
            let ids = ids.iter().map(|id| id.text().to_string()).collect();
            let task = new_task(world, "CTaskResult_NSMapList");
            ask(world, task.object().map_or(0, |task| task.id), Question::Maps(ids));
            Ok(task)
        }
        ("CScoreMgr", "Map_GetPlayerListRecordList") => {
            let accounts = arguments.get(1).map(Value::items).unwrap_or_default();
            let season = text(arguments, 4).to_string();
            let task = new_task(world, "CTaskResult_MapRecordList");
            let question = Question::Records {
                accounts: accounts.iter().map(|account| account.text().to_string()).collect(),
                track: text(arguments, 2).to_string(),
                season: Some(season).filter(|season| !season.is_empty() && *text(arguments, 3) == *"Season"),
                mode: text(arguments, 5).to_string(),
            };
            ask(world, task.object().map_or(0, |task| task.id), question);
            Ok(task)
        }
        ("CDataFileMgr", "Map_NadeoServices_GetFromUid") => {
            let task = new_task(world, "CTaskResult_NSMap");
            let id = arguments.last().map(|id| id.text().to_string()).unwrap_or_default();
            ask(world, task.object().map_or(0, |task| task.id), Question::Maps(vec![id]));
            Ok(task)
        }
        ("CDataFileMgr", "Map_GetFilteredGameList" | "Replay_GetFilteredGameList") => {
            let (content, class) = match name.starts_with("Map") {
                true => (Content::Tracks, "CTaskResult_MapList"),
                false => (Content::Replays, "CTaskResult_ReplayList"),
            };
            let is = |at: usize| arguments.get(at).is_some_and(Value::is_true);
            let path = text(arguments, 1).to_string();
            let folder = Folder { content, path, is_flat: is(2), is_by_name: is(3), is_ascending: is(4) };
            let task = new_task(world, class);
            ask(world, task.object().map_or(0, |task| task.id), Question::Folder(folder));
            Ok(task)
        }
        ("CTitleControl", _) if TITLE_WISHES.contains(&name) => {
            let name = TITLE_WISHES.into_iter().find(|known| *known == name).unwrap_or_default();
            world.wishes.push(Wish::Title(name, arguments.to_vec()));
            Ok(Value::Null)
        }
        ("CTrackingMgr", _) => Ok(Value::Null),
        // The real key never gets to a script. Whoever answers the questions adds it.
        ("CManiaPlanet", "Authentication_GetToken_v2") => {
            let task = new_task(world, "CTaskResult_String");
            if let Some(task) = task.object() {
                finish(world, task.id, true);
                world.set_field(task.id, "Value", "none".into());
            }
            Ok(task)
        }
        _ if crate::game::is_known(class, name) => crate::game::call(world, object, name, arguments),
        ("CUserV2Manager", "ConnectUser") => {
            // The last value says that playing without the internet is fine.
            let is_fine = world.outside.is_online() || arguments.get(2).is_some_and(Value::is_true);
            let task = new_task(world, "CTaskResult_Connect");
            finish(world, task.object().map_or(0, |task| task.id), is_fine);
            Ok(task)
        }
        // The records are known without loading them first.
        ("CScoreMgr", "Season_LoadScore" | "Season_LoadScoreList" | "Map_LoadPBScoreList") => {
            let task = new_task(world, "CTaskResult");
            finish(world, task.object().map_or(0, |task| task.id), true);
            Ok(task)
        }
        ("CPrivilegeMgr", _) => {
            let task = new_task(world, "CTaskResult");
            if let Some(task) = task.object() {
                finish(world, task.id, true);
                world.set_field(task.id, "HasPrivilege", Value::Bool(true));
            }
            Ok(task)
        }
        // A manager's function with a longer name takes a while. What nobody can do fails.
        (_, _) if class.ends_with("Mgr") || class.ends_with("Manager") => {
            world.miss(format!("{class}.{name}()"));
            let task = new_task(world, "CTaskResult");
            if let Some(task) = task.object() {
                finish(world, task.id, false);
            }
            Ok(task)
        }
        _ => Ok(world.miss(format!("{class}.{name}()"))),
    }
}

/// What a manager has that is worked out when a script looks.
pub fn get(world: &mut World, object: Object, name: &str) -> Option<Value> {
    match (object.class.as_str(), name) {
        ("CHttpManager", "Requests") => Some(world.records_of("CHttpRequest")),
        ("CVideo", "PlayLength") => {
            let address = world.field(object.id, "Url").text().to_string();
            Some(Value::Real(world.outside.video_seconds(&address)))
        }
        ("CVideoManager", "Videos") => Some(world.records_of("CVideo")),
        ("CAudioManager", "Sounds") => Some(world.records_of("CAudioSource")),
        ("CInputManager", _) if name.starts_with("TimeSinceLatest") => {
            let [mouse, keyboard, pad] = world.used.map(|time| world.now - time);
            Some(Value::Integer(match name {
                "TimeSinceLatestMouseActivity" => mouse,
                "TimeSinceLatestKeyboardActivity" => keyboard,
                "TimeSinceLatestPadActivity" => pad,
                "TimeSinceLatestActivity" => mouse.min(keyboard).min(pad),
                _ => i32::MAX,
            }))
        }
        // The last pad of the list is the one in use.
        ("CInputPad", "IdleDuration") => {
            let input = world.manager("Input").object()?;
            let pads = world.field(input.id, "Pads");
            let is_used = pads.items().last().and_then(Value::object).is_some_and(|pad| pad.id == object.id);
            Some(Value::Integer(if is_used { 0 } else { i32::MAX }))
        }
        ("CInputManager", "MousePos") => Some(Value::Vec2(world.pointer)),
        ("CInputManager", "PendingEvents") => Some(Value::list(Vec::new())),
        ("CHttpManager", "SlotsAvailable") => Some(Value::Integer(16)),
        (_, "TaskResults" | "MasterServer_MSTaskResults") => Some(world.records_of("CTaskResult")),
        _ => None,
    }
}

pub fn new_task(world: &mut World, class: &str) -> Value {
    world.record(
        class,
        [
            ("IsProcessing", Value::Bool(true)),
            ("HasSucceeded", Value::Bool(false)),
            ("HasFailed", Value::Bool(false)),
            ("IsCanceled", Value::Bool(false)),
            ("ErrorType", "".into()),
            ("ErrorCode", "".into()),
            ("ErrorDescription", "".into()),
        ],
    )
}

pub fn finish(world: &mut World, task: u32, has_succeeded: bool) {
    world.set_field(task, "IsProcessing", Value::Bool(false));
    world.set_field(task, "HasSucceeded", Value::Bool(has_succeeded));
    world.set_field(task, "HasFailed", Value::Bool(!has_succeeded));
}

fn ask(world: &mut World, record: u32, question: Question) {
    let ticket = world.outside.ask(question);
    world.requests.push((record, ticket));
}

/// Fill in what a request or a task was waiting for.
pub fn answered(world: &mut World, record: u32, answer: Answer) {
    let class = world.records.get(&record).map_or("", |record| record.class.as_str());
    let is_good = (200..300).contains(&answer.status);
    if class == "CHttpRequest" {
        world.set_field(record, "Result", answer.body.into());
        world.set_field(record, "StatusCode", Value::Integer(answer.status));
        world.set_field(record, "IsCompleted", Value::Bool(true));
        return;
    }
    finish(world, record, is_good);
    let Ok(body) = json::parse(&answer.body) else {
        return;
    };
    match class {
        "CTaskResult_GetDisplayNameResult" => world.set_field(record, "Names", json::from_json(&body)),
        "CTaskResult_ClubTagList" => world.set_field(record, "Tags", json::from_json(&body)),
        "CTaskResult_NSMapList" => {
            let maps = body.as_array().into_iter().flatten().map(|map| map_record(world, map)).collect();
            world.set_field(record, "MapList", Value::list(maps));
        }
        "CTaskResult_MapRecordList" => {
            let records = body.as_array().into_iter().flatten();
            let records = records.map(|record| player_record(world, record)).collect();
            world.set_field(record, "MapRecordList", Value::list(records));
        }
        "CTaskResult_NSMap" => match body.get(0) {
            Some(map) => {
                let map = map_record(world, map);
                world.set_field(record, "Map", map);
            }
            None => finish(world, record, false),
        },
        "CTaskResult_MapList" | "CTaskResult_ReplayList" => {
            let (name, make): (_, fn(&mut World, &serde_json::Value) -> Value) = match class {
                "CTaskResult_MapList" => ("MapInfos", map_file),
                _ => ("ReplayInfos", replay_file),
            };
            let files =
                body["files"].as_array().into_iter().flatten().map(|file| make(world, file)).collect();
            world.set_field(record, name, Value::list(files));
            world.set_field(record, "SubFolders", json::from_json(&body["folders"]));
            for (name, part) in [("Path", "path"), ("ParentPath", "above")] {
                world.set_field(record, name, json::from_json(&body[part]));
            }
        }
        _ => {}
    }
}

/// A track of the player's own files.
fn map_file(world: &mut World, map: &serde_json::Value) -> Value {
    let text = |name: &str| Value::from(map[name].as_str().unwrap_or_default());
    let number =
        |value: &serde_json::Value| value.as_i64().and_then(|time| time.try_into().ok()).unwrap_or(-1);
    let author = number(&map["authorTime"]);
    let medals = [0, 1, 2].map(|medal| number(&map["medals"][medal]));
    world.learn_medals(map["uid"].as_str(), [medals[2], medals[1], medals[0], author]);
    let fields = [
        ("MapUid", text("uid")),
        ("Name", text("name")),
        ("FileName", text("file")),
        ("MapType", text("kind")),
        ("MapStyle", "".into()),
        ("AuthorLogin", text("author")),
        ("AuthorNickName", text("authorName")),
        ("CollectionName", "Stadium".into()),
        ("TMObjective_AuthorTime", Value::Integer(author)),
        ("TMObjective_GoldTime", Value::Integer(medals[0])),
        ("TMObjective_SilverTime", Value::Integer(medals[1])),
        ("TMObjective_BronzeTime", Value::Integer(medals[2])),
        ("TMObjective_NbClones", Value::Integer(0)),
        ("IsPlayable", Value::Bool(true)),
        ("CreatedWithSimpleEditor", Value::Bool(false)),
        ("CreatedWithGamepadEditor", Value::Bool(false)),
    ];
    world.record("CMapInfo", fields)
}

/// The campaigns that come with the game, all in one as scripts look for tracks by their ids.
pub fn campaign(world: &mut World) -> Value {
    let Some(tracks) = world.outside.campaign_tracks() else { return Value::Null };
    let tracks = json::parse(&tracks).unwrap_or_default();
    let tracks = tracks.as_array().into_iter().flatten().map(|track| map_file(world, track)).collect();
    let group = world.record("CMapGroup", [("MapInfos", Value::list(tracks))]);
    world.record("CCampaign", [("MapGroups", Value::list(vec![group]))])
}

fn replay_file(world: &mut World, replay: &serde_json::Value) -> Value {
    let text = |name: &str| Value::from(replay[name].as_str().unwrap_or_default());
    let fields =
        [("MapUid", text("uid")), ("Name", text("name")), ("FileName", text("file")), ("Path", text("file"))];
    world.record("CReplayInfo", fields)
}

/// A map as the services describe it, with the names that scripts know it by.
/// Somebody's record on a track.
fn player_record(world: &mut World, record: &serde_json::Value) -> Value {
    let text = |name: &str| Value::Text(record[name].as_str().unwrap_or_default().into());
    let score = |name: &str| {
        let score = record["recordScore"][name].as_i64().and_then(|score| i32::try_from(score).ok());
        Value::Integer(score.unwrap_or(-1))
    };
    let fields = [
        ("AccountId", text("accountId")),
        ("WebServicesUserId", text("accountId")),
        ("FileName", text("filename")),
        ("ReplayUrl", text("url")),
        ("Time", score("time")),
        ("Score", score("score")),
        ("RespawnCount", score("respawnCount")),
        ("Medal", Value::Integer(record["medal"].as_i64().unwrap_or_default() as i32)),
    ];
    world.record("CMapRecord", fields)
}

fn map_record(world: &mut World, map: &serde_json::Value) -> Value {
    let text = |name: &str| Value::from(map[name].as_str().unwrap_or_default());
    let time = |name: &str| Value::Integer(map[name].as_i64().unwrap_or(-1) as i32);
    let medals =
        ["bronzeTime", "silverTime", "goldTime", "authorTime"].map(|name| map[name].as_i64().unwrap_or(-1));
    world.learn_medals(map["uid"].as_str(), medals.map(|time| time as i32));
    let stamp = map["uploadTimestamp"].as_i64().unwrap_or_default().to_string();
    let fields = [
        ("Uid", text("uid")),
        ("Name", text("name")),
        ("AuthorAccountId", text("author")),
        ("AuthorWebServicesUserId", text("author")),
        ("SubmitterAccountId", text("submitter")),
        ("SubmitterWebServicesUserId", text("submitter")),
        ("AuthorDisplayName", "".into()),
        ("CollectionName", "Stadium".into()),
        ("AuthorScore", time("authorTime")),
        ("GoldScore", time("goldTime")),
        ("SilverScore", time("silverTime")),
        ("BronzeScore", time("bronzeTime")),
        ("FileUrl", text("downloadUrl")),
        ("ThumbnailUrl", text("thumbnailUrl")),
        ("Type", text("mapType")),
        ("MapType", text("mapType")),
        ("Style", text("mapStyle")),
        ("MapStyle", text("mapStyle")),
        ("IsPlayable", Value::Bool(true)),
        ("HasClones", Value::Bool(false)),
        ("AuthorIsFirstPartyDisplayName", Value::Bool(false)),
        ("CreatedWithSimpleEditor", Value::Bool(false)),
        ("CreatedWithGamepadEditor", Value::Bool(false)),
        ("TimeStamp", stamp.into()),
    ];
    let made = world.record("CNadeoServicesMap", fields);
    if let Some(object) = made.object() {
        world.set_field(object.id, "Id", text("mapId"));
        if let Some(record) = world.records.get_mut(&object.id) {
            record.fields.insert(Symbol::new("Id"), text("mapId"));
        }
    }
    made
}
