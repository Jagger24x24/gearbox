//! The parts of the game that the menus look at: the player, the machine, the settings.

use anyhow::Result;
use gearbox_maniascript::{Object, Symbol, Value};

use crate::world::{Scene, SceneItem, Wish, World};
use crate::{Device, settings, tasks};

/// The permissions to buy more of the game start like this.
const BUYING: &str = "subscription_CanSubscribe";

/// Give every manager what the scripts read from it.
pub fn fill(world: &mut World) {
    let none = || Value::list(Vec::new());
    let utc_offset = (world.outside.clock_offset() / 60) as i32;
    let main_user = world.manager("MainUser");
    let local_user = world.manager("LocalUser");
    world.set_manager(
        "App",
        &[
            ("LocalUser", local_user.clone()),
            ("LayersDefaultManialinkVersion", Value::Integer(3)),
            ("LoadedTitle", world.manager("CurrentTitle")),
            ("VoiceChat", Value::Null),
            ("SystemUtcOffsetMinutes", Value::Integer(utc_offset)),
        ],
    );
    world.set_manager("CurrentTitle", &[("TitleId", "Trackmania".into()), ("TitleVersion", "".into())]);
    let name = Value::from(world.outside.player_name());
    let account = Value::from(world.outside.account());
    let club_tag = Value::from(world.outside.club_tag());
    let zone = Value::from(world.outside.zone());
    let flag = Value::from(format!("file://ZoneFlags/Path/{}", world.outside.zone()));
    let is_online = world.outside.is_online();
    let status = if is_online { "Connected" } else { "NotConnected" };
    let status = Value::enumeration(&format!("EMasterServerConnectionStatus::{status}"));
    let services = world.record(
        "CUserV2WebServicesInfo",
        [
            ("ConnectionStatus", status.clone()),
            ("LastConnectionErrorType", "".into()),
            ("LastConnectionErrorCode", "".into()),
            ("LastConnectionErrorDescription", "".into()),
        ],
    );
    world.set_manager(
        "UserMgr",
        &[
            ("MainUser", main_user),
            ("Users", none()),
            ("MainUserLogged", Value::Bool(true)),
            ("MainUserProfile", world.manager("Config")),
            ("IsNetworkAvailable", Value::Bool(is_online)),
            ("MainUserWebServicesInfo", services),
            ("VoiceChat_DisplayUI", Value::Bool(false)),
            ("VoiceChat_Events", none()),
            ("VoiceChat_Users_Remote", none()),
        ],
    );
    for user in ["LocalUser", "MainUser"] {
        world.set_manager(
            user,
            &[
                ("Name", name.clone()),
                ("DisplayName", name.clone()),
                ("IsConnected", Value::Bool(true)),
                ("IsFakeUser", Value::Bool(false)),
                ("IsFirstPartyDisplayName", Value::Bool(false)),
                ("Language", "en".into()),
                ("Color", Value::Vec3([1.; 3])),
                ("Prestige_SkinOptions", "".into()),
                ("Character_SkinOptions", "".into()),
                ("Model_CarSport_SkinName", "".into()),
                ("Model_CarSport_SkinUrl", "".into()),
                ("Model_CharacterPilot_SkinName", "".into()),
                ("Model_CharacterPilot_SkinUrl", "".into()),
                ("ZoneFlagUrl", flag.clone()),
                ("Login", "player".into()),
                ("WebServicesUserId", account.clone()),
                ("PersistentIsReady", Value::Bool(true)),
                ("ConnectionStatus", status.clone()),
                ("IsConnectedToMasterServer", Value::Bool(is_online)),
                ("CountryFlagUrl", flag.clone()),
                ("ZonePath", zone.clone()),
                ("ZoneIdPath", none()),
                ("ClubTag", club_tag.clone()),
                ("VoiceChat", Value::Null),
                ("AllowOnlineServices", Value::Bool(true)),
                // Everything can be looked at, as with the highest access.
                ("Subscription_IsRefreshingInfo", Value::Bool(false)),
            ],
        );
    }
    world.set_manager(
        "System",
        &[
            ("Platform", Value::enumeration("ESystemPlatform::Steam")),
            ("ExeVersion", "".into()),
            ("SkuIdentifier", Value::enumeration("ESystemSkuIdentifier::Unknown")),
            ("ExtraTool_Info", "".into()),
            ("CurrentTimezone", "".into()),
            ("CurrentLocalDateText", "".into()),
            ("ClipboardText", "".into()),
        ],
    );
    let skips_intro = world.outside.skips_intro();
    world.set_manager(
        "ManiaPlanet",
        &[
            ("Input", world.manager("Input")),
            ("SkipIntroAndEpilepsyWarning", Value::Bool(skips_intro)),
            ("DirectLink", Value::Null),
            ("UserMgr", world.manager("UserMgr")),
            ("AudioSettings", world.manager("AudioSettings")),
            ("DisplaySettings", world.manager("DisplaySettings")),
            ("Dialog_IsFinished", Value::Bool(true)),
            ("Dialog_Success", Value::Bool(false)),
            ("Config_GameScriptConfigJson", "{}".into()),
            ("SystemSettings_SkipIntro", Value::Bool(true)),
            ("SystemSettings_SkipIntro_ReadOnly", Value::Bool(false)),
            ("AspectRatio", Value::Real(16. / 9.)),
        ],
    );
    // The page of settings looks at the quality of the graphics, which nobody chooses here. What needs a
    // restart is the same now and after it.
    let same_after_restart =
        ["Device", "Customize", "Preset", "ShaderQuality", "Shadows", "TexturesQuality", "AgpUseFactor"];
    for name in same_after_restart {
        let (now, then) = (format!("{name}_Current"), format!("{name}_NextStart"));
        world.set_manager("DisplaySettings", &[(&now, Value::Integer(0)), (&then, Value::Integer(0))]);
    }
    let effects = [
        "EverywhereReflect",
        "WaterReflect",
        "VehicleReflect",
        "FxBloomHdr",
        "FxMotionBlur",
        "FxBlur",
        "TextureDecals_3D",
    ];
    world.set_manager("DisplaySettings", &effects.map(|field| (field, Value::Null)));
    world.set_manager("DisplaySettings", &[("WindowSize", Value::Int2([0, 0]))]);
    world.set_manager(
        "SteeredVehicle",
        &[("ModelName", "CarSport".into()), ("ModelDisplayName", "CarSport".into())],
    );
    world.set_manager(
        "Config",
        &[
            ("BlocksOfTheMonth_ShowNotifications", Value::Bool(false)),
            ("User_CombinePrestigeAndSkins", Value::Bool(true)),
            ("User_CharacterSkinOptions", "".into()),
            ("Inputs_Vehicles", Value::list(vec![world.manager("SteeredVehicle")])),
            ("STT_Available", Value::Bool(false)),
            ("Interface_ColorblindMode", Value::Bool(false)),
            ("Interface_AllowChatHiding", Value::Bool(true)),
        ],
    );
    world.set_manager(
        "Input",
        &[
            ("Period", Value::Integer(16)),
            ("JapanStylePadButtons", Value::Bool(false)),
            ("MouseLeftButton", Value::Bool(false)),
            ("MouseRightButton", Value::Bool(false)),
            ("MouseMiddleButton", Value::Bool(false)),
        ],
    );
    let volumes = ["LimitSceneSoundVolumedB", "LimitUiSoundVolumedB", "LimitMusicVolumedB"];
    world.set_manager("Audio", &volumes.map(|volume| (volume, Value::Real(0.))));
    show_device(world, Device::Keyboard);
    world.set_manager("DataFileMgr", &[("Campaigns", none()), ("Ghosts", none())]);
    world.set_manager(
        "TitleControl",
        &[("IsReady", Value::Bool(true)), ("LocalServers_CurrentTitle", none())],
    );
}

/// Tell the scripts what the player holds, so that they show its keys or buttons.
pub fn show_device(world: &mut World, device: Device) {
    let pad = |world: &mut World, name: &str, number: i32| {
        let kind = Value::enumeration(&format!("EPadType::{name}"));
        let still = Value::Real(0.);
        world.record(
            "CInputPad",
            [
                ("Type", kind),
                ("ModelName", name.into()),
                ("ControllerId", Value::Integer(number)),
                ("ButtonEvents", Value::list(Vec::new())),
                ("LeftStickX", still.clone()),
                ("LeftStickY", still.clone()),
                ("RightStickX", still.clone()),
                ("RightStickY", still),
            ],
        )
    };
    for old in world
        .manager("Input")
        .object()
        .map(|input| world.field(input.id, "Pads"))
        .iter()
        .flat_map(Value::items)
    {
        if let Some(old) = old.object() {
            world.records.remove(&old.id);
        }
    }
    let mut pads = vec![pad(world, "Keyboard", 0)];
    match device {
        Device::Keyboard => {}
        Device::PlayStation => pads.push(pad(world, "PlayStation", 1)),
        Device::Xbox => pads.push(pad(world, "XBox", 1)),
    }
    world.device = device;
    world.set_manager("Input", &[("Pads", Value::list(pads))]);
}

/// What is on the key that does the same as a button of a controller, as the game has it at first.
fn key_name(button: &str) -> &'static str {
    match button.rsplit(':').next().unwrap_or_default() {
        "A" => "Enter",
        "B" => "Escape",
        "X" => "Home",
        "Y" => "End",
        "L1" => "Page Up",
        "R1" => "Page Down",
        "L2" => "F1",
        "R2" => "F2",
        "Menu" => "Menu",
        _ => "",
    }
}

/// What the game calls something that a key does in a race.
fn action_title(action: &str) -> &'static str {
    match action {
        "GiveUp" => "|Input|Give up",
        "Respawn" => "|Input|Respawn",
        "ScoresHideShow" => "|Input|Show/hide scores",
        _ => "",
    }
}

/// How the files of long recordings end, which are more than the sound of a page.
const RECORDING: &str = ".ogg";

/// The address of the long recording that a page plays now.
pub fn recording(world: &World) -> Option<String> {
    let mut playing = world.records.values().filter(|record| {
        let has =
            |name: &str, holds: fn(&Value) -> bool| record.fields.get(&Symbol::new(name)).is_some_and(holds);
        has("IsPlaying", Value::is_true) && has("Url", |address| address.text().ends_with(RECORDING))
    });
    playing.next().and_then(|record| Some(record.fields.get(&Symbol::new("Url"))?.text().to_string()))
}

/// Whether something is done at once, and not by a task that takes a while.
pub fn is_known(class: &str, name: &str) -> bool {
    match class {
        "CMenuSceneMgr" | "CAudioManager" | "CVideoManager" | "CAudioSource" | "CVideo" | "CInputManager" => {
            true
        }
        "CManiaPlanet" => !name.starts_with("Authentication_"),
        "CScoreMgr" => matches!(name, "Map_GetRecord_v2" | "Map_GetMedal" | "Map_GetRecordFullScore"),
        "CUserV2Manager" => matches!(
            name,
            "Config_GetBoolValue"
                | "CrossPlay_V2_IsEnabled"
                | "Prestige_GetPrestigeList"
                | "Subscription_IsRefreshingInfo"
                | "Subscription_GetEndTimeStamp"
                | "Blocklist_CanViewUGC"
        ),
        "CPrivilegeMgr" => {
            matches!(name, "IsPermissionEnabled" | "IsSeasonPlayable" | "Communication_GetRestrictionLevel")
        }
        "CDataFileMgr" => {
            matches!(
                name,
                "Campaign_Get" | "Ghost_Release" | "UserSave_AvailableSpace" | "Map_RefreshFromDisk"
            )
        }
        "CUserV2" => name == "PersistentSave",
        "CWSNotificationManager" => name == "Notification_IsAvailable",
        _ => false,
    }
}

pub fn call(world: &mut World, object: Object, name: &str, arguments: &[Value]) -> Result<Value> {
    let text = |at: usize| arguments.get(at).map(Value::text).unwrap_or_default();
    Ok(match (object.class.as_str(), name) {
        // Only the services know them, so none of its steps is done and nothing of it is shown.
        (_, "Prestige_GetPrestigeList") => {
            let levels = (1..=4).map(|kind| {
                let fields = [("CategoryLevel", kind), ("PrestigeLevel", -1), ("PrestigeLevelMax", 1)];
                world.record("CPrestige", fields.map(|(name, value)| (name, Value::Integer(value))))
            });
            let levels = Value::list(levels.collect());
            let task = tasks::new_task(world, "CTaskResult_PrestigeList");
            if let Some(task) = task.object() {
                tasks::finish(world, task.id, true);
                world.set_field(task.id, "PrestigeList", levels);
            }
            task
        }
        ("CMenuSceneMgr", _) => return change_scene(world, name, arguments),
        ("CAudioManager", "CreateSound") => {
            let volume = arguments.get(1).cloned().unwrap_or(Value::Real(0.));
            let is_music = arguments.get(2).cloned().unwrap_or(Value::Bool(false));
            world.record(
                "CAudioSource",
                [
                    ("Url", Value::Text(text(0))),
                    ("VolumedB", volume),
                    ("IsMusic", is_music),
                    ("IsPlaying", Value::Bool(false)),
                    ("PlayCursor", Value::Real(0.)),
                    ("PlayLength", Value::Real(1.)),
                    ("Pitch", Value::Real(1.)),
                    ("PanRadiusLfe", Value::Vec3([0.; 3])),
                ],
            )
        }
        ("CAudioSource", "Play") => {
            let is_music = world.field(object.id, "IsMusic").is_true();
            let address = world.field(object.id, "Url").text().to_string();
            let volume = world.field(object.id, "VolumedB").real().unwrap_or_default();
            if address.ends_with(RECORDING) {
                world.set_field(object.id, "IsPlaying", Value::Bool(true));
            } else if !is_music {
                world.wishes.push(Wish::Sound(address, volume));
            }
            Value::Null
        }
        ("CAudioSource", "Stop") => {
            world.set_field(object.id, "IsPlaying", Value::Bool(false));
            Value::Null
        }
        ("CVideoManager", "CreateVideo") => {
            world.outside.prepare_video(&text(0));
            let video = world.record(
                "CVideo",
                [
                    ("Url", Value::Text(text(0))),
                    ("PlayCursor", Value::Real(0.)),
                    ("DownloadInProgress", Value::Bool(false)),
                    ("IsPlaying", Value::Bool(false)),
                ],
            );
            // The picture of a video is found by the video itself.
            if let Some(object) = video.object() {
                world.set_field(object.id, "Image", video.clone());
            }
            video
        }
        ("CVideo", "Play" | "Pause" | "Stop") => {
            world.set_field(object.id, "IsPlaying", Value::Bool(name == "Play"));
            Value::Null
        }
        ("CAudioManager" | "CVideoManager", "DestroySound" | "DestroyVideo") => {
            if let Some(object) = arguments.first().and_then(Value::object) {
                world.records.remove(&object.id);
            }
            Value::Null
        }
        ("CAudioManager" | "CAudioSource" | "CVideoManager" | "CVideo", _) => Value::Null,
        ("CInputManager", "IsKeyPressed") => Value::Bool(world.keys.contains(&arguments[0].integer()?)),
        ("CInputManager", "GetPadButtonCurrentBinding") => key_name(&text(1)).into(),
        ("CInputManager", "GetActionDisplayName") => action_title(&text(1)).into(),
        ("CInputManager", "GetActionBinding" | "GetActionBindingRaw") => {
            let pad = arguments.first().and_then(Value::object);
            let kind = pad.map(|pad| world.field(pad.id, "Type").text()).unwrap_or_default();
            let action = text(2);
            let binding = world.bindings.iter().find(|binding| *binding.action == *action);
            let press = binding.and_then(|binding| binding.presses(&*kind == "Keyboard").first());
            press.map_or("", String::as_str).into()
        }
        ("CInputManager", _) => "".into(),
        ("CScoreMgr", "Map_GetMedal") => Value::Integer(world.medal(&text(1))),
        // The time, the points and the respawns.
        ("CScoreMgr", "Map_GetRecordFullScore") => {
            let time = world.best_time(&text(1)).unwrap_or(-1);
            Value::list([time, 0, 0].map(Value::Integer).to_vec())
        }
        ("CScoreMgr", _) => Value::Integer(world.best_time(&text(1)).unwrap_or(-1)),
        // Nobody set anything, so what the script starts with holds.
        (_, "Config_GetBoolValue") => Value::Bool(false),
        (_, "CrossPlay_V2_IsEnabled") => Value::enumeration("ECrossPlayState::Enabled"),
        (_, "Subscription_IsRefreshingInfo" | "Notification_IsAvailable") => Value::Bool(false),
        (_, "Subscription_GetEndTimeStamp" | "UserSave_AvailableSpace") => Value::Integer(i32::MAX),
        // There is nothing left to buy, so the player has club access.
        (_, "IsPermissionEnabled") if arguments.iter().any(|asked| asked.text().starts_with(BUYING)) => {
            Value::Bool(false)
        }
        (_, "Blocklist_CanViewUGC" | "IsPermissionEnabled" | "IsSeasonPlayable") => Value::Bool(true),
        (_, "Communication_GetRestrictionLevel") => {
            Value::enumeration("ECommunicationRestrictionLevel::None")
        }
        ("CDataFileMgr", "Campaign_Get") => tasks::campaign(world),
        ("CDataFileMgr" | "CUserV2", _) | (_, "HideSystemLoadingScreen") => Value::Null,
        ("CManiaPlanet", "ClipboardSet") => {
            world.wishes.push(Wish::Copy(text(0).to_string()));
            Value::Null
        }
        ("CManiaPlanet", _) if settings::call(world, object, name, arguments) => Value::Null,
        ("CManiaPlanet", "OpenLink") => {
            world.wishes.push(Wish::OpenLink(text(0).to_string()));
            Value::Null
        }
        _ => world.miss(format!("{}.{name}()", object.class)),
    })
}

fn change_scene(world: &mut World, name: &str, arguments: &[Value]) -> Result<Value> {
    if name == "SceneCreate" {
        let id = world.new_id();
        world.scene = Some(Scene { id, view_angle: 45., ..Scene::default() });
        return Ok(Value::Ident(id));
    }
    let id_at = |at: usize| match arguments.get(at) {
        Some(Value::Ident(id)) => *id,
        _ => 0,
    };
    let text = |at: usize| arguments.get(at).map(|value| value.text().to_string()).unwrap_or_default();
    let number = |at: usize| arguments.get(at).map_or(Ok(0.), Value::real);
    let place = |at: usize| match arguments.get(at) {
        Some(Value::Vec3(place)) => *place,
        _ => [0.; 3],
    };
    let item_id = world.new_id();
    let Some(scene) = world.scene.as_mut().filter(|scene| scene.id == id_at(0)) else {
        return Ok(Value::Ident(0));
    };
    let item = scene.items.iter_mut().find(|item| item.id == id_at(1));
    match (name, item) {
        ("SceneDestroy", _) => world.scene = None,
        ("CameraSetLocation", _) => {
            (scene.camera, scene.direction, scene.view_angle) = (place(1), number(2)?, number(3)?);
        }
        ("ItemCreate", _) => {
            scene.items.push(SceneItem {
                id: item_id,
                model: text(1),
                skin: text(2),
                skin_address: text(3),
                position: [0.; 3],
                direction: 0.,
                is_turning: false,
                is_visible: true,
            });
            return Ok(Value::Ident(item_id));
        }
        ("ItemDestroy", _) => scene.items.retain(|item| item.id != id_at(1)),
        ("ItemSetLocation", Some(item)) => {
            (item.position, item.direction) = (place(2), number(3)?);
            item.is_turning = arguments.get(4).is_some_and(Value::is_true);
        }
        ("ItemSetVisible", Some(item)) => item.is_visible = arguments.get(2).is_some_and(Value::is_true),
        _ => {}
    }
    Ok(Value::Null)
}
