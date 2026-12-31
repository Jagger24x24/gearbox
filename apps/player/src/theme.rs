//! The game's fonts and menu art, read from the installed packs.

use gearbox_platform::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};
use gearbox_packs::font::Font;
use gearbox_packs::install::{self, Game};
use gearbox_packs::packs::{PackSet, environment};
use gearbox_packs::visual::Texture;
use gearbox_packs::webm;
use gilrs::Button;
use glam::Vec2;
use image::RgbaImage;
use image::imageops::{self, FilterType};

use crate::controls::Device;
use crate::date::Date;
use crate::hud::Hud;
use crate::icons::{self, Key};
use crate::teams::Team;

const FONTS: &str = "Media\\Fonts";
const MENUS: &str = "Media\\Manialinks\\Nadeo\\Trackmania\\Menus";
const BUTTONS: &str = "Media\\Manialinks\\Nadeo\\CMGame\\Utils\\ButtonStyles";
const ICONS: &str = "Media\\Manialinks\\Nadeo\\CMGame\\Utils\\Icons\\128x128";
const LARGE_ICONS: &str = "Media\\Manialinks\\Nadeo\\CMGame\\Utils\\Icons\\256x256";
/// How many tracks of the day the loading screen has room for.
const TRACKS_SHOWN: usize = 4;
const COMPONENTS: &str = "Media\\Manialinks\\Nadeo\\CMGame\\Components";
const RACE_MENUS: &str = "Media\\Manialinks\\Nadeo\\TMGame\\Menus";
const SCORES_TABLE: &str = "Media\\Manialinks\\Nadeo\\Trackmania\\Modes\\Race\\Mode_Common_Scorestable";
const HOTSEAT: &str = "Media\\Manialinks\\Nadeo\\Trackmania\\Modes\\HotSeat";
const KNOCKOUT: &str = "Media\\Manialinks\\Nadeo\\Trackmania\\Modes\\Knockout";
const TEAMS: &str = "Media\\Manialinks\\Nadeo\\CMGame\\Modes\\Clans";
const PODIUM: &str = "Media\\Manialinks\\Nadeo\\TMGame\\Modes\\Podium";
const RECORDS: &str = "Media\\Manialinks\\Nadeo\\TMGame\\Modes\\Record";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Face {
    /// Narrow digits of equal width.
    Time,
    Title,
    Label,
    Regular,
}

impl Face {
    pub const ALL: [Self; 4] = [Self::Time, Self::Title, Self::Label, Self::Regular];

    fn file(self) -> &'static str {
        match self {
            Self::Time => "OswaldMono",
            Self::Title => "GameFontExtraBold",
            Self::Label => "GameFontSemiBold",
            Self::Regular => "GameFontRegular",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Medal {
    Author,
    Gold,
    Silver,
    Bronze,
}

impl Medal {
    pub const ALL: [Self; 4] = [Self::Author, Self::Gold, Self::Silver, Self::Bronze];

    pub fn name(self) -> &'static str {
        match self {
            Self::Author => "Author",
            Self::Gold => "Gold",
            Self::Silver => "Silver",
            Self::Bronze => "Bronze",
        }
    }
}

/// A menu button is a start, a stretched middle and an end. The lines are its outline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Piece {
    RoundedStart,
    Start,
    End,
    RoundedStartLine,
    StartLine,
    MiddleLine,
    EndLine,
    RoundedEnd,
    RoundedEndLine,
}

impl Piece {
    fn file(self) -> &'static str {
        match self {
            Self::RoundedStart => "Rounded\\Common_Button_Start_Rounded",
            Self::Start => "Straight\\Common_Button_Start_Straight",
            Self::End => "Straight\\Common_Button_End_Straight",
            Self::RoundedStartLine => "Rounded\\Common_Button_Contour_Start_Rounded",
            Self::StartLine => "Straight\\Common_Button_Contour_Start_Straight",
            Self::MiddleLine => "Straight\\Common_Button_Contour_Middle",
            Self::EndLine => "Straight\\Common_Button_Contour_End_Straight",
            Self::RoundedEnd => "Rounded\\Common_Button_End_Rounded",
            Self::RoundedEndLine => "Rounded\\Common_Button_Contour_End_Rounded",
        }
    }
}

/// A picture on one of the game's two sheets of small icons.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BarIcon {
    Settings,
    Volumes,
    Minimize,
    Maximize,
    Restore,
    Close,
    Music,
    MusicOff,
    Sound,
    SoundOff,
}

impl BarIcon {
    const ALL: [Self; 10] = [
        Self::Settings,
        Self::Volumes,
        Self::Minimize,
        Self::Maximize,
        Self::Restore,
        Self::Close,
        Self::Music,
        Self::MusicOff,
        Self::Sound,
        Self::SoundOff,
    ];
    const SIZE: u32 = 64;

    /// The number of its sheet, and its column and row there.
    fn place(self) -> (u8, [u32; 2]) {
        match self {
            Self::Settings => (1, [9, 24]),
            Self::Volumes => (2, [6, 14]),
            Self::Minimize => (2, [0, 8]),
            Self::Maximize => (2, [3, 7]),
            Self::Restore => (2, [3, 8]),
            Self::Close => (2, [6, 8]),
            Self::Music => (2, [6, 6]),
            Self::MusicOff => (2, [6, 9]),
            Self::Sound => (2, [6, 10]),
            Self::SoundOff => (2, [0, 9]),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TileArt {
    WeeklyTracks,
    Campaign,
    TrackOfTheDay,
    Library,
    Arcade,
    Ranked,
    CupOfTheWeek,
    Events,
    HotSeat,
    SplitScreen,
    PlayTrack,
    LocalNetwork,
    AgainstReplay,
    TrackEditor,
    TrackReview,
    ReplayEditor,
    Garage,
}

impl TileArt {
    const ALL: [Self; 17] = [
        Self::WeeklyTracks,
        Self::Campaign,
        Self::TrackOfTheDay,
        Self::Library,
        Self::Arcade,
        Self::Ranked,
        Self::CupOfTheWeek,
        Self::Events,
        Self::HotSeat,
        Self::SplitScreen,
        Self::PlayTrack,
        Self::LocalNetwork,
        Self::AgainstReplay,
        Self::TrackEditor,
        Self::TrackReview,
        Self::ReplayEditor,
        Self::Garage,
    ];

    fn path(self) -> String {
        let file = match self {
            Self::WeeklyTracks => "PageSolo\\Menu_Play_Solo_WeeklyShorts",
            Self::Campaign => {
                let season = Date::today().season();
                return format!(
                    "{MENUS}\\PageSolo\\Quarterly\\{season}\\Menu_Play_Solo_Campaign_{season}_BG.dds"
                );
            }
            Self::TrackOfTheDay => "PageSolo\\Menu_Play_TOTD",
            Self::Library => "PageSolo\\Menu_Play_Solo_Library",
            Self::Arcade => "PageLive\\Menu_Play_Live_Arcade",
            Self::Ranked => "PageLive\\Menu_Play_Live_Ranked",
            Self::CupOfTheWeek => "PageLive\\Menu_Play_Live_CupOfTheWeek",
            Self::Events => "PageLive\\Menu_Play_Live_Events",
            Self::HotSeat => "Local\\Menu_Play_Local_Hotseat",
            Self::SplitScreen => "Local\\Menu_Play_Local_Splitscreen",
            Self::PlayTrack => "Local\\Menu_Play_Local_PlayAMap",
            Self::LocalNetwork => "Local\\Menu_Play_Local_LocalNetwork",
            Self::AgainstReplay => "Local\\Menu_Play_Local_AgainstReplay",
            Self::TrackEditor => "PageCreate\\Menu_Create_TrackEditor_Horizontal",
            Self::TrackReview => "PageCreate\\Menu_Create_TrackReview",
            Self::ReplayEditor => "PageCreate\\Menu_Create_ReplayEditor",
            Self::Garage => "PageCreate\\Menu_Create_Garage",
        };
        format!("{MENUS}\\{file}.dds")
    }

    /// What cuts a square picture to the shape of its button. The others come in shape.
    fn mask(self) -> Option<&'static str> {
        Some(match self {
            Self::WeeklyTracks | Self::Arcade => "Common\\Common_VerticalButton_Mask",
            Self::Library | Self::CupOfTheWeek | Self::Events => "Common\\Common_HorizontalButton_Mask",
            Self::Campaign => "PageSolo\\Quarterly\\Menu_Play_Solo_Campaign_Mask",
            _ => return None,
        })
    }
}

/// The large buttons that lead into the track browser.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BigButton {
    LocalTracks,
    OnlineTracks,
    Campaigns,
    WeeklyShorts,
    WeeklyGrands,
    TrackOfTheDay,
    Royal,
}

impl BigButton {
    const ALL: [Self; 7] = [
        Self::LocalTracks,
        Self::OnlineTracks,
        Self::Campaigns,
        Self::WeeklyShorts,
        Self::WeeklyGrands,
        Self::TrackOfTheDay,
        Self::Royal,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Self::LocalTracks => "MY LOCAL TRACKS",
            Self::OnlineTracks => "MY ONLINE TRACKS",
            Self::Campaigns => "OFFICIAL CAMPAIGNS",
            Self::WeeklyShorts => "WEEKLY SHORTS",
            Self::WeeklyGrands => "WEEKLY GRANDS",
            Self::TrackOfTheDay => "TRACK OF THE DAY",
            Self::Royal => "ROYAL",
        }
    }

    fn path(self) -> String {
        let file = match self {
            Self::LocalTracks => "MyMaps_Local",
            Self::OnlineTracks => "MyMaps_Online",
            Self::Campaigns => "Official_Campaigns",
            Self::WeeklyShorts => "Shorts",
            Self::WeeklyGrands => "Grands",
            Self::TrackOfTheDay => "Official_TOTD",
            Self::Royal => "Official_Royal",
        };
        format!("{MENUS}\\TrackBrowser\\Popup_TrackBrowser_Button_{file}.dds")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TileShade {
    /// All of a track's picture, or only its top.
    TrackFull,
    TrackTop,
    Vertical,
    VerticalFull,
    Wide,
    WideFull,
    Track,
    Campaign,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TileLine {
    Vertical,
    Wide,
    Square,
    Track,
    Campaign,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Art {
    Background,
    /// On the bar over the top edge of the window.
    Bar(BarIcon),
    /// A thumb that points up or down.
    Thumb {
        up: bool,
    },
    Logo,
    SearchBar,
    Magnifier,
    Row,
    ResultHeader,
    ResultBody,
    /// The window with everybody's times, and the top of it.
    ScoresTable,
    ScoresHeader,
    Medal(Medal),
    MedalShadow,
    Button(Piece),
    NewsPicture,
    NewsShade,
    NewsLine,
    PauseRow,
    PauseRowFocused,
    PauseLastRow,
    PauseLastRowFocused,
    SettingsBackground,
    WorldMap,
    ArrowLeft,
    ArrowRight,
    Checked,
    Unchecked,
    ArrowDown,
    ScrollBarEnd,
    /// A dot on the button that applies the settings.
    Changes,
    Spinner,
    Key(Key),
    Pad(Device, Button),
    /// The left stick of a controller.
    Stick(Device),
    PlayerCard,
    Profile,
    RecordsOpen,
    RecordsPrevious,
    RecordsNext,
    GhostShown,
    GhostHidden,
    MedalBanner,
    MedalBannerGlow,
    /// A slanted sign behind the gap between two times.
    GapSign,
    PlayerFlag,
    /// The same, cut out for the player's card.
    CardFlag,
    /// One of the four pictures of the loading screen.
    TrackOfTheDay(u8),
    /// The picture on a button of the play page.
    Tile(TileArt),
    /// Darkens the picture of a big button.
    TileShade(TileShade),
    TileLine(TileLine),
    /// The large window of the menus, the pictures at its top and what shades them.
    Window,
    /// The window that asks something.
    Question,
    BrowserHeader,
    CampaignHeader,
    HeaderShade,
    Cross,
    /// A quarter of a disc, for round corners.
    Corner,
    /// The track behind a window, small and out of focus.
    Unfocused,
    /// The picture of the campaign's selected track, and the ground of a line at its bottom.
    CampaignTrack,
    TrackFooter,
    /// The icon of matches with one controller.
    HotSeat,
    BigButton(BigButton),
    Folder,
    /// The ground of a place in the grid without a track.
    TrackBlank,
    Plus,
    /// The key that opens the settings of a mode.
    ModeSettings,
    /// The picture of a track in the browser, by its place in a store of a few.
    Track(u8),
    FlattenOff,
    FlattenOn,
    Refresh,
    OpenFolder,
    SwitchOn,
    SwitchOff,
    /// The colored bars at the bottom during a match, left and right, and beside the time.
    MatchBar(Side),
    MatchTimer(Side),
    EnterKey,
    Victory,
    PlateName,
    PlateRank,
    /// The page after a match, with the card of a player and the light behind it.
    Podium,
    PodiumLight,
    PodiumCard,
    PodiumCardLine,
    /// The player's flag, cut out for that card.
    PodiumFlag,
    /// The picture of a player in a match, by their number.
    TeamLogo(u8),
    /// The layers of the home screen, from back to front.
    MenuVideo,
    MenuRoom,
    MenuCar,
    /// The model in the garage, and how the floor reflects it.
    Showroom,
    ShowroomFloor,
    Spotlight,
    /// The leaning card of a skin, its picture by its place, and the mark of the one in use.
    Flag,
    FlagLine,
    SkinPicture(u8),
    Worn,
    /// What the driver with this number sees.
    View(u8),
    /// The picture of the map's environment, which changes with the map.
    LoadScreen,
}

impl Art {
    const FIXED: [Self; 93] = [
        Self::ScoresTable,
        Self::Background,
        Self::Logo,
        Self::SearchBar,
        Self::Magnifier,
        Self::Row,
        Self::ResultHeader,
        Self::ResultBody,
        Self::Medal(Medal::Author),
        Self::Medal(Medal::Gold),
        Self::Medal(Medal::Silver),
        Self::Medal(Medal::Bronze),
        Self::MedalShadow,
        Self::Button(Piece::RoundedStart),
        Self::Button(Piece::Start),
        Self::Button(Piece::End),
        Self::Button(Piece::RoundedStartLine),
        Self::Button(Piece::StartLine),
        Self::Button(Piece::MiddleLine),
        Self::Button(Piece::EndLine),
        Self::NewsPicture,
        Self::NewsShade,
        Self::NewsLine,
        Self::PauseRow,
        Self::PauseRowFocused,
        Self::PauseLastRow,
        Self::PauseLastRowFocused,
        Self::Button(Piece::RoundedEnd),
        Self::SettingsBackground,
        Self::WorldMap,
        Self::ArrowLeft,
        Self::ArrowRight,
        Self::Checked,
        Self::Unchecked,
        Self::Button(Piece::RoundedEndLine),
        Self::ArrowDown,
        Self::ScrollBarEnd,
        Self::Changes,
        Self::Spinner,
        Self::PlayerCard,
        Self::Profile,
        Self::RecordsOpen,
        Self::RecordsPrevious,
        Self::RecordsNext,
        Self::GhostShown,
        Self::GhostHidden,
        Self::MedalBanner,
        Self::MedalBannerGlow,
        Self::GapSign,
        Self::TileShade(TileShade::Vertical),
        Self::TileShade(TileShade::VerticalFull),
        Self::TileShade(TileShade::Wide),
        Self::TileShade(TileShade::WideFull),
        Self::TileShade(TileShade::Track),
        Self::TileShade(TileShade::Campaign),
        Self::TileLine(TileLine::Vertical),
        Self::TileLine(TileLine::Wide),
        Self::TileLine(TileLine::Square),
        Self::TileLine(TileLine::Track),
        Self::TileLine(TileLine::Campaign),
        Self::TileShade(TileShade::TrackFull),
        Self::TileShade(TileShade::TrackTop),
        Self::Window,
        Self::Question,
        Self::HeaderShade,
        Self::Cross,
        Self::TrackFooter,
        Self::HotSeat,
        Self::Folder,
        Self::TrackBlank,
        Self::Plus,
        Self::ModeSettings,
        Self::FlattenOff,
        Self::FlattenOn,
        Self::Refresh,
        Self::OpenFolder,
        Self::SwitchOn,
        Self::SwitchOff,
        Self::MatchBar(Side::Left),
        Self::MatchBar(Side::Right),
        Self::MatchTimer(Side::Left),
        Self::MatchTimer(Side::Right),
        Self::EnterKey,
        Self::Victory,
        Self::PlateName,
        Self::PlateRank,
        Self::Podium,
        Self::PodiumLight,
        Self::PodiumCard,
        Self::PodiumCardLine,
        Self::Flag,
        Self::FlagLine,
        Self::Worn,
    ];

    fn path(self) -> Option<String> {
        Some(match self {
            Self::Background => format!("{MENUS}\\MainBackgrounds\\Background_Menu.dds"),
            Self::Logo => format!("{MENUS}\\Common\\TMLogo.dds"),
            Self::Magnifier => format!("{LARGE_ICONS}\\Icones_256_icon_research_01.dds"),
            Self::SearchBar => format!("{MENUS}\\Browser\\UI_Browser_search_bar_01.dds"),
            Self::Row => format!("{MENUS}\\Browser\\Browser_Button_Background_Line.dds"),
            Self::ResultHeader => format!("{RACE_MENUS}\\HUD_StartEnd_HEADER.dds"),
            Self::ScoresTable => format!("{SCORES_TABLE}_Popup.dds"),
            Self::ResultBody => format!("{RACE_MENUS}\\HUD_StartEnd_BODY_BACKGROUND.dds"),
            Self::Medal(medal) => {
                let name = match medal {
                    Medal::Author => "Nadeo",
                    Medal::Gold => "Gold",
                    Medal::Silver => "Silver",
                    Medal::Bronze => "Bronze",
                };
                format!("{MENUS}\\Medals\\Medal_{name}.dds")
            }
            Self::Button(piece) => format!("{BUTTONS}\\{}.dds", piece.file()),
            Self::NewsPicture => format!("{MENUS}\\PageHome\\Menu_Home_News_BG.dds"),
            Self::NewsShade => format!("{MENUS}\\PageHome\\Menu_Home_News_Gradient.dds"),
            Self::NewsLine => format!("{MENUS}\\PageHome\\Menu_Home_News_Contour.dds"),
            Self::PauseRow => format!("{RACE_MENUS}\\HUD_Campaign_Button_ObtuseCorner.dds"),
            Self::PauseRowFocused => format!("{RACE_MENUS}\\HUD_Campaign_Button_ObtuseCorner_Focused.dds"),
            Self::PauseLastRow => format!("{RACE_MENUS}\\HUD_Campaign_Button_RoundCorner.dds"),
            Self::PauseLastRowFocused => format!("{RACE_MENUS}\\HUD_Campaign_Button_RoundCorner_Focused.dds"),
            Self::SettingsBackground => {
                format!("{MENUS}\\PageProfile\\UI_profile_background_map_gradients.dds")
            }
            Self::WorldMap => format!("{MENUS}\\MainBackgrounds\\Background_Menu.dds"),
            Self::ArrowLeft => format!("{ICONS}\\ICON_ARROW_LEFT_OBLIQUE.dds"),
            Self::ArrowRight => format!("{ICONS}\\ICON_ARROW_RIGHT_OBLIQUE.dds"),
            Self::Checked => format!("{ICONS}\\Icones_128_icon_checkbox_square_active_01_oblique.dds"),
            Self::Unchecked => format!("{ICONS}\\Icones_128_icon_checkbox_square_inactive_01_oblique.dds"),
            Self::ArrowDown => format!("{ICONS}\\ICON_ARROW_BOTTOM_OBLIQUE.dds"),
            Self::ScrollBarEnd => format!("{COMPONENTS}\\Scroll\\ScrollBar_TopBottom.dds"),
            Self::Changes => format!("{MENUS}\\Settings\\Menu_Settings_PendingChanges.dds"),
            Self::Spinner => format!("{COMPONENTS}\\LoadingSpinner\\LoadingSpinner.dds"),
            Self::Key(key) => format!("{COMPONENTS}\\PadButtons\\PC\\ControllerInfo_PC_{}.dds", key.file()),
            Self::PlayerCard => format!("{MENUS}\\Overlays\\Common_Widget_Double.dds"),
            Self::Profile => format!("{ICONS}\\ICON_PROFIL_01.dds"),
            Self::RecordsOpen => format!("{RECORDS}\\Icon_WorldRecords.dds"),
            Self::RecordsPrevious => format!("{RECORDS}\\Icon_ArrowLeft.dds"),
            Self::RecordsNext => format!("{RECORDS}\\Icon_ArrowRight.dds"),
            Self::GhostShown => format!("{RECORDS}\\Icon_Ghost_Showed.dds"),
            Self::GhostHidden => format!("{RECORDS}\\Icon_Ghost_Hidden.dds"),
            Self::MedalShadow => format!("{MENUS}\\Medals\\Medals_Shadow.dds"),
            Self::MedalBanner => format!("{RACE_MENUS}\\HUD_BANNER_MEDALS_small_symetry.dds"),
            Self::MedalBannerGlow => format!("{RACE_MENUS}\\HUD_BANNER_MEDALS_small_glow_symetry.dds"),
            Self::GapSign => format!("{RACE_MENUS}\\HUD_StartEnd_HOVER_TIME_40.dds"),
            Self::TileShade(shade) => {
                let file = match shade {
                    TileShade::Vertical => "Common\\Common_VerticalButton_Gradient",
                    TileShade::VerticalFull => "Common\\Common_VerticalButton_Gradient_Full",
                    TileShade::Wide => "Common\\Common_HorizontalButton_Gradient",
                    TileShade::WideFull => "Common\\Common_HorizontalButton_Gradient_Full",
                    TileShade::Track => "Common\\Common_Track_Gradient_Full",
                    TileShade::TrackFull => "Common\\Common_Track_Overlay",
                    TileShade::TrackTop => "Common\\Common_Track_Gradient_Top",
                    TileShade::Campaign => "PageSolo\\Quarterly\\Menu_Play_Solo_Campaign_Gradient",
                };
                format!("{MENUS}\\{file}.dds")
            }
            Self::TileLine(line) => {
                let file = match line {
                    TileLine::Vertical => "Common\\Common_VerticalButton_Contour",
                    TileLine::Wide => "Common\\Common_HorizontalButton_Contour",
                    TileLine::Square => "Local\\Menu_Local_Square_Contour",
                    TileLine::Track => "Common\\Common_Track_Contour",
                    TileLine::Campaign => "PageSolo\\Quarterly\\Menu_Play_Solo_Campaign_Contour",
                };
                format!("{MENUS}\\{file}.dds")
            }
            Self::Window => format!("{MENUS}\\PopUp\\Common_MainPopup.dds"),
            Self::Question => format!("{MENUS}\\PopUp\\Common_SecondaryPopup_WithHeader.dds"),
            Self::HeaderShade => format!("{MENUS}\\PopUp\\Common_MainPopup_Header_Gradient.dds"),
            Self::Cross => format!("{LARGE_ICONS}\\Icones_256_icon_cross_oblique.dds"),
            Self::TrackFooter => format!("{MENUS}\\Common\\Common_Track_Footer.dds"),
            Self::HotSeat => format!("{ICONS}\\icons_128_hotseat_shorts.dds"),
            Self::Folder => format!("{MENUS}\\TrackBrowser\\Popup_TrackBrowser_Track_Folder.dds"),
            Self::TrackBlank => format!("{MENUS}\\TrackBrowser\\Popup_TrackBrowser_Track.dds"),
            Self::Plus => format!("{LARGE_ICONS}\\Icones_256_icon_plus_01_oblique.dds"),
            Self::ModeSettings => format!("{ICONS}\\Icones_128_icon_settings_key_02.dds"),
            Self::FlattenOff => format!("{ICONS}\\icons_128_settings_arbo_inc.dds"),
            Self::FlattenOn => format!("{ICONS}\\Icones_128_icon_mode_lignes_01_oblique.dds"),
            Self::Refresh => format!("{ICONS}\\Icones_128_icon_reload_01_oblique.dds"),
            Self::OpenFolder => format!("{ICONS}\\icons_128_settings_folder_inc.dds"),
            Self::SwitchOn => format!("{ICONS}\\icons_128_switch_on.dds"),
            Self::SwitchOff => format!("{ICONS}\\icons_128_switch_off.dds"),
            Self::MatchBar(side) => format!("{KNOCKOUT}\\hud_knockout_warning_bottom_{}.dds", side.name()),
            Self::MatchTimer(side) => format!("{KNOCKOUT}\\hud_knockout_warning_timer_{}.dds", side.name()),
            Self::EnterKey => format!("{HOTSEAT}\\HotSeat_icon_enter.dds"),
            Self::Victory => format!("{HOTSEAT}\\HotSeat_Victory.dds"),
            Self::PlateName => format!("{HOTSEAT}\\HotSeat_Player_Name.dds"),
            Self::PlateRank => format!("{HOTSEAT}\\HotSeat_Player_Rank.dds"),
            Self::Podium => format!("{PODIUM}\\PodiumScreen_classic.dds"),
            Self::PodiumLight => format!("{PODIUM}\\PodiumScreen_PlayerLight.dds"),
            Self::PodiumCard => format!("{PODIUM}\\Player_Background.dds"),
            Self::PodiumCardLine => format!("{PODIUM}\\Player_Contour.dds"),
            Self::Flag => format!("{MENUS}\\Common\\Common_Flag.dds"),
            Self::FlagLine => format!("{MENUS}\\Common\\Common_Flag_Contour.dds"),
            Self::Worn => format!("{LARGE_ICONS}\\Icones_256_icon_validation_01_oblique.dds"),
            Self::Tile(_)
            | Self::BigButton(_)
            | Self::BrowserHeader
            | Self::CampaignHeader
            | Self::CampaignTrack
            | Self::Corner
            | Self::Unfocused
            | Self::Thumb { .. }
            | Self::TeamLogo(_)
            | Self::Track(_)
            | Self::Bar(_)
            | Self::MenuVideo
            | Self::MenuRoom
            | Self::MenuCar
            | Self::Showroom
            | Self::ShowroomFloor
            | Self::Spotlight
            | Self::ScoresHeader
            | Self::SkinPicture(_)
            | Self::View(_)
            | Self::LoadScreen
            | Self::TrackOfTheDay(_)
            | Self::Pad(..)
            | Self::Stick(_)
            | Self::PlayerFlag
            | Self::PodiumFlag
            | Self::CardFlag => return None,
        })
    }

    /// Flat green shapes that the game's menus recolor.
    pub fn is_mask(self) -> bool {
        matches!(
            self,
            Self::SearchBar
                | Self::Magnifier
                | Self::Row
                | Self::ResultHeader
                | Self::Button(_)
                | Self::NewsShade
                | Self::NewsLine
                | Self::ArrowLeft
                | Self::ArrowRight
                | Self::Checked
                | Self::Unchecked
                | Self::ArrowDown
                | Self::Plus
                | Self::ScrollBarEnd
                | Self::Changes
                | Self::Profile
                | Self::RecordsOpen
                | Self::RecordsPrevious
                | Self::RecordsNext
                | Self::GhostShown
                | Self::GhostHidden
                | Self::GapSign
                | Self::TileShade(_)
                | Self::TileLine(_)
                | Self::Cross
                | Self::TrackFooter
                | Self::HotSeat
                | Self::ModeSettings
                | Self::FlattenOff
                | Self::FlattenOn
                | Self::Refresh
                | Self::OpenFolder
                | Self::SwitchOn
                | Self::SwitchOff
                | Self::MatchBar(_)
                | Self::MatchTimer(_)
                | Self::EnterKey
                | Self::Victory
                | Self::PlateName
                | Self::PlateRank
                | Self::PodiumLight
                | Self::PodiumCard
                | Self::PodiumCardLine
                | Self::Flag
                | Self::FlagLine
                | Self::Worn
                | Self::Bar(_)
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    Left,
    Right,
}

impl Side {
    fn name(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::Right => "right",
        }
    }
}

/// Load the pictures of the teams in a match.
pub fn show_teams(hud: &mut Hud, packs: &PackSet, teams: impl Iterator<Item = &'static Team>) -> Result<()> {
    for (number, team) in teams.enumerate() {
        let [style, file] = team.logo;
        let logo = texture(packs, &format!("{TEAMS}\\{style}\\{file}.dds"))?;
        hud.add_art(Art::TeamLogo(number as u8), &logo)?;
    }
    Ok(())
}

/// Dress the HUD in the game's look. Whatever is missing keeps the built-in one.
pub fn apply(hud: &mut Hud, packs: &PackSet) {
    for face in Face::ALL {
        if let Err(error) = add_font(hud, packs, face) {
            gearbox_platform::log!("font {face:?}: {error:#}");
        }
    }
    for art in Art::FIXED.into_iter().chain(Key::ALL.map(Art::Key)) {
        let Some(path) = art.path() else { continue };
        match texture(packs, &path).and_then(|texture| hud.add_art(art, &texture)) {
            Ok(()) => {}
            Err(error) => gearbox_platform::log!("art {art:?}: {error:#}"),
        }
    }
    for tile in TileArt::ALL {
        if let Err(error) = add_tile(hud, packs, tile) {
            gearbox_platform::log!("art {tile:?}: {error:#}");
        }
    }
    for big in BigButton::ALL {
        let added = texture(packs, &big.path()).and_then(|art| hud.add_art(Art::BigButton(big), &art));
        if let Err(error) = added {
            gearbox_platform::log!("art {big:?}: {error:#}");
        }
    }
    let header = format!("{MENUS}\\PopUp\\Popup_TrackBrowser_Header.dds");
    if let Err(error) = show_header(hud, packs, Art::BrowserHeader, &header) {
        gearbox_platform::log!("art {:?}: {error:#}", Art::BrowserHeader);
    }
    if let Err(error) = add_scores_header(hud, packs) {
        gearbox_platform::log!("art {:?}: {error:#}", Art::ScoresHeader);
    }
    if let Err(error) = add_spotlight(hud, packs) {
        gearbox_platform::log!("art {:?}: {error:#}", Art::Spotlight);
    }
    if let Err(error) = add_bar_icons(hud, packs) {
        gearbox_platform::log!("title bar: {error:#}");
    }
    if let Err(error) = add_buttons(hud, packs) {
        gearbox_platform::log!("controller buttons: {error:#}");
    }
}

fn add_bar_icons(hud: &mut Hud, packs: &PackSet) -> Result<()> {
    for sheet in [1, 2] {
        let path = format!("Menu\\Media\\Texture\\Image\\UICommon64_{sheet}.tga");
        let icons = texture(packs, &path)?.rgba8()?;
        for icon in BarIcon::ALL {
            let (number, place) = icon.place();
            if number == sheet {
                let [left, top] = place.map(|cell| cell * BarIcon::SIZE);
                let part = imageops::crop_imm(&icons, left, top, BarIcon::SIZE, BarIcon::SIZE);
                hud.add_image(Art::Bar(icon), part.to_image());
            }
        }
    }
    Ok(())
}

fn add_scores_header(hud: &mut Hud, packs: &PackSet) -> Result<()> {
    let part = |name: &str| texture(packs, &format!("{SCORES_TABLE}_Header_{name}.dds"))?.rgba8();
    let mask = part("Mask")?;
    // Half of it is as sharp as a screen of 1080 lines.
    let mask = imageops::thumbnail(&mask, mask.width() / 2, mask.height() / 2);
    hud.add_image(Art::ScoresHeader, cut(&part("Default")?, &mask));
    Ok(())
}

/// A still of the garage's light. In the game it is a video.
fn add_spotlight(hud: &mut Hud, packs: &PackSet) -> Result<()> {
    let opacity = webm::opacity(&packs.read_path(&format!("{MENUS}\\Common\\Common_Light_Spotlight.webm"))?)?;
    let light = |x, y| image::Rgba([255, 255, 255, opacity.get_pixel(x, y).0[0]]);
    hud.add_image(Art::Spotlight, RgbaImage::from_fn(opacity.width(), opacity.height(), light));
    Ok(())
}

fn add_tile(hud: &mut Hud, packs: &PackSet, tile: TileArt) -> Result<()> {
    let picture = texture(packs, &tile.path())?;
    let Some(mask) = tile.mask() else { return hud.add_art(Art::Tile(tile), &picture) };
    let mask = texture(packs, &format!("{MENUS}\\{mask}.dds"))?.rgba8()?;
    hud.add_image(Art::Tile(tile), cut(&picture.rgba8()?, &mask));
    Ok(())
}

/// The outline of a thumb that points up. The game has it in a font of its program, which the
/// packs don't have.
pub fn thumb_up() -> RgbaImage {
    const SIZE: u32 = 128;
    const HALF_LINE: f32 = 0.85;
    const CUFF: [[f32; 2]; 4] = [[2.5, 10.5], [6.5, 10.5], [6.5, 21.0], [2.5, 21.0]];
    const HAND: [[f32; 2]; 11] = [
        [6.5, 11.0],
        [10.5, 3.0],
        [12.3, 3.0],
        [13.4, 4.4],
        [12.6, 9.0],
        [20.0, 9.0],
        [21.5, 10.8],
        [19.8, 19.2],
        [18.0, 21.0],
        [10.0, 21.0],
        [6.5, 19.5],
    ];
    let to_line = |at: Vec2, [from, to]: [[f32; 2]; 2]| {
        let (from, along) = (Vec2::from(from), Vec2::from(to) - Vec2::from(from));
        (at - from - along * ((at - from).dot(along) / along.length_squared()).clamp(0.0, 1.0)).length()
    };
    let lines: Vec<_> = [&CUFF[..], &HAND]
        .iter()
        .flat_map(|shape| (0..shape.len()).map(|i| [shape[i], shape[(i + 1) % shape.len()]]))
        .collect();
    let pixel = 24.0 / SIZE as f32;
    RgbaImage::from_fn(SIZE, SIZE, |x, y| {
        let at = (Vec2::new(x as f32, y as f32) + 0.5) * pixel;
        let distance = lines.iter().map(|&line| to_line(at, line)).fold(f32::MAX, f32::min);
        let cover = ((HALF_LINE - distance) / pixel + 0.5).clamp(0.0, 1.0);
        image::Rgba([255, 255, 255, (cover * 255.0) as u8])
    })
}

/// Cut a picture to the shape of the top of the large window.
fn show_header(hud: &mut Hud, packs: &PackSet, art: Art, path: &str) -> Result<()> {
    let mask = texture(packs, &format!("{MENUS}\\PopUp\\Common_MainPopup_Header_Mask.dds"))?.rgba8()?;
    // Half of it is as sharp as a screen of 1080 lines.
    let mask = imageops::thumbnail(&mask, mask.width() / 2, mask.height() / 2);
    hud.add_image(art, cut(&texture(packs, path)?.rgba8()?, &mask));
    Ok(())
}

/// Show the picture of a season at the top of its campaign.
pub fn show_campaign_header(hud: &mut Hud, packs: &PackSet, season: &str) -> Result<()> {
    let folder = format!("{MENUS}\\PopUp\\PopUpCampaign\\Quarterly\\{season}");
    show_header(
        hud,
        packs,
        Art::CampaignHeader,
        &format!("{folder}\\Menu_PopUp_Campaign_{season}_Header.dds"),
    )
}

/// The shape of the tracks in the menus, a number of times smaller than the game's.
pub fn track_mask(packs: &PackSet, smaller: u32) -> Result<RgbaImage> {
    let mask = texture(packs, &format!("{MENUS}\\Common\\Common_Track_Mask.dds"))?.rgba8()?;
    Ok(imageops::thumbnail(&mask, mask.width() / smaller, mask.height() / smaller))
}

/// The middle of a picture, as large as the mask and only where the mask is white.
pub fn cut(picture: &RgbaImage, mask: &RgbaImage) -> RgbaImage {
    let (width, height) = mask.dimensions();
    let mut part = imageops::resize(
        &middle(picture, width as f32 / height as f32),
        width,
        height,
        imageops::FilterType::Triangle,
    );
    for (pixel, shape) in part.pixels_mut().zip(mask.pixels()) {
        pixel[3] = shape[0];
    }
    part
}

/// The largest part around the middle whose width is `ratio` times its height.
fn middle(picture: &RgbaImage, ratio: f32) -> RgbaImage {
    let (width, height) = picture.dimensions();
    let wide = (height as f32 * ratio).round().min(width as f32);
    let high = (width as f32 / ratio).round().min(height as f32);
    let (wide, high) = (wide as u32, high as u32);
    imageops::crop_imm(picture, (width - wide) / 2, (height - high) / 2, wide, high).to_image()
}

/// Add the pictures of the controllers' buttons, which lie in an archive of their own.
fn add_buttons(hud: &mut Hud, packs: &PackSet) -> Result<()> {
    let mut archive = packs.archive("Maniaplanet_Extras.zip")?;
    for device in [Device::PlayStation, Device::OtherController] {
        for button in icons::BUTTONS {
            let Some(file) = icons::button_file(button, device) else { continue };
            let picture = Texture::decode(&file, archive.read(&file)?)?;
            hud.add_art(Art::Pad(device, button), &picture)?;
        }
        let file = icons::stick_file(device);
        hud.add_art(Art::Stick(device), &Texture::decode(&file, archive.read(&file)?)?)?;
    }
    Ok(())
}

/// Show the flag of a country on the player's card.
pub fn show_flag(hud: &mut Hud, packs: &PackSet, code: &str) -> Result<()> {
    let file = format!("Media/Flags/{code}.dds");
    let flag = packs.archive("Maniaplanet_Flags.zip")?.read(&file)?;
    let flag = Texture::decode(&file, flag)?;
    let picture = flag.rgba8()?;
    for (art, mask) in [
        (Art::CardFlag, format!("{MENUS}\\Overlays\\Menu_Widget_Profile_Flag_Mask.dds")),
        (Art::PodiumFlag, format!("{PODIUM}\\Player_Flag_Mask.dds")),
    ] {
        let mask = Texture::decode(&mask, packs.read_path(&mask)?)?;
        hud.add_image(art, cut_out(&picture, &mask.rgba8()?));
    }
    hud.add_art(Art::PlayerFlag, &flag)
}

/// The middle of a picture in the shape of `mask`, which is white where it shows.
fn cut_out(picture: &RgbaImage, mask: &RgbaImage) -> RgbaImage {
    // The masks are smaller than they show on a large screen.
    let (width, height) = (mask.width() * 2, mask.height() * 2);
    let mask = imageops::resize(mask, width, height, FilterType::Triangle);
    let scale = (picture.width() as f32 / width as f32).min(picture.height() as f32 / height as f32);
    let [wide, high] = [width, height].map(|side| (side as f32 * scale) as u32);
    let [left, top] = [(picture.width() - wide) / 2, (picture.height() - high) / 2];
    let middle = imageops::crop_imm(picture, left, top, wide, high).to_image();
    let mut cut = imageops::resize(&middle, width, height, FilterType::Triangle);
    for (pixel, mask) in cut.pixels_mut().zip(mask.pixels()) {
        pixel.0[3] = mask.0[0];
    }
    cut
}

/// A still of the video behind the home screen: this season's, or the one in the packs.
pub fn menu_video(game: &Game, packs: &PackSet) -> Result<(Texture, Vec<webm::Frame>)> {
    let open = |name: &str, video: &[u8]| Ok((webm::first_picture(name, video)?, webm::frames(video)));
    if let Some(file) = install::menu_video(game)
        && let Ok(video) = open("menu video", &fs::read(file)?)
    {
        return Ok(video);
    }
    let path = format!("{MENUS}\\HomeBackground2\\MenuBackground.webm");
    open(&path, &packs.read_path(&path)?)
}

/// The room in front of the video.
pub fn menu_room(packs: &PackSet) -> Result<Texture> {
    texture(packs, &format!("{MENUS}\\HomeBackground2\\MenuForeground.dds"))
}

fn texture(packs: &PackSet, path: &str) -> Result<Texture> {
    Texture::decode(path, packs.read_path(path)?)
}

fn add_font(hud: &mut Hud, packs: &PackSet, face: Face) -> Result<()> {
    let name = face.file();
    let font = Font::decode(&packs.read_path(&format!("{FONTS}\\{name}.Font.Gbx"))?)?;
    hud.add_font(face, font);
    // The first page has the Latin, Greek and Cyrillic letters.
    add_font_page(hud, packs, face, 0)
}

fn add_font_page(hud: &mut Hud, packs: &PackSet, face: Face, page: u16) -> Result<()> {
    let name = face.file();
    let texture = texture(packs, &format!("{FONTS}\\{name}_Textures\\{name}_{page:02}.dds"))?;
    hud.add_font_page(face, page, &texture)
}

/// Bring the rarer letters that the last frame lacked.
pub fn add_missing_pages(hud: &mut Hud, packs: &PackSet) {
    for (face, page) in hud.take_missing_pages() {
        if let Err(error) = add_font_page(hud, packs, face, page) {
            gearbox_platform::log!("font {face:?} page {page}: {error:#}");
        }
    }
}

/// Show the picture the game has for this environment while a map loads.
pub fn show_load_screen(hud: &mut Hud, packs: &PackSet, collection: Option<&str>) -> Result<()> {
    let environment = environment(collection).context("unknown environment")?;
    let folder = if environment == "Stadium" { "Texture_Menus" } else { "Texture Menus" };
    let picture = texture(packs, &format!("{environment}\\Media\\{folder}\\Image\\LoadScreen.dds"))?;
    hud.add_art(Art::LoadScreen, &picture)
}

/// Four of the pictures the game downloaded for its loading screen, and whether there were enough.
pub fn show_tracks_of_the_day(hud: &mut Hud, pictures: &[PathBuf]) -> bool {
    let is_wide = |picture: &Texture| picture.width * 9 == picture.height * 16;
    let read = |file: &PathBuf| Texture::decode("track of the day", fs::read(file).ok()?).ok();
    // Any will do, as long as they change from time to time.
    let now = gearbox_platform::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_millis() as usize;
    let start = now % pictures.len().max(1);
    let chosen: Vec<Texture> = pictures[start..]
        .iter()
        .chain(&pictures[..start])
        .filter_map(read)
        .filter(is_wide)
        .take(TRACKS_SHOWN)
        .collect();
    let mut shown =
        chosen.iter().zip(0..).map(|(picture, place)| hud.add_art(Art::TrackOfTheDay(place), picture));
    chosen.len() == TRACKS_SHOWN && shown.all(|result| result.is_ok())
}
