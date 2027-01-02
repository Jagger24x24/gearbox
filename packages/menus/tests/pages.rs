//! Runs a small menu in the place of the game's, for what its scripts count on.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use anyhow::{Context, Result};
use gearbox_menus::{
    Answer, AuthorRun, Change, CloneStart, Content, Crossing, Driver, Landmark, LandmarkKind, Memory, Menus,
    Order, Outside, Owner, Question, Rival, Rules, Run, Server, Shape, Track, Wish,
};

const EDGES: [f32; 2] = [160.0, 90.0];
const MENU: &str = "ManiaApps/Nadeo/Trackmania/Menus/MainMenu.Script.txt";
const MODE: &str = "Modes/Test.Script.txt";

#[derive(Clone, Default)]
struct Seen {
    log: Rc<RefCell<Vec<String>>>,
    asked: Rc<RefCell<Vec<Question>>>,
    laps: Rc<RefCell<u32>>,
}

struct Fake {
    script: String,
    seen: Seen,
    answers: HashMap<u32, Answer>,
    is_online: bool,
}

impl Outside for Fake {
    fn file(&mut self, _: &str) -> Option<Vec<u8>> {
        None
    }
    fn script(&self, path: &str) -> Result<String> {
        matches!(path, MENU | MODE).then(|| self.script.clone()).with_context(|| format!("no script {path}"))
    }
    fn ask(&mut self, question: Question) -> u32 {
        let body = match &question {
            Question::Folder(folder) if folder.content == Content::Tracks => {
                r#"{"path":"Mine","above":"","folders":["Mine\\Old"],"files":[{"uid":"abc","name":"Ice",
                    "file":"Mine\\Ice.Map.Gbx","authorTime":1000,"medals":[1100,1200,1300]}]}"#
            }
            Question::Tags(_) => r#"{"ann":"$f00TAG"}"#,
            _ => "",
        };
        self.seen.asked.borrow_mut().push(question);
        let ticket = self.answers.len() as u32;
        self.answers.insert(ticket, Answer { status: 200, body: body.into() });
        ticket
    }
    fn answer(&mut self, ticket: u32) -> Option<Answer> {
        self.answers.get(&ticket).cloned()
    }
    fn known_name(&self, _: &str) -> Option<String> {
        None
    }
    fn record(&self, map: &str) -> Option<i32> {
        (map == "abc").then_some(1150)
    }
    fn laps(&self, _: &str) -> u32 {
        *self.seen.laps.borrow()
    }
    fn count_lap(&mut self, _: &str) {
        *self.seen.laps.borrow_mut() += 1;
    }
    fn campaign_tracks(&self) -> Option<String> {
        let track =
            r#"[{"uid":"abc","name":"Ice","file":"Campaigns\\Ice.Map.Gbx","medals":[1100,1200,1300]}]"#;
        (!self.is_online).then(|| track.into())
    }
    fn is_online(&self) -> bool {
        self.is_online
    }
    fn is_picture_coming(&mut self, _: &str) -> bool {
        false
    }
    fn text_width(&mut self, _: &str, text: &str, _: f32) -> f32 {
        text.len() as f32
    }
    fn player_name(&self) -> String {
        "Player".into()
    }
    fn account(&self) -> String {
        "account".into()
    }
    fn zone(&self) -> String {
        "World".into()
    }
    fn clock_offset(&self) -> i64 {
        0
    }
    fn log(&mut self, message: &str) {
        self.seen.log.borrow_mut().push(message.into());
    }

    fn script_log(&mut self, message: &str) {
        self.seen.log.borrow_mut().push(message.into());
    }
}

/// Run a menu for a few pictures.
fn run(script: &str) -> (Menus, Seen) {
    run_with(script, true)
}

fn run_with(script: &str, is_online: bool) -> (Menus, Seen) {
    let seen = Seen::default();
    let fake = Fake { script: script.into(), seen: seen.clone(), answers: HashMap::new(), is_online };
    let mut menus = Menus::new(Box::new(fake), Memory::new(Default::default())).unwrap();
    for picture in 1..=10 {
        menus.advance(picture * 16, EDGES);
    }
    (menus, seen)
}

/// A menu with one page, and what it does after making it.
fn with_page(page: &str, rest: &str) -> String {
    format!(
        "main() {{ declare CUILayer Layer = UILayerCreate(); Layer.ManialinkPage = \"\"\"{page}\"\"\"; {rest} \
         while (True) yield; }}"
    )
}

#[test]
fn club_tags_are_read_and_worn() {
    let (_, seen) = run(r#"main() {
        declare Task = UserMgr.Tag_GetClubTagList(UserMgr.MainUser.Id, ["ann", "ben"]);
        while (Task.IsProcessing) yield;
        log("ann " ^ Task.GetClubTag("ann") ^ ", ben " ^ Task.GetClubTag("ben") ^ ".");
        UserMgr.Tag_SetClubTag(UserMgr.MainUser.Id, "HERE");
        log(FilterProfanities(UserMgr.MainUser.ClubTag) ^ " " ^ LocalUser.ClubTag);
    }"#);
    assert_eq!(*seen.asked.borrow(), [Question::Tags(vec!["ann".into(), "ben".into()])]);
    assert_eq!(*seen.log.borrow(), ["ann $f00TAG, ben .", "HERE HERE"]);
}

#[test]
fn a_hidden_page_starts_when_it_is_seen_and_hears_what_came_before() {
    let page = r#"<manialink version="3"><script><!--
        main() {
            log("starts");
            while (True) {
                yield;
                foreach (Event in PendingEvents) if (Event.CustomEventType == "Hello") log("hears");
            }
        }
    --></script></manialink>"#;
    let rest = r#"Layer.IsVisible = False; yield; yield; log("still hidden");
        LayerCustomEvent(Layer, "Hello", []); yield; Layer.IsVisible = True;"#;
    let (_, seen) = run(&with_page(page, rest));
    assert_eq!(*seen.log.borrow(), ["still hidden", "starts", "hears"]);
}

#[test]
fn without_an_account_the_first_page_is_told_to_play_offline() {
    let script = r#"
        #Struct K_Address { Text Path; }
        #Struct K_Route { K_Address URL; }
        main() {
            declare K_Route Router_CurrentRoute for LocalUser;
            Router_CurrentRoute.URL.Path = "/press-start";
            while (True) {
                yield;
                foreach (Event in PendingEvents) {
                    if (Event.Type != CManiaAppEvent::EType::MenuNavigation) continue;
                    log("" ^ Event.MenuNavAction);
                    Router_CurrentRoute.URL.Path = "/home";
                }
            }
        }"#;
    let (menus, seen) = run_with(script, false);
    assert_eq!(menus.route(), "/home");
    assert!(seen.log.borrow().iter().all(|line| line.ends_with("Select")));
    let (menus, seen) = run_with(script, true);
    assert_eq!(menus.route(), "/press-start");
    assert!(seen.log.borrow().is_empty());
}

#[test]
fn the_games_own_campaign_is_there_without_an_account() {
    let script = r#"main() {
        declare Campaign = DataFileMgr.Campaign_Get("Trackmania");
        if (Campaign == Null) { log("nothing"); return; }
        declare Map = Campaign.MapGroups[0].MapInfos[0];
        log(Map.MapUid ^ " " ^ Map.FileName ^ " " ^ Map.TMObjective_GoldTime);
    }"#;
    assert_eq!(*run_with(script, false).1.log.borrow(), [r"abc Campaigns\Ice.Map.Gbx 1100"]);
    assert_eq!(*run_with(script, true).1.log.borrow(), ["nothing"]);
}

#[test]
fn a_long_text_is_squeezed_into_its_label() {
    let page = r#"<manialink version="3"><label size="5 5" text="0123456789" /><label size="20 5" text="0123" />
        </manialink>"#;
    let (menus, _) = run(&with_page(page, ""));
    let stretches: Vec<_> = menus
        .drawn()
        .iter()
        .filter_map(|drawn| match &drawn.shape {
            Shape::Line(line) => Some((line.text.clone(), line.stretch)),
            _ => None,
        })
        .collect();
    assert_eq!(stretches, [("0123456789".to_string(), 0.5), ("0123".to_string(), 1.0)]);
}

#[test]
fn nothing_is_ever_sent() {
    let script = r#"main() {
        declare Request = Http.CreatePost("https://live-services.trackmania.nadeo.live/api/x", "{}");
        log("" ^ Request.IsCompleted ^ " " ^ Request.StatusCode);
    }"#;
    let (_, seen) = run(script);
    assert_eq!(seen.log.borrow().last().unwrap(), "True 403");
    assert!(seen.asked.borrow().is_empty());
}

#[test]
fn the_players_tracks_are_listed_with_their_medals() {
    let script = r#"main() {
        declare CTaskResult_MapList Task = DataFileMgr.Map_GetFilteredGameList(4, "Mine", False, True, True);
        while (Task.IsProcessing) yield;
        declare Map = Task.MapInfos[0];
        log(Task.SubFolders[0] ^ " " ^ Map.FileName ^ " " ^ Map.TMObjective_GoldTime);
        log("" ^ ScoreMgr.Map_GetMedal(NullId, Map.MapUid, "PersonalBest", "", "TimeAttack", ""));
    }"#;
    let (_, seen) = run(script);
    assert_eq!(*seen.log.borrow(), [r"Mine\Old Mine\Ice.Map.Gbx 1100", "2"]);
}

/// Begin a race with one driver by the rules in a script.
fn race(script: &str) -> (Menus, Seen) {
    race_with(script, Memory::new(Default::default()), None)
}

fn race_with(script: &str, memory: Memory, server: Option<Server>) -> (Menus, Seen) {
    race_on(script, memory, server, None)
}

fn race_on(
    script: &str,
    memory: Memory,
    server: Option<Server>,
    author_run: Option<AuthorRun>,
) -> (Menus, Seen) {
    let seen = Seen::default();
    let fake = Fake { script: script.into(), seen: seen.clone(), answers: HashMap::new(), is_online: true };
    let mark = |kind| Landmark { kind, group: 0, position: [0.0; 3] };
    let landmarks = [LandmarkKind::Start, LandmarkKind::Checkpoint, LandmarkKind::Finish].map(mark).into();
    let driver = Driver { name: "Player".into(), ..Driver::default() };
    let rules = Rules {
        script: MODE.into(),
        settings: Vec::new(),
        track: Track { landmarks, author_run, ..Track::default() },
        drivers: vec![driver],
        screens: 0,
        record: None,
        opponent: None,
        has_next: false,
        server,
    };
    let race = Menus::race(Box::new(fake), memory, &rules).unwrap();
    (race, seen)
}

#[test]
fn the_rules_know_everybody_on_the_server() {
    let (mut race, seen) = race(
        r#"#RequireContext CSmMode
main() {
    while (True) {
        yield;
        foreach (Event in PendingEvents) {
            if (Event.Type == CSmModeEvent::EType::OnPlayerTriggersWaypoint) {
                log("crossed "^Event.Player.User.Name^" "^Event.WaypointTime^" "^Event.IsFinish);
            } else if (Event.Type == CSmModeEvent::EType::OnPlayerAdded) {
                log("came "^Event.Player.User.ClubTag^" "^Event.Player.User.ZonePath^" "^Event.Player.User.Name^" "^Event.Player.Score.BestRaceTimes);
            } else if (Event.Type == CSmModeEvent::EType::OnPlayerRemoved) {
                log("left "^Event.User.Name^" "^Event.PlayerWasDisconnected^" "^Players.count);
            }
        }
    }
}"#,
    );
    let rival = |times: &[i32]| Rival {
        number: 3,
        name: "Guest".into(),
        club_tag: "TAG".into(),
        zone: "World|Europe".into(),
        has_car: true,
        best: Some(9000),
        times: times.into(),
        race_length: 2,
    };
    // The last times belong to the next race.
    let seen_there =
        [vec![rival(&[])], vec![rival(&[4000])], vec![rival(&[4000, 8000])], vec![rival(&[3000])]];
    race.advance(0, EDGES);
    for (picture, rivals) in seen_there.iter().chain([&Vec::new()]).enumerate() {
        race.follow_rivals(rivals);
        race.advance(16 * (picture as i32 + 1), EDGES);
    }
    let expected = [
        "came TAG World|Europe Guest [9000]",
        "crossed Guest 4000 False",
        "crossed Guest 8000 True",
        "crossed Guest 3000 False",
        "left Guest True 1",
    ];
    assert_eq!(*seen.log.borrow(), expected);
}

#[test]
fn a_downloaded_ghost_drives_along() {
    let (mut race, seen) = race(
        r#"#RequireContext CSmMode
main() {
    declare Task <=> DataFileMgr.Ghost_Download("", "https://example.com/ghost");
    while (Task.IsProcessing) yield;
    log(""^Task.HasSucceeded^" "^Task.Ghost.Result.Time);
    GhostMgr.Ghost_Add(Task.Ghost);
    while (True) yield;
}"#,
    );
    let mut advance = |time| {
        race.advance(time, EDGES);
        race.take_orders()
    };
    let orders = advance(16);
    let [Order::Download { address, task }] = &orders[..] else { panic!("{orders:?}") };
    assert_eq!(address, "https://example.com/ghost");
    let run = Run { name: "Rival".into(), times: vec![1000, 2000] };
    race.finish_download(*task, Some((*task, &run)));
    race.advance(32, EDGES);
    let orders = race.take_orders();
    assert_eq!(*seen.log.borrow(), ["True 2000"]);
    assert!(matches!(&orders[..], [Order::AddGhost { label, .. }] if label.name == "Rival"), "{orders:?}");
}

#[test]
fn menus_behind_a_race_leave_its_variables_alone() {
    let memory = Memory::new(Default::default());
    let fake =
        Fake { script: "main() {}".into(), seen: Seen::default(), answers: HashMap::new(), is_online: true };
    let mut menus = Menus::new(Box::new(fake), memory.clone()).unwrap();
    let (mut race, seen) = race_with(
        r#"#RequireContext CSmMode
Integer Known() {
    declare Integer Answer for Teams[0] = 0;
    return Answer;
}
main() {
    declare Integer Answer for Teams[0] = 0;
    Answer = 42;
    while (Now < 500) yield;
    log(""^Known());
    while (True) yield;
}"#,
        memory,
        None,
    );
    for time in (0..600).step_by(16) {
        race.advance(time, EDGES);
        menus.advance(time, EDGES);
    }
    assert_eq!(*seen.log.borrow(), ["42"]);
}

#[test]
fn a_track_with_clones_has_medals_for_laps() {
    let script = r#"#RequireContext CSmMode
main() {
    declare metadata Boolean Nadeo_IsCloneEnabled for Map = False;
    declare metadata Int2[] Race_AuthorClones for Map = [];
    declare Before <=> DataFileMgr.Map_NadeoServices_GetZenCount(NullId, "track");
    declare After <=> DataFileMgr.Map_NadeoServices_IncrZenCount(NullId, "track");
    log(Nadeo_IsCloneEnabled ^ " " ^ Race_AuthorClones);
    log(Before.HasSucceeded ^ " " ^ Before.Value ^ " " ^ After.Value);
}"#;
    let log = |author_run| {
        let (mut race, seen) = race_on(script, Memory::new(Default::default()), None, author_run);
        race.advance(16, EDGES);
        seen.log.take()
    };
    let clones = vec![CloneStart { offset: -500, speed: 0.5 }];
    assert_eq!(log(Some(AuthorRun { times: vec![1000], clones })), ["True [<-500, 2000000>]", "True 0 1"]);
    assert_eq!(log(None), ["False []", "False 0 0"]);
}

#[test]
fn a_finish_counts_even_if_the_rules_do_not_ask() {
    let server = Server { name: "Server".into(), is_own: true };
    let (mut race, _) =
        race_with("main() { while (True) yield; }", Memory::new(Default::default()), Some(server));
    let mut orders_after = |time| {
        race.cross(0, 2, time, Crossing::Finish);
        race.advance(16, EDGES);
        race.take_orders().len()
    };
    assert_eq!(orders_after(2000), 1);
    assert_eq!(orders_after(3000), 0, "a slower run was kept");
}

#[test]
fn the_wheel_counts_as_the_mouse() {
    let (mut menus, seen) = run(r#"
main() {
	while (True) {
		log(Input.TimeSinceLatestMouseActivity ^ " " ^ Input.TimeSinceLatestKeyboardActivity);
		yield;
	}
}"#);
    menus.scroll(true);
    menus.advance(5000, EDGES);
    menus.advance(5100, EDGES);
    let log = seen.log.borrow();
    let last: Vec<i32> = log.last().unwrap().split(' ').map(|time| time.parse().unwrap()).collect();
    assert!(last[0] < last[1], "{last:?}");
}

#[test]
fn the_wheel_scrolls_the_frame_under_the_mouse() {
    let page = r#"<manialink version="3"><frame id="list"><quad pos="0 0" size="20 20" scriptevents="1"/></frame>
        <script><!--
        main() {
            declare List = (Page.GetFirstChild("list") as CMlFrame);
            List.ScrollMax = <0., 15.>;
            List.ScrollGrid = <8., 8.>;
            while (True) { yield; log("" ^ List.ScrollOffset.Y); }
        }
    --></script></manialink>"#;
    let (mut menus, seen) = run(&with_page(page, ""));
    let scrolled = |menus: &mut Menus, is_up| {
        menus.scroll(is_up);
        menus.advance(1000, EDGES);
        seen.log.borrow().last().unwrap().parse::<f32>().unwrap()
    };
    menus.point([-10.0, 10.0]);
    assert_eq!(scrolled(&mut menus, false), 0.0, "the mouse was elsewhere");
    menus.point([10.0, -10.0]);
    assert_eq!([false, false, true].map(|is_up| scrolled(&mut menus, is_up)), [8.0, 15.0, 7.0]);
}

#[test]
fn a_page_changes_the_settings_and_waits_for_a_key() {
    let (mut menus, seen) = run(r#"
main() {
	ManiaPlanet.UserMgr.MainUserProfile.User_Trigram = "NEW";
	ManiaPlanet.DisplaySettings.DisplayMode = CDisplaySettings::EDisplayMode::Windowed;
	ManiaPlanet.DisplaySettings_Apply();
	ManiaPlanet.Dialog_BindInput(1, Input.Pads[0]);
	while (!ManiaPlanet.Dialog_IsFinished) yield;
	log(ManiaPlanet.Dialog_Success);
}"#);
    assert_eq!(&*menus.option(Owner::Profile, "User_Trigram").text(), "NEW");
    assert_eq!(&*menus.option(Owner::Display, "DisplayMode").text(), "Windowed");
    let bind = Change::Bind { action: Some(1), on_keyboard: true };
    assert_eq!(menus.take_wishes(), [Wish::Change(Change::Apply), Wish::Change(bind)]);
    menus.advance(32, EDGES);
    assert!(seen.log.borrow().is_empty());
    menus.finish_dialog(true);
    menus.advance(48, EDGES);
    assert_eq!(*seen.log.borrow(), ["True"]);
}
